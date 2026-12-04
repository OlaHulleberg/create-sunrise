//! Sitting on a carriage's seats (`AbstractContraptionEntity.addSittingPassenger`): a click on
//! a seat block of a carriage seats the player there, and the seat carries them with the
//! train. Create seats them on the carriage entity itself; here, as the world's seats do
//! (`contraptions::seats`), on an empty item display (no model, no hitbox, no gravity) tagged
//! `create.carriage_seat` that the server moves to the seat every tick, gliding between. Getting
//! off puts the rider where Create does (`ContraptionDismountLocation`); a stand-in with no
//! rider, or whose train went, goes. Stand-ins are not saved as Create's: one that comes back
//! with its chunk or a player's file is discarded (`sweep`), its rider let off.
//!
//! A rider, player or mob, whose seat a portal's cutoff takes out of the level they ride in, or
//! whose carriage has left it, is let off and taken to where the carriage is in the other level
//! (`Carriage.DimensionalCarriageEntity.updatePassengerLoadout` and `dismountPlayer`), and sits
//! down again on the same seat once they are there and the carriage shows it. Create saves a mob
//! as the seat's passenger data and spawns it again; here the game moves the mob itself
//! (`EntityRef::teleport_to_level`), which recreates it under a new handle that is found by its
//! UUID.

use super::super::server::ServerLevel;
use super::super::world::{level_id, with_world};
use crate::glue::owned::LevelLists as _;
use crate::platform::{Compound, EntityRef, EntityUuid, ServerHost, Tag};
use create_engine::train_controls::{Frame, Target};
use create_engine::trains::block_coord;
use std::cell::RefCell;

/// The tag on the stand-ins.
pub const TAG: &str = "create.carriage_seat";

/// The tag the block, item and text displays of an older version carried, which drew carriages and
/// carts before their renderers did.
const DISPLAYS: &str = "create.carriage";

/// Ticks between sweeps for displays and seat stand-ins that came back with their chunks.
const SWEEP_TICKS: i64 = 40;

thread_local! {
    /// This opening of the world's number (`session_tag`), 0 before the first stand-in.
    static SESSION: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The tag every stand-in made since the world opened carries.
pub(crate) fn session_tag() -> String {
    let n = SESSION.get();
    let n = if n == 0 {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.subsec_nanos() | 1);
        SESSION.set(t);
        t
    } else {
        n
    };
    format!("create.s{n:x}")
}

/// What a seat's rider is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Sitting on the stand-in `stand`.
    Seated { stand: u32 },
    /// Saved with a train that came back (`Contraption.seatMapping`): sits down again once found
    /// near the seat (a player when they join).
    Pending,
    /// Let off to cross into the other level, waiting to sit down again there
    /// (`Carriage.serialisedPassengers`). `player` tells a player, who is found among the
    /// online ones, from a mob, who is found in the level by UUID.
    Crossing { player: bool },
}

/// A seat that has a rider: its level, the carriage's block it is, the rider's UUID (saved with
/// the train) and what the rider is doing. A seat has one `Seated` rider; riders waiting for it
/// to be free are other entries.
#[derive(Clone, Copy, Debug)]
struct Seat {
    dim: usize,
    at: Target,
    rider: u128,
    state: State,
}

thread_local! {
    static SEATS: RefCell<Vec<Seat>> = const { RefCell::new(Vec::new()) };
}

pub fn forget() {
    SEATS.with_borrow_mut(Vec::clear);
    SESSION.set(0);
}

fn remove(seat: &Seat) {
    SEATS.with_borrow_mut(|s| {
        s.retain(|s| !(s.at == seat.at && s.rider == seat.rider && s.state == seat.state))
    });
}

/// The riders of train `train`, in whichever level, to save with it: carriage, seat and UUID.
/// Those still waiting to sit down after a load are not saved again.
pub fn riders_of(train: u32) -> Vec<(u16, [i32; 3], u128)> {
    SEATS.with_borrow(|s| {
        s.iter()
            .filter(|s| s.at.train == train && s.state != State::Pending)
            .map(|s| (s.at.car, s.at.local, s.rider))
            .collect()
    })
}

