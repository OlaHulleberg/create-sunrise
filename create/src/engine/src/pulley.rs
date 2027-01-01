//! Create's rope pulley (`PulleyBlockEntity`, `PulleyContraption`, `LinearActuatorBlockEntity`):
//! the structure under its rope moves down and up at the pulley's speed, `speed / 512` blocks a
//! tick, and goes back into the world at a whole block where it stops, with rope and a magnet
//! between it and the pulley.

use crate::config::Server;
use crate::contraption::{Found, Reach, Refused, Steadies, gather_from_loaded};
use crate::kinetics::Dir;
use crate::piston::{colliders, entered_cells};
use std::collections::{BTreeMap, HashSet};

/// `PulleyBlockEntity.assemble`'s scan: how many cells under the pulley, from the one right
/// below it, are its own rope or magnet (`own(i)`, `i` blocks down), up to `most`
/// (`maxRopeLength`).
/// The first cell that isn't ends it, another pulley's rope or magnet too: that cell is the
/// structure's anchor, taken or refused by the movement rules as any other block
/// (`ChainPulleyBlockEntity.assemble` scans only its own pair, as Create's only Create's).
pub fn rope_length(most: i32, own: impl Fn(i32) -> bool) -> i32 {
    (1..=most).take_while(|&i| own(i)).count() as i32
}

/// `PulleyBlockEntity.getExtensionRange`: the rope, `most` long, reaches no lower than the build
/// limit.
pub fn extension_range(most: i32, y: i32, min_y: i32) -> i32 {
    most.min((y - 1) - min_y).max(0)
}

/// `getMovementSpeed` on the server (`convertToLinear`: `speed / 512`, held below half a block):
/// positive extends (down).
pub fn movement(rpm: f32) -> f32 {
    (rpm / 512.0).clamp(-0.49, 0.49)
}

/// `getGridOffset`: `(int) (offset + .5)` held in the range.
pub fn grid_offset(offset: f32, range: i32) -> i32 {
    ((offset + 0.5) as i32).clamp(0, range)
}

