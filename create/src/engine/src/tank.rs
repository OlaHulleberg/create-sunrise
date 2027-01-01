//! Create's fluid tank (`FluidTankBlock`, `FluidTankBlockEntity`, `FluidTankRenderer`) and its
//! multiblocks (`ConnectivityHandler`): tanks placed together form tanks up to 3 wide and 32 high
//! with the lowest corner as controller; 8 buckets (`fluidTankCapacity`) of one fluid a block,
//! buckets in and out for creative players (Create 6 leaves survival to spouts and drains), drawn
//! as a box of the fluid at its level over the whole tank.

use crate::config::Server;
use crate::language::Language;
use crate::potion::Contents;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

/// A fluid a tank holds (`FluidStack` without its amount): any registered fluid with its
/// components. Vanilla's, Create's and milk have their own names; any other is [`Fluid::Other`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fluid {
    Water,
    Lava,
    /// Create's own (`AllFluids`), with their blocks in the world (`create:honey`).
    Honey,
    Chocolate,
    /// NeoForge's milk (`NeoForgeMod.MILK`), which Create enables.
    Milk,
    /// Builder's tea (`create:tea`): no bucket, no block.
    Tea,
    /// A potion (`PotionFluid`): its whole contents and the bottle it came from. A regular
    /// water bottle is plain water (`PotionFluidHandler.getFluidFromPotion`).
    Potion(Potion),
    /// Any other fluid, or one of the above with components of its own
    /// (`FluidStack.isSameFluidSameComponents`).
    Other(Other),
}

/// A fluid by its key: its id, then `#` and the hex of its canonical component patch when it
/// has one (as the glue names an item with components). Interned, so `Fluid` stays `Copy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Other {
    key: &'static str,
}

/// What the game says of a fluid that isn't one of the named ones, learned by the glue: its
/// bucket (`Fluid.getBucket`), whether it has a block to be placed as (`createLegacyBlock`), and
/// whether it is in the water, lava and milk tags (`FluidTags.WATER`, `FluidTags.LAVA`,
/// `Tags.Fluids.MILK`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub bucket: Option<String>,
    pub placeable: bool,
    pub water: bool,
    pub lava: bool,
    pub milk: bool,
}

/// How many fluids with components of their own are kept apart before a handler takes no new one
/// ([`Fluid::offered`]), so no stream of component patches grows memory without end. What a save
/// holds is always kept ([`Fluid::of_key`]).
pub const MAX_PATCHED: usize = 4096;

/// Whether a new key with component hex `hex` is kept, `patched` such keys being kept already.
fn admits(patched: usize, hex: &str) -> bool {
    hex.is_empty() || patched < MAX_PATCHED
}

fn others() -> std::sync::MutexGuard<'static, HashSet<&'static str>> {
    static ALL: std::sync::OnceLock<std::sync::Mutex<HashSet<&'static str>>> =
        std::sync::OnceLock::new();
    ALL.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn facts() -> std::sync::MutexGuard<'static, HashMap<String, &'static Facts>> {
    static ALL: std::sync::OnceLock<std::sync::Mutex<HashMap<String, &'static Facts>>> =
        std::sync::OnceLock::new();
    ALL.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn names() -> std::sync::MutexGuard<'static, HashMap<String, String>> {
    static ALL: std::sync::OnceLock<std::sync::Mutex<HashMap<String, String>>> =
        std::sync::OnceLock::new();
    ALL.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Keeps what the game says of fluid `id` (no components), for [`Fluid::bucket`],
/// [`Fluid::of_bucket`], [`Fluid::placeable`] and the effects and reactions that go by tag.
pub fn learn(id: &str, f: Facts) {
    let mut all = facts();
    if all.get(id).is_some_and(|h| **h == f) {
        return;
    }
    all.insert(id.to_owned(), Box::leak(Box::new(f)));
}

/// Keeps fluid `id`'s name as a client's lang gives it, for [`Fluid::name`].
pub fn learn_name(id: &str, name: String) {
    names().insert(id.to_owned(), name);
}

/// The ids of the fluids interned as [`Fluid::Other`] so far, each once; their count only
/// grows.
pub fn other_ids() -> Vec<&'static str> {
    let mut ids: Vec<&'static str> = others()
        .iter()
        .map(|k| k.split_once('#').map_or(*k, |k| k.0))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// How many fluids have been interned as [`Fluid::Other`].
pub fn others_count() -> usize {
    others().len()
}

/// What the glue learned of fluid `id` (no components); none before it met the fluid.
pub fn facts_of(id: &str) -> Option<&'static Facts> {
    facts().get(id).copied()
}

impl Other {
    /// Its key: the id, `#` and the components' hex when it has any.
    pub fn key(self) -> &'static str {
        self.key
    }
    /// Its registry id.
    pub fn id(self) -> &'static str {
        self.key.split_once('#').map_or(self.key, |k| k.0)
    }
    /// The hex of its component patch, when it has one.
    pub fn components(self) -> Option<&'static str> {
        self.key.split_once('#').map(|k| k.1)
    }
}

/// A recipe's fluid ingredient (`FluidIngredient`): one fluid, or any fluid in a tag, tested
/// against a tank's fluid (`SizedFluidIngredient.test`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ingredient {
    Fluid(Fluid),
    Tag(FluidTag),
}

/// A fluid tag a recipe names, its members as the glue learned them ([`learn_tag`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FluidTag {
    name: &'static str,
}

fn tags() -> std::sync::MutexGuard<'static, HashMap<&'static str, Vec<String>>> {
    static ALL: std::sync::OnceLock<std::sync::Mutex<HashMap<&'static str, Vec<String>>>> =
        std::sync::OnceLock::new();
    ALL.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Keeps the ids of the fluids in tag `name`, in the tag's order, as the game gives them.
pub fn learn_tag(name: &str, members: Vec<String>) -> FluidTag {
    let tag = FluidTag::of(name);
    tags().insert(tag.name, members);
    tag
}

impl FluidTag {
    /// The tag of name `name` (`c:honey`), interned; its members none until learned.
    pub fn of(name: &str) -> FluidTag {
        let mut all = tags();
        let name = match all.get_key_value(name) {
            Some((k, _)) => *k,
            None => {
                let k: &'static str = Box::leak(name.to_owned().into_boxed_str());
                all.insert(k, Vec::new());
                k
            }
        };
        FluidTag { name }
    }
    pub fn name(self) -> &'static str {
        self.name
    }
    /// Its fluids, without components: the port's own one in it ([`Fluid::of_tag`]), then the
    /// game's in the tag's order.
    pub fn fluids(self) -> Vec<Fluid> {
        let mut out: Vec<Fluid> = Fluid::of_tag(self.name).into_iter().collect();
        for f in tags()
            .get(self.name)
            .into_iter()
            .flatten()
            .filter_map(|id| Fluid::of_registry_id(id))
        {
            if !out.contains(&f) {
                out.push(f);
            }
        }
        out
    }
    /// `FluidState.is(TagKey)`: whether the fluid, its components aside, is in the tag.
    pub fn holds(self, fluid: Fluid) -> bool {
        let fluid = fluid.without_components();
        Fluid::of_tag(self.name) == Some(fluid)
            || tags()
                .get(self.name)
                .is_some_and(|m| m.iter().any(|f| f == fluid.id()))
    }
}

impl Ingredient {
    /// One fluid matches with exactly its components; a tag ignores them, as Create's do.
    pub fn test(self, fluid: Fluid) -> bool {
        match self {
            Ingredient::Fluid(f) => f == fluid,
            Ingredient::Tag(t) => t.holds(fluid),
        }
    }
    /// The fluids it is made of (`getFluids`): the one, or the tag's.
    pub fn fluids(self) -> Vec<Fluid> {
        match self {
            Ingredient::Fluid(f) => vec![f],
            Ingredient::Tag(t) => t.fluids(),
        }
    }
    /// Its key: a fluid's ([`Fluid::key`]), or `#` and a tag's name.
    pub fn key(self) -> String {
        match self {
            Ingredient::Fluid(f) => f.key(),
            Ingredient::Tag(t) => format!("#{}", t.name),
        }
    }
    pub fn of_key(key: &str) -> Option<Ingredient> {
        match key.strip_prefix('#') {
            Some(tag) => Some(Ingredient::Tag(FluidTag::of(tag))),
            None => Fluid::of_key(key).map(Ingredient::Fluid),
        }
    }
}

/// A potion fluid's components (`PotionFluid.of`): its `PotionContents` (custom effects, colour
/// and name included) and its bottle (`POTION_FLUID_BOTTLE_TYPE`). Potions of different
/// contents or bottles are different fluids.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Potion {
    pub contents: &'static Contents,
    pub bottle: Bottle,
}

/// `PotionFluid.BottleType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bottle {
    Regular,
    Splash,
    Lingering,
}

impl Bottle {
    pub const ALL: [Bottle; 3] = [Bottle::Regular, Bottle::Splash, Bottle::Lingering];
    /// `PotionFluidHandler.bottleTypeFromItem`.
    pub fn of_item(item: &str) -> Option<Bottle> {
        Some(match item {
            "minecraft:potion" => Bottle::Regular,
            "minecraft:splash_potion" => Bottle::Splash,
            "minecraft:lingering_potion" => Bottle::Lingering,
            _ => return None,
        })
    }
    /// `PotionFluidHandler.itemFromBottleType`.
    pub fn item(self) -> &'static str {
        match self {
            Bottle::Regular => "minecraft:potion",
            Bottle::Splash => "minecraft:splash_potion",
            Bottle::Lingering => "minecraft:lingering_potion",
        }
    }
}

/// The registered potions' ids in the order the fluids' old saved indices count them.
fn legacy_potion(i: usize) -> Option<&'static str> {
    crate::potion::POTIONS.get(i).map(|p| p.0)
}

/// The first index of the potions in old saves ([`Fluid::from_legacy_index`]): 3 bottles each.
const FIRST_POTION: u8 = 6;

/// The longest name [`Potion::shown_item`] gives whole, in bytes. An NBT string holds 65,535.
const LONGEST_SHOWN: usize = 1024;

impl Potion {
    /// The registered potion `id` alone in `bottle`.
    pub fn of(id: &str, bottle: Bottle) -> Option<Potion> {
        (!id.is_empty()).then(|| Potion::new(Contents::of(id), bottle))
    }
    /// A potion fluid of `contents` in `bottle`.
    pub fn new(contents: Contents, bottle: Bottle) -> Potion {
        Potion {
            contents: crate::potion::intern(contents),
            bottle,
        }
    }
    /// The potion of a potion item named as [`potion_item`] does (a bare bottle holding none),
    /// its own data after `#` aside.
    pub fn of_item(item: &str) -> Option<Potion> {
        let item = crate::arm::item_id(item);
        let (item, contents) = item.split_once('|').unwrap_or((item, ""));
        let bottle = Bottle::of_item(item)?;
        Some(Potion::new(Contents::decode(contents)?, bottle))
    }
    /// Its registered potion's id.
    pub fn id(self) -> Option<&'static str> {
        self.contents.potion.as_deref()
    }
    /// `PotionFluidType.getTintColor` (`PotionContents.getColor`), 0xRRGGBB.
    pub fn color(self) -> u32 {
        self.contents.color()
    }
    /// The filled bottle (`PotionFluidHandler.fillBottle`), named as [`potion_item`] does.
    pub fn item(self) -> String {
        potion_item(self.bottle.item(), &self.contents.encode())
    }
    /// [`Potion::item`] for a client that only draws the bottle: one with contents too long to
    /// send as a string is named with their colour alone.
    pub fn shown_item(self) -> String {
        let item = self.item();
        if item.len() <= LONGEST_SHOWN {
            return item;
        }
        let colour = Contents {
            custom_color: Some(self.color() as i32),
            ..Contents::default()
        };
        potion_item(self.bottle.item(), &colour.encode())
    }
    /// Its English name, as its bottle's (`PotionFluidType.getDescriptionId`).
    pub fn name(self) -> String {
        let bottle = self.bottle.item().trim_start_matches("minecraft:");
        crate::potion::english_name(bottle, self.contents.name_suffix())
    }
    /// The key of its name (`Potion.getName`).
    pub fn name_key(self) -> String {
        let bottle = self.bottle.item().trim_start_matches("minecraft:");
        format!(
            "item.minecraft.{bottle}.effect.{}",
            self.contents.name_suffix()
        )
    }
}

