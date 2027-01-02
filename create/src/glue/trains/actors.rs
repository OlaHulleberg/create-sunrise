//! The actors trains carry (`CarriageContraptionEntity.tickActors`): drills, saws, harvesters,
//! ploughs, rollers, deployers and contacts on a carriage work where the carriage is each tick
//! (`contraptions::actors::tick_posed_actors`, posed by the carriage's frame as its blocks are
//! drawn), while the chunk under it is loaded (Create's carriage entity is there only then);
//! what they collect goes into the carriage's storage. A carriage an actor stalls holds its
//! train (`Carriage.stalled`, `Train.speedBeforeStall`). Each carriage's actors are made again
//! from its blocks when the world loads, as a carriage entity's contraption is.

use super::super::server::ServerLevel;
use super::super::world::with_world;
use crate::glue::config;
use crate::glue::contraptions::{actors, colliders, contacts, footing, rejoin};
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::platform::ServerHost;
use create_engine::actors::{Carried, Context, Kind, SPARE_TICKS};
use create_engine::collider;
use create_engine::train_controls::Frame;
use std::cell::RefCell;
use std::collections::HashMap;

/// A carriage's pivot last tick, the entities its blocks met then, and those near it that stood on
/// the ground then with whether they rode the train, and the ticks for which it runs over nobody yet
/// (`nonDamageTicks`).
type Touching = ([f64; 3], Vec<u32>, HashMap<u32, bool>, u8);

thread_local! {
    /// Each carriage's actors (`MovementContext`s), by level, train and carriage.
    static CARRIED: RefCell<HashMap<(usize, u32, usize), Carried>> = RefCell::new(HashMap::new());
    /// Each carriage's pivot last tick, the entities touching it then (`collidingEntities`) and
    /// those near it that stood on the ground then, for its motion and its run-over damage.
    static LAST: RefCell<HashMap<(usize, u32, usize), Touching>> = RefCell::new(HashMap::new());
    /// The carriages whose actors let go in their level's next tick.
    static LET_GO: RefCell<Vec<(usize, u32, usize)>> = const { RefCell::new(Vec::new()) };
}

/// The world closed.
pub fn forget() {
    CARRIED.with_borrow_mut(HashMap::clear);
    LAST.with_borrow_mut(HashMap::clear);
    LET_GO.take();
}

/// Whether an actor of carriage `car` of train `train` holds it in level `dim`.
pub fn stalled(dim: usize, train: u32, car: usize) -> bool {
    CARRIED.with_borrow(|m| m.get(&(dim, train, car)).is_some_and(|c| c.stalled))
}

/// After the trains moved: each loaded carriage's actors tick where it is now; a train whose
/// carriage an actor stalls stands still on its next tick.
pub fn tick(lv: &mut ServerLevel<'_>) {
    let_go(lv);
    let dim = lv.dim;
    let mut hashes = Vec::new();
    let poses: Vec<(u32, usize, Frame)> = with_world(|w| {
        let r = &w.railway;
        let g = &r.net.graph;
        let mut out = Vec::new();
        for t in r.present_in(dim) {
            for c in 0..t.train.carriages.len().min(t.cars.len()) {
                let Some((pivot, front)) = t.train.level_pose(g, c, dim, t.heading) else {
                    continue;
                };
                out.push((t.id, c, Frame::new(pivot, front, t.heading)));
                hashes.push(colliders::blocks_hash(&t.cars[c]));
            }
        }
        out
    })
    .unwrap_or_default();
    for ((train, car, frame), hash) in poses.iter().zip(hashes) {
        if !lv.is_loaded(frame.pivot.map(|v| v.floor() as i32)) {
            continue;
        }
        let (centre, turns) = frame.actor_pose();
        let pose = create_engine::collider::Pose { centre, turns };
        let owner = colliders::Owner::Carriage(*train, *car);
        let carrier = colliders::Carrier::Own(colliders::CARRIAGE);
        let blocks = || {
            with_world(|w| {
                let t = w.railway.trains.iter().find(|t| t.id == *train)?;
                t.cars.get(*car).cloned()
            })
            .flatten()
            .unwrap_or_default()
        };
        colliders::place(lv, owner, carrier, pose, hash, blocks, super::car_state);
        super::structure_renderer::sync(lv, *train, *car, hash, blocks);
    }
    super::structure_renderer::prune(dim, |t, c| poses.iter().any(|p| (p.0, p.1) == (t, c)));
    super::structure_renderer::set_shown(dim);
    let here =
        |lv: &ServerLevel<'_>, frame: &Frame| lv.is_loaded(frame.pivot.map(|v| v.floor() as i32));
    let mut gone: Vec<((usize, u32, usize), Carried)> = CARRIED.with_borrow_mut(|m| {
        let stays = |k: &(usize, u32, usize)| {
            let pose = poses.iter().find(|(t, c, _)| (*t, *c) == (k.1, k.2));
            k.0 != dim || pose.is_some_and(|p| here(lv, &p.2))
        };
        m.extract_if(|k, _| !stays(k)).collect()
    });
    gone.sort_unstable_by_key(|g| g.0);
    for ((_, train, car), mut carried) in gone {
        leave(lv, train, car, &mut carried);
    }
    LAST.with_borrow_mut(|m| {
        m.retain(|k, _| k.0 != dim || poses.iter().any(|(t, c, _)| (*t, *c) == (k.1, k.2)));
    });
    for (train, car, frame) in &poses {
        let shape = colliders::shape(dim, colliders::Owner::Carriage(*train, *car));
        run_over(lv, *train, *car, frame, &shape.unwrap_or_default());
    }
    if poses.is_empty() {
        return;
    }
    let mut stalled: HashMap<u32, bool> = HashMap::new();
    for (train, car, frame) in poses {
        if !here(lv, &frame) {
            continue;
        }
        hum(lv, colliders::Owner::Carriage(train, car), frame.anchor());
        let key = (dim, train, car);
        let mut carried = match CARRIED.with_borrow_mut(|m| m.remove(&key)) {
            Some(c) => c,
            None => {
                let blocks = with_world(|w| {
                    let t = w.railway.trains.iter().find(|t| t.id == train)?;
                    t.cars.get(car).cloned()
                })
                .flatten()
                .unwrap_or_default();
                let found = carriage_actors(&*lv.host, train, car, &blocks);
                super::cargo::keep_contexts(super::cargo::key(train, car), Vec::new());
                found
            }
        };
        if carried.actors.is_empty() {
            CARRIED.with_borrow_mut(|m| m.insert(key, carried));
            continue;
        }
        let (at, turns) = frame.actor_pose();
        let storage = super::cargo::key(train, car);
        let carrier = create_engine::deployer::Carrier::Carriage {
            heading: frame.heading,
        };
        let s = actors::on_vehicle(&[], carrier, || {
            actors::tick_posed_actors(lv, storage, &mut carried, at, &turns)
        });
        carried.stalled = s;
        *stalled.entry(train).or_default() |= s;
        CARRIED.with_borrow_mut(|m| m.insert(key, carried));
    }
    with_world(|w| {
        for t in &mut w.railway.trains {
            if let Some(&s) = stalled.get(&t.id) {
                t.train.stalled = s;
            }
        }
    });
}

