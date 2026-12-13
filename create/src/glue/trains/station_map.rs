//! A station's marker on a filled map (`StationMapData`, `MapItemSavedDataMixin.addStationMarker`
//! and `toggleStation`, `StationMarker`): the glue reads the map and the station's track, calls
//! the engine's table (`create_engine::station_map`) and writes the toggle back, keeps the table
//! in the railway's saved data and sends clients each marker's place on its map, worked out on the
//! server as `addStationMarker` does (a client's map knows no centre), which they draw through
//! `map_decorations`.
//! The marker's name label is left out: `MapDecoration` carries no text.

use super::super::clients::PerClient;
use super::super::net;
use super::super::server::ServerLevel;
use super::super::world::with_world;
use crate::platform::{Compound, MapDecoration, MapInfo, PlayerRef, ServerHost, Tag};
use create_engine::network::Place;
use create_engine::station_map::Marker;
use std::cell::RefCell;
use std::collections::HashMap;

/// `TrackTargetingBehaviour.getPositionForMapMarker` for the station at `source`: its track
/// block, or on a curve the block holding its point (the graph built first, as it binds them,
/// and saved again once built).
fn map_marker_position(
    w: &mut create_engine::world::CreateWorld,
    source: Place,
) -> Option<[i32; 3]> {
    if w.ensure_railway() {
        super::railway_data::mark_unsaved();
    }
    let target = w.railway.net.bound.get(&source)?;
    let Some(b) = target.bezier else {
        return Some(target.track);
    };
    let curve = w
        .dims
        .get(source.dim)?
        .track_curves
        .at
        .get(&target.track)
        .and_then(|list| list.iter().find(|c| c.to == b.key));
    Some(curve.map_or(target.track, |c| {
        create_engine::track_target::curve_marker_block(&c.curve, b.segment)
    }))
}

/// Server to client: every map id's markers (each one's decoration place), sent whole on join,
/// after a load and after a change.
pub(super) const CHANNEL: &str = "create:station_maps";

/// The sprite Create's `AllMapDecorationTypes.STATION_MAP_DECORATION` draws, from the jar.
const SPRITE: &str = "create:map/decorations/station";

thread_local! {
    /// The client's copy: each map id's decoration places.
    static CLIENT: RefCell<HashMap<i32, Vec<[i8; 2]>>> = RefCell::new(HashMap::new());
    /// The server's read of each marked map's centre and scale.
    static FRAMES: RefCell<HashMap<i32, ([i32; 2], u8)>> = RefCell::new(HashMap::new());
}

/// The client left its world.
pub fn client_reset() {
    CLIENT.with_borrow_mut(HashMap::clear);
}

/// The station at `pos` when clicked with `stack`: `toggleStation`. True when the click was the
/// station's and the marker was added or removed.
pub fn toggle(lv: &mut ServerLevel<'_>, pos: [i32; 3], stack: &crate::platform::ItemStack) -> bool {
    let Some(Tag::Int(map)) =
        super::super::items::filters::component(&*lv.host, stack, "minecraft:map_id")
    else {
        return false;
    };
    let Some((center, scale)) = map_of(lv, map) else {
        return false;
    };
    FRAMES.with_borrow_mut(|f| f.insert(map, (center, scale)));
    let dim = lv.dim;
    let source = Place { dim, pos };
    let Some((target, name)) = with_world(|w| {
        let name = w.railway.stations.get(&source)?.clone();
        Some((map_marker_position(w, source)?, name))
    })
    .flatten() else {
        return false;
    };
    let outcome = with_world(|w| {
        create_engine::station_map::toggle(
            &mut w.railway.station_markers,
            map,
            source,
            target,
            &name,
            center,
            scale,
        )
    })
    .unwrap_or(create_engine::station_map::Toggle::OffMap);
    if outcome.changed() {
        mark_unsaved();
        broadcast(lv);
    }
    outcome.success()
}

/// The map's centre and scale, if the world has it.
fn map_of(lv: &ServerLevel<'_>, id: i32) -> Option<([i32; 2], u8)> {
    let mut found = None;
    lv.level
        .visit_map_data(&*lv.host, id, &mut |state| {
            found = Some((state.center, state.scale))
        })
        .ok()
        .flatten()?;
    found
}

