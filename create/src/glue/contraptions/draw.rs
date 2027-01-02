//! Moving structures on clients. A structure travels in its anchor's block entity data
//! (`Contraption`), which the game sends to every client that sees the anchor (when its chunk
//! is sent and whenever it changes), and the anchor's block entity draws it: each block's model
//! (`BlockEntityDrawContext::block`) under a pose turning about the bearing's axis (`spin`, kept
//! between frames like the kinetic parts) or moved along its line each frame from the offset
//! and speed it was sent with. Elevators run their own ticks on the client, as Create's do.

use super::super::server::ServerLevel;
use super::super::states;
use super::super::subsystem::Subsystem;
use super::super::world::{level_index, with_world};
use super::actor_draw::{self, Frame, Motion};
use super::actors::POT;
use super::{stand_in, state_text};
use crate::glue::addon_calls::Role;
use crate::platform::{
    BlockEntityDrawContext, BlockEntityOnLoadEvent, BlockEntityPart,
    BlockEntityRenderBoundingBoxEvent, BlockEntityViewDistanceEvent, BlockKey, BlockPart,
    BlockState, ClientHost, Compound, Hand, Host, HostBlockStates, LevelRef, Registrar,
    RegistrationContext, SceneBlockEntity, StateConstraint, Tag, WorldRenderView,
};
use create_engine::Block;
use create_engine::bearing::Turn;
use create_engine::cabin::{self, Mount};
use create_engine::client::{self, Draw, Model};
use create_engine::collider::Pose;
use create_engine::contact::ticks_turned;
use create_engine::elevator::{ColumnKey, Elevator, Seen};
use create_engine::kinetics::{Axis, Dir};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

/// The key in the anchor's block entity data under which its structure is.
pub const KEY: &str = "Contraption";
/// The key in a gantry shaft's data under which the gantries that started on it are, each by its
/// key (`slot_name`) with what an anchor has for one structure (`KEY`, `actor_draw::ACTORS`).
pub const GANTRIES: &str = "Gantries";
/// A rope or elevator pulley's offset at rest, in its block entity's data: a rope pulley's
/// rope length, an elevator's -1 once it came apart (`ElevatorPulleyBlockEntity.disassemble`);
/// none for one never run (0).
pub const PULLEY_REST: &str = "PulleyRest";

const TURN: i32 = 0;
const GLIDE: i32 = 1;
const CLOCK: i32 = 2;
const ELEVATOR: i32 = 3;
const CABIN: i32 = 4;

/// How far from the camera anchors draw their structures, in blocks.
pub(super) const VIEW_DISTANCE: f64 = 256.0;

/// Each structure written gets a new number, so a client knows it changed.
static REVISION: AtomicI32 = AtomicI32::new(1);

/// The drawing of moving structures: its part on the kinetic block entity type, and the
/// client's elevators. After `Kinetics` in `SUBSYSTEMS`, which declares the type.
pub struct Drawing;

impl Subsystem for Drawing {
    fn draw_carried(
        &self,
        host: &dyn ClientHost,
        block: Block,
        event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        if matches!(block, Block::Sticker | Block::GantryCarriage) {
            actor_draw::PlacedActors.submit(host, event);
        }
        false
    }

    fn synced_keys(&self) -> &'static [&'static str] {
        &[
            KEY,
            GANTRIES,
            PULLEY_REST,
            super::LAST_EXCEPTION,
            actor_draw::ACTORS,
            actor_draw::PSI,
            actor_draw::CONTROLS_OFF,
            super::lifts::FLOORS,
        ]
    }

    fn draws_itself(&self, _block: Block, part: &Draw) -> bool {
        matches!(part.model, Model::BearingTop(_) | Model::BearingTopMetal(_))
            || matches!(part.model, Model::RopeCoil(_) | Model::ElevatorCoil(_))
    }

    fn standalone_models(&self, models: &mut Vec<String>) {
        crate::glue::scrolled::standalone_models(models);
    }

    fn models_baked(&self, host: &mut dyn ClientHost) {
        crate::glue::scrolled::models_baked(&*host);
    }

    fn animated(
        &self,
        block: Block,
        pos: [i32; 3],
        entity: crate::platform::BlockEntityDataView<'_>,
    ) -> bool {
        structures(pos, entity.nbt()).any(|(key, told, c)| {
            redraws_each_frame(c) || carries_movement(key, c) || actor_draw::view(told).is_some()
        }) || actor_draw::animated(block, pos, entity)
    }

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        if super::super::kinetics::kind().is_none() {
            crate::create_log!(
                "[create] contraptions: the kinetic block entity type is not registered yet"
            );
            return;
        }
        super::super::kinetics::on_kind(r, |r, kind| {
            if let Err(e) = r.block_entity_part(kind, StructurePart) {
                crate::create_log!("[create] the contraption drawing part was refused: {e:?}");
            }
            if let Err(e) = r.block_entity_part(kind, actor_draw::PlacedActors) {
                crate::create_log!("[create] the actors' drawing part was refused: {e:?}");
            }
        });
    }

    fn world_closed(&self) {
        LOADED.with_borrow_mut(Vec::clear);
        actor_draw::forget();
        stand_in::forget();
    }

    /// Anchors that came back with a structure in their data that is not running (one that
    /// stopped after its column was last written): they draw nothing.
    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        let dim = lv.dim;
        let loaded: Vec<[i32; 3]> = LOADED.with_borrow_mut(|l| {
            if l.is_empty() {
                return Vec::new();
            }
            let mine = l.iter().filter(|e| e.0 == dim).map(|e| e.1).collect();
            l.retain(|e| e.0 != dim);
            mine
        });
        for pos in loaded {
            let data = lv
                .host
                .block_entity(lv.level, pos)
                .and_then(|e| e.data(&*lv.host));
            for (key, ..) in structures(pos, &data.unwrap_or_default()) {
                if !anchors(dim, pos, key) {
                    hide(lv, Anchor { at: pos, key });
                }
            }
            super::bearings::show_gantries_on(lv, pos);
        }
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        client_tick(host);
    }

    fn client_reset(&self) {
        client_reset();
    }
}

thread_local! {
    /// Anchors loaded with a structure in their data (dimension, position), for the level tick.
    static LOADED: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
}

/// Whether the structure the block at `pos` draws by `key` runs.
fn anchors(dim: usize, pos: [i32; 3], key: [i32; 3]) -> bool {
    with_world(|w| {
        let d = &w.dims[dim];
        if key == pos {
            return d.anchor_moves(pos);
        }
        let mut gantries = d.gantries.iter();
        gantries.any(|g| g.key() == key && g.start_shaft() == pos)
    })
    .unwrap_or(false)
}

/// A moving structure as its clients know it: the block entity that tells of it and draws it,
/// and what it goes by (its key in `actors`, its picture here and a click on it), which is the
/// block's position but for a gantry's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Anchor {
    pub at: [i32; 3],
    pub key: [i32; 3],
}

impl From<[i32; 3]> for Anchor {
    fn from(at: [i32; 3]) -> Anchor {
        Anchor { at, key: at }
    }
}

fn slot_name(key: [i32; 3]) -> String {
    format!("{} {} {}", key[0], key[1], key[2])
}

fn slot_key(name: &str) -> Option<[i32; 3]> {
    let mut v = name.split(' ').map(|n| n.parse().ok());
    let key = [v.next()??, v.next()??, v.next()??];
    v.next().is_none().then_some(key)
}

/// The structures the block entity at `pos` tells of in `data`, each by its key, with the data
/// its own are in and, of that, how it stands (a key taken away reaches clients as absent:
/// `kinetics::synced`).
fn structures(
    pos: [i32; 3],
    data: &Compound,
) -> impl Iterator<Item = ([i32; 3], &Compound, &Compound)> {
    use super::super::kinetics::synced;
    let gantries = match synced(data, GANTRIES) {
        Some(Tag::Compound(all)) => Some(all),
        _ => None,
    };
    let gantries = gantries.into_iter().flatten();
    std::iter::once((pos, data))
        .chain(gantries.filter_map(|(name, told)| {
            let Tag::Compound(told) = told else {
                return None;
            };
            Some((slot_key(&name.to_string_lossy())?, told))
        }))
        .filter_map(|(key, told)| match synced(told, KEY) {
            Some(Tag::Compound(c)) => Some((key, told, c)),
            _ => None,
        })
}

/// Linear motion and limited turns need a new pose every frame: `spin` cannot stop at a limit.
fn redraws_each_frame(c: &Compound) -> bool {
    match int(c, "Kind") {
        Some(GLIDE | ELEVATOR) => true,
        Some(TURN) => get_float(c, "Limit").is_some(),
        _ => false,
    }
}

/// Whether what is `told` of a structure is of one that goes along a line out of its anchor's column:
/// a piston's or a gantry's; or of a cabin, which has none.
pub(super) fn glides(told: &Compound) -> bool {
    match told.get(&KEY.into()) {
        Some(Tag::Compound(c)) => match int(c, "Kind") {
            Some(GLIDE) => !c.contains_key(&"Rope".into()),
            kind => kind == Some(CABIN),
        },
        _ => false,
    }
}

/// Whether something on the structure `key` moved in its last drawing (a door sliding, a blaze),
/// or this is the first drawing of `c`.
fn carries_movement(key: [i32; 3], c: &Compound) -> bool {
    let rev = int(c, "Rev").unwrap_or(0);
    SHOWN.with_borrow(|s| s.get(&key).is_none_or(|x| x.rev != rev || x.animated))
}

/// Whether `data` holds a structure.
pub(super) fn holds_structure(data: &Compound) -> bool {
    structures([0; 3], data).next().is_some()
}

// ---------------------------------------------------------------------------------------------
// Server: writing a structure into its anchor

/// `blocks` (offsets in whole blocks from the anchor) with their states, and what the block
/// entity of each shows (`Contraption.updateTags`: what contraption `key` carries for it, by the
/// same offset). Clients light them where they are drawn.
/// `text` names a state's id as saved: a structure's own numbering, or a carriage's.
pub(crate) fn blocks_tags(
    c: &mut Compound,
    suffix: &str,
    lv: &ServerLevel<'_>,
    key: [i32; 3],
    blocks: &[([i32; 3], u32)],
    text: fn(&dyn Host, u32) -> Option<String>,
) {
    let entities = super::actors::shown_entities(lv, key);
    blocks_tags_of(c, suffix, &*lv.host, entities, blocks, text);
}

/// [`blocks_tags`] for block entity data already taken (`actors::shown_entities_of`).
pub(crate) fn blocks_tags_of(
    c: &mut Compound,
    suffix: &str,
    host: &dyn Host,
    mut entities: HashMap<[i32; 3], Compound>,
    blocks: &[([i32; 3], u32)],
    text: fn(&dyn Host, u32) -> Option<String>,
) {
    if !entities.is_empty() {
        c.insert(
            format!("Entities{suffix}").as_str().into(),
            Tag::List(
                blocks
                    .iter()
                    .map(|(o, _)| Tag::Compound(entities.remove(o).unwrap_or_default()))
                    .collect(),
            ),
        );
    }
    c.insert(
        format!("Blocks{suffix}").as_str().into(),
        Tag::IntArray(blocks.iter().flat_map(|(o, _)| *o).collect()),
    );
    c.insert(
        format!("States{suffix}").as_str().into(),
        Tag::List(
            blocks
                .iter()
                .map(|(_, s)| Tag::String(text(host, *s).unwrap_or_default().as_str().into()))
                .collect(),
        ),
    );
}

fn float(v: f32) -> Tag {
    Tag::Float(v.to_bits())
}

fn axis_index(a: Axis) -> i32 {
    match a {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    }
}

/// `f` changes what `anchor`'s block entity tells of its structure, which is then sent to the
/// clients that see it.
pub(super) fn tell(lv: &mut ServerLevel<'_>, anchor: Anchor, f: impl FnOnce(&mut Compound)) {
    let dim = lv.dim;
    if cabin::is_key(anchor.key) {
        stand_in::tell(dim, anchor.key, None, f);
        return;
    }
    let entity = lv.host.block_entity(lv.level, anchor.at);
    let Some((entity, mut data)) = entity.and_then(|e| Some((e, e.data(&*lv.host)?))) else {
        // Its column isn't loaded: its stand-in may tell of it.
        stand_in::tell(dim, anchor.key, None, f);
        return;
    };
    if anchor.key == anchor.at {
        f(&mut data);
        stand_in::tell(dim, anchor.key, Some(&data), |_| {});
    } else {
        let name = slot_name(anchor.key);
        let mut all = match data.remove(&GANTRIES.into()) {
            Some(Tag::Compound(all)) => all,
            _ => Compound::new(),
        };
        let mut told = match all.remove(&name.as_str().into()) {
            Some(Tag::Compound(told)) => told,
            _ => Compound::new(),
        };
        f(&mut told);
        stand_in::tell(dim, anchor.key, Some(&told), |_| {});
        if !told.is_empty() {
            all.insert(name.as_str().into(), Tag::Compound(told));
        }
        if !all.is_empty() {
            data.insert(GANTRIES.into(), Tag::Compound(all));
        }
    }
    let _ = entity.replace_data(&mut *lv.host, data);
}

/// Puts how its structure stands in what `anchor`'s block entity tells.
fn write(lv: &mut ServerLevel<'_>, anchor: Anchor, mut c: Compound) {
    c.insert(
        "Rev".into(),
        Tag::Int(REVISION.fetch_add(1, Ordering::Relaxed)),
    );
    c.insert("Since".into(), Tag::Long(lv.game_time()));
    tell(lv, anchor, |told| {
        told.insert(KEY.into(), Tag::Compound(c));
    });
}

/// The pulley at `pos` came to rest `offset` blocks out (see `PULLEY_REST`).
pub(super) fn set_pulley_rest(lv: &mut ServerLevel<'_>, pos: [i32; 3], offset: i32) {
    if let Some(entity) = lv.host.block_entity(lv.level, pos) {
        let data = Compound::from([(PULLEY_REST.into(), Tag::Int(offset))]);
        let _ = entity.merge_data(&mut *lv.host, data);
    }
}

/// How far out the pulley whose data is `nbt` rests ([`set_pulley_rest`]).
pub(super) fn resting(nbt: &Compound) -> i32 {
    match super::super::kinetics::synced(nbt, PULLEY_REST) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    }
}

/// `anchor` draws its structure no more (it stopped or came apart).
pub(super) fn hide(lv: &mut ServerLevel<'_>, anchor: impl Into<Anchor>) {
    let anchor = anchor.into();
    stand_in::gone(lv.dim, anchor.key);
    if anchor.key == anchor.at {
        actor_draw::write_key(lv, anchor.at, KEY, None);
    } else {
        tell(lv, anchor, |told| *told = Compound::new());
    }
    actor_draw::hide_actors(lv, anchor);
    stand_in::gone(lv.dim, anchor.key);
}

/// A bearing's structure (offsets from the bearing) turning about its axis through the
/// bearing's middle: from `turn`'s angle now at its speed (`MechanicalBearingBlockEntity.angle`
/// and `getAngularSpeed`).
pub(super) fn show_turn(
    lv: &mut ServerLevel<'_>,
    anchor: [i32; 3],
    blocks: &[([i32; 3], u32)],
    axis: Axis,
    turn: Turn,
) {
    let mut c = Compound::new();
    c.insert("Kind".into(), Tag::Int(TURN));
    blocks_tags(&mut c, "", lv, anchor, blocks, state_text);
    c.insert("Axis".into(), Tag::Int(axis_index(axis)));
    let now = lv.game_time();
    c.insert("Angle".into(), float(turn.angle_at(now)));
    c.insert("Rpm".into(), float(turn.rpm));
    // What is left of a sequenced turn from now.
    if let Some(l) = turn.limit {
        let left = (l - (turn.angle_at(now) - turn.angle).abs()).max(0.0);
        c.insert("Limit".into(), float(left));
    }
    write(lv, anchor.into(), c);
}

/// A structure moving along a line: its blocks (offsets from `origin`, itself from the anchor)
/// at `origin + dir × offset` now, moving `per_tick` blocks a tick, within `clamp`; `rope`: a
/// rope pulley's, with rope down to its magnet.
pub(super) struct Glide<'a> {
    pub origin: [i32; 3],
    pub blocks: &'a [([i32; 3], u32)],
    pub dir: [i32; 3],
    pub offset: f32,
    pub per_tick: f32,
    pub clamp: Option<(f32, f32)>,
    pub rope: bool,
}

pub(super) fn show_glide(lv: &mut ServerLevel<'_>, anchor: impl Into<Anchor>, g: Glide<'_>) {
    let anchor = anchor.into();
    let mut c = Compound::new();
    c.insert("Kind".into(), Tag::Int(GLIDE));
    blocks_tags(&mut c, "", lv, anchor.key, g.blocks, state_text);
    c.insert("Origin".into(), Tag::IntArray(g.origin.to_vec()));
    c.insert("Dir".into(), Tag::IntArray(g.dir.to_vec()));
    c.insert("Offset".into(), float(g.offset));
    c.insert("PerTick".into(), float(g.per_tick));
    if let Some((lo, hi)) = g.clamp {
        c.insert("Min".into(), float(lo));
        c.insert("Max".into(), float(hi));
    }
    if g.rope {
        c.insert("Rope".into(), Tag::Byte(1));
    }
    write(lv, anchor, c);
}

/// What a bearing on another structure holds upright: its blocks, and where its clients find it, by
/// that structure as they draw it (a cart's by its rider).
pub(super) fn show_cabin(lv: &mut ServerLevel<'_>, cabin: &cabin::Cabin, rider: Option<u32>) {
    let mut c = Compound::new();
    c.insert("Kind".into(), Tag::Int(CABIN));
    blocks_tags(&mut c, "", lv, cabin.key, &cabin.blocks, state_text);
    c.insert("Parent".into(), Tag::IntArray(cabin.on.parent.to_vec()));
    c.insert("Hand".into(), Tag::Int(i32::from(cabin.on.hand)));
    c.insert("Front".into(), Tag::IntArray(cabin.on.front.to_vec()));
    c.insert("Facing".into(), Tag::Int(cabin.on.facing.index()));
    if let Some(rider) = rider {
        c.insert("Rider".into(), Tag::Int(rider as i32));
    }
    write(lv, cabin.key.into(), c);
}

/// The cabin `key` is drawn no more.
pub(super) fn cabin_gone(dim: usize, key: [i32; 3]) {
    stand_in::gone(dim, key);
    actor_draw::forget_told(dim, key);
}

/// A clockwork bearing's hands (offsets from the bearing), each turning about its axis from its
/// angle now at its degrees a tick.
pub(super) struct Hands<'a> {
    pub hour: &'a [([i32; 3], u32)],
    pub minute: &'a [([i32; 3], u32)],
    pub axis: Axis,
    pub angles: (f32, f32),
    pub speeds: (f32, f32),
}

pub(super) fn show_clock(lv: &mut ServerLevel<'_>, anchor: [i32; 3], h: Hands<'_>) {
    let mut c = Compound::new();
    c.insert("Kind".into(), Tag::Int(CLOCK));
    blocks_tags(&mut c, "", lv, anchor, h.hour, state_text);
    blocks_tags(&mut c, "2", lv, anchor, h.minute, state_text);
    c.insert("Axis".into(), Tag::Int(axis_index(h.axis)));
    c.insert("Angle".into(), float(h.angles.0));
    c.insert("Angle2".into(), float(h.angles.1));
    c.insert("Speed".into(), float(h.speeds.0));
    c.insert("Speed2".into(), float(h.speeds.1));
    write(lv, anchor.into(), c);
}

/// An elevator: where it is, its speed, the floor it is called to, its anchor, column and
/// blocks. The client runs its ticks on from there.
pub(super) fn show_elevator(
    lv: &mut ServerLevel<'_>,
    anchor: [i32; 3],
    e: &Elevator,
    rpm: f32,
    target: Option<i32>,
) {
    let mut c = Compound::new();
    c.insert("Kind".into(), Tag::Int(ELEVATOR));
    blocks_tags(&mut c, "", lv, anchor, &e.blocks, state_text);
    let (y_hi, y_lo) = crate::glue::f64_to_halves(e.y);
    let nums = vec![
        e.anchor[0],
        e.anchor[1],
        e.anchor[2],
        e.initial,
        e.offset.to_bits() as i32,
        y_hi,
        y_lo,
        e.prev.to_bits() as i32,
        i32::from(e.arrived),
        e.range,
        e.column.x,
        e.column.z,
        e.column.side.index(),
        e.contact_y,
        e.min_contact,
        e.max_contact,
        i32::from(target.is_some()),
        target.unwrap_or(0),
        rpm.to_bits() as i32,
    ];
    c.insert("Nums".into(), Tag::IntArray(nums));
    write(lv, anchor.into(), c);
}

// ---------------------------------------------------------------------------------------------
// Reading it back

fn int(c: &Compound, key: &str) -> Option<i32> {
    match c.get(&key.into()) {
        Some(Tag::Int(v)) => Some(*v),
        _ => None,
    }
}

fn get_float(c: &Compound, key: &str) -> Option<f32> {
    match c.get(&key.into()) {
        Some(Tag::Float(v)) => Some(f32::from_bits(*v)),
        _ => None,
    }
}

fn ints<'a>(c: &'a Compound, key: &str) -> &'a [i32] {
    match c.get(&key.into()) {
        Some(Tag::IntArray(v)) => v,
        _ => &[],
    }
}

fn vec3(v: &[i32]) -> [i32; 3] {
    [0, 1, 2].map(|i| v.get(i).copied().unwrap_or(0))
}

/// A block of a structure as the client draws it: its offset, block and properties.
pub(crate) struct Drawn {
    pub(crate) at: [f32; 3],
    pub(crate) state: crate::platform::BlockState,
    /// What its block entity showed when the structure took it (`Contraption.updateTags`).
    pub(crate) entity: Option<Compound>,
    /// Where the controller of the vault or creative tank it is of was. No addon is told it.
    pub(super) vault: Option<[i32; 3]>,
    /// The Create block and facts of its state.
    pub(crate) create: Option<(create_engine::Block, create_engine::parts::StateInfo)>,
    /// The axis and angle its own model stands at, when its block entity turns all of it.
    own: Option<(Axis, f32)>,
    /// Its other parts at rest: each one's model, axis, angle and block.
    parts: Vec<(Model, Axis, f32, BlockState)>,
    /// Another mod's drawing of it (`register_movement_renderer`), and the block's name.
    render: Option<(super::addon::Renderer, String)>,
    /// Its faces joined to its neighbours' (`joined`), by the resource load they are of.
    pub(super) joined: std::cell::RefCell<Option<(u32, super::joined::Faces)>>,
    /// The brackets on it, a girder, worked out with them.
    pub(super) brackets: std::cell::RefCell<Vec<crate::platform::ModelRef>>,
}

impl Drawn {
    fn new(
        host: &dyn Host,
        at: [f32; 3],
        state: BlockState,
        entity: Option<Compound>,
        create: Option<(Block, create_engine::parts::StateInfo)>,
        props: &[(&str, &str)],
    ) -> Drawn {
        let mut drawn = Drawn {
            at,
            state,
            entity,
            vault: None,
            create,
            own: None,
            parts: Vec::new(),
            render: None,
            joined: std::cell::RefCell::default(),
            brackets: std::cell::RefCell::default(),
        };
        let Some((block, info)) = create else {
            return drawn;
        };
        let whole = whole_model(block);
        // A flywheel's model is its wheel alone (`FlywheelRenderer`).
        let has_parts = !whole || block == Block::Flywheel;
        for d in parts_at_rest(state, at, block, &info) {
            if d.model == Model::Own {
                if (whole || block == Block::LargeCogwheel) && d.phase != 0.0 {
                    drawn.own.get_or_insert((d.axis, d.phase));
                }
            } else if has_parts
                && let Some((key, prop)) = super::super::kinetics::part_model(block, d.model)
                && let Some(part) = match prop {
                    Some(p) => state_of(host, key, &[p]),
                    None => state_of(host, key, props),
                }
            {
                drawn.parts.push((d.model, d.axis, d.phase, part));
            }
        }
        drawn
    }

    /// Whether another mod draws it as it moves.
    pub(crate) fn renders(&self) -> bool {
        self.render.is_some()
    }

    /// Whether it is drawn by its mod alone, though it acts as one of Create's: it keeps its own
    /// renderer, or wants none of a block entity's (`disableBlockEntityRendering`), which
    /// Create's parts are. Where the movement it has from Create draws it in place of its block
    /// entity, Create still does.
    fn own_alone(&self) -> bool {
        match &self.render {
            Some((r, _)) => !r.block_entity || states::keeps_renderer(self.state),
            None => {
                states::keeps_renderer(self.state)
                    && !self
                        .create
                        .is_some_and(|(block, _)| drawn_by_movement(block))
            }
        }
    }

    /// Whether its mod's own block entity renderer draws all of it, as Create's does for the block it
    /// acts as (`RenderShape.ENTITYBLOCK_ANIMATED`): a shaft, a cogwheel.
    fn drawn_whole_by_renderer(&self) -> bool {
        self.create
            .is_some_and(|(block, _)| whole_model(block) || block == Block::LargeCogwheel)
            && self.render.as_ref().is_none_or(|(r, _)| r.block_entity)
            && states::keeps_renderer(self.state)
    }
}

/// The state of `b` and what it carried, when it is a display board Create draws.
pub(crate) fn carried_board(b: &Drawn) -> Option<(BlockState, &Compound)> {
    if b.create.map(|(block, _)| block) != Some(Block::DisplayBoard) || b.own_alone() {
        return None;
    }
    match b.entity.as_ref()?.get(&super::actors::SHOWN_CARRIED.into()) {
        Some(Tag::Compound(c)) => Some((b.state, c)),
        _ => None,
    }
}

/// The block drawn where a carriage's portal cutoff has a seam (`CarriageClientContraption
/// .getRenderedBlocks`: purple stained glass), at `at`; none where the game has no such block.
pub(crate) fn seam_block(host: &dyn Host, at: [f32; 3]) -> Option<Drawn> {
    let state = host.block_state_id("minecraft:purple_stained_glass")?;
    Some(Drawn::new(host, at, state, None, None, &[]))
}

/// The block at `at` of a scene that is no structure, for [`draw_models`].
pub(crate) fn scene_block(host: &dyn Host, at: [i32; 3], state: BlockState) -> Drawn {
    let mut drawn = Drawn::new(host, at.map(|v| v as f32), state, None, None, &[]);
    drawn.create = super::super::client_state(host, state);
    drawn
}

/// Their block models, joined to each other; not what their block entities draw.
pub(crate) fn draw_models(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    blocks: &[Drawn],
) {
    super::joined::prepare(host, blocks);
    for b in blocks {
        let whole = |block| whole_model(block) || block == Block::LargeCogwheel;
        if b.create.is_some_and(|(block, _)| whole(block)) {
            continue;
        }
        draw.push();
        draw.translate(b.at);
        super::joined::draw(draw, b);
        super::joined::draw_brackets(draw, b);
        draw.pop();
    }
}

pub(crate) fn drawn_blocks(host: &dyn Host, c: &Compound, suffix: &str) -> Vec<Drawn> {
    let offsets = ints(c, &format!("Blocks{suffix}"));
    let entities = match c.get(&format!("Entities{suffix}").as_str().into()) {
        Some(Tag::List(l)) => l.as_slice(),
        _ => &[],
    };
    let Some(Tag::List(texts)) = c.get(&format!("States{suffix}").as_str().into()) else {
        return Vec::new();
    };
    offsets
        .as_chunks::<3>()
        .0
        .iter()
        .zip(texts)
        .enumerate()
        .filter_map(|(i, (o, t))| {
            let Tag::String(t) = t else { return None };
            if !create_engine::sane::offset(*o) {
                return None;
            }
            let text = t.to_string_lossy();
            let state = host.block_state_id(&text)?;
            let (name, props) = states::split(&text);
            let create = super::super::client_state(host, state);
            let render = super::addon::entry(name).render;
            let mut entity = match entities.get(i) {
                Some(Tag::Compound(e)) if !e.is_empty() => Some(at_rest(e)),
                // A pot is all its block entity's, which no structure can take yet: a plain one.
                _ if name == POT => Some(Compound::from([("id".into(), Tag::String(POT.into()))])),
                _ => create
                    .is_some_and(|(b, _)| draws_without_data(b))
                    .then(Compound::new),
            };
            let vault = entity
                .as_mut()
                .and_then(|e| e.remove(&super::actors::SHOWN_VAULT.into()));
            if vault.is_some() {
                entity = entity.filter(|e| !e.is_empty());
            }
            let at = o.map(|v| v as f32);
            let mut drawn = Drawn::new(host, at, state, entity, create, &props);
            drawn.render = render.map(|r| (r, name.to_owned()));
            drawn.vault = match vault {
                Some(Tag::IntArray(at)) => at.as_slice().try_into().ok(),
                _ => None,
            };
            Some(drawn)
        })
        .collect()
}

/// A riding block entity's data without the movements that were under way
/// (`Subsystem::passing_keys`).
fn at_rest(data: &Compound) -> Compound {
    let mut data = data.clone();
    for s in super::super::SUBSYSTEMS {
        for k in s.passing_keys() {
            data.remove(&(*k).into());
        }
    }
    data
}

