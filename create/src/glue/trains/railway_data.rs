//! The railway kept with the world (`RailwaySavedData`, `create_tracks` on the overworld's data
//! storage; `GlobalRailwayManager.loadTrackData` and `saveTrackData`): its trains and the track,
//! signals, stations and curves they run on are read when the world loads, tick whether or not
//! their columns are, and are saved in the world's folder (`world_data`). Only a carriage's entities and
//! a block's reads need a loaded column.
//!
//! Create encodes the data when the level saves (`RailwaySavedData.java:33`; `markTracksDirty`,
//! `GlobalRailwayManager.java:110-113`, every train tick at `Train.java:290`); the port writes it
//! when the server starts a world save, and as a train takes blocks from the world or gives them
//! back (`changes`).

use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::super::world_data::{WorldData, encoded, read_file};
use super::{cargo, changes, left_over, riding, saved, trades};
use crate::glue::contraptions::log as structures;
use crate::platform::{Compound, Registrar, ServerHost, Tag};
use create_engine::nbt_parts;
use create_engine::trains::TrainOnTrack;
use std::cell::Cell;
use std::collections::HashMap;
use std::io;

type Seated = HashMap<u32, saved::Riders>;

const FILE: &str = "railway.nbt";
/// The file's key for them.
pub(super) const TRAINS: &str = "trains";
static RAILWAY: WorldData = WorldData::new("create:railway", FILE);

thread_local! {
    /// The railway was read from the world; nothing is written before.
    static LOADED: Cell<bool> = const { Cell::new(false) };
    /// Something changed since the last write.
    static DIRTY: Cell<bool> = const { Cell::new(false) };
}

pub fn register(r: &mut dyn Registrar) {
    RAILWAY.register(r);
}

/// Whether the railway was read from the world.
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
    super::encoded::forget();
    super::javas_trains::forget();
    left_over::forget();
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

/// `GlobalRailwayManager.loadTrackData`, once as the world opens (its first save, else the
/// overworld's first tick): puts the saved
/// railway into the world and sits the trains' riders. Without a saved railway nothing is put;
/// its file being unreadable leaves the next tick to ask again. True when it loaded, for
/// the clients to be sent what a player who joined earlier missed.
pub fn open(lv: &mut ServerLevel<'_>) -> bool {
    if LOADED.get() || lv.dimension != "minecraft:overworld" || !crate::glue::world::is_open() {
        return false;
    }
    let Some(data) = RAILWAY.load(lv) else {
        return false;
    };
    let had = data.is_some();
    let data = data.unwrap_or_default();
    LOADED.set(true);
    left_over::from_nbt(&data);
    trades::railway_read(&data);
    let saved_trains = saved::trains_from_nbt(&*lv.host, 0, &data);
    let migrated_keys = saved_trains.iter().any(|(t, _, _)| t.key == 0);
    let levels = saved::structure_levels(&data);
    let key_salt = super::fresh_train_key_salt();
    let (ids, before) = with_world(|w| {
        // What came in before (a column's track) is written; the graph of what was saved isn't.
        let before = w.railway_stale();
        saved::structure_from_nbt(w, &levels, &data);
        let ids = put_trains(w, saved_trains, key_salt);
        if data.contains_key(&saved::STATIONS.into()) {
            w.railway.leave_lost_stations();
        }
        w.ensure_railway();
        w.railway.points_loaded();
        (ids, before)
    })
    .unwrap_or_default();
    let javas = super::javas::read(&*lv.host, had);
    if migrated_keys || before || javas {
        mark_unsaved();
    }
    let levels = with_world(|w| w.dims.len()).unwrap_or(0);
    for dim in 0..levels {
        if let Some(id) = super::super::world::level_id(dim)
            && let Some(mut at) = ServerLevel::new(&mut *lv.host, &id)
        {
            super::tracks::validate_loaded(&mut at);
            for chunk in crate::glue::columns_told(dim) {
                super::track_materials::column_loaded(&at, chunk);
            }
        }
    }
    super::station_map::forget_maps();
    super::station_map::from_nbt(&data);
    for (id, c) in ids {
        cargo::from_nbt(lv, id, c.as_ref());
    }
    changes::from_nbt(lv, &data);
    true
}

/// What the railway's file holds, before it opens; None when there is none or it can't be read.
pub(crate) fn peek(host: &dyn ServerHost) -> Option<Compound> {
    read_file(host, FILE)?.ok()?
}

