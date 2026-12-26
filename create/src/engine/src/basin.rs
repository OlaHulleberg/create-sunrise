//! Create's basin and the mechanical mixer over it (`BasinBlockEntity`, `BasinRecipe`,
//! `BasinOperatingBlockEntity`, `MechanicalMixerBlockEntity`, `HeatCondition`): items in the
//! basin's nine input slots, a recipe whose ingredients they hold (and whose heat the burner
//! below gives) is mixed in a cycle of the mixer's head, its results going to the nine outputs.

use crate::fan::Heat;
use crate::fluid_handler::fill_variety;
use crate::processing::{Output, Rng, Slot, insert_stacked};
use crate::tank::{Fluid, Ingredient};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// `BasinBlockEntity`'s fluid tanks: two inputs and two outputs of a bucket each.
pub const TANK: u32 = 1000;

/// `BasinBlock.isBasin`: the block at a position is a basin, by its block entity (`below` is
/// the Create block there, None for anything else).
pub fn is_basin(below: Option<crate::Block>) -> bool {
    below == Some(crate::Block::Basin)
}

/// `MechanicalPressBlock.canSurvive` and `MechanicalMixerBlock.canSurvive`: a press or mixer
/// over a basin works nothing, so it never stands on one.
pub fn fits_over(below: Option<crate::Block>) -> bool {
    !is_basin(below)
}

/// `BasinBlock.canSurvive`: a basin never stands right under a press or a mixer
/// (`BasinOperatingBlockEntity`).
pub fn fits_under(above: Option<crate::Block>) -> bool {
    use crate::Block::{MechanicalMixer, MechanicalPress};
    !matches!(above, Some(MechanicalPress | MechanicalMixer))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tanks {
    pub input: [Option<(Fluid, u32)>; 2],
    pub output: [Option<(Fluid, u32)>; 2],
}

impl Tanks {
    /// Whether any of them, input or output, holds fluid.
    pub fn hold_fluid(&self) -> bool {
        self.input
            .iter()
            .chain(&self.output)
            .any(|t| t.is_some_and(|(_, n)| n > 0))
    }
}

/// Takes up to `amount` from the first non-empty tank: the fluid and how much.
pub fn drain(tanks: &mut [Option<(Fluid, u32)>; 2], amount: u32) -> Option<(Fluid, u32)> {
    drain_matching(tanks, amount, None)
}

/// Fluid capability drain with an optional requested fluid (FlowSource's filter fallback).
pub fn drain_matching(
    tanks: &mut [Option<(Fluid, u32)>; 2],
    amount: u32,
    only: Option<Fluid>,
) -> Option<(Fluid, u32)> {
    let i = tanks
        .iter()
        .position(|t| t.is_some_and(|(f, _)| only.is_none_or(|want| want == f)))?;
    let (fluid, have) = tanks[i]?;
    let out = amount.min(have);
    tanks[i] = (have > out).then_some((fluid, have - out));
    (out > 0).then_some((fluid, out))
}

impl Tanks {
    /// A pipe's drain from the basin (`CombinedTankWrapper.drain` over `BasinBlockEntity`'s
    /// `(outputTank, inputTank)`, each a pair of tanks): the fluid is `only`, else the first
    /// non-empty of the output tanks then the input tanks, and it is taken from all four in that
    /// order until `amount` is reached, summed.
    pub fn drain_combined(&mut self, amount: u32, only: Option<Fluid>) -> Option<(Fluid, u32)> {
        let fluid = only.or_else(|| {
            self.output
                .iter()
                .chain(&self.input)
                .find_map(|t| t.map(|(f, _)| f))
        })?;
        let mut total = 0;
        for tank in self.output.iter_mut().chain(&mut self.input) {
            if total == amount {
                break;
            }
            if let Some((f, have)) = *tank
                && f == fluid
            {
                let took = (amount - total).min(have);
                *tank = (have > took).then_some((f, have - took));
                total += took;
            }
        }
        (total > 0).then_some((fluid, total))
    }
}

pub const INPUTS: std::ops::Range<usize> = 0..9;
pub const OUTPUTS: std::ops::Range<usize> = 9..18;
pub const SLOTS: usize = 18;

/// `BasinInventory.insertItem`: whether `item` may go into `slot`. Only an input slot takes
/// it, none of the other inputs may already hold the same stack (`same`), and an empty slot
/// takes it only when it is the first empty input.
pub fn admits_slot<T>(
    slots: &[Option<T>],
    slot: usize,
    item: &T,
    same: impl Fn(&T, &T) -> bool,
) -> bool {
    if !INPUTS.contains(&slot) {
        return false;
    }
    let mut first_free = None;
    for i in INPUTS {
        let cur = slots.get(i).and_then(Option::as_ref);
        if i != slot && cur.is_some_and(|s| same(item, s)) {
            return false;
        }
        if cur.is_none() && first_free.is_none() {
            first_free = Some(i);
        }
    }
    slots.get(slot).and_then(Option::as_ref).is_some() || first_free == Some(slot)
}

/// `HeatCondition`: a recipe's `heat_requirement`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HeatReq {
    #[default]
    None,
    Heated,
    Superheated,
}

impl HeatReq {
    pub fn read(name: Option<&str>) -> HeatReq {
        match name {
            Some("heated") => HeatReq::Heated,
            Some("superheated") => HeatReq::Superheated,
            _ => HeatReq::None,
        }
    }

    /// `testBlazeBurner` against the heat below the basin (`getHeatLevelOf`).
    pub fn met(self, heat: Heat) -> bool {
        match self {
            HeatReq::Superheated => heat == Heat::Seething,
            HeatReq::Heated => heat != Heat::None && heat != Heat::Smouldering,
            HeatReq::None => true,
        }
    }
}

/// `BlockHelper.isNotUnheated`: a campfire with its `lit` is out when unlit, and a block with
/// Create's `blaze` property is out at `none`; anything else is not unheated.
pub fn not_unheated(campfire_lit: Option<bool>, blaze: Option<Heat>) -> bool {
    if let Some(lit) = campfire_lit {
        return lit;
    }
    blaze.is_none_or(|heat| heat != Heat::None)
}

/// `BasinBlockEntity.getHeatLevelOf` from what the glue read of the block under the basin: a
/// `blaze` property (`BlazeBurnerBlock.HEAT_LEVEL`, any block's) gives its heat; else a passive
/// boiler heater smoulders unless `BlockHelper.isNotUnheated` says it is out, which for a
/// campfire is its `lit`.
pub fn heat_of(blaze: Option<Heat>, passive_heater: bool, campfire_lit: Option<bool>) -> Heat {
    if let Some(heat) = blaze {
        return heat;
    }
    if passive_heater && not_unheated(campfire_lit, blaze) {
        return Heat::Smouldering;
    }
    Heat::None
}

/// A basin recipe: one item per ingredient, its results and time, and the heat it needs.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub id: String,
    pub ingredients: Vec<Vec<String>>,
    pub results: Vec<Output>,
    pub time: i32,
    pub heat: HeatReq,
    /// Fluid ingredients and results (`FluidIngredient`, `FluidStack`).
    pub fluids: Vec<(Ingredient, u32)>,
    pub fluid_results: Vec<(Fluid, u32)>,
}

/// What a basin recipe is applied with: the heat below, the item stack limits and crafting
/// remainders, and whether the basin faces a side (`acceptOutputs`: its item results then go to
/// the spout's buffer, not its outputs).
pub struct Context<'a> {
    pub heat: Heat,
    pub max: &'a dyn Fn(&str) -> u8,
    pub remainder: &'a dyn Fn(&str) -> Option<String>,
    pub spout: bool,
}

