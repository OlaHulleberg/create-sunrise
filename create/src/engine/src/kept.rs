//! What the columns on disk hold of structures whose anchors went ([`RemovedAnchor`]): the game
//! writes a column when it likes, one before the structure lands and the next after it. A
//! column written before the landing keeps the structure; one it lands in that is written after
//! names it as landed there, so a world that died between the two puts back only the rest.
//! The same goes for the blocks a train took or gave back, which the railway's file holds
//! instead of a column ([`OnDisk::changed`]).
//!
//! [`RemovedAnchor`]: crate::world::RemovedAnchor

use std::collections::{BTreeSet, HashMap};

type Column = [i32; 2];

/// The column a cell is in.
pub fn column(p: [i32; 3]) -> Column {
    [p[0] >> 4, p[2] >> 4]
}

/// A structure whose anchor went, until its anchor's column is written without it.
#[derive(Clone, Debug)]
struct Kept {
    id: i64,
    /// Its anchor's; None for a train's change, which the railway's file holds.
    column: Option<Column>,
    /// Whether that column was written with it.
    written: bool,
    /// The columns it landed in, once it did.
    landed: Option<BTreeSet<Column>>,
    /// Those of a train's change that weren't written since.
    unwritten: BTreeSet<Column>,
}

/// A level's structures that its columns on disk may hold.
#[derive(Debug, Default)]
pub struct OnDisk {
    kept: Vec<Kept>,
    /// Loaded columns that name structures as landed there.
    named: HashMap<Column, Vec<i64>>,
    /// Train changes the railway's file let go of, with the columns that may still name them.
    gone: Vec<(i64, BTreeSet<Column>)>,
}

/// What a column written now has to say.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Written {
    /// The structures that wait.
    pub waiting: Vec<i64>,
    /// Those that landed here while their anchor's column still holds them.
    pub landed: Vec<i64>,
    /// Train changes it named, which it no longer does.
    pub unnamed: Vec<i64>,
}

impl OnDisk {
    /// Structure `id` waits, its anchor having gone from `column`.
    pub fn waits(&mut self, id: i64, column: Column) {
        self.kept.push(Kept {
            id,
            column: Some(column),
            written: false,
            landed: None,
            unwritten: BTreeSet::new(),
        });
    }

    /// Change `id`, blocks a train took from `columns` or gave back to them, which the
    /// railway's file holds. Every column written from now on names it, until [`Self::settled`].
    /// More of its columns may follow.
    pub fn changed(&mut self, id: i64, columns: BTreeSet<Column>) {
        let named = |c: &Column| self.landed_in(*c).contains(&id);
        let unwritten: BTreeSet<Column> = columns.iter().filter(|c| !named(c)).copied().collect();
        if let Some(k) = self.kept.iter_mut().find(|k| k.id == id) {
            let known = k.landed.get_or_insert_default();
            k.unwritten.extend(unwritten.difference(known));
            known.extend(columns);
            return;
        }
        self.kept.push(Kept {
            id,
            column: None,
            written: true,
            landed: Some(columns),
            unwritten,
        });
    }

    /// Whether every column of change `id` was written since.
    pub fn all_written(&self, id: i64) -> bool {
        let mut kept = self.kept.iter();
        kept.all(|k| k.id != id || k.unwritten.is_empty())
    }

    /// The columns of change `id`, any of which may name it on disk.
    pub fn columns_of(&self, id: i64) -> Vec<Column> {
        let k = self.kept.iter().find(|k| k.id == id);
        let columns = k.and_then(|k| k.landed.as_ref());
        columns.into_iter().flatten().copied().collect()
    }

    /// The railway's file was written without change `id`. The loaded columns that named it,
    /// to write again; the others stop naming it once they come in.
    pub fn settled(&mut self, id: i64) -> Vec<Column> {
        let Some(i) = self.kept.iter().position(|k| k.id == id) else {
            return Vec::new();
        };
        let k = self.kept.remove(i);
        self.gone.push((id, k.landed.unwrap_or_default()));
        self.unname(id)
    }

    /// The train changes let go of and the columns that may still name them.
    pub fn gone(&self) -> &[(i64, BTreeSet<Column>)] {
        &self.gone
    }

    /// Change `id` was let go of, as the railway's file says, and `columns` may still name it.
    /// The loaded ones that do, to write again.
    pub fn read_gone(&mut self, id: i64, columns: BTreeSet<Column>) -> Vec<Column> {
        self.gone.push((id, columns));
        self.unname(id)
    }

