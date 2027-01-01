//! The schematicannon (`SchematicannonBlockEntity`, `SchematicPrinter`, `LaunchedItem`): a
//! deployed schematic printed block by block, one shot per `schematicannonDelay`, a gunpowder
//! worth `schematicannonShotsPerGunpowder` shots, blocks taken from the inventories beside it.
//!
//! Create ticks every cannon every tick. Here a cannon is ticked only when something can happen:
//! the tick its cooldown ends, a launched block lands, it is woken (its slots changed, a command,
//! a neighbour), or it waits for items, fuel or a loaded target (then at its shot rate). The
//! ticks it sleeps through are the ones where Create only counts its cooldown down (`settle`).

use crate::bezier::Vec3;
use crate::config::Server;
use crate::glue::Glue;
use crate::pos::checked_add;
use crate::schematic::{
    Mirror, Nbt, Need, Packed, Rotation, SUPER_GLUE, SchematicData, Structure, transform,
};
use crate::schematic_copies::Refused;
use crate::track_curves::Saved;
use std::collections::{BTreeMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::ops::Bound::{Excluded, Unbounded};

/// `SchematicannonBlockEntity.MAX_ANCHOR_DISTANCE`.
pub const MAX_ANCHOR_DISTANCE: f64 = 256.0;
/// Skips a tick may go through (`skipsLeft`).
pub const SKIPS_PER_TICK: u32 = 1000;
/// Ticks the block a cannon waits to print must have stood there, set by hand, for it to go on.
pub const STOOD: u64 = 100;

/// `SchematicannonBlockEntity.State`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Stopped,
    Paused,
    Running,
}

impl State {
    pub const ALL: [State; 3] = [State::Stopped, State::Paused, State::Running];
    pub fn name(self) -> &'static str {
        ["STOPPED", "PAUSED", "RUNNING"][self as usize]
    }
}

/// `statusMsg`, typed: its names are Create's keys (`gui.schematicannon.status.*`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Idle,
    Ready,
    Running,
    Paused,
    Stopped,
    Finished,
    Searching,
    Skipping,
    Placing,
    Clearing,
    MissingBlock,
    NoGunpowder,
    TargetNotLoaded,
    TargetOutsideRange,
    SchematicInvalid,
    SchematicNotPlaced,
    SchematicErrored,
    SchematicExpired,
}

impl Status {
    pub const ALL: [Status; 18] = [
        Status::Idle,
        Status::Ready,
        Status::Running,
        Status::Paused,
        Status::Stopped,
        Status::Finished,
        Status::Searching,
        Status::Skipping,
        Status::Placing,
        Status::Clearing,
        Status::MissingBlock,
        Status::NoGunpowder,
        Status::TargetNotLoaded,
        Status::TargetOutsideRange,
        Status::SchematicInvalid,
        Status::SchematicNotPlaced,
        Status::SchematicErrored,
        Status::SchematicExpired,
    ];
    pub fn name(self) -> &'static str {
        [
            "idle",
            "ready",
            "running",
            "paused",
            "stopped",
            "finished",
            "searching",
            "skipping",
            "placing",
            "clearing",
            "missingBlock",
            "noGunpowder",
            "targetNotLoaded",
            "targetOutsideRange",
            "schematicInvalid",
            "schematicNotPlaced",
            "schematicErrored",
            "schematicExpired",
        ][self as usize]
    }
    pub fn parse(s: &str) -> Option<Status> {
        Status::ALL.into_iter().find(|v| v.name() == s)
    }
}

/// `ConfigureSchematicannonPacket.Option`'s replace modes, by ordinal.
pub const DONT_REPLACE: u8 = 0;
pub const REPLACE_SOLID: u8 = 1;
pub const REPLACE_ANY: u8 = 2;
pub const REPLACE_EMPTY: u8 = 3;

/// `SchematicannonOptions`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub replace_mode: u8,
    pub skip_missing: bool,
    pub replace_block_entities: bool,
}

impl Default for Options {
    /// The block entity's constructor (`replaceMode = 2`).
    fn default() -> Self {
        Self {
            replace_mode: REPLACE_ANY,
            skip_missing: false,
            replace_block_entities: false,
        }
    }
}

impl Options {
    /// The options from the numbers they are saved as.
    pub fn saved(replace_mode: i32, skip_missing: i32, replace_block_entities: i32) -> Self {
        Self {
            replace_mode: replace_mode.clamp(0, i32::from(REPLACE_EMPTY)) as u8,
            skip_missing: skip_missing != 0,
            replace_block_entities: replace_block_entities != 0,
        }
    }

    /// `applyImplicitComponents`' default for a cannon placed from an item without options.
    pub fn placed() -> Self {
        Self {
            replace_mode: REPLACE_ANY,
            skip_missing: true,
            replace_block_entities: false,
        }
    }
}

/// What a block of the schematic costs (`ItemRequirement`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Requirement {
    /// `ItemRequirement.NONE` (air).
    Empty,
    /// `ItemRequirement.INVALID`: no item places it.
    Invalid,
    /// Items consumed.
    Items(Vec<(String, u32)>),
    /// Stacks consumed, each [`Like`] it: an entity's, or a block's own item with its components.
    Stacks(Vec<Held>),
    /// One use of a damageable item (`ItemUseType.DAMAGE`): the item loses one point of durability.
    Damage(String),
}

impl Requirement {
    /// `launchBlockOrBelt` uses the first required stack, or an empty stack.
    pub fn first_stack(&self) -> Option<(&str, u32)> {
        match self {
            Self::Items(items) => items.first().map(|(item, count)| (item.as_str(), *count)),
            Self::Stacks(stacks) => stacks.first().map(|h| (h.item.as_str(), h.count)),
            Self::Empty | Self::Invalid | Self::Damage(_) => None,
        }
    }
}

/// One palette entry of a loaded schematic, resolved against the game once per load: the state
/// it prints (`setZeroAge`) and the one it places, and what the printer asks of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub state: u32,
    pub placed: u32,
    /// `state.isAir()`.
    pub air: bool,
    /// The block is `minecraft:air` (a clearing shot rather than a placing one).
    pub plain_air: bool,
    /// `isRedstoneConductor` (Create's `isNormalCube`).
    pub conductor: bool,
    pub requirement: Requirement,
    /// `shouldIgnoreBlockState` at `requirement`; a block priced on its own may decide otherwise
    /// ([`Printer::ignores`]).
    pub ignore: bool,
    /// `shouldDeferBlock`.
    pub defer: bool,
    /// The other block a two-block state replaces, from it.
    pub other: Option<[i32; 3]>,
    /// A belt segment's shape, printed with its connector (`launchBlockOrBelt`).
    pub belt: Option<BeltPiece>,
    /// `BlockHelper.prepareBlockEntityData` keeps the schematic's block entity data for the
    /// state: a block tagged `create:safe_nbt` (all of it) or a copycat (`writeSafe`).
    pub safe_nbt: bool,
    /// The block costs `requirement`'s item with its own components ([`CannonWorld::price`]).
    pub own_stack: bool,
}

/// A belt segment as the printer reads it: its facing (a horizontal offset), slope and part,
/// and the shaft printed in its place when another end of the belt lays it
/// (`stripBeltIfNotLast`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BeltPiece {
    pub facing: [i32; 3],
    pub slope: BeltSlope,
    pub part: BeltPart,
    pub shaft: u32,
}

/// `BeltSlope`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BeltSlope {
    Horizontal,
    Upward,
    Downward,
    Vertical,
    Sideways,
}

/// `BeltPart` (the pulley is the belt's middle with a shaft through it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BeltPart {
    Start,
    Middle,
    End,
    Pulley,
}

impl BeltPiece {
    /// `BeltBlock.nextSegmentPosition`: the next segment from `pos`, forward or back; none past
    /// the belt's end that way.
    pub fn next(&self, pos: [i32; 3], forward: bool) -> Option<[i32; 3]> {
        let offset = if forward { 1 } else { -1 };
        if (self.part == BeltPart::End && forward) || (self.part == BeltPart::Start && !forward) {
            return None;
        }
        let positive = self.facing.iter().sum::<i32>() > 0;
        if self.slope == BeltSlope::Vertical {
            let up = if positive { offset } else { -offset };
            return Some([pos[0], pos[1] + up, pos[2]]);
        }
        let mut p = [0, 1, 2].map(|i| pos[i] + self.facing[i] * offset);
        match self.slope {
            BeltSlope::Upward => p[1] += offset,
            BeltSlope::Downward => p[1] -= offset,
            _ => {}
        }
        Some(p)
    }

    /// `stripBeltIfNotLast`: whether this end lays the belt (the highest end of a slope, else
    /// the end further along a positive facing).
    pub fn is_last(&self) -> bool {
        let start = self.part == BeltPart::Start;
        let end = self.part == BeltPart::End;
        let positive = self.facing.iter().sum::<i32>() > 0;
        match self.slope {
            BeltSlope::Downward => start,
            BeltSlope::Upward => end,
            _ => (positive && end) || (!positive && start),
        }
    }
}

/// Create's blank schematic, left in slot 1.
pub const EMPTY_SCHEMATIC: &str = "create:empty_schematic";

/// How many of `blank` slot 1 holds once the schematic in slot 0 is done, `there` being in it: one
/// more when it is `finished`, and one when it has expired, as Create does, whose blanks are all
/// one kind. Another mod's blanks are all kept, up to the `most` that stack, and beside another
/// item none goes in: it drops.
pub fn blanks(there: Option<(&str, u32)>, blank: &str, finished: bool, most: u32) -> Option<u32> {
    match there {
        Some((item, _)) if item != blank => None,
        Some((_, n)) if blank != EMPTY_SCHEMATIC && n >= most => None,
        Some((_, n)) if finished || blank != EMPTY_SCHEMATIC => Some(n.saturating_add(1)),
        _ => Some(1),
    }
}

/// `SchematicPrinter.PrintStage`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Blocks,
    DeferredBlocks,
    Entities,
}

impl Stage {
    pub const ALL: [Stage; 3] = [Stage::Blocks, Stage::DeferredBlocks, Stage::Entities];
    pub fn name(self) -> &'static str {
        ["BLOCKS", "DEFERRED_BLOCKS", "ENTITIES"][self as usize]
    }
}

/// Where a print stands, as `SchematicPrinter.write` saves it. The deferred blocks follow from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub anchor: [i32; 3],
    /// `currentPos`.
    pub current: [i32; 3],
    pub stage: Stage,
    /// `printingEntityIndex`.
    pub entity_index: i32,
    /// [`Printer::print`]: a file changed since has no such place.
    pub print: u64,
    /// `positionNotLoaded`: `current` is still to be printed.
    pub not_loaded: bool,
}

/// `SchematicPrinter` over a schematic placed in its `SchematicLevel`: the recorded blocks by
/// position relative to the anchor, the level's bounds and where printing stands.
#[derive(Clone, Debug, PartialEq)]
pub struct Printer {
    pub anchor: [i32; 3],
    pub min: [i32; 3],
    pub max: [i32; 3],
    /// Keys are [y, z, x] so recorded cells iterate in the same order as the print cursor.
    cells: BTreeMap<[i32; 3], u32>,
    /// `currentPos`, relative to the anchor.
    pub current: [i32; 3],
    pub stage: Stage,
    pub deferred: VecDeque<[i32; 3]>,
    /// The template's entities where they are placed, relative to the anchor
    /// (`getEntityList().get(i).blockPosition()`), and the one printing (`printingEntityIndex`).
    pub entities: Vec<[i32; 3]>,
    pub entity_index: i32,
    /// The casing of each cased belt segment in the template (its block entity's `Casing`), by
    /// where it is placed: `CasingType.ANDESITE` 1, `BRASS` 2.
    pub casings: std::collections::HashMap<[i32; 3], u8>,
    /// The template's block entity data (`StructureBlockInfo.nbt`), by where it is placed.
    pub data: std::collections::HashMap<[i32; 3], Packed>,
    /// What the printed blocks hold, by where they are placed.
    pub held: std::collections::HashMap<[i32; 3], Vec<Held>>,
    /// The curves of the printed tracks, by where the track that holds each is placed: at both its
    /// ends where both are printed.
    pub curves: std::collections::HashMap<[i32; 3], Vec<PrintedCurve>>,
    /// What a printed block costs where its data changes that (`ItemRequirement.of(state, be)`),
    /// by where it is placed: of a track, without its curves.
    pub required: std::collections::HashMap<[i32; 3], Requirement>,
    /// `shouldIgnoreBlockState` of a block priced on its own whose price decides it (an addon's,
    /// [`ignored`]), by where it is placed.
    pub ignored: std::collections::HashMap<[i32; 3], bool>,
    /// The game's version that wrote the template's data.
    pub data_version: Option<i32>,
    /// A hash of which blocks and entities the template places where.
    pub print: u64,
}

/// A curve one printed track holds. Create charges it with the track that draws it, whether or not
/// it is laid; here it is charged, and laid, with whichever of its tracks is shot last.
#[derive(Clone, Debug, PartialEq)]
pub struct PrintedCurve {
    /// The curve from this track.
    pub curve: Saved,
    /// What it costs besides its tracks.
    pub cost: Vec<(String, u32)>,
    /// Its entry in this track's data, and in its other end's.
    pub entry: Packed,
    pub other: Packed,
}

/// The key of a track's curves in its data.
const CONNECTIONS: &str = "Connections";

/// A track's `data` with `curves` in it.
fn with_curves<'a>(
    data: Option<Packed>,
    curves: impl IntoIterator<Item = &'a Packed>,
) -> Option<Packed> {
    let mut curves = curves.into_iter().peekable();
    if curves.peek().is_none() {
        return data;
    }
    let mut all = match data.map(|d| d.unpack()) {
        Some(Nbt::Compound(c)) => c,
        _ => BTreeMap::new(),
    };
    let mut list = match all.remove(CONNECTIONS) {
        Some(Nbt::List(l)) => l,
        _ => Vec::new(),
    };
    list.extend(curves.map(Packed::unpack));
    all.insert(CONNECTIONS.to_owned(), Nbt::List(list));
    Some(Packed::new(&Nbt::Compound(all)))
}

/// Whether a track's `data` has the curve `entry`.
fn lists(data: Option<&Packed>, entry: &Packed) -> bool {
    let Some(data) = data.map(Packed::unpack) else {
        return false;
    };
    matches!(data.get(CONNECTIONS), Some(Nbt::List(l)) if l.contains(&entry.unpack()))
}

/// A track's `data` without the curve `entry`.
fn without_curve(data: Option<Packed>, entry: &Packed) -> Option<Packed> {
    let mut data = data?.unpack();
    if let Nbt::Compound(c) = &mut data
        && let Some(Nbt::List(list)) = c.get_mut(CONNECTIONS)
    {
        let entry = entry.unpack();
        list.retain(|e| *e != entry);
    }
    Some(Packed::new(&data))
}

/// `items` and then `more`, each item once.
fn together(items: &[(String, u32)], more: &[(String, u32)]) -> Vec<(String, u32)> {
    let mut out: Vec<(String, u32)> = Vec::new();
    for (item, n) in items.iter().chain(more) {
        match out.iter_mut().find(|(i, _)| i == item) {
            Some((_, have)) => *have = have.saturating_add(*n),
            None => out.push((item.clone(), *n)),
        }
    }
    out
}

/// An item the data of a printed block or entity puts in it, which the print takes besides its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub item: String,
    pub count: u32,
    pub like: Like,
}

impl Held {
    /// `count` of `item`, whatever its components.
    pub fn any(item: &str, count: u32) -> Self {
        Self {
            item: item.to_owned(),
            count,
            like: Like::Item,
        }
    }

    /// The stack wanted, where more than its item matters.
    pub fn stack(&self) -> Option<&Packed> {
        match &self.like {
            Like::Item => None,
            Like::Exact(stack) | Like::Partial(stack) | Like::Ominous(stack) => Some(stack),
        }
    }
}

/// The stacks that pay for a [`Held`] item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Like {
    /// `StackRequirement`: any of the item.
    Item,
    /// `StrictNbtStackRequirement`: the same components as this stack.
    Exact(Packed),
    /// `PartialStrictNbtStackRequirement`: as `Exact`, however a filter is set or whatever a
    /// clipboard says.
    Partial(Packed),
    /// An older file's ominous banner: this one, a raid captain's, or as an outpost's is now, the
    /// same without its hidden tooltip.
    Ominous(Packed),
}

/// A stack as the game reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadStack {
    pub item: String,
    pub count: u32,
    pub nbt: Nbt,
}

/// `ItemRequirement.of(Entity)`: an item frame and the item in it, an armor stand and what it
/// wears and holds; no other entity can be printed. `nbt` keeps only the stacks charged, as
/// `SchematicLevel.addFreshEntity` leaves them. `read` gives a saved stack as the game has it,
/// none for an unknown item.
pub fn entity_requirement(nbt: &mut Nbt, read: impl Fn(&Nbt) -> Option<ReadStack>) -> Requirement {
    let Nbt::Compound(c) = nbt else {
        return Requirement::Invalid;
    };
    let kind = c.get("id").and_then(Nbt::text).unwrap_or_default();
    let mut stacks = vec![Held::any(kind, 1)];
    let mut charge = |saved: Nbt, most: u32| {
        let stack = read_safe(saved, most, &read)?;
        // Create's own lookup would let one pay for two; only plain stacks follow it there.
        let plain = stack.nbt.get("components").is_none();
        let like = Like::Exact(Packed::new(&match &stack.nbt {
            Nbt::Compound(c) => {
                let mut c = c.clone();
                c.remove("count");
                Nbt::Compound(c)
            }
            other => other.clone(),
        }));
        match stacks.iter_mut().find(|h| !plain && h.like == like) {
            Some(same) => same.count += stack.count,
            None => stacks.push(Held {
                item: stack.item,
                count: stack.count,
                like,
            }),
        }
        Some(stack.nbt)
    };
    match kind {
        "minecraft:item_frame" | "minecraft:glow_item_frame" => {
            // `ItemFrame.setItem` keeps one.
            if let Some(item) = c.remove("Item").and_then(|item| charge(item, 1)) {
                c.insert("Item".to_owned(), item);
            }
        }
        "minecraft:armor_stand" => {
            let mut saved = match c.remove("equipment") {
                Some(Nbt::Compound(saved)) => saved,
                _ => BTreeMap::new(),
            };
            // As Java Create's game saves them.
            for (key, slots) in [("HandItems", &SLOTS[..2]), ("ArmorItems", &SLOTS[2..])] {
                if let Some(Nbt::List(items)) = c.remove(key) {
                    for (slot, item) in slots.iter().zip(items) {
                        saved.entry((*slot).to_owned()).or_insert(item);
                    }
                }
            }
            let equipment: BTreeMap<String, Nbt> = SLOTS
                .iter()
                .filter_map(|slot| Some(((*slot).to_owned(), charge(saved.remove(*slot)?, 99)?)))
                .collect();
            if !equipment.is_empty() {
                c.insert("equipment".to_owned(), Nbt::Compound(equipment));
            }
        }
        // `BlueprintEntity.getRequiredItems`.
        crate::blueprint::ENTITY => {}
        _ => return Requirement::Invalid,
    }
    Requirement::Stacks(stacks)
}

/// `BannerBlockEntity.getItem`: `item` with the components a printed banner of `data` has.
pub fn banner_stack(item: &str, data: Option<&Nbt>) -> Nbt {
    let key = |k: &str| match k.contains(':') {
        true => k.to_owned(),
        false => format!("minecraft:{k}"),
    };
    let mut components: BTreeMap<String, Nbt> = match data.and_then(|d| d.get("components")) {
        Some(Nbt::Compound(c)) => (c.iter())
            .filter(|(k, _)| !k.starts_with('!'))
            .map(|(k, v)| (key(k), v.clone()))
            .collect(),
        _ => BTreeMap::new(),
    };
    // `collectImplicitComponents`: these two are the block entity's own, or none.
    for (own, component) in [
        ("patterns", "minecraft:banner_patterns"),
        ("CustomName", "minecraft:custom_name"),
    ] {
        components.remove(component);
        match data.and_then(|d| d.get(own)) {
            Some(Nbt::List(none)) if none.is_empty() => {}
            Some(value) => {
                components.insert(component.to_owned(), value.clone());
            }
            None => {}
        }
    }
    let mut stack = vec![("id", Nbt::String(item.to_owned())), ("count", Nbt::Int(1))];
    if !components.is_empty() {
        stack.push(("components", Nbt::Compound(components)));
    }
    Nbt::compound(stack)
}

/// `ArmorStand.getAllSlots`.
const SLOTS: [&str; 6] = ["mainhand", "offhand", "feet", "legs", "chest", "head"];

/// `ComponentProcessors.withUnsafeComponentsDiscarded` of a saved stack, at most `most` of it. Only
/// saved components are dropped; Create's loop also visits the item's default ones.
fn read_safe(
    mut saved: Nbt,
    most: u32,
    read: impl Fn(&Nbt) -> Option<ReadStack>,
) -> Option<ReadStack> {
    const SAFE: [&str; 4] = ["enchantments", "potion_contents", "damage", "custom_name"];
    if let Nbt::Compound(c) = &mut saved
        && let Some(Nbt::Compound(all)) = c.get_mut("components")
    {
        all.retain(|key, _| SAFE.contains(&key.strip_prefix("minecraft:").unwrap_or(key)));
        if all.is_empty() {
            c.remove("components");
        }
    }
    // `ItemStack.CODEC` reads no other count.
    let mut stack =
        read(&saved).filter(|s| s.item != "minecraft:air" && (1..=99).contains(&s.count))?;
    stack.count = stack.count.min(most);
    if let Nbt::Compound(c) = &mut stack.nbt {
        c.insert("count".to_owned(), Nbt::Int(stack.count as i32));
    }
    Some(stack)
}

/// A belt block entity's `Casing` (`CasingType`'s name; the port's own block entity keeps it in
/// lower case): `NONE` 0, `ANDESITE` 1, `BRASS` 2.
pub fn casing_of(nbt: Option<&crate::schematic::Nbt>) -> u8 {
    match nbt
        .and_then(|n| n.get("Casing"))
        .and_then(crate::schematic::Nbt::text)
        .map(str::to_ascii_uppercase)
        .as_deref()
    {
        Some("ANDESITE") => 1,
        Some("BRASS") => 2,
        _ => 0,
    }
}

