//! Clockwork bearings, rope pulleys and elevators (`lifts.rs` in the engine): their structures
//! leave the world while they run and come back where they stop; clients draw each from its
//! block's data (`draw`), told when it starts, stops or changes speed. Redstone and elevator
//! contacts: their signals, placement and lights; an elevator contact's floor names (made up as
//! Create's `initNames` does, edited on its screen), door setting and the floor its column's
//! elevator last passed or reached (`broadcastFloorData`). Saved under `create_lifts` and
//! `create_contacts`.
//!
//! An elevator's sliding doors open at the floor it is called to on the sides that floor's
//! contact's door control lets open (`SlidingDoorMovementBehaviour`, `DoorControlBehaviour`),
//! and follow a door control changed while it stands there.
//!
//! A redstone contact placed or wrenched to face an elevator column is that column's elevator
//! contact, and an elevator contact wrenched away from it (or up or down) a redstone contact
//! again (`RedstoneContactItem.getPlacementState`, `onWrenched`).
//!
//! An elevator's contraption controls show its column's floors (`FLOORS`, sent as
//! `ElevatorContraption.tickStorage` sends them) and call the floor a click picks
//! (`elevator_controls_clicked`).

use super::super::persist;
use super::super::server::{ServerLevel, UPDATE_CLIENTS, update_all};
use super::super::states;
use super::super::trains::doors::Asked;
use super::super::world::with_world;
use super::colliders::{self, Owner};
use super::{
    Names, actors, add, clicker, create_info, dir_name, draw, found, in_click_level, state_of_text,
    state_with, take_blocks,
};
use crate::glue::config;
use crate::glue::names::Named as _;
use crate::platform::{
    BlockPart, BlockSignalEvent, BlockState, BlockUpdateFlags, Compound, InteractionResult,
    IsSignalSourceEvent, LevelHost, Registrar, StateForPlacementEvent, Tag, UseItemOnEvent,
};
use create_engine::Block;
use create_engine::actors::Carried;
use create_engine::bearing::Assembly;
use create_engine::block_use;
use create_engine::collider::Pose;
use create_engine::contraption::Steadies;
use create_engine::kinetics::{Axis, Dir};
use create_engine::lifts::Held;
use create_engine::pos::saturating_sub;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// An elevator column's floors.
type Floors = Vec<create_engine::elevator::Floor>;

/// A clock's hands' degrees a tick.
type HandSpeeds = (f32, f32);

/// A saved structure, and its elevator column's floor call.
pub(super) type Saved = (
    [i32; 3],
    Held,
    Option<(create_engine::elevator::ColumnKey, i32)>,
);

thread_local! {
    /// Elevators that moved since they were put together (`firstMovement` is over).
    static ELEVATOR_MOVED: RefCell<std::collections::HashSet<(usize, [i32; 3])>> =
        RefCell::new(std::collections::HashSet::new());
    /// What the sliding doors of each elevator were last asked to be.
    static DOORS: RefCell<HashMap<(usize, [i32; 3]), Asked>> = RefCell::new(HashMap::new());
    /// What running rope pulleys, elevators and clocks carry besides their blocks
    /// (`Contraption.actors`, glue, controls; storage is kept apart), by dimension and pulley or
    /// bearing; only those whose structure has any.
    static PULLEY_CARRIED: RefCell<HashMap<(usize, [i32; 3]), Carried>> =
        RefCell::new(HashMap::new());
    /// What a clock's minute hand carries; its hour hand's is in `PULLEY_CARRIED`.
    static MINUTE_CARRIED: RefCell<HashMap<(usize, [i32; 3]), Carried>> =
        RefCell::new(HashMap::new());
    /// The degrees a tick each running clock's hands were last shown turning at.
    static CLOCK_SHOWN: RefCell<HashMap<(usize, [i32; 3]), HandSpeeds>> =
        RefCell::new(HashMap::new());
    /// The height in its column each running elevator's contact last passed
    /// (`ContactMovementBehaviour.visitNewPosition`).
    static VISITED: RefCell<HashMap<(usize, [i32; 3]), i32>> = RefCell::new(HashMap::new());
    /// The floors each running elevator's clients were last told of (`ElevatorFloorListPacket`).
    static FLOORS_SENT: RefCell<HashMap<(usize, [i32; 3]), Floors>> =
        RefCell::new(HashMap::new());
}

/// The key in a running rope pulley's saved structure naming the other mod's pulley block whose
/// rope and magnet it hangs (`register_rope_pulley`); none for Create's own.
const ROPE_FAMILY: &str = "rope_family";
/// The key in a running clock's saved structure for what its minute hand carries.
const MINUTE: &str = "minute";
/// The key in a running elevator's saved structure for what its doors were last asked to be.
const DOORS_ASKED: &str = "doors";

/// The key in an elevator pulley's data under which its column's floors are, for its
/// contraption controls (`ElevatorContraption.namesList`): each floor's height, short and long
/// name.
pub const FLOORS: &str = "Floors";

pub(super) fn forget() {
    super::ropes::forget();
    ELEVATOR_MOVED.with_borrow_mut(std::collections::HashSet::clear);
    DOORS.with_borrow_mut(HashMap::clear);
    PULLEY_CARRIED.with_borrow_mut(HashMap::clear);
    MINUTE_CARRIED.with_borrow_mut(HashMap::clear);
    CLOCK_SHOWN.with_borrow_mut(HashMap::clear);
    VISITED.with_borrow_mut(HashMap::clear);
    FLOORS_SENT.with_borrow_mut(HashMap::clear);
}

pub(super) fn register(r: &mut dyn Registrar) {
    // Other mods' pulleys register their pairs after Create.
    super::ropes::clear();
    for b in [
        Block::ClockworkBearing,
        Block::RopePulley,
        Block::ElevatorPulley,
    ] {
        super::super::states::block_part(r, b, LiftPart(b));
    }
    super::super::states::block_part(r, Block::RedstoneContact, ContactPart);
    super::super::states::block_part(r, Block::ElevatorContact, ContactPart);
}

/// `DimensionType.natural`: the overworld's clocks, not the Nether's and the End's (they run 24
/// times as fast). The API reads no dimension type, so, as the display sources do, only the
/// overworld (engine level 0) counts: a mod dimension that is natural in Create is read as not.
fn natural(dim: usize) -> bool {
    dim == 0
}

fn below(p: [i32; 3], n: i32) -> [i32; 3] {
    saturating_sub(p, [0, n, 0])
}

/// `KineticBlockEntity.getSpeed` of the kinetic block at `pos`: 0 while its network is
/// overstressed.
fn speed(dim: usize, pos: [i32; 3]) -> f32 {
    with_world(|w| w.speed(dim, pos)).flatten().unwrap_or(0.0)
}

/// `KineticBlockEntity.getTheoreticalSpeed` of the kinetic block at `pos`: its `speed` field,
/// which overstress leaves ([`speed`] is `getSpeed`).
fn theoretical(dim: usize, pos: [i32; 3]) -> f32 {
    with_world(|w| w.theoretical(dim, pos))
        .flatten()
        .unwrap_or(0.0)
}

/// Blocks a structure took go back: each where it was, or dropped where something else took
/// its place (`Contraption.addBlocksToWorld`); a cell `written` since its anchor went is left as
/// it is. The cells its blocks went back to, the only ones whose carried contents go back.
fn lift_put_back(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    origin: [i32; 3],
    blocks: &[([i32; 3], u32)],
    written: &HashSet<[i32; 3]>,
) -> HashSet<[i32; 3]> {
    let place = |o| add(origin, o);
    let planned: HashSet<[i32; 3]> = blocks.iter().map(|(p, _)| *p).collect();
    actors::expect_back(lv, key, place, |p| planned.contains(&p));
    super::log::touch(lv.dim, [key]);
    let landed = super::put_back_over(lv, blocks, written);
    // A clock's hour and minute hands are two structures.
    let placed = Pose::translated(origin.map(f64::from));
    for n in 0..2 {
        colliders::lift_riders(lv, Owner::Anchor(key, n), placed);
    }
    landed
}

/// `Block.UPDATE_CLIENTS | Block.UPDATE_MOVE_BY_PISTON`: how a rope pulley's rope and magnet are
/// written, assembling and stopping (`PulleyBlockEntity.removeRopes`, `disassemble`). Unlike
/// the structure's own cells it has no `KNOWN_SHAPE`.
fn rope_flags() -> BlockUpdateFlags {
    UPDATE_CLIENTS | BlockUpdateFlags::MOVE_BY_PISTON
}

/// The pulley block whose rope and magnet the rope pulley at `pos` hangs: `None` for Create's
/// own, else the other mod's pulley block there (`register_rope_pulley`; only such a block acts
/// as Create's rope pulley).
fn family_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<String> {
    lv.block_name(pos).filter(|n| !n.starts_with("create:"))
}

/// Whether the block at `p` is the rope or magnet of `parts`, and if so whether it is
/// waterlogged.
fn rope_waterlogged(
    lv: &ServerLevel<'_>,
    p: [i32; 3],
    parts: &super::ropes::Parts,
) -> Option<bool> {
    let state = lv.block_state(p)?;
    if state.block() != parts.rope && state.block() != parts.magnet {
        return None;
    }
    lv.name_props(p)
        .map(|(_, props)| super::flag(&props, "waterlogged"))
}

/// How much of its own rope and magnet hangs under the pulley at `pos` (`assemble`'s scan,
/// [`create_engine::pulley::rope_length`]): another pulley's ends it.
fn rope_length(lv: &ServerLevel<'_>, pos: [i32; 3], parts: &super::ropes::Parts) -> i32 {
    let most = config::rules().max_rope_length;
    create_engine::pulley::rope_length(most, |i| {
        rope_waterlogged(lv, below(pos, i), parts).is_some()
    })
}

/// How much of its own rope and magnet hangs under the still rope pulley at `pos` (none where
/// this game can't use its pair), for a threshold switch reading it.
pub(crate) fn hanging_rope(lv: &ServerLevel<'_>, pos: [i32; 3]) -> i32 {
    let family = family_at(lv, pos);
    super::ropes::parts(&*lv.host, family.as_deref())
        .map_or(0, |parts| rope_length(lv, pos, &parts))
}

/// The `offset` rope cells under the pulley at `pos`, bottom up (`removeRopes` walks from the
/// magnet's end), each with whether it is waterlogged.
fn ropes_below(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    offset: i32,
    parts: &super::ropes::Parts,
) -> Vec<([i32; 3], bool)> {
    (1..=offset)
        .rev()
        .map(|j| {
            let c = below(pos, j);
            (c, rope_waterlogged(lv, c, parts) == Some(true))
        })
        .collect()
}

/// `removeRopes`: each rope cell, in the order given, becomes air, or water where it was in
/// water. Whether any was cleared.
fn remove_ropes(
    lv: &mut ServerLevel<'_>,
    ropes: &[([i32; 3], bool)],
    air: BlockState,
    water: Option<BlockState>,
) -> bool {
    let mut cleared = false;
    for &(c, wet) in ropes {
        let target = if wet { water.unwrap_or(air) } else { air };
        if lv.set_state(c, target, rope_flags()) {
            super::log::touch(lv.dim, [c]);
            cleared = true;
        } else {
            crate::create_log!("[create] refused removing rope at {c:?} during pulley assembly");
        }
    }
    cleared
}

/// `PulleyBlockEntity.disassemble`'s rope: the magnet at the end of the rope at whole offset
/// `grid`, then rope above it (`shouldCreateRopes`), each unless something that can't be broken
/// is there, waterlogged where it is in water. All that is in the rope's way breaks before the
/// first rope is placed (`destroyPass`), so a loose rope there takes only the new magnet with it.
/// One broken right under the pulley leaves it at `offset` 0 (`onRopeBroken`), which ends both
/// passes: no rope is placed. The pair is the pulley's own (`ChainPulleyBlockEntity.disassemble`
/// puts back its own); with none (`parts` `None`: its family's mod is gone) nothing is put back,
/// never Create's rope instead. Returns the `offset` it is left at.
fn place_ropes(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    grid: i32,
    parts: Option<&super::ropes::Parts>,
) -> i32 {
    let Some(parts) = parts else {
        return grid;
    };
    let top = below(pos, 1);
    let loose = super::ropes::is_rope(lv, top);
    let top_broke = |lv: &ServerLevel<'_>| loose && !super::ropes::is_rope(lv, top);
    let mut ended = false;
    let (ropes, magnet) = create_engine::pulley::rope_cells(pos, grid);
    if let Some(c) = magnet
        && let Some(wet) = clear_for_rope(lv, c)
    {
        ended = top_broke(lv);
        place_rope(lv, c, parts.state(true, wet));
    }
    let mut cleared = Vec::with_capacity(ropes.len());
    for c in ropes {
        if ended {
            return 0;
        }
        cleared.push((c, clear_for_rope(lv, c)));
        ended = top_broke(lv);
    }
    if ended {
        return 0;
    }
    for (c, wet) in cleared {
        if let Some(wet) = wet {
            place_rope(lv, c, parts.state(false, wet));
        }
    }
    grid
}

/// What is at `c` breaks for a rope, dropping only if it has no collision shape
/// (`Level.destroyBlock(pos, shape.isEmpty())`): whether water was there, in a block too, none
/// where it can't break (`getDestroySpeed` -1).
fn clear_for_rope(lv: &mut ServerLevel<'_>, c: [i32; 3]) -> Option<bool> {
    if lv
        .block_state(c)
        .is_some_and(|s| super::unbreakable(&*lv.host, s))
    {
        return None;
    }
    let Some((name, props)) = lv.name_props(c) else {
        return Some(false);
    };
    let water = name == "minecraft:water";
    let wet = water || super::flag(&props, "waterlogged");
    if !water && !crate::glue::is_air(&name) {
        let drops = lv
            .shape(c, crate::platform::BlockShapeKind::Collision)
            .is_empty();
        lv.destroy_block(c, drops);
    }
    Some(wet)
}

fn place_rope(lv: &mut ServerLevel<'_>, c: [i32; 3], state: Option<BlockState>) {
    super::log::touch(lv.dim, [c]);
    if let Some(s) = state
        && lv.block_state(c) != Some(s)
        && !lv.set_state(c, s, rope_flags())
    {
        crate::create_log!("[create] refused placing rope part at {c:?} as a pulley stopped");
    }
}

/// `PulleyBlock.onRopeBroken`: the rope under the pulley at `pos` went, so it has none out
/// (`onLengthBroken`: `offset` 0), and a structure it moves hangs right under it. An elevator
/// pulley is a `PulleyBlockEntity` too, though it hangs no rope blocks of its own.
pub(super) fn rope_broken(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some((Block::RopePulley | Block::ElevatorPulley, _)) = create_info(lv.block(pos)) else {
        return;
    };
    let dim = lv.dim;
    with_world(|w| {
        let l = &mut w.dims[dim].lifts;
        if let Some(p) = l.pulleys.get_mut(&pos) {
            p.offset = 0.0;
            l.changes.push(pos);
        } else if let Some(e) = l.elevators.get_mut(&pos) {
            e.offset = 0.0;
            l.travelling.insert(pos);
            l.changes.push(pos);
        }
    });
    draw::set_pulley_rest(lv, pos, 0);
    mark_unsaved(lv, pos);
}

fn mark_unsaved(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    persist::mark_pos_unsaved(lv.dim, pos);
}

impl ServerLevel<'_> {
    /// The level's lowest `y` and height.
    fn build_range(&self) -> (i32, i32) {
        self.level.height(&*self.host).unwrap_or((-64, 384))
    }
}

/// The actors of rope pulleys, elevators and clocks, and contacts. Nothing runs while none of them
/// has anything to do. They move at their own turns ([`turn_hands`], [`move_pulley`],
/// [`move_elevator`]).
pub(super) fn tick_lifts(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    // `ElevatorContraption.tickStorage`: every 10 ticks each elevator's clients hear of its
    // column's floors when they changed.
    let report = lv.game_time() % 10 == 0;
    let (elevators, busy) = with_world(|w| {
        let l = &w.dims[dim].lifts;
        let elevators: Vec<[i32; 3]> = if report {
            l.elevators.keys().copied().collect()
        } else {
            Vec::new()
        };
        let busy = !(l.pulleys.is_empty()
            && l.travelling.is_empty()
            && l.elevators.is_empty()
            && l.clocks.is_empty()
            && l.contact_checks.is_empty()
            && l.contact_ticks.is_empty()
            && l.changes.is_empty()
            && l.names_due.is_empty()
            && l.contacts_changed.is_empty());
        (elevators, busy)
    })
    .unwrap_or_default();
    for pos in elevators {
        send_floors(lv, pos);
    }
    if !busy {
        return;
    }
    tick_elevator_actors(lv);
    tick_contacts(lv);
    contact_names(lv);
    show_changes(lv);
    tick_pulley_actors(lv);
    tick_clock_actors(lv);
}

/// `remove()` of a clockwork bearing, rope pulley or elevator pulley that went while its
/// structure was out: it goes back where it is (a pulley hangs no rope: `shouldCreateRopes`).
pub(super) fn land_removed(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    mut held: Held,
    written: &HashSet<[i32; 3]>,
) {
    let dim = lv.dim;
    let origin = match &held {
        Held::Pulley(p) => p.placed_at(create_engine::pulley::grid_offset(p.offset, p.range)),
        Held::Elevator(e) => e.placed_at(),
        // A clock's hands go back turned to 0, where they started.
        Held::Clock(_) => pos,
    };
    let sound_at = match &held {
        Held::Pulley(_) | Held::Elevator(_) => origin,
        Held::Clock(c) => add(pos, c.facing.offset()),
    };
    let hung = match &held {
        Held::Pulley(p) => create_engine::pulley::grid_offset(p.offset, p.range),
        _ => 0,
    };
    if !matches!(&held, Held::Pulley(p) if p.blocks.is_empty()) {
        super::contraption_sound(lv, sound_at, false);
    }
    let [mut carried, mut minute] = match &mut held {
        Held::Clock(c) => stop_hands(lv, pos, c),
        Held::Pulley(p) => [stop_carried(lv, pos, &mut p.blocks), Carried::default()],
        Held::Elevator(e) => [stop_carried(lv, pos, &mut e.blocks), Carried::default()],
    };
    let landed = lift_put_back(lv, pos, origin, &held.put_back(pos), written);
    // What rode with it (its storage too, kept apart from its actors) goes back.
    actors::release(lv, pos, origin, &mut carried, |p| landed.contains(&p));
    let place = |o| add(origin, o);
    actors::release_extras(lv, &mut minute, place, |p| landed.contains(&p));
    ELEVATOR_MOVED.with_borrow_mut(|m| m.remove(&(dim, pos)));
    DOORS.with_borrow_mut(|m| m.remove(&(dim, pos)));
    CLOCK_SHOWN.with_borrow_mut(|m| m.remove(&(dim, pos)));
    VISITED.with_borrow_mut(|m| m.remove(&(dim, pos)));
    FLOORS_SENT.with_borrow_mut(|m| m.remove(&(dim, pos)));
    draw::hide(lv, pos);
    mark_unsaved(lv, pos);
    release_mirrors(lv, pos, hung);
}

/// What rode with the pulley or elevator at `pos`, its actors stopped before its `blocks` go back.
fn stop_carried(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    blocks: &mut Vec<([i32; 3], u32)>,
) -> Carried {
    let mut carried = Hand::First.take(lv.dim, pos).unwrap_or_default();
    actors::stop_with(lv, pos, blocks, &mut carried);
    carried
}

/// [`stop_carried`] for the hour and the minute hand of `clock` at `pos`.
fn stop_hands(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    clock: &mut create_engine::lifts::RunningClock,
) -> [Carried; 2] {
    [Hand::First, Hand::Minute].map(|hand| {
        let mut carried = hand.take(lv.dim, pos).unwrap_or_default();
        let reach = hand.blocks(clock);
        let blocks = match hand {
            Hand::First => Some(&mut clock.hour),
            Hand::Minute => clock.minute.as_mut().map(|m| &mut m.1),
        };
        if let Some(blocks) = blocks {
            actors::on_hand(reach, || actors::stop_with(lv, pos, blocks, &mut carried));
        }
        carried
    })
}

/// The blocks of `hand` of the clock at `pos`; None for anything else.
pub(super) fn hand_blocks(dim: usize, pos: [i32; 3], hand: Hand) -> Option<HashSet<[i32; 3]>> {
    with_world(|w| Some(hand.blocks(w.dims[dim].lifts.clocks.get(&pos)?))).flatten()
}

/// The hand of the clock at `pos` with the block at offset `local`; None for anything else.
pub(super) fn hand_of(dim: usize, pos: [i32; 3], local: [i32; 3]) -> Option<Hand> {
    with_world(|w| {
        let c = w.dims[dim].lifts.clocks.get(&pos)?;
        let first = c.hour.iter().any(|b| b.0 == local);
        Some(if first { Hand::First } else { Hand::Minute })
    })
    .flatten()
}

/// Which of the structures at one anchor: a clock has two, a pulley only the first.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Hand {
    First,
    Minute,
}

impl Hand {
    fn blocks(self, clock: &create_engine::lifts::RunningClock) -> HashSet<[i32; 3]> {
        let blocks = match self {
            Hand::First => Some(&clock.hour),
            Hand::Minute => clock.minute.as_ref().map(|m| &m.1),
        };
        blocks.into_iter().flatten().map(|b| b.0).collect()
    }

    fn carried(self, f: impl FnOnce(&mut HashMap<(usize, [i32; 3]), Carried>)) {
        match self {
            Hand::First => PULLEY_CARRIED.with_borrow_mut(f),
            Hand::Minute => MINUTE_CARRIED.with_borrow_mut(f),
        }
    }

    fn take(self, dim: usize, pos: [i32; 3]) -> Option<Carried> {
        let mut taken = None;
        self.carried(|m| taken = m.remove(&(dim, pos)));
        taken
    }

    fn put(self, dim: usize, pos: [i32; 3], carried: Carried) {
        let empty =
            carried.actors.is_empty() && carried.controls.is_empty() && carried.glue.is_empty();
        self.carried(|m| {
            if empty {
                m.remove(&(dim, pos));
            } else {
                m.insert((dim, pos), carried);
            }
        });
    }
}

/// `tickActors` of the clocks' hands, each a contraption of its own that turns about the bearing's
/// axis and that its own actors hold (`ControlledContraptionEntity`).
fn tick_clock_actors(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let has = |m: &HashMap<(usize, [i32; 3]), Carried>, p: &[i32; 3]| {
        m.get(&(dim, *p)).is_some_and(|c| !c.actors.is_empty())
    };
    let working: Vec<[i32; 3]> = with_world(|w| {
        let clocks = w.dims[dim].lifts.clocks.keys();
        clocks
            .filter(|p| {
                PULLEY_CARRIED.with_borrow(|m| has(m, p))
                    || MINUTE_CARRIED.with_borrow(|m| has(m, p))
            })
            .copied()
            .collect()
    })
    .unwrap_or_default();
    for pos in working {
        for hand in [Hand::First, Hand::Minute] {
            let posed = with_world(|w| {
                let c = w.dims[dim].lifts.clocks.get(&pos)?;
                let angle = match hand {
                    Hand::First => c.clock.hour,
                    Hand::Minute => c.clock.minute,
                };
                Some((hand.blocks(c), c.facing.axis(), f64::from(angle)))
            })
            .flatten();
            let Some((blocks, axis, angle)) = posed else {
                continue;
            };
            let Some(mut carried) = hand.take(dim, pos) else {
                continue;
            };
            let was = carried.stalled;
            carried.stalled = actors::on_hand(blocks, || {
                actors::tick_turning_actors(lv, pos, &mut carried, pos, axis, angle)
            });
            let stalled = carried.stalled;
            hand.put(dim, pos, carried);
            if stalled != was {
                with_world(|w| {
                    let l = &mut w.dims[dim].lifts;
                    if let Some(c) = l.clocks.get_mut(&pos) {
                        c.clock.stalled[hand as usize] = stalled;
                        l.changes.push(pos);
                    }
                });
            }
        }
        let carried = [
            PULLEY_CARRIED.with_borrow(|m| m.get(&(dim, pos)).cloned()),
            MINUTE_CARRIED.with_borrow(|m| m.get(&(dim, pos)).cloned()),
        ];
        let parts: Vec<&Carried> = carried.iter().flatten().collect();
        super::actor_draw::show_parts(lv, pos, &parts);
    }
}

/// The clocks, pulleys and elevators that changed, to their clients; those that move this tick are
/// shown after their turn ([`show_change`]).
fn show_changes(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let changes = with_world(|w| {
        let d = &mut w.dims[dim];
        let mut changes = std::mem::take(&mut d.lifts.changes);
        changes.sort();
        changes.dedup();
        let (later, now) = changes.into_iter().partition(|p| {
            d.lifts.clocks.contains_key(p) && d.anchor_ticks(Block::ClockworkBearing, *p)
                || d.lifts.pulleys.contains_key(p) && d.anchor_ticks(Block::RopePulley, *p)
                || d.lifts.elevators.contains_key(p) && d.anchor_ticks(Block::ElevatorPulley, *p)
        });
        d.lifts.changes = later;
        now
    })
    .unwrap_or_default();
    for pos in changes {
        show(lv, pos);
    }
}

/// The clock, pulley or elevator at `pos` to its clients, if it changed.
fn show_change(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let changed = with_world(|w| {
        let changes = &mut w.dims[lv.dim].lifts.changes;
        let before = changes.len();
        changes.retain(|p| *p != pos);
        changes.len() != before
    });
    if changed == Some(true) {
        show(lv, pos);
    }
}

/// A clock, pulley or elevator at `pos` to its clients as it is now, or gone.
fn show(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let running = with_world(|w| {
        let l = &w.dims[dim].lifts;
        (
            l.clocks.contains_key(&pos),
            l.pulleys.contains_key(&pos),
            l.elevators.contains_key(&pos),
        )
    })
    .unwrap_or_default();
    match running {
        (true, ..) => show_clock(lv, pos),
        (_, true, _) => show_pulley(lv, pos),
        (.., true) => show_elevator(lv, pos),
        _ => draw::hide(lv, pos),
    }
}

/// The sky a clock reads now.
fn sky(lv: &ServerLevel<'_>, rpm: f32, facing: Dir) -> create_engine::clock::Sky {
    create_engine::clock::Sky {
        rpm,
        day_time: lv.level.day_time(&*lv.host).unwrap_or(0),
        natural: natural(lv.dim),
        positive: facing.positive(),
    }
}

fn show_clock(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(c) = with_world(|w| w.dims[dim].lifts.clocks.get(&pos).cloned()).flatten() else {
        return;
    };
    let speeds = c.clock.speeds(&sky(lv, c.rpm, c.facing));
    CLOCK_SHOWN.with_borrow_mut(|s| s.insert((dim, pos), speeds));
    draw::show_clock(
        lv,
        pos,
        draw::Hands {
            hour: &c.hour,
            minute: c.minute.as_ref().map_or(&[][..], |(_, b)| b),
            axis: c.facing.axis(),
            angles: (c.clock.hour, c.clock.minute),
            speeds,
        },
    );
}

