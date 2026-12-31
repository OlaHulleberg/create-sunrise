//! Moving structures and the bodies on them (`ContraptionCollider.collideEntities`, rules in
//! `create_engine::contact`), as Create runs it on both sides: after a level's tick the server
//! moves the bodies other than players, and each client after its tick the bodies it sees but other
//! players, its own player once. A server never moves a player, whose client reports where it stands.
//! Only a cart's structure has a collider of the game's, which holds and carries its bodies, so
//! there only the blocks' own effects are added.
//!
//! A client takes a structure's place and turn from what it draws (`Source`). It learns each
//! structure's boxes, its blocks that bounce, slide or climb, and a cart's turn from attachments on
//! its carrier, and finds the carriers by a list on the level. A body's own move this tick is noted
//! before a collider stops it, for the motion it hit with. A client also learns the structure's
//! blocks with a side open to the air, and kicks up their particles under the bodies it sees
//! sprinting on them (`EntityContraptionInteractionMixin.create$onSpawnSprintParticle`).

use super::super::server::ServerLevel;
use super::super::states;
use super::colliders::Source;
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::platform::{
    AttachmentDescriptor, AttachmentError, AttachmentKey, AttachmentSyncCodec, BlockState,
    ClientHost, CodecContext, Compound, EntityMoveEvent, EntityRef, EntityTypeKey, Holder, Host,
    HostBlockStates as _, HostSideMut, LevelRef, LoopSide, MoveCause, PlayerRef, PushReaction,
    Registrar, ServerHost, SoundPlay, SoundSource, Tag,
};
use create_engine::collider::{self, Aabb};
use create_engine::contact::{
    self, Body, Candidate, Contact, Ridden, Seat, Spot, Structure, Surface, Taker,
};
use create_engine::package_entity;
use create_engine::rejoin::Puts;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, RwLock};

/// A structure's boxes in its carrier's frame, how far they are shifted from its own, and its
/// blocks that do something to what touches them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub boxes: Vec<Aabb>,
    pub shift: [f64; 3],
    pub surfaces: HashMap<[i32; 3], Surface>,
    /// Its blocks with a side open to the air, by block offset: what a body can stand on.
    pub looks: HashMap<[i32; 3], BlockState>,
    /// How far from the carrier its boxes reach, turned any way.
    pub reach: f64,
}

impl Shape {
    pub fn new(
        boxes: Vec<Aabb>,
        shift: [f64; 3],
        surfaces: HashMap<[i32; 3], Surface>,
        looks: HashMap<[i32; 3], BlockState>,
    ) -> Shape {
        let reach = boxes
            .iter()
            .flatten()
            .chain(&shift)
            .fold(0.0_f64, |r, v| r.max(v.abs()))
            * 3.0_f64.sqrt();
        Shape {
            boxes,
            shift,
            surfaces,
            looks,
            reach,
        }
    }

    fn structure<'a>(
        &'a self,
        at: [f64; 3],
        rotation: [f32; 4],
        before: ([f64; 3], [f32; 4]),
        surface: &'a dyn Fn([i32; 3]) -> Option<Surface>,
    ) -> Structure<'a> {
        Structure {
            boxes: &self.boxes,
            at,
            rotation: rotation.map(f64::from),
            before: (before.0, before.1.map(f64::from)),
            shift: self.shift,
            surface,
        }
    }
}

type Keys = Option<(
    AttachmentKey<Option<Arc<Shape>>>,
    AttachmentKey<Option<[f32; 4]>>,
    AttachmentKey<Carriers>,
    AttachmentKey<Boats>,
    AttachmentKey<Seats>,
    AttachmentKey<Boats>,
)>;

/// A level's carriers, by entity id, with what clients draw their structures by.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Carriers(Vec<(u32, Source)>);

/// The boats on a carrier's structure nobody steers, by entity id, with where they lie on it. A
/// client has a boat only where its server last told, which on a train is blocks behind.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Boats(Vec<(u32, [f64; 3])>);

/// The players who stand on a carrier's structure, by entity id, with where in its blocks' space: a
/// client has another player only where the server last told, which on a train is blocks behind.
pub type Standing = Vec<(u32, [f64; 3])>;

/// The seats of a carrier's structure in use. A client puts their stand-ins where it draws the
/// structure: where its server last told is blocks behind, as a boat is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seats(Vec<Seat>);

static KEYS: RwLock<Keys> = RwLock::new(None);

fn keys() -> Keys {
    KEYS.read().ok()?.clone()
}

const SHAPE_SYNC: AttachmentSyncCodec<Option<Arc<Shape>>> =
    AttachmentSyncCodec::new(encode_shape, decode_shape);
const TURN_SYNC: AttachmentSyncCodec<Option<[f32; 4]>> =
    AttachmentSyncCodec::new(encode_turn, decode_turn);
const CARRIERS_SYNC: AttachmentSyncCodec<Carriers> =
    AttachmentSyncCodec::new(encode_carriers, decode_carriers);

const BOATS_SYNC: AttachmentSyncCodec<Boats> = AttachmentSyncCodec::new(encode_boats, decode_boats);

const SEATS_SYNC: AttachmentSyncCodec<Seats> = AttachmentSyncCodec::new(encode_seats, decode_seats);

fn encode_seats(
    seats: &Seats,
    _: &CodecContext,
    _: bool,
) -> Result<Option<Compound>, AttachmentError> {
    let ids = seats.0.iter().map(|s| s.stand.cast_signed()).collect();
    let spots = seats.0.iter().flat_map(|s| [s.sits, s.off]);
    let spots = doubles(spots.flat_map(|Spot { at: [x, y, z], up }| [x, y, z, up]));
    Ok(Some(Compound::from([
        ("Ids".into(), Tag::IntArray(ids)),
        ("Spots".into(), spots),
    ])))
}

fn decode_seats(c: &Compound, _: &CodecContext) -> Result<Seats, AttachmentError> {
    let spots = read_doubles(c, "Spots")?;
    let spot = |x, y, z, up| Spot { at: [x, y, z], up };
    match c.get(&"Ids".into()) {
        Some(Tag::IntArray(ids)) if spots.len() == 8 * ids.len() => Ok(Seats(
            ids.iter()
                .zip(spots.as_chunks::<8>().0)
                .map(|(id, &[a, b, c, up, x, y, z, off])| Seat {
                    stand: id.cast_unsigned(),
                    sits: spot(a, b, c, up),
                    off: spot(x, y, z, off),
                })
                .collect(),
        )),
        _ => Err(AttachmentError::Decode),
    }
}

fn encode_boats(
    boats: &Boats,
    _: &CodecContext,
    _: bool,
) -> Result<Option<Compound>, AttachmentError> {
    let ids = boats.0.iter().map(|(id, _)| id.cast_signed()).collect();
    let places = doubles(boats.0.iter().flat_map(|(_, place)| *place));
    Ok(Some(Compound::from([
        ("Ids".into(), Tag::IntArray(ids)),
        ("Places".into(), places),
    ])))
}

fn decode_boats(c: &Compound, _: &CodecContext) -> Result<Boats, AttachmentError> {
    let places = read_doubles(c, "Places")?;
    match c.get(&"Ids".into()) {
        Some(Tag::IntArray(ids)) if places.len() == 3 * ids.len() => Ok(Boats(
            ids.iter()
                .map(|id| id.cast_unsigned())
                .zip(places.as_chunks::<3>().0.iter().copied())
                .collect(),
        )),
        _ => Err(AttachmentError::Decode),
    }
}

fn encode_carriers(
    ids: &Carriers,
    _: &CodecContext,
    _: bool,
) -> Result<Option<Compound>, AttachmentError> {
    let ids = ids
        .0
        .iter()
        .flat_map(|(id, source)| {
            let id = id.cast_signed();
            match *source {
                Source::Carrier => [id, 0, 0, 0, 0, 0],
                Source::Anchor([x, y, z], hand) => [id, 1, x, y, z, i32::from(hand)],
                Source::Carriage(train, car) => [id, 2, train.cast_signed(), car as i32, 0, 0],
            }
        })
        .collect();
    Ok(Some(Compound::from([("Ids".into(), Tag::IntArray(ids))])))
}

fn decode_carriers(c: &Compound, _: &CodecContext) -> Result<Carriers, AttachmentError> {
    match c.get(&"Ids".into()) {
        Some(Tag::IntArray(ids)) if ids.len() % 6 == 0 => ids
            .as_chunks::<6>()
            .0
            .iter()
            .map(|&[id, kind, a, b, c, n]| {
                let source = match kind {
                    0 => Source::Carrier,
                    1 => Source::Anchor([a, b, c], n.clamp(0, 255) as u8),
                    2 => Source::Carriage(a.cast_unsigned(), b.max(0) as usize),
                    _ => return Err(AttachmentError::Decode),
                };
                Ok((id.cast_unsigned(), source))
            })
            .collect::<Result<_, _>>()
            .map(Carriers),
        _ => Err(AttachmentError::Decode),
    }
}

fn doubles(v: impl IntoIterator<Item = f64>) -> Tag {
    Tag::List(v.into_iter().map(|v| Tag::Double(v.to_bits())).collect())
}

fn read_doubles(c: &Compound, key: &str) -> Result<Vec<f64>, AttachmentError> {
    match c.get(&key.into()) {
        Some(Tag::List(l)) => l
            .iter()
            .map(|t| match t {
                Tag::Double(v) => Ok(f64::from_bits(*v)),
                _ => Err(AttachmentError::Decode),
            })
            .collect(),
        None => Ok(Vec::new()),
        _ => Err(AttachmentError::Decode),
    }
}

fn encode_shape(
    shape: &Option<Arc<Shape>>,
    cx: &CodecContext,
    _: bool,
) -> Result<Option<Compound>, AttachmentError> {
    let Some(shape) = shape else {
        return Ok(Some(Compound::new()));
    };
    let mut at = Vec::new();
    let mut facts = Vec::new();
    for (o, s) in &shape.surfaces {
        at.extend_from_slice(o);
        facts.extend([
            s.bounce,
            f64::from(s.friction),
            f64::from(u8::from(s.climbable)),
        ]);
    }
    let mut palette: Vec<BlockState> = Vec::new();
    let mut names = Vec::new();
    let mut looks = Vec::new();
    for (o, st) in &shape.looks {
        let i = match palette.iter().position(|p| p == st) {
            Some(i) => i,
            None => {
                let Some(name) = cx.block_state_string(*st) else {
                    continue;
                };
                palette.push(*st);
                names.push(Tag::String(name.as_str().into()));
                palette.len() - 1
            }
        };
        looks.extend_from_slice(o);
        looks.push(i as i32);
    }
    Ok(Some(Compound::from([
        ("Palette".into(), Tag::List(names)),
        ("Looks".into(), Tag::IntArray(looks)),
        (
            "Boxes".into(),
            doubles(shape.boxes.iter().flatten().copied()),
        ),
        ("Shift".into(), doubles(shape.shift)),
        ("At".into(), Tag::IntArray(at)),
        ("Surfaces".into(), doubles(facts)),
    ])))
}

fn decode_shape(c: &Compound, cx: &CodecContext) -> Result<Option<Arc<Shape>>, AttachmentError> {
    if c.get(&"Shift".into()).is_none() {
        return Ok(None);
    }
    let boxes = read_doubles(c, "Boxes")?;
    let shift = read_doubles(c, "Shift")?;
    let facts = read_doubles(c, "Surfaces")?;
    let at = match c.get(&"At".into()) {
        Some(Tag::IntArray(a)) => a.clone(),
        _ => Vec::new(),
    };
    if boxes.len() % 6 != 0 || shift.len() != 3 || at.len() != facts.len() {
        return Err(AttachmentError::Decode);
    }
    let surfaces = at
        .as_chunks::<3>()
        .0
        .iter()
        .zip(facts.as_chunks::<3>().0)
        .map(|(o, f)| {
            (
                *o,
                Surface {
                    bounce: f[0],
                    friction: f[1] as f32,
                    climbable: f[2] != 0.0,
                },
            )
        })
        .collect();
    let palette: Vec<Option<BlockState>> = match c.get(&"Palette".into()) {
        Some(Tag::List(l)) => l
            .iter()
            .map(|t| match t {
                Tag::String(name) => Ok(cx.block_state_id(&name.to_string_lossy())),
                _ => Err(AttachmentError::Decode),
            })
            .collect::<Result<_, _>>()?,
        _ => Vec::new(),
    };
    let looks = match c.get(&"Looks".into()) {
        Some(Tag::IntArray(a)) if a.len() % 4 == 0 => a
            .as_chunks::<4>()
            .0
            .iter()
            .filter_map(|l| {
                let st = (*palette.get(usize::try_from(l[3]).ok()?)?)?;
                Some(([l[0], l[1], l[2]], st))
            })
            .collect(),
        None => HashMap::new(),
        _ => return Err(AttachmentError::Decode),
    };
    Ok(Some(Arc::new(Shape::new(
        boxes.as_chunks::<6>().0.to_vec(),
        [shift[0], shift[1], shift[2]],
        surfaces,
        looks,
    ))))
}

fn encode_turn(
    turn: &Option<[f32; 4]>,
    _: &CodecContext,
    _: bool,
) -> Result<Option<Compound>, AttachmentError> {
    Ok(Some(Compound::from([(
        "Turn".into(),
        doubles(turn.unwrap_or([0.0, 0.0, 0.0, 1.0]).map(f64::from)),
    )])))
}

fn decode_turn(c: &Compound, _: &CodecContext) -> Result<Option<[f32; 4]>, AttachmentError> {
    let q = read_doubles(c, "Turn")?;
    let q: [f64; 4] = q.try_into().map_err(|_| AttachmentError::Decode)?;
    Ok(Some(q.map(|v| v as f32)))
}

