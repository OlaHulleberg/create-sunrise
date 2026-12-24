//! What clients draw of Create's logistics, from the server's last word on each channel and
//! run on tick by tick as the server runs it: depots' stacks sliding to the centre
//! (`DepotRenderer`), belts' segments, pulleys and items (`BeltRenderer`), arms
//! (`ArmRenderer`) and ejectors' plates and stacks in flight (`EjectorRenderer`). Each is drawn
//! by the kinetic block entity's renderer every frame, between the last tick and the next.

use super::super::kept::Kept;
use super::super::{nearby, states};
use super::items::stack_of;
use crate::glue::kinetics;
use crate::glue::names::Named as _;
use crate::glue::owned::OwnedEquipment as _;
use crate::platform::HostBlockStates as _;
use crate::platform::{
    BlockEntityDataReceivedEvent, BlockEntityDataSource, BlockEntityDrawContext, BlockEntityPart,
    BlockEntityRenderBoundingBoxEvent, BlockPart, ClientHost, Compound, Host, ItemDisplayContext,
    SoundSource, Tag,
};
use create_engine::Block;
use create_engine::arm;
use create_engine::belt;
use create_engine::client::{self as parts, Model};
use create_engine::depot;
use create_engine::ejector;
use create_engine::kinetics::{Axis, Dir};
use create_engine::math::{Mat4, Vec3};
use create_engine::place::mth_sin;
use std::cell::RefCell;
use std::collections::HashMap;

/// A depot a client draws: its contents and where its held stack was a tick ago.
struct ClientDepot {
    contents: depot::Contents,
    prev: depot::Held,
}

/// A belt a client draws: what the server last said, run on, and where its items were a tick
/// ago (for as long as the same items are on it).
struct ClientBelt {
    contents: belt::Contents,
    prev: Vec<f32>,
}

/// An arm a client draws: the server's last word and how far its move has come here.
struct ClientArm {
    shown: arm::Shown,
    progress: f32,
    prev: f32,
}

/// Whether the ejector at `pos` this client shows has its plate down and charged (an unknown
/// one counts as charged).
pub(crate) fn ejector_charged(pos: [i32; 3]) -> bool {
    CLIENT.with_borrow(|c| {
        c.ejectors
            .get(&pos)
            .is_none_or(|e| e.shown.state == ejector::State::Charged)
    })
}

/// An ejector a client draws: the server's last word and ticks since.
struct ClientEjector {
    shown: ejector::Shown,
    ticks: i32,
}

#[derive(Default)]
struct Client {
    depots: Kept<ClientDepot>,
    sliding: Vec<[i32; 3]>,
    /// Depots holding a stack that stands upright, facing the camera.
    upright_depots: std::collections::HashSet<[i32; 3]>,
    belts: Kept<ClientBelt>,
    /// The controller of each belt segment, and what each controller carries
    /// (`BeltBlockEntity.passengers`), for collision.
    segments: HashMap<[i32; 3], [i32; 3]>,
    riders: Kept<Vec<u32>>,
    arms: Kept<ClientArm>,
    ejectors: Kept<ClientEjector>,
    /// Client ticks so far (`AnimationTickHolder.ticks`): belts scroll their texture by them.
    ticks: u64,
    /// The standalone models drawn with the terrain's sprites, resolved when models are baked
    /// (`Logistics::models_baked`): a riding block's renderer has no host to resolve them with.
    models: HashMap<&'static str, crate::platform::ModelRef>,
    /// Flaps swinging back to rest, by block and side (`flaps::FUNNEL` for a funnel's): where
    /// they were a tick ago and are now (`LerpedFloat` chasing 0 at 0.05, exponentially).
    flaps: HashMap<([i32; 3], u8), (f32, f32)>,
    /// When each funnel and tunnel last flapped, as it was last told (`flaps::KEY`).
    flapped: HashMap<[i32; 3], i32>,
}

/// The flaps' models (`AllPartialModels.FUNNEL_FLAP`, `BELT_FUNNEL_FLAP`, `BELT_TUNNEL_FLAP`).
pub const FLAP_MODELS: [&str; 3] = [
    "create:block/funnel/flap",
    "create:block/belt_funnel/flap",
    "create:block/belt_tunnel/flap",
];

thread_local! {
    static CLIENT: RefCell<Client> = RefCell::new(Client::default());
}

/// The client left its world: forget depots and belts.
pub fn reset_logistics() {
    GLIDE.set(false);
    CLIENT.with_borrow_mut(|c| {
        c.depots.clear();
        c.sliding.clear();
        c.belts.clear();
        c.segments.clear();
        c.riders.clear();
        c.flaps.clear();
        c.flapped.clear();
    });
}

/// Depots and belts in `columns` left this client's view, or are told anew.
pub fn forget_columns(columns: &nearby::Columns) {
    CLIENT.with_borrow_mut(|c| {
        c.depots.forget_columns(columns);
        c.belts.forget_columns(columns);
        c.riders.forget_columns(columns);
        c.sliding.retain(|p| !columns.contains(&nearby::column(*p)));
        c.segments
            .retain(|_, c| !columns.contains(&nearby::column(*c)));
    });
}

/// As [`forget_columns`], for arms and ejectors.
pub fn forget_arms(columns: &nearby::Columns) {
    CLIENT.with_borrow_mut(|c| {
        c.arms.forget_columns(columns);
        c.ejectors.forget_columns(columns);
    });
}

/// Forget arms and ejectors.
pub fn reset_arms() {
    CLIENT.with_borrow_mut(|c| {
        c.arms.clear();
        c.ejectors.clear();
    });
    SELECTED.with_borrow_mut(Vec::clear);
}

thread_local! {
    /// The arm points this client's player chose with the arm item, and whether each is an input.
    static SELECTED: RefCell<Vec<([i32; 3], bool)>> = const { RefCell::new(Vec::new()) };
}

/// The server's word on the arm points this player chose.
pub fn selection_message(mut data: &[u8]) {
    let list = arm::decode_points(&mut data).unwrap_or_default();
    SELECTED.with_borrow_mut(|s| *s = list);
}

thread_local! {
    /// The block this player chose as the next ejector's target (`EjectorTargetHandler`'s
    /// `currentSelection`, kept on the server), and the hovered block the arc was last made for.
    static EJECTOR_SEL: std::cell::Cell<Option<[i32; 3]>> = const { std::cell::Cell::new(None) };
    static ARC: RefCell<Option<([i32; 3], ejector::Launcher)>> = const { RefCell::new(None) };
}

static DUST: std::sync::OnceLock<crate::platform::ParticleKey> = std::sync::OnceLock::new();

/// The particle the ejector's arc is drawn with.
pub fn register_particles(r: &mut dyn crate::platform::Registrar) {
    let _ = DUST.set(r.particle_key("minecraft:dust"));
}

/// The server's word on this player's ejector target (none: an empty message).
pub fn ejector_target_message(data: &[u8]) {
    let pos = (data.len() == 12).then(|| {
        let int = |i: usize| i32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
        [int(0), int(4), int(8)]
    });
    EJECTOR_SEL.set(pos);
    ARC.with_borrow_mut(|a| *a = None);
}

/// What the main hand holds, by id.
fn main_hand(host: &dyn ClientHost) -> Option<String> {
    let player = host.local_player()?;
    super::super::items::held(host, player, crate::platform::Hand::Main)
        .map(|s| s.item().name(host))
}

/// The target of the ejector a wrench looks at (`checkForWrench`): `h` ahead along its facing
/// and `v` up, none while it targets itself.
fn wrench_target(host: &dyn ClientHost) -> Option<[i32; 3]> {
    let Some(crate::platform::CrosshairTarget::Block { pos, .. }) = host.crosshair_target() else {
        return None;
    };
    let at = [pos.x, pos.y, pos.z];
    let state = host.level(host.dimension())?.block_state(host, at)?;
    let (block, info) = crate::glue::client_state(host, state)?;
    if block != Block::WeightedEjector {
        return None;
    }
    let (h, v) = CLIENT.with_borrow(|c| c.ejectors.get(&at).map(|e| (e.shown.h, e.shown.v)))?;
    let o = info.facing?.offset();
    let t = [at[0] + o[0] * h, at[1] + v, at[2] + o[2] * h];
    (t != at).then_some(t)
}

/// `EjectorTargetHandler.drawArc`, each client tick: with the ejector in hand (or a wrench on
/// an ejector), dust along the arc from where an ejector would stand to the target, green when
/// straight in line, red when not.
pub fn tick_ejector_arc(host: &mut dyn ClientHost) {
    let held = main_hand(&*host);
    let wrench = crate::glue::items::is_wrench_opt(held.as_deref());
    let selection = match held.as_deref() {
        Some("create:weighted_ejector") => EJECTOR_SEL.get(),
        _ if wrench => wrench_target(&*host),
        _ => None,
    };
    let Some(sel) = selection else {
        return;
    };
    let Some(crate::platform::CrosshairTarget::Block { pos, hit, .. }) = host.crosshair_target()
    else {
        return;
    };
    let mut pos = [pos.x, pos.y, pos.z];
    if !wrench {
        pos = [0, 1, 2].map(|k| pos[k] + hit.face[k]);
    }
    let Some((valid, d, launcher)) = arc_for(sel, pos) else {
        return;
    };
    let Some(&dust) = DUST.get() else {
        return;
    };
    let total = launcher.total_ticks() + 3.0;
    let segments = (total as i32) / 3 + 1;
    let offset = total / f64::from(segments);
    let color: u32 = if valid.0 { 0x9E_DE73 } else { 0xFF_7171 };
    let rgb = [16, 8, 0].map(|s| ((color >> s) & 255) as f32 / 255.0);
    let options = crate::platform::ParticleOptions::dust(dust, rgb, 1.0);
    let now = host
        .level(host.dimension())
        .and_then(|l| l.game_time(&*host))
        .unwrap_or(0) as f64;
    for i in 0..segments {
        let ticks = ((now / 3.0) % offset) + f64::from(i) * offset;
        let v = launcher.global_pos(ticks, d, pos);
        let at = [
            v[0] + f64::from(valid.1[0]),
            v[1],
            v[2] + f64::from(valid.1[2]),
        ];
        host.add_particle(&options, at, [0.0; 3]);
    }
}

/// The arc from `pos` to `sel` (`drawArc`): whether `pos` is straight in line, the offset to
/// the nearest place that is, the direction thrown, and its launcher.
fn arc_for(sel: [i32; 3], pos: [i32; 3]) -> Option<((bool, [i32; 3]), Dir, ejector::Launcher)> {
    let diff = [0, 1, 2].map(|k| sel[k] - pos[k]);
    let valid_x = if diff[2].abs() > diff[0].abs() {
        0
    } else {
        diff[0]
    };
    let valid_z = if diff[2].abs() < diff[0].abs() {
        0
    } else {
        diff[2]
    };
    let valid_pos = [sel[0] - valid_x, sel[1] - diff[1], sel[2] - valid_z];
    // `getValidTargetDirection(validPos)`.
    let (dx, dz) = (sel[0] - valid_pos[0], sel[2] - valid_pos[2]);
    if (dx, dz) == (0, 0) || dx.abs() > ejector::MAX_DISTANCE || dz.abs() > ejector::MAX_DISTANCE {
        return None;
    }
    let d = match (dx, dz) {
        (0, z) if z < 0 => Dir::North,
        (0, _) => Dir::South,
        (x, 0) if x < 0 => Dir::West,
        (_, 0) => Dir::East,
        _ => return None,
    };
    let launcher = ejector::Launcher::new((valid_x + valid_z).abs(), diff[1]);
    let valid = diff[0] == valid_x && diff[2] == valid_z;
    let off = [diff[0] - valid_x, 0, diff[2] - valid_z];
    Some(((valid, off), d, launcher))
}

