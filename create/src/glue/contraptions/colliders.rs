//! Moving structures to the entities around them (`ContraptionCollider.collideEntities`): each
//! structure out of the world gives an entity its blocks' collision boxes as a moving collider,
//! so entities stand on it, walk into its sides and ride along as it moves and turns. Bearings,
//! windmills, clocks, pistons, pulleys and elevators each have a stand-in of Create's
//! `ControlledContraptionEntity`, gantries of `GantryContraptionEntity` and train carriages of
//! `CarriageContraptionEntity`, saved with the structure it carries (a carriage's is made again from
//! its train, and drawn by `trains::structure_renderer`); a cart's structure is
//! carried by its rider, so the cart under it passes (`canCollideWith`).
//!
//! A cart's boxes are a collider of the game's, which sweeps entities against them and carries the
//! bodies standing on them. The others `contacts` moves as Create does: each client its own player,
//! the server everything else.

use super::super::server::ServerLevel;
use super::super::subsystem::Subsystem;
use super::super::world::level_index;
use super::super::world::with_world;
use super::contacts::{self, Placing, Shape};
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentError, AttachmentKey, BlockShapeKind,
    BlockState, ClientHost, Collider, ColliderBox, ColliderPose, Compound, EntityJoinLevelEvent,
    EntityPart, EntityRef, EntitySpawn, Flow, GeneralEntityCategory, GeneralEntityTickEvent,
    GeneralSavePolicy, Holder, Host, HostSide, PlayerTickPostEvent, Registrar, RegistrationContext,
    RemovalReason, ServerHost, SpawnBody, Tag,
};
use create_engine::collider::{self, Aabb, Frame, Pose};
use create_engine::gantry;
use create_engine::kinetics::Dir;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, RwLock};

/// `ControlledContraptionEntity`: bearings', windmills', clocks', pistons', pulleys' and
/// elevators' structures.
pub const STATIONARY: &str = "create:stationary_contraption";
/// `GantryContraptionEntity`.
pub const GANTRY: &str = "create:gantry_contraption";
/// `CarriageContraptionEntity`.
pub const CARRIAGE: &str = "create:carriage_contraption";

/// The stand-ins' kinds, each with its tracking range in chunks and its update interval
/// (`AllEntityTypes.contraption`).
const KINDS: [(&str, i32, i32); 3] = [(STATIONARY, 20, 40), (GANTRY, 10, 40), (CARRIAGE, 15, 3)];

/// Whether an entity type is one of a structure's stand-ins.
pub(super) fn is_structure(kind: &str) -> bool {
    KINDS.iter().any(|k| k.0 == kind)
}

/// Whether clients who have turn `told.0` of a stand-in of `kind` since tick `told.1` are told of
/// `turn` at tick `now`.
fn turn_due(kind: &str, told: ([f32; 4], i64), turn: [f32; 4], now: i64) -> bool {
    let interval = KINDS.iter().find(|k| k.0 == kind).map_or(1, |k| k.2);
    turn != told.0 && now - told.1 >= i64::from(interval)
}

/// The structure a collider stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Owner {
    /// A structure its anchor block holds (a bearing, piston or pulley); a clock's hands by
    /// number.
    Anchor([i32; 3], u8),
    /// A gantry carriage's, by its key (`gantry::Moving::key`).
    Gantry([i32; 3]),
    /// A train's carriage.
    Carriage(u32, usize),
    /// A cart's, by the cart's entity.
    Cart(u32),
}

/// What a client draws a structure by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Its carrier, where the client has that entity (a cart's).
    Carrier,
    /// The block entity there, or a gantry's key, a clock's hands by number (`draw::standing`).
    Anchor([i32; 3], u8),
    /// The train's last motion (`trains::carriage_standing`).
    Carriage(u32, usize),
}

impl Source {
    /// Where the client draws the structure at `partial` into the frames after its tick `now`.
    pub fn pose(self, now: i64, partial: f32) -> Option<Pose> {
        match self {
            Source::Carrier => None,
            Source::Anchor(p, hand) => super::draw::standing(p, hand, now, partial),
            Source::Carriage(t, c) => crate::glue::trains::carriage_standing(t, c, partial),
        }
    }

    /// Where its own motion in the client's tick `now` began.
    pub fn stood(self, now: i64) -> Option<Pose> {
        match self {
            Source::Anchor(p, hand) => super::draw::stood(p, hand, now),
            Source::Carrier | Source::Carriage(..) => self.pose(now, 0.0),
        }
    }

    /// Whether it is another carriage of the train `other` is one of.
    pub fn is_fellow(self, other: Source) -> bool {
        let train = |s| match s {
            Source::Carriage(train, _) => Some(train),
            Source::Carrier | Source::Anchor(..) => None,
        };
        self != other && train(self).is_some() && train(self) == train(other)
    }

    /// The tick it set off, and where from, as far as the server last told of its motion.
    pub fn set_off(self) -> Option<(i64, Pose)> {
        let Source::Anchor(p, hand) = self else {
            return None;
        };
        let tick = super::draw::set_off(p)?;
        Some((tick, super::draw::standing(p, hand, tick, 0.0)?))
    }
}