enum Shape {
    Turn {
        blocks: Vec<Drawn>,
        axis: [f32; 3],
        /// The angle at `since`, and the speed from then.
        angle: f32,
        since: f64,
        rpm: f32,
        /// The degrees a sequenced turn may still go from `since`.
        limit: Option<f32>,
    },
    Glide {
        blocks: Vec<Drawn>,
        origin: [f32; 3],
        dir: [f32; 3],
        offset: f32,
        per_tick: f32,
        since: f64,
        clamp: Option<(f32, f32)>,
        rope: bool,
        eased: Eased,
    },
    Clock {
        hour: Vec<Drawn>,
        minute: Vec<Drawn>,
        axis: [f32; 3],
        angles: (f32, f32),
        speeds: (f32, f32),
        since: f64,
    },
    Elevator {
        blocks: Vec<Drawn>,
        seen: Box<Seen>,
        rpm: f32,
        target: Option<i32>,
        /// Its motion as the server told it, and when.
        told: (Vec<i32>, i64),
    },
    Cabin {
        blocks: Vec<Drawn>,
        on: Mount,
        /// The rider of the cart whose structure it is on.
        rider: Option<u32>,
        /// Where it stands at a client tick, and in the next.
        between: Option<(f64, [Pose; 2])>,
    },
}

/// Where a cabin that stands at `between` is `partial` of the way.
fn cabin_between([from, to]: &[Pose; 2], partial: f64) -> Pose {
    let yaw = |p: &Pose| p.turns.iter().map(|(_, degrees)| degrees).sum::<f64>();
    let by = (yaw(to) - yaw(from) + 180.0).rem_euclid(360.0) - 180.0;
    Pose {
        centre: [0, 1, 2].map(|i| from.centre[i] + (to.centre[i] - from.centre[i]) * partial),
        turns: create_engine::actors::one_turn(Axis::Y, yaw(from) + by * partial),
    }
}

/// The axis `v` (a unit axis vector) lies along.
fn axis_enum(v: [f32; 3]) -> Axis {
    if v[0] != 0.0 {
        Axis::X
    } else if v[2] != 0.0 {
        Axis::Z
    } else {
        Axis::Y
    }
}

fn axis_vector(i: i32) -> [f32; 3] {
    match i {
        0 => [1.0, 0.0, 0.0],
        2 => [0.0, 0.0, 1.0],
        _ => [0.0, 1.0, 0.0],
    }
}

fn parse(host: &dyn Host, c: &Compound) -> Option<Shape> {
    let since = told_since(c);
    Some(match int(c, "Kind")? {
        TURN => {
            let (angle, since, rpm, limit) = turn_told(c);
            Shape::Turn {
                blocks: drawn_blocks(host, c, ""),
                axis: axis_vector(int(c, "Axis")?),
                angle,
                since,
                rpm,
                limit,
            }
        }
        GLIDE => Shape::Glide {
            blocks: drawn_blocks(host, c, ""),
            origin: vec3(ints(c, "Origin")).map(|v| v as f32),
            dir: vec3(ints(c, "Dir")).map(|v| v as f32),
            offset: get_float(c, "Offset").unwrap_or(0.0),
            per_tick: get_float(c, "PerTick").unwrap_or(0.0),
            since,
            clamp: get_float(c, "Min").zip(get_float(c, "Max")),
            rope: c.get(&"Rope".into()).is_some(),
            eased: Eased::default(),
        },
        CLOCK => Shape::Clock {
            hour: drawn_blocks(host, c, ""),
            minute: drawn_blocks(host, c, "2"),
            axis: axis_vector(int(c, "Axis")?),
            angles: (get_float(c, "Angle")?, get_float(c, "Angle2")?),
            speeds: (get_float(c, "Speed")?, get_float(c, "Speed2")?),
            since,
        },
        ELEVATOR => {
            let n = ints(c, "Nums");
            let at = |i: usize| n.get(i).copied();
            let f = |i: usize| at(i).map(crate::glue::f32_from_int_bits);
            let y = crate::glue::f64_from_halves(at(5)?, at(6)?);
            let e = Elevator {
                anchor: [at(0)?, at(1)?, at(2)?],
                initial: at(3)?,
                offset: f(4)?,
                y,
                prev: f(7)?,
                arrived: at(8)? != 0,
                range: at(9)?,
                column: ColumnKey {
                    x: at(10)?,
                    z: at(11)?,
                    side: Dir::ALL[at(12)?.clamp(0, 5) as usize],
                },
                contact_y: at(13)?,
                min_contact: at(14)?,
                max_contact: at(15)?,
                blocks: Vec::new(),
                lazy: create_engine::block_entity::SmartBlockEntity::new(
                    create_engine::elevator::LAZY_TICK_RATE,
                ),
            };
            Shape::Elevator {
                blocks: drawn_blocks(host, c, ""),
                rpm: f(18)?,
                target: (at(16)? != 0).then_some(at(17)?),
                seen: Box::new(Seen::told(e, since as i64)),
                told: (n.to_vec(), since as i64),
            }
        }
        CABIN => Shape::Cabin {
            blocks: drawn_blocks(host, c, ""),
            on: Mount {
                parent: vec3(ints(c, "Parent")),
                hand: u8::from(int(c, "Hand")? != 0),
                front: vec3(ints(c, "Front")),
                facing: *Dir::ALL.get(usize::try_from(int(c, "Facing")?).ok()?)?,
            },
            rider: int(c, "Rider").map(|id| id as u32),
            between: None,
        },
        _ => return None,
    })
}

// ---------------------------------------------------------------------------------------------
// Client

/// How a structure's blocks are lit as they are drawn (`ContraptionMatrices.getLight`: the world's
/// light where each block is now).
#[derive(Clone, Copy)]
pub(crate) enum Lighting {
    /// Drawn spinning (`spin`): the level lights each block where it turns to, each frame
    /// (`level_light`). It is at the `WorldPose` now, if that isn't its actors' frame's to say.
    Host(Option<WorldPose>),
    /// Drawn where `WorldPose` puts it this frame: each block reads the light at its cell.
    Sampled(WorldPose),
}

/// Where a structure's blocks are this frame: the anchor, and a transform from block-local to
/// anchor-relative coordinates (relative, so `f32` keeps its precision far from the origin).
#[derive(Clone, Copy)]
pub(crate) struct WorldPose {
    anchor: [i32; 3],
    local: create_engine::math::Mat4,
}

impl WorldPose {
    pub(crate) fn translated(anchor: [i32; 3], shift: [f32; 3]) -> Self {
        use create_engine::math::{Mat4, Vec3};
        Self {
            anchor,
            local: Mat4::from_translation(Vec3::new(shift[0], shift[1], shift[2])),
        }
    }

    fn turned(anchor: [i32; 3], axis: [f32; 3], degrees: f32) -> Self {
        use create_engine::math::{Mat4, Vec3};
        let centre = Vec3::splat(0.5);
        let turn = match axis_enum(axis) {
            Axis::X => Mat4::from_rotation_x(degrees.to_radians()),
            Axis::Y => Mat4::from_rotation_y(degrees.to_radians()),
            Axis::Z => Mat4::from_rotation_z(degrees.to_radians()),
        };
        Self {
            anchor,
            local: Mat4::from_translation(centre) * turn * Mat4::from_translation(-centre),
        }
    }

    /// Where a cabin stands at `pose`.
    fn upright(pose: &Pose) -> Self {
        use create_engine::math::{Mat4, Vec3};
        let anchor = pose.centre.map(|v| v.floor() as i32);
        let yaw: f64 = pose.turns.iter().map(|(_, degrees)| degrees).sum();
        let to = [0, 1, 2].map(|i| (pose.centre[i] - f64::from(anchor[i])) as f32);
        Self {
            anchor,
            local: Mat4::from_translation(to.into())
                * Mat4::from_rotation_y((yaw as f32).to_radians())
                * Mat4::from_translation(-Vec3::splat(0.5)),
        }
    }

    /// The centre of the block at `local` in the world.
    fn centre(self, local: [f32; 3]) -> [f64; 3] {
        use create_engine::math::Vec3;
        let at = self
            .local
            .transform_point3(Vec3::from(local) + Vec3::splat(0.5))
            .to_array();
        [0, 1, 2].map(|i| f64::from(self.anchor[i]) + f64::from(at[i]))
    }

    /// `reverseRotation` of the way from there to `to`.
    fn way_to(self, local: [f32; 3], to: [f64; 3]) -> [f64; 3] {
        let from = self.centre(local);
        let way: [f64; 3] = std::array::from_fn(|i| to[i] - from[i]);
        // Its turn's inverse is its transpose: how far the way goes along each turned axis.
        let turned = |v: [f32; 3]| self.local.transform_point3(v.into()).to_array();
        let corner = turned([0.0; 3]);
        std::array::from_fn(|k| {
            let axis = turned(std::array::from_fn(|i| if i == k { 1.0 } else { 0.0 }));
            (0..3)
                .map(|i| way[i] * f64::from(axis[i] - corner[i]))
                .sum()
        })
    }

    /// The world cell the block at `local` (its corner, in blocks from the anchor) has its
    /// centre in.
    fn cell(self, local: [f32; 3]) -> [i32; 3] {
        use create_engine::math::Vec3;
        let at = self
            .local
            .transform_point3(Vec3::new(local[0], local[1], local[2]) + Vec3::splat(0.5))
            .to_array();
        [0, 1, 2].map(|i| self.anchor[i] + at[i].floor() as i32)
    }

    /// The packed light at the block at `local`'s cell (16 times sky light in bits 0..8, 16 times
    /// block light in bits 8..16, as the draw context takes it), the cell found as
    /// `BlockEntityRenderHelper.getLightPos` does. A cell the client holds no chunk for reads as
    /// the game's light query does there: full sky, no block light.
    pub(crate) fn light(
        self,
        host: &dyn ClientHost,
        level: Option<&LevelRef>,
        local: [f32; 3],
    ) -> u32 {
        let at = self.cell(local);
        let read = |layer, unloaded: i32| {
            let v = level.and_then(|l| l.brightness(host, layer, at));
            v.unwrap_or(unloaded).clamp(0, 15) as u32 * 16
        };
        read(crate::platform::LightLayer::Sky, 15)
            | read(crate::platform::LightLayer::Block, 0) << 8
    }
}

struct Shown {
    /// The block whose block entity draws it.
    at: [i32; 3],
    rev: i32,
    shape: Shape,
    /// Where offset 0 of a gliding structure was last drawn, in the world (for clicks).
    drawn_at: Option<[f64; 3]>,
    /// How much rope or belt was last drawn out to it.
    hung: Option<f32>,
    /// The axis and angle a turning structure with actors or controls was last drawn at (for
    /// clicks).
    turned: Option<(Axis, f32)>,
    /// The phases of the spins a kept turning structure (each hand of a clock) was last drawn
    /// with: each turns to `phase + rate * animation_time`.
    spun: Vec<f64>,
    /// Whether something on it moved in its last drawing.
    animated: bool,
    /// An elevator's column's floors (`namesList`), and the call and floors its controls were
    /// last set to show (`syncControlDisplays`).
    floors: Vec<create_engine::elevator::Floor>,
    synced: Option<(i32, Vec<create_engine::elevator::Floor>)>,
    /// It carries a display board, whose text [`submit_carried_boards`] draws.
    carries_board: bool,
    /// What was last told of its actors.
    view: Option<actor_draw::View>,
    /// The stand-in that draws it while this client doesn't have its anchor.
    stand_in: Option<u32>,
}

thread_local! {
    /// The structures this client draws, by their key (`Anchor`).
    static SHOWN: RefCell<HashMap<[i32; 3], Shown>> = RefCell::new(HashMap::new());
}

fn client_reset() {
    SHOWN.with_borrow_mut(HashMap::clear);
    stand_in::stand(HashMap::new());
    actor_draw::client_reset();
    actor_draw::reset_placed();
}

/// The structure `key` is no longer drawn. Whether it was.
fn forget_shown(key: [i32; 3]) -> bool {
    let Some(gone) = SHOWN.with_borrow_mut(|s| s.remove(&key)) else {
        return false;
    };
    actor_draw::client_forget(key);
    forget_carried(key, shape_blocks(&gone.shape));
    true
}

/// The gantries the shaft at `pos` drew and tells of no more, in its data `told`, go.
fn forget_landed(pos: [i32; 3], told: &Compound) {
    let gone: Vec<[i32; 3]> = SHOWN.with_borrow(|s| {
        s.iter()
            .filter(|(key, x)| x.at == pos && **key != pos)
            .map(|(key, _)| *key)
            .filter(|key| structures(pos, told).all(|(k, ..)| k != *key))
            .collect()
    });
    for key in gone {
        forget_shown(key);
    }
}

/// Whether this client has a structure told of at `at` by its stand-in alone: the stand-in is there
/// and the anchor's column isn't.
fn stands_alone(
    host: &dyn Host,
    level: Option<LevelRef>,
    at: [i32; 3],
    stand_in: Option<u32>,
) -> bool {
    stand_in.is_some() && level.is_some_and(|l| !l.is_loaded(host, at))
}

/// The structures whose anchor is broken, or left with its chunk and has no stand-in here, go
/// (`AbstractContraptionEntity.discard`): nothing draws such an anchor again to tell.
fn forget_gone(host: &dyn Host, level: Option<LevelRef>) {
    let gone: Vec<[i32; 3]> = SHOWN.with_borrow(|s| {
        s.iter()
            .filter(|(_, x)| level.and_then(|l| host.block_entity(l, x.at)).is_none())
            .filter(|(_, x)| !stands_alone(host, level, x.at, x.stand_in))
            .map(|(key, _)| *key)
            .collect()
    });
    for key in gone {
        forget_shown(key);
    }
}

/// Whether the block at `at`, or the structure's `stand_in` without it, tells of the structure `key`
/// on this client.
fn still_holds(
    host: &dyn Host,
    level: Option<LevelRef>,
    (at, stand_in): ([i32; 3], Option<u32>),
    key: [i32; 3],
) -> bool {
    if stands_alone(host, level, at, stand_in) {
        return true;
    }
    level
        .and_then(|l| host.block_entity(l, at))
        .and_then(|be| be.data(host))
        .is_some_and(|nbt| structures(at, &nbt).any(|(k, ..)| k == key))
}

/// Each client tick: elevators run on as the server runs them, and the contraption controls on
/// moving structures run their animations (`ContraptionControlsMovement.tick`): on an elevator
/// the floor they show (`tickFloorSelection`, set to the floor called when the floors or the
/// call change, `syncControlDisplays`) and the indicator toward the floor called.
fn client_tick(host: &mut dyn ClientHost) {
    super::super::trains::turn_carts(host);
    take_stand_ins(host);
    let level = host.level(host.dimension());
    forget_gone(&*host, level);
    let now = level.and_then(|l| l.game_time(&*host)).unwrap_or(0);
    SHOWN.with_borrow_mut(|s| {
        for (pos, shown) in s.iter_mut() {
            if let Shape::Elevator {
                seen, rpm, target, ..
            } = &mut shown.shape
            {
                seen.tick(now, pos[1], *rpm, *target);
            }
            let controls: Vec<[i32; 3]> = shape_blocks(&shown.shape)
                .iter()
                .filter(|b| is_controls(b))
                .map(|b| b.at.map(|v| v.round() as i32))
                .collect();
            if controls.is_empty() {
                continue;
            }
            let Shape::Elevator { seen, target, .. } = &shown.shape else {
                for local in controls {
                    actor_draw::with_controls(*pos, local, |a| a.tick());
                }
                continue;
            };
            let e = &seen.e;
            let current = (seen.y() + f64::from(e.contact_y)).round() as i32;
            let client_target = target.unwrap_or(current);
            let sync = (client_target, shown.floors.clone());
            let resync = shown.synced.as_ref() != Some(&sync);
            let index = create_engine::elevator::floor_index(&shown.floors, client_target);
            let view = actor_draw::ElevatorView {
                floors: &shown.floors,
                target: client_target,
                min_contact: e.min_contact,
                max_contact: e.max_contact,
            };
            for local in controls {
                actor_draw::with_controls(*pos, local, |a| {
                    if resync && let Some(i) = index {
                        a.index = i;
                    }
                    view.select(&mut a.index);
                    a.tick_elevator(client_target, current);
                });
            }
            if resync {
                shown.synced = Some(sync);
            }
        }
    });
    record_away(host);
}

/// The stand-ins this client has without their anchors' columns, and what those tell of their
/// structures.
fn take_stand_ins(host: &mut dyn ClientHost) {
    let here = stand_in::here(host);
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    let now = level.game_time(&*host).unwrap_or(0);
    let mut alone: HashMap<[i32; 3], u32> = HashMap::new();
    for one in here {
        let host = &mut *host;
        let shown = SHOWN.with_borrow(|s| s.get(&one.key).map(|x| (x.at, x.stand_in)));
        let Some(at) = one.at.or(shown.map(|(at, _)| at)) else {
            continue;
        };
        if !level.is_loaded(host, at) {
            if let Some(told) = &one.told
                && let Some(Tag::Compound(c)) = told.get(&KEY.into())
                && take_told(host, one.key, at, c, now)
            {
                SHOWN.with_borrow_mut(|s| {
                    if let Some(x) = s.get_mut(&one.key) {
                        x.view = actor_draw::view(told);
                    }
                });
            }
        } else if shown.is_none_or(|(_, stand_in)| stand_in.is_none()) {
            continue;
        }
        alone.insert(one.key, one.entity.id());
    }
    SHOWN.with_borrow_mut(|s| {
        for (key, x) in s {
            x.stand_in = alone.get(key).copied();
        }
    });
    stand_in::come_into_view(host, alone, |key| standing(key, 0, now, 0.0));
}

/// Where the cabins this client has stand at its tick `now` and in the next.
fn stand_cabins(host: &mut dyn ClientHost, now: i64) {
    let cabins: Vec<([i32; 3], Mount, Option<u32>)> = SHOWN.with_borrow(|s| {
        let all = s.iter().filter_map(|(key, shown)| match &shown.shape {
            Shape::Cabin { on, rider, .. } => Some((*key, *on, *rider)),
            _ => None,
        });
        all.collect()
    });
    for (key, on, rider) in cabins {
        let parents = match rider {
            Some(rider) => super::super::trains::cart_between(host, rider),
            None => standing(on.parent, on.hand, now, 0.0)
                .zip(standing(on.parent, on.hand, now, 1.0))
                .map(|(from, to)| [from, to]),
        };
        let stands = parents.map(|p| (now as f64, p.map(|p| on.pose(&p, rider.is_some()))));
        SHOWN.with_borrow_mut(|s| {
            if let Some(Shape::Cabin { between, .. }) = s.get_mut(&key).map(|x| &mut x.shape) {
                *between = stands;
            }
        });
    }
}

/// Records what the stand-ins draw of their structures this tick.
fn record_away(host: &mut dyn ClientHost) {
    let level = host.level(host.dimension());
    let now = level.and_then(|l| l.game_time(&*host)).unwrap_or(0);
    stand_cabins(host, now);
    let host = &*host;
    // Nothing is drawn before the first frame.
    let Some(seen) = host.camera() else { return };
    let level = host.level(host.dimension());
    let ticks = level.and_then(|l| l.game_time(host)).unwrap_or(0);
    let now = ticks as f64;
    let mut standing = HashMap::new();
    SHOWN.with_borrow_mut(|s| {
        for (key, shown) in s {
            if let (Some(stand_in), Some(cabin)) = (
                shown.stand_in,
                record_cabin(host, *key, shown, (ticks, &seen)),
            ) {
                standing.insert(stand_in, cabin);
                continue;
            }
            let (
                Some(stand_in),
                Shape::Glide {
                    blocks,
                    origin,
                    dir,
                    offset,
                    per_tick,
                    since,
                    clamp,
                    eased,
                    rope: false,
                },
            ) = (shown.stand_in, &shown.shape)
            else {
                continue;
            };
            let pos = shown.at;
            let shift_at = |now: f64| {
                let (free, at) = glide_at(*offset, *per_tick, *since, *clamp, *eased, now);
                ([0, 1, 2].map(|i| origin[i] + dir[i] * at), at == free)
            };
            let world =
                |shift: [f32; 3]| [0, 1, 2].map(|i| f64::from(pos[i]) + f64::from(shift[i]));
            let (shift, moves) = shift_at(now);
            let from = world(shift);
            shown.drawn_at = Some(from);
            let resting = actor_draw::View::default();
            let alive = blocks.iter().any(|b| blaze(b) || b.renders());
            let view = shown.view.as_ref().or(alive.then_some(&resting));
            let step = if moves { *per_tick } else { 0.0 };
            let frame = view.map(|view| Frame {
                anchor: pos,
                key: *key,
                view,
                motion: Motion::Glide {
                    shift,
                    velocity: dir.map(|d| d * step),
                },
                now,
                partial: 0.0,
                camera: Some(seen.position),
                elevator: None,
            });
            let frame_view = WorldRenderView::new(&seen, None, 0.0, ticks, now, false, &[]);
            let mut recorder = super::recorded::Recorder::new(host, 0, ticks, now).seen(frame_view);
            let lighting = Lighting::Sampled(WorldPose::translated(pos, shift));
            draw_blocks(host, &mut recorder, *key, blocks, frame.as_ref(), lighting);
            standing.insert(
                stand_in,
                stand_in::Standing {
                    from,
                    to: world(shift_at(now + 1.0).0),
                    yaw: [0.0; 2],
                    blocks: recorder.finish(),
                },
            );
        }
    });
    stand_in::stand(standing);
}

/// What the stand-in of the structure `key` draws this tick, if it is a cabin.
fn record_cabin(
    host: &dyn ClientHost,
    key: [i32; 3],
    shown: &Shown,
    (ticks, seen): (i64, &crate::platform::Camera),
) -> Option<stand_in::Standing> {
    let Shape::Cabin {
        blocks,
        between: Some((_, [from, to])),
        ..
    } = &shown.shape
    else {
        return None;
    };
    let now = ticks as f64;
    let resting = actor_draw::View::default();
    let alive = blocks.iter().any(|b| blaze(b) || b.renders());
    let view = shown.view.as_ref().or(alive.then_some(&resting));
    let frame = view.map(|view| Frame {
        anchor: [0; 3],
        key,
        view,
        motion: Motion::Cart {
            pose: *from,
            last: cabin_between(&[*from, *to], -1.0),
        },
        now,
        partial: 0.0,
        camera: Some(seen.position),
        elevator: None,
    });
    let frame_view = WorldRenderView::new(seen, None, 0.0, ticks, now, false, &[]);
    let mut recorder = super::recorded::Recorder::new(host, 0, ticks, now).seen(frame_view);
    let lighting = Lighting::Sampled(WorldPose::upright(from));
    draw_blocks(host, &mut recorder, key, blocks, frame.as_ref(), lighting);
    let yaw = |p: &Pose| p.turns.iter().map(|(_, degrees)| degrees).sum::<f64>();
    let end = cabin_between(&[*from, *to], 1.0);
    Some(stand_in::Standing {
        from: from.centre.map(|v| v - 0.5),
        to: to.centre.map(|v| v - 0.5),
        yaw: [yaw(from) as f32, yaw(&end) as f32],
        blocks: recorder.finish(),
    })
}

/// The blocks a structure draws (a clock's hour hand's and minute hand's).
fn shape_blocks(shape: &Shape) -> Vec<&Drawn> {
    match shape {
        Shape::Turn { blocks, .. }
        | Shape::Glide { blocks, .. }
        | Shape::Elevator { blocks, .. }
        | Shape::Cabin { blocks, .. } => blocks.iter().collect(),
        Shape::Clock { hour, minute, .. } => hour.iter().chain(minute).collect(),
    }
}

fn is_controls(b: &Drawn) -> bool {
    matches!(
        b.create,
        Some((create_engine::Block::ContraptionControls, _))
    )
}

/// Draws a structure's blocks; `actors`: its actors' moving parts this frame (none: at rest).
/// Its display boards' text is drawn in the world ([`submit_carried_boards`],
/// `trains::structure_renderer::submit_carried_boards`), not here. `key`: what the structure goes by. Whether something a block entity draws is still
/// moving (a tank easing to its level, a door sliding), so that what is drawn is not kept (the other block entities draw the same each frame,
/// or say so themselves).
pub(crate) fn draw_blocks(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    key: [i32; 3],
    blocks: &[Drawn],
    actors: Option<&Frame<'_>>,
    lighting: Lighting,
) -> bool {
    let mut animated = false;
    super::joined::prepare(host, blocks);
    let own = draw.light();
    // The level once for the whole structure: each block reads its light from it.
    let level = (!matches!(lighting, Lighting::Host(Some(_))))
        .then(|| host.level(host.dimension()))
        .flatten();
    for b in blocks.iter().filter(|b| !draws_nothing(b)) {
        let light = match lighting {
            Lighting::Sampled(pose) => Some(pose.light(host, level.as_ref(), b.at)),
            Lighting::Host(_) => None,
        };
        // Fluids and items take a fixed light, not the level's.
        if let (Lighting::Host(None), Some(frame)) = (lighting, actors) {
            let cell = frame.centre(b.at.map(|v| v.round() as i32));
            let pose = WorldPose::translated(cell.map(|v| v.floor() as i32), [0.0; 3]);
            draw.set_light(pose.light(host, level.as_ref(), [0.0; 3]));
        }
        let stands = || Stands::of(host, actors, lighting, b.at);
        // Parts with a light of their own leave it set, for what follows them too.
        let relight = |draw: &mut dyn BlockEntityDrawContext| match light {
            Some(light) => draw.set_light(light),
            None => draw.level_light(),
        };
        relight(draw);
        draw.push();
        draw.translate(b.at);
        // What its block entity holds first: a translucent model (a nixie tube's glass) then
        // blends over it rather than hiding it.
        // A block another mod draws as it moves: without Create's parts where it keeps its own
        // renderer, without its block entity's where it says so.
        let create = b.create.filter(|_| !b.own_alone());
        let entity = b
            .entity
            .as_ref()
            .filter(|_| b.render.as_ref().is_none_or(|(r, _)| r.block_entity));
        if let (Some((block, _)), Some(entity)) = (create, entity)
            && block != create_engine::Block::DisplayBoard
        {
            draw.push();
            animated |= draw_carried(host, draw, key, blocks, b, (block, entity), &stands());
            draw.pop();
            relight(draw);
        }
        if !block_hidden(b) {
            if let Some((axis, phase)) = b.own {
                draw.push();
                draw.rotate_about(super::super::kinetics::axis_vector(axis), phase, [0.5; 3]);
                draw.block(b.state);
                draw.pop();
            } else {
                super::joined::draw(draw, b);
            }
        }
        super::joined::draw_brackets(draw, b);
        if let Some((block, info)) = create {
            let actor = actors.filter(|f| f.draws(block));
            draw_parts(draw, b, block, actor.is_some());
            match actor {
                Some(frame) => {
                    let local = b.at.map(|v| v.round() as i32);
                    let entity = b.entity.as_ref();
                    actor_draw::draw_moving(host, draw, frame, block, &info, local, entity);
                }
                // No word of its actors yet (or a clock's hands): at rest.
                None if actor_draw::draws(block)
                    && block != create_engine::Block::MechanicalDrill =>
                {
                    let rest = actor_draw::Doing {
                        lit: true,
                        ..actor_draw::Doing::default()
                    };
                    actor_draw::actor_parts(&mut actor_draw::Drawing(draw), block, &info, &rest);
                }
                None => {}
            }
        } else if b.create.is_none() {
            if let Some(entity) = entity {
                carry(draw, b.at, b.state, entity);
            }
        } else if let Some(entity) = own_entity(host, b) {
            carry(draw, b.at, b.state, &entity);
        }
        if let Some((renderer, name)) = &b.render {
            draw_addon(host, draw, actors, b, renderer.render, name);
            relight(draw);
            animated = true;
        }
        // `BlazeBurnerMovementBehaviour.renderInContraption`: a carried burner's blaze.
        if let Some((Block::BlazeBurner, info)) = create {
            animated |= draw_burner(draw, (key, actors), blocks, b, &info, &stands());
        }
        draw.pop();
    }
    draw.set_light(own);
    animated
}

/// Whether the others hide `b` whole and nothing on it is drawn besides its faces.
fn draws_nothing(b: &Drawn) -> bool {
    super::joined::hidden(b)
        && b.brackets.borrow().is_empty()
        && b.parts.is_empty()
        && b.entity.is_none()
        && b.render.is_none()
        && !b.own_alone()
        && !blaze(b)
        && b.create.is_some_and(|(block, _)| !actor_draw::draws(block))
}

/// The block entity data of a block drawn by its mod alone ([`Drawn::own_alone`]), under its own
/// type as [`scene_entity`] finds its renderer by (a Create block's rides without); none
/// where its movement renderer leaves the block entity's out.
fn own_entity(host: &dyn Host, b: &Drawn) -> Option<Compound> {
    use crate::glue::names::Named as _;
    if b.render.as_ref().is_some_and(|(r, _)| !r.block_entity) {
        return None;
    }
    let kind = states::alias_kind(b.state)?.name(host);
    let mut data = b.entity.clone().unwrap_or_default();
    data.insert("id".into(), Tag::String(kind.as_str().into()));
    Some(data)
}

