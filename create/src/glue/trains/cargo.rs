//! What carriages carry (`CarriageContraption`'s `MountedStorageManager`): the storage blocks
//! on a carriage keep their items while it is a train, as the contraptions' mounted storage does
//! (`contraptions::actors`, keyed per carriage), saved with the train and put back when it is
//! taken apart; a click on one that opens shows its menu (`contraptions::mounted_menu`). A portable storage interface on a carriage
//! moving slower than a quarter block a tick connects to a stationary one facing it
//! (`PortableStorageInterfaceMovement` on a carriage: it never stalls the train), so funnels,
//! chutes and hoppers at a station reach the carriage's storage; every transfer counts as cargo
//! moving (`IdleCargoCondition`). A carriage also carries the super glue that held it, its
//! contraption controls' settings and what its other blocks' block entities hold, as signs and
//! copycats do (`Contraption.superglue`, `blockEntityData`), saved with the train, shown to
//! clients and put back with its blocks.

use super::super::server::ServerLevel;
use super::super::world::with_world;
use crate::glue::contraptions::{actors, create_info};
use crate::platform::{Compound, ItemStack, Tag};
use create_engine::Block;
use create_engine::actors::{Carried, Context, Filter};
use create_engine::glue::Glue;
use create_engine::kinetics::{Axis, Dir};
use create_engine::pos::{saturating_add, saturating_sub};
use std::cell::RefCell;
use std::collections::HashMap;

/// A carriage's storage in its cargo.
pub(super) const STORAGE: &str = "Storage";

thread_local! {
    /// Each carriage's glue and contraption controls, by mounted storage key (a train is one,
    /// whichever levels it is in).
    static EXTRAS: RefCell<HashMap<[i32; 3], Carried>> = RefCell::new(HashMap::new());
}

pub fn forget() {
    super::doors::forget(|_| true);
    EXTRAS.with_borrow_mut(HashMap::clear);
}

pub(super) fn keep_extras(key: [i32; 3], c: Carried) {
    if !c.glue.is_empty()
        || !c.controls.is_empty()
        || !c.rollers.is_empty()
        || !c.disabled.is_empty()
        || !c.contexts.is_empty()
    {
        EXTRAS.with_borrow_mut(|m| m.insert(key, c));
    }
}

/// Keeps what carriage `key`'s actors were in the middle of for when they are found again.
pub(super) fn keep_contexts(key: [i32; 3], contexts: Vec<([i32; 3], Context)>) {
    EXTRAS.with_borrow_mut(|m| match m.get_mut(&key) {
        Some(extras) => extras.contexts = contexts,
        None if contexts.is_empty() => {}
        None => {
            m.entry(key).or_default().contexts = contexts;
        }
    });
}

/// `carried`, the actors of carriage `key` found again from its blocks, with what
/// the carriage carries besides them (`actors::with_extras`). Only reads the extras.
pub(super) fn with_extras(key: [i32; 3], carried: Carried) -> Carried {
    EXTRAS.with_borrow(|m| match m.get(&key) {
        Some(extras) => actors::with_extras(carried, extras),
        None => carried,
    })
}

/// The kinds turned off on carriage `key` (`Contraption.disabledActors`).
pub(super) fn disabled(key: [i32; 3]) -> Vec<Filter> {
    EXTRAS.with_borrow(|m| m.get(&key).map(|c| c.disabled.clone()).unwrap_or_default())
}

/// The kinds turned off on carriage `key` are now `off`, saved with its train and shown to its
/// clients.
pub(super) fn set_disabled(dim: usize, key: [i32; 3], off: Vec<Filter>) {
    if disabled(key) == off {
        return;
    }
    EXTRAS.with_borrow_mut(|m| m.entry(key).or_default().disabled = off);
    actors::tanks_changed(dim, key);
}

/// Whether the blocks named `name` on carriage `key` are turned off.
pub(super) fn is_disabled(key: [i32; 3], name: &str) -> bool {
    EXTRAS.with_borrow(|m| {
        m.get(&key).is_some_and(|c| {
            !c.disabled.is_empty()
                && create_engine::actors::stays_disabled(
                    &c.disabled,
                    &Some(create_engine::filter::Filter::item(name)),
                )
        })
    })
}

/// The mounted storage key of carriage `car` of train `train` (no piston, bearing or gantry
/// keys its contraption at x = `i32::MIN`). The train id keeps its 32 bits (ids above
/// `i32::MAX` wrap to negative), so every id is distinct and [`train_of`] reverses it; a car
/// index past `i32::MAX` saturates.
pub fn key(train: u32, car: usize) -> [i32; 3] {
    [
        i32::MIN,
        train.cast_signed(),
        i32::try_from(car).unwrap_or(i32::MAX),
    ]
}

