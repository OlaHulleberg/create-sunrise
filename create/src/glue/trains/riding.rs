//! Sitting on a carriage's seats (`AbstractContraptionEntity.addSittingPassenger`): a click on
//! a seat block of a carriage seats the player there, and the seat carries them with the
//! train. Create seats them on the carriage entity itself; here, as the world's seats do
//! (`contraptions::seats`), on an empty item display (no model, no hitbox, no gravity) tagged
//! `create.carriage_seat` that the server moves to the seat every tick, gliding between. Getting
//! off puts the rider where Create does (`ContraptionDismountLocation`); a stand-in with no
//! rider, or whose train went, goes. Stand-ins are not saved as Create's: one that comes back
//! with its chunk or a player's file is discarded (`visuals::sweep`), its rider let off.
//!
//! A player whose seat a portal's cutoff takes out of the level they ride in, or whose carriage
//! has left it, is let off and taken to where the carriage is in the other level
//! (`Carriage.DimensionalCarriageEntity.dismountPlayer`), and sits down again on the same seat
//! once they are there and the carriage shows it. Mobs on seats are not taken across.

use super::super::server::ServerLevel;
use super::super::world::{level_id, with_world};
use crate::glue::owned::LevelLists as _;
use crate::platform::{Compound, EntityRef, PlayerRef, ServerHost, Tag};
use create_engine::train_controls::{Frame, Target};
use create_engine::trains::block_coord;
use std::cell::RefCell;

/// The tag on the stand-ins.
pub const TAG: &str = "create.carriage_seat";

/// A seat in use: its level, the carriage's block it is, and its stand-in.
#[derive(Clone, Copy, Debug)]
struct Seated {
    dim: usize,
    at: Target,
    stand: u32,
    /// The rider's UUID, saved with the train.
    rider: u128,
}

thread_local! {
    static SEATED: RefCell<Vec<Seated>> = const { RefCell::new(Vec::new()) };
    /// Riders saved with a train that came back (`Contraption.seatMapping`), by level, seat and
    /// UUID, sat down again once they are found near their seat (a player when they join).
    static PENDING: RefCell<Vec<(usize, Target, u128)>> = const { RefCell::new(Vec::new()) };
    /// Players let off a seat to cross into the other level, by seat and UUID, waiting to sit down
    /// again there (`Carriage.serialisedPassengers`).
    static CROSSING: RefCell<Vec<(Target, u128)>> = const { RefCell::new(Vec::new()) };
}

pub fn forget() {
    SEATED.with_borrow_mut(Vec::clear);
    PENDING.with_borrow_mut(Vec::clear);
    CROSSING.with_borrow_mut(Vec::clear);
}

/// The riders of train `train`, in whichever level, to save with it: carriage, seat and UUID.
pub fn riders_of(train: u32) -> Vec<(u16, [i32; 3], u128)> {
    let mut riders: Vec<_> = SEATED.with_borrow(|s| {
        s.iter()
            .filter(|s| s.at.train == train)
            .map(|s| (s.at.car, s.at.local, s.rider))
            .collect()
    });
    CROSSING.with_borrow(|c| {
        riders.extend(
            c.iter()
                .filter(|(at, _)| at.train == train)
                .map(|(at, uuid)| (at.car, at.local, *uuid)),
        )
    });
    riders
}

/// Riders of a train loaded as `train` in level `dim`, to sit down again.
pub fn riders_loaded(dim: usize, train: u32, riders: Vec<(u16, [i32; 3], u128)>) {
    PENDING.with_borrow_mut(|p| {
        p.extend(
            riders
                .into_iter()
                .map(|(car, local, uuid)| (dim, Target { train, car, local }, uuid)),
        )
    });
}