/// `PulleyContraption.assemble` from `anchor` (the block under the rope): what holds on to it,
/// never the rope, magnet and pulley above it (`isAnchoringBlockAt`). Offsets from the anchor.
pub fn gather(
    anchor: [i32; 3],
    initial: i32,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Vec<([i32; 3], u32)>, Refused> {
    gather_loaded(&Server::default(), anchor, initial, |_| Reach::Loaded, at)
}

/// [`gather`] with `chunk` saying whether a cell's chunk is loaded. Nothing is taken from a brittle
/// block at the anchor: the rope goes on without it.
pub fn gather_loaded(
    rules: &Server,
    anchor: [i32; 3],
    initial: i32,
    chunk: impl Fn([i32; 3]) -> Reach,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Vec<([i32; 3], u32)>, Refused> {
    let rope = |p: [i32; 3]| {
        p[0] == anchor[0]
            && p[2] == anchor[2]
            && p[1] > anchor[1]
            && p[1] <= anchor[1] + initial + 1
    };
    Ok(gather_from_loaded(
        rules,
        anchor,
        anchor,
        Steadies::sliding(rules),
        rope,
        chunk,
        at,
    )?
    .0)
}

/// A running pulley (`running`, `offset`) and the structure it moves (`movedContraption`).
#[derive(Clone, Debug, PartialEq)]
pub struct Pulley {
    /// `contraption.anchor`: where its top block was when it started, `initialOffset` below
    /// the pulley's rope.
    pub anchor: [i32; 3],
    pub initial: i32,
    pub offset: f32,
    pub range: i32,
    /// The speed it last ran at.
    pub rpm: f32,
    /// Offsets from the anchor, and states; none for a rope with nothing on it.
    pub blocks: Vec<([i32; 3], u32)>,
    /// Its blocks with nothing of it below and above them.
    pub down: Vec<[i32; 3]>,
    pub up: Vec<[i32; 3]>,
    /// `waitingForSpeedChange`: stopped and kept together by its movement mode until its speed
    /// changes.
    pub waiting: bool,
    /// `AbstractContraptionEntity.isStalled`: an actor holds the structure.
    pub stalled: bool,
    /// `sequencedOffsetLimit`: how far a sequenced gearshift's turn by distance still lets it
    /// move (none for no limit), saved with it.
    pub limit: Option<f32>,
    /// Whose rope and magnet it hangs and puts back where it stops: none for Create's own, else
    /// the id of the other mod's pulley block that registered its pair (a subclass of
    /// `PulleyBlockEntity` restoring its own, as `ChainPulleyBlockEntity`). Saved with it, so a
    /// pair whose mod is gone is never put back as Create's rope.
    pub family: Option<String>,
    /// `mirrorParent`: the pulley whose structure this one only holds on to with its own rope, going
    /// where that one goes (`isPassive`). It has no blocks of its own, and hung `initial` down.
    pub mirrors: Option<[i32; 3]>,
}

/// What a tick of a running pulley does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// It moved this many blocks (positive down).
    Move(f32),
    /// It stops at this whole offset (`disassemble`): at an end, or against the world.
    Stop(i32),
    /// An empty rope reached a block: it stops here and starts again with it next tick
    /// (`visitNewPosition`: `disassemble`, `assembleNextTick`).
    Grab(i32),
}

impl Pulley {
    pub fn new(anchor: [i32; 3], initial: i32, range: i32, blocks: Vec<([i32; 3], u32)>) -> Self {
        Pulley {
            anchor,
            initial,
            offset: initial as f32,
            range,
            rpm: 0.0,
            down: colliders(&blocks, Dir::Down),
            up: colliders(&blocks, Dir::Up),
            blocks,
            waiting: false,
            stalled: false,
            limit: None,
            family: None,
            mirrors: None,
        }
    }

    /// `PulleyBlockEntity.startMirroringOther`: the pulley at `pos`, its rope `hung` down, follows the
    /// one at `parent`, whose rope is `offset` out.
    pub fn mirroring(pos: [i32; 3], hung: i32, parent: [i32; 3], offset: f32, range: i32) -> Self {
        let mut p = Self::new([pos[0], pos[1] - hung - 1, pos[2]], hung, range, Vec::new());
        p.offset = offset;
        p.mirrors = Some(parent);
        p
    }

    /// `LinearActuatorBlockEntity.getMovementSpeed`: [`movement`] held to the limit left.
    pub fn speed(&self, rpm: f32) -> f32 {
        let v = movement(rpm);
        match self.limit {
            Some(l) => v.clamp(-l, l),
            None => v,
        }
    }

    /// `LinearActuatorBlockEntity.onSpeedChanged(prevSpeed)` while it runs: it moves again if it
    /// waited, and turned round or stopped, a structure not stalled drops to a whole offset
    /// ([`crate::piston::whole_offset`]).
    pub fn speed_changed(&mut self, previous: f32, speed: f32) {
        self.waiting = false;
        if !self.blocks.is_empty() && !self.stalled && crate::bearing::sign_changed(previous, speed)
        {
            self.offset = crate::piston::whole_offset(self.offset);
        }
        self.rpm = speed;
    }

    /// Where its anchor is when it stops at whole offset `grid`.
    pub fn placed_at(&self, grid: i32) -> [i32; 3] {
        [
            self.anchor[0],
            self.anchor[1] + self.initial - grid,
            self.anchor[2],
        ]
    }

    /// `ContraptionCollider.collideBlocks` for the structure moved to `offset` going `dir`:
    /// `stops` is asked of each cell a leading block enters and that block's offset.
    fn collides(
        &self,
        offset: f32,
        dir: Dir,
        stops: impl Fn([i32; 3], [i32; 3], Dir) -> bool,
    ) -> bool {
        let leading = if dir == Dir::Down {
            &self.down
        } else {
            &self.up
        };
        entered_cells(self.placed_at(0), Dir::Down, offset, dir, leading)
            .into_iter()
            .any(|(cell, local)| stops(cell, local, dir))
    }

    /// One tick (`LinearActuatorBlockEntity.tick` while running). `stops` says whether a world
    /// cell stops the structure's block (its offset from the anchor) that enters it; `grab` whether an empty rope's magnet takes the block
    /// at a cell (`isMovementNecessary`, not brittle). `pulley` is the pulley's position.
    pub fn step(
        &mut self,
        rpm: f32,
        pulley: [i32; 3],
        stops: impl Fn([i32; 3], [i32; 3], Dir) -> bool,
        grab: impl Fn([i32; 3]) -> bool,
    ) -> Step {
        let speed = self.speed(rpm);
        // The limit is used up as it moves.
        if let Some(l) = self.limit.filter(|l| *l > 0.0) {
            self.limit = Some((l - speed.abs()).max(0.0));
        }
        let new = self.offset + speed;
        // `visitNewPosition`: an empty rope going down stops at a block that needs moving.
        if new as i32 != self.offset as i32 && self.blocks.is_empty() && rpm > 0.0 {
            let below = [pulley[0], pulley[1] - (new as i32 + 1), pulley[2]];
            if grab(below) {
                return Step::Grab(grid_offset(self.offset, self.range));
            }
        }
        // `moveAndCollideContraption`, then `collided`: back to the whole offset it came from.
        if !self.stalled
            && !self.blocks.is_empty()
            && speed != 0.0
            && self.collides(new, if speed > 0.0 { Dir::Down } else { Dir::Up }, stops)
        {
            let at = grid_offset(self.offset, self.range) as f32;
            return Step::Stop(grid_offset(at - speed, self.range));
        }
        if !self.stalled {
            self.offset = new;
        }
        if self.offset <= 0.0 || self.offset >= self.range as f32 {
            let end = if self.offset <= 0.0 {
                0.0
            } else {
                self.range as f32
            };
            return Step::Stop(grid_offset(end, self.range));
        }
        Step::Move(speed)
    }
}

/// The pulleys that start mirroring the one at `pulley` as it takes `blocks`, as `assemble` looks for
/// them: over each block at the anchor's own height with none of the structure above it.
pub fn mirror_cells(
    pulley: [i32; 3],
    anchor: [i32; 3],
    blocks: &[([i32; 3], u32)],
) -> Vec<[i32; 3]> {
    colliders(blocks, Dir::Up)
        .into_iter()
        .filter(|o| o[1] == 0)
        .map(|o| [anchor[0] + o[0], pulley[1], anchor[2] + o[2]])
        .filter(|p| *p != pulley)
        .collect()
}

/// Where `PulleyBlockEntity.disassemble` puts rope (`ropes`, below the pulley) and the magnet
/// for a stop at whole offset `grid`: rope at 1 to `grid - 1` below, the magnet at `grid`.
pub fn rope_cells(pulley: [i32; 3], grid: i32) -> (Vec<[i32; 3]>, Option<[i32; 3]>) {
    let at = |i: i32| [pulley[0], pulley[1] - i, pulley[2]];
    let ropes = (1..grid).map(at).collect();
    ((ropes), (grid > 0).then(|| at(grid)))
}

/// `RopeBlockBase.onRemove`: whether a rope or magnet that became another state breaks the rope
/// it was part of. `was` and `now` are the `waterlogged` of the old and new state, none for a
/// state without it. Nothing follows one moved with a structure or by its own pulley (`isMoving`),
/// nor a change of `waterlogged`, even into another block that has it.
pub fn rope_breaks(moving: bool, was: Option<bool>, now: Option<bool>) -> bool {
    !moving && (was.is_none() || now.is_none() || was == now)
}

/// `PulleyBlock.onRemove`: whether a pulley that became another state breaks the rope under it.
/// One a structure takes does too: what its structure left there (`Contraption.movePulley`).
pub fn pulley_breaks(same_block: bool) -> bool {
    !same_block
}

/// The level as ropes read it.
pub trait RopeCells {
    /// What of any pulley is at `pos`.
    fn part(&self, pos: [i32; 3]) -> Option<RopePart>;
    /// `instanceof RopeBlockBase`.
    fn is_rope(&self, pos: [i32; 3]) -> bool {
        self.part(pos).is_some_and(RopePart::is_rope)
    }
    /// Whether the rope or magnet at `rope` is of the pair the pulley block at `pulley` hangs.
    fn own(&self, pulley: [i32; 3], rope: [i32; 3]) -> bool;
}

/// The level as a breaking rope changes it.
pub trait RopeColumn: RopeCells {
    /// `destroyBlock(pos, true)`; false when nothing broke.
    fn destroy(&mut self, pos: [i32; 3]) -> bool;
    /// `PulleyBlock.onRopeBroken`: the rope under `pos`, a pulley or not, went.
    fn rope_broken(&mut self, pos: [i32; 3]);
}

fn above(p: [i32; 3]) -> [i32; 3] {
    [p[0], p[1].saturating_add(1), p[2]]
}

fn below(p: [i32; 3]) -> [i32; 3] {
    [p[0], p[1].saturating_sub(1), p[2]]
}

/// `RopeBlockBase.onRemove` of the rope at `gone`: the block above hears of it, then the ropes
/// above and below break, each with the same, the ones above first.
pub fn break_rope(column: &mut impl RopeColumn, gone: [i32; 3]) {
    let mut due = Vec::new();
    let mut next = Some(gone);
    loop {
        if let Some(p) = next.take() {
            column.rope_broken(above(p));
            due.extend([below(p), above(p)]);
        }
        let Some(p) = due.pop() else {
            return;
        };
        if column.is_rope(p) && column.destroy(p) {
            next = Some(p);
        }
    }
}

/// `PulleyBlock.onRemove` of the pulley at `gone`: the rope under it breaks.
pub fn break_hanging(column: &mut impl RopeColumn, gone: [i32; 3]) {
    let top = below(gone);
    if column.is_rope(top) && column.destroy(top) {
        break_rope(column, top);
    }
}

/// A block whose `onRemove` breaks a rope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RopePart {
    /// `PulleyBlock`.
    Pulley,
    /// `RopeBlock`.
    Rope,
    /// `MagnetBlock`, at the end of a rope.
    Magnet,
}