/// `MovementBehaviour.renderInContraption` of another mod's block `name`.
fn draw_addon(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    frame: Option<&Frame<'_>>,
    b: &Drawn,
    render: crate::api::contraptions::render::MovementRenderFn,
    name: &str,
) {
    let local = b.at.map(|v| v.round() as i32);
    let now = draw.game_time() as f64 + f64::from(draw.partial());
    let doing = frame.map(|f| f.addon(local)).unwrap_or_default();
    let query = crate::api::contraptions::render::MovingRender {
        state: b.state,
        local,
        data: b.entity.as_ref(),
        time: frame.map_or(now, |f| f.now),
        motion: doing.motion,
        animation_speed: doing.animation_speed,
        disabled: doing.disabled,
        stalled: doing.stalled,
    };
    guarded(draw, |draw| {
        Role::MovementRenderer.call(name, "render", || render(host, draw, &query))
    });
}

/// Has another mod draw with `call`, whatever it leaves pushed or unlit put back. Whether it drew:
/// not when it panicked (None).
pub(crate) fn guarded(
    draw: &mut dyn BlockEntityDrawContext,
    call: impl FnOnce(&mut dyn BlockEntityDrawContext) -> Option<()>,
) -> bool {
    let mut inner = Unkept(draw, None, 0);
    let done = call(&mut inner).is_some();
    drop(inner);
    draw.unlit(false);
    done
}

/// Where a structure's block is this frame, as far as that is known.
struct Stands {
    /// Its centre in the world.
    centre: Option<[f64; 3]>,
    /// The ways from there to the camera and to the player a blaze watches, in the structure's
    /// turn.
    camera: Option<[f64; 3]>,
    watched: Option<[f64; 3]>,
}

impl Stands {
    fn of(
        host: &dyn ClientHost,
        frame: Option<&Frame<'_>>,
        lighting: Lighting,
        at: [f32; 3],
    ) -> Stands {
        let local = at.map(|v| v.round() as i32);
        let pose = match lighting {
            Lighting::Sampled(p) => Some(p),
            Lighting::Host(p) => p,
        };
        let way = |to: [f64; 3]| match (pose, frame) {
            (Some(p), _) => Some(p.way_to(at, to)),
            (None, Some(f)) => Some(f.way_to(local, to)),
            (None, None) => None,
        };
        let camera = match (frame, pose) {
            (Some(f), _) => f.camera,
            (None, Some(_)) => host.camera().map(|c| c.position),
            (None, None) => None,
        };
        Stands {
            centre: pose
                .map(|p| p.centre(at))
                .or_else(|| frame.map(|f| f.centre(local))),
            camera: camera.and_then(way),
            watched: crate::glue::processing::burner_draw::watched(host).and_then(way),
        }
    }
}

/// What a schematic's ghost goes by among the structures drawn: no anchor is there.
pub(crate) const GHOST: [i32; 3] = [i32::MIN, i32::MAX, i32::MIN];

/// Whether `b` is a burner holding a blaze, which moves in each frame.
fn blaze(b: &Drawn) -> bool {
    matches!(b.create, Some((Block::BlazeBurner, info))
        if info.heat.is_some_and(|h| h != create_engine::fan::Heat::None))
}

/// `BlazeBurnerMovementBehaviour.renderInContraption`: a carried burner's blaze, if it holds one.
fn draw_burner(
    draw: &mut dyn BlockEntityDrawContext,
    (key, frame): ([i32; 3], Option<&Frame<'_>>),
    blocks: &[Drawn],
    b: &Drawn,
    info: &create_engine::parts::StateInfo,
    stands: &Stands,
) -> bool {
    use crate::glue::processing::{basin, burner_draw};
    if !blaze(b) {
        return false;
    }
    let local = b.at.map(|v| v as i32);
    // `CarriageContraption.inControl`, either way along the train.
    let controlled = |heading: [i32; 2]| {
        [1, -1].into_iter().any(|s| {
            let by = [heading[0] * s, 0, heading[1] * s];
            let at: [f32; 3] = std::array::from_fn(|i| (local[i] + by[i]) as f32);
            let back = Dir::ALL.into_iter().find(|d| d.offset() == by.map(|v| -v));
            blocks.iter().any(|o| {
                o.at == at && matches!(o.create, Some((Block::Controls, i)) if i.facing == back)
            })
        })
    };
    let ahead = frame.and_then(|f| actor_draw::conductor(f, controlled));
    let now = match frame {
        Some(f) => (f.now.floor() as i64, f.partial),
        None => (draw.game_time(), draw.partial()),
    };
    let (angle, conductor) = actor_draw::burner_head((key, local), now, ahead, stands.watched);
    if let Some(at) = stands.centre {
        burner_draw::carried_at((key, local), at, now.0);
    }
    let goggles = b
        .entity
        .as_ref()
        .is_some_and(|e| e.contains_key(&basin::GOGGLES_KEY.into()));
    let hash = (local[0] * 31 + local[1]) * 31 + local[2];
    let heat = info.heat.unwrap_or(create_engine::fan::Heat::None);
    // A ghost's is the block entity's renderer's.
    let heat = if key == GHOST {
        heat
    } else {
        heat.max(create_engine::fan::Heat::Fading)
    };
    burner_draw::draw_moving(draw, heat, angle, goggles, conductor, hash);
    true
}

/// A structure's own turn, as given to `spin` about the middle of its anchor.
#[derive(Clone, Copy)]
struct Turning {
    axis: [f32; 3],
    rate: f32,
    phase: f32,
}

/// A block entity another mod is drawing on a structure, and whether a part of it is turned
/// ([`carried_spin`]) and the pose it had is to come back.
struct Carried {
    under: Under,
    turned: bool,
}

thread_local! {
    static TURNING: Cell<Option<Turning>> = const { Cell::new(None) };
    static CARRIED: RefCell<Option<Carried>> = const { RefCell::new(None) };
    /// The position the game tells the renderers of what rides the structure drawn now: its
    /// anchor's ([`submit`]). Not known while an entity draws it.
    static TOLD: Cell<Option<[i32; 3]>> = const { Cell::new(None) };
}

impl Turning {
    /// What is drawn next turns so, until [`Turning::end`].
    fn start(self, draw: &mut dyn BlockEntityDrawContext) {
        TURNING.set(Some(self));
        self.spin(draw);
    }

    fn spin(self, draw: &mut dyn BlockEntityDrawContext) {
        draw.spin(self.axis, [0.5; 3], self.rate, self.phase);
    }

    fn end(draw: &mut dyn BlockEntityDrawContext) {
        TURNING.set(None);
        draw.still();
    }
}

impl Carried {
    /// Back to the structure's turn and the pose the block is drawn at.
    fn settle(&mut self, draw: &mut dyn BlockEntityDrawContext) {
        if std::mem::take(&mut self.turned) {
            draw.pop();
        }
        match self.under.turning {
            Some(turning) => turning.spin(draw),
            None => draw.still(),
        }
    }
}

/// Whether a structure is having another mod's block entity drawn.
pub(crate) fn carries() -> bool {
    CARRIED.with_borrow(Option::is_some)
}

/// The place in its structure of the block entity being drawn, if one carries it (`BlockEntity
/// .getBlockPos` in `ClientContraption.readBlockEntity`): the game tells its renderer the anchor's.
pub(crate) fn carried_at() -> Option<[i32; 3]> {
    CARRIED.with_borrow(|carried| Some(carried.as_ref()?.under.at))
}

/// The block entity being drawn, if a structure carries it, with the state and the data it rides
/// with (`ClientContraption.readBlockEntity`): the level has the anchor's at the position the game
/// tells its renderer. `None` for another block's `pos`: not the one its renderer is told or, where
/// that isn't known, one at which the level has a block to answer (`there`).
pub(crate) fn carried_entity(
    pos: [i32; 3],
    there: impl FnOnce() -> bool,
) -> Option<Arc<SceneBlockEntity>> {
    let entity = CARRIED.with_borrow(|carried| Some(carried.as_ref()?.under.entity.clone()))?;
    let other = TOLD.get().map_or_else(there, |told| told != pos);
    (!other).then_some(entity)
}

/// [`TOLD`] is a position until this goes.
struct Telling(Option<[i32; 3]>);

impl Telling {
    fn of(pos: [i32; 3]) -> Self {
        Self(TOLD.replace(Some(pos)))
    }
}

impl Drop for Telling {
    fn drop(&mut self) {
        TOLD.set(self.0);
    }
}

/// What the block entity being drawn draws next is turned to `phase` about `axis` through its
/// block's middle and stands still in its block, as [`Unkept`] has it for Create's own: whether a
/// structure carries it.
pub(crate) fn carried_spin(
    draw: &mut dyn BlockEntityDrawContext,
    axis: [f32; 3],
    phase: f32,
) -> bool {
    let Some(mut carried) = CARRIED.take() else {
        return false;
    };
    carried.settle(draw);
    draw.push();
    draw.rotate_about(axis, phase, [0.5; 3]);
    carried.turned = true;
    CARRIED.set(Some(carried));
    true
}

/// Ends [`carried_spin`]: what is drawn next rides with the structure again. Whether one carries it.
pub(crate) fn carried_still(draw: &mut dyn BlockEntityDrawContext) -> bool {
    let Some(mut carried) = CARRIED.take() else {
        return false;
    };
    carried.settle(draw);
    CARRIED.set(Some(carried));
    true
}

/// Has the block entity of `state` drawn on a structure ([`scene_entity`]). The game lends the other mod's renderer this very draw,
/// whose `spin` and `still` end the structure's own turn: it goes on after.
fn carry(draw: &mut dyn BlockEntityDrawContext, at: [f32; 3], state: BlockState, nbt: &Compound) {
    let Some(entity) = scene_entity(state, nbt) else {
        return;
    };
    let turning = TURNING.get();
    let under = Under {
        turning,
        at: at.map(|v| v.round() as i32),
        entity: Arc::new(entity),
    };
    under.clone().play(draw, |draw| {
        let _ = draw.block_entity(&under.entity);
    });
    match turning {
        Some(turning) => turning.spin(draw),
        None => draw.still(),
    }
}

/// A block entity another mod draws on a structure: the structure's turn it is under, its place in
/// the structure and itself. A recording keeps them, as the game has the block entity drawn only
/// when the recording is played.
#[derive(Clone)]
pub(super) struct Under {
    turning: Option<Turning>,
    at: [i32; 3],
    entity: Arc<SceneBlockEntity>,
}

impl Under {
    /// That of the one a structure is having drawn, if it is.
    pub(super) fn now() -> Option<Under> {
        CARRIED.with_borrow(|carried| Some(carried.as_ref()?.under.clone()))
    }

    /// Has `call` draw it as one that rides, and takes off a part's turn it leaves.
    pub(super) fn play(
        self,
        draw: &mut dyn BlockEntityDrawContext,
        call: impl FnOnce(&mut dyn BlockEntityDrawContext),
    ) {
        struct Done;
        impl Drop for Done {
            fn drop(&mut self) {
                CARRIED.set(None);
            }
        }
        let _done = Done;
        CARRIED.set(Some(Carried {
            under: self,
            turned: false,
        }));
        call(draw);
        if CARRIED.take().is_some_and(|carried| carried.turned) {
            draw.pop();
        }
    }
}

/// A carried block entity that is not Create's, drawn by the game's own renderer for its type
/// from what the structure sent (`SceneBlockEntity`; a chest, a sign's text, a banner's
/// patterns, another mod's machine).
fn scene_entity(state: BlockState, nbt: &Compound) -> Option<SceneBlockEntity> {
    let Some(Tag::String(id)) = nbt.get(&"id".into()) else {
        return None;
    };
    let id = crate::platform::Identifier::parse(&id.to_string_lossy()).ok()?;
    let fields = crate::platform::item::containers::ModBlockEntityFields {
        nbt: nbt.clone(),
        ..Default::default()
    };
    Some(SceneBlockEntity::new(id, state, fields))
}

/// Whether the block entity draws all of `b`: a sliding door (`Contraption.capture` hides its
/// block), a valve handle turned as it was left, a large water wheel in its wood, a belt in its
/// casing. A large cog is its teeth and its shaft, each at its own angle.
fn block_hidden(b: &Drawn) -> bool {
    super::super::decor::doors::is_drawn(b.state)
        || b.drawn_whole_by_renderer()
        || (b
            .create
            .is_some_and(|(block, _)| block == Block::LargeCogwheel)
            && states::aliased(b.state).is_none())
        || (b.entity.is_some()
            && b.create.is_some_and(|(block, _)| {
                create_engine::dye::is_valve_handle(block)
                    || matches!(block, Block::LargeWaterWheel | Block::Belt)
            }))
}

/// Blocks whose block entity draws something while it holds nothing: a bogey's wheels, a sliding
/// door's panel, a toolbox's lid.
fn draws_without_data(block: create_engine::Block) -> bool {
    use create_engine::{Block as B, dye};
    super::super::trains::bogey::is_bogey(block)
        || create_engine::funnel::is_funnel(block)
        || [dye::is_sliding_door, dye::is_toolbox, dye::is_postbox]
            .iter()
            .any(|is| is(block))
        || matches!(
            block,
            B::AnalogLever
                | B::AndesiteTunnel
                | B::BrassTunnel
                | B::ChainConveyor
                | B::CopperBacktank
                | B::CuckooClock
                | B::FluidValve
                | B::GantryCarriage
                | B::HandCrank
                | B::HauntedBell
                | B::LargeWaterWheel
                | B::MechanicalCrafter
                | B::MechanicalMixer
                | B::MechanicalPress
                | B::MysteriousCuckooClock
                | B::NetheriteBacktank
                | B::PackageFrogport
                | B::Packager
                | B::PeculiarBell
                | B::PulseExtender
                | B::PulseRepeater
                | B::PulseTimer
                | B::Repackager
                | B::SteamWhistle
                | B::Sticker
                | B::WaterWheel
                | B::WeightedEjector
        )
}

/// Blocks whose block entity is not drawn while it rides (`MovementBehaviour
/// .disableBlockEntityRendering`): their movement draws them (`renderInContraption`).
fn drawn_by_movement(block: create_engine::Block) -> bool {
    use create_engine::Block as B;
    matches!(
        block,
        B::Deployer
            | B::MechanicalDrill
            | B::MechanicalSaw
            | B::MechanicalHarvester
            | B::MechanicalRoller
            | B::PortableStorageInterface
            | B::PortableFluidInterface
            | B::BlazeBurner
            | B::MechanicalBearing
    )
}

/// `BlockEntityRenderHelper.renderBlockEntities` for one block of a structure: what its block
/// entity held, drawn by each subsystem as its renderer draws it (`Subsystem::draw_carried`),
/// for a position of its own far from the world's blocks ([`carried_pos`]), with the structure keeping what it draws. Whether it is still moving (a tank easing to
/// its level, a door sliding).
fn draw_carried(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    anchor: [i32; 3],
    blocks: &[Drawn],
    b: &Drawn,
    (block, nbt): (create_engine::Block, &Compound),
    stands: &Stands,
) -> bool {
    if drawn_by_movement(block) {
        return false;
    }
    let pos = carried_pos(anchor, b);
    let name = format!("create:{}", block.name());
    let data = crate::platform::DetachedBlockEntityData::new(&name, nbt);
    let mut inner = Unkept(draw, None, 0);
    let block_at = |p: [i32; 3]| {
        let at = p.map(|v| v as f32);
        blocks.iter().find(|b| b.at == at).map(|b| b.state)
    };
    let mut event = crate::glue::Submit {
        pos,
        block: &name,
        state: b.state,
        entity: data.view(),
        draw: &mut inner,
        riding: Some(crate::glue::Riding {
            at: b.at.map(|v| v as i32),
            block: &block_at,
            centre: stands.centre,
            camera: stands.camera,
        }),
    };
    let mut moving = false;
    for s in super::super::SUBSYSTEMS {
        moving |= s.draw_carried(host, block, &mut event);
    }
    moving
}

thread_local! {
    /// The number of each structure drawn with block entities, by what it goes by, and the next one.
    static PLACES: RefCell<(HashMap<[i32; 3], i32>, i32)> = RefCell::new((HashMap::new(), 0));
}

/// The position block `b` of the structure `key` is drawn at, as a block entity: above any level,
/// and shared with no block of another structure, as two can be made of blocks from the same place.
fn carried_pos(key: [i32; 3], b: &Drawn) -> [i32; 3] {
    let place = PLACES.with_borrow_mut(|(places, next)| {
        *places.entry(key).or_insert_with(|| {
            *next = (*next + 1) & 0xFFF_FFFF;
            *next
        })
    });
    let [x, y, z] = b.at.map(|v| v as i32);
    [
        ((place & 0x3FFF) << 16) + x,
        CARRIED_UP + y,
        ((place >> 14) << 16) + z,
    ]
}

/// The structure `key` with `blocks` is no longer drawn: what the subsystems kept for its blocks
/// goes.
pub(crate) fn forget_carried<'a>(key: [i32; 3], blocks: impl IntoIterator<Item = &'a Drawn>) {
    if !PLACES.with_borrow(|(places, _)| places.contains_key(&key)) {
        return;
    }
    let positions: Vec<[i32; 3]> = blocks.into_iter().map(|b| carried_pos(key, b)).collect();
    PLACES.with_borrow_mut(|(places, _)| places.remove(&key));
    for s in super::super::SUBSYSTEMS {
        s.forget_carried(&positions);
    }
}

/// How far up a riding block entity's stand-in position is ([`draw_carried`]): above any level, with
/// room for a structure's furthest block below it (`sane::MAX_OFFSET`).
const CARRIED_UP: i32 = 1 << 20;

/// Whether `pos` stands for a riding block ([`carried_pos`]).
pub(crate) fn rides(pos: [i32; 3]) -> bool {
    pos[1] > CARRIED_UP / 2
}

/// A draw context whose `keep` does nothing: the structure keeps what is drawn, or not. A
/// part a block entity turns (`spin`) is drawn at its phase, still: the structure's own turn is
/// the draw's spin, which a spin inside it would replace (and a riding block entity's kinetic
/// parts stand still, as its speed is not carried).
///
/// Holds under how many of the caller's poses a spin's own is pushed, if one is, and how many of
/// the caller's there are. Those left are popped with it, as after a panic, and a pop without a push
/// does nothing: what is drawn next starts where it would have. A pop under a spin ends the spin
/// with its pose.
struct Unkept<'a>(&'a mut dyn BlockEntityDrawContext, Option<usize>, usize);

impl Drop for Unkept<'_> {
    fn drop(&mut self) {
        for _ in 0..self.2 + usize::from(self.1.is_some()) {
            self.0.pop();
        }
    }
}

impl BlockEntityDrawContext for Unkept<'_> {
    fn push(&mut self) {
        self.0.push();
        self.2 += 1;
    }
    fn pop(&mut self) {
        if let Some(left) = self.2.checked_sub(1) {
            if self.1 == Some(self.2) {
                self.still();
            }
            self.0.pop();
            self.2 = left;
        }
    }
    fn translate(&mut self, by: [f32; 3]) {
        self.0.translate(by);
    }
    fn rotate_about(&mut self, axis: [f32; 3], degrees: f32, pivot: [f32; 3]) {
        self.0.rotate_about(axis, degrees, pivot);
    }
    fn scale(&mut self, by: [f32; 3]) {
        self.0.scale(by);
    }
    fn keep(&mut self) {}
    fn partial(&self) -> f32 {
        self.0.partial()
    }
    fn game_time(&self) -> i64 {
        self.0.game_time()
    }
    fn animation_time(&self) -> f64 {
        self.0.animation_time()
    }
    fn light(&self) -> u32 {
        self.0.light()
    }
    fn set_light(&mut self, light: u32) {
        self.0.set_light(light);
    }
    fn level_light(&mut self) {
        self.0.level_light();
    }
    fn quad(&mut self, sprite: &str, corners: [[f32; 3]; 4], uv: [f32; 4], tint: u32) -> bool {
        self.0.quad(sprite, corners, uv, tint)
    }
    fn cube(
        &mut self,
        from: [f32; 3],
        to: [f32; 3],
        faces: [Option<crate::platform::CubeFace<'_>>; 6],
        tint: u32,
    ) -> bool {
        self.0.cube(from, to, faces, tint)
    }
    fn block(&mut self, state: crate::platform::BlockState) -> bool {
        self.0.block(state)
    }
    fn item(
        &mut self,
        stack: &crate::platform::ItemStack,
        display: crate::platform::ItemDisplayContext,
        owner_yaw: Option<f32>,
        seed: i32,
    ) -> bool {
        self.0.item(stack, display, owner_yaw, seed)
    }
    fn spin(&mut self, axis: [f32; 3], pivot: [f32; 3], _degrees_per_tick: f32, phase: f32) {
        self.still();
        self.0.push();
        self.0.rotate_about(axis, phase, pivot);
        self.1 = Some(self.2);
    }
    fn still(&mut self) {
        if self.1.take().is_some() {
            self.0.pop();
        }
    }
    fn model(
        &mut self,
        model: crate::platform::ModelRef,
        tint: u32,
    ) -> Result<(), crate::platform::ModelError> {
        self.0.model(model, tint)
    }
    fn terrain_model(
        &mut self,
        model: crate::platform::ModelRef,
        options: crate::platform::TerrainModelOptions<'_>,
    ) -> Result<(), crate::platform::ModelError> {
        self.0.terrain_model(model, options)
    }
    fn text(
        &mut self,
        text: &crate::platform::Text,
        at: [f32; 2],
        color: u32,
        glowing: bool,
        outline: Option<u32>,
    ) -> Result<f32, crate::platform::TextFormError> {
        self.0.text(text, at, color, glowing, outline)
    }
    fn text_width(&self, text: &crate::platform::Text) -> f32 {
        self.0.text_width(text)
    }
    fn model_part(&mut self, part: &crate::platform::ModelPart, sprite: &str, tint: u32) -> bool {
        self.0.model_part(part, sprite, tint)
    }
    fn view(&self) -> &crate::platform::WorldRenderView<'_> {
        self.0.view()
    }
    fn unlit(&mut self, on: bool) {
        self.0.unlit(on);
    }
    /// Nobody mines a block that rides.
    fn crumbling(&mut self, _on: bool) {}
    fn crumbling_stage(&self) -> Option<u8> {
        None
    }
    fn textured_quad(
        &mut self,
        render_type: crate::platform::RenderTypeRef,
        corners: [[f32; 3]; 4],
        uv: [[f32; 2]; 4],
        tint: u32,
    ) -> bool {
        self.0.textured_quad(render_type, corners, uv, tint)
    }
    fn item_tinted(
        &mut self,
        stack: &crate::platform::ItemStack,
        display: crate::platform::ItemDisplayContext,
        owner_yaw: Option<f32>,
        seed: i32,
        argb: u32,
    ) -> bool {
        self.0.item_tinted(stack, display, owner_yaw, seed, argb)
    }
    fn prepared_item(
        &mut self,
        item: crate::platform::PreparedItemRef,
    ) -> Result<(), crate::platform::ModelError> {
        self.0.prepared_item(item)
    }
    fn instance_group(
        &mut self,
        group: crate::platform::InstanceGroupRef,
    ) -> Result<(), crate::platform::GroupError> {
        self.0.instance_group(group)
    }
    fn block_entity(
        &mut self,
        entity: &crate::platform::SceneBlockEntity,
    ) -> Result<(), crate::platform::BlockEntityDrawRefusal> {
        self.0.block_entity(entity)
    }
    fn fluid_box(
        &mut self,
        stack: &crate::platform::FluidStack,
        bounds: [f32; 6],
        options: crate::platform::FluidBoxOptions,
    ) {
        self.0.fluid_box(stack, bounds, options);
    }
}

/// Blocks whose model is the whole block, drawn by its block entity in the world
/// (`RenderShape.ENTITYBLOCK_ANIMATED`): shafts, cogs, cranks and valve handles, the gantry
/// shaft, crushing wheels, flywheels, large water wheels, turntables, belts and copycats.
fn whole_model(block: create_engine::Block) -> bool {
    use create_engine::Block as B;
    create_engine::dye::is_valve_handle(block)
        || matches!(
            block,
            B::Shaft
                | B::PoweredShaft
                | B::Cogwheel
                | B::GantryShaft
                | B::CrushingWheel
                | B::Flywheel
                | B::LargeWaterWheel
                | B::HandCrank
                | B::Turntable
                | B::Belt
                | B::CopycatPanel
                | B::CopycatStep
        )
}

/// What `b` turns at rest, each part at the angle its place in the structure gives it
/// (`KineticBlockEntityVisual.rotationOffset`), so cogs mesh.
fn parts_at_rest(
    state: BlockState,
    at: [f32; 3],
    block: Block,
    info: &create_engine::parts::StateInfo,
) -> Vec<Draw> {
    let aliased = block == Block::LargeCogwheel && states::aliased(state).is_some();
    client::draws(block, info, at.map(|v| v as i32), [0.0; 2])
        .into_iter()
        .filter_map(|d| super::super::kinetics::alias_draw(aliased, d))
        .collect()
}

/// `block` with the given properties set; none when it has no such state.
fn state_of(host: &dyn Host, block: BlockKey, props: &[(&str, &str)]) -> Option<BlockState> {
    let constraints: Vec<StateConstraint> = props
        .iter()
        .map(|(k, v)| StateConstraint::new(*k, *v))
        .collect();
    BlockState::of(&host.block_states(), block, &constraints).ok()
}

/// Draws `block` with the given properties set, as its state; nothing when the block has no such
/// state.
fn draw_block(
    host: &dyn Host,
    draw: &mut dyn BlockEntityDrawContext,
    block: BlockKey,
    props: &[(&str, &str)],
) {
    if let Some(state) = state_of(host, block, props) {
        draw.block(state);
    }
}

/// A moving block's kinetic parts at rest (`ContraptionKineticRenderer`: what its block
/// entity's visual draws in the world, its shafts, cogs, drill head or fan blades), over its
/// block model; none for a block whose model is already all of it. An actor drawn moving
/// (`actor`) draws its own drill head, or a mechanical bearing's top.
fn draw_parts(draw: &mut dyn BlockEntityDrawContext, b: &Drawn, block: Block, actor: bool) {
    // A wheel with its wood is drawn in it.
    let wheel = b.entity.is_some() && block == Block::WaterWheel;
    for (model, axis, phase, state) in &b.parts {
        if (actor && matches!(model, Model::DrillHead(_) | Model::BearingTopMetal(_)))
            || (wheel && matches!(model, Model::WaterWheel(_)))
        {
            continue;
        }
        draw.push();
        if *phase != 0.0 {
            draw.rotate_about(super::super::kinetics::axis_vector(*axis), *phase, [0.5; 3]);
        }
        draw.block(*state);
        draw.pop();
    }
}

/// The bearing's separate top model, drawn under the same pose as its structure.
pub(super) fn draw_bearing_top(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    top: Option<(Block, Model)>,
) {
    if let Some((block, model)) = top
        && let Some((part, Some(facing))) = super::super::kinetics::part_model(block, model)
    {
        draw_block(host, draw, part, &[facing]);
    }
}

/// Whether the anchor at `anchor` draws its structure for a camera at `cam`: within
/// `VIEW_DISTANCE` of the anchor's centre, as `block_entity_view_distance` sets it.
fn within_view(cam: [f64; 3], anchor: [i32; 3]) -> bool {
    let d2: f64 = (0..3)
        .map(|i| (cam[i] - f64::from(anchor[i]) - 0.5).powi(2))
        .sum();
    d2 < VIEW_DISTANCE * VIEW_DISTANCE
}

/// A turning structure's turn since `since` at `now`, that turn held where a sequenced turn's
/// `limit` runs out, and the angle it is at.
fn turn_at(
    angle: f32,
    since: f64,
    rate: f32,
    limit: Option<f32>,
    now: f64,
) -> (f32, Option<f32>, f32) {
    let turned = rate * (now - since) as f32;
    let held = limit.map(|l| turned.clamp(-l, l));
    (turned, held, (angle + held.unwrap_or(turned)) % 360.0)
}

/// The angle in degrees at which [`submit`] draws the turning structure that a block entity's
/// `data` tells of at `now`. None when it tells of none.
pub(super) fn told_angle(data: &Compound, now: f64) -> Option<f32> {
    let Some(Tag::Compound(c)) = super::super::kinetics::synced(data, KEY) else {
        return None;
    };
    if int(c, "Kind")? != TURN {
        return None;
    }
    let (angle, since, rpm, limit) = turn_told(c);
    Some(turn_at(angle, since, rpm * 0.3, limit, now).2)
}

/// How a turning structure stands by what is told of it, `c`: its angle, the game time it was at
/// it, its speed in RPM and the degrees left to turn, if it stops.
fn turn_told(c: &Compound) -> (f32, f64, f32, Option<f32>) {
    (
        get_float(c, "Angle").unwrap_or(0.0),
        told_since(c),
        get_float(c, "Rpm").unwrap_or(0.0),
        get_float(c, "Limit"),
    )
}

