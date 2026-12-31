//! What a cart's structure held as something moved between it and the world. The game's file for
//! entities has the cart and that of a column the chest, written at other moments: after a crash
//! what was moved can be in both or in neither. So each move has a number, which the column names as
//! its last change and the cart keeps, and the log has what the structure held after each move
//! that a column on disk may name, and before the first. As a world opens, the numbers its columns
//! name say how far the world is, and the cart holds what it did then.

use std::collections::{BTreeMap, BTreeSet};

/// A column of a level.
pub type Column = (usize, [i32; 2]);

/// What a structure holds, for [`CargoLog`] to compare.
pub trait Contents: Clone {
    /// What is in both, where that is known: nothing the one or the other lacks.
    fn least(&self, other: &Self) -> Self;
}

#[derive(Clone, Debug, PartialEq)]
pub struct State<R> {
    /// The move it held this after.
    pub since: i64,
    /// The columns the move was with. None, if the log itself has what it did to them.
    pub with: BTreeSet<Column>,
    pub held: R,
    /// Whether a column was written since with it as its last change.
    written: bool,
    /// The saves that ended since.
    saves: u8,
}

impl<R> State<R> {
    pub fn new(since: i64, with: BTreeSet<Column>, held: R) -> Self {
        Self {
            since,
            with,
            held,
            written: false,
            saves: 0,
        }
    }
}

#[derive(Clone, Debug)]
struct Cargo<R> {
    /// The first is what it held before all the others.
    states: Vec<State<R>>,
    /// Read back, and not all columns looked at.
    unread: bool,
    /// Read back, and its cart not met since.
    unmet: bool,
}

#[derive(Clone, Debug)]
pub struct CargoLog<R> {
    /// By the cart's UUID.
    carts: BTreeMap<u128, Cargo<R>>,
    /// Whether the log on disk lacks something.
    unfiled: bool,
    /// The change each column read back named on disk.
    names: BTreeMap<Column, i64>,
}

impl<R> Default for CargoLog<R> {
    fn default() -> Self {
        Self {
            carts: BTreeMap::new(),
            unfiled: false,
            names: BTreeMap::new(),
        }
    }
}

impl<R: Contents> CargoLog<R> {
    /// Move `since` with the columns `with` left `now` on cart `cart`, which held `before` since
    /// move `was`. The columns that are to name it: those of the moves it covers too, as columns that
    /// take turns would add a state with every move. The least it held during those is a state of its
    /// own.
    pub fn moved(
        &mut self,
        cart: u128,
        was: (i64, impl FnOnce() -> R),
        mut now: State<R>,
    ) -> BTreeSet<Column> {
        self.unfiled = true;
        let cargo = self.carts.entry(cart).or_insert_with(|| Cargo {
            states: vec![State::new(was.0, BTreeSet::new(), was.1())],
            unread: false,
            unmet: false,
        });
        // The moves no file names.
        let open = |s: &State<R>| !s.written && s.with.is_empty() == now.with.is_empty();
        let named = cargo.states[1..].iter().rposition(|s| !open(s));
        let from = named.map_or(1, |i| i + 2);
        let again = |s: &State<R>| s.with == now.with || !s.with.is_disjoint(&now.with);
        let mut least: Option<R> = None;
        if let Some(i) = cargo.states[from..].iter().position(again) {
            for covered in cargo.states.drain(from + i..) {
                now.with.extend(covered.with);
                least = Some(match least {
                    Some(least) => least.least(&covered.held),
                    None => covered.held,
                });
            }
        }
        let with = now.with.clone();
        // Of columns only some of which are on disk one may have what the cart gave it in between.
        if let Some(held) = least.filter(|_| with.len() > 1) {
            let held = held.least(&now.held);
            cargo.states.push(State::new(now.since, with.clone(), held));
        }
        cargo.states.push(now);
        with
    }

    /// Column `column` is about to be written. Whether the log has to be on disk first.
    pub fn column_written(&mut self, column: Column) -> bool {
        let mut any = false;
        for state in self.carts.values_mut().flat_map(|c| &mut c.states) {
            if state.with.contains(&column) {
                state.written = true;
                any = true;
            }
        }
        any && self.unfiled
    }

    pub fn is_unfiled(&self) -> bool {
        self.unfiled
    }

    pub fn filed(&mut self) {
        self.unfiled = false;
    }

    pub fn is_empty(&self) -> bool {
        self.carts.is_empty()
    }

