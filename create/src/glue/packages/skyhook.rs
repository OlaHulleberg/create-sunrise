//! Players hanging from a chain conveyor, as everyone sees them (`PlayerSkyhookRenderer`,
//! `HumanoidModelMixin`): the client keeps the UUIDs the server lists
//! (`ClientboundChainConveyorRidingPacket`), and a listed player's body and every armour layer
//! are posed after vanilla's animation.

use create_engine::skyhook::{self, Parts, Pose};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use crate::platform::{
    ClientHost, FrameModelPoseEdit, HumanoidPart, HumanoidSetupAnimEvent, Identifier,
    LivingModelPosedEvent, PartPose,
};

/// The channel of `ClientboundChainConveyorRidingPacket`.
pub const CHANNEL: &str = "create:skyhook";

/// A hanging player's draw in progress: whose, which arm is main and the animation clock.
#[derive(Clone, Copy)]
struct Hanging {
    entity: u32,
    is_left_arm_main: bool,
    time: f32,
}

thread_local! {
    /// `PlayerSkyhookRenderer.hangingPlayers`.
    static PLAYERS: RefCell<HashSet<u128>> = RefCell::new(HashSet::new());
    /// Set by the last `humanoid_setup_anim`; `living_model_posed` reads it for the same entity.
    static DRAWING: Cell<Option<Hanging>> = const { Cell::new(None) };
}

/// `PlayerSkyhookRenderer.updatePlayerList`.
pub(super) fn server_message(channel: &str, data: &[u8]) -> bool {
    if channel != CHANNEL {
        return false;
    }
    if let Some(uuids) = skyhook::decode_hanging(data) {
        DRAWING.set(None);
        PLAYERS.with_borrow_mut(|p| {
            p.clear();
            p.extend(uuids);
        });
    }
    true
}

pub(super) fn reset() {
    DRAWING.set(None);
    PLAYERS.with_borrow_mut(HashSet::clear);
}

/// `HumanoidModelMixin.create$afterSetupAnim` and `PlayerSkyhookRenderer.afterSetupAnim`: whether
/// the entity hangs, and from which arm. Nothing hangs while the game is paused
/// (`setHangingPose`).
pub(super) fn humanoid_setup_anim(host: &dyn ClientHost, event: &HumanoidSetupAnimEvent<'_>) {
    if PLAYERS.with_borrow(HashSet::is_empty) {
        return;
    }
    let hangs = host
        .entity(event.entity_id)
        .and_then(|e| e.uuid(host))
        .is_some_and(|uuid| PLAYERS.with_borrow(|p| p.contains(&uuid)));
    let Some(game_time) = event.game_time.filter(|_| hangs && !host.is_paused()) else {
        DRAWING.set(None);
        return;
    };
    let rideable = event.humanoid.main_hand.is_some_and(|stack| {
        Identifier::parse("create:chain_rideable")
            .ok()
            .and_then(|id| host.tags().key(&id))
            .and_then(|tag| host.tags().is_in_tag(stack.item(), tag.typed()))
            == Some(true)
    });
    DRAWING.set(Some(Hanging {
        entity: event.entity_id,
        is_left_arm_main: event.humanoid.main_arm_left ^ !rideable,
        time: game_time as i32 as f32 + event.partial_tick,
    }));
}

/// `PlayerSkyhookRenderer.setHangingPose` on the body and on each armour model drawn for it.
pub(super) fn living_model_posed(event: &mut LivingModelPosedEvent<'_>) {
    let Some(hanging) = DRAWING.get().filter(|h| h.entity == event.entity.id) else {
        return;
    };
    let model: &mut dyn FrameModelPoseEdit = &mut *event.model;

    let index = |part: HumanoidPart| model.part(part.model_name()).map(|p| p.index);
    let (Some(head), Some(body), Some(left_arm), Some(right_arm), Some(left_leg), Some(right_leg)) = (
        index(HumanoidPart::Head),
        index(HumanoidPart::Body),
        index(HumanoidPart::LeftArm),
        index(HumanoidPart::RightArm),
        index(HumanoidPart::LeftLeg),
        index(HumanoidPart::RightLeg),
    ) else {
        return;
    };

    for part in [body, left_arm, right_arm, left_leg, right_leg] {
        model.reset_pose(part);
    }
    let read = |i: usize| model.part_at(i).map(|p| p.pose());
    let (Some(h), Some(b), Some(la), Some(ra), Some(ll), Some(rl)) = (
        read(head),
        read(body),
        read(left_arm),
        read(right_arm),
        read(left_leg),
        read(right_leg),
    ) else {
        return;
    };
    let engine = |p: &PartPose| Pose {
        pos: [p.x, p.y, p.z],
        rot: [p.x_rot, p.y_rot, p.z_rot],
    };
    let posed = skyhook::hanging_pose(
        hanging.time,
        hanging.is_left_arm_main,
        Parts {
            head: engine(&h),
            body: engine(&b),
            left_arm: engine(&la),
            right_arm: engine(&ra),
            left_leg: engine(&ll),
            right_leg: engine(&rl),
        },
    );
    for (i, mut part, pose) in [
        (head, h, posed.head),
        (body, b, posed.body),
        (left_arm, la, posed.left_arm),
        (right_arm, ra, posed.right_arm),
        (left_leg, ll, posed.left_leg),
        (right_leg, rl, posed.right_leg),
    ] {
        [part.x, part.y, part.z] = pose.pos;
        [part.x_rot, part.y_rot, part.z_rot] = pose.rot;
        model.set_pose(i, part);
    }
}
