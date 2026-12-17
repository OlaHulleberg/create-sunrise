//! The basin and what works on it: the mechanical mixer (`MechanicalMixerBlockEntity`), the
//! press compacting (`MechanicalPressBlockEntity` as a basin operator), and the blaze burner
//! heating it (`BlazeBurnerBlockEntity`).

use super::{recipes, stacks};
use crate::glue::items;
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{Compound, ItemStack, PlayerRef, Tag};
use create_engine::basin::{self, MixStep};
use create_engine::basin_operator::CRAFTED;
use create_engine::fan::Heat;
use create_engine::kinetics::Dir;
use create_engine::processing::{Output, Rng, Slot};
use create_engine::{Block, burner};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    /// The square crafting recipe a press is compacting with, by dimension and press.
    static PRESS_CRAFTED: RefCell<HashMap<(usize, [i32; 3]), basin::Recipe>> =
        RefCell::new(HashMap::new());
    /// `canCompress` answers by item: its 3×3 and 2×2 crafting recipes of only it. Forgotten
    /// with the recipes (a data reload or the world closing).
    static COMPRESSED: RefCell<HashMap<String, Vec<basin::Recipe>>> = RefCell::new(HashMap::new());
}

/// `BasinInventory.insertItem`: the inputs take a stack only in their first empty slot, and
/// none while another input holds the same item and components; the outputs take nothing.
pub(crate) fn admits(slots: &[Option<ItemStack>], slot: usize, stack: &ItemStack) -> bool {
    basin::admits_slot(slots, slot, stack, |a, b| a.is_stackable_with(b))
}

/// Forgets what was kept for the world.
pub fn clear() {
    PRESS_CRAFTED.with_borrow_mut(HashMap::clear);
    COMPRESSED.with_borrow_mut(HashMap::clear);
    MIXER_SHOWN.with_borrow_mut(HashMap::clear);
    BACKUP.with_borrow_mut(HashMap::clear);
}

/// The recipes were read again: what was worked out from them goes.
pub fn recipes_changed() {
    COMPRESSED.with_borrow_mut(HashMap::clear);
}

/// The heat under a basin (`BasinBlockEntity.getHeatLevelOf`): any block's `blaze` property,
/// smouldering for another passive heater, else none.
pub fn basin_heat(lv: &ServerLevel<'_>, basin: [i32; 3]) -> Heat {
    let under = [basin[0], basin[1] - 1, basin[2]];
    // Not only a blaze burner: any block with Create's `blaze` property heats by it.
    let blaze = lv
        .property(under, "blaze")
        .as_deref()
        .and_then(Heat::from_name);
    // `BlockHelper.isNotUnheated` reads a campfire's `lit`, and only a campfire's.
    let campfire_lit = if lv.block_tagged(under, "minecraft:campfires") {
        lv.property(under, "lit").map(|lit| lit != "false")
    } else {
        None
    };
    basin::heat_of(
        blaze,
        lv.block_tagged(under, "create:passive_boiler_heaters"),
        campfire_lit,
    )
}

/// Whether the block at `p` is a basin.
pub fn basin_at(lv: &ServerLevel<'_>, p: [i32; 3]) -> bool {
    lv.info(p).is_some_and(|(b, _)| b == Block::Basin)
}

/// A basin's tanks (none: empty).
pub fn basin_tanks(dim: usize, pos: [i32; 3]) -> basin::Tanks {
    with_world(|w| w.dims[dim].basin_fluids.get(&pos).copied())
        .flatten()
        .unwrap_or_default()
}

/// The key of a basin's block entity data its clients read its tanks from: fluid index (-1 for
/// none) and amount of the inputs, then the outputs.
pub const FLUIDS_KEY: &str = "BasinFluids";
/// The keys of the potions `FLUIDS_KEY` numbers (`fluids::fluid_keys`).
pub const FLUIDS_KEYS_KEY: &str = "BasinFluids_fluids";
/// The key of a basin's block entity data its clients read its stacks from (`id`, `count`), in
/// slot order: a client's block entity has no slots.
pub const ITEMS_KEY: &str = "BasinItems";
/// The key of a mixer's block entity data its clients run its head from: `T`, its running ticks
/// when told, and `S`, the game time it was told at; none when it rests.
pub const MIXER_KEY: &str = "Mixer";
/// A blaze burner's blaze wears goggles (`BlazeBurnerBlockEntity.goggles`).
pub const GOGGLES_KEY: &str = "Goggles";

/// A running mixer's running ticks as its clients were last told, and the game time then.
type Told = (i32, i64);

/// A mixer by dimension and position.
type Placed = (usize, [i32; 3]);

thread_local! {
    /// What each mixer's clients were last told, by dimension and mixer: none at rest.
    static MIXER_SHOWN: RefCell<HashMap<Placed, Option<Told>>> =
        RefCell::new(HashMap::new());
    /// Each loaded basin's `recipeBackupCheck`, by dimension and basin.
    static BACKUP: RefCell<HashMap<(usize, [i32; 3]), basin::BackupCheck>> =
        RefCell::new(HashMap::new());
}

/// Puts each value under its key in the data of the block entity at `pos` (none: takes it
/// away), which sends it to its clients; nothing when it holds them already.
pub(super) fn set_shown(lv: &mut ServerLevel<'_>, pos: [i32; 3], values: &[(&str, Option<Tag>)]) {
    let Some(entity) = crate::glue::fluids::shown_entity(lv, pos) else {
        return;
    };
    let Some(mut data) = entity.data(&*lv.host) else {
        return;
    };
    let mut changed = false;
    for (key, value) in values {
        if data.get(&(*key).into()) == value.as_ref() {
            continue;
        }
        changed = true;
        match value {
            Some(v) => {
                data.insert((*key).into(), v.clone());
            }
            None => {
                data.remove(&(*key).into());
            }
        }
    }
    if changed {
        let _ = entity.replace_data(&mut *lv.host, data);
    }
}