/// How the engine names a potion item with its contents: the item, a bar, the contents
/// (`Contents::encode`: `minecraft:potion|minecraft:swiftness` for a lone potion); the glue
/// gives the stack its `potion_contents`.
pub fn potion_item(item: &str, contents: &str) -> String {
    format!("{item}|{contents}")
}

/// A potion item named as [`potion_item`] does: the item and its encoded contents.
pub fn split_potion_item(item: &str) -> Option<(&str, &str)> {
    let (item, potion) = crate::arm::item_id(item).split_once('|')?;
    Bottle::of_item(item)?;
    Some((item, potion))
}

/// `PotionFluidHandler.getFluidFromPotionItem` for a potion item named as [`potion_item`]
/// does (a bare bottle holds no contents; a stack's own data after `#` aside): a regular water
/// bottle without custom effects is water, any other its potion fluid, all its contents kept.
/// None for anything else.
pub fn potion_fluid(item: &str) -> Option<Fluid> {
    let p = Potion::of_item(item)?;
    if p.bottle == Bottle::Regular && p.contents.is_water() {
        return Some(Fluid::Water);
    }
    Some(Fluid::Potion(p))
}

/// `FluidTankBlock.useItemOn`: the pitch of a bucket emptied into or filled from a tank that
/// holds `amount`, lower the fuller it is up to sixteen blocks' worth; `random` is 0 to 1.
pub fn bucket_pitch(amount: u32, a_block: u32, random: f32) -> f32 {
    let full = amount as f32 / (a_block as f32 * 16.0);
    (1.0 - full).clamp(0.0, 1.0) / 1.5 + 0.5 + (random - 0.5) / 4.0
}

impl Fluid {
    /// The registry id of every potion fluid (`AllFluids.POTION`).
    pub const POTION_ID: &'static str = "create:potion";
    /// The fluids with a fixed index (all but the potions).
    pub const ALL: [Fluid; 6] = [
        Fluid::Water,
        Fluid::Lava,
        Fluid::Honey,
        Fluid::Chocolate,
        Fluid::Milk,
        Fluid::Tea,
    ];

    /// How it is saved and sent whole: its id, a potion as its filled bottle
    /// (`minecraft:splash_potion|<contents>`, [`potion_item`]), another fluid with components
    /// as its [`Other::key`].
    pub fn key(self) -> String {
        match self {
            Fluid::Potion(p) => p.item(),
            Fluid::Other(o) => o.key.to_owned(),
            f => f.id().to_owned(),
        }
    }
    /// A fluid saved by [`Fluid::key`]: a named fluid, a potion, or any other fluid id (with
    /// its components' hex after `#`).
    pub fn of_key(key: &str) -> Option<Fluid> {
        if key.contains('|') {
            return Potion::of_item(key).map(Fluid::Potion);
        }
        Fluid::named(key)
    }
    /// The fluid of registry id `id` with no components; None for what isn't an id.
    pub fn of_registry_id(id: &str) -> Option<Fluid> {
        if id.contains('#') {
            return None;
        }
        Fluid::named(id)
    }
    /// Fluid `key` ([`Fluid::of_key`]) as something outside offers it: none for one more with
    /// components of its own than are kept apart.
    pub fn offered(key: &str) -> Option<Fluid> {
        let (_, hex) = key.split_once('#').unwrap_or((key, ""));
        let known = {
            let all = others();
            all.contains(key) || admits(all.iter().filter(|k| k.contains('#')).count(), hex)
        };
        known.then(|| Fluid::of_key(key)).flatten()
    }
    /// Fluid `key` ([`Other::key`]): one of the named fluids when it is one without
    /// components, else interned as [`Fluid::Other`].
    fn named(key: &str) -> Option<Fluid> {
        if let Some(f) = Fluid::ALL.into_iter().find(|f| f.id() == key) {
            return Some(f);
        }
        let (id, hex) = key.split_once('#').unwrap_or((key, ""));
        let (ns, path) = id.split_once(':')?;
        let valid_ns = |c: char| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.');
        if ns.is_empty()
            || path.is_empty()
            || !ns.chars().all(valid_ns)
            || !path.chars().all(|c| valid_ns(c) || c == '/')
            || (key.contains('#') && (hex.is_empty() || hex.len() % 2 != 0))
            || !hex.chars().all(|c| c.is_ascii_hexdigit())
            || id == Fluid::POTION_ID
            || id == "minecraft:empty"
        {
            return None;
        }
        let mut all = others();
        let key = match all.get(key) {
            Some(k) => *k,
            None => {
                let k: &'static str = Box::leak(key.to_owned().into_boxed_str());
                all.insert(k);
                k
            }
        };
        Some(Fluid::Other(Other { key }))
    }
    /// A fluid by the number old saves gave it (255 none): the fixed fluids, then the
    /// registered potions three bottles each.
    pub fn from_legacy_index(i: u8) -> Option<Fluid> {
        if let Some(f) = Fluid::ALL.get(usize::from(i)) {
            return Some(*f);
        }
        let n = i.checked_sub(FIRST_POTION)?;
        let id = legacy_potion(usize::from(n / 3))?;
        Potion::of(&format!("minecraft:{id}"), Bottle::ALL[usize::from(n % 3)]).map(Fluid::Potion)
    }
    /// Its registry id.
    pub fn id(self) -> &'static str {
        match self {
            Fluid::Water => "minecraft:water",
            Fluid::Lava => "minecraft:lava",
            Fluid::Honey => "create:honey",
            Fluid::Chocolate => "create:chocolate",
            Fluid::Milk => "minecraft:milk",
            Fluid::Tea => "create:tea",
            Fluid::Potion(_) => Fluid::POTION_ID,
            Fluid::Other(o) => o.id(),
        }
    }
    /// `FluidHelper.isWater`: water, still or flowing (`convertToStill`), whatever its
    /// components.
    pub fn is_water(self) -> bool {
        matches!(self.id(), "minecraft:water" | "minecraft:flowing_water")
    }
    /// Whether it is in the water tag (`FluidTags.WATER`): water, or another fluid the game
    /// puts there.
    pub fn water_tagged(self) -> bool {
        match self.without_components() {
            Fluid::Water => true,
            Fluid::Other(o) => facts_of(o.id()).is_some_and(|f| f.water),
            _ => false,
        }
    }
    /// Whether it is in the lava tag (`FluidTags.LAVA`).
    pub fn lava_tagged(self) -> bool {
        match self.without_components() {
            Fluid::Lava => true,
            Fluid::Other(o) => facts_of(o.id()).is_some_and(|f| f.lava),
            _ => false,
        }
    }
    /// Whether it is in the milk tag (`Tags.Fluids.MILK`).
    pub fn milk_tagged(self) -> bool {
        match self.without_components() {
            Fluid::Milk => true,
            Fluid::Other(o) => facts_of(o.id()).is_some_and(|f| f.milk),
            _ => false,
        }
    }
    /// The port's own fluid that vanilla, NeoForge or Create puts in tag `tag`, whatever the
    /// game's tag holds: on Dev `814d486` `c:milk` holds nothing, though NeoForge's milk
    /// (`enableMilkFluid`) is in it (as [`Fluid::milk_tagged`] has it).
    pub fn of_tag(tag: &str) -> Option<Fluid> {
        Some(match tag {
            "minecraft:water" | "c:water" => Fluid::Water,
            "minecraft:lava" | "c:lava" => Fluid::Lava,
            "c:honey" => Fluid::Honey,
            "c:chocolate" => Fluid::Chocolate,
            "c:milk" => Fluid::Milk,
            "c:tea" => Fluid::Tea,
            _ => return None,
        })
    }
    /// The bucket that holds it; none for tea and potions (virtual fluids), nor for a fluid
    /// with components (a bucket keeps none), nor another fluid the game gives none.
    pub fn bucket(self) -> Option<&'static str> {
        Some(match self {
            Fluid::Water => "minecraft:water_bucket",
            Fluid::Lava => "minecraft:lava_bucket",
            Fluid::Honey => "create:honey_bucket",
            Fluid::Chocolate => "create:chocolate_bucket",
            Fluid::Milk => "minecraft:milk_bucket",
            Fluid::Tea | Fluid::Potion(_) => return None,
            Fluid::Other(o) => {
                o.components().is_none().then_some(())?;
                return facts_of(o.id()).and_then(|f| f.bucket.as_deref());
            }
        })
    }
    /// The fluid a filled bucket holds: a named fluid's, or another the glue learned.
    pub fn of_bucket(item: &str) -> Option<Fluid> {
        Fluid::ALL
            .into_iter()
            .find(|f| f.bucket() == Some(item))
            .or_else(|| {
                let id = facts()
                    .iter()
                    .filter(|(_, f)| f.bucket.as_deref() == Some(item))
                    .map(|(id, _)| id.clone())
                    .min()?;
                Fluid::of_registry_id(&id)
            })
    }
    /// Its name (en_us).
    pub fn name(self) -> String {
        match self {
            Fluid::Water => "Water".into(),
            Fluid::Lava => "Lava".into(),
            Fluid::Honey => "Honey".into(),
            Fluid::Chocolate => "Chocolate".into(),
            Fluid::Milk => "Milk".into(),
            Fluid::Tea => "Builder's Tea".into(),
            Fluid::Potion(p) => p.name(),
            Fluid::Other(o) => names()
                .get(o.id())
                .cloned()
                .unwrap_or_else(|| o.id().to_owned()),
        }
    }
    /// Whether it can be let out into the world as a source block: water, lava, honey and
    /// chocolate, and another fluid with a block (milk, tea and potions have none), whatever
    /// its components (`canBePlacedInLevel` asks the fluid's type).
    pub fn placeable(self) -> bool {
        match self {
            Fluid::Water | Fluid::Lava | Fluid::Honey | Fluid::Chocolate => true,
            Fluid::Other(o) => match Fluid::of_registry_id(o.id()) {
                Some(Fluid::Other(_)) | None => facts_of(o.id()).is_some_and(|f| f.placeable),
                Some(f) => f.placeable(),
            },
            _ => false,
        }
    }
    /// The same fluid without components: what the world holds of it.
    pub fn without_components(self) -> Fluid {
        match self {
            Fluid::Other(o) => Fluid::of_registry_id(o.id()).unwrap_or(self),
            f => f,
        }
    }
}

/// Fluids in the glue's saved and sent int arrays: none is 255, a fixed fluid its index (as old
/// saves had it), any other (a potion) 1000 and its place in a list of keys ([`Fluid::key`])
/// saved and sent beside the array.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Codes {
    pub keys: Vec<String>,
}

/// The first code of a fluid named in a [`Codes`] list.
const FIRST_KEYED: i32 = 1000;

impl Codes {
    /// The number `f` is written as, its key added to the list when it needs one.
    pub fn code(&mut self, f: Option<Fluid>) -> i32 {
        let Some(f) = f else {
            return 255;
        };
        if let Some(i) = Fluid::ALL.iter().position(|a| *a == f) {
            return i as i32;
        }
        let key = f.key();
        let i = match self.keys.iter().position(|k| *k == key) {
            Some(i) => i,
            None => {
                self.keys.push(key);
                self.keys.len() - 1
            }
        };
        FIRST_KEYED + i as i32
    }
    /// The fluid a number written with `keys` stands for (old saves' numbers too).
    pub fn fluid(keys: &[String], code: i32) -> Option<Fluid> {
        if code >= FIRST_KEYED {
            return keys
                .get((code - FIRST_KEYED) as usize)
                .and_then(|k| Fluid::of_key(k));
        }
        Fluid::from_legacy_index(u8::try_from(code).ok()?)
    }
}
/// `FluidType.BUCKET_VOLUME`.
pub const BUCKET: u32 = 1000;
/// `FluidTankBlockEntity.MAX_SIZE`: the widest tank.
pub const MAX_WIDTH: i32 = 3;
/// The tallest tank there is, whatever `fluidTankMaxHeight` says.
pub const MAX_HEIGHT: i32 = u8::MAX as i32;

/// `getCapacityMultiplier`: what a block of a tank holds, `fluidTankCapacity` buckets.
pub fn block_capacity(rules: &Server) -> u32 {
    (rules.fluid_tank_capacity as u32).saturating_mul(BUCKET)
}

/// `getMaxHeight`: how tall a tank forms.
pub fn max_height(rules: &Server) -> i32 {
    rules.fluid_tank_max_height.min(MAX_HEIGHT)
}

