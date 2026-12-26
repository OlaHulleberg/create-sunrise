//! Create's recipes of the types its machines run, read once per data load (`tags_updated`,
//! after the server published its recipes and tags, on first open and after each `/reload`):
//! typed and indexed by input item, as the engine's books. Matching runs on these; a crafting
//! grid is matched by the game (`LevelRef::recipe_for`).

use super::recipe_forms::{self as forms, Components, LeftOut, Read};
use crate::glue::config;
use crate::glue::server::ServerLevel;
use crate::platform::prelude::RecipesHost;
use crate::platform::serde_json::Value;
use crate::platform::{
    Compound, Identifier, ItemStack, RecipeInput, RecipeMatch, RecipeRule, ReloadContext, Tag,
};
use create_engine::processing::{
    Book, Limits, Output, Recipe, Slot, can_be_automated, ignored_in_automation,
};
use create_engine::{basin, deployer, drain, fan, runtime_data, sequenced, spout, tank};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Mutex, RwLock};

/// Create's recipe books, by the machine that runs them.
#[derive(Default)]
pub struct Recipes {
    pub milling: Book,
    pub pressing: Book,
    pub crushing: Book,
    /// Create's cutting recipes (the saw), then vanilla's stonecutting ones ([`Recipes::cuts`]).
    pub cutting: Book,
    /// How many of `cutting` are stonecutting recipes, its last.
    pub stonecutting: usize,
    /// Create's mixing recipes, then shapeless crafting recipes of more than one ingredient, then
    /// potions ([`Recipes::mixes`]).
    pub mixing: Vec<basin::Recipe>,
    /// What each of `mixing` after Create's own is; none for those.
    pub mixed_as: HashMap<usize, MixedAs>,
    /// Create's compacting recipes (a press over a basin), plus any addon basin recipe types
    /// registered for the press.
    pub compacting: Vec<basin::Recipe>,
    /// Loaded basin recipes by recipe type id (`create:basin`, `create:compacting`,
    /// `create:mixing`, and any registered addon basin recipe types).
    pub basin_types: HashMap<String, Vec<basin::Recipe>>,
    /// Loaded addon basin recipes by recipe id: the addon recipe type each was read from, and its
    /// file as JSON text. A recipe of an addon press type is in `compacting` as well, and is still
    /// its own type's here.
    pub addon_basin: HashMap<String, AddonRecipe>,
    /// The recipes of addons' own machines, by type (`create::api::recipes`).
    pub addon_processing: HashMap<String, Vec<crate::api::recipes::ProcessingRecipe>>,
    /// The fan's: Create's washing and haunting, vanilla's cooking.
    pub splashing: Book,
    pub haunting: Book,
    pub smoking: Book,
    pub smelting: Book,
    pub blasting: Book,
    /// The deployer's: `create:deploying`, then `create:item_application` (automatable ones).
    pub deploying: Vec<deployer::Recipe>,
    /// `create:item_application`, the manual-only ones too: a player's item on a block.
    pub manual_application: Vec<deployer::Recipe>,
    /// The item drain's and the spout's: `create:emptying`, `create:filling` with the fluids
    /// the machines carry (the fluids subsystem's machines read them).
    pub emptying: Vec<(String, drain::Emptying)>,
    pub filling: Vec<spout::Filling>,
    /// `create:sequenced_assembly`: steps the machines ask for first.
    pub sequenced: Vec<sequenced::Assembly>,
    /// The steps of each of them as its file writes them, as JSON text, by the recipe's id
    /// (`create::api::sequenced`).
    pub sequenced_json: HashMap<String, Vec<String>>,
    /// `create:mechanical_crafting`, shaped.
    pub mechanical_crafting: Vec<MechanicalRecipe>,
    /// `create:sandpaper_polishing` (sand paper in a player's hands).
    pub polishing: Book,
    /// The ids of the crafting recipes `FireworkRocketRecipe` reads
    /// (`minecraft:crafting_special_firework_rocket`).
    pub firework_rockets: Vec<String>,
    /// The recipe serializers in the tag `create:automation_ignore`.
    pub ignored: Vec<String>,
    /// The ids of the crafting recipes no machine may use (`shouldIgnoreInAutomation`).
    pub ignored_crafting: HashSet<String>,
    /// The crafting recipes a press makes in a basin (`canCompress`).
    pub squares: Vec<crate::platform::Recipe>,
}

/// What the settings turn on or off of what a mixer makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixedAs {
    Shapeless,
    /// Shapeless, but of 4 or 9 of the same: the press's (`canCompress`) as long as it may.
    Square,
    Potion,
}

impl Recipes {
    /// The recipes a saw may cut `item` by (`SawBlockEntity.getRecipes`).
    pub fn cuts(&self, item: &str) -> impl Iterator<Item = &Recipe> {
        let all = self.cutting.recipes.len();
        let end = match config::rules().allow_stonecutting_on_saw {
            true => all,
            false => all - self.stonecutting,
        };
        let found = self.cutting.matching(item).into_iter();
        (found.filter(move |&i| (i as usize) < end)).map(|i| self.cutting.get(i))
    }

    /// Whether the rules let a mixer make number `i` of `mixing`
    /// (`MechanicalMixerBlockEntity.matchStaticFilters`, `getMatchingRecipes`).
    pub fn mixes(&self, i: usize, rules: &create_engine::config::Server) -> bool {
        match self.mixed_as.get(&i) {
            None => true,
            Some(MixedAs::Shapeless) => rules.allow_shapeless_in_mixer,
            Some(MixedAs::Square) => {
                rules.allow_shapeless_in_mixer && !rules.allow_shaped_square_in_press
            }
            Some(MixedAs::Potion) => rules.allow_brewing_in_mixer,
        }
    }

    pub fn fan(&self) -> fan::Books<'_> {
        fan::Books {
            splashing: &self.splashing,
            haunting: &self.haunting,
            smoking: &self.smoking,
            smelting: &self.smelting,
            blasting: &self.blasting,
        }
    }
}

/// A loaded recipe of an addon basin recipe type (`create::api::basin`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddonRecipe {
    /// The addon recipe type it was read as (`mymod:compression_molding`).
    pub recipe_type: String,
    /// Its file as the game holds it, as JSON text.
    pub json: String,
}

/// A `create:mechanical_crafting` recipe: its shape as the engine matches it, and its result
/// as the file gives it (`getResultItem`), components and all.
pub type MechanicalRecipe = MechanicalRecipeOf<ItemStack>;

/// Create's recipe serializers (`AllRecipeTypes`), each declaring a recipe type of the same id:
/// the game loads a recipe file only through a registered serializer, and lists it under its
/// serializer's type (`recipes_of_type`), the file as written. `toolbox_dyeing` and
/// `item_copying` are crafting recipes, which `special_crafting` registers.
const SERIALIZERS: [&str; 17] = [
    "create:conversion",
    "create:crushing",
    "create:cutting",
    "create:milling",
    "create:basin",
    "create:mixing",
    "create:compacting",
    "create:pressing",
    "create:sandpaper_polishing",
    "create:splashing",
    "create:haunting",
    "create:deploying",
    "create:filling",
    "create:emptying",
    "create:item_application",
    "create:mechanical_crafting",
    "create:sequenced_assembly",
];

/// An addon basin recipe type registered through `create::api::basin`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AddonBasinType {
    pub id: String,
    pub press: bool,
}

static ADDON_BASIN_TYPES: RwLock<Vec<AddonBasinType>> = RwLock::new(Vec::new());
/// Each recipe type and serializer declaration and the registrar it went to (by address):
/// registration runs once per registrar, so a client and a server sharing a process each get
/// it, while a second call on the same registrar does not register it twice.
static REGISTERED_WITH: Mutex<Vec<(String, usize)>> = Mutex::new(Vec::new());

/// The registrar's identity for [`REGISTERED_WITH`]. Registrar objects live for a whole
/// registration, and Create clears the book as it registers each game, so no address outlives
/// the registration it names.
fn registrar_id(r: &dyn crate::platform::Registrar) -> usize {
    (r as *const dyn crate::platform::Registrar as *const ()) as usize
}

/// Registers an addon basin recipe type (`id`) and its raw JSON serializer with `r`, optionally
/// adding it to Create's mechanical press over a basin if any call for the id asks for it.
/// Each registrar is given the recipe type once.
pub(crate) fn register_addon_basin_type(
    r: &mut dyn crate::platform::Registrar,
    id: &str,
    press: bool,
) {
    {
        let mut types = ADDON_BASIN_TYPES.write().unwrap_or_else(|e| e.into_inner());
        match types.iter_mut().find(|entry| entry.id == id) {
            Some(existing) => existing.press |= press,
            None => types.push(AddonBasinType {
                id: id.to_owned(),
                press,
            }),
        }
    }
    declare_type(r, id);
}

/// Registers recipe type `id` and its raw JSON serializer with `r`, once per registrar.
pub(super) fn declare_type(r: &mut dyn crate::platform::Registrar, id: &str) {
    let address = registrar_id(&*r);
    let mut with = REGISTERED_WITH.lock().unwrap_or_else(|e| e.into_inner());
    if with.iter().any(|(name, a)| name == id && *a == address) {
        return;
    }
    r.register_recipe_type(id);
    r.register_raw_recipe_serializer(id, id);
    with.push((id.to_owned(), address));
}

