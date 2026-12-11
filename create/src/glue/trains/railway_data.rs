//! The railway kept with the world (`RailwaySavedData`, `create_tracks` on the overworld's data
//! storage; `GlobalRailwayManager.loadTrackData` and `saveTrackData`): its trains and the track,
//! signals, stations and curves they run on are read when the world loads, tick whether or not
//! their columns are, and are saved in the overworld's attachment. Only a carriage's entities and
//! a block's reads need a loaded column.
//!
//! Create encodes the data when the level saves (`RailwaySavedData.java:33`; `markTracksDirty`,
//! `GlobalRailwayManager.java:110-113`, every train tick at `Train.java:290`); the port writes it
//! when the server starts a world save.

use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::{cargo, riding, saved};
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentKey, Compound, Holder, Registrar, Tag,
};
use create_engine::trains::TrainOnTrack;
use std::cell::Cell;
use std::sync::RwLock;

/// The overworld's railway. Saved under `create:railway`; the key is issued when the mod
/// registers.
static RAILWAY: RwLock<Option<AttachmentKey<Compound>>> = RwLock::new(None);

thread_local! {
    /// The railway was read from the attachment; nothing is written before.
    static LOADED: Cell<bool> = const { Cell::new(false) };
    /// Something changed since the last write.
    static DIRTY: Cell<bool> = const { Cell::new(false) };
}

/// Declares the railway attachment and keeps its key.
pub fn register(r: &mut dyn Registrar) {
    let descriptor =
        AttachmentDescriptor::new("create:railway", Compound::new).serialize(AttachmentCodec {
            encode: |data, _| Ok(Some(data.clone())),
            decode: |data, _| Ok(data.clone()),
        });
    match r.register_attachment_type(descriptor) {
        Ok(key) => {
            if let Ok(mut slot) = RAILWAY.write() {
                *slot = Some(key);
            }
        }
        Err(e) => crate::create_log!("[create] the railway attachment was refused: {e:?}"),
    }
}

/// Whether the railway was read from the attachment.
pub fn loaded() -> bool {
    LOADED.get()
}

/// Whether a column holding old keys has to wait: the trains and curves in them move into the
/// railway, which an overworld column reads itself and any other waits for the overworld to open.
/// Written without them first, they would be lost.
pub fn legacy_waits(lv: &mut ServerLevel<'_>, data: &Compound) -> bool {
    if !crate::glue::persist::holds_legacy(data) {
        return false;
    }
    open(lv);
    !loaded()
}

/// The world closed: the next one reads its railway again.
pub fn forget() {
    LOADED.set(false);
    DIRTY.set(false);
}

/// A test world counts as loaded (it has no attachment to read).
#[cfg(test)]
pub(crate) fn mark_loaded() {
    LOADED.set(true);
}

/// `markTracksDirty`: written at the next world save.
pub fn mark_unsaved() {
    DIRTY.set(true);
}

/// Whether the railway is written at the next save; then marks it saved.
#[cfg(test)]
pub(crate) fn take_unsaved() -> bool {
    DIRTY.replace(false)
}

/// `GlobalRailwayManager.loadTrackData`, once from the overworld's first tick: puts the saved
/// railway into the world and sits the trains' riders. Without a saved railway nothing is put;
/// the attachment being unreadable leaves the next tick to ask again. True when it loaded, for
/// the clients to be sent what a player who joined earlier missed.
pub fn open(lv: &mut ServerLevel<'_>) -> bool {
    if LOADED.get() || lv.dimension != "minecraft:overworld" || !crate::glue::world::is_open() {
        return false;
    }
    let Some(key) = RAILWAY.read().ok().and_then(|slot| slot.clone()) else {
        return false;
    };
    let data = match key.get_existing(&mut *lv.host, Holder::Level, |data| data.cloned()) {
        Ok(data) => data.unwrap_or_default(),
        Err(e) => {
            crate::create_log!("[create] reading the railway: {e:?}");
            return false;
        }
    };
    LOADED.set(true);
    let saved_trains = saved::trains_from_nbt(&*lv.host, 0, &data);
    let levels = saved::structure_levels(&data);
    let ids = with_world(|w| {
        saved::structure_from_nbt(w, &levels, &data);
        put_trains(w, saved_trains)
    })
    .unwrap_or_default();
    super::station_map::forget_maps();
    super::station_map::from_nbt(&data);
    for (id, c) in ids {
        cargo::from_nbt(lv, id, c.as_ref());
    }
    true
}