/// A tank's contents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tank {
    pub fluid: Option<Fluid>,
    pub amount: u32,
}

impl Tank {
    /// `FluidHelper.tryEmptyItemIntoBE` for a bucket: all of it or nothing.
    pub fn fill(&mut self, fluid: Fluid, capacity: u32) -> bool {
        if self.fluid.is_some_and(|f| f != fluid) || self.amount + BUCKET > capacity {
            return false;
        }
        self.fluid = Some(fluid);
        self.amount += BUCKET;
        true
    }

    /// `FluidTank.fill`: as much of `amount` as fits; what it took.
    pub fn fill_amount(&mut self, fluid: Fluid, amount: u32, capacity: u32) -> u32 {
        if self.fluid.is_some_and(|f| f != fluid) {
            return 0;
        }
        let took = amount.min(capacity.saturating_sub(self.amount));
        if took > 0 {
            self.fluid = Some(fluid);
            self.amount += took;
        }
        took
    }

    /// `FluidTank.drain`: up to `amount`; what came out.
    pub fn drain_amount(&mut self, amount: u32) -> Option<(Fluid, u32)> {
        let fluid = self.fluid?;
        let out = amount.min(self.amount);
        self.amount -= out;
        if self.amount == 0 {
            self.fluid = None;
        }
        (out > 0).then_some((fluid, out))
    }

    /// `FluidHelper.tryFillItemFromBE` for an empty bucket: a whole bucket's worth or nothing.
    pub fn drain(&mut self) -> Option<Fluid> {
        let fluid = self.fluid?;
        if self.amount < BUCKET {
            return None;
        }
        self.amount -= BUCKET;
        if self.amount == 0 {
            self.fluid = None;
        }
        Some(fluid)
    }

    /// `applyFluidTankSize`: what is over `capacity` is lost.
    pub fn truncate(&mut self, capacity: u32) {
        if self.amount > capacity {
            self.drain_amount(self.amount - capacity);
        }
    }
}

/// `FluidTankBlock.Shape` (`shape`): where a tank block shows a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Plain,
    Window,
    WindowNw,
    WindowSw,
    WindowNe,
    WindowSe,
}

impl Shape {
    pub fn name(self) -> &'static str {
        match self {
            Shape::Plain => "plain",
            Shape::Window => "window",
            Shape::WindowNw => "window_nw",
            Shape::WindowSw => "window_sw",
            Shape::WindowNe => "window_ne",
            Shape::WindowSe => "window_se",
        }
    }

    /// `setWindows` for the block `x`, `z` from the controller: one block wide every block has a
    /// window, two wide each its corner window, three wide the middles of the sides; none
    /// without windows.
    pub fn of(window: bool, width: u8, x: i32, z: i32) -> Shape {
        if !window {
            return Shape::Plain;
        }
        match width {
            1 => Shape::Window,
            2 => match (x == 0, z == 0) {
                (true, true) => Shape::WindowNw,
                (true, false) => Shape::WindowSw,
                (false, true) => Shape::WindowNe,
                (false, false) => Shape::WindowSe,
            },
            3 if (x.abs() - z.abs()).abs() == 1 => Shape::Window,
            _ => Shape::Plain,
        }
    }
}

/// A tank's controller (`FluidTankBlockEntity` with `isController`): its size, whether it has
/// windows, and the contents of the whole tank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Multi {
    pub width: u8,
    pub height: u8,
    pub window: bool,
    pub tank: Tank,
}

impl Default for Multi {
    /// A tank as placed: one block, windows, empty.
    fn default() -> Self {
        Multi {
            width: 1,
            height: 1,
            window: true,
            tank: Tank::default(),
        }
    }
}

impl Multi {
    /// `getTotalTankSize`.
    pub fn blocks(&self) -> i32 {
        i32::from(self.width) * i32::from(self.width) * i32::from(self.height)
    }
    /// `a_block` is [`block_capacity`].
    pub fn capacity(&self, a_block: u32) -> u32 {
        (self.blocks() as u32).saturating_mul(a_block)
    }
}

/// Tank members to stage when a contraption restores its blocks. `controller` is the
/// original controller's transformed position; `cells` contains only the surviving members,
/// still in original order. The restored corner owns an intact tank. With a missing member,
/// `FluidTankMountedStorage.unmount` and `ConnectivityHandler.splitMultiAndInvalidate` leave
/// up to one cell's capacity per survivor, controller first, and discard the excess. A
/// blocked controller never receives its mounted storage (`Contraption.addBlocksToWorld`).
pub fn restore_mounted(
    a_block: u32,
    tank: Multi,
    controller: [i32; 3],
    cells: Vec<[i32; 3]>,
) -> Vec<([i32; 3], Option<Multi>)> {
    restore_mounted_with_remainder(a_block, tank, controller, cells).parts
}

/// The restored cells of a carried tank and the fluid not assigned to them.
pub struct MountedSplit {
    pub parts: Vec<([i32; 3], Option<Multi>)>,
    pub remaining: Tank,
}

/// As [`restore_mounted`], but also returns the fluid not assigned to the restored cells.
pub fn restore_mounted_with_remainder(
    a_block: u32,
    tank: Multi,
    controller: [i32; 3],
    cells: Vec<[i32; 3]>,
) -> MountedSplit {
    if !cells.contains(&controller) {
        return MountedSplit {
            parts: Vec::new(),
            remaining: tank.tank,
        };
    }
    let corner = cells.iter().fold(controller, |corner, pos| {
        std::array::from_fn(|i| corner[i].min(pos[i]))
    });
    // The footprint is intact when every one of its `volume` distinct positions is among the
    // cells. Fewer cells than that cannot cover it, so no set is built for those; more may
    // hold duplicates or positions outside it, so membership is still checked per position.
    let volume = usize::try_from(tank.blocks()).unwrap_or(0);
    let intact = cells.len() >= volume && {
        let present: HashSet<[i32; 3]> = cells.iter().copied().collect();
        blocks(corner, tank.width, tank.height).all(|pos| present.contains(&pos))
    };
    if intact {
        let parts = cells
            .into_iter()
            .map(|pos| (pos, (pos == corner).then_some(tank)))
            .collect();
        return MountedSplit {
            parts,
            remaining: Tank::default(),
        };
    }
    let mut remaining = tank.tank;
    let parts = split_cells(a_block, &mut remaining, tank.window, cells)
        .map(|(pos, part)| (pos, Some(part)))
        .collect();
    MountedSplit { parts, remaining }
}

fn split_cells<'a>(
    a_block: u32,
    remaining: &'a mut Tank,
    window: bool,
    cells: impl IntoIterator<Item = [i32; 3]> + 'a,
) -> impl Iterator<Item = ([i32; 3], Multi)> + 'a {
    cells.into_iter().map(move |pos| {
        let part = remaining
            .drain_amount(a_block)
            .map_or(Tank::default(), |(fluid, amount)| Tank {
                fluid: Some(fluid),
                amount,
            });
        (
            pos,
            Multi {
                tank: part,
                window,
                ..Multi::default()
            },
        )
    })
}

/// The block states of a tank block (`notifyMultiUpdated`, `setWindows`, `removeController`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockShape {
    pub top: bool,
    pub bottom: bool,
    pub shape: Shape,
}

/// Per-block entity state retained while another block controls it. `setWindows` changes
/// only the controller's flag; `removeController` restores this block's own flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub controller: [i32; 3],
    pub window: bool,
    /// FluidTankBlockEntity.updateConnectivity, saved as Uninitialized.
    pub update_connectivity: bool,
}

/// FluidTankBlockEntity.write/read: per-member state and controller contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedTank {
    pub part: Part,
    pub multi: Option<Multi>,
}
impl SavedTank {
    /// Compatibility with the old controller-only column format.
    pub fn controller(pos: [i32; 3], multi: Multi) -> Self {
        Self {
            part: Part {
                controller: pos,
                window: multi.window,
                update_connectivity: false,
            },
            multi: Some(multi),
        }
    }
}

/// Every tank of a dimension (`ConnectivityHandler` over `FluidTankBlockEntity`s): each loaded
/// tank block and its controller, each controller's tank. Placement forms immediately;
/// removeController requests reconnection on the member's next tick.
pub struct Tanks {
    /// What a block holds ([`block_capacity`]) and how tall a tank forms ([`max_height`]).
    pub a_block: u32,
    pub max_height: i32,
    /// No tank here is taller: one may be from before `max_height` was lowered.
    tallest: i32,
    pub types: HashMap<[i32; 3], usize>,
    /// Each loaded tank block and its controller (itself for a controller).
    pub parts: HashMap<[i32; 3], Part>,
    /// Controllers and their tank.
    pub multis: HashMap<[i32; 3], Multi>,
    /// Blocks whose part of a tank changed: their block state, drawing and boiler follow.
    pub touched: Vec<[i32; 3]>,
    /// Blocks that stopped being part of a bigger tank (`removeController`: `boiler.clear()`).
    pub cleared: Vec<[i32; 3]>,
    /// Creative fluid tanks (`CreativeSmartFluidTank`): a tank's fluid is all it holds (its
    /// amount is not kept), taken by a new tank that has none and given to every block of a
    /// split one.
    pub creative: bool,
    /// Tank blocks a moving contraption is about to put back, with what their block entity
    /// held (a controller's tank; None for another block of it) and the tick they were staged:
    /// placed, they take it, as a block entity loaded with its data does, and form nothing.
    pub arriving: HashMap<[i32; 3], Arriving>,
}

/// What a tank block put back by a contraption brings ([`Tanks::arriving`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arriving {
    /// A controller's tank; None for another block of it.
    pub saved: Option<Multi>,
    /// The game tick it was staged in.
    pub at: i64,
}

fn add(p: [i32; 3], x: i32, y: i32, z: i32) -> [i32; 3] {
    [p[0] + x, p[1] + y, p[2] + z]
}

/// The blocks of a tank of `width` and `height` from `origin`, in Create's order (y, x, z).
pub fn blocks(origin: [i32; 3], width: u8, height: u8) -> impl Iterator<Item = [i32; 3]> {
    let (w, h) = (i32::from(width), i32::from(height));
    (0..h).flat_map(move |y| (0..w).flat_map(move |x| (0..w).map(move |z| add(origin, x, y, z))))
}

impl Default for Tanks {
    fn default() -> Tanks {
        let rules = Server::default();
        Tanks {
            a_block: block_capacity(&rules),
            max_height: max_height(&rules),
            tallest: max_height(&rules),
            types: HashMap::new(),
            parts: HashMap::new(),
            multis: HashMap::new(),
            touched: Vec::new(),
            cleared: Vec::new(),
            creative: false,
            arriving: HashMap::new(),
        }
    }
}

impl Tanks {
    pub fn configure(&mut self, rules: &Server) {
        self.a_block = block_capacity(rules);
        self.max_height = max_height(rules);
        self.tallest = self.tallest.max(self.max_height);
    }

    /// Restore read's per-member fields after the column's blocks are registered.
    pub fn restore(&mut self, p: [i32; 3], saved: SavedTank) {
        self.load(p, saved.multi);
        self.parts.insert(p, saved.part);
        if saved.part.controller == p {
            self.multis.entry(p).or_default();
        }
    }

    pub fn saved(&self, p: [i32; 3]) -> Option<SavedTank> {
        Some(SavedTank {
            part: *self.parts.get(&p)?,
            multi: self.multis.get(&p).copied(),
        })
    }

    fn insert_part(&mut self, p: [i32; 3], controller: [i32; 3]) {
        if let Some(part) = self.parts.get_mut(&p) {
            part.controller = controller;
        } else {
            self.parts.insert(
                p,
                Part {
                    controller,
                    window: true,
                    update_connectivity: false,
                },
            );
        }
    }

    /// A saved tank `m` stands at `controller`: its loaded blocks rejoin it.
    fn load_multi(&mut self, controller: [i32; 3], mut m: Multi) {
        m.tank.truncate(m.capacity(self.a_block));
        self.tallest = self.tallest.max(i32::from(m.height));
        self.insert_part(controller, controller);
        self.multis.insert(controller, m);
        for q in blocks(controller, m.width, m.height) {
            if q != controller
                && self.parts.contains_key(&q)
                && self.types.get(&q) == self.types.get(&controller)
            {
                self.multis.remove(&q);
                self.insert_part(q, controller);
            }
            self.touched.push(q);
        }
    }

