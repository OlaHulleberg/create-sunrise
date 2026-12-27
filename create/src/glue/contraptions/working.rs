//! What a funnel, a basin, a blaze burner and a sliding door do on a moving structure
//! (`FunnelMovementBehaviour`, `BasinMovementBehaviour`, `BlazeBurnerMovementBehaviour`,
//! `SlidingDoorMovementBehaviour`), as [`super::actors`] ticks them.

use super::actors::{self, Fill};
use crate::glue::items::filters;
use crate::glue::owned::LevelLists as _;
use crate::glue::packages::entity as package_entity;
use crate::glue::processing::basin;
use crate::glue::server::{ServerLevel, update_all};
use crate::glue::trains::{property, with_props};
use crate::platform::{Host, ItemStack, SoundSource};
use create_engine::actors::{Actor, Kind};
use create_engine::kinetics::Dir;
use create_engine::pos::saturating_add as add;

/// `FunnelMovementBehaviour.extract`: puts one item, or as many as a brass funnel is set to, down
/// at the funnel out of the structure's storage, where nothing lies yet.
pub(super) fn put_down(lv: &mut ServerLevel<'_>, key: [i32; 3], a: &Actor, pos: [i32; 3]) {
    let (Some(mut at), Kind::Funnel { brass, .. }) = (a.position, a.kind) else {
        return;
    };
    if a.facing != Dir::Down {
        at[1] -= 0.5;
    }
    let solid = |lv: &ServerLevel<'_>| {
        let state = lv.block_state(pos)?;
        Some(!lv.collision(state, pos).is_empty())
    };
    if solid(lv) != Some(false) {
        return;
    }
    let cell = at.map(f64::floor);
    if !lv.items_in(cell, cell.map(|v| v + 1.0)).is_empty() {
        return;
    }
    let filter = actors::riding_filter(lv, key, a.local);
    let setting = actors::riding_amount(lv.dim, key, a.local);
    let (amount, exact) = match (brass, setting.count) {
        (false, _) => (1, true),
        (true, 0) => (64, !setting.up_to),
        (true, n) => (u32::from(n), !setting.up_to),
    };
    let stack = actors::extract(&mut *lv.host, lv.dim, key, amount, exact, |host, s| {
        filters::passes(host, filter.as_ref(), s)
    });
    let Some(stack) = stack else {
        return;
    };
    lv.level.play_sound(
        &mut *lv.host,
        "minecraft:entity.item.pickup",
        super::center(pos),
        SoundSource::Blocks,
        1.0 / 16.0,
        0.1,
        None,
    );
    lv.drop_stack(at, [0.0; 3], stack, 5);
}

/// `FunnelMovementBehaviour.succ`: the items and packages in the block the funnel reaches, which
/// its filter passes, go into the structure's storage; what doesn't fit stays, and so does a
/// package that doesn't fit whole.
pub(super) fn pick_up(lv: &mut ServerLevel<'_>, key: [i32; 3], a: &Actor, pos: [i32; 3]) {
    let filter = actors::riding_filter(lv, key, a.local);
    let lo = pos.map(f64::from);
    let hi = lo.map(|v| v + 1.0);
    let passes = |host: &dyn Host, stack: &ItemStack| filters::passes(host, filter.as_ref(), stack);
    for d in lv.items_in(lo, hi) {
        if d.entity.is_alive(&*lv.host) != Some(true) || !passes(&*lv.host, &d.stack) {
            continue;
        }
        let rest = actors::store_as(lv, key, d.stack.clone(), Fill::Stacked);
        if rest.as_ref().map_or(0, ItemStack::count) != d.stack.count() {
            lv.set_dropped(&d, rest, d.velocity);
        }
    }
    for e in lv.level.entities_in(&*lv.host, lo, hi).unwrap_or_default() {
        if !package_entity::is_package(&*lv.host, e) || e.is_alive(&*lv.host) != Some(true) {
            continue;
        }
        let Some(package) = package_entity::box_of(&mut *lv.host, e) else {
            continue;
        };
        if passes(&*lv.host, &package)
            && actors::store_as(lv, key, package, Fill::Stacked).is_none()
        {
            e.discard(&mut *lv.host);
        }
    }
}

