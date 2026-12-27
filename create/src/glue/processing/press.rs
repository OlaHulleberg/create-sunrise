//! The mechanical press (`MechanicalPressBlockEntity`, `PressingBehaviour`) over a depot or
//! items lying on the ground, and
//! what a machine does to a depot's held stack or a belt's (`BeltProcessingBehaviour`): the
//! processing results, a sequenced assembly's steps. The press over a basin is `basin`'s.

use super::{recipes, stacks};
use crate::glue::logistics::{items, random_angle, upright};
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::glue::{config, nearby, net};
use crate::platform::{HostBlockStates as _, PlayerRef, ServerHost};
use create_engine::processing::Stack;
use create_engine::{Block, belt, depot, press, processing, sequenced};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    /// Each idle press's `entityScanCooldown` (`PressingBehaviour.ENTITY_SCAN`).
    static SCAN: RefCell<HashMap<(usize, [i32; 3]), i32>> = RefCell::new(HashMap::new());
}

/// `PressingBehaviour.ENTITY_SCAN`.
const ENTITY_SCAN: i32 = 10;

/// Forgets what was kept for the world.
pub fn clear() {
    SCAN.with_borrow_mut(HashMap::clear);
}

/// Whether a press over `at` (two below it) stands over a belt, depot or ejector
/// (`TransportedItemStackHandlerBehaviour`) or a basin, which it works on instead of the ground.
fn over_handler(lv: &ServerLevel<'_>, at: [i32; 3]) -> bool {
    matches!(
        lv.info([at[0], at[1] - 2, at[2]]).map(|(b, _)| b),
        Some(Block::Belt | Block::Depot | Block::WeightedEjector | Block::Basin)
    )
}

/// `MechanicalPressBlockEntity.getRecipe`: whether a press takes `item` at `progress`, by a sequenced
/// assembly's pressing step or a pressing recipe.
fn takes(item: &str, progress: Option<&sequenced::Progress>) -> bool {
    sequenced_for(item, progress, "create:pressing", None).is_some()
        || recipes::with(|r| r.pressing.find_single(item).is_some()) == Some(true)
}

/// The item entities on the ground in the block under the press at `at`
/// (`new AABB(below)`, `isAlive() && onGround()`), and whether each has a pressing recipe.
fn grounded_below(lv: &ServerLevel<'_>, at: [i32; 3]) -> Vec<(super::stacks::Dropped, bool)> {
    let below = [at[0], at[1] - 1, at[2]].map(f64::from);
    let hi = below.map(|v| v + 1.0);
    lv.items_in(below, hi)
        .into_iter()
        .filter(|d| d.entity.on_ground(&*lv.host) == Some(true))
        .map(|d| {
            let item = stacks::id(&*lv.host, &d.stack);
            let progress = stacks::sequenced_progress(&d.stack);
            let fits = takes(&item, progress.as_ref());
            (d, fits)
        })
        .collect()
}

/// `PressingBehaviour.tick` of an idle turning press over neither a belt, depot nor basin:
/// every `ENTITY_SCAN` ticks it looks for an item on the ground under it that a pressing recipe
/// takes, and starts in the world (`start(Mode.WORLD)`).
fn scan_world(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let idle: Vec<[i32; 3]> = with_world(|w| {
        w.dims[dim]
            .presses
            .iter()
            .filter(|(_, p)| !p.running)
            .map(|(k, _)| *k)
            .collect()
    })
    .unwrap_or_default();
    SCAN.with_borrow_mut(|s| s.retain(|(d, p), _| *d != dim || idle.contains(p)));
    for at in idle {
        if lv.speed(at) == 0.0 {
            continue;
        }
        let due = SCAN.with_borrow_mut(|s| {
            let c = s.entry((dim, at)).or_insert(0);
            if *c > 0 {
                *c -= 1;
            }
            if *c > 0 {
                return false;
            }
            *c = ENTITY_SCAN;
            true
        });
        if !due || over_handler(lv, at) {
            continue;
        }
        if grounded_below(lv, at).iter().any(|(_, fits)| *fits) {
            with_world(|w| {
                if let Some(p) = w.dims[dim].presses.get_mut(&at) {
                    p.start(press::Mode::World);
                    w.dims[dim].press_changes.push(at);
                }
            });
        }
    }
}

