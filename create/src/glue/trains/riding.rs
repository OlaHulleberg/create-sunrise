//! Sitting on a carriage's seats (`AbstractContraptionEntity.addSittingPassenger`): a click on
//! a seat block of a carriage seats the player there, and the seat carries them with the
//! train. Create seats them on the carriage entity itself; here, as the world's seats do
//! (`contraptions::seats`), on an empty item display (no model, no hitbox, no gravity) tagged
//! `create.carriage_seat` that the server moves to the seat every tick, and each client to where it
//! draws the seat (`contraptions::contacts`). Getting
//! off puts the rider where Create does (`ContraptionDismountLocation`); a stand-in with no
//! rider, or whose train went, goes. Stand-ins are never saved with their chunk, nor their riders
//! with them (`EntityRef::set_persistent(false)`), as Create's carriage entity is not
//! (`CarriageContraptionEntity.shouldBeSaved`): the train's save is a seated mob's only copy. One
//! saved by an older version that comes back with its chunk or a player's file is discarded
//! (`entity_join_level`), its rider let off. A player who logs out leaves the seat; where they sat is
//! kept with them (`contraptions::rejoin`).
//!
//! A rider, player or mob, whose seat a portal's cutoff takes out of the level they ride in, or
//! whose carriage has left it, is let off and taken to where the carriage is in the other level
//! (`Carriage.DimensionalCarriageEntity.updatePassengerLoadout` and `dismountPlayer`), and sits
//! down again on the same seat once they are there and the carriage shows it. Create saves a mob
//! as the seat's passenger data and spawns it again; here the game moves the mob itself
//! (`EntityRef::teleport_to_level`), which recreates it under a new handle that is found by its
//! UUID. While the game ticks only one of the two levels (nobody is in the other) the mob goes
//! along as data, as in Create.
//!
//! A carriage whose entity would stand in a chunk that does not tick entities has none in
//! Create (`leftTickingChunks`, `removeAndSaveEntity`): a mob on its seat is saved with the
//! carriage (`EntityRef::nbt`) and taken away, and spawned again on its seat once the carriage is
//! back in a ticking chunk (`updatePassengerLoadout`, `LevelRef::summon`); a player just gets off.
//! Here the seat's own block counts as well as the carriage's anchor, since the stand-in stands
//! there. It is put away as soon as such a chunk's ticket level leaves entity ticking
//! (`chunk_left_ticking`), before the game unloads the chunk's entities, and at each tick after.
//! Should the stand-in still go first, its mob, which then went with it unsaved, is spawned
//! again from the data its seat last kept (`SNAPSHOT_TICKS`), unless it is found in the level.
//! The train's save keeps each seated mob's data and each one waiting (`Carriage.write`'s
//! `Passengers`), so a conductor is neither lost nor counted again while its carriage is away;
//! it is written at every world save while a mob is seated, so the copy is the mob as it is. The
//! save runs with the overworld in place and cannot read another level's mobs, so a seat there
//! keeps its mob's data each tick and the save writes that, the mob as its level last left it.

use super::super::server::ServerLevel;
use super::super::world::{level_id, with_world};
use crate::glue::contraptions::moving_seats::{Joined, sitting_pose};
use crate::glue::contraptions::{contacts, footing, moving_seats};
use crate::glue::names::Named as _;
use crate::platform::{Compound, EntityRef, EntityUuid, PlayerRef, ServerHost, Tag};
use create_engine::hats::Hat;
use create_engine::moving_use::{SeatClick, seat_click};
use create_engine::train_controls::{Frame, Target};
use create_engine::trains::LocalRange;
use create_engine::trains::{block_coord, chunk_ahead};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

/// The tag on the stand-ins.
pub const TAG: &str = "create.carriage_seat";

/// The tag the block, item and text displays of an older version carried, which drew carriages and
/// carts before their renderers did.
const DISPLAYS: &str = "create.carriage";

/// Ticks between sweeps for an older version's displays that came back with their chunks.
const SWEEP_TICKS: i64 = 40;

/// What a seat's rider is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Sitting on the stand-in `stand`.
    Seated { stand: u32 },
    /// Waiting for its carriage to be back (`Carriage.serialisedPassengers`): a mob saved with the
    /// train or put away when its carriage left the ticking chunks, or a rider saved by UUID.
    /// Sits down again once the carriage is in an entity-ticking chunk
    /// (`updatePassengerLoadout`).
    Pending,
    /// Let off to cross into the other level, waiting to sit down again there
    /// (`Carriage.serialisedPassengers`). `player` tells a player, who is found among the
    /// online ones, from a mob, who is found in the level by UUID.
    Crossing { player: bool },
}

/// A seat that has a rider: its level, the carriage's block it is, the rider's UUID (saved with
/// the train) and what the rider is doing. A seat has one `Seated` rider; riders waiting for it
/// to be free are other entries. A `Pending` mob may carry its saved data
/// (`Entity.saveAsPassenger`), and counts the ticks its carriage was back without it found, or until it is
/// asked for again; a `Crossing` player counts those they wait. A
/// `Seated` mob keeps its data as last read, for a stand-in that goes before it is put away.
#[derive(Clone, Debug)]
struct Seat {
    dim: usize,
    at: Target,
    rider: u128,
    state: State,
    data: Option<Compound>,
    misses: u8,
}

/// A rider as saved with its train: carriage, seat, UUID and, for a mob, its data.
pub type Rider = (u16, [i32; 3], u128, Option<Compound>);

/// Ticks a rider saved by UUID alone is looked for once its carriage is back in an
/// entity-ticking chunk, before its seat goes: the game adds a chunk's entities a little after
/// the chunk starts ticking.
const GRACE_TICKS: u8 = 40;

/// Ticks between reads of a seated mob's data, kept in case its stand-in goes with its chunk
/// before the mob could be put away, or its carriage leaves a level that doesn't tick.
const SNAPSHOT_TICKS: i64 = 20;

/// The level the railway is saved from (`world_save_start`), whose seated mobs are read then.
const SAVED_FROM: &str = "minecraft:overworld";

thread_local! {
    static SEATS: RefCell<Vec<Seat>> = const { RefCell::new(Vec::new()) };
    static JOINED: RefCell<Vec<Joined>> = const { RefCell::new(Vec::new()) };
    /// The mobs the railway's file has on its seats.
    static SAVED: RefCell<HashSet<u128>> = RefCell::new(HashSet::new());
    /// A mob it doesn't have sat down.
    static BOARDED: Cell<bool> = const { Cell::new(false) };
    /// The stand-ins by level whose mobs went on without them (`idle_tick`).
    static LEFT_BEHIND: RefCell<Vec<(usize, u32)>> = const { RefCell::new(Vec::new()) };
    /// The mobs the game didn't put back on their seats when asked, each logged once.
    static REFUSED: RefCell<HashSet<u128>> = RefCell::new(HashSet::new());
    /// Where the carriages with players on them stand, by train, carriage and level: a carriage
    /// waiting for chunks stays a step behind its anchor (`alignEntity`).
    static ALIGNED: RefCell<HashMap<(u32, u16, usize), [f64; 3]>> = RefCell::new(HashMap::new());
}

pub fn forget() {
    SAVED.with_borrow_mut(HashSet::clear);
    BOARDED.set(false);
    SEATS.with_borrow_mut(Vec::clear);
    JOINED.with_borrow_mut(Vec::clear);
    LEFT_BEHIND.with_borrow_mut(Vec::clear);
    REFUSED.with_borrow_mut(HashSet::clear);
    ALIGNED.with_borrow_mut(HashMap::clear);
}

/// A seat for tests of other modules: `rider` sits on carriage `car` (or waits for it,
/// `waiting`).
#[cfg(test)]
pub(super) fn seat_for_test(train: u32, car: u16, local: [i32; 3], rider: u128, waiting: bool) {
    SEATS.with_borrow_mut(|s| {
        s.push(Seat {
            dim: 0,
            at: Target { train, car, local },
            rider,
            state: if waiting {
                State::Pending
            } else {
                State::Seated { stand: 0 }
            },
            data: None,
            misses: 0,
        })
    });
}

/// A stand-in of ours joined level `dim`: one no seat holds (back with its chunk or its rider's
/// file) is let off at the level's next tick.
pub(crate) fn joined(dim: usize, stand: EntityRef) {
    JOINED.with_borrow_mut(|j| j.push((dim, stand, None)));
}

/// Forgets `seat`; the train's riders changed, so it is written at the next save.
fn remove(seat: &Seat) {
    SEATS.with_borrow_mut(|s| {
        s.retain(|s| !(s.at == seat.at && s.rider == seat.rider && s.state == seat.state))
    });
    super::railway_data::mark_unsaved();
}

/// The riders of train `train`, in whichever level: carriage, seat, UUID and the data a mob
/// waiting for its carriage keeps (`Carriage.serialisedPassengers`).
pub fn riders_of(train: u32) -> Vec<Rider> {
    SEATS.with_borrow(|s| {
        s.iter()
            .filter(|s| s.at.train == train)
            .map(|s| {
                let data = match s.state {
                    State::Seated { .. } => None,
                    _ => s.data.clone(),
                };
                (s.at.car, s.at.local, s.rider, data)
            })
            .collect()
    })
}

/// `Carriage.write`'s `Passengers`: the riders of train `train` to save with it, only those it
/// carries now. A seated mob is saved with its data now (`saveAsPassenger`; a player saves
/// none); a seat whose stand-in still stands but carries no one is left out, as its rider got off
/// or died since the last tick. A stand-in gone with its chunk before it was put away took its
/// mob, unsaved, with it: the data the seat kept stands for it, unless the mob is still in the
/// seat's level (it got off). A passenger waiting for its carriage is saved with what it kept.
/// Not `fresh`, a seated mob is saved with the data its seat kept, which is at least as new as
/// what the railway's file last had: a fresh one is kept with the seat.
pub fn riders_to_save(host: &mut dyn ServerHost, train: u32, fresh: bool) -> Vec<Rider> {
    let seats: Vec<Seat> =
        SEATS.with_borrow(|s| s.iter().filter(|s| s.at.train == train).cloned().collect());
    let riders: Vec<Rider> = seats
        .into_iter()
        .filter_map(|s| {
            let data = match s.state {
                State::Seated { .. } if host.player(s.rider).is_some() => None,
                // A level parked while another is in place (the railway is saved from the
                // overworld's) shows neither passengers nor its mobs' data: its seats are as its
                // last tick left them, which kept the mob's data (`follow`).
                State::Seated { .. } if !in_place(&*host, s.dim) => s.data,
                State::Seated { stand } => match host.entity(stand) {
                    Some(e) => {
                        let mob =
                            crate::glue::passengers(e, &*host).and_then(|p| p.first().copied())?;
                        match fresh {
                            true => passenger_data(host, mob).or(s.data),
                            false => s.data,
                        }
                    }
                    None if loaded_in(&*host, s.dim, s.rider) => return None,
                    None => s.data,
                },
                _ => s.data,
            };
            Some((s.at.car, s.at.local, s.rider, data))
        })
        .collect();
    if fresh {
        SEATS.with_borrow_mut(|seats| {
            for s in seats.iter_mut().filter(|s| s.at.train == train) {
                let now = riders.iter().find(|r| r.2 == s.rider && r.3.is_some());
                if let (State::Seated { .. }, Some(now)) = (s.state, now) {
                    s.data.clone_from(&now.3);
                }
            }
        });
    }
    riders
}

/// Whether level `dim` is the one in place, whose entities' passengers can be read now.
fn in_place(host: &dyn ServerHost, dim: usize) -> bool {
    level_id(dim)
        .and_then(|id| host.level(&id))
        .is_some_and(|level| level.in_place(host))
}

/// Whether the entity `uuid` is loaded in level `dim`.
fn loaded_in(host: &dyn ServerHost, dim: usize, uuid: u128) -> bool {
    level_id(dim)
        .and_then(|id| host.level(&id))
        .and_then(|level| level.entity_by_uuid(host, EntityUuid(uuid)))
        .is_some()
}

/// Whether the entity `uuid` is loaded in any level.
pub(super) fn loaded_anywhere(host: &dyn ServerHost, uuid: u128) -> bool {
    let dims = with_world(|w| w.dims.len()).unwrap_or(0);
    (0..dims).any(|dim| loaded_in(host, dim, uuid))
}

/// Whether a mob sits on a train's seat: its only copy is the train's save, which has to be
/// written at every world save then.
pub fn any_seated_mob(host: &dyn ServerHost) -> bool {
    SEATS.with_borrow(|s| {
        s.iter()
            .any(|s| matches!(s.state, State::Seated { .. }) && host.player(s.rider).is_none())
    })
}

/// The railway's file was written with every mob that sits.
pub fn all_saved() {
    BOARDED.set(false);
    SAVED.with_borrow_mut(|saved| {
        *saved = SEATS.with_borrow(|s| {
            let with_data = s.iter().filter(|s| s.data.is_some());
            with_data.map(|s| s.rider).collect()
        });
    });
}

/// Whether mob `uuid` is a train's, which has its only copy (`Carriage.serialisedPassengers`).
pub fn holds(uuid: u128) -> bool {
    SEATS.with_borrow(|s| s.iter().any(|s| s.rider == uuid && s.data.is_some()))
}

/// `Entity.saveAsPassenger`: the mob's type and data, its passengers included.
fn passenger_data(host: &mut dyn ServerHost, mob: EntityRef) -> Option<Compound> {
    let kind = mob.kind(&*host)?.name(&*host);
    if kind.is_empty() {
        return None;
    }
    let mut data = mob.nbt(host)?;
    data.insert("id".into(), Tag::String(kind.as_str().into()));
    Some(data)
}

/// Riders of a train loaded as `train` in level `dim`, to sit down again.
pub fn riders_loaded(dim: usize, train: u32, riders: Vec<Rider>) {
    SAVED.with_borrow_mut(|saved| {
        saved.extend(riders.iter().filter(|r| r.3.is_some()).map(|r| r.2));
    });
    SEATS.with_borrow_mut(|s| {
        s.extend(riders.into_iter().map(|(car, local, rider, data)| Seat {
            dim,
            at: Target { train, car, local },
            rider,
            state: State::Pending,
            data,
            misses: 0,
        }))
    });
}

