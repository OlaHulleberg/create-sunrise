//! Riding a chain conveyor with a wrench (`ChainConveyorRidingHandler`,
//! `ServerChainConveyorHandler`, `PlayerSkyhookRenderer`, `ServerSpeedProvider`; the rules are
//! `create_engine::chain_riding`). A use on a chain point with a wrench in either hand gets on;
//! the rider's client pulls itself along and tells its server every ten ticks, and gets off when
//! it sneaks, lets go of the wrench, or falls too far behind. The server keeps who hangs and
//! tells every client, which draws them hanging by one arm.

use super::super::net;
use super::super::server::ServerLevel;
use super::frog_target::{self, Point};
use super::{CHAINS, block_of};
use crate::glue::names::Named as _;
use crate::platform::{
    ArmPose, ArmPoseTransformEvent, ClientHost, CustomArmPose, Dist, Flow, GetArmPoseEvent, Hand,
    HumanoidPart, HumanoidRenderState, HumanoidSetupAnimEvent, InteractionKey,
    InteractionKeyMappingTriggeredEvent, PartPose, PlayerRef, Registrar, ServerHost, SoundPlay,
    Tag, Text,
};
use create_engine::chain_riding::{self as rules, Hanging, Rider, Riding, Step, View};
use create_engine::server_speed::{ServerSpeed, SpeedBeat};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Client to server: the conveyor ridden and whether the ride ended
/// (`ServerboundChainConveyorRidingPacket`); server to client: the hanging players' entity ids
/// (`ClientboundChainConveyorRidingPacket`).
pub(super) const CHANNEL: &str = "create:chain_riding";
/// Client to server: a sneaking wrench takes a chain off (`ChainConveyorConnectionPacket` with
/// `connect` false): the conveyor and the chain's offset to the other.
pub(super) const UNHOOK: &str = "create:chain_unhook";
/// Server to client: the ride is refused, as the server would kick the rider for floating.
pub(super) const REFUSED: &str = "create:chain_riding_refused";
/// Server to client, on joining: whether the server is a dedicated one.
pub(super) const SERVER_KIND: &str = "create:chain_riding_server";
/// Server to client: the server's tick beat (`ServerSpeedProvider.Packet`).
pub(super) const BEAT: &str = "create:server_speed";

/// The item tag `create:chain_rideable` (`#c:tools/wrench`).
const RIDEABLE: &str = "create:wrench";

/// `maxRange` of the riding packet: twice `maxChainConveyorLength` (Create's default 32).
const MAX_RANGE: f64 = 64.0;

/// The hanging arm's pose, so the item it holds is drawn in its hand.
static HANGING_ARM: OnceLock<CustomArmPose> = OnceLock::new();

thread_local! {
    static SERVER: RefCell<Server> = RefCell::new(Server::default());
    static CLIENT: RefCell<Client> = RefCell::new(Client::default());
}

#[derive(Default)]
struct Server {
    hanging: Hanging,
    beat: SpeedBeat,
}

#[derive(Default)]
struct Client {
    riding: Option<Riding>,
    speed: ServerSpeed,
    ticks: u64,
    paused: bool,
    dedicated: bool,
    /// The hanging players by entity id, and whether each hangs by its left arm once drawn.
    hanging: HashMap<u32, Option<bool>>,
}

pub(crate) fn register(r: &mut dyn Registrar) {
    let _ = HANGING_ARM.set(r.register_arm_pose("create:chain_hanging", false, false));
}

pub(super) fn reset_server() {
    SERVER.with_borrow_mut(|s| *s = Server::default());
}

pub(super) fn reset_client() {
    CLIENT.with_borrow_mut(|c| *c = Client::default());
}

fn holds_rideable(host: &dyn crate::platform::Host, player: PlayerRef) -> bool {
    [Hand::Main, Hand::Off].into_iter().any(|h| {
        super::super::items::held(host, player, h).is_some_and(|s| s.item().name(host) == RIDEABLE)
    })
}

/// `afterSetupAnim`'s arm: the main arm, or the other one when the main hand holds no
/// rideable item.
fn hangs_left(host: &dyn ClientHost, humanoid: &HumanoidRenderState<'_>) -> bool {
    let rideable = humanoid
        .main_hand
        .is_some_and(|s| s.item().name(host) == RIDEABLE);
    humanoid.main_arm_left ^ !rideable
}

fn sneaking(host: &dyn ClientHost, player: PlayerRef) -> bool {
    player.entity().is_shift_key_down(host).unwrap_or(false)
}

