//! Track: the track item's placement (`TrackBlockItem`, `TrackPlacement`), the curves it lays
//! and the fake track above them (`manageFakeTracksAlong`), and what clients draw of the
//! railway on its own blocks: each track block's curves (`TrackRenderer.renderBezierTurn`, with
//! a girder curve's beams, `renderGirder`) and each signal's light (`SignalRenderer`), carried
//! in the block entity's data. Metal girders in the off hand lay a girder curve, paving girders
//! under its straight runs (`TrackPaver`); a curve taken up drops its tracks and girders
//! (`BezierConnection.spawnItems`). Any other block in the off hand paves too: slabs, full
//! blocks and walls (under the rails only), each placed where the block is free.
//!
//! The station, signal and track observer items pick their track first
//! (`TrackTargetingBlockItem.useOn`): a click on track (straight, diagonal or sloped) keeps the
//! track and the way the player looked on the stack; a click on a curve keeps the curve point,
//! sent by the client's curve pick (`CurvedTrackSelectionPacket`, `curve_pick`) and checked
//! here. The block placed next, within reach, keeps the pick in its block entity
//! (`TargetTrack`, `TargetDirection`, `Bezier`), which the railway reads as it is placed and
//! loaded. `curve_pick` draws the pick where it would go (`TrackTargetingClient`), and
//! `track_preview` the join a picked track would make (`TrackPlacement.clientTick`).

use super::super::server::{ServerLevel, is_water_source, update_all, with_waterlogged};
use super::super::states;
use super::super::world::{level_index, with_world};
use super::saved;
use crate::glue::clients::PerClient;
use crate::glue::config;
use crate::glue::faces::{self, Support};
use crate::glue::items;
use crate::glue::names::Named as _;
use crate::platform::world::snapshots::PlacementSource;
use crate::platform::{
    BlockEntityDrawContext, BlockEntityOnLoadEvent, BlockEntityPart,
    BlockEntityRenderBoundingBoxEvent, BlockEntityUpdateTagEvent, BlockPart, BlockState,
    ClientHost, Compound, Hand, Host, HostBlockStates, HostSide, InteractionResult, ItemPart,
    LevelHost, LevelRef, OnBlockPlacedByEvent, Registrar, RightClickBlockEvent, ServerHost,
    StateForPlacementEvent, Tag, Text, UseItemEvent, UseOnEvent,
};
use create_engine::Block;
use create_engine::kinetics::Dir;
use create_engine::network::{Bezier, Overlap, Place, PointKind, Target};
use create_engine::pos::{checked_add, checked_sub};
use create_engine::track::{self, End, Failure, Request, STOCK_MATERIAL, TrackShape};
use create_engine::track_curves::{CurveEnd, CurveFate, Saved, curve_fate};
use create_engine::track_render::{Mat4, Piece, girder_parts, segment_parts};
use create_engine::track_target::OverlayPose;
use create_engine::trains::SignalState;
use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::HashSet;

/// The key in a track block entity's data holding the curves drawn from it.
pub const CURVES: &str = "Curves";
/// The key in a track block entity's data holding the tracks it is connected to, each end of
/// each of its curves (`TrackBlockEntity.connections`' keys).
pub const CONNECTED: &str = "Connected";
/// The key that a track's clients read [`Curves::tilted`] from.
///
/// [`Curves::tilted`]: create_engine::track_curves::Curves::tilted
pub const TILTED: &str = "Tilted";
/// The key in a signal's block entity data: 1 while it shows red.
pub const LIGHT: &str = "Light";
/// How often the light near a track's curves changed ([`relit`]), for its clients.
pub(in crate::glue) const RELIT: &str = "create:relit";

thread_local! {
    /// Track and signal block entities that came into a level, by level: their data is set
    /// from the railway at the level's next tick.
    static LOADED: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
    /// The pick a player's signal click is placing with (`useOn` sets the block entity data
    /// before `BlockItem.useOn` places it).
    static PLACING: PerClient<Target> = PerClient::default();
    /// How often the light near the curves a track draws changed.
    static RELITS: RefCell<HashMap<[i32; 3], i32>> = RefCell::default();
    /// The players whose next join is laid as wide as it fits (`TRACK_EXTENDED_CURVE`).
    static EXTENDED: PerClient<()> = PerClient::default();
}

/// The world closed.
pub fn forget() {
    LOADED.with_borrow_mut(Vec::clear);
    RELITS.take();
}

/// How often the light near the curves of the track at `pos` changed: a new number makes clients
/// draw them again.
pub(in crate::glue) fn relit(pos: [i32; 3]) -> Option<i32> {
    RELITS.with_borrow(|r| r.get(&pos).copied())
}

#[cfg(test)]
pub fn note_loaded(dim: usize, pos: [i32; 3]) {
    LOADED.with_borrow_mut(|l| l.push((dim, pos)));
}

pub fn register(r: &mut dyn Registrar) {
    let item = r.item_key("create:track");
    super::track_materials::set_stock_item(item);
    r.item_part(item, TrackItem);
    for (kind, _, id) in TARGETING {
        let item = r.item_key(id);
        r.item_part(item, TargetingItem(kind));
    }
}

/// Whether `state` is a track block: Create's own, or an active addon material's block acting
/// as it (`create::api::trains::track`).
pub(in crate::glue) fn is_track_state(host: &dyn Host, state: BlockState) -> bool {
    super::track_materials::is_track_state(host, state)
}

/// The track shape of `state`, if it is Create's track or an active addon material's block.
pub(super) fn shape_of(host: &dyn Host, state: BlockState) -> Option<TrackShape> {
    if !is_track_state(host, state) {
        return None;
    }
    TrackShape::read(&super::property(host, state, "shape")?)
}

/// The material id of the stack `stack` lays: its registered material's, or stock for a track
/// tag item no material registered (Java's `TrackMaterial.fromItem` fallback).
pub(super) fn material_of_stack(host: &dyn Host, stack: &crate::platform::ItemStack) -> String {
    super::track_materials::material_of_item(host, stack.item())
        .unwrap_or_else(|| STOCK_MATERIAL.to_owned())
}

/// `BlockHelper.copyProperties(from, to)`: `to` with each property `from` has and `to` accepts.
pub(super) fn copy_properties(host: &dyn Host, from: BlockState, to: BlockState) -> BlockState {
    let facts = host.block_states();
    let mut props: Vec<(String, String)> = Vec::new();
    let _ = from.visit_properties(&facts, &mut |k, v| props.push((k.to_owned(), v.to_owned())));
    props.iter().fold(to, |state, (k, v)| {
        state.with(&facts, k, v).unwrap_or(state)
    })
}

/// `TrackBlockItem.useOn` with a track in hand, on the server: the first click on a track picks
/// it (`select`; a junction can't start a curve); the next, on another track or where a new
/// one goes (`getPlacementState`), joins the two as `TrackPlacement.tryConnect` decides and lays
/// the track (`placeTracks`); sneaking with a pick clears it, on a block or in the air (`use`).
/// Create's message for a failure shows on the action bar. Outside creative the tracks laid are
/// paid for (`pay_tracks`). A click with the off hand is the item's ordinary placement (`useOn`'s
/// `if (pContext.getHand() == InteractionHand.OFF_HAND) return super.useOn(pContext)`).
pub(super) struct TrackItem;

#[crate::platform::sunrise_part]
impl ItemPart for TrackItem {
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        if event.hand == Hand::Off {
            return None;
        }
        let host = match host {
            HostSide::Server(host) => host,
            // The client's `useOn`: a pick or a join is the server's, so the client places no
            // block of its own for it (the stack shows a pick; a click on track makes one).
            HostSide::Client(host) => {
                let picked = items::custom(event.stack).contains_key(&SELECTION.into());
                if picked
                    && let Some(player) = host.local_player()
                    && items::sneaking(&*host, player)
                {
                    play_clear_sound(host, player);
                    return Some(InteractionResult::Success);
                }
                let on_track = host
                    .level(host.dimension())
                    .and_then(|l| l.block_state(&*host, event.pos))
                    .is_some_and(|s| is_track_state(&*host, s));
                return (picked || on_track).then_some(InteractionResult::Success);
            }
        };
        let player = crate::glue::player_of(&*host, event.player)?;
        let dimension = player
            .level(&*host)?
            .dimension()
            .id(&*host)
            .map(str::to_owned)?;
        let mut lv = ServerLevel::new(host, &dimension)?;
        use_track(&mut lv, player, event.pos, event.face, event.stack)
            .then_some(InteractionResult::SuccessServer)
    }

    /// `TrackBlockItem.use`: sneaking with a pick clears it (`clearSelection`).
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        if !items::custom(event.stack).contains_key(&SELECTION.into()) {
            return None;
        }
        match host {
            HostSide::Client(host) => {
                let player = host.local_player()?;
                if !items::sneaking(&*host, player) {
                    return None;
                }
                play_clear_sound(host, player);
                Some(InteractionResult::Success)
            }
            HostSide::Server(host) => {
                let player = crate::glue::player_of(&*host, event.player)?;
                if !items::sneaking(&*host, player) {
                    return None;
                }
                let dimension = player
                    .level(&*host)?
                    .dimension()
                    .id(&*host)
                    .map(str::to_owned)?;
                let mut lv = ServerLevel::new(host, &dimension)?;
                clear_selection(&mut lv, player, event.hand);
                Some(InteractionResult::SuccessServer)
            }
        }
    }
}

/// Sets the state at `pos`; whether it holds `state` afterwards (a write that changes nothing
/// because the block already is `state` counts). A refused write is logged.
fn place_state(lv: &mut ServerLevel<'_>, pos: [i32; 3], state: BlockState) -> bool {
    let held = lv.set_state(pos, state, update_all()) || lv.block_state(pos) == Some(state);
    if !held {
        crate::create_log!("[create] a track block write at {pos:?} was refused");
    }
    held
}

/// `TrackBlock.getStateForPlacement` with a player, on either side: `state` in the shape it goes
/// down in; None without a player, for the default state.
pub(super) fn state_for_placement(
    level: &dyn LevelHost,
    event: &StateForPlacementEvent<'_>,
) -> Option<BlockState> {
    let c = event.context;
    let PlacementSource::Player { yaw, pitch, .. } = c.source else {
        return None;
    };
    let flat = placement_look(create_engine::place::look_angle(yaw, pitch), yaw);
    let shape = shape_in(level, flat, [c.pos.x, c.pos.y, c.pos.z]);
    let wet = crate::glue::logistics::placement::in_water(level, event);
    let state = level.state_with_property(event.state, "shape", shape.name())?;
    level.state_with_property(state, "waterlogged", if wet { "true" } else { "false" })
}

/// The shape a track at `pos` takes in `level` for the horizontal look `flat`.
fn shape_in(level: &dyn LevelHost, flat: [f64; 3], pos: [i32; 3]) -> TrackShape {
    placement_shape(flat, pos, |p, face| {
        faces::sturdy_in(level, p, face, Support::Full) == Some(true)
    })
}

/// The straight or diagonal shape nearest the horizontal look `flat`, an orthogonal one becoming
/// a ramp up toward a side whose block has a sturdy top under no sturdy bottom.
fn placement_shape(
    flat: [f64; 3],
    pos: [i32; 3],
    sturdy: impl Fn([i32; 3], Dir) -> bool,
) -> TrackShape {
    let straight = TrackShape::for_placement(flat, |_| false);
    TrackShape::for_placement(flat, |negative| {
        let Some(axis) = straight.axes().first() else {
            return false;
        };
        let Some(o) = ramp_neighbour(pos, *axis, negative) else {
            return false;
        };
        sturdy(o, Dir::Up)
            && checked_add(o, [0, 1, 0]).is_some_and(|above| !sturdy(above, Dir::Down))
    })
}

/// The track `player` would place at `pos`, on either side (`TrackBlockItem.getPlacementState`);
/// none on another track (`canSurvive`) or where an entity is in the way.
pub(super) fn placed_at(
    host: &dyn Host,
    level: LevelRef,
    player: crate::platform::PlayerRef,
    look: [f64; 3],
    pos: [i32; 3],
    material: &str,
) -> Option<BlockState> {
    let below = level.block_state(host, checked_sub(pos, [0, 1, 0])?)?;
    if shape_of(host, below).is_some() {
        return None;
    }
    let yaw = player.entity().rotation(host).map_or(0.0, |r| r[0]);
    let shape = placement_shape(placement_look(look, yaw), pos, |p, face| {
        faces::sturdy(level, host, p, face, Support::Full)
    });
    let base = super::track_materials::block_default(host, material)?;
    let state = super::with_props(host, base, &[("shape", shape.name())])?;
    // `BlockItem.canPlace`'s `isUnobstructed`, which a client can't answer.
    (level.is_unobstructed(host, pos, state) != Ok(false)).then_some(state)
}

/// The block a ramp toward one side of a track at `pos` along `axis` would rise to: one axis
/// step on (or, `negative`, against) it; None if that leaves the coordinate range.
fn ramp_neighbour(pos: [i32; 3], axis: [f64; 3], negative: bool) -> Option<[i32; 3]> {
    let k = if negative { -1.0 } else { 1.0 };
    checked_add(pos, std::array::from_fn(|i| (axis[i] * k).round() as i32))
}

/// `getStateForPlacement`'s look: the horizontal part of the view, normalized; straight up or
/// down, (0, 0, 1) turned by the yaw.
fn placement_look(view: [f64; 3], yaw: f32) -> [f64; 3] {
    let len = (view[0] * view[0] + view[2] * view[2]).sqrt();
    if len > 1.0e-5 {
        return [view[0] / len, 0.0, view[2] / len];
    }
    let yaw = f64::from(yaw).to_radians();
    [-yaw.sin(), 0.0, yaw.cos()]
}

/// A `create.` line on the action bar, coloured as Create's.
fn say(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    key: &str,
    color: Option<&str>,
) {
    let mut line = Text::translate(format!("create.{key}"), Vec::new());
    if let Some(c) = color {
        let mut style = crate::platform::text::TextStyle::default();
        style.color = Some(c.to_owned());
        line = line.with_style(style);
    }
    super::action_bar(lv.host, player, line);
}

/// The pick `stack` carries (`TRACK_CONNECTING_FROM`, `ConnectingFrom`'s `pos`, `axis`,
/// `normal` and `end`), kept on the stack as in Create, so it outlasts a save.
pub(super) fn selection(stack: &crate::platform::ItemStack) -> Option<End> {
    let custom = items::custom(stack);
    let Some(Tag::Compound(c)) = custom.get(&SELECTION.into()) else {
        return None;
    };
    end_of(c)
}

/// `ConnectingFrom.CODEC`'s fields of a pick.
fn end_of(c: &Compound) -> Option<End> {
    let vec3 = |key: &str| match c.get(&key.into()) {
        Some(Tag::List(l)) => match l.as_slice() {
            [Tag::Double(x), Tag::Double(y), Tag::Double(z)] => {
                Some([*x, *y, *z].map(|b| crate::glue::finite_f64(f64::from_bits(b))))
            }
            _ => None,
        },
        _ => None,
    };
    let Some(Tag::IntArray(p)) = c.get(&"pos".into()) else {
        return None;
    };
    Some(End {
        pos: <[i32; 3]>::try_from(p.as_slice()).ok()?,
        axis: vec3("axis")?,
        normal: vec3("normal")?,
        end: vec3("end")?,
    })
}

/// A pick as `ConnectingFrom.CODEC` writes it.
fn end_to_nbt(end: &End) -> Compound {
    let vec3 = |v: [f64; 3]| Tag::List(v.iter().map(|d| Tag::Double(d.to_bits())).collect());
    let mut c = Compound::new();
    c.insert("pos".into(), Tag::IntArray(end.pos.to_vec()));
    c.insert("axis".into(), vec3(end.axis));
    c.insert("normal".into(), vec3(end.normal));
    c.insert("end".into(), vec3(end.end));
    c
}

/// The channel of `PlaceExtendedCurvePacket`: whether sprint is held as a block is clicked with a
/// pick in hand.
pub const EXTEND: &str = "create:place_extended_curve";

/// `TrackBlockItem.sendExtenderPacket`, before the block clicked is asked: a track takes the click on
/// the client (`TrackBlock.useItemOn`). Create sends it with sprint held only, so a click that a door
/// took widens the next one; the preview doesn't show that.
pub(super) fn extend_click(host: &mut dyn ClientHost, event: &RightClickBlockEvent<'_>) {
    let picked = |s: &crate::platform::ItemStack| {
        is_track_item(&*host, s) && items::custom(s).contains_key(&SELECTION.into())
    };
    if event.click.hand == Hand::Main && event.click.stack.is_some_and(picked) {
        let wide = crate::glue::keys::down(&*host, "key.sprint");
        crate::glue::net::send_to_server(host, EXTEND, &[u8::from(wide)]);
    }
}

/// `PlaceExtendedCurvePacket.handle`: `player`'s click to come lays its turn as wide as it fits
/// (`TRACK_EXTENDED_CURVE`).
pub fn extend_message(host: &dyn Host, player: crate::platform::PlayerRef, data: &[u8]) {
    let picking = |s: crate::platform::ItemStack| {
        is_track_item(host, &s) && items::custom(&s).contains_key(&SELECTION.into())
    };
    if data == [1] && items::held(host, player, Hand::Main).is_some_and(picking) {
        EXTENDED.with(|e| e.set(player, ()));
    } else {
        EXTENDED.with(|e| e.remove(player.uuid()));
    }
}

/// `AllTags.AllBlockTags.TRACKS.matches(stack)`, a registered material's item, or Create's
/// own track item.
pub(super) fn is_track_item(host: &dyn Host, stack: &crate::platform::ItemStack) -> bool {
    is_track_item_key(host, stack.item())
}

/// Whether item key `item` is a track item: a registered material's item, Create's track item,
/// or an item placing a block in `create:tracks`.
pub(in crate::glue) fn is_track_item_key(host: &dyn Host, item: crate::platform::ItemKey) -> bool {
    if super::track_materials::material_of_item(host, item).is_some() {
        return true;
    }
    if let Some(block) = host.item_block(item)
        && Some(block) == states::key_of(Block::Track)
    {
        return true;
    }
    host.item_block(item)
        .and_then(|b| crate::glue::block_in_tag(host.tags(), b, "create:tracks"))
        == Some(true)
}

