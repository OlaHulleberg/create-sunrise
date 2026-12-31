//! What a train tells the player who assembled it (`TrainStatus`, `Train.owner`): each thing once,
//! until it is over or another of its kind takes its place.

use crate::bezier::Vec3;
use std::collections::VecDeque;

/// How many messages wait for an owner who is not there; the oldest go.
const QUEUED: usize = 3;

/// One message, by its key after `create.train.status.`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Good(&'static str),
    Bad(&'static str),
    /// A bad one that names a station filter or a package's address.
    About(&'static str, String),
    /// `collision`, with where the train is in each level it is in (`collision.where`).
    Crash(Vec<(usize, [i32; 3])>),
}

/// `TrainStatus`, with the train's owner: neither what was said nor what waits is saved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// `Train.owner`: who assembled it. A train saved before it was kept has none, and tells nobody.
    pub owner: Option<u128>,
    navigation: bool,
    track: bool,
    conductor: bool,
    queued: VecDeque<Said>,
}

/// Says `what` unless its kind is `told` already.
macro_rules! once {
    ($self:ident.$told:ident, $what:expr) => {
        if !std::mem::replace(&mut $self.$told, true) {
            $self.say($what);
        }
    };
}

/// Says `$what` once what its kind told of is over.
macro_rules! over {
    ($self:ident.$told:ident, $what:expr) => {
        if std::mem::take(&mut $self.$told) {
            $self.say(Said::Good($what));
        }
    };
}

impl Status {
    /// The status of a train `owner` assembled.
    pub fn of(owner: Option<u128>) -> Status {
        Status {
            owner,
            ..Status::default()
        }
    }

    fn say(&mut self, what: Said) {
        self.queued.push_back(what);
        if self.queued.len() > QUEUED {
            self.queued.pop_front();
        }
    }

    /// The owner, when something waits for them.
    pub fn waiting(&self) -> Option<u128> {
        self.owner.filter(|_| !self.queued.is_empty())
    }

    /// What waits, taken to be shown.
    pub fn take(&mut self) -> Vec<Said> {
        self.queued.drain(..).collect()
    }

    pub(super) fn navigation_failing(&self) -> bool {
        self.navigation
    }

    pub(super) fn failed_navigation(&mut self) {
        once!(self.navigation, Said::Bad("no_path"));
    }

    pub(super) fn failed_navigation_no_target(&mut self, filter: &str) {
        once!(self.navigation, Said::About("no_match", filter.to_owned()));
    }

    pub(super) fn failed_package_no_target(&mut self, address: &str) {
        once!(
            self.navigation,
            Said::About("no_package_target", address.to_owned())
        );
    }

    pub(super) fn successful_navigation(&mut self) {
        over!(self.navigation, "navigation_success");
    }

    pub(super) fn found_conductor(&mut self) {
        over!(self.conductor, "found_driver");
    }

    pub(super) fn missing_conductor(&mut self) {
        once!(self.conductor, Said::Bad("missing_driver"));
    }

    pub(super) fn missing_correct_conductor(&mut self) {
        once!(self.conductor, Said::Bad("opposite_driver"));
    }

    pub(super) fn manual_controls(&mut self) {
        self.say(Said::Good("paused_for_manual"));
    }

    pub(super) fn failed_migration(&mut self) {
        once!(self.track, Said::Bad("track_missing"));
    }

    pub(super) fn high_stress(&mut self) {
        once!(self.track, Said::Bad("coupling_stress"));
    }

    pub(super) fn double_portal(&mut self) {
        once!(self.track, Said::Bad("double_portal"));
    }

    pub(super) fn end_of_track(&mut self) {
        once!(self.track, Said::Bad("end_of_track"));
    }

    pub(super) fn successful_migration(&mut self) {
        over!(self.track, "back_on_track");
    }

    pub(super) fn track_ok(&mut self) {
        self.track = false;
    }

    pub(super) fn new_schedule(&mut self) {
        self.navigation = false;
        self.conductor = false;
    }

