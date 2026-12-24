//! Recipe types of an addon's own machines, and an addon's recipes in Create's saw and deployer
//! (`StandardProcessingRecipe`, `RuntimeDataGenerator`, `DeployerRecipeSearchEvent`).
//!
//! - An addon's own machine that runs a `ProcessingRecipe` of its own type registers the type
//!   with [`register_recipe_type`], finds an item's recipe with [`find`] and rolls its results
//!   with [`roll`]. A type run in a basin is registered in [`basin`](super::basin) instead.
//! - Recipes of another type (a cutting board's) that Create's saw or deployer should run too are
//!   turned into theirs as the data loads by [`register_conversion`].
//! - A recipe that is no file, or needs a look at the item or the tool, is offered to a deployer
//!   as it looks for one by [`register_deployer_search`].
//!
//! Register from `Hooks::register`.

use super::basin::HeatCondition;
use crate::platform::{FluidStack, Host, ItemStack, LevelRef, Registrar, ServerHost};

/// Why a registration of this module was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterRecipesError {
    /// The id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:magnetizing`.
    InvalidId { id: String },
    /// The id is in a namespace another mod can't register in (`create:`, `minecraft:`).
    ReservedNamespace { id: String },
}

impl std::fmt::Display for RegisterRecipesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced id"),
            Self::ReservedNamespace { id } => {
                write!(f, "`{id}` is in a namespace another mod can't register in")
            }
        }
    }
}

impl std::error::Error for RegisterRecipesError {}

fn own_id(id: &str) -> Result<(), RegisterRecipesError> {
    if !super::is_id(id) {
        return Err(RegisterRecipesError::InvalidId { id: id.to_owned() });
    }
    if matches!(id.split_once(':'), Some(("create" | "minecraft", _))) {
        return Err(RegisterRecipesError::ReservedNamespace { id: id.to_owned() });
    }
    Ok(())
}

/// A loaded recipe of an addon's processing recipe type (`ProcessingRecipe`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ProcessingRecipe {
    /// The recipe's id.
    pub id: String,
    /// Its type, as registered (`mymod:magnetizing`).
    pub recipe_type: String,
    /// The items each item ingredient takes, by id.
    pub ingredients: Vec<Vec<String>>,
    /// Its fluid ingredients (`getFluidIngredients`).
    pub fluid_ingredients: Vec<FluidIngredient>,
    /// The items it makes, each by its chance (`getRollableResults`).
    pub results: Vec<ProcessingOutput>,
    /// The fluids it makes (`getFluidResults`).
    pub fluid_results: Vec<FluidStack>,
    /// `heat_requirement` (`getRequiredHeat`).
    pub heat: HeatCondition,
    /// `processing_time` in ticks (`0` when omitted).
    pub processing_time: i32,
    /// The recipe's file as the game holds it, as JSON text, for an addon's own fields.
    pub json: String,
}

/// A result of a [`ProcessingRecipe`] (`ProcessingOutput`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ProcessingOutput {
    /// The stack it makes, components and all.
    pub stack: ItemStack,
    /// The chance each item of the stack is made, `0.0..=1.0` (`1.0` when omitted).
    pub chance: f32,
}

/// A fluid ingredient of a [`ProcessingRecipe`] (`SizedFluidIngredient`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FluidIngredient {
    /// The fluid, saved whole as [`Fill::fluid_key`](super::spouting::Fill::fluid_key) is
    /// (`minecraft:water`), or `#` and a fluid tag (`#c:milk`).
    pub fluid: String,
    /// How much of it, in mB.
    pub amount: u32,
}

impl FluidIngredient {
    /// Whether `fluid` is one it takes, and enough of it (`SizedFluidIngredient.test`). A fluid
    /// named by its id matches with exactly its components, a tag with any.
    pub fn test(&self, host: &dyn Host, fluid: &FluidStack) -> bool {
        crate::glue::processing::addon_recipes::takes_fluid(host, self, fluid)
    }
}

/// What the files of a recipe type may hold, as a Java recipe class says by overriding
/// `getMaxInputCount`, `getMaxOutputCount`, `getMaxFluidInputCount`, `getMaxFluidOutputCount`,
/// `canSpecifyDuration` and `canRequireHeat`. A file with more isn't loaded, and the log says why.
///
/// ```
/// use create::api::recipes::RecipeLimits;
///
/// // One item in, up to four out, each recipe with its own time.
/// let limits = RecipeLimits::new(1, 4).with_duration();
/// assert_eq!((limits.fluid_inputs, limits.heat), (0, false));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RecipeLimits {
    /// The most item ingredients.
    pub inputs: usize,
    /// The most item results.
    pub outputs: usize,
    /// The most fluid ingredients, `0` unless [`Self::with_fluids`] is called.
    pub fluid_inputs: usize,
    /// The most fluid results, `0` unless [`Self::with_fluids`] is called.
    pub fluid_outputs: usize,
    /// Whether a file may give a `processing_time`.
    pub duration: bool,
    /// Whether a file may give a `heat_requirement`.
    pub heat: bool,
}