/// Where carriage `at.car`'s entity would stand in level `dim` (`positionAnchor`), and whether
/// seat `at.local` is within the part of it shown there (`isLocalCoordWithin`).
fn anchor(dim: usize, at: Target) -> Option<([f64; 3], bool)> {
    with_world(|w| {
        let t = w.railway.trains.iter().find(|t| t.id == at.train)?;
        let c = usize::from(at.car);
        let d = t.train.presence.get(c)?.iter().find(|d| d.dim == dim)?;
        let p = d.position_anchor?;
        let within = t
            .train
            .level_range(c, dim)
            .contains(block_coord(t.heading, at.local));
        Some((p, within))
    })
    .flatten()
}

/// The block at `p`.
fn block(p: [f64; 3]) -> [i32; 3] {
    p.map(|v| v.floor() as i32)
}

/// `CarriageEntityHandler.isActiveChunk`: the level ticks entities at `pos`. Only the level in
/// place answers that; the trains tick in the overworld, so for any other a loaded chunk will do.
fn active(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    lv.level
        .entity_ticking(&*lv.host, pos)
        .unwrap_or_else(|| lv.is_loaded(pos))
}

/// `DimensionalCarriageEntity.alignEntity`: the trains that wait for chunks
/// (`carriageWaitingForChunks`), as the level 16 blocks on from a carriage, the way it moves, ticks
/// no entities yet and a player sits on it.
pub fn waiting_for_chunks(host: &mut dyn ServerHost) -> HashSet<u32> {
    let seated: Vec<(usize, Target, u128)> = SEATS.with_borrow(|s| {
        s.iter()
            .filter(|s| matches!(s.state, State::Seated { .. }))
            .map(|s| (s.dim, s.at, s.rider))
            .collect()
    });
    let was = ALIGNED.take();
    let mut now = HashMap::new();
    let mut waiting = HashSet::new();
    for (dim, at, rider) in seated {
        let Some(player) = host.player(rider).map(|p| p.entity()) else {
            continue;
        };
        let (Some((anchor, _)), Some(id)) = (anchor(dim, at), level_id(dim)) else {
            continue;
        };
        let key = (at.train, at.car, dim);
        let stands = was.get(&key).copied().unwrap_or(anchor);
        let ahead = player
            .position(&*host)
            .and_then(|p| chunk_ahead(stands, anchor, p));
        let held = ahead.is_some_and(|ahead| {
            ServerLevel::new(&mut *host, &id).is_some_and(|lv| !active(&lv, block(ahead)))
        });
        if held {
            waiting.insert(at.train);
            now.insert(key, stands);
        } else {
            now.entry(key).or_insert(anchor);
        }
    }
    ALIGNED.set(now);
    waiting
}

/// Where carriage `at.car`'s entity stands in the level, when it has one (`createEntity`): its
/// anchor in an entity-ticking chunk, and seat `at.local` within the part of it here and in an
/// entity-ticking chunk too, as its stand-in would be.
fn carried(lv: &ServerLevel<'_>, at: Target) -> Option<[f64; 3]> {
    let (pos, within) = anchor(lv.dim, at)?;
    let seat = frame(lv.dim, at)?.seat(at.local);
    (within && active(lv, block(pos)) && active(lv, block(seat))).then_some(pos)
}

/// `DimensionalCarriageEntity.updatePassengerLoadout`, the half that seats saved passengers:
/// once the carriage's entity would be back (`createEntity`, its anchor in an entity-ticking
/// chunk) and the seat is within the part of it here, a saved mob is spawned again where the
/// carriage stands (`EntityType.loadEntityRecursive`, `moveTo(positionAnchor)`) and seated, and
/// its entry goes; one that couldn't be spawned or seated waits on (in Create it is gone). A player
/// saved here (the game closed without their logging out) comes back as one who did
/// (`contraptions::rejoin`). A rider saved by UUID alone (an older save) is found by it anywhere in
/// the level; its entry goes once the carriage has been back `GRACE_TICKS` ticks without it, as it
/// would hold up a train waiting for its conductors. Should it be a player's, who joins a server
/// later than that, they sit down as they log in. Those of a train gone are forgotten.
/// Whichever level shows the seat has its rider: a train can stand in two.
fn seat_pending(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let waiting: Vec<Seat> = SEATS.with_borrow(|s| {
        s.iter()
            .filter(|s| s.state == State::Pending)
            .cloned()
            .collect()
    });
    for seat in waiting {
        let (at, uuid) = (seat.at, seat.rider);
        let exists =
            with_world(|w| w.railway.trains.iter().any(|t| t.id == at.train)).unwrap_or(false);
        if !exists {
            remove(&seat);
            continue;
        }
        if let Some(p) = lv.host.player(uuid) {
            remove(&seat);
            crate::glue::contraptions::rejoin::seated_on(lv.host, p, at);
            continue;
        }
        let Some(spawn_at) = carried(lv, at) else {
            continue;
        };
        if let Some(mut data) = seat.data.clone() {
            // Someone else sits there: it waits for them to get off.
            if occupied(at) {
                continue;
            }
            // Back with its chunk already (saved there as the world saved): that one sits.
            let there = lv.level.entity_by_uuid(&*lv.host, EntityUuid(uuid));
            if there.is_none() && seat.misses > 0 {
                missed(&seat, seat.misses - 1);
                continue;
            }
            let mob = there.or_else(|| {
                let Some(Tag::String(kind)) = data.remove(&"id".into()) else {
                    return None;
                };
                let kind = kind.to_string().ok()?;
                let spawned = lv.level.summon(lv.host, &kind, spawn_at, data);
                spawned.ok().flatten()
            });
            // The only copy of it: refused, it waits and is asked for again a little later.
            match mob {
                Some(mob) if sit_entity(lv.host, dim, mob, at) => remove(&seat),
                Some(_) => {}
                None => {
                    if REFUSED.with_borrow_mut(|r| r.insert(uuid)) {
                        crate::create_log!(
                            "[create] a mob saved on a train's seat can't be put back yet"
                        );
                    }
                    missed(&seat, GRACE_TICKS);
                }
            }
            continue;
        }
        let found = lv
            .level
            .entity_by_uuid(&*lv.host, EntityUuid(uuid))
            .filter(|e| e.level(&*lv.host) == Some(lv.level));
        match found {
            Some(rider) => {
                if sit_entity(lv.host, dim, rider, at) {
                    remove(&seat);
                }
            }
            None if seat.misses + 1 >= GRACE_TICKS => {
                remove(&seat);
                if let Some(f) = frame(dim, at) {
                    crate::glue::contraptions::rejoin::seat_kept(uuid, at, f.seat(at.local));
                }
            }
            None => missed(&seat, seat.misses + 1),
        }
    }
}

fn missed(seat: &Seat, misses: u8) {
    let of = |s: &&mut Seat| s.at == seat.at && s.rider == seat.rider && s.state == seat.state;
    SEATS.with_borrow_mut(|s| {
        if let Some(s) = s.iter_mut().find(of) {
            s.misses = misses;
        }
    });
}

/// `DimensionalCarriageEntity.removeAndSaveEntity`, for a carriage that left the
/// entity-ticking chunks (`leftTickingChunks`): a mob on its seat is saved with the carriage
/// (`saveAsPassenger`) and taken away, to be spawned again when the carriage is back; a player
/// just gets off (`dismountPlayer` without capture).
fn put_away(lv: &mut ServerLevel<'_>, seat: &Seat, stand: EntityRef, rider: EntityRef) {
    let player = lv.host.player(seat.rider).is_some();
    let data = if player {
        None
    } else {
        passenger_data(lv.host, rider)
    };
    rider.stop_riding(lv.host);
    stand.discard(lv.host);
    let Some(data) = data else {
        SEATS.with_borrow_mut(|v| v.retain(|v| v.state != seat.state));
        super::railway_data::mark_unsaved();
        return;
    };
    rider.discard(lv.host);
    SEATS.with_borrow_mut(|v| {
        if let Some(s) = v.iter_mut().find(|v| v.state == seat.state) {
            s.state = State::Pending;
            s.data = Some(data);
            s.misses = 0;
        }
    });
    super::railway_data::mark_unsaved();
}

/// `DimensionalCarriageEntity.updatePassengerLoadout`, the half that seats the riders let off in
/// the other level: each sits down once they are in this level and the carriage shows their seat
/// here. Create runs it when the range changes; the game moves a player after the tick, so it
/// runs every tick for the riders waiting.
///
/// A player sits down only once the carriage's entity would be here (`carried`): as they arrive
/// the chunks may not tick yet, and a carriage out of the ticking ones lets its players off
/// (`put_away`). Who can't within `GRACE_TICKS` is taken along to where the train is, or put on
/// the ground out of its way, as one who comes back to it (`contraptions::rejoin`); in Create they
/// stay where they arrived.
fn seat_crossing(lv: &mut ServerLevel<'_>) {
    let crossing: Vec<(Seat, bool)> = SEATS.with_borrow(|s| {
        s.iter()
            .filter_map(|s| match s.state {
                State::Crossing { player } => Some((s.clone(), player)),
                _ => None,
            })
            .collect()
    });
    let dim = lv.dim;
    for (seat, player) in crossing {
        let (at, uuid) = (seat.at, seat.rider);
        let c = usize::from(at.car);
        let Some((heading, here, range)) = with_world(|w| {
            let t = w.railway.trains.iter().find(|t| t.id == at.train)?;
            Some((
                t.heading,
                t.train
                    .presence
                    .get(c)
                    .is_some_and(|l| l.iter().any(|d| d.dim == dim)),
                t.train.level_range(c, dim),
            ))
        })
        .flatten() else {
            remove(&seat);
            continue;
        };
        let shown = here && range.contains(block_coord(heading, at.local));
        let rider = if player {
            let Some(p) = lv.host.player(uuid) else {
                remove(&seat);
                continue;
            };
            p.entity()
        } else {
            let Some(mob) = lv.level.entity_by_uuid(&*lv.host, EntityUuid(uuid)) else {
                continue;
            };
            mob
        };
        if rider.level(&*lv.host) != Some(lv.level) {
            continue;
        }
        let ready = shown && (!player || carried(lv, at).is_some());
        // A refused sit (the seat taken meanwhile) keeps the rider waiting for it, a player not for
        // longer than the chunks.
        if ready && sit_entity(lv.host, dim, rider, at) {
            remove(&seat);
        } else if player && seat.misses < GRACE_TICKS {
            missed(&seat, seat.misses + 1);
        } else if let Some(p) = lv.host.player(uuid).filter(|_| player) {
            remove(&seat);
            crate::glue::contraptions::rejoin::seated_on(lv.host, p, at);
        }
    }
}

/// Whether `e` was taken across a portal from a seat of train `train` and waits here, on the track,
/// to sit down on it again: no carriage of that train runs them over. In Create a mob crosses as
/// saved data, and to the client of a player who has just come every carriage is new, which hurts
/// nobody at first (`nonDamageTicks`). Who finds their seat taken, or whose carriage left this level
/// without them, is no rider any more.
pub fn crosses(lv: &ServerLevel<'_>, train: u32, e: EntityRef) -> bool {
    let riders: Vec<(Target, u128)> = SEATS.with_borrow(|s| {
        s.iter()
            .filter(|w| w.at.train == train && matches!(w.state, State::Crossing { .. }))
            .filter(|w| {
                !s.iter()
                    .any(|s| s.at == w.at && matches!(s.state, State::Seated { .. }))
            })
            .map(|w| (w.at, w.rider))
            .collect()
    });
    riders
        .into_iter()
        .filter(|(at, _)| frame(lv.dim, *at).is_some())
        .any(|(_, r)| lv.level.entity_by_uuid(&*lv.host, EntityUuid(r)) == Some(e))
}

/// `Carriage.DimensionalCarriageEntity.dismountPlayer` (capturing), and the same for a mob, which
/// Create saves as the seat's passenger data (`updatePassengerLoadout`): the rider gets off their
/// seat and is taken to where the carriage is in the other level, `to`, keeping the way they look
/// (`sp.getYRot(), sp.getXRot()`); a player is awarded `train_portal`. Their seat is kept for
/// them until they sit down there. The player's portal cooldown is not set (`API_GAPS.md`).
fn dismount_rider(
    lv: &mut ServerLevel<'_>,
    seat: Seat,
    stand: u32,
    rider: EntityRef,
    (dim, at): (usize, [f64; 3]),
) {
    let player = lv.host.player(seat.rider);
    // The rider is in the other level now, saved with its chunk there: the seat keeps no copy
    // of it (in Create a crossing mob is only the carriage's), so it is never saved twice.
    SEATS.with_borrow_mut(|v| {
        if let Some(s) = v.iter_mut().find(|s| s.state == (State::Seated { stand })) {
            s.state = State::Crossing {
                player: player.is_some(),
            };
            s.data = None;
        }
    });
    super::railway_data::mark_unsaved();
    let rotation = rider.rotation(&*lv.host);
    rider.stop_riding(lv.host);
    if let Some(id) = level_id(dim) {
        rider.teleport_to_level(lv.host, &id, at, rotation);
    }
    // Discarded in the tick its rider travels in, the game has it back at the next (`API_GAPS.md`):
    // it goes then.
    if let Some(stand) = lv.host.entity(stand) {
        joined(lv.dim, stand);
    }
    if let Some(player) = player {
        crate::glue::advancements::award(lv.host, player, "train_portal");
    }
}