pub(super) fn register(r: &mut dyn Registrar) {
    let shape = r.register_attachment_type(
        AttachmentDescriptor::new("create:contraption_contact", || None::<Arc<Shape>>)
            .sync(SHAPE_SYNC),
    );
    let turn = r.register_attachment_type(
        AttachmentDescriptor::new("create:contraption_turn", || None::<[f32; 4]>).sync(TURN_SYNC),
    );
    let carriers = r.register_attachment_type(
        AttachmentDescriptor::new("create:contraption_carriers", Carriers::default)
            .sync(CARRIERS_SYNC),
    );
    let boats = r.register_attachment_type(
        AttachmentDescriptor::new("create:contraption_boats", Boats::default).sync(BOATS_SYNC),
    );
    let seats = r.register_attachment_type(
        AttachmentDescriptor::new("create:contraption_seats", Seats::default).sync(SEATS_SYNC),
    );
    let players = r.register_attachment_type(
        AttachmentDescriptor::new("create:contraption_players", Boats::default).sync(BOATS_SYNC),
    );
    let keys = || Ok::<_, String>((shape?, turn?, carriers?, boats?, seats?, players?));
    match keys() {
        Ok(keys) => {
            if let Ok(mut slot) = KEYS.write() {
                *slot = Some(keys);
            }
        }
        Err(e) => {
            crate::create_log!("[create] declaring the contraption contact attachments: {e:?}")
        }
    }
}

/// `BlockHelper.getBounceMultiplier`, `getFriction` and `#minecraft:climbable` of each of a
/// structure's blocks that does something to what touches it.
pub fn surfaces(
    host: &dyn Host,
    blocks: &[([i32; 3], u32)],
    state: fn(u32) -> Option<BlockState>,
) -> HashMap<[i32; 3], Surface> {
    let facts = host.block_states();
    blocks
        .iter()
        .filter_map(|(o, s)| {
            let st = state(*s)?;
            let name = host.block_state_string(st)?;
            let bed = super::in_tag(host, st, "minecraft:beds");
            let surface = Surface {
                bounce: contact::bounce_multiplier(states::split(&name).0, bed),
                friction: facts.friction(st).unwrap_or(0.6),
                climbable: super::in_tag(host, st, "minecraft:climbable"),
            };
            let plain = surface.bounce == 0.0 && surface.friction <= 0.6 && !surface.climbable;
            (!plain).then_some((*o, surface))
        })
        .collect()
}

/// The states of `blocks` with a side open to the air (none of the structure's blocks there), by
/// block offset: the blocks `create$onSpawnSprintParticle` can find under a body.
pub fn looks(
    blocks: &[([i32; 3], u32)],
    state: fn(u32) -> Option<BlockState>,
) -> HashMap<[i32; 3], BlockState> {
    let cells: HashSet<[i32; 3]> = blocks.iter().map(|(o, _)| *o).collect();
    blocks
        .iter()
        .filter(|(o, _)| contact::open(&cells, *o))
        .filter_map(|(o, s)| Some((*o, state(*s)?)))
        .collect()
}

/// The carrier's structure changed its blocks or its boxes moved in its frame.
pub fn set_shape(host: &mut dyn ServerHost, carrier: EntityRef, shape: Arc<Shape>) {
    if let Some((key, ..)) = keys() {
        let holder = Holder::Entity(carrier.id());
        let _ = key.set(&mut *host, holder, Some(shape));
        let _ = key.sync_data(host, holder);
    }
}

/// The carrier's boxes turned to `rotation`.
pub fn set_turn(host: &mut dyn ServerHost, carrier: EntityRef, rotation: [f32; 4]) {
    if let Some((_, key, ..)) = keys() {
        let holder = Holder::Entity(carrier.id());
        let _ = key.set(&mut *host, holder, Some(rotation));
        let _ = key.sync_data(host, holder);
    }
}

/// A carrier that is not a stand-in stopped carrying a structure.
pub fn forget(host: &mut dyn ServerHost, carrier: EntityRef) {
    if let Some((shape, turn, _, boats, seats, players)) = keys() {
        let holder = Holder::Entity(carrier.id());
        let _ = shape.remove(&mut *host, holder);
        let _ = turn.remove(&mut *host, holder);
        let _ = shape.sync_data(host, holder);
        let _ = turn.sync_data(host, holder);
        let _ = boats.remove(&mut *host, holder);
        let _ = seats.remove(&mut *host, holder);
        let _ = players.remove(&mut *host, holder);
    }
}

/// The carrier of the structure whose seat `stand` is, as this client has it, and what draws it.
pub fn seat_of(host: &mut dyn ClientHost, stand: u32) -> Option<(u32, Source)> {
    let (_, _, carriers, _, seats, _) = keys()?;
    let carriers = carriers
        .get_existing(&mut *host, Holder::Level, |v| v.map(|c| c.0.clone()))
        .ok()
        .flatten()
        .unwrap_or_default();
    carriers.into_iter().find(|(id, _)| {
        let on = |v: Option<&Seats>| v.is_some_and(|v| v.0.iter().any(|s| s.stand == stand));
        seats.get_existing(&mut *host, Holder::Entity(*id), on) == Ok(true)
    })
}

/// The stand-ins this client has of the structures that go along a line from their anchor, by the
/// structures' keys.
pub(super) fn stand_ins(host: &mut dyn ClientHost) -> Vec<(EntityRef, [i32; 3])> {
    let Some((_, _, carriers, ..)) = keys() else {
        return Vec::new();
    };
    let carriers = carriers
        .get_existing(&mut *host, Holder::Level, |v| v.map(|c| c.0.clone()))
        .ok()
        .flatten()
        .unwrap_or_default();
    let of_anchor = carriers
        .into_iter()
        .filter_map(|(id, source)| match source {
            Source::Anchor(key, 0) => Some((id, key)),
            _ => None,
        });
    of_anchor
        .filter_map(|(id, key)| Some((host.entity(id)?, key)))
        .collect()
}

/// Whether `stand`, as this client has it, is a seat on a train's carriage.
pub fn on_carriage_seat(host: &mut dyn ClientHost, stand: u32) -> bool {
    matches!(seat_of(host, stand), Some((_, Source::Carriage(..))))
}

/// Tells clients which `seats` of `carrier`'s structure are in use.
pub fn set_seats(host: &mut dyn ServerHost, carrier: EntityRef, seats: Vec<Seat>) {
    let Some((.., key, _)) = keys() else {
        return;
    };
    let holder = Holder::Entity(carrier.id());
    let same = key.get_existing(&mut *host, holder, |v| {
        v.map_or(seats.is_empty(), |v| v.0 == seats)
    });
    if same != Ok(true) {
        let _ = key.set(&mut *host, holder, Seats(seats));
    }
}

/// Tells clients where the boats of `on` lie on the structure `s` of `carrier`.
fn set_boats(
    host: &mut dyn ServerHost,
    carrier: EntityRef,
    s: &Structure<'_>,
    on: &Touching,
    kinds: &Kinds,
) {
    let Some((.., key, _, _)) = keys() else {
        return;
    };
    let holder = Holder::Entity(carrier.id());
    let last = key
        .get_existing(&mut *host, holder, |v| v.cloned())
        .ok()
        .flatten()
        .unwrap_or_default();
    let mut boats = Boats(
        on.keys()
            .filter_map(|id| {
                let e = host.entity(*id)?;
                if !e.kind(&*host).is_some_and(|k| kinds.boats.contains(&k)) {
                    return None;
                }
                let rider = e.controlling_passenger(&*host);
                if rider.is_some_and(|l| l.entity().kind(&*host) == kinds.player) {
                    return None;
                }
                let before = last.0.iter().find(|(b, _)| b == id).map(|(_, at)| *at);
                let now = s.place_of(e.position(&*host)?);
                Some((*id, contact::lies_at(before, now)))
            })
            .collect(),
    );
    boats.0.sort_unstable_by_key(|(id, _)| *id);
    if boats != last {
        let _ = key.set(&mut *host, holder, boats);
    }
}

/// Tells clients who stands on the structure of `carrier`.
pub fn set_standing(host: &mut dyn ServerHost, carrier: EntityRef, mut standing: Standing) {
    let Some((.., key)) = keys() else {
        return;
    };
    standing.sort_unstable_by_key(|(id, _)| *id);
    let holder = Holder::Entity(carrier.id());
    let same = key.get_existing(&mut *host, holder, |v| {
        v.map_or(standing.is_empty(), |v| v.0 == standing)
    });
    if same != Ok(true) {
        let _ = key.set(&mut *host, holder, Boats(standing));
    }
}

#[cfg(test)]
pub fn standing_for_test(host: &mut dyn ServerHost, carrier: EntityRef) -> Standing {
    let (.., key) = keys().unwrap();
    let told = key.get_existing(&mut *host, Holder::Entity(carrier.id()), |v| v.cloned());
    told.unwrap().unwrap_or_default().0
}

/// The carriers of a level's structures, for its clients to find them by: a client's
/// `visit_entities_in` skips general entities such as the stand-ins (sunrise-org/sunrise#8326).
pub fn publish_carriers(lv: &mut ServerLevel<'_>, mut ids: Vec<(u32, Source)>) {
    ids.sort_unstable_by_key(|(id, _)| *id);
    let dim = lv.dim;
    if PUBLISHED.with_borrow(|p| p.get(&dim) == Some(&ids)) {
        return;
    }
    if let Some((_, _, key, ..)) = keys() {
        let _ = key.set(&mut *lv.host, Holder::Level, Carriers(ids.clone()));
        let _ = key.sync_data(&mut *lv.host, Holder::Level);
    }
    PUBLISHED.with_borrow_mut(|p| p.insert(dim, ids));
    ACTIVE.set(PUBLISHED.with_borrow(|p| p.values().any(|ids| !ids.is_empty())));
}

pub fn world_closed() {
    PUBLISHED.with_borrow_mut(HashMap::clear);
    KINDS.with_borrow_mut(|k| *k = None);
    SAFE.with_borrow_mut(HashMap::clear);
    RIDING.with_borrow_mut(HashMap::clear);
    ASTRAYS.with_borrow_mut(HashMap::clear);
    ACTIVE.set(false);
}

thread_local! {
    /// The server's: the carriers last published in each level.
    static PUBLISHED: RefCell<HashMap<usize, Vec<(u32, Source)>>> = RefCell::new(HashMap::new());
    /// What each body moved by in its own move this tick, by side and id.
    static MOVED: RefCell<HashMap<(bool, u32), [f64; 3]>> = RefCell::new(HashMap::new());
    /// The client's: how each carrier's structure stood at its last tick, and its own player on it.
    static STOOD: RefCell<HashMap<u32, Stood>> = RefCell::new(HashMap::new());
    /// The client's: where its player, or the vehicle they sit in, last stood on the ground, with
    /// its id and the tick.
    static GROUND: Cell<Option<(u32, [f64; 3], i64)>> = const { Cell::new(None) };
    /// The client's: the carrier of the last structure to touch its player, or the vehicle they sit
    /// in, in the last tick.
    static HELD: Cell<Option<u32>> = const { Cell::new(None) };
    /// The client's: its player's vehicle near a structure, and the velocity it had after the last
    /// tick.
    static LEFT: Cell<Option<(u32, [f64; 3])>> = const { Cell::new(None) };
    /// The client's: its player's way on the structures that carried them.
    static TRAIL: RefCell<contact::Trail> = RefCell::default();
    /// The client's: the boats on structures nobody steers, the stand-ins of their seats and the
    /// other players on them, and where they are to go in their own tick.
    static PUT: RefCell<Vec<(u32, [f64; 3])>> = const { RefCell::new(Vec::new()) };
    /// The client's: the other players it has on structures, by entity id.
    static OTHERS: RefCell<HashMap<u32, Other>> = RefCell::new(HashMap::new());
    /// The client's: the seat its player was on in the last tick, its structure's carrier and where
    /// they get off.
    static SEAT: Cell<Option<(u32, Spot)>> = const { Cell::new(None) };
    /// The client's: its player was let off a seat.
    static OFF: Cell<Option<Off>> = const { Cell::new(None) };
    /// The structure the client's player comes back to.
    static BACK: Cell<Option<Back>> = const { Cell::new(None) };
    /// The place on a structure the client last told its server its player has.
    static TOLD: Cell<Option<(u32, [f64; 3])>> = const { Cell::new(None) };
    /// The client's: where its player is and their velocity, while they take a tick on the way there.
    /// What they run into on the way is not theirs to feel.
    static ONWARD: Cell<Option<([f64; 3], [f64; 3])>> = const { Cell::new(None) };
    /// Whether the player's own tick started where their server has them, not where the last one
    /// left them.
    static HOPPED: Cell<bool> = const { Cell::new(false) };
    /// The client's: any speed up the last tick left its player with, or the vehicle they steer,
    /// whoever gave it.
    static GIVEN: Cell<f64> = const { Cell::new(0.0) };
    /// The server's: the bodies touching each level's structures, or about to land on them,
    /// whose next fall is not counted (Create zeroes `fallDistance` on each tick of contact).
    static SAFE: RefCell<HashMap<usize, HashSet<u32>>> = RefCell::new(HashMap::new());
    /// The server's: the bodies on each structure in each level, by carrier, as in
    /// `Stood::touching`.
    static RIDING: RefCell<HashMap<usize, HashMap<u32, Touching>>> =
        RefCell::new(HashMap::new());
    /// Per level, by entity id.
    static ASTRAYS: RefCell<HashMap<usize, HashMap<u32, Astray>>> = RefCell::new(HashMap::new());
    /// Whether this side has structures near enough to touch anything.
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static KINDS: RefCell<Option<Rc<Kinds>>> = const { RefCell::new(None) };
}