/// The game time what is told in `c` is from.
fn told_since(c: &Compound) -> f64 {
    match c.get(&"Since".into()) {
        Some(Tag::Long(t)) => *t as f64,
        _ => 0.0,
    }
}

/// Where the structure `key` (a clock's minute hand as `hand` 1) is drawn at
/// `partial` into the frames after the client's tick `now`. None for one this client doesn't draw.
pub(super) fn standing(
    key: [i32; 3],
    hand: u8,
    now: i64,
    partial: f32,
) -> Option<create_engine::collider::Pose> {
    let tick = now;
    let now = now as f64 + f64::from(partial);
    SHOWN.with_borrow(|s| {
        let shown = s.get(&key)?;
        if let Shape::Cabin {
            on, rider, between, ..
        } = &shown.shape
        {
            if rider.is_none() {
                return Some(on.pose(&standing(on.parent, on.hand, tick, partial)?, false));
            }
            let (since, stands) = between.as_ref()?;
            return Some(cabin_between(stands, (now - since).clamp(0.0, 2.0)));
        }
        let pos = shown.at;
        let turned = |axis: [f32; 3], deg: f32| Pose::turned(pos, axis_enum(axis), f64::from(deg));
        Some(match &shown.shape {
            Shape::Turn {
                axis,
                angle,
                since,
                rpm,
                limit,
                ..
            } => turned(*axis, turn_at(*angle, *since, rpm * 0.3, *limit, now).2),
            Shape::Clock {
                axis,
                angles,
                speeds,
                since,
                ..
            } => {
                let (angle, rate) = match hand {
                    0 => (angles.0, speeds.0),
                    _ => (angles.1, speeds.1),
                };
                turned(*axis, angle + rate * (now - since) as f32)
            }
            Shape::Glide {
                origin,
                dir,
                offset,
                per_tick,
                since,
                clamp,
                eased,
                ..
            } => {
                let at = glide_at(*offset, *per_tick, *since, *clamp, *eased, now).1;
                Pose::translated(
                    [0, 1, 2].map(|i| f64::from(pos[i]) + f64::from(origin[i] + dir[i] * at)),
                )
            }
            Shape::Elevator { seen, .. } => {
                let [x, _, z] = seen.e.anchor.map(f64::from);
                Pose::translated([x, seen.between(f64::from(partial)), z])
            }
            Shape::Cabin { .. } => return None,
        })
    })
}

/// Where the motion of the structure `key` in the client's tick `now` began. An elevator that also
/// makes up for a freeze in it was drawn elsewhere before.
pub(super) fn stood(key: [i32; 3], hand: u8, now: i64) -> Option<create_engine::collider::Pose> {
    let elevator = SHOWN.with_borrow(|s| match &s.get(&key)?.shape {
        Shape::Elevator { seen, .. } => {
            let [x, _, z] = seen.e.anchor.map(f64::from);
            Some(Pose::translated([x, seen.from(), z]))
        }
        _ => None,
    });
    elevator.or_else(|| standing(key, hand, now, 0.0))
}

/// The tick the structure `key` set off, as far as the server last told of its
/// motion; one that turns starts from no turn. None for an elevator, whose client runs its ticks on.
pub(super) fn set_off(key: [i32; 3]) -> Option<i64> {
    SHOWN.with_borrow(|s| {
        let (since, ticks) = match &s.get(&key)?.shape {
            Shape::Turn {
                angle, since, rpm, ..
            } => (since, ticks_turned(*angle, rpm * 0.3)),
            Shape::Clock {
                angles,
                speeds,
                since,
                ..
            } => (since, ticks_turned(angles.0, speeds.0)),
            Shape::Glide { since, .. } => (since, 0),
            Shape::Cabin {
                on, rider: None, ..
            } => return set_off(on.parent),
            Shape::Elevator { .. } | Shape::Cabin { .. } => return None,
        };
        Some(*since as i64 - ticks)
    })
}

/// `clientOffsetDiff`: a gliding structure told of anew was drawn `by` blocks further at `from`, and
/// goes from there to where it is told.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Eased {
    by: f32,
    from: f64,
}

impl Eased {
    /// What is left of it at `now`: each tick takes half of a difference that shrinks by a quarter,
    /// which in Create the next update, 4 ticks on (`setLazyTickRate(3)`), measures again.
    fn left(self, now: f64) -> f32 {
        let ticks = (now - self.from).max(0.0) as f32;
        self.by * (1.5 * 0.75_f32.powf(ticks) - 0.5).max(0.0)
    }
}

/// How far a gliding structure has gone at `now`, free and held at the ends of its range.
fn glide_at(
    offset: f32,
    per_tick: f32,
    since: f64,
    clamp: Option<(f32, f32)>,
    eased: Eased,
    now: f64,
) -> (f32, f32) {
    let free = offset + per_tick * (now - since) as f32 + eased.left(now);
    let at = clamp.map_or(free, |(lo, hi)| free.clamp(lo, hi));
    (free, at)
}

/// An elevator's height between ticks, and where offset 0 of its structure is from `pos`.
fn elevator_at(seen: &Seen, pos: [i32; 3], partial: f32) -> (f64, [f32; 3]) {
    let y = seen.between(f64::from(partial));
    let anchor = seen.e.anchor;
    let origin = [
        (anchor[0] - pos[0]) as f32,
        (y - f64::from(pos[1])) as f32,
        (anchor[2] - pos[2]) as f32,
    ];
    (y, origin)
}

/// `FlapDisplayRenderer` in `renderBlockEntities` for the display boards on the structures
/// drawn here, as far as their structures are drawn (`VIEW_DISTANCE` from the anchor): their
/// text as world text in its colour and alpha, placed where
/// the structure is this frame (a kept turn where the game spins it: `phase + rate *
/// animation_time`), lit by the world's light at the board or full bright when glowing.
pub(crate) fn submit_carried_boards(
    host: &dyn ClientHost,
    event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
) {
    let view = event.view;
    let now = view.game_time as f64 + f64::from(view.partial_tick);
    let anim = view.animation_time;
    let cam = view.camera.position;
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    let mut boards: Vec<(WorldPose, BlockState, Compound, [f32; 3])> = Vec::new();
    SHOWN.with_borrow(|s| {
        for (key, shown) in s {
            let anchor = &shown.at;
            let near = shown.stand_in.is_some() || within_view(cam, *anchor);
            if !shown.carries_board || !near {
                continue;
            }
            // Its anchor no longer holding it (broken, or put down), its last drawing is stale.
            if !still_holds(host, Some(level), (*anchor, shown.stand_in), *key) {
                continue;
            }
            let mut add = |pose: WorldPose, blocks: &[Drawn]| {
                for b in blocks {
                    if let Some((state, c)) = carried_board(b) {
                        boards.push((pose, state, c.clone(), b.at));
                    }
                }
            };
            let spun = |i: usize, rate: f32| {
                shown
                    .spun
                    .get(i)
                    .map(|phase| ((phase + anim * f64::from(rate)) % 360.0) as f32)
            };
            match &shown.shape {
                Shape::Turn {
                    blocks,
                    axis,
                    angle,
                    since,
                    rpm,
                    limit,
                } => {
                    let rate = rpm * 0.3;
                    let here = spun(0, rate)
                        .unwrap_or_else(|| turn_at(*angle, *since, rate, *limit, now).2);
                    add(WorldPose::turned(*anchor, *axis, here), blocks);
                }
                Shape::Clock {
                    hour,
                    minute,
                    axis,
                    angles,
                    speeds,
                    since,
                } => {
                    for (i, (blocks, angle, rate)) in
                        [(hour, angles.0, speeds.0), (minute, angles.1, speeds.1)]
                            .into_iter()
                            .enumerate()
                    {
                        let here =
                            spun(i, rate).unwrap_or_else(|| angle + rate * (now - since) as f32);
                        add(WorldPose::turned(*anchor, *axis, here), blocks);
                    }
                }
                Shape::Glide {
                    blocks,
                    origin,
                    dir,
                    offset,
                    per_tick,
                    since,
                    clamp,
                    eased,
                    ..
                } => {
                    let at = glide_at(*offset, *per_tick, *since, *clamp, *eased, now).1;
                    let shift = [0, 1, 2].map(|i| origin[i] + dir[i] * at);
                    add(WorldPose::translated(*anchor, shift), blocks);
                }
                Shape::Elevator { blocks, seen, .. } => {
                    let origin = elevator_at(seen, *anchor, view.partial_tick).1;
                    add(WorldPose::translated(*anchor, origin), blocks);
                }
                Shape::Cabin {
                    blocks,
                    between: Some((_, stands)),
                    ..
                } => {
                    let pose = cabin_between(stands, f64::from(view.partial_tick));
                    add(WorldPose::upright(&pose), blocks);
                }
                Shape::Cabin { .. } => {}
            }
        }
    });
    for (pose, state, c, at) in boards {
        let cell = pose.cell(at);
        let draw = &mut *event.draw;
        let texts = {
            let draw = &*draw;
            crate::glue::display::client::carried_board_texts(
                host,
                state,
                &c,
                view.game_time,
                |s| draw.text_width(&crate::platform::Text::literal(s)),
            )
        };
        let Some(texts) = texts else {
            continue;
        };
        let light = crate::glue::display::client::light_at(host, &level, cell);
        let base = pose.local * create_engine::math::Mat4::from_translation(at.into());
        crate::glue::display::client::draw_world_texts(
            draw,
            pose.anchor.map(f64::from),
            &base,
            &texts,
            light,
        );
    }
}

/// A structure gliding on goes over to where it is told from where it is
/// drawn `now` (`LinearActuatorBlockEntity.read`); one that stands is put there (`forceMove`).
fn goes_on(shape: &mut Shape, last: &Shape, now: f64) {
    if let (
        Shape::Glide {
            origin,
            dir,
            offset,
            per_tick,
            since,
            clamp,
            eased,
            ..
        },
        Shape::Glide {
            origin: last_origin,
            dir: last_dir,
            offset: last_offset,
            per_tick: last_per_tick,
            since: last_since,
            clamp: last_clamp,
            eased: last_eased,
            ..
        },
    ) = (&mut *shape, last)
        && (*origin, *dir) == (*last_origin, *last_dir)
        && *per_tick != 0.0
    {
        let told = glide_at(*offset, *per_tick, *since, *clamp, *eased, now).1;
        let drawn = glide_at(
            *last_offset,
            *last_per_tick,
            *last_since,
            *last_clamp,
            *last_eased,
            now,
        );
        // One that is told of further up is put there: rising faster than it goes would throw its
        // riders off their feet, and turned round again and again they come down hurt.
        let by = drawn.1 - told;
        if dir[1] * by >= 0.0 {
            *eased = Eased { by, from: now };
        }
    }
}

/// An elevator is where it is `now`, as `ElevatorPulleyBlockEntity.read` takes the offset of the
/// first update it receives: what is told of it is from as it last set off, was called or stopped.
/// One whose blocks alone are told anew goes on from where it is drawn.
fn comes_upon(shape: &mut Shape, last: Option<&Shape>, pulley_y: i32, now: i64) {
    let Shape::Elevator {
        seen,
        rpm,
        target,
        told,
        ..
    } = shape
    else {
        return;
    };
    let last = last.and_then(|last| match last {
        Shape::Elevator { seen, told, .. } => Some((seen, told)),
        _ => None,
    });
    match last {
        Some((last, was)) if was == told => seen.clone_from(last),
        last => seen.comes_upon(now, (pulley_y, *rpm, *target), last.map(|(l, _)| &**l)),
    }
}

/// Shows the structure `key` anew if `c` tells of a change; whether there is one to draw.
fn take_told(host: &dyn Host, key: [i32; 3], at: [i32; 3], c: &Compound, now: i64) -> bool {
    let rev = int(c, "Rev").unwrap_or(0);
    if SHOWN.with_borrow(|s| s.get(&key).is_some_and(|x| x.rev == rev)) {
        return true;
    }
    let Some(mut shape) = parse(host, c) else {
        return false;
    };
    let last = SHOWN.with_borrow_mut(|s| s.remove(&key));
    if let Some(last) = &last {
        goes_on(&mut shape, &last.shape, now as f64);
    }
    comes_upon(&mut shape, last.as_ref().map(|l| &l.shape), at[1], now);
    let (floors, synced) = last.map(|l| (l.floors, l.synced)).unwrap_or_default();
    let carries_board = shape_blocks(&shape)
        .iter()
        .any(|b| b.create.map(|(block, _)| block) == Some(Block::DisplayBoard));
    SHOWN.with_borrow_mut(|s| {
        s.insert(
            key,
            Shown {
                at,
                rev,
                shape,
                drawn_at: None,
                hung: None,
                turned: None,
                spun: Vec::new(),
                animated: false,
                floors,
                synced,
                carries_board,
                view: None,
                stand_in: None,
            },
        )
    });
    true
}

/// Draws the anchor's structure `key`, of which it tells `data`, `c` how it stands, and its
/// bearing top, if it has one.
fn submit(
    host: &dyn ClientHost,
    event: &mut crate::glue::Submit<'_>,
    (key, data, c): ([i32; 3], &Compound, &Compound),
    top: Option<(Block, Model)>,
) {
    let pos = event.pos;
    let _told = Telling::of(pos);
    let block = event.block;
    let draw = &mut *event.draw;
    if !take_told(host, key, pos, c, draw.game_time()) {
        draw_bearing_top(host, draw, top);
        return;
    }
    let now = draw.game_time() as f64 + f64::from(draw.partial());
    let partial = draw.partial();
    let camera = host.camera().map(|c| c.position);
    let anim = draw.animation_time();
    SHOWN.with_borrow_mut(|s| {
        let Some(shown) = s.get_mut(&key) else {
            return;
        };
        let shown = &mut *shown;
        if let Some(stand_in) = shown.stand_in.take() {
            stand_in::hand_back(stand_in);
        }
        shown.view = actor_draw::view(data);
        let view = shown.view.clone().or_else(|| {
            let mut blocks = shape_blocks(&shown.shape).into_iter();
            let alive = blocks.any(|b| blaze(b) || b.renders());
            alive.then(actor_draw::View::default)
        });
        match &shown.shape {
            Shape::Turn {
                blocks,
                axis,
                angle,
                since,
                rpm,
                limit,
            } => {
                let rate = rpm * 0.3;
                let (turned, held, here) = turn_at(*angle, *since, rate, *limit, now);
                let world_pose = WorldPose::turned(pos, *axis, here);
                if view.is_some() || held.is_some() {
                    // Actors and sequenced turns need a fresh pose every frame.
                    shown.spun.clear();
                    let frame = if let Some(view) = &view {
                        let axis = axis_enum(*axis);
                        let stopped = held.is_some_and(|h| h != turned);
                        shown.turned = Some((axis, here));
                        Some(Frame {
                            anchor: pos,
                            key,
                            view,
                            motion: Motion::Turn {
                                axis,
                                angle: here,
                                rate: if stopped { 0.0 } else { rate },
                                hand: None,
                            },
                            now,
                            partial,
                            camera,
                            elevator: None,
                        })
                    } else {
                        None
                    };
                    draw.push();
                    draw.rotate_about(*axis, here, [0.5; 3]);
                    draw_bearing_top(host, draw, top);
                    shown.animated = draw_blocks(
                        host,
                        draw,
                        key,
                        blocks,
                        frame.as_ref(),
                        Lighting::Sampled(world_pose),
                    );
                    draw.pop();
                } else {
                    // A steady turn is kept and spun by the game, which lights it where it turns.
                    let phase = (f64::from(here) - anim * f64::from(rate)) % 360.0;
                    shown.spun = vec![phase];
                    let turning = Turning {
                        axis: *axis,
                        rate,
                        phase: phase as f32,
                    };
                    turning.start(draw);
                    draw_bearing_top(host, draw, top);
                    let lighting = Lighting::Host(Some(world_pose));
                    shown.animated = draw_blocks(host, draw, key, blocks, None, lighting);
                    Turning::end(draw);
                    if !shown.animated {
                        draw.keep();
                    }
                }
            }
            Shape::Clock {
                hour,
                minute,
                axis,
                angles,
                speeds,
                since,
            } => {
                let mut animated = false;
                shown.spun.clear();
                for (is_hour, blocks, angle, rate) in [
                    (true, hour, angles.0, speeds.0),
                    (false, minute, angles.1, speeds.1),
                ] {
                    let here = angle + rate * (now - since) as f32;
                    let phase = (f64::from(here) - anim * f64::from(rate)) % 360.0;
                    shown.spun.push(phase);
                    // Its bearings' tops turn the other way, each frame anew.
                    let holds = |b: &Drawn| matches!(b.create, Some((Block::MechanicalBearing, _)));
                    if let Some(view) = &view
                        && blocks.iter().any(holds)
                    {
                        let turning = axis_enum(*axis);
                        let along = |b: &Drawn| b.at.map(|v| v as i32);
                        let on_axis = |o: &[i32; 3]| {
                            let i = turning as usize;
                            (0..3).all(|k| k == i || o[k] == 0)
                        };
                        let first = blocks.iter().map(along).filter(on_axis);
                        let hand = first.min_by_key(|o| o.iter().map(|v| v.abs()).sum::<i32>());
                        let frame = Frame {
                            anchor: pos,
                            key,
                            view,
                            motion: Motion::Turn {
                                axis: turning,
                                angle: here,
                                rate,
                                hand,
                            },
                            now,
                            partial,
                            camera,
                            elevator: None,
                        };
                        draw.push();
                        draw.rotate_about(*axis, here, [0.5; 3]);
                        if is_hour {
                            draw_bearing_top(host, draw, top);
                        }
                        let lighting = Lighting::Sampled(WorldPose::turned(pos, *axis, here));
                        draw_blocks(host, draw, key, blocks, Some(&frame), lighting);
                        draw.pop();
                        animated = true;
                        continue;
                    }
                    let turning = Turning {
                        axis: *axis,
                        rate,
                        phase: phase as f32,
                    };
                    turning.start(draw);
                    if is_hour {
                        draw_bearing_top(host, draw, top);
                    }
                    let lighting = Lighting::Host(Some(WorldPose::turned(pos, *axis, here)));
                    animated |= draw_blocks(host, draw, key, blocks, None, lighting);
                    Turning::end(draw);
                }
                shown.animated = animated;
                if !animated {
                    draw.keep();
                }
            }
            Shape::Glide {
                blocks,
                origin,
                dir,
                offset,
                per_tick,
                since,
                clamp,
                rope,
                eased,
            } => {
                let (free, at) = glide_at(*offset, *per_tick, *since, *clamp, *eased, now);
                let shift = [0, 1, 2].map(|i| origin[i] + dir[i] * at);
                shown.drawn_at = Some([0, 1, 2].map(|i| f64::from(pos[i]) + f64::from(shift[i])));
                // Held at an end of its range, it doesn't move.
                let step = if at == free { *per_tick } else { 0.0 };
                let frame = view.as_ref().map(|view| Frame {
                    anchor: pos,
                    key,
                    view,
                    motion: Motion::Glide {
                        shift,
                        velocity: dir.map(|d| d * step),
                    },
                    now,
                    partial,
                    camera,
                    elevator: None,
                });
                draw.push();
                draw.translate(shift);
                draw_blocks(
                    host,
                    draw,
                    key,
                    blocks,
                    frame.as_ref(),
                    Lighting::Sampled(WorldPose::translated(pos, shift)),
                );
                draw.pop();
                // The magnet and rope down to it: another mod's pulley's own pair
                // (`register_rope_pulley`).
                if *rope {
                    let own = (!block.starts_with("create:"))
                        .then(|| super::ropes::pair_of(Some(block)))
                        .flatten();
                    shown.hung = Some(at);
                    draw_hanging(host, draw, None, at, true, own);
                }
            }
            Shape::Elevator {
                blocks,
                seen,
                target,
                ..
            } => {
                let e = &seen.e;
                let (y, origin) = elevator_at(seen, pos, draw.partial());
                shown.drawn_at = Some([0, 1, 2].map(|i| f64::from(pos[i]) + f64::from(origin[i])));
                let floors = super::lifts::floors_of(data);
                if floors != shown.floors {
                    shown.floors = floors;
                }
                let current = (seen.y() + f64::from(e.contact_y)).round() as i32;
                let elevator = actor_draw::ElevatorView {
                    floors: &shown.floors,
                    target: target.unwrap_or(current),
                    min_contact: e.min_contact,
                    max_contact: e.max_contact,
                };
                let frame = view.as_ref().map(|view| Frame {
                    anchor: pos,
                    key,
                    view,
                    motion: Motion::Glide {
                        shift: origin,
                        velocity: [0.0, (seen.between(1.0) - seen.between(0.0)) as f32, 0.0],
                    },
                    now,
                    partial,
                    camera,
                    elevator: Some(elevator),
                });
                draw.push();
                draw.translate(origin);
                draw_blocks(
                    host,
                    draw,
                    key,
                    blocks,
                    frame.as_ref(),
                    Lighting::Sampled(WorldPose::translated(pos, origin)),
                );
                draw.pop();
                // The magnet a block over its anchor, and the belt up to the pulley.
                let offset = (f64::from(pos[1]) - y - 1.0) as f32;
                let turn = if event.block == "create:elevator_pulley" {
                    facing_turn(host, event.state)
                } else {
                    180.0
                };
                shown.hung = Some(offset);
                draw_hanging(host, draw, Some(turn), offset, true, None);
            }
            // No block draws one.
            Shape::Cabin { .. } => {}
        }
    });
}

/// The channel a client's click on contraption controls riding a moving structure goes to
/// the server on: the hand that clicked (one byte, [`Press`]), the structure's key and
/// the block's offset in it, six ints, and on an elevator the height of the floor its controls
/// show when it is not the one called (`ElevatorTargetFloorPacket`).
pub const CONTROLS_CHANNEL: &str = "create:contraption_controls";

/// The hand that clicked (`ContraptionInteractionPacket.hand`), and whether its client left the
/// block's sound to the server (`moving_use::Sent::Unheard`): the byte a click starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Press {
    pub hand: Hand,
    pub unheard: bool,
}

impl From<Hand> for Press {
    fn from(hand: Hand) -> Self {
        Self {
            hand,
            unheard: false,
        }
    }
}

impl Press {
    fn encode(self) -> u8 {
        u8::from(self.hand == Hand::Off) | (u8::from(self.unheard) << 1)
    }

    fn decode(byte: u8) -> Option<Self> {
        (byte < 4).then_some(Self {
            hand: if byte & 1 == 0 { Hand::Main } else { Hand::Off },
            unheard: byte & 2 != 0,
        })
    }
}

/// The hand and the ints of a click.
fn click_ints(data: &[u8]) -> Option<(Press, Vec<i32>)> {
    let (&h, rest) = data.split_first()?;
    let press = Press::decode(h)?;
    let v = rest
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| i32::from_le_bytes(*b))
        .collect();
    Some((press, v))
}

/// A click sent on [`CONTROLS_CHANNEL`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Click {
    pub press: Press,
    pub anchor: [i32; 3],
    pub local: [i32; 3],
    /// An elevator's floor.
    pub target: Option<i32>,
}

/// Reads a click sent on [`CONTROLS_CHANNEL`].
pub fn decode_click(data: &[u8]) -> Option<Click> {
    let (press, v) = click_ints(data)?;
    let (anchor, local, target) = match v[..] {
        [a, b, c, x, y, z] => ([a, b, c], [x, y, z], None),
        [a, b, c, x, y, z, t] => ([a, b, c], [x, y, z], Some(t)),
        _ => return None,
    };
    Some(Click {
        press,
        anchor,
        local,
        target,
    })
}

/// Where a ray from `eye` to `target` enters the box from `min` to `max`, as a fraction of the
/// ray.
fn ray_box(eye: [f64; 3], target: [f64; 3], min: [f64; 3], max: [f64; 3]) -> Option<f64> {
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for i in 0..3 {
        let d = target[i] - eye[i];
        let (a, b) = (min[i], max[i]);
        if d.abs() < 1e-9 {
            if eye[i] < a || eye[i] > b {
                return None;
            }
            continue;
        }
        let (t0, t1) = ((a - eye[i]) / d, (b - eye[i]) / d);
        lo = lo.max(t0.min(t1));
        hi = hi.min(t0.max(t1));
        if lo > hi {
            return None;
        }
    }
    Some(lo)
}

/// Where the server finds a structure a client draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum On {
    /// By its key.
    Anchor,
    /// By the entity drawing it, a cart's contraption rider.
    Cart(u32),
    /// By the block clicked.
    Carriage(create_engine::train_controls::Target),
}

/// The block a client's ray meets on a structure it draws.
struct Picked {
    /// What it goes by (`Anchor`); a cart's or a carriage's, where its actors keep their state.
    key: [i32; 3],
    on: On,
    local: [i32; 3],
    /// Whether it is contraption controls.
    controls: bool,
    /// Where the ray meets it, from the block's corner in the structure's own frame.
    hit: [f64; 3],
    /// The structure's blocks by offset, as this client draws them.
    blocks: Vec<([i32; 3], BlockState)>,
}

/// [`nearest`] on a structure that is still there: one that came apart while its anchor was out
/// of sight was not drawn since, and goes now.
fn pick(host: &dyn ClientHost, controls_only: bool) -> Option<Picked> {
    let level = host.level(host.dimension());
    loop {
        let p = nearest(host, controls_only)?;
        let at = SHOWN.with_borrow(|s| s.get(&p.key).map(|x| (x.at, x.stand_in)));
        if p.on != On::Anchor
            || at.is_some_and(|at| still_holds(host, level, at, p.key))
            || !forget_shown(p.key)
        {
            return Some(p);
        }
    }
}

/// `ContraptionHandlerClient.getRayInputs`: a player who isn't a spectator, their eyes and where
/// their use click ends (`moving_use::ray_target`).
pub(crate) fn ray_inputs(
    host: &dyn ClientHost,
) -> Option<(crate::platform::PlayerRef, [f64; 3], [f64; 3])> {
    use crate::platform::CrosshairTarget;
    let (player, camera) = (host.local_player()?, host.camera()?);
    if player.is_spectator(host) == Some(true) {
        return None;
    }
    let reach = if player.is_creative(host) == Some(true) {
        5.0
    } else {
        4.5
    };
    let hit = host.crosshair_target().and_then(|t| match t {
        CrosshairTarget::Block { hit, .. } => Some(hit.point),
        CrosshairTarget::Entity { point, .. } => Some(point),
        _ => None,
    });
    // Out of first person the camera is away from the eyes, and from the front it looks back.
    let (eye, look) = if host.camera_type() == crate::platform::CameraType::FirstPerson {
        (camera.position, (camera.yaw, camera.pitch))
    } else {
        let body = player.entity();
        let [x, y, z] = body.position_at(host, camera.partial_tick)?;
        let [yaw, pitch] = body.rotation(host)?;
        ([x, y + body.eye_height(host)?, z], (yaw, pitch))
    };
    let target = create_engine::moving_use::ray_target(eye, look, reach, hit);
    Some((player, eye, target))
}

