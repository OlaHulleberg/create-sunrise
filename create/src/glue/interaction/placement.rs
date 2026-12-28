//! The placement helpers' feedback (catnip's `PlacementClient`): while a held item's placement
//! helper would place a block from the one looked at, the block it would place shows there as a
//! ghost (`ghost.rs`) and an arrow beside the crosshair points toward it, fading in over 10
//! ticks and out at twice that pace. The helpers are the server's (their rules read the
//! server's world), so the server finds each player's target as `PlacementClient.checkHelpers`
//! does (not sneaking; the main hand, then the off hand), with the ghost's state (the held
//! block's default state through the offset's transform, `IPlacementHelper.getOffset`), and
//! sends them when they change.
//!
//! The arrow is Ponder's default `TEXTURE` indicator (`PlacementClient.textured`): a frame of
//! Ponder's sheet of 16 arrows (`create:gui/placement_indicator`, MIT), the angle toward the
//! target chased each frame (`LerpedFloat.angular`, `Chaser.EXP` at 0.25) and snapped to 22.5
//! degrees, 18 GUI pixels square over the crosshair, its alpha the fade-in squared.

use super::super::net;
use super::super::server::ServerLevel;
use crate::glue::clients::PerClient;
use crate::glue::names::Named as _;
use crate::glue::owned::OwnedEquipment as _;
use crate::platform::{
    BlockFace, BlockHit, ClientHost, DrawContext, Hand, Host, HostBlockStates, ItemKey, ItemStack,
    PlayerRef, ServerHost,
};
use std::cell::{Cell, RefCell};

pub(super) const CHANNEL: &str = "create:placement";

/// The items whose placement helpers, the table's aside, have a target (`matchesItem`).
fn helped(id: &str) -> bool {
    matches!(
        id,
        "create:shaft"
            | "create:cogwheel"
            | "create:large_cogwheel"
            | "create:metal_girder"
            | "create:copycat_panel"
            | "create:copycat_step"
            | "create:white_sail"
            | "create:sail_frame"
            | "create:display_board"
    ) || (id.starts_with("create:") && (id.ends_with("_table_cloth") || id.ends_with("_ladder")))
}

/// What a player is told of their helper's target.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Sent {
    at: [i32; 3],
    /// The block looked at, whose helper it is.
    from: [i32; 3],
    /// The ghost's block state.
    ghost: String,
    /// The held item it is for; empty where the place is taken, so that the click is the game's.
    item: String,
}

thread_local! {
    /// The target and ghost last sent to each player.
    static SENT: PerClient<Option<Sent>> = PerClient::default();
}

/// The ghost's state (`withGhostState(blockItem.getBlock().defaultBlockState())`, through the
/// offset's transform): `item`'s block's default state with `props` set, as its string.
fn ghost_state(host: &dyn Host, item: ItemKey, props: &[(&str, String)]) -> Option<String> {
    let facts = host.block_states();
    let mut state = host.block_state_default(host.item_block(item)?)?;
    for (k, v) in props {
        state = state.with(&facts, k, v).unwrap_or(state);
    }
    host.block_state_string(state)
}

/// `PlacementClient.checkHelpers` for `player`, on the server: the first helper of the main
/// hand's item, then the off hand's, with a target from the block looked at, and its ghost.
fn target(host: &mut dyn ServerHost, player: PlayerRef) -> Option<Sent> {
    let living = host.living(player.entity())?;
    let stacks: Vec<_> = [Hand::Main, Hand::Off]
        .into_iter()
        .filter_map(|h| living.hand_item(&*host, h))
        .filter(|s| {
            let id = s.item().name(&*host);
            helped(&id)
                || super::helpers::has_helper(&id)
                || super::super::transmission::simple_shaft_item(&*host, s.item()).is_some()
                || super::addon_helpers::helps(&*host, s)
        })
        .collect();
    if stacks.is_empty() {
        return None;
    }
    // `if (mc.player.isShiftKeyDown()) return`.
    if super::super::items::sneaking(&*host, player) || player.may_build(&*host) != Some(true) {
        return None;
    }
    let reach = living
        .attribute_value(&*host, "minecraft:block_interaction_range")
        .unwrap_or(4.5);
    let hit = player.entity().pick(&*host, reach, false)?;
    if hit.miss {
        return None;
    }
    let dimension = player.dimension(&*host)?.to_string();
    let lv = ServerLevel::new(host, &dimension)?;
    let on = BlockHit::new(hit.location, offset_of(hit.face), hit.inside);
    stacks
        .iter()
        .find_map(|s| target_on(&lv, player, hit.block, on, s))
}