/// The bodies on a structure's surface, by how many ticks ago they last touched it
/// (`collidingEntities`).
type Touching = HashMap<u32, u8>;

/// A player on a structure: its carrier, and where in its blocks' space and in the world.
type Other = (u32, [f64; 3], [f64; 3]);

/// A structure as the client's last tick left it.
struct Stood {
    at: [f64; 3],
    rotation: [f32; 4],
    /// The client drew it there. It can have its carrier before its anchor draws it.
    drawn: bool,
    shape: Arc<Shape>,
    touching: Touching,
    /// How far above it the player stood on it (`safetyLock`).
    height: Option<f64>,
}

impl Stood {
    fn standing<'a>(&'a self, surface: &'a dyn Fn([i32; 3]) -> Option<Surface>) -> Structure<'a> {
        let here = (self.at, self.rotation);
        self.shape.structure(self.at, self.rotation, here, surface)
    }
}

/// A body the server may file in another section than it is in, as `set_pos` and the client that
/// steers it leave it.
struct Astray {
    /// A place in that section.
    filed: [f64; 3],
    put: [f64; 3],
}

impl Astray {
    /// One at `at`, filed only the game knows where: a teleport from any other section files it.
    fn at(at: [f64; 3]) -> Self {
        Self {
            filed: [at[0], at[1] + 16.0, at[2]],
            put: at,
        }
    }
}

/// Whether the server finds body `e` where it is, `at`.
fn finds(host: &dyn Host, level: LevelRef, e: EntityRef, at: [f64; 3]) -> bool {
    let found = level.entities_in(host, at.map(|v| v - 0.1), at.map(|v| v + 0.1));
    found.is_some_and(|found| found.contains(&e))
}

fn section(at: [f64; 3]) -> [f64; 3] {
    at.map(|v| (v / 16.0).floor())
}

/// A client's player whom the server lets off a seat of `carrier`'s structure `at`. They get there
/// within `ticks`, if nothing takes them elsewhere.
#[derive(Clone, Copy)]
struct Off {
    carrier: u32,
    spot: Spot,
    at: [f64; 3],
    ticks: u8,
}

/// A client's player who comes back to a structure: held where they are until this client has it
/// and draws it, then put at their place on it.
#[derive(Clone, Copy)]
struct Back {
    /// None: not there yet.
    carrier: Option<u32>,
    place: [f64; 3],
    held: Option<[f64; 3]>,
    puts: Puts,
    /// The ticks left, should the server say no more.
    ticks: u16,
}

const HELD_BACK: u16 = 600;

/// How many ticks the place a player is let off at may come after the word of it.
const LET_OFF: u8 = 20;

/// The server to a client: it lets its player off a structure's seat, and where.
pub const SEAT_LEFT: &str = "create:contraption_seat_left";

/// The server to a client: a command teleports its player.
pub const TELEPORT: &str = "create:contraption_teleport";

/// How many ticks a body still counts as on a structure it left.
const COLLIDING: u8 = 3;

/// The bodies `last` on a structure a tick ago that still count as on it.
fn still_on(last: Option<&Touching>) -> Touching {
    last.into_iter()
        .flatten()
        .filter(|(_, ago)| **ago < COLLIDING)
        .map(|(e, ago)| (*e, ago + 1))
        .collect()
}

/// Whether body `e` is on the structure `carrier` carries in level `dim` (`collidingEntities`).
pub fn rides(dim: usize, carrier: EntityRef, e: EntityRef) -> bool {
    RIDING.with_borrow(|m| {
        m.get(&dim)
            .and_then(|m| m.get(&carrier.id())?.get(&e.id()))
            .is_some()
    })
}

/// The entity types the passes tell apart.
#[derive(Default)]
struct Kinds {
    player: Option<EntityTypeKey>,
    item: Option<EntityTypeKey>,
    seat: Option<EntityTypeKey>,
    /// Structures themselves, which nothing pushes (`AbstractContraptionEntity`).
    structures: HashSet<EntityTypeKey>,
    minecarts: HashSet<EntityTypeKey>,
    boats: HashSet<EntityTypeKey>,
    /// `#minecraft:impact_projectiles` and `PROJECTILES`: the projectiles a client can't narrow.
    projectiles: HashSet<EntityTypeKey>,
}

/// The vanilla `Projectile`s outside `#minecraft:impact_projectiles`.
const PROJECTILES: [&str; 7] = [
    "minecraft:fishing_bobber",
    "minecraft:ender_pearl",
    "minecraft:experience_bottle",
    "minecraft:splash_potion",
    "minecraft:lingering_potion",
    "minecraft:llama_spit",
    "minecraft:shulker_bullet",
];

fn kinds(host: &dyn Host) -> Rc<Kinds> {
    if let Some(k) = KINDS.with_borrow(Clone::clone) {
        return k;
    }
    let mut k = Kinds::default();
    for key in host.entity_type_keys() {
        let name = key.name(host);
        match name.as_str() {
            "minecraft:player" => k.player = Some(key),
            "minecraft:item" => k.item = Some(key),
            super::seats::ENTITY_TYPE => k.seat = Some(key),
            _ => {}
        }
        if super::colliders::is_structure(&name) {
            k.structures.insert(key);
        }
        if name.ends_with("minecart") {
            k.minecarts.insert(key);
        }
        if crate::glue::packages::entity::boat_type(host, &name).is_some() {
            k.boats.insert(key);
        }
        if PROJECTILES.contains(&name.as_str())
            || host.entity_type_in_tag(&name, "minecraft:impact_projectiles")
        {
            k.projectiles.insert(key);
        }
    }
    let k = Rc::new(k);
    if k.player.is_some() {
        KINDS.with_borrow_mut(|slot| *slot = Some(k.clone()));
    }
    k
}

/// `living_fall`: a body touching a structure, or landing on one, takes no fall damage.
pub fn fall(side: LoopSide, entity: u32, distance: &mut f64) {
    if side == LoopSide::Server
        && (SAFE.with_borrow(|s| s.values().any(|ids| ids.contains(&entity)))
            || super::rejoin::spares_fall(entity))
    {
        *distance = 0.0;
    }
}

/// `entity_move`: a body's own move, before the collider stops it.
pub fn moved(side: LoopSide, event: &EntityMoveEvent<'_>) {
    if !ACTIVE.get() {
        return;
    }
    if event.cause == MoveCause::SelfMovement && !event.cancelled {
        let client = side == LoopSide::Client;
        let delta = *event.delta;
        MOVED.with_borrow_mut(|m| m.insert((client, event.entity), delta));
    }
}

fn moved_by(client: bool, id: u32) -> Option<[f64; 3]> {
    MOVED.with_borrow(|m| m.get(&(client, id)).copied())
}

fn forget_moves(client: bool) {
    MOVED.with_borrow_mut(|m| m.retain(|k, _| k.0 != client));
}

/// A structure's carrier where it stands now and a tick ago.
pub struct Placing {
    pub carrier: EntityRef,
    pub shape: Arc<Shape>,
    pub at: [f64; 3],
    pub rotation: [f32; 4],
    pub before: ([f64; 3], [f32; 4]),
    /// A cart's (`MountedContraption`): minecarts pass through it.
    pub mounted: bool,
    /// The game holds and moves the bodies on it (a cart's): where its boxes stand as they make
    /// their next move.
    pub held: Option<([f64; 3], [f32; 4])>,
}

impl Placing {
    /// The box a structure looks for bodies in.
    fn reach(&self) -> [[f64; 3]; 2] {
        let reach = self.shape.reach + REACH;
        [self.at.map(|v| v - reach), self.at.map(|v| v + reach)]
    }

    pub fn standing<'a>(
        &'a self,
        surface: &'a dyn Fn([i32; 3]) -> Option<Surface>,
    ) -> Structure<'a> {
        self.shape
            .structure(self.at, self.rotation, self.before, surface)
    }
}

/// The bodies near `p`'s boxes, but its carrier, that it touches (`canCollideWith`).
fn around(
    host: &dyn Host,
    level: LevelRef,
    p: &Placing,
    kinds: &Kinds,
    projectile: &dyn Fn(EntityRef, Option<EntityTypeKey>) -> bool,
) -> Vec<EntityRef> {
    let [lo, hi] = p.reach();
    let mut found = level.entities_in(host, lo, hi).unwrap_or_default();
    found.retain(|e| {
        *e != p.carrier && collides(host, (p.carrier, p.mounted), *e, kinds, projectile)
    });
    found
}

/// How far past its boxes a structure looks for bodies: a tick of the fastest fall.
const REACH: f64 = 4.0;

fn collides(
    host: &dyn Host,
    (carrier, mounted): (EntityRef, bool),
    e: EntityRef,
    kinds: &Kinds,
    projectile: &dyn Fn(EntityRef, Option<EntityTypeKey>) -> bool,
) -> bool {
    let kind = e.kind(host);
    // Asked first: where many trains stand together they are most of what is near.
    if kind.is_some_and(|k| kinds.structures.contains(&k)) {
        return false;
    }
    let carrying =
        std::iter::successors(carrier.vehicle(host), |v| v.vehicle(host)).any(|v| v == e);
    let candidate = Candidate {
        // Players are left out of the server's pass, and the client skips its own spectating one.
        spectator: false,
        no_physics: e.no_physics(host) == Some(true),
        hanging: e.is_hanging(host) == Ok(Some(true))
            || crate::glue::items::blueprint::is_blueprint(host, e),
        minecart: kind.is_some_and(|k| kinds.minecarts.contains(&k)),
        fixture: kind.is_some() && kind == kinds.seat,
        projectile: projectile(e, kind),
        riding: e.vehicle(host).is_some(),
        carrying,
        pushed_normally: e.piston_push_reaction(host) == Ok(Some(PushReaction::PushPull)),
    };
    contact::can_collide(&candidate, mounted)
}

/// Whether body `e` meets a structure, not one on a cart (`canCollideWith`): a seat, a painting or
/// a shot doesn't.
pub fn meets(host: &dyn ServerHost, carrier: EntityRef, e: EntityRef) -> bool {
    let projectile = |e: EntityRef, _| host.projectile(e).is_some();
    collides(host, (carrier, false), e, &kinds(host), &projectile)
}

fn body(
    host: &dyn Host,
    e: EntityRef,
    kinds: &Kinds,
    client: bool,
    client_player: bool,
) -> Option<Body> {
    let position = e.position(host)?;
    let [min, max] = e.bounding_box(host)?;
    let velocity = e.delta_movement(host)?;
    let living = host.living(e);
    let kind = e.kind(host);
    let player = kind.is_some() && kind == kinds.player;
    Some(Body {
        position,
        bounds: [min[0], min[1], min[2], max[0], max[1], max[2]],
        velocity,
        moved: moved_by(client, e.id()).unwrap_or(velocity),
        max_step: living
            .and_then(|l| l.attribute_value(host, "minecraft:step_height"))
            .unwrap_or(0.0),
        client_player,
        walks: false,
        holds: false,
        suppress_bounce: player && e.is_shift_key_down(host) == Some(true),
        item: kind.is_some() && kind == kinds.item,
    })
}

/// The writes a contact asks for (`setDeltaMovement`, `setPos` by the climb, `fallDistance = 0`,
/// `setOnGround`), on either side.
fn apply(host: &mut (impl HostSideMut + ?Sized), e: EntityRef, c: &Contact) {
    if let Some(v) = c.velocity {
        let _ = e.set_delta_movement(&mut *host, v);
    }
    if let Some(lift) = c.lift {
        let _ = e.move_by(&mut *host, lift, MoveCause::SelfMovement);
    }
    if c.surface {
        let _ = e.reset_fall_distance(&mut *host);
    }
    if c.on_ground {
        let _ = e.set_on_ground(&mut *host, true);
    }
}

/// `ContraptionCollider.collide`: how far the level's blocks let the box `bounds` go of `delta`.
fn sweep(host: &dyn Host, level: LevelRef, bounds: Aabb, delta: [f64; 3]) -> [f64; 3] {
    if delta == [0.0; 3] {
        return delta;
    }
    let swept = [0, 1, 2, 3, 4, 5].map(|i| {
        let d = delta[i % 3];
        bounds[i] + if i < 3 { d.min(0.0) } else { d.max(0.0) }
    });
    let blocks = crate::glue::collision_boxes(level, host, swept).unwrap_or_default();
    package_entity::collide(&bounds, delta, &blocks)
}

/// How far above the section it is filed in, or below, a body is left: more than one sinks into a
/// floor on a section's border before it is put back.
const SUNK: f64 = 0.1;

/// `Entity.setPos` of a body going into another section: after `set_pos` the server goes on looking
/// for it in the one it came from (sunrise-org/sunrise#8344), but not after a teleport out of that
/// one. One with a player on it is left there: a teleport makes a steered boat slip.
fn enter_section(
    host: &mut dyn ServerHost,
    e: EntityRef,
    b: &Body,
    to: [f64; 3],
    kinds: &Kinds,
    astray: &mut HashMap<u32, Astray>,
) {
    let filed = astray.remove(&e.id()).map_or(b.position, |a| a.filed);
    let (from, into) = (section(filed), section(to));
    if from == into {
        return;
    }
    let start = from[1] * 16.0;
    let near = [from[0], from[2]] == [into[0], into[2]]
        && (start - SUNK..start + 16.0 + SUNK).contains(&to[1]);
    if near || !file(host, e, filed, to, b.velocity, kinds) {
        astray.insert(e.id(), Astray { filed, put: to });
    }
}