    /// The controller of the tank block at `p`, when both are loaded.
    #[inline]
    pub fn controller(&self, p: [i32; 3]) -> Option<[i32; 3]> {
        let c = self.parts.get(&p)?.controller;
        (self.multis.contains_key(&c) && self.types.get(&p) == self.types.get(&c)).then_some(c)
    }

    /// The tank the block at `p` is part of, and its controller.
    pub fn get(&self, p: [i32; 3]) -> Option<([i32; 3], &Multi)> {
        let c = self.controller(p)?;
        Some((c, self.multis.get(&c)?))
    }

    /// Of the blocks `cells` of a tank that lands, those that do now (`lands`) and those of it that
    /// stand there already, as a crash between the writes of two columns leaves some.
    pub fn whole_again(
        &self,
        cells: &[[i32; 3]],
        lands: impl Fn([i32; 3]) -> bool,
    ) -> Vec<[i32; 3]> {
        let corner = cells
            .iter()
            .copied()
            .reduce(|a, b| std::array::from_fn(|i| a[i].min(b[i])));
        let stands = |p| {
            self.parts
                .get(&p)
                .is_some_and(|s| Some(s.controller) == corner)
        };
        let there = |p: &[i32; 3]| lands(*p) || stands(*p);
        cells.iter().copied().filter(there).collect()
    }

    pub fn get_mut(&mut self, p: [i32; 3]) -> Option<([i32; 3], &mut Multi)> {
        let c = self.controller(p)?;
        Some((c, self.multis.get_mut(&c)?))
    }

    /// The block states the tank block at `p` should have, when its tank is loaded.
    pub fn block_shape(&self, p: [i32; 3]) -> Option<BlockShape> {
        let (c, m) = self.get(p)?;
        Some(BlockShape {
            bottom: c[1] == p[1],
            top: c[1] + i32::from(m.height) - 1 == p[1],
            shape: Shape::of(m.window, m.width, p[0] - c[0], p[2] - c[2]),
        })
    }

    /// A tank block found in a loaded column: the controller of a saved tank (`saved`) takes
    /// its loaded blocks back; a block inside a loaded tank joins it; anything else is a tank
    /// of its own. Nothing forms (`read` without `Uninitialized`).
    pub fn load(&mut self, p: [i32; 3], saved: Option<Multi>) {
        if self.parts.contains_key(&p) {
            return;
        }
        // A creative tank's block that loaded before its controller led itself, and may have been
        // saved so (as a boiler): the tank it stands in takes it back.
        let holder = (saved.is_none() || self.creative).then(|| self.holder(p));
        match (holder.flatten(), saved) {
            (Some(c), saved) => {
                self.insert_part(p, c);
                if saved.is_some() {
                    self.touched.push(p);
                }
            }
            (None, Some(m)) => self.load_multi(p, m),
            (None, None) => {
                self.insert_part(p, p);
                self.multis.insert(p, Multi::default());
            }
        }
    }

    /// The controller of the loaded tank whose space holds `p`: at most 2 west and north, and as
    /// far down as a tank here is tall. A column's blocks load in no particular order, so the
    /// blocks between may come later.
    fn holder(&self, p: [i32; 3]) -> Option<[i32; 3]> {
        for dy in 0..self.tallest {
            for dx in 0..MAX_WIDTH {
                for dz in 0..MAX_WIDTH {
                    let c = add(p, -dx, -dy, -dz);
                    if let Some(m) = self.multis.get(&c)
                        && self.types.get(&p) == self.types.get(&c)
                        && dx < i32::from(m.width)
                        && dz < i32::from(m.width)
                        && dy < i32::from(m.height)
                        && self.parts.get(&c).map(|p| p.controller) == Some(c)
                    {
                        return Some(c);
                    }
                }
            }
        }
        None
    }

    /// Tank blocks a contraption puts back in tick `now`, each with what it held: their
    /// placement takes it.
    pub fn expect(&mut self, parts: Vec<([i32; 3], Option<Multi>)>, now: i64) {
        self.arriving.extend(
            parts
                .into_iter()
                .map(|(p, saved)| (p, Arriving { saved, at: now })),
        );
    }

    /// Before tick `now`'s contraptions: blocks staged in an earlier tick that no placement took
    /// (the notice of their block came before they were staged, or never came). A tank block
    /// that stands there (`tank_at`) without a tank takes what waited for it, its controller
    /// first, as its placement would have; any other is forgotten, so no tank placed there
    /// later takes it.
    pub fn settle_arriving(&mut self, now: i64, tank_at: impl Fn([i32; 3]) -> bool) {
        let mut stale: Vec<([i32; 3], bool)> = self
            .arriving
            .iter()
            .filter(|(_, a)| a.at < now)
            .map(|(p, a)| (*p, a.saved.is_some()))
            .collect();
        stale.sort_by_key(|(p, controller)| (!controller, *p));
        for (p, _) in stale {
            if tank_at(p) && !self.parts.contains_key(&p) {
                self.place(p);
            } else {
                self.arriving.remove(&p);
            }
        }
    }

    /// `FluidTankBlock.onPlace` for a placed tank block: it looks for a tank to form
    /// (`updateConnectivity`, `ConnectivityHandler.formMulti`).
    pub fn place(&mut self, p: [i32; 3]) {
        if self.parts.contains_key(&p) {
            return;
        }
        if let Some(a) = self.arriving.remove(&p) {
            self.load(p, a.saved);
            // `onPositionChanged` of a tank of one block: a bigger one lands as it was
            // (`Contraption.captureMultiblock` drops its `LastKnownPos`).
            if a.saved.is_some_and(|m| m.blocks() == 1)
                && let Some(part) = self.parts.get_mut(&p)
            {
                part.update_connectivity = true;
            }
            self.touched.push(p);
            return;
        }
        self.insert_part(p, p);
        self.multis.insert(p, Multi::default());
        self.touched.push(p);
        self.form(p);
    }

    /// `FluidTankBlock.onRemove`: the tank it was part of splits (`splitMulti`), the fluid shared
    /// among the blocks left, and those blocks form tanks again.
    pub fn remove(&mut self, p: [i32; 3]) {
        self.types.remove(&p);
        let Some(part) = self.parts.remove(&p) else {
            return;
        };
        let c = part.controller;
        self.touched.push(p);
        if c == p {
            if let Some(m) = self.multis.remove(&p) {
                self.cleared.push(p);
                self.split_at(p, m, true);
            }
        } else if let Some(m) = self.multis.get(&c).copied() {
            self.split_at(c, m, false);
        }
    }

    /// A moving contraption takes the tank block at `p` with it (`Contraption.addBlock` keeps
    /// its block entity's data): it leaves its tank without splitting it. A controller's tank
    /// goes with it; None for another block. The block's own state is returned too, for
    /// [`Tanks::restore_part`].
    pub fn take(&mut self, p: [i32; 3]) -> Option<(Part, Option<Multi>)> {
        let part = self.parts.remove(&p)?;
        let multi = (part.controller == p)
            .then(|| self.multis.remove(&p))
            .flatten();
        Some((part, multi))
    }

    /// A tank block a contraption took ([`Tanks::take`]) stands again as it was: still
    /// pointing at its controller, which may not be loaded, and with no tank of its own. False,
    /// and nothing changes, when a tank block already stands at `p`.
    pub fn restore_part(&mut self, p: [i32; 3], part: Part) -> bool {
        match self.parts.entry(p) {
            Entry::Vacant(slot) => {
                slot.insert(part);
                self.touched.push(p);
                true
            }
            Entry::Occupied(_) => false,
        }
    }

    /// Restore the tank blocks that refused removal, in world coordinates. If the whole tank
    /// stayed, it stands intact with the member state in `taken`. Otherwise the standing
    /// blocks take the fluid that [`restore_mounted_with_remainder`] did not assign to the
    /// moving blocks, and form again on their next tick (`splitMultiAndInvalidate`).
    pub fn restore_refused(
        &mut self,
        tank: Multi,
        controller: [i32; 3],
        whole: bool,
        mut remaining: Tank,
        refused: &[[i32; 3]],
        taken: &HashMap<[i32; 3], Part>,
    ) {
        if whole {
            for &p in refused {
                if let Some(&part) = taken.get(&p) {
                    self.parts.insert(p, part);
                } else {
                    self.insert_part(p, controller);
                }
            }
            self.load_multi(controller, tank);
            return;
        }
        for (p, multi) in split_cells(
            self.a_block,
            &mut remaining,
            tank.window,
            refused.iter().copied(),
        ) {
            self.load(p, Some(multi));
            if let Some(part) = self.parts.get_mut(&p) {
                part.window = tank.window;
                part.update_connectivity = true;
            }
        }
    }