/// `BasinBlockEntity.isEmpty`: whether all item slots and fluid tanks of the basin are empty.
pub fn is_empty(slots: &[Slot], tanks: &Tanks) -> bool {
    slots.iter().all(Option::is_none)
        && tanks.input.iter().chain(&tanks.output).all(Option::is_none)
}

/// `BasinBlockEntity.fluidCapability`'s tanks in order: the outputs, then the inputs.
fn tank(tanks: &mut Tanks, i: usize) -> &mut Option<(Fluid, u32)> {
    if i < 2 {
        &mut tanks.output[i]
    } else {
        &mut tanks.input[i - 2]
    }
}

/// `BasinRecipe.apply` on the basin's 18 slots (inputs, then outputs) and its tanks: a simulated
/// pass, then (unless `test`) the real one. Each ingredient takes one item from the first slot
/// that fits, each fluid ingredient its amount from the first tank holding that much; the results
/// are rolled in the simulated pass, followed by the taken items' crafting remainders, and each
/// must fit on its own (`acceptOutputs`). The item results, on success.
///
/// Simulation reserves the fluid each ingredient takes, so two draws from one tank cannot pass
/// the test and later lose the items as they can in Java. The real pass still changes the basin
/// as it goes: if results only fit one at a time, what it already took stays taken, as in Java.
pub fn apply(
    slots: &mut [Slot],
    tanks: &mut Tanks,
    recipe: &Recipe,
    cx: &Context,
    rng: &mut Rng,
    test: bool,
) -> Option<Vec<(String, u8)>> {
    if !recipe.heat.met(cx.heat) {
        return None;
    }
    let mut results = Vec::new();
    let mut fluid_results = Vec::new();
    for simulate in [true, false] {
        if !simulate && test {
            return Some(results);
        }
        let mut extracted = [0u32; SLOTS];
        for ingredient in &recipe.ingredients {
            let slot = (0..SLOTS).find(|&i| {
                slots[i].as_ref().is_some_and(|(item, n)| {
                    !(simulate && u32::from(*n) <= extracted[i]) && ingredient.contains(item)
                })
            })?;
            if !simulate && let Some((_, n)) = slots[slot].as_mut() {
                *n -= 1;
                if *n == 0 {
                    slots[slot] = None;
                }
            }
            extracted[slot] += 1;
        }
        let mut drained = [0u32; 4];
        for &(fluid, amount) in &recipe.fluids {
            let t = (0..4).find(|&t| {
                tank(tanks, t).is_some_and(|(f, n)| {
                    // A simulated pass must leave what earlier ingredients of the same tank
                    // already took; the real pass has drained the tank itself.
                    let left = if simulate {
                        n.saturating_sub(drained[t])
                    } else {
                        n
                    };
                    fluid.test(f) && left >= amount
                })
            })?;
            if !simulate {
                let held = tank(tanks, t);
                let (f, n) = held.unwrap();
                *held = (n > amount).then_some((f, n - amount));
            }
            drained[t] += amount;
        }
        if simulate {
            results = crate::processing::roll(
                &crate::processing::Recipe {
                    id: recipe.id.clone(),
                    ingredients: Vec::new(),
                    results: recipe.results.clone(),
                    time: recipe.time,
                },
                rng,
            );
            fluid_results = recipe.fluid_results.clone();
            for (i, &n) in extracted.iter().enumerate() {
                let Some(left) = slots[i].as_ref().and_then(|(item, _)| (cx.remainder)(item))
                else {
                    continue;
                };
                results.extend((0..n).map(|_| (left.clone(), 1)));
            }
        }
        if !cx.spout {
            for (item, n) in &results {
                let max = (cx.max)(item);
                let left = if simulate {
                    insert_one_stack(&mut slots[OUTPUTS].to_vec(), item, *n, max)
                } else {
                    insert_one_stack(&mut slots[OUTPUTS], item, *n, max)
                };
                if left > 0 {
                    return None;
                }
            }
        }
        // `forceFill` on the outputs' `CombinedTankWrapper` with `enforceVariety`.
        for &(fluid, amount) in &fluid_results {
            let filled = if simulate {
                fill_variety(&mut tanks.output.clone(), fluid, amount)
            } else {
                fill_variety(&mut tanks.output, fluid, amount)
            };
            if filled != amount {
                return None;
            }
        }
    }
    Some(results)
}

/// `ItemHandlerHelper.insertItemStacked` into a `BasinInventory`, whose `insertItem` refuses an
/// item another slot holds and puts a new one only in the first empty slot: one slot per item.
/// What did not fit.
pub fn insert_one_stack(slots: &mut [Slot], item: &str, count: u8, max: u8) -> u8 {
    let mut holding =
        (0..slots.len()).filter(|&i| slots[i].as_ref().is_some_and(|(x, _)| x == item));
    let at = match (holding.next(), holding.next()) {
        (Some(_), Some(_)) => return count,
        (Some(i), None) => i,
        (None, _) => match slots.iter().position(Option::is_none) {
            Some(i) => i,
            None => return count,
        },
    };
    insert_stacked(&mut slots[at..at + 1], item, count, max)
}

/// `IntArrayTrie`: values stored under sorted `u32` keys, looked up for every key that is a
/// subset of a pool. Children are walked in ascending order, so a lookup is deterministic (Java's
/// `Int2ObjectOpenHashMap` walks them in hash order).
struct IntArrayTrie<V> {
    root: TrieNode<V>,
}

struct TrieNode<V> {
    children: BTreeMap<u32, TrieNode<V>>,
    values: Vec<V>,
}

impl<V> TrieNode<V> {
    fn new() -> TrieNode<V> {
        TrieNode {
            children: BTreeMap::new(),
            values: Vec::new(),
        }
    }
}

impl<V: Copy> IntArrayTrie<V> {
    fn new() -> IntArrayTrie<V> {
        IntArrayTrie {
            root: TrieNode::new(),
        }
    }

    /// `insert`: `key` must be sorted.
    fn insert(&mut self, key: &[u32], value: V) {
        let mut node = &mut self.root;
        for &k in key {
            node = node.children.entry(k).or_insert_with(TrieNode::new);
        }
        node.values.push(value);
    }

    /// `lookup`: the values of every key within `pool`, depth first: a node's own values, then
    /// its children's.
    fn lookup(&self, pool: &BTreeSet<u32>) -> Vec<V> {
        let mut out = Vec::new();
        Self::dfs(&self.root, pool, &mut out);
        out
    }

    fn dfs(node: &TrieNode<V>, pool: &BTreeSet<u32>, out: &mut Vec<V>) {
        out.extend_from_slice(&node.values);
        // Whichever is smaller is walked, as in Java.
        if node.children.len() > pool.len() {
            for key in pool {
                if let Some(child) = node.children.get(key) {
                    Self::dfs(child, pool, out);
                }
            }
        } else {
            for (key, child) in &node.children {
                if pool.contains(key) {
                    Self::dfs(child, pool, out);
                }
            }
        }
    }
}

/// `RecipeTrie`'s `AbstractVariant`: an item or a fluid a basin can hold.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Variant {
    Item(String),
    Fluid(Fluid),
}

/// `RecipeTrie`'s `AbstractIngredient`: the variants an ingredient takes (items sorted), or the
/// universal one for an empty ingredient or a fluid of no amount, which any pool has.
#[derive(PartialEq, Eq, Hash)]
enum Abstract {
    Universal,
    Items(Vec<String>),
    Fluid(Ingredient),
}

/// `RecipeTrie` over a slice of recipes: each is stored under the sorted ids of its distinct
/// ingredients (items and fluids), and a lookup finds those whose ingredients the basin's
/// contents can all satisfy.
///
/// Ids go in the order the ingredients are first met, as Java assigns them over the recipe
/// manager's list, where vanilla's recipes come before mods' (data pack load order): the
/// recipes are met by namespace (`minecraft` first), then by id, so the order is the same
/// whichever order the slice has.
pub struct RecipeTrie {
    trie: IntArrayTrie<usize>,
    /// The ids of the ingredients each variant is one of.
    ingredients: HashMap<Variant, Vec<u32>>,
}

