//! Level.blockEntityTickers registration order, with indexed views of the chutes and the pipes.
//! Hash lookups and doubly linked slots make registration/removal O(1) on average;
//! column unload visits only that column. Walks borrow no world and copy no entries.
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

type Pos = [i32; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum View {
    All,
    /// Chutes and smart chutes (`ChuteBlockEntity.tick`).
    Chute,
    /// Blocks with a `FluidTransportBehaviour`.
    Pipe,
}

#[derive(Clone, Copy, Default)]
struct Links {
    previous: Option<usize>,
    next: Option<usize>,
}

/// What is known of an entity with nothing to do of its own at its turn, so that the walk need
/// not look it up again ([`crate::world::BlockEntityTicks`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Idle {
    /// Its node in [`crate::kinetics::Kinetics`].
    pub(crate) node: u32,
    /// For a belt's segment, [`Segments::changes`] when it was one its belt carries along.
    pub(crate) belts: Option<u64>,
}

struct Slot {
    pos: Pos,
    idle: Option<Idle>,
    sequence: u64,
    live: bool,
    view: Option<View>,
    links: [Links; 3],
}

#[derive(Default)]
struct List {
    first: Option<usize>,
    last: Option<usize>,
}

#[derive(Default)]
pub(crate) struct BlockEntityOrder {
    positions: HashMap<Pos, usize>,
    columns: HashMap<(i32, i32), HashSet<Pos>>,
    slots: Vec<Slot>,
    free: Vec<usize>,
    lists: [List; 3],
    sequence: u64,
    /// Slots removed during a walk retain their forward links until all walks end.
    /// This lease prevents reuse while a paused walk could still reference them.
    walks: Rc<()>,
}

impl BlockEntityOrder {
    pub(crate) fn register(&mut self, pos: Pos, view: Option<View>) -> u64 {
        if let Some(&index) = self.positions.get(&pos) {
            if self.slots[index].view == view {
                self.slots[index].idle = None;
                return self.slots[index].sequence;
            }
            // Another block's entity.
            self.remove(pos);
        }
        self.sequence = self
            .sequence
            .checked_add(1)
            .expect("entity order exhausted");
        let slot = Slot {
            pos,
            idle: None,
            sequence: self.sequence,
            live: true,
            view,
            links: [Links::default(); 3],
        };
        let index = if Rc::strong_count(&self.walks) == 1 {
            self.free.pop()
        } else {
            None
        };
        let index = match index {
            Some(index) => {
                self.slots[index] = slot;
                index
            }
            None => {
                self.slots.push(slot);
                self.slots.len() - 1
            }
        };
        for view in [Some(View::All), view].into_iter().flatten() {
            let v = view as usize;
            let last = self.lists[v].last;
            self.slots[index].links[v].previous = last;
            if let Some(last) = last {
                self.slots[last].links[v].next = Some(index);
            } else {
                self.lists[v].first = Some(index);
            }
            self.lists[v].last = Some(index);
        }
        self.positions.insert(pos, index);
        self.columns
            .entry((pos[0] >> 4, pos[2] >> 4))
            .or_default()
            .insert(pos);
        self.sequence
    }

    pub(crate) fn registration_order(&self, pos: Pos) -> Option<u64> {
        self.positions
            .get(&pos)
            .map(|&index| self.slots[index].sequence)
    }

    /// What the walk noted of the entity it is at.
    pub(crate) fn idle(&self, walk: &Walk) -> Option<Idle> {
        self.slots[walk.at].idle
    }

    pub(crate) fn note_idle(&mut self, walk: &Walk, idle: Option<Idle>) {
        self.slots[walk.at].idle = idle;
    }

    #[cfg(test)]
    pub(crate) fn forget_idle(&mut self) {
        self.slots.iter_mut().for_each(|slot| slot.idle = None);
    }

    #[cfg(test)]
    pub(crate) fn idle_count(&self) -> usize {
        (self.slots.iter())
            .filter(|slot| slot.live && slot.idle.is_some())
            .count()
    }

    pub(crate) fn remove(&mut self, pos: Pos) {
        let Some(index) = self.positions.remove(&pos) else {
            return;
        };
        for view in [Some(View::All), self.slots[index].view]
            .into_iter()
            .flatten()
        {
            let v = view as usize;
            let Links { previous, next } = self.slots[index].links[v];
            if let Some(previous) = previous {
                self.slots[previous].links[v].next = next;
            } else {
                self.lists[v].first = next;
            }
            if let Some(next) = next {
                self.slots[next].links[v].previous = previous;
            } else {
                self.lists[v].last = previous;
            }
        }
        self.slots[index].live = false;
        self.free.push(index);
        let column = (pos[0] >> 4, pos[2] >> 4);
        if let Some(positions) = self.columns.get_mut(&column) {
            positions.remove(&pos);
            if positions.is_empty() {
                self.columns.remove(&column);
            }
        }
    }

    pub(crate) fn unload(&mut self, cx: i32, cz: i32) {
        if let Some(positions) = self.columns.remove(&(cx, cz)) {
            for pos in positions {
                self.remove(pos);
            }
        }
    }

    /// Walk the registration prefix ending at an existing entity, without collecting it.
    pub(crate) fn walk_through(&self, view: View, pos: Pos) -> Walk {
        let mut walk = self.walk(view);
        walk.end = self.registration_order(pos).unwrap_or(0);
        walk
    }

