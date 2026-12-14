//! What a player holding the wrench sees a chassis hold on to (`ChassisRangeDisplay`): the
//! blocks in range of the chassis looked at, or, with Ctrl held, of its whole group.

use crate::outline::{Cluster, Outliner, cluster};

type Pos = [i32; 3];

/// `DISPLAY_TIME`: how long an outline stays once its chassis is no longer looked at.
pub const DISPLAY_TIME: u32 = 200;
/// What is left of it once the wrench is put away.
const PUT_AWAY: u32 = 20;

/// The chassis a client sees.
pub trait World {
    /// A chassis stands at `pos`, in a loaded chunk.
    fn present(&self, pos: Pos) -> bool;
    /// `collectChassisGroup`.
    fn group(&self, pos: Pos) -> Vec<Pos>;
    /// `getIncludedBlockPositions(null, true)`.
    fn included(&self, pos: Pos) -> Vec<Pos>;
}

/// The keys a player holds and the chassis under the crosshair.
#[derive(Clone, Copy, Debug, Default)]
pub struct Look {
    pub wrench: bool,
    pub ctrl: bool,
    pub chassis: Option<Pos>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Single(Pos),
    /// A `GroupEntry`, by its number.
    Group(u64),
}

#[derive(Clone, Debug)]
struct Entry {
    key: Key,
    be: Pos,
    /// A group's `includedBEs`.
    members: Vec<Pos>,
    timer: u32,
}

/// `entries` and `groupEntries`: showing either kind ends every entry there was, so there is one
/// at most.
#[derive(Clone, Debug, Default)]
pub struct Display {
    shown: Option<Entry>,
    groups: u64,
    outliner: Outliner<Key, Cluster>,
}

impl Display {
    /// `ChassisRangeDisplay.tick`, then the outliner's.
    pub fn tick(&mut self, world: &impl World, look: Look) {
        self.entry_tick(world, look.wrench);
        if look.wrench
            && let Some(pos) = look.chassis
        {
            self.look_at(world, pos, look.ctrl);
        }
        self.outliner.tick();
    }

    /// `tickEntry`.
    fn entry_tick(&mut self, world: &impl World, wrench: bool) {
        let Some(e) = &mut self.shown else { return };
        self.outliner.keep(&e.key);
        let over = if !world.present(e.be) {
            true
        } else if !wrench && e.timer > PUT_AWAY {
            e.timer = PUT_AWAY;
            false
        } else {
            e.timer -= 1;
            e.timer == 0
        };
        if over {
            self.shown = None;
        }
    }

    fn look_at(&mut self, world: &impl World, pos: Pos, ctrl: bool) {
        match &mut self.shown {
            Some(e) if ctrl && e.members.contains(&pos) => e.timer = DISPLAY_TIME,
            Some(e) if !ctrl && e.key == Key::Single(pos) => e.timer = DISPLAY_TIME,
            _ => self.display(world, pos, ctrl),
        }
    }

    /// `ChassisRangeDisplay.display`: the chassis at `pos` is outlined anew, with its group for
    /// `ctrl`.
    pub fn display(&mut self, world: &impl World, pos: Pos, ctrl: bool) {
        let members = if ctrl { world.group(pos) } else { Vec::new() };
        if let Some(old) = self.shown.take() {
            // A single chassis' outline fades unless the group takes it over, and a group's goes
            // for another group or for one of its own chassis.
            let replaced = match old.key {
                Key::Single(p) => members.contains(&p),
                Key::Group(_) => ctrl || old.members.contains(&pos),
            };
            if replaced {
                self.outliner.remove(&old.key);
            }
        }
        let (key, cells) = if ctrl {
            self.groups += 1;
            let cells = members.iter().flat_map(|p| world.included(*p)).collect();
            (Key::Group(self.groups), cells)
        } else {
            (Key::Single(pos), world.included(pos))
        };
        self.outliner.show(key, cluster(cells), 1);
        self.shown = Some(Entry {
            key,
            be: pos,
            members,
            timer: DISPLAY_TIME,
        });
    }

    /// The outlines `partial` into the tick, each with its alpha.
    pub fn drawn(&self, partial: f32) -> impl Iterator<Item = (&Cluster, f32)> {
        self.outliner.drawn(partial)
    }

    pub fn is_empty(&self) -> bool {
        self.outliner.is_empty()
    }
}

/// `ChassisBlockEntity.currentlySelectedRange`: the ranges picked on an open board and not set
/// yet, shown in place of the chassis' own.
#[derive(Clone, Debug, Default)]
pub struct Selected {
    picked: std::collections::HashMap<Pos, Picked>,
}

#[derive(Clone, Copy, Debug)]
struct Picked {
    range: i32,
    /// The chassis' own range as it was picked.
    over: i32,
    left: u32,
}

/// Ticks a pick let go of is still shown while the server's answer is on its way.
const ANSWER: u32 = 20;

impl Selected {
    /// `newSettingHovered`.
    pub fn pick(&mut self, pos: Pos, own: i32, range: i32) {
        let picked = Picked {
            range,
            over: own,
            left: ANSWER,
        };
        self.picked.insert(pos, picked);
    }