/// Whether a player sits on body `e`, whose client may move it.
fn steered(host: &dyn ServerHost, e: EntityRef, kinds: &Kinds) -> bool {
    crate::glue::passengers(e, host)
        .is_none_or(|on| on.iter().any(|p| p.kind(host) == kinds.player))
}

/// Teleports a body to `to` from `filed`, in the section the server looks for it in. A teleport
/// stops it, and takes it off what it rides.
fn file(
    host: &mut dyn ServerHost,
    e: EntityRef,
    filed: [f64; 3],
    to: [f64; 3],
    velocity: [f64; 3],
    kinds: &Kinds,
) -> bool {
    if steered(&*host, e, kinds)
        || e.vehicle(&*host).is_some()
        || e.set_pos(&mut *host, filed).is_err()
    {
        return false;
    }
    let done = e.teleport_to(&mut *host, to, None);
    if done {
        let _ = e.set_delta_movement(&mut *host, velocity);
    } else {
        let _ = e.set_pos(&mut *host, to);
    }
    done
}

/// The writes of a body at `from` that the structure moves itself (`setPos`, `setDeltaMovement`,
/// `fallDistance = 0`, `setOnGround`).
fn write(
    host: &mut (impl HostSideMut + ?Sized),
    e: EntityRef,
    from: [f64; 3],
    b: &Body,
    r: &Ridden,
) {
    if r.position != from {
        let _ = e.set_pos(&mut *host, r.position);
    }
    if r.velocity != b.velocity {
        let _ = e.set_delta_movement(&mut *host, r.velocity);
    }
    if r.surface {
        let _ = e.reset_fall_distance(&mut *host);
    }
    if r.on_ground {
        let _ = e.set_on_ground(&mut *host, true);
    }
}

/// `EntityContraptionInteractionMixin.create$onMove`: after its own tick, the client's player
/// still stands on a structure it touched with one of its blocks under its feet.
pub fn stand(host: &mut dyn ClientHost, player: EntityRef) {
    if !ACTIVE.get()
        || host.local_player().map(|p| p.entity()) != Some(player)
        || player.on_ground(&*host) != Some(false)
        || player.is_passenger(&*host) == Some(true)
    {
        return;
    }
    let Some(feet) = player.position(&*host) else {
        return;
    };
    let stands = STOOD.with_borrow_mut(|stood| {
        let mut on = false;
        for s in stood
            .values_mut()
            .filter(|s| s.touching.contains_key(&player.id()))
        {
            let here = (s.at, s.rotation);
            let st = s.shape.structure(s.at, s.rotation, here, &|_| None);
            if s.shape
                .looks
                .contains_key(&contact::under_feet(&st, feet).0)
            {
                s.touching.insert(player.id(), 0);
                on = true;
            }
        }
        on
    });
    if stands {
        let _ = player.set_on_ground(&mut *host, true);
    }
}

const SLIME_FALL: &str = "minecraft:block.slime_block.fall";

/// After a server level's tick: the bodies but players touching the structures `placed`.
pub fn server_pass(lv: &mut ServerLevel<'_>, placed: &[Placing]) {
    let kinds = kinds(&*lv.host);
    let mut safe = HashSet::new();
    let last = RIDING
        .with_borrow_mut(|m| m.remove(&lv.dim))
        .unwrap_or_default();
    let mut astray = ASTRAYS
        .with_borrow_mut(|m| m.remove(&lv.dim))
        .unwrap_or_default();
    // A move of its own into another section files it anew, but not one its rider steers.
    astray.retain(|id, a| {
        let Some(e) = lv.host.entity(*id) else {
            return false;
        };
        let Some(at) = e.position(&*lv.host) else {
            return false;
        };
        if section(at) != section(a.put) {
            if !steered(&*lv.host, e, &kinds) && finds(&*lv.host, lv.level, e, at) {
                return false;
            }
            *a = Astray::at(at);
        }
        true
    });
    let mut riding = HashMap::new();
    for p in placed {
        let mut on = still_on(last.get(&p.carrier.id()));
        let surfaces = &p.shape.surfaces;
        let surface = |o: [i32; 3]| surfaces.get(&o).copied();
        let s = p.standing(&surface);
        let after = p
            .held
            .map(|(at, turn)| p.shape.structure(at, turn, (p.at, p.rotation), &surface));
        let projectile = |e, _| lv.host.projectile(e).is_some();
        let mut near = around(&*lv.host, lv.level, p, &kinds, &projectile);
        // What `enter_section` can't file anew, also once it went off the floor for a while.
        let [lo, hi] = p.reach();
        let lost = astray.keys().filter(|id| !on.contains_key(id));
        let lost = lost.filter_map(|id| lv.host.entity(*id)).filter(|e| {
            let at = e.position(&*lv.host);
            at.is_some_and(|at| (0..3).all(|i| (lo[i]..=hi[i]).contains(&at[i])))
        });
        let missed = on.keys().filter_map(|id| lv.host.entity(*id)).chain(lost);
        let missed = missed.filter(|e| !near.contains(e)).collect::<Vec<_>>();
        near.extend(
            missed
                .into_iter()
                .filter(|e| collides(&*lv.host, (p.carrier, p.mounted), *e, &kinds, &projectile)),
        );
        for e in near {
            let kind = e.kind(&*lv.host);
            if e.is_alive(&*lv.host) != Some(true) {
                continue;
            }
            // Its client moves a player. The server keeps a velocity of its own for them, which
            // gravity goes on adding to and which it sends them when they are hurt, as by the
            // fall that brought them here (`ClientMotionPacket` sets it). What the host tells of is
            // the move their client last reported.
            if kind.is_some() && kind == kinds.player {
                let bounds = e.bounding_box(&*lv.host);
                if bounds.is_some_and(|[a, b]| s.carries([a[0], a[1], a[2], b[0], b[1], b[2]])) {
                    on.insert(e.id(), 0);
                    if let Some(at) = e.position(&*lv.host)
                        && let Some(went) = e.delta_movement(&*lv.host)
                    {
                        let _ = e.set_delta_movement(&mut *lv.host, s.rider_velocity(at, went[1]));
                    }
                }
                continue;
            }
            let Some(mut b) = body(&*lv.host, e, &kinds, false, false) else {
                continue;
            };
            let (velocity, bounced) = match &after {
                Some(after) => {
                    let c = contact::touch(&s, &b);
                    if let Some(c) = &c {
                        apply(&mut *lv.host, e, c);
                    }
                    let velocity = c.and_then(|c| c.velocity);
                    b.velocity = velocity.unwrap_or(b.velocity);
                    b.moved = falling(b.velocity);
                    let spares = |c: Option<Contact>| c.is_some_and(|c| contact::spares_fall(&c));
                    if spares(c) || spares(contact::touch(after, &b)) {
                        safe.insert(e.id());
                    }
                    (velocity, c.is_some_and(|c| c.bounced))
                }
                None => {
                    let (host, level) = (&*lv.host, lv.level);
                    let Some(r) = contact::ride(&s, &b, &mut |b, d| sweep(host, level, b, d))
                    else {
                        continue;
                    };
                    enter_section(&mut *lv.host, e, &b, r.position, &kinds, &mut astray);
                    write(&mut *lv.host, e, b.position, &b, &r);
                    if r.surface {
                        on.insert(e.id(), 0);
                        if steered(&*lv.host, e, &kinds) {
                            let known = astray.entry(e.id());
                            known.or_insert(Astray::at(r.position));
                        }
                    }
                    let velocity = (r.velocity != b.velocity).then_some(r.velocity);
                    (velocity, r.bounced)
                }
            };
            if velocity.is_some() {
                let _ = e.sync_velocity(&mut *lv.host);
            }
            if bounced {
                lv.level.play_sound(
                    &mut *lv.host,
                    SLIME_FALL,
                    b.position,
                    SoundSource::Blocks,
                    0.5,
                    1.0,
                    None,
                );
            }
        }
        if p.held.is_none() {
            set_boats(&mut *lv.host, p.carrier, &s, &on, &kinds);
        }
        riding.insert(p.carrier.id(), on);
    }
    astray.retain(|id, a| {
        if riding.values().any(|on: &Touching| on.contains_key(id)) {
            return true;
        }
        if let Some(e) = lv.host.entity(*id)
            && let Some(at) = e.position(&*lv.host)
            && let Some(velocity) = e.delta_movement(&*lv.host)
        {
            // With its rider still on it, it is filed once they are off.
            return !file(&mut *lv.host, e, a.filed, at, velocity, &kinds);
        }
        false
    });
    ASTRAYS.with_borrow_mut(|m| m.insert(lv.dim, astray));
    RIDING.with_borrow_mut(|m| m.insert(lv.dim, riding));
    SAFE.with_borrow_mut(|m| m.insert(lv.dim, safe));
    forget_moves(false);
}

/// The server lets `player` off a structure's seat `at`: their client hears of it ahead of that
/// place, and of any other they are taken to from there.
pub fn seat_left(host: &mut dyn ServerHost, player: PlayerRef, at: [f64; 3]) {
    let bytes = at.map(f64::to_le_bytes).concat();
    crate::glue::net::send_to_player(host, player, SEAT_LEFT, &bytes);
}

/// The client's player is about to be let off the seat they are on.
pub fn leaves_seat(data: &[u8]) {
    let (&[x, y, z], []) = data.as_chunks::<8>() else {
        return;
    };
    let at = [x, y, z].map(f64::from_le_bytes);
    OFF.set(SEAT.take().map(|(carrier, spot)| Off {
        carrier,
        spot,
        at,
        ticks: LET_OFF,
    }));
}

/// Tells the server the place its client's player has on a structure as it is drawn (none: no
/// structure carries them), if it is another one.
fn tell_place(host: &mut dyn ClientHost, on: Option<(u32, [f64; 3])>) {
    let same = match (TOLD.get(), on) {
        (Some((a, was)), Some((b, at))) => {
            a == b && (0..3).all(|i| (at[i] - was[i]).abs() < 1.0 / 64.0)
        }
        (was, on) => was == on,
    };
    if same {
        return;
    }
    let data = on.map_or(Vec::new(), |(carrier, at)| {
        super::rejoin::encode(carrier, at)
    });
    if crate::glue::net::send_to_server(host, super::rejoin::STANDS, &data) {
        TOLD.set(on);
    }
}

/// The server tells of its client's player's place on a structure they come back to
/// (`rejoin::PLACE`), or that they wait for none any more.
pub fn comes_back(data: &[u8]) {
    let Some((carrier, place)) = super::rejoin::decode(data) else {
        BACK.set(BACK.get().and_then(|b| {
            let puts = b.puts.let_go()?;
            Some(Back { puts, ..b })
        }));
        return;
    };
    let last = BACK.get();
    BACK.set(Some(Back {
        carrier: Some(carrier).filter(|c| *c != 0),
        place,
        held: last.and_then(|b| b.held),
        puts: last.map_or_else(Puts::default, |b| b.puts.told()),
        ticks: HELD_BACK,
    }));
}

/// Holds the client's player where they are: their structure is not there yet.
fn hold_back(host: &mut dyn ClientHost, me: EntityRef, told: [f64; 3]) -> [f64; 3] {
    let Some(mut back) = BACK.get() else {
        return told;
    };
    back.ticks -= 1;
    if back.ticks == 0 || me.vehicle(&*host).is_some() {
        BACK.set(None);
        return told;
    }
    let near = |at: &[f64; 3]| (0..3).all(|i| (at[i] - told[i]).abs() < 1.0);
    let at = back.held.filter(near).unwrap_or(told);
    if !back.puts.begun() {
        let _ = me.set_pos(&mut *host, at);
        let _ = me.set_delta_movement(&mut *host, [0.0; 3]);
        back.held = Some(at);
    }
    BACK.set(Some(back));
    if back.puts.begun() { told } else { at }
}

/// Where the client's player goes on `carrier`'s structure `s`, if they come back to it, and
/// whether for the first time.
fn put_back(carrier: u32, s: &Structure<'_>, walks: bool) -> Option<([f64; 3], bool)> {
    let mut back = BACK.get().filter(|b| b.carrier == Some(carrier))?;
    let first = !back.puts.begun();
    if !back.puts.tick(walks) {
        BACK.set(None);
        return None;
    }
    BACK.set(Some(back));
    let place = Spot {
        at: back.place,
        up: 0.0,
    };
    Some((s.spot_at(place), first))
}

/// A client's player got off a structure's seat: they are on the structure as it is drawn, from
/// where it takes them along in the next tick. Only the server knows whether it let them off there
/// or they were taken elsewhere: a chorus fruit takes them off the seat first as well.
fn let_off(host: &mut dyn ClientHost) {
    let Some(off) = OFF.take() else {
        return;
    };
    OFF.set(off.ticks.checked_sub(1).map(|ticks| Off { ticks, ..off }));
    let Some(me) = host.local_player().map(|p| p.entity()) else {
        return;
    };
    if me.vehicle(&*host).is_some() || host.entity(off.carrier).is_none() {
        return;
    }
    let Some(told) = me.position(&*host) else {
        return;
    };
    let at = STOOD.with_borrow_mut(|stood| {
        let s = stood.get_mut(&off.carrier)?;
        let here = (s.at, s.rotation);
        let surface = |_| None;
        let s_now = s.shape.structure(s.at, s.rotation, here, &surface);
        let at = contact::off_seat(&s_now, off.spot, off.at, told);
        s.touching.extend(at.map(|_| (me.id(), 0)));
        at
    });
    if let Some(at) = at {
        OFF.set(None);
        TRAIL.take();
        let _ = me.set_pos(&mut *host, at);
    }
}