/// `ClockworkBearingBlockEntity.tick` with no flag, at the clock's turn: a running clock turns its
/// hands toward the day time, its clients told when a hand's speed changes.
pub(super) fn turn_hands(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let rpm = speed(dim, pos);
    let Some(facing) = with_world(|w| {
        let c = w.dims[dim].lifts.clocks.get_mut(&pos)?;
        c.rpm = rpm;
        Some(c.facing)
    })
    .flatten() else {
        return;
    };
    let sky = sky(lv, rpm, facing);
    let speeds = with_world(|w| {
        let c = w.dims[dim].lifts.clocks.get_mut(&pos)?;
        let speeds = c.clock.speeds(&sky);
        c.clock.tick(&sky);
        Some(speeds)
    })
    .flatten();
    let shown = CLOCK_SHOWN.with_borrow(|s| s.get(&(dim, pos)).copied());
    if speeds.is_some() && shown != speeds {
        show_clock(lv, pos);
    }
    let held = with_world(|w| {
        let clock = w.dims[dim].lifts.clocks.get(&pos)?;
        Some(clock.clock.stalled.contains(&true))
    });
    if speeds.is_some_and(|s| s != (0.0, 0.0)) || held.flatten() == Some(true) {
        super::moved_on(lv, pos);
    }
    show_change(lv, pos);
}

/// `ClockworkBearingBlockEntity.tick` with `assembleNextTick` set, at the clock's turn, decided
/// by its `speed` field (`getTheoreticalSpeed`): a still clock assembles its hands (`assemble`);
/// a running one at field 0 puts them back (`disassemble`); any other keeps its hands, turning
/// them at `getSpeed` (0 under overstress).
pub(super) fn clock_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some((Block::ClockworkBearing, info)) = create_info(lv.block(pos)) else {
        return;
    };
    let Some(facing) = info.facing else {
        return;
    };
    let rpm = speed(dim, pos);
    let running = with_world(|w| w.dims[dim].lifts.clocks.contains_key(&pos)) == Some(true);
    match create_engine::clock::assemble_next_tick(running, theoretical(dim, pos)) {
        Assembly::Disassemble => disassemble_clock(lv, pos),
        Assembly::Keep => {
            with_world(|w| {
                if let Some(c) = w.dims[dim].lifts.clocks.get_mut(&pos) {
                    c.rpm = rpm;
                }
            });
            show_clock(lv, pos);
        }
        Assembly::Assemble => assemble_clock(lv, pos, facing, rpm),
    }
    show_change(lv, pos);
}

/// The clock's hand arrangement picked on its value box (`operationMode`): a running clock's
/// hands turn toward their new targets from the next tick.
pub(super) fn clock_hands_set(lv: &mut ServerLevel<'_>, pos: [i32; 3], index: u8) {
    let dim = lv.dim;
    let hands = create_engine::clock::Hands::from_index(index);
    let running = with_world(|w| {
        let c = w.dims[dim].lifts.clocks.get_mut(&pos)?;
        c.clock.hands = hands;
        Some(())
    })
    .flatten();
    if running.is_some() {
        show_clock(lv, pos);
        mark_unsaved(lv, pos);
    }
}

/// `ClockworkBearingBlockEntity.assemble`: the hour hand and the minute hand leave the world.
fn assemble_clock(lv: &mut ServerLevel<'_>, pos: [i32; 3], facing: Dir, rpm: f32) {
    let dim = lv.dim;
    let gather = |lv: &ServerLevel<'_>| {
        create_engine::clock::gather_loaded(
            &config::rules(),
            pos,
            facing,
            |p| super::reach(lv, p),
            |p| found(lv, p),
        )
    };
    let cells = |hands: &Option<create_engine::clock::Arms>| {
        let hands = hands.iter();
        let all = hands.flat_map(|h| h.hour.iter().chain(h.minute.iter().flat_map(|m| &m.1)));
        all.map(|(o, _)| add(pos, *o)).collect()
    };
    let mut hands = match super::gather_with_windmills(lv, gather, cells) {
        Ok(Some(hands)) => hands,
        Ok(None) => {
            // `ClockworkBearingBlockEntity.assemble` cleared it after `assembleClockworkAt`
            // found nothing.
            super::set_exception(lv, pos, None);
            return;
        }
        Err(r) => {
            super::set_exception(lv, pos, Some(&r));
            return;
        }
    };
    super::set_exception(lv, pos, None);
    let mut all = hands.hour.clone();
    if let Some((_, m)) = &hands.minute {
        all.extend(m.iter().copied());
    }
    let Some(air) = super::preflight_cells(lv, all.iter().map(|(o, _)| add(pos, *o))) else {
        return;
    };
    // Each hand is a contraption of its own; the clock keeps what both store in one place.
    let mut nothing = Vec::new();
    let minute_blocks = hands.minute.as_mut().map_or(&mut nothing, |m| &mut m.1);
    let (mut hour, hour_glue) = actors::carry_actors(lv, pos, &hands.hour, |p| p == pos);
    let (mut minute, minute_glue) = actors::carry_actors(lv, pos, minute_blocks, |p| p == pos);
    actors::board_seats(lv, pos, pos, &all);
    let (taken_parts, failed_storage) = actors::carry_storage(lv, pos, pos, &all);
    let refused = take_blocks(lv, pos, &all, air, &failed_storage);
    if !refused.is_empty() {
        super::drop_refused(pos, &refused, &mut all, None);
        let hands = [
            (&mut hands.hour, &mut hour),
            (&mut *minute_blocks, &mut minute),
        ];
        let settings = hands.map(|(blocks, c)| super::drop_refused(pos, &refused, blocks, Some(c)));
        actors::return_refused_cargo(lv, pos, pos, &all, &taken_parts, &refused);
        for s in settings {
            actors::return_refused_settings(lv, s);
        }
    }
    hands.minute = hands.minute.filter(|m| !m.1.is_empty());
    if hands.hour.is_empty() && hands.minute.is_none() {
        actors::release_storage(lv, pos, |o| add(pos, o), |_| false);
        // The last taken first: each knows its place among those left as it was taken.
        actors::return_original_glue(lv, &mut minute, minute_glue);
        actors::return_original_glue(lv, &mut hour, hour_glue);
        return;
    }
    Hand::First.put(dim, pos, hour);
    Hand::Minute.put(dim, pos, minute);
    crate::glue::advancements::clock_assembled(
        lv,
        pos,
        &hands.hour,
        hands.minute.as_ref().map(|m| &m.1[..]),
    );
    let arrangement = create_engine::clock::Hands::from_index(super::option_at(dim, pos) as u8);
    let c = create_engine::lifts::RunningClock {
        clock: create_engine::clock::Clock {
            hands: arrangement,
            ..Default::default()
        },
        facing,
        rpm,
        hour: hands.hour,
        minute: hands.minute,
    };
    let reach = c.minute.as_ref().map(|(n, _)| *n);
    let minute_anchor = reach.map(|n| add(pos, facing.offset().map(|v| v * (n + 1))));
    with_world(|w| {
        w.dims[dim].lifts.clocks.insert(pos, c);
    });
    let anchors = [(0, Some(add(pos, facing.offset()))), (1, minute_anchor)];
    for (hand, anchor) in anchors {
        if let Some(anchor) = anchor {
            let steadies = Steadies::Clock { facing, anchor };
            super::cabins::ride(lv, Owner::Anchor(pos, hand), pos, steadies);
        }
    }
    super::log::touch(dim, [pos]);
    show_clock(lv, pos);
    mark_unsaved(lv, pos);
}

/// `ClockworkBearingBlockEntity.disassemble`: the hands turn back to 0 and go back.
pub(super) fn disassemble_clock(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(mut c) = with_world(|w| w.dims[dim].lifts.clocks.remove(&pos)).flatten() else {
        return;
    };
    CLOCK_SHOWN.with_borrow_mut(|s| s.remove(&(dim, pos)));
    // `ClockworkBearingBlockEntity.disassemble`: each hand's contraption goes back, and
    // `AbstractContraptionEntity.disassemble` sounds from the hour hand's anchor.
    super::contraption_sound(lv, add(pos, c.facing.offset()), false);
    let mut carried = stop_hands(lv, pos, &mut c);
    let held = Held::Clock(c);
    let written = lift_put_back(lv, pos, pos, &held.put_back(pos), &HashSet::new());
    actors::release_storage(lv, pos, |o| add(pos, o), |p| written.contains(&p));
    // The hands turned back to 0: their glue and controls go back where they were.
    for hand in &mut carried {
        actors::release_extras(lv, hand, |o| add(pos, o), |p| written.contains(&p));
    }
    draw::hide(lv, pos);
    mark_unsaved(lv, pos);
}

/// Where offset 0 of a pulley's structure is now: its anchor, `offset - initial` lower.
fn pulley_origin(p: &create_engine::pulley::Pulley, offset: f32) -> [f64; 3] {
    [
        f64::from(p.anchor[0]),
        f64::from(p.anchor[1]) - f64::from(offset - p.initial as f32),
        f64::from(p.anchor[2]),
    ]
}

/// `tickActors` of the running rope pulleys' structures, as the contraption entity does before the
/// pulley's block entity; while one stalls, the pulley holds (`isStalled`). Clients hear when it
/// stalls (`ContraptionStallPacket`), and when it goes on, after its turn.
fn tick_pulley_actors(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let running: Vec<[i32; 3]> =
        with_world(|w| w.dims[dim].lifts.pulleys.keys().copied().collect()).unwrap_or_default();
    for pos in running {
        if follow(lv, pos) {
            continue;
        }
        let Some(mut carried) = PULLEY_CARRIED.with_borrow_mut(|c| c.remove(&(dim, pos))) else {
            continue;
        };
        let at = with_world(|w| {
            let p = w.dims[dim].lifts.pulleys.get(&pos)?;
            Some(pulley_origin(p, p.offset))
        })
        .flatten();
        let was = carried.stalled;
        if let Some(at) = at {
            carried.stalled = actors::tick_actors(lv, pos, &mut carried, at);
        }
        super::actor_draw::show_actors(lv, pos, &carried);
        let stalled = carried.stalled;
        PULLEY_CARRIED.with_borrow_mut(|c| c.insert((dim, pos), carried));
        with_world(|w| {
            let l = &mut w.dims[dim].lifts;
            if let Some(p) = l.pulleys.get_mut(&pos) {
                p.stalled = stalled;
                if stalled != was {
                    l.changes.push(pos);
                }
            }
        });
    }
}

/// The rest of `LinearActuatorBlockEntity.tick` for a running rope pulley, at its turn: it moves,
/// and stops at its ends, against the world, or (an empty rope) at the block it reaches.
pub(super) fn move_pulley(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    use create_engine::pulley::Step;
    let dim = lv.dim;
    let rpm = speed(dim, pos);
    if mirrored(dim, pos).is_some() {
        return;
    }
    let Some(mut p) = with_world(|w| w.dims[dim].lifts.pulleys.remove(&pos)).flatten() else {
        return;
    };
    let loaded = p.rpm != rpm;
    p.rpm = rpm;
    let before = p.offset;
    let own_parts = super::ropes::parts(&*lv.host, p.family.as_deref());
    let step = {
        let lv: &ServerLevel<'_> = lv;
        p.step(
            rpm,
            pos,
            |c, l, dir| {
                create_engine::piston::stopped(lv, (c, l), dir, || {
                    PULLEY_CARRIED.with_borrow(|m| {
                        let carried = m.get(&(dim, pos))?;
                        actors::breaker_clears(lv, pos, carried, l, c)
                    })
                })
            },
            // `visitNewPosition`: a block that needs moving and isn't brittle (ignoring only
            // this pulley's own rope/magnet; a foreign segment stops and is evaluated normally).
            |c| {
                found(lv, c).is_some_and(|f| f.necessary)
                    && !super::brittle_at(lv, c)
                    && own_parts
                        .as_ref()
                        .is_none_or(|parts| rope_waterlogged(lv, c, parts).is_none())
            },
        )
    };
    if before < 200.0 && p.offset >= 200.0 {
        crate::glue::advancements::award_placer(lv, pos, "pulley_maxed");
    }
    if let Step::Stop(grid) = step {
        p.offset = grid as f32;
    }
    with_world(|w| w.dims[dim].lifts.pulleys.insert(pos, p));
    if loaded {
        show_pulley(lv, pos);
    }
    match step {
        Step::Move(_) => super::moved_on(lv, pos),
        Step::Stop(grid) => try_stop_pulley(lv, pos, grid),
        Step::Grab(grid) => {
            stop_pulley(lv, pos, grid);
            with_world(|w| w.dims[dim].lifts.pulley_checks.push(pos));
        }
    }
    show_change(lv, pos);
}

/// `LinearActuatorBlockEntity.tick` with `assembleNextTick` set, at the pulley's turn: a still
/// pulley turning assembles (`assemble`), a moving one stopped comes apart or waits
/// (`tryDisassemble`), one moving on is shown at its new speed (`sendData`).
pub(super) fn pulley_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    use create_engine::pulley::grid_offset;
    let dim = lv.dim;
    if !matches!(create_info(lv.block(pos)), Some((Block::RopePulley, _))) {
        return;
    }
    let rpm = speed(dim, pos);
    let running = with_world(|w| {
        let p = w.dims[dim].lifts.pulleys.get_mut(&pos)?;
        p.rpm = rpm;
        Some(grid_offset(p.offset, p.range))
    })
    .flatten();
    match running {
        Some(grid) if rpm == 0.0 => try_stop_pulley(lv, pos, grid),
        Some(_) => show_pulley(lv, pos),
        None if rpm != 0.0 => assemble_pulley(lv, pos, rpm),
        None => {}
    }
    show_change(lv, pos);
}

/// What hangs at `anchor` under `offset` blocks of rope.
fn gather_under(
    lv: &mut ServerLevel<'_>,
    anchor: [i32; 3],
    offset: i32,
) -> Result<Vec<([i32; 3], u32)>, create_engine::contraption::Refused> {
    let gather = |lv: &ServerLevel<'_>| {
        create_engine::pulley::gather_loaded(
            &config::rules(),
            anchor,
            offset,
            |p| super::reach(lv, p),
            |p| found(lv, p),
        )
    };
    super::gather_with_windmills(lv, gather, |blocks| {
        super::bearings::cells_of(anchor, blocks)
    })
}

/// `PulleyBlockEntity.assemble`: the rope and magnet under the pulley set its offset; the
/// structure under them and the rope leave the world.
fn assemble_pulley(lv: &mut ServerLevel<'_>, pos: [i32; 3], rpm: f32) {
    use create_engine::pulley::{self, Pulley};
    let dim = lv.dim;
    // `LinearActuatorBlockEntity.tick`: a normal return from `assemble` forgets the last
    // failure, even one that stops at the end of its rope.
    super::set_exception(lv, pos, None);
    let family = family_at(lv, pos);
    let Some(parts) = super::ropes::parts(&*lv.host, family.as_deref()) else {
        return;
    };
    let offset = rope_length(lv, pos, &parts);
    let most = config::rules().max_rope_length;
    let range = pulley::extension_range(most, pos[1], lv.build_range().0);
    if (offset >= range && rpm > 0.0) || (offset <= 0 && rpm < 0.0) {
        return;
    }
    let anchor = below(pos, offset + 1);
    let blocks = match gather_under(lv, anchor, offset) {
        Ok(b) => b,
        Err(r) => {
            super::set_exception(lv, pos, Some(&r));
            return;
        }
    };
    let mut p = Pulley::new(anchor, offset, range, blocks);
    p.rpm = rpm;
    p.family = family;
    p.limit = with_world(|w| w.dims[dim].kinetics.sequence_limit(pos, true)).flatten();
    // `isCollidingWithWorld` a block further down: it doesn't start.
    if rpm > 0.0
        && !p.blocks.is_empty()
        && super::collides_at_start(lv, anchor, Dir::Down, &p.blocks)
    {
        return;
    }
    let ropes = ropes_below(lv, pos, offset, &parts);
    let targets: Vec<_> = ropes
        .iter()
        .copied()
        .chain(p.blocks.iter().map(|(o, _)| (add(anchor, *o), false)))
        .collect();
    let Some((air, water)) = super::preflight_targets(lv, &targets) else {
        return;
    };
    // `removeRopes`: rope in water leaves water.
    let cleared_rope = remove_ropes(lv, &ropes, air, water);
    // Its actors, storage, glue and controls ride with it (`Contraption.addBlock`).
    let (
        mut carried,
        actors::AssemblyRollback {
            taken_parts,
            failed_storage,
            original_glue,
        },
    ) = actors::carry(lv, pos, anchor, &p.blocks, |_| false);
    let refused = take_blocks(lv, anchor, &p.blocks, air, &failed_storage);
    super::drop_refused_for(
        lv,
        pos,
        anchor,
        &refused,
        &taken_parts,
        &mut p.blocks,
        &mut carried,
    );
    if !cleared_rope && !targets.is_empty() && p.blocks.is_empty() {
        actors::release_storage(lv, pos, |o| add(anchor, o), |_| false);
        actors::return_original_glue(lv, &mut carried, original_glue);
        return;
    }
    if !refused.is_empty() {
        let (rpm, limit, family) = (p.rpm, p.limit, p.family.take());
        p = Pulley::new(p.anchor, p.initial, p.range, p.blocks);
        p.rpm = rpm;
        p.limit = limit;
        p.family = family;
    }
    if !carried.actors.is_empty() || !carried.controls.is_empty() || !carried.glue.is_empty() {
        PULLEY_CARRIED.with_borrow_mut(|c| c.insert((dim, pos), carried));
    }
    crate::glue::advancements::assembled(lv, pos, &p.blocks);
    let under = pulley::mirror_cells(pos, anchor, &p.blocks);
    with_world(|w| w.dims[dim].lifts.pulleys.insert(pos, p));
    start_mirrors(lv, pos, under);
    let steadies = Steadies::sliding(&config::rules());
    super::cabins::ride(lv, Owner::Anchor(pos, 0), anchor, steadies);
    super::log::touch(dim, [pos]);
    show_pulley(lv, pos);
    mark_unsaved(lv, pos);
}

/// `LinearActuatorBlockEntity.tryDisassemble` for a pulley stopping, nearest whole offset `grid`: by
/// its movement mode it comes apart (`MOVE_PLACE`, or `MOVE_PLACE_RETURNED` at its starting
/// offset) or holds where it is, together, until its speed changes (`waitingForSpeedChange`).
fn try_stop_pulley(lv: &mut ServerLevel<'_>, pos: [i32; 3], grid: i32) {
    let dim = lv.dim;
    let mode = super::option_at(dim, pos);
    let keep = with_world(|w| {
        let p = w.dims[dim].lifts.pulleys.get_mut(&pos)?;
        let keep = mode == 2 || (mode == 1 && grid != p.initial);
        p.waiting = keep;
        Some(keep)
    })
    .flatten();
    match keep {
        Some(true) => {
            show_pulley(lv, pos);
            mark_unsaved(lv, pos);
        }
        Some(false) => stop_pulley(lv, pos, grid),
        None => {}
    }
}

/// `PulleyBlockEntity.disassemble` at whole offset `grid`: the magnet at the rope's end and
/// rope above it (`shouldCreateRopes`), then the structure under them.
fn stop_pulley(lv: &mut ServerLevel<'_>, pos: [i32; 3], grid: i32) {
    let dim = lv.dim;
    let Some(mut p) = with_world(|w| w.dims[dim].lifts.pulleys.remove(&pos)).flatten() else {
        return;
    };
    // The pair it started with, saved with it: a family whose mod is gone puts back none.
    let rest = match create_info(lv.block(pos)) {
        // One that mirrors another: an elevator pulley hangs no blocks (`shouldCreateRopes`).
        Some((Block::ElevatorPulley, _)) => -1,
        _ => {
            let parts = super::ropes::parts(&*lv.host, p.family.as_deref());
            place_ropes(lv, pos, grid, parts.as_ref())
        }
    };
    p.offset = grid as f32;
    draw::set_pulley_rest(lv, pos, rest);
    let origin = p.placed_at(create_engine::pulley::grid_offset(p.offset, p.range));
    // `AbstractContraptionEntity.disassemble` sounds where the structure's anchor lands; a bare
    // rope has no contraption.
    if !p.blocks.is_empty() {
        super::contraption_sound(lv, origin, false);
    }
    let mut carried = stop_carried(lv, pos, &mut p.blocks);
    let held = Held::Pulley(p);
    let written = lift_put_back(lv, pos, origin, &held.put_back(pos), &HashSet::new());
    // What rode with it goes back with its blocks (`disassemble`).
    actors::release(lv, pos, origin, &mut carried, |p| written.contains(&p));
    draw::hide(lv, pos);
    mark_unsaved(lv, pos);
    release_mirrors(lv, pos, grid);
}

/// The pulley the one at `pos` mirrors (`mirrorParent`).
fn mirrored(dim: usize, pos: [i32; 3]) -> Option<[i32; 3]> {
    with_world(|w| w.dims[dim].lifts.mirrored(pos)).flatten()
}

/// `startMirroringOther` of the still pulleys at `cells` of the kind of the one at `parent`, which
/// has just taken its structure: their ropes leave the world, and go where its goes.
fn start_mirrors(lv: &mut ServerLevel<'_>, parent: [i32; 3], cells: Vec<[i32; 3]>) {
    let dim = lv.dim;
    let kind = |lv: &ServerLevel<'_>, p| create_info(lv.block(p)).map(|(b, _)| b);
    let block = kind(lv, parent);
    let family = family_at(lv, parent);
    let range = create_engine::pulley::extension_range(
        config::rules().max_rope_length,
        parent[1],
        lv.build_range().0,
    );
    for pos in cells {
        let holds = with_world(|w| w.dims[dim].holds(pos)) == Some(true);
        if holds || kind(lv, pos) != block || family_at(lv, pos) != family {
            continue;
        }
        let Some(out) = with_world(|w| w.dims[dim].lifts.hangs_at(parent)).flatten() else {
            return;
        };
        let mut hung = 0;
        if block == Some(Block::RopePulley)
            && let Some(parts) = super::ropes::parts(&*lv.host, family.as_deref())
        {
            hung = rope_length(lv, pos, &parts);
            let ropes = ropes_below(lv, pos, hung, &parts);
            let Some((air, water)) = super::preflight_targets(lv, &ropes) else {
                continue;
            };
            remove_ropes(lv, &ropes, air, water);
        }
        let mut p = create_engine::pulley::Pulley::mirroring(pos, hung, parent, out, range);
        p.family.clone_from(&family);
        with_world(|w| w.dims[dim].lifts.pulleys.insert(pos, p));
        super::log::touch(dim, [pos]);
        mark_unsaved(lv, pos);
    }
}

/// `notifyMirrorsOfDisassembly` of the pulley at `parent`, which stopped `grid` blocks out: so do
/// those that mirror it, each with its own rope and magnet.
fn release_mirrors(lv: &mut ServerLevel<'_>, parent: [i32; 3], grid: i32) {
    let children = with_world(|w| w.dims[lv.dim].lifts.mirrors_of(parent)).unwrap_or_default();
    for pos in children {
        stop_pulley(lv, pos, grid);
    }
}

/// Whether the pulley at `pos` mirrors another: its rope is as far out as that one's. Where that one
/// is there and moves nothing (it stopped while this one wasn't loaded), this one stops too.
fn follow(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> bool {
    let dim = lv.dim;
    let Some(parent) = mirrored(dim, pos) else {
        return false;
    };
    let (out, awaited, own) = with_world(|w| {
        let l = &mut w.dims[dim].lifts;
        let out = l.hangs_at(parent);
        let awaited = l.awaits(parent);
        let p = l.pulleys.get_mut(&pos)?;
        p.offset = out.unwrap_or(p.offset);
        let own = create_engine::pulley::grid_offset(p.offset, p.range);
        Some((out, awaited, own))
    })
    .flatten()
    .unwrap_or_default();
    if out.is_none()
        && !awaited
        && lv.is_loaded(parent)
        && crate::glue::column_told(dim, [parent[0] >> 4, parent[2] >> 4])
        && !crate::glue::entity_data::unread(dim, parent)
    {
        // It may have gone on since this one was saved.
        let hangs = matches!(create_info(lv.block(parent)), Some((Block::RopePulley, _)));
        let out = if hangs { hanging_rope(lv, parent) } else { own };
        stop_pulley(lv, pos, out);
    }
    true
}

/// Those that mirror the pulley at `parent`, to their clients as it moves now.
fn show_mirrors(lv: &mut ServerLevel<'_>, parent: [i32; 3]) {
    let children = with_world(|w| w.dims[lv.dim].lifts.mirrors_of(parent)).unwrap_or_default();
    for pos in children {
        show_mirror(lv, pos, parent);
    }
}

/// The pulley at `pos` to its clients: the rope of the one at `parent` under it, and nothing on it.
fn show_mirror(lv: &mut ServerLevel<'_>, pos: [i32; 3], parent: [i32; 3]) {
    let elevator = with_world(|w| w.dims[lv.dim].lifts.elevators.contains_key(&parent));
    if elevator == Some(true) {
        show_elevator_at(lv, pos, parent);
    } else {
        show_pulley_at(lv, pos, parent);
    }
}

/// A rope pulley to its clients: its structure (offsets from its anchor) gliding down from its
/// offset now at its blocks a tick (positive down), within its range, rope down to it.
fn show_pulley(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    if let Some(parent) = mirrored(lv.dim, pos) {
        return show_mirror(lv, pos, parent);
    }
    show_pulley_at(lv, pos, pos);
    show_mirrors(lv, pos);
}

/// The rope pulley at `of`, at `pos`: itself, or one that mirrors it, without its structure.
fn show_pulley_at(lv: &mut ServerLevel<'_>, pos: [i32; 3], of: [i32; 3]) {
    let dim = lv.dim;
    let Some(mut p) = with_world(|w| w.dims[dim].lifts.pulleys.get(&of).cloned()).flatten() else {
        return;
    };
    if pos != of {
        p.blocks.clear();
    }
    let stalled =
        PULLEY_CARRIED.with_borrow(|c| c.get(&(dim, of)).is_some_and(|carried| carried.stalled));
    // The magnet and rope are drawn with it (`draw_hanging`).
    let origin = saturating_sub(add(p.anchor, [0, p.initial, 0]), of);
    draw::show_glide(
        lv,
        pos,
        draw::Glide {
            origin,
            blocks: &p.blocks,
            dir: [0, -1, 0],
            offset: p.offset,
            per_tick: if p.waiting || stalled {
                0.0
            } else {
                p.speed(p.rpm)
            },
            clamp: Some(match p.limit {
                Some(l) => ((p.offset - l).max(0.0), (p.offset + l).min(p.range as f32)),
                None => (0.0, p.range as f32),
            }),
            // A family whose mod is gone hangs nothing, as it puts back nothing.
            rope: p
                .family
                .as_deref()
                .is_none_or(|f| super::ropes::pair_of(Some(f)).is_some()),
        },
    );
}

fn show_elevator(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    show_elevator_at(lv, pos, pos);
    show_mirrors(lv, pos);
}

/// The elevator of the pulley at `of`, at `pos`: itself, or one that mirrors it, without its
/// structure.
fn show_elevator_at(lv: &mut ServerLevel<'_>, pos: [i32; 3], of: [i32; 3]) {
    let dim = lv.dim;
    let Some((mut e, target, rpm)) = with_world(|w| {
        let l = &w.dims[dim].lifts;
        let e = l.elevators.get(&of)?.clone();
        let target = l.columns.get(&e.column).and_then(|c| c.target);
        Some((e, target, w.speed(dim, of).unwrap_or(0.0)))
    })
    .flatten() else {
        return;
    };
    if pos != of {
        e.blocks.clear();
        e.anchor = [pos[0], e.anchor[1], pos[2]];
    }
    // A stalled elevator is shown at rest (`ContraptionStallPacket`).
    let stalled =
        PULLEY_CARRIED.with_borrow(|c| c.get(&(dim, of)).is_some_and(|carried| carried.stalled));
    draw::show_elevator(lv, pos, &e, if stalled { 0.0 } else { rpm }, target);
}

/// `ElevatorColumn.compileNamesList`: the floors of `column`, bottom up, each an elevator
/// contact's height and names.
fn column_floors(
    lv: &ServerLevel<'_>,
    column: create_engine::elevator::ColumnKey,
) -> Vec<create_engine::elevator::Floor> {
    let dim = lv.dim;
    let (ys, names) = with_world(|w| {
        let l = &w.dims[dim].lifts;
        let ys = l
            .columns
            .get(&column)
            .map(|c| c.contacts.clone())
            .unwrap_or_default();
        let names: Vec<Option<(String, String)>> = ys
            .iter()
            .map(|y| {
                l.contacts
                    .get(&[column.x, *y, column.z])
                    .map(|n| (n.short.clone(), n.long.clone()))
            })
            .collect();
        (ys, names)
    })
    .unwrap_or_default();
    ys.into_iter()
        .zip(names)
        .filter(|(y, _)| {
            matches!(
                create_info(lv.block([column.x, *y, column.z])),
                Some((Block::ElevatorContact, _))
            )
        })
        .map(|(y, n)| {
            let (short, long) = n.unwrap_or_default();
            create_engine::elevator::Floor { y, short, long }
        })
        .collect()
}

/// The running elevator at `pos` tells its clients its column's floors when they changed
/// (`ElevatorFloorListPacket`).
fn send_floors(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(column) =
        with_world(|w| w.dims[dim].lifts.elevators.get(&pos).map(|e| e.column)).flatten()
    else {
        return;
    };
    let floors = column_floors(lv, column);
    let same = FLOORS_SENT.with_borrow(|m| m.get(&(dim, pos)) == Some(&floors));
    if same {
        return;
    }
    let list = floors
        .iter()
        .map(|f| {
            let mut c = Compound::new();
            c.insert("Y".into(), Tag::Int(f.y));
            c.insert("Short".into(), Tag::String(f.short.as_str().into()));
            c.insert("Long".into(), Tag::String(f.long.as_str().into()));
            Tag::Compound(c)
        })
        .collect();
    // Told only once the data is written: a refused write is tried again next time.
    if super::actor_draw::write_key(lv, pos, FLOORS, Some(Tag::List(list))) {
        FLOORS_SENT.with_borrow_mut(|m| m.insert((dim, pos), floors));
    }
}

/// The floors in an elevator pulley's data ([`FLOORS`]), on its clients.
pub fn floors_of(nbt: &Compound) -> Vec<create_engine::elevator::Floor> {
    let Some(Tag::List(list)) = super::super::kinetics::synced(nbt, FLOORS) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|t| {
            let Tag::Compound(c) = t else { return None };
            let text = |k: &str| match c.get(&k.into()) {
                Some(Tag::String(s)) => s.to_string_lossy(),
                _ => String::new(),
            };
            let Some(Tag::Int(y)) = c.get(&"Y".into()) else {
                return None;
            };
            Some(create_engine::elevator::Floor {
                y: *y,
                short: text("Short"),
                long: text("Long"),
            })
        })
        .collect()
}

