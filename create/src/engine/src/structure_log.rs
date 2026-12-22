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

/// A column's cells as the changes left them.
#[derive(Clone, Debug)]
pub struct Left<T, R> {
    /// Each cell, and the last change to it.
    pub cells: BTreeMap<Pos, (i64, T)>,
    /// What the column keeps besides its blocks, and the last change to that.
    pub rest: Option<(i64, R)>,
    /// What landed there that a column may still hold as waiting, or a train's file names, with the
    /// change it did.
    pub names: BTreeSet<(i64, i64)>,
    /// The change it was last written with, and whether a save ended since.
    written: Option<(i64, bool)>,
    /// Read back, not yet compared with the column.
    unread: bool,
}

impl<T, R> Default for Left<T, R> {
    fn default() -> Self {
        Self {
            cells: BTreeMap::new(),
            rest: None,
            names: BTreeSet::new(),
            written: None,
            unread: false,
        }
    }
}

impl<T, R> Left<T, R> {
    /// The last change to it.
    pub fn last(&self) -> i64 {
        let cells = self.cells.values().map(|c| c.0);
        let rest = self.rest.iter().map(|r| r.0);
        let names = self.names.iter().map(|n| n.0);
        cells.chain(rest).chain(names).max().unwrap_or(0)
    }

    /// Only what changed after change `id` stays.
    fn keep_after(&mut self, id: i64) {
        self.cells.retain(|_, c| c.0 > id);
        self.rest = self.rest.take().filter(|r| r.0 > id);
        self.names.retain(|n| n.0 > id);
    }

    fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.rest.is_none() && self.names.is_empty()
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
    pub rests: Vec<(Column, R)>,
    pub names: BTreeSet<i64>,
}

/// A level's log.
#[derive(Clone, Debug)]
pub struct Log<T, R> {
    columns: BTreeMap<Column, Left<T, R>>,
    /// The last change each column has that has any, on disk or not.
    names: HashMap<Column, i64>,
    /// The changes to several columns the log on disk hasn't got.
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
    pub fn changed(&mut self, id: i64, change: Change<T, R>) {
        let mut columns = BTreeSet::new();
        for (p, left) in change.cells {
            let c = column(p);
            columns.insert(c);
            let cells = &mut self.columns.entry(c).or_default().cells;
            cells.insert(p, (id, left));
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
        if columns.len() > 1 {
            self.unfiled.insert(id);
        }
    }

    /// `name` goes with the last change to each of `columns`.
    pub fn named(&mut self, columns: impl IntoIterator<Item = Column>, name: i64) {
        for c in columns {
            if let Some(left) = self.columns.get_mut(&c) {
                left.names.insert((left.last(), name));
            }
        }
    }

    /// What is at `cells` is written with something the log knows nothing of.
    pub fn forget(&mut self, cells: impl IntoIterator<Item = Pos>) {
        for p in cells {
            if let Some(left) = self.columns.get_mut(&column(p)) {
                left.cells.remove(&p);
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
            let mut of = left.cells.values().map(|c| c.0);
            let rest = left.rest.as_ref().map(|r| r.0);
            log_first = !self.unfiled.is_empty()
                && (of.any(|id| self.unfiled.contains(&id))
                    || rest.is_some_and(|id| self.unfiled.contains(&id)));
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
    /// Column `column`, read back, is on disk with change `name` as its last: what it lacks, which
    /// it has from now on. None when it has all.
    pub fn compare(&mut self, column: Column, name: i64) -> Option<Left<T, R>> {
        self.came(column, name);
        let left = self.columns.get_mut(&column)?;
        left.unread = false;
        left.keep_after(name);
        if left.is_empty() {
            self.columns.remove(&column);
            return None;
        }
        Some(left.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Column = [0, 0];
    const B: Column = [1, 0];
    const IN_A: Pos = [1, 64, 1];
    const IN_B: Pos = [17, 64, 1];

    fn change(cells: &[(Pos, &'static str)]) -> Change<&'static str, ()> {
        Change {
            cells: cells.to_vec(),
            rests: Vec::new(),
            names: BTreeSet::new(),
        }
    }

    /// The log as the next game reads it.
    fn reopened(log: &Log<&'static str, ()>) -> Log<&'static str, ()> {
        let mut next = Log::default();
        for (c, left) in log.columns() {
            next.read(c, left.clone());
        }
        next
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
        assert!(next.compare(B, 5).is_none());
        let left = next.compare(A, 0).unwrap();
        assert_eq!(left.cells[&IN_A], (5, "air"));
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
        let left = reopened(&log).compare(A, 5).unwrap();
        assert_eq!(
            left.cells.into_iter().collect::<Vec<_>>(),
            [(IN_A, (6, "air"))]
        );
        let left = reopened(&log).compare(A, 4).unwrap();
        assert_eq!(
            left.cells.len(),
            2,
            "one column's change too: the next built on it"
        );
        assert_eq!(left.last(), 6);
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
        log.changed(5, change(&[(IN_A, "air"), (IN_B, "x")]));
        log.named([A, [9, 9]], 3);
        log.forget([IN_A, [500, 0, 0]]);
        let left = reopened(&log).compare(A, 0).unwrap();
        assert!(left.cells.is_empty());
        assert_eq!(left.names, BTreeSet::from([(5, 3)]));
        assert!(reopened(&log).compare(A, 5).is_none());
    }
}