/// FNV-1a: the same in every build, as a save keeps it.
struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for Fnv {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

impl Printer {
    /// Every position of the one block thick shell round the print's bounds, in the world.
    fn around(&self, mut each: impl FnMut([i32; 3])) {
        let (lo, hi) = (self.min.map(|v| v - 1), self.max.map(|v| v + 1));
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                let side = [(y, 1), (z, 2)]
                    .iter()
                    .any(|(v, i)| [lo[*i], hi[*i]].contains(v));
                let step = if side { 1 } else { (hi[0] - lo[0]) as usize };
                for x in (lo[0]..=hi[0]).step_by(step) {
                    if let Some(pos) = checked_add(self.anchor, [x, y, z]) {
                        each(pos);
                    }
                }
            }
        }
    }

    /// What the block at `rel` costs (`getCurrentRequirement`).
    pub fn requirement<'a>(&'a self, rel: [i32; 3], entry: &'a Entry) -> &'a Requirement {
        self.required.get(&rel).unwrap_or(&entry.requirement)
    }

    /// `shouldIgnoreBlockState` for the block at `rel`: what its own price decided, else its
    /// palette entry's.
    pub fn ignores(&self, rel: [i32; 3], entry: &Entry) -> bool {
        self.ignored.get(&rel).copied().unwrap_or(entry.ignore)
    }

    /// `prepareBlockEntityData` for the block at `rel`: the template's data when its state
    /// keeps it (`Entry::safe_nbt`), with all its curves.
    pub fn block_data(&self, rel: [i32; 3], entry: &Entry) -> Option<Packed> {
        let curves = self.curves.get(&rel).into_iter().flatten();
        with_curves(self.own_data(rel, entry), curves.map(|c| &c.entry))
    }

    /// [`Printer::block_data`] without its curves.
    fn own_data(&self, rel: [i32; 3], entry: &Entry) -> Option<Packed> {
        entry
            .safe_nbt
            .then(|| self.data.get(&rel).cloned())
            .flatten()
    }

    /// The template's block entity data at `rel`, whether or not its state keeps it for printing,
    /// for requirement callbacks that read the schematic's data. A track's curves, charged on
    /// their own, aren't in it.
    pub fn schematic_data(&self, rel: [i32; 3]) -> Option<Packed> {
        self.data.get(&rel).cloned()
    }

    /// `SchematicPrinter.loadSchematic`: the recorded blocks placed relative to the anchor,
    /// with bounds from the origin to the transformed far corner. In-bounds block positions
    /// stay in that box under rotation and mirroring.
    pub fn load(s: &Structure, anchor: [i32; 3], rotation: Rotation, mirror: Mirror) -> Printer {
        let far = transform(s.size.map(|n| n.max(1) - 1), mirror, rotation, [0; 3]);
        let min = far.map(|v| v.min(0));
        let max = far.map(|v| v.max(0));
        let mut p = Printer {
            anchor,
            min,
            max,
            cells: BTreeMap::new(),
            current: [min[0] - 1, min[1], min[2]],
            stage: Stage::Blocks,
            deferred: VecDeque::new(),
            entities: Vec::new(),
            entity_index: -1,
            casings: Default::default(),
            data: Default::default(),
            held: Default::default(),
            curves: Default::default(),
            required: Default::default(),
            ignored: Default::default(),
            data_version: s.data_version,
            print: 0,
        };
        // The anchor is supplied separately from the parsed template. A box that overflows
        // world coordinates cannot be placed; use the same empty path as a refused file.
        if s.size == [0; 3]
            || checked_add(anchor, min).is_none()
            || checked_add(anchor, max).is_none()
        {
            p.stage = Stage::Entities;
            return p;
        }
        let mut print = Fnv::default();
        s.palette.hash(&mut print);
        for b in &s.blocks {
            let rel @ [x, y, z] = transform(b.pos, mirror, rotation, [0; 3]);
            p.cells.insert([y, z, x], b.state as u32);
            (rel, b.state as u32).hash(&mut print);
            let casing = casing_of(b.nbt.as_ref());
            if casing != 0 {
                p.casings.insert(rel, casing);
            }
            if let Some(nbt) = &b.nbt {
                p.data.insert(rel, Packed::new(nbt));
            }
        }
        p.entities = s
            .entities
            .iter()
            .map(|e| {
                crate::schematic::transform_vec(e.pos, mirror, rotation, [0; 3])
                    .map(|v| v.floor() as i32)
            })
            .collect();
        p.entities.hash(&mut print);
        p.print = print.finish();
        p
    }

    /// Goes to a saved place, if this print has it and it lies in the print: `advance` then goes on
    /// from there.
    pub fn go_to(&mut self, place: &Place, defer: impl Fn(u32) -> bool) -> bool {
        let at = place.current;
        if place.print != self.print || place.anchor != self.anchor || !self.inside(at) {
            return false;
        }
        let deferred = self.at(at).is_some_and(&defer);
        let key = [at[1], at[2], at[0]];
        let range = match place.stage {
            Stage::Blocks if !deferred => Some((Unbounded, Excluded(key))),
            Stage::DeferredBlocks if deferred => Some((Excluded(key), Unbounded)),
            Stage::Entities => {
                let entity = usize::try_from(place.entity_index).ok();
                if entity.and_then(|i| self.entities.get(i)) != Some(&at) {
                    return false;
                }
                self.entity_index = place.entity_index;
                None
            }
            _ => return false,
        };
        self.deferred = (range.into_iter())
            .flat_map(|range| self.cells.range(range))
            .filter(|(_, state)| defer(**state))
            .map(|(&[y, z, x], _)| [x, y, z])
            .collect();
        self.current = at;
        self.stage = place.stage;
        true
    }

    fn inside(&self, p: [i32; 3]) -> bool {
        (0..3).all(|i| p[i] >= self.min[i] && p[i] <= self.max[i])
    }

    /// The palette index at a position relative to the anchor (`SchematicLevel.getBlockState`:
    /// none outside the bounds or where nothing was placed, which reads as air).
    pub fn at(&self, [x, y, z]: [i32; 3]) -> Option<u32> {
        self.cells.get(&[y, z, x]).copied()
    }

    /// `isWorldEmpty`.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Every placed position and its palette index (`getAllPositions`).
    pub fn positions(&self) -> impl Iterator<Item = ([i32; 3], u32)> + '_ {
        self.cells
            .iter()
            .map(|(&[y, z, x], &state)| ([x, y, z], state))
    }

    /// `getCurrentTarget`. A position yielded by `advance` or `advance_placed` is in the
    /// representable box. The initial cursor is one cell outside it, as in Create.
    pub fn target(&self) -> [i32; 3] {
        [0, 1, 2].map(|i| self.anchor[i].wrapping_add(self.current[i]))
    }

    /// `advanceCurrentPos`: x fastest, then z and y. Walk even the unrecorded cells so the
    /// cannon's clearing mode can print their implicit air.
    pub fn advance(&mut self, defer: impl Fn(u32) -> bool) -> bool {
        self.advance_with(defer, |printer| {
            let [x, y, z] = printer.current;
            let [min_x, _, min_z] = printer.min;
            let [max_x, max_y, max_z] = printer.max;
            if x < max_x {
                Some([x + 1, y, z])
            } else if z < max_z {
                Some([min_x, y, z + 1])
            } else if y < max_y {
                Some([min_x, y + 1, min_z])
            } else {
                None
            }
        })
    }

    /// As `advance`, but skips unrecorded (implicit air) cells. Explicit states, including
    /// explicit air, still go through the same deferred-block and entity stages.
    pub fn advance_placed(&mut self, defer: impl Fn(u32) -> bool) -> bool {
        self.advance_with(defer, |printer| {
            let [x, y, z] = printer.current;
            printer
                .cells
                .range((Excluded([y, z, x]), Unbounded))
                .next()
                .map(|(&[y, z, x], _)| [x, y, z])
        })
    }

    fn advance_with(
        &mut self,
        defer: impl Fn(u32) -> bool,
        next_block: impl Fn(&Self) -> Option<[i32; 3]>,
    ) -> bool {
        if self.stage == Stage::Blocks {
            while let Some(p) = next_block(self) {
                self.current = p;
                if !self.at(p).is_some_and(&defer) {
                    return true;
                }
                self.deferred.push_back(p);
            }
            self.stage = Stage::DeferredBlocks;
        }
        if self.stage == Stage::DeferredBlocks {
            if let Some(p) = self.deferred.pop_front() {
                self.current = p;
                return true;
            }
            self.stage = Stage::Entities;
        }
        while let Some(&p) = self.entities.get((self.entity_index + 1) as usize) {
            self.entity_index += 1;
            if self.inside(p) {
                self.current = p;
                return true;
            }
        }
        false
    }
}

/// A block in the world as the printer reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spot {
    pub state: u32,
    /// `getDestroySpeed == -1`.
    pub unbreakable: bool,
    pub conductor: bool,
    pub has_block_entity: bool,
}

/// `SchematicannonBlockEntity.shouldPlace` with `SchematicPrinter.shouldPlaceBlock`'s checks
/// before it (the world's state there, the other half's, both breakable): whether the printer
/// shoots `entry` at `pos`, where `ignore` is the block's `shouldIgnoreBlockState`
/// ([`Printer::ignores`]).
pub fn should_place(
    cannon: [i32; 3],
    options: &Options,
    pos: [i32; 3],
    entry: &Entry,
    ignore: bool,
    here: Spot,
    other: Option<Spot>,
) -> bool {
    if here.state == entry.state {
        return false;
    }
    if here.unbreakable || other.is_some_and(|o| o.unbreakable) {
        return false;
    }
    let d = [0, 1, 2].map(|i| f64::from(pos[i]) - f64::from(cannon[i]));
    if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < 4.0 {
        return false;
    }
    if !options.replace_block_entities
        && (here.has_block_entity || other.is_some_and(|o| o.has_block_entity))
    {
        return false;
    }
    if ignore {
        return false;
    }
    let open = !here.conductor && other.is_none_or(|o| !o.conductor);
    match options.replace_mode {
        REPLACE_EMPTY => true,
        REPLACE_ANY => !entry.air,
        REPLACE_SOLID => (entry.conductor || open) && !entry.air,
        DONT_REPLACE => open && !entry.air,
        _ => false,
    }
}

/// `shouldIgnoreBlockState` of the state `name` with `props` at the price `requirement`: a
/// structure void always; a block that costs nothing or can't be printed never; else the halves
/// another block places ([`crate::schematic::ignored`]).
pub fn ignored(name: &str, props: &BTreeMap<String, String>, requirement: &Requirement) -> bool {
    let costs = !matches!(requirement, Requirement::Empty | Requirement::Invalid);
    let need = Need::Item {
        count: 1,
        item: None,
    };
    crate::schematic::ignored(name, props, costs.then_some(&need))
}

/// `LaunchedItem.ticksForDistance`.
pub fn flight_ticks(from: [i32; 3], to: [i32; 3]) -> u32 {
    let d = [0, 1, 2].map(|i| f64::from(to[i]) - f64::from(from[i]));
    let dist2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    (dist2.sqrt().sqrt() * 4.0).max(10.0) as u32
}

/// A block on its way (`LaunchedItem.ForBlockState`): it lands at `land_at`, after
/// `ticksRemaining` counts down from `total`.
#[derive(Clone, Debug, PartialEq)]
pub struct Flying {
    pub target: [i32; 3],
    pub state: u32,
    /// A belt (`LaunchedItem.ForBelt`): the other end of the belt it lays from `target`.
    pub belt_to: Option<[i32; 3]>,
    /// The belt's segments' casings from `target` (`ForBelt.casings`, `casing_of`'s numbers).
    pub casings: Vec<u8>,
    /// The first required stack on a `ForBlockState` shot, by item id and count.
    pub stack: Option<(String, u32)>,
    /// A block's block entity data (`ForBlockState.data`: `prepareBlockEntityData`'s).
    pub data: Option<Packed>,
    /// An entity (`LaunchedItem.ForEntity`).
    pub entity: Option<Box<PlacedEntity>>,
    pub total: u32,
    pub land_at: u64,
}

impl Flying {
    /// Whether this is a belt with a segment at `pos`.
    fn lays(&self, pos: [i32; 3]) -> bool {
        let Some(to) = self.belt_to else { return false };
        let from = |p: [i32; 3]| [0, 1, 2].map(|i| i64::from(p[i]) - i64::from(self.target[i]));
        let length = |d: [i64; 3]| d.into_iter().map(i64::abs).max().unwrap_or(0);
        let (belt, at) = (from(to), from(pos));
        let (n, i) = (length(belt), length(at));
        i <= n && (0..3).all(|k| at[k] * n == belt[k] * i)
    }
}

/// A curve that a track lays as it is shot ([`Cannon::lays`]).
struct Lays {
    index: usize,
    charged: bool,
    flying: Option<usize>,
}

/// The order cells are printed in.
fn key([x, y, z]: [i32; 3]) -> [i32; 3] {
    [y, z, x]
}

/// What the cannon's slot 0 holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Blueprint {
    Empty,
    /// A stack: a schematic's data, or none for anything else.
    Item(Option<SchematicData>),
}

/// A loaded schematic: where it prints and what each of its palette entries is.
#[derive(Clone, Debug)]
pub struct Loaded {
    pub printer: Printer,
    pub entries: Vec<Entry>,
    /// Each of the template's entities: what it costs, and what is spawned.
    pub entities: Vec<(Requirement, PlacedEntity)>,
    /// `SchematicPrinter.isErrored`: why it doesn't print. Only the copies of another mod's
    /// schematic item are refused here; Create's is an exception as the template is placed.
    pub errored: Option<Refused>,
    /// What the level reads where nothing was placed (`Blocks.AIR`).
    pub air: Entry,
}

impl Loaded {
    /// [`launch`] for this schematic.
    pub fn launch(
        &self,
        rel: [i32; 3],
        target: [i32; 3],
        entry: &Entry,
        longest: i32,
    ) -> (u32, Option<[i32; 3]>, Vec<u8>) {
        launch(&self.printer, &self.entries, rel, target, entry, longest)
    }
}

/// What a deployer riding a structure prints in a cell of a schematic.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub state: u32,
    /// What it costs, each to be taken whole.
    pub takes: Vec<Held>,
    /// The stack it is placed with (`contextStack`).
    pub stack: Option<(String, u32)>,
    pub data: Option<Packed>,
    /// The other cell a two-block state fills.
    pub other: Option<[i32; 3]>,
}

impl Loaded {
    /// The entry of this schematic in the cell `pos`, and where that is from its anchor; None
    /// outside its bounds and where it has nothing.
    pub fn entry_at(&self, pos: [i32; 3]) -> Option<([i32; 3], &Entry)> {
        let rel = [0, 1, 2].map(|i| pos[i].wrapping_sub(self.printer.anchor[i]));
        let entry = self.printer.at(rel)?;
        Some((rel, self.entries.get(entry as usize)?))
    }

    /// `DeployerMovementBehaviour.activateAsSchematicPrinter`: what goes in the cell `pos` that can
    /// be replaced. Nothing that is free, that no item places, no belt and no half another block
    /// places. `joins` says whether a track laid there meets the other end of a curve, which is
    /// then charged and laid with it; Create charges for each curve and drops those with one end.
    /// What the block's data holds is charged too, as the cannon does.
    pub fn piece(&self, pos: [i32; 3], joins: impl Fn(&Entry, &Saved) -> bool) -> Option<Piece> {
        let (rel, entry) = self.entry_at(pos)?;
        if entry.belt.is_some() || self.printer.ignores(rel, entry) {
            return None;
        }
        let requirement = self.printer.requirement(rel, entry);
        let curves = self.printer.curves.get(&rel).into_iter().flatten();
        let curves: Vec<_> = curves.filter(|c| joins(entry, &c.curve)).collect();
        let more = curves
            .iter()
            .fold(Vec::new(), |all, c| together(&all, &c.cost));
        let (mut takes, items) = match requirement {
            Requirement::Items(items) => (Vec::new(), together(items, &more)),
            Requirement::Stacks(stacks) => (stacks.clone(), more),
            Requirement::Empty | Requirement::Invalid | Requirement::Damage(_) => return None,
        };
        for (item, mut count) in items {
            while count > 0 {
                let n = count.min(64);
                takes.push(Held::any(&item, n));
                count -= n;
            }
        }
        takes.extend(self.printer.held.get(&rel).into_iter().flatten().cloned());
        let stack = requirement.first_stack();
        Some(Piece {
            state: entry.placed,
            takes,
            stack: stack.map(|(item, count)| (item.to_owned(), count)),
            data: with_curves(
                self.printer.own_data(rel, entry),
                curves.iter().map(|c| &c.entry),
            ),
            other: entry.other.and_then(|o| checked_add(pos, o)),
        })
    }
}

/// `launchBlockOrBelt`: what is shot at `target` (`rel` from the anchor) for `entry`: a belt's
/// end that doesn't lay the belt goes as a shaft; the one that does lays the whole belt
/// (`beltLength` segments, found along the schematic's belt, at most a belt's
/// `kinetics.maxBeltLength`), to the other end, each segment's casing as the walk meets it.
/// The schematic keeps no `beltLength`, so records that never reach an end stop there.
pub fn launch(
    printer: &Printer,
    entries: &[Entry],
    rel: [i32; 3],
    target: [i32; 3],
    entry: &Entry,
    longest: i32,
) -> (u32, Option<[i32; 3]>, Vec<u8>) {
    match entry.belt {
        Some(b) if !b.is_last() => (b.shaft, None, Vec::new()),
        Some(b) => {
            let forward = b.part != BeltPart::End;
            let mut at = rel;
            let mut piece = b;
            let mut length = 1;
            let mut casings = vec![printer.casings.get(&at).copied().unwrap_or(0)];
            while length < longest
                && let Some(next) = piece.next(at, forward)
            {
                let Some(e) = printer.at(next).and_then(|i| entries[i as usize].belt) else {
                    break;
                };
                at = next;
                piece = e;
                length += 1;
                casings.push(printer.casings.get(&at).copied().unwrap_or(0));
            }
            let step = b.next([0; 3], b.part == BeltPart::Start).unwrap_or([0; 3]);
            let n = length - 1;
            (
                entry.placed,
                Some([0, 1, 2].map(|i| target[i] + step[i] * n)),
                casings,
            )
        }
        None => (entry.placed, None, Vec::new()),
    }
}

/// Items and how many of each.
pub type Counts = Vec<(String, u32)>;

/// A template's entity as the printer launches it (`LaunchedItem.ForEntity`): its saved data,
/// where it lands (the anchor added) and the template's turn and mirror.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedEntity {
    pub nbt: Packed,
    pub pos: [f64; 3],
    pub block_pos: [i32; 3],
    pub rotation: Rotation,
    pub mirror: Mirror,
}

impl PlacedEntity {
    /// The glue area a `create:super_glue` entity of the template holds once placed, none for any
    /// other entity. `StructureTemplate.placeEntities` loads it at its place (`From` and `To` are
    /// read relative to it), `SuperGlueEntity.rotate` swaps its x and z extents for a quarter turn
    /// and `moveTo` (`setPos`) centres the box on the entity in x and z with its floor at the
    /// entity's y; the blocks whose centres `SuperGlueEntity.contains` finds in it.
    pub fn glue(&self) -> Option<Glue> {
        self.glue_within([i32::MIN; 3], [i32::MAX; 3])
    }

    /// `glue`, cropped to the blocks `min..=max` (the print's) before any of it is a block
    /// number: a file's box may be as large and as far off as an `f64` allows. None when nothing
    /// of it, or only one block, is left (`SuperGlueEntity.collectCropped`).
    pub fn glue_within(&self, min: [i32; 3], max: [i32; 3]) -> Option<Glue> {
        let nbt = self.nbt.unpack();
        if nbt.get("id").and_then(Nbt::text) != Some(SUPER_GLUE) {
            return None;
        }
        let corner = |key| nbt.get(key).map_or([0.0; 3], Nbt::doubles3);
        let (from, to) = (corner("From"), corner("To"));
        let mut size = [0, 1, 2].map(|i| (to[i] - from[i]).abs());
        if matches!(
            self.rotation,
            Rotation::Clockwise90 | Rotation::Counterclockwise90
        ) {
            size.swap(0, 2);
        }
        let half = |i: usize| if i == 1 { 0.0 } else { size[i] / 2.0 };
        let low = [0, 1, 2].map(|i| self.pos[i] - half(i));
        let high = [0, 1, 2].map(|i| self.pos[i] - half(i) + size[i]);
        if !low.iter().chain(&high).all(|v| v.is_finite()) {
            return None;
        }
        // A block is in the box when its centre is: `low <= p + 0.5 < high`. The box is cropped
        // to the blocks in `f64`, so the casts below stay inside an `i32`.
        let low = [0, 1, 2].map(|i| low[i].max(f64::from(min[i])));
        let high = [0, 1, 2].map(|i| high[i].min(f64::from(max[i]) + 1.0));
        if !(0..3).all(|i| low[i] < high[i]) {
            return None;
        }
        let first = low.map(|v| (v - 0.5).ceil() as i64);
        let last = high.map(|v| (v - 0.5).ceil() as i64 - 1);
        if !(0..3).all(|i| first[i] <= last[i]) {
            return None;
        }
        // Both are inside the print's blocks, so inside an `i32`.
        let glue = Glue {
            min: first.map(|v| v as i32),
            max: last.map(|v| v as i32),
        };
        glue.more_than_one().then_some(glue)
    }

    /// This glue entity cropped to the blocks `min..=max`, saved as only its box: `id`, `From`
    /// and `To` (the box turned back as the file holds it) at the box's own place. None when it
    /// is no glue, or nothing of it is left.
    pub fn glue_cropped(&self, min: [i32; 3], max: [i32; 3]) -> Option<PlacedEntity> {
        let glue = self.glue_within(min, max)?;
        let mut size = [0, 1, 2].map(|i| f64::from(glue.max[i] - glue.min[i] + 1));
        if matches!(
            self.rotation,
            Rotation::Clockwise90 | Rotation::Counterclockwise90
        ) {
            size.swap(0, 2);
        }
        let doubles = |v: [f64; 3]| Nbt::List(v.iter().map(|d| Nbt::Double(d.to_bits())).collect());
        Some(PlacedEntity {
            nbt: Packed::new(&Nbt::compound([
                ("id", Nbt::String(SUPER_GLUE.into())),
                ("From", doubles([0.0; 3])),
                ("To", doubles(size)),
            ])),
            pos: [
                (f64::from(glue.min[0]) + f64::from(glue.max[0]) + 1.0) / 2.0,
                f64::from(glue.min[1]),
                (f64::from(glue.min[2]) + f64::from(glue.max[2]) + 1.0) / 2.0,
            ],
            block_pos: self.block_pos,
            rotation: self.rotation,
            mirror: self.mirror,
        })
    }
}

/// What a cannon reaches of the game.
pub trait CannonWorld {
    fn blueprint(&mut self) -> Blueprint;
    /// Slot 1 holds nothing.
    fn output_empty(&mut self) -> bool;
    /// `finishedPrinting`: the schematic out of slot 0, one more empty schematic in slot 1.
    fn finish_blueprint(&mut self);
    /// Water standing at `pos` flows again (`SchematicPrinter.sendBlockUpdates`).
    fn wake_water(&mut self, pos: [i32; 3]) {
        let _ = pos;
    }
    /// An expired or broken schematic: slot 0 emptied, slot 1 a single empty schematic.
    fn expire_blueprint(&mut self);
    /// One gunpowder from slot 4.
    fn own_gunpowder(&mut self) -> bool;
    /// One gunpowder from an inventory beside the cannon.
    fn external_gunpowder(&mut self) -> bool;
    /// A creative crate beside the cannon.
    fn creative_crate(&mut self) -> bool;
    /// Whether `owner`'s schematic may be loaded or checked in this tick
    /// ([`Turns`](crate::schematic::Turns)); if not, the cannon asks again at its next.
    fn turn(&mut self, owner: &str) -> bool {
        let _ = owner;
        true
    }
    /// `SchematicItem.loadSchematic` and the template placed (an unreadable file is an empty
    /// schematic).
    fn load(&mut self, data: &SchematicData) -> Loaded;
    /// Puts what the block at `rel` costs with its own components into `printer.required`, and the
    /// data it is printed with into `printer.data`: once, for an [`Entry::own_stack`] about to be
    /// printed, as a file may hold thousands.
    fn price(&mut self, printer: &mut Printer, rel: [i32; 3], entry: &Entry);
    fn loaded(&mut self, pos: [i32; 3]) -> bool;
    fn spot(&mut self, pos: [i32; 3]) -> Spot;
    /// Whether two states are of one block.
    fn same_block(&mut self, a: u32, b: u32) -> bool;
    /// Whether `state` is a track that a printed curve can end at along `axis`.
    fn takes_curve(&mut self, state: u32, axis: Vec3) -> bool {
        let _ = (state, axis);
        false
    }
    /// Whether the tracks at the ends of `curve` hold it already.
    fn has_curve(&mut self, curve: &Saved) -> bool {
        let _ = curve;
        false
    }
    /// `grabItemsFromAttachedInventories` of a consumed item.
    fn grab(&mut self, item: &str, count: u32, simulate: bool) -> bool;
    /// `grabItemsFromAttachedInventories` of what a block holds: whether all of it was there (or
    /// taken).
    fn grab_held(&mut self, held: &Held, simulate: bool) -> bool {
        self.grab(&held.item, held.count, simulate)
    }
    /// `grabItemsFromAttachedInventories` of a `DAMAGE` use: a damageable stack of `item` in an
    /// inventory beside the cannon takes one point of damage.
    fn grab_damage(&mut self, item: &str, simulate: bool) -> bool;
    /// `LaunchedItem.place`.
    fn place(&mut self, pos: [i32; 3], state: u32);
    /// `LaunchedItem.ForBlockState.place`: `placeSchematicBlock` with the launched stack and
    /// block entity data (`prepareBlockEntityData`), loaded into the placed block entity.
    fn place_data(
        &mut self,
        pos: [i32; 3],
        state: u32,
        stack: Option<(&str, u32)>,
        data: Option<&Packed>,
    ) {
        let _ = (stack, data);
        self.place(pos, state);
    }
    /// `LaunchedItem.ForBelt.place`: a shaft at `pos`, then the belt from it to `to`, each
    /// segment from `pos` then cased as `casings` says (`setCasingType`).
    fn place_belt(&mut self, pos: [i32; 3], state: u32, to: [i32; 3], casings: &[u8]) {
        let _ = (to, casings);
        self.place(pos, state);
    }
    /// Slot 2 (book input) holds something.
    fn book_input(&mut self) -> bool {
        false
    }
    /// Slot 3 (book output) is at its limit.
    fn book_output_full(&mut self) -> bool {
        false
    }
    /// One from slot 2 written as `checklist` into slot 3 (a book, or a clipboard from one).
    fn write_checklist(&mut self, checklist: &Checklist) {
        let _ = checklist;
    }
    /// What the inventories beside the cannon could give, item by item (`updateChecklist`).
    fn inventory_items(&mut self) -> Vec<(String, u32)> {
        Vec::new()
    }
    /// `LaunchedItem.ForEntity.place`: the entity spawned.
    fn place_entity(&mut self, entity: &PlacedEntity) {
        let _ = entity;
    }
    /// A block launched (`playFiringSound`).
    fn fired(&mut self, now: u64) {
        let _ = now;
    }
    /// Printing finished (`SCHEMATICANNON_FINISH`).
    fn dinged(&mut self) {}
}