    /// A column unloaded: its blocks and controllers go; blocks elsewhere of a tank whose
    /// controller went wait for it (`getControllerBE` is null).
    pub fn unload_column(&mut self, cx: i32, cz: i32) {
        let here = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) == (cx, cz);
        self.multis.retain(|c, _| !here(c));
        self.parts.retain(|p, _| !here(p));
        self.types.retain(|pos, _| !here(pos));
    }

    /// FluidTankBlockEntity.tick clears its connectivity request before formMulti.
    pub fn tick(&mut self, p: [i32; 3]) {
        let Some(part) = self.parts.get_mut(&p) else {
            return;
        };
        if !std::mem::take(&mut part.update_connectivity) {
            return;
        }
        if part.controller == p {
            self.apart(p);
            self.form(p);
        }
    }

    /// A tank saved elsewhere whose blocks all lead themselves here begins as one block
    /// (`onPositionChanged`'s `removeController`).
    fn apart(&mut self, p: [i32; 3]) {
        let leads = |q| self.parts.get(&q).is_some_and(|part| part.controller == q);
        if let Some(m) = self.multis.get(&p).copied()
            && blocks(p, m.width, m.height).all(leads)
            && let Some(m) = self.multis.get_mut(&p)
        {
            (m.width, m.height) = (1, 1);
        }
    }

    /// `preventConnectivityUpdate`.
    fn prevent(&mut self, p: [i32; 3]) {
        if let Some(part) = self.parts.get_mut(&p) {
            part.update_connectivity = false;
        }
    }

    /// `ConnectivityHandler.formMulti` from the tank at `start`: every tank block reachable
    /// westward, downward and northward (at most 3 west and north) is looked at as the corner of
    /// a new tank; the biggest are formed first.
    fn form(&mut self, start: [i32; 3]) {
        let (min_x, min_z) = (start[0] - MAX_WIDTH, start[2] - MAX_WIDTH);
        let mut frontier = std::collections::VecDeque::from([start]);
        let mut visited = HashSet::new();
        let mut cache = HashMap::new();
        let mut queue: Vec<(i32, [i32; 3])> = Vec::new();
        while let Some(part) = frontier.pop_front() {
            if !visited.insert(part) {
                continue;
            }
            let amount = self.try_form(part, true, &mut cache);
            if amount > 1 {
                queue.push((amount, part));
            }
            for next in [
                add(part, -1, 0, 0),
                add(part, 0, -1, 0),
                add(part, 0, 0, -1),
            ] {
                if next[0] <= min_x || next[2] <= min_z || visited.contains(&next) {
                    continue;
                }
                if self.parts.contains_key(&next) && self.types.get(&next) == self.types.get(&start)
                {
                    frontier.push_back(next);
                }
            }
        }
        visited.clear();
        // Java PriorityQueue compares amounts only: equal entries do not sift upward;
        // polling prefers the left child and stops on equality.
        let mut heap: Vec<(i32, [i32; 3])> = Vec::new();
        for entry in queue {
            heap.push(entry);
            let mut i = heap.len() - 1;
            while i > 0 {
                let parent = (i - 1) / 2;
                if heap[i].0 <= heap[parent].0 {
                    break;
                }
                heap.swap(i, parent);
                i = parent;
            }
        }
        while !heap.is_empty() {
            let (_, p) = heap.swap_remove(0);
            let mut i = 0;
            while 2 * i + 1 < heap.len() {
                let mut child = 2 * i + 1;
                if child + 1 < heap.len() && heap[child + 1].0 > heap[child].0 {
                    child += 1;
                }
                if heap[i].0 >= heap[child].0 {
                    break;
                }
                heap.swap(i, child);
                i = child;
            }
            if visited.insert(p) {
                self.try_form(p, false, &mut cache);
            }
        }
    }

    /// `tryToFormNewMulti`: the width (1 to 3) that makes the biggest tank from the controller
    /// `be`, the wider on a tie; formed unless `simulate`. Its size in blocks.
    fn try_form(
        &mut self,
        be: [i32; 3],
        simulate: bool,
        cache: &mut HashMap<[i32; 3], Option<[i32; 3]>>,
    ) -> i32 {
        let Some(m) = self.multis.get(&be).copied() else {
            return 0;
        };
        if self.parts.get(&be).map(|p| p.controller) != Some(be) {
            return 0;
        }
        let (mut best_width, mut best_amount) = (1u8, -1);
        for w in 1..=MAX_WIDTH as u8 {
            let amount = self.of_width(be, w, None, cache);
            if amount < best_amount {
                continue;
            }
            best_width = w;
            best_amount = amount;
        }
        if simulate {
            return best_amount;
        }
        if m.width == best_width && m.blocks() == best_amount {
            return best_amount;
        }
        self.split(be, cache);
        let capacity = (best_amount as u32).saturating_mul(self.a_block);
        if let Some(m) = self.multis.get_mut(&be) {
            m.tank.truncate(capacity);
        }
        self.of_width(be, best_width, Some(capacity), cache);
        self.prevent(be);
        if let Some(m) = self.multis.get_mut(&be) {
            m.width = best_width;
            m.height = (best_amount / i32::from(best_width) / i32::from(best_width)) as u8;
            // `notifyMultiUpdated`, `setWindows` over the whole tank.
            let (w, h) = (m.width, m.height);
            self.touched.extend(blocks(be, w, h));
        }
        best_amount
    }

    /// `tryToFormNewMultiOfWidth`: how many blocks a tank `width` wide from `origin` would hold,
    /// layer by layer while every block is a tank inside it whose fluid matches; with
    /// `capacity` (not simulating) the blocks join it, their fluid poured into it.
    fn of_width(
        &mut self,
        origin: [i32; 3],
        width: u8,
        capacity: Option<u32>,
        cache: &mut HashMap<[i32; 3], Option<[i32; 3]>>,
    ) -> i32 {
        let Some(own) = self.multis.get(&origin).copied() else {
            return 0;
        };
        let fluid = own.tank.fluid;
        let w = i32::from(width);
        let (mut amount, mut height) = (0, 0u8);
        'search: for y in 0..self.max_height {
            for x in 0..w {
                for z in 0..w {
                    let pos = add(origin, x, y, z);
                    if self.types.get(&pos) != self.types.get(&origin) {
                        break 'search;
                    }
                    // ConnectivityHandler.SearchCache retains controller identities through
                    // simulation and creation; splits explicitly invalidate their members.
                    let c = *cache.entry(pos).or_insert_with(|| self.controller(pos));
                    let Some((c, other)) = c.and_then(|c| self.multis.get(&c).map(|m| (c, m)))
                    else {
                        break 'search;
                    };
                    if other.width > width
                        || (other.width == width && i32::from(other.height) >= self.max_height)
                    {
                        break 'search;
                    }
                    let ow = i32::from(other.width);
                    if c != origin
                        && (c[0] < origin[0]
                            || c[2] < origin[2]
                            || c[0] + ow > origin[0] + w
                            || c[2] + ow > origin[2] + w)
                    {
                        break 'search;
                    }
                    if let (Some(f), Some(o)) = (fluid, other.tank.fluid)
                        && f != o
                    {
                        break 'search;
                    }
                }
            }
            amount += w * w;
            height += 1;
        }
        let Some(capacity) = capacity else {
            return amount;
        };
        // Java calls be.modifyExtraData(extraData), rather than part.modifyExtraData:
        // the controller ORs its window flag with itself, leaving it unchanged.
        for pos in blocks(origin, width, height) {
            if pos == origin || !self.parts.contains_key(&pos) {
                continue;
            }
            // A controller's fluid is poured into the new tank (what doesn't fit is lost); a
            // creative tank without fluid takes it (`setContainedFluid`).
            if self.creative {
                if self.parts.get(&pos).map(|p| p.controller) == Some(pos)
                    && let Some(f) = self.multis.get_mut(&pos).and_then(|m| m.tank.fluid.take())
                    && let Some(m) = self.multis.get_mut(&origin)
                    && m.tank.fluid.is_none()
                {
                    m.tank.fluid = Some(f);
                }
            } else if self.parts.get(&pos).map(|p| p.controller) == Some(pos)
                && let Some(t) = self
                    .multis
                    .get_mut(&pos)
                    .map(|m| std::mem::take(&mut m.tank))
                && let Some(f) = t.fluid
                && let Some(m) = self.multis.get_mut(&origin)
            {
                m.tank.fill_amount(f, t.amount, capacity);
            }
            self.split(pos, cache);
            // `setController`: it is part of the new tank.
            if let Some(old) = self.multis.remove(&pos) {
                self.parts.get_mut(&pos).unwrap().window = old.window;
            }
            self.insert_part(pos, origin);
            cache.insert(pos, Some(origin));
            self.prevent(pos);
            self.touched.push(pos);
        }
        amount
    }

    /// `splitMultiAndInvalidate` for the tank the block at `part` is in.
    fn split(&mut self, part: [i32; 3], cache: &mut HashMap<[i32; 3], Option<[i32; 3]>>) {
        let Some((c, m)) = self.get(part).map(|(c, m)| (c, *m)) else {
            return;
        };
        self.split_at(c, m, false);
        if m.width != 1 || m.height != 1 {
            for p in blocks(c, m.width, m.height) {
                if self.parts.get(&p).is_some_and(|part| part.controller == p) {
                    cache.insert(p, Some(p));
                }
            }
        }
    }

    /// `splitMultiAndInvalidate` for the controller `c` (gone when `removed`), unless it is one
    /// block: each surviving block becomes a controller (`removeController`). A live
    /// controller supplies its window flag through extra data; otherwise each member keeps
    /// its own. Fluid is distributed a block's worth at a time in y/x/z order, retaining a
    /// live controller's share there. The blocks form again later.
    fn split_at(&mut self, c: [i32; 3], m: Multi, removed: bool) {
        if m.width == 1 && m.height == 1 {
            return;
        }
        let mut share = m.tank;
        // A creative tank's blocks each keep its fluid (`setContainedFluid`).
        if !self.creative && !removed {
            share.amount = share.amount.saturating_sub(self.a_block);
            if share.amount == 0 {
                share.fluid = None;
            }
            if let Some(own) = self.multis.get_mut(&c) {
                own.tank.truncate(self.a_block);
            }
        }
        for pos in blocks(c, m.width, m.height) {
            if self.parts.get(&pos).map(|p| p.controller) != Some(c) {
                continue;
            }
            let mut tank = if pos == c {
                self.multis.get(&c).map(|m| m.tank).unwrap_or_default()
            } else {
                Tank::default()
            };
            if self.creative {
                tank.fluid = share.fluid;
            } else if let Some(f) = share.fluid
                && pos != c
            {
                let split = share.amount.min(self.a_block);
                tank.fill_amount(f, split, self.a_block);
                share.drain_amount(split);
            }
            self.insert_part(pos, pos);
            // setExtraData(null) is a no-op when the controller was removed.
            // Otherwise the live controller supplies its Boolean before removeController.
            self.multis.insert(
                pos,
                Multi {
                    tank,
                    window: if removed {
                        self.parts[&pos].window
                    } else {
                        m.window
                    },
                    ..Multi::default()
                },
            );
            self.parts.get_mut(&pos).unwrap().window = self.multis[&pos].window;
            self.cleared.push(pos);
            self.touched.push(pos);
            self.parts.get_mut(&pos).unwrap().update_connectivity = true;
        }
    }
}

/// `FluidTankBlockEntity.getFillState`.
pub fn fill_state(m: &Multi, a_block: u32) -> f32 {
    m.tank.amount as f32 / m.capacity(a_block) as f32
}

/// `FluidTankBlockEntity.onFluidStackChanged`: the light of a tank's block `row` rows up, of a fluid
/// that gives `light`. What is below its level shines, the rest faintly; none without windows
/// (`FluidTankBlock.getLightEmission`).
pub fn luminosity(m: &Multi, a_block: u32, light: u8, row: u8) -> u8 {
    let bright = (f32::from(light) / 1.2) as u8;
    let level = (fill_state(m, a_block) * f32::from(m.height) + 1.0) as i32;
    match bright {
        _ if !m.window => 0,
        0 => 0,
        _ if i32::from(row) < level => bright,
        _ => 1,
    }
}

/// `FluidTankRenderer.renderSafe` for a controller: the fluid's box over the whole tank, from its
/// floor (cap and puddle above the bottom) up to `level` (`fluidLevel.getValue(partialTicks)`),
/// inside the hull; None when it is too little to show or the tank has no windows (a boiler).
pub fn fluid_box(m: &Multi, level: f32) -> Option<([f32; 3], [f32; 3])> {
    m.tank.fluid?;
    if !m.window {
        return None;
    }
    let (height, width) = (f32::from(m.height), f32::from(m.width));
    let cap = 1.0 / 4.0;
    let hull = 1.0 / 16.0 + 1.0 / 128.0;
    let puddle = 1.0 / 16.0;
    let total = height - 2.0 * cap - puddle;
    if level < 1.0 / (512.0 * total) {
        return None;
    }
    let clamped = (level * total).clamp(0.0, total);
    // yMin = total + cap + puddle - clamped, then translated down by total - clamped.
    let y0 = cap + puddle;
    Some(([hull, y0, hull], [width - hull, y0 + clamped, width - hull]))
}