/// What carries the boxes.
#[derive(Clone, Copy, Debug)]
pub enum Carrier {
    /// A stand-in of this kind, put where the structure is each tick.
    Own(&'static str),
    /// An entity that moves with the structure (a cart's rider).
    Entity(EntityRef),
}

struct Placed {
    entity: EntityRef,
    own: bool,
    blocks: u64,
    shift: [f64; 3],
    /// Where its boxes stand and how they are turned.
    at: [f64; 3],
    rotation: [f32; 4],
    /// Where its boxes stood a tick before.
    before: ([f64; 3], [f32; 4]),
    /// Where the carrier goes in its own tick and, for a cart's rider, its boxes' turn with it
    /// (`apply_to`).
    next: ([f64; 3], [f32; 4]),
    shape: Arc<Shape>,
    /// Where its structure was at the end of the last tick.
    now: ([f64; 3], [f64; 4]),
    /// Where its structure stands, as placed last.
    pose: Pose,
    tick: i64,
    /// The turn clients have of a stand-in, and the tick they heard it.
    told: ([f32; 4], i64),
}

/// The key of the structure a stand-in carries, saved with it, so that the one that comes back
/// with its chunk carries its structure on, solid from the start. Issued by `register`.
static CARRYING: RwLock<Option<AttachmentKey<Option<Owner>>>> = RwLock::new(None);

fn carrying() -> Option<AttachmentKey<Option<Owner>>> {
    CARRYING.read().ok()?.clone()
}

/// The saved form of the structure a stand-in carries.
fn carrying_codec() -> AttachmentCodec<Option<Owner>> {
    AttachmentCodec {
        encode: |owner, _| {
            let (kind, at, n) = match owner {
                Some(Owner::Anchor(p, n)) => (0, *p, i32::from(*n)),
                Some(Owner::Gantry(p)) => (1, *p, 0),
                Some(Owner::Carriage(..) | Owner::Cart(_)) | None => (-1, [0; 3], 0),
            };
            Ok(Some(Compound::from([
                ("Kind".into(), Tag::Int(kind)),
                ("At".into(), Tag::IntArray(at.to_vec())),
                ("N".into(), Tag::Int(n)),
            ])))
        },
        decode: |saved, _| {
            let int = |key: &str| match saved.get(&key.into()) {
                Some(Tag::Int(v)) => Ok(*v),
                _ => Err(AttachmentError::Decode),
            };
            let Some(Tag::IntArray(at)) = saved.get(&"At".into()) else {
                return Err(AttachmentError::Decode);
            };
            let at: [i32; 3] = at
                .as_slice()
                .try_into()
                .map_err(|_| AttachmentError::Decode)?;
            let n = int("N")?;
            Ok(match int("Kind")? {
                0 => Some(Owner::Anchor(at, n.clamp(0, 255) as u8)),
                // Up to 0.2.4 they went by the block they started from alone.
                1 => Some(Owner::Gantry(match gantry::started(at) {
                    (start, 0) => gantry::key(start, 1),
                    _ => at,
                })),
                _ => None,
            })
        },
    }
}

thread_local! {
    static PLACED: RefCell<HashMap<(usize, Owner), Placed>> = RefCell::new(HashMap::new());
    /// Stand-ins that came back with their chunks this tick, by their structures.
    static LOADED: RefCell<HashMap<(usize, Owner), EntityRef>> = RefCell::new(HashMap::new());
    /// Stand-ins that came back carrying nothing.
    static STRAYS: RefCell<Vec<(usize, EntityRef)>> = const { RefCell::new(Vec::new()) };
    /// The structure each carrier carries, by the carrier's entity id.
    static CARRIERS: RefCell<HashMap<u32, (usize, Owner)>> = RefCell::new(HashMap::new());
}

/// The carrier standing in for `owner` in level `dim` (a carriage's renderer draws through it).
pub fn carrier(dim: usize, owner: Owner) -> Option<EntityRef> {
    PLACED.with_borrow(|m| m.get(&(dim, owner)).map(|p| p.entity))
}

/// The boxes structure `owner` in level `dim` has now (its blocks' collision shapes), a block's own
/// offset off its centre and shifted (`Shape::shift`).
pub fn shape(dim: usize, owner: Owner) -> Option<Arc<Shape>> {
    PLACED.with_borrow(|m| m.get(&(dim, owner)).map(|p| p.shape.clone()))
}

/// Where structure `owner` in level `dim` stands, as placed last in a level tick.
pub fn pose(dim: usize, owner: Owner) -> Option<Pose> {
    PLACED.with_borrow(|m| m.get(&(dim, owner)).map(|p| p.pose))
}

/// [`pose`] of one that was placed at tick `now`.
pub(super) fn pose_at(dim: usize, owner: Owner, now: i64) -> Option<Pose> {
    PLACED.with_borrow(|m| {
        let placed = m.get(&(dim, owner)).filter(|p| p.tick == now);
        placed.map(|p| p.pose)
    })
}

/// Where a player `[half their width, height]` who had the place `at` (in its blocks' space) on
/// structure `owner` has it now ([`create_engine::rejoin::fits`]). Nobody is put on one turned on
/// its side.
pub fn fits(dim: usize, owner: Owner, at: [f64; 3], body: [f64; 2]) -> Option<[f64; 3]> {
    PLACED.with_borrow(|m| {
        let p = m.get(&(dim, owner)).filter(|p| upright(p.rotation))?;
        let place = [0, 1, 2].map(|i| at[i] - 0.5 + p.shift[i]);
        let fits = create_engine::rejoin::fits(&p.shape.boxes, place, body)?;
        Some([at[0], at[1] + fits[1] - place[1], at[2]])
    })
}

/// Whether nothing of structure `owner` stands between its places `from` and `to`
/// ([`create_engine::rejoin::clear`]).
pub fn clear(dim: usize, owner: Owner, from: [f64; 3], to: [f64; 3], body: [f64; 2]) -> bool {
    PLACED.with_borrow(|m| {
        m.get(&(dim, owner)).is_some_and(|p| {
            let framed = |at: [f64; 3]| [0, 1, 2].map(|i| at[i] - 0.5 + p.shift[i]);
            create_engine::rejoin::clear(&p.shape.boxes, framed(from), framed(to), body)
        })
    })
}

/// Whether a structure turned by `rotation` stands upright enough to stand on.
pub fn upright(rotation: [f32; 4]) -> bool {
    let [x, _, z, _] = rotation;
    1.0 - 2.0 * (x * x + z * z) > UPRIGHT
}

/// The share of up a structure keeps that is not on its side; the steepest track's is more.
const UPRIGHT: f32 = 0.6;

/// Whether the structure an anchor keeps as `owner` (not a cart's or a carriage's) has a block at
/// offset `local`.
pub fn anchored_has(dim: usize, owner: Owner, local: [i32; 3]) -> bool {
    anchored_blocks(dim, owner).iter().any(|(o, _)| *o == local)
}

/// Whether `entity` is a stand-in of ours for a structure.
pub fn stands_in(host: &dyn Host, entity: EntityRef) -> bool {
    entity
        .kind(host)
        .is_some_and(|k| is_structure(&k.name(host)))
}

/// The offsets of the seats of structure `owner` (not a carriage's), in the order of its blocks.
pub fn seats(lv: &mut ServerLevel<'_>, owner: Owner) -> Vec<[i32; 3]> {
    let blocks = match owner {
        Owner::Cart(_) => carrier(lv.dim, owner)
            .and_then(|rider| crate::glue::trains::cart_states(lv, rider))
            .unwrap_or_default()
            .into_iter()
            .map(|(o, s)| (o, Some(s)))
            .collect::<Vec<_>>(),
        _ => anchored_blocks(lv.dim, owner)
            .into_iter()
            .map(|(o, s)| (o, super::unnum(s)))
            .collect(),
    };
    super::moving_seats::seats_among(&*lv.host, blocks)
}

/// The state of the block at offset `local` of the structure `owner` (not a carriage's).
pub fn block_of(
    lv: &mut ServerLevel<'_>,
    owner: Owner,
    local: [i32; 3],
) -> Option<crate::platform::BlockState> {
    match owner {
        Owner::Cart(_) => carrier(lv.dim, owner)
            .and_then(|rider| crate::glue::trains::cart_states(lv, rider))
            .and_then(|blocks| blocks.into_iter().find(|(o, _)| *o == local))
            .map(|(_, s)| s),
        _ => anchored_blocks(lv.dim, owner)
            .into_iter()
            .find(|(o, _)| *o == local)
            .and_then(|(_, s)| super::unnum(s)),
    }
}

/// Whether the structure `owner` (not a carriage's) has a seat at offset `local`.
pub fn has_seat(lv: &mut ServerLevel<'_>, owner: Owner, local: [i32; 3]) -> bool {
    let state = block_of(lv, owner, local);
    state.is_some_and(|s| super::moving_seats::is_seat(&*lv.host, s))
}

/// The structure the carrier `entity` (a stand-in, or a cart's rider) carries.
pub fn owner_of(entity: u32) -> Option<(usize, Owner)> {
    CARRIERS.with_borrow(|c| c.get(&entity).copied())
}

/// A structure's blocks (offsets and states), for telling whether its boxes must be made again.
pub fn blocks_hash(blocks: &[([i32; 3], u32)]) -> u64 {
    let mut h = DefaultHasher::new();
    blocks.hash(&mut h);
    h.finish()
}

/// The structures out of the world give entities their boxes: after every structure moved this
/// tick (after `Contraptions`, `Carts` and `Trains`), and the boxes go there in their carriers'
/// next tick (`apply_to`).
pub struct Colliders;

impl Subsystem for Colliders {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        // Clients draw a structure by its anchor or its train, and meet it where they draw it. A
        // carriage's stand-in is drawn by its renderer
        // (`trains::structure_renderer`) while its 16-block box is in view, so a longer carriage
        // can be culled at the screen edge. Every stand-in is saved: a `NoSave` general entity
        // can ride but cannot carry a passenger (vanilla's `startRiding` refusal), so riders and
        // the roof collider would not follow a carriage's. One that comes back from a save is
        // discarded as a stray and made again from its train.
        for (kind, chunks, interval) in KINDS {
            let path = kind.trim_start_matches("create:");
            let size = if kind == CARRIAGE { 16.0 } else { 0.5 };
            if let Err(e) = r.declare_general_entity(
                path,
                GeneralEntityCategory::Misc,
                size,
                size,
                None,
                GeneralSavePolicy::Save,
                false,
                false,
                true,
                Some(crate::platform::PushReaction::IgnoreEntity),
                chunks,
                interval,
                1,
                &[],
            ) {
                crate::create_log!("[create] {path} type was refused: {e:?}");
            }
        }
        for kind in [STATIONARY, GANTRY, CARRIAGE] {
            r.entity_part(kind, Carrying);
        }
        match r.register_attachment_type(
            AttachmentDescriptor::new("create:carried_structure", || None::<Owner>)
                .serialize(carrying_codec()),
        ) {
            Ok(key) => {
                if let Ok(mut slot) = CARRYING.write() {
                    *slot = Some(key);
                }
            }
            Err(e) => crate::create_log!("[create] declaring carried_structure: {e:?}"),
        }
        contacts::register(r);
        super::moving_seats::register(r);
        super::footing::register(r);
        super::stand_in::register(r);
    }

