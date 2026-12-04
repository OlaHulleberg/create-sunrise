//! A station's marker on a filled map (`StationMapData`, `MapItemSavedDataMixin.addStationMarker`
//! and `toggleStation`, `StationMarker`): the glue reads the map and the station's track, calls
//! the engine's table (`create_engine::station_map`) and writes the toggle back, keeps the table
//! in the railway's saved data and sends it to clients, which draw it through `map_decorations`.
//! The marker's name label is left out: `MapDecoration` carries no text.

use super::super::net;
use super::super::server::ServerLevel;
use super::super::world::with_world;
use crate::platform::{Compound, MapDecoration, MapInfo, PlayerRef, ServerHost, Tag};
use create_engine::network::{Place, target_track};
use create_engine::station_map::Marker;
use std::cell::RefCell;
use std::collections::HashMap;

/// Server to client: every map id's markers (the target block of each station), sent whole on
/// join, after a load and after a change.
pub(super) const CHANNEL: &str = "create:station_maps";

/// The sprite Create's `AllMapDecorationTypes.STATION_MAP_DECORATION` draws, from the jar.
const SPRITE: &str = "create:map/decorations/station";

thread_local! {
    /// The client's copy: each map id's target blocks.
    static CLIENT: RefCell<HashMap<i32, Vec<[i32; 2]>>> = RefCell::new(HashMap::new());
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
    let dim = lv.dim;
    let source = Place { dim, pos };
    let Some(target) = with_world(|w| {
        if !w.railway.stations.contains_key(&source) {
            return None;
        }
        target_track(&w.railway.tracks, source).map(|t| t.pos)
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
    let updates: Vec<(i32, Place, Option<[i32; 3]>)> = entries
        .into_iter()
        .map(|(id, source)| {
            let target =
                with_world(|w| target_track(&w.railway.tracks, source).map(|t| t.pos)).flatten();
            (id, source, target)
        })
        .collect();
    let changed = with_world(|w| {
        let mut changed = false;
        for (id, source, target) in updates {
            match target {
                Some(target) => {
                    changed |= create_engine::station_map::check(
                        &mut w.railway.station_markers,
                        id,
                        source,
                        target,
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
/// station block and target (x, y and z). Written every save, an empty list included.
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
                for m in markers {
                    ints.extend_from_slice(&[
                        m.source.dim as i32,
                        m.source.pos[0],
                        m.source.pos[1],
                        m.source.pos[2],
                        m.target[0],
                        m.target[1],
                        m.target[2],
                    ]);
                }
                Tag::IntArray(ints)
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    data.insert("station_markers".into(), Tag::List(maps));
}

/// Reads the markers the railway saved.
pub fn from_nbt(data: &Compound) {
    let mut maps = HashMap::new();
    if let Some(Tag::List(list)) = data.get(&"station_markers".into()) {
        for entry in list {
            let Tag::IntArray(ints) = entry else { continue };
            let Some(&id) = ints.first() else { continue };
            let Some(&count) = ints.get(1) else { continue };
            let records = ints.get(2..).unwrap_or_default().as_chunks::<7>().0;
            maps.insert(
                id,
                records
                    .iter()
                    .take(count.max(0) as usize)
                    .map(|r| Marker {
                        source: Place {
                            dim: r[0].max(0) as usize,
                            pos: [r[1], r[2], r[3]],
                        },
                        target: [r[4], r[5], r[6]],
                    })
                    .collect(),
            );
        }
    }
    with_world(|w| w.railway.station_markers = maps);
}

/// The marker table for a client: the map ids and their target blocks.
fn encode() -> Vec<u8> {
    let (ids, targets) = with_world(|w| {
        let mut ids = Vec::new();
        let mut targets = Vec::new();
        for (id, markers) in w
            .railway
            .station_markers
            .iter()
            .filter(|(_, m)| !m.is_empty())
        {
            ids.push(*id);
            targets.push(markers.len() as i32);
            targets.extend(markers.iter().flat_map(|m| [m.target[0], m.target[2]]));
        }
        (ids, targets)
    })
    .unwrap_or_default();
    let mut w = crate::platform::wire::Writer::new();
    w.put(&ids);
    w.put(&targets);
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
                .map(|p| [p[0], p[1]])
                .collect(),
        );
    }
    if at != flat.len() {
        return;
    }
    CLIENT.with_borrow_mut(|c| *c = maps);
}

/// Sends the table to a player who joined.
pub fn send_all(host: &mut dyn ServerHost, player: PlayerRef) {
    net::send_to_player(host, player, CHANNEL, &encode());
}

/// Sends the table to every player after a change or a load.
pub fn broadcast(lv: &mut ServerLevel<'_>) {
    let players = lv.host.players().server_players();
    net::send_to_players(lv.host, &players, CHANNEL, &encode());
}

/// `addStationMarker`'s decoration, keyed by the map being drawn: each station's track.
pub fn decorations(map: &MapInfo<'_>, out: &mut Vec<MapDecoration>) {
    CLIENT.with_borrow(|c| {
        let Some(markers) = c.get(&map.id) else {
            return;
        };
        for target in markers {
            let Some([x, y]) = create_engine::station_map::decoration(
                map.center,
                map.scale,
                [target[0], 0, target[1]],
            ) else {
                continue;
            };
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
                        },
                        Marker {
                            source: Place {
                                dim: 0,
                                pos: [20, 64, 8],
                            },
                            target: [20, 64, 9],
                        },
                    ],
                );
            });
            client_reset();
            from_server(&encode());
            CLIENT.with_borrow(|c| {
                assert_eq!(c.get(&7), Some(&vec![[12, -4], [20, 9]]));
            });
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
                    }])
                );
            });
        });
    }
}