/// `AbstractIngredient.Universal`'s id.
const UNIVERSAL: u32 = 0;

impl RecipeTrie {
    pub fn new<'a>(len: usize, recipe_at: impl Fn(usize) -> &'a Recipe) -> RecipeTrie {
        let mut ids: HashMap<Abstract, u32> = HashMap::from([(Abstract::Universal, UNIVERSAL)]);
        let mut ingredients: HashMap<Variant, Vec<u32>> = HashMap::new();
        let mut trie = IntArrayTrie::new();
        let mut order: Vec<usize> = (0..len).collect();
        let met = |i: usize| {
            let id = recipe_at(i).id.as_str();
            (!id.starts_with("minecraft:"), id)
        };
        order.sort_by(|&a, &b| met(a).cmp(&met(b)));
        for i in order {
            let recipe = recipe_at(i);
            let from_items = recipe.ingredients.iter().map(|ingredient| {
                if ingredient.is_empty() {
                    return Abstract::Universal;
                }
                let mut items = ingredient.clone();
                items.sort();
                items.dedup();
                Abstract::Items(items)
            });
            let from_fluids = recipe.fluids.iter().map(|&(fluid, amount)| {
                if amount == 0 {
                    Abstract::Universal
                } else {
                    Abstract::Fluid(fluid)
                }
            });
            let mut key = BTreeSet::new();
            for ingredient in from_items.chain(from_fluids) {
                let id = match ids.get(&ingredient) {
                    Some(&id) => id,
                    None => {
                        let id = ids.len() as u32;
                        let variants: Vec<Variant> = match &ingredient {
                            Abstract::Universal => Vec::new(),
                            Abstract::Items(items) => {
                                items.iter().cloned().map(Variant::Item).collect()
                            }
                            Abstract::Fluid(fluid) => {
                                fluid.fluids().into_iter().map(Variant::Fluid).collect()
                            }
                        };
                        for variant in variants {
                            ingredients.entry(variant).or_default().push(id);
                        }
                        ids.insert(ingredient, id);
                        id
                    }
                };
                key.insert(id);
            }
            let key: Vec<u32> = key.into_iter().collect();
            trie.insert(&key, i);
        }
        RecipeTrie { trie, ingredients }
    }

    /// `lookup` of `getVariants`: the recipes made of (some of) what the basin holds, in trie
    /// order.
    fn lookup(&self, slots: &[Slot], tanks: &Tanks) -> Vec<usize> {
        let mut pool = BTreeSet::from([UNIVERSAL]);
        let items = slots
            .iter()
            .flatten()
            .map(|(item, _)| Variant::Item(item.clone()));
        let fluids = tanks
            .output
            .iter()
            .chain(&tanks.input)
            .flatten()
            // `getVariants` goes by `FluidStack.getFluid`, which a tag's members are.
            .flat_map(|&(fluid, _)| {
                [
                    Variant::Fluid(fluid),
                    Variant::Fluid(fluid.without_components()),
                ]
            });
        for variant in items.chain(fluids) {
            if let Some(ids) = self.ingredients.get(&variant) {
                pool.extend(ids);
            }
        }
        self.trie.lookup(&pool)
    }

    /// Matches against the recipes in the same order used to build this trie.
    pub fn matching<'a>(
        &self,
        recipe_at: impl Fn(usize) -> &'a Recipe,
        slots: &[Slot],
        tanks: &Tanks,
        cx: &Context,
    ) -> Vec<usize> {
        let mut out: Vec<usize> = self
            .lookup(slots, tanks)
            .into_iter()
            .filter(|&i| {
                apply(
                    &mut slots.to_vec(),
                    &mut tanks.clone(),
                    recipe_at(i),
                    cx,
                    &mut Rng::new(1),
                    true,
                )
                .is_some()
            })
            .collect();
        out.sort_by_key(|&i| std::cmp::Reverse(recipe_at(i).ingredients.len()));
        out
    }
}

/// `getMatchingRecipes`: the recipes that would apply now, found through `RecipeTrie` and then
/// sorted stably by descending item-ingredient count (`Recipe.getIngredients().size()`, which
/// counts item ingredients only, not fluids).
pub fn matching(recipes: &[Recipe], slots: &[Slot], tanks: &Tanks, cx: &Context) -> Vec<usize> {
    let recipe_at = |i: usize| &recipes[i];
    RecipeTrie::new(recipes.len(), recipe_at).matching(recipe_at, slots, tanks, cx)
}

/// A mechanical mixer's block entity (`MechanicalMixerBlockEntity`): the basin operator it is,
/// and its cycle (`tick`): 20 ticks down, the processing time at the bottom, 20 ticks up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mixer {
    pub operator: super::basin_operator::Operator,
    pub running: bool,
    pub running_ticks: i32,
    pub processing_ticks: i32,
}

/// `BasinBlockEntity.recipeBackupCheck`: counted down by each of the basin's lazy ticks
/// (`lazyTick`), which fires when it has run out (`recipeBackupCheck-- > 0` returns until it
/// reads 0) and starts over at 20: the 21st lazy tick, then every 21 lazy ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackupCheck(i32);

impl Default for BackupCheck {
    fn default() -> Self {
        Self(20)
    }
}

impl BackupCheck {
    /// One lazy tick of the basin: whether the backup check is due.
    pub fn lazy_tick(&mut self) -> bool {
        let due = self.0 <= 0;
        self.0 -= 1;
        if due {
            self.0 = 20;
        }
        due
    }
}

/// What a tick of the mixer asks of the glue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixStep {
    None,
    /// At the bottom, the time is up: apply the recipe (`applyBasinRecipe`).
    Apply,
    /// The cycle ended: look at the basin again (`basinChecker.scheduleUpdate`).
    Done,
}

/// `Mth.log2`: the floor of the base-2 logarithm.
fn log2(v: i32) -> i32 {
    31 - (v.max(1) as u32).leading_zeros() as i32
}

impl Mixer {
    /// `BasinOperatingBlockEntity.updateBasin`'s `currentRecipe = recipes.get(0)`, then
    /// `startProcessingBasin`: leaves `processing_ticks` as it was, so the first cycle of a fresh
    /// mixer (0) spends a tick going to -1 before it works the time out, and a cycle stopped
    /// mid-mix resumes its countdown.
    pub fn start(&mut self, recipe: usize) {
        self.operator.recipe = Some(recipe);
        if self.running && self.running_ticks <= 20 {
            return;
        }
        self.running = true;
        self.running_ticks = 0;
    }

    /// `continueWithPreviousRecipe` after `applyBasinRecipe` applied the recipe: the head stays
    /// down for the next one only when nothing waited at the basin's spout before it applied
    /// (`wasEmpty`, `canContinueProcessing`) and the recipe still fits (`matchBasinRecipe`).
    /// Whether it stayed.
    pub fn continue_with_previous_recipe(&mut self, was_empty: bool, still_fits: bool) -> bool {
        if !was_empty || !still_fits {
            return false;
        }
        self.running_ticks = 20;
        true
    }

    /// `onBasinRemoved`: a running mixer's head goes back up (`runningTicks = 40`,
    /// `running = false`). Java's `BasinOperatingBlockEntity.tick` returns after this, but
    /// `MechanicalMixerBlockEntity.tick` goes on to its own checks in the same turn, so the next
    /// [`Mixer::tick`] finds `running_ticks >= 40` and rests the head.
    pub fn basin_removed(&mut self) {
        if self.running {
            self.running = false;
            self.running_ticks = 40;
        }
    }