/// What the running rope pulley, elevator pulley or clockwork bearing at `pos` carries (its
/// actors, controls and the kinds turned off), for a click on one of its blocks, and where each
/// of its blocks is now; None for anything else.
/// Of a clock, the hand with the block at `local`.
pub(super) fn take_lift(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    local: Option<[i32; 3]>,
) -> Option<(Hand, Carried, actors::Place)> {
    let dim = lv.dim;
    let clock = with_world(|w| {
        let c = w.dims[dim].lifts.clocks.get(&pos)?;
        let minute = local
            .zip(c.minute.as_ref())
            .is_some_and(|(local, (_, m))| m.iter().any(|(o, _)| *o == local));
        Some(if minute {
            (Hand::Minute, c.facing.axis(), c.clock.minute)
        } else {
            (Hand::First, c.facing.axis(), c.clock.hour)
        })
    })
    .flatten();
    if let Some((hand, axis, angle)) = clock {
        let mut carried = Carried::default();
        hand.carried(|m| carried = m.get(&(dim, pos)).cloned().unwrap_or_default());
        let place = move |o: [i32; 3]| {
            let v = create_engine::actors::turn_vec(o.map(f64::from), axis, f64::from(angle));
            [0, 1, 2].map(|i| (f64::from(pos[i]) + 0.5 + v[i]).floor() as i32)
        };
        return Some((hand, carried, Box::new(place)));
    }
    let origin = with_world(|w| {
        let l = &w.dims[dim].lifts;
        if let Some(p) = l.pulleys.get(&pos) {
            return Some(pulley_origin(p, p.offset).map(|v| v.floor() as i32));
        }
        let e = l.elevators.get(&pos)?;
        Some([e.anchor[0], e.y.floor() as i32, e.anchor[2]])
    })
    .flatten()?;
    let carried = PULLEY_CARRIED
        .with_borrow(|c| c.get(&(dim, pos)).cloned())
        .unwrap_or_default();
    Some((Hand::First, carried, Box::new(move |o| add(origin, o))))
}

/// What [`take_lift`] took, changed by its controls, goes back.
pub(super) fn put_lift(lv: &mut ServerLevel<'_>, pos: [i32; 3], hand: Hand, carried: Carried) {
    hand.put(lv.dim, pos, carried);
    mark_unsaved(lv, pos);
}

/// `ContraptionControlsMovingInteraction.elevatorInteraction` on the server: a click on the
/// contraption controls at offset `local` of the elevator whose pulley is at `key` clicks
/// (`CONTROLLER_CLICK`, `CONTRAPTION_ASSEMBLE`), and the floor its client picked, `target`, is
/// called (`ElevatorTargetFloorPacket`: within 50 blocks, a contact of its column it can
/// reach, `callToContactAndUpdate` unpowered). False when `key` is no running elevator.
pub(super) fn elevator_controls_clicked(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    key: [i32; 3],
    local: [i32; 3],
    target: Option<i32>,
) -> bool {
    let dim = lv.dim;
    let Some((e, listed)) = with_world(|w| {
        let l = &w.dims[dim].lifts;
        let e = l.elevators.get(&key)?.clone();
        let listed = target.is_some_and(|y| {
            l.columns
                .get(&e.column)
                .is_some_and(|c| c.contacts.contains(&y))
        });
        Some((e, listed))
    })
    .flatten() else {
        return false;
    };
    let cell = add(e.anchor, local);
    let at = [
        f64::from(cell[0]) + 0.5,
        e.y + f64::from(local[1]) + 0.5,
        f64::from(cell[2]) + 0.5,
    ];
    let pos = at.map(|v| v.floor() + 0.5);
    let blocks = crate::platform::SoundSource::Blocks;
    for (entry, volume, pitch) in [
        (&create_engine::sound::CONTROLLER_CLICK[..], 1.0, 1.5),
        (&create_engine::sound::CONTRAPTION_ASSEMBLE[..], 0.75, 0.8),
    ] {
        crate::glue::processing::play_entry(
            &mut *lv.host,
            lv.level,
            pos,
            blocks,
            entry,
            volume,
            pitch,
        );
    }
    let Some(y) = target else {
        return true;
    };
    let near = player
        .entity()
        .position(&*lv.host)
        .is_some_and(|p| (0..3).map(|i| (p[i] - at[i]).powi(2)).sum::<f64>() <= 50.0 * 50.0);
    let column = e.column;
    if !near || !listed || y < e.min_contact || y > e.max_contact {
        return true;
    }
    let contact = [column.x, y, column.z];
    if let Some((Block::ElevatorContact, info)) = create_info(lv.block(contact))
        && let Some(f) = info.facing
    {
        call_contact(lv, contact, f, false);
    }
    true
}

/// `ElevatorPulleyBlockEntity.clicked`: a running elevator comes apart at the click
/// (`disassemble`); a still one assembles at its next turn (`assembleNextTick`).
fn elevator_clicked(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let runs = |p| with_world(|w| w.dims[dim].lifts.elevators.contains_key(&p)) == Some(true);
    if let Some(parent) = mirrored(dim, pos) {
        if runs(parent) {
            disassemble_elevator(lv, parent);
        } else {
            stop_pulley(lv, pos, 0);
        }
    } else if runs(pos) {
        disassemble_elevator(lv, pos);
    } else {
        with_world(|w| w.dims[dim].lifts.elevator_clicks.push(pos));
    }
}

/// `LinearActuatorBlockEntity.tick` with `assembleNextTick` set by a click, at the elevator
/// pulley's turn: a still one assembles (`assemble`).
pub(super) fn elevator_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let running = with_world(|w| w.dims[dim].lifts.elevators.contains_key(&pos)) == Some(true);
    if !running {
        assemble_elevator(lv, pos);
    }
    show_change(lv, pos);
}

/// The actors of the elevators, parked ones too (`AbstractContraptionEntity.tick`); while one
/// stalls, the elevator holds. A moving one's contact and doors look at where it is now.
fn tick_elevator_actors(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut elevators: Vec<([i32; 3], bool)> = with_world(|w| {
        let l = &w.dims[dim].lifts;
        PULLEY_CARRIED.with_borrow(|m| {
            let works = |p: &[i32; 3]| m.get(&(dim, *p)).is_some_and(|c| !c.actors.is_empty());
            let all = l.elevators.keys().map(|p| (*p, l.travelling.contains(p)));
            all.filter(|(p, travels)| *travels || works(p)).collect()
        })
    })
    .unwrap_or_default();
    elevators.sort_unstable();
    for (pos, travels) in elevators {
        tick_elevator(lv, pos);
        if travels {
            elevator_passes(lv, pos);
        }
    }
}

fn tick_elevator(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(mut carried) = PULLEY_CARRIED.with_borrow_mut(|c| c.remove(&(dim, pos))) else {
        return;
    };
    let at = with_world(|w| {
        let e = w.dims[dim].lifts.elevators.get(&pos)?;
        let at = [f64::from(e.anchor[0]), e.y, f64::from(e.anchor[2])];
        Some((at, e.arrived))
    })
    .flatten();
    let was = carried.stalled;
    if let Some((at, arrived)) = at {
        for a in &mut carried.actors {
            a.lift = Some(arrived);
        }
        carried.stalled = actors::tick_actors(lv, pos, &mut carried, at);
    }
    super::actor_draw::show_actors(lv, pos, &carried);
    let stalled = carried.stalled;
    PULLEY_CARRIED.with_borrow_mut(|c| c.insert((dim, pos), carried));
    if stalled != was {
        with_world(|w| w.dims[dim].lifts.changes.push(pos));
    }
}

/// The travelling elevator at `pos` where its last tick took it: its contact and doors; one that
/// settled there waits for a call.
fn elevator_passes(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let at = with_world(|w| {
        let l = &mut w.dims[dim].lifts;
        let Some(e) = l.elevators.get(&pos) else {
            l.travelling.remove(&pos);
            return None;
        };
        if e.settled(l.columns.get(&e.column).and_then(|c| c.target)) {
            l.travelling.remove(&pos);
        }
        // The block its contact reaches into (`getActiveAreaOffset`: .65 out of the contact), by
        // the centre of the contact's block.
        let visiting = (e.y + f64::from(e.contact_y) + 0.5).floor() as i32;
        Some((e.column, visiting))
    })
    .flatten();
    let Some((column, visiting)) = at else {
        return;
    };
    // `visitNewPosition`: an elevator contact facing back at it as it passes tells the column's
    // floor (`broadcastFloorData`).
    let moved = VISITED.with_borrow_mut(|v| v.insert((dim, pos), visiting) != Some(visiting));
    if moved {
        let at = [column.x, visiting, column.z];
        if matches!(create_info(lv.block(at)), Some((Block::ElevatorContact, i)) if i.facing == Some(column.side))
        {
            broadcast_floor(lv, column, at);
        }
    }
    elevator_doors(lv, pos);
}

/// The rest of `ElevatorPulleyBlockEntity.tick`, at the elevator's turn: a travelling one moves
/// toward its column's floor and lights its contact as it arrives; a settled one waits for a call.
pub(super) fn move_elevator(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let now = lv.game_time();
    let rpm = speed(dim, pos);
    let stalled =
        PULLEY_CARRIED.with_borrow(|c| c.get(&(dim, pos)).is_some_and(|carried| carried.stalled));
    let done = with_world(|w| {
        let l = &mut w.dims[dim].lifts;
        let e = l.elevators.get_mut(&pos)?;
        let column = e.column;
        let target = l.columns.get(&column).and_then(|c| c.target);
        // `SmartBlockEntity.tick`'s lazy tick, before the rest of each tick: every 4 ticks
        // (`LinearActuatorBlockEntity` rate 3) an elevator standing at its floor lights that
        // floor's contact again (`lazyTick`).
        let standing = e.lazy_tick(pos[1], target);
        let at = |y| [column.x, y, column.z];
        if !l.travelling.contains(&pos) {
            return Some((standing.map(at), None, None));
        }
        if stalled {
            e.hold(pos[1], rpm, target);
            return Some((standing.map(at), None, Some((false, e.offset))));
        }
        let reached = e.tick(pos[1], rpm, target).reached;
        Some((
            standing.map(at),
            reached.map(at),
            Some((e.settled(target), e.offset)),
        ))
    })
    .flatten();
    let Some((standing, reached, moved)) = done else {
        return;
    };
    if let Some(c) = standing {
        trigger_contact(lv, c, now);
    }
    if let Some((settled, offset)) = moved {
        // `triggerContact`: an elevator contact there that isn't lit lights on its next tick.
        if let Some(c) = reached {
            trigger_contact(lv, c, now);
            // `ElevatorPulleyBlockEntity.tick`: arriving at a floor sounds at the magnet.
            super::contraption_sound_v(lv, below(pos, offset as i32), false, 0.75, 0.8);
        }
        if settled {
            show_elevator(lv, pos);
        }
        if settled {
            mark_unsaved(lv, pos);
        } else {
            super::moved_on(lv, pos);
        }
    }
    show_change(lv, pos);
}

/// `ElevatorPulleyBlockEntity.triggerContact`: an elevator contact at `c` that isn't lit lights
/// on its next tick (`activateBlock`, `scheduleActivation`).
fn trigger_contact(lv: &mut ServerLevel<'_>, c: [i32; 3], now: i64) {
    let dim = lv.dim;
    if let Some((Block::ElevatorContact, info)) = create_info(lv.block(c))
        && !info.powering
    {
        with_world(|w| {
            let l = &mut w.dims[dim].lifts;
            l.contact_lit.insert(c);
            l.schedule(c, now);
        });
    }
}

/// `ElevatorContactBlockEntity.tick`'s `deferNameGenerator` (`ElevatorColumn.initNames`), and
/// the contacts whose names or floor changed: saved, sent to those looking at their screen,
/// and the display links reading them told (`notifyGatherers`).
pub(super) fn contact_names(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let due = with_world(|w| std::mem::take(&mut w.dims[dim].lifts.names_due)).unwrap_or_default();
    for key in due {
        with_world(|w| w.dims[dim].lifts.init_column_names(key));
    }
    let changed =
        with_world(|w| std::mem::take(&mut w.dims[dim].lifts.contacts_changed)).unwrap_or_default();
    for pos in changed {
        mark_unsaved(lv, pos);
        crate::glue::display::notify_gatherers(lv, pos);
        // Its door control changed: the doors of an elevator standing at its column follow
        // (`SlidingDoorMovementBehaviour.tick` reads the mode each tick).
        let elevators: Vec<[i32; 3]> = with_world(|w| {
            w.dims[dim]
                .lifts
                .elevators
                .iter()
                .filter(|(_, e)| [e.column.x, e.column.z] == [pos[0], pos[2]])
                .map(|(p, _)| *p)
                .collect()
        })
        .unwrap_or_default();
        for e in elevators {
            elevator_doors(lv, e);
        }
    }
}

/// `CurrentFloorDisplaySource`: the floor the elevator contact at `pos` was last told
/// (`lastReportedCurrentFloor`); None for any other block.
pub(crate) fn contact_floor(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<String> {
    let Some((Block::ElevatorContact, _)) = create_info(lv.block(pos)) else {
        return None;
    };
    let dim = lv.dim;
    Some(
        with_world(|w| {
            w.dims[dim]
                .lifts
                .contacts
                .get(&pos)
                .map(|c| c.floor.clone())
        })
        .flatten()
        .unwrap_or_default(),
    )
}

/// `ElevatorContraption.broadcastFloorData`: the elevator contact at `contact` (facing its
/// column) tells its column's contacts its short name as the floor reached.
fn broadcast_floor(
    lv: &ServerLevel<'_>,
    column: create_engine::elevator::ColumnKey,
    contact: [i32; 3],
) {
    let Some((Block::ElevatorContact, _)) = create_info(lv.block(contact)) else {
        return;
    };
    let dim = lv.dim;
    with_world(|w| {
        let l = &mut w.dims[dim].lifts;
        let name = l
            .contacts
            .get(&contact)
            .map(|c| c.short.clone())
            .unwrap_or_default();
        l.floor_reached(column, &name);
    });
}

/// `SlidingDoorMovementBehaviour.tickOpen` for an elevator's sliding doors: they open while
/// it has arrived at a floor (`ec.arrived`) or stands still on the sides the door control of the contact it is
/// called to lets open (`getElevatorDoorControl`, `shouldOpenAt`: none without a contact there),
/// and close as it leaves, the door in the world each faces out toward opening and closing with
/// it. None opens before the elevator first moved (`firstMovement`). A door is moved only as that
/// answer changes (`shouldUpdate`), so one a player opened or closed stays until the elevator
/// leaves or arrives. An elevator's controls turn no door off (`ElevatorContraption
/// .disableActorOnStart`).
fn elevator_doors(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(e) = with_world(|w| w.dims[dim].lifts.elevators.get(&pos).cloned()).flatten() else {
        return;
    };
    let moved = ELEVATOR_MOVED.with_borrow_mut(|m| {
        if !e.arrived {
            m.insert((dim, pos));
        }
        m.contains(&(dim, pos))
    });
    let stalled = PULLEY_CARRIED.with_borrow(|m| m.get(&(dim, pos)).is_some_and(|c| c.stalled));
    let can_open = e.arrived || !stalled && e.prev.abs() < 1.0 / 128.0;
    // `getCurrentTargetY` and the contact there (`contactAt`); its `DoorControlBehaviour`.
    let control = can_open
        .then(|| {
            let (contact, door) = with_world(|w| {
                let l = &w.dims[dim].lifts;
                let target = e.reachable(l.columns.get(&e.column)?.target)?;
                let contact = [e.column.x, target, e.column.z];
                Some((contact, l.contacts.get(&contact).map_or(0, |c| c.door)))
            })
            .flatten()?;
            let Some((Block::ElevatorContact, _)) = create_info(lv.block(contact)) else {
                return None;
            };
            Some(door)
        })
        .flatten();
    type Door = (usize, [i32; 3], Vec<(String, String)>, String);
    let addons = super::addon::any_door();
    let doors: Vec<Door> = e
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, (_, s))| {
            create_info(*s).is_some_and(|(b, _)| create_engine::dye::is_sliding_door(b))
                || (addons
                    && super::unnum(*s)
                        .is_some_and(|s| super::addon::is_door(&s.block().name(&*lv.host))))
        })
        .filter_map(|(i, (o, s))| {
            let (name, props) = super::name_props(&*lv.host, *s)?;
            Some((i, *o, props, name))
        })
        .collect();
    if doors.is_empty() {
        return;
    }
    let lo = e.blocks.iter().fold([i32::MAX; 3], |m, (o, _)| {
        [m[0].min(o[0]), m[1].min(o[1]), m[2].min(o[2])]
    });
    let hi = e.blocks.iter().fold([i32::MIN; 3], |m, (o, _)| {
        let top = add(*o, [1, 1, 1]);
        [m[0].max(top[0]), m[1].max(top[1]), m[2].max(top[2])]
    });
    let center = [0, 1, 2].map(|i| (f64::from(lo[i]) + f64::from(hi[i])) / 2.0);
    let mut changed = Vec::new();
    let mut sound = None;
    let mut answered = false;
    for (i, o, props, name) in &doors {
        let prop = |k: &str| {
            props
                .iter()
                .find(|(pk, _)| pk == k)
                .map(|(_, v)| v.as_str())
        };
        // `getDoorFacing`: along its facing's axis, away from the structure's middle.
        let Some(facing) = prop("facing").and_then(super::dir_of) else {
            continue;
        };
        let axis = facing.axis();
        let k = match axis {
            Axis::X => 0,
            Axis::Y => 1,
            Axis::Z => 2,
        };
        let f = facing.offset();
        let along = f64::from(o[k]) + 0.5 - f64::from(f[k]) * 0.45 - center[k];
        let Some(out) = Dir::ALL
            .into_iter()
            .find(|d| d.axis() == axis && d.positive() == (along >= 0.0))
        else {
            continue;
        };
        let open = control.is_some_and(|m| create_engine::lifts::door_control_matches(m, out));
        if open && !moved
            || !DOORS.with_borrow_mut(|m| m.entry((dim, pos)).or_default().ask(*o, open))
        {
            continue;
        }
        answered = true;
        if prop("open") == Some(if open { "true" } else { "false" }) {
            continue;
        }
        let set: Vec<(&str, &str)> = props
            .iter()
            .map(|(k, v)| {
                if k == "open" {
                    (k.as_str(), if open { "true" } else { "false" })
                } else {
                    (k.as_str(), v.as_str())
                }
            })
            .collect();
        if let Some(id) = state_with(&*lv.host, name, &set) {
            changed.push((*i, id));
        }
        // An addon's door may have no `half`.
        if prop("half") == Some("upper") {
            continue;
        }
        let here = add(
            [
                e.anchor[0],
                (e.y + f64::from(o[1])).round() as i32,
                e.anchor[2],
            ],
            [o[0], 0, o[2]],
        );
        let world_door = add(here, out.offset());
        let want = if open { "true" } else { "false" };
        if let Some((n, p)) = lv.name_props(world_door)
            && n.ends_with("_door")
            && p.iter()
                .find(|(k, _)| k == "facing")
                .and_then(|(_, v)| super::dir_of(v))
                .is_some_and(|d| d.axis() == axis)
            && p.iter().any(|(k, v)| k == "open" && v != want)
            && !lv.set_property(world_door, "open", want, update_all())
        {
            crate::create_log!(
                "[create] refused moving the door at {world_door:?} with an elevator"
            );
        }
        if open {
            sound = Some(here);
        }
    }
    if answered {
        mark_unsaved(lv, pos);
    }
    if changed.is_empty() {
        return;
    }
    with_world(|w| {
        if let Some(e) = w.dims[dim].lifts.elevators.get_mut(&pos) {
            for (i, id) in &changed {
                if let Some(b) = e.blocks.get_mut(*i) {
                    b.1 = *id;
                }
            }
        }
    });
    if let Some(at) = sound {
        lv.level.play_sound(
            &mut *lv.host,
            "minecraft:block.iron_door.open",
            super::center(at),
            crate::platform::SoundSource::Blocks,
            0.125,
            1.0,
            None,
        );
    }
    show_elevator(lv, pos);
}

/// `ElevatorPulleyBlockEntity.assemble`: the structure under the free blocks below the pulley,
/// with exactly one redstone contact facing sideways, leaves the world; its column's redstone
/// contacts become elevator contacts (`gatherAll`) and it is called to the floor it is at.
fn assemble_elevator(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    use create_engine::elevator::{self, Elevator};
    use create_engine::pulley;
    let dim = lv.dim;
    if !matches!(create_info(lv.block(pos)), Some((Block::ElevatorPulley, _))) {
        return;
    }
    if speed(dim, pos) == 0.0 {
        return;
    }
    // `LinearActuatorBlockEntity.tick`: a normal return from `assemble` forgets the last
    // failure, and the checks below set it again.
    super::set_exception(lv, pos, None);
    let mut i = 1;
    let free = |p| lv.replaceable(p) || !lv.blocked(p);
    let rope = config::rules().max_rope_length;
    let lowest = pulley::extension_range(rope, pos[1], lv.build_range().0) + 1;
    while i <= rope.min(lowest) && free(below(pos, i)) {
        i += 1;
    }
    let offset = i - 1;
    let anchor = below(pos, offset + 1);
    let mut blocks = match gather_under(lv, anchor, offset) {
        Ok(b) => b,
        Err(r) => {
            super::set_exception(lv, pos, Some(&r));
            return;
        }
    };
    // `ElevatorContraption.assemble`: no structure is no failed assembly, nothing to say
    // (`blocks.size() <= 0` returns false before the checks).
    if blocks.is_empty() {
        return;
    }
    // `ElevatorContraption.capture`: its redstone contacts facing sideways; one, no more.
    let contacts: Vec<([i32; 3], Dir)> = blocks
        .iter()
        .filter_map(|(o, s)| match create_info(*s) {
            Some((Block::RedstoneContact, i)) => {
                i.facing.filter(|f| f.axis() != Axis::Y).map(|f| (*o, f))
            }
            _ => None,
        })
        .collect();
    if let Some(r) = elevator::assemble_refused(contacts.len(), false) {
        super::set_exception(lv, pos, Some(&r));
        return;
    }
    let [(local, facing)] = contacts[..] else {
        return;
    };
    let (column, contact_y) = elevator::contraption_column(anchor, local, facing);
    let conflict = with_world(|w| {
        w.dims[dim]
            .lifts
            .columns
            .get(&column)
            .is_some_and(|c| c.active)
    });
    if let Some(r) = elevator::assemble_refused(1, conflict == Some(true)) {
        super::set_exception(lv, pos, Some(&r));
        return;
    }
    let Some(air) = super::preflight_cells(lv, blocks.iter().map(|(o, _)| add(anchor, *o))) else {
        return;
    };
    let (
        mut carried,
        actors::AssemblyRollback {
            taken_parts,
            failed_storage,
            original_glue,
        },
    ) = actors::carry(lv, pos, anchor, &blocks, |_| false);
    let refused = take_blocks(lv, anchor, &blocks, air, &failed_storage);
    super::drop_refused_for(
        lv,
        pos,
        anchor,
        &refused,
        &taken_parts,
        &mut blocks,
        &mut carried,
    );
    if blocks.is_empty() {
        actors::release_storage(lv, pos, |o| add(anchor, o), |_| false);
        actors::return_original_glue(lv, &mut carried, original_glue);
        return;
    }
    // An elevator's controls choose floors: none turns its kind off as it starts
    // (`ElevatorContraption.disableActorOnStart` does nothing), and they forget their filters
    // (`ContraptionControlsMovement.startMoving`).
    carried.disabled.clear();
    for a in &mut carried.actors {
        a.disabled = false;
    }
    for c in &mut carried.controls {
        c.1.filter = None;
    }
    if !carried.actors.is_empty() || !carried.controls.is_empty() || !carried.glue.is_empty() {
        PULLEY_CARRIED.with_borrow_mut(|c| c.insert((dim, pos), carried));
    }
    crate::glue::advancements::assembled(lv, pos, &blocks);
    let (min_y, height) = lv.build_range();
    let range = pulley::extension_range(rope, pos[1], min_y);
    let e = Elevator::new(
        pos[1], anchor, offset, range, column, contact_y, blocks, rope,
    );
    let target = e.floor_now(pos[1]);
    let under = pulley::mirror_cells(pos, anchor, &e.blocks);
    // `ElevatorColumn.gatherAll`: redstone contacts in the column facing it join it.
    for y in min_y..min_y.saturating_add(height) {
        let p = [column.x, y, column.z];
        let Some((Block::RedstoneContact, i)) = create_info(lv.block(p)) else {
            continue;
        };
        if i.facing != Some(column.side) {
            continue;
        }
        let powered = if i.powered { "true" } else { "false" };
        if let Some(s) = state_with(
            &*lv.host,
            "create:elevator_contact",
            &[("facing", dir_name(column.side)), ("powered", powered)],
        ) && !lv.set_num(p, s, update_all())
        {
            crate::create_log!("[create] refused making the contact at {p:?} an elevator contact");
        }
    }
    let here = [column.x, target, column.z];
    with_world(|w| {
        let l = &mut w.dims[dim].lifts;
        l.columns.entry(column).or_default().target = Some(target);
        l.set_active(column, true);
        l.elevators.insert(pos, e);
        l.travelling.insert(pos);
    });
    start_mirrors(lv, pos, under);
    let visiting = with_world(|w| {
        w.dims[dim]
            .lifts
            .elevators
            .get(&pos)
            .map(|e| (e.y + f64::from(e.contact_y) + 0.5).floor() as i32)
    })
    .flatten();
    if let Some(v) = visiting {
        VISITED.with_borrow_mut(|m| m.insert((dim, pos), v));
    }
    let steadies = Steadies::sliding(&config::rules());
    super::cabins::ride(lv, Owner::Anchor(pos, 0), anchor, steadies);
    super::log::touch(dim, [pos]);
    broadcast_floor(lv, column, here);
    show_elevator(lv, pos);
    mark_unsaved(lv, pos);
}

