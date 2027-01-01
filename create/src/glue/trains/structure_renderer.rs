//! Moving structures riding the rails as players see them (`ContraptionEntityRenderer`): one
//! client renderer on each level's `create:carriage_contraption` stand-in draws a carriage's
//! blocks, its block entities and actors, then its bogeys (`CarriageContraptionEntityRenderer`,
//! `CarriageContraptionVisual`, `StandardBogeyVisual`), and one on a cart's rider,
//! `create:contraption`, draws the cart's structure (`OrientedContraptionEntity`).
//!
//! The server syncs each of them the blocks of its structure as they are carried (`sync`,
//! `sync_cart`: the same rows a bearing's structure sends, `draw::blocks_tags`) when its blocks
//! change, and again when a tank it carries changed, on `MountedStorageManager`'s cooldown. A
//! client tick records what they draw (`client_tick`, `draw::draw_blocks` into a `Recorder`:
//! `renderBlockEntities` reads the level, which `submit` cannot; a carried tank still easing to its
//! level is recorded again each tick), and `submit` replays the
//! recording under the pose the structure has. A carriage's comes from the client's train store
//! (`client::carriage_now`) with the portal's cutoff (`getRenderedBlocks`: the blocks it hides are
//! left out of the recording and those on its seam are drawn as purple stained glass, with no block
//! entity or actor; a bogey over the seam is not drawn); a cart's is synced beside its
//! blocks (`CartPose`) and turned as `OrientedContraptionEntity.applyLocalTransforms` does. A
//! structure with nothing moving in it is recorded once; one with actors, controls, a burner or
//! block entity data is recorded again each tick, so its actors advance by ticks, not by frames.
//! Their display boards' text is drawn in the world each frame, in its alpha
//! (`submit_carried_boards`).

use super::super::contraptions::actor_draw::{self, Drawing, Motion};
use super::super::contraptions::actors;
use super::super::contraptions::colliders::{self, Owner};
use super::super::contraptions::draw::{self, Drawn, Lighting, WorldPose};
use super::super::contraptions::recorded::{Recorder, Recording};
use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::client::{self, Standing};
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentError, AttachmentKey, AttachmentSyncCodec,
    BlockEntityDrawContext, ClientHost, Compound, EntityRef, EntityRenderState, EntityRenderer,
    Holder, Registrar, Tag, WorldRenderView,
};
use create_engine::math::{Mat4, Vec3};
use create_engine::mounted::{self, ClientTurn, Orientation, StorageSync};
use create_engine::trains::{LocalRange, Slice, block_coord};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

const UP: [f32; 3] = [0.0, 1.0, 0.0];

/// Ticks a carriage may go unseen before its recording is dropped.
const UNSEEN_TICKS: u64 = 40;

/// The key of the structure an entity of the types draws, issued by `register`.
static CARRIED: RwLock<Option<AttachmentKey<Option<Arc<Shown>>>>> = RwLock::new(None);
/// The key of the pose a cart's rider draws its structure at, issued by `register`.
static POSED: RwLock<Option<AttachmentKey<Option<CartPose>>>> = RwLock::new(None);

fn issued() -> Option<AttachmentKey<Option<Arc<Shown>>>> {
    CARRIED.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn issued_pose() -> Option<AttachmentKey<Option<CartPose>>> {
    POSED.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What a structure is: a carriage of a train, or a cart's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Subject {
    Carriage { train: u32, car: usize },
    Cart,
}

/// What an entity draws: which structure, the number of this version of its blocks, and the
/// blocks as `draw::blocks_tags` writes them (with the train and carriage of a carriage's).
pub struct Shown {
    subject: Subject,
    rev: i32,
    data: Compound,
}

/// A structure's blocks are sent, never saved: the owner of a cart's rider saves them already, and
/// a carriage is made again from its train.
const SAVED: AttachmentCodec<Option<Arc<Shown>>> = AttachmentCodec {
    encode: |_, _| Ok(None),
    decode: |_, _| Ok(None),
};

const WIRE: AttachmentSyncCodec<Option<Arc<Shown>>> = AttachmentSyncCodec {
    encode: |shown, _, _| Ok(shown.as_ref().map(|s| s.data.clone())),
    decode: |data, _| Shown::decode(data).map(|s| Some(Arc::new(s))),
};

impl Shown {
    fn decode(data: &Compound) -> Result<Shown, AttachmentError> {
        let int = |key: &str| match data.get(&key.into()) {
            Some(Tag::Int(v)) => Ok(*v),
            _ => Err(AttachmentError::Decode),
        };
        let subject = if data.contains_key(&"Train".into()) {
            Subject::Carriage {
                train: int("Train")?.cast_unsigned(),
                car: usize::try_from(int("Car")?).map_err(|_| AttachmentError::Decode)?,
            }
        } else {
            Subject::Cart
        };
        Ok(Shown {
            subject,
            rev: int("Rev")?,
            data: data.clone(),
        })
    }

    /// Where its actors keep their state, for `entity`: a place of its own, far from any
    /// structure's anchor (blocks drawn riding read their position from it, with a block's offset
    /// and far up).
    fn anchor(&self, entity: u32) -> [i32; 3] {
        match self.subject {
            Subject::Carriage { train, car } => carriage_anchor(train, car),
            Subject::Cart => [-((entity % 400_000) as i32 + 1) * 4096, 0, 0],
        }
    }
}

/// [`Shown::anchor`] of a carriage.
pub fn carriage_anchor(train: u32, car: usize) -> [i32; 3] {
    [
        (train % 400_000) as i32 * 4096,
        (car % 400_000) as i32 * 4096,
        0,
    ]
}

/// Where a cart's structure stands for its rider, as `OrientedContraptionEntity` has it: the
/// rider is a passenger of the cart, so what the client draws is relative to it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CartPose {
    /// From the rider to the structure's pivot, its anchor block's centre.
    offset: [f32; 3],
    /// `prevYaw` and `yaw`.
    yaw: [f32; 2],
    /// `prevPitch` and `pitch`.
    pitch: [f32; 2],
    /// `getInitialYaw`.
    initial: f32,
    /// How far the cart moved this tick, in the world.
    motion: [f32; 3],
}

const POSE_CODEC: AttachmentCodec<Option<CartPose>> = AttachmentCodec {
    encode: |pose, _| pose_to_nbt(pose),
    decode: |data, _| CartPose::decode(data).map(Some),
};

const POSE_WIRE: AttachmentSyncCodec<Option<CartPose>> = AttachmentSyncCodec {
    encode: |pose, _, _| pose_to_nbt(pose),
    decode: |data, _| CartPose::decode(data).map(Some),
};

fn pose_to_nbt(pose: &Option<CartPose>) -> Result<Option<Compound>, AttachmentError> {
    Ok(pose.as_ref().map(CartPose::encode))
}

impl CartPose {
    /// This pose, turned as in this client tick.
    fn turned(self, s: &mut Shared, rider: u32) -> CartPose {
        let first = ClientTurn::at(self.yaw[1], self.pitch[1]);
        let ClientTurn { yaw, pitch } = *s.turns.entry(rider).or_insert(first);
        CartPose { yaw, pitch, ..self }
    }

    fn encode(&self) -> Compound {
        let floats = self
            .offset
            .into_iter()
            .chain(self.yaw)
            .chain(self.pitch)
            .chain([self.initial])
            .chain(self.motion)
            .map(|v| Tag::Float(v.to_bits()))
            .collect();
        Compound::from([("Pose".into(), Tag::List(floats))])
    }