/// Puts saved trains into the world and sits their riders; the cargo each saved with it is
/// returned with the train's new id, for `cargo::from_nbt` once the world is not borrowed.
pub fn put_trains(
    w: &mut create_engine::world::CreateWorld,
    saved: Vec<(TrainOnTrack, saved::Riders, Option<Tag>)>,
    salt: u64,
) -> Vec<(u32, Option<Tag>)> {
    let mut homes = Vec::with_capacity(saved.len());
    let mut held = Vec::with_capacity(saved.len());
    let mut trains = Vec::with_capacity(saved.len());
    for (train, riders, cargo) in saved {
        homes.push(train.level(&w.railway.net));
        held.push((riders, cargo));
        trains.push(train);
    }
    let ids = w.load_trains(trains, salt);
    let mut cargo = Vec::with_capacity(ids.len());
    for ((id, home), (riders, held)) in ids.into_iter().zip(homes).zip(held) {
        riding::riders_loaded(home, id, riders);
        cargo.push((id, held));
    }
    cargo
}

/// `SavedData.save`: writes the railway when it changed, as the world starts saving. False when
/// it changed and wasn't written.
pub fn flush(lv: &mut ServerLevel<'_>) -> bool {
    write(lv, true)
}

/// Writes it at once as a train takes blocks from the world or gives them back (`changes`), in
/// the tick: its seated mobs as their seats last kept them.
pub fn flush_change(lv: &mut ServerLevel<'_>) -> bool {
    write(lv, false)
}

/// Seated mobs are saved `fresh`, else as their seats kept them.
fn write(lv: &mut ServerLevel<'_>, fresh: bool) -> bool {
    // A seated mob's only copy is the train's: written at every save while one sits.
    if !DIRTY.get() && !riding::any_seated_mob(&*lv.host) {
        return true;
    }
    if !LOADED.get() {
        return false;
    }
    let Some((trains, mut data)) = with_world(|w| {
        (
            w.railway.trains_to_save().to_vec(),
            saved::structure_to_nbt(w),
        )
    }) else {
        return false;
    };
    super::station_map::to_nbt(&mut data);
    changes::unnamed_to_nbt(&mut data);
    left_over::to_nbt(&mut data);
    trades::look(&*lv.host, true);
    trades::to_railway(&mut data);
    let with_log = structures::to_railway(&mut data);
    let raw = encode(lv, &trains, data, fresh);
    let saved = RAILWAY.save_encoded(&*lv.host, raw);
    if saved {
        trades::railway_written();
        structures::railway_written(with_log);
        DIRTY.set(false);
        riding::all_saved();
        changes::file_written(lv);
    }
    saved
}

/// The file: `data`, all `trains` and the changes.
fn encode(
    lv: &mut ServerLevel<'_>,
    trains: &[TrainOnTrack],
    data: Compound,
    fresh: bool,
) -> io::Result<Vec<u8>> {
    let mut riders = riders(lv, trains, fresh);
    #[cfg(test)]
    let whole = to_nbt(lv, trains, riders.clone());
    let mut file = encoded(&Tag::Compound(data))?;
    let trains = super::encoded::trains(lv, trains, |id| riders.remove(&id).unwrap_or_default())?;
    nbt_parts::insert(&mut file, TRAINS, &trains);
    changes::encode(&*lv.host, &mut file)?;
    #[cfg(test)]
    tests::is_whole(lv, &file, &whole);
    Ok(file)
}

/// Who sits on each of `trains` (`Carriage.write` saves its seated mobs' data as it is now).
fn riders(lv: &mut ServerLevel<'_>, trains: &[TrainOnTrack], fresh: bool) -> Seated {
    let mut on = |t: &TrainOnTrack| (t.id, riding::riders_to_save(lv.host, t.id, fresh));
    trains.iter().map(&mut on).collect()
}

/// `trains` as the file keeps them, with who sits on them and what they carry.
fn to_nbt(lv: &ServerLevel<'_>, trains: &[TrainOnTrack], mut riders: Seated) -> Tag {
    saved::trains_to_nbt(
        &*lv.host,
        trains,
        &mut |id| riders.remove(&id).unwrap_or_default(),
        &|t| cargo::to_nbt(lv, t.id, t.cars.len()),
    )
}

