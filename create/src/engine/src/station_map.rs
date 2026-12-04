//! A station's marker on a filled map (`StationMapData`, `StationMarker` and
//! `MapItemSavedDataMixin.toggleStation`/`addStationMarker`): the table of markers by map id,
//! the toggle rule and the marker's place on the map.

use crate::network::Place;
use std::collections::HashMap;

/// `isTrackedCountOverLimit(256)`: a map keeps this many tracked markers. Create counts every
/// tracked decoration (banners too); a map's other decorations are not readable through the API
/// (`MapState` says the markers are not part of it), so the port counts its station markers.
pub const MAX_TRACKED: usize = 256;

/// `StationMarker`: the station block, the track block it marks and the station's name. Its
/// identity is the target's x, y and z (`StationMarker.java:33`'s `create:station-x,y,z` id);
/// `StationMarker.equals` also compares the name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    pub source: Place,
    pub target: [i32; 3],
    pub name: String,
}

/// `toggleStation`'s answer: `Added` and `Removed` are `SUCCESS`, `OffMap` and `Full` are `FAIL`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    Added,
    Removed,
    /// The station is outside the map's ±63 blocks.
    OffMap,
    /// Adding would go past [`MAX_TRACKED`].
    Full,
}

impl Toggle {
    /// The table changed.
    pub fn changed(self) -> bool {
        matches!(self, Toggle::Added | Toggle::Removed)
    }

    /// `toggleStation`'s success, Create's `InteractionResult.SUCCESS`.
    pub fn success(self) -> bool {
        self.changed()
    }
}

/// A world coordinate's place on map `center`/`scale`: `(v - center) / 2^scale`, or None
/// outside the ±63 blocks a marker is kept at.
pub fn local(center: [i32; 2], scale: u8, v: [f64; 2]) -> Option<[f64; 2]> {
    let mult = f64::from(1u32 << scale.min(31));
    let x = (v[0] - f64::from(center[0])) / mult;
    let z = (v[1] - f64::from(center[1])) / mult;
    if (-63.0..=63.0).contains(&x) && (-63.0..=63.0).contains(&z) {
        Some([x, z])
    } else {
        None
    }
}

/// `addStationMarker`'s decoration place in half map pixels: the local place doubled, rounded
/// as Create's `(int) (local * 2 + 0.5)`, clamped to the icon range.
pub fn decoration(center: [i32; 2], scale: u8, target: [i32; 3]) -> Option<[i8; 2]> {
    let [x, z] = local(center, scale, [f64::from(target[0]), f64::from(target[2])])?;
    let byte = |v: f64| {
        let v = (v * 2.0 + 0.5) as i64;
        v.clamp(i64::from(i8::MIN), i64::from(i8::MAX)) as i8
    };
    Some([byte(x), byte(z)])
}

/// `MapItemSavedDataMixin.toggleStation` and `addStationMarker` on map `id`: the station's
/// block centre must be on the map; a marker with the same target **and** name is unmarked
/// (`create$stationMarkers.remove(id, marker)`); a full map refuses even a same-target
/// replacement, as Create tests the limit before adding; otherwise a marker at the same target
/// is replaced (Create keys markers by target).
pub fn toggle(
    markers: &mut HashMap<i32, Vec<Marker>>,
    id: i32,
    source: Place,
    target: [i32; 3],
    name: &str,
    center: [i32; 2],
    scale: u8,
) -> Toggle {
    let centre = [
        f64::from(source.pos[0]) + 0.5,
        f64::from(source.pos[2]) + 0.5,
    ];
    if local(center, scale, centre).is_none() {
        return Toggle::OffMap;
    }
    let marker = Marker {
        source,
        target,
        name: name.to_owned(),
    };
    let list = markers.entry(id).or_default();
    if let Some(i) = list
        .iter()
        .position(|m| m.target == target && m.name == name)
    {
        list.remove(i);
        return Toggle::Removed;
    }
    if list.len() >= MAX_TRACKED {
        return Toggle::Full;
    }
    if let Some(i) = list.iter().position(|m| m.target == target) {
        list[i] = marker;
        return Toggle::Added;
    }
    list.push(marker);
    Toggle::Added
}

/// `checkStations`: a marker whose station's target moved is dropped, as Create removes a
/// marker that no longer matches `StationMarker.fromWorld`; a same-target marker (a rename)
/// stays, under the station's new name. Returns whether the table changed.
pub fn check(
    markers: &mut HashMap<i32, Vec<Marker>>,
    id: i32,
    source: Place,
    target: [i32; 3],
    name: &str,
) -> bool {
    let Some(list) = markers.get_mut(&id) else {
        return false;
    };
    let Some(i) = list.iter().position(|m| m.source == source) else {
        return false;
    };
    if list[i].target != target {
        list.remove(i);
        return true;
    }
    if list[i].name == name {
        return false;
    }
    list[i].name = name.to_owned();
    true
}