/// The track item's click, with `stack` in the main hand; whether it was the track's.
fn use_track(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    pos: [i32; 3],
    face: [i32; 3],
    stack: &crate::platform::ItemStack,
) -> bool {
    let extended = EXTENDED.with(|e| e.remove(player.uuid())).is_some();
    let entity = player.entity();
    let Some(look) = entity.view_vector(&*lv.host) else {
        return false;
    };
    let Some(here) = lv.block_state(pos) else {
        return false;
    };
    let Some(from) = selection(stack) else {
        let Some(shape) = shape_of(&*lv.host, here) else {
            return false;
        };
        if shape.is_junction() {
            say(lv, player, "track.junction_start", Some("red"));
            return true;
        }
        if tilted(lv.dim, pos, shape) {
            say(lv, player, "track.turn_start", Some("red"));
            return true;
        }
        mark_selection(lv, player, Hand::Main, Some(End::select(pos, shape, look)));
        let _ = lv.level.play_sound(
            &mut *lv.host,
            "minecraft:entity.item_frame.add_item",
            pos.map(|v| f64::from(v) + 0.5),
            crate::platform::SoundSource::Blocks,
            0.75,
            1.0,
            None,
        );
        return true;
    };
    if entity.is_shift_key_down(&*lv.host) == Some(true) {
        clear_selection(lv, player, Hand::Main);
        return true;
    }
    let material = material_of_stack(&*lv.host, stack);
    // The second end: the track clicked, else a new one where the click places it.
    let (pos2, state2) = match shape_of(&*lv.host, here) {
        Some(_) => (pos, here),
        None => {
            let Some(p) = clicked_pos(lv, here, pos, face) else {
                return true;
            };
            let Some(s) = placed_at(&*lv.host, lv.level, player, look, p, &material) else {
                return true;
            };
            (p, s)
        }
    };
    let dim = lv.dim;
    let tilted = shape_of(&*lv.host, state2).is_some_and(|s| tilted(dim, pos2, s));
    let laid = lay_track(
        lv,
        from,
        &Second {
            pos: pos2,
            state: state2,
            look,
            player,
            tilted,
            item: stack.item(),
            material,
            extended,
            preview: false,
            joined: &|a, b| with_world(|w| w.dims[dim].track_curves.connected(a, b)) == Some(true),
        },
    );
    if let Ok(Some(m)) | Err(Some(m)) = laid {
        say(lv, player, &format!("track.{}", m.key()), None);
    }
    if laid.is_err() {
        if let Some(at) = entity.position(&*lv.host) {
            deny_sound(lv, at.map(|v| v.floor() as i32), 1.0);
        }
        return true;
    }
    mark_selection(lv, player, Hand::Main, None);
    let sound = HostBlockStates::block_states(&*lv.host).sound(state2);
    if let Some(s) = sound {
        lv.level.play_sound(
            &mut *lv.host,
            s.place.as_str(),
            pos2.map(|v| f64::from(v) + 0.5),
            crate::platform::SoundSource::Blocks,
            (s.volume + 1.0) / 2.0,
            s.pitch * 0.8,
            None,
        );
    }
    true
}

fn tilted(dim: usize, pos: [i32; 3], shape: TrackShape) -> bool {
    with_world(|w| w.dims[dim].track_curves.tilted(pos, shape)) == Some(true)
}

/// The two ends joined as `TrackPlacement.tryConnect` works it out, before anything is laid: the
/// click lays it, and the client shows it while the player looks for the second end.
pub(super) struct Join {
    /// Not valid either when the player has too few tracks or too little pavement.
    pub(super) info: track::Placement,
    /// `requiredTracks` and `hasRequiredTracks`.
    pub(super) tracks: i32,
    pub(super) has_tracks: bool,
    /// `requiredPavement` and `hasRequiredPavement`.
    pub(super) pavement: i32,
    pub(super) has_pavement: bool,
    paving: Vec<([i32; 3], BlockState)>,
    /// The cells each end's straight run puts a track in, flagged when they are paid for (all
    /// but a track).
    runs: [Vec<([i32; 3], bool)>; 2],
    states: [BlockState; 2],
}

/// What [`join`] is asked besides the first end.
pub(super) struct Second<'a> {
    /// The track (or the track state to place) and where it is.
    pub(super) pos: [i32; 3],
    pub(super) state: BlockState,
    pub(super) look: [f64; 3],
    pub(super) player: crate::platform::PlayerRef,
    /// It holds a slope up on one side and down on the other (`isTilted`).
    pub(super) tilted: bool,
    /// The track paid with.
    pub(super) item: crate::platform::ItemKey,
    /// The track material the stack lays (`TrackMaterial.fromItem`).
    pub(super) material: String,
    /// `TRACK_EXTENDED_CURVE`: the turn as wide as the ends allow.
    pub(super) extended: bool,
    /// On the client: a failed curve is kept to be drawn.
    pub(super) preview: bool,
    /// Whether a curve joins two tracks already.
    pub(super) joined: &'a dyn Fn([i32; 3], [i32; 3]) -> bool,
}

/// `TrackPlacement.tryConnect` from end `from` to `to`, on either side. None when either is no
/// track.
pub(super) fn join(
    host: &dyn Host,
    level: LevelRef,
    from: End,
    to: &Second<'_>,
    longest: i32,
) -> Option<Join> {
    let shape2 = shape_of(host, to.state)?;
    // A material whose block is missing or inactive lays nothing (never stock in its place).
    super::track_materials::block_default(host, &to.material)?;
    let state1 = level.block_state(host, from.pos)?;
    let info = track::try_connect(
        from,
        End::select(to.pos, shape2, to.look),
        Request {
            original_present: shape_of(host, state1).is_some(),
            second_tilted: to.tilted,
            max_length: longest,
            maximise_turn: to.extended,
            preview: to.preview,
        },
    );
    let mut out = Join {
        info,
        tracks: 0,
        has_tracks: false,
        pavement: 0,
        has_pavement: false,
        paving: Vec::new(),
        runs: [Vec::new(), Vec::new()],
        states: [state1, to.state],
    };
    if !out.info.valid {
        return Some(out);
    }
    let info = &out.info;
    // A block in the off hand paves under the run (`paveTracks`), costing what it lays.
    let paver = paver(host, level, to.player, info.positions[0]);
    if let Some(p) = &paver {
        (out.paving, out.pavement) = pave(host, level, info, p);
    }
    // Each straight run once: the cells a track goes in (a replaceable block, a flower, or a
    // track already).
    let facts = host.block_states();
    out.runs = std::array::from_fn(|i| {
        info.straight(i)
            .filter_map(|p| {
                let at = level.block_state(host, p)?;
                let can_place = facts.replaceable(at) == Some(true)
                    || crate::glue::block_in_tag(host.tags(), at.block(), "minecraft:flowers")
                        == Some(true);
                (can_place || shape_of(host, at).is_some()).then_some((p, can_place))
            })
            .collect()
    });
    // A track for each one laid where the block is replaceable or a flower, and half a track per
    // sleeper segment of the curve unless its ends are joined already.
    let straight = out.runs.iter().flatten().filter(|(_, paid)| *paid).count() as i32;
    let turn = match info.targets {
        [a, b] if (to.joined)(a, b) => 0,
        _ => info.turn_tracks(),
    };
    out.tracks = straight + turn;
    // Outside creative the player has to hold them, the tracks checked first.
    let holds = |item: crate::platform::ItemKey, need: i32| {
        let stacks = items::payable(host, to.player, |s| s.item() == item);
        let held: u32 = stacks.iter().map(|(_, s)| s.count()).sum();
        i64::from(held) >= i64::from(need)
    };
    let creative = to.player.is_creative(host) == Some(true);
    out.has_tracks = creative || holds(to.item, out.tracks);
    out.has_pavement = creative
        || out.pavement == 0
        || items::held(host, to.player, Hand::Off).is_some_and(|s| holds(s.item(), out.pavement));
    let failure = if !out.has_tracks {
        Failure::NotEnoughTracks
    } else if !out.has_pavement {
        Failure::NotEnoughPavement
    } else {
        return Some(out);
    };
    out.info.valid = false;
    out.info.curve = None;
    out.info.message = Some(failure);
    Some(out)
}

/// `ProperWaterloggedBlock.withWater` for `state` put where `at` is.
fn wet(host: &dyn Host, state: BlockState, at: Option<BlockState>) -> BlockState {
    with_waterlogged(host, state, at.is_some_and(|s| is_water_source(host, s)))
}

/// What `placeTracks` puts at `p` of a straight run of `place`: a track there stays, crossed by
/// the run where the two can cross (`TrackBlock.overlay`). A track of another material block is
/// left as it is (`TrackBlock.overlay` refuses a `placed` block that isn't `this`).
fn laid_over(lv: &ServerLevel<'_>, p: [i32; 3], place: BlockState) -> Option<BlockState> {
    let (host, at) = (&*lv.host, lv.block_state(p)?);
    match shape_of(host, at) {
        Some(existing) => {
            if at.block() != place.block() {
                return Some(at);
            }
            let over = existing.overlay(shape_of(host, place)?);
            super::with_props(host, at, &[("shape", over.name())])
        }
        None => Some(wet(host, place, Some(at))),
    }
}

/// `placeTracks` from end `from` to the track (or the track state to place) `to`: the straight
/// runs and the curve between them laid, paid for in the track in the player's main hand. Ok
/// with Create's message, if any; Err with the failure's message when they can't be joined (None
/// when there is nothing to join). The curve is kept only when both its ends were written.
pub(super) fn lay_track(
    lv: &mut ServerLevel<'_>,
    from: End,
    to: &Second<'_>,
) -> Result<Option<Failure>, Option<Failure>> {
    let longest = config::rules().max_track_placement_length;
    let Some(join) = join(&*lv.host, lv.level, from, to, longest) else {
        return Err(None);
    };
    let Join {
        info,
        tracks: need,
        pavement,
        paving,
        runs,
        states: [state1, state2],
        ..
    } = join;
    if !info.valid {
        return Err(info.message);
    }
    let Some(material_default) = super::track_materials::block_default(&*lv.host, &to.material)
    else {
        return Err(None);
    };
    let player = to.player;
    // `TrackBlockItem.useOn`: metal girders in the off hand lay a girder curve.
    let girder = items::held(&*lv.host, player, crate::platform::Hand::Off)
        .is_some_and(|s| s.item().name(&*lv.host) == "create:metal_girder");
    // `tryConnect` outside creative: paid from the stacks of the held track (the selected slot
    // after the others, then the off hand), then the pavement the same way, or nothing is laid.
    if player.is_creative(&*lv.host) != Some(true) {
        let Some(tracks) = pay_tracks(lv, player, to.item, need) else {
            return Err(Some(Failure::NotEnoughTracks));
        };
        if pavement > 0 && pay_offhand_kind(lv, player, pavement).is_none() {
            items::refund(&mut *lv.host, player, tracks);
            return Err(Some(Failure::NotEnoughPavement));
        }
    }
    for (p, state) in paving {
        place_state(lv, p, state);
    }
    // `placeTracks`: each end's state (a T junction's straight part) along its run, on the held
    // material's block with the properties the end state shares (`copyProperties`).
    for (i, state) in [state1, state2].into_iter().enumerate() {
        let Some(shape) = shape_of(&*lv.host, state) else {
            continue;
        };
        let shape = shape.without_portal().name();
        let Some(shaped) =
            super::with_props(&*lv.host, state, &[("shape", shape), ("turn", "false")])
        else {
            continue;
        };
        let place = copy_properties(&*lv.host, shaped, material_default);
        for &(p, _) in &runs[i] {
            if let Some(laid) = laid_over(lv, p, place) {
                place_state(lv, p, laid);
            }
        }
    }
    let Some(curve) = info.curve.as_ref() else {
        return Ok(info.message);
    };
    let mut ends_written = true;
    for (t, state) in info.targets.into_iter().zip([state1, state2]) {
        let base = match lv.block_state(t) {
            Some(at) if shape_of(&*lv.host, at).is_some() => at,
            at => {
                let base = copy_properties(&*lv.host, state, material_default);
                wet(&*lv.host, base, at)
            }
        };
        let written = super::with_props(&*lv.host, base, &[("turn", "true")])
            .is_some_and(|s| place_state(lv, t, s));
        ends_written &= written;
    }
    if !ends_written {
        // A curve with an end that was not written would be drawn from a track that is not
        // there.
        return Ok(info.message);
    }
    let saved = Saved {
        from: info.targets[0],
        to: info.targets[1],
        starts: curve.starts,
        axes: curve.axes,
        normals: curve.normals,
        girder,
        material: to.material.clone(),
    };
    let dim = lv.dim;
    let (from, to) = (saved.from, saved.to);
    with_world(|w| {
        w.dims[dim].track_curves.add(saved);
        w.mark_unsaved(dim, from);
        w.mark_unsaved(dim, to);
    });
    Ok(info.message)
}

/// The block the off hand paves with (`paveTracks`): its default state (a slab's double), and
/// whether it is a slab (`SlabBlock.TYPE`), wall-like (a wall or a metal girder) and a girder.
struct Paver {
    state: BlockState,
    slab: bool,
    wall: bool,
    girder: bool,
}

/// `tryConnect`'s `shouldPave` and `paveTracks`' refusals: a block item in the off hand but the
/// brackets (`INVALID_FOR_TRACK_PAVING`), whose block has no block entity and collides (at `at`).
fn paver(
    host: &dyn Host,
    level: LevelRef,
    player: crate::platform::PlayerRef,
    at: [i32; 3],
) -> Option<Paver> {
    let stack = items::held(host, player, crate::platform::Hand::Off)?;
    let id = stack.item().name(host);
    if crate::glue::decor::is_bracket_item(&id) {
        return None;
    }
    let block = host.item_block(stack.item())?;
    let mut state = host.block_state_default(block)?;
    if crate::glue::decor::has_block_entity(host, state) {
        return None;
    }
    let name = block.name(host);
    let collides = crate::glue::block_shape(
        level,
        host,
        state,
        at,
        crate::platform::BlockShapeKind::Collision,
    )
    .is_some_and(|s| !s.is_empty());
    if !collides {
        return None;
    }
    let girder = name == "create:metal_girder";
    let slab = super::with_props(host, state, &[("type", "double")]);
    if let Some(double) = slab {
        state = double;
    }
    Some(Paver {
        state,
        slab: slab.is_some(),
        wall: girder
            || crate::glue::block_in_tag(host.tags(), block, "minecraft:walls") == Some(true),
        girder,
    })
}

/// `TrackPaver.placeBlockIfFree`: another block that can be replaced is at `p`; what goes
/// there holds the water source it replaces (`ProperWaterloggedBlock.withWater`).
fn free_for(
    host: &dyn Host,
    level: LevelRef,
    p: [i32; 3],
    state: BlockState,
) -> Option<BlockState> {
    let at = level.block_state(host, p)?;
    if at.block() == state.block() || host.block_states().replaceable(at) != Some(true) {
        return None;
    }
    Some(with_waterlogged(host, state, is_water_source(host, at)))
}

/// The items a block paved under a straight run costs: a slab paver's double slab two, any
/// other block one (`TrackPaver.paveStraight`'s `itemsNeeded += slabLike ? 2 : 1`).
fn straight_cost(paver_slab: bool) -> i32 {
    if paver_slab { 2 } else { 1 }
}

/// The items a block paved on a curve costs: a half slab one, any other block two, a full
/// block of a paver that is no slab included (`TrackPaver.paveCurve`'s
/// `itemsNeeded += !placeSlab ? 2 : 1`). The half slab's other half below costs one more.
fn curve_cost(half: bool) -> i32 {
    if half { 1 } else { 2 }
}

/// A column of a paved curve: the block it paves, whether that is a half slab, and the block
/// below it (where a half slab's other half goes); None where it leaves the coordinate range.
struct CurveCell {
    target: [i32; 3],
    slab: bool,
    below: Option<[i32; 3]>,
}

/// `paveCurve`'s block for the column `key` whose lowest height is `y`: a slab paver's upper half
/// of a block is a half slab on the block above.
fn curve_cell(key: [i32; 2], y: f64, paver_slab: bool) -> Option<CurveCell> {
    let floor = y.floor() as i32;
    let slab = paver_slab && y - f64::from(floor) >= 0.5;
    let target = checked_add([key[0], floor, key[1]], [0, i32::from(slab), 0])?;
    Some(CurveCell {
        target,
        slab,
        below: checked_sub(target, [0, 1, 0]),
    })
}

/// `paveTracks`: under each end's straight run (`paveStraight`) and the curve (`paveCurve`),
/// the blocks to place and the items they cost (`straight_cost`, `curve_cost`). A girder
/// run along an axis lies along it (`AXIS`, its `x` or `z` side, neither top nor bottom); a
/// wall-like curve paves nothing but costs a girder curve two girders per two sleeper segments.
fn pave(
    host: &dyn Host,
    level: LevelRef,
    info: &track::Placement,
    paver: &Paver,
) -> (Vec<([i32; 3], BlockState)>, i32) {
    let mut out: Vec<([i32; 3], BlockState)> = Vec::new();
    let mut visited: HashSet<[i32; 3]> = HashSet::new();
    let mut needed = 0;
    for i in 0..2 {
        let a = info.axes[i];
        let mut state = paver.state;
        if paver.girder {
            let side = match a {
                [x, y, z] if y == 0.0 && z == 0.0 && x.abs() == 1.0 => Some(("x", "x")),
                [x, y, z] if y == 0.0 && x == 0.0 && z.abs() == 1.0 => Some(("z", "z")),
                _ => None,
            };
            if let Some((axis, flag)) = side {
                state = super::with_props(
                    host,
                    state,
                    &[
                        ("top", "false"),
                        ("bottom", "false"),
                        ("axis", axis),
                        (flag, "true"),
                    ],
                )
                .unwrap_or(state);
            }
        }
        for p in info.pave_straight(i, paver.wall) {
            if !visited.insert(p) {
                continue;
            }
            if let Some(s) = free_for(host, level, p, state) {
                out.push((p, s));
                needed += straight_cost(paver.slab);
            }
        }
    }
    let Some(curve) = info.curve.as_ref() else {
        return (out, needed);
    };
    if paver.wall {
        if paver.girder {
            needed += (curve.segments as i32 + 1) / 2 * 2;
        }
        return (out, needed);
    }
    let half = |t: &str| super::with_props(host, paver.state, &[("type", t)]);
    for (key, y) in curve.pave_levels() {
        let Some(cell) = curve_cell(key, y, paver.slab) else {
            continue;
        };
        let state = if cell.slab {
            half("bottom").unwrap_or(paver.state)
        } else {
            paver.state
        };
        if !visited.insert(cell.target) {
            continue;
        }
        if let Some(s) = free_for(host, level, cell.target, state) {
            out.push((cell.target, s));
            needed += curve_cost(cell.slab);
        }
        if cell.slab
            && let Some(below) = cell.below
            && visited.insert(below)
            && let Some(s) = half("top").and_then(|top| free_for(host, level, below, top))
        {
            out.push((below, s));
            needed += 1;
        }
    }
    (out, needed)
}

/// Takes `need` of the off hand's item from `player`: the inventory's stacks of it (the
/// selected slot last), then the off hand (`tryConnect`'s pavement pass, the same slot order
/// as its tracks'). The stacks it took from, as they were, or None (with nothing taken) when
/// they could not be paid.
fn pay_offhand_kind(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    need: i32,
) -> Option<Vec<(items::Slot, crate::platform::ItemStack)>> {
    let item = items::held(&*lv.host, player, crate::platform::Hand::Off)?.item();
    pay_item(lv, player, item, need)
}

/// What to take to make `need` from stacks holding `counts`, in order: the stack's index and
/// how many from it. None when they hold fewer than `need`.
fn plan_debit(counts: &[u32], need: u32) -> Option<Vec<(usize, u32)>> {
    let mut left = need;
    let mut plan = Vec::new();
    for (i, &count) in counts.iter().enumerate() {
        let take = left.min(count);
        if take > 0 {
            plan.push((i, take));
            left -= take;
        }
    }
    (left == 0).then_some(plan)
}

/// Takes `need` of `item` from `player`'s inventory stacks (the selected slot after the others)
/// and then their off hand, all or nothing: a slot the game refuses puts back what was taken, and
/// None. Otherwise the stacks taken from, as they were (`refund` gives them back).
fn pay_item(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    item: crate::platform::ItemKey,
    need: i32,
) -> Option<Vec<(items::Slot, crate::platform::ItemStack)>> {
    let stacks = items::payable(&*lv.host, player, |s| s.item() == item);
    let counts: Vec<u32> = stacks.iter().map(|(_, s)| s.count()).collect();
    let plan = plan_debit(&counts, u32::try_from(need).unwrap_or(0))?;
    let plan = plan
        .into_iter()
        .map(|(i, take)| (stacks[i].0, stacks[i].1.clone(), take))
        .collect();
    items::debit(&mut *lv.host, player, plan)
}

