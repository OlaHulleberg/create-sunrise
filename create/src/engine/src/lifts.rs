//! One dimension's clockwork bearings, rope pulleys and elevators: the running ones, what waits
//! for the next tick (`assembleNextTick`), the elevator columns and their contacts, structures
//! loaded until their block is back. Nothing
//! here runs per tick for a block with nothing to do.

use crate::Block;
use crate::clock::Clock;
use crate::elevator::{Column, ColumnKey, Elevator};
use crate::parts::StateInfo;
use crate::pulley::Pulley;
use std::collections::{HashMap, HashSet};

/// A running clockwork bearing: its hands' angles and structures, and the speed it turns at.
#[derive(Clone, Debug, PartialEq)]
pub struct RunningClock {
    pub clock: Clock,
    pub facing: crate::kinetics::Dir,
    pub rpm: f32,
    pub hour: crate::clock::Blocks,
    pub minute: Option<(i32, crate::clock::Blocks)>,
}

/// A structure one of these blocks holds out of the world.
#[derive(Clone, Debug, PartialEq)]
pub enum Held {
    Clock(RunningClock),
    Pulley(Pulley),
    Elevator(Elevator),
}

impl Held {
    /// Where its blocks go back to (absolute positions and states): a clock's at angle 0
    /// (`disassemble` turns the hands back first), a pulley's and an elevator's at the nearest
    /// whole block.
    pub fn put_back(&self, pos: [i32; 3]) -> Vec<([i32; 3], u32)> {
        let at = |base: [i32; 3], blocks: &[([i32; 3], u32)]| -> Vec<([i32; 3], u32)> {
            blocks
                .iter()
                .map(|(o, s)| ([base[0] + o[0], base[1] + o[1], base[2] + o[2]], *s))
                .collect()
        };
        match self {
            Held::Clock(c) => {
                let mut v = at(pos, &c.hour);
                if let Some((_, m)) = &c.minute {
                    v.extend(at(pos, m));
                }
                v
            }
            Held::Pulley(p) => at(
                p.placed_at(crate::pulley::grid_offset(p.offset, p.range)),
                &p.blocks,
            ),
            Held::Elevator(e) => at(e.placed_at(), &e.blocks),
        }
    }
}

/// `DoorControl`: which side's doors a contraption opens at a floor or station.
pub const DOOR_CONTROLS: [&str; 6] = ["all", "north", "east", "south", "west", "none"];

/// `DoorControl.matches` (with `shouldOpenAt`'s `ALL` and `NONE`): whether door control `mode`
/// (an index of [`DOOR_CONTROLS`]) opens a door facing out `d`.
pub fn door_control_matches(mode: u8, d: crate::kinetics::Dir) -> bool {
    use crate::kinetics::Dir;
    match mode {
        0 => true,
        1 => d == Dir::North,
        2 => d == Dir::East,
        3 => d == Dir::South,
        4 => d == Dir::West,
        _ => false,
    }
}

/// `ElevatorContactBlockEntity`: its floor's names (`shortName`, `longName`), its doors'
/// setting (`DoorControlBehaviour.mode`, an index of [`DOOR_CONTROLS`]) and the floor it was
/// last told the elevator is at (`lastReportedCurrentFloor`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContactNames {
    pub short: String,
    pub long: String,
    pub door: u8,
    pub floor: String,
}

/// `ElevatorColumn.initNames` over a column's contacts (bottom up, each its short name): blank
/// and numbered floors are numbered on from the floor below, from the next numbered floor up
/// less one, or from 0; a numbered floor not above the one below it loses its name; a floor
/// named otherwise keeps it. The new short names, by index.
pub fn init_names(names: &[String]) -> Vec<(usize, String)> {
    let number = |s: &str| s.parse::<i32>().ok();
    let mut names: Vec<String> = names.to_vec();
    let mut out = Vec::new();
    let mut prev: Option<i32> = None;
    for i in 0..names.len() {
        let mut current = None;
        if !names[i].trim().is_empty() {
            match number(&names[i]) {
                Some(v) => current = Some(v),
                None => continue,
            }
        }
        if let Some(p) = prev {
            current = Some(p + 1);
        }
        let mut next = None;
        for (peek, name) in names.iter_mut().enumerate().skip(i + 1) {
            let Some(v) = number(name) else {
                continue;
            };
            if current.is_some_and(|c| c >= v) {
                name.clear();
                out.push((peek, String::new()));
                break;
            }
            next = Some(v);
            break;
        }
        let level = current.unwrap_or_else(|| next.map_or(0, |n| n - 1));
        names[i] = level.to_string();
        out.push((i, names[i].clone()));
        prev = Some(level);
    }
    // The last name given each index wins.
    let mut last: Vec<(usize, String)> = Vec::new();
    for (i, n) in out {
        last.retain(|(j, _)| *j != i);
        last.push((i, n));
    }
    last
}

