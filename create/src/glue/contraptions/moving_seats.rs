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
//! Riders are not saved with the structure (`seatMapping`): a stand-in that comes back with its
//! chunk or a player's file is discarded, its rider let off. A player who logged out on a seat takes
//! it again (`rejoin`). A mob's own vehicle attachment can't be read, so a mob on a turned seat sits
//! as one whose attachment is at its feet.

use super::super::server::ServerLevel;
use super::colliders::{self, Owner};
use crate::glue::names::Named as _;
use crate::platform::{Compound, EntityRef, PlayerRef, ServerHost, Tag};
use create_engine::contact::Seat;
use create_engine::moving_use::{self as mu, SeatClick};
use create_engine::seat::{self, Body};
use std::cell::RefCell;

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
    at: i64,
}

thread_local! {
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
/// they are, and they go. One the level can't reach yet is looked for again next tick.
pub(crate) fn let_off_strays(
    lv: &mut ServerLevel<'_>,
    joined: &'static std::thread::LocalKey<RefCell<Vec<Joined>>>,
    held: impl Fn(u32) -> bool,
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

/// The seat player `rider` sits on: its structure and offset.
pub(super) fn seat_of(rider: u128) -> Option<(Owner, [i32; 3])> {
    SEATED.with_borrow(|s| {
        let s = s.iter().find(|s| s.player == Some(rider))?;
        Some((s.owner, s.local))
    })
}

/// Whether structure `owner` has a seat at `local` nobody sits on.
pub(super) fn is_free(lv: &ServerLevel<'_>, owner: Owner, local: [i32; 3]) -> bool {
    let taken = SEATED.with_borrow(|s| {
        s.iter()
            .any(|s| s.dim == lv.dim && s.owner == owner && s.local == local)
    });
    !taken && colliders::anchored_seat(lv, owner, local)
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
    sitting_pose(&mut *lv.host, rider, true);
    let player = rider
        .uuid(&mut *lv.host)
        .filter(|u| lv.host.player(*u).is_some());
    if let Some(uuid) = player {
        crate::glue::advancements::seated(&mut *lv.host, uuid);
    }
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

/// The level's tick, after its structures stood (`colliders`): those an assembly took a seat of
/// take its rider, and each stand-in moves to its seat, going when it has no rider or its
/// structure is gone.
pub(crate) fn tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let_off_strays(lv, &JOINED, |id| {
        SEATED.with_borrow(|s| s.iter().any(|s| s.stand == id))
    });
    // A structure stands once its own tick placed it: a cart's from its next tick on.
    let now = lv.game_time();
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
                sit(lv, owner, b.local, b.rider);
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
}
