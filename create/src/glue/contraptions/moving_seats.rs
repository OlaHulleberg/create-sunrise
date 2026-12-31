//! Sitting on a moving structure's seats (`Contraption.seats`, `AbstractContraptionEntity`): a
//! click on one of its seats seats the player, or the mob they lead (`handlePlayerInteraction`,
//! `addSittingPassenger`), and a seat's rider rides along as the structure moves and turns
//! (`positionRider`, `getPassengerPosition`). Create seats them on the contraption entity; here,
//! as a carriage's seats do (`trains::riding`), on an empty item display tagged
//! `create.contraption_seat` that the server puts at the seat each tick, and each client where it
//! draws the seat (`contacts`). Getting off puts the
//! rider where Create does (`ContraptionDismountLocation`). As a structure assembles, whoever sits
//! on one of its seats rides along on it (`Contraption.moveSeat`); as it is put back, its riders sit
//! on the seats placed (`addPassengersToWorld`), the others getting off.
//!
//! A mob is saved on its stand-in, which keeps the seat it stands for (`seatMapping`): back with its
//! chunk, it takes the seat again once the structure stands. One that comes back with a player's file
//! is discarded, and the player takes their seat again (`rejoin`). A mob's own vehicle attachment
//! can't be read, so a mob on a turned seat sits as one whose attachment is at its feet.

use super::super::server::ServerLevel;
use super::colliders::{self, Owner};
use super::rejoin::{self, Place};
use crate::glue::names::Named as _;
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentError, AttachmentKey, Compound, EntityRef,
    Holder, HostBlockStates as _, PlayerRef, Registrar, ServerHost, Tag,
};
use create_engine::contact::Seat;
use create_engine::moving_use::{self as mu, SeatClick};
use create_engine::rejoin::{Found, Step, Waiting};
use create_engine::seat::{self, Body};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::RwLock;

/// The tag on the stand-ins.
pub const TAG: &str = "create.contraption_seat";

/// Ticks a rider an assembly took waits for its structure to stand.
const BOARDING_TICKS: i64 = 4;

/// A rider on a moving seat: the structure, the seat's offset in it, the stand-in and who rides it.
#[derive(Clone, Copy, Debug)]
struct Seated {
    dim: usize,
    owner: Owner,
    local: [i32; 3],
    stand: u32,
    rider: EntityRef,
    body: Body,
    player: Option<u128>,
}

/// The structure a seat taken along by an assembly is found on: by the key its anchor keeps it
/// under (a clock's either hand), or its owner.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Boarding {
    Key([i32; 3]),
    Owner(Owner),
}

/// A rider of a world seat an assembly took: its level, the structure, the seat's offset, and
/// the tick it was taken.
#[derive(Clone, Copy, Debug)]
struct Board {
    dim: usize,
    on: Boarding,
    local: [i32; 3],
    rider: EntityRef,
    /// The seat's block in the world.
    from: [i32; 3],
    at: i64,
}

/// A stand-in back with its chunk and a mob on it, which waits for its structure to stand.
#[derive(Clone, Copy, Debug)]
struct Kept {
    dim: usize,
    stand: EntityRef,
    place: Place,
    waiting: Waiting,
}

/// A mob on the seat of a block that has gone into a structure since the mob was saved, which waits
/// for that to stand.
#[derive(Clone, Copy, Debug)]
struct Left {
    dim: usize,
    seat: EntityRef,
    from: [i32; 3],
    waiting: Waiting,
}

/// The seat a stand-in stands for, saved with it. Issued by `register`.
static SITS: RwLock<Option<AttachmentKey<Option<Place>>>> = RwLock::new(None);

fn sits() -> Option<AttachmentKey<Option<Place>>> {
    SITS.read().ok()?.clone()
}

pub(super) fn register(r: &mut dyn Registrar) {
    let codec = AttachmentCodec {
        encode: |place: &Option<Place>, _| {
            Ok(place.as_ref().and_then(|p| match rejoin::save(p) {
                Tag::Compound(c) => Some(c),
                _ => None,
            }))
        },
        decode: |saved, _| match rejoin::load(&Tag::Compound(saved.clone())) {
            Some(place) => Ok(Some(place)),
            None => Err(AttachmentError::Decode),
        },
    };
    let kept = AttachmentDescriptor::new("create:contraption_seat", || None::<Place>);
    match r.register_attachment_type(kept.serialize(codec)) {
        Ok(key) => {
            if let Ok(mut slot) = SITS.write() {
                *slot = Some(key);
            }
        }
        Err(e) => crate::create_log!("[create] declaring contraption_seat: {e:?}"),
    }
}

thread_local! {
    /// The block each stand-in's seat was last in, and the tick it was, by the stand-in.
    static CELLS: RefCell<HashMap<u32, ([i32; 3], i64)>> = RefCell::new(HashMap::new());
    static LEFT: RefCell<Vec<Left>> = const { RefCell::new(Vec::new()) };
    static KEPT: RefCell<Vec<Kept>> = const { RefCell::new(Vec::new()) };
    static SEATED: RefCell<Vec<Seated>> = const { RefCell::new(Vec::new()) };
    static BOARDING: RefCell<Vec<Board>> = const { RefCell::new(Vec::new()) };
    static JOINED: RefCell<Vec<Joined>> = const { RefCell::new(Vec::new()) };
}

/// A stand-in that joined a level: the level, the stand-in, and the tick it was first looked for.
pub(crate) type Joined = (usize, EntityRef, Option<i64>);

/// Ticks a joined stand-in the level can't reach yet is looked for.
const STRAY_TICKS: i64 = 100;

pub(crate) fn forget() {
    SEATED.with_borrow_mut(Vec::clear);
    BOARDING.with_borrow_mut(Vec::clear);
    JOINED.with_borrow_mut(Vec::clear);
    KEPT.with_borrow_mut(Vec::clear);
    LEFT.with_borrow_mut(Vec::clear);
    CELLS.with_borrow_mut(HashMap::clear);
}

/// `ControlledContraptionEntity.shouldActorTrigger` for the seat of `s` on the axis of the bearing that
/// holds its structure: it reaches no new block, and looks at its own now and then.
fn looks_again(lv: &ServerLevel<'_>, s: &Seated) -> bool {
    let Owner::Anchor(pos, 0) = s.owner else {
        return false;
    };
    let turns = crate::glue::world::with_world(|w| w.dims[s.dim].windmills.contains_key(&pos))
        == Some(true);
    turns
        && super::anchor_facing(lv, pos)
            .is_some_and(|facing| seat::looks_again(s.local, facing.axis(), lv.game_time()))
}

