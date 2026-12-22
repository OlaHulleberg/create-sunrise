//! Other mods' machines above or below a belt segment or depot
//! (`create::api::processing::register_belt_processing`): Create's own dispatch
//! (`Subsystem::belt_process`, `DepotBehaviour`'s processing) asks them after its own machines.
//!
//! An answer is Create's `ProcessingResult`, with `Convert` standing for a callback that calls
//! `handleProcessingOnItem` with a `TransportedResult` and returns HOLD, as Create's press,
//! spout and deployer do. The stacks it is given are copied as the press copies them
//! (`BeltPressingCallbacks.whenItemHeld`): fan processing cleared; what stays held keeps the
//! item's motion and angle, unlocked; the outputs locked, at a new angle (upright ones at 180).

use super::super::addon_calls::Role;
use super::super::logistics::{self, items};
use super::super::server::ServerLevel;
use super::super::world::with_world;
use crate::api::processing::{Process, ProcessFn, ProcessingQuery};
use crate::glue::names::Named as _;
use crate::platform::ItemStack;
use create_engine::belt::ProcessorSide;
use create_engine::{belt, depot};
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

static PROCESSORS: RwLock<Vec<(String, ProcessorSide, ProcessFn)>> = RwLock::new(Vec::new());
static ABOVE: AtomicBool = AtomicBool::new(false);
static BELOW: AtomicBool = AtomicBool::new(false);
/// Whether any block is registered, so a belt with none asks nothing more of the level.
static ANY: AtomicBool = AtomicBool::new(false);

/// Registers `block`'s processing, replacing any earlier function for it.
pub fn register(block: &str, side: ProcessorSide, process: ProcessFn) {
    let mut processors = PROCESSORS.write().unwrap_or_else(|e| e.into_inner());
    processors.retain(|(name, ..)| name != block);
    processors.push((block.to_owned(), side, process));
    Role::BeltProcessing.registered(block);
    ABOVE.store(
        processors
            .iter()
            .any(|entry| entry.1 == ProcessorSide::Above),
        Ordering::Release,
    );
    BELOW.store(
        processors
            .iter()
            .any(|entry| entry.1 == ProcessorSide::Below),
        Ordering::Release,
    );
    ANY.store(true, Ordering::Release);
}

pub(crate) fn process_fn(block: &str) -> Option<ProcessFn> {
    registration(block).map(|(_, process)| process)
}

fn registration(block: &str) -> Option<(ProcessorSide, ProcessFn)> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    PROCESSORS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(name, ..)| name == block)
        .map(|(_, side, process)| (*side, *process))
}

pub(crate) struct Processor {
    block: String,
    pos: [i32; 3],
    process: ProcessFn,
}

pub(crate) fn processor(lv: &ServerLevel<'_>, space: [i32; 3]) -> Option<Processor> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let find = |side: ProcessorSide| {
        let pos = side.position(space)?;
        let block = lv.block_state(pos)?.block().name(&*lv.host);
        let (registered, process) = registration(&block)?;
        (side == registered && !Role::BeltProcessing.dropped(&*block)).then_some(Processor {
            block,
            pos,
            process,
        })
    };
    ABOVE
        .load(Ordering::Acquire)
        .then(|| find(ProcessorSide::Above))
        .flatten()
        .or_else(|| {
            BELOW
                .load(Ordering::Acquire)
                .then(|| find(ProcessorSide::Below))
                .flatten()
        })
}

/// The machine's answer: [`Process::Pass`], as without a machine, when it panicked. The item stays
/// on its belt or depot then, so what the machine did with it is undone.
fn ask(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    machine: Processor,
    stack: ItemStack,
    locked: bool,
) -> Process {
    let level = lv.level;
    Role::BeltProcessing
        .commit(&mut *lv.host, &*machine.block, "process", |host| {
            let mut query = ProcessingQuery::new(host, level, pos, machine.pos, stack, locked);
            (machine.process)(&mut query)
        })
        .unwrap_or(Process::Pass)
}

/// The angle a machine's output comes to rest at: 180 for an upright item, else a random one
/// (`BeltPressingCallbacks`: `centered ? 180 : Create.RANDOM.nextInt(360)`).
fn output_angle(lv: &ServerLevel<'_>, at: [i32; 3], id: &str) -> i32 {
    if items::upright(&*lv.host, id) {
        180
    } else {
        items::random_angle(lv, at)
    }
}

/// `stack` as one of the engine's belt items copied from `base` (`TransportedItemStack.copy`):
/// its motion kept, its fan processing cleared, unlocked.
fn belt_copy(lv: &ServerLevel<'_>, base: &belt::Item, stack: &ItemStack) -> belt::Item {
    let (id, progress) = logistics::belt_name(&*lv.host, stack);
    let mut out = base.processing_copy();
    out.item = id.into();
    out.count = stack.count().min(255) as u8;
    out.progress = progress;
    out.fan.clear();
    out
}

/// The belt segment at `at` under another mod's registered block: its answer, in the engine's
/// terms. Called after Create's subsystems found nothing.
pub fn belt_process(
    lv: &mut ServerLevel<'_>,
    at: [i32; 3],
    machine: Processor,
    item: &belt::Item,
    locked: bool,
) -> Option<belt::Process> {
    let stack = logistics::belt_stack(lv, item)?;
    Some(match ask(lv, at, machine, stack.clone(), locked) {
        Process::Pass => belt::Process::Pass,
        Process::Hold => belt::Process::Hold,
        Process::Remove => belt::Process::Remove,
        // `TransportedResult.didntChangeFrom`: one output, the same stack, nothing held.
        Process::Convert {
            held: None,
            outputs,
        } if outputs.len() == 1
            && outputs[0].count() == stack.count()
            && items::key_of(&*lv.host, &outputs[0]) == items::key_of(&*lv.host, &stack) =>
        {
            belt::Process::Hold
        }
        Process::Convert { held, outputs } => {
            // In pieces of at most 255, the most one belt item counts: each piece of `held` is
            // put back as `held` is, to be asked again.
            let belt_item = |s: &ItemStack| items::pieces(s, u32::from(u8::MAX));
            let held = held
                .iter()
                .flat_map(belt_item)
                .map(|s| belt_copy(lv, item, &s))
                .collect();
            let outputs = outputs
                .iter()
                .flat_map(belt_item)
                .map(|s| {
                    let mut o = belt_copy(lv, item, &s);
                    o.locked = true;
                    o.angle = output_angle(lv, at, &o.item);
                    o
                })
                .collect();
            belt::Process::Convert { held, outputs }
        }
    })
}