/// A schematicannon's block entity, typed.
#[derive(Clone, Debug, Default)]
pub struct Cannon {
    pub pos: [i32; 3],
    pub state: State,
    pub status: Status,
    pub fuel: i32,
    pub options: Options,
    pub blocks_placed: i32,
    pub blocks_to_place: i32,
    /// `missingItem`.
    pub missing: Option<Held>,
    pub position_not_loaded: bool,
    /// While it waits for an item: since when the block it waits to print has stood there.
    stood: Option<u64>,
    pub creative: bool,
    /// `printerCooldown`.
    pub cooldown: u32,
    pub loaded: Option<Loaded>,
    /// Whose schematic is loaded, whatever slot 0 holds since.
    owner: String,
    /// From a save, until the schematic is loaded: where the print stood.
    pub place: Option<Place>,
    /// Loaded from a save and not back at its place: only Play starts the print over.
    pub only_play: bool,
    /// Play was pressed while the schematic waited to be read.
    play: bool,
    pub flying: Vec<Flying>,
    /// `defaultYaw`: where the barrel rests.
    pub default_yaw: f32,
    /// The game time of the last tick this cannon was ticked to.
    pub last: u64,
    /// At the last tick: whether every tick it sleeps through counts its cooldown down.
    counting: bool,
    /// The last attempt to load what slot 0 holds failed (retried when its slots change).
    pub init_failed: bool,
    has_blueprint: bool,
    /// `bookPrintingProgress`, `dontUpdateChecklist` and the `checklist` it writes.
    pub paper: f32,
    dont_update_checklist: bool,
    pub checklist: Checklist,
    /// A checklist is being written (the cannon ticks every tick for it).
    printing_paper: bool,
    /// The fewest of each item not found since this tick began: nothing is put in meanwhile.
    refused: BTreeMap<String, u32>,
    pub rules: Rules,
}

/// What a cannon takes from the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rules {
    /// `schematicannonDelay`: the ticks between two shots.
    pub delay: u32,
    /// `schematicannonShotsPerGunpowder`.
    pub shots: i32,
    /// `maxBeltLength`.
    pub longest_belt: i32,
}

impl From<&Server> for Rules {
    fn from(s: &Server) -> Self {
        Self {
            delay: s.schematicannon_delay as u32,
            shots: s.schematicannon_shots_per_gunpowder,
            longest_belt: s.max_belt_length,
        }
    }
}

impl Default for Rules {
    fn default() -> Self {
        Self::from(&Server::default())
    }
}

/// `MaterialChecklist`: the items the print still needs, and what the inventories beside the
/// cannon hold of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checklist {
    pub required: BTreeMap<String, u32>,
    /// `damageRequired`: the uses of damageable items.
    pub damage_required: BTreeMap<String, u32>,
    pub gathered: BTreeMap<String, u32>,
    pub not_loaded: bool,
}

fn count(list: &mut BTreeMap<String, u32>, item: &str, n: u32) {
    match list.get_mut(item) {
        Some(sum) => *sum = sum.saturating_add(n),
        None => {
            list.insert(item.to_owned(), n);
        }
    }
}

impl Checklist {
    /// `require`: each consumed item counted.
    pub fn require(&mut self, r: &Requirement) {
        match r {
            Requirement::Items(items) => {
                for (item, n) in items.iter().filter(|(i, _)| i != "minecraft:air") {
                    count(&mut self.required, item, *n);
                }
            }
            Requirement::Stacks(stacks) => {
                for h in stacks {
                    count(&mut self.required, &h.item, h.count);
                }
            }
            Requirement::Damage(item) if item != "minecraft:air" => {
                count(&mut self.damage_required, item, 1);
            }
            _ => {}
        }
    }

    /// `collect`: a stack of a required item is counted as gathered.
    pub fn collect(&mut self, item: &str, n: u32) {
        if self.required.contains_key(item) || self.damage_required.contains_key(item) {
            count(&mut self.gathered, item, n);
        }
    }

    /// `getRequiredAmount`: what was required of `item`, and for its damage uses as many items as
    /// `max_damage` points of durability fit them in.
    fn required_amount(&self, item: &str, max_damage: u32) -> u32 {
        let uses = self.damage_required.get(item).copied().unwrap_or(0);
        let consumed = self.required.get(item).copied().unwrap_or(0);
        consumed.saturating_add(uses.div_ceil(max_damage.max(1)))
    }

    /// `createWrittenBook`'s order: the items still missing (with what is missing), then the
    /// completed ones (with what was required), each sorted by `name` lowercased. `max_damage` is
    /// an item's durability.
    pub fn entries(
        &self,
        name: impl Fn(&str) -> String,
        max_damage: impl Fn(&str) -> u32,
    ) -> (Counts, Counts) {
        let damaged = self.damage_required.keys();
        let mut keys: Vec<&str> = (self.required.keys())
            .chain(damaged.filter(|i| !self.required.contains_key(*i)))
            .map(String::as_str)
            .collect();
        keys.sort_by_cached_key(|i| name(i).to_lowercase());
        let mut missing = Vec::new();
        let mut done = Vec::new();
        for item in keys {
            let n = self.required_amount(item, max_damage(item));
            let have = self.gathered.get(item).copied().unwrap_or(0);
            if n > have {
                missing.push((item.to_owned(), n - have));
            } else {
                done.push((item.to_owned(), n));
            }
        }
        (missing, done)
    }
}

impl Cannon {
    pub fn new(pos: [i32; 3], options: Options) -> Cannon {
        Cannon {
            pos,
            options,
            ..Default::default()
        }
    }

    /// `printer.getCurrentTarget()`: where the barrel points, while printing.
    pub fn target(&self) -> Option<[i32; 3]> {
        self.loaded
            .as_ref()
            .and_then(|l| checked_add(l.printer.anchor, l.printer.current))
    }

    /// Where the print stands, for a save.
    pub fn place(&self) -> Option<Place> {
        let Some(l) = &self.loaded else {
            return self.place;
        };
        Some(Place {
            anchor: l.printer.anchor,
            current: l.printer.current,
            stage: l.printer.stage,
            entity_index: l.printer.entity_index,
            print: l.printer.print,
            not_loaded: self.position_not_loaded,
        })
    }

    /// The ticks from the last one ticked up to `now` (not included) are counted: what Create
    /// did in them, the cooldown counting down, is done. Before anything changes the cannon from
    /// outside (its slots, a command).
    pub fn settle(&mut self, now: u64) {
        if now > self.last + 1 {
            if self.counting {
                let slept = now - self.last - 1;
                self.cooldown = self
                    .cooldown
                    .saturating_sub(slept.min(u64::from(u32::MAX)) as u32);
            }
            self.last = now - 1;
        }
    }

    /// `SchematicannonBlockEntity.tick` at game time `now`, after the ticks slept through.
    pub fn tick(&mut self, now: u64, w: &mut impl CannonWorld) {
        self.settle(now);
        self.last = now;
        self.creative = w.creative_crate();
        // tickFlyingBlocks.
        let mut i = 0;
        while i < self.flying.len() {
            if self.flying[i].land_at <= now {
                let f = self.flying.remove(i);
                match (&f.entity, f.belt_to) {
                    (Some(e), _) => w.place_entity(e),
                    (None, Some(to)) => w.place_belt(f.target, f.state, to, &f.casings),
                    (None, None) => w.place_data(
                        f.target,
                        f.state,
                        f.stack
                            .as_ref()
                            .map(|(item, count)| (item.as_str(), *count)),
                        f.data.as_ref(),
                    ),
                }
                self.laid_by(&f, w);
            } else {
                i += 1;
            }
        }
        // tickPaperPrinter: a schematic in slot 0 is loaded; a book in slot 2 becomes its
        // checklist in 20 ticks.
        let blueprint = w.blueprint();
        self.has_blueprint = blueprint != Blueprint::Empty;
        self.printing_paper = false;
        if self.loaded.is_none() {
            if self.has_blueprint {
                self.initialize(&blueprint, w);
            } else {
                self.play = false;
            }
        } else if !w.book_input() || w.book_output_full() {
            self.paper = 0.0;
            self.dont_update_checklist = false;
        } else if self.paper >= 1.0 {
            self.printing_paper = true;
            if self.dont_update_checklist || w.turn(&self.owner) {
                self.paper = 0.0;
                if !self.dont_update_checklist {
                    self.update_checklist(w);
                }
                self.dont_update_checklist = true;
                w.write_checklist(&self.checklist);
            }
        } else {
            self.paper += 0.05;
            self.printing_paper = true;
        }
        self.refill(w);
        self.refused.clear();
        let mut skips = SKIPS_PER_TICK;
        let mut skipped = true;
        while skipped && skips > 0 {
            skips -= 1;
            skipped = self.tick_printer(now, w);
        }
        self.counting = self.counts();
    }

    /// Whether `tickPrinter` gets as far as its cooldown each tick.
    fn counts(&self) -> bool {
        self.loaded.is_some() && self.state != State::Stopped && !self.rests()
    }

    /// Paused with nothing it waits for. As in Create, a cannon without fuel isn't held by a pause:
    /// it looks for gunpowder, and one at a creative crate prints.
    fn rests(&self) -> bool {
        self.state == State::Paused
            && !self.position_not_loaded
            && self.missing.is_none()
            && (self.fuel > 0 || (self.creative && self.only_play))
    }

    /// The next game time this cannon needs a tick, if any: a landing; while it prints, the tick
    /// its cooldown ends, the next one to refill an empty barrel, the next one after 1000 skips;
    /// while it waits for items, fuel or a loaded target, its next shot's tick; and the tick
    /// after a stop, when Create loads its schematic again.
    pub fn next_wake(&self, now: u64) -> Option<u64> {
        let mut wake = self.flying.iter().map(|f| f.land_at).min();
        let mut at = |t: u64| wake = Some(wake.map_or(t, |w| w.min(t)));
        if self.counting {
            if self.cooldown > 0 {
                at(now + u64::from(self.cooldown) + 1);
                if self.fuel <= 0 && !self.creative {
                    at(now + 1);
                }
            } else if matches!(self.status, Status::Searching | Status::Skipping)
                && self.missing.is_none()
            {
                at(now + 1);
            } else {
                at(now + u64::from(self.rules.delay) + 1);
            }
        }
        if self.loaded.is_none() && self.has_blueprint && !self.init_failed {
            at(now + 1);
        }
        if self.printing_paper {
            at(now + 1);
        }
        wake
    }

    /// `refillFuelIfPossible`. A cannon back from a save burns none before its schematic is read:
    /// that it has no fuel tells `initialize` that it waited.
    fn refill(&mut self, w: &mut impl CannonWorld) {
        let unread = self.loaded.is_none() && self.place.is_some();
        if self.creative || (unread && self.has_blueprint && self.state != State::Stopped) {
            return;
        }
        if self.fuel > self.rules.shots {
            self.fuel = self.rules.shots;
            return;
        }
        if self.fuel > 0 {
            return;
        }
        if !w.own_gunpowder() && !w.external_gunpowder() {
            return;
        }
        self.fuel += self.rules.shots;
        if self.status == Status::NoGunpowder {
            if self.blocks_placed > 0 && !self.only_play {
                self.state = State::Running;
            }
            self.status = Status::Ready;
        }
    }

    /// `resetPrinter`.
    fn reset(&mut self) {
        self.loaded = None;
        self.missing = None;
        self.position_not_loaded = false;
        self.place = None;
        self.only_play = false;
        self.play = false;
        self.blocks_placed = 0;
        self.blocks_to_place = 0;
    }

    /// `initializePrinter`. Create starts every print over, also one loaded from a save. Here a
    /// cannon that waited, or that no pause holds, goes back to where it stood.
    fn initialize(&mut self, blueprint: &Blueprint, w: &mut impl CannonWorld) {
        let play = std::mem::take(&mut self.play);
        if self.state == State::Stopped {
            self.reset();
        }
        let data = match blueprint {
            Blueprint::Item(Some(d)) if d.anchor.is_some() => d,
            _ => {
                self.state = State::Stopped;
                self.status = Status::SchematicInvalid;
                self.init_failed = true;
                return;
            }
        };
        if data.deployed != Some(true) {
            self.state = State::Stopped;
            self.status = Status::SchematicNotPlaced;
            self.init_failed = true;
            return;
        }
        let owner = data.owner.clone().unwrap_or_default();
        if !w.turn(&owner) {
            // Asked again at the next tick, also after a failed load.
            self.init_failed = false;
            self.play = play;
            return;
        }
        let mut loaded = w.load(data);
        // Create empties the blueprint here. Its copies refused, the schematic itself is whole: it
        // stays, to be taken out and set to fewer.
        if loaded.errored.is_some() {
            self.state = State::Stopped;
            self.status = Status::SchematicErrored;
            self.loaded = None;
            self.init_failed = true;
            return;
        }
        if loaded.printer.is_empty() {
            self.state = State::Stopped;
            self.status = Status::SchematicExpired;
            w.expire_blueprint();
            self.loaded = None;
            self.init_failed = true;
            return;
        }
        // The schematic's own anchor: copies may lie before it.
        let a = data.anchor.unwrap_or(loaded.printer.anchor);
        let d = [0, 1, 2].map(|i| f64::from(a[i]) - f64::from(self.pos[i]));
        if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] >= MAX_ANCHOR_DISTANCE * MAX_ANCHOR_DISTANCE {
            self.state = State::Stopped;
            self.status = Status::TargetOutsideRange;
            self.loaded = None;
            self.init_failed = true;
            return;
        }
        self.init_failed = false;
        let entries = &loaded.entries;
        let back = (self.place.take())
            .filter(|p| self.missing.is_some() || p.not_loaded || self.fuel <= 0)
            .filter(|p| loaded.printer.go_to(p, |i| entries[i as usize].defer));
        self.loaded = Some(loaded);
        self.owner = owner;
        self.state = State::Paused;
        if let Some(place) = back {
            self.only_play = false;
            self.position_not_loaded = place.not_loaded;
            self.status = match self.status {
                Status::NoGunpowder => Status::NoGunpowder,
                _ if place.not_loaded => Status::TargetNotLoaded,
                _ if self.missing.is_some() => Status::MissingBlock,
                _ => Status::Ready,
            };
            let blocks = self.blocks_to_place;
            self.update_checklist(w);
            self.blocks_to_place = blocks;
        } else {
            self.missing = None;
            self.status = Status::Ready;
            // updateChecklist, then `blocksToPlace += blocksPlaced`.
            self.update_checklist(w);
            self.blocks_to_place += self.blocks_placed;
        }
        if play {
            self.state = State::Running;
            self.status = Status::Running;
        }
    }

    /// `updateChecklist`: what the print still needs (`markAllBlockRequirements`, which also
    /// counts `blocksToPlace`, and `markAllEntityRequirements`, which stops at the first entity
    /// that can't be printed, as Create's does), and what the inventories beside it hold of that.
    pub fn update_checklist(&mut self, w: &mut impl CannonWorld) {
        let mut c = Checklist::default();
        if let Some(l) = &self.loaded {
            let mut n = self.blocks_placed;
            for (rel, i) in l.printer.positions() {
                let pos = [0, 1, 2].map(|k| l.printer.anchor[k] + rel[k]);
                if !w.loaded(pos) {
                    c.not_loaded = true;
                    continue;
                }
                let e = &l.entries[i as usize];
                if !self.should_place_at(w, pos, e, l.printer.ignores(rel, e)) {
                    continue;
                }
                let requirement = l.printer.requirement(rel, e);
                for curve in l.printer.curves.get(&rel).into_iter().flatten() {
                    if self.will_lay(w, l, rel, e, curve) {
                        c.require(&Requirement::Items(curve.cost.clone()));
                    }
                }
                if !matches!(requirement, Requirement::Empty | Requirement::Invalid) {
                    c.require(requirement);
                    for h in l.printer.held.get(&rel).into_iter().flatten() {
                        c.require(&Requirement::Items(vec![(h.item.clone(), h.count)]));
                    }
                    n += 1;
                }
            }
            for (r, _) in &l.entities {
                if matches!(r, Requirement::Empty | Requirement::Invalid) {
                    break;
                }
                c.require(r);
            }
            self.blocks_to_place = n;
        }
        for (item, n) in w.inventory_items() {
            c.collect(&item, n);
        }
        self.checklist = c;
    }

    /// Whether the print still places the block at `rel`.
    fn will_place(&self, w: &mut impl CannonWorld, l: &Loaded, rel: [i32; 3]) -> bool {
        let Some(entry) = l.printer.at(rel).map(|i| &l.entries[i as usize]) else {
            return false;
        };
        checked_add(l.printer.anchor, rel)
            .is_some_and(|pos| self.should_place_at(w, pos, entry, l.printer.ignores(rel, entry)))
    }

    /// Whether the track `entry`, once shot, joins the track at the other end of `curve` by it. Not
    /// where the world holds it already: a shot that brought it would lay it again for nothing if
    /// it is broken meanwhile.
    fn joins(&self, w: &mut impl CannonWorld, entry: &Entry, curve: &PrintedCurve) -> bool {
        let Saved { from, to, axes, .. } = curve.curve;
        let there = w.spot(to).state;
        if !w.takes_curve(there, axes[1]) || !w.takes_curve(entry.state, axes[0]) {
            return false;
        }
        // Of another block, the track that stands here takes its curves with it.
        let here = w.spot(from).state;
        !(w.same_block(here, entry.state) && w.has_curve(&curve.curve))
    }

    /// Whether the print will lay `curve` with its track at `rel`, for the checklist: once, at the
    /// later of its tracks where both are still to be placed.
    fn will_lay(
        &self,
        w: &mut impl CannonWorld,
        l: &Loaded,
        rel: [i32; 3],
        entry: &Entry,
        curve: &PrintedCurve,
    ) -> bool {
        let other = [0, 1, 2].map(|i| curve.curve.to[i].wrapping_sub(l.printer.anchor[i]));
        if self.will_place(w, l, other) {
            return key(other) < key(rel);
        }
        w.loaded(curve.curve.to) && self.joins(w, entry, curve)
    }

    /// `track` landed: a curve it laid to the track that stands at the other end isn't laid again by
    /// the one on its way there, in case somebody breaks it until then.
    fn laid_by(&mut self, track: &Flying, w: &mut impl CannonWorld) {
        let Some(l) = &self.loaded else { return };
        let rel = [0, 1, 2].map(|i| track.target[i].wrapping_sub(l.printer.anchor[i]));
        for c in l.printer.curves.get(&rel).into_iter().flatten() {
            let to = c.curve.to;
            let coming = |f: &&mut Flying| f.target == to && lists(f.data.as_ref(), &c.other);
            let Some(f) = self.flying.iter_mut().find(coming) else {
                continue;
            };
            // What a world reads of the landed track's data may come a tick later.
            let (here, there) = (w.spot(track.target).state, w.spot(to).state);
            if w.same_block(here, track.state)
                && w.same_block(there, f.state)
                && w.takes_curve(here, c.curve.axes[0])
                && w.takes_curve(there, c.curve.axes[1])
            {
                f.data = without_curve(f.data.take(), &c.other);
            }
        }
    }

    /// The curves that the track `entry` at `rel` lays when it is shot now: their places in its
    /// `curves`, whether each is still to be charged and, where the other end is on its way, the
    /// place in `flying` of what is to hold it too. A track that is still to be shot at the other
    /// end lays the curve itself. None while the track printed there isn't loaded.
    fn lays(
        &self,
        w: &mut impl CannonWorld,
        l: &Loaded,
        rel: [i32; 3],
        entry: &Entry,
    ) -> Option<Vec<Lays>> {
        let mut out = Vec::new();
        for (index, curve) in l.printer.curves.get(&rel).into_iter().flatten().enumerate() {
            let (to, axis) = (curve.curve.to, curve.curve.axes[1]);
            let coming = (self.flying.iter())
                .position(|f| f.target == to && f.entity.is_none() && f.belt_to.is_none());
            if let Some(at) = coming {
                let f = &self.flying[at];
                if w.takes_curve(f.state, axis) {
                    let paid = lists(f.data.as_ref(), &curve.other);
                    out.push(Lays {
                        index,
                        charged: !paid,
                        flying: (!paid).then_some(at),
                    });
                }
                continue;
            }
            let other = [0, 1, 2].map(|i| to[i].wrapping_sub(l.printer.anchor[i]));
            let later = key(other) > key(rel);
            if !w.loaded(to) {
                if l.printer.at(other).is_some() && !later {
                    return None;
                }
                continue;
            }
            if later && self.will_place(w, l, other) {
                continue;
            }
            if self.joins(w, entry, curve) {
                out.push(Lays {
                    index,
                    charged: true,
                    flying: None,
                });
            }
        }
        Some(out)
    }

    fn should_place_at(
        &self,
        w: &mut impl CannonWorld,
        pos: [i32; 3],
        e: &Entry,
        ignore: bool,
    ) -> bool {
        if !w.loaded(pos) {
            return false;
        }
        let here = w.spot(pos);
        let other = if let Some(delta) = e.other {
            let Some(other_pos) = checked_add(pos, delta) else {
                return false;
            };
            Some(w.spot(other_pos))
        } else {
            None
        };
        should_place(self.pos, &self.options, pos, e, ignore, here, other)
    }

    /// `tickPrinter`: true when the target was skipped (the tick goes on to the next one).
    fn tick_printer(&mut self, now: u64, w: &mut impl CannonWorld) -> bool {
        if !self.has_blueprint && self.status != Status::Idle && w.output_empty() {
            self.state = State::Stopped;
            self.status = Status::Idle;
            return false;
        }
        if self.state == State::Stopped {
            if self.loaded.is_some() {
                self.reset();
            }
            return false;
        }
        if self.rests() {
            return false;
        }
        if self.loaded.is_none() {
            let blueprint = w.blueprint();
            self.initialize(&blueprint, w);
            return false;
        }
        if self.cooldown > 0 {
            self.cooldown -= 1;
            return false;
        }
        if self.fuel <= 0 && !self.creative {
            self.refill(w);
            if self.fuel <= 0 {
                self.state = State::Paused;
                self.status = Status::NoGunpowder;
                return false;
            }
        }
        // Create also forgets the missing item here, and so never prints the block it waited for.
        if self.creative {
            self.fuel = 0;
        }
        let Some(mut loaded) = self.loaded.take() else {
            return false;
        };
        let skipped = self.print(now, w, &mut loaded);
        // Only `finishedPrinting` stops it here, and it resets the printer.
        if self.state != State::Stopped {
            self.loaded = Some(loaded);
        }
        skipped
    }

    /// `grabItemsFromAttachedInventories`, simulated, asked of the inventories once a tick for
    /// what they don't give.
    fn present(&mut self, w: &mut impl CannonWorld, item: &str, count: u32) -> bool {
        if self.refused.get(item).is_some_and(|least| count >= *least) {
            return false;
        }
        let present = w.grab(item, count, true);
        if !present {
            self.refused.insert(item.to_owned(), count);
        }
        present
    }

    /// Whether a cannon that waits for an item stays on a target it can't print now, as Create
    /// does. Create stays for good; here it goes on once the awaited block has stood there for
    /// [`STOOD`], as a player set it, and when it needn't wait for items any more.
    fn stays(
        &mut self,
        now: u64,
        w: &mut impl CannonWorld,
        target: [i32; 3],
        shot: &[u32],
    ) -> bool {
        let stood = self.stood.take();
        if self.missing.is_none() || self.creative || self.options.skip_missing {
            return false;
        }
        let here = w.spot(target).state;
        if shot.iter().any(|state| w.same_block(here, *state)) {
            let since = stood.unwrap_or(now);
            if now - since >= STOOD {
                return false;
            }
            self.stood = Some(since);
        }
        self.status = Status::Searching;
        true
    }

    /// The target is passed by.
    fn pass(&mut self) -> bool {
        self.status = Status::Searching;
        if self.missing.take().is_some() {
            self.state = State::Running;
        }
        true
    }

    /// Whether a print started over finds `entry` at `target` on its way, or a belt's near end
    /// standing as the shaft it goes as. Create shoots both again, and a shaft landing on a
    /// finished belt breaks it.
    fn underway(
        &self,
        w: &mut impl CannonWorld,
        l: &Loaded,
        target: [i32; 3],
        entry: &Entry,
    ) -> bool {
        let shot = |pos: [i32; 3], entry: &Entry| {
            let rel = [0, 1, 2].map(|i| pos[i].wrapping_sub(l.printer.anchor[i]));
            let (state, belt_to, _) = l.launch(rel, pos, entry, self.rules.longest_belt);
            (state, belt_to)
        };
        let (state, belt_to) = shot(target, entry);
        if entry.belt.is_some() && belt_to.is_none() && w.spot(target).state == state {
            return true;
        }
        self.flying.iter().filter(|f| f.entity.is_none()).any(|f| {
            if f.target == target {
                return (f.state, f.belt_to) == (state, belt_to);
            }
            entry.belt.is_some() && f.lays(target) && {
                let rel = [0, 1, 2].map(|i| f.target[i].wrapping_sub(l.printer.anchor[i]));
                (l.printer.at(rel))
                    .is_some_and(|i| (f.state, f.belt_to) == shot(f.target, &l.entries[i as usize]))
            }
        })
    }

    /// `tickPrinter` from "Update Target" on.
    fn print(&mut self, now: u64, w: &mut impl CannonWorld, l: &mut Loaded) -> bool {
        if self.missing.is_none() && !self.position_not_loaded {
            let entries = &l.entries;
            if !l.printer.advance(|i| entries[i as usize].defer) {
                self.finished(w, &l.printer);
                return false;
            }
        }
        let target = l.printer.target();
        if !w.loaded(target) {
            self.stood = None;
            self.position_not_loaded = true;
            self.status = Status::TargetNotLoaded;
            self.state = State::Paused;
            return false;
        } else if self.position_not_loaded {
            self.position_not_loaded = false;
            self.state = State::Running;
        }
        let rel = l.printer.current;
        let entry = match l.printer.at(rel) {
            Some(i) => &l.entries[i as usize],
            None => &l.air,
        };
        // An entity's turn (`PrintStage.ENTITIES`): its own requirement, always placed.
        let entity = if l.printer.stage == Stage::Entities {
            l.entities.get(l.printer.entity_index as usize)
        } else {
            None
        };
        let placed = entity.is_some()
            || self.should_place_at(w, target, entry, l.printer.ignores(rel, entry));
        if placed && entity.is_none() && entry.own_stack && !l.printer.required.contains_key(&rel) {
            w.price(&mut l.printer, rel, entry);
        }
        let requirement = entity.map_or_else(|| l.printer.requirement(rel, entry), |e| &e.0);
        if *requirement == Requirement::Invalid {
            return self.pass();
        }
        if !placed {
            let (state, belt_to, _) = l.launch(rel, target, entry, self.rules.longest_belt);
            let shaft = belt_to.map_or(state, |_| entry.state);
            return !self.stays(now, w, target, &[entry.state, shaft]) && self.pass();
        }
        self.stood = None;
        if entity.is_none() && self.underway(w, l, target, entry) {
            return self.pass();
        }
        let lays = if entity.is_none() {
            self.lays(w, l, rel, entry)
        } else {
            Some(Vec::new())
        };
        let Some(lays) = lays else {
            self.position_not_loaded = true;
            self.status = Status::TargetNotLoaded;
            self.state = State::Paused;
            return false;
        };
        let curves = l.printer.curves.get(&rel).map_or(&[][..], Vec::as_slice);
        let tracks = (lays.iter().filter(|c| c.charged))
            .fold(Vec::new(), |all, c| together(&all, &curves[c.index].cost));
        // Its tracks and its curves' are asked for together.
        let (whole, tracks) = match requirement {
            Requirement::Items(items) if !tracks.is_empty() => {
                (Some(Requirement::Items(together(items, &tracks))), vec![])
            }
            _ => (None, tracks),
        };
        let own = requirement;
        let requirement = whole.as_ref().unwrap_or(own);
        let held = match l.printer.held.get(&rel) {
            Some(held) if entity.is_none() => held.as_slice(),
            _ => &[],
        };
        // A block whose held item was not taken after all (a placard holding the one placard
        // there was) prints without its data; Create gives it the item.
        let mut paid = true;
        // `grabItemsFromAttachedInventories`: a creative crate supplies everything.
        if !self.creative {
            let absent = match requirement {
                Requirement::Items(items) => items
                    .iter()
                    .find(|(item, count)| !self.present(w, item, *count))
                    .map(|(item, count)| Held::any(item, (*count).min(64))),
                Requirement::Stacks(stacks) => {
                    stacks.iter().find(|h| !w.grab_held(h, true)).cloned()
                }
                Requirement::Damage(item) => {
                    (!w.grab_damage(item, true)).then(|| Held::any(item, 1))
                }
                Requirement::Empty | Requirement::Invalid => None,
            }
            .or_else(|| {
                // The block's own stacks are taken first, and may be of the same tracks.
                let own = |item: &str| match requirement {
                    Requirement::Stacks(all) => {
                        all.iter().filter(|h| h.item == item).map(|h| h.count).sum()
                    }
                    _ => 0,
                };
                let short = |(i, n): &&(String, u32)| !self.present(w, i, n + own(i));
                let (item, count) = tracks.iter().find(short)?;
                Some(Held::any(item, (*count).min(64)))
            })
            .map(|missing| (missing, true))
            .or_else(|| Some((held.iter().find(|h| !w.grab_held(h, true))?.clone(), false)));
            if let Some((missing, next)) = absent {
                if self.options.skip_missing {
                    self.status = Status::Skipping;
                    if self.missing.is_some() {
                        self.missing = None;
                        self.state = State::Running;
                    }
                    // Comparing components with a full inventory's is slow, so the next block or
                    // entity waits for the next tick.
                    return next && !matches!(requirement, Requirement::Stacks(_));
                }
                self.missing = Some(missing);
                self.state = State::Paused;
                self.status = Status::MissingBlock;
                return false;
            }
            match requirement {
                Requirement::Items(items) => {
                    for (item, count) in items {
                        w.grab(item, *count, false);
                    }
                }
                // As Create, whether or not a stack two slots asked for was there twice.
                Requirement::Stacks(stacks) => {
                    for h in stacks {
                        w.grab_held(h, false);
                    }
                }
                Requirement::Damage(item) => {
                    w.grab_damage(item, false);
                }
                Requirement::Empty | Requirement::Invalid => {}
            }
            for (item, count) in &tracks {
                w.grab(item, *count, false);
            }
            paid = held.iter().all(|h| w.grab_held(h, false));
        }
        self.state = State::Running;
        self.status = if entry.plain_air && entity.is_none() {
            Status::Clearing
        } else {
            Status::Placing
        };
        if let Some((_, e)) = entity {
            // `launchEntity`.
            self.blocks_placed += 1;
            let total = flight_ticks(self.pos, target);
            self.flying.push(Flying {
                target,
                state: 0,
                belt_to: None,
                casings: Vec::new(),
                stack: own
                    .first_stack()
                    .map(|(item, count)| (item.to_owned(), count)),
                data: None,
                entity: Some(Box::new(e.clone())),
                total,
                land_at: now + u64::from(total) + 1,
            });
            w.fired(now);
            self.cooldown = self.rules.delay;
            self.fuel -= 1;
            self.missing = None;
            return false;
        }
        if !entry.air {
            self.blocks_placed += 1;
        }
        let (state, belt_to, casings) = l.launch(rel, target, entry, self.rules.longest_belt);
        let (stack, data) = if belt_to.is_none() {
            (
                own.first_stack()
                    .map(|(item, count)| (item.to_owned(), count)),
                with_curves(
                    l.printer.own_data(rel, entry).filter(|_| paid),
                    lays.iter().map(|c| &curves[c.index].entry),
                ),
            )
        } else {
            (None, None)
        };
        // The last to land joins them, so the one on its way holds the curve too.
        for c in &lays {
            if let Some(f) = c.flying.and_then(|i| self.flying.get_mut(i)) {
                f.data = with_curves(f.data.take(), [&curves[c.index].other]);
            }
        }
        let total = flight_ticks(self.pos, target);
        self.flying.push(Flying {
            target,
            state,
            belt_to,
            casings,
            stack,
            data,
            entity: None,
            total,
            land_at: now + u64::from(total) + 1,
        });
        w.fired(now);
        self.cooldown = self.rules.delay;
        self.fuel -= 1;
        self.missing = None;
        false
    }

    /// `finishedPrinting`.
    fn finished(&mut self, w: &mut impl CannonWorld, printer: &Printer) {
        if self.options.replace_mode == REPLACE_EMPTY {
            printer.around(|pos| w.wake_water(pos));
        }
        w.finish_blueprint();
        self.has_blueprint = false;
        self.state = State::Stopped;
        self.status = Status::Finished;
        self.reset();
        w.dinged();
    }

    /// `ConfigureSchematicannonPacket.handle`, at game time `now`.
    pub fn configure(&mut self, now: u64, option: Configure) {
        self.settle(now);
        match option {
            Configure::Mode(m) => self.options.replace_mode = m.min(REPLACE_EMPTY),
            Configure::SkipMissing(v) => self.options.skip_missing = v,
            Configure::ReplaceBlockEntities(v) => self.options.replace_block_entities = v,
            Configure::Play => {
                self.only_play = false;
                self.play = self.loaded.is_none() && (self.has_blueprint || self.place.is_some());
                self.state = State::Running;
                self.status = Status::Running;
            }
            Configure::Pause => {
                self.play = false;
                self.state = State::Paused;
                self.status = Status::Paused;
            }
            Configure::Stop => {
                self.play = false;
                self.state = State::Stopped;
                self.status = Status::Stopped;
            }
        }
        self.counting = self.counts();
    }

    /// Its slots changed (a player, a hopper): what slot 0 holds is looked at again.
    pub fn slots_changed(&mut self, now: u64) {
        self.settle(now);
        self.init_failed = false;
    }
}