    /// A save ended, `flushed` when all of it is on the disk: what cart and columns had by then is
    /// in their files at a flushed save or one save later.
    pub fn saved(&mut self, flushed: bool) {
        self.carts.retain(|_, cargo| {
            if cargo.unread || cargo.unmet {
                return true;
            }
            for state in &mut cargo.states {
                state.saves = state.saves.saturating_add(1);
                state.written = true;
            }
            let on_disk = |s: &State<R>| flushed || s.saves > 1;
            let last = cargo.states.iter().rposition(on_disk);
            cargo.states.drain(..last.unwrap_or(0));
            last.is_none() || cargo.states.len() > 1
        });
    }

    /// The structure of cart `cart` is on it no more.
    pub fn gone(&mut self, cart: u128) {
        self.unfiled |= self.carts.remove(&cart).is_some();
    }

    pub fn carts(&self) -> impl Iterator<Item = (u128, &[State<R>])> {
        self.carts.iter().map(|(cart, c)| (*cart, &*c.states))
    }

    /// Cart `cart` read back from the log on disk.
    pub fn read(&mut self, cart: u128, states: Vec<State<R>>) {
        let unread = states.iter().any(|s| !s.with.is_empty());
        let settled = if unread {
            0
        } else {
            states.len().saturating_sub(1)
        };
        let states: Vec<_> = states.into_iter().skip(settled).collect();
        if !states.is_empty() {
            let cargo = Cargo {
                states,
                unread,
                unmet: true,
            };
            self.carts.insert(cart, cargo);
        }
    }

    /// The columns whose names on disk are still to be told.
    pub fn unread(&self) -> BTreeSet<Column> {
        let unread = self.carts.values().filter(|c| c.unread);
        let all = unread.flat_map(|c| &c.states).flat_map(|s| &s.with);
        all.filter(|c| !self.names.contains_key(*c))
            .copied()
            .collect()
    }

    /// Column `column` names `name` as its last change on disk, 0 for none.
    pub fn on_disk(&mut self, column: Column, name: i64) {
        self.names.insert(column, name);
    }

    /// Each cart read back whose columns were all told of holds what fits those from now on, by
    /// a number of its own from `new_id` where that is no state it was in. Whether there was one.
    pub fn settle(&mut self, mut new_id: impl FnMut() -> i64) -> bool {
        let names = &self.names;
        let mut any = false;
        for cargo in self.carts.values_mut().filter(|c| c.unread) {
            let mut columns = cargo.states.iter().flat_map(|s| &s.with);
            if !columns.all(|c| names.contains_key(c)) {
                continue;
            }
            let has = |s: &State<R>, c: &Column| names.get(c).is_some_and(|name| *name >= s.since);
            let mut states = std::mem::take(&mut cargo.states).into_iter();
            let Some(mut held) = states.next() else {
                continue;
            };
            let mut whole = true;
            for state in states {
                let there = state.with.iter().filter(|c| has(&state, c)).count();
                let all = there == state.with.len();
                if whole && all {
                    held = state;
                    continue;
                }
                whole = false;
                if all || there > 0 {
                    // The world has this move and not one before it: rather too few than twice.
                    held = State::new(new_id(), BTreeSet::new(), held.held.least(&state.held));
                }
            }
            held.with.clear();
            cargo.states = vec![held];
            cargo.unread = false;
            any = true;
        }
        self.unfiled |= any;
        any
    }

    /// Whether what cart `cart` holds can't be told yet.
    pub fn is_unread(&self, cart: u128) -> bool {
        self.carts.get(&cart).is_some_and(|c| c.unread)
    }

    /// Whether cart `cart`, read back, is still to come from its file.
    pub fn is_unmet(&self, cart: u128) -> bool {
        self.carts.get(&cart).is_some_and(|c| c.unmet)
    }