/// Each seat of train `train` that has a rider: its carriage, its block, whether the rider is a
/// non-player mob (a player never conducts), and whether it waits to be seated (a saved
/// passenger, `Pending` or `Crossing`). Create does not recount a carriage's conductors until
/// those passengers have loaded.
pub fn for_each_seat(
    train: u32,
    host: &dyn ServerHost,
    mut f: impl FnMut(u16, [i32; 3], bool, bool),
) {
    SEATS.with_borrow(|s| {
        for seat in s.iter().filter(|s| s.at.train == train) {
            let (seated, waiting) = match seat.state {
                State::Seated { .. } => (true, false),
                State::Pending | State::Crossing { .. } => (false, true),
            };
            let mob = seated && host.player(seat.rider).is_none();
            f(seat.at.car, seat.at.local, mob, waiting);
        }
    });
}

/// `EntityHats.shouldRenderTrainHat`: who wears a train's hat in level `dim`.
pub(in crate::glue) fn hats(host: &dyn ServerHost, dim: usize) -> Vec<(u32, Hat)> {
    let seated: Vec<(Target, u32)> = SEATS.with_borrow(|s| {
        s.iter()
            .filter(|s| s.dim == dim)
            .filter_map(|s| match s.state {
                State::Seated { stand } => Some((s.at, stand)),
                _ => None,
            })
            .collect()
    });
    let mut worn = Vec::new();
    for (at, stand) in seated {
        let (conducts, scheduled) = super::conductor::on_seat(host, at);
        let riders = (host.entity(stand)).and_then(|e| crate::glue::passengers(e, host));
        for rider in riders.unwrap_or_default() {
            let player = host.living(rider).is_some_and(|l| l.player(host).is_some());
            if let Some(hat) = Hat::on_train(conducts, scheduled, player) {
                worn.push((rider.id(), hat));
            }
        }
    }
    worn
}

/// The players seated on each train (`countPlayerPassengers`).
pub fn passengers(host: &dyn ServerHost) -> std::collections::HashMap<u32, i32> {
    // A player who left the level is off the seat before the level ticks again and frees it.
    let here = |s: &Seat| {
        let level = level_id(s.dim).and_then(|id| host.level(&id));
        level.is_some()
            && host
                .player(s.rider)
                .is_some_and(|p| p.entity().level(host) == level)
    };
    let mut out = std::collections::HashMap::new();
    SEATS.with_borrow(|s| {
        for s in s
            .iter()
            .filter(|s| matches!(s.state, State::Seated { .. }) && here(s))
        {
            *out.entry(s.at.train).or_insert(0) += 1;
        }
    });
    out
}

/// Whether the carriage block `at` is a seat (`AllBlockTags.SEATS`, as `Contraption.seats`).
pub fn is_seat(host: &dyn ServerHost, state: crate::platform::BlockState) -> bool {
    crate::glue::contraptions::moving_seats::is_seat(host, state)
}

/// The carriage's frame now in level `dim`, none while it is not in it.
fn frame(dim: usize, at: Target) -> Option<Frame> {
    with_world(|w| {
        let r = &w.railway;
        let t = r.trains.iter().find(|t| t.id == at.train)?;
        let c = usize::from(at.car);
        let (pivot, front) = t.train.level_pose(&r.net.graph, c, dim, t.heading)?;
        Some(Frame::new(pivot, front, t.heading))
    })
    .flatten()
}

/// The stand-in's compound: tagged as ours.
fn stand_nbt() -> Compound {
    let mut nbt = Compound::new();
    nbt.insert("Tags".into(), Tag::List(vec![Tag::String(TAG.into())]));
    nbt
}

/// `handlePlayerInteraction`'s seat branch: `player` clicked the carriage's seat `at`. A mob sitting
/// there is let off first, and one the player leads sits in their place (`SeatBlock.getLeashed`).
/// Whether the click was taken.
pub fn click(lv: &mut ServerLevel<'_>, player: PlayerRef, at: Target) -> bool {
    let me = player.entity();
    let rides = me.vehicle(&*lv.host).is_some();
    let sits = seated_at(at).map(|(_, uuid)| lv.host.player(uuid).is_some());
    if seat_click(rides, sits) == SeatClick::Refused {
        return false;
    }
    let rider = crate::glue::contraptions::seats::leashed(lv, me).unwrap_or(me);
    if !vacate(lv.host, at) {
        return false;
    }
    sit_entity(lv.host, lv.dim, rider, at)
}

/// The stand-in on the carriage's seat `at`, and who sits on it.
fn seated_at(at: Target) -> Option<(u32, u128)> {
    SEATS.with_borrow(|s| {
        s.iter().find_map(|s| match s.state {
            State::Seated { stand } if s.at == at => Some((stand, s.rider)),
            _ => None,
        })
    })
}

/// Who sits on the carriage's seat `at` is let off; whether it is free.
fn vacate(host: &mut dyn ServerHost, at: Target) -> bool {
    let Some((stand, _)) = seated_at(at) else {
        return true;
    };
    let Some(e) = host.entity(stand) else {
        return false;
    };
    e.eject_passengers(host);
    e.discard(host);
    SEATS.with_borrow_mut(|s| s.retain(|s| s.state != (State::Seated { stand })));
    true
}

fn occupied(at: Target) -> bool {
    seated_at(at).is_some()
}

/// `rider` (a player, or a mob a train took along from a seat) sits on the carriage's seat
/// `at`. Whether it sat.
pub fn sit_entity(host: &mut dyn ServerHost, dim: usize, rider: EntityRef, at: Target) -> bool {
    if occupied(at) {
        return false;
    }
    let Some(f) = frame(dim, at) else {
        return false;
    };
    let Some(level) = rider.level(&*host) else {
        return false;
    };
    if rider.vehicle(&*host).is_some() {
        rider.stop_riding(host);
    }
    let Ok(Some(stand)) = level.summon(
        host,
        "minecraft:item_display",
        f.seat(at.local),
        stand_nbt(),
    ) else {
        return false;
    };
    // Never saved with its chunk, nor its rider with it: the train's save is the only copy
    // (`CarriageContraptionEntity.shouldBeSaved`). A stand-in that would be saved is not used,
    // or the rider would be saved twice.
    if stand.set_persistent(host, false) != Ok(true) {
        stand.discard(host);
        return false;
    }
    let id = stand.id();
    let rode = rider.start_riding(host, stand, true).is_ok();
    if !rode {
        stand.discard(host);
        return false;
    }
    let middle = f.to_world(moving_seats::middle(at.local));
    let now = level.game_time(&*host).unwrap_or(0);
    moving_seats::starts_in(id, middle.map(|v| v.floor() as i32), now);
    sitting_pose(host, rider, true);
    let uuid = rider.uuid(host).unwrap_or(0);
    crate::glue::advancements::seated(host, uuid);
    let data = match host.player(uuid) {
        Some(_) => None,
        None => passenger_data(host, rider),
    };
    if data.is_some() && !SAVED.with_borrow(|s| s.contains(&uuid)) {
        BOARDED.set(true);
    }
    SEATS.with_borrow_mut(|s| {
        s.push(Seat {
            dim,
            at,
            rider: uuid,
            state: State::Seated { stand: id },
            data,
            misses: 0,
        })
    });
    super::railway_data::mark_unsaved();
    true
}

/// `addSittingPassenger` of `/create passenger`: a player puts a mob off the seat `at`; anyone else
/// keeps it.
pub fn board(host: &mut dyn ServerHost, dim: usize, rider: EntityRef, at: Target) -> bool {
    if let Some((_, sits)) = seated_at(at) {
        let uuid = rider.uuid(host);
        if host.player(sits).is_some() || uuid.and_then(|u| host.player(u)).is_none() {
            return false;
        }
        if !vacate(host, at) {
            return false;
        }
    }
    sit_entity(host, dim, rider, at)
}

/// The carriage seat entity `rider` sits on, if it rides one of ours.
pub fn seat_of(host: &dyn ServerHost, rider: EntityRef) -> Option<Target> {
    seat_on(rider.vehicle(host)?.id()).map(|s| s.at)
}

/// The carriage seat player `rider` was taken across a portal for and doesn't sit on yet.
pub fn crosses_to(rider: u128) -> Option<Target> {
    SEATS.with_borrow(|s| {
        s.iter()
            .find(|s| s.rider == rider && s.state == (State::Crossing { player: true }))
            .map(|s| s.at)
    })
}

/// Whether nobody sits on the carriage seat `at`.
pub fn is_free(at: Target) -> bool {
    SEATS.with_borrow(|s| {
        !s.iter()
            .any(|s| s.at == at && matches!(s.state, State::Seated { .. }))
    })
}

/// Where the point `place` of carriage `at.car` (in its blocks' space, over the block `at.local`) is,
/// and in which level: of two, the one that shows that block.
pub fn place_in(at: Target, place: [f64; 3]) -> Option<(usize, [f64; 3])> {
    let dims = with_world(|w| {
        let t = w.railway.trains.iter().find(|t| t.id == at.train)?;
        let c = usize::from(at.car);
        let block = block_coord(t.heading, at.local);
        let mut dims: Vec<usize> = t.train.presence.get(c)?.iter().map(|d| d.dim).collect();
        dims.sort_by_key(|d| !t.train.level_range(c, *d).contains(block));
        Some(dims)
    });
    let mut dims = dims.flatten()?.into_iter();
    dims.find_map(|dim| Some((dim, frame(dim, at)?.to_world(place))))
}

/// A player logs out: their seat is free, and the train saves nothing of them.
pub fn logged_out(host: &mut dyn ServerHost, player: u128) {
    let left =
        SEATS.with_borrow_mut(|s| s.extract_if(.., |s| s.rider == player).collect::<Vec<_>>());
    if left.is_empty() {
        return;
    }
    super::railway_data::mark_unsaved();
    for seat in left {
        if let State::Seated { stand } = seat.state
            && let Some(stand) = host.entity(stand)
        {
            stand.discard(host);
        }
    }
}

/// The seats of carriage `car` in use in level `dim`.
pub fn seats_of(dim: usize, train: u32, car: usize) -> Vec<create_engine::contact::Seat> {
    SEATS.with_borrow(|s| {
        s.iter()
            .filter(|s| s.dim == dim && s.at.train == train && usize::from(s.at.car) == car)
            .filter_map(|s| match s.state {
                State::Seated { stand } => {
                    Some(create_engine::train_controls::seat_on(stand, s.at.local))
                }
                _ => None,
            })
            .collect()
    })
}

/// The seat whose stand-in is `stand`.
fn seat_on(stand: u32) -> Option<Seat> {
    SEATS.with_borrow(|s| {
        s.iter()
            .find(|s| s.state == (State::Seated { stand }))
            .cloned()
    })
}

/// A rider got off `vehicle`: if it is one of ours, it moves first to where Create lets them off
/// (`ContraptionDismountLocation`), so the game puts them there, and off the ground, where no
/// train runs them over.
pub fn dismounted(host: &mut dyn ServerHost, vehicle: u32, rider: u32) {
    let Some(s) = seat_on(vehicle) else {
        return;
    };
    if let Some(rider) = host.entity(rider) {
        sitting_pose(host, rider, false);
        let _ = rider.set_on_ground(host, false);
    }
    if let (Some(f), Some(stand)) = (frame(s.dim, s.at), host.entity(vehicle)) {
        let at = f.dismount(s.at.local);
        stand.teleport_to(host, at, None);
        if let Some(player) = host.player(s.rider) {
            footing::let_off(s.dim, rider, at);
            contacts::seat_left(host, player, at);
        }
        crate::glue::advancements::let_off(host, s.rider, at);
    }
    super::railway_data::mark_unsaved();
}

/// `Contraption.addPassengersToWorld`: train `train` was taken apart, each block of a carriage at
/// `place` of its number and offset. A rider whose seat landed on a free seat block sits there; the
/// others are let off, and those crossing into another level forgotten.
pub fn landed(
    lv: &mut ServerLevel<'_>,
    train: u32,
    place: impl Fn(usize, [i32; 3]) -> Option<[i32; 3]>,
) {
    use crate::glue::contraptions::seats;

    let mut seated = Vec::new();
    SEATS.with_borrow_mut(|s| {
        s.retain(|s| {
            if s.at.train != train {
                return true;
            }
            match s.state {
                State::Seated { stand } => seated.push((s.dim, s.at, stand)),
                // Left for `seat_pending`, which forgets it with its train: a mob put away
                // goes with the train, as Create discards a removed train's saved passengers.
                State::Pending => return true,
                State::Crossing { .. } => {}
            }
            false
        })
    });
    for (dim, at, stand) in seated {
        let Some(e) = lv.host.entity(stand) else {
            continue;
        };
        let rider = crate::glue::passengers(e, &*lv.host).and_then(|p| p.first().copied());
        e.eject_passengers(lv.host);
        e.discard(lv.host);
        if let (Some(rider), Some(block)) = (rider, place(usize::from(at.car), at.local))
            && dim == lv.dim
            && seats::is_seat(lv, block)
            && !seats::occupied(dim, block)
        {
            seats::sit_down(lv, block, rider);
        }
    }
    super::railway_data::mark_unsaved();
}

/// Train `train` goes (`CarriageContraptionEntity.tickContraption` discards one without a train), and
/// still has its frames: who sits on it is let off beside their seat. A mob put away goes with it, as
/// Create's saved passengers do; one a stand-in can't be found for is let off by [`follow`].
pub fn train_removed(host: &mut dyn ServerHost, train: u32) {
    let seated: Vec<(usize, u32)> = SEATS.with_borrow(|s| {
        s.iter()
            .filter(|s| s.at.train == train)
            .filter_map(|s| match s.state {
                State::Seated { stand } => Some((s.dim, stand)),
                _ => None,
            })
            .collect()
    });
    for (dim, id) in seated {
        let Some(level) = level_id(dim) else { continue };
        let Some(lv) = ServerLevel::new(&mut *host, &level) else {
            continue;
        };
        let Some(stand) = lv.host.entity(id) else {
            continue;
        };
        stand.eject_passengers(lv.host);
        stand.discard(lv.host);
        SEATS.with_borrow_mut(|s| s.retain(|s| s.state != (State::Seated { stand: id })));
    }
    SEATS.with_borrow_mut(|s| {
        s.retain(|s| s.at.train != train || !matches!(s.state, State::Crossing { .. }));
    });
}