    fn entity_renderers(&self, renderers: &mut dyn crate::platform::EntityRenderers) {
        for kind in [STATIONARY, GANTRY] {
            renderers.register(kind.to_owned(), Arc::new(super::stand_in::Renderer));
        }
        let footing = super::footing::FOOTING.to_owned();
        renderers.register(footing, Arc::new(super::seats::Unseen));
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        contacts::client_pass(host);
    }

    fn player_tick_pre(&self, host: HostSide, player: crate::platform::PlayerRef) {
        if let HostSide::Client(host) = host {
            contacts::others_stay(host, player.entity());
        }
    }

    fn player_tick(&self, host: HostSide, event: &mut PlayerTickPostEvent) {
        if let HostSide::Client(host) = host {
            contacts::stand(host, event.player.entity());
        }
    }

    fn client_reset(&self) {
        contacts::client_reset();
    }

    fn world_closed(&self) {
        PLACED.with_borrow_mut(HashMap::clear);
        CARRIERS.with_borrow_mut(HashMap::clear);
        LOADED.with_borrow_mut(HashMap::clear);
        STRAYS.with_borrow_mut(Vec::clear);
        contacts::world_closed();
        super::footing::world_closed();
        super::moving_seats::forget();
        super::rejoin::world_closed();
    }

