//! Mechanical arms and weighted ejectors on the server: the points an arm works on and what they
//! hold (`ArmBlockEntity.tick`), the ejector's launches and landings (`EjectorBlockEntity.tick`),
//! their redstone, their saved data, and what clients draw (`create:arm`, `create:ejector`).
//!
//! An arm's points are chosen with the arm item (`ArmInteractionPointHandler`): the selection is
//! kept on the server and sent to the player's client, which outlines it while the arm is in
//! hand (and an arm's points while a wrench looks at it). Every point type of Create 6 works:
//! depots, ejectors and stations, belts, chutes, funnels, basins, millstones, crafters,
//! deployers, blaze burners, crushing wheels, packagers, saws facing up, campfires,
//! composters, jukeboxes (the arm dances while one plays) and respawn anchors. Stacks keep their
//! components through an arm or ejector (`items::key_of`), onto belts too.
//! The weighted ejector's target outline and arc are drawn as `EjectorTargetHandler` draws them.
//!
//! An arm clicked with goggles wears them; a dancing arm's body takes Create's rainbow (tinted
//! copies of its partials, made by `create-data prepare`). A charged ejector fires when a mob
//! stands on it (`block_step_on`, acted on at the level's tick) or a player
//! does (their client asks, `create:ejector_trigger`), throwing them along its arc. A thrown
//! player wearing an elytra looks up along the ejector and starts gliding there and on the
//! server (its client asks, `create:ejector_elytra`).

use super::super::server::ServerLevel;
use super::super::subsystem::Subsystem;
use super::super::unit_f32;
use super::super::world::with_world;
use super::super::{nearby, net};
use super::belt::{belt_segment, put_on_from_above};
use super::chute::{chute_accepts, chute_at, chute_is_empty, chute_stack, set_chute_stack};
use super::depot::depot_items;
use super::funnel::funnel_at;
use super::info_at;
use super::items::{self, face, random_angle, stack_limit, upright};
use super::names;
use crate::api::arms as addon;
use crate::glue::addon_calls::Role;
use crate::glue::clients::{ChosenWith, PerClient};
use crate::glue::config;
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::platform::HostBlockStates as _;
use crate::platform::{Compound, ItemStack, PlayerRef, ServerHost, Tag};
use create_engine::Block;
use create_engine::arm::{self, Kind, Point, Stack};
use create_engine::depot;
use create_engine::ejector;
use create_engine::kinetics::Dir;
use create_engine::pos::{checked_add, checked_sub};
use std::collections::HashMap;

/// Mechanical arms and weighted ejectors.
pub struct Arms;

/// What a moving structure carries for an ejector (`Subsystem::carry_out`).
const CARRIED_EJECTOR: &str = "EjectorLauncher";
const CARRIED_LID: &str = "EjectorLid";

/// How far open the plate of an ejector riding a structure is.
pub(super) fn carried_lid(data: &Compound) -> Option<f32> {
    match data.get(&CARRIED_LID.into()) {
        Some(Tag::Float(v)) => Some(crate::glue::finite_f32(f32::from_bits(*v)).clamp(0.0, 1.0)),
        _ => None,
    }
}
/// What a moving structure carries for a mechanical arm (`Subsystem::carry_out`).
pub(super) const CARRIED_ARM: &str = "Arm";

/// `ArmBlockEntity.read` and `EjectorBlockEntity.read`.
fn load_entity(dim: usize, pos: [i32; 3], block: create_engine::Block, tag: &Compound) {
    match block {
        Block::MechanicalArm => {
            let saved = match tag.get(&ARM_STATE.into()) {
                Some(Tag::Compound(c)) => arm_from_tag(c).map(|(was, mut a)| {
                    // `/clone` and structures keep the position it was saved at.
                    rebase(
                        &mut a,
                        was,
                        pos,
                        create_engine::contraption::Transform::NONE,
                    );
                    a
                }),
                _ => None,
            };
            let a = saved.unwrap_or_else(|| arm::Arm::new(false));
            with_world(|w| w.dims[dim].arms.read(pos, a));
        }
        Block::WeightedEjector => {
            let saved = match tag.get(&EJECTOR_STATE.into()) {
                Some(Tag::Compound(c)) => ejector_from_tag(c).map(|(_, e)| e),
                _ => None,
            };
            with_world(|w| w.read_ejector(dim, pos, saved.unwrap_or_default()));
        }
        _ => {}
    }
}

fn put_ejector(e: &ejector::Ejector, out: &mut Compound) {
    out.insert(
        CARRIED_EJECTOR.into(),
        Tag::IntArray(vec![e.launcher.h, e.launcher.v, i32::from(e.max_stack)]),
    );
    out.insert(CARRIED_LID.into(), Tag::Float(e.lid.value.to_bits()));
}

impl Subsystem for Arms {
    /// A weighted ejector's target and stack size (`EjectorBlockEntity.write`: `HorizontalDistance`,
    /// `VerticalDistance`, `MaxStackSize`) ride with it; the stacks in flight drop as it goes.
    fn carry_out(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        out: &mut Compound,
    ) {
        let dim = lv.dim;
        if block == create_engine::Block::MechanicalArm {
            // `ArmBlockEntity.write`: its points (from it), phase and held stack; only the stack is
            // taken, so it doesn't drop as the arm goes and an arm that stays gets it back.
            let a = with_world(|w| {
                let arm = w.dims[dim].arms.arms.get_mut(&pos)?;
                let a = arm.clone();
                arm.held = None;
                Some(a)
            })
            .flatten();
            if let Some(a) = a {
                out.insert(CARRIED_ARM.into(), Tag::Compound(arm_to_tag(pos, &a)));
            }
            return;
        }
        if block != create_engine::Block::WeightedEjector {
            return;
        }
        let e = with_world(|w| w.dims[dim].ejectors.get(&pos).cloned()).flatten();
        if let Some(e) = e {
            put_ejector(&e, out);
        }
    }

    fn carry_saved(
        &self,
        _host: &dyn crate::platform::Host,
        _state: crate::platform::BlockState,
        block: Block,
        own: &Compound,
        out: &mut Compound,
    ) {
        match block {
            Block::MechanicalArm => {
                if let Some(saved @ Tag::Compound(_)) = own.get(&ARM_STATE.into()) {
                    out.insert(CARRIED_ARM.into(), saved.clone());
                }
            }
            Block::WeightedEjector => {
                if let Some(Tag::Compound(c)) = own.get(&EJECTOR_STATE.into())
                    && let Some((_, e)) = ejector_from_tag(c)
                {
                    put_ejector(&e, out);
                }
            }
            _ => {}
        }
    }

    fn carry_in(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        data: &Compound,
        turn: create_engine::contraption::Transform,
    ) {
        if let (Some(Tag::Compound(c)), create_engine::Block::MechanicalArm) =
            (data.get(&CARRIED_ARM.into()), block)
        {
            // Its points turned with it about where it was (`ArmBlockEntity.transform`).
            // A point whose offset leaves the world's coordinates is dropped.
            if let Some((was, mut a)) = arm_from_tag(c) {
                rebase(&mut a, was, pos, turn);
                let dim = lv.dim;
                with_world(|w| w.dims[dim].arms.read(pos, a));
            }
            return;
        }
        let Some(Tag::IntArray(v)) = data.get(&CARRIED_EJECTOR.into()) else {
            return;
        };
        let (&[h, vertical, max], create_engine::Block::WeightedEjector) = (&v[..], block) else {
            return;
        };
        let e = ejector_of(h, vertical, max);
        let dim = lv.dim;
        with_world(|w| w.read_ejector(dim, pos, e));
    }

    /// The stack in the hand of an arm that could not go back, as a broken one drops it; Create
    /// loses it there.
    fn carry_drops(&self, lv: &ServerLevel<'_>, data: &Compound) -> Vec<ItemStack> {
        let Some(Tag::Compound(c)) = data.get(&CARRIED_ARM.into()) else {
            return Vec::new();
        };
        arm_from_tag(c)
            .and_then(|(_, a)| a.held)
            .and_then(|(item, n)| items::stack_of(&*lv.host, &item, u32::from(n)))
            .into_iter()
            .collect()
    }

    /// Everything kept for the closed world: what stood on ejectors, and those to turn.
    fn world_closed(&self) {
        STEPPED.with_borrow_mut(Vec::clear);
        EJECTOR_FACING.with_borrow_mut(Vec::clear);
    }

    /// The `arms` and `ejectors` an older version kept in the column.
    fn chunk_load(&self, lv: &mut ServerLevel<'_>, _chunk: [i32; 2], data: &Compound) {
        arms_from_nbt(lv.dim, data);
    }

    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut crate::glue::entity_data::Entities,
    ) {
        arms_to_nbt(lv.dim, chunk, out);
    }

    fn load_entity(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        tag: &Compound,
    ) {
        load_entity(lv.dim, pos, block, tag);
    }

    fn read_leaving(&self, dim: usize, pos: [i32; 3], block: create_engine::Block, tag: &Compound) {
        load_entity(dim, pos, block, tag);
    }

    fn saved_keys(&self, block: create_engine::Block) -> &'static [&'static str] {
        match block {
            Block::MechanicalArm => &[ARM_STATE],
            Block::WeightedEjector => &[EJECTOR_STATE],
            _ => &[],
        }
    }

    /// An arm's `MovementProgress`; an ejector's lid and its stacks' time in flight.
    fn steady(&self, block: create_engine::Block, fields: &mut Compound) {
        use crate::glue::entity_data::zero;
        match block {
            Block::MechanicalArm => zero(fields, [ARM_STATE, "v"], |i| i == 5),
            Block::WeightedEjector => zero(fields, [EJECTOR_STATE, "v"], |i| {
                i == 6 || i >= 9 && (i - 9).is_multiple_of(2)
            }),
            _ => {}
        }
    }

    fn speed_changed(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], _speed: f32) {
        wake_on_speed(lv.dim, pos);
    }

    fn drop_gone(&self, lv: &mut ServerLevel<'_>) -> bool {
        drop_gone(lv)
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        tick_arms(lv);
        entities_on_ejectors(lv);
        flush_ejectors(lv);
        tick_choices(lv);
    }

    fn right_click_block(
        &self,
        mut host: crate::platform::HostSide,
        event: &mut crate::platform::RightClickBlockEvent<'_>,
    ) -> crate::platform::Flow {
        if put_on_goggles(&mut host, event) {
            return crate::platform::Flow::Cancel;
        }
        let again = match &mut host {
            crate::platform::HostSide::Server(h) => crate::platform::HostSide::Server(&mut **h),
            crate::platform::HostSide::Client(h) => crate::platform::HostSide::Client(&mut **h),
        };
        match select_point(again, event) {
            crate::platform::Flow::Continue => select_ejector_target(host, event),
            cancel => cancel,
        }
    }

    fn entity_place(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::glue::subsystem::Placed,
    ) -> crate::platform::Flow {
        arm_placed(host, event);
        ejector_placed(host, event);
        crate::platform::Flow::Continue
    }

    /// `EjectorTriggerPacket`: a player's client stands on a charged ejector.
    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        if channel == super::client::EJECTOR_ELYTRA {
            // `EjectorElytraPacket.handle`: an ejector where the client says takes the player's
            // glider on the server too.
            let Some([x, y, z]) = ejector_trigger_pos(data) else {
                return true;
            };
            if let Some(dimension) = player.dimension(&*host).map(|d| d.to_string())
                && let Some(lv) = ServerLevel::new(host, &dimension)
                && matches!(info_at(&lv, [x, y, z]), Some((Block::WeightedEjector, _)))
                && let Some(living) = lv.host.living(player.entity())
            {
                living.start_gliding(&mut *lv.host);
            }
            return true;
        }
        if channel != super::client::EJECTOR_TRIGGER {
            return false;
        }
        let (Some([x, y, z]), Some(at)) =
            (ejector_trigger_pos(data), player.entity().position(&*host))
        else {
            return true;
        };
        let d2 = (at[0] - f64::from(x) - 0.5).powi(2)
            + (at[1] - f64::from(y) - 1.0).powi(2)
            + (at[2] - f64::from(z) - 0.5).powi(2);
        let dimension = player.dimension(&*host).map(|d| d.to_string());
        if let Some(dimension) = dimension
            && d2 < 4.0
            && let Some(mut lv) = ServerLevel::new(host, &dimension)
        {
            trigger_ejector(&mut lv, [x, y, z]);
        }
        true
    }

    fn show_columns(&self, lv: &mut ServerLevel<'_>, player: PlayerRef, columns: &nearby::Columns) {
        show_arms(lv, player, columns);
    }

    fn forget_columns(&self, columns: &nearby::Columns) {
        super::client::forget_arms(columns);
    }

    fn server_message(
        &self,
        host: &mut dyn crate::platform::ClientHost,
        channel: &str,
        data: &[u8],
    ) -> bool {
        if channel == POINTS {
            super::client::selection_message(data);
            return true;
        }
        if channel == EJECTOR_TARGET_CHANNEL {
            super::client::ejector_target_message(data);
            return true;
        }
        super::client::arms_message(host, channel, data)
    }

    fn prepare_render_buffers(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    ) {
        super::client::prepare_arm_points(host, event);
    }

    fn client_tick(&self, host: &mut dyn crate::platform::ClientHost) {
        super::client::tick_client_arms(host);
        super::client::tick_ejector_arc(host);
        super::client::trigger_from_local_player(host);
    }

    fn register(
        &self,
        r: &mut dyn crate::platform::Registrar,
        _cx: &crate::platform::RegistrationContext,
    ) {
        super::client::register_particles(r);
    }

    fn client_reset(&self) {
        super::client::reset_arms();
    }
}

/// The arm interaction point type of `block` (`ArmInteractionPointType.getPrimaryType`, in
/// Create's registry order). A saw is one only facing up and turning (`SawType`).
fn point_kind(
    block: Block,
    state: impl FnOnce() -> Option<crate::platform::BlockState>,
) -> Option<Kind> {
    if matches!(
        block,
        Block::Belt | Block::Depot | Block::Deployer | Block::MechanicalSaw | Block::BlazeBurner
    ) && super::super::states::aliased(state()?).is_some()
    {
        return None;
    }
    Some(match block {
        Block::Basin => Kind::Basin,
        Block::Belt => Kind::Belt,
        // `AllBlocks.BLAZE_BURNER`: not the lit burner.
        Block::BlazeBurner => Kind::BlazeBurner,
        Block::Chute | Block::SmartChute => Kind::Chute,
        Block::MechanicalCrafter => Kind::Crafter,
        Block::CrushingWheelController => Kind::CrushingWheels,
        Block::Deployer => Kind::Deployer,
        Block::Depot | Block::WeightedEjector | Block::TrackStation => Kind::Depot,
        Block::AndesiteFunnel
        | Block::BrassFunnel
        | Block::AndesiteBeltFunnel
        | Block::BrassBeltFunnel => Kind::Funnel,
        Block::Millstone => Kind::Millstone,
        Block::Packager | Block::Repackager => Kind::Packager,
        Block::MechanicalSaw => Kind::Saw,
        _ => return None,
    })
}

/// The vanilla blocks Create's arm works with, by id (`CampfireType`: any `CampfireBlock`,
/// `ComposterType`, `JukeboxType`, `RespawnAnchorType`).
pub fn vanilla_point_kind(name: &str) -> Option<Kind> {
    Some(match name {
        "minecraft:campfire" | "minecraft:soul_campfire" => Kind::Campfire,
        "minecraft:composter" => Kind::Composter,
        "minecraft:jukebox" => Kind::Jukebox,
        "minecraft:respawn_anchor" => Kind::RespawnAnchor,
        _ => return None,
    })
}

