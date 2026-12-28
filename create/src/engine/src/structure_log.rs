//! What structures changed in a level's columns that may not be on disk yet. The game writes each
//! column on its own, so after a crash one can be on disk from before a structure was taken or set
//! down and the next from after it: its blocks twice, or nowhere. The log has the cells each change
//! left behind until their column is on disk, and is itself written before a column that has a
//! change others share. A column names the last change it has; one that names an older one, or
//! none, is brought up to the log as the world opens. Java writes no such log: its columns can
//! tear the same way.

use crate::kept::column;
use std::collections::{BTreeMap, BTreeSet, HashMap};

type Column = [i32; 2];
type Pos = [i32; 3];

/// What a machine took out of the store at `at`, or put into it where `count` is below 0. What the
/// store holds isn't said: others fill and empty it too, and what they did may not be on disk.
#[derive(Clone, Debug, PartialEq)]
pub struct Taken<R> {
    pub at: Pos,
    pub item: R,
    pub count: i64,
}

/// A column's cells as the changes left them.
#[derive(Clone, Debug)]
pub struct Left<T, R> {
    /// Each cell, and the last change to it.
    pub cells: BTreeMap<Pos, (i64, T)>,
    /// What was taken from its stores, each with the last change that took some of it.
    pub taken: Vec<(i64, Taken<R>)>,
    /// What the column keeps besides its blocks, and the last change to that.
    pub rest: Option<(i64, R)>,
    /// What landed there that a column may still hold as waiting, or a train's file names, with the
    /// change it did.
    pub names: BTreeSet<(i64, i64)>,
    /// The changes others share, those a later one covers too, with how many columns each was to.
    pub shared: BTreeMap<i64, i64>,
    /// The change it was last written with, and whether a save ended since.
    written: Option<(i64, bool)>,
    /// Read back, not yet compared with the column.
    unread: bool,
}

impl<T, R> Default for Left<T, R> {
    fn default() -> Self {
        Self {
            cells: BTreeMap::new(),
            taken: Vec::new(),
            rest: None,
            names: BTreeSet::new(),
            shared: BTreeMap::new(),
            written: None,
            unread: false,
        }
    }
}

impl<T, R> Left<T, R> {
    /// The last change to it.
    pub fn last(&self) -> i64 {
        let cells = self.cells.values().map(|c| c.0);
        let taken = self.taken.iter().map(|t| t.0);
        let rest = self.rest.iter().map(|r| r.0);
        let names = self.names.iter().map(|n| n.0);
        cells
            .chain(taken)
            .chain(rest)
            .chain(names)
            .max()
            .unwrap_or(0)
    }

    /// Only what changed after change `id` stays.
    fn keep_after(&mut self, id: i64) {
        self.cells.retain(|_, c| c.0 > id);
        self.taken.retain(|t| t.0 > id);
        self.rest = self.rest.take().filter(|r| r.0 > id);
        self.names.retain(|n| n.0 > id);
        self.shared.retain(|n, _| *n > id);
    }

    /// Whether one of its changes is on disk elsewhere: a train's is in the railway's file, and
    /// one to more columns than `lack` it is in another.
    fn is_torn(&self, lack: &HashMap<i64, i64>) -> bool {
        let mut shared = self.shared.iter();
        self.names.iter().any(|n| n.1 > 0)
            || shared.any(|(id, columns)| lack.get(id).is_none_or(|n| n < columns))
    }

    fn is_empty(&self) -> bool {
        self.cells.is_empty()
            && self.taken.is_empty()
            && self.rest.is_none()
            && self.names.is_empty()
    }
}

/// What a column is written with now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Write {
    /// The last change it has.
    pub name: i64,
    /// Whether the log goes to disk first.
    pub log_first: bool,
}

/// One change, by column.
#[derive(Clone, Debug)]
pub struct Change<T, R> {
    pub cells: Vec<(Pos, T)>,
    /// What was taken from stores. One among the cells is told of whole.
    pub taken: Vec<Taken<R>>,
    pub rests: Vec<(Column, R)>,
    pub names: BTreeSet<i64>,
    /// Whether a cart has the other half, in the game's file for entities.
    pub of_cart: bool,
}