impl RopePart {
    /// `instanceof RopeBlockBase`.
    pub fn is_rope(self) -> bool {
        self != Self::Pulley
    }
}

/// One write, as [`LooseRopes::changed`] hears of it. `K` tells blocks apart.
#[derive(Clone, Copy, Debug)]
pub struct Write<K> {
    pub pos: [i32; 3],
    pub old: (K, Option<RopePart>),
    pub new: K,
    /// [`rope_breaks`] or [`pulley_breaks`] of it.
    pub breaks: bool,
    /// No client is told of it: something else is written there next (a structure's load clears a
    /// block entity with a barrier before it writes its block).
    pub stand_in: bool,
}

/// The ropes that break with blocks that went, where they can't break at once: what Java breaks
/// inside the write is loose from then on and breaks at [`LooseRopes::fall`]. A loose cell
/// written meanwhile is whatever was written, as in Java, where it was empty by then. Each cell
/// comes loose once, so the work grows with the cells written and hanging, however long the ropes.
///
/// A copy (`/clone`) writes straight over what is there, and the ropes it finds in place send no
/// notice. Its pulley's data does come ([`LooseRopes::loaded`]), and vouches for the rope it names.
#[derive(Debug)]
pub struct LooseRopes<K> {
    loose: HashSet<[i32; 3]>,
    runs: Vec<Run>,
    /// The blocks over ropes that went, to hear [`RopeColumn::rope_broken`].
    tops: HashSet<[i32; 3]>,
    /// What [`Write::stand_in`]s stand in for.
    aside: BTreeMap<[i32; 3], (K, RopePart)>,
    /// Pulleys whose data names a rope that isn't all there yet, and its length.
    named: BTreeMap<[i32; 3], i32>,
}

/// Cells that break one after the other, then the block over them that hears of it.
#[derive(Debug)]
struct Run {
    cells: Vec<[i32; 3]>,
    top: Option<[i32; 3]>,
}

impl<K> Default for LooseRopes<K> {
    fn default() -> Self {
        Self {
            loose: HashSet::new(),
            runs: Vec::new(),
            tops: HashSet::new(),
            aside: BTreeMap::new(),
            named: BTreeMap::new(),
        }
    }
}

