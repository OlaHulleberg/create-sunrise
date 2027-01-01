//! The railway of a world Create for Java made. Its tracks, signals and observers come with their
//! blocks; what a station is called, whether it is in assembly mode and what waits for its postboxes
//! is only in Java's own file (`create_tracks.dat`), or in a station's block while its track is
//! broken (`TrackTargetingBehaviour.migrationData`).

use super::super::server::ServerLevel;
use super::super::world::{level_index, with_world};
use super::super::world_data::javas_railway;
use super::{assembly, javas_trains, railway_data, saved};
use crate::platform::{Compound, ServerHost, Tag};
use create_engine::Block;
use create_engine::network::Place;
use create_engine::trains::AwaitedStation;

/// Ticks between two looks at the columns stations wait for.
const LOOK: i64 = 20;

/// Takes what only the file has: of its stations once in a world, the port's railway keeping which
/// parts of it were read, and its trains until each has come ([`javas_trains`]). `had` is whether
/// the world had a railway of the port's. A file that can't be read is asked again as the world next
/// opens. True when something was read that the port's railway keeps.
pub(super) fn read(host: &dyn ServerHost, had: bool) -> bool {
    let part = saved::JAVAS_POINTS;
    let trains = javas_trains::opened(host, had);
    let points = with_world(|w| w.railway.javas_read.contains(part)) == Some(false);
    if !trains && !points {
        return false;
    }
    let Some((file, railway)) = javas_railway(host) else {
        return false;
    };
    let (raw, railway) = match railway {
        Ok(read) => read,
        Err(e) => {
            log::warn!("create: {} can't be read: {e}", file.display());
            if trains {
                javas_trains::unread(host);
            }
            return false;
        }
    };
    if trains {
        let waiting = javas_trains::await_trains(&raw, &railway);
        if waiting > 0 {
            log::info!("create: {waiting} trains of Create for Java wait for their chunks");
        }
    }
    drop(raw);
    if !points {
        return false;
    }
    let station = |s: &create_engine::java_railway::Station| {
        let dim = level_index(railway.level(s)?)?;
        let station = AwaitedStation {
            name: Some(s.name.clone()),
            assembling: s.assembling,
        };
        Some((Place { dim, pos: s.pos }, station))
    };
    let stations: Vec<_> = railway.stations.iter().filter_map(station).collect();
    let read = stations.len();
    let waiting = with_world(|w| {
        w.railway.await_stations(stations);
        w.railway.javas_read.insert(part.to_owned());
        w.railway.awaited.len()
    });
    log::info!(
        "create: read {read} stations in Create for Java's {}, {} of them for when their chunks \
         load",
        file.display(),
        waiting.unwrap_or(0),
    );
    true
}

/// The stations of the file whose column is here: one in assembly mode enters it once its track is
/// there too, and one whose block is gone is let go.
pub(super) fn settle(lv: &mut ServerLevel<'_>) {
    if lv.game_time() % LOOK != 0 {
        return;
    }
    let dim = lv.dim;
    let waiting: Vec<Place> = with_world(|w| {
        let all = w.railway.awaited.keys();
        all.copied().filter(|p| p.dim == dim).collect()
    })
    .unwrap_or_default();
    for at in waiting {
        let pos = at.pos;
        if !lv.is_loaded(pos) {
            continue;
        }
        let gone = lv.create_block(pos) != Some(Block::TrackStation);
        let (known, train) = with_world(|w| {
            let r = &w.railway;
            (r.stations.contains_key(&at), r.present_train(at).is_some())
        })
        .unwrap_or_default();
        let done = gone
            || known
                && !train
                && (assembly::assembling(dim, pos) || assembly::enter_assembly(lv, pos, None));
        if done {
            with_world(|w| w.railway.awaited.remove(&at));
            railway_data::mark_unsaved();
        }
    }
}

/// What the block of the station at `pos` kept of its point as its track broke (`Migrate`), which
/// Java's file doesn't have. True when it had some: [`forget_migrated`] takes it from the block.
pub(super) fn migrated(lv: &mut ServerLevel<'_>, pos: [i32; 3], data: &Compound) -> bool {
    let Some(Tag::Compound(point)) = data.get(&MIGRATE.into()) else {
        return false;
    };
    let at = Place { dim: lv.dim, pos };
    with_world(|w| {
        if let Some(Tag::String(name)) = point.get(&"Name".into()) {
            w.railway.name_unnamed(at, name.to_string_lossy());
        }
        if matches!(point.get(&"Assembling".into()), Some(Tag::Byte(1))) {
            let due = AwaitedStation {
                name: None,
                assembling: true,
            };
            w.railway.awaited.insert(at, due);
        }
    });
    crate::glue::packages::station_migrated(lv, pos, point);
    railway_data::mark_unsaved();
    true
}