/// Stations gone from the world (their markers checked as `checkBanners` does): the maps drop
/// them.
pub fn stations_removed(lv: &mut ServerLevel<'_>, gone: &[Place]) {
    if gone.is_empty() {
        return;
    }
    let changed = with_world(|w| {
        let mut changed = false;
        for place in gone {
            changed |=
                create_engine::station_map::station_removed(&mut w.railway.station_markers, *place);
        }
        changed
    })
    .unwrap_or(false);
    if changed {
        mark_unsaved();
        broadcast(lv);
    }
}

/// `checkStations`' re-validation, every ten ticks: a marker's station is looked at again; a
/// changed track target drops the marker, a station whose track is gone drops it.
pub fn refresh(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let entries: Vec<(i32, Place)> = with_world(|w| {
        w.railway
            .station_markers
            .iter()
            .flat_map(|(id, list)| {
                list.iter()
                    .filter(|m| m.source.dim == dim)
                    .map(move |m| (*id, m.source))
            })
            .collect()
    })
    .unwrap_or_default();
    if entries.is_empty() {
        return;
    }
    type Update = (i32, Place, Option<([i32; 3], String)>);
    let updates: Vec<Update> = entries
        .into_iter()
        .map(|(id, source)| {
            let found = with_world(|w| {
                let name = w.railway.stations.get(&source)?.clone();
                Some((map_marker_position(w, source)?, name))
            })
            .flatten();
            (id, source, found)
        })
        .collect();
    let changed = with_world(|w| {
        let mut changed = false;
        for (id, source, found) in updates {
            match found {
                Some((target, name)) => {
                    changed |= create_engine::station_map::check(
                        &mut w.railway.station_markers,
                        id,
                        source,
                        target,
                        &name,
                    );
                }
                None => {
                    changed |= create_engine::station_map::station_removed(
                        &mut w.railway.station_markers,
                        source,
                    );
                }
            }
        }
        changed
    })
    .unwrap_or(false);
    if changed {
        mark_unsaved();
        broadcast(lv);
    }
}

/// The railway's next write carries the markers (the table is written every save).
pub fn mark_unsaved() {
    super::railway_data::mark_unsaved();
}

