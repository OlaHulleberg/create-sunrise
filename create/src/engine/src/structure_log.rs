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
        let rest = self.rest.iter().map(|r| r.0);
        let names = self.names.iter().map(|n| n.0);
        cells.chain(rest).chain(names).max().unwrap_or(0)
    }

    /// Only what changed after change `id` stays.
    fn keep_after(&mut self, id: i64) {
        self.cells.retain(|_, c| c.0 > id);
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

/// A store beside a [`Payer`], its cells and what it holds.
pub type Store<H> = (BTreeSet<Pos>, H);

#[derive(Debug)]
struct Known<H> {
    store: Store<H>,
    /// Its columns still to be written since something else changed it.
    unwritten: BTreeSet<Column>,
    /// Whether what was taken from it is in no change yet.
    paid: bool,
}

/// What a machine that pays from the stores beside it and sets blocks down elsewhere did, as one
/// change. What something else put into a store or took from it is also in a file of its own, which
/// would not go with the change. So the machine says nothing of what it took from such a store, nor
/// of what it did since, until the store's columns were written: all of it is in the log or nothing.
#[derive(Debug)]
pub struct Payer<H> {
    /// The stores after it last took something.
    stores: Vec<Known<H>>,
    /// Where it set blocks down since its last change, in columns not written since.
    placed: BTreeSet<Pos>,
}

impl<H> Default for Payer<H> {
    fn default() -> Self {
        Payer {
            stores: Vec::new(),
            placed: BTreeSet::new(),
        }
    }
}

impl<H: PartialEq> Payer<H> {
    /// `store` is on disk as it is, as its columns were just read.
    pub fn read(&mut self, store: Store<H>) {
        let was = self.stores.iter().position(|k| k.store.0 == store.0);
        let paid = was.is_some_and(|i| self.stores.swap_remove(i).paid);
        self.stores.push(Known {
            store,
            unwritten: BTreeSet::new(),
            paid,
        });
    }

    /// It took something: every store `before` and, in the same order, `after`.
    pub fn took(&mut self, before: Vec<Store<H>>, after: Vec<Store<H>>) {
        let known = std::mem::take(&mut self.stores);
        for (before, after) in before.into_iter().zip(after) {
            let was = known.iter().find(|k| k.store.0 == before.0);
            let unwritten = match was {
                Some(k) if k.store == before => k.unwritten.clone(),
                _ => before.0.iter().map(|p| column(*p)).collect(),
            };
            let paid = before != after || was.is_some_and(|k| k.paid);
            self.stores.push(Known {
                store: after,
                unwritten,
                paid,
            });
        }
    }

    /// It took something or set blocks down at `placed`: the cells of the change besides its own,
    /// if it says.
    pub fn did(&mut self, placed: impl IntoIterator<Item = Pos>) -> Option<BTreeSet<Pos>> {
        self.placed.extend(placed);
        let mut paid = self.stores.iter_mut().filter(|k| k.paid);
        if paid.any(|k| !k.unwritten.is_empty()) {
            return None;
        }
        let mut cells = std::mem::take(&mut self.placed);
        for k in self.stores.iter_mut().filter(|k| k.paid) {
            k.paid = false;
            cells.extend(&k.store.0);
        }
        Some(cells)
    }

    /// Column `written` is written as it is now.
    pub fn written(&mut self, written: Column) {
        for k in &mut self.stores {
            k.unwritten.remove(&written);
        }
        self.placed.retain(|p| column(*p) != written);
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
            of_cart: false,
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

    /// What the columns get, each of `on_disk` with its last change there; whether any was left out.
    fn opened(
        log: &Log<&'static str, ()>,
        on_disk: &[(Column, i64)],
    ) -> (BTreeMap<Column, Left<&'static str, ()>>, bool) {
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

    #[test]
    fn a_payer_tells_all_it_did_or_nothing() {
        let (chest, far) = ([2, 64, 1], [-1, 64, 1]);
        let stores = |a: i32, b: i32| {
            let store = |p: Pos, n: i32| (BTreeSet::from([p]), n);
            vec![store(chest, a), store(far, b)]
        };
        let mut payer = Payer::default();
        // Nothing tells what came into the chest before.
        payer.took(stores(9, 5), stores(8, 5));
        assert_eq!(payer.did([IN_B]), None);
        payer.written(B);
        assert_eq!(payer.did([[17, 65, 0]]), None);
        payer.written(A);
        payer.took(stores(8, 5), stores(7, 5));
        let all = BTreeSet::from([chest, [17, 65, 0], IN_B]);
        assert_eq!(payer.did([IN_B]), Some(all));
        assert_eq!(payer.did([IN_B]), Some(BTreeSet::from([IN_B])));
        // Something else took from it.
        payer.took(stores(6, 5), stores(5, 5));
        assert_eq!(payer.did([IN_B]), None);
        payer.took(stores(5, 5), stores(4, 5));
        assert_eq!(payer.did([]), None, "until its column is written");
        payer.written(A);
        assert_eq!(payer.did([]), Some(BTreeSet::from([chest, IN_B])));
        // From the other for the first time.
        payer.took(stores(4, 5), stores(4, 4));
        assert_eq!(payer.did([]), None);
        payer.written([-1, 0]);
        assert_eq!(payer.did([]), Some(BTreeSet::from([far])));
        // As its column was read, nothing else can have changed it.
        let mut payer = Payer::default();
        payer.read(stores(9, 5).remove(0));
        payer.took(stores(9, 5), stores(8, 5));
        assert_eq!(payer.did([IN_B]), Some(BTreeSet::from([chest, IN_B])));
        payer.took(stores(8, 5), stores(8, 4));
        assert_eq!(payer.did([]), None);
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