/// `ElevatorPulleyBlockEntity.disassemble`: its column rests; the structure goes back at the
/// nearest whole block (no rope: `shouldCreateRopes` is false).
fn disassemble_elevator(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(mut e) = with_world(|w| {
        let l = &mut w.dims[dim].lifts;
        l.travelling.remove(&pos);
        let e = l.elevators.remove(&pos)?;
        l.set_active(e.column, false);
        Some(e)
    })
    .flatten() else {
        return;
    };
    let origin = e.placed_at();
    // `AbstractContraptionEntity.disassemble` sounds where the structure's anchor lands.
    super::contraption_sound(lv, origin, false);
    ELEVATOR_MOVED.with_borrow_mut(|m| m.remove(&(dim, pos)));
    DOORS.with_borrow_mut(|m| m.remove(&(dim, pos)));
    VISITED.with_borrow_mut(|m| m.remove(&(dim, pos)));
    let mut carried = stop_carried(lv, pos, &mut e.blocks);
    let held = Held::Elevator(e);
    let written = lift_put_back(lv, pos, origin, &held.put_back(pos), &HashSet::new());
    // Whatever it carried goes back, even a structure with no actors, controls or glue: its
    // storage and what the engine kept for its blocks always ride (`release`).
    actors::release(lv, pos, origin, &mut carried, |p| written.contains(&p));
    draw::hide(lv, pos);
    draw::set_pulley_rest(lv, pos, -1);
    // Its floors go with the contraption (a new one is told them again).
    if FLOORS_SENT
        .with_borrow_mut(|m| m.remove(&(dim, pos)))
        .is_some()
    {
        super::actor_draw::write_key(lv, pos, FLOORS, None);
    }
    mark_unsaved(lv, pos);
    release_mirrors(lv, pos, 0);
}

/// Whether the block `facing` of a contact is a contact facing back
/// (`RedstoneContactBlock.hasValidContact`).
fn contact_faces_back(
    read: impl FnOnce([i32; 3]) -> Option<(Block, create_engine::parts::StateInfo)>,
    pos: [i32; 3],
    facing: Dir,
) -> bool {
    let other = match read(add(pos, facing.offset())) {
        Some((Block::RedstoneContact | Block::ElevatorContact, i)) => i.facing,
        _ => None,
    };
    create_engine::elevator::faces_back(facing, other)
}

/// Contacts: redstone contacts power while one faces them (`updateShape`); an elevator contact
/// given a signal calls the elevator to its floor (`neighborChanged`,
/// `callToContactAndUpdate`), and lights while one faces it or an elevator arrived at it
/// (`tick` after `scheduleActivation`).
fn tick_contacts(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let now = lv.game_time();
    let Some((mut checks, due)) = with_world(|w| {
        let l = &mut w.dims[dim].lifts;
        let (due, later): (Vec<_>, Vec<_>) = l.contact_ticks.drain(..).partition(|t| t.1 <= now);
        l.contact_ticks = later;
        (std::mem::take(&mut l.contact_checks), due)
    }) else {
        return;
    };
    checks.sort();
    checks.dedup();
    for pos in checks {
        let Some((block, info)) = create_info(lv.block(pos)) else {
            continue;
        };
        let Some(facing) = info.facing else {
            continue;
        };
        let valid = contact_faces_back(|p| lv.info(p), pos, facing);
        // A contact a moving one powers stays powered until that one leaves it.
        let held = with_world(|w| w.dims[dim].lifts.contact_held.contains(&pos)) == Some(true);
        match block {
            Block::RedstoneContact if info.powered != valid && !(info.powered && held) => {
                if !lv.set_flags(pos, &[("powered", valid)], update_all()) {
                    crate::create_log!("[create] refused powering the contact at {pos:?}");
                }
            }
            Block::ElevatorContact => {
                let signal = lv.has_neighbor_signal(pos);
                if info.powered != signal {
                    if !lv.set_flags(pos, &[("powered", signal)], UPDATE_CLIENTS) {
                        crate::create_log!("[create] refused powering the contact at {pos:?}");
                    } else if signal && !info.calling {
                        call_contact(lv, pos, facing, true);
                    }
                }
                // `updateShape` (the block it faces changed): a contact an elevator lit keeps
                // its light through other neighbour changes.
                if info.powering != valid && !(info.powering && held) {
                    with_world(|w| w.dims[dim].lifts.schedule(pos, now));
                }
            }
            _ => {}
        }
    }
    for (pos, _) in due {
        let (block, info) = match create_info(lv.block(pos)) {
            Some((b @ (Block::ElevatorContact | Block::RedstoneContact), i)) => (b, i),
            _ => continue,
        };
        // `RedstoneContactBlock.tick`: a contact a moving one left powers while one faces it.
        if block == Block::RedstoneContact {
            with_world(|w| w.dims[dim].lifts.contact_held.remove(&pos));
            let valid = info
                .facing
                .is_some_and(|f| contact_faces_back(|p| lv.info(p), pos, f));
            if info.powered != valid && !lv.set_flags(pos, &[("powered", valid)], update_all()) {
                crate::create_log!("[create] refused powering the contact at {pos:?}");
            }
            continue;
        }
        let lit = with_world(|w| w.dims[dim].lifts.contact_lit.remove(&pos)) == Some(true);
        let should = lit
            || info
                .facing
                .is_some_and(|f| contact_faces_back(|p| lv.info(p), pos, f));
        with_world(|w| {
            let held = &mut w.dims[dim].lifts.contact_held;
            if lit {
                held.insert(pos);
            } else {
                held.remove(&pos);
            }
        });
        // A contact whose light is unchanged writes nothing; one refused tells no neighbour.
        if info.powering != should && !lv.set_flags(pos, &[("powering", should)], UPDATE_CLIENTS) {
            crate::create_log!("[create] refused lighting the contact at {pos:?}");
            continue;
        }
        lv.update_signal_neighbors(pos);
    }
}

/// `ElevatorContactBlock.callToContactAndUpdate`: this contact calls, the others of its column
/// stop calling and go dark on their next tick, and the column's elevator sets off to it.
fn call_contact(lv: &mut ServerLevel<'_>, pos: [i32; 3], facing: Dir, powered: bool) {
    let dim = lv.dim;
    let Some((Block::ElevatorContact, info)) = create_info(lv.block(pos)) else {
        return;
    };
    // A contact already calling (and powered, when it is told so) has nothing to write.
    if !info.calling || (powered && !info.powered) {
        let written = if powered {
            lv.set_flags(pos, &[("calling", true), ("powered", true)], UPDATE_CLIENTS)
        } else {
            lv.set_flags(pos, &[("calling", true)], UPDATE_CLIENTS)
        };
        if !written {
            crate::create_log!("[create] refused the call of the contact at {pos:?}");
            return;
        }
    }
    lv.update_signal_neighbors(pos);
    let column = create_engine::elevator::column_of(pos, facing);
    let others: Vec<i32> = with_world(|w| {
        w.dims[dim]
            .lifts
            .columns
            .get(&column)
            .map(|c| c.contacts.clone())
    })
    .flatten()
    .unwrap_or_default();
    let now = lv.game_time();
    for y in others {
        let p = [pos[0], y, pos[2]];
        if p == pos {
            continue;
        }
        let Some((Block::ElevatorContact, other)) = create_info(lv.block(p)) else {
            continue;
        };
        if other.calling && !lv.set_flags(p, &[("calling", false)], UPDATE_CLIENTS) {
            crate::create_log!("[create] refused ending the call of the contact at {p:?}");
        }
        with_world(|w| w.dims[dim].lifts.schedule(p, now));
    }
    let called = with_world(|w| w.dims[dim].lifts.call(column, pos[1])).unwrap_or_default();
    for pulley in called {
        mark_unsaved(lv, pulley);
    }
}

// ---------------------------------------------------------------------------------------------
// Parts

struct LiftPart(Block);

#[crate::platform::sunrise_part]
impl BlockPart for LiftPart {
    /// A right click on a clockwork bearing, rope pulley or elevator pulley with an empty hand,
    /// not sneaking (`useItemOn`): a running clock or elevator comes apart, else it assembles on
    /// the next tick; a rope pulley looks at its speed again (`assembleNextTick`).
    fn use_item_on(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let block = self.0;
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            // Only the rope pulley passes where the others fail (`PulleyBlock.useItemOn`).
            crate::platform::HostSide::Client(host) if block == Block::RopePulley => {
                let player = host.player(event.click.player)?;
                return block_use::rope_pulley(
                    player.may_build(&*host) == Some(true),
                    crate::glue::items::sneaking(&*host, player),
                    event.click.stack.is_none(),
                )
                .map(crate::glue::click_result);
            }
            crate::platform::HostSide::Client(host) => {
                return super::bearings::predict_actuator(host, event.click);
            }
        };
        use_lift(host, block, event.click)
    }
}

/// `useItemOn` of the clockwork bearing, rope pulley or elevator pulley `block` on the server.
pub(in crate::glue) fn use_lift(
    host: &mut dyn crate::platform::ServerHost,
    block: Block,
    click: &crate::platform::BlockClick<'_>,
) -> Option<InteractionResult> {
    let c = clicker(&*host, click);
    if block == Block::RopePulley {
        let may_build = c.player.is_some_and(|p| p.may_build(&*host) == Some(true));
        block_use::rope_pulley(may_build, c.sneaking, c.held.is_none())?;
    } else if let Err(answer) = super::bearings::actuator_answer(&*host, &c) {
        return answer;
    }
    let pos = click.pos;
    // A click answers only when the level was there to take it.
    in_click_level(host, click, |lv| {
        let dim = lv.dim;
        match block {
            Block::ClockworkBearing => {
                let running =
                    with_world(|w| w.dims[dim].lifts.clocks.contains_key(&pos)) == Some(true);
                if running {
                    disassemble_clock(lv, pos);
                } else {
                    with_world(|w| w.dims[dim].lifts.clock_checks.push(pos));
                }
            }
            Block::RopePulley => {
                with_world(|w| w.dims[dim].lifts.pulley_checks.push(pos));
            }
            _ => elevator_clicked(lv, pos),
        }
    })
    .map(|()| InteractionResult::Success)
}

/// `ElevatorColumn.get(level, new ColumnCoords(x, z, facing)) != null` for a contact at `pos`
/// facing `facing` (never up or down): a column exists there, with an elevator or another
/// contact than the one at height `own` (whose block entity keeps the column it joined).
fn facing_column(dim: usize, pos: [i32; 3], facing: Dir, own: Option<i32>) -> bool {
    if facing.axis() == Axis::Y {
        return false;
    }
    let key = create_engine::elevator::column_of(pos, facing);
    with_world(|w| {
        w.dims[dim]
            .lifts
            .columns
            .get(&key)
            .is_some_and(|c| c.active || c.contacts.iter().any(|y| Some(*y) != own))
    }) == Some(true)
}

/// `RedstoneContactBlock.onWrenched` / `ElevatorContactBlock.onWrenched` after the wrench
/// turned the contact at `pos`: a redstone contact now facing an elevator column becomes its
/// elevator contact, an elevator contact facing up, down or no column a redstone contact
/// (`setBlockAndUpdate` with `copyProperties`: its facing and power).
pub(crate) fn contact_wrenched(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some((block, info)) = create_info(lv.block(pos)) else {
        return;
    };
    let Some(facing) = info.facing else {
        return;
    };
    let column = facing_column(lv.dim, pos, facing, Some(pos[1]));
    let to = match block {
        Block::RedstoneContact if column => "create:elevator_contact",
        Block::ElevatorContact if !column => "create:redstone_contact",
        _ => return,
    };
    let powered = if info.powered { "true" } else { "false" };
    if let Some(s) = state_with(
        &*lv.host,
        to,
        &[("facing", dir_name(facing)), ("powered", powered)],
    ) && !lv.set_num(pos, s, update_all())
    {
        crate::create_log!("[create] refused turning the contact at {pos:?} into {to}");
    }
}

struct ContactPart;

#[crate::platform::sunrise_part]
impl BlockPart for ContactPart {
    /// `RedstoneContactBlock.getStateForPlacement`: facing away from the player's view, or onto
    /// the clicked face when sneaking or a contact is there; powered when a contact faces back.
    fn state_for_placement(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let (level, server) = states::level_view(level);
        let name = level.state_block(event.state)?;
        if name != "create:redstone_contact" {
            return None;
        }
        let cx = event.context;
        let pos = [cx.pos.x, cx.pos.y, cx.pos.z];
        let (yaw, pitch, sneaking) = states::placement_view(cx.source);
        let clicked_face = Dir::from_index(cx.face as i32)?;
        let ctx = create_engine::place::Context {
            yaw,
            pitch,
            sneaking,
            clicked_face,
            operator: false,
        };
        let (facing, powered) = create_engine::place::redstone_contact(ctx, |d| {
            contact_faces_back(|p| states::level_info_at(level, p), pos, d)
        });
        // `RedstoneContactItem.getPlacementState`: swap to an elevator contact if it faces a
        // live column (`copyProperties`). Only the server tracks active columns.
        let name = if server
            && super::super::world::level_index(event.dimension.key().id())
                .is_some_and(|dim| facing_column(dim, pos, facing, None))
        {
            "create:elevator_contact"
        } else {
            "create:redstone_contact"
        };
        let text = format!("{name}[facing={},powered={powered}]", dir_name(facing));
        Some(level.block_state_id(&text))
    }

    /// `ElevatorContactBlock.useItemOn`: anything but the wrench opens its screen (Create opens
    /// it on the client; here the server sends what the contact holds).
    fn use_item_on(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            crate::platform::HostSide::Client(host) => {
                let (Block::ElevatorContact, _) = crate::glue::client_state(&*host, event.state)?
                else {
                    return None;
                };
                let held = event.click.stack.map(|s| s.item().name(&*host));
                return block_use::elevator_contact(crate::glue::items::wrench::engine_held(
                    held.as_deref(),
                ))
                .map(crate::glue::click_result);
            }
        };
        use_contact(host, event.state, event.click)
    }

    /// A contact's signal toward the reader on `face` (`getSignal`).
    fn block_signal(&self, level: &dyn LevelHost, event: &mut BlockSignalEvent) {
        let Some((block, info)) = states::id(event.state).and_then(create_info) else {
            return;
        };
        let Some(face) = Dir::from_index(event.face as i32) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        match block {
            Block::ElevatorContact => {
                let reader = add(pos, face.offset());
                let reader_is_contact = matches!(
                    states::level_info_at(level, reader),
                    Some((Block::ElevatorContact, _))
                );
                event.signal =
                    create_engine::elevator::contact_signal(info.powering, reader_is_contact);
            }
            Block::RedstoneContact => {
                if let Some(facing) = info.facing {
                    event.signal = create_engine::elevator::redstone_contact_signal(
                        info.powered,
                        facing,
                        face.opposite(),
                    );
                }
            }
            _ => {}
        }
    }

    /// `isSignalSource`: an elevator contact while powering, a redstone contact while powered.
    fn is_signal_source(&self, _level: &dyn LevelHost, event: &mut IsSignalSourceEvent) {
        match states::id(event.state).and_then(create_info) {
            Some((Block::ElevatorContact, i)) if i.powering => event.source = true,
            Some((Block::RedstoneContact, i)) if i.powered => event.source = true,
            _ => {}
        }
    }
}

/// `ElevatorContactBlock.useItemOn` on the server.
pub(in crate::glue) fn use_contact(
    host: &mut dyn crate::platform::ServerHost,
    state: crate::platform::BlockState,
    click: &crate::platform::BlockClick<'_>,
) -> Option<InteractionResult> {
    let (Block::ElevatorContact, _) = states::id(state).and_then(create_info)? else {
        return None;
    };
    let c = clicker(&*host, click);
    block_use::elevator_contact(crate::glue::items::wrench::engine_held(c.held.as_deref()))?;
    let player = c.player?;
    let pos = click.pos;
    in_click_level(host, click, |lv| {
        if !c.fake {
            crate::glue::display::contact_screen::open(lv, player, pos);
        }
    })
    .map(|()| InteractionResult::Success)
}

// ---------------------------------------------------------------------------------------------
// Saved with the block entities, in the column format an older version kept

/// Running clocks, pulleys and elevators of a column, as an older version saved them under
/// `create_lifts` and their block entities keep them now (their block states as text): `kind` 0 a clock, 1 a pulley, 2 an elevator, its numbers in `nums` (floats
/// as their bits), and its blocks. A column with none leaves no key, a stale one included.
pub(super) fn chunk_save(lv: &ServerLevel<'_>, chunk: [i32; 2], data: &mut Compound) {
    let dim = lv.dim;
    let Some((all, targets)) = with_world(|w| {
        let l = &w.dims[dim].lifts;
        let mut v = l.column(chunk[0], chunk[1]);
        v.sort_by_key(|(p, _)| *p);
        // A column's floor call is kept with its elevator.
        let targets: Vec<Option<i32>> = v
            .iter()
            .map(|(_, h)| match h {
                Held::Elevator(e) => l.columns.get(&e.column).and_then(|c| c.target),
                _ => None,
            })
            .collect();
        (v, targets)
    }) else {
        return;
    };
    if all.is_empty() {
        data.remove(&"create_lifts".into());
        return;
    }
    let list = all
        .iter()
        .zip(targets)
        .map(|((pos, held), target)| Tag::Compound(lift_to_nbt(lv, *pos, held, target)))
        .collect();
    data.insert("create_lifts".into(), Tag::List(list));
}

/// One of them, its column called to floor `target`.
pub(super) fn lift_to_nbt(
    lv: &dyn Names,
    pos: [i32; 3],
    held: &Held,
    target: Option<i32>,
) -> Compound {
    let key = (lv.dim(), pos);
    let blocks_tags = |c: &mut Compound, suffix: &str, blocks: &[([i32; 3], u32)]| {
        c.insert(
            format!("blocks{suffix}").as_str().into(),
            Tag::IntArray(blocks.iter().flat_map(|(o, _)| *o).collect()),
        );
        let states = blocks
            .iter()
            .map(|(_, s)| Tag::String(lv.state_text(*s).unwrap_or_default().as_str().into()))
            .collect();
        c.insert(format!("states{suffix}").as_str().into(), Tag::List(states));
    };
    let mut c = Compound::new();
    c.insert("pos".into(), Tag::IntArray(pos.to_vec()));
    doors_to_nbt(&mut c, key);
    // What its storage blocks hold (`MountedStorageManager`), and its glue, controls and the
    // kinds they turned off.
    if let Some(t) = actors::storage_to_nbt(lv, pos) {
        c.insert("storage".into(), t);
    }
    super::cabins::save(lv, pos, &mut c);
    PULLEY_CARRIED.with_borrow(|m| {
        if let Some(k) = m.get(&key) {
            actors::extras_to_nbt(&mut c, k);
        }
    });
    match held {
        Held::Clock(k) => {
            blocks_tags(&mut c, "", &k.hour);
            if let Some((_, m)) = &k.minute {
                blocks_tags(&mut c, "2", m);
                let mut minute = Compound::new();
                MINUTE_CARRIED.with_borrow(|m| {
                    if let Some(k) = m.get(&key) {
                        actors::extras_to_nbt(&mut minute, k);
                    }
                });
                c.insert(MINUTE.into(), Tag::Compound(minute));
            }
        }
        Held::Pulley(p) => blocks_tags(&mut c, "", &p.blocks),
        Held::Elevator(e) => blocks_tags(&mut c, "", &e.blocks),
    }
    lift_numbers(&mut c, held, target);
    c
}

/// What the doors of the elevator at `key` go by.
fn doors_to_nbt(c: &mut Compound, key: (usize, [i32; 3])) {
    // An elevator that moved since it assembled (`MovementContext.firstMovement` false, saved as
    // `FirstMovement`): its doors open at floors again after a load.
    if ELEVATOR_MOVED.with_borrow(|m| m.contains(&key)) {
        c.insert("moved".into(), Tag::Byte(1));
    }
    if let Some(doors) = DOORS.with_borrow(|m| m.get(&key).map(Asked::to_nbt)) {
        c.insert(DOORS_ASKED.into(), doors);
    }
}

/// What rides the pulley, elevator or clock at `pos` besides its storage.
pub(super) fn with_carried(dim: usize, pos: [i32; 3], mut change: impl FnMut(&mut Carried)) {
    for hand in [Hand::First, Hand::Minute] {
        hand.carried(|m| {
            if let Some(c) = m.get_mut(&(dim, pos)) {
                change(c);
            }
        });
    }
}

/// The numbers of a running clock, pulley or elevator (and the floor `target` its column is
/// called to), into its saved structure's compound: where it is, how it moves, its limit.
fn lift_numbers(c: &mut Compound, held: &Held, target: Option<i32>) {
    let bits = |f: f32| f.to_bits() as i32;
    let (kind, nums) = match held {
        Held::Clock(k) => (
            0,
            vec![
                k.facing.index(),
                i32::from(k.clock.hands.index()),
                bits(k.clock.hour),
                bits(k.clock.minute),
                bits(k.rpm),
                k.minute.as_ref().map_or(0, |(r, _)| *r),
            ],
        ),
        Held::Pulley(p) => {
            super::limit_to_nbt(c, p.limit);
            // The other mod's pulley whose pair it hangs; Create's own saves none, as before.
            match &p.family {
                Some(f) => c.insert(ROPE_FAMILY.into(), Tag::String(f.as_str().into())),
                None => c.remove(&ROPE_FAMILY.into()),
            };
            let mut nums = vec![
                p.anchor[0],
                p.anchor[1],
                p.anchor[2],
                p.initial,
                bits(p.offset),
                p.range,
                bits(p.rpm),
                i32::from(p.waiting),
            ];
            nums.extend(p.mirrors.into_iter().flatten());
            (1, nums)
        }
        Held::Elevator(e) => {
            let (y_hi, y_lo) = crate::glue::f64_to_halves(e.y);
            (
                2,
                vec![
                    e.anchor[0],
                    e.anchor[1],
                    e.anchor[2],
                    e.initial,
                    bits(e.offset),
                    y_hi,
                    y_lo,
                    bits(e.prev),
                    i32::from(e.arrived),
                    e.range,
                    e.column.x,
                    e.column.z,
                    e.column.side.index(),
                    e.contact_y,
                    e.min_contact,
                    e.max_contact,
                    i32::from(target.is_some()),
                    target.unwrap_or(0),
                ],
            )
        }
    };
    c.insert("kind".into(), Tag::IntArray(vec![kind]));
    c.insert("nums".into(), Tag::IntArray(nums));
}

/// The numbers of the running clock, pulley or elevator at `pos` as they are now, into its saved
/// structure.
pub(super) fn live_lift(dim: usize, pos: [i32; 3], c: &mut Compound) {
    let running = with_world(|w| {
        let l = &w.dims[dim].lifts;
        if let Some(k) = l.clocks.get(&pos) {
            return Some((Held::Clock(k.clone()), None));
        }
        if let Some(p) = l.pulleys.get(&pos) {
            return Some((Held::Pulley(p.clone()), None));
        }
        let e = l.elevators.get(&pos)?;
        let target = l.columns.get(&e.column).and_then(|c| c.target);
        Some((Held::Elevator(e.clone()), target))
    })
    .flatten();
    if let Some((held, target)) = running {
        lift_numbers(c, &held, target);
        doors_to_nbt(c, (dim, pos));
    }
    PULLEY_CARRIED.with_borrow(|m| {
        if let Some(carried) = m.get(&(dim, pos)) {
            super::actor_state::save(c, carried);
        }
    });
    if let Some(Tag::Compound(c)) = c.get_mut(&MINUTE.into()) {
        MINUTE_CARRIED.with_borrow(|m| {
            if let Some(carried) = m.get(&(dim, pos)) {
                super::actor_state::save(c, carried);
            }
        });
    }
}

/// A saved structure's blocks (`blocks{suffix}`: offsets, three each; `states{suffix}`: a state
/// text each). None when either is missing, the offsets are not whole threes or the two differ
/// in length; a state the game no longer has drops its block.
fn saved_blocks(
    host: &dyn crate::platform::Host,
    c: &Compound,
    suffix: &str,
) -> Option<Vec<([i32; 3], u32)>> {
    let Some(Tag::IntArray(o)) = c.get(&format!("blocks{suffix}").as_str().into()) else {
        return None;
    };
    let Some(Tag::List(s)) = c.get(&format!("states{suffix}").as_str().into()) else {
        return None;
    };
    let offsets = crate::glue::records::<3, _>(o)?;
    if offsets.len() != s.len() {
        return None;
    }
    Some(
        offsets
            .iter()
            .zip(s)
            .filter_map(|(o, s)| {
                let Tag::String(s) = s else { return None };
                Some((*o, state_of_text(host, &s.to_string_lossy())?))
            })
            .collect(),
    )
}

/// The tallest level's height: no rope of a save is longer, whatever `maxRopeLength` was.
const LONGEST_ROPE: i32 = 4096;

