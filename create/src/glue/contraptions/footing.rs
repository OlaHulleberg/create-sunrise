//! Footing for players on moving structures, on a dedicated server. A structure is no block, and a
//! player whom their client stands on one counts as floating, for which the server disconnects
//! them after 80 ticks; Create sets that count back (`ContraptionCollider.collideEntities`,
//! `aboveGroundTickCount`), which a mod can't (API_GAPS.md). So each player the server finds on a
//! structure gets a small collider inside the blocks under their feet, where no client sees it.
//! Who rides one is told on any server ([`rides`]).

use super::super::server::ServerLevel;
use super::contacts::Placing;
use crate::platform::{
    Collider, ColliderBox, Dist, EntityRef, EntitySpawn, GeneralEntityCategory, GeneralSavePolicy,
    PlayerRef, Registrar, RemovalReason, ServerHost, SpawnBody,
};
use create_engine::collider::Aabb;
use create_engine::contact::{Afloat, LATE};
use std::cell::RefCell;
use std::collections::HashMap;

pub const FOOTING: &str = "create:contraption_footing";

struct Standing {
    afloat: Afloat,
    footing: Option<EntityRef>,
}

thread_local! {
    /// The players on structures, or on one not long ago ([`Afloat::stays`]), by level and player.
    static STANDING: RefCell<HashMap<(usize, u32), Standing>> = RefCell::new(HashMap::new());
}

/// Whether the player `id` rides a structure as far as their client has told ([`Afloat::rides`]).
pub fn rides(dim: usize, id: u32) -> bool {
    STANDING.with_borrow(|m| m.get(&(dim, id)).is_some_and(|on| on.afloat.rides()))
}

/// The player `id` was let off a structure's seat at `at`.
pub fn let_off(dim: usize, id: u32, at: [f64; 3]) {
    let afloat = Afloat::let_off(at);
    STANDING.with_borrow_mut(|m| {
        let footing = m.remove(&(dim, id)).and_then(|on| on.footing);
        m.insert((dim, id), Standing { afloat, footing });
    });
}

#[cfg(test)]
pub fn rode(dim: usize, id: u32) {
    let mut afloat = Afloat::at([0.0; 3]);
    (0..20).for_each(|_| assert!(afloat.stays(true, true, false)));
    let on = Standing {
        afloat,
        footing: None,
    };
    STANDING.with_borrow_mut(|m| m.insert((dim, id), on));
}

/// The player `id` stands on the level's ground.
#[cfg(test)]
pub fn landed(dim: usize, id: u32) {
    STANDING.with_borrow_mut(|m| {
        if let Some(on) = m.get_mut(&(dim, id)) {
            on.afloat.stays(false, false, true);
        }
    });
}

pub fn register(r: &mut dyn Registrar) {
    if let Err(e) = r.declare_general_entity(
        "contraption_footing",
        GeneralEntityCategory::Misc,
        0.5,
        0.1,
        None,
        GeneralSavePolicy::NoSave,
        false,
        false,
        true,
        Some(crate::platform::PushReaction::IgnoreEntity),
        0,
        1,
        1,
        &[],
    ) {
        crate::create_log!("[create] {FOOTING} type was refused: {e:?}");
    }
}

pub fn world_closed() {
    STANDING.with_borrow_mut(HashMap::clear);
}

pub fn tick(lv: &mut ServerLevel<'_>, structures: &[Placing]) {
    let kicks = lv.host.dist() == Dist::DedicatedServer;
    let mut last: HashMap<(usize, u32), Standing> =
        STANDING.with_borrow_mut(|m| m.extract_if(|k, _| k.0 == lv.dim).collect());
    if structures.iter().any(|p| p.held.is_none()) {
        let bodies: Vec<_> = lv
            .players()
            .into_iter()
            .filter_map(|p| {
                let id = p.entity().id();
                let behind = last.get(&(lv.dim, id));
                let behind = behind.is_some_and(|on| on.afloat.is_behind());
                Some((id, bounds(lv, p.entity())?, behind))
            })
            .collect();
        for player in lv.players() {
            let key = (lv.dim, player.entity().id());
            let Some(Stands {
                at,
                bounds,
                held,
                bore,
                takes,
                down,
            }) = stands(lv, player.entity(), structures)
            else {
                continue;
            };
            let known = last.remove(&key).or(held.then(|| Standing {
                afloat: Afloat::at(at),
                footing: None,
            }));
            let Some(mut on) = known else {
                continue;
            };
            let under = Afloat::under(bounds);
            let ground = !bore
                && (super::super::collision_boxes(lv.level, &*lv.host, under)
                    .is_some_and(|b| !b.is_empty())
                    || keeps_up(lv, player, at));
            if !on.afloat.stays(held, bore, ground) {
                last.insert(key, on);
                continue;
            }
            let placed = on.footing.take();
            on.afloat.sees(down);
            if on.afloat.needs_footing(at, takes) && kicks {
                let others = bodies.iter().filter(|b| b.0 != key.1);
                let behind: Vec<_> = others.clone().filter(|b| b.2).map(|b| b.1).collect();
                let others: Vec<_> = others.map(|b| b.1).collect();
                on.afloat.meets(&others);
                on.afloat.lets_by(&behind);
                on.footing = put(lv, placed, at, &on.afloat.footing(&others));
            } else if let Some(e) = placed {
                e.remove(&mut *lv.host, RemovalReason::Discarded);
            }
            STANDING.with_borrow_mut(|m| m.insert(key, on));
        }
    }
    for e in last.into_values().filter_map(|on| on.footing) {
        e.remove(&mut *lv.host, RemovalReason::Discarded);
    }
}