/// `EjectorTargetHandler.drawOutline` (the target, in its shape's bounds) and the arc's start
/// (`chaseAABB("valid", ..)`: a flat square where the ejector would stand).
fn draw_ejector_target(host: &dyn ClientHost, lines: &mut Vec<crate::platform::WorldLine>) {
    let held = main_hand(host);
    let wrench = crate::glue::items::is_wrench_opt(held.as_deref());
    let sel = match held.as_deref() {
        Some("create:weighted_ejector") => EJECTOR_SEL.get(),
        _ if wrench => wrench_target(host),
        _ => None,
    };
    let Some(sel) = sel else {
        return;
    };
    let boxes = host
        .level(host.dimension())
        .and_then(|l| l.block_state(host, sel))
        .and_then(|s| s.outline(&host.block_states()).map(<[_]>::to_vec))
        .unwrap_or_default();
    let (mut lo, mut hi) = ([1.0f64; 3], [0.0f64; 3]);
    for b in &boxes {
        for k in 0..3 {
            lo[k] = lo[k].min(b[k]);
            hi[k] = hi[k].max(b[k + 3]);
        }
    }
    if boxes.is_empty() {
        (lo, hi) = ([0.0; 3], [1.0; 3]);
    }
    let min = [0, 1, 2].map(|k| f64::from(sel[k]) + lo[k] - 0.002);
    let max = [0, 1, 2].map(|k| f64::from(sel[k]) + hi[k] + 0.002);
    box_lines(lines, min, max, 0xFFFF_CB74);
    let Some(crate::platform::CrosshairTarget::Block { pos, hit, .. }) = host.crosshair_target()
    else {
        return;
    };
    let mut pos = [pos.x, pos.y, pos.z];
    if !wrench {
        pos = [0, 1, 2].map(|k| pos[k] + hit.face[k]);
    }
    if let Some(((valid, off), _, _)) = arc_for(sel, pos) {
        let at = [pos[0] + off[0], pos[1], pos[2] + off[2]].map(f64::from);
        let color = if valid { 0xFF9E_DE73 } else { 0xFFFF_7171 };
        box_lines(lines, at, [at[0] + 1.0, at[1], at[2] + 1.0], color);
    }
}

/// `Mode.TAKE`'s and `Mode.DEPOSIT`'s colours.
const TAKE_COLOR: u32 = 0xFF7F_CDE0;
const DEPOSIT_COLOR: u32 = 0xFFDD_C166;

/// `ArmInteractionPointHandler.drawOutlines`: with the arm item in the main hand, the points
/// chosen for it; with a wrench, the points of the arm looked at (`checkForWrench`). Each is
/// outlined by its block's shape, in its mode's colour.
pub fn prepare_arm_points(
    host: &dyn ClientHost,
    event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
) {
    let Some(player) = host.local_player() else {
        return;
    };
    let held = super::super::items::held(host, player, crate::platform::Hand::Main)
        .map(|s| s.item().name(host));
    let points = match held.as_deref() {
        Some("create:mechanical_arm") => SELECTED.with_borrow(Clone::clone),
        Some(id) if crate::glue::items::is_wrench_id(id) => {
            let Some(crate::platform::CrosshairTarget::Block { pos, .. }) = host.crosshair_target()
            else {
                return;
            };
            let at = [pos.x, pos.y, pos.z];
            CLIENT
                .with_borrow(|c| c.arms.get(&at).map(|a| a.shown.points.clone()))
                .unwrap_or_default()
        }
        _ => Vec::new(),
    };
    let level = host.level(host.dimension());
    let mut lines = Vec::new();
    for (p, input) in points {
        let boxes = level
            .and_then(|l| l.block_state(host, p))
            .and_then(|s| s.outline(&host.block_states()).map(<[_]>::to_vec))
            .unwrap_or_default();
        let (mut lo, mut hi) = ([1.0f64; 3], [0.0f64; 3]);
        for b in &boxes {
            for k in 0..3 {
                lo[k] = lo[k].min(b[k]);
                hi[k] = hi[k].max(b[k + 3]);
            }
        }
        if boxes.is_empty() {
            (lo, hi) = ([0.0; 3], [1.0; 3]);
        }
        let min = [0, 1, 2].map(|k| f64::from(p[k]) + lo[k] - 0.002);
        let max = [0, 1, 2].map(|k| f64::from(p[k]) + hi[k] + 0.002);
        let color = if input { TAKE_COLOR } else { DEPOSIT_COLOR };
        box_lines(&mut lines, min, max, color);
    }
    draw_ejector_target(host, &mut lines);
    crate::glue::subsystem::prepare_lines(event, &lines);
}

/// The twelve edges of a box, as Create's outliner draws them (1/16 of a block wide).
pub(crate) fn box_lines(
    lines: &mut Vec<crate::platform::WorldLine>,
    min: [f64; 3],
    max: [f64; 3],
    color: u32,
) {
    let c = |x: usize, y: usize, z: usize| {
        [
            if x == 0 { min[0] } else { max[0] },
            if y == 0 { min[1] } else { max[1] },
            if z == 0 { min[2] } else { max[2] },
        ]
    };
    for i in 0..2 {
        for j in 0..2 {
            for (a, b) in [
                (c(0, i, j), c(1, i, j)),
                (c(i, 0, j), c(i, 1, j)),
                (c(i, j, 0), c(i, j, 1)),
            ] {
                lines.push(crate::platform::WorldLine::new(
                    a,
                    b,
                    color,
                    2.0,
                    crate::platform::WorldDepth::Tested,
                ));
            }
        }
    }
}

/// Model facts needed by logistics item layout (`DepotRenderer`, `BeltRenderer`).
/// Client rendering resolves the model; server display recording uses display item semantics.
pub(crate) trait ItemLayout {
    fn solid(&self, host: &dyn Host, id: &str) -> bool;
}

struct ClientItemLayout<'a>(&'a dyn ClientHost);
impl ItemLayout for ClientItemLayout<'_> {
    fn solid(&self, host: &dyn Host, id: &str) -> bool {
        stack_of(host, id, 1).is_some_and(|stack| {
            self.0
                .item_uses_block_light(&stack, ItemDisplayContext::Fixed)
        })
    }
}

fn block_item(host: &dyn ClientHost, id: &str) -> bool {
    ClientItemLayout(host).solid(host, id)
}

/// `PackageItem.isPackage` of an item named with its components or not.
fn package(id: &str) -> bool {
    create_engine::package::is_package(create_engine::arm::item_id(id))
}

/// Whether the logistics block at `pos` is drawn again next frame instead of kept: an
/// ejector or arm (they move their own parts), a depot whose held stack slides, a belt's
/// controller carrying items. The server touches the block entity (`SHOWN`) when what a kept
/// drawing shows changes, so it is drawn once more from the contents it sent first.
pub fn animated(
    block: Block,
    pos: [i32; 3],
    entity: crate::platform::BlockEntityDataView<'_>,
) -> bool {
    match block {
        Block::MechanicalArm | Block::WeightedEjector => true,
        // A chute's stack moves (`chute::CHUTE_MOTION`).
        Block::Chute | Block::SmartChute => matches!(
            entity.nbt().get(&super::chute::CHUTE_MOTION.into()),
            Some(Tag::Float(b)) if crate::glue::finite_f32(f32::from_bits(*b)) != 0.0
        ),
        Block::AndesiteFunnel
        | Block::BrassFunnel
        | Block::AndesiteBeltFunnel
        | Block::BrassBeltFunnel
        | Block::AndesiteTunnel
        | Block::BrassTunnel => flapping(pos),
        Block::Depot => {
            CLIENT.with_borrow(|c| c.sliding.contains(&pos) || c.upright_depots.contains(&pos))
        }
        // A turning belt scrolls its texture every frame.
        Block::Belt => CLIENT.with_borrow(|c| {
            speeds_of(entity.nbt())[0] != 0.0
                || c.belts
                    .get(&pos)
                    .is_some_and(|b| !b.contents.items.is_empty())
        }),
        _ => false,
    }
}

/// A click on a filter slot (`ValueSettingsInputHandler` cancels it on both sides), so the other
/// hand is not used after it.
pub fn predict_click(
    host: &mut dyn ClientHost,
    event: &mut crate::platform::RightClickBlockEvent<'_>,
) -> crate::platform::Flow {
    let click = event.click;
    let Some(player) = host.player(click.player) else {
        return crate::platform::Flow::Continue;
    };
    if crate::glue::items::sneaking(&*host, player) {
        return crate::platform::Flow::Continue;
    }
    let Some(state) = host
        .level(host.dimension())
        .and_then(|l| l.block_state(&*host, click.pos))
    else {
        return crate::platform::Flow::Continue;
    };
    let Some((block, info)) = crate::glue::client_state(&*host, state) else {
        return crate::platform::Flow::Continue;
    };
    if filter_slot_hit(block, &info, click)
        && click
            .stack
            .is_none_or(|s| s.item().name(&*host) != "create:clipboard")
    {
        *event.cancellation_result = crate::platform::InteractionResult::Success;
        return crate::platform::Flow::Cancel;
    }
    crate::platform::Flow::Continue
}

/// Whether `click` lands on a filter slot of the logistics block `block` (a brass funnel's, a
/// smart chute's, a brass tunnel's side's).
fn filter_slot_hit(
    block: Block,
    info: &create_engine::parts::StateInfo,
    click: &crate::platform::BlockClick<'_>,
) -> bool {
    let Some(side) = Dir::from_offset(click.hit.face) else {
        return false;
    };
    let local = [0, 1, 2].map(|i| click.hit.point[i] - f64::from(click.pos[i]));
    filter_slot(block, info, side).is_some_and(|s| create_engine::board::hits_box(s, local))
}

/// The centre of the filter slot on side `side` of the logistics block `block` (a brass
/// funnel's, a smart chute's, a brass tunnel side's), if it has one there.
pub(crate) fn filter_slot(
    block: Block,
    info: &create_engine::parts::StateInfo,
    side: Dir,
) -> Option<[f64; 3]> {
    match block {
        Block::BrassFunnel | Block::BrassBeltFunnel => info
            .facing
            .and_then(|f| create_engine::funnel::filter_slot(f, info.belt_funnel, side)),
        Block::SmartChute => create_engine::chute::filter_slot(side),
        Block::BrassTunnel => match (info.axis, info.tunnel) {
            (Some(a), Some(s)) => create_engine::tunnel::filter_slot(a, s, side),
            _ => None,
        },
        _ => None,
    }
}

/// Depots' and belts' contents from the server.
pub fn logistics_message(_host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    match channel {
        depot::CHANNEL => {
            depots_from_server(data);
            true
        }
        belt::CHANNEL => {
            belts_from_server(data);
            true
        }
        belt::PASSENGERS_CHANNEL => {
            if let Some((controller, passengers)) = belt::decode_passengers(data) {
                CLIENT.with_borrow_mut(|c| {
                    if passengers.is_empty() {
                        c.riders.remove(&controller);
                    } else {
                        let bytes = 4 * passengers.len();
                        c.riders.insert(controller, passengers, bytes);
                    }
                });
            }
            true
        }
        _ => false,
    }
}

/// Flaps swing back toward rest (`tickChaser`); those at rest are forgotten.
pub fn tick_client_flaps() {
    CLIENT.with_borrow_mut(|c| {
        c.flaps.retain(|_, (prev, now)| {
            *prev = *now;
            if (*now).abs() <= 1.0e-5 {
                *now = 0.0;
                return *prev != 0.0;
            }
            *now -= *now * 0.05;
            true
        });
    });
}

/// `ChuteRenderer`: the stack a chute shows at half size, turning as it goes, between where the
/// server last put it and a tick on (`chute::CHUTE_ITEM`); a `smart` one's only under it.
fn draw_chute_item(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn Host,
    nbt: &Compound,
    smart: bool,
) {
    let Some(Tag::String(id)) = nbt.get(&super::chute::CHUTE_ITEM.into()) else {
        return;
    };
    let id = id.to_string_lossy();
    if id.is_empty() {
        return;
    }
    let float = |k: &str| match nbt.get(&k.into()) {
        Some(Tag::Float(b)) => crate::glue::finite_f32(f32::from_bits(*b)),
        _ => 0.0,
    };
    let at = float(super::chute::CHUTE_POSITION);
    let motion = float(super::chute::CHUTE_MOTION);
    let position = (at + motion * draw.partial()).min(1.0);
    if smart && position > 0.0 {
        return;
    }
    let Some(stack) = stack_of(host, &id, 1) else {
        return;
    };
    // The light inside the chute is dark; the light outside isn't readable on a client.
    if draw.light() == 0 {
        draw.set_light(0xF0F0);
    }
    draw.push();
    draw.translate([0.5, position, 0.5]);
    if package(&id) {
        draw.scale([1.5; 3]);
    } else {
        draw.scale([0.5; 3]);
        draw.rotate_about([1.0, 0.0, 0.0], position * 180.0, [0.0; 3]);
        draw.rotate_about(UP, position * 180.0, [0.0; 3]);
    }
    draw.item(&stack, ItemDisplayContext::Fixed, None, 0);
    draw.pop();
}