pub(crate) fn addon_basin_types() -> Vec<AddonBasinType> {
    ADDON_BASIN_TYPES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Declares Create's recipe types and their serializers, which read a file as its JSON.
pub fn register(r: &mut dyn crate::platform::Registrar) {
    super::addon_recipes::reset();
    super::assembly_steps::reset();
    ADDON_BASIN_TYPES
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    REGISTERED_WITH
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    for id in SERIALIZERS {
        r.register_recipe_type(id);
        r.register_raw_recipe_serializer(id, id);
    }
    super::special_crafting::register(r);
}

fn item_name(host: &dyn ReloadContext, item: crate::platform::ItemKey) -> String {
    host.item_key_id(item)
        .map(str::to_owned)
        .unwrap_or_default()
}

/// Whether machines may use a loaded recipe (`shouldIgnoreInAutomation`), by its file's serializer.
fn automatable(r: &crate::platform::Recipe, ignored: &[String]) -> bool {
    let serializer = r.json["type"].as_str().unwrap_or(&r.kind);
    !ignored_in_automation(&r.id, serializer, ignored)
}

/// The crafting recipes of serializer `serializer` that machines may use, which leave the
/// serializers `ignored` alone, as [`crafting_of`] lists them.
pub fn automatable_crafting_of(
    host: &(impl RecipesHost + ?Sized),
    serializer: &str,
    ignored: &[String],
) -> Vec<crate::platform::Recipe> {
    let mut found = crafting_of(host, serializer);
    found.retain(|r| automatable(r, ignored));
    found
}

/// `MechanicalPressBlockEntity.canCompress`: whether a crafting recipe takes 4 or 9 of the same
/// and nothing else. A shaped one with a hole in it counts the hole.
fn can_compress(r: &crate::platform::Recipe) -> bool {
    let cells = r.json["pattern"].as_array().map(|rows| {
        // The game cuts the blank rows and columns round a pattern away (`ShapedRecipePattern.shrink`).
        let filled: Vec<(usize, usize)> = (rows.iter().filter_map(Value::as_str).enumerate())
            .flat_map(|(y, row)| (row.chars().enumerate()).map(move |(x, c)| (x, y, c)))
            .filter_map(|(x, y, c)| (c != ' ').then_some((x, y)))
            .collect();
        let span = |of: fn(&(usize, usize)) -> usize| {
            let (low, high) = (filled.iter().map(of).min(), filled.iter().map(of).max());
            low.zip(high).map_or(0, |(low, high)| high - low + 1)
        };
        span(|cell| cell.0) * span(|cell| cell.1)
    });
    matches!(r.ingredients.len(), 4 | 9)
        && r.rule.is_none()
        && cells.is_none_or(|cells| cells == r.ingredients.len())
        && r.ingredients.windows(2).all(|w| w[0].order == w[1].order)
}

/// The crafting recipes whose file is of serializer `serializer` (`minecraft:crafting_shaped`,
/// `minecraft:crafting_shapeless`): the game lists every crafting serializer's recipes under
/// `minecraft:crafting`.
pub fn crafting_of(
    host: &(impl RecipesHost + ?Sized),
    serializer: &str,
) -> Vec<crate::platform::Recipe> {
    host.recipes_of_type("minecraft:crafting")
        .iter()
        .filter(|r| r.json["type"].as_str() == Some(serializer))
        .cloned()
        .collect()
}

struct PublishedRecipes {
    books: Recipes,
    basin_indexes: RefCell<HashMap<Vec<String>, Rc<BasinIndex>>>,
}

thread_local! {
    static RECIPES: RefCell<Option<PublishedRecipes>> = const { RefCell::new(None) };
    static VERSION: Cell<u64> = const { Cell::new(0) };
}

/// The number of the recipes in force, each set read having its own; None while there are none.
pub fn version() -> Option<u64> {
    ready().then(|| VERSION.get())
}

fn replace(books: Recipes) {
    VERSION.set(VERSION.get() + 1);
    RECIPES.with_borrow_mut(|r| {
        *r = Some(PublishedRecipes {
            books,
            basin_indexes: RefCell::default(),
        });
    });
}

/// Runs `f` on the recipes in force; None before they are read or without Create's data.
pub fn with<R>(f: impl FnOnce(&Recipes) -> R) -> Option<R> {
    RECIPES.with_borrow(|r| r.as_ref().map(|published| f(&published.books)))
}

/// Whether there are recipes to run (Create's data is installed and has been read).
pub fn ready() -> bool {
    RECIPES.with_borrow(Option::is_some)
}

/// Forgets the recipes (the world closed).
pub fn clear() {
    RECIPES.with_borrow_mut(|r| *r = None);
}

/// Installs empty books in a test, so a machine's turn runs without Create's data (thread-local:
/// one test's install reaches no other).
#[cfg(test)]
pub fn install_empty() {
    let book = || Book::new(Vec::new());
    replace(Recipes {
        stonecutting: 0,
        mixed_as: HashMap::new(),
        milling: book(),
        pressing: book(),
        crushing: book(),
        cutting: book(),
        mixing: Vec::new(),
        compacting: Vec::new(),
        basin_types: HashMap::new(),
        addon_basin: HashMap::new(),
        addon_processing: HashMap::new(),
        splashing: book(),
        haunting: book(),
        smoking: book(),
        smelting: book(),
        blasting: book(),
        deploying: Vec::new(),
        manual_application: Vec::new(),
        emptying: Vec::new(),
        filling: Vec::new(),
        sequenced: Vec::new(),
        sequenced_json: HashMap::new(),
        mechanical_crafting: Vec::new(),
        polishing: book(),
        firework_rockets: Vec::new(),
        ignored: Vec::new(),
        ignored_crafting: HashSet::new(),
        squares: Vec::new(),
    });
}

/// The book an API query of `recipe_type` reads: Create's effective mixing and compacting books
/// (shapeless/potion mixing, addon press types), or a basin type as loaded.
fn book_of<'a>(r: &'a Recipes, recipe_type: &str) -> Option<&'a [basin::Recipe]> {
    match recipe_type {
        "create:mixing" => Some(&r.mixing),
        "create:compacting" => Some(&r.compacting),
        _ => r.basin_types.get(recipe_type).map(Vec::as_slice),
    }
}

/// All loaded recipes for `recipe_type` (`create:basin`, `create:compacting`, `create:mixing`, or
/// a registered addon basin recipe type); `None` when recipes aren't ready or the type is unknown.
pub(crate) fn with_basin_book<R>(
    recipe_type: &str,
    f: impl FnOnce(&[basin::Recipe]) -> R,
) -> Option<R> {
    with(|r| book_of(r, recipe_type).map(f)).flatten()
}

/// One loaded basin recipe by type and id.
pub(crate) fn find_basin_recipe(recipe_type: &str, recipe_id: &str) -> Option<basin::Recipe> {
    with(|r| {
        book_of(r, recipe_type)?
            .iter()
            .find(|recipe| recipe.id == recipe_id)
            .cloned()
    })
    .flatten()
}

struct BasinIndex {
    /// The types the index was built over, sorted and without repeats.
    keys: Vec<String>,
    /// For each recipe id, every book it is in: the index into `keys`, and the recipe there.
    entries: Vec<Vec<(usize, usize)>>,
    trie: basin::RecipeTrie,
}

pub(super) struct BasinBooks<'recipes, 'types> {
    types: &'types [&'types str],
    books: Vec<&'recipes [basin::Recipe]>,
    indexes: &'recipes RefCell<HashMap<Vec<String>, Rc<BasinIndex>>>,
}

impl<'recipes, 'types> BasinBooks<'recipes, 'types> {
    fn index(&self) -> Rc<BasinIndex> {
        // The order and repeats of the types do not make another index: it is built over their
        // set, and a query picks the first type it asked for.
        let mut key: Vec<String> = self.types.iter().map(|kind| (*kind).to_owned()).collect();
        key.sort();
        key.dedup();
        self.indexes
            .borrow_mut()
            .entry(key.clone())
            .or_insert_with(|| {
                let books: Vec<&[basin::Recipe]> = key
                    .iter()
                    .filter_map(|kind| {
                        let at = self.types.iter().position(|t| *t == kind.as_str())?;
                        self.books.get(at).copied()
                    })
                    .collect();
                let mut at: HashMap<&str, usize> = HashMap::new();
                let mut entries: Vec<Vec<(usize, usize)>> = Vec::new();
                for (book, recipes) in books.iter().enumerate() {
                    for (index, recipe) in recipes.iter().enumerate() {
                        match at.get(recipe.id.as_str()) {
                            Some(&entry) => entries[entry].push((book, index)),
                            None => {
                                at.insert(recipe.id.as_str(), entries.len());
                                entries.push(vec![(book, index)]);
                            }
                        }
                    }
                }
                let trie = basin::RecipeTrie::new(entries.len(), |i| {
                    let (book, recipe) = entries[i][0];
                    &books[book][recipe]
                });
                Rc::new(BasinIndex {
                    keys: key,
                    entries,
                    trie,
                })
            })
            .clone()
    }

    pub(super) fn matching(
        &self,
        slots: &[Slot],
        tanks: &basin::Tanks,
        cx: &basin::Context,
    ) -> Vec<(&'types str, &'recipes basin::Recipe)> {
        let index = self.index();
        let entry = |i: usize| {
            // The first type the query asked for that has this recipe (`BasinIndex` is shared
            // between the same set of types in any order).
            let at = index.entries[i]
                .iter()
                .min_by_key(|&&(book, _)| {
                    self.types
                        .iter()
                        .position(|t| *t == index.keys[book])
                        .unwrap_or(usize::MAX)
                })
                .copied()
                .unwrap_or((0, 0));
            let asked = self
                .types
                .iter()
                .position(|t| *t == index.keys[at.0])
                .unwrap_or(0);
            (self.types[asked], &self.books[asked][at.1])
        };
        index
            .trie
            .matching(|i| entry(i).1, slots, tanks, cx)
            .into_iter()
            .map(entry)
            .collect()
    }
}

pub(super) fn with_basin_books<R>(
    types: &[&str],
    f: impl FnOnce(BasinBooks<'_, '_>) -> R,
) -> Option<R> {
    RECIPES.with_borrow(|r| {
        let published = r.as_ref()?;
        let books = types
            .iter()
            .map(|kind| book_of(&published.books, kind))
            .collect::<Option<_>>()?;
        Some(f(BasinBooks {
            types,
            books,
            indexes: &published.basin_indexes,
        }))
    })
}

#[cfg(test)]
pub(crate) fn set_test_recipes(next: Recipes) {
    replace(next);
}

#[cfg(test)]
pub(super) fn install_ignored(ignored: Vec<String>) {
    install_empty();
    RECIPES.with_borrow_mut(|r| r.as_mut().unwrap().books.ignored = ignored);
}

/// Installs `create:emptying` recipes alone in a test: each item and the fluid it gives.
#[cfg(test)]
pub(crate) fn install_emptying(recipes: &[(&str, tank::Fluid)]) {
    install_empty();
    RECIPES.with_borrow_mut(|r| {
        let books = &mut r.as_mut().unwrap().books;
        books.emptying = recipes
            .iter()
            .map(|(item, fluid)| {
                let e = drain::Emptying {
                    fluid: *fluid,
                    amount: 250,
                    leftover: None,
                };
                ((*item).to_owned(), e)
            })
            .collect();
    });
}

/// `assembly` beside the recipes a test set.
#[cfg(test)]
pub(crate) fn add_test_sequenced(assembly: sequenced::Assembly) {
    RECIPES.with_borrow_mut(|r| r.as_mut().unwrap().books.sequenced.push(assembly));
}

/// Adds `create:filling` recipes to those installed in a test.
#[cfg(test)]
pub(crate) fn add_test_filling(recipes: impl IntoIterator<Item = spout::Filling>) {
    RECIPES.with_borrow_mut(|r| r.as_mut().unwrap().books.filling.extend(recipes));
}