/// The basins whose tanks or slots changed this tick tell their clients (`FLUIDS_KEY`,
/// `ITEMS_KEY`).
pub fn show_basins(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let changed = with_world(|w| {
        let c = &mut w.dims[dim].basin_changes;
        if c.is_empty() {
            Vec::new()
        } else {
            std::mem::take(c)
        }
    })
    .unwrap_or_default();
    let mut changed = changed;
    changed.sort();
    changed.dedup();
    for pos in changed {
        if !lv.is_loaded(pos) || !basin_at(lv, pos) {
            continue;
        }
        let t = basin_tanks(dim, pos);
        let mut codes = create_engine::tank::Codes::default();
        let fluids = (t != basin::Tanks::default()).then(|| {
            Tag::IntArray(
                t.input
                    .iter()
                    .chain(t.output.iter())
                    .flat_map(|s| match s {
                        Some((f, n)) => [codes.code(Some(*f)), *n as i32],
                        None => [-1, 0],
                    })
                    .collect(),
            )
        });
        // The potions' keys (`fluids::fluid_keys`), none taken away.
        let keys = (!codes.keys.is_empty()).then(|| {
            Tag::List(
                codes
                    .keys
                    .iter()
                    .map(|k| Tag::String(k.as_str().into()))
                    .collect(),
            )
        });
        let host = &*lv.host;
        let items: Vec<Tag> = lv
            .slots(pos, basin::SLOTS)
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .map(|s| {
                Tag::Compound(Compound::from([
                    (
                        "id".into(),
                        Tag::String(stacks::id(host, &s).as_str().into()),
                    ),
                    ("count".into(), Tag::Int(s.count() as i32)),
                ]))
            })
            .collect();
        // Empty ones are taken away (their clients see them absent: `kinetics::synced`).
        let items = (!items.is_empty()).then_some(Tag::List(items));
        set_shown(
            lv,
            pos,
            &[
                (FLUIDS_KEY, fluids),
                (FLUIDS_KEYS_KEY, keys),
                (ITEMS_KEY, items),
            ],
        );
    }
}

/// Its basin's slots changed (taken from or put in): its clients are told.
pub fn basin_changed(dim: usize, pos: [i32; 3]) {
    with_world(|w| w.dims[dim].basin_changes.push(pos));
}

/// The mixer at `pos` went, and what its clients were told with it.
pub(super) fn mixer_gone(dim: usize, pos: [i32; 3]) {
    MIXER_SHOWN.with_borrow_mut(|s| s.remove(&(dim, pos)));
}

/// Tells a mixer's clients its cycle (`MIXER_KEY`) when they would work out another one than
/// the server's (`basin::shown_ticks`): when it starts, leaves the bottom, stays down for the
/// next recipe or stops.
fn show_mixer(lv: &mut ServerLevel<'_>, pos: [i32; 3], m: &basin::Mixer) {
    let dim = lv.dim;
    let now = lv.game_time();
    let told = MIXER_SHOWN.with_borrow(|s| s.get(&(dim, pos)).copied());
    let value = if !m.running {
        // One seen for the first time may still show a cycle it ended before.
        if told == Some(None) {
            return;
        }
        MIXER_SHOWN.with_borrow_mut(|s| s.insert((dim, pos), None));
        None
    } else {
        if told
            .flatten()
            .is_some_and(|(t, at)| basin::shown_ticks(t, now - at) == m.running_ticks)
        {
            return;
        }
        MIXER_SHOWN.with_borrow_mut(|s| s.insert((dim, pos), Some((m.running_ticks, now))));
        Some(Tag::Compound(Compound::from([
            ("T".into(), Tag::Int(m.running_ticks)),
            ("S".into(), Tag::Long(now)),
        ])))
    };
    set_shown(lv, pos, &[(MIXER_KEY, value)]);
}

