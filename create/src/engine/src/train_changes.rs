//! When the railway's file may forget a train assembled or taken apart. The file holds the change
//! until the world on disk has all of it: its columns ([`crate::kept::OnDisk::changed`]) and what
//! a train taken apart let off, the mobs that sat on it and its schedule. The game writes those
//! apart from the columns, so each is put back after a crash only while no copy of it can be on
//! disk: until it is in the level and a save ended since, its chunk was unloaded with it, or a
//! player holding it was saved.

use crate::kept::column;
use std::collections::{BTreeMap, BTreeSet};

/// Something a train taken apart let off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Off {
    /// A mob that sat on it, by UUID.
    Mob(u128),
    Schedule,
}

type Pos = [i32; 3];
type Column = [i32; 2];

/// What a change did to a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Did<T> {
    /// The train took this block.
    Took(T),
    /// The train gave a block back there.
    Gave,
}

/// What the columns on disk still need for the changes they lack.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lack {
    /// Cells with a block that a train took.
    pub cleared: BTreeSet<Pos>,
    /// Cells with a block still to be put back, and the change that gave it.
    pub placed: BTreeMap<Pos, i64>,
}

/// What `steps`, in the order they happened, leave to do on disk, all in one: a block given back
/// and taken again is never put there. `has` says whether a column has a change, and `stands`
/// whether a cell on disk has the block that was taken: another stays.
pub fn lack<T>(
    steps: impl IntoIterator<Item = (i64, Pos, Did<T>)>,
    has: impl Fn(Column, i64) -> bool,
    stands: impl Fn(Pos, &T) -> bool,
) -> Lack {
    let mut lack = Lack::default();
    for (id, p, did) in steps {
        if has(column(p), id) {
            continue;
        }
        match did {
            Did::Gave => {
                lack.placed.insert(p, id);
            }
            Did::Took(block) => {
                if lack.placed.remove(&p).is_none() && stands(p, &block) {
                    lack.cleared.insert(p);
                }
            }
        }
    }
    lack
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Where {
    /// Not in the level: only the file has it.
    Waiting,
    /// In the level, not yet written by a save.
    Out,
    /// Given to this player, until their data is saved.
    With(u128),
    /// Held by this player as the game writes them, until it has.
    Saving(u128),
}

#[derive(Debug)]
struct Change {
    id: i64,
    /// Read from the file, its columns not looked at yet.
    unread: bool,
    /// A save that may still be writing ended since its columns were written.
    saved: bool,
    off: Vec<(Off, Where)>,
}

/// The changes the railway's file holds.
#[derive(Debug, Default)]
pub struct Changes {
    list: Vec<Change>,
}

/// What the file forgets as a save ends.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Forget {
    /// What was let off and is on disk now.
    pub off: Vec<(i64, Off)>,
    /// The changes the world on disk has all of.
    pub settled: Vec<i64>,
}