/// The most items that curves taken up in one tick drop each on its own, as Create drops all: the
/// game takes four times as long for twice as many in a tick, a minute for 1,000 curves, at which
/// its watchdog stops the server (`API_GAPS.md`). The curves past it drop whole stacks.
const MOST_LOOSE: u32 = 1024;

/// The most curves taken up with their tracks in one tick that show their particles.
const MOST_SHOWN: usize = 64;

/// `BezierConnection.spawnItems` for curves taken up with their track: a track at every other
/// sleeper segment but the last, and two metal girders beside it on a girder curve.
pub(super) fn drop_curves(lv: &mut ServerLevel<'_>) -> bool {
    let dim = lv.dim;
    let (dropped, taken) = with_world(|w| {
        w.settle_moves();
        let curves = &mut w.dims[dim].track_curves;
        (
            std::mem::take(&mut curves.dropped),
            std::mem::take(&mut curves.taken),
        )
    })
    .unwrap_or_default();
    let any = !dropped.is_empty();
    for s in dropped.iter().chain(&taken).take(MOST_SHOWN) {
        send_destroy_particles(lv, s);
    }
    for s in taken {
        take_up_both_ends(lv, &s);
    }
    let mut left = MOST_LOOSE;
    for s in dropped {
        take_up_both_ends(lv, &s);
        let pieces = curve_cost_of(&s).iter().map(|(_, n)| n).sum();
        match left.checked_sub(pieces) {
            Some(rest) => {
                left = rest;
                spawn_curve_items(lv, &s);
            }
            None => spawn_curve_stacks(lv, &s),
        }
    }
    any
}

/// `TrackBlock.onSneakWrenched`: the curves that went with the track at `pos` go to `player`
/// instead of dropping.
pub(crate) fn give_curves_of(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    pos: [i32; 3],
) {
    let dim = lv.dim;
    let gone = with_world(|w| {
        w.settle_moves();
        let dropped = &mut w.dims[dim].track_curves.dropped;
        let (gone, kept) = std::mem::take(dropped)
            .into_iter()
            .partition(|s: &Saved| s.from == pos || s.to == pos);
        *dropped = kept;
        gone
    });
    let gone: Vec<Saved> = gone.unwrap_or_default();
    for s in gone {
        take_up_both_ends(lv, &s);
        give_curve_items(lv, player, &s);
        send_destroy_particles(lv, &s);
    }
}

/// Curve `s` was taken up: no data of a track at its ends lists it any more. A column that was
/// away is loaded for that, as `removeInboundConnections` and `removeConnection` load it, and
/// its curve goes again as it comes in.
fn take_up_both_ends(lv: &mut ServerLevel<'_>, s: &Saved) {
    let dim = lv.dim;
    let laid = |w: &mut create_engine::world::CreateWorld| {
        w.dims[dim].track_curves.connected(s.from, s.to)
    };
    if with_world(laid) != Some(false) {
        return;
    }
    let ends = [s.from, s.to];
    crate::glue::contraptions::load_columns(lv, &ends.map(|p| (p, 0)));
    for p in ends {
        if lv.is_loaded(p) {
            crate::glue::ensure_column_in(lv, [p[0] >> 4, p[2] >> 4]);
        }
    }
    crate::glue::load_entities(lv);
    with_world(|w| {
        w.dims[dim].track_curves.remove_curve(s.from, s.to);
        w.mark_unsaved(dim, s.from);
        w.mark_unsaved(dim, s.to);
    });
}

fn blocks_drop(lv: &ServerLevel<'_>) -> bool {
    let drops = lv.level.game_rule(&*lv.host, "minecraft:block_drops");
    !matches!(drops, Ok(Some(crate::platform::GameRuleValue::Bool(false))))
}

/// The items of [`spawn_curve_items`] in whole stacks at the middle of the curve.
fn spawn_curve_stacks(lv: &mut ServerLevel<'_>, s: &Saved) {
    if !blocks_drop(lv) {
        return;
    }
    let p = s.curve().position(0.5);
    for stack in curve_stacks(&*lv.host, s) {
        let y = p[1] + f64::from(3.0f32 / 16.0);
        let _ = (lv.level).spawn_item(&mut *lv.host, p[0], y, p[2], stack, 10);
    }
}

/// `BezierConnection.spawnItems` of one curve, unless the level's blocks drop nothing. The
/// track drops are of the curve's material item: Create's track for stock and for an unknown or
/// inactive material.
pub(super) fn spawn_curve_items(lv: &mut ServerLevel<'_>, s: &Saved) {
    if !blocks_drop(lv) {
        return;
    }
    let curve = s.curve();
    let track = super::track_materials::item_id_for_material(&s.material);
    for i in (0..curve.segments).step_by(2) {
        let p = curve.position(f64::from(curve.segment_t(i)));
        let at = [p[0], p[1] + f64::from(3.0f32 / 16.0), p[2]];
        if let Some(stack) = crate::glue::packages::body::new_stack(&*lv.host, &track, 1) {
            let _ = lv
                .level
                .spawn_item(&mut *lv.host, at[0], at[1], at[2], stack, 10);
        }
        if s.girder {
            for _ in 0..2 {
                if let Some(stack) =
                    crate::glue::packages::body::new_stack(&*lv.host, "create:metal_girder", 1)
                {
                    let _ = lv
                        .level
                        .spawn_item(&mut *lv.host, at[0], at[1], at[2], stack, 10);
                }
            }
        }
    }
}

/// `BezierConnection.addItemsToPlayer`: a track for every two segments, rounded up, of the
/// curve's material item (Create's track for stock and for an unknown or inactive material), and
/// two metal girders for each on a girder curve, into `player`'s inventory in stacks of 64.
pub(super) fn give_curve_items(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    s: &Saved,
) {
    for stack in curve_stacks(&*lv.host, s) {
        items::give_back(&mut *lv.host, player, stack);
    }
}

/// What a curve gives back: a track for every two segments, rounded up, and two girders for each
/// on a girder curve.
fn curve_cost_of(s: &Saved) -> [(String, u32); 2] {
    let tracks = (s.curve().segments as u32).div_ceil(2);
    let girders = if s.girder { tracks * 2 } else { 0 };
    let track = super::track_materials::item_id_for_material(&s.material);
    [(track, tracks), ("create:metal_girder".to_owned(), girders)]
}

/// [`curve_cost_of`] in stacks of 64 at most.
fn curve_stacks(host: &dyn Host, s: &Saved) -> Vec<crate::platform::ItemStack> {
    let mut out = Vec::new();
    for (id, count) in curve_cost_of(s) {
        for from in (0..count).step_by(64) {
            let n = (count - from).min(64);
            out.extend(crate::glue::packages::body::new_stack(host, &id, n));
        }
    }
    out
}

/// The key in the track stack's custom data marking its pick (`TRACK_CONNECTING_FROM`).
const SELECTION: &str = "create:track_connecting_from";

/// `minecraft:enchantment_glint_override`: a picking track shines (`isFoil`).
struct Glint;

impl crate::platform::Component for Glint {
    type Value = bool;
    fn id(&self) -> &str {
        "minecraft:enchantment_glint_override"
    }
    fn decode(&self, value: &Tag) -> Option<bool> {
        match value {
            Tag::Byte(b) => Some(*b != 0),
            _ => None,
        }
    }
    fn encode(&self, value: bool) -> Tag {
        Tag::Byte(i8::from(value))
    }
}

/// Marks the track `player` holds in `hand` as picking `from` (`TRACK_CONNECTING_FROM`, which
/// makes it shine), or not. The stack is read again: a join has paid from it since the click.
fn mark_selection(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    hand: Hand,
    from: Option<End>,
) {
    let Some(mut stack) = items::held(&*lv.host, player, hand) else {
        return;
    };
    items::set_custom(
        &mut stack,
        &[(SELECTION, from.map(|e| Tag::Compound(end_to_nbt(&e))))],
    );
    if from.is_some() {
        let _ = stack.set(&Glint, true);
    } else {
        stack.remove(&Glint);
    }
    let _ = items::set_held(lv.host, player, hand, Some(stack));
}

/// `TrackBlockItem.clearSelection`, server side: the pick goes and the action bar says so.
fn clear_selection(lv: &mut ServerLevel<'_>, player: crate::platform::PlayerRef, hand: Hand) {
    mark_selection(lv, player, hand, None);
    say(lv, player, "track.selection_cleared", None);
}

/// `TrackBlockItem.clearSelection`, client side (`level.isClientSide`): only the clearing player
/// hears the remove sound, at their block (`level.playSound(player, player.blockPosition(), ..)`).
fn play_clear_sound(host: &mut dyn ClientHost, player: crate::platform::PlayerRef) {
    let Some(at) = player.entity().position(&*host) else {
        return;
    };
    host.play_local_sound(
        &crate::platform::SoundPlay::at(
            "minecraft:entity.item_frame.remove_item",
            crate::platform::SoundSource::Blocks,
            at.map(|v| v.floor() + 0.5),
        )
        .with_volume(0.75)
        .with_pitch(1.0),
        0,
    );
}

/// Takes `need` of the track `item` from `player` (`tryConnect`'s two passes: counted first,
/// then taken from the inventory with the selected slot last, then the off hand). The stacks
/// taken from (`refund` gives them back), or None, with nothing taken, when they have too few
/// or the game refuses a slot.
fn pay_tracks(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    item: crate::platform::ItemKey,
    need: i32,
) -> Option<Vec<(items::Slot, crate::platform::ItemStack)>> {
    pay_item(lv, player, item, need)
}

/// A block at `pos` near curves gives or stops another light than the one before it.
pub fn light_changed(
    level: &dyn LevelHost,
    dim: usize,
    pos: [i32; 3],
    old: BlockState,
    new: BlockState,
) {
    let curved = with_world(|w| {
        w.dims
            .get(dim)
            .is_some_and(|d| !d.track_curves.at.is_empty())
    });
    if curved != Some(true) || old == new {
        return;
    }
    let states = level.block_states();
    let light = |s| (states.light_emission(s), states.light_dampening(s));
    if light(old) != light(new) {
        with_world(|w| w.dims[dim].track_curves.lit.insert(pos.map(|v| v >> 4)));
    }
}

/// Curves that changed since the last tick: a track left with none is no longer `turn`
/// (`HAS_BE`), and each track's block entity carries what it draws now; then the track and
/// signal block entities that came in get their data.
pub fn sync(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    // A kept draw's light is read anew only as its block entity comes to the client again.
    for pos in with_world(|w| w.dims[dim].track_curves.relit()).unwrap_or_default() {
        if let Some(entity) = lv.host.block_entity(lv.level, pos) {
            RELITS.with_borrow_mut(|r| *r.entry(pos).or_default() += 1);
            let _ = entity.sync(&mut *lv.host);
        }
    }
    let tracks: Vec<[i32; 3]> =
        with_world(|w| w.dims[dim].track_curves.at.keys().copied().collect()).unwrap_or_default();
    let loaded: std::collections::HashSet<[i32; 3]> =
        tracks.into_iter().filter(|p| lv.is_loaded(*p)).collect();
    with_world(|w| w.dims[dim].track_curves.lazy_tick(|p| loaded.contains(&p)));
    lay_fake_track(lv);
    drop_curves(lv);
    let came: Vec<[i32; 3]> = LOADED.with_borrow(|l| {
        let here = l.iter().filter(|e| e.0 == dim);
        here.map(|e| e.1).collect()
    });
    take_drawn(lv, &came);
    let changed = with_world(|w| {
        let c = &mut w.dims[dim].track_curves.changed;
        if c.is_empty() {
            return Vec::new();
        }
        let mut c = std::mem::take(c);
        c.sort();
        c.dedup();
        c
    })
    .unwrap_or_default();
    for pos in changed {
        // What it loaded may give it curves: a plain track in its place would lose them.
        if crate::glue::entity_data::unread(dim, pos) && lv.is_loaded(pos) {
            with_world(|w| w.dims[dim].track_curves.changed.push(pos));
            continue;
        }
        let none = with_world(|w| !w.dims[dim].track_curves.at.contains_key(&pos)).unwrap_or(true);
        if none
            && let Some(state) = lv.block_state(pos)
            && shape_of(&*lv.host, state).is_some_and(|s| !s.is_portal())
            && super::property(&*lv.host, state, "turn").as_deref() == Some("true")
            && let Some(s) = super::with_props(&*lv.host, state, &[("turn", "false")])
        {
            place_state(lv, pos, s);
        }
        set_curves(lv, pos);
    }
    write_turned(lv);
    super::javas::settle(lv);
    if LOADED.with_borrow(Vec::is_empty) {
        return;
    }
    let loaded: Vec<[i32; 3]> = LOADED.with_borrow_mut(|l| {
        let (here, rest): (Vec<_>, Vec<_>) =
            std::mem::take(l).into_iter().partition(|e| e.0 == dim);
        *l = rest;
        here.into_iter().map(|e| e.1).collect()
    });
    let mut migrated = Vec::new();
    for pos in loaded {
        let state = lv.block(pos);
        match with_world(|w| w.table.get(state).map(|(b, _)| b)).flatten() {
            Some(Block::Track) => set_curves(lv, pos),
            Some(block @ (Block::TrackSignal | Block::TrackStation | Block::TrackObserver)) => {
                // Its pick, if it was placed with one (else it binds to the track beside it).
                let entity = lv.host.block_entity(lv.level, pos);
                let data = entity.as_ref().and_then(|e| e.data(&*lv.host));
                let target = data.as_ref().and_then(|d| data_target(pos, d));
                let turned = data.as_ref().and_then(data_turned);
                let place = Place { dim, pos };
                with_world(|w| {
                    w.railway.set_target(place, target);
                    w.railway.set_turned(place, target.and(turned));
                });
                if block == Block::TrackObserver {
                    with_world(|w| w.railway.show_observer(place));
                }
                if block == Block::TrackStation
                    && let Some(data) = &data
                    && super::javas::migrated(lv, pos, data)
                {
                    migrated.push(pos);
                }
                if block != Block::TrackSignal {
                    continue;
                }
                let state = with_world(|w| w.railway.lights.get(&place).copied()).flatten();
                if let Some(entity) = entity {
                    set_light(lv.host, entity, state.unwrap_or_default());
                }
            }
            _ => {}
        }
    }
    super::javas::forget_migrated(lv, &migrated);
}

/// `TrackBlockEntity.validateConnections` for the curves with an end in column `chunk` of `lv`, as
/// it comes in ([`keep_curve`]). One that isn't kept lost an end while the other's column was
/// away, or in a version that didn't save the railway after it; it goes without dropping.
pub(super) fn validate_column(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) {
    let held: Vec<[i32; 3]> = with_world(|w| {
        let c = &w.dims[lv.dim].track_curves;
        c.tracks_in(chunk[0], chunk[1]).collect()
    })
    .unwrap_or_default();
    validate(lv, held);
    drop_lost_points(lv);
}

/// Stations, signals and track observers of `lv` whose block a loaded column lacks go: the column
/// was written without it and the railway not (the game was killed in between). Create's stay in
/// its file, but a new one there has its own id.
fn drop_lost_points(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let known: Vec<Place> = with_world(|w| {
        let r = &w.railway;
        let of = r.stations.keys().chain(r.signals.keys());
        let of = of.chain(r.observers.keys()).filter(|p| p.dim == dim);
        of.copied().collect()
    })
    .unwrap_or_default();
    for place in known {
        let pos = place.pos;
        if !crate::glue::column_told(dim, [pos[0] >> 4, pos[2] >> 4])
            || !lv.is_loaded(pos)
            || lv.block_state(pos).is_none()
        {
            continue;
        }
        let stands = lv.create_block(pos);
        if with_world(|w| w.railway.lacks_block(place, stands)) == Some(true) {
            with_world(|w| w.railway.lose_points(place, stands));
            super::railway_data::mark_unsaved();
        }
    }
}

/// [`validate_column`] for every column of `lv` the subsystems have had, once the railway's saved
/// curves are back.
pub(super) fn validate_loaded(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let held: Vec<[i32; 3]> = with_world(|w| {
        let c = &w.dims[dim].track_curves;
        let told = |p: &[i32; 3]| crate::glue::column_told(dim, [p[0] >> 4, p[2] >> 4]);
        c.at.keys().copied().filter(told).collect()
    })
    .unwrap_or_default();
    validate(lv, held);
    drop_lost_points(lv);
}

/// [`validate_column`] for the curves of the tracks `held`.
pub(super) fn validate(lv: &mut ServerLevel<'_>, held: Vec<[i32; 3]>) {
    let dim = lv.dim;
    let curves: Vec<([CurveAt; 2], bool)> = with_world(|w| {
        let at = &w.dims[dim].track_curves.at;
        let ends = |p: [i32; 3]| {
            at.get(&p).into_iter().flatten().map(move |c| {
                let [here, there] = c.curve.axes;
                ([(p, here), (c.to, there)], c.primary)
            })
        };
        held.into_iter().flat_map(ends).collect()
    })
    .unwrap_or_default();
    for (ends, primary) in curves {
        let [here, there] = ends.map(|e| e.0);
        let (from, to) = if primary {
            (here, there)
        } else {
            (there, here)
        };
        let unsure =
            with_world(|w| w.dims[dim].track_curves.unsure.contains(&(from, to))) == Some(true);
        let listed = if unsure {
            Some(false)
        } else {
            listed(dim, from)
        };
        let kept = keep_curve(lv, ends, listed, false);
        let sure = unsure
            && ends
                .iter()
                .all(|e| curve_end(lv, *e, false) == CurveEnd::Holds);
        with_world(|w| {
            let curves = &mut w.dims[dim].track_curves;
            if !kept && curves.remove_curve(here, there).is_some() {
                w.mark_unsaved(dim, here);
                w.mark_unsaved(dim, there);
            } else if sure && curves.unsure.remove(&(from, to)) {
                w.mark_unsaved(dim, from);
            }
        });
    }
}

/// Whether the data of the track at `p` lists the curves the railway draws from it: once read, it
/// draws those and no others ([`Curves::load`](create_engine::track_curves::Curves::load)).
fn listed(dim: usize, p: [i32; 3]) -> Option<bool> {
    use crate::glue::entity_data::{known, unread};
    if !crate::glue::column_told(dim, [p[0] >> 4, p[2] >> 4]) || unread(dim, p) {
        return None;
    }
    Some(known(dim, p, Block::Track))
}

/// The curves the track at `pos` drew when it was saved ([`CURVES`]) that `lists`, its own list of
/// them, lacks: older versions didn't write that again for a curve whose other end was printed
/// later, in another column. Both its ends hold it then; one that was broken and came back in such
/// a version may not, so it isn't listed. A track that `/data` changed holds what it was given.
pub(super) fn drawn_unlisted(lv: &ServerLevel<'_>, pos: [i32; 3], lists: &[Saved]) -> Vec<Saved> {
    if crate::glue::entity_data::known(lv.dim, pos, Block::Track) {
        return Vec::new();
    }
    let entity = lv.host.block_entity(lv.level, pos);
    let Some(data) = entity.and_then(|e| e.data(&*lv.host)) else {
        return Vec::new();
    };
    saved::curves_of(data.get(&CURVES.into()))
        .into_iter()
        .filter(|c| c.from == pos && !lists.iter().any(|l| l.to == c.to))
        .collect()
}

/// The curves that the tracks at `came` drew when they were saved, for those whose data lists
/// none: [`drawn_unlisted`] for a track such a curve is the only one of.
fn take_drawn(lv: &mut ServerLevel<'_>, came: &[[i32; 3]]) {
    let dim = lv.dim;
    for &pos in came {
        let track = lv.block_state(pos).and_then(|s| shape_of(&*lv.host, s));
        if track.is_none() || crate::glue::entity_data::unread(dim, pos) {
            continue;
        }
        let drawn = drawn_unlisted(lv, pos, &[]);
        let new = with_world(|w| {
            let curves = &mut w.dims[dim].track_curves;
            let had = curves.unsure.len();
            for c in drawn {
                if !curves.connected(pos, c.to) {
                    curves.unsure.insert((pos, c.to));
                    curves.add(c);
                }
            }
            curves.unsure.len() > had
        });
        if new == Some(true) {
            validate(lv, vec![pos]);
        }
    }
}

