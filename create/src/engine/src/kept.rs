//! What the columns on disk hold of structures whose anchors went ([`RemovedAnchor`]): the game
//! writes a column when it likes, one before the structure lands and the next after it. A
//! column written before the landing keeps the structure; one it lands in that is written after
//! names it as landed there, so a world that died between the two puts back only the rest.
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
    /// Its anchor's.
    column: Column,
    /// Whether that column was written with it.
    written: bool,
    /// The columns it landed in, once it did.
    landed: Option<BTreeSet<Column>>,
}

/// A level's structures that its columns on disk may hold.
#[derive(Debug, Default)]
pub struct OnDisk {
    kept: Vec<Kept>,
    /// Loaded columns that name structures as landed there.
    named: HashMap<Column, Vec<i64>>,
}

/// What a column written now has to say.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Written {
    /// The structures that wait.
    pub waiting: Vec<i64>,
    /// Those that landed here while their anchor's column still holds them.
    pub landed: Vec<i64>,
}

impl OnDisk {
    /// Structure `id` waits, its anchor having gone from `column`.
    pub fn waits(&mut self, id: i64, column: Column) {
        self.kept.push(Kept {
            id,
            column,
            written: false,
            landed: None,
        });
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

    /// Column `column` came in naming `ids` as landed there.
    pub fn read_landed(&mut self, column: Column, ids: Vec<i64>) {
        self.named.insert(column, ids);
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
        let mut again = vec![self.kept[i].column];
        self.named.retain(|column, ids| {
            let before = ids.len();
            ids.retain(|n| *n != id);
            if ids.len() < before {
                again.push(*column);
            }
            !ids.is_empty()
        });
        self.kept[i].landed = Some(columns);
        again
    }

    /// Column `column` is written as it is now. None when it has nothing to say and held nothing.
    pub fn write(&mut self, column: Column) -> Option<Written> {
        let mut now = Written::default();
        let mut held = false;
        self.kept.retain_mut(|k| {
            if k.column == column {
                held = true;
                if k.landed.is_none() {
                    k.written = true;
                    now.waiting.push(k.id);
                }
                return k.landed.is_none();
            }
            if k.landed.as_ref().is_some_and(|c| c.contains(&column)) {
                now.landed.push(k.id);
            }
            true
        });
        (held || !now.landed.is_empty()).then_some(now)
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