    fn player_joined(&self, host: &mut dyn ServerHost, player: crate::platform::PlayerRef) {
        super::rejoin::logged_in(host, player);
    }

    /// A stand-in came back from its chunk's save: its structure takes it again as it places its
    /// collider in this tick, else it goes at the tick's end.
    fn entity_join_level(
        &self,
        host: &mut dyn ServerHost,
        event: &mut EntityJoinLevelEvent<'_>,
    ) -> Flow {
        if event.loaded_from_disk
            && [STATIONARY, GANTRY, CARRIAGE].contains(&event.kind)
            && let Some(dim) = level_index(event.dimension)
        {
            let entity = event.subject;
            let saved = carrying()
                .and_then(|key| {
                    key.get_existing(host, Holder::Entity(entity.id()), |value| value.copied())
                        .ok()
                })
                .flatten();
            let owner = saved.flatten();
            let stray = match owner {
                Some(owner) => LOADED.with_borrow_mut(|l| l.insert((dim, owner), entity)),
                None => {
                    if saved.is_none() && event.kind != CARRIAGE {
                        not_handed_over(host, event.kind, entity);
                    }
                    Some(entity)
                }
            };
            if let Some(stray) = stray {
                STRAYS.with_borrow_mut(|s| s.push((dim, stray)));
            }
        }
        Flow::Continue
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        place_anchored(lv);
        super::cabins::tick(lv);
        let (dim, now) = (lv.dim, lv.game_time());
        let gone: Vec<Placed> = PLACED.with_borrow_mut(|m| {
            let keys: Vec<(usize, Owner)> = m
                .iter()
                .filter(|(k, p)| k.0 == dim && p.tick != now)
                .map(|(k, _)| *k)
                .collect();
            keys.into_iter().filter_map(|k| m.remove(&k)).collect()
        });
        for p in gone {
            take_away(lv, &p);
        }
        let mut unclaimed: Vec<EntityRef> = LOADED.with_borrow_mut(|l| {
            let keys: Vec<(usize, Owner)> = l.keys().filter(|k| k.0 == dim).copied().collect();
            keys.into_iter().filter_map(|k| l.remove(&k)).collect()
        });
        STRAYS.with_borrow_mut(|s| {
            unclaimed.extend(s.iter().filter(|e| e.0 == dim).map(|e| e.1));
            s.retain(|e| e.0 != dim);
        });
        for e in unclaimed {
            e.remove(&mut *lv.host, RemovalReason::Discarded);
        }
        let placing: Vec<Placing> = PLACED.with_borrow(|m| {
            m.iter()
                .filter(|(k, _)| k.0 == dim)
                .map(|(k, p)| Placing {
                    carrier: p.entity,
                    shape: p.shape.clone(),
                    at: p.at,
                    rotation: p.rotation,
                    before: p.before,
                    mounted: matches!(k.1, Owner::Cart(_)),
                    held: (!p.own).then_some(p.next),
                })
                .collect()
        });
        super::bearings::tell_away(lv);
        super::cabins::tell(lv);
        contacts::publish_carriers(lv, sources(dim));
        contacts::server_pass(lv, &placing);
        super::footing::tick(lv, &placing);
        super::moving_seats::tick(lv);
        super::rejoin::tick(lv, &placing);
        let carriers: Vec<_> = PLACED.with_borrow(|m| {
            let here = m.iter().filter(|(k, _)| k.0 == dim);
            here.map(|(k, p)| (k.1, p.entity)).collect()
        });
        for (owner, carrier) in carriers {
            let seats = match owner {
                Owner::Carriage(train, car) => crate::glue::trains::seats_of(dim, train, car),
                _ => super::moving_seats::seats_of(dim, owner),
            };
            contacts::set_seats(&mut *lv.host, carrier, seats);
        }
    }
}

