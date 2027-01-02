//! Create's metal ladders (`MetalLadderBlock`): one hangs from a ladder of the same facing above
//! it where it has no wall behind (`canSurvive`), drops when neither holds it (`updateShape`, on
//! any neighbour's change), and a metal ladder item clicked on one extends the column up or
//! down as the player looks (`PlacementHelper`, within `placementAssistRange`, 4 more with an
//! extendo grip in hand).

use super::super::server::ServerLevel;
use super::super::states;
use super::{add, block_of, dir_named, prop, with_props};
use crate::glue::faces::{self, Support};
use crate::platform::{
    BlockClick, BlockState, CanSurviveEvent, CellVisibility, ClientHost, HostBlockStates as _,
    InteractionResult, LevelHost, PlayerRef, Registrar, SectionCell, SectionVisibility,
    SectionVisibilityInput, UseItemOnEvent,
};
use create_engine::kinetics::Dir;
use create_engine::{Block, ladder};
use std::sync::atomic::{AtomicBool, Ordering};

/// Create's metal ladders.
const LADDERS: [Block; 3] = [
    Block::AndesiteLadder,
    Block::BrassLadder,
    Block::CopperLadder,
];

/// Whether the level the client just made has yet to have its sections asked again.
static UNASKED: AtomicBool = AtomicBool::new(false);

/// The client made a level: its sections are asked again on the next client tick.
pub(crate) fn level_loaded() {
    UNASKED.store(true, Ordering::Relaxed);
}

/// Works around Sunrise 814d486 not asking `section_visibility` on first meshes, only once
/// `refresh_render_visibility` has run: each new client level calls it once. Remove when
/// Sunrise asks on every mesh.
pub(crate) fn client_tick(host: &mut dyn ClientHost) {
    if UNASKED.swap(false, Ordering::Relaxed) {
        host.refresh_render_visibility();
    }
}

/// `MetalLadderBlock.skipRendering`'s horizontal sides for every metal ladder in a section about
/// to mesh: a side beside a block that doesn't block motion goes (`create_engine::ladder`).
pub(crate) fn section_visibility(
    host: &dyn ClientHost,
    input: &SectionVisibilityInput,
) -> Option<SectionVisibility> {
    let keys = LADDERS.map(states::key);
    let states = host.block_states();
    let excepted = ladder::NOT_BLOCKING_MOTION.map(|name| host.block_key(name));
    let blocks = |local: [i32; 3]| match input.cell(local) {
        Ok(SectionCell::State(s)) => states
            .is_solid(s)
            .map(|solid| ladder::blocks_motion(solid, excepted.contains(&Some(s.block())))),
        _ => None,
    };
    let mut cells = Vec::new();
    for y in 0..16 {
        for z in 0..16 {
            for x in 0..16 {
                let Ok(SectionCell::State(s)) = input.cell([x, y, z]) else {
                    continue;
                };
                if !keys.contains(&s.block()) {
                    continue;
                }
                let faces = ladder::kept_faces([
                    blocks([x, y, z - 1]),
                    blocks([x, y, z + 1]),
                    blocks([x - 1, y, z]),
                    blocks([x + 1, y, z]),
                ]);
                if faces != ladder::ALL_FACES {
                    cells.push(CellVisibility::new(
                        [x as u8, y as u8, z as u8],
                        true,
                        true,
                        faces,
                    ));
                }
            }
        }
    }
    if cells.is_empty() {
        return None;
    }
    SectionVisibility::keep(cells).ok()
}

pub(super) fn register(r: &mut dyn Registrar) {
    for block in LADDERS {
        states::block_part(r, block, Ladder);
    }
}

/// Whether engine state `id` is a metal ladder.
pub(super) fn is_ladder(id: u32) -> bool {
    block_of(id).is_some_and(|(b, _)| LADDERS.contains(&b))
}

/// `facing=` of a state's text.
fn facing_in(text: &str) -> Option<Dir> {
    let (_, props) = states::split(text);
    props
        .iter()
        .find(|(k, _)| *k == "facing")
        .and_then(|(_, v)| dir_named(v))
}

/// Whether something holds the metal ladder `state` at `pos`.
fn held(level: &dyn LevelHost, state: BlockState, pos: [i32; 3]) -> Option<bool> {
    let facing = facing_in(&level.state_string(state)?)?;
    let above = level.block_state(add(pos, Dir::Up))?;
    let up = level.state_string(above)?;
    if above.block() == state.block() && facing_in(&up) == Some(facing) {
        return Some(true);
    }
    faces::sturdy_in(level, add(pos, facing.opposite()), facing, Support::Full)
}

struct Ladder;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for Ladder {
    /// `MetalLadderBlock.canSurvive`: a sturdy wall behind, or the same ladder facing the
    /// same way above.
    fn can_survive(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut CanSurviveEvent,
    ) -> Option<bool> {
        let (level, _) = states::level_view(level);
        held(level, event.state, [event.pos.x, event.pos.y, event.pos.z])
    }

    /// `MetalLadderBlock.useItemOn`: the placement helper, not sneaking.
    fn use_item_on(
        &self,
        host: crate::platform::HostSide,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let crate::platform::HostSide::Server(host) = host else {
            return None;
        };
        use_ladder(host, event.state, event.click)
    }
}

