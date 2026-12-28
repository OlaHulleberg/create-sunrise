//! The potato cannon and the worldshaper in the hands (`create_engine::gadget`): a shot, told by
//! the server (`ShootGadgetPacket`), kicks the shooter's own first-person arm and tool
//! (`ShootableGadgetRenderHandler`), and a worldshaper's sends its beam to everyone near
//! (`ZapperBeamPacket`). Whoever holds one aims it like a crossbow (`CustomArmPoseItem`).

use crate::glue::names::Named as _;
use crate::glue::net;
use crate::glue::outline::argb;
use crate::glue::owned::LevelLists as _;
use crate::glue::pipelines;
use crate::glue::processing::fx;
use crate::platform::{
    ArmPose, ClientHost, Flow, GetArmPoseEvent, Hand, HandDrawContext, Host, InteractionKey,
    InteractionKeyMappingTriggeredEvent, ItemDisplayContext, ItemKey, ItemStack, MainHand,
    ParticleKey, ParticleOptions, PipelineQuad, PlayerRef, Registrar, RenderHandEvent, ServerHost,
    SubmitCustomGeometryEvent, Tag,
};
use create_engine::Block;
use create_engine::gadget::{Beam, Gadget, Held, Recoil, Step};
use create_engine::track_preview::{Line, cuboid};
use std::cell::{Cell, RefCell};
use std::sync::OnceLock;

/// Server to client: a shot (`ShootGadgetPacket`).
const SHOT: &str = "create:shoot_gadget";
/// How far off a shot is still told (`ShootGadgetPacket.handle`).
const TOLD_WITHIN: f64 = 100.0;
const WHITE: u32 = 0xFF_FFFF;
/// `AllDataComponents.SHAPER_SWAP`: the main hand's gadget lets the off hand's go next.
pub(super) const SWAP: &str = "create:shaper_swap";
/// Ticks this client goes by whose turn it predicted, before what the server says counts again.
const PREDICTED: u8 = 20;

/// The two gadgets' items, in [`Gadget`]'s order.
static ITEMS: OnceLock<[ItemKey; 2]> = OnceLock::new();
static SPARKS: OnceLock<[ParticleKey; 2]> = OnceLock::new();

thread_local! {
    static RECOIL: RefCell<[Recoil; 2]> = RefCell::default();
    static BEAMS: RefCell<Vec<Beam>> = const { RefCell::new(Vec::new()) };
    /// The block clicked with an item that has a use for it, which the game doesn't tell the
    /// server of.
    static CLICKED: Cell<Option<[i32; 3]>> = const { Cell::new(None) };
    /// The main hand's mark after this client's last use, and the ticks it still counts.
    static TURN: Cell<(bool, u8)> = const { Cell::new((false, 0)) };
}

pub(super) fn register(r: &mut dyn Registrar) {
    let _ =
        ITEMS.set(["create:potato_cannon", "create:handheld_worldshaper"].map(|i| r.item_key(i)));
    let _ = SPARKS.set(["minecraft:end_rod", "minecraft:firework"].map(|p| r.particle_key(p)));
}

fn gadget(stack: &ItemStack) -> Option<Gadget> {
    let [cannon, shaper] = *ITEMS.get()?;
    match stack.item() {
        i if i == cannon => Some(Gadget::PotatoCannon),
        i if i == shaper => Some(Gadget::Worldshaper),
        _ => None,
    }
}

pub(super) fn marked_for_swap(stack: &ItemStack) -> bool {
    matches!(super::custom(stack).get(&SWAP.into()), Some(Tag::Byte(b)) if *b != 0)
}

/// `ShootableGadgetItemMethods.shouldSwap` for `stack` in `hand`, `other` being the same gadget in
/// the other hand: whether the main hand leaves this use to the off hand. The marks change with it.
pub(super) fn swaps(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    stack: &ItemStack,
    hand: Hand,
    other: Option<&ItemStack>,
) -> bool {
    let (marked, two) = (marked_for_swap(stack), other.is_some());
    if hand == Hand::Main && marked && two {
        return true;
    }
    let mut mark = |hand, mut stack: ItemStack, value| {
        super::set_custom(&mut stack, &[(SWAP, value)]);
        // Refused, the other hand only waits a turn longer.
        let _ = super::set_held(host, player, hand, Some(stack));
    };
    if hand == Hand::Main {
        if two {
            mark(hand, stack.clone(), Some(Tag::Byte(1)));
        }
        return false;
    }
    if marked {
        mark(hand, stack.clone(), None);
    }
    if let Some(other) = other.filter(|s| marked_for_swap(s)) {
        mark(Hand::Main, other.clone(), None);
    }
    false
}

