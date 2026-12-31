//! Which structure a block of the world may have gone into: a structure's offsets count from where
//! it started, which each kind keeps its own way.

use crate::kinetics::Dir;
use crate::pos::saturating_add as add;
use crate::world::Dimension;

type Pos = [i32; 3];

impl Dimension {
    /// Where offset 0 of the structure `key` was as it started.
    fn started_at(&self, key: Pos) -> Option<Pos> {
        if self.windmills.contains_key(&key) || self.lifts.clocks.contains_key(&key) {
            return Some(key);
        }
        if let Some(m) = self.pistons.get(&key) {
            let along = m.facing.map_or([0; 3], Dir::offset);
            return Some(add(m.anchor, along.map(|v| v * m.initial)));
        }
        let pulley = self.lifts.pulleys.get(&key).map(|p| p.anchor);
        let elevator = || self.lifts.elevators.get(&key).map(|e| e.anchor);
        let gantry = || self.gantries.iter().find(|g| g.key() == key);
        let cabin = || {
            let on = self.cabins.iter().find(|c| c.key == key)?.on;
            let parent = Some(on.parent).filter(|p| !crate::cabin::is_key(*p))?;
            Some(add(self.started_at(parent)?, on.front))
        };
        pulley
            .or_else(elevator)
            .or_else(|| gantry().map(|g| g.start))
            .or_else(cabin)
    }

    /// The level's structures, each with the offset the block that stood at `pos` as it started has or
    /// would have in it. A cart's structures aren't among them.
    pub fn offsets_of(&self, pos: Pos) -> Vec<(Pos, Pos)> {
        let lifts = &self.lifts;
        let keys = (self.windmills.keys().copied())
            .chain(self.pistons.keys().copied())
            .chain(lifts.clocks.keys().copied())
            .chain(lifts.pulleys.keys().copied())
            .chain(lifts.elevators.keys().copied())
            .chain(self.gantries.iter().map(|g| g.key()))
            .chain(self.cabins.iter().map(|c| c.key));
        keys.filter_map(|key| {
            let from = self.started_at(key)?;
            Some((key, [0, 1, 2].map(|i| pos[i].wrapping_sub(from[i]))))
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cabin::{Cabin, Mount};
    use crate::pulley::Pulley;
    use crate::world::Moving;

    #[test]
    fn a_block_s_offset_counts_from_where_each_structure_started() {
        let mut d = Dimension::default();
        let piston = Moving {
            anchor: [1, 64, 0],
            blocks: Vec::new(),
            offset: 7.5,
            range: 9,
            carried: Default::default(),
            initial: 2,
            facing: Some(Dir::East),
            waiting: false,
            limit: None,
        };
        d.pistons.insert([0, 64, 0], piston);
        let mut pulley = Pulley::new([0, 70, 9], 3, 20, Vec::new());
        pulley.offset = 11.0;
        d.lifts.pulleys.insert([0, 74, 9], pulley);
        let on = Mount {
            parent: [0, 64, 0],
            hand: 0,
            front: [2, 0, 1],
            facing: Dir::South,
        };
        let key = crate::cabin::fresh_key(on, 5, |_| false);
        d.cabins.push(Cabin {
            key,
            on,
            blocks: Vec::new(),
            carried: Default::default(),
        });
        let mut found = d.offsets_of([5, 65, 1]);
        found.sort();
        assert_eq!(
            found,
            [
                (key, [0, 1, 0]),
                ([0, 64, 0], [2, 1, 1]),
                ([0, 74, 9], [5, -5, -8]),
            ]
        );
    }
}