    /// No loaded column names `id` any more. Those that did.
    fn unname(&mut self, id: i64) -> Vec<Column> {
        let mut did = Vec::new();
        self.named.retain(|column, ids| {
            let before = ids.len();
            ids.retain(|n| *n != id);
            if ids.len() < before {
                did.push(*column);
            }
            !ids.is_empty()
        });
        did
    }

    /// Column `column` came in holding structure `id`. False for one known already: it waits
    /// still, or landed since the column was written.
    pub fn read(&mut self, id: i64, column: Column) -> bool {
        let new = !self.kept.iter().any(|k| k.id == id);
        if new {
            self.waits(id, column);
            self.kept.last_mut().expect("just pushed").written = true;
        }
        new
    }

    /// Column `column` came in naming `ids` as landed there. Whether it names a change let go
    /// of, which it no longer does once written.
    pub fn read_landed(&mut self, column: Column, mut ids: Vec<i64>) -> bool {
        let before = ids.len();
        let gone = |id: &i64| {
            self.gone
                .iter()
                .any(|(g, c)| g == id && c.contains(&column))
        };
        ids.retain(|id| !gone(id));
        let stale = ids.len() < before;
        self.named.insert(column, ids);
        stale
    }

    /// The structures column `column` came in naming.
    pub fn landed_in(&self, column: Column) -> &[i64] {
        self.named.get(&column).map_or(&[], Vec::as_slice)
    }

    pub fn column_unloaded(&mut self, column: Column) {
        self.named.remove(&column);
    }

    /// Whether structure `id` is in its anchor's column on disk.
    pub fn holds(&self, id: i64) -> bool {
        self.kept.iter().any(|k| k.id == id && k.written)
    }

    /// Structure `id` landed in `columns`. The columns to write again for it.
    pub fn landed(&mut self, id: i64, columns: BTreeSet<Column>) -> Vec<Column> {
        let Some(i) = self.kept.iter().position(|k| k.id == id) else {
            return Vec::new();
        };
        if !self.kept[i].written {
            self.kept.remove(i);
            return Vec::new();
        }
        let mut again: Vec<Column> = self.kept[i].column.into_iter().collect();
        again.extend(self.unname(id));
        self.kept[i].landed = Some(columns);
        again
    }