#[cfg(test)]
pub(crate) fn clear_addon_basin_types_for_test() {
    ADDON_BASIN_TYPES
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    REGISTERED_WITH
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

/// Reads every book from the server's recipes in force and replaces the old ones at once.
/// None at all when Create's milling and pressing recipes are missing (its data isn't there).
pub fn publish(host: &dyn ReloadContext) {
    forms::begin();
    let milling = read_book(host, "create:milling");
    let pressing = read_book(host, "create:pressing");
    if milling.is_empty() && pressing.is_empty() {
        clear();
        return;
    }
    // `RuntimeDataGenerator`'s recipes (wood cutting, concrete washing), made from the items.
    let items: Vec<String> = host
        .item_keys()
        .into_iter()
        .map(|k| item_name(host, k))
        .collect();
    let mut cutting = read_book(host, "create:cutting").recipes;
    cutting.extend(runtime_data::cutting(&items));
    let made = super::addon_recipes::convert(host);
    cutting.extend(made.cutting);
    // `SawBlockEntity.getRecipes`: `shouldIgnoreInAutomation`.
    let ignored = super::automation::ignored(host);
    cutting.retain(|r| !ignored_in_automation(&r.id, "create:cutting", &ignored));
    let own = cutting.len();
    if !ignored_in_automation("", "minecraft:stonecutting", &ignored) {
        cutting.extend(read_stonecutting(host));
    }
    let stonecutting = cutting.len() - own;
    let mut splashing = read_book(host, "create:splashing").recipes;
    splashing.extend(runtime_data::splashing(&items));
    let create_compacting = read_basin(host, "create:compacting");
    let create_mixing = read_basin(host, "create:mixing");
    let create_basin = read_basin(host, "create:basin");
    let mut compacting = create_compacting.clone();
    let mut basin_types = HashMap::from([
        ("create:basin".to_owned(), create_basin),
        ("create:compacting".to_owned(), create_compacting),
        ("create:mixing".to_owned(), create_mixing.clone()),
    ]);
    let mut addon_basin = HashMap::new();
    for addon in addon_basin_types() {
        // Fetched once per type: the books and the JSON are read from the same list.
        let files = host.recipes_of_type(&addon.id);
        let loaded = basin_of(host, files.iter());
        let json: HashMap<&str, &crate::platform::Recipe> =
            files.iter().map(|raw| (raw.id.as_str(), raw)).collect();
        for recipe in &loaded {
            if let Some(raw) = json.get(recipe.id.as_str()) {
                addon_basin.insert(
                    recipe.id.clone(),
                    AddonRecipe {
                        recipe_type: addon.id.clone(),
                        json: raw.json.to_string(),
                    },
                );
            }
        }
        if addon.press {
            compacting.extend(loaded.iter().cloned());
        }
        basin_types.insert(addon.id, loaded);
    }
    let mut mixing = create_mixing;
    let mut mixed_as = HashMap::new();
    let potions = read_potion_mixing(host).into_iter();
    let potions = potions.map(|r| (r, MixedAs::Potion));
    for (recipe, how) in read_shapeless_mixing(host, &ignored)
        .into_iter()
        .chain(potions)
    {
        mixed_as.insert(mixing.len(), how);
        mixing.push(recipe);
    }
    let (sequenced, sequenced_json) = read_sequenced(host);
    let crafting = host.recipes_of_type("minecraft:crafting");
    let next = Recipes {
        milling,
        pressing,
        crushing: read_book(host, "create:crushing"),
        cutting: Book::new(cutting),
        stonecutting,
        mixing,
        mixed_as,
        compacting,
        basin_types,
        addon_basin,
        addon_processing: super::addon_recipes::read_types(host),
        splashing: Book::new(splashing),
        haunting: read_book(host, "create:haunting"),
        smoking: read_cooking(host, "minecraft:smoking"),
        smelting: read_cooking(host, "minecraft:smelting"),
        blasting: read_cooking(host, "minecraft:blasting"),
        deploying: read_application(host, "create:deploying", false)
            .into_iter()
            .chain(made.deploying)
            .chain(read_application(host, "create:item_application", false))
            .collect(),
        manual_application: read_application(host, "create:item_application", true),
        emptying: read_emptying(host),
        filling: read_filling(host),
        sequenced,
        sequenced_json,
        mechanical_crafting: read_mechanical_crafting(host),
        polishing: read_book(host, "create:sandpaper_polishing"),
        firework_rockets: crafting_of(host, "minecraft:crafting_special_firework_rocket")
            .into_iter()
            .map(|r| r.id)
            .collect(),
        ignored_crafting: crafting
            .iter()
            .filter(|r| !automatable(r, &ignored))
            .map(|r| r.id.clone())
            .collect(),
        squares: crafting
            .iter()
            .filter(|r| can_compress(r) && automatable(r, &ignored))
            .cloned()
            .collect(),
        ignored,
    };
    replace(next);
    forms::log_left();
}

/// An ingredient's items in its order, from recipe-file JSON.
pub(super) fn ingredient(host: &dyn ReloadContext, json: &Value) -> Read<Vec<String>> {
    forms::items(host, json, &|i| item_name(host, i), Components::Refused)
}

/// A result stack from recipe-file JSON.
pub(super) fn result(host: &dyn ReloadContext, json: &Value) -> Read<ItemStack> {
    host.recipe_result(&json.to_string())
        .ok()
        .flatten()
        .ok_or_else(|| forms::no_result(host, json))
}

/// The item a result names, none for one this game lacks (`ProcessingOutput.CODEC`).
fn made_of(host: &dyn ReloadContext, json: &Value) -> Read<Option<String>> {
    match result(host, json) {
        Ok(stack) => Ok(Some(stack_name(host, &stack))),
        Err(LeftOut::Missing(_)) => Ok(None),
        Err(why) => Err(why),
    }
}

/// The item a filling or emptying file's `results` make, with its count and chance: none, as in
/// Java, when they list none or one this game lacks (`ProcessingOutput.CODEC`).
fn made_by(host: &dyn ReloadContext, results: &[Value]) -> Read<Option<Output>> {
    let Some(o) = results.iter().find(|o| !forms::is_fluid_result(o)) else {
        return Ok(None);
    };
    match output(host, o) {
        Ok(made) => Ok(Some(made)),
        Err(LeftOut::Missing(_)) => Ok(None),
        Err(why) => Err(why),
    }
}

fn output(host: &dyn ReloadContext, o: &Value) -> Read<Output> {
    let stack = result(host, o)?;
    Ok(Output {
        item: stack_name(host, &stack),
        count: stack.count().min(255) as u8,
        chance: chance(o)?,
    })
}

/// A result as the engine names a stack (`items::key_of`), its components with it: what is made
/// has them.
fn stack_name(host: &dyn ReloadContext, stack: &ItemStack) -> String {
    let id = item_name(host, stack.item());
    let mut components = stack
        .components()
        .map(|c| c.as_nbt().clone())
        .unwrap_or_default();
    if stack.is_damaged() {
        components.insert("minecraft:damage".into(), Tag::Int(stack.damage() as i32));
    }
    if components.is_empty() {
        return id;
    }
    // In the order `ItemStack::to_nbt` puts them, which the name is of.
    let mut nbt = Compound::new();
    nbt.insert("id".into(), Tag::String(id.as_str().into()));
    nbt.insert("count".into(), Tag::Int(1));
    nbt.insert("components".into(), Tag::Compound(components));
    crate::glue::logistics::names::from_nbt(&nbt)
}

/// A result's `chance`, 1 when it has none; Create refuses the file of one that isn't above 0
/// (`ExtraCodecs.POSITIVE_FLOAT`).
pub(super) fn chance(o: &Value) -> Read<f32> {
    match &o["chance"] {
        Value::Null => Ok(1.0),
        chance => chance
            .as_f64()
            .map(|c| c as f32)
            .filter(|c| c.is_finite() && *c > 0.0)
            .ok_or_else(|| LeftOut::Refused(format!("the `chance` {chance} isn't above 0"))),
    }
}

/// A file's list `key`.
pub(super) fn list<'a>(json: &'a Value, key: &str) -> Read<&'a Vec<Value>> {
    json[key]
        .as_array()
        .ok_or_else(|| LeftOut::Refused(format!("it has no `{key}`")))
}

/// Whether recipe file `r` keeps to its type's `limits`; one that doesn't isn't loaded, and the
/// log says why (`ProcessingRecipe.validate`).
pub(super) fn within(limits: &Limits, r: &crate::platform::Recipe) -> bool {
    let json = &*r.json;
    let count = |list: &str, is_fluid: fn(&Value) -> bool, fluids: bool| {
        json[list]
            .as_array()
            .map_or(0, |l| l.iter().filter(|v| is_fluid(v) == fluids).count())
    };
    let heat = json["heat_requirement"].as_str();
    let errors = limits.errors(&Limits {
        inputs: count("ingredients", forms::is_fluid, false),
        outputs: count("results", forms::is_fluid_result, false),
        fluid_inputs: count("ingredients", forms::is_fluid, true),
        fluid_outputs: count("results", forms::is_fluid_result, true),
        duration: processing_time(json) > 0,
        heat: heat.is_some_and(|h| h != "none"),
    });
    if !errors.is_empty() {
        let why = format!("it has {}", errors.join(", "));
        forms::leave(&r.id, LeftOut::Refused(why));
    }
    errors.is_empty()
}

/// The files of `kind`, one of Create's types, that keep to its limits.
fn files_of<'a>(
    kind: &str,
    files: &'a [crate::platform::Recipe],
) -> impl Iterator<Item = &'a crate::platform::Recipe> {
    let limits = Limits::of_create(kind);
    files
        .iter()
        .filter(move |r| limits.is_none_or(|limits| within(&limits, r)))
}

/// A recipe file's `processing_time`, 0 when it has none.
pub(super) fn processing_time(json: &Value) -> i32 {
    json["processing_time"].as_i64().unwrap_or(0) as i32
}

/// A recipe file's `ingredients`, each the items it takes.
fn ingredients(host: &dyn ReloadContext, json: &Value) -> Read<Vec<Vec<String>>> {
    list(json, "ingredients")?
        .iter()
        .map(|i| ingredient(host, i))
        .collect()
}

/// A recipe's fluid ingredient (`SizedFluidIngredient`): a fluid by id, or a tag, any fluid in
/// it matching (`SizedFluidIngredient.test`), its members read now (`tags`, `fluids`).
pub(super) fn recipe_ingredient(
    host: &dyn ReloadContext,
    json: &Value,
) -> Read<(tank::Ingredient, u32)> {
    ingredient_with(json, |tag| tag_fluids(host, tag))
}

fn ingredient_with(
    json: &Value,
    members: impl FnOnce(&str) -> Vec<String>,
) -> Read<(tank::Ingredient, u32)> {
    let amount = forms::fluid_amount(json)?;
    if let Some(tag) = forms::fluid_tag(json) {
        let tag = tank::learn_tag(tag, members(tag));
        return Ok((tank::Ingredient::Tag(tag), amount));
    }
    Ok((tank::Ingredient::Fluid(fluid_named(json)?), amount))
}

/// The ids of the fluids in tag `tag`: none for a tag the game doesn't bind (`Missing`), and
/// read again with a later level tick while its tags are unavailable ([`read_pending_tags`]).
fn tag_fluids(host: &dyn ReloadContext, tag: &str) -> Vec<String> {
    let read = read_tag(
        host.tags(),
        &|f| host.fluid_key_id(f).map(str::to_owned),
        tag,
    );
    if read.is_none() {
        PENDING_TAGS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(tag.to_owned());
    }
    read.unwrap_or_default()
}

fn read_tag(
    tags: &dyn crate::platform::Tags,
    id: &dyn Fn(crate::platform::FluidKey) -> Option<String>,
    tag: &str,
) -> Option<Vec<String>> {
    let Some(key) = Identifier::parse(tag).ok().and_then(|t| tags.key(&t)) else {
        return Some(Vec::new());
    };
    match tags.fluids(key.typed()) {
        crate::platform::TagMembers::Members(fluids) => {
            Some(fluids.into_iter().filter_map(id).collect())
        }
        crate::platform::TagMembers::Missing => Some(Vec::new()),
        _ => None,
    }
}

static PENDING_TAGS: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Reads the recipe fluid tags whose members were unavailable when the recipes were read.
pub(crate) fn read_pending_tags(host: &dyn crate::platform::Host) {
    let mut pending = PENDING_TAGS.lock().unwrap_or_else(|e| e.into_inner());
    if pending.is_empty() {
        return;
    }
    pending.retain(|tag| {
        match read_tag(
            host.tags(),
            &|f| {
                use crate::glue::names::Named as _;
                Some(f.name(host)).filter(|n| !n.is_empty())
            },
            tag,
        ) {
            Some(members) => {
                tank::learn_tag(tag, members);
                false
            }
            None => true,
        }
    });
}

/// A result's fluid and its amount.
pub(super) fn recipe_fluid(json: &Value) -> Read<(tank::Fluid, u32)> {
    Ok((fluid_named(json)?, forms::fluid_amount(json)?))
}