    /// One server tick at `speed` (rpm, signed); `time` the recipe's processing duration.
    pub fn tick(&mut self, speed: f32, time: i32, medium_speed: f32) -> MixStep {
        // `isSpeedRequirementFulfilled` (`MechanicalMixerBlock`'s medium speed): too slow, the
        // head goes back up as when still.
        let fulfilled = speed.abs() >= medium_speed;
        if self.running_ticks >= 40 {
            self.running = false;
            self.running_ticks = 0;
            return MixStep::Done;
        }
        if !self.running {
            return MixStep::None;
        }
        let speed = speed.abs();
        let mut step = MixStep::None;
        if speed == 0.0 || !fulfilled {
            if self.running_ticks < 20 {
                self.running_ticks = 40 - self.running_ticks;
            } else if self.running_ticks == 20 {
                self.running_ticks += 1;
            }
        }
        if self.running_ticks == 20 {
            if self.processing_ticks < 0 {
                let recipe_speed = if time != 0 { time as f32 / 100.0 } else { 1.0 };
                self.processing_ticks =
                    (log2((512.0 / speed) as i32) * (recipe_speed * 15.0).ceil() as i32 + 1).max(1);
            } else {
                self.processing_ticks -= 1;
                if self.processing_ticks == 0 {
                    self.running_ticks += 1;
                    self.processing_ticks = -1;
                    step = MixStep::Apply;
                }
            }
        }
        if self.running_ticks != 20 {
            self.running_ticks += 1;
        }
        step
    }
}

/// `AllSoundEvents.MIXING`'s events, at their relative volumes and pitches.
pub const MIXING: [(&str, f32, f32); 2] = [
    ("minecraft:block.gilded_blackstone.break", 0.125, 0.5),
    ("minecraft:block.netherrack.break", 0.125, 0.5),
];

/// `MechanicalMixerBlockEntity.tickAudio` at the bottom of a cycle: the mixing noises at `.75`
/// volume and pitch 1 while the head works the bottom, every other tick below 65 RPM
/// (`AnimationTickHolder.getTicks() % 2 == 0` returns early).
pub fn mixing_sound(running_ticks: i32, speed: f32, client_tick: u64) -> Vec<super::sound::Played> {
    if running_ticks != 20 || (speed.abs() < 65.0 && client_tick.is_multiple_of(2)) {
        return Vec::new();
    }
    super::sound::entry(&MIXING, 0.75, 1.0)
}

/// `MechanicalMixerBlockEntity.tick` as its processing time is worked out at the bottom: the
/// whirlpool's sound while the basin holds fluid in its input or output tanks, at `.75` volume and
/// a pitch of `.75` below 65 RPM or `1.5`.
pub fn whirlpool_sound(tanks: &Tanks, speed: f32) -> Option<super::sound::Played> {
    tanks.hold_fluid().then_some((
        "minecraft:block.bubble_column.whirlpool_ambient",
        0.75,
        if speed.abs() < 65.0 { 0.75 } else { 1.5 },
    ))
}

/// The mixer's `runningTicks` a client works out `elapsed` ticks after it was told `told`, as
/// the client's own `tick` runs it on: down to the bottom (20), where it waits for the server,
/// then up again to 40.
pub fn shown_ticks(told: i32, elapsed: i64) -> i32 {
    let elapsed = elapsed.clamp(0, 40) as i32;
    match told {
        t if t < 20 => (t + elapsed).min(20),
        20 => 20,
        t => (t + elapsed).min(40),
    }
}

/// How many times the mixer's own speed its head turns at `ticks` of a running cycle
/// (`MechanicalMixerBlockEntity.getRenderedHeadRotationSpeed`, which `MixerVisual` doubles).
pub fn head_speed(running: bool, ticks: i32) -> f32 {
    match ticks {
        _ if !running => 1.0,
        15..=20 => 4.0,
        _ => 2.0,
    }
}