/// Train `id` as the file keeps it.
pub fn train_to_nbt(lv: &mut ServerLevel<'_>, id: u32) -> Option<Compound> {
    let trains = with_world(|w| w.railway.trains_to_save().to_vec())?;
    let train = trains.into_iter().find(|t| t.id == id)?;
    let train = [train];
    let riders = riders(lv, &train, true);
    match to_nbt(lv, &train, riders) {
        Tag::List(mut l) => match l.pop()? {
            Tag::Compound(c) => Some(c),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
pub(in crate::glue) mod tests {
    use super::super::railway::Trains;
    use super::super::test_server::{TestServer, isolated_assembly};
    use super::super::{changes, saved};
    use super::{flush, forget, legacy_waits, mark_unsaved, open, register};
    use crate::glue::server::ServerLevel;
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::world::{with_test_world, with_world};
    use crate::platform::{Compound, Tag};
    use create_engine::network::Place;
    use create_engine::schedule::Runtime;
    use create_engine::track::TrackShape;
    use create_engine::trains::{Railway, Train, TrainOnTrack};

    /// What was put together from parts kept since earlier writes is what is there now.
    pub(super) fn is_whole(lv: &ServerLevel<'_>, file: &[u8], trains: &Tag) {
        let (file, _) = Tag::from_network_bytes(file, Some(u64::MAX)).unwrap();
        let Tag::Compound(file) = file else {
            panic!("not a compound")
        };
        let file = crate::glue::nested::unpacked(&file);
        assert!(
            file.get(&super::TRAINS.into()) == Some(trains),
            "a stale train"
        );
        let changes = file.get(&changes::CHANGES.into());
        assert!(
            changes == changes::to_nbt(&*lv.host).as_ref(),
            "a stale change"
        );
    }

    fn at(x: i32) -> Place {
        Place {
            dim: 0,
            pos: [x, 64, 0],
        }
    }

    /// A one-carriage train on a straight of track along x, running east at `speed`.
    pub(in crate::glue) fn straight(speed: f64) -> u32 {
        with_world(|w| {
            for x in -40..=40 {
                w.railway.set_track(at(x), TrackShape::Xo);
            }
            w.ensure_railway();
            let mut train = Train::on_bogeys(&w.railway.net, &[at(-20)], [1.0, 0.0, 0.0])
                .expect("on the track");
            train.speed = speed;
            let id = w.railway.next_id();
            let key = w.railway.next_key(0x1234_5678_9abc_def0);
            w.railway.trains.push(TrainOnTrack {
                id,
                key,
                train,
                cars: vec![Vec::new()],
                heading: [1, 0],
                schedule: None,
                runtime: Runtime::new(),
                idle: 0,
                sent: Default::default(),
                way: Default::default(),
                fresh: true,
                name: "Express".into(),
                icon: 0,
                players: 0,
                probes: Default::default(),
                conductors: Vec::new(),
                block_conductors: Vec::new(),
            });
            id
        })
        .expect("a world")
    }

    pub(in crate::glue) fn front(w: &create_engine::world::CreateWorld) -> [f64; 3] {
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
    fn durable_train_keys_migrate_once_persist_on_reload_and_stay_distinct_for_new_trains() {
        isolated_assembly(
            "glue::trains::railway_data::tests::durable_train_keys_migrate_once_persist_on_reload_and_stay_distinct_for_new_trains",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register);
                with_test_world(world, || {
                    let mut lv = s.level();
                    open(&mut lv);
                    straight(0.0);
                    // Simulate a legacy save: zero out the train's key before flushing so no
                    // `"key"` field is written to NBT.
                    with_world(|w| {
                        w.railway.trains[0].key = 0;
                    });
                    mark_unsaved();
                    flush(&mut lv);

                    // Reload 1: legacy train receives a non-zero durable key once, and dirty is
                    // marked so it will be persisted on next save.
                    with_world(|w| w.railway = Railway::default());
                    forget();
                    open(&mut lv);
                    let (id1, key1) = with_world(|w| {
                        let t = &w.railway.trains[0];
                        (t.id, t.key)
                    })
                    .unwrap();
                    assert_ne!(key1, 0, "legacy train must receive a durable key");
                    assert!(
                        super::take_unsaved(),
                        "legacy key migration must mark railway dirty"
                    );
                    mark_unsaved();
                    flush(&mut lv);

                    // Reload 2: exact same durable key, fresh live u32 id.
                    with_world(|w| w.railway = Railway::default());
                    forget();
                    open(&mut lv);
                    let (id2, key2) = with_world(|w| {
                        let t = &w.railway.trains[0];
                        (t.id, t.key)
                    })
                    .unwrap();
                    assert_eq!(key2, key1, "durable key must persist across reload");
                    assert_ne!(id2, id1, "live u32 id still advances on reload");

                    // A newly assembled train gets a distinct durable key.
                    let key3 = with_world(|w| w.railway.next_key(0x1234_5678_9abc_def0)).unwrap();
                    assert_ne!(key3, 0);
                    assert_ne!(key3, key1);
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
                    let stored = |lv: &mut super::ServerLevel<'_>| {
                        super::RAILWAY.load(lv).expect("readable")
                    };
                    assert!(stored(&mut lv).is_none(), "written before the save");
                    Trains.world_save_start(&mut lv);
                    assert!(stored(&mut lv).is_some(), "not written at the save");
                    with_world(|w| w.railway = Railway::default());
                    forget();
                    // The save a world opens with comes before any tick.
                    Trains.world_save_start(&mut lv);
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

    /// #1305: a railway without trains or signals is written at the save after a curve is laid or
    /// goes, whichever way it goes: taken up (`CurvedTrackDestroyPacket`), with a track at either
    /// end (a player, `/setblock`, `/fill`, an explosion, a moving structure taking it) or forgotten
    /// for newer data. The world opened again has the curves it had.
    #[test]
    fn a_curve_laid_or_gone_is_written_at_the_next_save() {
        use create_engine::track_curves::Saved;
        isolated_assembly(
            "glue::trains::railway_data::tests::a_curve_laid_or_gone_is_written_at_the_next_save",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register);
                with_test_world(world, || {
                    let mut lv = s.level();
                    let curve = |to: [i32; 3]| {
                        let mut f = [0.0; 18];
                        f[..6].copy_from_slice(&[
                            0.5,
                            64.0,
                            0.5,
                            f64::from(to[0]) + 0.5,
                            64.0,
                            8.5,
                        ]);
                        f[6..12].copy_from_slice(&[1.0, 0.0, 0.0, 0.0, 0.0, -1.0]);
                        f[13] = 1.0;
                        f[16] = 1.0;
                        Saved::from_numbers([0, 64, 0, to[0], to[1], to[2]], f)
                    };
                    let ends = [[8, 64, 8], [-8, 64, 8], [16, 64, 8], [-16, 64, 8]];
                    let reopened = |lv: &mut super::ServerLevel<'_>| {
                        with_world(|w| {
                            w.railway = Railway::default();
                            w.dims[0].track_curves = Default::default();
                        });
                        forget();
                        Trains.world_save_start(lv);
                        let mut to: Vec<[i32; 3]> = with_world(|w| {
                            w.dims[0]
                                .track_curves
                                .drawn_from([0, 64, 0])
                                .iter()
                                .map(|c| c.to)
                                .collect()
                        })
                        .unwrap();
                        to.sort_unstable();
                        to
                    };
                    Trains.world_save_start(&mut lv);
                    with_world(|w| {
                        for to in ends {
                            w.dims[0].track_curves.add(curve(to));
                        }
                    });
                    // Written outside a save (a train taking blocks), the graph isn't built.
                    flush(&mut lv);
                    assert_eq!(with_world(|w| w.railway_stale()), Some(true));
                    Trains.world_save_start(&mut lv);
                    assert_eq!(with_world(|w| w.railway_stale()), Some(false));
                    let mut all = ends.to_vec();
                    all.sort_unstable();
                    assert_eq!(reopened(&mut lv), all, "laid");
                    let ways = [
                        "taken up",
                        "its far end gone",
                        "taken up from its far end",
                        "its track's newer data",
                    ];
                    for (i, way) in ways.into_iter().enumerate() {
                        with_world(|w| {
                            let c = &mut w.dims[0].track_curves;
                            match i {
                                0 => drop(c.remove_curve([0, 64, 0], [8, 64, 8])),
                                1 => drop(c.remove_at([-8, 64, 8])),
                                2 => drop(c.remove_curve([16, 64, 8], [0, 64, 0])),
                                _ => drop(c.load([0, 64, 0], Vec::new())),
                            }
                        });
                        let left: Vec<[i32; 3]> = with_world(|w| {
                            let mut to: Vec<[i32; 3]> = w.dims[0]
                                .track_curves
                                .drawn_from([0, 64, 0])
                                .iter()
                                .map(|c| c.to)
                                .collect();
                            to.sort_unstable();
                            to
                        })
                        .unwrap();
                        Trains.world_save_start(&mut lv);
                        assert_eq!(reopened(&mut lv), left, "{way}");
                    }
                    with_world(|w| w.dims[0].track_curves.add(curve(ends[0])));
                    Trains.world_save_start(&mut lv);
                    forget();
                    with_world(|w| {
                        w.railway = Railway::default();
                        w.dims[0].track_curves = Default::default();
                    });
                    open(&mut lv);
                    assert_eq!(with_world(|w| w.railway_stale()), Some(false));
                    super::super::railway::railway_ready();
                    assert!(!super::take_unsaved(), "opened as saved, nothing to write");
                    // A track read before the railway opened changed it: written.
                    forget();
                    with_world(|w| {
                        w.railway = Railway::default();
                        w.dims[0].track_curves = Default::default();
                        w.dims[0].track_curves.add(curve(ends[1]));
                    });
                    open(&mut lv);
                    assert!(super::take_unsaved(), "changed before the opening");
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