/// The markers as the railway's saved data holds them: per map, its id and each marker's level,
/// station block, target (x, y and z) and name. Written every save, an empty list included.
pub fn to_nbt(data: &mut Compound) {
    let maps = with_world(|w| {
        w.railway
            .station_markers
            .iter()
            .filter(|(_, markers)| !markers.is_empty())
            .map(|(id, markers)| {
                let mut ints = Vec::with_capacity(2 + markers.len() * 7);
                ints.push(*id);
                ints.push(markers.len() as i32);
                let names = markers
                    .iter()
                    .map(|m| {
                        ints.extend_from_slice(&[
                            m.source.dim as i32,
                            m.source.pos[0],
                            m.source.pos[1],
                            m.source.pos[2],
                            m.target[0],
                            m.target[1],
                            m.target[2],
                        ]);
                        Tag::String(m.name.as_str().into())
                    })
                    .collect();
                let mut map = Compound::new();
                map.insert("markers".into(), Tag::IntArray(ints));
                map.insert("names".into(), Tag::List(names));
                Tag::Compound(map)
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    data.insert("station_markers".into(), Tag::List(maps));
}

/// Reads the markers the railway saved.
pub fn from_nbt(data: &Compound) {
    let mut maps: HashMap<i32, Vec<Marker>> = HashMap::new();
    if let Some(Tag::List(list)) = data.get(&"station_markers".into()) {
        for entry in list {
            // A map written before names has its integer records alone.
            let (ints, names) = match entry {
                Tag::IntArray(ints) => (ints.as_slice(), Vec::new()),
                Tag::Compound(map) => {
                    let Some(Tag::IntArray(ints)) = map.get(&"markers".into()) else {
                        continue;
                    };
                    let names = match map.get(&"names".into()) {
                        Some(Tag::List(list)) => list
                            .iter()
                            .filter_map(|name| match name {
                                Tag::String(s) => Some(s.to_string_lossy()),
                                _ => None,
                            })
                            .collect(),
                        _ => Vec::new(),
                    };
                    (ints.as_slice(), names)
                }
                _ => continue,
            };
            let Some(&id) = ints.first() else { continue };
            let Some(&count) = ints.get(1) else { continue };
            let records = ints.get(2..).unwrap_or_default().as_chunks::<7>().0;
            maps.insert(
                id,
                records
                    .iter()
                    .take(count.max(0) as usize)
                    .enumerate()
                    .map(|(i, r)| Marker {
                        source: Place {
                            dim: r[0].max(0) as usize,
                            pos: [r[1], r[2], r[3]],
                        },
                        target: [r[4], r[5], r[6]],
                        name: names.get(i).cloned().unwrap_or_default(),
                    })
                    .collect(),
            );
        }
    }
    with_world(|w| {
        // Markers saved before names take their station's current name.
        for markers in maps.values_mut() {
            for marker in markers {
                if marker.name.is_empty()
                    && let Some(name) = w.railway.stations.get(&marker.source)
                {
                    marker.name = name.clone();
                }
            }
        }
        w.railway.station_markers = maps;
    });
}

/// The world opened: the maps are read again as their markers are sent.
pub fn forget_maps() {
    FRAMES.with_borrow_mut(HashMap::clear);
}

/// The marker table for a client: the map ids and each marker's decoration place on its map
/// (`addStationMarker`), those off their map or on a map not yet read left out.
fn encode() -> Vec<u8> {
    let (ids, places) = with_world(|w| {
        FRAMES.with_borrow(|frames| {
            let mut ids = Vec::new();
            let mut places = Vec::new();
            for (id, markers) in &w.railway.station_markers {
                let Some(&(center, scale)) = frames.get(id) else {
                    continue;
                };
                let shown: Vec<[i8; 2]> = markers
                    .iter()
                    .filter_map(|m| create_engine::station_map::decoration(center, scale, m.target))
                    .collect();
                if shown.is_empty() {
                    continue;
                }
                ids.push(*id);
                places.push(shown.len() as i32);
                places.extend(shown.iter().flat_map(|p| p.map(i32::from)));
            }
            (ids, places)
        })
    })
    .unwrap_or_default();
    let mut w = crate::platform::wire::Writer::new();
    w.put(&ids);
    w.put(&places);
    w.into_bytes()
}

/// A client's copy of the marker table.
pub fn from_server(data: &[u8]) {
    let mut r = crate::platform::wire::Reader::new(data);
    let Ok(ids) = r.take::<Vec<i32>>() else {
        return;
    };
    let Ok(flat) = r.take::<Vec<i32>>() else {
        return;
    };
    if !r.rest().is_empty() {
        return;
    }
    let mut at = 0;
    let mut maps = HashMap::new();
    for id in ids {
        let Some(&count) = flat.get(at) else {
            return;
        };
        at += 1;
        let count = count.max(0) as usize;
        let Some(rest) = flat.get(at..at + count * 2) else {
            return;
        };
        at += count * 2;
        maps.insert(
            id,
            rest.as_chunks::<2>()
                .0
                .iter()
                .map(|p| p.map(|v| v.clamp(i8::MIN.into(), i8::MAX.into()) as i8))
                .collect(),
        );
    }
    if at != flat.len() {
        return;
    }
    CLIENT.with_borrow_mut(|c| *c = maps);
}

thread_local! {
    /// The players whose clients have the table, kept current by [`broadcast`].
    static SENT: PerClient<()> = PerClient::default();
}

/// Sends the table to a player who joined or came into another level.
pub fn send_all(host: &mut dyn ServerHost, player: PlayerRef) {
    if !SENT.with(|s| s.tell(player, &())) {
        return;
    }
    net::send_latest_to_players(host, &[player], CHANNEL, &[], &encode());
}

/// Sends the table to every player after a change or a load, reading the centre and scale of
/// each marked map not read yet.
pub fn broadcast(lv: &mut ServerLevel<'_>) {
    let unread: Vec<i32> = with_world(|w| {
        FRAMES.with_borrow(|f| {
            w.railway
                .station_markers
                .keys()
                .filter(|id| !f.contains_key(id))
                .copied()
                .collect()
        })
    })
    .unwrap_or_default();
    for id in unread {
        if let Some(frame) = map_of(lv, id) {
            FRAMES.with_borrow_mut(|f| f.insert(id, frame));
        }
    }
    let players = lv.host.players().server_players();
    net::send_latest_to_players(lv.host, &players, CHANNEL, &[], &encode());
}

/// `addStationMarker`'s decorations on the map being drawn, placed by the server.
pub fn decorations(map: &MapInfo<'_>, out: &mut Vec<MapDecoration>) {
    CLIENT.with_borrow(|c| {
        let Some(places) = c.get(&map.id) else {
            return;
        };
        for &[x, y] in places {
            out.push(MapDecoration {
                sprite: SPRITE.to_owned(),
                x,
                y,
                rot: 0,
                shown_on_frame: true,
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::{states, world::with_test_world};
    use create_engine::world::{CreateWorld, StateTable};

    fn world() -> CreateWorld {
        CreateWorld::new(StateTable::new(
            states::FIRST,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        ))
    }

    #[test]
    fn the_marker_table_round_trips_to_a_client() {
        with_test_world(world(), || {
            with_world(|w| {
                w.railway.station_markers.clear();
                w.railway.station_markers.insert(
                    7,
                    vec![
                        Marker {
                            source: Place {
                                dim: 0,
                                pos: [10, 64, -4],
                            },
                            target: [12, 64, -4],
                            name: "Home".into(),
                        },
                        Marker {
                            source: Place {
                                dim: 0,
                                pos: [20, 64, 8],
                            },
                            target: [20, 64, 9],
                            name: "Home".into(),
                        },
                    ],
                );
            });
            // A map centred away from 0, as a client's own copy can't tell.
            FRAMES.with_borrow_mut(|f| f.insert(7, ([16, 0], 0)));
            client_reset();
            from_server(&encode());
            CLIENT.with_borrow(|c| {
                assert_eq!(c.get(&7), Some(&vec![[-7, -7], [8, 18]]));
            });
        });
    }

    #[test]
    fn a_player_who_came_into_a_level_is_sent_the_table() {
        use crate::glue::subsystem::Subsystem as _;
        let mut s = super::super::test_server::TestServer::with_states(&[("minecraft:air", 0)]);
        s.join(1);
        let player = crate::platform::prelude::PlayersHost::player(&s, 1).unwrap();
        with_test_world(world(), || {
            super::super::Trains.player_entered_level(&mut s, player);
        });
        assert_eq!(s.sent, [(1, CHANNEL.to_owned(), encode())]);
    }

    #[test]
    fn a_client_that_started_over_is_sent_the_table_again() {
        crate::glue::clients::tests::told_again(CHANNEL, |s, p| {
            with_test_world(world(), || send_all(s, p));
        });
    }

    #[test]
    fn a_malformed_marker_table_is_left_out() {
        client_reset();
        from_server(&[1, 2, 3]);
        CLIENT.with_borrow(|c| assert!(c.is_empty()));
    }

    #[test]
    fn the_railway_nbt_round_trips_the_markers() {
        with_test_world(world(), || {
            with_world(|w| {
                w.railway.station_markers.clear();
                w.railway.station_markers.insert(
                    3,
                    vec![Marker {
                        source: Place {
                            dim: 1,
                            pos: [1, 70, 2],
                        },
                        target: [4, 64, 5],
                        name: "Home".into(),
                    }],
                );
            });
            let mut data = Compound::new();
            to_nbt(&mut data);
            with_world(|w| w.railway.station_markers.clear());
            from_nbt(&data);
            with_world(|w| {
                assert_eq!(
                    w.railway.station_markers.get(&3),
                    Some(&vec![Marker {
                        source: Place {
                            dim: 1,
                            pos: [1, 70, 2],
                        },
                        target: [4, 64, 5],
                        name: "Home".into(),
                    }])
                );
            });
        });
    }

    #[test]
    fn markers_saved_before_names_take_their_stations_name() {
        with_test_world(world(), || {
            let source = Place {
                dim: 1,
                pos: [1, 70, 2],
            };
            with_world(|w| w.railway.stations.insert(source, "Home".into()));
            let mut data = Compound::new();
            data.insert(
                "station_markers".into(),
                Tag::List(vec![Tag::IntArray(vec![3, 1, 1, 1, 70, 2, 4, 64, 5])]),
            );
            from_nbt(&data);
            with_world(|w| {
                assert_eq!(w.railway.station_markers[&3][0].name, "Home");
            });
        });
    }
}
