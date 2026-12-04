//! What touching a moving structure's blocks does (`ContraptionCollider.collideEntities`, rules in
//! `create_engine::contact`): after a level's tick the server runs it for the bodies other than
//! players, and each client after its tick for the bodies it sees but other players, its own
//! player once, as Create's runs on both sides. A client learns each structure's boxes, its
//! blocks that bounce, slide or climb, and its turn from attachments on its carrier, and finds the
//! carriers by a list on the level. A body's own move this tick is noted before the collider
//! stops it, for the motion it hit with.

use super::super::server::ServerLevel;
use super::super::states;
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::platform::{
    AttachmentDescriptor, AttachmentError, AttachmentKey, AttachmentSyncCodec, BlockState,
    ClientHost, CodecContext, Compound, EntityMoveEvent, EntityRef, Holder, Host,
    HostBlockStates as _, HostSideMut, LevelRef, LoopSide, MoveCause, PushReaction, Registrar,
    ServerHost, SoundPlay, SoundSource, Tag,
};
use create_engine::collider::Aabb;
use create_engine::contact::{self, Body, Contact, Structure, Surface};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

/// A structure's boxes in its carrier's frame, how far they are shifted from its own, and its
/// blocks that do something to what touches them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub boxes: Vec<Aabb>,
    pub shift: [f64; 3],
    pub surfaces: HashMap<[i32; 3], Surface>,
}

impl Shape {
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
    _: &CodecContext,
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
    Ok(Some(Compound::from([
        (
            "Boxes".into(),
            doubles(shape.boxes.iter().flatten().copied()),
        ),
        ("Shift".into(), doubles(shape.shift)),
        ("At".into(), Tag::IntArray(at)),
        ("Surfaces".into(), doubles(facts)),
    ])))
}

fn decode_shape(c: &Compound, _: &CodecContext) -> Result<Option<Arc<Shape>>, AttachmentError> {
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
    Ok(Some(Arc::new(Shape {
        boxes: boxes.as_chunks::<6>().0.to_vec(),
        shift: [shift[0], shift[1], shift[2]],
        surfaces,
    })))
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

/// The carriers of a level's structures, for its clients to find them by (a client's search of
/// the entities in a box does not visit them).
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
}

pub fn world_closed() {
    PUBLISHED.with_borrow_mut(HashMap::clear);
}

thread_local! {
    /// The server's: the carriers last published in each level.
    static PUBLISHED: RefCell<HashMap<usize, Vec<u32>>> = RefCell::new(HashMap::new());
    /// What each body moved by in its own move this tick, by side and id.
    static MOVED: RefCell<HashMap<(bool, u32), [f64; 3]>> = RefCell::new(HashMap::new());
    /// The client's: each carrier's turn at its last tick.
    static TURNED: RefCell<HashMap<u32, [f32; 4]>> = RefCell::new(HashMap::new());
}

/// `entity_move`: a body's own move, before the collider stops it.
pub fn moved(side: LoopSide, event: &EntityMoveEvent<'_>) {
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
}

/// The bodies near `p`'s boxes, but its carrier.
fn around(
    host: &dyn Host,
    level: LevelRef,
    p: &Placing,
    projectile: &dyn Fn(EntityRef) -> bool,
) -> Vec<EntityRef> {
    let reach = p
        .shape
        .boxes
        .iter()
        .flatten()
        .chain(&p.shape.shift)
        .fold(0.0_f64, |r, v| r.max(v.abs()))
        * 3.0_f64.sqrt()
        + 2.0;
    let lo = p.at.map(|v| v - reach);
    let hi = p.at.map(|v| v + reach);
    let mut found = level.entities_in(host, lo, hi).unwrap_or_default();
    found.retain(|e| *e != p.carrier && collides(host, p, *e, projectile));
    found
}

const HANGING: [&str; 4] = [
    "minecraft:item_frame",
    "minecraft:glow_item_frame",
    "minecraft:painting",
    "minecraft:leash_knot",
];