/// A chain conveyor as the client has it: its speed, direction and chains.
fn view(host: &dyn ClientHost, pos: [i32; 3]) -> Option<View> {
    let level = host.local_player()?.level(host)?;
    let state = level.block_state(host, pos)?;
    if super::super::client_state(host, state)?.0 != create_engine::Block::ChainConveyor {
        return None;
    }
    let data = host.block_entity(level, pos)?.data(host)?;
    let speed = super::super::kinetics::speeds_of(&data)[0];
    let (reversed, connections) = match data.get(&CHAINS.into()) {
        Some(Tag::IntArray(v)) => match v.split_first() {
            Some((&rev, rest)) => (
                rev != 0,
                rest.as_chunks::<3>()
                    .0
                    .iter()
                    .map(|k| [k[0], k[1], k[2]])
                    .collect(),
            ),
            None => (false, Vec::new()),
        },
        _ => (false, Vec::new()),
    };
    Some(View {
        speed,
        reversed: create_engine::chain_conveyor::reversed(speed, reversed),
        connections,
    })
}

fn send(host: &mut dyn ClientHost, conveyor: [i32; 3], stop: bool) {
    let mut m = Vec::with_capacity(13);
    for v in conveyor {
        m.extend(v.to_le_bytes());
    }
    m.push(u8::from(stop));
    net::send_to_server(host, CHANNEL, &m);
}

fn chain_hit(host: &dyn ClientHost, pitch: f32, volume: f32) {
    let sound = SoundPlay::ui("minecraft:block.chain.hit")
        .with_pitch(pitch)
        .with_volume(volume);
    let _ = host.play_local_sound(&sound, 0);
}

/// `embark` on the point under the crosshair.
fn embark(host: &mut dyn ClientHost, point: Point) {
    let speed = view(host, point.conveyor).map(|v| v.speed);
    CLIENT.with_borrow_mut(|c| {
        c.riding = Some(Riding::embark(
            point.conveyor,
            point.chain_pos,
            point.connection,
            speed,
        ));
    });
    let key = host
        .vanilla_key_mapping("key.sneak")
        .and_then(|k| k.translated_key_message(host));
    if let Ok(key) = key {
        let _ = host.set_overlay_message(Text::translate("mount.onboard", vec![key]), false);
    }
    chain_hit(host, 1.0, 0.5);
}

/// A ride the server would kick the rider for.
fn refused(host: &mut dyn ClientHost) {
    let _ = host.set_overlay_message(
        Text::literal("Chain riding needs flight on a dedicated server"),
        false,
    );
    chain_hit(host, 0.75, 0.35);
}

/// `stopRiding`.
fn stop(host: &mut dyn ClientHost) {
    if let Some(r) = CLIENT.with_borrow_mut(|c| c.riding.take()) {
        send(host, r.conveyor, true);
    }
    chain_hit(host, 0.75, 0.35);
}

/// `ChainConveyorInteractionHandler.onUse`: a chain point under the crosshair with a wrench in
/// either hand gets on, or with sneaking takes the chain off; with a frogport in the main hand,
/// it is chosen for the frogport.
pub(super) fn interaction_key(
    host: &mut dyn ClientHost,
    event: &mut InteractionKeyMappingTriggeredEvent,
) -> Flow {
    if event.key != InteractionKey::Use {
        return Flow::Continue;
    }
    let Some(point) = frog_target::hovered() else {
        return Flow::Continue;
    };
    let Some(player) = host.local_player() else {
        return Flow::Continue;
    };
    if holds_rideable(host, player) {
        if !sneaking(host, player) {
            let dedicated = CLIENT.with_borrow(|c| c.dedicated);
            if rules::may_ride(dedicated, player.may_fly(&*host) == Some(true)) {
                embark(host, point);
            } else {
                refused(host);
            }
        } else if let Some(k) = point.connection {
            let mut m = Vec::with_capacity(24);
            for v in point.conveyor.into_iter().chain(k) {
                m.extend(v.to_le_bytes());
            }
            net::send_to_server(host, UNHOOK, &m);
        }
        return Flow::Cancel;
    }
    if frog_target::use_on_chain(host) {
        return Flow::Cancel;
    }
    Flow::Continue
}