impl RecipeLimits {
    /// Up to `inputs` item ingredients and `outputs` item results, and nothing else.
    pub const fn new(inputs: usize, outputs: usize) -> Self {
        Self {
            inputs,
            outputs,
            fluid_inputs: 0,
            fluid_outputs: 0,
            duration: false,
            heat: false,
        }
    }

    /// With up to `inputs` fluid ingredients and `outputs` fluid results too.
    pub const fn with_fluids(mut self, inputs: usize, outputs: usize) -> Self {
        self.fluid_inputs = inputs;
        self.fluid_outputs = outputs;
        self
    }

    /// With a `processing_time` of each recipe's own.
    pub const fn with_duration(mut self) -> Self {
        self.duration = true;
        self
    }

    /// With a `heat_requirement`.
    pub const fn with_heat(mut self) -> Self {
        self.heat = true;
        self
    }
}

/// Registers recipe type `recipe_type` for an addon's own machine (`StandardProcessingRecipe`
/// with an `IRecipeTypeInfo` of its own), its files holding no more than `limits`.
///
/// Call from `Hooks::register` on both sides. Create registers the type and a serializer of the
/// same id, so don't register either yourself. Its files are written as Create's: `ingredients`
/// (items, and fluids, of 1000 mB when a typed one has no `amount`), `results` (items with an
/// optional `count`, `components` and `chance`, and fluids with an `amount`), and an optional
/// `processing_time` and `heat_requirement`; any other field is the addon's, in [`ProcessingRecipe::json`]. A recipe
/// with an item or a fluid that isn't there is left out. They are read again on every data
/// reload. A second call for the same type replaces its limits.
pub fn register_recipe_type(
    r: &mut dyn Registrar,
    recipe_type: &str,
    limits: RecipeLimits,
) -> Result<(), RegisterRecipesError> {
    own_id(recipe_type)?;
    crate::glue::processing::addon_recipes::register_type(r, recipe_type, limits);
    Ok(())
}

/// The loaded recipes of `recipe_type`, registered with [`register_recipe_type`], in data order.
///
/// Server thread only: `None` elsewhere, before recipes load, and for a type not registered.
pub fn recipes(recipe_type: &str) -> Option<Vec<ProcessingRecipe>> {
    crate::glue::processing::addon_recipes::recipes(recipe_type)
}

/// The first recipe of `recipe_type` whose one item ingredient takes `stack`
/// (`IRecipeTypeInfo.find` with a `SingleRecipeInput`). A recipe of several is never found here:
/// look through [`recipes`]. A recipe's fluids and heat are the machine's to check.
///
/// Server thread only: `None` elsewhere, and before recipes load.
pub fn find(
    host: &dyn ServerHost,
    recipe_type: &str,
    stack: &ItemStack,
) -> Option<ProcessingRecipe> {
    crate::glue::processing::addon_recipes::find(host, recipe_type, stack)
}

/// The items `recipe` makes this time (`ProcessingRecipe.rollResults`): each result's count less one
/// for each roll of the level's random above its chance, those left with none taken out. Each call
/// rolls again.
pub fn roll(
    host: &mut dyn ServerHost,
    level: LevelRef,
    recipe: &ProcessingRecipe,
) -> Vec<ItemStack> {
    crate::glue::processing::addon_recipes::roll(host, level, recipe)
}

/// A loaded recipe a [`ConvertFn`] is asked about.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct SourceRecipe<'a> {
    /// The recipe's id.
    pub id: &'a str,
    /// Its file as the game holds it, as JSON text.
    pub json: &'a str,
}

/// A recipe for one of Create's machines, made from another ([`register_conversion`]).
///
/// The JSON text is that of the machine's own recipe file; a `type` in it isn't looked at.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Converted {
    /// For the mechanical saw, as a `create:cutting` file: one ingredient, `results`,
    /// `processing_time`.
    Cutting(String),
    /// For the deployer, as a `create:deploying` file: the item worked on and the item held,
    /// `results`, `keep_held_item`.
    Deploying(String),
}