/// Whether a flap of the funnel or tunnel at `pos` swings.
fn flapping(pos: [i32; 3]) -> bool {
    CLIENT.with_borrow(|c| c.flaps.keys().any(|(p, _)| *p == pos))
}

/// `FlapStuffs.renderFlaps`: four flaps of model `file` on side `side` of the block, swung by
/// the flap's value, `z` further out, hinged at `pivot` (in pixels).
#[allow(clippy::too_many_arguments)]
fn draw_flaps(
    draw: &mut dyn BlockEntityDrawContext,
    file: &'static str,
    pos: [i32; 3],
    key: u8,
    side: Dir,
    z: f32,
    pivot: [f32; 3],
) {
    let t = draw.partial();
    let f = CLIENT.with_borrow(|c| {
        c.flaps
            .get(&(pos, key))
            .map_or(0.0, |(prev, now)| prev + (now - prev) * t)
    });
    // AngleHelper.horizontalAngle of the side's opposite.
    let o = side.opposite();
    let y_rot = match o {
        Dir::South => 0.0,
        Dir::West => 90.0,
        Dir::North => 180.0,
        Dir::East => 270.0,
        _ => 0.0,
    };
    let angle: f32 = if o.axis() == Axis::X { -y_rot } else { y_rot };
    let pivot = pivot.map(|v| v / 16.0);
    draw.push();
    draw.rotate_about([0.0, 1.0, 0.0], angle, [0.5; 3]);
    draw.translate([0.075 / 16.0, 0.0, z]);
    for segment in 0..4 {
        draw.push();
        draw.rotate_about([1.0, 0.0, 0.0], super::flaps::flap_angle(f, segment), pivot);
        terrain(draw, file, crate::platform::TerrainModelOptions::default());
        draw.pop();
        draw.translate([-3.05 / 16.0, 0.0, 0.0]);
    }
    draw.pop();
}

/// The flaps of the funnel or tunnel `block` at `pos` (`FunnelRenderer`, `BeltTunnelRenderer`).
fn draw_block_flaps(
    host: &dyn ClientHost,
    event: &mut crate::glue::Submit<'_>,
    block: Block,
    info: &create_engine::parts::StateInfo,
) {
    use super::flaps::FUNNEL;
    let pos = event.pos;
    match block {
        Block::AndesiteFunnel | Block::BrassFunnel => {
            if let Some(f) = info.facing.filter(|f| f.axis() != Axis::Y) {
                let file = FLAP_MODELS[0];
                let pivot = [0.0, 10.0, 9.5];
                draw_flaps(&mut *event.draw, file, pos, FUNNEL, f, 1.0 / 16.0, pivot);
            }
        }
        Block::AndesiteBeltFunnel | Block::BrassBeltFunnel => {
            use create_engine::funnel::BeltShape;
            if let Some(f) = info.facing {
                // `getFlapOffset`, negated.
                let z = match info.belt_funnel.unwrap_or_default() {
                    BeltShape::Extended => -8.0 / 16.0,
                    BeltShape::Pulling | BeltShape::Pushing => 2.0 / 16.0,
                    BeltShape::Retracted => 0.0,
                };
                let file = FLAP_MODELS[1];
                let pivot = [0.0, 10.0, 9.5];
                draw_flaps(&mut *event.draw, file, pos, FUNNEL, f, z, pivot);
            }
        }
        Block::AndesiteTunnel | Block::BrassTunnel => {
            let (Some(axis), Some(shape)) = (info.axis, info.tunnel) else {
                return;
            };
            for side in create_engine::tunnel::sides(axis, shape) {
                // A flap might be hidden: by a tunnel next to it, or an extended belt funnel
                // facing it.
                let hidden = event
                    .beside(host, side.offset())
                    .and_then(|s| crate::glue::client_state(host, s))
                    .is_some_and(|(b, i)| match b {
                        Block::AndesiteTunnel | Block::BrassTunnel => true,
                        Block::AndesiteBeltFunnel | Block::BrassBeltFunnel => {
                            i.belt_funnel == Some(create_engine::funnel::BeltShape::Extended)
                                && i.facing == Some(side.opposite())
                        }
                        _ => false,
                    });
                if !hidden {
                    let file = FLAP_MODELS[2];
                    let pivot = [0.0, 10.0, 1.0];
                    draw_flaps(&mut *event.draw, file, pos, side as u8, side, 0.0, pivot);
                }
            }
        }
        _ => {}
    }
}

/// Arms and ejectors from the server.
pub fn arms_message(host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    match channel {
        arm::CHANNEL => {
            for s in arm::decode(data) {
                CLIENT.with_borrow_mut(|c| {
                    if s.gone {
                        c.arms.remove(&s.pos);
                    } else {
                        let progress = s.progress;
                        let bytes = s.held.as_ref().map_or(0, String::len) + s.points.len() * 16;
                        c.arms.insert(
                            s.pos,
                            ClientArm {
                                shown: s,
                                progress,
                                prev: progress,
                            },
                            bytes,
                        );
                    }
                });
            }
            true
        }
        ejector::CHANNEL => {
            for s in ejector::decode(data) {
                launch_local_player(host, &s);
                CLIENT.with_borrow_mut(|c| {
                    if s.gone {
                        c.ejectors.remove(&s.pos);
                    } else {
                        let bytes = s.flying.iter().map(|(_, item)| item.len() + 32).sum();
                        c.ejectors
                            .insert(s.pos, ClientEjector { shown: s, ticks: 0 }, bytes);
                    }
                });
            }
            true
        }
        _ => false,
    }
}

/// `activateDeferred` on the client: the local player standing on an ejector that launches is
/// thrown by its own client (`isPlayerEntity != level.isClientSide`), as Create does.
/// `EjectorBlock.updateEntityAfterFallOn` for the local player: standing on a charged ejector
/// with a target ahead, its client asks the server to fire it (`EjectorTriggerPacket`).
pub fn trigger_from_local_player(host: &mut dyn ClientHost) {
    let Some(player) = host.local_player() else {
        return;
    };
    let Some(feet) = player.entity().position(&*host) else {
        return;
    };
    let below = [
        feet[0].floor() as i32,
        (feet[1] - 0.2).floor() as i32,
        feet[2].floor() as i32,
    ];
    let ready = CLIENT.with_borrow(|c| {
        c.ejectors
            .get(&below)
            .is_some_and(|e| e.shown.state == ejector::State::Charged && e.shown.h != 0)
    });
    if !ready {
        return;
    }
    let mut m = Vec::new();
    for v in below {
        m.extend(v.to_le_bytes());
    }
    super::super::net::send_to_server(host, EJECTOR_TRIGGER, &m);
}

/// Client to server: the local player stands on a charged ejector.
pub const EJECTOR_TRIGGER: &str = "create:ejector_trigger";

fn launch_local_player(host: &mut dyn ClientHost, s: &ejector::Shown) {
    if s.gone || s.state != ejector::State::Launching {
        return;
    }
    let was = CLIENT.with_borrow(|c| c.ejectors.get(&s.pos).map(|e| e.shown.state));
    if was != Some(ejector::State::Charged) {
        return;
    }
    let Some(player) = host.local_player() else {
        return;
    };
    let Some(feet) = player.entity().position(&*host) else {
        return;
    };
    let p = s.pos.map(f64::from);
    let inset = 1.0 / 16.0;
    let on = feet[0] > p[0] + inset
        && feet[0] < p[0] + 1.0 - inset
        && feet[2] > p[2] + inset
        && feet[2] < p[2] + 1.0 - inset
        && feet[1] >= p[1]
        && feet[1] <= p[1] + 1.0;
    if !on {
        return;
    }
    let Some(facing) = host
        .level(host.dimension())
        .and_then(|l| l.block_state(&*host, s.pos))
        .and_then(|state| super::super::client_state(&*host, state))
        .and_then(|(_, info)| info.facing)
    else {
        return;
    };
    let m = ejector::Launcher::new(s.h, s.v).entity_motion(facing);
    // `EjectorBlockEntity.tick`: the entity is taken off the ground, set to the middle of the
    // ejector's top, then thrown.
    let _ = player.entity().set_on_ground(&mut *host, false);
    let _ = player
        .entity()
        .set_pos(&mut *host, [p[0] + 0.5, p[1] + 1.0, p[2] + 0.5]);
    // A thrown player in an elytra keeps three quarters of the throw, looks up along the ejector
    // and deploys it, here at its next tick's start and on the server (`EjectorElytraPacket`).
    let elytra = wears_elytra(host, player);
    let m = if elytra { m.map(|v| v * 0.75) } else { m };
    let _ = player.entity().set_delta_movement(&mut *host, m);
    super::super::advancements::ejector_launched(host, s.pos, s.h, s.v);
    if elytra {
        let _ = host.set_local_rotation(create_engine::mounted::y_rot(facing), -35.0);
        GLIDE.set(true);
        let data: Vec<u8> = s.pos.iter().flat_map(|v| v.to_le_bytes()).collect();
        super::super::net::send_to_server(host, EJECTOR_ELYTRA, &data);
    }
}

thread_local! {
    /// The local player was thrown in an elytra and deploys it at its next tick's start.
    static GLIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `EjectorBlockEntity.deployElytra` for the local player thrown since its last tick
/// (`start_local_player_gliding` is called from `player_tick_pre`).
pub fn deploy_elytra(host: &mut dyn ClientHost, player: crate::platform::PlayerRef) {
    if host.local_player() == Some(player) && GLIDE.replace(false) {
        let _ = host.start_local_player_gliding();
    }
}

/// Client to server: the local player's glider deployed on ejector `pos` (`EjectorElytraPacket`).
pub const EJECTOR_ELYTRA: &str = "create:ejector_elytra";

/// `player.getItemBySlot(EquipmentSlot.CHEST).getItem() instanceof ElytraItem`: the chest item
/// has the glider component (vanilla's elytra and a modded one alike).
fn wears_elytra(host: &dyn ClientHost, player: crate::platform::PlayerRef) -> bool {
    let h: &dyn crate::platform::Host = host;
    h.living(player.entity())
        .and_then(|l| l.equipment(h, crate::platform::EquipmentSlot::Chest))
        .is_some_and(|s| {
            crate::glue::items::filters::component(h, &s, "minecraft:glider").is_some()
        })
}

fn depots_from_server(data: &[u8]) {
    for c in depot::decode(data) {
        let pos = c.pos;
        CLIENT.with_borrow_mut(|cl| {
            if c.stacks.is_empty() {
                cl.sliding.retain(|p| *p != pos);
                cl.depots.remove(&pos);
                return;
            }
            let slides = c.held.sliding() && c.stacks.iter().any(|s| s.0 == 0);
            let bytes = c.stacks.iter().map(|s| s.1.len() + 32).sum();
            let depot = ClientDepot {
                prev: c.held,
                contents: c,
            };
            if !cl.depots.insert(pos, depot, bytes) {
                return;
            }
            cl.sliding.retain(|p| *p != pos);
            if slides {
                cl.sliding.push(pos);
            }
        });
    }
}

/// What a belt holds on a client: its segments' places and its items.
fn belt_bytes(b: &belt::Contents) -> usize {
    let items = &b.items.items;
    usize::from(b.length) * 2 * std::mem::size_of::<[i32; 3]>()
        + items
            .iter()
            .map(|i| i.item.len() + std::mem::size_of_val(i))
            .sum::<usize>()
}

fn belts_from_server(data: &[u8]) {
    for contents in belt::decode(data) {
        let c = contents.controller;
        CLIENT.with_borrow_mut(|cl| {
            let old: Vec<[i32; 3]> = (cl.belts.get(&c).into_iter())
                .flat_map(|b| b.contents.chain())
                .collect();
            let segments: Vec<[i32; 3]> = contents.chain().collect();
            if contents.length == 0 {
                cl.belts.remove(&c);
                cl.riders.remove(&c);
            } else {
                let prev = contents.items.items.iter().map(|i| i.position).collect();
                let bytes = belt_bytes(&contents);
                if !cl.belts.insert(c, ClientBelt { contents, prev }, bytes) {
                    return;
                }
            }
            for p in old {
                if cl.segments.get(&p) == Some(&c) {
                    cl.segments.remove(&p);
                }
            }
            cl.segments.extend(segments.into_iter().map(|p| (p, c)));
        });
    }
}

/// `BeltBlock.getCollisionShape` on a client, from the belts and passengers the server told it
/// of ([`belt::collides_whole`]); a segment it knows no controller for is whole.
pub(super) fn belt_collides_whole(pos: [i32; 3], entity: Option<u32>) -> bool {
    CLIENT.with_borrow(|c| {
        let Some(controller) = c.segments.get(&pos) else {
            return belt::collides_whole(entity, None);
        };
        let carries = |id| {
            c.riders
                .get(controller)
                .is_some_and(|riders| riders.contains(&id))
        };
        belt::collides_whole(entity, Some(&carries))
    })
}

/// Each client tick: held stacks still sliding move on a tick (`DepotBehaviour.tick` on the
/// client).
pub fn tick_client_depots(host: &mut dyn ClientHost) {
    let sliding = CLIENT.with_borrow(|c| c.sliding.clone());
    for pos in sliding {
        let Some(held) = CLIENT.with_borrow(|c| {
            let d = c.depots.get(&pos)?;
            let item = d.contents.stacks.iter().find(|s| s.0 == 0)?.1.clone();
            Some((d.contents.held, item))
        }) else {
            CLIENT.with_borrow_mut(|c| c.sliding.retain(|p| *p != pos));
            continue;
        };
        let (mut now, item) = held;
        let prev = now;
        let up = super::items::upright(&*host, &item);
        now.slide(up);
        let still = now.sliding();
        CLIENT.with_borrow_mut(|c| {
            if let Some(d) = c.depots.get_mut(&pos) {
                d.contents.held = now;
                d.prev = prev;
            }
            if !still {
                c.sliding.retain(|p| *p != pos);
            }
        });
    }
}

/// A belt's surroundings on the client: its ending as the server last said, and the belt
/// funnels over it, which hold the items they face on the client too (`checkForFunnels` on the
/// client: blocking, never inserting).
struct ClientSide<'a> {
    host: &'a dyn ClientHost,
    level: Option<crate::platform::LevelRef>,
    ending: belt::Ending,
    controller: [i32; 3],
    segment: belt::Segment,
    length: i32,
    movement: Dir,
}