#[derive(Default)]
pub struct Lifts {
    pub clocks: HashMap<[i32; 3], RunningClock>,
    /// Bearings and pulleys to look at next tick (`assembleNextTick`).
    pub clock_checks: Vec<[i32; 3]>,
    pub pulleys: HashMap<[i32; 3], Pulley>,
    pub pulley_checks: Vec<[i32; 3]>,
    pub elevators: HashMap<[i32; 3], Elevator>,
    /// Elevators on the move (the others wait for a call), and right-clicked elevator pulleys.
    pub travelling: HashSet<[i32; 3]>,
    pub elevator_clicks: Vec<[i32; 3]>,
    pub columns: HashMap<ColumnKey, Column>,
    /// Contacts whose neighbours changed (`neighborChanged`, `updateShape`), their activations
    /// due (`scheduleActivation`: game time), and those an elevator lit (`activateBlock`).
    pub contact_checks: Vec<[i32; 3]>,
    pub contact_ticks: Vec<([i32; 3], i64)>,
    pub contact_lit: HashSet<[i32; 3]>,
    /// Contacts lit by an elevator that stopped at them: they stay lit until their next
    /// activation (Create re-checks a contact only when the block it faces changes); redstone
    /// contacts a moving contact powers, until it leaves them.
    pub contact_held: HashSet<[i32; 3]>,
    /// Blocks clients must see again.
    pub changes: Vec<[i32; 3]>,
    saved: HashMap<[i32; 3], Held>,
    /// Elevator contacts' names and settings; the columns whose names are to be made up
    /// (`deferNameGenerator`); contacts whose floor changed or whose names changed (for display
    /// links and saving).
    pub contacts: HashMap<[i32; 3], ContactNames>,
    pub names_due: Vec<ColumnKey>,
    pub contacts_changed: Vec<[i32; 3]>,
}

impl Lifts {
    /// A block placed, loaded or changed (`place`): a saved structure is back with its block; a
    /// contact joins its column and looks at its neighbours.
    pub fn placed(&mut self, pos: [i32; 3], block: Block, info: &StateInfo) {
        match block {
            Block::ClockworkBearing => {
                if !self.clocks.contains_key(&pos)
                    && let Some(Held::Clock(c)) = self.saved.remove(&pos)
                {
                    self.clocks.insert(pos, c);
                    self.changes.push(pos);
                }
            }
            Block::RopePulley => {
                if !self.pulleys.contains_key(&pos)
                    && let Some(Held::Pulley(p)) = self.saved.remove(&pos)
                {
                    self.pulleys.insert(pos, p);
                    self.changes.push(pos);
                }
            }
            Block::ElevatorPulley => {
                if self.elevators.contains_key(&pos) || self.pulleys.contains_key(&pos) {
                    return;
                }
                match self.saved.remove(&pos) {
                    Some(Held::Elevator(e)) => {
                        let c = self.columns.entry(e.column).or_default();
                        c.active = true;
                        self.travelling.insert(pos);
                        self.elevators.insert(pos, e);
                        self.changes.push(pos);
                    }
                    Some(Held::Pulley(p)) if p.mirrors.is_some() => {
                        self.pulleys.insert(pos, p);
                        self.changes.push(pos);
                    }
                    _ => {}
                }
            }
            Block::ElevatorContact => {
                if let Some(f) = info.facing {
                    // `ElevatorContactBlockEntity.initialize`: a blank name is made up next
                    // tick.
                    let key = crate::elevator::column_of(pos, f);
                    self.columns.entry(key).or_default().add(pos[1]);
                    let blank = self
                        .contacts
                        .get(&pos)
                        .is_none_or(|c| c.short.trim().is_empty());
                    if blank && !self.names_due.contains(&key) {
                        self.names_due.push(key);
                    }
                }
                self.contact_checks.push(pos);
            }
            Block::RedstoneContact => self.contact_checks.push(pos),
            _ => {}
        }
    }