/// The depot at `pos` under another mod's registered block (`DepotBehaviour.tick`): its answer
/// for the held stack. Called after Create's own machines, for a stack that has arrived.
pub fn depot_process(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(machine) = processor(lv, pos) else {
        return;
    };
    let Some(held) = with_world(|w| w.dims[dim].depots.get(&pos).copied().flatten()).flatten()
    else {
        return;
    };
    // `BeltProcessingBehaviour.isBlocked`, as for Create's own machines above the depot.
    if !held.locked && lv.processing_blocked(pos) {
        return;
    }
    let Some(stack) = lv.slot(pos, 0) else {
        return;
    };
    let state = lv.block_state(pos);
    let answer = ask(lv, pos, machine, stack.clone(), held.locked);
    // The function may have changed the level: its answer is for the depot and stack it was
    // asked about, and is not applied to another.
    let unchanged = lv.block_state(pos) == state
        && with_world(|w| w.dims[dim].depots.get(&pos).copied().flatten()).flatten() == Some(held)
        && lv.slot(pos, 0).is_some_and(|now| {
            now.count() == stack.count()
                && items::key_of(&*lv.host, &now) == items::key_of(&*lv.host, &stack)
        });
    if !unchanged {
        return;
    }
    // `heldItem.locked = result == HOLD`; a conversion is followed by HOLD.
    let lock = |locked: bool| {
        if locked == held.locked {
            return;
        }
        with_world(|w| {
            if let Some(Some(h)) = w.dims[dim].depots.get_mut(&pos) {
                h.locked = locked;
            }
            w.depot_changed(dim, pos);
        });
    };
    match answer {
        Process::Pass => lock(false),
        Process::Hold => lock(true),
        Process::Remove => {
            if items::set_slot(lv, pos, 0, None) {
                with_world(|w| w.depot_put(dim, pos, None));
            }
        }
        Process::Convert { held: out, outputs } => {
            convert_on_depot(lv, pos, held, &stack, out, outputs)
        }
    }
}