/// A carriage is heard by sculk sensors and wardens, standing too
/// (`CarriageContraptionEntity.tickContraption`).
fn hum(lv: &mut ServerLevel<'_>, carriage: colliders::Owner, at: [f64; 3]) {
    let Some(entity) = colliders::carrier(lv.dim, carriage) else {
        return;
    };
    let context = crate::platform::GameEventContext {
        source_entity: Some(entity),
        affected_state: None,
    };
    (lv.level).game_event(&mut *lv.host, "minecraft:resonate_8", at, context);
}

/// The actors of the trains in level `lv` whose stall was cancelled let go.
fn let_go(lv: &mut ServerLevel<'_>) {
    let trains = with_world(|w| std::mem::take(&mut w.railway.unstalled)).unwrap_or_default();
    let mut keys = LET_GO.take();
    if !trains.is_empty() {
        CARRIED.with_borrow(|m| keys.extend(m.keys().filter(|k| trains.contains(&k.1))));
    }
    let (mut here, elsewhere) = keys.into_iter().partition::<Vec<_>, _>(|k| k.0 == lv.dim);
    LET_GO.set(elsewhere);
    here.sort_unstable();
    here.dedup();
    for (dim, train, car) in here {
        let Some(mut carried) = CARRIED.with_borrow_mut(|m| m.remove(&(dim, train, car))) else {
            continue;
        };
        actors::cancel_stall(lv, super::cargo::key(train, car), &mut carried);
        CARRIED.with_borrow_mut(|m| m.insert((dim, train, car), carried));
    }
}

/// `Carriage.removeAndSaveEntity`: carriage `car` of train `train` left level `lv`, or the chunk
/// under it isn't loaded: its actors are kept as they are, and stop.
fn leave(lv: &mut ServerLevel<'_>, train: u32, car: usize, carried: &mut Carried) {
    let key = super::cargo::key(train, car);
    if with_world(|w| w.railway.trains.iter().any(|t| t.id == train)) == Some(true) {
        super::cargo::keep_contexts(key, contexts(carried));
        super::railway_data::mark_unsaved();
    }
    actors::stop(lv, key, carried);
}

fn contexts(carried: &Carried) -> Vec<([i32; 3], Context)> {
    let now = carried.actors.iter().map(|a| (a.local, a.context()));
    now.filter(|(_, c)| *c != Context::default()).collect()
}

/// What the actors of carriage `car` of train `train` are in the middle of, where it ticks.
pub(super) fn contexts_now(train: u32, car: usize) -> Option<Vec<([i32; 3], Context)>> {
    CARRIED.with_borrow(|m| {
        let mut levels = 0..crate::glue::world::level_count();
        levels.find_map(|dim| m.get(&(dim, train, car)).map(contexts))
    })
}

/// Carriage `car` of train `train`'s actors found again from its `blocks`, with the contraption
/// controls it carries (`cargo`'s extras) turning their kinds off (`startMoving`). A carriage's
/// interfaces never stall it (`onCarriage`): `cargo` runs them. Its bells never ring
/// (`BellMovementBehaviour.isActive`), and `doors` moves its sliding doors. No bearing on it keeps
/// anything upright (`CarriageContraption.canBeStabilized`).
fn carriage_actors(
    host: &dyn crate::platform::Host,
    train: u32,
    car: usize,
    blocks: &[([i32; 3], u32)],
) -> Carried {
    let found = actors::structure_actors(host, blocks, super::car_state);
    let mut carried = super::cargo::with_extras(super::cargo::key(train, car), found);
    let elsewhere = |k| {
        matches!(
            k,
            Kind::Interface { .. } | Kind::Bell(_) | Kind::Door | Kind::Bearing
        )
    };
    carried.actors.retain(|a| !elsewhere(a.kind));
    for a in &mut carried.actors {
        a.carriage = true;
    }
    carried.spare_ticks = SPARE_TICKS;
    carried
}

/// What clients draw carriage `car` of train `train`'s actors by (`actor_draw::carriage_rows`).
pub(super) fn client_rows(
    lv: &ServerLevel<'_>,
    train: u32,
    car: usize,
) -> (&'static str, crate::platform::Tag) {
    let key = super::cargo::key(train, car);
    CARRIED.with_borrow(|m| {
        let found;
        let carried = match m.get(&(lv.dim, train, car)) {
            Some(carried) => carried,
            None => {
                let blocks = super::carriage_blocks(train, car).unwrap_or_default();
                found = carriage_actors(&*lv.host, train, car, &blocks);
                &found
            }
        };
        crate::glue::contraptions::actor_draw::carriage_rows(lv.dim, key, carried)
    })
}

/// What the carriage kept under `key` carries in level `lv`, taken out to be changed, and where
/// each of its blocks is now; put back with [`put_carriage_carried`].
pub(crate) fn take_carriage_carried(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
) -> Option<(Carried, actors::Place)> {
    let (train, car) = super::carriage_of(key)?;
    let blocks = super::carriage_blocks(train, car)?;
    let frame = super::controls::frame(lv.dim, train, u16::try_from(car).ok()?)?;
    let carried = CARRIED
        .with_borrow_mut(|m| m.remove(&(lv.dim, train, car)))
        .unwrap_or_else(|| carriage_actors(&*lv.host, train, car, &blocks));
    let place = move |o: [i32; 3]| {
        frame
            .to_world(o.map(|v| f64::from(v) + 0.5))
            .map(|v| v.floor() as i32)
    };
    Some((carried, Box::new(place)))
}