/// `rayTraceContraption`: the nearest block on a structure this client draws (gliding, turning, a
/// clock's hands, an elevator or a cart's) whose outline shape (`getShape`) the player's ray
/// (`ray_inputs`) meets, its ray turned back into the structure's own frame; with
/// `controls_only`, the nearest contraption controls block of an anchor's structure, as a whole
/// block.
fn nearest(host: &dyn ClientHost, controls_only: bool) -> Option<Picked> {
    let (player, eye, target) = ray_inputs(host)?;
    let level = player.level(host);
    let now = level.and_then(|l| l.game_time(host)).map(|t| t as f64);
    let mut best: Option<(f64, Picked)> = None;
    // The structure's blocks (offset 0 at `at`), met by the ray in its own frame.
    let mut consider =
        |key: [i32; 3], on: On, blocks: &[Drawn], at: [f64; 3], ray: ([f64; 3], [f64; 3])| {
            let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
            for b in blocks {
                for i in 0..3 {
                    lo[i] = lo[i].min(at[i] + f64::from(b.at[i]) - 16.0);
                    hi[i] = hi[i].max(at[i] + f64::from(b.at[i]) + 17.0);
                }
            }
            if ray_box(ray.0, ray.1, lo, hi).is_none() {
                return;
            }
            let mut found = None;
            for b in blocks.iter().filter(|b| !controls_only || is_controls(b)) {
                let min = [0, 1, 2].map(|i| at[i] + f64::from(b.at[i]));
                let boxes = if controls_only {
                    vec![[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]]
                } else {
                    let Some(level) = level else { continue };
                    let pos = min.map(|v| v.floor() as i32);
                    let kind = crate::platform::BlockShapeKind::Outline;
                    crate::glue::block_shape(level, host, b.state, pos, kind).unwrap_or_default()
                };
                for bx in boxes {
                    let lo = [0, 1, 2].map(|i| min[i] + bx[i]);
                    let hi = [0, 1, 2].map(|i| min[i] + bx[i + 3]);
                    if let Some(t) = ray_box(ray.0, ray.1, lo, hi)
                        && best.as_ref().is_none_or(|x| t < x.0)
                        && found
                            .as_ref()
                            .is_none_or(|x: &(f64, &Drawn, [f64; 3])| t < x.0)
                    {
                        let hit = [0, 1, 2].map(|i| ray.0[i] + (ray.1[i] - ray.0[i]) * t - min[i]);
                        found = Some((t, b, hit));
                    }
                }
            }
            if let Some((t, b, hit)) = found {
                best = Some((
                    t,
                    Picked {
                        key,
                        on,
                        local: b.at.map(|v| v.round() as i32),
                        controls: is_controls(b),
                        hit,
                        blocks: blocks
                            .iter()
                            .map(|b| (b.at.map(|v| v.round() as i32), b.state))
                            .collect(),
                    },
                ));
            }
        };
    // A turn by `angle` about `axis` through the anchor's centre, undone.
    let unturn = |anchor: [i32; 3], axis: Axis, angle: f32| {
        let c = anchor.map(|v| f64::from(v) + 0.5);
        move |p: [f64; 3]| {
            let r = [0, 1, 2].map(|i| p[i] - c[i]);
            let t = create_engine::actors::turn_vec(r, axis, -f64::from(angle));
            [0, 1, 2].map(|i| t[i] + c[i])
        }
    };
    SHOWN.with_borrow(|s| {
        for (key, shown) in s {
            let anchor = &shown.at;
            match (&shown.shape, shown.drawn_at, shown.turned) {
                (Shape::Glide { blocks, .. } | Shape::Elevator { blocks, .. }, Some(at), _) => {
                    consider(*key, On::Anchor, blocks, at, (eye, target));
                }
                (
                    Shape::Turn {
                        blocks,
                        axis,
                        angle,
                        since,
                        rpm,
                        limit,
                    },
                    _,
                    turned,
                ) => {
                    // Without actors its angle is drawn by `spin`: the angle now, as `submit`.
                    let Some((axis, angle)) = turned.or_else(|| {
                        let t = rpm * 0.3 * (now? - since) as f32;
                        let held = limit.map_or(t, |l| t.clamp(-l, l));
                        Some((axis_enum(*axis), (angle + held) % 360.0))
                    }) else {
                        continue;
                    };
                    let back = unturn(*anchor, axis, angle);
                    consider(
                        *key,
                        On::Anchor,
                        blocks,
                        anchor.map(f64::from),
                        (back(eye), back(target)),
                    );
                }
                (
                    Shape::Clock {
                        hour,
                        minute,
                        axis,
                        angles,
                        speeds,
                        since,
                    },
                    ..,
                ) => {
                    let Some(now) = now else { continue };
                    // Each hand at its own angle (`ClockworkContraption`: two structures).
                    for (blocks, angle, rate) in
                        [(hour, angles.0, speeds.0), (minute, angles.1, speeds.1)]
                    {
                        let here = (angle + rate * (now - since) as f32) % 360.0;
                        let back = unturn(*anchor, axis_enum(*axis), here);
                        consider(
                            *key,
                            On::Anchor,
                            blocks,
                            anchor.map(f64::from),
                            (back(eye), back(target)),
                        );
                    }
                }
                (
                    Shape::Cabin {
                        blocks,
                        between: Some((_, stands)),
                        ..
                    },
                    ..,
                ) => {
                    let partial = host.camera().map_or(0.0, |c| f64::from(c.partial_tick));
                    let pose = cabin_between(stands, partial);
                    let back = |p: [f64; 3]| {
                        let way = std::array::from_fn(|i| p[i] - pose.centre[i]);
                        create_engine::actors::unturn(way, &pose.turns).map(|v| v + 0.5)
                    };
                    let ray = (back(eye), back(target));
                    consider(*key, On::Anchor, blocks, [0.0; 3], ray);
                }
                _ => {}
            }
        }
    });
    if !controls_only {
        // A cart's structure, as `OrientedContraptionEntity.applyLocalTransforms` turns it about
        // its pivot (its anchor block's centre), undone.
        super::super::trains::for_each_cart(|id, anchor, pivot, turns, blocks| {
            let back = |p: [f64; 3]| {
                let mut v = [0, 1, 2].map(|i| p[i] - pivot[i]);
                for (axis, degrees) in turns {
                    v = create_engine::actors::turn_vec(v, axis_enum(*axis), -f64::from(*degrees));
                }
                v.map(|x| x + 0.5)
            };
            consider(
                anchor,
                On::Cart(id),
                blocks,
                [0.0; 3],
                (back(eye), back(target)),
            );
        });
    }
    best.map(|b| b.1)
}

/// The elevator drawn by `anchor`: its floors, the floor it is called to and the contacts it
/// reaches, and where its contact is now; None for any other structure.
fn elevator_of<R>(
    anchor: [i32; 3],
    f: impl FnOnce(actor_draw::ElevatorView<'_>, i32) -> R,
) -> Option<R> {
    SHOWN.with_borrow(|s| {
        let shown = s.get(&anchor)?;
        let Shape::Elevator { seen, target, .. } = &shown.shape else {
            return None;
        };
        let e = &seen.e;
        let current = (seen.y() + f64::from(e.contact_y)).round() as i32;
        let view = actor_draw::ElevatorView {
            floors: &shown.floors,
            target: target.unwrap_or(current),
            min_contact: e.min_contact,
            max_contact: e.max_contact,
        };
        Some(f(view, current))
    })
}

/// `ContraptionHandlerClient.rightClickingOnContraptionsGetsHandledLocally`: a use click whose
/// ray meets a block of a structure this client draws does nothing else. On contraption
/// controls it presses their button and goes to the server as a click on them
/// (`ContraptionControlsMovingInteraction`); on an elevator it asks for the floor the controls
/// show when that is not the one called (`elevatorInteraction`: the button pressed only then).
/// On a lever, a wooden door, trapdoor or fence gate it plays the block's sound here and goes to
/// the server, which changes the block ([`simple_click`]); on a deployer or a depot it goes to
/// the server, which swaps the stacks. A cart's structure's clicks go on [`CART_CHANNEL`].
pub fn use_key(
    host: &mut dyn ClientHost,
    event: &mut crate::platform::InteractionKeyMappingTriggeredEvent,
) -> crate::platform::Flow {
    use crate::platform::{Flow, InteractionKey};
    if event.key != InteractionKey::Use || event.cancelled {
        return Flow::Continue;
    }
    match pick(&*host, false) {
        Some(p) => use_picked(host, event, &p),
        None => Flow::Continue,
    }
}

/// [`use_key`] for the block `at` of a carriage, whose blocks are `blocks` as this client has them.
/// A click no block of any other structure answers still goes to the server: only it knows who
/// conducts or drives the train, and what a wrench picks.
pub(crate) fn use_carriage(
    host: &mut dyn ClientHost,
    event: &mut crate::platform::InteractionKeyMappingTriggeredEvent,
    at: create_engine::train_controls::Target,
    blocks: Vec<([i32; 3], BlockState)>,
) -> crate::platform::Flow {
    let state = blocks.iter().find(|(o, _)| *o == at.local).map(|b| b.1);
    let controls = state
        .and_then(|s| super::super::client_state(&*host, s))
        .is_some_and(|(b, _)| b == Block::ContraptionControls);
    let p = Picked {
        key: super::super::trains::carriage_anchor(at.train, usize::from(at.car)),
        on: On::Carriage(at),
        local: at.local,
        controls,
        hit: [0.5; 3],
        blocks,
    };
    use_picked(host, event, &p)
}

fn use_picked(
    host: &mut dyn ClientHost,
    event: &mut crate::platform::InteractionKeyMappingTriggeredEvent,
    p: &Picked,
) -> crate::platform::Flow {
    use crate::platform::Flow;
    use create_engine::moving_use::{ClientClick, Sent};
    let hand = event.hand;
    event.cancelled = true;
    let send = |host: &mut dyn ClientHost, unheard: bool, extra: Option<i32>| {
        let (channel, ints): (&str, Vec<i32>) = match p.on {
            On::Carriage(at) => {
                return super::super::trains::send_click(host, at, unheard);
            }
            On::Cart(id) => (
                CART_CHANNEL,
                std::iter::once(id as i32).chain(p.local).collect(),
            ),
            On::Anchor => (
                CONTROLS_CHANNEL,
                p.key.iter().chain(&p.local).copied().chain(extra).collect(),
            ),
        };
        let data: Vec<u8> = std::iter::once(Press { hand, unheard }.encode())
            .chain(ints.iter().flat_map(|v| v.to_le_bytes()))
            .collect();
        super::super::net::send_to_server(host, channel, &data);
    };
    if !p.controls {
        event.swing_hand = false;
        let state = p.blocks.iter().find(|(o, _)| *o == p.local).map(|b| b.1);
        let me = host.local_player().map(|me| me.entity());
        let held = me.and_then(|me| {
            crate::glue::owned::OwnedEquipment::hand_item(host.living(me)?, &*host, hand)
        });
        let item = held.map(|s| crate::glue::processing::stacks::id(&*host, &s));
        let simple = simple_click(&*host, p.local, &p.blocks);
        let click = ClientClick {
            item_use: item
                .as_deref()
                .is_some_and(|i| crate::api::contraptions::use_callback(i).is_some()),
            seat: state.is_some_and(|s| super::moving_seats::is_seat(&*host, s)),
            wrench: item
                .as_deref()
                .is_some_and(crate::glue::items::is_wrench_id),
            rides: me.is_none_or(|me| me.vehicle(&*host).is_some()),
            addon: state.is_some_and(|s| super::addon::of(&*host, s).interaction.is_some()),
            kind: interactor_of(&*host, p.local, &p.blocks),
            changes: simple.is_some(),
            opens: state.is_some_and(|s| super::mounted_menu::takes_click(&*host, s)),
        };
        let carriage = matches!(p.on, On::Carriage(_)).then_some(Sent::Plain);
        let Some(sent) = click.sent().or(carriage) else {
            return Flow::Cancel;
        };
        if sent == Sent::Heard
            && let Some((sound, pitch)) = simple.and_then(|o| o.sound)
            && let Some(feet) = me.and_then(|me| me.position(&*host))
        {
            let roll = CLICK_RNG.with_borrow_mut(|r| r.next_float());
            let at = feet.map(|v| v.floor() + 0.5);
            let play =
                crate::platform::SoundPlay::at(sound, crate::platform::SoundSource::Blocks, at)
                    .with_volume(create_engine::moving_use::VOLUME)
                    .with_pitch(pitch.value(roll));
            host.play_local_sound(&play, 0);
        }
        send(host, sent == Sent::Unheard, None);
        return Flow::Cancel;
    }
    let elevator = (p.on == On::Anchor)
        .then(|| {
            elevator_of(p.key, |view, _| {
                actor_draw::with_controls(p.key, p.local, |a| {
                    let sel = view.select(&mut a.index);
                    (sel.target_y != view.target).then(|| {
                        a.press();
                        sel.target_y
                    })
                })
            })
        })
        .flatten();
    match elevator {
        Some(Some(y)) => send(host, false, Some(y)),
        Some(None) => send(host, false, None),
        None => {
            actor_draw::with_controls(p.key, p.local, |a| a.press());
            send(host, false, None);
        }
    }
    event.swing_hand = true;
    Flow::Cancel
}

/// The `MovingInteractionBehaviour` of the block at `local` among `blocks`.
fn interactor_of(
    host: &dyn Host,
    local: [i32; 3],
    blocks: &[([i32; 3], BlockState)],
) -> Option<create_engine::moving_use::Interactor> {
    let state = blocks.iter().find(|(o, _)| *o == local)?.1;
    let text = host.block_state_string(state)?;
    let (name, _) = states::split(&text);
    let block = super::super::client_state(host, state).map(|(b, _)| b);
    create_engine::moving_use::interactor(name, block, |tag| {
        crate::glue::block_in_tag(host.tags(), state.block(), tag) == Some(true)
    })
}

/// The channel a client's click on a block of a cart's structure goes to the server on: the
/// hand that clicked (one byte), the cart's contraption rider's entity id and the block's offset
/// in its structure, four ints.
pub const CART_CHANNEL: &str = "create:cart_contraption_click";

/// A cart click's hand, rider and offset.
pub fn decode_cart_click(data: &[u8]) -> Option<(Press, u32, [i32; 3])> {
    let (press, v) = click_ints(data)?;
    match v[..] {
        [id, x, y, z] => Some((press, id as u32, [x, y, z])),
        _ => None,
    }
}

thread_local! {
    /// This client's random for the clicks' sound pitches.
    static CLICK_RNG: RefCell<create_engine::processing::Rng> =
        RefCell::new(create_engine::processing::Rng::new(0x5eed_c11c));
}

/// A block's id and its state's properties.
type Named = (String, Vec<(String, String)>);

/// `MovingInteractionBehaviour` for the block at `local` of a structure whose blocks are
/// `blocks`, by offset: what a click on a lever, a wooden door, trapdoor or fence gate does
/// (`AllInteractionBehaviours`), None for any other block or no change.
pub(crate) fn simple_click(
    host: &dyn Host,
    local: [i32; 3],
    blocks: &[([i32; 3], BlockState)],
) -> Option<create_engine::moving_use::Outcome> {
    use create_engine::moving_use::{self as mu, Moving};
    let state = blocks.iter().find(|(o, _)| *o == local)?.1;
    let read = |s: BlockState| {
        let text = host.block_state_string(s)?;
        let (name, props) = states::split(&text);
        let props: Vec<(String, String)> = props
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        Some((name.to_owned(), props))
    };
    let (name, _) = read(state)?;
    let kind = mu::simple(&name, |tag| {
        crate::glue::block_in_tag(host.tags(), state.block(), tag) == Some(true)
    })?;
    let parsed: HashMap<[i32; 3], Named> = blocks
        .iter()
        .filter(|(o, _)| (0..3).all(|i| (o[i] - local[i]).abs() <= 1))
        .filter_map(|(o, s)| Some((*o, read(*s)?)))
        .collect();
    let block = |p: [i32; 3]| {
        parsed.get(&p).map(|(n, props)| Moving {
            name: n,
            props: props.as_slice(),
        })
    };
    mu::click(kind, local, &block)
}

/// The block at offset `local` of the structure `anchor` draws is now `text`: its
/// clients draw it so (`setContraptionBlockData`, which sends the new block to them). A clock's
/// minute hand is its second list.
pub(super) fn restate(lv: &mut ServerLevel<'_>, anchor: Anchor, local: [i32; 3], text: &str) {
    tell(lv, anchor, |told| {
        if let Some(Tag::Compound(c)) = told.get_mut(&KEY.into()) {
            restate_in(c, local, text);
        }
    });
}

fn restate_in(c: &mut Compound, local: [i32; 3], text: &str) {
    let found = ["", "2"].into_iter().find_map(|suffix| {
        let Some(Tag::IntArray(at)) = c.get(&format!("Blocks{suffix}").as_str().into()) else {
            return None;
        };
        Some((suffix, at.chunks(3).position(|o| o == local)?))
    });
    let Some((suffix, i)) = found else {
        return;
    };
    let Some(Tag::List(list)) = c.get_mut(&format!("States{suffix}").as_str().into()) else {
        return;
    };
    let Some(slot) = list.get_mut(i) else {
        return;
    };
    *slot = Tag::String(text.into());
    c.insert(
        "Rev".into(),
        Tag::Int(REVISION.fetch_add(1, Ordering::Relaxed)),
    );
}

/// What the block entities of the contraption `anchor` draws hold changed: its clients draw them
/// anew (`Contraption.updateTags`).
pub(super) fn reshow_entities(lv: &mut ServerLevel<'_>, anchor: Anchor) {
    let shown = super::actors::shown_entities(lv, anchor.key);
    tell(lv, anchor, |told| {
        if let Some(Tag::Compound(c)) = told.get_mut(&KEY.into()) {
            reshow_in(c, shown);
        }
    });
}

fn reshow_in(c: &mut Compound, mut shown: HashMap<[i32; 3], Compound>) {
    for suffix in ["", "2"] {
        let Some(Tag::IntArray(at)) = c.get(&format!("Blocks{suffix}").as_str().into()) else {
            continue;
        };
        let list: Vec<Tag> = at
            .chunks(3)
            .map(|o| {
                let o = [o[0], o[1], o[2]];
                Tag::Compound(shown.remove(&o).unwrap_or_default())
            })
            .collect();
        c.insert(format!("Entities{suffix}").as_str().into(), Tag::List(list));
    }
    c.insert(
        "Rev".into(),
        Tag::Int(REVISION.fetch_add(1, Ordering::Relaxed)),
    );
}

/// `ElevatorControlsHandler.onScroll`: scrolling while the player's ray meets the button of an
/// elevator's contraption controls (`ElevatorControlsSlot.testHit`: within .85 of the slot's
/// scale of the button's middle) picks the floor above or below for them to show (a click
/// calls it), with the value scroll's click, higher toward the top floor.
pub fn scroll(host: &mut dyn ClientHost, delta: f64) -> bool {
    if delta == 0.0 {
        return false;
    }
    let Some(p) = pick(&*host, true) else {
        return false;
    };
    let Some(facing) = SHOWN.with_borrow(|s| {
        let shown = s.get(&p.key)?;
        let Shape::Elevator { blocks, .. } = &shown.shape else {
            return None;
        };
        blocks
            .iter()
            .find(|b| is_controls(b) && b.at.map(|v| v.round() as i32) == p.local)
            .and_then(|b| b.create.and_then(|(_, i)| i.facing))
    }) else {
        return false;
    };
    // `ControlsSlot.getLocalOffset`: (8, 14, 5.5) px turned to the controls' facing.
    let yaw = f64::from(create_engine::display::horizontal_angle(facing));
    let v =
        create_engine::actors::turn_vec([0.0, 14.0 / 16.0 - 0.5, 5.5 / 16.0 - 0.5], Axis::Y, yaw);
    let offset = [v[0] + 0.5, v[1] + 0.5, v[2] + 0.5];
    let d: f64 = (0..3).map(|i| (p.hit[i] - offset[i]).powi(2)).sum();
    if d.sqrt() >= 0.508 * 0.85 {
        return false;
    }
    let step = if delta > 0.0 {
        delta.ceil()
    } else {
        delta.floor()
    } as i32;
    let moved = elevator_of(p.key, |view, _| {
        actor_draw::with_controls(p.key, p.local, |a| {
            let prev = a.index;
            a.index += step;
            view.select(&mut a.index);
            (prev != a.index && !view.floors.is_empty())
                .then(|| a.index as f32 / view.floors.len() as f32)
        })
    })
    .flatten();
    if let Some(f) = moved {
        let pitch = 1.0 + (1.5 - 1.0) * f;
        let at = SHOWN.with_borrow(|s| s.get(&p.key).and_then(|x| x.drawn_at));
        if let Some(at) = at {
            let point = [0, 1, 2].map(|i| (at[i] + f64::from(p.local[i]) + p.hit[i]).floor() + 0.5);
            for (id, volume, pitch) in
                create_engine::sound::entry(&create_engine::sound::SCROLL_VALUE, 1.0, pitch)
            {
                let source = crate::platform::SoundSource::Players;
                let sound = crate::platform::SoundPlay::at(id, source, point)
                    .with_volume(volume)
                    .with_pitch(pitch);
                host.play_local_sound(&sound, 0);
            }
        }
    }
    true
}

thread_local! {
    static HANGING: RefCell<Option<[Option<BlockKey>; 2]>> = const { RefCell::new(None) };
}

/// `AbstractPulleyRenderer.renderSafe` (a rope pulley's: `turn` none) and
/// `ElevatorPulleyRenderer.renderSafe` (an elevator's, turned `turn` degrees about up): the
/// magnet (or its half near the pulley) `offset` blocks down while running or at 0, the rope's
/// (or belt's) half under the pulley, and while running the rope down to the magnet. `own`:
/// another mod's pulley's rope and magnet blocks, drawn in place of Create's; Create's half
/// rope and half magnet are Create's look, so near the pulley none is drawn for them.
fn draw_hanging(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    turn: Option<f32>,
    offset: f32,
    running: bool,
    own: Option<(&str, &str)>,
) {
    let [rope, magnet] = match own {
        Some((r, m)) => [r, m].map(|b| host.block_state_id(b).map(|s| s.block())),
        None => HANGING.with_borrow_mut(|h| {
            *h.get_or_insert_with(|| {
                ["create:rope", "create:pulley_magnet"]
                    .map(|b| host.block_state_id(b).map(|s| s.block()))
            })
        }),
    };
    let at = |draw: &mut dyn BlockEntityDrawContext, key: Option<BlockKey>, down: f32| {
        let Some(key) = key else {
            return;
        };
        // The rope and magnet blocks have no facing; the partials are drawn as written.
        let props: &[(&str, &str)] = if Some(key) == rope || Some(key) == magnet {
            &[]
        } else {
            &[("facing", "up")]
        };
        draw.push();
        draw.translate([0.0, -down, 0.0]);
        if let Some(a) = turn {
            draw.rotate_about([0.0, 1.0, 0.0], a, [0.5; 3]);
        }
        draw_block(host, draw, key, props);
        draw.pop();
    };
    let part = states::partial;
    let f = offset % 1.0;
    let nudge = if f > 0.75 { f - 1.0 } else { f };
    match turn {
        None => {
            if running || offset == 0.0 {
                let m = if offset > 0.25 {
                    magnet
                } else if own.is_none() {
                    part("part_rope_half_magnet")
                } else {
                    None
                };
                at(draw, m, offset);
            }
            if own.is_none() && offset > 0.75 && !(0.25..=0.75).contains(&f) {
                at(draw, part("part_rope_half"), nudge);
            }
            if running {
                let mut i = 0;
                while (i as f32) < offset - 1.25 && i < 512 {
                    at(draw, rope, offset - i as f32 - 1.0);
                    i += 1;
                }
            }
        }
        Some(_) => {
            if running || offset == 0.0 {
                at(draw, part("part_elevator_magnet"), offset);
            }
            if offset == 0.0 {
                return;
            }
            if !(0.25..=0.75).contains(&f) {
                at(draw, part("part_elevator_belt_half"), nudge);
            }
            if running {
                let mut i = 0;
                while (i as f32) < offset - 0.25 && i < 512 {
                    at(draw, part("part_elevator_belt"), offset - i as f32);
                    i += 1;
                }
            }
        }
    }
}

/// A rope or elevator pulley at rest draws what hangs from it (`PULLEY_REST`): Create's rope
/// and magnet, or a registered addon pulley's own pair (`register_rope_pulley`). A pulley whose
/// family is no longer registered draws nothing, as it puts back nothing.
fn draw_resting(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) {
    let (elevator, own) = match event.block {
        "create:rope_pulley" => (false, None),
        "create:elevator_pulley" => (true, None),
        block if block.starts_with("create:") => return,
        block => match super::ropes::pair_of(Some(block)) {
            Some(pair) => (false, Some(pair)),
            None => return,
        },
    };
    let offset = resting(event.entity.nbt()) as f32;
    let turn = elevator.then(|| facing_turn(host, event.state));
    draw_hanging(host, event.draw, turn, offset, false, own);
}

/// An elevator pulley's turn by its state's facing.
fn facing_turn(host: &dyn ClientHost, state: crate::platform::BlockState) -> f32 {
    let facing = host
        .block_state_string(state)
        .and_then(|t| {
            let (_, props) = states::split(&t);
            props
                .iter()
                .find(|(k, _)| *k == "facing")
                .map(|(_, v)| match *v {
                    "south" => Dir::South,
                    "west" => Dir::West,
                    "east" => Dir::East,
                    _ => Dir::North,
                })
        })
        .unwrap_or(Dir::North);
    elevator_turn(facing)
}

/// `180 + AngleHelper.horizontalAngle(facing)`.
pub(super) fn elevator_turn(facing: Dir) -> f32 {
    180.0 + create_engine::decor::horizontal_angle(facing)
}

/// Draws the structures the block entity at `event.pos` tells of under `KEY`, as an addon
/// hinge's part does: its own structure is at its position, and one no longer told of is
/// forgotten when the server has cleared the key. One that rides draws none, as [`submit_anchor`].
pub(super) fn submit_hinge(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) -> bool {
    if carries() {
        return false;
    }
    let pos = event.pos;
    let ones: Vec<([i32; 3], Compound, Compound)> = structures(pos, event.entity.nbt())
        .map(|(key, data, c)| (key, data.clone(), c.clone()))
        .collect();
    let mut own = false;
    for (key, data, c) in &ones {
        own |= *key == pos;
        submit(host, event, (*key, data, c), None);
    }
    if !own {
        forget_shown(pos);
    }
    own
}

/// Remembers that a block entity at `dim`/`pos` came with a structure to draw, so the next
/// level tick hides it when no engine anchor holds it (an addon hinge's part uses this).
pub(super) fn note_loaded(dim: usize, pos: [i32; 3]) {
    LOADED.with_borrow_mut(|l| l.push((dim, pos)));
}

/// Draws the structures the block entity of `event` is the anchor of, its bearing's top and its
/// rope coil. One that rides a structure itself has none, and is drawn while [`SHOWN`] is taken.
fn submit_anchor(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) {
    if carries() {
        return;
    }
    let top = match event.block {
        "create:mechanical_bearing" | "create:windmill_bearing" | "create:clockwork_bearing" => {
            super::super::client_state(host, event.state)
                .and_then(|(block, info)| Some((block, client::bearing_top(block, info.facing?)?)))
        }
        _ => None,
    };
    let entity = event.entity;
    let data = entity.nbt();
    let mut own = false;
    for one in structures(event.pos, data) {
        own |= one.0 == event.pos;
        submit(host, event, one, top);
    }
    if event.block == "create:gantry_shaft" {
        forget_landed(event.pos, data);
    }
    let hung = SHOWN.with_borrow(|s| s.get(&event.pos).and_then(|s| s.hung));
    let hung = hung.unwrap_or_else(|| resting(data) as f32);
    crate::glue::scrolled::draw_coil(host, event, hung);
    if !own {
        draw_bearing_top(host, event.draw, top);
        if !forget_shown(event.pos) {
            draw_resting(host, event);
        }
    }
}

/// The part every Create block entity carries that draws a structure its block anchors.
struct StructurePart;

#[crate::platform::sunrise_part]
impl BlockPart for StructurePart {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for StructurePart {
    /// An anchor came back with a structure in its data: the level tick looks whether it runs.
    fn block_entity_on_load(&self, event: &mut BlockEntityOnLoadEvent<'_>) {
        let Some((entity, host)) = crate::glue::loaded_entity(&mut event.subject) else {
            return;
        };
        let (Some(level), Some(pos)) = (entity.level(&*host), entity.position(&*host)) else {
            return;
        };
        // Belts load by the thousand and carry nothing: their data, a copy each, isn't read.
        let segment = |id| with_world(|w| w.table.belt_segment(id)).flatten();
        let state = level.block_state(&*host, pos).and_then(states::id);
        if state.and_then(segment).is_some() {
            return;
        }
        if !(entity.data(&*host)).is_some_and(|data| holds_structure(&data)) {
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

    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        if let Some(mut event) = crate::glue::Submit::of(event) {
            submit_anchor(host, &mut event);
        }
    }

    /// A structure is drawn wherever it moves to: never culled.
    fn block_entity_render_bounding_box(
        &self,
        _host: &dyn ClientHost,
        event: &mut BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        if holds_structure(event.entity.nbt()) {
            *event.bounds = [
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
                f32::INFINITY,
                f32::INFINITY,
                f32::INFINITY,
            ];
        }
    }

    fn block_entity_view_distance(
        &self,
        _host: &dyn ClientHost,
        event: &mut BlockEntityViewDistanceEvent<'_>,
    ) {
        if matches!(
            event.block,
            "create:mechanical_bearing"
                | "create:windmill_bearing"
                | "create:clockwork_bearing"
                | "create:mechanical_piston"
                | "create:sticky_mechanical_piston"
                | "create:rope_pulley"
                | "create:elevator_pulley"
                | "create:gantry_shaft"
        ) || super::ropes::pair_of(Some(event.block)).is_some()
        {
            event.distance = event.distance.max(VIEW_DISTANCE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_too_far_from_its_anchor_is_not_drawn() {
        use crate::glue::trains::test_server::{BARREL, TestServer, isolated_assembly};
        isolated_assembly(
            "glue::contraptions::draw::tests::a_block_too_far_from_its_anchor_is_not_drawn",
            || {
                let (s, _world) = TestServer::with_create(&[(BARREL, 0)], &[]);
                let text = || Tag::String(BARREL.into());
                let c = Compound::from([
                    (
                        "Blocks".into(),
                        Tag::IntArray(vec![0, 1, 0, 0, i32::MIN, 0]),
                    ),
                    ("States".into(), Tag::List(vec![text(), text()])),
                ]);
                let drawn = drawn_blocks(&s, &c, "");
                assert_eq!(drawn.len(), 1);
            },
        );
    }

    /// A carried pot stands though nothing is known of its block entity.
    #[test]
    fn a_carried_pot_is_drawn() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::contraptions::draw::tests::a_carried_pot_is_drawn",
            || {
                let (s, _world) = TestServer::with_extra_states(&[], &[(POT, 0)], |r| {
                    r.block_key(POT);
                });
                let c = Compound::from([
                    ("Blocks".into(), Tag::IntArray(vec![0, 1, 0])),
                    ("States".into(), Tag::List(vec![Tag::String(POT.into())])),
                ]);
                let entity = drawn_blocks(&s, &c, "")[0].entity.clone().unwrap();
                assert_eq!(entity.get(&"id".into()), Some(&Tag::String(POT.into())));
            },
        );
    }

    /// A client keeps a structure while its anchor holds one, forgets it with a broken anchor,
    /// and lets no click meet one that came apart out of sight.
    #[test]
    fn a_structure_goes_from_the_client_with_its_anchor() {
        use crate::glue::trains::test_server::{BARREL, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::draw::tests::a_structure_goes_from_the_client_with_its_anchor",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let anchors @ [held, put_down, broken] = [[0, 70, 0], [4, 70, 0], [8, 70, 0]];
                    for pos in anchors {
                        s.place(pos, BARREL);
                        s.fake.level.block_entity(pos);
                        let data = Compound::from([(KEY.into(), Tag::Compound(Compound::new()))]);
                        s.entity_data.insert(pos, data);
                        let shape = Shape::Glide {
                            blocks: Vec::new(),
                            origin: [0.0; 3],
                            dir: [0.0, -1.0, 0.0],
                            offset: 0.0,
                            per_tick: 0.0,
                            since: 0.0,
                            clamp: None,
                            rope: false,
                            eased: Eased::default(),
                        };
                        let shown = Shown {
                            at: pos,
                            rev: 1,
                            shape,
                            drawn_at: None,
                            hung: None,
                            turned: None,
                            spun: Vec::new(),
                            animated: false,
                            floors: Vec::new(),
                            synced: None,
                            carries_board: false,
                            view: None,
                            stand_in: None,
                        };
                        SHOWN.with_borrow_mut(|m| m.insert(pos, shown));
                    }
                    let shown = || {
                        let mut all: Vec<_> = SHOWN.with_borrow(|m| m.keys().copied().collect());
                        all.sort();
                        all
                    };
                    let level = Some(s.level().level);
                    forget_gone(&s, level);
                    assert_eq!(shown(), anchors);
                    s.entity_data.insert(put_down, Compound::new());
                    s.fake.level.remove_block_entity(broken);
                    forget_gone(&s, level);
                    assert_eq!(shown(), [held, put_down]);
                    assert!(still_holds(&s, level, (held, None), held));
                    assert!(!still_holds(&s, level, (put_down, None), put_down));
                    s.unloaded.insert([held[0] >> 4, held[2] >> 4]);
                    s.fake.level.remove_block_entity(held);
                    SHOWN.with_borrow_mut(|m| m.get_mut(&held).unwrap().stand_in = Some(7));
                    forget_gone(&s, level);
                    assert_eq!(shown(), [held, put_down], "its stand-in is here");
                    assert!(still_holds(&s, level, (held, Some(7)), held));
                    assert!(!still_holds(&s, level, (held, None), held));
                    SHOWN.with_borrow_mut(|m| m.get_mut(&held).unwrap().stand_in = None);
                    forget_gone(&s, level);
                    assert_eq!(shown(), [put_down], "it left with its stand-in");
                });
            },
        );
    }

    #[test]
    fn a_click_carries_the_hand_that_clicked() {
        let unheard = Press {
            hand: Hand::Off,
            unheard: true,
        };
        let ints = |press: Press, v: &[i32]| -> Vec<u8> {
            std::iter::once(press.encode())
                .chain(v.iter().flat_map(|i| i.to_le_bytes()))
                .collect()
        };
        assert_eq!(
            decode_click(&ints(Hand::Off.into(), &[1, 2, 3, 0, 1, 0])),
            Some(Click {
                press: Hand::Off.into(),
                anchor: [1, 2, 3],
                local: [0, 1, 0],
                target: None
            })
        );
        assert_eq!(
            decode_click(&ints(Hand::Main.into(), &[1, 2, 3, 0, 1, 0, 70])),
            Some(Click {
                press: Hand::Main.into(),
                anchor: [1, 2, 3],
                local: [0, 1, 0],
                target: Some(70)
            })
        );
        assert_eq!(
            decode_cart_click(&ints(unheard, &[9, 0, 0, 1])),
            Some((unheard, 9, [0, 0, 1]))
        );
        assert_eq!(decode_click(&[4, 0, 0, 0, 0]), None);
        assert_eq!(decode_cart_click(&[]), None);
    }

    /// Gantries from one block, on one shaft or on two, are each told of and drawn apart: one
    /// that lands takes nothing of another's with it, nor does what an older version told of one
    /// under the shaft's own.
    #[test]
    fn gantries_on_one_shaft_are_told_of_apart() {
        use crate::glue::trains::test_server::{BARREL, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::draw::tests::gantries_on_one_shaft_are_told_of_apart",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let at = [0, 70, 0];
                    s.place(at, BARREL);
                    s.fake.level.block_entity(at);
                    s.entity_data.insert(at, Compound::new());
                    let [a, b] = [1, 2].map(|n| Anchor {
                        at,
                        key: create_engine::gantry::key([0, 71, 0], n),
                    });
                    let keys = |s: &TestServer| {
                        let data = s.entity_data.get(&at).cloned().unwrap_or_default();
                        let mut keys: Vec<_> = structures(at, &data).map(|x| x.0).collect();
                        keys.sort();
                        keys
                    };
                    for one in [a, b, at.into()] {
                        write(&mut s.level(), one, Compound::new());
                    }
                    assert_eq!(keys(&s), [at, a.key, b.key]);
                    assert_eq!(slot_key(&slot_name([-1, 4167, -30])), Some([-1, 4167, -30]));
                    hide(&mut s.level(), a);
                    assert_eq!(keys(&s), [at, b.key]);
                    LOADED.with_borrow_mut(|l| l.push((0, at)));
                    Drawing.level_tick(&mut s.level());
                    assert!(keys(&s).is_empty(), "neither runs");
                });
            },
        );
    }

    #[test]
    fn a_limited_turn_or_linear_motion_is_not_kept() {
        let with = |kind: i32, limit: Option<f32>| {
            let mut c = Compound::from([("Kind".into(), Tag::Int(kind))]);
            if let Some(limit) = limit {
                c.insert("Limit".into(), float(limit));
            }
            c
        };
        assert!(!redraws_each_frame(&with(TURN, None)));
        assert!(redraws_each_frame(&with(TURN, Some(45.0))));
        assert!(redraws_each_frame(&with(TURN, Some(0.0))));
        assert!(!redraws_each_frame(&with(CLOCK, None)));
        assert!(redraws_each_frame(&with(GLIDE, None)));
        assert!(redraws_each_frame(&with(ELEVATOR, None)));
        assert!(!redraws_each_frame(&Compound::new()));
    }
}