/// `DepotBehaviour.applyToAllItems` applying a conversion of the held stack `stack`
/// (`depot::convert`): the held output, else the first output, becomes the held stack, centred
/// (`setCenteredHeldItem`) and locked (the HOLD after it); the other outputs go into the output
/// slots, and what finds no room drops half a block above the depot. A result that leaves the
/// stack as it was only holds it.
fn convert_on_depot(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    before: depot::Held,
    stack: &ItemStack,
    held: Option<ItemStack>,
    outputs: Vec<ItemStack>,
) {
    let dim = lv.dim;
    let Some(buffer) = lv.room_slots(pos, depot::OUTPUTS) else {
        return;
    };
    let host = &*lv.host;
    let name = |s: &ItemStack| (items::key_of(host, s), s.count().min(255) as u8);
    // Pieces of at most the item's stack size, the most the depot's slots hold (Java's depot
    // holds any count). Past its first piece, `held` goes with the outputs.
    let slot = |s: &ItemStack| items::pieces(s, host.max_stack_size(s.item()).unwrap_or(64));
    let mut held = held.iter().flat_map(slot);
    let first = held.next();
    let outputs: Vec<_> = held
        .chain(outputs.iter().flat_map(slot))
        .map(|s| name(&s))
        .collect();
    let Some(c) = depot::convert(
        &name(stack),
        first.as_ref().map(name),
        outputs,
        &buffer,
        |id| items::stack_limit(host, id),
    ) else {
        if !before.locked {
            with_world(|w| {
                if let Some(Some(h)) = w.dims[dim].depots.get_mut(&pos) {
                    h.locked = true;
                }
                w.depot_changed(dim, pos);
            });
        }
        return;
    };
    let stack_of = |(id, n): &(String, u8)| items::stack_of(host, id, u32::from(*n));
    let mut changes = vec![(0usize, c.held.as_ref().and_then(stack_of))];
    for (k, s) in c.buffer.iter().enumerate() {
        if *s != buffer[k] {
            changes.push((depot::OUTPUTS.start + k, s.as_ref().and_then(stack_of)));
        }
    }
    let mut next = before;
    next.fan.clear();
    if c.first_output_held {
        next.angle = c
            .held
            .as_ref()
            .map_or(next.angle, |(id, _)| output_angle(lv, pos, id));
    }
    let next = c.held.as_ref().map(|_| depot::Held {
        locked: true,
        ..next.centred()
    });
    if !lv.set_slots(pos, &changes) {
        return;
    }
    with_world(|w| w.depot_put(dim, pos, next));
    let at = [
        f64::from(pos[0]) + 0.5,
        f64::from(pos[1]) + 1.0,
        f64::from(pos[2]) + 0.5,
    ];
    for (id, n) in c.dropped {
        lv.spawn_items(at, &id, u32::from(n));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::processing::{register_belt_processing, register_belt_processing_below};
    use crate::glue::server::update_all;
    use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::BlockState;
    use std::sync::OnceLock;

    const DEPOT: [i32; 3] = [0, 64, 0];
    const MACHINE: [i32; 3] = [0, 66, 0];
    const IDLE: &str = "mymod:energiser[lit=false]";
    const LIT: &str = "mymod:energiser[lit=true]";
    const DIAMOND: &str = "minecraft:diamond";
    const COAL: &str = "minecraft:coal";

    /// The state a test's machine writes.
    static WRITES: OnceLock<BlockState> = OnceLock::new();

    /// The level: `mymod:energiser`, doing `f`, at [`MACHINE`] over [`DEPOT`]; there, a depot
    /// holding `count` diamonds, unlocked.
    fn machine(f: ProcessFn, count: u32, test: impl FnOnce(&mut TestServer)) {
        let extra = [
            ("create:depot", 0),
            (IDLE, 0),
            (LIT, 1),
            ("mymod:cutter", 0),
        ];
        let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
            r.block_key("mymod:energiser");
            r.block_key("mymod:cutter");
        });
        s.whole_transactions = true;
        with_test_world(world, || {
            register_belt_processing("mymod:energiser", f).unwrap();
            s.hollow.insert(s.state(AIR));
            s.place(MACHINE, IDLE);
            s.container(DEPOT, "create:depot", depot::SLOTS);
            s.put_slot(DEPOT, 0, Some(s.stack(DIAMOND, count)));
            crate::glue::world::note_level(s.level().level, 0);
            with_world(|w| {
                w.dims[0]
                    .depots
                    .insert(DEPOT, Some(depot::Held::new(0, false)))
            });
            test(&mut s);
        });
    }

    /// Writes [`WRITES`] at `at` through the query's server.
    fn write(q: &mut ProcessingQuery<'_>, at: [i32; 3]) {
        let level = q.level();
        let state = *WRITES.get().unwrap();
        assert_eq!(
            level.set_block(q.host_mut(), at, state, update_all()),
            Ok(true)
        );
    }

    /// Lights up as it starts work on what it is asked about, and holds it.
    fn light_up(q: &mut ProcessingQuery<'_>) -> Process {
        let at = q.block_pos();
        write(q, at);
        Process::Hold
    }

    #[test]
    fn a_machine_changes_its_own_state_as_it_answers() {
        isolated_assembly(
            "glue::processing::addon::tests::a_machine_changes_its_own_state_as_it_answers",
            || {
                machine(light_up, 1, |s| {
                    WRITES.set(s.state(LIT)).unwrap();
                    depot_process(&mut s.level(), DEPOT);
                    assert_eq!(s.blocks[&MACHINE], s.state(LIT));
                    // Its answer is applied after: the stack is held.
                    let held = with_world(|w| w.dims[0].depots[&DEPOT]).flatten();
                    assert!(held.unwrap().locked);
                });
            },
        );
    }

    /// Takes the depot's stack out through its `ITEMS` handler, as a machine pulling its input
    /// in, and still answers `Hold` for it.
    fn take_it(q: &mut ProcessingQuery<'_>) -> Process {
        use crate::platform::{HostTransaction as _, ITEMS};
        let (level, at) = (q.level(), q.pos());
        let host = q.host_mut();
        let from = level.capability(host, &ITEMS, at, None).unwrap();
        let resource = from.resource(host, 0).unwrap();
        let taken = host.transaction(|host, tx| from.extract_at(host, tx, 0, &resource, 64));
        assert_eq!(taken, Ok(1));
        Process::Hold
    }

    #[test]
    fn an_answer_is_not_applied_to_a_stack_the_machine_took() {
        isolated_assembly(
            "glue::processing::addon::tests::an_answer_is_not_applied_to_a_stack_the_machine_took",
            || {
                machine(take_it, 1, |s| {
                    // The SDK's test host takes it out of the container alone.
                    s.whole_transactions = false;
                    depot_process(&mut s.level(), DEPOT);
                    assert_eq!(items::slot(&s.level(), DEPOT, 0), None);
                    // The `Hold` was for the diamond: nothing it held is locked.
                    let held = with_world(|w| w.dims[0].depots[&DEPOT]).flatten();
                    assert!(!held.unwrap().locked);
                });
            },
        );
    }

    /// Takes the depot's stack out through its `ITEMS` handler, as a machine pulling its input
    /// in, and still answers for it.
    fn take_and_answer(q: &mut ProcessingQuery<'_>) -> Process {
        let (at, item) = (q.pos(), crate::platform::ItemResource::of(q.item()));
        let taken = through_items(q, at, |from, host, tx| {
            from.extract_at(host, tx, 0, &item, 64).unwrap()
        });
        assert_eq!(taken, 1);
        Process::convert(items::stack_of(q.host(), COAL, 1), Vec::new())
    }

    #[test]
    fn an_answer_is_not_applied_to_a_depot_the_machine_emptied() {
        isolated_assembly(
            "glue::processing::addon::tests::an_answer_is_not_applied_to_a_depot_the_machine_emptied",
            || {
                machine(take_and_answer, 1, |s| {
                    depot_process(&mut s.level(), DEPOT);
                    assert_eq!(items::slot(&s.level(), DEPOT, 0), None);
                    // The coal was for the diamond.
                    assert_eq!(with_world(|w| w.dims[0].depots[&DEPOT]), Some(None));
                });
            },
        );
    }

    #[test]
    fn below_respects_priority_and_arrival_blockage() {
        isolated_assembly(
            "glue::processing::addon::tests::below_respects_priority_and_arrival_blockage",
            || {
                machine(
                    |_| Process::Pass,
                    1,
                    |server| {
                        server.whole_transactions = true;
                        let locked = || {
                            with_world(|world| world.dims[0].depots[&DEPOT])
                                .flatten()
                                .unwrap()
                                .locked
                        };
                        server.place([0, 63, 0], "mymod:cutter");
                        register_belt_processing_below("mymod:cutter", |query| {
                            assert_eq!(query.block_pos(), [0, 63, 0]);
                            if query.locked() {
                                Process::Remove
                            } else {
                                Process::Hold
                            }
                        })
                        .unwrap();
                        depot_process(&mut server.level(), DEPOT);
                        assert!(!locked());
                        server.place(MACHINE, AIR);
                        server.place([0, 65, 0], IDLE);
                        depot_process(&mut server.level(), DEPOT);
                        assert!(!locked());
                        server.place([0, 65, 0], AIR);
                        depot_process(&mut server.level(), DEPOT);
                        assert!(locked());
                        server.place([0, 65, 0], IDLE);
                        depot_process(&mut server.level(), DEPOT);
                        assert_eq!(items::slot(&server.level(), DEPOT, 0), None);
                    },
                );
            },
        );
    }

    #[test]
    fn registration_replaces_the_side_too() {
        isolated_assembly(
            "glue::processing::addon::tests::registration_replaces_the_side_too",
            || {
                machine(
                    |_| Process::Pass,
                    1,
                    |server| {
                        register_belt_processing_below("mymod:energiser", |_| Process::Remove)
                            .unwrap();
                        assert!(processor(&server.level(), DEPOT).is_none());
                        server.place([0, 63, 0], IDLE);
                        assert_eq!(processor(&server.level(), DEPOT).unwrap().pos, [0, 63, 0]);
                        register_belt_processing("mymod:energiser", |_| Process::Hold).unwrap();
                        assert_eq!(processor(&server.level(), DEPOT).unwrap().pos, MACHINE);
                        server.place(MACHINE, AIR);
                        assert!(processor(&server.level(), DEPOT).is_none());
                    },
                );
            },
        );
    }

    /// Whether `break_belt` was asked.
    static BROKE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Breaks the belt segment under it (writes [`WRITES`] there) as it holds the item.
    fn break_belt(q: &mut ProcessingQuery<'_>) -> Process {
        let at = q.pos();
        write(q, at);
        BROKE.store(true, std::sync::atomic::Ordering::Relaxed);
        Process::Hold
    }

    /// A motor turning a south belt of three with the machine `f` over its middle, two diamonds on
    /// it that reach the middle's centre the way the belt moves, ticked until `asked` is set and
    /// once more (with `held`, the notices of the machine's writes held until after each tick, as
    /// the game holds them); then `then` with the belt's controller.
    fn belt_under_machine(
        side: ProcessorSide,
        f: crate::api::processing::ProcessFn,
        held: bool,
        asked: &std::sync::atomic::AtomicBool,
        then: impl FnOnce(&mut TestServer, [i32; 3]),
    ) {
        use crate::glue::subsystem::Subsystem as _;
        use crate::glue::trains::test_server::{BELT, BELT_END, BELT_MIDDLE, MOTOR};
        use std::sync::atomic::Ordering::Relaxed;
        let extra = [(IDLE, 0), (LIT, 1), ("create:depot", 0)];
        let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
            r.block_key("mymod:energiser");
        });
        s.whole_transactions = true;
        with_test_world(world, || {
            match side {
                ProcessorSide::Above => register_belt_processing("mymod:energiser", f),
                ProcessorSide::Below => register_belt_processing_below("mymod:energiser", f),
            }
            .unwrap();
            s.hollow.insert(s.state(AIR));
            WRITES.set(s.state(AIR)).unwrap();
            let start = [0, 64, 0];
            for (p, name) in [
                ([-1, 64, 0], MOTOR),
                (start, BELT),
                ([0, 64, 1], BELT_MIDDLE),
                ([0, 64, 2], BELT_END),
            ] {
                let state = s.state(name);
                assert!(s.level().set_state(p, state, update_all()));
            }
            s.place(side.position([0, 64, 1]).unwrap(), IDLE);
            crate::glue::world::note_level(s.level().level, 0);
            empty_depot(&mut s, BESIDE);
            let tick = |s: &mut TestServer| {
                if held {
                    s.held_notices = Some(Vec::new());
                }
                with_world(|w| w.tick(0, &mut Vec::new()));
                crate::glue::logistics::Logistics.level_tick(&mut s.level());
                s.release_notices();
            };
            tick(&mut s);
            tick(&mut s);
            let speed = with_world(|w| {
                let facing = w.dims[0].belts[&start].segment.facing;
                belt::direction_aware_speed(w.speed(0, start).unwrap_or(0.0), facing)
            })
            .unwrap();
            assert_ne!(speed, 0.0, "the motor turns the belt");
            let mut diamonds = belt::Item::new(DIAMOND, 2, 0, false);
            diamonds.position = if speed > 0.0 { 0.3 } else { 2.7 };
            with_world(|w| w.read_belt_items(0, start, belt::Inventory::fresh(vec![diamonds])));
            for _ in 0..40 {
                tick(&mut s);
                if asked.load(Relaxed) {
                    break;
                }
            }
            assert!(asked.load(Relaxed), "the machine was asked");
            tick(&mut s);
            then(&mut s, start);
        });
    }

    #[test]
    fn lower_machine_holds_then_consumes_on_a_moving_belt() {
        isolated_assembly(
            "glue::processing::addon::tests::lower_machine_holds_then_consumes_on_a_moving_belt",
            || {
                static ARRIVED: AtomicBool = AtomicBool::new(false);
                belt_under_machine(
                    ProcessorSide::Below,
                    |query| {
                        assert_eq!(query.block_pos(), [0, 63, 1]);
                        assert_eq!(query.pos(), [0, 64, 1]);
                        assert_eq!(query.locked(), ARRIVED.swap(true, Ordering::Relaxed));
                        if query.locked() {
                            Process::Remove
                        } else {
                            Process::Hold
                        }
                    },
                    true,
                    &ARRIVED,
                    |_, start| {
                        assert!(
                            with_world(|world| world.dims[0].belts[&start]
                                .items
                                .to_save()
                                .items
                                .is_empty())
                            .unwrap()
                        );
                    },
                );
            },
        );
    }

    /// A belt carrying two diamonds, its machine breaking the segment under it as it holds them:
    /// they drop, as `BeltBlockEntity.destroy`'s `ejectAll` drops them. With `held`, the game
    /// tells Create of the break after the belt's turn, as it holds the notices of a mod's own
    /// writes (in game, so); else at once, during the turn.
    fn belt_broken_by_its_machine(held: bool) {
        belt_under_machine(ProcessorSide::Above, break_belt, held, &BROKE, |s, _| {
            assert_eq!(s.blocks[&[0, 64, 1]], s.state(AIR));
            // Only the diamonds are spawned items; the belt's connector is a block's loot.
            let diamonds: Vec<_> = s
                .dropped_items
                .iter()
                .filter(|(_, id)| id == DIAMOND)
                .collect();
            let spawned: u32 = s.dropped.iter().map(|(_, n)| n).sum();
            assert_eq!((diamonds.len(), spawned), (1, 2), "{:?}", s.dropped_items);
        });
    }

    /// What each insert of `put_on` reported.
    static PUT_ON: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
    /// Whether `put_on` was asked three times.
    static PUT_THRICE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Puts one of what it holds onto its own segment from above each time it is asked, during the
    /// belt's turn, as the belt's `ITEMS` handler does (`insertItem`), and holds the stack.
    fn put_on(q: &mut ProcessingQuery<'_>) -> Process {
        let at = q.pos();
        let id = q.item().item().name(q.host()).to_string();
        let mut lv =
            crate::glue::server::ServerLevel::new(q.host_mut(), "minecraft:overworld").unwrap();
        let left = crate::glue::logistics::put_on_from_above(&mut lv, at, &id, 1, None, false);
        let mut put_on = PUT_ON.lock().unwrap();
        put_on.push(1 - u32::from(left.unwrap()));
        if put_on.len() >= 3 {
            PUT_THRICE.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Process::Hold
    }

    #[test]
    fn a_stack_its_machine_puts_on_the_belt_in_its_turn_waits_to_go_on() {
        isolated_assembly(
            "glue::processing::addon::tests::a_stack_its_machine_puts_on_the_belt_in_its_turn_waits_to_go_on",
            || {
                belt_under_machine(
                    ProcessorSide::Above,
                    put_on,
                    true,
                    &PUT_THRICE,
                    |_, start| {
                        // `canInsertAt` on the live belt: the first is put on; the next ones find it
                        // still where it went on, held up behind the diamonds.
                        let put = PUT_ON.lock().unwrap().clone();
                        assert_eq!(put[..3], [1, 0, 0], "{put:?}");
                        let on: Vec<_> =
                            with_world(|w| w.dims[0].belts[&start].items.to_save().items)
                                .unwrap()
                                .into_iter()
                                .map(|i| (i.item.to_string(), i.count))
                                .collect();
                        let mut on = on;
                        on.sort();
                        assert_eq!(on, [(DIAMOND.to_owned(), 1), (DIAMOND.to_owned(), 2)]);
                    },
                );
            },
        );
    }

    #[test]
    fn a_belt_its_machine_breaks_drops_its_items_told_after_its_turn() {
        isolated_assembly(
            "glue::processing::addon::tests::a_belt_its_machine_breaks_drops_its_items_told_after_its_turn",
            || belt_broken_by_its_machine(true),
        );
    }

    #[test]
    fn a_belt_its_machine_breaks_drops_its_items_told_during_its_turn() {
        isolated_assembly(
            "glue::processing::addon::tests::a_belt_its_machine_breaks_drops_its_items_told_during_its_turn",
            || belt_broken_by_its_machine(false),
        );
    }

    /// Keeps 300 diamonds and puts out a coal: more than one belt item counts.
    fn heap(q: &mut ProcessingQuery<'_>) -> Process {
        let held = items::with_count(q.item(), 300);
        let coal = items::stack_of(q.host(), COAL, 1);
        Process::convert(held, coal.into_iter().collect())
    }

    #[test]
    fn a_belt_stack_of_more_than_255_is_split_not_cut() {
        isolated_assembly(
            "glue::processing::addon::tests::a_belt_stack_of_more_than_255_is_split_not_cut",
            || {
                machine(heap, 1, |s| {
                    let item = belt::Item::new(DIAMOND, 1, 90, false);
                    let at = [0, 64, 0];
                    let machine = processor(&s.level(), at).unwrap();
                    let answer = belt_process(&mut s.level(), at, machine, &item, true);
                    let Some(belt::Process::Convert { held, outputs }) = answer else {
                        panic!("{answer:?}");
                    };
                    // Every piece of the held stack stays as held does, unlocked at the
                    // item's angle; the coal is an output.
                    let held: Vec<_> = held
                        .iter()
                        .map(|h| (h.item.as_str(), h.count, h.locked, h.angle))
                        .collect();
                    assert_eq!(held, [(DIAMOND, 255, false, 90), (DIAMOND, 45, false, 90)]);
                    let out: Vec<_> = outputs
                        .iter()
                        .map(|o| (o.item.as_str(), o.count, o.locked))
                        .collect();
                    assert_eq!(out, [(COAL, 1, true)]);
                });
            },
        );
    }

    #[test]
    fn a_stack_is_cut_into_pieces_of_at_most_255() {
        let (s, world) = TestServer::with_carts(&[], |_| {});
        with_test_world(world, || {
            let counts = |n| {
                items::pieces(&s.stack(DIAMOND, n), 255)
                    .iter()
                    .map(ItemStack::count)
                    .collect::<Vec<_>>()
            };
            assert_eq!(counts(5), [5]);
            assert_eq!(counts(255), [255]);
            assert_eq!(counts(256), [255, 1]);
            assert_eq!(counts(600), [255, 255, 90]);
        });
    }

    #[test]
    fn below_registration_refuses_block_acting_as_create() {
        isolated_assembly(
            "glue::processing::addon::tests::below_registration_refuses_block_acting_as_create",
            || {
                use crate::api::processing::RegisterProcessingError;
                let _ = TestServer::with_carts(&[], |registrar| {
                    assert_eq!(
                        crate::glue::states::add_alias(
                            registrar,
                            "mymod:copper_shaft",
                            create_engine::Block::Shaft
                        ),
                        Ok(())
                    );
                });
                assert_eq!(
                    register_belt_processing_below("mymod:copper_shaft", |_| Process::Pass),
                    Err(RegisterProcessingError::ActsAsCreate {
                        block: "mymod:copper_shaft".into()
                    })
                );
            },
        );
    }

    #[test]
    fn above_and_below_flags_update_on_side_switch() {
        isolated_assembly(
            "glue::processing::addon::tests::above_and_below_flags_update_on_side_switch",
            || {
                assert!(!ANY.load(Ordering::Acquire));
                assert!(!ABOVE.load(Ordering::Acquire));
                assert!(!BELOW.load(Ordering::Acquire));

                register_belt_processing_below("mymod:energiser", |_| Process::Hold).unwrap();
                assert!(ANY.load(Ordering::Acquire));
                assert!(!ABOVE.load(Ordering::Acquire));
                assert!(BELOW.load(Ordering::Acquire));

                register_belt_processing("mymod:energiser", |_| Process::Hold).unwrap();
                assert!(ABOVE.load(Ordering::Acquire));
                assert!(!BELOW.load(Ordering::Acquire));

                register_belt_processing_below("mymod:cutter", |_| Process::Pass).unwrap();
                assert!(ABOVE.load(Ordering::Acquire));
                assert!(BELOW.load(Ordering::Acquire));

                register_belt_processing_below("mymod:energiser", |_| Process::Hold).unwrap();
                assert!(!ABOVE.load(Ordering::Acquire));
                assert!(BELOW.load(Ordering::Acquire));
            },
        );
    }

    fn run_belt_priority_probe(upper_block: &str) {
        use crate::glue::subsystem::Subsystem as _;
        use crate::glue::trains::test_server::{BELT, BELT_END, BELT_MIDDLE, MOTOR};
        use std::sync::atomic::Ordering::Relaxed;
        static BELOW_ASKED: AtomicBool = AtomicBool::new(false);
        let extra = [(IDLE, 0), ("mymod:cutter", 0)];
        let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
            r.block_key("mymod:energiser");
            r.block_key("mymod:cutter");
        });
        with_test_world(world, || {
            register_belt_processing_below("mymod:cutter", |_| {
                BELOW_ASKED.store(true, Relaxed);
                Process::Hold
            })
            .unwrap();
            s.hollow.insert(s.state(AIR));
            let start = [0, 64, 0];
            for (p, name) in [
                ([-1, 64, 0], MOTOR),
                (start, BELT),
                ([0, 64, 1], BELT_MIDDLE),
                ([0, 64, 2], BELT_END),
            ] {
                let state = s.state(name);
                assert!(s.level().set_state(p, state, update_all()));
            }
            s.place([0, 66, 1], upper_block);
            s.place([0, 63, 1], "mymod:cutter");
            let tick = |s: &mut TestServer| {
                with_world(|w| w.tick(0, &mut Vec::new()));
                crate::glue::logistics::Logistics.level_tick(&mut s.level());
            };
            tick(&mut s);
            tick(&mut s);
            let speed = with_world(|w| {
                let facing = w.dims[0].belts[&start].segment.facing;
                belt::direction_aware_speed(w.speed(0, start).unwrap_or(0.0), facing)
            })
            .unwrap();
            let mut diamonds = belt::Item::new(DIAMOND, 2, 0, false);
            diamonds.position = if speed > 0.0 { 0.3 } else { 2.7 };
            with_world(|w| w.read_belt_items(0, start, belt::Inventory::fresh(vec![diamonds])));
            for _ in 0..40 {
                tick(&mut s);
            }
            assert!(!BELOW_ASKED.load(Relaxed));
            assert!(
                with_world(|w| w.dims[0].belts[&start]
                    .items
                    .items
                    .iter()
                    .all(|item| !item.locked))
                .unwrap()
            );
        });
    }

    #[test]
    fn upper_addon_pass_takes_priority_over_below_belt_on_a_belt() {
        isolated_assembly(
            "glue::processing::addon::tests::upper_addon_pass_takes_priority_over_below_belt_on_a_belt",
            || {
                static ABOVE_ASKED: AtomicBool = AtomicBool::new(false);
                register_belt_processing("mymod:energiser", |_| {
                    ABOVE_ASKED.store(true, Ordering::Relaxed);
                    Process::Pass
                })
                .unwrap();
                run_belt_priority_probe(IDLE);
                assert!(ABOVE_ASKED.load(Ordering::Relaxed));
            },
        );
    }

    #[test]
    fn create_upper_machine_takes_priority_over_below_belt() {
        isolated_assembly(
            "glue::processing::addon::tests::create_upper_machine_takes_priority_over_below_belt",
            || {
                run_belt_priority_probe(crate::glue::trains::test_server::DEPLOYER);
            },
        );
    }

    #[test]
    fn breaking_below_belt_machine_unlocks_held_belt_item() {
        isolated_assembly(
            "glue::processing::addon::tests::breaking_below_belt_machine_unlocks_held_belt_item",
            || {
                use crate::glue::subsystem::Subsystem as _;
                static HELD: AtomicBool = AtomicBool::new(false);
                belt_under_machine(
                    ProcessorSide::Below,
                    |_| {
                        HELD.store(true, Ordering::Relaxed);
                        Process::Hold
                    },
                    true,
                    &HELD,
                    |server, start| {
                        let locked = || {
                            with_world(|w| w.dims[0].belts[&start].items.items[0].locked).unwrap()
                        };
                        assert!(locked());
                        server.place([0, 63, 1], AIR);
                        with_world(|w| w.tick(0, &mut Vec::new()));
                        crate::glue::logistics::Logistics.level_tick(&mut server.level());
                        assert!(!locked());
                    },
                );
            },
        );
    }

    #[test]
    fn lower_machine_converts_on_a_moving_belt() {
        isolated_assembly(
            "glue::processing::addon::tests::lower_machine_converts_on_a_moving_belt",
            || {
                static CONVERTED: AtomicBool = AtomicBool::new(false);
                fn convert_below(query: &mut ProcessingQuery<'_>) -> Process {
                    if query.item().item().name(query.host()) != DIAMOND {
                        return Process::Pass;
                    }
                    if !query.locked() {
                        return Process::Hold;
                    }
                    CONVERTED.store(true, Ordering::Relaxed);
                    Process::convert(
                        None,
                        items::stack_of(query.host(), COAL, 1).into_iter().collect(),
                    )
                }
                belt_under_machine(
                    ProcessorSide::Below,
                    convert_below,
                    true,
                    &CONVERTED,
                    |_, start| {
                        let items: Vec<_> =
                            with_world(|w| w.dims[0].belts[&start].items.to_save().items)
                                .unwrap()
                                .into_iter()
                                .map(|item| (item.item.to_string(), item.count, item.locked))
                                .collect();
                        assert_eq!(items, [(COAL.to_owned(), 1, false)]);
                    },
                );
            },
        );
    }

    #[test]
    fn lower_machine_converts_on_a_depot() {
        isolated_assembly(
            "glue::processing::addon::tests::lower_machine_converts_on_a_depot",
            || {
                let extra = [("create:depot", 0), ("mymod:cutter", 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    r.block_key("mymod:cutter");
                });
                s.whole_transactions = true;
                with_test_world(world, || {
                    register_belt_processing_below("mymod:cutter", |query| {
                        let held = items::stack_of(query.host(), DIAMOND, 1);
                        let out = items::stack_of(query.host(), COAL, 1).into_iter().collect();
                        Process::convert(held, out)
                    })
                    .unwrap();
                    s.hollow.insert(s.state(AIR));
                    s.place([0, 63, 0], "mymod:cutter");
                    s.container(DEPOT, "create:depot", depot::SLOTS);
                    s.put_slot(DEPOT, 0, Some(s.stack(DIAMOND, 2)));
                    with_world(|w| {
                        w.dims[0]
                            .depots
                            .insert(DEPOT, Some(depot::Held::new(0, false)))
                    });
                    depot_process(&mut s.level(), DEPOT);
                    assert_eq!(items::slot(&s.level(), DEPOT, 0), Some(s.stack(DIAMOND, 1)));
                    assert_eq!(
                        items::slot(&s.level(), DEPOT, depot::OUTPUTS.start as u32),
                        Some(s.stack(COAL, 1))
                    );
                    // Past an unknown item in the first output.
                    let first = (DEPOT, depot::OUTPUTS.start as u32);
                    s.put_slot(DEPOT, depot::OUTPUTS.start, None);
                    s.unknown_slots.insert(first);
                    s.put_slot(DEPOT, 0, Some(s.stack(DIAMOND, 2)));
                    depot_process(&mut s.level(), DEPOT);
                    assert_eq!(items::slot(&s.level(), DEPOT, 0), Some(s.stack(DIAMOND, 1)));
                    let next = items::slot(&s.level(), DEPOT, first.1 + 1);
                    assert_eq!(next, Some(s.stack(COAL, 1)));
                    assert!(s.unknown_slots.contains(&first));
                });
            },
        );
    }

    #[test]
    fn a_panicking_machine_leaves_the_stack_to_the_next_one() {
        isolated_assembly(
            "glue::processing::addon::tests::a_panicking_machine_leaves_the_stack_to_the_next_one",
            || {
                static ASKED: AtomicBool = AtomicBool::new(false);
                machine(
                    |_| {
                        assert!(!ASKED.swap(true, Ordering::Relaxed), "asked again");
                        panic!("boom")
                    },
                    3,
                    |s| {
                        with_world(|w| {
                            w.dims[0].depots.insert(
                                DEPOT,
                                Some(depot::Held {
                                    locked: true,
                                    ..depot::Held::new(0, false)
                                }),
                            )
                        });
                        let locked = || {
                            let held = with_world(|w| w.dims[0].depots[&DEPOT]).flatten();
                            held.unwrap().locked
                        };
                        depot_process(&mut s.level(), DEPOT);
                        assert!(ASKED.load(Ordering::Relaxed));
                        assert!(!locked(), "let go, as by a machine that passes");
                        assert_eq!(items::slot(&s.level(), DEPOT, 0), Some(s.stack(DIAMOND, 3)));
                        s.place([0, 63, 0], "mymod:cutter");
                        register_belt_processing_below("mymod:cutter", |_| Process::Hold).unwrap();
                        depot_process(&mut s.level(), DEPOT);
                        assert!(locked(), "the machine below has its turn");
                    },
                );
            },
        );
    }

    #[test]
    fn a_panicking_machine_lets_a_moving_belt_carry_on() {
        isolated_assembly(
            "glue::processing::addon::tests::a_panicking_machine_lets_a_moving_belt_carry_on",
            || {
                static ASKED: AtomicBool = AtomicBool::new(false);
                belt_under_machine(
                    ProcessorSide::Below,
                    |_| {
                        ASKED.store(true, Ordering::Relaxed);
                        panic!("boom")
                    },
                    true,
                    &ASKED,
                    |_, start| {
                        let items = with_world(|w| w.dims[0].belts[&start].items.to_save().items);
                        let items: Vec<_> = items
                            .unwrap()
                            .into_iter()
                            .map(|item| (item.item.to_string(), item.count, item.locked))
                            .collect();
                        assert_eq!(items, [(DIAMOND.to_owned(), 2, false)]);
                    },
                );
            },
        );
    }

    /// A depot for a machine to write to: beside [`DEPOT`], and beside the middle of
    /// `belt_under_machine`'s belt.
    const BESIDE: [i32; 3] = [1, 64, 1];

    fn empty_depot(s: &mut TestServer, at: [i32; 3]) {
        s.container(at, "create:depot", depot::SLOTS);
        with_world(|w| w.dims[0].depots.insert(at, None));
    }

    /// What the `ITEMS` handler of the block at `at` answers `f`, as another mod asks it.
    fn through_items(
        q: &mut ProcessingQuery<'_>,
        at: [i32; 3],
        f: impl FnOnce(
            &dyn crate::platform::ResourceHandler<crate::platform::ItemResource>,
            &mut dyn crate::platform::ServerHost,
            &crate::platform::TransactionContext,
        ) -> u32,
    ) -> u32 {
        use crate::platform::HostTransaction as _;
        let level = q.level();
        let side = crate::platform::BlockSide {
            level,
            pos: at,
            side: Some(crate::platform::Direction::Up),
        };
        let state = level.block_state(q.host(), at).unwrap();
        let items = logistics::item_handler(side, state).unwrap();
        q.host_mut()
            .transaction(|host, tx| Ok::<_, ()>(f(&*items, host, tx)))
            .unwrap()
    }

    fn put(q: &mut ProcessingQuery<'_>, at: [i32; 3]) -> u32 {
        let stack = q.item().clone();
        let item = crate::platform::ItemResource::of(&stack);
        through_items(q, at, |to, host, tx| {
            to.insert_at(host, tx, 0, &item, stack.count()).unwrap()
        })
    }

    /// The diamonds in the held slot of the depot at `at`, and whether the engine has it hold any.
    fn on_depot(s: &mut TestServer, at: [i32; 3]) -> (u32, bool) {
        let n = items::slot(&s.level(), at, 0).map_or(0, |stack| stack.count());
        let held = with_world(|w| w.dims[0].depots[&at]).flatten();
        (n, held.is_some())
    }

    /// Moves the stack it is asked about from its depot to the one beside it.
    fn carry_over(q: &mut ProcessingQuery<'_>) {
        let (at, stack) = (q.pos(), q.item().clone());
        let item = crate::platform::ItemResource::of(&stack);
        let taken = through_items(q, at, |from, host, tx| {
            from.extract_at(host, tx, 0, &item, stack.count()).unwrap()
        });
        assert_eq!((taken, put(q, BESIDE)), (3, 3));
    }

    #[test]
    fn what_a_machine_wrote_before_it_panicked_is_undone_on_a_depot() {
        isolated_assembly(
            "glue::processing::addon::tests::what_a_machine_wrote_before_it_panicked_is_undone_on_a_depot",
            || {
                fn bad(q: &mut ProcessingQuery<'_>) -> Process {
                    carry_over(q);
                    panic!("boom")
                }
                fn good(q: &mut ProcessingQuery<'_>) -> Process {
                    carry_over(q);
                    Process::Remove
                }
                machine(bad, 3, |s| {
                    empty_depot(s, BESIDE);
                    let before = with_world(|w| w.dims[0].depots[&DEPOT]);
                    depot_process(&mut s.level(), DEPOT);
                    assert!(Role::BeltProcessing.dropped("mymod:energiser"));
                    assert_eq!(on_depot(s, DEPOT), (3, true));
                    assert_eq!(with_world(|w| w.dims[0].depots[&DEPOT]), before);
                    assert_eq!(on_depot(s, BESIDE), (0, false));

                    register_belt_processing("mymod:energiser", good).unwrap();
                    depot_process(&mut s.level(), DEPOT);
                    assert_eq!(on_depot(s, DEPOT), (0, false));
                    assert_eq!(on_depot(s, BESIDE), (3, true));
                });
            },
        );
    }

    /// The stacks on the belt of `belt_under_machine`, those waiting to go on too.
    fn on_belt(start: [i32; 3]) -> Vec<(String, u8, bool)> {
        let items = with_world(|w| w.dims[0].belts[&start].items.to_save().items).unwrap();
        items
            .into_iter()
            .map(|i| (i.item.to_string(), i.count, i.locked))
            .collect()
    }

    #[test]
    fn what_a_machine_put_on_its_belt_before_it_panicked_is_undone() {
        isolated_assembly(
            "glue::processing::addon::tests::what_a_machine_put_on_its_belt_before_it_panicked_is_undone",
            || {
                static ASKED: AtomicBool = AtomicBool::new(false);
                static PUT: std::sync::Mutex<[u32; 2]> = std::sync::Mutex::new([0; 2]);
                belt_under_machine(
                    ProcessorSide::Above,
                    |q| {
                        let on = q.pos();
                        *PUT.lock().unwrap() = [put(q, on), put(q, BESIDE)];
                        ASKED.store(true, Ordering::Relaxed);
                        panic!("boom")
                    },
                    true,
                    &ASKED,
                    |s, start| {
                        assert_eq!(*PUT.lock().unwrap(), [2, 2]);
                        assert_eq!(on_belt(start), [(DIAMOND.to_owned(), 2, false)]);
                        assert_eq!(on_depot(s, BESIDE), (0, false));
                        assert!(with_world(|w| w.dims[0].belt_drops.is_empty()).unwrap());
                        assert!(s.dropped.is_empty(), "{:?}", s.dropped);
                    },
                );
            },
        );
    }

    #[test]
    fn what_a_machine_put_on_its_belt_stays_with_its_answer() {
        isolated_assembly(
            "glue::processing::addon::tests::what_a_machine_put_on_its_belt_stays_with_its_answer",
            || {
                static ASKED: AtomicBool = AtomicBool::new(false);
                belt_under_machine(
                    ProcessorSide::Above,
                    |q| {
                        if ASKED.swap(true, Ordering::Relaxed) {
                            return Process::Pass;
                        }
                        let on = q.pos();
                        assert_eq!([put(q, on), put(q, BESIDE)], [2, 2]);
                        Process::convert(
                            None,
                            items::stack_of(q.host(), COAL, 1).into_iter().collect(),
                        )
                    },
                    true,
                    &ASKED,
                    |s, start| {
                        let mut on: Vec<_> =
                            on_belt(start).into_iter().map(|(i, n, _)| (i, n)).collect();
                        on.sort();
                        assert_eq!(on, [(COAL.to_owned(), 1), (DIAMOND.to_owned(), 2)]);
                        assert_eq!(on_depot(s, BESIDE), (2, true));
                    },
                );
            },
        );
    }
}