fn offset_of(face: BlockFace) -> [i32; 3] {
    match face {
        BlockFace::Down => [0, -1, 0],
        BlockFace::Up => [0, 1, 0],
        BlockFace::North => [0, 0, -1],
        BlockFace::South => [0, 0, 1],
        BlockFace::West => [-1, 0, 0],
        _ => [1, 0, 0],
    }
}

/// The first helper's target for `stack` at `hit` on the block at `pos`: Create's, then addons'.
fn target_on(
    lv: &ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    hit: BlockHit,
    stack: &ItemStack,
) -> Option<Sent> {
    let (item, point) = (stack.item(), hit.point);
    let id = item.name(&*lv.host);
    let own = super::super::transmission::helper_target(lv, player, pos, point, item)
        .or_else(|| super::helpers::target(lv, player, pos, point, item))
        .or_else(|| super::super::copycat::helper_target(lv, player, pos, point, &id))
        .or_else(|| super::super::display::helper_target(lv, pos, point, &id))
        .or_else(|| super::super::decor::helper_target(lv, player, pos, point, item));
    let (at, ghost, free) = match own {
        Some((at, props)) => (at, ghost_state(&*lv.host, item, &props), true),
        None => {
            let (at, state) = super::addon_helpers::target(lv, player, pos, hit, stack)?;
            (at, lv.host.block_state_string(state), lv.free(at))
        }
    };
    Some(Sent {
        at,
        from: pos,
        ghost: ghost.unwrap_or_default(),
        item: if free { id } else { String::new() },
    })
}

/// Each player's tick: their target, sent when it changed.
pub(super) fn player_tick(host: &mut dyn ServerHost, player: PlayerRef) {
    let now = target(host, player);
    tell(host, player, now);
}

fn tell(host: &mut dyn ServerHost, player: PlayerRef, now: Option<Sent>) {
    if !SENT.with(|s| s.tell(player, &now)) {
        return;
    }
    net::send_to_player(host, player, CHANNEL, &message(now));
}