pub(crate) fn put_carriage_carried(lv: &mut ServerLevel<'_>, key: [i32; 3], carried: Carried) {
    let Some((train, car)) = super::carriage_of(key) else {
        return;
    };
    super::cargo::set_disabled(lv.dim, key, carried.disabled.clone());
    CARRIED.with_borrow_mut(|m| m.insert((lv.dim, train, car), carried));
}

/// The items that turn off the blocks of the carriage kept under `key` (`canBeDisabledVia`), its
/// interfaces and sliding doors among them, which `cargo` and `doors` run. None for a key that is
/// no carriage's.
pub(crate) fn carriage_kinds(
    host: &dyn crate::platform::Host,
    key: [i32; 3],
) -> Option<Vec<String>> {
    let (train, car) = super::carriage_of(key)?;
    let blocks = super::carriage_blocks(train, car)?;
    let actors = actors::structure_actors(host, &blocks, super::car_state).actors;
    let kinds = actors.iter().filter(|a| a.controllable());
    Some(kinds.map(|a| a.disabled_via().to_owned()).collect())
}

/// `ContraptionControlsMovingInteraction` for controls on the carriage kept under `key`, which
/// turned `filter`'s actors off (`disable`) or on there in level `lv`: so do the carriage's in
/// any other level it is in, and for a door every carriage's of the train. Create only tells the
/// other carriages' clients that the door is off; here their own controls know it too.
pub(crate) fn carriage_switched(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    filter: &create_engine::actors::Filter,
    disable: bool,
) {
    let Some((train, car)) = super::carriage_of(key) else {
        return;
    };
    let doors = filter.as_ref().is_some_and(|f| {
        crate::glue::processing::stacks::item_tagged(&*lv.host, f.id(), "minecraft:doors")
    });
    let cars = with_world(|w| {
        let t = w.railway.trains.iter().find(|t| t.id == train)?;
        Some(t.cars.len())
    });
    for c in 0..cars.flatten().unwrap_or(0) {
        if c != car && !doors {
            continue;
        }
        let key = super::cargo::key(train, c);
        let mut off = super::cargo::disabled(key);
        if create_engine::actors::stays_disabled(&off, filter) != disable {
            let kinds = carriage_kinds(&*lv.host, key).unwrap_or_default();
            let kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
            create_engine::actors::toggle(&mut off, filter, &kinds);
            super::cargo::set_disabled(lv.dim, key, off.clone());
        }
        let levels: Vec<usize> = CARRIED.with_borrow(|m| {
            let of = m.keys().filter(|k| (k.1, k.2) == (train, c));
            of.map(|k| k.0)
                .filter(|dim| (*dim, c) != (lv.dim, car))
                .collect()
        });
        for dim in levels {
            let Some(id) = crate::glue::world::level_id(dim) else {
                continue;
            };
            let Some(mut at) = ServerLevel::new(&mut *lv.host, &id) else {
                continue;
            };
            let Some(mut carried) = CARRIED.with_borrow_mut(|m| m.remove(&(dim, train, c))) else {
                continue;
            };
            carried.disabled.clone_from(&off);
            let stopped = actors::set_actors_active(&mut at, key, &mut carried, filter, !disable);
            CARRIED.with_borrow_mut(|m| m.insert((dim, train, c), carried));
            stopped(&mut at);
        }
    }
}

/// Train `train` was put elsewhere: the way there hits nobody (`nonDamageTicks`,
/// `TrainRelocationPacket.java:74`).
pub fn relocated(train: u32) {
    LAST.with_borrow_mut(|m| m.retain(|k, _| k.1 != train));
    CARRIED.with_borrow_mut(|m| {
        for (_, c) in m.iter_mut().filter(|(k, _)| k.1 == train) {
            c.spare_ticks = SPARE_TICKS;
        }
    });
}

/// Train `train` comes apart: its actors stop, in every level it was ticked in
/// (`Contraption.stop`: their cracks go, deployers let go of what they broke).
/// What its addons' actors change of `cars`, its carriages' blocks, lands.
pub fn disassembled(lv: &mut ServerLevel<'_>, train: u32, cars: &mut [Vec<([i32; 3], u32)>]) {
    let list: Vec<((usize, u32, usize), Carried)> = CARRIED.with_borrow_mut(|m| {
        let keys: Vec<_> = m.keys().filter(|k| k.1 == train).copied().collect();
        keys.into_iter()
            .filter_map(|k| m.remove(&k).map(|c| (k, c)))
            .collect()
    });
    for ((_, t, c), mut carried) in list {
        let key = super::cargo::key(t, c);
        match cars.get_mut(c) {
            Some(blocks) => drop(actors::stop_with(lv, key, blocks, &mut carried)),
            None => actors::stop(lv, key, &mut carried),
        }
    }
}

/// Train `train` goes with its carriages: their actors stop in each level they worked in.
pub fn removed(host: &mut dyn ServerHost, train: u32) {
    let list: Vec<((usize, u32, usize), Carried)> =
        CARRIED.with_borrow_mut(|m| m.extract_if(|k, _| k.1 == train).collect());
    for ((dim, t, c), mut carried) in list {
        if let Some(id) = crate::glue::world::level_id(dim)
            && let Some(mut at) = ServerLevel::new(&mut *host, &id)
        {
            actors::stop(&mut at, super::cargo::key(t, c), &mut carried);
        }
    }
    relocated(train);
}

