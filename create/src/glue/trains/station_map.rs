//! A station's marker on a filled map (`StationMapData`, `MapItemSavedDataMixin.addStationMarker`
//! and `toggleStation`, `StationMarker`): a map clicked on a station adds or removes the marker at
//! the station's track, kept by the map's id in the railway's saved data and drawn by `clients`
//! through `map_decorations`. Create keeps the markers in the map's own saved data with a mixin;
//! the port has no map saved data of its own, so it keeps them with the railway and sends them to
//! clients. The marker's name label is left out: `MapDecoration` carries no text.

use super::super::net;
use super::super::server::ServerLevel;
use super::super::world::with_world;
use crate::platform::{Compound, MapDecoration, MapInfo, PlayerRef, ServerHost, Tag};
use create_engine::network::{Place, target_track};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// Server to client: every map id's markers (the target block of each station), sent whole on
/// join and after a change.
pub(super) const CHANNEL: &str = "create:station_maps";

/// The sprite Create's `AllMapDecorationTypes.STATION_MAP_DECORATION` draws, from the jar.
const SPRITE: &str = "create:map/decorations/station";

/// `isTrackedCountOverLimit(256)`: a map keeps this many station markers.
const MAX_MARKERS: usize = 256;

/// `StationMarker` as the map keeps it: the station block, and the track block it marks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Marker {
    source: Place,
    target: [i32; 2],
}

thread_local! {
    /// The server's markers: every map id's, in the order they were added.
    static MAPS: RefCell<HashMap<i32, Vec<Marker>>> = RefCell::new(HashMap::new());
    /// Something changed since the railway was last written.
    static DIRTY: Cell<bool> = const { Cell::new(false) };
    /// The client's copy: each map id's target blocks.
    static CLIENT: RefCell<HashMap<i32, Vec<[i32; 2]>>> = RefCell::new(HashMap::new());
}

/// The world closed.
pub fn forget() {
    MAPS.with_borrow_mut(HashMap::clear);
    CLIENT.with_borrow_mut(HashMap::clear);
    DIRTY.set(false);
}

/// The client left its world.
pub fn client_reset() {
    CLIENT.with_borrow_mut(HashMap::clear);
}

/// The station at `pos` when clicked with `stack`: `toggleStation`. True when the click was the
/// station's (the marker was added or removed, or refused for a full map).
pub fn toggle(lv: &mut ServerLevel<'_>, pos: [i32; 3], stack: &crate::platform::ItemStack) -> bool {
    let Some(Tag::Int(map)) =
        super::super::items::filters::component(&*lv.host, stack, "minecraft:map_id")
    else {
        return false;
    };
    let Some((center, scale)) = map_of(lv, map) else {
        return false;
    };
    // `toggleStation`: the station must be on the map's area.
    let mult = f64::from(1u32 << scale.min(31));
    let local = |v: f64, c: i32| (v - f64::from(c)) / mult;
    let x = local(f64::from(pos[0]) + 0.5, center[0]);
    let z = local(f64::from(pos[2]) + 0.5, center[1]);
    if !(-63.0..=63.0).contains(&x) || !(-63.0..=63.0).contains(&z) {
        return false;
    }
    let dim = lv.dim;
    let Some(target) =
        with_world(|w| target_track(&w.railway.tracks, Place { dim, pos }).map(|t| t.pos))
            .flatten()
    else {
        return false;
    };
    let marker = Marker {
        source: Place { dim, pos },
        target: [target[0], target[2]],
    };
    let accepted = MAPS.with_borrow_mut(|maps| {
        let markers = maps.entry(map).or_default();
        if let Some(i) = markers.iter().position(|m| m.source == marker.source) {
            markers.remove(i);
            return true;
        }
        // Create keys a marker by its target: a second station on the same track replaces it.
        if let Some(i) = markers.iter().position(|m| m.target == marker.target) {
            markers[i] = marker;
            return true;
        }
        if markers.len() >= MAX_MARKERS {
            return false;
        }
        markers.push(marker);
        true
    });
    if !accepted {
        return false;
    }
    mark_unsaved();
    broadcast(lv);
    true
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
    let changed = MAPS.with_borrow_mut(|maps| {
        let mut changed = false;
        for markers in maps.values_mut() {
            let before = markers.len();
            markers.retain(|m| !gone.contains(&m.source));
            changed |= markers.len() != before;
        }
        changed
    });
    if changed {
        mark_unsaved();
        broadcast(lv);
    }
}

/// Written with the railway at the world's next save.
pub fn mark_unsaved() {
    DIRTY.set(true);
    super::railway_data::mark_unsaved();
}

/// The railway was written.
pub fn mark_saved() {
    DIRTY.set(false);
}

