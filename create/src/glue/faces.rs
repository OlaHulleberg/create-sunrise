//! Which sides of a block are solid: what Create asks with `BlockState.isFaceSturdy` and with
//! its own `BlockHelper.hasBlockSolidSide`. The game answers the first for its own blocks. For a
//! mod's block it answers as the vanilla block it is declared from (`API_GAPS.md`), so that one
//! goes by its own shapes here.

use super::states;
use crate::platform::{BlockShapeKind, BlockState, Host, LevelHost, LevelRef, SupportType};
use create_engine::Block;
use create_engine::kinetics::Dir;
use create_engine::shapes;
pub use create_engine::shapes::Support;

fn asked(support: Support) -> SupportType {
    match support {
        Support::Full => SupportType::Full,
        Support::Center => SupportType::Center,
        Support::Rigid => SupportType::Rigid,
    }
}

/// Whether the game's answer is the block's own.
fn vanilla(name: Option<&str>) -> bool {
    name.is_none_or(|n| n.starts_with("minecraft:"))
}

fn create_block(name: Option<&str>, state: BlockState) -> Option<Block> {
    match name?.strip_prefix("create:") {
        Some(own) => Block::from_name(own),
        None => states::aliased(state),
    }
}

fn collision(
    level: LevelRef,
    host: &dyn Host,
    state: BlockState,
    pos: [i32; 3],
) -> Option<Vec<[f64; 6]>> {
    super::block_shape(level, host, state, pos, BlockShapeKind::Collision)
}

/// `BlockState.isFaceSturdy(level, pos, face, support)`; `canSupportRigidBlock` is the rigid top.
pub fn sturdy(
    level: LevelRef,
    host: &dyn Host,
    pos: [i32; 3],
    face: Dir,
    support: Support,
) -> bool {
    let Some(state) = level.block_state(host, pos) else {
        return false;
    };
    let name = state.block().id(host);
    if vanilla(name) {
        let face = super::decor::face_of(face);
        return level.block_face_sturdy(host, pos, face, asked(support)) == Some(true);
    }
    collision(level, host, state, pos).is_some_and(|boxes| {
        let boxes = shapes::support_shape(create_block(name, state), boxes);
        shapes::supports(&boxes, face, support)
    })
}

/// [`sturdy`] in a callback's level, None where it can't be read.
pub fn sturdy_in(
    level: &dyn LevelHost,
    pos: [i32; 3],
    face: Dir,
    support: Support,
) -> Option<bool> {
    let state = level.block_state(pos)?;
    let name = level.state_block(state);
    if vanilla(name) {
        return level.block_face_sturdy(pos, super::decor::face_of(face), asked(support));
    }
    let boxes = level.collision_shape(pos)?.boxes().collect();
    let boxes = shapes::support_shape(create_block(name, state), boxes);
    Some(shapes::supports(&boxes, face, support))
}

/// `Block.isFaceFull` of the block's outline (`getShape`).
pub fn outline_full(level: LevelRef, host: &dyn Host, pos: [i32; 3], face: Dir) -> bool {
    level
        .block_state(host, pos)
        .and_then(|s| super::block_shape(level, host, s, pos, BlockShapeKind::Outline))
        .is_some_and(|boxes| shapes::face_full(&boxes, face))
}

/// Whether the block at `pos` has a collision shape of its own (`canAttachLenient`).
pub fn collides(level: LevelRef, host: &dyn Host, pos: [i32; 3]) -> bool {
    level
        .block_state(host, pos)
        .and_then(|s| collision(level, host, s, pos))
        .is_some_and(|boxes| !boxes.is_empty())
}