/// `MechanicalMixerBlockEntity.getRenderedHeadOffset`: how far the head is lowered, in blocks,
/// at `ticks` of a running cycle and `partial` of the frame (7/16 at rest).
pub fn head_offset(running: bool, ticks: i32, partial: f32) -> f32 {
    let ease = |num: f32| (2.0 - (num * std::f32::consts::PI).cos()) / 2.0 - 0.5;
    let offset = if !running {
        0.0
    } else if ticks < 20 {
        ease((ticks as f32 + partial) / 20.0)
    } else if ticks == 20 {
        1.0
    } else {
        ease(((40 - ticks) as f32 - partial) / 20.0)
    };
    offset + 7.0 / 16.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_or_mixer_never_stands_on_a_basin() {
        assert!(!fits_over(Some(crate::Block::Basin)));
        assert!(fits_over(Some(crate::Block::Depot)));
        assert!(fits_over(None), "on anything else it stands");
        assert!(!fits_under(Some(crate::Block::MechanicalPress)));
        assert!(!fits_under(Some(crate::Block::MechanicalMixer)));
        assert!(fits_under(Some(crate::Block::Spout)) && fits_under(None));
    }

    #[test]
    fn the_shown_head_goes_down_waits_and_comes_up() {
        assert_eq!(shown_ticks(0, 5), 5);
        assert_eq!(shown_ticks(0, 30), 20, "it waits at the bottom");
        assert_eq!(shown_ticks(20, 100), 20);
        assert_eq!(shown_ticks(21, 10), 31);
        assert_eq!(shown_ticks(21, 30), 40);
        assert_eq!(head_offset(false, 0, 0.0), 7.0 / 16.0);
        assert_eq!(head_offset(true, 20, 0.5), 1.0 + 7.0 / 16.0);
        assert!((head_offset(true, 0, 0.0) - 7.0 / 16.0).abs() < 1e-6);
    }

    /// `MechanicalMixerBlockEntity.tickAudio`: nothing away from the bottom, the mixing noises
    /// at the bottom at .75 volume and pitch 1, and every other client tick below 65 RPM.
    #[test]
    fn a_mixer_sounds_while_it_works_the_bottom() {
        assert!(mixing_sound(19, 32.0, 0).is_empty());
        assert!(mixing_sound(21, 32.0, 0).is_empty());
        assert_eq!(
            mixing_sound(20, 100.0, 0),
            vec![
                ("minecraft:block.gilded_blackstone.break", 0.09375, 0.5),
                ("minecraft:block.netherrack.break", 0.09375, 0.5),
            ]
        );
        assert!(mixing_sound(20, 32.0, 0).is_empty(), "slow, even tick");
        assert_eq!(mixing_sound(20, 32.0, 1).len(), 2, "slow, odd tick");
        assert!(mixing_sound(20, 64.0, 0).is_empty(), "64 RPM is slow too");
        assert_eq!(mixing_sound(20, 65.0, 0).len(), 2, "65 RPM is not");
    }

    /// The whirlpool's pitch halves below 65 RPM.
    #[test]
    fn a_basins_whirlpool_sounds_deeper_below_65_rpm() {
        let water = Tanks {
            input: [Some((Fluid::Water, 250)), None],
            ..Tanks::default()
        };
        let sound = |speed| whirlpool_sound(&water, speed).unwrap();
        assert_eq!(sound(32.0).2, 0.75);
        assert_eq!(sound(-32.0).2, 0.75);
        assert_eq!(sound(65.0).2, 1.5);
        assert_eq!(
            sound(128.0),
            ("minecraft:block.bubble_column.whirlpool_ambient", 0.75, 1.5)
        );
    }

    /// `MechanicalMixerBlockEntity.tick` asks both of the basin's tank pairs (`getTanks`).
    #[test]
    fn a_basins_whirlpool_sounds_for_fluid_in_either_tank_pair() {
        let some = Some((Fluid::Water, 1));
        let heard = |input, output| whirlpool_sound(&Tanks { input, output }, 64.0).is_some();
        assert!(!heard([None; 2], [None; 2]));
        assert!(heard([None, some], [None; 2]));
        assert!(heard([None; 2], [some, None]));
        assert!(heard([None; 2], [None, some]));
        assert!(!heard([None; 2], [Some((Fluid::Water, 0)), None]));
    }

    #[test]
    fn the_head_turns_faster_while_mixing_and_fastest_at_the_bottom() {
        assert_eq!(head_speed(false, 17), 1.0);
        assert_eq!(head_speed(true, 14), 2.0);
        assert_eq!(head_speed(true, 15), 4.0);
        assert_eq!(head_speed(true, 20), 4.0);
        assert_eq!(head_speed(true, 21), 2.0);
    }

    fn alloy() -> Recipe {
        Recipe {
            id: "create:mixing/andesite_alloy".into(),
            ingredients: vec![
                vec!["minecraft:andesite".into()],
                vec!["minecraft:iron_nugget".into(), "create:zinc_nugget".into()],
            ],
            results: vec![Output {
                item: "create:andesite_alloy".into(),
                count: 1,
                chance: 1.0,
            }],
            time: 0,
            heat: HeatReq::None,
            fluids: vec![],
            fluid_results: vec![],
        }
    }

    fn cx(heat: Heat) -> Context<'static> {
        Context {
            heat,
            max: &|_| 64,
            remainder: &|_| None,
            spout: false,
        }
    }

    fn run(slots: &mut [Slot], tanks: &mut Tanks, r: &Recipe, heat: Heat, test: bool) -> bool {
        apply(slots, tanks, r, &cx(heat), &mut Rng::new(1), test).is_some()
    }

    #[test]
    fn a_recipe_takes_one_of_each_and_fills_the_outputs() {
        let mut slots: Vec<Slot> = vec![None; SLOTS];
        slots[0] = Some(("minecraft:andesite".into(), 2));
        slots[1] = Some(("minecraft:iron_nugget".into(), 1));
        let r = alloy();
        assert_eq!(
            matching(
                std::slice::from_ref(&r),
                &slots,
                &Tanks::default(),
                &cx(Heat::None)
            ),
            vec![0]
        );
        assert!(run(
            &mut slots,
            &mut Tanks::default(),
            &r,
            Heat::None,
            false
        ));
        assert_eq!(slots[0], Some(("minecraft:andesite".into(), 1)));
        assert_eq!(slots[1], None);
        assert_eq!(slots[9], Some(("create:andesite_alloy".into(), 1)));
        assert!(
            !run(&mut slots, &mut Tanks::default(), &r, Heat::None, true),
            "no nugget left"
        );
        let brass = Recipe {
            heat: HeatReq::Heated,
            ..alloy()
        };
        slots[1] = Some(("minecraft:iron_nugget".into(), 1));
        assert!(!run(
            &mut slots,
            &mut Tanks::default(),
            &brass,
            Heat::Smouldering,
            true
        ));
        assert!(run(
            &mut slots,
            &mut Tanks::default(),
            &brass,
            Heat::Kindled,
            true
        ));
    }

    #[test]
    fn ingredients_come_from_the_outputs_too() {
        let mut slots: Vec<Slot> = vec![None; SLOTS];
        slots[9] = Some(("minecraft:andesite".into(), 1));
        slots[10] = Some(("create:zinc_nugget".into(), 3));
        assert!(run(
            &mut slots,
            &mut Tanks::default(),
            &alloy(),
            Heat::None,
            false
        ));
        assert_eq!(slots[9], Some(("create:andesite_alloy".into(), 1)));
        assert_eq!(slots[10], Some(("create:zinc_nugget".into(), 2)));
    }

    #[test]
    fn a_result_goes_only_onto_the_one_stack_of_its_item() {
        let mut slots: Vec<Slot> = vec![None; SLOTS];
        slots[0] = Some(("minecraft:andesite".into(), 1));
        slots[1] = Some(("minecraft:iron_nugget".into(), 1));
        slots[9] = Some(("create:andesite_alloy".into(), 64));
        let before = slots.clone();
        assert!(!run(
            &mut slots,
            &mut Tanks::default(),
            &alloy(),
            Heat::None,
            false
        ));
        assert_eq!(slots, before);
        let mut outputs: Vec<Slot> = vec![None; 9];
        outputs[1] = Some(("x".into(), 63));
        assert_eq!(insert_one_stack(&mut outputs, "x", 3, 64), 2);
        assert_eq!(outputs[1], Some(("x".into(), 64)));
        assert_eq!(outputs[0], None);
        outputs[4] = Some(("x".into(), 1));
        assert_eq!(insert_one_stack(&mut outputs, "x", 1, 64), 1);
    }

    #[test]
    fn crafting_remainders_join_the_results() {
        let honey = Recipe {
            id: "crafting:minecraft:honey_bottle:2".into(),
            ingredients: vec![vec!["minecraft:honey_bottle".into()]; 4],
            results: vec![Output {
                item: "minecraft:honey_block".into(),
                count: 1,
                chance: 1.0,
            }],
            time: 0,
            heat: HeatReq::None,
            fluids: vec![],
            fluid_results: vec![],
        };
        let mut slots: Vec<Slot> = vec![None; SLOTS];
        slots[0] = Some(("minecraft:honey_bottle".into(), 5));
        let cx = Context {
            remainder: &|i| {
                (i == "minecraft:honey_bottle").then(|| "minecraft:glass_bottle".into())
            },
            ..cx(Heat::None)
        };
        let made = apply(
            &mut slots,
            &mut Tanks::default(),
            &honey,
            &cx,
            &mut Rng::new(1),
            false,
        );
        assert_eq!(made.map(|m| m.len()), Some(5));
        assert_eq!(slots[0], Some(("minecraft:honey_bottle".into(), 1)));
        assert_eq!(slots[9], Some(("minecraft:honey_block".into(), 1)));
        assert_eq!(slots[10], Some(("minecraft:glass_bottle".into(), 4)));
    }

    #[test]
    fn fluid_ingredients_drain_the_outputs_first_and_one_tank_each() {
        let twice = Recipe {
            id: "test:twice".into(),
            ingredients: vec![vec!["minecraft:sugar".into()]],
            results: vec![],
            time: 0,
            heat: HeatReq::None,
            fluids: vec![
                (Ingredient::Fluid(Fluid::Water), 600),
                (Ingredient::Fluid(Fluid::Water), 600),
            ],
            fluid_results: vec![],
        };
        let mut slots: Vec<Slot> = vec![None; SLOTS];
        slots[0] = Some(("minecraft:sugar".into(), 2));
        let mut tanks = Tanks {
            input: [Some((Fluid::Water, 1000)), None],
            output: [Some((Fluid::Water, 600)), None],
        };
        assert!(run(&mut slots, &mut tanks, &twice, Heat::None, false));
        assert_eq!(tanks.output[0], None);
        assert_eq!(tanks.input[0], Some((Fluid::Water, 400)));
        // Both counted on the one tank: neither pass can take 1200 from 1000, so nothing is
        // consumed.
        tanks.input[0] = Some((Fluid::Water, 1000));
        assert!(!run(
            &mut slots.clone(),
            &mut tanks.clone(),
            &twice,
            Heat::None,
            true
        ));
        assert!(!run(&mut slots, &mut tanks, &twice, Heat::None, false));
        assert_eq!(slots[0], Some(("minecraft:sugar".into(), 1)));
        assert_eq!(tanks.input[0], Some((Fluid::Water, 1000)));
    }

    #[test]
    fn a_tag_ingredient_takes_any_fluid_in_the_tag() {
        // `SizedFluidIngredient.test` (BasinRecipe.java:121): any fluid in `c:milk`, another
        // mod's and one with components included.
        let milks = crate::tank::learn_tag(
            "c:lane_test_milks",
            vec!["minecraft:milk".into(), "lane_test:goat_milk".into()],
        );
        let r = Recipe {
            id: "create:mixing/chocolate".into(),
            ingredients: vec![vec!["minecraft:sugar".into()]],
            results: vec![],
            time: 0,
            heat: HeatReq::None,
            fluids: vec![(Ingredient::Tag(milks), 250)],
            fluid_results: vec![(Fluid::Chocolate, 250)],
        };
        let goat = Fluid::of_registry_id("lane_test:goat_milk").unwrap();
        let goat_with = Fluid::of_key("lane_test:goat_milk#0a00").unwrap();
        for (milk, takes) in [(goat, true), (goat_with, true), (Fluid::Honey, false)] {
            let mut slots: Vec<Slot> = vec![None; SLOTS];
            slots[0] = Some(("minecraft:sugar".into(), 1));
            let mut tanks = Tanks::default();
            fill_variety(&mut tanks.input, milk, 250);
            assert_eq!(
                matching(std::slice::from_ref(&r), &slots, &tanks, &cx(Heat::None)),
                if takes { vec![0] } else { vec![] },
                "{milk:?}"
            );
        }
    }

    #[test]
    fn chocolate_takes_milk_through_the_milk_tag_the_game_leaves_empty() {
        // data/create/recipe/mixing/chocolate.json names `c:milk`, which holds nothing on Dev
        // `814d486`; NeoForge's milk is in it all the same.
        let milk = crate::tank::learn_tag("c:milk", Vec::new());
        let r = Recipe {
            id: "create:mixing/chocolate".into(),
            ingredients: vec![
                vec!["minecraft:sugar".into()],
                vec!["minecraft:cocoa_beans".into()],
            ],
            results: vec![],
            time: 0,
            heat: HeatReq::Heated,
            fluids: vec![(Ingredient::Tag(milk), 250)],
            fluid_results: vec![(Fluid::Chocolate, 250)],
        };
        let mut slots: Vec<Slot> = vec![None; SLOTS];
        slots[0] = Some(("minecraft:sugar".into(), 1));
        slots[1] = Some(("minecraft:cocoa_beans".into(), 1));
        let mut tanks = Tanks::default();
        fill_variety(&mut tanks.input, Fluid::Milk, 250);
        assert_eq!(
            matching(std::slice::from_ref(&r), &slots, &tanks, &cx(Heat::Kindled)),
            vec![0]
        );
        assert!(run(&mut slots, &mut tanks, &r, Heat::Kindled, false));
        assert_eq!(tanks.output[0], Some((Fluid::Chocolate, 250)));
    }

    #[test]
    fn chocolate_takes_milk_from_a_tank_and_fills_an_output() {
        // data/create/recipe/mixing/chocolate.json: sugar, cocoa beans, 250 milk -> 250 chocolate.
        let r = Recipe {
            id: "create:mixing/chocolate".into(),
            ingredients: vec![
                vec!["minecraft:sugar".into()],
                vec!["minecraft:cocoa_beans".into()],
            ],
            results: vec![],
            time: 0,
            heat: HeatReq::Heated,
            fluids: vec![(Ingredient::Fluid(Fluid::Milk), 250)],
            fluid_results: vec![(Fluid::Chocolate, 250)],
        };
        let mut slots: Vec<Slot> = vec![None; SLOTS];
        slots[0] = Some(("minecraft:sugar".into(), 2));
        slots[1] = Some(("minecraft:cocoa_beans".into(), 2));
        let mut tanks = Tanks::default();
        assert!(
            !run(
                &mut slots.clone(),
                &mut tanks.clone(),
                &r,
                Heat::Kindled,
                true
            ),
            "no milk"
        );
        assert_eq!(fill_variety(&mut tanks.input, Fluid::Milk, 400), 400);
        assert_eq!(
            matching(std::slice::from_ref(&r), &slots, &tanks, &cx(Heat::Kindled)),
            vec![0]
        );
        assert!(run(&mut slots, &mut tanks, &r, Heat::Kindled, false));
        assert_eq!(tanks.input[0], Some((Fluid::Milk, 150)));
        assert_eq!(tanks.output[0], Some((Fluid::Chocolate, 250)));
        assert!(
            !run(
                &mut slots.clone(),
                &mut tanks.clone(),
                &r,
                Heat::Kindled,
                true
            ),
            "150 left"
        );
        assert_eq!(
            drain(&mut tanks.output, 1000),
            Some((Fluid::Chocolate, 250))
        );
    }

    #[test]
    fn the_mixer_goes_down_mixes_and_comes_back() {
        let mut m = Mixer::default();
        m.start(0);
        let mut applied_at = None;
        for t in 0..200 {
            match m.tick(64.0, 0, 30.0) {
                MixStep::Apply => applied_at = Some(t),
                MixStep::Done => {
                    // 64 rpm: log2(8) × 15 + 1 = 46 ticks at the bottom, after the tick a fresh
                    // mixer (`processing_ticks` 0) spends going to -1.
                    assert_eq!(applied_at, Some(20 + 1 + 46));
                    // The applying tick moves on twice (21, then 22): 19 more ticks up.
                    assert_eq!(t, applied_at.unwrap() + 19);
                    return;
                }
                MixStep::None => {}
            }
        }
        panic!("the cycle never ended");
    }

    /// Ticks `m` at 64 rpm until the cycle ends; the tick the recipe applies on.
    fn run_cycle(m: &mut Mixer) -> i32 {
        let mut applied_at = None;
        for t in 0..200 {
            match m.tick(64.0, 0, 30.0) {
                MixStep::Apply => applied_at = Some(t),
                MixStep::Done => return applied_at.expect("done before applying"),
                MixStep::None => {}
            }
        }
        panic!("the cycle never ended");
    }

    #[test]
    fn the_first_cycle_of_a_mixer_is_a_tick_longer_than_the_second() {
        let mut m = Mixer::default();
        m.start(0);
        let first = run_cycle(&mut m);
        m.start(0);
        let second = run_cycle(&mut m);
        assert_eq!(first, 20 + 1 + 46);
        assert_eq!(second, 20 + 46);
    }

    /// Ticks `m` at 64 rpm to the tick it applies its recipe on.
    fn run_to_apply(m: &mut Mixer) {
        for _ in 0..200 {
            if m.tick(64.0, 0, 30.0) == MixStep::Apply {
                return;
            }
        }
        panic!("the recipe never applied");
    }

    #[test]
    fn a_mixer_stays_down_for_a_recipe_that_still_fits() {
        let mut m = Mixer::default();
        m.start(0);
        run_to_apply(&mut m);
        assert!(m.continue_with_previous_recipe(true, true));
        assert_eq!(m.running_ticks, 20);
        // Still at the bottom: a new countdown, then the next apply, with no trip up between.
        assert_eq!(m.tick(64.0, 0, 30.0), MixStep::None);
        assert_eq!((m.running_ticks, m.running), (20, true));
        run_to_apply(&mut m);
    }

    #[test]
    fn a_mixer_goes_up_when_the_recipe_no_longer_fits() {
        let mut m = Mixer::default();
        m.start(0);
        run_to_apply(&mut m);
        assert!(!m.continue_with_previous_recipe(true, false));
        assert_eq!(m.running_ticks, 22);
        // Back up in 18 more ticks, then done.
        for _ in 0..18 {
            assert_eq!(m.tick(64.0, 0, 30.0), MixStep::None);
        }
        assert_eq!(m.tick(64.0, 0, 30.0), MixStep::Done);
    }

    /// `wasEmpty = basin.canContinueProcessing()`: results that waited at the spout before the
    /// recipe applied stop the mixer from staying down, whatever the basin holds now.
    #[test]
    fn a_mixer_does_not_stay_down_while_results_waited_at_the_spout() {
        let mut m = Mixer::default();
        m.start(0);
        run_to_apply(&mut m);
        assert!(!m.continue_with_previous_recipe(false, true));
        assert_eq!(m.running_ticks, 22);
        // It comes back up and ends the cycle (the glue then looks at the basin again).
        let mut ticks = 0;
        while m.tick(64.0, 0, 30.0) != MixStep::Done {
            ticks += 1;
            assert!(ticks < 40, "the cycle never ended");
        }
        assert!(!m.running);
    }

    /// `isSpeedRequirementFulfilled`: the mixer needs `MEDIUM`, `gauge::MEDIUM_SPEED`, so 16 rpm
    /// sends a started head back up without mixing and 32 rpm mixes (512 / 32 = 16, log2 4:
    /// 4 × 15 + 1 = 61 ticks at the bottom).
    #[test]
    fn a_mixer_below_medium_speed_never_mixes() {
        let mut slow = Mixer::default();
        slow.start(0);
        assert_eq!(slow.tick(16.0, 0, 30.0), MixStep::None);
        assert_eq!(slow.tick(16.0, 0, 30.0), MixStep::Done);
        assert!(!slow.running);

        let mut medium = Mixer::default();
        medium.start(0);
        let mut applied_at = None;
        for t in 0..200 {
            if medium.tick(32.0, 0, 30.0) == MixStep::Apply {
                applied_at = Some(t);
                break;
            }
        }
        assert_eq!(applied_at, Some(20 + 1 + 61));
    }

    #[test]
    fn a_mixer_stopped_mid_mix_resumes_its_countdown() {
        let mut m = Mixer::default();
        m.start(0);
        while m.processing_ticks != 30 {
            assert_eq!(m.tick(64.0, 0, 30.0), MixStep::None);
        }
        // Stopped: the head goes back up without applying.
        loop {
            match m.tick(0.0, 0, 30.0) {
                MixStep::Done => break,
                step => assert_eq!(step, MixStep::None),
            }
        }
        assert_eq!(m.processing_ticks, 30);
        m.start(0);
        assert_eq!(m.processing_ticks, 30);
        // Down 20 ticks, then 30 ticks counted down from the kept value.
        assert_eq!(run_cycle(&mut m), 20 + 30 - 1);
    }
}

