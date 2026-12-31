//! Where the structures of carts are. A structure on a cart is in the game's file for entities, and
//! one a cart became the item of is with a player or in a container, all written at other moments
//! than the columns its blocks left ([`crate::structure_log`]). So the log has the structure itself
//! until one of those files has it, and where the game may have written the cart: as the world opens
//! after a crash those places are looked at, and those its item was seen in. A copy there counts
//! unless the log says it is an older one, and only what is nowhere is put down from the log.
//!
//! A cart that leaves the place it was last written at can be nowhere too, as the game writes that
//! place without it before the next one with it. From then on the log has the cart as well, until
//! it was written where it is.

use std::collections::{BTreeMap, BTreeSet};

type Column = [i32; 2];

/// One of the game's files a cart or its item can be in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// The entities of a column of a level.
    Entities(usize, Column),
    /// The block entities of a column of a level.
    Blocks(usize, Column),
    /// A player's own data.
    Player(u128),
}

/// The last thing that happened to a cart with a structure.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry<R> {
    /// The change it was.
    pub id: i64,
    /// The level and the assembler it was put together at.
    pub at: (usize, [i32; 3]),
    /// Its structure; none once that was put down, or is on another cart.
    pub carried: Option<R>,
    /// The cart itself, once it left a place that has it with its structure.
    pub cart: Option<R>,
    /// Whether the cart went, as its item.
    pub picked_up: bool,
    /// The change its item names, if it is one or came from one.
    pub item: i64,
    /// The files that item was seen in. A player's has it for certain; whether a column was
    /// written with it, or has it still, is seen only as the world opens.
    pub item_in: Vec<Place>,
    /// Those of them read back and not looked at.
    unchecked: Vec<Place>,
    /// Whether a save ended since.
    saved: bool,
    /// Read back, not yet compared with the game's files.
    unread: bool,
    /// The level it was last written in, if it was read back.
    written_in: Option<usize>,
}

impl<R> Entry<R> {
    pub fn new(id: i64, at: (usize, [i32; 3]), carried: Option<R>) -> Self {
        Self {
            id,
            at,
            carried,
            cart: None,
            picked_up: false,
            item: 0,
            item_in: Vec::new(),
            unchecked: Vec::new(),
            saved: false,
            unread: false,
            written_in: None,
        }
    }

    /// Whether no file is known to have its item: the cart it was counts then.
    fn is_loose_item(&self) -> bool {
        let known = !self.item_in.is_empty() && self.unchecked.is_empty();
        self.picked_up && self.carried.is_some() && !known
    }
}

/// What is left to do for a cart read back.
#[derive(Clone, Debug, PartialEq)]
pub enum Found<R> {
    /// A place wasn't looked at yet.
    Wait,
    /// The game's files are right.
    Right,
    /// No file has its structure, which goes to its assembler.
    PutDown(R),
    /// No file has its structure, which goes on the cart, the second.
    PutOn(R, R),
}

#[derive(Clone, Debug)]
pub struct CartLog<R> {
    /// By the cart's UUID.
    entries: BTreeMap<u128, Entry<R>>,
    /// Where the game may have written each cart with a structure, the last place last.
    places: BTreeMap<u128, Vec<Place>>,
    /// The last place each cart was at as the last save ended.
    saved_at: BTreeMap<u128, Place>,
    /// Whether the log on disk lacks something.
    unfiled: bool,
}

impl<R> Default for CartLog<R> {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            places: BTreeMap::new(),
            saved_at: BTreeMap::new(),
            unfiled: false,
        }
    }
}

impl<R> CartLog<R> {
    /// Cart `cart` took a structure, put it down or became an item.
    pub fn changed(&mut self, cart: u128, entry: Entry<R>) {
        self.unfiled = true;
        self.entries.insert(cart, entry);
    }

    /// Cart `cart` is written at `place`, or was.
    pub fn is_at(&mut self, cart: u128, place: Place) {
        let places = self.places.entry(cart).or_default();
        if places.last() != Some(&place) {
            places.retain(|p| *p != place);
            places.push(place);
            if let Some(on) = self.entries.get_mut(&cart) {
                on.saved = false;
                self.unfiled = true;
            }
        }
    }

