//! What touching a moving structure's blocks does (`ContraptionCollider.collideEntities`, rules in
//! `create_engine::contact`): after a level's tick the server runs it for the bodies other than
//! players, and each client after its tick for the bodies it sees but other players, its own
//! player once, as Create's runs on both sides. A client learns each structure's boxes, its
//! blocks that bounce, slide or climb, and its turn from attachments on its carrier, and finds the
//! carriers by a list on the level. A body's own move this tick is noted before the collider
//! stops it, for the motion it hit with. A client also learns the structure's blocks with a side
//! open to the air, and kicks up their particles under the bodies it sees sprinting on them
//! (`EntityContraptionInteractionMixin.create$onSpawnSprintParticle`).

use super::super::server::ServerLevel;
use super::super::states;
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::platform::{
    AttachmentDescriptor, AttachmentError, AttachmentKey, AttachmentSyncCodec, BlockState,
    ClientHost, CodecContext, Compound, EntityMoveEvent, EntityRef, EntityTypeKey, Holder, Host,
    HostBlockStates as _, HostSideMut, LevelRef, LoopSide, MoveCause, PushReaction, Registrar,
    ServerHost, SoundPlay, SoundSource, Tag,
};
use create_engine::collider::Aabb;
use create_engine::contact::{self, Body, Candidate, Contact, Structure, Surface};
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
    reach: f64,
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
)>;

/// A level's carriers, by entity id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Carriers(Vec<u32>);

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

fn encode_carriers(
    ids: &Carriers,
    _: &CodecContext,
    _: bool,
) -> Result<Option<Compound>, AttachmentError> {
    let ids = ids
        .0
        .iter()
        .map(|id| i32::from_ne_bytes(id.to_ne_bytes()))
        .collect();
    Ok(Some(Compound::from([("Ids".into(), Tag::IntArray(ids))])))
}

