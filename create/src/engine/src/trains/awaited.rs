//! What only Create for Java's railway file has of a station (`GlobalStation`): its name and
//! whether it is in assembly mode. The file is read once, as the world opens; a station whose
//! column has yet to come finds it here then.

use super::railway::{DEFAULT_STATION_NAME, Railway};
use crate::network::Place;
use crate::schedule::{Instruction, station_matches};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AwaitedStation {
    /// None once the station has it.
    pub name: Option<String>,
    pub assembling: bool,
}

impl Railway {
    /// The stations of Java's file, for those that come later. One the railway has already keeps
    /// all it was given here: it takes the name only while it has none of its own, and no train's
    /// schedule goes by that.
    pub fn await_stations(&mut self, all: impl IntoIterator<Item = (Place, AwaitedStation)>) {
        for (at, station) in all {
            if !self.stations.contains_key(&at) {
                self.awaited.insert(at, station);
            } else if let Some(name) = station.name {
                self.name_unnamed(at, name);
            }
        }
    }

    /// Gives the station at `at` its `name` of Java's file, if it has none of its own.
    pub fn name_unnamed(&mut self, at: Place, name: String) -> bool {
        let unnamed = self
            .stations
            .get(&at)
            .is_some_and(|n| n == DEFAULT_STATION_NAME);
        if !unnamed || name.trim().is_empty() || name == DEFAULT_STATION_NAME {
            return false;
        }
        let sought = |i: &Instruction| {
            matches!(i, Instruction::Destination(f)
                if station_matches(f, DEFAULT_STATION_NAME) && !station_matches(f, &name))
        };
        let schedules = self.trains.iter().filter_map(|t| t.schedule.as_ref());
        if (schedules.flat_map(|s| &s.entries)).any(|e| sought(&e.instruction)) {
            return false;
        }
        self.stations.insert(at, name);
        self.dirty = true;
        true
    }

    /// The name that waited for the station that came to `at`.
    pub(super) fn awaited_name(&mut self, at: Place) -> Option<String> {
        let station = self.awaited.get_mut(&at)?;
        let name = station.name.take();
        if !station.assembling {
            self.awaited.remove(&at);
        }
        name.filter(|n| !n.trim().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::{Entry, Schedule};
    use crate::trains::test_support::{assemble, at, straight};

    fn told(name: &str, assembling: bool) -> AwaitedStation {
        AwaitedStation {
            name: Some(name.to_owned()),
            assembling,
        }
    }

    #[test]
    fn a_station_that_comes_late_has_its_name() {
        let mut r = straight(100);
        let (a, b) = (at([10, 64, 1]), at([50, 64, 1]));
        r.await_stations([(a, told("Alpha", false)), (b, told("Works", true))]);
        assert!(r.stations.is_empty(), "no station without its block");
        r.add_station(a);
        r.add_station(b);
        assert_eq!((&*r.stations[&a], &*r.stations[&b]), ("Alpha", "Works"));
        assert_eq!(
            r.awaited.keys().collect::<Vec<_>>(),
            [&b],
            "its assembly mode is still due"
        );
        // Another one put there is a new one.
        r.remove(a);
        r.remove(b);
        r.add_station(a);
        r.add_station(b);
        assert_eq!(r.stations[&a], DEFAULT_STATION_NAME);
        assert_eq!(r.stations[&b], DEFAULT_STATION_NAME);
        assert!(r.awaited.is_empty());
    }

    #[test]
    fn a_station_keeps_the_name_it_was_given_here() {
        let mut r = straight(100);
        let (a, b, c) = (at([10, 64, 1]), at([50, 64, 1]), at([90, 64, 1]));
        for p in [a, b, c] {
            r.add_station(p);
        }
        r.stations.insert(b, "Mine".into());
        r.await_stations([
            (a, told("Alpha", true)),
            (b, told("Beta", true)),
            (c, told(" ", false)),
        ]);
        assert_eq!((&*r.stations[&a], &*r.stations[&b]), ("Alpha", "Mine"));
        assert_eq!(r.stations[&c], DEFAULT_STATION_NAME);
        assert!(r.awaited.is_empty(), "it was assembled or not since");
    }

    #[test]
    fn a_station_a_schedule_goes_to_by_its_first_name_keeps_it() {
        let mut r = straight(100);
        let a = at([10, 64, 1]);
        r.add_station(a);
        r.ensure(std::iter::empty());
        assemble(&mut r, &[[20, 64, 0]], [1.0, 0.0, 0.0]);
        let mut go = |to: &str| {
            r.trains[0].schedule = Some(Schedule {
                entries: vec![Entry {
                    instruction: Instruction::Destination(to.to_owned()),
                    conditions: Vec::new(),
                }],
                ..Default::default()
            });
            r.name_unnamed(a, "Alpha".into())
        };
        assert!(!go(DEFAULT_STATION_NAME));
        assert!(!go("Track*"));
        assert!(go("*"), "it goes there by the new one too");
    }
}