/// The slots of the basin at `pos`, all 18.
fn basin_slots(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Vec<Slot>> {
    lv.read_slots(pos, 0, basin::SLOTS)
}

/// Writes the basin's slots back, those that changed: whether they are written.
#[must_use]
fn write_basin(lv: &mut ServerLevel<'_>, pos: [i32; 3], before: &[Slot], after: &[Slot]) -> bool {
    let host = &*lv.host;
    let changes: Vec<(usize, Option<ItemStack>)> = after
        .iter()
        .enumerate()
        .filter(|(i, s)| before.get(*i) != Some(*s))
        .map(|(i, s)| (i, stacks::from_slot(host, s)))
        .collect();
    if changes.is_empty() {
        return true;
    }
    if !lv.set_slots(pos, &changes) {
        return false;
    }
    basin_changed(lv.dim, pos);
    true
}

/// Plays `sound` at the centre of `pos`.
fn sound(
    lv: &mut ServerLevel<'_>,
    sound: &str,
    pos: [i32; 3],
    source: crate::platform::SoundSource,
    volume: f32,
    pitch: f32,
) {
    let at = pos.map(|v| f64::from(v) + 0.5);
    let _ = lv
        .level
        .play_sound(&mut *lv.host, sound, at, source, volume, pitch, None);
}

/// `BasinBlock.updateEntityAfterFallOn`: an item landing in a basin goes into its inputs as far
/// as it fits (`insertItem`). `stack` keeps what is left.
pub fn basin_take(lv: &mut ServerLevel<'_>, pos: [i32; 3], stack: &mut Option<ItemStack>) {
    let Some(s) = stack.as_ref() else {
        return;
    };
    let item = stacks::id(&*lv.host, s);
    let max = stacks::limit(&*lv.host, &item);
    let count = s.count().min(255) as u8;
    let Some(before) = lv.read_slots(pos, 0, basin::INPUTS.end) else {
        return;
    };
    let mut inputs = before.clone();
    let left = basin::insert_one_stack(&mut inputs, &item, count, max);
    if left == count {
        return;
    }
    if !write_basin(lv, pos, &before, &inputs) {
        return;
    }
    *stack = stack.take().and_then(|s| s.shrink(u32::from(count - left)));
    let dim = lv.dim;
    with_world(|w| w.dims[dim].notify_basin_contents(pos));
}

/// `BasinBlock.useItemOn`: an empty hand takes every stack out (inputs and outputs, into the
/// inventory); an item holding a fluid (a bucket, a potion with its whole contents, an emptying
/// recipe's) empties into an input tank when all of it fits (`FluidHelper.tryEmptyItemIntoBE`);
/// an item that can be filled (an empty bucket, a glass bottle) takes what it needs from the
/// first tank holding enough, the outputs first (`tryFillItemFromBE` on
/// `CombinedTankWrapper(output, input)`). A creative player keeps the item and gets none back.
/// True when the click was the basin's.
pub fn use_basin(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: PlayerRef,
    hand: crate::platform::Hand,
    stack: Option<&ItemStack>,
) -> bool {
    let dim = lv.dim;
    let Some(stack) = stack else {
        let Some(slots) = lv.slots(pos, basin::SLOTS) else {
            return false;
        };
        // Each stack is given first (`placeItemBackInInventory`, then `setStackInSlot`); a slot is
        // cleared only once its stack was given.
        let mut given: Vec<(usize, Option<ItemStack>)> = Vec::new();
        for (i, s) in slots.into_iter().enumerate() {
            if let Some(s) = s
                && lv.give(player, s)
            {
                given.push((i, None));
            }
        }
        if !given.is_empty() {
            if lv.set_slots(pos, &given) {
                basin_changed(dim, pos);
                sound(
                    lv,
                    "minecraft:entity.item.pickup",
                    pos,
                    crate::platform::SoundSource::Players,
                    0.2,
                    1.5,
                );
            } else {
                crate::create_log!("[create] a basin's stacks were given but not cleared");
            }
        }
        // `be.onEmptied()`: its operator stops, whether or not anything came out.
        with_world(|w| w.dims[dim].basin_emptied(pos));
        return true;
    };
    let creative = lv.creative(player);
    // A potion by its whole contents (`PotionFluidHandler.getFluidFromPotionItem`).
    let held = crate::glue::logistics::items::potion_name(&*lv.host, stack)
        .unwrap_or_else(|| stacks::id(&*lv.host, stack));
    let mut tanks = basin_tanks(dim, pos);
    let emptying = crate::glue::fluids::clicks::emptying(&held);
    // `tryEmptyItemIntoBE`: all of it through the basin's handler (into its inputs), or nothing.
    if let Some(e) = &emptying {
        let mut filled = tanks;
        if filled.fill_handler(e.fluid, e.amount) == e.amount {
            if !creative {
                let left = e
                    .leftover
                    .as_deref()
                    .and_then(|l| crate::glue::logistics::items::stack_of(&*lv.host, l, 1));
                if stack.count() <= 1 {
                    if !items::set_held(lv.host, player, hand, left) {
                        return true;
                    }
                } else {
                    if !items::shrink_held(lv.host, player, hand, 1) {
                        return true;
                    }
                    if let Some(left) = left {
                        items::give_back(lv.host, player, left);
                    }
                }
            }
            with_world(|w| w.set_basin_fluids(dim, pos, filled));
            return true;
        }
    }
    // `tryFillItemFromBE` on `CombinedTankWrapper(output, input)`: the first tank holding what
    // filling the item takes.
    for i in 0..4 {
        let slot = if i < 2 {
            &mut tanks.output[i]
        } else {
            &mut tanks.input[i - 2]
        };
        let Some((fluid, have)) = *slot else {
            continue;
        };
        let Some((need, out)) = crate::glue::fluids::clicks::filling(&held, fluid) else {
            continue;
        };
        if need > have {
            continue;
        }
        if !creative {
            if !items::shrink_held(lv.host, player, hand, 1) {
                return true;
            }
            if let Some(out) = crate::glue::logistics::items::stack_of(&*lv.host, &out, 1) {
                items::give_back(lv.host, player, out);
            }
        }
        *slot = (have > need).then_some((fluid, have - need));
        with_world(|w| w.set_basin_fluids(dim, pos, tanks));
        return true;
    }
    // An item that could be emptied or filled is used up all the same.
    emptying.is_some()
        || held == "minecraft:bucket"
        || held == "minecraft:glass_bottle"
        || recipes::with(|r| create_engine::spout::fillable(&held, &r.filling)).unwrap_or(false)
}

/// A basin that is no longer loaded forgets its `recipeBackupCheck` count (a new block entity
/// starts at 20).
pub fn forget_backups(dim: usize) {
    with_world(|w| {
        let basins = &w.dims[dim].basins;
        BACKUP.with_borrow_mut(|b| b.retain(|(d, p), _| *d != dim || basins.contains_key(p)));
    });
}

/// `BasinBlockEntity.lazyTick`'s `recipeBackupCheck` for the basin at `pos` whose lazy tick
/// came: it counts its own lazy ticks down, and on the 21st a basin that holds something is
/// told its contents changed, so its mixer or press looks for a recipe again at its next turn: a
/// burner lit (or a recipe reloaded) after the items went in still gets them going.
pub fn backup_check(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let fires = BACKUP.with_borrow_mut(|b| b.entry((dim, pos)).or_default().lazy_tick());
    if !fires {
        return;
    }
    let tanks = basin_tanks(dim, pos);
    let filled = basin_slots(lv, pos).is_some_and(|s| s.iter().any(Option::is_some))
        || tanks.input.iter().chain(&tanks.output).any(Option::is_some);
    if filled {
        with_world(|w| w.dims[dim].notify_basin_contents(pos));
    }
}

/// `MechanicalMixerBlockEntity.tick` at the mixer's turn in the level's block-entity order
/// (`BasinOperatingBlockEntity.tick`): a basin that was emptied or removed stops the mixer;
/// else a look at the basin it was asked for (`basinChecker`, `updateBasin`) may start a cycle;
/// then the cycle runs (`tick`), mixing at the bottom (`applyBasinRecipe`) and staying down
/// while the recipe still fits (`continueWithPreviousRecipe`), and a finished one asks for
/// another look, which the next turn takes.
pub(crate) fn mixer_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    if !recipes::ready() {
        return;
    }
    let Some(mut m) = with_world(|w| w.dims[dim].mixers.get(&pos).copied()).flatten() else {
        return;
    };
    // A removed basin ends the turn's behaviours: the checker does not tick.
    let removed = m.operator.take_removed();
    let look = !removed && m.operator.checker.take();
    if removed {
        // `onBasinRemoved`: the head goes back up. `BasinOperatingBlockEntity.tick` returns, but
        // `MechanicalMixerBlockEntity.tick` goes on in the same turn: `runningTicks >= 40` rests
        // the head below.
        m.basin_removed();
    }
    if look {
        update_mixer_basin(lv, pos, &mut m);
    }
    let speed = lv.speed(pos);
    let time = recipes::with(|r| {
        m.operator
            .recipe
            .and_then(|i| r.mixing.get(i))
            .map(|x| x.time)
    })
    .flatten()
    .unwrap_or(0);
    let basin_pos = [pos[0], pos[1] - 2, pos[2]];
    let was_processing = m.processing_ticks;
    let step = m.tick(speed, time);
    // `MechanicalMixerBlockEntity.tick`: the whirlpool's sound as the time is worked out while
    // the basin holds fluid.
    if was_processing < 0
        && m.processing_ticks > 0
        && basin_tanks(dim, basin_pos)
            .input
            .iter()
            .any(|t| t.is_some_and(|(_, n)| n > 0))
    {
        let sound = basin::whirlpool_sound(speed);
        super::play_sounds(lv, pos, crate::platform::SoundSource::Blocks, vec![sound]);
    }
    match step {
        MixStep::None => {}
        MixStep::Done => m.operator.checker.schedule(),
        MixStep::Apply => {
            let heat = basin_heat(lv, basin_pos);
            let mut rng = Rng::new(lv.seed_at(pos));
            // `acceptOutputs(.., true)`: a basin spouting to a side needs a taker there.
            let gives_items = recipes::with(|r| {
                m.operator
                    .recipe
                    .and_then(|i| r.mixing.get(i))
                    .is_some_and(|x| !x.results.is_empty())
            })
            .unwrap_or(false);
            let can_output = !gives_items || super::spoutput::accepts(lv, basin_pos);
            if let (Some(before), Some(i), true) =
                (basin_slots(lv, basin_pos), m.operator.recipe, can_output)
            {
                // `wasEmpty = basin.canContinueProcessing()`, before the recipe applies.
                let was_empty = super::spoutput::can_continue(lv, basin_pos);
                let mut slots = before.clone();
                let fluids_before = basin_tanks(dim, basin_pos);
                let mut tanks = fluids_before;
                let spout = super::spoutput::facing(lv, basin_pos) != Dir::Down;
                let made = {
                    let host = &*lv.host;
                    let limit = |i: &str| stacks::limit(host, i);
                    let remainder = |i: &str| stacks::remainder(host, i);
                    let cx = basin::Context {
                        heat,
                        max: &limit,
                        remainder: &remainder,
                        spout,
                    };
                    recipes::with(|r| {
                        let recipe = r.mixing.get(i)?;
                        let made =
                            basin::apply(&mut slots, &mut tanks, recipe, &cx, &mut rng, false)?;
                        let again = basin::apply(
                            &mut slots.clone(),
                            &mut tanks.clone(),
                            recipe,
                            &cx,
                            &mut rng,
                            true,
                        )
                        .is_some();
                        Some((made, again))
                    })
                    .flatten()
                };
                let again = made.as_ref().is_some_and(|(_, again)| *again);
                let applied = Applied {
                    before,
                    slots,
                    fluids_before,
                    tanks,
                    made: made.map(|m| m.0),
                };
                let applied_one = applied.made.is_some();
                write_applied(lv, pos, basin_pos, "mechanical_mixer", applied);
                // `if (wasEmpty && matchBasinRecipe(currentRecipe)) continueWithPreviousRecipe()`,
                // only after a recipe applied.
                if applied_one {
                    m.continue_with_previous_recipe(was_empty, again);
                }
            }
        }
    }
    with_world(|w| w.dims[dim].mixers.insert(pos, m));
    show_mixer(lv, pos, &m);
}