fn decode_carriers(c: &Compound, _: &CodecContext) -> Result<Carriers, AttachmentError> {
    match c.get(&"Ids".into()) {
        Some(Tag::IntArray(ids)) => Ok(Carriers(
            ids.iter()
                .map(|id| u32::from_ne_bytes(id.to_ne_bytes()))
                .collect(),
        )),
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
    match (shape, turn, carriers) {
        (Ok(shape), Ok(turn), Ok(carriers)) => {
            if let Ok(mut slot) = KEYS.write() {
                *slot = Some((shape, turn, carriers));
            }
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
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
    if let Some((key, _, _)) = keys() {
        let holder = Holder::Entity(carrier.id());
        let _ = key.set(&mut *host, holder, Some(shape));
        let _ = key.sync_data(host, holder);
    }
}

/// The carrier's boxes turned to `rotation`.
pub fn set_turn(host: &mut dyn ServerHost, carrier: EntityRef, rotation: [f32; 4]) {
    if let Some((_, key, _)) = keys() {
        let holder = Holder::Entity(carrier.id());
        let _ = key.set(&mut *host, holder, Some(rotation));
        let _ = key.sync_data(host, holder);
    }
}

/// A carrier that is not a stand-in stopped carrying a structure.
pub fn forget(host: &mut dyn ServerHost, carrier: EntityRef) {
    if let Some((shape, turn, _)) = keys() {
        let holder = Holder::Entity(carrier.id());
        let _ = shape.remove(&mut *host, holder);
        let _ = turn.remove(&mut *host, holder);
        let _ = shape.sync_data(host, holder);
        let _ = turn.sync_data(host, holder);
    }
}

/// The carriers of a level's structures, for its clients to find them by: a client's
/// `visit_entities_in` skips general entities such as the stand-ins (to be reported upstream).
pub fn publish_carriers(lv: &mut ServerLevel<'_>, mut ids: Vec<u32>) {
    ids.sort_unstable();
    let dim = lv.dim;
    if PUBLISHED.with_borrow(|p| p.get(&dim) == Some(&ids)) {
        return;
    }
    if let Some((_, _, key)) = keys() {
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
    ACTIVE.set(false);
}

thread_local! {
    /// The server's: the carriers last published in each level.
    static PUBLISHED: RefCell<HashMap<usize, Vec<u32>>> = RefCell::new(HashMap::new());
    /// What each body moved by in its own move this tick, by side and id.
    static MOVED: RefCell<HashMap<(bool, u32), [f64; 3]>> = RefCell::new(HashMap::new());
    /// The client's: each carrier's turn at its last tick.
    static TURNED: RefCell<HashMap<u32, [f32; 4]>> = RefCell::new(HashMap::new());
    /// The server's: the bodies touching each level's structures, or about to land on them,
    /// whose next fall is not counted (Create zeroes `fallDistance` on each tick of contact).
    static SAFE: RefCell<HashMap<usize, HashSet<u32>>> = RefCell::new(HashMap::new());
    /// Whether this side has structures near enough to touch anything.
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static KINDS: RefCell<Option<Rc<Kinds>>> = const { RefCell::new(None) };
}

/// The entity types the passes tell apart.
#[derive(Default)]
struct Kinds {
    player: Option<EntityTypeKey>,
    item: Option<EntityTypeKey>,
    seat: Option<EntityTypeKey>,
    minecarts: HashSet<EntityTypeKey>,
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
        if name.ends_with("minecart") {
            k.minecarts.insert(key);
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
    if side == LoopSide::Server && SAFE.with_borrow(|s| s.values().any(|ids| ids.contains(&entity)))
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
    /// The server's: where the carrier and its boxes' turn go next tick.
    pub next: Option<([f64; 3], [f32; 4])>,
}

/// The bodies near `p`'s boxes, but its carrier, that it touches (`canCollideWith`).
fn around(
    host: &dyn Host,
    level: LevelRef,
    p: &Placing,
    kinds: &Kinds,
    projectile: &dyn Fn(EntityRef, Option<EntityTypeKey>) -> bool,
) -> Vec<EntityRef> {
    let reach = p.shape.reach + REACH;
    let lo = p.at.map(|v| v - reach);
    let hi = p.at.map(|v| v + reach);
    let mut found = level.entities_in(host, lo, hi).unwrap_or_default();
    found.retain(|e| *e != p.carrier && collides(host, p, *e, kinds, projectile));
    found
}

/// How far past its boxes a structure looks for bodies: a tick of the fastest fall.
const REACH: f64 = 4.0;

fn collides(
    host: &dyn Host,
    p: &Placing,
    e: EntityRef,
    kinds: &Kinds,
    projectile: &dyn Fn(EntityRef, Option<EntityTypeKey>) -> bool,
) -> bool {
    let kind = e.kind(host);
    let carrying =
        std::iter::successors(p.carrier.vehicle(host), |v| v.vehicle(host)).any(|v| v == e);
    let candidate = Candidate {
        // Players are left out of the server's pass, and the client skips its own spectating one.
        spectator: false,
        no_physics: e.no_physics(host) == Some(true),
        hanging: e.is_hanging(host) == Ok(Some(true)),
        minecart: kind.is_some_and(|k| kinds.minecarts.contains(&k)),
        fixture: kind.is_some() && kind == kinds.seat,
        projectile: projectile(e, kind),
        riding: e.vehicle(host).is_some(),
        carrying,
        pushed_normally: e.piston_push_reaction(host) == Ok(Some(PushReaction::PushPull)),
    };
    contact::can_collide(&candidate, p.mounted)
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

const SLIME_FALL: &str = "minecraft:block.slime_block.fall";

/// After a server level's tick: the bodies but players touching the structures `placed`.
pub fn server_pass(lv: &mut ServerLevel<'_>, placed: &[Placing]) {
    let kinds = kinds(&*lv.host);
    let mut safe = HashSet::new();
    for p in placed {
        let surfaces = &p.shape.surfaces;
        let surface = |o: [i32; 3]| surfaces.get(&o).copied();
        let s = p.shape.structure(p.at, p.rotation, p.before, &surface);
        let after = p
            .next
            .map(|(at, turn)| p.shape.structure(at, turn, (p.at, p.rotation), &surface));
        let projectile = |e, _| lv.host.projectile(e).is_some();
        let near = around(&*lv.host, lv.level, p, &kinds, &projectile);
        for e in near {
            let kind = e.kind(&*lv.host);
            if (kind.is_some() && kind == kinds.player) || e.is_alive(&*lv.host) != Some(true) {
                continue;
            }
            let Some(mut b) = body(&*lv.host, e, &kinds, false, false) else {
                continue;
            };
            let c = contact::touch(&s, &b);
            if let Some(c) = &c {
                apply(&mut *lv.host, e, c);
                if c.velocity.is_some() {
                    let _ = e.sync_velocity(&mut *lv.host);
                }
                if c.bounced {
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
            if after.is_some() {
                let v = c.and_then(|c| c.velocity).unwrap_or(b.velocity);
                b.velocity = v;
                b.moved = falling(v);
            }
            let lands = after
                .as_ref()
                .is_some_and(|a| contact::touch(a, &b).is_some_and(|c| contact::spares_fall(&c)));
            if c.is_some_and(|c| contact::spares_fall(&c)) || lands {
                safe.insert(e.id());
            }
        }
    }
    SAFE.with_borrow_mut(|m| m.insert(lv.dim, safe));
    forget_moves(false);
}

/// A living body's next move from velocity `v`: `LivingEntity.travel` takes gravity and drag
/// before it moves.
fn falling(v: [f64; 3]) -> [f64; 3] {
    [v[0], (v[1] - 0.08) * 0.98, v[2]]
}

/// After a client tick: the bodies this client sees but other players touching the structures
/// whose carriers are near its player.
pub fn client_pass(host: &mut dyn ClientHost) {
    let Some(player) = host.local_player() else {
        forget_moves(true);
        return;
    };
    let me = player.entity();
    let spectating = player.is_spectator(&*host) == Some(true);
    let (Some(level), Some(feet)) = (player.level(&*host), me.position(&*host)) else {
        forget_moves(true);
        return;
    };
    let Some((shape_key, turn_key, carriers_key)) = keys() else {
        return;
    };
    let ids = carriers_key
        .get_existing(&mut *host, Holder::Level, |v| v.map(|c| c.0.clone()))
        .ok()
        .flatten()
        .unwrap_or_default();
    let near: Vec<EntityRef> = ids
        .into_iter()
        .filter_map(|id| host.entity(id))
        .filter(|c| {
            c.position(&*host)
                .is_some_and(|at| (0..3).all(|i| (at[i] - feet[i]).abs() <= SEARCH))
        })
        .collect();
    ACTIVE.set(!near.is_empty());
    let kinds = kinds(&*host);
    let projectile =
        |_, kind: Option<EntityTypeKey>| kind.is_some_and(|k| kinds.projectiles.contains(&k));
    let mut seen = HashMap::new();
    for carrier in near {
        let holder = Holder::Entity(carrier.id());
        let Ok(Some(shape)) = shape_key.get_existing(&mut *host, holder, |v| v.cloned().flatten())
        else {
            continue;
        };
        let rotation = turn_key
            .get_existing(&mut *host, holder, |v| v.copied().flatten())
            .ok()
            .flatten()
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let (Some(at), Some(was)) = (carrier.position(&*host), carrier.previous_position(&*host))
        else {
            continue;
        };
        let turned = TURNED.with_borrow(|t| t.get(&carrier.id()).copied());
        seen.insert(carrier.id(), rotation);
        let p = Placing {
            carrier,
            shape: shape.clone(),
            at,
            rotation,
            before: (was, turned.unwrap_or(rotation)),
            mounted: carrier.vehicle(&*host).is_some(),
            next: None,
        };
        let surfaces = &shape.surfaces;
        let surface = |o: [i32; 3]| surfaces.get(&o).copied();
        let s = shape.structure(p.at, p.rotation, p.before, &surface);
        let mut skip_me = false;
        for e in around(&*host, level, &p, &kinds, &projectile) {
            kick_up(host, level, &shape, &s, e);
            let kind = e.kind(&*host);
            let mine = e == me;
            if (kind.is_some() && kind == kinds.player && !mine)
                || (mine && (skip_me || spectating))
                || e.is_alive(&*host) != Some(true)
            {
                continue;
            }
            skip_me |= mine;
            let Some(b) = body(&*host, e, &kinds, true, mine) else {
                continue;
            };
            let Some(c) = contact::touch(&s, &b) else {
                continue;
            };
            apply(&mut *host, e, &c);
            if c.bounced && mine {
                let sound =
                    SoundPlay::at(SLIME_FALL, SoundSource::Blocks, b.position).with_volume(0.5);
                host.play_local_sound(&sound, 0);
            }
        }
    }
    TURNED.with_borrow_mut(|t| *t = seen);
    forget_moves(true);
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

pub fn client_reset() {
    ACTIVE.set(false);
    KINDS.with_borrow_mut(|k| *k = None);
    TURNED.with_borrow_mut(HashMap::clear);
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
    fn a_turn_and_the_carriers_reach_the_client_as_they_were() {
        let ctx = CodecContext::empty();
        let turn = Some([0.0, 0.38268343, 0.0, 0.9238795]);
        let sent = encode_turn(&turn, &ctx, false).unwrap().unwrap();
        assert_eq!(decode_turn(&sent, &ctx).unwrap(), turn);
        let carriers = Carriers(vec![3, 4_000_000_000, 17]);
        let sent = encode_carriers(&carriers, &ctx, true).unwrap().unwrap();
        assert_eq!(decode_carriers(&sent, &ctx).unwrap(), carriers);
    }
}