/// A level's log.
#[derive(Clone, Debug)]
pub struct Log<T, R> {
    columns: BTreeMap<Column, Left<T, R>>,
    /// The last change each column has that has any, on disk or not.
    names: HashMap<Column, i64>,
    /// The changes to several columns and those of trains and carts that the log on disk hasn't got.
    unfiled: BTreeSet<i64>,
}

impl<T, R> Default for Log<T, R> {
    fn default() -> Self {
        Self {
            columns: BTreeMap::new(),
            names: HashMap::new(),
            unfiled: BTreeSet::new(),
        }
    }
}

impl<T, R> Log<T, R> {
    /// Change `id`, later than every other.
    pub fn changed(&mut self, id: i64, change: Change<T, R>)
    where
        R: PartialEq,
    {
        let mut columns = BTreeSet::new();
        for (p, left) in change.cells {
            let c = column(p);
            columns.insert(c);
            let column = self.columns.entry(c).or_default();
            column.cells.insert(p, (id, left));
            // The cell is as it is after that.
            column.taken.retain(|t| t.1.at != p);
        }
        for taken in change.taken {
            let c = column(taken.at);
            let left = self.columns.entry(c).or_default();
            if left.cells.get(&taken.at).is_some_and(|cell| cell.0 == id) {
                continue;
            }
            columns.insert(c);
            // No column on disk has the one without the other: they count as one.
            let written = self.names.get(&c).copied().unwrap_or(0);
            let same = |(last, t): &&mut (i64, Taken<R>)| {
                *last > written && t.at == taken.at && t.item == taken.item
            };
            match left.taken.iter_mut().find(same) {
                Some((last, t)) => {
                    t.count = t.count.saturating_add(taken.count);
                    *last = id;
                }
                None => left.taken.push((id, taken)),
            }
        }
        for (c, rest) in change.rests {
            columns.insert(c);
            self.columns.entry(c).or_default().rest = Some((id, rest));
        }
        for c in &columns {
            let names = change.names.iter().map(|n| (id, *n));
            let left = self.columns.entry(*c).or_default();
            left.names.extend(names);
            left.written = None;
        }
        // The entities' file counts as one more column, which never names a change.
        let files = columns.len() + usize::from(change.of_cart);
        if files > 1 {
            for c in &columns {
                let left = self.columns.entry(*c).or_default();
                left.shared.insert(id, files as i64);
            }
        }
        if files > 1 || change.names.iter().any(|n| *n > 0) {
            self.unfiled.insert(id);
        }
    }

    /// Whether the log on disk lacks a change to several columns or one of a train or cart.
    pub fn is_unfiled(&self) -> bool {
        !self.unfiled.is_empty()
    }

    /// What is at `cells` is written with something the log knows nothing of.
    pub fn forget(&mut self, cells: impl IntoIterator<Item = Pos>) {
        for p in cells {
            if let Some(left) = self.columns.get_mut(&column(p)) {
                left.cells.remove(&p);
                left.taken.retain(|t| t.1.at != p);
            }
        }
    }

    /// Column `column` is written as it is now. None for one no change was made to, or not compared
    /// yet: it is as it was.
    pub fn write(&mut self, column: Column) -> Option<Write> {
        let mut log_first = false;
        if let Some(left) = self.columns.get_mut(&column) {
            if left.unread {
                return None;
            }
            let last = left.last();
            left.written = Some((last, false));
            let name = self.names.entry(column).or_default();
            *name = last.max(*name);
            log_first = left.shared.keys().any(|id| self.unfiled.contains(id));
        }
        let name = *self.names.get(&column)?;
        Some(Write { name, log_first })
    }

    /// The log is on disk as it is now.
    pub fn filed(&mut self) {
        self.unfiled.clear();
    }

    /// A save ended, `flushed` when all of it is on the disk: the log lets go of what the columns
    /// on disk have, at a flushed save or one save later.
    pub fn saved(&mut self, flushed: bool) {
        self.columns.retain(|_, left| {
            let Some((id, saved)) = left.written else {
                return true;
            };
            if left.unread || !(flushed || saved) {
                left.written = Some((id, true));
                return true;
            }
            left.keep_after(id);
            left.written = None;
            !left.is_empty()
        });
    }