/// Says that `entity`, of a `kind` Create for Java has too, came without anything of the port's: the
/// game keeps no other data of such an entity, so the blocks Java's Create saved in it are gone.
pub fn not_handed_over(host: &dyn ServerHost, kind: &str, entity: EntityRef) {
    let at = entity.position(host).unwrap_or_default().map(f64::floor);
    log::warn!(
        "create: the moving structure ({kind}) at {at:?} was saved by Create for Java and can't be \
         read here. It is gone from this world: take it apart in a copy of the world with Create \
         for Java, then open that"
    );
}

/// The carriers of level `dim`'s structures, by what clients draw each structure by.
fn sources(dim: usize) -> Vec<(u32, Source)> {
    PLACED.with_borrow(|m| {
        m.iter()
            .filter(|(k, _)| k.0 == dim)
            .map(|(k, p)| {
                let source = match k.1 {
                    Owner::Anchor(at, hand) => Source::Anchor(at, hand),
                    Owner::Gantry(key) => Source::Anchor(key, 0),
                    Owner::Carriage(train, car) => Source::Carriage(train, car),
                    Owner::Cart(_) => Source::Carrier,
                };
                (p.entity.id(), source)
            })
            .collect()
    })
}

struct Carrying;

#[crate::platform::sunrise_part]
impl EntityPart for Carrying {
    fn general_entity_tick(&self, event: &mut GeneralEntityTickEvent<'_>) {
        let Some(entity) = event.subject.with_view(|v| v.handle()) else {
            return;
        };
        let host = event.subject.host();
        apply_to(host, entity);
    }
}

/// In the carrier's tick: it goes where its structure moved to in the last level tick, and a cart's
/// boxes turn as it did. The game carries the bodies standing on those by that move once the
/// level's entities ticked (it reads a collider's move from where it stood as the level's tick
/// began, and the structures move at the tick's end).
pub fn apply_to(host: &mut dyn ServerHost, entity: EntityRef) {
    let Some(key) = CARRIERS.with_borrow(|c| c.get(&entity.id()).copied()) else {
        return;
    };
    let Some((own, (at, rotation), turned)) = PLACED.with_borrow_mut(|m| {
        let p = m.get_mut(&key).filter(|p| p.entity == entity)?;
        if p.own {
            return Some((true, p.next, false));
        }
        let turned = p.rotation != p.next.1;
        p.before = (p.at, p.rotation);
        (p.at, p.rotation) = p.next;
        Some((false, p.next, turned))
    }) else {
        return;
    };
    if turned {
        let _ = entity.set_collider_pose(host, ColliderPose::new(rotation, [0.0; 3]));
        contacts::set_turn(host, entity, rotation);
    }
    if own && entity.position(&*host) != Some(at) {
        entity.teleport_to(host, at, None);
    }
}