/// Whether the block two below the press at `at` has `SoundType.WOOL`
/// (`PressingBehaviour.tick`'s belt variant), which a belt is. A host that cannot tell a
/// state's sound type answers by the belt itself.
fn over_wool(lv: &ServerLevel<'_>, at: [i32; 3]) -> bool {
    let below = [at[0], at[1] - 2, at[2]];
    let Some(state) = lv.block_state(below) else {
        return false;
    };
    match lv.host.block_states().sound(state) {
        Some(sound) => sound.place.as_str() == "minecraft:block.wool.place",
        None => lv.info(below).is_some_and(|(b, _)| b == Block::Belt),
    }
}

/// `RecipeApplier.applyRecipeOn` with `MechanicalPressBlockEntity.getRecipe`: what `count` of the item
/// named `name`, at `progress` of a sequenced assembly, are pressed into; None when no recipe takes it.
fn pressed(
    lv: &ServerLevel<'_>,
    name: &str,
    progress: Option<&sequenced::Progress>,
    count: u8,
    seed: u64,
) -> Option<Vec<Stack>> {
    let host = &*lv.host;
    let item = items::base(name);
    let sequenced = sequenced_for(item, progress, "create:pressing", None);
    let left = stacks::remainder(host, name);
    let mut rng = processing::Rng::new(seed);
    let all = |one: &mut dyn FnMut() -> Vec<Stack>| {
        let limit = |i: &str| stacks::limit(host, i);
        processing::apply_to_all(count, left.as_deref(), limit, one)
    };
    recipes::with(|r| match &sequenced {
        Some((a, _)) => Some(all(&mut || {
            let made = a.advance(progress, || rng.next_float());
            made.stack().into_iter().collect()
        })),
        None => {
            let recipe = r.pressing.get(r.pressing.find_single(item)?);
            Some(all(&mut || processing::roll_stacks(recipe, &mut rng)))
        }
    })
    .flatten()
}

/// `made` by the names slots and dropped items go by, a half-made item's progress in its name.
fn named(lv: &ServerLevel<'_>, made: Vec<Stack>) -> Vec<(String, u8)> {
    let name = |s: &Stack| stacks::whole_name(&*lv.host, &s.item, s.progress.as_ref()).into_owned();
    made.iter().map(|s| (name(s), s.count)).collect()
}

/// `PressingBehaviour.applyInWorld` with `MechanicalPressBlockEntity.tryProcessInWorld`, the
/// head at its lowest: the first item on the ground under the press, or with `bulkPressing` each of
/// them, is pressed; a single one or a whole stack becomes the recipe's results where it lies
/// (`RecipeApplier.applyRecipeOn(entity)`), else one of the stack gives its results as new items,
/// moving a little.
fn press_in_world(lv: &mut ServerLevel<'_>, at: [i32; 3]) {
    let bulk = config::rules().bulk_pressing;
    let mut under = grounded_below(lv, at);
    if under.is_empty() {
        return;
    }
    SCAN.with_borrow_mut(|s| s.insert((lv.dim, at), 0));
    under.truncate(if bulk { under.len() } else { 1 });
    let mut crumbs = Vec::new();
    for (d, _) in under {
        let (name, progress) = stacks::name_of(&*lv.host, &d.stack);
        let count = d.stack.count().min(255) as u8;
        let whole = bulk || count == 1;
        let n = if whole { count } else { 1 };
        let seed = lv.seed_at(at) ^ u64::from(d.id());
        let Some(made) = pressed(lv, &name, progress.as_ref(), n, seed) else {
            continue;
        };
        let results = named(lv, made);
        crumbs.push(super::basin::shown_name(&*lv.host, &d.stack));
        crate::glue::advancements::pressed(lv, at, results.first().map(|(i, n)| (&**i, *n)));
        if whole {
            let mut out = results.into_iter();
            let first = out
                .next()
                .and_then(|(i, n)| stacks::stack(&*lv.host, &i, u32::from(n)));
            for (i, n) in out {
                lv.spawn_moving(d.at, &i, u32::from(n), d.velocity);
            }
            lv.set_dropped(&d, first, d.velocity);
        } else {
            let mut rng = processing::Rng::new(!seed);
            for (i, n) in results {
                let m = [0, 1, 2].map(|_| (f64::from(rng.next_float()) - 0.5) * 0.05 * 2.0);
                lv.spawn_moving(d.at, &i, u32::from(n), m);
            }
            let rest = d.stack.clone().shrink(1);
            lv.set_dropped(&d, rest, d.velocity);
        }
    }
    tell_pressed(lv, at, press::Mode::World, crumbs);
}