/// `SeatMovementBehaviour.visitNewPosition`: the seat of `stand`, its middle now at `at`, reached
/// another of the world's blocks, or looks at the one it is in `again`, where its rider gets off. None
/// while they ride on: in the same block still, or in one a seat passes through.
pub(crate) fn reaches_solid(
    lv: &ServerLevel<'_>,
    stand: u32,
    at: [f64; 3],
    again: bool,
) -> Option<[f64; 3]> {
    let cell = at.map(|v| v.floor() as i32);
    let now = lv.game_time();
    let was = CELLS.with_borrow_mut(|c| c.insert(stand, (cell, now)));
    if !again && was.is_none_or(|(was, _)| was == cell) {
        return None;
    }
    let state = lv.block_state(cell)?;
    let host = &*lv.host;
    let tagged = |tag: &str| crate::glue::block_in_tag(host.tags(), state.block(), tag);
    let solid = host.block_states().is_solid_render(state) == Some(true)
        || seat::occludes(&state.block().name(host), |tag| tagged(tag) == Some(true));
    let slab = tagged(seat::SLABS) == Some(true)
        && host
            .block_state_string(state)
            .is_some_and(|text| text.contains("type=bottom"));
    seat::bumped(cell, solid, slab)
}

/// The seat of `stand` is in the block `cell` at tick `now`, as its rider sits down on it or an
/// assembly takes both along (`MovementContext.position`).
pub(crate) fn starts_in(stand: u32, cell: [i32; 3], now: i64) {
    CELLS.with_borrow_mut(|c| c.insert(stand, (cell, now)));
}

/// Whether `state` moves as Create's seats do (`SeatMovementBehaviour`): one of them, a block that
/// acts as one, or one registered as a seat; not whatever else is in `create:seats`.
pub(crate) fn puts_off(
    host: &dyn crate::platform::Host,
    state: crate::platform::BlockState,
) -> bool {
    let create = |b| crate::glue::states::acts_as(state, b);
    create_engine::dye::SEATS.into_iter().any(create) || super::addon::of(host, state).seat
}

/// The middle of the block at offset `local` of a structure.
pub(crate) fn middle(local: [i32; 3]) -> [f64; 3] {
    local.map(|v| f64::from(v) + 0.5)
}

/// A stand-in of ours joined level `dim`: one no seat holds (back with its chunk or its rider's
/// file) is let off at the level's next tick.
pub(crate) fn joined(dim: usize, stand: EntityRef) {
    JOINED.with_borrow_mut(|j| j.push((dim, stand, None)));
}

/// `addSittingPassenger` and `removePassenger`: a pet sits while it rides a seat
/// (`TamableAnimal.setInSittingPose`).
pub(crate) fn sitting_pose(host: &mut dyn ServerHost, rider: EntityRef, sitting: bool) {
    if let Some(mob) = host.mob(rider) {
        mob.set_in_sitting_pose(host, sitting);
    }
}