fn addon_kind((block, point): (&'static str, addon::InteractionPoint)) -> Kind {
    Kind::Addon {
        block,
        deposit_only: point.input.is_none(),
        top_face: point.top_face,
        offset: point
            .offset
            .and_then(create_engine::arm::Offset::from_local),
    }
}

/// `kind` of `point`, another mod's, aimed as the block's `state` has it
/// (`getInteractionPositionVector` by its `cachedState`).
fn aimed(
    kind: Kind,
    point: &addon::InteractionPoint,
    state: crate::platform::BlockState,
    properties: &[(&str, &str)],
) -> Kind {
    let (Some(by_state), Kind::Addon { block, .. }) = (point.offset_by_state, kind) else {
        return kind;
    };
    let at = Role::ArmPoint.call(block, "offset_by_state", || by_state(state, properties));
    with_aim(kind, at.and_then(create_engine::arm::Offset::from_local))
}

/// `kind` aimed at `aim`, if there is one.
fn with_aim(mut kind: Kind, aim: Option<create_engine::arm::Offset>) -> Kind {
    if let (Kind::Addon { offset, .. }, Some(aim)) = (&mut kind, aim) {
        *offset = Some(aim);
    }
    kind
}

/// Where `kind` aims, when its block's state says so ([`aimed`]).
fn aim_by_state(kind: Kind) -> Option<create_engine::arm::Offset> {
    let Kind::Addon { block, offset, .. } = kind else {
        return None;
    };
    addon::registered(block)?.1.offset_by_state?;
    offset
}

/// `kind` in a block turned with `dir`.
fn turned_kind(kind: Kind, dir: impl Fn(Dir) -> Dir) -> Kind {
    with_aim(kind, aim_by_state(kind).map(|aim| aim.turned(dir)))
}

fn external_kind(
    host: &dyn crate::platform::Host,
    state: crate::platform::BlockState,
) -> Option<Kind> {
    let text = host.block_state_string(state)?;
    let (block, properties) = super::super::states::split(&text);
    if let Some(entry) = addon::registered(block) {
        let can = Role::ArmPoint.call(block, "can_create", || {
            (entry.1.can_create)(state, &properties)
        });
        return (can == Some(true)).then(|| aimed(addon_kind(entry), &entry.1, state, &properties));
    }
    vanilla_point_kind(block)
}

/// The block at `pos` as an arm interaction point (`canCreatePoint`).
pub fn arm_point(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Point> {
    let Some((kind, info)) = info_at(lv, pos)
        .and_then(|(block, info)| Some((point_kind(block, || lv.block_state(pos))?, info)))
    else {
        let kind = external_kind(&*lv.host, lv.block_state(pos)?)?;
        return Some(Point {
            pos,
            kind,
            facing: None,
        });
    };
    if kind == Kind::Saw {
        let dim = lv.dim;
        let speed = with_world(|w| w.speed(dim, pos)).flatten().unwrap_or(0.0);
        if info.facing != Some(Dir::Up) || speed == 0.0 {
            return None;
        }
    }
    Some(Point {
        pos,
        kind,
        facing: info.facing,
    })
}

/// `ArmInteractionPoint.isInteractable`.
pub(crate) fn interactable(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> bool {
    use arm::World as _;
    arm_point(lv, pos).is_some_and(|mut p| ArmWorld { lv }.valid(&mut p))
}

/// [`interactable`] from what the client knows of the block.
pub(crate) fn client_interactable(host: &dyn crate::platform::ClientHost, pos: [i32; 3]) -> bool {
    let Some(level) = host.level(host.dimension()) else {
        return false;
    };
    let Some(state) = level.block_state(host, pos) else {
        return false;
    };
    let known = crate::glue::client_state(host, state)
        .and_then(|(block, info)| Some((point_kind(block, || Some(state))?, info)));
    let Some((kind, info)) = known else {
        return external_kind(host, state).is_some();
    };
    let is = |key: &str, value: &str| {
        let states = host.block_states();
        matches!(state.property(&states, key), Ok(Some(v)) if v == value)
    };
    match kind {
        Kind::Saw => {
            let [speed, _] = crate::glue::kinetics::shown_speeds(host, level, pos);
            info.facing == Some(Dir::Up) && speed != 0.0
        }
        Kind::Belt => {
            let tunnel = checked_add(pos, [0, 1, 0])
                .and_then(|above| crate::glue::client_state(host, level.block_state(host, above)?))
                .is_some_and(|(b, _)| matches!(b, Block::AndesiteTunnel | Block::BrassTunnel));
            !tunnel && !is("slope", "vertical") && !is("slope", "sideways")
        }
        Kind::Funnel => !is("extracting", "true") && !is("shape", "pushing"),
        _ => true,
    }
}

/// A property of the block at `pos` (`has_record`, `charge`).
fn property(lv: &ServerLevel<'_>, pos: [i32; 3], key: &str) -> Option<String> {
    let text = lv.host.block_state_string(lv.block_state(pos)?)?;
    let (_, props) = super::super::states::split(&text);
    props
        .into_iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.to_owned())
}

/// The first stack the container at `pos` would give through `side`, looked at only.
fn peek(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    side: crate::platform::Direction,
) -> Option<crate::platform::ItemStack> {
    let from = items::items_at(lv, pos, Some(side))?;
    let host = &mut *lv.host;
    (0..from.size(host)).find_map(|i| {
        let r = from.resource(host, i)?;
        let n = from.amount(host, i);
        (n > 0).then(|| r.to_stack(n)).flatten()
    })
}

/// `DeployerFakePlayer`'s stand-in for an arm's use of a vanilla block: the arm's own fake
/// player.
const ARM_FAKE: (u128, &str) = (0x9e2f_aded_cafe_4ec2_c314_dad1_29ae_9720, "Mechanical Arm");

/// The arm's fake player uses `stack` on the top of the block at `pos` (a campfire's
/// `placeFood`, a jukebox's record): what is left of the stack.
fn use_on_top(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    stack: crate::platform::ItemStack,
) -> Option<crate::platform::ItemStack> {
    let Some(fake) = lv.host.fake_player(lv.level, ARM_FAKE.0, ARM_FAKE.1) else {
        return Some(stack);
    };
    let eye = [
        f64::from(pos[0]) + 0.5,
        f64::from(pos[1]) + 1.7,
        f64::from(pos[2]) + 0.5,
    ];
    let setup = crate::platform::PlayerActionSetup::new(Some(stack.clone()), eye, 0.0, 90.0, false);
    let hit =
        crate::platform::BlockHit::new([eye[0], f64::from(pos[1]) + 1.0, eye[2]], [0, 1, 0], false);
    let action = crate::platform::PlayerAction::UseOn {
        hand: crate::platform::Hand::Main,
        pos,
        hit,
    };
    match fake.perform_action_scoped(&mut *lv.host, action, setup) {
        Ok(result) => result.held,
        Err(_) => Some(stack),
    }
}

/// Whether the depot at `pos` takes items: always, unless it is an ejector that is not charged
/// (`canAcceptItems`).
pub fn ejector_accepts(dim: usize, pos: [i32; 3]) -> bool {
    with_world(|w| {
        w.dims[dim]
            .ejectors
            .get(&pos)
            .is_none_or(|e| e.state == ejector::State::Charged)
    })
    .unwrap_or(true)
}

/// Whether a weighted ejector is at `pos`.
pub fn is_ejector(dim: usize, pos: [i32; 3]) -> bool {
    with_world(|w| w.dims[dim].ejectors.contains_key(&pos)) == Some(true)
}

/// A block entity's slot, as (item, count).
fn slot_at(lv: &ServerLevel<'_>, pos: [i32; 3], slot: usize) -> Option<Stack> {
    let s = items::slot(lv, pos, slot as u32)?;
    Some((items::key_of(&*lv.host, &s), s.count().min(255) as u8))
}

/// Takes up to `amount` from a block entity's slot (or only looks, `simulate`).
fn take_slot(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    slot: usize,
    amount: u8,
    simulate: bool,
) -> Option<Stack> {
    let held = items::slot(lv, pos, slot as u32)?;
    let item = items::key_of(&*lv.host, &held);
    let n = (held.count().min(255) as u8).min(amount);
    if n == 0 {
        return None;
    }
    if !simulate {
        let rest = held.shrink(u32::from(n));
        if !items::set_slot(lv, pos, slot as u32, rest) {
            return None;
        }
    }
    Some((item, n))
}

/// One item off the depot or belt segment at `pos` if it holds what `wanted` takes
/// (`TransportedItemStackHandlerBehaviour.handleProcessingOnAllItems`): whether it did, and None
/// where there is neither.
pub(crate) fn take_transported(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    wanted: impl Fn(&dyn crate::platform::ServerHost, &crate::platform::ItemStack) -> bool,
) -> Option<bool> {
    let dim = lv.dim;
    if let Some((c, index, _)) = belt_segment(lv, pos) {
        let item = with_world(|w| w.dims[dim].belts.get(&c)?.items.stack_at(index).cloned());
        let stack = item.flatten().and_then(|i| super::belt::belt_stack(lv, &i));
        let taken = stack.is_some_and(|s| wanted(&*lv.host, &s))
            && with_world(|w| w.extract_belt_item(dim, c, index, 1, false))
                .flatten()
                .is_some();
        return Some(taken);
    }
    if with_world(|w| w.dims[dim].depots.contains_key(&pos)) != Some(true) {
        return None;
    }
    let taken = items::slot(lv, pos, 0).is_some_and(|s| wanted(&*lv.host, &s))
        && take_slot(lv, pos, 0, 1, false).is_some();
    if taken {
        if slot_at(lv, pos, 0).is_none() {
            with_world(|w| w.depot_put(dim, pos, None));
        } else {
            with_world(|w| w.depot_changed(dim, pos));
        }
    }
    Some(taken)
}

/// Puts what fits of a stack into a block entity's slots `slots` (onto the same items, then
/// into empty slots: `insertItemStacked`); the count left.
fn put_slots(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    slots: std::ops::Range<usize>,
    item: &str,
    count: u8,
    simulate: bool,
) -> u8 {
    let max = stack_limit(&*lv.host, item);
    let mut current = lv
        .room_slots(pos, slots.clone())
        .unwrap_or_else(|| vec![None; slots.len()]);
    let before = current.clone();
    let left = create_engine::processing::insert_stacked(&mut current, item, count, max);
    if !simulate && left != count {
        let set: Vec<(usize, Option<crate::platform::ItemStack>)> = slots
            .zip(current.into_iter().zip(before))
            .filter(|(_, (now, was))| now != was)
            .map(|(i, (s, _))| {
                let stack = s.and_then(|(id, n)| items::stack_of(&*lv.host, &id, u32::from(n)));
                (i, stack)
            })
            .collect();
        if !lv.set_slots(pos, &set) {
            return count;
        }
    }
    left
}

/// An arm's points as the game holds them, for its tick.
struct ArmWorld<'a, 'l> {
    lv: &'a mut ServerLevel<'l>,
}

/// What the point at `pos` leaves of `count` of `item`.
#[cfg(test)]
pub(crate) fn put_for_test(lv: &mut ServerLevel<'_>, pos: [i32; 3], item: &str, count: u8) -> u8 {
    use arm::World as _;
    let point = arm_point(lv, pos).unwrap();
    let left = ArmWorld { lv }.insert(&point, item, count, false);
    left.map_or(0, |l| l.1)
}

/// What the point at `pos` says it would leave of `count` of `item`.
#[cfg(test)]
pub(crate) fn ask_for_test(lv: &mut ServerLevel<'_>, pos: [i32; 3], item: &str, count: u8) -> u8 {
    use arm::World as _;
    let point = arm_point(lv, pos).unwrap();
    let left = ArmWorld { lv }.insert(&point, item, count, true);
    left.map_or(0, |l| l.1)
}

/// What the ejector at `pos` takes off itself to launch.
#[cfg(test)]
pub(crate) fn launch_for_test(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> Vec<(String, u8)> {
    use ejector::World as _;
    EjectorWorld { lv, pos }.take_all()
}

/// Up to `amount` of what the point at `pos` gives from the first of its slots that gives any.
#[cfg(test)]
pub(crate) fn take_for_test(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    amount: u8,
) -> Option<(String, u8)> {
    use arm::World as _;
    let point = arm_point(lv, pos)?;
    let mut world = ArmWorld { lv };
    (0..world.slots(&point)).find_map(|slot| world.extract(&point, slot, amount, false))
}

/// What each slot of the point at `pos` would give an arm, and one past them.
#[cfg(test)]
pub(crate) fn offers_for_test(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
) -> Vec<Option<(String, u8)>> {
    use arm::World as _;
    let point = arm_point(lv, pos).unwrap();
    let mut world = ArmWorld { lv };
    (0..=world.slots(&point))
        .map(|slot| world.extract(&point, slot, 64, true))
        .collect()
}

/// What `block`'s point answers its arm.
fn ask_point<R>(
    host: &mut dyn ServerHost,
    block: &str,
    name: &str,
    simulate: bool,
    ask: impl FnOnce(addon::Transfer<'_>) -> R,
) -> Option<R> {
    if simulate {
        Role::ArmPoint.call(block, name, || ask(addon::Transfer::Simulate(host)))
    } else {
        Role::ArmPoint.commit(host, block, name, |host| ask(addon::Transfer::Commit(host)))
    }
}

impl arm::World for ArmWorld<'_, '_> {
    fn deposited(&mut self, arm: [i32; 3], musical: bool) {
        crate::glue::advancements::arm_deposited(self.lv, arm, musical);
    }

    /// `isValid`: still a block of its type (`canCreatePoint`).
    fn valid(&mut self, p: &mut Point) -> bool {
        let Some(now) = arm_point(self.lv, p.pos) else {
            return false;
        };
        if !now.kind.same_type(p.kind) {
            return false;
        }
        *p = now;
        match p.kind {
            // BeltType: a belt that carries items, with no tunnel over it.
            Kind::Belt => {
                let tunnel = checked_add(p.pos, [0, 1, 0]).is_some_and(|above| {
                    matches!(
                        info_at(self.lv, above),
                        Some((Block::AndesiteTunnel | Block::BrassTunnel, _))
                    )
                });
                !tunnel && belt_segment(self.lv, p.pos).is_some_and(|(_, _, seg)| seg.transports())
            }
            // FunnelType: not extracting, not a belt funnel pushing onto its belt.
            Kind::Funnel => funnel_at(self.lv, p.pos).is_some_and(|f| {
                !f.extracting && f.belt != Some(create_engine::funnel::BeltShape::Pushing)
            }),
            _ => true,
        }
    }

    /// `checkForMusic`: a jukebox point with a record in it.
    fn playing(&mut self, p: &Point) -> bool {
        p.kind == Kind::Jukebox && property(self.lv, p.pos, "has_record").as_deref() == Some("true")
    }

    /// A stack on the segment the belt is carrying, not one held or queued there.
    fn passing(&mut self, p: &Point) -> bool {
        if p.kind != Kind::Belt {
            return false;
        }
        let dim = self.lv.dim;
        belt_segment(self.lv, p.pos).is_some_and(|(c, index, _)| {
            with_world(|w| {
                let b = w.dims[dim].belts.get(&c)?;
                let s = b.items.stack_at(index)?;
                Some(!s.stalled && !s.locked && !s.at_funnel && w.speed(dim, c)? != 0.0)
            })
            .flatten()
                == Some(true)
        })
    }

    fn slots(&mut self, p: &Point) -> usize {
        match p.kind {
            // DepotItemHandler: the held stack and eight outputs.
            Kind::Depot => create_engine::depot::SLOTS,
            Kind::Belt | Kind::Chute | Kind::Crafter => 1,
            Kind::Deployer => crate::glue::processing::handler_slots(self.lv, p.pos),
            // PackagerItemHandler: its box; the jukebox's record; the composter's bone meal
            // (Create's two slots, of which only the bottom's gives).
            Kind::Packager | Kind::Jukebox | Kind::Composter => 1,
            // The millstone's input and its nine outputs; the basin's nine and nine.
            Kind::Millstone => 10,
            Kind::Basin => create_engine::basin::SLOTS,
            Kind::Addon { block, .. } => addon::registered(block)
                .and_then(|(_, point)| point.input)
                .and_then(|input| {
                    let point = addon::Point {
                        level: self.lv.level,
                        pos: p.pos,
                    };
                    Role::ArmPoint.call(block, "slots", || (input.slots)(&*self.lv.host, point))
                })
                .map_or(0, usize::from),
            _ => 0,
        }
    }

    fn extract(&mut self, p: &Point, slot: usize, amount: u8, simulate: bool) -> Option<Stack> {
        if amount == 0 {
            return None;
        }
        let lv = &mut *self.lv;
        let (dim, pos) = (lv.dim, p.pos);
        match p.kind {
            Kind::Addon { block, .. } => {
                let input = addon::registered(block)?.1.input?;
                let point = addon::Point {
                    level: lv.level,
                    pos,
                };
                let slot = slot.try_into().ok()?;
                let stack = ask_point(lv.host, block, "extract", simulate, |to| {
                    (input.extract)(to, point, slot, amount)
                })??;
                let count = stack.count().min(u32::from(amount)) as u8;
                (count > 0).then(|| (items::key_of(&*lv.host, &stack), count))
            }
            Kind::Depot => {
                let out = take_slot(lv, pos, slot, amount, simulate)?;
                if !simulate {
                    if slot == 0 && slot_at(lv, pos, 0).is_none() {
                        with_world(|w| w.depot_put(dim, pos, None));
                    } else {
                        with_world(|w| w.depot_changed(dim, pos));
                    }
                }
                Some(out)
            }
            Kind::Belt => {
                let (c, index, _) = belt_segment(lv, pos)?;
                // `ItemHandlerBeltSegment.extractItem` (the arm's `BeltPoint` reaches the belt
                // through its capability): the stack splits in place, one it empties only
                // marked `toRemove`.
                with_world(|w| w.extract_belt_item(dim, c, index, amount, simulate)).flatten()
            }
            Kind::Chute => {
                let s = chute_stack(lv, pos)?;
                let n = (s.count().min(255) as u8).min(amount);
                if n == 0 {
                    return None;
                }
                let out = (items::key_of(&*lv.host, &s), n);
                if !simulate {
                    if !set_chute_stack(lv, pos, s.shrink(u32::from(n))) {
                        return None;
                    }
                    with_world(|w| w.dims[dim].chute_pulls.wake(pos));
                }
                Some(out)
            }
            // Only a millstone's outputs give (`MillstoneInventoryHandler`); a basin gives from
            // its inputs and outputs both (`CombinedInvWrapper` of two `BasinInventory`s).
            Kind::Millstone if slot >= 1 => take_slot(lv, pos, slot, amount, simulate),
            Kind::Basin if slot < create_engine::basin::SLOTS => {
                let out = take_slot(lv, pos, slot, amount, simulate)?;
                if !simulate {
                    with_world(|w| w.dims[dim].notify_basin_contents(pos));
                }
                Some(out)
            }
            // CrafterPoint lets the arm take a crafter's item.
            Kind::Crafter => take_slot(lv, pos, 0, amount, simulate),
            Kind::Packager => {
                let b = crate::glue::packages::arm_extract(lv, pos, simulate)?;
                let n = b.count().min(255) as u8;
                (n > 0).then(|| (items::key_of(&*lv.host, &b), n))
            }
            // JukeboxPoint.extract: the record, while it has one (`removeItem` stops it).
            Kind::Jukebox => {
                if property(lv, pos, "has_record").as_deref() != Some("true") {
                    return None;
                }
                let up = crate::platform::Direction::Up;
                let record = peek(lv, pos, up)?;
                let record = if simulate {
                    record
                } else {
                    items::take_from(lv, pos, up, |_| true, 1, false)?
                };
                let n = record.count().min(1) as u8;
                (n > 0).then(|| (items::key_of(&*lv.host, &record), n))
            }
            // ComposterPoint.extract: what its bottom gives (the bone meal of a full one).
            Kind::Composter => {
                let side = crate::platform::Direction::Down;
                let s = peek(lv, pos, side)?;
                let n = s.count().min(u32::from(amount));
                if n == 0 {
                    return None;
                }
                let s = if simulate {
                    s
                } else {
                    items::take_from(lv, pos, side, |_| true, n, false)?
                };
                Some((items::key_of(&*lv.host, &s), s.count().min(n) as u8))
            }
            // DeployerItemHandler: its overflow, then its held stack.
            Kind::Deployer => {
                let s = crate::glue::processing::handler_extract(lv, pos, slot, amount, simulate)?;
                Some((items::key_of(&*lv.host, &s), s.count().min(255) as u8))
            }
            _ => None,
        }
    }

    fn insert(&mut self, p: &Point, item: &str, count: u8, simulate: bool) -> Option<Stack> {
        // Nothing to put in, nothing left over (the points below take their `count - 1`).
        if count == 0 {
            return None;
        }
        if p.kind == Kind::BlazeBurner {
            return self.insert_into_burner(p.pos, item, count, simulate);
        }
        if let Kind::Addon { block, .. } = p.kind {
            let lv = &mut *self.lv;
            let Some((_, handler)) = addon::registered(block) else {
                return Some((item.to_owned(), count));
            };
            let Some(stack) = items::stack_of(&*lv.host, item, count.into()) else {
                return Some((item.to_owned(), count));
            };
            let point = addon::Point {
                level: lv.level,
                pos: p.pos,
            };
            let Some(rest) = ask_point(lv.host, block, "insert", simulate, |to| {
                (handler.insert)(to, point, stack)
            }) else {
                // It panicked: the arm keeps all of it.
                return Some((item.to_owned(), count));
            };
            let rest = rest?;
            let rest_count = rest.count();
            if rest_count == 0 {
                return None;
            }
            let rest_key = items::key_of(&*lv.host, &rest);
            if rest_key == item {
                let n = rest_count.min(u32::from(count)) as u8;
                return Some((rest_key, n));
            }
            // `getDistributableAmount`: another item handed back means the whole stack went in.
            if simulate {
                return None;
            }
            let limit = u32::from(items::stack_limit(&*lv.host, &rest_key));
            return Some((rest_key, rest_count.min(limit) as u8));
        }
        let left = self.insert_count(p, item, count, simulate);
        (left > 0).then(|| (item.to_owned(), left))
    }

    /// BeltPoint.keepAlive: the first item on the segment stays still this tick.
    fn keep_alive(&mut self, p: &Point) {
        if p.kind != Kind::Belt {
            return;
        }
        let Some((c, index, _)) = belt_segment(self.lv, p.pos) else {
            return;
        };
        let dim = self.lv.dim;
        let centre = index as f32 + 0.5;
        with_world(|w| {
            if let Some(b) = w.dims[dim].belts.get_mut(&c)
                && let Some(s) = b
                    .items
                    .items
                    .iter_mut()
                    .find(|s| (s.position - centre).abs() < 0.51)
            {
                s.held_externally = true;
            }
        });
    }
}

impl ArmWorld<'_, '_> {
    /// BlazeBurnerPoint.insert: one at a time (`tryInsert` uses one up). A container left over
    /// (a lava bucket's bucket) comes back to the arm while it held only one, else it drops at
    /// the burner's centre. Simulating, the container is not told (the stack is used up).
    fn insert_into_burner(
        &mut self,
        pos: [i32; 3],
        item: &str,
        count: u8,
        simulate: bool,
    ) -> Option<Stack> {
        let lv = &mut *self.lv;
        let untouched = (item.to_owned(), count);
        let Some(one) = items::stack_of(&*lv.host, item, 1) else {
            return Some(untouched);
        };
        let Some(rest) =
            crate::glue::processing::basin::feed_burner(lv, pos, &one, false, simulate)
        else {
            return Some(untouched);
        };
        if count > 1 {
            if !simulate && let Some(r) = rest {
                let at = pos.map(|v| f64::from(v) + 0.5);
                items::drop_stack(lv, at, [0.0; 3], r, 10);
            }
            return Some((item.to_owned(), count - 1));
        }
        if simulate {
            return None;
        }
        rest.map(|r| (items::key_of(&*lv.host, &r), r.count().min(255) as u8))
    }

    /// `insert` for every point but a blaze burner: the count of the stack left over.
    fn insert_count(&mut self, p: &Point, item: &str, count: u8, simulate: bool) -> u8 {
        let lv = &mut *self.lv;
        let (dim, pos) = (lv.dim, p.pos);
        let max = stack_limit(&*lv.host, item);
        match p.kind {
            Kind::Depot => {
                let motion = super::depot::handler_motion(lv, pos, item);
                depot_insert(lv, pos, item, count, motion, simulate)
            }
            // ItemHandlerBeltSegment.insertItem: onto the segment from above while nothing just
            // put there is in the way.
            Kind::Belt => put_on_from_above(lv, pos, item, count, None, simulate).unwrap_or(count),
            // ChuteItemHandler: while it is empty and takes the item, a stack from the top.
            Kind::Chute => {
                let Some((block, powered)) = chute_at(lv, pos) else {
                    return count;
                };
                let Some(one) = items::stack_of(&*lv.host, item, 1) else {
                    return count;
                };
                if !chute_is_empty(lv, pos) || !chute_accepts(lv, pos, block, powered, &one) {
                    return count;
                }
                let n = count.min(max);
                if n == 0 {
                    return count;
                }
                if !simulate {
                    let stack = items::stack_of(&*lv.host, item, u32::from(n));
                    if !set_chute_stack(lv, pos, stack) {
                        return count;
                    }
                    with_world(|w| w.set_chute_position(dim, pos, 1.0));
                }
                count - n
            }
            // FunnelPoint: not while powered, only what its filter lets through; into the
            // inventory behind it.
            Kind::Funnel => {
                let Some(f) = funnel_at(lv, pos) else {
                    return count;
                };
                if f.powered || with_world(|w| w.funnel_inv_ready(lv.dim, pos)) != Some(true) {
                    return count;
                }
                let behind = create_engine::funnel::behind(pos, f.facing);
                let Some(stack) = items::stack_of(&*lv.host, item, u32::from(count)) else {
                    return count;
                };
                if !super::funnel_passes(lv, pos, &stack) {
                    return count;
                }
                if simulate {
                    let room = items::insert_room(lv, behind, face(f.facing), &stack).unwrap_or(0);
                    return count - room.min(u32::from(count)) as u8;
                }
                let left = items::insert_item(lv, behind, face(f.facing), stack.clone())
                    .map_or(0, |l| l.count().min(255) as u8);
                if left != count {
                    exported(lv, pos, &stack);
                }
                left
            }
            // MillstoneInventoryHandler.isItemValid: only what it can mill (`canProcess`).
            Kind::Millstone => {
                let mills = crate::glue::processing::recipes::with(|r| {
                    r.milling.find_single(items::base(item)).is_some()
                }) == Some(true);
                if !mills {
                    return count;
                }
                put_slots(lv, pos, 0..1, item, count, simulate)
            }
            // BlazeBurnerPoint: `insert_into_burner` (it can hand a container back).
            Kind::BlazeBurner | Kind::Addon { .. } => count,
            // CrushingWheelPoint: the controller's inventory takes a stack while empty.
            Kind::CrushingWheels => {
                let empty = with_world(|w| {
                    w.dims[dim]
                        .crushers
                        .get(&pos)
                        .is_some_and(|(c, _)| !c.occupied())
                })
                .unwrap_or(false);
                if !empty {
                    return count;
                }
                if !simulate && !crate::glue::processing::crusher::crusher_put(lv, pos, item, count)
                {
                    return count;
                }
                0
            }
            // A saw facing up takes a stack while it holds nothing (`SawBlockEntity`'s
            // inventory, through `DepotPoint`).
            Kind::Saw => {
                let free = with_world(|w| {
                    w.dims[dim]
                        .saws
                        .get(&pos)
                        .is_none_or(|s| s.slots.is_empty())
                })
                .unwrap_or(false);
                if !free {
                    return count;
                }
                let Some(one) = items::stack_of(&*lv.host, item, 1) else {
                    return count;
                };
                let (name, progress) = crate::glue::processing::name_of(&*lv.host, &one);
                use crate::glue::processing::saw;
                count
                    - match simulate {
                        true => saw::takes(&*lv.host, &name, count),
                        false => saw::saw_put(lv, pos, &name, progress, count),
                    }
            }
            // PackagerItemHandler.insertItem: one package, unwrapped.
            Kind::Packager => {
                let Some(one) = items::stack_of(&*lv.host, item, 1) else {
                    return count;
                };
                if crate::glue::packages::arm_insert(lv, pos, &one, simulate) {
                    count - 1
                } else {
                    count
                }
            }
            // CampfirePoint: one cookable item into a free spot (`placeFood`).
            Kind::Campfire => {
                let Some(one) = items::stack_of(&*lv.host, item, 1) else {
                    return count;
                };
                let kind = crate::platform::Identifier::parse("minecraft:campfire_cooking").ok();
                let cookable = kind.is_some_and(|k| {
                    lv.level
                        .recipe_for(
                            &*lv.host,
                            &k,
                            &crate::platform::RecipeInput::Single(one.clone()),
                        )
                        .ok()
                        .flatten()
                        .is_some()
                });
                let held = items::entity(lv, pos)
                    .and_then(|e| e.data(&*lv.host))
                    .map_or(0, |d| crate::glue::packages::list(&d, "Items").len());
                if !cookable || held >= 4 {
                    return count;
                }
                if !simulate && use_on_top(lv, pos, one).is_some() {
                    return count;
                }
                count - 1
            }
            // ComposterPoint.insert: into its top.
            Kind::Composter => {
                let Some(stack) = items::stack_of(&*lv.host, item, u32::from(count)) else {
                    return count;
                };
                let up = crate::platform::Direction::Up;
                if simulate {
                    let room = items::insert_room(lv, pos, up, &stack).unwrap_or(0);
                    return count - room.min(u32::from(count)) as u8;
                }
                items::insert_item(lv, pos, up, stack).map_or(0, |l| l.count().min(255) as u8)
            }
            // JukeboxPoint.insert: a record into an empty jukebox.
            Kind::Jukebox => {
                let Some(one) = items::stack_of(&*lv.host, item, 1) else {
                    return count;
                };
                let playable = lv
                    .host
                    .item_default_component(one.item(), "minecraft:jukebox_playable")
                    .is_some();
                if !playable || property(lv, pos, "has_record").as_deref() != Some("false") {
                    return count;
                }
                // Through the jukebox's item handler (`setTheItem`: it plays).
                let up = crate::platform::Direction::Up;
                let went = if simulate {
                    items::insert_room(lv, pos, up, &one).unwrap_or(0)
                } else {
                    1u32.saturating_sub(
                        items::insert_item(lv, pos, up, one).map_or(0, |l| l.count()),
                    )
                };
                if went == 0 {
                    return count;
                }
                count - 1
            }
            // RespawnAnchorPoint: glowstone charges it, up to 4 (`RespawnAnchorBlock.charge`).
            Kind::RespawnAnchor => {
                let charge: u8 = property(lv, pos, "charge")
                    .and_then(|c| c.parse().ok())
                    .unwrap_or(4);
                if create_engine::arm::item_id(item) != "minecraft:glowstone" || charge >= 4 {
                    return count;
                }
                if !simulate {
                    let next = (charge + 1).to_string();
                    if !lv.set_property(pos, "charge", &next, crate::glue::server::update_all()) {
                        return count;
                    }
                    let at = pos.map(|v| f64::from(v) + 0.5);
                    lv.level.play_sound(
                        &mut *lv.host,
                        "minecraft:block.respawn_anchor.charge",
                        at,
                        crate::platform::SoundSource::Blocks,
                        1.0,
                        1.0,
                        None,
                    );
                }
                count - 1
            }
            // BasinInventory.insertItem: one stack of a kind, in the slot that holds it, else in
            // the first empty one.
            Kind::Basin => {
                let inputs = create_engine::basin::INPUTS;
                let held = lv
                    .room_slots(pos, inputs.clone())
                    .unwrap_or_else(|| vec![None; inputs.len()]);
                let at = held
                    .iter()
                    .position(|s| s.as_ref().is_some_and(|(id, _)| id == item))
                    .or_else(|| held.iter().position(Option::is_none));
                let Some(at) = at else {
                    return count;
                };
                let slot = inputs.start + at;
                let left = put_slots(lv, pos, slot..slot + 1, item, count, simulate);
                if !simulate && left != count {
                    with_world(|w| w.dims[dim].notify_basin_contents(pos));
                }
                left
            }
            // The crafter's handler (`ConnectedInputHandler`): one item into each empty, idle,
            // uncovered crafter of its group.
            Kind::Crafter => {
                let Some(stack) = items::stack_of(&*lv.host, item, u32::from(count)) else {
                    return count;
                };
                crate::glue::processing::crafter_handler_insert(lv, pos, stack, simulate)
                    .map_or(0, |l| l.count().min(255) as u8)
            }
            // DeployerItemHandler.insertItem: into an empty hand, or onto the same item.
            Kind::Deployer => {
                let Some(stack) = items::stack_of(&*lv.host, item, u32::from(count)) else {
                    return count;
                };
                count - crate::glue::processing::hand_insert(lv, pos, &stack, simulate)
            }
        }
    }
}

/// `DepotBehaviour.insert` (from `DepotItemHandler.insertItem` or
/// `DirectBeltInputBehaviour.handleInsertion`) of `count` of `item` arriving with `motion` at
/// the depot or ejector at `pos`: a depot takes a stack while it holds nothing (`canMergeItems`
/// false, `isOccupied`); an ejector merges (`depot::merge_insert`). The count left.
pub(super) fn depot_insert(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    item: &str,
    count: u8,
    motion: depot::Held,
    simulate: bool,
) -> u8 {
    let dim = lv.dim;
    if is_ejector(dim, pos) {
        return super::depot::merge_insert(lv, pos, item, count, motion, simulate);
    }
    if !super::depot::depot_is_empty(lv, pos) || !super::depot::accepts(dim, pos, item) {
        return count;
    }
    let n = count.min(stack_limit(&*lv.host, item));
    if n == 0 {
        return count;
    }
    if !simulate {
        let stack = items::stack_of(&*lv.host, item, u32::from(n));
        if !items::set_slot(lv, pos, 0, stack) {
            return count;
        }
        with_world(|w| w.depot_put(dim, pos, Some(motion)));
        super::depot::arrival_sound(lv, pos, &motion);
    }
    count - n
}

/// Arms and ejectors whose redstone input may have changed read it (`redstoneUpdate`: a newly
/// freed arm looks for items at once; `updateSignal`). The ejectors run before the transport
/// walk ticks them; the arms stay with their own phase.
pub(super) fn ejector_signals(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let checks = with_world(|w| std::mem::take(&mut w.dims[dim].arm_signals)).unwrap_or_default();
    for pos in checks {
        let powered = lv.has_neighbor_signal(pos);
        let arm = with_world(|w| w.dims[dim].arms.arms.contains_key(&pos)).unwrap_or(false);
        if arm {
            // `tick_arm_signals` reads it at the arms' phase.
            with_world(|w| w.dims[dim].arm_signals.push(pos));
            continue;
        }
        with_world(|w| {
            let d = &mut w.dims[dim];
            if let Some(e) = d.ejectors.get_mut(&pos)
                && e.powered != powered
            {
                e.powered = powered;
                d.ejector_changes.push(pos);
            }
        });
    }
}

/// `tick_arm_signals` for arms: those whose redstone input may have changed read it (a newly
/// freed arm looks for items at once).
fn tick_arm_signals(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let checks = with_world(|w| std::mem::take(&mut w.dims[dim].arm_signals)).unwrap_or_default();
    for pos in checks {
        let powered = lv.has_neighbor_signal(pos);
        let arm = with_world(|w| w.dims[dim].arms.arms.remove(&pos)).flatten();
        if let Some(mut a) = arm {
            let changed = a.set_powered(pos, powered, &mut ArmWorld { lv: &mut *lv });
            with_world(|w| {
                let arms = &mut w.dims[dim].arms;
                arms.arms.insert(pos, a);
                arms.wake(pos);
                if changed {
                    arms.changes.push(pos);
                }
            });
        }
    }
}

/// Mechanical arms: their redstone, the lazy tick of sleeping arms that poll, then the awake
/// ones (`ArmBlockEntity.tick`); what removed arms held drops; clients see the arms whose target
/// or phase changed. Nothing runs without an awake arm.
fn tick_arms(lv: &mut ServerLevel<'_>) {
    tick_arm_signals(lv);
    let dim = lv.dim;
    let now = lv.game_time().max(0) as u64;
    let running = with_world(|w| {
        let arms = &mut w.dims[dim].arms;
        arms.poll(now);
        !arms.running.is_empty()
    })
    .unwrap_or(false);
    if running {
        // The arms leave the world while they tick: their points reach into it.
        let mut arms = with_world(|w| w.dims[dim].arms.take_for_tick()).unwrap_or_default();
        let speeds: HashMap<[i32; 3], f32> = arms
            .running
            .iter()
            .map(|p| {
                (
                    *p,
                    with_world(|w| w.speed(dim, *p)).flatten().unwrap_or(0.0),
                )
            })
            .collect();
        arms.tick(
            |p| speeds.get(&p).copied().unwrap_or(0.0),
            &mut ArmWorld { lv: &mut *lv },
        );
        with_world(|w| {
            let interim = std::mem::replace(&mut w.dims[dim].arms, arms);
            w.dims[dim].arms.absorb(interim);
        });
    }
    drop_gone(lv);
    let changes = with_world(|w| {
        let d = &mut w.dims[dim];
        let mut changes = std::mem::take(&mut d.arms.changes);
        changes.sort();
        changes.dedup();
        for c in &changes {
            if d.arms.arms.contains_key(c) {
                d.unsaved.push((c[0] >> 4, c[2] >> 4));
            }
        }
        changes
    })
    .unwrap_or_default();
    if !changes.is_empty() {
        for (players, seen) in nearby::by_watchers(lv, &changes) {
            send_arms(lv, &players, &seen);
        }
    }
}

/// What changes at a point wakes the arms using it: depots (and ejectors), belts (any of their
/// segments) and chutes report it.
pub fn arms_touched(dim: usize, depots: &[[i32; 3]], belts: &[[i32; 3]]) {
    with_world(|w| {
        let d = &mut w.dims[dim];
        for p in depots {
            d.arms.touched(*p);
        }
        for c in belts {
            if let Some(b) = d.belts.get(c) {
                for p in &b.chain {
                    d.arms.touched(*p);
                }
            }
        }
    });
}

/// An arm or ejector whose speed changed ticks again.
fn wake_on_speed(dim: usize, pos: [i32; 3]) {
    with_world(|w| {
        let d = &mut w.dims[dim];
        if d.arms.arms.contains_key(&pos) {
            d.arms.wake(pos);
            d.arms.changes.push(pos);
        }
        if d.ejectors.contains_key(&pos) {
            // Clients redraw the plate's wind-up at its new speed (`Shown::of`).
            d.ejector_changes.push(pos);
        }
    });
}

/// A stack's name as an arm's or ejector's clients are sent it.
fn shown_name(name: &str) -> String {
    names::shown(name, arm::SHOWN_NAME_MAX).into_owned()
}

fn shown_arm(pos: [i32; 3], a: &arm::Arm) -> arm::Shown {
    arm::Shown {
        held: a.held.as_ref().map(|h| shown_name(&h.0)),
        ..arm::Shown::of(pos, a)
    }
}

fn shown_ejector(pos: [i32; 3], e: &ejector::Ejector, speed: f32) -> ejector::Shown {
    let flying = e.flying.iter().map(|f| (f.time, shown_name(&f.item)));
    ejector::Shown {
        flying: flying.collect(),
        ..ejector::Shown::of(pos, e, speed)
    }
}

/// Arms to `players`.
fn send_arms(lv: &mut ServerLevel<'_>, players: &[PlayerRef], list: &[[i32; 3]]) {
    let dim = lv.dim;
    let shown: Vec<arm::Shown> = list
        .iter()
        .map(|&pos| {
            with_world(|w| w.dims[dim].arms.arms.get(&pos).map(|a| shown_arm(pos, a)))
                .flatten()
                .unwrap_or(arm::Shown {
                    pos,
                    gone: true,
                    ceiling: false,
                    goggles: false,
                    phase: arm::Phase::SearchInputs,
                    progress: 1.0,
                    from: None,
                    to: None,
                    from_base: 0.0,
                    held: None,
                    points: Vec::new(),
                })
        })
        .collect();
    for m in arm::encode(&shown) {
        net::send_to_players(&mut *lv.host, players, arm::CHANNEL, &m);
    }
}

/// `ArmBlock.useItemOn` with something held: it goes to the player, the arm looks for inputs.
/// True when the click was the arm's.
pub fn use_arm(lv: &mut ServerLevel<'_>, pos: [i32; 3], player: u128) -> bool {
    let dim = lv.dim;
    let held = with_world(|w| {
        let arms = &mut w.dims[dim].arms;
        let held = arms.arms.get_mut(&pos)?.take_held()?;
        arms.wake(pos);
        arms.changes.push(pos);
        Some(held)
    })
    .flatten();
    let Some((item, n)) = held else {
        return false;
    };
    if let Some(stack) = items::stack_of(&*lv.host, &item, u32::from(n)) {
        items::give(&mut *lv.host, player, stack);
    }
    true
}

/// A weighted ejector's surroundings as its tick reaches them.
struct EjectorWorld<'a, 'l> {
    lv: &'a mut ServerLevel<'l>,
    pos: [i32; 3],
}

impl EjectorWorld<'_, '_> {
    /// The funnel on top of the ejector facing its back (`getFunnelFacing(above) ==
    /// getFacing().getOpposite()`), if there is one.
    fn funnel_on_top(&self) -> Option<([i32; 3], super::funnel::FunnelState)> {
        let facing = info_at(self.lv, self.pos)?.1.facing?;
        let above = checked_add(self.pos, [0, 1, 0])?;
        let f = funnel_at(self.lv, above)?;
        (f.facing == facing.opposite()).then_some((above, f))
    }
}

/// `DirectBeltInputBehaviour.tryExportingToBeltFunnel(stack, null, simulate)` of a depot or
/// ejector under the funnel `f` at `pos`: None unless it is a pulling belt funnel; a powered one
/// takes nothing; else what is left of `stack` once it took what its inventory takes and its
/// filter passes (`FunnelBlock.tryInsert`).
pub(super) fn export_to_belt_funnel(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    f: super::funnel::FunnelState,
    stack: &crate::platform::ItemStack,
    simulate: bool,
) -> Option<u32> {
    let left = into_belt_funnel(lv, pos, f, stack, simulate)?;
    if !simulate && left != stack.count() {
        exported(lv, pos, stack);
    }
    Some(left)
}

/// [`export_to_belt_funnel`] without what is seen and heard of it.
fn into_belt_funnel(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    f: super::funnel::FunnelState,
    stack: &crate::platform::ItemStack,
    simulate: bool,
) -> Option<u32> {
    if f.belt != Some(create_engine::funnel::BeltShape::Pulling) {
        return None;
    }
    let count = stack.count();
    if f.powered
        || with_world(|w| w.funnel_inv_ready(lv.dim, pos)) != Some(true)
        || !super::funnel::funnel_passes(lv, pos, stack)
    {
        return Some(count);
    }
    let behind = create_engine::funnel::behind(pos, f.facing);
    let side = items::face(f.facing);
    if simulate {
        let room = items::insert_room(lv, behind, side, stack).unwrap_or(0);
        return Some(count.saturating_sub(room));
    }
    let left = items::insert_item(lv, behind, side, stack.clone()).map_or(0, |l| l.count());
    Some(left)
}

/// The funnel at `pos` let `stack` through: its flap swings, and observers hear of it.
fn exported(lv: &mut ServerLevel<'_>, pos: [i32; 3], stack: &crate::platform::ItemStack) {
    super::flaps::funnel(lv, pos, true);
    crate::glue::redstone::detectors::funnel_transfer(lv, pos, stack);
}

/// [`export_to_belt_funnel`] of `stack`, what slot `slot` of `pos` holds, and what is left of it
/// stays there. The count left; None when nothing went.
fn export_slot(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    slot: u32,
    above: [i32; 3],
    f: super::funnel::FunnelState,
    stack: &crate::platform::ItemStack,
) -> Option<u32> {
    let left = lv.atomically(|lv| {
        let left = into_belt_funnel(lv, above, f, stack, false)?;
        let rest = stack.clone().shrink(stack.count() - left);
        (left < stack.count() && items::set_slot(lv, pos, slot, rest)).then_some(left)
    })?;
    exported(lv, above, stack);
    Some(left)
}

/// `DirectBeltInputBehaviour.handleInsertion(stack, UP)` at `target`: a depot or ejector (empty,
/// charged), else a belt segment that carries items. The count left, None when nothing there
/// takes items.
fn land(
    lv: &mut ServerLevel<'_>,
    target: [i32; 3],
    item: &str,
    count: u8,
    simulate: bool,
) -> Option<u8> {
    let dim = lv.dim;
    // An ejector merges what lands onto what it holds (`enableMerging`), arriving from above
    // at the centre (`tryInsertingFromSide(UP)`).
    if is_ejector(dim, target) {
        let motion =
            create_engine::depot::Held::new(random_angle(lv, target), upright(&*lv.host, item));
        return Some(depot_insert(lv, target, item, count, motion, simulate));
    }
    let is_depot = with_world(|w| w.dims[dim].depots.contains_key(&target)) == Some(true);
    if is_depot {
        if !super::depot::depot_is_empty(lv, target) || !super::depot::accepts(dim, target, item) {
            return Some(count);
        }
        let n = count.min(stack_limit(&*lv.host, item));
        if !simulate {
            let stack = items::stack_of(&*lv.host, item, u32::from(n));
            if !items::set_slot(lv, target, 0, stack) {
                return None;
            }
            let h =
                create_engine::depot::Held::new(random_angle(lv, target), upright(&*lv.host, item));
            with_world(|w| w.depot_put(dim, target, Some(h)));
            super::depot::arrival_sound(lv, target, &h);
        }
        return Some(count - n);
    }
    // Funnels, chutes, item drains and processing machines: their own
    // `handleInsertion(stack, UP, simulate)`.
    let belt = with_world(|w| w.dims[dim].belt_of.contains_key(&target)) == Some(true);
    if !belt && super::belt::direct_input_at(lv, target) {
        let one = create_engine::belt::Item::new(item, count, random_angle(lv, target), false);
        return super::belt::handle_insertion(lv, target, Dir::Up, &one, false, simulate);
    }
    put_on_from_above(lv, target, item, count, None, simulate)
}

impl ejector::World for EjectorWorld<'_, '_> {
    fn scan_interval(&self) -> u32 {
        config::rules().ejector_scan_interval as u32
    }

    fn present(&mut self) -> ejector::Present {
        let dim = self.lv.dim;
        let stacks = depot_items(self.lv, self.pos);
        let held = stacks.iter().any(|s| s.0 == 0);
        let position = with_world(|w| w.dims[dim].depots.get(&self.pos).copied().flatten())
            .flatten()
            .map_or(0.5, |h| h.position);
        ejector::Present {
            count: stacks.iter().map(|s| u32::from(s.2)).sum(),
            held_position: held.then_some(position),
        }
    }

    fn target_refuses(&mut self, target: [i32; 3]) -> bool {
        let Some((_, item, count)) = depot_items(self.lv, self.pos)
            .into_iter()
            .find(|s| s.0 == 0)
        else {
            return false;
        };
        land(self.lv, target, &item, count, true) == Some(count)
    }

    fn funnel_on_top_takes(&mut self) -> Option<bool> {
        let (above, f) = self.funnel_on_top()?;
        let held = items::slot(self.lv, self.pos, 0)?;
        Some(export_to_belt_funnel(self.lv, above, f, &held, true) == Some(0))
    }

    fn take_all(&mut self) -> Vec<(String, u8)> {
        let dim = self.lv.dim;
        let pos = self.pos;
        // `launchItems`: a pulling belt funnel on top facing its back takes what it can of the
        // held stack, the incoming ones and the outputs, and nothing is launched.
        if let Some((above, f)) = self.funnel_on_top() {
            if let Some(held) = items::slot(self.lv, pos, 0)
                && export_slot(self.lv, pos, 0, above, f, &held) == Some(0)
            {
                with_world(|w| w.depot_put(dim, pos, None));
            }
            let mut incoming =
                with_world(|w| w.depot_incoming(dim, pos).to_vec()).unwrap_or_default();
            incoming.retain(|i| {
                let Some(stack) = items::stack_of(&*self.lv.host, &i.item, u32::from(i.count))
                else {
                    return true;
                };
                // A remainder of the same item is not kept (`!ItemStack.isSameItem(remainder,
                // stack)`): what the funnel took of it stays on as well.
                export_to_belt_funnel(self.lv, above, f, &stack, false) != Some(0)
            });
            with_world(|w| w.depot_set_incoming(dim, pos, incoming));
            for slot in depot::OUTPUTS {
                let Some(stack) = items::slot(self.lv, pos, slot as u32) else {
                    continue;
                };
                export_slot(self.lv, pos, slot as u32, above, f, &stack);
            }
            return Vec::new();
        }
        // The held stack, every incoming one, then each output.
        let Some(slots) = items::slots(self.lv, pos, depot::SLOTS as u32) else {
            return Vec::new();
        };
        let key = |s: &crate::platform::ItemStack| {
            (items::key_of(&*self.lv.host, s), s.count().min(255) as u8)
        };
        let mut taken: Vec<(String, u8)> = slots[0].iter().map(key).collect();
        let incoming = with_world(|w| w.depot_incoming(dim, pos).to_vec()).unwrap_or_default();
        taken.extend(incoming.into_iter().map(|i| (i.item, i.count)));
        taken.extend(slots[depot::OUTPUTS].iter().flatten().map(key));
        if !taken.is_empty() {
            let held = (0..depot::SLOTS).filter(|&i| slots[i].is_some());
            let clear: Vec<_> = held.map(|i| (i, None)).collect();
            if !self.lv.set_slots(pos, &clear) {
                return Vec::new();
            }
            with_world(|w| {
                w.depot_set_incoming(dim, pos, Vec::new());
                w.depot_put(dim, pos, None);
            });
        }
        taken
    }

    fn insert(&mut self, target: [i32; 3], item: &str, count: u8) -> Option<u8> {
        land(self.lv, target, item, count, false)
    }

    fn drop_item(&mut self, at: [f64; 3], motion: [f64; 3], item: &str, count: u8) {
        items::drop_item(self.lv, at, motion, item, u32::from(count), 10);
    }

    fn clip(&mut self, from: [f64; 3], to: [f64; 3]) -> Option<([f64; 3], [i32; 3], Dir)> {
        // `Level.clip(Block.COLLIDER)`: the host's collider boxes of each cell, Create's
        // blocks and the vanilla ones alike.
        let lv = &*self.lv;
        ejector::clip(from, to, |p| {
            let [x, y, z] = p.map(f64::from);
            crate::glue::collision_boxes(lv.level, &*lv.host, [x, y, z, x + 1.0, y + 1.0, z + 1.0])
                .unwrap_or_default()
        })
    }

    fn extracting_funnel(&mut self, pos: [i32; 3]) -> bool {
        funnel_at(self.lv, pos).is_some_and(|f| f.belt.is_none() && f.extracting)
    }

    fn game_time(&self) -> i64 {
        self.lv.game_time()
    }

    fn play(&mut self, sounds: &[create_engine::sound::Played]) {
        let source = crate::platform::SoundSource::Blocks;
        crate::glue::processing::play_sounds(self.lv, self.pos, source, sounds.to_vec());
    }
}

/// One weighted ejector's turn in the shared transport walk (`EjectorBlockEntity.tick`, with
/// the `DepotBehaviour` it extends ticked first through `super.tick()`): its held stack
/// slides, then its own tick. Stacks of removed ejectors drop; clients see the ejectors whose
/// plate or flight changed.
pub(crate) fn tick_ejector(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(facing) = info_at(lv, pos).and_then(|(_, i)| i.facing) else {
        return;
    };
    let Some(mut e) = with_world(|w| w.dims[dim].ejectors.remove(&pos)).flatten() else {
        return;
    };
    // `DepotBehaviour.tick` inside `super.tick()`, after the walk's `KineticBlockEntity.tick`:
    // the slide, then what its arrival asks.
    super::depot::tick_depot(lv, pos);
    let speed = with_world(|w| w.speed(dim, pos)).flatten().unwrap_or(0.0);
    let before = e.state;
    let flying = e.flying.len();
    let changed = e.tick(pos, facing, speed, &mut EjectorWorld { lv: &mut *lv, pos });
    if std::mem::take(&mut e.nudge) {
        nudge_entities(lv, pos);
    }
    if before == ejector::State::Charged && e.state == ejector::State::Launching {
        launch_entities(lv, pos, e.launcher.entity_motion(facing));
    }
    // Its block may have been removed while it ticked: what it still holds drops, as in
    // `apply_block_change`, and it is not put back.
    let standing = info_at(lv, pos).is_some_and(|(b, _)| b == Block::WeightedEjector);
    with_world(|w| {
        let d = &mut w.dims[dim];
        if !standing {
            for (at, v, fl) in e.drop_flying(pos, facing) {
                d.ejector_drops.push((at, v, fl.item, fl.count));
            }
            d.ejector_changes.push(pos);
            d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
            return;
        }
        d.ejectors.insert(pos, e);
        if changed {
            d.ejector_changes.push(pos);
            d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        } else if flying > 0 {
            // Stacks still in flight are saved with it.
            d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        }
    });
}

/// What gone arms held and the stacks gone ejectors had in flight drop.
fn drop_gone(lv: &mut ServerLevel<'_>) -> bool {
    let dim = lv.dim;
    let (held, flying) = with_world(|w| {
        let d = &mut w.dims[dim];
        (
            std::mem::take(&mut d.arm_drops),
            std::mem::take(&mut d.ejector_drops),
        )
    })
    .unwrap_or_default();
    let any = !held.is_empty() || !flying.is_empty();
    for (pos, item, n) in held {
        let at = pos.map(|v| f64::from(v) + 0.5);
        items::drop_item(lv, at, [0.0; 3], &item, u32::from(n), 0);
    }
    for (at, v, item, n) in flying {
        items::drop_item(lv, at, v, &item, u32::from(n), 10);
    }
    any
}

/// Ejectors after the walk: stacks of removed ones drop, clients see those whose plate or
/// flight changed.
pub(super) fn flush_ejectors(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    drop_gone(lv);
    let changes = with_world(|w| {
        let mut c = std::mem::take(&mut w.dims[dim].ejector_changes);
        c.sort();
        c.dedup();
        c
    })
    .unwrap_or_default();
    if !changes.is_empty() {
        for (players, seen) in nearby::by_watchers(lv, &changes) {
            send_ejectors(lv, &players, &seen);
        }
    }
}

thread_local! {
    /// Entities that stood on an ejector this tick (`step_on`): ejector, entity.
    static STEPPED: std::cell::RefCell<Vec<([i32; 3], u32)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// `Block.stepOn` of an ejector by something but an item or a player (whose own client asks,
/// `trigger_ejector`): noted for `entities_on_ejectors`.
pub fn ejector_stepped_on(pos: [i32; 3], entity: u32) {
    STEPPED.with_borrow_mut(|s| s.push((pos, entity)));
}

/// `EjectorBlock.updateEntityAfterFallOn` for what stood on an ejector this tick: a charged,
/// unpowered ejector with a target ahead fires; an entity more than 4 px from the plate's
/// middle is first drawn halfway to it (moving down at 0.125) and fires it once there.
fn entities_on_ejectors(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut stepped: Vec<([i32; 3], u32)> = STEPPED.with_borrow_mut(|s| {
        if s.is_empty() {
            return Vec::new();
        }
        let (mut mine, mut rest) = (Vec::new(), Vec::new());
        for e in std::mem::take(s) {
            // Entities no longer there are forgotten.
            match super::noted_here(lv, None, e.1) {
                Some(true) => mine.push(e),
                Some(false) => rest.push(e),
                None => {}
            }
        }
        *s = rest;
        mine
    });
    stepped.sort();
    stepped.dedup();
    for (pos, id) in stepped {
        let ready = with_world(|w| {
            w.dims[dim].ejectors.get(&pos).is_some_and(|e| {
                e.state != ejector::State::Retracting && !e.powered && e.launcher.h != 0
            })
        })
        .unwrap_or(false);
        let Some(e) = lv.host.entity(id) else {
            continue;
        };
        if !ready {
            continue;
        }
        if e.on_ground(&*lv.host) == Some(true) {
            let Some(at) = e.position(&*lv.host) else {
                continue;
            };
            let centre = [
                f64::from(pos[0]) + 0.5,
                f64::from(pos[1]) + 0.5 + 7.0 / 16.0,
                f64::from(pos[2]) + 0.5,
            ];
            let diff = (0..3)
                .map(|a| (centre[a] - at[a]).powi(2))
                .sum::<f64>()
                .sqrt();
            let _ = e.set_delta_movement(&mut *lv.host, [0.0, -0.125, 0.0]);
            if diff > 4.0 / 16.0 {
                let mid = [0, 1, 2].map(|a| (centre[a] + at[a]) * 0.5);
                e.teleport_to(&mut *lv.host, mid, None);
                continue;
            }
        }
        trigger_ejector(lv, pos);
    }
}

/// `EjectorBlockEntity.activate` (`EjectorTriggerPacket` from a player's client, or something
/// landing on it): its block entity's next turn launches, and what stands in it is nudged up.
pub fn trigger_ejector(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let activated = with_world(|w| {
        let d = &mut w.dims[dim];
        let Some(e) = d.ejectors.get_mut(&pos) else {
            return false;
        };
        if e.state == ejector::State::Retracting || e.powered || e.launcher.h == 0 {
            return false;
        }
        e.activate();
        e.nudge = false;
        true
    })
    .unwrap_or(false);
    if activated {
        nudge_entities(lv, pos);
    }
}

/// The ejector's plate as a box, inset a pixel at the sides.
fn plate_box(pos: [i32; 3]) -> ([f64; 3], [f64; 3]) {
    let inset = 1.0 / 16.0;
    let [x, y, z] = pos.map(f64::from);
    (
        [x + inset, y, z + inset],
        [x + 1.0 - inset, y + 1.0, z + 1.0 - inset],
    )
}

/// Whether `e` is dead or one pistons leave alone (`PushReaction.IGNORE`): the plate does not
/// move it.
fn unmovable(lv: &ServerLevel<'_>, e: crate::platform::EntityRef) -> bool {
    let dead = lv.host.living(e).and_then(|l| l.alive(&*lv.host)) == Some(false);
    dead || e.piston_push_reaction(&*lv.host)
        == Ok(Some(crate::platform::PushReaction::IgnoreEntity))
}

/// `EjectorBlockEntity.nudgeEntities`: what is in the ejector's block (inset a pixel at the
/// sides) but players goes up 2 pixels.
fn nudge_entities(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let (lo, hi) = plate_box(pos);
    for e in lv.level.entities_in(&*lv.host, lo, hi).unwrap_or_default() {
        let kind = e
            .kind(&*lv.host)
            .map(|k| k.name(&*lv.host))
            .unwrap_or_default();
        if unmovable(lv, e) || kind.as_str() == "minecraft:player" {
            continue;
        }
        let Some(at) = e.position(&*lv.host) else {
            continue;
        };
        e.teleport_to(&mut *lv.host, [at[0], at[1] + 0.125, at[2]], None);
    }
}

/// `activateDeferred`'s entities: what stands on the plate but items and players (whose own
/// clients throw them) is thrown from its middle (`setPos`, `applyMotion`). The dead and what
/// pistons leave alone stay, as in `nudge_entities`.
fn launch_entities(lv: &mut ServerLevel<'_>, pos: [i32; 3], motion: [f64; 3]) {
    let (lo, hi) = plate_box(pos);
    let found = lv.level.entities_in(&*lv.host, lo, hi).unwrap_or_default();
    for e in found {
        let kind = e
            .kind(&*lv.host)
            .map(|k| k.name(&*lv.host))
            .unwrap_or_default();
        if unmovable(lv, e)
            || matches!(
                kind.as_str(),
                "minecraft:item"
                    | "minecraft:player"
                    | "minecraft:experience_orb"
                    | crate::glue::packages::entity::KIND
            )
        {
            continue;
        }
        let at = [
            f64::from(pos[0]) + 0.5,
            f64::from(pos[1]) + 1.0,
            f64::from(pos[2]) + 0.5,
        ];
        e.teleport_to(&mut *lv.host, at, None);
        let _ = e.set_delta_movement(&mut *lv.host, motion);
    }
}

/// Ejectors to `players`.
fn send_ejectors(lv: &mut ServerLevel<'_>, players: &[PlayerRef], list: &[[i32; 3]]) {
    let dim = lv.dim;
    let shown: Vec<ejector::Shown> = list
        .iter()
        .map(|&pos| {
            with_world(|w| {
                let speed = w.speed(dim, pos).unwrap_or(0.0);
                w.dims[dim]
                    .ejectors
                    .get(&pos)
                    .map(|e| shown_ejector(pos, e, speed))
            })
            .flatten()
            .unwrap_or(ejector::Shown {
                pos,
                gone: true,
                state: ejector::State::Charged,
                lid: 0.0,
                wind_up: 0.0,
                h: 1,
                v: 0,
                early: None,
                flying: Vec::new(),
            })
        })
        .collect();
    for m in ejector::encode(&shown) {
        net::send_to_players(&mut *lv.host, players, ejector::CHANNEL, &m);
    }
}

/// The arms and ejectors in `columns`, to `player` who came to see them.
fn show_arms(lv: &mut ServerLevel<'_>, player: PlayerRef, columns: &nearby::Columns) {
    let dim = lv.dim;
    let Some((arms, ejectors)) = with_world(|w| {
        let d = &w.dims[dim];
        (
            nearby::within(columns, d.arms.arms.keys()),
            nearby::within(columns, d.ejectors.keys()),
        )
    }) else {
        return;
    };
    send_arms(lv, &[player], &arms);
    send_ejectors(lv, &[player], &ejectors);
}

/// The points of the arm `a` saved at `was` as they are for it at `pos`.
fn rebase(
    a: &mut arm::Arm,
    was: [i32; 3],
    pos: [i32; 3],
    turn: create_engine::contraption::Transform,
) {
    for points in [&mut a.inputs, &mut a.outputs] {
        *points = points
            .iter()
            .filter_map(|pt| rebase_point(pt, was, pos, turn))
            .collect();
    }
}

/// A carried arm's point `pt` rebased from the arm's old place `was` to its new one `pos`, its
/// offset, facing and aim turned with `turn` (`ArmBlockEntity.transform`); none when that leaves the
/// world's coordinates.
fn rebase_point(
    pt: &Point,
    was: [i32; 3],
    pos: [i32; 3],
    turn: create_engine::contraption::Transform,
) -> Option<Point> {
    let offset = turn.checked_vec(checked_sub(pt.pos, was)?)?;
    Some(Point {
        pos: checked_add(pos, offset)?,
        kind: turned_kind(pt.kind, |d| turn.dir(d)),
        facing: pt.facing.map(|f| turn.dir(f)),
    })
}

/// The block an `EjectorTriggerPacket` names: exactly its three little-endian coordinates.
fn ejector_trigger_pos(data: &[u8]) -> Option<[i32; 3]> {
    let (chunks, rest) = data.as_chunks::<4>();
    let ([x, y, z], []) = (chunks, rest) else {
        return None;
    };
    Some([x, y, z].map(|b| i32::from_le_bytes(*b)))
}

/// An arm as its block entity saves it (`ArmState`): x, y, z, its phase, index, progress, power, selection,
/// held count, input count, then each point's offset from it, kind and facing; its held item
/// and goggles, and where points that aim by their block's state did last.
fn arm_to_tag(p: [i32; 3], a: &arm::Arm) -> Compound {
    // A point whose offset from the arm overflows is not saved.
    let mut types = Compound::new();
    let mut aims = Compound::new();
    let mut index = 0;
    let mut entry = |pt: &Point| {
        let d = checked_sub(pt.pos, p)?;
        if let Kind::Addon { block, .. } = pt.kind {
            types.insert(index.to_string().as_str().into(), Tag::String(block.into()));
        }
        if let Some(aim) = aim_by_state(pt.kind) {
            let v = aim.vec();
            let bits = [v.x, v.y, v.z].map(|v| v.to_bits() as i32);
            aims.insert(
                index.to_string().as_str().into(),
                Tag::IntArray(bits.into()),
            );
        }
        index += 1;
        Some([
            d[0],
            d[1],
            d[2],
            i32::from(pt.kind.index()),
            pt.facing.map_or(-1, Dir::index),
        ])
    };
    let inputs: Vec<[i32; 5]> = a.inputs.iter().filter_map(&mut entry).collect();
    let outputs: Vec<[i32; 5]> = a.outputs.iter().filter_map(entry).collect();
    let mut v = vec![
        p[0],
        p[1],
        p[2],
        i32::from(a.phase.index()),
        a.index,
        a.progress.to_bits() as i32,
        i32::from(a.powered),
        a.selection as i32,
        i32::from(a.held.as_ref().map_or(0, |h| h.1)),
        inputs.len() as i32,
    ];
    v.extend(inputs.into_iter().chain(outputs).flatten());
    let mut c = Compound::new();
    c.insert("v".into(), Tag::IntArray(v));
    if !types.is_empty() {
        c.insert("PointTypes".into(), Tag::Compound(types));
    }
    if !aims.is_empty() {
        c.insert("PointAims".into(), Tag::Compound(aims));
    }
    let held = a.held.as_ref().map_or("", |h| h.0.as_str());
    c.insert("held".into(), names::saved(held));
    if a.goggles {
        c.insert("Goggles".into(), Tag::Byte(1));
    }
    c
}

/// `ArmBlockEntity.write` (`InteractionPoints`, `Phase`, `Powered`, `HeldItem`,
/// `TargetPointIndex`, `MovementProgress`, the selection mode) and `EjectorBlockEntity.write`
/// (`HorizontalDistance`, `VerticalDistance`, `Powered`, `State`, `Lid`, `LaunchedItems`, the
/// stack size) of column `chunk`'s arms and ejectors.
fn arms_to_nbt(dim: usize, chunk: [i32; 2], out: &mut crate::glue::entity_data::Entities) {
    let Some((arms, ejectors)) = with_world(|w| {
        let d = &w.dims[dim];
        let ejectors: Vec<([i32; 3], ejector::Ejector)> = d
            .ejectors
            .iter()
            .filter(|(p, _)| (p[0] >> 4, p[2] >> 4) == (chunk[0], chunk[1]))
            .map(|(p, e)| (*p, e.clone()))
            .collect();
        (d.arms.column(chunk[0], chunk[1]), ejectors)
    }) else {
        return;
    };
    for (p, a) in arms {
        out.entry(p)
            .or_default()
            .insert(ARM_STATE.into(), Tag::Compound(arm_to_tag(p, &a)));
    }
    for (p, e) in ejectors {
        out.entry(p)
            .or_default()
            .insert(EJECTOR_STATE.into(), Tag::Compound(ejector_to_tag(p, &e)));
    }
}

/// `EjectorBlockEntity.write` for one ejector: its position, target, state, lid, powered flag
/// and stack size, each stack in flight's tick and count, its item, and the scan's early target
/// (`EarlyTarget`, `EarlyTargetPos`, `EarlyTargetTime`).
fn ejector_to_tag(pos: [i32; 3], e: &ejector::Ejector) -> Compound {
    let mut v = vec![
        pos[0],
        pos[1],
        pos[2],
        e.launcher.h,
        e.launcher.v,
        i32::from(e.state.index()),
        e.lid.value.to_bits() as i32,
        i32::from(e.powered),
        i32::from(e.max_stack),
    ];
    for f in &e.flying {
        v.extend([f.time, i32::from(f.count)]);
    }
    let mut c = Compound::new();
    c.insert("v".into(), Tag::IntArray(v));
    let items = e.flying.iter().map(|f| names::saved(&f.item)).collect();
    c.insert("flying".into(), Tag::List(items));
    // `EarlyTarget`, `EarlyTargetPos` and `EarlyTargetTime`.
    if let Some(early) = e.early {
        let at = early.at.iter().map(|v| Tag::Double(v.to_bits())).collect();
        c.insert(
            "early".into(),
            Tag::Compound(Compound::from([
                ("pos".into(), Tag::IntArray(early.block.to_vec())),
                ("at".into(), Tag::List(at)),
                ("time".into(), Tag::Float(early.time.to_bits())),
            ])),
        );
    }
    c
}

/// The ejector every path reads (the save loader and the carry path) from its saved
/// `HorizontalDistance`, `VerticalDistance` (within `maxEjectorDistance`) and stack size (0 to 64).
fn ejector_of(horizontal: i32, vertical: i32, max_stack: i32) -> ejector::Ejector {
    let mut e = ejector::Ejector {
        launcher: ejector::Launcher::new(horizontal, vertical),
        ..Default::default()
    };
    e.launcher.clamp(config::rules().max_ejector_distance);
    e.max_stack = max_stack.clamp(0, 64) as u8;
    e
}

/// What [`ejector_to_tag`] wrote: the ejector's position and the ejector.
fn ejector_from_tag(c: &Compound) -> Option<([i32; 3], ejector::Ejector)> {
    let Some(Tag::IntArray(v)) = c.get(&"v".into()) else {
        return None;
    };
    if v.len() < 9 {
        return None;
    }
    let pos = [v[0], v[1], v[2]];
    let mut e = ejector_of(v[3], v[4], v[8]);
    e.state = ejector::State::from_index(v[5].clamp(0, 2) as u8);
    let lid = unit_f32(crate::glue::f32_from_int_bits(v[6]));
    e.lid.value = lid;
    e.lid.previous = lid;
    e.lid.target = lid;
    e.powered = v[7] != 0;
    let items: Vec<String> = match c.get(&"flying".into()) {
        Some(Tag::List(l)) => l
            .iter()
            .map(|t| names::read(Some(t)).unwrap_or_default())
            .collect(),
        _ => Vec::new(),
    };
    let flying = crate::glue::records::<2, _>(&v[9..])?;
    for (f, item) in flying.iter().zip(items) {
        let id = e.next_id;
        e.next_id += 1;
        e.flying.push(ejector::Flying {
            id,
            time: f[0],
            item,
            count: f[1].clamp(1, 64) as u8,
        });
    }
    if let Some(Tag::Compound(c)) = c.get(&"early".into()) {
        let block = match c.get(&"pos".into()) {
            Some(Tag::IntArray(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
            _ => None,
        };
        let at: Vec<f64> = match c.get(&"at".into()) {
            Some(Tag::List(l)) => l
                .iter()
                .filter_map(|t| match t {
                    Tag::Double(b) => Some(f64::from_bits(*b)).filter(|v| v.is_finite()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let time = match c.get(&"time".into()) {
            Some(Tag::Float(b)) => Some(f32::from_bits(*b)).filter(|t| t.is_finite()),
            _ => None,
        };
        let at: Option<[f64; 3]> = at[..].try_into().ok();
        if let (Some(block), Some(time), Some(at)) = (block, time, at) {
            e.early = Some(ejector::Early { at, block, time });
        }
    }
    Some((pos, e))
}

/// An arm that has done nothing yet, with the goggles its block entity data has.
pub(super) fn resting(data: &Compound, ceiling: bool) -> arm::Arm {
    let mut a = arm::Arm::new(ceiling);
    if let Some(Tag::Compound(saved)) = data.get(&ARM_STATE.into()) {
        a.goggles = matches!(saved.get(&"Goggles".into()), Some(Tag::Byte(1)));
    }
    a
}

/// What [`arm_to_tag`] wrote: the arm's position and the arm.
pub(super) fn arm_from_tag(c: &Compound) -> Option<([i32; 3], arm::Arm)> {
    let text = |t: Option<&Tag>| match t {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => String::new(),
    };
    let Some(Tag::IntArray(v)) = c.get(&"v".into()) else {
        return None;
    };
    if v.len() < 10 {
        return None;
    }
    let pos = [v[0], v[1], v[2]];
    let mut a = arm::Arm::new(false);
    a.phase = arm::Phase::from_index(v[3].clamp(0, 4) as u8);
    a.goggles = matches!(c.get(&"Goggles".into()), Some(Tag::Byte(1)));
    a.index = v[4];
    a.progress = unit_f32(crate::glue::f32_from_int_bits(v[5]));
    a.powered = v[6] != 0;
    a.selection = match v[7] {
        1 => arm::Selection::ForcedRoundRobin,
        2 => arm::Selection::PreferFirst,
        _ => arm::Selection::RoundRobin,
    };
    let held = names::read(c.get(&"held".into())).unwrap_or_default();
    let n = v[8].clamp(0, 64) as u8;
    a.held = (!held.is_empty() && n > 0).then_some((held, n));
    let inputs = v[9].max(0) as usize;
    let saved = crate::glue::records::<5, _>(&v[10..])?;
    let target = usize::try_from(a.index)
        .ok()
        .and_then(|index| match a.phase {
            arm::Phase::MoveToInput if index < inputs => Some(index),
            arm::Phase::MoveToOutput => inputs.checked_add(index),
            _ => None,
        });
    a.index = -1;
    for (i, pt) in saved.iter().enumerate() {
        let kind = if pt[3] == i32::from(u8::MAX) {
            let Some(Tag::Compound(types)) = c.get(&"PointTypes".into()) else {
                continue;
            };
            let key = i.to_string();
            let entry = addon::registered(&text(types.get(&key.as_str().into())));
            entry.map(|entry| {
                let by_state = entry.1.offset_by_state.is_some();
                let aim = by_state.then(|| saved_aim(c, &key)).flatten();
                with_aim(addon_kind(entry), aim)
            })
        } else {
            u8::try_from(pt[3]).ok().and_then(Kind::from_index)
        };
        let Some(kind) = kind else {
            continue;
        };
        if i < inputs && kind.deposit_only() {
            continue;
        }
        // A point whose offset leaves the world's coordinates is skipped.
        let Some(at) = checked_add(pos, [pt[0], pt[1], pt[2]]) else {
            continue;
        };
        let point = Point {
            pos: at,
            kind,
            facing: Dir::from_index(pt[4]),
        };
        let points = if i < inputs {
            &mut a.inputs
        } else {
            &mut a.outputs
        };
        if target == Some(i) {
            a.index = points.len() as i32;
        }
        points.push(point);
    }
    Some((pos, a))
}

/// Where point `index` of a saved arm aimed by its block's state ([`arm_to_tag`]).
fn saved_aim(arm: &Compound, index: &str) -> Option<create_engine::arm::Offset> {
    let Some(Tag::Compound(aims)) = arm.get(&"PointAims".into()) else {
        return None;
    };
    let Some(Tag::IntArray(bits)) = aims.get(&index.into()) else {
        return None;
    };
    let bits: [i32; 3] = bits.as_slice().try_into().ok()?;
    create_engine::arm::Offset::from_local(bits.map(|b| f32::from_bits(b as u32)))
}

/// What a print turned by `turn` keeps of an arm's `ArmState` (`ArmBlockEntity.writeSafe`,
/// `transform`).
pub(in crate::glue) fn printed_arm(
    saved: &Compound,
    turn: create_engine::printed::Turn,
) -> Compound {
    let range = config::rules().mechanical_arm_range;
    let mut a = arm_from_tag(saved).map(|(was, a)| (was, a.printed(was, range)));
    if let Some((was, a)) = &mut a {
        for p in a.inputs.iter_mut().chain(&mut a.outputs) {
            let offset = std::array::from_fn(|i| p.pos[i].wrapping_sub(was[i]));
            p.pos = turn.offset(offset);
            p.facing = p.facing.map(|f| turn.dir(f));
            p.kind = turned_kind(p.kind, |d| turn.dir(d));
        }
    }
    let a = a.map_or_else(|| arm::Arm::new(false), |(_, a)| a);
    arm_to_tag([0; 3], &a)
}

/// What a print keeps of an ejector's `EjectorState` (`EjectorBlockEntity.writeSafe`).
pub(in crate::glue) fn printed_ejector(saved: &Compound) -> Compound {
    let e = ejector_from_tag(saved).map(|(_, e)| e).unwrap_or_default();
    ejector_to_tag([0; 3], &e.printed(config::rules().max_ejector_distance))
}

/// The `arms` and `ejectors` an older version saved with the column, waiting for their blocks.
fn arms_from_nbt(dim: usize, data: &Compound) {
    let mut arms = Vec::new();
    if let Some(Tag::List(list)) = data.get(&"arms".into()) {
        for t in list {
            let Tag::Compound(c) = t else { continue };
            arms.extend(arm_from_tag(c));
        }
    }
    let mut ejectors = Vec::new();
    if let Some(Tag::List(list)) = data.get(&"ejectors".into()) {
        for t in list {
            let Tag::Compound(c) = t else { continue };
            ejectors.extend(ejector_from_tag(c));
        }
    }
    if arms.is_empty() && ejectors.is_empty() {
        return;
    }
    with_world(|w| {
        let d = &mut w.dims[dim];
        d.arms.saved.extend(arms);
        d.ejector_saved.extend(ejectors);
    });
}

pub(in crate::glue) const ARM_STATE: &str = "ArmState";
pub(in crate::glue) const EJECTOR_STATE: &str = "EjectorState";

thread_local! {
    /// The points each player chose with the arm item in hand (`ArmInteractionPointHandler`'s
    /// `currentSelection`, kept on the server here): each with whether it is an input (TAKE).
    static SELECTION: PerClient<(ChosenWith, Vec<(Point, bool)>)> = PerClient::default();
}

/// Whether `stack` is a mechanical arm.
fn is_arm_item(
    host: &dyn crate::platform::Host,
    stack: Option<&crate::platform::ItemStack>,
) -> bool {
    stack.is_some_and(|s| items::id_of(host, s) == "create:mechanical_arm")
}

/// `ArmInteractionPointHandler.rightClickingBlocksSelectsThem`: with the arm in the main hand,
/// a click on a block an arm can work with selects it, first as an input (a funnel, only ever
/// an output), and each click after swaps its mode; the action bar says which. The click is the
/// selection's, so no arm is placed. On a client it only keeps the arm from being placed there.
pub fn select_point(
    host: crate::platform::HostSide,
    event: &mut crate::platform::RightClickBlockEvent<'_>,
) -> crate::platform::Flow {
    let click = event.click;
    let selected = match host {
        crate::platform::HostSide::Client(host) => {
            let state = host
                .level(host.dimension())
                .and_then(|l| l.block_state(&*host, click.pos));
            let kind = state.and_then(|state| {
                super::super::client_state(&*host, state)
                    .and_then(|(block, _)| point_kind(block, || Some(state)))
                    .or_else(|| external_kind(&*host, state))
            });
            click.hand == crate::platform::Hand::Main
                && is_arm_item(&*host, click.stack)
                && kind.is_some()
        }
        crate::platform::HostSide::Server(host) => select_on_server(host, click),
    };
    if !selected {
        return crate::platform::Flow::Continue;
    }
    *event.cancellation_result = crate::platform::InteractionResult::Success;
    crate::platform::Flow::Cancel
}

/// `ArmBlock.useItemOn` with goggles: an arm without them puts them on (the goggles stay in
/// hand). Whether the click was taken.
fn put_on_goggles(
    host: &mut crate::platform::HostSide,
    event: &mut crate::platform::RightClickBlockEvent<'_>,
) -> bool {
    let click = event.click;
    if click.hand != crate::platform::Hand::Main {
        return false;
    }
    let taken = match host {
        crate::platform::HostSide::Client(h) => {
            let goggles = click
                .stack
                .is_some_and(|s| s.item().id(&**h) == Some("create:goggles"));
            let arm = h
                .level(h.dimension())
                .and_then(|l| l.block_state(&**h, click.pos))
                .and_then(|state| super::super::client_state(&**h, state))
                .map(|(block, _)| block)
                == Some(Block::MechanicalArm);
            goggles && arm && !super::client::arm_goggles(click.pos)
        }
        crate::platform::HostSide::Server(h) => {
            if !click
                .stack
                .is_some_and(|s| s.item().id(&**h) == Some("create:goggles"))
            {
                return false;
            }
            let dimension = click.dimension.key().id().to_string();
            let Some(mut lv) = ServerLevel::new(&mut **h, &dimension) else {
                return false;
            };
            let dim = lv.dim;
            let pos = click.pos;
            let put = with_world(|w| {
                let a = w.dims[dim].arms.arms.get_mut(&pos)?;
                if a.goggles {
                    return None;
                }
                a.goggles = true;
                w.mark_unsaved(dim, pos);
                Some(())
            })
            .flatten()
            .is_some();
            if put {
                let players = lv.watchers(pos);
                send_arms(&mut lv, &players, &[pos]);
            }
            put
        }
    };
    if taken {
        *event.cancellation_result = crate::platform::InteractionResult::Success;
    }
    taken
}

/// `select_point` on the server: true when the click selected a point.
fn select_on_server(host: &mut dyn ServerHost, click: &crate::platform::BlockClick<'_>) -> bool {
    if click.hand != crate::platform::Hand::Main || !is_arm_item(&*host, click.stack) {
        return false;
    }
    let dimension = click.dimension.key().id().to_owned();
    let Some(lv) = ServerLevel::new(host, &dimension) else {
        return false;
    };
    let Some(player) = lv.host.player(click.player) else {
        return false;
    };
    if player.entity().spectator(&*lv.host) == Some(true) {
        return false;
    }
    let Some(point) = arm_point(&lv, click.pos) else {
        return false;
    };
    // `state.getBlock().getName()`.
    let name_key = match lv.block_name(click.pos) {
        Some(name) => {
            let (ns, path) = name.split_once(':').unwrap_or(("minecraft", &name));
            format!("block.{ns}.{path}")
        }
        None => return false,
    };
    // `cycleMode`: a new point starts as an output and turns at once; a deposit-only point
    // stays an output.
    let Some(with) = ChosenWith::held(&*lv.host, player) else {
        return false;
    };
    let before = SELECTION.with(|s| s.get(player));
    let mut points = before
        .filter(|(w, _)| *w == with)
        .map_or_else(Vec::new, |(_, points)| points);
    let take = point.select(&mut points);
    SELECTION.with(|s| s.set(player, (with, points)));
    send_selection(lv.host, player);
    let (key, color) = if take {
        ("create.mechanical_arm.extract_from", "#7FCDE0")
    } else {
        ("create.mechanical_arm.deposit_to", "#DDC166")
    };
    let name = coloured(
        crate::platform::Text::translate(name_key, Vec::new()),
        "white",
    );
    let line = coloured(crate::platform::Text::translate(key, vec![name]), color);
    let _ = player.action_bar(&mut *lv.host, line);
    true
}

/// The arm points the player chose, to their client, which outlines them while the arm is in
/// hand (`ArmInteractionPointHandler.drawOutlines`).
pub const POINTS: &str = "create:arm_points";

fn send_selection(host: &mut dyn ServerHost, player: PlayerRef) {
    let chosen = SELECTION.with(|s| s.get(player));
    let list: Vec<([i32; 3], bool)> = chosen
        .iter()
        .flat_map(|(_, points)| points.iter().map(|(p, take)| (p.pos, *take)))
        .collect();
    let mut data = Vec::new();
    arm::encode_points(&mut data, &list);
    net::send_to_player(host, player, POINTS, &data);
}

/// `ArmInteractionPointHandler.tick` and `EjectorTargetHandler.tick`: what a player chose goes
/// once they put the item away, and a point no arm can use any more (`isValid`) goes from the
/// others; their client is told.
fn tick_choices(lv: &mut ServerLevel<'_>) {
    for player in lv.players() {
        if let Some((with, mut points)) = SELECTION.with(|s| s.get(player)) {
            let before = points.len();
            if with.still_held(&*lv.host, player) {
                points.retain_mut(|(p, _)| {
                    let now = arm_point(lv, p.pos).filter(|now| now.kind.same_type(p.kind));
                    now.map(|now| *p = now).is_some()
                });
            } else {
                points.clear();
            }
            let fewer = points.len() != before;
            SELECTION.with(|s| match points.is_empty() {
                true => drop(s.remove(player.uuid())),
                false => s.set(player, (with, points)),
            });
            if fewer {
                send_selection(lv.host, player);
            }
        }
        let target = EJECTOR_TARGET.with(|t| t.get(player));
        if target.is_some_and(|(with, _)| !with.still_held(&*lv.host, player)) {
            forget_ejector_target(lv.host, player);
        }
    }
}

/// `text` in colour `color`.
fn coloured(text: crate::platform::Text, color: &str) -> crate::platform::Text {
    let mut style = crate::platform::text::TextStyle::default();
    style.color = Some(color.into());
    text.with_style(style)
}

/// `ArmInteractionPointHandler.flushSettings` and `ArmPlacementPacket`: an arm a player places
/// takes the points they chose that lie within its range; the action bar counts them, or says
/// how many were out of range. The arm is saved for its block, which `Arms::placed` finds.
pub fn arm_placed(host: &mut dyn ServerHost, event: &crate::glue::subsystem::Placed) {
    let Some(placer) = event.placer else {
        return;
    };
    let Some(id) = super::super::states::id(event.state) else {
        return;
    };
    let Some((Block::MechanicalArm, info)) =
        with_world(|w| w.table.get(id).map(|(b, i)| (b, *i))).flatten()
    else {
        return;
    };
    let Some(player) = host
        .players()
        .server_players()
        .into_iter()
        .find(|p| p.entity() == placer)
    else {
        return;
    };
    let Some((_, mut chosen)) = SELECTION.with(|s| s.remove(player.uuid())) else {
        return;
    };
    send_selection(host, player);
    let pos = [event.pos.x, event.pos.y, event.pos.z];
    let before = chosen.len();
    let range = config::rules().mechanical_arm_range;
    chosen.retain(|(p, _)| arm::in_range(p.pos, pos, range));
    let removed = before - chosen.len();
    let inputs = chosen.iter().filter(|(_, take)| *take).count();
    let line = if removed > 0 {
        Some(coloured(
            crate::platform::Text::translate(
                "create.mechanical_arm.points_outside_range",
                vec![crate::platform::Text::literal(removed.to_string())],
            ),
            "red",
        ))
    } else {
        (!chosen.is_empty()).then(|| {
            coloured(
                crate::platform::Text::translate(
                    "create.mechanical_arm.summary",
                    vec![
                        crate::platform::Text::literal(inputs.to_string()),
                        crate::platform::Text::literal((chosen.len() - inputs).to_string()),
                    ],
                ),
                "white",
            )
        })
    };
    if let Some(line) = line {
        let _ = player.action_bar(host, line);
    }
    let Some(dim) = placer.level(&*host).and_then(|l| {
        l.dimension()
            .id(&*host)
            .and_then(super::super::world::level_index)
    }) else {
        return;
    };
    let (inputs, outputs): (Vec<_>, Vec<_>) = chosen.into_iter().partition(|(_, take)| *take);
    let mut arm = arm::Arm::new(info.ceiling);
    arm.set_points(
        pos,
        config::rules().mechanical_arm_range,
        inputs.into_iter().map(|(p, _)| p).collect(),
        outputs.into_iter().map(|(p, _)| p).collect(),
    );
    with_world(|w| {
        w.dims[dim].arms.saved.insert(pos, arm);
    });
}

/// The ejector target a player chose, to their client (none: empty), which outlines it and
/// draws the arc while the ejector is in hand.
pub const EJECTOR_TARGET_CHANNEL: &str = "create:ejector_target";

/// Create's default `maxEjectorDistance`.
const MAX_EJECTOR_DISTANCE: i32 = 32;

thread_local! {
    /// The block each player chose as the target of the next ejector they place
    /// (`EjectorTargetHandler.currentSelection`, kept on the server here).
    static EJECTOR_TARGET: PerClient<(ChosenWith, [i32; 3])> = PerClient::default();
    /// Ejectors just placed that turn to face their target once their block is there
    /// (`EjectorPlacementPacket.handle`), by level.
    static EJECTOR_FACING: std::cell::RefCell<Vec<(usize, [i32; 3], Dir)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// `player`'s ejector target is dropped, their client told. What it was.
fn forget_ejector_target(host: &mut dyn ServerHost, player: PlayerRef) -> Option<[i32; 3]> {
    let was = EJECTOR_TARGET.with(|t| t.remove(player.uuid()));
    net::send_to_player(host, player, EJECTOR_TARGET_CHANNEL, &[]);
    was.map(|(_, target)| target)
}

/// `EjectorTargetHandler.rightClickingBlocksSelectsThem`: sneaking with an ejector in the main
/// hand, a click on any block makes it the target of the next ejector placed. On a client it
/// only keeps the ejector from being placed there.
pub fn select_ejector_target(
    host: crate::platform::HostSide,
    event: &mut crate::platform::RightClickBlockEvent<'_>,
) -> crate::platform::Flow {
    let click = event.click;
    let is_ejector = |host: &dyn crate::platform::Host| {
        click.hand == crate::platform::Hand::Main
            && click
                .stack
                .is_some_and(|s| items::id_of(host, s) == "create:weighted_ejector")
            && host.player(click.player).is_some_and(|p| {
                crate::glue::items::sneaking(host, p) && p.entity().spectator(host) != Some(true)
            })
    };
    let selected = match host {
        crate::platform::HostSide::Client(host) => is_ejector(&*host),
        crate::platform::HostSide::Server(host) => {
            let selected = is_ejector(&*host);
            if selected
                && let Some(p) = host.player(click.player)
                && let Some(with) = ChosenWith::held(&*host, p)
            {
                EJECTOR_TARGET.with(|t| t.set(p, (with, click.pos)));
                let data: Vec<u8> = click.pos.iter().flat_map(|v| v.to_le_bytes()).collect();
                net::send_to_player(host, p, EJECTOR_TARGET_CHANNEL, &data);
                let line = coloured(
                    crate::platform::Text::translate(
                        "create.weighted_ejector.target_set",
                        Vec::new(),
                    ),
                    "gold",
                );
                let _ = p.action_bar(host, line);
            }
            selected
        }
    };
    if !selected {
        return crate::platform::Flow::Continue;
    }
    *event.cancellation_result = crate::platform::InteractionResult::Success;
    crate::platform::Flow::Cancel
}

/// `leftClickingBlocksDeselectsThem`: with the arm item in the main hand, a left click on a
/// chosen point drops it (`ArmInteractionPointHandler`); sneaking with an ejector, one on the
/// chosen target drops it (`EjectorTargetHandler`). The click is then taken: nothing is dug.
pub fn left_click(
    host: &mut dyn ServerHost,
    player: crate::platform::PlayerRef,
    pos: [i32; 3],
) -> crate::platform::Flow {
    let held = crate::glue::items::held(&*host, player, crate::platform::Hand::Main);
    if is_arm_item(&*host, held.as_ref()) {
        let removed = SELECTION.with(|s| {
            s.with(player.uuid(), |(_, points)| {
                let before = points.len();
                points.retain(|(p, _)| p.pos != pos);
                points.len() != before
            })
        });
        if removed == Some(true) {
            send_selection(host, player);
            return crate::platform::Flow::Cancel;
        }
        return crate::platform::Flow::Continue;
    }
    let ejector = held
        .as_ref()
        .is_some_and(|s| items::id_of(&*host, s) == "create:weighted_ejector");
    if ejector
        && crate::glue::items::sneaking(&*host, player)
        && EJECTOR_TARGET
            .with(|t| t.get(player))
            .is_some_and(|(_, target)| target == pos)
    {
        forget_ejector_target(host, player);
        return crate::platform::Flow::Cancel;
    }
    crate::platform::Flow::Continue
}

/// `EjectorTargetHandler.getValidTargetDirection`: the way an ejector at `pos` faces to throw
/// at `target`, straight along x or z within the maximum distance, not right above or below.
fn ejector_direction(pos: [i32; 3], target: [i32; 3]) -> Option<Dir> {
    let (dx, dz) = (
        i64::from(target[0]) - i64::from(pos[0]),
        i64::from(target[2]) - i64::from(pos[2]),
    );
    let max = i64::from(MAX_EJECTOR_DISTANCE);
    if (dx, dz) == (0, 0) || dx.abs() > max || dz.abs() > max {
        return None;
    }
    match (dx, dz) {
        (0, _) => Some(if dz < 0 { Dir::North } else { Dir::South }),
        (_, 0) => Some(if dx < 0 { Dir::West } else { Dir::East }),
        _ => None,
    }
}

/// `EjectorTargetHandler.flushSettings` and `EjectorPlacementPacket`: an ejector a player
/// places throws at the target they chose (it turns to face it) when that lies straight along
/// x or z within range; the action bar says where, or why not.
pub fn ejector_placed(host: &mut dyn ServerHost, event: &crate::glue::subsystem::Placed) {
    let Some(placer) = event.placer else {
        return;
    };
    let Some(id) = super::super::states::id(event.state) else {
        return;
    };
    let Some(Block::WeightedEjector) = with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten()
    else {
        return;
    };
    let Some(player) = host
        .players()
        .server_players()
        .into_iter()
        .find(|p| p.entity() == placer)
    else {
        return;
    };
    let pos = [event.pos.x, event.pos.y, event.pos.z];
    let target = forget_ejector_target(host, player);
    let direction = target.and_then(|t| ejector_direction(pos, t));
    let v = target.and_then(|t| t[1].checked_sub(pos[1]));
    let (Some(target), Some(direction), Some(v)) = (target, direction, v) else {
        let key = if target.is_none() {
            "create.weighted_ejector.no_target"
        } else {
            "create.weighted_ejector.target_not_valid"
        };
        let line = coloured(crate::platform::Text::translate(key, Vec::new()), "white");
        let _ = player.action_bar(host, line);
        return;
    };
    let line = coloured(
        crate::platform::Text::translate(
            "create.weighted_ejector.targeting",
            target
                .iter()
                .map(|v| crate::platform::Text::literal(v.to_string()))
                .collect(),
        ),
        "green",
    );
    let _ = player.action_bar(host, line);
    let Some(dim) = placer.level(&*host).and_then(|l| {
        l.dimension()
            .id(&*host)
            .and_then(super::super::world::level_index)
    }) else {
        return;
    };
    // Straight along one axis within range, so the distance is small.
    let h = (target[0].abs_diff(pos[0]) + target[2].abs_diff(pos[2])) as i32;
    let mut e = ejector::Ejector::default();
    e.set_target(h, v, config::rules().max_ejector_distance);
    with_world(|w| {
        w.dims[dim].ejector_saved.insert(pos, e);
    });
    EJECTOR_FACING.with_borrow_mut(|f| f.push((dim, pos, direction)));
}

/// Ejectors placed this tick turn to face their target.
pub(super) fn turn_placed_ejectors(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let due: Vec<([i32; 3], Dir)> = EJECTOR_FACING.with_borrow_mut(|f| {
        let (mine, rest): (Vec<_>, Vec<_>) = f.drain(..).partition(|(d, _, _)| *d == dim);
        *f = rest;
        mine.into_iter().map(|(_, p, d)| (p, d)).collect()
    });
    for (pos, facing) in due {
        if info_at(lv, pos).is_some_and(|(b, _)| b == Block::WeightedEjector) {
            lv.set_property(
                pos,
                "facing",
                super::super::kinetics::dir_name(facing),
                super::super::server::update_all(),
            );
        }
    }
}

#[cfg(test)]
mod ejector_save_tests {
    use super::*;

    /// An arm of a schematic's ghost (`ArmBlockEntity.read`, before it ticks).
    #[test]
    fn a_ghost_s_arm_rests_and_keeps_its_goggles() {
        let saved = Compound::from([("Goggles".into(), Tag::Byte(1))]);
        let data = Compound::from([(ARM_STATE.into(), Tag::Compound(saved))]);
        let a = resting(&data, true);
        assert!(a.goggles && a.ceiling && a.held.is_none());
        assert!(!resting(&Compound::new(), false).goggles);
    }

    /// A carried ejector and a saved one read their distances and stack size through one bound.
    #[test]
    fn carried_and_saved_ejectors_share_distance_and_stack_bounds() {
        for max in [i32::MIN, -1, 0, 4, 64, 65, i32::MAX] {
            let carried = ejector_of(i32::MAX, i32::MIN, max);
            let e = ejector::Ejector {
                max_stack: carried.max_stack,
                launcher: carried.launcher,
                ..Default::default()
            };
            let (_, saved) = ejector_from_tag(&ejector_to_tag([0, 8, 0], &e)).unwrap();
            assert_eq!(saved.max_stack, carried.max_stack);
            assert_eq!(saved.launcher, carried.launcher);
            assert_eq!(carried.max_stack, max.clamp(0, 64) as u8);
        }
    }

    #[test]
    fn an_ejectors_early_target_survives_a_reload() {
        // `EjectorBlockEntity.write`: `State`, `Lid`, `LaunchedItems`, and the obstacle scan's
        // `EarlyTarget`/`EarlyTargetPos`/`EarlyTargetTime` — e4's depot throw meets the casing
        // at [1, 8, 0] and 9.304945, and must still be there after the chunk loads.
        let mut e = ejector::Ejector {
            launcher: ejector::Launcher::new(1, 0),
            state: ejector::State::Charged,
            max_stack: 4,
            ..Default::default()
        };
        e.lid.value = 0.25;
        e.lid.previous = 0.25;
        e.lid.target = 0.25;
        e.early = Some(ejector::Early {
            at: [1.4971566682659168, 9.0625, 0.5000000000000001],
            block: [1, 8, 0],
            time: 9.304945,
        });
        e.flying.push(ejector::Flying {
            id: e.next_id,
            time: 3,
            item: "minecraft:iron_ingot".into(),
            count: 1,
        });
        let (pos, back) = ejector_from_tag(&ejector_to_tag([0, 8, 0], &e)).expect("saved");
        assert_eq!(pos, [0, 8, 0]);
        assert_eq!(back.early, e.early);
        assert_eq!(back.state, e.state);
        assert_eq!(back.max_stack, 4);
        assert_eq!(back.lid.value, 0.25);
        assert_eq!(back.flying.len(), 1);
        assert_eq!(back.flying[0].time, 3);
        assert_eq!(back.flying[0].item, "minecraft:iron_ingot");
        // An ejector saved before the scan's fields existed reads with no early target.
        let mut old = ejector_to_tag([0, 8, 0], &e);
        let mut v = match old.get(&"v".into()) {
            Some(Tag::IntArray(v)) => v.clone(),
            _ => unreachable!(),
        };
        v.truncate(9);
        old.insert("v".into(), Tag::IntArray(v));
        old.insert("early".into(), Tag::End);
        let (_, back) = ejector_from_tag(&old).expect("legacy save");
        assert_eq!(back.early, None);
    }
}

#[cfg(test)]
mod hardening_tests {
    use super::*;
    use create_engine::contraption::Transform;

    #[test]
    fn addon_points_move_only_what_fits_after_reload() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::HostTransaction;
        use arm::World as _;

        isolated_assembly(
            "glue::logistics::arms::hardening_tests::addon_points_move_only_what_fits_after_reload",
            || {
                let extra = [
                    ("kitchen:pot[ready=true]", 0),
                    ("kitchen:pot[ready=false]", 1),
                    ("cutting:slicer", 0),
                ];
                let (mut server, world) = TestServer::with_extra_states_and_items(
                    &extra,
                    &["minecraft:carrot"],
                    |registrar| {
                        registrar.block_key("kitchen:pot");
                        registrar.block_key("cutting:slicer");
                    },
                );
                server.whole_transactions = true;
                let output = addon::InteractionPoint::new(
                    |_, _| true,
                    |access, point, stack| {
                        let entity = access.host().block_entity(point.level, point.pos).unwrap();
                        if entity.item_slot(access.host(), 0).unwrap().is_some() {
                            return Some(stack);
                        }
                        let count = stack.count().min(2);
                        if let addon::Transfer::Commit(host) = access {
                            host.transaction(|host, tx| {
                                entity.set_item_slot(host, tx, 0, items::with_count(&stack, count))
                            })
                            .unwrap();
                        }
                        stack.shrink(count)
                    },
                );
                for block in ["no_namespace", "Bad:id", "minecraft:pot", "create:basin"] {
                    assert!(addon::register_point(block, output).is_err());
                }
                addon::register_point("cutting:slicer", output).unwrap();
                addon::register_point("kitchen:pot", output).unwrap();
                addon::register_point(
                    "kitchen:pot",
                    addon::InteractionPoint::new(
                        |_, properties| properties.contains(&("ready", "true")),
                        output.insert,
                    )
                    .with_input(addon::Input::new(
                        |_, _| 2,
                        |access, point, slot, amount| {
                            let entity = access.host().block_entity(point.level, point.pos)?;
                            let stack = entity.item_slot(access.host(), slot.into()).ok()??;
                            let count = stack.count().min(amount.into());
                            let extracted = items::with_count(&stack, count)?;
                            if let addon::Transfer::Commit(host) = access {
                                host.transaction(|host, tx| {
                                    entity.set_item_slot(host, tx, slot.into(), stack.shrink(count))
                                })
                                .ok()?;
                            }
                            Some(extracted)
                        },
                    )),
                )
                .unwrap();
                crate::glue::world::with_test_world(world, || {
                    let pos = [0, 64, 0];
                    let pot = [1, 64, 0];
                    let slicer = [-1, 64, 0];
                    server.container(pot, extra[0].0, 2);
                    server.container(slicer, extra[2].0, 1);
                    server.put_slot(pot, 1, Some(server.stack_of("minecraft:carrot", 5)));
                    let input = arm_point(&server.level(), pot).unwrap();
                    let output = arm_point(&server.level(), slicer).unwrap();
                    assert!(output.kind.deposit_only());
                    let mut machine = arm::Arm::new(false);
                    machine.set_points(pos, 5, vec![input, output], vec![output]);
                    let tag = arm_to_tag(pos, &machine);
                    let (_, mut loaded) = arm_from_tag(&tag).unwrap();
                    assert_eq!(loaded.inputs, [input]);
                    assert_eq!(loaded.outputs, [output]);
                    machine.inputs.push(point([0, 64, 1]));
                    machine.phase = arm::Phase::MoveToInput;
                    machine.index = 0;
                    let mut tag = arm_to_tag(pos, &machine);
                    let Some(Tag::Compound(types)) = tag.get_mut(&"PointTypes".into()) else {
                        panic!()
                    };
                    types.insert("0".into(), Tag::String("missing:pot".into()));
                    let (_, missing) = arm_from_tag(&tag).unwrap();
                    assert_eq!(missing.inputs, [point([0, 64, 1])]);
                    assert!(missing.target().is_none());
                    assert_eq!(missing.outputs, [output]);
                    server.place(pot, extra[1].0);
                    assert!(arm_point(&server.level(), pot).is_none());
                    server.place(pot, extra[2].0);
                    assert!(
                        !ArmWorld {
                            lv: &mut server.level()
                        }
                        .valid(&mut input.clone())
                    );
                    server.place(pot, extra[0].0);
                    let mut level = server.level();
                    let mut world = ArmWorld { lv: &mut level };
                    for _ in 0..4 {
                        loaded.tick(pos, 256.0, &mut world);
                    }
                    assert_eq!(loaded.phase, arm::Phase::MoveToInput);
                    assert_eq!(slot_at(world.lv, pot, 1).unwrap().1, 5);
                    assert!(slot_at(world.lv, slicer, 0).is_none());
                    for _ in 0..4 {
                        loaded.tick(pos, 256.0, &mut world);
                    }
                    assert_eq!(loaded.held, Some(("minecraft:carrot".into(), 2)));
                    for _ in 0..24 {
                        loaded.tick(pos, 256.0, &mut world);
                    }
                    assert!(loaded.held.is_none());
                    assert_eq!(slot_at(world.lv, pot, 1).unwrap().1, 3);
                    assert_eq!(
                        slot_at(world.lv, slicer, 0),
                        Some(("minecraft:carrot".into(), 2))
                    );
                });
            },
        );
    }

    #[test]
    fn addon_insert_zero_count_and_oversized_counts_clamp() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use arm::World as _;

        isolated_assembly(
            "glue::logistics::arms::hardening_tests::addon_insert_zero_count_and_oversized_counts_clamp",
            || {
                const EXTRA: [(&str, u16); 4] = [
                    ("test:zero_accept", 0),
                    ("test:oversized_same", 0),
                    ("test:oversized_extract", 0),
                    ("test:container_replace", 0),
                ];
                let (mut server, world) = TestServer::with_extra_states_and_items(
                    &EXTRA,
                    &["minecraft:carrot", "minecraft:bucket"],
                    |registrar| {
                        for (name, _) in EXTRA {
                            registrar.block_key(name.split('[').next().unwrap());
                        }
                    },
                );
                assert!(addon::registered("kitchen:pot").is_none());
                addon::register_point(
                    "test:zero_accept",
                    addon::InteractionPoint::new(
                        |_, _| true,
                        |_, _, mut stack| {
                            if stack.set_count(0).is_ok() {
                                Some(stack)
                            } else {
                                None
                            }
                        },
                    ),
                )
                .unwrap();
                addon::register_point(
                    "test:oversized_same",
                    addon::InteractionPoint::new(
                        |_, _| true,
                        |access, _, stack| {
                            if let addon::Transfer::Commit(_) = access {
                                items::with_count(&stack, stack.count() + 3)
                            } else {
                                None
                            }
                        },
                    ),
                )
                .unwrap();
                addon::register_point(
                    "test:oversized_extract",
                    addon::InteractionPoint::new(|_, _| true, |_, _, _| None).with_input(
                        addon::Input::new(
                            |_, _| 1,
                            |access, _, _, amount| {
                                let n = match access {
                                    addon::Transfer::Simulate(_) => u32::from(amount),
                                    addon::Transfer::Commit(_) => u32::from(amount) + 5,
                                };
                                items::stack_of(access.host(), "minecraft:carrot", n)
                            },
                        ),
                    ),
                )
                .unwrap();
                addon::register_point(
                    "test:container_replace",
                    addon::InteractionPoint::new(
                        |_, _| true,
                        // A replacement item either way: simulated, the whole stack went in.
                        |access, _, _| {
                            let host = access.host();
                            let limit = u32::from(items::stack_limit(host, "minecraft:bucket"));
                            items::stack_of(host, "minecraft:bucket", limit + 5)
                                .or_else(|| items::stack_of(host, "minecraft:bucket", limit))
                        },
                    ),
                )
                .unwrap();

                crate::glue::world::with_test_world(world, || {
                    let zero_pos = [1, 64, 0];
                    let same_pos = [2, 64, 0];
                    let ext_pos = [3, 64, 0];
                    let box_pos = [4, 64, 0];
                    server.place(zero_pos, "test:zero_accept");
                    server.place(same_pos, "test:oversized_same");
                    server.place(ext_pos, "test:oversized_extract");
                    server.place(box_pos, "test:container_replace");

                    let zero_pt = arm_point(&server.level(), zero_pos).unwrap();
                    let same_pt = arm_point(&server.level(), same_pos).unwrap();
                    let ext_pt = arm_point(&server.level(), ext_pos).unwrap();
                    let box_pt = arm_point(&server.level(), box_pos).unwrap();
                    let bucket_limit = items::stack_limit(&server, "minecraft:bucket");

                    let mut level = server.level();
                    let mut aw = ArmWorld { lv: &mut level };
                    assert_eq!(aw.insert(&zero_pt, "minecraft:carrot", 2, false), None);
                    assert_eq!(
                        aw.insert(&same_pt, "minecraft:carrot", 2, false),
                        Some(("minecraft:carrot".into(), 2))
                    );
                    assert_eq!(
                        aw.extract(&ext_pt, 0, 2, false),
                        Some(("minecraft:carrot".into(), 2))
                    );
                    // `getDistributableAmount`: another item handed back on simulate takes it all.
                    assert_eq!(aw.insert(&box_pt, "minecraft:carrot", 1, true), None);
                    let replaced = aw.insert(&box_pt, "minecraft:carrot", 1, false);
                    assert!(
                        matches!(replaced, Some((ref k, n)) if k == "minecraft:bucket" && n <= bucket_limit && n >= 1),
                        "{replaced:?}"
                    );
                    // So `searchForDestination` picks it, and the delivery swaps the held stack.
                    let arm_pos = [4, 64, 2];
                    let mut machine = arm::Arm::new(false);
                    machine.set_points(arm_pos, 5, Vec::new(), vec![box_pt]);
                    machine.held = Some(("minecraft:carrot".into(), 1));
                    machine.phase = arm::Phase::SearchOutputs;
                    machine.progress = 1.0;
                    for _ in 0..12 {
                        machine.tick(arm_pos, 256.0, &mut aw);
                        if machine.phase == arm::Phase::MoveToOutput {
                            break;
                        }
                    }
                    assert_eq!(machine.phase, arm::Phase::MoveToOutput);
                    assert_eq!(machine.target(), Some(&box_pt));
                    for _ in 0..8 {
                        machine.tick(arm_pos, 256.0, &mut aw);
                    }
                    assert!(
                        matches!(machine.held, Some((ref k, _)) if k == "minecraft:bucket"),
                        "{:?}",
                        machine.held
                    );
                });
            },
        );
    }

    #[test]
    fn carried_arm_keeps_and_rebases_addon_points() {
        use crate::glue::subsystem::Subsystem as _;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::logistics::arms::hardening_tests::carried_arm_keeps_and_rebases_addon_points",
            || {
                let extra = [("test:pot", 0), ("test:slicer", 0)];
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |registrar| {
                    registrar.block_key("test:pot");
                    registrar.block_key("test:slicer");
                });
                let point = addon::InteractionPoint::new(|_, _| true, |_, _, _| None)
                    .with_input(addon::Input::new(|_, _| 1, |_, _, _, _| None));
                addon::register_point("test:pot", point).unwrap();
                addon::register_point(
                    "test:slicer",
                    addon::InteractionPoint::new(point.can_create, point.insert),
                )
                .unwrap();

                crate::glue::world::with_test_world(world, || {
                    let origin = [1, 64, 1];
                    let moved = [10, 64, 10];
                    let pot = [3, 64, 1];
                    let slicer = [1, 64, 3];
                    server.place(pot, "test:pot");
                    server.place(slicer, "test:slicer");
                    let input = arm_point(&server.level(), pot).unwrap();
                    let output = arm_point(&server.level(), slicer).unwrap();

                    with_world(|w| {
                        w.dims[0].arms.placed(origin, false);
                        w.dims[0]
                            .arms
                            .set_points(origin, 5, vec![input], vec![output]);
                        w.dims[0].arms.arms.get_mut(&origin).unwrap().held =
                            Some(("minecraft:carrot".into(), 2));
                    });
                    let mut carried = Compound::new();
                    let mut level = server.level();
                    Arms.carry_out(&mut level, origin, Block::MechanicalArm, &mut carried);
                    let Some(Tag::Compound(c)) = carried.get(&CARRIED_ARM.into()) else {
                        panic!("no carried arm: {carried:?}");
                    };
                    let (_, tagged) = arm_from_tag(c).unwrap();
                    assert_eq!(tagged.held, Some(("minecraft:carrot".into(), 2)));
                    // Carrying out only takes the held stack; the arm's entry, points and all,
                    // stays until its block leaves, so an arm that stays keeps them.
                    let stayed = with_world(|w| w.dims[0].arms.arms.get(&origin).cloned())
                        .flatten()
                        .unwrap();
                    assert_eq!(stayed.held, None);
                    assert_eq!(stayed.inputs, vec![input]);
                    assert_eq!(stayed.outputs, vec![output]);
                    // Its block leaving clears the entry and drops nothing: the stack rides along.
                    assert_eq!(with_world(|w| w.dims[0].arms.removed(origin)), Some(None));
                    assert_eq!(
                        with_world(|w| w.dims[0].arms.arms.contains_key(&origin)),
                        Some(false)
                    );

                    let quarter = Transform::from_place(|e| [-e[2], e[1], e[0]]);
                    with_world(|w| w.dims[0].arms.placed(moved, false));
                    Arms.carry_in(&mut level, moved, Block::MechanicalArm, &carried, quarter);
                    let rebased = with_world(|w| w.dims[0].arms.arms.get(&moved).cloned())
                        .flatten()
                        .unwrap();
                    assert_eq!(rebased.held, Some(("minecraft:carrot".into(), 2)));
                    assert_eq!(
                        rebased.inputs,
                        vec![Point {
                            pos: [10, 64, 12],
                            kind: input.kind,
                            facing: None,
                        }]
                    );
                    assert_eq!(
                        rebased.outputs,
                        vec![Point {
                            pos: [8, 64, 10],
                            kind: output.kind,
                            facing: None,
                        }]
                    );
                });
            },
        );
    }

    #[test]
    fn addon_point_offset_aims_and_survives_saving() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use create_engine::math::Vec3;

        isolated_assembly(
            "glue::logistics::arms::hardening_tests::addon_point_offset_aims_and_survives_saving",
            || {
                let (mut server, world) =
                    TestServer::with_extra_states(&[], &[("kitchen:board", 0)], |registrar| {
                        registrar.block_key("kitchen:board");
                    });
                let offset = [0.5, 1.0 / 16.0, 0.5];
                let point =
                    addon::InteractionPoint::new(|_, _| true, |_, _, _| None).with_offset(offset);
                addon::register_point("kitchen:board", point).unwrap();

                crate::glue::world::with_test_world(world, || {
                    let pos = [2, 64, 3];
                    server.place(pos, "kitchen:board");
                    let at = arm_point(&server.level(), pos).expect("registered addon point");
                    assert_eq!(
                        at.interaction(),
                        (Vec3::new(2.5, 64.0 + 1.0 / 16.0, 3.5), Dir::Down)
                    );
                    let arm_pos = [2, 64, 0];
                    let aimed = arm::Angles::of(arm_pos, &at, false);
                    let centred = Point {
                        kind: Kind::Addon {
                            block: "kitchen:board",
                            deposit_only: true,
                            top_face: false,
                            offset: None,
                        },
                        ..at
                    };
                    assert_ne!(aimed, arm::Angles::of(arm_pos, &centred, false));

                    // A refused replacement keeps the earlier registration.
                    assert_eq!(
                        addon::register_point("kitchen:board", point.with_offset([0.5, 2.5, 0.5])),
                        Err(addon::RegisterPointError::InvalidOffset)
                    );
                    assert_eq!(
                        addon::registered("kitchen:board").unwrap().1.offset,
                        Some(offset)
                    );

                    // Saved points reload through the registration and keep the offset.
                    let mut machine = arm::Arm::new(false);
                    machine.set_points(arm_pos, 5, Vec::new(), vec![at]);
                    let (_, saved) = arm_from_tag(&arm_to_tag(arm_pos, &machine)).unwrap();
                    assert_eq!(saved.outputs, vec![at]);
                });
            },
        );
    }

    /// `ArmInteractionPoint.getInteractionPositionVector` of a point that reads its `cachedState`:
    /// the arm goes by the state the block has now, and by the saved one turned with a structure or
    /// a print until it has looked.
    #[test]
    fn an_addon_point_s_aim_follows_its_block_s_state() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use arm::World as _;
        use create_engine::printed::Turn;
        use create_engine::schematic::Rotation;

        isolated_assembly(
            "glue::logistics::arms::hardening_tests::an_addon_point_s_aim_follows_its_block_s_state",
            || {
                const STATES: [(&str, u16); 4] = [
                    ("kitchen:rack[facing=north]", 0),
                    ("kitchen:rack[facing=east]", 1),
                    ("kitchen:rack[facing=up]", 2),
                    ("kitchen:rack[facing=down]", 3),
                ];
                const NORTH: [f32; 3] = [0.5, 0.0625, 0.125];
                const EAST: [f32; 3] = [0.875, 0.0625, 0.5];
                const FIXED: [f32; 3] = [0.25, 1.0, 0.5];
                let (mut s, world) = TestServer::with_extra_states(&[], &STATES, |r| {
                    r.block_key("kitchen:rack");
                });
                let rack = addon::InteractionPoint::new(|_, _| true, |_, _, _| None)
                    .with_offset(FIXED)
                    .with_offset_by_state(|_, properties| match properties {
                        [("facing", "north")] => NORTH,
                        [("facing", "east")] => EAST,
                        [("facing", "up")] => [0.5, 9.0, 0.5],
                        _ => panic!("the addon's own mistake"),
                    });
                addon::register_point("kitchen:rack", rack).unwrap();
                crate::glue::world::with_test_world(world, || {
                    let (pos, arm_pos) = ([2, 64, 3], [2, 64, 0]);
                    let aim = |p: &Point| {
                        let at = p.interaction().0;
                        [at.x, at.y, at.z]
                    };
                    let on = |pos: [i32; 3], by: [f32; 3]| -> [f32; 3] {
                        std::array::from_fn(|i| pos[i] as f32 + by[i])
                    };
                    let put = |s: &mut TestServer, state: usize| {
                        s.place(pos, STATES[state].0);
                        arm_point(&s.level(), pos)
                    };
                    let north = put(&mut s, 0).unwrap();
                    assert_eq!(aim(&north), on(pos, NORTH));

                    let mut arm = arm::Arm::new(false);
                    arm.set_points(arm_pos, 5, Vec::new(), vec![north]);
                    let saved = arm_to_tag(arm_pos, &arm);
                    assert_eq!(arm_from_tag(&saved).unwrap().1.outputs, [north]);

                    // Turned with what it is on, by a structure or a print.
                    let quarter = Transform::from_place(|e| [-e[2], e[1], e[0]]);
                    let moved = rebase_point(&north, arm_pos, [0; 3], quarter).unwrap();
                    assert_eq!(aim(&moved), on([-3, 0, 0], EAST));
                    let turn = Turn {
                        rotation: Rotation::Clockwise90,
                        ..Turn::default()
                    };
                    let (_, print) = arm_from_tag(&printed_arm(&saved, turn)).unwrap();
                    assert_eq!(aim(&print.outputs[0]), on([-3, 0, 0], EAST));

                    // Its block turned under it: the same point, aimed anew.
                    let east = put(&mut s, 1).unwrap();
                    let mut kept = north;
                    assert!(ArmWorld { lv: &mut s.level() }.valid(&mut kept));
                    assert_eq!((kept, aim(&kept)), (east, on(pos, EAST)));
                    // An aim out of range, and no answer, leave the fixed one.
                    for state in [2, 3] {
                        let p = put(&mut s, state).unwrap();
                        assert_eq!(aim(&p), on(pos, FIXED), "{}", STATES[state].0);
                    }
                    assert_eq!(put(&mut s, 0), None, "it panicked: dropped");

                    // A fixed offset is along the world's axes, as it was.
                    addon::register_point("kitchen:rack", rack.with_offset(NORTH)).unwrap();
                });
                let fixed = Point {
                    kind: addon_kind(("kitchen:rack", rack.with_offset(NORTH))),
                    ..point([0, 0, 3])
                };
                let quarter = Transform::from_place(|e| [-e[2], e[1], e[0]]);
                let moved = rebase_point(&fixed, [0; 3], [0; 3], quarter).unwrap();
                assert_eq!(moved.kind, fixed.kind);
            },
        );
    }

    #[test]
    fn only_creates_saw_and_deployer_are_arm_points() {
        use crate::glue::states;
        use crate::glue::trains::test_server::{DEPLOYER, TestServer, isolated_assembly};

        isolated_assembly(
            "glue::logistics::arms::hardening_tests::only_creates_saw_and_deployer_are_arm_points",
            || {
                let extra = [
                    (
                        "create:mechanical_saw[axis_along_first=false,facing=up,flipped=false]",
                        0,
                    ),
                    (
                        "addon:saw[axis_along_first=false,facing=up,flipped=false]",
                        0,
                    ),
                    ("addon:deployer[axis_along_first=false,facing=down]", 0),
                ];
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |registrar| {
                    states::add_alias(registrar, "addon:saw", Block::MechanicalSaw).unwrap();
                    states::add_alias(registrar, "addon:deployer", Block::Deployer).unwrap();
                });
                crate::glue::world::with_test_world(world, || {
                    for (pos, name, expected) in [
                        ([0, 64, 0], extra[0].0, Some(Kind::Saw)),
                        ([3, 64, 0], extra[1].0, None),
                        ([6, 64, 0], DEPLOYER, Some(Kind::Deployer)),
                        ([9, 64, 0], extra[2].0, None),
                    ] {
                        crate::glue::deployer_clicks::place(&mut server, pos, name);
                        let saved = create_engine::kinetics::SavedKineticState {
                            speed: 32.0,
                            sequence: None,
                            source: None,
                            network: None,
                            needs_speed_update: false,
                            through: None,
                        };
                        assert_eq!(
                            with_world(|world| world.restore_kinetic_state(0, pos, saved)),
                            Some(true)
                        );
                        assert_eq!(
                            arm_point(&server.level(), pos).map(|point| point.kind),
                            expected,
                            "{name}"
                        );
                    }
                });
            },
        );
    }

    #[test]
    fn only_creates_blaze_burner_is_an_arm_point() {
        use crate::glue::states;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::logistics::arms::hardening_tests::only_creates_blaze_burner_is_an_arm_point",
            || {
                let extra = [
                    ("create:blaze_burner[blaze=smouldering,facing=north]", 0),
                    ("addon:burner[blaze=smouldering,facing=north]", 0),
                ];
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |registrar| {
                    states::add_alias(registrar, "addon:burner", Block::BlazeBurner).unwrap();
                });
                crate::glue::world::with_test_world(world, || {
                    for (pos, name, expected) in [
                        ([0, 64, 0], extra[0].0, Some(Kind::BlazeBurner)),
                        ([3, 64, 0], extra[1].0, None),
                    ] {
                        server.place(pos, name);
                        assert_eq!(
                            arm_point(&server.level(), pos).map(|point| point.kind),
                            expected,
                            "{name}"
                        );
                    }
                });
            },
        );
    }

    fn tag_with(v: Vec<i32>) -> Compound {
        let mut c = Compound::new();
        c.insert("v".into(), Tag::IntArray(v));
        c
    }

    fn ints(c: &Compound) -> Vec<i32> {
        match c.get(&"v".into()) {
            Some(Tag::IntArray(v)) => v.clone(),
            _ => unreachable!(),
        }
    }

    fn point(pos: [i32; 3]) -> Point {
        Point {
            pos,
            kind: Kind::Depot,
            facing: None,
        }
    }

    #[test]
    fn a_saved_ejector_with_no_number_for_a_lid_or_early_target_reads_without_them() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut e = ejector::Ejector {
                max_stack: 1,
                ..Default::default()
            };
            e.lid.value = bad;
            let (_, back) = ejector_from_tag(&ejector_to_tag([0, 8, 0], &e)).expect("saved");
            assert_eq!(back.lid.value, 0.0, "lid {bad}");
            assert_eq!(back.lid.target, 0.0, "lid {bad}");
        }
        let early = ejector::Early {
            at: [1.5, 9.0, 0.5],
            block: [1, 8, 0],
            time: 2.0,
        };
        for (at, time) in [
            ([f64::NAN, 9.0, 0.5], 2.0),
            ([1.5, f64::INFINITY, 0.5], 2.0),
            ([1.5, 9.0, 0.5], f32::NAN),
            ([1.5, 9.0, 0.5], f32::NEG_INFINITY),
        ] {
            let e = ejector::Ejector {
                early: Some(ejector::Early { at, time, ..early }),
                ..Default::default()
            };
            let (_, back) = ejector_from_tag(&ejector_to_tag([0, 8, 0], &e)).expect("saved");
            assert_eq!(back.early, None, "early {at:?} {time}");
        }
        let e = ejector::Ejector {
            early: Some(early),
            ..Default::default()
        };
        let (_, back) = ejector_from_tag(&ejector_to_tag([0, 8, 0], &e)).expect("saved");
        assert_eq!(back.early, Some(early));
    }

    #[test]
    fn a_long_item_is_saved_whole_and_shown_short() {
        use crate::glue::logistics::names::testing::{assert_drawn_the_same, chestplate, written};
        let a = arm::Arm {
            held: Some((chestplate(), 2)),
            ..arm::Arm::default()
        };
        let (_, back) = arm_from_tag(&written(&arm_to_tag([0, 8, 0], &a))).expect("saved");
        assert_eq!(back.held, a.held);
        let shown = arm::decode(&arm::encode(&[shown_arm([0, 8, 0], &a)])[0]);
        assert_drawn_the_same(shown[0].held.as_deref().unwrap(), arm::SHOWN_NAME_MAX);
        let e = ejector::Ejector {
            flying: vec![ejector::Flying {
                id: 0,
                time: 3,
                item: chestplate(),
                count: 2,
            }],
            ..ejector::Ejector::default()
        };
        let (_, back) = ejector_from_tag(&written(&ejector_to_tag([0, 8, 0], &e))).expect("saved");
        assert_eq!(back.flying[0].item, e.flying[0].item);
        let shown = ejector::decode(&ejector::encode(&[shown_ejector([0, 8, 0], &e, 0.0)])[0]);
        assert_drawn_the_same(&shown[0].flying[0].1, arm::SHOWN_NAME_MAX);
    }

    #[test]
    fn a_saved_ejector_aimed_past_the_integer_range_reads_clamped() {
        let mut v = ints(&ejector_to_tag([0, 8, 0], &ejector::Ejector::default()));
        (v[3], v[4]) = (i32::MAX, i32::MIN);
        let (_, back) = ejector_from_tag(&tag_with(v)).expect("read");
        assert_eq!((back.launcher.h, back.launcher.v), (32, -32));
    }

    #[test]
    fn a_saved_arm_with_no_number_for_its_progress_reads_as_not_begun() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut a = arm::Arm::new(false);
            a.progress = bad;
            let (_, back) = arm_from_tag(&arm_to_tag([0, 0, 0], &a)).expect("saved");
            assert_eq!(back.progress, 0.0, "progress {bad}");
        }
        let mut a = arm::Arm::new(false);
        a.progress = 0.75;
        let (_, back) = arm_from_tag(&arm_to_tag([0, 0, 0], &a)).expect("saved");
        assert_eq!(back.progress, 0.75);
    }

    #[test]
    fn a_saved_ejector_or_arm_with_a_ragged_tail_is_refused() {
        let e = ejector::Ejector::default();
        let mut v = ints(&ejector_to_tag([0, 8, 0], &e));
        assert!(ejector_from_tag(&tag_with(v.clone())).is_some());
        v.push(7);
        assert!(ejector_from_tag(&tag_with(v)).is_none());
        let mut flying = e.clone();
        flying.flying.push(ejector::Flying {
            id: 0,
            time: 3,
            item: "minecraft:iron_ingot".into(),
            count: 1,
        });
        let mut v = ints(&ejector_to_tag([0, 8, 0], &flying));
        v.push(7);
        assert!(ejector_from_tag(&tag_with(v)).is_none());

        let mut a = arm::Arm::new(false);
        a.inputs.push(point([1, 0, 0]));
        let mut v = ints(&arm_to_tag([0, 0, 0], &a));
        assert_eq!(v.len(), 15);
        assert!(arm_from_tag(&tag_with(v.clone())).is_some());
        v.extend([1, 2]);
        assert!(arm_from_tag(&tag_with(v)).is_none());
    }

    #[test]
    fn a_saved_arms_points_that_overflow_are_skipped_not_wrapped() {
        let depot = i32::from(Kind::Depot.index());
        // Two entries: one 5 east of an arm at the world's edge, one 1 east.
        let v = vec![
            i32::MAX - 1,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            1,
            5,
            0,
            0,
            depot,
            -1,
            1,
            0,
            0,
            depot,
            -1,
        ];
        let (pos, a) = arm_from_tag(&tag_with(v)).expect("read");
        assert_eq!(pos, [i32::MAX - 1, 0, 0]);
        assert!(a.inputs.is_empty(), "the overflowing input is gone");
        assert_eq!(a.outputs, vec![point([i32::MAX, 0, 0])]);
    }

    #[test]
    fn an_arms_points_that_overflow_their_offset_are_not_saved() {
        let mut a = arm::Arm::new(false);
        a.inputs.push(point([i32::MAX, 0, 0]));
        a.inputs.push(point([-3, 0, 0]));
        a.outputs.push(point([i32::MAX, 1, 0]));
        a.outputs.push(point([-4, 0, 0]));
        let at = [-5, 0, 0];
        let tag = arm_to_tag(at, &a);
        let v = ints(&tag);
        assert_eq!(v[9], 1, "one input is saved");
        assert_eq!(v.len(), 10 + 2 * 5);
        let (pos, back) = arm_from_tag(&tag).expect("read");
        assert_eq!(pos, at);
        assert_eq!(back.inputs, vec![point([-3, 0, 0])]);
        assert_eq!(back.outputs, vec![point([-4, 0, 0])]);
    }

    #[test]
    fn an_ejector_trigger_names_exactly_three_coordinates() {
        let bytes = |v: &[i32]| -> Vec<u8> { v.iter().flat_map(|c| c.to_le_bytes()).collect() };
        assert_eq!(
            ejector_trigger_pos(&bytes(&[3, -64, i32::MIN])),
            Some([3, -64, i32::MIN])
        );
        assert_eq!(ejector_trigger_pos(&[]), None);
        assert_eq!(ejector_trigger_pos(&bytes(&[1, 2])), None);
        assert_eq!(ejector_trigger_pos(&bytes(&[1, 2, 3])[..11]), None);
        let mut long = bytes(&[1, 2, 3]);
        long.push(0);
        assert_eq!(ejector_trigger_pos(&long), None);
        assert_eq!(ejector_trigger_pos(&bytes(&[1, 2, 3, 4])), None);
    }

    #[test]
    fn arm_range_and_ejector_aim_at_the_edges_of_the_world_do_not_overflow() {
        let (min, max) = (i32::MIN, i32::MAX);
        assert!(!arm::in_range([max, max, max], [min, min, min], 5));
        assert!(!arm::in_range([max, 0, 0], [min, 0, 0], 5));
        assert!(!arm::in_range([min, 0, 0], [max, 0, 0], 5));
        assert!(arm::in_range([min, 0, 0], [min + 3, 0, 0], 5));
        assert!(arm::in_range(
            [max, max, max],
            [max - 2, max - 2, max - 2],
            5
        ));
        assert!(!arm::in_range([max, 0, 0], [max - 5, 0, 0], 5));

        assert_eq!(ejector_direction([min, 0, 0], [max, 0, 0]), None);
        assert_eq!(ejector_direction([max, 0, 0], [min, 0, 0]), None);
        assert_eq!(ejector_direction([0, 0, min], [0, 0, max]), None);
        assert_eq!(
            ejector_direction([max, 0, 0], [max - 3, 0, 0]),
            Some(Dir::West)
        );
        assert_eq!(
            ejector_direction([min, 0, 0], [min + 32, 0, 0]),
            Some(Dir::East)
        );
        assert_eq!(ejector_direction([min, 0, 0], [min + 33, 0, 0]), None);
        assert_eq!(
            ejector_direction([0, 0, max], [0, 0, max - 1]),
            Some(Dir::North)
        );
        assert_eq!(
            ejector_direction([0, 0, min], [0, 0, min + 1]),
            Some(Dir::South)
        );
        assert_eq!(ejector_direction([0, 5, 0], [0, 9, 0]), None);
        assert_eq!(ejector_direction([0, 0, 0], [3, 0, 3]), None);
    }

    #[test]
    fn a_carried_arms_points_follow_it_and_those_that_overflow_are_dropped() {
        let quarter = Transform::from_place(|e| [-e[2], e[1], e[0]]);
        assert!(quarter.turns());
        let east = Point {
            facing: Some(Dir::East),
            ..point([3, 0, 0])
        };
        let moved = rebase_point(&east, [1, 0, 0], [10, 5, 10], quarter).expect("rebased");
        assert_eq!(moved.pos, [10, 5, 12]);
        assert_eq!(moved.facing, Some(Dir::South));
        assert_eq!(moved.kind, Kind::Depot);
        let slid = rebase_point(&east, [1, 0, 0], [10, 5, 10], Transform::NONE).expect("slid");
        assert_eq!(slid.pos, [12, 5, 10]);
        assert_eq!(slid.facing, Some(Dir::East));

        let none = Transform::NONE;
        // The offset from where it was overflows.
        assert!(rebase_point(&point([i32::MIN, 0, 0]), [1, 0, 0], [0; 3], none).is_none());
        assert!(rebase_point(&point([i32::MAX, 0, 0]), [-1, 0, 0], [0; 3], none).is_none());
        // Turning it overflows (`-i32::MIN`).
        assert!(rebase_point(&point([0, 0, i32::MIN]), [0; 3], [0; 3], quarter).is_none());
        // Where it lands is past the world's edge.
        assert!(rebase_point(&point([2, 0, 0]), [0; 3], [i32::MAX, 0, 0], none).is_none());
        assert!(rebase_point(&point([-2, 0, 0]), [0; 3], [i32::MIN, 0, 0], none).is_none());
        assert!(rebase_point(&point([1, 0, 0]), [0; 3], [i32::MAX - 1, 0, 0], none).is_some());
    }

    #[test]
    fn an_arm_loaded_from_another_ones_data_works_on_the_points_beside_it() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::logistics::arms::hardening_tests::an_arm_loaded_from_another_ones_data_works_on_the_points_beside_it",
            || {
                let (mut server, world) = TestServer::with_extra_states(&[], &[], |_| ());
                crate::glue::world::with_test_world(world, || {
                    let pot = addon::InteractionPoint::new(|_, _| true, |_, _, _| None);
                    addon::register_point("test:pot", pot).unwrap();
                    let pot = |pos| Point {
                        kind: addon_kind(("test:pot", pot)),
                        ..point(pos)
                    };
                    let (was, copy) = ([0, 64, 0], [20, 70, -5]);
                    let mut saved = arm::Arm::new(false);
                    saved.inputs.push(point([2, 64, 0]));
                    saved.outputs.push(pot([-2, 64, 1]));
                    let tag = arm_to_tag(was, &saved);
                    let data = Compound::from([(ARM_STATE.into(), Tag::Compound(tag))]);
                    for (pos, input, output) in [
                        (was, [2, 64, 0], [-2, 64, 1]),
                        (copy, [22, 70, -5], [18, 70, -4]),
                    ] {
                        with_world(|w| w.dims[0].arms.placed(pos, false));
                        Arms.load_entity(&mut server.level(), pos, Block::MechanicalArm, &data);
                        let a = with_world(|w| w.dims[0].arms.arms[&pos].clone()).unwrap();
                        assert_eq!(
                            (a.inputs, a.outputs),
                            (vec![point(input)], vec![pot(output)])
                        );
                    }
                });
            },
        );
    }

    /// `ArmInteractionPoint.getRange` is the server's `mechanicalArmRange`.
    #[test]
    fn an_arm_takes_chosen_points_within_the_changed_range() {
        use crate::glue::kinetics::register_kinetics;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::logistics::arms::hardening_tests::an_arm_takes_chosen_points_within_the_changed_range",
            || {
                let name = "create:mechanical_arm[ceiling=false]";
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(name, 0)], register_kinetics);
                crate::glue::world::with_test_world(world, || {
                    s.join(7);
                    let player = crate::glue::player_of(&s, 7).unwrap();
                    let stack = s.stack("minecraft:coal", 1);
                    s.act(7, Some(&stack));
                    let with = ChosenWith::held(&s, player).unwrap();
                    let pos = [4, 64, 4];
                    s.place(pos, name);
                    let placed = crate::glue::subsystem::Placed {
                        placer: Some(player.entity()),
                        pos: crate::platform::BlockPos::new(pos[0], pos[1], pos[2]),
                        state: s.level().block_state(pos).unwrap(),
                        cancelled: false,
                    };
                    for (range, taken) in [(5, 1), (9, 2), (2, 0)] {
                        crate::glue::config::set_rules(create_engine::config::Server {
                            mechanical_arm_range: range,
                            ..Default::default()
                        });
                        let chosen = [[6, 64, 4], [11, 64, 4]].map(|p| (point(p), false));
                        SELECTION.with(|s| s.set(player, (with, chosen.to_vec())));
                        arm_placed(&mut s, &placed);
                        let arm = with_world(|w| w.dims[0].arms.saved.remove(&pos)).flatten();
                        assert_eq!(arm.unwrap().outputs.len(), taken, "{range}");
                    }
                });
            },
        );
    }

    #[test]
    fn the_game_s_own_data_of_a_placed_arm_follows_its_points_and_stack() {
        use crate::glue::kinetics::{kind, register_kinetics};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::logistics::arms::hardening_tests::the_game_s_own_data_of_a_placed_arm_follows_its_points_and_stack",
            || {
                let name = "create:mechanical_arm[ceiling=false]";
                let (mut server, world) =
                    TestServer::with_extra_states(&[], &[(name, 0)], register_kinetics);
                crate::glue::world::with_test_world(world, || {
                    let pos = [4, 64, 4];
                    server.place(pos, name);
                    server.set_entity_kind(pos, kind().unwrap());
                    let foreign = Compound::from([("Foreign".into(), Tag::Int(7))]);
                    server.entity_data.insert(pos, foreign);
                    with_world(|w| w.dims[0].arms.placed(pos, false));
                    for held in [None, Some(("minecraft:iron_ingot".to_owned(), 3)), None] {
                        with_world(|w| {
                            let a = w.dims[0].arms.arms.get_mut(&pos).unwrap();
                            a.inputs = vec![point([6, 64, 4])];
                            a.held = held.clone();
                        });
                        crate::glue::entity_data::save(&mut server.level(), [0, 0]);
                        let Some(Tag::Compound(saved)) =
                            server.entity_data[&pos].get(&ARM_STATE.into())
                        else {
                            panic!("no arm state");
                        };
                        let (_, a) = arm_from_tag(saved).unwrap();
                        assert_eq!((a.inputs, a.held), (vec![point([6, 64, 4])], held));
                        let foreign = server.entity_data[&pos].get(&"Foreign".into());
                        assert_eq!(foreign, Some(&Tag::Int(7)));
                    }
                    for worn in [true, false] {
                        with_world(|w| {
                            w.dims[0].arms.arms.get_mut(&pos).unwrap().goggles = worn;
                        });
                        crate::glue::entity_data::save(&mut server.level(), [0, 0]);
                        let Some(Tag::Compound(saved)) =
                            server.entity_data[&pos].get(&ARM_STATE.into())
                        else {
                            panic!("no arm state");
                        };
                        assert_eq!(saved.contains_key(&"Goggles".into()), worn);
                    }
                    let kept = server.entity_data[&pos].clone();
                    with_world(|w| w.dims[0].arms.arms.get_mut(&pos).unwrap().progress = 0.5);
                    crate::glue::entity_data::save(&mut server.level(), [0, 0]);
                    assert_eq!(kept, server.entity_data[&pos], "its progress alone");
                });
            },
        );
    }

    #[test]
    fn a_closed_world_forgets_what_arms_and_ejectors_noted() {
        ejector_stepped_on([1, 2, 3], 7);
        EJECTOR_FACING.with_borrow_mut(|f| f.push((0, [1, 2, 3], Dir::North)));
        Arms.world_closed();
        assert!(STEPPED.with_borrow(|s| s.is_empty()));
        assert!(EJECTOR_FACING.with_borrow(|f| f.is_empty()));
    }

    #[test]
    fn an_arm_keeps_the_stack_a_panicking_point_was_given() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use arm::World as _;

        isolated_assembly(
            "glue::logistics::arms::hardening_tests::an_arm_keeps_the_stack_a_panicking_point_was_given",
            || {
                const BLOCKS: [&str; 5] = [
                    "test:insert",
                    "test:extract",
                    "test:slots",
                    "test:create",
                    "test:good",
                ];
                let (mut server, world) = TestServer::with_extra_states_and_items(
                    &BLOCKS.map(|block| (block, 0)),
                    &["minecraft:carrot"],
                    |registrar| {
                        for block in BLOCKS {
                            registrar.block_key(block);
                        }
                        crate::glue::trains::test_server::game_kinds(registrar, &["test:box"]);
                    },
                );
                let good = addon::InteractionPoint::new(|_, _| true, |_, _, _| None);
                let bad = addon::InteractionPoint::new(
                    |_, _| true,
                    |mut to, point, _| {
                        if let addon::Transfer::Commit(host) = &mut to {
                            let entity = host.block_entity(point.level, point.pos).unwrap();
                            let taken = Compound::from([("Taken".into(), Tag::Int(5))]);
                            entity.merge_data(*host, taken).unwrap();
                            panic!("boom");
                        }
                        None
                    },
                );
                let extract = addon::Input::new(|_, _| 1, |_, _, _, _| panic!("boom"));
                let slots = addon::Input::new(|_, _| panic!("boom"), |_, _, _, _| None);
                let create = addon::InteractionPoint::new(|_, _| panic!("boom"), |_, _, _| None);
                for (block, point) in BLOCKS.into_iter().zip([
                    bad,
                    good.with_input(extract),
                    good.with_input(slots),
                    create,
                    good,
                ]) {
                    addon::register_point(block, point).unwrap();
                }
                crate::glue::world::with_test_world(world, || {
                    let at = |x: i32| [x, 64, 0];
                    for (x, block) in (0..).zip(BLOCKS) {
                        server.place(at(x), block);
                    }
                    server.whole_transactions = true;
                    server.game_entity(at(0), "test:insert", "test:box", Compound::new());
                    let points: Vec<_> =
                        (0..5).map(|x| arm_point(&server.level(), at(x))).collect();
                    assert!(points[3].is_none());
                    let point = |x: usize| points[x].unwrap();
                    let mut machine = arm::Arm::new(false);
                    machine.set_points([2, 64, 3], 5, Vec::new(), vec![point(0), point(4)]);
                    let mut level = server.level();
                    let mut world = ArmWorld { lv: &mut level };
                    let all = Some(("minecraft:carrot".to_owned(), 5));
                    for (simulate, left) in [(true, None), (false, all.clone()), (true, all)] {
                        let kept = world.insert(&point(0), "minecraft:carrot", 5, simulate);
                        assert_eq!(kept, left);
                    }
                    let entity = world.lv.host.block_entity(world.lv.level, at(0)).unwrap();
                    let data = entity.data(&*world.lv.host).unwrap_or_default();
                    assert_eq!(data.get(&"Taken".into()), None, "what it took is undone");
                    assert_eq!(world.extract(&point(1), 0, 5, false), None);
                    assert_eq!(world.slots(&point(2)), 0);
                    for x in 0..3 {
                        assert!(!world.valid(&mut point(x)), "{x}");
                    }
                    assert!(world.valid(&mut point(4)));
                    assert_eq!(world.insert(&point(4), "minecraft:carrot", 5, false), None);
                    // A saved arm still has its points, for the next start of the game.
                    let (_, loaded) = arm_from_tag(&arm_to_tag([2, 64, 3], &machine)).unwrap();
                    assert_eq!(loaded.outputs, [point(0), point(4)]);
                });
            },
        );
    }
}