/// The one fluid a result or an ingredient names.
fn fluid_named(json: &Value) -> Read<tank::Fluid> {
    let of_list = |l: &'_ Value| match l.as_array().map(Vec::as_slice) {
        Some([Value::String(only)]) => Some(only.clone()),
        _ => l.as_str().map(str::to_owned),
    };
    let id = of_list(&json["fluid"])
        .or_else(|| of_list(&json["id"]))
        .or_else(|| of_list(&json["fluids"]))
        .ok_or_else(|| LeftOut::Refused(format!("the fluid {json} isn't read")))?;
    let unknown = || LeftOut::Missing(format!("no fluid \"{id}\""));
    // A potion fluid named by its components (`neoforge:components`: the potion and its
    // bottle, `DataComponentFluidIngredient`), as the spout's glowstone, redstone and
    // gunpowder recipes take.
    if id == "create:potion" {
        let c = &json["components"];
        let potion = c["minecraft:potion_contents"]["potion"]
            .as_str()
            .ok_or_else(|| LeftOut::Refused(format!("the potion {json} isn't named")))?;
        let bottle = match c["create:potion_fluid_bottle_type"]
            .as_str()
            .unwrap_or("regular")
        {
            "splash" => tank::Bottle::Splash,
            "lingering" => tank::Bottle::Lingering,
            _ => tank::Bottle::Regular,
        };
        return tank::Potion::of(potion, bottle)
            .map(tank::Fluid::Potion)
            .ok_or_else(|| LeftOut::Missing(format!("no potion \"{potion}\"")));
    }
    if json["components"]
        .as_object()
        .is_some_and(|c| !c.is_empty())
    {
        let why = format!("a fluid's `components` are only read for a potion: {json}");
        return Err(LeftOut::Refused(why));
    }
    tank::Fluid::of_registry_id(&id).ok_or_else(unknown)
}

fn read_book(host: &dyn ReloadContext, kind: &str) -> Book {
    let files = host.recipes_of_type(kind);
    Book::new(
        files_of(kind, &files)
            .filter_map(|r| forms::kept(&r.id, processing_of(host, r)))
            .collect(),
    )
}

/// A `ProcessingRecipe` file of items alone.
pub(super) fn processing_of(host: &dyn ReloadContext, r: &crate::platform::Recipe) -> Read<Recipe> {
    let json = &*r.json;
    let results = list(json, "results")?
        .iter()
        .map(|o| output(host, o))
        .collect::<Read<Vec<_>>>()?;
    Ok(Recipe {
        id: r.id.clone(),
        ingredients: ingredients(host, json)?,
        results,
        time: processing_time(json),
    })
}

/// A vanilla cooking recipe type (`minecraft:smelting`) as a book: its one ingredient, its one
/// result, as the game parsed them.
fn read_cooking(host: &dyn ReloadContext, kind: &str) -> Book {
    let recipes = host
        .recipes_of_type(kind)
        .iter()
        .filter_map(|r| {
            let input = r.ingredients.first()?;
            let out = r.results.first()?;
            Some(Recipe {
                id: r.id.clone(),
                ingredients: vec![input.order.clone()],
                results: vec![Output {
                    item: stack_name(host, out),
                    count: out.count().min(255) as u8,
                    chance: 1.0,
                }],
                time: 0,
            })
        })
        .collect();
    Book::new(recipes)
}

/// `SawBlockEntity.getRecipes` with `allowStonecuttingOnSaw`: vanilla's stonecutting recipes
/// cut on a saw too, after Create's cutting ones, each 50 ticks (`start`: only a cutting
/// recipe has its own time).
fn read_stonecutting(host: &dyn ReloadContext) -> Vec<Recipe> {
    host.recipes_of_type("minecraft:stonecutting")
        .iter()
        .filter(|r| can_be_automated(&r.id))
        .filter_map(|r| {
            let Some(RecipeRule::Stonecutting { input, result }) = &r.rule else {
                return None;
            };
            Some(Recipe {
                id: r.id.clone(),
                ingredients: vec![input.order.clone()],
                results: vec![Output {
                    item: stack_name(host, result),
                    count: result.count().min(64) as u8,
                    chance: 1.0,
                }],
                time: 50,
            })
        })
        .collect()
}

/// `MechanicalMixerBlockEntity.matchStaticFilters`: shapeless crafting recipes of more than one
/// ingredient mix in a basin too, after Create's own; those of 4 or 9 of the same are the press's
/// (`canCompress`) as long as it may.
fn read_shapeless_mixing(
    host: &dyn ReloadContext,
    ignored: &[String],
) -> Vec<(basin::Recipe, MixedAs)> {
    let mut found = Vec::new();
    for r in automatable_crafting_of(host, "minecraft:crafting_shapeless", ignored) {
        if r.ingredients.len() < 2 {
            continue;
        }
        let ingredients: Vec<Vec<String>> = r.ingredients.iter().map(|i| i.order.clone()).collect();
        let same = ingredients.windows(2).all(|w| w[0] == w[1]);
        let how = match same && matches!(ingredients.len(), 4 | 9) {
            true => MixedAs::Square,
            false => MixedAs::Shapeless,
        };
        let Some(out) = r.results.first() else {
            continue;
        };
        let recipe = basin::Recipe {
            id: r.id.clone(),
            ingredients,
            results: vec![Output {
                item: stack_name(host, out),
                count: out.count().min(64) as u8,
                chance: 1.0,
            }],
            time: 0,
            heat: Default::default(),
            fluids: Vec::new(),
            fluid_results: Vec::new(),
        };
        found.push((recipe, how));
    }
    found
}

/// `PotionMixingRecipes` (`allowBrewingInMixer`): each brewing recipe from one
/// potion bottle to another (`minecraft:brewing`, which the game reads from data, its potion,
/// splash and lingering ones listed apiece) as a heated mixing recipe, its reagent with
/// 1000 mB of the potion fluid it starts from making 1000 mB of the one it ends at (a regular
/// water bottle's is water).
fn read_potion_mixing(host: &dyn ReloadContext) -> Vec<basin::Recipe> {
    use create_engine::tank::{potion_fluid, potion_item};
    let mut found = Vec::new();
    for r in host.recipes_of_type("minecraft:brewing").iter() {
        let json = &*r.json;
        let (Some(from_item), Some(to_item)) = (
            json["input"]["item"].as_str(),
            json["output"]["id"].as_str(),
        ) else {
            continue;
        };
        let Some(to_potion) =
            json["output"]["components"]["minecraft:potion_contents"]["potion"].as_str()
        else {
            continue;
        };
        let Some(to) = potion_fluid(&potion_item(to_item, to_potion)) else {
            continue;
        };
        // A brewing reagent names its items as `item` (an id, a `#tag` or a list).
        let Ok(reagent) = ingredient(host, &json["reagent"]["item"]) else {
            continue;
        };
        let potions: Vec<&str> = match &json["input"]["potion_contents"]["potions"] {
            Value::String(s) => vec![s.as_str()],
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        for from_potion in potions {
            let Some(from) = potion_fluid(&potion_item(from_item, from_potion)) else {
                continue;
            };
            found.push(basin::Recipe {
                id: r.id.clone(),
                ingredients: vec![reagent.clone()],
                results: Vec::new(),
                time: 0,
                heat: basin::HeatReq::Heated,
                fluids: vec![(tank::Ingredient::Fluid(from), 1000)],
                fluid_results: vec![(to, 1000)],
            });
        }
    }
    found
}

/// One of Create's basin recipe types: item and fluid ingredients and results, with its `heat_requirement`.
fn read_basin(host: &dyn ReloadContext, kind: &str) -> Vec<basin::Recipe> {
    basin_of(host, files_of(kind, &host.recipes_of_type(kind)))
}

/// The basin recipes of files already fetched.
fn basin_of<'a>(
    host: &dyn ReloadContext,
    files: impl Iterator<Item = &'a crate::platform::Recipe>,
) -> Vec<basin::Recipe> {
    files
        .filter_map(|r| {
            let read = parse_basin_recipe(
                &r.id,
                &r.json,
                &mut |i| ingredient(host, i),
                &mut |i| recipe_ingredient(host, i),
                &mut |o| output(host, o),
            );
            forms::kept(&r.id, read)
        })
        .collect()
}

fn parse_basin_recipe(
    id: &str,
    json: &Value,
    item_ingredient: &mut impl FnMut(&Value) -> Read<Vec<String>>,
    fluid_ingredient: &mut impl FnMut(&Value) -> Read<(tank::Ingredient, u32)>,
    item_output: &mut impl FnMut(&Value) -> Read<Output>,
) -> Read<basin::Recipe> {
    let mut ingredients = Vec::new();
    let mut fluids = Vec::new();
    for i in list(json, "ingredients")? {
        if forms::is_fluid(i) {
            fluids.push(fluid_ingredient(i)?);
        } else {
            ingredients.push(item_ingredient(i)?);
        }
    }
    let mut results = Vec::new();
    let mut fluid_results = Vec::new();
    for o in list(json, "results")? {
        if forms::is_fluid_result(o) {
            fluid_results.push(recipe_fluid(o)?);
            continue;
        }
        results.push(item_output(o)?);
    }
    Ok(basin::Recipe {
        id: id.to_owned(),
        ingredients,
        results,
        // The JSON int is an i32 in Java: a larger or negative value never wraps around.
        time: json["processing_time"]
            .as_i64()
            .map_or(0, |t| t.clamp(0, i64::from(i32::MAX)) as i32),
        heat: basin::HeatReq::read(json["heat_requirement"].as_str()),
        fluids,
        fluid_results,
    })
}

/// `ItemApplicationRecipe`s: the item worked on, the one held, the results; `_manual_only`
/// ones left out (`CAN_BE_AUTOMATED`).
fn read_application(host: &dyn ReloadContext, kind: &str, manual: bool) -> Vec<deployer::Recipe> {
    files_of(kind, &host.recipes_of_type(kind))
        .filter(|r| manual || can_be_automated(&r.id))
        .filter_map(|r| forms::kept(&r.id, application_of(host, r)))
        .collect()
}

/// An `ItemApplicationRecipe` file.
pub(super) fn application_of(
    host: &dyn ReloadContext,
    r: &crate::platform::Recipe,
) -> Read<deployer::Recipe> {
    let json = &*r.json;
    let [target, tool, ..] = &list(json, "ingredients")?[..] else {
        return Err(LeftOut::Refused(
            "it has fewer than two `ingredients`".into(),
        ));
    };
    let target = ingredient(host, target)?;
    let tool = ingredient(host, tool)?;
    let results = list(json, "results")?
        .iter()
        .map(|o| output(host, o))
        .collect::<Read<Vec<_>>>()?;
    Ok(deployer::Recipe {
        id: r.id.clone(),
        target,
        tool,
        results,
        keep_held: json["keep_held_item"].as_bool().unwrap_or(false),
    })
}

/// `create:emptying`: each item its fluid and what is left of it.
fn read_emptying(host: &dyn ReloadContext) -> Vec<(String, drain::Emptying)> {
    let kind = "create:emptying";
    files_of(kind, &host.recipes_of_type(kind))
        .filter_map(|r| forms::kept(&r.id, emptying_of(host, &r.json)))
        .flatten()
        .collect()
}

fn emptying_of(host: &dyn ReloadContext, json: &Value) -> Read<Vec<(String, drain::Emptying)>> {
    let results = list(json, "results")?;
    let items = ingredient(host, &json["ingredients"][0])?;
    let (fluid, amount) = results
        .iter()
        .find(|o| forms::is_fluid_result(o))
        .ok_or_else(|| LeftOut::Refused("it has no fluid in its `results`".into()))
        .and_then(recipe_fluid)?;
    let leftover = made_by(host, results)?;
    let emptying = drain::Emptying {
        fluid,
        amount,
        leftover,
    };
    Ok(items
        .into_iter()
        .map(|item| (item, emptying.clone()))
        .collect())
}

/// `create:filling`: an item and a fluid, in either order, what it becomes.
fn read_filling(host: &dyn ReloadContext) -> Vec<spout::Filling> {
    let kind = "create:filling";
    files_of(kind, &host.recipes_of_type(kind))
        .filter_map(|r| forms::kept(&r.id, filling_of(host, &r.json)))
        .flatten()
        .collect()
}