/// `ContraptionCollider.handleDamageFromTrain` for carriage `car` of `train`, posed `frame`, its
/// blocks' collision shapes joined in `shape`:
/// an entity on the ground the carriage's blocks newly meet while it moves faster than 0.35
/// blocks a tick (and faster than the entity, by as much) is hurt by 16 times that difference
/// (twice for a monster; not a creative or spectating player), with a critical hit's sound, and
/// thrown along the carriage's way and up; one it kills gives the driver `TRAIN_ROADKILL`.
/// Hurts with Create's `run_over` damage type. One that rides any carriage of the train is spared
/// (`EntityContraptionInteractionMixin`'s `ContraptionGrounded`), and a player on it lately until
/// they stand on the level's ground ([`footing::rides`]), or as long as their client has them on it
/// ([`rejoin::says_on`]). So is a rider taken across a portal, who
/// waits on the track for their seat ([`super::riding::crosses`]).
fn run_over(
    lv: &mut ServerLevel<'_>,
    train: u32,
    car: usize,
    frame: &Frame,
    shape: &contacts::Shape,
) {
    let dim = lv.dim;
    let key = (dim, train, car);
    let new = (frame.pivot, Vec::new(), HashMap::new(), SPARE_TICKS);
    let (last, touching, grounded, spares) =
        LAST.with_borrow(|m| m.get(&key).cloned()).unwrap_or(new);
    let spares = spares.saturating_sub(1);
    let motion: [f64; 3] = std::array::from_fn(|i| frame.pivot[i] - last[i]);
    let speed = (motion[0] * motion[0] + motion[1] * motion[1] + motion[2] * motion[2]).sqrt();
    let mut now_touching = Vec::new();
    let mut now_grounded = HashMap::new();
    if spares == 0 && speed > 0.35 && config::rules().trains_cause_damage {
        let (blocks, cars, name) = with_world(|w| {
            let t = w.railway.trains.iter().find(|t| t.id == train)?;
            Some((t.cars.get(car).cloned()?, t.cars.len(), t.name.clone()))
        })
        .flatten()
        .unwrap_or_default();
        let carriers: Vec<_> = (0..cars)
            .filter_map(|c| colliders::carrier(dim, colliders::Owner::Carriage(train, c)))
            .collect();
        let solid: std::collections::HashSet<[i32; 3]> = blocks.iter().map(|(o, _)| *o).collect();
        // The carriage's box in the world, from its blocks' corners.
        let mut lo = [f64::MAX; 3];
        let mut hi = [f64::MIN; 3];
        for o in &solid {
            for c in 0..8 {
                let corner = [
                    f64::from(o[0] + (c & 1)),
                    f64::from(o[1] + ((c >> 1) & 1)),
                    f64::from(o[2] + ((c >> 2) & 1)),
                ];
                let w = frame.to_world(corner);
                for i in 0..3 {
                    lo[i] = lo[i].min(w[i]);
                    hi[i] = hi[i].max(w[i]);
                }
            }
        }
        let found = if solid.is_empty() {
            Vec::new()
        } else {
            // `bounds.inflate(2)`.
            lv.level
                .entities_in(&*lv.host, lo.map(|v| v - 2.0), hi.map(|v| v + 2.0))
                .unwrap_or_default()
        };
        // The world's axes as the carriage has them.
        let middle = frame.to_local(frame.pivot);
        let axes = [0, 1, 2].map(|axis| {
            let mut to = frame.pivot;
            to[axis] += 1.0;
            let to = frame.to_local(to);
            [0, 1, 2].map(|i| to[i] - middle[i])
        });
        for e in found {
            let host: &dyn crate::platform::Host = &*lv.host;
            if lv.host.item_entity(e).is_some() || lv.host.living(e).is_none() {
                continue;
            }
            // `canCollideWith`: nothing that rides, the carriage's own passengers first of all.
            if e.is_passenger(host) == Some(true) {
                continue;
            }
            let Some([emin, emax]) = e.bounding_box(host) else {
                continue;
            };
            // Its box, or where that was a carriage's move ago, inside one of the carriage's
            // blocks' shapes (`getCollisionShape`): a client has already pushed its player out of
            // them, ahead of the carriage. Its feet may be on one.
            let bottom = [emin[0], emin[1] + 0.05, emin[2]];
            let half = [0, 1, 2].map(|i| (emax[i] - bottom[i]) / 2.0);
            let meets = [0.0, 0.5, 1.0].iter().any(|k| {
                let middle = [0, 1, 2].map(|i| bottom[i] + half[i] - motion[i] * k);
                let middle = frame.to_local(middle);
                let place = [0, 1, 2].map(|i| middle[i] - 0.5 + shape.shift[i]);
                collider::meets(&shape.boxes, place, half, axes)
            });
            let on_ground = e.on_ground(host) == Some(true);
            let rides = carriers.iter().any(|c| contacts::rides(dim, *c, e))
                || footing::rides(dim, e.id())
                || e.uuid(&mut *lv.host)
                    .is_some_and(|u| carriers.iter().any(|c| rejoin::says_on(u, c.id())));
            let before = grounded.get(&e.id()).copied();
            if on_ground {
                now_grounded.insert(e.id(), rides);
            }
            if !meets {
                continue;
            }
            if touching.contains(&e.id()) {
                now_touching.push(e.id());
                continue;
            }
            // A player's is what their client last said, maybe from after the carriage met them.
            // Who jumped off ahead of it is hurt as they land. Who stood in its way is hurt though
            // their client has them on it by now (`registerColliding` comes after the damage).
            if !(on_ground || before.is_some())
                || rides && before != Some(false)
                || super::riding::crosses(lv, train, e)
            {
                continue;
            }
            now_touching.push(e.id());
            let player = e
                .kind(&*lv.host)
                .is_some_and(|k| k.name(&*lv.host) == "minecraft:player");
            let mut v = e.delta_movement(&*lv.host).unwrap_or_default();
            if player {
                v = create_engine::trains::unpushed(v, motion);
            }
            let diff: [f64; 3] = std::array::from_fn(|i| motion[i] - v[i]);
            let mut damage = (diff[0] * diff[0] + diff[1] * diff[1] + diff[2] * diff[2]).sqrt();
            if damage <= 0.35 {
                continue;
            }
            if player
                && let Some(p) = e.uuid(&mut *lv.host).and_then(|u| lv.host.player(u))
                && (crate::glue::items::creative(&*lv.host, p)
                    || e.spectator(&*lv.host) == Some(true))
            {
                continue;
            }
            if e.classification(&*lv.host) == Some(crate::platform::MobCategory::Monster) {
                damage *= 2.0;
            }
            let amount = (damage * 16.0).floor() as f32;
            // The death message names the carriage, which goes by its train's name.
            let by = colliders::carrier(dim, colliders::Owner::Carriage(train, car));
            if let Some(by) = by {
                let _ = by.set_custom_name(lv.host, Some(super::status::train_name(&name)));
            }
            let _ = e.hurt(&mut *lv.host, "create:run_over", amount, by, by);
            let at = e.position(&*lv.host).unwrap_or(frame.pivot);
            let _ = lv.level.play_sound(
                &mut *lv.host,
                "minecraft:entity.player.attack.crit",
                at,
                crate::platform::SoundSource::Neutral,
                1.0,
                0.75,
                None,
            );
            // `entity.setDeltaMovement(entityMotion)` and `hurtMarked`: the motion is set, no longer
            // than 3.
            let thrown = create_engine::trains::run_over_motion(v, motion, damage);
            let _ = e.set_delta_movement(&mut *lv.host, thrown);
            let _ = e.sync_velocity(&mut *lv.host);
            let dead = lv
                .host
                .living(e)
                .is_some_and(|l| l.alive(&*lv.host) != Some(true));
            // A player is hurt by their own client's word (`TrainCollisionPacket`), which gives none.
            if dead
                && !player
                && let Some(p) =
                    super::controls::driver_of(train, car).and_then(|driver| lv.host.player(driver))
            {
                crate::glue::advancements::award(&mut *lv.host, p, "train_roadkill");
            }
        }
    }
    LAST.with_borrow_mut(|m| m.insert(key, (frame.pivot, now_touching, now_grounded, spares)));
}