/// Idle presses looking at the ground under them, then the presses whose cycle changed told to
/// clients. A press over a depot is asked at the depot's turn
/// (`depot_turn`) and moves its head at its own (`press_turn`), in the transport walk.
pub fn tick_presses(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    if recipes::ready() {
        scan_world(lv);
    }
    let changed = with_world(|w| {
        let d = &mut w.dims[dim];
        let mut c = std::mem::take(&mut d.press_changes);
        c.sort();
        c.dedup();
        c
    })
    .unwrap_or_default();
    if !changed.is_empty() {
        for (players, seen) in nearby::by_watchers(lv, &changed) {
            send_presses(lv.host, &players, dim, &seen);
        }
    }
}

/// `DepotBehaviour.tick` at the depot's turn, its stack arrived (and not blocked: the depot
/// asked `isBlocked`), with the press two above (`BeltPressingCallbacks`): the press starts on
/// a stack a pressing recipe takes (a sequenced assembly's pressing step first), and at the
/// head's lowest point one of it is pressed. A press registered after the depot moves in the
/// same tick (`press_turn`).
pub(crate) fn depot_turn(lv: &mut ServerLevel<'_>, depot: [i32; 3]) {
    use press::Step;
    let dim = lv.dim;
    if !recipes::ready() {
        return;
    }
    let above = [depot[0], depot[1] + 2, depot[2]];
    let Some(mut p) = with_world(|w| w.dims[dim].presses.get(&above).copied()).flatten() else {
        return;
    };
    let Some(mut held) =
        with_world(|w| w.dims[dim].depots.get(&depot).copied().flatten()).flatten()
    else {
        return;
    };
    let Some(stack) = lv.slot(depot, 0) else {
        return;
    };
    let item = stacks::id(&*lv.host, &stack);
    let count = stack.count().min(255) as u8;
    let speed = lv.speed(above);
    // A sequenced assembly's pressing step first (`SequencedAssemblyRecipe.getRecipe`).
    let sequenced = sequenced_on_depot(lv, depot, "create:pressing", None);
    let fits = sequenced.is_some()
        || recipes::with(|r| r.pressing.find_single(&item).is_some()) == Some(true);
    match press::depot_step(&mut held, &p, speed, fits) {
        Step::Wait => {}
        Step::Start => {
            p.start(press::Mode::Belt);
            with_world(|w| {
                w.dims[dim].presses.insert(above, p);
                w.dims[dim].press_changes.push(above);
            });
        }
        Step::Process => {
            let pressed = super::basin::shown_name(&*lv.host, &stack);
            tell_pressed(lv, above, press::Mode::Belt, vec![pressed]);
            held = match &sequenced {
                _ if count > 1 && config::rules().bulk_pressing => {
                    held.fan.clear();
                    all_on_depot(lv, depot, &stack, count, held).unwrap_or(held)
                }
                Some((a, progress, _)) => {
                    held.fan.clear();
                    sequenced_step_on_depot(lv, depot, count, held, a, progress.as_ref())
                        .unwrap_or(held)
                }
                None => press_on_depot(lv, depot, &item, count, held),
            };
        }
    }
    with_world(|w| {
        if let Some(h) = w.dims[dim].depots.get_mut(&depot) {
            *h = h.map(|_| held);
        }
    });
}