    /// Cart `cart` came from a file with what it held since move `since`: the move it is to hold
    /// something else since, and that.
    pub fn met(&mut self, cart: u128, since: i64) -> Option<(i64, R)> {
        let cargo = self.carts.get_mut(&cart).filter(|c| !c.unread && c.unmet)?;
        cargo.unmet = false;
        let right = cargo.states.last()?;
        (right.since != since).then(|| (right.since, right.held.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many items each slot holds.
    type Slots = Vec<i64>;

    impl Contents for Slots {
        fn least(&self, other: &Self) -> Self {
            self.iter().zip(other).map(|(a, b)| *a.min(b)).collect()
        }
    }

    const CART: u128 = 1;
    const A: Column = (0, [0, 0]);
    const B: Column = (1, [9, 9]);

    fn moved(log: &mut CargoLog<Slots>, since: i64, with: &[Column], was: &[i64], now: &[i64]) {
        let state = State::new(since, with.iter().copied().collect(), now.to_vec());
        log.moved(CART, (0, || was.to_vec()), state);
    }

    /// The log as the next game reads it, the columns naming `names`, and what the cart that was
    /// written since move `since` with `has` holds then.
    fn opened(log: &CargoLog<Slots>, names: &[(Column, i64)], since: i64, has: &[i64]) -> Slots {
        let mut next = CargoLog::default();
        for (cart, states) in log.carts() {
            next.read(cart, states.to_vec());
        }
        for (column, name) in names {
            next.on_disk(*column, *name);
        }
        assert!(next.unread().is_empty());
        next.settle(|| 100);
        next.met(CART, since).map_or(has.to_vec(), |now| now.1)
    }

    #[test]
    fn a_cart_holds_what_fits_the_column_on_disk_whichever_was_written() {
        let mut log = CargoLog::default();
        moved(&mut log, 5, &[A], &[33], &[20]);
        moved(&mut log, 6, &[A], &[20], &[0]);
        assert_eq!(log.carts().next().unwrap().1.len(), 2, "no file names 5");
        assert!(log.column_written(A) && log.is_unfiled());
        log.filed();
        assert!(!log.column_written(A));
        for (name, holds) in [(0, 33), (6, 0), (7, 0)] {
            assert_eq!(opened(&log, &[(A, name)], 0, &[33]), [holds], "cart older");
            assert_eq!(opened(&log, &[(A, name)], 6, &[0]), [holds], "cart newer");
        }
        assert_eq!(opened(&log, &[(A, 6)], 6, &[4]), [4], "it got others since");
    }

    #[test]
    fn a_column_written_in_between_names_the_state_it_was_in() {
        let mut log = CargoLog::default();
        moved(&mut log, 5, &[A], &[33], &[20]);
        log.column_written(A);
        moved(&mut log, 6, &[A], &[20], &[10]);
        moved(&mut log, 7, &[A], &[10], &[0]);
        for (name, holds) in [(0, 33), (5, 20), (7, 0)] {
            for (since, has) in [(0, 33), (5, 20), (7, 0)] {
                assert_eq!(opened(&log, &[(A, name)], since, &[has]), [holds]);
            }
        }
    }

    #[test]
    fn with_a_move_missing_before_one_that_is_there_it_holds_too_few_and_never_twice() {
        let mut log = CargoLog::default();
        moved(&mut log, 5, &[A], &[8, 0], &[8, 40]);
        moved(&mut log, 6, &[B], &[8, 40], &[0, 40]);
        let holds = |a, b| opened(&log, &[(A, a), (B, b)], 6, &[0, 40]);
        assert_eq!(holds(5, 6), [0, 40]);
        assert_eq!(holds(5, 0), [8, 40]);
        assert_eq!(holds(0, 0), [8, 0]);
        assert_eq!(holds(0, 6), [0, 0], "A still has the 40, and B the 8");
        let mut both = CargoLog::default();
        moved(&mut both, 5, &[A, B], &[8, 0], &[0, 40]);
        assert_eq!(opened(&both, &[(A, 5), (B, 0)], 0, &[8, 0]), [0, 0]);
    }

    #[test]
    fn columns_that_take_turns_name_the_last_move_and_add_no_states() {
        let mut log = CargoLog::default();
        let mut names = BTreeMap::new();
        for since in 1..=3000 {
            let at = if since % 2 == 0 { A } else { B };
            let state = State::new(since, BTreeSet::from([at]), vec![3000 - since, since]);
            let with = log.moved(CART, (0, || vec![3000, 0]), state);
            names.extend(with.into_iter().map(|c| (c, since)));
        }
        assert!(log.carts().next().unwrap().1.len() <= 3);
        let has = [names[&A], names[&B]];
        let holds = |a, b| opened(&log, &[(A, a), (B, b)], 3000, &[0, 3000]);
        assert_eq!(holds(has[0], has[1]), [0, 3000]);
        assert_eq!(holds(0, 0), [3000, 0]);
        assert_eq!(holds(has[0], 0), [0, 0]);
        log.column_written(A);
        moved(&mut log, 3001, &[A], &[0, 3000], &[7, 7]);
        assert!(
            log.carts().next().unwrap().1.len() <= 4,
            "A names the one before"
        );
    }

    /// Hoppers of three columns put items in a cart and take them out in random order, columns and
    /// the cart are written at random moments, and the game dies. Moves told as one leave the cart
    /// no more than each on its own would.
    #[test]
    fn moves_told_as_one_never_leave_more_in_the_cart() {
        const ALL: [Column; 3] = [A, B, (0, [5, 5])];
        let mut seed = 1_u64;
        let mut pick = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005);
            seed = seed.wrapping_add(1);
            (seed >> 33) % n
        };
        let mut same = 0;
        for world in 0..20_000 {
            let mut log = CargoLog::default();
            let (mut names, mut on_disk, mut last) = ([0; 3], [0; 3], [0; 3]);
            let mut has = [0; 3];
            let mut moves = vec![(0, 0, 20)];
            for id in 1..=2 + pick(12) as i64 {
                let i = pick(3) as usize;
                if pick(8) == 0 {
                    log.column_written(ALL[i]);
                    (on_disk[i], has[i]) = (names[i], last[i]);
                    continue;
                }
                let (was, held) = (moves[moves.len() - 1], pick(40) as i64);
                let now = State::new(id, BTreeSet::from([ALL[i]]), vec![held]);
                let named = log.moved(CART, (was.0, || vec![was.2]), now);
                for (c, name) in ALL.iter().zip(&mut names) {
                    *name = if named.contains(c) { id } else { *name };
                }
                // Those with one column in a row are one, till that is written.
                if moves.len() > 1 && was.1 == i && has[i] < was.0 {
                    moves.pop();
                }
                last[i] = id;
                moves.push((id, i, held));
            }
            // What the cart would hold, had the log each move and the columns only their own.
            let (mut each, mut whole) = (20, true);
            for (id, i, held) in &moves[1..] {
                let there = has[*i] >= *id;
                whole &= there;
                each = match (whole, there) {
                    (true, _) => *held,
                    (false, true) => each.min(*held),
                    (false, false) => each,
                };
            }
            let (since, _, held) = moves[moves.len() - 1];
            let names: Vec<_> = ALL.into_iter().zip(on_disk).collect();
            let holds = opened(&log, &names, since, &[held])[0];
            assert!(
                holds <= each,
                "world {world}: {holds} for {each}: {moves:?}"
            );
            same += i64::from(holds == each);
        }
        assert!(same > 10_000, "nor fewer in most: {same}");
    }

    #[test]
    fn what_the_log_itself_did_to_the_world_always_counts() {
        let mut log = CargoLog::default();
        moved(&mut log, 5, &[], &[9], &[8]);
        assert_eq!(opened(&log, &[], 0, &[9]), [8]);
        assert!(!log.column_written(A));
    }

    #[test]
    fn it_lets_go_once_the_files_have_it_and_after_a_crash_once_its_cart_was_met() {
        let mut log = CargoLog::default();
        moved(&mut log, 5, &[A], &[33], &[20]);
        log.saved(false);
        assert!(!log.is_empty());
        moved(&mut log, 6, &[A], &[20], &[10]);
        log.saved(false);
        let since = |log: &CargoLog<Slots>| {
            let states = log.carts().next().map(|c| c.1.to_vec());
            states.map(|s| s.iter().map(|s| s.since).collect::<Vec<_>>())
        };
        assert_eq!(since(&log), Some(vec![5, 6]));
        let mut next = CargoLog::default();
        next.read(CART, log.carts().next().unwrap().1.to_vec());
        assert_eq!(next.unread(), BTreeSet::from([A]));
        next.saved(true);
        assert!(!next.settle(|| 100) && next.is_unread(CART) && next.met(CART, 5).is_none());
        next.on_disk(A, 6);
        assert!(next.settle(|| 100) && next.is_unfiled());
        next.saved(true);
        assert_eq!(since(&next), Some(vec![6]), "its cart is in no level yet");
        let mut again = CargoLog::default();
        again.read(CART, next.carts().next().unwrap().1.to_vec());
        assert_eq!(again.met(CART, 5), Some((6, vec![10])), "killed again");
        assert_eq!(next.met(CART, 5), Some((6, vec![10])));
        assert_eq!(next.met(CART, 5), None);
        next.saved(true);
        assert!(next.is_empty());
        log.saved(false);
        assert!(log.is_empty());
        moved(&mut log, 7, &[A], &[10], &[0]);
        log.saved(true);
        assert!(log.is_empty());
    }
}