#[cfg(test)]
mod tests {
    use super::super::test_server::{
        CONTROLS, ITEM_DISPLAY, ROLLER, STONE, TestServer, isolated_assembly,
    };
    use super::*;
    use crate::glue::contraptions::num;
    use crate::glue::world::with_test_world;
    use crate::platform::prelude::{PlayersHost as _, PlayersServerHost as _};
    use create_engine::actors::{Controls, Kind};
    use create_engine::collider::Pose;

    /// The boxes `boxes` of a carriage's blocks, in their own space, as its colliders hold them.
    fn shape_of(boxes: &[[f64; 6]]) -> contacts::Shape {
        let boxes = boxes.iter().map(|b| b.map(|v| v - 0.5)).collect();
        contacts::Shape::new(boxes, [0.0; 3], HashMap::new(), HashMap::new())
    }

    /// Who carriage `car` of `train`, all of whole blocks, runs over at `frame`.
    fn pass(lv: &mut ServerLevel<'_>, train: u32, car: usize, frame: &Frame) {
        let blocks = with_world(|w| w.railway.trains[0].cars[car].clone()).unwrap();
        let cells = blocks.iter().map(|(o, _)| o.map(f64::from));
        let whole: Vec<_> = cells
            .map(|[x, y, z]| [x, y, z, x + 1.0, y + 1.0, z + 1.0])
            .collect();
        over(lv, train, car, frame, &shape_of(&whole));
    }

    /// Who the carriage of `shape` runs over at `frame`. It stood at the first for ten ticks.
    fn over(
        lv: &mut ServerLevel<'_>,
        train: u32,
        car: usize,
        frame: &Frame,
        shape: &contacts::Shape,
    ) {
        let new = LAST.with_borrow(|m| !m.contains_key(&(lv.dim, train, car)));
        for _ in 0..if new { SPARE_TICKS } else { 1 } {
            run_over(lv, train, car, frame, shape);
        }
    }

    #[test]
    fn a_train_hits_with_its_blocks_shapes() {
        isolated_assembly(
            "glue::trains::actors::tests::a_train_hits_with_its_blocks_shapes",
            || {
                // Who stands in the cell of a carriage's one block of the shape `boxes`, `beside`
                // its middle, as the carriage runs aslant.
                let hurt = |boxes: &[[f64; 6]], beside: f64| {
                    let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                    let id = super::super::riding::tests::one_car_train(&mut world);
                    let stone = num(s.state(STONE));
                    world.railway.trains[0].cars = vec![vec![([0, 1, 0], stone)]];
                    let way = [0.5f64.sqrt(), 0.0, 0.5f64.sqrt()];
                    let at =
                        |x: f64| Frame::new([20.0 + way[0] * x, 65.0, way[2] * x], way, [1, 0]);
                    let mut spot = at(1.0).to_world([0.5, 1.2, 0.5]);
                    spot[0] += way[0] * beside;
                    spot[2] -= way[2] * beside;
                    s.fake.join(1, 101);
                    s.standing.push((1, spot));
                    s.in_reach = vec![s.player(1).unwrap().entity()];
                    let shape = shape_of(boxes);
                    with_test_world(world, || {
                        over(&mut s.level(), id, 0, &at(0.0), &shape);
                        over(&mut s.level(), id, 0, &at(1.0), &shape);
                    });
                    forget();
                    s.hurts.len()
                };
                let whole = [[0.0, 1.0, 0.0, 1.0, 2.0, 1.0]];
                assert_eq!(hurt(&whole, 0.0), 1);
                assert_eq!(hurt(&[], 0.0), 0, "nothing to hit");
                // A pane along its side, the other side of it from where they stand.
                let pane = |z: f64| [[0.0, 1.0, z, 1.0, 2.0, z + 0.1]];
                let sides = [hurt(&pane(0.0), 0.35), hurt(&pane(0.9), 0.35)];
                assert_eq!(sides[0] + sides[1], 1, "one of the two sides");
                assert_eq!(hurt(&whole, 0.85), 1);
                assert_eq!(hurt(&whole, 1.0), 0, "beside it");
            },
        );
    }

    /// A client that pushes its player has them on the carriage at once.
    #[test]
    fn a_train_hits_who_is_on_it_only_since_it_met_them() {
        isolated_assembly(
            "glue::trains::actors::tests::a_train_hits_who_is_on_it_only_since_it_met_them",
            || {
                let hurt = |rode_before: bool| {
                    let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                    let id = super::super::riding::tests::one_car_train(&mut world);
                    let stone = num(s.state(STONE));
                    world.railway.trains[0].cars = vec![vec![([0, 1, 0], stone)]];
                    let at = |x: f64| Frame::new([20.0 + x, 65.0, 0.0], [1.0, 0.0, 0.0], [1, 0]);
                    let slab = shape_of(&[[0.0, 1.0, 0.0, 1.0, 1.5, 1.0]]);
                    s.fake.join(1, 101);
                    s.standing.push((1, at(1.0).to_world([0.5, 1.0, 0.5])));
                    s.in_reach = vec![s.player(1).unwrap().entity()];
                    with_test_world(world, || {
                        if rode_before {
                            footing::rode(0, 101);
                        }
                        over(&mut s.level(), id, 0, &at(-2.0), &slab);
                        over(&mut s.level(), id, 0, &at(-1.0), &slab);
                        footing::rode(0, 101);
                        over(&mut s.level(), id, 0, &at(1.0), &slab);
                    });
                    forget();
                    s.hurts.len()
                };
                assert_eq!([hurt(false), hurt(true)], [1, 0]);
            },
        );
    }