fn message(now: Option<Sent>) -> Vec<u8> {
    let mut out = vec![u8::from(now.is_some())];
    if let Some(sent) = now {
        for v in sent.at.into_iter().chain(sent.from) {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(sent.ghost.as_bytes());
        out.push(b'\n');
        out.extend_from_slice(sent.item.as_bytes());
    }
    out
}

pub(super) fn world_closed() {
    SENT.with(PerClient::clear);
}

// ---------------------------------------------------------------------------------------------
// The client

thread_local! {
    /// `PlacementClient.target` (the server's), `lastTarget` and `animationTick`.
    static TARGET: Cell<Option<[i32; 3]>> = const { Cell::new(None) };
    static LAST: Cell<Option<[i32; 3]>> = const { Cell::new(None) };
    static ANIMATION: Cell<u32> = const { Cell::new(0) };
    /// `PlacementClient.angle`: its value and its value before its last chase.
    static ANGLE: Cell<(f32, f32)> = const { Cell::new((0.0, 0.0)) };
    /// The block whose helper has the target.
    static FROM: Cell<[i32; 3]> = const { Cell::new([0; 3]) };
    /// The ghost's block state at the target.
    static GHOST: RefCell<String> = const { RefCell::new(String::new()) };
    /// The item it is for.
    static ITEM: RefCell<String> = const { RefCell::new(String::new()) };
}

pub(super) fn reset() {
    TARGET.set(None);
    LAST.set(None);
    ANIMATION.set(0);
    GHOST.with_borrow_mut(String::clear);
    ITEM.with_borrow_mut(String::clear);
}

pub(super) fn from_server(data: &[u8]) {
    let place = |i: usize| {
        let v = |k: usize| {
            let b = data.get(1 + (i + k) * 4..5 + (i + k) * 4)?;
            Some(i32::from_le_bytes(b.try_into().ok()?))
        };
        Some([v(0)?, v(1)?, v(2)?])
    };
    let target = place(0).zip(place(3)).filter(|_| data.first() == Some(&1));
    TARGET.set(target.map(|(at, _)| at));
    if let Some((at, from)) = target {
        LAST.set(Some(at));
        FROM.set(from);
    }
    let text = data
        .get(25..)
        .map(String::from_utf8_lossy)
        .unwrap_or_default();
    let (ghost, item) = text.split_once('\n').unwrap_or((&*text, ""));
    GHOST.with_borrow_mut(|g| *g = ghost.to_owned());
    ITEM.with_borrow_mut(|i| *i = item.to_owned());
}

/// Whether `click` is the placement helper's whose target the server last told: the client answers
/// `SUCCESS` and places nothing itself (Catnip's `PlacementOffset.placeInWorld`); the block and
/// the stack's new count come from the server.
pub(super) fn takes_click(host: &dyn ClientHost, click: &crate::platform::BlockClick<'_>) -> bool {
    if TARGET.get().is_none() || FROM.get() != click.pos {
        return false;
    }
    let (Some(stack), Some(player)) = (click.stack, host.player(click.player)) else {
        return false;
    };
    ITEM.with_borrow(|i| stack.item().id(host) == Some(i.as_str()))
        && !super::super::items::sneaking(host, player)
        && player.may_build(host) == Some(true)
}

/// The target's direction on the screen from its middle, as GUI pixels go (right, down), and
/// whether it is behind the camera.
fn on_screen(host: &dyn ClientHost, target: [i32; 3]) -> Option<[f32; 2]> {
    let camera = host.camera()?;
    // `camera.getPosition()`: the camera's position is the eye's.
    let eye = camera.position;
    let v: [f64; 3] = std::array::from_fn(|i| f64::from(target[i]) + 0.5 - eye[i]);
    let (yaw, pitch) = (
        f64::from(camera.yaw).to_radians(),
        f64::from(camera.pitch).to_radians(),
    );
    let forward = [
        -yaw.sin() * pitch.cos(),
        -pitch.sin(),
        yaw.cos() * pitch.cos(),
    ];
    let right = [-yaw.cos(), 0.0, -yaw.sin()];
    // `right` x `forward`.
    let up = [
        right[1] * forward[2] - right[2] * forward[1],
        right[2] * forward[0] - right[0] * forward[2],
        right[0] * forward[1] - right[1] * forward[0],
    ];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (mut x, mut y) = (dot(v, right), dot(v, up));
    // `if (projTarget.z > 0) target = target.reverse()`: behind the view, the other way.
    if dot(v, forward) < 0.0 {
        (x, y) = (-x, -y);
    }
    Some([x as f32, -y as f32])
}

/// `PlacementClient.tick`'s animation, each client tick.
pub(super) fn tick() {
    let a = ANIMATION.get();
    if TARGET.get().is_none() {
        ANIMATION.set(a.saturating_sub(2));
    } else if a < 10 {
        ANIMATION.set(a + 1);
    }
}

/// `drawDirectionIndicator`'s angle, each frame: the way to the target, clockwise from up in
/// degrees, chased (`angle.chase(targetAngle, .25, EXP)`, `tickChaser`) unless still fading
/// in; the value before the chase (`getValue(0)`) snapped to 22.5 degrees.
fn snapped_angle(host: &dyn ClientHost) -> Option<f32> {
    let d = on_screen(host, LAST.get()?)?;
    if d[0] == 0.0 && d[1] == 0.0 {
        return None;
    }
    let target = d[0].atan2(-d[1]).to_degrees();
    let (mut value, _) = ANGLE.get();
    if ANIMATION.get() < 10 {
        value = target;
    }
    // `AngleHelper.getShortestAngleDiff`, a quarter of it each frame.
    let diff = (target - value + 540.0).rem_euclid(360.0) - 180.0;
    ANGLE.set((value + diff * 0.25, value));
    // `(snapSize * Math.round(angle / snapSize)) % 360`.
    Some((22.5 * (value / 22.5 + 0.5).floor()).rem_euclid(360.0))
}

/// `onRenderCrosshairOverlay` with `textured`: the sheet's frame for the snapped angle (one 16
/// pixel frame a 22.5 degrees, down the sheet, clockwise from up), on a quad from -1 to 1
/// scaled by `indicatorScale` (1) * 0.75 * 12, white at the fade-in squared.
pub(super) fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext) {
    let a = ANIMATION.get();
    if a == 0 || host.local_player().is_none() {
        return;
    }
    let Some(angle) = snapped_angle(host) else {
        return;
    };
    let progress = (a as f32 / 10.0).min(1.0);
    let alpha = progress * progress;
    let [w, h] = draw.size();
    let half = 0.75 * 12.0;
    let frame = ((angle / 22.5) as i32).rem_euclid(16) as f32;
    let tint = (((alpha * 255.0).round() as u32) << 24) | 0x00FF_FFFF;
    draw.sprite(
        INDICATOR,
        [0.0, frame * 16.0, 16.0, 16.0],
        [w / 2.0 - half, h / 2.0 - half, half * 2.0, half * 2.0],
        Some(tint),
    );
}