/// `ChainConveyorRidingHandler.clientTick` and `ServerSpeedProvider.clientTick`.
pub(super) fn client_tick(host: &mut dyn ClientHost) {
    let paused = host.is_paused();
    CLIENT.with_borrow_mut(|c| {
        c.paused = paused;
        if !paused {
            c.speed.tick();
            c.ticks += 1;
        }
    });
    let Some(mut riding) = CLIENT.with_borrow(|c| c.riding) else {
        return;
    };
    if paused {
        return;
    }
    let Some(player) = host.local_player() else {
        return;
    };
    if !holds_rideable(host, player) || sneaking(host, player) {
        stop(host);
        return;
    }
    let entity = player.entity();
    let (Some(position), Some(bounds), Some([yaw, pitch]), Some(velocity)) = (
        entity.position(&*host),
        entity.bounding_box(&*host),
        entity.rotation(&*host),
        entity.delta_movement(&*host),
    ) else {
        return;
    };
    let scale = host
        .living(entity)
        .and_then(|l| l.attribute_value(&*host, "minecraft:scale"))
        .unwrap_or(1.0) as f32;
    // `getLookAngle` (`calculateViewVector`).
    let (yaw, pitch) = (f64::from(yaw).to_radians(), f64::from(pitch).to_radians());
    let look = [
        -yaw.sin() * pitch.cos(),
        -pitch.sin(),
        yaw.cos() * pitch.cos(),
    ];
    let rider = Rider {
        position,
        height: bounds[1][1] - bounds[0][1],
        scale,
        look,
        velocity,
    };
    let speed = CLIENT.with_borrow_mut(|c| c.speed.get());
    let step = {
        let h: &dyn ClientHost = host;
        riding.tick(&|p| view(h, p), speed, rider)
    };
    match step {
        Step::Stop => {
            CLIENT.with_borrow_mut(|c| c.riding = Some(riding));
            stop(host);
        }
        Step::Wait => CLIENT.with_borrow_mut(|c| c.riding = Some(riding)),
        Step::Pull(v) => {
            CLIENT.with_borrow_mut(|c| c.riding = Some(riding));
            let _ = entity.set_delta_movement(host, v);
            if CLIENT.with_borrow(|c| c.ticks).is_multiple_of(10) {
                send(host, riding.conveyor, false);
            }
        }
    }
}

/// The server's messages on [`CHANNEL`], [`REFUSED`] and [`BEAT`].
pub(super) fn server_message(host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    if channel == BEAT {
        CLIENT.with_borrow_mut(|c| c.speed.beat());
        return true;
    }
    if channel == SERVER_KIND {
        let dedicated = data.first().is_some_and(|b| *b != 0);
        CLIENT.with_borrow_mut(|c| c.dedicated = dedicated);
        return true;
    }
    if channel == REFUSED {
        if CLIENT.with_borrow_mut(|c| c.riding.take()).is_some() {
            refused(host);
        }
        return true;
    }
    if channel != CHANNEL {
        return false;
    }
    CLIENT.with_borrow_mut(|c| {
        let old = std::mem::take(&mut c.hanging);
        c.hanging = data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_le_bytes(*b))
            .map(|id| (id, old.get(&id).copied().flatten()))
            .collect();
    });
    true
}

/// Whether a player is drawn hanging: `setHangingPose` leaves a paused game's models alone.
fn hangs(entity: u32) -> bool {
    CLIENT.with_borrow(|c| !c.paused && c.hanging.contains_key(&entity))
}

/// `PlayerSkyhookRenderer.afterSetupAnim`'s arm, from the hands this draw holds; the hanging arm
/// drops by three texels before its item is placed.
pub(crate) fn humanoid_setup_anim(host: &dyn ClientHost, event: &mut HumanoidSetupAnimEvent<'_>) {
    if !hangs(event.entity_id) {
        return;
    }
    let left = hangs_left(host, event.humanoid);
    CLIENT.with_borrow_mut(|c| c.hanging.insert(event.entity_id, Some(left)));
    let arm = if left {
        HumanoidPart::LeftArm
    } else {
        HumanoidPart::RightArm
    };
    if let Some([[x, y, z], _]) = event.parts.get(arm) {
        event.parts.set_position(arm, [x, y - 3.0, z]);
    }
}

/// The hand a hanging player hangs by holds its wrench up.
pub(crate) fn get_arm_pose(host: &dyn ClientHost, event: &GetArmPoseEvent<'_>) -> Option<ArmPose> {
    let pose = *HANGING_ARM.get()?;
    if !hangs(event.entity_id) {
        return None;
    }
    let left = hangs_left(host, event.humanoid);
    let hand = if left == event.humanoid.main_arm_left {
        Hand::Main
    } else {
        Hand::Off
    };
    (event.hand == hand).then_some(ArmPose::Custom(pose))
}

/// `setHangingPose`'s hanging arm.
pub(crate) fn arm_pose_transform(event: &mut ArmPoseTransformEvent<'_>) {
    if HANGING_ARM.get() != Some(&event.pose) {
        return;
    }
    let angles = rules::hanging_arm(!event.right_arm);
    if event.right_arm {
        event.angles.right = angles;
    } else {
        event.angles.left = angles;
    }
}

