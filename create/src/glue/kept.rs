//! What a client keeps of the blocks the server tells it of, by place. Create's clients read it from
//! block entities, which go with their chunks; here it stays until the server takes it back, its
//! column leaves the view (`nearby`) or the client leaves the level, and each kind has room for a
//! bounded number of places and bytes. What comes over that is left out and what is known stays.

use std::collections::HashMap;
use std::ops::Deref;

pub(super) type Pos = [i32; 3];

/// The most places of one kind: a level's, all sent to a player who joins. 65,536 are 16 in each
/// of 4,096 columns.
pub(super) const MAX_PLACES: usize = 1 << 16;

/// The most bytes of one kind beside the places themselves: 20,000 belts with 16 plain items each
/// are 24 MB.
pub(super) const MAX_BYTES: usize = 32 << 20;

/// Things by place, each with what it weighs.
pub(super) struct Kept<V> {
    map: HashMap<Pos, V>,
    sizes: HashMap<Pos, usize>,
    bytes: usize,
    /// Something was refused for room, and logged.
    refused: bool,
}

impl<V> Default for Kept<V> {
    fn default() -> Self {
        Kept {
            map: HashMap::new(),
            sizes: HashMap::new(),
            bytes: 0,
            refused: false,
        }
    }
}

impl<V> Deref for Kept<V> {
    type Target = HashMap<Pos, V>;

    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl<V> Kept<V> {
    /// Books `bytes` for `pos`; false when there is no room for them.
    fn admit(&mut self, pos: Pos, bytes: usize) -> bool {
        let old = self.sizes.get(&pos).copied();
        let total = (self.bytes - old.unwrap_or(0)).saturating_add(bytes);
        if total > MAX_BYTES || (old.is_none() && self.map.len() >= MAX_PLACES) {
            if !std::mem::replace(&mut self.refused, true) {
                log::warn!(
                    "create: the server tells of more machines of a kind than this client keeps, so some aren't shown"
                );
            }
            return false;
        }
        self.bytes = total;
        self.sizes.insert(pos, bytes);
        true
    }

    /// Keeps `value`, which holds `bytes`, at `pos`; false when there is no room for it.
    pub fn insert(&mut self, pos: Pos, value: V, bytes: usize) -> bool {
        let fits = self.admit(pos, bytes);
        if fits {
            self.map.insert(pos, value);
        }
        fits
    }

    /// The value at `pos` to change into one that holds `bytes`, a new one when there is none.
    pub fn slot(&mut self, pos: Pos, bytes: usize) -> Option<&mut V>
    where
        V: Default,
    {
        self.admit(pos, bytes)
            .then(|| self.map.entry(pos).or_default())
    }

    pub fn remove(&mut self, pos: &Pos) -> Option<V> {
        self.bytes -= self.sizes.remove(pos).unwrap_or(0);
        self.map.remove(pos)
    }

    /// Drops what is in `columns`.
    pub fn forget_columns(&mut self, columns: &super::nearby::Columns) {
        let gone = super::nearby::within(columns, self.map.keys());
        for pos in gone {
            self.remove(&pos);
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn get_mut(&mut self, pos: &Pos) -> Option<&mut V> {
        self.map.get_mut(pos)
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.map.values_mut()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&Pos, &mut V)> {
        self.map.iter_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_places_stop_at_the_most_and_known_ones_stay() {
        let mut k = Kept::default();
        for x in 0..MAX_PLACES as i32 {
            assert!(k.insert([x, 0, 0], x, 0));
        }
        assert!(!k.insert([-1, 0, 0], -1, 0));
        assert!(k.slot([-1, 0, 0], 0).is_none());
        assert!(k.insert([7, 0, 0], 70, 0));
        assert_eq!((k.len(), k.get(&[7, 0, 0])), (MAX_PLACES, Some(&70)));
        k.remove(&[7, 0, 0]);
        assert!(k.insert([-1, 0, 0], -1, 0));
    }

    #[test]
    fn bytes_are_counted_once_for_a_place_and_given_back() {
        let mut k = Kept::default();
        let half = MAX_BYTES / 2;
        for _ in 0..4 {
            assert!(k.insert([0; 3], 'a', half));
        }
        assert!(k.insert([1; 3], 'b', half));
        assert!(!k.insert([2; 3], 'c', 1));
        assert!(!k.insert([1; 3], 'd', usize::MAX));
        assert_eq!(k.get(&[1; 3]), Some(&'b'));
        k.remove(&[0; 3]);
        assert!(k.insert([2; 3], 'c', half));
        k.clear();
        assert!(k.is_empty() && k.insert([3; 3], 'e', MAX_BYTES));
    }
}