/// `PonderGuiTextures.PLACEMENT_INDICATOR_SHEET`.
const INDICATOR: &str = "create:gui/placement_indicator";

/// The ghost at the current target (`GhostBlocks.renderAll`): shown while a helper has one.
pub(super) fn draw_ghost(
    host: &dyn ClientHost,
    event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
) {
    let Some(target) = TARGET.get() else {
        return;
    };
    // `getCurrentAlpha`.
    let progress = (ANIMATION.get() as f32 / 10.0).min(1.0);
    GHOST.with_borrow(|g| {
        if !g.is_empty() {
            super::ghost::draw(host, event, g, target, progress);
        }
    });
}

/// The place, the ghost's state and the item of [`target`].
#[cfg(test)]
pub(super) fn target_for_tests(
    host: &mut dyn ServerHost,
    player: PlayerRef,
) -> Option<([i32; 3], String, String)> {
    target(host, player).map(|sent| (sent.at, sent.ghost, sent.item))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::interaction::TestClient;
    use crate::glue::trains::test_server::{SHAFT_X, TestServer, isolated_assembly};
    use crate::platform::{LevelDimension, LogicalSide};

    fn sent() -> Sent {
        Sent {
            at: [2, 64, 1],
            from: [1, 64, 1],
            ghost: SHAFT_X.to_owned(),
            item: "create:shaft".to_owned(),
        }
    }

    #[test]
    fn a_client_that_started_over_is_told_its_target_again() {
        crate::glue::clients::tests::told_again(CHANNEL, |s, p| tell(s, p, Some(sent())));
    }

    /// The helper's item on the block whose target was told: nothing is placed by the client.
    #[test]
    fn the_client_leaves_the_helpers_click_to_the_server() {
        isolated_assembly(
            "glue::interaction::placement::tests::the_client_leaves_the_helpers_click_to_the_server",
            || {
                let (shaft, stone) = ("create:shaft", "minecraft:stone");
                let (mut server, _) = TestServer::with_create(&[], &[shaft, stone]);
                server.fake.join(1, 1);
                let player = crate::glue::player_of(&server, 1).unwrap();
                let mut client = TestClient {
                    server,
                    player,
                    head: None,
                    main_hand: None,
                    target: None,
                };
                let takes = |client: &mut TestClient, item: &str, pos| {
                    let stack = client.server.stack_of(item, 2);
                    let click = crate::platform::__private::parts_installation::block_click(
                        LogicalSide::Client,
                        LevelDimension::Overworld,
                        pos,
                        BlockHit::new([1.5, 64.5, 1.5], [0, 1, 0], false),
                        Hand::Main,
                        Some(&stack),
                        (1, 0),
                    );
                    takes_click(client, &click)
                };
                assert!(!takes(&mut client, shaft, sent().from));
                from_server(&message(Some(sent())));
                assert_eq!(
                    (TARGET.get(), LAST.get()),
                    (Some(sent().at), Some(sent().at))
                );
                assert!(takes(&mut client, shaft, sent().from));
                assert!(!takes(&mut client, shaft, sent().at));
                assert!(!takes(&mut client, stone, sent().from));
                client.server.sneaking = true;
                assert!(!takes(&mut client, shaft, sent().from));
                client.server.sneaking = false;
                from_server(&message(None));
                assert!(!takes(&mut client, shaft, sent().from));
            },
        );
    }
}