/// One structure `chunk_save` wrote, read without publishing anything: its position, what it
/// holds and its column's floor call. None for an entry that is damaged (a missing or ragged
/// array, a direction or hand arrangement that is none, a rope range out of bounds).
fn decode_saved(host: &dyn crate::platform::Host, c: &Compound) -> Option<Saved> {
    let Some(Tag::IntArray(p)) = c.get(&"pos".into()) else {
        return None;
    };
    let Some(Tag::IntArray(n)) = c.get(&"nums".into()) else {
        return None;
    };
    let Some(Tag::IntArray(kind)) = c.get(&"kind".into()) else {
        return None;
    };
    let [kind] = kind[..] else {
        return None;
    };
    let [x, y, z] = p[..] else {
        return None;
    };
    let pos = [x, y, z];
    let at = |i: usize| n.get(i).copied();
    let f = crate::glue::f32_from_int_bits;
    let ropes = |i: usize| Some(at(i)?.clamp(0, LONGEST_ROPE));
    let mut call = None;
    let held = match kind {
        0 => Held::Clock(create_engine::lifts::RunningClock {
            clock: create_engine::clock::Clock {
                hour: f(at(2)?),
                minute: f(at(3)?),
                hands: create_engine::clock::Hands::from_index(u8::try_from(at(1)?).ok()?),
                ..Default::default()
            },
            facing: Dir::from_index(at(0)?)?,
            rpm: f(at(4)?),
            hour: saved_blocks(host, c, "")?,
            // A saved second hand that can't be read fails the whole clock.
            minute: if c.contains_key(&"blocks2".into()) {
                Some((at(5).unwrap_or(0), saved_blocks(host, c, "2")?))
            } else {
                None
            },
        }),
        1 => {
            let range = ropes(5)?;
            let mut x = create_engine::pulley::Pulley::new(
                [at(0)?, at(1)?, at(2)?],
                ropes(3)?,
                range,
                saved_blocks(host, c, "")?,
            );
            x.offset = f(at(4)?).clamp(0.0, range as f32);
            x.rpm = f(at(6)?);
            x.waiting = at(7) == Some(1);
            x.mirrors = match n.get(8..) {
                Some(&[x, y, z]) => Some([x, y, z]),
                _ => None,
            };
            // A family that isn't text is damage, not Create's rope.
            x.family = match c.get(&ROPE_FAMILY.into()) {
                None => None,
                Some(Tag::String(f)) => Some(f.to_string_lossy()),
                Some(_) => return None,
            };
            Held::Pulley(x)
        }
        2 => {
            let column = create_engine::elevator::ColumnKey {
                x: at(10)?,
                z: at(11)?,
                side: Dir::from_index(at(12)?)?,
            };
            if at(16) == Some(1) {
                call = Some((column, at(17)?));
            }
            let range = ropes(9)?;
            Held::Elevator(create_engine::elevator::Elevator {
                anchor: [at(0)?, at(1)?, at(2)?],
                initial: ropes(3)?,
                offset: f(at(4)?).clamp(0.0, range as f32),
                y: crate::glue::f64_from_halves(at(5)?, at(6)?),
                prev: f(at(7)?),
                arrived: at(8)? != 0,
                range,
                column,
                contact_y: at(13)?,
                min_contact: at(14)?,
                max_contact: at(15)?,
                blocks: saved_blocks(host, c, "")?,
                lazy: create_engine::block_entity::SmartBlockEntity::new(
                    create_engine::elevator::LAZY_TICK_RATE,
                ),
            })
        }
        _ => return None,
    };
    Some((pos, held, call))
}

/// Up to 0.2.9 a clock kept what both its hands carry as one: what of it is the minute hand's,
/// made of `blocks`, taken out of `both`.
fn split_minute(both: &mut Carried, blocks: &[([i32; 3], u32)]) -> Carried {
    let blocks: HashSet<[i32; 3]> = blocks.iter().map(|b| b.0).collect();
    let own = |o: &[i32; 3]| blocks.contains(o);
    Carried {
        controls: both.controls.extract_if(.., |c| own(&c.0)).collect(),
        rollers: both.rollers.extract_if(.., |r| own(&r.0)).collect(),
        glue: both
            .glue
            .extract_if(.., |g| blocks.iter().any(|b| g.contains(*b)))
            .collect(),
        disabled: both.disabled.clone(),
        ..Carried::default()
    }
}

/// One structure `chunk_save` wrote, with what it carries published under its position. None, and
/// nothing published, for a damaged one and one whose anchor moves another.
pub(super) fn read_saved(lv: &ServerLevel<'_>, c: &Compound) -> Option<Saved> {
    let dim = lv.dim;
    let Some((pos, mut held, call)) = decode_saved(&*lv.host, c) else {
        crate::create_log!("[create] skipped a damaged saved lift in a column");
        return None;
    };
    if super::anchor_moves(dim, pos) {
        return None;
    }
    actors::storage_from_nbt(lv, pos, c.get(&"storage".into()));
    super::cabins::load(lv, pos, c);
    if c.contains_key(&"moved".into()) {
        ELEVATOR_MOVED.with_borrow_mut(|m| m.insert((dim, pos)));
    }
    if let Some(doors) = Asked::from_nbt(c.get(&DOORS_ASKED.into())) {
        DOORS.with_borrow_mut(|m| m.insert((dim, pos), doors));
    }
    if let Held::Pulley(x) = &mut held {
        x.limit = super::saved_limit(c);
    }
    // Its actors found again from its blocks, with what it carried besides.
    let mut extras = actors::extras_from_nbt(&*lv.host, c);
    if let Held::Clock(k) = &mut held
        && let Some((_, blocks)) = &k.minute
    {
        let minute = match c.get(&MINUTE.into()) {
            Some(Tag::Compound(m)) => actors::extras_from_nbt(&*lv.host, m),
            _ => split_minute(&mut extras, blocks),
        };
        let found = actors::bearing_actors(&*lv.host, blocks);
        let mut minute = actors::with_extras(found, &minute);
        // `AbstractContraptionEntity.readAdditional`'s `Stalled`.
        minute.stalled = minute.actors.iter().any(|a| a.stall);
        k.clock.stalled[Hand::Minute as usize] = minute.stalled;
        Hand::Minute.put(dim, pos, minute);
    }
    let carried = match &mut held {
        Held::Pulley(x) => {
            actors::with_extras(actors::bearing_actors(&*lv.host, &x.blocks), &extras)
        }
        Held::Elevator(e) => {
            actors::with_extras(actors::bearing_actors(&*lv.host, &e.blocks), &extras)
        }
        Held::Clock(k) => {
            let found = actors::bearing_actors(&*lv.host, &k.hour);
            let mut hour = actors::with_extras(found, &extras);
            hour.stalled = hour.actors.iter().any(|a| a.stall);
            k.clock.stalled[Hand::First as usize] = hour.stalled;
            hour
        }
    };
    Hand::First.put(dim, pos, carried);
    Some((pos, held, call))
}

/// What `chunk_save` wrote: saved structures wait for their blocks; elevators' columns keep
/// their floor calls (`lifts_from_nbt`, `load_lifts`). A damaged entry is skipped whole, and
/// publishes nothing (its storage, carried extras and flags stay out).
pub(super) fn chunk_load(lv: &mut ServerLevel<'_>, data: &Compound) {
    let Some(Tag::List(list)) = data.get(&"create_lifts".into()) else {
        return;
    };
    let dim = lv.dim;
    let mut saved: Vec<Saved> = Vec::with_capacity(list.len());
    for t in list {
        let Tag::Compound(c) = t else { continue };
        saved.extend(read_saved(lv, c));
    }
    with_world(|w| {
        let l = &mut w.dims[dim].lifts;
        let mut held = Vec::with_capacity(saved.len());
        for (pos, h, call) in saved {
            if let Some((key, y)) = call {
                l.columns.entry(key).or_default().target = Some(y);
            }
            held.push((pos, h));
        }
        l.load(held.into_iter());
    });
}

/// Elevator contacts' names, door setting and floor shown (`ElevatorContactBlockEntity.write`:
/// `ShortName`, `LongName`, `LastReportedCurrentFloor`, and the door behaviour's `DoorControl`),
/// as an older version saved them under `create_contacts`, by position; none (a stale key
/// gone) for a column with none.
pub(super) fn contacts_save(lv: &ServerLevel<'_>, chunk: [i32; 2], data: &mut Compound) {
    let dim = lv.dim;
    let list: Vec<Tag> = with_world(|w| {
        let mut here: Vec<_> = w.dims[dim]
            .lifts
            .contacts
            .iter()
            .filter(|(p, _)| [p[0] >> 4, p[2] >> 4] == chunk)
            .collect();
        here.sort_by_key(|(p, _)| **p);
        here.into_iter()
            .map(|(p, c)| {
                let mut t = contact_to_tag(c);
                t.insert("Pos".into(), Tag::IntArray(p.to_vec()));
                Tag::Compound(t)
            })
            .collect()
    })
    .unwrap_or_default();
    if list.is_empty() {
        data.remove(&"create_contacts".into());
    } else {
        data.insert("create_contacts".into(), Tag::List(list));
    }
}

fn contact_to_tag(c: &create_engine::lifts::ContactNames) -> Compound {
    let door = create_engine::lifts::DOOR_CONTROLS
        .get(usize::from(c.door))
        .copied()
        .unwrap_or("all");
    let text = |s: &str| Tag::String(s.into());
    Compound::from([
        ("ShortName".into(), text(&c.short)),
        ("LongName".into(), text(&c.long)),
        ("LastReportedCurrentFloor".into(), text(&c.floor)),
        ("DoorControl".into(), text(&door.to_uppercase())),
    ])
}

/// What the elevator contact at `pos` holds, taken with it, as its block entity saves it.
pub(super) fn carry_contact(dim: usize, pos: [i32; 3]) -> Option<Tag> {
    let names = with_world(|w| w.dims[dim].lifts.take_contact(pos)).flatten()?;
    Some(Tag::List(vec![Tag::Compound(contact_to_tag(&names))]))
}

/// The keys of `ElevatorContactBlockEntity.write`, as a command, a structure or an item's data
/// gives them.
pub(super) const GIVEN: [&str; 4] = [
    "ShortName",
    "LongName",
    "LastReportedCurrentFloor",
    "DoorControl",
];

/// `ElevatorContactBlockEntity.read`: the contact at `pos` takes what `tag` gives of [`GIVEN`].
pub(super) fn contact_given(lv: &mut ServerLevel<'_>, pos: [i32; 3], tag: &Compound) {
    let given = |k: &&str| Some(((*k).into(), tag.get(&(*k).into())?.clone()));
    let given: Vec<_> = GIVEN.iter().filter_map(given).collect();
    if given.is_empty() {
        return;
    }
    let dim = lv.dim;
    let mut contact = with_world(|w| {
        let held = w.dims[dim].lifts.contacts.get(&pos);
        contact_to_tag(&held.cloned().unwrap_or_default())
    })
    .unwrap_or_default();
    contact.extend(given);
    contact.insert("Pos".into(), Tag::IntArray(pos.to_vec()));
    let list = Tag::List(vec![Tag::Compound(contact)]);
    contacts_load(lv, &Compound::from([("create_contacts".into(), list)]));
    with_world(|w| w.dims[dim].lifts.contacts_changed.push(pos));
}