/// The train a mounted storage key belongs to (the id [`key`] stored in its bits), none for a
/// key at any other x.
pub fn train_of(key: [i32; 3]) -> Option<u32> {
    (key[0] == i32::MIN).then(|| key[1].cast_unsigned())
}

/// The train and carriage [`key`] made this mounted storage key of.
pub fn carriage_of(key: [i32; 3]) -> Option<(u32, usize)> {
    Some((train_of(key)?, usize::try_from(key[2]).ok()?))
}

/// Takes a carriage's cargo and extras before assembly (block offsets from `origin`), and
/// returns what an assembly that clears nothing puts back: the tank blocks taken, for
/// `drop_refused`, the storage blocks that kept their items (left standing), and the original
/// world-space glue.
pub fn carry(
    lv: &mut ServerLevel<'_>,
    train: u32,
    car: usize,
    origin: [i32; 3],
    blocks: &[([i32; 3], u32)],
) -> actors::AssemblyRollback {
    let (taken_parts, failed_storage) = actors::carry_storage(lv, key(train, car), origin, blocks);
    let (extras, original_glue) = actors::carry_extras(lv, origin, blocks, |_| false);
    keep_extras(key(train, car), extras);
    actors::AssemblyRollback {
        taken_parts,
        failed_storage,
        original_glue,
    }
}

/// A carriage about to be taken apart: what its other block entities and the engine kept for
/// its blocks waits for them, each going back at `place(offset)` (`addBlocksToWorld`).
pub fn expect(
    lv: &mut ServerLevel<'_>,
    train: u32,
    car: usize,
    place: impl Fn([i32; 3]) -> [i32; 3],
    planned: impl Fn([i32; 3]) -> bool,
) {
    actors::expect_back(lv, key(train, car), place, planned);
}

/// Carriage `car` of train `train` assembled with the cells in `refused` (world positions, its
/// blocks at `origin` plus their offsets) left standing: what it carried for them is dropped from
/// `blocks` and its controls, and its stored and held cargo and its controls' settings go back
/// to the standing blocks (`actors::return_refused_cargo`, `actors::return_refused_settings`).
pub fn drop_refused(
    lv: &mut ServerLevel<'_>,
    train: u32,
    car: usize,
    origin: [i32; 3],
    refused: &std::collections::HashSet<[i32; 3]>,
    taken_parts: &actors::TakenParts,
    blocks: &mut Vec<([i32; 3], u32)>,
) {
    if refused.is_empty() {
        return;
    }
    let k = key(train, car);
    let settings = EXTRAS.with_borrow_mut(|m| {
        let c = m.get_mut(&k)?;
        let settings = crate::glue::contraptions::drop_refused(origin, refused, blocks, Some(c));
        if c.glue.is_empty() && c.controls.is_empty() && c.rollers.is_empty() {
            m.remove(&k);
        }
        Some(settings)
    });
    let settings = settings
        .unwrap_or_else(|| crate::glue::contraptions::drop_refused(origin, refused, blocks, None));
    actors::return_refused_cargo(lv, k, origin, blocks, taken_parts, refused);
    actors::return_refused_settings(lv, settings);
}

/// A carriage taken apart: its items go back into its storage blocks, each now at
/// `place(offset)` where `placed` says a block was written; at any other cell they drop.
pub fn release(
    lv: &mut ServerLevel<'_>,
    train: u32,
    car: usize,
    place: impl Fn([i32; 3]) -> [i32; 3],
    placed: impl Fn([i32; 3]) -> bool,
) {
    super::doors::forget(|k| k == key(train, car));
    actors::release_storage(lv, key(train, car), &place, &placed);
    if let Some(mut c) = EXTRAS.with_borrow_mut(|m| m.remove(&key(train, car))) {
        actors::release_extras(lv, &mut c, &place, &placed);
    }
}

/// Finishes a zero-cleared carriage rollback after `drop_refused` has returned its cargo
/// and controls: the shrunk glue goes, the original spans go back.
pub(super) fn abort(
    lv: &mut ServerLevel<'_>,
    train: u32,
    car: usize,
    place: impl Fn([i32; 3]) -> [i32; 3],
    original: Vec<(usize, Glue)>,
) {
    actors::release_storage(lv, key(train, car), place, |_| false);
    EXTRAS.with_borrow_mut(|m| m.remove(&key(train, car)));
    actors::put_glue(lv.dim, original);
}