/// `BasinOperatingBlockEntity.updateBasin` of a mixer: turning at the medium speed, not running,
/// over a basin with nothing waiting at its spout, it starts a cycle for the first recipe the
/// basin can do (the one with the most ingredients).
fn update_mixer_basin(lv: &mut ServerLevel<'_>, pos: [i32; 3], m: &mut basin::Mixer) {
    let dim = lv.dim;
    let speed = lv.speed(pos);
    let basin_pos = [pos[0], pos[1] - 2, pos[2]];
    // `getBasin`, `isSpeedRequirementFulfilled` (medium speed), `isRunning` and
    // `canContinueProcessing`.
    if !basin_at(lv, basin_pos)
        || speed.abs() < create_engine::gauge::MEDIUM_SPEED
        || m.running
        || !super::spoutput::can_continue(lv, basin_pos)
    {
        return;
    }
    let Some(slots) = basin_slots(lv, basin_pos) else {
        return;
    };
    let tanks = basin_tanks(dim, basin_pos);
    let spout = super::spoutput::facing(lv, basin_pos) != Dir::Down;
    let heat = basin_heat(lv, basin_pos);
    let host = &*lv.host;
    let limit = |i: &str| stacks::limit(host, i);
    let remainder = |i: &str| stacks::remainder(host, i);
    let cx = basin::Context {
        heat,
        max: &limit,
        remainder: &remainder,
        spout,
    };
    // `matchBasinRecipe`: the basin's filter on the recipe's result.
    let filter = super::filtering::filter_at(dim, basin_pos);
    let found = recipes::with(|r| {
        basin::matching(&r.mixing, &slots, &tanks, &cx)
            .into_iter()
            .find(|&i| super::filtering::basin_recipe_passes(host, filter.as_ref(), &r.mixing[i]))
    })
    .flatten();
    if let Some(i) = found {
        m.start(i);
    }
}