/// [`swaps`] as this client predicts it.
pub(super) fn client_swaps(stack: &ItemStack, hand: Hand, two: bool) -> bool {
    let marked = match TURN.get() {
        (marked, 1..) => marked,
        _ => marked_for_swap(stack),
    };
    if hand == Hand::Main && marked && two {
        return true;
    }
    if two {
        TURN.set((hand == Hand::Main, PREDICTED));
    }
    false
}

/// `canAttackBlock`: whether who holds this in the main hand breaks no block at `pos`. A deployer
/// does (`DeployerHandler.tryHarvestBlock` doesn't ask). `arm_point`: whether an arm can use the
/// block.
fn mines_nothing(host: &dyn Host, player: PlayerRef, arm_point: impl FnOnce() -> bool) -> bool {
    if player.uuid() == create_engine::deployer::FAKE_UUID {
        return false;
    }
    let Some(stack) = super::held(host, player, Hand::Main) else {
        return false;
    };
    match stack.item().name(host).as_str() {
        "create:potato_cannon" | "create:handheld_worldshaper" | "create:super_glue" => true,
        "create:mechanical_arm" => arm_point(),
        "create:weighted_ejector" => super::sneaking(host, player),
        _ => false,
    }
}

/// [`mines_nothing`] of the block at `pos` on the server.
pub(crate) fn server_mines_nothing(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    pos: [i32; 3],
) -> bool {
    let mut arm = false;
    if mines_nothing(&*host, player, || {
        arm = true;
        false
    }) {
        return true;
    }
    let dimension = player.dimension(&*host).filter(|_| arm);
    dimension.map(|d| d.to_string()).is_some_and(|d| {
        crate::glue::server::ServerLevel::new(host, &d)
            .is_some_and(|mut lv| crate::glue::logistics::arms::interactable(&mut lv, pos))
    })
}

/// [`mines_nothing`] of the block at `pos` on this client.
pub(crate) fn client_mines_nothing(
    host: &dyn ClientHost,
    player: PlayerRef,
    pos: [i32; 3],
) -> bool {
    mines_nothing(host, player, || {
        crate::glue::logistics::arms::client_interactable(host, pos)
    })
}

/// A block they would break at once: this client would show it gone until the server refused. The
/// server is told of no such click, so one its item has a use for goes by a message; the blocks
/// that answer the click themselves still hear it.
pub(super) fn client_mining(
    host: &dyn ClientHost,
    event: &crate::platform::ClientMiningPredictEvent,
) -> Flow {
    let prediction = &event.prediction;
    let own = host.local_player();
    let Some(player) = own.filter(|p| client_mines_nothing(host, *p, prediction.pos)) else {
        return Flow::Continue;
    };
    if prediction.progress < 1.0
        || super::attacks(host, player) && answers_clicks(host, prediction.pos)
    {
        return Flow::Continue;
    }
    let unused = super::held(host, player, Hand::Main).is_none_or(|s| {
        ["create:potato_cannon", "create:super_glue"].contains(&s.item().name(host).as_str())
    });
    CLICKED.set((!unused).then_some(prediction.pos));
    Flow::Cancel
}

/// Whether the block at `pos` has an `attack` in Create.
fn answers_clicks(host: &dyn ClientHost, pos: [i32; 3]) -> bool {
    host.level(host.dimension())
        .and_then(|l| crate::glue::client_state(host, l.block_state(host, pos)?))
        .is_some_and(|(b, _)| {
            matches!(b, Block::Placard | Block::Clipboard) || create_engine::dye::is_toolbox(b)
        })
}