/// A carriage carries only what lands at the cells and the glue that `lands` and `glues` take, its
/// offsets landing at `place`.
pub(super) fn keep_only(
    train: u32,
    car: usize,
    place: impl Fn([i32; 3]) -> [i32; 3],
    lands: impl Fn([i32; 3]) -> bool,
    glues: impl Fn(&create_engine::glue::Glue) -> bool,
) {
    let k = key(train, car);
    actors::forget_carried(0, k, |o| !lands(place(o)));
    EXTRAS.with_borrow_mut(|m| {
        if let Some(c) = m.get_mut(&k) {
            crate::glue::contraptions::kept::keep_only(c, &place, &lands, &glues);
        }
    });
}

/// Every stack the train's carriages hold.
pub fn stacks(
    host: &mut dyn crate::platform::ServerHost,
    dim: usize,
    train: u32,
    cars: usize,
) -> Vec<ItemStack> {
    (0..cars)
        .flat_map(|c| actors::storage_stacks(host, dim, key(train, c)))
        .collect()
}

/// What every tank of the train's carriages holds, in millibuckets (`storage.getFluids`).
pub fn fluids(dim: usize, train: u32, cars: usize) -> Vec<(create_engine::tank::Fluid, u32)> {
    (0..cars)
        .flat_map(|c| actors::storage_fluids(dim, key(train, c)))
        .collect()
}

/// The train's cargo as its save keeps it: each carriage's (`Car`) storage (`Storage`), the glue
/// and contraption controls it carries (`Extras`) and what its sliding doors were last asked
/// (`Doors`).
pub fn to_nbt(lv: &ServerLevel<'_>, train: u32, cars: usize) -> Option<Tag> {
    let list: Vec<Tag> = (0..cars)
        .filter_map(|c| {
            let storage = actors::storage_to_nbt(lv, key(train, c));
            let mut k = car_to_nbt(train, c, storage.is_some())?;
            if let Some(s) = storage {
                k.insert(STORAGE.into(), s);
            }
            Some(Tag::Compound(k))
        })
        .collect();
    (!list.is_empty()).then_some(Tag::List(list))
}

/// A carriage's cargo but for its storage. None when it has none and isn't `storing` either.
pub(super) fn car_to_nbt(train: u32, car: usize, storing: bool) -> Option<Compound> {
    let key = key(train, car);
    let mut extras = Compound::new();
    let now = super::actors::contexts_now(train, car);
    EXTRAS.with_borrow(|m| {
        let kept = m.get(&key);
        if kept.is_some() || now.as_ref().is_some_and(|c| !c.is_empty()) {
            let mut e = kept.cloned().unwrap_or_default();
            e.contexts = now.unwrap_or(e.contexts);
            actors::extras_to_nbt(&mut extras, &e);
        }
    });
    let doors = super::doors::to_nbt(key);
    if !storing && extras.is_empty() && doors.is_none() {
        return None;
    }
    let mut k = Compound::from([("Car".into(), Tag::Int(i32::try_from(car).ok()?))]);
    if !extras.is_empty() {
        k.insert("Extras".into(), Tag::Compound(extras));
    }
    if let Some(d) = doors {
        k.insert("Doors".into(), d);
    }
    Some(k)
}

/// What [`to_nbt`] saved, carried again by the train now numbered `train`.
pub fn from_nbt(lv: &ServerLevel<'_>, train: u32, tag: Option<&Tag>) {
    let Some(Tag::List(list)) = tag else {
        return;
    };
    for k in list {
        let Tag::Compound(k) = k else { continue };
        let Some(Tag::Int(c)) = k.get(&"Car".into()) else {
            continue;
        };
        let car = key(train, usize::try_from(*c).unwrap_or(0));
        actors::storage_from_nbt(lv, car, k.get(&STORAGE.into()));
        super::doors::from_nbt(car, k.get(&"Doors".into()));
        if let Some(Tag::Compound(e)) = k.get(&"Extras".into()) {
            keep_extras(car, actors::extras_from_nbt(&*lv.host, e));
        }
    }
}

/// Cargo of trains this level no longer has (taken apart or gone) is forgotten: the
/// storage, the other block entities' data and the extras each carriage kept.
pub fn prune(lv: &ServerLevel<'_>) {
    let dim = lv.dim;
    let alive: Vec<u32> =
        with_world(|w| w.railway.trains.iter().map(|t| t.id).collect()).unwrap_or_default();
    actors::retain_storage(dim, |k| train_of(k).is_none_or(|t| alive.contains(&t)));
    super::doors::forget(|k| train_of(k).is_some_and(|t| !alive.contains(&t)));
    EXTRAS.with_borrow_mut(|m| {
        m.retain(|k, _| train_of(*k).is_none_or(|t| alive.contains(&t)));
    });
}

