//! The shape of encased chain drives and adjustable chain gearshifts: their place in a chain, taken
//! as they are placed (`ChainDriveBlock.getStateForPlacement`) and when a neighbour changes
//! (`updateShape`), before a drive placed there looks for a source in its first tick. The game
//! asks for the second inside the writes of players, commands and its own ([`ChainShape`]). Of the
//! mod's own it asks only after the mod's pass, so [`write`] shapes the neighbours itself, and the
//! game's question then changes nothing.

use super::server::ServerLevel;
use super::states;
use super::world::{level_index, with_world};
use crate::platform::{
    BlockPart, BlockState, BlockUpdateFlags, HostBlockStates as _, LevelHost, LevelTicksHost,
    UpdateShapeEvent,
};
use create_engine::Block;
use create_engine::chain::{Drive, UPDATE_SHAPE_ORDER};
use create_engine::kinetics::{Dir, Part};

pub fn register(r: &mut dyn crate::platform::Registrar) {
    for block in [Block::EncasedChainDrive, Block::AdjustableChainGearshift] {
        states::block_part(r, block, ChainShape);
    }
}

fn beside(pos: [i32; 3], d: Dir) -> [i32; 3] {
    let o = d.offset();
    [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]]
}

/// The chain drive in `state` at `pos`, Create's or another mod's part with a chain.
fn drive(level: &dyn LevelHost, pos: [i32; 3], state: BlockState) -> Option<Drive> {
    if states::level_block(level, state).is_some() {
        let (block, info) = states::level_info(level, state)?;
        return Drive::of(block, &info);
    }
    super::addon_parts::level_part(level, pos, state).and_then(of_part)
}

/// Another mod's part as the chain rules of the drives beside it read it.
fn of_part(part: Part) -> Option<Drive> {
    let chain = part.chain?;
    Some(Drive::of_chain(
        part.axis,
        chain.along,
        chain.positive,
        chain.negative,
    ))
}

/// Create's own chain drive in the state with the engine's id `id`.
fn own(id: u32) -> Option<Drive> {
    if id == 0 {
        return None;
    }
    with_world(|w| w.table.get(id).and_then(|(b, info)| Drive::of(b, info))).flatten()
}