/// `IHaveGoggleInformation.containedFluidTooltip` for one tank: its fluid and amount of
/// its capacity, or only its capacity while empty.
pub fn tooltip(tank: Tank, capacity: u32, lang: &dyn Language) -> Vec<crate::gauge::Line> {
    use crate::gauge::goggles;
    let mb = |v: u32| lang.number(f64::from(v)) + &lang.text("generic.unit.millibuckets");
    let mut lines = vec![goggles(
        0,
        vec![(lang.text("gui.goggles.fluid_container"), 0xFFFFFF)],
    )];
    match tank.fluid.filter(|_| tank.amount > 0) {
        Some(f) => {
            lines.push(goggles(1, vec![(lang.fluid(f), 0xAAAAAA)]));
            lines.push(goggles(
                1,
                vec![
                    (mb(tank.amount), 0xFFAA00),
                    (" / ".into(), 0xAAAAAA),
                    (mb(capacity), 0x555555),
                ],
            ));
        }
        None => lines.push(goggles(
            1,
            vec![
                (lang.text("gui.goggles.fluid_container.capacity"), 0xAAAAAA),
                (mb(capacity), 0xFFAA00),
            ],
        )),
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bucket_sounds_lower_the_fuller_the_tank() {
        assert!((bucket_pitch(0, 8000, 0.5) - 7.0 / 6.0).abs() < 1e-6);
        assert!((bucket_pitch(64_000, 8000, 0.5) - 5.0 / 6.0).abs() < 1e-6);
        assert!((bucket_pitch(u32::MAX, 8000, 0.0) - 0.375).abs() < 1e-6);
    }

    #[test]
    fn a_tank_s_goggle_text_is_the_language_s() {
        use crate::language::tests::Keys;
        let text = |amount| -> Vec<String> {
            let fluid = Some(Fluid::Lava);
            let lines = tooltip(Tank { fluid, amount }, 8000, &Keys);
            let line = |l: crate::gauge::Line| l.into_iter().map(|p| p.0).collect::<String>();
            lines.into_iter().map(|l| line(l).trim().into()).collect()
        };
        let (head, mb) = (
            "<gui.goggles.fluid_container>",
            "<generic.unit.millibuckets>",
        );
        let amount = format!("1.500{mb} / 8.000{mb}");
        assert_eq!(text(1500), [head, "minecraft:lava", &amount]);
        let capacity = format!("<gui.goggles.fluid_container.capacity>8.000{mb}");
        assert_eq!(text(0), [head, &capacity]);
    }

    #[test]
    fn a_tank_of_lava_shines_up_to_its_level() {
        let mut m = Multi {
            height: 3,
            ..Multi::default()
        };
        let rows = |m: &Multi| [0, 1, 2].map(|row| luminosity(m, 8000, 15, row));
        m.tank.amount = 1000;
        assert_eq!(rows(&m), [12, 1, 1]);
        m.tank.amount = m.capacity(8000);
        assert_eq!(rows(&m), [12, 12, 12]);
        assert_eq!(luminosity(&m, 8000, 0, 0), 0);
        m.window = false;
        assert_eq!(rows(&m), [0, 0, 0]);
    }

    #[test]
    fn mounted_tank_restores_only_what_fits_in_surviving_members() {
        let bottom = [4, 6, 8];
        let middle = [4, 7, 8];
        let top = [4, 8, 8];
        let full = Multi {
            width: 1,
            height: 3,
            window: false,
            tank: Tank {
                fluid: Some(Fluid::Water),
                amount: 22_000,
            },
        };
        let cell = Multi {
            width: 1,
            height: 1,
            window: false,
            tank: Tank {
                fluid: Some(Fluid::Water),
                amount: 8_000,
            },
        };
        assert_eq!(
            restore_mounted(8000, full, bottom, vec![bottom, middle, top]),
            vec![(bottom, Some(full)), (middle, None), (top, None)]
        );
        assert_eq!(
            restore_mounted(8000, full, bottom, vec![bottom, middle]),
            vec![(bottom, Some(cell)), (middle, Some(cell))]
        );
        assert!(restore_mounted(8000, full, bottom, vec![middle, top]).is_empty());
        let partly_filled = Multi {
            tank: Tank {
                amount: 9_000,
                ..full.tank
            },
            ..full
        };
        let rest = Multi {
            tank: Tank {
                amount: 1_000,
                ..cell.tank
            },
            ..cell
        };
        assert_eq!(
            restore_mounted(8000, partly_filled, bottom, vec![bottom, top]),
            vec![(bottom, Some(cell)), (top, Some(rest))]
        );
    }

    #[test]
    fn mounted_max_size_tank_restores_intact() {
        let corner = [-3, 10, 7];
        let full = Multi {
            width: 3,
            height: 32,
            window: false,
            tank: water(8000 * 288),
        };
        let cells: Vec<_> = blocks(corner, 3, 32).collect();
        assert_eq!(cells.len(), 288);
        let parts = restore_mounted(8000, full, corner, cells.clone());
        assert_eq!(parts.len(), 288);
        for (part, pos) in parts.iter().zip(&cells) {
            assert_eq!(part.0, *pos);
            assert_eq!(part.1, (*pos == corner).then_some(full));
        }
        let split = restore_mounted_with_remainder(8000, full, corner, cells);
        assert_eq!(split.remaining, Tank::default());
    }

    #[test]
    fn mounted_tank_with_duplicate_cells_is_not_intact() {
        let corner = [0, 0, 0];
        let full = Multi {
            width: 2,
            height: 2,
            window: false,
            tank: water(8000 * 8),
        };
        let mut cells: Vec<_> = blocks(corner, 2, 2).collect();
        let missing = cells.pop().unwrap();
        cells.push(corner);
        assert_eq!(cells.len(), 8);
        assert!(!cells.contains(&missing));
        let parts = restore_mounted(8000, full, corner, cells.clone());
        assert_eq!(parts.len(), 8);
        let cell = Multi {
            width: 1,
            height: 1,
            window: false,
            tank: water(8000),
        };
        assert!(parts.iter().all(|part| part.1 == Some(cell)));
        let split = restore_mounted_with_remainder(8000, full, corner, cells);
        assert_eq!(split.remaining.amount, 0);
    }

    #[test]
    fn mounted_partial_footprint_keeps_one_cell_each() {
        let corner = [5, 5, 5];
        let full = Multi {
            width: 3,
            height: 32,
            window: false,
            tank: water(8000 * 288 + 5),
        };
        let mut cells: Vec<_> = blocks(corner, 3, 32).collect();
        cells.pop();
        let split = restore_mounted_with_remainder(8000, full, corner, cells);
        assert_eq!(split.parts.len(), 287);
        assert!(split.parts.iter().all(|part| {
            part.1
                .is_some_and(|m| m.tank == water(8000) && m.width == 1)
        }));
        assert_eq!(split.remaining, water(8000 + 5));
    }

    fn tick_all(t: &mut Tanks) {
        let mut positions: Vec<_> = t.parts.keys().copied().collect();
        positions.sort_by_key(|p| (p[1], p[0], p[2]));
        for p in positions {
            t.tick(p);
        }
    }

    #[test]
    fn uninitialized_tank_reconnects_after_save_and_load() {
        // FluidTankBlockEntity.write/read: Java's upper tank at (0,5,0)
        // saves Uninitialized and forms a 16000 mB, two-high tank next tick.
        let lower = [0, 4, 0];
        let upper = [0, 5, 0];
        let mut original = Tanks::default();
        original.load(lower, None);
        original.load(upper, None);
        original.parts.get_mut(&upper).unwrap().update_connectivity = true;
        let saved = [
            original.saved(lower).unwrap(),
            original.saved(upper).unwrap(),
        ];
        let mut loaded = Tanks::default();
        loaded.restore(lower, saved[0]);
        loaded.restore(upper, saved[1]);
        loaded.tick(lower);
        loaded.tick(upper);
        let (controller, tank) = loaded.get(upper).unwrap();
        assert_eq!(controller, lower);
        assert_eq!(tank.height, 2);
        assert_eq!(tank.capacity(8000), 16000);
    }

    #[test]
    fn split_connectivity_waits_for_the_entity_tick() {
        let mut t = Tanks::default();
        for y in 4..7 {
            for x in 0..2 {
                for z in 0..2 {
                    t.place([x, y, z]);
                    tick_all(&mut t);
                }
            }
        }
        t.remove([0, 4, 0]);
        assert_eq!(size(&t, [0, 5, 0]), ([0, 5, 0], 1, 1));
        tick_all(&mut t);
        assert_eq!(size(&t, [0, 5, 0]), ([0, 5, 0], 2, 2));
        assert_eq!(t.get([0, 5, 0]).unwrap().1.capacity(8000), 64000);
    }

    #[test]
    fn removed_controller_restores_member_windows() {
        let mut t = placed(&[[0, 4, 0], [0, 4, 1], [1, 4, 0], [1, 4, 1]]);
        t.get_mut([0, 4, 0]).unwrap().1.window = false;
        t.remove([0, 4, 0]);
        tick_all(&mut t);
        for p in [[0, 4, 1], [1, 4, 0], [1, 4, 1]] {
            assert_eq!(t.block_shape(p).unwrap().shape, Shape::Window);
        }
    }

    #[test]
    fn removed_lower_corner_reforms_upper_square_before_columns() {
        let mut t = Tanks::default();
        for y in 4..7 {
            for x in 0..2 {
                for z in 0..2 {
                    t.place([x, y, z]);
                    tick_all(&mut t);
                }
            }
        }
        t.get_mut([0, 4, 0]).unwrap().1.window = false;
        t.remove([0, 4, 0]);
        tick_all(&mut t);
        assert_eq!(size(&t, [0, 5, 0]), ([0, 5, 0], 2, 2));
        assert_eq!(t.get([0, 5, 0]).unwrap().1.capacity(8000), 64000);
        for p in [[0, 4, 1], [1, 4, 0], [1, 4, 1]] {
            assert_eq!(size(&t, p), (p, 1, 1));
            assert_eq!(t.block_shape(p).unwrap().shape, Shape::Window);
        }
    }

    #[test]
    fn a_carried_tank_comes_back_whole_with_its_fluid() {
        let mut t = Tanks::default();
        t.place([0, 0, 0]);
        tick_all(&mut t);
        t.place([0, 1, 0]);
        tick_all(&mut t);
        let (c, m) = t.get([0, 1, 0]).map(|(c, m)| (c, *m)).unwrap();
        assert_eq!((c, m.height), ([0, 0, 0], 2));
        t.get_mut(c)
            .unwrap()
            .1
            .tank
            .fill_amount(Fluid::Water, 5000, 16000);
        // Taken by a contraption: no split, nothing shared out.
        let taken = t.take([0, 0, 0]).and_then(|(_, multi)| multi);
        assert!(taken.is_some());
        let (member, multi) = t.take([0, 1, 0]).unwrap();
        assert_eq!((member.controller, multi), ([0, 0, 0], None));
        assert!(t.restore_part([0, 1, 0], member));
        assert!(!t.restore_part([0, 1, 0], member));
        assert_eq!(t.parts[&[0, 1, 0]], member);
        assert!(t.get([0, 1, 0]).is_none());
        assert_eq!(t.take([0, 1, 0]).map(|(p, _)| p), Some(member));
        t.remove([0, 0, 0]);
        tick_all(&mut t);
        t.remove([0, 1, 0]);
        tick_all(&mut t);
        assert!(t.parts.is_empty() && t.multis.is_empty());
        // Put back two blocks east: placed, they take what they held.
        t.expect(vec![([2, 0, 0], taken), ([2, 1, 0], None)], 0);
        t.place([2, 1, 0]);
        tick_all(&mut t);
        t.place([2, 0, 0]);
        tick_all(&mut t);
        let (c, m) = t.get([2, 1, 0]).map(|(c, m)| (c, *m)).unwrap();
        assert_eq!(c, [2, 0, 0]);
        assert_eq!((m.height, m.tank.amount), (2, 5000));
    }

    /// `FluidTankBlockEntity.onPositionChanged`.
    #[test]
    fn a_landed_tank_of_one_block_joins_the_tanks_it_meets() {
        let held = |height: u8, fluid, amount| {
            let mut m = Multi {
                height,
                ..Multi::default()
            };
            m.tank.fill_amount(fluid, amount, m.capacity(8000));
            m
        };
        let standing = |fluid| {
            let mut t = placed(&[[0, 5, 0], [0, 6, 0]]);
            let (_, m) = t.get_mut([0, 5, 0]).unwrap();
            m.tank.fill_amount(fluid, 9000, 16000);
            t
        };
        for (at, corner) in [([0, 4, 0], [0, 4, 0]), ([0, 7, 0], [0, 5, 0])] {
            let mut t = standing(Fluid::Water);
            t.expect(vec![(at, Some(held(1, Fluid::Water, 3000)))], 0);
            t.place(at);
            assert_eq!(size(&t, at), (at, 1, 1));
            tick_all(&mut t);
            assert_eq!(size(&t, at), (corner, 1, 3));
            assert_eq!(t.get(at).unwrap().1.tank.amount, 12000);
        }
        let mut t = standing(Fluid::Lava);
        t.expect(vec![([0, 4, 0], Some(held(1, Fluid::Water, 3000)))], 0);
        t.place([0, 4, 0]);
        tick_all(&mut t);
        assert_eq!(size(&t, [0, 4, 0]), ([0, 4, 0], 1, 1));
        assert_eq!(t.get([0, 4, 0]).unwrap().1.tank.amount, 3000);
        let mut t = standing(Fluid::Water);
        t.expect(
            vec![
                ([0, 3, 0], Some(held(2, Fluid::Water, 3000))),
                ([0, 4, 0], None),
            ],
            0,
        );
        t.place([0, 3, 0]);
        t.place([0, 4, 0]);
        tick_all(&mut t);
        assert_eq!(size(&t, [0, 4, 0]), ([0, 3, 0], 1, 2));
    }

    #[test]
    fn a_put_back_tank_no_notice_took_settles_and_a_stale_cell_is_forgotten() {
        let mut held = Multi {
            height: 2,
            ..Default::default()
        };
        held.tank.fill_amount(Fluid::Water, 3000, 16000);
        let mut t = Tanks::default();
        // Staged in tick 5: a two-high tank, and a cell another block took instead.
        t.expect(
            vec![
                ([0, 0, 0], Some(held)),
                ([0, 1, 0], None),
                ([4, 0, 0], None),
            ],
            5,
        );
        // Still tick 5: nothing is old enough.
        t.settle_arriving(5, |_| true);
        assert_eq!(t.arriving.len(), 3);
        // Tick 6: the tank blocks stand with no tank and take it, member order aside.
        t.settle_arriving(6, |p| p != [4, 0, 0]);
        assert!(t.arriving.is_empty());
        let (c, m) = t.get([0, 1, 0]).map(|(c, m)| (c, *m)).unwrap();
        assert_eq!((c, m.height, m.tank.amount), ([0, 0, 0], 2, 3000));
        // A tank placed later where the stale cell was forms empty.
        t.place([4, 0, 0]);
        tick_all(&mut t);
        assert_eq!(t.get([4, 0, 0]).map(|(_, m)| m.tank.amount), Some(0));
    }

    #[test]
    fn builders_tea_and_potions_have_registry_ids() {
        assert_eq!(Fluid::Tea.id(), "create:tea");
        assert_eq!(Fluid::of_key("create:tea"), Some(Fluid::Tea));
        let swift = Fluid::Potion(Potion::of("minecraft:swiftness", Bottle::Splash).unwrap());
        assert_eq!(swift.id(), "create:potion");
    }

    /// `c:tea` names the virtual fluid's flowing form too, and the source stays what a tank
    /// holds (`create:tea`).
    #[test]
    fn the_tea_tag_binds_its_flowing_form_and_the_source_keys_the_tank() {
        let tag = learn_tag(
            "c:tea",
            vec!["create:flowing_tea".into(), "create:tea".into()],
        );
        assert_eq!(tag.fluids().first(), Some(&Fluid::Tea));
        assert!(Ingredient::Tag(tag).test(Fluid::Tea));
        assert_eq!(Fluid::Tea.key(), "create:tea");
    }

    #[test]
    fn every_fluid_keeps_its_code() {
        let mut codes = Codes::default();
        for f in Fluid::ALL {
            let c = codes.code(Some(f));
            assert_eq!(Codes::fluid(&codes.keys, c), Some(f));
        }
        assert_eq!(codes.code(None), 255);
        assert_eq!(Codes::fluid(&[], 255), None);
        // Old saves' potion numbers still read as their registered potion.
        let swift = Fluid::Potion(Potion::of("minecraft:swiftness", Bottle::Regular).unwrap());
        assert_eq!(Codes::fluid(&[], 6 + 13 * 3), Some(swift));
        // A potion with custom contents comes back whole through its key.
        let custom = Fluid::Potion(Potion::new(
            Contents {
                potion: Some("minecraft:awkward".into()),
                custom_color: Some(0x00FF_00FF),
                custom_effects: vec![10, 20],
                ..Contents::default()
            },
            Bottle::Splash,
        ));
        let c = codes.code(Some(custom));
        assert_eq!(codes.code(Some(swift)), c + 1);
        assert_eq!(codes.code(Some(custom)), c);
        assert_eq!(Codes::fluid(&codes.keys, c), Some(custom));
        assert_ne!(custom, swift);
        assert_eq!(Fluid::of_key(&custom.key()), Some(custom));
    }

    #[test]
    fn a_tank_holds_any_fluid_id_and_keeps_it_apart_from_others() {
        let oil = Fluid::of_key("lane_test:oil").unwrap();
        assert!(matches!(oil, Fluid::Other(_)));
        assert_eq!(
            (oil.id(), oil.key()),
            ("lane_test:oil", "lane_test:oil".to_owned())
        );
        assert_eq!(Fluid::of_key("lane_test:oil"), Some(oil));
        // A named fluid is never another fluid of the same id; with components it is.
        assert_eq!(Fluid::of_key("minecraft:water"), Some(Fluid::Water));
        let tagged_water = Fluid::of_key("minecraft:water#0a00").unwrap();
        assert_ne!(tagged_water, Fluid::Water);
        assert_eq!(tagged_water.without_components(), Fluid::Water);
        assert!(tagged_water.is_water() && tagged_water.placeable());
        assert_eq!(tagged_water.bucket(), None);
        for bad in [
            "",
            "oil",
            "minecraft:empty",
            "create:potion",
            "a:b#zz",
            "a:b#",
            "a:b#abc",
            "A:b",
        ] {
            assert_eq!(Fluid::of_key(bad), None, "{bad}");
        }
        let mut t = Tank::default();
        assert_eq!(t.fill_amount(oil, 500, 8000), 500);
        assert_eq!(t.fill_amount(Fluid::Water, 500, 8000), 0);
        assert_eq!(t.fill_amount(oil, 500, 8000), 500);
        assert_eq!(t.drain_amount(2000), Some((oil, 1000)));
        // Saved and sent by its key, beside the named fluids' old numbers.
        let mut codes = Codes::default();
        let c = codes.code(Some(oil));
        assert!(c >= FIRST_KEYED);
        assert_eq!(Codes::fluid(&codes.keys, c), Some(oil));
        assert_eq!(codes.code(Some(Fluid::Lava)), 1);
    }

    #[test]
    fn fluids_with_components_of_their_own_are_kept_apart_up_to_a_bound() {
        assert!(admits(MAX_PATCHED - 1, "0a00"));
        assert!(!admits(MAX_PATCHED, "0a00"));
        assert!(admits(MAX_PATCHED, ""));
        // What a save holds is kept beyond it, and from then on known.
        for i in 0..MAX_PATCHED {
            Fluid::of_key(&format!("lane_test:many#{i:08x}")).unwrap();
        }
        let more = "lane_test:many#ffff0000";
        assert_eq!(Fluid::offered(more), None);
        assert!(Fluid::offered("lane_test:plain_after_many").is_some());
        let saved = Fluid::of_key(more).unwrap();
        assert_eq!(saved.key(), more);
        assert_eq!(Fluid::offered(more), Some(saved));
    }

    #[test]
    fn two_fluids_with_one_bucket_answer_the_first_by_id() {
        let bucket = Some("lane_test:shared_bucket".to_owned());
        for id in [
            "lane_test:shared_b",
            "lane_test:shared_a",
            "lane_test:shared_c",
        ] {
            learn(
                id,
                Facts {
                    bucket: bucket.clone(),
                    ..Facts::default()
                },
            );
        }
        for _ in 0..8 {
            assert_eq!(
                Fluid::of_bucket("lane_test:shared_bucket"),
                Fluid::of_key("lane_test:shared_a")
            );
        }
    }

    #[test]
    fn another_fluid_s_bucket_block_and_tags_are_what_the_glue_learned() {
        let goo = Fluid::of_key("lane_test:goo").unwrap();
        assert!(!goo.placeable() && goo.bucket().is_none() && !goo.water_tagged());
        assert_eq!(goo.name(), "lane_test:goo");
        learn(
            "lane_test:goo",
            Facts {
                bucket: Some("lane_test:goo_bucket".into()),
                placeable: true,
                water: true,
                ..Facts::default()
            },
        );
        assert!(goo.placeable() && goo.water_tagged() && !goo.is_water());
        assert_eq!(goo.bucket(), Some("lane_test:goo_bucket"));
        assert_eq!(Fluid::of_bucket("lane_test:goo_bucket"), Some(goo));
        assert_eq!(
            crate::open_end::effect(goo),
            Some(crate::open_end::Effect::Extinguish)
        );
        learn_name("lane_test:goo", "Goo".into());
        assert_eq!(goo.name(), "Goo");
        assert!(goo.placeable());
    }

    #[test]
    fn the_boiler_takes_water_still_or_flowing_with_any_components() {
        use crate::fluid_handler::boiler_takes;
        assert!(boiler_takes(Fluid::Water));
        assert!(boiler_takes(
            Fluid::of_key("minecraft:flowing_water").unwrap()
        ));
        assert!(boiler_takes(Fluid::of_key("minecraft:water#0a00").unwrap()));
        assert!(!boiler_takes(Fluid::Lava));
        assert!(!boiler_takes(
            Fluid::of_key("lane_test:water_like").unwrap()
        ));
    }

    #[test]
    fn potions_of_other_contents_do_not_mix() {
        let plain = Fluid::Potion(Potion::of("minecraft:poison", Bottle::Regular).unwrap());
        let named = Fluid::Potion(Potion::new(
            Contents {
                custom_name: Some("poison".into()),
                ..Contents::of("minecraft:poison")
            },
            Bottle::Regular,
        ));
        let lingering = Fluid::Potion(Potion::of("minecraft:poison", Bottle::Lingering).unwrap());
        let mut t = Tank::default();
        assert_eq!(t.fill_amount(plain, 500, 1000), 500);
        assert_eq!(t.fill_amount(named, 250, 1000), 0);
        assert_eq!(t.fill_amount(lingering, 250, 1000), 0);
        assert_eq!(
            t.fill_amount(
                Fluid::Potion(Potion::of("minecraft:poison", Bottle::Regular).unwrap()),
                250,
                1000
            ),
            250
        );
    }

    #[test]
    fn a_shown_potion_is_short_and_keeps_its_colour() {
        let swift = Contents::of("minecraft:swiftness");
        let named = |n: usize| Contents {
            custom_name: Some("n".repeat(n)),
            ..swift.clone()
        };
        let short = Potion::new(named(8), Bottle::Splash);
        assert_eq!(short.shown_item(), short.item());
        let effects = Contents {
            custom_effects: vec![7; 40_000],
            ..swift.clone()
        };
        for contents in [named(40_000), effects] {
            let long = Potion::new(contents, Bottle::Splash);
            assert!(long.item().len() > 65_535);
            let shown = long.shown_item();
            assert!(shown.len() <= LONGEST_SHOWN);
            let read = Potion::of_item(&shown).unwrap();
            assert_eq!((read.bottle, read.color()), (Bottle::Splash, long.color()));
        }
    }

    #[test]
    fn potion_items_name_their_fluid() {
        // A regular water bottle is plain water; a splash one is a potion fluid.
        assert_eq!(
            potion_fluid("minecraft:potion|minecraft:water"),
            Some(Fluid::Water)
        );
        let splash = potion_fluid("minecraft:splash_potion|minecraft:water").unwrap();
        assert!(matches!(splash, Fluid::Potion(p) if p.bottle == Bottle::Splash));
        let Some(Fluid::Potion(p)) =
            potion_fluid("minecraft:lingering_potion|minecraft:long_swiftness")
        else {
            panic!("a lingering potion holds its potion");
        };
        assert_eq!(
            p.item(),
            "minecraft:lingering_potion|minecraft:long_swiftness"
        );
        assert_eq!(p.name(), "Lingering Potion of Swiftness");
        assert_eq!(potion_fluid("minecraft:glass_bottle"), None);
        assert_eq!(Fluid::Tea.bucket(), None);
        assert!(!Fluid::Potion(p).placeable());
        // A bare bottle holds an uncraftable potion; a stack's own data is set aside.
        let Some(Fluid::Potion(e)) = potion_fluid("minecraft:potion") else {
            panic!("a bare potion is a potion fluid");
        };
        assert!(e.contents.is_empty());
        assert_eq!(e.name(), "Uncraftable Potion");
        assert_eq!(
            potion_fluid("minecraft:potion|minecraft:healing#0a0b"),
            potion_fluid("minecraft:potion|minecraft:healing")
        );
        // Water with custom effects stays a potion fluid.
        let odd = Contents {
            custom_effects: vec![1],
            ..Contents::of("minecraft:water")
        };
        let item = potion_item("minecraft:potion", &odd.encode());
        assert!(matches!(potion_fluid(&item), Some(Fluid::Potion(p)) if *p.contents == odd));
    }

    fn water(amount: u32) -> Tank {
        Tank {
            fluid: Some(Fluid::Water),
            amount,
        }
    }

    #[test]
    fn tanks_form_only_with_the_same_block_entity_type() {
        let mut tanks = Tanks::default();
        let column = [0, 1, 2, 3].map(|height| [0, height, 0]);
        tanks
            .types
            .extend([(column[1], 0), (column[2], 0), (column[3], 1)]);
        for pos in column {
            tanks.place(pos);
        }
        assert_eq!(tanks.controller(column[2]), Some(column[1]));
        assert_eq!(tanks.controller(column[3]), Some(column[3]));
        tanks.remove(column[1]);
        tanks.place(column[1]);
        assert_eq!(tanks.controller(column[1]), Some(column[0]));
        tanks.unload_column(0, 0);
        assert!(tanks.types.is_empty());
    }

    fn placed(blocks: &[[i32; 3]]) -> Tanks {
        let mut t = Tanks::default();
        for &p in blocks {
            t.place(p);
            tick_all(&mut t);
        }
        t
    }

    /// The controller and size of the tank the block at `p` is in.
    fn size(t: &Tanks, p: [i32; 3]) -> ([i32; 3], u8, u8) {
        let (c, m) = t.get(p).unwrap();
        (c, m.width, m.height)
    }

    #[test]
    fn buckets_go_in_and_out_whole() {
        let mut t = Tank::default();
        for _ in 0..8 {
            assert!(t.fill(Fluid::Water, 8000));
        }
        assert!(!t.fill(Fluid::Water, 8000), "eight buckets fill it");
        assert!(t.fill(Fluid::Water, 2 * 8000), "a bigger tank takes more");
        assert!(!water(1000).fill(Fluid::Lava, 8000));
        assert_eq!(t.drain(), Some(Fluid::Water));
        assert_eq!(t.amount, 8000);
        let mut one = Tank {
            fluid: Some(Fluid::Lava),
            amount: BUCKET,
        };
        assert_eq!(one.drain(), Some(Fluid::Lava));
        assert_eq!(one, Tank::default());
        assert_eq!(one.drain(), None);
        let mut most = water(7000);
        assert_eq!(most.fill_amount(Fluid::Water, 5000, 8000), 1000);
        assert_eq!(most.fill_amount(Fluid::Water, 5000, 8000), 0);
    }

    #[test]
    fn the_fluid_rises_from_the_tank_floor() {
        let half = Multi {
            tank: water(8000 / 2),
            ..Multi::default()
        };
        let (min, max) = fluid_box(&half, fill_state(&half, 8000)).unwrap();
        assert_eq!(min[1], 0.3125);
        // Half of the 7/16 between the caps and the puddle.
        assert!((max[1] - (0.3125 + 0.4375 / 2.0)).abs() < 1e-6);
        assert!((min[0] - (1.0 / 16.0 + 1.0 / 128.0)).abs() < 1e-6);
        assert_eq!(fluid_box(&Multi::default(), 0.0), None);
        // A 2x2x3 tank half full: 2 wide, half of the 2.4375 between its caps.
        let big = Multi {
            width: 2,
            height: 3,
            window: true,
            tank: water(6 * 8000),
        };
        let (min, max) = fluid_box(&big, fill_state(&big, 8000)).unwrap();
        assert!((max[0] - (2.0 - 1.0 / 16.0 - 1.0 / 128.0)).abs() < 1e-6);
        assert!((max[1] - (0.3125 + 2.4375 / 2.0)).abs() < 1e-6);
        assert_eq!(min[1], 0.3125);
        let boiler = Multi {
            window: false,
            ..big
        };
        assert_eq!(
            fluid_box(&boiler, fill_state(&boiler, 8000)),
            None,
            "no windows, no fluid drawn"
        );
        // An eased level draws the box where the level is, not where the fluid is: a third of
        // the 2.4375 between the caps of a three-high tank holding a full one.
        let (_, max) = fluid_box(&big, 1.0 / 3.0).unwrap();
        assert!((max[1] - (0.3125 + 2.4375 / 3.0)).abs() < 1e-6);
    }

    #[test]
    fn four_tanks_form_a_two_by_two_tank_from_its_lowest_corner() {
        let t = placed(&[[0, 0, 0], [1, 0, 0], [0, 0, 1]]);
        assert_eq!(t.multis.len(), 3, "three are no square");
        let mut t = placed(&[[1, 0, 1], [0, 0, 1], [1, 0, 0], [0, 0, 0]]);
        assert_eq!(t.multis.len(), 1);
        assert_eq!(size(&t, [1, 0, 1]), ([0, 0, 0], 2, 1));
        assert_eq!(t.multis[&[0, 0, 0]].capacity(8000), 32_000);
        let shape = |t: &Tanks, p| t.block_shape(p).unwrap().shape;
        assert_eq!(shape(&t, [0, 0, 0]), Shape::WindowNw);
        assert_eq!(shape(&t, [0, 0, 1]), Shape::WindowSw);
        assert_eq!(shape(&t, [1, 0, 0]), Shape::WindowNe);
        assert_eq!(shape(&t, [1, 0, 1]), Shape::WindowSe);
        // A second layer: one 2x2x2 tank, the bottom layer bottom, the top top.
        for p in [[0, 1, 0], [1, 1, 0], [0, 1, 1], [1, 1, 1]] {
            t.place(p);
            tick_all(&mut t);
        }
        assert_eq!(t.multis.len(), 1);
        assert_eq!(size(&t, [1, 1, 1]), ([0, 0, 0], 2, 2));
        let low = t.block_shape([1, 0, 1]).unwrap();
        let high = t.block_shape([1, 1, 1]).unwrap();
        assert!(low.bottom && !low.top && !high.bottom && high.top);
        assert_eq!(high.shape, Shape::WindowSe);
    }

    #[test]
    fn columns_grow_up_to_the_highest_tank() {
        let t = placed(&[[0, 0, 0], [0, 1, 0], [0, 2, 0]]);
        assert_eq!(size(&t, [0, 2, 0]), ([0, 0, 0], 1, 3));
        let s = |p| t.block_shape(p).unwrap();
        assert!(s([0, 0, 0]).bottom && !s([0, 0, 0]).top);
        assert!(!s([0, 1, 0]).bottom && !s([0, 1, 0]).top);
        assert!(s([0, 2, 0]).top && s([0, 2, 0]).shape == Shape::Window);
        let column: Vec<[i32; 3]> = (0..=32).map(|y| [0, y, 0]).collect();
        let t = placed(&column);
        assert_eq!(size(&t, [0, 31, 0]), ([0, 0, 0], 1, 32));
        assert_eq!(size(&t, [0, 32, 0]), ([0, 32, 0], 1, 1), "33 high is two");
    }

    #[test]
    fn three_wide_tanks_window_the_middles_of_their_sides() {
        let mut layer = Vec::new();
        for x in 0..3 {
            for z in 0..3 {
                layer.push([x, 0, z]);
            }
        }
        let t = placed(&layer);
        assert_eq!(size(&t, [2, 0, 2]), ([0, 0, 0], 3, 1));
        let shape = |p| t.block_shape(p).unwrap().shape;
        for p in [[1, 0, 0], [0, 0, 1], [2, 0, 1], [1, 0, 2]] {
            assert_eq!(shape(p), Shape::Window);
        }
        for p in [[0, 0, 0], [1, 0, 1], [2, 0, 2]] {
            assert_eq!(shape(p), Shape::Plain);
        }
        // A fourth row makes no 4-wide tank.
        let mut t = placed(&layer);
        for z in 0..3 {
            t.place([3, 0, z]);
            tick_all(&mut t);
        }
        assert_eq!(size(&t, [2, 0, 2]), ([0, 0, 0], 3, 1));
        assert_eq!(size(&t, [3, 0, 2]), ([3, 0, 2], 1, 1));
    }

    #[test]
    fn tanks_pour_their_fluid_together_unless_it_differs() {
        let mut t = Tanks::default();
        t.place([0, 0, 0]);
        tick_all(&mut t);
        t.multis.get_mut(&[0, 0, 0]).unwrap().tank = water(3000);
        t.place([1, 0, 0]);
        tick_all(&mut t);
        t.multis.get_mut(&[1, 0, 0]).unwrap().tank = water(5000);
        t.place([0, 0, 1]);
        tick_all(&mut t);
        t.place([1, 0, 1]);
        tick_all(&mut t);
        assert_eq!(t.multis.len(), 1);
        assert_eq!(t.multis[&[0, 0, 0]].tank, water(8000));
        // Lava beside water forms nothing.
        let mut t = Tanks::default();
        t.place([0, 0, 0]);
        tick_all(&mut t);
        t.multis.get_mut(&[0, 0, 0]).unwrap().tank = water(3000);
        t.place([1, 0, 0]);
        tick_all(&mut t);
        t.multis.get_mut(&[1, 0, 0]).unwrap().tank = Tank {
            fluid: Some(Fluid::Lava),
            amount: 1000,
        };
        t.place([0, 0, 1]);
        tick_all(&mut t);
        t.place([1, 0, 1]);
        tick_all(&mut t);
        assert_eq!(t.multis.len(), 4);
    }

    #[test]
    fn a_broken_block_splits_its_tank_and_shares_the_fluid() {
        let square = [[0, 0, 0], [1, 0, 0], [0, 0, 1], [1, 0, 1]];
        // A side block broken: the controller keeps 8 buckets, the others get 8 each in order,
        // the broken block's share is lost.
        let mut t = placed(&square);
        t.multis.get_mut(&[0, 0, 0]).unwrap().tank = water(32_000);
        t.touched.clear();
        t.remove([1, 0, 1]);
        tick_all(&mut t);
        assert_eq!(t.multis.len(), 3);
        for p in [[0, 0, 0], [0, 0, 1], [1, 0, 0]] {
            assert_eq!(size(&t, p), (p, 1, 1));
            assert_eq!(t.multis[&p].tank, water(8000));
            assert_eq!(t.block_shape(p).unwrap().shape, Shape::Window);
        }
        assert!(t.touched.contains(&[1, 0, 1]) && t.touched.contains(&[0, 0, 1]));
        // The controller broken: what it held is shared among the rest, in order.
        let mut t = placed(&square);
        t.multis.get_mut(&[0, 0, 0]).unwrap().tank = water(20_000);
        t.remove([0, 0, 0]);
        tick_all(&mut t);
        assert_eq!(t.multis[&[0, 0, 1]].tank, water(8000));
        assert_eq!(t.multis[&[1, 0, 0]].tank, water(8000));
        assert_eq!(t.multis[&[1, 0, 1]].tank, water(4000));
        // A 2x2x2 tank losing a top block: the blocks left form again (a 2x2 layer below,
        // three tanks above), keeping their fluid but the broken block's share.
        let mut cube = square.to_vec();
        cube.extend(square.iter().map(|p| [p[0], 1, p[2]]));
        let mut t = placed(&cube);
        assert_eq!(size(&t, [1, 1, 1]), ([0, 0, 0], 2, 2));
        t.multis.get_mut(&[0, 0, 0]).unwrap().tank = water(60_000);
        t.remove([1, 1, 1]);
        tick_all(&mut t);
        assert_eq!(size(&t, [1, 0, 1]), ([0, 0, 0], 2, 1));
        assert_eq!(t.multis.len(), 4);
        let total: u32 = t.multis.values().map(|m| m.tank.amount).sum();
        assert_eq!(total, 56_000);
        assert_eq!(t.multis[&[0, 0, 0]].tank, water(32_000));
    }

    #[test]
    fn loaded_tanks_take_their_blocks_back() {
        let saved = Multi {
            width: 2,
            height: 1,
            window: false,
            tank: water(9000),
        };
        // A block of it found before its controller is a tank of its own until then.
        let mut t = Tanks::default();
        t.load([1, 0, 1], None);
        t.load([0, 0, 0], Some(saved));
        t.load([0, 0, 1], None);
        t.load([1, 0, 0], None);
        assert_eq!(t.multis.len(), 1);
        assert_eq!(size(&t, [1, 0, 1]), ([0, 0, 0], 2, 1));
        assert_eq!(size(&t, [1, 0, 0]), ([0, 0, 0], 2, 1));
        assert_eq!(t.block_shape([1, 0, 0]).unwrap().shape, Shape::Plain);
        t.unload_column(0, 0);
        assert!(t.multis.is_empty() && t.parts.is_empty());
        // Its controller's column unloads: the rest wait for it.
        let mut t = Tanks::default();
        t.load([15, 0, 0], Some(saved));
        t.load([16, 0, 0], None);
        t.load([14, 0, 0], None);
        t.unload_column(0, 0);
        assert_eq!(t.controller([16, 0, 0]), None);
        assert!(t.parts.contains_key(&[16, 0, 0]));
        t.load([15, 0, 0], Some(saved));
        assert_eq!(t.controller([16, 0, 0]), Some([15, 0, 0]));
        // A tall tank's upper blocks find their controller below them.
        let tall = Multi { height: 3, ..saved };
        let mut t = Tanks::default();
        t.load([0, 0, 0], Some(tall));
        for y in 0..4 {
            t.load([1, y, 1], None);
        }
        assert_eq!(size(&t, [1, 2, 1]), ([0, 0, 0], 2, 3));
        assert_eq!(size(&t, [1, 3, 1]), ([1, 3, 1], 1, 1), "above it");
        t.load([5, 1, 5], None);
        assert_eq!(size(&t, [5, 1, 5]), ([5, 1, 5], 1, 1));
        // A column's blocks come in any order: an upper block before the one under it.
        let mut t = Tanks::default();
        t.load([0, 0, 0], Some(Multi { height: 2, ..saved }));
        t.load([1, 1, 0], None);
        t.load([1, 0, 0], None);
        assert_eq!(t.multis.len(), 1);
        assert_eq!(size(&t, [1, 1, 0]), ([0, 0, 0], 2, 2));
    }
}