/// The trains moved while the game doesn't tick this level: a mob whose carriage crossed into
/// another level goes on with it, from the data its seat last kept, as the game neither reads
/// nor removes the mob itself now (`leave_behind` does).
pub fn idle_tick(lv: &ServerLevel<'_>) {
    let dim = lv.dim;
    let crossed: Vec<u32> = SEATS.with_borrow(|s| {
        s.iter()
            .filter(|s| s.dim == dim && s.data.is_some() && lv.host.player(s.rider).is_none())
            .filter_map(|s| match s.state {
                State::Seated { stand } => Some((stand, s.at)),
                _ => None,
            })
            .filter(|&(_, at)| {
                let (leaves, across) = crossing(dim, at);
                matches!(
                    fate(leaves, frame(dim, at).is_some(), across),
                    Fate::Cross(_)
                )
            })
            .map(|(stand, _)| stand)
            .collect()
    });
    if crossed.is_empty() {
        return;
    }
    SEATS.with_borrow_mut(|v| {
        for s in v.iter_mut() {
            if matches!(s.state, State::Seated { stand } if crossed.contains(&stand)) {
                s.state = State::Pending;
                s.misses = 0;
            }
        }
    });
    LEFT_BEHIND.with_borrow_mut(|l| l.extend(crossed.into_iter().map(|stand| (dim, stand))));
    super::railway_data::mark_unsaved();
}

/// The level ticks again: the stand-ins whose mobs went on with their carriages (`idle_tick`) go,
/// and what sits on them.
fn leave_behind(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let left: Vec<u32> = LEFT_BEHIND.with_borrow_mut(|l| {
        let here = l.iter().filter(|l| l.0 == dim).map(|l| l.1).collect();
        l.retain(|l| l.0 != dim);
        here
    });
    for stand in left {
        let Some(stand) = lv.host.entity(stand) else {
            continue;
        };
        for mob in crate::glue::passengers(stand, &*lv.host).unwrap_or_default() {
            mob.stop_riding(lv.host);
            mob.discard(lv.host);
        }
        stand.discard(lv.host);
    }
}

/// Whether seat `at` is out of level `dim`'s part of its carriage, and where the carriage is in
/// another level.
fn crossing(dim: usize, at: Target) -> (bool, Option<(usize, [f64; 3])>) {
    with_world(|w| {
        let t = w.railway.trains.iter().find(|t| t.id == at.train)?;
        let c = usize::from(at.car);
        Some((
            t.train
                .rider_leaves(c, dim, block_coord(t.heading, at.local)),
            t.train.across_to(c, dim),
        ))
    })
    .flatten()
    .unwrap_or((false, None))
}

/// The level's tick, after the trains moved: stand-ins and displays that came back go, each seat in
/// use
/// moves to its seat, and goes when it has no rider or its train is gone.
pub fn tick(lv: &mut ServerLevel<'_>) {
    leave_behind(lv);
    // An older version's displays (saved with their chunk and back with it) are discarded.
    if lv.game_time() % SWEEP_TICKS == 0 {
        for kind in ["block_display", "item_display", "text_display"] {
            lv.run_command(&format!("kill @e[type=minecraft:{kind},tag={DISPLAYS}]"));
        }
    }
    let held =
        |id| SEATS.with_borrow(|s| s.iter().any(|s| s.state == (State::Seated { stand: id })));
    crate::glue::contraptions::moving_seats::let_off_strays(lv, &JOINED, held, |_, _| false);
    seat_pending(lv);
    seat_crossing(lv);
    follow(lv);
}

/// Whether the carriage seat `at` puts its rider off at a solid block: its carriage is in this level
/// alone (`notInPortal`) and its controls haven't turned the seat's kind off.
fn puts_off(lv: &ServerLevel<'_>, at: Target) -> bool {
    let car = usize::from(at.car);
    let whole = with_world(|w| {
        let t = w.railway.trains.iter().find(|t| t.id == at.train)?;
        Some(t.train.level_range(car, lv.dim) == LocalRange::WHOLE)
    });
    if whole.flatten() != Some(true) {
        return false;
    }
    let key = super::cargo_key(at.train, car);
    let state = super::carriage_states(key)
        .and_then(|blocks| blocks.into_iter().find(|(o, _)| *o == at.local));
    state.is_some_and(|(_, state)| {
        moving_seats::puts_off(&*lv.host, state)
            && !super::cargo::is_disabled(key, &state.block().name(&*lv.host))
    })
}

/// Each seat in use in the level moves to its seat, is put away with a carriage that left the
/// ticking chunks, gets off to cross into the other level, or goes when it has no rider or its
/// train is gone.
fn follow(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let seated: Vec<(Seat, u32)> = SEATS.with_borrow(|s| {
        s.iter()
            .filter_map(|s| match s.state {
                State::Seated { stand } if s.dim == dim => Some((s.clone(), stand)),
                _ => None,
            })
            .collect()
    });
    for (s, id) in seated {
        let stand: Option<EntityRef> = lv.host.entity(id);
        let rider = stand
            .and_then(|e| crate::glue::passengers(e, &*lv.host))
            .and_then(|p| p.first().copied());
        let f = frame(dim, s.at);
        let (leaves, across) = match rider {
            Some(_) => crossing(dim, s.at),
            None => (false, None),
        };
        match (stand, f, rider, fate(leaves, f.is_some(), across)) {
            (Some(e), Some(_), Some(rider), Fate::Follow) if leaves_ticking(lv, s.at) => {
                put_away(lv, &s, e, rider);
            }
            (Some(e), Some(f), Some(rider), Fate::Follow) => {
                let middle = f.to_world(moving_seats::middle(s.at.local));
                if let Some(at) = moving_seats::reaches_solid(lv, id, middle, false)
                    && puts_off(lv, s.at)
                {
                    SEATS.with_borrow_mut(|v| {
                        v.retain(|v| v.state != (State::Seated { stand: id }));
                    });
                    let player = lv.host.player(s.rider).map(|_| s.rider);
                    moving_seats::put_off(lv, e, rider, player, at);
                    super::railway_data::mark_unsaved();
                    continue;
                }
                let to = f.seat(s.at.local);
                let player = lv.host.player(s.rider).is_some();
                crate::glue::contraptions::moving_seats::follow(lv.host, e, to, player);
                // Outside the overworld, the level the railway is saved from, the data kept is
                // what the save will write, so it is kept each tick.
                let saved_from_here = level_id(dim).as_deref() == Some(SAVED_FROM);
                if !player && (!saved_from_here || lv.game_time() % SNAPSHOT_TICKS == 0) {
                    snapshot(lv.host, id, rider);
                }
            }
            // Nothing would seat a mob again in a level that doesn't tick: it goes along as data
            // until the carriage shows its seat in one that does.
            (Some(e), _, Some(rider), Fate::Cross((to, _)))
                if lv.host.player(s.rider).is_none() && !crate::glue::world::ticking(to) =>
            {
                put_away(lv, &s, e, rider);
            }
            (Some(_), _, Some(rider), Fate::Cross(to)) => dismount_rider(lv, s, id, rider, to),
            (_, _, Some(_), Fate::Wait) => {}
            _ => {
                // The stand-in went with its chunk before it could be put away, and its mob,
                // never saved with it, went too: the seat waits for its carriage with the data
                // it last kept, as if put away then. A mob still in the level only got off.
                let train_exists =
                    with_world(|w| w.railway.trains.iter().any(|t| t.id == s.at.train))
                        .unwrap_or(false);
                let free = lv
                    .level
                    .entity_by_uuid(&*lv.host, EntityUuid(s.rider))
                    .is_some();
                if stand.is_none() && train_exists && !free {
                    SEATS.with_borrow_mut(|v| {
                        for seat in v.iter_mut() {
                            if seat.state == (State::Seated { stand: id }) {
                                seat.state = State::Pending;
                                seat.misses = 0;
                            }
                        }
                    });
                    super::railway_data::mark_unsaved();
                    continue;
                }
                if let Some(e) = stand {
                    e.eject_passengers(lv.host);
                    e.discard(lv.host);
                }
                SEATS.with_borrow_mut(|v| v.retain(|v| v.state != (State::Seated { stand: id })));
                // Its rider is no longer the train's to save, should no other mob sit.
                super::railway_data::mark_unsaved();
            }
        }
    }
}

/// Whether seat `at` is in level `lv` and its carriage has no entity there any more
/// (`leftTickingChunks`): its anchor, or the seat's own block, is out of the entity-ticking chunks.
fn leaves_ticking(lv: &ServerLevel<'_>, at: Target) -> bool {
    let Some((pos, _)) = anchor(lv.dim, at) else {
        return false;
    };
    let seat = frame(lv.dim, at).map(|f| block(f.seat(at.local)));
    !active(lv, block(pos)) || seat.is_some_and(|p| !active(lv, p))
}

/// Keeps the data of the mob on stand-in `stand` with its seat, for a stand-in that goes with its
/// chunk before it is put away.
fn snapshot(host: &mut dyn ServerHost, stand: u32, mob: EntityRef) {
    let Some(data) = passenger_data(host, mob) else {
        return;
    };
    SEATS.with_borrow_mut(|v| {
        if let Some(s) = v.iter_mut().find(|s| s.state == (State::Seated { stand })) {
            s.data = Some(data);
        }
    });
}

/// Chunk `chunk` of level `lv` stops ticking entities (its ticket level left entity ticking, told
/// before the game unloads its entities): each carriage seat there is put away now, as the tick
/// would (`leftTickingChunks`, `removeAndSaveEntity`).
///
/// A mob that sat down since the railway's file was written is in no file once the game writes
/// the chunk it came from without it: the railway's is written first.
pub fn chunk_left_ticking(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) {
    if BOARDED.get() {
        super::railway_data::mark_unsaved();
        super::railway_data::flush(lv);
    }
    let dim = lv.dim;
    let seated: Vec<(Seat, u32)> = SEATS.with_borrow(|s| {
        s.iter()
            .filter_map(|s| match s.state {
                State::Seated { stand } if s.dim == dim => Some((s.clone(), stand)),
                _ => None,
            })
            .collect()
    });
    let in_chunk = |p: [f64; 3]| {
        let b = block(p);
        [b[0] >> 4, b[2] >> 4] == chunk
    };
    for (s, id) in seated {
        let Some(stand) = lv.host.entity(id) else {
            continue;
        };
        let here = stand.position(&*lv.host).is_some_and(in_chunk)
            || anchor(dim, s.at).is_some_and(|(p, _)| in_chunk(p));
        if !here || !leaves_ticking(lv, s.at) {
            continue;
        }
        let rider = crate::glue::passengers(stand, &*lv.host).and_then(|p| p.first().copied());
        if let Some(rider) = rider {
            put_away(lv, &s, stand, rider);
        }
    }
}

/// What a seated rider's carriage does to them this tick.
#[derive(Debug, PartialEq)]
enum Fate {
    /// The carriage is here: the seat follows it.
    Follow,
    /// The carriage has a place in the other level: they get off and are taken there
    /// (`Carriage.DimensionalCarriageEntity.dismountPlayer` runs only then).
    Cross((usize, [f64; 3])),
    /// The carriage has left this level and has no place yet in the other: they stay seated.
    Wait,
    /// Nothing carries them.
    Off,
}

fn fate(leaves: bool, in_level: bool, across: Option<(usize, [f64; 3])>) -> Fate {
    match (leaves, in_level, across) {
        (false, true, _) => Fate::Follow,
        (true, _, Some(to)) | (false, false, Some(to)) => Fate::Cross(to),
        (true, _, None) => Fate::Wait,
        (false, false, None) => Fate::Off,
    }
}

#[cfg(test)]
pub(in crate::glue) mod tests {
    use super::super::test_server::{TestServer, VILLAGER, isolated_assembly};
    use super::*;
    use crate::glue::world::with_test_world;

    const SEAT: Target = Target {
        train: 3,
        car: 0,
        local: [0, 0, 1],
    };

    fn on_seat(rider: u128) -> Seat {
        Seat {
            dim: 0,
            at: SEAT,
            rider,
            state: State::Seated { stand: 99 },
            data: None,
            misses: 0,
        }
    }

    fn waiting(state: State, at: Target, rider: u128) -> Seat {
        Seat {
            dim: 0,
            at,
            rider,
            state,
            data: None,
            misses: 0,
        }
    }