    pub fn is_empty(&self) -> bool {
        self.columns.is_empty()
    }

    pub fn columns(&self) -> impl Iterator<Item = (Column, &Left<T, R>)> {
        self.columns.iter().map(|(c, left)| (*c, left))
    }

    /// The last change column `column` has, if any.
    pub fn name(&self, column: Column) -> Option<i64> {
        self.names.get(&column).copied()
    }

    /// Column `column` came in naming change `id` as its last.
    pub fn came(&mut self, column: Column, id: i64) {
        let name = self.names.entry(column).or_default();
        *name = id.max(*name);
    }

    /// Column `column` read back from the log on disk.
    pub fn read(&mut self, column: Column, mut left: Left<T, R>) {
        left.unread = true;
        self.columns.insert(column, left);
    }

    /// Column `column` is to be looked at like those read back, though the log may have nothing of
    /// it.
    pub fn expect(&mut self, column: Column) {
        self.columns.entry(column).or_insert_with(|| Left {
            unread: true,
            ..Left::default()
        });
    }

    /// The last change column `column`, on disk naming the changes `trains` of trains, has by
    /// those: an older version names them there and not as its last.
    pub fn last_by_trains(&self, column: Column, trains: &[i64]) -> i64 {
        let names = self.columns.get(&column).map(|left| &left.names);
        let has = names
            .into_iter()
            .flatten()
            .filter(|n| trains.contains(&n.1));
        has.map(|n| n.0).max().unwrap_or(0)
    }

    /// The columns read back that weren't compared with the log yet.
    pub fn unread(&self) -> Vec<Column> {
        let unread = self.columns.iter().filter(|(_, left)| left.unread);
        unread.map(|(c, _)| *c).collect()
    }

    pub fn is_unread(&self, column: Column) -> bool {
        self.columns.get(&column).is_some_and(|left| left.unread)
    }
}

impl<T: Clone, R: Clone> Log<T, R> {
    /// The columns read back, each on disk with the change `on_disk` says as its last: what those
    /// lack that are torn from another, which they have from now on. The log forgets the changes
    /// no column on disk has, as the disk is whole without them; whether there were any.
    pub fn compare(
        &mut self,
        on_disk: &BTreeMap<Column, i64>,
    ) -> (BTreeMap<Column, Left<T, R>>, bool) {
        let mut behind = BTreeSet::new();
        let mut lack: HashMap<i64, i64> = HashMap::new();
        for (c, name) in on_disk {
            self.came(*c, *name);
            let Some(left) = self.columns.get_mut(c) else {
                continue;
            };
            left.unread = false;
            left.keep_after(*name);
            if left.is_empty() {
                self.columns.remove(c);
                continue;
            }
            behind.insert(*c);
            for id in left.shared.keys() {
                *lack.entry(*id).or_default() += 1;
            }
        }
        let mut torn = BTreeMap::new();
        while let Some(c) = behind
            .iter()
            .copied()
            .find(|c| self.columns[c].is_torn(&lack))
        {
            behind.remove(&c);
            let left = self.columns[&c].clone();
            for id in left.shared.keys() {
                *lack.entry(*id).or_default() -= 1;
            }
            torn.insert(c, left);
        }
        for c in &behind {
            self.columns.remove(c);
        }
        (torn, !behind.is_empty())
    }
}

/// The world's times a log on disk goes with: that of the last save, or as the world opened, and
/// that of the save going on. At any other the world went on without the log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Times(pub [i64; 2]);

impl Times {
    pub fn opened(now: i64) -> Self {
        Self([now; 2])
    }

    pub fn save_starts(self, now: i64) -> Self {
        Self([self.0[1], now])
    }

