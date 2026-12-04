//! The client's curve pick (`TrackBlockOutline.pickCurves`, `CurvedTrackInteraction.onClickInput`):
//! the curves each loaded track block draws (`TRACKS_WITH_TURNS`, from its block entity data),
//! the curve segment under the crosshair at each pick (nearer than the vanilla hit, which then
//! becomes a miss), and a use on it: a track in hand says a curve can't start there; a station,
//! signal or observer item sends the pick to the server (`useOnCurve`,
//! `CurvedTrackSelectionPacket`); an attack does nothing.

use crate::glue::owned::OwnedEquipment as _;
use crate::platform::{
    ClientHost, ClientPickEvent, Compound, CrosshairTarget, Flow, Hand, InteractionKey,
    InteractionKeyMappingTriggeredEvent, Text,
};
use create_engine::bezier::Curve;
use create_engine::track_target::{CurvePick, pick_curves};
use std::cell::RefCell;
use std::collections::HashMap;

/// Each track block's curves drawn from it, by position: the other end and the curve.
type Turns = HashMap<[i32; 3], Vec<([i32; 3], Curve)>>;

thread_local! {
    static TURNS: RefCell<Turns> = RefCell::new(HashMap::new());
    /// The last pick's curve segment (`TrackBlockOutline.result`).
    static RESULT: RefCell<Option<CurvePick>> = const { RefCell::new(None) };
}

/// The world closed: nothing is drawn or picked.
pub fn reset() {
    TURNS.with_borrow_mut(HashMap::clear);
    RESULT.set(None);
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
fn look(host: &dyn ClientHost, entity: crate::platform::EntityRef) -> Option<[f64; 3]> {
    let [yaw, pitch] = entity.rotation(host)?;
    Some(create_engine::place::look_angle(yaw, pitch))
}

/// `pickCurves` at the end of each pick, for the local player as the camera: the reach is the
/// block interaction range; a curve segment nearer than the pick's hit replaces it with a miss.
pub fn pick(host: &dyn ClientHost, event: &mut ClientPickEvent<'_>) {
    RESULT.set(None);
    let Some(player) = host.local_player() else {
        return;
    };
    let entity = player.entity();
    if host.camera_entity() != Some(entity) || TURNS.with_borrow(HashMap::is_empty) {
        return;
    }
    let Some(look) = look(host, entity) else {
        return;
    };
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
    // A miss lies at the end of the pick's ray (the longer of the two reaches).
    let max_range = match hit {
        Some(p) => (0..3).map(|i| (p[i] - origin[i]).powi(2)).sum(),
        None => range
            .max(attr("minecraft:entity_interaction_range", 3.0))
            .powi(2),
    };
    let reach = max_range.min(range) + 1.0;
    let target = [
        origin[0] + look[0] * reach,
        origin[1] + look[1] * reach,
        origin[2] + look[2] * reach,
    ];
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

/// `CurvedTrackInteraction.onClickInput` with a curve segment picked.
pub fn interaction_key(
    host: &mut dyn ClientHost,
    event: &mut InteractionKeyMappingTriggeredEvent,
) -> Flow {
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
            let is_track = host
                .item_block(item)
                .and_then(|b| crate::glue::block_in_tag(host.tags(), b, "create:tracks"))
                == Some(true);
            if is_track {
                let mut style = crate::platform::text::TextStyle::default();
                style.color = Some("red".to_owned());
                let line = Text::translate("create.track.turn_start", Vec::new()).with_style(style);
                let _ = host.set_overlay_message(line, false);
                event.swing_hand = true;
                return Flow::Cancel;
            }
            if super::tracks::is_targeting_item(&*host, item) {
                // `useOnCurve`: `front` when the look runs against the curve there.
                let Some(look) = look(&*host, player.entity()) else {
                    return Flow::Continue;
                };
                let d = found.direction;
                let front = look[0] * d[0] + look[1] * d[1] + look[2] * d[2] < 0.0;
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
            Flow::Continue
        }
        InteractionKey::Attack => Flow::Cancel,
        _ => Flow::Continue,
    }
}