/// `AbstractContraptionEntity.moveCollidedEntitiesOnDisassembly`: as structure `owner`'s blocks
/// go back into the world at `placed`, the bodies standing on its boxes go onto them.
pub fn lift_riders(lv: &mut ServerLevel<'_>, owner: Owner, placed: Pose) {
    super::moving_seats::landed(lv, owner, |o| {
        placed
            .to_world(o.map(|v| f64::from(v) + 0.5))
            .map(|v| v.floor() as i32)
    });
    // Where it stands, and where it stood a tick before: one turned round goes back to a whole
    // offset at once (`LinearActuatorBlockEntity.onSpeedChanged`), from under its riders.
    let Some((carrier, shape, frames)) = PLACED.with_borrow(|m| {
        let p = m.get(&(lv.dim, owner))?;
        let frame = |(at, rotation): ([f64; 3], [f32; 4])| Frame {
            at,
            rotation: rotation.map(f64::from),
            shift: p.shift,
        };
        let frames = [frame((p.at, p.rotation)), frame(p.before)];
        Some((p.entity, p.shape.clone(), frames))
    }) else {
        return;
    };
    let boxes = &shape.boxes;
    let reach = boxes.iter().flatten().fold(0.0_f64, |r, v| r.max(v.abs())) * 3.0_f64.sqrt() + 2.0;
    let lo = frames[0].at.map(|v| v - reach);
    let hi = frames[0].at.map(|v| v + reach);
    let around = lv.level.entities_in(&*lv.host, lo, hi).unwrap_or_default();
    let carriers: Vec<u32> = CARRIERS.with_borrow(|c| c.keys().copied().collect());
    let mut moved = Vec::new();
    let platform: Vec<_> = boxes
        .iter()
        .map(|b| collider::placed_box(b, frames[0].shift, &placed))
        .collect();
    // Where the server has a player is where a slow client or connection last had them.
    for player in lv.players() {
        let e = player.entity();
        if let Some(at) = super::rejoin::stands_on(lv, player, carrier.id()) {
            let to = super::rejoin::beside_blocks(lv, &platform, collider::on_placed(at, &placed));
            e.teleport_to(&mut *lv.host, to, None);
            super::rejoin::docks(&mut *lv.host, player, to);
            moved.push(e);
        }
    }
    for e in around {
        if e == carrier
            || moved.contains(&e)
            || carriers.contains(&e.id())
            || !contacts::meets(&*lv.host, carrier, e)
        {
            continue;
        }
        let Some([min, max]) = e.bounding_box(&*lv.host) else {
            continue;
        };
        let body = [min[0], min[1], min[2], max[0], max[1], max[2]];
        let onto = frames
            .iter()
            .find_map(|f| collider::placed_rider(boxes, *f, body, &placed));
        if let Some(to) = onto {
            e.teleport_to(&mut *lv.host, to, None);
        }
    }
}

fn take_away(lv: &mut ServerLevel<'_>, p: &Placed) {
    CARRIERS.with_borrow_mut(|c| c.remove(&p.entity.id()));
    if p.own {
        p.entity.remove(&mut *lv.host, RemovalReason::Discarded);
    } else {
        let _ = p.entity.set_collider(&mut *lv.host, None);
        contacts::forget(&mut *lv.host, p.entity);
    }
}

/// The structures the engine keeps out of the world by their anchors, where they stand now.
fn place_anchored(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let along = |base: [i32; 3], dir: [i32; 3], offset: f64| -> [f64; 3] {
        [0, 1, 2].map(|i| f64::from(base[i]) + f64::from(dir[i]) * offset)
    };
    let now = lv.game_time();
    let anchors: Vec<[i32; 3]> = with_world(|w| {
        let d = &w.dims[dim];
        d.windmills
            .keys()
            .chain(d.pistons.keys())
            .chain(d.lifts.clocks.keys())
            .copied()
            .collect()
    })
    .unwrap_or_default();
    let facings: HashMap<[i32; 3], Dir> = anchors
        .into_iter()
        .filter_map(|p| Some((p, super::anchor_facing(lv, p)?)))
        .collect();
    let standing: Vec<(Owner, &'static str, Pose, u64)> = with_world(|w| {
        let d = &w.dims[dim];
        let mut out = Vec::new();
        let mut put = |owner, kind, pose, blocks: &[([i32; 3], u32)]| {
            if !blocks.is_empty() {
                out.push((owner, kind, pose, blocks_hash(blocks)));
            }
        };
        for (p, m) in &d.windmills {
            if let Some(f) = facings.get(p) {
                let deg = f64::from(m.turn.angle_at(now));
                let pose = Pose::turned(*p, f.axis(), deg);
                put(Owner::Anchor(*p, 0), STATIONARY, pose, &m.blocks);
            }
        }
        for (p, m) in &d.pistons {
            // `ControlledContraptionEntity.tickContraption`: it stays without its piston's column.
            if let Some(f) = facings.get(p).copied().or(m.facing) {
                let pose = Pose::translated(along(m.anchor, f.offset(), f64::from(m.offset)));
                put(Owner::Anchor(*p, 0), STATIONARY, pose, &m.blocks);
            }
        }
        for g in &d.gantries {
            let corner = along(g.start, g.shaft_facing.offset(), f64::from(g.offset));
            put(
                Owner::Gantry(g.key()),
                GANTRY,
                Pose::translated(corner),
                &g.blocks,
            );
        }
        let l = &d.lifts;
        for (p, c) in &l.pulleys {
            let base = [c.anchor[0], c.anchor[1] + c.initial, c.anchor[2]];
            let pose = Pose::translated(along(base, [0, -1, 0], f64::from(c.offset)));
            put(Owner::Anchor(*p, 0), STATIONARY, pose, &c.blocks);
        }
        for (p, e) in &l.elevators {
            let corner = [f64::from(e.anchor[0]), e.y, f64::from(e.anchor[2])];
            let pose = Pose::translated(corner);
            put(Owner::Anchor(*p, 0), STATIONARY, pose, &e.blocks);
        }
        for (p, c) in &l.clocks {
            let axis = c.facing.axis();
            let hour = Pose::turned(*p, axis, f64::from(c.clock.hour));
            put(Owner::Anchor(*p, 0), STATIONARY, hour, &c.hour);
            if let Some((_, minute)) = &c.minute {
                let pose = Pose::turned(*p, axis, f64::from(c.clock.minute));
                put(Owner::Anchor(*p, 1), STATIONARY, pose, minute);
            }
        }
        out
    })
    .unwrap_or_default();
    for (owner, kind, pose, hash) in standing {
        place(
            lv,
            owner,
            Carrier::Own(kind),
            pose,
            hash,
            || anchored_blocks(dim, owner),
            super::unnum,
        );
    }
}