/// `MechanicalPressBlockEntity.tick` at the press's turn in the level's block-entity order
/// (`BasinOperatingBlockEntity.tick`): a basin emptied or removed stops the cycle and ends the
/// turn; else a look at the basin it was asked for (`basinChecker`, `updateBasin`) may start a
/// cycle over it, and then the head moves (`PressingBehaviour.tick`, added after the checker): on
/// the ground it presses at the bottom (`applyInWorld`), over a basin it compacts there
/// (`tryProcessInBasin`), and a finished cycle goes on at once or looks again
/// (`onPressingCompleted`).
pub(crate) fn press_turn(lv: &mut ServerLevel<'_>, at: [i32; 3]) {
    use press::{Mode, Tick};
    let dim = lv.dim;
    if !recipes::ready() {
        return;
    }
    // A removed basin ends the turn's behaviours: the checker does not tick.
    let (removed, look) = with_world(|w| {
        let Some(o) = w.dims[dim].operator_mut(at) else {
            return (false, false);
        };
        let removed = o.take_removed();
        (removed, !removed && o.checker.take())
    })
    .unwrap_or_default();
    if removed {
        // `onBasinRemoved`: the cycle stops, its clients are told.
        with_world(|w| {
            let d = &mut w.dims[dim];
            if let Some(p) = d.presses.get_mut(&at) {
                p.running = false;
                p.ticks = 0;
            }
            d.press_changes.push(at);
        });
        return;
    }
    if look {
        super::basin::press_on_basin(lv, at);
    }
    match with_world(|w| w.tick_press(dim, at)).flatten() {
        Some((mode, Tick::Down)) => {
            // `PressingBehaviour.tick`: the clang (or the bonk over a belt) at the head's
            // lowest point, from the server.
            let sounds = press::activation(lv.speed(at), over_wool(lv, at));
            super::play_sounds(lv, at, crate::platform::SoundSource::Blocks, sounds);
            match mode {
                Mode::World => press_in_world(lv, at),
                Mode::Basin => {
                    super::basin::compact_in_basin(lv, at);
                    // `tryProcessInBasin`: crumbs of what is left in the basin's inputs.
                    let below = [at[0], at[1] - 2, at[2]];
                    let left: Vec<String> = Some(below)
                        .filter(|p| super::basin::basin_at(lv, *p))
                        .and_then(|p| lv.slots(p, create_engine::basin::INPUTS.end))
                        .unwrap_or_default()
                        .iter()
                        .flatten()
                        .map(|s| super::basin::shown_name(&*lv.host, s))
                        .collect();
                    tell_pressed(lv, at, Mode::Basin, left);
                }
                Mode::Belt => {}
            }
        }
        Some((_, Tick::Done)) => {
            // `onPressingCompleted`.
            let Some(mut p) = with_world(|w| w.dims[dim].presses.get(&at).copied()).flatten()
            else {
                return;
            };
            let after = p.on_completed(|| super::basin::press_recipe_fits(lv, at));
            with_world(|w| {
                let d = &mut w.dims[dim];
                match after {
                    press::After::Restarted => {
                        d.presses.insert(at, p);
                        d.press_changes.push(at);
                    }
                    press::After::Look => d.schedule_basin_check(at),
                }
            });
        }
        _ => {}
    }
}

/// Tells the clients that see the press at `at` what it pressed (`ParticleItems`, sent with its
/// data), for their crumbs.
fn tell_pressed(lv: &mut ServerLevel<'_>, at: [i32; 3], mode: press::Mode, items: Vec<String>) {
    use create_engine::machine_fx::{CHANNEL, Told, encode};
    if items.is_empty() {
        return;
    }
    let players = lv.watchers(at);
    let m = encode(&Told::Press {
        pos: at,
        mode,
        items,
    });
    net::send_to_players(lv.host, &players, CHANNEL, &m);
}