/// Where `Block.popResource` starts an item at `pos` (`BasinBlockEntity.destroy`): the block's
/// middle moved by `Mth.nextDouble(random, -0.25, 0.25)` for each of the three `draws` (x, y, z),
/// and down half an item's height (0.125).
pub fn pop_resource_position(pos: [i32; 3], draws: [f64; 3]) -> [f64; 3] {
    let jitter = |i: usize| f64::from(pos[i]) + 0.5 + (draws[i] * 0.5 - 0.25);
    [jitter(0), jitter(1) - 0.125, jitter(2)]
}

#[cfg(test)]
mod flow_source_tests {
    use super::*;
    #[test]
    fn source_filter_can_extract_the_second_output_fluid() {
        let mut outputs = [Some((Fluid::Water, 500)), Some((Fluid::Lava, 250))];
        assert_eq!(
            drain_matching(&mut outputs, 16, Some(Fluid::Lava)),
            Some((Fluid::Lava, 16))
        );
        assert_eq!(
            outputs,
            [Some((Fluid::Water, 500)), Some((Fluid::Lava, 234))]
        );
    }

    #[test]
    fn a_pipe_drains_one_fluid_across_all_four_tanks() {
        let mut tanks = Tanks {
            input: [Some((Fluid::Water, 400)), Some((Fluid::Lava, 50))],
            output: [Some((Fluid::Water, 100)), None],
        };
        assert_eq!(tanks.drain_combined(250, None), Some((Fluid::Water, 250)));
        assert_eq!(tanks.output, [None, None]);
        assert_eq!(
            tanks.input,
            [Some((Fluid::Water, 250)), Some((Fluid::Lava, 50))]
        );
        assert_eq!(
            tanks.drain_combined(1000, Some(Fluid::Lava)),
            Some((Fluid::Lava, 50))
        );
        assert_eq!(tanks.drain_combined(1000, None), Some((Fluid::Water, 250)));
        assert_eq!(tanks.drain_combined(1, None), None);
    }
}