pub(super) fn anchored_blocks(dim: usize, owner: Owner) -> Vec<([i32; 3], u32)> {
    with_world(|w| {
        let d = &w.dims[dim];
        let l = &d.lifts;
        match owner {
            Owner::Anchor(p, 0) => d
                .windmills
                .get(&p)
                .map(|m| &m.blocks)
                .or_else(|| d.pistons.get(&p).map(|m| &m.blocks))
                .or_else(|| l.pulleys.get(&p).map(|m| &m.blocks))
                .or_else(|| l.elevators.get(&p).map(|m| &m.blocks))
                .or_else(|| l.clocks.get(&p).map(|m| &m.hour))
                .or_else(|| d.cabins.iter().find(|c| c.key == p).map(|c| &c.blocks))
                .cloned(),
            Owner::Anchor(p, _) => l
                .clocks
                .get(&p)
                .and_then(|c| c.minute.as_ref().map(|m| m.1.clone())),
            Owner::Gantry(key) => d
                .gantries
                .iter()
                .find(|g| g.key() == key)
                .map(|g| g.blocks.clone()),
            _ => None,
        }
    })
    .flatten()
    .unwrap_or_default()
}

/// The structure `owner` stands at `pose` now, its blocks hashing to `hash` (made by `blocks`
/// only when they changed, their states numbered as `state` reads them): its carrier's boxes
/// follow it (`apply_to`). A structure not placed in a level's tick is gone from it by the end of
/// the tick.
pub fn place(
    lv: &mut ServerLevel<'_>,
    owner: Owner,
    carrier: Carrier,
    pose: Pose,
    hash: u64,
    blocks: impl FnOnce() -> Vec<([i32; 3], u32)>,
    state: fn(u32) -> Option<BlockState>,
) {
    let key = (lv.dim, owner);
    let now = lv.game_time();
    let mut last = PLACED.with_borrow_mut(|m| m.remove(&key));
    if let Some(p) = last.take_if(|p| match carrier {
        Carrier::Entity(e) => p.entity != e,
        Carrier::Own(_) => lv.host.entity(p.entity.id()).is_none(),
    }) {
        take_away(lv, &p);
    }
    let own = matches!(carrier, Carrier::Own(_));
    let entity = match (carrier, &last) {
        (_, Some(p)) => p.entity,
        (Carrier::Entity(e), None) => e,
        (Carrier::Own(kind), None) => match LOADED.with_borrow_mut(|l| l.remove(&key)) {
            Some(e) => e,
            None => {
                let spawn = EntitySpawn::new(SpawnBody::General);
                let Some(e) = lv
                    .level
                    .spawn_entity(&mut *lv.host, kind, pose.centre, &spawn)
                else {
                    return;
                };
                if let Some(key) = carrying() {
                    let _ = key.set(&mut *lv.host, Holder::Entity(e.id()), Some(owner));
                }
                e
            }
        },
    };
    let at = if own {
        pose.centre
    } else {
        match entity.position(&*lv.host) {
            Some(at) => at,
            None => return,
        }
    };
    let shift = pose.shift_from(at);
    let rotation = unit(pose.rotation());
    let (was_at, was_turned) = match &last {
        Some(p) => (p.at, p.rotation),
        None => (entity.position(&*lv.host).unwrap_or(at), rotation),
    };
    let same_boxes = last
        .as_ref()
        .is_some_and(|p| p.blocks == hash && (0..3).all(|i| (p.shift[i] - shift[i]).abs() < 1e-6));
    let shape = match &last {
        Some(p) if same_boxes => p.shape.clone(),
        _ => {
            let list = blocks();
            let boxes = boxes(lv, &list, state, pose, shift);
            let shape = Arc::new(Shape::new(
                boxes
                    .iter()
                    .map(|b| [b.min[0], b.min[1], b.min[2], b.max[0], b.max[1], b.max[2]])
                    .collect(),
                shift,
                contacts::surfaces(&*lv.host, &list, state),
                contacts::looks(&list, state),
            ));
            if own && last.is_none() {
                let _ = entity.set_collider(&mut *lv.host, None);
            }
            if !own {
                let collider = Collider::new(boxes).with_rotation(was_turned);
                if let Err(e) = entity.set_collider(&mut *lv.host, Some(collider)) {
                    crate::create_log!("[create] a moving structure's collider was refused: {e:?}");
                    return;
                }
            }
            contacts::set_shape(&mut *lv.host, entity, shape.clone());
            if last.is_none() {
                contacts::set_turn(&mut *lv.host, entity, was_turned);
            }
            shape
        }
    };
    // Ahead of the structure's move at the next tick's end, so that what rides the carrier stands
    // where the structure's blocks will be.
    let reported = (at, pose.rotation());
    let (to, turn) = last
        .as_ref()
        .map_or(reported, |p| collider::ahead(p.now, reported));
    let mut told = last.as_ref().map_or((was_turned, now), |p| p.told);
    let (at, rotation, before) = if own {
        if let Carrier::Own(kind) = carrier
            && turn_due(kind, told, rotation, now)
        {
            contacts::set_turn(&mut *lv.host, entity, rotation);
            told = (rotation, now);
        }
        (at, rotation, (was_at, was_turned))
    } else {
        let before = last.as_ref().map_or((was_at, was_turned), |p| p.before);
        (was_at, was_turned, before)
    };
    CARRIERS.with_borrow_mut(|c| c.insert(entity.id(), key));
    PLACED.with_borrow_mut(|m| {
        m.insert(
            key,
            Placed {
                entity,
                own,
                blocks: hash,
                shift,
                at,
                rotation,
                before,
                next: (to, unit(turn)),
                shape,
                now: reported,
                pose,
                tick: now,
                told,
            },
        )
    });
}

