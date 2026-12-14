//! `WrenchItem.useOn` on an `IWrenchable` Create block: sneaking, `onSneakWrenched` (its drops to
//! the player unless creative, the block gone without drops); else `onWrenched`, turned about the
//! axis of the face clicked, with Create's sounds. Any other block in `create:wrench_pickup`
//! (bars, rails, redstone parts...) is picked up the same way when sneaking
//! (`onItemUseOnOther`); a large wheel's frame cell hands its sneak wrench to the wheel it
//! holds (`WaterWheelStructuralBlock.onSneakWrenched`); the rest are left alone. A block a
//! subsystem wrenches its own way answers first (`Subsystem::wrench_used`: a copycat's
//! material, a pipe's glass, a whistle's size, a belt's casing, a funnel's mode, a cart
//! assembler's rail). What takes the click before the wrench's use is each block's own: a
//! crafter's edge and a deployer's mode (processing's
//! `right_click_block`), a bracket (decor's part), a redstone link (redstone's part).

use super::super::server::{ServerLevel, update_all};
use super::super::states;
use super::super::world::with_world;
use super::{give_back, sneaking};
use crate::platform::{
    ClientHost, HostBlockStates, HostSide, InteractionResult, ItemPart, ServerHost, UseOnEvent,
};
use create_engine::Block;
use create_engine::kinetics::Dir;
use std::collections::BTreeMap;

pub(super) struct Wrench;

#[crate::platform::sunrise_part]
impl ItemPart for Wrench {
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Server(host) => use_on(host, event),
            HostSide::Client(host) => predict(host, event),
        }
    }
}

/// The client's answer, as the server's will be: `IWrenchable`'s `SUCCESS` on a Create block,
/// for a player who may build.
fn predict(host: &mut dyn ClientHost, event: &UseOnEvent<'_>) -> Option<InteractionResult> {
    let player = host.player(event.player)?;
    if player.may_build(&*host) != Some(true) {
        return None;
    }
    let state = host
        .level(host.dimension())?
        .block_state(&*host, event.pos)?;
    let (block, _) = super::super::client_state(&*host, state)?;
    if !create_engine::wrench::wrenchable(block.name()) {
        return (sneaking(&*host, player) && pickup(&*host, state))
            .then_some(InteractionResult::Success);
    }
    Some(if block == Block::Nozzle && !sneaking(&*host, player) {
        InteractionResult::Fail
    } else {
        InteractionResult::Success
    })
}

fn use_on(host: &mut dyn ServerHost, event: &UseOnEvent<'_>) -> Option<InteractionResult> {
    let player = host.player(event.player)?;
    // `if (player == null || !player.mayBuild()) return super.useOn(context)`.
    if player.may_build(&*host) != Some(true) {
        return None;
    }
    let dimension = player.dimension(&*host)?.to_string();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let pos = event.pos;
    let id = lv.block(pos);
    let block = (id != 0)
        .then(|| with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten())
        .flatten()
        .filter(|b| create_engine::wrench::wrenchable(b.name()));
    let back = sneaking(&*lv.host, player);
    let Some(block) = block else {
        // `onItemUseOnOther`: any block in `create:wrench_pickup`, sneaking.
        let state = lv.block_state(pos)?;
        if !back || !pickup(&*lv.host, state) {
            return None;
        }
        remove(&mut lv, player, pos, event.stack);
        return Some(InteractionResult::Success);
    };
    let clicked = Dir::from_offset(event.face)?;
    for s in super::super::SUBSYSTEMS {
        if s.wrench_used(&mut lv, player, pos, block, clicked, event.hit.point, back) {
            return Some(InteractionResult::Success);
        }
    }
    if back {
        // `IWrenchable.onSneakWrenched` on the block clicked: a large wheel's frame cell takes
        // the wheel it holds (`WaterWheelStructuralBlock.onSneakWrenched`), the frame going
        // through its own shape updates.
        let target = with_world(|w| w.sneak_wrenched(lv.dim, pos, id)).unwrap_or(pos);
        remove(&mut lv, player, target, event.stack);
        return Some(InteractionResult::Success);
    }
    // `NozzleBlock.onWrenched`: FAIL (it is only picked up).
    if block == Block::Nozzle {
        return Some(InteractionResult::Fail);
    }
    // `LargeWaterWheelBlock.onWrenched` and `WaterWheelStructuralBlock.onWrenched`: PASS.
    if !create_engine::wrench::turns(block.name()) {
        return Some(InteractionResult::Pass);
    }
    if let Some(next) = turned(&lv, pos, clicked) {
        // IWrenchable.updateAfterWrenched fits the rotated state before switching it.
        let Ok(next) = lv
            .level
            .update_from_neighbour_shapes(&mut *lv.host, pos, next)
        else {
            return Some(InteractionResult::Pass);
        };
        if !switch_state(&mut lv, pos, next) {
            return Some(InteractionResult::Pass);
        }
        rotate_sound(&mut lv, pos);
        if matches!(block, Block::RedstoneContact | Block::ElevatorContact) {
            crate::glue::contraptions::contact_wrenched(&mut lv, pos);
        }
    }
    Some(InteractionResult::Success)
}

/// `KineticBlockEntity.switchToBlockState`, shared by block interactions and wrench overrides.
/// The engine detaches the block's kinetics before the write, as Java does: the block-changed
/// hook would otherwise see the new state. False when the world refused the write.
#[must_use]
pub(crate) fn switch_state(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    next: crate::platform::BlockState,
) -> bool {
    if lv.block_state(pos) == Some(next) {
        return true;
    }
    if let Some(id) = states::id(next) {
        with_world(|w| w.switching_block_state(lv.dim, pos, id));
    }
    lv.set_state(pos, next, update_all())
}