/// Turns a recipe into those Create's machines run for it: none, one or several.
pub type ConvertFn = fn(&SourceRecipe<'_>) -> Vec<Converted>;

/// Has Create's saw and deployer run recipes of another type too: each time data loads, `convert`
/// is asked about every recipe of `source_type`, and what it answers joins `create:cutting` and
/// `create:deploying`, after their own recipes (as `RuntimeDataGenerator` writes such recipes from
/// others).
///
/// `id` names the registration (`mymod:cutting_board`); registering it again replaces it where it
/// stands. `source_type` is any recipe type the game lists: another mod's, a vanilla one, or the
/// addon's own registered with [`register_recipe_type`]. Nothing is asked while no mod registers
/// it. A made recipe keeps the id of the one it is made from, so one ending in `_manual_only` is
/// left out, as Create leaves such recipes out of its machines. One that can't be read is logged
/// and left out. If `convert` panics, all it made is.
///
/// Call from `Hooks::register`, on the server or on both sides.
pub fn register_conversion(
    id: &str,
    source_type: &str,
    convert: ConvertFn,
) -> Result<(), RegisterRecipesError> {
    own_id(id)?;
    if !super::is_id(source_type) {
        return Err(RegisterRecipesError::InvalidId {
            id: source_type.to_owned(),
        });
    }
    crate::glue::processing::addon_recipes::register_conversion(id, source_type, convert);
    Ok(())
}

/// The priority of a sequenced assembly's step in a deployer's search.
pub const SEQUENCED_ASSEMBLY_PRIORITY: i32 = 100;
/// The priority of `create:deploying` and `create:item_application` recipes in a deployer's
/// search.
pub const DEPLOYING_PRIORITY: i32 = 50;

/// A deployer looking for a recipe (`DeployerRecipeSearchEvent`).
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct DeployerSearch<'a> {
    /// The server, for reads.
    pub host: &'a dyn ServerHost,
    /// The level the deployer is in.
    pub level: LevelRef,
    /// The deployer's position, two blocks above the belt or depot.
    pub deployer: [i32; 3],
    /// The stack on the belt or depot under it; one item of it is worked on.
    pub stack: &'a ItemStack,
    /// What the deployer holds.
    pub held: &'a ItemStack,
    /// The priority of the recipe found so far, `0` with none: only a recipe above it is taken
    /// (`shouldAddRecipeWithPriority`).
    pub priority: i32,
}

/// What a [`DeployerSearchFn`] answers when it has something to say.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum DeployerAnswer {
    /// This recipe, when its priority is above the one found so far (`addRecipe`).
    Recipe(DeployerRecipe),
    /// No recipe at all, whatever was found (`setCanceled`).
    Cancel,
}

/// A recipe offered to a deployer.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct DeployerRecipe {
    /// Its priority, above [`DeployerSearch::priority`] to be taken.
    pub priority: i32,
    /// What one item becomes: each stack, and the chance each item of it is made
    /// (`ProcessingOutput`). With none the item is used up.
    pub results: Vec<(ItemStack, f32)>,
    /// Whether the deployer keeps what it holds as it is (`shouldKeepHeldItem`); otherwise a tool
    /// wears by one and anything else is used up.
    pub keep_held: bool,
}

impl DeployerRecipe {
    /// A recipe of `priority` making each of `results`, using up or wearing what is held.
    pub fn new(priority: i32, results: Vec<ItemStack>) -> Self {
        Self {
            priority,
            results: results.into_iter().map(|stack| (stack, 1.0)).collect(),
            keep_held: false,
        }
    }

    /// With `stack` made too, each item of it by `chance`.
    pub fn with_chance(mut self, stack: ItemStack, chance: f32) -> Self {
        self.results.push((stack, chance));
        self
    }

    /// Leaving what the deployer holds as it is.
    pub fn keep_held(mut self) -> Self {
        self.keep_held = true;
        self
    }
}

/// Answers a deployer's search, or `None` to leave it as it is.
///
/// Called on the server thread while a deployer facing down holds something over a stack on a belt
/// or depot, as often as every tick, and again when it applies the recipe: answer cheaply, change
/// nothing, and answer the same until the stack is gone. Not called when sand paper is held over an
/// item it polishes.
pub type DeployerSearchFn = fn(&DeployerSearch<'_>) -> Option<DeployerAnswer>;

/// Has `search` answer Create's deployers as they look for a recipe (`DeployerRecipeSearchEvent`),
/// after Create's own were looked for.
///
/// `id` names the registration (`mymod:cutting_board`); registering it again replaces it where it
/// stands. Several are asked in the order they were registered, each told the highest priority so
/// far; one that cancels ends the search.
///
/// Call from `Hooks::register`, on the server or on both sides (clients never ask).
pub fn register_deployer_search(
    id: &str,
    search: DeployerSearchFn,
) -> Result<(), RegisterRecipesError> {
    own_id(id)?;
    crate::glue::processing::addon_recipes::register_search(id, search);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registrations_take_ids_of_their_own_mod() {
        let convert: ConvertFn = |_| Vec::new();
        let search: DeployerSearchFn = |_| None;
        for bad in ["cutting", "mymod:", "MyMod:cutting", "a:b:c"] {
            let refused = Err(RegisterRecipesError::InvalidId { id: bad.into() });
            assert_eq!(
                register_conversion(bad, "farm:cutting", convert),
                refused.clone()
            );
            assert_eq!(
                register_conversion("mymod:board", bad, convert),
                refused.clone()
            );
            assert_eq!(register_deployer_search(bad, search), refused);
        }
        for reserved in ["create:cutting", "minecraft:cutting"] {
            let refused = Err(RegisterRecipesError::ReservedNamespace {
                id: reserved.into(),
            });
            assert_eq!(
                register_conversion(reserved, "farm:cutting", convert),
                refused.clone()
            );
            assert_eq!(register_deployer_search(reserved, search), refused);
        }
    }
}