/// The stand-ins of `lv` in `joined` that `held` says no seat holds: their riders get off where
/// they are, and they go, but for those `keep` keeps. One the level can't reach yet is looked for
/// again next tick.
pub(crate) fn let_off_strays(
    lv: &mut ServerLevel<'_>,
    joined: &'static std::thread::LocalKey<RefCell<Vec<Joined>>>,
    held: impl Fn(u32) -> bool,
    keep: impl Fn(&mut ServerLevel<'_>, EntityRef) -> bool,
) {
    let (dim, now) = (lv.dim, lv.game_time());
    let mine: Vec<Joined> = joined.with_borrow_mut(|j| {
        let (mine, rest) = std::mem::take(j).into_iter().partition(|e| e.0 == dim);
        *j = rest;
        mine
    });
    for (d, stand, seen) in mine {
        if held(stand.id()) {
            continue;
        }
        let Some(stand) = lv.host.entity(stand.id()) else {
            let seen = seen.unwrap_or(now);
            if now - seen < STRAY_TICKS {
                joined.with_borrow_mut(|j| j.push((d, stand, Some(seen))));
            }
            continue;
        };
        if keep(lv, stand) {
            continue;
        }
        let host = &mut *lv.host;
        let riders = crate::glue::passengers(stand, &*host).unwrap_or_default();
        stand.eject_passengers(host);
        for r in riders {
            sitting_pose(host, r, false);
        }
        stand.discard(host);
    }
}

/// The stand-in's compound: tagged as ours.
fn stand_nbt() -> Compound {
    let mut nbt = Compound::new();
    nbt.insert("Tags".into(), Tag::List(vec![Tag::String(TAG.into())]));
    nbt
}

/// The body `rider` sits with: its box's height, a player's vehicle attachment, Create's offset
/// for its kind.
fn body(lv: &ServerLevel<'_>, rider: EntityRef) -> Body {
    let host = &*lv.host;
    let kind = rider.kind(host).map(|k| k.name(host)).unwrap_or_default();
    let y_size = rider
        .bounding_box(host)
        .map_or(1.8, |[min, max]| max[1] - min[1]);
    let attach = if kind == "minecraft:player" {
        create_engine::train_controls::PLAYER_ATTACHMENT
    } else {
        0.0
    };
    Body {
        y_size,
        attach,
        custom: seat::custom_offset(&kind),
    }
}

/// Where the stand-in goes for a rider with `body` on the seat at `local` of a structure at
/// `pose`: the game puts the rider's feet its vehicle attachment under it.
fn stand_at(pose: &create_engine::collider::Pose, local: [i32; 3], body: Body) -> [f64; 3] {
    let feet = seat::moving_feet(pose, local, body);
    [feet[0], feet[1] + body.attach, feet[2]]
}

/// The stand-in `stand` goes on to its seat at `to`. Under a player it is moved, not teleported: a
/// teleport is told to its riders too (`Entity.teleportTo`), and until a client has answered the
/// last one the server takes no move of theirs, so with one each tick a client that is behind never
/// has the chunks around them loaded (Create's riders are only positioned, `positionRider`).
pub(crate) fn follow(host: &mut dyn ServerHost, stand: EntityRef, to: [f64; 3], player: bool) {
    if stand.position(&*host) == Some(to) {
        return;
    }
    if player {
        let _ = stand.set_pos(host, to);
    } else {
        stand.teleport_to(host, to, None);
    }
}

/// The structure a player clicked owns the seat at `local`: the clocks' hand holding it, a gantry's
/// by its start, a cart's by its rider.
pub(super) fn owner_at(dim: usize, key: [i32; 3], local: [i32; 3]) -> Option<Owner> {
    [
        Owner::Anchor(key, 0),
        Owner::Anchor(key, 1),
        Owner::Gantry(key),
    ]
    .into_iter()
    .find(|o| colliders::pose(dim, *o).is_some() && colliders::anchored_has(dim, *o, local))
}

/// `handlePlayerInteraction`'s seat branch: a player clicked the seat at `local` of structure
/// `owner`. Whether the click was taken.
pub(super) fn click(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    owner: Owner,
    local: [i32; 3],
) -> bool {
    let dim = lv.dim;
    let me = player.entity();
    let rides = me.vehicle(&*lv.host).is_some();
    let occupant = SEATED.with_borrow(|s| {
        s.iter()
            .find(|s| s.dim == dim && s.owner == owner && s.local == local)
            .map(|s| s.player.is_some())
    });
    match mu::seat_click(rides, occupant) {
        SeatClick::Refused => return false,
        SeatClick::EjectThenSit => {
            let taken = SEATED.with_borrow_mut(|s| {
                let i = s
                    .iter()
                    .position(|s| s.dim == dim && s.owner == owner && s.local == local)?;
                Some(s.remove(i))
            });
            if let Some(s) = taken {
                let_off(lv, s);
            }
        }
        SeatClick::Sit => {}
    }
    let rider = super::seats::leashed(lv, me).unwrap_or(me);
    sit(lv, owner, local, rider)
}

/// `addSittingPassenger` of `/create passenger`: a player puts a mob off the seat at `local`; anyone
/// else keeps it.
pub(crate) fn board(
    lv: &mut ServerLevel<'_>,
    owner: Owner,
    local: [i32; 3],
    rider: EntityRef,
) -> bool {
    let on = |s: &Seated| s.owner == owner && s.local == local;
    let dim = lv.dim;
    let sitting = SEATED.with_borrow(|s| s.iter().find(|s| s.dim == dim && on(s)).copied());
    if let Some(s) = sitting {
        let uuid = rider.uuid(&mut *lv.host);
        if s.player.is_some() || uuid.and_then(|u| lv.host.player(u)).is_none() {
            return false;
        }
        SEATED.with_borrow_mut(|all| all.retain(|a| a.stand != s.stand));
        let_off(lv, s);
    }
    sit(lv, owner, local, rider)
}

/// The seat player `rider` sits on: its structure and offset.
pub(super) fn seat_of(rider: u128) -> Option<(Owner, [i32; 3])> {
    SEATED.with_borrow(|s| {
        let s = s.iter().find(|s| s.player == Some(rider))?;
        Some((s.owner, s.local))
    })
}

/// Whether structure `owner` has a seat at `local` nobody sits on.
pub(super) fn is_free(lv: &mut ServerLevel<'_>, owner: Owner, local: [i32; 3]) -> bool {
    let taken = SEATED.with_borrow(|s| {
        s.iter()
            .any(|s| s.dim == lv.dim && s.owner == owner && s.local == local)
    });
    !taken && colliders::has_seat(lv, owner, local)
}

/// A player who comes back to the seat at `local` of structure `owner` sits down on it, if it is
/// free still.
pub(super) fn sit_back(
    lv: &mut ServerLevel<'_>,
    owner: Owner,
    local: [i32; 3],
    player: EntityRef,
) -> bool {
    is_free(lv, owner, local) && sit(lv, owner, local, player)
}

/// `addSittingPassenger`: `rider` sits on the seat at `local` of structure `owner`. Whether it sat.
fn sit(lv: &mut ServerLevel<'_>, owner: Owner, local: [i32; 3], rider: EntityRef) -> bool {
    let dim = lv.dim;
    let Some(pose) = colliders::pose(dim, owner) else {
        return false;
    };
    if rider.vehicle(&*lv.host).is_some() {
        rider.stop_riding(&mut *lv.host);
    }
    let body = body(lv, rider);
    let Ok(Some(stand)) = lv.level.summon(
        &mut *lv.host,
        "minecraft:item_display",
        stand_at(&pose, local, body),
        stand_nbt(),
    ) else {
        return false;
    };
    if rider.start_riding(&mut *lv.host, stand, true).is_err() {
        stand.discard(&mut *lv.host);
        return false;
    }
    if let (Some(key), Some(at)) = (sits(), stand.position(&*lv.host))
        && let Some(place) = Place::on_seat(dim, owner, local, at)
        && let Err(e) = key.set(&mut *lv.host, Holder::Entity(stand.id()), Some(place))
    {
        crate::create_log!("[create] keeping a seat with its rider: {e:?}");
    }
    sitting_pose(&mut *lv.host, rider, true);
    let player = rider
        .uuid(&mut *lv.host)
        .filter(|u| lv.host.player(*u).is_some());
    if let Some(uuid) = player {
        crate::glue::advancements::seated(&mut *lv.host, uuid);
    }
    let cell = pose.to_world(middle(local)).map(|v| v.floor() as i32);
    starts_in(stand.id(), cell, lv.game_time());
    SEATED.with_borrow_mut(|s| {
        s.push(Seated {
            dim,
            owner,
            local,
            stand: stand.id(),
            rider,
            body,
            player,
        })
    });
    true
}

/// The rider of `s` gets off where Create lets them off (`ContraptionDismountLocation`), and its
/// stand-in goes.
fn let_off(lv: &mut ServerLevel<'_>, s: Seated) {
    let Some(stand) = lv.host.entity(s.stand) else {
        return;
    };
    if let Some(pose) = colliders::pose(s.dim, s.owner) {
        let at = seat::moving_dismount(&pose, s.local, s.body);
        stand.teleport_to(&mut *lv.host, at, None);
        if let Some(uuid) = s.player {
            crate::glue::advancements::let_off(&mut *lv.host, uuid, at);
        }
    }
    stand.eject_passengers(&mut *lv.host);
    sitting_pose(&mut *lv.host, s.rider, false);
    stand.discard(&mut *lv.host);
}

/// Whether the seat at `local` of structure `owner` puts its rider off at a solid block
/// ([`puts_off`]), its structure's controls not having turned its kind off.
fn works(lv: &mut ServerLevel<'_>, owner: Owner, local: [i32; 3]) -> bool {
    let Some(state) = colliders::block_of(lv, owner, local) else {
        return false;
    };
    if !puts_off(&*lv.host, state) {
        return false;
    }
    let key = match owner {
        Owner::Anchor(key, _) | Owner::Gantry(key) => Some(key),
        Owner::Cart(rider) => crate::glue::trains::cart_key_of(lv, rider).map(|(key, _)| key),
        Owner::Carriage(..) => None,
    };
    let name = state.block().name(&*lv.host);
    !key.is_some_and(|key| super::actors::turned_off(lv, key, local, &name))
}

/// The rider of `stand`, a seat no longer kept, is taken to `at` (`stopRiding`, `teleportTo`).
pub(crate) fn put_off(
    lv: &mut ServerLevel<'_>,
    stand: EntityRef,
    rider: EntityRef,
    player: Option<u128>,
    at: [f64; 3],
) {
    stand.eject_passengers(&mut *lv.host);
    sitting_pose(&mut *lv.host, rider, false);
    stand.discard(&mut *lv.host);
    rider.teleport_to(&mut *lv.host, at, None);
    if let Some(uuid) = player {
        crate::glue::advancements::let_off(&mut *lv.host, uuid, at);
    }
}

/// A rider got off `vehicle`: if it is one of ours, it moves first to where Create lets them off,
/// so the game puts them there.
pub(crate) fn dismounted(host: &mut dyn crate::platform::ServerHost, vehicle: u32) {
    let Some(s) = SEATED.with_borrow(|s| s.iter().find(|s| s.stand == vehicle).copied()) else {
        return;
    };
    let Some(pose) = colliders::pose(s.dim, s.owner) else {
        return;
    };
    let at = seat::moving_dismount(&pose, s.local, s.body);
    if let Some(stand) = host.entity(vehicle) {
        stand.teleport_to(host, at, None);
    }
    sitting_pose(host, s.rider, false);
    if let Some(uuid) = s.player {
        if let Some(player) = host.player(uuid) {
            super::contacts::seat_left(host, player, at);
        }
        crate::glue::advancements::let_off(host, uuid, at);
    }
}

/// `Contraption.moveSeat`: an assembly takes the seats at `seats` (offsets, from `origin` in the
/// world) along, and whoever sits on one rides on with the structure, seated once it stands.
pub(crate) fn boarding(
    lv: &ServerLevel<'_>,
    on: Boarding,
    origin: [i32; 3],
    seats: impl IntoIterator<Item = [i32; 3]>,
) {
    let dim = lv.dim;
    for o in seats {
        let world = [0, 1, 2].map(|i| origin[i] + o[i]);
        if let Some(rider) = super::seats::rider_on(lv, world) {
            let at = lv.game_time();
            BOARDING.with_borrow_mut(|b| {
                b.push(Board {
                    dim,
                    on,
                    local: o,
                    rider,
                    from: world,
                    at,
                })
            });
        }
    }
}

/// `AllBlockTags.SEATS`: whether `state` is a seat (`Contraption.java:379`).
pub(crate) fn is_seat(
    host: &dyn crate::platform::Host,
    state: crate::platform::BlockState,
) -> bool {
    crate::glue::block_in_tag(host.tags(), state.block(), SEATS) == Some(true)
        || super::addon::of(host, state).seat
}

/// `AllBlockTags.SEATS`.
const SEATS: &str = "create:seats";

/// The offsets of the seats among `blocks` (offsets and states).
pub(crate) fn seats_among(
    host: &dyn crate::platform::Host,
    blocks: impl IntoIterator<Item = ([i32; 3], Option<crate::platform::BlockState>)>,
) -> Vec<[i32; 3]> {
    blocks
        .into_iter()
        .filter(|(_, s)| s.is_some_and(|s| is_seat(host, s)))
        .map(|(o, _)| o)
        .collect()
}

/// The riders of structure `owner`, no longer its own.
fn take_seated(dim: usize, owner: Owner) -> Vec<Seated> {
    SEATED.with_borrow_mut(|s| {
        let (mine, rest) = std::mem::take(s)
            .into_iter()
            .partition(|s| s.dim == dim && s.owner == owner);
        *s = rest;
        mine
    })
}

/// Structure `owner` goes without being put back: whoever rides it gets off.
pub(crate) fn gone(lv: &mut ServerLevel<'_>, owner: Owner) {
    for s in take_seated(lv.dim, owner) {
        let_off(lv, s);
    }
}

/// `addPassengersToWorld`: structure `owner` was put back, each of its blocks at `place(offset)`.
/// A rider whose seat landed on a free seat block sits there; the others get off.
pub(crate) fn landed(lv: &mut ServerLevel<'_>, owner: Owner, place: impl Fn([i32; 3]) -> [i32; 3]) {
    let dim = lv.dim;
    for s in take_seated(dim, owner) {
        let rider = s.rider;
        let_off(lv, s);
        let at = place(s.local);
        if super::seats::is_seat(lv, at) && !super::seats::occupied(dim, at) {
            super::seats::sit_down(lv, at, rider);
        }
    }
}

/// The seats of structure `owner` in use.
pub(super) fn seats_of(dim: usize, owner: Owner) -> Vec<Seat> {
    SEATED.with_borrow(|s| {
        s.iter()
            .filter(|s| s.dim == dim && s.owner == owner)
            .map(|s| seat::moving_seat(s.stand, s.local, s.body))
            .collect()
    })
}

/// The stand-in `stand` of level `lv` is back: whether a mob sits on it and it is kept until its
/// structure stands.
fn keep(lv: &mut ServerLevel<'_>, stand: EntityRef) -> bool {
    let place = sits().and_then(|key| {
        let kept = key.get_existing(&mut *lv.host, Holder::Entity(stand.id()), |p| p.copied());
        kept.ok().flatten().flatten()
    });
    let (Some(place), Some(rider)) = (place, mob_on(lv, stand)) else {
        return false;
    };
    let kept = Kept {
        dim: lv.dim,
        stand,
        place,
        waiting: Waiting::default(),
    };
    sitting_pose(&mut *lv.host, rider, true);
    KEPT.with_borrow_mut(|k| k.push(kept));
    true
}

/// The mob on `stand`, unless a player is.
fn mob_on(lv: &mut ServerLevel<'_>, stand: EntityRef) -> Option<EntityRef> {
    let rider = *crate::glue::passengers(stand, &*lv.host)?.first()?;
    let uuid = rider.uuid(&mut *lv.host)?;
    lv.host.player(uuid).is_none().then_some(rider)
}

/// The world seat `seat` is back and its block at `from` is no seat any more: whether a mob sits on
/// it. The game writes a chunk's blocks and its mobs at different moments, so one that dies just after
/// a structure started can have the mob on the seat that structure took.
pub(super) fn left_behind(lv: &mut ServerLevel<'_>, seat: EntityRef, from: [i32; 3]) -> bool {
    if mob_on(lv, seat).is_none() {
        return false;
    }
    LEFT.with_borrow_mut(|l| {
        l.push(Left {
            dim: lv.dim,
            seat,
            from,
            waiting: Waiting::default(),
        })
    });
    true
}

/// The free seat of a structure that was the block at `from` as it started.
fn went_to(lv: &mut ServerLevel<'_>, from: [i32; 3]) -> Option<(Owner, [i32; 3])> {
    let dim = lv.dim;
    let on = crate::glue::world::with_world(|w| w.dims[dim].offsets_of(from))?;
    on.into_iter().find_map(|(key, local)| {
        let owner = owner_at(dim, key, local)?;
        is_free(lv, owner, local).then_some((owner, local))
    })
}

/// The mobs left on seats that went into structures sit down there as those stand; one whose
/// structure is no more is put on the ground below.
fn follow_seats(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mine: Vec<Left> = LEFT.with_borrow_mut(|l| l.extract_if(.., |l| l.dim == dim).collect());
    for mut l in mine {
        let Some(seat) = lv.host.entity(l.seat.id()) else {
            continue;
        };
        let rider = mob_on(lv, seat);
        if let Some(rider) = rider {
            if let Some((owner, local)) = went_to(lv, l.from) {
                sit(lv, owner, local, rider);
            } else {
                let ticking = lv.level.entity_ticking(&*lv.host, l.from) == Some(true);
                let found = Found::Missing { ticking };
                if !ticking || l.waiting.step(found, false) != Step::Down {
                    LEFT.with_borrow_mut(|v| v.push(l));
                    continue;
                }
                seat.eject_passengers(&mut *lv.host);
                sitting_pose(&mut *lv.host, rider, false);
                if let Some(to) = rejoin::ground(lv, l.from.map(|v| f64::from(v) + 0.5)) {
                    rider.teleport_to(&mut *lv.host, to, None);
                }
            }
        }
        seat.discard(&mut *lv.host);
    }
}

/// The mobs back on their stand-ins sit on their seats again as their structures stand; where one is
/// no more, on the seat block it left, or on the ground below.
fn take_back(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mine: Vec<Kept> = KEPT.with_borrow_mut(|k| k.extract_if(.., |k| k.dim == dim).collect());
    for mut k in mine {
        // Gone with its chunk again, or its rider got off.
        let Some(stand) = lv.host.entity(k.stand.id()) else {
            continue;
        };
        let (Some(rider), Some(at)) = (mob_on(lv, stand), stand.position(&*lv.host)) else {
            stand.discard(&mut *lv.host);
            continue;
        };
        match k.place.seat_now(lv, at) {
            Ok((owner, local)) if is_free(lv, owner, local) => {
                let body = body(lv, rider);
                let stand = stand.id();
                SEATED.with_borrow_mut(|s| {
                    s.push(Seated {
                        dim,
                        owner,
                        local,
                        stand,
                        rider,
                        body,
                        player: None,
                    })
                });
                continue;
            }
            Ok(_) => {}
            Err(found) => {
                // Loaded where nothing ticks, it may stand yet, however long that takes.
                let ticks = found != (Found::Missing { ticking: false });
                if !ticks || k.waiting.step(found, false) != Step::Down {
                    KEPT.with_borrow_mut(|v| v.push(k));
                    continue;
                }
            }
        }
        // A mob's stand-in is halfway up the seat's block, a player's feet under it.
        let block = rejoin::seat_block(lv, [at[0], at[1] - 0.5, at[2]]);
        stand.eject_passengers(&mut *lv.host);
        sitting_pose(&mut *lv.host, rider, false);
        stand.discard(&mut *lv.host);
        if let Some(block) = block {
            super::seats::sit_down(lv, block, rider);
        } else if let Some(to) = rejoin::ground(lv, at) {
            rider.teleport_to(&mut *lv.host, to, None);
        }
    }
}

/// The level's tick, after its structures stood (`colliders`): those an assembly took a seat of
/// take its rider, and each stand-in moves to its seat, going when it has no rider or its
/// structure is gone.
pub(crate) fn tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let held = |id| SEATED.with_borrow(|s| s.iter().any(|s| s.stand == id));
    let_off_strays(lv, &JOINED, held, keep);
    take_back(lv);
    follow_seats(lv);
    // A structure stands once its own tick placed it: a cart's from its next tick on.
    let now = lv.game_time();
    // Those nobody sits on any more (each level has the same game time).
    CELLS.with_borrow_mut(|c| c.retain(|_, (_, at)| (now - *at).abs() <= 2));
    let boarding: Vec<Board> = BOARDING.with_borrow_mut(|b| {
        let (mine, rest) = std::mem::take(b).into_iter().partition(|e| e.dim == dim);
        *b = rest;
        mine
    });
    for b in boarding {
        let owner = match b.on {
            Boarding::Owner(o) => colliders::pose(dim, o).map(|_| o),
            Boarding::Key(key) => owner_at(dim, key, b.local),
        };
        match owner {
            Some(owner) => {
                if sit(lv, owner, b.local, b.rider)
                    && let Some(stand) = b.rider.vehicle(&*lv.host)
                {
                    starts_in(stand.id(), b.from, now);
                }
            }
            None if now - b.at < BOARDING_TICKS => BOARDING.with_borrow_mut(|v| v.push(b)),
            None => {}
        }
    }
    let mine: Vec<Seated> =
        SEATED.with_borrow(|s| s.iter().filter(|s| s.dim == dim).copied().collect());
    for s in mine {
        let stand = lv.host.entity(s.stand);
        let ridden = stand.is_some_and(|e| {
            crate::glue::passengers(e, &*lv.host)
                .is_some_and(|p| p.iter().any(|r| r.id() == s.rider.id()))
        });
        let pose = colliders::pose(dim, s.owner);
        match (stand, pose) {
            (Some(e), Some(pose)) if ridden => {
                let there = pose.to_world(middle(s.local));
                if let Some(at) = reaches_solid(lv, s.stand, there, looks_again(lv, &s))
                    && works(lv, s.owner, s.local)
                {
                    SEATED.with_borrow_mut(|v| v.retain(|v| v.stand != s.stand));
                    put_off(lv, e, s.rider, s.player, at);
                    continue;
                }
                let to = stand_at(&pose, s.local, s.body);
                follow(&mut *lv.host, e, to, s.player.is_some());
            }
            _ => {
                SEATED.with_borrow_mut(|v| v.retain(|v| v.stand != s.stand));
                let_off(lv, s);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::TestServer;

    #[test]
    fn a_seat_is_a_block_in_create_s_seats_tag() {
        use crate::glue::trains::test_server::{BARREL, STONE, TestServer, isolated_assembly};

        isolated_assembly(
            "glue::contraptions::moving_seats::tests::a_seat_is_a_block_in_create_s_seats_tag",
            || {
                let (mut s, _world) = TestServer::with_carts(&[], |_| {});
                let (stone, barrel) = (s.state(STONE), s.state(BARREL));
                assert!(!is_seat(&s, stone));
                s.tag_block(SEATS, STONE);
                assert!(is_seat(&s, stone));
                assert!(!is_seat(&s, barrel));
                let blocks = [([0, 0, 0], Some(stone)), ([1, 0, 0], Some(barrel))];
                assert_eq!(seats_among(&s, blocks), vec![[0, 0, 0]]);
            },
        );
    }

    #[test]
    fn addon_seat_boards_moves_and_lands() {
        use super::super::colliders::{self, Carrier, Owner};
        use super::super::seats;
        use crate::api::contraptions as api;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::collider::Pose;

        isolated_assembly(
            "glue::contraptions::moving_seats::tests::addon_seat_boards_moves_and_lands",
            || {
                const BENCH: &str = "example:bench";
                let (mut s, world) =
                    TestServer::with_extra_states(&[[5.0, 63.0, 5.0]], &[(BENCH, 0)], |r| {
                        r.block_key(BENCH);
                        api::register_seat(r, BENCH).unwrap();
                    });
                let bench_state = s.state(BENCH);
                let origin = [5, 64, 5];
                let destination = [8, 64, 5];
                let local = [0, 1, 0];
                s.place(origin, BENCH);
                let cart_entity = (&s as &dyn crate::platform::ServerHost).entity(1).unwrap();
                let owner = Owner::Cart(cart_entity.id());

                with_test_world(world, || {
                    let mut lv = s.level();
                    assert!(seats::is_seat(&lv, origin));
                    assert!(is_seat(&*lv.host, bench_state));
                    let rider = lv
                        .level
                        .summon(
                            &mut *lv.host,
                            "minecraft:villager",
                            [5.5, 64.0, 5.5],
                            Compound::new(),
                        )
                        .unwrap()
                        .unwrap();
                    let world_seat = lv
                        .level
                        .summon(
                            &mut *lv.host,
                            seats::ENTITY_TYPE,
                            [5.5, 64.0, 5.5],
                            Compound::new(),
                        )
                        .unwrap()
                        .unwrap();
                    rider.start_riding(&mut *lv.host, world_seat, true).unwrap();
                    seats::seat_for_test(0, origin, world_seat, false);
                    assert_eq!(seats::rider_on(&lv, origin), Some(rider));

                    let num_bench = super::super::num(bench_state);
                    let seats = seats_among(&*lv.host, [(local, Some(bench_state))]);
                    assert_eq!(seats, vec![local]);
                    boarding(&lv, Boarding::Owner(owner), [5, 63, 5], seats);
                    colliders::place(
                        &mut lv,
                        owner,
                        Carrier::Entity(cart_entity),
                        Pose::translated([5.0, 63.0, 5.0]),
                        1,
                        || vec![(local, num_bench)],
                        super::super::unnum,
                    );
                    tick(&mut lv);

                    let stand = rider.vehicle(&*lv.host).expect("rider boarded moving seat");
                    assert_ne!(stand, world_seat);
                    assert!(
                        SEATED.with_borrow(
                            |seated| seated.len() == 1 && seated[0].stand == stand.id()
                        )
                    );

                    cart_entity.teleport_to(&mut *lv.host, [8.0, 63.0, 5.0], None);
                    colliders::place(
                        &mut lv,
                        owner,
                        Carrier::Entity(cart_entity),
                        Pose::translated([8.0, 63.0, 5.0]),
                        1,
                        || vec![(local, num_bench)],
                        super::super::unnum,
                    );
                    tick(&mut lv);
                    assert!(s.teleports.contains(&stand));
                    assert_eq!(rider.vehicle(&s), Some(stand));

                    s.place(destination, BENCH);
                    landed(&mut s.level(), owner, |o| [8 + o[0], 63 + o[1], 5 + o[2]]);
                    assert!(SEATED.with_borrow(Vec::is_empty));
                    assert_eq!(stand.is_alive(&s), Some(false));
                    assert!(seats::occupied(0, destination));
                    assert_eq!(s.spawned, vec![seats::ENTITY_TYPE]);
                    assert!(rider.vehicle(&s).is_some());
                });
            },
        );
    }

    /// A mob on the seat of a structure of a bearing at `AT`, back with its chunk: its stand-in is
    /// all that is known of it. `then` gets the server, the mob and the stand-in.
    fn back_on_a_bearing(
        then: impl FnOnce(&mut crate::glue::trains::test_server::TestServer, EntityRef, EntityRef),
    ) {
        back_on(Owner::Anchor(AT, 0), then);
    }

    /// [`back_on_a_bearing`] of structure `owner`.
    fn back_on(
        owner: Owner,
        then: impl FnOnce(&mut crate::glue::trains::test_server::TestServer, EntityRef, EntityRef),
    ) {
        use super::super::{colliders::Carrier, seats, unnum};
        use crate::glue::trains::test_server::TestServer;
        use crate::glue::world::with_test_world;
        use create_engine::collider::Pose;
        use create_engine::world::{BearingKind, Windmill};

        let (mut s, world) = TestServer::with_extra_states(&[[5.0, 63.0, 5.0]], &BUMPS, |r| {
            for block in [BENCH, "test:cube", "test:slab", "test:stairs", "test:glass"] {
                r.block_key(block);
            }
            crate::api::contraptions::register_seat(r, BENCH).unwrap();
            register(r);
        });
        let blocks = vec![(LOCAL, super::super::num(s.state(BENCH)))];
        let cart = (&s as &dyn ServerHost).entity(1).unwrap();
        s.place(AT.map(|v| v + 3), BENCH);
        with_test_world(world, || {
            let turning = Windmill {
                blocks: blocks.clone(),
                sails: 0,
                clockwise: true,
                kind: BearingKind::Mechanical,
                turn: Default::default(),
                stalled: false,
                extras: Default::default(),
                hinge: None,
            };
            crate::glue::world::with_world(|w| w.dims[0].windmills.insert(AT, turning));
            let mut lv = s.level();
            let pose = Pose::translated(AT.map(f64::from));
            colliders::place(
                &mut lv,
                owner,
                Carrier::Entity(cart),
                pose,
                1,
                || blocks,
                unnum,
            );
            let at = AT.map(|v| f64::from(v) + 0.5);
            let mob = lv
                .level
                .summon(&mut *lv.host, "minecraft:villager", at, Compound::new())
                .unwrap()
                .unwrap();
            assert!(sit(&mut lv, owner, LOCAL, mob));
            let stand = mob.vehicle(&*lv.host).unwrap();
            forget();
            joined(0, stand);
            assert!(!seats::occupied(0, AT.map(|v| v + 3)));
            then(&mut s, mob, stand);
        });
    }

    const BENCH: &str = "example:bench";
    const BEARING: &str = "create:mechanical_bearing[facing=up]";
    const BUMPS: [(&str, u16); 8] = [
        (BEARING, 0),
        (BENCH, 0),
        ("test:cube", 0),
        ("test:slab[type=bottom]", 0),
        ("test:slab[type=top]", 1),
        ("test:slab[type=double]", 2),
        ("test:stairs", 0),
        ("test:glass", 0),
    ];

    /// `SeatMovementBehaviour.visitNewPosition`: whoever sits on a moving seat gets off over the
    /// solid block or lower slab it moves into, and rides on through anything else, in the block
    /// they sat down in, and where the controls turned the seats off.
    #[test]
    fn a_rider_gets_off_over_the_solid_block_their_seat_moves_into() {
        use super::super::colliders::Carrier;
        use create_engine::collider::Pose;
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::moving_seats::tests::a_rider_gets_off_over_the_solid_block_their_seat_moves_into",
            || {
                // What stands in the next block, how high over its floor its rider is put, and
                // what the controls turned off.
                let bench = || Some(create_engine::filter::Filter::item(BENCH));
                let cases = [
                    ("test:cube", Some(1.5), None),
                    ("test:slab[type=bottom]", Some(1.0), None),
                    ("test:slab[type=top]", Some(1.5), None),
                    ("test:slab[type=double]", Some(1.5), None),
                    ("test:stairs", Some(1.5), None),
                    ("test:glass", None, None),
                    ("test:cube", None, Some(bench())),
                    ("test:cube", None, Some(None)),
                    ("test:cube", Some(1.5), Some(Some("test:cube".into()))),
                ];
                for (block, over, off) in cases {
                    back_on_a_bearing(|s, mob, stand| {
                        let cube = s.state("test:cube");
                        s.solid.insert(cube);
                        for slab in ["bottom", "top", "double"] {
                            s.tag_block(seat::SLABS, &format!("test:slab[type={slab}]"));
                        }
                        s.tag_block("minecraft:stairs", "test:stairs");
                        crate::glue::world::with_world(|w| {
                            let on = w.dims[0].windmills.get_mut(&AT).unwrap();
                            on.extras.disabled.extend(off.clone());
                        });
                        let cart = (&*s as &dyn ServerHost).entity(1).unwrap();
                        let bench = super::super::num(s.state(BENCH));
                        let owner = Owner::Anchor(AT, 0);
                        let at_x = |s: &mut TestServer, x: f64| {
                            colliders::place(
                                &mut s.level(),
                                owner,
                                Carrier::Entity(cart),
                                Pose::translated([x, 64.0, 5.0]),
                                1,
                                || vec![(LOCAL, bench)],
                                super::super::unnum,
                            );
                            tick(&mut s.level());
                        };
                        s.place(AT, BEARING);
                        s.game_time = 1;
                        // It sat down in a solid block, and moves inside it.
                        s.place([5, 65, 5], "test:cube");
                        s.place([6, 65, 5], block);
                        at_x(s, 5.0);
                        at_x(s, 5.25);
                        assert_eq!(mob.vehicle(&*s), Some(stand), "{block}");
                        at_x(s, 5.5);
                        let rides = mob.vehicle(&*s) == Some(stand);
                        assert_eq!(rides, over.is_none(), "{block} {off:?}");
                        assert_eq!(SEATED.with_borrow(Vec::len), usize::from(rides));
                        assert_eq!(stand.is_alive(&*s), Some(rides));
                        if let Some(over) = over {
                            let to = [6.5, 65.0 + over, 5.5];
                            assert_eq!(mob.position(&*s), Some(to), "{block}");
                        }
                    });
                    forget();
                }
            },
        );
    }

    /// `ControlledContraptionEntity.shouldActorTrigger`: a seat on its bearing's axis reaches no other
    /// block, and a stone set into its own puts its rider off all the same.
    #[test]
    fn a_seat_on_the_axis_looks_at_its_own_block_every_21st_tick() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::moving_seats::tests::a_seat_on_the_axis_looks_at_its_own_block_every_21st_tick",
            || {
                back_on_a_bearing(|s, mob, stand| {
                    let cube = s.state("test:cube");
                    s.solid.insert(cube);
                    s.place(AT, BEARING);
                    s.place([5, 65, 5], "test:cube");
                    for now in 1..=20 {
                        s.game_time = now;
                        tick(&mut s.level());
                        assert_eq!(mob.vehicle(&*s), Some(stand), "{now}");
                    }
                    s.game_time = 21;
                    tick(&mut s.level());
                    assert_eq!(mob.vehicle(&*s), None);
                    assert_eq!(mob.position(&*s), Some([5.5, 66.5, 5.5]));
                });
            },
        );
    }

    /// A rider an assembly took along gets off at the first solid block their seat reaches, though it
    /// got there before they sat on it.
    #[test]
    fn a_seat_that_set_off_with_its_rider_counts_from_the_block_it_left() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::moving_seats::tests::a_seat_that_set_off_with_its_rider_counts_from_the_block_it_left",
            || {
                back_on_a_bearing(|s, _, stand| {
                    let cube = s.state("test:cube");
                    s.solid.insert(cube);
                    s.place([6, 65, 5], "test:cube");
                    let there = [6.5, 65.5, 5.5];
                    let lv = s.level();
                    assert_eq!(
                        reaches_solid(&lv, stand.id(), there, false),
                        None,
                        "sat down in it"
                    );
                    starts_in(stand.id(), [5, 65, 5], lv.game_time());
                    let over = Some([6.5, 66.5, 5.5]);
                    assert_eq!(reaches_solid(&lv, stand.id(), there, false), over);
                    assert_eq!(reaches_solid(&lv, stand.id(), there, false), None, "once");
                });
            },
        );
    }

    const AT: [i32; 3] = [5, 64, 5];
    const LOCAL: [i32; 3] = [0, 1, 0];

    #[test]
    fn a_mob_back_with_its_chunk_sits_on_its_seat_still() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::moving_seats::tests::a_mob_back_with_its_chunk_sits_on_its_seat_still",
            || {
                back_on_a_bearing(|s, mob, stand| {
                    tick(&mut s.level());
                    assert_eq!(mob.vehicle(&*s), Some(stand));
                    let on = SEATED.with_borrow(|s| s.first().map(|s| (s.owner, s.local, s.stand)));
                    assert_eq!(on, Some((Owner::Anchor(AT, 0), LOCAL, stand.id())));
                    assert!(KEPT.with_borrow(Vec::is_empty));
                });
            },
        );
    }

    /// The cabin's key is in no column that ever ticks.
    #[test]
    fn a_mob_back_without_its_cabin_does_not_wait_for_good() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::moving_seats::tests::a_mob_back_without_its_cabin_does_not_wait_for_good",
            || {
                let key = [i32::MIN + 1, 7, 7];
                assert!(create_engine::cabin::is_key(key));
                back_on(Owner::Anchor(key, 0), |s, mob, stand| {
                    crate::glue::Subsystem::world_closed(&colliders::Colliders);
                    joined(0, stand);
                    let cube = s.state("test:cube");
                    s.solid.insert(cube);
                    s.place([5, 60, 5], "test:cube");
                    s.not_ticking.insert([key[0] >> 4, key[2] >> 4]);
                    tick(&mut s.level());
                    assert_eq!(mob.vehicle(&*s), Some(stand), "it may stand yet");
                    (0..30).for_each(|_| tick(&mut s.level()));
                    assert_eq!(stand.is_alive(&*s), Some(false));
                    assert_eq!(mob.vehicle(&*s), None);
                    let [_, y, _] = mob.position(&*s).unwrap();
                    assert_eq!(y, 61.0, "on the ground, not in the air");
                });
            },
        );
    }

    #[test]
    fn a_mob_back_without_its_structure_sits_on_the_block_it_left() {
        use super::super::seats;

        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::moving_seats::tests::a_mob_back_without_its_structure_sits_on_the_block_it_left",
            || {
                back_on_a_bearing(|s, mob, stand| {
                    let landed = AT.map(|v| v + 3);
                    let off = stand.position(&*s).unwrap();
                    let at = [0, 1, 2].map(|i| off[i] + f64::from(landed[i] - AT[i] - LOCAL[i]));
                    stand.teleport_to(&mut *s, at, None);
                    crate::glue::Subsystem::world_closed(&colliders::Colliders);
                    joined(0, stand);
                    s.not_ticking.insert([AT[0] >> 4, AT[2] >> 4]);
                    (0..400).for_each(|_| tick(&mut s.level()));
                    assert_eq!(mob.vehicle(&*s), Some(stand), "nothing ticks there");
                    s.not_ticking.clear();
                    tick(&mut s.level());
                    assert_eq!(mob.vehicle(&*s), Some(stand), "it may stand yet");
                    (0..200).for_each(|_| tick(&mut s.level()));
                    assert_eq!(stand.is_alive(&*s), Some(false));
                    assert!(mob.vehicle(&*s).is_some_and(|v| v != stand));
                    assert!(seats::occupied(0, landed));
                    assert!(SEATED.with_borrow(Vec::is_empty) && KEPT.with_borrow(Vec::is_empty));
                });
            },
        );
    }

    #[test]
    fn a_mob_saved_on_the_seat_a_structure_took_sits_down_on_it() {
        use super::super::seats;

        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::moving_seats::tests::a_mob_saved_on_the_seat_a_structure_took_sits_down_on_it",
            || {
                back_on_a_bearing(|s, mob, stand| {
                    let from = [0, 1, 2].map(|i| AT[i] + LOCAL[i]);
                    let mut lv = s.level();
                    mob.stop_riding(&mut *lv.host);
                    stand.discard(&mut *lv.host);
                    let old = |lv: &mut ServerLevel<'_>, at: [i32; 3]| {
                        let at = at.map(|v| f64::from(v) + 0.5);
                        let kind = seats::ENTITY_TYPE;
                        let seat = lv.level.summon(&mut *lv.host, kind, at, Compound::new());
                        let seat = seat.unwrap().unwrap();
                        mob.start_riding(&mut *lv.host, seat, true).unwrap();
                        seat
                    };
                    let seat = old(&mut lv, from);
                    assert!(left_behind(&mut lv, seat, from));
                    tick(&mut lv);
                    let on = SEATED.with_borrow(|s| s.first().map(|s| (s.owner, s.local)));
                    assert_eq!(on, Some((Owner::Anchor(AT, 0), LOCAL)));
                    assert_eq!(seat.is_alive(&*lv.host), Some(false));
                    // Where no structure took it: some ticks later it is on the ground.
                    forget();
                    mob.stop_riding(&mut *lv.host);
                    let far = [from[0] + 1, from[1] + 6, from[2]];
                    let seat = old(&mut lv, far);
                    assert!(left_behind(&mut lv, seat, far));
                    tick(&mut lv);
                    assert_eq!(mob.vehicle(&*lv.host), Some(seat), "it may stand yet");
                    (0..30).for_each(|_| tick(&mut lv));
                    assert_eq!(seat.is_alive(&*lv.host), Some(false));
                    assert_eq!(mob.vehicle(&*lv.host), None);
                    assert!(!left_behind(&mut lv, seat, far));
                });
            },
        );
    }
}