/// The presses of `dim` at `presses`, to `players`: their cycles, which their clients run on.
pub fn send_presses(
    host: &mut dyn ServerHost,
    players: &[PlayerRef],
    dim: usize,
    presses: &[[i32; 3]],
) {
    let all: Vec<([i32; 3], press::Press)> = presses
        .iter()
        .map(|&pos| {
            let p = with_world(|w| w.dims[dim].presses.get(&pos).copied())
                .flatten()
                .unwrap_or_default();
            (pos, p)
        })
        .collect();
    for m in press::encode(&all) {
        net::send_to_players(host, players, press::CHANNEL, &m);
    }
}

/// The running presses in `columns`, to `player` who came to see them.
pub fn show_presses(lv: &mut ServerLevel<'_>, player: PlayerRef, columns: &nearby::Columns) {
    let dim = lv.dim;
    let presses = with_world(|w| {
        let running = w.dims[dim].presses.iter().filter(|(_, p)| p.running);
        nearby::within(columns, running.map(|(at, _)| at))
    })
    .unwrap_or_default();
    send_presses(lv.host, &[player], dim, &presses);
}

/// `BeltPressingCallbacks.whenItemHeld` at the head's lowest point: one of the stack (all of
/// it when it is one) becomes the recipe's rolled results (`results_on_depot`). Returns the
/// held stack's motion after.
pub fn press_on_depot(
    lv: &mut ServerLevel<'_>,
    depot: [i32; 3],
    item: &str,
    count: u8,
    held: depot::Held,
) -> depot::Held {
    let seed = lv.seed_at(depot);
    let results = recipes::with(|r| {
        let id = r.pressing.find_single(item)?;
        Some(processing::roll(
            r.pressing.get(id),
            &mut processing::Rng::new(seed),
        ))
    })
    .flatten();
    let Some(results) = results else {
        return held;
    };
    let mut held = held;
    held.fan.clear();
    results_on_depot(lv, depot, count, held, results).unwrap_or(held)
}

/// `BeltPressingCallbacks.whenItemHeld` with `bulkPressing`: the depot's whole `stack` becomes what
/// each of it is pressed into, the first of it held.
fn all_on_depot(
    lv: &mut ServerLevel<'_>,
    depot: [i32; 3],
    stack: &crate::platform::ItemStack,
    count: u8,
    held: depot::Held,
) -> Option<depot::Held> {
    let (name, progress) = stacks::name_of(&*lv.host, stack);
    let made = pressed(lv, &name, progress.as_ref(), count, lv.seed_at(depot))?;
    let results = named(lv, made);
    // As for one item: nothing of the stack is left.
    results_on_depot(lv, depot, 1, held, results)
}