impl belt::Surroundings for ClientSide<'_> {
    fn ending(&mut self) -> belt::Ending {
        self.ending
    }
    fn insert(&mut self, _: &belt::Item) -> Option<u8> {
        None
    }
    fn process(
        &mut self,
        _: i32,
        item: &mut belt::Item,
        locked: bool,
        _: &belt::Live<'_>,
    ) -> Option<belt::Process> {
        (locked || item.locked).then_some(belt::Process::Hold)
    }
    fn funnel(&mut self, segment: i32) -> Option<(create_engine::funnel::OnBelt, Dir)> {
        let at = belt::position_for_offset(self.controller, &self.segment, self.length, segment);
        let state = self
            .level?
            .block_state(self.host, [at[0], at[1] + 1, at[2]])?;
        let (block, info) = crate::glue::client_state(self.host, state)?;
        if !matches!(block, Block::AndesiteBeltFunnel | Block::BrassBeltFunnel) {
            return None;
        }
        let on = create_engine::funnel::OnBelt {
            facing: info.facing?,
            shape: info.belt_funnel.unwrap_or_default(),
            powered: info.powered,
        };
        Some((on, self.movement))
    }
}

/// Each client tick: belts with items move them on (`BeltInventory.tick` on the client).
pub fn tick_client_belts(host: &mut dyn ClientHost) {
    CLIENT.with_borrow_mut(|c| c.ticks += 1);
    let busy: Vec<[i32; 3]> = CLIENT.with_borrow(|c| {
        c.belts
            .iter()
            .filter(|(_, b)| !b.contents.items.items.is_empty())
            .map(|(k, _)| *k)
            .collect()
    });
    if busy.is_empty() {
        return;
    }
    let level = host.local_player().and_then(|p| p.level(&*host));
    for c in busy {
        let Some(mut b) = CLIENT.with_borrow_mut(|cl| cl.belts.remove(&c)) else {
            continue;
        };
        let rpm = level.map_or(0.0, |l| kinetics::shown_speeds(&*host, l, c)[0]);
        let contents = &mut b.contents;
        let speed = belt::direction_aware_speed(rpm, contents.segment.facing);
        let horizontal = contents.segment.slope == belt::Slope::Horizontal;
        let mut side = ClientSide {
            host: &*host,
            level,
            ending: contents.ending,
            controller: c,
            segment: contents.segment,
            length: i32::from(contents.length),
            movement: belt::movement_facing(rpm, contents.segment.facing),
        };
        b.prev = contents.items.items.iter().map(|i| i.position).collect();
        contents
            .items
            .tick(i32::from(contents.length), speed, horizontal, &mut side);
        let bytes = belt_bytes(&b.contents);
        CLIENT.with_borrow_mut(|cl| cl.belts.insert(c, b, bytes));
    }
}

/// Each client tick: moving arms move on; ejectors with stacks in flight move them on, and a
/// plate winding back stops when closed.
pub fn tick_client_arms(host: &mut dyn ClientHost) {
    let level = host.local_player().and_then(|p| p.level(&*host));
    CLIENT.with_borrow_mut(|c| {
        for (pos, a) in c.arms.iter_mut() {
            a.prev = a.progress;
            if a.progress < 1.0 {
                let s = level.map_or(0.0, |l| kinetics::shown_speeds(&*host, l, *pos)[0]);
                a.progress = (a.progress + arm::step(s)).min(1.0);
            }
        }
        for e in c.ejectors.values_mut() {
            let busy = !e.shown.flying.is_empty()
                || (e.shown.state == ejector::State::Retracting
                    && e.shown.lid > 0.0
                    && e.shown.wind_up > 0.0);
            if !busy {
                continue;
            }
            e.ticks += 1;
            if e.shown.state == ejector::State::Retracting && e.shown.lid > 0.0 {
                e.shown.lid = (e.shown.lid - e.shown.wind_up).max(0.0);
            }
            let max = e.shown.max_time();
            let landed = e
                .shown
                .flying
                .iter()
                .all(|(t, _)| (*t + e.ticks) as f32 > max + 1.0);
            if landed {
                e.shown.flying.clear();
            }
        }
    });
}

/// `m` (a move, a turn and a scale along its own axes, as the engine's renderer poses are) as
/// those three: the move, the turn's axis and angle in degrees (None for none), the scale.
/// None for a pose that flattens everything.
#[allow(clippy::type_complexity)]
pub(crate) fn decompose(m: Mat4) -> Option<([f32; 3], Option<([f32; 3], f32)>, [f32; 3])> {
    let a = m.to_cols_array();
    let col = |i: usize| Vec3::new(a[4 * i], a[4 * i + 1], a[4 * i + 2]);
    let (c0, c1, c2) = (col(0), col(1), col(2));
    let mut s = [c0.length(), c1.length(), c2.length()];
    if s.iter().any(|v| v.abs() < 1e-6) {
        return None;
    }
    if c0.cross(c1).dot(c2) < 0.0 {
        s[0] = -s[0];
    }
    let (x, y, z) = (c0 * (1.0 / s[0]), c1 * (1.0 / s[1]), c2 * (1.0 / s[2]));
    // The turn's quaternion (Shepperd's method), then its axis and angle.
    let (m00, m11, m22) = (x.x, y.y, z.z);
    let trace = m00 + m11 + m22;
    let (qw, qx, qy, qz) = if trace > 0.0 {
        let t = (trace + 1.0).sqrt() * 2.0;
        (0.25 * t, (y.z - z.y) / t, (z.x - x.z) / t, (x.y - y.x) / t)
    } else if m00 > m11 && m00 > m22 {
        let t = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        ((y.z - z.y) / t, 0.25 * t, (y.x + x.y) / t, (z.x + x.z) / t)
    } else if m11 > m22 {
        let t = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        ((z.x - x.z) / t, (y.x + x.y) / t, 0.25 * t, (z.y + y.z) / t)
    } else {
        let t = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        ((x.y - y.x) / t, (z.x + x.z) / t, (z.y + y.z) / t, 0.25 * t)
    };
    let half = qw.clamp(-1.0, 1.0).acos();
    let sin = half.sin();
    let turn =
        (sin.abs() > 1e-6).then(|| ([qx / sin, qy / sin, qz / sin], (2.0 * half).to_degrees()));
    Some(([a[12], a[13], a[14]], turn, s))
}

/// Applies the pose `m` to what is drawn next.
fn pose(draw: &mut dyn BlockEntityDrawContext, m: Mat4) {
    let Some((at, turn, s)) = decompose(m) else {
        return;
    };
    draw.translate(at);
    if let Some((axis, degrees)) = turn {
        draw.rotate_about(axis, degrees, [0.0; 3]);
    }
    if s != [1.0; 3] {
        draw.scale(s);
    }
}

const UP: [f32; 3] = [0.0, 1.0, 0.0];
const CENTRE: [f32; 3] = [0.5, 0.5, 0.5];

fn axis_vector(axis: Axis) -> [f32; 3] {
    match axis {
        Axis::X => [1.0, 0.0, 0.0],
        Axis::Y => [0.0, 1.0, 0.0],
        Axis::Z => [0.0, 0.0, 1.0],
    }
}

/// A partial model's block (`create:part_*`), at its `up` state.
fn partial(draw: &mut dyn BlockEntityDrawContext, name: &str) {
    if let Some(b) = states::partial(name) {
        crate::glue::states::draw_block(&mut *draw, b, &[("facing", "up")]);
    }
}

/// Draws `count` of item `id` as it lies (`ItemDisplayContext.FIXED`).
fn item(draw: &mut dyn BlockEntityDrawContext, host: &dyn Host, id: &str) {
    if let Some(stack) = stack_of(host, id, 1) {
        draw.item(&stack, ItemDisplayContext::Fixed, None, 0);
    }
}

/// The speeds a kinetic block entity's data holds (`kinetics`' `Speeds`).
fn speeds_of(data: &Compound) -> [f32; 2] {
    match data.get(&"Speeds".into()) {
        Some(Tag::List(l)) => {
            let at = |i: usize| match l.get(i) {
                Some(Tag::Float(bits)) => crate::glue::finite_f32(f32::from_bits(*bits)),
                _ => 0.0,
            };
            [at(0), at(1)]
        }
        _ => [0.0; 2],
    }
}

/// The kinetic block entity's second renderer: what logistics draws.
pub struct LogisticsEntity;

#[crate::platform::sunrise_part]
impl BlockPart for LogisticsEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for LogisticsEntity {
    /// `FunnelFlapPacket`, `TunnelFlapPacket`: the flaps the server noted start to swing (`flap`:
    /// out 1, in -1), a funnel's with its sound.
    fn block_entity_data_received(&self, event: &mut BlockEntityDataReceivedEvent<'_>) {
        let Some(pos) = event.subject.with_view(|v| v.position()) else {
            return;
        };
        let Some((at, flaps)) = super::flaps::read(event.tag, pos) else {
            return;
        };
        let with_chunk = matches!(event.source, BlockEntityDataSource::Chunk);
        let new = CLIENT.with_borrow_mut(|c| {
            let seen = c.flapped.insert(pos, at);
            let new = create_engine::funnel::new_flap(seen, at, with_chunk);
            if new {
                for (side, inward) in &flaps {
                    let e = c.flaps.entry((pos, *side)).or_insert((0.0, 0.0));
                    e.1 = if *inward { -1.0 } else { 1.0 };
                }
            }
            new
        });
        if !new {
            return;
        }
        for (side, _) in flaps {
            crate::glue::processing::play_locally(
                event.subject.host(),
                pos.map(|v| f64::from(v) + 0.5),
                SoundSource::Blocks,
                &create_engine::funnel::flap_sound(side != super::flaps::FUNNEL),
            );
        }
    }

    fn block_entity_submit(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        if let Some(mut event) = crate::glue::Submit::of(event) {
            self.submit(host, &mut event);
        }
    }

