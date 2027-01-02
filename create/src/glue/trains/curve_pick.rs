//! The client's curve pick (`TrackBlockOutline.pickCurves`, `CurvedTrackInteraction.onClickInput`):
//! the curves each loaded track block draws (`TRACKS_WITH_TURNS`, from its block entity data),
//! the curve segment under the crosshair at each pick (nearer than the vanilla hit, which then
//! becomes a miss), and a use on it: a track in hand says a curve can't start there; a station,
//! signal or observer item sends the pick to the server (`useOnCurve`,
//! `CurvedTrackSelectionPacket`); a wrench with sneak takes the curve up
//! (`CurvedTrackDestroyPacket`); an attack digs at it (`clientTick`). The picked segment's outline
//! (`TrackBlockOutline.drawCurveSelection`), a looked at track's own (`drawCustomBlockSelection`) and a targeting item's marker where it would go
//! (`TrackTargetingClient`) are drawn. Tracks are also picked by their whole outline here
//! (`BigOutlines.pick`), before the curves.

use crate::glue::owned::OwnedEquipment as _;
use crate::glue::schematics::trace_until;
use crate::platform::{
    BlockHit, BlockPos, BlockShapeKind, ClientHost, ClientPickEvent, Compound, CrosshairTarget,
    Flow, Hand, HostBlockStates as _, InteractionKey, InteractionKeyMappingTriggeredEvent,
    LightCoords, LightLayer, ModelInstance, Overlay, Text, WorldDepth, WorldLine,
};
use create_engine::bezier::Curve;
use create_engine::big_outline::Pick;
use create_engine::network::{Bezier, PointKind, Target};
use create_engine::processing::Rng;
use create_engine::track::TrackShape;
use create_engine::track_target::{
    CurvePick, OverlayPose, outline_color, pick_curves, selection_edges, track_edges,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// Each track block's curves drawn from it, by position: the other end and the curve.
type Turns = HashMap<[i32; 3], Vec<([i32; 3], Curve)>>;

thread_local! {
    static TURNS: RefCell<Turns> = RefCell::new(HashMap::new());
    /// The last pick's curve segment (`TrackBlockOutline.result`).
    static RESULT: RefCell<Option<CurvePick>> = const { RefCell::new(None) };
    /// The track whose usual outline was left out since the last frame was prepared.
    static LOOKED_AT: Cell<Option<([i32; 3], TrackShape)>> = const { Cell::new(None) };
    /// The dig at a curve under way (`CurvedTrackInteraction`'s `break*` fields).
    static DIG: RefCell<Dig> = const { RefCell::new(Dig::IDLE) };
    /// The client's randoms for the dig's particles.
    static RNG: RefCell<Rng> = RefCell::new(Rng::new(0x5EED_C0DE));
    /// The marker last asked about (`TrackTargetingClient.last*`) and the server's answer: its
    /// pose when the point is free.
    static HOVER: RefCell<Option<Hover>> = const { RefCell::new(None) };
}

/// `breakPos`, `breakProgress`, `breakTicks` and `breakTimeout`, and the server's last answer
/// of the track's dig progress a tick (`getDestroyProgress`).
struct Dig {
    pos: Option<[i32; 3]>,
    progress: f32,
    ticks: u32,
    timeout: u32,
    per_tick: Option<([i32; 3], f32)>,
}

impl Dig {
    const IDLE: Dig = Dig {
        pos: None,
        progress: 0.0,
        ticks: 0,
        timeout: 0,
        per_tick: None,
    };
}

/// A marker asked about and its answer.
struct Hover {
    kind: PointKind,
    target: Target,
    pose: Option<OverlayPose>,
}

/// The world closed: nothing is drawn or picked.
pub fn reset() {
    TURNS.with_borrow_mut(HashMap::clear);
    RESULT.set(None);
    LOOKED_AT.set(None);
    DIG.set(Dig::IDLE);
    HOVER.set(None);
}

/// The track block at `pos` got data with its curves: they are kept, or dropped with none.
pub fn received(pos: [i32; 3], tag: &Compound) {
    let Some(curves) = tag.get(&super::tracks::CURVES.into()) else {
        return;
    };
    let list: Vec<([i32; 3], Curve)> = super::saved::curves_of(Some(curves))
        .into_iter()
        .filter(|s| s.from == pos)
        .map(|s| (s.to, s.curve()))
        .collect();
    TURNS.with_borrow_mut(|t| {
        if list.is_empty() {
            t.remove(&pos);
        } else {
            t.insert(pos, list);
        }
    });
}

/// A chunk the client dropped: its tracks' curves go.
pub fn chunk_unloaded(chunk: [i32; 2]) {
    TURNS.with_borrow_mut(|t| t.retain(|p, _| [p[0] >> 4, p[2] >> 4] != chunk));
}

/// The local player's look (`getViewVector`), from its rotation: the client has no view vector
/// of its own.
pub(super) fn look(host: &dyn ClientHost, entity: crate::platform::EntityRef) -> Option<[f64; 3]> {
    let [yaw, pitch] = entity.rotation(host)?;
    Some(create_engine::place::look_angle(yaw, pitch))
}

/// `TrackBlockEntity.removeFromCurveInteraction`: a track block gone takes its curves out of the
/// pick (the client hears of no block entity data once the block entity is gone).
fn forget_broken(host: &dyn ClientHost) {
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    TURNS.with_borrow_mut(|t| {
        t.retain(|pos, _| {
            level
                .block_state(host, *pos)
                .is_none_or(|s| super::tracks::is_track_state(host, s))
        });
    });
}

/// A pick's ray for the local player as the camera: its end, one past the nearer of the block
/// interaction range and `max_range`, and `max_range`, the squared distance to what the pick met
/// (a miss lies at the end of the longer of the two reaches) plus `slack`.
fn ray(host: &dyn ClientHost, event: &ClientPickEvent<'_>, slack: f64) -> Option<([f64; 3], f64)> {
    let entity = host.local_player()?.entity();
    if host.camera_entity() != Some(entity) {
        return None;
    }
    let look = look(host, entity)?;
    let living = host.living(entity);
    let attr = |id: &str, or: f64| {
        living
            .and_then(|l| l.attribute_value(host, id))
            .unwrap_or(or)
    };
    let range = attr("minecraft:block_interaction_range", 4.5);
    let origin = event.origin;
    let hit = match &*event.result {
        Some(CrosshairTarget::Block { hit, .. }) => Some(hit.point),
        Some(CrosshairTarget::Entity { point, .. }) => Some(*point),
        _ => None,
    };
    let max_range = slack
        + match hit {
            Some(p) => (0..3).map(|i| (p[i] - origin[i]).powi(2)).sum(),
            None => range
                .max(attr("minecraft:entity_interaction_range", 3.0))
                .powi(2),
        };
    let reach = max_range.min(range) + 1.0;
    let target = [0, 1, 2].map(|i| origin[i] + look[i] * reach);
    Some((target, max_range))
}

/// `BigOutlines.pick` at the end of each pick, for tracks: one the look meets outside its own
/// cell becomes the pick.
pub fn pick_outlines(host: &dyn ClientHost, event: &mut ClientPickEvent<'_>) {
    let Some((target, max_range)) = ray(host, event, 0.5) else {
        return;
    };
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    let pick = RefCell::new(Pick {
        origin: event.origin,
        target,
        max_range,
        hit: None,
    });
    trace_until(event.origin, target, |cell| {
        pick.borrow_mut().visit(cell, |p| {
            let state = level
                .block_state(host, p)
                .filter(|s| super::tracks::is_track_state(host, *s))?;
            crate::glue::block_shape(level, host, state, p, BlockShapeKind::Outline)
        })
    });
    let Some(hit) = pick.into_inner().hit else {
        return;
    };
    let Some(state) = level.block_state(host, hit.pos) else {
        return;
    };
    *event.result = Some(CrosshairTarget::Block {
        pos: BlockPos::new(hit.pos[0], hit.pos[1], hit.pos[2]),
        state,
        hit: BlockHit::new(hit.point, hit.face.offset(), hit.inside),
    });
}

/// `pickCurves` at the end of each pick: a curve segment nearer than the pick's hit replaces it
/// with a miss.
pub fn pick(host: &dyn ClientHost, event: &mut ClientPickEvent<'_>) {
    RESULT.set(None);
    if TURNS.with_borrow(HashMap::is_empty) {
        return;
    }
    let Some((target, max_range)) = ray(host, event, 0.0) else {
        return;
    };
    let origin = event.origin;
    forget_broken(host);
    let found = TURNS.with_borrow(|t| {
        pick_curves(
            origin,
            target,
            max_range,
            t.iter()
                .flat_map(|(p, list)| list.iter().map(move |(to, c)| (*p, *to, c))),
        )
    });
    let Some(found) = found else {
        return;
    };
    RESULT.set(Some(found));
    *event.result = None;
}

/// The curve segment under the crosshair as a target, `front` when the look runs against the curve
/// there.
pub(super) fn curve_looked_at(host: &dyn ClientHost) -> Option<Target> {
    let found = RESULT.with_borrow(|r| *r)?;
    let look = look(host, host.local_player()?.entity())?;
    let d = found.direction;
    Some(Target {
        track: found.track,
        front: look[0] * d[0] + look[1] * d[1] + look[2] * d[2] < 0.0,
        bezier: Some(Bezier {
            key: found.key,
            segment: found.segment,
        }),
    })
}

/// `CurvedTrackInteraction.onClickInput`, and `TrainRelocator.onClicked` after it.
pub fn interaction_key(
    host: &mut dyn ClientHost,
    event: &mut InteractionKeyMappingTriggeredEvent,
) -> Flow {
    if on_curve(host, event) == Flow::Cancel {
        return Flow::Cancel;
    }
    if event.key != InteractionKey::Use || event.hand != Hand::Main || event.cancelled {
        return Flow::Continue;
    }
    let Some(player) = host.local_player() else {
        return Flow::Continue;
    };
    let sneaking = player.entity().is_shift_key_down(&*host) == Some(true);
    let curve = curve_looked_at(&*host);
    if super::relocate::use_click(host, sneaking, curve) {
        event.swing_hand = true;
        return Flow::Cancel;
    }
    Flow::Continue
}

/// `onClickInput` with a curve segment picked.
fn on_curve(host: &mut dyn ClientHost, event: &mut InteractionKeyMappingTriggeredEvent) -> Flow {
    let Some(found) = RESULT.with_borrow(|r| *r) else {
        return Flow::Continue;
    };
    let Some(player) = host.local_player() else {
        return Flow::Continue;
    };
    match event.key {
        InteractionKey::Use => {
            let Some(stack) = host
                .living(player.entity())
                .and_then(|l| l.hand_item(&*host, Hand::Main))
            else {
                return Flow::Continue;
            };
            let item = stack.item();
            let is_track = super::tracks::is_track_item(host, &stack);
            if is_track {
                let mut style = crate::platform::text::TextStyle::default();
                style.color = Some("red".to_owned());
                let line = Text::translate("create.track.turn_start", Vec::new()).with_style(style);
                let _ = host.set_overlay_message(line, false);
                crate::glue::net::send_to_server(host, super::tracks::CURVE_TURN_START, &[]);
                event.swing_hand = true;
                return Flow::Cancel;
            }
            if super::tracks::is_targeting_item(&*host, item) {
                let Some(Target { front, .. }) = curve_looked_at(&*host) else {
                    return Flow::Continue;
                };
                let slot = player
                    .selected_slot(&*host)
                    .and_then(|s| i32::try_from(s).ok())
                    .unwrap_or(0);
                let data = super::tracks::encode_curve_pick(
                    found.track,
                    found.key,
                    front,
                    found.segment,
                    slot,
                );
                crate::glue::net::send_to_server(host, super::tracks::CURVE_PICK, &data);
                event.swing_hand = true;
                return Flow::Cancel;
            }
            if crate::glue::items::is_wrench_stack(&*host, Some(&stack))
                && player.entity().is_shift_key_down(&*host) == Some(true)
            {
                take_up(host, &found, true);
                reset_dig(host);
                event.swing_hand = true;
                return Flow::Cancel;
            }
            Flow::Continue
        }
        InteractionKey::Attack => Flow::Cancel,
        _ => Flow::Continue,
    }
}

/// `CurvedTrackDestroyPacket` of the picked curve: its sound plays at the block holding the
/// picked point.
fn take_up(host: &mut dyn ClientHost, found: &CurvePick, wrench: bool) {
    let sound = found.at.map(|v| v.floor() as i32);
    let data = super::tracks::encode_curve_destroy(found.track, found.key, sound, wrench);
    crate::glue::net::send_to_server(host, super::tracks::CURVE_DESTROY, &data);
}

/// `resetBreakProgress`: the crack goes and the dig starts over.
fn reset_dig(host: &mut dyn ClientHost) {
    let pos = DIG.with_borrow_mut(|d| {
        let pos = d.pos.take();
        d.progress = 0.0;
        d.ticks = 0;
        pos
    });
    let (Some(pos), Some(player)) = (pos, host.local_player()) else {
        return;
    };
    let id = player.entity().id() as i32;
    if let Some(level) = host.level(host.dimension()) {
        let _ = level.set_client_break_progress(host, id, pos, -1);
    }
}

/// The server's answer of a dig's progress a tick at `pos`.
pub fn dig_answered(data: &[u8]) {
    if let Some(answer) = super::tracks::decode_curve_dig(data) {
        DIG.with_borrow_mut(|d| d.per_tick = Some(answer));
    }
}

/// `CurvedTrackInteraction.clientTick` and `TrackTargetingClient.clientTick`.
pub fn tick(host: &mut dyn ClientHost) {
    dig(host);
    hover(host);
}

/// `CurvedTrackInteraction.clientTick`: with attack held on a picked curve, the track's hit
/// sound every four ticks, the dig's progress (an eighth a tick in creative, else an eighth of
/// the track's progress a tick as the server answers it), a particle of the track at the picked
/// point, the crack and the swing (the server swings, for all to see); once whole the curve is
/// taken up. Two ticks without, and the dig starts over.
fn dig(host: &mut dyn ClientHost) {
    let Some(player) = host.local_player() else {
        return;
    };
    if player.may_build(&*host) != Some(true) {
        return;
    }
    let found = RESULT.with_borrow(|r| *r);
    if let Some(found) = found
        && crate::glue::keys::down(&*host, "key.attack")
    {
        let pos = found.track;
        DIG.with_borrow_mut(|d| d.pos = Some(pos));
        let Some(level) = host.level(host.dimension()) else {
            return;
        };
        let state = level.block_state(&*host, pos);
        let Some(state) = state.filter(|s| host.block_states().is_air(*s) == Some(false)) else {
            reset_dig(host);
            return;
        };
        let ticks = DIG.with_borrow(|d| d.ticks);
        if ticks.is_multiple_of(4)
            && let Some(sound) = host.block_states().sound(state)
        {
            let at = found.at.map(|v| v.floor() + 0.5);
            let play = crate::platform::SoundPlay::at(
                sound.hit.as_str(),
                crate::platform::SoundSource::Blocks,
                at,
            )
            .with_volume((sound.volume + 1.0) / 8.0)
            .with_pitch(sound.pitch * 0.5);
            host.play_local_sound(&play, 0);
        }
        let creative = player.is_creative(&*host) == Some(true);
        let progress = DIG.with_borrow_mut(|d| {
            d.ticks += 1;
            d.timeout = 2;
            d.progress += if creative {
                0.125
            } else {
                d.per_tick
                    .filter(|(p, _)| *p == pos)
                    .map_or(0.0, |(_, f)| f / 8.0)
            };
            d.progress
        });
        let at = RNG.with_borrow_mut(|r| {
            found
                .at
                .map(|v| v + f64::from((r.next_float() - 0.5) * 2.0 * 0.25))
        });
        let _ = level.add_terrain_particle(host, state, pos, at, [0.0; 3]);
        let id = player.entity().id() as i32;
        let _ = level.set_client_break_progress(host, id, pos, (progress * 10.0) as i32 - 1);
        let mut w = crate::platform::wire::Writer::new();
        w.put(&pos);
        crate::glue::net::send_to_server(host, super::tracks::CURVE_DIG, &w.into_bytes());
        if progress >= 1.0 {
            take_up(host, &found, false);
            reset_dig(host);
        }
        return;
    }
    let expired = DIG.with_borrow_mut(|d| {
        if d.timeout == 0 {
            return false;
        }
        d.timeout -= 1;
        d.timeout == 0
    });
    if expired {
        reset_dig(host);
    }
}

/// A curve taken up's particles, from the server (`spawnDestroyParticles`): the track's own
/// block particle at each point, the girders' (`metal_girder`) at theirs.
pub fn destroy_particles(host: &mut dyn ClientHost, data: &[u8]) {
    let Some((pos, track, girders)) = super::tracks::decode_curve_particles(data) else {
        return;
    };
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    let girder = host.block_state_id("create:metal_girder");
    let Some(state) = level
        .block_state(&*host, pos)
        .filter(|s| super::tracks::is_track_state(&*host, *s))
        .or_else(|| host.block_state_id("create:track"))
    else {
        return;
    };
    for at in track {
        let _ = level.add_terrain_particle(host, state, pos, at, [0.0; 3]);
    }
    if let Some(g) = girder {
        for at in girders {
            let _ = level.add_terrain_particle(host, g, pos, at, [0.0; 3]);
        }
    }
}

/// `TrackTargetingClient.clientTick`: with a station, signal or observer item in hand, the point
/// it would go on (its own pick, else the picked curve, else the track under the crosshair),
/// asked of the server whenever it changes.
fn hover(host: &mut dyn ClientHost) {
    let target = hovered(&*host);
    let Some((kind, target)) = target else {
        HOVER.set(None);
        return;
    };
    let same = HOVER.with_borrow(|h| {
        h.as_ref()
            .is_some_and(|h| h.kind == kind && h.target == target)
    });
    if same {
        return;
    }
    HOVER.set(Some(Hover {
        kind,
        target,
        pose: None,
    }));
    let data = super::tracks::encode_target_check(kind, &target);
    crate::glue::net::send_to_server(host, super::tracks::TARGET_CHECK, &data);
}

fn hovered(host: &dyn ClientHost) -> Option<(PointKind, Target)> {
    let player = host.local_player()?;
    let stack = host.living(player.entity())?.hand_item(host, Hand::Main)?;
    let kind = super::tracks::targeting_kind(host, stack.item())?;
    if let Some(t) = super::tracks::stack_pick(&stack) {
        return Some((kind, t));
    }
    if let Some(target) = curve_looked_at(host) {
        return Some((kind, target));
    }
    let look = look(host, player.entity())?;
    let Some(CrosshairTarget::Block { pos, state, .. }) = host.crosshair_target() else {
        return None;
    };
    let shape = super::tracks::shape_of(host, state)?;
    Some((kind, Target::pick([pos.x, pos.y, pos.z], shape, look)?))
}

/// The server's answer to a marker asked about: kept if still the one asked.
pub fn hover_answered(data: &[u8]) {
    let Some((kind, target, pose)) = super::tracks::decode_target_answer(data) else {
        return;
    };
    HOVER.with_borrow_mut(|h| {
        if let Some(h) = h
            && h.kind == kind
            && h.target == target
        {
            h.pose = pose;
        }
    });
}

/// `TrackTargetingClient.render`: the marker at its pose, grown by a sixteenth from its bottom
/// centre, in the track's light.
pub fn submit_custom_geometry(
    host: &dyn ClientHost,
    event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
) {
    let Some((kind, track, pose)) = HOVER.with_borrow(|h| {
        let h = h.as_ref()?;
        Some((h.kind, h.target.track, h.pose?))
    }) else {
        return;
    };
    let id = match kind {
        PointKind::Station => super::station_draw::OVERLAY,
        PointKind::Signal => super::station_draw::SIGNAL,
        PointKind::Observer => super::station_draw::OBSERVER,
    };
    let Some(model) = super::station_draw::model(host, id) else {
        return;
    };
    let light = host
        .level(host.dimension())
        .and_then(|l| {
            let b = l.brightness(host, LightLayer::Block, track)?;
            let s = l.brightness(host, LightLayer::Sky, track)?;
            LightCoords::new(b.clamp(0, 15) as u8, s.clamp(0, 15) as u8)
        })
        .unwrap_or(LightCoords::FULL_BRIGHT);
    let (origin, m) =
        create_engine::track_target::overlay_transform(track, &pose, 1.0 + 1.0 / 16.0);
    let instance = ModelInstance::new(origin, m, 0xFFFF_FFFF, light, Overlay::NONE);
    let _ = event.draw.draw_model_instances(model, &[instance]);
}

/// `TrackBlockOutline.drawCustomBlockSelection`: a track looked at is outlined by
/// [`prepare_render_buffers`] in place of the usual outline. Whether it is.
pub fn block_highlight(
    host: &dyn ClientHost,
    event: &crate::platform::BlockHighlightEvent,
) -> bool {
    let shape = super::tracks::shape_of(host, event.state);
    let track = shape.filter(|s| !track_edges(*s).is_empty());
    LOOKED_AT.set(track.map(|shape| (event.pos, shape)));
    track.is_some()
}

/// The outlines of the track and the curve segment looked at (`drawCustomBlockSelection`,
/// `drawCurveSelection`), coloured with a track in hand by whether a curve can start there; none
/// with the GUI hidden or for a spectator.
pub fn prepare_render_buffers(
    host: &dyn ClientHost,
    event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
) {
    let track = LOOKED_AT.take().filter(|(pos, _)| {
        matches!(host.crosshair_target(), Some(CrosshairTarget::Block { pos: at, .. })
            if [at.x, at.y, at.z] == *pos)
    });
    let curve = RESULT.with_borrow(|r| *r);
    if track.is_none() && curve.is_none() {
        return;
    }
    if host.hud_mode() != crate::platform::HudMode::AllVisible {
        return;
    }
    let Some(player) = host.local_player() else {
        return;
    };
    if player.is_spectator(host) != Some(false) {
        return;
    }
    let holds_track = host
        .living(player.entity())
        .and_then(|l| l.hand_item(host, Hand::Main))
        .is_some_and(|s| super::tracks::is_track_item(host, &s));
    let (edges, joins) = match (curve, track) {
        (Some(found), _) => (selection_edges(&found), false),
        (None, Some((pos, shape))) => {
            let corner = pos.map(f64::from);
            let moved = |p: [f64; 3]| [0, 1, 2].map(|i| corner[i] + p[i]);
            let edges = track_edges(shape).into_iter().map(|e| e.map(moved));
            let tilted = || {
                host.level(host.dimension())
                    .is_some_and(|level| super::tracks::shown_tilted(host, level, pos))
            };
            let joins = holds_track && !shape.is_junction() && !tilted();
            (edges.collect(), joins)
        }
        (None, None) => return,
    };
    let color = outline_color(holds_track, joins);
    let lines: Vec<WorldLine> = edges
        .into_iter()
        .map(|[a, b]| WorldLine::new(a, b, color, 2.0, WorldDepth::Tested))
        .collect();
    crate::glue::subsystem::prepare_lines(event, &lines);
}
