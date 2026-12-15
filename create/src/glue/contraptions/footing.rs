//! Footing for players on moving structures, on a dedicated server. A structure is no block, and a
//! player whom their client stands on one counts as floating, for which the server disconnects
//! them after 80 ticks; Create sets that count back (`ContraptionCollider.collideEntities`,
//! `aboveGroundTickCount`), which a mod can't (API_GAPS.md). So each player the server finds on a
//! structure gets a small collider inside the blocks under their feet, where no client sees it.

use super::super::server::ServerLevel;
use super::contacts::Placing;
use crate::platform::{
    Collider, ColliderBox, Dist, EntityRef, EntitySpawn, GeneralEntityCategory, GeneralSavePolicy,
    Registrar, RemovalReason, SpawnBody,
};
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

#[cfg(test)]
pub fn rode(dim: usize, id: u32) {
    let mut afloat = Afloat::at([0.0; 3]);
    (0..20).for_each(|_| assert!(afloat.stays(true, true)));
    let on = Standing {
        afloat,
        footing: None,
    };
    STANDING.with_borrow_mut(|m| m.insert((dim, id), on));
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
    if lv.host.dist() != Dist::DedicatedServer {
        return;
    }
    let mut last: HashMap<(usize, u32), Standing> =
        STANDING.with_borrow_mut(|m| m.extract_if(|k, _| k.0 == lv.dim).collect());
    if structures.iter().any(|p| p.held.is_none()) {
        for player in lv.players() {
            let key = (lv.dim, player.entity().id());
            let Some((at, held, bore, lift)) = stands(lv, player.entity(), structures) else {
                continue;
            };
            let known = last.remove(&key).or(held.then(|| Standing {
                afloat: Afloat::at(at),
                footing: None,
            }));
            let Some(mut on) = known else {
                continue;
            };
            if !on.afloat.stays(held, bore) {
                last.insert(key, on);
                continue;
            }
            let placed = on.footing.take();
            if on.afloat.needs_footing(at, lift) {
                on.footing = put(lv, placed, on.afloat.footing());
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

/// Where the player is, whether a structure holds them up there and bears them, and how far it rose.
fn stands(
    lv: &ServerLevel<'_>,
    player: EntityRef,
    structures: &[Placing],
) -> Option<([f64; 3], bool, bool, f64)> {
    if player.is_passenger(&*lv.host) == Some(true) {
        return None;
    }
    let at = player.position(&*lv.host)?;
    let [min, max] = player.bounding_box(&*lv.host)?;
    let bounds = [min[0], min[1], min[2], max[0], max[1], max[2]];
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
    let lift = near.iter().map(|s| s.contact_point_motion(at)[1]);
    let lift = lift.fold(0.0, f64::max);
    let held = !near.is_empty();
    Some((at, held, near.iter().any(|s| s.bears(bounds)), lift))
}

/// The footing `to`, `last` if there was one. Its collider is set anew where it goes: the game
/// carries a body by a collider's move.
fn put(lv: &mut ServerLevel<'_>, last: Option<EntityRef>, to: [f64; 6]) -> Option<EntityRef> {
    let [x, y, z, to_x, to_y, to_z] = to;
    let at = [(x + to_x) / 2.0, y, (z + to_z) / 2.0];
    let footing = match last.filter(|e| lv.host.entity(e.id()).is_some()) {
        Some(e) => {
            let _ = e.set_collider(&mut *lv.host, None);
            e.teleport_to(&mut *lv.host, at, None);
            e
        }
        None => {
            let spawn = EntitySpawn::new(SpawnBody::General);
            lv.level.spawn_entity(&mut *lv.host, FOOTING, at, &spawn)?
        }
    };
    let collider = Collider::new(vec![ColliderBox {
        min: [x - at[0], 0.0, z - at[2]],
        max: [to_x - at[0], to_y - y, to_z - at[2]],
    }]);
    if let Err(e) = footing.set_collider(&mut *lv.host, Some(collider)) {
        crate::create_log!("[create] a footing's collider was refused: {e:?}");
    }
    Some(footing)
}