    /// Whether cart `cart`, at `place` now, left the place that has it: the log needs it whole.
    pub fn has_left(&self, cart: u128, place: Place) -> bool {
        let left = self.places(cart).last().is_some_and(|last| *last != place);
        left && self.entries.get(&cart).is_none_or(|on| {
            on.cart.is_none() && on.carried.is_some() && !on.picked_up && !on.unread
        })
    }

    /// Cart `cart` left the place that has it, with `carried` on it since change
    /// `id`; `at` is where that is put down by a version that knows no carts in the log.
    pub fn left(&mut self, cart: u128, id: i64, at: (usize, [i32; 3]), [on, carried]: [R; 2]) {
        let new = || Entry::new(id, at, None);
        let entry = self.entries.entry(cart).or_insert_with(new);
        entry.cart = Some(on);
        entry.carried = Some(carried);
        self.unfiled = true;
    }

    /// The carts the log has whole.
    pub fn travelling(&self) -> impl Iterator<Item = u128> {
        let on = self.entries().filter(|(_, on)| on.cart.is_some());
        on.filter(|(_, on)| !on.unread).map(|(cart, _)| cart)
    }

    /// Cart `cart` is as `now` says by now.
    pub fn is_now(&mut self, cart: u128, now: R)
    where
        R: PartialEq,
    {
        let on = self.entries.get_mut(&cart);
        if let Some(cart) = on.and_then(|on| on.cart.as_mut())
            && *cart != now
        {
            *cart = now;
            self.unfiled = true;
        }
    }

    /// Cart `cart` or the structure on it was killed. Where it was stays known: one that comes back
    /// after all has left that.
    pub fn killed(&mut self, cart: u128) {
        let lives = |on: &Entry<R>| on.carried.is_some() && !on.picked_up && !on.unread;
        if self.entries.get(&cart).is_some_and(lives) {
            self.entries.remove(&cart);
            self.unfiled = true;
        }
    }

    pub fn entry(&self, cart: u128) -> Option<&Entry<R>> {
        self.entries.get(&cart)
    }

    pub fn entries(&self) -> impl Iterator<Item = (u128, &Entry<R>)> {
        self.entries.iter().map(|(cart, on)| (*cart, on))
    }

    /// The carts whose structure the log has, and the change it is there since.
    pub fn carrying(&self) -> impl Iterator<Item = (u128, i64)> {
        let on = self
            .entries()
            .filter(|(_, on)| on.carried.is_some() && !on.picked_up && !on.unread);
        on.map(|(cart, on)| (cart, on.id))
    }

    /// Cart `cart` has `now` on it, there since change `id`: what it holds changes on the way.
    pub fn carries(&mut self, cart: u128, id: i64, now: R)
    where
        R: PartialEq,
    {
        let on = self.entries.get_mut(&cart);
        let on = on.filter(|on| on.id == id && !on.picked_up && on.carried.is_some());
        if let Some(carried) = on.and_then(|on| on.carried.as_mut())
            && *carried != now
        {
            *carried = now;
            self.unfiled = true;
        }
    }

    /// Where the game may have written cart `cart`.
    pub fn places(&self, cart: u128) -> &[Place] {
        self.places.get(&cart).map_or(&[], Vec::as_slice)
    }

    /// Cart `cart` read back from the log on disk.
    pub fn read(&mut self, cart: u128, mut entry: Entry<R>, places: Vec<Place>) {
        entry.unread = true;
        entry.written_in = places.iter().rev().find_map(|p| match p {
            Place::Entities(dim, _) => Some(*dim),
            _ => None,
        });
        let columns = entry.item_in.iter().copied();
        entry.unchecked = columns.filter(|p| !matches!(p, Place::Player(_))).collect();
        self.entries.insert(cart, entry);
        self.places.insert(cart, places);
    }

    /// Whether cart `cart` may have been written in several levels: more than one of the game's files
    /// can have it then, as it went from one to the other between their writes.
    pub fn may_be_twice(&self, cart: u128) -> bool {
        let level = |p: &Place| match p {
            Place::Entities(dim, _) => Some(*dim),
            _ => None,
        };
        let mut levels = self.places(cart).iter().filter_map(level);
        let first = levels.next();
        self.entries.get(&cart).is_some_and(|on| on.unread) && levels.any(|l| Some(l) != first)
    }