/// `ShootableGadgetItemMethods.sendPackets`: the shot, to its shooter and, with a beam from its
/// muzzle to what it hit, to the players near.
pub(super) fn shot(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    hand: Hand,
    beam: Option<[[f64; 3]; 2]>,
) {
    let message = |own: bool| {
        let mut data = vec![u8::from(own), u8::from(hand == Hand::Off)];
        for v in beam.iter().flatten().flatten() {
            data.extend(v.to_le_bytes());
        }
        data
    };
    net::send_to_player(host, player, SHOT, &message(true));
    let Some([from, _]) = beam else { return };
    let level = player.level(&*host);
    let mut near = level
        .and_then(|l| l.online_players(&*host))
        .unwrap_or_default();
    near.retain(|p| {
        let at = p.entity().position(&*host);
        p.uuid() != player.uuid()
            && at.is_some_and(|at| {
                let d = [0, 1, 2].map(|i| at[i] - from[i]);
                d.iter().map(|v| v * v).sum::<f64>().sqrt() <= TOLD_WITHIN
            })
    });
    net::send_to_players(host, &near, SHOT, &message(false));
}

/// A shot as told: whether it is this player's own, its hand and its beam.
type Shot = (bool, Hand, Option<[[f64; 3]; 2]>);

fn decode(data: &[u8]) -> Option<Shot> {
    let (&[own, off], rest) = data.split_first_chunk::<2>()?;
    let hand = if off == 1 { Hand::Off } else { Hand::Main };
    let beam = match rest {
        [] => None,
        ends => {
            let (v, []) = ends.as_chunks::<8>() else {
                return None;
            };
            let v: [f64; 6] = v
                .iter()
                .map(|b| f64::from_le_bytes(*b))
                .collect::<Vec<_>>()
                .try_into()
                .ok()?;
            v.iter()
                .all(|v| v.is_finite())
                .then_some([[v[0], v[1], v[2]], [v[3], v[4], v[5]]])
                .map(Some)?
        }
    };
    Some((own == 1, hand, beam))
}

/// `ShootGadgetPacket.handle`.
pub(super) fn server_message(host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    if channel != SHOT {
        return false;
    }
    let Some((own, hand, beam)) = decode(data) else {
        return true;
    };
    if own {
        let right = right_side(&*host, hand);
        let kind = beam.map_or(Gadget::PotatoCannon, |_| Gadget::Worldshaper);
        RECOIL.with_borrow_mut(|r| r[kind as usize].shoot(right));
    }
    if let Some([from, to]) = beam {
        add_beam(host, from, to);
    }
    true
}

/// `ZapperRenderHandler.addBeam`: the beam, and sparks where it hits.
fn add_beam(host: &mut dyn ClientHost, from: [f64; 3], to: [f64; 3]) {
    BEAMS.with_borrow_mut(|b| b.push(Beam::new(from, to)));
    let Some(&[rod, firework]) = SPARKS.get() else {
        return;
    };
    let near = || std::array::from_fn::<f64, 3, _>(|_| (f64::from(fx::random()) - 0.5) * 0.2);
    for _ in 0..10 {
        host.add_particle(&ParticleOptions::simple(rod), to, near());
        let off = near();
        let at = [0, 1, 2].map(|i| to[i] + off[i]);
        host.add_particle(&ParticleOptions::simple(firework), at, [0.0; 3]);
    }
}

/// Whether the local player holds in its right hand what is in `hand`.
pub(super) fn right_side(host: &dyn ClientHost, hand: Hand) -> bool {
    let left_handed = host
        .local_player()
        .is_some_and(|p| p.entity().main_arm(host) == Some(MainHand::Left));
    (hand == Hand::Main) != left_handed
}

/// `ShootableGadgetRenderHandler.dontAnimateItem`: the use of `stack` was predicted.
pub(super) fn used(host: &dyn ClientHost, stack: &ItemStack, hand: Hand) {
    if let Some(g) = gadget(stack) {
        let right = right_side(host, hand);
        RECOIL.with_borrow_mut(|r| r[g as usize].hold_up(right));
    }
}

/// How far the last shot has the moving part of a gadget turned, in the physical hand it is drawn
/// in (`getAnimationProgress`).
pub(super) fn progress(gadget: Gadget, right: bool, partial: f32) -> f32 {
    RECOIL.with_borrow(|r| r[gadget as usize].progress(right, partial))
}

pub(super) fn tick(host: &mut dyn ClientHost) {
    if let Some(pos) = CLICKED.take() {
        let data: Vec<u8> = pos.iter().flat_map(|v| v.to_le_bytes()).collect();
        net::send_to_server(host, super::LEFT_CLICK, &data);
    }
    let (marked, left) = TURN.get();
    TURN.set((marked, left.saturating_sub(1)));
    RECOIL.with_borrow_mut(|r| r.iter_mut().for_each(Recoil::tick));
    BEAMS.with_borrow_mut(|b| b.retain_mut(Beam::tick));
}