/// An end of a curve: its place and the curve's axis there.
pub(super) type CurveAt = ([i32; 3], create_engine::bezier::Vec3);

/// Whether the curve between `ends` stays in `lv` ([`curve_fate`], the one rule for a curve from
/// a save, a print, a structure template or `/data`), a plain end that is to hold it made to.
/// One `placed` now goes by the blocks that are loaded; any other end waits for its column's data.
pub(super) fn keep_curve(
    lv: &mut ServerLevel<'_>,
    ends: [CurveAt; 2],
    listed: Option<bool>,
    placed: bool,
) -> bool {
    match curve_fate(ends.map(|e| curve_end(lv, e, placed)), listed) {
        CurveFate::Stays => true,
        CurveFate::Turns(plain) => ends.iter().zip(plain).all(|((p, _), plain)| {
            !plain
                || lv
                    .block_state(*p)
                    .and_then(|state| super::with_props(&*lv.host, state, &[("turn", "true")]))
                    .is_some_and(|state| place_state(lv, *p, state))
        }),
        CurveFate::Goes => false,
    }
}

/// What stands at an end of a curve. A block of an addon material inactive in this game counts as
/// holding it: its curves wait for the material.
fn curve_end(lv: &ServerLevel<'_>, (p, axis): CurveAt, placed: bool) -> CurveEnd {
    let told = || crate::glue::column_told(lv.dim, [p[0] >> 4, p[2] >> 4]);
    if !lv.is_loaded(p) || !placed && !told() {
        return CurveEnd::Away;
    }
    let Some(state) = lv.block_state(p) else {
        return CurveEnd::Away;
    };
    standing_end(&*lv.host, state, axis, placed)
}

fn standing_end(
    host: &dyn Host,
    state: BlockState,
    axis: create_engine::bezier::Vec3,
    placed: bool,
) -> CurveEnd {
    if super::track_materials::is_inactive_block(state) {
        return CurveEnd::Holds;
    }
    match shape_of(host, state) {
        Some(shape)
            if shape.is_portal()
                || super::property(host, state, "turn").as_deref() == Some("true") =>
        {
            CurveEnd::Holds
        }
        // Create compares the axes with their lengths as it places a curve, and never has one to a
        // plain diagonal or slope to load; older versions of the port do.
        Some(shape) if shape.takes_curve_end(axis) || !placed && shape.runs_along(axis) => {
            CurveEnd::Plain
        }
        _ => CurveEnd::Gone,
    }
}

/// Whether [`keep_curve`] keeps a curve printed to a track of `state` that runs along `axis` there.
pub(in crate::glue) fn takes_curve(
    host: &dyn Host,
    state: BlockState,
    axis: create_engine::bezier::Vec3,
) -> bool {
    standing_end(host, state, axis, true) != CurveEnd::Gone
}

/// The curves drawn from the track at `pos` and the tracks it is connected to, into its block
/// entity's data (sent to clients).
fn set_curves(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let shape = (lv.block_state(pos)).and_then(|s| shape_of(&*lv.host, s));
    let (curves, connected, tilted) = with_world(|w| {
        let c = &w.dims[dim].track_curves;
        (
            c.drawn_from(pos),
            c.at.get(&pos)
                .map_or_else(Vec::new, |l| l.iter().map(|c| c.to).collect()),
            shape.is_some_and(|s| c.tilted(pos, s)),
        )
    })
    .unwrap_or_default();
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let kept = entity.data(&*lv.host);
    let keeps = |key: &str| kept.as_ref().is_some_and(|d| d.contains_key(&key.into()));
    let has = keeps(CURVES) || keeps(CONNECTED);
    if curves.is_empty() && connected.is_empty() && !has {
        return;
    }
    let mut data = Compound::from([
        (CURVES.into(), saved::curves_to_nbt(&curves)),
        (CONNECTED.into(), connected_to_nbt(&connected)),
    ]);
    if tilted || keeps(TILTED) {
        data.insert(TILTED.into(), Tag::Byte(tilted.into()));
    }
    let _ = entity.merge_data(&mut *lv.host, data);
}

fn connected_to_nbt(connected: &[[i32; 3]]) -> Tag {
    Tag::List(
        connected
            .iter()
            .map(|p| Tag::IntArray(p.to_vec()))
            .collect(),
    )
}

/// `TrackBlockEntity.isTilted` of the track at `pos`, as its client was told ([`TILTED`]).
pub fn shown_tilted(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> bool {
    host.block_entity(level, pos)
        .and_then(|e| e.data(host))
        .is_some_and(|d| crate::glue::kinetics::synced(&d, TILTED) == Some(&Tag::Byte(1)))
}

/// The tracks a track's block entity data names as connected to it, as its clients read it.
pub fn connected_of(data: &Compound) -> Vec<[i32; 3]> {
    let Some(Tag::List(list)) = crate::glue::kinetics::synced(data, CONNECTED) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|t| match t {
            Tag::IntArray(p) => <[i32; 3]>::try_from(p.as_slice()).ok(),
            _ => None,
        })
        .collect()
}

/// The keys in a targeting stack's custom data holding its pick
/// (`TRACK_TARGETING_ITEM_SELECTED_POS`, `TRACK_TARGETING_ITEM_SELECTED_DIRECTION`,
/// `TRACK_TARGETING_ITEM_BEZIER`: `BezierTrackPointLocation.CODEC`'s `curve_target` and
/// `segment`).
const PICK_POS: &str = "create:track_targeting_item_selected_pos";
const PICK_DIRECTION: &str = "create:track_targeting_item_selected_direction";
const PICK_BEZIER: &str = "create:track_targeting_item_bezier";
/// The keys in a station's, signal's or observer's block entity data
/// (`TrackTargetingBehaviour.write`): its track, from the block, whether it was picked
/// `POSITIVE`, and on a curve its point (`Segment`, and `Key`: the curve's other end from the
/// block).
pub const TARGET_TRACK: &str = "TargetTrack";
pub const TARGET_DIRECTION: &str = "TargetDirection";
pub const BEZIER: &str = "Bezier";
/// The way a pick turned by a structure should point, until its track is there to tell.
const ROTATED_AXIS: &str = "RotatedAxis";
/// The way the pick of a block on a structure pointed where it was taken.
const PREV_AXIS: &str = "PrevAxis";

fn int3(t: Option<&Tag>) -> Option<[i32; 3]> {
    let Some(Tag::IntArray(p)) = t else {
        return None;
    };
    let &[x, y, z] = &p[..] else {
        return None;
    };
    Some([x, y, z])
}

/// The pick a targeting stack holds.
pub(super) fn stack_pick(stack: &crate::platform::ItemStack) -> Option<Target> {
    let c = items::custom(stack);
    let track = int3(c.get(&PICK_POS.into()))?;
    let front = matches!(c.get(&PICK_DIRECTION.into()), Some(Tag::Byte(b)) if *b != 0);
    let bezier = match c.get(&PICK_BEZIER.into()) {
        Some(Tag::Compound(b)) => Some(Bezier {
            key: int3(b.get(&"curve_target".into()))?,
            segment: match b.get(&"segment".into()) {
                Some(Tag::Int(s)) => *s,
                _ => return None,
            },
        }),
        _ => None,
    };
    Some(Target {
        track,
        front,
        bezier,
    })
}

/// Sets (or clears) the pick on `stack`, the targeting stack `player` holds in `hand`.
fn set_stack_pick(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    hand: crate::platform::Hand,
    mut stack: crate::platform::ItemStack,
    pick: Option<Target>,
) {
    let bezier = pick.and_then(|t| t.bezier).map(|b| {
        Tag::compound([
            ("curve_target", Tag::IntArray(b.key.to_vec())),
            ("segment", Tag::Int(b.segment)),
        ])
    });
    items::set_custom(
        &mut stack,
        &[
            (PICK_POS, pick.map(|t| Tag::IntArray(t.track.to_vec()))),
            (PICK_DIRECTION, pick.map(|t| Tag::Byte(i8::from(t.front)))),
            (PICK_BEZIER, bezier),
        ],
    );
    let _ = items::set_held(lv.host, player, hand, Some(stack));
}

/// Where a click on `pos` (holding `here`) places a block: `pos` itself when its block is
/// replaceable, else the block beside it on the clicked `face`; None if that leaves the
/// coordinate range.
fn clicked_pos(
    lv: &ServerLevel<'_>,
    here: BlockState,
    pos: [i32; 3],
    face: [i32; 3],
) -> Option<[i32; 3]> {
    if lv.host.block_states().replaceable(here) == Some(true) {
        Some(pos)
    } else {
        checked_add(pos, face)
    }
}

/// The pick kept in a station's, signal's or observer's block entity data, if it has one.
pub fn data_target(pos: [i32; 3], data: &Compound) -> Option<Target> {
    let track = checked_add(pos, int3(data.get(&TARGET_TRACK.into()))?)?;
    let front = matches!(data.get(&TARGET_DIRECTION.into()), Some(Tag::Byte(b)) if *b != 0);
    let bezier = match data.get(&BEZIER.into()) {
        Some(Tag::Compound(b)) => Some(Bezier {
            key: checked_add(pos, int3(b.get(&"Key".into()))?)?,
            segment: match b.get(&"Segment".into()) {
                Some(Tag::Int(s)) => *s,
                _ => return None,
            },
        }),
        _ => None,
    };
    Some(Target {
        track,
        front,
        bezier,
    })
}

/// A pick as the block entity at `pos` keeps it (`TargetTrack`, `TargetDirection`, `Bezier`).
fn target_data(pos: [i32; 3], target: &Target) -> Option<Compound> {
    let mut data = Compound::from([
        (
            TARGET_TRACK.into(),
            Tag::IntArray(checked_sub(target.track, pos)?.to_vec()),
        ),
        (TARGET_DIRECTION.into(), Tag::Byte(i8::from(target.front))),
    ]);
    if let Some(b) = target.bezier {
        data.insert(
            BEZIER.into(),
            Tag::compound([
                ("Segment", Tag::Int(b.segment)),
                ("Key", Tag::IntArray(checked_sub(b.key, pos)?.to_vec())),
            ]),
        );
    }
    Some(data)
}

fn way_tag(way: create_engine::bezier::Vec3) -> Tag {
    Tag::List(way.iter().map(|v| Tag::Double(v.to_bits())).collect())
}

fn turned_way(data: &Compound, key: &str) -> Option<create_engine::bezier::Vec3> {
    let Some(Tag::List(list)) = data.get(&key.into()) else {
        return None;
    };
    let &[Tag::Double(x), Tag::Double(y), Tag::Double(z)] = &list[..] else {
        return None;
    };
    let way = [x, y, z].map(f64::from_bits);
    way.iter().all(|v| v.is_finite()).then_some(way)
}

/// The way a structure turned the pick in a block entity's `data` to (`RotatedAxis`), until its
/// track is there to tell.
pub fn data_turned(data: &Compound) -> Option<create_engine::bezier::Vec3> {
    turned_way(data, ROTATED_AXIS)
}

/// Keeps which way the pick of the signal, station, observer or addon edge point at `pos` points
/// as a structure takes it.
pub(in crate::glue) fn carry_pick(dim: usize, pos: [i32; 3], out: &mut Compound) {
    let place = Place { dim, pos };
    if let Some(way) = with_world(|w| w.railway.pick_direction(place)).flatten() {
        out.insert(PREV_AXIS.into(), way_tag(way));
    }
}

/// [`carry_pick`] of the addon edge point block at `pos`, whose block entity holds `data`. One
/// that is no point now isn't on the railway, but its pick points some way all the same: the way a
/// structure turned it, if its data says so, else along its track.
pub(in crate::glue) fn carry_addon_pick(
    dim: usize,
    pos: [i32; 3],
    data: &Compound,
    out: &mut Compound,
) {
    let place = Place { dim, pos };
    if with_world(|w| w.railway.points.contains_key(&place)) == Some(true) {
        return carry_pick(dim, pos, out);
    }
    let way = data_turned(data).or_else(|| {
        let target = data_target(pos, data)?;
        with_world(|w| {
            // Without trains, signals or points, nothing had its graph built yet.
            if w.ensure_railway() {
                super::railway_data::mark_unsaved();
            }
            w.railway.way_of(dim, &target)
        })
        .flatten()
    });
    if let Some(way) = way {
        out.insert(PREV_AXIS.into(), way_tag(way));
    }
}

/// `TrackTargetingBehaviour.transform` on the data `own` of a block a structure turned, which
/// carried `engine`: its track and curve are from the block, so they turn with it.
pub fn turn_pick(
    own: &mut Compound,
    engine: Option<&Compound>,
    turn: create_engine::contraption::Transform,
) {
    let turned = |t: Option<&Tag>| Some(Tag::IntArray(turn.checked_vec(int3(t)?)?.to_vec()));
    let Some(track) = turned(own.get(&TARGET_TRACK.into())) else {
        return;
    };
    own.insert(TARGET_TRACK.into(), track);
    if let Some(Tag::Compound(b)) = own.get(&BEZIER.into())
        && let Some(key) = turned(b.get(&"Key".into()))
    {
        let mut b = b.clone();
        b.insert("Key".into(), key);
        own.insert(BEZIER.into(), Tag::Compound(b));
    }
    if let Some(way) = engine.and_then(|e| turned_way(e, PREV_AXIS)) {
        own.insert(ROTATED_AXIS.into(), way_tag(turn.way(way)));
    }
}

/// The keys a print gives a station, signal, observer or addon edge point
/// (`TrackTargetingBehaviour.write`; its point is made anew).
pub(in crate::glue) const PRINTED_PICK: [&str; 5] = [
    TARGET_TRACK,
    TARGET_DIRECTION,
    BEZIER,
    ROTATED_AXIS,
    PREV_AXIS,
];

/// Whether a player could have made the pick `t` a file has, from its block.
fn could_be_picked(t: &Target) -> bool {
    // No curve is longer than twice its ends are apart, at two segments a block.
    const FURTHEST: i64 = track::LONGEST_PLACEMENT as i64 + 16;
    let apart = |b: &Bezier| {
        let ways = b.key.into_iter().zip(t.track);
        let ways = ways.map(|(a, b)| (i64::from(a) - i64::from(b)).abs());
        ways.max().unwrap_or(0)
    };
    within_reach(t, [0; 3], track::LONGEST_PLACEMENT)
        && t.bezier
            .as_ref()
            .is_none_or(|b| apart(b) <= FURTHEST && (0..=FURTHEST * 4).contains(&b.segment.into()))
}

/// The way a file's pick points under `key`; none that is longer than a unit way.
fn file_way(data: &Compound, key: &str) -> Option<create_engine::bezier::Vec3> {
    turned_way(data, key).filter(|way| way.iter().all(|v| v.abs() <= 1.001))
}

/// `TrackTargetingBehaviour.transform` on what a file has of a pick, turned by `turn`; none of
/// it when no player could have picked that track from there.
pub(in crate::glue) fn print_pick(data: &mut Compound, turn: create_engine::printed::Turn) {
    let target = data_target([0; 3], data).filter(could_be_picked);
    let way = file_way(data, PREV_AXIS).map(|way| turn.way(way));
    for key in PRINTED_PICK {
        data.remove(&key.into());
    }
    let turned = target.map(|t| Target {
        track: turn.offset(t.track),
        bezier: t.bezier.map(|b| Bezier {
            key: turn.offset(b.key),
            ..b
        }),
        ..t
    });
    if let Some(own) = turned.and_then(|t| target_data([0; 3], &t)) {
        data.extend(own);
        data.extend(way.map(|way| (ROTATED_AXIS.into(), way_tag(way))));
    }
}

/// Leaves a well-formed pick a player could have made in a print's `data`, or none.
pub(in crate::glue) fn trim_pick(data: &mut Compound) {
    let target = data_target([0; 3], data).filter(could_be_picked);
    let ways = [ROTATED_AXIS, PREV_AXIS].map(|key| Some((key, file_way(data, key)?)));
    for key in PRINTED_PICK {
        data.remove(&key.into());
    }
    if let Some(own) = target.and_then(|t| target_data([0; 3], &t)) {
        data.extend(own);
        let ways = ways.into_iter().flatten();
        data.extend(ways.map(|(key, way)| (key.into(), way_tag(way))));
    }
}

/// The block entity's data at `pos` came with a print: its pick is read again.
pub(in crate::glue) fn printed(dim: usize, pos: [i32; 3]) {
    LOADED.with_borrow_mut(|l| l.push((dim, pos)));
}

/// The picks whose track told which way they point now, into their block entities.
fn write_turned(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let settled = with_world(|w| {
        let r = &mut w.railway;
        let here: Vec<_> = r.turned_settled.extract_if(.., |p| p.dim == dim).collect();
        let front = |p: &Place| Some((p.pos, r.targets.get(p)?.front));
        here.iter().filter_map(front).collect::<Vec<_>>()
    })
    .unwrap_or_default();
    for (pos, front) in settled {
        if let Some(entity) = lv.host.block_entity(lv.level, pos) {
            let data = Compound::from([
                (TARGET_DIRECTION.into(), Tag::Byte(i8::from(front))),
                (ROTATED_AXIS.into(), Tag::List(Vec::new())),
            ]);
            let _ = entity.merge_data(&mut *lv.host, data);
        }
    }
}

/// A `create.track_target.*` line on the action bar, coloured as Create's.
fn say_target(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    key: &str,
    color: Option<&str>,
) {
    say(lv, player, &format!("track_target.{key}"), color);
}

fn click_sound(lv: &mut ServerLevel<'_>, pos: [i32; 3], pitch: f32) {
    let at = pos.map(|v| f64::from(v) + 0.5);
    let source = crate::platform::SoundSource::Blocks;
    let entry = &create_engine::sound::CONTROLLER_CLICK;
    crate::glue::processing::play_entry(&mut *lv.host, lv.level, at, source, entry, 1.0, pitch);
}

fn deny_sound(lv: &mut ServerLevel<'_>, pos: [i32; 3], volume: f32) {
    let at = pos.map(|v| f64::from(v) + 0.5);
    let source = crate::platform::SoundSource::Players;
    crate::glue::processing::play_entry(
        &mut *lv.host,
        lv.level,
        at,
        source,
        &create_engine::sound::DENY,
        volume,
        1.0,
    );
}

/// `selectedPos.closerThan(placedPos, reach)`: 16, or on a curve `maxTrackPlacementLength + 16`.
fn within_reach(target: &Target, placed: [i32; 3], longest: i32) -> bool {
    let reach = if target.bezier.is_some() {
        i64::from(longest) + 16
    } else {
        16
    };
    let mut sum = 0i64;
    for (t, p) in target.track.into_iter().zip(placed) {
        let d = i64::from(t) - i64::from(p);
        if d.abs() >= reach {
            return false;
        }
        sum += d * d;
    }
    sum < reach * reach
}

/// The kind of point, the block and the item of each targeting item (`TrackTargetingBlockItem`,
/// `ofType`).
const TARGETING: [(PointKind, Block, &str); 3] = [
    (
        PointKind::Station,
        Block::TrackStation,
        "create:track_station",
    ),
    (PointKind::Signal, Block::TrackSignal, "create:track_signal"),
    (
        PointKind::Observer,
        Block::TrackObserver,
        "create:track_observer",
    ),
];