    /// A block changed from `old` to `new` (another block, or gone): what it held out of the
    /// world, to go back (`remove` → `disassemble`); a contact leaves its column.
    pub fn changed(
        &mut self,
        pos: [i32; 3],
        old: Option<(Block, &StateInfo)>,
        new: Option<(Block, &StateInfo)>,
    ) -> Option<Held> {
        let (was, info) = old?;
        if new.map(|(b, _)| b) == Some(was) {
            if was == Block::ElevatorContact {
                let facing = new.and_then(|(_, i)| i.facing);
                if facing != info.facing
                    && let Some(f) = info.facing
                {
                    self.leave_column(pos, f);
                }
            }
            return None;
        }
        let held = match was {
            Block::ClockworkBearing => self.clocks.remove(&pos).map(Held::Clock),
            Block::RopePulley => self.pulleys.remove(&pos).map(Held::Pulley),
            Block::ElevatorPulley => {
                self.travelling.remove(&pos);
                let mirror = self.pulleys.remove(&pos).map(Held::Pulley);
                let elevator = self.elevators.remove(&pos).map(|e| {
                    self.set_active(e.column, false);
                    Held::Elevator(e)
                });
                elevator.or(mirror)
            }
            Block::ElevatorContact => {
                if let Some(f) = info.facing {
                    self.leave_column(pos, f);
                }
                // Its block entity goes with it.
                self.take_contact(pos);
                None
            }
            _ => None,
        };
        // Its column may have come in and its block not been told of yet.
        let anchor = matches!(
            was,
            Block::ClockworkBearing | Block::RopePulley | Block::ElevatorPulley
        );
        let waited = anchor.then(|| self.saved.remove(&pos)).flatten();
        let held = held.or(waited);
        if held.is_some() {
            self.changes.push(pos);
        }
        held
    }

    /// `mirrorParent` of the rope or elevator pulley at `pos`.
    pub fn mirrored(&self, pos: [i32; 3]) -> Option<[i32; 3]> {
        self.pulleys.get(&pos)?.mirrors
    }

    /// `mirrorChildren` of the pulley at `pos`.
    pub fn mirrors_of(&self, pos: [i32; 3]) -> Vec<[i32; 3]> {
        let children = self.pulleys.iter();
        let mut children: Vec<_> = children
            .filter(|(_, p)| p.mirrors == Some(pos))
            .map(|(p, _)| *p)
            .collect();
        children.sort_unstable();
        children
    }

    /// How far out the rope of the pulley at `pos` is as its structure moves.
    pub fn hangs_at(&self, pos: [i32; 3]) -> Option<f32> {
        let pulley = self.pulleys.get(&pos).map(|p| p.offset);
        pulley.or_else(|| self.elevators.get(&pos).map(|e| e.offset))
    }

    /// Whether what the pulley at `pos` moves waits for its block to be told of.
    pub fn awaits(&self, pos: [i32; 3]) -> bool {
        self.saved.contains_key(&pos)
    }

    /// What the contact at `pos` holds, taken away.
    pub fn take_contact(&mut self, pos: [i32; 3]) -> Option<ContactNames> {
        let names = self.contacts.remove(&pos)?;
        self.contacts_changed.push(pos);
        Some(names)
    }

    fn leave_column(&mut self, pos: [i32; 3], facing: crate::kinetics::Dir) {
        let key = crate::elevator::column_of(pos, facing);
        if let Some(c) = self.columns.get_mut(&key) {
            c.remove(pos[1]);
            if c.is_empty() {
                self.columns.remove(&key);
            }
        }
    }

    /// `ElevatorColumn.initNames` for a column (`deferNameGenerator`): its contacts' short names
    /// made up; the contacts whose names changed.
    pub fn init_column_names(&mut self, key: ColumnKey) -> Vec<[i32; 3]> {
        let Some(c) = self.columns.get(&key) else {
            return Vec::new();
        };
        let at: Vec<[i32; 3]> = c.contacts.iter().map(|y| [key.x, *y, key.z]).collect();
        let names: Vec<String> = at
            .iter()
            .map(|p| {
                self.contacts
                    .get(p)
                    .map(|c| c.short.clone())
                    .unwrap_or_default()
            })
            .collect();
        let mut changed = Vec::new();
        for (i, name) in init_names(&names) {
            let c = self.contacts.entry(at[i]).or_default();
            if c.short != name {
                c.short = name;
                changed.push(at[i]);
            }
        }
        self.contacts_changed.extend_from_slice(&changed);
        changed
    }

    /// `ElevatorColumn.floorReached`: every contact of the column shows the floor `name`
    /// (`updateDisplayedFloor`); those whose floor changed.
    pub fn floor_reached(&mut self, key: ColumnKey, name: &str) -> Vec<[i32; 3]> {
        let Some(c) = self.columns.get(&key) else {
            return Vec::new();
        };
        let mut changed = Vec::new();
        for y in &c.contacts {
            let p = [key.x, *y, key.z];
            let n = self.contacts.entry(p).or_default();
            if n.floor != name {
                n.floor = name.to_owned();
                changed.push(p);
            }
        }
        self.contacts_changed.extend_from_slice(&changed);
        changed
    }