/// The stations at `all` lose what [`migrated`] took once the port's own files have it: their
/// column can be on disk long before the next world save.
pub(super) fn forget_migrated(lv: &mut ServerLevel<'_>, all: &[[i32; 3]]) {
    if all.is_empty()
        || !crate::glue::packages::save_station_ports(lv)
        || !railway_data::flush_change(lv)
    {
        return;
    }
    for pos in all {
        let Some(entity) = lv.host.block_entity(lv.level, *pos) else {
            continue;
        };
        if let Some(mut data) = entity.data(&*lv.host) {
            data.remove(&MIGRATE.into());
            let _ = entity.replace_data(&mut *lv.host, data);
        }
    }
}

const MIGRATE: &str = "Migrate";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::trains::tracks;
    use crate::glue::world::with_test_world;
    use crate::glue::world_data::tests::javas;
    use create_engine::track::TrackShape;
    use create_engine::trains::DEFAULT_STATION_NAME;
    use std::path::PathBuf;

    const STATION: &str = "create:track_station";
    /// Beside the track, in a column that is here.
    const HERE: [i32; 3] = [4, 64, 1];
    /// In one that comes later.
    const LATE: [i32; 3] = [40, 64, 1];
    const WORKS: [i32; 3] = [44, 64, 1];

    fn at(pos: [i32; 3]) -> Place {
        Place { dim: 0, pos }
    }

    fn station(pos: [i32; 3], name: &str, assembling: bool) -> Tag {
        Tag::compound([
            ("BlockEntityPos", Tag::IntArray(pos.to_vec())),
            ("BlockEntityDimension", Tag::Int(0)),
            ("Name", Tag::String(name.into())),
            ("Assembling", Tag::Byte(i8::from(assembling))),
        ])
    }

    fn file(stations: Vec<Tag>) -> Vec<u8> {
        let points = Tag::compound([("create:station", Tag::List(stations))]);
        let graph = Tag::compound([("Points", points)]);
        let level = Tag::compound([("Id", Tag::String("minecraft:overworld".into()))]);
        let data = Tag::compound([
            ("RailGraphs", Tag::List(vec![graph])),
            ("Trains", Tag::List(vec![Tag::Compound(Compound::new())])),
            ("DimensionPalette", Tag::List(vec![level])),
        ]);
        javas("", Compound::from([("data".into(), data)]))
    }

    fn in_world(test: &str, run: impl FnOnce(&mut TestServer, PathBuf)) {
        isolated_assembly(&format!("glue::trains::javas::tests::{test}"), || {
            let extra = [(STATION, 0)];
            let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                railway_data::register(r);
                crate::glue::packages::register_station_ports(r);
            });
            with_test_world(world, || {
                let world = s.world.as_ref().unwrap().path().to_owned();
                let file = world.join("data/create_tracks.dat");
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                with_world(|w| {
                    for x in 0..80 {
                        w.railway.set_track(at([x, 64, 0]), TrackShape::Xo);
                    }
                });
                run(&mut s, file);
            });
        });
    }

    /// The server stops and the world opens again.
    fn reopen(s: &mut TestServer) {
        railway_data::flush(&mut s.level());
        with_world(|w| w.railway = Default::default());
        railway_data::forget();
        assert!(railway_data::open(&mut s.level()));
    }

    fn name(pos: [i32; 3]) -> Option<String> {
        with_world(|w| w.railway.stations.get(&at(pos)).cloned()).unwrap()
    }

    fn come(pos: [i32; 3]) {
        with_world(|w| w.railway.add_station(at(pos)));
    }

    #[test]
    fn the_stations_of_a_world_of_java_s_are_read_once_and_wait_for_their_columns() {
        let test = "the_stations_of_a_world_of_java_s_are_read_once_and_wait_for_their_columns";
        in_world(test, |s, java| {
            let whole = file(vec![
                station(HERE, "Alpha", false),
                station(LATE, "Beta", false),
                station(WORKS, "Works", true),
            ]);
            std::fs::write(&java, &whole).unwrap();
            come(HERE);
            assert!(railway_data::open(&mut s.level()));
            assert_eq!(name(HERE).as_deref(), Some("Alpha"));
            assert_eq!(name(LATE), None, "no station without its block");
            assert_eq!(std::fs::read(&java).unwrap(), whole);
            // Twice, for a save that has it from the port's own file.
            for _ in 0..2 {
                std::fs::write(&java, file(vec![station(LATE, "Other", false)])).unwrap();
                railway_data::mark_unsaved();
                reopen(s);
            }
            come(LATE);
            come(WORKS);
            assert_eq!(name(LATE).as_deref(), Some("Beta"));
            assert_eq!(name(WORKS).as_deref(), Some("Works"));
            // Its block and its track are here now: in assembly mode as it was.
            for pos in [LATE, WORKS] {
                s.place(pos, STATION);
            }
            assert!(!assembly::assembling(0, WORKS));
            settle(&mut s.level());
            assert!(assembly::assembling(0, WORKS));
            assert!(!assembly::assembling(0, LATE));
            assert_eq!(with_world(|w| w.railway.awaited.len()), Some(0));
        });
    }

    #[test]
    fn a_station_whose_block_is_gone_is_let_go_as_its_column_comes() {
        let test = "a_station_whose_block_is_gone_is_let_go_as_its_column_comes";
        in_world(test, |s, java| {
            std::fs::write(&java, file(vec![station(LATE, "Beta", false)])).unwrap();
            s.unloaded.insert([LATE[0] >> 4, LATE[2] >> 4]);
            assert!(railway_data::open(&mut s.level()));
            settle(&mut s.level());
            assert_eq!(with_world(|w| w.railway.awaited.len()), Some(1));
            s.unloaded.clear();
            settle(&mut s.level());
            assert_eq!(with_world(|w| w.railway.awaited.len()), Some(0));
            come(LATE);
            assert_eq!(name(LATE).as_deref(), Some(DEFAULT_STATION_NAME));
        });
    }

    #[test]
    fn a_damaged_railway_of_java_s_is_read_once_it_is_whole() {
        in_world(
            "a_damaged_railway_of_java_s_is_read_once_it_is_whole",
            |s, java| {
                let whole = file(vec![station(HERE, "Alpha", false)]);
                come(HERE);
                std::fs::write(&java, &whole[..whole.len() / 2]).unwrap();
                assert!(railway_data::open(&mut s.level()));
                assert_eq!(name(HERE).as_deref(), Some(DEFAULT_STATION_NAME));
                std::fs::write(&java, whole).unwrap();
                railway_data::mark_unsaved();
                reopen(s);
                assert_eq!(name(HERE).as_deref(), Some("Alpha"));
            },
        );
    }

    /// Its column can be on disk long before the next world save.
    #[test]
    fn a_station_whose_track_broke_keeps_what_its_block_told_until_it_is_on_disk() {
        let test = "a_station_whose_track_broke_keeps_what_its_block_told_until_it_is_on_disk";
        in_world(test, |s, _| {
            assert!(railway_data::open(&mut s.level()));
            crate::glue::packages::open_station_ports(&mut s.level());
            come(HERE);
            let Tag::Compound(mut point) = station(HERE, "Lost", true) else {
                panic!()
            };
            let port = Tag::compound([
                ("Pos", Tag::IntArray(vec![5, 64, 2])),
                ("OfflineBuffer", Tag::Compound(Compound::new())),
            ]);
            point.insert("Ports".into(), Tag::List(vec![port]));
            let data = Compound::from([
                (MIGRATE.into(), Tag::Compound(point)),
                ("Kept".into(), Tag::Int(1)),
            ]);
            s.place(HERE, STATION);
            s.stand_entity(HERE);
            s.set_entity_data(HERE, data.clone());
            let left = |s: &mut TestServer| {
                let lv = s.level();
                let entity = lv.host.block_entity(lv.level, HERE).unwrap();
                entity.data(&*lv.host).unwrap()
            };
            let world = s.world.as_ref().unwrap().path().to_owned();
            let folder = world.join("sunrise-mod-data/create");
            // Something is in the way of the port's file.
            std::fs::create_dir_all(folder.join("railway.nbt/in the way")).unwrap();
            tracks::note_loaded(0, HERE);
            tracks::sync(&mut s.level());
            assert_eq!(name(HERE).as_deref(), Some("Lost"));
            assert_eq!(left(s), data, "not written yet");
            std::fs::remove_dir_all(folder.join("railway.nbt")).unwrap();
            tracks::note_loaded(0, HERE);
            tracks::sync(&mut s.level());
            assert_eq!(left(s), Compound::from([("Kept".into(), Tag::Int(1))]));
            assert!(assembly::assembling(0, HERE), "and it was let go");
            assert!(folder.join("station_ports.nbt").is_file());
            with_world(|w| w.railway = Default::default());
            railway_data::forget();
            assert!(railway_data::open(&mut s.level()));
            assert_eq!(name(HERE).as_deref(), Some("Lost"));
            assert_eq!(
                crate::glue::packages::station_ports_at(0, HERE),
                [[5, 64, 2]]
            );
        });
    }
}