/// `MechanicalPressBlockEntity` as a basin operator (`updateBasin`): a turning press with a
/// basin two below starts a cycle over it (`Mode.BASIN`) for the compacting recipe with the most
/// ingredients the basin can do.
pub(super) fn press_on_basin(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(p) = with_world(|w| w.dims[dim].presses.get(&pos).copied()).flatten() else {
        return;
    };
    let speed = lv.speed(pos);
    if p.running || speed == 0.0 {
        return;
    }
    let basin_pos = [pos[0], pos[1] - 2, pos[2]];
    if !basin_at(lv, basin_pos) || !super::spoutput::can_continue(lv, basin_pos) {
        return;
    }
    let Some(slots) = basin_slots(lv, basin_pos) else {
        return;
    };
    let heat = basin_heat(lv, basin_pos);
    let tanks = basin_tanks(dim, basin_pos);
    let crafted = compressible(lv, &slots);
    let spout = super::spoutput::facing(lv, basin_pos) != Dir::Down;
    let host = &*lv.host;
    let limit = |i: &str| stacks::limit(host, i);
    let remainder = |i: &str| stacks::remainder(host, i);
    let cx = basin::Context {
        heat,
        max: &limit,
        remainder: &remainder,
        spout,
    };
    // `matchBasinRecipe`: the basin's filter on the recipe's result.
    let filter = super::filtering::filter_at(dim, basin_pos);
    let passes =
        |c: &basin::Recipe| super::filtering::basin_recipe_passes(host, filter.as_ref(), c);
    let found = recipes::with(|r| {
        let i = basin::matching(&r.compacting, &slots, &tanks, &cx)
            .into_iter()
            .find(|&i| passes(&r.compacting[i]))?;
        Some((i, r.compacting[i].ingredients.len()))
    })
    .flatten();
    // Square crafting recipes of one item (`canCompress`), with the compacting ones: the one
    // with the most ingredients first (`getMatchingRecipes`' order).
    let crafted = crafted
        .into_iter()
        .filter(|c| passes(c))
        .find(|c| !basin::matching(std::slice::from_ref(c), &slots, &tanks, &cx).is_empty())
        .filter(|c| found.is_none_or(|(_, n)| c.ingredients.len() > n));
    PRESS_CRAFTED.with_borrow_mut(|m| match &crafted {
        Some(c) => {
            m.insert((dim, pos), c.clone());
        }
        None => {
            m.remove(&(dim, pos));
        }
    });
    let found = found.map(|f| f.0).or(crafted.as_ref().map(|_| CRAFTED));
    if let Some(i) = found {
        with_world(|w| {
            let d = &mut w.dims[dim];
            if let Some(p) = d.presses.get_mut(&pos) {
                p.start_in_basin(i);
                d.press_changes.push(pos);
            }
        });
    }
}

/// The crafting recipes made of 9, else 4, of one item in the basin, its outputs too
/// (`MechanicalPressBlockEntity.canCompress`: 4 or 9 ingredients, all the same), as basin
/// recipes, 9 first; looked up once per item.
fn compressible(lv: &ServerLevel<'_>, slots: &[Slot]) -> Vec<basin::Recipe> {
    let mut items: Vec<&str> = slots.iter().flatten().map(|(i, _)| i.as_str()).collect();
    items.sort();
    items.dedup();
    let mut out = Vec::new();
    for item in items {
        let known = COMPRESSED.with_borrow(|c| c.get(item).cloned());
        let found = known.unwrap_or_else(|| {
            let found: Vec<basin::Recipe> = [3usize, 2]
                .into_iter()
                .filter_map(|size| {
                    let square = vec![Some(item.to_string()); size * size];
                    let (made, n) = recipes::craft(lv, &square, size)?;
                    Some(basin::Recipe {
                        id: format!("crafting:{item}:{size}"),
                        ingredients: vec![vec![item.to_string()]; size * size],
                        results: vec![Output {
                            item: made,
                            count: n,
                            chance: 1.0,
                        }],
                        time: 0,
                        heat: Default::default(),
                        fluids: Vec::new(),
                        fluid_results: Vec::new(),
                    })
                })
                .collect();
            COMPRESSED.with_borrow_mut(|c| c.insert(item.to_string(), found.clone()));
            found
        });
        out.extend(found);
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.ingredients.len()));
    out
}

/// `tryProcessInBasin` at the head's lowest point: the press's compacting recipe on the basin.
pub fn compact_in_basin(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(i) = press_recipe(dim, pos) else {
        return;
    };
    let basin_pos = [pos[0], pos[1] - 2, pos[2]];
    // `acceptOutputs(.., true)`: compacting always gives items.
    if !super::spoutput::accepts(lv, basin_pos) {
        return;
    }
    let Some(before) = basin_slots(lv, basin_pos) else {
        return;
    };
    let mut slots = before.clone();
    let heat = basin_heat(lv, basin_pos);
    let mut rng = Rng::new(lv.seed_at(pos));
    let fluids_before = basin_tanks(dim, basin_pos);
    let mut tanks = fluids_before;
    let crafted = PRESS_CRAFTED.with_borrow(|m| m.get(&(dim, pos)).cloned());
    let spout = super::spoutput::facing(lv, basin_pos) != Dir::Down;
    let made = {
        let host = &*lv.host;
        let limit = |i: &str| stacks::limit(host, i);
        let remainder = |i: &str| stacks::remainder(host, i);
        let cx = basin::Context {
            heat,
            max: &limit,
            remainder: &remainder,
            spout,
        };
        match crafted.filter(|_| i == CRAFTED) {
            Some(recipe) => basin::apply(&mut slots, &mut tanks, &recipe, &cx, &mut rng, false),
            None => recipes::with(|r| {
                let recipe = r.compacting.get(i)?;
                basin::apply(&mut slots, &mut tanks, recipe, &cx, &mut rng, false)
            })
            .flatten(),
        }
    };
    let applied = Applied {
        before,
        slots,
        fluids_before,
        tanks,
        made,
    };
    write_applied(lv, pos, basin_pos, "compacting", applied);
}

/// The press's `currentRecipe`: the recipe its last look chose, by index (`CRAFTED`: one of the
/// square crafting recipes kept for it).
fn press_recipe(dim: usize, pos: [i32; 3]) -> Option<usize> {
    with_world(|w| w.basin_operator(dim, pos).and_then(|o| o.recipe)).flatten()
}