/// `ConfigureSchematicannonPacket.Option`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Configure {
    Mode(u8),
    SkipMissing(bool),
    ReplaceBlockEntities(bool),
    Play,
    Pause,
    Stop,
}

impl Configure {
    /// `play`, `pause`, `stop`, `mode <0..3|dont_replace|replace_solid|replace_any|
    /// replace_empty>`, `skip_missing <bool>`, `replace_block_entities <bool>`.
    pub fn parse(words: &[&str]) -> Option<Configure> {
        let flag = |w: Option<&&str>| match w.copied() {
            Some("true") => Some(true),
            Some("false") => Some(false),
            _ => None,
        };
        Some(match words {
            ["play"] => Configure::Play,
            ["pause"] => Configure::Pause,
            ["stop"] => Configure::Stop,
            ["mode", m] => Configure::Mode(match *m {
                "0" | "dont_replace" => DONT_REPLACE,
                "1" | "replace_solid" => REPLACE_SOLID,
                "2" | "replace_any" => REPLACE_ANY,
                "3" | "replace_empty" => REPLACE_EMPTY,
                _ => return None,
            }),
            ["skip_missing", ..] => Configure::SkipMissing(flag(words.get(1))?),
            ["replace_block_entities", ..] => Configure::ReplaceBlockEntities(flag(words.get(1))?),
            _ => return None,
        })
    }
}

/// The barrel's aim, as `SchematicannonRenderer.getCannonAngles` works it out (in degrees): the
/// yaw toward the target and the pitch over the distance; at rest, its default yaw and 40.
pub fn aim(pos: [i32; 3], target: Option<[i32; 3]>, default_yaw: f32) -> (f32, f32) {
    let Some(t) = target else {
        return (default_yaw, 40.0);
    };
    let d = [0, 1, 2].map(|i| f64::from(t[i]) - f64::from(pos[i]));
    let yaw = d[0].atan2(d[2]).to_degrees();
    let distance = f64::from(((d[0] * d[0] + d[2] * d[2]) as f32).sqrt());
    let y_offset = distance * 2.0;
    let pitch = distance.atan2(d[1] * 3.0 + y_offset).to_degrees() + 10.0;
    (yaw as f32, pitch as f32)
}

/// A flight as clients see it (`LaunchedItem`): `gone` ticks after the shot, the part of the
/// present one included.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    pub target: [i32; 3],
    pub total: u32,
    pub gone: f64,
}

/// Where a flight is, from its cannon's corner, and how far it has turned about the vertical and
/// then about its own x axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flight {
    pub at: [f64; 3],
    pub degrees: f64,
}

impl Shot {
    /// The game time of the shot that lands at `land_at`.
    pub fn fired_at(land_at: i64, total: u32) -> i64 {
        land_at - i64::from(total) - 1
    }

    /// Whether it is in the air (`ticksRemaining` of its total down to 1).
    pub fn flies(&self) -> bool {
        self.gone >= 0.0 && self.gone < f64::from(self.total)
    }

    /// `cannonOffset`: from the middle of the block over the cannon to the barrel's mouth.
    pub fn muzzle(&self, pos: [i32; 3]) -> [f64; 3] {
        let mut way = self.way(pos);
        way[1] += self.height(pos);
        let long = way.iter().map(|v| v * v).sum::<f64>().sqrt();
        way.map(|v| if long < 1e-4 { 0.0 } else { v / long * 2.0 })
    }

    fn way(&self, pos: [i32; 3]) -> [f64; 3] {
        let up = [0.0, 1.0, 0.0];
        [0, 1, 2].map(|i| f64::from(self.target[i]) - f64::from(pos[i]) - up[i])
    }

    /// `throwHeight`.
    fn height(&self, pos: [i32; 3]) -> f64 {
        let way = self.way(pos);
        way.iter().map(|v| v * v).sum::<f64>().sqrt() * 0.6 + way[1]
    }

    /// `renderLaunchedBlocks`: along the ground evenly, its height on a Bezier curve.
    pub fn flight(&self, pos: [i32; 3]) -> Flight {
        let t = (self.gone - 1.0) / f64::from(self.total.max(1));
        let (way, muzzle) = (self.way(pos), self.muzzle(pos));
        let rest = [0, 1, 2].map(|i| way[i] - muzzle[i]);
        let rise = 2.0 * (1.0 - t) * t * self.height(pos) + t * t * rest[1];
        Flight {
            at: [
                rest[0] * t + 0.5 + muzzle[0],
                rise + 1.5 + muzzle[1],
                rest[2] * t + 0.5 + muzzle[2],
            ],
            degrees: 360.0 * t,
        }
    }

    /// `getRecoil`: how far back its shot still pushes the barrel, in hundredths of a block.
    pub fn recoil(&self) -> f64 {
        if self.flies() {
            (11.0 - self.gone).max(0.0)
        } else {
            0.0
        }
    }
}

/// `SchematicannonBlock.setPlacedBy`: the placer's yaw (turned round when sneaking) to the
/// nearest sixteenth.
pub fn placed_yaw(yaw: f32, sneaking: bool) -> f32 {
    let y = yaw + if sneaking { 180.0 } else { 0.0 };
    ((-(y * 16.0 / 360.0 + 0.5).floor() as i32) & 15) as f32 * 360.0 / 16.0
}

/// Mod messages to clients: where each cannon's barrel points.
pub const CHANNEL: &str = "create:schematicannon";

/// A cannon's barrel for clients: its position, target (none at rest) and resting yaw; or gone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Aim {
    Set {
        pos: [i32; 3],
        target: Option<[i32; 3]>,
        default_yaw: f32,
    },
    Gone {
        pos: [i32; 3],
    },
}

pub fn encode(aims: &[Aim]) -> Vec<u8> {
    let mut out = Vec::with_capacity(aims.len() * 33);
    for a in aims {
        let put = |out: &mut Vec<u8>, p: [i32; 3]| {
            for v in p {
                out.extend_from_slice(&v.to_le_bytes());
            }
        };
        match a {
            Aim::Set {
                pos,
                target,
                default_yaw,
            } => {
                out.push(if target.is_some() { 1 } else { 0 });
                put(&mut out, *pos);
                put(&mut out, target.unwrap_or_default());
                out.extend_from_slice(&default_yaw.to_le_bytes());
            }
            Aim::Gone { pos } => {
                out.push(2);
                put(&mut out, *pos);
            }
        }
    }
    out
}