/// Riders of a train loaded as `train` in level `dim`, to sit down again.
pub fn riders_loaded(dim: usize, train: u32, riders: Vec<(u16, [i32; 3], u128)>) {
    SEATS.with_borrow_mut(|s| {
        s.extend(riders.into_iter().map(|(car, local, rider)| Seat {
            dim,
            at: Target { train, car, local },
            rider,
            state: State::Pending,
        }))
    });
}

/// Each second: the riders waiting for their seat sit down when found near it (players
/// anywhere in the level); those of a train gone are forgotten.
fn seat_pending(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let waiting: Vec<Seat> = SEATS.with_borrow(|s| {
        s.iter()
            .filter(|s| s.dim == dim && s.state == State::Pending)
            .copied()
            .collect()
    });
    if waiting.is_empty() || lv.game_time() % 20 != 0 {
        return;
    }
    for seat in waiting {
        let (at, uuid) = (seat.at, seat.rider);
        let exists =
            with_world(|w| w.railway.trains.iter().any(|t| t.id == at.train)).unwrap_or(false);
        let Some(f) = frame(dim, at) else {
            if !exists {
                remove(&seat);
            }
            continue;
        };
        let rider = match lv.host.player(uuid) {
            Some(p) => Some(p.entity()),
            None => {
                let c = f.seat(at.local);
                let near = lv
                    .level
                    .entities_in(
                        &*lv.host,
                        [c[0] - 4.0, c[1] - 4.0, c[2] - 4.0],
                        [c[0] + 4.0, c[1] + 4.0, c[2] + 4.0],
                    )
                    .unwrap_or_default();
                near.into_iter()
                    .find(|e| e.uuid(&mut *lv.host) == Some(uuid))
            }
        };
        let Some(rider) = rider else {
            continue;
        };
        if sit_entity(lv.host, dim, rider, at) {
            remove(&seat);
        }
    }
}