/// The kind of point the item `item` places, if it is a targeting item.
pub(super) fn targeting_kind(host: &dyn Host, item: crate::platform::ItemKey) -> Option<PointKind> {
    TARGETING.iter().find_map(|(kind, _, id)| {
        let id = crate::platform::Identifier::parse(id).ok()?;
        (host.item_key(&id) == Some(item)).then_some(*kind)
    })
}

/// Whether `item` is a station, signal or track observer item (`TrackTargetingBlockItem`).
pub fn is_targeting_item(host: &dyn Host, item: crate::platform::ItemKey) -> bool {
    targeting_kind(host, item).is_some()
}

/// The pick and its check (`withGraphLocation`) for a `kind` on the track at `pos` (`shape`):
/// the message key of a refusal, else the pick.
fn check_pick(
    lv: &ServerLevel<'_>,
    kind: PointKind,
    target: Option<Target>,
) -> Result<Target, &'static str> {
    let Some(target) = target else {
        return Err("no_junctions");
    };
    let dim = lv.dim;
    let overlap = with_world(|w| w.railway.net.overlap(&w.railway.tracks, dim, &target, kind))
        .unwrap_or(Overlap::NoTrack);
    match overlap.feedback() {
        Some(key) => Err(key),
        None => Ok(target),
    }
}

/// `TrackTargetingBlockItem.useOn` on the server: sneaking with a pick clears it; a click on
/// track picks it and the way the player looks along it (refused on a junction, where another
/// point stands, or off the graph); with no pick nothing is placed; else the block goes where the
/// click places it if the pick is within reach, keeping it (None: the block item places it).
fn use_targeting(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    event: &UseOnEvent<'_>,
    kind: PointKind,
) -> Option<InteractionResult> {
    let pos = event.pos;
    let picked = stack_pick(event.stack);
    if picked.is_some() && player.entity().is_shift_key_down(&*lv.host) == Some(true) {
        say_target(lv, player, "clear", None);
        set_stack_pick(lv, player, event.hand, event.stack.clone(), None);
        click_sound(lv, pos, 0.5);
        return Some(InteractionResult::SuccessServer);
    }
    let here = lv.block_state(pos)?;
    if let Some(shape) = shape_of(&*lv.host, here) {
        let look = player.entity().view_vector(&*lv.host)?;
        match check_pick(lv, kind, Target::pick(pos, shape, look)) {
            Err(key) => {
                say_target(lv, player, key, Some("red"));
                deny_sound(lv, pos, 0.5);
                return Some(InteractionResult::Fail);
            }
            Ok(target) => {
                set_stack_pick(lv, player, event.hand, event.stack.clone(), Some(target));
                say_target(lv, player, "set", None);
                click_sound(lv, pos, 1.0);
                return Some(InteractionResult::SuccessServer);
            }
        }
    }
    let Some(target) = picked else {
        say_target(lv, player, "missing", Some("red"));
        return Some(InteractionResult::Fail);
    };
    let Some(placed) = clicked_pos(lv, here, pos, event.face) else {
        return Some(InteractionResult::Fail);
    };
    if !within_reach(&target, placed, config::rules().max_track_placement_length) {
        say_target(lv, player, "too_far", Some("red"));
        return Some(InteractionResult::Fail);
    }
    PLACING.with(|m| m.set(player, target));
    None
}

/// The channel of a curve pick sent by a client (`CurvedTrackSelectionPacket`).
pub const CURVE_PICK: &str = "create:select_curved_track";

/// A client's curve pick: the track block, the curve's other end, `front`, the segment and the
/// hotbar slot.
pub fn encode_curve_pick(
    track: [i32; 3],
    key: [i32; 3],
    front: bool,
    segment: i32,
    slot: i32,
) -> Vec<u8> {
    let mut w = crate::platform::wire::Writer::new();
    for v in track.into_iter().chain(key) {
        w.put(&v);
    }
    w.put(&front);
    w.put(&segment);
    w.put(&slot);
    w.into_bytes()
}

/// A curve pick as sent: track block, other end, `front`, segment, slot.
type CurvePickMessage = ([i32; 3], [i32; 3], bool, i32, i32);

fn decode_curve_pick(data: &[u8]) -> Option<CurvePickMessage> {
    let mut r = crate::platform::wire::Reader::new(data);
    let mut v = [0i32; 6];
    for x in &mut v {
        *x = r.take().ok()?;
    }
    let front: bool = r.take().ok()?;
    let segment: i32 = r.take().ok()?;
    let slot: i32 = r.take().ok()?;
    r.rest()
        .is_empty()
        .then_some(([v[0], v[1], v[2]], [v[3], v[4], v[5]], front, segment, slot))
}

/// `CurvedTrackSelectionPacket` on the server (`BlockEntityConfigurationPacket.handle`, then
/// `applySettings`): from a player not spectating or in adventure, for a loaded track block
/// entity within `maxTrackPlacementLength + 16` of them, with the targeting item still in the
/// selected slot. Sneaking with a pick clears it; else the curve point is checked as a station's
/// (a signal's for the signal item; `type` is `STATION` for every other targeting item) and
/// kept on the stack.
pub fn curve_pick_message(
    host: &mut dyn ServerHost,
    player: crate::platform::PlayerRef,
    data: &[u8],
) {
    let Some((pos, key, front, segment, slot)) = decode_curve_pick(data) else {
        return;
    };
    let reach = f64::from(config::rules().max_track_placement_length + 16);
    let Some(dimension) = crate::glue::net::configurable(&*host, player, pos, reach) else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    swing_for_others(&mut lv, player);
    if lv.host.block_entity(lv.level, pos).is_none() {
        return;
    }
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    if shape_of(&*lv.host, state).is_none() {
        return;
    }
    if usize::try_from(slot).ok() != player.selected_slot(&*lv.host) {
        return;
    }
    let Some(stack) = items::held(&*lv.host, player, Hand::Main) else {
        return;
    };
    if targeting_kind(&*lv.host, stack.item()).is_none() {
        return;
    }
    if player.entity().is_shift_key_down(&*lv.host) == Some(true) && stack_pick(&stack).is_some() {
        say_target(&mut lv, player, "clear", None);
        set_stack_pick(&mut lv, player, Hand::Main, stack, None);
        click_sound(&mut lv, pos, 0.5);
        return;
    }
    let kind = if targeting_kind(&*lv.host, stack.item()) == Some(PointKind::Signal) {
        PointKind::Signal
    } else {
        PointKind::Station
    };
    let target = Target {
        track: pos,
        front,
        bezier: Some(Bezier { key, segment }),
    };
    match check_pick(&lv, kind, Some(target)) {
        Err(key) => {
            say_target(&mut lv, player, key, Some("red"));
            deny_sound(&mut lv, pos, 0.5);
        }
        Ok(target) => {
            set_stack_pick(&mut lv, player, Hand::Main, stack, Some(target));
            say_target(&mut lv, player, "set", None);
            click_sound(&mut lv, pos, 1.0);
        }
    }
}

/// The client's `player.swing(MAIN_HAND)` with a curve picked, which tells the server: the
/// others see the arm swing (the player's own client swung it already).
fn swing_for_others(lv: &mut ServerLevel<'_>, player: crate::platform::PlayerRef) {
    if let Some(living) = lv.host.living(player.entity()) {
        let _ = living.swing(&mut *lv.host, Hand::Main, false);
    }
}

/// The channel of a client's use of a track on a curve (`CurvedTrackInteraction.onClickInput`:
/// `track.turn_start` and a swing, which its client tells the server of).
pub const CURVE_TURN_START: &str = "create:curve_turn_start";

/// A track item used on a curve: its swing, for the others, if the player holds track.
pub fn turn_start_message(
    host: &mut dyn ServerHost,
    player: crate::platform::PlayerRef,
    data: &[u8],
) {
    if !data.is_empty() {
        return;
    }
    let Some(dimension) = player
        .level(&*host)
        .and_then(|l| l.dimension().id(&*host).map(str::to_owned))
    else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let holds_track =
        items::held(&*lv.host, player, Hand::Main).is_some_and(|s| is_track_item(&*lv.host, &s));
    if holds_track {
        swing_for_others(&mut lv, player);
    }
}

/// The channel of each tick a client digs at a curve (`CurvedTrackInteraction.clientTick`): the
/// track block, asked; the dig's progress a tick, answered.
pub const CURVE_DIG: &str = "create:curve_dig";

/// A tick of digging at the curves of the track at `pos`: the player's swing for all to see
/// (the client's `player.swing`, which the server never hears of here), and the answer of
/// `BlockState.getDestroyProgress` for the track, which only the server can read
/// (`PlayerRef::destroy_progress`), for a survival player's dig.
pub fn curve_dig_message(
    host: &mut dyn ServerHost,
    player: crate::platform::PlayerRef,
    data: &[u8],
) {
    let mut r = crate::platform::wire::Reader::new(data);
    let Ok(pos) = r.take::<[i32; 3]>() else {
        return;
    };
    if !r.rest().is_empty() {
        return;
    }
    let reach = f64::from(config::rules().max_track_placement_length + 16);
    let Some(dimension) = crate::glue::net::configurable(&*host, player, pos, reach) else {
        return;
    };
    let Some(lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    if shape_of(&*lv.host, state).is_none() {
        return;
    }
    if let Some(living) = lv.host.living(player.entity()) {
        let _ = living.swing(&mut *lv.host, Hand::Main, true);
    }
    let level = lv.level;
    let Some(progress) = player.destroy_progress(&mut *lv.host, level, pos, state) else {
        return;
    };
    let mut w = crate::platform::wire::Writer::new();
    w.put(&pos);
    w.put(&progress);
    crate::glue::net::send_to_player(lv.host, player, CURVE_DIG, &w.into_bytes());
}

/// A dig's answer: the track block and the progress a tick.
pub fn decode_curve_dig(data: &[u8]) -> Option<([i32; 3], f32)> {
    let mut r = crate::platform::wire::Reader::new(data);
    let pos = r.take().ok()?;
    let progress = r.take().ok()?;
    r.rest().is_empty().then_some((pos, progress))
}

/// The channel of a client's curve taken up (`CurvedTrackDestroyPacket`).
pub const CURVE_DESTROY: &str = "create:destroy_curved_track";

/// A curve taken up: the track block, the curve's other end, where its sound plays (the block
/// holding the picked point) and whether by wrench.
pub fn encode_curve_destroy(
    track: [i32; 3],
    key: [i32; 3],
    sound: [i32; 3],
    wrench: bool,
) -> Vec<u8> {
    let mut w = crate::platform::wire::Writer::new();
    for v in track.into_iter().chain(key).chain(sound) {
        w.put(&v);
    }
    w.put(&wrench);
    w.into_bytes()
}

/// A curve taken up as sent: track block, other end, sound block, wrench.
type CurveDestroyMessage = ([i32; 3], [i32; 3], [i32; 3], bool);

fn decode_curve_destroy(data: &[u8]) -> Option<CurveDestroyMessage> {
    let mut r = crate::platform::wire::Reader::new(data);
    let mut v = [0i32; 9];
    for x in &mut v {
        *x = r.take().ok()?;
    }
    let wrench: bool = r.take().ok()?;
    r.rest().is_empty().then_some((
        [v[0], v[1], v[2]],
        [v[3], v[4], v[5]],
        [v[6], v[7], v[8]],
        wrench,
    ))
}

/// The channel the server tells the clients near a curve taken up of its particles
/// (`spawnDestroyParticles`' `sendParticles`): the block state's own particle, as each client
/// draws it.
pub const CURVE_PARTICLES: &str = "create:curve_destroy_particles";

/// `CurvedTrackDestroyPacket` on the server (`BlockEntityConfigurationPacket.handle`, then
/// `applySettings`): from a player not spectating or in adventure, for a loaded track block
/// entity within `maxTrackPlacementLength + 16` of them. The curve goes from both its ends and
/// the graph; with the wrench its items go to the player (`addItemsToPlayer`) and the wrench's
/// sound plays, else they drop (`spawnItems`), both but in creative; then its particles and the
/// track's break sound.
pub fn curve_destroy_message(
    host: &mut dyn ServerHost,
    player: crate::platform::PlayerRef,
    data: &[u8],
) {
    let Some((pos, key, sound, wrench)) = decode_curve_destroy(data) else {
        return;
    };
    let reach = f64::from(config::rules().max_track_placement_length + 16);
    let Some(dimension) = crate::glue::net::configurable(&*host, player, pos, reach) else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    swing_for_others(&mut lv, player);
    if lv.host.block_entity(lv.level, pos).is_none() {
        return;
    }
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    if shape_of(&*lv.host, state).is_none() {
        return;
    }
    let dim = lv.dim;
    let Some(removed) = with_world(|w| w.dims[dim].track_curves.remove_curve(pos, key)).flatten()
    else {
        return;
    };
    take_up_both_ends(&mut lv, &removed);
    let creative = items::creative(&*lv.host, player);
    let at = sound.map(|v| f64::from(v) + 0.5);
    if wrench {
        let pitch = lv
            .level
            .with_random(&mut *lv.host, |r| r.next_float())
            .map_or(0.75, |f| f * 0.5 + 0.5);
        let source = crate::platform::SoundSource::Blocks;
        let entry = &create_engine::sound::WRENCH_REMOVE;
        crate::glue::processing::play_entry(&mut *lv.host, lv.level, at, source, entry, 1.0, pitch);
        if !creative {
            give_curve_items(&mut lv, player, &removed);
        }
    } else if !creative {
        spawn_curve_items(&mut lv, &removed);
    }
    send_destroy_particles(&mut lv, &removed);
    let Some(s) = HostBlockStates::block_states(&*lv.host).sound(state) else {
        return;
    };
    lv.level.play_sound(
        &mut *lv.host,
        s.break_sound.as_str(),
        at,
        crate::platform::SoundSource::Blocks,
        (s.volume + 1.0) / 2.0,
        s.pitch * 0.8,
        None,
    );
}

/// `spawnDestroyParticles`: the points, to the players within 32 blocks of the curve's start, and
/// an end still standing, which shows the track's look.
fn send_destroy_particles(lv: &mut ServerLevel<'_>, s: &Saved) {
    let (track, girders) =
        create_engine::track_target::destroy_particle_points(&s.curve(), s.girder);
    let from = s.from.map(f64::from);
    let near: Vec<crate::platform::PlayerRef> = lv
        .players()
        .into_iter()
        .filter(|p| {
            p.entity().position(&*lv.host).is_some_and(|q| {
                (0..3).map(|i| (q[i] - from[i]).powi(2)).sum::<f64>() < 32.0 * 32.0
            })
        })
        .collect();
    if near.is_empty() {
        return;
    }
    let flat = |v: &[[f64; 3]]| v.iter().flatten().copied().collect::<Vec<f64>>();
    let mut w = crate::platform::wire::Writer::new();
    let stands = |p: &[i32; 3]| {
        (lv.block_state(*p)).is_some_and(|state| shape_of(&*lv.host, state).is_some())
    };
    w.put(&[s.from, s.to].into_iter().find(stands).unwrap_or(s.from));
    w.put(&flat(&track));
    w.put(&flat(&girders));
    crate::glue::net::send_to_players(lv.host, &near, CURVE_PARTICLES, &w.into_bytes());
}

/// A curve taken up's particles as sent: the track block, then the track's and the girders'
/// points.
type CurveParticles = ([i32; 3], Vec<[f64; 3]>, Vec<[f64; 3]>);

/// The most points of a curve's track, or of its girders: two for each half block of its length,
/// which is 32 blocks at the most by hand.
const MOST_POINTS: usize = 1024;

/// Reads [`CurveParticles`].
pub fn decode_curve_particles(data: &[u8]) -> Option<CurveParticles> {
    let mut r = crate::platform::wire::Reader::new(data);
    let from: [i32; 3] = r.take().ok()?;
    let track: Vec<f64> = r.take().ok()?;
    let girders: Vec<f64> = r.take().ok()?;
    let points = |v: Vec<f64>| -> Option<Vec<[f64; 3]>> {
        v.len()
            .is_multiple_of(3)
            .then(|| v.chunks(3).map(|c| [c[0], c[1], c[2]]).collect())
    };
    let sane = track.iter().chain(&girders).all(|v| v.is_finite());
    if !r.rest().is_empty() || !sane || track.len().max(girders.len()) > 3 * MOST_POINTS {
        return None;
    }
    Some((from, points(track)?, points(girders)?))
}

/// The channel of the client's highlight check (`TrackTargetingClient.clientTick`'s
/// `withGraphLocation`), asked and answered.
pub const TARGET_CHECK: &str = "create:track_target_check";

/// A highlight check: the kind (station 0, signal 1, observer 2) and the target.
pub fn encode_target_check(kind: PointKind, t: &Target) -> Vec<u8> {
    let mut w = crate::platform::wire::Writer::new();
    w.put(&point_kind_byte(kind));
    put_target(&mut w, t);
    w.into_bytes()
}

fn point_kind_byte(kind: PointKind) -> u8 {
    match kind {
        PointKind::Station => 0,
        PointKind::Signal => 1,
        PointKind::Observer => 2,
    }
}

fn put_target(w: &mut crate::platform::wire::Writer, t: &Target) {
    w.put(&t.track);
    w.put(&t.front);
    let b = t.bezier.unwrap_or(Bezier {
        key: [0; 3],
        segment: -1,
    });
    w.put(&t.bezier.is_some());
    w.put(&b.key);
    w.put(&b.segment);
}

fn take_target(r: &mut crate::platform::wire::Reader<'_>) -> Option<Target> {
    let track: [i32; 3] = r.take().ok()?;
    let front: bool = r.take().ok()?;
    let has: bool = r.take().ok()?;
    let key: [i32; 3] = r.take().ok()?;
    let segment: i32 = r.take().ok()?;
    Some(Target {
        track,
        front,
        bezier: has.then_some(Bezier { key, segment }),
    })
}

/// A highlight check as asked: the kind and the target.
fn decode_target_check(data: &[u8]) -> Option<(PointKind, Target)> {
    let mut r = crate::platform::wire::Reader::new(data);
    let kind = match r.take::<u8>().ok()? {
        0 => PointKind::Station,
        1 => PointKind::Signal,
        2 => PointKind::Observer,
        _ => return None,
    };
    let target = take_target(&mut r)?;
    r.rest().is_empty().then_some((kind, target))
}

/// The answer: the target asked about, and the marker's pose when it is free (`feedback` none).
pub fn decode_target_answer(data: &[u8]) -> Option<(PointKind, Target, Option<OverlayPose>)> {
    let mut r = crate::platform::wire::Reader::new(data);
    let kind = match r.take::<u8>().ok()? {
        0 => PointKind::Station,
        1 => PointKind::Signal,
        2 => PointKind::Observer,
        _ => return None,
    };
    let target = take_target(&mut r)?;
    let valid: bool = r.take().ok()?;
    let pose = if valid {
        let v: [f64; 8] = r.take().ok()?;
        let flip: bool = r.take().ok()?;
        Some(OverlayPose {
            offset: [v[0], v[1], v[2]],
            yaw: v[3],
            pitch: v[4],
            lift: [v[5], v[6], v[7]],
            flip,
        })
    } else {
        None
    };
    r.rest().is_empty().then_some((kind, target, pose))
}

/// `withGraphLocation` for the client's highlight, on the server's graph: the answer, with the
/// marker's pose when the point is free. Only for a player holding a targeting item, within
/// `maxTrackPlacementLength + 16` of the track.
pub fn target_check_message(
    host: &mut dyn ServerHost,
    player: crate::platform::PlayerRef,
    data: &[u8],
) {
    let Some((kind, target)) = decode_target_check(data) else {
        return;
    };
    let reach = f64::from(config::rules().max_track_placement_length + 16);
    let Some(dimension) = crate::glue::net::configurable(&*host, player, target.track, reach)
    else {
        return;
    };
    let Some(lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let holds = items::held(&*lv.host, player, Hand::Main)
        .and_then(|s| targeting_kind(&*lv.host, s.item()));
    if holds != Some(kind) {
        return;
    }
    super::railway::railway_ready();
    let dim = lv.dim;
    let pose = check_pick(&lv, kind, Some(target))
        .ok()
        .and_then(|t| with_world(|w| super::station_draw::target_pose(w, dim, &t)).flatten());
    let mut w = crate::platform::wire::Writer::new();
    w.put(&point_kind_byte(kind));
    put_target(&mut w, &target);
    w.put(&pose.is_some());
    if let Some(p) = pose {
        let v = [
            p.offset[0],
            p.offset[1],
            p.offset[2],
            p.yaw,
            p.pitch,
            p.lift[0],
            p.lift[1],
            p.lift[2],
        ];
        w.put(&v);
        w.put(&p.flip);
    }
    let data = w.into_bytes();
    crate::glue::net::send_latest_to_players(lv.host, &[player], TARGET_CHECK, &[], &data);
}

/// A station, signal or track observer item (`TrackTargetingBlockItem`).
struct TargetingItem(PointKind);

#[crate::platform::sunrise_part]
impl ItemPart for TargetingItem {
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            // The client's `useOn`: a clear or a pick is the server's; with no pick nothing is
            // placed.
            HostSide::Client(host) => {
                let picked = stack_pick(event.stack).is_some();
                let sneaking = host
                    .local_player()
                    .and_then(|p| p.is_secondary_use_active(&*host))
                    == Some(true);
                let on_track = host
                    .level(host.dimension())
                    .and_then(|l| l.block_state(&*host, event.pos))
                    .is_some_and(|s| is_track_state(&*host, s));
                if (picked && sneaking) || on_track {
                    return Some(InteractionResult::Success);
                }
                return (!picked).then_some(InteractionResult::Fail);
            }
        };
        PLACING.with(|m| m.remove(event.player));
        let player = crate::glue::player_of(&*host, event.player)?;
        let dimension = player
            .level(&*host)?
            .dimension()
            .id(&*host)
            .map(str::to_owned)?;
        let mut lv = ServerLevel::new(host, &dimension)?;
        use_targeting(&mut lv, player, event, self.0)
    }

    /// The rest of `useOn` once the block is placed: the pick into its block entity
    /// (`BLOCK_ENTITY_DATA`: `TargetTrack` from the block, `TargetDirection`, `Bezier`), off the
    /// stack, and `track_target.success`.
    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut OnBlockPlacedByEvent<'_>) {
        let Some(player) = event.placer else {
            return;
        };
        let Some(target) = PLACING.with(|m| m.remove(player.uuid())) else {
            return;
        };
        let Some(&(_, block, _)) = TARGETING.iter().find(|t| t.0 == self.0) else {
            return;
        };
        if event.state.block() != states::key(block) {
            return;
        }
        let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        let (dim, pos) = (lv.dim, event.pos);
        let Some(entity) = lv.host.block_entity(lv.level, pos) else {
            return;
        };
        let (Some(mut data), Some(target_data)) =
            (entity.data(&*lv.host), target_data(pos, &target))
        else {
            return;
        };
        without_pick(&mut data);
        for (k, v) in target_data {
            data.insert(k, v);
        }
        if entity.replace_data(&mut *lv.host, data).is_err() {
            return;
        }
        with_world(|w| w.railway.set_target(Place { dim, pos }, Some(target)));
        for hand in [crate::platform::Hand::Main, crate::platform::Hand::Off] {
            if let Some(stack) = items::held(&*lv.host, player, hand)
                && stack_pick(&stack).is_some()
            {
                set_stack_pick(&mut lv, player, hand, stack, None);
            }
        }
        say_target(&mut lv, player, "success", Some("green"));
    }
}