/// `MetalLadderBlock.useItemOn` on the server.
pub(super) fn use_ladder(
    host: &mut dyn crate::platform::ServerHost,
    state: crate::platform::BlockState,
    click: &crate::platform::BlockClick<'_>,
) -> Option<InteractionResult> {
    let stack = click.stack?;
    let player = crate::glue::clicker(&*host, click)?;
    if super::sneaking(&*host, player) || player.may_build(&*host) != Some(true) {
        return None;
    }
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let held = lv.host.item_block(stack.item())?;
    let base = lv.host.block_state_default(held)?;
    if !states::id(base).is_some_and(is_ladder) {
        return None;
    }
    extend(&mut lv, player, click, state, base)
}

/// Whether the ladder `state` holds at `pos`: a sturdy wall behind (`LadderBlock.canSurvive`), or
/// the same ladder facing the same way above.
fn holds(lv: &ServerLevel<'_>, pos: [i32; 3], state: BlockState, facing: Dir) -> bool {
    let behind = add(pos, facing.opposite());
    let wall = faces::sturdy(lv.level, &*lv.host, behind, facing, Support::Full);
    let above = [pos[0], pos[1] + 1, pos[2]];
    wall || lv.block_state(above).is_some_and(|up| {
        up.block() == state.block()
            && prop(&*lv.host, up, "facing").and_then(|f| dir_named(&f)) == Some(facing)
    })
}

/// `MetalLadderBlock.PlacementHelper.getOffset` and `placeInWorld`: past the ladders above (the
/// player looking up) or below the clicked one, the held ladder with the clicked one's facing.
fn extend(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    click: &BlockClick<'_>,
    state: BlockState,
    base: BlockState,
) -> Option<InteractionResult> {
    let (at, facing) = target(lv, player, click.pos, state)?;
    let facing = [("facing", super::super::kinetics::dir_name(facing))];
    let next = with_props(&*lv.host, base, &facing)?;
    let place_in_world = crate::glue::interaction::helpers::place_in_world;
    Some(place_in_world(lv, player, click, at, next))
}

/// `MetalLadderBlock.PlacementHelper.getOffset`: where a ladder goes past the line from the
/// clicked one at `pos` (`state`), and its facing.
fn target(
    lv: &ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    state: BlockState,
) -> Option<([i32; 3], Dir)> {
    let pitch = player.entity().rotation(&*lv.host).map_or(0.0, |r| r[1]);
    let dir = if pitch < 0.0 { Dir::Up } else { Dir::Down };
    let range = crate::glue::interaction::helpers::assist_range(lv, player);
    // `attachedLadders`: any ladder (`LadderBlock`) in a line from the clicked one.
    let mut ladders = 0;
    let mut at = add(pos, dir);
    while lv.block_state(at).is_some_and(|s| {
        is_ladder(lv.block(at)) || lv.state_name(s).as_deref() == Some("minecraft:ladder")
    }) {
        ladders += 1;
        at = add(at, dir);
    }
    if ladders >= range {
        return None;
    }
    let facing = prop(&*lv.host, state, "facing").and_then(|f| dir_named(&f))?;
    // `state.canSurvive(world, newPos)`: the clicked ladder's rule at the new place.
    if !holds(lv, at, state, facing) || !lv.free(at) {
        return None;
    }
    Some((at, facing))
}

/// The ladder helper's target for the indicator: a metal ladder item on a metal ladder
/// (`matchesItem`: the held block is one, `matchesState`: the clicked one is).
pub(crate) fn helper_target(
    lv: &ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    item: crate::platform::ItemKey,
) -> Option<crate::glue::interaction::HelperTarget> {
    let held = lv.host.item_block(item)?;
    let base = lv.host.block_state_default(held)?;
    if !states::id(base).is_some_and(is_ladder) || !is_ladder(lv.block(pos)) {
        return None;
    }
    let state = lv.block_state(pos)?;
    target(lv, player, pos, state).map(|(at, facing)| {
        let facing = create_engine::copycat::dir_name(facing).to_owned();
        (at, vec![("facing", facing)])
    })
}

/// A ladder whose neighbour changed drops when nothing holds it (`updateShape`).
pub(super) fn check(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    if !is_ladder(lv.block(pos)) {
        return;
    }
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let Some(facing) = prop(&*lv.host, state, "facing").and_then(|f| dir_named(&f)) else {
        return;
    };
    if !holds(lv, pos, state, facing) {
        lv.destroy_block(pos, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    #[test]
    fn a_ladder_hangs_on_a_sturdy_wall_or_the_ladder_above() {
        isolated_assembly(
            "glue::decor::ladders::tests::a_ladder_hangs_on_a_sturdy_wall_or_the_ladder_above",
            || {
                const LADDER: &str = "create:copper_ladder[facing=east,waterlogged=false]";
                const TURNED: &str = "create:copper_ladder[facing=north,waterlogged=false]";
                const PIPE: &str = "create:fluid_pipe";
                const CASING: &str = "create:brass_casing";
                let extra = [(LADDER, 0), (TURNED, 1), (PIPE, 0), (CASING, 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| ());
                let pipe = s.state(PIPE);
                s.outlines.insert(pipe, [0.25, 0.25, 0.0, 0.75, 0.75, 1.0]);
                with_test_world(world, || {
                    let ladder = s.state(LADDER);
                    for (above, wall, holds) in [
                        ("minecraft:air", CASING, true),
                        ("minecraft:air", PIPE, false),
                        ("minecraft:air", "minecraft:air", false),
                        (LADDER, "minecraft:air", true),
                        (TURNED, PIPE, false),
                    ] {
                        s.place([0, 65, 0], above);
                        s.place([-1, 64, 0], wall);
                        let held = held(&s.level_view(), ladder, [0, 64, 0]);
                        assert_eq!(held, Some(holds), "{wall} under {above}");
                    }
                });
            },
        );
    }
}