    fn decode(data: &Compound) -> Result<CartPose, AttachmentError> {
        let Some(Tag::List(list)) = data.get(&"Pose".into()) else {
            return Err(AttachmentError::Decode);
        };
        let floats: Vec<f32> = list
            .iter()
            .filter_map(|t| match t {
                Tag::Float(bits) => Some(crate::glue::finite_f32(f32::from_bits(*bits))),
                _ => None,
            })
            .collect();
        let &[ox, oy, oz, y0, y1, p0, p1, initial, mx, my, mz] = floats.as_slice() else {
            return Err(AttachmentError::Decode);
        };
        Ok(CartPose {
            offset: [ox, oy, oz],
            yaw: [y0, y1],
            pitch: [p0, p1],
            initial,
            motion: [mx, my, mz],
        })
    }
}

/// Declares the structures' synced blocks and a cart's synced pose.
pub fn register(r: &mut dyn Registrar) {
    match r.register_attachment_type(
        AttachmentDescriptor::new("create:carried_structure_blocks", || None::<Arc<Shown>>)
            .serialize(SAVED)
            .sync(WIRE),
    ) {
        Ok(key) => *CARRIED.write().unwrap_or_else(|e| e.into_inner()) = Some(key),
        Err(e) => crate::create_log!("[create] declaring a carried structure's blocks: {e:?}"),
    }
    match r.register_attachment_type(
        AttachmentDescriptor::new("create:cart_pose", || None::<CartPose>)
            .serialize(POSE_CODEC)
            .sync(POSE_WIRE),
    ) {
        Ok(key) => *POSED.write().unwrap_or_else(|e| e.into_inner()) = Some(key),
        Err(e) => crate::create_log!("[create] declaring a cart's pose: {e:?}"),
    }
}

pub fn renderers(renderers: &mut dyn crate::platform::EntityRenderers) {
    renderers.register(colliders::CARRIAGE.to_owned(), Arc::new(Renderer));
    renderers.register(super::carts::CONTRAPTION.to_owned(), Arc::new(Renderer));
}

// ---------------------------------------------------------------------------------------------
// Server

/// A carriage by level, train and carriage.
type CarriageKey = (usize, u32, usize);

/// What a cart rider was last given: its blocks' hash, its pose and the tick, and when its
/// changed storage may be sent again.
#[derive(Clone, Copy)]
struct CartSent {
    hash: u64,
    pivot: [f64; 3],
    pose: CartPose,
    tick: i64,
    sync: StorageSync,
}

thread_local! {
    /// What each carriage's stand-in was last given, by level, train and carriage: the stand-in's
    /// entity and its blocks' hash, and when its changed storage may be sent again.
    static SYNCED: RefCell<HashMap<CarriageKey, (u32, u64, StorageSync)>> =
        RefCell::new(HashMap::new());
}

static REVISION: AtomicI32 = AtomicI32::new(1);

thread_local! {
    /// What each cart rider was last given, by level and rider's entity: its blocks' hash, its
    /// pose, and the tick.
    static CART_SYNCED: RefCell<HashMap<(usize, u32), CartSent>> =
        RefCell::new(HashMap::new());
}

/// The world closed.
pub fn forget() {
    SYNCED.with_borrow_mut(HashMap::clear);
    CART_SYNCED.with_borrow_mut(HashMap::clear);
}

/// After the carriage's stand-in was placed (`colliders::place`): clients in the level get its
/// blocks (`blocks`, hashing to `hash`) when the stand-in is new or they changed, and again when
/// a tank it carries changed, once the sync cooldown is out (`MountedStorageManager.tick`).
pub fn sync(
    lv: &mut ServerLevel<'_>,
    train: u32,
    car: usize,
    hash: u64,
    blocks: impl FnOnce() -> Vec<([i32; 3], u32)>,
) {
    let dim = lv.dim;
    let (Some(carrier), Some(key)) = (
        colliders::carrier(dim, Owner::Carriage(train, car)),
        issued(),
    ) else {
        return;
    };
    let stamp = (carrier.id(), hash);
    let storage = super::cargo::key(train, car);
    let send = SYNCED.with_borrow_mut(|s| match s.get_mut(&(dim, train, car)) {
        Some((id, h, sync)) if (*id, *h) == stamp => {
            sync.tick(|| actors::dirty_serial(dim, storage))
        }
        _ => {
            // Given whole, with the tanks as they are.
            s.insert(
                (dim, train, car),
                (
                    stamp.0,
                    stamp.1,
                    StorageSync::given(actors::dirty_serial(dim, storage)),
                ),
            );
            true
        }
    });
    if !send {
        return;
    }
    let mut data = Compound::new();
    draw::blocks_tags(
        &mut data,
        "",
        lv,
        super::cargo::key(train, car),
        &blocks(),
        super::car_text,
    );
    let (rows, actors) = super::actors::client_rows(lv, train, car);
    data.insert(rows.into(), actors);
    data.insert("Train".into(), Tag::Int(train.cast_signed()));
    data.insert(
        "Car".into(),
        Tag::Int(i32::try_from(car).unwrap_or(i32::MAX)),
    );
    data.insert(
        "Rev".into(),
        Tag::Int(REVISION.fetch_add(1, Ordering::Relaxed)),
    );
    // A carriage whose blocks do not fit a synced attachment is not drawn.
    match Shown::decode(&data) {
        Ok(shown) => {
            if let Err(e) = key.set(
                &mut *lv.host,
                Holder::Entity(carrier.id()),
                Some(Arc::new(shown)),
            ) {
                crate::create_log!(
                    "[create] carriage {car} of train {train} cannot be drawn: {e:?}"
                );
            }
        }
        Err(e) => crate::create_log!("[create] carriage {car} of train {train}: {e:?}"),
    }
}

/// A cart's structure as its rider's tick has it.
pub struct CartStructure<'a> {
    /// The structure's pivot, its anchor block's centre, in the world.
    pub pivot: [f64; 3],
    pub initial: f32,
    pub turn: Orientation,
    pub blocks: &'a [([i32; 3], u32)],
    /// Where its mounted storage's changes are kept (`actors::dirty_serial`).
    pub storage: [i32; 3],
    /// What its block entities hold (`actors::held_to_nbt`).
    pub held: Option<&'a Tag>,
}

/// How far a cart's structure went this tick, from the tick and place it was last sent for and what
/// it had moved then: where it is less where it was (`context.motion`), not the cart's velocity, as
/// a powered rail speeds a cart up past what it moves in a tick. None the tick it is new.
fn moved(last: Option<(i64, [f64; 3], [f32; 3])>, now: i64, pivot: [f64; 3]) -> [f32; 3] {
    match last {
        Some((tick, _, motion)) if tick == now => motion,
        Some((_, was, _)) => std::array::from_fn(|i| (pivot[i] - was[i]) as f32),
        None => [0.0; 3],
    }
}