/// Before a client's tick: the boats and the seats on structures stay where the last tick put them,
/// and near a structure the vehicle its player steers goes on as the last tick left it, whatever
/// velocity the server told of since.
pub fn client_tick_begins(host: &mut dyn ClientHost) {
    for (id, at) in PUT.take() {
        if let Some(e) = host.entity(id).filter(|_| still_told(&mut *host, id)) {
            let _ = e.interpolate_to(&mut *host, at, None);
        }
    }
    let_off(host);
    if let Some(me) = host.local_player().map(|p| p.entity())
        && let Some(at) = me.position(&*host)
    {
        if TRAIL.with_borrow(|t| t.elsewhere(at)) {
            TRAIL.take();
            STOOD.with_borrow_mut(|s| {
                s.values_mut().for_each(|s| {
                    s.touching.remove(&me.id());
                });
            });
        }
        if let Some([hop, left]) = TRAIL.with_borrow_mut(|t| t.resumes(at)) {
            let _ = me.set_pos(&mut *host, hop);
            HOPPED.set(true);
            if hop != left {
                ONWARD.set(Some((left, me.delta_movement(&*host).unwrap_or_default())));
            }
        }
    }
    let Some((id, left)) = LEFT.get() else {
        return;
    };
    let Some(e) = host.entity(id) else {
        return;
    };
    if let Some(v) = e.delta_movement(&*host) {
        let kept = contact::kept_velocity(left, v, host.living(e).is_some());
        if kept != v {
            let _ = e.set_delta_movement(&mut *host, kept);
        }
    }
}

/// Before the tick of a client's own player, who pushes and is pushed by the players they touch: the
/// others on structures are where the last tick put them again. The server told of them since, blocks
/// behind on a train, and their own tick took them a step there.
pub fn others_stay(host: &mut dyn ClientHost, player: EntityRef) {
    if host.local_player().map(|p| p.entity()) != Some(player) {
        return;
    }
    let others = OTHERS.with_borrow(|o| o.iter().map(|(id, v)| (*id, v.2)).collect::<Vec<_>>());
    for (id, at) in others {
        if let Some(e) = host.entity(id).filter(|_| still_told(&mut *host, id)) {
            let _ = e.set_pos(&mut *host, at);
        }
    }
}

/// Whether what a client puts on a structure is on it still: another player who jumped off goes where
/// the game has them from now on.
fn still_told(host: &mut dyn ClientHost, id: u32) -> bool {
    let Some((on, ..)) = OTHERS.with_borrow(|o| o.get(&id).copied()) else {
        return true;
    };
    let Some((.., players)) = keys() else {
        return true;
    };
    let on_it = |v: Option<&Boats>| v.is_some_and(|v| v.0.iter().any(|(p, _)| *p == id));
    players.get_existing(host, Holder::Entity(on), on_it) == Ok(true)
}

/// A living body's next move from velocity `v`: `LivingEntity.travel` takes gravity and drag
/// before it moves.
fn falling(v: [f64; 3]) -> [f64; 3] {
    [v[0], (v[1] - 0.08) * 0.98, v[2]]
}

/// After a client tick: the bodies this client sees but other players touching the structures
/// whose carriers are near its player.
pub fn client_pass(host: &mut dyn ClientHost) {
    LEFT.set(None);
    if host.is_paused() {
        return;
    }
    SEAT.set(None);
    let Some(player) = host.local_player() else {
        forget_moves(true);
        return;
    };
    let me = player.entity();
    let spectating = player.is_spectator(&*host) == Some(true);
    let (Some(level), Some(told)) = (player.level(&*host), me.position(&*host)) else {
        forget_moves(true);
        return;
    };
    let told = hold_back(host, me, told);
    let hopped = HOPPED.take();
    let vehicle = me.vehicle(&*host);
    let walks = vehicle.is_none() && crate::glue::equipment::player_steering();
    // Before anything takes them along: in this tick already their structure does.
    BACK.set(BACK.get().filter(|b| !b.puts.over(walks)));
    // Sent back along their way since they were put on it, they go on along it.
    let rides = BACK.get().is_none_or(|b| b.puts.begun() && hopped);
    let onward = ONWARD.take().filter(|_| rides);
    // The last hop is to where they were: from there they moved as in any tick.
    let elsewhere = onward.is_some();
    let feet = onward.map_or(told, |(at, _)| at);
    if let Some((at, velocity)) = onward {
        let _ = me.set_pos(&mut *host, at);
        // Their fall is: it presses them to the floor.
        let falls = me.delta_movement(&*host).map_or(velocity[1], |v| v[1]);
        let _ = me.set_delta_movement(&mut *host, [velocity[0], falls, velocity[2]]);
    }
    let Some((shape_key, turn_key, carriers_key, boats_key, seats_key, players_key)) = keys()
    else {
        return;
    };
    let now = level.game_time(&*host).unwrap_or(0);
    let ids = carriers_key
        .get_existing(&mut *host, Holder::Level, |v| v.map(|c| c.0.clone()))
        .ok()
        .flatten()
        .unwrap_or_default();
    let mut near: Vec<(EntityRef, Source)> = ids
        .into_iter()
        .filter_map(|(id, source)| Some((host.entity(id)?, source)))
        .filter(|(c, source)| {
            let drawn = || source.pose(now, 1.0).map(|p| p.centre);
            is_near(feet, c.position(&*host), drawn)
        })
        .collect();
    ACTIVE.set(!near.is_empty());
    let kinds = kinds(&*host);
    let projectile =
        |_, kind: Option<EntityTypeKey>| kind.is_some_and(|k| kinds.projectiles.contains(&k));
    let own = vehicle.unwrap_or(me);
    if own.on_ground(&*host) == Some(true)
        && let Some(at) = own.position(&*host)
    {
        GROUND.set(Some((own.id(), at, now)));
    }
    let ground = GROUND.get().filter(|(id, ..)| *id == own.id());
    let mut stood = STOOD.take();
    let held = HELD.take();
    let held = held.and_then(|id| near.iter().position(|(c, _)| c.id() == id));
    let mut taker = None;
    let mut left_at = None;
    if let Some(i) = held {
        let (carrier, source) = near[i];
        let drawn = stood.get(&carrier.id()).filter(|l| l.drawn).and_then(|l| {
            let (p, drawn) = place(host, (&shape_key, &turn_key), near[i], now, Some(l))?;
            (drawn && l.touching.get(&own.id()) == Some(&0)).then_some((p, (l.at, l.rotation)))
        });
        let free = !spectating && rides && own.is_alive(&*host) == Some(true);
        if let Some((p, (at, turn))) = drawn.filter(|_| free)
            && let Some(mut b) = body(&*host, own, &kinds, true, own == me)
        {
            let on = contact::Stood {
                left: (at, turn.map(f64::from)),
                touching: true,
                height: None,
                taken: [0.0; 3],
                taker: Taker::None,
            };
            let feet = b.position.map(|v| v.floor() as i32);
            b.holds = b.suppress_bounce
                && level
                    .block_state(&*host, feet)
                    .is_some_and(|st| super::in_tag(&*host, st, "minecraft:climbable"));
            let others = near.iter().filter(|(_, s)| s.is_fellow(source));
            let train = matches!(source, Source::Carriage(..))
                .then(|| others.map(|(c, _)| c.id()).collect::<Vec<_>>());
            left_at = Some((carrier.id(), on.left, train));
            let surface = |_| None;
            let s = p.standing(&surface);
            let mut sweep = |bounds, delta| sweep(&*host, level, bounds, delta);
            let free = |bounds| {
                crate::glue::collision_boxes(level, &*host, bounds)
                    .is_some_and(|all| !all.iter().any(|b| collider::overlaps(b, &bounds)))
            };
            let (given, falls) = (GIVEN.get(), b.velocity);
            let went = contact::take_along(&s, &mut b, &on, given, elsewhere, &mut sweep, &free);
            if went.is_some() {
                let _ = own.set_pos(&mut *host, b.position);
                if b.velocity != falls {
                    let _ = own.set_delta_movement(&mut *host, b.velocity);
                }
                taker = Some((carrier.id(), source));
            }
        }
        let step = source.pose(now, 1.0).zip(source.stood(now));
        let step = step.map(|(at, from)| [0, 1, 2].map(|i| at.centre[i] - from.centre[i]));
        if taker.is_some() {
            near[..=i].rotate_right(1);
        } else if step.is_some_and(|step| contact::meets_last(!walks, step)) {
            near[i..].rotate_left(1);
        }
    }
    let mut seen = HashMap::new();
    let mut taken: HashMap<_, [f64; 3]> = HashMap::new();
    let mut stands = None;
    let others = OTHERS.take();
    for (carrier, source) in near {
        let holder = Holder::Entity(carrier.id());
        let last = stood.remove(&carrier.id());
        let keys = (&shape_key, &turn_key);
        let Some((p, drawn)) = place(host, keys, (carrier, source), now, last.as_ref()) else {
            continue;
        };
        let (shape, at, rotation, before) = (p.shape.clone(), p.at, p.rotation, p.before);
        let left = last.as_ref().map(|l| (l.at, l.rotation));
        let surfaces = &shape.surfaces;
        let surface = |o: [i32; 3]| surfaces.get(&o).copied();
        let s = p.standing(&surface);
        let set_off = source
            .set_off()
            .filter(|_| drawn && last.as_ref().is_none_or(|l| !l.drawn));
        let mut touching = still_on(last.as_ref().map(|l| &l.touching));
        let mut height = last.as_ref().and_then(|l| l.height);
        // `TranslatingContraption`.
        let level_turn = [0.0, 0.0, 0.0, 1.0];
        let translating = matches!(source, Source::Anchor(..))
            && rotation == level_turn
            && before.1 == level_turn;
        let boats = boats_key
            .get_existing(&mut *host, holder, |v| v.cloned())
            .ok()
            .flatten()
            .unwrap_or_default();
        for (id, place) in &boats.0 {
            if let Some(e) = host.entity(*id).filter(|e| *e != own) {
                let at = s.point_at(*place);
                let _ = e.set_pos(&mut *host, at);
                PUT.with_borrow_mut(|p| p.push((*id, at)));
            }
        }
        let seats = seats_key
            .get_existing(&mut *host, holder, |v| v.cloned())
            .ok()
            .flatten()
            .unwrap_or_default();
        let players = players_key
            .get_existing(&mut *host, holder, |v| v.cloned())
            .ok()
            .flatten()
            .unwrap_or_default();
        for (id, told) in players.0 {
            let there = |e: &EntityRef| {
                *e != me && e.is_alive(&*host) == Some(true) && e.is_passenger(&*host) != Some(true)
            };
            let Some(e) = host.entity(id).filter(there) else {
                continue;
            };
            let last = others.get(&id).filter(|(on, ..)| *on == carrier.id());
            let now = contact::eased(last.map(|(_, at, _)| *at), told);
            let spot = |at| s.spot_at(Spot { at, up: 0.0 });
            let at = spot(now);
            let _ = e.set_pos(&mut *host, at);
            // Their next step is the game's own, a third of the way: their legs go with it.
            PUT.with_borrow_mut(|p| p.push((id, spot(told))));
            OTHERS.with_borrow_mut(|o| o.insert(id, (carrier.id(), now, at)));
        }
        for seat in &seats.0 {
            let riders = sit(host, seat.stand, s.spot_at(seat.sits));
            if riders.contains(&me) {
                SEAT.set(Some((carrier.id(), seat.off)));
            }
        }
        // A cart the game sends: this client has it where it draws it.
        let puts = (drawn || source == Source::Carrier) && !(rides && hopped);
        let back = puts.then(|| put_back(carrier.id(), &s, walks)).flatten();
        if let Some((put, first)) = back {
            let _ = me.set_pos(&mut *host, put);
            let velocity;
            (velocity, height) = contact::put_on(&s, put, translating);
            let _ = me.set_delta_movement(&mut *host, velocity);
            let _ = me.set_on_ground(&mut *host, true);
            touching.insert(me.id(), 0);
            HELD.set(Some(carrier.id()));
            taker = Some((carrier.id(), source));
            stands = Some((carrier.id(), s.spot_of(put)));
            if first {
                TRAIL.take();
                crate::glue::net::send_to_server(host, super::rejoin::PLACED, &[]);
            }
        }
        let mut skip_me = back.is_some();
        for e in around(&*host, level, &p, &kinds, &projectile) {
            kick_up(host, level, &shape, &s, e);
            let kind = e.kind(&*host);
            let mine = e == me;
            if (kind.is_some() && kind == kinds.player && !mine)
                || (mine && (skip_me || spectating))
                || e.is_alive(&*host) != Some(true)
                || (e != own && boats.0.iter().any(|(id, _)| *id == e.id()))
            {
                continue;
            }
            skip_me |= mine;
            let Some(mut b) = body(&*host, e, &kinds, true, mine) else {
                continue;
            };
            b.walks = mine && walks;
            let bounced = if p.held.is_some() {
                let Some(c) = contact::touch(&s, &b) else {
                    continue;
                };
                apply(&mut *host, e, &c);
                c.bounced
            } else {
                let from = b.position;
                let found = set_off.zip(ground).filter(|_| e == own);
                let found = found.and_then(|((tick, pose), (_, feet, stood))| {
                    let at = (pose.centre, super::colliders::unit(pose.rotation()));
                    let start = shape.structure(at.0, at.1, at, &surface);
                    contact::set_off(&start, now - tick.min(stood), feet, &mut b)
                });
                let mut on = found.unwrap_or_else(|| {
                    let (at, turn) = left.unwrap_or(before);
                    contact::Stood {
                        left: (at, turn.map(f64::from)),
                        touching: touching.get(&e.id()) == Some(&1),
                        height: height.filter(|_| mine),
                        taken: taken.get(&e.id()).copied().unwrap_or_default(),
                        taker: Taker::None,
                    }
                });
                if let Some((id, by)) = taker.filter(|_| e == own) {
                    on.taker = if id == carrier.id() {
                        Taker::This
                    } else {
                        Taker::Another {
                            fellow: source.is_fellow(by),
                        }
                    };
                }
                let carried = contact::carry(&s, &mut b, &mut on, &mut |bounds, delta| {
                    sweep(&*host, level, bounds, delta)
                });
                if mine {
                    height = on.height;
                }
                if vehicle == Some(e) {
                    LEFT.set(Some((e.id(), carried.map_or(b.velocity, |r| r.velocity))));
                }
                let Some(r) = carried else {
                    continue;
                };
                write(&mut *host, e, from, &b, &r);
                let taken = taken.entry(e.id()).or_default();
                (0..3).for_each(|i| taken[i] += r.position[i] - from[i]);
                if r.surface {
                    touching.insert(e.id(), 0);
                    if e == own {
                        HELD.set(Some(carrier.id()));
                    }
                    if mine {
                        stands = Some((carrier.id(), s.spot_of(r.position)));
                    }
                }
                if mine && r.on_ground && translating {
                    height = Some(r.position[1] - at[1]);
                }
                r.bounced
            };
            if bounced && mine {
                let sound =
                    SoundPlay::at(SLIME_FALL, SoundSource::Blocks, b.position).with_volume(0.5);
                host.play_local_sound(&sound, 0);
            }
        }
        seen.insert(
            carrier.id(),
            Stood {
                at,
                rotation,
                drawn,
                shape,
                touching,
                height,
            },
        );
    }
    // Its blocks are back in the world: the server puts them there, and nowhere on their way.
    if stood.values().any(|s| s.touching.contains_key(&me.id())) {
        TRAIL.take();
    }
    // The end of the next carriage may have lifted them a little off the one that took them along,
    // or they walked off its edge.
    if let Some((id, left, train)) = left_at
        && let Some(s) = seen.get(&id)
        && let Some(mut b) = body(&*host, own, &kinds, true, own == me)
    {
        b.walks = own == me && walks;
        let surface = |o: [i32; 3]| s.shape.surfaces.get(&o).copied();
        let structure = s.standing(&surface);
        let mut on = taker.is_some() && structure.keeps(b.bounds);
        if !on && HELD.get().is_none() {
            let took = taker.is_some();
            let train = train.map(|ids| {
                let others = ids.iter().filter_map(|id| seen.get(id));
                others.map(|s| s.standing(&|_| None)).collect::<Vec<_>>()
            });
            let mut sweep = |bounds, delta| sweep(&*host, level, bounds, delta);
            let (given, falls) = (GIVEN.get(), b.velocity);
            let train = train.as_deref();
            on = contact::take_over(&structure, &mut b, left, took, given, train, &mut sweep);
            if on && !took {
                let _ = own.set_pos(&mut *host, b.position);
                if b.velocity != falls {
                    let _ = own.set_delta_movement(&mut *host, b.velocity);
                }
            }
        }
        if on {
            let spot = structure.spot_of(b.position);
            if let Some(s) = seen.get_mut(&id) {
                s.touching.insert(own.id(), 0);
            }
            HELD.set(Some(id));
            if own == me {
                stands = Some((id, spot));
            }
        }
    }
    let carried = vehicle.is_none()
        && !spectating
        && seen.values().any(|s| s.touching.get(&me.id()) == Some(&0));
    GIVEN.set(own.delta_movement(&*host).map_or(0.0, |v| v[1]));
    let left = me.position(&*host).unwrap_or(feet);
    TRAIL.with_borrow_mut(|t| t.went(told, left, carried));
    STOOD.set(seen);
    tell_place(host, stands.filter(|_| !spectating));
    forget_moves(true);
}