/// `q` as a unit quaternion of `f32`s, its `w` never negative: the same turn from tick to tick
/// is the same four numbers.
pub(super) fn unit(q: [f64; 4]) -> [f32; 4] {
    let len = q.iter().map(|v| v * v).sum::<f64>().sqrt() * q[3].signum();
    q.map(|v| (v / len) as f32)
}

/// The blocks' collision boxes (each block's shape where the structure has it now), joined, in
/// the carrier's frame.
fn boxes(
    lv: &ServerLevel<'_>,
    blocks: &[([i32; 3], u32)],
    state: fn(u32) -> Option<BlockState>,
    pose: Pose,
    shift: [f64; 3],
) -> Vec<ColliderBox> {
    let shapes: Vec<([i32; 3], Vec<Aabb>)> = blocks
        .iter()
        .map(|(o, s)| {
            let cell = pose
                .to_world(o.map(|v| f64::from(v) + 0.5))
                .map(|v| v.floor() as i32);
            let shape = state(*s)
                .and_then(|state| {
                    crate::glue::block_shape(
                        lv.level,
                        &*lv.host,
                        state,
                        cell,
                        BlockShapeKind::Collision,
                    )
                })
                .unwrap_or_default();
            (*o, shape)
        })
        .collect();
    collider::simplified(shapes.iter().map(|(o, s)| (*o, s.as_slice())))
        .into_iter()
        .map(|b| ColliderBox {
            min: [0, 1, 2].map(|i| b[i] + shift[i]),
            max: [0, 1, 2].map(|i| b[i + 3] + shift[i]),
        })
        .collect()
}

/// The structure `carrier` carries, as the level's passes have it.
#[cfg(test)]
pub(super) fn placing_for_test(carrier: EntityRef) -> Placing {
    PLACED.with_borrow(|m| {
        let p = m.values().find(|p| p.entity == carrier).unwrap();
        Placing {
            carrier,
            shape: p.shape.clone(),
            at: p.at,
            rotation: p.rotation,
            before: p.before,
            mounted: false,
            held: None,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ControlledContraptionEntity.tickContraption` leaves a structure whose controller's column
    /// isn't loaded where it is.
    #[test]
    fn a_piston_structure_stays_without_its_pistons_column() {
        use crate::glue::trains::test_server::{BARREL, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::colliders::tests::a_piston_structure_stays_without_its_pistons_column",
            || {
                let (mut s, world) = TestServer::with_create(&[(BARREL, 0)], &[]);
                with_test_world(world, || {
                    let state = super::super::num(s.state(BARREL));
                    let moving = create_engine::world::Moving {
                        anchor: [1, 70, 0],
                        blocks: vec![([0, 0, 0], state)],
                        offset: 40.0,
                        range: 64,
                        carried: Default::default(),
                        initial: 0,
                        facing: Some(Dir::East),
                        waiting: false,
                        limit: None,
                    };
                    let piston = [0, 70, 0];
                    with_world(|w| w.dims[0].pistons.insert(piston, moving));
                    s.unloaded.insert([0, 0]);
                    s.structure_stands = true;
                    Colliders.level_tick(&mut s.level());
                    let at = pose(0, Owner::Anchor(piston, 0)).map(|p| p.centre);
                    assert_eq!(at, Some([41.5, 70.5, 0.5]));
                });
            },
        );
    }

    #[test]
    fn clients_hear_of_a_stand_ins_turn_at_its_update_interval_and_of_its_last_one() {
        let turn = |tick: i64| [0.0, tick.min(100) as f32, 0.0, 1.0];
        for (kind, heard) in [(CARRIAGE, 34), (STATIONARY, 3), (GANTRY, 3)] {
            let (mut told, mut times) = ((turn(0), 0), 0);
            for now in 1..=200 {
                if turn_due(kind, told, turn(now), now) {
                    told = (turn(now), now);
                    times += 1;
                }
            }
            assert_eq!((times, told.0), (heard, turn(100)), "{kind}");
        }
    }
}