/// A cart rider's tick: clients in the level get its structure's blocks when the rider is new or
/// they changed, and its pose when that changed (`OrientedContraptionEntity`'s `yaw`, `prevYaw`
/// and `pitch`, which Create's own entity keeps on both sides).
pub fn sync_cart(lv: &mut ServerLevel<'_>, rider: EntityRef, cart: &CartStructure<'_>) {
    let (Some(blocks_key), Some(pose_key)) = (issued(), issued_pose()) else {
        return;
    };
    let Some(at) = rider.position(&*lv.host) else {
        return;
    };
    let (dim, id, now) = (lv.dim, rider.id(), lv.game_time());
    let hash = colliders::blocks_hash(cart.blocks);
    let last = CART_SYNCED.with_borrow(|s| s.get(&(dim, id)).copied());
    let (send, sync) = match last.filter(|l| l.hash == hash) {
        Some(l) => {
            let mut sync = l.sync;
            (sync.tick(|| actors::dirty_serial(dim, cart.storage)), sync)
        }
        // Given whole, with the tanks as they are.
        None => (
            true,
            StorageSync::given(actors::dirty_serial(dim, cart.storage)),
        ),
    };
    let pose = CartPose {
        offset: std::array::from_fn(|i| (cart.pivot[i] - at[i]) as f32),
        yaw: [cart.turn.prev_yaw, cart.turn.yaw],
        pitch: [
            last.map_or(cart.turn.pitch, |l| l.pose.pitch[1]),
            cart.turn.pitch,
        ],
        initial: cart.initial,
        motion: moved(
            last.map(|l| (l.tick, l.pivot, l.pose.motion)),
            now,
            cart.pivot,
        ),
    };
    CART_SYNCED.with_borrow_mut(|s| {
        s.insert(
            (dim, id),
            CartSent {
                hash,
                pivot: cart.pivot,
                pose,
                tick: now,
                sync,
            },
        )
    });
    if send {
        // A cart's anchor is its assembler, not drawn (Create puts its rail back there).
        let blocks: Vec<([i32; 3], u32)> = cart
            .blocks
            .iter()
            .copied()
            .filter(|(o, _)| *o != [0, 0, 0])
            .collect();
        let entities = super::super::contraptions::actors::shown_entities_of(lv, cart.held);
        let mut data = Compound::new();
        draw::blocks_tags_of(&mut data, "", &*lv.host, entities, &blocks, super::car_text);
        data.insert(
            "Rev".into(),
            Tag::Int(REVISION.fetch_add(1, Ordering::Relaxed)),
        );
        // A cart whose blocks do not fit a synced attachment is not drawn.
        match Shown::decode(&data) {
            Ok(shown) => {
                if let Err(e) =
                    blocks_key.set(&mut *lv.host, Holder::Entity(id), Some(Arc::new(shown)))
                {
                    crate::create_log!("[create] a cart's structure cannot be drawn: {e:?}");
                }
            }
            Err(e) => crate::create_log!("[create] a cart's structure: {e:?}"),
        }
    }
    if last.is_none_or(|l| l.pose != pose)
        && let Err(e) = pose_key.set(&mut *lv.host, Holder::Entity(id), Some(pose))
    {
        crate::create_log!("[create] a cart's pose: {e:?}");
    }
}

/// Riders of level `dim` that were not synced at `now` are forgotten.
pub fn prune_carts(dim: usize, now: i64) {
    CART_SYNCED.with_borrow_mut(|s| s.retain(|k, v| k.0 != dim || v.tick == now));
}

/// Carriages that are no longer posed in level `dim` (`live`) are forgotten.
pub fn prune(dim: usize, live: impl Fn(u32, usize) -> bool) {
    SYNCED.with_borrow_mut(|s| s.retain(|k, _| k.0 != dim || live(k.1, k.2)));
}