/// Each second: the riders waiting for their seat sit down when found near it (players
/// anywhere in the level); those of a train gone are forgotten.
fn seat_pending(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    if PENDING.with_borrow(|p| p.iter().all(|p| p.0 != dim)) || lv.game_time() % 20 != 0 {
        return;
    }
    let waiting: Vec<(Target, u128)> = PENDING.with_borrow(|p| {
        p.iter()
            .filter(|p| p.0 == dim)
            .map(|p| (p.1, p.2))
            .collect()
    });
    for (at, uuid) in waiting {
        let exists =
            with_world(|w| w.railway.trains.iter().any(|t| t.id == at.train)).unwrap_or(false);
        let Some(f) = frame(dim, at) else {
            if !exists {
                PENDING.with_borrow_mut(|p| p.retain(|p| !(p.0 == dim && p.1 == at)));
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
        PENDING.with_borrow_mut(|p| p.retain(|p| !(p.0 == dim && p.1 == at)));
        sit_entity(lv.host, dim, rider, at);
    }
}

/// `DimensionalCarriageEntity.updatePassengerLoadout`, the half that seats the players let off in
/// the other level: each sits down once they are in this level and the carriage shows their seat
/// here. Create runs it when the range changes; the game moves a player after the tick, so it
/// runs every tick for the players waiting.
fn seat_crossing(lv: &mut ServerLevel<'_>) {
    if CROSSING.with_borrow(Vec::is_empty) {
        return;
    }
    let dim = lv.dim;
    for (at, uuid) in CROSSING.with_borrow(Clone::clone) {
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
            CROSSING.with_borrow_mut(|v| v.retain(|v| *v != (at, uuid)));
            continue;
        };
        if !here || !range.contains(block_coord(heading, at.local)) {
            continue;
        }
        let Some(player) = lv.host.player(uuid) else {
            CROSSING.with_borrow_mut(|v| v.retain(|v| *v != (at, uuid)));
            continue;
        };
        let rider = player.entity();
        if rider.level(&*lv.host) != Some(lv.level) {
            continue;
        }
        CROSSING.with_borrow_mut(|v| v.retain(|v| *v != (at, uuid)));
        sit_entity(lv.host, dim, rider, at);
    }
}

/// `Carriage.DimensionalCarriageEntity.dismountPlayer` (capturing): the rider gets off their seat
/// and is taken to where the carriage is in the other level, `to`, and awarded `train_portal`;
/// their seat is kept for them until they sit down there. The player's portal cooldown is not
/// set (`API_GAPS.md`).
fn dismount_player(
    lv: &mut ServerLevel<'_>,
    seated: Seated,
    player: PlayerRef,
    to: Option<(usize, [f64; 3])>,
) {
    SEATED.with_borrow_mut(|v| v.retain(|v| v.stand != seated.stand));
    CROSSING.with_borrow_mut(|v| v.push((seated.at, seated.rider)));
    player.entity().stop_riding(lv.host);
    if let Some(stand) = lv.host.entity(seated.stand) {
        stand.discard(lv.host);
    }
    let Some((dim, at)) = to else {
        return;
    };
    if let Some(id) = level_id(dim) {
        player.entity().teleport_to_level(lv.host, &id, at, None);
    }
    crate::glue::advancements::award(lv.host, player, "train_portal");
}

/// The players seated on each train (`countPlayerPassengers`).
pub fn passengers() -> std::collections::HashMap<u32, i32> {
    let mut out = std::collections::HashMap::new();
    SEATED.with_borrow(|s| {
        for s in s {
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
            Tag::String(super::visuals::session_tag().as_str().into()),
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
    let taken = SEATED.with_borrow(|s| {
        s.iter()
            .any(|s| s.at.train == at.train && s.at.car == at.car && s.at.local == at.local)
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
    SEATED.with_borrow_mut(|s| {
        s.push(Seated {
            dim,
            at,
            stand: id,
            rider: uuid,
        })
    });
    true
}

/// The carriage seat entity `rider` sits on, if it rides one of ours.
pub fn seat_of(host: &dyn ServerHost, rider: EntityRef) -> Option<Target> {
    let vehicle = rider.vehicle(host)?.id();
    SEATED.with_borrow(|s| s.iter().find(|s| s.stand == vehicle).map(|s| s.at))
}

/// A rider got off `vehicle`: if it is one of ours, it moves first to where Create lets them off
/// (`ContraptionDismountLocation`), so the game puts them there.
pub fn dismounted(host: &mut dyn ServerHost, vehicle: u32) {
    let Some(s) = SEATED.with_borrow(|s| s.iter().find(|s| s.stand == vehicle).copied()) else {
        return;
    };
    if let (Some(f), Some(stand)) = (frame(s.dim, s.at), host.entity(vehicle)) {
        stand.teleport_to(host, f.dismount(s.at.local), None);
        crate::glue::advancements::let_off(host, s.rider, f.dismount(s.at.local));
    }
}

/// The players riding train `train`'s seats, in whichever level, are let off (a train taken
/// apart).
pub fn train_gone(lv: &mut ServerLevel<'_>, train: u32) {
    let gone: Vec<Seated> = SEATED.with_borrow_mut(|s| {
        let (gone, kept) = std::mem::take(s)
            .into_iter()
            .partition(|s| s.at.train == train);
        *s = kept;
        gone
    });
    CROSSING.with_borrow_mut(|c| c.retain(|(at, _)| at.train != train));
    for s in gone {
        if let Some(e) = lv.host.entity(s.stand) {
            e.eject_passengers(lv.host);
            e.discard(lv.host);
        }
    }
}

/// The level's tick, after the trains moved: stand-ins that came back go, each seat in use
/// moves to its seat, and goes when it has no rider or its train is gone.
pub fn tick(lv: &mut ServerLevel<'_>) {
    seat_pending(lv);
    seat_crossing(lv);
    let dim = lv.dim;
    let seated: Vec<Seated> =
        SEATED.with_borrow(|s| s.iter().filter(|s| s.dim == dim).copied().collect());
    for s in seated {
        let stand: Option<EntityRef> = lv.host.entity(s.stand);
        let ridden = stand
            .and_then(|e| crate::glue::passengers(e, &*lv.host))
            .is_some_and(|p| !p.is_empty());
        let f = frame(dim, s.at);
        let player = lv.host.player(s.rider);
        let (leaves, across) = match player {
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
        match (stand, f, player) {
            (Some(e), Some(f), _) if ridden && !leaves => {
                let to = f.seat(s.at.local);
                if e.position(&*lv.host) != Some(to) {
                    e.teleport_to(lv.host, to, None);
                }
            }
            (Some(_), f, Some(player)) if ridden && (f.is_some() || across.is_some()) => {
                dismount_player(lv, s, player, across);
            }
            _ => {
                if let Some(e) = stand {
                    e.eject_passengers(lv.host);
                    e.discard(lv.host);
                }
                SEATED.with_borrow_mut(|v| v.retain(|v| v.stand != s.stand));
            }
        }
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

    fn on_seat() -> Seated {
        Seated {
            dim: 0,
            at: SEAT,
            stand: 99,
            rider: 7,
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
                with_test_world(world, || {
                    SEATED.with_borrow_mut(|v| v.push(on_seat()));
                    let to = [41.0, 64.0, 0.5];
                    dismount_player(&mut s.level(), on_seat(), player, Some((1, to)));
                    assert_eq!(
                        s.level_teleports,
                        [(rider, "minecraft:the_nether".to_owned(), to)]
                    );
                    assert_eq!(s.criteria, [(7, "create:train_portal_builtin".to_owned())]);
                    assert!(SEATED.with_borrow(Vec::is_empty));
                    assert_eq!(riders_of(3), [(0, [0, 0, 1], 7)]);
                    forget();
                });
            },
        );
    }

    #[test]
    fn a_rider_let_off_with_no_carriage_in_the_other_level_stays_where_they_are() {
        isolated_assembly(
            "glue::trains::riding::tests::a_rider_let_off_with_no_carriage_in_the_other_level_stays_where_they_are",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.join(7);
                let player = s.level().host.player(7).unwrap();
                with_test_world(world, || {
                    SEATED.with_borrow_mut(|v| v.push(on_seat()));
                    dismount_player(&mut s.level(), on_seat(), player, None);
                    assert!(s.level_teleports.is_empty() && s.criteria.is_empty());
                    assert_eq!(riders_of(3), [(0, [0, 0, 1], 7)]);
                    forget();
                });
            },
        );
    }
}