    /// The range shown for the chassis at `pos`, whose own is `own`: its own as soon as that
    /// changes (`read`).
    pub fn shown(&self, pos: Pos, own: i32) -> i32 {
        match self.picked.get(&pos) {
            Some(p) if p.over == own => p.range,
            _ => own,
        }
    }

    /// A tick with the board `open` or not.
    pub fn tick(&mut self, open: bool) {
        self.picked.retain(|_, p| {
            p.left = if open { ANSWER } else { p.left - 1 };
            p.left > 0
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Chassis in a row along x, each holding the two blocks above it.
    struct Row(HashSet<Pos>);

    impl World for Row {
        fn present(&self, pos: Pos) -> bool {
            self.0.contains(&pos)
        }
        fn group(&self, _: Pos) -> Vec<Pos> {
            let mut all: Vec<Pos> = self.0.iter().copied().collect();
            all.sort_unstable();
            all
        }
        fn included(&self, [x, y, z]: Pos) -> Vec<Pos> {
            vec![[x, y + 1, z], [x, y + 2, z]]
        }
    }

    const A: Pos = [0, 0, 0];
    const B: Pos = [1, 0, 0];

    fn row() -> Row {
        Row(HashSet::from([A, B]))
    }

    fn look(chassis: Option<Pos>, ctrl: bool) -> Look {
        Look {
            wrench: true,
            ctrl,
            chassis,
        }
    }

    /// The faces of each outline drawn, whole ones first.
    fn faces(d: &Display) -> Vec<(usize, bool)> {
        let mut v: Vec<_> = d
            .drawn(1.0)
            .map(|(c, a)| (c.faces.len(), a == 1.0))
            .collect();
        v.sort_by_key(|(n, whole)| (!whole, *n));
        v
    }

    #[test]
    fn the_wrench_outlines_what_the_chassis_looked_at_holds() {
        let (world, mut d) = (row(), Display::default());
        d.tick(
            &world,
            Look {
                wrench: false,
                ..look(Some(A), false)
            },
        );
        assert!(d.is_empty());
        d.tick(&world, look(Some(A), false));
        assert_eq!(faces(&d), [(10, true)]);
        // Looked away: ten seconds, then the fade.
        for _ in 0..200 {
            d.tick(&world, look(None, false));
            assert_eq!(faces(&d), [(10, true)]);
        }
        d.tick(&world, look(None, false));
        assert_eq!(faces(&d), [(10, false)]);
        for _ in 0..8 {
            d.tick(&world, look(None, false));
        }
        assert!(d.is_empty());
    }

    #[test]
    fn looking_on_keeps_the_outline() {
        let (world, mut d) = (row(), Display::default());
        for _ in 0..600 {
            d.tick(&world, look(Some(A), false));
        }
        assert_eq!(faces(&d), [(10, true)]);
    }

    #[test]
    fn a_wrench_put_away_leaves_a_second() {
        let (world, mut d) = (row(), Display::default());
        d.tick(&world, look(Some(A), false));
        for _ in 0..=20 {
            d.tick(&world, Look::default());
            assert_eq!(faces(&d), [(10, true)]);
        }
        d.tick(&world, Look::default());
        assert_eq!(faces(&d), [(10, false)]);
    }

    #[test]
    fn ctrl_outlines_the_group_as_one() {
        let (world, mut d) = (row(), Display::default());
        d.tick(&world, look(Some(A), false));
        d.tick(&world, look(Some(A), true));
        // Two columns of two joined: 2x2 blocks in a plane, the single one gone at once.
        assert_eq!(faces(&d), [(16, true)]);
        // Another chassis of the group keeps the same outline.
        d.tick(&world, look(Some(B), true));
        assert_eq!(faces(&d), [(16, true)]);
        // Without Ctrl the chassis alone again.
        d.tick(&world, look(Some(B), false));
        assert_eq!(faces(&d), [(10, true)]);
    }

    #[test]
    fn another_chassis_takes_over_and_the_first_fades() {
        let (world, mut d) = (row(), Display::default());
        d.tick(&world, look(Some(A), false));
        d.tick(&world, look(Some(B), false));
        d.tick(&world, look(Some(B), false));
        assert_eq!(faces(&d), [(10, true), (10, false)]);
    }

    #[test]
    fn a_chassis_gone_takes_its_outline() {
        let (mut world, mut d) = (row(), Display::default());
        d.tick(&world, look(Some(A), false));
        world.0.remove(&A);
        d.tick(&world, look(None, false));
        d.tick(&world, look(None, false));
        assert_eq!(faces(&d), [(10, false)]);
    }

    #[test]
    fn a_pick_is_shown_until_the_range_changes() {
        let mut s = Selected::default();
        assert_eq!(s.shown(A, 8), 8);
        s.pick(A, 8, 3);
        for _ in 0..100 {
            s.tick(true);
        }
        assert_eq!((s.shown(A, 8), s.shown(B, 8)), (3, 8));
        // The server's answer, whatever it is, wins.
        assert_eq!(s.shown(A, 5), 5);
        // Let go of and never answered.
        for _ in 0..19 {
            s.tick(false);
            assert_eq!(s.shown(A, 8), 3);
        }
        s.tick(false);
        assert_eq!(s.shown(A, 8), 8);
    }
}