#[cfg(test)]
mod world_light_tests {
    use super::WorldPose;

    #[test]
    fn lighting_follows_rotated_block_centres() {
        let p = WorldPose::turned([10, 64, -10], [0.0, 1.0, 0.0], 90.0);
        assert_eq!(p.cell([2.0, 0.0, 0.0]), [10, 64, -12]);
        assert_eq!(p.cell([-2.0, 0.0, 0.0]), [10, 64, -8]);
    }

    /// Far from the origin an absolute `f32` centre rounds into the next cell.
    #[test]
    fn lighting_keeps_its_cell_far_from_the_origin() {
        let p = WorldPose::translated([8_388_609, 64, -8_388_609], [0.0; 3]);
        assert_eq!(p.cell([0.0; 3]), [8_388_609, 64, -8_388_609]);
        let t = WorldPose::turned([8_388_609, 64, 0], [0.0, 1.0, 0.0], 90.0);
        assert_eq!(t.cell([2.0, 0.0, 0.0]), [8_388_609, 64, -2]);
    }

    #[test]
    fn lighting_follows_fractional_translation_and_negative_cells() {
        let p = WorldPose::translated([0, 64, 0], [-1.1, -3.2, 0.0]);
        assert_eq!(p.cell([0.0; 3]), [-1, 61, 0]);
        assert_eq!(p.cell([4.0, 1.0, -2.0]), [3, 62, -2]);
    }
}

#[cfg(test)]
mod click_tests {
    use super::*;
    use crate::platform::__private::game::BackendRefOf;
    use crate::platform::{
        BackendRef, Camera, CameraType, CrosshairTarget, EntityRef, PlayerRef, prelude::*,
    };

    struct Client(PlayerRef, Option<CrosshairTarget>, CameraType);

    crate::platform::__mod_api_impl_host_areas!(Client);
    crate::platform::__mod_api_impl_client_host_areas!(Client, except(client_view, menus));
    crate::platform::__mod_api_impl_backend_areas!(
        Client,
        except(entity_position, entity_sight, player_modes)
    );
    impl crate::platform::Host for Client {
        fn backend(&self) -> Option<BackendRef<'_>> {
            Some(BackendRef::of(self))
        }
    }
    impl crate::platform::Backend for Client {}
    impl EntityPositionBackend for Client {
        fn entity_position(&self, _: EntityRef) -> Option<[f64; 3]> {
            Some([0.5, 68.0, 8.5])
        }
        fn entity_previous_position(&self, _: EntityRef) -> Option<[f64; 3]> {
            Some([0.5, 64.0, 8.5])
        }
        fn entity_rotation(&self, _: EntityRef) -> Option<[f32; 2]> {
            Some([180.0, 0.0])
        }
    }
    impl PlayerModesBackend for Client {
        fn player_is_spectator(&self, _: PlayerRef) -> Option<bool> {
            Some(false)
        }
        fn player_is_creative(&self, _: PlayerRef) -> Option<bool> {
            Some(false)
        }
    }
    impl EntitySightBackend for Client {
        fn entity_eye_height(&self, _: EntityRef) -> Option<f64> {
            Some(1.5)
        }
    }
    impl ClientHost for Client {}
    impl MenusClientHost for Client {
        fn local_player(&self) -> Option<PlayerRef> {
            Some(self.0)
        }
    }
    impl ClientViewClientHost for Client {
        fn camera(&self) -> Option<Camera> {
            Some(Camera {
                position: [0.5, 71.5, 0.5],
                eye_height: 1.62,
                partial_tick: 0.0,
                yaw: 0.0,
                pitch: 0.0,
                roll: 0.0,
                fov_degrees: 70.0,
                near: 0.05,
                far: 128.0,
                view: [0.0; 16],
                projection: [0.0; 16],
                dimension: "minecraft:overworld".into(),
            })
        }
        fn crosshair_target(&self) -> Option<CrosshairTarget> {
            self.1
        }
        fn camera_type(&self) -> CameraType {
            self.2
        }
    }

    #[test]
    fn a_click_comes_from_the_eyes_out_of_first_person() {
        let mut fake = crate::platform::testing::FakeHost::new();
        fake.join(1, 1);
        let player = fake.player(1).unwrap();
        for view in [CameraType::ThirdPersonBack, CameraType::ThirdPersonFront] {
            let (_, eye, end) = ray_inputs(&Client(player, None, view)).unwrap();
            assert_eq!((eye, end[2]), ([0.5, 65.5, 8.5], 4.0));
        }
    }

    /// Issue #956: someone standing behind a chest on a moving structure does not stop the click
    /// on the chest; it ends at them.
    #[test]
    fn a_click_ends_at_the_entity_under_the_crosshair() {
        let mut fake = crate::platform::testing::FakeHost::new();
        fake.join(1, 1);
        let player = fake.player(1).unwrap();
        let end = |target| {
            let client = Client(player, target, CameraType::FirstPerson);
            ray_inputs(&client).unwrap().2[2]
        };
        assert_eq!(end(None), 5.0);
        let behind = CrosshairTarget::Entity {
            entity: player.entity(),
            point: [0.5, 71.5, 3.0],
        };
        assert_eq!(end(Some(behind)), 3.0);
    }
}

