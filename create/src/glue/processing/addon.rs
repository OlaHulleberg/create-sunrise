//! Other mods' machines over a belt segment or depot
//! (`create::api::processing::register_belt_processing`): Create's own dispatch
//! (`Subsystem::belt_process`, `DepotBehaviour`'s processing) asks them after its own machines.
//!
//! An answer is Create's `ProcessingResult`, with `Convert` standing for a callback that calls
//! `handleProcessingOnItem` with a `TransportedResult` and returns HOLD, as Create's press,
//! spout and deployer do. The stacks it is given are copied as the press copies them
//! (`BeltPressingCallbacks.whenItemHeld`): fan processing cleared; what stays held keeps the
//! item's motion and angle, unlocked; the outputs locked, at a new angle (upright ones at 180).

use super::super::logistics::{self, items};
use super::super::server::ServerLevel;
use super::super::world::with_world;
use crate::api::processing::{Process, ProcessFn, ProcessingQuery};
use crate::glue::names::Named as _;
use crate::platform::ItemStack;
use create_engine::{belt, depot};
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// Each registered block (`mymod:energiser`) and what it does with an item below it.
static PROCESSORS: RwLock<Vec<(String, ProcessFn)>> = RwLock::new(Vec::new());
/// Whether any block is registered, so a belt with none asks nothing more of the level.
static ANY: AtomicBool = AtomicBool::new(false);

/// Registers `block`'s processing, replacing any earlier function for it.
pub fn register(block: &str, process: ProcessFn) {
    let mut processors = PROCESSORS.write().unwrap_or_else(|e| e.into_inner());
    processors.retain(|(b, _)| b != block);
    processors.push((block.to_owned(), process));
    ANY.store(true, Ordering::Release);
}

pub(crate) fn process_fn(block: &str) -> Option<ProcessFn> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    PROCESSORS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(b, _)| b == block)
        .map(|(_, f)| *f)
}

/// The registered function of the block at `pos`, if any.
fn processor_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<ProcessFn> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let id = lv.block_state(pos)?.block().name(&*lv.host);
    process_fn(&id)
}

/// Whether another mod's registered machine stands at `pos` (two above a belt segment or
/// depot), so the item below it is offered to it.
pub fn is_processing(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    processor_at(lv, pos).is_some()
}

/// Asks the registered block at `above` about `stack` on the space at `pos`: the item as the
/// game holds it, and whether it is held there (`handleHeldItem`) or arriving
/// (`handleReceivedItem`). `None` when no block is registered there.
fn ask(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    above: [i32; 3],
    stack: ItemStack,
    locked: bool,
) -> Option<Process> {
    let f = processor_at(lv, above)?;
    let query = ProcessingQuery::new(&*lv.host, lv.level, pos, above, stack, locked);
    Some(f(&query))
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
    out.item = id;
    out.count = stack.count().min(255) as u8;
    out.progress = progress;
    out.fan.clear();
    out
}

/// The belt segment at `at` under another mod's registered block: its answer, in the engine's
/// terms. Called after Create's subsystems found nothing.
pub fn belt_process(
    lv: &ServerLevel<'_>,
    at: [i32; 3],
    above: [i32; 3],
    item: &belt::Item,
    locked: bool,
) -> Option<belt::Process> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let stack = logistics::belt_stack(lv, item)?;
    Some(match ask(lv, at, above, stack.clone(), locked)? {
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
        Process::Convert { held, outputs } => belt::Process::Convert {
            held: held.map(|s| belt_copy(lv, item, &s)),
            outputs: outputs
                .iter()
                .map(|s| {
                    let mut o = belt_copy(lv, item, s);
                    o.locked = true;
                    o.angle = output_angle(lv, at, &o.item);
                    o
                })
                .collect(),
        },
    })
}

/// The depot at `pos` under another mod's registered block (`DepotBehaviour.tick`): its answer
/// for the held stack. Called after Create's own machines, for a stack that has arrived.
pub fn depot_process(lv: &mut ServerLevel<'_>, pos: [i32; 3], above: [i32; 3]) {
    let dim = lv.dim;
    if !is_processing(lv, above) {
        return;
    }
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
    let Some(answer) = ask(lv, pos, above, stack.clone(), held.locked) else {
        return;
    };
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
    let Some(slots) = lv.slots(pos, depot::SLOTS) else {
        return;
    };
    let host = &*lv.host;
    let name = |s: &ItemStack| (items::key_of(host, s), s.count().min(255) as u8);
    let buffer: Vec<_> = slots[depot::OUTPUTS]
        .iter()
        .map(|s| s.as_ref().map(name))
        .collect();
    let Some(c) = depot::convert(
        &name(stack),
        held.as_ref().map(name),
        outputs.iter().map(name).collect(),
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