/// What `contacts_save` wrote.
pub(super) fn contacts_load(lv: &mut ServerLevel<'_>, data: &Compound) {
    let Some(Tag::List(list)) = data.get(&"create_contacts".into()) else {
        return;
    };
    let text = |c: &Compound, k: &str| match c.get(&k.into()) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => String::new(),
    };
    let dim = lv.dim;
    with_world(|w| {
        let l = &mut w.dims[dim].lifts;
        for t in list {
            let Tag::Compound(c) = t else { continue };
            let Some(Tag::IntArray(p)) = c.get(&"Pos".into()) else {
                continue;
            };
            let [x, y, z] = p[..] else { continue };
            let door = text(c, "DoorControl").to_lowercase();
            l.contacts.insert(
                [x, y, z],
                create_engine::lifts::ContactNames {
                    short: text(c, "ShortName"),
                    long: text(c, "LongName"),
                    door: create_engine::lifts::DOOR_CONTROLS
                        .iter()
                        .position(|d| *d == door)
                        .unwrap_or(0) as u8,
                    floor: text(c, "LastReportedCurrentFloor"),
                },
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::TestServer;

    const AIR: &str = "minecraft:air";
    const WATER: &str = "minecraft:water";
    const ROPE: &str = "create:rope[waterlogged=false]";
    const WET_ROPE: &str = "create:rope[waterlogged=true]";
    const MAGNET: &str = "create:pulley_magnet[waterlogged=false]";
    const WET_MAGNET: &str = "create:pulley_magnet[waterlogged=true]";
    const POPPY: &str = "minecraft:poppy";
    const STONE: &str = "minecraft:stone";
    const BEDROCK: &str = "minecraft:bedrock";

    fn server() -> TestServer {
        TestServer::with_states(&[
            (AIR, 0),
            (WATER, 1),
            (ROPE, 2),
            (WET_ROPE, 3),
            (MAGNET, 4),
            (WET_MAGNET, 5),
            (POPPY, 6),
            (STONE, 7),
            (BEDROCK, 8),
        ])
    }

    /// Create's rope and magnet in [`server`]'s states (all of one block there).
    fn stock(s: &TestServer) -> super::super::ropes::Parts {
        super::super::ropes::Parts {
            rope: s.state(ROPE).block(),
            magnet: s.state(MAGNET).block(),
            rope_states: [Some(s.state(ROPE)), Some(s.state(WET_ROPE))],
            magnet_states: [Some(s.state(MAGNET)), Some(s.state(WET_MAGNET))],
        }
    }

    /// `Block.UPDATE_CLIENTS | Block.UPDATE_MOVE_BY_PISTON`, spelled out.
    fn expected_flags() -> BlockUpdateFlags {
        BlockUpdateFlags::CLIENTS | BlockUpdateFlags::MOVE_BY_PISTON
    }

    #[test]
    fn assembly_removes_the_rope_bottom_up_with_clients_and_move_by_piston() {
        let mut s = server();
        let pulley = [0, 70, 0];
        s.place([0, 69, 0], ROPE);
        s.place([0, 68, 0], WET_ROPE);
        s.place([0, 67, 0], MAGNET);
        let (air, water) = (s.state(AIR), s.state(WATER));
        let parts = stock(&s);
        let mut lv = s.level();

        let ropes = ropes_below(&lv, pulley, 3, &parts);
        assert_eq!(
            ropes,
            [([0, 67, 0], false), ([0, 68, 0], true), ([0, 69, 0], false)]
        );
        assert!(remove_ropes(&mut lv, &ropes, air, Some(water)));

        let flags = expected_flags();
        assert_eq!(
            s.writes,
            [
                ([0, 67, 0], air, flags),
                ([0, 68, 0], water, flags),
                ([0, 69, 0], air, flags),
            ]
        );
        assert!(
            s.writes
                .iter()
                .all(|(.., f)| !f.contains(BlockUpdateFlags::KNOWN_SHAPE))
        );
    }

    #[test]
    fn stopping_places_the_magnet_and_rope_with_clients_and_move_by_piston() {
        let mut s = server();
        let pulley = [0, 70, 0];
        s.place([0, 68, 0], WATER);
        let (magnet, rope, wet_rope) = (s.state(MAGNET), s.state(ROPE), s.state(WET_ROPE));
        let parts = stock(&s);
        place_ropes(&mut s.level(), pulley, 3, Some(&parts));

        let flags = expected_flags();
        assert_eq!(
            s.writes,
            [
                ([0, 67, 0], magnet, flags),
                ([0, 69, 0], rope, flags),
                ([0, 68, 0], wet_rope, flags),
            ]
        );
        assert!(
            s.writes
                .iter()
                .all(|(.., f)| !f.contains(BlockUpdateFlags::KNOWN_SHAPE))
        );
    }

    #[test]
    fn stopping_breaks_a_block_without_collision_with_drops_before_placing() {
        let mut s = server();
        s.place([0, 67, 0], POPPY);
        s.place([0, 68, 0], POPPY);
        let poppy = s.state(POPPY);
        s.hollow.insert(poppy);
        let (magnet, rope) = (s.state(MAGNET), s.state(ROPE));
        let parts = stock(&s);
        place_ropes(&mut s.level(), [0, 70, 0], 3, Some(&parts));

        assert_eq!(s.destroyed, [([0, 67, 0], true), ([0, 68, 0], true)]);
        assert_eq!(s.blocks[&[0, 67, 0]], magnet);
        assert_eq!(s.blocks[&[0, 68, 0]], rope);
    }

    #[test]
    fn stopping_breaks_a_solid_block_without_drops_before_placing() {
        let mut s = server();
        s.place([0, 67, 0], STONE);
        s.place([0, 69, 0], STONE);
        let (magnet, rope) = (s.state(MAGNET), s.state(ROPE));
        let parts = stock(&s);
        place_ropes(&mut s.level(), [0, 70, 0], 3, Some(&parts));

        assert_eq!(s.destroyed, [([0, 67, 0], false), ([0, 69, 0], false)]);
        assert_eq!(s.blocks[&[0, 67, 0]], magnet);
        assert_eq!(s.blocks[&[0, 69, 0]], rope);
    }

    #[test]
    fn stopping_keeps_water_and_waterlogs_the_magnet_and_rope() {
        let mut s = server();
        s.place([0, 67, 0], WATER);
        s.place([0, 68, 0], WATER);
        let (wet_magnet, wet_rope) = (s.state(WET_MAGNET), s.state(WET_ROPE));
        let parts = stock(&s);
        place_ropes(&mut s.level(), [0, 70, 0], 3, Some(&parts));

        assert!(s.destroyed.is_empty());
        assert_eq!(s.blocks[&[0, 67, 0]], wet_magnet);
        assert_eq!(s.blocks[&[0, 68, 0]], wet_rope);
    }

    #[test]
    fn stopping_does_not_break_air() {
        let mut s = server();
        for y in 67..70 {
            s.place([0, y, 0], AIR);
        }
        let (magnet, rope) = (s.state(MAGNET), s.state(ROPE));
        let parts = stock(&s);
        place_ropes(&mut s.level(), [0, 70, 0], 3, Some(&parts));

        assert!(s.destroyed.is_empty());
        assert_eq!(s.blocks[&[0, 67, 0]], magnet);
        assert_eq!(s.blocks[&[0, 68, 0]], rope);
        assert_eq!(s.blocks[&[0, 69, 0]], rope);
    }

    #[test]
    fn stopping_leaves_an_unbreakable_block_alone() {
        let mut s = server();
        s.place([0, 67, 0], BEDROCK);
        s.place([0, 68, 0], BEDROCK);
        let (bedrock, rope) = (s.state(BEDROCK), s.state(ROPE));
        // `getDestroySpeed`: -1.
        s.destroy_speeds.insert(bedrock, -1.0);
        let parts = stock(&s);
        place_ropes(&mut s.level(), [0, 70, 0], 3, Some(&parts));

        assert!(s.destroyed.is_empty());
        assert_eq!(s.blocks[&[0, 67, 0]], bedrock);
        assert_eq!(s.blocks[&[0, 68, 0]], bedrock);
        assert_eq!(s.writes, [([0, 69, 0], rope, expected_flags())]);
    }

    /// A saved clock entry at `[1, 64, 1]`: `blocks` (offsets) and a state text each in `states`.
    fn clock_entry(blocks: &[i32], states: &[&str], facing: i32, hands: i32) -> Compound {
        let mut c = Compound::new();
        c.insert("pos".into(), Tag::IntArray(vec![1, 64, 1]));
        c.insert("kind".into(), Tag::IntArray(vec![0]));
        let bits = |f: f32| f.to_bits() as i32;
        c.insert(
            "nums".into(),
            Tag::IntArray(vec![facing, hands, bits(0.0), bits(0.0), bits(8.0), 0]),
        );
        c.insert("blocks".into(), Tag::IntArray(blocks.to_vec()));
        c.insert(
            "states".into(),
            Tag::List(states.iter().map(|s| Tag::String((*s).into())).collect()),
        );
        c
    }

    /// `entry` as an elevator that moved (`moved`).
    fn moved(mut entry: Compound) -> Compound {
        entry.insert("moved".into(), Tag::Byte(1));
        entry
    }

    fn lifts_data(entries: Vec<Compound>) -> Compound {
        let mut data = Compound::new();
        data.insert(
            "create_lifts".into(),
            Tag::List(entries.into_iter().map(Tag::Compound).collect()),
        );
        data
    }

    fn saved_in_column() -> usize {
        with_world(|w| w.dims[0].lifts.column(0, 0).len()).unwrap()
    }

    #[test]
    fn loading_skips_damaged_entries_and_publishes_nothing_of_them() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::lifts::tests::loading_skips_damaged_entries_and_publishes_nothing_of_them",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let mut lv = s.level();
                    let one = [0, 0, 0];
                    let damaged = vec![
                        // Offsets that are not whole threes.
                        moved(clock_entry(&[0, 0, 0, 1], &[STONE], 2, 0)),
                        // More states than blocks.
                        moved(clock_entry(&one, &[STONE, STONE], 2, 0)),
                        // A direction that is none.
                        moved(clock_entry(&one, &[STONE], 6, 0)),
                        moved(clock_entry(&one, &[STONE], -1, 0)),
                        // A hand arrangement that is no byte.
                        moved(clock_entry(&one, &[STONE], 2, 300)),
                        moved(clock_entry(&one, &[STONE], 2, -1)),
                    ];
                    chunk_load(&mut lv, &lifts_data(damaged));
                    assert!(ELEVATOR_MOVED.with_borrow(std::collections::HashSet::is_empty));
                    assert!(PULLEY_CARRIED.with_borrow(HashMap::is_empty));
                    assert_eq!(saved_in_column(), 0);

                    let good = moved(clock_entry(&one, &[STONE], 2, 1));
                    chunk_load(&mut lv, &lifts_data(vec![good]));
                    assert!(ELEVATOR_MOVED.with_borrow(|m| m.contains(&(0, [1, 64, 1]))));
                    assert_eq!(saved_in_column(), 1);
                });
            },
        );
    }

    #[test]
    fn saving_a_column_with_none_removes_the_stale_keys_and_sorts_contacts() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;
        use create_engine::lifts::ContactNames;

        isolated_assembly(
            "glue::contraptions::lifts::tests::saving_a_column_with_none_removes_the_stale_keys_and_sorts_contacts",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    let mut data = Compound::new();
                    data.insert("create_lifts".into(), Tag::List(Vec::new()));
                    data.insert("create_contacts".into(), Tag::List(Vec::new()));
                    chunk_save(&lv, [0, 0], &mut data);
                    contacts_save(&lv, [0, 0], &mut data);
                    assert!(data.is_empty());

                    let at: Vec<[i32; 3]> = (0..12).rev().map(|i| [i, 64, 15 - i]).collect();
                    with_world(|w| {
                        for p in &at {
                            w.dims[0].lifts.contacts.insert(
                                *p,
                                ContactNames {
                                    short: format!("{}", p[0]),
                                    ..ContactNames::default()
                                },
                            );
                        }
                    });
                    contacts_save(&lv, [0, 0], &mut data);
                    let Some(Tag::List(list)) = data.get(&"create_contacts".into()) else {
                        panic!("contacts were not saved");
                    };
                    let saved: Vec<Vec<i32>> = list
                        .iter()
                        .map(|t| match t {
                            Tag::Compound(c) => match c.get(&"Pos".into()) {
                                Some(Tag::IntArray(p)) => p.clone(),
                                _ => panic!("no position"),
                            },
                            _ => panic!("not a compound"),
                        })
                        .collect();
                    let mut sorted = saved.clone();
                    sorted.sort();
                    assert_eq!(saved.len(), 12);
                    assert_eq!(saved, sorted);
                });
            },
        );
    }

    #[test]
    fn a_contact_takes_what_its_data_gives() {
        use crate::glue::contraptions::Contraptions;
        use crate::glue::subsystem::Subsystem;
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::lifts::tests::a_contact_takes_what_its_data_gives",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let mut lv = s.level();
                    let (pos, block) = ([1, 64, 2], Block::ElevatorContact);
                    let held = || {
                        with_world(|w| w.dims[0].lifts.contacts.get(&pos).cloned())
                            .flatten()
                            .unwrap()
                    };
                    let text = |s: &str| Tag::String(s.into());
                    let none = Compound::from([("DoorControl".into(), text("NONE"))]);
                    let name = Compound::from([("ShortName".into(), text("7"))]);
                    Contraptions.load_placed(&mut lv, pos, block, &none);
                    Contraptions.load_entity(&mut lv, pos, block, &name);
                    assert_eq!((held().door, held().short), (5, "7".to_owned()));
                    // Its column has it as it was last set, whatever a command once gave.
                    let kept = create_engine::lifts::ContactNames { door: 2, ..held() };
                    let list = Tag::List(vec![Tag::Compound(contact_to_tag(&kept))]);
                    let mut saved = none.clone();
                    saved.insert("ElevatorContact".into(), list);
                    Contraptions.load_saved(&mut lv, pos, block, &saved);
                    assert_eq!(held(), kept);
                    let keys = Contraptions.saved_keys(block);
                    assert!(GIVEN.iter().all(|k| keys.contains(k)));
                });
            },
        );
    }

    /// A pulley running at 64 rpm moves 64 / 512 blocks a tick; clients are told 0 while an
    /// actor stalls it (`ContraptionStallPacket`).
    #[test]
    fn a_stalled_pulley_is_shown_at_rest() {
        use crate::glue::trains::test_server::{BELT, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::lifts::tests::a_stalled_pulley_is_shown_at_rest",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    // Any block with a block entity in the fake level holds what is shown.
                    let pos = [0, 70, 0];
                    let belt = s.state(BELT);
                    assert!(s.level().set_state(pos, belt, update_all()));
                    let mut p = create_engine::pulley::Pulley::new([0, 60, 0], 3, 20, Vec::new());
                    p.rpm = 64.0;
                    with_world(|w| w.dims[0].lifts.pulleys.insert(pos, p));
                    let per_tick = |s: &mut TestServer, stalled: bool| {
                        PULLEY_CARRIED.with_borrow_mut(|c| {
                            c.insert(
                                (0, pos),
                                Carried {
                                    stalled,
                                    ..Carried::default()
                                },
                            )
                        });
                        show_pulley(&mut s.level(), pos);
                        let Some(Tag::Compound(shown)) = s.entity_data[&pos].get(&draw::KEY.into())
                        else {
                            panic!("nothing shown");
                        };
                        match shown.get(&"PerTick".into()) {
                            Some(Tag::Float(bits)) => f32::from_bits(*bits),
                            other => panic!("no speed: {other:?}"),
                        }
                    };
                    assert_eq!(per_tick(&mut s, true), 0.0);
                    assert_eq!(per_tick(&mut s, false), 0.125);
                });
            },
        );
    }

    /// A called floor is saved with the pulley of the elevator it calls, whose column is not the
    /// contact's: both are saved as of the call.
    #[test]
    fn a_call_marks_the_called_elevators_pulley_for_saving() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;
        const CONTACT: &str =
            "create:elevator_contact[calling=false,facing=west,powered=false,powering=false]";
        const CALLING: &str =
            "create:elevator_contact[calling=true,facing=west,powered=false,powering=false]";

        isolated_assembly(
            "glue::contraptions::lifts::tests::a_call_marks_the_called_elevators_pulley_for_saving",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(CONTACT, 0), (CALLING, 1)], |_| {});
                with_test_world(world, || {
                    let (pulley, contact) = ([15, 80, 0], [16, 70, 0]);
                    let state = s.state(CONTACT);
                    assert!(s.level().set_state(contact, state, update_all()));
                    let column = create_engine::elevator::column_of(contact, Dir::West);
                    let e = create_engine::elevator::Elevator::new(
                        80,
                        [15, 76, 0],
                        3,
                        20,
                        column,
                        0,
                        vec![([0; 3], 1)],
                        384,
                    );
                    with_world(|w| w.dims[0].lifts.elevators.insert(pulley, e));
                    persist::clear();
                    call_contact(&mut s.level(), contact, Dir::West, false);
                    let target = with_world(|w| w.dims[0].lifts.columns[&column].target);
                    assert_eq!(target, Some(Some(70)));
                    assert!(persist::marked(0, pulley));
                });
            },
        );
    }

    /// `SlidingDoorMovementBehaviour` registered for an addon's door: open at a floor, on the
    /// sides its contact's door control lets open, and closed on the way.
    #[test]
    fn an_addons_sliding_door_opens_at_a_floor_and_closes_as_the_elevator_leaves() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;
        const CONTACT: &str =
            "create:elevator_contact[calling=false,facing=west,powered=false,powering=false]";
        const SHUT: &str = "example:sliding[facing=west,open=false]";
        const AJAR: &str = "example:sliding[facing=west,open=true]";
        const PLAIN: &str = "example:plain[facing=west,open=false]";
        const WORLD: [&str; 2] = [
            "example:oak_door[facing=west,open=false]",
            "example:oak_door[facing=west,open=true]",
        ];

        isolated_assembly(
            "glue::contraptions::lifts::tests::an_addons_sliding_door_opens_at_a_floor_and_closes_as_the_elevator_leaves",
            || {
                let states = [
                    (CONTACT, 0),
                    (SHUT, 0),
                    (AJAR, 1),
                    (PLAIN, 0),
                    (WORLD[0], 0),
                    (WORLD[1], 1),
                ];
                let (mut s, world) = TestServer::with_extra_states(&[], &states, |r| {
                    r.block_key("example:sliding");
                    r.block_key("example:plain");
                    r.block_key("example:oak_door");
                    crate::api::contraptions::register_sliding_door(r, "example:sliding").unwrap();
                });
                let [shut, ajar, plain] =
                    [SHUT, AJAR, PLAIN].map(|name| super::super::num(s.state(name)));
                with_test_world(world, || {
                    let (pulley, contact) = ([15, 80, 0], [16, 70, 0]);
                    let state = s.state(CONTACT);
                    assert!(s.level().set_state(contact, state, update_all()));
                    let column = create_engine::elevator::column_of(contact, Dir::West);
                    let blocks = vec![([0; 3], shut), ([1, 0, 0], plain)];
                    let mut e = create_engine::elevator::Elevator::new(
                        80,
                        [15, 76, 0],
                        3,
                        20,
                        column,
                        0,
                        blocks,
                        384,
                    );
                    e.arrived = true;
                    with_world(|w| {
                        let l = &mut w.dims[0].lifts;
                        l.columns.entry(column).or_default().target = Some(70);
                        l.elevators.insert(pulley, e);
                    });
                    let doors = |s: &mut TestServer, arrived| {
                        with_world(|w| {
                            let e = w.dims[0].lifts.elevators.get_mut(&pulley).unwrap();
                            e.arrived = arrived;
                            e.prev = if arrived { 0.0 } else { 0.25 };
                        });
                        elevator_doors(&mut s.level(), pulley);
                        let e = with_world(|w| w.dims[0].lifts.elevators[&pulley].clone());
                        e.unwrap().blocks.iter().map(|b| b.1).collect::<Vec<_>>()
                    };
                    assert_eq!(
                        doors(&mut s, true),
                        [shut, plain],
                        "not before it first moved"
                    );
                    assert_eq!(doors(&mut s, false), [shut, plain]);
                    assert_eq!(doors(&mut s, true), [ajar, plain]);
                    assert_eq!(doors(&mut s, false), [shut, plain]);
                    // The door in the world it faces goes with it, though it has no `half`.
                    let front = [14, 76, 0];
                    let [closed, open] = WORLD.map(|name| s.state(name));
                    assert!(s.level().set_state(front, closed, update_all()));
                    assert_eq!(doors(&mut s, true), [ajar, plain]);
                    assert_eq!(s.level().block_state(front), Some(open));
                    assert_eq!(doors(&mut s, false), [shut, plain]);
                    assert_eq!(s.level().block_state(front), Some(closed));
                });
            },
        );
    }

    /// #1494: a door moves only as what it is asked changes, over a save too.
    #[test]
    fn an_elevators_door_stays_as_a_player_left_it_until_it_leaves() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;
        const CONTACT: &str =
            "create:elevator_contact[calling=false,facing=west,powered=false,powering=false]";
        const SHUT: &str = "create:brass_door[facing=west,half=lower,hinge=left,open=false,powered=false,visible=true]";
        const AJAR: &str = "create:brass_door[facing=west,half=lower,hinge=left,open=true,powered=false,visible=true]";

        isolated_assembly(
            "glue::contraptions::lifts::tests::an_elevators_door_stays_as_a_player_left_it_until_it_leaves",
            || {
                let states = [(CONTACT, 0), (SHUT, 0), (AJAR, 1)];
                let (mut s, world) = TestServer::with_extra_states(&[], &states, |_| {});
                let [shut, ajar] = [SHUT, AJAR].map(|name| super::super::num(s.state(name)));
                with_test_world(world, || {
                    let (pulley, contact) = ([15, 80, 0], [16, 70, 0]);
                    let state = s.state(CONTACT);
                    assert!(s.level().set_state(contact, state, update_all()));
                    let column = create_engine::elevator::column_of(contact, Dir::West);
                    let e = create_engine::elevator::Elevator::new(
                        80,
                        [15, 76, 0],
                        3,
                        20,
                        column,
                        0,
                        vec![([0; 3], ajar)],
                        384,
                    );
                    with_world(|w| {
                        let l = &mut w.dims[0].lifts;
                        l.columns.entry(column).or_default().target = Some(70);
                        l.elevators.insert(pulley, e);
                    });
                    let door = |s: &mut TestServer, arrived, by_hand: Option<u32>| {
                        with_world(|w| {
                            let e = w.dims[0].lifts.elevators.get_mut(&pulley).unwrap();
                            e.arrived = arrived;
                            e.prev = if arrived { 0.0 } else { 0.25 };
                            if let Some(id) = by_hand {
                                e.blocks[0].1 = id;
                            }
                        });
                        elevator_doors(&mut s.level(), pulley);
                        with_world(|w| w.dims[0].lifts.elevators[&pulley].blocks[0].1).unwrap()
                    };
                    assert_eq!(
                        door(&mut s, true, None),
                        ajar,
                        "it stays before it first moved"
                    );
                    assert_eq!(door(&mut s, false, None), shut);
                    assert_eq!(door(&mut s, false, Some(ajar)), ajar, "opened on the way");
                    assert_eq!(door(&mut s, true, Some(shut)), ajar);
                    assert_eq!(door(&mut s, true, Some(shut)), shut, "shut at the floor");

                    let saved = {
                        let e = with_world(|w| w.dims[0].lifts.elevators[&pulley].clone()).unwrap();
                        lift_to_nbt(&s.level(), pulley, &Held::Elevator(e), Some(70))
                    };
                    forget();
                    with_world(|w| w.dims[0].lifts.elevators.remove(&pulley));
                    let (_, held, _) = read_saved(&s.level(), &saved).unwrap();
                    let Held::Elevator(e) = held else {
                        unreachable!()
                    };
                    with_world(|w| w.dims[0].lifts.elevators.insert(pulley, e));
                    assert_eq!(door(&mut s, true, None), shut, "still so after a save");
                    assert_eq!(door(&mut s, false, None), shut);
                    assert_eq!(door(&mut s, true, None), ajar);

                    // Without rotation it stands still between floors.
                    door(&mut s, false, None);
                    with_world(|w| {
                        w.dims[0].lifts.elevators.get_mut(&pulley).unwrap().prev = 0.0;
                    });
                    elevator_doors(&mut s.level(), pulley);
                    let now = with_world(|w| w.dims[0].lifts.elevators[&pulley].blocks[0].1);
                    assert_eq!(now, Some(ajar), "standing still");
                });
            },
        );
    }

    /// #663: `ElevatorPulleyBlockEntity.clicked` takes a running elevator apart inside the click,
    /// before any tick; clicked again, the still pulley has its `assembleNextTick` set.
    #[test]
    fn a_click_takes_a_running_elevator_apart_at_once() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;
        const ELEVATOR: &str = "create:elevator_pulley[facing=north]";

        isolated_assembly(
            "glue::contraptions::lifts::tests::a_click_takes_a_running_elevator_apart_at_once",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(ELEVATOR, 0)], |_| {});
                with_test_world(world, || {
                    let pulley = [0, 70, 0];
                    let (elevator, stone) = (s.state(ELEVATOR), s.state(STONE));
                    assert!(s.level().set_state(pulley, elevator, update_all()));
                    let column = create_engine::elevator::ColumnKey {
                        x: 1,
                        z: 0,
                        side: Dir::West,
                    };
                    let e = create_engine::elevator::Elevator::new(
                        70,
                        [0, 66, 0],
                        3,
                        20,
                        column,
                        0,
                        vec![([0; 3], super::super::num(stone))],
                        384,
                    );
                    with_world(|w| w.dims[0].lifts.elevators.insert(pulley, e));
                    elevator_clicked(&mut s.level(), pulley);
                    let l = |f: fn(&create_engine::lifts::Lifts) -> bool| {
                        with_world(|w| f(&w.dims[0].lifts)) == Some(true)
                    };
                    assert!(l(|l| l.elevators.is_empty()));
                    assert!(l(|l| l.elevator_clicks.is_empty()));
                    assert_eq!(s.level().block_state([0, 66, 0]), Some(stone));
                    elevator_clicked(&mut s.level(), pulley);
                    assert!(l(|l| l.elevator_clicks == [[0, 70, 0]]));
                });
            },
        );
    }

    #[test]
    fn putting_back_empty_extras_removes_the_stale_entry() {
        let mut s = server();
        let pos = [3, 70, 3];
        let glue = create_engine::actors::Carried {
            glue: vec![create_engine::glue::Glue::span([0; 3], [1; 3])],
            ..Carried::default()
        };
        let mut lv = s.level();
        put_lift(&mut lv, pos, Hand::First, glue);
        assert!(PULLEY_CARRIED.with_borrow(|m| m.contains_key(&(0, pos))));
        put_lift(&mut lv, pos, Hand::First, Carried::default());
        assert!(!PULLEY_CARRIED.with_borrow(|m| m.contains_key(&(0, pos))));
    }

    // -----------------------------------------------------------------------------------------
    // Elevators: a failed start says why, and a stop sounds.

    const ELEVATOR: &str = "create:elevator_pulley[facing=north]";
    const CONTACT_WEST: &str = "create:redstone_contact[facing=west,powered=false,powering=false]";
    const CONTACT_EAST: &str = "create:redstone_contact[facing=east,powered=false,powering=false]";

    /// The `LastException` of the block entity at `pos`: its message key, arguments and
    /// position.
    fn exception(s: &TestServer, pos: [i32; 3]) -> Option<(String, Vec<String>, Option<i64>)> {
        use crate::platform::Tag;
        let Tag::Compound(c) = s
            .entity_data
            .get(&pos)?
            .get(&super::super::LAST_EXCEPTION.into())?
        else {
            return None;
        };
        let text = |k: &str| match c.get(&k.into()) {
            Some(Tag::String(s)) => Some(s.to_string_lossy()),
            _ => None,
        };
        let args = match c.get(&"Args".into()) {
            Some(Tag::List(l)) => l
                .iter()
                .filter_map(|t| match t {
                    Tag::String(s) => Some(s.to_string_lossy()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let position = match c.get(&"Position".into()) {
            Some(Tag::Long(p)) => Some(*p),
            _ => None,
        };
        Some((text("Key")?, args, position))
    }

    /// An elevator pulley at `pulley` with a block entity and a motor west of it turning at 16
    /// rpm, over `anchor_name` right below it.
    fn elevator(
        s: &mut TestServer,
        pulley: [i32; 3],
        motor: [i32; 3],
        anchor: [i32; 3],
        anchor_name: &str,
    ) {
        use crate::glue::trains::test_server::MOTOR;
        s.place(pulley, ELEVATOR);
        s.fake.level.block_entity(pulley);
        s.entity_data.insert(pulley, Compound::new());
        s.place(motor, MOTOR);
        s.place(anchor, anchor_name);
        let (p, m, a) = (
            super::super::num(s.state(ELEVATOR)),
            super::super::num(s.state(MOTOR)),
            super::super::num(s.state(anchor_name)),
        );
        with_world(|w| {
            w.apply_block_change(0, pulley, 0, p, false);
            w.apply_block_change(0, motor, 0, m, false);
            w.apply_block_change(0, anchor, 0, a, false);
            w.read_motor_setting(0, motor, 16);
            w.tick(0, &mut Vec::new());
        });
    }

    fn elevator_assembles(s: &mut TestServer, pulley: [i32; 3]) {
        with_world(|w| w.dims[0].request_assembly(create_engine::Block::ElevatorPulley, pulley));
        crate::glue::contraptions::anchor_turn(&mut s.level(), pulley);
    }

    fn extra_states() -> [(&'static str, u16); 3] {
        [(ELEVATOR, 0), (CONTACT_WEST, 0), (CONTACT_EAST, 1)]
    }

    /// An elevator without a contact says so, and a contact added for the next start clears it.
    #[test]
    fn an_elevator_without_a_contact_says_so_and_forgets_it_once_it_has_one() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::lifts::tests::an_elevator_without_a_contact_says_so_and_forgets_it_once_it_has_one",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &extra_states(), |_| {});
                with_test_world(world, || {
                    let (pulley, motor, anchor) = ([0, 70, 0], [-1, 70, 0], [0, 69, 0]);
                    elevator(&mut s, pulley, motor, anchor, STONE);
                    elevator_assembles(&mut s, pulley);
                    let (key, args, _) = exception(&s, pulley).expect("a reason");
                    assert_eq!(key, "no_contacts");
                    assert!(args.is_empty(), "{args:?}");
                    assert!(with_world(|w| w.dims[0].lifts.elevators.is_empty()) == Some(true));

                    s.place(anchor, CONTACT_WEST);
                    elevator_assembles(&mut s, pulley);
                    assert_eq!(exception(&s, pulley), None, "a successful start clears it");
                    assert!(
                        with_world(|w| w.dims[0].lifts.elevators.contains_key(&pulley))
                            == Some(true),
                        "the elevator runs"
                    );
                });
            },
        );
    }

    /// Two horizontal contacts on the structure refuse the start with `too_many_contacts`.
    #[test]
    fn an_elevator_with_too_many_contacts_says_so() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::glue::Glue;

        isolated_assembly(
            "glue::contraptions::lifts::tests::an_elevator_with_too_many_contacts_says_so",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &extra_states(), |_| {});
                with_test_world(world, || {
                    let (pulley, motor, anchor) = ([0, 70, 0], [-1, 70, 0], [0, 69, 0]);
                    elevator(&mut s, pulley, motor, anchor, STONE);
                    s.place([1, 69, 0], CONTACT_WEST);
                    s.place([-1, 69, 0], CONTACT_EAST);
                    with_world(|w| {
                        w.dims[0].glue.push(Glue::span(anchor, [1, 69, 0]));
                        w.dims[0].glue.push(Glue::span([-1, 69, 0], anchor));
                    });
                    elevator_assembles(&mut s, pulley);
                    let (key, _, _) = exception(&s, pulley).expect("a reason");
                    assert_eq!(key, "too_many_contacts");
                    assert!(with_world(|w| w.dims[0].lifts.elevators.is_empty()) == Some(true));
                });
            },
        );
    }

    /// Another elevator already active in the structure's column refuses the start with
    /// `column_conflict`.
    #[test]
    fn an_elevator_in_an_active_column_says_so() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::lifts::tests::an_elevator_in_an_active_column_says_so",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &extra_states(), |_| {});
                with_test_world(world, || {
                    let (pulley, motor, anchor) = ([0, 70, 0], [-1, 70, 0], [0, 69, 0]);
                    elevator(&mut s, pulley, motor, anchor, CONTACT_WEST);
                    let (column, _) =
                        create_engine::elevator::contraption_column(anchor, [0, 0, 0], Dir::West);
                    with_world(|w| {
                        w.dims[0].lifts.columns.entry(column).or_default().active = true
                    });
                    elevator_assembles(&mut s, pulley);
                    let (key, _, _) = exception(&s, pulley).expect("a reason");
                    assert_eq!(key, "column_conflict");
                    assert!(with_world(|w| w.dims[0].lifts.elevators.is_empty()) == Some(true));
                });
            },
        );
    }

    /// An elevator clicked apart sounds once, at the block its structure lands at.
    #[test]
    fn an_elevator_sounds_once_as_it_stops() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::lifts::tests::an_elevator_sounds_once_as_it_stops",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &extra_states(), |_| {});
                with_test_world(world, || {
                    let (pulley, motor, anchor) = ([0, 70, 0], [-1, 70, 0], [0, 69, 0]);
                    elevator(&mut s, pulley, motor, anchor, CONTACT_WEST);
                    elevator_assembles(&mut s, pulley);
                    assert!(
                        with_world(|w| w.dims[0].lifts.elevators.contains_key(&pulley))
                            == Some(true),
                        "the elevator runs"
                    );
                    elevator_clicked(&mut s.level(), pulley);
                    assert!(
                        with_world(|w| w.dims[0].lifts.elevators.is_empty()) == Some(true),
                        "the elevator comes apart"
                    );
                    assert_eq!(
                        s.sounds
                            .iter()
                            .filter(|s| *s == "create:contraption_disassemble")
                            .count(),
                        1
                    );
                });
            },
        );
    }

    /// An elevator finds its structure past what has no collision shape, which stays.
    #[test]
    fn an_elevator_assembles_past_what_has_no_collision_shape() {
        use crate::glue::trains::test_server::{GRASS, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::lifts::tests::an_elevator_assembles_past_what_has_no_collision_shape",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &extra_states(), |_| {});
                with_test_world(world, || {
                    let (pulley, motor, anchor) = ([0, 70, 0], [-1, 70, 0], [0, 67, 0]);
                    let grass = s.state(GRASS);
                    s.hollow.insert(grass);
                    s.place([0, 69, 0], GRASS);
                    elevator(&mut s, pulley, motor, anchor, CONTACT_WEST);
                    elevator_assembles(&mut s, pulley);
                    let offset = with_world(|w| {
                        let e = w.dims[0].lifts.elevators.get(&pulley)?;
                        Some(e.offset)
                    });
                    assert_eq!(offset.flatten(), Some(2.0));
                    assert_eq!(s.blocks.get(&[0, 69, 0]), Some(&grass));
                });
            },
        );
    }

    /// An elevator arriving at a floor sounds once at the magnet (`.75` and `.8`).
    #[test]
    fn an_elevator_arriving_sounds_once_at_its_magnet() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::lifts::tests::an_elevator_arriving_sounds_once_at_its_magnet",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &extra_states(), |_| {});
                with_test_world(world, || {
                    let (pulley, motor, anchor) = ([0, 70, 0], [-1, 70, 0], [0, 69, 0]);
                    elevator(&mut s, pulley, motor, anchor, CONTACT_WEST);
                    elevator_assembles(&mut s, pulley);
                    let (column, now) = with_world(|w| {
                        let l = &w.dims[0].lifts;
                        let e = l.elevators.get(&pulley)?;
                        Some((e.column, l.columns.get(&e.column)?.target?))
                    })
                    .flatten()
                    .expect("a running elevator with a floor");
                    with_world(|w| {
                        w.dims[0].lifts.columns.get_mut(&column).unwrap().target = Some(now - 3)
                    });
                    for _ in 0..600 {
                        tick_elevator_actors(&mut s.level());
                        move_elevator(&mut s.level(), pulley);
                        if s.sounds
                            .iter()
                            .any(|s| s == "create:contraption_disassemble")
                        {
                            break;
                        }
                    }
                    assert_eq!(
                        s.sounds
                            .iter()
                            .filter(|s| *s == "create:contraption_disassemble")
                            .count(),
                        1,
                        "it arrives at the floor below"
                    );
                    assert_eq!(s.sounds_volume.last(), Some(&(0.35 * 0.75, 0.75 * 0.8)));
                });
            },
        );
    }

    /// Up to 0.2.9 both hands' extras were saved as one: each hand has its own blocks' again.
    #[test]
    fn an_older_save_s_clock_gives_each_hand_what_its_blocks_carry() {
        use create_engine::actors::{Controls, RollerSettings};
        use create_engine::glue::Glue;
        let hour = Glue::span([0, 1, 0], [1, 1, 0]);
        let minute = Glue::span([0, 2, 0], [1, 2, 0]);
        let mut both = Carried {
            controls: vec![
                ([1, 1, 0], Controls::default()),
                ([1, 2, 0], Controls::default()),
            ],
            rollers: vec![([0, 2, 0], RollerSettings::default())],
            glue: vec![hour, minute],
            disabled: vec![None],
            ..Carried::default()
        };
        let of = split_minute(&mut both, &[([0, 2, 0], 1), ([1, 2, 0], 1)]);
        assert_eq!((both.glue, of.glue), (vec![hour], vec![minute]));
        assert_eq!(
            (both.controls[0].0, of.controls[0].0),
            ([1, 1, 0], [1, 2, 0])
        );
        assert_eq!((both.rollers.len(), of.rollers.len()), (0, 1));
        assert_eq!((both.disabled.len(), of.disabled.len()), (1, 1));
    }

    /// `AbstractContraptionEntity.readAdditional`'s `Stalled`, for each hand on its own.
    #[test]
    fn a_clock_hand_that_was_held_is_held_as_it_is_read_back() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;
        const DRILL: &str = "create:mechanical_drill[facing=east]";

        isolated_assembly(
            "glue::contraptions::lifts::tests::a_clock_hand_that_was_held_is_held_as_it_is_read_back",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(DRILL, 0)], |_| {});
                with_test_world(world, || {
                    let pos = [0, 70, 0];
                    let drill = super::super::num(s.state(DRILL));
                    let hands = [vec![([0, 1, 0], drill)], vec![([0, 2, 0], drill)]];
                    for stalled in [[true, false], [false, true]] {
                        for (hand, blocks) in [Hand::First, Hand::Minute].into_iter().zip(&hands) {
                            let mut c = actors::bearing_actors(&*s.level().host, blocks);
                            c.actors[0].stall = stalled[hand as usize];
                            hand.put(0, pos, c);
                        }
                        let held = Held::Clock(create_engine::lifts::RunningClock {
                            clock: create_engine::clock::Clock::default(),
                            facing: Dir::Up,
                            rpm: 16.0,
                            hour: hands[0].clone(),
                            minute: Some((1, hands[1].clone())),
                        });
                        let saved = lift_to_nbt(&s.level(), pos, &held, None);
                        for hand in [Hand::First, Hand::Minute] {
                            hand.put(0, pos, Carried::default());
                        }
                        let (_, held, _) = read_saved(&s.level(), &saved).unwrap();
                        let Held::Clock(k) = held else { panic!() };
                        assert_eq!(k.clock.stalled, stalled);
                        for hand in [Hand::First, Hand::Minute] {
                            hand.carried(|m| {
                                assert_eq!(m[&(0, pos)].stalled, stalled[hand as usize]);
                            });
                        }
                    }
                });
            },
        );
    }

    /// A clockwork bearing's hands sound once as they come back, at the hour hand's anchor.
    #[test]
    fn a_clockwork_bearing_sounds_once_as_its_hands_come_back() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::lifts::tests::a_clockwork_bearing_sounds_once_as_its_hands_come_back",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let pos = [0, 70, 0];
                    let stone = s.state(STONE);
                    let c = create_engine::lifts::RunningClock {
                        clock: create_engine::clock::Clock {
                            hands: create_engine::clock::Hands::from_index(0),
                            ..Default::default()
                        },
                        facing: Dir::South,
                        rpm: 16.0,
                        hour: vec![([0, 1, 0], super::super::num(stone))],
                        minute: None,
                    };
                    with_world(|w| w.dims[0].lifts.clocks.insert(pos, c));
                    disassemble_clock(&mut s.level(), pos);
                    assert_eq!(s.level().block_state([0, 71, 0]), Some(stone));
                    assert_eq!(
                        s.sounds
                            .iter()
                            .filter(|s| *s == "create:contraption_disassemble")
                            .count(),
                        1
                    );
                });
            },
        );
    }
}

/// Another mod's rope pulley with its own rope and magnet (`register_rope_pulley`), as Bits n'
/// Bobs' chain pulley: its column scanned, lifted and put back as its own pair, in and out of
/// water, never Create's.
#[cfg(test)]
mod family_tests {
    use super::super::ropes;
    use crate::api::blocks::{
        ActsAsError, FamilyError, RopeParts, acts_as, register_bracket, register_girder,
        register_rope_pulley,
    };
    use crate::api::kinetics::{RegisterPartError, register_forwarder, register_part};
    use crate::api::links::{RegisterLinkError, register_link};
    use crate::api::processing::{Process, RegisterProcessingError, register_belt_processing};
    use crate::api::spouting::{Behaviour, RegisterSpoutingError, register_block};
    use crate::glue::server::update_all;
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::test_server::{
        AIR, MOTOR as MOTOR_EAST, ROPE, ROPE_PULLEY_X, SLIME, STONE, TestServer, isolated_assembly,
    };
    use crate::glue::world::{with_test_world, with_world};
    use crate::platform::{BlockUpdateFlags, Compound, PushReaction, Registrar, Tag};

    const PULLEY_ID: &str = "test:chain_pulley";
    const CHAIN_PULLEY: &str = "test:chain_pulley[axis=x]";
    const CHAIN: &str = "test:chain_rope[waterlogged=false]";
    const WET_CHAIN: &str = "test:chain_rope[waterlogged=true]";
    const CHAIN_MAGNET: &str = "test:chain_magnet[waterlogged=false]";
    const WET_CHAIN_MAGNET: &str = "test:chain_magnet[waterlogged=true]";
    /// A magnet whose state has no `waterlogged` (the Bits port's `chain_pulley_magnet` today).
    const DRY_MAGNET: &str = "test:dry_magnet";
    const WATER: &str = "minecraft:water";
    const CREATE_MAGNET: &str = "create:pulley_magnet[waterlogged=false]";
    const BEDROCK: &str = "minecraft:bedrock";

    const MOTOR: [i32; 3] = [20, 70, 0];
    const PULLEY: [i32; 3] = [21, 70, 0];

    fn at(y: i32) -> [i32; 3] {
        [PULLEY[0], y, PULLEY[2]]
    }

    fn extra() -> Vec<(&'static str, u16)> {
        vec![
            ("create:rope_pulley[axis=z]", 1),
            (CHAIN_PULLEY, 0),
            ("test:chain_pulley[axis=z]", 1),
            (CHAIN, 0),
            (WET_CHAIN, 1),
            (CHAIN_MAGNET, 0),
            (WET_CHAIN_MAGNET, 1),
            (DRY_MAGNET, 0),
            (WATER, 0),
            (BEDROCK, 0),
            ("create:rope[waterlogged=true]", 1),
            ("create:pulley_magnet[waterlogged=true]", 1),
            ("test:other_pulley[axis=x]", 0),
            ("test:other_pulley[axis=z]", 1),
            ("test:other_rope[waterlogged=false]", 0),
            ("test:other_rope[waterlogged=true]", 1),
            ("test:other_magnet[waterlogged=false]", 0),
            ("test:other_magnet[waterlogged=true]", 1),
            ("test:part", 0),
            ("test:link", 0),
            ("test:mould", 0),
            ("test:bracket", 0),
            ("test:girder", 0),
            ("test:girder_shaft", 0),
            ("test:girder_shared", 0),
            ("test:girder_shared_shaft", 0),
        ]
    }

    fn keys(r: &mut dyn Registrar) -> crate::platform::BlockEntityTypeKey {
        crate::glue::kinetics::register_kinetics(r);
        for b in [
            "test:chain_rope",
            "test:chain_magnet",
            DRY_MAGNET,
            WATER,
            BEDROCK,
            "test:other_pulley",
            "test:other_rope",
            "test:other_magnet",
            "test:part",
            "test:link",
            "test:mould",
            "test:bracket",
            "test:girder",
            "test:girder_shaft",
            "test:girder_shared",
            "test:girder_shared_shaft",
        ] {
            r.block_key(b);
        }
        r.block_entity_type("test:chain_pulleys")
            .blocks(&[PULLEY_ID])
            .build()
    }

    fn chain_family(r: &mut dyn Registrar) {
        let kind = keys(r);
        let parts = RopeParts {
            rope: "test:chain_rope",
            magnet: "test:chain_magnet",
        };
        assert_eq!(register_rope_pulley(r, PULLEY_ID, &kind, parts), Ok(()));
    }

    /// A server whose game has the chain pulley family registered.
    fn server() -> (TestServer, create_engine::world::CreateWorld) {
        let (s, world) = TestServer::with_extra_states(&[], &extra(), chain_family);
        ropes::world_opened(&s);
        (s, world)
    }