type ShapeKey = AttachmentKey<Option<Arc<Shape>>>;
type TurnKey = AttachmentKey<Option<[f32; 4]>>;

/// Where the client has a structure in this tick, `last` being how its last tick left it, and whether
/// it draws it there: else it is at its carrier, unless that is only kept before the camera.
fn place(
    host: &mut dyn ClientHost,
    (shape, turn): (&ShapeKey, &TurnKey),
    (carrier, source): (EntityRef, Source),
    now: i64,
    last: Option<&Stood>,
) -> Option<(Placing, bool)> {
    let holder = Holder::Entity(carrier.id());
    let shape = shape.get_existing(&mut *host, holder, |v| v.cloned().flatten());
    let shape = shape.ok().flatten()?;
    let stands = |pose: create_engine::collider::Pose| {
        (pose.centre, super::colliders::unit(pose.rotation()))
    };
    let drawn = source.pose(now, 1.0).map(stands);
    let (at, rotation) = match drawn {
        Some(pose) => pose,
        None if super::stand_in::is_before_camera(carrier.id()) => return None,
        None => {
            let turn = turn.get_existing(&mut *host, holder, |v| v.copied().flatten());
            let turn = turn.ok().flatten().unwrap_or([0.0, 0.0, 0.0, 1.0]);
            (carrier.position(&*host)?, turn)
        }
    };
    // What the structure moves by in this tick alone: the client's clock skips or repeats a tick to
    // keep to the server's, and the structure is drawn by it.
    let left = || last.map(|l| (l.at, l.rotation));
    let before = source
        .stood(now)
        .map(stands)
        .or_else(left)
        .unwrap_or((at, rotation));
    let p = Placing {
        carrier,
        shape,
        at,
        rotation,
        before,
        mounted: carrier.vehicle(&*host).is_some(),
        held: (source == Source::Carrier).then_some((at, rotation)),
    };
    Some((p, drawn.is_some()))
}

/// The stand-in `stand` of a seat goes `to` where the seat is drawn, with its riders, who are told.
fn sit(host: &mut dyn ClientHost, stand: u32, to: [f64; 3]) -> Vec<EntityRef> {
    let Some((stand, from)) = host
        .entity(stand)
        .and_then(|e| Some((e, e.position(&*host)?)))
    else {
        return Vec::new();
    };
    let _ = stand.interpolate_to(&mut *host, to, None);
    PUT.with_borrow_mut(|p| p.push((stand.id(), to)));
    let riders = crate::glue::passengers(stand, &*host).unwrap_or_default();
    for rider in &riders {
        if let Some(at) = rider.position(&*host) {
            let at = [0, 1, 2].map(|i| at[i] + to[i] - from[i]);
            let _ = rider.set_pos(&mut *host, at);
        }
    }
    riders
}

/// `create$onSpawnSprintParticle`: a body running on the structure `s` kicks up particles of
/// its block under its feet, after vanilla's of the level's block there.
fn kick_up(
    host: &mut dyn ClientHost,
    level: LevelRef,
    shape: &Shape,
    s: &Structure<'_>,
    e: EntityRef,
) {
    let runner = contact::Runner {
        sprinting: e.is_sprinting(&*host) == Some(true),
        in_water: e.is_in_water(&*host) == Some(true),
        spectator: e.spectator(&*host) == Some(true),
        crouching: e.is_crouching(&*host) == Some(true),
        in_lava: e.is_in_lava(&*host) == Some(true),
        alive: e.is_alive(&*host) == Some(true),
    };
    if !contact::runs(&runner) {
        return;
    }
    let (Some(position), Some([min, max]), Some(velocity)) = (
        e.position(&*host),
        e.bounding_box(&*host),
        e.delta_movement(&*host),
    ) else {
        return;
    };
    let dimensions = [max[0] - min[0], max[1] - min[1]];
    let (cell, tint) = contact::under_feet(s, position);
    let Some(state) = shape.looks.get(&cell) else {
        return;
    };
    let (at, speed) =
        contact::sprint_particle(position, dimensions, velocity, [next_float(), next_float()]);
    let _ = level.add_terrain_particle(host, *state, tint, at, speed);
}

/// The passes take entities of `player`'s kind for players.
#[cfg(test)]
pub(super) fn players_for_test(host: &dyn Host, player: EntityRef) {
    let kinds = Kinds {
        player: player.kind(host),
        ..Kinds::default()
    };
    KINDS.with_borrow_mut(|k| *k = Some(Rc::new(kinds)));
}

/// The passes take entities of `seat`'s kind for seats in the world.
#[cfg(test)]
pub(super) fn seats_for_test(host: &dyn Host, seat: EntityRef) {
    let kinds = Kinds {
        seat: seat.kind(host),
        ..Kinds::default()
    };
    KINDS.with_borrow_mut(|k| *k = Some(Rc::new(kinds)));
}

thread_local! {
    static RANDOM: Cell<u64> = const { Cell::new(0x9E37_79B9_7F4A_7C15) };
}

/// `random.nextFloat()`.
fn next_float() -> f32 {
    RANDOM.with(|r| {
        let mut x = r.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        r.set(x);
        (x >> 40) as f32 / (1u64 << 24) as f32
    })
}

/// How far from the client's player carriers are looked for, in blocks.
const SEARCH: f64 = 96.0;

/// Whether a carrier `told` to be there, of a structure `drawn` there, is near a player at `feet`.
/// The game tells who joins where the carrier was when it last told anyone.
fn is_near(
    feet: [f64; 3],
    told: Option<[f64; 3]>,
    drawn: impl FnOnce() -> Option<[f64; 3]>,
) -> bool {
    let near = |at: [f64; 3]| (0..3).all(|i| (at[i] - feet[i]).abs() <= SEARCH);
    told.is_some_and(|told| near(told) || drawn().is_some_and(near))
}

/// Tells a player's client of a command's teleport, ahead of it: to the client it looks like being
/// put back.
pub fn teleporting(host: &mut dyn ServerHost, entity: u32) {
    let players = host.players().server_players();
    if let Some(player) = players.into_iter().find(|p| p.entity().id() == entity) {
        crate::glue::net::send_to_player(host, player, TELEPORT, &[]);
    }
}

/// The client's player is about to be teleported.
pub fn teleported() {
    TRAIL.take();
}

