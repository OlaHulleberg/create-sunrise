//! The basin and what works on it: the mechanical mixer (`MechanicalMixerBlockEntity`), the
//! press compacting (`MechanicalPressBlockEntity` as a basin operator), and the blaze burner
//! heating it (`BlazeBurnerBlockEntity`).

use super::{recipes, stacks};
use crate::api::basin::{BasinRecipe, summary};
use crate::glue::addon_calls::Role;
use crate::glue::config;
use crate::glue::items;
use crate::glue::journal::StoreJournal;
use crate::glue::logistics::{items as stack_names, names};
use crate::glue::server::ServerLevel;
use crate::glue::world::{try_with_world_mut, with_world};
use crate::platform::{Compound, Host, ItemStack, LevelRef, PlayerRef, ServerHost, Tag};
use create_engine::basin::{self, MixStep};
use create_engine::basin_operator::CRAFTED;
use create_engine::block_use::{Answer, BurnerItem, LitBurnerUse, lit_burner};
use create_engine::fan::Heat;
use create_engine::journal::Store;
use create_engine::kinetics::Dir;
use create_engine::processing::{Output, Rng, Slot};
use create_engine::{Block, burner};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

thread_local! {
    /// The square crafting recipe a press is compacting with, by dimension and press.
    static PRESS_CRAFTED: RefCell<HashMap<(usize, [i32; 3]), basin::Recipe>> =
        RefCell::new(HashMap::new());
    /// `canCompress` answers by item: the 3×3 and 2×2 crafting recipes that take it. Forgotten
    /// with the recipes (a data reload or the world closing).
    static COMPRESSED: RefCell<HashMap<String, Vec<basin::Recipe>>> = RefCell::new(HashMap::new());
    /// Whether a packager is unpacking into a basin ([`PackagerMode`]).
    static PACKAGER_MODE: Cell<bool> = const { Cell::new(false) };
}

/// `BasinInventory.insertItem`: the inputs take a stack only in their first empty slot, and
/// none while another input holds the same item and components; the outputs take nothing.
pub(crate) fn admits(slots: &[Option<ItemStack>], slot: usize, stack: &ItemStack) -> bool {
    if PACKAGER_MODE.get() {
        return basin::INPUTS.contains(&slot);
    }
    basin::admits_slot(slots, slot, stack, |a, b| a.is_stackable_with(b))
}

/// `BasinInventory.packagerMode`, while this lives: the inputs take a stack whatever the others
/// hold, so a package with several stacks of one item fits (`BasinUnpackingHandler`).
pub(crate) struct PackagerMode(());

impl PackagerMode {
    pub(crate) fn on() -> PackagerMode {
        PACKAGER_MODE.set(true);
        PackagerMode(())
    }
}

impl Drop for PackagerMode {
    fn drop(&mut self) {
        PACKAGER_MODE.set(false);
    }
}

/// Forgets what was kept for the world.
pub fn clear() {
    PRESS_CRAFTED.with_borrow_mut(HashMap::clear);
    COMPRESSED.with_borrow_mut(HashMap::clear);
    MIXER_SHOWN.with_borrow_mut(HashMap::clear);
    BACKUP.with_borrow_mut(HashMap::clear);
}

/// The recipes were read again: basin operators forget old indices and look again. Cancel
/// indexed basin cycles and sync the reset, without interrupting belt or world pressing.
pub fn recipes_changed() {
    COMPRESSED.with_borrow_mut(HashMap::clear);
    PRESS_CRAFTED.with_borrow_mut(HashMap::clear);
    let _ = try_with_world_mut(|w| {
        for d in &mut w.dims {
            for m in d.mixers.values_mut() {
                m.operator.recipe = None;
                m.operator.checker.schedule();
                if m.running {
                    m.basin_removed();
                }
            }
            for (&pos, p) in &mut d.presses {
                p.operator.recipe = None;
                p.operator.checker.schedule();
                if p.mode == create_engine::press::Mode::Basin && p.running {
                    p.running = false;
                    p.ticks = 0;
                    d.press_changes.push(pos);
                }
            }
        }
    });
}

/// The heat under a basin (`BasinBlockEntity.getHeatLevelOf`): any block's `blaze` property,
/// smouldering for another passive heater, else none.
pub fn basin_heat(lv: &ServerLevel<'_>, basin: [i32; 3]) -> Heat {
    basin_heat_of(&*lv.host, lv.level, basin)
}