    fn game_tick(s: &mut TestServer) {
        s.game_time += 1;
        s.held_notices = Some(Vec::new());
        ropes::break_due(&mut s.level());
        crate::glue::contraptions::Contraptions.level_tick(&mut s.level());
        crate::glue::logistics::Logistics.level_tick(&mut s.level());
        crate::glue::kinetics::Solve.level_tick(&mut s.level());
        s.release_notices();
    }

    fn place(s: &mut TestServer, pos: [i32; 3], name: &str) {
        let state = s.state(name);
        assert!(s.level().set_state(pos, state, update_all()));
    }

    fn running(s: &TestServer) -> bool {
        let _ = s;
        with_world(|w| w.dims[0].lifts.pulleys.contains_key(&PULLEY)) == Some(true)
    }

    /// Ticks until the pulley runs (`true`) or stands (`false`), at most `max` ticks.
    fn tick_until(s: &mut TestServer, run: bool, max: usize) -> usize {
        for i in 0..max {
            game_tick(s);
            if running(s) == run {
                return i + 1;
            }
        }
        panic!("the pulley never {}", if run { "ran" } else { "stopped" });
    }

    fn name_at(s: &TestServer, y: i32) -> String {
        let state = s.blocks.get(&at(y)).copied().unwrap_or(s.state(AIR));
        <dyn crate::platform::Host>::block_state_string(s, state).unwrap_or_default()
    }

    /// The column between `from` and `to` (both included), top down.
    fn column(s: &TestServer, from: i32, to: i32) -> Vec<String> {
        (to..=from).rev().map(|y| name_at(s, y)).collect()
    }