/// Create takes the pick off the stack before the block is placed (`stack.remove`), so the
/// block entity keeps no copy of it in its components.
fn without_pick(data: &mut Compound) {
    let Some(Tag::Compound(components)) = data.get_mut(&"components".into()) else {
        return;
    };
    if let Some(Tag::Compound(custom)) = components.get_mut(&"minecraft:custom_data".into()) {
        for key in [PICK_POS, PICK_DIRECTION, PICK_BEZIER] {
            custom.remove(&key.into());
        }
        if custom.is_empty() {
            components.remove(&"minecraft:custom_data".into());
        }
    }
    if components.is_empty() {
        data.remove(&"components".into());
    }
}

/// Whether a signal's data shows an invalid signal's blink.
pub fn blinking(nbt: &Compound) -> bool {
    matches!(nbt.get(&LIGHT.into()), Some(Tag::Byte(l)) if *l as u8 == create_engine::trains::LIGHT_BLINK)
}

/// A signal's light into its block entity's data: dark, red or blinking (`SignalRenderer`,
/// `SignalState::light`), and its whole state (`SIGNAL_STATE`, `SignalState`'s ordinal) for a
/// nixie tube in front of it.
fn set_light(
    host: &mut dyn ServerHost,
    entity: crate::platform::BlockEntityRef,
    state: SignalState,
) {
    let data = Compound::from([
        (LIGHT.into(), Tag::Byte(state.light() as i8)),
        (SIGNAL_STATE.into(), Tag::Byte(state.index() as i8)),
    ]);
    let _ = entity.merge_data(host, data);
}

/// The key of a signal's state in its block entity's data (`SignalBlockEntity.getState`'s
/// ordinal).
pub const SIGNAL_STATE: &str = "SignalState";

/// A signal's state as its block entity's data says (`INVALID` when it says none).
pub fn signal_state_of(data: &Compound) -> SignalState {
    match data.get(&SIGNAL_STATE.into()) {
        Some(Tag::Byte(b)) => SignalState::from_index(*b as u8),
        _ => SignalState::Invalid,
    }
}

/// Signal lights that changed in the railway's tick (None: the signal is gone), those in this
/// level.
pub fn lights_changed(lv: &mut ServerLevel<'_>, lights: &[(Place, Option<SignalState>)]) {
    for &(place, state) in lights {
        if place.dim != lv.dim {
            continue;
        }
        if let Some(state) = state
            && let Some(entity) = lv.host.block_entity(lv.level, place.pos)
        {
            set_light(lv.host, entity, state);
        }
    }
}

/// `TrackBlockEntity.manageFakeTracksAlong` for curves added or gone: fake track (`Track
/// Marker for Maps`) laid in the replaceable blocks above a curve (waterlogged in a water
/// source, never in another fluid), taken up with it. Create also lays it again every lazy tick
/// (`TrackBlockEntity.lazyTick`, rate 100: `Curves::lazy_tick` queues it here) and lets it decay
/// by random ticks (`FakeTrackBlockEntity.keepAlive`); the decay is not ported.
fn lay_fake_track(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let fake = with_world(|w| {
        let f = &mut w.dims[dim].track_curves.fake;
        if f.is_empty() {
            Vec::new()
        } else {
            std::mem::take(f)
        }
    })
    .unwrap_or_default();
    if fake.is_empty() {
        return;
    }
    let Some(dry) = lv.host.block_state_default(states::key(Block::FakeTrack)) else {
        return;
    };
    let wet = super::with_props(&*lv.host, dry, &[("waterlogged", "true")]).unwrap_or(dry);
    for (p, lay) in fake {
        // Nothing is read in an unloaded chunk.
        let Some(here) = lv.block_state(p) else {
            continue;
        };
        let present = here == dry || here == wet;
        if !lay {
            if present {
                // `removeBlock`: its water stays.
                let name = if here == wet {
                    "minecraft:water"
                } else {
                    "minecraft:air"
                };
                if let Some(s) = super::default_state(&*lv.host, name) {
                    place_state(lv, p, s);
                }
            }
            continue;
        }
        if present {
            continue;
        }
        let fluid = here.fluid_state(&lv.host.block_states());
        let water = is_water_source(&*lv.host, here);
        let wet_here = fluid.is_some_and(|f| !f.is_empty());
        if (wet_here && !water) || lv.host.block_states().replaceable(here) != Some(true) {
            continue;
        }
        place_state(lv, p, if water { wet } else { dry });
    }
}

/// Widens `bounds` (min corner, then max corner) to hold the block `rel` away, one block
/// below and two above.
fn expand_bounds(bounds: &mut [f32; 6], rel: [f32; 3]) {
    for (k, d) in rel.into_iter().enumerate() {
        bounds[k] = bounds[k].min(d - 1.0);
        bounds[k + 3] = bounds[k + 3].max(d + 2.0);
    }
}

/// Widens `bounds` around a curve's `endpoints`, relative to the block entity at `origin`.
fn expand_curve_bounds(bounds: &mut [f32; 6], origin: [i32; 3], endpoints: [[i32; 3]; 2]) {
    for p in endpoints {
        expand_bounds(
            bounds,
            [0, 1, 2].map(|k| (i64::from(p[k]) - i64::from(origin[k])) as f32),
        );
    }
}

/// `TrackRenderer.getViewDistance`: twice the game's 96 blocks.
const VIEW_DISTANCE: f64 = 192.0;

/// How far the block entity of `block` is drawn, which others draw `given` blocks away.
pub(super) fn view_distance(block: &str, given: f64) -> f64 {
    if block == "create:track" || super::track_materials::is_registered_id(block) {
        given.max(VIEW_DISTANCE)
    } else {
        given
    }
}

/// Create's track and signal blocks' part on the kept blocks' block entity: their data is set
/// when they come in, carried to clients, and drawn there.
pub struct TrackEntity;

#[crate::platform::sunrise_part]
impl BlockPart for TrackEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for TrackEntity {
    fn block_entity_on_load(&self, event: &mut BlockEntityOnLoadEvent<'_>) {
        let Some((entity, host)) = crate::glue::loaded_entity(&mut event.subject) else {
            return;
        };
        let (Some(level), Some(pos)) = (entity.level(&*host), entity.position(&*host)) else {
            return;
        };
        let Some(state) = level.block_state(&*host, pos) else {
            return;
        };
        let ours = shape_of(&*host, state).is_some()
            || [
                Block::TrackSignal,
                Block::TrackStation,
                Block::TrackObserver,
            ]
            .into_iter()
            .any(|b| state.block() == states::key(b));
        if !ours {
            return;
        }
        let Some(dim) = level
            .dimension()
            .id(&*host)
            .map(str::to_owned)
            .and_then(|d| level_index(&d))
        else {
            return;
        };
        LOADED.with_borrow_mut(|l| l.push((dim, pos)));
    }

    /// A track's curves as its client gets them, for the curve pick (`TRACKS_WITH_TURNS`).
    fn block_entity_data_received(
        &self,
        event: &mut crate::platform::BlockEntityDataReceivedEvent<'_>,
    ) {
        if !event.tag.contains_key(&CURVES.into()) {
            return;
        }
        let Some(pos) = event
            .subject
            .with_view(|v| {
                (v.state().block() == states::key(Block::Track)
                    || states::aliased(v.state()) == Some(Block::Track))
                .then(|| v.position())
            })
            .flatten()
        else {
            return;
        };
        super::curve_pick::received(pos, event.tag);
        if let Some(curves) = event.tag.get(&CURVES.into()) {
            super::curve_sections::received(event.subject.host(), pos, curves);
        }
    }

    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        let keys = [
            CURVES,
            LIGHT,
            SIGNAL_STATE,
            super::station_draw::KEY,
            super::station_draw::MARK,
        ];
        crate::glue::told::update_tag(event.pos, event.entity.nbt(), keys.into_iter())
    }

    fn block_entity_view_distance(
        &self,
        _host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntityViewDistanceEvent<'_>,
    ) {
        event.distance = view_distance(event.block, event.distance);
    }

    fn block_entity_render_bounding_box(
        &self,
        host: &dyn ClientHost,
        event: &mut BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        if event.state.block() == states::key(Block::TrackSignal) {
            // Its marker, on its track up to 16 blocks away.
            if let Some(Tag::Compound(c)) =
                crate::glue::kinetics::synced(event.entity.nbt(), super::station_draw::MARK)
                && let Some(Tag::IntArray(t)) = c.get(&"t".into())
                && let &[x, y, z] = &t[..]
            {
                expand_bounds(event.bounds, [x as f32, y as f32, z as f32]);
            }
            return;
        }
        if shape_of(host, event.state).is_none() {
            return;
        }
        let origin = event.pos;
        if super::curve_sections::far_ends(origin, &mut |to| {
            expand_curve_bounds(event.bounds, origin, [origin, to]);
        }) {
            return;
        }
        for s in saved::curves_of(event.entity.nbt().get(&CURVES.into())) {
            expand_curve_bounds(event.bounds, origin, [s.from, s.to]);
        }
    }

    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        let Some(event) = &mut crate::glue::Submit::of(event) else {
            return;
        };
        // Hot: every kept block's draw; a few compares for any other block.
        let block = event.state.block();
        if block == states::key(Block::TrackStation) {
            super::station_draw::draw(host, event.draw, event.pos, event.entity.nbt());
            return;
        }
        if block == states::key(Block::TrackObserver) {
            super::station_draw::draw_mark(host, event.draw, event.entity.nbt());
            return;
        }
        let signal = block == states::key(Block::TrackSignal);
        if !signal && shape_of(host, event.state).is_none() {
            return;
        }
        let nbt = event.entity.nbt();
        if signal {
            super::station_draw::draw_mark(host, event.draw, nbt);
        }
        if draw_light(host, event) {
            return;
        }
        let in_sections = event.riding.is_none() && super::curve_sections::holds(event.pos);
        let rests = in_sections && !super::curve_sections::handing_over(event.pos);
        if rests && event.draw.crumbling_stage().is_none() {
            return;
        }
        let curves = saved::curves_of(event.entity.nbt().get(&CURVES.into()));
        if curves.is_empty() {
            return;
        }
        let (track, girders) = curve_models(host);
        // `TrackVisual.collectCrumblingInstances`.
        event.draw.crumbling(true);
        draw_curves(event.draw, event.pos, &curves, track, girders);
        // Kept, it would stay as the crack goes (`curve_sections::holds`).
        if !in_sections {
            event.draw.keep();
        }
    }
}

pub(super) type Models = [Option<BlockState>; 3];

/// Create's own pieces of a curve: the tie and both rails, and a girder's middle, top and bottom.
pub(super) fn curve_models(host: &dyn ClientHost) -> (Models, Models) {
    let part = |name: &str| partial_state(host, name, "south");
    let track = [
        "part_track_tie",
        "part_track_segment_left",
        "part_track_segment_right",
    ]
    .map(part);
    let girders = [
        "part_girder_segment_middle",
        "part_girder_segment_top",
        "part_girder_segment_bottom",
    ]
    .map(part);
    (track, girders)
}

/// `renderBezierTurn` of each of `curves`, drawn from the track at `origin`: a girder curve's
/// beams and caps (`renderGirder`, with `girders`' middle, top and bottom), then the sleepers
/// and rails. Each curve draws its material's tie, left rail and right rail blocks
/// (`TrackMaterial`'s `TrackModelHolder`), and Create's own pieces in `track` (tie, left, right)
/// for stock, for an unknown or inactive material, and for any piece whose block its material
/// names none of or the game lacks.
pub(super) fn draw_curves(
    draw: &mut dyn BlockEntityDrawContext,
    origin: [i32; 3],
    curves: &[Saved],
    track: [Option<BlockState>; 3],
    girders: [Option<BlockState>; 3],
) {
    // `ShaderLightVisual`: each piece by the light where it lies, read as the track is drawn anew.
    // Under a spin that stands still it would be read each frame: 30 curves took 1 to 2 ms.
    draw.level_light();
    each_piece(origin, curves, track, girders, |state, m| {
        draw_posed(draw, m, |d| {
            d.block(state);
        });
    });
}

/// Each model of `curves`, as the track at `origin` draws them, and where it lies from there.
pub(super) fn each_piece(
    origin: [i32; 3],
    curves: &[Saved],
    track: Models,
    girders: Models,
    mut each: impl FnMut(BlockState, &Mat4),
) {
    for s in curves {
        let curve = s.curve();
        let mut pieces = if s.girder {
            girder_parts(&curve, origin)
        } else {
            Vec::new()
        };
        pieces.extend(segment_parts(&curve, origin));
        let [tie, left, right] = super::track_materials::curve_blocks(&s.material, track);
        for (piece, m) in pieces {
            let key = match piece {
                Piece::Tie => tie,
                Piece::RailLeft => left,
                Piece::RailRight => right,
                Piece::GirderMiddle => girders[0],
                Piece::GirderTop => girders[1],
                Piece::GirderBottom => girders[2],
            };
            if let Some(key) = key {
                each(key, &m);
            }
        }
    }
}

/// `SignalRenderer`'s light, as the signal last showed it. Whether it has one.
pub(super) fn draw_light(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) -> bool {
    if let Some(Tag::Byte(light)) = event.entity.nbt().get(&LIGHT.into()) {
        // `SignalRenderer`: Create's `indicator_on` partial, full bright, while red (and an
        // invalid signal's blink, the first 3 ticks of every 40); `indicator_off` else.
        let light = *light as u8;
        let blink = light == create_engine::trains::LIGHT_BLINK;
        let on = light == create_engine::trains::LIGHT_RED
            || (blink && event.draw.animation_time().rem_euclid(40.0) < 3.0);
        let name = if on {
            "part_signal_indicator_on"
        } else {
            "part_signal_indicator_off"
        };
        if let Some(b) = partial_state(host, name, "up") {
            let lit = event.draw.light();
            if on {
                event.draw.set_light(0x00F0_00F0);
            }
            event.draw.block(b);
            event.draw.set_light(lit);
        }
        if !blink {
            event.draw.keep();
        }
        return true;
    }
    false
}

/// The light of a signal no server tells of: `indicator_off`.
pub(super) fn draw_dark_light(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) {
    if let Some(b) = partial_state(host, "part_signal_indicator_off", "up") {
        event.draw.block(b);
    }
}

/// The state of partial model `name` facing `facing`.
fn partial_state(host: &dyn ClientHost, name: &str, facing: &str) -> Option<BlockState> {
    let key = states::partial(name)?;
    BlockState::of(
        &host.block_states(),
        key,
        &[crate::platform::StateConstraint::new("facing", facing)],
    )
    .ok()
}

/// Draws what `f` draws under transform `m` (a translation, a rotation and a stretch along the
/// piece's own z, as `segment_parts` builds each piece), in the draw context's own operations.
fn draw_posed(
    draw: &mut dyn BlockEntityDrawContext,
    m: &Mat4,
    f: impl FnOnce(&mut dyn BlockEntityDrawContext),
) {
    let (t, axis, degrees, stretch) = decompose(m);
    draw.push();
    draw.translate(t);
    if degrees != 0.0 {
        draw.rotate_about(axis, degrees, [0.0; 3]);
    }
    draw.scale([1.0, 1.0, stretch]);
    f(draw);
    draw.pop();
}