/// `checkStations`: a station gone from the world drops its markers. Whether any changed.
pub fn station_removed(markers: &mut HashMap<i32, Vec<Marker>>, source: Place) -> bool {
    let mut changed = false;
    for list in markers.values_mut() {
        let before = list.len();
        list.retain(|m| m.source != source);
        changed |= list.len() != before;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    const CENTER: [i32; 2] = [0, 0];

    fn at(x: i32) -> Place {
        Place {
            dim: 0,
            pos: [x, 64, 0],
        }
    }

    #[test]
    fn a_station_on_the_map_is_added_and_removed() {
        let mut markers = HashMap::new();
        assert_eq!(
            toggle(&mut markers, 7, at(10), [10, 64, 1], "Home", CENTER, 0),
            Toggle::Added
        );
        assert_eq!(
            markers[&7],
            vec![Marker {
                source: at(10),
                target: [10, 64, 1],
                name: "Home".into()
            }]
        );
        assert_eq!(
            toggle(&mut markers, 7, at(10), [10, 64, 1], "Home", CENTER, 0),
            Toggle::Removed
        );
        assert!(markers[&7].is_empty());
    }

    #[test]
    fn a_station_off_the_map_is_refused() {
        let mut markers = HashMap::new();
        assert_eq!(
            toggle(&mut markers, 7, at(64), [64, 64, 0], "Home", CENTER, 0),
            Toggle::OffMap
        );
        assert!(!markers.contains_key(&7));
    }

    #[test]
    fn the_toggle_tests_the_blocks_centre() {
        let mut markers = HashMap::new();
        // 62 + 0.5 is within ±63; 63 + 0.5 is not.
        assert_eq!(
            toggle(&mut markers, 7, at(62), [62, 64, 0], "Home", CENTER, 0),
            Toggle::Added
        );
        assert_eq!(
            toggle(&mut markers, 7, at(63), [63, 64, 0], "Home", CENTER, 0),
            Toggle::OffMap
        );
        assert_eq!(
            toggle(&mut markers, 8, at(-63), [-63, 64, 0], "Home", CENTER, 0),
            Toggle::Added
        );
        assert_eq!(
            toggle(&mut markers, 8, at(-64), [-64, 64, 0], "Home", CENTER, 0),
            Toggle::OffMap
        );
    }

    #[test]
    fn a_second_station_on_the_same_target_replaces_the_first() {
        let mut markers = HashMap::new();
        toggle(&mut markers, 7, at(10), [10, 64, 1], "Home", CENTER, 0);
        toggle(&mut markers, 7, at(11), [10, 64, 1], "Shop", CENTER, 0);
        assert_eq!(
            markers[&7],
            vec![Marker {
                source: at(11),
                target: [10, 64, 1],
                name: "Shop".into()
            }]
        );
        // The y is part of the identity.
        toggle(&mut markers, 7, at(12), [10, 65, 1], "Home", CENTER, 0);
        assert_eq!(markers[&7].len(), 2);
    }

    #[test]
    fn the_map_keeps_at_most_256_markers() {
        let mut markers = HashMap::new();
        for i in 0..MAX_TRACKED as i32 {
            let source = Place {
                dim: 0,
                pos: [(i % 125) - 62, 64, (i / 125) * 2 - 62],
            };
            let target = [source.pos[0], 64, source.pos[2]];
            assert_eq!(
                toggle(&mut markers, 7, source, target, "Home", CENTER, 0),
                Toggle::Added
            );
        }
        // A different target is refused, and so is a same-target replacement: Create tests the
        // limit before adding.
        assert_eq!(
            toggle(&mut markers, 7, at(0), [62, 64, 62], "Shop", CENTER, 0),
            Toggle::Full
        );
        assert_eq!(
            toggle(&mut markers, 7, at(0), [-62, 64, -62], "Shop", CENTER, 0),
            Toggle::Full
        );
        assert_eq!(markers[&7].len(), MAX_TRACKED);
        // The same target under the same name is still unmarked: Create removes before the
        // limit.
        assert_eq!(
            toggle(&mut markers, 7, at(0), [-62, 64, -62], "Home", CENTER, 0),
            Toggle::Removed
        );
        assert_eq!(markers[&7].len(), MAX_TRACKED - 1);
    }

    #[test]
    fn a_moved_target_drops_the_marker() {
        let mut markers = HashMap::new();
        toggle(&mut markers, 7, at(10), [10, 64, 1], "Home", CENTER, 0);
        // A rename keeps the target: the marker stays, under the new name.
        assert!(check(&mut markers, 7, at(10), [10, 64, 1], "Shop"));
        assert_eq!(markers[&7][0].name, "Shop");
        assert!(!check(&mut markers, 7, at(10), [10, 64, 1], "Shop"));
        // A moved target drops it, as Create removes the stale marker.
        assert!(check(&mut markers, 7, at(10), [10, 64, 2], "Shop"));
        assert!(markers[&7].is_empty());
        assert!(!check(&mut markers, 7, at(10), [10, 64, 2], "Shop"));
    }

    #[test]
    fn a_station_gone_drops_its_markers() {
        let mut markers = HashMap::new();
        toggle(&mut markers, 7, at(10), [10, 64, 1], "Home", CENTER, 0);
        toggle(&mut markers, 8, at(11), [11, 64, 1], "Home", CENTER, 0);
        assert!(station_removed(&mut markers, at(10)));
        assert!(markers[&7].is_empty());
        assert_eq!(markers[&8].len(), 1);
        assert!(!station_removed(&mut markers, at(10)));
    }

    #[test]
    fn a_marker_sits_at_its_targets_half_pixels() {
        assert_eq!(decoration(CENTER, 0, [10, 64, -4]), Some([20, -7]));
        assert_eq!(decoration(CENTER, 1, [10, 64, -4]), Some([10, -3]));
        assert_eq!(decoration(CENTER, 0, [64, 64, 0]), None);
        // Create's +0.5 rounding, then the byte cast.
        assert_eq!(decoration(CENTER, 0, [10, 64, 10]), Some([20, 20]));
    }
}