/// Where a player is, their box, whether a structure holds them up there and bears them, where it
/// takes them, and whether one goes down ahead of them there.
struct Stands {
    at: [f64; 3],
    bounds: Aabb,
    held: bool,
    bore: bool,
    takes: Option<[f64; 3]>,
    down: bool,
}

/// Whether a player `at` needs no ground: they fly, swim or climb.
fn keeps_up(lv: &ServerLevel<'_>, player: PlayerRef, at: [f64; 3]) -> bool {
    let feet = at.map(|v| v.floor() as i32);
    player.abilities(&*lv.host).is_some_and(|a| a.flying)
        || player.entity().is_in_water(&*lv.host) == Some(true)
        || lv
            .level
            .block_state(&*lv.host, feet)
            .is_some_and(|st| super::in_tag(&*lv.host, st, "minecraft:climbable"))
}

fn bounds(lv: &ServerLevel<'_>, player: EntityRef) -> Option<Aabb> {
    let [min, max] = player.bounding_box(&*lv.host)?;
    Some([min[0], min[1], min[2], max[0], max[1], max[2]])
}

fn stands(lv: &ServerLevel<'_>, player: EntityRef, structures: &[Placing]) -> Option<Stands> {
    if player.is_passenger(&*lv.host) == Some(true) {
        return None;
    }
    let at = player.position(&*lv.host)?;
    let bounds = bounds(lv, player)?;
    let near: Vec<_> = structures
        .iter()
        .filter(|p| p.held.is_none())
        .map(|p| (p, p.standing(&|_| None)))
        .filter(|(p, s)| {
            let motion = s.contact_point_motion(at);
            let late = f64::from(LATE) * motion.iter().map(|v| v.abs()).fold(0.0, f64::max);
            let reach = p.shape.reach + late + 4.0;
            (0..3).all(|i| (at[i] - p.at[i]).abs() < reach)
        })
        .map(|(_, s)| s)
        .collect();
    let near: Vec<_> = near.iter().filter(|s| s.held_up(bounds)).collect();
    let takes = near.iter().map(|s| s.contact_point_motion(at));
    let takes = takes.max_by(|a, b| a[1].total_cmp(&b[1]));
    let held = !near.is_empty();
    let down = takes.is_some_and(|takes| {
        (structures.iter().filter(|p| p.held.is_none()))
            .any(|p| (p.standing(&|_| None)).goes_down_ahead(at, takes, p.shape.reach))
    });
    Some(Stands {
        at,
        bounds,
        held,
        bore: near.iter().any(|s| s.bears(bounds)),
        takes,
        down,
    })
}

/// The footing under a player held in the air `at`, `last` if there was one.
pub(super) fn hold(
    lv: &mut ServerLevel<'_>,
    last: Option<EntityRef>,
    at: [f64; 3],
) -> Option<EntityRef> {
    put(lv, last, at, &Afloat::at(at).footing(&[]))
}

pub(super) fn remove(host: &mut dyn ServerHost, footing: EntityRef) {
    footing.remove(host, RemovalReason::Discarded);
}

/// The footing `boxes` under a player `at`, in place of `last` if there was one. It is a new one: the
/// game carries a body by a collider's move, and this one would go on carrying who it goes after.
fn put(
    lv: &mut ServerLevel<'_>,
    last: Option<EntityRef>,
    at: [f64; 3],
    boxes: &[Aabb],
) -> Option<EntityRef> {
    if let Some(last) = last {
        last.remove(&mut *lv.host, RemovalReason::Discarded);
    }
    let at = [at[0], boxes.first()?[1], at[2]];
    let spawn = EntitySpawn::new(SpawnBody::General);
    let footing = lv.level.spawn_entity(&mut *lv.host, FOOTING, at, &spawn)?;
    let boxes = boxes.iter().map(|b| ColliderBox {
        min: [b[0] - at[0], b[1] - at[1], b[2] - at[2]],
        max: [b[3] - at[0], b[4] - at[1], b[5] - at[2]],
    });
    if let Err(e) = footing.set_collider(&mut *lv.host, Some(Collider::new(boxes.collect()))) {
        crate::create_log!("[create] a footing's collider was refused: {e:?}");
    }
    Some(footing)
}