    pub(crate) fn walk(&self, view: View) -> Walk {
        Walk {
            at: 0,
            next: self.lists[view as usize].first,
            end: self.sequence,
            view,
            lease: Some(self.walks.clone()),
        }
    }
}

/// A resumable walk excludes later registrations and skips entities removed before their turn.
/// Removed slots keep their successor, so deleting the next entity cannot truncate the walk.
pub(crate) struct Walk {
    /// The slot of the entity it gave last.
    at: usize,
    next: Option<usize>,
    end: u64,
    view: View,
    lease: Option<Rc<()>>,
}

impl Walk {
    pub(crate) fn next(&mut self, order: &BlockEntityOrder) -> Option<Pos> {
        while let Some(index) = self.next {
            let slot = &order.slots[index];
            if slot.sequence > self.end {
                self.next = None;
                self.lease = None;
                return None;
            }
            self.next = slot.links[self.view as usize].next;
            if slot.live {
                self.at = index;
                return Some(slot.pos);
            }
        }
        self.lease = None;
        None
    }
}

/// Belt segments by position, and how often one came, went or changed.
pub struct Segments<V> {
    map: HashMap<Pos, V>,
    changes: u64,
}

impl<V> Default for Segments<V> {
    fn default() -> Self {
        Segments {
            map: HashMap::new(),
            changes: 0,
        }
    }
}

impl<V> std::ops::Deref for Segments<V> {
    type Target = HashMap<Pos, V>;
    fn deref(&self) -> &HashMap<Pos, V> {
        &self.map
    }
}

impl<V: PartialEq> Segments<V> {
    pub(crate) fn changes(&self) -> u64 {
        self.changes
    }

    pub fn insert(&mut self, pos: Pos, value: V) {
        if self.map.get(&pos) != Some(&value) {
            self.map.insert(pos, value);
            self.changes += 1;
        }
    }

    pub fn remove(&mut self, pos: &Pos) -> Option<V> {
        let gone = self.map.remove(pos);
        self.changes += u64::from(gone.is_some());
        gone
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&Pos, &V) -> bool) {
        let before = self.map.len();
        self.map.retain(|pos, value| keep(pos, value));
        self.changes += u64::from(self.map.len() != before);
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.changes += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn positions(order: &BlockEntityOrder, view: View) -> Vec<Pos> {
        let mut walk = order.walk(view);
        std::iter::from_fn(|| walk.next(order)).collect()
    }

    #[test]
    fn prefix_walk_keeps_its_boundary_when_the_target_is_replaced() {
        let mut order = BlockEntityOrder::default();
        let (a, b, c) = ([0, 0, 0], [1, 0, 0], [2, 0, 0]);
        for pos in [a, b, c] {
            order.register(pos, None);
        }
        let mut prefix = order.walk_through(View::All, b);
        assert_eq!(prefix.next(&order), Some(a));
        order.remove(b);
        order.register(b, None);
        assert_eq!(prefix.next(&order), None);
        let mut prefix = order.walk_through(View::All, b);
        assert_eq!(prefix.next(&order), Some(a));
        assert_eq!(prefix.next(&order), Some(c));
        assert_eq!(prefix.next(&order), Some(b));
        assert_eq!(prefix.next(&order), None);
    }

    #[test]
    fn state_change_keeps_slot_and_replacement_registers_at_end() {
        let mut order = BlockEntityOrder::default();
        let (a, b, c) = ([0, 0, 0], [1, 0, 0], [2, 0, 0]);
        let sequence = order.register(a, Some(View::Chute));
        order.register(b, None);
        order.register(c, Some(View::Chute));
        assert_eq!(order.register(a, Some(View::Chute)), sequence);
        assert_eq!(positions(&order, View::All), [a, b, c]);
        order.remove(a);
        assert!(order.register(a, Some(View::Chute)) > sequence);
        assert_eq!(positions(&order, View::All), [b, c, a]);
        assert_eq!(positions(&order, View::Chute), [c, a]);
        order.register(c, Some(View::Pipe));
        assert_eq!(positions(&order, View::All), [b, a, c]);
        assert_eq!(positions(&order, View::Chute), [a]);
        assert_eq!(positions(&order, View::Pipe), [c]);
    }

    #[test]
    fn paused_walk_survives_removal_replacement_and_unload() {
        let mut order = BlockEntityOrder::default();
        let (a, b, c, d) = ([0, 0, 0], [1, 0, 0], [16, 0, 0], [-1, 0, -1]);
        for p in [a, b, c, d] {
            order.register(p, Some(View::Chute));
        }
        let mut walk = order.walk(View::Chute);
        assert_eq!(walk.next(&order), Some(a));
        order.unload(0, 0);
        order.register(b, Some(View::Chute));
        assert_eq!(walk.next(&order), Some(c));
        order.remove(c);
        assert_eq!(walk.next(&order), Some(d));
        assert_eq!(walk.next(&order), None);
        drop(walk);
        let slots = order.slots.len();
        order.register(a, Some(View::Chute));
        assert_eq!(order.slots.len(), slots, "reuse slots after walks end");
        assert!(order.registration_order(a).unwrap() > order.registration_order(b).unwrap());
        order.unload(-1, -1);
        assert_eq!(positions(&order, View::All), [b, a]);
    }
}