    #[test]
    fn carriage_actors_are_turned_off_by_the_controls_it_carries() {
        isolated_assembly(
            "glue::trains::actors::tests::carriage_actors_are_turned_off_by_the_controls_it_carries",
            || {
                let (train, car, origin) = (7, 1, [10, 64, 20]);
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let roller = Some(Kind::Roller.item().into());
                s.place([11, 64, 20], CONTROLS);
                world.dims[0].controls.insert(
                    [11, 64, 20],
                    Controls {
                        filter: roller,
                        disabled: true,
                        powered: false,
                    },
                );
                let blocks = [
                    ([0, 0, 0], num(s.state(ROLLER))),
                    ([1, 0, 0], num(s.state(CONTROLS))),
                ];
                with_test_world(world, || {
                    let mut lv = s.level();
                    let enabled = |lv: &ServerLevel<'_>| {
                        let carried = carriage_actors(&*lv.host, train, car, &blocks);
                        assert_eq!(carried.actors.len(), 1);
                        carried.actors[0].disabled
                    };
                    assert!(!enabled(&lv));

                    super::super::cargo::carry(&mut lv, train, car, origin, &blocks);
                    assert!(enabled(&lv));
                    // Ticks only read the extras: the next carriage rebuild still has them.
                    assert!(enabled(&lv));
                    super::super::cargo::forget();
                    assert!(!enabled(&lv));
                });
            },
        );
    }

    /// A train of four carriages at 0.8 blocks a tick in single player, and who stands at the rear
    /// end of the second, where the third reaches: who is hurt. They rode for `ticks`, as told by
    /// `footing` or by the carriage's contacts; they `hop` off ahead of the third at the end.
    fn hurt_by_the_next_carriage(ticks: u32, footing: bool, hop: bool) -> bool {
        use crate::glue::contraptions::contacts::{Placing, Shape};
        let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
        let id = super::super::riding::tests::one_car_train(&mut world);
        let stone = num(s.state(STONE));
        world.railway.trains[0].cars = vec![vec![([0, 0, 0], stone), ([0, 1, 0], stone)]; 4];
        s.fake.join(1, 101);
        let rider = s.player(1).unwrap().entity();
        s.standing.push((1, [0.0; 3]));
        s.online = vec![1];
        s.in_reach = vec![rider];
        with_test_world(world, || {
            let owner = colliders::Owner::Carriage(id, 1);
            let pose = create_engine::collider::Pose::translated([0, 0, 0].map(f64::from));
            let carrier = colliders::Carrier::Own(colliders::CARRIAGE);
            let none = Vec::new;
            colliders::place(&mut s.level(), owner, carrier, pose, 0, none, |_| None);
            let carrier = colliders::carrier(0, owner).unwrap();
            let floor = vec![[-4.0, -0.5, -1.5, 4.0, 0.5, 1.5]];
            let shape = Shape::new(floor, [0.0; 3], HashMap::new(), HashMap::new());
            let shape = std::sync::Arc::new(shape);
            let turn = [0.0, 0.0, 0.0, 1.0];
            let at = |tick: u32| [f64::from(tick) * 0.8, 65.5, 0.5];
            let next = |tick: u32| {
                let [x, y, z] = at(tick);
                Frame::new([x - 4.3, y - 0.5, z], [1.0, 0.0, 0.0], [1, 0])
            };
            for tick in 1..=ticks {
                let [x, y, z] = at(tick);
                s.standing[0].1 = [x - 3.8, y + 0.5, z];
                // A client tells of the carriage's motion too; a mob only falls.
                s.velocity = if footing {
                    [0.8, 0.0, 0.0]
                } else {
                    [0.0, -0.08, 0.0]
                };
                let placing = [Placing {
                    carrier,
                    shape: shape.clone(),
                    at: at(tick),
                    rotation: turn,
                    before: (at(tick - 1), turn),
                    mounted: false,
                    held: None,
                }];
                if footing {
                    footing::tick(&mut s.level(), &placing);
                } else {
                    contacts::server_pass(&mut s.level(), &placing);
                }
            }
            pass(&mut s.level(), id, 2, &next(ticks - 1));
            pass(&mut s.level(), id, 2, &next(ticks));
            if hop {
                assert!(s.hurts.is_empty(), "still in the air");
                footing::landed(0, rider.id());
                s.standing[0].1[0] += 0.8;
                pass(&mut s.level(), id, 2, &next(ticks + 1));
            }
        });
        crate::glue::Subsystem::world_closed(&colliders::Colliders);
        forget();
        s.hurts.iter().any(|h| h.0 == rider)
    }

    #[test]
    fn no_carriage_runs_over_who_rides_another_in_single_player() {
        isolated_assembly(
            "glue::trains::actors::tests::no_carriage_runs_over_who_rides_another_in_single_player",
            || {
                assert!(!hurt_by_the_next_carriage(20, true, false), "rode a while");
                assert!(!hurt_by_the_next_carriage(2, false, false), "just got on");
                assert!(hurt_by_the_next_carriage(2, true, false), "not told of");
                assert!(
                    hurt_by_the_next_carriage(20, true, true),
                    "off on the track"
                );
            },
        );
    }

    /// A player or a mob gets off a seat of a carriage at 0.7 blocks a tick: how often they were
    /// hurt in the next tick, in the one after it, on the ground as their client or the game has
    /// it, and in the one after they stood on the level's ground.
    fn hurt_off_a_seat(player: bool) -> [usize; 3] {
        use create_engine::train_controls::Target;
        let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
        let id = super::super::riding::tests::one_car_train(&mut world);
        let stone = num(s.state(STONE));
        world.railway.trains[0].cars = vec![(-4..=0).map(|x| ([x, 0, 0], stone)).collect()];
        let level = s.level().level;
        let rider = if player {
            s.fake.join(1, 101);
            s.player(1).unwrap().entity()
        } else {
            s.fake_player(level, 1, "mob").unwrap().entity()
        };
        let at = |tick: u32| {
            let x = 20.0 + f64::from(tick) * 0.7;
            Frame::new([x, 65.0, 0.5], [1.0, 0.0, 0.0], [1, 0])
        };
        s.standing = vec![(1, at(0).dismount([0; 3]))];
        s.in_reach = vec![rider];
        let stand = s.mob(ITEM_DISPLAY, 3, Default::default());
        s.mounted = Some((rider, stand));
        let seat = Target {
            train: id,
            car: 0,
            local: [0; 3],
        };
        super::super::riding::tests::seated(1, seat, stand);
        with_test_world(world, || {
            pass(&mut s.level(), id, 0, &at(0));
            super::super::riding::dismounted(&mut s, stand.id(), rider.id());
            let told = s.sent.iter().filter(|(_, c, _)| c == contacts::SEAT_LEFT);
            assert_eq!(told.count(), usize::from(player), "told a player's client");
            s.mounted = None;
            [1, 2, 3].map(|tick| {
                if tick == 2 {
                    s.airborne.clear();
                }
                if tick == 3 {
                    footing::landed(0, rider.id());
                }
                pass(&mut s.level(), id, 0, &at(tick));
                s.hurts.len()
            })
        })
    }

    #[test]
    fn who_gets_off_a_seat_is_hurt_only_once_on_the_ground() {
        isolated_assembly(
            "glue::trains::actors::tests::who_gets_off_a_seat_is_hurt_only_once_on_the_ground",
            || {
                assert_eq!(hurt_off_a_seat(true), [0, 0, 1], "a player");
                assert_eq!(hurt_off_a_seat(false), [0, 1, 1], "a mob");
            },
        );
    }

    #[test]
    fn a_train_hurts_who_stands_in_its_way_and_not_who_rides() {
        isolated_assembly(
            "glue::trains::actors::tests::a_train_hurts_who_stands_in_its_way_and_not_who_rides",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = super::super::riding::tests::one_car_train(&mut world);
                let stone = num(s.state(STONE));
                world.railway.trains[0].cars = vec![vec![([0, 1, 0], stone)]];
                let at = |x: f64| Frame::new([x, 65.0, 0.5], [1.0, 0.0, 0.0], [1, 0]);
                let middle = at(21.0).to_world([0.5, 1.2, 0.5]);
                let people = [1u128, 2, 4].map(|uuid| {
                    s.fake.join(uuid, 100 + uuid as u32);
                    s.standing.push((uuid, middle));
                    s.player(uuid).unwrap().entity()
                });
                s.in_reach = people.to_vec();
                let seat = s.mob(ITEM_DISPLAY, 3, Default::default());
                s.mounted = Some((people[1], seat));
                // The client of the first pushed them ahead of the train already.
                s.velocity = [1.0, 0.0, 0.0];
                with_test_world(world, || {
                    let mut lv = s.level();
                    // Their client has them on the train still.
                    footing::rode(lv.dim, people[2].id());
                    pass(&mut lv, id, 0, &at(20.0));
                    pass(&mut lv, id, 0, &at(21.0));
                });
                let hurt: Vec<_> = s.hurts.iter().map(|(e, kind, _)| (*e, &**kind)).collect();
                assert_eq!(hurt, [(people[0], "create:run_over")]);
            },
        );
    }

    #[test]
    fn whom_a_client_has_on_the_train_is_not_run_over_on_their_way_back_to_it() {
        isolated_assembly(
            "glue::trains::actors::tests::whom_a_client_has_on_the_train_is_not_run_over_on_their_way_back_to_it",
            || {
                let hurt = |says: bool| {
                    let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                    let id = super::super::riding::tests::one_car_train(&mut world);
                    let stone = num(s.state(STONE));
                    world.railway.trains[0].cars = vec![vec![([0, 1, 0], stone)]];
                    world.railway.trains[0].name = "Express".to_owned();
                    let at = |x: f64| Frame::new([x, 65.0, 0.5], [1.0, 0.0, 0.0], [1, 0]);
                    s.fake.join(1, 101);
                    s.standing.push((1, at(21.0).to_world([0.5, 1.2, 0.5])));
                    let player = s.player(1).unwrap();
                    s.in_reach = vec![player.entity()];
                    let owner = colliders::Owner::Carriage(id, 0);
                    let carrier = with_test_world(world, || {
                        let blocks = vec![([0, 1, 0], stone)];
                        let hash = colliders::blocks_hash(&blocks);
                        colliders::place(
                            &mut s.level(),
                            owner,
                            colliders::Carrier::Own(colliders::CARRIAGE),
                            Pose::translated([20.0, 65.0, 0.5]),
                            hash,
                            || blocks,
                            crate::glue::contraptions::unnum,
                        );
                        let carrier = colliders::carrier(0, owner).unwrap();
                        if says {
                            let word = rejoin::encode(carrier.id(), [0.5, 1.0, 0.5]);
                            rejoin::said(&s, player, &word);
                        }
                        pass(&mut s.level(), id, 0, &at(20.0));
                        pass(&mut s.level(), id, 0, &at(21.0));
                        Some(carrier)
                    });
                    if !says {
                        // The death message names the train (#966).
                        assert_eq!(s.hurt_by, [carrier; 2]);
                        let train = super::super::status::train_name("Express");
                        assert_eq!(s.named, [(carrier.unwrap(), Some(train))]);
                    }
                    rejoin::world_closed();
                    crate::glue::Subsystem::world_closed(&colliders::Colliders);
                    s.hurts.len()
                };
                assert_eq!([hurt(false), hurt(true)], [1, 0]);
            },
        );
    }

    #[test]
    fn who_crossed_a_portal_is_not_run_over_while_they_wait_for_their_seat() {
        use super::super::riding::tests::{crossing, one_car_train, seated};
        use create_engine::train_controls::Target;
        isolated_assembly(
            "glue::trains::actors::tests::who_crossed_a_portal_is_not_run_over_while_they_wait_for_their_seat",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = one_car_train(&mut world);
                world.railway.trains[0].cars = vec![vec![([0, 0, 0], num(s.state(STONE)))]];
                let at = |x: f64| Frame::new([x, 65.0, 0.5], [1.0, 0.0, 0.0], [1, 0]);
                let track = at(21.0).to_world([0.5, 0.2, 0.5]);
                // A player and a mob who wait, one whose seat someone has taken, one of another
                // train, and one who only stands there.
                let people = [1u128, 2, 3, 4, 5].map(|uuid| {
                    s.fake.join(uuid, 100 + uuid as u32);
                    s.standing.push((uuid, track));
                    s.player(uuid).unwrap().entity()
                });
                s.in_reach = people.to_vec();
                let seat = |train, z| Target {
                    train,
                    car: 0,
                    local: [0, 0, z],
                };
                let stand = s.mob(ITEM_DISPLAY, 9, Default::default());
                with_test_world(world, || {
                    crossing(1, seat(id, 1), true);
                    crossing(2, seat(id, 2), false);
                    crossing(3, seat(id, 3), true);
                    seated(9, seat(id, 3), stand);
                    crossing(4, seat(id + 1, 1), true);
                    pass(&mut s.level(), id, 0, &at(20.0));
                    pass(&mut s.level(), id, 0, &at(21.0));
                    super::super::riding::forget();
                });
                let hurt: Vec<_> = s.hurts.iter().map(|h| h.0).collect();
                assert_eq!(hurt, people[2..]);
            },
        );
    }

    #[test]
    fn a_standing_carriage_is_heard_while_its_chunk_is_loaded() {
        isolated_assembly(
            "glue::trains::actors::tests::a_standing_carriage_is_heard_while_its_chunk_is_loaded",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let id = super::super::riding::tests::one_car_train(&mut world);
                world.railway.trains[0].cars = vec![vec![([0, 1, 0], num(s.state(STONE)))]];
                with_test_world(world, || {
                    for _ in 0..3 {
                        tick(&mut s.level());
                    }
                    let owner = colliders::Owner::Carriage(id, 0);
                    let stands = colliders::pose(0, owner).unwrap().centre;
                    assert_eq!(s.game_events.len(), 3, "each tick");
                    for (event, at) in s.game_events.drain(..) {
                        assert_eq!(event, "minecraft:resonate_8");
                        assert!((0..3).all(|i| (at[i] - stands[i]).abs() < 1.0), "{at:?}");
                    }
                    let chunk = [stands[0].floor() as i32 >> 4, stands[2].floor() as i32 >> 4];
                    s.unloaded.insert(chunk);
                    tick(&mut s.level());
                    assert!(s.game_events.is_empty());
                });
            },
        );
    }

    /// `Carriage.removeAndSaveEntity`: a carriage whose chunk goes keeps what its drill was in the
    /// middle of, and stops it; it digs on as it comes back. Its bell never rings.
    #[test]
    fn a_carriage_that_leaves_stops_its_actors_and_goes_on_when_it_is_back() {
        const DRILL: &str = "create:mechanical_drill[facing=east]";
        const BELL: &str = "create:desk_bell[facing=up,powered=false]";
        isolated_assembly(
            "glue::trains::actors::tests::a_carriage_that_leaves_stops_its_actors_and_goes_on_when_it_is_back",
            || {
                let states = [(DRILL, 0), (BELL, 0)];
                let (mut s, mut world) = TestServer::with_extra_states(&[], &states, |_| {});
                let id = super::super::riding::tests::one_car_train(&mut world);
                world.railway.trains[0].cars = vec![vec![
                    ([0, 2, 0], num(s.state(DRILL))),
                    ([0, 3, 0], num(s.state(BELL))),
                ]];
                with_test_world(world, || {
                    tick(&mut s.level());
                    let actors = CARRIED.with_borrow(|m| m[&(0, id, 0)].actors.clone());
                    assert_eq!(actors.len(), 1, "no bell: {actors:?}");
                    let reach = Kind::Drill.reach(create_engine::kinetics::Dir::East);
                    let at = actors[0].position.unwrap();
                    for x in -2..=2 {
                        let p = [at[0] + reach * f64::from(x), at[1], at[2]];
                        s.place(p.map(|v| v.floor() as i32), STONE);
                    }
                    let stone = s.state(STONE);
                    s.destroy_speeds.insert(stone, 50.0);
                    CARRIED.with_borrow_mut(|m| {
                        let a = &mut m.get_mut(&(0, id, 0)).unwrap().actors[0];
                        a.position = Some([at[0] - 1.0, at[1], at[2]]);
                    });
                    let progress = |id| contexts_now(id, 0)?[0].1.breaking.map(|b| b.progress);
                    for _ in 0..2000 {
                        tick(&mut s.level());
                        if progress(id).is_some_and(|p| p >= 4) {
                            break;
                        }
                    }
                    assert_eq!((progress(id), s.cracks.len()), (Some(4), 1));
                    let chunk = [at[0].floor() as i32 >> 4, at[2].floor() as i32 >> 4];
                    s.unloaded.insert(chunk);
                    tick(&mut s.level());
                    assert!(CARRIED.with_borrow(HashMap::is_empty));
                    assert!(s.cracks.is_empty(), "{:?}", s.cracks);
                    // Saved while it is away, and read by the next run.
                    let saved = super::super::cargo::to_nbt(&s.level(), id, 1);
                    super::super::cargo::forget();
                    super::super::cargo::from_nbt(&s.level(), id, saved.as_ref());
                    s.unloaded.clear();
                    tick(&mut s.level());
                    assert_eq!(progress(id), Some(4));
                    // `Train.cancelStall`: a wrench moved the train out of it.
                    let digs = (0..500).any(|_| {
                        tick(&mut s.level());
                        !s.cracks.is_empty()
                    });
                    assert!(digs && stalled(0, id, 0));
                    with_world(|w| w.railway.unstalled.push(id));
                    tick(&mut s.level());
                    assert!(!stalled(0, id, 0) && s.cracks.is_empty());
                    assert_eq!(progress(id), None);
                });
            },
        );
    }
}