    pub fn fits(self, now: i64) -> bool {
        self.0.contains(&now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Column = [0, 0];
    const B: Column = [1, 0];
    const IN_A: Pos = [1, 64, 1];
    const IN_B: Pos = [17, 64, 1];

    fn change(cells: &[(Pos, &'static str)]) -> Change<&'static str, &'static str> {
        Change {
            cells: cells.to_vec(),
            taken: Vec::new(),
            rests: Vec::new(),
            names: BTreeSet::new(),
            of_cart: false,
        }
    }

    /// The log as the next game reads it.
    fn reopened(log: &Log<&'static str, &'static str>) -> Log<&'static str, &'static str> {
        let mut next = Log::default();
        for (c, left) in log.columns() {
            next.read(c, left.clone());
        }
        next
    }

    /// What the columns get, each of `on_disk` with its last change there; whether any was left out.
    fn opened(
        log: &Log<&'static str, &'static str>,
        on_disk: &[(Column, i64)],
    ) -> (BTreeMap<Column, Left<&'static str, &'static str>>, bool) {
        reopened(log).compare(&on_disk.iter().copied().collect())
    }

    fn write(name: i64, log_first: bool) -> Option<Write> {
        Some(Write { name, log_first })
    }

    #[test]
    fn a_column_on_disk_from_before_a_change_gets_it_and_one_from_after_doesn_t() {
        let mut log = Log::default();
        log.changed(5, change(&[(IN_A, "air"), (IN_B, "anchor")]));
        assert_eq!(log.write([5, 5]), None);
        assert_eq!(log.write(B), write(5, true));
        log.filed();
        assert_eq!(log.write(A), write(5, false), "it is on disk");
        let mut next = reopened(&log);
        assert_eq!(next.unread(), [A, B]);
        let (torn, left_out) = next.compare(&BTreeMap::from([(A, 0), (B, 5)]));
        assert_eq!(torn.keys().collect::<Vec<_>>(), [&A]);
        assert_eq!(torn[&A].cells[&IN_A], (5, "air"));
        assert!(!left_out);
        assert!(next.unread().is_empty());
        assert!(!next.is_empty(), "until the column is written");
        assert_eq!(next.write(A), write(5, false));
        next.saved(true);
        assert!(next.is_empty());
        assert_eq!(next.write(A), write(5, false), "it goes on naming it");
    }

    #[test]
    fn a_column_gets_only_what_came_after_the_change_it_names() {
        let mut log = Log::default();
        let other = [2, 64, 1];
        log.changed(5, change(&[(IN_A, "x"), (other, "y")]));
        log.changed(6, change(&[(IN_A, "air"), (IN_B, "x")]));
        let (torn, _) = opened(&log, &[(A, 5), (B, 6)]);
        assert_eq!(torn[&A].cells, BTreeMap::from([(IN_A, (6, "air"))]));
        let (torn, _) = opened(&log, &[(A, 4), (B, 6)]);
        let left = &torn[&A];
        let why = "one column's change too: the next built on it";
        assert_eq!((left.cells.len(), left.last()), (2, 6), "{why}");
    }

    #[test]
    fn changes_no_column_on_disk_has_are_left_out() {
        let mut log = Log::default();
        let in_c = [33, 64, 1];
        let c = column(in_c);
        log.changed(5, change(&[(IN_A, "air"), (IN_B, "x")]));
        log.changed(6, change(&[(IN_B, "air"), (in_c, "x")]));
        log.changed(7, change(&[(IN_A, "y")]));
        let (torn, left_out) = opened(&log, &[(A, 0), (B, 0), (c, 0)]);
        assert!(torn.is_empty() && left_out);
        // What a column gets has the changes of others in it, and they get them too.
        for on_disk in [
            [(A, 0), (B, 0), (c, 6)],
            [(A, 5), (B, 0), (c, 0)],
            [(A, 0), (B, 5), (c, 0)],
        ] {
            let (torn, left_out) = opened(&log, &on_disk);
            let all = [(A, 7), (B, 6), (c, 6)];
            let want: Vec<_> = match on_disk {
                // A has 5, and 7 is its own; B gets 5 with the 6 it shares with C.
                [(A, 5), ..] => all[1..].to_vec(),
                // A lacks the 5 that B has, and nobody has B's 6.
                [_, (B, 5), _] => all[..1].to_vec(),
                _ => all[..2].to_vec(),
            };
            let got: Vec<_> = torn.iter().map(|(c, left)| (*c, left.last())).collect();
            assert_eq!(got, want, "{on_disk:?}");
            assert_eq!(left_out, on_disk[2].1 == 0, "{on_disk:?}");
        }
        // One that couldn't be loaded may have it.
        let (torn, _) = opened(&log, &[(A, 0)]);
        assert_eq!(torn[&A].last(), 7);
        // A column that let go of a change is on disk with it.
        log.write(c);
        log.saved(true);
        let (torn, left_out) = opened(&log, &[(A, 0), (B, 0)]);
        assert_eq!((torn.len(), left_out), (2, false));
    }

    /// A bearing and its hub in A, its arm in B: it lands a quarter round, wholly in A.
    #[test]
    fn a_change_that_covers_a_shared_one_still_needs_the_log() {
        let mut log = Log::default();
        log.changed(5, change(&[(IN_A, "moving"), (IN_B, "air")]));
        log.changed(6, change(&[(IN_A, "stands"), ([1, 64, 2], "arm")]));
        assert_eq!(log.write(A), write(6, true), "B on disk still has the arm");
        let (torn, _) = opened(&log, &[(A, 6), (B, 0)]);
        assert_eq!(torn[&B].cells[&IN_B], (5, "air"));
    }

    #[test]
    fn it_goes_with_the_last_save_and_the_one_going_on() {
        let times = Times::opened(40);
        assert!(times.fits(40) && !times.fits(41) && !times.fits(39));
        let times = times.save_starts(90);
        assert!(times.fits(40), "killed before `level.dat` was written");
        assert!(times.fits(90) && !times.fits(60));
        let times = times.save_starts(90).save_starts(120);
        assert!(times.fits(90) && times.fits(120) && !times.fits(40));
    }

    #[test]
    fn a_change_to_one_column_needs_no_log_on_disk() {
        let mut log = Log::default();
        log.changed(5, change(&[(IN_A, "x")]));
        assert_eq!(log.write(A), write(5, false));
        log.changed(6, change(&[(IN_A, "air"), (IN_B, "x")]));
        log.changed(7, change(&[(IN_B, "air")]));
        assert_eq!(log.write(A), write(6, true));
    }

    fn paid(
        at: Pos,
        item: &'static str,
        count: i64,
        placed: Pos,
    ) -> Change<&'static str, &'static str> {
        let taken = vec![Taken { at, item, count }];
        let cells = change(&[(placed, "x")]);
        Change { taken, ..cells }
    }

    fn owed(left: &Left<&'static str, &'static str>) -> Vec<(&'static str, i64)> {
        left.taken.iter().map(|t| (t.1.item, t.1.count)).collect()
    }

    /// A machine at B pays from a store in A, which the game writes between its shots.
    #[test]
    fn a_store_on_disk_owes_only_what_was_taken_since() {
        let mut log = Log::default();
        log.changed(5, paid(IN_A, "plank", 1, IN_B));
        log.changed(6, paid(IN_A, "cog", 2, IN_B));
        log.changed(7, paid(IN_A, "plank", 3, IN_B));
        assert_eq!(log.write(A), write(7, true), "it names what it paid");
        log.filed();
        log.changed(8, paid(IN_A, "plank", 1, IN_B));
        log.changed(9, paid(IN_A, "plank", -4, IN_B));
        assert_eq!(log.columns().next().unwrap().1.taken.len(), 3);
        for (on_disk, owes) in [
            (0, vec![("plank", 4), ("cog", 2), ("plank", -3)]),
            (7, vec![("plank", -3)]),
        ] {
            let (torn, _) = opened(&log, &[(A, on_disk), (B, 9)]);
            assert_eq!(owed(&torn[&A]), owes, "{on_disk}");
            assert_eq!(torn[&A].last(), 9);
        }
        // Neither has the change, or both.
        assert!(opened(&log, &[(A, 7), (B, 7)]).0.is_empty());
        assert!(opened(&log, &[(A, 9), (B, 9)]).0.is_empty());
        // The store is ahead: the blocks it paid for come.
        let (torn, _) = opened(&log, &[(A, 9), (B, 0)]);
        assert_eq!(torn.keys().collect::<Vec<_>>(), [&B]);
        log.write(A);
        log.saved(true);
        assert!(log.columns().all(|(c, _)| c == B), "on disk with all of it");
    }

    #[test]
    fn two_machines_at_one_store_owe_both() {
        let mut log = Log::default();
        log.changed(5, paid(IN_A, "plank", 1, IN_B));
        log.changed(6, paid(IN_A, "plank", 1, [33, 64, 1]));
        let (torn, _) = opened(&log, &[(A, 0), (B, 5), ([2, 0], 6)]);
        assert_eq!(owed(&torn[&A]), [("plank", 2)]);
    }

    #[test]
    fn a_store_a_change_left_whole_owes_only_what_came_after() {
        let mut log = Log::default();
        log.changed(5, paid(IN_A, "plank", 7, IN_B));
        let mut lands = change(&[(IN_A, "chest"), (IN_B, "air")]);
        lands.taken = paid(IN_A, "plank", 1, IN_B).taken;
        log.changed(6, lands);
        let owes = |log: &Log<_, _>| owed(&opened(log, &[(A, 0), (B, 6)]).0[&A]);
        assert_eq!(owes(&log), []);
        log.changed(7, paid(IN_A, "plank", 2, IN_B));
        assert_eq!(owes(&log), [("plank", 2)]);
        log.forget([IN_A]);
        assert!(log.columns().next().unwrap().1.taken.is_empty());
    }

    #[test]
    fn it_lets_go_at_a_flushed_save_or_the_one_after() {
        for flushed in [true, false] {
            let mut log = Log::default();
            log.changed(5, change(&[(IN_A, "air"), (IN_B, "x")]));
            log.write(A);
            log.saved(flushed);
            if !flushed {
                assert_eq!(log.columns().count(), 2);
                log.saved(false);
            }
            let left: Vec<_> = log.columns().map(|(c, _)| c).collect();
            assert_eq!(left, [B], "not written yet");
            log.changed(6, change(&[(IN_B, "y")]));
            log.write(B);
            log.changed(7, change(&[(IN_B, "z")]));
            log.saved(true);
            assert!(!log.is_empty(), "changed since it was written");
            log.write(B);
            log.saved(true);
            assert!(log.is_empty());
        }
    }

    #[test]
    fn names_go_with_the_change_and_forgotten_cells_don_t() {
        let mut log = Log::default();
        let of_train = |cells| Change {
            names: BTreeSet::from([3]),
            ..change(cells)
        };
        log.changed(5, of_train(&[(IN_A, "air"), (IN_B, "x")]));
        log.forget([IN_A, [500, 0, 0]]);
        // The railway's file has the change named 3, whatever the columns on disk have.
        let (torn, _) = opened(&log, &[(A, 0), (B, 0)]);
        assert!(torn[&A].cells.is_empty());
        assert_eq!(torn[&A].names, BTreeSet::from([(5, 3)]));
        assert!(!opened(&log, &[(A, 5), (B, 0)]).0.contains_key(&A));
        assert_eq!(log.last_by_trains(A, &[2, 3]), 5);
        assert_eq!(log.last_by_trains(A, &[2]), 0);
        // One to a single column goes with the railway's file too.
        log.filed();
        assert!(!log.is_unfiled());
        log.changed(6, of_train(&[(IN_A, "x")]));
        assert!(log.is_unfiled());
    }

    #[test]
    fn a_column_expected_is_unread_until_it_was_looked_at() {
        let mut log = Log::default();
        log.changed(5, change(&[(IN_A, "air"), (IN_B, "x")]));
        let mut next = reopened(&log);
        next.expect(A);
        next.expect([7, 7]);
        assert_eq!(next.unread(), [A, B, [7, 7]]);
        let on_disk = BTreeMap::from([(A, 0), (B, 5), ([7, 7], 0)]);
        let (torn, left_out) = next.compare(&on_disk);
        assert_eq!(
            torn.keys().collect::<Vec<_>>(),
            [&A],
            "it keeps what it had"
        );
        assert!(!left_out && next.unread().is_empty());
    }

    #[test]
    fn a_column_older_than_a_change_of_a_cart_is_brought_up_to_it_alone() {
        let mut log = Log::default();
        let mut of_cart = change(&[(IN_A, "air")]);
        of_cart.of_cart = true;
        log.changed(5, of_cart);
        assert!(log.is_unfiled());
        assert_eq!(log.write(A), write(5, true));
        let mut log = reopened(&log);
        let (torn, left_out) = log.compare(&BTreeMap::from([(A, 0)]));
        assert_eq!(torn[&A].cells[&IN_A], (5, "air"));
        assert!(!left_out);
    }
}