/// `BeltPressingCallbacks` for a stack on the belt segment at `at` under the press two above
/// (`BeltProcessingBehaviour` of `PressingBehaviour`): None without a press there. An item
/// arriving (`onItemReceived`; the belt asked `isBlocked` before) passes one standing still, is
/// held while the press runs, and starts it when a recipe takes it (a sequenced assembly's
/// pressing step first); held (`whenItemHeld`), at the head's lowest point one of it becomes the
/// recipe's rolled results, at rest where they lie (locked, a random angle); with `bulkPressing`, all of it.
pub fn press_on_belt(
    lv: &mut ServerLevel<'_>,
    at: [i32; 3],
    item: &mut belt::Item,
    locked: bool,
) -> Option<belt::Process> {
    use belt::Process;
    use press::{CYCLE, Mode};
    let dim = lv.dim;
    let above = [at[0], at[1] + 2, at[2]];
    let mut p = with_world(|w| w.dims[dim].presses.get(&above).copied()).flatten()?;
    if lv.speed(above) == 0.0 {
        return Some(Process::Pass);
    }
    let sequenced = sequenced_for(
        items::base(&item.item),
        item.progress.as_ref(),
        "create:pressing",
        None,
    );
    if !locked {
        if p.running {
            return Some(Process::Hold);
        }
        let fits = sequenced.is_some()
            || recipes::with(|r| r.pressing.find_single(items::base(&item.item)).is_some())
                == Some(true);
        if !fits {
            return Some(Process::Pass);
        }
        p.start(Mode::Belt);
        with_world(|w| {
            w.dims[dim].presses.insert(above, p);
            w.dims[dim].press_changes.push(above);
        });
        return Some(Process::Hold);
    }
    if !p.running {
        return Some(Process::Pass);
    }
    if p.ticks != CYCLE / 2 {
        return Some(Process::Hold);
    }
    let bulk = config::rules().bulk_pressing;
    let mut outputs = match &sequenced {
        _ if bulk => {
            let seed = lv.seed_at(at);
            let made = pressed(lv, &item.item, item.progress.as_ref(), item.count, seed)?;
            item.fan.clear();
            let on_belt = |s: Stack| {
                let mut out = item.processing_copy();
                (out.item, out.count, out.progress) = (s.item, s.count, s.progress);
                out
            };
            made.into_iter().map(on_belt).collect()
        }
        Some((a, _)) => {
            item.fan.clear();
            sequenced_on_belt(lv, at, item, a)
        }
        None => {
            let seed = lv.game_time() as u64 ^ (at[0] as u64).wrapping_mul(0x9E37_79B9);
            let results = recipes::with(|r| {
                let id = r.pressing.find_single(items::base(&item.item))?;
                Some(processing::roll(
                    r.pressing.get(id),
                    &mut processing::Rng::new(seed),
                ))
            })
            .flatten()?;
            item.fan.clear();
            results
                .into_iter()
                .map(|(name, n)| {
                    let mut out = item.processing_copy();
                    out.item = name.into();
                    out.count = n;
                    out.progress = None;
                    out
                })
                .collect()
        }
    };
    for o in &mut outputs {
        o.locked = true;
        o.angle = random_angle(lv, at);
    }
    let pressed = super::basin::shown(&item.item).into_owned();
    tell_pressed(lv, above, Mode::Belt, vec![pressed]);
    crate::glue::advancements::pressed(lv, above, outputs.first().map(|o| (&*o.item, o.count)));
    let left = item.left_after_one().filter(|_| !bulk);
    Some(Process::Convert {
        held: left.into_iter().collect(),
        outputs,
    })
}

/// The transitional item of the assembly an item's progress names, with the progress and the
/// fraction of the steps done (`SequencedAssembly.progress`).
pub fn transitional_of(p: &sequenced::Progress) -> Option<(String, &sequenced::Progress, f32)> {
    recipes::with(|r| {
        let a = r.sequenced.iter().find(|a| a.id == p.id)?;
        let total = (a.steps.len().max(1) as u32 * a.loops.max(1)) as f32;
        Some((a.transitional.clone(), p.step as f32 / total))
    })
    .flatten()
    .map(|(t, f)| (t, p, f))
}

/// `SequencedAssemblyRecipe.getRecipe` for the stack held on `depot` and a machine of recipe
/// type `kind` (a deployer holding `tool`): the assembly, the item's progress and the step,
/// when the item is at a step of that type (and the deployer holds what it takes).
pub fn sequenced_on_depot(
    lv: &ServerLevel<'_>,
    depot: [i32; 3],
    kind: &str,
    tool: Option<&str>,
) -> Option<(
    sequenced::Assembly,
    Option<sequenced::Progress>,
    sequenced::Step,
)> {
    let stack = lv.slot(depot, 0)?;
    let progress = stacks::sequenced_progress(&stack);
    let item = stacks::id(&*lv.host, &stack);
    let (a, s) = sequenced_for(&item, progress.as_ref(), kind, tool)?;
    Some((a, progress, s))
}