    /// A belt's controller draws all its items: it is in view while any of the belt is.
    fn block_entity_render_bounding_box(
        &self,
        _host: &dyn ClientHost,
        event: &mut BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        let pos = event.pos;
        // `ChuteBlockEntity.createRenderBoundingBox`: what it lifts from up to 3 blocks below.
        if let Some(Tag::Float(at)) = event.entity.nbt().get(&super::chute::CHUTE_POSITION.into())
            && f32::from_bits(*at) <= 0.0
        {
            event.bounds[1] = event.bounds[1].min(-3.0);
        }
        let Some((seg, length)) = CLIENT.with_borrow(|c| {
            c.belts
                .get(&pos)
                .map(|b| (b.contents.segment, i32::from(b.contents.length)))
        }) else {
            return;
        };
        let ends = [0, length - 1].map(|i| belt::position_for_offset(pos, &seg, length, i));
        let b = &mut *event.bounds;
        for e in ends {
            for k in 0..3 {
                let rel = (e[k] - pos[k]) as f32;
                b[k] = b[k].min(rel);
                b[k + 3] = b[k + 3].max(rel + 1.0);
            }
        }
    }
}

impl LogisticsEntity {
    fn submit(&self, host: &dyn crate::platform::ClientHost, event: &mut crate::glue::Submit<'_>) {
        let Some((block, info)) = crate::glue::client_state(host, event.state) else {
            return;
        };
        if matches!(block, Block::Chute | Block::SmartChute) {
            let smart = block == Block::SmartChute;
            draw_chute_item(&mut *event.draw, host, event.entity.nbt(), smart);
        }
        if create_engine::filter_box::shows(block) {
            draw_filter_boxes(
                &mut *event.draw,
                host,
                block,
                &info,
                event.entity.nbt(),
                0.0,
            );
            return;
        }
        draw_block_flaps(host, event, block, &info);
        if matches!(
            block,
            Block::BrassFunnel | Block::BrassBeltFunnel | Block::SmartChute | Block::BrassTunnel
        ) {
            draw_filter(&mut *event.draw, host, block, &info, event.entity.nbt());
            return;
        }
        if !matches!(
            block,
            Block::Belt | Block::Depot | Block::WeightedEjector | Block::MechanicalArm
        ) {
            return;
        }
        let pos = event.pos;
        let speeds = speeds_of(event.entity.nbt());
        let draw = &mut *event.draw;
        let partial_tick = draw.partial();
        // The camera from the block entity, for the items standing upright to face.
        let eye = host
            .camera()
            .map(|c| [0, 1, 2].map(|k| (c.position[k] - f64::from(pos[k])) as f32));
        match block {
            Block::Belt => {
                let color = super::belt::color_in(event.entity.nbt());
                // `BeltVisual.collectCrumblingInstances`, and the casing a cased belt's model has.
                draw.crumbling(true);
                draw_segment(draw, block, &info, pos, speeds, color.as_deref());
                let cased = event
                    .state
                    .property(
                        &crate::platform::HostBlockStates::block_states(host),
                        "casing",
                    )
                    .ok()
                    .flatten()
                    == Some("true");
                if cased && let Some(seg) = info.belt {
                    draw_casing(draw, &seg, event.entity.nbt());
                }
                draw.crumbling(false);
                draw_belt_items(draw, host, pos, partial_tick, eye);
            }
            Block::Depot => draw_depot(draw, host, pos, partial_tick, eye),
            Block::WeightedEjector => {
                draw_depot(draw, host, pos, partial_tick, eye);
                if let Some(facing) = info.facing {
                    draw_ejector(draw, host, pos, facing, partial_tick);
                }
            }
            Block::MechanicalArm => draw_arm(draw, host, pos, speeds[0], partial_tick),
            _ => {}
        }
    }
}

/// A belt segment riding a moving structure, still: `BeltRenderer`'s halves and pulley in its
/// dye, and the casing of a `cased` one (`BeltModel`), from its block entity data `nbt`.
fn draw_riding_belt(
    draw: &mut dyn BlockEntityDrawContext,
    info: &create_engine::parts::StateInfo,
    cased: bool,
    pos: [i32; 3],
    nbt: &Compound,
) {
    draw_segment(
        draw,
        Block::Belt,
        info,
        pos,
        [0.0; 2],
        super::belt::color_in(nbt).as_deref(),
    );
    if cased && let Some(seg) = info.belt {
        draw_casing(draw, &seg, nbt);
    }
}

/// `BeltRenderer`: the segment's halves, their texture scrolling as the belt turns (and drawn
/// in its dye's colour), and the pulley turning on the belt's axis, posed partials `kinetics`
/// leaves to logistics.
fn draw_segment(
    draw: &mut dyn BlockEntityDrawContext,
    block: Block,
    info: &create_engine::parts::StateInfo,
    pos: [i32; 3],
    speeds: [f32; 2],
    color: Option<&str>,
) {
    let tick = CLIENT.with_borrow(|c| c.ticks) as f64 + f64::from(draw.partial());
    for d in parts::draws(block, info, pos, speeds) {
        match d.model {
            Model::Belt(seg, bottom) => {
                let Some(name) = belt::partial(&seg, bottom) else {
                    continue;
                };
                draw.push();
                pose(draw, belt::segment_pose(&seg));
                if !scrolled(draw, &seg, name, speeds[0], color, tick, bottom) {
                    partial(draw, name);
                }
                draw.pop();
            }
            Model::BeltPulley(seg) => {
                draw.push();
                draw.spin(axis_vector(d.axis), CENTRE, d.rpm * 0.3, d.phase);
                pose(draw, belt::pulley_pose(&seg));
                partial(draw, "part_belt_pulley");
                draw.still();
                draw.pop();
            }
            _ => {}
        }
    }
}

/// The belt partial `name` drawn with its sprite shifted (`shiftUVScrolling`): true when it was
/// drawn so, false when it is drawn as it is (still and undyed, or its model is not there).
#[allow(clippy::too_many_arguments)]
fn scrolled(
    draw: &mut dyn BlockEntityDrawContext,
    seg: &belt::Segment,
    name: &str,
    speed: f32,
    color: Option<&str>,
    tick: f64,
    bottom: bool,
) -> bool {
    let Some(offset) = belt::scroll(seg, speed, color.is_some(), tick, bottom) else {
        return false;
    };
    let Some(file) = belt::partial_model(name) else {
        return false;
    };
    let (source, target) = belt::sprite_shift(seg, color, bottom);
    // The belt sprites are 16 by 16, the scrolling ones 16 by 32.
    let shift = crate::platform::TerrainUvShift::new(source, &target, [1.0, 0.5], [0.0, offset]);
    let options = crate::platform::TerrainModelOptions::default().with_uv_shift(shift);
    terrain(draw, file, options)
}

/// A cased segment's casing, its block model drawn by its block entity (`BeltModel`): the brass
/// casing's model with its sprite swapped for its material's (`belt::casing_draw`: none for
/// brass, the andesite casing's or an addon's), and the material's cover over a horizontal one a
/// block stands on. No casing name, or one no registration names here (an addon's that is gone),
/// draws the brass casing's model as it is, without a cover (`belt::casing_draw_saved`).
fn draw_casing(draw: &mut dyn BlockEntityDrawContext, seg: &belt::Segment, nbt: &Compound) {
    let saved = match nbt.get(&super::BELT_CASING.into()) {
        Some(Tag::String(k)) => k.to_string_lossy(),
        _ => "".into(),
    };
    // No casing name or one no registration has (its mod is gone) draws Create's brass casing
    // model without a cover, as `BeltModel.getQuads` does for `casing=true`.
    let casing = super::casing::saved_on_client(&saved);
    let covered = matches!(nbt.get(&super::BELT_COVERED.into()), Some(Tag::Byte(1)));
    let d = belt::casing_draw_saved(seg, &casing, covered);
    let options = match d.sprite {
        Some(sprite) => crate::platform::TerrainModelOptions::default().with_uv_shift(
            crate::platform::TerrainUvShift::new(
                belt::CASING_SPRITE,
                sprite,
                [1.0, 1.0],
                [0.0, 0.0],
            ),
        ),
        None => crate::platform::TerrainModelOptions::default(),
    };
    let (file, x, y) = d.model;
    draw.push();
    // A block state variant's turns: x first, then y, both clockwise.
    draw.rotate_about([0.0, 1.0, 0.0], -(y as f32), [0.5; 3]);
    draw.rotate_about([1.0, 0.0, 0.0], -(x as f32), [0.5; 3]);
    terrain(draw, file, options);
    draw.pop();
    if let Some(cover) = d.cover {
        terrain(draw, cover, crate::platform::TerrainModelOptions::default());
    }
}

/// Draws the standalone model `file`: false when it is not there.
fn terrain(
    draw: &mut dyn BlockEntityDrawContext,
    file: &'static str,
    options: crate::platform::TerrainModelOptions<'_>,
) -> bool {
    let Some(model) = CLIENT.with_borrow(|c| c.models.get(file).copied()) else {
        return false;
    };
    draw.terrain_model(model, options).is_ok()
}

/// The standalone models `terrain` draws (`standalone_models`), resolved when models are baked.
pub(super) fn models_baked(host: &dyn ClientHost) {
    let models = belt::PARTIAL_MODELS
        .iter()
        .chain(belt::CASING_MODELS.iter())
        .chain(belt::COVER_MODELS.iter())
        .chain(FLAP_MODELS.iter())
        .chain(ARM_BODY.iter())
        .copied()
        .chain(super::casing::cover_models())
        .filter_map(|file| {
            let id = crate::platform::Identifier::parse(file).ok()?;
            Some((file, host.render_assets().model(&id).ok()?))
        })
        .collect();
    CLIENT.with_borrow_mut(|c| c.models = models);
}

/// Draws a belt's items as `BeltRenderer.renderItem` does: each at its point on the belt
/// (between where it was a tick ago and where it is), tilted on a slope, turned by its angle,
/// its copies under it.
fn draw_belt_items(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn ClientHost,
    c: [i32; 3],
    t: f32,
    eye: Option<[f32; 3]>,
) {
    let Some((contents, prev)) = CLIENT.with_borrow(|cl| {
        cl.belts
            .get(&c)
            .map(|b| (b.contents.clone(), b.prev.clone()))
    }) else {
        return;
    };
    draw_belt_contents(
        draw,
        host,
        &ClientItemLayout(host),
        &contents,
        &prev,
        t,
        eye,
    );
}

/// `BeltRenderer.renderItems`: each item where it lies along the belt (from where it was a tick
/// ago, `prev`), turned and stacked as Create lays it.
fn draw_belt_contents(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn Host,
    layout: &dyn ItemLayout,
    contents: &belt::Contents,
    prev: &[f32],
    t: f32,
    eye: Option<[f32; 3]>,
) {
    let length = i32::from(contents.length);
    let same = prev.len() == contents.items.items.len();
    for (i, it) in contents.items.items.iter().enumerate() {
        let at = if same {
            prev[i] + (it.position - prev[i]) * t
        } else {
            it.position
        };
        let place = belt::item_place(&contents.segment, length, at, it.side_offset);
        let solid = layout.solid(host, &it.item);
        if super::items::upright(host, &it.item) {
            draw_upright_on_belt(draw, host, &place, it, solid, eye);
            continue;
        }
        let copies = belt::item_copies(u32::from(it.count), solid, it.angle, package(&it.item));
        draw.push();
        draw.translate([place.at.x, place.at.y, place.at.z]);
        if place.tilt != 0.0 {
            draw.rotate_about(axis_vector(place.tilt_axis), place.tilt, [0.0; 3]);
        }
        draw.rotate_about(UP, it.angle as f32, [0.0; 3]);
        for copy in copies {
            draw.push();
            pose(draw, copy);
            item(draw, host, &it.item);
            draw.pop();
        }
        draw.pop();
    }
}

/// The turn about the vertical (degrees) that faces an item at `at` toward the camera at `eye`
/// (`atan2(diff.x, diff.z) + PI` of the item less the camera); none without a camera.
pub(in crate::glue) fn facing_camera(at: [f32; 3], eye: Option<[f32; 3]>) -> f32 {
    eye.map_or(0.0, |e| {
        ((at[0] - e[0]).atan2(at[2] - e[2]) + std::f32::consts::PI).to_degrees()
    })
}