/// Switch one property through `KineticBlockEntity.switchToBlockState`. False when the block
/// has no such property or value, or the world refused the write.
#[must_use]
pub(crate) fn switch_property(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    key: &str,
    value: &str,
) -> bool {
    let Some(state) = lv.block_state(pos) else {
        return false;
    };
    let Ok(next) = state.with(&lv.host.block_states(), key, value) else {
        return false;
    };
    switch_state(lv, pos, next)
}

/// `IWrenchable.playRotateSound`: `WRENCH_ROTATE` (the wooden trapdoor's close at .25 and 1.25
/// times) at a pitch of `nextFloat() + .5`.
pub(crate) fn rotate_sound(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let pitch = random(lv) + 0.5;
    sound(lv, "create:wrench_rotate", pos, 0.25, 1.25 * pitch);
}

/// Whether `state` is in `create:wrench_pickup` (`WrenchItem.canWrenchPickup`).
fn pickup(host: &dyn crate::platform::Host, state: crate::platform::BlockState) -> bool {
    crate::glue::block_in_tag(host.tags(), state.block(), "create:wrench_pickup") == Some(true)
}

/// `onSneakWrenched` and `onItemUseOnOther`: `Block.getDrops` with the wrench, back into the
/// inventory outside creative, `destroyBlock(pos, false)`, then `WRENCH_REMOVE` (an item pickup
/// and a netherite block's hit, each at .25 and .75 times) at a pitch of `nextFloat() * .5 + .5`.
fn remove(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    pos: [i32; 3],
    wrench: &crate::platform::ItemStack,
) {
    if !super::creative(&*lv.host, player) {
        let drops = lv
            .level
            .block_drops(&mut *lv.host, pos, Some(wrench), Some(player.entity()))
            .ok()
            .flatten()
            .unwrap_or_default();
        for d in drops {
            give_back(lv.host, player, d);
        }
    }
    lv.destroy_block(pos, false);
    let pitch = random(lv) * 0.5 + 0.5;
    for name in ["create:wrench_remove", "create:wrench_remove_compounded_1"] {
        sound(lv, name, pos, 0.25, 0.75 * pitch);
    }
}

/// `Create.RANDOM.nextFloat()`, from the level's random.
fn random(lv: &mut ServerLevel<'_>) -> f32 {
    lv.level
        .with_random(&mut *lv.host, |r| r.next_float())
        .unwrap_or(0.5)
}

fn sound(lv: &mut ServerLevel<'_>, name: &str, pos: [i32; 3], volume: f32, pitch: f32) {
    let at = pos.map(|v| f64::from(v) + 0.5);
    lv.level.play_sound(
        &mut *lv.host,
        name,
        at,
        crate::platform::SoundSource::Blocks,
        volume,
        pitch,
        None,
    );
}

/// `IWrenchable.getRotatedBlockState`: the state at `pos` turned about the clicked face's axis,
/// or None when it doesn't turn.
fn turned(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    clicked: Dir,
) -> Option<crate::platform::BlockState> {
    let state = lv.block_state(pos)?;
    let text = lv.host.block_state_string(state)?;
    let (name, own) = states::split(&text);
    if let Some(next) = name
        .strip_prefix("create:")
        .and_then(create_engine::wrench::next_bogey)
    {
        let next = lv.host.block_state_id(&format!("create:{next}"))?;
        return super::super::trains::with_props(&*lv.host, next, &own);
    }
    let props: BTreeMap<String, String> = own
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let facts = lv.host.block_states();
    // A `facing` that never points up is a horizontal one (HORIZONTAL_FACING).
    let horizontal = props.contains_key("facing") && state.with(&facts, "facing", "up").is_err();
    let turned = if name == "create:mechanical_pump" {
        // `PumpBlock.getRotatedBlockState`: a pump turns around, whichever face is clicked.
        create_engine::wrench::reversed(&props)
    } else {
        create_engine::wrench::rotated(&props, horizontal, clicked)
    };
    if turned == props {
        return None;
    }
    let mut next = state;
    for (k, v) in &turned {
        next = next.with(&facts, k, v).ok()?;
    }
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    #[test]
    fn a_wrenched_bogey_changes_size_and_keeps_its_axis() {
        const BOGEYS: [[&str; 2]; 4] = [
            [
                "create:small_bogey[axis=x,waterlogged=false]",
                "create:large_bogey[axis=x,waterlogged=false]",
            ],
            [
                "create:small_bogey[axis=x,waterlogged=true]",
                "create:large_bogey[axis=x,waterlogged=true]",
            ],
            [
                "create:small_bogey[axis=z,waterlogged=false]",
                "create:large_bogey[axis=z,waterlogged=false]",
            ],
            [
                "create:small_bogey[axis=z,waterlogged=true]",
                "create:large_bogey[axis=z,waterlogged=true]",
            ],
        ];
        isolated_assembly(
            "glue::items::wrench::tests::a_wrenched_bogey_changes_size_and_keeps_its_axis",
            || {
                let extra: Vec<_> = (0..4)
                    .flat_map(|i| BOGEYS[i].map(|b| (b, i as u16)))
                    .collect();
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
                with_test_world(world, || {
                    for (from, to) in BOGEYS.into_iter().flat_map(|[s, l]| [(s, l), (l, s)]) {
                        s.place([0, 64, 0], from);
                        for clicked in Dir::ALL {
                            let lv = s.level();
                            let next = turned(&lv, [0, 64, 0], clicked).unwrap();
                            assert_eq!(lv.host.block_state_string(next).as_deref(), Some(to));
                        }
                    }
                });
            },
        );
    }
}