/// `MechanicalPressBlockEntity.onPressingCompleted`'s test: the press's `currentRecipe` still
/// fits the basin below (`matchBasinRecipe`, with the basin's filter) and nothing waits at its
/// spout (`canContinueProcessing`).
pub(super) fn press_recipe_fits(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    let dim = lv.dim;
    let Some(i) = press_recipe(dim, pos) else {
        return false;
    };
    let basin_pos = [pos[0], pos[1] - 2, pos[2]];
    if !basin_at(lv, basin_pos) || !super::spoutput::can_continue(lv, basin_pos) {
        return false;
    }
    let Some(slots) = basin_slots(lv, basin_pos) else {
        return false;
    };
    let tanks = basin_tanks(dim, basin_pos);
    let crafted = PRESS_CRAFTED.with_borrow(|m| m.get(&(dim, pos)).cloned());
    let host = &*lv.host;
    let limit = |i: &str| stacks::limit(host, i);
    let remainder = |i: &str| stacks::remainder(host, i);
    let cx = basin::Context {
        heat: basin_heat(lv, basin_pos),
        max: &limit,
        remainder: &remainder,
        spout: super::spoutput::facing(lv, basin_pos) != Dir::Down,
    };
    let filter = super::filtering::filter_at(dim, basin_pos);
    let fits = |recipe: &basin::Recipe| {
        super::filtering::basin_recipe_passes(host, filter.as_ref(), recipe)
            && basin::apply(
                &mut slots.clone(),
                &mut tanks.clone(),
                recipe,
                &cx,
                &mut Rng::new(1),
                true,
            )
            .is_some()
    };
    match crafted.filter(|_| i == CRAFTED) {
        Some(recipe) => fits(&recipe),
        None => recipes::with(|r| r.compacting.get(i).is_some_and(fits)).unwrap_or(false),
    }
}

/// A basin before and after `basin::apply`, and the item results when it succeeded.
struct Applied {
    before: Vec<Slot>,
    slots: Vec<Slot>,
    fluids_before: basin::Tanks,
    tanks: basin::Tanks,
    made: Option<Vec<(String, u8)>>,
}

/// What a recipe applied by the machine at `machine` left in its basin: its fluid and item
/// results routed (`acceptOutputs`) when it succeeded, and the basin's contents written either
/// way, since a real pass that failed part way keeps what it took.
fn write_applied(
    lv: &mut ServerLevel<'_>,
    machine: [i32; 3],
    basin_pos: [i32; 3],
    advancement: &str,
    mut a: Applied,
) {
    let dim = lv.dim;
    if !write_basin(lv, basin_pos, &a.before, &a.slots) {
        return;
    }
    if a.made.is_some() {
        super::spoutput::route_fluids(lv, basin_pos, &a.fluids_before, &mut a.tanks);
        crate::glue::advancements::award_placer(lv, machine, advancement);
    }
    if a.made.is_some() || a.tanks != a.fluids_before {
        with_world(|w| w.set_basin_fluids(dim, basin_pos, a.tanks));
    }
    let applied = a.made.is_some();
    if let Some(made) = a.made
        && super::spoutput::facing(lv, basin_pos) != Dir::Down
    {
        super::spoutput::route(lv, basin_pos, made);
    }
    // `applyBasinRecipe` ends with `basin.notifyChangeOfContents()` once a recipe applied.
    if applied {
        with_world(|w| w.dims[dim].notify_basin_contents(basin_pos));
    }
}

/// Blaze burners' ticks (`BlazeBurnerBlockEntity.tick`): the fuel burns down, and the heat a tick
/// sets (`updateBlockState`) is written to the block (`blaze`) if it shows another, which fans
/// and basins read.
pub fn tick_burners(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut shown = Vec::new();
    // A burner whose block changed (set by a command, turned by a structure) or that read new
    // data: one without fuel calls `updateBlockState` in its next tick, so it smoulders. A
    // creative one (`if (isCreative) return;`) keeps what its block shows, and so does one with
    // special fuel until that ends; a burning one's heat comes from its tick below. An empty
    // burner has no block entity to tick.
    let checks = with_world(|w| std::mem::take(&mut w.dims[dim].burner_checks)).unwrap_or_default();
    for pos in checks {
        let burner = with_world(|w| w.dims[dim].burners.get(&pos).copied()).flatten();
        if burner.is_some_and(|b| b.creative.is_none() && !b.burning()) {
            shown.push((pos, Heat::Smouldering));
        }
    }
    shown.extend(
        with_world(|w| {
            if w.dims[dim].burning.is_empty() {
                Vec::new()
            } else {
                w.tick_burners(dim)
            }
        })
        .unwrap_or_default(),
    );
    // `setBlockHeat`: only a block that shows another heat is set.
    for (pos, heat) in shown {
        let Some((Block::BlazeBurner, info)) = lv.info(pos) else {
            continue;
        };
        if info.heat != Some(heat) {
            lv.set_property(
                pos,
                "blaze",
                burner::heat_name(heat),
                crate::glue::server::update_all(),
            );
        }
    }
}

/// `LivingEntity.getSlotForHand`.
fn slot_of(hand: crate::platform::Hand) -> crate::platform::EquipmentSlot {
    match hand {
        crate::platform::Hand::Main => crate::platform::EquipmentSlot::MainHand,
        crate::platform::Hand::Off => crate::platform::EquipmentSlot::OffHand,
    }
}

/// `LitBlazeBurnerBlock.useItemOn`: a shovel puts the flame out (an empty burner, one use of the
/// shovel), and a soul fire base block (soul sand, soul soil) makes a regular flame a soul flame.
/// True when the click was the burner's.
pub fn use_lit_burner(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: PlayerRef,
    hand: crate::platform::Hand,
    stack: Option<&ItemStack>,
) -> bool {
    let Some(stack) = stack else {
        return false;
    };
    let held = stacks::id(&*lv.host, stack);
    if held.ends_with("_shovel") {
        lv.play_block_sound("minecraft:block.fire.extinguish", pos, 0.5, 2.0);
        if let Some(living) = lv.host.living(player.entity()) {
            living.hurt_and_break(lv.host, slot_of(hand), 1);
        }
        if let Some(empty) = lv.host.block_state_id("create:blaze_burner") {
            lv.set_state(pos, empty, crate::glue::server::update_all());
        }
        return true;
    }
    let regular = lv
        .block_state(pos)
        .is_some_and(|s| lv.state_property(s, "flame_type").as_deref() == Some("regular"));
    if regular && matches!(held.as_str(), "minecraft:soul_sand" | "minecraft:soul_soil") {
        let pitch = Rng::new(lv.seed_at(pos)).next_float() * 0.4 + 0.8;
        lv.play_block_sound("minecraft:block.soul_sand.place", pos, 1.0, pitch);
        if let Some(soul) = lv
            .host
            .block_state_id("create:lit_blaze_burner[flame_type=soul]")
        {
            lv.set_state(pos, soul, crate::glue::server::update_all());
        }
        return true;
    }
    false
}