    /// Which of `levels`, whose files all have cart `cart`, keeps it: where it was written last.
    pub fn kept_in(&self, cart: u128, levels: &[usize]) -> Option<usize> {
        let last = self.entries.get(&cart).and_then(|on| on.written_in);
        let last = last.filter(|l| levels.contains(l));
        last.or(levels.first().copied())
    }

    /// The carts still to be compared with the game's files.
    pub fn unread(&self) -> impl Iterator<Item = u128> {
        self.entries().filter(|(_, on)| on.unread).map(|(c, _)| c)
    }

    /// Whether what a file has on cart `cart` since change `id` is older than what the log says.
    pub fn is_stale(&self, cart: u128, id: i64) -> bool {
        let on = self.entries.get(&cart);
        on.is_some_and(|on| on.id > id && !on.is_loose_item())
    }

    /// Compares cart `cart` with the game's files, whose copies that are stale are gone: `there`
    /// says whether one has its structure, and `looked` whether a place was looked at.
    pub fn compare(&mut self, cart: u128, there: bool, looked: impl Fn(&Place) -> bool) -> Found<R>
    where
        R: Clone,
    {
        if !self.places(cart).iter().all(looked) {
            return Found::Wait;
        }
        let Some(on) = self.entries.get_mut(&cart) else {
            return Found::Right;
        };
        if !on.unchecked.is_empty() {
            return Found::Wait;
        }
        if let Some(carried) = on.carried.as_ref().filter(|_| !there)
            && on.item_in.is_empty()
        {
            return match on.cart.clone() {
                Some(cart) => Found::PutOn(carried.clone(), cart),
                None => Found::PutDown(carried.clone()),
            };
        }
        on.unread = false;
        if there && on.picked_up {
            // Its item was in no file: it never became one.
            self.entries.remove(&cart);
        }
        Found::Right
    }

    /// The changes the items name that a file may come to have or lose.
    pub fn items(&self) -> Vec<i64> {
        let of = self.entries.values().filter(|on| on.carried.is_some());
        of.map(|on| on.item).filter(|id| *id != 0).collect()
    }

    /// `place` was seen with the items `has` in it, of [`Self::items`], as it was written. Whether
    /// that is news. A column without one it had may not be written yet.
    pub fn items_seen(&mut self, place: Place, has: &BTreeSet<i64>) -> bool {
        let mut news = false;
        for on in self.entries.values_mut() {
            if on.carried.is_none() || on.unread {
                continue;
            }
            let before = on.item_in.len();
            if !has.contains(&on.item) {
                let gone = |p: &Place| *p == place && matches!(p, Place::Player(_));
                on.item_in.retain(|p| !gone(p));
            } else if !on.item_in.contains(&place) {
                on.item_in.push(place);
            }
            news |= on.item_in.len() != before;
        }
        self.unfiled |= news;
        news
    }

    /// The columns still to be looked into for the item of cart `cart`.
    pub fn unchecked(&self, cart: u128) -> &[Place] {
        self.entries.get(&cart).map_or(&[], |on| &on.unchecked)
    }

    /// `place` came back from the disk with the items `has` in it, of [`Self::items`].
    pub fn checked(&mut self, place: Place, has: &BTreeSet<i64>) {
        for on in self.entries.values_mut() {
            on.unchecked.retain(|p| *p != place);
            if on.unread && !has.contains(&on.item) {
                on.item_in.retain(|p| *p != place);
            }
        }
    }

    /// The item of change `item` is cart `cart` now, which carries `carried` since change `id`.
    /// Whether the log had it: else the game's files do.
    pub fn set_down(&mut self, item: i64, cart: u128, id: i64, carried: R) -> bool {
        let mut picked = self.entries.values_mut();
        let old = picked.find(|on| on.picked_up && on.item == item && on.carried.is_some());
        let Some(old) = old else {
            return false;
        };
        let mut on = Entry::new(id, old.at, Some(carried));
        on.item = item;
        on.item_in = std::mem::take(&mut old.item_in);
        old.carried = None;
        old.id = id;
        self.changed(cart, on);
        true
    }

    pub fn is_unfiled(&self) -> bool {
        self.unfiled
    }

    pub fn filed(&mut self) {
        self.unfiled = false;
    }