pub(super) fn reset() {
    RECOIL.take();
    BEAMS.take();
    CLICKED.take();
    TURN.take();
}

/// The beams, as catnip's `LineOutline` draws them.
pub(super) fn submit_custom_geometry(
    host: &dyn ClientHost,
    event: &mut SubmitCustomGeometryEvent<'_>,
) {
    let partial = event.view.partial_tick;
    let quads: Vec<PipelineQuad> = BEAMS.with_borrow(|beams| {
        let faces = beams.iter().flat_map(|b| {
            let (from, to, width) = b.line(partial);
            cuboid(&Line { from, to, width }, width)
        });
        faces
            .map(|q| PipelineQuad::new(q, [[0.0; 2]; 4], argb(WHITE, 1.0)))
            .collect()
    });
    if !quads.is_empty()
        && let Some(pipeline) = pipelines::solid(host)
    {
        let _ = event.draw.pipeline_quads(pipeline, &quads);
    }
}

/// `ShootableGadgetRenderHandler.onRenderPlayerHand`: the arm and the gadget, instead of the
/// game's.
pub(crate) fn render_hand(host: &dyn ClientHost, event: &mut RenderHandEvent<'_, '_>) -> Flow {
    let Some((stack, gadget)) = event.render.stack.and_then(|s| Some((s, gadget(s)?))) else {
        return Flow::Continue;
    };
    let render = &*event.render;
    let right = right_side(host, render.hand);
    let recoil = RECOIL.with_borrow(|r| r[gadget as usize]);
    let held = Held {
        right,
        swing: render.swing,
        lowered: recoil.lowered(right, render.equip),
        recoil: recoil.at(right, render.partial),
    };
    let draw = &mut *event.draw;
    let (arm, display) = if right {
        (MainHand::Right, ItemDisplayContext::FirstPersonRightHand)
    } else {
        (MainHand::Left, ItemDisplayContext::FirstPersonLeftHand)
    };
    posed(draw, &held.arm(gadget), |draw| {
        if crate::glue::worn::render_arm(host, !right, draw) == Flow::Continue {
            draw.render_arm(arm);
        }
    });
    posed(draw, &held.tool(gadget), |draw| {
        draw.item(stack, display, None, 0);
    });
    Flow::Cancel
}

fn posed(
    draw: &mut dyn HandDrawContext,
    steps: &[Step],
    then: impl FnOnce(&mut dyn HandDrawContext),
) {
    const AXES: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    draw.push();
    for step in steps {
        match *step {
            Step::Move(by) => draw.translate(by),
            Step::Turn(axis, degrees) => draw.rotate_about(AXES[axis], degrees, [0.0; 3]),
            Step::Scale(by) => draw.scale([by; 3]),
        }
    }
    then(draw);
    draw.pop();
}

/// `getArmPose` of both items: aimed like a crossbow, but for a swing.
pub(crate) fn get_arm_pose(event: &GetArmPoseEvent<'_>) -> Option<ArmPose> {
    (!event.humanoid.is_swinging && gadget(event.stack).is_some()).then_some(ArmPose::CrossbowHold)
}

/// `onEntitySwing` of both items: a left click doesn't swing them.
pub(super) fn interaction_key(
    host: &dyn ClientHost,
    event: &mut InteractionKeyMappingTriggeredEvent,
) {
    if event.key == InteractionKey::Attack
        && host
            .local_player()
            .and_then(|p| super::held(host, p, Hand::Main))
            .is_some_and(|s| gadget(&s).is_some())
    {
        event.swing_hand = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shot_crosses_the_wire_with_its_beam() {
        assert_eq!(decode(&[1, 0]), Some((true, Hand::Main, None)));
        let mut data = vec![0, 1];
        for v in [1.0f64, 2.0, 3.0, 4.0, 5.0, 6.0] {
            data.extend(v.to_le_bytes());
        }
        let beam = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]];
        assert_eq!(decode(&data), Some((false, Hand::Off, Some(beam))));
        assert_eq!(decode(&data[..20]), None);
        assert_eq!(decode(&[1]), None);
        let nan = data.len() - 8;
        data[nan..].copy_from_slice(&f64::NAN.to_le_bytes());
        assert_eq!(decode(&data), None);
    }
}