/// `BeltRenderer.renderItem` for a stack standing upright (`BeltHelper.isItemUpright`): not
/// tilted on a slope (only lifted, `slopeOffset`), turned to face the camera and set 3/32 up and
/// 1/16 out, each copy at its own angle 1/16 further back, at half size.
fn draw_upright_on_belt(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn Host,
    place: &belt::Place,
    it: &belt::Item,
    solid: bool,
    eye: Option<[f32; 3]>,
) {
    let mut at = [place.at.x, place.at.y, place.at.z];
    if place.tilt != 0.0 {
        // `item_place` lifts it up the tilted frame; upright, the lift is straight up.
        let (s, c) = place.tilt.to_radians().sin_cos();
        let (dx, dz) = match place.tilt_axis {
            Axis::Z => (-s / 8.0, 0.0),
            _ => (0.0, s / 8.0),
        };
        at = [at[0] - dx, at[1] - c / 8.0 + 1.0 / 8.0, at[2] - dz];
    }
    draw.push();
    draw.translate(at);
    draw.rotate_about(UP, facing_camera(at, eye), [0.0; 3]);
    draw.translate([0.0, 3.0 / 32.0, 1.0 / 16.0]);
    upright_copies(draw, host, &it.item, it.count, solid, it.angle as f32, None);
    draw.pop();
}

/// The copies of an upright stack (`renderUpright`): copy `i` 1/16 further back, turned by
/// `angle` (the belt's per copy; 0 where the depot turned it before), nudged by `nudge`'s random
/// when a block item, at half size (a package lifted 4 px at one and a half).
fn upright_copies(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn Host,
    id: &str,
    count: u8,
    solid: bool,
    angle: f32,
    mut nudge: Option<&mut depot::JavaRandom>,
) {
    let boxed = package(id);
    for i in 0..depot::copies(u32::from(count)) {
        draw.push();
        draw.translate([0.0, 0.0, -(i as f32) / 16.0]);
        if angle != 0.0 {
            draw.rotate_about(UP, angle, [0.0; 3]);
        }
        if solid
            && !boxed
            && let Some(r) = nudge.as_deref_mut()
        {
            let (dx, dz) = (r.next_float(), r.next_float());
            draw.translate([dx * 0.0625 * i as f32, 0.0, dz * 0.0625 * i as f32]);
        }
        if boxed {
            draw.translate([0.0, 0.25, 0.0]);
            draw.scale([1.5; 3]);
        } else {
            draw.scale([0.5; 3]);
        }
        item(draw, host, id);
        draw.pop();
    }
}

/// `DepotRenderer.renderItemsOf` for one flat item lying in the middle of a block's top, turned
/// by `angle`.
pub(in crate::glue) fn draw_resting_item(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn Host,
    id: &str,
    angle: i32,
) {
    draw.push();
    draw.translate([0.5, 15.0 / 16.0, 0.5]);
    draw.rotate_about(UP, angle as f32, [0.0; 3]);
    for m in depot::stack_poses(1, false, false, &mut depot::JavaRandom::new(0)) {
        draw.push();
        pose(draw, m);
        item(draw, host, id);
        draw.pop();
    }
    draw.pop();
}

/// Draws a depot's stacks as Create's `DepotRenderer` does: the held stack at its offset, turned
/// by its angle; each output 0.35 out at 45° steps.
fn draw_depot(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn ClientHost,
    pos: [i32; 3],
    t: f32,
    eye: Option<[f32; 3]>,
) {
    let Some((contents, prev)) =
        CLIENT.with_borrow(|c| c.depots.get(&pos).map(|d| (d.contents.clone(), d.prev)))
    else {
        return;
    };
    let upright = draw_depot_stacks(draw, host, &ClientItemLayout(host), &contents, prev, t, eye);
    // An upright stack faces the camera: drawn again each frame.
    CLIENT.with_borrow_mut(|c| {
        if upright {
            c.upright_depots.insert(pos);
        } else {
            c.upright_depots.remove(&pos);
        }
    });
}

/// `DepotRenderer.renderItemsOf`: the held stack, from where it was a tick ago (`prev`) to where
/// it is, and the outputs around it.
fn draw_depot_stacks(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn Host,
    layout: &dyn ItemLayout,
    contents: &depot::Contents,
    prev: depot::Held,
    t: f32,
    eye: Option<[f32; 3]>,
) -> bool {
    let mut any_upright = false;
    for (slot, id, count) in &contents.stacks {
        let solid = layout.solid(host, id);
        if super::items::upright(host, id) {
            any_upright = true;
            // `renderItem` with `renderUpright`: turned by its angle, then to face the camera
            // from the depot's centre, 3/32 up and 1/16 back. An output is first carried out to
            // its place and turned back (`rotateYDegrees(-(360 / 8f * i))`), at its angle + 90.
            let yaw = facing_camera([0.5; 3], eye);
            draw.push();
            let (angle, mut rng) = if *slot == 0 {
                let (from, to) = (prev.offset(), contents.held.offset());
                let at = from + (to - from) * t;
                draw.translate([at.x + 0.5, at.y + 15.0 / 16.0, at.z + 0.5]);
                (contents.held.angle as f32, depot::JavaRandom::new(0))
            } else {
                let i = f32::from(*slot - 1);
                let mut rng = depot::JavaRandom::new(i64::from(*slot));
                let angle = (360.0 * rng.next_float()) as i32;
                draw.translate([0.5, 15.0 / 16.0, 0.5]);
                draw.rotate_about(UP, 45.0 * i, [0.0; 3]);
                draw.translate([0.35, 0.0, 0.0]);
                draw.rotate_about(UP, -45.0 * i, [0.0; 3]);
                (angle as f32 + 90.0, rng)
            };
            draw.rotate_about(UP, angle + yaw, [0.0; 3]);
            draw.translate([0.0, 3.0 / 32.0, -1.0 / 16.0]);
            upright_copies(draw, host, id, *count, solid, 0.0, Some(&mut rng));
            draw.pop();
            continue;
        }
        let (poses, phase, offset) = if *slot == 0 {
            let (from, to) = (prev.offset(), contents.held.offset());
            let at = from + (to - from) * t;
            let poses = depot::stack_poses(
                u32::from(*count),
                solid,
                package(id),
                &mut depot::JavaRandom::new(0),
            );
            (poses, contents.held.angle as f32, at)
        } else {
            let (poses, phase) = depot::output_place(
                usize::from(*slot) - 1,
                u32::from(*count),
                solid,
                package(id),
            );
            (poses, phase, Vec3::new(0.0, 0.0, 0.0))
        };
        draw.push();
        draw.translate([offset.x, offset.y, offset.z]);
        draw.rotate_about(UP, phase, [0.5, 0.0, 0.5]);
        for p in poses {
            draw.push();
            pose(draw, depot::top_centre() * p);
            item(draw, host, id);
            draw.pop();
        }
        draw.pop();
    }
    any_upright
}

/// Draws an arm as `ArmRenderer` poses it at its progress: every part turned about the
/// block's vertical axis by the base's yaw, its joints, and the item in its claw.
/// A dancing arm's body, drawn in its rainbow colour.
pub(super) const ARM_BODY: [&str; 2] = [
    "create:block/mechanical_arm/lower_body",
    "create:block/mechanical_arm/upper_body",
];

/// Whether this client sees the arm at `pos` hold something.
pub(super) fn arm_holds(pos: [i32; 3]) -> bool {
    CLIENT.with_borrow(|c| c.arms.get(&pos).is_some_and(|a| a.shown.held.is_some()))
}

/// Whether this client sees goggles on the arm at `pos`.
pub(super) fn arm_goggles(pos: [i32; 3]) -> bool {
    CLIENT.with_borrow(|c| c.arms.get(&pos).is_some_and(|a| a.shown.goggles))
}

fn draw_arm(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn ClientHost,
    pos: [i32; 3],
    speed: f32,
    t: f32,
) {
    let Some((s, progress)) = CLIENT.with_borrow(|c| {
        c.arms.get(&pos).map(|a| {
            let shown = arm::Shown {
                held: a.shown.held.clone(),
                points: Vec::new(),
                ..a.shown
            };
            (shown, a.prev + (a.progress - a.prev) * t)
        })
    }) else {
        return;
    };
    draw_arm_shown(draw, host, pos, &s, progress, speed, t);
}

/// `ArmRenderer` for an arm as `s` shows it at `progress`, turning at `speed` (a dancing one
/// sways only while it turns).
fn draw_arm_shown(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn ClientHost,
    pos: [i32; 3],
    s: &arm::Shown,
    progress: f32,
    speed: f32,
    t: f32,
) {
    let mut now = arm::at_progress(s.from, s.from_base, s.to, progress);
    // `rave`: a dancing arm that turns sways to the music, its body in a rainbow.
    let rave = s.phase == arm::Phase::Dancing && speed != 0.0;
    if rave {
        let seed = (pos[0].wrapping_mul(31) ^ pos[1].wrapping_mul(17) ^ pos[2]).rem_euclid(64);
        let r = draw.game_time() as f32 + t + seed as f32;
        let lerp = |p: f32, a: f32, b: f32| a + (b - a) * p;
        let lower = lerp((mth_sin(r / 4.0) + 1.0) / 2.0, -45.0, 15.0);
        let upper = lerp((mth_sin(r / 8.0) + 1.0) / 4.0, -45.0, 95.0);
        now = arm::Angles {
            base: (r * 10.0) % 360.0,
            lower: lower + 135.0,
            upper: upper + 90.0,
            head: -lower,
        };
    }
    // ArmRenderer/ArmVisual require both BlockItem and a 3D resolved model.
    let held = s
        .held
        .as_ref()
        .map(|i| super::items::is_block_item(host, i) && block_item(host, i));
    let p = arm::poses(&now, s.ceiling, held);
    let sign = if s.ceiling { -1.0 } else { 1.0 };
    draw.push();
    draw.rotate_about(UP, sign * now.base, [0.5, 0.0, 0.5]);
    let claw = if s.goggles {
        "part_arm_claw_base_goggles"
    } else {
        "part_arm_claw_base"
    };
    let parts = [
        ("part_arm_base", p.base),
        ("part_arm_lower_body", p.lower),
        ("part_arm_upper_body", p.upper),
        (claw, p.claw),
        ("part_arm_upper_claw_grip", p.upper_grip),
        ("part_arm_lower_claw_grip", p.lower_grip),
    ];
    // `Color.rainbowColor(AnimationTickHolder.getTicks() * 100)` on the body while dancing.
    let rainbow =
        rave.then(|| arm::rainbow_color((draw.animation_time() as i32).wrapping_mul(100)));
    for (name, m) in parts {
        draw.push();
        pose(draw, m);
        // Hung from the ceiling, the goggles turn upright (`rotateZDegrees(180)`).
        if name == claw && s.ceiling && s.goggles {
            draw.rotate_about([0.0, 0.0, 1.0], 180.0, [0.5; 3]);
        }
        let coloured = match (rainbow, name) {
            (Some(c), "part_arm_lower_body") => Some((ARM_BODY[0], c)),
            (Some(c), "part_arm_upper_body") => Some((ARM_BODY[1], c)),
            _ => None,
        };
        match coloured {
            Some((file, c)) => {
                let options =
                    crate::platform::TerrainModelOptions::default().with_color(0xFF00_0000 | c);
                if !terrain(draw, file, options) {
                    partial(draw, name);
                }
            }
            None => partial(draw, name),
        }
        draw.pop();
    }
    if let Some(id) = &s.held {
        draw.push();
        pose(draw, p.item);
        item(draw, host, id);
        draw.pop();
    }
    draw.pop();
}

/// The unit vector of axis `i`.
fn axis_of(i: u8) -> [f32; 3] {
    std::array::from_fn(|k| f32::from(k == usize::from(i)))
}

/// An ejector's plate `lid` of the way open (`EjectorRenderer.applyLidAngle`).
fn draw_plate(draw: &mut dyn BlockEntityDrawContext, facing: Dir, lid: f32) {
    let centre = Vec3::new(0.5, 0.5, 0.5);
    let turn = ejector::horizontal_angle(facing);
    let (axis, sign, hinge) = ejector::lid_hinge(facing);
    let hinge = Vec3::new(hinge[0], hinge[1], hinge[2]);
    let plate = Mat4::from_translation(centre - hinge)
        * Mat4::from_translation(centre)
        * Mat4::from_rotation_y((180.0 + turn).to_radians())
        * Mat4::from_translation(-centre);
    let off = hinge - centre;
    draw.push();
    draw.translate([off.x, off.y, off.z]);
    draw.rotate_about(axis_of(axis), sign * lid * 70.0, CENTRE);
    pose(draw, plate);
    partial(draw, "part_ejector_top");
    draw.pop();
}