/// `BlazeBurnerBlock.useItemOn`: flint and steel lights an empty burner (a lit burner, no
/// blaze); fuel goes to the blaze (`tryInsert` with a player's overflow), one used up outside
/// creative (a lava bucket leaves its bucket). True when the click was the burner's.
pub fn use_burner(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: PlayerRef,
    hand: crate::platform::Hand,
    stack: Option<&ItemStack>,
) -> bool {
    let Some((_, info)) = lv.info(pos) else {
        return false;
    };
    // Goggles go on a blaze, and come off with an empty hand (the goggles stay in hand).
    let lit = info.heat.is_some_and(|h| h != Heat::None);
    let held_goggles = stack.is_some_and(|s| stacks::id(&*lv.host, s) == "create:goggles");
    if lit && (held_goggles || stack.is_none()) {
        let wearing = lv
            .entity_at(pos)
            .and_then(|e| e.data(&*lv.host))
            .is_some_and(|d| d.get(&GOGGLES_KEY.into()) == Some(&Tag::Byte(1)));
        if wearing == held_goggles {
            return false;
        }
        let value = held_goggles.then_some(Tag::Byte(1));
        set_shown(lv, pos, &[(GOGGLES_KEY, value)]);
        return true;
    }
    let Some(stack) = stack else {
        return false;
    };
    let held = stacks::id(&*lv.host, stack);
    if info.heat == Some(Heat::None) {
        if held == "minecraft:flint_and_steel" {
            // Flint and steel's sound, one use of it, and `LIT_BLAZE_BURNER.getDefaultState()`.
            let pitch = Rng::new(lv.seed_at(pos)).next_float() * 0.4 + 0.8;
            lv.play_block_sound("minecraft:item.flintandsteel.use", pos, 1.0, pitch);
            if let Some(living) = lv.host.living(player.entity()) {
                living.hurt_and_break(lv.host, slot_of(hand), 1);
            }
            if let Some(lit) = lv.host.block_state_id("create:lit_blaze_burner") {
                lv.set_state(pos, lit, crate::glue::server::update_all());
            }
            return true;
        }
        return false;
    }
    // `forceOverflow = !(player instanceof FakePlayer)`.
    let overflow = player.is_fake(&*lv.host) != Some(true);
    let Some(remainder) = feed_burner(lv, pos, stack, overflow, true) else {
        return false;
    };
    let spent = !lv.creative(player) && held != "create:creative_blaze_cake";
    let mut leftover = None;
    if spent {
        // `useItemOn`: the container takes the emptied hand, else goes to the inventory.
        let rest = stack.clone().shrink(1);
        let (in_hand, extra) = if rest.is_some() {
            (rest, remainder)
        } else {
            (remainder, None)
        };
        if !crate::glue::items::set_held(&mut *lv.host, player, hand, in_hand) {
            return false;
        }
        leftover = extra;
    }
    let _ = feed_burner(lv, pos, stack, overflow, false);
    if let Some(r) = leftover {
        lv.give(player, r);
    }
    true
}