pub fn client_reset() {
    BACK.set(None);
    TOLD.set(None);
    ACTIVE.set(false);
    KINDS.with_borrow_mut(|k| *k = None);
    STOOD.with_borrow_mut(HashMap::clear);
    GROUND.set(None);
    HELD.set(None);
    LEFT.set(None);
    TRAIL.take();
    SEAT.set(None);
    OFF.set(None);
    PUT.take();
    OTHERS.take();
    ONWARD.take();
    HOPPED.take();
    GIVEN.take();
    forget_moves(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shape_reaches_the_client_as_it_was() {
        let ctx = CodecContext::empty();
        let shape = Some(Arc::new(Shape::new(
            vec![
                [-0.5, -0.5, -0.5, 1.5, 0.5, 0.5],
                [0.0, 0.5, 0.25, 1.0, 1.5, 0.5],
            ],
            [0.25, -1.0, 0.0],
            HashMap::from([
                (
                    [1, 0, 0],
                    Surface {
                        bounce: 0.8,
                        friction: 0.8,
                        climbable: false,
                    },
                ),
                (
                    [0, 1, -2],
                    Surface {
                        bounce: 0.0,
                        friction: 0.6,
                        climbable: true,
                    },
                ),
            ]),
            HashMap::new(),
        )));
        let sent = encode_shape(&shape, &ctx, true).unwrap().unwrap();
        assert_eq!(decode_shape(&sent, &ctx).unwrap(), shape);
        let none = encode_shape(&None, &ctx, false).unwrap().unwrap();
        assert_eq!(decode_shape(&none, &ctx).unwrap(), None);
    }

    #[test]
    fn a_structure_gone_on_since_its_carrier_was_told_of_is_near_where_it_is_drawn() {
        let (feet, old) = ([0.0, 285.0, 0.0], Some([0.0, 186.0, 0.0]));
        assert!(!is_near(feet, old, || None));
        assert!(is_near(feet, old, || Some([0.0, 286.0, 0.0])));
        assert!(!is_near(feet, old, || Some([97.0, 286.0, 0.0])));
        assert!(is_near([0.0, 186.0, 0.0], old, || None));
        assert!(!is_near(feet, None, || None));
    }

    #[test]
    fn who_comes_back_to_a_structure_is_held_until_it_is_there_and_put_on_it() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::prelude::PlayersHost as _;

        isolated_assembly(
            "glue::contraptions::contacts::tests::who_comes_back_to_a_structure_is_held_until_it_is_there_and_put_on_it",
            || {
                let (mut s, _) = TestServer::with_carts(&[], |_| {});
                s.fake.join(1, 101);
                let me = s.player(1).unwrap().entity();
                s.standing.push((1, [0.5, 70.0, 0.5]));
                let place = [1.5, 1.0, 0.5];
                let told = |carrier: u32| {
                    let mut data = carrier.to_le_bytes().to_vec();
                    data.extend(place.map(f64::to_le_bytes).concat());
                    comes_back(&data);
                };
                // It moved on in the ticks this client took to have it.
                let at = [30.5, 72.5, 0.5];
                let turn = [0.0, 0.0, 0.0, 1.0];
                let floor = vec![[-0.5, -0.5, -0.5, 1.5, 0.5, 0.5]];
                let shape = Shape::new(floor, [0.0; 3], HashMap::new(), HashMap::new());
                let structure = shape.structure(at, turn, (at, turn), &|_| None);
                told(0);
                let mut feet = hold_back(&mut s, me, [0.5, 70.0, 0.5]);
                for _ in 0..5 {
                    let fell = [feet[0], feet[1] - 0.08, feet[2]];
                    s.standing[0].1 = fell;
                    assert_eq!(put_back(7, &structure, false), None);
                    feet = hold_back(&mut s, me, fell);
                    assert_eq!(feet, [0.5, 70.0, 0.5]);
                }
                // The server takes them along.
                assert_eq!(hold_back(&mut s, me, [20.0, 73.0, 0.5]), [20.0, 73.0, 0.5]);
                told(7);
                assert_eq!(put_back(8, &structure, false), None, "another's");
                let on = [31.5, 73.0, 0.5];
                assert_eq!(structure.spot_of(on), place, "as it is told back");
                assert_eq!(put_back(7, &structure, false), Some((on, true)));
                // Loading, it makes up for many ticks before the server lets go of them.
                for _ in 0..30 {
                    assert_eq!(put_back(7, &structure, false), Some((on, false)));
                }
                comes_back(&[]);
                assert_eq!(put_back(7, &structure, false), Some((on, false)), "let go");
                assert_eq!(put_back(7, &structure, true), None, "walks");
                assert!(BACK.get().is_none());
                told(0);
                comes_back(&[]);
                assert!(BACK.get().is_none(), "never put");
            },
        );
    }

    #[test]
    fn a_client_hears_where_its_player_is_let_off_the_seat_it_has_them_on() {
        use crate::glue::trains::test_server::TestServer;
        use crate::platform::prelude::PlayersHost as _;

        let (mut s, _) = TestServer::with_carts(&[], |_| {});
        s.fake.join(1, 101);
        let player = s.player(1).unwrap();
        let at = [0.1, -64.7, 1.0e7 / 3.0];
        seat_left(&mut s, player, at);
        let (to, channel, data) = s.sent.pop().unwrap();
        assert_eq!((to, channel.as_str()), (1, SEAT_LEFT));
        leaves_seat(&data);
        assert!(OFF.get().is_none(), "on no seat");
        let spot = Spot {
            at: [1.0, 2.0, 3.0],
            up: 0.5,
        };
        SEAT.set(Some((7, spot)));
        leaves_seat(&data[1..]);
        assert!(OFF.get().is_none(), "malformed");
        leaves_seat(&data);
        let off = OFF.take().unwrap();
        assert_eq!((off.carrier, off.spot, off.at), (7, spot, at));
        assert_eq!(SEAT.take(), None);
    }

    #[test]
    fn the_seats_in_use_reach_the_client_as_they_were() {
        use create_engine::seat::{Body, moving_seat};
        let body = Body {
            y_size: 1.8,
            attach: 0.6,
            custom: 0.0,
        };
        let seats = Seats(vec![
            moving_seat(7, [1, 2, -3], body),
            create_engine::train_controls::seat_on(u32::MAX, [0, 1, 4]),
        ]);
        let ctx = CodecContext::empty();
        for seats in [seats, Seats::default()] {
            let sent = encode_seats(&seats, &ctx, true).unwrap().unwrap();
            assert_eq!(decode_seats(&sent, &ctx).unwrap(), seats);
        }
    }

    #[test]
    fn a_turn_and_the_carriers_reach_the_client_as_they_were() {
        let ctx = CodecContext::empty();
        let turn = Some([0.0, 0.38268343, 0.0, 0.9238795]);
        let sent = encode_turn(&turn, &ctx, false).unwrap().unwrap();
        assert_eq!(decode_turn(&sent, &ctx).unwrap(), turn);
        let boats = Boats(vec![
            (5, [1.5, 0.5, -2.25]),
            (4_000_000_000, [0.0, 1.0, 3.0]),
        ]);
        let sent = encode_boats(&boats, &ctx, true).unwrap().unwrap();
        assert_eq!(decode_boats(&sent, &ctx).unwrap(), boats);
        let carriers = Carriers(vec![
            (3, Source::Carrier),
            (4_000_000_000, Source::Anchor([-5, 64, 7], 1)),
            (17, Source::Carriage(4_000_000_001, 2)),
        ]);
        let sent = encode_carriers(&carriers, &ctx, true).unwrap().unwrap();
        assert_eq!(decode_carriers(&sent, &ctx).unwrap(), carriers);
    }

    const TRAIN: u32 = 0x00C0_FFE1;

    /// A client whose player stands on the first of a train's two carriages, which goes `by` a tick,
    /// and the entities of the two. The other is `gap` behind it and `up` higher.
    fn aboard(
        [gap, up]: [f64; 2],
        by: [f32; 3],
    ) -> (crate::glue::trains::test_server::TestServer, [u32; 2]) {
        use crate::glue::trains::client_tests::{goes_on, knows};
        use crate::glue::trains::test_server::TestServer;
        use crate::platform::prelude::PlayersHost as _;

        let (mut s, _) = TestServer::with_carts(&[], register);
        for (uuid, id) in [(1, 101), (2, 102), (3, 103)] {
            s.fake.join(uuid, id);
        }
        s.me = Some(1);
        let me = s.player(1).unwrap().entity();
        s.in_reach = vec![me];
        let player = me.kind(&s);
        KINDS.set(Some(Rc::new(Kinds {
            player,
            ..Default::default()
        })));
        // The carriages face along x: their own z.
        let floor = vec![[-1.5, -0.5, -3.0, 1.5, 0.5, 3.0]];
        let shape = Arc::new(Shape::new(floor, [0.0; 3], HashMap::new(), HashMap::new()));
        let (shapes, _, carriers, ..) = super::keys().unwrap();
        let ids = [2, 3].map(|uuid| s.player(uuid).unwrap().entity().id());
        for id in ids {
            let holder = Holder::Entity(id);
            shapes.set(&mut s, holder, Some(shape.clone())).unwrap();
        }
        let list = vec![
            (ids[0], Source::Carriage(TRAIN, 0)),
            (ids[1], Source::Carriage(TRAIN, 1)),
        ];
        carriers.set(&mut s, Holder::Level, Carriers(list)).unwrap();
        let at = [100.0, 64.0, 0.0];
        knows(TRAIN, &[at, [at[0] - 6.0 - gap, at[1] + up, at[2]]], by);
        goes_on(TRAIN);
        crate::glue::equipment::sample_movement(&Default::default());
        s.standing = vec![(1, on_the_front(0.0))];
        s.standing
            .extend([2, 3].map(|uuid| (uuid, on_the_front(0.0))));
        s.velocity = [0.0, -0.0784, 0.0];
        (s, ids)
    }

    fn length(a: [f64; 3], b: [f64; 3]) -> f64 {
        (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
    }

    /// The point `x` from the middle of the front carriage's floor.
    fn on_the_front(x: f64) -> [f64; 3] {
        let c = Source::Carriage(TRAIN, 0).pose(0, 1.0).unwrap().centre;
        [c[0] + x, c[1] + 0.5, c[2]]
    }

    /// A client's player over the rear end of a carriage going along x, beside another one's, after
    /// they stood on it: whether it has them still a tick later, and whether they stepped up onto the other.
    fn leaves_the_rear(back: f64, next: [f64; 2], keys: [f32; 2]) -> (bool, bool) {
        use crate::glue::trains::client_tests::goes_on;

        let (mut s, ids) = aboard(next, [0.5, 0.0, 0.0]);
        client_pass(&mut s);
        assert_eq!(HELD.get(), Some(ids[0]), "stands on it");
        let [x, y, z] = on_the_front(-back);
        s.standing[0].1 = [x, y - 0.0784, z];
        goes_on(TRAIN);
        crate::glue::equipment::sample_movement(&crate::platform::MovementInput {
            move_vector: keys,
            ..Default::default()
        });
        client_pass(&mut s);
        let up = s.standing[0].1[1] - on_the_front(0.0)[1];
        (HELD.get() == Some(ids[0]), up > 0.2)
    }

    #[test]
    fn a_structure_no_one_can_place_yet_is_not_met_before_the_camera() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::a_structure_no_one_can_place_yet_is_not_met_before_the_camera",
            || {
                let (mut s, ids) = aboard([0.0, 0.0], [0.0; 3]);
                let (.., carriers, _, _, _) = super::keys().unwrap();
                let key = [1, 2, 3];
                let list = vec![(ids[0], Source::Anchor(key, 0))];
                carriers.set(&mut s, Holder::Level, Carriers(list)).unwrap();
                let at @ [x, y, z] = s.standing[1].1;
                let inside = [x + 1.4, y - 0.1, z];
                let mut goes = |before: HashMap<[i32; 3], u32>| {
                    super::super::stand_in::come_into_view(&mut s, before, |_| None);
                    STOOD.take();
                    (s.standing[0].1, s.standing[1].1) = (inside, at);
                    client_pass(&mut s);
                    s.standing[0].1 != inside
                };
                assert!(goes(HashMap::new()), "it is where its carrier is");
                assert!(!goes(HashMap::from([(key, ids[0])])));
            },
        );
    }

    #[test]
    fn who_came_back_to_a_train_keeps_their_place_as_the_server_lets_go() {
        use crate::glue::trains::client_tests::goes_on;

        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::who_came_back_to_a_train_keeps_their_place_as_the_server_lets_go",
            || {
                // At the rear end, which the next carriage comes over the place of.
                let (mut s, ids) = aboard([0.0, 0.0], [0.8, 0.3, 0.0]);
                let place = [0.5, 1.0, -2.2];
                let mut data = ids[0].to_le_bytes().to_vec();
                data.extend(place.map(f64::to_le_bytes).concat());
                comes_back(&data);
                for tick in 0..30 {
                    goes_on(TRAIN);
                    s.left.clear();
                    let feet = &mut s.standing[0].1;
                    *feet = [0, 1, 2].map(|i| feet[i] + s.velocity[i]);
                    client_pass(&mut s);
                    let [at, on] = [s.standing[0].1, on_the_front(-2.7)];
                    let off = [0, 1, 2].map(|i| at[i] - on[i]);
                    assert!(off.iter().all(|v| v.abs() < 0.01), "{tick}: {off:?}");
                    if tick == 5 {
                        comes_back(&[]);
                    }
                }
                assert!(BACK.get().is_none());
            },
        );
    }

    /// Their last hop is to where they were, so they rise in that tick as in any.
    #[test]
    fn who_is_back_on_what_goes_up_stays_on_it_through_a_freeze() {
        use crate::glue::trains::client_tests::goes_on;

        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::who_is_back_on_what_goes_up_stays_on_it_through_a_freeze",
            || {
                let (mut s, ids) = aboard([0.0, 0.0], [0.0, 0.49, 0.0]);
                client_pass(&mut s);
                for tick in 0..12 {
                    let frozen = tick == 8;
                    (0..if frozen { 30 } else { 1 }).for_each(|_| goes_on(TRAIN));
                    s.standing[0].1[1] += s.velocity[1];
                    s.velocity[1] = (s.velocity[1] - 0.08) * 0.98;
                    HOPPED.set(frozen);
                    client_pass(&mut s);
                    let off = length(s.standing[0].1, on_the_front(0.0));
                    assert!(off < 0.1, "{tick}: {off}");
                    assert_eq!(HELD.get(), Some(ids[0]), "{tick}");
                }
            },
        );
    }

    /// The game moved them by last tick's rise before their lift, slower now, takes them along.
    #[test]
    fn who_rose_with_a_lift_that_slows_down_while_they_are_put_back_stays_on_it() {
        use crate::glue::trains::client_tests::{goes_on, knows};

        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::who_rose_with_a_lift_that_slows_down_while_they_are_put_back_stays_on_it",
            || {
                let (mut s, ids) = aboard([0.0, 0.0], [0.0, 0.49, 0.0]);
                client_pass(&mut s);
                for _ in 0..4 {
                    goes_on(TRAIN);
                    s.standing[0].1[1] += s.velocity[1];
                    s.velocity[1] = (s.velocity[1] - 0.08) * 0.98;
                    client_pass(&mut s);
                }
                let at = Source::Carriage(TRAIN, 0).pose(0, 1.0).unwrap().centre;
                knows(TRAIN, &[at, [at[0] - 6.0, at[1], at[2]]], [0.0, 0.1, 0.0]);
                goes_on(TRAIN);
                s.standing[0].1[1] += s.velocity[1];
                client_pass(&mut s);
                assert!(length(s.standing[0].1, on_the_front(0.0)) < 0.01);
                assert_eq!(HELD.get(), Some(ids[0]));
            },
        );
    }

    #[test]
    fn another_player_is_drawn_where_they_stand_on_a_moving_train() {
        use crate::glue::trains::client_tests::goes_on;
        use crate::platform::prelude::PlayersHost as _;

        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::another_player_is_drawn_where_they_stand_on_a_moving_train",
            || {
                let (mut s, ids) = aboard([0.0, 0.0], [0.5, 0.0, 0.0]);
                client_pass(&mut s);
                s.fake.join(4, 104);
                s.standing.push((4, [90.0, 64.0, 0.0]));
                let (.., players) = super::keys().unwrap();
                for (tick, along) in [0.0; 6].into_iter().chain([1.0; 30]).enumerate() {
                    s.standing[0].1 = on_the_front(0.0);
                    goes_on(TRAIN);
                    // The server tells of this client's own player too.
                    let on = vec![(101, [9.0; 3]), (104, [0.5, 1.0, 0.5 + along])];
                    let holder = Holder::Entity(ids[0]);
                    players.set(&mut s, holder, Boats(on)).unwrap();
                    client_pass(&mut s);
                    let [me, other] = [0, 3].map(|i| s.standing[i].1);
                    assert!(length(on_the_front(0.0), me) < 0.01, "{tick}: {me:?}");
                    // The fake has one list for all carriers: they are on the last.
                    let off = |at, x| length(on_the_front(x - 6.0), at);
                    let least = off(other, 0.0)
                        .min(off(other, along))
                        .min(off(other, -along));
                    match tick {
                        ..6 => assert!(least < 0.001, "{tick}: {other:?}"),
                        // They walk there.
                        6 => assert!((least - 1.0 / 3.0).abs() < 0.001, "{least}"),
                        20.. => assert!(least < 0.01, "{tick}: {other:?}"),
                        _ => {}
                    }
                }
                assert!(still_told(&mut s, 104));
                // The server's word puts them behind, where they would push this player.
                let [me, other] = [1, 4].map(|p| s.player(p).unwrap());
                let ticks = |s: &mut crate::glue::trains::test_server::TestServer, player| {
                    use crate::glue::subsystem::Subsystem as _;
                    let host = crate::platform::HostSide::Client(s);
                    super::super::colliders::Colliders.player_tick_pre(host, player);
                };
                let there = s.standing[3].1;
                s.standing[3].1 = [90.0, 64.0, 0.0];
                ticks(&mut s, other);
                assert_eq!(
                    s.standing[3].1,
                    [90.0, 64.0, 0.0],
                    "only before one's own tick"
                );
                ticks(&mut s, me);
                assert_eq!(s.standing[3].1, there);
                let jumped = Boats(Vec::new());
                players.set(&mut s, Holder::Entity(ids[0]), jumped).unwrap();
                assert!(!still_told(&mut s, 104));
            },
        );
    }

    #[test]
    fn a_player_who_walks_off_a_carriage_by_the_keys_is_taken_on_over_the_gap() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::a_player_who_walks_off_a_carriage_by_the_keys_is_taken_on_over_the_gap",
            || {
                assert!(leaves_the_rear(3.4, [1.0, 0.0], [0.0, 1.0]).0, "walks");
                assert!(leaves_the_rear(3.4, [1.0, 0.0], [1.0, 0.0]).0, "sideways");
                assert!(
                    leaves_the_rear(3.4, [1.0, 0.0], [0.0, 0.0]).0,
                    "stops over it"
                );
            },
        );
    }

    #[test]
    fn only_who_walks_by_the_keys_goes_on_to_the_next_carriage() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::only_who_walks_by_the_keys_goes_on_to_the_next_carriage",
            || {
                assert!(leaves_the_rear(3.1, [0.1, 0.3], [0.0, 1.0]).1, "walks");
                assert!(leaves_the_rear(3.1, [0.1, 0.3], [1.0, 0.0]).1, "sideways");
                assert!(!leaves_the_rear(3.1, [0.1, 0.3], [0.0, 0.0]).1, "stands");
            },
        );
    }

    #[test]
    fn a_body_a_structure_carried_out_of_its_section_is_still_on_it() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::prelude::PlayersHost as _;
        isolated_assembly(
            "glue::contraptions::contacts::tests::a_body_a_structure_carried_out_of_its_section_is_still_on_it",
            || {
                let (mut s, _) = TestServer::with_carts(&[], |_| {});
                s.fake.join(1, 101);
                s.fake.join(2, 102);
                s.standing.push((1, [0.5, 65.0, 0.5]));
                let on = s.player(1).unwrap().entity();
                s.in_reach = vec![on];
                let player = on.kind(&s);
                KINDS.set(Some(Rc::new(Kinds {
                    player,
                    ..Default::default()
                })));
                let level = [0.0, 0.0, 0.0, 1.0];
                let at = [0.5, 64.5, 0.5];
                let floor = vec![[-1.5, -0.5, -1.5, 1.5, 0.5, 1.5]];
                let p = Placing {
                    carrier: s.player(2).unwrap().entity(),
                    shape: Arc::new(Shape::new(floor, [0.0; 3], HashMap::new(), HashMap::new())),
                    at,
                    rotation: level,
                    before: (at, level),
                    mounted: false,
                    held: None,
                };
                let placed = [p];
                server_pass(&mut s.level(), &placed);
                // The level's search no longer finds it.
                s.in_reach.clear();
                for _ in 0..=COLLIDING + 1 {
                    server_pass(&mut s.level(), &placed);
                }
                assert!(rides(s.level().dim, placed[0].carrier, on));
            },
        );
    }

    /// A body at rest on a floor of 3 by 3 blocks.
    struct Resting {
        server: crate::glue::trains::test_server::TestServer,
        carrier: EntityRef,
        shape: Arc<Shape>,
        at: [f64; 3],
        /// At rest it moves by itself every so many ticks: an item every fourth, a boat each.
        every: usize,
        ticks: usize,
    }

    impl Resting {
        fn on(top: f64, every: usize) -> Self {
            use crate::platform::prelude::PlayersHost as _;
            let (mut server, _) =
                crate::glue::trains::test_server::TestServer::with_carts(&[], |_| {});
            server.fake.join(1, 101);
            server.fake.join(2, 102);
            server.standing.push((1, [0.5, top, 0.5]));
            server.in_reach = vec![server.player(1).unwrap().entity()];
            // No type is the player's: the pass moves this body itself.
            KINDS.set(Some(Rc::new(Kinds::default())));
            RIDING.with_borrow_mut(HashMap::clear);
            let floor = vec![[-1.5, -0.5, -1.5, 1.5, 0.5, 1.5]];
            Self {
                carrier: server.player(2).unwrap().entity(),
                server,
                shape: Arc::new(Shape::new(floor, [0.0; 3], HashMap::new(), HashMap::new())),
                at: [0.5, top - 0.5, 0.5],
                every,
                ticks: 0,
            }
        }

        fn body(&self) -> EntityRef {
            self.server.in_reach[0]
        }

        fn tick(&mut self, by: [f64; 3]) {
            let server = &mut self.server;
            server.velocity[1] -= 0.04;
            if !server.grounded || self.ticks.is_multiple_of(self.every) {
                server.grounded = false;
                let y = &mut server.standing[0].1[1];
                let was = *y;
                *y += server.velocity[1];
                server.velocity[1] *= 0.98;
                // Only a move into another section files it anew.
                if (was / 16.0).floor() != (*y / 16.0).floor() {
                    server.left.clear();
                }
            }
            self.ticks += 1;
            let level = [0.0, 0.0, 0.0, 1.0];
            let before = (self.at, level);
            self.at = [0, 1, 2].map(|i| self.at[i] + by[i]);
            let placed = [Placing {
                carrier: self.carrier,
                shape: self.shape.clone(),
                at: self.at,
                rotation: level,
                before,
                mounted: false,
                held: None,
            }];
            server_pass(&mut self.server.level(), &placed);
        }

        /// The floor goes `far` along an axis, speeding up and slowing down, and stops.
        fn go(&mut self, axis: usize, far: f64, fastest: f64) {
            const GAIN: f64 = 0.0175;
            let (mut left, mut speed) = (far.abs(), 0.0_f64);
            while left > 0.0 {
                let stopping = (2.0 * GAIN * left).sqrt();
                speed = (speed + GAIN)
                    .min(fastest)
                    .min(stopping)
                    .max(GAIN)
                    .min(left);
                left -= speed;
                let mut by = [0.0; 3];
                by[axis] = speed * far.signum();
                self.tick(by);
            }
            // It falls after a floor that went down.
            for _ in 0..20 {
                self.tick([0.0; 3]);
            }
            let top = self.at[1] + 0.5;
            let feet = self.server.standing[0].1[1];
            assert!((feet - top).abs() < 0.01, "lost at {top}: {feet}");
        }
    }

    #[test]
    fn a_structure_keeps_a_resting_body_through_sections_up_and_down() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::a_structure_keeps_a_resting_body_through_sections_up_and_down",
            || {
                let mut r = Resting::on(65.0, 4);
                r.go(1, 40.0, 0.125);
                r.go(1, -40.0, 0.125);
            },
        );
    }

    #[test]
    fn a_body_on_a_still_floor_at_a_sections_border_is_not_teleported_but_kept() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::a_body_on_a_still_floor_at_a_sections_border_is_not_teleported_but_kept",
            || {
                for every in [1, 4] {
                    for rest in 100..104 {
                        for speed in [0.0625, 0.125, 1.0] {
                            for way in [1.0, -1.0] {
                                let mut r = Resting::on(80.0, every);
                                for _ in 0..rest {
                                    r.tick([0.0; 3]);
                                }
                                assert_eq!(r.server.teleports, [], "while still");
                                for far in [12.0, -12.0, -24.0, 24.0] {
                                    r.go(1, way * far, speed);
                                }
                            }
                        }
                    }
                }
            },
        );
    }

    #[test]
    fn a_body_that_leaves_a_floor_at_a_sections_border_is_filed_where_it_is() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::a_body_that_leaves_a_floor_at_a_sections_border_is_filed_where_it_is",
            || {
                for boards in [false, true] {
                    let mut r = Resting::on(80.0, 4);
                    for _ in 0..20 {
                        r.tick([0.0; 3]);
                    }
                    assert!(!r.server.left.is_empty());
                    r.server.standing[0].1 = [8.0, 85.0, 8.0];
                    if boards {
                        r.server.mounted = Some((r.body(), r.carrier));
                    }
                    r.server.in_reach.clear();
                    for _ in 0..=COLLIDING {
                        r.tick([0.0; 3]);
                    }
                    assert_eq!(r.server.left.is_empty(), !boards);
                    // A teleport would take it off what it got into.
                    assert_eq!(r.server.teleports.is_empty(), boards);
                }
            },
        );
    }

    #[test]
    fn a_body_on_a_moving_train_is_teleported_once_a_section() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::a_body_on_a_moving_train_is_teleported_once_a_section",
            || {
                for top in [80.0, 75.0] {
                    let mut r = Resting::on(top, 1);
                    r.go(0, 50.0, 0.25);
                    assert_eq!(r.server.teleports.len(), 3);
                }
            },
        );
    }

    #[test]
    fn a_player_on_a_moving_train_is_held_with_no_motion_along_it() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::a_player_on_a_moving_train_is_held_with_no_motion_along_it",
            || {
                let mut r = Resting::on(65.0, usize::MAX);
                KINDS.set(Some(Rc::new(Kinds {
                    player: r.body().kind(&r.server),
                    ..Default::default()
                })));
                (r.ticks, r.server.grounded) = (1, true);
                // Their client went along by more; the fall is what the server adds itself.
                r.server.standing[0].1 = [1.4, 65.0, 0.5];
                r.server.velocity = [0.9, -1.4, 0.0];
                r.tick([0.8, 0.0, 0.0]);
                assert_eq!(r.server.velocity, [0.0; 3]);
            },
        );
    }

    #[test]
    fn a_body_with_a_player_on_it_is_not_teleported() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::a_body_with_a_player_on_it_is_not_teleported",
            || {
                for by_player in [false, true] {
                    let mut r = Resting::on(65.0, 4);
                    let rider = r.server.rider(r.body());
                    if by_player {
                        KINDS.set(Some(Rc::new(Kinds {
                            player: rider.kind(&r.server),
                            ..Default::default()
                        })));
                    }
                    r.go(1, 20.0, 0.125);
                    assert_eq!(r.server.teleports.is_empty(), by_player);
                }
            },
        );
    }

    #[test]
    fn a_ridden_boat_that_hopped_off_the_floor_is_kept_and_filed_once_its_rider_is_off() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::a_ridden_boat_that_hopped_off_the_floor_is_kept_and_filed_once_its_rider_is_off",
            || {
                let mut r = Resting::on(65.0, 1);
                let rider = r.server.rider(r.body());
                KINDS.set(Some(Rc::new(Kinds {
                    player: rider.kind(&r.server),
                    ..Default::default()
                })));
                r.go(0, 40.0, 0.25);
                r.server.standing[0].1[1] += 1.0;
                r.server.velocity = [0.0; 3];
                r.server.grounded = false;
                r.go(0, 2.0, 0.1);
                assert_eq!(r.server.teleports, []);
                assert!(rider.stop_riding(&mut r.server));
                r.go(0, 2.0, 0.1);
                assert_eq!(r.server.teleports.len(), 1);
                let filed = r.server.left[0].1;
                assert_eq!(section(filed), section(r.server.standing[0].1));
            },
        );
    }

    #[test]
    fn a_steered_boat_that_went_into_another_section_by_itself_is_kept() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::contacts::tests::a_steered_boat_that_went_into_another_section_by_itself_is_kept",
            || {
                for carried in [40.0, 0.0] {
                    let mut r = Resting::on(65.0, 1);
                    let rider = r.server.rider(r.body());
                    KINDS.set(Some(Rc::new(Kinds {
                        player: rider.kind(&r.server),
                        ..Default::default()
                    })));
                    r.go(0, carried, 0.25);
                    // The game goes on filing it where it was.
                    r.server.left = vec![(r.body(), [0.5, 65.0, 0.5])];
                    for x in [&mut r.server.standing[0].1[0], &mut r.at[0]] {
                        *x += 48.0;
                    }
                    r.go(0, 1.0, 0.1);
                    r.server.standing[0].1[1] += 2.0;
                    r.server.velocity = [0.0; 3];
                    r.server.grounded = false;
                    for _ in 0..=COLLIDING + 1 {
                        r.tick([0.0; 3]);
                    }
                    for x in [&mut r.server.standing[0].1[0], &mut r.at[0]] {
                        *x += 16.0;
                    }
                    r.go(0, 1.0, 0.1);
                    assert!(rider.stop_riding(&mut r.server));
                    r.go(0, 1.0, 0.1);
                    assert_eq!(r.server.teleports.len(), 1);
                }
            },
        );
    }
}