/// Draws an ejector's plate (`EjectorRenderer.applyLidAngle`: turned to its facing, swung about
/// its hinge by `lid × 70°`) and its stacks in flight along the arc, tumbling
/// (`rotateXDegrees(time × 40)`) about the axis across its facing.
fn draw_ejector(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn Host,
    pos: [i32; 3],
    facing: Dir,
    t: f32,
) {
    let Some((s, ticks)) = CLIENT.with_borrow(|c| {
        c.ejectors.get(&pos).map(|e| {
            let shown = ejector::Shown {
                flying: e.shown.flying.clone(),
                ..e.shown
            };
            (shown, e.ticks)
        })
    }) else {
        return;
    };
    // Winding back toward closed at `wind_up` a tick.
    let lid = if s.state == ejector::State::Retracting && s.lid > 0.0 {
        (s.lid - s.wind_up * t).max(0.0)
    } else {
        s.lid
    };
    draw_plate(draw, facing, lid);
    // Stacks in flight.
    let centre = Vec3::new(0.5, 0.5, 0.5);
    let turn = ejector::horizontal_angle(facing);
    let launcher = ejector::Launcher::new(s.h, s.v);
    let max = s.max_time();
    let item_offset = Vec3::new(0.0, 2.0 / 16.0, -1.0 / 16.0);
    // The tumble's axis: x turned to the facing (`rotateYDegrees(horizontalAngle)`).
    let x = ejector::rotate_y([1.0, 0.0, 0.0], f64::from(turn));
    let (tumble, tsign) = if x[0].abs() > 0.5 {
        (0u8, x[0].signum() as f32)
    } else {
        (2u8, x[2].signum() as f32)
    };
    let away = facing.opposite();
    for (t0, id) in &s.flying {
        let time = (*t0 + ticks) as f32 + t;
        if time > max {
            continue;
        }
        let here = launcher.global_pos(f64::from(time), away, pos);
        let rel = Vec3::new(
            (here[0] - f64::from(pos[0])) as f32,
            (here[1] - f64::from(pos[1])) as f32,
            (here[2] - f64::from(pos[2])) as f32,
        );
        let m = Mat4::from_translation(centre)
            * Mat4::from_scale(Vec3::new(0.5, 0.5, 0.5))
            * Mat4::from_rotation_y(turn.to_radians())
            * Mat4::from_translation(-item_offset);
        let off = rel + item_offset - centre;
        draw.push();
        draw.translate([off.x, off.y, off.z]);
        draw.rotate_about(axis_of(tumble), tsign * time * 40.0, CENTRE);
        pose(draw, m);
        item(draw, host, id);
        draw.pop();
    }
}

/// Draws the filter a brass funnel or a smart chute shows in its slot (`FilteringRenderer`),
/// from its block entity's `FILTER_SHOWN`: on each side the slot is on, turned to face out of it
/// (`ValueBoxTransform.Sided.rotate`; a horizontal funnel's tilted back 22.5°), at half the
/// value box's half scale for a flat item and its half scale for a block.
fn draw_filter(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn ClientHost,
    block: Block,
    info: &create_engine::parts::StateInfo,
    nbt: &Compound,
) {
    // A brass tunnel's side filters (`tunnel::SIDE_FILTERS`), one per side.
    if block == Block::BrassTunnel {
        let (Some(axis), Some(shape)) = (info.axis, info.tunnel) else {
            return;
        };
        let Some(Tag::List(ids)) = nbt.get(&super::tunnel::SIDE_FILTERS.into()) else {
            return;
        };
        for side in [Dir::South, Dir::West, Dir::North, Dir::East] {
            let Some(Tag::String(id)) = ids.get(side as usize) else {
                continue;
            };
            let id = id.to_string_lossy();
            if let Some(slot) = create_engine::tunnel::filter_slot(axis, shape, side) {
                draw_filter_stack(draw, host, &id, side, slot, 0.0);
            }
        }
        return;
    }
    let Some(Tag::String(id)) = nbt.get(&super::FILTER_SHOWN.into()) else {
        return;
    };
    let id = id.to_string_lossy();
    if id.is_empty() {
        return;
    }
    for side in [Dir::South, Dir::West, Dir::North, Dir::East, Dir::Up] {
        let (slot, tilt) = match block {
            Block::SmartChute => (create_engine::chute::filter_slot(side), 0.0),
            _ => {
                let Some(facing) = info.facing else {
                    return;
                };
                let slot = create_engine::funnel::filter_slot(facing, info.belt_funnel, side);
                let horizontal = facing.axis() != Axis::Y;
                let tilted = horizontal
                    && info.belt_funnel.is_none_or(|s| {
                        matches!(
                            s,
                            create_engine::funnel::BeltShape::Pulling
                                | create_engine::funnel::BeltShape::Pushing
                        )
                    });
                (slot, if tilted { -22.5 } else { 0.0 })
            }
        };
        let Some(slot) = slot else {
            continue;
        };
        draw_filter_stack(draw, host, &id, side, slot, tilt);
    }
}

/// One filter slot's item `id`, at `slot` on side `side` of the block, tilted back `tilt`
/// degrees (`FilteringRenderer`).
fn draw_filter_stack(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn ClientHost,
    id: &str,
    side: Dir,
    slot: [f64; 3],
    tilt: f32,
) {
    if id.is_empty() {
        return;
    }
    let Some(stack) = stack_of(host, id, 1) else {
        return;
    };
    draw_side_item(draw, host, &stack, side, slot, tilt, 0.5);
}

/// The item `stack` in the value box of scale `scale` at `slot` on side `side` of the block, tilted
/// back `tilt` degrees (`FilteringRenderer`, `ValueBoxTransform.Sided`).
pub(in crate::glue) fn draw_side_item(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn ClientHost,
    stack: &crate::platform::ItemStack,
    side: Dir,
    slot: [f64; 3],
    tilt: f32,
    scale: f32,
) {
    let id = super::items::id_of(host, stack);
    lit_outside(draw);
    // `Sided.rotate`: the side's horizontal angle plus 180°, then 90° up for the top, down for the
    // bottom.
    let y_rot = create_engine::decor::horizontal_angle(side) + 180.0;
    let x_rot = match side {
        Dir::Up => 90.0,
        Dir::Down => 270.0,
        _ => 0.0,
    };
    draw.push();
    draw.translate(slot.map(|v| v as f32));
    draw.rotate_about(UP, y_rot, [0.0; 3]);
    draw.rotate_about([1.0, 0.0, 0.0], x_rot + tilt, [0.0; 3]);
    draw.scale([scale; 3]);
    draw_boxed_item(draw, stack, &id, block_item(host, &id));
    draw.pop();
}

/// A slot on the face of a block that occludes would take the dark light inside it; the light
/// outside isn't readable on a client, so it is drawn fully lit.
fn lit_outside(draw: &mut dyn BlockEntityDrawContext) {
    if draw.light() == 0 {
        draw.set_light(0xF0F0);
    }
}

/// `ValueBoxRenderer.renderItemIntoValueBox` in the box `draw` is posed to.
pub(in crate::glue) fn draw_boxed_item(
    draw: &mut dyn BlockEntityDrawContext,
    stack: &crate::platform::ItemStack,
    id: &str,
    solid: bool,
) {
    let (scale, back) = create_engine::filter_box::item_pose(id, solid);
    draw.scale([scale; 3]);
    draw.translate([0.0, 0.0, back]);
    draw.item(stack, ItemDisplayContext::Fixed, None, 0);
}

/// `FilteringRenderer` for the blocks `create_engine::filter_box` has the slots of: the filter
/// (`FILTER_SHOWN`) in each; contraption controls' lies flat in their button (`button`: how far
/// that is pressed, `renderFlatItemIntoValueBox`).
pub(in crate::glue) fn draw_filter_boxes(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn ClientHost,
    block: Block,
    info: &create_engine::parts::StateInfo,
    nbt: &Compound,
    button: f32,
) {
    use create_engine::filter_box;
    let Some(Tag::String(id)) = nbt.get(&super::FILTER_SHOWN.into()) else {
        return;
    };
    let id = id.to_string_lossy();
    if id.is_empty() {
        return;
    }
    let Some(stack) = stack_of(host, &id, 1) else {
        return;
    };
    let flat = block == Block::ContraptionControls;
    let solid = !flat && block_item(host, &id);
    lit_outside(draw);
    for pose in filter_box::poses(block, info) {
        draw.push();
        if let Some(facing) = info.facing.filter(|_| flat) {
            let depth = filter_box::CONTROLS_INSET - button / 24.0;
            draw.translate(filter_box::button_axis(facing).map(|v| v * depth));
        }
        draw.translate(pose.at);
        draw.rotate_about(UP, pose.turn[0], [0.0; 3]);
        draw.rotate_about([1.0, 0.0, 0.0], pose.turn[1], [0.0; 3]);
        draw.rotate_about([0.0, 0.0, 1.0], pose.turn[2], [0.0; 3]);
        draw.scale([pose.scale; 3]);
        if flat {
            draw.translate([0.0, 0.0, -0.25 + 1.0 / 32.0 + 0.001]);
            draw.rotate_about(UP, 180.0, [0.0; 3]);
            draw.scale([0.5, 0.5, 1.0 / 1024.0]);
            draw.item(&stack, ItemDisplayContext::Gui, None, 0);
        } else {
            draw_boxed_item(draw, &stack, &id, solid);
        }
        draw.pop();
    }
}

/// What logistics blocks riding a moving structure show (`renderBlockEntities`), from the data
/// they had when the structure took them: a depot's or ejector's stacks (`DepotRenderer`, its
/// held stack at rest where it lay), a chute's stack and the filter in a slot
/// (`FilteringRenderer`).
pub(crate) fn draw_carried(
    host: &dyn ClientHost,
    block: Block,
    event: &mut crate::glue::Submit<'_>,
) {
    match block {
        Block::Depot | Block::WeightedEjector => {
            draw_riding_items(
                &mut *event.draw,
                host,
                &ClientItemLayout(host),
                block,
                event.entity.nbt(),
            );
            if block == Block::WeightedEjector
                && let Some(facing) =
                    crate::glue::client_state(host, event.state).and_then(|(_, i)| i.facing)
            {
                let lid = event.carried().and_then(super::arms::carried_lid);
                draw_plate(&mut *event.draw, facing, lid.unwrap_or(1.0));
            }
        }
        Block::Chute
        | Block::SmartChute
        | Block::AndesiteFunnel
        | Block::AndesiteBeltFunnel
        | Block::AndesiteTunnel
        | Block::BrassFunnel
        | Block::BrassBeltFunnel
        | Block::BrassTunnel
        | Block::ContentObserver
        | Block::StockpileSwitch
        | Block::TrackObserver
        | Block::CreativeCrate => LogisticsEntity.submit(host, event),
        // `BeltRenderer` riding: the segment and its casing, still, and the belt's items from
        // the segment that keeps them, laid out from where its controller is.
        Block::Belt => {
            let Some((_, info)) = crate::glue::client_state(host, event.state) else {
                return;
            };
            let nbt = event.entity.nbt();
            let cased = event
                .state
                .property(
                    &crate::platform::HostBlockStates::block_states(host),
                    "casing",
                )
                .ok()
                .flatten()
                == Some("true");
            draw_riding_belt(&mut *event.draw, &info, cased, event.pos, nbt);
            draw_riding_items(&mut *event.draw, host, &ClientItemLayout(host), block, nbt);
        }
        // An arm as it stood when the structure took it (its block entity doesn't tick
        // riding: no turning, no dance).
        Block::MechanicalArm => {
            let carried = crate::glue::contraptions::actors::SHOWN_CARRIED;
            let Some(Tag::Compound(c)) = event.entity.nbt().get(&carried.into()) else {
                return;
            };
            let Some(Tag::Compound(a)) = c.get(&super::arms::CARRIED_ARM.into()) else {
                return;
            };
            let Some((at, a)) = super::arms::arm_from_tag(a) else {
                return;
            };
            let s = arm::Shown::of(at, &a);
            let t = event.draw.partial();
            draw_arm_shown(&mut *event.draw, host, event.pos, &s, s.progress, 0.0, t);
        }
        _ => {}
    }
}