/// Cargo moved in or out of train `train` (through an interface): its idle time starts again.
pub fn moved(train: u32) {
    with_world(|w| {
        if let Some(t) = w.railway.trains.iter_mut().find(|t| t.id == train) {
            t.idle = 0;
        }
    });
    super::railway_data::mark_unsaved();
}

/// `Direction.getNearest` of a unit-ish vector along an axis.
fn dir_of(v: [i32; 3]) -> Option<Dir> {
    Dir::ALL.into_iter().find(|d| d.offset() == v)
}

/// The item and fluid interfaces on slow carriages connect to the stationary ones of the same
/// block facing them (`PortableStorageInterfaceMovement.visitNewPosition`, `findInterface`,
/// `tick`).
pub fn tick_interfaces(lv: &mut ServerLevel<'_>) {
    use crate::glue::contraptions::mounted_fluids;
    use create_engine::mounted_fluids::Interface;
    let dim = lv.dim;
    // Each slow carriage's interfaces: carriage key, world position of the block's centre,
    // facing, and which interface block it is.
    let found: Vec<([i32; 3], [f64; 3], Dir, Interface)> = {
        let host = &*lv.host;
        with_world(|w| {
            let r = &w.railway;
            let mut out = Vec::new();
            for t in r.present_in(dim) {
                if t.train.running_speed().abs() > 0.25 {
                    continue;
                }
                for (c, car) in t.cars.iter().enumerate() {
                    let interfaces: Vec<([i32; 3], Dir, Interface)> = car
                        .iter()
                        .filter_map(|(o, s)| {
                            let (block, info) = w.table.get(*s)?;
                            let fluid = match block {
                                Block::PortableStorageInterface => false,
                                Block::PortableFluidInterface => true,
                                _ => return None,
                            };
                            let item = if fluid {
                                "create:portable_fluid_interface"
                            } else {
                                "create:portable_storage_interface"
                            };
                            if is_disabled(key(t.id, c), item) {
                                return None;
                            }
                            let interface = if fluid {
                                super::car_state(*s)
                                    .map(|st| mounted_fluids::interface_of_state(host, st, true))
                                    .unwrap_or(Interface::FLUID)
                            } else {
                                Interface::ITEM
                            };
                            Some((*o, info.facing?, interface))
                        })
                        .collect();
                    if interfaces.is_empty() {
                        continue;
                    }
                    let Some((pivot, front)) = t.train.level_pose(&r.net.graph, c, dim, t.heading)
                    else {
                        continue;
                    };
                    let (yaw, _) = create_engine::trains::yaw_pitch(front, t.heading);
                    let quarter = ((yaw / 90.0).round() as i32 * 90).rem_euclid(360);
                    for (o, facing, interface) in interfaces {
                        let turned =
                            create_engine::contraption::rotate(facing.offset(), quarter, Axis::Y);
                        let Some(facing) = dir_of(turned) else {
                            continue;
                        };
                        let ro =
                            create_engine::contraption::rotate([o[0], 0, o[2]], quarter, Axis::Y);
                        // The block's centre where taking the carriage apart would put it.
                        let centre = [
                            (pivot[0] + f64::from(ro[0])).floor() + 0.5,
                            (pivot[1] + f64::from(o[1]) + 1.0).round() + 0.5,
                            (pivot[2] + f64::from(ro[2])).floor() + 0.5,
                        ];
                        out.push((key(t.id, c), centre, facing, interface));
                    }
                }
            }
            out
        })
        .unwrap_or_default()
    };
    for (k, centre, facing, interface) in found {
        let Some((p, distance)) = stationary_interface(lv, centre, facing, interface) else {
            continue;
        };
        with_world(|w| {
            let d = &mut w.dims[dim];
            let Some(s) = d.psis.get_mut(&p) else {
                return;
            };
            let was = *s;
            if s.connected.is_none() {
                s.start_transferring_to(k, distance);
            }
            s.keep_alive = 2;
            let now = *s;
            if was.is_connected() != now.is_connected() {
                d.analog_checks.push(p);
            }
            if was.connected.is_none() && now.connected.is_some() {
                d.chute_pulls.wake(saturating_sub(p, [0, 1, 0]));
            }
            if !d.psi_running.contains(&p) {
                d.psi_running.push(p);
            }
        });
    }
}