    /// `ElevatorColumn.setActive`.
    pub fn set_active(&mut self, key: ColumnKey, active: bool) {
        let c = self.columns.entry(key).or_default();
        c.active = active;
        if c.is_empty() {
            self.columns.remove(&key);
        }
    }

    /// `ElevatorColumn.target` from a call: the elevators of that column set off. Their pulleys,
    /// which keep the column's floor call in their saved data.
    pub fn call(&mut self, key: ColumnKey, y: i32) -> Vec<[i32; 3]> {
        self.columns.entry(key).or_default().target = Some(y);
        let called: Vec<[i32; 3]> = self
            .elevators
            .iter()
            .filter(|(_, e)| e.column == key)
            .map(|(pos, _)| *pos)
            .collect();
        self.travelling.extend(&called);
        self.changes.extend(&called);
        called
    }

    /// `scheduleActivation`: a tick next game tick unless one is due.
    pub fn schedule(&mut self, pos: [i32; 3], now: i64) {
        if !self.contact_ticks.iter().any(|t| t.0 == pos) {
            self.contact_ticks.push((pos, now + 1));
        }
    }

    /// The bearing's or elevator's speed changed (`onSpeedChanged`).
    pub fn speed_changed(&mut self, pos: [i32; 3], block: Block) {
        match block {
            Block::ClockworkBearing => self.clock_checks.push(pos),
            Block::ElevatorPulley if self.elevators.contains_key(&pos) => {
                self.travelling.insert(pos);
                self.changes.push(pos);
            }
            _ => {}
        }
    }

    /// Structures loaded, for when their blocks are found.
    pub fn load(&mut self, saved: impl Iterator<Item = ([i32; 3], Held)>) {
        self.saved.extend(saved);
    }

