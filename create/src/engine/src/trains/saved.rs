//! What a railway and its trains save (`RailwaySavedData`, `Train.write`, `GlobalStation.write`).

use super::railway::Railway;
use super::train::TrainOnTrack;
use crate::network::Place;
use crate::schedule::Schedule;

impl Railway {
    /// Every station with what it keeps besides its name: its assembly direction while in
    /// assembly mode, the name of the train last taken apart there and the schedule it holds; by
    /// level, then position.
    pub fn saved_stations(&self) -> Vec<(usize, SavedStation)> {
        let mut out: Vec<(usize, SavedStation)> = self
            .stations
            .iter()
            .map(|(p, n)| {
                (
                    p.dim,
                    SavedStation {
                        pos: p.pos,
                        name: n.clone(),
                        assembling: self.assembling.get(p).copied(),
                        prev_train: self.prev_train_names.get(p).cloned(),
                        auto_schedule: self.auto_schedules.get(p).cloned(),
                    },
                )
            })
            .collect();
        out.sort_by_key(|(dim, s)| (*dim, s.pos));
        out
    }

    /// Stations saved in level `dim` (`saved_stations`), on the graph when it is next built.
    pub fn load_stations(&mut self, dim: usize, saved: Vec<SavedStation>) {
        for s in saved {
            let place = Place { dim, pos: s.pos };
            if let Some(d) = s.assembling {
                self.assembling.insert(place, d);
            }
            if let Some(n) = s.prev_train {
                self.prev_train_names.insert(place, n);
            }
            if let Some(a) = s.auto_schedule {
                self.auto_schedules.insert(place, a);
            }
            if self.stations.insert(place, s.name.clone()) != Some(s.name) {
                self.dirty = true;
            }
        }
    }

    /// The trains to save, with where their points are by the graph's nodes.
    pub fn trains_to_save(&mut self) -> &[TrainOnTrack] {
        for t in &mut self.trains {
            t.train.remember(&self.net);
        }
        &self.trains
    }

    /// Trains saved: each gets a fresh live id, keeps its saved durable key (or receives one once
    /// if migrating from a legacy save without a key), and is found on the graph when it is next
    /// built.
    pub fn load_trains(&mut self, saved: Vec<TrainOnTrack>, salt: u64) -> Vec<u32> {
        let mut ids = Vec::new();
        for mut t in saved {
            t.id = self.next_id();
            if t.key == 0 {
                t.key = self.next_key(salt);
            }
            t.train.bound = false;
            t.fresh = true;
            ids.push(t.id);
            self.trains.push(t);
        }
        self.dirty = true;
        ids
    }
}

/// A station as its column saves it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedStation {
    pub pos: [i32; 3],
    pub name: String,
    pub assembling: Option<[i32; 3]>,
    pub prev_train: Option<String>,
    pub auto_schedule: Option<Schedule>,
}

/// A saved train's motion (`Train.write`): its speed, whether its controls face both ways, its
/// heading, the station it stands at and the station it is bound for, with whether it reached
/// it backwards (`behind`), and its throttle (`Throttle`). Saved as 14 ints: speed (f32 bits),
/// double-ended, heading (2), at a station (flag, then 3), bound for one (flag, then 3), behind,
/// throttle (f32 bits; a save of 13 without it reads as full throttle).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SavedMotion {
    pub speed: f64,
    pub double_ended: bool,
    pub heading: [i32; 2],
    pub at_station: Option<[i32; 3]>,
    pub nav: Option<[i32; 3]>,
    pub behind: bool,
    pub throttle: f64,
}

impl SavedMotion {
    pub fn encode(&self) -> Vec<i32> {
        let pos = |p: Option<[i32; 3]>| p.unwrap_or_default();
        let mut v = vec![
            (self.speed as f32).to_bits() as i32,
            i32::from(self.double_ended),
            self.heading[0],
            self.heading[1],
            i32::from(self.at_station.is_some()),
        ];
        v.extend(pos(self.at_station));
        v.push(i32::from(self.nav.is_some()));
        v.extend(pos(self.nav));
        v.push(i32::from(self.behind));
        v.push((self.throttle as f32).to_bits() as i32);
        v
    }

    /// None for fewer than 13 ints (`encode` writes 14; the 14th came with the throttle).
    pub fn decode(m: &[i32]) -> Option<Self> {
        if m.len() < 13 {
            return None;
        }
        let at = |k: usize| [m[k], m[k + 1], m[k + 2]];
        Some(Self {
            speed: f64::from(f32::from_bits(m[0] as u32)),
            double_ended: m[1] != 0,
            heading: [m[2], m[3]],
            at_station: (m[4] != 0).then(|| at(5)),
            nav: (m[8] != 0).then(|| at(9)),
            behind: m[12] != 0,
            throttle: m
                .get(13)
                .map_or(1.0, |&t| f64::from(f32::from_bits(t as u32))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_trains_motion_reads_back_as_written() {
        for m in [
            SavedMotion {
                speed: 0.0,
                double_ended: false,
                heading: [1, 0],
                at_station: Some([3, 64, -2]),
                nav: None,
                behind: false,
                throttle: 1.0,
            },
            SavedMotion {
                speed: 1.25,
                double_ended: true,
                heading: [0, -1],
                at_station: None,
                nav: Some([-40, 70, 12]),
                behind: true,
                throttle: 0.5,
            },
        ] {
            let ints = m.encode();
            assert_eq!(ints.len(), 14);
            assert_eq!(SavedMotion::decode(&ints), Some(m));
            // Saved before the throttle: full throttle.
            let old = SavedMotion::decode(&ints[..13]).unwrap();
            assert_eq!(old.throttle, 1.0);
        }
        assert_eq!(SavedMotion::decode(&[0; 12]), None);
    }
}