    /// Column `column` is written as it is now. None when it has nothing to say and held nothing.
    pub fn write(&mut self, column: Column) -> Option<Written> {
        let mut now = Written::default();
        let mut held = false;
        self.kept.retain_mut(|k| {
            if k.column == Some(column) {
                held = true;
                if k.landed.is_none() {
                    k.written = true;
                    now.waiting.push(k.id);
                }
                return k.landed.is_none();
            }
            if k.landed.as_ref().is_some_and(|c| c.contains(&column)) {
                k.unwritten.remove(&column);
                now.landed.push(k.id);
            }
            true
        });
        self.gone.retain_mut(|(id, columns)| {
            if columns.remove(&column) {
                now.unnamed.push(*id);
            }
            !columns.is_empty()
        });
        let says = !now.landed.is_empty() || !now.unnamed.is_empty();
        (held || says).then_some(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Column = [0, 0];
    const B: Column = [1, 0];

    fn says(waiting: &[i64], landed: &[i64]) -> Option<Written> {
        Some(Written {
            waiting: waiting.to_vec(),
            landed: landed.to_vec(),
            unnamed: Vec::new(),
        })
    }

    #[test]
    fn one_that_lands_before_its_column_is_written_leaves_nothing() {
        let mut d = OnDisk::default();
        d.waits(7, A);
        assert_eq!(d.write(B), None);
        assert!(!d.holds(7));
        assert!(d.landed(7, BTreeSet::from([A, B])).is_empty());
        assert_eq!((d.write(A), d.write(B)), (None, None));
    }

    #[test]
    fn a_column_written_after_the_landing_names_it_until_its_anchor_s_is_written_again() {
        let mut d = OnDisk::default();
        d.waits(7, A);
        assert_eq!(d.write(A), says(&[7], &[]));
        assert!(d.holds(7));
        assert_eq!(d.landed(7, BTreeSet::from([A, B])), [A]);
        assert_eq!(d.write([5, 5]), None, "it didn't land there");
        assert_eq!(d.write(B), says(&[], &[7]));
        assert_eq!(d.write(B), says(&[], &[7]), "as often as it is written");
        assert_eq!(d.write(A), says(&[], &[]));
        assert_eq!((d.write(A), d.write(B)), (None, None));
    }

    #[test]
    fn a_train_s_change_is_named_by_every_column_written_until_the_railway_s_file_drops_it() {
        let mut d = OnDisk::default();
        d.changed(7, BTreeSet::from([A, B]));
        assert_eq!(d.write([5, 5]), None);
        assert_eq!(d.write(A), says(&[], &[7]));
        assert!(!d.all_written(7), "one is on disk as it was before");
        assert_eq!(d.write(B), says(&[], &[7]));
        assert!(d.all_written(7));
        assert_eq!(d.columns_of(7), [A, B]);
        assert_eq!(d.write(A), says(&[], &[7]), "the file still holds it");
        d.read_landed(A, vec![3, 7]);
        assert_eq!(d.settled(7), [A], "loaded, it is written again");
        assert_eq!(d.landed_in(A), [3]);
        let unnamed = |id| {
            Some(Written {
                unnamed: vec![id],
                ..Written::default()
            })
        };
        assert_eq!(d.write(A), unnamed(7));
        assert!(!d.read_landed(A, vec![3]));
        // B wasn't loaded: it names it until it comes in and is written.
        assert!(d.read_landed(B, vec![7]));
        assert_eq!(d.landed_in(B), []);
        assert_eq!(d.write(B), unnamed(7));
        assert!(d.gone().is_empty());
        assert!(!d.read_landed(B, vec![7]), "written since");
        assert_eq!((d.write(A), d.write(B)), (None, None));
    }

    #[test]
    fn a_train_s_change_read_back_waits_only_for_the_columns_that_do_not_name_it() {
        let mut d = OnDisk::default();
        d.read_landed(A, vec![3, 7]);
        d.changed(7, BTreeSet::from([A, B]));
        assert!(!d.all_written(7));
        assert_eq!(d.write(B), says(&[], &[7]));
        assert!(d.all_written(7));
        assert_eq!(d.settled(7), [A]);
        assert_eq!(d.landed_in(A), [3]);
        assert_eq!(d.gone(), [(7, BTreeSet::from([A, B]))]);
        // Read back after the game died, with B loaded naming it.
        let mut d = OnDisk::default();
        d.read_landed(B, vec![7]);
        assert_eq!(d.read_gone(7, BTreeSet::from([A, B])), [B]);
        assert!(d.read_landed(A, vec![7, 3]));
        assert_eq!((d.landed_in(A), d.landed_in(B)), (&[3][..], &[][..]));
    }

    #[test]
    fn a_train_s_change_told_of_column_by_column_is_one() {
        let mut d = OnDisk::default();
        d.changed(7, BTreeSet::from([A]));
        assert_eq!(d.write(B), None, "its blocks are still to land there");
        assert_eq!(d.write(A), says(&[], &[7]));
        d.changed(7, BTreeSet::from([A, B]));
        assert!(!d.all_written(7), "B isn't written yet");
        assert_eq!(d.columns_of(7), [A, B]);
        assert_eq!(d.write(B), says(&[], &[7]));
        assert!(d.all_written(7));
        d.settled(7);
        assert_eq!(d.gone(), [(7, BTreeSet::from([A, B]))]);
        assert!(d.settled(7).is_empty(), "once");
    }

    #[test]
    fn a_column_that_comes_back_in_the_same_game_brings_back_no_second_one() {
        let mut d = OnDisk::default();
        d.waits(7, A);
        d.write(A);
        assert!(!d.read(7, A), "it waits still");
        d.landed(7, BTreeSet::from([B]));
        assert!(!d.read(7, A), "it landed since");
    }

    #[test]
    fn one_read_from_disk_lands_and_every_column_that_told_of_it_is_written_again() {
        let mut d = OnDisk::default();
        assert!(d.read(7, A));
        assert!(!d.read(7, A));
        d.read_landed(B, vec![3, 7]);
        assert!(d.landed_in(B).contains(&7));
        let again = d.landed(7, BTreeSet::from([A, B]));
        assert_eq!(again, [A, B]);
        assert_eq!(d.landed_in(B), [3], "another's stays");
        assert_eq!(d.write(B), says(&[], &[7]), "its anchor's column isn't yet");
        assert_eq!(d.write(A), says(&[], &[]));
        assert_eq!(d.write(B), None);
        d.column_unloaded(B);
        assert!(d.landed_in(B).is_empty());
    }
}