    #[test]
    fn a_rider_let_off_across_a_portal_is_taken_to_the_other_level_and_awarded() {
        isolated_assembly(
            "glue::trains::riding::tests::a_rider_let_off_across_a_portal_is_taken_to_the_other_level_and_awarded",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.join(7);
                let player = s.level().host.player(7).unwrap();
                let rider = player.entity();
                s.rotations.push((rider, [90.0, 15.0]));
                with_test_world(world, || {
                    SEATS.with_borrow_mut(|v| v.push(on_seat(7)));
                    let to = [41.0, 64.0, 0.5];
                    dismount_rider(&mut s.level(), on_seat(7), 99, rider, (1, to));
                    assert_eq!(
                        s.level_teleports,
                        [(
                            rider,
                            "minecraft:the_nether".to_owned(),
                            to,
                            Some([90.0, 15.0])
                        )]
                    );
                    assert_eq!(s.criteria, [(7, "create:train_portal_builtin".to_owned())]);
                    assert!(passengers(&s).is_empty());
                    assert_eq!(riders_of(3), [(0, [0, 0, 1], 7, None)]);
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_mob_let_off_across_a_portal_is_taken_along_with_its_look_and_its_seat_kept() {
        isolated_assembly(
            "glue::trains::riding::tests::a_mob_let_off_across_a_portal_is_taken_along_with_its_look_and_its_seat_kept",
            || {
                let (mut s, world) = TestServer::with_carts(&[[0.0, 64.0, 0.0]], |_| {});
                let mob = s.carts[0].entity;
                let uuid = s.carts[0].uuid;
                s.rotations.push((mob, [-30.0, 5.0]));
                with_test_world(world, || {
                    SEATS.with_borrow_mut(|v| v.push(on_seat(uuid)));
                    let to = [41.0, 64.0, 0.5];
                    dismount_rider(&mut s.level(), on_seat(uuid), 99, mob, (1, to));
                    assert_eq!(
                        s.level_teleports,
                        [(
                            mob,
                            "minecraft:the_nether".to_owned(),
                            to,
                            Some([-30.0, 5.0])
                        )]
                    );
                    assert!(s.criteria.is_empty());
                    assert_eq!(
                        SEATS.with_borrow(|v| v[0].state),
                        State::Crossing { player: false }
                    );
                    assert_eq!(riders_of(3), [(0, [0, 0, 1], uuid, None)]);
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_rider_stays_seated_until_the_carriage_has_a_place_in_the_other_level() {
        let to = (1, [41.0, 64.0, 0.5]);
        // Gone from this level, the far presence not there yet: wait, whether or not the frame
        // is still known.
        assert_eq!(fate(true, true, None), Fate::Wait);
        assert_eq!(fate(true, false, None), Fate::Wait);
        // Then it is there: they cross.
        assert_eq!(fate(true, true, Some(to)), Fate::Cross(to));
        assert_eq!(fate(true, false, Some(to)), Fate::Cross(to));
        // The carriage still here: the seat follows it.
        assert_eq!(fate(false, true, Some(to)), Fate::Follow);
        // Not here, not leaving, nowhere to go: nothing carries them.
        assert_eq!(fate(false, false, None), Fate::Off);
    }

    /// A train with one carriage shown whole in level 0, standing nowhere on a track.
    fn train_here(id: u32) -> create_engine::trains::TrainOnTrack {
        use create_engine::trains::{CarriageShape, Dimensional, Train, TrainOnTrack};
        TrainOnTrack {
            id,
            key: u128::from(id),
            train: Train {
                paces: Default::default(),
                points: Vec::new(),
                bogeys: Vec::new(),
                carriages: vec![CarriageShape {
                    first: 0,
                    two: false,
                    bogey_spacing: 3,
                }],
                spacing: Vec::new(),
                double_ended: false,
                speed: 0.0,
                nav: None,
                announce: Default::default(),
                status: Default::default(),
                at_station: None,
                manual: None,
                throttle: 1.0,
                reserved: Vec::new(),
                placed: Vec::new(),
                bound: false,
                stalled: false,
                speed_before_stall: None,
                waiting: false,
                derailed: false,
                crashed: false,
                fuel: Default::default(),
                backwards: false,
                ran_red: false,
                presence: vec![vec![Dimensional {
                    dim: 0,
                    position_anchor: None,
                    rotation_anchors: [None, None],
                    pivot: None,
                    discard_ticks: 0,
                    cutoff: 0.0,
                    range_changed: false,
                    shown: false,
                }]],
            },
            cars: Vec::new(),
            heading: [1, 0],
            schedule: None,
            runtime: create_engine::schedule::Runtime::new(),
            idle: 0,
            sent: Default::default(),
            way: Default::default(),
            fresh: true,
            name: String::new(),
            icon: 0,
            players: 0,
            probes: Default::default(),
            conductors: Vec::new(),
            block_conductors: Vec::new(),
        }
    }

    #[test]
    fn a_rider_whose_seat_is_taken_keeps_waiting_for_it() {
        isolated_assembly(
            "glue::trains::riding::tests::a_rider_whose_seat_is_taken_keeps_waiting_for_it",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                world.railway.trains.push(train_here(3));
                s.join(7);
                with_test_world(world, || {
                    SEATS.with_borrow_mut(|v| {
                        v.push(on_seat(8));
                        v.push(waiting(State::Crossing { player: true }, SEAT, 7));
                    });
                    seat_crossing(&mut s.level());
                    // Someone else sits there: the sit is refused and the rider still waits.
                    assert_eq!(
                        SEATS.with_borrow(|v| v.iter().filter(|v| v.rider == 7).count()),
                        1
                    );
                    assert_eq!(riders_of(3).len(), 2);
                    forget();
                });
            },
        );
    }

    /// `rider` came across a portal to the seat of a train in a chunk that doesn't tick yet.
    fn arrives(player: bool, test: impl FnOnce(&mut TestServer, Target)) {
        let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
        let train = one_car_train(&mut world);
        let local = [0, 0, 0];
        let at = Target {
            train,
            car: 0,
            local,
        };
        if player {
            s.fake.join(1, 101);
            s.online = vec![1];
            s.standing.push((1, [2.5, 64.0, 0.5]));
        } else {
            s.mob(VILLAGER, 1, Compound::new());
        }
        with_test_world(world, || {
            crossing(1, at, player);
            s.not_ticking.insert(anchor_chunk(at));
            test(&mut s, at);
            forget();
        });
    }

    fn state() -> Option<State> {
        SEATS.with_borrow(|v| v.first().map(|s| s.state))
    }

    #[test]
    fn a_player_who_crossed_sits_down_once_the_chunks_there_tick() {
        isolated_assembly(
            "glue::trains::riding::tests::a_player_who_crossed_sits_down_once_the_chunks_there_tick",
            || {
                arrives(true, |s, at| {
                    for _ in 0..3 {
                        tick(&mut s.level());
                        assert_eq!(state(), Some(State::Crossing { player: true }));
                    }
                    s.not_ticking.clear();
                    tick(&mut s.level());
                    assert!(
                        matches!(state(), Some(State::Seated { .. })),
                        "{:?}",
                        state()
                    );
                    assert!(!is_free(at));
                });
            },
        );
    }

    #[test]
    fn a_mob_that_crossed_goes_on_with_its_train_before_the_chunks_there_tick() {
        isolated_assembly(
            "glue::trains::riding::tests::a_mob_that_crossed_goes_on_with_its_train_before_the_chunks_there_tick",
            || {
                arrives(false, |s, at| {
                    tick(&mut s.level());
                    assert_eq!(state(), Some(State::Pending));
                    assert!(riders_of(at.train)[0].3.is_some(), "with its data");
                    assert!(s.mobs[0].gone);
                });
            },
        );
    }

    #[test]
    fn a_player_whose_train_is_gone_on_across_a_portal_stands_beside_the_track() {
        isolated_assembly(
            "glue::trains::riding::tests::a_player_whose_train_is_gone_on_across_a_portal_stands_beside_the_track",
            || {
                use crate::glue::contraptions::rejoin;
                arrives(true, |s, _| {
                    super::super::railway_loaded_for_test();
                    for (x, z) in (-12..=16).flat_map(|x| (-12..=12).map(move |z| (x, z))) {
                        s.place([x, 63, z], super::super::test_server::STONE);
                    }
                    for _ in 0..GRACE_TICKS {
                        tick(&mut s.level());
                    }
                    assert_eq!(state(), Some(State::Crossing { player: true }));
                    tick(&mut s.level());
                    assert_eq!(state(), None, "no wait for ever");
                    for _ in 0..300 {
                        tick(&mut s.level());
                        rejoin::tick(&mut s.level(), &[]);
                    }
                    let [_, y, z] = s.standing[0].1;
                    assert!(y == 64.0 && (z - 0.5).abs() > 1.8, "{:?}", s.standing);
                    let told = s.sent.iter().rfind(|(_, c, _)| c == rejoin::PLACE);
                    assert!(told.is_some_and(|(_, _, d)| d.is_empty()), "let go");
                });
            },
        );
    }

    #[test]
    fn seats_report_riders_players_and_passengers_still_loading() {
        isolated_assembly(
            "glue::trains::riding::tests::seats_report_riders_players_and_passengers_still_loading",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.join(7);
                with_test_world(world, || {
                    SEATS.with_borrow_mut(|v| {
                        v.push(on_seat(7));
                        v.push(waiting(
                            State::Seated { stand: 100 },
                            Target { car: 1, ..SEAT },
                            8,
                        ));
                        v.push(waiting(State::Pending, Target { car: 2, ..SEAT }, 9));
                        v.push(waiting(
                            State::Crossing { player: false },
                            Target { car: 3, ..SEAT },
                            10,
                        ));
                        v.push(waiting(
                            State::Seated { stand: 101 },
                            Target { train: 4, ..SEAT },
                            11,
                        ));
                    });
                    let mut seated = Vec::new();
                    let mut waiting = Vec::new();
                    for_each_seat(3, &s, |car, local, mob, waits| {
                        if mob {
                            seated.push((car, local));
                        }
                        if waits {
                            waiting.push(car);
                        }
                    });
                    assert_eq!(seated, [(1, [0, 0, 1])]);
                    assert_eq!(waiting, [2, 3]);
                    forget();
                });
            },
        );
    }

    /// A one-carriage train standing on a straight track in the test world: its id.
    pub(in crate::glue) fn one_car_train(world: &mut create_engine::world::CreateWorld) -> u32 {
        one_car_train_in(world, 0)
    }

    /// `rider` sits on the seat `at`, on `stand`.
    pub(in crate::glue::trains) fn seated(rider: u128, at: Target, stand: EntityRef) {
        let state = State::Seated { stand: stand.id() };
        SEATS.with_borrow_mut(|s| s.push(waiting(state, at, rider)));
    }

    /// `rider` was let off the seat `at` to cross a portal and waits to sit down on it.
    pub(in crate::glue) fn crossing(rider: u128, at: Target, player: bool) {
        SEATS.with_borrow_mut(|s| s.push(waiting(State::Crossing { player }, at, rider)));
    }

    /// [`one_car_train`] in level `dim`.
    fn one_car_train_in(world: &mut create_engine::world::CreateWorld, dim: usize) -> u32 {
        use create_engine::network::Place;
        use create_engine::track::TrackShape;
        use create_engine::trains::{Train, TrainOnTrack};
        for x in 0..5 {
            world.railway.set_track(
                Place {
                    dim,
                    pos: [x, 64, 0],
                },
                TrackShape::Xo,
            );
        }
        world.ensure_railway();
        let train = Train::on_bogeys(
            &world.railway.net,
            &[Place {
                dim,
                pos: [2, 64, 0],
            }],
            [1.0, 0.0, 0.0],
        )
        .unwrap();
        let id = world.railway.next_id();
        let mut on = TrainOnTrack::new(id, train);
        on.cars = vec![Vec::new()];
        world.railway.trains.push(on);
        id
    }

    /// The chunk of the carriage's entity (`positionAnchor`) of `at`.
    fn anchor_chunk(at: Target) -> [i32; 2] {
        let pos = block(anchor(0, at).expect("carriage here").0);
        [pos[0] >> 4, pos[2] >> 4]
    }

    pub(in crate::glue::trains) fn uuid_ints(u: u128) -> Tag {
        Tag::IntArray(vec![
            (u >> 96) as i32,
            (u >> 64) as i32,
            (u >> 32) as i32,
            u as i32,
        ])
    }

    #[test]
    fn a_rider_saved_by_uuid_sits_down_wherever_it_is_once_its_carriage_ticks() {
        isolated_assembly(
            "glue::trains::riding::tests::a_rider_saved_by_uuid_sits_down_wherever_it_is_once_its_carriage_ticks",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    // Saved with its chunk where the train stood as the world saved; the
                    // train was moving, so that is far from the seat now.
                    let mob = s.mob(VILLAGER, 99, Compound::new());
                    seat_for_test(id, 0, [0, 0, 0], 99, true);
                    let chunk = anchor_chunk(at);
                    // While the carriage is not in an entity-ticking chunk it has no entity:
                    // nothing sits down and the seat waits.
                    s.not_ticking.insert(chunk);
                    seat_pending(&mut s.level());
                    assert!(s.mobs[0].vehicle.is_none());
                    assert_eq!(SEATS.with_borrow(|v| v[0].state), State::Pending);
                    // Back: found by UUID, not by distance, and seated.
                    s.not_ticking.clear();
                    seat_pending(&mut s.level());
                    let stand = s.mobs[0].vehicle.expect("seated");
                    assert_eq!(s.summons[0].0, "minecraft:item_display");
                    assert_eq!(seat_of(&s, mob), Some(at));
                    assert_eq!(
                        SEATS.with_borrow(|v| v[0].state),
                        State::Seated { stand: stand.id() }
                    );
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_player_a_train_saved_waits_for_it_as_one_who_left_on_it() {
        isolated_assembly(
            "glue::trains::riding::tests::a_player_a_train_saved_waits_for_it_as_one_who_left_on_it",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                with_test_world(world, || {
                    s.fake.join(1, 101);
                    s.standing.push((1, [0.5, 70.0, 0.5]));
                    seat_for_test(id, 0, [0, 0, 0], 1, true);
                    seat_pending(&mut s.level());
                    assert!(SEATS.with_borrow(Vec::is_empty));
                    let told = crate::glue::contraptions::rejoin::PLACE;
                    assert!(
                        s.sent
                            .iter()
                            .any(|(to, c, _)| (*to, c.as_str()) == (1, told))
                    );
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_player_a_train_saved_sits_down_however_late_they_join() {
        isolated_assembly(
            "glue::trains::riding::tests::a_player_a_train_saved_sits_down_however_late_they_join",
            || {
                use crate::glue::contraptions::rejoin;
                use crate::platform::prelude::PlayersHost as _;
                for (off, sits) in [(0.5, true), (30.0, false)] {
                    let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                    let id = one_car_train(&mut world);
                    let at = Target {
                        train: id,
                        car: 0,
                        local: [0, 0, 0],
                    };
                    with_test_world(world, || {
                        seat_for_test(id, 0, [0, 0, 0], 1, true);
                        for _ in 0..GRACE_TICKS {
                            seat_pending(&mut s.level());
                        }
                        assert!(SEATS.with_borrow(Vec::is_empty));
                        let seat = frame(0, at).unwrap().seat(at.local);
                        s.fake.join(1, 101);
                        s.standing.push((1, [seat[0] + off, seat[1], seat[2]]));
                        let player = s.player(1).unwrap();
                        rejoin::logged_in(&mut s, player);
                        let told = s.sent.iter().any(|m| m.0 == 1 && m.1 == rejoin::PLACE);
                        assert_eq!(told, sits, "{off} off");
                        rejoin::world_closed();
                        forget();
                    });
                }
            },
        );
    }

    #[test]
    fn a_rider_sits_down_in_the_level_that_shows_its_seat() {
        isolated_assembly(
            "glue::trains::riding::tests::a_rider_sits_down_in_the_level_that_shows_its_seat",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train_in(&mut world, 1);
                with_test_world(world, || {
                    s.mob(VILLAGER, 99, Compound::new());
                    // Loaded with its train's first wheel in the overworld.
                    seat_for_test(id, 0, [0, 0, 0], 99, true);
                    seat_pending(&mut s.level());
                    assert!(s.mobs[0].vehicle.is_none());
                    seat_pending(&mut s.level_as(1, "minecraft:the_nether"));
                    assert!(s.mobs[0].vehicle.is_some(), "seated");
                    let seats: Vec<_> =
                        SEATS.with_borrow(|v| v.iter().map(|s| (s.dim, s.state)).collect());
                    assert!(
                        matches!(seats[..], [(1, State::Seated { .. })]),
                        "{seats:?}"
                    );
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_rider_saved_by_uuid_and_not_found_keeps_its_seat_only_for_a_grace() {
        isolated_assembly(
            "glue::trains::riding::tests::a_rider_saved_by_uuid_and_not_found_keeps_its_seat_only_for_a_grace",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    seat_for_test(id, 0, [0, 0, 0], 99, true);
                    let chunk = anchor_chunk(at);
                    // Unloaded, or loaded without ticking: kept however long, and its
                    // carriage's conductors wait (`serialisedPassengers` not empty).
                    s.unloaded.insert(chunk);
                    for _ in 0..2 * GRACE_TICKS {
                        seat_pending(&mut s.level());
                    }
                    s.unloaded.clear();
                    s.not_ticking.insert(chunk);
                    for _ in 0..2 * GRACE_TICKS {
                        seat_pending(&mut s.level());
                    }
                    assert_eq!(SEATS.with_borrow(|v| v[0].misses), 0);
                    let mut waits = false;
                    for_each_seat(id, &s, |_, _, _, w| waits |= w);
                    assert!(waits);
                    // Ticking: looked for a while, as the chunk's entities load after it.
                    s.not_ticking.clear();
                    for _ in 1..GRACE_TICKS {
                        seat_pending(&mut s.level());
                    }
                    assert_eq!(SEATS.with_borrow(Vec::len), 1, "kept for the grace");
                    seat_pending(&mut s.level());
                    assert!(SEATS.with_borrow(Vec::is_empty), "gone after it");
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_mob_whose_carriage_leaves_the_ticking_chunks_is_saved_with_it_and_spawned_again() {
        isolated_assembly(
            "glue::trains::riding::tests::a_mob_whose_carriage_leaves_the_ticking_chunks_is_saved_with_it_and_spawned_again",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    let name = Compound::from([("CustomName".into(), Tag::String("Bob".into()))]);
                    let mob = s.mob(VILLAGER, 99, name);
                    assert!(sit_entity(&mut s, 0, mob, at));
                    let chunk = anchor_chunk(at);
                    // `leftTickingChunks`: `removeAndSaveEntity` saves the mob with the
                    // carriage and takes it and its seat away.
                    s.not_ticking.insert(chunk);
                    follow(&mut s.level());
                    assert!(s.mobs.iter().all(|m| m.gone), "mob and stand-in taken away");
                    let saved = riders_of(id);
                    assert_eq!(saved.len(), 1);
                    let data = saved[0].3.clone().expect("its data kept");
                    assert_eq!(
                        data.get(&"id".into()),
                        Some(&Tag::String("minecraft:villager".into()))
                    );
                    assert_eq!(data.get(&"UUID".into()), Some(&uuid_ints(99)));
                    assert_eq!(
                        data.get(&"CustomName".into()),
                        Some(&Tag::String("Bob".into()))
                    );
                    let mut waits = false;
                    for_each_seat(id, &s, |_, _, _, w| waits |= w);
                    assert!(waits, "its conductors wait for it");
                    // Saved with the world while away, and read back.
                    forget();
                    riders_loaded(0, id, saved);
                    seat_pending(&mut s.level());
                    assert_eq!(s.summons.len(), 1, "nothing spawned while away");
                    // Back in a ticking chunk: `updatePassengerLoadout` spawns it on its seat,
                    // where the carriage is now.
                    s.not_ticking.clear();
                    seat_pending(&mut s.level());
                    let (kind, pos, nbt) = s.summons[1].clone();
                    assert_eq!(kind, "minecraft:villager");
                    // At the carriage's entity (`moveTo(positionAnchor)`), then seated.
                    assert_eq!(pos, anchor(0, at).unwrap().0);
                    assert_eq!(nbt.get(&"UUID".into()), Some(&uuid_ints(99)));
                    assert!(nbt.get(&"id".into()).is_none());
                    let again = s
                        .mobs
                        .iter()
                        .find(|m| m.uuid == 99 && !m.gone)
                        .unwrap()
                        .entity;
                    assert_eq!(seat_of(&s, again), Some(at));
                    let mut seated = Vec::new();
                    for_each_seat(id, &s, |_, _, mob, w| seated.push((mob, w)));
                    assert_eq!(seated, [(true, false)], "a conductor again");
                    forget();
                });
            },
        );
    }

    /// A teleport under a player is told to their client, which has to answer it before the server
    /// takes another move of theirs and loads the chunks around them.
    #[test]
    fn a_player_s_seat_moves_along_without_a_teleport() {
        isolated_assembly(
            "glue::trains::riding::tests::a_player_s_seat_moves_along_without_a_teleport",
            || {
                for player in [true, false] {
                    let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                    let id = one_car_train(&mut world);
                    let at = Target {
                        train: id,
                        car: 0,
                        local: [0, 0, 0],
                    };
                    with_test_world(world, || {
                        if player {
                            s.join(98);
                        }
                        let rider = s.mob(VILLAGER, 98, Compound::new());
                        assert!(sit_entity(&mut s, 0, rider, at));
                        let stand = rider.vehicle(&s).unwrap();
                        let summoned = s.mobs.iter_mut().find(|m| m.entity == stand);
                        summoned.unwrap().at = Some([0.0; 3]);
                        s.teleports.clear();
                        follow(&mut s.level());
                        assert_eq!(rider.vehicle(&s), Some(stand));
                        assert_eq!(s.teleports.contains(&stand), !player);
                        forget();
                    });
                }
            },
        );
    }

    /// `SeatMovementBehaviour.visitNewPosition` on a carriage: its seat moves into a solid block,
    /// over which its rider gets off, no longer the train's to save.
    #[test]
    fn a_carriage_s_rider_gets_off_over_the_solid_block_their_seat_moves_into() {
        const BENCH: &str = "test:bench";
        const CUBE: &str = "test:cube";
        isolated_assembly(
            "glue::trains::riding::tests::a_carriage_s_rider_gets_off_over_the_solid_block_their_seat_moves_into",
            || {
                for (seat, off, player, portal) in [
                    (BENCH, false, false, false),
                    (BENCH, false, true, false),
                    (BENCH, true, false, false),
                    (CUBE, false, false, false),
                    (BENCH, false, false, true),
                ] {
                    let states = [(BENCH, 0), (CUBE, 0)];
                    let (mut s, mut world) = TestServer::with_extra_states(&[], &states, |r| {
                        r.block_key(BENCH);
                        r.block_key(CUBE);
                        crate::api::contraptions::register_seat(r, BENCH).unwrap();
                    });
                    let id = one_car_train(&mut world);
                    let at = Target {
                        train: id,
                        car: 0,
                        local: [0, 1, 0],
                    };
                    with_test_world(world, || {
                        let key = super::super::cargo_key(id, 0);
                        let car = vec![(at.local, super::super::car_id(s.state(seat)))];
                        with_world(|w| w.railway.trains[0].cars = vec![car]);
                        if off {
                            let bench = Some(create_engine::filter::Filter::item(BENCH));
                            super::super::cargo::set_disabled(0, key, vec![bench]);
                        }
                        if player {
                            s.join(98);
                        }
                        let rider = s.mob(VILLAGER, 98, Compound::new());
                        let mob = s.mobs.iter_mut().find(|m| m.entity == rider);
                        mob.unwrap().at = Some([0.0; 3]);
                        assert!(sit_entity(&mut s, 0, rider, at));
                        let solid = s.state(CUBE);
                        s.solid.insert(solid);
                        let middle = frame(0, at).unwrap().to_world([0.5, 1.5, 0.5]);
                        let cell = middle.map(|v| v.floor() as i32);
                        s.place(cell, CUBE);
                        s.place([cell[0] + 1, cell[1], cell[2]], CUBE);
                        // The player's seat goes on before the level ticks with them on it.
                        if !player {
                            follow(&mut s.level());
                        }
                        let stand = rider.vehicle(&s).expect("sat down in it");
                        with_world(|w| {
                            if portal {
                                w.railway.trains[0].train.presence[0][0].cutoff = 0.3;
                            }
                            for p in &mut w.railway.trains[0].train.points {
                                p.position += 1.0;
                            }
                        });
                        let ahead = frame(0, at).unwrap().to_world([0.5, 1.5, 0.5]);
                        assert!((ahead[0] - middle[0] - 1.0).abs() < 1e-6);
                        assert_eq!(ahead[0].floor() as i32, cell[0] + 1);
                        follow(&mut s.level());
                        // Turned off, no seat of Create's kind or partly through a portal: they ride on.
                        let rides = off || portal || seat == CUBE;
                        assert_eq!(rider.vehicle(&s), rides.then_some(stand), "{seat} {off}");
                        assert_eq!(SEATS.with_borrow(Vec::len), usize::from(rides));
                        if !rides {
                            let over = cell.map(|v| f64::from(v) + 0.5);
                            let to = [over[0] + 1.0, over[1] + 1.0, over[2]];
                            assert_eq!(rider.position(&s), Some(to));
                        }
                        forget();
                        moving_seats::forget();
                        super::super::cargo::forget();
                    });
                }
            },
        );
    }

    #[test]
    fn a_train_with_a_player_on_it_waits_for_the_chunks_ahead() {
        isolated_assembly(
            "glue::trains::riding::tests::a_train_with_a_player_on_it_waits_for_the_chunks_ahead",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    let rider = s.mob(VILLAGER, 98, Compound::new());
                    assert!(sit_entity(&mut s, 0, rider, at));
                    let here = anchor(0, at).unwrap().0;
                    let step = |s: &mut TestServer| {
                        let behind = [here[0] - 1.0, here[1], here[2]];
                        ALIGNED.with_borrow_mut(|a| a.insert((id, 0, 0), behind));
                        waiting_for_chunks(s)
                    };
                    let ahead = block([here[0] + 16.0, here[1], here[2]]);
                    s.not_ticking.insert([ahead[0] >> 4, ahead[2] >> 4]);
                    assert!(step(&mut s).is_empty(), "a mob waits for none");
                    s.join(98);
                    s.standing.push((98, here));
                    assert!(step(&mut s).contains(&id));
                    assert!(waiting_for_chunks(&mut s).contains(&id), "and still");
                    s.not_ticking.clear();
                    assert!(waiting_for_chunks(&mut s).is_empty(), "they tick");
                    s.parked = true;
                    assert!(step(&mut s).is_empty(), "loaded, in a level not in place");
                    forget();
                });
            },
        );
    }

    #[test]
    fn who_waits_across_a_portal_is_spared_while_their_carriage_is_there() {
        isolated_assembly(
            "glue::trains::riding::tests::who_waits_across_a_portal_is_spared_while_their_carriage_is_there",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    let rider = s.mob(VILLAGER, 98, Compound::new());
                    let crossing = State::Crossing { player: false };
                    SEATS.with_borrow_mut(|v| v.push(waiting(crossing, at, 98)));
                    assert!(crosses(&s.level(), id, rider));
                    with_world(|w| w.railway.trains[0].train.presence[0].clear());
                    assert!(!crosses(&s.level(), id, rider));
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_player_whose_carriage_leaves_the_ticking_chunks_just_gets_off() {
        isolated_assembly(
            "glue::trains::riding::tests::a_player_whose_carriage_leaves_the_ticking_chunks_just_gets_off",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    // The rider stands for player 98 (online): `dismountPlayer` without
                    // capture.
                    s.join(98);
                    let rider = s.mob(VILLAGER, 98, Compound::new());
                    assert!(sit_entity(&mut s, 0, rider, at));
                    s.not_ticking.insert(anchor_chunk(at));
                    follow(&mut s.level());
                    assert!(
                        !s.mobs[0].gone && s.mobs[0].vehicle.is_none(),
                        "got off, kept"
                    );
                    assert!(s.mobs[1].gone, "its stand-in went");
                    assert!(
                        SEATS.with_borrow(Vec::is_empty),
                        "no seat kept for a player"
                    );
                    forget();
                });
            },
        );
    }

    #[test]
    fn the_seat_table_saves_what_sits_or_crosses_and_forgets_a_train_gone() {
        isolated_assembly(
            "glue::trains::riding::tests::the_seat_table_saves_what_sits_or_crosses_and_forgets_a_train_gone",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                let other = Target {
                    train: 4,
                    car: 1,
                    local: [0, 0, 2],
                };
                let third = Target {
                    local: [1, 0, 0],
                    ..SEAT
                };
                with_test_world(world, || {
                    SEATS.with_borrow_mut(|v| {
                        v.push(on_seat(7));
                        v.push(waiting(State::Crossing { player: true }, third, 8));
                        v.push(waiting(State::Pending, other, 9));
                        v.push(waiting(State::Pending, SEAT, 10));
                    });
                    // A rider waiting for its carriage is saved again
                    // (`Carriage.write` puts `serialisedPassengers` back).
                    assert_eq!(
                        riders_of(3),
                        [
                            (0, [0, 0, 1], 7, None),
                            (0, [1, 0, 0], 8, None),
                            (0, [0, 0, 1], 10, None)
                        ]
                    );
                    assert_eq!(riders_of(4), [(1, [0, 0, 2], 9, None)]);
                    assert!(passengers(&s).is_empty(), "a mob's seat");
                    s.join(7);
                    assert_eq!(passengers(&s), std::collections::HashMap::from([(3, 1)]));
                    landed(&mut s.level(), 3, |_, _| None);
                    // Only the one waiting stays, for `seat_pending` to forget.
                    assert_eq!(riders_of(3), [(0, [0, 0, 1], 10, None)]);
                    assert!(passengers(&s).is_empty());
                    assert_eq!(SEATS.with_borrow(Vec::len), 2);
                    forget();
                    assert!(SEATS.with_borrow(Vec::is_empty));
                });
            },
        );
    }

    #[test]
    fn who_sits_on_a_train_taken_apart_sits_on_the_seat_block_it_left() {
        use crate::api::contraptions as api;
        use crate::glue::contraptions::seats;
        use crate::platform::prelude::PlayersHost as _;

        isolated_assembly(
            "glue::trains::riding::tests::who_sits_on_a_train_taken_apart_sits_on_the_seat_block_it_left",
            || {
                const BENCH: &str = "example:bench";
                let (mut s, mut world) = TestServer::with_extra_states(&[], &[(BENCH, 0)], |r| {
                    r.block_key(BENCH);
                    api::register_seat(r, BENCH).unwrap();
                });
                let id = one_car_train(&mut world);
                let at = |z| Target {
                    train: id,
                    car: 0,
                    local: [0, 1, z],
                };
                s.fake.join(7, 107);
                s.standing.push((7, [2.5, 65.0, 0.5]));
                s.place([2, 65, 0], BENCH);
                with_test_world(world, || {
                    let player = s.player(7).unwrap().entity();
                    let mob = s.mob(VILLAGER, 99, Compound::new());
                    assert!(sit_entity(&mut s, 0, player, at(0)));
                    assert!(sit_entity(&mut s, 0, mob, at(1)));
                    landed(&mut s.level(), id, |_, [_, y, z]| Some([2, 64 + y, z]));
                    assert!(riders_of(id).is_empty());
                    assert!(seats::occupied(0, [2, 65, 0]));
                    assert_eq!(s.spawned, [seats::ENTITY_TYPE]);
                    assert!(player.vehicle(&s).is_some());
                    assert_eq!(mob.vehicle(&s), None, "no block for its seat");
                });
            },
        );
    }

    #[test]
    fn a_player_sent_to_a_mob_s_seat_puts_it_off_and_a_mob_does_not() {
        use crate::api::contraptions as api;
        use crate::platform::prelude::PlayersHost as _;

        isolated_assembly(
            "glue::trains::riding::tests::a_player_sent_to_a_mob_s_seat_puts_it_off_and_a_mob_does_not",
            || {
                const BENCH: &str = "example:bench";
                let (mut s, mut world) = TestServer::with_extra_states(&[], &[(BENCH, 0)], |r| {
                    r.block_key(BENCH);
                    api::register_seat(r, BENCH).unwrap();
                });
                let at = Target {
                    train: one_car_train(&mut world),
                    car: 0,
                    local: [0, 1, 0],
                };
                s.fake.join(7, 107);
                s.fake.join(8, 108);
                s.standing.push((7, [2.5, 65.0, 0.5]));
                s.standing.push((8, [2.5, 65.0, 0.5]));
                with_test_world(world, || {
                    let [a, b] = [7, 8].map(|p| s.player(p).unwrap().entity());
                    let mob = s.mob(VILLAGER, 99, Compound::new());
                    let other = s.mob(VILLAGER, 98, Compound::new());
                    assert!(board(&mut s, 0, mob, at));
                    assert!(!board(&mut s, 0, other, at), "the seat is taken");
                    assert!(board(&mut s, 0, a, at));
                    assert_eq!(mob.vehicle(&s), None);
                    assert!(!board(&mut s, 0, b, at), "a player keeps theirs");
                    let riders: Vec<u128> =
                        SEATS.with_borrow(|v| v.iter().map(|s| s.rider).collect());
                    assert_eq!(riders, [7]);
                });
            },
        );
    }

    #[test]
    fn a_click_on_a_train_s_seat_puts_a_mob_off_and_seats_the_one_on_the_player_s_lead() {
        use crate::api::contraptions as api;
        use crate::platform::prelude::PlayersHost as _;

        isolated_assembly(
            "glue::trains::riding::tests::a_click_on_a_train_s_seat_puts_a_mob_off_and_seats_the_one_on_the_player_s_lead",
            || {
                const BENCH: &str = "example:bench";
                let (mut s, mut world) = TestServer::with_extra_states(&[], &[(BENCH, 0)], |r| {
                    r.block_key(BENCH);
                    api::register_seat(r, BENCH).unwrap();
                });
                let at = Target {
                    train: one_car_train(&mut world),
                    car: 0,
                    local: [0, 1, 0],
                };
                s.fake.join(7, 107);
                s.fake.join(8, 108);
                s.standing.push((7, [2.5, 65.0, 0.5]));
                s.standing.push((8, [2.5, 65.0, 0.5]));
                with_test_world(world, || {
                    let [a, b] = [7, 8].map(|p| s.player(p).unwrap());
                    let [sat, led] = [99, 98].map(|u| s.mob(VILLAGER, u, Compound::new()));
                    s.place_mob(led, [3.5, 65.0, 0.5]);
                    s.in_reach.push(led);
                    s.leads.insert(led, a.entity());
                    assert!(board(&mut s, 0, sat, at));
                    let riders = || SEATS.with_borrow(|v| v.iter().map(|s| s.rider).collect());
                    let riders: &dyn Fn() -> Vec<u128> = &riders;
                    assert!(click(&mut s.level(), a, at));
                    assert_eq!(sat.vehicle(&s), None);
                    assert_eq!(riders(), [98], "the mob on the lead, not who holds it");
                    assert!(click(&mut s.level(), b, at));
                    assert_eq!(led.vehicle(&s), None);
                    assert_eq!(riders(), [8]);
                    assert!(!click(&mut s.level(), b, at), "who rides sits already");
                    s.leads.clear();
                    assert!(!click(&mut s.level(), a, at), "a player keeps theirs");
                    assert_eq!(riders(), [8]);
                });
            },
        );
    }

    #[test]
    fn the_seats_of_a_train_whose_track_is_gone_stay_where_they_are() {
        isolated_assembly(
            "glue::trains::riding::tests::the_seats_of_a_train_whose_track_is_gone_stay_where_they_are",
            || {
                let (_, mut world) = TestServer::with_carts(&[], |_| {});
                let at = Target {
                    train: one_car_train(&mut world),
                    car: 0,
                    local: [0, 1, 0],
                };
                with_test_world(world, || {
                    let seat = || frame(0, at).map(|f| f.seat(at.local));
                    let before = seat();
                    assert!(before.is_some());
                    with_world(|w| {
                        for x in 0..5 {
                            w.railway.remove(create_engine::network::Place {
                                dim: 0,
                                pos: [x, 64, 0],
                            });
                        }
                        w.ensure_railway();
                    });
                    assert_eq!(seat(), before);
                });
            },
        );
    }

    #[test]
    fn a_seat_s_stand_in_is_never_saved_with_its_chunk_so_the_train_keeps_the_only_copy() {
        isolated_assembly(
            "glue::trains::riding::tests::a_seat_s_stand_in_is_never_saved_with_its_chunk_so_the_train_keeps_the_only_copy",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    assert!(!any_seated_mob(&s));
                    let mob = s.mob(VILLAGER, 99, Compound::new());
                    assert!(sit_entity(&mut s, 0, mob, at));
                    let stand = s.mobs.iter().find(|m| m.uuid != 99).unwrap();
                    // `CarriageContraptionEntity.shouldBeSaved`: false, so its rider is not
                    // saved with the chunk either.
                    assert!(
                        !stand.persistent,
                        "the stand-in is not saved with its chunk"
                    );
                    assert!(s.mobs[0].persistent, "the mob itself is left as it was");
                    // The train is written at every save while a mob sits.
                    assert!(any_seated_mob(&s));
                    let saved = riders_to_save(&mut s, id, true);
                    assert_eq!(saved.len(), 1);
                    assert!(saved[0].3.is_some(), "the train's save has the mob");
                    // Its data unreadable now: the train keeps what its seat kept, not its UUID
                    // alone.
                    s.unreadable = true;
                    let saved = riders_to_save(&mut s, id, true);
                    let data = saved[0].3.clone().expect("the data kept at sitting down");
                    assert_eq!(data.get(&"UUID".into()), Some(&uuid_ints(99)));
                    s.unreadable = false;
                    // A seated mob's kept data is not a waiting passenger's.
                    assert_eq!(riders_of(id)[0].3, None);
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_chunk_that_stops_ticking_entities_has_its_seated_mob_put_away_at_once() {
        isolated_assembly(
            "glue::trains::riding::tests::a_chunk_that_stops_ticking_entities_has_its_seated_mob_put_away_at_once",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    let name = Compound::from([("CustomName".into(), Tag::String("Bob".into()))]);
                    let mob = s.mob(VILLAGER, 99, name);
                    assert!(sit_entity(&mut s, 0, mob, at));
                    let chunk = anchor_chunk(at);
                    // Another column leaving: nothing.
                    chunk_left_ticking(&mut s.level(), [chunk[0] + 3, chunk[1]]);
                    assert!(s.mobs.iter().all(|m| !m.gone));
                    // Told as its ticket level leaves entity ticking, before the game unloads
                    // its entities and before the level's next tick.
                    s.not_ticking.insert(chunk);
                    chunk_left_ticking(&mut s.level(), chunk);
                    assert!(s.mobs.iter().all(|m| m.gone), "mob and stand-in taken away");
                    let saved = riders_of(id);
                    let data = saved[0].3.clone().expect("its data kept");
                    assert_eq!(data.get(&"UUID".into()), Some(&uuid_ints(99)));
                    assert_eq!(
                        data.get(&"CustomName".into()),
                        Some(&Tag::String("Bob".into()))
                    );
                    s.not_ticking.clear();
                    seat_pending(&mut s.level());
                    let again = s.mobs.iter().find(|m| m.uuid == 99 && !m.gone).unwrap();
                    assert_eq!(seat_of(&s, again.entity), Some(at), "seated again");
                    forget();
                });
            },
        );
    }

    /// A mob the railway's file doesn't have yet is in it before the game writes the chunk it
    /// came from without it.
    #[test]
    fn a_mob_that_boarded_is_in_the_file_before_a_chunk_goes() {
        isolated_assembly(
            "glue::trains::riding::tests::a_mob_that_boarded_is_in_the_file_before_a_chunk_goes",
            || {
                use super::super::railway_data;
                let (mut s, mut world) = TestServer::with_carts(&[], railway_data::register);
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    railway_data::mark_loaded();
                    let mob = s.mob(VILLAGER, 99, Compound::new());
                    assert!(sit_entity(&mut s, 0, mob, at));
                    let chunk = anchor_chunk(at);
                    chunk_left_ticking(&mut s.level(), [chunk[0] + 3, chunk[1]]);
                    // Once: it is in it now.
                    super::super::railway_data::take_unsaved();
                    assert!(!BOARDED.get());
                    // The game dies.
                    forget();
                    railway_data::forget();
                    with_world(|w| w.railway = Default::default());
                    assert!(railway_data::open(&mut s.level()));
                    let id = with_world(|w| w.railway.trains[0].id).unwrap();
                    let riders = riders_of(id);
                    assert_eq!((riders.len(), riders[0].2), (1, 99));
                    assert!(riders[0].3.is_some(), "with its data");
                    // Back on its seat, it is in the file already.
                    seat_pending(&mut s.level());
                    assert!(!BOARDED.get());
                    forget();
                });
            },
        );
    }

    /// A chunk last written before a mob on it went with a train still has it: the train's is the
    /// one there is.
    #[test]
    fn a_mob_a_train_has_does_not_come_in_with_its_old_chunk_too() {
        isolated_assembly(
            "glue::trains::riding::tests::a_mob_a_train_has_does_not_come_in_with_its_old_chunk_too",
            || {
                let (mut s, mut world) = TestServer::with_create(&[], &[]);
                let id = one_car_train(&mut world);
                with_test_world(world, || {
                    let data = Compound::from([("id".into(), Tag::String(VILLAGER.into()))]);
                    let rider = |uuid, data| (0, [0, 0, 0], uuid, data);
                    riders_loaded(0, id, vec![rider(99, Some(data)), rider(98, None)]);
                    let mut comes = |uuid, from_disk| {
                        let mob = s.mob(VILLAGER, uuid, Compound::new());
                        let mut canceled = false;
                        let (level, at) = ("minecraft:overworld", [0.5, 65.0, 0.5]);
                        crate::platform::dispatch_entity_join_level(
                            &mut s,
                            level,
                            VILLAGER,
                            at,
                            from_disk,
                            mob,
                            &mut canceled,
                        );
                        !canceled
                    };
                    assert!(!comes(99, true));
                    assert!(comes(99, false), "spawned from the train's data");
                    assert!(comes(98, true), "the train has only its UUID");
                    assert!(comes(97, true), "another");
                    forget();
                });
            },
        );
    }

    /// The game refuses to spawn it, or someone else sits there: it waits on, and sits once it can.
    #[test]
    fn a_mob_that_can_t_sit_down_yet_is_not_lost() {
        isolated_assembly(
            "glue::trains::riding::tests::a_mob_that_can_t_sit_down_yet_is_not_lost",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    let data = Compound::from([
                        ("id".into(), Tag::String(VILLAGER.into())),
                        ("UUID".into(), uuid_ints(99)),
                    ]);
                    riders_loaded(0, id, vec![(0, [0; 3], 99, Some(data.clone()))]);
                    let waits = [(0, [0; 3], 99, Some(data))];

                    s.refuses_summons = true;
                    seat_pending(&mut s.level());
                    assert_eq!(riders_of(id), waits);
                    s.refuses_summons = false;
                    // Asked for again a little later, not every tick.
                    for _ in 0..GRACE_TICKS {
                        seat_pending(&mut s.level());
                        assert_eq!(s.mobs_of(99), 0);
                    }

                    let other = s.mob(VILLAGER, 7, Compound::new());
                    assert!(sit_entity(&mut s, 0, other, at));
                    seat_pending(&mut s.level());
                    assert_eq!(riders_of(id)[..1], waits);
                    assert_eq!(s.mobs_of(99), 0, "not on the track");

                    train_seat_freed(&mut s, at);
                    for _ in 0..2 {
                        seat_pending(&mut s.level());
                        let mob = s.mobs.iter().find(|m| m.uuid == 99).unwrap().entity;
                        assert_eq!(seat_of(&s, mob), Some(at));
                        assert_eq!((s.mobs_of(99), riders_of(id).len()), (1, 1));
                    }
                    forget();
                });
            },
        );
    }

    /// Who sits on `at` gets off.
    fn train_seat_freed(s: &mut TestServer, at: Target) {
        let seats = SEATS.with_borrow(Clone::clone);
        let Some(State::Seated { stand }) = seats.iter().find_map(|v| {
            (v.at == at && matches!(v.state, State::Seated { .. })).then_some(v.state)
        }) else {
            panic!("no one sits");
        };
        let stand = s.level().host.entity(stand).unwrap();
        stand.eject_passengers(&mut *s.level().host);
        follow(&mut s.level());
    }

    #[test]
    fn a_stand_in_gone_with_its_chunk_first_has_its_mob_spawned_again_from_its_seat() {
        isolated_assembly(
            "glue::trains::riding::tests::a_stand_in_gone_with_its_chunk_first_has_its_mob_spawned_again_from_its_seat",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    let name = Compound::from([("CustomName".into(), Tag::String("Bob".into()))]);
                    let mob = s.mob(VILLAGER, 99, name);
                    assert!(sit_entity(&mut s, 0, mob, at));
                    // The chunk unloaded its entities with nobody told first: both went, unsaved.
                    let chunk = anchor_chunk(at);
                    s.not_ticking.insert(chunk);
                    for m in &mut s.mobs {
                        m.gone = true;
                    }
                    follow(&mut s.level());
                    let mut waits = Vec::new();
                    for_each_seat(id, &s, |_, _, _, w| waits.push(w));
                    assert_eq!(waits, [true], "its conductor waits for it");
                    let data = riders_of(id)[0].3.clone().expect("the data it kept");
                    assert_eq!(data.get(&"UUID".into()), Some(&uuid_ints(99)));
                    s.not_ticking.clear();
                    let before = s.summons.len();
                    seat_pending(&mut s.level());
                    let (kind, _, nbt) = s.summons[before].clone();
                    assert_eq!(kind, "minecraft:villager");
                    assert_eq!(
                        nbt.get(&"CustomName".into()),
                        Some(&Tag::String("Bob".into()))
                    );
                    let again = s.mobs.iter().find(|m| m.uuid == 99 && !m.gone).unwrap();
                    assert_eq!(seat_of(&s, again.entity), Some(at));
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_stand_in_gone_while_its_mob_stays_in_the_level_lets_the_mob_off() {
        isolated_assembly(
            "glue::trains::riding::tests::a_stand_in_gone_while_its_mob_stays_in_the_level_lets_the_mob_off",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    let mob = s.mob(VILLAGER, 99, Compound::new());
                    assert!(sit_entity(&mut s, 0, mob, at));
                    // Only the stand-in went (killed): the mob is still there, so nothing is
                    // spawned again and its seat goes.
                    let stand = s.mobs.iter_mut().find(|m| m.uuid != 99).unwrap();
                    stand.gone = true;
                    s.mobs[0].vehicle = None;
                    let before = s.summons.len();
                    follow(&mut s.level());
                    assert!(riders_of(id).is_empty(), "the seat went");
                    s.not_ticking.clear();
                    seat_pending(&mut s.level());
                    assert_eq!(s.summons.len(), before, "no second villager");
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_seat_whose_rider_crosses_a_portal_goes_a_tick_after_them() {
        isolated_assembly(
            "glue::trains::riding::tests::a_seat_whose_rider_crosses_a_portal_goes_a_tick_after_them",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let at = Target {
                    train: one_car_train(&mut world),
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    let mob = s.mob(VILLAGER, 99, Compound::new());
                    assert!(sit_entity(&mut s, 0, mob, at));
                    let (stand, _) = seated_at(at).unwrap();
                    let seat = seat_on(stand).unwrap();
                    dismount_rider(&mut s.level(), seat, stand, mob, (1, [41.0, 64.0, 0.5]));
                    assert_eq!(s.level_teleports.len(), 1);
                    assert!(
                        s.level().host.entity(stand).is_some(),
                        "not in the tick of the journey"
                    );
                    tick(&mut s.level());
                    assert!(s.level().host.entity(stand).is_none());
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_mob_crossing_a_portal_is_not_kept_by_its_seat_too() {
        isolated_assembly(
            "glue::trains::riding::tests::a_mob_crossing_a_portal_is_not_kept_by_its_seat_too",
            || {
                let (mut s, world) = TestServer::with_carts(&[[0.0, 64.0, 0.0]], |_| {});
                let mob = s.carts[0].entity;
                let uuid = s.carts[0].uuid;
                with_test_world(world, || {
                    // Seated with its data kept, as `sit_entity` keeps it.
                    let kept = Compound::from([("CustomName".into(), Tag::String("Bob".into()))]);
                    let seated = Seat {
                        data: Some(kept),
                        ..on_seat(uuid)
                    };
                    SEATS.with_borrow_mut(|v| v.push(seated.clone()));
                    super::super::railway_data::take_unsaved();
                    dismount_rider(&mut s.level(), seated, 99, mob, (1, [41.0, 64.0, 0.5]));
                    // It is saved with its chunk in the other level, so not with the train.
                    assert_eq!(
                        riders_to_save(&mut s, 3, true),
                        [(0, [0, 0, 1], uuid, None)]
                    );
                    assert!(super::super::railway_data::take_unsaved());
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_mob_whose_carriage_leaves_a_level_that_does_not_tick_goes_along() {
        isolated_assembly(
            "glue::trains::riding::tests::a_mob_whose_carriage_leaves_a_level_that_does_not_tick_goes_along",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    let name = Compound::from([("CustomName".into(), Tag::String("Bob".into()))]);
                    let mob = s.mob(VILLAGER, 99, name);
                    assert!(sit_entity(&mut s, 0, mob, at));
                    let state = || SEATS.with_borrow(|v| v[0].state);
                    s.parked = true;
                    idle_tick(&s.level());
                    assert!(matches!(state(), State::Seated { .. }), "still here");
                    with_world(|w| w.railway.trains[0].train.presence[0][0].dim = 1);
                    idle_tick(&s.level());
                    assert_eq!(state(), State::Pending, "for the carriage to show its seat");
                    let saved = riders_of(id);
                    assert!(saved.len() == 1 && saved[0].3.is_some(), "with its data");
                    assert!(s.mobs.iter().all(|m| !m.gone));
                    s.parked = false;
                    tick(&mut s.level());
                    assert!(s.mobs.iter().all(|m| m.gone), "the one left here goes");
                    assert_eq!(riders_of(id).len(), 1);
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_mob_whose_carriage_enters_a_level_that_does_not_tick_goes_along() {
        isolated_assembly(
            "glue::trains::riding::tests::a_mob_whose_carriage_enters_a_level_that_does_not_tick_goes_along",
            || {
                for ticks in [false, true] {
                    let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                    let id = one_car_train(&mut world);
                    let at = Target {
                        train: id,
                        car: 0,
                        local: [0, 0, 0],
                    };
                    with_test_world(world, || {
                        crate::glue::world::begin_tick();
                        crate::glue::world::begin_tick();
                        if ticks {
                            crate::glue::world::note_ticked(1);
                        }
                        let mob = s.mob(VILLAGER, 99, Compound::new());
                        assert!(sit_entity(&mut s, 0, mob, at));
                        with_world(|w| w.railway.trains[0].train.presence[0][0].dim = 1);
                        follow(&mut s.level());
                        assert_eq!(s.level_teleports.len(), usize::from(ticks));
                        assert_eq!(s.mobs[0].gone, !ticks);
                        let state = SEATS.with_borrow(|v| v[0].state);
                        assert_eq!(state == State::Pending, !ticks);
                        assert_eq!(riders_of(id)[0].3.is_some(), !ticks);
                        forget();
                    });
                }
            },
        );
    }

    #[test]
    fn a_seat_whose_mob_died_or_got_off_since_the_last_tick_is_not_saved() {
        isolated_assembly(
            "glue::trains::riding::tests::a_seat_whose_mob_died_or_got_off_since_the_last_tick_is_not_saved",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    let mob = s.mob(VILLAGER, 99, Compound::new());
                    assert!(sit_entity(&mut s, 0, mob, at));
                    assert_eq!(riders_to_save(&mut s, id, true).len(), 1);
                    // It died: its stand-in still stands, carrying no one, until the next tick.
                    s.mobs[0].gone = true;
                    assert!(
                        riders_to_save(&mut s, id, true).is_empty(),
                        "not saved again"
                    );
                    super::super::railway_data::take_unsaved();
                    follow(&mut s.level());
                    assert!(riders_of(id).is_empty(), "the seat went");
                    assert!(
                        super::super::railway_data::take_unsaved(),
                        "the train is written without it"
                    );
                    forget();
                });
            },
        );
    }

    /// Written as a train changes, in the tick, a seated mob is as its seat kept it; a save
    /// writes it as it is now and its seat keeps that, so the file never goes back.
    #[test]
    fn a_seated_mob_is_written_fresh_at_a_save_and_as_kept_in_between() {
        isolated_assembly(
            "glue::trains::riding::tests::a_seated_mob_is_written_fresh_at_a_save_and_as_kept_in_between",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                let named =
                    |name: &str| Compound::from([("CustomName".into(), Tag::String(name.into()))]);
                let name = |s: &mut TestServer, fresh| {
                    let saved = riders_to_save(s, id, fresh);
                    let data = saved[0].3.clone().expect("with its data");
                    data.get(&"CustomName".into()).cloned()
                };
                with_test_world(world, || {
                    let mob = s.mob(VILLAGER, 99, named("Nina"));
                    assert!(sit_entity(&mut s, 0, mob, at));
                    s.mobs[0].nbt = named("Nina the conductor");
                    let was = Some(Tag::String("Nina".into()));
                    let now = Some(Tag::String("Nina the conductor".into()));
                    assert_eq!(name(&mut s, false), was);
                    assert_eq!(name(&mut s, true), now);
                    assert_eq!(name(&mut s, false), now, "kept with its seat");
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_seat_whose_stand_in_went_is_saved_from_its_data_only_while_its_mob_is_gone_too() {
        isolated_assembly(
            "glue::trains::riding::tests::a_seat_whose_stand_in_went_is_saved_from_its_data_only_while_its_mob_is_gone_too",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    let name = Compound::from([("CustomName".into(), Tag::String("Bob".into()))]);
                    let mob = s.mob(VILLAGER, 99, name);
                    assert!(sit_entity(&mut s, 0, mob, at));
                    // Only the stand-in went: the mob got off and stands in the level.
                    let stand = s.mobs.iter().position(|m| m.uuid != 99).unwrap();
                    s.mobs[stand].gone = true;
                    s.mobs[0].vehicle = None;
                    assert!(riders_to_save(&mut s, id, true).is_empty(), "it got off");
                    // Both went with their chunk before it was put away: the kept data stands
                    // for it.
                    s.mobs[0].gone = true;
                    let saved = riders_to_save(&mut s, id, true);
                    let data = saved[0].3.clone().expect("its kept data");
                    assert_eq!(
                        data.get(&"CustomName".into()),
                        Some(&Tag::String("Bob".into()))
                    );
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_mob_seated_in_a_level_parked_at_the_save_is_saved_as_its_level_last_left_it() {
        isolated_assembly(
            "glue::trains::riding::tests::a_mob_seated_in_a_level_parked_at_the_save_is_saved_as_its_level_last_left_it",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train_in(&mut world, 1);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                let named =
                    |name: &str| Compound::from([("CustomName".into(), Tag::String(name.into()))]);
                with_test_world(world, || {
                    let mob = s.mob(VILLAGER, 99, named("Nina"));
                    assert!(sit_entity(&mut s, 1, mob, at));
                    // A tick of the Nether between the overworld's reads (`SNAPSHOT_TICKS`).
                    s.mobs[0].nbt = named("Nina the conductor");
                    s.game_time = 1;
                    follow(&mut s.level_as(1, "minecraft:the_nether"));
                    assert_eq!(seat_of(&s, mob), Some(at), "still seated");
                    // The world saves with the overworld in place and the Nether parked.
                    s.parked = true;
                    let saved = riders_to_save(&mut s, id, true);
                    assert_eq!(saved.len(), 1, "the seat is saved");
                    let data = saved[0].3.clone().expect("with its mob");
                    assert_eq!(data.get(&"UUID".into()), Some(&uuid_ints(99)));
                    assert_eq!(
                        data.get(&"CustomName".into()),
                        Some(&Tag::String("Nina the conductor".into())),
                        "as its level's last tick left it"
                    );
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_stand_in_that_would_be_saved_with_its_chunk_seats_no_one() {
        isolated_assembly(
            "glue::trains::riding::tests::a_stand_in_that_would_be_saved_with_its_chunk_seats_no_one",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 0, 0],
                };
                with_test_world(world, || {
                    s.refuse_persistent = true;
                    let mob = s.mob(VILLAGER, 99, Compound::new());
                    assert!(!sit_entity(&mut s, 0, mob, at));
                    assert!(
                        s.mobs[0].vehicle.is_none() && !s.mobs[0].gone,
                        "left standing"
                    );
                    assert!(
                        s.mobs.iter().filter(|m| m.uuid != 99).all(|m| m.gone),
                        "the stand-in went"
                    );
                    assert!(riders_of(id).is_empty());
                    forget();
                });
            },
        );
    }
}