/// `BasinMovementBehaviour.dump`: the items of an upside down basin fall out of it.
pub(super) fn tip_out(lv: &mut ServerLevel<'_>, key: [i32; 3], a: &Actor) {
    let Some(at) = a.position else {
        return;
    };
    let down = create_engine::actors::turn_all([0.0, 1.0, 0.0], &a.turns).map(|v| v * 0.05);
    for stack in actors::take_held(lv.dim, key, a.local, basin::ITEMS_KEY) {
        lv.drop_stack(at, down, stack, 0);
    }
}

static LARGE_SMOKE: std::sync::OnceLock<crate::platform::ParticleKey> = std::sync::OnceLock::new();

pub(super) fn register(r: &mut dyn crate::platform::Registrar) {
    let _ = LARGE_SMOKE.set(r.particle_key("minecraft:large_smoke"));
}

/// `BlazeBurnerMovementBehaviour.tick`: a puff over a burner one tick in three. Create adds it on
/// each client; here the structure moves on the server, which sends it to the players near.
pub(super) fn burner_smoke(lv: &mut ServerLevel<'_>, at: [f64; 3]) {
    let Some(&key) = LARGE_SMOKE.get() else {
        return;
    };
    if lv.random_float() >= 1.0 / 3.0 {
        return;
    }
    let mut side = || (f64::from(lv.random_float()) - 0.5) * 0.25;
    let (dx, dz) = (side(), side());
    let options = crate::platform::ParticleOptions::simple(key);
    let _ = lv.level.send_particles(
        &mut *lv.host,
        &options,
        None,
        [at[0] + dx, at[1], at[2] + dz],
        [0.0; 3],
        1.0,
        0,
    );
}

/// `SlidingDoorMovementBehaviour.tickOpen` of a door that is open and may not be: both its halves
/// shut, and so does the door in the world it faces out to.
pub(super) fn shut(lv: &mut ServerLevel<'_>, key: [i32; 3], a: &Actor) {
    let is_open = |host: &dyn Host, state| property(host, state, "open").as_deref() == Some("true");
    let Some(state) = actors::riding_block(lv.dim, key, a.local) else {
        return;
    };
    if !is_open(&*lv.host, state) {
        return;
    }
    let other = match property(&*lv.host, state, "half").as_deref() {
        Some("lower") => Some([0, 1, 0]),
        Some("upper") => Some([0, -1, 0]),
        _ => None,
    };
    let halves = [Some(a.local), other.map(|o| add(a.local, o))];
    for local in halves.into_iter().flatten() {
        let half = actors::riding_block(lv.dim, key, local);
        let Some(half) = half.filter(|s| s.block() == state.block() && is_open(&*lv.host, *s))
        else {
            continue;
        };
        let shut = with_props(&*lv.host, half, &[("open", "false")]).unwrap_or(half);
        // An addon's door may have no `visible`.
        let shut = with_props(&*lv.host, shut, &[("visible", "true")]).unwrap_or(shut);
        actors::set_riding_block(lv, key, local, shut);
    }
    let Some(at) = a.position else {
        return;
    };
    let blocks = actors::riding_offsets(lv.dim, key);
    let swept = actors::swept_axis(lv, key);
    let out = create_engine::actors::door_outward(a.facing, a.local, &blocks, swept);
    let out = create_engine::actors::posed_facing(out, &a.turns);
    let front = add(at.map(|v| v.floor() as i32), out.offset());
    let Some(standing) = lv.block_state(front) else {
        return;
    };
    let faces = property(&*lv.host, standing, "facing").and_then(|f| super::dir_of(&f));
    if lv.block_name(front).is_some_and(|n| n.ends_with("_door"))
        && faces.is_some_and(|f| f.axis() == out.axis())
        && is_open(&*lv.host, standing)
    {
        lv.set_property(front, "open", "false", update_all());
    }
}