#[cfg(test)]
mod tests {
    use super::super::contacts::Shape;
    use super::*;
    use crate::glue::trains::test_server::{STONE, TestServer, isolated_assembly};
    use crate::platform::prelude::PlayersHost as _;

    /// Whether a player let off a platform rides it, the next tick, on a block `beside` its middle.
    fn still_rides(beside: f64) -> bool {
        let (mut s, _) = TestServer::with_carts(&[], |_| {});
        s.fake.join(1, 101);
        let rider = s.player(1).unwrap().entity();
        let at = [0.5, 65.0, 0.5 + beside];
        s.standing.push((1, at));
        s.online = vec![1];
        let [x, y, z] = at.map(|v| v.floor() as i32);
        let ground = s.state(STONE);
        s.blocks.insert([x, y - 1, z], ground);
        let platform = vec![[-4.0, -0.5, -1.5, 4.0, 0.5, 1.5]];
        let shape = Shape::new(platform, [0.0; 3], HashMap::new(), HashMap::new());
        let turn = [0.0, 0.0, 0.0, 1.0];
        let placing = [Placing {
            carrier: rider,
            shape: shape.into(),
            at: [0.5, 64.5, 0.5],
            rotation: turn,
            before: ([0.1, 64.5, 0.5], turn),
            mounted: false,
            held: None,
        }];
        let_off(0, rider.id(), at);
        tick(&mut s.level(), &placing);
        let rides = rides(0, rider.id());
        world_closed();
        rides
    }

    #[test]
    fn who_is_let_off_rides_on_but_not_from_the_ground_beside_the_structure() {
        isolated_assembly(
            "glue::contraptions::footing::tests::who_is_let_off_rides_on_but_not_from_the_ground_beside_the_structure",
            || {
                assert!(still_rides(0.0), "on it");
                assert!(!still_rides(1.83), "beside it, within its reach");
            },
        );
    }

    /// A platform climbs as a train does, with a rider whose moves are held up behind another.
    #[test]
    fn a_footing_lets_the_rider_past_whose_moves_are_still_to_come() {
        isolated_assembly(
            "glue::contraptions::footing::tests::a_footing_lets_the_rider_past_whose_moves_are_still_to_come",
            || {
                let lies = |late: bool| {
                    let (mut s, _) = TestServer::with_carts(&[], |_| {});
                    s.dedicated = true;
                    s.online = vec![1, 2];
                    let way = [-0.8, 0.25, 0.0];
                    for uuid in [1, 2] {
                        s.fake.join(uuid, 100 + uuid as u32);
                        s.standing.push((uuid, [0.0; 3]));
                    }
                    let [first, behind] = [1, 2].map(|p| s.player(p).unwrap().entity());
                    s.fake.join(9, 109);
                    let carrier = s.player(9).unwrap().entity();
                    let platform = vec![[-4.0, -0.5, -1.5, 4.0, 0.5, 1.5]];
                    let shape: std::sync::Arc<_> =
                        Shape::new(platform, [0.0; 3], HashMap::new(), HashMap::new()).into();
                    let turn = [0.0, 0.0, 0.0, 1.0];
                    let at = |tick: i32| {
                        let gone = way.map(|v| v * f64::from(tick));
                        [100.0 + gone[0], 100.0 + gone[1], 0.5]
                    };
                    for tick in 0..=30 {
                        let [x, y, z] = at(tick);
                        // One tick of the first rider's was held up, too.
                        if tick != 26 {
                            s.standing[0].1 = [x - 0.3, y + 0.5, z];
                        }
                        if tick < 29 || !late {
                            s.standing[1].1 = [x + 0.3, y + 0.5, z];
                        }
                        let placing = Placing {
                            carrier,
                            shape: shape.clone(),
                            at: at(tick),
                            rotation: turn,
                            before: (at(tick - 1), turn),
                            mounted: false,
                            held: None,
                        };
                        tick_of(&mut s, placing);
                    }
                    let lies = STANDING.with_borrow(|m| {
                        assert_eq!(m[&(0, behind.id())].afloat.is_behind(), late);
                        !m[&(0, first.id())].afloat.footing(&[]).is_empty()
                    });
                    world_closed();
                    lies
                };
                assert!(lies(false));
                assert!(!lies(true));
            },
        );
    }

    fn tick_of(s: &mut TestServer, placing: Placing) {
        tick(&mut s.level(), &[placing]);
    }

    /// One that went after its player would carry them each time, ever farther.
    #[test]
    fn a_footing_is_never_the_last_one_put_elsewhere() {
        isolated_assembly(
            "glue::contraptions::footing::tests::a_footing_is_never_the_last_one_put_elsewhere",
            || {
                let (mut s, _) = TestServer::with_carts(&[], |_| {});
                let first = hold(&mut s.level(), None, [0.5, 64.0, 0.5]);
                assert!(first.is_some());
                hold(&mut s.level(), first, [0.5, 65.0, 0.5]).unwrap();
                assert_eq!(s.spawned, [FOOTING; 2]);
                assert!(s.teleports.is_empty());
            },
        );
    }
}