fn filling_of(host: &dyn ReloadContext, json: &Value) -> Read<Vec<spout::Filling>> {
    let all = list(json, "ingredients")?;
    let one = |fluid: bool| {
        all.iter()
            .find(|i| forms::is_fluid(i) == fluid)
            .ok_or_else(|| {
                let what = if fluid { "fluid" } else { "item" };
                LeftOut::Refused(format!("it has no {what} in its `ingredients`"))
            })
    };
    let name = |i| item_name(host, i);
    let items = forms::items(host, one(false)?, &name, Components::Read)?;
    let (fluid, amount) = recipe_ingredient(host, one(true)?)?;
    let made = made_by(host, list(json, "results")?)?;
    Ok(items
        .into_iter()
        .map(|item| spout::Filling {
            item,
            fluid,
            amount,
            result: made.clone(),
        })
        .collect())
}

/// `create:sequenced_assembly` (`SequencedAssemblyRecipeSerializer`): the starting items, the
/// transitional item, the steps ([`read_steps`]), the loops (1 unset) and the weighted results.
/// With them, each recipe's steps as JSON text, by its id. A recipe Create refuses isn't loaded, and
/// the log says why.
fn read_sequenced(
    host: &dyn ReloadContext,
) -> (Vec<sequenced::Assembly>, HashMap<String, Vec<String>>) {
    let mut texts = HashMap::new();
    let read = host
        .recipes_of_type("create:sequenced_assembly")
        .iter()
        .filter_map(|r| {
            let (assembly, steps) = forms::kept(&r.id, read_assembly(host, &r.id, &r.json))?;
            texts.insert(r.id.clone(), steps);
            Some(assembly)
        })
        .collect();
    (read, texts)
}

/// The sequenced assembly `json` and its steps' JSON text, or why there is none.
pub(super) fn read_assembly(
    host: &dyn ReloadContext,
    id: &str,
    json: &Value,
) -> Read<(sequenced::Assembly, Vec<String>)> {
    use sequenced::{Assembly, Outcome};
    if let Some(kind) = unsupported_step(json) {
        return Err(LeftOut::Refused(format!(
            "`{kind}` is not supported in sequenced assembly"
        )));
    }
    let written = list(json, "sequence")?;
    let steps = read_steps(json, &OnServer(host))?;
    let results = list(json, "results")?
        .iter()
        .map(|o| {
            let stack = result(host, o)?;
            Ok(Outcome {
                item: stack_name(host, &stack),
                count: stack.count().min(255) as u8,
                weight: chance(o)?,
            })
        })
        .collect::<Read<Vec<_>>>()?;
    let assembly = Assembly {
        id: id.to_owned(),
        ingredient: ingredient(host, &json["ingredient"])?,
        transitional: stack_name(host, &result(host, &json["transitional_item"])?),
        steps,
        loops: loops(json).ok_or_else(|| {
            LeftOut::Refused(format!(
                "the `loops` {} isn't a whole number from 0",
                json["loops"]
            ))
        })?,
        results,
    };
    Ok((assembly, written.iter().map(ToString::to_string).collect()))
}

/// A sequenced assembly's `loops`, 1 when it has none; None for what isn't a whole number from 0,
/// whose file Create refuses (`ExtraCodecs.NON_NEGATIVE_INT`).
fn loops(json: &Value) -> Option<u32> {
    match &json["loops"] {
        Value::Null => Some(1),
        loops => loops
            .as_u64()
            .and_then(|n| i32::try_from(n).ok())
            .map(i32::cast_unsigned),
    }
}

/// The first recipe type in an assembly's `sequence` that isn't one of its steps'
/// (`IAssemblyRecipe`).
fn unsupported_step(json: &Value) -> Option<&str> {
    json["sequence"]
        .as_array()?
        .iter()
        .filter_map(|step| step["type"].as_str())
        .find(|kind| !super::assembly_steps::known(kind))
}

/// How a side reads what a step's JSON names. Create refuses the whole file of a step it can't
/// read, and so does the server; a client only describes the steps and leaves out what it can't.
trait StepReader {
    /// An ingredient's items.
    fn items(&self, json: &Value) -> Read<Vec<String>>;
    /// A fluid ingredient, with its amount.
    fn fluid(&self, json: &Value) -> Read<Option<(tank::Ingredient, u32)>>;
    /// A result's item.
    fn made(&self, json: &Value) -> Read<Option<String>>;
}

struct OnServer<'a>(&'a dyn ReloadContext);

impl StepReader for OnServer<'_> {
    fn items(&self, json: &Value) -> Read<Vec<String>> {
        ingredient(self.0, json)
    }
    fn fluid(&self, json: &Value) -> Read<Option<(tank::Ingredient, u32)>> {
        recipe_ingredient(self.0, json).map(Some)
    }
    fn made(&self, json: &Value) -> Read<Option<String>> {
        made_of(self.0, json)
    }
}

struct OnClient<'a>(&'a dyn crate::platform::ClientHost);

impl StepReader for OnClient<'_> {
    fn items(&self, json: &Value) -> Read<Vec<String>> {
        use crate::glue::names::Named as _;
        let name = |i: crate::platform::ItemKey| i.name(self.0);
        Ok(forms::items(self.0, json, &name, Components::Refused).unwrap_or_default())
    }
    fn fluid(&self, json: &Value) -> Read<Option<(tank::Ingredient, u32)>> {
        use crate::glue::names::Named as _;
        let name = |f: crate::platform::FluidKey| Some(f.name(self.0)).filter(|n| !n.is_empty());
        // A single player's server reads the same tags: what it learned stays when the client
        // can't tell.
        if let Some(tag) = forms::fluid_tag(json)
            && read_tag(self.0.tags(), &name, tag).is_none()
        {
            let amount = forms::fluid_amount(json).ok();
            return Ok(amount.map(|n| (tank::Ingredient::Tag(tank::FluidTag::of(tag)), n)));
        }
        Ok(ingredient_with(json, |tag| {
            read_tag(self.0.tags(), &name, tag).unwrap_or_default()
        })
        .ok())
    }
    fn made(&self, _: &Value) -> Read<Option<String>> {
        Ok(None)
    }
}

/// An assembly's steps: each its recipe type with a deployer's second ingredient, a spout's fluid
/// (`getRequiredFluid`, the first of its ingredients that is one) and the first item it says it
/// makes.
fn read_steps(json: &Value, read: &dyn StepReader) -> Read<Vec<sequenced::Step>> {
    let all = |step: &Value, key: &str| step[key].as_array().cloned().unwrap_or_default();
    list(json, "sequence")?
        .iter()
        .map(|step| {
            let (fluids, items): (Vec<Value>, Vec<Value>) = all(step, "ingredients")
                .into_iter()
                .partition(forms::is_fluid);
            let made = all(step, "results")
                .into_iter()
                .find(|o| !forms::is_fluid_result(o));
            let fluid = fluids.first().map(|i| read.fluid(i)).transpose()?.flatten();
            Ok(sequenced::Step {
                kind: step["type"]
                    .as_str()
                    .ok_or_else(|| LeftOut::Refused("a step has no `type`".into()))?
                    .to_string(),
                with: items.get(1).map(|i| read.items(i)).transpose()?,
                fluid: fluid.map(|(f, n)| (f.key(), n)),
                keep_held: step["keep_held_item"].as_bool().unwrap_or(false),
                time: step["processing_time"].as_i64().unwrap_or(0) as i32,
                made: made.map(|o| read.made(&o)).transpose()?.flatten(),
            })
        })
        .collect()
}