/// `BlazeBurnerBlock.tryInsert` of one of `stack` into the burner at `pos` (a lit burner or an
/// empty one takes nothing): the creative blaze cake sets the next heat for good, never used
/// up; other fuel goes to the blaze (`tryUpdateFuel`, `overflow` as a player's click). Only
/// looks with `simulate`. None when it is not taken, else what is left of the one used (a lava
/// bucket's bucket).
pub fn feed_burner(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    stack: &ItemStack,
    overflow: bool,
    simulate: bool,
) -> Option<Option<ItemStack>> {
    use burner::Fuel;
    let dim = lv.dim;
    let (_, info) = lv.info(pos)?;
    if info.heat == Some(Heat::None) || info.heat.is_none() {
        return None;
    }
    let held = stacks::id(&*lv.host, stack);
    // `isCreativeFuel`.
    if held == "create:creative_blaze_cake" {
        if simulate {
            return Some(None);
        }
        let heat = with_world(|w| {
            let next = w.dims[dim]
                .burners
                .get_mut(&pos)?
                .creative_fuel(info.heat.unwrap_or(Heat::Smouldering));
            w.mark_unsaved(dim, pos);
            Some(next)
        })
        .flatten()?;
        lv.set_property(
            pos,
            "blaze",
            burner::heat_name(heat),
            crate::glue::server::update_all(),
        );
        sound(
            lv,
            "minecraft:entity.blaze.shoot",
            pos,
            crate::platform::SoundSource::Blocks,
            0.2,
            0.6,
        );
        return Some(None);
    }
    if stack.components().is_some() {
        return None;
    }
    // A data map's superheating fuel (the blaze cake), the special tag; else a furnace fuel's
    // burn time, the regular tag (as coal).
    let host = &*lv.host;
    let (fuel, time) = if held == "create:blaze_cake"
        || stacks::item_tagged(host, &held, "create:blaze_burner_fuel/special")
    {
        (Fuel::Special, 3200)
    } else {
        match host.item_burn_time(stack.item()) {
            Some(t) if t > 0 => (Fuel::Normal, t),
            _ if stacks::item_tagged(host, &held, "create:blaze_burner_fuel/regular") => {
                (Fuel::Normal, 1600)
            }
            _ => return None,
        }
    };
    let remainder = host.item_crafting_remainder(stack);
    if simulate {
        let takes = with_world(|w| {
            let mut b = *w.dims[dim].burners.get(&pos)?;
            Some(b.try_fuel(fuel, time, overflow))
        })
        .flatten()?;
        return takes.then_some(remainder);
    }
    let heat = with_world(|w| {
        w.fuel_burner(dim, pos, fuel, time, overflow)
            .then(|| w.dims[dim].burners.get(&pos).map(|b| b.heat()))
            .flatten()
    })
    .flatten()?;
    lv.set_property(
        pos,
        "blaze",
        burner::heat_name(heat),
        crate::glue::server::update_all(),
    );
    Some(remainder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::TestServer;

    #[test]
    fn a_basin_reads_a_blaze_property_from_any_block() {
        let mut s = TestServer::with_states(&[
            ("mymod:heater[blaze=kindled]", 0),
            ("mymod:heater[blaze=none]", 1),
        ]);
        let basin = [0, 65, 0];
        let under = [0, 64, 0];
        for (state, heat) in [
            ("mymod:heater[blaze=kindled]", Heat::Kindled),
            ("mymod:heater[blaze=none]", Heat::None),
        ] {
            s.place(under, state);
            assert_eq!(basin_heat(&s.level(), basin), heat, "{state}");
        }
    }

    /// A `blaze` property whose values are not Create's heat levels is not `HEAT_LEVEL`
    /// (`hasProperty` is false): a passive heater with one smoulders, as any other.
    #[test]
    fn a_blaze_property_of_other_values_is_not_a_heat_level() {
        let mut s = TestServer::with_states(&[("mymod:stove[blaze=on]", 0)]);
        let basin = [0, 65, 0];
        s.place([0, 64, 0], "mymod:stove[blaze=on]");
        assert_eq!(basin_heat(&s.level(), basin), Heat::None);
        s.tag_block("create:passive_boiler_heaters", "mymod:stove[blaze=on]");
        assert_eq!(basin_heat(&s.level(), basin), Heat::Smouldering);
    }

    #[test]
    fn a_passive_heaters_campfire_lit_is_read_only_on_a_campfire() {
        let mut s = TestServer::with_states(&[
            ("mymod:campfire[lit=true]", 0),
            ("mymod:campfire[lit=false]", 1),
        ]);
        s.tag_block("create:passive_boiler_heaters", "mymod:campfire[lit=true]");
        let basin = [0, 65, 0];
        let under = [0, 64, 0];
        s.place(under, "mymod:campfire[lit=false]");
        assert_eq!(
            basin_heat(&s.level(), basin),
            Heat::Smouldering,
            "a heater that is no campfire is not put out by its lit"
        );
        s.tag_block("minecraft:campfires", "mymod:campfire[lit=true]");
        assert_eq!(basin_heat(&s.level(), basin), Heat::None);
    }

    #[test]
    fn set_shown_skips_unrelated_block_entity_on_alias_burner() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;
        use crate::platform::{BlockEntityTypeKey, Registrar};
        use std::sync::OnceLock;

        static KINDS: OnceLock<[BlockEntityTypeKey; 2]> = OnceLock::new();

        fn register(registrar: &mut dyn Registrar) {
            let names = ["addon:burner"];
            let kinds = ["addon:burner_be", "addon:other"]
                .map(|name| registrar.block_entity_type(name).blocks(&names).build());
            crate::glue::kinetics::attach_to_alias(registrar, &kinds[0]);
            KINDS.set(kinds).unwrap();
            crate::glue::states::add_alias(registrar, "addon:burner", Block::BlazeBurner).unwrap();
        }

        isolated_assembly(
            "glue::processing::basin::tests::set_shown_skips_unrelated_block_entity_on_alias_burner",
            || {
                let extra = [
                    ("create:blaze_burner[blaze=smouldering,facing=north]", 0),
                    ("addon:burner[blaze=smouldering,facing=north]", 0),
                ];
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, register);
                let [burner, other] = *KINDS.get().unwrap();
                let pos = [0, 64, 0];
                with_test_world(world, || {
                    server.place(pos, extra[1].0);
                    server.set_entity_kind(pos, other);
                    server.entity_data.insert(pos, Compound::new());
                    set_shown(
                        &mut server.level(),
                        pos,
                        &[(GOGGLES_KEY, Some(Tag::Byte(1)))],
                    );
                    assert!(server.entity_data[&pos].is_empty());

                    server.set_entity_kind(pos, burner);
                    set_shown(
                        &mut server.level(),
                        pos,
                        &[(GOGGLES_KEY, Some(Tag::Byte(1)))],
                    );
                    assert_eq!(
                        server.entity_data[&pos].get(&GOGGLES_KEY.into()),
                        Some(&Tag::Byte(1))
                    );
                });
            },
        );
    }
}

#[cfg(test)]
mod shown_tests {
    use super::*;
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    /// A head saved or landed still down at the end of its cycle comes up; one at rest is looked
    /// at once, until it is put back.
    #[test]
    fn a_resting_mixer_shows_no_cycle_it_ended() {
        isolated_assembly(
            "glue::processing::basin::shown_tests::a_resting_mixer_shows_no_cycle_it_ended",
            || {
                const POS: [i32; 3] = [4, 64, 4];
                const MIXER: &str = "create:mechanical_mixer";
                let (mut s, world) = TestServer::with_create(&[(MIXER, 0)], &[]);
                let down = || {
                    let told = Compound::from([("T".into(), Tag::Int(1))]);
                    Compound::from([(MIXER_KEY.into(), Tag::Compound(told))])
                };
                with_test_world(world, || {
                    let kind = crate::glue::kinetics::kind().unwrap();
                    s.with_entity(POS, MIXER, kind, down());
                    let resting = basin::Mixer::default();
                    let shown =
                        |s: &TestServer| s.entity_data[&POS].contains_key(&MIXER_KEY.into());
                    show_mixer(&mut s.level(), POS, &resting);
                    assert!(!shown(&s));
                    s.entity_data.insert(POS, down());
                    show_mixer(&mut s.level(), POS, &resting);
                    assert!(shown(&s), "not looked at again");
                    crate::glue::processing::Processing.entity_gone(0, POS);
                    show_mixer(&mut s.level(), POS, &resting);
                    assert!(!shown(&s));
                });
            },
        );
    }
}