/// The items a riding logistics block's renderer draws, from its block entity data `nbt` as the
/// structure took it: a depot's or ejector's stacks (`DepotRenderer`), a chute's stack
/// (`ChuteRenderer`) and the items of the belt a segment keeps them for (`BeltRenderer`), laid out
/// from where its controller is.
fn draw_riding_items(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn Host,
    layout: &dyn ItemLayout,
    block: Block,
    nbt: &Compound,
) {
    match block {
        Block::Depot | Block::WeightedEjector => {
            depot_items(draw, host, layout, nbt);
        }
        Block::Chute | Block::SmartChute => {
            if nbt.contains_key(&super::chute::CHUTE_ITEM.into()) {
                draw_chute_item(draw, host, nbt, block == Block::SmartChute);
                return;
            }
            // Not shown since it settled: its slot's stack, resting in the middle as the chute
            // shows a still item.
            let Some(Tag::List(items)) = nbt.get(&"Items".into()) else {
                return;
            };
            let Some(Tag::Compound(first)) = items.first() else {
                return;
            };
            let Some(Tag::String(id)) = first.get(&"id".into()) else {
                return;
            };
            let shown = Compound::from([
                (super::chute::CHUTE_ITEM.into(), Tag::String(id.clone())),
                (
                    super::chute::CHUTE_POSITION.into(),
                    Tag::Float(0.5f32.to_bits()),
                ),
            ]);
            draw_chute_item(draw, host, &shown, block == Block::SmartChute);
        }
        Block::Belt => {
            let carried = crate::glue::contraptions::actors::SHOWN_CARRIED;
            let Some(Tag::Compound(c)) = nbt.get(&carried.into()) else {
                return;
            };
            let Some(Tag::ByteArray(bytes)) = c.get(&super::carried::BELT_SHOWN.into()) else {
                return;
            };
            if let Some(contents) = belt::decode(bytes).into_iter().next() {
                let o = contents.controller.map(|v| v as f32);
                let prev: Vec<f32> = contents.items.items.iter().map(|i| i.position).collect();
                draw.push();
                draw.translate(o);
                draw_belt_contents(draw, host, layout, &contents, &prev, 1.0, None);
                draw.pop();
            }
        }
        _ => {}
    }
}

fn depot_items(
    draw: &mut dyn BlockEntityDrawContext,
    host: &dyn Host,
    layout: &dyn ItemLayout,
    nbt: &Compound,
) {
    let Some(Tag::List(items)) = nbt.get(&"Items".into()) else {
        return;
    };
    let stacks = items
        .iter()
        .filter_map(|t| {
            let Tag::Compound(c) = t else { return None };
            let slot = match c.get(&"Slot".into()) {
                Some(Tag::Byte(b)) => *b as u8,
                _ => 0,
            };
            let id = match c.get(&"id".into()) {
                Some(Tag::String(s)) => s.to_string_lossy(),
                _ => return None,
            };
            let count = match c.get(&"count".into()) {
                Some(Tag::Int(n)) => (*n).clamp(1, 255) as u8,
                _ => 1,
            };
            Some((slot, id, count))
        })
        .collect();
    let angle = match nbt.get(&crate::glue::contraptions::actors::SHOWN_CARRIED.into()) {
        Some(Tag::Compound(c)) => match c.get(&super::carried::DEPOT_ANGLE.into()) {
            Some(Tag::Int(a)) => *a,
            _ => 0,
        },
        _ => 0,
    };
    let held = depot::Held::new(angle, false);
    let contents = depot::Contents {
        pos: [0; 3],
        held,
        stacks,
    };
    draw_depot_stacks(draw, host, layout, &contents, held, 1.0, None);
}

#[cfg(test)]
mod tests {
    use super::decompose;

    /// A belt and a depot there is no more room for stay as they are known.
    #[test]
    fn what_is_refused_for_room_keeps_what_it_had() {
        use super::{CLIENT, ClientBelt, ClientDepot, belt, belts_from_server, depots_from_server};
        use crate::glue::kept::MAX_BYTES;
        use create_engine::kinetics::Dir;
        use create_engine::{belt::Segment, depot};

        let belt = |length: u16, items: usize| belt::Contents {
            controller: [1, 64, 1],
            segment: Segment {
                facing: Dir::East,
                slope: belt::Slope::Horizontal,
                part: belt::Part::Start,
            },
            length,
            ending: belt::Ending::Eject,
            items: belt::Inventory::fresh(vec![item(); items]),
        };
        fn item() -> belt::Item {
            belt::Item::new("minecraft:stone", 1, 0, false)
        }
        let depot = |position: f32, item: &str| depot::Contents {
            pos: [9, 64, 9],
            held: depot::Held {
                position,
                ..depot::Held::new(0, false)
            },
            stacks: vec![(0, item.to_owned(), 1)],
        };
        let send = |b: &belt::Contents, d: &depot::Contents| {
            for m in belt::encode(std::slice::from_ref(b)) {
                belts_from_server(&m);
            }
            for m in depot::encode(std::slice::from_ref(d)) {
                depots_from_server(&m);
            }
        };
        let known = || {
            CLIENT.with_borrow(|c| {
                let mut places: Vec<_> = c.segments.keys().copied().collect();
                places.sort_unstable();
                (
                    places,
                    c.belts[&[1, 64, 1]].contents.length,
                    c.sliding.clone(),
                )
            })
        };
        super::reset_logistics();
        send(&belt(3, 0), &depot(0.1, "a"));
        let first = known();
        assert_eq!((first.0.len(), first.1, first.2.len()), (3, 3, 1));
        CLIENT.with_borrow_mut(|c| {
            let full = ClientBelt {
                contents: belt(1, 0),
                prev: Vec::new(),
            };
            assert!(c.belts.insert([0; 3], full, MAX_BYTES - 72));
            let full = ClientDepot {
                prev: depot::Held::new(0, false),
                contents: depot(0.5, "a"),
            };
            assert!(c.depots.insert([0; 3], full, MAX_BYTES - 33));
        });
        send(&belt(5, 4), &depot(0.5, "a longer name"));
        assert_eq!(known(), first);
        CLIENT.with_borrow_mut(|c| {
            c.belts.remove(&[0; 3]);
            c.depots.remove(&[0; 3]);
        });
        send(&belt(5, 4), &depot(0.5, "a longer name"));
        let last = known();
        assert_eq!((last.0.len(), last.1, last.2.len()), (5, 5, 0));
        send(&belt(0, 0), &depot(0.5, "a"));
        assert!(CLIENT.with_borrow(|c| c.segments.is_empty()));
        super::reset_logistics();
    }

    /// Nothing is drawn here, as for a client more than 64 blocks away.
    #[test]
    fn a_belt_and_an_arm_not_drawn_run_and_stop_with_their_shaft() {
        use super::{CLIENT, arm, belt, tick_client_arms, tick_client_belts};
        use crate::glue::interaction::TestClient;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::{Compound, Tag};
        use create_engine::kinetics::Dir;
        const BELT: &str =
            "create:belt[casing=false,facing=east,part=start,slope=horizontal,waterlogged=false]";
        const ARM: &str = "create:mechanical_arm[ceiling=false]";
        isolated_assembly(
            "glue::logistics::client::tests::a_belt_and_an_arm_not_drawn_run_and_stop_with_their_shaft",
            || {
                let (mut server, _world) = TestServer::with_create(&[(BELT, 0), (ARM, 0)], &[]);
                server.fake.join(1, 1);
                let player = crate::glue::player_of(&server, 1).unwrap();
                let mut client = TestClient {
                    server,
                    player,
                    head: None,
                    main_hand: None,
                    target: None,
                };
                let (at, arm_at) = ([1, 64, 1], [5, 64, 1]);
                let mut middle = belt::Item::new("minecraft:stone", 1, 0, false);
                middle.position = 4.5;
                let on = belt::Contents {
                    controller: at,
                    segment: belt::Segment {
                        facing: Dir::East,
                        slope: belt::Slope::Horizontal,
                        part: belt::Part::Start,
                    },
                    length: 9,
                    ending: belt::Ending::Eject,
                    items: belt::Inventory::fresh(vec![middle]),
                };
                super::reset_logistics();
                super::belts_from_server(&belt::encode(&[on])[0]);
                let swinging = arm::Shown {
                    progress: 0.0,
                    ..arm::Shown::of(arm_at, &arm::Arm::new(false))
                };
                super::arms_message(&mut client, arm::CHANNEL, &arm::encode(&[swinging])[0]);
                let mut run = |rpm: f32| {
                    let kind = crate::glue::kinetics::kind().unwrap();
                    for (pos, state) in [(at, BELT), (arm_at, ARM)] {
                        let speeds = Tag::List(vec![Tag::Float(rpm.to_bits()); 2]);
                        let data = Compound::from([("Speeds".into(), speeds)]);
                        client.server.with_entity(pos, state, kind, data);
                    }
                    let now = || {
                        CLIENT.with_borrow(|c| {
                            let item = c.belts[&at].contents.items.items[0].position;
                            (item, c.arms[&arm_at].progress)
                        })
                    };
                    let before = now();
                    for _ in 0..3 {
                        tick_client_belts(&mut client);
                        tick_client_arms(&mut client);
                    }
                    let after = now();
                    ((after.0 - before.0).abs(), after.1 - before.1)
                };
                let (belt, arm) = run(32.0);
                assert!(belt > 0.1 && arm > 0.0, "{belt} {arm}");
                assert_eq!(run(0.0), (0.0, 0.0));
                super::reset_logistics();
            },
        );
    }

    /// `DepotRenderer.renderItem` for an upright item: turned about the vertical to face the
    /// camera (`atan2(diff.x, diff.z) + PI`), not turned without one.
    #[test]
    fn an_upright_item_turns_to_face_the_camera() {
        use super::facing_camera;
        let at = [0.5, 0.5, 0.5];
        let turn = |eye: [f32; 3]| facing_camera(at, Some(eye)).rem_euclid(360.0);
        assert!((turn([0.5, 1.0, 5.0]) - 0.0).abs() < 1e-3);
        assert!((turn([5.0, 1.0, 0.5]) - 90.0).abs() < 1e-3);
        assert!((turn([0.5, 1.0, -5.0]) - 180.0).abs() < 1e-3);
        assert!((turn([-5.0, 1.0, 0.5]) - 270.0).abs() < 1e-3);
        assert_eq!(facing_camera(at, None), 0.0);
    }
    use create_engine::math::{Mat4, Quat, Vec3};

    #[test]
    fn client_layout_does_not_infer_package_geometry_without_a_model() {
        let host = crate::platform::testing::FakeHost::new();
        let id = "create:cardboard_package_10x8";
        assert!(create_engine::package::is_package(id));
        // An unavailable item has no resolved client model, even if its identifier
        // would be classified as a package for server display recording.
        assert!(!super::block_item(&host, id));
    }

    /// The decomposed pose put back together moves points where the pose does.
    #[test]
    fn poses_decompose_into_move_turn_and_scale() {
        let poses = [
            Mat4::from_translation(Vec3::new(0.5, 15.0 / 16.0, 0.5))
                * Mat4::from_rotation_y(37f32.to_radians())
                * Mat4::from_rotation_x(200f32.to_radians())
                * Mat4::from_scale(Vec3::new(0.5, 0.5, 0.5)),
            Mat4::from_rotation_z(180f32.to_radians()) * Mat4::from_rotation_y(90f32.to_radians()),
            create_engine::belt::segment_pose(&create_engine::belt::Segment {
                facing: create_engine::kinetics::Dir::East,
                slope: create_engine::belt::Slope::Sideways,
                part: create_engine::belt::Part::Middle,
            }),
            Mat4::from_translation(Vec3::new(1.0, -2.0, 3.0)),
        ];
        for m in poses {
            let (at, turn, s) = decompose(m).expect("a pose");
            for p in [
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(1.0, 0.25, -0.5),
                Vec3::new(-0.3, 0.9, 0.1),
            ] {
                let scaled = Vec3::new(p.x * s[0], p.y * s[1], p.z * s[2]);
                let turned = match turn {
                    Some((axis, deg)) => {
                        let axis = Vec3::new(axis[0], axis[1], axis[2]).normalize();
                        Quat::from_axis_angle(axis, deg.to_radians()) * scaled
                    }
                    None => scaled,
                };
                let got = turned + Vec3::new(at[0], at[1], at[2]);
                let want = m.transform_point3(p);
                assert!((got - want).length() < 1e-4, "{got:?} != {want:?}");
            }
        }
    }
}