    /// `crash`, at `places`: a carriage's level and anchor each; a level is told of once, by the
    /// first carriage in it.
    pub(super) fn crash(&mut self, places: impl Iterator<Item = (usize, Vec3)>) {
        let mut told: Vec<(usize, [i32; 3])> = Vec::new();
        for (dim, at) in places {
            if told.iter().all(|(d, _)| *d != dim) {
                told.push((dim, at.map(|v| v.floor() as i32)));
            }
        }
        self.say(Said::Crash(told));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::{Entry, Instruction, Schedule};
    use crate::track_curves::Curves;
    use crate::trains::railway::Railway;
    use crate::trains::test_support::{assemble, at, straight};

    const OWNER: u128 = 7;

    /// A straight line 100 long with stations "Here" and "There" on it, and a train by the
    /// first that a driver at each end `drives`, sent to `filter`.
    fn line(filter: &str, drives: [bool; 2]) -> Railway {
        let mut r = straight(100);
        for (x, name) in [(20, "Here"), (80, "There")] {
            r.add_station(at([x, 64, 1]));
            r.stations.insert(at([x, 64, 1]), name.into());
        }
        r.ensure(std::iter::once((0, &Curves::default())));
        let i = assemble(&mut r, &[[20, 64, 0]], [1.0, 0.0, 0.0]);
        let t = &mut r.trains[i];
        t.train.status = Status::of(Some(OWNER));
        t.conductors = vec![drives];
        let schedule = Schedule {
            entries: vec![Entry::station(filter, vec![Vec::new()])],
            cyclic: true,
            saved_progress: 0,
        };
        t.set_schedule(schedule, false);
        r
    }

    fn run(r: &mut Railway, ticks: usize) -> Vec<Said> {
        for _ in 0..ticks {
            r.tick(&mut Vec::new());
        }
        r.trains[0].train.status.take()
    }

    #[test]
    fn the_schedule_s_editor_knows_the_stations_on_track_and_what_joins_them() {
        let mut r = line("There", [true, true]);
        r.add_station(at([5, 80, 1]));
        r.stations.insert(at([5, 80, 1]), "Nowhere".into());
        let known = |r: &mut Railway| {
            r.ensure(std::iter::once((0, &Curves::default())));
            let mut k = r.known_stations([20.5, 64.0, 11.5]);
            k.sort_by(|a, b| a.name.cmp(&b.name));
            k
        };
        let [here, there] = &known(&mut r)[..] else {
            panic!("two stations are on track");
        };
        assert_eq!((here.name.as_str(), here.distance), ("Here", 10));
        assert_eq!((there.name.as_str(), there.distance), ("There", 60));
        assert_eq!(here.network, there.network);
        r.remove(at([50, 64, 0]));
        let k = known(&mut r);
        assert_ne!(k[0].network, k[1].network);
    }

    /// `Train.tick` asks `isOnIncompatibleTrack` of a train that stands, too.
    #[test]
    fn a_train_standing_on_track_it_doesn_t_run_on_says_so_once() {
        let mut r = straight(40);
        let narrow = crate::track::track_type("mymod:narrow");
        r.set_materials([("mymod:thin".into(), narrow)].into());
        for x in 0..40 {
            let thin = Some("mymod:thin".into());
            r.lay_track(at([x, 64, 0]), crate::track::TrackShape::Xo, thin);
        }
        r.ensure(std::iter::once((0, &Curves::default())));
        let i = assemble(&mut r, &[[20, 64, 0]], [1.0, 0.0, 0.0]);
        r.trains[i].train.status = Status::of(Some(OWNER));
        assert_eq!(run(&mut r, 40), [Said::Bad("end_of_track")]);
        assert!(r.trains[i].train.speed == 0.0 && !r.trains[i].train.derailed);
    }

    #[test]
    fn a_trip_that_fails_is_told_of_once_and_when_it_works_again() {
        let mut r = line("Nowhere", [true, true]);
        let no_match = Said::About("no_match", "Nowhere".into());
        assert_eq!(run(&mut r, 400), std::slice::from_ref(&no_match));
        // A station of that name off its track is none to it; one it can't reach is.
        r.add_station(at([5, 80, 1]));
        r.stations.insert(at([5, 80, 1]), "Nowhere".into());
        assert_eq!(run(&mut r, 200), []);
        r.stations.insert(at([80, 64, 1]), "Nowhere".into());
        assert_eq!(run(&mut r, 200), [Said::Good("navigation_success")]);
        // A new schedule is a new thing to tell.
        let mut r = line("Nowhere", [true, true]);
        assert_eq!(run(&mut r, 5), std::slice::from_ref(&no_match));
        let schedule = r.trains[0].schedule.clone().unwrap();
        r.trains[0].set_schedule(schedule, false);
        assert_eq!(run(&mut r, 5), [no_match]);
        // A station there is, in assembly mode: no path to it.
        let mut r = line("There", [true, true]);
        r.assembling.insert(at([80, 64, 1]), [1, 0, 0]);
        assert_eq!(run(&mut r, 200), [Said::Bad("no_path")]);
    }

    #[test]
    fn a_package_no_station_takes_is_told_of_by_its_address() {
        let mut r = line("There", [true, true]);
        let t = &mut r.trains[0];
        let schedule = t.schedule.as_mut().unwrap();
        schedule.entries[0].instruction = Instruction::DeliverPackages;
        t.probes.packages = Some((Vec::new(), Some("Bert".into())));
        let told = Said::About("no_package_target", "Bert".into());
        assert_eq!(run(&mut r, 100), [told]);
    }

    #[test]
    fn a_station_on_other_track_is_none_a_package_goes_to() {
        let mut r = line("There", [true, true]);
        let id = r.trains[0].id;
        let [there, off] = [at([80, 64, 1]), at([5, 80, 1])];
        r.add_station(off);
        r.stations.insert(off, "Off".into());
        for x in 0..10 {
            r.lay_track(at([x, 80, 0]), crate::track::TrackShape::Xo, None);
        }
        r.ensure(std::iter::once((0, &Curves::default())));
        let on_track = |p| r.net.stations.iter().any(|(s, _)| *s == p);
        assert!(on_track(there) && on_track(off));
        assert_eq!(r.stations_of(id, vec![off, there]), [there]);
        assert_eq!(r.stations_of(id, vec![off, at([1, 2, 3])]), []);
        assert_eq!(r.stations_of(id + 1, vec![there]), []);
    }

    /// Another mod's instruction that finds no way tells what `DestinationInstruction` tells, once;
    /// one that waits says nothing.
    #[test]
    fn another_mod_s_instruction_that_leads_nowhere_is_told_of() {
        use crate::schedule::{Known, Part, Start};
        let known = Known {
            instruction: &|_: &str| Some(true),
            ..Known::NONE
        };
        let run = |drives, answers: &[Start], ticks: usize| {
            let mut r = line("There", drives);
            let schedule = r.trains[0].schedule.as_mut().unwrap();
            schedule.entries[0].instruction = Instruction::Addon(Part::new("m:go", Vec::new()));
            for answer in answers {
                for _ in 0..ticks {
                    r.trains[0].probes.start =
                        r.trains[0].start_wanted(known).then(|| answer.clone());
                    r.tick_with(&mut Vec::new(), known);
                }
            }
            r.trains[0].train.status.take()
        };
        let both = [true, true];
        let there = || at([80, 64, 1]);
        // Gone, or of another graph: skipped, and no way is left. In 30 ticks a train that set off
        // is still on its way, and has told nothing.
        let gone = || vec![at([5, 80, 1]), at([1, 2, 3])];
        let no_path = Said::Bad("no_path");
        assert_eq!(run(both, &[Start::Retry], 200), []);
        assert_eq!(run([false; 2], &[Start::Retry], 200), []);
        assert_eq!(
            run(both, &[Start::To(gone())], 30),
            std::slice::from_ref(&no_path)
        );
        assert_eq!(
            run(both, &[Start::To(Vec::new())], 30),
            std::slice::from_ref(&no_path)
        );
        let named = Start::Named("Nowhere".into());
        let no_match = Said::About("no_match", "Nowhere".into());
        assert_eq!(run(both, &[named], 200), [no_match]);
        for answer in [Start::To(vec![there()]), Start::Named("There".into())] {
            assert_eq!(
                run([false; 2], &[answer], 200),
                [Said::Bad("missing_driver")]
            );
        }
        assert_eq!(run(both, &[Start::Next], 200), []);
        assert_eq!(run(both, &[Start::To(vec![there()])], 30), []);
        let mut some = gone();
        some.push(there());
        // Told as it works again, though it waited in between.
        let answers = [Start::To(gone()), Start::Retry, Start::To(some)];
        assert_eq!(
            run(both, &answers, 60),
            [no_path, Said::Good("navigation_success")]
        );
    }

    #[test]
    fn a_missing_driver_is_told_of_and_the_next_one() {
        let mut r = line("There", [false, false]);
        assert_eq!(run(&mut r, 400), [Said::Bad("missing_driver")]);
        r.trains[0].conductors = vec![[true, false]];
        assert_eq!(run(&mut r, 50), [Said::Good("found_driver")]);
        assert!(r.trains[0].train.nav.is_some());
        // Lost on the way.
        r.trains[0].conductors = vec![[false, false]];
        assert_eq!(run(&mut r, 50), [Said::Bad("missing_driver")]);
        // Backing to its station, the driver at the back gone: only the one at the front is left.
        let mut r = line("Here", [true, true]);
        r.trains[0].train.at_station = None;
        for p in &mut r.trains[0].train.points {
            p.position += 20.0;
        }
        run(&mut r, 5);
        assert!(r.trains[0].train.nav.as_ref().is_some_and(|n| n.behind));
        r.trains[0].conductors = vec![[true, false]];
        assert_eq!(run(&mut r, 1), [Said::Bad("opposite_driver")]);
    }

    #[test]
    fn a_player_at_the_controls_pauses_the_schedule_and_is_told_so() {
        let mut r = line("There", [true, true]);
        let id = r.trains[0].id;
        assert!(r.start_controlling(id));
        assert!(r.start_controlling(id));
        let paused = [Said::Good("paused_for_manual")];
        assert_eq!(r.trains[0].train.status.take(), paused);
        r.trains[0].schedule = None;
        r.trains[0].runtime.paused = false;
        assert!(r.start_controlling(id));
        assert_eq!(r.trains[0].train.status.take(), []);
    }

    #[test]
    fn track_taken_away_and_laid_again_is_told_of_and_the_end_of_the_track() {
        let mut r = line("There", [true, true]);
        r.trains[0].schedule = None;
        let shape = r.tracks[&at([20, 64, 0])];
        r.remove(at([20, 64, 0]));
        for _ in 0..2 {
            r.ensure(std::iter::once((0, &Curves::default())));
            r.set_track(at([-90, 64, 9]), shape);
        }
        assert_eq!(run(&mut r, 5), [Said::Bad("track_missing")]);
        r.set_track(at([20, 64, 0]), shape);
        r.ensure(std::iter::once((0, &Curves::default())));
        assert_eq!(run(&mut r, 5), [Said::Good("back_on_track")]);
        r.trains[0].train.speed = 1.0;
        let id = r.trains[0].id;
        let ahead = crate::trains::Manual {
            throttle: 1.0,
            ..Default::default()
        };
        r.drive(id, ahead);
        assert_eq!(run(&mut r, 400), [Said::Bad("end_of_track")]);
    }

    #[test]
    fn both_trains_tell_of_a_crash_and_where_once() {
        let mut r = line("There", [true, true]);
        assemble(&mut r, &[[50, 64, 0]], [1.0, 0.0, 0.0]);
        r.trains[1].train.status = Status::of(Some(OWNER));
        let mut told = Vec::new();
        for _ in 0..600 {
            r.tick(&mut Vec::new());
            told.extend(r.trains[1].train.status.take());
        }
        assert!(r.trains[1].train.crashed);
        assert!(
            matches!(&told[..], [Said::Crash(places)]
                if matches!(places[..], [(0, [48..=52, _, 0])])),
            "{told:?}"
        );
        let own = r.trains[0].train.status.take();
        assert!(matches!(own.last(), Some(Said::Crash(_))), "{own:?}");
    }

    #[test]
    fn an_owner_who_is_away_finds_the_last_three_and_a_train_without_one_waits_for_nobody() {
        let mut s = Status::of(Some(OWNER));
        assert_eq!(s.waiting(), None);
        for _ in 0..5 {
            s.manual_controls();
        }
        s.end_of_track();
        assert_eq!(s.waiting(), Some(OWNER));
        assert_eq!(s.take().len(), 3);
        assert_eq!(s.waiting(), None);
        let mut s = Status::default();
        s.manual_controls();
        assert_eq!(s.waiting(), None);
    }
}