    /// A save ended, `flushed` when all of it is on the disk: the log lets go of what the game's
    /// files have, at a flushed save or one save later. Whether it let go of anything.
    pub fn saved(&mut self, flushed: bool) -> bool {
        let before = self.entries.len();
        let places = &mut self.places;
        self.entries.retain(|cart, on| {
            // Nothing can tell an item in a file from one the log has too.
            let done = !on.unread && (flushed || on.saved || on.picked_up);
            on.saved = true;
            if done && on.carried.is_none() {
                places.remove(cart);
            }
            !done
        });
        for (cart, places) in places {
            let from = match self.entries.get(cart) {
                None => places.len().saturating_sub(1),
                Some(on) if on.unread => 0,
                // It was written without the cart by the last save.
                Some(_) => {
                    let saved_at = self.saved_at.get(cart);
                    let at = places.iter().position(|p| Some(p) == saved_at);
                    at.unwrap_or(0)
                }
            };
            places.drain(..from);
        }
        let last = |(cart, places): (&u128, &Vec<Place>)| Some((*cart, *places.last()?));
        self.saved_at = self.places.iter().filter_map(last).collect();
        self.entries.len() != before
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: (usize, [i32; 3]) = (0, [1, 64, 1]);
    const NEAR: Place = Place::Entities(0, [0, 0]);
    const FAR: Place = Place::Entities(1, [9, 9]);
    const CHEST: Place = Place::Blocks(0, [0, 0]);
    const CART: u128 = 1;

    fn took(id: i64) -> Entry<&'static str> {
        Entry::new(id, AT, Some("barrel"))
    }