/// A column-major transform `translate · rotate · scale(1, 1, z)` as its translation, the
/// rotation's axis and angle in degrees (counterclockwise seen from the axis' positive end),
/// and `z`.
fn decompose(m: &Mat4) -> ([f32; 3], [f32; 3], f32, f32) {
    let t = [m[3][0], m[3][1], m[3][2]];
    let len = |c: &[f32; 4]| (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
    let stretch = len(&m[2]);
    let col = |j: usize| {
        let s = if j == 2 {
            stretch.max(1e-9)
        } else {
            len(&m[j]).max(1e-9)
        };
        [m[j][0] / s, m[j][1] / s, m[j][2] / s]
    };
    let c = [col(0), col(1), col(2)];
    // `r(i, j)`: row i, column j.
    let r = |i: usize, j: usize| f64::from(c[j][i]);
    let trace = r(0, 0) + r(1, 1) + r(2, 2);
    let angle = ((trace - 1.0) / 2.0).clamp(-1.0, 1.0).acos();
    if angle < 1e-6 {
        return (t, [0.0, 1.0, 0.0], 0.0, stretch);
    }
    let axis = if std::f64::consts::PI - angle < 1e-4 {
        // Half a turn: the axis from the diagonal, its signs from the largest component.
        let d = [r(0, 0), r(1, 1), r(2, 2)].map(|v| ((v + 1.0) / 2.0).max(0.0).sqrt());
        let k = (0..3).max_by(|&a, &b| d[a].total_cmp(&d[b])).unwrap_or(0);
        let mut a = d;
        for (j, v) in a.iter_mut().enumerate() {
            if j != k && r(k, j) + r(j, k) < 0.0 {
                *v = -*v;
            }
        }
        a
    } else {
        let s = 2.0 * angle.sin();
        [
            (r(2, 1) - r(1, 2)) / s,
            (r(0, 2) - r(2, 0)) / s,
            (r(1, 0) - r(0, 1)) / s,
        ]
    };
    (
        t,
        axis.map(|v| v as f32),
        angle.to_degrees() as f32,
        stretch,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        CONNECTED, Compound, End, TARGET_DIRECTION, TARGET_TRACK, Tag, TrackShape, connected_of,
        connected_to_nbt, curve_cell, curve_cost, data_target, decompose, end_of, end_to_nbt,
        expand_curve_bounds, plan_debit, ramp_neighbour, straight_cost, target_data, within_reach,
    };
    use super::{decode_curve_pick, encode_curve_pick};
    use crate::glue::deployer_clicks::{PLAYER, clear, place, run};
    use crate::glue::trains::test_server::TestServer;
    use crate::glue::world::with_world;
    use crate::platform::{BlockState, LevelHost, prelude::PlayersHost as _};
    use create_engine::network::Place;

    /// The railway's file and the station's column come in either order.
    #[test]
    fn a_station_its_column_lacks_goes_and_takes_its_train_s_station_with_it() {
        use super::validate_loaded;
        use crate::glue::trains::railway_data::tests::straight;
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;
        use create_engine::network::SignalType;
        use create_engine::track::TrackShape;
        const AT: [i32; 3] = [0, 64, 2];
        isolated_assembly(
            "glue::trains::tracks::tests::a_station_its_column_lacks_goes_and_takes_its_train_s_station_with_it",
            || {
                let (mut s, world) = TestServer::with_create(
                    &[
                        ("create:track_station", 0),
                        ("create:track_signal", 0),
                        ("create:track", 0),
                    ],
                    &[],
                );
                with_test_world(world, || {
                    let level = s.level().level;
                    crate::glue::world::note_level(level, 0);
                    straight(0.0);
                    let place = Place { dim: 0, pos: AT };
                    for (stands, file_first) in
                        [(true, true), (true, false), (false, true), (false, false)]
                    {
                        crate::glue::forget_columns();
                        with_world(|w| {
                            w.railway.add_station(place);
                            w.railway.trains[0].train.at_station = Some(place);
                        });
                        let block = if stands {
                            "create:track_station"
                        } else {
                            "minecraft:air"
                        };
                        s.place(AT, block);
                        let has = || {
                            with_world(|w| {
                                let at = w.railway.trains[0].train.at_station;
                                (w.railway.stations.contains_key(&place), at.is_some())
                            })
                        };
                        if file_first {
                            validate_loaded(&mut s.level());
                            assert_eq!(has(), Some((true, true)), "its column is away");
                        }
                        crate::glue::ensure_column_in(&mut s.level(), [0, 0]);
                        if !file_first {
                            with_world(|w| {
                                w.railway.add_station(place);
                                w.railway.trains[0].train.at_station = Some(place);
                            });
                            validate_loaded(&mut s.level());
                        }
                        assert_eq!(has(), Some((stands, stands)), "{stands} {file_first}");
                    }
                    // Another block stands there now: it stays, with what it points at.
                    for (block, signal) in [("create:track_signal", true), ("create:track", false)]
                    {
                        s.place(AT, block);
                        with_world(|w| {
                            w.railway.set_track(place, TrackShape::Xo);
                            w.railway.add_station(place);
                            w.railway.add_signal(place, SignalType::Entry, false);
                            w.railway.add_observer(place, false);
                        });
                        validate_loaded(&mut s.level());
                        let left = with_world(|w| {
                            let r = &w.railway;
                            assert!(r.tracks.contains_key(&place));
                            (
                                r.stations.contains_key(&place),
                                r.signals.contains_key(&place),
                                r.observers.contains_key(&place),
                            )
                        });
                        assert_eq!(left, Some((false, signal, false)), "{block}");
                    }
                });
            },
        );
    }

    #[test]
    fn a_curve_s_particles_are_bounded() {
        use super::{MOST_POINTS, decode_curve_particles};
        let message = |track: Vec<f64>, girders: Vec<f64>| {
            let mut w = crate::platform::wire::Writer::new();
            w.put(&[1i32, 64, 1]);
            w.put(&track);
            w.put(&girders);
            w.into_bytes()
        };
        let most = vec![0.5; 3 * MOST_POINTS];
        let (_, track, girders) =
            decode_curve_particles(&message(most.clone(), most.clone())).unwrap();
        assert_eq!((track.len(), girders.len()), (MOST_POINTS, MOST_POINTS));
        let more = vec![0.5; 3 * MOST_POINTS + 3];
        assert_eq!(decode_curve_particles(&message(more.clone(), vec![])), None);
        assert_eq!(decode_curve_particles(&message(vec![], more)), None);
        assert_eq!(
            decode_curve_particles(&message(vec![f64::NAN; 3], vec![])),
            None
        );
    }

    #[test]
    fn paving_costs_what_creates_track_paver_charges() {
        // A straight run lays the paver's own block: a slab paver's is the double slab.
        assert_eq!(straight_cost(false), 1);
        assert_eq!(straight_cost(true), 2);
        // A curve's column costs two unless it is a half slab, a full block of a paver that is
        // no slab included, as `paveCurve` charges.
        assert_eq!(curve_cost(curve_cell([0, 0], 64.0, false).unwrap().slab), 2);
        assert_eq!(
            curve_cost(curve_cell([0, 0], 64.75, false).unwrap().slab),
            2
        );
        assert_eq!(curve_cost(curve_cell([0, 0], 64.25, true).unwrap().slab), 2);
        assert_eq!(curve_cost(curve_cell([0, 0], 64.5, true).unwrap().slab), 1);
    }

    #[test]
    fn the_off_hand_paves_with_no_block_that_has_a_block_entity() {
        const CASING: &str = "create:andesite_casing";
        const SHAFT: &str = "create:shaft";
        run(
            "glue::trains::tracks::tests::the_off_hand_paves_with_no_block_that_has_a_block_entity",
            &[(CASING, 0), (crate::glue::trains::test_server::SHAFT_X, 0)],
            &[CASING, SHAFT],
            |s| {
                s.act(PLAYER, None);
                for (id, state, paves) in [
                    (CASING, CASING, true),
                    (SHAFT, crate::glue::trains::test_server::SHAFT_X, false),
                ] {
                    let stack = s.stack(id, 1);
                    s.block_items.push((s.state(state).block(), stack.item()));
                    let slots = &mut s.fake.players.get_mut(PLAYER).unwrap().slots;
                    slots.insert(-106, stack);
                    let player = s.player(PLAYER).unwrap();
                    let level = s.level().level;
                    assert_eq!(
                        super::paver(&*s, level, player, [0, 64, 0]).is_some(),
                        paves,
                        "{id}"
                    );
                }
            },
        );
    }

    #[test]
    fn a_curve_column_pavers_slab_sits_on_the_block_above() {
        let low = curve_cell([3, -4], 64.25, true).unwrap();
        assert_eq!(
            (low.target, low.slab, low.below),
            ([3, 64, -4], false, Some([3, 63, -4]))
        );
        let high = curve_cell([3, -4], 64.5, true).unwrap();
        assert_eq!(
            (high.target, high.slab, high.below),
            ([3, 65, -4], true, Some([3, 64, -4]))
        );
        let full = curve_cell([3, -4], 64.5, false).unwrap();
        assert_eq!((full.target, full.slab), ([3, 64, -4], false));
    }

    #[test]
    fn a_curve_column_at_the_edge_of_the_range_leaves_no_cell_instead_of_wrapping() {
        let top = f64::from(i32::MAX);
        // The half slab above the highest block, and a height past the range.
        assert!(curve_cell([0, 0], top + 0.5, true).is_none());
        assert!(curve_cell([0, 0], 3.0e9, true).is_none());
        // A full block there fits; the block below the lowest has no place.
        assert_eq!(
            curve_cell([0, 0], top + 0.5, false).unwrap().target,
            [0, i32::MAX, 0]
        );
        let bottom = curve_cell([0, 0], f64::from(i32::MIN), true).unwrap();
        assert_eq!((bottom.target, bottom.below), ([0, i32::MIN, 0], None));
        let lifted = curve_cell([0, 0], f64::from(i32::MIN) + 0.5, true).unwrap();
        assert_eq!(
            (lifted.target, lifted.below),
            ([0, i32::MIN + 1, 0], Some([0, i32::MIN, 0]))
        );
    }

    /// A callback's level holding one kind of block, which Sunrise calls sturdy on every side,
    /// as it does any block declared from a full vanilla one.
    struct FakeLevel {
        name: &'static str,
        collision: &'static [[f64; 6]],
        at: Vec<[i32; 3]>,
        state: BlockState,
    }

    impl LevelHost for FakeLevel {
        fn block_entity_data(&self, _: crate::platform::BlockEntityRef) -> Option<Compound> {
            None
        }

        fn block_state(&self, pos: [i32; 3]) -> Option<BlockState> {
            self.at.contains(&pos).then_some(self.state)
        }

        fn state_block(&self, _: BlockState) -> Option<&str> {
            Some(self.name)
        }

        fn block_face_sturdy(
            &self,
            pos: [i32; 3],
            _: crate::platform::BlockFace,
            _: crate::platform::SupportType,
        ) -> Option<bool> {
            Some(self.at.contains(&pos))
        }

        fn collision_shape(&self, _: [i32; 3]) -> Option<crate::platform::VoxelShape> {
            crate::platform::VoxelShape::try_from_boxes(self.collision).ok()
        }
    }

    #[test]
    fn a_track_ramps_up_to_a_full_block_and_lies_flat_beside_a_track() {
        const CUBE: &[[f64; 6]] = &[[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]];
        let blocks: [(&str, &[[f64; 6]], bool); 6] = [
            ("minecraft:stone", CUBE, true),
            // Vanilla's own answer stands, whatever the collision (`SoulSandBlock`).
            (
                "minecraft:soul_sand",
                &[[0.0, 0.0, 0.0, 1.0, 0.875, 1.0]],
                true,
            ),
            ("create:brass_casing", CUBE, true),
            ("create:track", &[[0.0, 0.0, 0.0, 1.0, 0.125, 1.0]], false),
            ("create:track", &[], false),
            ("create:depot", &[[0.0, 0.0, 0.0, 1.0, 0.8125, 1.0]], false),
        ];
        let state = LevelHost::block_state(&crate::platform::testing::FakeHost::new(), [0; 3]);
        let north = [0.0, 0.0, -1.0];
        let east = [1.0, 0.0, 0.0];
        for (look, beside, flat, ramp) in [
            (north, [0, 64, -1], TrackShape::Zo, TrackShape::An),
            (north, [0, 64, 1], TrackShape::Zo, TrackShape::As),
            (east, [1, 64, 0], TrackShape::Xo, TrackShape::Ae),
            (east, [-1, 64, 0], TrackShape::Xo, TrackShape::Aw),
        ] {
            for (name, collision, full) in blocks {
                let mut level = FakeLevel {
                    name,
                    collision,
                    at: vec![beside],
                    state: state.unwrap(),
                };
                let shape = |level: &FakeLevel| super::shape_in(level, look, [0, 64, 0]);
                let expected = if full { ramp } else { flat };
                assert_eq!(shape(&level), expected, "{name} at {beside:?}");
                level.at.push([beside[0], 65, beside[2]]);
                assert_eq!(shape(&level), flat, "{name} under {name}");
            }
        }
    }

    #[test]
    fn a_ramp_neighbour_is_one_axis_step_and_none_past_the_range() {
        let x = [1.0, 0.0, 0.0];
        assert_eq!(ramp_neighbour([5, 64, 7], x, false), Some([6, 64, 7]));
        assert_eq!(ramp_neighbour([5, 64, 7], x, true), Some([4, 64, 7]));
        assert_eq!(
            ramp_neighbour([i32::MAX - 1, 0, 0], x, false),
            Some([i32::MAX, 0, 0])
        );
        assert_eq!(ramp_neighbour([i32::MAX, 0, 0], x, false), None);
        assert_eq!(ramp_neighbour([i32::MIN, 0, 0], x, true), None);
        assert_eq!(
            ramp_neighbour([i32::MIN, 0, 0], x, false),
            Some([i32::MIN + 1, 0, 0])
        );
        let z = [0.0, 0.0, -1.0];
        assert_eq!(ramp_neighbour([0, 0, i32::MIN], z, false), None);
        assert_eq!(ramp_neighbour([0, 0, i32::MAX], z, true), None);
    }

    #[test]
    fn a_payment_takes_from_stacks_in_order_and_is_none_when_they_hold_too_few() {
        assert_eq!(plan_debit(&[4, 4, 4], 6), Some(vec![(0, 4), (1, 2)]));
        assert_eq!(plan_debit(&[0, 5, 1], 5), Some(vec![(1, 5)]));
        assert_eq!(plan_debit(&[3, 3], 6), Some(vec![(0, 3), (1, 3)]));
        assert_eq!(plan_debit(&[3, 3], 7), None);
        assert_eq!(plan_debit(&[], 1), None);
        // Nothing to pay takes nothing.
        assert_eq!(plan_debit(&[3], 0), Some(Vec::new()));
        assert_eq!(plan_debit(&[], 0), Some(Vec::new()));
    }

    #[test]
    fn a_pick_kept_on_the_stack_reads_back_as_it_was_written() {
        let end = End::select([1, 64, -2], TrackShape::Xo, [1.0, 0.0, 0.3]);
        assert_eq!(end_of(&end_to_nbt(&end)), Some(end));
        // A marker without the whole pick (the earlier block position alone) is no pick.
        let mut old = Compound::new();
        old.insert("pos".into(), Tag::IntArray(vec![1, 64, -2]));
        assert_eq!(end_of(&old), None);
    }

    #[test]
    fn a_track_keeps_the_tracks_it_is_connected_to() {
        // The other end of each of its curves, whichever end draws it.
        let connected = [[0, 64, 0], [8, 64, 8]];
        let data = Compound::from([(CONNECTED.into(), connected_to_nbt(&connected))]);
        assert_eq!(connected_of(&data), connected);
        assert!(connected_of(&Compound::new()).is_empty());
        // What an update tag carries for a key the block entity does not hold.
        let absent = Compound::from([(CONNECTED.into(), crate::glue::kinetics::absent())]);
        assert!(connected_of(&absent).is_empty());
    }

    #[test]
    fn saved_signal_target_rejects_overflow_and_decodes_valid_offsets() {
        for (pos, offset) in [(1, i32::MAX), (-1, i32::MIN)] {
            let data = Compound::from([(TARGET_TRACK.into(), Tag::IntArray(vec![offset, 0, 0]))]);
            assert!(data_target([pos, 0, 0], &data).is_none());
        }

        let data = Compound::from([
            (TARGET_TRACK.into(), Tag::IntArray(vec![1, -2, 3])),
            (TARGET_DIRECTION.into(), Tag::Byte(1)),
        ]);
        let target = data_target([4, 5, 6], &data).unwrap();
        assert_eq!(target.track, [5, 3, 9]);
        assert!(target.front);
    }

    #[test]
    fn a_curve_pick_is_kept_from_the_block_and_read_back() {
        let target = create_engine::network::Target {
            track: [10, 64, -3],
            front: true,
            bezier: Some(create_engine::network::Bezier {
                key: [18, 64, 5],
                segment: 7,
            }),
        };
        let pos = [12, 65, -1];
        let data = target_data(pos, &target).unwrap();
        // `Bezier.Key` and `TargetTrack` from the block, as `TrackTargetingBehaviour.write`.
        let Some(Tag::Compound(b)) = data.get(&super::BEZIER.into()) else {
            panic!("no Bezier");
        };
        assert_eq!(b.get(&"Key".into()), Some(&Tag::IntArray(vec![6, -1, 6])));
        assert_eq!(b.get(&"Segment".into()), Some(&Tag::Int(7)));
        assert_eq!(data_target(pos, &data), Some(target));
    }

    #[test]
    fn a_curve_pick_message_is_read_whole_or_not_at_all() {
        let bytes = encode_curve_pick([1, 2, 3], [4, 5, 6], true, 9, 2);
        assert_eq!(
            decode_curve_pick(&bytes),
            Some(([1, 2, 3], [4, 5, 6], true, 9, 2))
        );
        assert_eq!(decode_curve_pick(&bytes[..bytes.len() - 1]), None);
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(decode_curve_pick(&longer), None);
    }

    #[test]
    fn reach_is_strictly_less_than_sixteen_blocks_or_a_curve_length_more() {
        let straight = |track| create_engine::network::Target {
            track,
            front: false,
            bezier: None,
        };
        assert!(!within_reach(&straight([i32::MAX; 3]), [i32::MIN; 3], 32));
        for track in [[16, 0, 0], [10, 10, 8]] {
            assert!(!within_reach(&straight(track), [0; 3], 32));
        }
        for track in [[15, 0, 0], [9, 9, 9]] {
            assert!(within_reach(&straight(track), [0; 3], 32));
        }
        // A curve point reaches `maxTrackPlacementLength + 16`.
        let reach = 32 + 16;
        let curve = |track| create_engine::network::Target {
            bezier: Some(create_engine::network::Bezier {
                key: [0; 3],
                segment: 0,
            }),
            ..straight(track)
        };
        assert!(within_reach(&curve([reach - 1, 0, 0]), [0; 3], 32));
        assert!(!within_reach(&curve([reach, 0, 0]), [0; 3], 32));
    }

    #[test]
    fn a_files_pick_is_one_a_player_could_have_made() {
        let print = |key: [i32; 3], segment, way: f64| {
            let target = create_engine::network::Target {
                track: [3, 0, 0],
                front: true,
                bezier: Some(create_engine::network::Bezier { key, segment }),
            };
            let way = [way, 0.0, 0.0].map(|v| Tag::Double(v.to_bits()));
            let mut data = target_data([0; 3], &target).unwrap();
            data.insert(super::PREV_AXIS.into(), Tag::List(way.to_vec()));
            let mut trimmed = data.clone();
            super::trim_pick(&mut trimmed);
            super::print_pick(&mut data, Default::default());
            let has = |c: &Compound, key: &str| c.contains_key(&key.into());
            assert_eq!(has(&trimmed, TARGET_TRACK), has(&data, TARGET_TRACK));
            assert_eq!(
                has(&trimmed, super::PREV_AXIS),
                has(&data, super::ROTATED_AXIS)
            );
            (has(&data, TARGET_TRACK), has(&data, super::ROTATED_AXIS))
        };
        assert_eq!(print([131, 4, 60], 250, -1.0), (true, true));
        assert_eq!(print([i32::MAX, 0, 0], 3, 1.0), (false, false));
        assert_eq!(print([0, i32::MIN, 0], 3, 1.0), (false, false));
        for segment in [i32::MIN, -1, i32::MAX] {
            assert_eq!(print([20, 0, 20], segment, 1.0), (false, false));
        }
        assert_eq!(print([20, 0, 20], 3, 1e308), (true, false));
    }

    #[test]
    fn curve_bounds_expand_around_both_endpoints_without_wrapping() {
        let origin = [i32::MIN, 0, i32::MAX];
        let mut bounds = [0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        expand_curve_bounds(&mut bounds, origin, [origin, [i32::MAX, 0, i32::MIN]]);
        let span = u32::MAX as f32;
        assert_eq!(bounds, [-1.0, -1.0, -span, span, 2.0, 2.0]);

        let mut bounds = [0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        expand_curve_bounds(&mut bounds, [5, 7, 9], [[3, 9, 13], [8, 4, 8]]);
        assert_eq!(bounds, [-3.0, -4.0, -2.0, 5.0, 4.0, 6.0]);
    }

    /// Applies a decomposed pose to `v`: scale z, rotate (Rodrigues), translate.
    fn apply(t: [f32; 3], axis: [f32; 3], degrees: f32, z: f32, v: [f32; 3]) -> [f32; 3] {
        let v = [v[0], v[1], v[2] * z];
        let (s, c) = degrees.to_radians().sin_cos();
        let k = axis;
        let dot = k[0] * v[0] + k[1] * v[1] + k[2] * v[2];
        let cross = [
            k[1] * v[2] - k[2] * v[1],
            k[2] * v[0] - k[0] * v[2],
            k[0] * v[1] - k[1] * v[0],
        ];
        std::array::from_fn(|i| v[i] * c + cross[i] * s + k[i] * dot * (1.0 - c) + t[i])
    }

    #[test]
    fn a_turned_stretched_piece_comes_apart_and_back() {
        // Turned 90° about up (x goes to -z), stretched 3 along z, moved by (1, 2, 3).
        let m = [
            [0.0, 0.0, -1.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [3.0, 0.0, 0.0, 0.0],
            [1.0, 2.0, 3.0, 1.0],
        ];
        let (t, axis, degrees, z) = decompose(&m);
        for v in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
            let want: [f32; 3] =
                std::array::from_fn(|i| m[0][i] * v[0] + m[1][i] * v[1] + m[2][i] * v[2] + m[3][i]);
            let got = apply(t, axis, degrees, z, v);
            for i in 0..3 {
                assert!((want[i] - got[i]).abs() < 1e-4, "{want:?} {got:?}");
            }
        }
    }

    const TRACK: &str = "create:track";
    /// The states the test server does not have already.
    const TRACKS: &[(&str, u16)] = &[
        ("create:track[shape=cr_o,turn=false,waterlogged=false]", 12),
        ("create:track[shape=pd,turn=false,waterlogged=false]", 13),
        (
            "create:track[shape=cr_pdx,turn=false,waterlogged=false]",
            14,
        ),
        ("create:track[shape=xo,turn=false,waterlogged=true]", 15),
    ];

    fn track(shape: &str, turn: bool) -> String {
        format!("create:track[shape={shape},turn={turn},waterlogged=false]")
    }

    /// Track laid with the item from the track at `from` to one of `shape` at `to`, looking
    /// along `look`: the tracks asked for (`requiredTracks`) and the tracks paid.
    fn lay(
        s: &mut TestServer,
        (from, from_shape): ([i32; 3], TrackShape),
        (to, to_state): ([i32; 3], &str),
        look: [f64; 3],
    ) -> (i32, u32) {
        let held = s.stack(TRACK, 64);
        s.act(PLAYER, Some(&held));
        let (state, player) = (s.state(to_state), s.player(PLAYER).unwrap());
        let mut lv = s.level();
        let second = super::Second {
            pos: to,
            state,
            look,
            player,
            item: held.item(),
            material: create_engine::track::STOCK_MATERIAL.to_owned(),
            extended: false,
            preview: false,
            joined: &|_, _| false,
            tilted: false,
        };
        let from = End::select(from, from_shape, look);
        let asked = super::join(&*lv.host, lv.level, from, &second, 32).unwrap();
        assert_eq!(super::lay_track(&mut lv, from, &second), Ok(None));
        (asked.tracks, 64 - s.carried(PLAYER)[0].1)
    }

    /// `getBlockPathType` and `isPathfindable` (`create_engine::mob_paths`).
    #[test]
    fn mobs_keep_off_tracks_and_look_for_no_way_through_a_basin() {
        run(
            "glue::trains::tracks::tests::mobs_keep_off_tracks_and_look_for_no_way_through_a_basin",
            TRACKS,
            &[],
            |_| {
                let parts = crate::glue::trains::test_server::block_parts();
                let has = |part: &str, block: &str| {
                    let end = format!("to block {block}");
                    (parts.iter()).any(|p| p.contains(part) && p.ends_with(&end))
                };
                for block in ["create:track", "create:belt", "create:red_seat"] {
                    assert!(has("MobsWay", block), "{block}");
                }
                assert!(has("NoWayThrough", "create:basin"));
                assert!(!has("NoWayThrough", "create:andesite_casing"));
            },
        );
    }

    /// `TrackBlockItem.useOn`'s sounds: the first track picked, a join refused, the track laid.
    #[test]
    fn a_track_picked_refused_and_laid_is_heard() {
        run(
            "glue::trains::tracks::tests::a_track_picked_refused_and_laid_is_heard",
            TRACKS,
            &[TRACK],
            |s| {
                let (first, second) = ([10, 64, 0], [16, 64, 0]);
                place(s, first, &track("xo", false));
                place(s, second, &track("xo", false));
                place(s, [12, 64, 0], &track("zo", false));
                let player = s.player(PLAYER).unwrap();
                let stack = s.stack(TRACK, 64);
                s.act(PLAYER, Some(&stack));
                let click = |s: &mut TestServer, pos: [i32; 3]| {
                    let hand = crate::platform::Hand::Main;
                    let stack = crate::glue::items::held(&*s, player, hand).unwrap();
                    s.sounds.clear();
                    s.sounds_volume.clear();
                    let up = [0, 1, 0];
                    assert!(super::use_track(&mut s.level(), player, pos, up, &stack));
                    let heard = s.sounds.iter().map(|n| format!("{n:?}"));
                    (heard.collect::<Vec<_>>(), s.sounds_volume.clone())
                };
                let (heard, volume) = click(s, first);
                assert!(heard[0].contains("item_frame.add_item"), "{heard:?}");
                assert_eq!((heard.len(), volume[0]), (1, (0.75, 1.0)));
                let (heard, volume) = click(s, [12, 64, 0]);
                assert!(heard[0].contains("create:deny"), "{heard:?}");
                assert_eq!(volume[0].0, 1.0, "{volume:?}");
                let event = |n: &str| {
                    crate::platform::SoundEventKey::parse(&format!("minecraft:block.metal.{n}"))
                        .unwrap()
                };
                s.block_sound = Some(crate::platform::BlockSoundType {
                    identity: crate::platform::BlockSoundTypeIdentity::Other,
                    volume: 1.0,
                    pitch: 1.0,
                    break_sound: event("break"),
                    step: event("step"),
                    place: event("place"),
                    hit: event("hit"),
                    fall: event("fall"),
                });
                let (heard, volume) = click(s, second);
                assert_eq!(heard.len(), 1, "{heard:?}");
                assert!(heard[0].contains("place"), "{heard:?}");
                assert_eq!(volume[0], (1.0, 0.8));
            },
        );
    }

    /// `TrackBlockEntity.removeInboundConnections`: a curve goes with its track as it does broken
    /// by hand, its particles along it.
    #[test]
    fn a_curve_shows_its_particles_as_its_track_is_taken_up() {
        run(
            "glue::trains::tracks::tests::a_curve_shows_its_particles_as_its_track_is_taken_up",
            TRACKS,
            &[TRACK],
            |s| {
                let (from, to) = ([10, 64, 0], [38, 64, 5]);
                place(s, from, &track("xo", false));
                place(s, to, &track("xo", false));
                let east = [1.0, 0.0, 0.0];
                lay(s, (from, TrackShape::Xo), (to, &track("xo", false)), east);
                let end = with_world(|w| w.dims[0].track_curves.at.keys().next().copied());
                let end = end.flatten().unwrap();
                s.sent.clear();
                s.online = vec![PLAYER];
                s.standing = vec![(PLAYER, [24.0, 65.0, 2.0])];
                with_world(|w| w.dims[0].track_curves.remove_at(end));
                super::drop_curves(&mut s.level());
                let sent = s.sent.iter().filter(|m| m.1 == super::CURVE_PARTICLES);
                assert_eq!(sent.count(), 1);
            },
        );
    }

    fn shape_at(s: &TestServer, pos: [i32; 3]) -> Option<TrackShape> {
        let place = Place { dim: 0, pos };
        let known = with_world(|w| w.railway.tracks.get(&place).copied()).unwrap();
        let state = s.blocks.get(&pos).and_then(|b| super::shape_of(s, *b));
        assert_eq!(known, state, "the railway knows the track at {pos:?}");
        known
    }

    #[test]
    fn nothing_joins_onto_a_track_tilted_between_two_slopes() {
        run(
            "glue::trains::tracks::tests::nothing_joins_onto_a_track_tilted_between_two_slopes",
            TRACKS,
            &[TRACK],
            |s| {
                const MIDDLE: [i32; 3] = [10, 68, 0];
                let slope = |x: i32, [y0, y1]: [i32; 2]| super::Saved {
                    from: [x, y0, 0],
                    to: [x + 10, y1, 0],
                    starts: [
                        [f64::from(x) + 1.0, f64::from(y0), 0.5],
                        [f64::from(x) + 10.0, f64::from(y1), 0.5],
                    ],
                    axes: [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]],
                    normals: [[0.0, 1.0, 0.0]; 2],
                    girder: false,
                    material: create_engine::track::STOCK_MATERIAL.to_owned(),
                };
                place(s, MIDDLE, &track("xo", true));
                let held = s.stack(TRACK, 64);
                s.act(PLAYER, Some(&held));
                let player = s.player(PLAYER).unwrap();
                let mut click = |on_up: bool| {
                    with_world(|w| {
                        let c = &mut w.dims[0].track_curves;
                        c.add(slope(0, [64, 68]));
                        if on_up {
                            c.add(slope(10, [68, 72]));
                        }
                    });
                    s.action_bars.clear();
                    let stack = s.stack(TRACK, 64);
                    let up = [0, 1, 0];
                    assert!(super::use_track(&mut s.level(), player, MIDDLE, up, &stack));
                    let said = s.action_bars.iter().map(|(_, t)| format!("{t:?}"));
                    said.filter(|t| t.contains("create.track.turn_start"))
                        .count()
                };
                assert_eq!([click(false), click(true)], [0, 1]);
            },
        );
    }

    #[test]
    fn a_click_on_a_track_with_sprint_held_lays_the_wide_curve_the_preview_shows() {
        run(
            "glue::trains::tracks::tests::a_click_on_a_track_with_sprint_held_lays_the_wide_curve_the_preview_shows",
            TRACKS,
            &[TRACK],
            |s| {
                use crate::platform::{Hand, HostSide, InteractionResult};
                let player = s.player(PLAYER).unwrap();
                s.me = Some(PLAYER);
                let click = |s: &mut TestServer, pos: [i32; 3], sprint: bool| {
                    s.sprint = sprint;
                    let stack = crate::glue::items::held(s, player, Hand::Main).unwrap();
                    let click = crate::platform::__private::parts_installation::block_click(
                        crate::platform::LogicalSide::Client,
                        crate::platform::LevelDimension::Overworld,
                        pos,
                        crate::platform::BlockHit::new([0.0; 3], [0, 1, 0], false),
                        Hand::Main,
                        Some(&stack),
                        (PLAYER, 0),
                    );
                    let (mut block, mut item) = Default::default();
                    crate::platform::dispatch_right_click_block(
                        HostSide::Client(s),
                        &click,
                        &mut block,
                        &mut item,
                        &mut InteractionResult::Pass,
                        &mut false,
                    );
                    for (channel, data) in std::mem::take(&mut s.asked_to_send) {
                        assert_eq!(channel, super::EXTEND);
                        super::extend_message(s, player, &data);
                    }
                    stack
                };
                let mut paid = Vec::new();
                // Plain, wide, and plain after a click with sprint held that a door took.
                for (n, (door, sprint)) in [(false, false), (false, true), (true, false)]
                    .into_iter()
                    .enumerate()
                {
                    let z = 100 * n as i32;
                    let (a, b) = ([0, 64, z], [20, 64, z + 20]);
                    place(s, a, &track("xo", false));
                    place(s, b, &track("zo", false));
                    let mut held = s.stack(TRACK, 64);
                    let from = End::select(a, TrackShape::Xo, [1.0, 0.0, 0.0]);
                    s.act(PLAYER, Some(&held));
                    super::mark_selection(&mut s.level(), player, Hand::Main, Some(from));
                    if door {
                        click(s, a, true);
                    }
                    held = click(s, b, sprint);
                    let look = player.entity().view_vector(s).unwrap();
                    let second = super::Second {
                        pos: b,
                        state: s.state(&track("zo", false)),
                        look,
                        player,
                        item: held.item(),
                        material: create_engine::track::STOCK_MATERIAL.to_owned(),
                        extended: sprint,
                        preview: true,
                        joined: &|_, _| false,
                        tilted: false,
                    };
                    let level = s.level().level;
                    let shown = super::join(s, level, from, &second, 32).unwrap().tracks;
                    assert!(super::use_track(
                        &mut s.level(),
                        player,
                        b,
                        [0, 1, 0],
                        &held
                    ));
                    let left = s.carried(PLAYER)[0].1;
                    assert_eq!(shown, 64 - left as i32);
                    paid.push(shown);
                }
                assert!(paid[1] < paid[0] && paid[2] == paid[0], "{paid:?}");
            },
        );
    }

    #[test]
    fn a_line_laid_over_another_crosses_it_for_the_tracks_it_adds() {
        run(
            "glue::trains::tracks::tests::a_line_laid_over_another_crosses_it_for_the_tracks_it_adds",
            TRACKS,
            &[TRACK],
            |s| {
                let (xo, zo) = (track("xo", false), track("zo", false));
                for (line, look, over, crossing) in [
                    (0, [0.0, 0.0, 1.0], TrackShape::Zo, "cr_o"),
                    (20, [0.7, 0.0, 0.7], TrackShape::Pd, "cr_pdx"),
                ] {
                    let at = |x, z| [line + x, 64, z];
                    for x in -4..=4 {
                        place(s, at(x, 0), &xo);
                    }
                    let d = over.axes()[0].map(|v| v as i32);
                    let along = |n: i32| at(d[0] * n, d[2] * n);
                    place(s, along(-3), &track(over.name(), false));
                    let paid = lay(
                        s,
                        (along(-3), over),
                        (along(3), &track(over.name(), false)),
                        look,
                    );
                    // Seven blocks long, one of them there already and one the other line's.
                    assert_eq!(paid, (5, 5), "{crossing}");
                    for n in [-3, -2, -1, 1, 2, 3] {
                        assert_eq!(shape_at(s, along(n)), Some(over));
                        assert_eq!(shape_at(s, at(n, 0)), Some(TrackShape::Xo));
                    }
                    assert_eq!(shape_at(s, at(0, 0)), TrackShape::read(crossing));
                }
                // A third line leaves a crossing as it is.
                place(s, [-2, 64, -2], &track("pd", false));
                lay(
                    s,
                    ([-2, 64, -2], TrackShape::Pd),
                    ([2, 64, 2], &track("pd", false)),
                    [0.7, 0.0, 0.7],
                );
                assert_eq!(shape_at(s, [0, 64, 0]), Some(TrackShape::CrO));
                // Broken, the crossing leaves both lines without their middle.
                clear(s, [0, 64, 0]);
                assert_eq!(shape_at(s, [0, 64, 0]), None);
                assert_eq!(shape_at(s, [1, 64, 0]), Some(TrackShape::Xo));
                assert_eq!(shape_at(s, [0, 64, 1]), Some(TrackShape::Zo));
                assert_eq!(s.blocks[&[0, 64, 1]], s.state(&zo));
            },
        );
    }

    #[test]
    fn track_laid_on_from_a_curve_leaves_its_end_a_turn_and_takes_no_water_along() {
        run(
            "glue::trains::tracks::tests::track_laid_on_from_a_curve_leaves_its_end_a_turn_and_takes_no_water_along",
            TRACKS,
            &[TRACK],
            |s| {
                place(s, [0, 64, 0], &track("xo", false));
                lay(
                    s,
                    ([0, 64, 0], TrackShape::Xo),
                    ([8, 64, 8], &track("zo", false)),
                    [0.7, 0.0, 0.7],
                );
                let ends = [[0, 64, 0], [8, 64, 8]];
                let joined =
                    || with_world(|w| w.dims[0].track_curves.connected(ends[0], ends[1])).unwrap();
                assert!(joined());
                let end = s.state(&track("zo", true));
                assert_eq!(s.blocks[&ends[1]], end);
                s.writes.clear();
                let paid = lay(
                    s,
                    (ends[1], TrackShape::Zo),
                    ([8, 64, 12], &track("zo", false)),
                    [0.0, 0.0, 1.0],
                );
                assert_eq!(paid, (4, 4));
                assert!(s.writes.iter().all(|w| w.0 != ends[1] || w.1 == end));
                assert_eq!(s.blocks[&ends[1]], end);
                assert!(joined());

                place(
                    s,
                    [0, 64, 20],
                    "create:track[shape=xo,turn=false,waterlogged=true]",
                );
                lay(
                    s,
                    ([0, 64, 20], TrackShape::Xo),
                    ([3, 64, 20], &track("xo", false)),
                    [1.0, 0.0, 0.0],
                );
                let wet = s.state("create:track[shape=xo,turn=false,waterlogged=true]");
                assert_eq!(s.blocks[&[0, 64, 20]], wet);
                assert_eq!(s.blocks[&[1, 64, 20]], s.state(&track("xo", false)));
            },
        );
    }

    /// `TrackVisual.collectLightSections`: a lamp beside a curve, its light spread.
    #[test]
    fn a_curve_s_track_is_sent_again_after_the_light_near_it_changed() {
        run(
            "glue::trains::tracks::tests::a_curve_s_track_is_sent_again_after_the_light_near_it_changed",
            TRACKS,
            &[TRACK],
            |s| {
                let ends = [[0, 64, 0], [8, 64, 8]];
                place(s, ends[0], &track("xo", false));
                lay(
                    s,
                    (ends[0], TrackShape::Xo),
                    (ends[1], &track("zo", false)),
                    [0.7, 0.0, 0.7],
                );
                for e in ends {
                    s.set_entity_kind(e, crate::glue::kinetics::kind().unwrap());
                }
                let sent = |s: &mut TestServer| {
                    s.data_sent.clear();
                    (0..20).for_each(|_| super::sync(&mut s.level()));
                    let sent = ends.map(|e| s.data_sent.iter().filter(|p| **p == e).count());
                    (sent[0] + sent[1], sent[0].max(sent[1]))
                };
                sent(s);
                assert_eq!(sent(s), (0, 0));
                with_world(|w| w.dims[0].track_curves.lit.insert([0, 4, 0]));
                assert_eq!(super::relit(ends[0]).or(super::relit(ends[1])), None);
                assert_eq!(sent(s), (1, 1), "the one that draws it");
                assert_eq!(super::relit(ends[0]).or(super::relit(ends[1])), Some(1));
            },
        );
    }
}