/// `DimensionalCarriageEntity.updatePassengerLoadout`, the half that seats the riders let off in
/// the other level: each sits down once they are in this level and the carriage shows their seat
/// here. Create runs it when the range changes; the game moves a player after the tick, so it
/// runs every tick for the riders waiting.
fn seat_crossing(lv: &mut ServerLevel<'_>) {
    let crossing: Vec<(Seat, bool)> = SEATS.with_borrow(|s| {
        s.iter()
            .filter_map(|s| match s.state {
                State::Crossing { player } => Some((*s, player)),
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
        if !here || !range.contains(block_coord(heading, at.local)) {
            continue;
        }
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
        // A refused sit (the seat taken meanwhile) keeps the rider waiting for it.
        if sit_entity(lv.host, dim, rider, at) {
            remove(&seat);
        }
    }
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
    SEATS.with_borrow_mut(|v| {
        if let Some(s) = v.iter_mut().find(|s| s.state == (State::Seated { stand })) {
            s.state = State::Crossing {
                player: player.is_some(),
            };
        }
    });
    let rotation = rider.rotation(&*lv.host);
    rider.stop_riding(lv.host);
    if let Some(stand) = lv.host.entity(stand) {
        stand.discard(lv.host);
    }
    if let Some(id) = level_id(dim) {
        rider.teleport_to_level(lv.host, &id, at, rotation);
    }
    if let Some(player) = player {
        crate::glue::advancements::award(lv.host, player, "train_portal");
    }
}

/// The players seated on each train (`countPlayerPassengers`).
pub fn passengers() -> std::collections::HashMap<u32, i32> {
    let mut out = std::collections::HashMap::new();
    SEATS.with_borrow(|s| {
        for s in s.iter().filter(|s| matches!(s.state, State::Seated { .. })) {
            *out.entry(s.at.train).or_insert(0) += 1;
        }
    });
    out
}

/// Whether the carriage block `at` is a seat (`SeatBlock`), by its state.
pub fn is_seat(host: &dyn ServerHost, state: crate::platform::BlockState) -> bool {
    super::state_parts(host, state)
        .is_some_and(|(name, _)| name.starts_with("create:") && name.ends_with("_seat"))
}

/// The carriage's frame now in level `dim`, none while it is not in it.
fn frame(dim: usize, at: Target) -> Option<Frame> {
    with_world(|w| {
        let r = &w.railway;
        let t = r
            .trains
            .iter()
            .find(|t| t.id == at.train && t.train.bound)?;
        let c = usize::from(at.car);
        let (pivot, front) = t.train.level_pose(&r.net.graph, c, dim, t.heading)?;
        Some(Frame::new(pivot, front, t.heading))
    })
    .flatten()
}

/// The stand-in's compound: tagged as ours, gliding between moves as a carriage's displays do.
fn stand_nbt() -> Compound {
    let mut nbt = Compound::new();
    nbt.insert("teleport_duration".into(), Tag::Int(2));
    nbt.insert(
        "Tags".into(),
        Tag::List(vec![
            Tag::String(TAG.into()),
            Tag::String(session_tag().as_str().into()),
        ]),
    );
    nbt
}

/// `addSittingPassenger`: `player` sits on the carriage's seat `at`, unless someone else does
/// (a mob sitting there is put off for a player in Create; riders here keep their seat).
/// A player on another seat moves to this one.
pub fn sit(host: &mut dyn ServerHost, dim: usize, player: u128, at: Target) {
    let Some(p) = host.player(player) else {
        return;
    };
    sit_entity(host, dim, p.entity(), at);
}

/// `rider` (a player, or a mob a train took along from a seat) sits on the carriage's seat
/// `at`. Whether it sat.
pub fn sit_entity(host: &mut dyn ServerHost, dim: usize, rider: EntityRef, at: Target) -> bool {
    let taken = SEATS.with_borrow(|s| {
        s.iter()
            .any(|s| s.at == at && matches!(s.state, State::Seated { .. }))
    });
    if taken {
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
    let id = stand.id();
    let rode = rider.start_riding(host, stand, true).is_ok();
    if !rode {
        stand.discard(host);
        return false;
    }
    let uuid = rider.uuid(host).unwrap_or(0);
    crate::glue::advancements::seated(host, uuid);
    SEATS.with_borrow_mut(|s| {
        s.push(Seat {
            dim,
            at,
            rider: uuid,
            state: State::Seated { stand: id },
        })
    });
    super::railway_data::mark_unsaved();
    true
}

/// The carriage seat entity `rider` sits on, if it rides one of ours.
pub fn seat_of(host: &dyn ServerHost, rider: EntityRef) -> Option<Target> {
    seat_on(rider.vehicle(host)?.id()).map(|s| s.at)
}

/// The seat whose stand-in is `stand`.
fn seat_on(stand: u32) -> Option<Seat> {
    SEATS.with_borrow(|s| {
        s.iter()
            .find(|s| s.state == (State::Seated { stand }))
            .copied()
    })
}

/// A rider got off `vehicle`: if it is one of ours, it moves first to where Create lets them off
/// (`ContraptionDismountLocation`), so the game puts them there.
pub fn dismounted(host: &mut dyn ServerHost, vehicle: u32) {
    let Some(s) = seat_on(vehicle) else {
        return;
    };
    if let (Some(f), Some(stand)) = (frame(s.dim, s.at), host.entity(vehicle)) {
        stand.teleport_to(host, f.dismount(s.at.local), None);
        crate::glue::advancements::let_off(host, s.rider, f.dismount(s.at.local));
    }
    super::railway_data::mark_unsaved();
}

/// The riders on train `train`'s seats, in whichever level, are let off (a train taken apart),
/// and those crossing into another level forgotten.
pub fn train_gone(lv: &mut ServerLevel<'_>, train: u32) {
    let mut stands = Vec::new();
    SEATS.with_borrow_mut(|s| {
        s.retain(|s| {
            if s.at.train != train {
                return true;
            }
            match s.state {
                State::Seated { stand } => stands.push(stand),
                State::Pending => return true,
                State::Crossing { .. } => {}
            }
            false
        })
    });
    for stand in stands {
        if let Some(e) = lv.host.entity(stand) {
            e.eject_passengers(lv.host);
            e.discard(lv.host);
        }
    }
}

/// The level's tick, after the trains moved: stand-ins and displays that came back go, each seat in
/// use
/// moves to its seat, and goes when it has no rider or its train is gone.
pub fn tick(lv: &mut ServerLevel<'_>) {
    // Stand-ins and displays of ours from before this world opened (saved with their chunk and
    // back with it) are discarded: those made since carry this opening's tag. The game tells mods
    // of no entity joining from a save and lists none among a level's entities, so a kill by
    // selector finds them.
    if lv.game_time() % SWEEP_TICKS == 0 {
        let now = session_tag();
        lv.run_command(&format!(
            "kill @e[type=minecraft:item_display,tag={TAG},tag=!{now}]"
        ));
        for kind in ["block_display", "item_display", "text_display"] {
            lv.run_command(&format!("kill @e[type=minecraft:{kind},tag={DISPLAYS}]"));
        }
    }
    seat_pending(lv);
    seat_crossing(lv);
    let dim = lv.dim;
    let seated: Vec<(Seat, u32)> = SEATS.with_borrow(|s| {
        s.iter()
            .filter_map(|s| match s.state {
                State::Seated { stand } if s.dim == dim => Some((*s, stand)),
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
            Some(_) => with_world(|w| {
                let t = w.railway.trains.iter().find(|t| t.id == s.at.train)?;
                let c = usize::from(s.at.car);
                Some((
                    t.train
                        .rider_leaves(c, dim, block_coord(t.heading, s.at.local)),
                    t.train.across_to(c, dim),
                ))
            })
            .flatten()
            .unwrap_or((false, None)),
            None => (false, None),
        };
        match (stand, f, rider, fate(leaves, f.is_some(), across)) {
            (Some(e), Some(f), Some(_), Fate::Follow) => {
                let to = f.seat(s.at.local);
                if e.position(&*lv.host) != Some(to) {
                    e.teleport_to(lv.host, to, None);
                }
            }
            (Some(_), _, Some(rider), Fate::Cross(to)) => dismount_rider(lv, s, id, rider, to),
            (_, _, Some(_), Fate::Wait) => {}
            _ => {
                if let Some(e) = stand {
                    e.eject_passengers(lv.host);
                    e.discard(lv.host);
                }
                SEATS.with_borrow_mut(|v| v.retain(|v| v.state != (State::Seated { stand: id })));
            }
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
mod tests {
    use super::super::test_server::{TestServer, isolated_assembly};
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
        }
    }

    fn waiting(state: State, at: Target, rider: u128) -> Seat {
        Seat {
            dim: 0,
            at,
            rider,
            state,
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
                    assert!(passengers().is_empty());
                    assert_eq!(riders_of(3), [(0, [0, 0, 1], 7)]);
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
                    assert_eq!(riders_of(3), [(0, [0, 0, 1], uuid)]);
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
            train: Train {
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
                at_station: None,
                manual: None,
                throttle: 1.0,
                reserved: Vec::new(),
                placed: Vec::new(),
                bound: false,
                stalled: false,
                speed_before_stall: None,
                derailed: false,
                crashed: false,
                backwards: false,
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
            sent_tick: 0,
            sent_edge: usize::MAX,
            fresh: true,
            name: String::new(),
            icon: 0,
            players: 0,
            probes: Default::default(),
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
                    // A rider waiting to sit down is not saved again.
                    assert_eq!(riders_of(3), [(0, [0, 0, 1], 7), (0, [1, 0, 0], 8)]);
                    assert!(riders_of(4).is_empty());
                    assert_eq!(passengers(), std::collections::HashMap::from([(3, 1)]));
                    train_gone(&mut s.level(), 3);
                    assert!(riders_of(3).is_empty() && passengers().is_empty());
                    assert_eq!(SEATS.with_borrow(Vec::len), 2);
                    forget();
                    assert!(SEATS.with_borrow(Vec::is_empty));
                });
            },
        );
    }
}