/// A carriage manages an entity in level `dim` while its stand-in is there
/// (`Carriage.manageEntities`; the level's entity is none while its chunk is not loaded).
pub fn set_shown(dim: usize) {
    with_world(|w| {
        for t in &mut w.railway.trains {
            for (c, list) in t.train.presence.iter_mut().enumerate() {
                if let Some(d) = list.iter_mut().find(|d| d.dim == dim) {
                    d.shown = colliders::carrier(dim, Owner::Carriage(t.id, c)).is_some();
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Client

/// What this client keeps for an entity it has seen.
struct Entry {
    /// The version of its blocks last taken up.
    rev: Option<i32>,
    /// The client tick it was last drawn in.
    seen: u64,
    recording: Option<Recording>,
    stood: Option<Stood>,
}

/// A cart's structure as its last frame stood it: its pivot in the world and its pose.
type Stood = ([f64; 3], CartPose);

/// `submit` may run off the hook thread, so what it reads is shared.
struct Shared {
    tick: u64,
    entries: BTreeMap<u32, Entry>,
    /// Stand-ins whose blocks changed or came, for the next tick to record.
    queued: BTreeMap<u32, Arc<Shown>>,
    /// How each cart's structure is turned in this client tick, by its rider.
    turns: BTreeMap<u32, ClientTurn>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    tick: 0,
    entries: BTreeMap::new(),
    queued: BTreeMap::new(),
    turns: BTreeMap::new(),
});

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}

/// An entity's blocks as the client tick draws them.
struct Parsed {
    shown: Arc<Shown>,
    /// Where its actors keep their state (`Shown::anchor`).
    anchor: [i32; 3],
    /// The blocks that show (the portal's cutoff leaves the others out).
    blocks: Vec<Drawn>,
    /// Whether anything in them moves: actors, controls, a blaze burner. Other block entities draw the
    /// same each tick, so their recording is made once where they stand.
    animated: bool,
    /// Whether a display board shows among them, whose text `submit_carried_boards` draws.
    boards: bool,
    /// Whether something was still moving when they were recorded (a tank easing to its level, a
    /// door sliding), so that the next tick records them again.
    easing: bool,
    /// The cutoff the blocks were taken for; none until recorded.
    range: Option<LocalRange>,
    /// The cell its pivot was in when they were recorded, and the light there: what they hold is
    /// drawn in the light of then.
    lit: ([i32; 3], u32),
}

thread_local! {
    static PARSED: RefCell<HashMap<u32, Parsed>> = RefCell::new(HashMap::new());
}

/// How the structure on the cart's rider `rider` is turned, as its riders' view follows it.
pub(crate) fn cart_facing(
    host: &mut dyn ClientHost,
    rider: u32,
    partial: f32,
) -> Option<create_engine::seated_view::Facing> {
    let pose = cart_pose(host, rider)?.turned(&mut shared(), rider);
    Some(create_engine::seated_view::Facing::cart(
        pose.yaw,
        pose.pitch,
        pose.initial,
        partial,
    ))
}

/// Where the structure on the cart's rider `rider` stands in the last client tick and in this one,
/// between which it is drawn.
pub(crate) fn cart_between(
    host: &mut dyn ClientHost,
    rider: u32,
) -> Option<[create_engine::collider::Pose; 2]> {
    let pose = cart_pose(host, rider)?.turned(&mut shared(), rider);
    let entity = host.entity(rider)?;
    let at = |i: usize| {
        let feet = entity.position_at(&*host, i as f32)?;
        Some(mounted::posed_at(
            std::array::from_fn(|k| feet[k] + f64::from(pose.offset[k])),
            f64::from(pose.initial),
            f64::from(pose.yaw[i]),
            f64::from(pose.pitch[i]),
        ))
    };
    Some([at(0)?, at(1)?])
}

fn cart_pose(host: &mut dyn ClientHost, rider: u32) -> Option<CartPose> {
    issued_pose()?
        .get_existing(host, Holder::Entity(rider), |p| p.copied().flatten())
        .ok()
        .flatten()
}

/// Each client tick, before anything reads them: the carts' turns go on to what was last heard.
pub(crate) fn turn_carts(host: &mut dyn ClientHost) {
    let riders: Vec<u32> = shared().turns.keys().copied().collect();
    for rider in riders {
        let pose = cart_pose(host, rider);
        let mut s = shared();
        match (pose, s.turns.get_mut(&rider)) {
            (Some(pose), Some(turn)) => turn.tick(pose.yaw[1], pose.pitch[1]),
            _ => _ = s.turns.remove(&rider),
        }
    }
}

/// The carts' structures this client drew in the last tick, for a click's ray
/// (`ContraptionHandlerClient`): each rider's id, where its actors keep their state, the pivot
/// its last frame stood it at, its turns (`OrientedContraptionEntity.applyLocalTransforms` at
/// this tick, outermost first) and its blocks.
pub(crate) fn for_each_cart(
    mut f: impl FnMut(u32, [i32; 3], [f64; 3], &[([f32; 3], f32); 3], &[Drawn]),
) {
    let stood: Vec<(u32, [f64; 3], CartPose)> = {
        let s = shared();
        s.entries
            .iter()
            .filter(|(_, e)| s.tick.saturating_sub(e.seen) <= 1)
            .filter_map(|(id, e)| e.stood.map(|(pivot, pose)| (*id, pivot, pose)))
            .collect()
    };
    PARSED.with_borrow(|parsed| {
        for (id, pivot, pose) in stood {
            let Some(p) = parsed.get(&id) else {
                continue;
            };
            if p.shown.subject != Subject::Cart {
                continue;
            }
            let turns = mounted::view_turns(pose.yaw, pose.pitch, pose.initial, 1.0);
            f(id, p.anchor, pivot, &turns, &p.blocks);
        }
    });
}

/// The client left its world.
pub fn reset() {
    let mut s = shared();
    s.entries.clear();
    s.queued.clear();
    s.turns.clear();
    PARSED.with_borrow_mut(HashMap::clear);
}

/// Each client tick: stand-ins that came or changed have their blocks taken up, and what
/// moves is recorded again (`renderBlockEntities`, `ActorVisual`s).
pub fn client_tick(host: &mut dyn ClientHost) {
    let host = &*host;
    let (queued, stale) = {
        let mut s = shared();
        s.tick += 1;
        let tick = s.tick;
        let stale: Vec<u32> = s
            .entries
            .iter()
            .filter(|(_, e)| tick - e.seen > UNSEEN_TICKS)
            .map(|(id, _)| *id)
            .collect();
        for id in &stale {
            s.entries.remove(id);
        }
        (std::mem::take(&mut s.queued), stale)
    };
    let level = host.level(host.dimension());
    let game_time = level.as_ref().map_or(0, |l| l.game_time(host).unwrap_or(0));
    let seen = host.camera();
    PARSED.with_borrow_mut(|parsed| {
        for id in stale {
            if let Some(p) = parsed.remove(&id) {
                actor_draw::client_forget(p.anchor);
                // Every block, the portal's cutoff too: it hid some after they were drawn.
                draw::forget_carried(p.anchor, &draw::drawn_blocks(host, &p.shown.data, ""));
            }
        }
        for (id, shown) in queued {
            parsed.insert(
                id,
                Parsed {
                    anchor: shown.anchor(id),
                    shown,
                    blocks: Vec::new(),
                    animated: false,
                    boards: false,
                    easing: false,
                    range: None,
                    lit: ([0; 3], 0),
                },
            );
        }
        // Nothing is drawn before the first frame.
        let Some(seen) = &seen else { return };
        for (id, p) in parsed.iter_mut() {
            let (range, heading, pivot, motion) = match p.shown.subject {
                Subject::Carriage { train, car } => {
                    let Some(now) = client::carriage_now(train, car, 0.0) else {
                        continue;
                    };
                    let motion = Motion::Carriage {
                        frame: now.frame,
                        per_tick: now.per_tick,
                        step: now.step,
                        backwards: now.backwards,
                        drive: super::controls::driving(train, car),
                        scheduled: now.scheduled,
                    };
                    (now.range, now.frame.heading, now.frame.pivot, motion)
                }
                Subject::Cart => {
                    let Some((pivot, pose)) = shared().entries.get(id).and_then(|e| e.stood) else {
                        continue;
                    };
                    let posed = |at: [f64; 3], tick: usize| {
                        let [yaw, pitch] = [pose.yaw[tick], pose.pitch[tick]].map(f64::from);
                        mounted::posed_at(at, f64::from(pose.initial), yaw, pitch)
                    };
                    let was = std::array::from_fn(|i| pivot[i] - f64::from(pose.motion[i]));
                    let motion = Motion::Cart {
                        pose: posed(pivot, 1),
                        last: posed(was, 0),
                    };
                    (LocalRange::WHOLE, [1, 0], pivot, motion)
                }
            };
            let cell = pivot.map(|v| v.floor() as i32);
            let light = WorldPose::translated(cell, [0.0; 3]).light(host, level.as_ref(), [0.0; 3]);
            let relit = p.lit != (cell, light) && p.blocks.iter().any(|b| b.entity.is_some());
            if p.range != Some(range) {
                let carriage = matches!(p.shown.subject, Subject::Carriage { .. });
                // Another mod's bogeys ride at their carriage's blocks, but the carriage draws them
                // at their bogeys' poses (`draw_bogey`), neither their model nor their placed
                // block entity's renderer here.
                let addons = match p.shown.subject {
                    Subject::Carriage { train, car } => client::addon_bogey_cells(train, car),
                    Subject::Cart => Vec::new(),
                };
                p.blocks = draw::drawn_blocks(host, &p.shown.data, "")
                    .into_iter()
                    .filter(|b| !(carriage && is_addon_bogey_cell(b.at, &addons)))
                    .map(|mut b| {
                        if carriage && b.create.is_some_and(|(b, _)| super::bogey::is_bogey(b)) {
                            // `AbstractBogeyBlock.captureBlockEntityForTrain`: the carriage draws
                            // its bogeys.
                            b.entity = None;
                        }
                        b
                    })
                    .filter_map(|b| {
                        match range.slice(block_coord(heading, b.at.map(|v| v as i32))) {
                            Slice::Shown => Some(b),
                            Slice::Seam => draw::seam_block(host, b.at),
                            Slice::Hidden => None,
                        }
                    })
                    .collect();
                p.animated = p.blocks.iter().any(|b| {
                    b.renders()
                        || b.create.is_some_and(|(block, _)| {
                            block == create_engine::Block::Controls
                                || block == create_engine::Block::BlazeBurner
                                || block == create_engine::Block::MechanicalBearing
                                || actor_draw::draws(block)
                        })
                });
                p.boards = p.blocks.iter().any(|b| draw::carried_board(b).is_some());
                p.range = Some(range);
            } else if !p.animated
                && !p.easing
                && !relit
                && shared()
                    .entries
                    .get(id)
                    .is_some_and(|e| e.recording.is_some())
            {
                continue;
            }
            p.lit = (cell, light);
            let clock = game_time as f64;
            let frame_view = WorldRenderView::new(seen, None, 0.0, game_time, clock, false, &[]);
            let mut recorder = Recorder::new(host, light, game_time, clock).seen(frame_view);
            let view = actor_draw::carriage_view(&p.shown.data);
            let frame = actor_draw::Frame {
                anchor: p.anchor,
                key: p.anchor,
                view: &view,
                motion,
                now: game_time as f64,
                partial: 0.0,
                camera: Some(seen.position),
                elevator: None,
            };
            p.easing = draw::draw_blocks(
                host,
                &mut recorder,
                p.anchor,
                &p.blocks,
                Some(&frame),
                Lighting::Host(None),
            );
            if let Some(e) = shared().entries.get_mut(id) {
                e.recording = Some(recorder.finish());
            }
        }
    });
}

/// `FlapDisplayRenderer` in `renderBlockEntities` for the display boards on the carriages and
/// carts drawn in the last tick: their text as world text in its colour and alpha, where the
/// structure stands this frame (a carriage by [`client::carriage_now`], a cart about its rider's
/// position at the frame's partial tick), lit by the world's light at the board or full bright
/// when glowing.
pub fn submit_carried_boards(
    host: &dyn ClientHost,
    event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
) {
    let partial = event.view.partial_tick;
    let ticks = event.view.game_time;
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    let drawn: Vec<(u32, Option<Stood>)> = {
        let s = shared();
        s.entries
            .iter()
            .filter(|(_, e)| s.tick.saturating_sub(e.seen) <= 1)
            .map(|(id, e)| (*id, e.stood))
            .collect()
    };
    PARSED.with_borrow(|parsed| {
        for (id, stood) in drawn {
            let Some(p) = parsed.get(&id) else {
                continue;
            };
            if !p.boards {
                continue;
            }
            let (origin, local) = match p.shown.subject {
                Subject::Carriage { train, car } => {
                    let Some(standing) = client::carriage_now(train, car, partial) else {
                        continue;
                    };
                    (standing.frame.pivot, carriage_space(&standing.frame))
                }
                Subject::Cart => {
                    let Some((last, pose)) = stood else {
                        continue;
                    };
                    let pivot = host
                        .entity(id)
                        .and_then(|e| e.position_at(host, partial))
                        .map_or(last, |at| {
                            std::array::from_fn(|i| at[i] + f64::from(pose.offset[i]))
                        });
                    (pivot, cart_space(&pose, partial))
                }
            };
            for b in &p.blocks {
                let Some((state, c)) = draw::carried_board(b) else {
                    continue;
                };
                let base = local * Mat4::from_translation(b.at.into());
                let centre: [f32; 3] = base.transform_point3(Vec3::splat(0.5)).into();
                let cell: [i32; 3] =
                    std::array::from_fn(|i| (origin[i] + f64::from(centre[i])).floor() as i32);
                let draw = &mut *event.draw;
                let texts = {
                    let draw = &*draw;
                    crate::glue::display::client::carried_board_texts(host, state, c, ticks, |s| {
                        draw.text_width(&crate::platform::Text::literal(s))
                    })
                };
                let Some(texts) = texts else {
                    continue;
                };
                let light = crate::glue::display::client::light_at(host, &level, cell);
                crate::glue::display::client::draw_world_texts(draw, origin, &base, &texts, light);
            }
        }
    });
}

/// [`draw_blocks`]' pose as a matrix from the carriage's block space to the world, less its
/// pivot.
fn carriage_space(f: &create_engine::train_controls::Frame) -> Mat4 {
    let [hx, hz] = f.heading.map(|h| h as f32);
    let pitch = (f.pitch as f32).to_radians();
    let tilt = if f.heading[0] != 0 {
        Mat4::from_rotation_z(hx * pitch)
    } else {
        Mat4::from_rotation_x(-hz * pitch)
    };
    Mat4::from_rotation_y((f.yaw as f32).to_radians())
        * tilt
        * Mat4::from_translation(Vec3::new(-0.5, 1.0, -0.5))
}

/// [`draw_cart`]'s pose as a matrix from the cart's block space to the world, less its pivot.
fn cart_space(pose: &CartPose, partial: f32) -> Mat4 {
    mounted::view_turns(pose.yaw, pose.pitch, pose.initial, partial)
        .into_iter()
        .fold(Mat4::IDENTITY, |m, (axis, degrees)| {
            let a = degrees.to_radians();
            m * if axis[1] != 0.0 {
                Mat4::from_rotation_y(a)
            } else {
                Mat4::from_rotation_z(a)
            }
        })
        * Mat4::from_translation(Vec3::splat(-0.5))
}

/// `Frame::to_world`'s turn, tilting about the side of the train's heading by the pitch
/// (`actor_pose`'s tilt).
fn tilt(draw: &mut dyn BlockEntityDrawContext, frame: &create_engine::train_controls::Frame) {
    let [hx, hz] = frame.heading.map(|h| h as f32);
    let pitch = frame.pitch as f32;
    if frame.heading[0] != 0 {
        draw.rotate_about([0.0, 0.0, 1.0], hx * pitch, [0.0; 3]);
    } else {
        draw.rotate_about([1.0, 0.0, 0.0], -hz * pitch, [0.0; 3]);
    }
}

/// The carriage's blocks' recording replayed where the carriage stands: `Frame::to_world`, that
/// is, the pivot, the yaw, the tilt, and the carriage's space (block `o` spans `o` to `o + 1`,
/// from the leading bogey's block, a block over the pivot and its centre over it). `position` is
/// where the entity stands, where the pose starts.
fn draw_blocks(
    draw: &mut dyn BlockEntityDrawContext,
    position: [f64; 3],
    standing: &Standing,
    blocks: &Recording,
) {
    let f = &standing.frame;
    draw.push();
    draw.translate(std::array::from_fn(|i| (f.pivot[i] - position[i]) as f32));
    draw.rotate_about(UP, f.yaw as f32, [0.0; 3]);
    tilt(draw, f);
    draw.translate([-0.5, 1.0, -0.5]);
    blocks.replay(draw);
    draw.pop();
}

/// `OrientedContraptionEntity.applyLocalTransforms` for a cart's structure: the recording of its
/// blocks (from the anchor block's corner) replayed about its pivot, `partial` of the way from the
/// last tick's turn to this one's, its blocks' space centred on the pivot.
fn draw_cart(
    draw: &mut dyn BlockEntityDrawContext,
    pose: &CartPose,
    partial: f32,
    blocks: &Recording,
) {
    draw.push();
    draw.translate(pose.offset);
    for (axis, degrees) in mounted::view_turns(pose.yaw, pose.pitch, pose.initial, partial) {
        draw.rotate_about(axis, degrees, [0.0; 3]);
    }
    draw.translate([-0.5; 3]);
    blocks.replay(draw);
    draw.pop();
}

/// Whether the carriage block at `at` (from its leading bogey's block) is the cell of one of its
/// other mods' bogeys (`cells`): its static block isn't drawn there, its bogey draws it instead.
fn is_addon_bogey_cell(at: [f32; 3], cells: &[[f32; 3]]) -> bool {
    cells.contains(&at)
}

/// `CarriageContraptionEntityRenderer.render` for a carriage's bogeys: each posed where its
/// anchor is, turned as its track runs (the heading's quarter from the partials, which run
/// along z), its wheels turned. Another mod's bogey is drawn there by its style's renderer
/// (`BogeyStyle.render`), else it is its selected block's model, rigid, posed
/// as the carriage's blocks are at its anchor (its block a block over the track, centred on it):
/// neither Create's parts nor its own placed renderer, nor its wheels turning.
pub(super) fn draw_bogey(
    draw: &mut dyn BlockEntityDrawContext,
    position: [f64; 3],
    b: &client::Bogey,
) {
    let f = &b.frame;
    draw.push();
    draw.translate(std::array::from_fn(|i| (f.pivot[i] - position[i]) as f32));
    draw.rotate_about(UP, f.yaw as f32, [0.0; 3]);
    tilt(draw, f);
    let look = b.look.as_deref().filter(|l| l.draws(b.size));
    if let Some(model) = b.model.filter(|_| look.is_none()) {
        draw.translate([-0.5, 1.0, -0.5]);
        draw.level_light();
        draw.block(model);
        draw.pop();
        return;
    }
    let quarter = f64::from(f.heading[0])
        .atan2(f64::from(f.heading[1]))
        .to_degrees();
    draw.rotate_about(UP, quarter as f32, [0.0; 3]);
    draw.level_light();
    match look {
        // One that panics now draws its block from the next frame on.
        Some(look) => {
            look.draw(draw, b.size, b.wheel as f32);
        }
        None => super::bogey::parts(&mut Drawing(draw), b.size, b.wheel as f32),
    }
    draw.pop();
}

struct Renderer;

impl EntityRenderer for Renderer {
    fn submit(
        &self,
        entity: &EntityRenderState,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        let Some(key) = issued() else {
            return Ok(());
        };
        let Some(shown) = entity
            .attachments
            .as_ref()
            .and_then(|a| a.get(&key).ok().flatten())
            .and_then(Option::as_ref)
        else {
            return Ok(());
        };
        // A cart's rider draws nothing before its pose came.
        let stood = match shown.subject {
            Subject::Carriage { .. } => None,
            Subject::Cart => {
                let Some(pose_key) = issued_pose() else {
                    return Ok(());
                };
                let Some(pose) = entity
                    .attachments
                    .as_ref()
                    .and_then(|a| a.get(&pose_key).ok().flatten())
                    .and_then(|p| *p)
                else {
                    return Ok(());
                };
                let pivot = std::array::from_fn(|i| entity.position[i] + f64::from(pose.offset[i]));
                Some((pivot, pose))
            }
        };
        let mut s = shared();
        let stood = stood.map(|(pivot, pose)| (pivot, pose.turned(&mut s, entity.id)));
        let tick = s.tick;
        let entry = s.entries.entry(entity.id).or_insert(Entry {
            rev: None,
            seen: tick,
            recording: None,
            stood: None,
        });
        entry.seen = tick;
        entry.stood = stood.or(entry.stood);
        let new = entry.rev != Some(shown.rev);
        if new {
            entry.rev = Some(shown.rev);
        }
        let recording = entry.recording.is_some();
        if new {
            s.queued.insert(entity.id, shown.clone());
        }
        let blocks = s.entries.get(&entity.id).and_then(|e| e.recording.as_ref());
        match (shown.subject, stood) {
            (Subject::Carriage { train, car }, _) => {
                // A carriage not in this level, or one whose blocks are not taken up yet, draws
                // nothing (the bogeys go with it: they are drawn by the same pose).
                let Some(standing) = client::carriage_now(train, car, entity.partial) else {
                    return Ok(());
                };
                if recording && let Some(r) = blocks {
                    draw_blocks(draw, entity.position, &standing, r);
                }
                for b in standing.bogeys.iter().flatten() {
                    draw_bogey(draw, entity.position, b);
                }
            }
            (Subject::Cart, Some((_, pose))) => {
                if recording && let Some(r) = blocks {
                    draw_cart(draw, &pose, entity.partial, r);
                }
            }
            (Subject::Cart, None) => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::contraptions::actor_draw::Parts;
    use crate::platform::testing::FakeHost;
    use create_engine::train_controls::Frame;
    use create_engine::trains::BogeySize;

    #[test]
    fn a_cart_s_structure_moves_as_far_as_its_pivot_went() {
        let at = [100.5, 64.5, -3.5];
        assert_eq!(moved(None, 7, at), [0.0; 3]);
        let was = [100.25, 64.0, -3.5];
        assert_eq!(moved(Some((6, was, [9.0; 3])), 7, at), [0.25, 0.5, 0.0]);
        // Sent twice in a tick.
        assert_eq!(moved(Some((7, at, [0.25; 3])), 7, at), [0.25; 3]);
    }

    /// Fluids and items take the light there as they are recorded: a structure that stands still
    /// is recorded again where the light changed.
    #[test]
    fn what_a_structure_holds_is_lit_anew_as_the_light_changes() {
        use crate::glue::trains::test_server::{FLUID_TANK, TestServer, isolated_assembly};
        isolated_assembly(
            "glue::trains::structure_renderer::tests::what_a_structure_holds_is_lit_anew_as_the_light_changes",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                crate::glue::world::with_test_world(world, || {
                    let held = Compound::from([("Held".into(), Tag::Int(1))]);
                    let data = Compound::from([
                        ("Rev".into(), Tag::Int(0)),
                        ("Blocks".into(), Tag::IntArray(vec![0; 3])),
                        (
                            "States".into(),
                            Tag::List(vec![Tag::String(FLUID_TANK.into())]),
                        ),
                        ("Entities".into(), Tag::List(vec![Tag::Compound(held)])),
                    ]);
                    let pose = CartPose {
                        offset: [0.0; 3],
                        yaw: [0.0; 2],
                        pitch: [0.0; 2],
                        initial: 0.0,
                        motion: [0.0; 3],
                    };
                    let entry = Entry {
                        rev: None,
                        seen: 0,
                        recording: None,
                        stood: Some(([4.5, 64.5, 4.5], pose)),
                    };
                    shared().entries.insert(1, entry);
                    let shown = Shown::decode(&data).unwrap();
                    shared().queued.insert(1, Arc::new(shown));
                    let lit = |s: &mut TestServer| {
                        client_tick(s);
                        let shared = shared();
                        let lines = shared.entries[&1].recording.as_ref().unwrap().lines();
                        lines[0].clone()
                    };
                    assert_eq!(lit(&mut s), "light 0xf0");
                    s.lamps.insert([4, 64, 4], 10);
                    assert_eq!(lit(&mut s), "light 0xa0f0");
                    reset();
                });
            },
        );
    }

    fn standing(frame: Frame) -> Standing {
        Standing {
            scheduled: false,
            frame,
            range: LocalRange::WHOLE,
            per_tick: [0.0; 3],
            step: [frame; 2],
            backwards: false,
            bogeys: [None, None],
        }
    }

    /// A recording of one block's quad, as `draw_blocks` makes one.
    fn block_recording(host: &FakeHost) -> Recording {
        let mut r = Recorder::new(host, 0, 0, 0.0);
        r.level_light();
        r.push();
        r.translate([1.0, 0.0, 0.0]);
        r.quad(
            "create:block/casing",
            [[0.0; 3]; 4],
            [0.0, 0.0, 16.0, 16.0],
            0xFFFFFF,
        );
        r.pop();
        r.finish()
    }

    #[test]
    fn a_recorded_carriage_replays_at_its_pivot_turned_and_tilted_as_to_world_has_it() {
        let host = FakeHost::new();
        let blocks = block_recording(&host);
        // A train assembled facing +x, its carriage's pivot 3 blocks east and 2 up of the
        // entity, turned 90 degrees and climbing 10: `to_world` is the pivot, then the yaw
        // about up, then the tilt about the side (+z) by `heading.x * pitch`, of the block
        // space moved to its leading bogey's block.
        let frame = Frame {
            pivot: [13.0, 66.0, 20.0],
            yaw: 90.0,
            pitch: 10.0,
            heading: [1, 0],
        };
        let mut out = Recorder::new(&host, 0, 0, 0.0);
        draw_blocks(&mut out, [10.0, 64.0, 20.0], &standing(frame), &blocks);
        assert_eq!(
            out.finish().lines(),
            [
                "push",
                "translate [3.0, 2.0, 0.0]",
                "rotate [0.0, 1.0, 0.0] 90 [0.0, 0.0, 0.0]",
                "rotate [0.0, 0.0, 1.0] 10 [0.0, 0.0, 0.0]",
                "translate [-0.5, 1.0, -0.5]",
                "level_light",
                "push",
                "translate [1.0, 0.0, 0.0]",
                "quad create:block/casing [0.0, 0.0, 16.0, 16.0] 0xffffff",
                "pop",
                "pop",
            ]
        );
    }

    #[test]
    fn a_carriage_heading_south_or_west_tilts_about_its_own_side() {
        let host = FakeHost::new();
        let blocks = block_recording(&host);
        let tilted = |heading: [i32; 2]| {
            let frame = Frame {
                pivot: [0.0; 3],
                yaw: 0.0,
                pitch: 10.0,
                heading,
            };
            let mut out = Recorder::new(&host, 0, 0, 0.0);
            draw_blocks(&mut out, [0.0; 3], &standing(frame), &blocks);
            out.finish().lines()[3].clone()
        };
        // `Frame::tilt` turns about `(-hz, 0, hx)`.
        assert_eq!(tilted([0, 1]), "rotate [1.0, 0.0, 0.0] -10 [0.0, 0.0, 0.0]");
        assert_eq!(tilted([0, -1]), "rotate [1.0, 0.0, 0.0] 10 [0.0, 0.0, 0.0]");
        assert_eq!(
            tilted([-1, 0]),
            "rotate [0.0, 0.0, 1.0] -10 [0.0, 0.0, 0.0]"
        );
    }

    #[test]
    fn a_bogey_is_posed_at_its_anchor_turned_to_the_heading_with_its_wheels_turned() {
        let host = FakeHost::new();
        let bogey = client::Bogey {
            size: BogeySize::Small,
            look: None,
            model: None,
            frame: Frame {
                pivot: [5.0, 65.0, 7.0],
                yaw: 180.0,
                pitch: 0.0,
                heading: [0, 1],
            },
            wheel: -30.0,
        };
        let mut out = Recorder::new(&host, 0, 0, 0.0);
        draw_bogey(&mut out, [4.0, 64.0, 7.0], &bogey);
        let lines = out.finish().lines();
        assert_eq!(
            lines[..6],
            [
                "push",
                "translate [1.0, 1.0, 0.0]",
                "rotate [0.0, 1.0, 0.0] 180 [0.0, 0.0, 0.0]",
                "rotate [1.0, 0.0, 0.0] -0 [0.0, 0.0, 0.0]",
                "rotate [0.0, 1.0, 0.0] 0 [0.0, 0.0, 0.0]",
                "level_light",
            ]
        );
        // The first shaft, turned by the wheels' angle about its own middle.
        assert!(lines.contains(&"rotate [0.0, 0.0, 1.0] -30 [0.5, 0.5, 0.5]".to_owned()));
    }

    #[test]
    fn an_addon_bogey_draws_its_own_block_at_its_pose_and_none_of_create_s_parts() {
        let host = FakeHost::new();
        let model = crate::platform::LevelHost::block_state(&host, [0, 0, 0]).unwrap();
        let bogey = client::Bogey {
            size: BogeySize::Large,
            look: None,
            model: Some(model),
            frame: Frame {
                pivot: [5.0, 65.0, 7.0],
                yaw: 90.0,
                pitch: 0.0,
                heading: [0, 1],
            },
            wheel: -30.0,
        };
        let mut out = Recorder::new(&host, 0, 0, 0.0);
        draw_bogey(&mut out, [4.0, 64.0, 7.0], &bogey);
        // At its anchor, turned with its carriage only: the block was taken as it stood when the
        // train was assembled, so no quarter turn to the heading and no wheels.
        assert_eq!(
            out.finish().lines(),
            [
                "push",
                "translate [1.0, 1.0, 0.0]",
                "rotate [0.0, 1.0, 0.0] 90 [0.0, 0.0, 0.0]",
                "rotate [1.0, 0.0, 0.0] -0 [0.0, 0.0, 0.0]",
                "translate [-0.5, 1.0, -0.5]",
                "level_light",
                // The block's own model (a `Block` command).
                "other",
                "pop",
            ]
        );
    }

    #[test]
    fn a_carriage_leaves_out_only_its_addon_bogeys_cells() {
        // Its leading bogey at [0,0,0] and trailing bogey 4 behind it along x.
        let cells = [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0]];
        assert!(is_addon_bogey_cell([0.0, 0.0, 0.0], &cells));
        assert!(is_addon_bogey_cell([4.0, 0.0, 0.0], &cells));
        // Another block on the track's line, above it, or beside it, stays drawn even when its
        // state is the same as a bogey's.
        for at in [
            [2.0, 0.0, 0.0],
            [-3.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -4.0],
        ] {
            assert!(!is_addon_bogey_cell(at, &cells), "{at:?}");
        }
        assert!(!is_addon_bogey_cell([0.0; 3], &[]));
    }

    /// The carriage draws another mod's bogeys, both of them, at their poses: their blocks aren't
    /// drawn in the structure as well, while the same block elsewhere in it is.
    #[test]
    fn an_addon_bogey_s_block_is_not_drawn_in_the_structure_as_well() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::trains::structure_renderer::tests::an_addon_bogey_s_block_is_not_drawn_in_the_structure_as_well",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[("test:holo", 0)], |r| {
                    r.block_key("test:holo");
                });
                crate::glue::world::with_test_world(world, || {
                    let at = [[0, 0, 0], [2, 0, 0], [4, 0, 0]];
                    let drawn = |s: &mut TestServer, bogeys: &[Option<[i32; 3]>]| {
                        client::tests::knows(8, &[[0.5, 64.0, 0.5]], [0.0; 3]);
                        client::tests::rides_on(8, &[(0, bogeys.len() == 2)], bogeys);
                        let blocks = (0..3).flat_map(|i| [at[i][0], at[i][1], at[i][2]]);
                        let data = Compound::from([
                            ("Blocks".into(), Tag::IntArray(blocks.collect())),
                            (
                                "States".into(),
                                Tag::List(vec![Tag::String("test:holo".into()); 3]),
                            ),
                        ]);
                        let subject = Subject::Carriage { train: 8, car: 0 };
                        let shown = Shown {
                            subject,
                            rev: 1,
                            data,
                        };
                        shared().queued.insert(5, Arc::new(shown));
                        client_tick(s);
                        PARSED.with_borrow(|p| {
                            let mut x: Vec<f32> = p[&5].blocks.iter().map(|b| b.at[0]).collect();
                            x.sort_by(f32::total_cmp);
                            x
                        })
                    };
                    let (near, far) = (Some(at[0]), Some(at[2]));
                    assert_eq!(drawn(&mut s, &[near, far]), [2.0]);
                    assert_eq!(drawn(&mut s, &[near]), [2.0, 4.0]);
                    assert_eq!(drawn(&mut s, &[None, far]), [0.0, 2.0]);
                    assert_eq!(drawn(&mut s, &[None, None]), [0.0, 2.0, 4.0]);
                });
            },
        );
    }

    #[test]
    fn a_carriage_is_synced_with_its_train_and_car() {
        let mut data = Compound::new();
        data.insert("Train".into(), Tag::Int(-5));
        data.insert("Car".into(), Tag::Int(2));
        data.insert("Rev".into(), Tag::Int(9));
        let shown = Shown::decode(&data).expect("decodes");
        assert_eq!(
            (shown.subject, shown.rev),
            (
                Subject::Carriage {
                    train: (-5i32).cast_unsigned(),
                    car: 2
                },
                9
            )
        );
        assert_eq!(
            (WIRE.encode)(
                &Some(Arc::new(shown)),
                &crate::platform::CodecContext::empty(),
                true
            )
            .ok(),
            Some(Some(data.clone()))
        );
        data.remove(&"Car".into());
        assert!(Shown::decode(&data).is_err());
    }

    #[test]
    fn blocks_without_a_train_are_a_carts() {
        let mut data = Compound::new();
        data.insert("Rev".into(), Tag::Int(3));
        let shown = Shown::decode(&data).expect("decodes");
        assert_eq!(shown.subject, Subject::Cart);
        assert_eq!(shown.anchor(0), [-4096, 0, 0]);
    }

    #[test]
    fn a_cart_pose_survives_the_wire() {
        let pose = CartPose {
            offset: [0.0, 0.5, 0.0],
            yaw: [80.0, 100.0],
            pitch: [10.0, 12.0],
            initial: 90.0,
            motion: [0.25, 0.0, -0.5],
        };
        let ctx = crate::platform::CodecContext::empty();
        let data = (POSE_CODEC.encode)(&Some(pose), &ctx)
            .expect("encodes")
            .expect("is saved");
        assert_eq!(
            (POSE_CODEC.decode)(&data, &ctx).expect("decodes"),
            Some(pose)
        );
    }

    /// Another mod's block on a cart is drawn anew each tick, told how far it went and with the
    /// frame's view.
    #[test]
    fn another_mod_s_block_is_recorded_each_tick_on_a_cart() {
        use crate::api::contraptions::render::{MovingRender, register_movement_renderer};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        thread_local! {
            static TOLD: RefCell<Vec<[f64; 3]>> = const { RefCell::new(Vec::new()) };
        }
        fn render(_: &dyn ClientHost, d: &mut dyn BlockEntityDrawContext, q: &MovingRender<'_>) {
            assert_eq!(d.view().partial_tick, 0.0);
            TOLD.with_borrow_mut(|t| t.push(q.motion));
        }
        isolated_assembly(
            "glue::trains::structure_renderer::tests::another_mod_s_block_is_recorded_each_tick_on_a_cart",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[("test:holo", 0)], |r| {
                    r.block_key("test:holo");
                    register_movement_renderer(r, "test:holo", render, false).unwrap();
                });
                crate::glue::world::with_test_world(world, || {
                    let pose = CartPose {
                        offset: [0.0; 3],
                        yaw: [0.0; 2],
                        pitch: [0.0; 2],
                        initial: 0.0,
                        motion: [0.25, 0.0, 0.0],
                    };
                    let data = Compound::from([
                        ("Blocks".into(), Tag::IntArray(vec![0; 3])),
                        (
                            "States".into(),
                            Tag::List(vec![Tag::String("test:holo".into())]),
                        ),
                    ]);
                    {
                        let mut all = shared();
                        let seen = all.tick;
                        all.entries.insert(
                            5,
                            Entry {
                                rev: Some(1),
                                seen,
                                recording: None,
                                stood: Some(([0.5, 64.5, 0.5], pose)),
                            },
                        );
                        let subject = Subject::Cart;
                        all.queued.insert(
                            5,
                            Arc::new(Shown {
                                subject,
                                rev: 1,
                                data,
                            }),
                        );
                    }
                    client_tick(&mut s);
                    client_tick(&mut s);
                    let told = TOLD.take();
                    assert_eq!(told.len(), 2, "each tick");
                    for [x, y, z] in told {
                        assert!((x.hypot(z) - 0.25).abs() < 1e-6 && y == 0.0, "{x} {y} {z}");
                    }
                });
            },
        );
    }

    #[test]
    fn a_recorded_cart_replays_at_the_pose_its_oriented_entity_gives() {
        let host = FakeHost::new();
        let blocks = block_recording(&host);
        // `OrientedContraptionEntity.applyLocalTransforms`: halfway from yaw 80 to 100 is 90, which
        // is drawn as -90 about Y, then the pitch 10 about Z, then the initial yaw 90 about Y, and
        // the blocks' space moved half a block back from the anchor's centre.
        let pose = CartPose {
            offset: [0.0, 0.5, 0.0],
            yaw: [80.0, 100.0],
            pitch: [10.0, 10.0],
            initial: 90.0,
            motion: [0.0; 3],
        };
        let mut out = Recorder::new(&host, 0, 0, 0.0);
        draw_cart(&mut out, &pose, 0.5, &blocks);
        assert_eq!(
            out.finish().lines(),
            [
                "push",
                "translate [0.0, 0.5, 0.0]",
                "rotate [0.0, 1.0, 0.0] -90 [0.0, 0.0, 0.0]",
                "rotate [0.0, 0.0, 1.0] 10 [0.0, 0.0, 0.0]",
                "rotate [0.0, 1.0, 0.0] 90 [0.0, 0.0, 0.0]",
                "translate [-0.5, -0.5, -0.5]",
                "level_light",
                "push",
                "translate [1.0, 0.0, 0.0]",
                "quad create:block/casing [0.0, 0.0, 16.0, 16.0] 0xffffff",
                "pop",
                "pop",
            ]
        );
    }

    /// Follows a draw's pose as `Poses` does, noting it at each quad.
    #[derive(Default)]
    struct Posed(actor_draw::Poses);

    impl BlockEntityDrawContext for Posed {
        fn push(&mut self) {
            self.0.push();
        }
        fn pop(&mut self) {
            self.0.pop();
        }
        fn translate(&mut self, by: [f32; 3]) {
            self.0.translate(by);
        }
        fn rotate_about(&mut self, axis: [f32; 3], degrees: f32, pivot: [f32; 3]) {
            self.0.rotate_about(axis, degrees, pivot);
        }
        fn level_light(&mut self) {}
        fn quad(&mut self, _: &str, _: [[f32; 3]; 4], _: [f32; 4], _: u32) -> bool {
            self.0.part("quad", "up");
            true
        }
    }

    /// Where the recorded quad's block puts `p` (from its corner), relative to `position`.
    fn replayed(posed: &Posed, p: [f64; 3]) -> [f64; 3] {
        let pose = posed.0.out[0].2;
        let v = actor_draw::quat_apply(pose.q, p);
        std::array::from_fn(|i| pose.t[i] + v[i])
    }

    /// Where `space` with the block at `at` puts `p`, from `origin`, relative to `position`.
    fn spaced(
        space: Mat4,
        at: [f32; 3],
        origin: [f64; 3],
        position: [f64; 3],
        p: [f64; 3],
    ) -> [f64; 3] {
        let m = space * Mat4::from_translation(at.into());
        let w: [f32; 3] = m.transform_point3(Vec3::from(p.map(|v| v as f32))).into();
        std::array::from_fn(|i| origin[i] + f64::from(w[i]) - position[i])
    }

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-4)
    }

    #[test]
    fn a_carriage_board_stands_where_its_block_is_replayed() {
        let host = FakeHost::new();
        let blocks = block_recording(&host);
        let position = [10.0, 64.0, 20.0];
        for (heading, yaw, pitch) in [([1, 0], 90.0, 10.0), ([0, -1], 30.0, -12.0)] {
            let frame = Frame {
                pivot: [13.0, 66.0, 20.0],
                yaw,
                pitch,
                heading,
            };
            let mut posed = Posed::default();
            draw_blocks(&mut posed, position, &standing(frame), &blocks);
            let p = [0.3, 0.7, 0.2];
            assert!(close(
                replayed(&posed, p),
                spaced(
                    carriage_space(&frame),
                    [1.0, 0.0, 0.0],
                    frame.pivot,
                    position,
                    p
                )
            ));
        }
    }

    #[test]
    fn a_cart_board_stands_where_its_block_is_replayed() {
        let host = FakeHost::new();
        let blocks = block_recording(&host);
        let pose = CartPose {
            offset: [0.0, 0.8, 0.0],
            yaw: [40.0, 50.0],
            pitch: [-5.0, 15.0],
            initial: 90.0,
            motion: [0.0; 3],
        };
        let mut posed = Posed::default();
        draw_cart(&mut posed, &pose, 0.25, &blocks);
        let p = [0.3, 0.7, 0.2];
        let origin = pose.offset.map(f64::from);
        assert!(close(
            replayed(&posed, p),
            spaced(
                cart_space(&pose, 0.25),
                [1.0, 0.0, 0.0],
                origin,
                [0.0; 3],
                p
            )
        ));
    }
}