/// `AbstractContraptionEntity.canCollideWith`.
fn collides(
    host: &dyn Host,
    p: &Placing,
    e: EntityRef,
    projectile: &dyn Fn(EntityRef) -> bool,
) -> bool {
    let Some(kind) = e.kind(host).map(|k| k.name(host)) else {
        return false;
    };
    if e.no_physics(host) == Some(true) || HANGING.contains(&kind.as_str()) {
        return false;
    }
    if kind.ends_with("minecart") {
        return !p.mounted;
    }
    if kind == super::seats::ENTITY_TYPE || projectile(e) || e.vehicle(host).is_some() {
        return false;
    }
    let mut riding = p.carrier.vehicle(host);
    while let Some(v) = riding {
        if v == e {
            return false;
        }
        riding = v.vehicle(host);
    }
    matches!(
        e.piston_push_reaction(host),
        Ok(Some(PushReaction::PushPull))
    )
}

fn body(host: &dyn Host, e: EntityRef, client: bool, client_player: bool) -> Option<Body> {
    let position = e.position(host)?;
    let [min, max] = e.bounding_box(host)?;
    let velocity = e.delta_movement(host)?;
    let living = host.living(e);
    let kind = e.kind(host).map(|k| k.name(host));
    let player = kind.as_deref() == Some("minecraft:player");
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
        item: kind.as_deref() == Some("minecraft:item"),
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
    for p in placed {
        let surfaces = &p.shape.surfaces;
        let surface = |o: [i32; 3]| surfaces.get(&o).copied();
        let s = p.shape.structure(p.at, p.rotation, p.before, &surface);
        let projectile = |e| lv.host.projectile(e).is_some();
        let near = around(&*lv.host, lv.level, p, &projectile);
        for e in near {
            let kind = e.kind(&*lv.host).map(|k| k.name(&*lv.host));
            if kind.as_deref() == Some("minecraft:player") || e.is_alive(&*lv.host) != Some(true) {
                continue;
            }
            let Some(b) = body(&*lv.host, e, false, false) else {
                continue;
            };
            let Some(c) = contact::touch(&s, &b) else {
                continue;
            };
            apply(&mut *lv.host, e, &c);
            if c.velocity.is_some() {
                let _ = e.sync_velocity(&mut *lv.host);
            }
            if c.bounced {
                let at = b.position;
                lv.level.play_sound(
                    &mut *lv.host,
                    SLIME_FALL,
                    at,
                    SoundSource::Blocks,
                    0.5,
                    1.0,
                    None,
                );
            }
        }
    }
    forget_moves(false);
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
        };
        let surfaces = &shape.surfaces;
        let surface = |o: [i32; 3]| surfaces.get(&o).copied();
        let s = shape.structure(p.at, p.rotation, p.before, &surface);
        let mut skip_me = false;
        for e in around(&*host, level, &p, &|_| false) {
            let kind = e.kind(&*host).map(|k| k.name(&*host));
            let mine = e == me;
            if (kind.as_deref() == Some("minecraft:player") && !mine)
                || (mine && (skip_me || spectating))
                || e.is_alive(&*host) != Some(true)
            {
                continue;
            }
            skip_me |= mine;
            let Some(b) = body(&*host, e, true, mine) else {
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

/// How far from the client's player carriers are looked for, in blocks.
const SEARCH: f64 = 96.0;

pub fn client_reset() {
    TURNED.with_borrow_mut(HashMap::clear);
    forget_moves(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shape_reaches_the_client_as_it_was() {
        let ctx = CodecContext::empty();
        let shape = Some(Arc::new(Shape {
            boxes: vec![
                [-0.5, -0.5, -0.5, 1.5, 0.5, 0.5],
                [0.0, 0.5, 0.25, 1.0, 1.5, 0.5],
            ],
            shift: [0.25, -1.0, 0.0],
            surfaces: HashMap::from([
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
        }));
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