/// [`drive`] at `pos` of one of the glue's own levels.
fn standing(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Drive> {
    let state = lv.block_state(pos)?;
    match states::id_or_none(state) {
        0 => super::addon_parts::server_part(lv, pos, state).and_then(of_part),
        id => own(id),
    }
}

/// A write of the mod's own that leaves `state` at `pos` (`Level.setBlock`): the chain drives
/// beside it are shaped within it. The engine takes the write and each shape as they are made,
/// in the level's order.
pub(super) fn write(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    state: BlockState,
    flags: BlockUpdateFlags,
    write: impl FnOnce(&mut ServerLevel<'_>) -> bool,
) -> bool {
    if flags.contains(BlockUpdateFlags::KNOWN_SHAPE) {
        return write(lv);
    }
    written(lv, pos, states::id_or_none(state), write)
}

/// [`write`] for `Level.destroyBlock`.
pub(super) fn destroy(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    destroy: impl FnOnce(&mut ServerLevel<'_>) -> bool,
) -> bool {
    written(lv, pos, 0, destroy)
}

fn written(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    new: u32,
    write: impl FnOnce(&mut ServerLevel<'_>) -> bool,
) -> bool {
    let old = lv.block(pos);
    let chained = own(old).is_some()
        || own(new).is_some()
        || UPDATE_SHAPE_ORDER
            .iter()
            .any(|&d| own(lv.block(beside(pos, d))).is_some());
    if !chained {
        return write(lv);
    }
    let written = if (old, new) == (0, 0) {
        write(lv)
    } else {
        super::kinetics::write_now(lv, pos, write)
    };
    if written {
        shape_beside(lv, pos);
    }
    written
}

/// `Contraption.removeBlocksFromWorld`: a moving structure's cells leave the world with
/// `UPDATE_KNOWN_SHAPE`, then `markAndNotifyBlock` updates their neighbours' shapes.
pub(super) fn cells_taken(lv: &mut ServerLevel<'_>, taken: impl IntoIterator<Item = [i32; 3]>) {
    for pos in taken {
        shape_beside(lv, pos);
    }
}

/// `Level.setBlock`'s `updateNeighbourShapes` for the chain drives beside `pos`, each change
/// telling its own neighbours before the next is told.
fn shape_beside(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    for d in UPDATE_SHAPE_ORDER {
        let at = beside(pos, d);
        let Some(now) = own(lv.block(at)) else {
            continue;
        };
        let next = now.update_shape(d.opposite(), standing(lv, pos));
        if next == now {
            continue;
        }
        let facts = lv.host.block_states();
        let state = lv
            .block_state(at)
            .and_then(|s| with_shape(|s, k, v| s.with(&facts, k, v).ok(), s, next));
        if let Some(state) = state {
            lv.replace_state(at, state, super::server::update_all());
        }
    }
}

/// `state` with the place in its chain that `drive` has.
pub(super) fn with_shape(
    set: impl Fn(BlockState, &str, &str) -> Option<BlockState>,
    state: BlockState,
    drive: Drive,
) -> Option<BlockState> {
    let along = if drive.along_first { "true" } else { "false" };
    set(
        set(state, "axis_along_first", along)?,
        "part",
        drive.part.name(),
    )
}

fn shaped(level: &dyn LevelHost, state: BlockState, drive: Drive) -> Option<BlockState> {
    with_shape(|s, k, v| level.state_with_property(s, k, v), state, drive)
}

/// `ChainDriveBlock.getStateForPlacement` once `state` has its axis: shaped by the drives beside
/// `pos`.
pub(super) fn placed(level: &dyn LevelHost, pos: [i32; 3], state: BlockState) -> BlockState {
    let next = drive(level, pos, state).map(|now| {
        now.shaped(|d| {
            let at = beside(pos, d);
            drive(level, at, level.block_state(at)?)
        })
    });
    next.and_then(|next| shaped(level, state, next))
        .unwrap_or(state)
}

/// `ChainDriveBlock.updateShape`: what the drive in `state` at `pos` becomes now that
/// `neighbour` is on its `face`; None when it stays as it is.
pub(super) fn updated(
    level: &dyn LevelHost,
    pos: [i32; 3],
    state: BlockState,
    face: Dir,
    neighbour: BlockState,
) -> Option<BlockState> {
    let now = drive(level, pos, state)?;
    let next = now.update_shape(face, drive(level, beside(pos, face), neighbour));
    (next != now).then(|| shaped(level, state, next)).flatten()
}

struct ChainShape;

#[crate::platform::sunrise_part]
impl BlockPart for ChainShape {
    fn update_shape(
        &self,
        level: &mut dyn LevelTicksHost,
        event: &mut UpdateShapeEvent,
    ) -> Option<BlockState> {
        level_index(event.dimension.key().id())?;
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let face = Dir::ALL[event.direction as usize];
        updated(level, pos, event.state, face, event.neighbour)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::kinetics::{Kinetics, Solve, write_now};
    use crate::glue::logistics::Logistics;
    use crate::glue::server::update_all;
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::test_server::{MOTOR, TestServer, isolated_assembly};
    use crate::glue::world::{with_test_world, with_world};

    const LONE: &str = "create:encased_chain_drive[axis=x,axis_along_first=true,part=none]";
    const STATES: [(&str, u16); 7] = [
        (LONE, 0),
        (
            "create:encased_chain_drive[axis=x,axis_along_first=false,part=none]",
            1,
        ),
        (
            "create:encased_chain_drive[axis=x,axis_along_first=false,part=start]",
            2,
        ),
        (
            "create:encased_chain_drive[axis=x,axis_along_first=false,part=middle]",
            3,
        ),
        (
            "create:encased_chain_drive[axis=x,axis_along_first=false,part=end]",
            4,
        ),
        (
            "create:encased_chain_drive[axis=x,axis_along_first=true,part=start]",
            5,
        ),
        (
            "create:encased_chain_drive[axis=x,axis_along_first=true,part=end]",
            6,
        ),
    ];
    const NEAR: [i32; 3] = [1, 64, 0];
    const FAR: [i32; 3] = [1, 64, 1];

    /// A level tick: the inputs, the block-entity walk and the solve, the notices of the mod's own
    /// writes after them.
    fn tick(s: &mut TestServer) {
        crate::glue::settle_unheard(&mut s.level());
        s.held_notices = Some(Vec::new());
        Kinetics.level_tick(&mut s.level());
        Logistics.level_tick(&mut s.level());
        Solve.level_tick(&mut s.level());
        s.release_notices();
    }

    fn put(s: &mut TestServer, pos: [i32; 3]) {
        let state = placed(&s.level_view(), pos, s.state(LONE));
        s.player_sets(pos, state);
    }

    /// Structures land at `cells` in a level tick, before its walk; `goes` then leave again.
    fn land(s: &mut TestServer, cells: &[[i32; 3]], goes: &[[i32; 3]]) {
        s.held_notices = Some(Vec::new());
        for &pos in cells {
            let state = placed(&s.level_view(), pos, s.state(LONE));
            let set = |lv: &mut ServerLevel<'_>| lv.set_state(pos, state, update_all());
            assert!(write_now(&mut s.level(), pos, set));
        }
        for &pos in goes {
            assert!(s.level().destroy_block(pos, true));
        }
        Logistics.level_tick(&mut s.level());
        Solve.level_tick(&mut s.level());
        s.release_notices();
        tick(s);
    }

    fn parts(s: &TestServer, cells: &[[i32; 3]]) -> Vec<String> {
        let view = s.level_view();
        let part = |p| drive(&view, p, s.blocks[&p]).map_or("gone", |d| d.part.name());
        cells.iter().map(|&p| part(p).to_owned()).collect()
    }

    fn speed(pos: [i32; 3]) -> Option<f32> {
        with_world(|w| w.speed(0, pos)).flatten()
    }

    fn beside_a_turning_drive(test: &str, then: impl FnOnce(&mut TestServer)) {
        isolated_assembly(&format!("glue::chain_drives::tests::{test}"), || {
            let (mut s, world) = TestServer::with_extra_states(&[], &STATES, |_| {});
            with_test_world(world, || {
                let motor = s.state(MOTOR);
                assert!(s.level().set_state([0, 64, 0], motor, update_all()));
                put(&mut s, NEAR);
                for _ in 0..5 {
                    tick(&mut s);
                }
                assert_eq!(speed(NEAR), Some(16.0));
                then(&mut s);
            });
        });
    }

    #[test]
    fn a_drive_placed_beside_a_turning_one_turns() {
        beside_a_turning_drive("a_drive_placed_beside_a_turning_one_turns", |s| {
            put(s, FAR);
            for (pos, part) in [(NEAR, "start"), (FAR, "end")] {
                let state = format!(
                    "create:encased_chain_drive[axis=x,axis_along_first=false,part={part}]"
                );
                assert_eq!(s.blocks[&pos], s.state(&state));
            }
            tick(s);
            assert_eq!(speed(FAR), Some(16.0));
            // A third: the second goes on to it.
            let third = [1, 64, 2];
            put(s, third);
            tick(s);
            assert_eq!(speed(third), Some(16.0));
            // The middle one broken, the far one stands alone.
            let air = s.state("minecraft:air");
            assert!(s.level().set_state(FAR, air, update_all()));
            for _ in 0..3 {
                tick(s);
            }
            assert_eq!((speed(NEAR), speed(third)), (Some(16.0), Some(0.0)));
        });
    }

    /// The game asks the neighbours of the mod's own writes only after the mod's pass: by then
    /// they have their shape, and the drive that landed has found its source in the walk.
    #[test]
    fn a_drive_landing_beside_a_turning_one_turns() {
        beside_a_turning_drive("a_drive_landing_beside_a_turning_one_turns", |s| {
            let before = s.reshaped;
            land(s, &[FAR], &[]);
            assert_eq!(parts(s, &[NEAR, FAR]), ["start", "end"]);
            assert_eq!((speed(FAR), s.reshaped), (Some(16.0), before));
        });
    }

    #[test]
    fn a_chain_landing_at_once_turns() {
        beside_a_turning_drive("a_chain_landing_at_once_turns", |s| {
            let before = s.reshaped;
            let cells = [[1, 64, 3], FAR, [1, 64, 2]];
            land(s, &cells, &[]);
            assert_eq!(
                parts(s, &[NEAR, FAR, [1, 64, 2], [1, 64, 3]]),
                ["start", "middle", "middle", "end"]
            );
            assert_eq!(cells.map(speed), [Some(16.0); 3]);
            assert_eq!(s.reshaped, before);
        });
    }

    #[test]
    fn a_drive_that_lands_and_goes_in_a_tick_leaves_no_chain() {
        let test = "a_drive_that_lands_and_goes_in_a_tick_leaves_no_chain";
        beside_a_turning_drive(test, |s| {
            land(s, &[FAR], &[FAR]);
            assert_eq!(parts(s, &[NEAR, FAR]), ["none", "gone"]);
            assert_eq!((speed(NEAR), speed(FAR)), (Some(16.0), None));
        });
    }

    /// A drill breaks what just landed, past the mod's own writes, and stone lands there after it.
    #[test]
    fn a_drive_broken_and_replaced_in_a_tick_is_gone() {
        let test = "a_drive_broken_and_replaced_in_a_tick_is_gone";
        beside_a_turning_drive(test, |s| {
            s.held_notices = Some(Vec::new());
            let state = placed(&s.level_view(), FAR, s.state(LONE));
            let stone = s.state("minecraft:stone");
            assert!(s.level().set_state(FAR, state, update_all()));
            let air = s.state("minecraft:air");
            let lv = s.level();
            let broken = lv.level.set_block(&mut *lv.host, FAR, air, update_all());
            assert!(matches!(broken, Ok(true)));
            let set = |lv: &mut ServerLevel<'_>| lv.set_state(FAR, stone, update_all());
            assert!(write_now(&mut s.level(), FAR, set));
            s.release_notices();
            tick(s);
            let has = with_world(|w| w.block_at(0, FAR)).flatten();
            assert_eq!((has, speed(FAR)), (None, None));
            assert_eq!(
                (parts(s, &[NEAR]), speed(NEAR)),
                (vec!["none".to_owned()], Some(16.0))
            );
        });
    }

    #[test]
    fn a_chain_broken_by_the_mod_is_two() {
        beside_a_turning_drive("a_chain_broken_by_the_mod_is_two", |s| {
            let before = s.reshaped;
            let third = [1, 64, 2];
            land(s, &[FAR, third], &[]);
            assert_eq!(speed(third), Some(16.0));
            land(s, &[], &[FAR]);
            assert_eq!(parts(s, &[NEAR, FAR, third]), ["none", "gone", "none"]);
            assert_eq!((speed(NEAR), speed(third)), (Some(16.0), Some(0.0)));
            assert_eq!(s.reshaped, before);
        });
    }

    /// A structure takes the middle drive away: the game asks nobody, as it wrote with
    /// `KNOWN_SHAPE`.
    #[test]
    fn a_chain_a_structure_takes_a_drive_from_is_two() {
        beside_a_turning_drive("a_chain_a_structure_takes_a_drive_from_is_two", |s| {
            let third = [1, 64, 2];
            land(s, &[FAR, third], &[]);
            let air = s.state("minecraft:air");
            s.held_notices = Some(Vec::new());
            let flags = update_all() | BlockUpdateFlags::KNOWN_SHAPE;
            assert!(s.level().set_state(FAR, air, flags));
            cells_taken(&mut s.level(), [FAR]);
            s.release_notices();
            tick(s);
            assert_eq!(parts(s, &[NEAR, FAR, third]), ["none", "gone", "none"]);
            assert_eq!((speed(NEAR), speed(third)), (Some(16.0), Some(0.0)));
        });
    }
}