impl Changes {
    /// Change `id` happened; `read` when it was read back from the file.
    pub fn happened(&mut self, id: i64, read: bool) {
        self.list.push(Change {
            id,
            unread: read,
            saved: false,
            off: Vec::new(),
        });
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The changes in the order they happened.
    pub fn ids(&self) -> Vec<i64> {
        self.list.iter().map(|c| c.id).collect()
    }

    /// The first change read back, of those `of` takes, whose columns weren't looked at yet: they
    /// are now.
    pub fn next_unread(&mut self, of: impl Fn(i64) -> bool) -> Option<i64> {
        let c = self.list.iter_mut().find(|c| c.unread && of(c.id))?;
        c.unread = false;
        Some(c.id)
    }

    /// Whether change `id` was read back and its columns weren't looked at yet.
    pub fn is_unread(&self, id: i64) -> bool {
        self.list.iter().any(|c| c.id == id && c.unread)
    }

    fn set(&mut self, id: i64, off: Off, at: Where) {
        let Some(c) = self.list.iter_mut().find(|c| c.id == id) else {
            return;
        };
        match c.off.iter_mut().find(|(o, _)| *o == off) {
            Some(w) => w.1 = at,
            None => c.off.push((off, at)),
        }
    }

    /// `off` of change `id` isn't in the level yet.
    pub fn waits(&mut self, id: i64, off: Off) {
        self.set(id, off, Where::Waiting);
    }

    /// `off` of change `id` is in the level now.
    pub fn out(&mut self, id: i64, off: Off) {
        self.set(id, off, Where::Out);
    }

    /// The schedule of change `id` went to `player`.
    pub fn given(&mut self, id: i64, player: u128) {
        self.set(id, Off::Schedule, Where::With(player));
    }

    /// `off` of change `id` has a copy on disk: the file forgets it. Whether it had it.
    pub fn on_disk(&mut self, id: i64, off: Off) -> bool {
        let Some(c) = self.list.iter_mut().find(|c| c.id == id) else {
            return false;
        };
        let before = c.off.len();
        c.off.retain(|(o, _)| *o != off);
        c.off.len() < before
    }

    /// Whether `off` of change `id` is in the level, not yet saved.
    pub fn is_out(&self, id: i64, off: Off) -> bool {
        let c = self.list.iter().find(|c| c.id == id);
        c.is_some_and(|c| c.off.contains(&(off, Where::Out)))
    }

    /// The changes whose schedule a player was given, and who.
    pub fn given_to(&self) -> Vec<(i64, u128)> {
        let of = |c: &Change| {
            c.off.iter().find_map(|(_, w)| match w {
                Where::With(p) | Where::Saving(p) => Some((c.id, *p)),
                _ => None,
            })
        };
        self.list.iter().filter_map(of).collect()
    }

    /// The game is about to write `player`, who was given the schedule of change `id`: whether
    /// they still hold it. Else it is somewhere in the world, which a save writes.
    pub fn player_saves(&mut self, id: i64, player: u128, holds: bool) {
        let at = match holds {
            true => Where::Saving(player),
            false => Where::Out,
        };
        self.set(id, Off::Schedule, at);
    }

    /// `player`'s data was saved: the changes whose schedule they held, which the file forgets.
    pub fn player_saved(&mut self, player: u128) -> Vec<i64> {
        let mut had = Vec::new();
        for c in &mut self.list {
            let before = c.off.len();
            c.off.retain(|(_, w)| *w != Where::Saving(player));
            if c.off.len() < before {
                had.push(c.id);
            }
        }
        had
    }

    /// A save ended, `flushed` when all of it is on the disk; `all_written` says whether every
    /// column of a change was written since. What was in the level is on disk now, in the
    /// entities it wrote, whether or not they were flushed: put back, it could be there twice. A
    /// change is forgotten once nothing it let off waits and its columns are on disk: at a flushed
    /// save, or one save later.
    pub fn saved(&mut self, flushed: bool, all_written: impl Fn(i64) -> bool) -> Forget {
        let mut forget = Forget::default();
        for c in &mut self.list {
            c.off.retain(|&(o, w)| {
                let out = w == Where::Out;
                if out {
                    forget.off.push((c.id, o));
                }
                !out
            });
        }
        self.list.retain_mut(|c| {
            if c.unread || !c.off.is_empty() || !all_written(c.id) {
                return true;
            }
            if flushed || c.saved {
                forget.settled.push(c.id);
                return false;
            }
            c.saved = true;
            true
        });
        forget
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOB: Off = Off::Mob(9);

    #[test]
    fn a_block_taken_and_given_back_again_and_again_is_put_there_once() {
        use Did::{Gave, Took};
        let (p, q) = ([1, 64, 1], [17, 64, 1]);
        let steps = [
            (1, p, Took("chest")),
            (1, q, Took("vault")),
            (2, p, Gave),
            (2, q, Gave),
            (3, p, Took("chest")),
            (3, q, Took("vault")),
            (4, p, Gave),
            (4, q, Gave),
        ];
        let lacks = |n: usize, had: [i64; 2], on_disk: &'static str| {
            let has = move |c: Column, id| id <= had[usize::from(c == column(q))];
            let stands = move |_, block: &&str| on_disk.contains(*block);
            lack(steps[..n].iter().copied(), has, stands)
        };
        let lack = |cleared: &[Pos], placed: &[(Pos, i64)]| Lack {
            cleared: cleared.iter().copied().collect(),
            placed: placed.iter().copied().collect(),
        };
        let both = "chest vault";
        assert_eq!(lacks(8, [0, 0], both), lack(&[p, q], &[(p, 4), (q, 4)]));
        assert_eq!(lacks(6, [0, 0], both), lack(&[p, q], &[]));
        assert_eq!(lacks(8, [1, 1], "air"), lack(&[], &[(p, 4), (q, 4)]));
        assert_eq!(lacks(8, [4, 2], both), lack(&[q], &[(q, 4)]));
        assert_eq!(lacks(8, [4, 4], both), Lack::default());
        // Another block stands where the chest was.
        assert_eq!(lacks(2, [0, 0], "vault"), lack(&[q], &[]));
        // Cleared on disk, and the game died before the rest landed: the same is left to do.
        assert_eq!(lacks(8, [0, 0], "air"), lack(&[], &[(p, 4), (q, 4)]));
    }

    fn one(off: &[(Off, Where)]) -> Changes {
        let mut c = Changes::default();
        c.happened(1, false);
        for &(o, w) in off {
            c.set(1, o, w);
        }
        c
    }

    #[test]
    fn what_was_let_off_into_the_level_is_forgotten_at_the_next_save_flushed_or_not() {
        for flushed in [false, true] {
            let mut c = one(&[(MOB, Where::Out), (Off::Schedule, Where::Out)]);
            let f = c.saved(flushed, |_| false);
            assert_eq!(f.off, [(1, MOB), (1, Off::Schedule)]);
            assert!(f.settled.is_empty(), "its columns aren't written");
            assert!(c.saved(flushed, |_| false).off.is_empty());
        }
    }

    #[test]
    fn one_waiting_keeps_its_own_change_only() {
        let mut c = one(&[(MOB, Where::Waiting)]);
        c.happened(2, false);
        c.out(2, Off::Schedule);
        let f = c.saved(true, |_| true);
        assert_eq!(f.off, [(2, Off::Schedule)]);
        assert_eq!(f.settled, [2]);
        for _ in 0..3 {
            assert!(c.saved(true, |_| true).settled.is_empty(), "never on disk");
        }
        c.out(1, MOB);
        assert!(
            c.saved(false, |_| true).settled.is_empty(),
            "one save later"
        );
        assert_eq!(c.saved(false, |_| true).settled, [1]);
        assert!(c.is_empty());
    }

    #[test]
    fn a_change_with_unwritten_columns_or_unread_stays() {
        let mut c = Changes::default();
        c.happened(1, true);
        c.happened(2, false);
        for _ in 0..2 {
            assert!(c.saved(true, |id| id == 1).settled.is_empty());
        }
        assert!(c.is_unread(1) && !c.is_unread(2));
        assert_eq!(c.next_unread(|_| true), Some(1));
        assert!(!c.is_unread(1));
        assert_eq!(c.next_unread(|_| true), None);
        assert_eq!(c.saved(true, |id| id == 1).settled, [1]);
    }

    #[test]
    fn a_schedule_given_to_a_player_goes_with_their_save_only() {
        let mut c = Changes::default();
        c.happened(1, false);
        c.given(1, 7);
        assert_eq!(c.given_to(), [(1, 7)]);
        assert!(c.saved(true, |_| true).off.is_empty());
        assert!(c.player_saved(7).is_empty(), "they weren't seen to hold it");
        c.player_saves(1, 7, true);
        assert_eq!(c.given_to(), [(1, 7)], "their file may still fail");
        assert!(c.saved(true, |_| true).off.is_empty());
        assert!(c.player_saved(8).is_empty());
        assert_eq!(c.player_saved(7), [1]);
        assert_eq!(c.saved(true, |_| true).settled, [1]);
    }

    #[test]
    fn a_schedule_a_player_no_longer_holds_waits_for_the_world_s_save() {
        let mut c = Changes::default();
        c.happened(1, false);
        c.given(1, 7);
        c.player_saves(1, 7, false);
        assert!(c.is_out(1, Off::Schedule) && c.given_to().is_empty());
        assert!(c.player_saved(7).is_empty());
        assert_eq!(c.saved(true, |_| false).off, [(1, Off::Schedule)]);
    }

    #[test]
    fn a_copy_on_disk_is_forgotten_at_once() {
        let mut c = one(&[(MOB, Where::Waiting), (Off::Schedule, Where::Out)]);
        assert!(c.is_out(1, Off::Schedule));
        assert!(c.on_disk(1, MOB));
        assert!(!c.on_disk(1, MOB));
        assert!(c.on_disk(1, Off::Schedule));
        assert_eq!(
            c.saved(true, |_| true),
            Forget {
                off: Vec::new(),
                settled: vec![1],
            }
        );
    }
}