/// Puts saved trains into the world and sits their riders; the cargo each saved with it is
/// returned with the train's new id, for `cargo::from_nbt` once the world is not borrowed.
pub fn put_trains(
    w: &mut create_engine::world::CreateWorld,
    saved: Vec<(TrainOnTrack, saved::Riders, Option<Tag>)>,
) -> Vec<(u32, Option<Tag>)> {
    let mut homes = Vec::with_capacity(saved.len());
    let mut held = Vec::with_capacity(saved.len());
    let mut trains = Vec::with_capacity(saved.len());
    for (train, riders, cargo) in saved {
        homes.push(train.level(&w.railway.net));
        held.push((riders, cargo));
        trains.push(train);
    }
    let ids = w.load_trains(trains);
    let mut cargo = Vec::with_capacity(ids.len());
    for ((id, home), (riders, held)) in ids.into_iter().zip(homes).zip(held) {
        riding::riders_loaded(home, id, riders);
        cargo.push((id, held));
    }
    cargo
}

/// `SavedData.save`: writes the railway when it changed, as the world starts saving.
pub fn flush(lv: &mut ServerLevel<'_>) {
    // A seated mob's only copy is the train's: written at every save while one sits.
    let dirty = DIRTY.get() || riding::any_seated_mob(&*lv.host);
    if !dirty || !LOADED.get() || lv.dimension != "minecraft:overworld" {
        return;
    }
    let Some(key) = RAILWAY.read().ok().and_then(|slot| slot.clone()) else {
        return;
    };
    // `Carriage.write` saves its seated mobs' data as it is now.
    let ids: Vec<u32> = with_world(|w| w.railway.trains_to_save().iter().map(|t| t.id).collect())
        .unwrap_or_default();
    let mut riders: std::collections::HashMap<u32, saved::Riders> = ids
        .into_iter()
        .map(|id| (id, riding::riders_to_save(lv.host, id)))
        .collect();
    let Some((trains, mut data)) = with_world(|w| {
        (
            w.railway.trains_to_save().to_vec(),
            saved::structure_to_nbt(w),
        )
    }) else {
        return;
    };
    data.insert(
        "trains".into(),
        saved::trains_to_nbt(
            &*lv.host,
            &trains,
            &mut |id| riders.remove(&id).unwrap_or_default(),
            &|t| cargo::to_nbt(lv, t.id, t.cars.len()),
        ),
    );
    super::station_map::to_nbt(&mut data);
    match key.set(&mut *lv.host, Holder::Level, data) {
        Ok(_) => DIRTY.set(false),
        Err(e) => crate::create_log!("[create] saving the railway: {e:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::railway::Trains;
    use super::super::saved;
    use super::super::test_server::{TestServer, isolated_assembly};
    use super::{flush, forget, legacy_waits, mark_unsaved, open, register};
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::world::{with_test_world, with_world};
    use crate::platform::{Compound, Tag};
    use create_engine::network::Place;
    use create_engine::schedule::Runtime;
    use create_engine::track::TrackShape;
    use create_engine::trains::{Railway, Train, TrainOnTrack};

    fn at(x: i32) -> Place {
        Place {
            dim: 0,
            pos: [x, 64, 0],
        }
    }

    /// A one-carriage train on a straight of track along x, running east at `speed`.
    fn straight(speed: f64) {
        with_world(|w| {
            for x in -40..=40 {
                w.railway.set_track(at(x), TrackShape::Xo);
            }
            w.ensure_railway();
            let mut train = Train::on_bogeys(&w.railway.net, &[at(-20)], [1.0, 0.0, 0.0])
                .expect("on the track");
            train.speed = speed;
            let id = w.railway.next_id();
            w.railway.trains.push(TrainOnTrack {
                id,
                train,
                cars: vec![Vec::new()],
                heading: [1, 0],
                schedule: None,
                runtime: Runtime::new(),
                idle: 0,
                sent_tick: 0,
                sent_edge: usize::MAX,
                fresh: true,
                name: "Express".into(),
                icon: 0,
                players: 0,
                probes: Default::default(),
                conductors: Vec::new(),
                block_conductors: Vec::new(),
            });
        })
        .expect("a world");
    }

    fn front(w: &create_engine::world::CreateWorld) -> [f64; 3] {
        let t = &w.railway.trains[0];
        t.train.points[0].at(&w.railway.net.graph)
    }

    #[test]
    fn a_train_keeps_moving_after_its_column_unloads() {
        isolated_assembly(
            "glue::trains::railway_data::tests::a_train_keeps_moving_after_its_column_unloads",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register);
                with_test_world(world, || {
                    straight(0.5);
                    let before = with_world(|w| front(w)).unwrap();
                    // The column it stands in leaves.
                    s.unloaded.insert([-2, 0]);
                    s.unloaded.insert([-1, 0]);
                    let mut lv = s.level();
                    for _ in 0..10 {
                        super::super::railway::tick_trains(&mut lv);
                    }
                    let after = with_world(|w| front(w)).unwrap();
                    assert!(after[0] > before[0] + 1.0, "{before:?} -> {after:?}");
                    assert_eq!(with_world(|w| w.railway.trains.len()), Some(1));
                });
            },
        );
    }

    #[test]
    fn the_railway_round_trips_through_the_level_attachment() {
        isolated_assembly(
            "glue::trains::railway_data::tests::the_railway_round_trips_through_the_level_attachment",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register);
                with_test_world(world, || {
                    let mut lv = s.level();
                    open(&mut lv);
                    straight(0.0);
                    let picked = create_engine::network::Target {
                        track: [3, 64, 0],
                        front: true,
                        bezier: Some(create_engine::network::Bezier {
                            key: [11, 64, 8],
                            segment: 4,
                        }),
                    };
                    with_world(|w| {
                        w.railway.add_station(at(3));
                        w.railway.set_target(at(3), Some(picked));
                        w.railway.add_signal(
                            at(8),
                            create_engine::network::SignalType::Cross,
                            false,
                        );
                    });
                    mark_unsaved();
                    flush(&mut lv);
                    // A new run of the server: the railway is empty until the attachment is read.
                    with_world(|w| w.railway = Railway::default());
                    forget();
                    open(&mut lv);
                    with_world(|w| {
                        assert_eq!(w.railway.tracks.len(), 81);
                        assert_eq!(w.railway.stations.len(), 1);
                        // A station's pick is kept even where its block is not loaded.
                        assert_eq!(w.railway.targets.get(&at(3)), Some(&picked));
                        assert_eq!(w.railway.signals.len(), 1);
                        assert_eq!(w.railway.trains.len(), 1);
                        assert_eq!(w.railway.trains[0].name, "Express");
                        // The id counter came back with the railway: the loaded train took
                        // the next ids, so a new train can't take one that was already given.
                        let next = w.railway.next_id();
                        assert!(next > 2, "ids go on after a reload: {next}");
                    })
                    .expect("a world");
                });
            },
        );
    }

    #[test]
    fn the_markers_survive_a_second_save_that_does_not_touch_them() {
        isolated_assembly(
            "glue::trains::railway_data::tests::the_markers_survive_a_second_save_that_does_not_touch_them",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register);
                with_test_world(world, || {
                    let mut lv = s.level();
                    open(&mut lv);
                    straight(0.0);
                    let marker = create_engine::station_map::Marker {
                        source: Place {
                            dim: 0,
                            pos: [1, 64, 0],
                        },
                        target: [2, 64, 3],
                        name: "Home".into(),
                    };
                    with_world(|w| w.railway.station_markers.insert(9, vec![marker.clone()]));
                    mark_unsaved();
                    flush(&mut lv);
                    // The next save is of other railway changes; the markers are written again.
                    mark_unsaved();
                    flush(&mut lv);
                    with_world(|w| w.railway = Railway::default());
                    forget();
                    open(&mut lv);
                    with_world(|w| {
                        assert_eq!(w.railway.station_markers.get(&9), Some(&vec![marker]));
                    })
                    .expect("a world");
                });
            },
        );
    }

    #[test]
    fn a_moving_train_is_written_when_the_world_saves() {
        isolated_assembly(
            "glue::trains::railway_data::tests::a_moving_train_is_written_when_the_world_saves",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register);
                with_test_world(world, || {
                    let mut lv = s.level();
                    open(&mut lv);
                    straight(0.5);
                    for _ in 0..200 {
                        super::super::railway::tick_trains(&mut lv);
                    }
                    let moved = with_world(|w| front(w)).unwrap();
                    let key = super::RAILWAY.read().unwrap().clone().expect("registered");
                    let stored = |lv: &mut super::ServerLevel<'_>| {
                        key.get_existing(&mut *lv.host, crate::platform::Holder::Level, |d| {
                            d.cloned()
                        })
                        .expect("readable")
                    };
                    assert!(stored(&mut lv).is_none(), "written before the save");
                    Trains.world_save_start(&mut lv);
                    assert!(stored(&mut lv).is_some(), "not written at the save");
                    with_world(|w| w.railway = Railway::default());
                    forget();
                    open(&mut lv);
                    let loaded = with_world(|w| {
                        w.ensure_railway();
                        let Railway { trains, net, .. } = &mut w.railway;
                        assert!(trains[0].train.bind(net), "back on the track");
                        front(w)
                    })
                    .unwrap();
                    assert!(
                        (loaded[0] - moved[0]).abs() < 1e-6,
                        "{moved:?} -> {loaded:?}"
                    );
                });
            },
        );
    }

    #[test]
    fn an_old_nether_column_waits_for_the_railway_and_keeps_its_keys() {
        isolated_assembly(
            "glue::trains::railway_data::tests::an_old_nether_column_waits_for_the_railway_and_keeps_its_keys",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register);
                with_test_world(world, || {
                    let old = Compound::from([("trains".into(), Tag::List(Vec::new()))]);
                    // The Nether's column loads before the overworld has read the railway.
                    assert!(legacy_waits(
                        &mut s.level_as(1, "minecraft:the_nether"),
                        &old
                    ));
                    // A column without old keys has nothing to wait for.
                    assert!(!legacy_waits(
                        &mut s.level_as(1, "minecraft:the_nether"),
                        &Compound::new()
                    ));
                    // An overworld column reads the railway itself, then moves its keys.
                    assert!(!legacy_waits(&mut s.level(), &old));
                    assert!(super::loaded());
                    // The Nether column asked for again no longer waits.
                    assert!(!legacy_waits(
                        &mut s.level_as(1, "minecraft:the_nether"),
                        &old
                    ));
                });
            },
        );
    }

    #[test]
    fn an_old_column_save_is_moved_over_once() {
        isolated_assembly(
            "glue::trains::railway_data::tests::an_old_column_save_is_moved_over_once",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register);
                with_test_world(world, || {
                    straight(0.0);
                    let lv = s.level();
                    let trains = with_world(|w| {
                        saved::trains_to_nbt(
                            &*lv.host,
                            &w.railway.trains,
                            &mut |_| Vec::new(),
                            &|_| None,
                        )
                    })
                    .expect("a world");
                    with_world(|w| w.railway.trains.clear());
                    // As a column's attachment held it before the railway was kept with the level:
                    // no levels named.
                    let Tag::List(mut list) = trains else {
                        panic!("not a list");
                    };
                    let Tag::Compound(c) = &mut list[0] else {
                        panic!("not a train");
                    };
                    c.remove(&"dimensions".into());
                    c.remove(&"dims".into());
                    let old = Compound::from([("trains".into(), Tag::List(list))]);
                    assert!(crate::glue::persist::holds_legacy(&old));
                    let mut lv = s.level();
                    open(&mut lv);
                    Trains.chunk_load(&mut lv, [0, 0], &old);
                    assert_eq!(with_world(|w| w.railway.trains.len()), Some(1));
                    // It is in the level's railway now: a later run finds the one train there,
                    // and the column (rewritten without it) does not give it again.
                    flush(&mut lv);
                    with_world(|w| w.railway = Railway::default());
                    forget();
                    open(&mut lv);
                    assert_eq!(with_world(|w| w.railway.trains.len()), Some(1));
                });
            },
        );
    }
}