#[cfg(test)]
mod admits_tests {
    use super::*;

    #[test]
    fn a_popped_resource_starts_within_a_quarter_block_of_the_middle_and_below_it() {
        assert_eq!(
            pop_resource_position([10, 64, -3], [0.0, 0.5, 0.75]),
            [10.25, 64.375, -2.375]
        );
    }

    fn same(a: &&str, b: &&str) -> bool {
        a == b
    }

    #[test]
    fn only_the_first_empty_input_takes_an_item() {
        let slots = [Some("a"), None, None];
        assert!(admits_slot(&slots, 1, &"b", same));
        assert!(!admits_slot(&slots, 2, &"b", same));
    }

    #[test]
    fn another_slot_holding_the_item_refuses() {
        let slots = [Some("a"), None];
        assert!(!admits_slot(&slots, 1, &"a", same));
    }

    #[test]
    fn the_slot_holding_the_item_takes_more() {
        let slots = [Some("a"), Some("b")];
        assert!(admits_slot(&slots, 0, &"a", same));
    }

    #[test]
    fn output_slots_refuse() {
        let slots = vec![None; SLOTS];
        assert!(!admits_slot(&slots, OUTPUTS.start, &"a", same));
    }

    #[test]
    fn the_trie_finds_subsets_depth_first_in_key_order() {
        let mut trie = IntArrayTrie::new();
        trie.insert(&[2, 3], "c");
        trie.insert(&[3], "d");
        trie.insert(&[1, 2], "a");
        trie.insert(&[], "e");
        trie.insert(&[1], "b");
        trie.insert(&[1], "b2");
        trie.insert(&[4], "never");
        let lookup = |pool: &[u32]| trie.lookup(&pool.iter().copied().collect());
        assert_eq!(lookup(&[1, 2, 3]), ["e", "b", "b2", "a", "c", "d"]);
        assert_eq!(lookup(&[3, 1]), ["e", "b", "b2", "d"]);
        assert_eq!(lookup(&[2, 3]), ["e", "c", "d"]);
        assert_eq!(lookup(&[2]), ["e"], "a key needs all of its ids");
        assert_eq!(lookup(&[]), ["e"]);
    }

