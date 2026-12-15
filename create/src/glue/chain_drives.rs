//! The shape of encased chain drives and adjustable chain gearshifts: their place in a chain,
//! taken inside the block change that gives it (`ChainDriveBlock.getStateForPlacement`,
//! `updateShape`), before a drive placed there looks for a source in its first tick.

use super::states;
use super::world::level_index;
use crate::platform::{BlockPart, BlockState, LevelHost, LevelTicksHost, UpdateShapeEvent};
use create_engine::Block;
use create_engine::chain::Drive;
use create_engine::kinetics::Dir;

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
    let part = super::addon_parts::level_part(level, pos, state)?;
    let chain = part.chain?;
    Some(Drive::of_chain(
        part.axis,
        chain.along,
        chain.positive,
        chain.negative,
    ))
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
        let dim = level_index(event.dimension.key().id())?;
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let face = Dir::ALL[event.direction as usize];
        let next = updated(level, pos, event.state, face, event.neighbour)?;
        super::kinetics::note_shaped(dim, pos);
        Some(next)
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
        s.held_notices = Some(Vec::new());
        Kinetics.level_tick(&mut s.level());
        Logistics.level_tick(&mut s.level());
        Solve.level_tick(&mut s.level());
        s.release_notices();
    }

    fn put(s: &mut TestServer, pos: [i32; 3]) {
        let lone = s.state(LONE);
        let state = placed(&s.level_view(), pos, lone);
        assert!(s.level().set_state(pos, state, update_all()));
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

    /// A structure's drive landing in the level tick: the engine has its neighbour's new shape
    /// with it, not with the notices after the walk.
    #[test]
    fn a_drive_landing_beside_a_turning_one_turns() {
        beside_a_turning_drive("a_drive_landing_beside_a_turning_one_turns", |s| {
            s.held_notices = Some(Vec::new());
            let lone = s.state(LONE);
            let state = placed(&s.level_view(), FAR, lone);
            assert!(write_now(&mut s.level(), FAR, |lv| lv.set_state(
                FAR,
                state,
                update_all()
            )));
            Logistics.level_tick(&mut s.level());
            Solve.level_tick(&mut s.level());
            s.release_notices();
            tick(s);
            assert_eq!(speed(FAR), Some(16.0));
        });
    }
}