/// A sequenced assembly's loops and steps, each with its JSON, as a client reads the file the
/// server sent it; None for one the server doesn't load.
pub(super) fn steps_on_client<'a>(
    host: &dyn crate::platform::ClientHost,
    json: &'a Value,
) -> Option<(u32, Vec<(sequenced::Step, &'a Value)>)> {
    if unsupported_step(json).is_some() {
        return None;
    }
    let steps = read_steps(json, &OnClient(host)).ok()?;
    let written = json["sequence"].as_array()?;
    Some((loops(json)?, steps.into_iter().zip(written).collect()))
}

/// `create:mechanical_crafting`: a pattern of up to any size, its key, `accept_mirrored`, and
/// the port's optional `copy_from`: the one symbol of the pattern whose stack's own components
/// the result takes (read here, before the key names its items). A file the engine refuses
/// (`crafter::PatternError`) is logged and left out.
fn read_mechanical_crafting(host: &dyn ReloadContext) -> Vec<MechanicalRecipe> {
    host.recipes_of_type("create:mechanical_crafting")
        .iter()
        .filter_map(|r| {
            let read = mechanical_recipe(
                &r.json,
                |json| ingredient(host, json),
                |json| {
                    result(host, json).map(|out| {
                        let n = out.count().min(64) as u8;
                        ((item_name(host, out.item()), n), out)
                    })
                },
            );
            forms::kept(&r.id, read)
        })
        .collect()
}

/// A `create:mechanical_crafting` file's recipe, its ingredients and result read by
/// `ingredient` and `result`. One the recipe's own rules refuse is told so before what this game
/// lacks of it.
fn mechanical_recipe<R>(
    json: &Value,
    ingredient: impl Fn(&Value) -> Read<Vec<String>>,
    result: impl Fn(&Value) -> Read<((String, u8), R)>,
) -> Read<MechanicalRecipeOf<R>> {
    let refused = |e: &dyn std::fmt::Display| LeftOut::Refused(e.to_string());
    let rows = list(json, "pattern")?;
    let pattern: Vec<&str> = rows.iter().filter_map(|l| l.as_str()).collect();
    let copy_from = match &json["copy_from"] {
        Value::Null => None,
        Value::String(s) => Some(s.as_str()),
        other => {
            return Err(refused(&format!("copy_from must be a string, not {other}")));
        }
    };
    let made = result(&json["result"]);
    if made.is_err() {
        create_engine::crafter::Shaped::check_copy_from(
            &pattern,
            |c| !json["key"][c.to_string()].is_null(),
            copy_from,
            json["result"]["count"].as_u64().unwrap_or(1).min(64) as u8,
        )
        .map_err(|e| refused(&e))?;
    }
    let (out, stack) = made?;
    // Each symbol's items, once. The file's own rules are checked against its key as written;
    // a symbol whose items this game lacks then makes the recipe none, as before.
    let symbols = pattern
        .iter()
        .flat_map(|l| l.chars())
        .chain(copy_from.into_iter().flat_map(str::chars));
    let mut key: std::collections::BTreeMap<char, Read<Vec<String>>> =
        std::collections::BTreeMap::new();
    for c in symbols {
        let entry = &json["key"][c.to_string()];
        if c != ' ' && !entry.is_null() && !key.contains_key(&c) {
            key.insert(c, ingredient(entry));
        }
    }
    let shape = create_engine::crafter::Shaped::parse(
        &pattern,
        |c| key.get(&c).map(|items| items.clone().unwrap_or_default()),
        json["accept_mirrored"].as_bool().unwrap_or(true),
        out,
        copy_from,
    )
    .map_err(|e| refused(&e))?;
    for items in key.into_values() {
        items?;
    }
    Ok(MechanicalRecipeOf {
        shape,
        result: stack,
    })
}

/// A mechanical crafting recipe with a result of any type, as [`mechanical_recipe`] reads it.
pub struct MechanicalRecipeOf<R> {
    pub shape: create_engine::crafter::Shaped,
    pub result: R,
}

/// `RecipeManager.getRecipeFor(CRAFTING, ..)` on a grid of the real stacks, `width` by `height`
/// of any size, row by row (`CraftingInput`): the recipe that matched and what it assembles.
pub fn craft_match(
    lv: &ServerLevel<'_>,
    slots: Vec<Option<ItemStack>>,
    (width, height): (usize, usize),
) -> Option<RecipeMatch> {
    let input = RecipeInput::Crafting {
        width: width as u32,
        height: height as u32,
        slots,
    };
    let kind = Identifier::parse("minecraft:crafting").ok()?;
    lv.level.recipe_for(&*lv.host, &kind, &input).ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `allowShapelessInMixer`, `allowShapedSquareInPress`, `allowBrewingInMixer`.
    #[test]
    fn the_rules_choose_what_a_mixer_makes() {
        use create_engine::config::Server;
        let as_each = [
            (1, MixedAs::Shapeless),
            (2, MixedAs::Square),
            (3, MixedAs::Potion),
        ];
        let r = Recipes {
            mixed_as: HashMap::from(as_each),
            ..Recipes::default()
        };
        let mixed = |change: fn(&mut Server)| {
            let mut rules = Server::default();
            change(&mut rules);
            [0, 1, 2, 3].map(|i| r.mixes(i, &rules))
        };
        assert_eq!(mixed(|_| ()), [true, true, false, true]);
        let no_shapeless = mixed(|s| s.allow_shapeless_in_mixer = false);
        assert_eq!(no_shapeless, [true, false, false, true]);
        // What the press may not make any more is the mixer's.
        let no_squares = mixed(|s| s.allow_shaped_square_in_press = false);
        assert_eq!(no_squares, [true; 4]);
        let no_brewing = mixed(|s| s.allow_brewing_in_mixer = false);
        assert_eq!(no_brewing, [true, true, false, false]);
    }

    /// `allowStonecuttingOnSaw`.
    #[test]
    fn a_saw_cuts_as_a_stonecutter_only_where_it_may() {
        let cut = |id: &str| Recipe {
            id: id.into(),
            ingredients: vec![vec!["stone".into()]],
            results: Vec::new(),
            time: 50,
        };
        let r = Recipes {
            cutting: Book::new(vec![cut("own"), cut("slab"), cut("stairs")]),
            stonecutting: 2,
            ..Recipes::default()
        };
        let ids = || r.cuts("stone").map(|r| r.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(), ["own", "slab", "stairs"]);
        config::set_rules(create_engine::config::Server {
            allow_stonecutting_on_saw: false,
            ..Default::default()
        });
        assert_eq!(ids(), ["own"]);
    }

    #[test]
    fn a_press_makes_what_takes_four_or_nine_of_the_same() {
        use crate::platform::Ingredient;
        use crate::platform::serde_json::json;
        let recipe = |pattern: Option<&[&str]>, items: &[&str]| {
            let json = pattern.map_or(json!({}), |rows| json!({ "pattern": rows }));
            let mut r = crate::platform::Recipe::new("x:r", "minecraft:crafting", json.into());
            r.ingredients = items
                .iter()
                .map(|i| Ingredient::of(vec![(*i).to_owned()]))
                .collect();
            can_compress(&r)
        };
        assert!(recipe(Some(&["##", "##"]), &["a"; 4]));
        assert!(recipe(None, &["a"; 9]));
        assert!(!recipe(None, &["a"; 5]));
        assert!(!recipe(None, &["a", "a", "a", "b"]));
        // Four round a hole, as Create counts the empty cell.
        assert!(!recipe(Some(&["# #", "# #"]), &["a"; 4]));
        // Blank rows and columns round it don't count: the game cuts them away.
        assert!(recipe(Some(&["   ", " ##", " ##"]), &["a"; 4]));
        assert!(recipe(Some(&["## ", "## "]), &["a"; 4]));
        assert!(!recipe(Some(&["#  ", " # ", "## "]), &["a"; 4]));
    }

    #[test]
    fn a_machine_leaves_a_recipe_whose_file_is_of_an_ignored_type() {
        use crate::platform::serde_json::json;
        let json = json!({ "type": "minecraft:crafting_shaped" });
        let recipe =
            |id| crate::platform::Recipe::new(id, "minecraft:crafting", json.clone().into());
        let shaped = ["minecraft:crafting_shaped".to_owned()];
        assert!(automatable(&recipe("x:r"), &[]));
        assert!(!automatable(&recipe("x:r"), &shaped));
        assert!(!automatable(&recipe("x:r_manual_only"), &[]));
    }

    #[test]
    fn a_recipe_names_any_fluid_by_id_or_by_a_tag_of_any_fluids() {
        use crate::platform::serde_json::json;
        let members = |tag: &str| match tag {
            "c:lane_test_oils" => vec!["lane_test:oil".to_owned(), "minecraft:water".to_owned()],
            _ => Vec::new(),
        };
        let oil = tank::Fluid::of_registry_id("lane_test:oil").unwrap();
        assert_eq!(
            ingredient_with(&json!({"fluid": "lane_test:oil", "amount": 250}), members),
            Ok((tank::Ingredient::Fluid(oil), 250))
        );
        let (tag, n) =
            ingredient_with(&json!({"tag": "c:lane_test_oils", "amount": 100}), members).unwrap();
        assert_eq!(n, 100);
        assert!(tag.test(oil) && tag.test(tank::Fluid::Water));
        assert!(tag.test(tank::Fluid::of_key("minecraft:water#0a00").unwrap()));
        assert!(!tag.test(tank::Fluid::Lava));
        let (empty, _) =
            ingredient_with(&json!({"tag": "c:lane_test_none", "amount": 1}), members).unwrap();
        assert!(!empty.test(tank::Fluid::Water));
        assert!(recipe_fluid(&json!({"tag": "c:lane_test_oils", "amount": 1})).is_err());
    }

    #[test]
    fn parse_basin_recipe_reads_compression_molding_and_fermenting_fields() {
        use crate::platform::serde_json::json;
        let molding = parse_basin_recipe(
            "createdieselgenerators:compression_molding/bowl",
            &json!({
                "type": "createdieselgenerators:compression_molding",
                "ingredients": [
                    {"item": "minecraft:oak_planks"},
                    {"item": "createdieselgenerators:mold"}
                ],
                "results": [
                    {"id": "minecraft:bowl", "count": 2, "chance": 0.75}
                ]
            }),
            &mut |v| Ok(vec![v["item"].as_str().unwrap().to_owned()]),
            &mut |v| ingredient_with(v, |_| Vec::new()),
            &mut |v| {
                Ok(Output {
                    item: v["id"].as_str().unwrap().to_owned(),
                    count: v["count"].as_u64().unwrap_or(1) as u8,
                    chance: v["chance"].as_f64().unwrap_or(1.0) as f32,
                })
            },
        )
        .unwrap();
        assert_eq!(molding.ingredients.len(), 2);
        assert_eq!(molding.results.len(), 1);
        assert_eq!(molding.results[0].count, 2);
        assert_eq!(molding.results[0].chance, 0.75);
        assert_eq!(molding.time, 0);
        assert_eq!(molding.heat, basin::HeatReq::None);

        let ferment = parse_basin_recipe(
            "createdieselgenerators:basin_fermenting/ethanol",
            &json!({
                "type": "createdieselgenerators:basin_fermenting",
                "ingredients": [
                    {"item": "minecraft:sugar"},
                    {"fluid": "minecraft:water", "amount": 250}
                ],
                "results": [
                    {"id": "createdieselgenerators:ethanol", "amount": 200}
                ],
                "processing_time": 400,
                "heat_requirement": "heated"
            }),
            &mut |v| Ok(vec![v["item"].as_str().unwrap().to_owned()]),
            &mut |v| ingredient_with(v, |_| Vec::new()),
            &mut |v| {
                Ok(Output {
                    item: v["id"].as_str().unwrap().to_owned(),
                    count: v["count"].as_u64().unwrap_or(1) as u8,
                    chance: 1.0,
                })
            },
        )
        .unwrap();
        assert_eq!(ferment.ingredients.len(), 1);
        assert_eq!(
            ferment.fluids,
            vec![(tank::Ingredient::Fluid(tank::Fluid::Water), 250)]
        );
        assert_eq!(
            ferment.fluid_results,
            vec![(
                tank::Fluid::of_registry_id("createdieselgenerators:ethanol").unwrap(),
                200
            )]
        );
        assert_eq!(ferment.time, 400);
        assert_eq!(ferment.heat, basin::HeatReq::Heated);
    }

    #[test]
    fn register_addon_basin_type_accepts_press_if_any_registration_asks() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::processing::recipes::tests::register_addon_basin_type_accepts_press_if_any_registration_asks",
            || {
                clear_addon_basin_types_for_test();
                let (_server, _world) = TestServer::with_extra_states(&[], &[], |registrar| {
                    register_addon_basin_type(registrar, "mymod:fermenting", false);
                    register_addon_basin_type(registrar, "mymod:compression_molding", true);
                    register_addon_basin_type(registrar, "mymod:fermenting", true);
                    register_addon_basin_type(registrar, "mymod:fermenting", false);
                    register_addon_basin_type(registrar, "mymod:compression_molding", false);
                });
                let registered = addon_basin_types();
                assert_eq!(
                    registered,
                    vec![
                        AddonBasinType {
                            id: "mymod:fermenting".into(),
                            press: true,
                        },
                        AddonBasinType {
                            id: "mymod:compression_molding".into(),
                            press: true,
                        },
                    ]
                );
                clear_addon_basin_types_for_test();
            },
        );
    }

    #[test]
    fn basin_books_and_deduped_queries_return_loaded_recipes() {
        use crate::glue::trains::test_server::isolated_assembly;
        isolated_assembly(
            "glue::processing::recipes::tests::basin_books_and_deduped_queries_return_loaded_recipes",
            || {
                let molding = basin::Recipe {
                    id: "mymod:compression_molding/plate".into(),
                    ingredients: vec![
                        vec!["minecraft:iron_ingot".into()],
                        vec!["mymod:mold".into()],
                    ],
                    results: vec![Output {
                        item: "mymod:plate".into(),
                        count: 1,
                        chance: 1.0,
                    }],
                    time: 0,
                    heat: basin::HeatReq::None,
                    fluids: Vec::new(),
                    fluid_results: Vec::new(),
                };
                let ferment = basin::Recipe {
                    id: "mymod:fermenting/brew".into(),
                    ingredients: vec![vec!["minecraft:sugar".into()]],
                    results: Vec::new(),
                    time: 200,
                    heat: basin::HeatReq::Heated,
                    fluids: Vec::new(),
                    fluid_results: Vec::new(),
                };
                let shapeless = basin::Recipe {
                    id: "create:mixing/shapeless_test".into(),
                    ingredients: vec![
                        vec!["minecraft:sugar".into()],
                        vec!["minecraft:glass_bottle".into()],
                    ],
                    results: Vec::new(),
                    time: 50,
                    heat: basin::HeatReq::None,
                    fluids: Vec::new(),
                    fluid_results: Vec::new(),
                };
                set_test_recipes(Recipes {
                    stonecutting: 0,
                    mixed_as: HashMap::new(),
                    milling: Book::default(),
                    pressing: Book::default(),
                    crushing: Book::default(),
                    cutting: Book::default(),
                    mixing: vec![shapeless.clone()],
                    compacting: vec![molding.clone()],
                    basin_types: HashMap::from([
                        ("mymod:compression_molding".into(), vec![molding.clone()]),
                        ("mymod:fermenting".into(), vec![ferment.clone()]),
                        // The raw books lack what the effective ones add.
                        ("create:mixing".into(), Vec::new()),
                        ("create:compacting".into(), Vec::new()),
                    ]),
                    addon_basin: HashMap::new(),
                    addon_processing: HashMap::new(),
                    splashing: Book::default(),
                    haunting: Book::default(),
                    smoking: Book::default(),
                    smelting: Book::default(),
                    blasting: Book::default(),
                    deploying: Vec::new(),
                    manual_application: Vec::new(),
                    emptying: Vec::new(),
                    filling: Vec::new(),
                    sequenced: Vec::new(),
                    sequenced_json: HashMap::new(),
                    mechanical_crafting: Vec::new(),
                    polishing: Book::default(),
                    firework_rockets: Vec::new(),
                    ignored: Vec::new(),
                    ignored_crafting: HashSet::new(),
                    squares: Vec::new(),
                });
                let book = |kind| with_basin_book(kind, <[basin::Recipe]>::to_vec);
                assert_eq!(
                    book("mymod:compression_molding"),
                    Some(vec![molding.clone()])
                );
                assert_eq!(book("mymod:missing"), None);
                // Queries of Create's own types read the books its machines run, not the raw
                // per-type ones: addon press types are compacting, shapeless recipes are mixing.
                assert_eq!(book("create:mixing"), Some(vec![shapeless.clone()]));
                assert_eq!(book("create:compacting"), Some(vec![molding.clone()]));
                assert_eq!(
                    find_basin_recipe("create:mixing", "create:mixing/shapeless_test"),
                    Some(shapeless.clone())
                );
                assert_eq!(
                    find_basin_recipe("mymod:fermenting", "mymod:fermenting/brew"),
                    Some(ferment.clone())
                );
                assert_eq!(find_basin_recipe("mymod:fermenting", "mymod:missing"), None);
                let types = [
                    "create:compacting",
                    "mymod:compression_molding",
                    "mymod:fermenting",
                ];
                let first = with_basin_books(&types, |books| books.index()).unwrap();
                let second = with_basin_books(&types, |books| books.index()).unwrap();
                assert!(Rc::ptr_eq(&first, &second));
                assert_eq!(
                    first.keys,
                    [
                        "create:compacting",
                        "mymod:compression_molding",
                        "mymod:fermenting"
                    ]
                );
                assert_eq!(first.entries, vec![vec![(0, 0), (1, 0)], vec![(2, 0)]]);
                // Another order, or a repeated type, shares the same index; the recipe in two
                // books is listed under the first type asked for.
                let reversed = [
                    "mymod:fermenting",
                    "mymod:compression_molding",
                    "create:compacting",
                    "mymod:fermenting",
                ];
                let third = with_basin_books(&reversed, |books| books.index()).unwrap();
                assert!(Rc::ptr_eq(&first, &third));
                let mut slots = vec![None; basin::SLOTS];
                slots[0] = Some(("minecraft:iron_ingot".to_owned(), 1));
                slots[1] = Some(("mymod:mold".to_owned(), 1));
                let cx = basin::Context {
                    heat: create_engine::fan::Heat::None,
                    max: &|_| 64,
                    remainder: &|_| None,
                    spout: false,
                };
                let asked = |types: &[&str]| {
                    with_basin_books(types, |books| {
                        books
                            .matching(&slots, &basin::Tanks::default(), &cx)
                            .into_iter()
                            .map(|(kind, recipe)| (kind.to_owned(), recipe.id.clone()))
                            .collect::<Vec<_>>()
                    })
                    .unwrap()
                };
                assert_eq!(
                    asked(&["create:compacting", "mymod:compression_molding"]),
                    [("create:compacting".to_owned(), molding.id.clone())]
                );
                assert_eq!(
                    asked(&["mymod:compression_molding", "create:compacting"]),
                    [("mymod:compression_molding".to_owned(), molding.id.clone())]
                );
                assert!(
                    with_basin_books(&["mymod:compression_molding", "mymod:missing"], |_| ())
                        .is_none()
                );
                clear();
                assert!(with_basin_books(&types, |_| ()).is_none());
            },
        );
    }
    /// [`mechanical_recipe`] with each key entry naming one item (`{"item": id}`) or a
    /// missing one (`{"item": "missing"}`), and the result's id and count.
    fn read_jetpack_like(json: Value) -> Read<MechanicalRecipeOf<()>> {
        let known = |id: Option<&str>| {
            id.filter(|id| *id != "missing")
                .map(str::to_owned)
                .ok_or_else(|| LeftOut::Missing("missing".into()))
        };
        mechanical_recipe(
            &json,
            |v| Ok(vec![known(v.as_str().or_else(|| v["item"].as_str()))?]),
            |v| {
                Ok((
                    (
                        known(v["id"].as_str())?,
                        v["count"].as_u64().unwrap_or(1) as u8,
                    ),
                    (),
                ))
            },
        )
    }

    fn jetpack_like(copy: Value, count: u64, tank: &str, result: &str) -> Value {
        crate::platform::serde_json::json!({
            "type": "create:mechanical_crafting",
            "accept_mirrored": true,
            "pattern": [" PSP ", "PYXYP", "PCECP", " C C "],
            "key": {
                "E": "minecraft:elytra", "C": "create:chute", "X": tank,
                "S": "create:shaft", "Y": "create:precision_mechanism", "P": "create:brass_sheet"
            },
            "result": {"count": count, "id": result},
            "copy_from": copy
        })
    }

    fn jetpack(copy: Value, count: u64) -> Value {
        jetpack_like(
            copy,
            count,
            "create:copper_backtank",
            "create_jetpack:jetpack",
        )
    }

    #[test]
    fn copy_from_is_read_from_the_file_before_its_key() {
        let r = read_jetpack_like(jetpack("X".into(), 1)).unwrap();
        // The backtank is the third of the second row of the 5 x 4 pattern.
        assert_eq!((r.shape.width, r.shape.height), (5, 4));
        assert_eq!(r.shape.copy_from, Some(7));
        assert_eq!(
            r.shape.cells[7],
            Some(vec!["create:copper_backtank".to_owned()])
        );
        // Without the field: no copying, the rest as it was.
        let mut plain = jetpack(Value::Null, 1);
        plain.as_object_mut().unwrap().remove("copy_from");
        let p = read_jetpack_like(plain).unwrap();
        assert_eq!(p.shape.copy_from, None);
        assert_eq!(p.shape.cells, r.shape.cells);
    }

    #[test]
    fn copy_from_is_read_for_both_jetpack_tiers() {
        for (tank, made) in [
            ("create:copper_backtank", "create_jetpack:jetpack"),
            (
                "create:netherite_backtank",
                "create_jetpack:netherite_jetpack",
            ),
        ] {
            let r = read_jetpack_like(jetpack_like("X".into(), 1, tank, made)).unwrap();
            assert_eq!((r.shape.width, r.shape.height), (5, 4));
            assert_eq!(r.shape.copy_from, Some(7));
            assert_eq!(r.shape.cells[7], Some(vec![tank.to_owned()]));
            assert_eq!(r.shape.result, (made.to_owned(), 1));
        }
    }

    #[test]
    fn a_bad_copy_from_is_an_error_of_the_recipe() {
        for (copy, count) in [
            (Value::from(""), 1),
            (Value::from("E E"), 1),
            (Value::from("C"), 1),
            (Value::from("Q"), 1),
            (Value::from(" "), 1),
            (Value::from(3), 1),
            (Value::from("X"), 2),
        ] {
            assert!(
                read_jetpack_like(jetpack(copy.clone(), count)).is_err(),
                "{copy} x{count}"
            );
        }
        // A key this game lacks items of: the recipe is quietly none, as before.
        let mut lacking = jetpack("X".into(), 1);
        lacking["key"]["E"] = crate::platform::serde_json::json!({"item": "missing"});
        assert!(matches!(
            read_jetpack_like(lacking),
            Err(LeftOut::Missing(_))
        ));
        // But a file whose copy symbol is lacking items is still checked first.
        let mut both = jetpack("Z".into(), 1);
        both["key"]["E"] = crate::platform::serde_json::json!({"item": "missing"});
        assert!(matches!(read_jetpack_like(both), Err(LeftOut::Refused(_))));
    }

    #[test]
    fn a_bad_copy_from_is_checked_without_its_result_item() {
        for (copy, count) in [
            (Value::from(""), 1),
            (Value::from("E E"), 1),
            (Value::from("C"), 1),
            (Value::from("Q"), 1),
            (Value::from(" "), 1),
            (Value::from(3), 1),
            (Value::from("X"), 2),
        ] {
            let mut json = jetpack(copy.clone(), count);
            json["result"]["id"] = Value::from("missing");
            let read = read_jetpack_like(json);
            assert!(matches!(read, Err(LeftOut::Refused(_))), "{copy} x{count}");
        }
        let mut good = jetpack("X".into(), 1);
        good["result"]["id"] = Value::from("missing");
        assert!(matches!(read_jetpack_like(good), Err(LeftOut::Missing(_))));
    }

    #[test]
    fn a_pattern_with_spaces_round_it_is_cut_to_its_symbols() {
        let json = crate::platform::serde_json::json!({
            "pattern": ["    ", " AB ", "    "],
            "key": {"A": "a", "B": "b"},
            "result": {"id": "r", "count": 2}
        });
        let r = read_jetpack_like(json).unwrap();
        assert_eq!((r.shape.width, r.shape.height), (2, 1));
        assert_eq!(r.shape.result, ("r".to_owned(), 2));
    }

    /// `ProcessingRecipe.validate` of `BasinRecipe`, `FillingRecipe` and `EmptyingRecipe` files,
    /// and a filling recipe's two ingredients in either order.
    #[test]
    fn fluid_recipe_files_over_creates_limits_are_left_out() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::serde_json::json;
        isolated_assembly(
            "glue::processing::recipes::tests::fluid_recipe_files_over_creates_limits_are_left_out",
            || {
                const CUP: &str = "test:cup";
                const TEA: &str = "test:tea";
                let (mut s, _world) = TestServer::with_create(&[], &[CUP, TEA]);
                s.resolve_fluids(&[]);
                let water = |amount: u32| json!({"fluid": "minecraft:water", "amount": amount});
                let made = |amount: u32| json!({"id": "minecraft:water", "amount": amount});
                let cup = json!({"item": CUP});
                let tea = json!({"id": TEA});
                let mix = |ingredients: Vec<Value>, results: Vec<Value>| {
                    json!({
                        "ingredients": ingredients, "results": results,
                        "processing_time": 40, "heat_requirement": "heated",
                    })
                };
                let cups = |n: usize| vec![cup.clone(); n];
                let files = [
                    (
                        "test:most",
                        mix(
                            [cups(64), vec![water(1), water(2)]].concat(),
                            [vec![tea.clone(); 4], vec![made(1), made(2)]].concat(),
                        ),
                    ),
                    ("test:items_in", mix(cups(65), vec![tea.clone()])),
                    ("test:items_out", mix(cups(1), vec![tea.clone(); 5])),
                    (
                        "test:fluids_in",
                        mix(vec![water(1), water(2), water(3)], vec![tea.clone()]),
                    ),
                    (
                        "test:fluids_out",
                        mix(cups(1), vec![made(1), made(2), made(3)]),
                    ),
                ];
                for kind in ["create:mixing", "create:compacting", "create:basin"] {
                    s.set_recipes(kind, &files);
                    let read = read_basin(&s, kind);
                    let ids: Vec<_> = read.iter().map(|r| r.id.as_str()).collect();
                    assert_eq!(ids, ["test:most"], "{kind}");
                }

                let file = |ingredients: Vec<Value>, results: Vec<Value>| json!({"ingredients": ingredients, "results": results});
                let mut timed = file(vec![cup.clone(), water(100)], vec![tea.clone()]);
                timed["processing_time"] = json!(20);
                let mut heated = file(vec![cup.clone(), water(100)], vec![tea.clone()]);
                heated["heat_requirement"] = json!("heated");
                s.set_recipes(
                    "create:filling",
                    &[
                        (
                            "test:fill",
                            file(vec![cup.clone(), water(250)], vec![tea.clone()]),
                        ),
                        (
                            "test:turned",
                            file(vec![water(500), cup.clone()], vec![tea.clone()]),
                        ),
                        (
                            "test:cups",
                            file(vec![cup.clone(), water(1), cup.clone()], vec![tea.clone()]),
                        ),
                        (
                            "test:waters",
                            file(vec![cup.clone(), water(1), water(1)], vec![tea.clone()]),
                        ),
                        (
                            "test:teas",
                            file(vec![cup.clone(), water(1)], vec![tea.clone(); 2]),
                        ),
                        ("test:timed", timed),
                        ("test:heated", heated),
                    ],
                );
                let filled: Vec<_> = read_filling(&s)
                    .into_iter()
                    .map(|f| (f.item, f.amount, f.result))
                    .collect();
                let of = |amount| (CUP.to_owned(), amount, Some(Output::one(TEA)));
                assert_eq!(filled, [of(250), of(500)]);

                s.set_recipes(
                    "create:emptying",
                    &[
                        (
                            "test:pour",
                            file(
                                vec![json!({"item": TEA})],
                                vec![json!({"id": CUP}), made(250)],
                            ),
                        ),
                        (
                            "test:cups",
                            file(
                                vec![json!({"item": TEA})],
                                vec![json!({"id": CUP}), json!({"id": CUP}), made(1)],
                            ),
                        ),
                        (
                            "test:waters",
                            file(vec![json!({"item": TEA})], vec![made(1), made(2)]),
                        ),
                        (
                            "test:wet",
                            file(vec![json!({"item": TEA}), water(1)], vec![made(3)]),
                        ),
                    ],
                );
                let poured: Vec<_> = read_emptying(&s)
                    .into_iter()
                    .map(|(item, e)| (item, e.amount, e.leftover))
                    .collect();
                assert_eq!(poured, [(TEA.to_owned(), 250, Some(Output::one(CUP)))]);
            },
        );
    }

    /// Every form Create's Java reads of a fluid, and what is left out has its reason.
    #[test]
    fn fluid_and_item_forms_are_told_apart_without_an_amount() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::serde_json::json;
        isolated_assembly(
            "glue::processing::recipes::tests::fluid_and_item_forms_are_told_apart_without_an_amount",
            || {
                const CUP: &str = "test:cup";
                const MUG: &str = "test:mug";
                const TEA: &str = "test:tea";
                let (mut s, _world) = TestServer::with_create(&[], &[CUP, MUG, TEA]);
                s.resolve_fluids(&[]);
                let file = |ingredients: Vec<Value>| json!({"ingredients": ingredients, "results": [{"id": TEA}]});
                let cup = json!(CUP);
                let water = tank::Ingredient::Fluid(tank::Fluid::Water);
                let tag = tank::Ingredient::Tag(tank::FluidTag::of("test:teas"));
                let single = json!({"type": "neoforge:single", "fluid": "minecraft:water"});
                let good = [
                    ("a", single.clone(), water, 1000),
                    (
                        "b",
                        json!({"type": "neoforge:tag", "tag": "test:teas"}),
                        tag,
                        1000,
                    ),
                    (
                        "c",
                        json!({"type": "fluid_stack", "fluid": "minecraft:water", "amount": 5}),
                        water,
                        5,
                    ),
                    (
                        "d",
                        json!({"type": "fluid_tag", "fluid_tag": "test:teas", "amount": 7}),
                        tag,
                        7,
                    ),
                    ("e", json!({"tag": "test:teas", "amount": 8}), tag, 8),
                ];
                let mut files: Vec<(&str, Value)> = good
                    .iter()
                    .map(|(id, fluid, ..)| (*id, file(vec![fluid.clone(), cup.clone()])))
                    .collect();
                let both =
                    json!({"type": "neoforge:compound", "children": [{"item": CUP}, MUG, [CUP]]});
                files.push(("both", file(vec![single.clone(), both.clone()])));
                let bad = [
                    (
                        "bad_components",
                        json!({"type": "neoforge:components", "fluids": "minecraft:water",
                               "components": {"minecraft:custom_data": {"a": 1}}}),
                        "only read for a potion",
                    ),
                    (
                        "bad_old",
                        json!({"type": "fluid_tag", "fluid_tag": "test:teas"}),
                        "has no `amount`",
                    ),
                    (
                        "bad_plain",
                        json!({"fluid": "minecraft:water"}),
                        "has no `amount`",
                    ),
                ];
                files.extend(
                    bad.iter()
                        .map(|(id, f, _)| (*id, file(vec![f.clone(), cup.clone()]))),
                );
                files.push((
                    "bad_type",
                    file(vec![
                        single.clone(),
                        json!({"type": "neoforge:odd", "x": 1}),
                    ]),
                ));
                let refused = |id: &str,
                               left: &std::collections::BTreeMap<String, LeftOut>,
                               why: &str| {
                    assert!(
                        matches!(left.get(id), Some(LeftOut::Refused(said)) if said.contains(why)),
                        "{id}: {:?}",
                        left.get(id)
                    );
                };

                s.set_recipes("create:filling", &files);
                forms::begin();
                let filled = read_filling(&s);
                let left = forms::take_left();
                let of = |item: &str, fluid, amount| spout::Filling {
                    item: item.into(),
                    fluid,
                    amount,
                    result: Some(Output::one(TEA)),
                };
                let mut want: Vec<_> = good.iter().map(|g| of(CUP, g.2, g.3)).collect();
                want.extend([of(CUP, water, 1000), of(MUG, water, 1000)]);
                assert_eq!(filled, want);
                for (id, _, why) in &bad {
                    refused(id, &left, why);
                }
                refused("bad_type", &left, "`neoforge:odd`");
                assert_eq!(left.len(), 4);

                s.set_recipes("create:mixing", &files);
                forms::begin();
                let mixed: Vec<_> = read_basin(&s, "create:mixing")
                    .into_iter()
                    .map(|r| (r.ingredients, r.fluids))
                    .collect();
                let mut want: Vec<_> = good
                    .iter()
                    .map(|g| (vec![vec![CUP.to_owned()]], vec![(g.2, g.3)]))
                    .collect();
                want.push((
                    vec![vec![CUP.to_owned(), MUG.to_owned()]],
                    vec![(water, 1000)],
                ));
                assert_eq!(mixed, want);
                assert_eq!(forms::take_left().len(), 4);

                // A step's: the amount left out, and one that can't be read leaves the file out.
                let assembly = |fluid: &Value| {
                    json!({
                        "ingredient": CUP, "transitional_item": {"id": MUG}, "results": [{"id": TEA}],
                        "sequence": [{"type": "create:filling", "ingredients": [MUG, fluid], "results": [{"id": MUG}]}],
                    })
                };
                let (read, _) = read_assembly(&s, "x", &assembly(&single)).unwrap();
                assert_eq!(read.steps[0].fluid, Some((water.key(), 1000)));
                assert!(read_assembly(&s, "x", &assembly(&bad[1].1)).is_err());

                // What this game lacks is told from what is written wrong.
                s.missing_items.insert("mod:gone".into());
                s.set_recipes(
                    "create:milling",
                    &[(
                        "gone",
                        json!({"ingredients": [CUP], "results": [{"id": "mod:gone"}]}),
                    )],
                );
                // Java makes nothing of a result that isn't there (`ProcessingOutput.CODEC`).
                let water = json!({"id": "minecraft:water", "amount": 250});
                let drained = json!({"ingredients": [CUP], "results": [{"id": "mod:gone"}, water]});
                assert_eq!(emptying_of(&s, &drained).unwrap()[0].1.leftover, None);
                // The count and chance of what is made; none for a file without a result.
                let filled = |results: Value| {
                    let file = json!({"ingredients": [CUP, water], "results": results});
                    filling_of(&s, &file).map(|f| f[0].result.clone())
                };
                let some = json!({"id": TEA, "count": 3, "chance": 0.25});
                let three = Output {
                    count: 3,
                    chance: 0.25,
                    ..Output::one(TEA)
                };
                assert_eq!(filled(json!([some])).unwrap(), Some(three.clone()));
                assert_eq!(filled(json!([])).unwrap(), None);
                assert_eq!(filled(json!([{"id": "mod:gone"}])).unwrap(), None);
                assert!(filled(json!([{"id": TEA, "chance": 0}])).is_err());
                let drained = json!({"ingredients": [CUP], "results": [some, water]});
                assert_eq!(
                    emptying_of(&s, &drained).unwrap()[0].1.leftover,
                    Some(three)
                );
                let mut made = assembly(&single);
                made["sequence"][0]["results"] = json!([{"id": "mod:gone"}]);
                assert_eq!(read_assembly(&s, "x", &made).unwrap().0.steps[0].made, None);
                forms::begin();
                assert!(read_book(&s, "create:milling").is_empty());
                assert_eq!(
                    forms::take_left().remove("gone"),
                    Some(LeftOut::Missing("no item \"mod:gone\"".into()))
                );
            },
        );
    }

    /// `neoforge:components`: a spout fills only the stacks whose components it names, and no
    /// machine that looks at the item alone takes the file.
    #[test]
    fn a_filling_recipe_asks_for_an_items_components() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::serde_json::json;
        isolated_assembly(
            "glue::processing::recipes::tests::a_filling_recipe_asks_for_an_items_components",
            || {
                const CUP: &str = "test:cup";
                const TEA: &str = "test:tea";
                let (mut s, _world) = TestServer::with_create(&[], &[CUP, TEA]);
                s.resolve_fluids(&[]);
                let file = |strict: bool| {
                    json!({
                        "ingredients": [
                            {"type": "neoforge:components", "items": CUP, "strict": strict,
                             "components": {"minecraft:rarity": "epic"}},
                            {"type": "neoforge:single", "fluid": "minecraft:water"},
                        ],
                        "results": [{"id": TEA}],
                    })
                };
                let stack = |components: Value| {
                    s.recipe_result(&json!({"id": CUP, "components": components}).to_string())
                        .unwrap()
                        .unwrap()
                };
                let plain = s.stack(CUP, 1);
                let epic = stack(json!({"minecraft:rarity": "epic"}));
                let rare = stack(json!({"minecraft:rarity": "rare"}));
                let more = stack(json!({"minecraft:rarity": "epic", "minecraft:damage": 3}));
                for (strict, takes_more) in [(false, true), (true, false)] {
                    s.set_recipes("create:filling", &[("fill", file(strict))]);
                    forms::begin();
                    let filling = read_filling(&s);
                    let fills = |stack: &ItemStack| {
                        let asked = forms::asked_of(&s, stack);
                        let water = tank::Fluid::Water;
                        spout::fillable(&asked, &filling)
                            && spout::filling(&asked, water, &filling)
                                == Some((1000, Some(Output::one(TEA))))
                    };
                    assert_eq!(
                        [&plain, &epic, &rare, &more].map(fills),
                        [false, true, false, takes_more],
                        "strict {strict}"
                    );
                }
                let mut whole = file(false);
                whole["ingredients"][0]["components"] = json!({"minecraft:damage": 0});
                s.set_recipes("create:filling", &[("fill", whole)]);
                forms::begin();
                let asked = forms::asked_of(&s, &more);
                assert!(!spout::fillable(&asked, &read_filling(&s)), "a damaged one");
                s.set_recipes("create:mixing", &[("mix", file(false))]);
                forms::begin();
                assert!(read_basin(&s, "create:mixing").is_empty());
                assert!(matches!(
                    forms::take_left().get("mix"),
                    Some(LeftOut::Refused(_))
                ));
            },
        );
    }
}