/// The markers as the railway's saved data holds them: per map, its id and each marker's level,
/// station block and target (x and z).
pub fn to_nbt(data: &mut Compound) {
    if !DIRTY.get() {
        return;
    }
    let maps = MAPS.with_borrow(|maps| {
        maps.iter()
            .filter(|(_, markers)| !markers.is_empty())
            .map(|(id, markers)| {
                let mut ints = Vec::with_capacity(2 + markers.len() * 6);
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
                    ]);
                }
                Tag::IntArray(ints)
            })
            .collect::<Vec<_>>()
    });
    if !maps.is_empty() {
        data.insert("station_markers".into(), Tag::List(maps));
    }
}

/// Reads the markers the railway saved.
pub fn from_nbt(data: &Compound) {
    let Some(Tag::List(list)) = data.get(&"station_markers".into()) else {
        return;
    };
    MAPS.with_borrow_mut(|maps| {
        maps.clear();
        for entry in list {
            let Tag::IntArray(ints) = entry else { continue };
            let Some(&id) = ints.first() else { continue };
            let Some(&count) = ints.get(1) else { continue };
            let records = ints.get(2..).unwrap_or_default().as_chunks::<6>().0;
            let markers = records
                .iter()
                .take(count.max(0) as usize)
                .map(|r| Marker {
                    source: Place {
                        dim: r[0].max(0) as usize,
                        pos: [r[1], r[2], r[3]],
                    },
                    target: [r[4], r[5]],
                })
                .collect();
            maps.insert(id, markers);
        }
    });
    DIRTY.set(false);
}

/// The marker table for a client: the map ids and their target blocks.
fn encode() -> Vec<u8> {
    let (ids, targets) = MAPS.with_borrow(|maps| {
        let mut ids = Vec::new();
        let mut targets = Vec::new();
        for (id, markers) in maps.iter().filter(|(_, m)| !m.is_empty()) {
            ids.push(*id);
            targets.push(markers.len() as i32);
            targets.extend(markers.iter().flat_map(|m| m.target));
        }
        (ids, targets)
    });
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

/// Sends the table to every player after a change.
fn broadcast(lv: &mut ServerLevel<'_>) {
    let players = lv.host.players().server_players();
    net::send_to_players(lv.host, &players, CHANNEL, &encode());
}

/// `addStationMarker`'s decoration, keyed by the map being drawn: each station's track.
pub fn decorations(map: &MapInfo<'_>, out: &mut Vec<MapDecoration>) {
    CLIENT.with_borrow(|c| {
        let Some(markers) = c.get(&map.id) else {
            return;
        };
        let mult = f64::from(1u32 << map.scale.min(31));
        let local = |v: i32, c: i32| (f64::from(v) - f64::from(c)) / mult;
        for target in markers {
            let (x, z) = (
                local(target[0], map.center[0]),
                local(target[1], map.center[1]),
            );
            // `addStationMarker`: a marker out at ±63 blocks is not drawn.
            if !(-63.0..=63.0).contains(&x) || !(-63.0..=63.0).contains(&z) {
                continue;
            }
            let byte = |v: f64| -> i8 {
                let v = (v * 2.0 + 0.5) as i64;
                v.clamp(i64::from(i8::MIN), i64::from(i8::MAX)) as i8
            };
            out.push(MapDecoration {
                sprite: SPRITE.to_owned(),
                x: byte(x),
                y: byte(z),
                rot: 0,
                shown_on_frame: true,
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marker_table_round_trips_to_a_client() {
        MAPS.with_borrow_mut(|maps| {
            maps.clear();
            maps.insert(
                7,
                vec![
                    Marker {
                        source: Place {
                            dim: 0,
                            pos: [10, 64, -4],
                        },
                        target: [12, -4],
                    },
                    Marker {
                        source: Place {
                            dim: 0,
                            pos: [20, 64, 8],
                        },
                        target: [20, 9],
                    },
                ],
            );
        });
        client_reset();
        from_server(&encode());
        CLIENT.with_borrow(|c| {
            assert_eq!(c.get(&7), Some(&vec![[12, -4], [20, 9]]));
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
        MAPS.with_borrow_mut(|maps| {
            maps.clear();
            maps.insert(
                3,
                vec![Marker {
                    source: Place {
                        dim: 1,
                        pos: [1, 70, 2],
                    },
                    target: [4, 5],
                }],
            );
        });
        DIRTY.set(true);
        let mut data = Compound::new();
        to_nbt(&mut data);
        MAPS.with_borrow_mut(HashMap::clear);
        from_nbt(&data);
        MAPS.with_borrow(|maps| {
            assert_eq!(
                maps.get(&3),
                Some(&vec![Marker {
                    source: Place {
                        dim: 1,
                        pos: [1, 70, 2],
                    },
                    target: [4, 5],
                }])
            );
        });
    }
}