    fn cx(heat: Heat) -> Context<'static> {
        Context {
            heat,
            max: &|_| 64,
            remainder: &|_| None,
            spout: false,
        }
    }

    fn recipe(id: &str, items: &[&str], fluids: &[(Fluid, u32)]) -> Recipe {
        Recipe {
            id: id.into(),
            ingredients: items.iter().map(|i| vec![(*i).into()]).collect(),
            results: vec![Output {
                item: "minecraft:stick".into(),
                count: 1,
                chance: 1.0,
            }],
            time: 0,
            heat: HeatReq::None,
            fluids: fluids
                .iter()
                .map(|&(f, n)| (Ingredient::Fluid(f), n))
                .collect(),
            fluid_results: vec![],
        }
    }

    #[test]
    fn packed_mud_comes_before_mud_mixing_in_either_list_order() {
        let mud_mixing = recipe(
            "create:mixing/mud_by_mixing",
            &["minecraft:dirt"],
            &[(Fluid::Water, 250)],
        );
        let packed_mud = recipe(
            "minecraft:packed_mud",
            &["minecraft:mud", "minecraft:wheat"],
            &[],
        );
        let mut slots: Vec<Slot> = vec![None; SLOTS];
        slots[0] = Some(("minecraft:dirt".into(), 1));
        slots[1] = Some(("minecraft:mud".into(), 1));
        slots[2] = Some(("minecraft:wheat".into(), 1));
        let mut tanks = Tanks::default();
        tanks.input[0] = Some((Fluid::Water, 1000));
        for list in [
            [mud_mixing.clone(), packed_mud.clone()],
            [packed_mud.clone(), mud_mixing.clone()],
        ] {
            let found: Vec<&str> = matching(&list, &slots, &tanks, &cx(Heat::None))
                .into_iter()
                .map(|i| list[i].id.as_str())
                .collect();
            assert_eq!(
                found,
                ["minecraft:packed_mud", "create:mixing/mud_by_mixing"]
            );
        }
    }

    #[test]
    fn more_ingredients_come_first_whatever_the_trie_order() {
        let two = recipe("minecraft:a", &["minecraft:dirt", "minecraft:mud"], &[]);
        let three = recipe(
            "create:b",
            &["minecraft:dirt", "minecraft:mud", "minecraft:wheat"],
            &[],
        );
        let mut slots: Vec<Slot> = vec![None; SLOTS];
        slots[0] = Some(("minecraft:dirt".into(), 1));
        slots[1] = Some(("minecraft:mud".into(), 1));
        slots[2] = Some(("minecraft:wheat".into(), 1));
        let list = [two, three];
        let found = matching(&list, &slots, &Tanks::default(), &cx(Heat::None));
        assert_eq!(found, vec![1, 0]);
    }

    #[test]
    fn sort_counts_item_ingredients_only_not_fluids() {
        // `BasinOperatingBlockEntity.getMatchingRecipes` sorts by `r.getIngredients().size()`,
        // which counts item ingredients only (`ProcessingRecipe.getFluidIngredients` is separate).
        // Even with a `minecraft:` id (visited earlier in the trie), 1 item + 1 fluid must come
        // after a `create:` recipe with 2 item ingredients.
        let one_item_one_fluid = recipe(
            "minecraft:wet_dirt",
            &["minecraft:dirt"],
            &[(Fluid::Water, 250)],
        );
        let two_items = recipe(
            "create:two_items",
            &["minecraft:mud", "minecraft:wheat"],
            &[],
        );
        let mut slots: Vec<Slot> = vec![None; SLOTS];
        slots[0] = Some(("minecraft:dirt".into(), 1));
        slots[1] = Some(("minecraft:mud".into(), 1));
        slots[2] = Some(("minecraft:wheat".into(), 1));
        let mut tanks = Tanks::default();
        tanks.input[0] = Some((Fluid::Water, 1000));
        let list = [one_item_one_fluid, two_items];
        let found: Vec<&str> = matching(&list, &slots, &tanks, &cx(Heat::None))
            .into_iter()
            .map(|i| list[i].id.as_str())
            .collect();
        assert_eq!(found, ["create:two_items", "minecraft:wet_dirt"]);
    }

    #[test]
    fn a_removed_basin_rests_a_running_mixer_in_the_same_turn() {
        // `onBasinRemoved` sets `runningTicks = 40`; `MechanicalMixerBlockEntity.tick` goes on in
        // the same turn and rests the head (`running = false`, `runningTicks = 0`).
        let mut m = Mixer::default();
        m.start(0);
        for _ in 0..10 {
            m.tick(64.0, 0, 30.0);
        }
        assert!(m.running && m.running_ticks == 10);
        m.basin_removed();
        assert_eq!(m.tick(64.0, 0, 30.0), MixStep::Done);
        assert!(!m.running);
        assert_eq!(m.running_ticks, 0);
    }

    #[test]
    fn a_removed_basin_leaves_a_resting_mixer_alone() {
        let mut m = Mixer::default();
        m.basin_removed();
        assert_eq!(m, Mixer::default());
        assert_eq!(m.tick(64.0, 0, 30.0), MixStep::None);
    }

    #[test]
    fn the_backup_check_is_due_on_the_21st_lazy_tick_then_every_21st() {
        let mut check = BackupCheck::default();
        let due: Vec<u32> = (1..=63).filter(|_| check.lazy_tick()).collect();
        assert_eq!(due, [21, 42, 63]);
    }

    #[test]
    fn the_backup_check_counts_a_basin_s_own_lazy_ticks_not_game_ticks() {
        // A basin's lazy ticks: at its first tick, then every 11 (`SmartBlockEntity`, rate 10).
        let mut lazy = crate::block_entity::SmartBlockEntity::default();
        let mut check = BackupCheck::default();
        let due: Vec<u32> = (1..=460)
            .filter(|_| lazy.tick() && check.lazy_tick())
            .collect();
        // The first lazy tick is tick 1, then every 11th: the 21st is tick 220, then 231 apart.
        assert_eq!(due, [220, 451]);
    }

    #[test]
    fn a_result_over_a_tank_s_worth_spills_into_the_second_output() {
        let mut out = [None, None];
        assert_eq!(fill_variety(&mut out, Fluid::Honey, 1500), 1500);
        assert_eq!(out, [Some((Fluid::Honey, 1000)), Some((Fluid::Honey, 500))]);
    }

    #[test]
    fn heat_below_a_basin_is_any_blocks_blaze_property_then_a_passive_heater() {
        // Any block's `blaze`, even when it is also in the passive heater tag.
        assert_eq!(
            heat_of(Some(Heat::Kindled), true, Some(true)),
            Heat::Kindled
        );
        assert_eq!(heat_of(Some(Heat::None), true, Some(true)), Heat::None);
        // A passive heater smoulders, unless it is a campfire that is out.
        assert_eq!(heat_of(None, true, None), Heat::Smouldering);
        assert_eq!(heat_of(None, true, Some(true)), Heat::Smouldering);
        assert_eq!(heat_of(None, true, Some(false)), Heat::None);
        assert_eq!(heat_of(None, false, Some(true)), Heat::None);
        // `BlockHelper.isNotUnheated`: a campfire's lit wins over a blaze property, and a
        // `blaze` of `none` is unheated.
        assert!(!not_unheated(None, Some(Heat::None)));
        assert!(not_unheated(None, Some(Heat::Smouldering)));
        assert!(not_unheated(Some(true), Some(Heat::None)));
        assert!(!not_unheated(Some(false), Some(Heat::Kindled)));
        assert!(not_unheated(None, None));
    }

    #[test]
    fn a_blaze_property_names_create_s_heats_and_nothing_else() {
        assert_eq!(Heat::from_name("none"), Some(Heat::None));
        assert_eq!(Heat::from_name("smouldering"), Some(Heat::Smouldering));
        assert_eq!(Heat::from_name("fading"), Some(Heat::Fading));
        assert_eq!(Heat::from_name("kindled"), Some(Heat::Kindled));
        assert_eq!(Heat::from_name("seething"), Some(Heat::Seething));
        assert_eq!(Heat::from_name("hot"), None);
        for heat in [
            Heat::None,
            Heat::Smouldering,
            Heat::Fading,
            Heat::Kindled,
            Heat::Seething,
        ] {
            assert_eq!(Heat::from_name(crate::burner::heat_name(heat)), Some(heat));
        }
    }

    #[test]
    fn empty_basin_detects_items_and_fluids_across_inputs_and_outputs() {
        let empty = vec![None; SLOTS];
        assert!(is_empty(&empty, &Tanks::default()));

        let mut with_output = empty.clone();
        with_output[OUTPUTS.start] = Some(("minecraft:iron_ingot".into(), 1));
        assert!(!is_empty(&with_output, &Tanks::default()));

        let with_input_fluid = Tanks {
            input: [Some((Fluid::Water, 1)), None],
            output: [None, None],
        };
        assert!(!is_empty(&empty, &with_input_fluid));

        let with_output_fluid = Tanks {
            input: [None, None],
            output: [None, Some((Fluid::Lava, 1))],
        };
        assert!(!is_empty(&empty, &with_output_fluid));
    }
}