/// `HumanoidModelMixin` at the return of `setupAnim` (`PlayerSkyhookRenderer.afterSetupAnim`):
/// a hanging player's body, arms and legs hang from its hand.
pub(crate) fn living_model_posed(event: &mut crate::platform::LivingModelPosedEvent<'_>) {
    let Some((left, time)) = CLIENT.with_borrow(|c| {
        let left = (*c.hanging.get(&event.entity.id)?)?;
        (!c.paused).then_some((left, c.ticks as f32 + event.entity.partial))
    }) else {
        return;
    };
    let model = &mut *event.model;
    let mut index = [0usize; 6];
    for (i, name) in rules::PARTS.iter().enumerate() {
        let Some(part) = model.part(name) else {
            return;
        };
        index[i] = part.index;
    }
    for &i in &index[1..] {
        model.reset_pose(i);
    }
    let mut poses = [[0.0f32; 9]; 6];
    for (k, &i) in index.iter().enumerate() {
        let Some(part) = model.part_at(i) else {
            return;
        };
        poses[k] = *part.local_pose;
    }
    let posed = rules::hanging_pose(left, time, poses);
    for (k, &i) in index.iter().enumerate() {
        let p = posed[k];
        let mut pose = PartPose::offset_and_rotation(p[0], p[1], p[2], p[3], p[4], p[5]);
        (pose.x_scale, pose.y_scale, pose.z_scale) = (p[6], p[7], p[8]);
        model.set_pose(i, pose);
    }
}

/// Tells a joining client whether the server is a dedicated one, so it refuses a ride before
/// pulling itself up.
pub(super) fn greet(host: &mut dyn ServerHost, player: PlayerRef) {
    let dedicated = host.dist() == Dist::DedicatedServer;
    net::send_to_player(host, player, SERVER_KIND, &[u8::from(dedicated)]);
}

/// `BlockEntityConfigurationPacket.handle`'s guards: a player who may build, with the block's
/// box within reach of its eyes and `max_range` more (`canInteractWithBlock`).
pub(super) fn configurable(
    host: &dyn crate::platform::Host,
    player: PlayerRef,
    pos: [i32; 3],
    max_range: f64,
) -> bool {
    if player.is_spectator(host) != Some(false) || player.may_build(host) != Some(true) {
        return false;
    }
    let entity = player.entity();
    let range = host
        .living(entity)
        .and_then(|l| l.attribute_value(host, "minecraft:block_interaction_range"))
        .unwrap_or(4.5)
        + max_range;
    let Some(eye) = entity.eye_position(host) else {
        return false;
    };
    let d: f64 = (0..3)
        .map(|i| {
            let lo = f64::from(pos[i]);
            let c = eye[i].clamp(lo, lo + 1.0);
            (eye[i] - c).powi(2)
        })
        .sum();
    d < range * range
}

/// `ServerboundChainConveyorRidingPacket` (`BlockEntityConfigurationPacket.handle`): from a
/// player who may build, within reach of a loaded chain conveyor; its fall is forgotten.
pub(super) fn client_message(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some((ints, rest)) = data.split_first_chunk::<12>() else {
        return;
    };
    let stop = rest.first().is_some_and(|b| *b != 0);
    let v = |i: usize| i32::from_le_bytes(ints[i * 4..i * 4 + 4].try_into().unwrap_or([0; 4]));
    let pos = [v(0), v(1), v(2)];
    if !configurable(&*host, player, pos, MAX_RANGE) {
        return;
    }
    let entity = player.entity();
    let Some(dimension) = player.dimension(&*host).map(|d| d.to_string()) else {
        return;
    };
    let Some(lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    if block_of(lv.block(pos)) != Some(create_engine::Block::ChainConveyor) {
        return;
    }
    if !stop
        && !rules::may_ride(
            host.dist() == Dist::DedicatedServer,
            player.may_fly(&*host) == Some(true),
        )
    {
        net::send_to_player(host, player, REFUSED, &[]);
        return;
    }
    let _ = entity.reset_fall_distance(host);
    let uuid = player.uuid();
    let changed = SERVER.with_borrow_mut(|s| {
        if stop {
            s.hanging.stop(uuid)
        } else {
            s.hanging.renew(uuid)
        }
    });
    if changed {
        sync(host);
    }
}

/// `ClientboundChainConveyorRidingPacket` to every player: who hangs.
fn sync(host: &mut dyn ServerHost) {
    let uuids: Vec<u128> = SERVER.with_borrow(|s| s.hanging.players().collect());
    let mut m = Vec::with_capacity(uuids.len() * 4);
    for u in uuids {
        if let Some(p) = host.player(u) {
            m.extend(p.entity().id().to_le_bytes());
        }
    }
    let players = host.players().server_players();
    net::send_to_players(host, &players, CHANNEL, &m);
}

/// `ServerChainConveyorHandler.tick` and `ServerSpeedProvider.serverTick`, after each server
/// tick.
pub(crate) fn server_tick(host: &mut dyn ServerHost) {
    let (changed, beat) = SERVER.with_borrow_mut(|s| (s.hanging.tick(), s.beat.tick()));
    if changed {
        sync(host);
    }
    if beat {
        let players = host.players().server_players();
        net::send_to_players(host, &players, BEAT, &[]);
    }
}