/// `getStationaryInterfaceAt` over `findStationaryInterface`: the first of the two blocks ahead
/// of a carried interface (centred at `centre`, facing `facing`) that is the same interface
/// block facing back at it and not powered (a powered one is passed over), and the distance
/// between their faces along the facing.
fn stationary_interface(
    lv: &ServerLevel<'_>,
    centre: [f64; 3],
    facing: Dir,
    interface: create_engine::mounted_fluids::Interface,
) -> Option<([i32; 3], f32)> {
    let f = facing.offset();
    let ahead: [i32; 3] = std::array::from_fn(|a| {
        (centre[a] + f64::from(f[a]) * create_engine::psi::REACH).floor() as i32
    });
    (0..2).find_map(|i| {
        let p = saturating_add(ahead, f.map(|c| c * i));
        let state = lv.block_state(p)?;
        let (found, info) = create_info(lv.block(p))?;
        let fluid = match found {
            Block::PortableStorageInterface => false,
            Block::PortableFluidInterface => true,
            _ => return None,
        };
        if info.facing != Some(facing.opposite()) {
            return None;
        }
        let stationary =
            crate::glue::contraptions::mounted_fluids::interface_of_state(&*lv.host, state, fluid);
        if stationary != interface {
            return None;
        }
        if !with_world(|w| w.dims[lv.dim].psis.get(&p).is_some_and(|s| !s.powered))? {
            return None;
        }
        // `findInterface`: the distance between their faces along the facing.
        let along = (f64::from(p[0]) + 0.5 - centre[0]) * f64::from(f[0])
            + (f64::from(p[1]) + 0.5 - centre[1]) * f64::from(f[1])
            + (f64::from(p[2]) + 0.5 - centre[2]) * f64::from(f[2]);
        Some((p, (along.abs() + create_engine::psi::REACH - 1.0) as f32))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::testing::FakeHost;
    use create_engine::actors::Controls;
    use std::collections::HashSet;

    fn drop_refused_in_level(
        train: u32,
        car: usize,
        origin: [i32; 3],
        refused: &HashSet<[i32; 3]>,
        blocks: &mut Vec<([i32; 3], u32)>,
    ) {
        let mut host = FakeHost::new();
        let level = host.level.level();
        let mut lv = ServerLevel {
            host: &mut host,
            level,
            dim: 0,
            dimension: "minecraft:overworld",
        };
        drop_refused(
            &mut lv,
            train,
            car,
            origin,
            refused,
            &actors::TakenParts::new(),
            blocks,
        );
    }

    fn controls(filter: &str, disabled: bool) -> Controls {
        Controls {
            filter: Some(filter.into()),
            disabled,
            powered: false,
        }
    }

    fn carried() -> Carried {
        let mut c = Carried {
            controls: vec![
                ([0, 0, 0], controls("a", false)),
                ([1, 0, 0], controls("b", true)),
            ],
            ..Carried::default()
        };
        let all: Vec<Controls> = c.controls.iter().map(|k| k.1.clone()).collect();
        create_engine::actors::start_moving(&mut c, &all);
        c
    }

    #[test]
    fn drop_refused_prunes_blocks_controls_and_recomputes_disabled() {
        let (train, car, origin) = (7, 1, [10, 64, 20]);
        let k = key(train, car);
        keep_extras(k, carried());
        assert_eq!(
            EXTRAS.with_borrow(|m| m[&k].disabled.clone()),
            vec![Some("b".into())]
        );
        let mut blocks = vec![([0, 0, 0], 1), ([1, 0, 0], 2), ([2, 0, 0], 3)];

        drop_refused_in_level(
            train,
            car,
            origin,
            &HashSet::from([[11, 64, 20]]),
            &mut blocks,
        );
        assert_eq!(blocks, vec![([0, 0, 0], 1), ([2, 0, 0], 3)]);
        EXTRAS.with_borrow(|m| {
            let c = &m[&k];
            assert_eq!(c.controls, vec![([0, 0, 0], controls("a", false))]);
            assert!(c.disabled.is_empty());
        });

        drop_refused_in_level(
            train,
            car,
            origin,
            &HashSet::from([[10, 64, 20]]),
            &mut blocks,
        );
        assert_eq!(blocks, vec![([2, 0, 0], 3)]);
        assert!(EXTRAS.with_borrow(|m| !m.contains_key(&k)));
        forget();
    }

    #[test]
    fn drop_refused_prunes_blocks_without_extras() {
        let (train, car, origin) = (7, 1, [10, 64, 20]);
        assert!(EXTRAS.with_borrow(|m| !m.contains_key(&key(train, car))));
        let mut blocks = vec![([0, 0, 0], 1), ([1, 0, 0], 2)];

        drop_refused_in_level(train, car, origin, &HashSet::from([origin]), &mut blocks);

        assert_eq!(blocks, vec![([1, 0, 0], 2)]);
        forget();
    }

    #[test]
    fn drop_refused_keeps_glue_after_pruning_last_control() {
        let (train, car, origin) = (7, 1, [10, 64, 20]);
        let k = key(train, car);
        let glue = create_engine::glue::Glue::span([0, 0, 0], [1, 0, 0]);
        let control = controls("a", true);
        let mut carried = Carried {
            glue: vec![glue],
            controls: vec![([0, 0, 0], control.clone())],
            ..Carried::default()
        };
        create_engine::actors::start_moving(&mut carried, &[control]);
        assert_eq!(carried.disabled, vec![Some("a".into())]);
        keep_extras(k, carried);
        let mut blocks = vec![([0, 0, 0], 1), ([1, 0, 0], 2)];

        drop_refused_in_level(train, car, origin, &HashSet::from([origin]), &mut blocks);

        assert_eq!(blocks, vec![([1, 0, 0], 2)]);
        EXTRAS.with_borrow(|m| {
            let c = &m[&k];
            assert_eq!(c.glue, vec![glue]);
            assert!(c.controls.is_empty());
            assert!(c.disabled.is_empty());
        });
        forget();
    }

    #[test]
    fn drop_refused_returns_refused_controls_to_the_world() {
        use super::super::test_server::{CONTROLS, TestServer, isolated_assembly};
        use crate::glue::contraptions::num;
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::trains::cargo::tests::drop_refused_returns_refused_controls_to_the_world",
            || {
                let (train, car, origin) = (7, 1, [10, 64, 20]);
                let (cleared_at, refused_at) = (origin, [11, 64, 20]);
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let cleared = Controls {
                    filter: Some("create:mechanical_saw".into()),
                    disabled: true,
                    powered: false,
                };
                let refused = Controls {
                    filter: Some("create:mechanical_drill".into()),
                    disabled: true,
                    powered: true,
                };
                for (p, c) in [(cleared_at, &cleared), (refused_at, &refused)] {
                    s.place(p, CONTROLS);
                    world.dims[0].controls.insert(p, c.clone());
                }
                let id = num(s.state(CONTROLS));
                let mut blocks = vec![([0, 0, 0], id), ([1, 0, 0], id)];
                with_test_world(world, || {
                    let mut lv = s.level();
                    assert!(
                        carry(&mut lv, train, car, origin, &blocks)
                            .original_glue
                            .is_empty()
                    );
                    assert!(with_world(|w| w.dims[0].controls.is_empty()).unwrap());
                    assert_eq!(
                        EXTRAS.with_borrow(|m| m[&key(train, car)].disabled.len()),
                        2
                    );

                    drop_refused(
                        &mut lv,
                        train,
                        car,
                        origin,
                        &HashSet::from([refused_at]),
                        &actors::TakenParts::new(),
                        &mut blocks,
                    );
                    assert_eq!(blocks, vec![([0, 0, 0], id)]);
                    EXTRAS.with_borrow(|m| {
                        let c = &m[&key(train, car)];
                        assert_eq!(c.controls, vec![([0, 0, 0], cleared.clone())]);
                        assert_eq!(c.disabled, vec![Some("create:mechanical_saw".into())]);
                    });
                    with_world(|w| {
                        assert_eq!(w.dims[0].controls.get(&refused_at), Some(&refused));
                        assert!(!w.dims[0].controls.contains_key(&cleared_at));
                    })
                    .unwrap();
                });
                forget();
            },
        );
    }

    /// A saved train's `held` tag for one chest-less block entity at offset 0.
    fn held_tag() -> Tag {
        let held = Compound::from([("data".into(), Tag::Compound(Compound::new()))]);
        Tag::List(vec![Tag::Compound(Compound::from([
            ("pos".into(), Tag::IntArray(vec![0, 0, 0])),
            ("items".into(), Tag::List(Vec::new())),
            ("held".into(), Tag::Compound(held)),
        ]))])
    }

    fn train_on_track(id: u32) -> create_engine::trains::TrainOnTrack {
        use create_engine::schedule::Runtime;
        use create_engine::trains::{Train, TrainOnTrack};
        TrainOnTrack {
            id,
            key: u128::from(id),
            train: Train {
                paces: Default::default(),
                points: Vec::new(),
                bogeys: Vec::new(),
                carriages: Vec::new(),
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
                presence: Vec::new(),
            },
            cars: Vec::new(),
            heading: [1, 0],
            schedule: None,
            runtime: Runtime::new(),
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
    fn keys_round_trip_and_reject_what_is_no_train() {
        assert_eq!(key(7, 3), [i32::MIN, 7, 3]);
        assert_eq!(train_of(key(7, 3)), Some(7));
        assert_eq!(train_of([0, 7, 3]), None);
        assert_eq!(train_of([i32::MAX, i32::MIN, 0]), None);
        // Ids above i32::MAX wrap to negative, stay distinct and come back whole.
        assert_eq!(key(u32::MAX, 0), [i32::MIN, -1, 0]);
        assert_eq!(key(i32::MAX as u32 + 1, 0), [i32::MIN, i32::MIN, 0]);
        assert_ne!(key(u32::MAX, 0), key(i32::MAX as u32, 0));
        for id in [0, 1, i32::MAX as u32, i32::MAX as u32 + 1, u32::MAX] {
            assert_eq!(train_of(key(id, 3)), Some(id));
        }
        // Only the car index saturates.
        assert_eq!(key(u32::MAX, usize::MAX), [i32::MIN, -1, i32::MAX]);
    }

    #[test]
    fn prune_forgets_held_data_of_trains_the_level_lost() {
        use super::super::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::trains::cargo::tests::prune_forgets_held_data_of_trains_the_level_lost",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                world.railway.trains.push(train_on_track(1));
                let piston = [4, 70, 9];
                with_test_world(world, || {
                    let lv = s.level();
                    for k in [key(1, 0), key(2, 0), piston] {
                        actors::storage_from_nbt(&lv, k, Some(&held_tag()));
                        assert!(actors::has_test_held(0, k));
                    }
                    keep_extras(key(2, 0), carried());

                    prune(&lv);

                    assert!(actors::has_test_held(0, key(1, 0)));
                    assert!(!actors::has_test_held(0, key(2, 0)));
                    assert!(actors::has_test_held(0, piston));
                    assert!(EXTRAS.with_borrow(|m| !m.contains_key(&key(2, 0))));
                });
                forget();
            },
        );
    }

    #[test]
    fn a_carried_interface_finds_the_stationary_one_of_its_own_block() {
        use super::super::test_server::{
            PORTABLE_FLUID_INTERFACE, PORTABLE_STORAGE_INTERFACE, TestServer, isolated_assembly,
        };
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::trains::cargo::tests::a_carried_interface_finds_the_stationary_one_of_its_own_block",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                // A carried interface facing south, with a stationary one in the block it
                // looks at, facing back north.
                let centre = [9.5, 64.5, 9.5];
                let fluid = [9, 64, 11];
                let item = [9, 64, 12];
                s.place(fluid, PORTABLE_FLUID_INTERFACE);
                for p in [fluid, item] {
                    world.dims[0]
                        .psis
                        .insert(p, create_engine::psi::Stationary::default());
                }
                with_test_world(world, || {
                    {
                        let lv = s.level();
                        let (p, distance) = stationary_interface(
                            &lv,
                            centre,
                            Dir::South,
                            create_engine::mounted_fluids::Interface::FLUID,
                        )
                        .unwrap();
                        assert_eq!(p, fluid);
                        assert!(distance > 0.0);
                        // An item interface does not meet a fluid one, and the other way round.
                        assert_eq!(
                            stationary_interface(
                                &lv,
                                centre,
                                Dir::South,
                                create_engine::mounted_fluids::Interface::ITEM
                            ),
                            None
                        );
                    }
                    s.place(fluid, "minecraft:air");
                    s.place(item, PORTABLE_STORAGE_INTERFACE);
                    let lv = s.level();
                    assert_eq!(
                        stationary_interface(
                            &lv,
                            centre,
                            Dir::South,
                            create_engine::mounted_fluids::Interface::FLUID
                        ),
                        None
                    );
                    assert_eq!(
                        stationary_interface(
                            &lv,
                            centre,
                            Dir::South,
                            create_engine::mounted_fluids::Interface::ITEM
                        )
                        .map(|f| f.0),
                        Some(item)
                    );
                });
            },
        );
    }

    #[test]
    fn a_powered_stationary_interface_is_passed_over_for_the_next_one() {
        use super::super::test_server::{PORTABLE_FLUID_INTERFACE, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::trains::cargo::tests::a_powered_stationary_interface_is_passed_over_for_the_next_one",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let centre = [9.5, 64.5, 9.5];
                let (near, far) = ([9, 64, 11], [9, 64, 12]);
                for p in [near, far] {
                    s.place(p, PORTABLE_FLUID_INTERFACE);
                    world.dims[0]
                        .psis
                        .insert(p, create_engine::psi::Stationary::default());
                }
                world.dims[0].psis.get_mut(&near).unwrap().powered = true;
                with_test_world(world, || {
                    let lv = s.level();
                    // `getStationaryInterfaceAt` returns null for a powered one: the search goes on.
                    assert_eq!(
                        stationary_interface(
                            &lv,
                            centre,
                            Dir::South,
                            create_engine::mounted_fluids::Interface::FLUID
                        )
                        .map(|f| f.0),
                        Some(far)
                    );
                });
            },
        );
    }

    #[test]
    fn a_fuel_tank_survives_a_trains_save_and_load() {
        use crate::glue::contraptions::actors as a;
        use crate::glue::contraptions::mounted_fluids::fixture::{self, TANK, with_server};
        use crate::glue::world::with_test_world;
        use create_engine::tank::Fluid;

        with_server(
            "glue::trains::cargo::tests::a_fuel_tank_survives_a_trains_save_and_load",
            |mut s, world| {
                with_test_world(world, || {
                    let lv = s.level();
                    let saved_from = key(5, 0);
                    a::storage_from_nbt(
                        &lv,
                        saved_from,
                        Some(&fixture::mixed_carried(4_000, 1_000)),
                    );
                    let saved = to_nbt(&lv, 5, 1).expect("the carriage has cargo");
                    let storage = match &saved {
                        Tag::List(list) => match &list[0] {
                            Tag::Compound(k) => k.get(&STORAGE.into()).cloned().unwrap(),
                            _ => panic!("a carriage entry"),
                        },
                        _ => panic!("a carriage list"),
                    };
                    let back = a::held_carried_tanks(Some(&storage));
                    assert_eq!(back.len(), 2);
                    assert_eq!(back[0].mounted().tank.fluid, Some(Fluid::Water));
                    assert_eq!(back[0].mounted().tank.amount, 4_000);
                    assert_eq!(back[1].mounted().tank.fluid, Some(Fluid::Lava));
                    assert_eq!(back[1].mounted().tank.amount, 1_000);
                    assert_eq!(back[1].block(), Some(TANK));

                    from_nbt(&lv, 9, Some(&saved));
                    let loaded = a::carried_tanks(0, key(9, 0));
                    assert_eq!(loaded.len(), 2);
                    assert_eq!(loaded[0].mounted().tank.fluid, Some(Fluid::Water));
                    assert_eq!(loaded[1].mounted().tank.fluid, Some(Fluid::Lava));
                    assert_eq!(loaded[1].mounted().tank.amount, 1_000);
                    // Create's own mounted fluids (a train's fluid condition) leave fuel tanks
                    // to their registered interfaces.
                    assert_eq!(fluids(0, 9, 1), [(Fluid::Water, 4_000)]);
                });
            },
        );
    }

    #[test]
    fn a_default_kind_tank_is_read_by_a_trains_fluid_condition() {
        use crate::glue::contraptions::actors as a;
        use crate::glue::contraptions::mounted_fluids::fixture::{self, DEFAULT_TANK, with_server};
        use crate::glue::world::with_test_world;
        use create_engine::tank::Fluid;

        with_server(
            "glue::trains::cargo::tests::a_default_kind_tank_is_read_by_a_trains_fluid_condition",
            |mut s, world| {
                with_test_world(world, || {
                    let origin = [5, 64, 5];
                    let cargo = key(9, 0);
                    fixture::place_tank_entries(
                        &mut s,
                        origin,
                        DEFAULT_TANK,
                        &[("minecraft:water", 3_000)],
                        &[8_000],
                    );
                    let state = crate::glue::contraptions::num(s.state(DEFAULT_TANK));
                    let blocks = vec![([0, 0, 0], state)];
                    {
                        let mut lv = s.level();
                        let (taken, failed) = a::carry_storage(&mut lv, cargo, origin, &blocks);
                        assert!(taken.is_empty() && failed.is_empty());
                    }
                    assert_eq!(fluids(0, 9, 1), [(Fluid::Water, 3_000)]);
                });
            },
        );
    }
}