/// `SequencedAssemblyRecipe.getRecipe` for `item` at `progress` and a machine of recipe type
/// `kind` (a deployer holding `tool`): the first assembly the item is at a step of that type of
/// (and, for a deployer, that takes what it holds), and the step.
pub fn sequenced_for(
    item: &str,
    progress: Option<&sequenced::Progress>,
    kind: &str,
    tool: Option<&str>,
) -> Option<(sequenced::Assembly, sequenced::Step)> {
    recipes::with(|r| {
        let takes = |s: &sequenced::Step| {
            s.with
                .as_ref()
                .is_none_or(|with| tool.is_some_and(|t| with.iter().any(|w| w == t)))
        };
        let (a, s) = sequenced::step_for(&r.sequenced, item, progress, kind, takes)?;
        Some((a.clone(), s.clone()))
    })
    .flatten()
}

/// One of a belt stack through a sequenced step (`advance`): the transitional item a step on,
/// its progress with it, or a result of the pool.
pub fn sequenced_on_belt(
    lv: &ServerLevel<'_>,
    at: [i32; 3],
    item: &belt::Item,
    a: &sequenced::Assembly,
) -> Vec<belt::Item> {
    use sequenced::Advanced;
    let seed = lv.game_time() as u64 ^ (at[0] as u64).wrapping_mul(0x9E37_79B9);
    let roll = || processing::Rng::new(seed).next_float();
    let (name, count, progress) = match a.advance(item.progress.as_ref(), roll) {
        Advanced::Next { item, progress, .. } => (item, 1, Some(progress)),
        Advanced::Done { item, count } => (item, count, None),
        Advanced::Nothing => return Vec::new(),
    };
    let mut out = item.processing_copy();
    out.item = name.into();
    out.count = count;
    out.progress = progress;
    vec![out]
}

/// A sequenced step done on the depot's held stack (one of it, `advance`): the transitional item
/// a step on (its progress kept with it), or a result rolled from the pool. The held stack's
/// motion after; None, and nothing done, when the depot refused it.
#[must_use]
pub fn sequenced_step_on_depot(
    lv: &mut ServerLevel<'_>,
    depot: [i32; 3],
    count: u8,
    held: depot::Held,
    assembly: &sequenced::Assembly,
    progress: Option<&sequenced::Progress>,
) -> Option<depot::Held> {
    use sequenced::Advanced;
    let dim = lv.dim;
    let seed = lv.game_time() as u64 ^ (depot[0] as u64).wrapping_mul(0x9E37_79B9);
    let roll = || processing::Rng::new(seed).next_float();
    match assembly.advance(progress, roll) {
        Advanced::Done { item, count: n } => {
            results_on_depot(lv, depot, count, held, vec![(item, n)])
        }
        Advanced::Nothing => results_on_depot(lv, depot, count, held, Vec::new()),
        Advanced::Next {
            item,
            progress,
            fraction,
        } => {
            let mut stack = stacks::stack(&*lv.host, &item, 1)?;
            stacks::set_sequenced_progress(&mut stack, &progress.id, progress.step, fraction);
            // One held: it becomes the transitional item, centred; more: one goes to the first
            // free output, or drops above the depot.
            let angle = random_angle(lv, depot);
            // `applyToAllItems`: what stays held is centred (`setCenteredHeldItem`).
            let mut next = left_on_depot(held);
            let placed = if count == 1 {
                next = depot::Held {
                    angle,
                    locked: true,
                    ..held
                }
                .centred();
                if !lv.set_slots(depot, &[(0, Some(stack.clone()))]) {
                    return None;
                }
                true
            } else {
                let mut changes = vec![(0, lv.slot(depot, 0)?.shrink(1))];
                let free = depot::OUTPUTS.into_iter().find(|&i| lv.slot_free(depot, i));
                changes.extend(free.map(|i| (i, Some(stack.clone()))));
                if !lv.set_slots(depot, &changes) {
                    return None;
                }
                free.is_some()
            };
            crate::glue::advancements::pressed_on_depot(lv, depot, Some((&item, 1)));
            if !placed {
                let at = [
                    f64::from(depot[0]) + 0.5,
                    f64::from(depot[1] + 1),
                    f64::from(depot[2]) + 0.5,
                ];
                lv.spawn_stack(at, stack, [0.0; 3]);
            }
            with_world(|w| w.depot_changed(dim, depot));
            Some(next)
        }
    }
}