/// [`basin_heat`] from a host and level directly.
pub(crate) fn basin_heat_of(host: &dyn Host, level: LevelRef, basin: [i32; 3]) -> Heat {
    let under = [basin[0], basin[1] - 1, basin[2]];
    // Not only a blaze burner: any block with Create's `blaze` property heats by it.
    let blaze = level
        .block_property(host, under, "blaze")
        .and_then(Heat::from_name);
    let block = level.block(host, under);
    let tags = host.tags();
    // `BlockHelper.isNotUnheated` reads a campfire's `lit`, and only a campfire's.
    let campfire_lit = if block
        .and_then(|k| crate::glue::block_in_tag(tags, k, "minecraft:campfires"))
        == Some(true)
    {
        Some(
            level
                .block_property(host, under, "lit")
                .is_none_or(|lit| lit != "false"),
        )
    } else {
        None
    };
    basin::heat_of(
        blaze,
        block.and_then(|k| crate::glue::block_in_tag(tags, k, "create:passive_boiler_heaters"))
            == Some(true),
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
/// A blaze burner is creative (`BlazeBurnerBlockEntity.isCreative`), for its clients: the saved
/// `isCreative` is not sent to them.
pub const CREATIVE_KEY: &str = "BurnerCreative";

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

/// The name of `stack` as its clients draw it.
pub(super) fn shown_name(host: &dyn Host, stack: &ItemStack) -> String {
    shown(&stack_names::key_of(host, stack)).into_owned()
}

/// A stack's name as clients are told it, cut to what its picture needs.
pub(super) fn shown(name: &str) -> std::borrow::Cow<'_, str> {
    names::shown(name, names::SHOWN_MAX)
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
        let keys = (!codes.keys.is_empty()).then(|| crate::glue::fluids::shown_keys(&codes));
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
                        Tag::String(shown_name(host, &s).as_str().into()),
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

/// The slots of the basin at `pos`, all 18: the inputs by their items' ids, which is what a
/// recipe asks of them, the outputs by their stacks' names, which is what a result stacks with.
fn basin_slots(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Vec<Slot>> {
    let host = &*lv.host;
    let slots = lv.slots(pos, basin::SLOTS)?;
    let slot = |(i, s): (usize, &Option<ItemStack>)| match s {
        Some(s) if basin::INPUTS.contains(&i) => {
            Some((stacks::id(host, s), s.count().min(255) as u8))
        }
        s => stacks::slot_of(host, s),
    };
    Some(slots.iter().enumerate().map(slot).collect())
}

/// Writes the basin's slots back after a recipe, those that changed (of an input only its count):
/// whether they are written.
#[must_use]
fn write_basin(lv: &mut ServerLevel<'_>, pos: [i32; 3], before: &[Slot], after: &[Slot]) -> bool {
    let host = &*lv.host;
    let changes: Vec<(usize, Option<ItemStack>)> = after
        .iter()
        .enumerate()
        .filter(|(i, s)| before.get(*i) != Some(*s))
        .map(|(i, s)| match s {
            Some((_, n)) if basin::INPUTS.contains(&i) => {
                let held = lv.slot(pos, i);
                (
                    i,
                    held.and_then(|h| stack_names::with_count(&h, u32::from(*n))),
                )
            }
            s => (i, stacks::from_slot(host, s)),
        })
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
    if let Some(held) = lv.slots(pos, basin::INPUTS.end) {
        basin_put(lv, pos, &held, stack);
    }
}

/// [`basin_take`] of a basin whose inputs hold `held`.
pub(super) fn basin_put(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    held: &[Option<ItemStack>],
    stack: &mut Option<ItemStack>,
) {
    let Some(s) = stack.as_ref() else {
        return;
    };
    let item = stacks::id(&*lv.host, s);
    let max = crate::glue::logistics::items::slot_limit(&*lv.host, s) as u8;
    let count = s.count().min(255) as u8;
    let before = stacks::beside(&*lv.host, held, s);
    let mut inputs = before.clone();
    let left = basin::insert_one_stack(&mut inputs, &item, count, max);
    let Some(at) = (0..inputs.len()).find(|&i| inputs[i] != before[i]) else {
        return;
    };
    if !lv.put_beside(pos, at, held[at].as_ref(), s, count - left) {
        return;
    }
    *stack = stack.take().and_then(|s| s.shrink(u32::from(count - left)));
    let dim = lv.dim;
    basin_changed(dim, pos);
    with_world(|w| w.dims[dim].notify_basin_contents(pos));
}

/// `BasinBlock.useItemOn`: an empty hand takes every stack out (inputs and outputs, into the
/// inventory); an item holding a fluid (a bucket, a potion with its whole contents, an emptying
/// recipe's) empties into an input tank when all of it fits (`FluidHelper.tryEmptyItemIntoBE`);
/// an item that can be filled (an empty bucket, a glass bottle) takes what it needs from the
/// first tank holding enough, the outputs first (`tryFillItemFromBE` on
/// `CombinedTankWrapper(output, input)`). A creative player keeps the item and gets none back.
/// A sponge drains every tank and stays dry (`CombinedTankWrapper.drain`).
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
        let held = slots.into_iter().enumerate();
        if lv.give_slots(pos, player, held.filter_map(|(i, s)| Some((i, s?)))) {
            basin_changed(dim, pos);
            sound(
                lv,
                "minecraft:entity.item.pickup",
                pos,
                crate::platform::SoundSource::Players,
                0.2,
                1.5,
            );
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
    let emptying = crate::glue::fluids::clicks::emptying_of(lv, &held, stack);
    // `tryEmptyItemIntoBE`: all of it through the basin's handler (into its inputs), or nothing.
    if let Some(e) = &emptying {
        let mut filled = tanks;
        if filled.fill_handler(e.fluid, e.amount) == e.amount {
            if !creative {
                let Some(left) = crate::glue::fluids::clicks::emptied(lv, &held, stack, e) else {
                    return true;
                };
                if stack.count() <= 1 {
                    if !items::replace_held(lv.host, player, hand, left) {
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
    if emptying.is_some()
        || crate::glue::fluids::clicks::can_be_filled(&held)
        || crate::glue::fluids::item_tanks::has_handler(&held)
    {
        return true;
    }
    if held != SPONGE || !tanks.hold_fluid() {
        return false;
    }
    with_world(|w| w.set_basin_fluids(dim, pos, basin::Tanks::default()));
    true
}

/// The item that drains a basin.
pub(super) const SPONGE: &str = "minecraft:sponge";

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
    let step = m.tick(speed, time, config::rules().medium_speed);
    // `MechanicalMixerBlockEntity.tick`: the whirlpool's sound as the time is worked out.
    if was_processing < 0
        && m.processing_ticks > 0
        && let Some(sound) = basin::whirlpool_sound(&basin_tanks(dim, basin_pos), speed)
    {
        super::play_sounds(lv, pos, crate::platform::SoundSource::Blocks, vec![sound]);
    }
    match step {
        MixStep::None => {}
        MixStep::Done => m.operator.checker.schedule(),
        MixStep::Apply => {
            let mut rng = Rng::new(lv.seed_at(pos));
            if let (Some(before), Some(recipe)) = (
                basin_slots(lv, basin_pos),
                recipes::with(|r| m.operator.recipe.and_then(|i| r.mixing.get(i)).cloned())
                    .flatten(),
            ) {
                let fluids_before = basin_tanks(dim, basin_pos);
                // `wasEmpty = basin.canContinueProcessing()`, before the recipe applies.
                let was_empty = super::spoutput::can_continue(lv, basin_pos);
                // One roll: the pass that is written is the one `acceptOutputs` checks
                // (`BasinRecipe.apply` rolls once and reuses the results).
                let mut slots = before.clone();
                let mut tanks = fluids_before;
                let made = with_context(lv, basin_pos, |cx| {
                    basin::apply(&mut slots, &mut tanks, &recipe, cx, &mut rng, false)
                });
                // A real result with nowhere to go refuses the recipe: nothing is taken.
                let refused = made
                    .as_ref()
                    .is_some_and(|made| !super::spoutput::accepts(lv, basin_pos, made));
                if !refused {
                    let again = with_context(lv, basin_pos, |cx| {
                        basin::apply(
                            &mut slots.clone(),
                            &mut tanks.clone(),
                            &recipe,
                            cx,
                            &mut rng,
                            true,
                        )
                        .is_some()
                    });
                    let post = (slots.clone(), tanks);
                    let applied = Applied {
                        before,
                        slots,
                        fluids_before,
                        tanks,
                        made,
                    };
                    let applied_one = applied.made.is_some();
                    let written =
                        write_applied(lv, pos, basin_pos, Some("mechanical_mixer"), applied);
                    // `if (wasEmpty && matchBasinRecipe(currentRecipe)) continueWithPreviousRecipe()`,
                    // only after a recipe applied, its results were written, and another pass
                    // (spout included) still fits.
                    if applied_one
                        && written
                        && again
                        && can_accept_outputs(lv, basin_pos, &post.0, &post.1, &recipe)
                    {
                        m.continue_with_previous_recipe(was_empty, true);
                    }
                }
            }
        }
    }
    with_world(|w| w.dims[dim].mixers.insert(pos, m));
    show_mixer(lv, pos, &m);
}

/// Builds a [`basin::Context`] for `basin_pos` and passes it to `f`.
fn with_context<R>(
    lv: &ServerLevel<'_>,
    basin_pos: [i32; 3],
    f: impl FnOnce(&basin::Context<'_>) -> R,
) -> R {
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
    f(&cx)
}

thread_local! {
    /// The rolls of [`can_accept_outputs`], each look's its own.
    static LOOKS: RefCell<Rng> = RefCell::new(Rng::new(0xBA51));
}

/// Whether `recipe` fits and can route its outputs. Item results only need a target to be present
/// when facing sideways, even if they have to wait in the spout buffer. A look (`match`), so it
/// rolls chances of its own; a pass that is written checks its own roll instead.
fn can_accept_outputs(
    lv: &mut ServerLevel<'_>,
    basin_pos: [i32; 3],
    slots: &[Slot],
    tanks: &basin::Tanks,
    recipe: &basin::Recipe,
) -> bool {
    let made = LOOKS.with_borrow_mut(|rng| {
        with_context(lv, basin_pos, |cx| {
            basin::apply(
                &mut slots.to_vec(),
                &mut tanks.clone(),
                recipe,
                cx,
                rng,
                true,
            )
        })
    });
    made.is_some_and(|made| super::spoutput::accepts(lv, basin_pos, &made))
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
        || speed == 0.0
        || speed.abs() < config::rules().medium_speed
        || m.running
        || !super::spoutput::can_continue(lv, basin_pos)
    {
        return;
    }
    let Some(slots) = basin_slots(lv, basin_pos) else {
        return;
    };
    let tanks = basin_tanks(dim, basin_pos);
    if basin::is_empty(&slots, &tanks) {
        return;
    }
    // `matchBasinRecipe`: the basin's filter on the recipe's result.
    let filter = super::filtering::filter_at(dim, basin_pos);
    let candidates = with_context(lv, basin_pos, |cx| {
        recipes::with(|r| {
            let host = &*lv.host;
            let rules = config::rules();
            basin::matching(&r.mixing, &slots, &tanks, cx)
                .into_iter()
                .filter(|&i| r.mixes(i, &rules))
                .filter(|&i| {
                    super::filtering::basin_recipe_passes(host, filter.as_ref(), &r.mixing[i])
                })
                .map(|i| (i, r.mixing[i].clone()))
                .collect::<Vec<_>>()
        })
    })
    .unwrap_or_default();
    let found = candidates
        .into_iter()
        .find(|(_, recipe)| can_accept_outputs(lv, basin_pos, &slots, &tanks, recipe))
        .map(|(i, _)| i);
    if let Some(i) = found {
        m.start(i);
    }
}

/// `MechanicalPressBlockEntity` as a basin operator (`updateBasin`): a turning press with a
/// basin two below starts a cycle over it (`Mode.BASIN`) for the recipe with the most
/// ingredients the basin can do, among the compacting ones (including registered addon press
/// basin recipe types) and the square crafting ones (`canCompress`).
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
    let tanks = basin_tanks(dim, basin_pos);
    if basin::is_empty(&slots, &tanks) {
        return;
    }
    let crafted = compressible(lv, &slots);
    // `matchBasinRecipe`: the basin's filter on the recipe's result.
    let filter = super::filtering::filter_at(dim, basin_pos);
    let candidates = with_context(lv, basin_pos, |cx| {
        let host = &*lv.host;
        let passes =
            |c: &basin::Recipe| super::filtering::basin_recipe_passes(host, filter.as_ref(), c);
        let book = recipes::with(|r| {
            basin::matching(&r.compacting, &slots, &tanks, cx)
                .into_iter()
                .filter(|&i| passes(&r.compacting[i]))
                .map(|i| (i, r.compacting[i].clone()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
        let crafted = crafted
            .into_iter()
            .filter(|c| passes(c))
            .find(|c| !basin::matching(std::slice::from_ref(c), &slots, &tanks, cx).is_empty());
        (book, crafted)
    });
    // An addon press type's predicate last, once the recipe would otherwise run.
    let found = candidates
        .0
        .into_iter()
        .find(|(_, recipe)| {
            can_accept_outputs(lv, basin_pos, &slots, &tanks, recipe)
                && predicate_allows(&*lv.host, lv.level, basin_pos, recipe)
        })
        .map(|(i, recipe)| (i, recipe.ingredients.len()));
    // Square crafting recipes of one item (`canCompress`), with the compacting ones: the one
    // with the most ingredients first (`getMatchingRecipes`' order).
    let crafted = candidates
        .1
        .filter(|c| can_accept_outputs(lv, basin_pos, &slots, &tanks, c))
        .filter(|c| found.is_none_or(|(_, n)| c.ingredients.len() > n));
    PRESS_CRAFTED.with_borrow_mut(|m| match &crafted {
        Some(c) => {
            m.insert((dim, pos), c.clone());
        }
        None => {
            m.remove(&(dim, pos));
        }
    });
    // The square recipe wins when it has more ingredients (`getMatchingRecipes`' sort); a tie
    // keeps the compacting one, as the sort keeps the trie's order there.
    let found = crafted.as_ref().map(|_| CRAFTED).or(found.map(|f| f.0));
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

/// The crafting recipes of 9, else 4, of the same (`MechanicalPressBlockEntity.canCompress`) that
/// take an item of the basin, its outputs too, as basin recipes, 9 first; looked up once per item.
/// Each takes any mix of the items that fit it.
fn compressible(lv: &ServerLevel<'_>, slots: &[Slot]) -> Vec<basin::Recipe> {
    if !config::rules().allow_shaped_square_in_press {
        return Vec::new();
    }
    let mut items: Vec<&str> = slots.iter().flatten().map(|(i, _)| i.as_str()).collect();
    items.sort();
    items.dedup();
    let mut out: Vec<basin::Recipe> = Vec::new();
    for item in items {
        let known = COMPRESSED.with_borrow(|c| c.get(item).cloned());
        let found = known.unwrap_or_else(|| {
            let found = stacks::stack(&*lv.host, item, 1)
                .and_then(|stack| {
                    recipes::with(|r| squares_of(&*lv.host, &r.squares, item, &stack))
                })
                .unwrap_or_default();
            COMPRESSED.with_borrow_mut(|c| c.insert(item.to_string(), found.clone()));
            found
        });
        for recipe in found {
            match out.iter_mut().find(|r| r.id == recipe.id) {
                Some(known) => known
                    .ingredients
                    .iter_mut()
                    .for_each(|cell| cell.push(item.to_owned())),
                None => out.push(recipe),
            }
        }
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.ingredients.len()));
    out
}

/// The `squares` that take `stack`, the basin's `item`, as basin recipes of it.
fn squares_of(
    host: &dyn Host,
    squares: &[crate::platform::Recipe],
    item: &str,
    stack: &ItemStack,
) -> Vec<basin::Recipe> {
    squares
        .iter()
        .filter(|r| r.ingredients.iter().all(|i| i.test(host, stack)))
        .filter_map(|r| {
            let made = r.results.first()?;
            Some(basin::Recipe {
                id: r.id.clone(),
                ingredients: vec![vec![item.to_owned()]; r.ingredients.len()],
                results: vec![Output {
                    item: stacks::id(host, made),
                    count: made.count().min(64) as u8,
                    chance: 1.0,
                }],
                time: 0,
                heat: Default::default(),
                fluids: Vec::new(),
                fluid_results: Vec::new(),
            })
        })
        .collect()
}

/// `tryProcessInBasin` at the head's lowest point: the press's compacting recipe on the basin.
pub fn compact_in_basin(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(i) = press_recipe(dim, pos) else {
        return;
    };
    let basin_pos = [pos[0], pos[1] - 2, pos[2]];
    let crafted = PRESS_CRAFTED.with_borrow(|m| m.get(&(dim, pos)).cloned());
    let recipe = match crafted.filter(|_| i == CRAFTED) {
        Some(recipe) => recipe,
        None => match recipes::with(|r| r.compacting.get(i).cloned()).flatten() {
            Some(recipe) => recipe,
            None => return,
        },
    };
    let _ = apply_loaded_recipe(lv, pos, basin_pos, Some("compacting"), &recipe);
}

/// Applies `recipe` to the basin at `basin_pos` (`BasinRecipe.apply`) and writes back slots,
/// fluids, spout buffers, and content notifications. The predicate of the recipe's addon recipe
/// type is asked last, once the pass would take its ingredients and its results have somewhere
/// to go; refused, nothing is written. Returns `None` if `basin_pos` has no loaded basin
/// inventory, `Some(true)` if the recipe succeeded, or `Some(false)` otherwise.
fn apply_loaded_recipe(
    lv: &mut ServerLevel<'_>,
    machine_pos: [i32; 3],
    basin_pos: [i32; 3],
    advancement: Option<&str>,
    recipe: &basin::Recipe,
) -> Option<bool> {
    if !basin_at(lv, basin_pos) {
        return None;
    }
    let before = basin_slots(lv, basin_pos)?;
    let dim = lv.dim;
    let fluids_before = basin_tanks(dim, basin_pos);
    // One roll: the pass that is written is the one `acceptOutputs` checks (`BasinRecipe.apply`
    // rolls once and reuses the results). The items a pass emits are its item results and the
    // remainders of what it takes; a sideways spout needs somewhere for those to go.
    let mut slots = before.clone();
    let mut tanks = fluids_before;
    let mut rng = Rng::new(lv.seed_at(machine_pos));
    let made = with_context(lv, basin_pos, |cx| {
        basin::apply(&mut slots, &mut tanks, recipe, cx, &mut rng, false)
    });
    // A real result with nowhere to go refuses the recipe: nothing is taken. An empty roll
    // still uses up the ingredients, as in Java.
    if made
        .as_ref()
        .is_some_and(|made| !super::spoutput::accepts(lv, basin_pos, made))
    {
        return Some(false);
    }
    if made.is_some() && !predicate_allows(&*lv.host, lv.level, basin_pos, recipe) {
        return Some(false);
    }
    let ok = made.is_some();
    let applied = Applied {
        before,
        slots,
        fluids_before,
        tanks,
        made,
    };
    let written = write_applied(lv, machine_pos, basin_pos, advancement, applied);
    Some(ok && written)
}

/// The press's `currentRecipe`: the recipe its last look chose, by index (`CRAFTED`: one of the
/// square crafting recipes kept for it).
fn press_recipe(dim: usize, pos: [i32; 3]) -> Option<usize> {
    with_world(|w| w.basin_operator(dim, pos).and_then(|o| o.recipe)).flatten()
}

/// `MechanicalPressBlockEntity.onPressingCompleted`'s test: the press's `currentRecipe` still
/// fits the basin below (`matchBasinRecipe`, with the basin's filter) and nothing waits at its
/// spout (`canContinueProcessing`).
pub(super) fn press_recipe_fits(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> bool {
    let dim = lv.dim;
    let Some(i) = press_recipe(dim, pos) else {
        return false;
    };
    let basin_pos = [pos[0], pos[1] - 2, pos[2]];
    let crafted = PRESS_CRAFTED.with_borrow(|m| m.get(&(dim, pos)).cloned());
    let recipe = match crafted.filter(|_| i == CRAFTED) {
        Some(recipe) => recipe,
        None => match recipes::with(|r| r.compacting.get(i).cloned()).flatten() {
            Some(recipe) => recipe,
            None => return false,
        },
    };
    basin_recipe_matches(lv, basin_pos, &recipe, true)
}

/// `BasinOperatingBlockEntity.matchBasinRecipe` / `BasinRecipe.match`: whether `recipe` matches
/// the basin at `basin_pos` (filter, heat, items, fluids, and output/spout room), and then the
/// predicate of its addon recipe type. When `require_can_continue` is true, also checks
/// `canContinueProcessing`.
fn basin_recipe_matches(
    lv: &mut ServerLevel<'_>,
    basin_pos: [i32; 3],
    recipe: &basin::Recipe,
    require_can_continue: bool,
) -> bool {
    let dim = lv.dim;
    if !basin_at(lv, basin_pos) {
        return false;
    }
    if require_can_continue && !super::spoutput::can_continue(lv, basin_pos) {
        return false;
    }
    let Some(slots) = basin_slots(lv, basin_pos) else {
        return false;
    };
    let tanks = basin_tanks(dim, basin_pos);
    let filter = super::filtering::filter_at(dim, basin_pos);
    if !super::filtering::basin_recipe_passes(&*lv.host, filter.as_ref(), recipe) {
        return false;
    }
    let made = with_context(lv, basin_pos, |cx| {
        basin::apply(
            &mut slots.clone(),
            &mut tanks.clone(),
            recipe,
            cx,
            &mut Rng::new(1),
            true,
        )
    });
    let Some(made) = made else {
        return false;
    };
    (made.is_empty() || super::spoutput::accepts(lv, basin_pos, &made))
        && predicate_allows(&*lv.host, lv.level, basin_pos, recipe)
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
    advancement: Option<&str>,
    mut a: Applied,
) -> bool {
    let dim = lv.dim;
    if !write_basin(lv, basin_pos, &a.before, &a.slots) {
        return false;
    }
    if a.made.is_some() {
        super::spoutput::route_fluids(lv, basin_pos, &a.fluids_before, &mut a.tanks);
        if let Some(advancement) = advancement {
            crate::glue::advancements::award_placer(lv, machine, advancement);
        }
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
    true
}

pub(crate) fn with_api_level<R>(
    host: &mut dyn ServerHost,
    level: LevelRef,
    f: impl FnOnce(&mut ServerLevel<'_>) -> Option<R>,
) -> Option<R> {
    crate::glue::world::try_with_world_mut(|_| ())?;
    let dimension = level.dimension().id(&*host)?.to_owned();
    let dim = crate::glue::world::level_index(&dimension)?;
    crate::glue::world::note_level(level, dim);
    crate::glue::world::note_level_key(level.dimension(), dim);
    let mut lv = ServerLevel {
        host,
        level,
        dim,
        dimension: &dimension,
    };
    f(&mut lv)
}

/// `create::api::basin::is_basin`: whether `pos` holds a loaded Create basin.
pub(crate) fn api_is_basin(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    if crate::glue::world::try_with_world(|_| ()).is_none() || !level.is_loaded(host, pos) {
        return false;
    }
    let Some(state) = level.block_state(host, pos) else {
        return false;
    };
    crate::glue::states::key_of(Block::Basin) == Some(state.block())
}

/// `create::api::basin::can_continue`: whether nothing is waiting in the basin's spout buffer.
pub(crate) fn api_can_continue(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<bool> {
    if !api_is_basin(host, level, pos) {
        return None;
    }
    // `canContinueProcessing` is the block entity's: without one there is no basin to ask,
    // and its saved data (none: nothing waiting) is read as the game reads it.
    let entity = host.block_entity(level, pos)?;
    Some(
        entity
            .data(host)
            .is_none_or(|d| super::spoutput::can_continue_data(&d)),
    )
}

/// `create::api::basin::heat_level`: heat below the loaded basin at `pos`.
pub(crate) fn api_heat_level(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<Heat> {
    if !api_is_basin(host, level, pos) {
        return None;
    }
    Some(basin_heat_of(host, level, pos))
}

/// `create::api::basin::contents`: item stacks and fluids in the loaded basin at `pos`, empty
/// slots and tanks left out. Only reads, so a recipe predicate can ask it.
pub(crate) fn api_contents(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<crate::api::basin::BasinContents> {
    if !api_is_basin(host, level, pos) {
        return None;
    }
    let dim = crate::glue::world::known_level_index(level.dimension().id(host)?)?;
    let tanks = crate::glue::world::try_with_world(|w| {
        w.dims
            .get(dim)
            .and_then(|d| d.basin_fluids.get(&pos).copied())
    })?
    .unwrap_or_default();
    let entity = host.block_entity(level, pos)?;
    let stacks = |slots: std::ops::Range<usize>| {
        slots
            .filter_map(|slot| entity.item_slot(host, slot as u32).ok().flatten())
            .filter(|stack| stack.count() > 0)
            .collect::<Vec<_>>()
    };
    let fluids = |tanks: &[Option<(create_engine::tank::Fluid, u32)>]| {
        tanks
            .iter()
            .flatten()
            .filter(|(_, amount)| *amount > 0)
            .filter_map(|&(fluid, amount)| {
                crate::glue::fluids::handler::stack_of(host, fluid, amount)
            })
            .collect::<Vec<_>>()
    };
    Some(crate::api::basin::BasinContents {
        inputs: stacks(0..basin::OUTPUTS.start),
        outputs: stacks(basin::OUTPUTS),
        input_fluids: fluids(&tanks.input),
        output_fluids: fluids(&tanks.output),
    })
}

/// Whether the predicate of `recipe`'s own addon recipe type (`register_recipe_predicate`) lets
/// it run in the basin at `basin_pos`; `true` for a recipe of no addon type, or of one without a
/// predicate, `false` once its predicate panicked: its condition can't be told any more. The type
/// is the recipe's own wherever it was found (the press's compacting book, or an API query by
/// `create:compacting`). Asked last, once everything else about the recipe fits.
fn predicate_allows(
    host: &dyn ServerHost,
    level: LevelRef,
    basin_pos: [i32; 3],
    recipe: &basin::Recipe,
) -> bool {
    recipes::with(|r| {
        let Some(addon) = r.addon_basin.get(&recipe.id) else {
            return true;
        };
        let Some(predicate) = crate::api::basin::predicate_of(&addon.recipe_type) else {
            return true;
        };
        let info = summary(&addon.recipe_type, recipe);
        let check = crate::api::basin::RecipeCheck {
            host,
            level,
            pos: basin_pos,
            recipe: &info,
            raw_json: Some(&addon.json),
        };
        Role::BasinPredicate
            .call(&*addon.recipe_type, "predicate", || predicate(&check))
            .unwrap_or(false)
    })
    .unwrap_or(true)
}

/// Resolves a loaded mechanical press at `pos`: its engine dimension and speed, or `None` when
/// `pos` is not a loaded mechanical press, no world is open, or called inside one of Create's
/// writes.
fn api_press(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<(usize, f32)> {
    if crate::glue::world::try_with_world(|_| ()).is_none() || !level.is_loaded(host, pos) {
        return None;
    }
    let state = level.block_state(host, pos)?;
    if crate::glue::states::key_of(Block::MechanicalPress) != Some(state.block()) {
        return None;
    }
    let dimension = level.dimension().id(host)?;
    let dim = crate::glue::world::known_level_index(dimension)?;
    crate::glue::world::try_with_world(|w| {
        let present = w.dims.get(dim)?.presses.contains_key(&pos);
        let speed = w.speed(dim, pos).unwrap_or(0.0);
        present.then(|| (dim, crate::api::kinetics::unless_frozen(host, speed)))
    })?
}

/// `create::api::basin::press_state`: the mechanical press at `pos` and its cycle.
pub(crate) fn api_press_state(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<crate::api::basin::PressState> {
    let (dim, speed) = api_press(host, level, pos)?;
    let p = crate::glue::world::try_with_world(|w| {
        w.dims.get(dim).and_then(|d| d.presses.get(&pos).copied())
    })??;
    Some(crate::api::basin::PressState {
        running: p.running,
        ticks: p.ticks,
        mode: match p.mode {
            create_engine::press::Mode::World => crate::api::basin::PressMode::World,
            create_engine::press::Mode::Belt => crate::api::basin::PressMode::Belt,
            create_engine::press::Mode::Basin => crate::api::basin::PressMode::Basin,
        },
        finished: p.finished,
        speed,
        tick_speed: if speed.is_finite() && speed != 0.0 {
            create_engine::press::tick_speed(speed)
        } else {
            0
        },
    })
}

/// `create::api::basin::start_press_basin`: `PressingBehaviour.start(Mode.BASIN)` on the press
/// at `pos`, telling its clients at the next publication (`sendData`).
pub(crate) fn api_start_press_basin(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    let Some((dim, _)) = api_press(host, level, pos) else {
        return false;
    };
    crate::glue::world::try_with_world_mut(|w| {
        let Some(d) = w.dims.get_mut(dim) else {
            return false;
        };
        let Some(p) = d.presses.get_mut(&pos) else {
            return false;
        };
        p.start(create_engine::press::Mode::Basin);
        d.press_changes.push(pos);
        true
    })
    .unwrap_or(false)
}

/// `create::api::basin::clear_press_basin`: `BasinOperatingBlockEntity.basinRemoved = true` on
/// the press at `pos`, which its next turn takes (`onBasinRemoved`).
pub(crate) fn api_clear_press_basin(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    let Some((dim, _)) = api_press(host, level, pos) else {
        return false;
    };
    crate::glue::world::try_with_world_mut(|w| {
        let Some(d) = w.dims.get_mut(dim) else {
            return false;
        };
        let Some(p) = d.presses.get_mut(&pos) else {
            return false;
        };
        p.clear_basin_link();
        true
    })
    .unwrap_or(false)
}

/// `create::api::basin::matching_recipes`: matching recipes for `recipe_types` in the basin at
/// `pos`, in Create's `RecipeTrie` + descending item-ingredient-count order.
pub(crate) fn api_matching_recipes(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    recipe_types: &[&str],
) -> Option<Vec<BasinRecipe>> {
    if !recipes::ready() || !api_is_basin(host, level, pos) {
        return None;
    }
    with_api_level(host, level, |lv| {
        let slots = basin_slots(lv, pos)?;
        let tanks = basin_tanks(lv.dim, pos);
        recipes::with_basin_books(recipe_types, |books| {
            if basin::is_empty(&slots, &tanks) || recipe_types.is_empty() {
                return Vec::new();
            }
            let filter = super::filtering::filter_at(lv.dim, pos);
            let candidates = with_context(lv, pos, |cx| {
                books
                    .matching(&slots, &tanks, cx)
                    .into_iter()
                    .filter(|&(_, recipe)| {
                        super::filtering::basin_recipe_passes(&*lv.host, filter.as_ref(), recipe)
                    })
                    .collect::<Vec<_>>()
            });
            candidates
                .into_iter()
                .filter(|&(_, recipe)| {
                    can_accept_outputs(lv, pos, &slots, &tanks, recipe)
                        && predicate_allows(&*lv.host, lv.level, pos, recipe)
                })
                .map(|(kind, recipe)| summary(kind, recipe))
                .collect()
        })
    })
}

/// `create::api::basin::recipe_matches`: whether `recipe_id` of `recipe_type` matches the basin
/// at `pos` (`BasinRecipe.match`).
pub(crate) fn api_recipe_matches(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    recipe_type: &str,
    recipe_id: &str,
) -> Option<bool> {
    if !recipes::ready() || !api_is_basin(host, level, pos) {
        return None;
    }
    let recipe = recipes::find_basin_recipe(recipe_type, recipe_id)?;
    with_api_level(host, level, |lv| {
        Some(basin_recipe_matches(lv, pos, &recipe, false))
    })
}

/// `create::api::basin::apply_recipe`: applies `recipe_id` of `recipe_type` to the basin at `pos`
/// (`BasinRecipe.apply` + `notifyChangeOfContents`). A transaction around it that aborts undoes all
/// of it.
pub(crate) fn api_apply_recipe(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    recipe_type: &str,
    recipe_id: &str,
) -> Option<bool> {
    if !recipes::ready() || !api_is_basin(host, level, pos) {
        return None;
    }
    let recipe = recipes::find_basin_recipe(recipe_type, recipe_id)?;
    with_api_level(host, level, |lv| {
        let (level, dim, dimension) = (lv.level, lv.dim, lv.dimension);
        // The slots and the spout's buffers are the block entity's; the tanks are the engine's.
        StoreJournal::within(&mut *lv.host, dim, Store::Basin, pos, |host| {
            let mut lv = ServerLevel {
                host,
                level,
                dim,
                dimension,
            };
            apply_loaded_recipe(&mut lv, pos, pos, None, &recipe)
        })
        .unwrap_or(Some(false))
    })
}

/// Blaze burners' ticks (`BlazeBurnerBlockEntity.tick`): the fuel burns down, and the heat a tick
/// sets (`updateBlockState`) is written to the block (`blaze`) if it shows another, which fans
/// and basins read.
pub fn tick_burners(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut shown = Vec::new();
    // Their clients are told whether they are creative (`set_shown`).
    let told = with_world(|w| std::mem::take(&mut w.dims[dim].burners_told)).unwrap_or_default();
    for pos in told {
        let Some(creative) =
            with_world(|w| w.dims[dim].burners.get(&pos).map(|b| b.creative.is_some())).flatten()
        else {
            continue;
        };
        set_shown(lv, pos, &[(CREATIVE_KEY, creative.then_some(Tag::Byte(1)))]);
    }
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
    let regular = lv
        .block_state(pos)
        .is_some_and(|s| lv.state_property(s, "flame_type").as_deref() == Some("regular"));
    let used = lit_burner(&stacks::id(&*lv.host, stack), regular);
    if used == Some(LitBurnerUse::Extinguish) {
        lv.play_block_sound("minecraft:block.fire.extinguish", pos, 0.5, 2.0);
        if let Some(living) = lv.host.living(player.entity()) {
            living.hurt_and_break(lv.host, slot_of(hand), 1);
        }
        if let Some(empty) = lv.host.block_state_id("create:blaze_burner") {
            lv.set_state(pos, empty, crate::glue::server::update_all());
        }
        return true;
    }
    if used == Some(LitBurnerUse::Soul) {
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
    // `spawnParticleBurst` on the clicking player's client, as its own click fuels the burner.
    if overflow {
        use create_engine::machine_fx::{CHANNEL, Told, encode};
        let soul = lv
            .info(pos)
            .and_then(|(_, i)| i.heat)
            .is_some_and(|h| h >= Heat::Seething);
        let m = encode(&Told::Burst { pos, soul });
        crate::glue::net::send_to_player(lv.host, player, CHANNEL, &m);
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
        let shown = info.heat.unwrap_or(Heat::Smouldering);
        let heat = with_world(|w| w.creative_burner_fuel(dim, pos, shown)).flatten()?;
        lv.set_property(
            pos,
            "blaze",
            burner::heat_name(heat),
            crate::glue::server::update_all(),
        );
        burner_sound(lv, pos, burner::fuelled);
        return Some(None);
    }
    let host = &*lv.host;
    let (fuel, time) = fuel_of(host, stack)?;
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
    burner_sound(lv, pos, burner::fuelled);
    lv.set_property(
        pos,
        "blaze",
        burner::heat_name(heat),
        crate::glue::server::update_all(),
    );
    if info.heat != Some(heat) {
        burner_sound(lv, pos, burner::heat_changed);
    }
    Some(remainder)
}

/// Plays one of a burner's sounds for all near it, its volume and pitch rolled.
fn burner_sound(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    of: fn(f32, f32) -> (&'static str, f32, f32),
) {
    let mut rng = Rng::new(lv.seed_at(pos));
    let (name, volume, pitch) = of(rng.next_float(), rng.next_float());
    let source = crate::platform::SoundSource::Blocks;
    sound(lv, name, pos, source, volume, pitch);
}

/// `BlazeBurnerHandler.splashExtinguishesBurner`: a splash or lingering bottle of plain water
/// that broke on the side `face` of the block `hit` puts out the flames near it.
pub(super) fn splash(lv: &mut ServerLevel<'_>, projectile: u32, hit: [i32; 3], face: [i32; 3]) {
    let bottle = lv.host.entity(projectile);
    if bottle
        .and_then(|e| e.nbt(&mut *lv.host))
        .is_some_and(|data| plain_water(&data))
    {
        put_out_flames(lv, hit, face);
    }
}

/// Whether a thrown bottle, by its entity's data, holds water and no effect.
fn plain_water(data: &Compound) -> bool {
    let of = |c: &Compound, key: &str| match c.get(&key.into()) {
        Some(Tag::Compound(inner)) => Some(inner.clone()),
        _ => None,
    };
    of(data, "Item")
        .and_then(|item| of(&item, "components"))
        .and_then(|c| {
            c.get(&crate::glue::logistics::items::POTION_CONTENTS.into())
                .map(crate::glue::logistics::items::contents_of_tag)
        })
        .is_some_and(|c| {
            c.potion.as_deref() == Some("minecraft:water") && c.custom_effects.is_empty()
        })
}

/// The burners with a flame and no blaze that a splash reaches ([`burner::splashed`]) are empty.
fn put_out_flames(lv: &mut ServerLevel<'_>, hit: [i32; 3], face: [i32; 3]) {
    let Some(empty) = crate::glue::trains::default_state(&*lv.host, "create:blaze_burner") else {
        return;
    };
    for pos in burner::splashed(hit, face) {
        if lv
            .info(pos)
            .is_some_and(|(b, _)| b == Block::LitBlazeBurner)
        {
            burner_sound(lv, pos, burner::extinguished);
            lv.set_state(pos, empty, crate::glue::server::update_all());
        }
    }
}

/// What `stack` burns as in a blaze burner, and for how long: a data map's superheating fuel (the
/// blaze cake) or the special tag; else a furnace fuel's burn time, or the regular tag (as coal).
fn fuel_of(host: &dyn Host, stack: &ItemStack) -> Option<(burner::Fuel, i32)> {
    use burner::Fuel;
    let held = stacks::id(host, stack);
    if held == "create:blaze_cake"
        || stacks::item_tagged(host, &held, "create:blaze_burner_fuel/special")
    {
        return Some((Fuel::Special, 3200));
    }
    match host.item_burn_time(stack.item()) {
        Some(t) if t > 0 => Some((Fuel::Normal, t)),
        _ => stacks::item_tagged(host, &held, "create:blaze_burner_fuel/regular")
            .then_some((Fuel::Normal, 1600)),
    }
}

/// `BlazeBurnerBlock.useItemOn` and `LitBlazeBurnerBlock.useItemOn` on the client, for the burner
/// `block` at `pos`.
pub(super) fn predict_burner(
    host: &dyn crate::platform::ClientHost,
    level: LevelRef,
    (pos, block, heat): ([i32; 3], Block, Heat),
    stack: Option<&ItemStack>,
) -> Option<Answer> {
    let held = stack.map(|s| stacks::id(host, s));
    if block == Block::LitBlazeBurner {
        let flame = level.block_property(host, pos, "flame_type");
        return lit_burner(&held?, flame == Some("regular")).map(|_| Answer::Success);
    }
    let item = match held.as_deref() {
        None => BurnerItem::Empty,
        Some("create:goggles") => BurnerItem::Goggles,
        Some("minecraft:flint_and_steel") => BurnerItem::FlintAndSteel,
        Some("create:creative_blaze_cake") => BurnerItem::CreativeFuel,
        Some(_) => stack
            .and_then(|s| fuel_of(host, s))
            .map_or(BurnerItem::Other, |(fuel, _)| BurnerItem::Fuel(fuel)),
    };
    let data = host.block_entity(level, pos).and_then(|e| e.data(host));
    let goggles = data
        .as_ref()
        .is_some_and(|d| d.get(&GOGGLES_KEY.into()) == Some(&Tag::Byte(1)));
    let creative = data
        .as_ref()
        .is_some_and(|d| d.get(&CREATIVE_KEY.into()) == Some(&Tag::Byte(1)));
    let keeper = Dir::ALL
        .into_iter()
        .filter(|d| d.axis() != create_engine::kinetics::Axis::Y)
        .map(|d| create_engine::pos::saturating_add(pos, d.offset()))
        .any(|p| {
            crate::glue::cracks::block_at(host, level, p)
                .is_some_and(|(b, _)| b == Block::StockTicker)
        });
    create_engine::block_use::blaze_burner(heat, goggles, creative, keeper, item)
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

    /// `ProcessingRecipe.rollResults` rolls at each look: a full basin starts a recipe whose result
    /// may fail as soon as it does.
    #[test]
    fn a_full_basin_starts_a_recipe_that_makes_nothing_this_time() {
        const POS: [i32; 3] = [4, 64, 4];
        const SAND: &str = "minecraft:sand";
        let (mut s, world) = TestServer::with_create(&[], &[SAND, "minecraft:stone"]);
        with_test_world(world, || {
            s.place(POS, crate::glue::trains::test_server::BASIN);
            let mut slots: Vec<Slot> = vec![None; basin::SLOTS];
            slots[0] = Some((SAND.into(), 1));
            slots[basin::OUTPUTS].fill(Some(("minecraft:stone".into(), 64)));
            let recipe = |chance| basin::Recipe {
                id: "test:chance".into(),
                ingredients: vec![vec![SAND.into()]],
                results: vec![Output {
                    item: SAND.into(),
                    count: 1,
                    chance,
                }],
                time: 0,
                heat: basin::HeatReq::None,
                fluids: vec![],
                fluid_results: vec![],
            };
            let mut starts = |chance| {
                (0..200)
                    .filter(|_| {
                        let tanks = basin::Tanks::default();
                        can_accept_outputs(&mut s.level(), POS, &slots, &tanks, &recipe(chance))
                    })
                    .count()
            };
            assert_eq!(starts(1.0), 0);
            assert!((60..140).contains(&starts(0.5)));
            assert!(starts(0.9) > 0);
        });
    }

    #[test]
    fn a_splash_of_plain_water_puts_out_the_flames_it_reaches() {
        isolated_assembly(
            "glue::processing::basin::shown_tests::a_splash_of_plain_water_puts_out_the_flames_it_reaches",
            || {
                const LIT: &str = "create:lit_blaze_burner[flame_type=regular]";
                const EMPTY: &str = "create:blaze_burner[blaze=none,facing=north]";
                const KINDLED: &str = "create:blaze_burner[blaze=kindled,facing=north]";
                let states = [(EMPTY, 0), (KINDLED, 1), (LIT, 0)];
                let (mut s, world) = TestServer::with_create(&states, &[]);
                with_test_world(world, || {
                    let [hit, beside, blaze, far] =
                        [[0, 64, 0], [1, 65, 0], [-1, 65, 0], [2, 65, 0]];
                    for (pos, state) in [(hit, LIT), (beside, LIT), (far, LIT), (blaze, KINDLED)] {
                        s.place(pos, state);
                    }
                    let shown = |s: &mut TestServer, pos| s.level().info(pos).map(|(b, _)| b);
                    put_out_flames(&mut s.level(), hit, [0, 1, 0]);
                    let burners = [hit, beside, blaze, far].map(|p| shown(&mut s, p));
                    let (blaze, lit) = (Some(Block::BlazeBurner), Some(Block::LitBlazeBurner));
                    assert_eq!(burners, [blaze, blaze, blaze, lit]);
                    assert_eq!(s.sounds, ["minecraft:block.fire.extinguish"; 2]);
                });
                let bottle = |contents: Compound| {
                    let key = |k: &str, v| Compound::from([(k.into(), Tag::Compound(v))]);
                    key(
                        "Item",
                        key("components", key("minecraft:potion_contents", contents)),
                    )
                };
                let potion = |id: &str| Compound::from([("potion".into(), Tag::String(id.into()))]);
                assert!(plain_water(&bottle(potion("minecraft:water"))));
                assert!(!plain_water(&bottle(potion("minecraft:swiftness"))));
                assert!(!plain_water(&Compound::new()));
            },
        );
    }

    /// `tryUpdateFuel`: a fed blaze is heard, and once more when the heat it shows changes.
    #[test]
    fn a_fed_burner_is_heard() {
        isolated_assembly(
            "glue::processing::basin::shown_tests::a_fed_burner_is_heard",
            || {
                const POS: [i32; 3] = [4, 64, 4];
                const LOW: &str = "create:blaze_burner[blaze=smouldering,facing=north]";
                const SEETHING: &str = "create:blaze_burner[blaze=seething,facing=north]";
                let cake = "create:blaze_cake";
                let (mut s, world) = TestServer::with_create(&[(LOW, 0), (SEETHING, 1)], &[cake]);
                with_test_world(world, || {
                    s.place(POS, LOW);
                    let state = crate::glue::states::id(s.state(LOW)).unwrap();
                    with_world(|w| w.apply_block_change(0, POS, 0, state, false));
                    let stack = s.stack(cake, 1);
                    let shoot = "minecraft:entity.blaze.shoot";
                    assert!(feed_burner(&mut s.level(), POS, &stack, true, true).is_some());
                    assert_eq!(s.sounds, [""; 0]);
                    assert!(feed_burner(&mut s.level(), POS, &stack, true, false).is_some());
                    assert_eq!(s.sounds, [shoot, "minecraft:entity.blaze.ambient"]);
                    with_world(|w| w.dims[0].burners.get_mut(&POS).unwrap().remaining = 9);
                    assert!(feed_burner(&mut s.level(), POS, &stack, true, false).is_some());
                    assert_eq!(s.sounds[2..], [shoot]);
                });
            },
        );
    }

    /// A burner's clients are told whether it is creative, which its saved `isCreative` doesn't
    /// tell them: once it reads data (a saved world, a command) or takes a creative blaze cake.
    #[test]
    fn a_creative_burner_tells_its_clients() {
        isolated_assembly(
            "glue::processing::basin::shown_tests::a_creative_burner_tells_its_clients",
            || {
                const POS: [i32; 3] = [4, 64, 4];
                const BURNER: &str = "create:blaze_burner[blaze=kindled,facing=north]";
                let cake = "create:creative_blaze_cake";
                let (mut s, world) = TestServer::with_create(&[(BURNER, 0)], &[cake]);
                with_test_world(world, || {
                    let kind = crate::glue::kinetics::kind().unwrap();
                    s.with_entity(POS, BURNER, kind, Compound::new());
                    let state = crate::glue::states::id(s.state(BURNER)).unwrap();
                    with_world(|w| w.apply_block_change(0, POS, 0, state, false));
                    let shown =
                        |s: &TestServer| s.entity_data[&POS].get(&CREATIVE_KEY.into()).cloned();
                    let load = |s: &mut TestServer, creative: i8| {
                        let tag = Compound::from([("isCreative".into(), Tag::Byte(creative))]);
                        let lv = &mut s.level();
                        crate::glue::processing::Processing.load_entity(
                            lv,
                            POS,
                            Block::BlazeBurner,
                            &tag,
                        );
                        tick_burners(lv);
                    };
                    tick_burners(&mut s.level());
                    assert_eq!(shown(&s), None);
                    load(&mut s, 1);
                    assert_eq!(shown(&s), Some(Tag::Byte(1)));
                    load(&mut s, 0);
                    assert_eq!(shown(&s), None);

                    let stack = s.stack(cake, 1);
                    let lv = &mut s.level();
                    assert_eq!(feed_burner(lv, POS, &stack, true, false), Some(None));
                    tick_burners(lv);
                    assert_eq!(shown(&s), Some(Tag::Byte(1)));
                });
            },
        );
    }
}

#[cfg(test)]
mod addon_basin_tests {
    use super::*;
    use crate::glue::processing::press::press_turn;
    use crate::glue::processing::recipes::{Recipes, clear_addon_basin_types_for_test};
    use crate::glue::server::update_all;
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::test_server::{
        AIR, BELT, BELT_END, BELT_MIDDLE, MOTOR, TestServer, isolated_assembly,
    };
    use crate::glue::world::{note_level, with_test_world};
    use crate::platform::serde_json::json;
    use create_engine::belt::{Item, Process};
    use create_engine::filter::Filter;
    use create_engine::press::Mode;
    use create_engine::processing::{Book, Output};
    use create_engine::tank::{Fluid, Ingredient};

    const PRESS: &str = "create:mechanical_press[facing=east]";
    const BASIN_DOWN: &str = "create:basin[facing=down]";
    const BASIN_EAST: &str = "create:basin[facing=east]";
    const CHUTE: &str = "create:chute[facing=down,shape=normal,waterlogged=false]";
    const BURNER_NONE: &str = "create:blaze_burner[blaze=none,facing=north]";
    const BURNER_KINDLED: &str = "create:blaze_burner[blaze=kindled,facing=north]";
    const MOLD: &str = "createdieselgenerators:mold";
    const PLATE: &str = "createdieselgenerators:plate";
    const IRON: &str = "minecraft:iron_ingot";
    const IRON_BLOCK: &str = "minecraft:iron_block";
    const IRON_SHEET: &str = "create:iron_sheet";
    const SUGAR: &str = "minecraft:sugar";
    const MOLDING: &str = "createdieselgenerators:compression_molding";
    const MOLDING_RECIPE: &str = "createdieselgenerators:compression_molding/plate";

    const BASIN_POS: [i32; 3] = [2, 64, 1];
    const BURNER_POS: [i32; 3] = [2, 63, 1];
    const PRESS_POS: [i32; 3] = [2, 66, 1];
    const MOTOR_POS: [i32; 3] = [1, 66, 1];

    struct MoldingAddon;

    #[crate::platform::__subscriptions]
    impl crate::platform::Hooks for MoldingAddon {
        fn register(
            &self,
            registrar: &mut dyn crate::platform::Registrar,
            _: &crate::platform::RegistrationContext,
        ) {
            crate::api::basin::register_press_recipe_type(registrar, MOLDING).unwrap();
            crate::api::basin::register_recipe_type(registrar, MOLDING).unwrap();
        }
    }

    fn install_recipes(
        mixing: Vec<basin::Recipe>,
        compacting: Vec<basin::Recipe>,
        basin_types: HashMap<String, Vec<basin::Recipe>>,
    ) {
        recipes::set_test_recipes(Recipes {
            stonecutting: 0,
            mixed_as: HashMap::new(),
            milling: Book::default(),
            pressing: Book::default(),
            crushing: Book::default(),
            cutting: Book::default(),
            mixing,
            compacting,
            basin_types,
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
            ignored_crafting: Default::default(),
            squares: Vec::new(),
        });
    }

    fn seed_compressed(items: &[&str]) {
        COMPRESSED.with_borrow_mut(|c| {
            for item in items {
                c.insert((*item).to_owned(), Vec::new());
            }
        });
    }

    fn setup_basin(s: &mut TestServer, state_name: &str) {
        let state = s.state(state_name);
        assert!(s.level().set_state(BASIN_POS, state, update_all()));
        s.with_entity(
            BASIN_POS,
            state_name,
            crate::glue::kinetics::kind().unwrap(),
            Compound::new(),
        );
        s.container(BASIN_POS, state_name, basin::SLOTS);
    }

    fn setup_press(s: &mut TestServer) {
        crate::glue::ensure_column(&mut *s.level().host, "minecraft:overworld", [0, 0]);
        for (pos, name) in [(MOTOR_POS, MOTOR), (PRESS_POS, PRESS)] {
            let state = s.state(name);
            assert!(s.level().set_state(pos, state, update_all()));
        }
        crate::glue::kinetics::Kinetics.level_tick(&mut s.level());
        with_world(|w| {
            let mut turns = w.block_entity_ticks(0, 0);
            while turns.next(w).is_some() {}
        })
        .unwrap();
        crate::glue::kinetics::Solve.level_tick(&mut s.level());
        assert_ne!(s.level().speed(PRESS_POS), 0.0, "motor turns the press");
    }

    fn step_press(s: &mut TestServer) {
        s.game_time += 1;
        with_world(|w| w.tick(0, &mut Vec::new()));
        super::super::spoutput::turn(&mut s.level(), BASIN_POS);
        press_turn(&mut s.level(), PRESS_POS);
        crate::glue::processing::Processing.level_tick(&mut s.level());
    }

    fn set_pressing(s: &mut TestServer) {
        s.set_recipes(
            "create:pressing",
            &[(
                "create:pressing/iron_ingot",
                json!({"ingredients": [{"item": IRON}], "results": [{"id": IRON_SHEET}]}),
            )],
        );
    }

    #[test]
    fn press_accepts_addon_compression_molding_over_compacting_and_restarts() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::press_accepts_addon_compression_molding_over_compacting_and_restarts",
            || {
                clear_addon_basin_types_for_test();
                let extra = [
                    (PRESS, 0),
                    (BASIN_DOWN, 0),
                    (BASIN_EAST, 1),
                    (BURNER_NONE, 0),
                    (BURNER_KINDLED, 1),
                ];
                let items = [IRON, IRON_BLOCK, IRON_SHEET, MOLD, PLATE, SUGAR];
                let (mut s, world) = TestServer::with_create_and_addon(
                    &extra,
                    &items,
                    Some(crate::platform::ModEntry::new(
                        "createdieselgenerators",
                        Box::new(MoldingAddon),
                    )),
                );
                with_test_world(world, || {
                    s.whole_transactions = true;
                    let level = s.level().level;
                    note_level(level, 0);
                    setup_basin(&mut s, BASIN_DOWN);
                    setup_press(&mut s);
                    set_pressing(&mut s);
                    s.set_recipes(
                        "create:compacting",
                        &[(
                            "create:compacting/iron_block",
                            json!({"ingredients": [{"item": IRON}], "results": [{"id": IRON_BLOCK}]}),
                        )],
                    );
                    s.set_recipes(
                        MOLDING,
                        &[(
                            MOLDING_RECIPE,
                            json!({"ingredients": [{"item": IRON}, {"item": MOLD}], "results": [{"id": PLATE, "chance": 1.5}]}),
                        )],
                    );
                    crate::glue::processing::Processing.tags_updated(&s);
                    seed_compressed(&items);
                    assert_eq!(
                        recipes::with(|r| (
                            r.compacting[1].id.clone(),
                            r.compacting[1].results[0].chance
                        )),
                        Some((MOLDING_RECIPE.to_owned(), 1.5)),
                    );

                    // Two ingots + two molds: the 2-ingredient molding recipe beats the
                    // 1-ingredient compacting recipe, runs both cycles back-to-back, and then
                    // stops once inputs run out.
                    let iron = s.stack(IRON, 2);
                    let mold = s.stack(MOLD, 2);
                    s.put_slot(BASIN_POS, 0, Some(iron));
                    s.put_slot(BASIN_POS, 1, Some(mold));
                    let types = ["create:compacting", MOLDING];
                    let matched = api_matching_recipes(&mut s, level, BASIN_POS, &types).unwrap();
                    assert_eq!(matched.len(), 2);
                    assert_eq!(matched[0].id, MOLDING_RECIPE);
                    assert_eq!(matched[0].recipe_type, "create:compacting");
                    with_world(|w| w.dims[0].notify_basin_contents(BASIN_POS));

                    // First turn triggers basin -> press look -> press starts Mode::Basin.
                    step_press(&mut s);
                    let started = with_world(|w| w.dims[0].presses[&PRESS_POS]).unwrap();
                    assert_eq!((started.running, started.mode), (true, Mode::Basin));
                    assert_eq!(started.operator.recipe, Some(1));

                    // Run until two cycles finish (16 RPM -> 2 cycle ticks/tick -> ~122 ticks each).
                    for _ in 0..260 {
                        step_press(&mut s);
                        if s.level().slot(BASIN_POS, 0).is_none()
                            && with_world(|w| !w.dims[0].presses[&PRESS_POS].running).unwrap()
                        {
                            break;
                        }
                    }

                    assert_eq!(s.level().slot(BASIN_POS, 0), None);
                    assert_eq!(s.level().slot(BASIN_POS, 1), None);
                    let out = s.level().slot(BASIN_POS, 9).unwrap();
                    assert_eq!(stacks::id(&s, &out), PLATE);
                    assert_eq!(out.count(), 2);
                    let ended = with_world(|w| w.dims[0].presses[&PRESS_POS]).unwrap();
                    assert_eq!(
                        (
                            ended.running,
                            ended.mode,
                            ended.finished,
                            ended.operator.checker.pending()
                        ),
                        (false, Mode::Basin, true, true)
                    );

                    s.set_recipes(MOLDING, &[]);
                    crate::glue::processing::Processing.tags_updated(&s);
                    s.put_slot(BASIN_POS, 0, Some(s.stack(IRON, 1)));
                    s.put_slot(BASIN_POS, 1, Some(s.stack(MOLD, 1)));
                    let matched = api_matching_recipes(&mut s, level, BASIN_POS, &types).unwrap();
                    assert_eq!(matched.len(), 1);
                    assert_eq!(matched[0].id, "create:compacting/iron_block");
                    recipes::clear();
                });
            },
        );
    }

    #[test]
    fn a_full_sideways_target_buffers_results_then_wakes_the_press() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::a_full_sideways_target_buffers_results_then_wakes_the_press",
            || {
                use super::super::spoutput;
                let extra = [(PRESS, 0), (BASIN_DOWN, 0), (BASIN_EAST, 1), (CHUTE, 0)];
                let (mut s, world) = TestServer::with_create(&extra, &[IRON, IRON_BLOCK]);
                with_test_world(world, || {
                    s.whole_transactions = true;
                    s.hollow.insert(s.state(AIR));
                    note_level(s.level().level, 0);
                    setup_basin(&mut s, BASIN_EAST);
                    setup_press(&mut s);
                    seed_compressed(&[IRON]);
                    let results = vec![(IRON_BLOCK.to_owned(), 1)];
                    assert!(!spoutput::accepts(&mut s.level(), BASIN_POS, &results));
                    assert!(spoutput::accepts(&mut s.level(), BASIN_POS, &[]));

                    let target = [3, 63, 1];
                    let state = s.state(CHUTE);
                    assert!(s.level().set_state(target, state, update_all()));
                    s.with_entity(
                        target,
                        CHUTE,
                        crate::glue::kinetics::kind().unwrap(),
                        Compound::new(),
                    );
                    s.container(target, CHUTE, 1);
                    s.put_slot(target, 0, Some(s.stack(IRON, 64)));
                    s.put_slot(BASIN_POS, 0, Some(s.stack(IRON, 2)));
                    install_recipes(
                        Vec::new(),
                        vec![basin::Recipe {
                            id: "create:compacting/iron_block".into(),
                            ingredients: vec![vec![IRON.into()]],
                            results: vec![Output {
                                item: IRON_BLOCK.into(),
                                count: 1,
                                chance: 1.0,
                            }],
                            time: 0,
                            heat: basin::HeatReq::None,
                            fluids: Vec::new(),
                            fluid_results: Vec::new(),
                        }],
                        HashMap::new(),
                    );

                    assert!(spoutput::accepts(&mut s.level(), BASIN_POS, &results));
                    press_on_basin(&mut s.level(), PRESS_POS);
                    for _ in 0..130 {
                        step_press(&mut s);
                    }
                    assert_eq!(spoutput::facing(&s.level(), BASIN_POS), Dir::East);
                    assert_eq!(s.level().slot(BASIN_POS, 0).unwrap().count(), 1);
                    assert_eq!(s.level().slot(BASIN_POS, 9), None);
                    assert_eq!(s.level().slot(target, 0).unwrap().count(), 64);
                    assert!(!spoutput::can_continue(&s.level(), BASIN_POS));
                    assert!(!with_world(|w| w.dims[0].presses[&PRESS_POS].running).unwrap());

                    s.put_slot(target, 0, None);
                    step_press(&mut s);
                    let delivered = s.level().slot(target, 0).unwrap();
                    assert_eq!(stacks::id(&s, &delivered), IRON_BLOCK);
                    assert!(spoutput::can_continue(&s.level(), BASIN_POS));
                    assert!(with_world(|w| w.dims[0].presses[&PRESS_POS].running).unwrap());
                    recipes::clear();
                });
            },
        );
    }

    #[test]
    fn press_respects_basin_filter_heat_and_fluid_only_spout() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::press_respects_basin_filter_heat_and_fluid_only_spout",
            || {
                let extra = [
                    (PRESS, 0),
                    (BASIN_DOWN, 0),
                    (BASIN_EAST, 1),
                    (BURNER_NONE, 0),
                    (BURNER_KINDLED, 1),
                ];
                let items = [IRON, IRON_BLOCK, MOLD, PLATE];
                let (mut s, world) = TestServer::with_create(&extra, &items);
                with_test_world(world, || {
                    s.whole_transactions = true;
                    note_level(s.level().level, 0);
                    seed_compressed(&items);
                    setup_basin(&mut s, BASIN_DOWN);
                    setup_press(&mut s);

                    let heated_molding = basin::Recipe {
                        id: "createdieselgenerators:compression_molding/heated".into(),
                        ingredients: vec![vec![IRON.into()], vec![MOLD.into()]],
                        results: vec![Output {
                            item: PLATE.into(),
                            count: 1,
                            chance: 1.0,
                        }],
                        time: 0,
                        heat: basin::HeatReq::Heated,
                        fluids: Vec::new(),
                        fluid_results: Vec::new(),
                    };
                    let compacting_iron = basin::Recipe {
                        id: "create:compacting/iron_block".into(),
                        ingredients: vec![vec![IRON.into()]],
                        results: vec![Output {
                            item: IRON_BLOCK.into(),
                            count: 1,
                            chance: 1.0,
                        }],
                        time: 0,
                        heat: basin::HeatReq::None,
                        fluids: Vec::new(),
                        fluid_results: Vec::new(),
                    };
                    let fluid_press = basin::Recipe {
                        id: "mymod:press/squeeze".into(),
                        ingredients: vec![vec![MOLD.into()]],
                        results: Vec::new(),
                        time: 0,
                        heat: basin::HeatReq::None,
                        fluids: Vec::new(),
                        fluid_results: vec![(Fluid::Water, 250)],
                    };
                    install_recipes(
                        Vec::new(),
                        vec![
                            heated_molding.clone(),
                            compacting_iron.clone(),
                            fluid_press.clone(),
                        ],
                        HashMap::from([(
                            "createdieselgenerators:compression_molding".into(),
                            vec![heated_molding, fluid_press],
                        )]),
                    );

                    // Unheated burner: heated_molding does not match, so compacting runs if iron
                    // is present.
                    let none_burner = s.state(BURNER_NONE);
                    assert!(s.level().set_state(BURNER_POS, none_burner, update_all()));
                    let iron = s.stack(IRON, 1);
                    let mold = s.stack(MOLD, 1);
                    s.put_slot(BASIN_POS, 0, Some(iron));
                    s.put_slot(BASIN_POS, 1, Some(mold));
                    press_on_basin(&mut s.level(), PRESS_POS);
                    assert_eq!(
                        with_world(|w| w.dims[0].presses[&PRESS_POS].operator.recipe).flatten(),
                        Some(1),
                        "falls back to unheated compacting"
                    );

                    // Reset press, heat burner, and set basin filter to PLATE: heated_molding wins.
                    with_world(|w| {
                        let p = w.dims[0].presses.get_mut(&PRESS_POS).unwrap();
                        p.running = false;
                        p.operator.recipe = None;
                        w.dims[0]
                            .chute_filters
                            .insert(BASIN_POS, Filter::item(PLATE));
                    });
                    let kindled = s.state(BURNER_KINDLED);
                    assert!(s.level().set_state(BURNER_POS, kindled, update_all()));
                    press_on_basin(&mut s.level(), PRESS_POS);
                    assert_eq!(
                        with_world(|w| w.dims[0].presses[&PRESS_POS].operator.recipe).flatten(),
                        Some(0)
                    );

                    // Fluid-only press recipe with sideways basin (no item target below spout):
                    // `compact_in_basin` succeeds and puts water into the output tank.
                    setup_basin(&mut s, BASIN_EAST);
                    let mold = s.stack(MOLD, 1);
                    s.put_slot(BASIN_POS, 1, Some(mold));
                    with_world(|w| {
                        let p = w.dims[0].presses.get_mut(&PRESS_POS).unwrap();
                        p.running = false;
                        p.operator.recipe = Some(2);
                        w.dims[0].chute_filters.remove(&BASIN_POS);
                    });
                    compact_in_basin(&mut s.level(), PRESS_POS);
                    assert_eq!(s.level().slot(BASIN_POS, 1), None);
                    assert_eq!(
                        basin_tanks(0, BASIN_POS).output,
                        [Some((Fluid::Water, 250)), None]
                    );

                    recipes::clear();
                });
            },
        );
    }

    #[test]
    fn addon_basin_processing_queries_match_filter_heat_and_spout_and_apply_safely() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::addon_basin_processing_queries_match_filter_heat_and_spout_and_apply_safely",
            || {
                let extra = [
                    (PRESS, 0),
                    (BASIN_DOWN, 0),
                    (BASIN_EAST, 1),
                    (BURNER_NONE, 0),
                    (BURNER_KINDLED, 1),
                ];
                let items = [IRON, MOLD, PLATE, SUGAR];
                let (mut s, world) = TestServer::with_create(&extra, &items);
                with_test_world(world, || {
                    s.whole_transactions = true;
                    note_level(s.level().level, 0);
                    seed_compressed(&items);
                    let level = s.level().level;

                    // Non-basin position returns false / None.
                    assert!(!api_is_basin(&*s.level().host, level, [5, 64, 5]));
                    assert_eq!(api_can_continue(&*s.level().host, level, [5, 64, 5]), None);
                    assert_eq!(api_heat_level(&*s.level().host, level, [5, 64, 5]), None);

                    setup_basin(&mut s, BASIN_DOWN);
                    let kindled = s.state(BURNER_KINDLED);
                    assert!(s.level().set_state(BURNER_POS, kindled, update_all()));
                    assert!(api_is_basin(&*s.level().host, level, BASIN_POS));
                    assert_eq!(
                        api_can_continue(&*s.level().host, level, BASIN_POS),
                        Some(true)
                    );
                    assert_eq!(
                        api_heat_level(&*s.level().host, level, BASIN_POS),
                        Some(Heat::Kindled)
                    );

                    let ferment_zero = basin::Recipe {
                        id: "mymod:ferment/zero".into(),
                        ingredients: Vec::new(),
                        results: vec![Output {
                            item: PLATE.into(),
                            count: 1,
                            chance: 1.0,
                        }],
                        time: 50,
                        heat: basin::HeatReq::None,
                        fluids: Vec::new(),
                        fluid_results: Vec::new(),
                    };
                    let ferment_one = basin::Recipe {
                        id: "mymod:ferment/one".into(),
                        ingredients: vec![vec![SUGAR.into()]],
                        results: vec![Output {
                            item: IRON.into(),
                            count: 1,
                            chance: 1.0,
                        }],
                        time: 100,
                        heat: basin::HeatReq::Heated,
                        fluids: vec![(Ingredient::Fluid(Fluid::Water), 250)],
                        fluid_results: vec![(Fluid::Honey, 100)],
                    };
                    let ferment_two = basin::Recipe {
                        id: "mymod:ferment/two".into(),
                        ingredients: vec![vec![SUGAR.into()], vec![MOLD.into()]],
                        results: vec![Output {
                            item: PLATE.into(),
                            count: 1,
                            chance: 1.0,
                        }],
                        time: 200,
                        heat: basin::HeatReq::Heated,
                        fluids: Vec::new(),
                        fluid_results: Vec::new(),
                    };
                    install_recipes(
                        Vec::new(),
                        Vec::new(),
                        HashMap::from([(
                            "mymod:fermenting".into(),
                            vec![ferment_zero, ferment_one, ferment_two],
                        )]),
                    );

                    // Empty basin matches nothing (even a 0-ingredient recipe).
                    assert_eq!(
                        api_matching_recipes(
                            &mut *s.level().host,
                            level,
                            BASIN_POS,
                            &["mymod:fermenting"],
                        ),
                        Some(Vec::new())
                    );

                    // Add sugar, mold, and water: two-ingredient ferment_two sorts before
                    // one-ingredient ferment_one, and zero-ingredient ferment_zero is last.
                    let sugar = s.stack(SUGAR, 1);
                    let mold = s.stack(MOLD, 1);
                    s.put_slot(BASIN_POS, 0, Some(sugar));
                    s.put_slot(BASIN_POS, 1, Some(mold));
                    with_world(|w| {
                        w.set_basin_fluids(
                            0,
                            BASIN_POS,
                            basin::Tanks {
                                input: [Some((Fluid::Water, 500)), None],
                                output: [None, None],
                            },
                        );
                    });

                    // Press does NOT accept `mymod:fermenting` because `compacting` has none.
                    setup_press(&mut s);
                    press_on_basin(&mut s.level(), PRESS_POS);
                    assert_eq!(
                        with_world(|w| w.dims[0].presses[&PRESS_POS].running),
                        Some(false)
                    );

                    let matched = api_matching_recipes(
                        &mut *s.level().host,
                        level,
                        BASIN_POS,
                        &["mymod:fermenting"],
                    )
                    .unwrap();
                    let ids: Vec<&str> = matched.iter().map(|r| r.id.as_str()).collect();
                    assert_eq!(
                        ids,
                        vec![
                            "mymod:ferment/two",
                            "mymod:ferment/one",
                            "mymod:ferment/zero"
                        ]
                    );

                    // Filtering for IRON leaves only ferment_one.
                    with_world(|w| {
                        w.dims[0]
                            .chute_filters
                            .insert(BASIN_POS, Filter::item(IRON));
                    });
                    assert_eq!(
                        api_recipe_matches(
                            &mut *s.level().host,
                            level,
                            BASIN_POS,
                            "mymod:fermenting",
                            "mymod:ferment/two",
                        ),
                        Some(false)
                    );
                    assert_eq!(
                        api_recipe_matches(
                            &mut *s.level().host,
                            level,
                            BASIN_POS,
                            "mymod:fermenting",
                            "mymod:ferment/one",
                        ),
                        Some(true)
                    );

                    // Point spout sideways onto a belt and apply `mymod:ferment/one`.
                    let belt_start = [3, 63, 0];
                    s.held_notices = Some(Vec::new());
                    let belt = s.state(BELT);
                    let belt_mid = s.state(BELT_MIDDLE);
                    let belt_end = s.state(BELT_END);
                    assert!(s.level().set_state(belt_start, belt, update_all()));
                    assert!(s.level().set_state([3, 63, 1], belt_mid, update_all()));
                    assert!(s.level().set_state([3, 63, 2], belt_end, update_all()));
                    s.release_notices();
                    crate::glue::logistics::Logistics.level_tick(&mut s.level());
                    crate::glue::logistics::Logistics.level_tick(&mut s.level());
                    setup_basin(&mut s, BASIN_EAST);
                    let sugar = s.stack(SUGAR, 1);
                    s.put_slot(BASIN_POS, 0, Some(sugar));

                    assert_eq!(
                        api_apply_recipe(
                            &mut *s.level().host,
                            level,
                            BASIN_POS,
                            "mymod:fermenting",
                            "mymod:ferment/one",
                        ),
                        Some(true)
                    );
                    assert_eq!(s.level().slot(BASIN_POS, 0), None);
                    assert_eq!(
                        basin_tanks(0, BASIN_POS),
                        basin::Tanks {
                            input: [Some((Fluid::Water, 250)), None],
                            output: [Some((Fluid::Honey, 100)), None],
                        }
                    );
                    // Item output went into the spout buffer (`can_continue` false) until the
                    // basin's turn clears it onto the belt.
                    assert_eq!(
                        api_can_continue(&*s.level().host, level, BASIN_POS),
                        Some(false)
                    );
                    assert!(with_world(|w| w.dims[0].basin_contents.contains(&BASIN_POS)).unwrap());
                    super::super::spoutput::turn(&mut s.level(), BASIN_POS);
                    assert_eq!(
                        api_can_continue(&*s.level().host, level, BASIN_POS),
                        Some(true)
                    );
                    crate::glue::logistics::Logistics.level_tick(&mut s.level());
                    let belt_items =
                        with_world(|w| w.dims[0].belts[&belt_start].items.clone()).unwrap();
                    assert_eq!(belt_items.items.len(), 1);
                    assert_eq!(belt_items.items[0].item, IRON);

                    // Re-entrancy inside `with_world` returns false / None cleanly.
                    with_world(|_| {
                        assert!(!api_is_basin(&*s.level().host, level, BASIN_POS));
                        assert_eq!(api_can_continue(&*s.level().host, level, BASIN_POS), None);
                        assert_eq!(api_heat_level(&*s.level().host, level, BASIN_POS), None);
                        assert_eq!(
                            api_matching_recipes(
                                &mut *s.level().host,
                                level,
                                BASIN_POS,
                                &["mymod:fermenting"],
                            ),
                            None
                        );
                        assert_eq!(
                            api_recipe_matches(
                                &mut *s.level().host,
                                level,
                                BASIN_POS,
                                "mymod:fermenting",
                                "mymod:ferment/one",
                            ),
                            None
                        );
                        assert_eq!(
                            api_apply_recipe(
                                &mut *s.level().host,
                                level,
                                BASIN_POS,
                                "mymod:fermenting",
                                "mymod:ferment/one",
                            ),
                            None
                        );
                    });

                    recipes::clear();
                });
            },
        );
    }

    #[test]
    fn api_registration_and_reentrant_queries_behave_safely() {
        use crate::api::basin::{
            apply_recipe, can_continue, heat_level, is_basin, matching_recipes, recipe_matches,
            register_press_recipe_type, register_recipe_type,
        };
        use crate::glue::trains::test_server::BASIN;
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::api_registration_and_reentrant_queries_behave_safely",
            || {
                clear_addon_basin_types_for_test();
                let (mut server, world) = TestServer::with_extra_states(&[], &[], |registrar| {
                    register_recipe_type(registrar, "apitest:fermenting").unwrap();
                    assert!(
                        recipes::addon_basin_types()
                            .iter()
                            .any(|t| t.id == "apitest:fermenting" && !t.press)
                    );
                    register_press_recipe_type(registrar, "apitest:fermenting").unwrap();
                    assert!(
                        recipes::addon_basin_types()
                            .iter()
                            .any(|t| t.id == "apitest:fermenting" && t.press)
                    );
                    register_recipe_type(registrar, "apitest:fermenting").unwrap();
                    assert!(
                        recipes::addon_basin_types()
                            .iter()
                            .any(|t| t.id == "apitest:fermenting" && t.press)
                    );
                });
                with_test_world(world, || {
                    let pos = [0, 64, 0];
                    server.place(pos, BASIN);
                    let lv = server.level();
                    let level = lv.level;
                    assert!(is_basin(&*lv.host, level, pos));
                    with_world(|_| {
                        assert!(!is_basin(&*lv.host, level, pos));
                        assert_eq!(can_continue(&*lv.host, level, pos), None);
                        assert_eq!(heat_level(&*lv.host, level, pos), None);
                        assert_eq!(
                            matching_recipes(&mut *lv.host, level, pos, &["create:compacting"]),
                            None
                        );
                        assert_eq!(
                            recipe_matches(
                                &mut *lv.host,
                                level,
                                pos,
                                "create:compacting",
                                "create:missing",
                            ),
                            None
                        );
                        assert_eq!(
                            apply_recipe(
                                &mut *lv.host,
                                level,
                                pos,
                                "create:compacting",
                                "create:missing",
                            ),
                            None
                        );
                    });
                });
                clear_addon_basin_types_for_test();
            },
        );
    }

    #[test]
    fn a_refused_slot_write_reports_failure_and_leaves_the_basin_alone() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::a_refused_slot_write_reports_failure_and_leaves_the_basin_alone",
            || {
                let extra = [(BASIN_DOWN, 0), (BURNER_NONE, 0)];
                let (mut s, world) = TestServer::with_create(&extra, &[SUGAR, IRON]);
                with_test_world(world, || {
                    s.whole_transactions = true;
                    note_level(s.level().level, 0);
                    setup_basin(&mut s, BASIN_DOWN);
                    let sugar = s.stack(SUGAR, 1);
                    s.put_slot(BASIN_POS, 0, Some(sugar.clone()));
                    with_world(|w| {
                        w.set_basin_fluids(
                            0,
                            BASIN_POS,
                            basin::Tanks {
                                input: [Some((Fluid::Water, 500)), None],
                                output: [None, None],
                            },
                        );
                    });
                    install_recipes(
                        Vec::new(),
                        Vec::new(),
                        HashMap::from([(
                            "mymod:fermenting".into(),
                            vec![basin::Recipe {
                                id: "mymod:ferment/blocked".into(),
                                ingredients: vec![vec![SUGAR.into()]],
                                results: vec![Output {
                                    item: IRON.into(),
                                    count: 1,
                                    chance: 1.0,
                                }],
                                time: 100,
                                heat: basin::HeatReq::None,
                                fluids: vec![(Ingredient::Fluid(Fluid::Water), 250)],
                                fluid_results: vec![(Fluid::Honey, 100)],
                            }],
                        )]),
                    );
                    let level = s.level().level;
                    with_world(|w| w.dims[0].basin_contents.remove(&BASIN_POS));
                    // The recipe applies in memory, but its slots cannot be written: the call
                    // reports failure and nothing of the basin changed.
                    s.refuse_slots.insert(BASIN_POS);
                    assert_eq!(
                        api_apply_recipe(
                            &mut *s.level().host,
                            level,
                            BASIN_POS,
                            "mymod:fermenting",
                            "mymod:ferment/blocked",
                        ),
                        Some(false)
                    );
                    assert_eq!(s.level().slot(BASIN_POS, 0), Some(sugar));
                    assert_eq!(
                        basin_tanks(0, BASIN_POS).input[0],
                        Some((Fluid::Water, 500))
                    );
                    assert!(
                        !with_world(|w| w.dims[0].basin_contents.contains(&BASIN_POS)).unwrap()
                    );
                    recipes::clear();
                });
            },
        );
    }

    #[test]
    fn a_square_crafting_recipe_with_more_ingredients_wins_over_compacting() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::a_square_crafting_recipe_with_more_ingredients_wins_over_compacting",
            || {
                const COPPER: &str = "minecraft:copper_ingot";
                const COPPER_BLOCK: &str = "minecraft:copper_block";
                const DIAMOND: &str = "minecraft:diamond";
                let extra = [(PRESS, 0), (BASIN_DOWN, 0)];
                let (mut s, world) =
                    TestServer::with_create(&extra, &[COPPER, COPPER_BLOCK, DIAMOND]);
                with_test_world(world, || {
                    s.whole_transactions = true;
                    note_level(s.level().level, 0);
                    setup_basin(&mut s, BASIN_DOWN);
                    setup_press(&mut s);
                    seed_compressed(&[COPPER]);
                    install_recipes(
                        Vec::new(),
                        vec![basin::Recipe {
                            id: "pack:compacting/copper".into(),
                            ingredients: vec![vec![COPPER.into()]],
                            results: vec![Output {
                                item: DIAMOND.into(),
                                count: 1,
                                chance: 1.0,
                            }],
                            time: 0,
                            heat: basin::HeatReq::None,
                            fluids: Vec::new(),
                            fluid_results: Vec::new(),
                        }],
                        HashMap::new(),
                    );
                    // The press's `canCompress` answer for nine of one item: the 3×3 crafting
                    // recipe the fake level cannot look up.
                    let square = basin::Recipe {
                        id: "crafting:copper_ingot:3".into(),
                        ingredients: vec![vec![COPPER.into()]; 9],
                        results: vec![Output {
                            item: COPPER_BLOCK.into(),
                            count: 1,
                            chance: 1.0,
                        }],
                        time: 0,
                        heat: basin::HeatReq::None,
                        fluids: Vec::new(),
                        fluid_results: Vec::new(),
                    };
                    COMPRESSED.with_borrow_mut(|c| c.insert(COPPER.into(), vec![square]));
                    s.put_slot(BASIN_POS, 0, Some(s.stack(COPPER, 9)));

                    press_on_basin(&mut s.level(), PRESS_POS);
                    assert_eq!(
                        with_world(|w| w.dims[0].presses[&PRESS_POS].operator.recipe).flatten(),
                        Some(CRAFTED),
                        "the nine-ingredient square recipe beats the one-ingredient compacting one"
                    );
                    compact_in_basin(&mut s.level(), PRESS_POS);
                    assert_eq!(s.level().slot(BASIN_POS, 0), None);
                    let out = s.level().slot(BASIN_POS, 9).unwrap();
                    assert_eq!(stacks::id(&s, &out), COPPER_BLOCK);
                    assert_eq!(out.count(), 1);
                    recipes::clear();
                });
            },
        );
    }

    #[test]
    fn a_recipe_takes_one_of_a_named_stack_and_leaves_the_rest_named() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::a_recipe_takes_one_of_a_named_stack_and_leaves_the_rest_named",
            || {
                let (mut s, world) = TestServer::with_create(&[(BASIN_DOWN, 0)], &[SUGAR, IRON]);
                with_test_world(world, || {
                    s.whole_transactions = true;
                    note_level(s.level().level, 0);
                    setup_basin(&mut s, BASIN_DOWN);
                    install_recipes(Vec::new(), Vec::new(), HashMap::new());
                    let recipe = basin::Recipe {
                        id: "test:mixing/iron".into(),
                        ingredients: vec![vec![SUGAR.into()]],
                        results: vec![Output {
                            item: IRON.into(),
                            count: 1,
                            chance: 1.0,
                        }],
                        time: 0,
                        heat: basin::HeatReq::None,
                        fluids: Vec::new(),
                        fluid_results: Vec::new(),
                    };
                    let named = |s: &TestServer, id: &str, n: u32| {
                        let mut stack = s.stack(id, n);
                        let name = ("minecraft:custom_name".into(), Tag::String("Mine".into()));
                        stack.set_components(Compound::from([name])).unwrap();
                        stack
                    };
                    let (sugar, iron) = (named(&s, SUGAR, 3), named(&s, IRON, 2));
                    let out = basin::OUTPUTS.start;
                    s.put_slot(BASIN_POS, 0, Some(sugar));
                    s.put_slot(BASIN_POS, out, Some(iron.clone()));
                    let mut level = s.level();
                    let done = apply_loaded_recipe(&mut level, PRESS_POS, BASIN_POS, None, &recipe);
                    assert_eq!(done, Some(true));
                    let slots = level.slots(BASIN_POS, basin::SLOTS).unwrap();
                    assert_eq!(slots[0], Some(named(&s, SUGAR, 2)));
                    assert_eq!(slots[out], Some(iron));
                    assert_eq!(slots[out + 1], Some(s.stack(IRON, 1)));
                });
            },
        );
    }

    /// `BasinRecipe.apply` rolls once: a real result with nowhere to put it refuses the recipe,
    /// while an empty roll still uses up the ingredients.
    #[test]
    fn a_low_chance_result_with_no_taker_is_refused_and_an_empty_roll_uses_the_inputs() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::a_low_chance_result_with_no_taker_is_refused_and_an_empty_roll_uses_the_inputs",
            || {
                let extra = [(BASIN_EAST, 0)];
                let (mut s, world) = TestServer::with_create(&extra, &[SUGAR, IRON]);
                with_test_world(world, || {
                    s.whole_transactions = true;
                    note_level(s.level().level, 0);
                    setup_basin(&mut s, BASIN_EAST);
                    install_recipes(Vec::new(), Vec::new(), HashMap::new());
                    let recipe = basin::Recipe {
                        id: "mymod:mixing/rare".into(),
                        ingredients: vec![vec![SUGAR.into()]],
                        results: vec![Output {
                            item: IRON.into(),
                            count: 1,
                            chance: 0.27,
                        }],
                        time: 0,
                        heat: basin::HeatReq::None,
                        fluids: Vec::new(),
                        fluid_results: Vec::new(),
                    };
                    // `seed_at`'s first roll at tick 2 is 0.486: no result, so the ingredient is
                    // used up all the same.
                    s.put_slot(BASIN_POS, 0, Some(s.stack(SUGAR, 1)));
                    s.game_time = 2;
                    assert!(
                        apply_loaded_recipe(&mut s.level(), PRESS_POS, BASIN_POS, None, &recipe)
                            .unwrap()
                    );
                    assert_eq!(s.level().slot(BASIN_POS, 0), None);
                    // At tick 8 the first roll is 0.132: a real iron ingot, and nothing below the
                    // spout to take it, so the recipe is refused and the sugar stays.
                    s.put_slot(BASIN_POS, 0, Some(s.stack(SUGAR, 1)));
                    s.game_time = 8;
                    assert!(
                        !apply_loaded_recipe(&mut s.level(), PRESS_POS, BASIN_POS, None, &recipe)
                            .unwrap()
                    );
                    assert_eq!(s.level().slot(BASIN_POS, 0).map(|x| x.count()), Some(1));
                    assert!(super::super::spoutput::can_continue(&s.level(), BASIN_POS));
                    recipes::clear();
                });
            },
        );
    }

    /// The mixer checks the roll it applies too: with a real result and nothing below the side
    /// spout, the sugar stays; an empty roll uses it up.
    #[test]
    fn a_mixer_refuses_a_real_result_with_no_taker_and_an_empty_roll_uses_the_inputs() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::a_mixer_refuses_a_real_result_with_no_taker_and_an_empty_roll_uses_the_inputs",
            || {
                const MIXER: &str = "create:mechanical_mixer";
                const MIXER_POS: [i32; 3] = [2, 66, 1];
                let extra = [(MIXER, 0), (BASIN_EAST, 1)];
                let (mut s, world) = TestServer::with_create(&extra, &[SUGAR, IRON]);
                with_test_world(world, || {
                    s.whole_transactions = true;
                    note_level(s.level().level, 0);
                    setup_basin(&mut s, BASIN_EAST);
                    let state = s.state(MIXER);
                    assert!(s.level().set_state(MIXER_POS, state, update_all()));
                    // A mixer needs the medium speed: let its own cog generate 32 rpm.
                    with_world(|w| {
                        w.dims[0].kinetics.set(
                            MIXER_POS,
                            create_engine::kinetics::Part {
                                generated: 32.0,
                                ..create_engine::kinetics::Part::cog(
                                    create_engine::kinetics::Axis::Y,
                                    false,
                                )
                            },
                        );
                        w.dims[0].kinetics.solve(&mut Vec::new());
                    });
                    assert!(s.level().speed(MIXER_POS).abs() >= 30.0);
                    install_recipes(
                        vec![basin::Recipe {
                            id: "mymod:mixing/rare".into(),
                            ingredients: vec![vec![SUGAR.into()]],
                            results: vec![Output {
                                item: IRON.into(),
                                count: 1,
                                chance: 0.27,
                            }],
                            time: 0,
                            heat: basin::HeatReq::None,
                            fluids: Vec::new(),
                            fluid_results: Vec::new(),
                        }],
                        Vec::new(),
                        HashMap::new(),
                    );
                    let at_the_bottom = || {
                        with_world(|w| {
                            w.dims[0].mixers.insert(
                                MIXER_POS,
                                basin::Mixer {
                                    operator: create_engine::basin_operator::Operator {
                                        recipe: Some(0),
                                        ..Default::default()
                                    },
                                    running: true,
                                    running_ticks: 20,
                                    processing_ticks: 1,
                                },
                            )
                        });
                    };
                    // Tick 8's first roll is 0.132: a real iron ingot with nowhere to go, so
                    // nothing is taken.
                    s.put_slot(BASIN_POS, 0, Some(s.stack(SUGAR, 1)));
                    s.game_time = 8;
                    at_the_bottom();
                    mixer_turn(&mut s.level(), MIXER_POS);
                    assert_eq!(s.level().slot(BASIN_POS, 0).map(|x| x.count()), Some(1));
                    assert!(super::super::spoutput::can_continue(&s.level(), BASIN_POS));
                    // Tick 2's first roll is 0.486: no result, the sugar is used up.
                    s.game_time = 2;
                    at_the_bottom();
                    mixer_turn(&mut s.level(), MIXER_POS);
                    assert_eq!(s.level().slot(BASIN_POS, 0), None);
                    recipes::clear();
                });
            },
        );
    }

    #[test]
    fn a_belt_press_finishes_its_cycle_across_reload() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::a_belt_press_finishes_its_cycle_across_reload",
            || {
                use super::super::press::press_on_belt;
                let (mut s, world) = TestServer::with_create(&[(PRESS, 0)], &[IRON, IRON_SHEET]);
                with_test_world(world, || {
                    setup_press(&mut s);
                    set_pressing(&mut s);
                    let processing = crate::glue::processing::Processing;
                    processing.tags_updated(&s);

                    let mut item = Item::new(IRON, 1, 0, false);
                    assert_eq!(
                        press_on_belt(&mut s.level(), BASIN_POS, &mut item, false),
                        Some(Process::Hold)
                    );
                    for _ in 0..5 {
                        step_press(&mut s);
                    }
                    let before = with_world(|w| w.dims[0].presses[&PRESS_POS]).unwrap();
                    assert!(before.running && before.ticks > 0);
                    processing.tags_updated(&s);
                    let after = with_world(|w| w.dims[0].presses[&PRESS_POS]).unwrap();
                    assert_eq!(
                        (after.running, after.ticks, after.mode),
                        (true, before.ticks, Mode::Belt)
                    );

                    let mut sheet = None;
                    for _ in 0..=create_engine::press::CYCLE + 2 {
                        if sheet.is_none() {
                            match press_on_belt(&mut s.level(), BASIN_POS, &mut item, true) {
                                Some(Process::Hold) => {}
                                Some(Process::Convert { held, mut outputs }) => {
                                    assert!(held.is_empty());
                                    assert_eq!(outputs.len(), 1);
                                    sheet = outputs.pop();
                                }
                                other => panic!("the press abandoned the held ingot: {other:?}"),
                            }
                        }
                        step_press(&mut s);
                    }
                    let sheet = sheet.unwrap();
                    assert_eq!((sheet.item.as_str(), sheet.count), (IRON_SHEET, 1));
                    assert!(with_world(|w| w.dims[0].presses[&PRESS_POS].finished).unwrap());
                    recipes::clear();
                });
            },
        );
    }

    /// `MillstoneBlockEntity.spawnParticles` on a client: its clients are told the input it mills
    /// while its outputs have room, and nothing once it holds none.
    #[test]
    fn a_millstone_tells_its_clients_what_it_mills() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::a_millstone_tells_its_clients_what_it_mills",
            || {
                use super::super::millstone::{MILL_KEY, millstone_turn};
                const MILL: &str = "create:millstone";
                const UP: &str = "create:creative_motor[facing=up]";
                const WHEAT: &str = "minecraft:wheat";
                const FLOUR: &str = "create:wheat_flour";
                let mill = [2, 66, 1];
                let (mut s, world) =
                    TestServer::with_create(&[(MILL, 0), (UP, 1)], &[WHEAT, FLOUR]);
                with_test_world(world, || {
                    crate::glue::ensure_column(&mut *s.level().host, "minecraft:overworld", [0, 0]);
                    for (pos, name) in [([2, 65, 1], UP), (mill, MILL)] {
                        let state = s.state(name);
                        assert!(s.level().set_state(pos, state, update_all()));
                    }
                    s.container(mill, MILL, 10);
                    let kind = crate::glue::kinetics::kind().unwrap();
                    s.with_entity(mill, MILL, kind, Compound::new());
                    crate::glue::kinetics::Kinetics.level_tick(&mut s.level());
                    with_world(|w| {
                        let mut turns = w.block_entity_ticks(0, 0);
                        while turns.next(w).is_some() {}
                        w.dims[0].millstones.entry(mill).or_default();
                    })
                    .unwrap();
                    crate::glue::kinetics::Solve.level_tick(&mut s.level());
                    assert_ne!(s.level().speed(mill), 0.0, "the motor turns the millstone");
                    s.set_recipes(
                        "create:milling",
                        &[(
                            "create:milling/wheat",
                            json!({"ingredients": [{"item": WHEAT}], "results": [{"id": FLOUR}], "processing_time": 150}),
                        )],
                    );
                    crate::glue::processing::Processing.tags_updated(&s);
                    let shown = |s: &TestServer| {
                        s.entity_data
                            .get(&mill)
                            .and_then(|d| d.get(&MILL_KEY.into()).cloned())
                    };
                    let wheat = s.stack(WHEAT, 4);
                    s.put_slot(mill, 0, Some(wheat));
                    millstone_turn(&mut s.level(), mill);
                    assert_eq!(shown(&s), Some(Tag::String(WHEAT.into())));
                    // Its whole stack where it has components.
                    let mut dyed = s.stack(WHEAT, 4);
                    let tint =
                        Compound::from([("minecraft:dyed_color".into(), Tag::Int(0xFF_0000))]);
                    dyed.set_components(tint).unwrap();
                    let name = stack_names::key_of(&s, &dyed);
                    assert!(name.contains('#'));
                    s.put_slot(mill, 0, Some(dyed));
                    millstone_turn(&mut s.level(), mill);
                    assert_eq!(shown(&s), Some(Tag::String(name.as_str().into())));
                    s.put_slot(mill, 0, None);
                    millstone_turn(&mut s.level(), mill);
                    assert_eq!(shown(&s), None);
                    recipes::clear();
                });
            },
        );
    }

    /// `PressingBehaviour`'s `ParticleItems`: the players who see a belt press are told what it
    /// pressed.
    #[test]
    fn a_belt_press_tells_who_sees_it_what_it_pressed() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::a_belt_press_tells_who_sees_it_what_it_pressed",
            || {
                use super::super::press::press_on_belt;
                use create_engine::machine_fx::{CHANNEL, Told, decode};
                let (mut s, world) = TestServer::with_create(&[(PRESS, 0)], &[IRON, IRON_SHEET]);
                with_test_world(world, || {
                    setup_press(&mut s);
                    set_pressing(&mut s);
                    crate::glue::processing::Processing.tags_updated(&s);
                    s.join(1);
                    s.online.push(1);
                    // Another in the level, the machine out of their view.
                    s.join(2);
                    s.online.push(2);
                    s.views.insert(2, vec![[9, 9]]);
                    let mut item = Item::new(IRON, 1, 0, false);
                    press_on_belt(&mut s.level(), BASIN_POS, &mut item, false);
                    let mut done = false;
                    for _ in 0..=create_engine::press::CYCLE + 2 {
                        if !done {
                            done = matches!(
                                press_on_belt(&mut s.level(), BASIN_POS, &mut item, true),
                                Some(Process::Convert { .. })
                            );
                        }
                        step_press(&mut s);
                    }
                    assert!(done, "the press pressed the ingot");
                    let told: Vec<_> = s
                        .sent
                        .iter()
                        .filter(|(_, ch, _)| ch == CHANNEL)
                        .map(|(to, _, data)| (*to, decode(data)))
                        .collect();
                    let press = Told::Press {
                        pos: PRESS_POS,
                        mode: Mode::Belt,
                        items: vec![IRON.to_owned()],
                    };
                    assert_eq!(told, [(1, Some(press))]);
                    recipes::clear();
                });
            },
        );
    }

    /// `BlazeBurnerBlockEntity.tryUpdateFuel` bursts on the client of the player who clicked.
    #[test]
    fn a_fuelled_burner_bursts_for_the_player_who_clicked() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::a_fuelled_burner_bursts_for_the_player_who_clicked",
            || {
                use create_engine::machine_fx::{CHANNEL, Told, decode};
                const BURNER: &str = "create:blaze_burner[blaze=smouldering,facing=north]";
                const COAL: &str = "minecraft:coal";
                let (mut s, world) = TestServer::with_create(&[(BURNER, 0)], &[COAL]);
                with_test_world(world, || {
                    let pos = [2, 64, 1];
                    s.place(pos, BURNER);
                    with_world(|w| {
                        w.dims[0].burners.entry(pos).or_default();
                    });
                    for uuid in [1, 2] {
                        s.join(uuid);
                        s.online.push(uuid);
                    }
                    s.set_game_mode(1, crate::platform::GameMode::Creative);
                    let coal = s.stack(COAL, 8);
                    let player = crate::platform::prelude::PlayersHost::player(&s, 1).unwrap();
                    let hand = crate::platform::Hand::Main;
                    assert!(use_burner(&mut s.level(), pos, player, hand, Some(&coal)));
                    let told: Vec<_> = s
                        .sent
                        .iter()
                        .filter(|(_, ch, _)| ch == CHANNEL)
                        .map(|(to, _, data)| (*to, decode(data)))
                        .collect();
                    assert_eq!(told, [(1, Some(Told::Burst { pos, soul: false }))]);
                });
            },
        );
    }

    #[test]
    fn a_data_reload_forgets_press_and_mixer_recipe_indices() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::a_data_reload_forgets_press_and_mixer_recipe_indices",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                with_test_world(world, || {
                    let mixer_pos = [0, 66, 0];
                    let press_pos = [4, 66, 0];
                    let world_press_pos = [8, 66, 0];
                    let mut look = create_engine::basin_operator::Deferral::default();
                    look.schedule();
                    with_world(|w| {
                        w.dims[0].mixers.insert(
                            mixer_pos,
                            basin::Mixer {
                                operator: create_engine::basin_operator::Operator {
                                    recipe: Some(7),
                                    checker: look,
                                    removed: false,
                                },
                                running: true,
                                running_ticks: 25,
                                processing_ticks: 5,
                            },
                        );
                        w.dims[0].presses.insert(
                            press_pos,
                            create_engine::press::Press {
                                operator: create_engine::basin_operator::Operator {
                                    recipe: Some(3),
                                    checker: look,
                                    removed: false,
                                },
                                running: true,
                                ticks: 100,
                                mode: Mode::Basin,
                                finished: false,
                            },
                        );
                        w.dims[0].presses.insert(
                            world_press_pos,
                            create_engine::press::Press {
                                running: true,
                                ticks: 100,
                                mode: Mode::World,
                                ..Default::default()
                            },
                        );
                    });
                    COMPRESSED.with_borrow_mut(|c| {
                        c.insert("minecraft:iron_ingot".into(), Vec::new());
                    });
                    PRESS_CRAFTED.with_borrow_mut(|m| {
                        m.insert(
                            (0, press_pos),
                            basin::Recipe {
                                id: "test:crafted".into(),
                                ingredients: Vec::new(),
                                results: Vec::new(),
                                time: 0,
                                heat: Default::default(),
                                fluids: Vec::new(),
                                fluid_results: Vec::new(),
                            },
                        );
                    });

                    recipes_changed();

                    with_world(|w| {
                        let m = w.dims[0].mixers[&mixer_pos];
                        assert_eq!(m.operator.recipe, None);
                        assert!(m.operator.checker.pending());
                        assert!(!m.running);
                        assert_eq!(m.running_ticks, 40);
                        let p = w.dims[0].presses[&press_pos];
                        assert_eq!(p.operator.recipe, None);
                        assert!(p.operator.checker.pending());
                        assert!(!p.running);
                        assert_eq!(p.ticks, 0);
                        let world_press = w.dims[0].presses[&world_press_pos];
                        assert_eq!((world_press.running, world_press.ticks), (true, 100));
                        assert_eq!(w.dims[0].press_changes, vec![press_pos]);
                    });
                    s.join(1);
                    s.online.push(1);
                    super::super::press::tick_presses(&mut s.level());
                    let (_, _, packet) = s
                        .sent
                        .iter()
                        .find(|(_, channel, _)| channel == create_engine::press::CHANNEL)
                        .unwrap();
                    let reset = create_engine::press::decode(packet);
                    assert_eq!(reset.len(), 1);
                    assert_eq!(
                        (reset[0].0, reset[0].1.running, reset[0].1.ticks),
                        (press_pos, false, 0)
                    );
                    assert!(COMPRESSED.with_borrow(HashMap::is_empty));
                    assert!(PRESS_CRAFTED.with_borrow(HashMap::is_empty));
                });
            },
        );
    }

    /// The molding recipe with a field of the addon's own beside Create's.
    fn molding_json() -> crate::platform::serde_json::Value {
        json!({
            "ingredients": [{"item": IRON}, {"item": MOLD}],
            "results": [{"id": PLATE}],
            "mold": "createdieselgenerators:bar_mold",
        })
    }

    /// A turning press over an empty basin, with `createdieselgenerators:compression_molding`
    /// registered for the press and its one recipe published through the reload (`publish`).
    fn with_molding(f: impl FnOnce(&mut TestServer)) {
        clear_addon_basin_types_for_test();
        let extra = [
            (PRESS, 0),
            (BASIN_DOWN, 0),
            (BASIN_EAST, 1),
            (BURNER_NONE, 0),
        ];
        let items = [IRON, IRON_BLOCK, IRON_SHEET, MOLD, PLATE, SUGAR];
        let (mut s, world) = TestServer::with_create_and_addon(
            &extra,
            &items,
            Some(crate::platform::ModEntry::new(
                "createdieselgenerators",
                Box::new(MoldingAddon),
            )),
        );
        with_test_world(world, || {
            s.whole_transactions = true;
            let level = s.level().level;
            note_level(level, 0);
            setup_basin(&mut s, BASIN_DOWN);
            setup_press(&mut s);
            set_pressing(&mut s);
            s.set_recipes(MOLDING, &[(MOLDING_RECIPE, molding_json())]);
            crate::glue::processing::Processing.tags_updated(&s);
            seed_compressed(&items);
            f(&mut s);
            recipes::clear();
        });
    }

    /// Whether the molding predicate allows, how often it was asked, and the basin's input count
    /// it read through `contents` the last time.
    static ALLOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static SEEN_INPUTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn molding_predicate(check: &crate::api::basin::RecipeCheck<'_>) -> bool {
        use std::sync::atomic::Ordering;
        ASKED.fetch_add(1, Ordering::SeqCst);
        // The recipe's own type and JSON, wherever it was found.
        assert_eq!(check.recipe.id, MOLDING_RECIPE);
        assert_eq!(check.recipe.recipe_type, MOLDING);
        let raw: crate::platform::serde_json::Value =
            crate::platform::serde_json::from_str(check.raw_json.expect("raw JSON")).unwrap();
        assert_eq!(raw["mold"], "createdieselgenerators:bar_mold");
        assert_eq!(check.pos, BASIN_POS);
        // `contents` takes the predicate's `&dyn ServerHost`.
        let c = crate::api::basin::contents(check.host, check.level, check.pos)
            .expect("contents from inside a predicate");
        SEEN_INPUTS.store(
            c.inputs.iter().map(|s| s.count() as usize).sum(),
            Ordering::SeqCst,
        );
        ALLOW.load(Ordering::SeqCst)
    }

    fn asked() -> usize {
        ASKED.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn allow(yes: bool) {
        ALLOW.store(yes, std::sync::atomic::Ordering::SeqCst);
    }

    fn put_molding_inputs(s: &mut TestServer, n: u32) {
        let iron = s.stack(IRON, n);
        let mold = s.stack(MOLD, n);
        s.put_slot(BASIN_POS, 0, Some(iron));
        s.put_slot(BASIN_POS, 1, Some(mold));
    }

    fn plates(s: &mut TestServer) -> u32 {
        s.level()
            .slot(BASIN_POS, 9)
            .filter(|out| stacks::id(&*s, out) == PLATE)
            .map_or(0, |out| out.count())
    }

    fn press_running() -> bool {
        with_world(|w| w.dims[0].presses[&PRESS_POS].running).unwrap()
    }

    #[test]
    fn publish_keeps_each_loaded_addon_recipes_json_under_its_own_type() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::publish_keeps_each_loaded_addon_recipes_json_under_its_own_type",
            || {
                with_molding(|s| {
                    use crate::api::basin::recipe_json;
                    let raw = recipe_json(MOLDING, MOLDING_RECIPE).expect("published JSON");
                    let raw: crate::platform::serde_json::Value =
                        crate::platform::serde_json::from_str(&raw).unwrap();
                    assert_eq!(raw, molding_json());
                    assert_eq!(
                        recipes::with(|r| r.addon_basin[MOLDING_RECIPE].recipe_type.clone()),
                        Some(MOLDING.to_owned())
                    );
                    // In the press's book too, but its JSON is its own type's.
                    assert!(
                        recipes::with(|r| r.compacting.iter().any(|c| c.id == MOLDING_RECIPE))
                            .unwrap()
                    );
                    assert_eq!(recipe_json("create:compacting", MOLDING_RECIPE), None);
                    assert_eq!(recipe_json(MOLDING, "createdieselgenerators:missing"), None);

                    // A file the reload can't read as a basin recipe keeps no JSON; another one
                    // still does.
                    let broken = "createdieselgenerators:compression_molding/broken";
                    s.set_recipes(
                        MOLDING,
                        &[
                            (MOLDING_RECIPE, molding_json()),
                            (broken, json!({"ingredients": [{"item": IRON}]})),
                        ],
                    );
                    crate::glue::processing::Processing.tags_updated(&*s);
                    assert!(recipe_json(MOLDING, MOLDING_RECIPE).is_some());
                    assert_eq!(recipe_json(MOLDING, broken), None);

                    // Gone after a reload without it.
                    s.set_recipes(MOLDING, &[]);
                    crate::glue::processing::Processing.tags_updated(&*s);
                    assert_eq!(recipe_json(MOLDING, MOLDING_RECIPE), None);
                    assert!(recipes::with(|r| r.addon_basin.is_empty()).unwrap());
                });
            },
        );
    }

    #[test]
    fn the_press_asks_an_addon_press_types_predicate_last() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::the_press_asks_an_addon_press_types_predicate_last",
            || {
                crate::api::basin::register_recipe_predicate(MOLDING, molding_predicate).unwrap();
                with_molding(|s| {
                    // Iron alone: no recipe fits, so the predicate is not asked.
                    s.put_slot(BASIN_POS, 0, Some(s.stack(IRON, 1)));
                    with_world(|w| w.dims[0].notify_basin_contents(BASIN_POS));
                    for _ in 0..4 {
                        step_press(s);
                    }
                    assert_eq!(asked(), 0, "asked only for a recipe that could run");
                    assert!(!press_running());
                    // Facing sideways with nothing to take the plate: not asked either.
                    setup_basin(s, BASIN_EAST);
                    put_molding_inputs(s, 1);
                    with_world(|w| w.dims[0].notify_basin_contents(BASIN_POS));
                    for _ in 0..4 {
                        step_press(s);
                    }
                    assert_eq!(asked(), 0, "asked only once the spout has a taker");
                    assert!(!press_running());
                    setup_basin(s, BASIN_DOWN);

                    // Denied: the press does not start, and the basin keeps its inputs.
                    allow(false);
                    put_molding_inputs(s, 1);
                    with_world(|w| w.dims[0].notify_basin_contents(BASIN_POS));
                    for _ in 0..4 {
                        step_press(s);
                    }
                    assert!(asked() > 0, "the press's search asks the predicate");
                    assert_eq!(SEEN_INPUTS.load(std::sync::atomic::Ordering::SeqCst), 2);
                    assert!(!press_running());
                    assert_eq!(plates(s), 0);

                    // Allowed: it starts with the molding recipe...
                    allow(true);
                    with_world(|w| w.dims[0].notify_basin_contents(BASIN_POS));
                    step_press(s);
                    let started = with_world(|w| w.dims[0].presses[&PRESS_POS]).unwrap();
                    assert_eq!((started.running, started.mode), (true, Mode::Basin));
                    // ...but denied again before the head is down, nothing is pressed at the
                    // bottom and the press does not run again.
                    allow(false);
                    let before = asked();
                    for _ in 0..260 {
                        step_press(s);
                        if !press_running() {
                            break;
                        }
                    }
                    assert!(asked() > before, "asked when it applies at the bottom");
                    assert!(!press_running());
                    assert_eq!(plates(s), 0);
                    assert_eq!(s.level().slot(BASIN_POS, 0).map(|i| i.count()), Some(1));
                    assert_eq!(s.level().slot(BASIN_POS, 1).map(|i| i.count()), Some(1));

                    // Allowed throughout: two molds make two plates, the second cycle a restart.
                    allow(true);
                    put_molding_inputs(s, 2);
                    with_world(|w| w.dims[0].notify_basin_contents(BASIN_POS));
                    for _ in 0..400 {
                        step_press(s);
                        if s.level().slot(BASIN_POS, 0).is_none() && !press_running() {
                            break;
                        }
                    }
                    assert_eq!(plates(s), 2);

                    // Denied once the first plate is out: no second one.
                    s.put_slot(BASIN_POS, 9, None);
                    put_molding_inputs(s, 2);
                    with_world(|w| w.dims[0].notify_basin_contents(BASIN_POS));
                    for _ in 0..400 {
                        step_press(s);
                        if plates(s) == 1 {
                            allow(false);
                        }
                        if plates(s) >= 1 && !press_running() {
                            break;
                        }
                    }
                    assert_eq!(plates(s), 1, "the restart check asks the predicate");
                    assert!(!press_running());
                    assert_eq!(s.level().slot(BASIN_POS, 0).map(|i| i.count()), Some(1));
                });
            },
        );
    }

    #[test]
    fn an_addon_press_recipe_asked_for_as_compacting_keeps_its_own_predicate() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::an_addon_press_recipe_asked_for_as_compacting_keeps_its_own_predicate",
            || {
                use crate::api::basin::{
                    RecipeCheck, apply_recipe, matching_recipes, recipe_matches,
                    register_recipe_predicate,
                };
                fn refuse(_: &RecipeCheck<'_>) -> bool {
                    false
                }
                with_molding(|s| {
                    let level = s.level().level;
                    let ids = |m: Option<Vec<crate::api::basin::BasinRecipe>>| -> Vec<String> {
                        m.unwrap().into_iter().map(|r| r.id).collect()
                    };
                    // Missing a mold: the predicate is not asked by any of the three calls.
                    register_recipe_predicate(MOLDING, molding_predicate).unwrap();
                    allow(true);
                    s.put_slot(BASIN_POS, 0, Some(s.stack(IRON, 1)));
                    for kind in ["create:compacting", MOLDING] {
                        assert!(ids(matching_recipes(s, level, BASIN_POS, &[kind])).is_empty());
                        assert_eq!(
                            recipe_matches(s, level, BASIN_POS, kind, MOLDING_RECIPE),
                            Some(false)
                        );
                        assert_eq!(
                            apply_recipe(s, level, BASIN_POS, kind, MOLDING_RECIPE),
                            Some(false)
                        );
                    }
                    assert_eq!(asked(), 0, "asked only once the ingredients fit");

                    // Ingredients there but every output slot full: not asked either.
                    put_molding_inputs(s, 1);
                    for slot in basin::OUTPUTS {
                        s.put_slot(BASIN_POS, slot, Some(s.stack(SUGAR, 64)));
                    }
                    for kind in ["create:compacting", MOLDING] {
                        assert!(ids(matching_recipes(s, level, BASIN_POS, &[kind])).is_empty());
                        assert_eq!(
                            recipe_matches(s, level, BASIN_POS, kind, MOLDING_RECIPE),
                            Some(false)
                        );
                        assert_eq!(
                            apply_recipe(s, level, BASIN_POS, kind, MOLDING_RECIPE),
                            Some(false)
                        );
                    }
                    assert_eq!(asked(), 0, "asked only once the outputs fit");
                    // Facing sideways with nothing to take the plate: not asked either.
                    setup_basin(s, BASIN_EAST);
                    put_molding_inputs(s, 1);
                    for kind in ["create:compacting", MOLDING] {
                        assert!(ids(matching_recipes(s, level, BASIN_POS, &[kind])).is_empty());
                        assert_eq!(
                            recipe_matches(s, level, BASIN_POS, kind, MOLDING_RECIPE),
                            Some(false)
                        );
                        assert_eq!(
                            apply_recipe(s, level, BASIN_POS, kind, MOLDING_RECIPE),
                            Some(false)
                        );
                    }
                    assert_eq!(asked(), 0, "asked only once the spout has a taker");
                    setup_basin(s, BASIN_DOWN);
                    put_molding_inputs(s, 1);

                    for kind in ["create:compacting", MOLDING] {
                        // Denied, by either type.
                        allow(false);
                        let before = asked();
                        assert!(ids(matching_recipes(s, level, BASIN_POS, &[kind])).is_empty());
                        assert_eq!(
                            recipe_matches(s, level, BASIN_POS, kind, MOLDING_RECIPE),
                            Some(false)
                        );
                        assert_eq!(
                            apply_recipe(s, level, BASIN_POS, kind, MOLDING_RECIPE),
                            Some(false)
                        );
                        assert_eq!(asked(), before + 3, "{kind}");
                        assert_eq!(plates(s), 0);
                        assert_eq!(s.level().slot(BASIN_POS, 0).map(|i| i.count()), Some(1));

                        // Allowed, by either type.
                        allow(true);
                        assert_eq!(
                            ids(matching_recipes(s, level, BASIN_POS, &[kind])),
                            vec![MOLDING_RECIPE.to_owned()]
                        );
                        assert_eq!(
                            recipe_matches(s, level, BASIN_POS, kind, MOLDING_RECIPE),
                            Some(true)
                        );
                    }
                    assert_eq!(
                        apply_recipe(s, level, BASIN_POS, "create:compacting", MOLDING_RECIPE),
                        Some(true)
                    );
                    assert_eq!(plates(s), 1);

                    // A second registration replaces the first; registering the first again
                    // brings it back.
                    put_molding_inputs(s, 1);
                    register_recipe_predicate(MOLDING, refuse).unwrap();
                    let before = asked();
                    assert_eq!(
                        recipe_matches(s, level, BASIN_POS, "create:compacting", MOLDING_RECIPE),
                        Some(false)
                    );
                    assert_eq!(
                        apply_recipe(s, level, BASIN_POS, MOLDING, MOLDING_RECIPE),
                        Some(false)
                    );
                    assert_eq!(asked(), before, "the replaced predicate is not asked");
                    register_recipe_predicate(MOLDING, molding_predicate).unwrap();
                    assert_eq!(
                        recipe_matches(s, level, BASIN_POS, MOLDING, MOLDING_RECIPE),
                        Some(true)
                    );
                    assert_eq!(asked(), before + 1);

                    // Ids it refuses leave the registered one alone.
                    use crate::api::basin::RegisterRecipeTypeError;
                    assert_eq!(
                        register_recipe_predicate("create:compacting", refuse),
                        Err(RegisterRecipeTypeError::ReservedNamespace {
                            recipe_type: "create:compacting".into()
                        })
                    );
                    assert_eq!(
                        register_recipe_predicate("Molding", refuse),
                        Err(RegisterRecipeTypeError::InvalidId {
                            recipe_type: "Molding".into()
                        })
                    );
                    assert_eq!(
                        recipe_matches(s, level, BASIN_POS, "create:compacting", MOLDING_RECIPE),
                        Some(true)
                    );
                });
            },
        );
    }

    #[test]
    fn api_contents_reads_inputs_outputs_and_tanks_as_fluid_stacks() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::api_contents_reads_inputs_outputs_and_tanks_as_fluid_stacks",
            || {
                use crate::api::basin::contents;
                use crate::api::filter::CompiledFilter;
                use crate::glue::fluids::handler::stack_of;
                use create_engine::potion::Contents;
                use create_engine::tank::{Bottle, Potion};

                let items = [
                    SUGAR,
                    IRON,
                    PLATE,
                    "minecraft:water_bucket",
                    "minecraft:splash_potion",
                ];
                let (mut s, world) =
                    TestServer::with_create_and_addon(&[(BASIN_DOWN, 0)], &items, None);
                let mut fluid_ids: Vec<String> =
                    ["minecraft:water", "minecraft:lava", Fluid::POTION_ID]
                        .map(str::to_owned)
                        .into();
                if let Err(unknown) = s
                    .fake
                    .registries
                    .resolve_fluids(fluid_ids.iter().map(String::as_str))
                {
                    fluid_ids.extend(unknown.into_iter().map(|e| e.id));
                    s.fake
                        .registries
                        .resolve_fluids(fluid_ids.iter().map(String::as_str))
                        .unwrap();
                }
                with_test_world(world, || {
                    let level = s.level().level;
                    note_level(level, 0);
                    assert!(contents(&s, level, BASIN_POS).is_none(), "no basin yet");
                    setup_basin(&mut s, BASIN_DOWN);
                    let empty = contents(&s, level, BASIN_POS).expect("an empty basin");
                    assert!(empty.inputs.is_empty() && empty.outputs.is_empty());
                    assert!(empty.input_fluids.is_empty() && empty.output_fluids.is_empty());

                    // Inputs with an empty slot between them, an output, and tanks: water in,
                    // an empty lava tank, and a splash potion out.
                    s.put_slot(BASIN_POS, 0, Some(s.stack(SUGAR, 2)));
                    s.put_slot(BASIN_POS, 2, Some(s.stack(IRON, 3)));
                    s.put_slot(BASIN_POS, 10, Some(s.stack(PLATE, 4)));
                    let swiftness =
                        Potion::new(Contents::of("minecraft:swiftness"), Bottle::Splash);
                    with_world(|w| {
                        let mut tanks = basin::Tanks::default();
                        tanks.input[0] = Some((Fluid::Water, 500));
                        tanks.input[1] = Some((Fluid::Lava, 0));
                        tanks.output[1] = Some((Fluid::Potion(swiftness), 250));
                        w.dims[0].basin_fluids.insert(BASIN_POS, tanks);
                    });
                    let c = contents(&s, level, BASIN_POS).expect("basin contents");
                    let read = |v: &[ItemStack]| -> Vec<(String, u32)> {
                        v.iter().map(|i| (stacks::id(&s, i), i.count())).collect()
                    };
                    assert_eq!(
                        read(&c.inputs),
                        vec![(SUGAR.to_owned(), 2), (IRON.to_owned(), 3)]
                    );
                    assert_eq!(read(&c.outputs), vec![(PLATE.to_owned(), 4)]);
                    assert_eq!(
                        c.input_fluids,
                        vec![stack_of(&s, Fluid::Water, 500).unwrap()]
                    );
                    let potion = stack_of(&s, Fluid::Potion(swiftness), 250).unwrap();
                    assert_eq!(c.output_fluids, vec![potion]);
                    assert_eq!(c.output_fluids[0].amount, 250);
                    assert!(
                        c.output_fluids[0].components.is_some(),
                        "the potion's contents"
                    );

                    // Fit for the filter API as they are.
                    let bucket = CompiledFilter::compile(&s, &s.stack("minecraft:water_bucket", 1));
                    assert!(bucket.test_fluid(&s, &c.input_fluids[0]));
                    assert!(!bucket.test_fluid(&s, &c.output_fluids[0]));
                    let mut bottle = s.stack("minecraft:splash_potion", 1);
                    let mut patch = Compound::new();
                    patch.insert(
                        "minecraft:potion_contents".into(),
                        crate::glue::logistics::items::contents_tag(&Contents::of(
                            "minecraft:swiftness",
                        ))
                        .unwrap(),
                    );
                    bottle.apply_components(&patch).unwrap();
                    let bottle = CompiledFilter::compile(&s, &bottle);
                    assert!(bottle.test_fluid(&s, &c.output_fluids[0]));
                    assert!(!bottle.test_fluid(&s, &c.input_fluids[0]));
                });
            },
        );
    }

    #[test]
    fn a_predicate_that_panicked_holds_its_recipe_back() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::a_predicate_that_panicked_holds_its_recipe_back",
            || {
                use std::sync::atomic::Ordering;
                crate::api::basin::register_recipe_predicate(MOLDING, |_| {
                    ASKED.fetch_add(1, Ordering::SeqCst);
                    panic!("boom")
                })
                .unwrap();
                with_molding(|s| {
                    put_molding_inputs(s, 1);
                    with_world(|w| w.dims[0].notify_basin_contents(BASIN_POS));
                    let mut looks = 0;
                    for _ in 0..1000 {
                        let pending = with_world(|w| {
                            let press = &w.dims[0].presses[&PRESS_POS];
                            press.operator.checker.pending()
                        });
                        looks += usize::from(pending == Some(true));
                        step_press(s);
                        assert!(!press_running());
                    }
                    assert!(Role::BasinPredicate.dropped(MOLDING));
                    assert_eq!(asked(), 1);
                    // As often as over a basin no recipe fits: when it changes, and by
                    // `recipeBackupCheck` every 21st lazy tick.
                    assert!(looks < 10, "{looks} looks in 1000 ticks");
                    assert_eq!(plates(s), 0);
                    for slot in [0, 1] {
                        assert_eq!(s.level().slot(BASIN_POS, slot).unwrap().count(), 1);
                    }
                    let level = s.level().level;
                    assert_eq!(
                        api_apply_recipe(
                            &mut *s.level().host,
                            level,
                            BASIN_POS,
                            MOLDING,
                            MOLDING_RECIPE
                        ),
                        Some(false)
                    );
                    // Registered again, its answer counts again.
                    crate::api::basin::register_recipe_predicate(MOLDING, |_| true).unwrap();
                    with_world(|w| w.dims[0].notify_basin_contents(BASIN_POS));
                    for _ in 0..400 {
                        step_press(s);
                    }
                    assert_eq!(plates(s), 1);
                });
            },
        );
    }

    const ADDON_VAT: &str = "mymod:vat";

    struct VatAddon;

    #[crate::platform::__subscriptions]
    impl crate::platform::Hooks for VatAddon {
        fn register(
            &self,
            registrar: &mut dyn crate::platform::Registrar,
            _: &crate::platform::RegistrationContext,
        ) {
            registrar.block_key(ADDON_VAT);
        }
    }

    fn press_api_state(s: &mut TestServer, pos: [i32; 3]) -> Option<crate::api::basin::PressState> {
        let lv = s.level();
        crate::api::basin::press_state(&*lv.host, lv.level, pos)
    }

    fn start_press_at(s: &mut TestServer, pos: [i32; 3]) -> bool {
        let lv = s.level();
        crate::api::basin::start_press_basin(&mut *lv.host, lv.level, pos)
    }

    fn clear_press_at(s: &mut TestServer, pos: [i32; 3]) -> bool {
        let lv = s.level();
        crate::api::basin::clear_press_basin(&mut *lv.host, lv.level, pos)
    }

    #[test]
    fn the_press_api_reads_starts_and_clears_an_addon_basins_cycle() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::the_press_api_reads_starts_and_clears_an_addon_basins_cycle",
            || {
                use crate::api::basin::{PRESS_CYCLE, PressMode};
                recipes::clear();
                let extra = [(PRESS, 0), (ADDON_VAT, 0)];
                let (mut s, world) = TestServer::with_create_and_addon(
                    &extra,
                    &[IRON],
                    Some(crate::platform::ModEntry::new("mymod", Box::new(VatAddon))),
                );
                with_test_world(world, || {
                    s.whole_transactions = true;
                    let level = s.level().level;
                    note_level(level, 0);
                    let vat = s.state(ADDON_VAT);
                    assert!(s.level().set_state(BASIN_POS, vat, update_all()));
                    setup_press(&mut s);
                    install_recipes(Vec::new(), Vec::new(), HashMap::new());

                    // A block that is not a press is neither read nor changed.
                    assert_eq!(press_api_state(&mut s, [5, 64, 5]), None);
                    assert!(!start_press_at(&mut s, [5, 64, 5]));
                    assert!(!clear_press_at(&mut s, [5, 64, 5]));
                    assert_eq!(press_api_state(&mut s, BASIN_POS), None);

                    let idle = press_api_state(&mut s, PRESS_POS).unwrap();
                    assert!(!idle.running);
                    assert_eq!(idle.ticks, 0);
                    assert_eq!(idle.mode, PressMode::World);
                    assert!(!idle.finished);
                    assert_ne!(idle.speed, 0.0);
                    assert_eq!(idle.speed, s.level().speed(PRESS_POS));
                    assert_eq!(
                        idle.tick_speed,
                        create_engine::press::tick_speed(idle.speed)
                    );

                    s.frozen = true;
                    let frozen = press_api_state(&mut s, PRESS_POS).unwrap();
                    assert_eq!((frozen.speed, frozen.tick_speed), (0.0, 0));
                    s.frozen = false;

                    s.join(1);
                    s.online.push(1);
                    s.container(BASIN_POS, ADDON_VAT, 9);
                    let iron = s.stack(IRON, 3);
                    s.put_slot(BASIN_POS, 0, Some(iron));

                    // Starts a basin cycle over the addon block and tells clients.
                    assert!(start_press_at(&mut s, PRESS_POS));
                    let started = press_api_state(&mut s, PRESS_POS).unwrap();
                    assert!(started.running);
                    assert_eq!(started.ticks, 0);
                    assert_eq!(started.mode, PressMode::Basin);
                    assert!(!started.finished);
                    assert!(with_world(|w| w.dims[0].press_changes.contains(&PRESS_POS)).unwrap());

                    // Its own turns move it down to the bottom even though the block below is
                    // not a Create basin.
                    let mut at_bottom = false;
                    for _ in 0..400 {
                        step_press(&mut s);
                        let now = press_api_state(&mut s, PRESS_POS).unwrap();
                        if now.running && now.ticks == PRESS_CYCLE / 2 {
                            at_bottom = true;
                            break;
                        }
                    }
                    assert!(at_bottom, "reaches the head's lowest point");
                    let bottom = press_api_state(&mut s, PRESS_POS).unwrap();
                    assert_eq!(bottom.mode, PressMode::Basin);
                    assert!(!bottom.finished);

                    // Clearing the link waits for the press's next turn, then stops the cycle
                    // and its ticks go back to 0, as `onBasinRemoved` does.
                    assert!(clear_press_at(&mut s, PRESS_POS));
                    let pending = press_api_state(&mut s, PRESS_POS).unwrap();
                    assert!(pending.running, "cleared at the press's next turn");
                    assert_eq!(pending.ticks, bottom.ticks);
                    s.game_time += 1;
                    with_world(|w| w.tick(0, &mut Vec::new()));
                    press_turn(&mut s.level(), PRESS_POS);
                    let cleared = press_api_state(&mut s, PRESS_POS).unwrap();
                    assert!(!cleared.running);
                    assert_eq!(cleared.ticks, 0);
                    assert_eq!(cleared.mode, PressMode::Basin);
                    assert!(with_world(|w| w.dims[0].press_changes.contains(&PRESS_POS)).unwrap());

                    // Look again (the turn was spent clearing), start again, and run the cycle
                    // to its end: over a non-basin it stops rather than restarting.
                    step_press(&mut s);
                    assert!(start_press_at(&mut s, PRESS_POS));
                    let mut ended = false;
                    for _ in 0..400 {
                        step_press(&mut s);
                        let now = press_api_state(&mut s, PRESS_POS).unwrap();
                        if !now.running {
                            assert!(now.finished);
                            assert_eq!(now.mode, PressMode::Basin);
                            assert!(now.ticks > PRESS_CYCLE);
                            ended = true;
                            break;
                        }
                    }
                    assert!(ended, "the cycle ends over an addon basin");
                    // `getBasin` finds none: no crumbs of what the block holds.
                    let crumbs = |s: &TestServer| {
                        s.sent
                            .iter()
                            .any(|m| m.1 == create_engine::machine_fx::CHANNEL)
                    };
                    assert!(!crumbs(&s));

                    // Starting again while it runs resets the cycle to the top.
                    assert!(start_press_at(&mut s, PRESS_POS));
                    for _ in 0..3 {
                        step_press(&mut s);
                    }
                    let running = press_api_state(&mut s, PRESS_POS).unwrap();
                    assert!(running.running && running.ticks > 0);
                    assert!(start_press_at(&mut s, PRESS_POS));
                    let restarted = press_api_state(&mut s, PRESS_POS).unwrap();
                    assert_eq!(
                        (restarted.running, restarted.ticks, restarted.finished),
                        (true, 0, false)
                    );

                    // Calls made inside Create's own write do nothing and do not panic.
                    let inside = with_world(|_| {
                        let lv = s.level();
                        (
                            crate::api::basin::press_state(&*lv.host, lv.level, PRESS_POS),
                            crate::api::basin::start_press_basin(
                                &mut *lv.host,
                                lv.level,
                                PRESS_POS,
                            ),
                            crate::api::basin::clear_press_basin(
                                &mut *lv.host,
                                lv.level,
                                PRESS_POS,
                            ),
                        )
                    });
                    assert_eq!(inside, Some((None, false, false)));
                    recipes::clear();
                });
            },
        );
    }

    /// `apply_recipe` in a basin fill's commit, onto a basin facing `state`; the fill then panics.
    fn fill_applies_and_panics(state: &str) {
        const BELOW: [i32; 3] = [3, 63, 1];
        let extra = [(BASIN_DOWN, 0), (BASIN_EAST, 1)];
        let (mut s, world) = TestServer::with_create(&extra, &[SUGAR, IRON]);
        with_test_world(world, || {
            s.whole_transactions = true;
            let level = s.level().level;
            note_level(level, 0);
            setup_basin(&mut s, state);
            let sideways = state == BASIN_EAST;
            if sideways {
                let taker = s.state(BASIN_DOWN);
                assert!(s.level().set_state(BELOW, taker, update_all()));
            }
            s.put_slot(BASIN_POS, 0, Some(s.stack(SUGAR, 4)));
            let tanks = basin::Tanks {
                input: [Some((Fluid::Water, 500)), None],
                output: [Some((Fluid::Honey, 30)), None],
            };
            with_world(|w| w.set_basin_fluids(0, BASIN_POS, tanks));
            install_recipes(
                Vec::new(),
                Vec::new(),
                HashMap::from([(
                    "mymod:casting".into(),
                    vec![basin::Recipe {
                        id: "mymod:cast".into(),
                        ingredients: vec![vec![SUGAR.into()]],
                        results: vec![Output {
                            item: IRON.into(),
                            count: 1,
                            chance: 1.0,
                        }],
                        time: 100,
                        heat: basin::HeatReq::None,
                        fluids: vec![(Ingredient::Fluid(Fluid::Water), 250)],
                        fluid_results: vec![(Fluid::Honey, 100)],
                    }],
                )]),
            );
            let fill = |s: &mut TestServer, panics: bool| {
                let lv = s.level();
                Role::SpoutBasin.commit(&mut *lv.host, "mymod:cast", "fill", |host| {
                    let made =
                        api_apply_recipe(host, level, BASIN_POS, "mymod:casting", "mymod:cast");
                    assert_eq!(made, Some(true));
                    assert_ne!(basin_tanks(0, BASIN_POS), tanks);
                    assert!(!panics, "boom");
                })
            };
            let kept = |s: &mut TestServer| {
                let lv = s.level();
                (
                    basin_slots(&lv, BASIN_POS),
                    basin_tanks(0, BASIN_POS),
                    lv.entity_at(BASIN_POS).unwrap().data(&*lv.host),
                    with_world(|w| w.committed_basin(0, BASIN_POS)),
                )
            };
            let before = kept(&mut s);
            Role::SpoutBasin.registered("mymod:cast");
            assert_eq!(fill(&mut s, true), None);
            assert_eq!(kept(&mut s), before);
            super::super::spoutput::turn(&mut s.level(), BASIN_POS);
            assert_eq!(kept(&mut s), before, "nothing left to go out");

            Role::SpoutBasin.registered("mymod:cast");
            assert_eq!(fill(&mut s, false), Some(()));
            let (slots, now, ..) = kept(&mut s);
            let slots = slots.unwrap();
            assert_eq!(slots[0], Some((SUGAR.to_owned(), 3)));
            assert_eq!(now.input[0], Some((Fluid::Water, 250)));
            let honey = if sideways { 30 } else { 130 };
            assert_eq!(now.output[0], Some((Fluid::Honey, honey)));
            let iron = slots[basin::OUTPUTS.start].clone();
            assert_eq!(iron, (!sideways).then(|| (IRON.to_owned(), 1)));
            assert_eq!(
                api_can_continue(&*s.level().host, level, BASIN_POS),
                Some(!sideways)
            );
            assert_eq!(
                with_world(|w| w.committed_basin(0, BASIN_POS)),
                Some(Some(now))
            );
            recipes::clear();
        });
    }

    #[test]
    fn a_recipe_a_panicking_fill_applied_is_undone() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::a_recipe_a_panicking_fill_applied_is_undone",
            || fill_applies_and_panics(BASIN_DOWN),
        );
    }

    #[test]
    fn a_recipe_a_panicking_fill_applied_leaves_nothing_at_the_spout() {
        isolated_assembly(
            "glue::processing::basin::addon_basin_tests::a_recipe_a_panicking_fill_applied_leaves_nothing_at_the_spout",
            || fill_applies_and_panics(BASIN_EAST),
        );
    }
}