    fn picked_up(id: i64) -> Entry<&'static str> {
        let mut on = took(id);
        on.picked_up = true;
        on.item = id;
        on
    }

    /// The log as the next game reads it.
    fn reopened(log: &CartLog<&'static str>) -> CartLog<&'static str> {
        let mut next = CartLog::default();
        for (cart, on) in log.entries() {
            next.read(cart, on.clone(), log.places(cart).to_vec());
        }
        next
    }

    #[test]
    fn what_no_file_has_is_put_down_once_every_place_was_looked_at() {
        let mut log = CartLog::default();
        log.changed(CART, took(5));
        assert_eq!(
            reopened(&log).compare(CART, false, |_| false),
            Found::PutDown("barrel"),
            "it was never written"
        );
        log.is_at(CART, NEAR);
        log.is_at(CART, FAR);
        let mut log = reopened(&log);
        assert_eq!(log.compare(CART, false, |p| *p == NEAR), Found::Wait);
        assert_eq!(log.compare(CART, true, |p| *p == NEAR), Found::Wait);
        assert_eq!(log.compare(CART, true, |_| true), Found::Right);
        assert_eq!(log.unread().count(), 0);
        assert!(!log.is_stale(CART, 5) && log.is_stale(CART, 4) && log.is_stale(CART, 0));
    }

    #[test]
    fn what_was_put_down_makes_every_copy_stale_and_the_entry_ends_once_looked_at() {
        let mut log = CartLog::default();
        log.is_at(CART, FAR);
        log.changed(CART, Entry::new(6, AT, None));
        let mut log = reopened(&log);
        assert!(log.is_stale(CART, 5) && log.is_stale(CART, 0));
        for _ in 0..3 {
            assert!(!log.saved(true), "not looked at");
        }
        assert_eq!(log.compare(CART, false, |_| false), Found::Wait);
        assert_eq!(log.compare(CART, false, |_| true), Found::Right);
        assert!(log.saved(true) && log.is_empty());
        assert!(log.places(CART).is_empty());
    }

    #[test]
    fn an_item_counts_only_once_a_file_has_it() {
        let mut log = CartLog::default();
        log.is_at(CART, NEAR);
        log.changed(CART, picked_up(6));
        assert_eq!(log.items(), [6]);
        // The player with it wasn't saved: its cart as the game's file has it counts.
        let mut next = reopened(&log);
        assert!(!next.is_stale(CART, 5));
        assert_eq!(next.compare(CART, true, |_| true), Found::Right);
        assert!(next.is_empty());
        // The file has none, as it was saved last before that.
        let mut next = reopened(&log);
        assert_eq!(
            next.compare(CART, false, |_| true),
            Found::PutDown("barrel")
        );
        // A chest was written with it: that counts if it is so on disk, and the cart is an older copy.
        let six = BTreeSet::from([6]);
        assert!(log.items_seen(CHEST, &six) && log.is_unfiled());
        assert!(!log.items_seen(CHEST, &six) && !log.items_seen(FAR, &BTreeSet::new()));
        let mut next = reopened(&log);
        assert_eq!(next.unchecked(CART), [CHEST]);
        assert_eq!(next.compare(CART, true, |_| true), Found::Wait);
        assert!(!next.is_stale(CART, 5), "it isn't known yet");
        next.checked(CHEST, &six);
        assert!(next.is_stale(CART, 5));
        assert_eq!(next.compare(CART, false, |_| true), Found::Right);
        // It is on disk without it, never written so or no longer.
        assert!(!log.items_seen(CHEST, &BTreeSet::new()), "seen as it opens");
        let mut next = reopened(&log);
        next.checked(CHEST, &BTreeSet::new());
        assert!(!next.is_stale(CART, 5));
        assert_eq!(
            next.compare(CART, false, |_| true),
            Found::PutDown("barrel")
        );
        log.saved(false);
        assert!(log.is_empty(), "each file has it by then");
    }

    #[test]
    fn an_item_set_down_is_the_new_cart_and_no_longer_the_old_one() {
        let mut log = CartLog::default();
        assert!(!log.set_down(6, 2, 7, "full"), "the game's files have it");
        log.changed(CART, took(5));
        assert!(!log.set_down(5, 2, 7, "full"), "it is no item");
        log.changed(CART, picked_up(6));
        log.is_at(CART, NEAR);
        assert!(log.set_down(6, 2, 7, "full"));
        assert!(!log.set_down(6, 3, 8, "full"), "a second one, in creative");
        let mut from_chest = CartLog::default();
        from_chest.changed(CART, picked_up(6));
        from_chest.items_seen(CHEST, &BTreeSet::from([6]));
        assert!(from_chest.set_down(6, 2, 7, "full"));
        assert_eq!(
            from_chest.entry(2).unwrap().item_in,
            [CHEST],
            "it may still"
        );
        let mut next = reopened(&log);
        assert!(next.is_stale(CART, 5) && !next.is_stale(2, 7));
        assert_eq!(next.compare(CART, false, |_| true), Found::Right);
        assert_eq!(next.compare(2, false, |_| true), Found::PutDown("full"));
        // While a player's file still has the item, that one counts.
        let with = Place::Player(7);
        assert!(log.items_seen(with, &BTreeSet::from([6])));
        let mut next = reopened(&log);
        assert_eq!(next.compare(2, false, |_| true), Found::Right);
        assert!(log.items_seen(with, &BTreeSet::new()));
        assert_eq!(
            reopened(&log).compare(2, false, |_| true),
            Found::PutDown("full")
        );
    }

    #[test]
    fn what_a_cart_holds_now_is_put_down_and_not_what_it_took() {
        let mut log = CartLog::default();
        log.changed(CART, took(5));
        log.filed();
        assert_eq!(log.carrying().collect::<Vec<_>>(), [(CART, 5)]);
        log.carries(CART, 5, "barrel");
        assert!(!log.is_unfiled(), "nothing changed");
        log.carries(CART, 4, "older");
        assert!(!log.is_unfiled());
        log.carries(CART, 5, "empty barrel");
        assert!(log.is_unfiled());
        let mut next = reopened(&log);
        assert_eq!(next.carrying().count(), 0, "not compared yet");
        assert_eq!(
            next.compare(CART, false, |_| true),
            Found::PutDown("empty barrel")
        );
        log.changed(CART, picked_up(6));
        log.carries(CART, 6, "barrel");
        log.changed(CART, Entry::new(7, AT, None));
        assert_eq!(log.carrying().count(), 0);
        log.carries(CART, 7, "barrel");
        assert_eq!(log.entry(CART).unwrap().carried, None);
    }

    #[test]
    fn a_cart_that_left_the_place_that_has_it_is_in_the_log_until_the_next_one_does() {
        const NEXT: Place = Place::Entities(0, [1, 0]);
        let with = Place::Player(7);
        let mut log = CartLog::default();
        assert!(!log.has_left(CART, NEAR), "it was never written");
        log.is_at(CART, NEAR);
        assert!(!log.has_left(CART, NEAR) && log.has_left(CART, NEXT) && log.has_left(CART, with));
        log.left(CART, 5, AT, ["cart", "barrel"]);
        assert!(log.is_unfiled() && !log.has_left(CART, FAR));
        assert_eq!(log.travelling().collect::<Vec<_>>(), [CART]);
        log.filed();
        log.is_now(CART, "cart");
        assert!(!log.is_unfiled());
        log.is_now(CART, "chest cart");
        assert!(log.is_unfiled());
        // On disk where it was: that counts. Written without it, and not yet elsewhere: the log.
        let right = reopened(&log).compare(CART, true, |_| true);
        assert_eq!(right, Found::Right);
        let mut next = reopened(&log);
        assert!(!next.has_left(CART, NEXT) && next.travelling().count() == 0);
        assert_eq!(next.compare(CART, false, |_| false), Found::Wait);
        let nowhere = next.compare(CART, false, |_| true);
        assert_eq!(nowhere, Found::PutOn("barrel", "chest cart"));
        assert!(!next.is_stale(CART, 5), "a file's copy is the same");
        // It goes on: no save has it where it is for certain.
        log.is_at(CART, NEXT);
        assert!(!log.saved(false));
        log.is_at(CART, FAR);
        assert!(!log.saved(false));
        assert_eq!(log.places(CART), [NEXT, FAR], "written without it twice");
        log.is_at(CART, FAR);
        assert!(log.saved(false));
        assert_eq!(log.places(CART), [FAR]);
        // Put down while the log has it.
        log.left(CART, 5, AT, ["cart", "barrel"]);
        log.changed(CART, Entry::new(6, AT, None));
        assert!(!log.has_left(CART, NEAR));
        assert_eq!(reopened(&log).compare(CART, false, |_| true), Found::Right);
    }

    #[test]
    fn of_a_cart_in_two_levels_files_the_one_written_last_counts() {
        let mut log = CartLog::default();
        log.changed(CART, took(5));
        log.is_at(CART, NEAR);
        assert!(!reopened(&log).may_be_twice(CART));
        log.is_at(CART, FAR);
        assert!(!log.may_be_twice(CART), "this game has it once");
        let mut log = reopened(&log);
        assert!(log.may_be_twice(CART));
        log.is_at(CART, NEAR);
        assert_eq!(
            log.kept_in(CART, &[0, 1]),
            Some(1),
            "that one only came first"
        );
        assert_eq!(log.kept_in(CART, &[0, 2]), Some(0));
        log.compare(CART, true, |_| true);
        assert!(!log.may_be_twice(CART));
    }

    #[test]
    fn a_killed_cart_is_in_the_log_no_more_but_what_became_an_item_is() {
        let mut log = CartLog::default();
        log.is_at(CART, NEAR);
        log.left(CART, 5, AT, ["cart", "barrel"]);
        log.filed();
        log.killed(CART);
        assert!(log.is_empty() && log.is_unfiled() && log.has_left(CART, FAR));
        log.changed(CART, picked_up(6));
        log.killed(CART);
        assert!(!log.is_empty());
        let mut next = reopened(&log);
        next.killed(CART);
        assert!(!next.is_empty(), "not compared yet");
    }

    #[test]
    fn a_cart_that_took_its_structure_since_a_save_goes_on_from_where_it_was_written() {
        let mut log = CartLog::default();
        log.changed(CART, took(5));
        assert!(!log.has_left(CART, NEAR), "its assembler has it");
        log.is_at(CART, NEAR);
        assert!(log.has_left(CART, FAR));
        log.left(CART, 5, (1, [9; 3]), ["cart", "barrel"]);
        assert_eq!(log.entry(CART).unwrap().at, AT);
    }

    #[test]
    fn it_lets_go_at_a_flushed_save_or_one_save_later() {
        let mut log = CartLog::default();
        log.is_at(CART, NEAR);
        assert!(!log.is_unfiled(), "it only moved");
        log.changed(CART, took(5));
        assert!(log.is_unfiled());
        log.filed();
        log.is_at(CART, NEAR);
        assert!(!log.is_unfiled());
        log.is_at(CART, FAR);
        assert!(log.is_unfiled());
        assert!(!log.saved(false));
        assert_eq!(log.places(CART), [NEAR, FAR]);
        assert!(log.saved(false));
        assert_eq!(log.places(CART), [FAR]);
        log.changed(CART, took(8));
        assert!(log.saved(true));
    }
}