impl<K: Copy + PartialEq> LooseRopes<K> {
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty() && self.aside.is_empty()
    }

    /// The pulley at `pos` was given data that names a rope `length` long. It keeps that rope once
    /// all of it is there: now, or where the rest of the copy is still to be written, at [`Self::fall`].
    pub fn loaded(&mut self, cells: &impl RopeCells, pos: [i32; 3], length: i32) {
        self.named.remove(&pos);
        if length > 0 && !self.keep_named(cells, pos, length) {
            self.named.insert(pos, length);
        }
    }

    /// The loaded `pulley` keeps the rope its data names, if all of it is there. Only the magnet
    /// may be missing: one that broke as the rope was put back leaves the length as it was.
    fn keep_named(&mut self, cells: &impl RopeCells, pulley: [i32; 3], length: i32) -> bool {
        let cell = |i| [pulley[0], pulley[1].saturating_sub(i), pulley[2]];
        let own = |i, part| cells.part(cell(i)) == Some(part) && cells.own(pulley, cell(i));
        let ends = own(length, RopePart::Magnet) || length > 1 && !cells.is_rope(cell(length));
        let whole = ends && (1..length).all(|i| own(i, RopePart::Rope));
        if whole {
            for i in 1..=length {
                self.loose.remove(&cell(i));
            }
            self.tops.remove(&pulley);
        }
        whole
    }

    /// A block was written; `at` reads the level after it.
    pub fn changed(&mut self, at: impl Fn([i32; 3]) -> Option<RopePart>, write: Write<K>) {
        let Write { pos, old, new, .. } = write;
        let was_loose = self.loose.remove(&pos);
        if old.0 != new {
            self.tops.remove(&pos);
        }
        if let Some((block, part)) = self.aside.remove(&pos) {
            if block != new {
                self.went(at, pos, part);
            } else if part == RopePart::Pulley {
                self.put_back(at, pos);
            }
            return;
        }
        let Some(part) = old.1.filter(|_| write.breaks && !was_loose) else {
            return;
        };
        if write.stand_in {
            self.aside.insert(pos, (old.0, part));
        } else {
            self.went(at, pos, part);
        }
    }

    /// The pulley written again at `pos` by the write that cleared it keeps the rope that write
    /// left or put under it, down to its magnet.
    fn put_back(&mut self, at: impl Fn([i32; 3]) -> Option<RopePart>, pos: [i32; 3]) {
        let mut p = below(pos);
        while let Some(part) = at(p).filter(|part| part.is_rope()) {
            self.loose.remove(&p);
            if part == RopePart::Magnet {
                return;
            }
            p = below(p);
        }
    }

    /// `PulleyBlock.onRemove` and `RopeBlockBase.onRemove`: what hangs together with `gone` comes
    /// loose, up to the pulley and then down. It ends at a loose cell, gone by now in Java.
    fn went(&mut self, at: impl Fn([i32; 3]) -> Option<RopePart>, gone: [i32; 3], part: RopePart) {
        let is_rope = |p| at(p).is_some_and(RopePart::is_rope);
        let mut run = |step: fn([i32; 3]) -> [i32; 3]| {
            let mut cells = Vec::new();
            let mut p = step(gone);
            while is_rope(p) && self.loose.insert(p) {
                cells.push(p);
                p = step(p);
            }
            (cells, p)
        };
        if part.is_rope() {
            let (cells, end) = run(above);
            let (under, _) = run(below);
            // A rope put in the place of another breaks with its neighbours.
            let own = !(cells.is_empty() && under.is_empty()) && is_rope(gone);
            let own = (own && self.loose.insert(gone)).then_some(gone);
            let top = (!self.loose.contains(&end)).then_some(end);
            self.tops.extend(top);
            self.runs.push(Run { cells, top });
            self.runs.push(Run {
                cells: own.into_iter().chain(under).collect(),
                top: None,
            });
        } else {
            let (cells, _) = run(below);
            self.runs.push(Run { cells, top: None });
        }
    }

    /// The loose ropes break. One that can't ends its run.
    pub fn fall(mut self, column: &mut impl RopeColumn) {
        for (pos, (_, part)) in std::mem::take(&mut self.aside) {
            self.went(|p| column.part(p), pos, part);
        }
        for (pulley, length) in std::mem::take(&mut self.named) {
            self.keep_named(column, pulley, length);
        }
        for run in std::mem::take(&mut self.runs) {
            let broke = run
                .cells
                .iter()
                .all(|&p| !self.loose.remove(&p) || !column.is_rope(p) || column.destroy(p));
            if let Some(top) = run.top.filter(|top| broke && self.tops.remove(top)) {
                column.rope_broken(top);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashMap;

    #[test]
    fn its_lowest_blocks_meet_the_world_going_down_and_its_highest_going_up() {
        let asked = |rpm| {
            let blocks = vec![([0, 0, 0], 1), ([0, 1, 0], 2)];
            let mut p = Pulley::new([0, 5, 0], 2, 50, blocks);
            let asked = std::cell::RefCell::new(Vec::new());
            let stops = |_: [i32; 3], local: [i32; 3], dir: Dir| {
                asked.borrow_mut().push((local, dir));
                false
            };
            p.step(rpm, [0, 10, 0], stops, |_| false);
            asked.into_inner()
        };
        assert_eq!(asked(64.0), [([0, 0, 0], Dir::Down)]);
        assert_eq!(asked(-64.0), [([0, 1, 0], Dir::Up)]);
    }

    #[test]
    fn a_sequenced_limit_holds_the_rope() {
        let mut p = Pulley::new([0, 5, 0], 2, 50, Vec::new());
        p.limit = Some(0.6);
        // 256 RPM: 0.49 a tick, then what is left, then nothing.
        let stops = |_: [i32; 3], _: [i32; 3], _: Dir| false;
        assert_eq!(
            p.step(256.0, [0, 10, 0], stops, |_| false),
            Step::Move(0.49)
        );
        let Step::Move(v) = p.step(256.0, [0, 10, 0], stops, |_| false) else {
            panic!()
        };
        assert!((v - 0.11).abs() < 1e-5);
        assert_eq!(p.step(256.0, [0, 10, 0], stops, |_| false), Step::Move(0.0));
        assert!((p.offset - 2.6).abs() < 1e-5);
    }

    fn stone(state: u32) -> Option<Found> {
        Some(Found {
            state,
            sail_facing: None,
            sticky: None,
            movable: true,
            chassis: None,
            ..Default::default()
        })
    }

    #[test]
    fn its_range_and_speed_are_create_s() {
        assert_eq!(extension_range(384, 100, -64), 163);
        assert_eq!(extension_range(384, 400, -64), 384);
        assert_eq!(extension_range(384, -64, -64), 0);
        assert_eq!(movement(64.0), 0.125);
        assert_eq!(movement(-256.0), -0.49);
        assert_eq!(grid_offset(2.49, 10), 2);
        assert_eq!(grid_offset(2.5, 10), 3);
        assert_eq!(grid_offset(12.0, 10), 10);
    }

    #[test]
    fn it_takes_what_hangs_under_its_rope_but_not_the_rope() {
        // A pulley at y 10 with two rope blocks and a magnet (y 7..9): the anchor at y 6 holds
        // a slime block, a stone beside it is stuck to it; a rope cell would be skipped.
        let at = |p: [i32; 3]| match p {
            [0, 6, 0] => Some(Found {
                sticky: Some(crate::contraption::Sticky::Slime),
                ..stone(1).unwrap()
            }),
            [1, 6, 0] | [0, 7, 0] => stone(2),
            _ => None,
        };
        let got = gather([0, 6, 0], 3, at).unwrap();
        assert_eq!(got, vec![([0, 0, 0], 1), ([1, 0, 0], 2)]);
        assert_eq!(colliders(&got, Dir::Down), vec![[0, 0, 0], [1, 0, 0]]);
    }

    #[test]
    fn it_extends_until_the_floor_and_stops_at_a_whole_block() {
        // A pulley at y 10, a stone hanging at y 9 (no rope yet), the floor at y 4: it falls
        // 0.125 a tick at 64 rpm and stops resting on the floor, its anchor at y 5.
        let pulley = [0, 10, 0];
        let mut p = Pulley::new(
            [0, 9, 0],
            0,
            extension_range(384, 10, -64),
            vec![([0, 0, 0], 1)],
        );
        let stops = |c: [i32; 3], _: [i32; 3], _: Dir| c[1] <= 4;
        let mut ticks = 0;
        let stop = loop {
            ticks += 1;
            match p.step(64.0, pulley, stops, |_| false) {
                Step::Move(v) => assert_eq!(v, 0.125),
                Step::Stop(at) => break at,
                Step::Grab(_) => unreachable!(),
            }
        };
        assert_eq!(stop, 4);
        assert_eq!(p.placed_at(stop), [0, 5, 0]);
        assert_eq!(ticks, 33, "4 blocks at 1/8 a tick, then the collision");
        let (ropes, magnet) = rope_cells(pulley, stop);
        assert_eq!(ropes, vec![[0, 9, 0], [0, 8, 0], [0, 7, 0]]);
        assert_eq!(magnet, Some([0, 6, 0]));
    }

    #[test]
    fn it_stops_at_its_length_and_back_at_the_top() {
        // A pulley at y -60 reaches 3 blocks (the build limit at -64); nothing below.
        let pulley = [0, -60, 0];
        let range = extension_range(384, -60, -64);
        assert_eq!(range, 3);
        let mut p = Pulley::new([0, -61, 0], 0, range, vec![([0, 0, 0], 1)]);
        let stop = loop {
            if let Step::Stop(at) = p.step(256.0, pulley, |_, _, _| false, |_| false) {
                break at;
            }
        };
        assert_eq!(stop, 3);
        // Going up from offset 2: back to 0, the structure under the pulley.
        let mut up = Pulley::new([0, -63, 0], 2, range, vec![([0, 0, 0], 1)]);
        let stop = loop {
            if let Step::Stop(at) = up.step(-128.0, pulley, |_, _, _| false, |_| false) {
                break at;
            }
        };
        assert_eq!((stop, up.placed_at(stop)), (0, [0, -61, 0]));
    }

    #[test]
    fn an_empty_rope_grabs_the_block_it_reaches() {
        // Empty rope from a pulley at y 10, a stone at y 7: at offset 2 it stops to take it.
        let pulley = [0, 10, 0];
        let mut p = Pulley::new([0, 9, 0], 0, 20, Vec::new());
        let grab = |c: [i32; 3]| c[1] == 7;
        let at = loop {
            match p.step(64.0, pulley, |_, _, _| false, grab) {
                Step::Grab(at) => break at,
                Step::Stop(_) => unreachable!(),
                Step::Move(_) => {}
            }
        };
        assert_eq!(at, 2);
    }

    /// A column of rope at x 0, z 0: what is left, what broke, and the cells told of it.
    #[derive(Default)]
    struct Column {
        ropes: HashSet<i32>,
        stuck: Option<i32>,
        broke: Vec<i32>,
        told: Vec<i32>,
    }

    impl RopeCells for Column {
        fn part(&self, p: [i32; 3]) -> Option<RopePart> {
            self.ropes.contains(&p[1]).then_some(RopePart::Rope)
        }
        fn own(&self, _: [i32; 3], _: [i32; 3]) -> bool {
            true
        }
    }

    impl RopeColumn for Column {
        fn destroy(&mut self, p: [i32; 3]) -> bool {
            if self.stuck == Some(p[1]) {
                return false;
            }
            self.broke.push(p[1]);
            self.ropes.remove(&p[1])
        }
        fn rope_broken(&mut self, p: [i32; 3]) {
            self.told.push(p[1]);
        }
    }

    /// Ropes at `ropes`, but for the one at `gone`.
    fn column(ropes: std::ops::RangeInclusive<i32>, gone: i32) -> Column {
        Column {
            ropes: ropes.filter(|y| *y != gone).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_broken_rope_breaks_up_to_its_pulley_then_down_to_its_magnet() {
        // A pulley at y 10, ropes at 9..=5, the magnet at 4; the rope at 7 goes.
        let mut c = column(4..=9, 7);
        break_rope(&mut c, [0, 7, 0]);
        assert_eq!(c.broke, [8, 9, 6, 5, 4]);
        assert_eq!(c.told, [8, 9, 10, 7, 6, 5], "the pulley hears at the top");
        for gone in [9, 4] {
            let mut c = column(4..=9, gone);
            break_rope(&mut c, [0, gone, 0]);
            assert!(c.ropes.is_empty(), "from {gone}: {:?}", c.ropes);
            assert!(c.told.contains(&10));
        }
        // Again for one whose rope is gone already: nothing more.
        c.broke.clear();
        break_rope(&mut c, [0, 7, 0]);
        assert!(c.broke.is_empty());
    }

    #[test]
    fn a_rope_put_in_the_place_of_another_breaks_with_it() {
        let mut c = column(4..=9, i32::MIN);
        break_rope(&mut c, [0, 7, 0]);
        assert!(c.ropes.is_empty());
        assert_eq!(c.broke, [8, 9, 7, 6, 5, 4]);
    }

    const AIR: u8 = 0;
    const PULLEY: u8 = 1;
    const ROPE: u8 = 2;
    const MAGNET: u8 = 3;
    const OTHER_PULLEY: u8 = 4;
    const BARRIER: u8 = 5;
    const OTHER_ROPE: u8 = 6;
    const OTHER_MAGNET: u8 = 7;

    fn part_of(block: u8) -> Option<RopePart> {
        match block {
            PULLEY | OTHER_PULLEY => Some(RopePart::Pulley),
            ROPE | OTHER_ROPE => Some(RopePart::Rope),
            MAGNET | OTHER_MAGNET => Some(RopePart::Magnet),
            _ => None,
        }
    }

    /// Columns of rope whose blocks others write, the loose ones breaking at [`Self::turn`].
    #[derive(Default)]
    struct Yard {
        blocks: HashMap<[i32; 3], u8>,
        loose: LooseRopes<u8>,
        stuck: Option<[i32; 3]>,
        broke: Vec<[i32; 3]>,
        told: Vec<[i32; 3]>,
        /// Every look at the level, and block broken.
        work: Cell<usize>,
    }

    impl RopeCells for Yard {
        fn part(&self, p: [i32; 3]) -> Option<RopePart> {
            self.work.set(self.work.get() + 1);
            part_of(*self.blocks.get(&p)?)
        }
        fn own(&self, pulley: [i32; 3], rope: [i32; 3]) -> bool {
            self.work.set(self.work.get() + 1);
            match self.blocks.get(&pulley) {
                Some(&PULLEY) => matches!(self.blocks.get(&rope), Some(&(ROPE | MAGNET))),
                Some(&OTHER_PULLEY) => {
                    matches!(self.blocks.get(&rope), Some(&(OTHER_ROPE | OTHER_MAGNET)))
                }
                _ => false,
            }
        }
    }

    impl RopeColumn for Yard {
        fn destroy(&mut self, p: [i32; 3]) -> bool {
            self.work.set(self.work.get() + 1);
            if self.stuck == Some(p) {
                return false;
            }
            self.broke.push(p);
            self.blocks.remove(&p).is_some()
        }
        fn rope_broken(&mut self, p: [i32; 3]) {
            self.told.push(p);
        }
    }

    impl Yard {
        /// A pulley at y 10 of column `x` with ropes and a magnet, `n` blocks in all.
        fn hang(&mut self, x: i32, n: i32) {
            self.blocks.insert([x, 10, 0], PULLEY);
            for i in 1..=n {
                let block = if i == n { MAGNET } else { ROPE };
                self.blocks.insert([x, 10 - i, 0], block);
            }
        }

        fn write(&mut self, pos: [i32; 3], new: u8, stand_in: bool) {
            let old = self.blocks.insert(pos, new).unwrap_or(AIR);
            if old == new {
                return;
            }
            let breaks = match part_of(old) {
                Some(RopePart::Pulley) => pulley_breaks(false),
                _ => rope_breaks(false, Some(false), None),
            };
            let write = Write {
                pos,
                old: (old, part_of(old)),
                new,
                breaks,
                stand_in,
            };
            let Self {
                blocks,
                loose,
                work,
                ..
            } = self;
            loose.changed(
                |p| {
                    work.set(work.get() + 1);
                    part_of(*blocks.get(&p)?)
                },
                write,
            );
        }

        fn put(&mut self, x: i32, y: i32, new: u8) {
            self.write([x, y, 0], new, false);
        }

        /// A structure's load: what has no data from the bottom up, then the pulley, a barrier
        /// first.
        fn load(&mut self, x: i32, column: &[(i32, u8)], over: u8) {
            for &(y, block) in column {
                self.put(x, y, block);
            }
            self.write([x, 10, 0], BARRIER, true);
            self.put(x, 10, over);
        }

        fn load_data(&mut self, length: i32) {
            let mut loose = std::mem::take(&mut self.loose);
            loose.loaded(self, [0, 10, 0], length);
            self.loose = loose;
        }

        /// `/clone` of `column` (y 10 down to 4) whose pulley names `length`: each block straight
        /// over what is there, from the bottom `up` or from the top down, the pulley's data as
        /// its block is written.
        fn clone_over(&mut self, column: [u8; 7], length: i32, up: bool) {
            let mut order: Vec<_> = (0..7).collect();
            if up {
                order.reverse();
            }
            for i in order {
                self.put(0, 10 - i as i32, column[i]);
                if i == 0 {
                    self.load_data(length);
                }
            }
        }

        fn turn(&mut self) {
            std::mem::take(&mut self.loose).fall(self);
        }

        /// Column `x` from y 10 down to 4.
        fn column(&self, x: i32) -> [u8; 7] {
            std::array::from_fn(|i| {
                let at = [x, 10 - i as i32, 0];
                self.blocks.get(&at).copied().unwrap_or(AIR)
            })
        }
    }

    const HUNG: [u8; 7] = [PULLEY, ROPE, ROPE, ROPE, ROPE, ROPE, MAGNET];
    const BARE: [u8; 7] = [PULLEY, AIR, AIR, AIR, AIR, AIR, AIR];

    /// A yard with one pulley and six blocks of rope.
    fn yard() -> Yard {
        let mut y = Yard::default();
        y.hang(0, 6);
        y
    }

    #[test]
    fn what_comes_loose_is_what_would_have_broken() {
        for gone in 4..=10 {
            for left in [AIR, ROPE] {
                let mut at_once = column(4..=9, if left == AIR { gone } else { i32::MIN });
                let mut later = yard();
                later.put(0, gone, left);
                // A rope over a rope, with neither block nor water changed, breaks as well.
                if gone < 10 && left == ROPE && gone != 4 {
                    later.blocks.insert([0, gone, 0], MAGNET);
                    later.put(0, gone, ROPE);
                }
                later.turn();
                if gone == 10 {
                    break_hanging(&mut at_once, [0, gone, 0]);
                } else {
                    break_rope(&mut at_once, [0, gone, 0]);
                }
                let mut broke: Vec<_> = later.broke.iter().map(|p| p[1]).collect();
                broke.sort_unstable();
                at_once.broke.sort_unstable();
                assert_eq!(broke, at_once.broke, "{gone} left {left}");
                assert_eq!(later.told.contains(&[0, 10, 0]), gone != 10);
            }
        }
    }

    #[test]
    fn taking_long_ropes_away_takes_work_for_each_cell_once() {
        const LONG: i32 = 300;
        let cells = |x: i32| (1..=LONG).map(move |i| [x, 10 - i, 0]);
        let work = |columns: i32, order: &dyn Fn(&mut Vec<[i32; 3]>)| {
            let mut y = Yard::default();
            (0..columns).for_each(|x| y.hang(x, LONG));
            let mut all: Vec<_> = (0..columns).flat_map(cells).collect();
            order(&mut all);
            let mut held = 0;
            for p in all {
                y.write(p, AIR, false);
                held = held.max(y.loose.runs.iter().map(|r| r.cells.len()).sum());
            }
            y.turn();
            assert!((0..columns).all(|x| cells(x).all(|p| part_of(y.blocks[&p]).is_none())));
            y.work.get() + held
        };
        let up = |_: &mut Vec<_>| {};
        let down = |v: &mut Vec<_>| v.reverse();
        let across = |v: &mut Vec<[i32; 3]>| v.sort_by_key(|p| (p[1], p[0]));
        let apart = |v: &mut Vec<[i32; 3]>| v.sort_by_key(|p| (p[1].rem_euclid(7), p[0], p[1]));
        for order in [&up as &dyn Fn(&mut Vec<_>), &down, &across, &apart] {
            for columns in [1, 16, 48] {
                let cells = (columns * LONG) as usize;
                let took = work(columns, order);
                assert!(took <= 5 * cells, "{columns} ropes took {took}");
            }
        }
        // Cut at the top only, each of its cells is looked at and broken once too.
        let mut y = Yard::default();
        (0..48).for_each(|x| y.hang(x, LONG));
        (0..48).for_each(|x| y.put(x, 9, AIR));
        y.turn();
        assert_eq!(y.broke.len(), 48 * 299);
        assert!(y.work.get() <= 5 * 48 * 300, "{}", y.work.get());
    }

    #[test]
    fn a_rope_hung_since_the_break_stays() {
        let mut y = yard();
        for at in 4..=9 {
            y.put(0, at, AIR);
        }
        for at in 4..=9 {
            y.put(0, at, if at == 4 { MAGNET } else { ROPE });
        }
        y.turn();
        assert_eq!((y.column(0), y.broke.len()), (HUNG, 0));
        // Only the cells written again; those break with the next block that goes.
        y.put(0, 7, AIR);
        y.put(0, 9, AIR);
        y.put(0, 9, ROPE);
        y.turn();
        assert_eq!(y.column(0), [PULLEY, ROPE, AIR, AIR, AIR, AIR, AIR]);
        // Magnets over part of it: the first breaks with the rest, those after it stay.
        let mut y = yard();
        for at in 6..=8 {
            y.put(0, at, MAGNET);
        }
        y.turn();
        assert_eq!(y.column(0), [PULLEY, AIR, MAGNET, MAGNET, AIR, AIR, AIR]);
    }

    #[test]
    fn a_pulley_loaded_over_itself_keeps_its_rope() {
        // The rope it has is written again as it is, unheard.
        let mut y = yard();
        y.load(0, &[], PULLEY);
        y.turn();
        assert_eq!(y.column(0), HUNG);
        // Loaded shorter, then longer, than it hangs.
        let short = [
            (4, AIR),
            (5, AIR),
            (6, AIR),
            (7, MAGNET),
            (8, ROPE),
            (9, ROPE),
        ];
        y.load(0, &short, PULLEY);
        y.turn();
        assert_eq!(y.column(0), [PULLEY, ROPE, ROPE, MAGNET, AIR, AIR, AIR]);
        let long = [4, 5, 6, 7, 8, 9].map(|at| (at, if at == 4 { MAGNET } else { ROPE }));
        y.load(0, &long, PULLEY);
        y.turn();
        assert_eq!(y.column(0), HUNG);
        // Only its top written: what hangs under the new magnet breaks.
        y.load(0, &[(8, MAGNET)], PULLEY);
        y.turn();
        assert_eq!(y.column(0), [PULLEY, ROPE, MAGNET, AIR, AIR, AIR, AIR]);
        assert_eq!(y.told, [[0; 3]; 0], "its length is the loaded one");
    }

    /// Short, long, the other family's, and one whose magnet broke, each with its length.
    const ROPES: [([u8; 7], i32); 4] = [
        ([PULLEY, ROPE, ROPE, MAGNET, AIR, AIR, AIR], 3),
        (HUNG, 6),
        (
            [
                OTHER_PULLEY,
                OTHER_ROPE,
                OTHER_ROPE,
                OTHER_ROPE,
                OTHER_ROPE,
                OTHER_MAGNET,
                AIR,
            ],
            5,
        ),
        ([PULLEY, ROPE, ROPE, AIR, AIR, AIR, AIR], 3),
    ];

    #[test]
    fn a_pulley_cloned_over_another_has_the_rope_it_was_cloned_with() {
        for (was, _) in ROPES {
            for (copy, length) in ROPES {
                // The last has no magnet. One that goes after the pulley's data came is cut.
                let orders = if copy == ROPES[3].0 { 1 } else { 2 };
                for up in [true, false].into_iter().take(orders) {
                    let mut y = Yard::default();
                    for (i, block) in was.into_iter().enumerate() {
                        y.blocks.insert([0, 10 - i as i32, 0], block);
                    }
                    y.clone_over(copy, length, up);
                    y.turn();
                    assert_eq!(y.column(0), copy, "over {was:?}, up {up}");
                    assert_eq!((&y.broke[..], &y.told[..]), (&[][..], &[][..]));
                    y.turn();
                    assert_eq!(y.column(0), copy);
                }
            }
        }
    }

    #[test]
    fn a_pulley_keeps_no_rope_its_data_does_not_name_or_that_is_not_all_there() {
        // A bare pulley over a hung one, and data over a pulley whose rope went.
        let mut y = yard();
        y.clone_over(BARE, 0, true);
        y.turn();
        assert_eq!((y.column(0), y.broke.len()), (BARE, 0));
        for length in [0, 6] {
            let mut y = yard();
            y.put(0, 8, AIR);
            y.load_data(length);
            y.turn();
            assert_eq!(y.column(0), BARE, "{length} named");
        }
        // Shorter or longer than what hangs there.
        for length in [0, 3, 5, 7, 300] {
            let mut y = yard();
            y.put(0, 10, AIR);
            y.put(0, 10, PULLEY);
            y.load_data(length);
            y.turn();
            assert_eq!(y.column(0), BARE, "{length} named");
        }
        // The pulley alone, over one that hangs another rope just as long.
        let mut y = yard();
        y.put(0, 10, OTHER_PULLEY);
        y.load_data(6);
        y.turn();
        assert_eq!(y.column(0)[1..], BARE[1..]);
        // Only the rope it names: what hung under it goes.
        let mut y = yard();
        y.put(0, 7, MAGNET);
        y.load_data(3);
        y.turn();
        assert_eq!(y.column(0), ROPES[0].0);
        assert_eq!(y.broke.len(), 3);
    }

    #[test]
    fn a_cloned_rope_cut_in_the_same_turn_breaks() {
        let (short, length) = ROPES[0];
        for (was, named, copy, length, low) in [(HUNG, 6, short, length, 7), (short, 3, HUNG, 6, 4)]
        {
            for cut in low..=10 {
                for mended in [false, true] {
                    let mut y = yard();
                    y.clone_over(was, named, true);
                    y.turn();
                    y.clone_over(copy, length, true);
                    let at_cut = y.blocks[&[0, cut, 0]];
                    y.put(0, cut, AIR);
                    if mended {
                        y.put(0, cut, at_cut);
                    }
                    y.turn();
                    let mut left = if cut == 10 { [AIR; 7] } else { BARE };
                    left[10 - cut as usize] = if mended { at_cut } else { AIR };
                    assert_eq!(y.column(0), left, "cut at {cut}, mended {mended}");
                    assert_eq!(y.told.contains(&[0, 10, 0]), cut != 10);
                }
            }
        }
        // What was loaded one turn says nothing in the next.
        let mut y = yard();
        y.clone_over(HUNG, 6, true);
        y.turn();
        y.put(0, 10, AIR);
        y.put(0, 10, PULLEY);
        y.turn();
        assert_eq!(y.column(0), BARE);
    }

    #[test]
    fn a_rope_with_data_loaded_over_itself_stays() {
        let mut y = yard();
        for at in 4..=9 {
            let was = y.blocks[&[0, at, 0]];
            y.write([0, at, 0], BARRIER, true);
            y.put(0, at, was);
        }
        y.load(0, &[], PULLEY);
        y.turn();
        assert_eq!((y.column(0), y.broke.len()), (HUNG, 0));
    }

    #[test]
    fn a_pulley_replaced_or_mined_and_placed_again_loses_its_rope() {
        for over in [AIR, MAGNET, OTHER_PULLEY, BARRIER] {
            let mut y = yard();
            y.load(0, &[], over);
            y.turn();
            assert_eq!(y.column(0)[1..], BARE[1..], "{over} put in its place");
        }
        let mut y = yard();
        y.put(0, 10, AIR);
        y.put(0, 10, PULLEY);
        y.turn();
        assert_eq!(y.column(0), BARE);
        assert_eq!(y.told, [[0; 3]; 0], "it never had that rope");
    }

    #[test]
    fn a_loose_rope_that_stands_ends_its_run() {
        let mut y = yard();
        y.stuck = Some([0, 8, 0]);
        y.put(0, 6, AIR);
        y.turn();
        assert_eq!(y.column(0), [PULLEY, ROPE, ROPE, AIR, AIR, AIR, AIR]);
        assert!(!y.told.contains(&[0, 10, 0]));
        // Forgotten: the next turn leaves it.
        y.turn();
        assert_eq!(y.column(0)[2], ROPE);
    }

    #[test]
    fn a_rope_that_stands_ends_the_break() {
        let mut c = column(4..=9, 7);
        c.stuck = Some(6);
        break_rope(&mut c, [0, 7, 0]);
        assert_eq!(c.ropes, HashSet::from([4, 5, 6]));
    }

    #[test]
    fn a_broken_pulley_breaks_the_rope_under_it_and_no_other() {
        let mut c = column(4..=9, i32::MIN);
        break_hanging(&mut c, [0, 10, 0]);
        assert_eq!(c.broke, [9, 8, 7, 6, 5, 4]);
        // A gap under it: that rope isn't its own.
        let mut c = column(4..=8, i32::MIN);
        break_hanging(&mut c, [0, 10, 0]);
        assert!(c.broke.is_empty() && c.told.is_empty());
    }

    #[test]
    fn a_rope_moved_or_only_wetted_breaks_nothing() {
        let (dry, wet) = (Some(false), Some(true));
        // Another block, or air or water in its place; another rope just as wet.
        assert!(rope_breaks(false, dry, None));
        assert!(rope_breaks(false, wet, None));
        assert!(rope_breaks(false, dry, dry));
        assert!(rope_breaks(false, None, wet));
        // Wetted or dried, even by a block put in its place; moved.
        assert!(!rope_breaks(false, dry, wet));
        assert!(!rope_breaks(false, wet, dry));
        assert!(!rope_breaks(true, dry, None));
        assert!(pulley_breaks(false));
        assert!(!pulley_breaks(true), "only turned");
    }

    #[test]
    fn its_rope_is_its_own_pair_wet_or_dry_up_to_the_first_other_cell() {
        // Own rope, wet rope, own magnet under a pulley: three long whatever water they hold.
        let column = ["rope", "wet_rope", "magnet", "stone"];
        let own = |i: i32| {
            matches!(
                column.get(i as usize - 1),
                Some(&("rope" | "wet_rope" | "magnet"))
            )
        };
        assert_eq!(rope_length(384, own), 3);
        // Another pulley's rope ends it where it hangs, even with own rope below it.
        let mixed = ["rope", "foreign_rope", "rope", "magnet"];
        let own = |i: i32| matches!(mixed.get(i as usize - 1), Some(&("rope" | "magnet")));
        assert_eq!(rope_length(384, own), 1);
        // Nothing of its own: no rope; all of it: the longest rope Create allows.
        assert_eq!(rope_length(384, |_| false), 0);
        assert_eq!(rope_length(384, |_| true), 384);
    }

    #[test]
    fn a_foreign_segment_is_its_anchor_taken_or_refused_as_any_block() {
        // A pulley at y 10, one of its own ropes at y 9, another pulley's magnet at y 8: the
        // structure starts at y 8 under a rope one long.
        let initial = rope_length(384, |i| i == 1);
        let anchor = [0, 10 - initial - 1, 0];
        assert_eq!((initial, anchor), (1, [0, 8, 0]));
        // The movement rules move it (with what holds on to it) ...
        let movable = |p: [i32; 3]| match p {
            [0, 8, 0] => stone(5),
            _ => None,
        };
        assert_eq!(gather(anchor, initial, movable), Ok(vec![([0, 0, 0], 5)]));
        // ... or refuse it, as Create's rope and magnet (`PushReaction.BLOCK`): nothing moves.
        let fixed = |p: [i32; 3]| match p {
            [0, 8, 0] => Some(Found {
                movable: false,
                ..stone(5).unwrap()
            }),
            _ => None,
        };
        assert_eq!(
            gather(anchor, initial, fixed),
            Err(Refused::Unmovable([0, 8, 0]))
        );
    }
}