    /// The running structures of a column, to save.
    pub fn column(&self, cx: i32, cz: i32) -> Vec<([i32; 3], Held)> {
        let here = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) == (cx, cz);
        let mut v: Vec<([i32; 3], Held)> = self
            .clocks
            .iter()
            .filter(|(p, _)| here(p))
            .map(|(p, c)| (*p, Held::Clock(c.clone())))
            .chain(
                self.pulleys
                    .iter()
                    .filter(|(p, _)| here(p))
                    .map(|(p, x)| (*p, Held::Pulley(x.clone()))),
            )
            .chain(
                self.elevators
                    .iter()
                    .filter(|(p, _)| here(p))
                    .map(|(p, e)| (*p, Held::Elevator(e.clone()))),
            )
            .chain(
                self.saved
                    .iter()
                    .filter(|(p, _)| here(p))
                    .map(|(p, h)| (*p, h.clone())),
            )
            .collect();
        v.sort_by_key(|(p, _)| *p);
        v
    }

    /// A column left the level: what ran there leaves memory (saved with it).
    pub fn column_unloaded(&mut self, cx: i32, cz: i32) {
        let away = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) != (cx, cz);
        self.clocks.retain(|p, _| away(p));
        self.pulleys.retain(|p, _| away(p));
        let gone: Vec<ColumnKey> = self
            .elevators
            .iter()
            .filter(|(p, _)| !away(p))
            .map(|(_, e)| e.column)
            .collect();
        for key in gone {
            self.set_active(key, false);
        }
        self.elevators.retain(|p, _| away(p));
        self.travelling.retain(away);
        self.saved.retain(|p, _| away(p));
        self.clock_checks.retain(away);
        self.pulley_checks.retain(away);
        self.elevator_clicks.retain(away);
        self.contact_checks.retain(away);
        self.contact_ticks.retain(|t| away(&t.0));
        self.contact_lit.retain(away);
        self.contact_held.retain(away);
        self.contacts.retain(|p, _| away(p));
        self.contacts_changed.retain(away);
        // A column's contacts all lie in one column of blocks: they come back with it. One whose
        // loaded elevator still waits for its pulley's block keeps its floor call.
        let saved = &self.saved;
        let awaited = |key: &ColumnKey| {
            let mut held = saved.values();
            held.any(|h| matches!(h, Held::Elevator(e) if e.column == *key))
        };
        self.columns.retain(|k, c| {
            if (k.x >> 4, k.z >> 4) == (cx, cz) {
                c.contacts.clear();
            }
            !c.is_empty() || awaited(k)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::init_names;

    fn names(n: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = n.iter().map(|s| s.to_string()).collect();
        for (i, s) in init_names(&v) {
            v[i] = s;
        }
        v
    }

    #[test]
    fn door_control_opens_the_chosen_sides() {
        use super::door_control_matches as m;
        use crate::kinetics::Dir;
        for d in Dir::ALL {
            assert!(m(0, d), "all opens {d:?}");
            assert!(!m(5, d), "none opens nothing");
        }
        assert!(m(1, Dir::North) && !m(1, Dir::South) && !m(1, Dir::Up));
        assert!(m(2, Dir::East) && !m(2, Dir::West));
        assert!(m(3, Dir::South) && !m(3, Dir::North));
        assert!(m(4, Dir::West) && !m(4, Dir::East));
    }

    #[test]
    fn floors_are_numbered_as_create_numbers_them() {
        assert_eq!(names(&["", "", ""]), ["0", "1", "2"]);
        // From the next numbered floor down.
        assert_eq!(names(&["", "5"]), ["4", "5"]);
        // Named floors keep their names and break nothing; numbers follow on.
        assert_eq!(names(&["", "Lobby", ""]), ["0", "Lobby", "1"]);
        // A number at or below the one under it is renumbered.
        assert_eq!(names(&["3", "2", ""]), ["3", "4", "5"]);
    }

    use super::*;
    use crate::kinetics::Dir;

    #[test]
    fn a_saved_structure_comes_back_with_its_block_and_a_broken_one_is_put_back() {
        let mut l = Lifts::default();
        let p = Pulley::new([0, 5, 0], 2, 50, vec![([0, 0, 0], 9)]);
        l.load([([0, 10, 0], Held::Pulley(p.clone()))].into_iter());
        assert_eq!(l.column(0, 0).len(), 1, "saved again while it waits");
        l.placed([0, 10, 0], Block::RopePulley, &StateInfo::default());
        assert_eq!(l.pulleys.get(&[0, 10, 0]), Some(&p));
        let info = StateInfo::default();
        let held = l.changed([0, 10, 0], Some((Block::RopePulley, &info)), None);
        assert!(l.pulleys.is_empty());
        let back = held.map(|h| h.put_back([0, 10, 0]));
        assert_eq!(back, Some(vec![([0, 5, 0], 9)]));
        // One broken before its block was told of has it too, and leaves none for the next (#1270).
        l.load([([0, 10, 0], Held::Pulley(p.clone()))].into_iter());
        let changed = |l: &mut Lifts| l.changed([0, 10, 0], Some((Block::RopePulley, &info)), None);
        assert_eq!(changed(&mut l), Some(Held::Pulley(p)));
        assert_eq!(changed(&mut l), None);
        assert!(l.column(0, 0).is_empty());
    }

    #[test]
    fn contacts_join_their_column_and_a_call_sets_its_elevator_off() {
        let mut l = Lifts::default();
        let west = StateInfo {
            facing: Some(Dir::West),
            ..StateInfo::default()
        };
        for y in [3, 14] {
            l.placed([1, y, 0], Block::ElevatorContact, &west);
        }
        let key = crate::elevator::column_of([1, 0, 0], Dir::West);
        assert_eq!(l.columns[&key].contacts, vec![3, 14]);
        let e = Elevator::new(20, [0, 15, 0], 4, 80, key, -1, vec![([0, 0, 0], 1)], 384);
        l.elevators.insert([0, 20, 0], e);
        assert_eq!(l.call(key, 3), [[0, 20, 0]]);
        assert_eq!(l.columns[&key].target, Some(3));
        assert!(l.travelling.contains(&[0, 20, 0]));
        l.changed([1, 14, 0], Some((Block::ElevatorContact, &west)), None);
        assert_eq!(l.columns[&key].contacts, vec![3]);
    }

    /// An elevator's floor call waits with it for its pulley's block while other chunks unload.
    #[test]
    fn a_loaded_elevators_floor_call_outlasts_another_chunks_unload() {
        let mut l = Lifts::default();
        let key = crate::elevator::column_of([-3, 0, 0], Dir::East);
        let e = Elevator::new(20, [0, 15, 0], 4, 80, key, -1, vec![([0, 0, 0], 1)], 384);
        l.columns.entry(key).or_default().target = Some(3);
        l.load([([0, 20, 0], Held::Elevator(e))].into_iter());
        l.column_unloaded(-40, 2);
        l.placed([0, 20, 0], Block::ElevatorPulley, &StateInfo::default());
        assert_eq!(l.columns[&key].target, Some(3));
        l.column_unloaded(0, 0);
        assert!(l.columns.is_empty());
    }
}
