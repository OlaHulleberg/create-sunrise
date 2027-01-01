//! Create's minecart contraptions: the cart assembler (`CartAssemblerBlock`,
//! `CartAssemblerBlockEntity`, `CartAssemblerBlockItem`), the contraptions carts carry
//! (`MountedContraption`, `OrientedContraptionEntity`), their items (`MinecartContraptionItem`)
//! and couplings (`MinecartCouplingItem`, `CouplingHandler`, `CouplingPhysics`,
//! `MinecartController`). The rules are `create_engine::cart`'s, `mounted`'s and `coupling`'s.
//! A saved general entity rides the cart and owns the carried structure. The overworld keeps
//! ordinary couplings and assembler modes. A cart handle is only a level-scoped live index;
//! unloading or removing a rider never leaves a second copy of its payload there.
//!
//! A contraption's storage blocks ride with their items (the contraptions subsystem's mounted
//! storage), which a furnace cart burns coal from (not a vault's or dispenser's), and its glue
//! goes back with it, turned as its blocks are. Its blocks take clicks as a moving structure's
//! do (`contraptions::draw::use_key`): its contraption controls turn their kind of actor off
//! (`/create_debug controls` clicks them too, at the cart's block), its levers, doors, deployers
//! and depots work. Couplings are drawn by clients (`coupling_draw`). The assembler's movement
//! mode is set on its value box (`interaction::values`), or `/create_debug carts mode`.
//!
//! A contraption's actors (drills, saws, harvesters, ploughs, rollers, deployers) work as it
//! rides (`tick_cart_actors`), dropping into its storage blocks and then into a chest
//! minecart's own inventory (`addExtraInventories`).

use super::super::net;
use super::super::server::{ServerLevel, update_all};
use super::super::states;
use super::super::subsystem::Subsystem;
use super::super::world::{level_id, level_index, with_world};
use super::super::world_data::WorldData;
use super::coupling_draw;
use super::structure::turned_state;
use crate::glue::config;
use crate::glue::contraptions::actors::{
    Mounted as CarriedStorage, Stored, restore_storage, take_storage_at,
};
use crate::glue::contraptions::cabins;
use crate::glue::contraptions::cart_log;
use crate::glue::contraptions::colliders;
use crate::glue::contraptions::{bearings::cells_of, found, from_java, gather_with_windmills};
use crate::glue::names::Named as _;
use crate::glue::nested;
use crate::glue::owned::LevelLists as _;
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentHolder, AttachmentKey, AttachmentQueries,
    BlockPart, BlockState, CanFitInsideContainerItemsEvent, ClientHost, CodecContext, Compound,
    Direction, DispenseItemEvent, Dispensed, EntityInteractEvent, EntityJoinLevelEvent,
    EntityMoveEvent, EntityPart, EntityRef, EntitySpawn, EntityUuid, Flow, GeneralEntityCategory,
    GeneralEntityTickEvent, GeneralSavePolicy, Hand, Holder, Host, HostSide, HostTransaction,
    InteractionResult, ItemKey, ItemPart, ItemStack, LoopContext, LoopSide, MinecartPassEvent,
    MoveCause, PlayerRef, Registrar, RegistrationContext, RemovalReason, ServerHost, SoundSource,
    SpawnBody, SubmitCustomGeometryEvent, Tag, Text, UseItemOnEvent, UseOnEvent,
};
use create_engine::Block;
use create_engine::actors::{Actor, Kind};
use create_engine::cart::{self, Assembler, RailType};
use create_engine::cart_log::Place;
use create_engine::contraption::Steadies;
use create_engine::coupling::{self, Body, Couplings, Stall};
use create_engine::glue::Glue;
use create_engine::kinetics::{Axis, Dir};
use create_engine::mounted::{self, Mode, Mounted, RailShape};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

pub const CONTRAPTION: &str = "create:contraption";
const COUPLING_ITEM: &str = "create:minecart_coupling";

/// The issued attachment keys of the rider's structure, motion and pending drops.
#[derive(Clone)]
struct Keys {
    payload: AttachmentKey<RiderPayload>,
    motion: AttachmentKey<RiderMotion>,
    drops: AttachmentKey<Vec<PendingDrop>>,
}

static KEYS: RwLock<Option<Keys>> = RwLock::new(None);

fn keys() -> Option<Keys> {
    KEYS.read().ok()?.clone()
}

/// Ordinary couplings and assembler settings.
static SAVED: WorldData = WorldData::new("create:minecart_contraptions", "minecarts.nbt");

/// The rider's structure: as loaded, until a tick decodes it, then the live one, encoded when
/// the rider is saved (`writeAdditional`).
#[derive(Clone)]
enum RiderPayload {
    Saved(Compound),
    Live(Arc<OnCart>),
}

fn encode_rider(
    payload: &RiderPayload,
    ctx: &CodecContext,
) -> Result<Option<Compound>, crate::platform::AttachmentError> {
    let data = match payload {
        RiderPayload::Saved(saved) => saved.clone(),
        RiderPayload::Live(on) => encode_payload(
            on,
            |id| ctx.block_state_string(super::car_state(id)?),
            |item| ctx.item_key_id(item).map(str::to_owned),
        ),
    };
    Ok(Some(nested::packed(
        data,
        nested::ATTACHED,
        "a minecart's structure",
    )))
}

fn decode_rider(
    saved: &Compound,
    _: &CodecContext,
) -> Result<RiderPayload, crate::platform::AttachmentError> {
    Ok(RiderPayload::Saved(nested::unpacked(saved)))
}

#[derive(Clone)]
enum RiderMotion {
    Saved(f32),
    Live(Arc<OnCart>),
}

fn encode_motion(
    motion: &RiderMotion,
    _: &CodecContext,
) -> Result<Option<Compound>, crate::platform::AttachmentError> {
    let yaw = match motion {
        RiderMotion::Saved(yaw) => *yaw,
        RiderMotion::Live(on) => on.m.turn.yaw,
    };
    Ok(Some(Compound::from([(
        "Yaw".into(),
        Tag::Float(yaw.to_bits()),
    )])))
}

fn decode_motion(
    saved: &Compound,
    _: &CodecContext,
) -> Result<RiderMotion, crate::platform::AttachmentError> {
    match get(saved, "Yaw") {
        Some(Tag::Float(bits)) => Ok(RiderMotion::Saved(crate::glue::finite_f32(f32::from_bits(
            *bits,
        )))),
        _ => Err(crate::platform::AttachmentError::Decode),
    }
}

#[derive(Clone, Debug, PartialEq)]
struct PendingDrop {
    pos: [i32; 3],
    stack: Compound,
}

#[allow(clippy::ptr_arg)]
fn encode_drops(
    drops: &Vec<PendingDrop>,
    _: &CodecContext,
) -> Result<Option<Compound>, crate::platform::AttachmentError> {
    let rows = drops
        .iter()
        .map(|drop| {
            let mut row = drop.stack.clone();
            row.insert("Pos".into(), Tag::IntArray(drop.pos.to_vec()));
            Tag::Compound(row)
        })
        .collect();
    let data = Compound::from([("Drops".into(), Tag::List(rows))]);
    Ok(Some(nested::packed(
        data,
        nested::ATTACHED,
        "what a minecart's structure let fall",
    )))
}

fn decode_drops(
    saved: &Compound,
    _: &CodecContext,
) -> Result<Vec<PendingDrop>, crate::platform::AttachmentError> {
    let saved = nested::unpacked(saved);
    let Some(Tag::List(rows)) = get(&saved, "Drops") else {
        return Err(crate::platform::AttachmentError::Decode);
    };
    Ok(rows
        .iter()
        .filter_map(|row| {
            let Tag::Compound(row) = row else { return None };
            let mut stack = row.clone();
            let Some(Tag::IntArray(pos)) = stack.remove(&"Pos".into()) else {
                return None;
            };
            Some(PendingDrop {
                pos: pos.try_into().ok()?,
                stack,
            })
        })
        .collect())
}

/// Declare the attachments once and keep their issued keys.
pub(in crate::glue) fn register_attachments(r: &mut dyn Registrar) {
    SAVED.register(r);
    let payload = r.register_attachment_type(
        AttachmentDescriptor::new("create:cart_rider", || RiderPayload::Saved(Compound::new()))
            .serialize(AttachmentCodec {
                encode: encode_rider,
                decode: decode_rider,
            }),
    );
    let motion = r.register_attachment_type(
        AttachmentDescriptor::new("create:cart_rider_motion", || RiderMotion::Saved(0.0))
            .serialize(AttachmentCodec {
                encode: encode_motion,
                decode: decode_motion,
            }),
    );
    let drops = r.register_attachment_type(
        AttachmentDescriptor::new("create:cart_rider_drops", Vec::new).serialize(AttachmentCodec {
            encode: encode_drops,
            decode: decode_drops,
        }),
    );
    match (payload, motion, drops) {
        (Ok(payload), Ok(motion), Ok(drops)) => {
            if let Ok(mut keys) = KEYS.write() {
                *keys = Some(Keys {
                    payload,
                    motion,
                    drops,
                });
            }
        }
        (payload, motion, drops) => {
            crate::create_log!(
                "[create] declaring cart attachments: {:?}",
                [payload.err(), motion.err(), drops.map(|_| ()).err()]
            );
        }
    }
}

fn payload(host: &mut dyn ServerHost, rider: EntityRef) -> Option<Arc<OnCart>> {
    let keys = keys()?;
    let holder = Holder::Entity(rider.id());
    let motion = keys
        .motion
        .get_existing(host, holder, |v| v.cloned())
        .ok()
        .flatten();
    if let Some(RiderMotion::Live(on)) = motion {
        return Some(on);
    }
    let saved = match keys
        .payload
        .get_existing(host, holder, |v| v.cloned())
        .inspect_err(|e| log::error!("create: a minecart's structure can't be read: {e:?}"))
        .ok()
        .flatten()?
    {
        RiderPayload::Live(on) => return Some(on),
        RiderPayload::Saved(saved) => saved,
    };
    let mut on = decode_payload(host, &saved, |name| super::car_of_text(host, name))?;
    if let Some(RiderMotion::Saved(yaw)) = motion {
        on.m.turn = mounted::Orientation::at(yaw);
    }
    let on = Arc::new(on);
    if let Err(e) = keys.motion.set(host, holder, RiderMotion::Live(on.clone())) {
        crate::create_log!("[create] caching cart rider motion: {e:?}");
    }
    Some(on)
}

fn save_rider(host: &mut dyn ServerHost, rider: EntityRef, on: Arc<OnCart>) -> bool {
    let Some(keys) = keys() else {
        return false;
    };
    let holder = Holder::Entity(rider.id());
    let result = host.transaction(|host, _| {
        keys.payload
            .set(host, holder, RiderPayload::Live(on.clone()))?;
        keys.motion.set(host, holder, RiderMotion::Live(on.clone()))
    });
    if let Err(e) = result {
        crate::create_log!("[create] saving cart rider: {e:?}");
        return false;
    }
    if cart_log::has(on.cart) {
        CARTS.with_borrow_mut(|c| c.untold.insert(on.cart, on));
    }
    true
}

/// A cart as a tick reads it.
#[derive(Clone, Debug)]
struct Cart {
    entity: EntityRef,
    uuid: u128,
    kind: String,
    pos: [f64; 3],
    velocity: [f64; 3],
    push: [f64; 3],
    fuel: i32,
}

impl Cart {
    fn read(host: &mut dyn ServerHost, entity: EntityRef) -> Option<Cart> {
        let kind = entity.kind(host).map(|k| k.name(host))?;
        if !kind.ends_with("minecart") {
            return None;
        }
        let minecart = host.minecart(entity)?;
        Some(Cart {
            entity,
            uuid: entity.uuid(host)?,
            pos: entity.position(host)?,
            velocity: entity.delta_movement(host).unwrap_or_default(),
            push: minecart.push(host).unwrap_or_default(),
            fuel: minecart.fuel(host).unwrap_or(0),
            kind,
        })
    }

    fn occupied(&self, host: &dyn Host) -> bool {
        self.entity.is_vehicle(host) == Some(true)
    }
}

/// A cart this module follows: where it is and where it was the tick before.
#[derive(Clone, Copy, Debug)]
struct Known {
    dim: usize,
    entity: EntityRef,
    rider: Option<EntityRef>,
    pos: [f64; 3],
    prev: [f64; 3],
}

/// The `OrientedContraptionEntity`'s payload. `cart` and `link` are meaningful only on
/// a rider, not on a packed item.
#[derive(Clone, Debug, PartialEq)]
struct OnCart {
    cart: u128,
    m: Mounted,
    link: Option<coupling::Link>,
    /// Its storage blocks' items (`MountedStorageManager`): each block's offset and slots.
    storage: CarriedStorage,
    /// The glue that held it (`Contraption.superglue`), in offsets from its anchor.
    glue: Vec<Glue>,
    /// What its other block entities and the engine kept for its blocks
    /// (`StructureBlockInfo.nbt`), as `actors::held_to_nbt` saves it.
    held: Option<Tag>,
    /// Its actors (drills, saws, harvesters, ploughs, rollers, deployers) and what they work
    /// on (`MovementContext`), made again from its blocks when it loads.
    carried: create_engine::actors::Carried,
    /// How its cart was when its actors stalled it (`setStalledExternally`'s `StallData`), while
    /// they do.
    stall: Option<Stall>,
    /// What the bearings on it hold upright, as saved; the live ones are the level's (`cabins`).
    cabins: Option<Tag>,
    /// The change its blocks left the world in (`contraptions::log`); 0: none since it is there.
    change: i64,
    /// The last move of what it holds between it and the world (`cart_log::moved`); 0: none.
    since: i64,
}

impl OnCart {
    fn paired_cart(&self) -> Option<u128> {
        self.link.map(|link| {
            if link.main == self.cart {
                link.connected
            } else {
                link.main
            }
        })
    }
}

/// The offset a chest minecart's own inventory is lent to its contraption's actors under
/// (`MountedContraption.addExtraInventories`: after the storage blocks).
pub(crate) const CART_INVENTORY: [i32; 3] = [i32::MIN, i32::MIN, i32::MIN];

/// `AbstractContraptionEntity.tickActors` for the contraptions on carts of `lv`, turned as
/// players see them (`OrientedContraptionEntity`: about its anchor's centre half a block over
/// its cart, `Y(angle - base) Z(pitch) Y(base)`): each actor works where it is. Their drops go
/// into its storage blocks, then into a chest minecart's own inventory, else to the ground.
fn tick_cart_actors(lv: &mut ServerLevel<'_>, nc: &Cart, on: &mut OnCart) {
    use crate::glue::contraptions::actors;
    if !on.carried.actors.is_empty() {
        let dim = lv.dim;
        let uuid = nc.uuid;
        let pose = mounted::pose(nc.pos, on.m.initial, &on.m.turn);
        let (pivot, turns) = (pose.centre, pose.turns);
        // The cart's own items (a chest minecart's), lent after the storage blocks.
        let items = nc
            .entity
            .capability(lv.host, &crate::platform::ENTITY_ITEMS, ())
            .filter(|_| nc.kind == "minecraft:chest_minecart");
        let before: Vec<Option<ItemStack>> = match &items {
            Some(items) => {
                let host = &mut *lv.host;
                (0..items.size(host))
                    .map(|i| {
                        let r = items.resource(host, i)?;
                        r.to_stack(items.amount(host, i))
                    })
                    .collect()
            }
            None => Vec::new(),
        };
        let key = held_key(uuid);
        let mut lent = on.storage.clone();
        if items.is_some() {
            lent.push((CART_INVENTORY, before.clone().into()));
        }
        actors::lend_storage(dim, key, lent);
        // The block data the cart keeps (its deployers' hands, its tanks) is lent the same way.
        actors::storage_from_nbt(lv, key, on.held.as_ref());
        // `damageEntities` leaves the cart carrying the structure alone.
        let carrier = create_engine::deployer::Carrier::Cart {
            initial: on.m.initial,
        };
        let stalled = actors::on_vehicle(&[nc.entity.id()], carrier, || {
            let blocks = &mut on.m.blocks;
            let tick = |carried: &mut _| actors::tick_posed_actors(lv, key, carried, pivot, &turns);
            // What an addon's actor changed is the rider's, saved and sent with it.
            actors::with_blocks_lent(dim, key, blocks, &mut on.carried, tick).0
        });
        on.carried.stalled = stalled;
        // Storage first: `held_to_nbt` saves what is lent under the key, and the storage is
        // the cart's own.
        let mut back = actors::lent_back(dim, key);
        let held = actors::held_to_nbt(lv, key);
        on.held = held;
        let after = back
            .iter()
            .position(|(o, _)| *o == CART_INVENTORY)
            .map(|i| back.remove(i).1);
        if back != on.storage {
            on.storage = back;
        }
        // What the actors put into the cart's own inventory goes into it, and what they used
        // from it comes out, all or none.
        if let (Some(items), Some(after)) = (&items, after) {
            let result = crate::platform::HostTransaction::transaction(&mut *lv.host, |h, tx| {
                for i in 0..before.len().max(after.len()) {
                    let (taken, put) = net_change(
                        before.get(i).and_then(Option::as_ref),
                        after.get(i).and_then(Option::as_ref),
                    );
                    if let Some(stack) = taken {
                        let r = crate::platform::ItemResource::of(&stack);
                        let got = items.extract_at(h, tx, i, &r, stack.count());
                        if got.map_err(|_| ())? != stack.count() {
                            return Err(());
                        }
                    }
                    if let Some(stack) = put {
                        let r = crate::platform::ItemResource::of(&stack);
                        let kept = items.insert_at(h, tx, i, &r, stack.count());
                        if kept.map_err(|_| ())? != stack.count() {
                            return Err(());
                        }
                    }
                }
                Ok::<(), ()>(())
            });
            if let Err(e) = result {
                crate::create_log!(
                    "[create] writing the actors' changes to the cart's inventory: {e:?}"
                );
            }
        }
    }
}

/// `PortableStorageInterfaceBlockEntity.canTransfer`: a contraption an interface is connected to
/// lends its storage to the logistics that follow this tick, actors or not. `Carts::write_entities`
/// takes it back and saves it before the level tick ends, so no save sees the storage without
/// what the transfers did.
fn lend_to_interfaces(lv: &mut ServerLevel<'_>, riders: &[Arc<OnCart>]) {
    use crate::glue::contraptions::actors;
    for on in riders {
        let key = held_key(on.cart);
        let carries = !on.storage.is_empty() || on.held.is_some();
        let lends = carries && actors::interface_holds(lv.dim, key);
        // Its cabins carry what they do in the level, and need no lending.
        if !lends && !(on.cabins.is_some() && cabins::at_interface(lv.dim, key)) {
            continue;
        }
        let known = CARTS.with_borrow(|c| c.known.get(&on.cart).copied());
        let Some((rider, pos)) = known.and_then(|k| Some((k.rider?, k.pos))) else {
            continue;
        };
        CARTS.with_borrow_mut(|c| {
            c.at_interface.insert(on.cart, (lv.dim, chunk_of(pos)));
        });
        if lends && !cart_log::is_untold(on.cart) && !cart_log::may_be_twice(on.cart) {
            actors::lend_storage(lv.dim, key, on.storage.clone());
            actors::storage_from_nbt(lv, key, on.held.as_ref());
            CARTS.with_borrow_mut(|c| c.lent.push((lv.dim, on.cart, rider)));
        }
    }
}

/// What was moved between the carts of `lv` and the world since the last call is a move of its own,
/// which the cart keeps, the columns name and the log knows.
fn name_moves(lv: &mut ServerLevel<'_>) {
    for (key, columns) in cart_log::take_moved(lv.dim) {
        let Some(rider) = cart_rider(lv.dim, key) else {
            continue;
        };
        let Some(now) = payload(lv.host, rider) else {
            continue;
        };
        let was = CARTS.with_borrow(|c| c.last.get(&now.cart).cloned());
        let Some(was) = was.filter(|was| was.storage != now.storage || was.held != now.held) else {
            continue;
        };
        let mut on = (*now).clone();
        on.since = crate::glue::contraptions::kept::new_id();
        let on = Arc::new(on);
        if !save_rider(lv.host, rider, on.clone()) {
            continue;
        }
        let holds = |on: &OnCart| cargo_of(&*lv.host, on);
        cart_log::moved(
            lv.dim,
            on.cart,
            (was.since, || holds(&was)),
            on.since,
            &columns,
            holds(&on),
        );
        CARTS.with_borrow_mut(|c| c.last.insert(on.cart, on));
    }
}

/// What the structure `on` holds, as saved with it.
fn cargo_of(host: &dyn Host, on: &OnCart) -> Compound {
    let mut c = storage_to_nbt(on, |item| Some(item.name(host)));
    if let Some(held) = &on.held {
        c.insert(cart_log::HELD.into(), held.clone());
    }
    c
}

/// After a crash the cart of `on` can be in its file from before or after something was moved that
/// the world has or hasn't: it holds what fits the world. Whether that is something else.
fn hold_what_fits(host: &dyn Host, on: &mut OnCart) -> bool {
    let Some((since, holds)) = cart_log::met(on.cart, on.since) else {
        return false;
    };
    let mut data = turned_payload(host, on);
    for key in [cart_log::STORAGE, cart_log::HELD] {
        crate::glue::put_or_remove(&mut data, key, holds.get(&key.into()).cloned());
    }
    let same = |name: &str| super::car_of_text(host, name);
    let Some(mut now) = decode_payload(host, &data, same) else {
        return false;
    };
    now.since = since;
    *on = now;
    true
}

/// The carts of `lv` that left the place that has them are in the log until the next one does, and
/// each structure is kept as it is, for a move to be told from ([`name_moves`]).
fn follow_in_log(lv: &mut ServerLevel<'_>, carts: &HashMap<u128, Cart>, on: &[Arc<OnCart>]) {
    for on in on {
        let Some(nc) = carts.get(&on.cart) else {
            continue;
        };
        if !cart_log::is_moving(lv.dim, held_key(on.cart)) {
            CARTS.with_borrow_mut(|c| c.last.insert(on.cart, on.clone()));
        }
        let place = Place::Entities(lv.dim, chunk_of(nc.pos));
        if !cart_log::has_left(on.cart, place) {
            continue;
        }
        let Some(whole) = whole_cart(lv.host, lv.dim, nc.entity) else {
            continue;
        };
        let at = nc.pos.map(|v| v.floor() as i32);
        let carried = turned_payload(&*lv.host, on);
        cart_log::left(on.cart, on.change, (lv.dim, at), whole, carried);
        CARTS.with_borrow_mut(|c| c.untold.remove(&on.cart));
    }
}

/// The cart `entity` of level `dim` as the log keeps it: its data without who rides it.
fn whole_cart(host: &mut dyn ServerHost, dim: usize, entity: EntityRef) -> Option<Compound> {
    let mut data = entity.nbt(host)?;
    data.remove(&"Passengers".into());
    data.insert(
        "id".into(),
        Tag::String(entity.kind(host)?.name(host).as_str().into()),
    );
    data.insert(IN_LEVEL.into(), Tag::String(level_id(dim)?.as_str().into()));
    Some(data)
}

/// The key in a cart's data in the log of its level.
const IN_LEVEL: &str = "level";

/// What interfaces did to the storage lent by `lend_to_interfaces` goes back into `on`.
fn reclaim_lent(lv: &ServerLevel<'_>, on: &mut OnCart) {
    let Some((storage, held)) = crate::glue::contraptions::actors::take_lent(lv, held_key(on.cart))
    else {
        return;
    };
    if !storage.is_empty() {
        on.storage = storage;
    }
    if on.held.is_some() {
        on.held = held;
    }
}

/// What a slot of a chest minecart lost and gained while its contraption's actors worked on it,
/// as (taken out, put in): the net of the stack that was there and the one that is, with the
/// components of the stacks it comes from. A different stack takes the old one out whole.
fn net_change(
    was: Option<&ItemStack>,
    now: Option<&ItemStack>,
) -> (Option<ItemStack>, Option<ItemStack>) {
    match (was, now) {
        (Some(w), Some(n)) if w.is_stackable_with(n) => match n.count().cmp(&w.count()) {
            std::cmp::Ordering::Greater => (None, n.clone().shrink(w.count())),
            std::cmp::Ordering::Less => (w.clone().shrink(n.count()), None),
            std::cmp::Ordering::Equal => (None, None),
        },
        _ => (was.cloned(), now.cloned()),
    }
}

/// What the contraption on the cart in block `key` of level `dim` carries (its actors, controls
/// and the kinds turned off), for a click on its contraption controls, with the cart and where
/// each block is (by the cart's block: a cart's contraption turns with it); None for no such
/// cart.
pub(crate) fn take_cart_carried(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
) -> Option<(
    EntityRef,
    create_engine::actors::Carried,
    crate::glue::contraptions::actors::Place,
)> {
    let rider = rider_at(lv, key)?;
    let on = payload(lv.host, rider)?;
    let place = move |o: [i32; 3]| [key[0] + o[0], key[1] + o[1], key[2] + o[2]];
    Some((rider, on.carried.clone(), Box::new(place)))
}

/// Where the cart carrying the structure of `rider` is and the offsets of its blocks.
pub(crate) fn cart_blocks(
    lv: &mut ServerLevel<'_>,
    rider: EntityRef,
) -> Option<([f64; 3], Vec<[i32; 3]>)> {
    let pos = CARTS.with_borrow(|c| {
        c.known
            .values()
            .find(|known| known.dim == lv.dim && known.rider == Some(rider))
            .map(|known| known.pos)
    })?;
    let on = payload(lv.host, rider)?;
    Some((pos, on.m.blocks.iter().map(|(o, _)| *o).collect()))
}

/// The block of the cart whose contraption's rider is entity `rider` on this level, and that
/// rider.
pub(crate) fn cart_key_of(lv: &ServerLevel<'_>, rider: u32) -> Option<([i32; 3], EntityRef)> {
    CARTS.with_borrow(|c| {
        c.known.values().find_map(|known| {
            let r = known
                .rider
                .filter(|r| known.dim == lv.dim && r.id() == rider)?;
            Some((known.pos.map(|v| v.floor() as i32), r))
        })
    })
}

/// The UUID of the cart `entity` in level `dim`.
pub(crate) fn cart_uuid(dim: usize, entity: u32) -> Option<u128> {
    CARTS.with_borrow(|c| {
        let of = |k: &Known| k.dim == dim && k.entity.id() == entity;
        c.known.iter().find(|(_, k)| of(k)).map(|(uuid, _)| *uuid)
    })
}

/// The entity id of the cart `uuid` in level `lv`, if it is there.
pub(crate) fn cart_by_uuid(lv: &ServerLevel<'_>, uuid: u128) -> Option<u32> {
    let known = CARTS.with_borrow(|c| {
        let known = c.known.get(&uuid).filter(|k| k.dim == lv.dim)?;
        Some(known.entity)
    });
    let cart = known.or_else(|| lv.level.entity_by_uuid(&*lv.host, EntityUuid(uuid)))?;
    Some(cart.id())
}

/// The rider carrying the contraption of the cart in block `key`.
fn rider_at(lv: &ServerLevel<'_>, key: [i32; 3]) -> Option<EntityRef> {
    CARTS.with_borrow(|c| {
        c.known.values().find_map(|known| {
            (known.dim == lv.dim && known.pos.map(|v| v.floor() as i32) == key)
                .then_some(known.rider)
                .flatten()
        })
    })
}

/// The blocks of the structure `rider` carries on a cart, with their states, by offset.
pub(crate) fn cart_states(
    lv: &mut ServerLevel<'_>,
    rider: EntityRef,
) -> Option<Vec<([i32; 3], BlockState)>> {
    let on = payload(lv.host, rider)?;
    Some(
        on.m.blocks
            .iter()
            .filter_map(|(o, s)| Some((*o, super::car_state(*s)?)))
            .collect(),
    )
}

/// The blocks of the structure `rider` carries on a cart at these offsets are now these states
/// (`setContraptionBlockData`): the rider keeps them, and its clients get them.
pub(crate) fn set_cart_states(
    lv: &mut ServerLevel<'_>,
    rider: EntityRef,
    changed: &[([i32; 3], BlockState)],
) {
    let Some(mut on) = payload(lv.host, rider) else {
        return;
    };
    let m = Arc::make_mut(&mut on);
    for (at, s) in changed {
        if let Some(e) = m.m.blocks.iter_mut().find(|(o, _)| o == at) {
            e.1 = super::car_id(*s);
        }
    }
    save_rider(lv.host, rider, on);
}

/// `f` on what the block entities of the structure `rider` carries on a cart hold, lent under
/// the key it gives `f` as its actors' ticks lend it; kept by the rider again after, and sent
/// to its clients.
pub(crate) fn with_cart_held<R>(
    lv: &mut ServerLevel<'_>,
    rider: EntityRef,
    f: impl FnOnce(&mut ServerLevel<'_>, [i32; 3]) -> R,
) -> Option<R> {
    use crate::glue::contraptions::actors;
    let mut on = payload(lv.host, rider)?;
    let (dim, lent) = (lv.dim, held_key(on.cart));
    actors::lend_storage(dim, lent, on.storage.clone());
    actors::storage_from_nbt(lv, lent, on.held.as_ref());
    let r = f(lv, lent);
    let back = actors::lent_back(dim, lent);
    let held = actors::held_to_nbt(lv, lent);
    let m = Arc::make_mut(&mut on);
    m.storage = back;
    m.held = held;
    save_rider(lv.host, rider, on);
    actors::mark_dirty(dim, lent);
    Some(r)
}

/// The blocks (offsets and states) of the contraption `rider` carries.
pub(crate) fn cart_structure(
    host: &mut dyn ServerHost,
    rider: EntityRef,
) -> Option<Vec<([i32; 3], u32)>> {
    Some(payload(host, rider)?.m.blocks.clone())
}

/// `f` on the items of the contraption `rider` carries: its storage blocks', then its depots'
/// and creative crates'.
pub(crate) fn with_cart_storage<R>(
    host: &mut dyn ServerHost,
    rider: EntityRef,
    f: impl FnOnce(&CarriedStorage) -> R,
) -> Option<R> {
    let on = payload(host, rider)?;
    let shared = crate::glue::contraptions::actors::saved_shared(&*host, on.held.as_ref());
    if shared.is_empty() {
        return Some(f(&on.storage));
    }
    let mut all = on.storage.clone();
    all.extend(shared);
    Some(f(&all))
}

/// The tanks of the contraption `rider` carries, controller by controller.
pub(crate) fn cart_tanks(
    host: &mut dyn ServerHost,
    rider: EntityRef,
) -> Option<Vec<crate::glue::contraptions::actors::CarriedTank>> {
    let on = payload(host, rider)?;
    Some(crate::glue::contraptions::actors::held_carried_tanks(
        on.held.as_ref(),
    ))
}

/// The blocks of the contraption `rider` carries whose items stay their addon's own.
pub(crate) fn cart_item_accesses(
    host: &mut dyn ServerHost,
    rider: EntityRef,
) -> Option<Vec<crate::glue::contraptions::mounted_items::Access>> {
    let on = payload(host, rider)?;
    Some(crate::glue::contraptions::actors::saved_item_accesses(
        on.held.as_ref(),
    ))
}

/// Those tanks written ([`with_cart_held`]).
pub(crate) fn set_cart_tanks(
    host: &mut dyn ServerHost,
    rider: EntityRef,
    tanks: &[crate::glue::contraptions::actors::CarriedTank],
) {
    change_cart_held(host, rider, |dim, key| {
        crate::glue::contraptions::actors::set_carried_tanks(dim, key, tanks);
    });
}

/// [`with_cart_held`] in the level `rider` is known in; None when it is in none.
fn change_cart_held(
    host: &mut dyn ServerHost,
    rider: EntityRef,
    f: impl FnOnce(usize, [i32; 3]),
) -> Option<()> {
    let dim = CARTS.with_borrow(|c| {
        c.known
            .values()
            .find(|known| known.rider == Some(rider))
            .map(|known| known.dim)
    });
    let dimension = dim.and_then(super::super::world::level_id)?;
    let mut lv = ServerLevel::new(host, &dimension)?;
    with_cart_held(&mut lv, rider, |lv, key| f(lv.dim, key))
}

/// The key the contraption of `rider` is lent under to this tick's logistics
/// (`lend_to_interfaces`), while it is.
pub(crate) fn cart_lent(rider: EntityRef) -> Option<(usize, [i32; 3])> {
    CARTS.with_borrow(|c| {
        c.lent
            .iter()
            .find(|(.., r)| *r == rider)
            .map(|&(dim, cart, _)| (dim, held_key(cart)))
    })
}

/// Whether a contraption's key is one of a cart's ([`held_key`]).
pub(crate) fn is_cart_key(key: [i32; 3]) -> bool {
    key[0] == CART_KEY
}

/// The rider carrying the cart's contraption `key` ([`held_key`]) names in level `dim`.
pub(crate) fn cart_rider(dim: usize, key: [i32; 3]) -> Option<EntityRef> {
    CARTS.with_borrow(|c| {
        c.known
            .iter()
            .find(|(uuid, known)| known.dim == dim && held_key(**uuid) == key)
            .and_then(|(_, known)| known.rider)
    })
}

/// Whether the cart of contraption `key`, which had cabins, is in the level and carries no
/// contraption any more.
pub(crate) fn lost_its_structure(lv: &ServerLevel<'_>, key: [i32; 3]) -> bool {
    let host = &*lv.host;
    let uuid = CARTS.with_borrow_mut(|c| c.with_cabins.remove(&key));
    let cart = uuid.and_then(|uuid| lv.level.entity_by_uuid(host, EntityUuid(uuid)));
    cart.is_some_and(|cart| {
        let contraption = |e: &EntityRef| e.kind(host).is_some_and(|k| k.name(host) == CONTRAPTION);
        cart.is_alive(host) == Some(true)
            && !crate::glue::passengers(cart, host)
                .unwrap_or_default()
                .iter()
                .any(contraption)
    })
}

/// The rider of contraption `key` keeps its cabins as they are now.
pub(crate) fn keep_cabins(lv: &mut ServerLevel<'_>, key: [i32; 3]) {
    let cabins = cabins::to_nbt(lv, key);
    if let Some(rider) = cart_rider(lv.dim, key)
        && let Some(mut on) = payload(lv.host, rider)
        && on.cabins != cabins
    {
        CARTS.with_borrow_mut(|c| c.with_cabins.insert(key, on.cart));
        Arc::make_mut(&mut on).cabins = cabins;
        save_rider(lv.host, rider, on);
    }
}

/// The items [`with_cart_storage`] gives of the contraption `rider` carries, kept on it.
pub(crate) fn set_cart_storage(
    host: &mut dyn ServerHost,
    rider: EntityRef,
    storage: CarriedStorage,
) -> bool {
    if storage.iter().any(|(_, s)| s.shares_held()) {
        let kept = change_cart_held(host, rider, |dim, key| {
            crate::glue::contraptions::actors::set_carried_storage(dim, key, storage);
        });
        return kept.is_some();
    }
    let Some(mut on) = payload(host, rider) else {
        return false;
    };
    Arc::make_mut(&mut on).storage = storage;
    save_rider(host, rider, on)
}

/// What [`take_cart_carried`] took, changed by its controls, goes back to the same rider.
pub(crate) fn put_cart_carried(
    lv: &mut ServerLevel<'_>,
    rider: EntityRef,
    carried: create_engine::actors::Carried,
) {
    if let Some(mut on) = payload(lv.host, rider) {
        if on.carried == carried {
            return;
        }
        Arc::make_mut(&mut on).carried = carried;
        save_rider(lv.host, rider, on);
    }
}

/// The x of every [`held_key`].
const CART_KEY: i32 = i32::MIN + 2;

/// The key a cart's contraption's block data is carried under while it is put back.
fn held_key(uuid: u128) -> [i32; 3] {
    [CART_KEY, (uuid >> 32) as i32, uuid as i32]
}

/// The key of how it was turned in a structure's data, where its rider doesn't keep that.
const YAW: &str = "Yaw";

/// The key of its cabins in a rider's saved structure.
const CABINS: &str = "Cabins";

/// The key a cart assembler saves its movement mode under.
const MODE: &str = "ScrollOption";

/// A cart assembler's block entity: its cooldown, its mode (`movementMode`) and the cart that
/// passed it since its last tick (`cartToAssemble`).
#[derive(Clone, Copy, Debug, Default)]
struct Station {
    cooldown: Assembler,
    mode: Mode,
    cart: Option<EntityRef>,
}

#[derive(Default)]
struct State {
    /// Carts followed, by UUID.
    known: HashMap<u128, Known>,
    /// Those with a structure that are in a level still and tick no more: a column stops ticking
    /// before the port is told that it leaves, and is written with them.
    resting: HashMap<u128, Known>,
    /// The structures on carts in the log as they were last saved, if that wasn't told since. A cart
    /// in a level other than the one that ticks can't be read.
    untold: HashMap<u128, Arc<OnCart>>,
    /// Each structure on a cart as it was before something is moved in or out of it.
    last: HashMap<u128, Arc<OnCart>>,
    /// The carts a storage interface held since a save, and the column: it takes from them for
    /// blocks beside it.
    at_interface: HashMap<u128, (usize, [i32; 2])>,
    couplings: Couplings,
    /// The carts that left a level, or whose rider did, not by unloading, and when: killed, or on
    /// their way to another.
    left_level: HashMap<u128, (Known, i64)>,
    /// The carts that went through a portal and are in no level till the one behind it has loaded,
    /// and since when.
    crossing: HashMap<u128, i64>,
    /// The carts that came into a level this tick, or of which an older copy goes: what leaves of
    /// them wasn't killed.
    lives_on: HashSet<u128>,
    /// The players who coupled carts for an item or got it back since the couplings were saved, and
    /// whose own data on disk doesn't say so.
    paying: HashSet<u128>,
    stations: HashMap<(usize, [i32; 3]), Station>,
    /// Assemblers with a cart to handle or cooling down.
    busy: Vec<(usize, [i32; 3])>,
    /// The players' couplings each level's players were last told of (`coupling_draw`), and
    /// when.
    told: HashMap<usize, (Vec<(u32, u32)>, i64)>,
    /// Riders whose storage is lent to interfaces until `write_entities`: level, cart, rider.
    lent: Vec<(usize, u128, EntityRef)>,
    /// How each cart was when its coupling's other cart went missing or was held still
    /// (`MinecartController.StallData`, the internal one).
    stalled: HashMap<u128, Stall>,
    /// Carts whose contraption was taken apart while its actors held them: they stand until a
    /// contraption rides them again.
    left: HashMap<u128, Stall>,
    /// The carts each level holds still (`StallData.tick`), by entity, and how they were turned
    /// when it began.
    pinned: HashMap<usize, HashMap<u32, Option<[f32; 2]>>>,
    /// The level ticking now ([`hold_stalled`]), whose held carts [`held_move`] stops.
    ticking: Option<usize>,
    /// The server is stopping: its levels' carts all leave without being removed
    /// (`server_stopping`).
    closing: bool,
    /// The carts that leave with the player logging out on them, until the next tick: they come
    /// back with the player.
    leaving: HashSet<u128>,
    /// The two carts of each coupling that ended as one of them left its level, and when, until
    /// they come into a level again.
    parted: HashMap<u128, i64>,
    /// The ones that did, by level, and the ticks the portal behind them stays shut to them.
    arrived: Vec<(usize, EntityRef, u32)>,
    /// The carts whose contraptions have cabins, by those' keys.
    with_cabins: HashMap<[i32; 3], u128>,
    /// The carts that came from the game's files and may have a structure, and where from.
    came: Vec<(usize, u128, [i32; 2])>,
    /// The saved data was read.
    loaded: bool,
    dirty: bool,
}

impl State {
    /// The one test a level tick makes while nothing is on a cart.
    fn idle(&self) -> bool {
        self.known.is_empty()
            && self.couplings.is_empty()
            && self.busy.is_empty()
            && self.left.is_empty()
    }
}

/// A rail's shape, and whether it is an activator rail and powered.
pub(super) type RailFacts = (RailShape, bool, bool);

thread_local! {
    static CARTS: RefCell<State> = RefCell::new(State::default());
    /// Rail facts by block state: its shape, and whether it is an activator rail and powered.
    static RAILS: RefCell<HashMap<BlockState, Option<RailFacts>>> =
        RefCell::new(HashMap::new());
    /// A player's first click with a coupling (`CouplingHandlerClient.selectedCart`).
    static SELECTED: crate::glue::clients::PerClient<EntityRef> =
        crate::glue::clients::PerClient::default();
}

pub struct Carts;

static END_ROD: std::sync::OnceLock<crate::platform::ParticleKey> = std::sync::OnceLock::new();
static DUST: std::sync::OnceLock<crate::platform::ParticleKey> = std::sync::OnceLock::new();

impl Subsystem for Carts {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        if let Err(e) = r.declare_general_entity(
            "contraption",
            GeneralEntityCategory::Misc,
            16.0,
            16.0,
            None,
            GeneralSavePolicy::Save,
            false,
            false,
            true,
            Some(crate::platform::PushReaction::IgnoreEntity),
            5,
            3,
            1,
            &[],
        ) {
            crate::create_log!("[create] cart contraption type was refused: {e:?}");
        }
        register_attachments(r);
        r.entity_part(CONTRAPTION, ContraptionRider);
        let _ = END_ROD.set(r.particle_key("minecraft:end_rod"));
        let _ = DUST.set(r.particle_key("minecraft:dust"));
        states::block_part(r, Block::CartAssembler, AssemblerBlock);
        let item = r.item_key("create:cart_assembler");
        r.item_part(item, AssemblerItem);
        for name in [
            "create:minecart_contraption",
            "create:furnace_minecart_contraption",
            "create:chest_minecart_contraption",
        ] {
            let item = r.item_key(name);
            r.item_part(item, ContraptionItem);
        }
    }

    fn world_closed(&self) {
        CARTS.with_borrow_mut(|c| *c = State::default());
        RAILS.with_borrow_mut(HashMap::clear);
    }

    /// Nothing is saved over data that was not read yet.
    fn world_save_start(&self, overworld: &mut ServerLevel<'_>) {
        carts_written(overworld.host, |_| true);
        CARTS.with_borrow_mut(|c| c.at_interface.clear());
        carried_now(&*overworld.host, |_| true);
        cart_log::players_save(overworld.host, None);
        cart_log::file_first();
        if !CARTS.with_borrow(|c| c.loaded) {
            load(overworld);
        }
        if CARTS.with_borrow(|c| c.dirty && c.loaded) {
            save(overworld);
        }
    }

    /// The game writes a player who leaves at once, without the item a coupling cost them: the
    /// coupling is saved too then. Not while another player who isn't written has the item of one
    /// in their file: that would be there twice.
    fn player_saved(&self, host: &mut dyn ServerHost, player: u128) {
        let all_paid = CARTS.with_borrow_mut(|c| {
            c.paying.remove(&player) && c.paying.is_empty() && c.dirty && c.loaded
        });
        if all_paid && let Some(lv) = ServerLevel::new(host, "minecraft:overworld") {
            save(&lv);
        }
    }

    /// An older version's assemblers have no mode in their block entities.
    fn chunk_load(&self, lv: &mut ServerLevel<'_>, chunk: [i32; 2], _data: &Compound) {
        let set = CARTS.with_borrow(|c| {
            c.stations.iter().any(|((dim, p), s)| {
                *dim == lv.dim && [p[0] >> 4, p[2] >> 4] == chunk && s.mode != Mode::Rotate
            })
        });
        if set {
            crate::glue::persist::mark_unsaved(lv.dim, chunk);
        }
    }

    /// `CartAssemblerBlockEntity`'s `movementMode`, for copies and prints of the block: its
    /// own is the world's ([`save`]).
    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut crate::glue::entity_data::Entities,
    ) {
        CARTS.with_borrow(|c| {
            for ((dim, p), s) in &c.stations {
                if *dim == lv.dim && [p[0] >> 4, p[2] >> 4] == chunk {
                    out.entry(*p)
                        .or_default()
                        .insert(MODE.into(), Tag::Int(s.mode.index() as i32));
                }
            }
        });
    }

    fn load_entity(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
        if block == Block::CartAssembler
            && let Some(Tag::Int(mode)) = tag.get(&MODE.into())
            && *mode != assembler_mode(lv.dim, pos)
        {
            set_assembler_mode(lv.dim, pos, *mode);
        }
    }

    fn saved_keys(&self, block: Block) -> &'static [&'static str] {
        if block == Block::CartAssembler {
            &[MODE]
        } else {
            &[]
        }
    }

    fn server_stopping(&self) {
        CARTS.with_borrow_mut(|c| c.closing = true);
    }

    fn register_commands(
        &self,
        _host: &mut dyn ServerHost,
        commands: &mut Vec<crate::platform::Command>,
    ) {
        commands.push(crate::platform::Command::op(
            "create_debug carts <args:text>",
            2,
        ));
        commands.push(crate::platform::Command::op(
            "create_debug station <args:text>",
            2,
        ));
        commands.push(crate::platform::Command::op("create_debug railway", 2));
    }

    fn run_mod_command(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::glue::subsystem::CommandCall<'_>,
    ) -> Flow {
        if super::station_screen::debug_command(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        if super::conductor::debug_command(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        debug_command(host, event)
    }

    /// `ControllerRailBlock.onWrenched` (no sound: it places the turned rail and notifies), and
    /// the cart assembler's `onWrenched` and `onSneakWrenched`.
    fn wrench_used(
        &self,
        lv: &mut ServerLevel<'_>,
        player: crate::platform::PlayerRef,
        pos: [i32; 3],
        block: Block,
        _clicked: Dir,
        _point: [f64; 3],
        sneaking: bool,
    ) -> bool {
        match block {
            Block::CartAssembler => wrench_assembler(lv, player, pos, sneaking),
            Block::ControllerRail if !sneaking => wrench_controller_rail(lv, pos),
            _ => return false,
        }
        true
    }

    fn standalone_models(&self, models: &mut Vec<String>) {
        models.extend(coupling_draw::MODELS.iter().map(|m| (*m).to_owned()));
    }

    fn models_baked(&self, host: &mut dyn ClientHost) {
        coupling_draw::models_baked(&*host);
    }

    fn server_message(&self, _host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        if channel != coupling_draw::CHANNEL {
            return false;
        }
        coupling_draw::server_message(data);
        true
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        coupling_draw::tick(&*host);
    }

    fn client_reset(&self) {
        coupling_draw::reset();
    }

    fn submit_custom_geometry(
        &self,
        host: &dyn ClientHost,
        event: &mut SubmitCustomGeometryEvent<'_>,
    ) {
        coupling_draw::submit_custom_geometry(host, event);
    }

    /// An assembler gone from the world forgets its mode.
    fn block_changed(
        &self,
        dim: usize,
        pos: [i32; 3],
        old: u32,
        new: u32,
        _: crate::platform::BlockUpdateFlags,
    ) {
        if assembler(old).is_some() && assembler(new).is_none() {
            CARTS.with_borrow_mut(|c| {
                if c.stations.remove(&(dim, pos)).is_some() {
                    c.busy.retain(|b| *b != (dim, pos));
                    c.dirty = true;
                }
            });
        }
    }

    fn entity_join_level(
        &self,
        host: &mut dyn ServerHost,
        event: &mut EntityJoinLevelEvent<'_>,
    ) -> Flow {
        if event.kind.ends_with("minecart")
            && let Some(dim) = level_index(event.dimension)
            && let Some(uuid) = event.subject.uuid(host)
        {
            cart_joined(dim, uuid, event.subject, event.pos);
            if event.loaded_from_disk {
                let came = (dim, uuid, chunk_of(event.pos));
                CARTS.with_borrow_mut(|c| c.came.push(came));
            }
        }
        Flow::Continue
    }

    fn chunk_left_ticking(&self, lv: &mut ServerLevel<'_>, chunk: [i32; 2]) {
        let dim = lv.dim;
        carts_written(lv.host, |k| k.dim == dim && chunk_of(k.pos) == chunk);
        cart_log::file_first();
    }

    /// `CapabilityMinecartController.onEntityDeath`: a cart that left its level really gone
    /// lets go of its couplings.
    fn entity_leave_level(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::EntityLeaveLevelEvent<'_>,
    ) {
        let rider = event.kind == CONTRAPTION;
        if !rider && !event.kind.ends_with("minecart") {
            return;
        }
        let Some(mut lv) = ServerLevel::new(host, event.dimension) else {
            return;
        };
        note_left(&lv, event.entity);
        if !rider {
            cart_left(&mut lv, event.entity);
        }
    }

    fn entity_travels(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::EntityTravelToDimensionEvent<'_>,
    ) {
        goes_through(host, event.entity);
    }

    /// A column left the level: its carts are no longer followed until admission. It is written with
    /// them now, and where a player went away the port wasn't told that it stopped ticking.
    fn chunk_unload(&self, dim: usize, chunk: [i32; 2]) {
        let inside = |k: &Known| k.dim == dim && chunk_of(k.pos) == chunk;
        for (uuid, _) in carts_with_structure(inside) {
            cart_log::is_at(uuid, Place::Entities(dim, chunk));
        }
        cart_log::file_first();
        CARTS.with_borrow_mut(|c| {
            c.known.retain(|_, k| !inside(k));
            c.resting.retain(|_, k| !inside(k));
            let c = &mut *c;
            c.last
                .retain(|cart, _| c.known.contains_key(cart) || c.resting.contains_key(cart));
        });
    }

    /// A cart teleported to where nothing is loaded keeps its contraption, which the game would
    /// take off while neither is in the level.
    fn entity_mount(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::EntityMountEvent<'_>,
    ) -> Flow {
        if !event.mounting && on_its_way(host, event.kind, event.entity, event.vehicle) {
            return Flow::Cancel;
        }
        Flow::Continue
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        level_tick(lv);
    }

    /// What interfaces moved in or out of the storage lent this tick is the rider's saved storage.
    fn write_entities(&self, lv: &mut ServerLevel<'_>) {
        let lent = CARTS.with_borrow_mut(|c| {
            if c.lent.is_empty() {
                return Vec::new();
            }
            let mine: Vec<_> = c
                .lent
                .iter()
                .filter(|(dim, ..)| *dim == lv.dim)
                .map(|&(_, cart, rider)| (cart, rider))
                .collect();
            c.lent.retain(|(dim, ..)| *dim != lv.dim);
            mine
        });
        for (cart, rider) in lent {
            let Some(before) = payload(lv.host, rider) else {
                let _ = crate::glue::contraptions::actors::take_lent(lv, held_key(cart));
                continue;
            };
            let mut on = (*before).clone();
            reclaim_lent(lv, &mut on);
            if on != *before {
                save_rider(lv.host, rider, Arc::new(on));
            }
        }
        name_moves(lv);
    }

    fn entity_interact(
        &self,
        host: HostSide,
        event: &mut EntityInteractEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        interact_entity(host, event)
    }
}

/// `ControllerRailBlock.onWrenched`: the controller rail at `pos` turned by the wrench
/// (`create_engine::rail::wrenched`) to the first turn `isStableWith` accepts, then
/// `placeAndNotify`.
fn wrench_controller_rail(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    use crate::platform::{BlockFace, NeighbourUpdate, SupportType};
    use create_engine::rail::{Rail, Shape, wrenched};
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let host = &*lv.host;
    let (Some(shape), Some(backwards)) = (
        super::property(host, state, "shape").and_then(|s| Shape::read(&s)),
        super::property(host, state, "backwards"),
    ) else {
        return;
    };
    let rail = Rail {
        shape,
        backwards: backwards == "true",
        power: 0,
    };
    let rigid = |p: [i32; 3]| {
        lv.level
            .block_face_sturdy(host, p, BlockFace::Up, SupportType::Rigid)
            == Some(true)
    };
    // `isStableWith`.
    let stable = |s: Shape| {
        let o = s.pointing().offset();
        rigid([pos[0], pos[1] - 1, pos[2]])
            && (!s.ascending() || rigid([pos[0] + o[0], pos[1], pos[2] + o[2]]))
    };
    let Some(next) = wrenched(rail, stable) else {
        return;
    };
    let backwards = if next.backwards { "true" } else { "false" };
    let Some(placed) = super::with_props(
        host,
        state,
        &[("shape", next.shape.name()), ("backwards", backwards)],
    ) else {
        return;
    };
    // `placeAndNotify`.
    if lv.set_state(pos, placed, update_all()) {
        let above = [pos[0], pos[1] + 1, pos[2]];
        let below = [pos[0], pos[1] - 1, pos[2]];
        let ascending = next.shape.ascending().then_some(above);
        for at in std::iter::once(below).chain(ascending) {
            let _ =
                lv.level
                    .update_neighbors(&mut *lv.host, at, placed, NeighbourUpdate::Neighbours);
        }
    }
}

/// `create_debug carts list` (the contraptions on carts, couplings and assembler modes) and
/// `create_debug carts mode <x> <y> <z> <0|1|2>` (an assembler's mode, as its board sets it), for
/// tests.
fn debug_command(
    host: &mut dyn ServerHost,
    event: &mut crate::glue::subsystem::CommandCall<'_>,
) -> Flow {
    let cmd = event.command;
    if cmd
        .literals
        .iter()
        .map(String::as_str)
        .ne(["create_debug", "carts"])
    {
        return Flow::Continue;
    }
    let args = match cmd.argument("args") {
        Some(crate::platform::CommandArgumentValue::String(s)) => s.clone(),
        _ => String::new(),
    };
    let words: Vec<&str> = args.split_whitespace().collect();
    let line = match words.as_slice() {
        ["mode", x, y, z, m] => {
            let p = [x, y, z].map(|v| v.parse::<i32>().unwrap_or(0));
            let dim = match event.source {
                crate::platform::CommandSource::Player { player, .. } => player
                    .dimension(&*host)
                    .and_then(|d| level_index(&d.to_string())),
                _ => None,
            }
            .unwrap_or(0);
            set_assembler_mode(dim, p, m.parse().unwrap_or(0));
            format!("assembler {p:?} mode {}", assembler_mode(dim, p))
        }
        _ => {
            let dim = match event.source {
                crate::platform::CommandSource::Player { player, .. } => player
                    .dimension(&*host)
                    .and_then(|d| level_index(&d.to_string())),
                _ => None,
            }
            .unwrap_or(0);
            let mut out = Vec::new();
            for (uuid, rider) in indexed_riders(dim) {
                let Some(on) = payload(host, rider) else {
                    continue;
                };
                let stored: u32 = on
                    .storage
                    .iter()
                    .flat_map(|(_, slots)| slots.iter().flatten())
                    .map(ItemStack::count)
                    .sum();
                out.push(format!("cart {:08x} {} blocks mode {} initial {:?} yaw {:.1} coupled {} actors {} stored {stored}",
                    (uuid >> 96) as u32, on.m.blocks.len(), on.m.mode.name(), on.m.initial,
                    on.m.turn.yaw, on.link.is_some(), on.carried.actors.len()));
            }
            CARTS.with_borrow(|c| {
                for l in c.couplings.carts.values().filter_map(|x| x.leading) {
                    out.push(format!(
                        "coupling {:08x}-{:08x} length {} contraption {}",
                        (l.main >> 96) as u32,
                        (l.connected >> 96) as u32,
                        l.length,
                        l.contraption
                    ));
                }
                for ((d, p), s) in &c.stations {
                    out.push(format!("assembler {d} {p:?} mode {}", s.mode.name()));
                }
            });
            if out.is_empty() {
                "no carts".to_owned()
            } else {
                out.join("; ")
            }
        }
    };
    let _ = host.commands().feedback(Text::literal(line), false);
    Flow::Cancel
}

/// The assembler at `pos`'s mode (`movementMode`, `ScrollOptionBehaviour.get`).
pub fn assembler_mode(dim: usize, pos: [i32; 3]) -> i32 {
    CARTS.with_borrow(|c| {
        c.stations
            .get(&(dim, pos))
            .map_or(0, |s| s.mode.index() as i32)
    })
}

/// A pick on the assembler's value box (`ScrollOptionBehaviour.setValue`): the mode the next
/// contraption it assembles takes.
pub fn set_assembler_mode(dim: usize, pos: [i32; 3], value: i32) {
    let Some(mode) = Mode::from_index(value) else {
        return;
    };
    CARTS.with_borrow_mut(|c| {
        c.stations.entry((dim, pos)).or_default().mode = mode;
        c.dirty = true;
    });
    crate::glue::persist::mark_pos_unsaved(dim, pos);
}

fn assembler(state: u32) -> Option<create_engine::parts::StateInfo> {
    with_world(|w| {
        let (b, info) = w.table.get(state)?;
        (b == Block::CartAssembler).then_some(*info)
    })
    .flatten()
}

/// One of item `id`.
fn item_stack(host: &dyn Host, id: &str, count: u32) -> Option<ItemStack> {
    let key = host.item_key(&crate::platform::Identifier::parse(id).ok()?)?;
    ItemStack::new(key, count)
}

/// A rail block's shape, and whether it is an activator rail and powered (`BlockTags.RAILS`:
/// vanilla's rails and Create's rail blocks), read once per state.
fn rail_at(lv: &ServerLevel<'_>, p: [i32; 3]) -> Option<RailFacts> {
    rail_facts(&*lv.host, lv.block_state(p)?)
}

/// The rail facts of `state`, on either side.
pub(super) fn rail_facts(host: &dyn Host, state: BlockState) -> Option<RailFacts> {
    if let Some(known) = RAILS.with_borrow(|r| r.get(&state).copied()) {
        return known;
    }
    let facts = super::state_parts(host, state).and_then(|(name, props)| {
        let rail = matches!(
            name.as_str(),
            "minecraft:rail"
                | "minecraft:powered_rail"
                | "minecraft:detector_rail"
                | "minecraft:activator_rail"
                | "create:controller_rail"
                | "create:cart_assembler"
        );
        if !rail {
            return None;
        }
        let prop = |k: &str| props.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        let shape = RailShape::read(prop("shape")?)?;
        let powered = prop("powered") == Some("true");
        Some((shape, name == "minecraft:activator_rail", powered))
    });
    RAILS.with_borrow_mut(|r| r.insert(state, facts));
    facts
}

/// `AbstractMinecart.getCurrentRailPosition`: the cart's block, or the one below when that is a
/// rail.
fn rail_under(lv: &ServerLevel<'_>, pos: [f64; 3]) -> Option<RailFacts> {
    let p = pos.map(|v| v.floor() as i32);
    rail_at(lv, [p[0], p[1] - 1, p[2]]).or_else(|| rail_at(lv, p))
}

fn status(host: &mut dyn ServerHost, player: Option<crate::platform::PlayerRef>, text: &str) {
    if let Some(p) = player {
        super::action_bar(host, p, Text::literal(text));
    }
}

// ---------------------------------------------------------------------------------------------
// The assembler block

/// The assembler's part: the carts that pass it, and clicks on it.
struct AssemblerBlock;

#[crate::platform::sunrise_part]
impl BlockPart for AssemblerBlock {
    /// `onMinecartPass`: a cart Create may load (`canAssembleTo`) is handled at its next tick
    /// (`assembleNextTick`: the first cart to pass since then).
    fn minecart_pass(&self, host: &mut dyn ServerHost, event: &mut MinecartPassEvent) {
        let Some(kind) = event.entity.kind(&*host).map(|k| k.name(&*host)) else {
            return;
        };
        if !cart::can_assemble_to(&kind) {
            return;
        }
        let Some(dim) = event
            .entity
            .level(&*host)
            .and_then(|l| level_index(l.dimension().id(&*host)?))
        else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        CARTS.with_borrow_mut(|c| {
            let s = c.stations.entry((dim, pos)).or_default();
            if s.cart.is_none() {
                s.cart = Some(event.entity);
            }
            if !c.busy.contains(&(dim, pos)) {
                c.busy.push((dim, pos));
            }
        });
    }

    /// `CartAssemblerBlock.useItemOn`: another rail type's item swaps the rail it stands in
    /// for. The wrench is `WrenchItem.useOn`'s (`wrench_used`), which a sneaking click reaches
    /// too: the game skips a block's `useItemOn` for a sneaking player holding an item.
    fn use_item_on(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => return predict_rail_swap(host, event),
        };
        swap_rail(host, event.state, event.click)
    }
}

/// `CartAssemblerBlock.useItemOn` on the server.
pub(in crate::glue) fn swap_rail(
    host: &mut dyn ServerHost,
    state: BlockState,
    click: &crate::platform::BlockClick<'_>,
) -> Option<InteractionResult> {
    let stack = click.stack?;
    let item = stack.item().name(&*host);
    let player = crate::glue::clicker(&*host, click)?;
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let info = assembler(lv.block(click.pos))?;
    let kind = RailType::from_item(&item)?;
    let previous = info.rail_type.unwrap_or(RailType::PoweredRail);
    if kind == previous {
        return None;
    }
    let next = super::with_props(&*lv.host, state, &[("rail_type", kind.name())])?;
    // Nothing is spent or given back for a swap the level refused, and a rail that could
    // not be taken from the hand leaves the assembler as it was.
    if !lv.set_state(click.pos, next, update_all()) {
        return Some(InteractionResult::Fail);
    }
    let creative = player.is_creative(&*lv.host) == Some(true);
    if !crate::glue::items::use_one(lv.host, player, click.hand) {
        lv.set_state(click.pos, state, update_all());
        return Some(InteractionResult::Fail);
    }
    if !creative && let Some(back) = item_stack(&*lv.host, previous.item(), 1) {
        crate::glue::items::give_back(lv.host, player, back);
    }
    let at = click.pos.map(|v| f64::from(v) + 0.5);
    lv.level.play_sound(
        &mut *lv.host,
        "minecraft:entity.item.pickup",
        at,
        SoundSource::Players,
        1.0,
        1.0,
        None,
    );
    Some(InteractionResult::SuccessServer)
}

/// `CartAssemblerBlock.useItemOn` answers SUCCESS on the client too for another rail's item, so
/// the client does not place that rail against the assembler before the server answers.
fn predict_rail_swap(
    host: &mut dyn ClientHost,
    event: &UseItemOnEvent<'_>,
) -> Option<InteractionResult> {
    let kind = RailType::from_item(&event.click.stack?.item().name(&*host))?;
    let previous = super::super::client_state(&*host, event.state)?
        .1
        .rail_type
        .unwrap_or(RailType::PoweredRail);
    (kind != previous).then_some(InteractionResult::Success)
}

/// `CartAssemblerBlock.onWrenched` and `onSneakWrenched` on the assembler at `pos`.
fn wrench_assembler(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    pos: [i32; 3],
    sneaking: bool,
) {
    let (Some(state), Some(info)) = (lv.block_state(pos), assembler(lv.block(pos))) else {
        return;
    };
    let east_west = info.rail != Some(create_engine::rail::Shape::NorthSouth);
    let shape = |ew: bool| if ew { "east_west" } else { "north_south" };
    if sneaking {
        // `onSneakWrenched`: the assembler to the player (`getDropsNoRail`), its rail stays.
        let kind = info.rail_type.unwrap_or(RailType::PoweredRail);
        let Some(base) = super::default_state(&*lv.host, kind.item()) else {
            return;
        };
        let mut props = vec![("shape", shape(east_west))];
        if kind == RailType::ControllerRail {
            props.push(("backwards", if info.backwards { "true" } else { "false" }));
        }
        let Some(rail) = super::with_props(&*lv.host, base, &props) else {
            return;
        };
        let creative = player.is_creative(&*lv.host) == Some(true);
        let Some(stack) = item_stack(&*lv.host, "create:cart_assembler", 1) else {
            return;
        };
        // Create gives the drops first; a refused give leaves the assembler (and its mode) as it is.
        if !creative && let Err(e) = player.give_stack(lv.host, stack) {
            crate::create_log!("[create] giving the wrenched cart assembler: {e:?}");
            return;
        }
        lv.set_state(pos, rail, update_all());
        return;
    }
    let (ew, backwards) = cart::wrenched(east_west, info.backwards);
    let backwards = if backwards { "true" } else { "false" };
    if let Some(s) = super::with_props(
        &*lv.host,
        state,
        &[("shape", shape(ew)), ("backwards", backwards)],
    ) && lv.set_state(pos, s, update_all())
    {
        // `world.updateNeighborsAt(pos.below(), this)`.
        let _ = lv.level.update_neighbors(
            &mut *lv.host,
            [pos[0], pos[1] - 1, pos[2]],
            s,
            crate::platform::NeighbourUpdate::Neighbours,
        );
    }
}

/// `CartAssemblerBlockItem.tryPlaceAssembler`: on a straight flat rail of a kind it takes, the
/// rail becomes an assembler holding it.
struct AssemblerItem;

#[crate::platform::sunrise_part]
impl ItemPart for AssemblerItem {
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => return Some(predict_assembler(&*host, event.pos)),
        };
        let player = crate::glue::player_of(&*host, event.player)?;
        let dimension = player
            .level(&*host)?
            .dimension()
            .id(&*host)
            .map(str::to_owned)?;
        let mut lv = ServerLevel::new(host, &dimension)?;
        Some(if place_assembler(&mut lv, player, event.hand, event.pos) {
            InteractionResult::SuccessServer
        } else {
            InteractionResult::Fail
        })
    }
}

/// The client's answer to the assembler's item on the block at `pos`: it goes on no other block
/// than a rail it takes, so the game must not show it placed there or taken from the hand.
fn predict_assembler(host: &dyn ClientHost, pos: [i32; 3]) -> InteractionResult {
    let rail = host
        .level(host.dimension())
        .and_then(|l| super::state_parts(host, l.block_state(host, pos)?))
        .and_then(|(name, props)| {
            let shape = &props.iter().find(|(k, _)| k == "shape")?.1;
            cart::placed_on(&name, shape, None, Dir::North)
        });
    match rail {
        Some(_) => InteractionResult::Success,
        None => InteractionResult::Fail,
    }
}

/// Whether the assembler was placed: the rail written, the item taken from `hand` (outside
/// creative) and the sound played. A rail that cannot be written or an item that cannot be
/// taken leaves the rail as it was.
fn place_assembler(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    hand: crate::platform::Hand,
    pos: [i32; 3],
) -> bool {
    let Some(state) = lv.block_state(pos) else {
        return false;
    };
    let Some((name, props)) = super::state_parts(&*lv.host, state) else {
        return false;
    };
    let prop = |k: &str| props.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let shape = prop("shape").unwrap_or_default();
    let backwards =
        (name == "create:controller_rail").then(|| prop("backwards").is_some_and(|v| v == "true"));
    let yaw = player.entity().rotation(&*lv.host).map_or(0.0, |r| r[0]);
    let facing = create_engine::place::horizontal_direction(yaw);
    let Some((kind, east_west, backwards)) = cart::placed_on(&name, &shape, backwards, facing)
    else {
        if RailType::from_item(&name).is_none() {
            status(
                lv.host,
                Some(player),
                "Place your Cart Assembler on a rail block",
            );
        }
        return false;
    };
    let Some(placed) = lv
        .host
        .block_state_default(states::key(Block::CartAssembler))
        .and_then(|base| {
            super::with_props(
                &*lv.host,
                base,
                &[
                    (
                        "shape",
                        if east_west {
                            "east_west"
                        } else {
                            "north_south"
                        },
                    ),
                    ("rail_type", kind.name()),
                    ("backwards", if backwards { "true" } else { "false" }),
                ],
            )
        })
    else {
        return false;
    };
    if !lv.set_state(pos, placed, update_all()) {
        return false;
    }
    if !crate::glue::items::use_one(lv.host, player, hand) {
        lv.set_state(pos, state, update_all());
        return false;
    }
    lv.level.play_sound(
        &mut *lv.host,
        "minecraft:block.stone.place",
        pos.map(|v| f64::from(v) + 0.5),
        SoundSource::Blocks,
        1.0,
        1.0,
        None,
    );
    true
}

/// `CartAssemblerBlockEntity.tick` of the assembler at `pos`, at its turn in the block-entity walk
/// ([`create_engine::world::EntityTurn::CartAssembler`]); nothing for one with no cart that is not
/// cooling down. At most one cart every 8 ticks (`assemblyCooldown`), assembled onto or taken off
/// by the rail type and power (`getActionForCart`), then sent on, braked or left as the action
/// says.
pub fn assembler_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    if !CARTS.with_borrow(|c| c.busy.contains(&(dim, pos))) {
        return;
    }
    let handle = CARTS.with_borrow_mut(|c| {
        let s = c.stations.entry((dim, pos)).or_default();
        let cart = s.cart.take();
        let act = s.cooldown.tick(cart.is_some());
        if s.cooldown.since >= cart::COOLDOWN && !act {
            c.busy.retain(|b| *b != (dim, pos));
            if s.mode == Mode::Rotate {
                c.stations.remove(&(dim, pos));
            }
        }
        act.then_some(cart).flatten()
    });
    let Some(entity) = handle else { return };
    let Some(info) = assembler(lv.block(pos)) else {
        return;
    };
    let Some(nc) = Cart::read(lv.host, entity) else {
        return;
    };
    let carrying = rider_of(lv, &nc).is_some();
    let rail = info.rail_type.unwrap_or(RailType::PoweredRail);
    let action = cart::action(rail, info.powered, carrying || nc.occupied(&*lv.host));
    let axis = if info.rail == Some(create_engine::rail::Shape::NorthSouth) {
        Axis::Z
    } else {
        Axis::X
    };
    if action.assembles() {
        assemble(lv, pos, axis, info.backwards, &nc);
    }
    if action.disassembles() {
        disassemble_at(lv, axis, info.backwards, &nc);
    }
    // `getMotionDirection`: the way the cart moves along the rail.
    let v = nc.velocity;
    let facing = if axis == Axis::X {
        if v[0] < 0.0 { Dir::West } else { Dir::East }
    } else if v[2] < 0.0 {
        Dir::North
    } else {
        Dir::South
    };
    let centre = [
        f64::from(pos[0]) + 0.5 - nc.pos[0],
        f64::from(pos[1]) + 0.5 - nc.pos[1],
        f64::from(pos[2]) + 0.5 - nc.pos[2],
    ];
    // `CartAssemblerBlockEntity.tryAssemble`: conductors beside the rail turn the cart.
    if let Some(motion) = cart::cart_motion(
        action,
        axis,
        info.backwards,
        v,
        facing,
        |d| {
            let offset = d.offset();
            let at = [0, 1, 2].map(|i| pos[i] + offset[i]);
            lv.level.is_redstone_conductor(&*lv.host, at) == Some(true)
        },
        centre,
    ) {
        let _ = nc.entity.set_delta_movement(lv.host, motion);
    }
}

/// The minecarts of `lv` in the block at `p`'s column of space, near it.
fn carts_near(lv: &mut ServerLevel<'_>, p: [i32; 3], skip: u128) -> Vec<Cart> {
    let lo = [
        f64::from(p[0]) - 1.0,
        f64::from(p[1]) - 1.0,
        f64::from(p[2]) - 1.0,
    ];
    let hi = [
        f64::from(p[0]) + 2.0,
        f64::from(p[1]) + 2.0,
        f64::from(p[2]) + 2.0,
    ];
    let found = lv.level.entities_in(&*lv.host, lo, hi).unwrap_or_default();
    found
        .into_iter()
        .filter_map(|e| Cart::read(lv.host, e))
        .filter(|c| c.uuid != skip)
        .collect()
}

/// `MountedContraption.testSecondaryCartAssembler`: an assembler at `p` in line with the anchor
/// (along x or z) with a cart Create may load in its block (the first cart there, as long as
/// it is one of those) stands in for a second anchor; the cart is the contraption's
/// `connectedCart`.
fn secondary_cart(p: [i32; 3], anchor: [i32; 3], carts: &[Cart]) -> Option<&Cart> {
    let in_line = p[1] == anchor[1] && (p[0] == anchor[0] || p[2] == anchor[2]);
    if !in_line {
        return None;
    }
    let half = 0.49;
    let first = carts.iter().find(|c| {
        c.pos[0] + half > f64::from(p[0])
            && c.pos[0] - half < f64::from(p[0] + 1)
            && c.pos[2] + half > f64::from(p[2])
            && c.pos[2] - half < f64::from(p[2] + 1)
            && c.pos[1] + 0.7 > f64::from(p[1])
            && c.pos[1] < f64::from(p[1] + 1)
    })?;
    cart::can_assemble_to(&first.kind).then_some(first)
}

/// Resident rider handles in this level. Callers still check the rider's actual vehicle.
fn indexed_riders(dim: usize) -> Vec<(u128, EntityRef)> {
    CARTS.with_borrow(|c| {
        c.known
            .iter()
            .filter(|(_, k)| k.dim == dim)
            .filter_map(|(&uuid, k)| Some((uuid, k.rider?)))
            .collect()
    })
}

fn rider_of(lv: &ServerLevel<'_>, cart: &Cart) -> Option<EntityRef> {
    CARTS
        .with_borrow(|c| {
            c.known
                .get(&cart.uuid)
                .filter(|known| known.dim == lv.dim && known.entity == cart.entity)
                .and_then(|known| known.rider)
        })
        .filter(|rider| rider.vehicle(&*lv.host) == Some(cart.entity))
}

fn linked_rider(lv: &mut ServerLevel<'_>, cart: u128) -> Option<EntityRef> {
    live_links(lv)
        .into_iter()
        .find_map(|(rider, _, link)| (link.main == cart || link.connected == cart).then_some(rider))
}

fn live_links(lv: &mut ServerLevel<'_>) -> Vec<(EntityRef, Arc<OnCart>, coupling::Link)> {
    let mut links = Vec::new();
    for (uuid, rider) in indexed_riders(lv.dim) {
        let Some(on) = payload(lv.host, rider) else {
            continue;
        };
        if let Some(link) = on.link
            && let Some(cart) = lv.level.entity_by_uuid(&*lv.host, EntityUuid(uuid))
            && rider.vehicle(&*lv.host) == Some(cart)
        {
            links.push((rider, on, link));
        }
    }
    links
}

struct CouplingEdit {
    link: coupling::Link,
    ordinary: Couplings,
    reversed: Vec<(EntityRef, Arc<OnCart>)>,
}

impl CouplingEdit {
    fn apply(self, host: &mut dyn ServerHost) -> coupling::Link {
        for (rider, on) in self.reversed {
            save_rider(host, rider, on);
        }
        CARTS.with_borrow_mut(|c| {
            if c.couplings != self.ordinary {
                c.couplings = self.ordinary;
                c.dirty = true;
            }
        });
        self.link
    }
}

/// Check the link and plan any chain reversals without publishing them yet.
fn prepare_coupling(
    lv: &mut ServerLevel<'_>,
    a: u128,
    b: u128,
    distance: f64,
    contraption: bool,
) -> Result<CouplingEdit, coupling::Refused> {
    let mut merged = CARTS.with_borrow(|c| c.couplings.clone());
    let links = live_links(lv);
    for &(_, _, link) in &links {
        merged.carts.entry(link.main).or_default().leading = Some(link);
        merged.carts.entry(link.connected).or_default().connected = Some(link);
    }
    let most = config::rules().max_cart_coupling_length;
    merged.try_couple(a, b, distance, most, contraption, |uuid| {
        lv.level
            .entity_by_uuid(&*lv.host, EntityUuid(uuid))
            .is_some()
    })?;
    let link = merged.get(a).leading.ok_or(coupling::Refused::Silent)?;
    let pair = |l: &coupling::Link| (l.main.min(l.connected), l.main.max(l.connected));
    let mut riders: HashSet<_> = links.iter().map(|(_, _, l)| pair(l)).collect();
    let reversed = links
        .into_iter()
        .filter_map(|(rider, mut on, before)| {
            let after = merged.get(before.main).connected?;
            if !after.contraption || after.main != before.connected {
                return None;
            }
            Arc::make_mut(&mut on).link = Some(after);
            Some((rider, on))
        })
        .collect();
    // What a rider keeps isn't kept here too; a command's contraption coupling is.
    riders.insert(pair(&link));
    merged.carts.retain(|_, c| {
        let kept = |l: &coupling::Link| !l.contraption || !riders.contains(&pair(l));
        c.leading = c.leading.filter(kept);
        c.connected = c.connected.filter(kept);
        !c.is_empty()
    });
    Ok(CouplingEdit {
        link,
        ordinary: merged,
        reversed,
    })
}

fn anchor_state(host: &dyn Host, axis: &str) -> Option<BlockState> {
    let base = host.block_state_default(states::key(Block::MinecartAnchor))?;
    super::with_props(host, base, &[("axis", axis)])
}

fn is_anchor(id: u32) -> bool {
    super::car_state(id).is_some_and(|s| s.block() == states::key(Block::MinecartAnchor))
}

/// `CartAssemblerBlockEntity.assemble`: the structure above the assembler (`MountedContraption`)
/// leaves the world and rides the cart, facing the assembler's way (`getHorizontalDirection`).
/// With a second assembler in it holding a cart, both carts are set on their assemblers'
/// centres and coupled (`tryToCoupleCarts` with no player: a contraption's coupling), and the
/// contraption spans them, facing from the first to the second.
fn assemble(lv: &mut ServerLevel<'_>, pos: [i32; 3], axis: Axis, backwards: bool, nc: &Cart) {
    use crate::glue::contraptions::{actors, set_exception};
    use create_engine::contraption::Refused;
    let taken = rider_of(lv, nc).is_some() || linked_rider(lv, nc.uuid).is_some();
    if taken || nc.occupied(&*lv.host) {
        return;
    }
    let axis_name = if axis == Axis::Z { "z" } else { "x" };
    let Some(anchor) = anchor_state(&*lv.host, axis_name) else {
        return;
    };
    let anchor_id = super::car_id(anchor);
    let gather = |lv_ref: &ServerLevel<'_>| {
        cart::gather(&config::rules(), pos, anchor_id, |p| {
            // The contraptions' search (storage blocks ride), the state in this module's
            // numbering.
            let mut f = found(lv_ref, p)?;
            f.state = super::car_id(crate::glue::contraptions::captured(
                &*lv_ref.host,
                lv_ref.block_state(p)?,
            ));
            if assembler(f.state).is_some() {
                // `movementAllowed`: another assembler moves only as a second anchor; whether
                // it holds a cart is tested below.
                f.movable = p != pos;
            }
            Some(f)
        })
    };
    let cells =
        |blocks: &Option<cart::Blocks>| cells_of(pos, blocks.as_deref().unwrap_or_default());
    let mut blocks = match gather_with_windmills(lv, gather, cells) {
        Ok(Some(blocks)) => blocks,
        Ok(None) => return,
        Err(r) => {
            set_exception(lv, pos, Some(&r));
            return;
        }
    };
    // `capture`: other assemblers become anchors, the first holding a cart gives the
    // connected one.
    let mut connected: Option<(Cart, [i32; 3])> = None;
    for (o, s) in blocks.iter_mut().filter(|(o, _)| *o != [0, 0, 0]) {
        let Some(info) = assembler(*s) else { continue };
        let p = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
        let carts = carts_near(lv, p, nc.uuid);
        let Some(second) = secondary_cart(p, pos, &carts) else {
            // `testSecondaryCartAssembler` failed: the assembler can't move.
            set_exception(lv, pos, Some(&Refused::Unmovable(p)));
            return;
        };
        if connected.is_none() {
            connected = Some((second.clone(), p));
        }
        let ns = info.rail == Some(create_engine::rail::Shape::NorthSouth);
        if let Some(a) = anchor_state(&*lv.host, if ns { "z" } else { "x" }) {
            *s = super::car_id(a);
        }
    }
    set_exception(lv, pos, None);
    let Some(air) = super::default_state(&*lv.host, "minecraft:air") else {
        return;
    };
    // A refused join or mount must not take any blocks or their contents out of the world.
    let Some(rider) = board_contraption(lv, nc) else {
        return;
    };
    let mut initial = cart::horizontal_direction(axis, backwards);
    // The carts' coupling and places, set once the blocks have left the world.
    let mut meeting = None;
    if let Some((other, p)) = &connected {
        let centre = |b: [i32; 3]| {
            [
                f64::from(b[0]) + 0.5,
                f64::from(b[1]),
                f64::from(b[2]) + 0.5,
            ]
        };
        let (here, there) = (centre(pos), centre(*p));
        let d = [0, 1, 2].map(|k| there[k] - here[k]);
        let distance = d.iter().map(|v| v * v).sum::<f64>().sqrt();
        if linked_rider(lv, other.uuid).is_some() {
            rider.remove(lv.host, RemovalReason::Discarded);
            return;
        }
        let Ok(edit) = prepare_coupling(lv, nc.uuid, other.uuid, distance, true) else {
            rider.remove(lv.host, RemovalReason::Discarded);
            return;
        };
        meeting = Some((edit, other.entity, other.uuid, here, there));
        initial = coupling::dir_from_y_rot(d[2].atan2(d[0]).to_degrees());
    }
    // `MountedStorageManager`: the storage blocks' items ride with the contraption.
    let mut storage: CarriedStorage = Vec::new();
    // A storage block whose items could not be taken stays standing with them, as a block that
    // refuses to go.
    let mut kept_standing = HashSet::new();
    for (o, _) in blocks.iter().filter(|(o, _)| *o != [0, 0, 0]) {
        let p = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
        match take_storage_at(lv, p) {
            Some(Ok(items)) => storage.push((*o, items)),
            Some(Err(())) => {
                kept_standing.insert(p);
            }
            None => {}
        }
    }
    // `Contraption.superglue`: the glue holding its blocks leaves the world with them, and its
    // contraption controls' settings with their blocks (turning their kinds off).
    let (mut extras, original_glue) = actors::carry_extras(lv, pos, &blocks, |p| p == pos);
    // What their block entities and the engine keep for its other blocks rides too.
    let key = held_key(nc.uuid);
    let taken_parts = actors::carry_held(lv, key, pos, &blocks, &kept_standing);
    // `removeBlocksFromWorld`: anchors stay. A block that refuses to go stays standing.
    let cells: Vec<([i32; 3], u32)> = blocks
        .iter()
        .filter(|(o, s)| *o != [0, 0, 0] && !is_anchor(*s))
        .map(|(o, s)| ([pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]], *s))
        .collect();
    let refused = super::remove_car_cells(lv, &cells, air, &kept_standing, "contraption assembly");
    // What the standing blocks gave up goes back to them, and the cart carries only what
    // left the world.
    crate::glue::contraptions::drop_refused_for(
        lv,
        key,
        pos,
        &refused,
        &taken_parts,
        &mut blocks,
        &mut extras,
    );
    actors::return_refused_stored(lv, pos, &refused, &mut storage);
    {
        use crate::glue::contraptions::{colliders::Owner, moving_seats};
        let seats = moving_seats::seats_among(
            &*lv.host,
            blocks.iter().map(|(o, s)| (*o, super::car_state(*s))),
        );
        let on = moving_seats::Boarding::Owner(Owner::Cart(nc.entity.id()));
        moving_seats::boarding(lv, on, pos, seats);
    }
    let held = actors::held_to_nbt(lv, key);
    if !refused.is_empty() && blocks.iter().all(|(o, s)| *o == [0, 0, 0] || is_anchor(*s)) {
        // Nothing left the world: its glue goes back and no contraption rides the cart.
        actors::return_original_glue(lv, &mut extras, original_glue);
        rider.remove(lv.host, RemovalReason::Discarded);
        return;
    }
    let glue = std::mem::take(&mut extras.glue);
    let link = meeting.map(|(edit, other, uuid, here, there)| {
        let link = edit.apply(lv.host);
        nc.entity.teleport_to(lv.host, here, None);
        other.teleport_to(lv.host, there, None);
        CARTS.with_borrow_mut(|c| {
            c.known.insert(
                uuid,
                Known {
                    dim: lv.dim,
                    entity: other,
                    rider: None,
                    pos: there,
                    prev: there,
                },
            );
        });
        link
    });
    let dim = lv.dim;
    let mode = CARTS.with_borrow(|c| {
        c.stations
            .get(&(dim, pos))
            .map(|s| s.mode)
            .unwrap_or_default()
    });
    let mut carried = actors::with_extras(
        actors::structure_actors(&*lv.host, &blocks, super::car_state),
        &extras,
    );
    carried.spare_ticks = create_engine::actors::SPARE_TICKS;
    crate::glue::advancements::assembled(lv, pos, &blocks);
    let m = Mounted::new(blocks, mode, initial);
    // A furnace cart's push is zeroed (`PushX`, `PushZ` saved as 0 and loaded back).
    if nc.kind == "minecraft:furnace_minecart"
        && let Some(minecart) = lv.host.minecart(nc.entity)
    {
        minecart.set_push(lv.host, [0.0; 3]);
    }
    // One still held from its last contraption goes on once this one's actors don't hold it.
    let stall = CARTS.with_borrow_mut(|c| {
        let left = c.left.remove(&nc.uuid);
        c.dirty |= left.is_some();
        left
    });
    let mut on = OnCart {
        cart: nc.uuid,
        m,
        link,
        storage,
        glue,
        held,
        carried,
        stall,
        cabins: None,
        change: 0,
        since: 0,
    };
    // What its bearings hold left the world with it: one change, in the log at once.
    let numbered: Vec<_> =
        on.m.blocks
            .iter()
            .filter_map(|(o, s)| Some((*o, crate::glue::contraptions::num(super::car_state(*s)?))))
            .collect();
    cabins::ride_on(lv, (key, 0), pos, Steadies::Everything, &numbered);
    on.cabins = cabins::to_nbt(lv, key);
    let taken = saved_payload(&*lv.host, &on);
    on.change = cart_log::changed(lv, on.cart, pos, Some(taken));
    if !save_rider(lv.host, rider, Arc::new(on.clone())) {
        // The blocks left the world around `pos`, so they return there, whatever the cart's
        // position has become (`put_back` takes the origin from the block `at` is in).
        let at = [
            f64::from(pos[0]) + 0.5,
            f64::from(pos[1]),
            f64::from(pos[2]) + 0.5,
        ];
        put_back(lv, rider, at, on);
        return;
    }
    CARTS.with_borrow_mut(|c| {
        if on.cabins.is_some() {
            c.with_cabins.insert(key, on.cart);
        }
        c.known.insert(
            nc.uuid,
            Known {
                dim,
                entity: nc.entity,
                rider: Some(rider),
                pos: nc.pos,
                prev: nc.pos,
            },
        );
    });
    // The carts' own level tick is over: the new contraption stands solid and is drawn from this
    // tick on, as the entity Create adds here is.
    if let Some(nc) = Cart::read(lv.host, nc.entity) {
        place_cart(lv, rider, &nc, &on);
        show_cart(lv, rider, &nc, &on);
    }
}

/// `CartAssemblerBlockEntity.disassemble`: the contraption, turned to the assembler's way, goes
/// back into the world (`disassembleCart`: a furnace cart's push set from its motion, `PushZ`
/// from x and `PushX` from z as Create writes them). A contraption on a coupling waits until
/// its other cart is on an assembler that disassembles too, keeps its turn, and its coupling
/// goes.
fn disassemble_at(lv: &mut ServerLevel<'_>, axis: Axis, backwards: bool, nc: &Cart) {
    let Some(rider) = rider_of(lv, nc) else {
        return;
    };
    let Some(on) = payload(lv.host, rider) else {
        return;
    };
    let mut on = (*on).clone();
    if let Some(other) = on.paired_cart() {
        let Some(other) = lv
            .level
            .entity_by_uuid(&*lv.host, EntityUuid(other))
            .and_then(|e| Cart::read(lv.host, e))
        else {
            return;
        };
        let b = other.pos.map(|v| v.floor() as i32);
        let Some(info) = assembler(lv.block(b)) else {
            return;
        };
        let rail = info.rail_type.unwrap_or(RailType::PoweredRail);
        if !cart::action(rail, info.powered, other.occupied(&*lv.host)).disassembles() {
            return;
        }
    } else {
        on.m.turn.yaw = mounted::y_rot(cart::horizontal_direction(axis, backwards));
    }
    put_back(lv, rider, nc.pos, on);
    if nc.kind == "minecraft:furnace_minecart"
        && let Some(minecart) = lv.host.minecart(nc.entity)
    {
        let v = nc.velocity;
        minecart.set_push(lv.host, [v[2], 0.0, v[0]]);
    }
}

/// `OrientedContraptionEntity.startRiding`: take an actual passenger slot before moving blocks
/// or spending a contraption item. The game owns the rider's lifetime across chunk reloads.
fn board_contraption(lv: &mut ServerLevel<'_>, cart: &Cart) -> Option<EntityRef> {
    let rider = lv.level.spawn_entity(
        lv.host,
        CONTRAPTION,
        cart.pos,
        &EntitySpawn::new(SpawnBody::General),
    )?;
    if rider.start_riding(lv.host, cart.entity, false).is_ok() {
        return Some(rider);
    }
    rider.remove(lv.host, RemovalReason::Discarded);
    None
}

struct ContraptionRider;

#[crate::platform::sunrise_part]
impl EntityPart for ContraptionRider {
    fn general_entity_tick(&self, event: &mut GeneralEntityTickEvent<'_>) {
        let Some(rider) = event.subject.with_view(|v| v.handle()) else {
            return;
        };
        rider_turn(event.subject.host(), rider);
    }
}

/// The turn of the contraption entity `rider`, on its cart or off it.
fn rider_turn(host: &mut dyn ServerHost, rider: EntityRef) {
    colliders::apply_to(host, rider);
    let Some(dimension) = rider
        .level(host)
        .and_then(|level| level.dimension().id(host).map(str::to_owned))
    else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let Some(keys) = keys() else {
        return;
    };
    if keys.drops.has(lv.host, Holder::Entity(rider.id())) == Ok(true) {
        return;
    }
    let Some(on) = payload(lv.host, rider) else {
        colliders::not_handed_over(lv.host, CONTRAPTION, rider);
        rider.remove(lv.host, RemovalReason::Discarded);
        return;
    };
    if drop_stale(lv.host, rider, &on) {
        return;
    }
    let vehicle = rider.vehicle(&*lv.host);
    if vehicle.is_none() && rider.is_passenger(&*lv.host) != Some(false) {
        // An off-level retained vehicle has no resident handle but is not a dismount.
        return;
    }
    let cart = vehicle.and_then(|entity| Cart::read(lv.host, entity));
    let Some(cart) = cart.filter(|cart| cart.uuid == on.cart) else {
        // `OrientedContraptionEntity.stopRiding` disassembles at the rider's own anchor.
        // Only this entity owns that payload, regardless of the cart's current passengers.
        if let Some(at) = rider.position(&*lv.host) {
            put_back(&mut lv, rider, at, (*on).clone());
        }
        return;
    };
    CARTS.with_borrow_mut(|c| {
        let k = c.known.entry(cart.uuid).or_insert(Known {
            dim: lv.dim,
            entity: cart.entity,
            rider: None,
            pos: cart.pos,
            prev: cart.pos,
        });
        if k.dim != lv.dim || k.entity != cart.entity {
            *k = Known {
                dim: lv.dim,
                entity: cart.entity,
                rider: None,
                pos: cart.pos,
                prev: cart.pos,
            };
        }
        k.rider = Some(rider);
    });
    if let Some(other_uuid) = on.paired_cart()
        && !CARTS.with_borrow(|c| c.known.get(&other_uuid).is_some_and(|k| k.dim == lv.dim))
        && let Some(other) = lv.level.entity_by_uuid(&*lv.host, EntityUuid(other_uuid))
        && let Some(pos) = other.position(&*lv.host)
    {
        CARTS.with_borrow_mut(|c| {
            c.known.insert(
                other_uuid,
                Known {
                    dim: lv.dim,
                    entity: other,
                    rider: None,
                    pos,
                    prev: pos,
                },
            )
        });
    }
}

/// Whether what `rider` has is older than the log, as after a crash the file it is from can be. It
/// goes then, and its cart too if that became an item since.
fn drop_stale(host: &mut dyn ServerHost, rider: EntityRef, on: &OnCart) -> bool {
    let Some(with_cart) = cart_log::is_stale(on.cart, on.change) else {
        return false;
    };
    CARTS.with_borrow_mut(|c| c.lives_on.insert(on.cart));
    let cart = rider.vehicle(&*host).filter(|_| with_cart);
    rider.stop_riding(host);
    rider.remove(host, RemovalReason::Discarded);
    if let Some(cart) = cart {
        cart.discard(host);
    }
    true
}

/// `AbstractContraptionEntity.disassemble`: each block where the contraption's turn (to the
/// nearest quarter) puts it, above the block the cart is in (`addBlocksToWorld`); a block whose
/// place is taken drops. Anchors are not placed (`customBlockPlacement`). Storage blocks take
/// back what they carried (dropped where none went back). Its actors stop first
/// (`Contraption.stop`).
fn put_back(lv: &mut ServerLevel<'_>, rider: EntityRef, at: [f64; 3], mut on: OnCart) {
    use crate::glue::contraptions::actors;
    reclaim_lent(lv, &mut on);
    if let Some(stall) = on.stall
        && let Some(cart) = lv.level.entity_by_uuid(&*lv.host, EntityUuid(on.cart))
        && cart.is_alive(&*lv.host) == Some(true)
    {
        CARTS.with_borrow_mut(|c| {
            c.left.insert(on.cart, stall);
            c.dirty = true;
        });
    }
    let origin = [
        at[0].floor() as i32,
        (at[1] + 0.5).floor() as i32,
        at[2].floor() as i32,
    ];
    let (initial, yaw) = (mounted::y_rot(on.m.initial), on.m.turn.yaw);
    let (quarter, blocks) = mounted::placed_back(&on.m.blocks, initial, yaw);
    let key = held_key(on.cart);
    let world_pos = |o: [i32; 3]| create_engine::pos::saturating_add(origin, o);
    let place = |o| world_pos(create_engine::contraption::rotate(o, quarter, Axis::Y));
    cabins::from_nbt(lv, key, on.cabins.as_ref());
    cabins::land_later(lv.dim, key, quarter, place);
    let planned: HashSet<_> = blocks
        .iter()
        .filter(|(_, state)| !is_anchor(*state))
        .map(|(o, _)| world_pos(*o))
        .collect();
    actors::expect_cart_held(lv, key, on.held.as_ref(), place, |p| planned.contains(&p));
    // `Contraption.stop`: its actors stop before what it held goes back, their cracks gone and
    // deployers letting go of what they broke (the deployers' state is the staged held data).
    let mut carried = on.carried;
    carried.glue = on.glue;
    actors::lend_storage(lv.dim, key, on.storage);
    actors::stop_with(lv, key, &mut on.m.blocks, &mut carried);
    let storage = actors::lent_back(lv.dim, key);
    let blocks: Vec<_> = mounted::placed_back(&on.m.blocks, initial, yaw)
        .1
        .into_iter()
        .filter(|(_, state)| !is_anchor(*state))
        .filter_map(|(o, state)| {
            Some((
                world_pos(o),
                turned_state(&*lv.host, super::car_state(state)?, quarter, Axis::Y),
            ))
        })
        .collect();
    // `addBlocksToWorld` (`Contraption.java:1104-1206`), as every contraption puts its blocks
    // back: sturdy blocks fitted first, then brittle ones; what is in the way breaks, and a block
    // that can't land drops (delivered with the cart's other drops).
    let numbered: Vec<([i32; 3], u32)> = blocks
        .iter()
        .map(|&(p, s)| (p, crate::glue::contraptions::num(s)))
        .collect();
    let (written, dropped) =
        crate::glue::contraptions::put_back_blocks_keeping_drops(lv, &numbered);
    let mut drops = Vec::new();
    let mut placed = HashMap::new();
    for (p, state) in blocks {
        if written.contains(&p) {
            placed.insert(p, state);
        }
    }
    for (p, state) in dropped {
        if let Some(state) = crate::glue::contraptions::unnum(state) {
            let items = lv.dropped_items(p, state);
            drops.extend(items.into_iter().map(|stack| (p, stack)));
        }
    }
    // A block that landed can stand as another by now (a shaft at a steam engine), or have been
    // broken by the next one, which dropped it: only what it held is left to drop here.
    placed.retain(|&p, expected| {
        lv.block_state(p)
            .is_some_and(|s| s.block() == expected.block())
    });
    drops.extend(actors::release_cart_held(lv, key, place, |p| {
        placed.contains_key(&p)
    }));
    for (o, stored) in storage {
        let (p, slots) = (place(o), stored.slots);
        if placed.contains_key(&p) {
            drops.extend(
                restore_storage(lv, p, slots)
                    .into_iter()
                    .map(|stack| (p, stack)),
            );
        } else {
            drops.extend(slots.into_iter().flatten().map(|stack| (p, stack)));
        }
    }
    actors::release_extras(lv, &mut carried, place, |p| placed.contains_key(&p));
    if let Some((_, owner)) = crate::glue::contraptions::colliders::owner_of(rider.id()) {
        crate::glue::contraptions::moving_seats::landed(lv, owner, place);
    }
    cart_log::changed(lv, on.cart, origin, None);
    let drops: Vec<_> = drops
        .into_iter()
        .filter_map(|(pos, stack)| {
            Some(PendingDrop {
                pos,
                stack: stack.to_nbt(&*lv.host)?,
            })
        })
        .collect();
    if !drops.is_empty() {
        // A detached carrier keeps only its pending drops, never a second saved structure.
        // That is committed before it leaves the cart: a payload left on it would put the
        // blocks back a second time.
        let holder = Holder::Entity(rider.id());
        let kept = keys().is_some_and(|keys| {
            let rows = drops.clone();
            let result = lv.host.transaction(|host, _| {
                keys.drops.set(host, holder, rows)?;
                keys.payload.remove(host, holder)?;
                keys.motion.remove(host, holder)?;
                Ok::<_, crate::platform::AttachmentError>(())
            });
            if let Err(e) = &result {
                crate::create_log!("[create] saving refused cart drops: {e:?}");
            }
            result.is_ok()
        });
        if kept {
            rider.stop_riding(lv.host);
            return;
        }
        // Refused: the items drop now, and the rider goes with its payload.
        let lost = spawn_drops(lv, &drops);
        if !lost.is_empty() {
            crate::create_log!(
                "[create] {} refused cart drops could not be spawned",
                lost.len()
            );
        }
    }
    rider.stop_riding(lv.host);
    rider.remove(lv.host, RemovalReason::Discarded);
}

/// Deliver from the level tick, outside the general entity tick's journal. A handle
/// returned inside that journal does not confirm that the item survived its join hook.
fn deliver_drops(lv: &mut ServerLevel<'_>) {
    let Some(keys) = keys() else {
        return;
    };
    let Ok(query) = lv.host.query(&keys.drops) else {
        return;
    };
    let mut rows = Vec::new();
    let mut iter = query.iter();
    while let Ok(Some(row)) = iter.try_next() {
        if let AttachmentHolder::Entity(rider) = row.holder
            && let Ok(scope) = lv.host.attachment_read_scope()
            && let Ok(drops) = row.with_value(scope, Vec::clone)
        {
            rows.push((rider, drops));
        }
    }
    for (rider, drops) in rows {
        if rider.level(&*lv.host) != Some(lv.level) {
            continue;
        }
        let refused = spawn_drops(lv, &drops);
        // What spawned is committed out of the saved drops before anything else, so that no
        // later pass spawns it again, whether the rider's removal is refused or this write is.
        if refused.len() != drops.len()
            && let Err(e) = keys
                .drops
                .set(lv.host, Holder::Entity(rider.id()), refused.clone())
        {
            crate::create_log!("[create] saving remaining cart drops: {e:?}");
            // The stacks that spawned would spawn again: the rest is lost rather than doubled.
            rider.remove(lv.host, RemovalReason::Discarded);
            continue;
        }
        if refused.is_empty() {
            rider.remove(lv.host, RemovalReason::Discarded);
        }
    }
}

/// Spawn `drops` as items in the level; the stacks that did not join it.
fn spawn_drops(lv: &mut ServerLevel<'_>, drops: &[PendingDrop]) -> Vec<PendingDrop> {
    unjoined_drops(drops, |drop| {
        let [x, y, z] = drop.pos.map(|v| f64::from(v) + 0.5);
        let Some(stack) = ItemStack::from_nbt(&*lv.host, &drop.stack) else {
            return true; // Invalid saved item, nothing to deliver.
        };
        matches!(
            lv.level.spawn_item(lv.host, x, y, z, stack, 10),
            Ok(Some(_))
        )
    })
}

/// Keep only stacks that did not actually join the level, in their saved order.
fn unjoined_drops(
    drops: &[PendingDrop],
    mut joined: impl FnMut(&PendingDrop) -> bool,
) -> Vec<PendingDrop> {
    drops.iter().filter(|drop| !joined(drop)).cloned().collect()
}

// ---------------------------------------------------------------------------------------------
// Contraptions on carts, their items and couplings

/// `MountedStorageManager.write`: each storage block's offset and slots.
fn storage_to_nbt(on: &OnCart, item_name: impl Fn(ItemKey) -> Option<String>) -> Compound {
    let mut c = Compound::new();
    let storage: Vec<Tag> = on
        .storage
        .iter()
        .map(|(o, slots)| {
            let items = slots
                .iter()
                .enumerate()
                .filter_map(|(i, s)| {
                    let s = s.as_ref()?;
                    let mut c = crate::glue::items::stack_nbt(s, &item_name(s.item())?);
                    c.insert("Slot".into(), Tag::Int(i as i32));
                    Some(Tag::Compound(c))
                })
                .collect();
            let mut c = Compound::from([
                ("Pos".into(), Tag::IntArray(o.to_vec())),
                ("Size".into(), Tag::Int(slots.len() as i32)),
                ("Items".into(), Tag::List(items)),
            ]);
            if slots.internal {
                c.insert("Internal".into(), Tag::Byte(1));
            }
            Tag::Compound(c)
        })
        .collect();
    if !storage.is_empty() {
        c.insert(cart_log::STORAGE.into(), Tag::List(storage));
    }
    c
}

/// The saved rider's structure (`Contraption.writeNBT`) and its cart and optional link.
/// Motion has its own small codec; packed item data is read separately and unchanged.
fn encode_payload(
    on: &OnCart,
    state_name: impl Fn(u32) -> Option<String>,
    item_name: impl Fn(ItemKey) -> Option<String>,
) -> Compound {
    let m = &on.m;
    let mut c = storage_to_nbt(on, item_name);
    let blocks = m
        .blocks
        .iter()
        .filter_map(|(o, s)| {
            let text = state_name(*s)?;
            Some(Tag::Compound(Compound::from([
                ("Pos".into(), Tag::IntArray(o.to_vec())),
                ("State".into(), Tag::String(text.as_str().into())),
            ])))
        })
        .collect();
    c.insert("Blocks".into(), Tag::List(blocks));
    c.insert("RotationMode".into(), Tag::String(m.mode.name().into()));
    c.insert(
        "InitialOrientation".into(),
        Tag::String(
            super::super::kinetics::dir_name(m.initial)
                .to_uppercase()
                .as_str()
                .into(),
        ),
    );
    if let Some(held) = &on.held {
        c.insert(cart_log::HELD.into(), held.clone());
    }
    if let Some(cabins) = &on.cabins {
        c.insert(CABINS.into(), cabins.clone());
    }
    let glue: Vec<Tag> = on
        .glue
        .iter()
        .map(|g| Tag::IntArray([g.min, g.max].concat()))
        .collect();
    if !glue.is_empty() {
        c.insert("Glue".into(), Tag::List(glue));
    }
    // Its contraption controls and the kinds they turned off (its glue is `Glue` above).
    crate::glue::contraptions::actors::extras_to_nbt(&mut c, &on.carried);
    if on.change != 0 {
        c.insert(cart_log::CHANGE.into(), Tag::Long(on.change));
    }
    if on.since != 0 {
        c.insert(cart_log::SINCE.into(), Tag::Long(on.since));
    }
    if let Some(stall) = on.stall {
        c.insert("StallData".into(), Tag::Compound(stall_to_nbt(stall)));
    }
    c.insert("Placed".into(), Tag::IntArray(vec![i32::from(m.placed)]));
    c.insert("Cart".into(), Tag::IntArray(uuid_ints(on.cart)));
    if let Some(link) = on.link {
        c.insert("Main".into(), Tag::IntArray(uuid_ints(link.main)));
        c.insert("Connected".into(), Tag::IntArray(uuid_ints(link.connected)));
        c.insert(
            "Length".into(),
            Tag::Double(f64::from(link.length).to_bits()),
        );
    }
    c
}

fn text(t: Option<&Tag>) -> Option<String> {
    match t {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

fn ints(t: Option<&Tag>) -> Vec<i32> {
    match t {
        Some(Tag::IntArray(v)) => v.clone(),
        _ => Vec::new(),
    }
}

fn double(t: Option<&Tag>) -> Option<f64> {
    match t {
        Some(Tag::Double(b)) => Some(f64::from_bits(*b)),
        _ => None,
    }
}

fn get<'a>(c: &'a Compound, key: &str) -> Option<&'a Tag> {
    c.get(&key.into())
}

/// A contraption back from its NBT, in level `dim`; None without blocks.
fn contraption_of(
    host: &dyn Host,
    c: &Compound,
    state_id: impl Fn(&str) -> Option<u32>,
) -> Option<OnCart> {
    let Some(Tag::List(list)) = get(c, "Blocks") else {
        return None;
    };
    let blocks: Vec<([i32; 3], u32)> = list
        .iter()
        .filter_map(|t| {
            let Tag::Compound(b) = t else { return None };
            let p = ints(get(b, "Pos"));
            let s = state_id(&text(get(b, "State"))?)?;
            Some(([*p.first()?, *p.get(1)?, *p.get(2)?], s))
        })
        .collect();
    if blocks.is_empty() {
        return None;
    }
    let mode = Mode::read(&text(get(c, "RotationMode")).unwrap_or_default());
    let initial = text(get(c, "InitialOrientation"))
        .and_then(|v| {
            [Dir::North, Dir::South, Dir::West, Dir::East]
                .into_iter()
                .find(|d| super::super::kinetics::dir_name(*d).eq_ignore_ascii_case(&v))
        })
        .unwrap_or(Dir::South);
    let mut m = Mounted::new(blocks, mode, initial);
    if let Some(yaw) = double(get(c, YAW)) {
        m.turn = mounted::Orientation::at(crate::glue::finite_f32(yaw as f32));
    }
    m.placed = ints(get(c, "Placed")).first() == Some(&1);
    let storage = match get(c, cart_log::STORAGE) {
        Some(Tag::List(list)) => list
            .iter()
            .filter_map(|t| {
                let Tag::Compound(b) = t else { return None };
                let p = ints(get(b, "Pos"));
                let size = match get(b, "Size") {
                    Some(Tag::Int(n)) => (*n).clamp(0, 256) as usize,
                    _ => 27,
                };
                let mut slots = vec![None; size];
                if let Some(Tag::List(items)) = get(b, "Items") {
                    for item in items {
                        let Tag::Compound(i) = item else { continue };
                        let Some(Tag::Int(k)) = get(i, "Slot") else {
                            continue;
                        };
                        if let Some(slot) = usize::try_from(*k).ok().and_then(|k| slots.get_mut(k))
                        {
                            *slot = ItemStack::from_nbt(host, i);
                        }
                    }
                }
                let internal = matches!(get(b, "Internal"), Some(Tag::Byte(1)));
                Some((
                    [*p.first()?, *p.get(1)?, *p.get(2)?],
                    Stored {
                        slots,
                        internal,
                        ..Stored::default()
                    },
                ))
            })
            .collect(),
        _ => Vec::new(),
    };
    let glue = match get(c, "Glue") {
        Some(Tag::List(list)) => list
            .iter()
            .filter_map(|t| match t {
                Tag::IntArray(v) if v.len() == 6 => {
                    Some(Glue::span([v[0], v[1], v[2]], [v[3], v[4], v[5]]))
                }
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut extras = crate::glue::contraptions::actors::extras_from_nbt(host, c);
    extras.glue.clear();
    let mut carried = crate::glue::contraptions::actors::with_extras(
        crate::glue::contraptions::actors::structure_actors(host, &m.blocks, super::car_state),
        &extras,
    );
    carried.spare_ticks = create_engine::actors::SPARE_TICKS;
    Some(OnCart {
        cart: 0,
        m,
        link: None,
        storage,
        glue,
        held: get(c, cart_log::HELD).cloned(),
        carried,
        stall: None,
        cabins: get(c, CABINS).cloned(),
        change: match get(c, cart_log::CHANGE) {
            Some(Tag::Long(id)) => *id,
            _ => 0,
        },
        since: match get(c, cart_log::SINCE) {
            Some(Tag::Long(id)) => *id,
            _ => 0,
        },
    })
}

/// `StallData.serialize`.
fn stall_to_nbt(stall: Stall) -> Compound {
    let motion = stall.motion.map(|v| Tag::Double(v.to_bits())).to_vec();
    let mut c = Compound::from([("Motion".into(), Tag::List(motion))]);
    if let Some([yaw, pitch]) = stall.turn {
        c.insert("Yaw".into(), Tag::Float(yaw.to_bits()));
        c.insert("Pitch".into(), Tag::Float(pitch.to_bits()));
    }
    c
}

/// `StallData.read`.
fn stall_from_nbt(c: &Compound) -> Option<Stall> {
    let Some(Tag::List(v)) = get(c, "Motion") else {
        return None;
    };
    let [x, y, z] = v.as_slice() else {
        return None;
    };
    let angle = |key: &str| match get(c, key) {
        Some(Tag::Float(bits)) => Some(f32::from_bits(*bits)).filter(|v| v.is_finite()),
        _ => None,
    };
    Some(Stall {
        motion: [x, y, z].map(|t| double(Some(t)).filter(|v| v.is_finite()).unwrap_or(0.0)),
        turn: angle("Yaw").zip(angle("Pitch")).map(|(y, p)| [y, p]),
    })
}

fn decode_payload(
    host: &dyn Host,
    tag: &Compound,
    state_id: impl Fn(&str) -> Option<u32>,
) -> Option<OnCart> {
    let mut on = contraption_of(host, tag, state_id)?;
    on.cart = uuid_of(&ints(get(tag, "Cart")))?;
    if let Some(Tag::Compound(d)) = get(tag, "StallData") {
        on.stall = stall_from_nbt(d);
    }
    if ["Main", "Connected", "Length"]
        .iter()
        .any(|key| get(tag, key).is_some())
    {
        on.link = Some(read_link(tag, Some(on.cart))?);
    }
    Some(on)
}

fn read_link(tag: &Compound, rider_cart: Option<u128>) -> Option<coupling::Link> {
    let main = uuid_of(&ints(get(tag, "Main")))?;
    let connected = uuid_of(&ints(get(tag, "Connected")))?;
    let length = double(get(tag, "Length"))? as f32;
    if main == connected || !length.is_finite() || length <= 0.0 {
        return None;
    }
    if rider_cart.is_some_and(|cart| cart != main && cart != connected)
        || rider_cart.is_none() && old_contraption_link(tag)
    {
        return None;
    }
    Some(coupling::Link {
        main,
        connected,
        length,
        contraption: rider_cart.is_some()
            || matches!(get(tag, CONTRAPTION_COUPLING), Some(Tag::Byte(1))),
    })
}

/// `minecraft:custom_data` of a contraption item: `MINECRAFT_CONTRAPTION_DATA`.
fn item_contraption(stack: &ItemStack) -> Option<Compound> {
    let components = stack.components()?;
    let custom = components.as_nbt().get(&"minecraft:custom_data".into())?;
    match custom {
        Tag::Compound(c) => nested::out_of_item(c.get(&mounted::DATA_KEY.into())?),
        _ => None,
    }
}

/// Create for Java's structure in `stack`: in its component or, before the game had those, its tag,
/// and whether it is that older one.
fn javas_contraption(stack: &ItemStack) -> Option<(&Tag, bool)> {
    let components = stack.components()?.as_nbt();
    if let Some(new) = components.get(&mounted::DATA_KEY.into()) {
        return Some((new, false));
    }
    let Tag::Compound(custom) = components.get(&"minecraft:custom_data".into())? else {
        return None;
    };
    Some((custom.get(&"Contraption".into())?, true))
}

/// Tells `player` why the cart of `stack` isn't put down, if that is for its structure.
fn tell_of_javas(host: &mut dyn ServerHost, player: PlayerRef, stack: &ItemStack) {
    if item_contraption(stack).is_none() && javas_contraption(stack).is_some() {
        let line = Text::translate(crate::glue::lang::CART_OF_JAVA, Vec::new());
        super::action_bar(host, player, line);
    }
}

/// `MinecartContraptionItem.useOn`: on a rail, a cart of the item's kind with its contraption,
/// facing the player's way; elsewhere nothing (`FAIL`).
struct ContraptionItem;

#[crate::platform::sunrise_part]
impl ItemPart for ContraptionItem {
    /// `canFitInsideContainerItems`: `minecartContraptionInContainers`.
    fn can_fit_inside_container_items(
        &self,
        _: &dyn LoopContext,
        event: &mut CanFitInsideContainerItemsEvent<'_>,
    ) {
        event.fits = config::told().minecart_contraption_in_containers;
    }

    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        let player = crate::glue::player_of(&*host, event.player)?;
        let dimension = player
            .level(&*host)?
            .dimension()
            .id(&*host)
            .map(str::to_owned)?;
        let mut lv = ServerLevel::new(host, &dimension)?;
        cart::item_cart(&event.stack.item().name(&*lv.host))?;
        let Some((shape, ..)) = rail_at(&lv, event.pos) else {
            return Some(InteractionResult::Fail);
        };
        let yaw = player.entity().rotation(&*lv.host).map_or(0.0, |r| r[0]);
        let facing = create_engine::place::horizontal_direction(yaw);
        let at = mounted::placed_cart(event.pos, Some(shape));
        let Some(placed) = place_item_cart(&mut lv, event.stack, at, facing) else {
            tell_of_javas(lv.host, player, event.stack);
            return Some(InteractionResult::Fail);
        };
        if !crate::glue::items::use_one(lv.host, player, event.hand) {
            placed.undo(lv.host);
            return Some(InteractionResult::Fail);
        }
        if placed.missing > 0 {
            let missing = Text::literal(placed.missing.to_string());
            let line = Text::translate(crate::glue::lang::MISSING_OF_JAVA, vec![missing]);
            super::action_bar(lv.host, player, line);
        }
        placed.follow(&mut lv);
        Some(InteractionResult::SuccessServer)
    }

    fn dispense_item(
        &self,
        host: &mut dyn ServerHost,
        event: &mut DispenseItemEvent<'_>,
    ) -> Option<Dispensed> {
        let mut lv = ServerLevel::new(host, event.dimension)?;
        dispense(&mut lv, event.pos, event.facing, event.stack)
    }
}

/// `MinecartContraptionItem.DISPENSER_BEHAVIOR`: the cart of `stack` on the rail before the
/// dispenser, or on the one below that; dropped as any item elsewhere.
fn dispense(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    facing: Direction,
    stack: &ItemStack,
) -> Option<Dispensed> {
    /// `LevelEvent.SOUND_DISPENSER_DISPENSE`.
    const DISPENSED: i32 = 1000;
    let toward = Dir::ALL[facing as usize];
    let front = create_engine::pos::saturating_add(pos, toward.offset());
    let below = [front[0], front[1].saturating_sub(1), front[2]];
    let shape = |p| rail_at(lv, p).map(|(shape, ..)| shape);
    let on_front = shape(front);
    let rail = on_front.or_else(|| {
        crate::glue::is_air(&lv.block_name(front)?)
            .then(|| shape(below))
            .flatten()
    });
    let at = rail.map(|rail| mounted::dispensed_cart(pos, toward, rail, on_front.is_some()));
    // `Direction.toYRot` of up and down is east's.
    let heading = if toward.axis() == Axis::Y {
        Dir::East
    } else {
        toward
    };
    if let Some(placed) = at.and_then(|at| place_item_cart(lv, stack, at, heading)) {
        placed.follow(lv);
        let mut left = stack.clone();
        let left = (stack.count() > 1 && left.set_count(stack.count() - 1).is_ok()).then_some(left);
        return Some((left, DISPENSED));
    }
    let left = lv
        .level
        .dispense_default(lv.host, pos, facing, stack.clone())
        .ok()?;
    Some((left, DISPENSED))
}

/// A cart an item put down, with the contraption the item held, if any.
struct PlacedCart {
    cart: Cart,
    rider: Option<EntityRef>,
    /// What a structure of Create for Java held that has no place here.
    left: Vec<ItemStack>,
    /// How many of its blocks this game doesn't have.
    missing: usize,
}

impl PlacedCart {
    fn undo(self, host: &mut dyn ServerHost) {
        if let Some(rider) = self.rider {
            rider.remove(host, RemovalReason::Discarded);
        }
        self.cart.entity.discard(host);
    }

    /// The cart goes on, its item used.
    fn follow(self, lv: &mut ServerLevel<'_>) {
        let dim = lv.dim;
        if !self.left.is_empty() {
            log::warn!(
                "create: {} stacks of a structure of Create for Java have no place here: they are \
                 dropped at {:?}",
                self.left.len(),
                self.cart.pos
            );
        }
        for stack in self.left {
            lv.drop_stack(self.cart.pos, [0.0; 3], stack, 10);
        }
        let Some(rider) = self.rider else {
            return;
        };
        CARTS.with_borrow_mut(|c| {
            c.known.insert(
                self.cart.uuid,
                Known {
                    dim,
                    entity: self.cart.entity,
                    rider: Some(rider),
                    pos: self.cart.pos,
                    prev: self.cart.pos,
                },
            )
        });
    }
}

thread_local! {
    /// Why a structure of Create for Java was last left in its item.
    static REFUSED: RefCell<String> = const { RefCell::new(String::new()) };
}

/// `MinecartContraptionItem.addContraptionToMinecart` with the cart it goes on: the cart of
/// `stack` at `at`, its contraption facing `facing` (`createAtYaw`). None leaves nothing behind.
fn place_item_cart(
    lv: &mut ServerLevel<'_>,
    stack: &ItemStack,
    at: [f64; 3],
    facing: Dir,
) -> Option<PlacedCart> {
    let kind = cart::item_cart(&stack.item().name(&*lv.host))?;
    let (mut left, mut missing) = (Vec::new(), 0);
    let on = match item_contraption(stack) {
        Some(c) => Some(contraption_of(&*lv.host, &c, |name| {
            super::car_of_text(&*lv.host, name)
        })?),
        None if let Some((java, old)) = javas_contraption(stack) => {
            let read = from_java(&*lv.host, java, old);
            let read = read.and_then(|read| {
                let on = contraption_of(&*lv.host, &read.saved, |name| {
                    super::car_of_text(&*lv.host, name)
                });
                left = read.left;
                missing = read.missing;
                on.ok_or_else(|| "it has no blocks".to_owned())
            });
            match read {
                Ok(on) => Some(on),
                Err(why) => {
                    // A deployer tries again and again.
                    if REFUSED.replace(why.clone()) != why {
                        log::warn!(
                            "create: a minecart's structure of Create for Java stays in its item: {why}"
                        );
                    }
                    return None;
                }
            }
        }
        None => None,
    };
    let yaw = mounted::y_rot(facing);
    let mut nbt = Compound::new();
    nbt.insert(
        "Rotation".into(),
        Tag::List(vec![Tag::Float(yaw.to_bits()), Tag::Float(0f32.to_bits())]),
    );
    let entity = lv.level.summon(&mut *lv.host, kind, at, nbt).ok()??;
    if let Ok(Some(name)) = stack.custom_name(&*lv.host) {
        let _ = entity.set_custom_name(lv.host, Some(name));
    }
    let Some(cart) = Cart::read(lv.host, entity) else {
        entity.discard(lv.host);
        return None;
    };
    let mut placed = PlacedCart {
        cart,
        rider: None,
        left,
        missing,
    };
    if let Some(mut on) = on {
        placed.rider = board_contraption(lv, &placed.cart);
        let m = on.m;
        on.m = Mounted::placed_at(m.blocks, m.mode, m.initial, yaw);
        on.cart = placed.cart.uuid;
        let new = crate::glue::contraptions::kept::new_id();
        let item = std::mem::replace(&mut on.change, new);
        let on = Arc::new(on);
        let kept = placed
            .rider
            .is_some_and(|rider| save_rider(lv.host, rider, on.clone()));
        if !kept {
            placed.undo(lv.host);
            return None;
        }
        cart_log::set_down(item, on.cart, on.change, saved_payload(&*lv.host, &on));
    }
    Some(placed)
}

fn saved_payload(host: &dyn Host, on: &OnCart) -> Compound {
    encode_payload(
        on,
        |id| super::car_text(host, id),
        |item| Some(item.name(host)),
    )
}

/// [`saved_payload`] with how it is turned.
fn turned_payload(host: &dyn Host, on: &OnCart) -> Compound {
    let mut c = saved_payload(host, on);
    let yaw = f64::from(on.m.turn.yaw);
    c.insert(YAW.into(), Tag::Double(yaw.to_bits()));
    c
}

/// `MinecartContraptionItem.create`: `item` holding the structure `on`, named as its cart is.
fn packed(host: &dyn Host, item: &str, on: &OnCart, name: Option<Text>) -> Option<ItemStack> {
    let mut data = saved_payload(host, on);
    data.remove(&"Cart".into());
    data.remove(&"StallData".into());
    data.remove(&cart_log::SINCE.into());
    // Picked up, its bearings let go of what they held (`stopRiding` as the entity is discarded).
    data.remove(&CABINS.into());
    let mut stack = item_stack(host, item, 1)?;
    let data = nested::in_item(data, "a minecart's structure");
    let entry = (mounted::DATA_KEY, Some(data));
    crate::glue::items::set_custom(&mut stack, &[entry]);
    stack.set_custom_name(host, name.as_ref()).ok()?;
    Some(stack)
}

/// `ContraptionPickupLimiting.isTooLargeForPickup`: whether a client would refuse to read `stack`.
fn too_large(host: &dyn Host, stack: &ItemStack) -> bool {
    stack
        .to_nbt(host)
        .and_then(|nbt| Tag::Compound(nbt).to_network_bytes().ok())
        .is_none_or(|bytes| {
            Tag::from_network_bytes(&bytes, Some(mounted::PICKUP_NBT_LIMIT)).is_err()
        })
}

/// The structure leaves `rider` as `give` hands over its item: both, or neither.
fn hand_over(
    host: &mut dyn ServerHost,
    rider: EntityRef,
    give: impl FnOnce(&mut dyn ServerHost) -> bool,
) -> bool {
    let Some(keys) = keys() else {
        return false;
    };
    let holder = Holder::Entity(rider.id());
    let result = host.transaction(|host, _| {
        let payload = keys.payload.remove(host, holder).map_err(|_| ())?;
        keys.motion.remove(host, holder).map_err(|_| ())?;
        // Last: a stack thrown at the player can't be taken back.
        (payload.is_some() && give(host)).then_some(()).ok_or(())
    });
    result.is_ok()
}

/// `wrenchCanBeUsedToPickUpMinecartContraptions`: an uncoupled cart and its contraption become
/// its item. None when nothing was picked up, and the click goes on.
fn pick_up(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    nc: &Cart,
) -> Option<InteractionResult> {
    match take_up(lv, nc, |host, stack| {
        crate::glue::items::place_back(host, player, stack).is_none()
    }) {
        Ok(blocks) => {
            if mounted::pickup_awards(blocks) {
                crate::glue::advancements::award(lv.host, player, "cart_pickup");
            }
            Some(InteractionResult::SuccessServer)
        }
        Err(message) => {
            if let Some(key) = message {
                let mut red = crate::platform::text::TextStyle::default();
                red.color = Some("red".into());
                let line = Text::translate(key, Vec::new()).with_style(red);
                super::action_bar(lv.host, player, line);
            }
            None
        }
    }
}

/// The contraption of `nc` as an item to `give`, its cart and rider gone, and how many blocks it
/// has; or the message it is refused with, if any, the cart left as it was.
fn take_up(
    lv: &mut ServerLevel<'_>,
    nc: &Cart,
    give: impl FnOnce(&mut dyn ServerHost, ItemStack) -> bool,
) -> Result<usize, Option<&'static str>> {
    use crate::glue::contraptions::{actors, kept, moving_seats};
    let item = cart::contraption_item(&nc.kind).ok_or(None)?;
    if nc.entity.is_alive(&*lv.host) != Some(true) || actors::on_minecart() {
        return Err(None);
    }
    let rider = rider_of(lv, nc).ok_or(None)?;
    let before = payload(lv.host, rider)
        .filter(|on| on.cart == nc.uuid && on.link.is_none())
        .ok_or(None)?;
    if before.m.blocks.iter().any(|(_, state)| {
        super::car_text(&*lv.host, *state).is_some_and(|s| {
            create_engine::movement_checks::no_pickup(states::split(&s).0, &config::rules())
        })
    }) {
        return Err(Some(mounted::ILLEGAL_PICKUP));
    }
    let mut on = (*before).clone();
    reclaim_lent(lv, &mut on);
    let key = held_key(on.cart);
    actors::lend_storage(lv.dim, key, on.storage);
    actors::storage_from_nbt(lv, key, on.held.as_ref());
    actors::stop_with(lv, key, &mut on.m.blocks, &mut on.carried);
    // Its interfaces let go (`PortableStorageInterfaceMovement.reset`).
    let interface = |a: &&mut Actor| matches!(a.kind, Kind::Interface { .. });
    for a in on.carried.actors.iter_mut().filter(interface) {
        a.cancel(&mut Vec::new());
    }
    on.storage = actors::lent_back(lv.dim, key);
    on.held = actors::held_to_nbt(lv, key);
    if !save_rider(lv.host, rider, Arc::new(on.clone())) {
        return Err(None);
    }
    on.change = kept::new_id();
    let name = nc.entity.custom_name(&*lv.host).ok().flatten();
    let stack = packed(&*lv.host, item, &on, name).ok_or(None)?;
    if too_large(&*lv.host, &stack) {
        return Err(Some(mounted::TOO_BIG));
    }
    if !hand_over(lv.host, rider, |host| give(host, stack)) {
        return Err(None);
    }
    CARTS.with_borrow_mut(|c| {
        c.known.remove(&nc.uuid);
    });
    let pos = nc.pos.map(|v| v.floor() as i32);
    // Its cabins come down here, so the log has none of them with the item.
    let cabins = on.cabins.take();
    let carried = saved_payload(&*lv.host, &on);
    cart_log::picked_up(lv.dim, nc.uuid, pos, on.change, carried);
    moving_seats::gone(lv, colliders::Owner::Cart(nc.entity.id()));
    cabins::from_nbt(lv, key, cabins.as_ref());
    cabins::picked_up(lv, key, mounted::pose(nc.pos, on.m.initial, &on.m.turn));
    rider.stop_riding(lv.host);
    rider.remove(lv.host, RemovalReason::Discarded);
    nc.entity.discard(lv.host);
    Ok(on.m.blocks.len())
}

/// Whether `rider` is a contraption between two places, in none of them, on a `cart` that still
/// exists: one that is gone (`MissingHolder`) isn't saved, and its contraption would go with it.
fn on_its_way(host: &mut dyn ServerHost, kind: &str, rider: u32, cart: u32) -> bool {
    kind == CONTRAPTION
        && host.entity(rider).is_none()
        && keys().is_some_and(|keys| keys.payload.has(host, Holder::Entity(cart)).is_ok())
}

/// The hand and the wrench or coupling a click on `cart` is made with. `Minecart.interact` passes
/// on a cart that carries something, so there the click is the off hand's when the main hand is
/// empty or holds what does nothing in the air (a block, a cart to place, a stick, a sword); the
/// client doesn't send that one, unless it sneaks.
fn clicked_with(
    host: &mut dyn ServerHost,
    player: crate::platform::PlayerRef,
    (kind, cart): (&str, EntityRef),
    hand: Hand,
    stack: Option<&ItemStack>,
) -> Option<(Hand, String)> {
    let tool = |host: &dyn Host, stack: &ItemStack| {
        let item = stack.item().name(host);
        (item == COUPLING_ITEM || crate::glue::items::is_wrench_id(&item)).then_some(item)
    };
    if let Some(item) = stack.and_then(|stack| tool(host, stack)) {
        return Some((hand, item));
    }
    let idle = stack.is_none_or(|stack| {
        let item = stack.item();
        let name = item.name(host);
        let block = host.item_block(item).is_some();
        let at_once = || crate::platform::ItemResource::of(stack).use_duration(host) == Some(0);
        cart::item_cart(&name).is_some()
            || cart::used_in_the_air(&name).map_or(block, |used| !used && (block || at_once()))
    });
    if !idle
        || hand != Hand::Main
        || kind != "minecraft:minecart"
        || player.entity().is_shift_key_down(host) != Some(false)
    {
        return None;
    }
    let held = tool(host, &crate::glue::items::held(host, player, Hand::Off)?)?;
    crate::glue::passengers(cart, host)?
        .into_iter()
        .any(|rider| payload(host, rider).is_some())
        .then_some((Hand::Off, held))
}

/// A coupling on a cart (`MinecartCouplingItem`), or a wrench on one: both links go
/// (`onWrenchInteractOnMinecart`), or an uncoupled cart is picked up with its contraption.
fn interact_entity(
    host: &mut dyn ServerHost,
    event: &mut EntityInteractEvent<'_>,
) -> Option<InteractionResult> {
    if !event.kind.ends_with("minecart") {
        return None;
    }
    let player = host.players().acting_player()?;
    let entity = host.entity(event.entity as u32)?;
    let at = (event.kind, entity);
    let (hand, item) = clicked_with(host, player, at, event.hand, event.stack)?;
    let dimension = player
        .level(&*host)?
        .dimension()
        .id(&*host)
        .map(str::to_owned)?;
    let mut lv = ServerLevel::new(host, &dimension)?;
    let nc = Cart::read(lv.host, entity)?;
    if item == COUPLING_ITEM {
        click_coupling(&mut lv, player, hand, &nc);
        return Some(InteractionResult::SuccessServer);
    }
    let ordinary = CARTS.with_borrow_mut(|c| {
        let removed = c.couplings.decouple(nc.uuid);
        c.dirty |= removed.is_some();
        removed
    });
    let contraption = if let Some(rider) = linked_rider(&mut lv, nc.uuid)
        && let Some(on) = payload(lv.host, rider)
        && let Some(at) = rider.position(&*lv.host)
    {
        put_back(&mut lv, rider, at, (*on).clone());
        true
    } else {
        false
    };
    if ordinary.is_none() && !contraption {
        if !config::rules().survival_contraption_pickup
            && player.is_creative(&*lv.host) != Some(true)
        {
            return None;
        }
        return pick_up(&mut lv, player, &nc);
    }
    status(lv.host, Some(player), coupling::REMOVED);
    if let Some(items) = ordinary.filter(|&items| items > 0)
        && player.is_creative(&*lv.host) != Some(true)
        && let Some(stack) = item_stack(&*lv.host, "create:minecart_coupling", items)
    {
        crate::glue::items::give_back(lv.host, player, stack);
        CARTS.with_borrow_mut(|c| c.paying.insert(player.uuid()));
    }
    Some(InteractionResult::SuccessServer)
}

/// `onCouplingInteractOnMinecart` and `CouplingHandlerClient.onCartClicked`: a fully coupled
/// cart says so; otherwise the first cart clicked is selected and the second is coupled to it
/// (`tryToCoupleCarts`), the coupling used up.
fn click_coupling(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    hand: crate::platform::Hand,
    nc: &Cart,
) {
    let ordinary = CARTS.with_borrow(|c| c.couplings.get(nc.uuid));
    let sides = usize::from(ordinary.leading.is_some())
        + usize::from(ordinary.connected.is_some())
        + live_links(lv)
            .into_iter()
            .filter(|(_, _, link)| link.main == nc.uuid || link.connected == nc.uuid)
            .count();
    if sides >= 2 {
        let line = coupling::Refused::TwoCouplingsMax
            .message()
            .unwrap_or_default();
        status(lv.host, Some(player), line);
        return;
    }
    let first = SELECTED
        .with(|s| s.get(player))
        .filter(|e| *e != nc.entity)
        .and_then(|e| Cart::read(lv.host, e));
    selection_particles(lv, nc.entity, true);
    let Some(first) = first else {
        SELECTED.with(|s| s.set(player, nc.entity));
        return;
    };
    SELECTED.with(|s| s.remove(player.uuid()));
    let distance = (0..3)
        .map(|k| (first.pos[k] - nc.pos[k]).powi(2))
        .sum::<f64>()
        .sqrt();
    match prepare_coupling(lv, first.uuid, nc.uuid, distance, false) {
        Ok(edit) => {
            // The coupling is taken from the hand before the carts are coupled.
            if !crate::glue::items::use_one(lv.host, player, hand) {
                return;
            }
            edit.apply(lv.host);
            CARTS.with_borrow_mut(|c| {
                c.paying.insert(player.uuid());
                for k in [&first, nc] {
                    follow_from(c, lv.dim, k);
                }
            });
        }
        Err(e) => {
            if let Some(m) = e.message() {
                status(lv.host, Some(player), m);
            }
        }
    }
}

/// `/create coupling add`: `tryToCoupleCarts` of carts `a` and `b`, by `player` with a coupling they
/// may hold. Without one it is a contraption's coupling: no item lies there once it goes.
pub(crate) fn command_couple(
    lv: &mut ServerLevel<'_>,
    player: Option<crate::platform::PlayerRef>,
    a: EntityRef,
    b: EntityRef,
) {
    let (Some(a), Some(b)) = (Cart::read(lv.host, a), Cart::read(lv.host, b)) else {
        return;
    };
    let distance = (0..3).map(|k| (a.pos[k] - b.pos[k]).powi(2)).sum::<f64>();
    let edit = match prepare_coupling(lv, a.uuid, b.uuid, distance.sqrt(), player.is_none()) {
        Ok(edit) => edit,
        Err(e) => {
            if let Some(line) = e.message() {
                status(lv.host, player, line);
            }
            return;
        }
    };
    let held = |host: &dyn ServerHost, p, hand| {
        crate::glue::items::held(host, p, hand)
            .is_some_and(|s| s.item().name(host) == COUPLING_ITEM)
    };
    if let Some(p) = player
        && let Some(hand) = [Hand::Main, Hand::Off]
            .into_iter()
            .find(|h| held(&*lv.host, p, *h))
    {
        let _ = crate::glue::items::use_one(lv.host, p, hand);
    }
    let link = edit.apply(lv.host);
    CARTS.with_borrow_mut(|c| {
        if link.contraption {
            c.couplings.carts.entry(link.main).or_default().leading = Some(link);
            let other = c.couplings.carts.entry(link.connected).or_default();
            other.connected = Some(link);
            c.dirty = true;
        }
        for k in [&a, &b] {
            follow_from(c, lv.dim, k);
        }
    });
}

fn follow_from(c: &mut State, dim: usize, k: &Cart) {
    let rider = c.known.get(&k.uuid).and_then(|known| known.rider);
    let known = Known {
        dim,
        entity: k.entity,
        rider,
        pos: k.pos,
        prev: k.pos,
    };
    c.known.insert(k.uuid, known);
}

/// The carts `cart` is coupled to.
pub(crate) fn couplings_of(lv: &mut ServerLevel<'_>, cart: EntityRef) -> Vec<u128> {
    let Some(uuid) = cart.uuid(lv.host) else {
        return Vec::new();
    };
    let c = CARTS.with_borrow(|c| c.couplings.get(uuid));
    let mut out: Vec<u128> = [true, false]
        .into_iter()
        .filter_map(|main| c.coupled_cart(main))
        .collect();
    out.extend(live_links(lv).into_iter().filter_map(|(_, _, link)| {
        if link.main == uuid {
            Some(link.connected)
        } else {
            (link.connected == uuid).then_some(link.main)
        }
    }));
    out
}

/// `/create coupling remove` and `removeAll`: `MinecartController.removeConnection` of `cart` with
/// each of `others`. A contraption that spans two of them goes back into the world.
pub(crate) fn uncouple(lv: &mut ServerLevel<'_>, cart: EntityRef, others: &[u128]) {
    let Some(uuid) = cart.uuid(lv.host) else {
        return;
    };
    CARTS.with_borrow_mut(|c| {
        for main in [true, false] {
            if let Some(other) = c.couplings.get(uuid).coupled_cart(main)
                && others.contains(&other)
            {
                c.couplings.remove_connection(uuid, main);
                c.couplings.remove_connection(other, !main);
                c.dirty = true;
            }
        }
    });
    for (rider, on, link) in live_links(lv) {
        let pair = [link.main, link.connected];
        if pair.contains(&uuid)
            && others.iter().any(|o| *o != uuid && pair.contains(o))
            && let Some(at) = rider.position(&*lv.host)
        {
            put_back(lv, rider, at, (*on).clone());
        }
    }
}

/// `CouplingHandlerClient.spawnSelectionParticles`: around the middle of `cart`'s box, a ring
/// of a block's radius, 100 end rods for a click (`highlight`), else two white dust.
fn selection_particles(lv: &mut ServerLevel<'_>, cart: EntityRef, highlight: bool) {
    let Some(b) = cart.bounding_box(&*lv.host) else {
        return;
    };
    let centre = [0, 1, 2].map(|k| (b[0][k] + b[1][k]) / 2.0);
    let (key, options) = if highlight {
        (
            END_ROD.get(),
            END_ROD
                .get()
                .map(|k| crate::platform::ParticleOptions::simple(*k)),
        )
    } else {
        (
            DUST.get(),
            DUST.get()
                .map(|k| crate::platform::ParticleOptions::dust(*k, [1.0; 3], 1.0)),
        )
    };
    let (Some(_), Some(options)) = (key, options) else {
        return;
    };
    let mut rng = create_engine::processing::Rng::new(
        (lv.game_time() as u64) ^ u64::from(cart.id()).wrapping_mul(0x9E37_79B9),
    );
    for _ in 0..if highlight { 100 } else { 2 } {
        let v = [0, 1, 2].map(|_| f64::from(rng.next_float() - 0.5) * 2.0);
        let flat = v[0].hypot(v[2]).max(1e-9);
        let at = [
            centre[0] + v[0] / flat,
            centre[1] + v[1] / 8.0,
            centre[2] + v[2] / flat,
        ];
        let _ = lv
            .level
            .send_particles(&mut *lv.host, &options, None, at, [0.0; 3], 0.0, 1);
    }
}

/// `CouplingHandlerClient.tick`: a selected cart sparkles while its player holds a coupling;
/// put away, the selection goes.
fn tick_selected(lv: &mut ServerLevel<'_>) {
    for player in lv.level.online_players(&*lv.host).unwrap_or_default() {
        let Some(cart) = SELECTED.with(|s| s.get(player)) else {
            continue;
        };
        let holds = [crate::platform::Hand::Main, crate::platform::Hand::Off]
            .into_iter()
            .any(|h| {
                crate::glue::items::held(&*lv.host, player, h)
                    .is_some_and(|s| s.item().name(&*lv.host) == "create:minecart_coupling")
            });
        if !holds || cart.position(&*lv.host).is_none() {
            SELECTED.with(|s| s.remove(player.uuid()));
            continue;
        }
        if cart.level(&*lv.host) == Some(lv.level) {
            selection_particles(lv, cart, false);
        }
    }
}

/// The structure `on` of `rider` on the cart `nc` to its clients ([`super::structure_renderer::sync_cart`]).
fn show_cart(lv: &mut ServerLevel<'_>, rider: EntityRef, nc: &Cart, on: &OnCart) {
    super::structure_renderer::sync_cart(
        lv,
        rider,
        &super::structure_renderer::CartStructure {
            pivot: [nc.pos[0], nc.pos[1] + 0.5, nc.pos[2]],
            initial: mounted::y_rot(on.m.initial),
            turn: on.m.turn,
            blocks: &on.m.blocks,
            storage: held_key(on.cart),
            held: on.held.as_ref(),
        },
    );
}

/// The colliding boxes of the structure `on` of `rider`, where the cart `nc` is.
fn place_cart(lv: &mut ServerLevel<'_>, rider: EntityRef, nc: &Cart, on: &OnCart) {
    colliders::place(
        lv,
        colliders::Owner::Cart(nc.entity.id()),
        colliders::Carrier::Entity(rider),
        mounted::pose(nc.pos, on.m.initial, &on.m.turn),
        colliders::blocks_hash(&on.m.blocks),
        || on.m.blocks.clone(),
        super::car_state,
    );
}

/// After a level's tick: carts not found yet are looked for
/// (every second), exact mounted riders advance their contraptions, and coupled carts keep their
/// length.
fn level_tick(lv: &mut ServerLevel<'_>) {
    CARTS.with_borrow_mut(|c| c.leaving.clear());
    killed_in_log(lv);
    keep_through(lv);
    carts_came(lv);
    name_moves(lv);
    let written: HashSet<u128> = CARTS.with_borrow_mut(|c| {
        let near = |_: &u128, at: &mut (usize, [i32; 2])| cart_log::written_near(at.0, at.1);
        let told = c.at_interface.extract_if(near);
        told.map(|(cart, _)| cart).collect()
    });
    if !written.is_empty() {
        carried_now(&*lv.host, |cart| written.contains(&cart));
        cart_log::file_first();
    }
    travellers_near_written(lv);
    cart_log::tick(lv);
    put_right(lv);
    let overworld = lv.dimension == "minecraft:overworld";
    let opening = overworld && !CARTS.with_borrow(|c| c.loaded);
    if opening {
        load(lv);
    }
    let mut carts = HashMap::new();
    let mut visuals = Vec::new();
    if !CARTS.with_borrow(State::idle) {
        if opening || lv.game_time() % 20 == 0 {
            find_carts(lv);
        }
        carts = follow(lv);
        visuals = tick_mounted(lv, &carts);
        follow_in_log(lv, &carts, &visuals);
        lend_to_interfaces(lv, &visuals);
        tick_couplings(lv, &carts, &visuals);
        // Only a resident rider, its paired cart, or an ordinary coupling needs an index entry.
        let held: HashSet<u128> = visuals
            .iter()
            .flat_map(|on| std::iter::once(on.cart).chain(on.paired_cart()))
            .collect();
        CARTS.with_borrow_mut(|c| {
            let c = &mut *c;
            c.known.retain(|id, known| {
                let kept = known.dim != lv.dim
                    || c.couplings.carts.contains_key(id)
                    || c.left.contains_key(id)
                    || held.contains(id);
                c.resting.remove(id);
                if !kept && known.rider.is_some() {
                    c.resting.insert(*id, *known);
                }
                kept
            });
        });
    }
    // Idle too, so that no cart stays held once the level's carts are gone.
    pin_stalled(lv, &carts, &visuals);
    if lv.game_time() % 20 == 0 {
        deliver_drops(lv);
    }
    tell_couplings(lv, &carts);
    tick_selected(lv);
    for on in &visuals {
        let Some(nc) = carts.get(&on.cart) else {
            continue;
        };
        let Some(rider) = rider_of(lv, nc) else {
            continue;
        };
        show_cart(lv, rider, nc, on);
    }
    super::structure_renderer::prune_carts(lv.dim, lv.game_time());
}

/// Two carts that went through a portal one behind the other come out on one spot in the same
/// tick when the level behind it had to load first, and push each other apart: the portal they
/// came from does not take the rear one back. Their cooldown starts again each tick until they
/// have come to rest, as the game does for a cart that stands in the portal.
fn keep_through(lv: &mut ServerLevel<'_>) {
    let now = lv.game_time();
    let arrived = CARTS.with_borrow_mut(|c| {
        let on_its_way = |since: i64| (0..coupling::ON_ITS_WAY).contains(&(now - since));
        c.parted.retain(|_, since| on_its_way(*since));
        c.crossing.retain(|_, since| on_its_way(*since));
        std::mem::take(&mut c.arrived)
    });
    let dim = lv.dim;
    let kept: Vec<_> = arrived
        .into_iter()
        .filter_map(|(at, cart, left)| {
            if at != dim {
                return Some((at, cart, left));
            }
            (left > 0 && cart.set_portal_cooldown(&mut *lv.host, coupling::PORTAL_COOLDOWN))
                .then(|| (at, cart, left - 1))
        })
        .collect();
    CARTS.with_borrow_mut(|c| c.arrived.extend(kept));
}

/// The column `pos` is in.
fn chunk_of(pos: [f64; 3]) -> [i32; 2] {
    [pos[0], pos[2]].map(|v| (v.floor() as i32) >> 4)
}

/// The carts with a structure that `goes` says.
fn carts_with_structure(goes: impl Fn(&Known) -> bool) -> Vec<(u128, Known)> {
    CARTS.with_borrow(|c| {
        let resting = c.resting.iter().filter(|(id, _)| !c.known.contains_key(id));
        let all = c.known.iter().chain(resting);
        let all = all.filter(|(_, k)| k.rider.is_some() && goes(k));
        all.map(|(uuid, k)| (*uuid, *k)).collect()
    })
}

/// The game is about to write the carts that `goes` says: where, for the log.
fn carts_written(host: &mut dyn ServerHost, goes: impl Fn(&Known) -> bool) {
    for (uuid, k) in carts_with_structure(&goes) {
        let pos = k.entity.position(host).unwrap_or(k.pos);
        cart_log::is_at(uuid, Place::Entities(k.dim, chunk_of(pos)));
    }
    whole_now(host, true, goes);
}

/// The carts the log has whole that `which` says are in it as they are now: `all` of each, or only
/// what it holds.
fn whole_now(host: &mut dyn ServerHost, all: bool, which: impl Fn(&Known) -> bool) {
    let travelling = cart_log::travelling();
    if travelling.is_empty() {
        return;
    }
    for (cart, k) in carts_with_structure(which) {
        if travelling.contains(&cart)
            && let Some(whole) = whole_cart(host, k.dim, k.entity)
        {
            cart_log::is_now(cart, whole, all);
        }
    }
}

/// Columns were written near carts the log has whole: with what those took from there or put there.
fn travellers_near_written(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let near = |k: &Known| k.dim == dim && cart_log::written_near(dim, chunk_of(k.pos));
    let carts: HashSet<u128> = cart_log::travelling()
        .into_iter()
        .filter(|cart| CARTS.with_borrow(|c| c.known.get(cart).is_some_and(near)))
        .collect();
    if carts.is_empty() {
        return;
    }
    carried_now(&*lv.host, |cart| carts.contains(&cart));
    whole_now(lv.host, false, near);
    cart_log::file_first();
}

/// What the carts in the log that `which` says hold now, for it: as the game writes a file, one with
/// what left a cart for a player or a chest may be on disk before the file with the cart.
fn carried_now(host: &dyn ServerHost, which: impl Fn(u128) -> bool) {
    let carrying: HashMap<u128, i64> = cart_log::carrying().into_iter().collect();
    let travelling = cart_log::travelling();
    let untold: Vec<_> = CARTS.with_borrow_mut(|c| {
        c.untold.retain(|cart, _| cart_log::has(*cart));
        let told = c.untold.extract_if(|cart, _| which(*cart));
        told.collect()
    });
    for (cart, on) in untold {
        if carrying.get(&cart) == Some(&on.change) {
            let whole = travelling.contains(&cart);
            let now = if whole { turned_payload } else { saved_payload };
            cart_log::carries(cart, on.change, now(host, &on));
        }
    }
}

/// The carts that came into level `lv` with a structure: the game's files have them there.
fn carts_came(lv: &mut ServerLevel<'_>) {
    let came: Vec<_> = CARTS.with_borrow_mut(|c| {
        let here = c.came.extract_if(.., |came| came.0 == lv.dim);
        here.collect()
    });
    for (dim, uuid, chunk) in came {
        let cart = lv.level.entity_by_uuid(&*lv.host, EntityUuid(uuid));
        if let Some(cart) = cart
            && structure_on(lv.host, cart).is_some()
        {
            cart_log::is_at(uuid, Place::Entities(dim, chunk));
        }
    }
}

/// What rides `cart` with a structure, and that.
fn structure_on(host: &mut dyn ServerHost, cart: EntityRef) -> Option<(EntityRef, Arc<OnCart>)> {
    let riders = crate::glue::passengers(cart, &*host).unwrap_or_default();
    riders
        .into_iter()
        .find_map(|r| Some((r, payload(host, r)?)))
}

/// After a crash the game's files can be from before a cart took its structure or put it down, or
/// before it became an item, and the columns from after it. Every place the log says a cart may
/// have been written at is looked at: an older copy goes, and a structure that is nowhere stands
/// again at its assembler, once that ticks.
fn put_right(lv: &mut ServerLevel<'_>) {
    for uuid in cart_log::unread() {
        let levels = (0..).map_while(|dim| Some((dim, level_id(dim)?)));
        let levels: Vec<_> = levels
            .filter_map(|(dim, id)| Some((dim, lv.host.level(&id)?)))
            .collect();
        let copies = levels.into_iter().filter_map(|(dim, level)| {
            let cart = level.entity_by_uuid(&*lv.host, EntityUuid(uuid))?;
            Some((dim, level, cart))
        });
        let copies: Vec<_> = copies.collect();
        if copies.len() > 1 {
            let dims: Vec<_> = copies.iter().map(|c| c.0).collect();
            let here = copies.iter().find(|c| c.0 == lv.dim);
            if let Some(&(.., cart)) = here
                && cart_log::kept_in(uuid, &dims) != Some(lv.dim)
            {
                drop_copy(lv, uuid, cart);
            }
            continue;
        }
        let cart = copies.first().map(|&(_, level, cart)| (level, cart));
        // What is on it can be read only as its own level ticks.
        if cart.is_some_and(|(level, _)| level != lv.level) {
            continue;
        }
        let cart = cart.map(|(_, cart)| cart);
        let there = cart
            .and_then(|cart| structure_on(lv.host, cart))
            .is_some_and(|(rider, mut on)| {
                if drop_stale(lv.host, rider, &on) {
                    return false;
                }
                // Its item is in no file, but what its bearings held came down as it was picked
                // up, and is in the log.
                if on.cabins.is_some() && cart_log::was_picked_up(uuid) {
                    Arc::make_mut(&mut on).cabins = None;
                    save_rider(lv.host, rider, on);
                }
                true
            });
        let Some(lost) = cart_log::compare(uuid, there) else {
            continue;
        };
        if let Some(whole) = &lost.cart {
            put_on_again(lv, uuid, cart, whole, &lost.carried);
            continue;
        }
        let ((dim, at), carried) = (lost.at, lost.carried);
        if dim != lv.dim || lv.level.entity_ticking(&*lv.host, at) != Some(true) {
            continue;
        }
        // One with a block that a missing mod had waits in the log.
        let on = decode_payload(&*lv.host, &carried, |name| {
            super::car_of_text(&*lv.host, name)
        });
        let Some(mut on) = on else { continue };
        let at = at.map(f64::from);
        let at = [at[0] + 0.5, at[1], at[2] + 0.5];
        let spawn = EntitySpawn::new(SpawnBody::General);
        let Some(rider) = lv.level.spawn_entity(lv.host, CONTRAPTION, at, &spawn) else {
            continue;
        };
        on.cart = uuid;
        hold_what_fits(&*lv.host, &mut on);
        put_back(lv, rider, at, on);
    }
    cart_log::hold_places(lv);
    let met = indexed_riders(lv.dim);
    for (cart, rider) in met {
        if cart_log::is_unmet(cart)
            && !cart_log::may_be_twice(cart)
            && let Some(on) = payload(lv.host, rider)
        {
            let mut on = (*on).clone();
            if hold_what_fits(&*lv.host, &mut on) {
                save_rider(lv.host, rider, Arc::new(on));
            }
        }
    }
}

/// `cart`, in level `lv`, is what the cart `uuid` was before it went to the level that has it too.
fn drop_copy(lv: &mut ServerLevel<'_>, uuid: u128, cart: EntityRef) {
    CARTS.with_borrow_mut(|c| {
        c.lives_on.insert(uuid);
        c.known.retain(|id, k| *id != uuid || k.dim != lv.dim);
        c.resting.retain(|id, k| *id != uuid || k.dim != lv.dim);
    });
    if let Some((rider, _)) = structure_on(lv.host, cart) {
        rider.stop_riding(lv.host);
        rider.remove(lv.host, RemovalReason::Discarded);
    }
    take_own_items(lv.host, cart);
    cart.discard(lv.host);
}

/// Empties what `cart` itself holds: a chest minecart that is discarded drops it.
fn take_own_items(host: &mut dyn ServerHost, cart: EntityRef) {
    let Some(items) = cart.capability(host, &crate::platform::ENTITY_ITEMS, ()) else {
        return;
    };
    let result = crate::platform::HostTransaction::transaction(host, |h, tx| {
        for slot in 0..items.size(h) {
            let Some(item) = items.resource(h, slot) else {
                continue;
            };
            let amount = items.amount(h, slot);
            items
                .extract_at(h, tx, slot, &item, amount)
                .map_err(|_| ())?;
        }
        Ok::<(), ()>(())
    });
    if let Err(e) = result {
        crate::create_log!("[create] emptying the older copy of a cart: {e:?}");
    }
}

/// The cart `uuid` and the structure on it are nowhere: the game wrote the place they left without
/// them, and the next one not yet. They go on from where the log has them, as `whole` and
/// `carried`, once that ticks; the structure alone if its `cart` is there.
fn put_on_again(
    lv: &mut ServerLevel<'_>,
    uuid: u128,
    cart: Option<EntityRef>,
    whole: &Compound,
    carried: &Compound,
) {
    let on = decode_payload(&*lv.host, carried, |name| {
        super::car_of_text(&*lv.host, name)
    });
    let Some(mut on) = on else { return };
    let mut summoned = None;
    if cart.is_none() {
        let (Some(kind), Some(level), Some(Tag::List(pos))) = (
            text(get(whole, "id")),
            text(get(whole, IN_LEVEL)),
            get(whole, "Pos"),
        ) else {
            return;
        };
        let [Some(x), Some(y), Some(z)] = [0, 1, 2].map(|i| double(pos.get(i))) else {
            return;
        };
        let cell = [x, y, z].map(|v| v.floor() as i32);
        if level != lv.dimension || lv.level.entity_ticking(&*lv.host, cell) != Some(true) {
            return;
        }
        let mut data = whole.clone();
        data.remove(&IN_LEVEL.into());
        data.remove(&"id".into());
        let made = lv.level.summon(&mut *lv.host, &kind, [x, y, z], data);
        summoned = made.ok().flatten();
    }
    let Some(entity) = cart.or(summoned) else {
        return;
    };
    let cart = Cart::read(lv.host, entity).filter(|cart| cart.uuid == uuid);
    let rider = cart.as_ref().and_then(|cart| board_contraption(lv, cart));
    on.cart = uuid;
    let kept = rider.is_some_and(|rider| {
        hold_what_fits(&*lv.host, &mut on);
        save_rider(lv.host, rider, Arc::new(on))
    });
    if kept {
        if let Some(cart) = cart {
            let placed = PlacedCart {
                cart,
                rider,
                left: Vec::new(),
                missing: 0,
            };
            placed.follow(lv);
        }
        cart_log::put_on(uuid);
        return;
    }
    if let Some(rider) = rider {
        rider.remove(lv.host, RemovalReason::Discarded);
    }
    if let Some(entity) = summoned {
        entity.discard(lv.host);
    }
}

/// Carts of saved contraptions and couplings not followed yet, found by UUID.
fn find_carts(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let wanted: Vec<u128> = CARTS.with_borrow(|c| {
        c.couplings
            .carts
            .keys()
            .chain(c.left.keys())
            .filter(|u| !c.known.get(u).is_some_and(|k| k.dim == dim))
            .copied()
            .collect()
    });
    for uuid in wanted {
        let Some(entity) = lv.level.entity_by_uuid(&*lv.host, EntityUuid(uuid)) else {
            continue;
        };
        if entity.level(&*lv.host) != Some(lv.level) {
            continue;
        }
        let Some(pos) = entity.position(&*lv.host) else {
            continue;
        };
        CARTS.with_borrow_mut(|c| {
            c.known.insert(
                uuid,
                Known {
                    dim,
                    entity,
                    rider: None,
                    pos,
                    prev: pos,
                },
            );
        });
    }
}

/// Resolve the current cart in this level. A stale handle is not a destruction signal:
/// a same-UUID cart can return with a new entity ID, even in this session.
fn follow(lv: &mut ServerLevel<'_>) -> HashMap<u128, Cart> {
    let followed: Vec<(u128, Known)> = CARTS.with_borrow(|c| {
        c.known
            .iter()
            .filter(|(_, k)| k.dim == lv.dim)
            .map(|(u, k)| (*u, *k))
            .collect()
    });
    let mut out = HashMap::with_capacity(followed.len());
    for (uuid, k) in followed {
        let cart = if k.entity.level(&*lv.host) == Some(lv.level) {
            Cart::read(lv.host, k.entity).filter(|cart| cart.uuid == uuid)
        } else {
            None
        };
        let Some(cart) = cart.or_else(|| {
            let entity = lv.level.entity_by_uuid(&*lv.host, EntityUuid(uuid))?;
            Cart::read(lv.host, entity)
        }) else {
            continue;
        };
        let prev = if k.entity == cart.entity {
            k.pos
        } else {
            cart.pos
        };
        CARTS.with_borrow_mut(|c| {
            c.known.insert(
                uuid,
                Known {
                    entity: cart.entity,
                    rider: (k.entity == cart.entity).then_some(k.rider).flatten(),
                    pos: cart.pos,
                    prev,
                    ..k
                },
            )
        });
        out.insert(uuid, cart);
    }
    out
}

/// Run orientation, actors and fuel only for the exact rider that the current cart carries.
fn tick_mounted(lv: &mut ServerLevel<'_>, carts: &HashMap<u128, Cart>) -> Vec<Arc<OnCart>> {
    let mut live = Vec::new();
    for (uuid, _) in indexed_riders(lv.dim) {
        let Some(nc) = carts.get(&uuid) else { continue };
        let Some(rider) = rider_of(lv, nc) else {
            continue;
        };
        let Some(before) = payload(lv.host, rider) else {
            continue;
        };
        let rail = rail_under(lv, nc.pos);
        if rail.is_some_and(|(_, activator, powered)| {
            activator && (powered || nc.kind != "minecraft:minecart")
        }) {
            put_back(lv, rider, nc.pos, (*before).clone());
            continue;
        }
        let mut turn = before.m.turn;
        let mut turning = false;
        let pair = before
            .link
            .and_then(|link| Some((carts.get(&link.main)?, carts.get(&link.connected)?)));
        let fuel = if let Some((main, other)) = pair {
            let (yaw, pitch) =
                coupling::coupled_orientation(main.pos, other.pos, main.uuid == uuid);
            turn.prev_yaw = turn.yaw;
            turn.yaw = yaw;
            turn.pitch = pitch;
            [Some(main), Some(other)]
        } else if before.link.is_none() {
            let prev = CARTS.with_borrow(|c| c.known[&uuid].prev);
            let moved = [0, 1, 2].map(|k| nc.pos[k] - prev[k]);
            let size = mounted::x_size(&before.m.blocks);
            turning = mounted::orient(
                &mut turn,
                before.m.mode,
                before.stall.is_some(),
                nc.velocity,
                moved,
                rail.map(|r| r.0),
                size,
            );
            [Some(nc), None]
        } else {
            [None, None]
        };
        if before.cabins.is_some() {
            CARTS.with_borrow_mut(|c| c.with_cabins.insert(held_key(uuid), uuid));
            cabins::from_nbt(lv, held_key(uuid), before.cabins.as_ref());
        }
        let pose = mounted::pose(nc.pos, before.m.initial, &turn);
        colliders::place(
            lv,
            colliders::Owner::Cart(nc.entity.id()),
            colliders::Carrier::Entity(rider),
            pose,
            colliders::blocks_hash(&before.m.blocks),
            || before.m.blocks.clone(),
            super::car_state,
        );
        let furnaces = fuel
            .into_iter()
            .flatten()
            .filter(|cart| cart.kind == "minecraft:furnace_minecart");
        if turn == before.m.turn
            && before.carried.actors.is_empty()
            && before.stall.is_none()
            && furnaces.clone().next().is_none()
        {
            live.push(before);
            continue;
        }
        let mut on = (*before).clone();
        on.m.turn = turn;
        // `tickContraption`: in `ROTATE_PAUSED` its actors wait while it turns.
        if !turning || on.m.mode != Mode::RotatePaused {
            tick_cart_actors(lv, nc, &mut on);
        }
        let given = stall_for_actors(lv, nc, &mut on);
        // The coal burnt is only taken from the saved storage; the fuel it gives is set once
        // that is saved. A stalled contraption fuels none.
        let mut refuels = Vec::new();
        let stalled = on.stall.is_some();
        for cart in furnaces.filter(|_| !stalled) {
            let released;
            let cart = match given {
                Some(velocity) if cart.uuid == uuid => {
                    released = Cart {
                        velocity,
                        ..cart.clone()
                    };
                    &released
                }
                _ => cart,
            };
            if let Some(fuel) = fuel_furnace(lv, cart, &mut on) {
                refuels.push((cart.entity, cart.fuel, fuel));
            }
        }
        // A creative crate's coal leaves `on` as it was.
        if *before == on && refuels.is_empty() {
            live.push(before);
            continue;
        }
        let on = Arc::new(on);
        let saved = save_rider(lv.host, rider, on.clone());
        if saved && !refuel(lv.host, &refuels) {
            // The coal goes back into the storage with the fuel the carts did not get.
            save_rider(lv.host, rider, before.clone());
            live.push(before);
            continue;
        }
        live.push(if saved { on } else { before });
    }
    live
}

/// `setStalledExternally`: the cart stands while its actors stall the contraption `on`, and
/// goes on at the motion it had after. The motion it was given, if any.
fn stall_for_actors(lv: &mut ServerLevel<'_>, nc: &Cart, on: &mut OnCart) -> Option<[f64; 3]> {
    let internal = CARTS.with_borrow(|c| c.stalled.contains_key(&nc.uuid));
    let now = Stall {
        motion: nc.velocity,
        turn: nc.entity.rotation(&*lv.host),
    };
    let given = coupling::set_stalled(&mut on.stall, on.carried.stalled, internal, now);
    if let Some(motion) = given {
        let _ = nc.entity.set_delta_movement(lv.host, motion);
    }
    given
}

/// Set each furnace cart's fuel (`(cart, fuel before, fuel after)`). False when one refused:
/// the ones set before it go back to their fuel.
fn refuel(host: &mut dyn ServerHost, refuels: &[(EntityRef, i32, i32)]) -> bool {
    for (i, &(entity, _, fuel)) in refuels.iter().enumerate() {
        if host
            .minecart(entity)
            .is_some_and(|minecart| minecart.set_fuel(host, fuel))
        {
            continue;
        }
        for &(entity, was, _) in &refuels[..i] {
            if let Some(minecart) = host.minecart(entity) {
                minecart.set_fuel(host, was);
            }
        }
        return false;
    }
    true
}

/// `powerFurnaceCartWithFuelFromStorage` for `cart`: a furnace cart on a rail with fuel left is
/// sent on at full speed (its motion made a unit vector; the rail holds it to its top speed).
/// Below 5 ticks of fuel it burns a coal or charcoal from the storage of contraption `on`
/// (`getFuelItems`: its storage blocks but vaults, `fuel_blacklist`, then its depots and creative
/// crates), 3600 ticks more. The coal is taken from `on` and the cart's new fuel returned for the
/// caller to set once `on` is saved: a cart refused its fuel must not have burnt the coal, nor a
/// refused save give fuel for it.
fn fuel_furnace(lv: &mut ServerLevel<'_>, cart: &Cart, on: &mut OnCart) -> Option<i32> {
    use crate::glue::contraptions::{actors, mounted_items};
    if cart.kind != "minecraft:furnace_minecart" {
        return None;
    }
    if cart.fuel > 1 && rail_under(lv, cart.pos).is_some() {
        let _ = cart
            .entity
            .set_delta_movement(lv.host, mounted::normalize(cart.velocity));
    }
    if cart.fuel >= 5 {
        return None;
    }
    let host = &*lv.host;
    let fuel = cart.fuel.saturating_add(3600);
    let burns = |host: &dyn Host, stack: &ItemStack| {
        let id = stack.item().name(host);
        id == "minecraft:coal" || id == "minecraft:charcoal"
    };
    let vault = |o: [i32; 3]| {
        on.m.blocks.iter().any(|(b, s)| {
            *b == o
                && super::car_state(*s).is_some_and(|state| {
                    crate::glue::states::acts_as(state, create_engine::Block::ItemVault)
                })
        })
    };
    let own = on
        .storage
        .iter()
        .enumerate()
        .filter(|(_, (o, s))| s.exposed() && !vault(*o))
        .find_map(|(block, (_, slots))| {
            let slot = slots
                .iter()
                .position(|slot| slot.as_ref().is_some_and(|s| burns(host, s)))?;
            Some((block, slot))
        });
    if let Some((block, slot)) = own {
        let slot = &mut on.storage[block].1[slot];
        *slot = slot.take().and_then(|stack| stack.shrink(1));
        return Some(fuel);
    }
    let shared = actors::saved_shared(host, on.held.as_ref());
    let mut stacks = shared.iter().flat_map(|(_, s)| s.iter().flatten());
    if stacks.any(|s| burns(host, s)) {
        let key = held_key(on.cart);
        actors::storage_from_nbt(lv, key, on.held.as_ref());
        let coal = actors::extract(&mut *lv.host, lv.dim, key, 1, false, burns);
        on.held = actors::held_to_nbt(lv, key);
        return coal.map(|_| fuel);
    }
    // An addon's coal is not saved with `on`: it is taken only if the cart takes the fuel.
    let handlers = mounted_items::saved(on.held.as_ref());
    let _ = lv.host.transaction(|host, _| {
        mounted_items::extract_one(host, &handlers, |host, stack| burns(host, stack))
            .filter(|_| refuel(host, &[(cart.entity, cart.fuel, fuel)]))
            .map(|_| ())
            .ok_or(())
    });
    None
}

fn can_add_motion(nc: &Cart, stalled: bool) -> bool {
    coupling::can_add_motion(nc.kind == "minecraft:furnace_minecart", nc.push, stalled)
}

/// A cart came into a level.
fn cart_joined(dim: usize, uuid: u128, entity: EntityRef, pos: [f64; 3]) {
    CARTS.with_borrow_mut(|c| {
        c.left_level.remove(&uuid);
        c.crossing.remove(&uuid);
        c.lives_on.insert(uuid);
        if c.parted.remove(&uuid).is_some() {
            c.arrived.push((dim, entity, coupling::THROUGH_PORTAL));
        }
        if c.couplings.carts.contains_key(&uuid) {
            c.known.insert(
                uuid,
                Known {
                    dim,
                    entity,
                    rider: None,
                    pos,
                    prev: pos,
                },
            );
        }
    });
}

/// `onEntityDeath` (with `onCartRemoved`'s `queuedUnloads` guard): a cart that left its level
/// for good lets go of its neighbours. A cart whose chunk is gone, one leaving as the server
/// stops or with a player who logs out on it was not removed and keeps its couplings for when
/// it comes back; the API's leave hook names no reason, so that is what tells them apart.
fn cart_left(lv: &mut ServerLevel<'_>, entity: u32) {
    let found = CARTS.with_borrow_mut(|c| {
        c.resting
            .retain(|_, k| k.dim != lv.dim || k.entity.id() != entity);
        c.known
            .iter()
            .find(|(_, k)| k.dim == lv.dim && k.entity.id() == entity)
            .map(|(uuid, k)| (*uuid, k.pos))
    });
    let Some((uuid, pos)) = found else {
        return;
    };
    let kept = CARTS.with_borrow_mut(|c| c.leaving.remove(&uuid) || c.closing);
    if kept || !lv.is_loaded(pos.map(|v| v.floor() as i32)) {
        CARTS.with_borrow_mut(|c| {
            c.known.remove(&uuid);
            c.left_level.remove(&uuid);
        });
        return;
    }
    killed_cart(lv, uuid, pos);
}

/// The game is about to send `entity` through a portal or to another level.
fn goes_through(host: &dyn ServerHost, entity: EntityRef) {
    CARTS.with_borrow_mut(|c| {
        let followed = c.known.iter().find(|(_, k)| k.entity == entity);
        if let Some((&uuid, k)) = followed
            && let Some(level) = level_id(k.dim).and_then(|id| host.level(&id))
        {
            c.crossing
                .insert(uuid, level.game_time(&*host).unwrap_or(0));
        }
    });
}

/// The cart or rider `entity` left level `lv`.
fn note_left(lv: &ServerLevel<'_>, entity: u32) {
    let now = lv.game_time();
    CARTS.with_borrow_mut(|c| {
        let is = |k: &Known| k.entity.id() == entity || k.rider.is_some_and(|r| r.id() == entity);
        let mut all = c.known.iter().chain(&c.resting);
        if let Some((uuid, k)) = all.find(|(_, k)| k.dim == lv.dim && is(k))
            && !c.lives_on.contains(uuid)
            && !c.crossing.contains_key(uuid)
            && lv.is_loaded(k.pos.map(|v| v.floor() as i32))
        {
            c.left_level.insert(*uuid, (*k, now));
        }
    });
}

/// How many ticks after it left a level a cart that is in none counts as killed.
const IS_GONE: i64 = 2;

/// The log lets go of the carts that were killed, and of those whose structure alone was. A cart
/// that is in a level again, or in none and still there, is on its way.
fn killed_in_log(lv: &mut ServerLevel<'_>) {
    let (Some(keys), dim, now) = (keys(), lv.dim, lv.game_time()) else {
        return;
    };
    let left: Vec<_> = CARTS.with_borrow_mut(|c| {
        c.lives_on.clear();
        let due = |_: &u128, (k, at): &mut (Known, i64)| k.dim == dim && now - *at >= IS_GONE;
        c.left_level.extract_if(due).collect()
    });
    let mut all_there = true;
    for (uuid, (k, _)) in left {
        let levels = (0..).map_while(level_id);
        let mut levels = levels.filter_map(|id| lv.host.level(&id));
        let cart = levels.find_map(|l| {
            let cart = l.entity_by_uuid(&*lv.host, EntityUuid(uuid))?;
            Some((l, cart))
        });
        let killed = match cart {
            Some((level, cart)) => level == lv.level && structure_on(lv.host, cart).is_none(),
            None => {
                let exists = keys.payload.has(lv.host, Holder::Entity(k.entity.id()));
                lv.is_loaded(k.pos.map(|v| v.floor() as i32)) && exists.is_err()
            }
        };
        if killed {
            cart_log::killed(uuid);
            all_there = false;
        }
    }
    // The place it was saved at may have been written without it already.
    if !all_there {
        cart_log::file_first();
    }
}

/// A player logs out: the cart they ride, if any, leaves the level with them, not broken.
pub(crate) fn rider_logged_out(host: &mut dyn ServerHost, player: u128) {
    let Some(mut at) = host.player(player).map(|p| p.entity()) else {
        return;
    };
    while let Some(vehicle) = at.vehicle(&*host) {
        at = vehicle;
        if let Some(uuid) = at.uuid(host)
            && CARTS.with_borrow(|c| c.known.contains_key(&uuid))
        {
            CARTS.with_borrow_mut(|c| c.leaving.insert(uuid));
        }
    }
    whole_now(host, true, |_| true);
    // What an interface took is in no file yet.
    let held: HashSet<u128> = CARTS.with_borrow(|c| c.at_interface.keys().copied().collect());
    carried_now(&*host, |cart| !held.contains(&cart));
    cart_log::players_save(host, Some(player));
    cart_log::file_first();
}

/// `handleKilledMinecart`: the cart `dead`, last at `pos`, is gone. Each ordinary coupling
/// goes from both ends and drops a coupling item halfway to the cart it held; a coupling a
/// contraption made goes without one, and the contraption on the other cart puts its blocks back
/// (`removeConnection`).
fn killed_cart(lv: &mut ServerLevel<'_>, dead: u128, pos: [f64; 3]) {
    let drops = CARTS.with_borrow_mut(|c| {
        let coupled = !c.couplings.get(dead).is_empty();
        let drops = c.couplings.killed(dead);
        c.dirty |= coupled;
        let held = [c.stalled.remove(&dead), c.left.remove(&dead)];
        c.dirty |= held != [None, None];
        c.known.remove(&dead);
        drops
    });
    let mut freed = drops.clone();
    for (rider, on, _) in live_links(lv)
        .into_iter()
        .filter(|(_, on, link)| on.cart != dead && (link.main == dead || link.connected == dead))
    {
        freed.push(on.cart);
        let cart = lv.level.entity_by_uuid(&*lv.host, EntityUuid(on.cart));
        if let Some(at) = cart.and_then(|c| c.position(&*lv.host)) {
            put_back(lv, rider, at, (*on).clone());
        }
    }
    if !freed.is_empty() {
        let now = lv.game_time();
        let both = freed.iter().copied().chain([dead]).map(|u| (u, now));
        CARTS.with_borrow_mut(|c| c.parted.extend(both));
    }
    for other in drops {
        let at = CARTS
            .with_borrow(|c| c.known.get(&other).map(|k| k.pos))
            .map_or(pos, |p| coupling::killed_item_pos(pos, p));
        let Some(stack) = item_stack(&*lv.host, "create:minecart_coupling", 1) else {
            continue;
        };
        let _ = lv
            .level
            .spawn_item(&mut *lv.host, at[0], at[1], at[2], stack, 10);
    }
    // `StallData.release` for carts this coupling held still, before any tick would, unless
    // their contraption's actors hold them too.
    let external: HashSet<u128> = indexed_riders(lv.dim)
        .into_iter()
        .filter(|(u, rider)| {
            freed.contains(u) && payload(lv.host, *rider).is_some_and(|on| on.stall.is_some())
        })
        .map(|(u, _)| u)
        .chain(CARTS.with_borrow(|c| c.left.keys().copied().collect::<Vec<_>>()))
        .collect();
    for uuid in freed {
        let Some(Stall { motion, .. }) = CARTS.with_borrow_mut(|c| {
            let held = c.stalled.remove(&uuid);
            c.dirty |= held.is_some();
            held
        }) else {
            continue;
        };
        if external.contains(&uuid) {
            continue;
        }
        if let Some(entity) = lv.level.entity_by_uuid(&*lv.host, EntityUuid(uuid)) {
            let _ = entity.set_delta_movement(lv.host, motion);
        }
    }
}

/// `CouplingPhysics.tick`: each coupling whose carts are both here runs the soft step on their
/// motion, then the hard step pulls their positions back to the coupling's length. A cart waits
/// (`MinecartController.tick`'s internal stall) while a cart it is coupled to isn't loaded or
/// its contraption's actors hold it still; a stalled cart adds no motion (`canAddMotion`).
fn tick_couplings(lv: &mut ServerLevel<'_>, carts: &HashMap<u128, Cart>, riders: &[Arc<OnCart>]) {
    let mut pairs = CARTS.with_borrow(|c| {
        c.couplings
            .carts
            .values()
            .filter_map(|x| x.leading)
            .collect::<Vec<_>>()
    });
    pairs.extend(riders.iter().filter_map(|on| on.link));
    pairs.sort_by_key(|l| (l.main, l.connected));
    let external: HashSet<u128> = riders
        .iter()
        .filter(|on| on.stall.is_some())
        .map(|on| on.cart)
        .chain(CARTS.with_borrow(|c| c.left.keys().copied().collect::<Vec<_>>()))
        .collect();
    let mut waiting = HashSet::new();
    for link in &pairs {
        for (u, other) in [(link.main, link.connected), (link.connected, link.main)] {
            if carts.contains_key(&u) && (!carts.contains_key(&other) || external.contains(&other))
            {
                waiting.insert(u);
            }
        }
    }
    // The motion each cart has now: its contraption's tick may have changed it.
    let mut motion: HashMap<u128, [f64; 3]> = carts
        .iter()
        .map(|(u, nc)| {
            (
                *u,
                nc.entity.delta_movement(&*lv.host).unwrap_or(nc.velocity),
            )
        })
        .collect();
    let mut held: Vec<u128> = CARTS.with_borrow(|c| c.stalled.keys().copied().collect());
    held.extend(waiting.iter().copied());
    held.sort_unstable();
    held.dedup();
    for u in held {
        let Some(nc) = carts.get(&u) else { continue };
        let given = CARTS.with_borrow_mut(|c| {
            let mut kept = c.stalled.get(&u).copied();
            let given = coupling::set_stalled(
                &mut kept,
                waiting.contains(&u),
                external.contains(&u),
                Stall {
                    motion: motion[&u],
                    turn: nc.entity.rotation(&*lv.host),
                },
            );
            let before = match kept {
                Some(m) => c.stalled.insert(u, m),
                None => c.stalled.remove(&u),
            };
            c.dirty |= before != kept;
            given
        });
        if let Some(m) = given {
            let _ = nc.entity.set_delta_movement(lv.host, m);
            motion.insert(u, m);
        }
    }
    let stalled = |u: u128| waiting.contains(&u) || external.contains(&u);
    for link in pairs {
        let (a, b, length) = (link.main, link.connected, link.length);
        let (Some(ca), Some(cb)) = (carts.get(&a), carts.get(&b)) else {
            continue;
        };
        let body = |nc: &Cart| {
            let next = coupling::predict(nc.pos, motion[&nc.uuid]);
            Body {
                pos: nc.pos,
                motion: motion[&nc.uuid],
                can_add_motion: can_add_motion(nc, stalled(nc.uuid)),
                max_speed: cart::RAIL_MAX_SPEED,
                rail: rail_under(lv, next).map(|r| r.0),
            }
        };
        let bodies = [body(ca), body(cb)];
        let mut moved = [motion[&a], motion[&b]];
        if let Some(m) = coupling::soft_step(bodies, f64::from(length)) {
            let _ = ca.entity.set_delta_movement(lv.host, m[0]);
            let _ = cb.entity.set_delta_movement(lv.host, m[1]);
            moved = m;
        }
        let hard = |nc: &Cart| coupling::Hard {
            pos: nc.pos,
            can_add_motion: can_add_motion(nc, stalled(nc.uuid)),
            max_speed: cart::RAIL_MAX_SPEED,
            vehicle: rider_of(lv, nc).is_some() || nc.occupied(&*lv.host),
        };
        let bodies = [hard(ca), hard(cb)];
        let mut moves = CouplingMoves {
            lv: &mut *lv,
            carts: [ca, cb],
            motion: moved,
        };
        coupling::hard_step(bodies, f64::from(length), &mut moves);
    }
}

/// The carts of this level a coupling or their contraption's actors hold still, for
/// [`hold_stalled`] and [`holds`], turned as they were when it began.
fn pin_stalled(lv: &mut ServerLevel<'_>, carts: &HashMap<u128, Cart>, riders: &[Arc<OnCart>]) {
    // Of a cart both hold still, the turn its contraption's stall keeps is the last set.
    let mut held: HashMap<u128, Stall> = CARTS.with_borrow(|c| c.stalled.clone());
    held.extend(CARTS.with_borrow(|c| c.left.clone()));
    held.extend(riders.iter().filter_map(|on| Some((on.cart, on.stall?))));
    let old = CARTS.with_borrow_mut(|c| c.pinned.remove(&lv.dim).unwrap_or_default());
    let pins: HashMap<u32, Option<[f32; 2]>> = held
        .iter()
        .filter_map(|(u, stall)| Some((carts.get(u)?, stall)))
        .map(|(nc, stall)| {
            let id = nc.entity.id();
            let turn = stall
                .turn
                .or_else(|| old.get(&id).copied().flatten())
                .or_else(|| nc.entity.rotation(&*lv.host));
            (id, turn)
        })
        .collect();
    if !pins.is_empty() {
        CARTS.with_borrow_mut(|c| c.pinned.insert(lv.dim, pins));
    }
}

/// `StallData.tick` (`CapabilityMinecartController.entityTick`, before the cart's tick), once
/// before the level `dim`'s entities tick: the carts it holds still stand, turned as they were.
pub(crate) fn hold_stalled(host: &mut dyn ServerHost, dim: usize) {
    let pins: Vec<(u32, Option<[f32; 2]>)> = CARTS.with_borrow_mut(|c| {
        c.ticking = Some(dim);
        c.pinned
            .get(&dim)
            .map(|p| p.iter().map(|(id, turn)| (*id, *turn)).collect())
            .unwrap_or_default()
    });
    for (id, turn) in pins {
        let Some(entity) = host.entity(id) else {
            continue;
        };
        let _ = entity.set_delta_movement(host, [0.0; 3]);
        if let Some([yaw, pitch]) = turn {
            entity.set_rotation(host, yaw, pitch);
        }
    }
}

/// A held cart's own move is refused on the server. A cart, a mob or a player's movement can
/// push it after [`hold_stalled`] and before its tick, where `StallData.tick` would have taken
/// that motion away again.
pub(crate) fn held_move(side: LoopSide, event: &mut EntityMoveEvent<'_>) -> Flow {
    if side != LoopSide::Server || event.cause != MoveCause::SelfMovement || !holds(event.entity) {
        return Flow::Continue;
    }
    event.cancelled = true;
    Flow::Cancel
}

/// Whether the cart `entity` of the level ticking now is held still.
fn holds(entity: u32) -> bool {
    CARTS.with_borrow(|c| {
        !c.pinned.is_empty()
            && c.ticking
                .and_then(|dim| c.pinned.get(&dim))
                .is_some_and(|p| p.contains_key(&entity))
    })
}

/// The level as `coupling::hard_step` moves two coupled carts.
struct CouplingMoves<'a, 'l> {
    lv: &'a mut ServerLevel<'l>,
    carts: [&'a Cart; 2],
    motion: [[f64; 3]; 2],
}

impl coupling::HardMoves for CouplingMoves<'_, '_> {
    fn rail(&self, block: [i32; 3]) -> Option<RailShape> {
        rail_at(self.lv, block).map(|r| r.0)
    }

    /// A teleport stops the cart: its motion is given back.
    fn put(&mut self, i: usize, pos: [f64; 3]) {
        let entity = self.carts[i].entity;
        entity.teleport_to(self.lv.host, pos, None);
        let _ = entity.set_delta_movement(self.lv.host, self.motion[i]);
    }

    fn move_off_rail(&mut self, i: usize, correction: [f64; 3]) -> [f64; 3] {
        let entity = self.carts[i].entity;
        let host = &mut *self.lv.host;
        let _ = entity.move_by(host, correction, crate::platform::MoveCause::SelfMovement);
        self.motion[i] = self.motion[i].map(|v| v * f64::from(0.95f32));
        let _ = entity.set_delta_movement(host, self.motion[i]);
        entity.position(&*host).unwrap_or(self.carts[i].pos)
    }
}

/// Tells the level's players which carts players coupled (`CouplingRenderer.renderAll`: a
/// contraption's couplings are not drawn), when that changes and every two seconds while there
/// are some (a player who came since hears of them).
fn tell_couplings(lv: &mut ServerLevel<'_>, carts: &HashMap<u128, Cart>) {
    let dim = lv.dim;
    let tick = lv.game_time();
    let mut pairs: Vec<(u32, u32)> = CARTS.with_borrow(|c| {
        c.couplings
            .carts
            .values()
            .filter_map(|x| x.leading)
            .filter(|l| !l.contraption)
            .filter_map(|l| {
                Some((
                    carts.get(&l.main)?.entity.id(),
                    carts.get(&l.connected)?.entity.id(),
                ))
            })
            .collect()
    });
    pairs.sort_unstable();
    let due = CARTS.with_borrow(|c| match c.told.get(&dim) {
        Some((told, at)) => *told != pairs || (!pairs.is_empty() && tick.saturating_sub(*at) >= 40),
        None => !pairs.is_empty(),
    });
    if !due {
        return;
    }
    let players = lv.players();
    net::send_latest_to_players(
        lv.host,
        &players,
        coupling_draw::CHANNEL,
        &[],
        &coupling_draw::encode(&pairs),
    );
    CARTS.with_borrow_mut(|c| c.told.insert(dim, (pairs, tick)));
}

// ---------------------------------------------------------------------------------------------
// Saved data

/// `NBTHelper` UUIDs as four ints, most significant first.
fn uuid_ints(u: u128) -> Vec<i32> {
    (0..4).map(|i| (u >> (96 - 32 * i)) as u32 as i32).collect()
}

fn uuid_of(v: &[i32]) -> Option<u128> {
    (v.len() == 4).then(|| {
        v.iter()
            .fold(0u128, |acc, x| (acc << 32) | u128::from(*x as u32))
    })
}

/// Save ordinary links from their leading cart, the carts held still but by the contraption on
/// them, and assembler modes that aren't the default.
/// The state stays dirty until the write is accepted, so a refused one is tried again.
fn save(lv: &ServerLevel<'_>) {
    let (couplings, stations) = CARTS.with_borrow(|c| {
        let mut couplings: Vec<coupling::Link> = c
            .couplings
            .carts
            .values()
            .filter_map(|x| x.leading)
            .collect();
        couplings.sort_by_key(|l| (l.main, l.connected));
        let mut stations: Vec<(usize, [i32; 3], Mode)> = c
            .stations
            .iter()
            .filter(|(_, s)| s.mode != Mode::Rotate)
            .map(|((d, p), s)| (*d, *p, s.mode))
            .collect();
        stations.sort_by_key(|s| (s.0, s.1));
        (couplings, stations)
    });
    let links: Vec<Tag> = couplings
        .iter()
        .map(|l| {
            let mut c = Compound::from([
                ("Main".into(), Tag::IntArray(uuid_ints(l.main))),
                ("Connected".into(), Tag::IntArray(uuid_ints(l.connected))),
                ("Length".into(), Tag::Double(f64::from(l.length).to_bits())),
            ]);
            if l.contraption {
                c.insert(CONTRAPTION_COUPLING.into(), Tag::Byte(1));
            }
            Tag::Compound(c)
        })
        .collect();
    let stations: Vec<Tag> = stations
        .iter()
        .filter_map(|(d, p, m)| {
            Some(Tag::Compound(Compound::from([
                (
                    "Dimension".into(),
                    Tag::String(level_id(*d)?.as_str().into()),
                ),
                ("Pos".into(), Tag::IntArray(p.to_vec())),
                ("Mode".into(), Tag::String(m.name().into())),
            ])))
        })
        .collect();
    let mut data = Compound::from([
        ("Couplings".into(), Tag::List(links)),
        ("Assemblers".into(), Tag::List(stations)),
    ]);
    let (stalled, left) = CARTS.with_borrow(|c| (c.stalled.clone(), c.left.clone()));
    for (key, held) in [(INTERNAL_STALLS, stalled), (STALLS, left)] {
        let mut held: Vec<_> = held.into_iter().collect();
        held.sort_unstable_by_key(|h| h.0);
        let list = held.into_iter().map(|(cart, stall)| {
            let mut c = stall_to_nbt(stall);
            c.insert("Cart".into(), Tag::IntArray(uuid_ints(cart)));
            Tag::Compound(c)
        });
        let list: Vec<Tag> = list.collect();
        if !list.is_empty() {
            data.insert(key.into(), Tag::List(list));
        }
    }
    if SAVED.save(&*lv.host, data) {
        CARTS.with_borrow_mut(|c| {
            c.dirty = false;
            c.paying.clear();
        });
    }
}

const INTERNAL_STALLS: &str = "InternalStallData";
const STALLS: &str = "StallData";

/// A command's coupling, made as a contraption's.
const CONTRAPTION_COUPLING: &str = "ContraptionCoupling";

/// Before riders stored their own links, a level link marked `[I;1]` spent no coupling item.
fn old_contraption_link(tag: &Compound) -> bool {
    matches!(get(tag, "Contraption"), Some(Tag::IntArray(bits)) if bits.first() == Some(&1))
}

/// Restore ordinary couplings and assembler settings; their carts are found by UUID. The data
/// counts as read only once the read answered (even with nothing saved): after a refused read
/// the next tick reads again, and nothing is saved over what was not read.
fn load(lv: &mut ServerLevel<'_>) {
    let Some(data) = SAVED.load(lv) else {
        return;
    };
    CARTS.with_borrow_mut(|c| c.loaded = true);
    let Some(data) = data else {
        return;
    };
    let list = |key: &str| -> Vec<Compound> {
        match get(&data, key) {
            Some(Tag::List(l)) => l
                .iter()
                .filter_map(|t| match t {
                    Tag::Compound(c) => Some(c.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    };
    let mut obsolete = get(&data, "Contraptions").is_some();
    let mut couplings = Couplings::default();
    for c in list("Couplings") {
        obsolete |= old_contraption_link(&c);
        if let Some(link) = read_link(&c, None) {
            couplings.carts.entry(link.main).or_default().leading = Some(link);
            couplings.carts.entry(link.connected).or_default().connected = Some(link);
        }
    }
    let mut stations = HashMap::new();
    for c in list("Assemblers") {
        let p = ints(get(&c, "Pos"));
        let (Some(dim), [x, y, z]) = (
            text(get(&c, "Dimension")).and_then(|d| level_index(&d)),
            p.as_slice(),
        ) else {
            continue;
        };
        stations.insert(
            (dim, [*x, *y, *z]),
            Station {
                mode: Mode::read(&text(get(&c, "Mode")).unwrap_or_default()),
                ..Station::default()
            },
        );
    }
    for (dim, pos) in stations.keys() {
        crate::glue::persist::mark_pos_unsaved(*dim, *pos);
    }
    let stalls = |key: &str| {
        let list = list(key).into_iter();
        list.filter_map(|c| Some((uuid_of(&ints(get(&c, "Cart")))?, stall_from_nbt(&c)?)))
            .collect::<HashMap<_, _>>()
    };
    let (stalled, left) = (stalls(INTERNAL_STALLS), stalls(STALLS));
    CARTS.with_borrow_mut(|c| {
        c.stalled = stalled;
        c.left = left;
        c.couplings = couplings;
        c.stations = stations;
        c.dirty |= obsolete;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::{contraptions::actors, world::with_test_world};
    use crate::platform::{
        Identifier,
        prelude::{ItemsHost, PlayersHost},
        testing::FakeHost,
    };
    use create_engine::belt::{Inventory, Item};

    /// The rider's payload as a save writes it, with this host's names.
    fn saved_body(host: &dyn Host, payload: &RiderPayload) -> Compound {
        match payload {
            RiderPayload::Saved(saved) => saved.clone(),
            RiderPayload::Live(on) => encode_payload(
                on,
                |id| super::super::car_text(host, id),
                |item| Some(item.name(host)),
            ),
        }
    }

    use super::super::test_server::{
        AIR, ASSEMBLER, ASSEMBLER_EAST_WEST, ASSEMBLER_EAST_WEST_BACKWARDS, ASSEMBLER_NORTH_SOUTH,
        BARREL, BEARING_UP, BELT, COAL, CONTROLLER_RAIL, CONTROLLER_RAIL_TURNED, DEPLOYER,
        MINECART, ROLLER, SPAWNER, STONE, TestServer, game_kinds, isolated_assembly,
    };
    use create_engine::actors::{Kind, RollerSettings, RollingMode};

    const ASSEMBLER_POS: [i32; 3] = [0, 64, 0];

    fn stall(motion: [f64; 3]) -> Stall {
        Stall {
            motion,
            turn: Some([90.0, 5.0]),
        }
    }

    /// The cart record of the `i`th minecart the fake level holds.
    fn cart(s: &TestServer, i: usize) -> Cart {
        let fake = &s.carts[i];
        Cart {
            entity: fake.entity,
            uuid: fake.uuid,
            kind: MINECART.to_owned(),
            pos: fake.pos,
            velocity: [0.0; 3],
            push: [0.0; 3],
            fuel: 0,
        }
    }

    /// The positions written, in order of position.
    fn written(s: &TestServer) -> Vec<[i32; 3]> {
        let mut written: Vec<[i32; 3]> = s.writes.iter().map(|&(pos, ..)| pos).collect();
        written.sort_unstable();
        written
    }

    /// #663: `CartAssemblerBlockEntity.tick` runs at the assembler's own turn among the block
    /// entities.
    #[test]
    fn an_assembler_ticks_in_the_block_entity_walk() {
        use crate::glue::subsystem::Subsystem as _;
        isolated_assembly(
            "glue::trains::carts::tests::an_assembler_ticks_in_the_block_entity_walk",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register_attachments);
                with_test_world(world, || {
                    let state = s.state(ASSEMBLER_EAST_WEST);
                    assert!(s.level().set_state(ASSEMBLER_POS, state, update_all()));
                    let key = (0, ASSEMBLER_POS);
                    CARTS.with_borrow_mut(|c| {
                        c.stations.entry(key).or_default().cooldown.since = 0;
                        c.busy.push(key);
                    });
                    let since = || CARTS.with_borrow(|c| c.stations[&key].cooldown.since);
                    crate::glue::logistics::Logistics.level_tick(&mut s.level());
                    assert_eq!(since(), 1);
                });
            },
        );
    }

    #[test]
    fn assemble_partial_refusal_keeps_refused_blocks_and_cargo_standing() {
        isolated_assembly(
            "glue::trains::carts::tests::assemble_partial_refusal_keeps_refused_blocks_and_cargo_standing",
            || {
                let (mut s, mut world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                let (cleared_barrel, refused_barrel) = ([0, 65, 0], [1, 65, 0]);
                let (cleared_belt, refused_belt) = ([0, 66, 0], [1, 66, 0]);
                let taken_stack = s.barrel(cleared_barrel, 3);
                let standing_stack = s.barrel(refused_barrel, 7);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.refuse.extend([refused_barrel, refused_belt]);
                world.dims[0]
                    .glue
                    .push(Glue::span(cleared_barrel, refused_belt));

                // A controller can already hold its inventory before its full chain loads.
                let belt_id = states::id(s.state(BELT)).unwrap();
                let carried_item = Item::new("minecraft:iron_ingot", 4, 0, false);
                let standing_item = Item::new("minecraft:gold_ingot", 9, 0, false);
                for (pos, item) in [
                    (cleared_belt, carried_item),
                    (refused_belt, standing_item.clone()),
                ] {
                    s.place(pos, BELT);
                    world.block_loaded(0, pos, belt_id);
                    world.restore_staged_belt(0, pos, Inventory::fresh(vec![item]), Some(2));
                }

                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    assert_eq!(
                        written(&s),
                        [cleared_barrel, cleared_belt, refused_barrel, refused_belt]
                    );
                    assert_eq!(s.blocks[&cleared_barrel], s.state(AIR));
                    assert_eq!(s.blocks[&cleared_belt], s.state(AIR));
                    assert_eq!(s.blocks[&refused_barrel], s.state(BARREL));
                    assert_eq!(s.blocks[&refused_belt], s.state(BELT));
                    assert_eq!(s.barrel_slot(refused_barrel), Some(&standing_stack));
                    assert!(s.removed.is_empty());
                    assert!(s.dropped.is_empty());
                    let rider = s.rider.expect("assembly must spawn a rider");
                    assert_eq!(s.spawned, [CONTRAPTION]);
                    assert_eq!(s.mounted, Some((rider, nc.entity)));
                    let saved = keys()
                        .unwrap()
                        .payload
                        .get_existing(&mut s, Holder::Entity(rider.id()), |p| p.cloned())
                        .unwrap()
                        .expect("the rider must own a saved payload");
                    let saved = saved_body(&s, &saved);
                    let on = decode_payload(&s, &saved, |name| super::super::car_of_text(&s, name))
                        .unwrap();
                    assert_eq!(on.cart, nc.uuid);
                    let mut blocks = on.m.blocks;
                    blocks.sort_unstable();
                    assert_eq!(
                        blocks,
                        [
                            (
                                [0, 0, 0],
                                super::super::car_id(anchor_state(&s, "x").unwrap())
                            ),
                            ([0, 1, 0], super::super::car_id(s.state(BARREL))),
                            ([0, 2, 0], belt_id),
                        ]
                    );
                    let [(offset, slots)] = on.storage.as_slice() else {
                        panic!(
                            "only the cleared barrel's storage should ride: {:?}",
                            on.storage
                        );
                    };
                    assert_eq!(*offset, [0, 1, 0]);
                    assert_eq!(slots[0], Some(taken_stack));
                    assert!(slots[1..].iter().all(Option::is_none));
                    let Some(Tag::List(held)) = on.held else {
                        panic!("the cleared belt's inventory should ride");
                    };
                    let [Tag::Compound(barrel), Tag::Compound(cell)] = held.as_slice() else {
                        panic!("only the cleared cells should have held data: {held:?}");
                    };
                    assert_eq!(get(barrel, "pos"), Some(&Tag::IntArray(vec![0, 1, 0])));
                    assert_eq!(get(cell, "pos"), Some(&Tag::IntArray(vec![0, 2, 0])));
                    let Some(Tag::Compound(data)) = get(cell, "held") else {
                        panic!("missing held data")
                    };
                    let Some(Tag::Compound(engine)) = get(data, "engine") else {
                        panic!("missing belt data")
                    };
                    let Some(Tag::List(belts)) = get(engine, "BeltItems") else {
                        panic!("missing belt inventory")
                    };
                    let [Tag::Compound(belt)] = belts.as_slice() else {
                        panic!("expected one carried belt inventory")
                    };
                    assert_eq!(
                        get(belt, "ids"),
                        Some(&Tag::List(vec![Tag::String("minecraft:iron_ingot".into())]))
                    );
                    let Some(Tag::IntArray(items)) = get(belt, "items") else {
                        panic!("missing belt item fields")
                    };
                    assert_eq!(items.get(3), Some(&4));
                    assert!(!actors::has_test_held(0, held_key(nc.uuid)));

                    with_world(|w| {
                        let belts = w.column_belts(0, 0, 0);
                        let [(pos, contents)] = belts.as_slice() else {
                            panic!("only the standing belt should keep its inventory")
                        };
                        assert_eq!(*pos, refused_belt);
                        assert_eq!(
                            contents.items.as_slice(),
                            std::slice::from_ref(&standing_item)
                        );
                        assert!(w.dims[0].belt_drops.is_empty());
                        // A leftover quiet marker would swallow this ordinary removal.
                        w.apply_block_change(0, refused_belt, belt_id, 0, false);
                        let [(pos, _, _, dropped, _)] = w.dims[0].belt_drops.as_slice() else {
                            panic!("ordinary removal of the standing belt should drop its item");
                        };
                        assert_eq!(*pos, refused_belt);
                        assert_eq!(dropped, &standing_item);
                    })
                    .unwrap();
                });
            },
        );
    }

    const NAMED: [i32; 3] = [0, 65, 0];

    /// A barrel of `count` diamonds at `pos` with a name and a lock.
    fn named_barrel(s: &mut TestServer, pos: [i32; 3], count: u32) -> (ItemStack, Compound) {
        let stack = s.barrel(pos, count);
        let text = |v: &str| Tag::String(v.into());
        let data = Compound::from([
            ("CustomName".into(), text("Ores")),
            ("Lock".into(), text("key")),
        ]);
        s.set_entity_data(pos, data.clone());
        (stack, data)
    }

    /// `Contraption.addBlock` keeps a storage block's whole block entity: its name rides with a
    /// cart, is saved with it and goes into the cart's item.
    #[test]
    fn a_named_barrel_on_a_cart_keeps_its_name_and_items() {
        isolated_assembly(
            "glue::trains::carts::tests::a_named_barrel_on_a_cart_keeps_its_name_and_items",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[[0.5, 64.0, 0.5]], &[], register_attachments);
                let nc = cart(&s, 0);
                s.barrels_bring_entities = true;
                s.place(ASSEMBLER_POS, ASSEMBLER);
                let (stack, data) = named_barrel(&mut s, NAMED, 5);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let on = (*payload(&mut s, rider).unwrap()).clone();
                    let named = |s: &TestServer, n: &str| super::super::car_of_text(s, n);
                    let body = encode_payload(
                        &on,
                        |id| super::super::car_text(&s, id),
                        |item| Some(item.name(&s)),
                    );
                    let saved = decode_payload(&s, &body, |n| named(&s, n)).unwrap();
                    let item = packed(&s, ITEM, &on, None).unwrap();
                    let item = item_contraption(&item).unwrap();
                    let mut placed = contraption_of(&s, &item, |n| named(&s, n)).unwrap();
                    placed.cart = nc.uuid;
                    for on in [on, saved, placed] {
                        s.place(NAMED, AIR);
                        put_back(&mut s.level(), rider, nc.pos, on);
                        assert_eq!(s.entity_data[&NAMED], data);
                        assert_eq!(s.barrel_slot(NAMED), Some(&stack));
                        assert!(s.dropped.is_empty());
                        let kept = keys().unwrap().drops;
                        let waiting =
                            kept.get_existing(&mut s, Holder::Entity(rider.id()), |d| d.cloned());
                        assert!(waiting.unwrap().is_none());
                    }
                });
            },
        );
    }

    #[test]
    fn a_named_barrel_that_stays_standing_keeps_its_name_and_items() {
        isolated_assembly(
            "glue::trains::carts::tests::a_named_barrel_that_stays_standing_keeps_its_name_and_items",
            || {
                let (mut s, mut world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.barrel(NAMED, 3);
                let refused = [1, 65, 0];
                let (stack, data) = named_barrel(&mut s, refused, 7);
                s.refuse.insert(refused);
                world.dims[0].glue.push(Glue::span(NAMED, refused));
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    assert_eq!(s.blocks[&NAMED], s.state(AIR));
                    assert_eq!(s.entity_data[&refused], data);
                    assert_eq!(s.barrel_slot(refused), Some(&stack));

                    // As every other structure takes it.
                    let (key, blocks) = ([9, 9, 9], [([0; 3], 0)]);
                    let mut lv = s.level();
                    let (parts, _) = actors::carry_storage(&mut lv, key, refused, &blocks);
                    let stays = HashSet::from([refused]);
                    actors::return_refused_cargo(&mut lv, key, refused, &[], &parts, &stays);
                    assert_eq!(s.entity_data[&refused], data);
                    assert_eq!(s.barrel_slot(refused), Some(&stack));

                    // One whose items could not be taken is left alone.
                    let mut lv = s.level();
                    let blocks = [([1, 0, 0], 0)];
                    actors::carry_held(&mut lv, key, NAMED, &blocks, &stays);
                    assert!(!actors::has_test_held(0, key));
                    assert!(s.dropped.is_empty());
                });
            },
        );
    }

    #[test]
    fn assemble_all_refused_discards_rider_restores_glue_and_skips_coupling() {
        isolated_assembly(
            "glue::trains::carts::tests::assemble_all_refused_discards_rider_restores_glue_and_skips_coupling",
            || {
                let positions = [[0.25, 64.0, 0.5], [2.75, 64.0, 0.5], [-2.5, 64.0, 0.5]];
                let (mut s, mut world) = TestServer::with_carts(&positions, register_attachments);
                let nc = cart(&s, 0);
                let (other, tail) = (s.carts[1].uuid, s.carts[2].uuid);
                let second = [2, 64, 0];
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place(second, ASSEMBLER);
                let removable = [[0, 65, 0], [1, 65, 0], [2, 65, 0]];
                for pos in removable {
                    s.place(pos, STONE);
                }
                s.refuse.extend(removable);
                let standing = s.blocks.clone();
                let glue = Glue::span(ASSEMBLER_POS, removable[2]);
                world.dims[0].glue.push(glue);

                // The primary cart already leads an ordinary link. Coupling the second
                // assembler's cart would reverse that link, not just create a rider link.
                let mut before = Couplings::default();
                before
                    .try_couple(nc.uuid, tail, 3.0, 32, false, |_| true)
                    .unwrap();
                CARTS.with_borrow_mut(|c| c.couplings = before.clone());
                with_test_world(world, || {
                    let edit = prepare_coupling(&mut s.level(), nc.uuid, other, 2.0, true).unwrap();
                    assert_ne!(edit.ordinary, before);

                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    assert_eq!(written(&s), removable);
                    assert_eq!(s.blocks, standing);
                    assert_eq!(
                        s.glue_at_write,
                        vec![Some(Vec::<Glue>::new()); removable.len()],
                        "the glue must have been taken first"
                    );
                    assert_eq!(with_world(|w| w.dims[0].glue.clone()), Some(vec![glue]));
                    let rider = s
                        .rider
                        .expect("assembly must have boarded a temporary rider");
                    assert_eq!(s.spawned, [CONTRAPTION]);
                    assert_eq!(s.removed, [(rider, RemovalReason::Discarded)]);
                    assert_eq!(s.mounted, None);
                    let holder = Holder::Entity(rider.id());
                    let keys = keys().unwrap();
                    assert!(!keys.payload.has(&mut s, holder).unwrap());
                    assert!(!keys.motion.has(&mut s, holder).unwrap());
                    CARTS.with_borrow(|c| {
                        assert_eq!(c.couplings, before);
                        assert!(!c.dirty);
                        assert!(c.known.is_empty());
                    });
                    assert!(s.teleports.is_empty());
                    assert!(s.carts.iter().map(|cart| cart.pos).eq(positions));
                });
            },
        );
    }

    /// `MountedContraption` over two assemblers: the second one, as open as a rail to the game,
    /// moves with the structure as an anchor, and its cart is coupled to the first.
    #[test]
    fn a_structure_over_two_assemblers_joins_their_carts() {
        isolated_assembly(
            "glue::trains::carts::tests::a_structure_over_two_assemblers_joins_their_carts",
            || {
                let positions = [[0.25, 64.0, 0.5], [2.75, 64.0, 0.5]];
                let (mut s, mut world) = TestServer::with_carts(&positions, register_attachments);
                let nc = cart(&s, 0);
                let other = s.carts[1].uuid;
                let open = s.state(ASSEMBLER);
                s.hollow.insert(open);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([2, 64, 0], ASSEMBLER);
                for x in 0..=2 {
                    s.place([x, 65, 0], STONE);
                }
                world.dims[0].glue.push(Glue::span([0, 65, 0], [2, 65, 0]));
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("the structure rides");
                    let saved = keys()
                        .unwrap()
                        .payload
                        .get_existing(&mut s, Holder::Entity(rider.id()), |p| p.cloned())
                        .unwrap()
                        .expect("the rider must own a saved payload");
                    let saved = saved_body(&s, &saved);
                    let on = decode_payload(&s, &saved, |name| super::super::car_of_text(&s, name))
                        .unwrap();
                    let link = on.link.expect("the carts are coupled");
                    assert!(link.contraption);
                    assert_eq!((link.main, link.connected), (nc.uuid, other));
                    let anchors = on.m.blocks.iter().filter(|(_, b)| is_anchor(*b));
                    let mut at: Vec<_> = anchors.map(|(o, _)| *o).collect();
                    at.sort_unstable();
                    assert_eq!(at, [[0, 0, 0], [2, 0, 0]]);
                });
            },
        );
    }

    /// `CartAssemblerBlockEntity.assemble`'s `lastException`.
    #[test]
    fn an_assembler_names_the_block_that_stops_it() {
        isolated_assembly(
            "glue::trains::carts::tests::an_assembler_names_the_block_that_stops_it",
            || {
                let second = [2, 64, 0];
                let (mut s, mut world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.stand_entity(ASSEMBLER_POS);
                s.entity_data.insert(ASSEMBLER_POS, Compound::new());
                for x in 0..=2 {
                    s.place([x, 65, 0], STONE);
                }
                // An assembler with no cart on it can't move.
                s.place(second, ASSEMBLER);
                world.dims[0].glue.push(Glue::span([0, 65, 0], [2, 65, 0]));
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    assert!(s.spawned.is_empty());
                    let said = s.entity_data[&ASSEMBLER_POS]
                        .get(&crate::glue::contraptions::LAST_EXCEPTION.into())
                        .cloned();
                    let Some(Tag::Compound(said)) = said else {
                        panic!("the assembler must say why");
                    };
                    assert_eq!(
                        said.get(&"Key".into()),
                        Some(&Tag::String("unmovableBlock".into()))
                    );
                    let args = ["2", "64", "0"].map(|a| Tag::String(a.into()));
                    assert_eq!(said.get(&"Args".into()), Some(&Tag::List(args.to_vec())));
                    assert_eq!(
                        said.get(&"Block".into()),
                        Some(&Tag::String("create:cart_assembler".into()))
                    );
                    s.place(second, AIR);
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    assert_eq!(s.spawned, [CONTRAPTION]);
                    let key = crate::glue::contraptions::LAST_EXCEPTION.into();
                    assert_eq!(s.entity_data[&ASSEMBLER_POS].get(&key), None);
                });
            },
        );
    }

    #[test]
    fn assemble_all_refused_restores_the_glue_as_it_stood() {
        isolated_assembly(
            "glue::trains::carts::tests::assemble_all_refused_restores_the_glue_as_it_stood",
            || {
                let positions = [[0.25, 64.0, 0.5], [2.75, 64.0, 0.5]];
                let (mut s, mut world) = TestServer::with_carts(&positions, register_attachments);
                let nc = cart(&s, 0);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([2, 64, 0], ASSEMBLER);
                let removable = [[0, 65, 0], [1, 65, 0], [2, 65, 0]];
                for pos in removable {
                    s.place(pos, STONE);
                }
                s.refuse.extend(removable);
                // The area reaches two air cells past the blocks the search takes, which would
                // shrink it, and a second one holds a single block and an air cell, which would
                // drop it.
                let past = Glue::span(ASSEMBLER_POS, [4, 65, 0]);
                let one = Glue::span([2, 65, 0], [3, 65, 0]);
                world.dims[0].glue.extend([past, one]);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    assert_eq!(written(&s), removable);
                    assert_eq!(
                        s.glue_at_write,
                        vec![Some(Vec::<Glue>::new()); removable.len()],
                        "the glue must have been taken first"
                    );
                    assert_eq!(
                        with_world(|w| w.dims[0].glue.clone()),
                        Some(vec![past, one])
                    );
                });
            },
        );
    }

    /// The configured settings the roller tests give their rollers.
    fn configured(filter: &str, mode: RollingMode) -> RollerSettings {
        (Some(filter.into()), mode)
    }

    #[test]
    fn a_configured_roller_keeps_its_settings_through_assembly_saving_and_put_back() {
        isolated_assembly(
            "glue::trains::carts::tests::a_configured_roller_keeps_its_settings_through_assembly_saving_and_put_back",
            || {
                let (mut s, mut world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                let cell = [0, 65, 0];
                let settings = configured("minecraft:stone", RollingMode::WideFill);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place(cell, ROLLER);
                world.dims[0].rollers.insert(cell, settings.clone());
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let on = payload(&mut s, rider).expect("the contraption rides the cart");
                    assert_eq!(s.blocks[&cell], s.state(AIR));
                    // The settings left the world with the block and ride with its actor.
                    assert!(with_world(|w| w.dims[0].rollers.is_empty()).unwrap());
                    assert_eq!(on.carried.rollers, [([0, 1, 0], settings.clone())]);
                    let spare = create_engine::actors::SPARE_TICKS;
                    assert_eq!(on.carried.spare_ticks, spare);
                    let [roller] = on.carried.actors.as_slice() else {
                        panic!(
                            "the roller should be the only actor: {:?}",
                            on.carried.actors
                        );
                    };
                    assert_eq!(roller.kind, Kind::Roller);
                    assert_eq!((roller.filter.clone(), roller.mode), settings);

                    // A saved rider keeps them; a save from before they were kept loads the
                    // roller with its defaults.
                    let body = saved_body(&s, &RiderPayload::Live(on.clone()));
                    assert!(body.contains_key(&"Rollers".into()));
                    let state = |name: &str| super::super::car_of_text(&s, name);
                    let reloaded = decode_payload(&s, &body, state).unwrap();
                    assert_eq!(reloaded.carried.rollers, on.carried.rollers);
                    assert_eq!(reloaded.carried.spare_ticks, spare);
                    assert_eq!(reloaded.carried.actors[0].filter, settings.0);
                    assert_eq!(reloaded.carried.actors[0].mode, settings.1);
                    let mut old = body;
                    old.remove(&"Rollers".into());
                    let old = decode_payload(&s, &old, state).unwrap();
                    assert!(old.carried.rollers.is_empty());
                    assert_eq!(old.carried.actors[0].filter, None);
                    assert_eq!(old.carried.actors[0].mode, RollingMode::default());

                    put_back(&mut s.level(), rider, nc.pos, reloaded);
                    assert_eq!(s.blocks[&cell], s.state(ROLLER));
                    assert_eq!(
                        with_world(|w| w.dims[0].rollers.clone()),
                        Some(HashMap::from([(cell, settings)]))
                    );
                });
            },
        );
    }

    #[test]
    fn a_refused_roller_keeps_its_settings_in_the_world_and_the_cleared_one_rides() {
        isolated_assembly(
            "glue::trains::carts::tests::a_refused_roller_keeps_its_settings_in_the_world_and_the_cleared_one_rides",
            || {
                let (mut s, mut world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                let (cleared, refused) = ([0, 65, 0], [1, 65, 0]);
                let cleared_settings = configured("minecraft:stone", RollingMode::WideFill);
                let refused_settings = configured("minecraft:dirt", RollingMode::StraightFill);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                for (pos, settings) in [(cleared, &cleared_settings), (refused, &refused_settings)]
                {
                    s.place(pos, ROLLER);
                    world.dims[0].rollers.insert(pos, settings.clone());
                }
                s.refuse.insert(refused);
                world.dims[0].glue.push(Glue::span(cleared, refused));
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let on = payload(&mut s, rider).expect("the cleared roller rides the cart");
                    assert_eq!(s.blocks[&refused], s.state(ROLLER));
                    assert_eq!(on.carried.rollers, [([0, 1, 0], cleared_settings)]);
                    assert_eq!(on.carried.actors.len(), 1);
                    // Only the standing roller's settings are in the world, as they were.
                    assert_eq!(
                        with_world(|w| w.dims[0].rollers.clone()),
                        Some(HashMap::from([(refused, refused_settings)]))
                    );
                });
            },
        );
    }

    #[test]
    fn assemble_all_refused_leaves_the_rollers_settings_in_the_world() {
        isolated_assembly(
            "glue::trains::carts::tests::assemble_all_refused_leaves_the_rollers_settings_in_the_world",
            || {
                let (mut s, mut world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                let cell = [0, 65, 0];
                let settings = configured("minecraft:dirt", RollingMode::StraightFill);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place(cell, ROLLER);
                s.refuse.insert(cell);
                world.dims[0].rollers.insert(cell, settings.clone());
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    assert_eq!(s.removed, [(rider, RemovalReason::Discarded)]);
                    assert_eq!(s.blocks[&cell], s.state(ROLLER));
                    assert_eq!(
                        with_world(|w| w.dims[0].rollers.clone()),
                        Some(HashMap::from([(cell, settings)]))
                    );
                });
            },
        );
    }

    /// The drops `put_back` left waiting on the rider.
    fn pending_drops(s: &mut TestServer, rider: EntityRef) -> Vec<PendingDrop> {
        keys()
            .unwrap()
            .drops
            .get_existing(s, Holder::Entity(rider.id()), |d| d.cloned())
            .unwrap()
            .expect("the lost cells' items must wait as pending drops")
    }

    /// The ids and counts of the drops `put_back` left waiting on the rider.
    fn pending_items(s: &mut TestServer, rider: EntityRef) -> Vec<(String, i32)> {
        let drops = pending_drops(s, rider);
        let text = |d: &PendingDrop| match get(&d.stack, "id") {
            Some(Tag::String(id)) => id.to_string_lossy(),
            other => panic!("{other:?}"),
        };
        let count = |d: &PendingDrop| match get(&d.stack, "count") {
            Some(Tag::Int(n)) => *n,
            other => panic!("{other:?}"),
        };
        drops.iter().map(|d| (text(d), count(d))).collect()
    }

    /// A block an update turned into another, or broke (the game drops it), leaves only what it
    /// held to drop.
    #[test]
    fn put_back_drops_only_the_contents_of_a_cell_that_stands_as_another_block() {
        isolated_assembly(
            "glue::trains::carts::tests::put_back_drops_only_the_contents_of_a_cell_that_stands_as_another_block",
            || {
                riding(STONE, |s, nc, rider| {
                    let cell = [0, 65, 0];
                    let on = payload(s, rider).expect("the contraption rides the cart");
                    let emerald = s.stack_of("create:goggles", 1).item();
                    let stone_block = s.state(STONE).block();
                    s.block_items.push((stone_block, emerald));
                    let barrel = s.state(BARREL);
                    s.replaces.push((cell, cell, barrel));
                    put_back(&mut s.level(), rider, nc.pos, (*on).clone());
                    assert_eq!(s.blocks[&cell], barrel);
                    assert_eq!(
                        pending_items(s, rider),
                        [("minecraft:diamond".to_owned(), 3)]
                    );
                });
            },
        );
    }

    /// `ShaftBlock.pickCorrectShaftType`: a shaft that lands powered at an engine, or that an
    /// engine landing after it powers, is there and drops nothing.
    #[test]
    fn a_shaft_landing_at_an_engine_drops_nothing() {
        isolated_assembly(
            "glue::trains::carts::tests::a_shaft_landing_at_an_engine_drops_nothing",
            || {
                const SHAFT: &str = crate::glue::trains::test_server::SHAFT_X;
                const ENGINE: &str =
                    "create:steam_engine[face=wall,facing=south,waterlogged=false]";
                const POWERED: &str = "create:powered_shaft[axis=x,waterlogged=false]";
                let (mut s, world) = TestServer::with_extra_states(
                    &[[0.5, 64.0, 0.5]],
                    &[(ENGINE, 0), (POWERED, 0)],
                    register_attachments,
                );
                let nc = cart(&s, 0);
                let cell = [0, 65, 0];
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place(cell, SHAFT);
                let item = s.stack_of("create:shaft", 1).item();
                for name in [SHAFT, POWERED] {
                    let block = s.state(name).block();
                    s.block_items.push((block, item));
                }
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let on = payload(&mut s, rider).expect("the contraption rides the cart");
                    assert_eq!(s.blocks[&cell], s.state(AIR));
                    let engine = s.state(ENGINE);
                    assert!(s.level().set_state([0, 65, -2], engine, update_all()));
                    put_back(&mut s.level(), rider, nc.pos, (*on).clone());
                    assert_eq!(s.blocks[&cell], s.state(POWERED));
                    assert_eq!(s.removed, [(rider, RemovalReason::Discarded)]);
                    assert!(s.dropped.is_empty() && s.dropped_items.is_empty());
                });
            },
        );
    }

    #[test]
    fn put_back_drops_the_loot_of_a_lost_block_that_has_no_item() {
        isolated_assembly(
            "glue::trains::carts::tests::put_back_drops_the_loot_of_a_lost_block_that_has_no_item",
            || {
                const LECTERN: &str =
                    "create:lectern_controller[facing=north,has_book=true,powered=false]";
                let (mut s, world) = TestServer::with_extra_states(
                    &[[0.5, 64.0, 0.5]],
                    &[(LECTERN, 0)],
                    register_attachments,
                );
                let nc = cart(&s, 0);
                let cell = [0, 65, 0];
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place(cell, LECTERN);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let on = payload(&mut s, rider).expect("the contraption rides the cart");
                    s.refuse.insert(cell);
                    put_back(&mut s.level(), rider, nc.pos, (*on).clone());
                    let drops = pending_drops(&mut s, rider);
                    let ids: Vec<_> = drops.iter().map(|d| get(&d.stack, "id")).collect();
                    assert_eq!(ids, [Some(&Tag::String("minecraft:lectern".into()))]);
                });
            },
        );
    }

    #[test]
    fn a_cart_takes_a_powered_shaft_as_a_shaft() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_takes_a_powered_shaft_as_a_shaft",
            || {
                const POWERED: &str = "create:powered_shaft[axis=x,waterlogged=false]";
                let (mut s, world) = TestServer::with_extra_states(
                    &[[0.5, 64.0, 0.5]],
                    &[(POWERED, 0)],
                    register_attachments,
                );
                let nc = cart(&s, 0);
                let cell = [0, 65, 0];
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place(cell, POWERED);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let on = payload(&mut s, rider).expect("the contraption rides the cart");
                    assert_eq!(s.blocks[&cell], s.state(AIR));
                    put_back(&mut s.level(), rider, nc.pos, (*on).clone());
                    let shaft = s.state(crate::glue::trains::test_server::SHAFT_X);
                    assert!(
                        on.m.blocks
                            .iter()
                            .any(|(_, b)| *b == super::super::car_id(shaft))
                    );
                    assert_eq!(s.blocks[&cell], shaft);
                });
            },
        );
    }

    #[test]
    fn put_back_stops_the_actors_it_carried() {
        isolated_assembly(
            "glue::trains::carts::tests::put_back_stops_the_actors_it_carried",
            || {
                let (mut s, world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                let cell = [0, 65, 0];
                let visited = [5, 70, 5];
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place(cell, ROLLER);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let mut on =
                        (*payload(&mut s, rider).expect("the roller rides the cart")).clone();
                    // A moving contact that is looking at a redstone contact when it comes apart.
                    let [actor] = on.carried.actors.as_mut_slice() else {
                        panic!("the roller is the one actor it carries");
                    };
                    actor.kind = Kind::Contact;
                    actor.reference = Some(visited);
                    let waiting = || {
                        with_world(|w| w.dims[0].lifts.contact_ticks.clone())
                            .expect("the test world is open")
                    };
                    assert!(waiting().is_empty());
                    put_back(&mut s.level(), rider, nc.pos, on);
                    // The contact it left looks again a tick later (`deactivateLastVisitedContact`).
                    assert!(waiting().iter().any(|&(pos, _)| pos == visited));
                    assert_eq!(s.blocks[&cell], s.state(ROLLER));
                });
            },
        );
    }

    #[test]
    fn assemble_restores_the_blocks_at_the_assembler_when_the_rider_cannot_be_saved() {
        isolated_assembly(
            "glue::trains::carts::tests::assemble_restores_the_blocks_at_the_assembler_when_the_rider_cannot_be_saved",
            || {
                // The cart is no longer on the assembler by the time the assembly looks at it.
                let (mut s, world) =
                    TestServer::with_carts(&[[5.5, 64.0, 3.5]], register_attachments);
                let nc = cart(&s, 0);
                let cell = [0, 65, 0];
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place(cell, STONE);
                with_test_world(world, || {
                    // Without its attachment keys the rider cannot be saved.
                    *KEYS.write().unwrap() = None;
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    assert_eq!(s.removed, [(rider, RemovalReason::Discarded)]);
                    assert_eq!(written(&s), [cell, cell]);
                    assert_eq!(s.blocks[&cell], s.state(STONE));
                    assert!(s.dropped.is_empty());
                });
            },
        );
    }

    #[test]
    fn cart_deployer_acts_on_its_lent_held_record_and_keeps_what_it_ends_with() {
        isolated_assembly(
            "glue::trains::carts::tests::cart_deployer_acts_on_its_lent_held_record_and_keeps_what_it_ends_with",
            || {
                use create_engine::deployer::Deployer;

                let (mut s, world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                let moved = Cart {
                    pos: [1.5, 64.0, 0.5],
                    ..nc.clone()
                };
                let diamond = s
                    .item_key(&Identifier::parse("minecraft:diamond").unwrap())
                    .unwrap();
                let (storage_at, local) = ([0, 2, 0], [0, 1, 0]);
                // As `actors::held_to_nbt` saves a cart's block data: one deployer, empty-handed.
                let saved = |d: Deployer| {
                    Tag::List(vec![Tag::Compound(Compound::from([
                        ("pos".into(), Tag::IntArray(local.to_vec())),
                        ("size".into(), Tag::Int(0)),
                        ("items".into(), Tag::List(Vec::new())),
                        (
                            "held".into(),
                            Tag::Compound(Compound::from([(
                                "deployer".into(),
                                crate::glue::processing::deployers_to_nbt(&[([0; 3], d)]),
                            )])),
                        ),
                    ]))])
                };
                let empty_handed = saved(Deployer::default());
                let mut on = OnCart {
                    change: 0,
                    since: 0,
                    cart: nc.uuid,
                    m: Mounted::placed_at(Vec::new(), Mode::Rotate, Dir::East, 0.0),
                    link: None,
                    storage: vec![(storage_at, vec![ItemStack::new(diamond, 3)].into())],
                    glue: Vec::new(),
                    held: Some(empty_handed.clone()),
                    carried: create_engine::actors::Carried {
                        actors: vec![create_engine::actors::Actor::new(
                            local,
                            Kind::Deployer,
                            Dir::Up,
                            -1,
                        )],
                        ..Default::default()
                    },
                    stall: None,
                    cabins: None,
                };

                with_test_world(world, || {
                    let mut lv = s.level();
                    // Its first tick only places the actor; the second reaches a new block.
                    tick_cart_actors(&mut lv, &nc, &mut on);
                    tick_cart_actors(&mut lv, &moved, &mut on);

                    // The deployer found its record and took one item from the cart's storage.
                    let [(offset, slots)] = on.storage.as_slice() else {
                        panic!("the storage block should still ride: {:?}", on.storage);
                    };
                    assert_eq!(*offset, storage_at);
                    assert_eq!(slots[0].as_ref().map(ItemStack::count), Some(2));
                    // What it ended with was saved back to the cart.
                    assert_ne!(on.held.as_ref(), Some(&empty_handed));
                    // Nothing stays lent once the tick is over.
                    assert!(!actors::has_test_held(0, held_key(nc.uuid)));
                    assert!(actors::lent_back(0, held_key(nc.uuid)).is_empty());

                    // On the next block it still holds the diamond it kept, so it takes no
                    // second one: a deployer that came back empty-handed would take another.
                    let again = Cart {
                        pos: [2.5, 64.0, 0.5],
                        ..nc.clone()
                    };
                    tick_cart_actors(&mut lv, &again, &mut on);
                    let [(_, slots)] = on.storage.as_slice() else {
                        panic!("the storage block should still ride: {:?}", on.storage);
                    };
                    assert_eq!(slots[0].as_ref().map(ItemStack::count), Some(2));
                });
            },
        );
    }

    #[test]
    fn a_cart_keeps_what_an_addons_actor_keeps_and_lends_it_when_controls_turn_it_off() {
        use crate::api::contraptions::{self as api, MovementEvent};
        const BLOCK: &str = "example:digger";
        thread_local! {
            static SEEN: std::cell::RefCell<Vec<(MovementEvent, bool)>> =
                const { std::cell::RefCell::new(Vec::new()) };
        }
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_keeps_what_an_addons_actor_keeps_and_lends_it_when_controls_turn_it_off",
            || {
                let positions = [[0.5, 64.0, 0.5]];
                let (mut s, world) =
                    TestServer::with_extra_states(&positions, &[(BLOCK, 0)], |r| {
                        register_attachments(r);
                        r.block_key(BLOCK);
                        api::register_movement_behaviour(r, BLOCK, |_, c, event| {
                            let kept = !c.data().is_empty();
                            SEEN.with_borrow_mut(|seen| seen.push((event, kept)));
                            c.set_stalled(true);
                            c.set_data(Compound::from([("kept".into(), Tag::Int(1))]));
                        })
                        .unwrap();
                    });
                let nc = cart(&s, 0);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([0, 65, 0], BLOCK);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let mut on = (*payload(&mut s, rider).unwrap()).clone();
                    assert!(on.held.is_none(), "nothing else is carried");
                    tick_cart_actors(&mut s.level(), &nc, &mut on);
                    assert!(on.carried.stalled);
                    tick_cart_actors(&mut s.level(), &nc, &mut on);
                    let held = on.held.clone().expect("its data rides the cart");
                    assert!(save_rider(&mut s, rider, Arc::new(on)));
                    CARTS.with_borrow_mut(|c| {
                        c.known.insert(
                            nc.uuid,
                            Known {
                                dim: 0,
                                entity: nc.entity,
                                rider: Some(rider),
                                pos: nc.pos,
                                prev: nc.pos,
                            },
                        );
                    });
                    let key = [0, 64, 0];
                    actors::debug_controls(&mut s.level(), None, key, Some(None));
                    let off = payload(&mut s, rider).unwrap();
                    assert!(off.carried.actors.iter().all(|a| a.disabled && !a.stall));
                    assert_eq!(off.held.as_ref(), Some(&held), "it keeps its data");
                    assert!(!actors::has_test_held(0, held_key(nc.uuid)));
                    use MovementEvent::{StartMoving, StopMoving, Tick};
                    SEEN.with_borrow(|seen| {
                        assert_eq!(
                            *seen,
                            [
                                (StartMoving, false),
                                (Tick, true),
                                (Tick, true),
                                (StopMoving, true)
                            ]
                        );
                    });
                });
            },
        );
    }

    /// `Contraption.stop` before `addBlocksToWorld`: what an addon's actor hands over as its cart
    /// comes apart goes into the structure's storage.
    #[test]
    fn an_addons_actor_still_reaches_its_carts_storage_as_it_comes_apart() {
        use crate::api::contraptions::{self as api, MovementEvent};
        const BLOCK: &str = "example:digger";
        isolated_assembly(
            "glue::trains::carts::tests::an_addons_actor_still_reaches_its_carts_storage_as_it_comes_apart",
            || {
                let positions = [[0.5, 64.0, 0.5]];
                let (mut s, world) =
                    TestServer::with_extra_states(&positions, &[(BLOCK, 0)], |r| {
                        register_attachments(r);
                        r.block_key(BLOCK);
                        api::register_movement_behaviour(r, BLOCK, |host, c, event| {
                            if event == MovementEvent::StopMoving {
                                let diamond = Identifier::parse("minecraft:diamond").unwrap();
                                let diamond = host.item_key(&diamond).unwrap();
                                c.collect_or_drop(host, ItemStack::new(diamond, 1).unwrap());
                            }
                        })
                        .unwrap();
                    });
                let nc = cart(&s, 0);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([0, 65, 0], BLOCK);
                let diamond = s
                    .item_key(&Identifier::parse("minecraft:diamond").unwrap())
                    .unwrap();
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let mut on = (*payload(&mut s, rider).unwrap()).clone();
                    tick_cart_actors(&mut s.level(), &nc, &mut on);
                    // No block stands for this storage, so all it holds drops at its place.
                    on.storage = vec![([0, 2, 0], vec![ItemStack::new(diamond, 3)].into())];
                    *KEYS.write().unwrap() = None;
                    put_back(&mut s.level(), rider, nc.pos, on);
                    assert_eq!(s.dropped, [([0.5, 66.5, 0.5], 4)]);
                    assert!(actors::lent_back(0, held_key(nc.uuid)).is_empty());
                });
            },
        );
    }

    #[test]
    fn a_save_after_the_logistics_keeps_what_an_interface_moved_out_of_a_carts_storage() {
        isolated_assembly(
            "glue::trains::carts::tests::a_save_after_the_logistics_keeps_what_an_interface_moved_out_of_a_carts_storage",
            || {
                let (mut s, world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([0, 65, 0], STONE);
                let diamond = s
                    .item_key(&Identifier::parse("minecraft:diamond").unwrap())
                    .unwrap();
                let key = held_key(nc.uuid);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let mut on =
                        (*payload(&mut s, rider).expect("the cart carries blocks")).clone();
                    assert!(on.carried.actors.is_empty());
                    on.storage = vec![([0, 2, 0], vec![ItemStack::new(diamond, 3)].into())];
                    let on = Arc::new(on);
                    assert!(save_rider(&mut s, rider, on.clone()));

                    let mut connected = create_engine::psi::Stationary::default();
                    connected.start_transferring_to(key, 1.0);
                    connected.on_content_transferred();
                    with_world(|w| w.dims[0].psis.insert([9, 64, 9], connected));
                    lend_to_interfaces(&mut s.level(), &[on]);
                    let held: u32 = actors::own_stacks(0, key)
                        .iter()
                        .map(ItemStack::count)
                        .sum();
                    assert_eq!(held, 3);

                    // The logistics of the tick take two out of the lent storage.
                    let (offset, mut slots) = actors::lent_back(0, key).remove(0);
                    slots[0] = slots[0].take().and_then(|s| s.shrink(2));
                    actors::lend_storage(0, key, vec![(offset, slots)]);
                    Carts.write_entities(&mut s.level());

                    // A save now, read from the attachment as a reload reads it.
                    let holder = Holder::Entity(rider.id());
                    let keys = keys().unwrap();
                    keys.motion.remove(&mut s, holder).unwrap();
                    let live = keys
                        .payload
                        .get_existing(&mut s, holder, |p| p.cloned())
                        .unwrap()
                        .unwrap();
                    let body = saved_body(&s, &live);
                    keys.payload
                        .set(&mut s, holder, RiderPayload::Saved(body))
                        .unwrap();
                    let saved = payload(&mut s, rider).expect("the saved rider decodes");
                    assert_eq!(
                        saved.storage[0].1[0].as_ref().map(ItemStack::count),
                        Some(1)
                    );
                    assert!(actors::own_stacks(0, key).is_empty());
                    assert!(CARTS.with_borrow(|c| c.lent.is_empty()));
                    assert!(CARTS.with_borrow(|c| c.at_interface.contains_key(&nc.uuid)));
                });
            },
        );
    }

    #[test]
    fn a_saved_stack_is_written_as_the_host_writes_it() {
        let mut host = FakeHost::new();
        let id = Identifier::parse("minecraft:diamond_sword").unwrap();
        host.registries.resolve_items([id.clone()]).unwrap();
        let written = Compound::from([
            ("id".into(), Tag::String("minecraft:diamond_sword".into())),
            ("count".into(), Tag::Int(2)),
            (
                "components".into(),
                Tag::Compound(Compound::from([
                    ("minecraft:damage".into(), Tag::Int(17)),
                    ("minecraft:custom_name".into(), Tag::String("Kept".into())),
                ])),
            ),
        ]);
        let stack = ItemStack::from_nbt(&host, &written).unwrap();
        assert_eq!(stack.damage_component(), Some(17));
        let saved = crate::glue::items::stack_nbt(&stack, "minecraft:diamond_sword");
        assert_eq!(Some(&saved), stack.to_nbt(&host).as_ref());
        assert_eq!(ItemStack::from_nbt(&host, &saved), Some(stack.clone()));
        let plain = ItemStack::new(stack.item(), 5).unwrap();
        assert_eq!(
            Some(crate::glue::items::stack_nbt(
                &plain,
                "minecraft:diamond_sword"
            )),
            plain.to_nbt(&host)
        );
    }

    #[test]
    fn rider_structure_keeps_the_blocks_storage_and_owned_link_without_motion() {
        let mut host = FakeHost::new();
        let id = Identifier::parse("minecraft:diamond").unwrap();
        host.registries.resolve_items([id.clone()]).unwrap();
        let stack = ItemStack::new(host.item_key(&id).unwrap(), 7).unwrap();
        let mut mounted = Mounted::placed_at(vec![([0, 1, 0], 72)], Mode::Rotate, Dir::West, 47.5);
        mounted.turn.pitch = 3.0;
        let on = OnCart {
            change: 0,
            since: 0,
            cart: 12,
            m: mounted,
            link: Some(coupling::Link {
                main: 21,
                connected: 12,
                length: 7.0,
                contraption: true,
            }),
            storage: vec![([0, 1, 0], vec![None, Some(stack.clone())].into())],
            glue: vec![Glue::span([0, 1, 0], [1, 2, 3])],
            held: Some(Tag::List(Vec::new())),
            carried: Default::default(),
            stall: Some(stall([0.25, 0.0, -0.5])),
            cabins: Some(Tag::List(vec![Tag::Int(4)])),
        };
        let body = encode_payload(
            &on,
            |id| {
                assert_eq!(id, 72);
                Some("minecraft:oak_planks".to_owned())
            },
            |item| Some(item.name(&host)),
        );
        assert_eq!(get(&body, "Cart"), Some(&Tag::IntArray(vec![0, 0, 0, 12])));
        assert_eq!(get(&body, "Main"), Some(&Tag::IntArray(vec![0, 0, 0, 21])));
        assert_eq!(
            get(&body, "InitialOrientation"),
            Some(&Tag::String("WEST".into()))
        );
        assert!(!body.contains_key(&"Yaw".into()));
        let ctx = CodecContext::empty();
        let encoded = encode_motion(&RiderMotion::Live(Arc::new(on.clone())), &ctx)
            .unwrap()
            .unwrap();
        assert_eq!(
            encoded,
            Compound::from([("Yaw".into(), Tag::Float(47.5f32.to_bits()))])
        );
        assert!(matches!(
            decode_motion(&encoded, &ctx),
            Ok(RiderMotion::Saved(47.5))
        ));
        let state = |name: &str| (name == "minecraft:oak_planks").then_some(63);
        let decoded = decode_payload(&host, &body, state).unwrap();
        assert_eq!(decoded.m.blocks, vec![([0, 1, 0], 63)]);
        assert_eq!(decoded.m.initial, Dir::West);
        assert!(decoded.m.placed);
        assert_eq!(decoded.cart, 12);
        assert_eq!(decoded.link, on.link);
        assert_eq!(
            decoded.storage,
            vec![([0, 1, 0], vec![None, Some(stack)].into())]
        );
        assert_eq!(decoded.glue, on.glue);
        assert_eq!(decoded.held, on.held);
        assert_eq!(decoded.cabins, on.cabins, "what its bearings hold");
        assert_eq!(decoded.stall, on.stall, "a stalled cart's motion is kept");
        let mut wrong_rider = body.clone();
        wrong_rider.insert("Cart".into(), Tag::IntArray(vec![0, 0, 0, 25]));
        assert!(decode_payload(&host, &wrong_rider, state).is_none());
        let mut incomplete = body;
        incomplete.remove(&"Connected".into());
        assert!(decode_payload(&host, &incomplete, state).is_none());
    }

    #[test]
    fn only_ordinary_old_level_links_are_reloaded() {
        let mut tag = Compound::from([
            ("Main".into(), Tag::IntArray(vec![0, 0, 0, 21])),
            ("Connected".into(), Tag::IntArray(vec![0, 0, 0, 12])),
            ("Length".into(), Tag::Double(7.0f64.to_bits())),
            ("Contraption".into(), Tag::IntArray(vec![0])),
        ]);
        let link = coupling::Link {
            main: 21,
            connected: 12,
            length: 7.0,
            contraption: false,
        };
        assert_eq!(read_link(&tag, None), Some(link));
        tag.insert("Contraption".into(), Tag::IntArray(vec![1]));
        assert!(read_link(&tag, None).is_none());
        assert_eq!(
            read_link(&tag, Some(12)),
            Some(coupling::Link {
                contraption: true,
                ..link
            })
        );
        assert!(read_link(&tag, Some(23)).is_none());
        tag.insert("Length".into(), Tag::Double(f64::NAN.to_bits()));
        assert!(read_link(&tag, Some(12)).is_none());
    }

    /// Follows `nc`, as one that came into its level.
    fn follow_cart(nc: &Cart) {
        CARTS.with_borrow_mut(|c| {
            c.known.insert(
                nc.uuid,
                Known {
                    dim: 0,
                    entity: nc.entity,
                    rider: None,
                    pos: nc.pos,
                    prev: nc.pos,
                },
            );
        });
    }

    /// Couples two of the fake level's carts and follows both, as a link made with a coupling.
    fn couple(a: &Cart, b: &Cart, distance: f64) {
        CARTS.with_borrow_mut(|c| {
            c.couplings
                .try_couple(a.uuid, b.uuid, distance, 32, false, |_| true)
                .unwrap();
        });
        for nc in [a, b] {
            follow_cart(nc);
        }
    }

    #[test]
    fn breaking_a_coupled_cart_drops_one_coupling_halfway_and_frees_both_neighbours() {
        let positions = [[1.5, 64.0, 0.5], [4.5, 64.0, 0.5], [7.5, 64.0, 0.5]];
        let (mut s, world) = TestServer::with_carts(&positions, |_| {});
        let carts: Vec<Cart> = (0..3).map(|i| cart(&s, i)).collect();
        with_test_world(world, || {
            couple(&carts[0], &carts[1], 3.0);
            couple(&carts[1], &carts[2], 3.0);
            let middle = carts[1].entity.id();
            cart_left(&mut s.level(), middle);
            assert_eq!(
                s.dropped_items,
                [
                    ([6.0, 64.0, 0.5], "create:minecart_coupling".to_owned()),
                    ([3.0, 64.0, 0.5], "create:minecart_coupling".to_owned()),
                ]
            );
            assert!(CARTS.with_borrow(|c| c.couplings.is_empty()));
            assert!(!CARTS.with_borrow(|c| c.known.contains_key(&carts[1].uuid)));
            // The same removal heard again drops nothing more.
            cart_left(&mut s.level(), middle);
            assert_eq!(s.dropped_items.len(), 2);
        });
    }

    #[test]
    fn two_coupled_carts_broken_in_one_tick_drop_one_coupling() {
        let positions = [[1.5, 64.0, 0.5], [4.5, 64.0, 0.5]];
        let (mut s, world) = TestServer::with_carts(&positions, |_| {});
        let carts: Vec<Cart> = (0..2).map(|i| cart(&s, i)).collect();
        with_test_world(world, || {
            couple(&carts[0], &carts[1], 3.0);
            cart_left(&mut s.level(), carts[0].entity.id());
            cart_left(&mut s.level(), carts[1].entity.id());
            assert_eq!(
                s.dropped_items,
                [([3.0, 64.0, 0.5], "create:minecart_coupling".to_owned())]
            );
            assert!(CARTS.with_borrow(|c| c.couplings.is_empty()));
        });
    }

    #[test]
    fn coupled_carts_that_went_through_a_portal_are_not_taken_back_at_once() {
        let positions = [[1.5, 64.0, 0.5], [4.5, 64.0, 0.5], [9.5, 64.0, 0.5]];
        let (mut s, world) = TestServer::with_carts(&positions, |_| {});
        let carts: Vec<Cart> = (0..3).map(|i| cart(&s, i)).collect();
        with_test_world(world, || {
            couple(&carts[0], &carts[1], 3.0);
            cart_left(&mut s.level(), carts[0].entity.id());
            cart_left(&mut s.level(), carts[1].entity.id());
            for nc in &carts {
                cart_joined(0, nc.uuid, nc.entity, nc.pos);
            }
            for _ in 0..coupling::THROUGH_PORTAL + 5 {
                level_tick(&mut s.level());
            }
            // The third had no coupling.
            for nc in &carts[..2] {
                let told: Vec<i32> = s
                    .portal_waits
                    .iter()
                    .filter(|(cart, _)| *cart == nc.entity)
                    .map(|(_, ticks)| *ticks)
                    .collect();
                assert_eq!(told, [10; 60]);
            }
            assert_eq!(s.portal_waits.len(), 120);
            assert!(CARTS.with_borrow(|c| c.parted.is_empty() && c.arrived.is_empty()));
        });
    }

    #[test]
    fn a_cart_that_only_unloaded_or_left_a_stopping_server_keeps_its_coupling() {
        let positions = [[1.5, 64.0, 0.5], [20.5, 64.0, 0.5]];
        let (mut s, world) = TestServer::with_carts(&positions, |_| {});
        let carts: Vec<Cart> = (0..2).map(|i| cart(&s, i)).collect();
        with_test_world(world, || {
            couple(&carts[0], &carts[1], 19.0);
            // The far cart's chunk unloads: it leaves, but its coupling stays on both sides.
            s.unloaded.insert([1, 0]);
            cart_left(&mut s.level(), carts[1].entity.id());
            assert!(s.dropped_items.is_empty());
            assert_eq!(
                CARTS.with_borrow(|c| c.couplings.pairs()),
                vec![(1, 2, 19.0f32)]
            );
            assert!(!CARTS.with_borrow(|c| c.known.contains_key(&carts[1].uuid)));
            // So does one that leaves with the player riding it.
            const PLAYER: u128 = 7;
            s.join(PLAYER);
            let rider = s.player(PLAYER).unwrap().entity();
            s.mounted = Some((rider, carts[0].entity));
            rider_logged_out(&mut s, PLAYER);
            cart_left(&mut s.level(), carts[0].entity.id());
            assert!(s.dropped_items.is_empty());
            assert_eq!(
                CARTS.with_borrow(|c| c.couplings.pairs()),
                vec![(1, 2, 19.0f32)]
            );
            follow_cart(&carts[0]);
            // The server stopping takes every cart with it, none of them removed.
            CARTS.with_borrow_mut(|c| c.closing = true);
            cart_left(&mut s.level(), carts[0].entity.id());
            assert!(s.dropped_items.is_empty());
            assert_eq!(
                CARTS.with_borrow(|c| c.couplings.pairs()),
                vec![(1, 2, 19.0f32)]
            );
        });
    }

    #[test]
    fn a_cart_held_still_for_its_missing_partner_goes_on_when_the_coupling_goes() {
        let positions = [[1.5, 64.0, 0.5], [20.5, 64.0, 0.5]];
        let (mut s, world) = TestServer::with_carts(&positions, |_| {});
        let near = Cart {
            velocity: [0.3, 0.0, 0.0],
            ..cart(&s, 0)
        };
        let far = cart(&s, 1);
        with_test_world(world, || {
            couple(&near, &far, 19.0);
            let mut here = HashMap::new();
            here.insert(near.uuid, near.clone());
            s.velocity = near.velocity;
            // The far cart is not here: the near one waits, its motion kept on the side.
            tick_couplings(&mut s.level(), &here, &[]);
            assert_eq!(
                CARTS.with_borrow(|c| c.stalled.get(&near.uuid).map(|s| s.motion)),
                Some([0.3, 0.0, 0.0])
            );
            assert_eq!(s.motions.last().map(|(_, m)| *m), Some([0.0; 3]));
            // Pushed since, it stands again before its own tick.
            pin_stalled(&mut s.level(), &here, &[]);
            s.motions.clear();
            let dim = s.level().dim;
            hold_stalled(&mut s, dim);
            assert_eq!(s.motions, [(near.entity, [0.0; 3])]);
            assert!(holds(near.entity.id()) && !holds(far.entity.id()));
            // Another level ticking holds none of this one's carts.
            hold_stalled(&mut s, dim + 1);
            assert!(!holds(near.entity.id()));
            // The coupling goes: it rolls on at the motion it had.
            CARTS.with_borrow_mut(|c| {
                c.couplings.killed(far.uuid);
                c.known.remove(&far.uuid);
            });
            tick_couplings(&mut s.level(), &here, &[]);
            assert_eq!(s.motions.last().map(|(_, m)| *m), Some([0.3, 0.0, 0.0]));
            assert!(CARTS.with_borrow(|c| c.stalled.is_empty()));
            pin_stalled(&mut s.level(), &here, &[]);
            s.motions.clear();
            hold_stalled(&mut s, dim);
            assert!(s.motions.is_empty(), "free again");
            assert!(!holds(near.entity.id()));
        });
    }

    #[test]
    fn a_level_whose_carts_are_all_gone_holds_none_still() {
        let positions = [[1.5, 64.0, 0.5], [21.5, 64.0, 0.5]];
        let (mut s, world) = TestServer::with_carts(&positions, |_| {});
        let near = Cart {
            velocity: [0.3, 0.0, 0.0],
            ..cart(&s, 0)
        };
        let far = cart(&s, 1);
        with_test_world(world, || {
            couple(&near, &far, 19.0);
            let here = HashMap::from([(near.uuid, near.clone())]);
            tick_couplings(&mut s.level(), &here, &[]);
            pin_stalled(&mut s.level(), &here, &[]);
            let dim = s.level().dim;
            hold_stalled(&mut s, dim);
            assert!(holds(near.entity.id()));
            killed_cart(&mut s.level(), far.uuid, far.pos);
            killed_cart(&mut s.level(), near.uuid, near.pos);
            assert!(CARTS.with_borrow(State::idle));
            level_tick(&mut s.level());
            assert!(!holds(near.entity.id()));
            assert!(CARTS.with_borrow(|c| c.pinned.is_empty()));
        });
    }

    #[test]
    fn a_cart_stands_while_its_drill_digs_and_goes_on_at_the_motion_it_had() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_stands_while_its_drill_digs_and_goes_on_at_the_motion_it_had",
            || {
                let (mut s, world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let first = cart(&s, 0);
                let at = |x: f64| Cart {
                    pos: [x, 64.0, 0.5],
                    velocity: [0.4, 0.0, 0.0],
                    ..first.clone()
                };
                let around = || {
                    (-3..6)
                        .flat_map(|x| (63..68).flat_map(move |y| (-3..4).map(move |z| [x, y, z])))
                };
                for p in around() {
                    s.place(p, STONE);
                }
                let mut on = OnCart {
                    change: 0,
                    since: 0,
                    cart: at(0.5).uuid,
                    m: Mounted::placed_at(Vec::new(), Mode::Rotate, Dir::East, 0.0),
                    link: None,
                    storage: Vec::new(),
                    glue: Vec::new(),
                    held: None,
                    carried: create_engine::actors::Carried {
                        actors: vec![create_engine::actors::Actor::new(
                            [0, 1, 0],
                            Kind::Drill,
                            Dir::East,
                            -1,
                        )],
                        ..Default::default()
                    },
                    stall: None,
                    cabins: None,
                };
                with_test_world(world, || {
                    let tick = |lv: &mut ServerLevel<'_>, nc: &Cart, on: &mut OnCart| {
                        tick_cart_actors(lv, nc, on);
                        stall_for_actors(lv, nc, on)
                    };
                    let still = Cart {
                        velocity: [0.0; 3],
                        ..at(1.5)
                    };
                    {
                        let mut lv = s.level();
                        assert_eq!(tick(&mut lv, &at(0.5), &mut on), None);
                        // The drill reaches stone: the cart stands, its motion kept.
                        assert_eq!(tick(&mut lv, &at(1.5), &mut on), Some([0.0; 3]));
                        assert_eq!(on.stall.map(|s| s.motion), Some([0.4, 0.0, 0.0]));
                        assert_eq!(tick(&mut lv, &still, &mut on), Some([0.0; 3]));
                    }
                    // The stone is gone: it goes on as it went.
                    for p in around() {
                        s.place(p, AIR);
                    }
                    let mut lv = s.level();
                    let mut freed = None;
                    for _ in 0..40 {
                        freed = tick(&mut lv, &still, &mut on);
                        if on.stall.is_none() {
                            break;
                        }
                    }
                    assert_eq!(freed, Some([0.4, 0.0, 0.0]));
                    assert_eq!(on.stall, None);
                });
            },
        );
    }

    /// `CartAssemblerBlockEntity.disassemble` leaves `StallData` on the cart: it stands there, turned
    /// as it was, until a contraption that doesn't hold it rides it.
    #[test]
    fn a_held_cart_taken_apart_stands_until_the_next_contraption_lets_it_go() {
        isolated_assembly(
            "glue::trains::carts::tests::a_held_cart_taken_apart_stands_until_the_next_contraption_lets_it_go",
            || {
                let (mut s, world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([0, 65, 0], ROLLER);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.unwrap();
                    let mut on = (*payload(&mut s, rider).unwrap()).clone();
                    assert_eq!(on.stall, None);
                    on.stall = Some(stall([0.4, 0.0, 0.0]));
                    put_back(&mut s.level(), rider, nc.pos, on);
                    let here = HashMap::from([(nc.uuid, nc.clone())]);
                    follow_cart(&nc);
                    tick_couplings(&mut s.level(), &here, &[]);
                    pin_stalled(&mut s.level(), &here, &[]);
                    assert!(
                        s.motions.iter().all(|(_, m)| *m == [0.0; 3]),
                        "{:?}",
                        s.motions
                    );
                    let pinned = CARTS.with_borrow(|c| c.pinned.clone());
                    assert_eq!(pinned[&0][&nc.entity.id()], Some([90.0, 5.0]));
                    // The world closes and opens.
                    save(&s.level());
                    CARTS.with_borrow_mut(|c| c.left.clear());
                    load(&mut s.level());

                    s.place(ASSEMBLER_POS, ASSEMBLER);
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.unwrap();
                    let mut on = (*payload(&mut s, rider).unwrap()).clone();
                    assert!(CARTS.with_borrow(|c| c.left.is_empty()));
                    let given = stall_for_actors(&mut s.level(), &nc, &mut on);
                    assert_eq!((given, on.stall), (Some([0.4, 0.0, 0.0]), None));
                });
            },
        );
    }

    #[test]
    fn a_command_block_s_coupling_costs_no_item_and_lasts_through_a_save() {
        isolated_assembly(
            "glue::trains::carts::tests::a_command_block_s_coupling_costs_no_item_and_lasts_through_a_save",
            || {
                let positions = [[1.5, 64.0, 0.5], [4.5, 64.0, 0.5], [7.5, 64.0, 0.5]];
                let (mut s, world) = TestServer::with_carts(&positions, register_attachments);
                let e: Vec<EntityRef> = s.carts.iter().map(|c| c.entity).collect();
                let of = |s: &mut TestServer, i: usize| couplings_of(&mut s.level(), e[i]);
                with_test_world(world, || {
                    CARTS.with_borrow_mut(|c| c.loaded = true);
                    command_couple(&mut s.level(), None, e[0], e[1]);
                    command_couple(&mut s.level(), None, e[1], e[2]);
                    assert_eq!((of(&mut s, 0), of(&mut s, 1).len()), (vec![2], 2));
                    save(&s.level());
                    CARTS.with_borrow_mut(|c| c.couplings = Couplings::default());
                    load(&mut s.level());
                    assert_eq!((of(&mut s, 0), of(&mut s, 1).len()), (vec![2], 2));
                    uncouple(&mut s.level(), e[2], &[2]);
                    assert_eq!((of(&mut s, 1), of(&mut s, 2)), (vec![1], vec![]));
                    cart_left(&mut s.level(), e[0].id());
                    assert!(of(&mut s, 1).is_empty());
                    assert!(s.dropped_items.is_empty(), "{:?}", s.dropped_items);
                });
            },
        );
    }

    /// Killed after the players who paid for couplings left, and no save since.
    #[test]
    fn a_coupling_is_saved_as_the_last_player_who_paid_for_one_is() {
        isolated_assembly(
            "glue::trains::carts::tests::a_coupling_is_saved_as_the_last_player_who_paid_for_one_is",
            || {
                let positions = [[1.5, 64.0, 0.5], [4.5, 64.0, 0.5]];
                let (mut s, world) = TestServer::with_carts(&positions, register_attachments);
                let e: Vec<EntityRef> = s.carts.iter().map(|c| c.entity).collect();
                with_test_world(world, || {
                    CARTS.with_borrow_mut(|c| c.loaded = true);
                    command_couple(&mut s.level(), None, e[0], e[1]);
                    CARTS.with_borrow_mut(|c| c.paying = HashSet::from([7, 8]));
                    for (player, saved) in [(9, false), (7, false), (8, true)] {
                        Carts.player_saved(&mut s, player);
                        let data = SAVED.load(&mut s.level()).unwrap();
                        assert_eq!(data.is_some(), saved, "{player}");
                    }
                });
            },
        );
    }

    /// `MinecartController.serializeNBT` keeps `InternalStallData` with the motion, yaw and pitch.
    #[test]
    fn what_a_coupling_holds_is_saved_with_its_motion_and_turn() {
        isolated_assembly(
            "glue::trains::carts::tests::what_a_coupling_holds_is_saved_with_its_motion_and_turn",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register_attachments);
                with_test_world(world, || {
                    let held = HashMap::from([
                        (7, stall([0.3, 0.0, 0.1])),
                        (
                            9,
                            Stall {
                                motion: [0.0; 3],
                                turn: None,
                            },
                        ),
                    ]);
                    CARTS.with_borrow_mut(|c| {
                        c.stalled = held.clone();
                        c.dirty = true;
                    });
                    save(&s.level());
                    CARTS.with_borrow_mut(|c| c.stalled.clear());
                    load(&mut s.level());
                    assert_eq!(CARTS.with_borrow(|c| c.stalled.clone()), held);
                });
            },
        );
    }

    /// `OrientedContraptionEntity.tickContraption`: in `ROTATE_PAUSED` its working blocks wait while
    /// it turns.
    #[test]
    fn working_blocks_wait_while_their_cart_turns_only_in_the_paused_mode() {
        isolated_assembly(
            "glue::trains::carts::tests::working_blocks_wait_while_their_cart_turns_only_in_the_paused_mode",
            || {
                for (mode, waits) in [(Mode::Rotate, false), (Mode::RotatePaused, true)] {
                    let (mut s, world) =
                        TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                    let nc = cart(&s, 0);
                    s.place(ASSEMBLER_POS, ASSEMBLER);
                    s.place([0, 65, 0], ROLLER);
                    with_test_world(world, || {
                        assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                        let rider = s.rider.unwrap();
                        follow_cart(&nc);
                        CARTS.with_borrow_mut(|c| {
                            c.known.get_mut(&nc.uuid).unwrap().rider = Some(rider)
                        });
                        let mut on = (*payload(&mut s, rider).unwrap()).clone();
                        on.m.mode = mode;
                        assert!(save_rider(&mut s, rider, Arc::new(on)));
                        s.place(ASSEMBLER_POS, AIR);
                        let mut worked = |velocity| {
                            let nc = Cart {
                                velocity,
                                ..nc.clone()
                            };
                            let here = HashMap::from([(nc.uuid, nc)]);
                            let live = tick_mounted(&mut s.level(), &here);
                            live[0].carried.actors[0].position.is_some()
                        };
                        assert_eq!((0..5).any(|_| worked([0.0, 0.0, 0.3])), !waits, "{mode:?}");
                        assert!(
                            (0..60).any(|_| worked([0.0, 0.0, 0.3])),
                            "{mode:?}: it has turned"
                        );
                    });
                    CARTS.with_borrow_mut(|c| *c = State::default());
                }
            },
        );
    }

    #[test]
    fn a_coupled_cart_waits_while_its_partners_actors_hold_it() {
        let positions = [[1.5, 64.0, 0.5], [4.5, 64.0, 0.5]];
        let (mut s, world) = TestServer::with_carts(&positions, |_| {});
        let held = cart(&s, 0);
        let other = cart(&s, 1);
        with_test_world(world, || {
            couple(&held, &other, 3.0);
            let mut here = HashMap::new();
            here.insert(held.uuid, held.clone());
            here.insert(other.uuid, other.clone());
            let rider = |stall| {
                Arc::new(OnCart {
                    change: 0,
                    since: 0,
                    cart: held.uuid,
                    m: Mounted::placed_at(Vec::new(), Mode::Rotate, Dir::East, 0.0),
                    link: None,
                    storage: Vec::new(),
                    glue: Vec::new(),
                    held: None,
                    carried: Default::default(),
                    stall,
                    cabins: None,
                })
            };
            s.velocity = [0.3, 0.0, 0.0];
            tick_couplings(
                &mut s.level(),
                &here,
                &[rider(Some(stall([0.3, 0.0, 0.0])))],
            );
            assert_eq!(
                CARTS.with_borrow(|c| c.stalled.get(&other.uuid).map(|s| s.motion)),
                Some([0.3, 0.0, 0.0])
            );
            assert!(s.motions.contains(&(other.entity, [0.0; 3])));
            // Its partner's actors let go: it goes on.
            s.motions.clear();
            tick_couplings(&mut s.level(), &here, &[rider(None)]);
            assert!(CARTS.with_borrow(|c| c.stalled.is_empty()));
            assert_eq!(
                s.motions
                    .iter()
                    .find(|(e, _)| *e == other.entity)
                    .map(|m| m.1),
                Some([0.3, 0.0, 0.0])
            );
        });
    }

    #[test]
    fn a_contraptions_coupling_goes_without_an_item() {
        isolated_assembly(
            "glue::trains::carts::tests::a_contraptions_coupling_goes_without_an_item",
            || {
                let positions = [[0.25, 64.0, 0.5], [2.75, 64.0, 0.5]];
                let (mut s, world) = TestServer::with_carts(&positions, register_attachments);
                let head = cart(&s, 0);
                let tail = cart(&s, 1);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([0, 65, 0], STONE);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &head);
                    let rider = s.rider.expect("the assembler makes a rider");
                    // A contraption's coupling spends no coupling item: its link rides the
                    // contraption, and only that side has to let go.
                    let link = prepare_coupling(&mut s.level(), head.uuid, tail.uuid, 2.0, true)
                        .unwrap()
                        .apply(&mut s);
                    let mut on = (*payload(&mut s, rider).unwrap()).clone();
                    on.link = Some(link);
                    assert!(save_rider(&mut s, rider, Arc::new(on)));
                    CARTS.with_borrow_mut(|c| {
                        c.known.insert(
                            tail.uuid,
                            Known {
                                dim: 0,
                                entity: tail.entity,
                                rider: None,
                                pos: tail.pos,
                                prev: tail.pos,
                            },
                        );
                    });
                    cart_left(&mut s.level(), tail.entity.id());
                    assert!(
                        s.dropped_items.is_empty(),
                        "a contraption's coupling drops no item"
                    );
                    assert!(CARTS.with_borrow(|c| c.couplings.is_empty()));
                    // The structure on the cart that is left goes back into the world.
                    assert_eq!(s.blocks.get(&[0, 65, 0]), Some(&s.state(STONE)));
                });
            },
        );
    }

    #[test]
    fn a_partial_drop_delivery_keeps_only_the_refused_stack_on_reopen() {
        let vault = PendingDrop {
            pos: [3, 72, -3],
            stack: Compound::from([
                ("id".into(), Tag::String("create:item_vault".into())),
                ("count".into(), Tag::Int(1)),
            ]),
        };
        let gold = PendingDrop {
            pos: [4, 72, -3],
            stack: Compound::from([
                ("id".into(), Tag::String("minecraft:gold_ingot".into())),
                ("count".into(), Tag::Int(7)),
            ]),
        };
        let left = unjoined_drops(&[vault, gold.clone()], |drop| drop.pos[0] == 3);
        assert_eq!(left, vec![gold.clone()]);
        let ctx = CodecContext::empty();
        let saved = encode_drops(&left, &ctx).unwrap().unwrap();
        let reopened = decode_drops(&saved, &ctx).unwrap();
        assert_eq!(reopened, vec![gold]);
        assert!(unjoined_drops(&reopened, |_| true).is_empty());
    }

    /// The game leaves out what is nested deeper, of what is attached to an entity, as it reads it.
    #[test]
    fn a_cart_s_structure_and_its_drops_are_saved_with_boxes_in_boxes() {
        use crate::glue::nested::tests::{boxes, is_shallow};
        let ctx = CodecContext::empty();
        for n in [1, 6, 60, 126] {
            let held = Tag::List(vec![Tag::Compound(boxes(n))]);
            let data = Compound::from([("Storage".into(), held)]);
            let saved = encode_rider(&RiderPayload::Saved(data.clone()), &ctx);
            let saved = saved.unwrap().unwrap();
            assert!(is_shallow(&saved), "{n}");
            let Ok(RiderPayload::Saved(back)) = decode_rider(&saved, &ctx) else {
                panic!("{n}");
            };
            assert!(back == data, "{n}");
            let drops = vec![PendingDrop {
                pos: [3, 72, -3],
                stack: boxes(n),
            }];
            let saved = encode_drops(&drops, &ctx).unwrap().unwrap();
            assert!(is_shallow(&saved), "{n}");
            assert!(decode_drops(&saved, &ctx).unwrap() == drops, "{n}");
        }
    }

    #[test]
    fn a_chest_cart_slot_loses_what_the_actors_used_and_gains_what_they_added() {
        let mut host = FakeHost::new();
        let ids = ["minecraft:diamond", "minecraft:coal"].map(|id| Identifier::parse(id).unwrap());
        host.registries.resolve_items(ids.clone()).unwrap();
        let [diamond, coal] = ids.map(|id| host.item_key(&id).unwrap());
        let stack = |item, count| ItemStack::new(item, count).unwrap();
        let five = stack(diamond, 5);
        let used = (Some(stack(diamond, 3)), None);
        assert_eq!(net_change(Some(&five), Some(&stack(diamond, 2))), used);
        assert_eq!(net_change(Some(&five), None), (Some(five.clone()), None));
        let added = (None, Some(stack(diamond, 3)));
        assert_eq!(net_change(Some(&stack(diamond, 2)), Some(&five)), added);
        assert_eq!(net_change(None, Some(&five)), (None, Some(five.clone())));
        assert_eq!(net_change(Some(&five), Some(&five)), (None, None));
        assert_eq!(net_change(None, None), (None, None));
        // A different stack in the slot takes the old one out whole and puts the new one in.
        assert_eq!(
            net_change(Some(&five), Some(&stack(coal, 2))),
            (Some(five.clone()), Some(stack(coal, 2)))
        );
    }

    #[test]
    fn a_furnace_cart_burns_one_coal_from_the_storage_and_is_handed_its_fuel() {
        isolated_assembly(
            "glue::trains::carts::tests::a_furnace_cart_burns_one_coal_from_the_storage_and_is_handed_its_fuel",
            || {
                let (mut s, world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let coal = s.item_key(&Identifier::parse(COAL).unwrap()).unwrap();
                let furnace = Cart {
                    kind: "minecraft:furnace_minecart".to_owned(),
                    ..cart(&s, 0)
                };
                let mut on = OnCart {
                    change: 0,
                    since: 0,
                    cart: furnace.uuid,
                    m: Mounted::placed_at(Vec::new(), Mode::Rotate, Dir::East, 0.0),
                    link: None,
                    storage: vec![([0, 1, 0], vec![ItemStack::new(coal, 2), None].into())],
                    glue: Vec::new(),
                    held: None,
                    carried: Default::default(),
                    stall: None,
                    cabins: None,
                };
                with_test_world(world, || {
                    let mut lv = s.level();
                    // The coal leaves the storage one at a time; the fuel is the caller's to set.
                    assert_eq!(fuel_furnace(&mut lv, &furnace, &mut on), Some(3600));
                    assert_eq!(on.storage[0].1[0].as_ref().map(ItemStack::count), Some(1));
                    assert_eq!(fuel_furnace(&mut lv, &furnace, &mut on), Some(3600));
                    assert_eq!(on.storage[0].1[0], None);
                    assert_eq!(fuel_furnace(&mut lv, &furnace, &mut on), None);
                    // A cart with fuel enough burns nothing.
                    on.storage[0].1[1] = ItemStack::new(coal, 1);
                    let lit = Cart {
                        fuel: 5,
                        ..furnace.clone()
                    };
                    assert_eq!(fuel_furnace(&mut lv, &lit, &mut on), None);
                    assert_eq!(on.storage[0].1[1].as_ref().map(ItemStack::count), Some(1));
                    // A depot's coal burns too, once the storage blocks have none.
                    on.held = Some(
                        crate::glue::contraptions::actors::saved_depot_crate_and_tank(
                            &*lv.host,
                            &ItemStack::new(coal, 2).unwrap(),
                        ),
                    );
                    for fuel in [Some(3600), Some(3600), Some(3600), None] {
                        assert_eq!(fuel_furnace(&mut lv, &furnace, &mut on), fuel);
                    }
                    assert_eq!(on.storage[0].1[1], None);
                });
            },
        );
    }

    /// A depot's coal first, then an addon's, which is taken only with the fuel set.
    #[test]
    fn a_furnace_cart_burns_a_depots_coal_before_an_addons() {
        use crate::glue::contraptions::mounted_items::tests as chest;
        chest::with_chest(
            "glue::trains::carts::tests::a_furnace_cart_burns_a_depots_coal_before_an_addons",
            |s| {
                let nc = Cart {
                    kind: "minecraft:furnace_minecart".to_owned(),
                    ..cart(s, 0)
                };
                let (key, coal) = (held_key(nc.uuid), s.stack(COAL, 1));
                chest::take_with_depot(s, key, &coal, false);
                chest::fill([Some(s.stack(COAL, 3)), None]);
                let mut on = OnCart {
                    change: 0,
                    since: 0,
                    cart: nc.uuid,
                    m: Mounted::placed_at(Vec::new(), Mode::Rotate, Dir::East, 0.0),
                    link: None,
                    storage: Vec::new(),
                    glue: Vec::new(),
                    held: crate::glue::contraptions::actors::held_to_nbt(&s.level(), key),
                    carried: Default::default(),
                    stall: None,
                    cabins: None,
                };
                for (cart_fuel, answer, left, fuel) in [
                    (Some(0), Some(3600), 3, Some(0)),
                    (None, None, 3, None),
                    (Some(0), None, 2, Some(3600)),
                ] {
                    s.furnace_fuel = cart_fuel;
                    assert_eq!(fuel_furnace(&mut s.level(), &nc, &mut on), answer);
                    assert_eq!((chest::counts(1)[0], s.furnace_fuel), (left, fuel));
                }
            },
        );
    }

    #[test]
    fn a_creative_crates_coal_fuels_its_furnace_cart() {
        isolated_assembly(
            "glue::trains::carts::tests::a_creative_crates_coal_fuels_its_furnace_cart",
            || {
                let (mut s, world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = Cart {
                    kind: "minecraft:furnace_minecart".to_owned(),
                    ..cart(&s, 0)
                };
                s.furnace_fuel = Some(0);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([0, 65, 0], STONE);
                let held = crate::glue::contraptions::actors::saved_crate(&s, COAL);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.unwrap();
                    follow_cart(&nc);
                    CARTS.with_borrow_mut(|c| {
                        c.known.get_mut(&nc.uuid).unwrap().rider = Some(rider)
                    });
                    let mut on = (*payload(&mut s, rider).unwrap()).clone();
                    on.held = Some(held);
                    assert!(save_rider(&mut s, rider, Arc::new(on)));
                    s.place(ASSEMBLER_POS, AIR);
                    let here = HashMap::from([(nc.uuid, nc.clone())]);
                    // Nothing else of it changes by the later ticks.
                    for n in 1..=3 {
                        tick_mounted(&mut s.level(), &here);
                        assert_eq!(s.fuelled, vec![(nc.entity, 3600); n]);
                    }
                });
            },
        );
    }

    /// The coal of an addon's storage gives its cart fuel, one at a time, and stays when the cart
    /// takes no fuel.
    #[test]
    fn a_ticking_furnace_cart_is_fuelled_from_a_storage_an_addon_keeps() {
        use crate::glue::contraptions::mounted_items::tests as chest;
        chest::with_chest(
            "glue::trains::carts::tests::a_ticking_furnace_cart_is_fuelled_from_a_storage_an_addon_keeps",
            |s| {
                let nc = Cart {
                    kind: "minecraft:furnace_minecart".to_owned(),
                    ..cart(s, 0)
                };
                s.place(ASSEMBLER_POS, ASSEMBLER);
                chest::place_chest(s, [0, 65, 0]);
                assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                let rider = s.rider.unwrap();
                follow_cart(&nc);
                CARTS.with_borrow_mut(|c| c.known.get_mut(&nc.uuid).unwrap().rider = Some(rider));
                s.place(ASSEMBLER_POS, AIR);
                chest::fill([
                    Some(s.stack(COAL, 3)),
                    Some(s.stack("minecraft:diamond", 1)),
                ]);
                for (fuel, burnt) in [(None, 0), (Some(0), 1)] {
                    s.furnace_fuel = fuel;
                    let here = HashMap::from([(nc.uuid, nc.clone())]);
                    tick_mounted(&mut s.level(), &here);
                    let gave = s.furnace_fuel.unwrap_or(0);
                    assert_eq!(
                        (chest::counts(1)[0], gave),
                        (3 - burnt, 3600 * burnt as i32)
                    );
                }
            },
        );
    }

    #[test]
    fn nothing_is_marked_saved_or_read_while_the_world_s_folder_is_unavailable() {
        isolated_assembly(
            "glue::trains::carts::tests::nothing_is_marked_saved_or_read_while_the_world_s_folder_is_unavailable",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register_attachments);
                with_test_world(world, || {
                    CARTS.with_borrow_mut(|c| c.dirty = true);
                    let folder = s.world.take();
                    load(&mut s.level());
                    save(&s.level());
                    CARTS.with_borrow(|c| {
                        assert!(!c.loaded, "an unread level must be read again");
                        assert!(c.dirty, "an unsaved level must be saved again");
                    });
                    s.world = folder;
                    save(&s.level());
                    CARTS.with_borrow(|c| assert!(!c.dirty));
                    assert!(SAVED.load(&mut s.level()).unwrap().is_some());
                    load(&mut s.level());
                    CARTS.with_borrow(|c| assert!(c.loaded));
                });
            },
        );
    }

    #[test]
    fn put_back_drops_the_items_and_removes_the_rider_when_it_cannot_keep_them() {
        isolated_assembly(
            "glue::trains::carts::tests::put_back_drops_the_items_and_removes_the_rider_when_it_cannot_keep_them",
            || {
                let (mut s, world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                let cell = [0, 65, 0];
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place(cell, STONE);
                let diamond = s
                    .item_key(&Identifier::parse("minecraft:diamond").unwrap())
                    .unwrap();
                let stone_block = s.state(STONE).block();
                s.block_items.push((stone_block, diamond));
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let on = payload(&mut s, rider).expect("the contraption rides the cart");
                    // The stone can't go back, so its item has to drop.
                    s.refuse.insert(cell);
                    // Without its attachment keys the rider cannot keep the drops.
                    *KEYS.write().unwrap() = None;
                    put_back(&mut s.level(), rider, nc.pos, (*on).clone());
                    // The item spawns at once, and the rider leaves with its payload, which
                    // would otherwise put the blocks back again.
                    assert_eq!(s.dropped, [([0.5, 65.5, 0.5], 1)]);
                    assert_eq!(s.removed, [(rider, RemovalReason::Discarded)]);
                    assert_eq!(s.mounted, None);
                });
            },
        );
    }

    const ITEM: &str = "create:minecart_contraption";

    /// A cart on a contraption of one block (`block`) with three diamonds, glue and a kind of
    /// actor turned off, then `then` with the cart and its rider.
    fn riding(block: &'static str, then: impl FnOnce(&mut TestServer, Cart, EntityRef)) {
        let extra = [(SPAWNER, 0), (BEARING_UP, 0)];
        let (mut s, world) = TestServer::with_extra_states(&[[0.5, 64.0, 0.5]], &extra, |r| {
            register_attachments(r);
            crate::glue::persist::register(r);
            cart_log::register(r);
            game_kinds(r, &["minecraft:chest"]);
        });
        let nc = cart(&s, 0);
        s.place(ASSEMBLER_POS, ASSEMBLER);
        s.place([0, 65, 0], block);
        if block == BEARING_UP {
            s.place(HELD, STONE);
        }
        let diamond = s
            .item_key(&Identifier::parse("minecraft:diamond").unwrap())
            .unwrap();
        with_test_world(world, || {
            assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
            let rider = s.rider.expect("assembly must spawn a rider");
            let mut on = (*payload(&mut s, rider).unwrap()).clone();
            on.storage = vec![(
                [0, 1, 0],
                vec![None, Some(ItemStack::new(diamond, 3).unwrap())].into(),
            )];
            on.glue = vec![Glue::span([0, 1, 0], [1, 2, 3])];
            on.carried.disabled = vec![Some("minecraft:diamond".into())];
            assert!(save_rider(&mut s, rider, Arc::new(on)));
            then(&mut s, nc, rider);
        });
    }

    /// The world opens again after a crash, with the log as the last change left it, and `looked`
    /// come in with what the game's files had there.
    fn crashed(looked: &[Place]) {
        crate::glue::contraptions::log::reopened();
        CARTS.with_borrow_mut(|c| c.known.clear());
        looked.iter().for_each(|p| cart_log::looked_at(*p));
    }

    /// The game is killed, and the world opens with the files it wrote.
    fn killed(s: &TestServer) {
        crate::glue::contraptions::log::forget();
        CARTS.with_borrow_mut(|c| *c = State::default());
        crate::glue::contraptions::log::world_opened(s);
    }

    /// The cart of [`riding`] is followed, by its rider's turn, at `pos`.
    fn follow_rider(nc: &Cart, rider: EntityRef, pos: [f64; 3]) {
        let k = Known {
            dim: 0,
            entity: nc.entity,
            rider: Some(rider),
            pos,
            prev: pos,
        };
        CARTS.with_borrow_mut(|c| c.known.insert(nc.uuid, k));
    }

    /// The column the cart of [`riding`] is in.
    const HERE: Place = Place::Entities(0, [0, 0]);
    /// Where its stone stands.
    const CELL: [i32; 3] = [0, 65, 0];

    fn stands(s: &TestServer) -> bool {
        s.blocks.get(&CELL) == Some(&s.state(STONE))
    }

    #[test]
    fn a_structure_no_cart_has_after_a_crash_stands_at_its_assembler_again() {
        isolated_assembly(
            "glue::trains::carts::tests::a_structure_no_cart_has_after_a_crash_stands_at_its_assembler_again",
            || {
                riding(STONE, |s, nc, rider| {
                    assert!(!stands(s));
                    Carts.chunk_left_ticking(&mut s.level(), [5, 5]);
                    assert!(cart_log::places(nc.uuid).is_empty(), "another column");
                    Carts.chunk_left_ticking(&mut s.level(), [0, 0]);
                    // The file has it, on its cart.
                    crashed(&[]);
                    level_tick(&mut s.level());
                    assert_eq!(cart_log::unread(), [nc.uuid], "its column isn't there yet");
                    cart_log::looked_at(HERE);
                    level_tick(&mut s.level());
                    assert!(cart_log::unread().is_empty() && !stands(s));
                    // The file is from before it took the structure.
                    crashed(&[]);
                    rider.remove(s, RemovalReason::Discarded);
                    level_tick(&mut s.level());
                    assert!(!stands(s), "it wasn't looked for yet");
                    cart_log::looked_at(HERE);
                    s.not_ticking.insert([0, 0]);
                    level_tick(&mut s.level());
                    assert!(!stands(s), "nobody is near its assembler");
                    s.not_ticking.clear();
                    level_tick(&mut s.level());
                    assert!(stands(s) && s.dropped_items.is_empty());
                    crashed(&[]);
                    let on = cart_log::entry(nc.uuid).unwrap();
                    assert!(on.carried.is_none(), "put down");
                });
            },
        );
    }

    /// It was in the Nether as the game wrote it last: that is where it is looked for.
    #[test]
    fn a_cart_is_looked_for_in_the_level_it_was_written_in() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_is_looked_for_in_the_level_it_was_written_in",
            || {
                riding(STONE, |s, nc, _| {
                    s.nether = true;
                    let nether = level_index("minecraft:the_nether").unwrap();
                    cart_log::is_at(nc.uuid, Place::Entities(nether, [3, 4]));
                    crashed(&[]);
                    s.carts_in = Some(crate::platform::DimensionKey::NETHER);
                    level_tick(&mut s.level());
                    let there = Place::Entities(nether, [3, 4]);
                    assert_eq!(cart_log::held(), [(nc.uuid, there)]);
                    cart_log::looked_at(there);
                    level_tick(&mut s.level());
                    assert!(!stands(s), "what is on it can't be read from another level");
                    assert_eq!(cart_log::unread(), [nc.uuid]);
                    let level = s.level().host.level("minecraft:the_nether").unwrap();
                    level_tick(&mut ServerLevel {
                        level,
                        dim: nether,
                        dimension: "minecraft:the_nether",
                        host: s,
                    });
                    assert!(cart_log::held().is_empty());
                    assert!(cart_log::unread().is_empty() && !stands(s));
                    // One in a column whose entities came before the port could be told.
                    s.carts_in = Some(crate::platform::DimensionKey::OVERWORLD);
                    cart_log::is_at(nc.uuid, HERE);
                    crashed(&[there]);
                    for _ in 0..=cart_log::COMES {
                        assert_eq!(cart_log::unread(), [nc.uuid]);
                        level_tick(&mut s.level());
                    }
                    level_tick(&mut s.level());
                    assert!(cart_log::unread().is_empty());
                });
            },
        );
    }

    /// It went to the Nether, and the game died with the column it left on disk from before that and
    /// the one it came to from after it, or the other way round.
    #[test]
    fn a_cart_in_the_files_of_two_levels_stays_in_the_one_written_last() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_in_the_files_of_two_levels_stays_in_the_one_written_last",
            || {
                riding(STONE, |s, nc, rider| {
                    (s.nether, s.whole_transactions) = (true, true);
                    s.carts_in = Some(crate::platform::DimensionKey::OVERWORLD);
                    let nether = level_index("minecraft:the_nether").unwrap();
                    let there = Place::Entities(nether, [3, 4]);
                    let level = s.level().level;
                    let copy = EntityRef::new(level.epoch(), super::super::test_server::GONE);
                    for (last, goes) in [(HERE, false), (there, true)] {
                        cart_log::is_at(nc.uuid, there);
                        cart_log::is_at(nc.uuid, last);
                        let none = std::collections::BTreeSet::new;
                        let now = Compound::new;
                        cart_log::moved(0, nc.uuid, (0, now), 1, &none(), now());
                        crashed(&[]);
                        s.in_nether = None;
                        follow_rider(&nc, rider, nc.pos);
                        cart_log::looked_at(HERE);
                        level_tick(&mut s.level());
                        assert!(s.removed.is_empty(), "the other may not have it");
                        assert_eq!(cart_log::unread(), [nc.uuid]);
                        assert!(cart_log::is_unmet(nc.uuid), "it may be the older one");
                        let mut connected = create_engine::psi::Stationary::default();
                        connected.start_transferring_to(held_key(nc.uuid), 1.0);
                        connected.on_content_transferred();
                        with_world(|w| w.dims[0].psis.insert([9, 64, 9], connected));
                        let on = payload(s, rider).unwrap();
                        lend_to_interfaces(&mut s.level(), &[on]);
                        assert!(CARTS.with_borrow(|c| c.lent.is_empty()));
                        with_world(|w| w.dims[0].psis.clear());
                        s.in_nether = Some((nc.uuid, copy));
                        let own = vec![None, Some(s.stack(ITEM, 7))];
                        s.own_items = Some((nc.entity, own));
                        cart_log::looked_at(there);
                        level_tick(&mut s.level());
                        assert_eq!(cart_log::unread(), [nc.uuid], "till there is one");
                        let gone = [rider, nc.entity].map(|e| (e, RemovalReason::Discarded));
                        assert_eq!(s.removed, if goes { &gone[..] } else { &[] });
                        let (_, own) = s.own_items.take().unwrap();
                        assert_eq!(own.iter().flatten().count(), usize::from(!goes));
                    }
                    assert!(CARTS.with_borrow(|c| c.known.is_empty()));
                    assert!(!stands(s) && s.dropped.is_empty() && s.summons.is_empty());
                });
            },
        );
    }

    /// The disk may take longer than that: a column that wasn't loaded is waited for until the
    /// game tells of its entities.
    #[test]
    fn a_cart_whose_column_is_slow_to_come_is_waited_for() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_whose_column_is_slow_to_come_is_waited_for",
            || {
                riding(STONE, |s, nc, rider| {
                    let far = Place::Entities(0, [5, 5]);
                    cart_log::is_at(nc.uuid, far);
                    crashed(&[]);
                    rider.remove(s, RemovalReason::Discarded);
                    s.unloaded.insert([5, 5]);
                    level_tick(&mut s.level());
                    s.unloaded.clear();
                    for _ in 0..3 * cart_log::COMES {
                        level_tick(&mut s.level());
                    }
                    assert_eq!(cart_log::unread(), [nc.uuid]);
                    assert!(!stands(s));
                    cart_log::looked_at(far);
                    level_tick(&mut s.level());
                    assert!(cart_log::unread().is_empty() && stands(s));
                });
            },
        );
    }

    /// The tickets that hold the columns to be looked at.
    fn tickets(s: &TestServer) -> Vec<[i32; 2]> {
        let mut at: Vec<_> = s.tickets.iter().map(|t| t.2).collect();
        at.sort_unstable();
        at
    }

    /// One place was looked at and has it, another is still to come: its column is held till then.
    #[test]
    fn every_column_is_held_until_the_cart_is_compared() {
        isolated_assembly(
            "glue::trains::carts::tests::every_column_is_held_until_the_cart_is_compared",
            || {
                riding(STONE, |s, nc, rider| {
                    let far = Place::Entities(0, [5, 5]);
                    cart_log::is_at(nc.uuid, HERE);
                    cart_log::is_at(nc.uuid, far);
                    crashed(&[]);
                    s.unloaded.insert([5, 5]);
                    level_tick(&mut s.level());
                    assert_eq!(tickets(s), [[0, 0], [5, 5]]);
                    let owner = crate::platform::TicketOwner::Entity(nc.uuid);
                    assert!(s.tickets.iter().all(|t| t.0 == owner));
                    cart_log::looked_at(HERE);
                    level_tick(&mut s.level());
                    assert_eq!(tickets(s), [[0, 0], [5, 5]]);
                    cart_log::looked_at(far);
                    level_tick(&mut s.level());
                    assert!(cart_log::unread().is_empty() && !stands(s));
                    assert!(tickets(s).is_empty());
                    // It is nowhere, and nobody is near its assembler.
                    crashed(&[HERE, far]);
                    rider.remove(s, RemovalReason::Discarded);
                    s.not_ticking.insert([0, 0]);
                    level_tick(&mut s.level());
                    assert_eq!(cart_log::unread(), [nc.uuid]);
                    assert!(tickets(s).is_empty());
                    s.not_ticking.clear();
                    level_tick(&mut s.level());
                    assert!(stands(s));
                });
            },
        );
    }

    /// A column that can't be loaded, one the game never tells of, and one of a level that is gone.
    #[test]
    fn a_column_that_never_comes_is_let_go_of() {
        isolated_assembly(
            "glue::trains::carts::tests::a_column_that_never_comes_is_let_go_of",
            || {
                riding(STONE, |s, nc, rider| {
                    let on = payload(s, rider).unwrap();
                    let kept = saved_payload(s, &on);
                    rider.remove(s, RemovalReason::Discarded);
                    let gone = level_index("mymod:gone").unwrap();
                    let places = [
                        (Place::Entities(0, [5, 5]), true),
                        (Place::Entities(0, [5, 5]), false),
                        (Place::Entities(gone, [5, 5]), false),
                    ];
                    for (place, never_loads) in places {
                        s.blocks.remove(&CELL);
                        let level = &mut s.level();
                        cart_log::changed(level, nc.uuid, ASSEMBLER_POS, Some(kept.clone()));
                        cart_log::is_at(nc.uuid, place);
                        crashed(&[]);
                        s.unloaded.insert([5, 5]);
                        level_tick(&mut s.level());
                        if !never_loads {
                            s.unloaded.clear();
                        }
                        for _ in 1..cart_log::GIVES_UP {
                            assert!(!stands(s));
                            level_tick(&mut s.level());
                        }
                        level_tick(&mut s.level());
                        assert!(stands(s), "{place:?} {never_loads}");
                        assert!(cart_log::unread().is_empty());
                        level_tick(&mut s.level());
                        assert!(tickets(s).is_empty());
                        CARTS.with_borrow_mut(|c| c.known.clear());
                    }
                });
            },
        );
    }

    /// The game writes the column a cart left without it, and dies before it writes the next one.
    #[test]
    fn a_cart_no_file_has_since_it_left_its_place_goes_on_from_the_log() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_no_file_has_since_it_left_its_place_goes_on_from_the_log",
            || {
                riding(STONE, |s, nc, rider| {
                    use crate::glue::contraptions::log;
                    log::world_opened(s);
                    follow_rider(&nc, rider, nc.pos);
                    Carts.world_save_start(&mut s.level());
                    log::world_saved(true);
                    level_tick(&mut s.level());
                    assert!(!cart_log::has(nc.uuid), "the game's file has it");
                    let next = [90.5, 64.0, 0.5];
                    s.carts[0].pos = next;
                    follow_rider(&nc, rider, next);
                    level_tick(&mut s.level());
                    let on = payload(s, rider).unwrap();
                    let entry = cart_log::entry(nc.uuid).expect("it left the column that has it");
                    assert_eq!((entry.id, entry.at), (on.change, (0, [90, 64, 0])));
                    // It loses a diamond on the way, which a player who is saved has.
                    let mut fewer = (*on).clone();
                    fewer.storage[0].1[1]
                        .as_mut()
                        .unwrap()
                        .set_count(2)
                        .unwrap();
                    assert!(save_rider(s, rider, Arc::new(fewer.clone())));
                    s.join(8);
                    rider_logged_out(s, 8);
                    let there = || cart_log::places(nc.uuid);
                    assert_eq!(there(), [HERE], "nothing wrote it elsewhere");
                    Carts.chunk_left_ticking(&mut s.level(), [0, 0]);
                    // The game's files have it: that one counts.
                    killed(s);
                    cart_log::looked_at(HERE);
                    level_tick(&mut s.level());
                    assert!(cart_log::unread().is_empty() && s.summons.is_empty());
                    // None has.
                    killed(s);
                    rider.remove(s, RemovalReason::Discarded);
                    s.rider = None;
                    s.carts.clear();
                    level_tick(&mut s.level());
                    assert!(s.summons.is_empty(), "it wasn't looked for yet");
                    cart_log::looked_at(HERE);
                    s.not_ticking.insert([5, 0]);
                    level_tick(&mut s.level());
                    assert!(s.summons.is_empty(), "nobody is near it");
                    s.not_ticking.clear();
                    level_tick(&mut s.level());
                    assert_eq!(s.summons.len(), 1);
                    assert_eq!((s.summons[0].0.as_str(), s.summons[0].1), (MINECART, next));
                    let again = s.rider.unwrap();
                    let again = payload(s, again).unwrap();
                    fewer.m.turn = again.m.turn;
                    assert_eq!(*again, fewer);
                    assert!(!stands(s) && cart_log::unread().is_empty());
                    level_tick(&mut s.level());
                    assert_eq!(s.summons.len(), 1, "once");
                });
            },
        );
    }

    /// A cart that was killed, or whose structure was, stays gone after a crash. One that is only on
    /// its way, or left with its player, is in the log still.
    #[test]
    fn a_killed_cart_is_not_made_again_from_the_log() {
        isolated_assembly(
            "glue::trains::carts::tests::a_killed_cart_is_not_made_again_from_the_log",
            || {
                riding(STONE, |s, nc, rider| {
                    use super::super::test_server::GONE;
                    use crate::glue::contraptions::log;
                    log::world_opened(s);
                    follow_rider(&nc, rider, nc.pos);
                    Carts.world_save_start(&mut s.level());
                    log::world_saved(true);
                    let next = [90.5, 64.0, 0.5];
                    s.carts[0].pos = next;
                    follow_rider(&nc, rider, next);
                    level_tick(&mut s.level());
                    assert!(cart_log::has(nc.uuid), "it left the column that has it");
                    let level = s.level().level;
                    let gone = EntityRef::new(level.epoch(), GONE);
                    let there = s.carts.clone();
                    // The cart that left and its rider, as `entity_leave_level` names them.
                    let left = |s: &mut TestServer, cart, on| {
                        let k = Known {
                            dim: 0,
                            entity: cart,
                            rider: Some(on),
                            pos: next,
                            prev: next,
                        };
                        CARTS.with_borrow_mut(|c| {
                            c.known.insert(nc.uuid, k);
                            c.leaving.clear();
                        });
                        s.saves_apart = true;
                        note_left(&s.level(), GONE);
                    };
                    let kept = |s: &mut TestServer| {
                        for _ in 0..=IS_GONE {
                            s.game_time += 1;
                            killed_in_log(&mut s.level());
                        }
                        s.saves_apart = false;
                        cart_log::has(nc.uuid)
                    };
                    s.carts.clear();
                    // With the player on it, who logs out.
                    left(s, gone, rider);
                    CARTS.with_borrow_mut(|c| c.leaving.insert(nc.uuid));
                    cart_left(&mut s.level(), GONE);
                    assert!(kept(s), "it comes back with its player");
                    // Through a portal: it joins the other level.
                    left(s, gone, rider);
                    cart_joined(1, nc.uuid, gone, next);
                    assert!(kept(s), "it is in the other level");
                    // The level behind the portal has to load first: it is in none for a while.
                    left(s, gone, rider);
                    CARTS.with_borrow_mut(|c| c.left_level.clear());
                    goes_through(s, gone);
                    note_left(&s.level(), GONE);
                    assert!(kept(s), "it is between two levels");
                    CARTS.with_borrow_mut(|c| assert!(c.crossing.remove(&nc.uuid).is_some()));
                    // Its rider leaves only then.
                    cart_joined(1, nc.uuid, gone, next);
                    left(s, nc.entity, gone);
                    assert!(kept(s), "it had come over");
                    // As its column unloads.
                    left(s, gone, rider);
                    s.unloaded.insert([5, 0]);
                    assert!(kept(s), "its column was unloaded");
                    s.unloaded.clear();
                    // Its structure alone.
                    s.carts = there;
                    let on = s.rider.take();
                    left(s, nc.entity, gone);
                    assert!(!kept(s), "its structure was killed");
                    s.rider = on;
                    killed(s);
                    assert!(!cart_log::has(nc.uuid), "nor does the file have it");
                });
            },
        );
    }

    /// A column that is written makes the log's file anew only for a cart in it.
    #[test]
    fn a_column_without_carts_leaves_the_file_of_those_under_way() {
        isolated_assembly(
            "glue::trains::carts::tests::a_column_without_carts_leaves_the_file_of_those_under_way",
            || {
                riding(STONE, |s, nc, rider| {
                    crate::glue::contraptions::log::world_opened(s);
                    follow_rider(&nc, rider, nc.pos);
                    Carts.world_save_start(&mut s.level());
                    crate::glue::contraptions::log::world_saved(true);
                    let next = [90.5, 64.0, 0.5];
                    s.carts[0].pos = next;
                    follow_rider(&nc, rider, next);
                    level_tick(&mut s.level());
                    Carts.chunk_left_ticking(&mut s.level(), [0, 0]);
                    let file = crate::glue::world_data::folder(s).unwrap();
                    let file = file.join("structures.nbt");
                    assert!(
                        std::fs::remove_file(&file).is_ok(),
                        "before its place is written"
                    );
                    s.carts[0].pos[0] += 1.0;
                    Carts.chunk_left_ticking(&mut s.level(), [40, 0]);
                    assert!(!file.exists());
                    Carts.chunk_left_ticking(&mut s.level(), [5, 0]);
                    assert!(file.exists(), "it is written in this one");
                });
            },
        );
    }

    /// A hopper took the three diamonds through an interface, and the game died with its column or
    /// the cart's on disk from before that.
    #[test]
    fn what_an_interface_took_is_on_the_cart_only_if_the_column_on_disk_lacks_it() {
        isolated_assembly(
            "glue::trains::carts::tests::what_an_interface_took_is_on_the_cart_only_if_the_column_on_disk_lacks_it",
            || {
                riding(STONE, |s, nc, rider| {
                    use crate::glue::contraptions::log;
                    use crate::glue::persist::column_key;
                    const HOPPER: [i32; 3] = [40, 65, 3];
                    const ITS: [i32; 2] = [2, 0];
                    log::world_opened(s);
                    follow_rider(&nc, rider, nc.pos);
                    Carts.world_save_start(&mut s.level());
                    log::world_saved(true);
                    level_tick(&mut s.level());
                    let full = payload(s, rider).unwrap();
                    let mut taken = (*full).clone();
                    taken.storage[0].1[1] = None;
                    assert!(save_rider(s, rider, Arc::new(taken)));
                    cart_log::moving(0, held_key(nc.uuid), Some(HOPPER));
                    Carts.write_entities(&mut s.level());
                    let empty = payload(s, rider).unwrap();
                    assert!(empty.since > full.since);
                    let file = crate::glue::world_data::folder(s).unwrap();
                    let file = file.join("structures.nbt");
                    let _ = std::fs::remove_file(&file);
                    let name = log::written(0, ITS).expect("it names the move");
                    assert!(file.exists(), "the log is on disk before the column");
                    let mut new = Compound::new();
                    name(&mut new);
                    let filed = std::fs::read(&file).unwrap();
                    for (column, holds) in [(Compound::new(), &full), (new, &empty)] {
                        for cart in [&full, &empty] {
                            std::fs::write(&file, &filed).unwrap();
                            // Killed again before anything is written, it opens the same.
                            for _ in 0..2 {
                                killed(s);
                                let key = column_key().unwrap();
                                key.set(s, Holder::Chunk(ITS), column.clone()).unwrap();
                                assert!(save_rider(s, rider, (*cart).clone()));
                                log::put_right(&mut s.level());
                                follow_rider(&nc, rider, nc.pos);
                                level_tick(&mut s.level());
                                assert_eq!(payload(s, rider).unwrap().storage, holds.storage);
                            }
                        }
                    }
                });
            },
        );
    }

    /// What a deployer on it prints is taken as the level ticks, not by an interface.
    #[test]
    fn what_a_cart_s_own_actors_took_is_a_move_from_that_tick_on() {
        isolated_assembly(
            "glue::trains::carts::tests::what_a_cart_s_own_actors_took_is_a_move_from_that_tick_on",
            || {
                riding(STONE, |s, nc, rider| {
                    follow_rider(&nc, rider, nc.pos);
                    level_tick(&mut s.level());
                    let full = payload(s, rider).unwrap();
                    let mut taken = (*full).clone();
                    taken.storage[0].1[1] = None;
                    assert!(save_rider(s, rider, Arc::new(taken)));
                    cart_log::moving(0, held_key(nc.uuid), None);
                    level_tick(&mut s.level());
                    let empty = payload(s, rider).unwrap();
                    assert!(empty.since > full.since && empty.storage != full.storage);
                });
            },
        );
    }

    /// The log's file has the carts' columns before the game writes the entities in them.
    #[test]
    fn where_a_cart_is_is_on_disk_before_a_save_goes_on() {
        isolated_assembly(
            "glue::trains::carts::tests::where_a_cart_is_is_on_disk_before_a_save_goes_on",
            || {
                riding(STONE, |s, nc, rider| {
                    crate::glue::contraptions::log::world_opened(s);
                    let on = payload(s, rider).unwrap();
                    let kept = saved_payload(s, &on);
                    let id = cart_log::changed(&mut s.level(), nc.uuid, ASSEMBLER_POS, Some(kept));
                    let mut on = (*on).clone();
                    on.change = id;
                    assert!(save_rider(s, rider, Arc::new(on)));
                    follow_rider(&nc, rider, nc.pos);
                    for sub in crate::glue::SUBSYSTEMS {
                        sub.world_save_start(&mut s.level());
                    }
                    killed(s);
                    assert_eq!(cart_log::places(nc.uuid), [HERE]);
                    assert_eq!(cart_log::unread(), [nc.uuid]);
                });
            },
        );
    }

    /// A cart the game's files have in a column is looked for there after it was taken apart.
    #[test]
    fn a_cart_that_came_from_a_file_is_known_to_be_there() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_that_came_from_a_file_is_known_to_be_there",
            || {
                let at = [[0.5, 64.0, 0.5]];
                let (mut s, world) = TestServer::with_create_and_addon_carts(&at, &[], &[], None);
                let nc = cart(&s, 0);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place(CELL, STONE);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let mut join = |loaded_from_disk| {
                        let (kind, at) = ("minecraft:minecart", "minecraft:overworld");
                        crate::platform::dispatch_entity_join_level(
                            &mut s,
                            at,
                            kind,
                            nc.pos,
                            loaded_from_disk,
                            nc.entity,
                            &mut false,
                        );
                        level_tick(&mut s.level());
                        cart_log::places(nc.uuid)
                    };
                    assert!(join(false).is_empty());
                    assert_eq!(join(true), [HERE]);
                });
            },
        );
    }

    /// An entry that leaves the log leaves its file too, while that has another.
    #[test]
    fn a_cart_that_left_the_log_is_not_put_down_from_its_file() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_that_left_the_log_is_not_put_down_from_its_file",
            || {
                riding(STONE, |s, nc, rider| {
                    use crate::glue::contraptions::log;
                    log::world_opened(s);
                    let on = payload(s, rider).unwrap();
                    let kept = saved_payload(s, &on);
                    let other = nc.uuid + 1;
                    let took = |s: &mut TestServer, cart| {
                        let kept = Some(kept.clone());
                        cart_log::changed(&mut s.level(), cart, ASSEMBLER_POS, kept);
                        cart_log::file_first();
                    };
                    took(s, nc.uuid);
                    log::world_saved(false);
                    took(s, other);
                    log::world_saved(false);
                    assert!(!cart_log::has(nc.uuid) && cart_log::has(other));
                    killed(s);
                    assert_eq!(cart_log::unread(), [other]);
                });
            },
        );
    }

    /// As the overworld's save begins a cart in the Nether can't be read.
    #[test]
    fn what_a_cart_in_another_level_holds_is_told_too() {
        isolated_assembly(
            "glue::trains::carts::tests::what_a_cart_in_another_level_holds_is_told_too",
            || {
                riding(STONE, |s, nc, rider| {
                    let mut on = (*payload(s, rider).unwrap()).clone();
                    on.storage[0].1[0] = None;
                    on.storage[0].1[1] = None;
                    assert!(save_rider(s, rider, Arc::new(on.clone())));
                    let nether = level_index("minecraft:the_nether").unwrap();
                    CARTS.with_borrow_mut(|c| {
                        c.at_interface.insert(nc.uuid, (nether, [0, 0]));
                    });
                    rider.remove(s, RemovalReason::Discarded);
                    s.rider = None;
                    let held = || cart_log::entry(nc.uuid).unwrap().carried.unwrap();
                    let now = saved_payload(s, &on);
                    assert_ne!(held(), now);
                    // The same column of another level is written.
                    cart_log::column_written(0, [0, 0]);
                    level_tick(&mut s.level());
                    assert_ne!(held(), now);
                    Carts.world_save_start(&mut s.level());
                    assert_eq!(held(), now);
                    assert!(
                        CARTS.with_borrow(|c| c.untold.is_empty() && c.at_interface.is_empty())
                    );
                });
            },
        );
    }

    /// Together, on disk, apart and together again: the file with the cart has the first time, and
    /// the columns lack the blocks.
    #[test]
    fn a_structure_taken_a_second_time_is_not_lost_with_its_older_copy() {
        isolated_assembly(
            "glue::trains::carts::tests::a_structure_taken_a_second_time_is_not_lost_with_its_older_copy",
            || {
                riding(STONE, |s, nc, rider| {
                    let old = payload(s, rider).unwrap();
                    cart_log::is_at(nc.uuid, HERE);
                    let level = &mut s.level();
                    let taken = saved_payload(&*level.host, &old);
                    let id = cart_log::changed(level, nc.uuid, ASSEMBLER_POS, Some(taken));
                    assert!(id > old.change);
                    crashed(&[]);
                    let gone = s.removed.len();
                    rider_turn(s, rider);
                    assert_eq!(s.removed.len(), gone + 1);
                    s.rider = None;
                    level_tick(&mut s.level());
                    assert!(!stands(s) && cart_log::unread() == [nc.uuid]);
                    cart_log::looked_at(HERE);
                    level_tick(&mut s.level());
                    assert!(stands(s));
                });
            },
        );
    }

    /// Where the stone stands that the bearing of [`riding`] holds.
    const HELD: [i32; 3] = [0, 66, 0];

    fn stands_on_bearing(s: &TestServer) -> bool {
        s.blocks.get(&HELD) == Some(&s.state(STONE))
    }

    #[test]
    fn what_a_cart_s_bearing_holds_is_in_the_log_with_its_structure() {
        isolated_assembly(
            "glue::trains::carts::tests::what_a_cart_s_bearing_holds_is_in_the_log_with_its_structure",
            || {
                riding(BEARING_UP, |s, nc, _| {
                    assert!(!stands_on_bearing(s));
                    let on = cart_log::entry(nc.uuid).unwrap();
                    assert!(on.carried.unwrap().contains_key(&CABINS.into()));
                    // The file is from before the cart took them, the columns from after.
                    cabins::forget_all();
                    crashed(&[HERE]);
                    s.rider = None;
                    level_tick(&mut s.level());
                    cabins::land_waiting(&mut s.level());
                    assert!(stands_on_bearing(s));
                });
            },
        );
    }

    /// Its barrel emptied into a player or a chest that is written before the cart is.
    #[test]
    fn what_left_a_cart_before_a_crash_is_not_put_down_with_it_again() {
        isolated_assembly(
            "glue::trains::carts::tests::what_left_a_cart_before_a_crash_is_not_put_down_with_it_again",
            || {
                riding(STONE, |s, nc, rider| {
                    let held = |uuid| cart_log::entry(uuid).unwrap().carried.unwrap();
                    let full = held(nc.uuid);
                    let writes: [fn(&mut TestServer, u128); 3] = [
                        |s, _| Carts.world_save_start(&mut s.level()),
                        |s, _| {
                            s.join(7);
                            rider_logged_out(s, 7);
                        },
                        |s, cart| {
                            let before = cart_log::entry(cart).unwrap().carried;
                            cart_log::column_written(0, [5, 5]);
                            level_tick(&mut s.level());
                            let now = cart_log::entry(cart).unwrap().carried;
                            assert_eq!(now, before, "a player may have it, not on disk yet");
                            CARTS.with_borrow_mut(|c| c.at_interface.insert(cart, (0, [0, 0])));
                            cart_log::column_written(0, [5, 5]);
                            cart_log::column_written(1, [0, 0]);
                            level_tick(&mut s.level());
                            s.join(8);
                            rider_logged_out(s, 8);
                            let now = cart_log::entry(cart).unwrap().carried;
                            assert_eq!(now, before, "the chest is not on disk yet");
                            cart_log::column_written(0, [1, 1]);
                            level_tick(&mut s.level());
                        },
                    ];
                    for (n, write) in writes.into_iter().enumerate() {
                        let mut on = (*payload(s, rider).unwrap()).clone();
                        let slots = &mut on.storage[0].1;
                        slots[0] = slots[0].take().filter(|_| n % 2 == 1);
                        let was = slots[0].clone();
                        if was.is_none() && n % 2 == 1 {
                            slots[0] = Some(s.stack(COAL, 1 + n as u32));
                        }
                        assert!(save_rider(s, rider, Arc::new(on.clone())));
                        assert_ne!(held(nc.uuid), saved_payload(s, &on), "{n}: not yet");
                        write(s, nc.uuid);
                        assert_eq!(held(nc.uuid), saved_payload(s, &on), "{n}");
                    }
                    assert_ne!(held(nc.uuid), full);
                });
            },
        );
    }

    /// A player leaves: the cart ticks no more before its column is told of, and written with it.
    #[test]
    fn a_cart_that_stopped_ticking_is_noted_as_its_column_is_written() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_that_stopped_ticking_is_noted_as_its_column_is_written",
            || {
                riding(STONE, |s, nc, rider| {
                    follow_rider(&nc, rider, nc.pos);
                    let on_it = s.mounted.take();
                    level_tick(&mut s.level());
                    s.mounted = on_it;
                    assert!(!CARTS.with_borrow(|c| c.known.contains_key(&nc.uuid)));
                    assert!(cart_log::places(nc.uuid).is_empty());
                    Carts.chunk_left_ticking(&mut s.level(), [0, 0]);
                    assert_eq!(cart_log::places(nc.uuid), [HERE]);
                    let resting = || CARTS.with_borrow(|c| c.resting.len());
                    assert_eq!(resting(), 1);
                    // It ticks again, and is followed.
                    follow_rider(&nc, rider, nc.pos);
                    level_tick(&mut s.level());
                    assert_eq!(resting(), 0);
                    // Its column goes, or it leaves for another level.
                    for gone in [false, true] {
                        follow_rider(&nc, rider, nc.pos);
                        let on_it = s.mounted.take();
                        level_tick(&mut s.level());
                        s.mounted = on_it;
                        assert_eq!(resting(), 1);
                        if gone {
                            s.unloaded.insert([0, 0]);
                            cart_left(&mut s.level(), nc.entity.id());
                        } else {
                            Carts.chunk_unload(0, [0, 0]);
                        }
                        assert_eq!(resting(), 0);
                    }
                });
            },
        );
    }

    #[test]
    fn what_a_picked_up_cart_s_bearing_held_is_not_on_it_again_after_a_crash() {
        isolated_assembly(
            "glue::trains::carts::tests::what_a_picked_up_cart_s_bearing_held_is_not_on_it_again_after_a_crash",
            || {
                riding(BEARING_UP, |s, nc, rider| {
                    keep_cabins(&mut s.level(), held_key(nc.uuid));
                    let old = payload(s, rider).unwrap();
                    assert!(old.cabins.is_some());
                    let (mounted, carts) = (s.mounted, s.carts.clone());
                    assert!(take_up(&mut s.level(), &nc, |_, _| true).is_ok());
                    assert!(stands_on_bearing(s), "it came down");
                    let on = cart_log::entry(nc.uuid).unwrap();
                    assert!(!on.carried.unwrap().contains_key(&CABINS.into()));
                    // No file has the item, and the one with the cart is from before.
                    crashed(&[HERE]);
                    s.removed.clear();
                    s.rider = Some(rider);
                    (s.mounted, s.carts) = (mounted, carts);
                    assert!(save_rider(s, rider, old));
                    put_right(&mut s.level());
                    let on = payload(s, rider).expect("it is on its cart");
                    assert!(on.cabins.is_none(), "it stands in the world");
                });
            },
        );
    }

    /// A player goes away and the game tells only that the column is gone.
    #[test]
    fn a_cart_is_noted_as_its_column_unloads() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_is_noted_as_its_column_unloads",
            || {
                riding(STONE, |_, nc, rider| {
                    follow_rider(&nc, rider, nc.pos);
                    Carts.chunk_unload(0, [1, 0]);
                    Carts.chunk_unload(1, [0, 0]);
                    assert!(cart_log::places(nc.uuid).is_empty());
                    Carts.chunk_unload(0, [0, 0]);
                    assert_eq!(cart_log::places(nc.uuid), [HERE]);
                    assert!(!CARTS.with_borrow(|c| c.known.contains_key(&nc.uuid)));
                });
            },
        );
    }

    /// Off a cart that went, wherever that was: the log has the blocks and glue for a column
    /// on disk that is from before them.
    #[test]
    fn a_structure_put_down_is_in_the_log_with_its_blocks_and_glue() {
        isolated_assembly(
            "glue::trains::carts::tests::a_structure_put_down_is_in_the_log_with_its_blocks_and_glue",
            || {
                riding(STONE, |s, _, rider| {
                    let on = (*payload(s, rider).unwrap()).clone();
                    put_back(&mut s.level(), rider, [40.5, 64.0, 0.5], on);
                    assert_eq!(s.blocks.get(&[40, 65, 0]), Some(&s.state(STONE)));
                    use crate::glue::contraptions::log;
                    assert!(log::has(0, [40, 65, 0]));
                    let rest = log::rest_of(0, [2, 0]).unwrap();
                    let glue = format!("{rest:?}");
                    assert!(glue.contains("[40, 65, 0, 41, 66, 3]"), "{glue}");
                });
            },
        );
    }

    #[test]
    fn a_structure_that_stands_is_not_on_its_cart_too_after_a_crash() {
        isolated_assembly(
            "glue::trains::carts::tests::a_structure_that_stands_is_not_on_its_cart_too_after_a_crash",
            || {
                riding(STONE, |s, nc, rider| {
                    let on = payload(s, rider).unwrap();
                    assert!(!drop_stale(s, rider, &on));
                    let mut bare = (*on).clone();
                    bare.storage.clear();
                    put_back(&mut s.level(), rider, nc.pos, bare);
                    // The rider as the older file has it; one an item set down, or 0.2.11 has,
                    // names no change.
                    let mut unnamed = (*on).clone();
                    unnamed.change = 0;
                    for old in [(*on).clone(), unnamed] {
                        crashed(&[HERE]);
                        s.rider = Some(rider);
                        assert!(save_rider(s, rider, Arc::new(old)));
                        let gone = s.removed.len();
                        rider_turn(s, rider);
                        assert_eq!(s.removed[gone..].len(), 1, "its cart stays");
                        assert!(stands(s));
                    }
                    level_tick(&mut s.level());
                    assert!(cart_log::unread().is_empty());
                    // One put together later is no older copy.
                    let mut later = (*on).clone();
                    later.change = i64::MAX;
                    assert!(!drop_stale(s, rider, &later));
                });
            },
        );
    }

    /// The cart of [`riding`] taken up, its item in a chest there that was written since, and what
    /// the cart had.
    fn in_a_chest(s: &mut TestServer, nc: &Cart, rider: EntityRef) -> (ItemStack, Arc<OnCart>) {
        cart_log::is_at(nc.uuid, HERE);
        let old = payload(s, rider).unwrap();
        let mut got = None;
        let taken = take_up(&mut s.level(), nc, |_, stack| {
            got = Some(stack);
            true
        });
        assert!(taken.is_ok());
        let item = got.unwrap();
        assert!(!drop_stale(s, rider, &old), "nothing has the item yet");
        let data = Compound::from([(
            "Items".into(),
            Tag::List(vec![Tag::Compound(item.to_nbt(s).unwrap())]),
        )]);
        s.game_entity([3, 64, 3], SPAWNER, "minecraft:chest", data);
        cart_log::column_written(0, [0, 0]);
        level_tick(&mut s.level());
        let on = cart_log::entry(nc.uuid).unwrap();
        assert_eq!(on.item_in, [Place::Blocks(0, [0, 0])]);
        (item, old)
    }

    /// The item is the log's until a file has it, and the cart it is set down as is after that.
    #[test]
    fn a_cart_picked_up_and_set_down_is_in_one_place_after_a_crash() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_picked_up_and_set_down_is_in_one_place_after_a_crash",
            || {
                riding(STONE, |s, nc, rider| {
                    let (item, old) = in_a_chest(s, &nc, rider);
                    let gone = s.removed.len();
                    assert!(drop_stale(s, rider, &old), "an older copy");
                    assert_eq!(s.removed[gone..].len(), 1);
                    s.entity_data.clear();
                    s.rider = None;
                    let mut lv = s.level();
                    let placed = place_item_cart(&mut lv, &item, [4.5, 64.0, 0.5], Dir::East);
                    let placed = placed.unwrap();
                    let on = payload(s, placed.rider.unwrap()).unwrap();
                    assert!(cart_log::entry(nc.uuid).unwrap().carried.is_none());
                    let new = cart_log::entry(placed.cart.uuid).unwrap();
                    assert_eq!((new.id, new.at), (on.change, (0, ASSEMBLER_POS)));
                    assert_eq!(new.carried, Some(saved_payload(s, &on)));
                });
            },
        );
    }

    /// `MinecartContraptionItem.addContraptionToMinecart` of a structure Create for Java saved.
    #[test]
    fn a_structure_of_java_s_is_put_on_a_cart_as_the_port_s_own() {
        isolated_assembly(
            "glue::trains::carts::tests::a_structure_of_java_s_is_put_on_a_cart_as_the_port_s_own",
            || {
                riding(STONE, |s, nc, rider| {
                    let (own, _) = in_a_chest(s, &nc, rider);
                    let text = |t: &str| Tag::String(t.into());
                    let stack = || {
                        let slot = ("Slot", Tag::Byte(0));
                        let stack = [("id", text("minecraft:diamond")), ("count", Tag::Int(3))];
                        Tag::List(vec![Tag::compound(stack.into_iter().chain([slot]))])
                    };
                    let block = |y, name: &str, data: Option<Tag>| {
                        let state = Tag::compound([("Name", text(name))]);
                        let mut c = vec![("Pos", Tag::IntArray(vec![0, y, 0])), ("Block", state)];
                        c.extend(data.map(|d| ("Data", d)));
                        Tag::compound(c)
                    };
                    let holds = Tag::compound([("Items", stack())]);
                    let structure = || {
                        let blocks = vec![
                            block(1, "minecraft:stone", None),
                            block(2, "made:gone", Some(holds.clone())),
                        ];
                        Tag::compound([
                            ("Type", text("create:mounted")),
                            ("Blocks", Tag::List(blocks)),
                            ("RotationMode", text("ROTATION_LOCKED")),
                            ("InitialOrientation", text("WEST")),
                        ])
                    };
                    let tag = Tag::compound([("Contraption", structure())]);
                    for (key, data) in [
                        (mounted::DATA_KEY, structure()),
                        ("minecraft:custom_data", tag),
                    ] {
                        let mut java = own.clone();
                        java.set_components(Compound::from([(key.into(), data)]))
                            .unwrap();
                        s.dropped_items.clear();
                        let at = [4.5, 64.0, 0.5];
                        let free = |s: &mut TestServer| {
                            s.entity_data.clear();
                            (s.rider, s.mounted) = (None, None);
                        };
                        free(s);
                        let placed = place_item_cart(&mut s.level(), &java, at, Dir::East);
                        placed.unwrap().undo(s);
                        free(s);
                        assert!(s.dropped_items.is_empty(), "its item is still there");
                        let mut lv = s.level();
                        let placed = place_item_cart(&mut lv, &java, at, Dir::East).unwrap();
                        let rider = placed.rider.unwrap();
                        assert_eq!(placed.missing, 1);
                        placed.follow(&mut lv);
                        let on = payload(s, rider).unwrap();
                        assert_eq!(on.m.mode, Mode::RotationLocked);
                        assert_eq!(on.m.initial, Dir::West);
                        assert_eq!(on.m.blocks.len(), 1);
                        let dropped: Vec<_> = s.dropped_items.drain(..).map(|d| d.1).collect();
                        assert_eq!(dropped, ["minecraft:diamond"]);
                    }
                });
            },
        );
    }

    #[test]
    fn a_structure_of_java_s_stays_in_its_item() {
        isolated_assembly(
            "glue::trains::carts::tests::a_structure_of_java_s_stays_in_its_item",
            || {
                riding(STONE, |s, nc, rider| {
                    let (item, _) = in_a_chest(s, &nc, rider);
                    let blocks = || Tag::compound([("Blocks", Tag::Byte(1))]);
                    let tag = Tag::compound([("Contraption", blocks())]);
                    const PLAYER: u128 = 7;
                    s.join(PLAYER);
                    let player = s.player(PLAYER).unwrap();
                    tell_of_javas(s, player, &item);
                    assert!(s.action_bars.is_empty(), "the port's own");
                    for (key, data) in [
                        (mounted::DATA_KEY, blocks()),
                        ("minecraft:custom_data", tag),
                    ] {
                        let mut java = item.clone();
                        java.set_components(Compound::from([(key.into(), data)]))
                            .unwrap();
                        let at = [4.5, 64.0, 0.5];
                        assert!(place_item_cart(&mut s.level(), &java, at, Dir::East).is_none());
                        tell_of_javas(s, player, &java);
                        let line = Text::translate(crate::glue::lang::CART_OF_JAVA, Vec::new());
                        assert_eq!(std::mem::take(&mut s.action_bars), [(PLAYER, line)]);
                    }
                });
            },
        );
    }

    /// Whether the chest was written with it is seen as the world opens.
    #[test]
    fn a_chest_is_looked_into_for_a_cart_after_a_crash() {
        isolated_assembly(
            "glue::trains::carts::tests::a_chest_is_looked_into_for_a_cart_after_a_crash",
            || {
                riding(STONE, |s, nc, rider| {
                    in_a_chest(s, &nc, rider);
                    crashed(&[HERE]);
                    s.rider = None;
                    level_tick(&mut s.level());
                    assert!(!stands(s) && cart_log::unread() == [nc.uuid]);
                    level_tick(&mut s.level());
                    assert!(!stands(s) && cart_log::unread().is_empty());
                    // The one on disk is from before the item was in it.
                    crashed(&[HERE]);
                    s.entity_data.clear();
                    for _ in 0..2 {
                        assert!(!stands(s));
                        level_tick(&mut s.level());
                    }
                    assert!(stands(s));
                });
            },
        );
    }

    /// It lay on the ground of a column whose entities came before the port could be told.
    #[test]
    fn the_ground_is_looked_into_for_a_cart_after_a_crash() {
        isolated_assembly(
            "glue::trains::carts::tests::the_ground_is_looked_into_for_a_cart_after_a_crash",
            || {
                riding(STONE, |s, nc, rider| {
                    in_a_chest(s, &nc, rider);
                    let item = cart_log::entry(nc.uuid).unwrap().item;
                    cart_log::item_seen(HERE, item);
                    crashed(&[]);
                    s.rider = None;
                    s.entity_data.clear();
                    for _ in 0..=cart_log::COMES {
                        assert!(!stands(s));
                        level_tick(&mut s.level());
                    }
                    level_tick(&mut s.level());
                    assert!(stands(s));
                });
            },
        );
    }

    #[test]
    fn a_cart_is_saved_with_what_its_bearing_holds_and_leaves_that_as_it_is_picked_up() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_is_saved_with_what_its_bearing_holds_and_leaves_that_as_it_is_picked_up",
            || {
                riding(BEARING_UP, |s, nc, rider| {
                    let stone = s.state(STONE);
                    assert_ne!(s.blocks.get(&HELD), Some(&stone));
                    let key = held_key(nc.uuid);
                    let cabin = with_world(|w| w.dims[0].cabins[0].key).unwrap();
                    let mut older = (*payload(s, rider).unwrap()).clone();
                    assert!(older.cabins.take().is_some(), "from the start");
                    assert!(save_rider(s, rider, Arc::new(older)));
                    cabins::unsaved(0, cabin);
                    cabins::publish(&mut s.level());
                    let saved = payload(s, rider).unwrap().cabins.clone();
                    assert!(saved.is_some());
                    assert_eq!(saved, cabins::to_nbt(&s.level(), key));
                    cabins::from_nbt(&s.level(), key, saved.as_ref());
                    let riding = with_world(|w| w.dims[0].cabins.len());
                    assert_eq!(riding, Some(1), "it rides already");
                    let mut got = None;
                    let taken = take_up(&mut s.level(), &nc, |_, stack| {
                        got = Some(stack);
                        true
                    });
                    assert_eq!(taken, Ok(2));
                    assert_eq!(s.blocks.get(&HELD), Some(&stone), "it came down");
                    assert_eq!(with_world(|w| w.dims[0].cabins.len()), Some(0));
                    let data = item_contraption(&got.unwrap()).unwrap();
                    assert!(get(&data, CABINS).is_none(), "and isn't in the item");
                });
            },
        );
    }

    #[test]
    fn what_a_cart_s_cabin_held_and_gave_is_in_the_log_as_a_file_is_written() {
        isolated_assembly(
            "glue::trains::carts::tests::what_a_cart_s_cabin_held_and_gave_is_in_the_log_as_a_file_is_written",
            || {
                riding(BEARING_UP, |s, nc, rider| {
                    use crate::glue::contraptions::actors;
                    let cabin = with_world(|w| w.dims[0].cabins[0].key).unwrap();
                    let holds = |s: &mut TestServer, n| {
                        let stored = vec![([0; 3], vec![Some(s.stack(COAL, n))].into())];
                        actors::set_carried_storage(0, cabin, stored);
                        cabins::unsaved(0, cabin);
                        cabins::publish(&mut s.level());
                        cabins::to_nbt(&s.level(), held_key(nc.uuid))
                    };
                    let logged = || {
                        let on = cart_log::entry(nc.uuid).unwrap().carried.unwrap();
                        get(&on, CABINS).cloned()
                    };
                    follow_rider(&nc, rider, nc.pos);
                    let first = holds(s, 9);
                    assert_ne!(logged(), first);
                    Carts.world_save_start(&mut s.level());
                    assert_eq!(logged(), first);

                    let mut connected = create_engine::psi::Stationary::default();
                    connected.start_transferring_to(cabin, 1.0);
                    connected.on_content_transferred();
                    with_world(|w| w.dims[0].psis.insert([9, 64, 9], connected));
                    let on = payload(s, rider).unwrap();
                    lend_to_interfaces(&mut s.level(), &[on]);
                    assert!(CARTS.with_borrow(|c| c.lent.is_empty()));
                    let second = holds(s, 4);
                    s.join(8);
                    rider_logged_out(s, 8);
                    assert_eq!(logged(), first, "the chest is not on disk yet");
                    cart_log::column_written(0, [1, 1]);
                    level_tick(&mut s.level());
                    assert_eq!(logged(), second);
                });
            },
        );
    }

    /// The game's file for entities has the cart from before, so the column alone isn't enough.
    #[test]
    fn what_a_cart_s_bearing_held_is_in_the_log_as_it_comes_down() {
        isolated_assembly(
            "glue::trains::carts::tests::what_a_cart_s_bearing_held_is_in_the_log_as_it_comes_down",
            || {
                riding(BEARING_UP, |s, nc, rider| {
                    use crate::glue::contraptions::log;
                    let mut on = (*payload(s, rider).unwrap()).clone();
                    on.storage.clear();
                    let at = [40, 66, 0];
                    put_back(&mut s.level(), rider, [40.5, nc.pos[1], 0.5], on);
                    assert_ne!(s.blocks.get(&at), Some(&s.state(STONE)));
                    cabins::land_waiting(&mut s.level());
                    assert_eq!(s.blocks.get(&at), Some(&s.state(STONE)));
                    assert!(log::has(0, at));
                });
            },
        );
    }

    #[test]
    fn a_picked_up_cart_is_one_item_holding_what_it_carried() {
        isolated_assembly(
            "glue::trains::carts::tests::a_picked_up_cart_is_one_item_holding_what_it_carried",
            || {
                riding(STONE, |s, nc, rider| {
                    let mut stalled = (*payload(s, rider).unwrap()).clone();
                    stalled.stall = Some(stall([0.2, 0.0, 0.0]));
                    assert!(save_rider(s, rider, Arc::new(stalled)));
                    let on = payload(s, rider).unwrap();
                    let mut got = Vec::new();
                    let taken = take_up(&mut s.level(), &nc, |_, stack| {
                        got.push(stack);
                        true
                    });
                    assert_eq!(taken, Ok(on.m.blocks.len()));
                    assert!(payload(s, rider).is_none(), "no second copy");
                    let gone = s.removed.iter().map(|(e, _)| *e).collect::<Vec<_>>();
                    assert_eq!(gone, [rider, nc.entity]);
                    assert!(s.dropped.is_empty());
                    // A second click, or a second player's: the record of the cart is still at
                    // hand, and nothing is given.
                    let again = take_up(&mut s.level(), &nc, |_, _| panic!("given twice"));
                    assert_eq!(again, Err(None));
                    assert!(!hand_over(s, rider, |_| panic!("given twice")));

                    let [stack] = &got[..] else { panic!("{got:?}") };
                    assert_eq!((stack.item().name(s), stack.count()), (ITEM.into(), 1));
                    let data = item_contraption(stack).unwrap();
                    for key in ["Cart", "Main", "Connected", "Length", "StallData"] {
                        assert!(get(&data, key).is_none(), "{key}");
                    }
                    let back =
                        contraption_of(s, &data, |n| super::super::car_of_text(s, n)).unwrap();
                    assert_eq!(back.m.blocks, on.m.blocks);
                    assert_eq!((back.m.mode, back.m.initial), (on.m.mode, on.m.initial));
                    assert_eq!(back.storage, on.storage);
                    assert_eq!(back.glue, on.glue);
                    assert_eq!(back.held, on.held);
                    assert_eq!(back.carried.disabled, on.carried.disabled);
                });
            },
        );
    }

    /// A cart picked up beside the interface that holds it has let go of it where it is put down.
    #[test]
    fn a_cart_picked_up_at_an_interface_lets_go_of_it() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_picked_up_at_an_interface_lets_go_of_it",
            || {
                riding(
                    super::super::test_server::PORTABLE_STORAGE_INTERFACE,
                    |s, nc, rider| {
                        let mut on = (*payload(s, rider).unwrap()).clone();
                        let [a] = &mut on.carried.actors[..] else {
                            panic!("{:?}", on.carried.actors)
                        };
                        (a.interface.working, a.stall) = (Some([0, 65, -2]), true);
                        assert!(save_rider(s, rider, Arc::new(on)));
                        let mut got = None;
                        let taken = take_up(&mut s.level(), &nc, |_, stack| {
                            got = Some(stack);
                            true
                        });
                        assert!(taken.is_ok());
                        let data = item_contraption(&got.unwrap()).unwrap();
                        let back =
                            contraption_of(s, &data, |n| super::super::car_of_text(s, n)).unwrap();
                        let a = &back.carried.actors[0];
                        assert_eq!((a.interface.working, a.stall), (None, false));
                    },
                );
            },
        );
    }

    #[test]
    fn a_dispensed_item_is_a_cart_on_the_rail_and_dropped_elsewhere() {
        isolated_assembly(
            "glue::trains::carts::tests::a_dispensed_item_is_a_cart_on_the_rail_and_dropped_elsewhere",
            || {
                riding(STONE, |s, nc, rider| {
                    let on = payload(s, rider).unwrap();
                    let mut got = None;
                    let taken = take_up(&mut s.level(), &nc, |_, stack| {
                        got = Some(stack);
                        true
                    });
                    assert!(taken.is_ok());
                    let mut stack = got.unwrap();
                    stack.set_count(2).unwrap();
                    let from = [5, 64, 0];
                    let _ = s.dispenser(from, 1);

                    let answer = dispense(&mut s.level(), from, Direction::East, &stack);
                    assert!(s.summons.is_empty(), "no rail, no cart");
                    assert_eq!(answer.unwrap().0.unwrap().count(), 1, "one is dropped");

                    s.place([6, 64, 0], ASSEMBLER_EAST_WEST);
                    let answer = dispense(&mut s.level(), from, Direction::East, &stack);
                    let (left, event) = answer.unwrap();
                    assert_eq!((left.unwrap().count(), event), (1, 1000));
                    let [(kind, at, _)] = &s.summons[..] else {
                        panic!("{:?}", s.summons)
                    };
                    assert_eq!((kind.as_str(), *at), (MINECART, [6.625, 64.1, 0.5]));
                    let rider = s.rider.unwrap();
                    let back = payload(s, rider).unwrap();
                    assert_eq!(back.m.blocks, on.m.blocks);
                    assert_eq!(back.storage, on.storage);
                    assert_eq!(Some(back.cart), s.carts.last().map(|c| c.uuid));
                });
            },
        );
    }

    #[test]
    fn an_empty_hand_on_a_carrying_cart_clicks_with_the_off_hand() {
        isolated_assembly(
            "glue::trains::carts::tests::an_empty_hand_on_a_carrying_cart_clicks_with_the_off_hand",
            || {
                riding(STONE, |s, nc, rider| {
                    let coupling = s.stack(COUPLING_ITEM, 4);
                    let other = s.stack("minecraft:diamond", 1);
                    s.join(1);
                    s.standing.push((1, nc.pos));
                    let player = crate::glue::player_of(s, 1).unwrap();
                    let held = Some(coupling.clone());
                    assert!(crate::glue::items::set_held(s, player, Hand::Off, held));
                    let on = |kind| (kind, nc.entity);
                    let (main, off) = (Hand::Main, Hand::Off);
                    let with = |hand| Some((hand, COUPLING_ITEM.to_owned()));
                    let click = |s: &mut TestServer, kind, hand, stack: Option<&ItemStack>| {
                        clicked_with(s, player, on(kind), hand, stack)
                    };
                    assert_eq!(click(s, MINECART, main, Some(&coupling)), with(main));
                    assert_eq!(click(s, MINECART, off, Some(&coupling)), with(off));
                    assert_eq!(click(s, MINECART, main, Some(&other)), with(off));
                    for used in ["minecraft:water_bucket", "create:goggles"].map(|i| s.stack(i, 1))
                    {
                        let used = Some(&used);
                        assert_eq!(click(s, MINECART, main, used), None, "{used:?}");
                    }
                    assert_eq!(click(s, MINECART, main, None), with(off));
                    let picked = s.stack(ITEM, 1);
                    assert_eq!(click(s, MINECART, main, Some(&picked)), with(off));
                    let stone = s.state(STONE).block();
                    s.block_items.push((stone, other.item()));
                    assert_eq!(click(s, MINECART, main, Some(&other)), with(off));
                    let chest = "minecraft:chest_minecart";
                    assert_eq!(click(s, chest, main, None), None, "it opens");
                    s.sneaking = true;
                    assert_eq!(click(s, MINECART, main, None), None, "the off hand's comes");
                    s.sneaking = false;
                    rider.stop_riding(s);
                    assert_eq!(click(s, MINECART, main, None), None, "one gets on");
                });
            },
        );
    }

    /// `CouplingHandlerClient.selectedCart` is the client's own.
    #[test]
    fn a_first_cart_is_forgotten_when_its_player_leaves() {
        isolated_assembly(
            "glue::trains::carts::tests::a_first_cart_is_forgotten_when_its_player_leaves",
            || {
                riding(STONE, |s, nc, _| {
                    s.join(1);
                    crate::glue::clients::joined(s, 1);
                    let player = crate::glue::player_of(s, 1).unwrap();
                    let chosen = || SELECTED.with(|c| c.get(player));
                    click_coupling(&mut s.level(), player, Hand::Main, &nc);
                    assert_eq!(chosen(), Some(nc.entity));
                    crate::glue::clients::left(1);
                    crate::glue::clients::joined(s, 1);
                    assert_eq!(chosen(), None);
                });
            },
        );
    }

    /// `CartAssemblerBlockItem.useOn`: nothing is placed off a rail, on the client too.
    #[test]
    fn a_client_places_an_assembler_on_a_rail_alone() {
        isolated_assembly(
            "glue::trains::carts::tests::a_client_places_an_assembler_on_a_rail_alone",
            || {
                const RAIL: &str = "minecraft:rail[shape=east_west,waterlogged=false]";
                const BEND: &str = "minecraft:rail[shape=south_east,waterlogged=false]";
                let extra = [(RAIL, 0), (BEND, 1)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    r.block_key("minecraft:rail");
                });
                with_test_world(world, || {
                    for (on, placed) in [(RAIL, true), (BEND, false), (STONE, false)] {
                        s.place([3, 64, 3], on);
                        let answer = predict_assembler(&s, [3, 64, 3]);
                        assert_eq!(answer.consumes_action(), placed, "{on}");
                    }
                });
            },
        );
    }

    #[test]
    fn a_contraption_is_let_off_only_while_it_is_in_the_level() {
        isolated_assembly(
            "glue::trains::carts::tests::a_contraption_is_let_off_only_while_it_is_in_the_level",
            || {
                riding(STONE, |s, nc, _| {
                    let resident = nc.entity.id();
                    assert!(!on_its_way(s, CONTRAPTION, resident, resident));
                    s.saves_apart = true;
                    assert!(on_its_way(s, CONTRAPTION, 9999, resident));
                    let gone = super::super::test_server::GONE;
                    assert!(!on_its_way(s, CONTRAPTION, 9999, gone), "its cart is gone");
                    assert!(!on_its_way(s, "minecraft:zombie", 9999, resident));
                });
            },
        );
    }

    #[test]
    fn a_cart_whose_item_is_not_taken_keeps_everything() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_whose_item_is_not_taken_keeps_everything",
            || {
                riding(STONE, |s, nc, rider| {
                    let on = payload(s, rider).unwrap();
                    assert_eq!(take_up(&mut s.level(), &nc, |_, _| false), Err(None));
                    assert_eq!(payload(s, rider).as_deref(), Some(&*on));
                    assert!(s.removed.is_empty() && s.mounted.is_some());
                    assert_eq!(rider_of(&s.level(), &nc), Some(rider));
                    assert!(take_up(&mut s.level(), &nc, |_, _| true).is_ok());
                });
            },
        );
    }

    #[test]
    fn a_cart_carrying_a_spawner_is_not_picked_up() {
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_carrying_a_spawner_is_not_picked_up",
            || {
                riding(SPAWNER, |s, nc, rider| {
                    let refused = take_up(&mut s.level(), &nc, |_, _| panic!("given"));
                    assert_eq!(refused, Err(Some(mounted::ILLEGAL_PICKUP)));
                    assert!(payload(s, rider).is_some() && s.removed.is_empty());
                });
            },
        );
    }

    #[test]
    fn a_coupled_cart_is_not_picked_up() {
        isolated_assembly(
            "glue::trains::carts::tests::a_coupled_cart_is_not_picked_up",
            || {
                riding(STONE, |s, nc, rider| {
                    let mut on = (*payload(s, rider).unwrap()).clone();
                    on.link = Some(coupling::Link {
                        main: nc.uuid,
                        connected: 21,
                        length: 2.0,
                        contraption: true,
                    });
                    assert!(save_rider(s, rider, Arc::new(on)));
                    let refused = take_up(&mut s.level(), &nc, |_, _| panic!("given"));
                    assert_eq!(refused, Err(None));
                });
            },
        );
    }

    #[test]
    fn an_item_a_client_could_not_read_is_not_made() {
        isolated_assembly(
            "glue::trains::carts::tests::an_item_a_client_could_not_read_is_not_made",
            || {
                riding(STONE, |s, nc, rider| {
                    for (bytes, fits) in [(2_100_000, false), (2_000_000, true)] {
                        let mut on = (*payload(s, rider).unwrap()).clone();
                        let stack = on.storage[0].1[1].as_mut().unwrap();
                        let big = Tag::ByteArray(vec![0; bytes]);
                        crate::glue::items::set_custom(stack, &[("big", Some(big))]);
                        let on = Arc::new(on);
                        assert!(save_rider(s, rider, on.clone()));
                        let taken = take_up(&mut s.level(), &nc, |_, _| fits);
                        if fits {
                            assert_eq!(taken, Ok(on.m.blocks.len()));
                        } else {
                            assert_eq!(taken, Err(Some(mounted::TOO_BIG)));
                            assert_eq!(payload(s, rider), Some(on));
                            assert!(s.removed.is_empty());
                        }
                    }
                });
            },
        );
    }

    #[test]
    fn an_item_with_no_room_for_it_is_thrown_at_the_player() {
        isolated_assembly(
            "glue::trains::carts::tests::an_item_with_no_room_for_it_is_thrown_at_the_player",
            || {
                let (mut s, _) = TestServer::with_carts(&[], |_| {});
                s.fake.join(7, 70);
                let player = PlayersHost::player(&s, 7).unwrap();
                let item = s.stack_of(ITEM, 1);
                assert_eq!(
                    crate::glue::items::place_back(&mut s, player, item.clone()),
                    None
                );
                let slots = &mut s.fake.players.get_mut(7).unwrap().slots;
                assert_eq!(slots.values().map(ItemStack::count).sum::<u32>(), 1);
                let diamond = s.stack_of("minecraft:diamond", 64);
                let slots = &mut s.fake.players.get_mut(7).unwrap().slots;
                *slots = (0..36).map(|i| (i, diamond.clone())).collect();
                assert_eq!(crate::glue::items::place_back(&mut s, player, item), None);
                assert_eq!(s.dropped.iter().map(|d| d.1).collect::<Vec<_>>(), [1]);
                let slots = &s.fake.players.get_mut(7).unwrap().slots;
                assert_eq!(slots.values().map(ItemStack::count).sum::<u32>(), 36 * 64);
            },
        );
    }

    #[test]
    fn the_wrench_turns_a_placed_assembler_across_its_rail() {
        isolated_assembly(
            "glue::trains::carts::tests::the_wrench_turns_a_placed_assembler_across_its_rail",
            || {
                const PLAYER: u128 = 0xfeed;
                let (mut s, world) = TestServer::with_carts(&[], register_attachments);
                s.join(PLAYER);
                let player = s.player(PLAYER).unwrap();
                s.place(ASSEMBLER_POS, ASSEMBLER_EAST_WEST);
                let (north_south, backwards) = (
                    s.state(ASSEMBLER_NORTH_SOUTH),
                    s.state(ASSEMBLER_EAST_WEST_BACKWARDS),
                );
                with_test_world(world, || {
                    let mut lv = s.level();
                    // `ControllerRailBlock.rotate(CLOCKWISE_90)`: east-west becomes north-south
                    // with `backwards` as it was; turning back flips it.
                    wrench_assembler(&mut lv, player, ASSEMBLER_POS, false);
                    assert_eq!(lv.block_state(ASSEMBLER_POS), Some(north_south));
                    wrench_assembler(&mut lv, player, ASSEMBLER_POS, false);
                    assert_eq!(lv.block_state(ASSEMBLER_POS), Some(backwards));
                });
            },
        );
    }

    #[test]
    fn the_wrench_turns_a_controller_rail_only_onto_a_rigid_support() {
        isolated_assembly(
            "glue::trains::carts::tests::the_wrench_turns_a_controller_rail_only_onto_a_rigid_support",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register_attachments);
                let rail = s.state(CONTROLLER_RAIL);
                let turned = s.state(CONTROLLER_RAIL_TURNED);
                s.place(ASSEMBLER_POS, CONTROLLER_RAIL);
                with_test_world(world, || {
                    let mut lv = s.level();
                    // `isStableWith` needs a rigid block below: none of the turns is, so the
                    // rail stays as it is.
                    wrench_controller_rail(&mut lv, ASSEMBLER_POS);
                    assert_eq!(lv.block_state(ASSEMBLER_POS), Some(rail));
                    s.place(
                        [ASSEMBLER_POS[0], ASSEMBLER_POS[1] - 1, ASSEMBLER_POS[2]],
                        STONE,
                    );
                    let mut lv = s.level();
                    // `rotate(CLOCKWISE_90)`: east-west, pointing west along x, so `backwards`
                    // is cycled.
                    wrench_controller_rail(&mut lv, ASSEMBLER_POS);
                    assert_eq!(lv.block_state(ASSEMBLER_POS), Some(turned),);
                });
            },
        );
    }

    #[test]
    fn a_click_reaches_a_carts_deployer_by_its_rider_from_a_player_in_reach() {
        isolated_assembly(
            "glue::trains::carts::tests::a_click_reaches_a_carts_deployer_by_its_rider_from_a_player_in_reach",
            || {
                use create_engine::deployer::Deployer;
                const PLAYER: u128 = 0xfeed;
                let (mut s, world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                let local = [0, 1, 0];
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([0, 65, 0], DEPLOYER);
                s.join(PLAYER);
                let player = s.player(PLAYER).unwrap();
                let diamond = s
                    .item_key(&Identifier::parse("minecraft:diamond").unwrap())
                    .unwrap();
                s.fake
                    .join(PLAYER, 100)
                    .slots
                    .insert(0, ItemStack::new(diamond, 2).unwrap());
                let in_hand =
                    |s: &mut TestServer| s.fake.join(PLAYER, 100).main_hand().map(ItemStack::count);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let mut on = (*payload(&mut s, rider).unwrap()).clone();
                    on.held = Some(Tag::List(vec![Tag::Compound(Compound::from([
                        ("pos".into(), Tag::IntArray(local.to_vec())),
                        ("size".into(), Tag::Int(0)),
                        ("items".into(), Tag::List(Vec::new())),
                        (
                            "held".into(),
                            Tag::Compound(Compound::from([(
                                "deployer".into(),
                                crate::glue::processing::deployers_to_nbt(&[(
                                    [0; 3],
                                    Deployer::default(),
                                )]),
                            )])),
                        ),
                    ]))]));
                    assert!(save_rider(&mut s, rider, Arc::new(on)));
                    let click = |s: &mut TestServer, id: u32, at: [i32; 3]| {
                        actors::click_cart(
                            &mut s.level(),
                            player,
                            crate::platform::Hand::Main,
                            id,
                            at,
                        );
                        in_hand(s)
                    };
                    let near = (PLAYER, [2.5, 64.0, 0.5]);

                    // Nowhere to measure the reach from.
                    assert_eq!(click(&mut s, rider.id(), local), Some(2));
                    // Past `ContraptionInteractionPacket`'s range + 10 + the structure's size.
                    s.standing = vec![(PLAYER, [40.5, 64.0, 0.5])];
                    assert_eq!(click(&mut s, rider.id(), local), Some(2));
                    s.standing = vec![near];
                    // A spectator's click is not trusted (`ContraptionHandlerClient` skips them).
                    s.spectators.push(player.entity());
                    assert_eq!(click(&mut s, rider.id(), local), Some(2));
                    s.spectators.clear();
                    // No contraption entity with that id; no block at that offset.
                    assert_eq!(click(&mut s, rider.id() + 1000, local), Some(2));
                    assert_eq!(click(&mut s, nc.entity.id(), local), Some(2));
                    assert_eq!(click(&mut s, rider.id(), [5, 5, 5]), Some(2));
                    // In reach, on the deployer: it takes the diamonds, and gives them back to
                    // an empty hand.
                    assert_eq!(click(&mut s, rider.id(), local), None);
                    assert_eq!(click(&mut s, rider.id(), local), Some(2));
                });
            },
        );
    }

    /// The menu of a container on a cart reads the cart's blocks by the cart's own numbers,
    /// which are not those of an anchor's structure.
    #[test]
    fn a_carts_containers_are_read_as_the_blocks_they_are() {
        isolated_assembly(
            "glue::trains::carts::tests::a_carts_containers_are_read_as_the_blocks_they_are",
            || {
                use crate::glue::contraptions::carried::Source;
                use crate::glue::contraptions::mounted_menu::read;
                let (mut s, world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([0, 65, 0], BARREL);
                let (stone, barrel) = (s.state(STONE), s.state(BARREL));
                crate::glue::contraptions::num(stone);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let (blocks, _) = read(&mut s, Source::Cart { rider }).unwrap();
                    assert!(blocks.contains(&([0, 1, 0], Some(barrel))), "{blocks:?}");
                });
            },
        );
    }

    /// A hopper ticks before the cart's storage is lent to the tick's logistics, a chute after:
    /// both reach the cart's own items and tanks, and an abort undoes every write.
    #[test]
    fn a_fixed_interface_reaches_a_carts_storage_lent_or_not() {
        isolated_assembly(
            "glue::trains::carts::tests::a_fixed_interface_reaches_a_carts_storage_lent_or_not",
            || {
                use crate::glue::contraptions::interface;
                use crate::glue::trains::test_server::{
                    PORTABLE_FLUID_INTERFACE, PORTABLE_STORAGE_INTERFACE,
                };
                use crate::platform::ItemResource;
                use create_engine::tank::{Fluid, Multi, Tank};
                let (mut s, world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([0, 65, 0], STONE);
                let (items_at, fluids_at) = ([9, 64, 9], [9, 64, 5]);
                s.place(items_at, PORTABLE_STORAGE_INTERFACE);
                s.place(fluids_at, PORTABLE_FLUID_INTERFACE);
                let diamond = s
                    .item_key(&Identifier::parse("minecraft:diamond").unwrap())
                    .unwrap();
                let key = held_key(nc.uuid);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let mut on = (*payload(&mut s, rider).unwrap()).clone();
                    let five = ItemStack::new(diamond, 5);
                    on.storage = vec![([0, 2, 0], vec![five.clone(), five, None].into())];
                    let tank = Multi {
                        width: 1,
                        height: 1,
                        window: false,
                        tank: Tank {
                            fluid: Some(Fluid::Water),
                            amount: 900,
                        },
                    };
                    on.held = Some(crate::glue::contraptions::actors::saved_test_tank(tank));
                    assert!(save_rider(&mut s, rider, Arc::new(on)));
                    for at in [items_at, fluids_at] {
                        let mut connected = create_engine::psi::Stationary::default();
                        connected.start_transferring_to(key, 1.0);
                        with_world(|w| w.dims[0].psis.insert(at, connected));
                    }
                    let level = s.level().level;
                    let items = interface::items(level, 0, items_at);
                    let fluids = interface::fluids(level, 0, fluids_at);
                    let r = ItemResource::of(&ItemStack::new(diamond, 1).unwrap());
                    let counts = |s: &mut TestServer| {
                        [0, 1, 2]
                            .map(|i| items.amount(s, i))
                            .into_iter()
                            .chain([fluids.amount(s, 0)])
                            .collect::<Vec<_>>()
                    };
                    for lent in [false, true] {
                        if lent {
                            let on = payload(&mut s, rider).unwrap();
                            lend_to_interfaces(&mut s.level(), &[on]);
                            assert!(cart_lent(rider).is_some());
                        }
                        let before = counts(&mut s);
                        let shared = |s: &TestServer, pos, kind| {
                            let at = interface::At { level, dim: 0, pos };
                            at.connected(s, kind).unwrap()
                        };
                        let x = shared(&s, items_at, Block::PortableStorageInterface);
                        let y = shared(&s, fluids_at, Block::PortableFluidInterface);
                        for keep in [false, true] {
                            let _ = s.transaction(|host, tx| {
                                assert_eq!(x.extract(host, tx, 0, &r, 1).unwrap(), 1);
                                assert_eq!(x.extract(host, tx, 1, &r, 2).unwrap(), 2);
                                assert_eq!(x.insert(host, tx, 2, &r, 3).unwrap(), 3);
                                assert_eq!(y.drain(host, tx, 0, Fluid::Water, 200).unwrap(), 200);
                                assert_eq!(y.drain(host, tx, 0, Fluid::Water, 100).unwrap(), 100);
                                if keep { Ok(()) } else { Err(()) }
                            });
                            let now = counts(&mut s);
                            if keep {
                                assert_eq!(
                                    now,
                                    [before[0] - 1, before[1] - 2, before[2] + 3, before[3] - 300],
                                    "lent {lent}"
                                );
                            } else {
                                assert_eq!(now, before, "lent {lent}");
                            }
                        }
                        if lent {
                            use crate::glue::contraptions::actors;
                            let held = actors::own_stacks(0, key);
                            let held = held.iter().map(ItemStack::count).collect::<Vec<_>>();
                            assert_eq!(held, [3, 1, 6], "the lent storage took the writes");
                            assert_eq!(actors::carried_tanks(0, key)[0].mounted().tank.amount, 300);
                            Carts.write_entities(&mut s.level());
                        }
                    }
                    let on = payload(&mut s, rider).unwrap();
                    let left: Vec<_> = on.storage[0]
                        .1
                        .iter()
                        .map(|s| s.as_ref().map(ItemStack::count))
                        .collect();
                    assert_eq!(left, [Some(3), Some(1), Some(6)]);
                    let tanks = cart_tanks(&mut s, rider).unwrap();
                    assert_eq!(tanks[0].mounted().tank.amount, 300);
                });
            },
        );
    }

    /// A depot's stack and a creative crate's supply on a cart, whose own storage they aren't
    /// saved with, are reached all the same, lent or not.
    #[test]
    fn a_fixed_interface_reaches_a_carts_depot_and_creative_crate() {
        isolated_assembly(
            "glue::trains::carts::tests::a_fixed_interface_reaches_a_carts_depot_and_creative_crate",
            || {
                use crate::glue::contraptions::{actors, interface};
                use crate::glue::trains::test_server::PORTABLE_STORAGE_INTERFACE;
                use crate::platform::ItemResource;
                let (mut s, world) =
                    TestServer::with_carts(&[[0.5, 64.0, 0.5]], register_attachments);
                let nc = cart(&s, 0);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([0, 65, 0], STONE);
                let pos = [9, 64, 9];
                s.place(pos, PORTABLE_STORAGE_INTERFACE);
                let five = s.stack("minecraft:diamond", 5);
                let saved = actors::saved_depot_crate_and_tank(&s, &five);
                let [diamond, stone] =
                    [five, s.stack("minecraft:stone", 1)].map(|stack| ItemResource::of(&stack));
                let key = held_key(nc.uuid);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let mut on = (*payload(&mut s, rider).unwrap()).clone();
                    let barrel: actors::Stored = vec![None].into();
                    on.storage = vec![([0, 2, 0], barrel)];
                    on.held = Some(saved);
                    assert!(save_rider(&mut s, rider, Arc::new(on)));
                    let mut connected = create_engine::psi::Stationary::default();
                    connected.start_transferring_to(key, 1.0);
                    with_world(|w| w.dims[0].psis.insert(pos, connected));
                    let level = s.level().level;
                    let mut left = 5;
                    for lent in [false, true] {
                        if lent {
                            let on = payload(&mut s, rider).unwrap();
                            lend_to_interfaces(&mut s.level(), &[on]);
                        }
                        let at = interface::At { level, dim: 0, pos };
                        let x = at.connected(&s, Block::PortableStorageInterface).unwrap();
                        for keep in [false, true] {
                            let _ = s.transaction(|host, tx| {
                                // The barrel's slot, the depot's, the crate's two.
                                assert_eq!(x.extract(host, tx, 1, &diamond, 3).unwrap(), 3);
                                assert_eq!(x.insert(host, tx, 1, &diamond, 1).unwrap(), 1);
                                assert_eq!(x.extract(host, tx, 2, &stone, 64).unwrap(), 64);
                                assert_eq!(x.insert(host, tx, 3, &diamond, 9).unwrap(), 9);
                                if keep { Ok(()) } else { Err(()) }
                            });
                            left -= 2 * u32::from(keep);
                            let items = interface::items(level, 0, pos);
                            let now = [0, 1, 2, 3].map(|i| items.amount(&mut s, i));
                            assert_eq!(now, [0, left, 64, 0], "lent {lent}, kept {keep}");
                        }
                        if lent {
                            Carts.write_entities(&mut s.level());
                        }
                        let on = payload(&mut s, rider).unwrap();
                        assert_eq!(on.storage.len(), 1, "the barrel's alone");
                    }
                });
            },
        );
    }

    #[test]
    fn uuids_keep_their_bits_as_four_ints() {
        let u = 0x0123_4567_89ab_cdef_fedc_ba98_7654_3210u128;
        assert_eq!(
            uuid_ints(u),
            vec![
                0x0123_4567,
                0x89ab_cdef_u32 as i32,
                0xfedc_ba98_u32 as i32,
                0x7654_3210
            ]
        );
        assert_eq!(uuid_of(&uuid_ints(u)), Some(u));
    }

    mod cart_use_probe {
        use super::super::*;
        use crate::api::contraptions as api;
        use crate::glue::processing::stacks;
        use std::cell::{Cell, RefCell};

        pub(super) const ITEM: &str = "example:cart_pattern_schematic";

        #[derive(Clone, Copy, PartialEq, Eq)]
        pub(super) enum Mode {
            Set,
            Clear,
            /// The structure's entity dies, and the click goes on.
            Kill,
        }

        #[derive(Debug, PartialEq, Eq)]
        pub(super) struct Seen {
            pub stack: String,
            pub state: String,
            pub local: [i32; 3],
            pub actors: Vec<([i32; 3], String)>,
            pub count: Option<usize>,
        }

        thread_local! {
            static MODE: Cell<Mode> = const { Cell::new(Mode::Set) };
            static LOG: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
        }

        pub(super) fn set_mode(mode: Mode) {
            MODE.with(|m| m.set(mode));
        }

        pub(super) fn take_log() -> Vec<Seen> {
            LOG.with_borrow_mut(std::mem::take)
        }

        fn callback(host: &mut dyn ServerHost, q: &api::ContraptionUse<'_>) -> bool {
            let mode = MODE.with(Cell::get);
            let stack = stacks::id(host, q.stack);
            let state = host.block_state_string(q.state).unwrap_or_default();
            if mode == Mode::Kill {
                use crate::glue::contraptions::actors::Clicked;
                let Clicked::Cart { rider, .. } = q.contraption.clicked else {
                    panic!("not a cart: {:?}", q.contraption.clicked);
                };
                assert!(rider.discard(host));
                assert!(api::actors(host, q.contraption).is_none());
            }
            let actors: Vec<_> = api::actors(host, q.contraption)
                .unwrap_or_default()
                .into_iter()
                .map(|a| {
                    (
                        a.local,
                        host.block_state_string(a.state).unwrap_or_default(),
                    )
                })
                .collect();
            let locals: Vec<[i32; 3]> = actors.iter().map(|(local, _)| *local).collect();
            let count = match mode {
                Mode::Set | Mode::Kill => {
                    api::set_deployer_filters(host, q.contraption, &locals, Some(q.stack))
                }
                Mode::Clear => api::set_deployer_filters(host, q.contraption, &locals, None),
            };
            LOG.with_borrow_mut(|log| {
                log.push(Seen {
                    stack,
                    state,
                    local: q.local,
                    actors,
                    count,
                })
            });
            mode != Mode::Kill
        }

        pub(super) fn register(r: &mut dyn Registrar) {
            api::register_contraption_use(r, ITEM, callback).unwrap();
        }
    }

    fn register_attachments_with_cart_probe(r: &mut dyn Registrar) {
        register_attachments(r);
        cart_use_probe::register(r);
    }

    /// The carried record of the block at offset `local` in `tag`.
    fn carried_record(tag: &Option<Tag>, local: [i32; 3]) -> Compound {
        let Some(Tag::List(blocks)) = tag else {
            panic!("no carried blocks");
        };
        for block in blocks {
            let Tag::Compound(block) = block else {
                continue;
            };
            let Some(Tag::IntArray(pos)) = block.get(&"pos".into()) else {
                continue;
            };
            if pos.as_slice() == local {
                let Some(Tag::Compound(held)) = block.get(&"held".into()) else {
                    panic!("no held record at {local:?}");
                };
                return held.clone();
            }
        }
        panic!("no block at {local:?}: {tag:?}");
    }

    #[test]
    fn a_cart_items_use_hook_sets_and_clears_its_deployers_filter() {
        use crate::glue::items::filters;
        use crate::glue::logistics::{FILTER_SHOWN, carried::FILTER};
        use crate::glue::processing::stacks;
        use crate::glue::world::note_level;
        use crate::platform::{Hand, ServerHost, Tag};
        use cart_use_probe::{Mode, Seen};

        isolated_assembly(
            "glue::trains::carts::tests::a_cart_items_use_hook_sets_and_clears_its_deployers_filter",
            || {
                let (mut s, world) = TestServer::with_carts_and_items(
                    &[[0.5, 64.0, 0.5]],
                    &[cart_use_probe::ITEM],
                    register_attachments_with_cart_probe,
                );
                const PLAYER: u128 = 0xca47;
                let nc = cart(&s, 0);
                let probe = s.stack(cart_use_probe::ITEM, 1);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([0, 65, 0], DEPLOYER);
                s.join(PLAYER);
                let player = (&s as &dyn ServerHost).players().server_players()[0];
                with_test_world(world, || {
                    note_level(s.level().level, 0);
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let local = [0, 1, 0];
                    let mut on = (*payload(&mut s, rider).unwrap()).clone();
                    assert!(on.m.blocks.iter().any(|(o, _)| *o == local));
                    on.held = Some(Tag::List(vec![Tag::Compound(Compound::from([
                        ("pos".into(), Tag::IntArray(local.to_vec())),
                        ("size".into(), Tag::Int(0)),
                        ("items".into(), Tag::List(Vec::new())),
                        (
                            "held".into(),
                            Tag::Compound(Compound::from([
                                ("block".into(), Tag::String("deployer".into())),
                                (
                                    "deployer".into(),
                                    crate::glue::processing::deployers_to_nbt(&[(
                                        [0; 3],
                                        create_engine::deployer::Deployer::default(),
                                    )]),
                                ),
                            ])),
                        ),
                    ]))]));
                    assert!(save_rider(&mut s, rider, Arc::new(on)));

                    let new_filter = filters::filter_of(&s, &probe);
                    let new_tag = filters::filter_to_nbt(&s, &new_filter).unwrap();
                    s.standing = vec![(PLAYER, [2.5, 64.0, 0.5])];
                    s.act(PLAYER, Some(&probe));
                    s.swings.clear();
                    cart_use_probe::set_mode(Mode::Set);
                    actors::click_cart(&mut s.level(), player, Hand::Main, rider.id(), local);
                    let seen = cart_use_probe::take_log();
                    assert_eq!(
                        seen,
                        [Seen {
                            stack: cart_use_probe::ITEM.into(),
                            state: DEPLOYER.into(),
                            local,
                            actors: vec![(local, DEPLOYER.into())],
                            count: Some(1),
                        }]
                    );
                    assert_eq!(s.swings, [(Hand::Main, true)]);
                    let hand = crate::glue::items::held(&s, player, Hand::Main).unwrap();
                    assert_eq!(stacks::id(&s, &hand), cart_use_probe::ITEM);
                    assert_eq!(hand.count(), 1);
                    let on = payload(&mut s, rider).unwrap();
                    let record = carried_record(&on.held, local);
                    assert_eq!(
                        record.get(&"block".into()),
                        Some(&Tag::String("deployer".into()))
                    );
                    let engine = match record.get(&"engine".into()) {
                        Some(Tag::Compound(c)) => c,
                        other => panic!("no carried engine: {other:?}"),
                    };
                    assert_eq!(engine.get(&FILTER.into()), Some(&new_tag));
                    let own = match record.get(&"own".into()) {
                        Some(Tag::Compound(c)) => c,
                        other => panic!("no carried own data: {other:?}"),
                    };
                    assert_eq!(own.get(&FILTER.into()), Some(&new_tag));
                    assert_eq!(
                        own.get(&FILTER_SHOWN.into()),
                        Some(&Tag::String(cart_use_probe::ITEM.into()))
                    );

                    s.act(PLAYER, Some(&probe));
                    cart_use_probe::set_mode(Mode::Clear);
                    actors::click_cart(&mut s.level(), player, Hand::Main, rider.id(), local);
                    let seen = cart_use_probe::take_log();
                    assert_eq!(seen.len(), 1);
                    assert_eq!(seen[0].count, Some(1));
                    let on = payload(&mut s, rider).unwrap();
                    let record = carried_record(&on.held, local);
                    assert_eq!(
                        record.get(&"block".into()),
                        Some(&Tag::String("deployer".into()))
                    );
                    let engine = match record.get(&"engine".into()) {
                        Some(Tag::Compound(c)) => c,
                        None => panic!("engine data was kept for landing"),
                        other => panic!("bad carried engine: {other:?}"),
                    };
                    assert_eq!(engine.get(&FILTER.into()), None);
                    let own = match record.get(&"own".into()) {
                        Some(Tag::Compound(c)) => c,
                        None => panic!("own data was kept for landing"),
                        other => panic!("bad carried own data: {other:?}"),
                    };
                    assert_eq!(own.get(&FILTER.into()), None);
                    assert_eq!(own.get(&FILTER_SHOWN.into()), None);

                    // The dead structure takes nothing from the hand.
                    s.act(PLAYER, Some(&probe));
                    cart_use_probe::set_mode(Mode::Kill);
                    actors::click_cart(&mut s.level(), player, Hand::Main, rider.id(), local);
                    assert_eq!(cart_use_probe::take_log()[0].count, None);
                    let hand = crate::glue::items::held(&s, player, Hand::Main).unwrap();
                    assert_eq!(stacks::id(&s, &hand), cart_use_probe::ITEM);
                });
            },
        );
    }

    #[test]
    fn a_fuel_tank_survives_a_carts_save_and_load() {
        use crate::glue::contraptions::mounted_fluids::fixture;
        use create_engine::tank::Fluid;

        isolated_assembly(
            "glue::trains::carts::tests::a_fuel_tank_survives_a_carts_save_and_load",
            || {
                let (mut s, world) = fixture::cart_server(&[[0.5, 64.0, 0.5]]);
                let nc = cart(&s, 0);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([0, 65, 0], STONE);
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let mut on = (*payload(&mut s, rider).unwrap()).clone();
                    let key = held_key(nc.uuid);
                    actors::storage_from_nbt(
                        &s.level(),
                        key,
                        Some(&fixture::mixed_carried(4_000, 1_000)),
                    );
                    on.held = actors::held_to_nbt(&s.level(), key);
                    assert!(on.held.is_some());
                    assert!(save_rider(&mut s, rider, Arc::new(on)));
                    let tanks = cart_tanks(&mut s, rider).unwrap();
                    assert_eq!(tanks.len(), 2);
                    assert_eq!(tanks[0].mounted().tank.fluid, Some(Fluid::Water));
                    assert_eq!(tanks[0].mounted().tank.amount, 4_000);
                    assert_eq!(tanks[1].mounted().tank.fluid, Some(Fluid::Lava));
                    assert_eq!(tanks[1].mounted().tank.amount, 1_000);
                    assert_eq!(tanks[1].block(), Some(fixture::TANK));

                    let mut changed = tanks;
                    if let actors::CarriedTank::Addon { block, tank } = &changed[1] {
                        let mut tank = *tank;
                        tank.tank.amount = 800;
                        changed[1] = actors::CarriedTank::Addon {
                            block: block.clone(),
                            tank,
                        };
                    }
                    set_cart_tanks(&mut s, rider, &changed);
                    let now = cart_tanks(&mut s, rider).unwrap();
                    assert_eq!(now[0].mounted().tank.amount, 4_000);
                    assert_eq!(now[1].mounted().tank.amount, 800);
                });
            },
        );
    }
    #[test]
    fn a_cart_keeps_the_block_an_addons_actor_changed() {
        use crate::api::contraptions::{self as api, MovementEvent};
        const LIT: [&str; 2] = ["example:lamp[lit=false]", "example:lamp[lit=true]"];
        isolated_assembly(
            "glue::trains::carts::tests::a_cart_keeps_the_block_an_addons_actor_changed",
            || {
                let positions = [[0.5, 64.0, 0.5]];
                let states = [(LIT[0], 0), (LIT[1], 1)];
                let (mut s, world) = TestServer::with_extra_states(&positions, &states, |r| {
                    register_attachments(r);
                    r.block_key("example:lamp");
                    api::register_movement_behaviour(r, "example:lamp", |host, c, event| {
                        use crate::platform::HostBlockStates as _;
                        let to = match event {
                            MovementEvent::Tick => "true",
                            MovementEvent::StopMoving => "false",
                            _ => return,
                        };
                        let now = c.block(c.local).unwrap();
                        let lit = now.with(&host.block_states(), "lit", to).unwrap();
                        assert!(c.set_block(host, c.local, lit));
                    })
                    .unwrap();
                });
                let nc = cart(&s, 0);
                s.place(ASSEMBLER_POS, ASSEMBLER);
                s.place([0, 65, 0], LIT[0]);
                let [dark, lit] = LIT.map(|name| s.state(name));
                with_test_world(world, || {
                    assemble(&mut s.level(), ASSEMBLER_POS, Axis::X, false, &nc);
                    let rider = s.rider.expect("assembly must spawn a rider");
                    let mut on = (*payload(&mut s, rider).unwrap()).clone();
                    tick_cart_actors(&mut s.level(), &nc, &mut on);
                    let states = on.m.blocks.iter().map(|b| super::super::car_state(b.1));
                    assert!(states.into_iter().any(|now| now == Some(lit)));

                    // Its controls stop it: the cart keeps what it changes then.
                    assert!(save_rider(&mut s, rider, Arc::new(on.clone())));
                    CARTS.with_borrow_mut(|c| {
                        let known = Known {
                            dim: 0,
                            entity: nc.entity,
                            rider: Some(rider),
                            pos: nc.pos,
                            prev: nc.pos,
                        };
                        c.known.insert(nc.uuid, known);
                    });
                    actors::debug_controls(&mut s.level(), None, [0, 64, 0], Some(None));
                    let off = payload(&mut s, rider).unwrap();
                    let states = off.m.blocks.iter().map(|b| super::super::car_state(b.1));
                    assert!(states.into_iter().any(|now| now == Some(dark)));

                    // What it changes as it stops lands.
                    put_back(&mut s.level(), rider, [0.5, 64.0, 0.5], on);
                    assert_eq!(s.level().block_state([0, 65, 0]), Some(dark));
                });
            },
        );
    }
}