#[cfg(test)]
mod carried_draw_tests {
    use super::*;
    use crate::glue::contraptions::recorded::Recorder;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    crate::platform::__mod_api_impl_client_host_areas!(
        TestServer,
        except(
            client_input,
            client_render,
            client_text,
            client_view,
            config,
            draw,
            effects,
            item_particles,
            menus,
            payloads,
            screens,
            services
        )
    );
    impl ClientHost for TestServer {
        fn client_backend_mut(&mut self) -> Option<crate::platform::ClientBackendMutRef<'_>> {
            use crate::platform::__private::game::ClientBackendMutRefOf as _;
            Some(crate::platform::ClientBackendMutRef::of(self))
        }
    }

    fn rider(state: BlockState, nbt: Compound) -> Arc<SceneBlockEntity> {
        let id = crate::platform::Identifier::parse("test:kind").unwrap();
        let fields = crate::platform::item::containers::ModBlockEntityFields {
            nbt,
            ..Default::default()
        };
        Arc::new(SceneBlockEntity::new(id, state, fields))
    }

    const DOOR: states::tests::Props = &[
        ("facing", &["north", "south", "west", "east"]),
        ("half", &["upper", "lower"]),
        ("hinge", &["left", "right"]),
        ("open", &["true", "false"]),
        ("powered", &["true", "false"]),
        ("visible", &["true", "false"]),
    ];

    #[test]
    fn a_client_that_comes_upon_an_elevator_draws_it_where_it_is() {
        let column = ColumnKey {
            x: 1,
            z: 0,
            side: Dir::West,
        };
        let range = create_engine::pulley::extension_range(384, 60, -64);
        let e = Elevator::new(60, [0, 15, 0], 44, range, column, -1, Vec::new(), 384);
        let mut shape = Shape::Elevator {
            blocks: Vec::new(),
            rpm: 64.0,
            target: Some(54),
            seen: Box::new(Seen::told(
                Elevator {
                    arrived: false,
                    ..e.clone()
                },
                100,
            )),
            told: Default::default(),
        };
        let mut on = Elevator {
            arrived: false,
            ..e
        };
        (100..160).for_each(|_| {
            on.tick(60, 64.0, Some(54));
        });
        comes_upon(&mut shape, None, 60, 160);
        let Shape::Elevator { seen, .. } = shape else {
            unreachable!()
        };
        assert!(on.y > 20.0, "under way");
        assert_eq!([0.0, 1.0].map(|p| seen.between(p)), [on.y; 2]);
    }

    #[test]
    fn a_gliding_structure_told_of_a_turn_goes_over_to_it() {
        let glide = |offset: f32, per_tick: f32, since: f64| Shape::Glide {
            blocks: Vec::new(),
            origin: [0.0; 3],
            dir: [0.0, 1.0, 0.0],
            offset,
            per_tick,
            since,
            clamp: Some((0.0, 20.0)),
            rope: false,
            eased: Eased::default(),
        };
        let at = |shape: &Shape, now: f64| match shape {
            Shape::Glide {
                offset,
                per_tick,
                since,
                clamp,
                eased,
                ..
            } => glide_at(*offset, *per_tick, *since, *clamp, *eased, now).1,
            _ => unreachable!(),
        };
        let up = glide(0.0, 0.125, 100.0);
        // Turned round at 5.875, which is put to 5 (`Math.round(offset * 16) / 16`).
        let mut down = glide(5.0, -0.125, 147.0);
        goes_on(&mut down, &up, 149.0);
        assert_eq!(at(&up, 149.0), 6.125);
        assert_eq!(at(&down, 149.0), 6.125, "it is where it was drawn");
        let mut last = 6.125;
        for now in 150..153 {
            let here = at(&down, f64::from(now));
            assert!(last - here < 0.7 && here < last, "{last} {here}");
            last = here;
        }
        assert_eq!(at(&down, 153.0), 4.25, "then where it is told");
        // Turned to go up, it is told of above where it was drawn: eased, it would throw its riders.
        let falling = glide(6.0, -0.125, 133.0);
        let mut rising = glide(5.0, 0.125, 147.0);
        goes_on(&mut rising, &falling, 149.0);
        assert_eq!((at(&falling, 149.0), at(&rising, 149.0)), (4.0, 5.25));
        let mut stopped = glide(5.0, 0.0, 147.0);
        goes_on(&mut stopped, &up, 149.0);
        assert_eq!(at(&stopped, 149.0), 5.0);
    }

    /// A click on a block of a moving elevator tells its blocks anew, with the motion as it was told
    /// when it set off.
    #[test]
    fn an_elevator_stays_where_it_is_as_a_block_on_it_changes() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::an_elevator_stays_where_it_is_as_a_block_on_it_changes",
            || {
                const OFF: &str = "minecraft:lever[face=floor,facing=north,powered=false]";
                const ON: &str = "minecraft:lever[face=floor,facing=north,powered=true]";
                let (s, world) = TestServer::with_extra_states(&[], &[(OFF, 0), (ON, 1)], |r| {
                    r.block_key("minecraft:lever");
                });
                with_test_world(world, || {
                    let pos = [0, 60, 0];
                    let y = 15.0f64.to_bits();
                    let told = |target: i32, since: i64| {
                        let mut nums = vec![0, 15, 0, 0, 44.0f32.to_bits() as i32];
                        nums.extend([(y >> 32) as i32, y as i32, 0, 0, 120, 1, 0]);
                        nums.extend([Dir::West.index(), -1, 0, 58, 1, target]);
                        nums.push(64.0f32.to_bits() as i32);
                        Compound::from([
                            ("Kind".into(), Tag::Int(ELEVATOR)),
                            ("Blocks".into(), Tag::IntArray(vec![0, 0, 0])),
                            ("States".into(), Tag::List(vec![Tag::String(OFF.into())])),
                            ("Nums".into(), Tag::IntArray(nums)),
                            ("Since".into(), Tag::Long(since)),
                            ("Rev".into(), Tag::Int(since as i32 - 1000)),
                        ])
                    };
                    let show = |s: &TestServer, c: &Compound, now: i64| {
                        assert!(take_told(s, pos, pos, c, now));
                        SHOWN.with_borrow(|shown| match &shown[&pos].shape {
                            Shape::Elevator { seen, blocks, .. } => {
                                (seen.y(), seen.between(0.0), blocks[0].state)
                            }
                            _ => unreachable!(),
                        })
                    };
                    let mut c = told(54, 100);
                    show(&s, &c, 100);
                    for now in 101..=140 {
                        SHOWN.with_borrow_mut(|shown| {
                            let Shape::Elevator {
                                seen, rpm, target, ..
                            } = &mut shown.get_mut(&pos).unwrap().shape
                            else {
                                unreachable!()
                            };
                            seen.tick(now, pos[1], *rpm, *target);
                        });
                    }
                    let before = show(&s, &c, 140);
                    assert!(before.0 > 20.0, "under way: {before:?}");
                    restate_in(&mut c, [0; 3], ON);
                    let after = show(&s, &c, 140);
                    assert_eq!((after.0, after.1), (before.0, before.1));
                    assert_ne!(after.2, before.2);
                    let anew = show(&s, &told(20, 141), 141);
                    assert_eq!(anew.0, before.0, "told of a new motion, it goes over to it");
                    SHOWN.with_borrow(|shown| match &shown[&pos].shape {
                        Shape::Elevator { seen, .. } => assert_eq!(seen.e.y, 15.0),
                        _ => unreachable!(),
                    });
                    // Its riders get the speed it goes at, not that of its way over there.
                    let on = super::super::colliders::Source::Anchor(pos, 0);
                    let height = |p: Option<Pose>| p.unwrap().centre[1];
                    let went = SHOWN.with_borrow_mut(|shown| {
                        let shape = &mut shown.get_mut(&pos).unwrap().shape;
                        let Shape::Elevator { seen, .. } = shape else {
                            unreachable!()
                        };
                        seen.tick(142, pos[1], 64.0, Some(20));
                        [seen.y() - seen.from(), seen.y() - seen.between(0.0)]
                    });
                    assert!(went[0] > 0.0 && went[1] < -1.0, "{went:?}");
                    let moved = height(on.pose(142, 1.0)) - height(on.stood(142));
                    assert!((moved - went[0]).abs() < 1.0e-6, "{moved}");
                });
            },
        );
    }

    /// What a structure of `names` draws at client tick `now`, and whether it is still moving.
    fn drawn(s: &TestServer, names: &[(&str, [i32; 3])], now: i64) -> (Vec<String>, bool) {
        drawn_with(s, names, Vec::new(), now)
    }

    /// [`drawn`], its blocks' entities holding `entities`.
    fn drawn_with(
        s: &TestServer,
        names: &[(&str, [i32; 3])],
        entities: Vec<Compound>,
        now: i64,
    ) -> (Vec<String>, bool) {
        drawn_as(s, [0; 3], names, entities, now)
    }

    /// [`drawn_with`], as the structure `key`.
    fn drawn_as(
        s: &TestServer,
        key: [i32; 3],
        names: &[(&str, [i32; 3])],
        entities: Vec<Compound>,
        now: i64,
    ) -> (Vec<String>, bool) {
        let c = Compound::from([
            (
                "Entities".into(),
                Tag::List(entities.into_iter().map(Tag::Compound).collect()),
            ),
            (
                "Blocks".into(),
                Tag::IntArray(names.iter().flat_map(|(_, at)| *at).collect()),
            ),
            (
                "States".into(),
                Tag::List(
                    names
                        .iter()
                        .map(|(n, _)| Tag::String((*n).into()))
                        .collect(),
                ),
            ),
        ]);
        let blocks = drawn_blocks(s, &c, "");
        assert_eq!(blocks.len(), names.len());
        let camera = (s as &dyn ClientHost).camera().unwrap();
        let view = WorldRenderView::new(&camera, None, 0.0, now, now as f64, false, &[]);
        let mut r = Recorder::new(s, 0, now, now as f64).seen(view);
        let moving = draw_blocks(s, &mut r, key, &blocks, None, Lighting::Host(None));
        let first = r.finish();
        let mut again = Recorder::new(s, 0, now, now as f64);
        first.replay(&mut again);
        assert_eq!(again.finish().lines(), first.lines());
        (first.lines(), moving)
    }

    /// A casing inside others costs nothing; a machine whose own faces they hide still has its parts.
    #[test]
    fn a_block_the_others_hide_is_passed_over_unless_more_of_it_is_drawn() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_block_the_others_hide_is_passed_over_unless_more_of_it_is_drawn",
            || {
                let casing = "create:copper_casing";
                let deployer = "create:deployer[axis_along_first=false,facing=south]";
                let shaft = "create:andesite_encased_shaft[axis=x]";
                let extra = [(casing, 0), (deployer, 0), (shaft, 0)];
                let (s, world) = TestServer::with_create(&extra, &[]);
                with_test_world(world, || {
                    let lines = |name: &str, hide: bool| {
                        let state = s.state(name);
                        let create = super::super::super::client_state(&s, state);
                        let b = Drawn::new(&s, [1.0, 0.0, 0.0], state, None, create, &[]);
                        assert!(b.create.is_some());
                        super::super::joined::hide_for_test(&b, hide);
                        let mut r = Recorder::new(&s, 0, 0, 0.0);
                        draw_blocks(&s, &mut r, [0; 3], &[b], None, Lighting::Host(None));
                        r.finish().lines().len()
                    };
                    let nothing = lines(casing, true);
                    assert_eq!(nothing, 1, "only the light is put back");
                    assert!(lines(casing, false) > nothing);
                    assert!(lines(deployer, true) > nothing);
                    assert!(lines(shaft, true) > nothing);
                });
            },
        );
    }

    /// One another mod's renderer draws is drawn though the others hide its model.
    #[test]
    fn a_hidden_block_with_its_own_renderer_is_drawn() {
        use crate::api::blocks::{AliasOptions, acts_as_with};
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_hidden_block_with_its_own_renderer_is_drawn",
            || {
                let own = "test:own[axis=x]";
                let extra = [(own, 0), ("create:andesite_encased_shaft[axis=x]", 0)];
                let (s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    let kind = r
                        .block_entity_type("test:kind")
                        .blocks(&["test:own"])
                        .build();
                    let options = AliasOptions::new().keep_own_renderer();
                    acts_as_with(
                        r,
                        "test:own",
                        &kind,
                        "create:andesite_encased_shaft",
                        options,
                    )
                    .unwrap();
                });
                with_test_world(world, || {
                    let state = s.state(own);
                    let create = super::super::super::client_state(&s, state);
                    let mut b = Drawn::new(&s, [0.0; 3], state, None, create, &[]);
                    assert!(b.create.is_some());
                    b.parts.clear();
                    super::super::joined::hide_for_test(&b, true);
                    let mut r = Recorder::new(&s, 0, 0, 0.0);
                    draw_blocks(&s, &mut r, [0; 3], &[b], None, Lighting::Host(None));
                    assert_eq!(r.finish().riders(), [true]);
                });
            },
        );
    }

    /// Issue #1041: an addon's part is turned in its own block, and what follows it on a turning
    /// structure goes on turning with that.
    #[test]
    fn an_addon_s_part_stands_in_its_block_and_leaves_the_structure_turning() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::an_addon_s_part_stands_in_its_block_and_leaves_the_structure_turning",
            || {
                let extra = [("test:spinner", 0), ("test:plain", 0)];
                let (s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    for id in ["test:spinner", "test:plain"] {
                        r.block_key(id);
                    }
                });
                with_test_world(world, || {
                    let nbt = Compound::from([("id".into(), Tag::String("test:spinner".into()))]);
                    let block = |name: &str, nbt, x: f32| {
                        Drawn::new(&s, [x, 0.0, 0.0], s.state(name), nbt, None, &[])
                    };
                    let blocks = [
                        block("test:spinner", Some(nbt), 2.0),
                        block("test:plain", None, 3.0),
                    ];
                    let mut r = Recorder::new(&s, 0, 0, 0.0);
                    let turning = Turning {
                        axis: [0.0, 1.0, 0.0],
                        rate: 9.6,
                        phase: 30.0,
                    };
                    let spin = "spin [0.0, 1.0, 0.0] [0.5, 0.5, 0.5] 9.6 30";
                    turning.start(&mut r);
                    draw_blocks(&s, &mut r, [0; 3], &blocks, None, Lighting::Host(None));
                    Turning::end(&mut r);
                    let lines = r.finish().lines();
                    let spins: Vec<_> = lines
                        .iter()
                        .filter(|l| l.starts_with("spin") || *l == "still")
                        .collect();
                    assert_eq!(spins, [spin, spin, "still"], "{lines:?}");

                    let mut r = Recorder::new(&s, 0, 0, 0.0);
                    CARRIED.set(Some(Carried {
                        under: Under {
                            turning: Some(turning),
                            at: [0; 3],
                            entity: rider(s.state("test:spinner"), Compound::new()),
                        },
                        turned: false,
                    }));
                    let y = crate::api::kinetics::Axis::Y;
                    crate::api::kinetics::client::spin_phase(&mut r, y, 32.0, 22.5);
                    r.still();
                    crate::api::kinetics::client::spin_phase(&mut r, y, 32.0, 0.0);
                    // What comes after turns with the structure again.
                    crate::api::kinetics::client::still(&mut r);
                    assert!(carries(), "client::keep leaves it to the structure");
                    CARRIED.take().unwrap().settle(&mut r);
                    let turn = |by: &str| format!("rotate [0.0, 1.0, 0.0] {by} [0.5, 0.5, 0.5]");
                    assert_eq!(
                        r.finish().lines(),
                        [
                            spin,
                            "push",
                            &turn("22.5"),
                            "still",
                            "pop",
                            spin,
                            "push",
                            &turn("0"),
                            "pop",
                            spin,
                            spin
                        ]
                    );
                });
            },
        );
    }

    /// An addon rope pulley draws its own rope and magnet models while running, without Create's
    /// stock half-rope and half-magnet partials (`register_rope_pulley`).
    #[test]
    fn a_pulley_draws_an_addon_pair_without_create_partials() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_pulley_draws_an_addon_pair_without_create_partials",
            || {
                let extra = [
                    ("test:chain_pulley[axis=x]", 0),
                    ("test:chain_pulley[axis=z]", 1),
                    ("test:chain_rope[waterlogged=false]", 0),
                    ("test:chain_rope[waterlogged=true]", 1),
                    ("test:chain_magnet[waterlogged=false]", 0),
                    ("test:chain_magnet[waterlogged=true]", 1),
                    ("create:part_rope_half[facing=up]", 0),
                    ("create:part_rope_half_magnet[facing=up]", 0),
                ];
                let (s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    r.block_key("test:chain_rope");
                    r.block_key("test:chain_magnet");
                    let kind = r
                        .block_entity_type("test:chain_pulleys")
                        .blocks(&["test:chain_pulley"])
                        .build();
                    crate::api::blocks::register_rope_pulley(
                        r,
                        "test:chain_pulley",
                        &kind,
                        crate::api::blocks::RopeParts {
                            rope: "test:chain_rope",
                            magnet: "test:chain_magnet",
                        },
                    )
                    .unwrap();
                });
                with_test_world(world, || {
                    let count = |offset: f32, own| {
                        let mut r = Recorder::new(&s, 0, 0, 0.0);
                        draw_hanging(&s, &mut r, None, offset, true, own);
                        r.finish()
                            .lines()
                            .iter()
                            .filter(|line| *line == "other")
                            .count()
                    };
                    let pair = Some(("test:chain_rope", "test:chain_magnet"));
                    assert_eq!(count(2.0, pair), 2, "magnet and one rope");
                    assert_eq!(count(0.1, pair), 0, "no Create half-magnet or half-rope");
                    assert_eq!(count(2.0, None), 3, "Create's magnet, rope and half-rope");
                });
            },
        );
    }

    /// `SlidingDoorRenderer` on a moving structure: the door's panel slides aside as it opens and
    /// stands there, where its hidden block left a hole.
    #[test]
    fn a_carried_sliding_door_draws_its_panel_open_and_on_the_way() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_carried_sliding_door_draws_its_panel_open_and_on_the_way",
            || {
                let states = states::tests::every_state("create:train_door", DOOR, &[]);
                let (s, world) = TestServer::with_create(&states, &[]);
                with_test_world(world, || {
                    let door = |half: &str, open: bool, visible: bool| {
                        format!(
                            "create:train_door[facing=north,half={half},hinge=right,open={open},powered=false,visible={visible}]"
                        )
                    };
                    let at = |open, visible, now| {
                        let (lower, upper) =
                            (door("lower", open, visible), door("upper", open, visible));
                        drawn(&s, &[(&lower, [0, 0, 0]), (&upper, [0, 1, 0])], now)
                    };
                    let slid = |x: f32, out: f32| format!("translate [{x:?}, 0.0, {out:?}]");
                    let panels = |lines: &[String]| lines.iter().filter(|l| *l == "other").count();
                    let (closed, moving) = at(false, true, 0);
                    assert_eq!((panels(&closed), moving), (2, false));
                    assert!(at(true, false, 10).1);
                    let (half, moving) = at(true, false, 14);
                    let v = 4.0f32 * 0.15;
                    assert!(
                        half.contains(&slid(v * v * 13.0 / 16.0, -1.0 / 32.0)),
                        "{half:?}"
                    );
                    assert!(moving);
                    let (open, moving) = at(true, false, 20);
                    assert!(open.contains(&slid(13.0 / 16.0, -1.0 / 32.0)), "{open:?}");
                    assert_eq!((panels(&open), moving), (2, false));
                });
            },
        );
    }

    /// The way from a block of a turned structure to a point is in the structure's own turn, as an
    /// actor's frame has it.
    #[test]
    fn a_turned_structure_s_block_knows_the_way_to_the_camera() {
        for (axis, name) in [([0.0, 1.0, 0.0], Axis::Y), ([1.0, 0.0, 0.0], Axis::X)] {
            let pose = WorldPose::turned([10, 64, -3], axis, 73.0);
            let view = actor_draw::View::default();
            let frame = Frame {
                anchor: [10, 64, -3],
                key: [0; 3],
                view: &view,
                motion: Motion::Turn {
                    axis: name,
                    angle: 73.0,
                    rate: 0.0,
                    hand: None,
                },
                now: 0.0,
                partial: 0.0,
                camera: None,
                elevator: None,
            };
            let eye = [20.0, 66.0, 5.0];
            let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-4);
            let (at, local) = ([4.0, 1.0, 2.0], [4, 1, 2]);
            assert!(near(pose.centre(at), frame.centre(local)));
            assert!(near(pose.way_to(at, eye), frame.way_to(local, eye)));
        }
    }

    /// Two structures can carry doors taken from the same place: each keeps its own panel.
    #[test]
    fn doors_taken_from_one_place_by_two_structures_slide_apart() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::doors_taken_from_one_place_by_two_structures_slide_apart",
            || {
                let states = states::tests::every_state("create:train_door", DOOR, &[]);
                let (s, world) = TestServer::with_create(&states, &[]);
                with_test_world(world, || {
                    let moving = |key, at, open, now| {
                        let door = format!(
                            "create:train_door[facing=north,half=lower,hinge=right,open={open},powered=false,visible=false]"
                        );
                        drawn_as(&s, key, &[(&door, at)], Vec::new(), now).1
                    };
                    for now in [0, 20, 40] {
                        assert!(!moving([0, 64, 0], [3, 1, 0], false, now));
                        assert!(!moving([5, 64, 0], [-2, 1, 0], true, now));
                    }
                });
            },
        );
    }

    /// `PipeAttachmentModel` in the structure's model: a carried pipe's arms and rims.
    #[test]
    fn a_carried_pipe_draws_its_pieces() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_carried_pipe_draws_its_pieces",
            || {
                let up: states::tests::Props = &[("facing", &["up"])];
                let mut states = states::tests::every_state("create:fluid_pipe", &[], &[]);
                for part in ["connection_west", "rim_connector_east", "rim_east"] {
                    let name = format!("create:part_pipe_{part}").leak();
                    states.extend(states::tests::every_state(name, up, &[]));
                }
                let (s, world) = TestServer::with_create(&states, &[]);
                with_test_world(world, || {
                    use create_engine::fluids::Rim;
                    let rim = |r| Rim::ALL.iter().position(|x| *x == r).unwrap() as i32;
                    let mut pieces = vec![0; 7];
                    pieces[Dir::West.index() as usize] = rim(Rim::Connection);
                    pieces[Dir::East.index() as usize] = rim(Rim::Rim);
                    let key = crate::glue::fluids::rims::RIMS;
                    let data = Compound::from([(key.into(), Tag::IntArray(pieces))]);
                    let pipe = [("create:fluid_pipe", [0; 3])];
                    let blocks = |(lines, _): (Vec<String>, bool)| {
                        lines.iter().filter(|l| *l == "other").count()
                    };
                    assert_eq!(blocks(drawn(&s, &pipe, 0)), 1);
                    assert_eq!(blocks(drawn_with(&s, &pipe, vec![data], 0)), 4);
                });
            },
        );
    }

    /// `BeltModel`: a cased belt's block model is brass, whatever its casing.
    #[test]
    fn a_riding_belt_s_block_is_left_to_its_block_entity() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_riding_belt_s_block_is_left_to_its_block_entity",
            || {
                const BELT: &str = "create:belt[casing=true,facing=east,part=middle,slope=horizontal,waterlogged=false]";
                let (s, _world) = TestServer::with_create(&[(BELT, 0)], &[]);
                let c = Compound::from([
                    (
                        "Entities".into(),
                        Tag::List(vec![Tag::Compound(Compound::from([(
                            "Casing".into(),
                            Tag::String("andesite".into()),
                        )]))]),
                    ),
                    ("Blocks".into(), Tag::IntArray(vec![0; 3])),
                    ("States".into(), Tag::List(vec![Tag::String(BELT.into())])),
                ]);
                assert!(block_hidden(&drawn_blocks(&s, &c, "")[0]));
            },
        );
    }

    #[test]
    fn a_riding_crafter_draws_its_cog_and_the_belt_to_the_next() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_riding_crafter_draws_its_cog_and_the_belt_to_the_next",
            || {
                const UP: states::tests::Props = &[("facing", &["up"])];
                const CRAFTER: &str = "create:mechanical_crafter[facing=north,pointing=up]";
                let mut all = states::tests::every_state(
                    "create:mechanical_crafter",
                    &[("facing", &["north"]), ("pointing", &["up"])],
                    &[],
                );
                for part in [
                    "create:part_cogwheel_shaftless",
                    "create:part_crafter_belt",
                    "create:part_crafter_belt_frame",
                    "create:part_crafter_arrow",
                ] {
                    all.extend(states::tests::every_state(part, UP, &[]));
                }
                let (s, world) = TestServer::with_create(&all, &[]);
                with_test_world(world, || {
                    let parts = |names: &[(&str, [i32; 3])]| {
                        let (lines, _) = drawn(&s, names, 0);
                        lines.iter().filter(|l| *l == "other").count() - names.len()
                    };
                    let alone = parts(&[(CRAFTER, [0; 3])]);
                    assert!(alone > 0, "its cog");
                    let two = parts(&[(CRAFTER, [0; 3]), (CRAFTER, [0, 1, 0])]);
                    assert!(two > 2 * alone, "the belt to the one above: {two}, {alone}");
                });
            },
        );
    }

    /// Each block's own renderer draws its parts while it rides, at rest, though its block entity
    /// held nothing (`ClientContraption.renderedBlockEntities`).
    #[test]
    fn carried_blocks_draw_the_parts_of_their_block_entities() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::carried_blocks_draw_the_parts_of_their_block_entities",
            || {
                const UP: states::tests::Props = &[("facing", &["up"])];
                const NORTH: states::tests::Props = &[("facing", &["north"])];
                // A block, its parts, and how many it draws (an ejector its shaft too).
                let cases: [(&str, states::tests::Props, &[&str], usize); 7] = [
                    (
                        "brown_toolbox",
                        NORTH,
                        &["toolbox_lid_brown", "toolbox_drawer"],
                        3,
                    ),
                    (
                        "cuckoo_clock",
                        NORTH,
                        &[
                            "cuckoo_hour_hand",
                            "cuckoo_minute_hand",
                            "cuckoo_left_door",
                            "cuckoo_right_door",
                        ],
                        4,
                    ),
                    (
                        "peculiar_bell",
                        &[("attachment", &["floor"]), ("facing", &["north"])],
                        &["peculiar_bell"],
                        1,
                    ),
                    (
                        "sticker",
                        &[("extended", &["true"]), ("facing", &["up"])],
                        &["sticker_head"],
                        1,
                    ),
                    ("white_postbox", NORTH, &["postbox_flag"], 1),
                    ("weighted_ejector", NORTH, &["ejector_top"], 2),
                    (
                        "packager",
                        NORTH,
                        &["packager_hatch_closed", "packager_tray"],
                        2,
                    ),
                ];
                let mut all = Vec::new();
                for (block, props, parts, _) in &cases {
                    let name = format!("create:{block}").leak();
                    all.extend(states::tests::every_state(name, props, &[]));
                    for part in *parts {
                        let name = format!("create:part_{part}").leak();
                        all.extend(states::tests::every_state(name, UP, &[]));
                    }
                }
                let names: Vec<&str> = all.iter().map(|(n, _)| *n).collect();
                let (s, world) = TestServer::with_create(&all, &[]);
                with_test_world(world, || {
                    for (block, _, _, parts) in &cases {
                        let name = names
                            .iter()
                            .find(|n| states::split(n).0 == format!("create:{block}"))
                            .unwrap();
                        let (lines, moving) = drawn(&s, &[(name, [0; 3])], 0);
                        let blocks = lines.iter().filter(|l| *l == "other").count();
                        assert_eq!((blocks, moving), (1 + parts, false), "{block}: {lines:?}");
                    }
                });
            },
        );
    }

    /// `KineticBlockEntityVisual.rotationOffset` on a moving structure: cogs side by side stand
    /// at angles that mesh, and a large one is its teeth and its shaft at theirs.
    #[test]
    fn carried_cogs_mesh() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::carried_cogs_mesh",
            || {
                const Y: states::tests::Props = &[("axis", &["y"])];
                const UP: states::tests::Props = &[("facing", &["up"])];
                let mut all = states::tests::every_state("create:cogwheel", Y, &[]);
                all.extend(states::tests::every_state("create:large_cogwheel", Y, &[]));
                for part in ["part_large_cogwheel_shaftless", "part_cogwheel_shaft"] {
                    let name = format!("create:{part}").leak();
                    all.extend(states::tests::every_state(name, UP, &[]));
                }
                let (cog, large) = (all[0].0, all[1].0);
                let (s, world) = TestServer::with_create(&all, &[]);
                with_test_world(world, || {
                    let turns = |names: &[(&str, [i32; 3])]| -> (usize, Vec<String>) {
                        let (lines, _) = drawn(&s, names, 0);
                        (
                            lines.iter().filter(|l| *l == "other").count(),
                            lines
                                .into_iter()
                                .filter(|l| l.starts_with("rotate"))
                                .collect(),
                        )
                    };
                    let turn = |by: &str| format!("rotate [0.0, 1.0, 0.0] {by} [0.5, 0.5, 0.5]");
                    assert_eq!(
                        turns(&[(cog, [0; 3]), (cog, [1, 0, 0])]),
                        (2, vec![turn("22.5")])
                    );
                    assert_eq!(turns(&[(large, [1, 0, 0])]), (2, vec![turn("11.25")]));
                });
            },
        );
    }

    /// `BlazeBurnerMovementBehaviour`: a burner behind train controls on a moving train with a
    /// schedule looks ahead in a train hat, and keeps its goggles.
    #[test]
    fn a_carried_conductor_looks_ahead_in_its_hat() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_carried_conductor_looks_ahead_in_its_hat",
            || {
                let mut all = states::tests::every_state(
                    "create:blaze_burner",
                    &[("blaze", &["kindled"]), ("facing", &["north"])],
                    &[],
                );
                all.extend(states::tests::every_state(
                    "create:controls",
                    &[
                        ("facing", &["west"]),
                        ("open", &["true"]),
                        ("virtual", &["false"]),
                        ("waterlogged", &["false"]),
                    ],
                    &[],
                ));
                for part in [
                    "blaze_idle",
                    "blaze_goggles",
                    "train_hat",
                    "blaze_rods_small",
                    "blaze_rods_large",
                ] {
                    let name = format!("create:part_{part}").leak();
                    all.extend(states::tests::every_state(
                        name,
                        &[("facing", &["up"])],
                        &[],
                    ));
                }
                let (burner, controls) = (all[0].0, all[1].0);
                let (s, world) = TestServer::with_create(&all, &[]);
                with_test_world(world, || {
                    let blocks: Vec<Drawn> = [(burner, [0.0; 3]), (controls, [1.0, 0.0, 0.0])]
                        .into_iter()
                        .map(|(text, at)| {
                            let state = s.state(text);
                            let goggles = (text == burner)
                                .then(|| Compound::from([("Goggles".into(), Tag::Byte(1))]));
                            let create = super::super::super::client_state(&s, state);
                            Drawn::new(&s, at, state, goggles, create, &[])
                        })
                        .collect();
                    let view = actor_draw::View::default();
                    let frame = Frame {
                        anchor: [0, 0, 0],
                        key: [0, 0, 0],
                        view: &view,
                        motion: Motion::Carriage {
                            frame: create_engine::train_controls::Frame {
                                pivot: [0.0; 3],
                                yaw: 0.0,
                                pitch: 0.0,
                                heading: [1, 0],
                            },
                            per_tick: [0.5, 0.0, 0.0],
                            step: [0.0, 0.5].map(|x| create_engine::train_controls::Frame {
                                pivot: [x, 0.0, 0.0],
                                yaw: 0.0,
                                pitch: 0.0,
                                heading: [1, 0],
                            }),
                            backwards: false,
                            drive: None,
                            scheduled: true,
                        },
                        now: 0.0,
                        partial: 0.0,
                        camera: None,
                        elevator: None,
                    };
                    let mut r = Recorder::new(&s, 0xF0_00F0, 0, 0.0);
                    let frame = Some(&frame);
                    draw_blocks(&s, &mut r, [0; 3], &blocks, frame, Lighting::Host(None));
                    let lines = r.finish().lines();
                    // What takes a fixed light has the world's where the block is.
                    assert_eq!(lines[..2], ["light 0xf0", "level_light"]);
                    let ahead = "rotate [0.0, 1.0, 0.0] -90 [0.5, 0.5, 0.5]".to_owned();
                    let other = lines.iter().filter(|l| *l == "other").count();
                    // The two blocks, the head, its goggles and hat, and two rods.
                    assert_eq!(other, 7);
                    assert!(lines.contains(&ahead), "{lines:?}");
                });
            },
        );
    }

    /// `MovementBehaviour.renderInContraption` of another mod's block: over its model, told its
    /// place, data and motion, from its own corner whatever the callback leaves pushed or turned;
    /// its block entity's renderer too unless `disableBlockEntityRendering`. One that panics is
    /// dropped and what comes after it is drawn where it would have been.
    #[test]
    fn another_mod_s_block_draws_itself_as_it_moves() {
        use crate::api::contraptions::render::{MovingRender, register_movement_renderer};
        use std::cell::RefCell;
        type Seen = ([i32; 3], Option<Compound>, f64, [f64; 3], f32, bool, bool);
        thread_local! {
            static SEEN: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
        }
        fn render(_: &dyn ClientHost, d: &mut dyn BlockEntityDrawContext, q: &MovingRender<'_>) {
            SEEN.with_borrow_mut(|s| {
                s.push((
                    q.local,
                    q.data.cloned(),
                    q.time,
                    q.motion,
                    q.animation_speed,
                    q.disabled,
                    q.stalled,
                ));
            });
            // One pop too many, then a push and a spin left.
            d.pop();
            d.push();
            d.spin([0.0, 1.0, 0.0], [0.5; 3], 9.0, 30.0);
            d.translate([0.25; 3]);
        }
        fn bad(_: &dyn ClientHost, d: &mut dyn BlockEntityDrawContext, _: &MovingRender<'_>) {
            d.push();
            d.unlit(true);
            d.push();
            panic!("the addon's own mistake");
        }
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::another_mod_s_block_draws_itself_as_it_moves",
            || {
                let names = ["test:fan", "test:lamp", "test:bad"];
                let extra = names.map(|n| (n, 0));
                let (s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    for block in ["test:fan", "test:lamp", "test:bad"] {
                        r.block_key(block);
                    }
                    register_movement_renderer(r, "test:fan", render, true).unwrap();
                    register_movement_renderer(r, "test:lamp", render, false).unwrap();
                    register_movement_renderer(r, "test:bad", bad, false).unwrap();
                    assert!(register_movement_renderer(r, "create:fan", render, true).is_err());
                });
                with_test_world(world, || {
                    let held = Compound::from([
                        ("id".into(), Tag::String("test:fan".into())),
                        ("Colour".into(), Tag::Int(3)),
                    ]);
                    let with =
                        |name, data: Compound| drawn_with(&s, &[(name, [2, 0, 0])], vec![data], 7);
                    let (lines, moving) = with("test:fan", held.clone());
                    assert!(moving, "drawn anew each frame");
                    // The block, its block entity, then the renderer's.
                    assert_eq!(
                        lines.iter().filter(|l| *l == "other").count(),
                        2,
                        "{lines:?}"
                    );
                    let ours = [
                        "push",
                        "push",
                        "rotate [0.0, 1.0, 0.0] 30 [0.5, 0.5, 0.5]",
                        "translate [0.25, 0.25, 0.25]",
                        "pop",
                        "pop",
                    ];
                    assert!(lines.windows(6).any(|w| w == ours), "{lines:?}");
                    let (own, _) = with("test:lamp", held.clone());
                    assert_eq!(own.iter().filter(|l| *l == "other").count(), 1, "{own:?}");
                    let seen = SEEN.take();
                    // No frame of actors: it stands.
                    let stands = ([2, 0, 0], Some(held), 7.0, [0.0; 3], 0.0, false, false);
                    assert_eq!(seen, [stands.clone(), stands]);
                    drawn(&s, &[("test:lamp", [0; 3])], 7);
                    assert_eq!(SEEN.take()[0].1, None);

                    for asked in [true, false] {
                        let (lines, _) =
                            drawn(&s, &[("test:bad", [0; 3]), ("test:lamp", [1, 0, 0])], 0);
                        let count = |l: &str| lines.iter().filter(|x| *x == l).count();
                        assert_eq!(count("push"), count("pop"), "{lines:?}");
                        assert_eq!(count("unlit true"), usize::from(asked));
                        assert_eq!(count("unlit false"), 1 + usize::from(asked));
                        assert_eq!(SEEN.take().len(), 1, "the next block is drawn");
                    }
                });
            },
        );
    }

    /// What another mod's renderer may leave or do besides: full bright, a spin ended by its pop
    /// (as in the world, where a spin is not on the pose), a tinted item and the frame's view, on
    /// trains too.
    #[test]
    fn another_mod_s_renderer_draws_on_a_train_as_on_a_bearing() {
        use crate::api::contraptions::render::{MovingRender, register_movement_renderer};
        use crate::platform::{ItemDisplayContext, ItemStack};
        thread_local! {
            static STACK: RefCell<Option<ItemStack>> = const { RefCell::new(None) };
        }
        fn render(_: &dyn ClientHost, d: &mut dyn BlockEntityDrawContext, _: &MovingRender<'_>) {
            assert_eq!(d.view().game_time, 7);
            let stack = STACK.with_borrow(|s| s.clone()).unwrap();
            d.item_tinted(&stack, ItemDisplayContext::Ground, None, 0, 0x80FF_FFFF);
            d.push();
            d.translate([5.0, 0.0, 0.0]);
            d.spin([0.0, 1.0, 0.0], [0.5; 3], 9.0, 30.0);
            d.pop();
            d.scale([3.0; 3]);
            d.still();
            d.unlit(true);
        }
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::another_mod_s_renderer_draws_on_a_train_as_on_a_bearing",
            || {
                let (s, world) = TestServer::with_extra_states(&[], &[("test:holo", 0)], |r| {
                    r.block_key("test:holo");
                    register_movement_renderer(r, "test:holo", render, false).unwrap();
                });
                STACK.set(Some(s.stack("minecraft:stone", 1)));
                with_test_world(world, || {
                    let (lines, _) = drawn(&s, &[("test:holo", [0; 3])], 7);
                    let ours = [
                        "item 0x80ffffff",
                        "push",
                        "translate [5.0, 0.0, 0.0]",
                        "push",
                        "rotate [0.0, 1.0, 0.0] 30 [0.5, 0.5, 0.5]",
                        "pop",
                        "pop",
                        "scale [3.0, 3.0, 3.0]",
                        "unlit true",
                        "unlit false",
                    ];
                    assert!(lines.windows(10).any(|w| w == ours), "{lines:?}");
                });
            },
        );
    }

    /// The motion another mod's block is told (`MovementContext.relativeMotion`), in the
    /// structure's own frame, and its `getAnimationSpeed`.
    #[test]
    fn another_mod_s_block_is_told_how_it_moves() {
        let told = |motion, view: &actor_draw::View, local| {
            Frame {
                anchor: [0; 3],
                key: [0; 3],
                view,
                motion,
                now: 0.0,
                partial: 0.0,
                camera: None,
                elevator: None,
            }
            .addon(local)
        };
        let still = actor_draw::View::default();
        let glide = || Motion::Glide {
            shift: [0.0, 4.0, 0.0],
            velocity: [0.0, 0.5, 0.0],
        };
        let up = told(glide(), &still, [1, 0, 0]);
        assert_eq!(
            (up.motion, up.disabled, up.stalled),
            ([0.0, 0.5, 0.0], false, false)
        );
        assert!(up.animation_speed < 0.0);
        // About its anchor's middle: faster further out, the same however far it has turned; on
        // the axis along it, away from the bearing (`ControlledContraptionEntity.shouldActorTrigger`).
        let turn = |angle, local| {
            let motion = Motion::Turn {
                axis: Axis::Y,
                angle,
                rate: 90.0,
                hand: None,
            };
            told(motion, &still, local).motion
        };
        let arc = std::f64::consts::FRAC_PI_2;
        for angle in [0.0, 60.0] {
            assert_eq!(turn(angle, [0, 3, 0]), [0.0, 0.25, 0.0]);
            assert_eq!(turn(angle, [0, -3, 0]), [0.0, -0.25, 0.0]);
            let [x, y, z] = turn(angle, [2, 0, 0]);
            assert_eq!((x, y), (0.0, 0.0));
            assert!((z.abs() - 2.0 * arc).abs() < 1e-5, "{z}");
        }
        // Turned a quarter with its cart, it still goes the way it faces.
        let carriage = |z: f64, was: f64| {
            let at = |z: f64, yaw: f64| create_engine::train_controls::Frame {
                pivot: [5.0, 64.0, z],
                yaw,
                pitch: 0.0,
                heading: [1, 0],
            };
            // The client tick's frame is where it stood a tick ago (`carriage_now` at 0).
            Motion::Carriage {
                frame: at(5.0, was),
                per_tick: [0.0, 0.0, z],
                step: [at(5.0, was), at(5.0 + z, 90.0)],
                backwards: false,
                drive: None,
                scheduled: false,
            }
        };
        let along = told(carriage(0.5, 90.0), &still, [3, 0, 0]).motion;
        assert!(
            (along[0].abs() - 0.5).abs() < 1e-5 && along[2].abs() < 1e-5,
            "{along:?}"
        );
        // A block swings with its carriage or cart as that turns, further out faster.
        let swing = |motion, x| {
            let m = told(motion, &still, [x, 0, 0]).motion;
            m.iter().map(|v| v * v).sum::<f64>().sqrt()
        };
        let chord = 2.0 * 2f64.to_radians().sin();
        assert!(swing(carriage(0.0, 86.0), 0) < 1e-5);
        assert!((swing(carriage(0.0, 86.0), 3) - 3.0 * chord).abs() < 1e-5);
        // A quarter turn, told as it stands after it.
        let [x, _, z] = told(carriage(0.0, 0.0), &still, [3, 0, 0]).motion;
        assert!(
            (x - 3.0).abs() < 1e-5 && (z.abs() - 3.0).abs() < 1e-5,
            "{x} {z}"
        );
        let cart = |x: f64, yaw: f64| {
            let posed = |x, yaw| create_engine::mounted::posed_at([x, 64.5, 0.5], 0.0, yaw, 0.0);
            Motion::Cart {
                pose: posed(x, yaw),
                last: posed(0.0, 90.0),
            }
        };
        assert!((swing(cart(0.4, 90.0), 5) - 0.4).abs() < 1e-5);
        assert!(swing(cart(0.0, 94.0), 0) < 1e-5);
        assert!((swing(cart(0.0, 94.0), 5) - 5.0 * chord).abs() < 1e-5);

        let off = actor_draw::view_of(&Compound::from([(
            "Off".into(),
            Tag::IntArray(vec![1, 0, 0]),
        )]));
        assert!(told(glide(), &off, [1, 0, 0]).disabled);
        assert_eq!(told(glide(), &off, [1, 0, 0]).animation_speed, 0.0);
        assert!(!told(glide(), &off, [0; 3]).disabled);
    }

    /// An alias that keeps its own renderer is drawn by its own as it moves, without Create's
    /// parts; without one of its own it draws Create's, as any alias.
    #[test]
    fn an_alias_with_its_own_renderer_draws_no_create_parts_as_it_moves() {
        use crate::api::blocks::{AliasOptions, acts_as_with};
        use crate::api::contraptions::render::register_movement_renderer;
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::an_alias_with_its_own_renderer_draws_no_create_parts_as_it_moves",
            || {
                let extra = [
                    ("test:own[axis=x]", 0),
                    ("test:shared[axis=x]", 0),
                    ("test:bare[axis=x]", 0),
                    ("test:alone[axis=x]", 0),
                    ("test:none[axis=x]", 0),
                    ("test:burner[blaze=kindled,facing=north]", 0),
                    ("test:bare_burner[blaze=kindled,facing=north]", 0),
                    ("create:blaze_burner[blaze=kindled,facing=north]", 0),
                    ("create:andesite_encased_shaft[axis=x]", 0),
                    ("create:shaft[axis=x,waterlogged=false]", 0),
                ];
                let (s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    let kind = r
                        .block_entity_type("test:shafts")
                        .blocks(&[
                            "test:own",
                            "test:shared",
                            "test:bare",
                            "test:alone",
                            "test:none",
                        ])
                        .build();
                    let burners = r
                        .block_entity_type("test:burners")
                        .blocks(&["test:burner", "test:bare_burner"])
                        .build();
                    let own = || AliasOptions::new().keep_own_renderer();
                    for (block, options) in [
                        ("test:own", own()),
                        ("test:shared", AliasOptions::new()),
                        ("test:bare", own()),
                        ("test:alone", own()),
                        ("test:none", AliasOptions::new()),
                    ] {
                        acts_as_with(r, block, &kind, "create:andesite_encased_shaft", options)
                            .unwrap();
                    }
                    for block in ["test:burner", "test:bare_burner"] {
                        acts_as_with(r, block, &burners, "create:blaze_burner", own()).unwrap();
                    }
                    for (block, entity) in [
                        ("test:own", true),
                        ("test:shared", true),
                        ("test:alone", false),
                        ("test:none", false),
                        ("test:burner", false),
                    ] {
                        register_movement_renderer(r, block, |_, d, _| d.scale([2.0; 3]), entity)
                            .unwrap();
                    }
                });
                with_test_world(world, || {
                    let draws = |name: &str| {
                        let (lines, _) = drawn(&s, &[(name, [0; 3])], 0);
                        let count = |l: &str| lines.iter().filter(|x| *x == l).count();
                        (count("other"), count("scale [2.0, 2.0, 2.0]"))
                    };
                    assert_eq!(draws("create:andesite_encased_shaft[axis=x]"), (2, 0));
                    assert_eq!(
                        draws("test:own[axis=x]"),
                        (2, 1),
                        "its model, its block entity's renderer and its own"
                    );
                    assert_eq!(draws("test:alone[axis=x]"), (1, 1), "no block entity's");
                    // Nor Create's blaze over a burner of its own.
                    let lines = |name: &str| drawn(&s, &[(name, [0; 3])], 0).0;
                    let burner = "[blaze=kindled,facing=north]";
                    let alone = lines("test:alone[axis=x]");
                    assert_eq!(lines(&format!("test:burner{burner}")), alone);
                    let stock = lines(&format!("create:blaze_burner{burner}"));
                    assert!(stock.len() > alone.len(), "{stock:?}");
                    assert_eq!(draws("test:shared[axis=x]"), (2, 1));
                    assert_eq!(draws("test:none[axis=x]"), (1, 1), "nor Create's shaft");
                    // Without a movement renderer too: its own model and its block entity's
                    // renderer, and no part of Create's, which would be pushed.
                    let pushes = |name: &str| {
                        let lines = drawn(&s, &[(name, [0; 3])], 0).0;
                        lines.iter().filter(|l| *l == "push").count()
                    };
                    assert_eq!(draws("test:bare[axis=x]"), (2, 0));
                    assert_eq!(pushes("test:bare[axis=x]"), 1);
                    assert!(pushes("create:andesite_encased_shaft[axis=x]") > 1);
                    // A burner's movement draws it, in place of its block entity.
                    let bare = lines(&format!("test:bare_burner{burner}"));
                    assert_eq!(bare, stock);
                });
            },
        );
    }

    /// A cogwheel's renderer draws all of it: one with its own isn't drawn by Create too, and turns
    /// its teeth by its place in the structure, not the anchor's.
    #[test]
    fn a_cogwheel_with_its_own_renderer_is_drawn_once_and_meshes() {
        use crate::api::blocks::{AliasOptions, acts_as_with};
        use crate::api::kinetics::{Axis, Cog, client as ck};
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_cogwheel_with_its_own_renderer_is_drawn_once_and_meshes",
            || {
                const OWN: &str = "test:own_cog[axis=y,waterlogged=false]";
                const PLAIN: &str = "test:cog[axis=y,waterlogged=false]";
                const STOCK: &str = "create:cogwheel[axis=y,waterlogged=false]";
                let extra = [(OWN, 0), (PLAIN, 0), (STOCK, 0)];
                let (s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    let kind = r
                        .block_entity_type("test:cogs")
                        .blocks(&["test:own_cog", "test:cog"])
                        .build();
                    let own = AliasOptions::new().keep_own_renderer();
                    for (block, options) in
                        [("test:own_cog", own), ("test:cog", AliasOptions::new())]
                    {
                        acts_as_with(r, block, &kind, "create:cogwheel", options).unwrap();
                    }
                });
                with_test_world(world, || {
                    let draws = |name: &str| {
                        let lines = drawn(&s, &[(name, [0; 3])], 0).0;
                        lines.iter().filter(|l| *l == "other").count()
                    };
                    assert_eq!(draws(PLAIN), 1, "its model, by Create");
                    assert_eq!(draws(OWN), 1, "its block entity's renderer alone");
                    let spun = |at: [i32; 3]| {
                        let mut r = Recorder::new(&s, 0, 0, 0.0);
                        let under = Under {
                            turning: None,
                            at,
                            entity: rider(s.state(OWN), Compound::new()),
                        };
                        under.play(&mut r, |draw| {
                            ck::spin(draw, [7, 70, 7], Axis::Y, Cog::Small, 32.0);
                            assert_eq!(Under::now().unwrap().at, at, "a recording's");
                        });
                        r.finish().lines()
                    };
                    let (even, odd) = (spun([0; 3]), spun([1, 0, 0]));
                    assert_ne!(even, odd);
                    let n = |what: &str| even.iter().filter(|l| *l == what).count();
                    assert_eq!(
                        (n("push"), n("pop")),
                        (1, 1),
                        "a turn it leaves is taken off"
                    );
                });
            },
        );
    }

    /// Another mod's display board that keeps its own renderer has no text of Create's as it moves.
    #[test]
    fn a_display_board_with_its_own_renderer_has_no_text_of_create_s() {
        use crate::api::blocks::{AliasOptions, acts_as_with};
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_display_board_with_its_own_renderer_has_no_text_of_create_s",
            || {
                const OWN: &str =
                    "test:own_board[down=false,facing=north,up=false,waterlogged=false]";
                const STOCK: &str =
                    "create:display_board[down=false,facing=north,up=false,waterlogged=false]";
                const PLAIN: &str =
                    "test:board[down=false,facing=north,up=false,waterlogged=false]";
                let extra = [(OWN, 0), (PLAIN, 0), (STOCK, 0)];
                let (s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    let kind = r
                        .block_entity_type("test:boards")
                        .blocks(&["test:own_board", "test:board"])
                        .build();
                    let own = AliasOptions::new().keep_own_renderer();
                    for (block, options) in
                        [("test:own_board", own), ("test:board", AliasOptions::new())]
                    {
                        acts_as_with(r, block, &kind, "create:display_board", options).unwrap();
                    }
                });
                with_test_world(world, || {
                    let text = |name: &str| {
                        let carried = Tag::Compound(Compound::new());
                        let entity =
                            Compound::from([(super::super::actors::SHOWN_CARRIED.into(), carried)]);
                        let c = Compound::from([
                            ("Entities".into(), Tag::List(vec![Tag::Compound(entity)])),
                            ("Blocks".into(), Tag::IntArray(vec![0; 3])),
                            ("States".into(), Tag::List(vec![Tag::String(name.into())])),
                        ]);
                        let blocks = drawn_blocks(&s, &c, "");
                        assert!(blocks[0].create.is_some());
                        carried_board(&blocks[0]).is_some()
                    };
                    assert!(text(PLAIN));
                    assert!(!text(OWN));
                });
            },
        );
    }

    /// The game has a cart's or a train's block entities draw as their recording is played, and
    /// `client::spin`, `still` and `keep` ask whether they ride only then.
    #[test]
    fn a_recorded_block_entity_rides_when_it_is_played() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_recorded_block_entity_rides_when_it_is_played",
            || {
                let (s, world) = TestServer::with_extra_states(&[], &[("test:slab", 0)], |r| {
                    r.block_key("test:slab");
                });
                with_test_world(world, || {
                    let nbt = Compound::from([("id".into(), Tag::String("test:kind".into()))]);
                    let state = s.state("test:slab");
                    let mut first = Recorder::new(&s, 0, 0, 0.0);
                    carry(&mut first, [0.0; 3], state, &nbt);
                    first
                        .block_entity(&scene_entity(state, &nbt).unwrap())
                        .unwrap();
                    assert!(!carries());
                    let mut again = Recorder::new(&s, 0, 0, 0.0);
                    first.finish().replay(&mut again);
                    assert!(!carries());
                    assert_eq!(again.finish().riders(), [true, false]);
                });
            },
        );
    }

    /// A renderer is told the position of its structure's anchor, whose block entity holds the whole
    /// structure: the speed it asks for is its own block's.
    #[test]
    fn a_riding_part_reads_its_own_speed_not_the_anchor_s() {
        use crate::api::kinetics::{Axis, KineticPart, SpeedLevel, client as ck, register_part};
        use crate::glue::kinetics::{OVER, SPEEDS, THEORY};
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_riding_part_reads_its_own_speed_not_the_anchor_s",
            || {
                const AT: [i32; 3] = [7, 70, 7];
                let extra = [
                    ("test:shaft", 0),
                    ("create:shaft[axis=x,waterlogged=false]", 0),
                ];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    for block in ["create:shaft", "test:shaft"] {
                        r.block_key(block);
                    }
                    let kind = r
                        .block_entity_type("test:kind")
                        .blocks(&["test:shaft"])
                        .build();
                    register_part(r, "test:shaft", &kind, |query| {
                        let needs = match query.data.contains_key(&"Fast".into()) {
                            true => SpeedLevel::Fast,
                            false => SpeedLevel::None,
                        };
                        Some(KineticPart::shaft(Axis::X).with_minimum_speed(needs))
                    })
                    .unwrap();
                });
                resolve_block_entity_types(["test:kind"], |_| Some(())).unwrap();
                with_test_world(world, || {
                    let sent = |speed: f32, over: bool| {
                        Compound::from([
                            (
                                SPEEDS.into(),
                                Tag::List(vec![Tag::Float(speed.to_bits()); 2]),
                            ),
                            (THEORY.into(), Tag::Float(speed.to_bits())),
                            (OVER.into(), Tag::Byte(over.into())),
                        ])
                    };
                    let kind = block_entity_type_key("test:kind").unwrap();
                    s.with_entity(
                        AT,
                        "create:shaft[axis=x,waterlogged=false]",
                        kind,
                        sent(64.0, false),
                    );
                    s.with_entity(
                        [9, 70, 7],
                        "create:shaft[axis=x,waterlogged=false]",
                        kind,
                        sent(32.0, false),
                    );
                    let level = s.level().level;
                    let read = || {
                        let east = crate::platform::Direction::East;
                        (
                            ck::speed(&s, level, AT),
                            ck::face_speed(&s, level, AT, east),
                            ck::theoretical_speed(&s, level, AT),
                            ck::overstressed(&s, level, AT),
                            ck::speed_requirement_fulfilled(&s, level, AT),
                        )
                    };
                    let whole = |v: f32, over, enough| {
                        (Some(v), Some(v), Some(v), Some(over), Some(enough))
                    };
                    assert_eq!(read(), whole(64.0, false, true), "the anchor");
                    crate::glue::sources::stress::flash_for_test(AT);
                    assert!(ck::flash_color(AT).is_some());
                    let mut own = sent(16.0, false);
                    own.insert("Fast".into(), Tag::Byte(1));
                    let under = Under {
                        turning: None,
                        at: [1, 0, 0],
                        entity: rider(s.state("test:shaft"), own),
                    };
                    // Another block its renderer asks for answers for itself.
                    const FAR: [i32; 3] = [9, 70, 7];
                    let far = |s: &TestServer, pos| ck::speed(s, level, pos);
                    under.clone().play(&mut Recorder::new(&s, 0, 0, 0.0), |_| {
                        let _told = Telling::of(AT);
                        assert_eq!(read(), whole(16.0, false, false), "the rider");
                        assert_eq!(far(&s, FAR), Some(32.0), "another block");
                        assert_eq!(far(&s, [7, 71, 7]), None, "nothing there");
                        assert_eq!(ck::flash_color(AT), None, "the anchor's network");
                    });
                    // An entity's renderers are told the cell it is in.
                    under.play(&mut Recorder::new(&s, 0, 0, 0.0), |_| {
                        assert_eq!(far(&s, [7, 80, 7]), Some(16.0), "the rider");
                        assert_eq!(far(&s, FAR), Some(32.0), "another block");
                    });
                    assert_eq!(read(), whole(64.0, false, true), "the anchor again");
                });
            },
        );
    }

    /// The game has every part of a riding block entity draw, Create's anchor part too: that one
    /// leaves it alone, whose structures are taken while one is drawn.
    #[test]
    fn a_riding_block_entity_is_no_anchor() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_riding_block_entity_is_no_anchor",
            || {
                let (s, world) = TestServer::with_extra_states(&[], &[("test:slab", 0)], |r| {
                    r.block_key("test:slab");
                });
                with_test_world(world, || {
                    let nbt = Compound::new();
                    let data = crate::platform::DetachedBlockEntityData::new("test:kind", &nbt);
                    let mut r = Recorder::new(&s, 0, 0, 0.0);
                    let mut event = crate::glue::Submit {
                        pos: [0, 70, 0],
                        block: "test:slab",
                        state: s.state("test:slab"),
                        entity: data.view(),
                        draw: &mut r,
                        riding: None,
                    };
                    CARRIED.set(Some(Carried {
                        under: Under {
                            turning: None,
                            at: [0; 3],
                            entity: rider(event.state, nbt.clone()),
                        },
                        turned: false,
                    }));
                    SHOWN.with_borrow_mut(|_| {
                        submit_anchor(&s, &mut event);
                        assert!(!submit_hinge(&s, &mut event));
                    });
                    CARRIED.set(None);
                    assert!(r.finish().lines().is_empty());
                });
            },
        );
    }

    /// A block with nothing but a renderer is told its motion on a stand-in too, and has the
    /// frame's view.
    #[test]
    fn another_mod_s_block_is_told_how_its_stand_in_moves() {
        use crate::api::contraptions::render::{MovingRender, register_movement_renderer};
        thread_local! {
            static TOLD: RefCell<Vec<[f64; 3]>> = const { RefCell::new(Vec::new()) };
        }
        fn render(_: &dyn ClientHost, d: &mut dyn BlockEntityDrawContext, q: &MovingRender<'_>) {
            assert_eq!(d.view().partial_tick, 0.0);
            TOLD.with_borrow_mut(|t| t.push(q.motion));
        }
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::another_mod_s_block_is_told_how_its_stand_in_moves",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[("test:holo", 0)], |r| {
                    r.block_key("test:holo");
                    register_movement_renderer(r, "test:holo", render, false).unwrap();
                });
                with_test_world(world, || {
                    let c = Compound::from([
                        ("Blocks".into(), Tag::IntArray(vec![0; 3])),
                        (
                            "States".into(),
                            Tag::List(vec![Tag::String("test:holo".into())]),
                        ),
                    ]);
                    let shown = Shown {
                        at: [0, 70, 0],
                        rev: 1,
                        shape: Shape::Glide {
                            blocks: drawn_blocks(&s, &c, ""),
                            origin: [0.0; 3],
                            dir: [1.0, 0.0, 0.0],
                            offset: 0.0,
                            per_tick: 0.25,
                            since: 0.0,
                            clamp: None,
                            rope: false,
                            eased: Eased::default(),
                        },
                        drawn_at: None,
                        hung: None,
                        turned: None,
                        spun: Vec::new(),
                        animated: true,
                        floors: Vec::new(),
                        synced: None,
                        carries_board: false,
                        view: None,
                        stand_in: Some(5),
                    };
                    SHOWN.with_borrow_mut(|m| m.insert([0, 70, 0], shown));
                    record_away(&mut s);
                    assert_eq!(TOLD.take(), [[0.25, 0.0, 0.0]]);
                });
            },
        );
    }

    /// `FlywheelRenderer`: a flywheel's shaft goes along with its wheel.
    #[test]
    fn a_carried_flywheel_has_its_shaft() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_carried_flywheel_has_its_shaft",
            || {
                let wheel = "create:flywheel[axis=y]";
                let shaft = "create:shaft[axis=y,waterlogged=false]";
                let (s, world) = TestServer::with_create(&[(wheel, 0), (shaft, 0)], &[]);
                with_test_world(world, || {
                    let state = s.state(wheel);
                    let create = super::super::super::client_state(&s, state);
                    let b = Drawn::new(&s, [0.0; 3], state, None, create, &[]);
                    let parts: Vec<_> = b.parts.iter().map(|p| p.3).collect();
                    assert_eq!(parts, [s.state(shaft)]);
                });
            },
        );
    }

    /// A ghost's burner is as the block's own renderer has it; one on a structure at least fades.
    #[test]
    fn a_ghost_s_burner_may_smoulder() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_ghost_s_burner_may_smoulder",
            || {
                let heats: states::tests::Props =
                    &[("blaze", &["smouldering"]), ("facing", &["north"])];
                let mut all = states::tests::every_state("create:blaze_burner", heats, &[]);
                for part in ["inert", "idle", "rods_small", "rods_large"] {
                    let name = format!("create:part_blaze_{part}").leak();
                    let up: states::tests::Props = &[("facing", &["up"])];
                    all.extend(states::tests::every_state(name, up, &[]));
                }
                let (s, world) = TestServer::with_create(&all, &[]);
                with_test_world(world, || {
                    // The burner itself, its head and, on a fading one, two rings of rods.
                    let models = |key| {
                        let (lines, _) = drawn_as(&s, key, &[(all[0].0, [0; 3])], Vec::new(), 0);
                        lines.iter().filter(|l| *l == "other").count()
                    };
                    assert_eq!((models(GHOST), models([0; 3])), (2, 4));
                });
            },
        );
    }

    /// Only a structure carrying something that moves by itself is redrawn each frame: a blaze,
    /// not an empty burner, a cog or a pipe.
    #[test]
    fn only_what_moves_by_itself_keeps_a_structure_redrawn() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::only_what_moves_by_itself_keeps_a_structure_redrawn",
            || {
                let heats: states::tests::Props = &[
                    ("blaze", &["none", "smouldering", "kindled"]),
                    ("facing", &["north"]),
                ];
                let mut all = states::tests::every_state("create:blaze_burner", heats, &[]);
                all.extend(states::tests::every_state(
                    "create:cogwheel",
                    &[("axis", &["y"])],
                    &[],
                ));
                all.extend(states::tests::every_state("create:fluid_pipe", &[], &[]));
                for part in [
                    "blaze_inert",
                    "blaze_idle",
                    "blaze_rods_small",
                    "blaze_rods_large",
                ] {
                    let name = format!("create:part_{part}").leak();
                    let up: states::tests::Props = &[("facing", &["up"])];
                    all.extend(states::tests::every_state(name, up, &[]));
                }
                let (s, world) = TestServer::with_create(&all, &[]);
                with_test_world(world, || {
                    let moving: Vec<bool> = all[..5]
                        .iter()
                        .map(|(n, _)| drawn(&s, &[(n, [0; 3])], 0).1)
                        .collect();
                    assert_eq!(moving, [false, true, true, false, false]);

                    let pos = [0, 70, 0];
                    let holding = |rev: i32| {
                        let c = Compound::from([
                            ("Kind".into(), Tag::Int(TURN)),
                            ("Rev".into(), Tag::Int(rev)),
                        ]);
                        Compound::from([(KEY.into(), Tag::Compound(c))])
                    };
                    let show = |animated: bool| {
                        let shown = Shown {
                            at: pos,
                            rev: 1,
                            shape: Shape::Glide {
                                blocks: Vec::new(),
                                origin: [0.0; 3],
                                dir: [0.0, -1.0, 0.0],
                                offset: 0.0,
                                per_tick: 0.0,
                                since: 0.0,
                                clamp: None,
                                rope: false,
                                eased: Eased::default(),
                            },
                            drawn_at: None,
                            hung: None,
                            turned: None,
                            spun: Vec::new(),
                            animated,
                            floors: Vec::new(),
                            synced: None,
                            carries_board: false,
                            view: None,
                            stand_in: None,
                        };
                        SHOWN.with_borrow_mut(|m| m.insert(pos, shown));
                    };
                    let redrawn = |nbt: &Compound| {
                        let name = "create:mechanical_bearing";
                        let data = crate::platform::DetachedBlockEntityData::new(name, nbt);
                        Drawing.animated(Block::MechanicalBearing, pos, data.view())
                    };
                    assert!(redrawn(&holding(1)), "not drawn yet");
                    show(false);
                    assert!(!redrawn(&holding(1)));
                    assert!(redrawn(&holding(2)), "other blocks");
                    assert!(!redrawn(&Compound::new()));
                    show(true);
                    assert!(redrawn(&holding(1)));
                });
            },
        );
    }

    /// Another mod's block acting as one of Create's (`create::api::blocks::acts_as`) keeps its
    /// own model and gets Create's parts and angle, unless it keeps its own renderer.
    #[test]
    fn a_carried_block_acting_as_creates_gets_its_parts() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_carried_block_acting_as_creates_gets_its_parts",
            || {
                const Y: states::tests::Props = &[("axis", &["y"])];
                const UP: states::tests::Props = &[("facing", &["up"])];
                const OWN: &[(&str, &str)] = &[("finish", "bare")];
                let mut all = states::tests::every_state("mymod:copper_cogwheel", Y, OWN);
                all.extend(states::tests::every_state(
                    "mymod:copper_fluid_pipe",
                    &[],
                    OWN,
                ));
                all.extend(states::tests::every_state("create:cogwheel", Y, &[]));
                all.extend(states::tests::every_state("create:fluid_pipe", &[], &[]));
                all.extend(states::tests::every_state(
                    "create:part_pipe_rim_east",
                    UP,
                    &[],
                ));
                let encased = "mymod:copper_encased_shaft[axis=y]";
                all.extend([
                    (encased, 0),
                    ("create:andesite_encased_shaft[axis=y]", 0),
                    ("create:shaft[axis=y,waterlogged=false]", 0),
                ]);
                let (cog, pipe) = (all[0].0, all[2].0);
                let (s, world) = TestServer::with_extra_states(&[], &all, |r| {
                    for (name, block) in [
                        ("cogwheel", Block::Cogwheel),
                        ("fluid_pipe", Block::FluidPipe),
                        ("encased_shaft", Block::AndesiteEncasedShaft),
                    ] {
                        states::add_alias_with_options(
                            r,
                            &format!("mymod:copper_{name}"),
                            block,
                            None,
                            states::AliasConfig {
                                keep_own_renderer: false,
                                replacement: None,
                            },
                        )
                        .unwrap();
                    }
                });
                with_test_world(world, || {
                    let (lines, _) = drawn(&s, &[(cog, [0; 3]), (cog, [1, 0, 0])], 0);
                    let turn = "rotate [0.0, 1.0, 0.0] 22.5 [0.5, 0.5, 0.5]".to_owned();
                    assert!(lines.contains(&turn), "{lines:?}");

                    let (lines, _) = drawn(&s, &[(encased, [0; 3])], 0);
                    assert_eq!(
                        lines.iter().filter(|line| *line == "other").count(),
                        2,
                        "{lines:?}"
                    );

                    let mut pieces = vec![0; 7];
                    pieces[Dir::East.index() as usize] = create_engine::fluids::Rim::ALL
                        .iter()
                        .position(|r| *r == create_engine::fluids::Rim::Rim)
                        .unwrap() as i32;
                    let key = crate::glue::fluids::rims::RIMS;
                    let data = Compound::from([(key.into(), Tag::IntArray(pieces))]);
                    let (lines, _) = drawn_with(&s, &[(pipe, [0; 3])], vec![data], 0);
                    let blocks = lines.iter().filter(|l| *l == "other").count();
                    assert_eq!(blocks, 2, "{lines:?}");
                });
            },
        );
    }

    /// A lit signal's light is its own: its block and the blocks after it keep the level's.
    #[test]
    fn a_carried_light_does_not_light_other_blocks() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_carried_light_does_not_light_other_blocks",
            || {
                const UP: states::tests::Props = &[("facing", &["up"])];
                let mut all = states::tests::every_state(
                    "create:track_signal",
                    &[("powered", &["false"]), ("type", &["entry_signal"])],
                    &[],
                );
                all.extend(states::tests::every_state(
                    "create:part_signal_indicator_on",
                    UP,
                    &[],
                ));
                let signal = all[0].0;
                let (s, world) = TestServer::with_create(&all, &[]);
                with_test_world(world, || {
                    let red = Compound::from([(
                        crate::glue::trains::tracks::LIGHT.into(),
                        Tag::Byte(create_engine::trains::LIGHT_RED as i8),
                    )]);
                    let blocks = [(signal, [0; 3]), (signal, [1, 0, 0])];
                    let (lines, _) = drawn_with(&s, &blocks, vec![red.clone(), red], 0);
                    let mut light = "";
                    let mut lit = Vec::new();
                    for line in &lines {
                        if line == "level_light" || line.starts_with("light ") {
                            light = line;
                        } else if line == "other" {
                            lit.push(light);
                        }
                    }
                    let each = ["light 0xf000f0", "level_light"];
                    assert_eq!(lit, [each, each].concat(), "{lines:?}");
                });
            },
        );
    }

    /// `SignalRenderer`: a signal that isn't red has its dark light.
    #[test]
    fn a_carried_signal_has_a_light_red_or_dark() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_carried_signal_has_a_light_red_or_dark",
            || {
                const SIGNAL: states::tests::Props =
                    &[("powered", &["false"]), ("type", &["entry_signal"])];
                const UP: states::tests::Props = &[("facing", &["up"])];
                let mut all = states::tests::every_state("create:track_signal", SIGNAL, &[]);
                for part in ["on", "off"] {
                    let part: &str = format!("create:part_signal_indicator_{part}").leak();
                    all.extend(states::tests::every_state(part, UP, &[]));
                }
                let (s, world) = TestServer::with_create(&all, &[]);
                with_test_world(world, || {
                    use create_engine::trains::{LIGHT_DARK, LIGHT_RED};
                    let drawn = |key: &str, light: u8| {
                        let entity = Compound::from([(key.into(), Tag::Byte(light as i8))]);
                        let (lines, _) = drawn_with(&s, &[(all[0].0, [0; 3])], vec![entity], 0);
                        let full = lines.iter().filter(|l| *l == "light 0xf000f0").count();
                        (lines.iter().filter(|l| *l == "other").count(), full)
                    };
                    // The signal and its light, which shines if it is red.
                    let key = crate::glue::trains::tracks::LIGHT;
                    assert_eq!(drawn(key, LIGHT_RED), (2, 1));
                    assert_eq!(drawn(key, LIGHT_DARK), (2, 0));
                    assert_eq!(drawn("Other", 0), (2, 0), "nothing told of its light");
                });
            },
        );
    }

    /// Issue #1561: a girder on a moving structure is drawn with the brackets on its ends.
    #[test]
    fn a_carried_girder_is_drawn_with_its_brackets() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_carried_girder_is_drawn_with_its_brackets",
            || {
                const GIRDER: &str =
                    "create:metal_girder[axis=x,bottom=false,top=false,x=true,z=false]";
                const STONE: &str = "minecraft:stone";
                let (mut s, world) = TestServer::with_create(&[(GIRDER, 0)], &[]);
                s.models = ["west", "east"]
                    .map(|d| format!("create:block/metal_girder/bracket_{d}"))
                    .to_vec();
                with_test_world(world, || {
                    let brackets = |blocks: &[(&str, [i32; 3])]| {
                        let c = drawn_with(&s, blocks, Vec::new(), 0).0;
                        c.iter().filter(|l| *l == "other").count() - blocks.len()
                    };
                    assert_eq!(brackets(&[(GIRDER, [0; 3])]), 0);
                    let one = [(GIRDER, [0; 3]), (STONE, [1, 0, 0])];
                    assert_eq!(brackets(&one), 1);
                    assert_eq!(brackets(&[one[0], one[1], (STONE, [-1, 0, 0])]), 2);
                    assert_eq!(brackets(&[one[0], (STONE, [0, 0, 1])]), 0);
                });
            },
        );
    }

    /// `WaterWheelRenderer` on a moving structure: the wheel keeps its wood.
    #[test]
    fn a_carried_water_wheel_is_drawn_in_its_wood() {
        isolated_assembly(
            "glue::contraptions::draw::carried_draw_tests::a_carried_water_wheel_is_drawn_in_its_wood",
            || {
                let mut all =
                    states::tests::every_state("create:water_wheel", &[("facing", &["up"])], &[]);
                for part in [
                    "create:part_water_wheel_birch",
                    "create:part_water_wheel_spruce",
                ] {
                    all.extend(states::tests::every_state(
                        part,
                        &[("facing", &["up"])],
                        &[],
                    ));
                }
                let wheel = all[0].0;
                let (s, world) = TestServer::with_create(&all, &[]);
                with_test_world(world, || {
                    let birch = Compound::from([(
                        "Material".into(),
                        Tag::Compound(Compound::from([(
                            "Name".into(),
                            Tag::String("minecraft:birch_planks".into()),
                        )])),
                    )]);
                    // One that holds no wood is spruce.
                    for entities in [vec![birch], Vec::new()] {
                        let (lines, _) = drawn_with(&s, &[(wheel, [0; 3])], entities, 0);
                        // Its block and its wheel.
                        let blocks = lines.iter().filter(|l| *l == "other").count();
                        assert_eq!(blocks, 2, "{lines:?}");
                    }
                });
            },
        );
    }

    #[test]
    fn a_pulleys_coil_is_left_to_its_scrolling_part() {
        use create_engine::kinetics::Dir;
        let left = |model| {
            let part = Draw {
                slot: 0,
                model,
                axis: Axis::X,
                rpm: 0.0,
                phase: 0.0,
            };
            Drawing.draws_itself(Block::RopePulley, &part)
        };
        assert!(left(Model::RopeCoil(Dir::North)) && left(Model::ElevatorCoil(Dir::North)));
        assert!(!left(Model::Own));
    }

    /// Its clients join a vault by the controller they are told; an addon's drawing is told nothing
    /// of it.
    #[test]
    fn a_riding_vaults_controller_is_no_block_entity_data() {
        let (s, _world) = crate::glue::trains::test_server::TestServer::with_extra_states(
            &[],
            &[("create:item_vault[axis=x,large=false]", 0)],
            |_| {},
        );
        let told = Compound::from([(
            super::super::actors::SHOWN_VAULT.into(),
            Tag::IntArray(vec![4, 5, 6]),
        )]);
        let state = Tag::String("create:item_vault[axis=x,large=false]".into());
        let c = Compound::from([
            ("Blocks".into(), Tag::IntArray(vec![0; 3])),
            ("States".into(), Tag::List(vec![state])),
            ("Entities".into(), Tag::List(vec![Tag::Compound(told)])),
        ]);
        let drawn = drawn_blocks(&s, &c, "");
        assert_eq!(drawn[0].vault, Some([4, 5, 6]));
        assert_eq!(drawn[0].entity, None);
    }
}