pub fn decode(mut d: &[u8]) -> Vec<Aim> {
    let mut out = Vec::new();
    let int = |d: &mut &[u8]| -> Option<i32> {
        let (v, rest) = d.split_first_chunk::<4>()?;
        *d = rest;
        Some(i32::from_le_bytes(*v))
    };
    while let Some((&kind, rest)) = d.split_first() {
        d = rest;
        let Some(pos) = (|| Some([int(&mut d)?, int(&mut d)?, int(&mut d)?]))() else {
            break;
        };
        if kind == 2 {
            out.push(Aim::Gone { pos });
            continue;
        }
        let Some(target) = (|| Some([int(&mut d)?, int(&mut d)?, int(&mut d)?]))() else {
            break;
        };
        let Some(yaw) = int(&mut d) else { break };
        out.push(Aim::Set {
            pos,
            target: (kind == 1).then_some(target),
            default_yaw: f32::from_bits(yaw as u32),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic_copies::{Repeat, lay};
    use crate::schematic_file::Limits;

    fn missing(c: &Cannon) -> Option<&str> {
        c.missing.as_ref().map(|h| h.item.as_str())
    }

    #[test]
    fn a_checklist_lists_what_is_missing_then_what_is_done() {
        let mut c = Checklist::default();
        c.require(&Requirement::Items(vec![("minecraft:stone".into(), 3)]));
        c.require(&Requirement::Items(vec![
            ("minecraft:dirt".into(), 2),
            ("minecraft:stone".into(), 1),
        ]));
        c.require(&Requirement::Invalid);
        c.collect("minecraft:dirt", 5);
        c.collect("minecraft:stone", 1);
        c.collect("minecraft:glass", 9);
        let name = |i: &str| i.trim_start_matches("minecraft:").to_owned();
        let (missing, done) = c.entries(name, |_| 0);
        assert_eq!(missing, vec![("minecraft:stone".to_owned(), 3)]);
        assert_eq!(done, vec![("minecraft:dirt".to_owned(), 2)]);
        assert!(c.gathered.iter().all(|(i, _)| i != "minecraft:glass"));
    }

    #[test]
    fn damage_uses_are_listed_as_the_items_their_durability_adds_up_to() {
        let mut c = Checklist::default();
        for _ in 0..100 {
            c.require(&Requirement::Damage("create:super_glue".into()));
        }
        c.require(&Requirement::Items(vec![("minecraft:stone".into(), 3)]));
        c.require(&Requirement::Items(vec![("create:super_glue".into(), 1)]));
        c.collect("create:super_glue", 2);
        let name = |i: &str| i.trim_start_matches("minecraft:").to_owned();
        let (missing, done) = c.entries(name, |_| 99);
        // 100 uses of 99 points need two glue items, one more is consumed outright, and two were
        // gathered; the stone was never gathered.
        assert_eq!(
            missing,
            vec![
                ("create:super_glue".to_owned(), 1),
                ("minecraft:stone".to_owned(), 3)
            ]
        );
        assert_eq!(done, vec![]);
        assert_eq!(
            c.required,
            BTreeMap::from([
                ("minecraft:stone".to_owned(), 3),
                ("create:super_glue".to_owned(), 1)
            ])
        );
        let mut only = Checklist::default();
        only.require(&Requirement::Damage("create:super_glue".into()));
        only.collect("create:super_glue", 1);
        let (missing, done) = only.entries(|i| i.to_owned(), |_| 99);
        assert_eq!(
            (missing, done),
            (vec![], vec![("create:super_glue".to_owned(), 1)])
        );
    }

    fn glue_entity(pos: [f64; 3], rotation: Rotation) -> PlacedEntity {
        let doubles = |v: [f64; 3]| Nbt::List(v.iter().map(|d| Nbt::Double(d.to_bits())).collect());
        PlacedEntity {
            nbt: Packed::new(&Nbt::compound([
                ("id", Nbt::String(SUPER_GLUE.into())),
                ("From", doubles([-1.0, 0.0, -0.5])),
                ("To", doubles([1.0, 1.0, 0.5])),
            ])),
            pos,
            block_pos: pos.map(|v| v.floor() as i32),
            rotation,
            mirror: Mirror::None,
        }
    }

    #[test]
    fn a_printed_glue_box_is_centred_on_its_place_and_turned_with_the_template() {
        // Two blocks long in x, one in z, about (11, 20.5) with its floor at y 64.
        let glue = |rotation| glue_entity([11.0, 64.0, 20.5], rotation).glue();
        assert_eq!(
            glue(Rotation::None),
            Some(Glue::span([10, 64, 20], [11, 64, 20]))
        );
        assert_eq!(
            glue(Rotation::Clockwise180),
            Some(Glue::span([10, 64, 20], [11, 64, 20]))
        );
        for turn in [Rotation::Clockwise90, Rotation::Counterclockwise90] {
            assert_eq!(glue(turn), Some(Glue::span([10, 64, 19], [10, 64, 20])));
        }
        let mut armor_stand = glue_entity([0.0; 3], Rotation::None);
        armor_stand.nbt = Packed::new(&Nbt::compound([(
            "id",
            Nbt::String("minecraft:armor_stand".into()),
        )]));
        assert_eq!(armor_stand.glue(), None);
        assert_eq!(
            glue_entity([f64::NAN, 0.0, 0.0], Rotation::None).glue(),
            None
        );
    }

    #[test]
    fn only_states_that_keep_their_data_print_it() {
        // A sign's data at (1, 0, 0), turned a quarter: it lands where the turn puts it.
        let mut s = structure([2, 1, 1], &[([0, 0, 0], 0), ([1, 0, 0], 1)], 2);
        let text =
            crate::schematic::Nbt::compound([("Text", crate::schematic::Nbt::String("hi".into()))]);
        s.blocks[1].nbt = Some(text.clone());
        let p = Printer::load(&s, [0; 3], Rotation::Clockwise90, Mirror::None);
        let at = transform([1, 0, 0], Mirror::None, Rotation::Clockwise90, [0; 3]);
        let mut safe = entry(1, false);
        assert_eq!(p.block_data(at, &safe), None);
        safe.safe_nbt = true;
        assert_eq!(p.block_data(at, &safe), Some(Packed::new(&text)));
        assert_eq!(p.block_data([0; 3], &safe), None);
    }

    #[test]
    fn a_belt_is_laid_from_its_last_end() {
        let east = |part| BeltPiece {
            facing: [1, 0, 0],
            slope: BeltSlope::Horizontal,
            part,
            shaft: 7,
        };
        // Facing east (positive): the end lays it; the start goes as a shaft.
        assert!(east(BeltPart::End).is_last() && !east(BeltPart::Start).is_last());
        assert_eq!(east(BeltPart::Start).next([0; 3], true), Some([1, 0, 0]));
        assert_eq!(east(BeltPart::End).next([5, 0, 0], false), Some([4, 0, 0]));
        assert_eq!(east(BeltPart::End).next([5, 0, 0], true), None);
        // Upward: the end is the highest, a step up along the facing.
        let up = BeltPiece {
            slope: BeltSlope::Upward,
            ..east(BeltPart::End)
        };
        assert!(up.is_last());
        assert_eq!(up.next([3, 2, 0], false), Some([2, 1, 0]));
        let vertical = BeltPiece {
            facing: [0, 0, -1],
            slope: BeltSlope::Vertical,
            ..east(BeltPart::Start)
        };
        assert_eq!(vertical.next([0, 0, 0], true), Some([0, -1, 0]));
    }
    use crate::schematic::{BlockInfo, PaletteState};
    use std::collections::{HashMap, HashSet};

    fn structure(size: [i32; 3], blocks: &[([i32; 3], usize)], palette: usize) -> Structure {
        Structure {
            data_version: None,
            size,
            palette: (0..palette).map(|_| PaletteState::air()).collect(),
            blocks: blocks
                .iter()
                .map(|&(pos, state)| BlockInfo {
                    pos,
                    state,
                    nbt: None,
                })
                .collect(),
            entities: Vec::new(),
        }
    }

    fn entry(state: u32, defer: bool) -> Entry {
        Entry {
            state,
            placed: state,
            air: false,
            plain_air: false,
            conductor: true,
            requirement: Requirement::Items(vec![(format!("item{state}"), 1)]),
            ignore: false,
            defer,
            other: None,
            belt: None,
            safe_nbt: false,
            own_stack: false,
        }
    }

    fn air() -> Entry {
        Entry {
            state: 0,
            placed: 0,
            air: true,
            plain_air: true,
            conductor: false,
            requirement: Requirement::Empty,
            ignore: false,
            defer: false,
            other: None,
            belt: None,
            safe_nbt: false,
            own_stack: false,
        }
    }

    fn belt_entry(state: u32, facing: [i32; 3], part: BeltPart) -> Entry {
        Entry {
            belt: Some(BeltPiece {
                facing,
                slope: BeltSlope::Horizontal,
                part,
                shaft: 9,
            }),
            ..entry(state, false)
        }
    }

    /// Issue #1561: `ForBelt.place` lays the belt from the end that is fired, so one facing east or
    /// south is printed facing back with its ends swapped, and one going up as one going down.
    #[test]
    fn a_printed_belt_starts_at_the_end_it_is_laid_from() {
        use crate::belt::{Part, Segment, Slope};
        use crate::belt_connector::layout;
        use crate::kinetics::Axis;
        let record = |s: &Segment| {
            let slope = match s.slope {
                Slope::Horizontal => BeltSlope::Horizontal,
                Slope::Upward => BeltSlope::Upward,
                Slope::Downward => BeltSlope::Downward,
                Slope::Vertical => BeltSlope::Vertical,
                Slope::Sideways => BeltSlope::Sideways,
            };
            let part = match s.part {
                Part::Start => BeltPart::Start,
                Part::Middle => BeltPart::Middle,
                Part::End => BeltPart::End,
                Part::Pulley => BeltPart::Pulley,
            };
            Entry {
                belt: Some(BeltPiece {
                    facing: s.facing.offset(),
                    slope,
                    part,
                    shaft: 9,
                }),
                ..entry(1, false)
            }
        };
        let start = [4, 4, 4];
        for (step, shaft) in [
            ([1, 0, 0], Axis::Z),
            ([0, 0, 1], Axis::X),
            ([1, 0, 0], Axis::Y),
            ([1, 1, 0], Axis::Z),
            ([0, 1, 1], Axis::X),
            ([1, -1, 0], Axis::Z),
            ([0, 1, 0], Axis::X),
        ] {
            for way in [1, -1] {
                let end = [0, 1, 2].map(|i| start[i] + step[i] * way * 3);
                let shafts = |p| (p == start || p == end).then_some(shaft);
                let laid = layout(start, end, shaft, shafts);
                let blocks: Vec<_> = laid.iter().enumerate().map(|(i, b)| (b.0, i)).collect();
                let s = structure([8, 8, 8], &blocks, blocks.len());
                let p = Printer::load(&s, [0; 3], Rotation::None, Mirror::None);
                let entries: Vec<_> = laid.iter().map(|(_, s)| record(s)).collect();
                let fired = |i: usize| launch(&p, &entries, laid[i].0, laid[i].0, &entries[i], 20);
                let belts: Vec<_> = (0..laid.len())
                    .filter_map(|i| Some((laid[i].0, fired(i).1?)))
                    .collect();
                let [(from, to)] = belts[..] else {
                    panic!("{step:?} {way}: {belts:?}")
                };
                let printed = layout(from, to, shaft, shafts);
                // The high end of a slope, else the one furthest east, south or up.
                let high = if step[1] == 0 { 1 } else { step[1] };
                if way == high {
                    let facing = laid[0].1.facing.opposite();
                    assert_eq!((from, to), (end, start), "{step:?} {way}");
                    assert!(printed.iter().all(|(_, s)| s.facing == facing));
                    assert!(printed.iter().all(|(_, s)| s.slope != Slope::Upward));
                    let mut there: Vec<_> = printed.iter().map(|b| b.0).collect();
                    there.reverse();
                    assert!(there.iter().eq(laid.iter().map(|b| &b.0)), "{step:?} {way}");
                } else {
                    assert_eq!(printed, laid, "{step:?} {way}");
                }
                assert_eq!(printed[0].1.part, Part::Start);
                assert!(!printed[0].1.facing.positive() || step[1] != 0);
            }
        }
    }

    #[test]
    fn a_belt_of_three_is_laid_from_its_end_across_all_its_segments() {
        let s = structure(
            [3, 1, 1],
            &[([0, 0, 0], 0), ([1, 0, 0], 1), ([2, 0, 0], 2)],
            3,
        );
        let p = Printer::load(&s, [0; 3], Rotation::None, Mirror::None);
        let east = [1, 0, 0];
        let entries = [
            belt_entry(0, east, BeltPart::Start),
            belt_entry(1, east, BeltPart::Middle),
            belt_entry(2, east, BeltPart::End),
        ];
        let launched = launch(&p, &entries, [2, 0, 0], [12, 64, 5], &entries[2], 20);
        assert_eq!(launched, (2, Some([10, 64, 5]), vec![0, 0, 0]));
    }

    #[test]
    fn records_that_never_reach_a_belts_end_stop_at_the_longest_belt() {
        // A middle facing west beside an end facing east send the walk back and forth.
        let s = structure([2, 1, 1], &[([0, 0, 0], 0), ([1, 0, 0], 1)], 2);
        let p = Printer::load(&s, [0; 3], Rotation::None, Mirror::None);
        let entries = [
            belt_entry(0, [-1, 0, 0], BeltPart::Middle),
            belt_entry(1, [1, 0, 0], BeltPart::End),
        ];
        let (state, to, casings) = launch(&p, &entries, [1, 0, 0], [12, 64, 5], &entries[1], 20);
        assert_eq!(state, 1);
        assert_eq!(casings.len(), 20);
        assert_eq!(to, Some([12 - 19, 64, 5]));
    }

    #[test]
    fn the_printer_goes_row_by_row_and_defers_brittle_blocks() {
        // 2 x 2 x 2; a torch (deferred) at (0, 0, 1).
        let s = structure(
            [2, 2, 2],
            &[
                ([0, 0, 0], 0),
                ([1, 0, 0], 0),
                ([0, 0, 1], 1),
                ([1, 0, 1], 0),
                ([0, 1, 0], 0),
            ],
            2,
        );
        let mut p = Printer::load(&s, [100, 64, 100], Rotation::None, Mirror::None);
        assert_eq!((p.min, p.max, p.current), ([0; 3], [1, 1, 1], [-1, 0, 0]));
        let defer = |i: u32| i == 1;
        let mut order = Vec::new();
        while p.advance(defer) {
            order.push(p.target());
        }
        // Every position in the bounds, x fastest, then z, then y; the torch last.
        assert_eq!(
            order,
            vec![
                [100, 64, 100],
                [101, 64, 100],
                [101, 64, 101],
                [100, 65, 100],
                [101, 65, 100],
                [100, 65, 101],
                [101, 65, 101],
                [100, 64, 101],
            ]
        );
        assert_eq!(p.stage, Stage::Entities);
    }

    #[test]
    fn a_rotated_schematic_is_placed_round_its_anchor() {
        let s = structure([3, 1, 1], &[([0, 0, 0], 0), ([2, 0, 0], 0)], 1);
        let p = Printer::load(&s, [0, 0, 0], Rotation::Clockwise90, Mirror::None);
        // (2, 0, 0) turns to (0, 0, 2): the bounds run from the origin to there.
        assert_eq!((p.min, p.max), ([0, 0, 0], [0, 0, 2]));
        assert_eq!(p.at([0, 0, 2]), Some(0));
        assert_eq!(p.at([0, 0, 1]), None);
        let m = Printer::load(&s, [0, 0, 0], Rotation::None, Mirror::FrontBack);
        assert_eq!((m.min, m.max), ([-2, 0, 0], [0, 0, 0]));
        assert_eq!(m.positions().count(), 2);
    }

    #[test]
    fn a_large_sparse_template_visits_only_its_records_when_not_clearing() {
        let far = i32::MAX - 1;
        let mut s = structure(
            [i32::MAX, 2, 2],
            &[
                ([0, 1, 1], 2),
                ([0, 0, 0], 2),
                ([0, 0, 1], 1),
                ([far, 0, 0], 0),
            ],
            3,
        );
        s.palette[1] = PaletteState::new("minecraft:wall_torch".into(), BTreeMap::new()).unwrap();
        s.palette[2] = PaletteState::new("minecraft:stone".into(), BTreeMap::new()).unwrap();
        let s = crate::schematic_file::tests::from_nbt(&s.to_nbt()).unwrap();
        let mut p = Printer::load(&s, [10, 20, 30], Rotation::Clockwise90, Mirror::FrontBack);
        assert_eq!((p.min, p.max), ([-1, 0, -far], [0, 1, 0]));
        assert_eq!(p.at([0, 0, -far]), Some(0), "explicit air is a record");
        assert_eq!(p.at([0, 0, -far + 1]), None, "no record is implicit air");
        assert_eq!(
            p.positions().collect::<Vec<_>>(),
            vec![
                ([0, 0, -far], 0),
                ([-1, 0, 0], 1),
                ([0, 0, 0], 2),
                ([-1, 1, 0], 2)
            ]
        );
        for expected in [[10, 20, 30 - far], [10, 20, 30], [9, 21, 30], [9, 20, 30]] {
            assert!(p.advance_placed(|i| i == 1));
            assert_eq!(p.target(), expected);
        }
        assert!(!p.advance_placed(|i| i == 1));
    }

    #[test]
    fn a_transformed_box_must_fit_at_its_anchor() {
        let s = structure([2, 1, 1], &[([0; 3], 0)], 1);
        let mut p = Printer::load(&s, [i32::MIN, 0, 0], Rotation::None, Mirror::FrontBack);
        assert!(p.is_empty());
        assert!(!p.advance_placed(|_| false));
        assert!(!p.advance(|_| false));
    }

    #[test]
    fn replace_modes_follow_create() {
        let cannon = [0, 0, 0];
        let far = [10, 0, 0];
        let stone = entry(5, false);
        let air_entry = air();
        let solid = Spot {
            state: 7,
            conductor: true,
            ..Default::default()
        };
        let empty = Spot::default();
        let mode = |m: u8| Options {
            replace_mode: m,
            ..Default::default()
        };
        // Don't replace: only where nothing solid stands.
        assert!(!should_place(
            cannon,
            &mode(DONT_REPLACE),
            far,
            &stone,
            false,
            solid,
            None
        ));
        assert!(should_place(
            cannon,
            &mode(DONT_REPLACE),
            far,
            &stone,
            false,
            Spot { state: 3, ..empty },
            None
        ));
        // Replace solid: a solid block replaces anything; a non-solid one only non-solids.
        assert!(should_place(
            cannon,
            &mode(REPLACE_SOLID),
            far,
            &stone,
            false,
            solid,
            None
        ));
        let glass = Entry {
            conductor: false,
            ..entry(6, false)
        };
        assert!(!should_place(
            cannon,
            &mode(REPLACE_SOLID),
            far,
            &glass,
            false,
            solid,
            None
        ));
        // Replace any: everything but air; replace with empty clears too.
        assert!(should_place(
            cannon,
            &mode(REPLACE_ANY),
            far,
            &stone,
            false,
            solid,
            None
        ));
        assert!(!should_place(
            cannon,
            &mode(REPLACE_ANY),
            far,
            &air_entry,
            false,
            solid,
            None
        ));
        assert!(should_place(
            cannon,
            &mode(REPLACE_EMPTY),
            far,
            &air_entry,
            false,
            solid,
            None
        ));
        // Never what is already there, unbreakable blocks, block entities (unless asked), the
        // cannon's own neighbours, ignored halves.
        assert!(!should_place(
            cannon,
            &mode(REPLACE_EMPTY),
            far,
            &stone,
            false,
            Spot { state: 5, ..empty },
            None
        ));
        assert!(!should_place(
            cannon,
            &mode(REPLACE_EMPTY),
            far,
            &stone,
            false,
            Spot {
                unbreakable: true,
                ..solid
            },
            None
        ));
        let chest = Spot {
            has_block_entity: true,
            ..solid
        };
        assert!(!should_place(
            cannon,
            &mode(REPLACE_EMPTY),
            far,
            &stone,
            false,
            chest,
            None
        ));
        let be = Options {
            replace_block_entities: true,
            ..mode(REPLACE_EMPTY)
        };
        assert!(should_place(cannon, &be, far, &stone, false, chest, None));
        assert!(!should_place(
            cannon,
            &mode(REPLACE_EMPTY),
            [1, 1, 0],
            &stone,
            false,
            empty,
            None
        ));
        assert!(should_place(
            cannon,
            &mode(REPLACE_EMPTY),
            [2, 0, 0],
            &stone,
            false,
            empty,
            None
        ));
        let upper = Entry {
            ignore: true,
            ..entry(5, false)
        };
        assert!(!should_place(
            cannon,
            &mode(REPLACE_EMPTY),
            far,
            &upper,
            upper.ignore,
            empty,
            None
        ));
        // A block priced on its own may not be ignored where its entry is.
        assert!(should_place(
            cannon,
            &mode(REPLACE_EMPTY),
            far,
            &upper,
            false,
            empty,
            None
        ));
    }

    /// Added to a state in the small world: the same block, turned.
    const TURNED: u32 = 1000;

    /// A small world: blocks by position, items in one inventory, gunpowder in slot 4.
    struct Fake {
        woken: Vec<[i32; 3]>,
        blueprint: Blueprint,
        output: u32,
        gunpowder: u32,
        external: u32,
        items: HashMap<String, u32>,
        blocks: HashMap<[i32; 3], u32>,
        landed_stack: Option<(String, u32)>,
        busy: bool,
        book: bool,
        written: u32,
        charged: Vec<String>,
        asked: u32,
        structure: Structure,
        /// How another mod's item repeats it.
        repeat: Option<Repeat>,
        entries: Vec<Entry>,
        entities: Vec<(Requirement, PlacedEntity)>,
        placed_entities: Vec<PlacedEntity>,
        priced: Vec<[i32; 3]>,
        price: Requirement,
        loads: u32,
        fired: Vec<u64>,
        now: u64,
        crate_beside: bool,
        /// Its blocks can't be built over.
        solid: bool,
        /// A position that isn't loaded.
        far: Option<[i32; 3]>,
        curves: HashMap<[i32; 3], Vec<PrintedCurve>>,
        /// The states curves end at, the tracks that landed, and the curves laid and dropped.
        tracks: Vec<u32>,
        landed: Vec<[i32; 3]>,
        laid: HashSet<[[i32; 3]; 2]>,
        dropped: u32,
    }

    /// Another block's track, and the printed one's turned so that no curve ends at it.
    const OTHER_TRACK: u32 = 8;
    const TURNED_AWAY: u32 = 2 * TURNED + 5;

    /// Three tracks in a row, with a curve from the first to each of the others and `n` tracks in
    /// the chest: the one to the last is drawn from there.
    fn fake_curves(n: u32) -> Fake {
        let mut f = fake(3);
        f.items = HashMap::from([("item5".to_owned(), n)]);
        f.tracks = vec![5, TURNED + 5, OTHER_TRACK];
        f.entries[0].safe_nbt = true;
        for (to, cost) in [([11, 0, 0], 7), ([12, 0, 0], 12)] {
            let from = [10, 0, 0];
            let curve = Saved {
                from,
                to,
                starts: [from, to].map(|p| p.map(f64::from)),
                axes: [[0.0, 0.0, 1.0]; 2],
                normals: [[0.0, 1.0, 0.0]; 2],
                girder: false,
                material: String::new(),
            };
            let entry = |to: [i32; 3]| Packed::new(&Nbt::IntArray(to.to_vec()));
            for (from, to, curve) in [(from, to, curve.clone()), (to, from, curve.secondary())] {
                let at = f.curves.entry([from[0] - 10, 0, 0]).or_default();
                at.push(PrintedCurve {
                    curve,
                    cost: vec![("item5".to_owned(), cost)],
                    entry: entry(to),
                    other: entry(from),
                });
            }
        }
        f
    }

    impl Fake {
        /// `load_track` for a track placed at `pos` with `data`.
        fn join(&mut self, pos: [i32; 3], data: Option<&Packed>) {
            let data = data.map(Packed::unpack);
            let Some(Nbt::List(list)) = data.as_ref().and_then(|d| d.get(CONNECTIONS)) else {
                return;
            };
            for to in list {
                let Nbt::IntArray(to) = to else {
                    panic!("{to:?}")
                };
                let to = [to[0], to[1], to[2]];
                if self
                    .blocks
                    .get(&to)
                    .is_some_and(|b| self.tracks.contains(b))
                {
                    self.laid.insert([pos.min(to), pos.max(to)]);
                }
            }
        }
        /// That each curve between two tracks that take it is laid once one of them was printed,
        /// and that the chest that had `had` tracks paid for those and the tracks alone.
        fn check_curves(&self, had: u32, case: &str) {
            let mut spent = self.landed.len() as u32;
            for (to, cost) in [([11, 0, 0], 7), ([12, 0, 0], 12)] {
                let ends = [[10, 0, 0], to];
                let takes = |p| self.blocks.get(p).is_some_and(|b| self.tracks.contains(b));
                let printed = ends.iter().any(|p| self.landed.contains(p));
                let laid = self.laid.contains(&ends);
                let due = ends.iter().all(takes) && printed;
                // Too few tracks left for it, and its end was skipped.
                let lacks = self.items["item5"] < cost + 1;
                assert!(laid == due || due && lacks, "{case}: to {to:?} {laid}");
                spent += if laid { cost } else { 0 };
            }
            assert_eq!(
                (had - self.items["item5"], self.dropped),
                (spent, 0),
                "{case}"
            );
        }
    }

    impl CannonWorld for Fake {
        fn blueprint(&mut self) -> Blueprint {
            self.blueprint.clone()
        }
        fn output_empty(&mut self) -> bool {
            self.output == 0
        }
        fn finish_blueprint(&mut self) {
            self.blueprint = Blueprint::Empty;
            self.output += 1;
        }
        fn wake_water(&mut self, pos: [i32; 3]) {
            self.woken.push(pos);
        }
        fn expire_blueprint(&mut self) {
            self.blueprint = Blueprint::Empty;
            self.output = 1;
        }
        fn own_gunpowder(&mut self) -> bool {
            let had = self.gunpowder > 0;
            self.gunpowder = self.gunpowder.saturating_sub(1);
            had
        }
        fn external_gunpowder(&mut self) -> bool {
            let had = self.external > 0;
            self.external = self.external.saturating_sub(1);
            had
        }
        fn creative_crate(&mut self) -> bool {
            self.crate_beside
        }
        fn turn(&mut self, owner: &str) -> bool {
            self.charged.push(owner.to_owned());
            !self.busy
        }
        fn book_input(&mut self) -> bool {
            self.book
        }
        fn write_checklist(&mut self, _: &Checklist) {
            self.written += 1;
        }
        fn load(&mut self, d: &SchematicData) -> Loaded {
            self.loads += 1;
            let mut structure = self.structure.clone();
            let mut anchor = d.anchor.unwrap();
            let mut errored = None;
            if let Some(repeat) = &self.repeat {
                let turn = (d.mirror, d.rotation);
                let (cells, limits) = (&mut Default::default(), &Limits::UPLOAD);
                match lay(&mut structure, cells, repeat, anchor, turn, limits) {
                    Ok(laid) => anchor = laid.anchor,
                    Err(refused) => (structure, errored) = (Structure::default(), Some(refused)),
                }
            }
            let mut printer = Printer::load(&structure, anchor, d.rotation, d.mirror);
            printer.curves = self.curves.clone();
            Loaded {
                errored,
                entities: self.entities.clone(),
                printer,
                entries: self.entries.clone(),
                air: air(),
            }
        }
        fn price(&mut self, printer: &mut Printer, rel: [i32; 3], _: &Entry) {
            self.priced.push(rel);
            printer.required.insert(rel, self.price.clone());
            let data = Nbt::Int(self.priced.len() as i32);
            printer.data.insert(rel, Packed::new(&data));
        }
        fn loaded(&mut self, pos: [i32; 3]) -> bool {
            self.far != Some(pos)
        }
        fn spot(&mut self, pos: [i32; 3]) -> Spot {
            let state = self.blocks.get(&pos).copied().unwrap_or(0);
            Spot {
                state,
                conductor: self.solid && state != 0,
                ..Default::default()
            }
        }
        fn same_block(&mut self, a: u32, b: u32) -> bool {
            a % TURNED == b % TURNED
        }
        fn takes_curve(&mut self, state: u32, _: Vec3) -> bool {
            self.tracks.contains(&state)
        }
        fn has_curve(&mut self, c: &Saved) -> bool {
            self.laid.contains(&[c.from.min(c.to), c.from.max(c.to)])
        }
        fn grab(&mut self, item: &str, count: u32, simulate: bool) -> bool {
            self.asked += 1;
            let have = self.items.get(item).copied().unwrap_or(0);
            if have < count {
                return false;
            }
            if !simulate {
                self.items.insert(item.to_owned(), have - count);
            }
            true
        }
        fn grab_damage(&mut self, item: &str, simulate: bool) -> bool {
            self.grab(item, 1, simulate)
        }
        fn place_entity(&mut self, entity: &PlacedEntity) {
            self.placed_entities.push(entity.clone());
        }
        fn place(&mut self, pos: [i32; 3], state: u32) {
            self.blocks.insert(pos, state);
        }
        fn place_data(
            &mut self,
            pos: [i32; 3],
            state: u32,
            stack: Option<(&str, u32)>,
            data: Option<&Packed>,
        ) {
            self.landed_stack = stack.map(|(item, count)| (item.to_owned(), count));
            let old = self.blocks.get(&pos).copied().unwrap_or(0);
            if !self.same_block(old, state) {
                let had = self.laid.len();
                self.laid.retain(|ends| !ends.contains(&pos));
                self.dropped += (had - self.laid.len()) as u32;
            }
            self.place(pos, state);
            self.landed.push(pos);
            self.join(pos, data);
        }
        fn fired(&mut self, now: u64) {
            self.fired.push(now);
        }
    }

    fn deployed() -> Blueprint {
        Blueprint::Item(Some(SchematicData {
            deployed: Some(true),
            anchor: Some([10, 0, 0]),
            ..SchematicData::written("a.nbt", "Alex", [3, 1, 1])
        }))
    }

    fn loaded(f: &mut Fake) -> Loaded {
        let Blueprint::Item(Some(data)) = deployed() else {
            unreachable!()
        };
        f.load(&data)
    }

    fn fake(blocks: usize) -> Fake {
        let s = structure(
            [blocks as i32, 1, 1],
            &(0..blocks)
                .map(|x| ([x as i32, 0, 0], 0))
                .collect::<Vec<_>>(),
            1,
        );
        Fake {
            woken: Vec::new(),
            blueprint: deployed(),
            output: 0,
            gunpowder: 1,
            external: 0,
            items: HashMap::from([("item5".to_owned(), 64)]),
            blocks: HashMap::new(),
            landed_stack: None,
            busy: false,
            book: false,
            written: 0,
            charged: Vec::new(),
            asked: 0,
            structure: s,
            repeat: None,
            entries: vec![entry(5, false)],
            entities: Vec::new(),
            placed_entities: Vec::new(),
            priced: Vec::new(),
            price: Requirement::Invalid,
            loads: 0,
            fired: Vec::new(),
            now: 0,
            crate_beside: false,
            solid: false,
            far: None,
            curves: HashMap::new(),
            tracks: Vec::new(),
            landed: Vec::new(),
            laid: HashSet::new(),
            dropped: 0,
        }
    }

    /// Ticks the cannon only when it asks to be, from `from` to `to`.
    fn run(c: &mut Cannon, f: &mut Fake, from: u64, to: u64) -> u32 {
        let mut ticks = 0;
        let mut next = Some(from);
        while let Some(t) = next {
            if t > to {
                break;
            }
            f.now = t;
            c.tick(t, f);
            ticks += 1;
            next = c.next_wake(t);
        }
        ticks
    }

    #[test]
    fn a_print_that_clears_lets_the_water_round_it_flow() {
        for (mode, woken) in [(REPLACE_SOLID, 0), (REPLACE_EMPTY, 5 * 3 * 3 - 3)] {
            let mut f = fake(3);
            let mut c = Cannon::new([0, 0, 0], Options::default());
            c.options.replace_mode = mode;
            c.tick(1, &mut f);
            c.configure(2, Configure::Play);
            run(&mut c, &mut f, 2, 200);
            assert_eq!(c.status, Status::Finished);
            f.woken.sort_unstable();
            f.woken.dedup();
            assert_eq!(f.woken.len(), woken);
            assert!(
                !f.woken
                    .iter()
                    .any(|p| (10..13).contains(&p[0]) && p[1..] == [0, 0])
            );
        }
    }

    #[test]
    fn a_cannon_prints_one_block_per_delay_and_counts_its_gunpowder() {
        let mut f = fake(3);
        let mut c = Cannon::new([0, 0, 0], Options::default());
        // The schematic goes in: loaded, paused and ready, the gunpowder burnt into fuel.
        c.slots_changed(1);
        c.tick(1, &mut f);
        assert_eq!(
            (c.state, c.status, c.blocks_to_place),
            (State::Paused, Status::Ready, 3)
        );
        assert_eq!((c.fuel, f.gunpowder), (400, 0));
        assert_eq!(c.next_wake(1), None, "a ready cannon sleeps");
        // Play: a shot every delay + 1 ticks (the cooldown counts 10 ticks down first).
        c.configure(5, Configure::Play);
        let ticks = run(&mut c, &mut f, 5, 100);
        assert_eq!(f.fired, vec![5, 16, 27]);
        assert_eq!((c.state, c.status), (State::Stopped, Status::Finished));
        assert_eq!(c.fuel, 400 - 3);
        assert_eq!(f.items["item5"], 61);
        assert_eq!((f.blueprint.clone(), f.output), (Blueprint::Empty, 1));
        // Each block lands max(10, 4 * sqrt(distance)) + 1 ticks after it was fired.
        assert_eq!(f.blocks.len(), 3);
        assert_eq!(flight_ticks([0, 0, 0], [10, 0, 0]), 12);
        // Woken only to shoot, to land a block and to finish: far fewer than the 96 ticks.
        assert!(ticks <= 10, "{ticks} ticks");
        assert_eq!(c.next_wake(100), None, "idle again");
    }

    #[test]
    fn a_shot_keeps_its_first_required_stack_until_landing() {
        let mut f = fake(1);
        let first = ("slab_item".to_owned(), 2);
        f.entries[0].requirement = Requirement::Items(vec![first.clone(), ("item5".to_owned(), 1)]);
        f.items.insert(first.0.clone(), first.1);
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        c.configure(2, Configure::Play);
        c.tick(2, &mut f);
        assert_eq!(c.flying[0].stack.as_ref(), Some(&first));
        assert_eq!(f.items[&first.0], 0);
        assert_eq!(f.landed_stack, None);
        let land_at = c.flying[0].land_at;
        c.tick(land_at, &mut f);
        assert_eq!(f.landed_stack, Some(first));
        assert_eq!(f.blocks.get(&[10, 0, 0]), Some(&5));
    }

    /// `getCurrentRequirement` from the block entity: a track and its curve's tracks, all or none.
    #[test]
    fn a_block_whose_data_sets_its_cost_is_paid_whole() {
        let shoot = |have: u32| {
            let mut f = fake(1);
            f.items = HashMap::from([("item5".to_owned(), have)]);
            let mut c = Cannon::new([0, 0, 0], Options::default());
            c.tick(1, &mut f);
            let cost = Requirement::Items(vec![("item5".to_owned(), 13)]);
            c.loaded
                .as_mut()
                .unwrap()
                .printer
                .required
                .insert([0; 3], cost);
            c.update_checklist(&mut f);
            c.configure(2, Configure::Play);
            c.tick(2, &mut f);
            (c, f)
        };
        let (c, f) = shoot(13);
        assert_eq!(c.checklist.required["item5"], 13);
        assert_eq!(f.items["item5"], 0);
        assert_eq!(c.flying[0].stack, Some(("item5".to_owned(), 13)));
        let (c, f) = shoot(12);
        assert_eq!(missing(&c), Some("item5"));
        assert_eq!(f.items["item5"], 12);
        assert!(c.flying.is_empty());
    }

    #[test]
    fn a_banner_costs_the_components_its_block_entity_has() {
        let text = |s: &str| Nbt::String(s.into());
        let creeper = Nbt::List(vec![Nbt::compound([("pattern", text("creeper"))])]);
        let data = Nbt::compound([
            ("patterns", creeper.clone()),
            ("CustomName", text("Flag")),
            (
                "components",
                Nbt::compound([
                    ("rarity", text("rare")),
                    ("banner_patterns", text("not its own")),
                    ("!minecraft:lore", Nbt::compound(Vec::<(&str, Nbt)>::new())),
                ]),
            ),
        ]);
        let flag = [
            ("minecraft:banner_patterns", creeper),
            ("minecraft:custom_name", text("Flag")),
            ("minecraft:rarity", text("rare")),
        ];
        let white = "minecraft:white_banner";
        assert_eq!(banner_stack(white, Some(&data)), saved(white, 1, &flag));
        let plain = saved(white, 1, &[]);
        assert_eq!(banner_stack(white, None), plain);
        let empty = Nbt::compound([
            ("patterns", Nbt::List(Vec::new())),
            (
                "components",
                Nbt::compound([("custom_name", text("not its own"))]),
            ),
        ]);
        assert_eq!(banner_stack(white, Some(&empty)), plain);
    }

    #[test]
    fn a_block_costing_a_stack_is_counted_named_and_launched_with_it() {
        let shoot = |have: u32| {
            let mut f = fake(1);
            f.items = HashMap::from([("item5".to_owned(), have)]);
            let mut c = Cannon::new([0, 0, 0], Options::default());
            c.tick(1, &mut f);
            let cost = Held {
                like: Like::Exact(Packed::new(&saved("item5", 1, &[]))),
                ..Held::any("item5", 1)
            };
            let loaded = c.loaded.as_mut().unwrap();
            let cost = Requirement::Stacks(vec![cost]);
            loaded.printer.required.insert([0; 3], cost);
            c.update_checklist(&mut f);
            assert_eq!((c.blocks_to_place, c.checklist.required["item5"]), (1, 1));
            c.configure(2, Configure::Play);
            c.tick(2, &mut f);
            (c, f)
        };
        let (c, f) = shoot(1);
        assert_eq!(f.items["item5"], 0);
        assert_eq!(c.flying[0].stack, Some(("item5".to_owned(), 1)));
        let (c, _) = shoot(0);
        assert!(c.flying.is_empty());
        assert!(c.missing.unwrap().stack().is_some());
    }

    /// `markAllBlockRequirements`: every price that is neither empty nor invalid is counted, a
    /// tool's uses too.
    #[test]
    fn a_block_wearing_down_a_tool_is_counted_on_the_checklist() {
        let mut f = fake(4);
        f.items = HashMap::from([("tool".to_owned(), 5)]);
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        let printer = &mut c.loaded.as_mut().unwrap().printer;
        for (x, cost) in [
            Requirement::Damage("tool".into()),
            Requirement::Damage("tool".into()),
            Requirement::Empty,
            Requirement::Invalid,
        ]
        .into_iter()
        .enumerate()
        {
            printer.required.insert([x as i32, 0, 0], cost);
        }
        c.update_checklist(&mut f);
        assert_eq!(c.blocks_to_place, 2);
        assert_eq!(c.checklist.damage_required["tool"], 2);
        assert!(c.checklist.required.is_empty());
        let (missing, done) = c.checklist.entries(str::to_owned, |_| 1);
        assert_eq!(missing, vec![("tool".to_owned(), 2)]);
        assert_eq!(done, Vec::new());
        c.configure(2, Configure::Play);
        run(&mut c, &mut f, 2, 200);
        assert_eq!(f.items["tool"], 3);
        assert_eq!(f.blocks.len(), 3);
    }

    /// `shouldIgnoreBlockState` asks each block: a cell's own price decides over its entry's.
    #[test]
    fn a_cell_priced_on_its_own_is_ignored_as_its_price_decides() {
        let mut f = fake(2);
        f.entries = vec![Entry {
            ignore: true,
            ..entry(5, false)
        }];
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        c.update_checklist(&mut f);
        assert_eq!(c.blocks_to_place, 0);
        let printer = &mut c.loaded.as_mut().unwrap().printer;
        printer.ignored.insert([0, 0, 0], false);
        printer.ignored.insert([1, 0, 0], true);
        printer.required.insert([0, 0, 0], Requirement::Empty);
        c.update_checklist(&mut f);
        // A free block is placed but not counted, as Create's checklist leaves it out.
        assert_eq!(c.blocks_to_place, 0);
        c.configure(2, Configure::Play);
        run(&mut c, &mut f, 2, 200);
        assert_eq!(f.blocks.get(&[10, 0, 0]), Some(&5));
        assert_eq!(f.blocks.get(&[11, 0, 0]), None);
        assert_eq!(f.items["item5"], 64);
    }

    #[test]
    fn a_block_is_ignored_at_its_price_as_create_asks_it() {
        let upper = BTreeMap::from([("half".to_owned(), "upper".to_owned())]);
        let lower = BTreeMap::from([("half".to_owned(), "lower".to_owned())]);
        let iron = Requirement::Items(vec![("iron".into(), 3)]);
        assert!(ignored("mymod:door", &upper, &iron));
        assert!(ignored(
            "mymod:door",
            &upper,
            &Requirement::Damage("tool".into())
        ));
        assert!(!ignored("mymod:door", &upper, &Requirement::Empty));
        assert!(!ignored("mymod:door", &upper, &Requirement::Invalid));
        assert!(!ignored("mymod:door", &lower, &iron));
        let void = crate::schematic::STRUCTURE_VOID;
        assert!(ignored(void, &BTreeMap::new(), &Requirement::Invalid));
    }

    /// A file may hold thousands of banners, each with its own components.
    #[test]
    fn a_block_costing_its_own_stack_is_priced_once_when_it_is_about_to_be_printed() {
        let own = Entry {
            own_stack: true,
            safe_nbt: true,
            ..entry(5, false)
        };
        let mut f = fake(3);
        f.entries = vec![own];
        f.items.clear();
        f.blocks.insert([10, 0, 0], 5);
        f.price = Requirement::Stacks(vec![Held {
            like: Like::Exact(Packed::new(&saved("item5", 1, &[]))),
            ..Held::any("item5", 1)
        }]);
        let mut c = Cannon::new([0, 0, 0], Options::default());
        run(&mut c, &mut f, 1, 5);
        assert_eq!((c.blocks_to_place, c.checklist.required["item5"]), (2, 2));
        assert_eq!(f.priced, Vec::<[i32; 3]>::new());
        c.configure(6, Configure::Play);
        run(&mut c, &mut f, 6, 60);
        assert_eq!(c.status, Status::MissingBlock);
        assert_eq!(f.priced, [[1, 0, 0]]);
        f.items.insert("item5".to_owned(), 2);
        c.tick(80, &mut f);
        assert_eq!(c.flying[0].data, Some(Packed::new(&Nbt::Int(1))));
        run(&mut c, &mut f, 81, 400);
        assert_eq!((c.status, f.items["item5"]), (Status::Finished, 0));
        assert_eq!(f.priced, [[1, 0, 0], [2, 0, 0]]);

        let mut f = fake(1);
        f.entries = vec![Entry {
            own_stack: true,
            ..entry(5, false)
        }];
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        c.configure(2, Configure::Play);
        run(&mut c, &mut f, 2, 60);
        assert_eq!((c.status, f.fired.len()), (Status::Finished, 0));
    }

    #[test]
    fn a_print_takes_what_its_block_holds_or_leaves_it_out() {
        let shoot = |gems: u32, held: &str| {
            let mut f = fake(1);
            f.structure.blocks[0].nbt = Some(Nbt::Byte(1));
            f.entries[0].safe_nbt = true;
            f.items = HashMap::from([("item5".to_owned(), 1), ("gem".to_owned(), gems)]);
            let mut c = Cannon::new([0, 0, 0], Options::default());
            c.tick(1, &mut f);
            let held = Held {
                item: held.to_owned(),
                count: 2,
                like: Like::Item,
            };
            let loaded = c.loaded.as_mut().unwrap();
            loaded.printer.held.insert([0; 3], vec![held]);
            c.update_checklist(&mut f);
            c.configure(2, Configure::Play);
            c.tick(2, &mut f);
            (c, f)
        };
        let (c, f) = shoot(2, "gem");
        assert_eq!(c.checklist.required["gem"], 2);
        assert_eq!((f.items["item5"], f.items["gem"]), (0, 0));
        assert!(c.flying[0].data.is_some());
        let (c, f) = shoot(1, "gem");
        assert_eq!(missing(&c), Some("gem"));
        assert_eq!((f.items["item5"], f.items["gem"]), (1, 1));
        assert!(c.flying.is_empty());
    }

    #[test]
    fn a_print_takes_everything_its_block_holds_or_none_of_it() {
        let shoot = |coal: u32| {
            let mut f = fake(1);
            f.structure.blocks[0].nbt = Some(Nbt::Byte(1));
            f.entries[0].safe_nbt = true;
            f.items = HashMap::from([("item5", 1), ("gem", 2), ("coal", coal)])
                .into_iter()
                .map(|(id, n)| (id.to_owned(), n))
                .collect();
            let mut c = Cannon::new([0, 0, 0], Options::default());
            c.tick(1, &mut f);
            let held = [("gem", 2), ("coal", 1)].map(|(item, count)| Held {
                item: item.to_owned(),
                count,
                like: Like::Item,
            });
            let loaded = c.loaded.as_mut().unwrap();
            loaded.printer.held.insert([0; 3], held.to_vec());
            c.update_checklist(&mut f);
            assert_eq!(
                (c.checklist.required["gem"], c.checklist.required["coal"]),
                (2, 1)
            );
            c.configure(2, Configure::Play);
            c.tick(2, &mut f);
            (c.flying.len(), f.items["gem"], f.items["coal"])
        };
        assert_eq!(shoot(1), (1, 0, 0));
        assert_eq!(shoot(0), (0, 2, 0));
    }

    #[test]
    fn one_absent_held_item_is_looked_for_a_tick() {
        let mut f = fake(5);
        f.items = HashMap::from([("item5".to_owned(), 9)]);
        let options = Options {
            skip_missing: true,
            ..Options::default()
        };
        let mut c = Cannon::new([0, 0, 0], options);
        c.tick(1, &mut f);
        let printer = &mut c.loaded.as_mut().unwrap().printer;
        for x in 0..5 {
            let held = Held {
                item: "gem".to_owned(),
                count: 1,
                like: Like::Item,
            };
            printer.held.insert([x, 0, 0], vec![held]);
        }
        c.configure(2, Configure::Play);
        let mut targets = Vec::new();
        for now in 2..5 {
            c.tick(now, &mut f);
            assert_eq!(
                (c.status, c.next_wake(now)),
                (Status::Skipping, Some(now + 1))
            );
            targets.push(c.loaded.as_ref().unwrap().printer.current[0]);
        }
        assert_eq!(targets, [0, 1, 2]);
    }

    #[test]
    fn a_cannon_waits_for_its_turn_to_load_and_to_check_materials() {
        let mut f = fake(1);
        f.busy = true;
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        assert!(c.loaded.is_none() && f.blueprint != Blueprint::Empty);
        assert_eq!(c.next_wake(1), Some(2));
        f.busy = false;
        c.tick(2, &mut f);
        assert_eq!(c.status, Status::Ready);
        (f.busy, f.book) = (true, true);
        for now in 3..40 {
            c.tick(now, &mut f);
            assert_eq!(c.next_wake(now), Some(now + 1));
        }
        assert_eq!(f.written, 0);
        f.busy = false;
        c.tick(40, &mut f);
        assert_eq!(f.written, 1);
    }

    #[test]
    fn a_cannon_refused_a_turn_after_a_failed_load_keeps_asking() {
        let mut f = fake(1);
        f.blueprint = Blueprint::Item(None);
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        assert_eq!((c.init_failed, c.next_wake(1)), (true, None));
        (f.blueprint, f.busy) = (deployed(), true);
        c.configure(2, Configure::Play);
        c.tick(2, &mut f);
        assert_eq!(c.next_wake(2), Some(3));
        f.busy = false;
        c.tick(3, &mut f);
        assert!(c.loaded.is_some());
    }

    #[test]
    fn a_checklist_is_charged_to_the_owner_of_the_loaded_schematic() {
        let mut f = fake(1);
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        let data = SchematicData::written("b.nbt", "Steve", [1; 3]);
        (f.blueprint, f.book) = (Blueprint::Item(Some(data)), true);
        for now in 2..40 {
            c.tick(now, &mut f);
        }
        assert_eq!((f.written > 0, f.charged), (true, vec!["Alex".into(); 2]));
    }

    #[test]
    fn a_cannon_skipping_asks_once_a_tick_for_what_is_missing() {
        let mut f = fake(900);
        f.entries = vec![entry(5, false), entry(6, false), entry(7, false)];
        f.entries[1].requirement = Requirement::Items(vec![("gem".into(), 2)]);
        f.entries[2].requirement = Requirement::Items(vec![("gem".into(), 1)]);
        for (x, b) in f.structure.blocks.iter_mut().enumerate() {
            b.state = match x {
                898 => 2,
                899 => 0,
                _ => 1,
            };
        }
        f.items = HashMap::from([("gem".to_owned(), 1), ("item5".to_owned(), 1)]);
        let options = Options {
            skip_missing: true,
            ..Options::default()
        };
        let mut c = Cannon::new([0, 0, 0], options);
        c.tick(1, &mut f);
        c.configure(2, Configure::Play);
        f.asked = 0;
        c.tick(2, &mut f);
        // Two gems are refused once; one is there, and taken.
        assert_eq!((f.asked, f.items["gem"]), (3, 0));
        assert_eq!(c.flying[0].target, [10 + 898, 0, 0]);
        for now in 3..20 {
            c.tick(now, &mut f);
        }
        assert_eq!(f.items["item5"], 0);
    }

    /// `DeployerMovementBehaviour.activateAsSchematicPrinter`.
    #[test]
    fn a_riding_deployer_prints_the_block_its_schematic_has_where_it_is() {
        let mut f = fake(3);
        f.entries[0].safe_nbt = true;
        let gem = Held::any("gem", 2);
        let holds = Packed::new(&Nbt::Int(1));
        let load = |f: &mut Fake| {
            let mut l = loaded(f);
            l.printer.held.insert([1, 0, 0], vec![gem.clone()]);
            l.printer.data.insert([1, 0, 0], holds.clone());
            l
        };
        let l = load(&mut f);
        let alone = |l: &Loaded, x| l.piece([x, 0, 0], |_, _| false);
        let plain = Piece {
            state: 5,
            takes: vec![Held::any("item5", 1)],
            stack: Some(("item5".to_owned(), 1)),
            data: None,
            other: None,
        };
        assert_eq!(alone(&l, 10), Some(plain.clone()));
        let filled = Piece {
            takes: vec![Held::any("item5", 1), gem.clone()],
            data: Some(holds.clone()),
            ..plain.clone()
        };
        assert_eq!(alone(&l, 11), Some(filled));
        for outside in [[9, 0, 0], [13, 0, 0], [10, 1, 0], [10, 0, -1]] {
            assert_eq!(l.piece(outside, |_, _| false), None);
        }
        // More than a stack is taken by stacks; what can't be paid for, a belt and the half
        // another block places are left.
        let many = |n| Requirement::Items(vec![("item5".to_owned(), n)]);
        for (requirement, takes) in [
            (many(100), Some(vec![64, 36])),
            (Requirement::Empty, None),
            (Requirement::Invalid, None),
        ] {
            f.entries[0].requirement = requirement;
            let piece = alone(&load(&mut f), 10);
            let counts = piece.map(|p| p.takes.iter().map(|h| h.count).collect::<Vec<_>>());
            assert_eq!(counts, takes);
        }
        f.entries[0].requirement = many(1);
        f.entries[0].ignore = true;
        assert_eq!(alone(&load(&mut f), 10), None);
        f.entries[0].ignore = false;
        f.entries[0].belt = Some(BeltPiece {
            facing: [1, 0, 0],
            slope: BeltSlope::Horizontal,
            part: BeltPart::Start,
            shaft: 9,
        });
        assert_eq!(alone(&load(&mut f), 10), None);
    }

    #[test]
    fn a_riding_deployer_is_charged_for_the_curves_it_lays_alone() {
        let mut f = fake_curves(0);
        let l = loaded(&mut f);
        for (there, cost, laid) in [(vec![], 1, 0), (vec![11], 8, 1), (vec![11, 12], 20, 2)] {
            let joins = |_: &Entry, c: &Saved| there.contains(&c.to[0]);
            let piece = l.piece([10, 0, 0], joins).unwrap();
            assert_eq!(piece.takes, [Held::any("item5", cost)]);
            let list = piece.data.map(|d| d.unpack());
            let list = list.as_ref().and_then(|d| d.get(CONNECTIONS)).cloned();
            let list = list.map_or(0, |l| match l {
                Nbt::List(l) => l.len(),
                other => panic!("{other:?}"),
            });
            assert_eq!(list, laid);
        }
    }

    #[test]
    fn a_checklist_holds_any_amounts_a_file_names() {
        let mut c = Checklist::default();
        for _ in 0..3 {
            c.require(&Requirement::Items(vec![("gem".into(), i32::MAX as u32)]));
        }
        assert_eq!(c.required["gem"], u32::MAX);
    }

    #[test]
    fn one_item_never_pays_for_a_block_and_the_same_item_in_it() {
        let mut f = fake(1);
        f.structure.blocks[0].nbt = Some(Nbt::Byte(1));
        f.entries[0].safe_nbt = true;
        f.items = HashMap::from([("item5".to_owned(), 1)]);
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        let held = Held {
            item: "item5".to_owned(),
            count: 1,
            like: Like::Item,
        };
        let loaded = c.loaded.as_mut().unwrap();
        loaded.printer.held.insert([0; 3], vec![held]);
        c.configure(2, Configure::Play);
        c.tick(2, &mut f);
        assert_eq!(f.items["item5"], 0);
        assert_eq!(c.flying[0].data, None);
    }

    #[test]
    fn a_glue_box_from_a_file_is_cropped_to_the_print_before_it_is_placed() {
        let doubles = |v: [f64; 3]| Nbt::List(v.iter().map(|d| Nbt::Double(d.to_bits())).collect());
        let huge = |pos: [f64; 3], to: [f64; 3], rotation| PlacedEntity {
            nbt: Packed::new(&Nbt::compound([
                ("id", Nbt::String(SUPER_GLUE.into())),
                ("From", doubles([-to[0]; 3])),
                ("To", doubles(to)),
            ])),
            pos,
            block_pos: [0; 3],
            rotation,
            mirror: Mirror::None,
        };
        let (min, max) = ([10, 64, 20], [13, 65, 22]);
        // Reaching far past the print on every side: it fills the print and no more.
        let big = huge([11.0, 64.0, 21.0], [1.0e12; 3], Rotation::None);
        assert_eq!(big.glue_within(min, max), Some(Glue::span(min, max)));
        let kept = big.glue_cropped(min, max).unwrap();
        assert_eq!(kept.glue(), Some(Glue::span(min, max)));
        // Far off, or past what an `i32` holds, or not a number: nothing of it is in the print.
        for pos in [
            [-1.0e300, 64.0, 21.0],
            [1.0e300, 1.0e300, 1.0e300],
            [f64::MIN, f64::MIN, f64::MIN],
            [f64::NAN, 64.0, 21.0],
        ] {
            let far = huge(pos, [1.0, 0.5, 0.5], Rotation::Clockwise90);
            assert_eq!(far.glue_within(min, max), None);
            assert_eq!(far.glue_cropped(min, max), None);
            // Not even a huge box that reaches the print, and no cast overflows.
            let _ = huge(pos, [1.0e300; 3], Rotation::None).glue_within(min, max);
        }
        // A box that reaches only one block of the print is not glue.
        let edge = huge([9.0, 64.0, 21.0], [1.0, 0.5, 0.5], Rotation::None);
        assert_eq!(edge.glue_within(min, max), None);
        // An honest box, turned a quarter, is the same after its crop.
        let honest = glue_entity([11.0, 64.0, 20.5], Rotation::Clockwise90);
        let whole = honest.glue().unwrap();
        assert_eq!(
            honest.glue_cropped(whole.min, whole.max).unwrap().glue(),
            Some(whole)
        );
    }

    #[test]
    fn a_cannon_wears_a_super_glue_down_for_each_glue_box_it_launches() {
        let mut f = fake(2);
        let glue = glue_entity([11.0, 0.0, 0.5], Rotation::None);
        f.structure.entities.push(crate::schematic::EntityInfo {
            pos: [1.0, 0.0, 0.5],
            block_pos: [1, 0, 0],
            nbt: glue.nbt.unpack(),
        });
        f.entities.push((
            Requirement::Damage("create:super_glue".into()),
            glue.clone(),
        ));
        f.items.insert("create:super_glue".into(), 5);
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        assert_eq!(
            c.checklist.damage_required,
            BTreeMap::from([("create:super_glue".to_owned(), 1)])
        );
        c.configure(2, Configure::Play);
        run(&mut c, &mut f, 2, 200);
        assert_eq!((c.state, c.status), (State::Stopped, Status::Finished));
        assert_eq!(f.items["create:super_glue"], 4);
        assert_eq!(f.placed_entities, vec![glue]);
    }

    #[test]
    fn a_cannon_without_a_super_glue_waits_on_its_glue_box() {
        let mut f = fake(1);
        let glue = glue_entity([10.0, 0.0, 0.5], Rotation::None);
        f.structure.entities.push(crate::schematic::EntityInfo {
            pos: [0.0, 0.0, 0.5],
            block_pos: [0, 0, 0],
            nbt: glue.nbt.unpack(),
        });
        f.entities
            .push((Requirement::Damage("create:super_glue".into()), glue));
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        c.configure(2, Configure::Play);
        run(&mut c, &mut f, 2, 200);
        assert_eq!(
            (c.state, c.status, missing(&c)),
            (
                State::Paused,
                Status::MissingBlock,
                Some("create:super_glue")
            )
        );
        assert!(f.placed_entities.is_empty());
    }

    fn saved(id: &str, count: i32, components: &[(&str, Nbt)]) -> Nbt {
        let mut stack = vec![("id", Nbt::String(id.into())), ("count", Nbt::Int(count))];
        if !components.is_empty() {
            stack.push(("components", Nbt::compound(components.iter().cloned())));
        }
        Nbt::compound(stack)
    }

    /// The game's reading of a stack, where `made:up` is no item.
    fn read(nbt: &Nbt) -> Option<ReadStack> {
        let item = nbt.get("id")?.text()?.to_owned();
        (item != "made:up").then_some(ReadStack {
            item,
            count: nbt.get("count")?.int()? as u32,
            nbt: nbt.clone(),
        })
    }

    fn charged(nbt: &mut Nbt) -> Vec<(String, u32)> {
        match entity_requirement(nbt, read) {
            Requirement::Stacks(stacks) => stacks.into_iter().map(|h| (h.item, h.count)).collect(),
            other => panic!("{other:?}"),
        }
    }

    fn stand(fields: &[(&str, Nbt)]) -> Nbt {
        let id = ("id", Nbt::String("minecraft:armor_stand".into()));
        Nbt::compound([id].into_iter().chain(fields.iter().cloned()))
    }

    #[test]
    fn a_printed_stand_holds_only_the_stacks_charged() {
        let inside = Nbt::List(vec![saved("minecraft:netherite_block", 64, &[])]);
        let worn = [
            ("minecraft:damage", Nbt::Int(5)),
            (
                "minecraft:enchantments",
                Nbt::compound([("a", Nbt::Int(1))]),
            ),
        ];
        let boxed = [("minecraft:container", inside)];
        let mut nbt = stand(&[(
            "equipment",
            Nbt::compound([
                ("mainhand", saved("diamond_block", 64, &[])),
                ("offhand", saved("shulker_box", 1, &boxed)),
                ("head", saved("helmet", 1, &worn)),
                ("chest", saved("made:up", 64, &[])),
                ("legs", saved("stick", 100, &[])),
                ("feet", saved("minecraft:air", 1, &[])),
                ("body", saved("diamond", 64, &[])),
                ("pocket", saved("diamond", 64, &[])),
            ]),
        )]);
        let Requirement::Stacks(stacks) = entity_requirement(&mut nbt, read) else {
            panic!("not printed")
        };
        let stacks: Vec<_> = (stacks.iter())
            .map(|h| (h.item.as_str(), h.count, h.like != Like::Item))
            .collect();
        assert_eq!(
            stacks,
            [
                ("minecraft:armor_stand", 1, false),
                ("diamond_block", 64, true),
                ("shulker_box", 1, true),
                ("helmet", 1, true),
            ]
        );
        let kept = Nbt::compound([
            ("mainhand", saved("diamond_block", 64, &[])),
            ("offhand", saved("shulker_box", 1, &[])),
            ("head", saved("helmet", 1, &worn)),
        ]);
        assert_eq!(nbt, stand(&[("equipment", kept)]));
    }

    #[test]
    fn a_stand_saved_by_java_create_keeps_its_items_in_their_slots() {
        let none = Nbt::compound([]);
        let armor = vec![none.clone(), none.clone(), none, saved("helmet", 1, &[])];
        let more = vec![
            saved("sword", 1, &[]),
            saved("shield", 1, &[]),
            saved("gem", 9, &[]),
        ];
        let mut nbt = stand(&[
            ("ArmorItems", Nbt::List(armor)),
            ("HandItems", Nbt::List(more)),
        ]);
        assert_eq!(charged(&mut nbt).len(), 4);
        let kept = Nbt::compound([
            ("head", saved("helmet", 1, &[])),
            ("mainhand", saved("sword", 1, &[])),
            ("offhand", saved("shield", 1, &[])),
        ]);
        assert_eq!(nbt, stand(&[("equipment", kept)]));
    }

    #[test]
    fn a_printed_frame_holds_one_of_its_item_and_other_entities_are_not_printed() {
        for kind in ["minecraft:item_frame", "minecraft:glow_item_frame"] {
            let frame =
                |item: Nbt| Nbt::compound([("id", Nbt::String(kind.into())), ("Item", item)]);
            let mut nbt = frame(saved("diamond", 64, &[("minecraft:map_id", Nbt::Int(1))]));
            assert_eq!(charged(&mut nbt), [(kind.into(), 1), ("diamond".into(), 1)]);
            assert_eq!(nbt, frame(saved("diamond", 1, &[])));
            let mut nbt = frame(saved("made:up", 1, &[]));
            assert_eq!(charged(&mut nbt), [(kind.into(), 1)]);
            assert_eq!(nbt.get("Item"), None);
        }
        for kind in ["chest_minecart", "oak_chest_boat", "item", "painting"] {
            let mut nbt = Nbt::compound([("id", Nbt::String(format!("minecraft:{kind}")))]);
            assert_eq!(entity_requirement(&mut nbt, read), Requirement::Invalid);
        }
        let kind = crate::blueprint::ENTITY;
        let mut nbt = Nbt::compound([("id", Nbt::String(kind.into()))]);
        assert_eq!(charged(&mut nbt), [(kind.into(), 1)]);
    }

    #[test]
    fn a_stand_takes_whole_stacks_and_one_changed_stack_never_pays_for_two() {
        let shoot = |components: &[(&str, Nbt)], have: u32, skip_missing: bool| {
            let mut f = fake(1);
            let item = saved("sword", 4, components);
            let both = Nbt::compound([("mainhand", item.clone()), ("offhand", item)]);
            let mut nbt = stand(&[("equipment", both)]);
            let requirement = entity_requirement(&mut nbt, read);
            f.structure.entities.push(crate::schematic::EntityInfo {
                pos: [0.5, 0.0, 0.5],
                block_pos: [0; 3],
                nbt: nbt.clone(),
            });
            let placed = PlacedEntity {
                nbt: Packed::new(&nbt),
                ..glue_entity([10.5, 0.0, 0.5], Rotation::None)
            };
            f.entities.push((requirement, placed));
            f.items.insert("minecraft:armor_stand".into(), 1);
            f.items.insert("sword".into(), have);
            let options = Options {
                skip_missing,
                ..Options::default()
            };
            let mut c = Cannon::new([0, 0, 0], options);
            c.tick(1, &mut f);
            assert_eq!(c.checklist.required["sword"], 8);
            c.configure(2, Configure::Play);
            run(&mut c, &mut f, 2, 200);
            (c.status, f.placed_entities.len(), f.items["sword"])
        };
        let named = [("custom_name", Nbt::String("x".into()))];
        assert_eq!(shoot(&named, 7, false), (Status::MissingBlock, 0, 7));
        assert_eq!(shoot(&named, 7, true), (Status::Finished, 0, 7));
        assert_eq!(shoot(&named, 8, false), (Status::Finished, 1, 0));
        assert_eq!(shoot(&[], 3, false), (Status::MissingBlock, 0, 3));
        // Create looks for each plain stack by itself.
        assert_eq!(shoot(&[], 4, false), (Status::Finished, 1, 0));
        assert_eq!(shoot(&[], 8, false), (Status::Finished, 1, 0));
    }

    #[test]
    fn placed_blocks_and_missing_items_skip_or_wait() {
        // The first block is already there: skipped in the same tick, the second fired.
        let mut f = fake(3);
        f.blocks.insert([10, 0, 0], 5);
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        assert_eq!(c.blocks_to_place, 2);
        c.configure(2, Configure::Play);
        c.tick(2, &mut f);
        assert_eq!(f.fired, vec![2]);
        assert_eq!(c.target(), Some([11, 0, 0]));
        // Out of items: without skipping, it waits on the block (paused, missing it).
        f.items.insert("item5".into(), 0);
        run(&mut c, &mut f, 13, 40);
        assert_eq!((c.state, c.status), (State::Paused, Status::MissingBlock));
        assert_eq!(missing(&c), Some("item5"));
        assert_eq!(c.target(), Some([12, 0, 0]));
        assert_eq!(c.next_wake(40), Some(40 + 10 + 1));
        // Items again: printed on the next try.
        f.items.insert("item5".into(), 1);
        run(&mut c, &mut f, 41, 80);
        assert_eq!(c.status, Status::Finished);
        assert_eq!(f.blocks.get(&[12, 0, 0]), Some(&5));
        // Skipping missing blocks: they are passed by.
        let mut f = fake(3);
        f.items.clear();
        let mut c = Cannon::new([0, 0, 0], Options::placed());
        c.tick(1, &mut f);
        c.configure(1, Configure::Play);
        run(&mut c, &mut f, 2, 10);
        assert_eq!(c.status, Status::Finished);
        assert!(f.fired.is_empty() && f.blocks.is_empty());
    }

    #[test]
    fn gunpowder_runs_out_and_comes_back() {
        let mut f = fake(2);
        f.gunpowder = 0;
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        // Loaded, but nothing to burn: no gunpowder.
        assert_eq!(
            (c.state, c.status, c.fuel),
            (State::Paused, Status::NoGunpowder, 0)
        );
        // One from an inventory beside it: ready again (not running, nothing was placed yet).
        f.external = 1;
        run(&mut c, &mut f, 2, 30);
        assert_eq!((c.status, c.fuel, f.external), (Status::Ready, 400, 0));
        // The last shot of a gunpowder: the next is burnt the tick after.
        c.fuel = 1;
        f.gunpowder = 1;
        c.configure(31, Configure::Play);
        c.tick(31, &mut f);
        assert_eq!((c.fuel, f.gunpowder), (0, 1));
        assert_eq!(c.next_wake(31), Some(32));
        c.tick(32, &mut f);
        assert_eq!((c.fuel, f.gunpowder), (400, 0));
        // Fuel above a gunpowder's worth is cut back (`refillFuelIfPossible`).
        c.fuel = 400 + 50;
        c.tick(33, &mut f);
        assert_eq!(c.fuel, 400);
    }

    #[test]
    fn a_paused_cannon_keeps_its_cooldown_and_a_stop_starts_over() {
        let mut f = fake(3);
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        c.configure(1, Configure::Play);
        c.tick(2, &mut f);
        assert_eq!(f.fired, vec![2]);
        // Paused 3 ticks later: 7 of its 10 cooldown ticks are left when it plays again.
        c.tick(3, &mut f);
        c.tick(4, &mut f);
        c.tick(5, &mut f);
        c.configure(5, Configure::Pause);
        assert_eq!(c.cooldown, 7);
        assert_eq!(
            c.next_wake(5),
            Some(15),
            "only its block in flight wakes it"
        );
        c.configure(50, Configure::Play);
        let mut next = Some(50);
        while let Some(t) = next {
            if f.fired.len() == 2 || t > 100 {
                break;
            }
            f.now = t;
            c.tick(t, &mut f);
            next = c.next_wake(t);
        }
        assert_eq!(f.fired, vec![2, 57]);
        // Stopped: the printer resets, then loads the schematic again (paused, ready).
        c.configure(60, Configure::Stop);
        c.tick(60, &mut f);
        assert!(c.loaded.is_none() && c.blocks_placed == 0);
        assert_eq!(c.next_wake(60), Some(61));
        c.tick(61, &mut f);
        assert_eq!((c.state, c.status), (State::Paused, Status::Ready));
        assert_eq!(f.loads, 2);
    }

    #[test]
    fn a_print_started_over_does_not_pay_for_blocks_on_their_way() {
        let mut f = fake(3);
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        c.configure(1, Configure::Play);
        c.tick(2, &mut f);
        assert_eq!((f.fired.len(), c.flying.len()), (1, 1));
        c.configure(3, Configure::Stop);
        c.tick(3, &mut f);
        c.tick(4, &mut f);
        c.configure(5, Configure::Play);
        c.cooldown = 0;
        c.tick(5, &mut f);
        assert_eq!(c.target(), Some([11, 0, 0]), "the first is on its way");
        run(&mut c, &mut f, 6, 100);
        assert_eq!((f.blocks.len(), f.fired.len()), (3, 3));
        assert_eq!(f.items["item5"], 61);
    }

    /// Whatever stands at a curve's ends, however little the chest holds, and stopped or saved at
    /// any tick: every curve that is laid was paid for once, and none that isn't.
    #[test]
    fn a_printed_curve_is_paid_for_once_where_it_is_laid() {
        let standing = [0, 5, TURNED + 5, TURNED_AWAY, OTHER_TRACK, 9];
        for (near, far) in standing.iter().flat_map(|a| standing.map(|b| (*a, b))) {
            for replace_mode in 0..=REPLACE_EMPTY {
                for (skip_missing, had) in [(false, 90), (true, 10), (true, 14)] {
                    for (breaks, reload) in (0..45).flat_map(|t| [(t, false), (t, true)]) {
                        let case = format!(
                            "{near} and {far} standing, mode {replace_mode}, {had} tracks, \
                             broken off at {breaks}, saved {reload}"
                        );
                        let mut f = fake_curves(had);
                        for (x, state) in [(10, near), (12, far)] {
                            if state != 0 {
                                f.blocks.insert([x, 0, 0], state);
                            }
                        }
                        let options = Options {
                            skip_missing,
                            ..mode(replace_mode)
                        };
                        let mut c = Cannon::new([0, 0, 0], options);
                        c.tick(1, &mut f);
                        c.configure(2, Configure::Play);
                        run(&mut c, &mut f, 2, 2 + breaks);
                        if c.status != Status::Finished {
                            let now = 3 + breaks;
                            if reload {
                                c = reloaded(&c, now);
                            } else {
                                c.configure(now, Configure::Stop);
                                c.tick(now, &mut f);
                            }
                            c.tick(now + 1, &mut f);
                            c.configure(now + 1, Configure::Play);
                        }
                        run(&mut c, &mut f, 4 + breaks, 300);
                        assert!(c.flying.is_empty(), "{case}");
                        assert_eq!(c.status, Status::Finished, "{case}");
                        f.check_curves(had, &case);
                    }
                }
            }
        }
    }

    /// Two tracks are printed over standing ones, and the first has laid their curve before the
    /// second lands. Somebody breaks it off and puts a track back: the second doesn't bring it.
    #[test]
    fn a_curve_broken_off_before_its_other_track_lands_is_not_laid_again() {
        let mut broken = 0;
        for at in 0..60 {
            let mut f = fake_curves(90);
            f.blocks
                .extend([10, 11, 12].map(|x| ([x, 0, 0], TURNED + 5)));
            let mut c = played(&mut f, mode(REPLACE_ANY), 2 + at);
            let cost = |f: &Fake| {
                let far = |ends: &[[i32; 3]; 2]| if ends[1][0] == 11 { 7 } else { 12 };
                f.laid.iter().map(far).sum::<u32>()
            };
            let off = cost(&f);
            broken = broken.max(off);
            f.laid.clear();
            run(&mut c, &mut f, 3 + at, 300);
            assert_eq!(c.status, Status::Finished);
            let spent = f.landed.len() as u32 + off + cost(&f);
            assert_eq!((90 - f.items["item5"], f.dropped), (spent, 0), "at {at}");
        }
        assert_eq!(broken, 7 + 12);
    }

    /// #1376: a track of exact stacks and its curve ask for the same tracks.
    #[test]
    fn a_curve_waits_for_the_tracks_its_track_s_own_stacks_leave() {
        for (had, printed) in [(21, false), (22, true)] {
            let mut f = fake_curves(had);
            f.entries[0].requirement = Requirement::Stacks(vec![Held::any("item5", 1)]);
            let c = played(&mut f, Options::default(), 200);
            assert_eq!(c.status == Status::Finished, printed, "{had}");
            assert_eq!(f.laid.len(), if printed { 2 } else { 1 }, "{had}");
        }
    }

    /// A curve waits for its other end's place to be loaded, unless that is printed after it, and
    /// isn't laid to a track outside the print that isn't.
    #[test]
    fn a_printed_curve_waits_for_its_first_end_to_be_loaded() {
        let mut f = fake_curves(90);
        let mut c = played(&mut f, mode(REPLACE_ANY), 14);
        f.far = Some([10, 0, 0]);
        run(&mut c, &mut f, 14, 80);
        assert_eq!(c.status, Status::TargetNotLoaded);
        // The second was shot, and paid the shorter curve, while the first was on its way.
        assert_eq!((f.landed.len(), f.items["item5"]), (2, 81));
        f.far = None;
        run(&mut c, &mut f, 81, 300);
        assert_eq!(c.status, Status::Finished);
        f.check_curves(90, "loaded again");

        let mut f = fake_curves(90);
        let curves = f.curves.get_mut(&[2, 0, 0]).unwrap();
        curves[0].curve.to = [9, 0, 0];
        curves[0].entry = Packed::new(&Nbt::IntArray(vec![9, 0, 0]));
        f.curves.retain(|at, _| *at == [2, 0, 0]);
        f.blocks.insert([9, 0, 0], 5);
        f.far = Some([9, 0, 0]);
        let c = played(&mut f, mode(REPLACE_ANY), 200);
        assert_eq!((c.status, f.items["item5"]), (Status::Finished, 87));
        assert!(f.laid.is_empty());
    }

    /// A curve the world holds, or one on its way with its other track, isn't paid for again.
    #[test]
    fn a_printed_curve_that_is_held_or_coming_is_free() {
        let (near, far) = ([10, 0, 0], [11, 0, 0]);
        // The first track is printed again, in another state, over the curve it holds.
        let mut f = fake_curves(90);
        f.blocks.extend([(near, TURNED + 5), (far, 5)]);
        f.laid.insert([near, far]);
        let c = played(&mut f, mode(REPLACE_ANY), 300);
        assert_eq!(c.status, Status::Finished);
        assert_eq!(f.landed, [near, [12, 0, 0]]);
        assert_eq!((f.items["item5"], f.dropped), (90 - 2 - 12, 0));

        // That track goes while the new one is on its way, and its curve with it.
        let mut f = fake_curves(90);
        f.blocks.extend([(near, TURNED + 5), (far, 5)]);
        f.laid.insert([near, far]);
        let mut c = played(&mut f, mode(REPLACE_ANY), 2);
        assert_eq!((f.items["item5"], c.flying.len()), (90 - 1, 1));
        f.blocks.remove(&near);
        f.laid.clear();
        run(&mut c, &mut f, 3, 300);
        assert_eq!(c.status, Status::Finished);
        assert_eq!(f.laid, HashSet::from([[near, [12, 0, 0]]]));
        assert_eq!(f.items["item5"], 90 - 2 - 12);

        // The first was shot with the curve to a standing track, which is gone before it lands.
        let mut f = fake_curves(90);
        f.blocks.insert(far, 5);
        let mut c = played(&mut f, mode(REPLACE_ANY), 2);
        assert_eq!((f.items["item5"], c.flying.len()), (90 - 1 - 7, 1));
        f.blocks.remove(&far);
        run(&mut c, &mut f, 3, 300);
        assert_eq!(c.status, Status::Finished);
        f.check_curves(90, "gone on the way");
    }

    /// The checklist asks for each curve the print will lay, once.
    #[test]
    fn a_checklist_counts_a_printed_curve_once() {
        for (standing, want) in [
            (None, 3 + 7 + 12),
            // Its near end stands as printed: the others lay both.
            (Some(([10, 0, 0], 5)), 2 + 7 + 12),
            (Some(([12, 0, 0], 5)), 2 + 7 + 12),
            // One that takes no curve stays.
            (Some(([12, 0, 0], TURNED_AWAY)), 2 + 7),
        ] {
            let mut f = fake_curves(90);
            f.solid = true;
            f.blocks.extend(standing);
            let mut c = Cannon::new([0, 0, 0], mode(DONT_REPLACE));
            c.tick(1, &mut f);
            c.update_checklist(&mut f);
            assert_eq!(c.checklist.required["item5"], want, "{standing:?}");
        }
    }

    /// The cannon as a save at `now` gives it back.
    fn reloaded(c: &Cannon, now: u64) -> Cannon {
        Cannon {
            state: c.state,
            status: c.status,
            fuel: c.fuel.max(0),
            blocks_placed: c.blocks_placed,
            blocks_to_place: c.blocks_to_place,
            missing: c.missing.clone(),
            flying: c.flying.clone(),
            place: c.place(),
            only_play: true,
            last: now,
            ..Cannon::new(c.pos, c.options)
        }
    }

    /// A cannon of `options` playing the print of `f` until `to`.
    fn played(f: &mut Fake, options: Options, to: u64) -> Cannon {
        let mut c = Cannon::new([0, 0, 0], options);
        c.tick(1, f);
        c.configure(2, Configure::Play);
        run(&mut c, f, 2, to);
        c
    }

    fn mode(replace_mode: u8) -> Options {
        Options {
            replace_mode,
            ..Options::default()
        }
    }

    /// Stone at x 10 to 12, something that isn't there (`item6`) at 11.
    fn fake_waiting() -> Fake {
        let mut f = fake(3);
        f.structure.palette.push(PaletteState::air());
        f.structure.blocks[1].state = 1;
        f.entries.push(entry(6, false));
        f.blocks.insert([9, 0, 0], 7);
        f
    }

    #[test]
    fn a_cannon_loaded_while_it_waits_goes_on_from_where_it_stood() {
        for replace_mode in 0..=REPLACE_EMPTY {
            let mut f = fake_waiting();
            let mut c = played(&mut f, mode(replace_mode), 60);
            let waits = (State::Paused, Status::MissingBlock, Some([11, 0, 0]));
            assert_eq!((c.state, c.status, c.target()), waits);
            // What it printed is changed since.
            f.blocks.insert([10, 0, 0], 3);
            let counts = (c.blocks_placed, c.blocks_to_place);
            // Two loads in a row, the second also before the schematic is loaded again.
            for (busy, now) in [(false, 100), (true, 200), (false, 300)] {
                f.busy = busy;
                c = reloaded(&c, now);
                run(&mut c, &mut f, now + 1, now + 50);
                assert_eq!(
                    (c.status, missing(&c)),
                    (Status::MissingBlock, Some("item6"))
                );
                assert_eq!((c.blocks_placed, c.blocks_to_place), counts);
            }
            assert_eq!((c.state, c.status, c.target()), waits);
            assert_eq!((f.fired.len(), f.items["item5"]), (1, 63));
            f.items.insert("item6".into(), 1);
            run(&mut c, &mut f, 351, 450);
            assert_eq!((c.status, f.fired.len()), (Status::Finished, 3));
            assert_eq!((f.items["item5"], f.items["item6"]), (62, 0));
            let there = [9, 10, 11, 12].map(|x| f.blocks.get(&[x, 0, 0]).copied());
            assert_eq!(there, [Some(7), Some(3), Some(6), Some(5)]);
        }
    }

    #[test]
    fn a_cannon_whose_place_is_not_found_waits_for_play() {
        type Change = fn(&mut Cannon, &mut Fake);
        let changes: [Change; 5] = [
            |c, _| c.place = None,
            |_, f| f.structure.blocks[0].pos = [0, 0, 1],
            |c, _| c.place.as_mut().unwrap().current[1] = 9,
            |c, _| c.place.as_mut().unwrap().stage = Stage::DeferredBlocks,
            |c, _| c.place.as_mut().unwrap().stage = Stage::Entities,
        ];
        for change in changes {
            for replace_mode in 0..=REPLACE_EMPTY {
                // What it waits for; gunpowder; a creative crate.
                for give in 0..3 {
                    let mut f = fake_waiting();
                    let mut c = reloaded(&played(&mut f, mode(replace_mode), 60), 100);
                    change(&mut c, &mut f);
                    f.items.insert("item6".into(), 9);
                    f.crate_beside = give == 2;
                    if give > 0 {
                        c.fuel = 0;
                    }
                    run(&mut c, &mut f, 101, 150);
                    f.external = 1;
                    run(&mut c, &mut f, 151, 250);
                    assert_eq!((c.state, c.status), (State::Paused, Status::Ready));
                    assert_eq!((f.fired.len(), f.blocks[&[9, 0, 0]]), (1, 7));
                    c.configure(251, Configure::Play);
                    // Started, it goes on by itself again when its gunpowder comes back.
                    c.fuel = c.fuel.min(1);
                    run(&mut c, &mut f, 251, 300);
                    f.external = 1;
                    run(&mut c, &mut f, 301, 450);
                    assert_eq!((c.status, f.blocks[&[9, 0, 0]]), (Status::Finished, 7));
                }
            }
        }
    }

    #[test]
    fn a_cannon_loaded_without_gunpowder_goes_on_from_where_it_stood() {
        for crate_beside in [false, true] {
            let mut f = fake(3);
            let mut c = played(&mut f, Options::default(), 1);
            c.fuel = 1;
            run(&mut c, &mut f, 2, 60);
            assert_eq!((c.status, f.fired.len()), (Status::NoGunpowder, 1));
            f.blocks.insert([10, 0, 0], 3);
            let mut c = reloaded(&c, 100);
            run(&mut c, &mut f, 101, 150);
            assert_eq!((c.state, c.status), (State::Paused, Status::NoGunpowder));
            f.crate_beside = crate_beside;
            f.gunpowder = 1;
            run(&mut c, &mut f, 151, 250);
            assert_eq!((c.status, f.fired.len()), (Status::Finished, 3));
            assert_eq!(f.blocks[&[10, 0, 0]], 3);
        }
        // At a creative crate nothing holds a cannon, a load neither.
        let mut f = fake(3);
        f.crate_beside = true;
        let c = played(&mut f, Options::default(), 15);
        f.blocks.insert([10, 0, 0], 3);
        let mut c = reloaded(&c, 100);
        run(&mut c, &mut f, 101, 200);
        assert_eq!((c.status, f.fired.len()), (Status::Finished, 3));
        assert_eq!(f.blocks[&[10, 0, 0]], 3);
        // The gunpowder is there before its first tick.
        let mut f = fake(3);
        let mut c = played(&mut f, Options::default(), 1);
        c.fuel = 1;
        run(&mut c, &mut f, 2, 60);
        let mut c = reloaded(&c, 100);
        f.gunpowder = 1;
        run(&mut c, &mut f, 101, 200);
        assert_eq!((c.status, f.fired.len()), (Status::Finished, 3));
    }

    #[test]
    fn a_creative_crate_gives_the_block_a_cannon_waits_for() {
        for load in [false, true] {
            let mut f = fake_waiting();
            let mut c = played(&mut f, Options::default(), 60);
            if load {
                c = reloaded(&c, 60);
            }
            f.crate_beside = true;
            run(&mut c, &mut f, 61, 200);
            assert_eq!(
                (c.status, f.blocks.get(&[11, 0, 0])),
                (Status::Finished, Some(&6))
            );
            assert_eq!(f.fired.len(), 3);
        }
    }

    #[test]
    fn a_cannon_stops_waiting_for_a_block_set_by_hand_or_no_longer_wanted() {
        for load in [false, true] {
            for by_hand in [false, true] {
                let mut f = fake_waiting();
                let mut c = played(&mut f, Options::default(), 60);
                if by_hand {
                    f.blocks.insert([11, 0, 0], 6);
                } else {
                    c.configure(61, Configure::SkipMissing(true));
                }
                if load {
                    c = reloaded(&c, 60);
                }
                run(&mut c, &mut f, 61, 300);
                assert_eq!((c.status, f.fired.len()), (Status::Finished, 2));
            }
        }
    }

    #[test]
    fn a_block_at_the_awaited_spot_for_a_moment_leaves_no_hole() {
        // The awaited block, the same turned, and another, where nothing is replaced.
        for there in [6, 6 + TURNED, 9] {
            for (load, stopped) in [(false, false), (true, false), (false, true)] {
                let mut f = fake_waiting();
                f.solid = true;
                let mut c = played(&mut f, mode(DONT_REPLACE), 60);
                let mut ticks = 0;
                // Twice, each for less than `STOOD`.
                for from in [61, 200] {
                    f.blocks.insert([11, 0, 0], there);
                    ticks += run(&mut c, &mut f, from, from + 80);
                    assert_eq!((c.state, c.status), (State::Paused, Status::Searching));
                    assert_eq!(missing(&c), Some("item6"));
                    if load {
                        c = reloaded(&c, from + 80);
                    }
                    // Looks stop while its target isn't loaded.
                    if stopped {
                        f.far = Some([11, 0, 0]);
                        run(&mut c, &mut f, from + 81, from + 100);
                        f.far = None;
                    }
                    f.blocks.remove(&[11, 0, 0]);
                    run(&mut c, &mut f, from + 101, from + 120);
                    assert_eq!((c.state, c.status), (State::Paused, Status::MissingBlock));
                }
                assert!(ticks < 30, "it looks once a shot's time: {ticks}");
                assert_eq!(f.fired.len(), 1);
                f.items.insert("item6".into(), 1);
                run(&mut c, &mut f, 330, 500);
                assert_eq!((c.status, f.fired.len()), (Status::Finished, 3));
                assert_eq!((f.items["item5"], f.items["item6"]), (62, 0));
                assert_eq!(f.blocks[&[11, 0, 0]], 6);
            }
        }
    }

    #[test]
    fn a_cannon_stays_on_a_spot_another_block_takes_until_told_to_skip() {
        let mut f = fake_waiting();
        f.solid = true;
        let mut c = played(&mut f, mode(DONT_REPLACE), 60);
        f.blocks.insert([11, 0, 0], 9);
        f.items.insert("item6".into(), 1);
        run(&mut c, &mut f, 61, 2000);
        assert_eq!(
            (c.status, c.target()),
            (Status::Searching, Some([11, 0, 0]))
        );
        c.configure(2001, Configure::SkipMissing(true));
        run(&mut c, &mut f, 2001, 2100);
        assert_eq!((c.status, f.fired.len()), (Status::Finished, 2));
        assert_eq!((f.blocks[&[11, 0, 0]], f.items["item6"]), (9, 1));
    }

    #[test]
    fn a_creative_crate_lets_a_cannon_go_on_past_another_block() {
        let mut f = fake_waiting();
        f.solid = true;
        let mut c = played(&mut f, mode(DONT_REPLACE), 60);
        f.blocks.insert([11, 0, 0], 9);
        run(&mut c, &mut f, 61, 60 + 2 * STOOD);
        assert_eq!(c.status, Status::Searching);
        f.crate_beside = true;
        run(&mut c, &mut f, 61 + 2 * STOOD, 200 + 2 * STOOD);
        assert_eq!((c.status, f.fired.len()), (Status::Finished, 2));
        assert_eq!(f.blocks[&[11, 0, 0]], 9);
    }

    #[test]
    fn an_awaited_belt_end_set_by_hand_is_passed_as_a_belt_or_as_its_shaft() {
        // The near end's belt and shaft, then another block.
        for (there, passed) in [(1, true), (9, true), (7, false)] {
            let mut f = fake_belt(2);
            f.solid = true;
            f.items.remove("item1");
            let mut c = played(&mut f, mode(DONT_REPLACE), 60);
            assert_eq!(missing(&c), Some("item1"));
            f.blocks.insert([10, 0, 0], there);
            run(&mut c, &mut f, 61, 50 + STOOD);
            assert_eq!((c.status, f.fired.len()), (Status::Searching, 0));
            run(&mut c, &mut f, 51 + STOOD, 300 + STOOD);
            assert_eq!(c.status == Status::Finished, passed, "{there}");
            assert_eq!(f.fired.len(), usize::from(passed), "{there}");
        }
    }

    #[test]
    fn a_block_set_by_hand_is_passed_when_it_has_stood() {
        for there in [6, 6 + TURNED] {
            let mut f = fake_waiting();
            f.solid = true;
            let mut c = played(&mut f, mode(DONT_REPLACE), 60);
            f.blocks.insert([11, 0, 0], there);
            run(&mut c, &mut f, 61, 60 + STOOD);
            assert_eq!(f.fired.len(), 1);
            // Time it isn't loaded doesn't count.
            f.far = Some([11, 0, 0]);
            run(&mut c, &mut f, 61 + STOOD, 100 + STOOD);
            f.far = None;
            run(&mut c, &mut f, 101 + STOOD, 150 + STOOD);
            assert_eq!(f.fired.len(), 1);
            run(&mut c, &mut f, 151 + STOOD, 300 + STOOD);
            assert_eq!((c.status, f.fired.len()), (Status::Finished, 2));
            assert_eq!(f.blocks[&[11, 0, 0]], there);
        }
    }

    #[test]
    fn gunpowder_given_before_the_schematic_is_read_keeps_the_place() {
        for (waits, again) in [(1, false), (5, false), (5, true)] {
            let mut f = fake(3);
            let mut c = played(&mut f, Options::default(), 1);
            c.fuel = 1;
            run(&mut c, &mut f, 2, 60);
            assert_eq!((c.status, f.fired.len()), (Status::NoGunpowder, 1));
            f.blocks.insert([10, 0, 0], 3);
            let mut c = reloaded(&c, 100);
            f.gunpowder = 1;
            f.busy = true;
            run(&mut c, &mut f, 101, 100 + waits);
            assert_eq!((c.status, f.gunpowder), (Status::NoGunpowder, 1));
            if again {
                c = reloaded(&c, 110);
                run(&mut c, &mut f, 111, 115);
            }
            f.busy = false;
            run(&mut c, &mut f, 120, 250);
            assert_eq!((c.status, f.fired.len()), (Status::Finished, 3));
            assert_eq!((f.blocks[&[10, 0, 0]], f.items["item5"]), (3, 61));
        }
        // Without a schematic to read it burns gunpowder as any other.
        let mut f = fake(3);
        let mut c = played(&mut f, Options::default(), 1);
        c.fuel = 1;
        run(&mut c, &mut f, 2, 60);
        let mut c = reloaded(&c, 100);
        f.blueprint = Blueprint::Empty;
        f.gunpowder = 1;
        run(&mut c, &mut f, 101, 110);
        assert_eq!((c.status, f.gunpowder), (Status::Idle, 0));
    }

    /// #1216
    #[test]
    fn play_pressed_before_the_schematic_is_read_counts_once_it_is() {
        let pressed: [(&[Configure], bool); 4] = [
            (&[Configure::Play], true),
            (&[Configure::Play, Configure::Pause], false),
            (&[Configure::Play, Configure::Stop], false),
            (&[Configure::Stop, Configure::Play], true),
        ];
        for (buttons, prints) in pressed {
            for (fuel, gunpowder) in [(1, 1), (400, 0)] {
                let mut f = fake(3);
                let mut c = played(&mut f, Options::default(), 1);
                c.fuel = fuel;
                run(&mut c, &mut f, 2, if fuel == 1 { 60 } else { 8 });
                let mut c = reloaded(&c, 100);
                (f.gunpowder, f.busy) = (gunpowder, true);
                run(&mut c, &mut f, 101, 103);
                for button in buttons {
                    c.configure(104, *button);
                }
                run(&mut c, &mut f, 104, 106);
                f.busy = false;
                run(&mut c, &mut f, 107, 300);
                assert_eq!(c.status == Status::Finished, prints, "{buttons:?} {fuel}");
            }
        }
        // A schematic just put in, and one taken out again while it waits.
        for taken in [false, true] {
            let mut f = fake(3);
            f.busy = true;
            let mut c = Cannon::new([0; 3], Options::default());
            c.fuel = 400;
            run(&mut c, &mut f, 1, 3);
            c.configure(4, Configure::Play);
            if taken {
                let blueprint = std::mem::replace(&mut f.blueprint, Blueprint::Empty);
                run(&mut c, &mut f, 4, 6);
                f.blueprint = blueprint;
            }
            f.busy = false;
            run(&mut c, &mut f, 7, 200);
            assert_eq!(c.status == Status::Finished, !taken);
        }
    }

    #[test]
    fn a_cannon_loaded_while_its_target_is_not_prints_it_once_it_is() {
        let mut f = fake(3);
        f.far = Some([11, 0, 0]);
        let mut c = reloaded(&played(&mut f, Options::default(), 60), 100);
        f.blocks.insert([10, 0, 0], 3);
        run(&mut c, &mut f, 101, 150);
        assert_eq!(
            (c.state, c.status),
            (State::Paused, Status::TargetNotLoaded)
        );
        f.far = None;
        run(&mut c, &mut f, 151, 250);
        assert_eq!((c.status, f.fired.len()), (Status::Finished, 3));
        let there = [10, 11, 12].map(|x| f.blocks.get(&[x, 0, 0]).copied());
        assert_eq!(there, [Some(3), Some(5), Some(5)]);
    }

    #[test]
    fn a_cannon_stopped_while_its_target_is_not_loaded_takes_no_block_beside_its_print() {
        let mut f = fake(3);
        f.blocks.insert([9, 0, 0], 7);
        f.far = Some([11, 0, 0]);
        let mut c = played(&mut f, mode(REPLACE_EMPTY), 60);
        assert_eq!(c.status, Status::TargetNotLoaded);
        c.configure(61, Configure::Stop);
        run(&mut c, &mut f, 61, 62);
        f.far = None;
        assert_eq!(c.status, Status::Ready);
        c.configure(63, Configure::Play);
        run(&mut c, &mut f, 63, 200);
        assert_eq!((c.status, f.fired.len()), (Status::Finished, 3));
        assert_eq!(f.blocks[&[9, 0, 0]], 7);
    }

    #[test]
    fn a_cannon_paused_or_printing_when_saved_is_loaded_paused() {
        for paused in [false, true] {
            let mut f = fake(3);
            let mut c = played(&mut f, Options::default(), 8);
            if paused {
                c.configure(8, Configure::Pause);
            }
            let mut c = reloaded(&c, 8);
            run(&mut c, &mut f, 9, 100);
            assert_eq!((c.state, c.status), (State::Paused, Status::Ready));
            assert_eq!((f.fired.len(), f.blocks.len()), (1, 1));
            c.configure(101, Configure::Play);
            run(&mut c, &mut f, 101, 200);
            assert_eq!((c.status, f.items["item5"]), (Status::Finished, 61));
        }
        // Stopped once loaded, it is as any other.
        let mut c = reloaded(&played(&mut fake(3), Options::default(), 8), 8);
        c.configure(9, Configure::Stop);
        c.tick(9, &mut fake(3));
        assert!(!c.only_play && c.place.is_none());
        // Stopped, and saved before its next tick: as stopped.
        let mut f = fake_waiting();
        let mut c = played(&mut f, Options::default(), 60);
        c.configure(61, Configure::Stop);
        let mut c = reloaded(&c, 61);
        c.tick(62, &mut f);
        assert_eq!(
            (c.status, c.blocks_placed, missing(&c)),
            (Status::Ready, 0, None)
        );
    }

    #[test]
    fn a_cannon_loaded_while_it_waits_for_an_entity_spawns_the_earlier_ones_once() {
        let mut f = fake(3);
        for (x, item) in ["stand", "stand", "frame"].iter().enumerate() {
            let pos = [x as f64 + 0.5, 0.0, 0.5];
            let nbt = Nbt::compound([("id", Nbt::String((*item).into()))]);
            f.structure.entities.push(crate::schematic::EntityInfo {
                pos,
                block_pos: [x as i32, 0, 0],
                nbt: nbt.clone(),
            });
            let placed = PlacedEntity {
                nbt: Packed::new(&nbt),
                ..glue_entity([pos[0] + 10.0, 0.0, 0.5], Rotation::None)
            };
            let cost = Requirement::Stacks(vec![Held::any(item, 1)]);
            f.entities.push((cost, placed));
        }
        f.items.insert("stand".into(), 16);
        let mut c = played(&mut f, Options::default(), 200);
        for now in [300, 400, 500] {
            c = reloaded(&c, now);
            run(&mut c, &mut f, now + 1, now + 90);
            assert_eq!(
                (c.status, missing(&c)),
                (Status::MissingBlock, Some("frame"))
            );
            assert_eq!((f.placed_entities.len(), f.items["stand"]), (2, 14));
        }
        f.items.insert("frame".into(), 1);
        run(&mut c, &mut f, 591, 700);
        assert_eq!((c.status, f.placed_entities.len()), (Status::Finished, 3));
        assert_eq!(f.items["stand"], 14);
    }

    #[test]
    fn a_print_goes_back_to_each_of_its_places() {
        // 3 x 2 x 2 with gaps, torches (1) deferred, and two entities.
        let mut s = structure(
            [3, 2, 2],
            &[
                ([0, 0, 0], 1),
                ([1, 0, 0], 0),
                ([2, 0, 1], 1),
                ([0, 1, 0], 1),
                ([2, 1, 1], 0),
            ],
            2,
        );
        for x in [0, 2] {
            s.entities.push(crate::schematic::EntityInfo {
                pos: [f64::from(x) + 0.5, 0.0, 0.5],
                block_pos: [x, 0, 0],
                nbt: Nbt::compound([]),
            });
        }
        let defer = |i: u32| i == 1;
        for turn in [Rotation::None, Rotation::Clockwise90] {
            let new = Printer::load(&s, [100, 64, 100], turn, Mirror::None);
            let mut p = new.clone();
            let mut places = 0;
            while p.advance(defer) {
                let place = Place {
                    anchor: p.anchor,
                    current: p.current,
                    stage: p.stage,
                    entity_index: p.entity_index,
                    print: p.print,
                    not_loaded: false,
                };
                let mut back = new.clone();
                assert!(back.go_to(&place, defer));
                assert_eq!(back, p);
                places += 1;
            }
            assert_eq!(places, 14);
        }
    }

    /// A belt of `n` from its start at x 10 to its end, which lays it.
    fn fake_belt(n: usize) -> Fake {
        let mut f = fake(n);
        let east = [1, 0, 0];
        f.entries = vec![
            belt_entry(1, east, BeltPart::Start),
            Entry {
                ignore: true,
                ..belt_entry(2, east, BeltPart::Middle)
            },
            belt_entry(3, east, BeltPart::End),
        ];
        f.structure.palette = vec![PaletteState::air(); 3];
        for (x, b) in f.structure.blocks.iter_mut().enumerate() {
            b.state = usize::from(x > 0) + usize::from(x + 1 == n);
        }
        f.items = HashMap::from([("item1".into(), 9), ("item3".into(), 9)]);
        f
    }

    #[test]
    fn a_print_started_over_leaves_a_belt_on_its_way_alone() {
        for n in [2, 3, 20] {
            // Over while the shaft of the near end is in the air, once it stands, and once it is
            // another state (in water); then with the belt in the air.
            for (over, shaft) in [(4, None), (14, None), (15, None), (16, None), (16, Some(8))] {
                let mut f = fake_belt(n);
                let mut c = played(&mut f, Options::default(), over);
                let flying = c.flying.len();
                if let Some(state) = shaft {
                    assert!(c.flying.iter().any(|f| f.belt_to.is_some()));
                    f.blocks.insert([10, 0, 0], state);
                }
                c.configure(over + 1, Configure::Stop);
                run(&mut c, &mut f, over + 1, over + 2);
                c.configure(over + 3, Configure::Play);
                run(&mut c, &mut f, over + 3, 200);
                assert_eq!(c.status, Status::Finished, "{n} {over} {flying}");
                assert_eq!((f.items["item1"], f.items["item3"]), (8, 8), "{n} {over}");
                assert_eq!(f.fired.len(), 2);
            }
        }
    }

    #[test]
    fn a_belt_on_its_way_covers_its_own_segments_only() {
        let f = |to| Flying {
            target: [5, 5, 5],
            state: 1,
            belt_to: to,
            casings: Vec::new(),
            stack: None,
            data: None,
            entity: None,
            total: 1,
            land_at: 1,
        };
        assert!(!f(None).lays([5, 5, 5]));
        let up = f(Some([2, 2, 5]));
        assert!(
            [[5, 5, 5], [4, 4, 5], [2, 2, 5]]
                .iter()
                .all(|p| up.lays(*p))
        );
        for p in [[1, 1, 5], [6, 6, 5], [4, 5, 5], [4, 4, 4]] {
            assert!(!up.lays(p));
        }
    }

    #[test]
    fn a_blank_joins_its_own_kind_and_replaces_no_other() {
        const OTHER: &str = "mymod:empty_plan";
        for (there, blank, finished, left) in [
            (None, EMPTY_SCHEMATIC, true, Some(1)),
            (Some((EMPTY_SCHEMATIC, 2)), EMPTY_SCHEMATIC, true, Some(3)),
            (Some((EMPTY_SCHEMATIC, 2)), EMPTY_SCHEMATIC, false, Some(1)),
            (None, OTHER, false, Some(1)),
            (Some((OTHER, 2)), OTHER, true, Some(3)),
            (Some((OTHER, 2)), OTHER, false, Some(3)),
            (Some((OTHER, 15)), OTHER, true, Some(16)),
            (Some((OTHER, 16)), OTHER, true, None),
            (Some((EMPTY_SCHEMATIC, 16)), EMPTY_SCHEMATIC, true, Some(17)),
            (Some((OTHER, 2)), EMPTY_SCHEMATIC, true, None),
            (Some((EMPTY_SCHEMATIC, 2)), OTHER, false, None),
        ] {
            assert_eq!(
                blanks(there, blank, finished, 16),
                left,
                "{there:?} {blank}"
            );
        }
    }

    fn copies(before: u32, after: u32) -> Option<Repeat> {
        Some(Repeat {
            before: [before, 0, 0],
            after: [after, 0, 0],
            gap: [1, 0, 0],
        })
    }

    #[test]
    fn copies_that_are_refused_stop_the_cannon_and_leave_the_schematic() {
        let mut f = fake(2);
        f.repeat = copies(0, 1 << 17);
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        c.configure(2, Configure::Play);
        run(&mut c, &mut f, 2, 100);
        assert_eq!(
            (c.state, c.status),
            (State::Stopped, Status::SchematicErrored)
        );
        assert!(c.loaded.is_none() && f.fired.is_empty());
        assert_eq!((f.blueprint.clone(), f.output), (deployed(), 0));
        assert_eq!(c.next_wake(100), None);
        let loads = f.loads;
        // Taken out, set to fewer and put in again.
        f.repeat = copies(0, 1);
        c.slots_changed(101);
        c.tick(101, &mut f);
        assert_eq!((c.status, c.blocks_to_place), (Status::Ready, 4));
        assert_eq!(f.loads, loads + 1);
    }

    /// The checklist, what is paid and what is printed are of one number of copies, through a save
    /// in the middle of the print.
    #[test]
    fn a_print_of_copies_goes_on_after_a_save() {
        for saved in 3..80 {
            let mut f = fake(2);
            // At 4, 7, 10 and 13, two blocks each.
            f.repeat = copies(2, 1);
            let mut c = Cannon::new([0, 0, 0], Options::default());
            c.tick(1, &mut f);
            assert_eq!(c.blocks_to_place, 8);
            c.update_checklist(&mut f);
            assert_eq!(c.checklist.required["item5"], 8);
            // Items for part of it: it waits for the rest when it is saved, or prints.
            f.items.insert("item5".into(), 5);
            c.configure(2, Configure::Play);
            run(&mut c, &mut f, 2, saved);
            let mut c = reloaded(&c, 200);
            let waits = c.missing.is_some();
            run(&mut c, &mut f, 201, 260);
            if waits {
                assert_eq!(c.blocks_to_place, 8, "{saved}");
                assert_eq!(c.checklist.required["item5"], 3, "{saved}");
            }
            f.items.insert("item5".into(), 8);
            let paid = 8 - f.blocks.len() - c.flying.len();
            c.configure(261, Configure::Play);
            run(&mut c, &mut f, 261, 600);
            assert_eq!(c.status, Status::Finished, "{saved}");
            let mut there: Vec<_> = f.blocks.keys().map(|p| p[0]).collect();
            there.sort_unstable();
            assert_eq!(there, [4, 5, 7, 8, 10, 11, 13, 14], "{saved}");
            assert_eq!(f.items["item5"] as usize, 8 - paid, "{saved}");
        }
    }

    /// An addon that answers otherwise after a save prints what it says now, from the start.
    #[test]
    fn a_print_that_repeats_otherwise_after_a_save_starts_over() {
        for (now, there) in [
            (copies(0, 2), &[10, 11, 13, 14, 16, 17][..]),
            (copies(1, 1), &[7, 8, 10, 11, 13, 14]),
            (copies(0, 0), &[10, 11]),
        ] {
            let mut f = fake(2);
            f.repeat = copies(0, 1);
            f.items.insert("item5".into(), 1);
            let mut c = played(&mut f, Options::default(), 100);
            assert_eq!(c.status, Status::MissingBlock);
            c = reloaded(&c, 200);
            f.repeat = now;
            f.items.insert("item5".into(), 64);
            run(&mut c, &mut f, 201, 210);
            assert_eq!((c.state, c.status), (State::Paused, Status::Ready));
            c.configure(211, Configure::Play);
            run(&mut c, &mut f, 211, 600);
            assert_eq!(c.status, Status::Finished);
            let mut at: Vec<_> = f.blocks.keys().map(|p| p[0]).collect();
            at.sort_unstable();
            assert_eq!(at, there);
        }
    }

    /// Create measures from the anchor alone, whatever the print's size.
    #[test]
    fn copies_before_a_schematic_don_t_take_it_out_of_range() {
        for (x, status) in [(200, Status::Ready), (300, Status::TargetOutsideRange)] {
            let mut f = fake(2);
            f.repeat = copies(100, 0);
            let mut c = Cannon::new([x, 0, 0], Options::default());
            c.tick(1, &mut f);
            assert_eq!(c.status, status, "{x}");
        }
    }

    #[test]
    fn invalid_schematics_stop_the_cannon() {
        let mut f = fake(1);
        f.blueprint = Blueprint::Item(None);
        let mut c = Cannon::new([0, 0, 0], Options::default());
        c.tick(1, &mut f);
        assert_eq!(
            (c.state, c.status),
            (State::Stopped, Status::SchematicInvalid)
        );
        assert_eq!(c.next_wake(1), None);
        f.blueprint = Blueprint::Item(Some(SchematicData::written("a.nbt", "Alex", [1, 1, 1])));
        c.slots_changed(2);
        c.tick(2, &mut f);
        assert_eq!(c.status, Status::SchematicNotPlaced);
        // An empty schematic expires: slot 0 is emptied for a blank one.
        f.structure = structure([0, 0, 0], &[], 0);
        f.blueprint = deployed();
        c.slots_changed(3);
        c.tick(3, &mut f);
        assert_eq!((c.status, f.output), (Status::SchematicExpired, 1));
        // Too far away.
        let mut f = fake(1);
        let mut c = Cannon::new([300, 0, 0], Options::default());
        c.tick(1, &mut f);
        assert_eq!(c.status, Status::TargetOutsideRange);
        // Taken out: idle.
        f.blueprint = Blueprint::Empty;
        c.slots_changed(2);
        c.tick(2, &mut f);
        assert_eq!((c.state, c.status), (State::Stopped, Status::Idle));
    }

    #[test]
    fn a_shot_flies_from_the_barrel_s_mouth_to_its_target() {
        let pos = [3, 60, -4];
        let target = [13, 62, -4];
        let total = flight_ticks(pos, target);
        let shot = |gone| Shot {
            target,
            total,
            gone,
        };
        // Launched at 100 it lands `total + 1` ticks later, the last of them unseen.
        assert_eq!(Shot::fired_at(101 + i64::from(total), total), 100);
        assert!(shot(0.0).flies() && shot(f64::from(total) - 0.5).flies());
        assert!(!shot(-0.5).flies() && !shot(f64::from(total)).flies());
        let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9);
        // Two blocks up the barrel, over the cannon.
        let mouth = shot(1.0).muzzle(pos);
        assert!((mouth.iter().map(|v| v * v).sum::<f64>().sqrt() - 2.0).abs() < 1e-9);
        let first = shot(1.0).flight(pos);
        assert!(near(
            first.at,
            [mouth[0] + 0.5, mouth[1] + 1.5, mouth[2] + 0.5]
        ));
        assert_eq!(first.degrees, 0.0);
        // At its end in the middle of its target, turned once round, after going over it.
        let end = shot(f64::from(total) + 1.0).flight(pos);
        assert!(near(end.at, [10.5, 2.5, 0.5]), "{end:?}");
        assert_eq!(end.degrees, 360.0);
        assert!(shot(f64::from(total) / 2.0).flight(pos).at[1] > end.at[1]);
        // The barrel is back where it was eleven ticks after the shot.
        assert_eq!(shot(0.0).recoil(), 11.0);
        assert_eq!(shot(4.5).recoil(), 6.5);
        assert_eq!(shot(11.0).recoil(), 0.0);
        assert_eq!(shot(-1.0).recoil(), 0.0);
        // Straight over the cannon there is no way to go.
        let over = Shot {
            target: [3, 61, -4],
            total: 10,
            gone: 3.0,
        };
        assert!(near(over.flight(pos).at, [0.5, 1.5, 0.5]));
    }

    #[test]
    fn the_barrel_aims_and_the_wire_round_trips() {
        assert_eq!(aim([0, 0, 0], None, 90.0), (90.0, 40.0));
        let (yaw, pitch) = aim([0, 0, 0], Some([0, 0, 10]), 0.0);
        assert_eq!(yaw, 0.0);
        assert!((pitch - (10f32.atan2(20.0).to_degrees() + 10.0)).abs() < 1e-4);
        let (yaw, _) = aim([0, 0, 0], Some([10, 0, 0]), 0.0);
        assert!((yaw - 90.0).abs() < 1e-4);
        assert_eq!(placed_yaw(0.0, false), 0.0);
        assert_eq!(placed_yaw(90.0, false), 270.0);
        assert_eq!(placed_yaw(90.0, true), 90.0);
        let aims = vec![
            Aim::Set {
                pos: [1, -2, 3],
                target: Some([4, 5, -6]),
                default_yaw: 22.5,
            },
            Aim::Set {
                pos: [0, 0, 0],
                target: None,
                default_yaw: 0.0,
            },
            Aim::Gone { pos: [7, 8, 9] },
        ];
        assert_eq!(decode(&encode(&aims)), aims);
        assert_eq!(
            Configure::parse(&["mode", "replace_solid"]),
            Some(Configure::Mode(1))
        );
        assert_eq!(
            Configure::parse(&["skip_missing", "true"]),
            Some(Configure::SkipMissing(true))
        );
        assert_eq!(Configure::parse(&["nonsense"]), None);
    }
}