    /// What has no collision shape lets a structure through, down and up, and breaks with its
    /// drops only where the rope or a block comes to stand.
    #[test]
    fn a_structure_goes_through_what_has_no_collision_shape() {
        use crate::glue::trains::test_server::GRASS;
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_structure_goes_through_what_has_no_collision_shape",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    let grass = s.state(GRASS);
                    s.hollow.insert(grass);
                    place(&mut s, at(69), STONE);
                    place(&mut s, at(68), GRASS);
                    place(&mut s, at(66), GRASS);
                    place(&mut s, at(62), STONE);
                    place(&mut s, MOTOR, MOTOR_EAST);
                    place(&mut s, PULLEY, ROPE_PULLEY_X);
                    with_world(|w| w.read_motor_setting(0, MOTOR, 16));
                    tick_until(&mut s, true, 20);
                    s.destroyed.clear();
                    tick_until(&mut s, false, 400);
                    assert_eq!(
                        column(&s, 69, 62),
                        [ROPE, ROPE, ROPE, ROPE, ROPE, CREATE_MAGNET, STONE, STONE]
                    );
                    assert_eq!(s.destroyed, [(at(68), true), (at(66), true)]);

                    with_world(|w| w.read_motor_setting(0, MOTOR, -16));
                    tick_until(&mut s, true, 20);
                    place(&mut s, at(66), GRASS);
                    s.destroyed.clear();
                    tick_until(&mut s, false, 400);
                    assert_eq!(column(&s, 69, 65), [STONE, AIR, AIR, GRASS, AIR]);
                    assert!(s.destroyed.is_empty());
                });
            },
        );
    }

    /// A structure is never taken from a brittle block (`searchMovedStructure`): a rope that
    /// starts over one goes on bare.
    #[test]
    fn a_rope_starting_over_a_brittle_block_leaves_it() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_rope_starting_over_a_brittle_block_leaves_it",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    s.tag_block("create:brittle", STONE);
                    place(&mut s, at(69), STONE);
                    place(&mut s, MOTOR, MOTOR_EAST);
                    place(&mut s, PULLEY, ROPE_PULLEY_X);
                    with_world(|w| w.read_motor_setting(0, MOTOR, 16));
                    tick_until(&mut s, true, 20);
                    let bare = with_world(|w| w.dims[0].lifts.pulleys[&PULLEY].blocks.is_empty());
                    assert_eq!(bare, Some(true));
                    assert_eq!(name_at(&s, 69), STONE);
                });
            },
        );
    }

    /// A block on the rope with a solid one right under it doesn't set off.
    #[test]
    fn a_structure_does_not_start_into_a_block() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_structure_does_not_start_into_a_block",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    place(&mut s, at(69), STONE);
                    place(&mut s, at(68), STONE);
                    place(&mut s, MOTOR, MOTOR_EAST);
                    place(&mut s, PULLEY, ROPE_PULLEY_X);
                    with_world(|w| w.read_motor_setting(0, MOTOR, 16));
                    for _ in 0..40 {
                        game_tick(&mut s);
                        assert!(!running(&s));
                    }
                    assert_eq!(
                        with_world(|w| w.dims[0].lifts.pulleys.is_empty()),
                        Some(true)
                    );
                    assert_eq!(column(&s, 69, 68), [STONE, STONE]);
                    place(&mut s, at(68), AIR);
                    with_world(|w| w.read_motor_setting(0, MOTOR, 32));
                    tick_until(&mut s, true, 40);
                });
            },
        );
    }

    /// A moving structure stops at a column that isn't loaded, though no shape is read there.
    #[test]
    fn a_structure_stops_at_what_is_not_loaded() {
        use create_engine::kinetics::Dir;
        use create_engine::piston::stopped;
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_structure_stops_at_what_is_not_loaded",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    let met = (at(60), [0; 3]);
                    assert!(!stopped(&s.level(), met, Dir::Down, || None));
                    s.unloaded.insert([PULLEY[0] >> 4, PULLEY[2] >> 4]);
                    assert!(stopped(&s.level(), met, Dir::Down, || None));
                });
            },
        );
    }

    /// Dry lift and retraction: the chain pulley lowers a stone under its own rope and magnet
    /// onto a floor, clears its rope as it starts, and puts back its own pair where it stops;
    /// reversed, it retracts its own rope to the top, leaving no rope and never writing Create's.
    #[test]
    fn a_chain_pulley_lifts_and_lowers_on_its_own_dry_rope() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_chain_pulley_lifts_and_lowers_on_its_own_dry_rope",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    place(&mut s, at(69), CHAIN);
                    place(&mut s, at(68), CHAIN_MAGNET);
                    place(&mut s, at(67), STONE);
                    place(&mut s, at(62), STONE);
                    place(&mut s, MOTOR, MOTOR_EAST);
                    place(&mut s, PULLEY, CHAIN_PULLEY);
                    with_world(|w| w.read_motor_setting(0, MOTOR, 16));
                    tick_until(&mut s, true, 20);
                    let family = with_world(|w| w.dims[0].lifts.pulleys[&PULLEY].family.clone());
                    assert_eq!(family.flatten().as_deref(), Some(PULLEY_ID));
                    assert_eq!(
                        with_world(|w| w.dims[0].lifts.pulleys[&PULLEY].initial),
                        Some(2),
                        "its own rope and magnet, two long"
                    );
                    assert_eq!(
                        super::super::found(&s.level(), PULLEY).map(|f| f.movable),
                        Some(false),
                        "a running addon rope pulley is immovable, as Create's"
                    );
                    assert_eq!(
                        column(&s, 69, 67),
                        [AIR, AIR, AIR],
                        "rope and stone lifted out"
                    );

                    // It falls onto the floor at y 62: the stone at 63, its magnet over it.
                    tick_until(&mut s, false, 400);
                    assert_eq!(
                        column(&s, 69, 62),
                        [
                            CHAIN,
                            CHAIN,
                            CHAIN,
                            CHAIN,
                            CHAIN,
                            CHAIN_MAGNET,
                            STONE,
                            STONE
                        ]
                    );
                    assert_eq!(super::hanging_rope(&s.level(), PULLEY), 6);
                    assert_eq!(
                        super::super::found(&s.level(), PULLEY).map(|f| f.movable),
                        Some(true),
                        "a stopped addon rope pulley moves as any block"
                    );

                    // Turned back, it winds its own rope up to the top.
                    with_world(|w| w.read_motor_setting(0, MOTOR, -16));
                    tick_until(&mut s, true, 20);
                    assert_eq!(
                        with_world(|w| w.dims[0].lifts.pulleys[&PULLEY].initial),
                        Some(6)
                    );
                    tick_until(&mut s, false, 400);
                    assert_eq!(column(&s, 69, 63), [STONE, AIR, AIR, AIR, AIR, AIR, AIR]);
                    assert!(
                        s.blocks.values().all(|b| {
                            let t = <dyn crate::platform::Host>::block_state_string(&s, *b)
                                .unwrap_or_default();
                            !t.starts_with("create:rope") && !t.starts_with("create:pulley_magnet")
                        }),
                        "never Create's rope"
                    );
                });
            },
        );
    }

    /// The cells of the column `z` beside the pulley's, from y 70 to y 62.
    fn beside(s: &TestServer, z: i32) -> Vec<Option<crate::platform::BlockState>> {
        let air = s.state(AIR);
        let at = |y| s.blocks.get(&[PULLEY[0], y, z]).copied();
        (62..=70)
            .rev()
            .map(|y| at(y).filter(|b| *b != air))
            .collect()
    }

    /// `PulleyBlockEntity.startMirroringOther` and `notifyMirrorsOfDisassembly`: a pulley that
    /// doesn't turn, over the same structure, lets its rope out and in with the one that moves it.
    #[test]
    fn a_pulley_over_the_same_structure_goes_along() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_pulley_over_the_same_structure_goes_along",
            || {
                let (mut s, world) = server();
                s.tag_block("create:brittle", "create:rope");
                s.tag_block("create:brittle", "create:pulley_magnet");
                with_test_world(world, || {
                    let other = [PULLEY[0], PULLEY[1], 2];
                    // Another mod's pulley is no child of Create's.
                    let foreign = [PULLEY[0], PULLEY[1], 4];
                    place(&mut s, [PULLEY[0], 62, 0], STONE);
                    for z in 0..5 {
                        place(&mut s, [PULLEY[0], 69, z], SLIME);
                    }
                    place(&mut s, other, ROPE_PULLEY_X);
                    place(&mut s, foreign, CHAIN_PULLEY);
                    place(&mut s, MOTOR, MOTOR_EAST);
                    place(&mut s, PULLEY, ROPE_PULLEY_X);
                    with_world(|w| w.read_motor_setting(0, MOTOR, 16));
                    let mirrors = |p| with_world(|w| w.dims[0].lifts.mirrored(p)).flatten();

                    tick_until(&mut s, true, 20);
                    assert_eq!(mirrors(other), Some(PULLEY));
                    assert_eq!(mirrors(foreign), None);
                    tick_until(&mut s, false, 400);
                    let down = beside(&s, 0);
                    let [rope, magnet, slime] = [ROPE, CREATE_MAGNET, SLIME].map(|n| s.state(n));
                    assert_eq!(down[1], Some(rope));
                    assert_eq!(down[6..8], [Some(magnet), Some(slime)]);
                    assert_eq!(beside(&s, 2)[..8], down[..8]);
                    assert_eq!(beside(&s, 4)[1], None);
                    assert_eq!(mirrors(other), None);

                    with_world(|w| w.read_motor_setting(0, MOTOR, -16));
                    tick_until(&mut s, true, 20);
                    assert_eq!(beside(&s, 2)[1..], [None; 8]);
                    for _ in 0..40 {
                        game_tick(&mut s);
                    }

                    // Saved and read back, it still follows; the one it follows broken, both hang.
                    let mut saved = |pos: [i32; 3]| {
                        let held = with_world(|w| w.dims[0].lifts.column(pos[0] >> 4, pos[2] >> 4))
                            .unwrap();
                        let (_, held) = held.into_iter().find(|(p, _)| *p == pos).unwrap();
                        super::lift_to_nbt(&s.level(), pos, &held, None)
                    };
                    let tag = saved(other);
                    let was = with_world(|w| w.dims[0].lifts.pulleys[&other].clone()).unwrap();
                    let (_, held, _) = super::decode_saved(&s, &tag).unwrap();
                    assert_eq!(held, create_engine::lifts::Held::Pulley(was));

                    place(&mut s, PULLEY, AIR);
                    for _ in 0..3 {
                        crate::glue::contraptions::put_back_removed(&mut s.level());
                        game_tick(&mut s);
                    }
                    assert_eq!(mirrors(other), None);
                    let hangs = beside(&s, 2);
                    let end = hangs.iter().position(|b| *b == Some(magnet)).unwrap();
                    assert!(hangs[1..end].iter().all(|b| *b == Some(rope)));
                    assert_eq!(hangs[end + 1], Some(slime));
                });
            },
        );
    }

    /// One that wasn't loaded as the one it mirrors stopped hangs as far down as that one.
    #[test]
    fn a_pulley_that_comes_back_late_hangs_as_far_as_the_one_it_mirrors() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_pulley_that_comes_back_late_hangs_as_far_as_the_one_it_mirrors",
            || {
                let (mut s, world) = server();
                s.tag_block("create:brittle", "create:rope");
                s.tag_block("create:brittle", "create:pulley_magnet");
                with_test_world(world, || {
                    crate::glue::ensure_column_in(&mut s.level(), [PULLEY[0] >> 4, 0]);
                    let other = [PULLEY[0], PULLEY[1], 2];
                    place(&mut s, [PULLEY[0], 62, 0], STONE);
                    for z in 0..3 {
                        place(&mut s, [PULLEY[0], 69, z], SLIME);
                    }
                    place(&mut s, other, ROPE_PULLEY_X);
                    place(&mut s, MOTOR, MOTOR_EAST);
                    place(&mut s, PULLEY, ROPE_PULLEY_X);
                    with_world(|w| w.read_motor_setting(0, MOTOR, 16));
                    tick_until(&mut s, true, 20);
                    let take = || with_world(|w| w.dims[0].lifts.pulleys.remove(&other));
                    let mut kept = take().flatten().unwrap();
                    tick_until(&mut s, false, 400);
                    kept.offset = 2.0;
                    with_world(|w| w.dims[0].lifts.pulleys.insert(other, kept));
                    for _ in 0..3 {
                        game_tick(&mut s);
                    }
                    let down = beside(&s, 0);
                    assert_eq!(down[6], Some(s.state(CREATE_MAGNET)));
                    assert_eq!(beside(&s, 2)[..8], down[..8]);
                });
            },
        );
    }

    /// Wet lift, water restoration, and retraction: wet rope leaves water as it is taken up,
    /// stopping in water waterlogs the chain rope and magnet while keeping dry cells dry, and
    /// retracting leaves the water intact in the column.
    #[test]
    fn a_chain_pulley_leaves_and_finds_water_in_its_column() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_chain_pulley_leaves_and_finds_water_in_its_column",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    place(&mut s, at(69), WET_CHAIN);
                    place(&mut s, at(68), CHAIN_MAGNET);
                    place(&mut s, at(67), STONE);
                    for y in 64..=66 {
                        place(&mut s, at(y), WATER);
                    }
                    place(&mut s, at(62), STONE);
                    place(&mut s, MOTOR, MOTOR_EAST);
                    place(&mut s, PULLEY, CHAIN_PULLEY);
                    with_world(|w| w.read_motor_setting(0, MOTOR, 16));
                    tick_until(&mut s, true, 20);
                    assert_eq!(
                        column(&s, 69, 68),
                        [WATER, AIR],
                        "its wet rope leaves water"
                    );
                    tick_until(&mut s, false, 400);
                    assert_eq!(
                        column(&s, 69, 63),
                        [
                            WET_CHAIN,
                            CHAIN,
                            CHAIN,
                            WET_CHAIN,
                            WET_CHAIN,
                            WET_CHAIN_MAGNET,
                            STONE
                        ]
                    );

                    // Retract back to the top: wet chain and wet magnet leave water behind.
                    with_world(|w| w.read_motor_setting(0, MOTOR, -16));
                    tick_until(&mut s, true, 20);
                    assert_eq!(
                        column(&s, 69, 64),
                        [WATER, AIR, AIR, WATER, WATER, WATER],
                        "retracting wet chain and magnet restores water"
                    );
                    tick_until(&mut s, false, 400);
                    assert_eq!(
                        column(&s, 69, 64),
                        [STONE, AIR, AIR, WATER, WATER, WATER],
                        "water remains below the retracted structure"
                    );
                });
            },
        );
    }

    /// Create's and an addon's pulley: the pulley, a rope, a wet rope and a magnet.
    const HUNG: [[&str; 4]; 2] = [
        [
            ROPE_PULLEY_X,
            ROPE,
            "create:rope[waterlogged=true]",
            CREATE_MAGNET,
        ],
        [CHAIN_PULLEY, CHAIN, WET_CHAIN, CHAIN_MAGNET],
    ];

    /// A pulley with three ropes, the last in water, and a magnet on a stone at y 65.
    fn hang(s: &mut TestServer, [pulley, rope, wet, magnet]: [&str; 4]) {
        player_puts(s, 70, pulley);
        for (y, name) in [(65, STONE), (66, magnet), (67, wet), (68, rope), (69, rope)] {
            player_puts(s, y, name);
        }
        game_tick(s);
        s.destroyed.clear();
    }

    /// A player's write outside the mod's turn, where `name` isn't there already.
    fn player_puts(s: &mut TestServer, y: i32, name: &str) {
        if name_at(s, y) != name {
            let state = s.state(name);
            s.player_sets(at(y), state);
        }
    }

    /// `PulleyBlock.onRemove`, `RopeBlockBase.onRemove`: the pulley or any one block of the rope
    /// gone, by a player or by the mod itself, the rest of the rope breaks, each block once with
    /// its drops; the pulley and the load stay.
    #[test]
    fn a_broken_pulley_or_rope_takes_the_rest_of_the_rope() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_broken_pulley_or_rope_takes_the_rest_of_the_rope",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    for hung in HUNG {
                        for y in 66..=70 {
                            hang(&mut s, hung);
                            player_puts(&mut s, y, AIR);
                            game_tick(&mut s);
                            assert_eq!(column(&s, 69, 65), [AIR, AIR, AIR, AIR, STONE]);
                            assert_eq!(
                                name_at(&s, 70) == AIR,
                                y == 70,
                                "only a broken pulley goes"
                            );
                            let mut gone = std::mem::take(&mut s.destroyed);
                            gone.sort_unstable();
                            let rest: Vec<_> = (66..70)
                                .filter(|r| *r != y)
                                .map(|r| (at(r), true))
                                .collect();
                            assert_eq!(gone, rest, "{hung:?} broken at {y}");

                            hang(&mut s, hung);
                            s.held_notices = Some(Vec::new());
                            assert!(s.level().destroy_block(at(y), true));
                            assert_eq!(column(&s, 69, 65), [AIR, AIR, AIR, AIR, STONE]);
                            s.release_notices();
                            game_tick(&mut s);
                            assert_eq!(s.destroyed.len(), if y == 70 { 5 } else { 4 });
                        }
                    }
                });
            },
        );
    }

    /// A block put over the pulley or a rope breaks the rest as well; a rope only wetted or
    /// dried, a block taken by a moving structure and a pulley turned break nothing.
    #[test]
    fn a_rope_moved_or_wetted_and_a_pulley_turned_break_nothing() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_rope_moved_or_wetted_and_a_pulley_turned_break_nothing",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    for hung in HUNG {
                        let [pulley, rope, wet, magnet] = hung;
                        hang(&mut s, hung);
                        player_puts(&mut s, 68, wet);
                        game_tick(&mut s);
                        player_puts(&mut s, 68, rope);
                        player_puts(&mut s, 70, &pulley.replace("axis=x", "axis=z"));
                        game_tick(&mut s);
                        assert_eq!(column(&s, 69, 65), [rope, rope, wet, magnet, STONE]);
                        let air = s.state(AIR);
                        let moved = update_all() | BlockUpdateFlags::MOVE_BY_PISTON;
                        assert!(s.level().set_state(at(68), air, moved));
                        game_tick(&mut s);
                        assert_eq!(column(&s, 69, 65), [rope, AIR, wet, magnet, STONE]);
                        assert_eq!(s.destroyed, []);

                        hang(&mut s, hung);
                        player_puts(&mut s, 68, STONE);
                        game_tick(&mut s);
                        assert_eq!(column(&s, 69, 65), [AIR, STONE, AIR, AIR, STONE]);
                        player_puts(&mut s, 68, AIR);

                        // Taken down and hung again before the mod's turn: the new one stays.
                        hang(&mut s, hung);
                        for y in 66..=69 {
                            player_puts(&mut s, y, AIR);
                        }
                        for (y, name) in [(66, magnet), (67, wet), (68, rope), (69, rope)] {
                            player_puts(&mut s, y, name);
                        }
                        game_tick(&mut s);
                        assert_eq!(column(&s, 69, 65), [rope, rope, wet, magnet, STONE]);
                        assert_eq!(s.destroyed, []);
                        for y in 66..=69 {
                            player_puts(&mut s, y, AIR);
                        }
                    }
                });
            },
        );
    }

    /// A structure loaded over a hanging pulley writes the rope as it is, unheard, and the pulley
    /// after a block no client is told of. Put back, it keeps its rope; mined and placed again
    /// in the same turn, or with something else in its place, it doesn't.
    #[test]
    fn a_pulley_loaded_over_itself_keeps_its_rope_and_one_placed_anew_does_not() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_pulley_loaded_over_itself_keeps_its_rope_and_one_placed_anew_does_not",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    for (hung, other) in [(HUNG[0], CHAIN_PULLEY), (HUNG[1], ROPE_PULLEY_X)] {
                        let [pulley, rope, wet, magnet] = hung;
                        let left = [rope, rope, wet, magnet, STONE];
                        let load = |s: &mut TestServer, over: &str| {
                            let cleared =
                                BlockUpdateFlags::KNOWN_SHAPE | BlockUpdateFlags::INVISIBLE;
                            let stand_in = s.state(STONE);
                            assert!(s.level().set_state(at(70), stand_in, cleared));
                            player_puts(s, 70, over);
                            game_tick(s);
                        };
                        hang(&mut s, hung);
                        load(&mut s, pulley);
                        assert_eq!(column(&s, 69, 65), left);
                        assert_eq!(s.destroyed, []);
                        for over in [other, AIR, STONE] {
                            hang(&mut s, hung);
                            load(&mut s, over);
                            assert_eq!(column(&s, 69, 65), [AIR, AIR, AIR, AIR, STONE], "{over}");
                            player_puts(&mut s, 70, AIR);
                        }
                        hang(&mut s, hung);
                        player_puts(&mut s, 70, AIR);
                        player_puts(&mut s, 70, pulley);
                        game_tick(&mut s);
                        assert_eq!(column(&s, 69, 65), [AIR, AIR, AIR, AIR, STONE]);
                        player_puts(&mut s, 70, AIR);
                    }
                });
            },
        );
    }

    /// `/clone` of a lowered pulley over another writes only the cells that differ, bottom up, and
    /// gives the pulley its data, as logged in game. It has the copy's rope, none left loose and
    /// nothing dropped; the pulley's block alone, over the other kind's rope, has none.
    #[test]
    fn a_pulley_cloned_over_another_has_the_copys_rope() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_pulley_cloned_over_another_has_the_copys_rope",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    let rope = |[pulley, rope, wet, magnet]: [&'static str; 4], long: bool| {
                        let cells = if long {
                            [magnet, rope, wet, rope, rope]
                        } else {
                            [AIR, AIR, magnet, wet, rope]
                        };
                        (pulley, cells, if long { 5 } else { 3 })
                    };
                    let load = |s: &mut TestServer, length: i32| {
                        s.stand_entity(PULLEY);
                        let data = Compound::from([("PulleyRest".into(), Tag::Int(length))]);
                        s.entity_data.insert(PULLEY, data);
                        ropes::loaded(
                            &crate::glue::trains::test_server::LevelView(s),
                            0,
                            PULLEY,
                            &s.entity_data[&PULLEY],
                        );
                    };
                    let all = HUNG.map(|h| [rope(h, false), rope(h, true)]).concat();
                    for &(was, cells, rest) in &all {
                        for &(pulley, copy, length) in &all {
                            for (over, cells, length) in
                                [(was, cells, rest), (pulley, copy, length)]
                            {
                                for (y, name) in (65..).zip(cells) {
                                    player_puts(&mut s, y, name);
                                }
                                player_puts(&mut s, 70, over);
                                load(&mut s, length);
                                game_tick(&mut s);
                            }
                            let mut left = column(&s, 69, 65);
                            left.reverse();
                            assert_eq!(left, copy, "over {was}");
                            assert_eq!(s.destroyed, []);
                            let data = &s.entity_data[&PULLEY][&"PulleyRest".into()];
                            assert_eq!(*data, Tag::Int(length));
                        }
                        let other = if was == ROPE_PULLEY_X {
                            CHAIN_PULLEY
                        } else {
                            ROPE_PULLEY_X
                        };
                        for (y, name) in (65..).zip(cells) {
                            player_puts(&mut s, y, name);
                        }
                        player_puts(&mut s, 70, was);
                        load(&mut s, rest);
                        game_tick(&mut s);
                        player_puts(&mut s, 70, other);
                        load(&mut s, rest);
                        game_tick(&mut s);
                        assert_eq!(column(&s, 69, 65), [AIR; 5]);
                        s.destroyed.clear();
                    }
                });
            },
        );
    }

    /// `PulleyBlockEntity.disassemble`: loose ropes in the way break before any rope is placed,
    /// so the rope put back stands; the magnet, placed first, breaks with one that touched it.
    /// With one right under the pulley no rope is put back.
    #[test]
    fn a_pulley_landing_through_a_loose_rope_puts_back_its_own() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_pulley_landing_through_a_loose_rope_puts_back_its_own",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    for (family, [_, rope, wet, magnet]) in
                        [None, Some(PULLEY_ID)].into_iter().zip(HUNG)
                    {
                        let wet_magnet = magnet.replace("waterlogged=false", "waterlogged=true");
                        let parts = ropes::parts(&s, family).expect("its pair");
                        for (loose, grid, left, rest) in [
                            (vec![(67, rope)], 4, [rope, rope, rope, AIR], 4),
                            (vec![(68, rope)], 4, [rope, rope, rope, magnet], 4),
                            (vec![(67, wet)], 4, [rope, rope, wet, AIR], 4),
                            (vec![(66, wet)], 4, [rope, rope, rope, &wet_magnet], 4),
                            (vec![(69, rope)], 4, [AIR, AIR, AIR, magnet], 0),
                            (vec![(69, rope), (67, rope)], 4, [AIR, AIR, rope, magnet], 0),
                            (
                                vec![(69, rope), (68, rope), (67, rope), (66, magnet)],
                                4,
                                [AIR, AIR, AIR, magnet],
                                0,
                            ),
                            (vec![(69, rope)], 1, [magnet, AIR, AIR, AIR], 0),
                        ] {
                            for (y, block) in
                                (66..=69).map(|y| (y, AIR)).chain(loose.iter().copied())
                            {
                                player_puts(&mut s, y, block);
                            }
                            game_tick(&mut s);
                            let left_at =
                                super::place_ropes(&mut s.level(), PULLEY, grid, Some(&parts));
                            game_tick(&mut s);
                            assert_eq!(column(&s, 69, 66), left, "{grid} through {loose:?}");
                            assert_eq!(left_at, rest, "{grid} through {loose:?}");
                        }
                    }
                });
            },
        );
    }

    /// The pulley at [`PULLEY`] with `cells` under it, its data saying `rest`.
    fn stand(s: &mut TestServer, pulley: &str, cells: &[&str], rest: i32) {
        for y in 55..=69 {
            player_puts(s, y, AIR);
        }
        for (y, name) in (0..=69).rev().zip(cells) {
            player_puts(s, y, name);
        }
        player_puts(s, 70, pulley);
        s.stand_entity(PULLEY);
        let data = Compound::from([("PulleyRest".into(), Tag::Int(rest))]);
        s.entity_data.insert(PULLEY, data);
        game_tick(s);
        s.destroyed.clear();
    }

    /// What a search from the pulley finds, as offsets from it.
    fn gathered(
        s: &mut TestServer,
    ) -> Result<Vec<([i32; 3], u32)>, create_engine::contraption::Refused> {
        let lv = s.level();
        let found = |p| crate::glue::contraptions::found(&lv, p);
        create_engine::contraption::gather_from(PULLEY, PULLEY, |_| false, found).map(|g| g.0)
    }

    /// `Contraption.movePulley` and `removeBlocksFromWorld`: a structure takes a pulley with its
    /// rope and the block under it, and leaves the water a wet rope hung in. Nothing breaks, of
    /// Create's brittle ropes nor of an addon's that aren't in the tag.
    #[test]
    fn a_structure_takes_a_lowered_pulley_with_its_rope() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_structure_takes_a_lowered_pulley_with_its_rope",
            || {
                let (mut s, world) = server();
                s.tag_block("create:brittle", "create:rope");
                s.tag_block("create:brittle", "create:pulley_magnet");
                with_test_world(world, || {
                    for [pulley, rope, wet, magnet] in HUNG {
                        stand(&mut s, pulley, &[rope, wet, rope, magnet, STONE], 4);
                        let blocks = gathered(&mut s).unwrap();
                        assert_eq!(blocks.len(), 6, "{pulley}");
                        let air = s.state(AIR);
                        let refused = super::super::take_blocks(
                            &mut s.level(),
                            PULLEY,
                            &blocks,
                            air,
                            &Default::default(),
                        );
                        assert!(refused.is_empty());
                        game_tick(&mut s);
                        assert_eq!(column(&s, 70, 65), [AIR, AIR, WATER, AIR, AIR, AIR]);
                        assert_eq!(s.destroyed, []);
                    }
                });
            },
        );
    }

    /// `PulleyBlock.onRemove`: a pulley that goes without its rope breaks it, moved or not.
    #[test]
    fn a_pulley_taken_without_its_rope_breaks_it() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_pulley_taken_without_its_rope_breaks_it",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    for [pulley, rope, _, magnet] in HUNG {
                        stand(&mut s, pulley, &[rope, rope, magnet, STONE], 3);
                        let block = super::super::num(s.state(pulley));
                        let air = s.state(AIR);
                        super::super::take_blocks(
                            &mut s.level(),
                            PULLEY,
                            &[([0; 3], block)],
                            air,
                            &Default::default(),
                        );
                        game_tick(&mut s);
                        assert_eq!(column(&s, 70, 66), [AIR, AIR, AIR, AIR, STONE]);
                    }
                });
            },
        );
    }

    /// `Contraption.addBlocksToWorld` with a `verticalRotation`: ropes break where they land,
    /// after breaking what stood there.
    #[test]
    fn ropes_tipped_over_break_where_they_land() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::ropes_tipped_over_break_where_they_land",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    for [pulley, rope, _, magnet] in HUNG {
                        stand(&mut s, AIR, &[AIR, STONE], 0);
                        let [p, r, m] =
                            [pulley, rope, magnet].map(|n| super::super::num(s.state(n)));
                        let cells = [(at(68), r), (at(69), m), (PULLEY, p)];
                        let landed = super::super::put_back_blocks(&mut s.level(), &cells);
                        assert_eq!(landed.len(), 3);
                        assert_eq!(column(&s, 70, 68), [pulley, magnet, rope]);
                        ropes::tipped(&mut s.level(), &cells);
                        game_tick(&mut s);
                        assert_eq!(column(&s, 70, 68), [pulley, AIR, AIR]);
                    }
                });
            },
        );
    }

    /// `PulleyBlockEntity.onRopeBroken`: a pulley that came to rest low starts again from its
    /// top once its rope broke, and lowering, resting and winding up break no rope themselves.
    #[test]
    fn a_pulley_whose_rope_broke_starts_from_its_top() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_pulley_whose_rope_broke_starts_from_its_top",
            || {
                let (mut s, world) = server();
                let rest = |s: &TestServer| {
                    s.entity_data
                        .get(&PULLEY)?
                        .get(&"PulleyRest".into())
                        .cloned()
                };
                with_test_world(world, || {
                    place(&mut s, MOTOR, MOTOR_EAST);
                    for [pulley, rope, _, magnet] in HUNG {
                        for y in 60..=69 {
                            player_puts(&mut s, y, if y == 62 { STONE } else { AIR });
                        }
                        player_puts(&mut s, 69, STONE);
                        player_puts(&mut s, 70, pulley);
                        with_world(|w| w.read_motor_setting(0, MOTOR, 16));
                        tick_until(&mut s, true, 20);
                        tick_until(&mut s, false, 400);
                        let down = [rope, rope, rope, rope, rope, magnet, STONE, STONE];
                        assert_eq!(column(&s, 69, 62), down);
                        assert_eq!(s.destroyed, []);
                        s.stand_entity(PULLEY);
                        let low = Compound::from([("PulleyRest".into(), Tag::Int(6))]);
                        s.entity_data.insert(PULLEY, low);

                        player_puts(&mut s, 67, AIR);
                        with_world(|w| w.read_motor_setting(0, MOTOR, 0));
                        game_tick(&mut s);
                        assert_eq!(column(&s, 69, 64), [AIR; 6]);
                        assert_eq!(super::hanging_rope(&s.level(), PULLEY), 0);
                        assert_eq!(rest(&s), Some(Tag::Int(0)), "its clients hear of it");
                        s.destroyed.clear();
                    }
                });
            },
        );
    }

    /// The pairs are those of the world that is open, whichever host object asks.
    #[test]
    fn a_pair_is_resolved_once_for_each_world() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_pair_is_resolved_once_for_each_world",
            || {
                let (s, _world) = server();
                assert!(ropes::parts(&s, Some(PULLEY_ID)).is_some());
                let (bare, _world) = TestServer::with_extra_states(&[], &[], |_| {});
                assert!(ropes::parts(&bare, Some(PULLEY_ID)).is_some(), "kept");
                ropes::world_opened(&bare);
                assert_eq!(ropes::parts(&bare, Some(PULLEY_ID)), None);
                ropes::world_opened(&s);
                assert!(ropes::parts(&s, Some(PULLEY_ID)).is_some());
            },
        );
    }

    /// Foreign boundary (unmovable and movable, both directions):
    /// 1) Create's rope under the chain pulley's own ends the scan and is refused as unmovable
    ///    (`PushReaction.BLOCK`): nothing moves, nothing is converted.
    /// 2) A movable foreign rope segment ends the scan and is picked up as the anchor under
    ///    normal movement rules rather than treated as own rope.
    /// 3) Create's own pulley over chain rope stops at the chain rope and evaluates it as its
    ///    anchor rather than scanning it as Create's rope.
    #[test]
    fn a_foreign_rope_ends_the_scan_and_follows_normal_movement_rules() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_foreign_rope_ends_the_scan_and_follows_normal_movement_rules",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    let rope = s.state(ROPE);
                    s.push_reactions.insert(rope, PushReaction::Immoveable);
                    place(&mut s, at(69), CHAIN);
                    place(&mut s, at(68), ROPE);
                    place(&mut s, at(67), CREATE_MAGNET);
                    place(&mut s, at(66), STONE);
                    place(&mut s, MOTOR, MOTOR_EAST);
                    place(&mut s, PULLEY, CHAIN_PULLEY);
                    with_world(|w| w.read_motor_setting(0, MOTOR, 16));
                    for _ in 0..40 {
                        game_tick(&mut s);
                    }
                    assert!(!running(&s));
                    assert_eq!(column(&s, 69, 66), [CHAIN, ROPE, CREATE_MAGNET, STONE]);
                    assert_eq!(super::hanging_rope(&s.level(), PULLEY), 1);

                    // Movable foreign rope (`test:other_rope`, default push reaction) ends the
                    // scan at length 1 and is lifted as the structure's anchor block.
                    let air = s.state(AIR);
                    for y in 62..=69 {
                        let _ = s.level().set_state(at(y), air, update_all());
                    }
                    place(&mut s, at(69), CHAIN);
                    place(&mut s, at(68), "test:other_rope[waterlogged=false]");
                    place(&mut s, at(65), STONE);
                    with_world(|w| w.dims[0].lifts.pulley_checks.push(PULLEY));
                    tick_until(&mut s, true, 20);
                    assert_eq!(
                        with_world(|w| w.dims[0].lifts.pulleys[&PULLEY].initial),
                        Some(1),
                        "scan stopped before foreign rope"
                    );
                    tick_until(&mut s, false, 400);
                    assert_eq!(
                        column(&s, 69, 65),
                        [
                            CHAIN,
                            CHAIN,
                            CHAIN_MAGNET,
                            "test:other_rope[waterlogged=false]",
                            STONE
                        ],
                        "foreign rope moved as anchor, never converted to own rope"
                    );

                    // Stock Create pulley over chain rope: stops at chain rope (offset 0),
                    // treats chain rope as anchor rather than Create's rope.
                    for y in 62..=70 {
                        let _ = s.level().set_state(at(y), air, update_all());
                    }
                    place(&mut s, at(69), CHAIN);
                    place(&mut s, at(66), STONE);
                    place(&mut s, PULLEY, ROPE_PULLEY_X);
                    assert_eq!(super::hanging_rope(&s.level(), PULLEY), 0);
                    with_world(|w| w.read_motor_setting(0, MOTOR, 16));
                    tick_until(&mut s, true, 20);
                    assert_eq!(
                        with_world(|w| w.dims[0].lifts.pulleys[&PULLEY].initial),
                        Some(0),
                        "stock pulley does not count chain rope as its own"
                    );
                    tick_until(&mut s, false, 400);
                    assert_eq!(
                        column(&s, 69, 66),
                        [ROPE, CREATE_MAGNET, CHAIN, STONE],
                        "stock pulley moved chain rope as anchor and placed Create's rope above it"
                    );
                });
            },
        );
    }

    /// Obstruction and drops:
    /// 1) A block in the column where the pulley stops breaks first, dropping only without a
    ///    collision shape, and its own rope takes its place.
    /// 2) An unbreakable block (`destroy_speed == -1.0`) in the column is left intact while
    ///    the rest of the column still receives the pulley's own rope and magnet.
    #[test]
    fn stopping_breaks_what_is_in_its_column_and_respects_unbreakable_obstructions() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::stopping_breaks_what_is_in_its_column_and_respects_unbreakable_obstructions",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    const GRASS: &str = crate::glue::trains::test_server::GRASS;
                    place(&mut s, at(68), GRASS);
                    let grass = s.state(GRASS);
                    s.hollow.insert(grass);
                    place(&mut s, at(67), STONE);
                    s.destroyed.clear();
                    let parts = ropes::parts(&s, Some(PULLEY_ID)).expect("usable pair");
                    super::place_ropes(&mut s.level(), PULLEY, 3, Some(&parts));
                    assert_eq!(s.destroyed, [(at(67), false), (at(68), true)]);
                    assert_eq!(column(&s, 69, 67), [CHAIN, CHAIN, CHAIN_MAGNET]);

                    // Unbreakable obstruction in the column: left untouched, other cells filled.
                    let air = s.state(AIR);
                    for y in 67..=69 {
                        let _ = s.level().set_state(at(y), air, update_all());
                    }
                    place(&mut s, at(68), BEDROCK);
                    let bedrock = s.state(BEDROCK);
                    s.destroy_speeds.insert(bedrock, -1.0);
                    s.destroyed.clear();
                    super::place_ropes(&mut s.level(), PULLEY, 3, Some(&parts));
                    assert!(s.destroyed.is_empty());
                    assert_eq!(column(&s, 69, 67), [CHAIN, BEDROCK, CHAIN_MAGNET]);
                });
            },
        );
    }

    /// Restarted mid-lift, the running pulley comes back with its family and puts back its
    /// own pair; saved with a family no registration names (its mod gone) it puts back none,
    /// not Create's, and its structure still lands.
    #[test]
    fn a_restart_mid_lift_keeps_the_family_and_a_missing_one_hangs_nothing() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_restart_mid_lift_keeps_the_family_and_a_missing_one_hangs_nothing",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    place(&mut s, at(69), CHAIN);
                    place(&mut s, at(68), CHAIN_MAGNET);
                    place(&mut s, at(67), STONE);
                    place(&mut s, MOTOR, MOTOR_EAST);
                    place(&mut s, PULLEY, CHAIN_PULLEY);
                    with_world(|w| w.read_motor_setting(0, MOTOR, 16));
                    tick_until(&mut s, true, 20);
                    for _ in 0..40 {
                        game_tick(&mut s);
                    }
                    let chunk = [PULLEY[0] >> 4, PULLEY[2] >> 4];
                    let mut saved = Compound::new();
                    super::chunk_save(&s.level(), chunk, &mut saved);
                    let crate::platform::Tag::List(list) = &saved[&"create_lifts".into()] else {
                        panic!("no saved lift");
                    };
                    let crate::platform::Tag::Compound(entry) = &list[0] else {
                        panic!()
                    };
                    assert_eq!(
                        entry.get(&super::ROPE_FAMILY.into()),
                        Some(&crate::platform::Tag::String(PULLEY_ID.into()))
                    );

                    // The server stops and starts again: the pulley comes back from its save.
                    let restart = |s: &mut TestServer, saved: &Compound| {
                        super::forget();
                        with_world(|w| w.dims[0].lifts.pulleys.clear());
                        super::chunk_load(&mut s.level(), saved);
                        with_world(|w| {
                            w.dims[0].lifts.placed(
                                PULLEY,
                                create_engine::Block::RopePulley,
                                &Default::default(),
                            );
                        });
                        assert!(running(s));
                    };
                    restart(&mut s, &saved);
                    let air = s.state(AIR);
                    assert!(s.level().set_state(MOTOR, air, update_all()));
                    tick_until(&mut s, false, 20);
                    let names = column(&s, 69, 60);
                    let stone = names.iter().position(|n| n == STONE).expect("landed");
                    assert!(stone >= 3, "it went on down after the restart: {names:?}");
                    assert_eq!(names[stone - 1], CHAIN_MAGNET);
                    assert!(names[..stone - 1].iter().all(|n| n == CHAIN), "{names:?}");

                    // Again, now saved by a pulley block no registration names.
                    for y in 60..=69 {
                        let _ = s.level().set_state(at(y), air, update_all());
                    }
                    place(&mut s, at(69), CHAIN);
                    place(&mut s, at(68), CHAIN_MAGNET);
                    place(&mut s, at(67), STONE);
                    place(&mut s, MOTOR, MOTOR_EAST);
                    with_world(|w| w.read_motor_setting(0, MOTOR, 16));
                    tick_until(&mut s, true, 40);
                    for _ in 0..40 {
                        game_tick(&mut s);
                    }
                    let mut saved = Compound::new();
                    super::chunk_save(&s.level(), chunk, &mut saved);
                    let crate::platform::Tag::List(list) =
                        saved.get_mut(&"create_lifts".into()).expect("saved lift")
                    else {
                        panic!()
                    };
                    let crate::platform::Tag::Compound(entry) = &mut list[0] else {
                        panic!()
                    };
                    entry.insert(
                        super::ROPE_FAMILY.into(),
                        crate::platform::Tag::String("gone:chain_pulley".into()),
                    );
                    restart(&mut s, &saved);
                    assert!(s.level().set_state(MOTOR, air, update_all()));
                    tick_until(&mut s, false, 20);
                    let names = column(&s, 69, 60);
                    let stone = names.iter().position(|n| n == STONE).expect("landed");
                    assert!(
                        names[..stone].iter().all(|n| n == AIR),
                        "no rope of any pair: {names:?}"
                    );
                });
            },
        );
    }

    /// The API claims all three roles or none, refuses ids it can't take, and prevents other
    /// registrations from claiming a rope or magnet role afterward.
    #[test]
    fn registration_claims_all_three_roles_or_none() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::registration_claims_all_three_roles_or_none",
            || {
                let (_s, world) = TestServer::with_extra_states(&[], &extra(), |r| {
                    let parts = RopeParts {
                        rope: "test:chain_rope",
                        magnet: "test:chain_magnet",
                    };
                    let dummy = r.block_entity_type("test:early").blocks(&[]).build();
                    assert_eq!(
                        register_rope_pulley(r, PULLEY_ID, &dummy, parts),
                        Err(FamilyError::NoCreate),
                        "before Create's kinetic type"
                    );
                    let kind = keys(r);
                    for (bad, err) in [
                        (
                            "chain_pulley",
                            FamilyError::InvalidId {
                                id: "chain_pulley".into(),
                            },
                        ),
                        (
                            "create:rope_pulley",
                            FamilyError::ReservedNamespace {
                                id: "create:rope_pulley".into(),
                            },
                        ),
                    ] {
                        assert_eq!(register_rope_pulley(r, bad, &kind, parts), Err(err));
                    }
                    let same = RopeParts {
                        rope: "test:chain_rope",
                        magnet: "test:chain_rope",
                    };
                    assert_eq!(
                        register_rope_pulley(r, PULLEY_ID, &kind, same),
                        Err(FamilyError::ConflictingRole {
                            id: "test:chain_rope".into()
                        })
                    );
                    let stock = RopeParts {
                        rope: "create:rope",
                        magnet: "test:chain_magnet",
                    };
                    assert_eq!(
                        register_rope_pulley(r, PULLEY_ID, &kind, stock),
                        Err(FamilyError::ReservedNamespace {
                            id: "create:rope".into()
                        })
                    );
                    // Refused: nothing of it is registered.
                    assert!(!crate::glue::states::is_alias_name(PULLEY_ID));
                    assert_eq!(ropes::pair_of(Some(PULLEY_ID)), None);

                    assert_eq!(register_rope_pulley(r, PULLEY_ID, &kind, parts), Ok(()));
                    assert_eq!(
                        register_rope_pulley(r, PULLEY_ID, &kind, parts),
                        Err(FamilyError::Duplicate {
                            id: PULLEY_ID.into()
                        })
                    );
                    // Another pulley can't share the pair, nor take a pulley as its rope.
                    let other = RopeParts {
                        rope: "test:other_rope",
                        magnet: "test:other_magnet",
                    };
                    let other_kind = r
                        .block_entity_type("test:other_pulleys")
                        .blocks(&["test:other_pulley"])
                        .build();
                    assert_eq!(
                        register_rope_pulley(r, "test:other_pulley", &other_kind, parts),
                        Err(FamilyError::ConflictingRole {
                            id: "test:chain_rope".into()
                        })
                    );
                    let pulley_as_rope = RopeParts {
                        rope: PULLEY_ID,
                        magnet: "test:other_magnet",
                    };
                    assert_eq!(
                        register_rope_pulley(r, "test:other_pulley", &other_kind, pulley_as_rope),
                        Err(FamilyError::ConflictingRole {
                            id: PULLEY_ID.into()
                        })
                    );
                    assert!(!crate::glue::states::is_alias_name("test:other_pulley"));

                    // Other addon roles conflict both ways with the rope pulley family.
                    let link_kind = r
                        .block_entity_type("test:link_kind")
                        .blocks(&["test:link"])
                        .build();
                    assert_eq!(register_link(r, "test:link", &link_kind, |_| None), Ok(()));
                    assert_eq!(
                        register_link(r, "test:chain_rope", &link_kind, |_| None),
                        Err(RegisterLinkError::ConflictingRole {
                            block: "test:chain_rope".into()
                        })
                    );
                    assert_eq!(
                        register_link(r, "test:chain_pulley", &link_kind, |_| None),
                        Err(RegisterLinkError::ActsAsCreate {
                            block: PULLEY_ID.into()
                        })
                    );
                    let spout = Behaviour::new(|_, _, _| 0);
                    assert_eq!(register_block("test:mould", spout), Ok(()));
                    assert_eq!(
                        register_block("test:chain_magnet", spout),
                        Err(RegisterSpoutingError::ConflictingRole {
                            target: "test:chain_magnet".into()
                        })
                    );
                    assert_eq!(
                        register_block("test:chain_pulley", spout),
                        Err(RegisterSpoutingError::ActsAsCreate {
                            target: PULLEY_ID.into()
                        })
                    );
                    assert_eq!(register_bracket(r, "test:bracket"), Ok(()));
                    assert_eq!(
                        register_bracket(r, "test:chain_rope"),
                        Err(FamilyError::ConflictingRole {
                            id: "test:chain_rope".into()
                        })
                    );
                    assert_eq!(
                        register_bracket(r, "test:chain_pulley"),
                        Err(FamilyError::ConflictingRole {
                            id: PULLEY_ID.into()
                        })
                    );
                    let girder_kind = r
                        .block_entity_type("test:girder_shaft_kind")
                        .blocks(&["test:girder_shaft"])
                        .build();
                    assert_eq!(
                        register_girder(r, "test:girder", "test:girder_shaft", &girder_kind),
                        Ok(())
                    );
                    assert_eq!(
                        register_girder(
                            r,
                            "test:girder_shared",
                            "test:girder_shared_shaft",
                            &girder_kind
                        ),
                        Ok(()),
                        "girder families may share a shaft block entity type"
                    );
                    assert_eq!(
                        register_girder(r, "test:chain_rope", "test:girder_shaft", &girder_kind),
                        Err(FamilyError::ConflictingRole {
                            id: "test:chain_rope".into()
                        })
                    );
                    assert_eq!(
                        register_girder(r, "test:girder_b", "test:girder_shaft_b", &kind),
                        Err(FamilyError::ConflictingRole {
                            id: "test:girder_shaft_b".into()
                        })
                    );

                    // A block already acting as one of Create's can't be a pulley.
                    let shafts = r.block_entity_type("test:shafts").blocks(&[]).build();
                    acts_as(r, "test:shaft", &shafts, "create:shaft").unwrap();
                    assert_eq!(
                        acts_as(r, "test:shaft_other", &kind, "create:shaft"),
                        Err(ActsAsError::AlreadyRegistered {
                            block: "test:shaft_other".into()
                        }),
                        "acts_as may not share a rope pulley's type"
                    );
                    for bad in [
                        "test:shaft",
                        "test:link",
                        "test:mould",
                        "test:bracket",
                        "test:girder",
                    ] {
                        assert_eq!(
                            register_rope_pulley(r, bad, &other_kind, other),
                            Err(FamilyError::ConflictingRole { id: bad.into() }),
                            "{bad}"
                        );
                    }
                    for (rope, magnet, id) in [
                        ("test:link", "test:other_magnet", "test:link"),
                        ("test:other_rope", "test:mould", "test:mould"),
                        ("test:bracket", "test:other_magnet", "test:bracket"),
                        ("test:other_rope", "test:girder", "test:girder"),
                    ] {
                        assert_eq!(
                            register_rope_pulley(
                                r,
                                "test:other_pulley",
                                &other_kind,
                                RopeParts { rope, magnet }
                            ),
                            Err(FamilyError::ConflictingRole { id: id.into() })
                        );
                    }

                    // A pulley's block entity type can't be Create's, a kinetic part's, a
                    // redstone link's, a girder's or an alias's.
                    let part_kind = r
                        .block_entity_type("test:part_be")
                        .blocks(&["test:part"])
                        .build();
                    assert_eq!(register_part(r, "test:part", &part_kind, |_| None), Ok(()));
                    let own = crate::glue::kinetics::kind().unwrap();
                    for bad_kind in [own, kind, part_kind, link_kind, girder_kind, shafts] {
                        assert_eq!(
                            register_rope_pulley(r, "test:other_pulley", &bad_kind, other),
                            Err(FamilyError::ConflictingRole {
                                id: "test:other_pulley".into()
                            })
                        );
                    }

                    // A valid second family claims its ids; neither family can share them.
                    assert_eq!(
                        register_rope_pulley(r, "test:other_pulley", &other_kind, other),
                        Ok(())
                    );
                    assert_eq!(
                        register_rope_pulley(r, "test:other_pulley", &other_kind, other),
                        Err(FamilyError::Duplicate {
                            id: "test:other_pulley".into()
                        })
                    );
                    let third_kind = r
                        .block_entity_type("test:third_pulleys")
                        .blocks(&["test:third_pulley"])
                        .build();
                    for (rope, magnet, id) in [
                        ("test:chain_rope", "test:third_magnet", "test:chain_rope"),
                        ("test:third_rope", "test:chain_magnet", "test:chain_magnet"),
                        ("test:other_rope", "test:third_magnet", "test:other_rope"),
                        (PULLEY_ID, "test:third_magnet", PULLEY_ID),
                    ] {
                        assert_eq!(
                            register_rope_pulley(
                                r,
                                "test:third_pulley",
                                &third_kind,
                                RopeParts { rope, magnet }
                            ),
                            Err(FamilyError::ConflictingRole { id: id.into() })
                        );
                    }

                    // Claimed rope and magnet ids are refused by other APIs too.
                    assert_eq!(
                        acts_as(r, "test:chain_rope", &shafts, "create:shaft"),
                        Err(ActsAsError::AlreadyRegistered {
                            block: "test:chain_rope".into()
                        })
                    );
                    assert_eq!(
                        register_part(r, "test:chain_magnet", &part_kind, |_| None),
                        Err(RegisterPartError::ConflictingRole {
                            block: "test:chain_magnet".into()
                        })
                    );
                    assert_eq!(
                        register_forwarder(r, "test:chain_rope", |_| [false; 3]),
                        Err(RegisterPartError::ConflictingRole {
                            block: "test:chain_rope".into()
                        })
                    );
                    assert_eq!(
                        register_belt_processing("test:chain_magnet", |_| Process::Pass),
                        Err(RegisterProcessingError::ConflictingRole {
                            block: "test:chain_magnet".into()
                        })
                    );
                    assert_eq!(
                        ropes::pair_of(Some(PULLEY_ID)),
                        Some(("test:chain_rope", "test:chain_magnet"))
                    );
                    assert_eq!(
                        ropes::pair_of(Some("test:other_pulley")),
                        Some(("test:other_rope", "test:other_magnet"))
                    );
                });
                drop(world);
            },
        );
    }

    /// A pair whose magnet takes no `waterlogged` (the Bits port's magnet as declared today)
    /// can't be put back in water: the family is unusable, says so, and its pulley lifts
    /// nothing rather than hanging Create's rope.
    #[test]
    fn a_magnet_without_waterlogged_leaves_the_pulley_idle() {
        isolated_assembly(
            "glue::contraptions::lifts::family_tests::a_magnet_without_waterlogged_leaves_the_pulley_idle",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &extra(), |r| {
                    let kind = keys(r);
                    let parts = RopeParts {
                        rope: "test:chain_rope",
                        magnet: DRY_MAGNET,
                    };
                    assert_eq!(register_rope_pulley(r, PULLEY_ID, &kind, parts), Ok(()));
                });
                with_test_world(world, || {
                    assert_eq!(ropes::parts(&s, Some(PULLEY_ID)), None);
                    place(&mut s, at(69), CHAIN);
                    place(&mut s, at(68), STONE);
                    place(&mut s, MOTOR, MOTOR_EAST);
                    place(&mut s, PULLEY, CHAIN_PULLEY);
                    with_world(|w| w.read_motor_setting(0, MOTOR, 16));
                    for _ in 0..40 {
                        game_tick(&mut s);
                    }
                    assert!(!running(&s));
                    assert_eq!(column(&s, 69, 68), [CHAIN, STONE]);
                    // Create's own pulley is untouched by it.
                    assert!(ropes::parts(&s, None).is_some());
                });
            },
        );
    }
}