/// `BlockHelper.hasBlockSolidSide`: a full face of the collision shape, and no leaves.
pub fn solid_side(level: LevelRef, host: &dyn Host, pos: [i32; 3], face: Dir) -> bool {
    let Some(state) = level.block_state(host, pos) else {
        return false;
    };
    let name = state.block().id(host);
    collision(level, host, state, pos).is_some_and(|boxes| {
        let boxes = shapes::bare_collision(create_block(name, state), boxes);
        shapes::face_full(&boxes, face)
    }) && super::block_in_tag(host.tags(), state.block(), "minecraft:leaves") != Some(true)
}

/// `Block.isFaceFull` of the block's collision shape in a callback's level.
pub fn collision_full(level: &dyn LevelHost, pos: [i32; 3], face: Dir) -> Option<bool> {
    let state = level.block_state(pos)?;
    let boxes = level.collision_shape(pos)?.boxes().collect();
    let boxes = shapes::bare_collision(create_block(level.state_block(state), state), boxes);
    Some(shapes::face_full(&boxes, face))
}

/// [`solid_side`] in a callback's level, None where it can't be read.
pub fn solid_side_in(level: &dyn LevelHost, pos: [i32; 3], face: Dir) -> Option<bool> {
    let state = level.block_state(pos)?;
    let leaves = super::block_in_tag(level.tags(), state.block(), "minecraft:leaves");
    Some(collision_full(level, pos, face)? && leaves != Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    const AT: [i32; 3] = [0, 64, 0];

    /// The game, as the test server here, calls every side of these sturdy.
    #[test]
    fn a_mods_block_goes_by_its_shape_and_the_games_by_its_answer() {
        isolated_assembly(
            "glue::faces::tests::a_mods_block_goes_by_its_shape_and_the_games_by_its_answer",
            || {
                const SAND: &str = "minecraft:soul_sand";
                const DEPOT: &str = "create:depot";
                const POLE: &str = "create:metal_girder[axis=y,x=false,z=true]";
                const TANK: &str = "create:fluid_tank";
                const LEAVES: &str = "addon:fig_leaves";
                let extra = [SAND, DEPOT, POLE, TANK, LEAVES].map(|text| (text, 0));
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    r.block_key(SAND);
                    r.block_key(LEAVES);
                });
                s.tag_block("minecraft:leaves", LEAVES);
                for (text, shape) in [
                    (SAND, [0.0, 0.0, 0.0, 1.0, 0.875, 1.0]),
                    (DEPOT, [0.0, 0.0, 0.0, 1.0, 0.8125, 1.0]),
                    (POLE, [0.25, 0.125, 0.0, 0.75, 0.875, 1.0]),
                ] {
                    let state = s.state(text);
                    s.outlines.insert(state, shape);
                }
                with_test_world(world, || {
                    // Full, centre and rigid above, then a solid side above and below.
                    for (text, want) in [
                        (SAND, [true, true, true, false, true]),
                        (DEPOT, [false, false, false, false, true]),
                        (POLE, [false, true, false, false, false]),
                        (TANK, [true, true, true, true, false]),
                        (LEAVES, [true, true, true, false, false]),
                    ] {
                        s.place(AT, text);
                        let lv = s.level();
                        let [full, centre, rigid] =
                            [Support::Full, Support::Center, Support::Rigid]
                                .map(|support| sturdy(lv.level, &*lv.host, AT, Dir::Up, support));
                        let [up, down] = [Dir::Up, Dir::Down]
                            .map(|face| solid_side(lv.level, &*lv.host, AT, face));
                        assert_eq!([full, centre, rigid, up, down], want, "{text}");
                        let view = s.level_view();
                        let [full, centre, rigid] =
                            [Support::Full, Support::Center, Support::Rigid].map(|support| {
                                sturdy_in(&view, AT, Dir::Up, support) == Some(true)
                            });
                        let [up, down] = [Dir::Up, Dir::Down]
                            .map(|face| solid_side_in(&view, AT, face) == Some(true));
                        assert_eq!([full, centre, rigid, up, down], want, "{text} in a hook");
                    }
                });
            },
        );
    }
}