/// The rest of a depot's held stack after one of it was processed (`left`), centred.
fn left_on_depot(held: depot::Held) -> depot::Held {
    let mut left = held.centred();
    left.fan.clear();
    left
}

/// A processing result on a depot's held stack (`handleProcessingOnItem`): one of the stack
/// (all of it when it is one) becomes `results`: a single item is replaced by them (the first
/// held; the rest in the outputs); otherwise the rest stays held and the results go to the
/// outputs. What stays held is centred (`applyToAllItems`, `setCenteredHeldItem`); what finds
/// no room drops above the depot. The held stack's motion after; None, and nothing done, when the
/// depot refused it.
#[must_use]
pub fn results_on_depot(
    lv: &mut ServerLevel<'_>,
    depot: [i32; 3],
    count: u8,
    held: depot::Held,
    results: Vec<(String, u8)>,
) -> Option<depot::Held> {
    let dim = lv.dim;
    let single = count == 1;
    let angle = random_angle(lv, depot);
    // Java's deployer copies its results before `clearFanProcessingData`, the press after: a
    // single item's first result keeps what the caller left on `held`.
    let mut next = left_on_depot(held);
    let mut outputs = lv.room_slots(depot, depot::OUTPUTS)?;
    let before = outputs.clone();
    let stack = lv.slot(depot, 0);
    let host = &*lv.host;
    let mut rest = results.iter();
    let first = if single {
        match rest.next() {
            Some((first, n)) => {
                next = depot::Held {
                    angle,
                    locked: true,
                    ..held
                }
                .centred();
                stacks::stack(host, first, u32::from(*n))
            }
            None => None,
        }
    } else {
        stack.and_then(|s| s.shrink(1))
    };
    let mut dropped = Vec::new();
    for (i, n) in rest {
        let limit = stacks::limit(host, i);
        let left = processing::insert_stacked(&mut outputs, i, *n, limit);
        if left > 0 {
            dropped.push((i.clone(), left));
        }
    }
    let mut changes = vec![(0, first)];
    for (k, s) in outputs.iter().enumerate() {
        if before[k] != *s {
            changes.push((depot::OUTPUTS.start + k, stacks::from_slot(host, s)));
        }
    }
    if !lv.set_slots(depot, &changes) {
        return None;
    }
    crate::glue::advancements::pressed_on_depot(
        lv,
        depot,
        results.first().map(|(i, n)| (&**i, *n)),
    );
    for (i, n) in dropped {
        // Containers.dropItemStack at the depot's centre, half a block up.
        let at = [
            f64::from(depot[0]) + 0.5,
            f64::from(depot[1] + 1),
            f64::from(depot[2]) + 0.5,
        ];
        lv.spawn_items(at, &i, u32::from(n));
    }
    if results.is_empty() && single {
        with_world(|w| w.depot_put(dim, depot, None));
    }
    with_world(|w| w.depot_changed(dim, depot));
    Some(next)
}

/// A belt's results as items on it: the angle each comes to rest at (upright items face the
/// belt's way), unlocked (`BeltDeployerCallbacks`).
pub fn on_belt(lv: &ServerLevel<'_>, at: [i32; 3], outputs: Vec<belt::Item>) -> Vec<belt::Item> {
    outputs
        .into_iter()
        .map(|mut o| {
            o.locked = false;
            o.angle = if upright(&*lv.host, &o.item) {
                180
            } else {
                random_angle(lv, at)
            };
            o
        })
        .collect()
}
