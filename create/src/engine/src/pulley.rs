//! Create's rope pulley (`PulleyBlockEntity`, `PulleyContraption`, `LinearActuatorBlockEntity`):
//! the structure under its rope moves down and up at the pulley's speed, `speed / 512` blocks a
//! tick, and goes back into the world at a whole block where it stops, with rope and a magnet
//! between it and the pulley.

use crate::contraption::{Found, Reach, Refused, gather_from_loaded};
use std::collections::HashSet;

/// `kinetics.maxRopeLength`.
pub const MAX_ROPE_LENGTH: i32 = 384;

/// `PulleyBlockEntity.assemble`'s scan: how many cells under the pulley, from the one right
/// below it, are its own rope or magnet (`own(i)`, `i` blocks down), up to [`MAX_ROPE_LENGTH`].
/// The first cell that isn't ends it, another pulley's rope or magnet too: that cell is the
/// structure's anchor, taken or refused by the movement rules as any other block
/// (`ChainPulleyBlockEntity.assemble` scans only its own pair, as Create's only Create's).
pub fn rope_length(own: impl Fn(i32) -> bool) -> i32 {
    (1..=MAX_ROPE_LENGTH).take_while(|&i| own(i)).count() as i32
}

/// `PulleyBlockEntity.getExtensionRange`: the rope reaches no lower than the build limit.
pub fn extension_range(y: i32, min_y: i32) -> i32 {
    MAX_ROPE_LENGTH.min((y - 1) - min_y).max(0)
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
    gather_loaded(anchor, initial, |_| Reach::Loaded, at)
}

/// [`gather`] with `chunk` saying whether a cell's chunk is loaded.
pub fn gather_loaded(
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
    Ok(gather_from_loaded(anchor, anchor, rope, chunk, at)?.0)
}

/// `getOrCreateColliders`: the blocks of a structure with no block of it next to them in a
/// direction (`up` true: above), the ones that meet the world first moving that way.
pub fn colliders(blocks: &[([i32; 3], u32)], up: bool) -> Vec<[i32; 3]> {
    let set: HashSet<[i32; 3]> = blocks.iter().map(|(p, _)| *p).collect();
    let dy = if up { 1 } else { -1 };
    blocks
        .iter()
        .map(|(p, _)| *p)
        .filter(|p| !set.contains(&[p[0], p[1] + dy, p[2]]))
        .collect()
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
            down: colliders(&blocks, false),
            up: colliders(&blocks, true),
            blocks,
            waiting: false,
            stalled: false,
            limit: None,
            family: None,
        }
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

    /// `toPosition`: the world y of its anchor's row at `offset`.
    pub fn base(&self, offset: f32) -> f32 {
        (self.anchor[1] + self.initial) as f32 - offset
    }

    /// Where its anchor is when it stops at whole offset `grid`.
    pub fn placed_at(&self, grid: i32) -> [i32; 3] {
        [
            self.anchor[0],
            self.anchor[1] + self.initial - grid,
            self.anchor[2],
        ]
    }

    /// Whether the structure at `offset` overlaps a world cell that isn't free
    /// (`ContraptionCollider.collideBlocks`), its leading blocks the way it moves.
    pub fn collides(
        &self,
        offset: f32,
        down: bool,
        free: &impl Fn([i32; 3], [i32; 3]) -> bool,
    ) -> bool {
        let base = self.base(offset);
        let leading = if down { &self.down } else { &self.up };
        leading.iter().any(|l| {
            let y0 = base + l[1] as f32;
            let cell = if down {
                y0.floor() as i32
            } else {
                (y0 + 1.0).ceil() as i32 - 1
            };
            !free([self.anchor[0] + l[0], cell, self.anchor[2] + l[2]], *l)
        })
    }

    /// One tick (`LinearActuatorBlockEntity.tick` while running). `free` says whether a world
    /// cell lets the structure's block (its offset from the anchor) through; `grab` whether an empty rope's magnet takes the block
    /// at a cell (`isMovementNecessary`, not brittle). `pulley` is the pulley's position.
    pub fn step(
        &mut self,
        rpm: f32,
        pulley: [i32; 3],
        free: impl Fn([i32; 3], [i32; 3]) -> bool,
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
            && self.collides(new, speed > 0.0, &free)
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
/// Java breaks it for a pulley a structure takes (`isMoving`) too, but there
/// `Contraption.movePulley` took its rope before it. The port's structures leave the rope
/// standing, so a moved pulley leaves it alone.
pub fn pulley_breaks(moving: bool, same_block: bool) -> bool {
    !moving && !same_block
}

/// The level as a breaking rope reads and changes it.
pub trait RopeColumn {
    /// Whether a rope or magnet of any pulley is at `pos` (`instanceof RopeBlockBase`).
    fn is_rope(&self, pos: [i32; 3]) -> bool;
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

/// The cells [`break_rope`] (or [`break_hanging`], of a pulley) would break of what hangs at
/// `gone` now, for one that breaks them later: a rope hung there since isn't its own.
pub fn hanging(is_rope: impl Fn([i32; 3]) -> bool, gone: [i32; 3], pulley: bool) -> Vec<[i32; 3]> {
    let run = |step: fn([i32; 3]) -> [i32; 3]| {
        std::iter::successors(Some(step(gone)), move |p| Some(step(*p))).take_while(|p| is_rope(*p))
    };
    let mut cells: Vec<_> = run(below).collect();
    if !pulley {
        cells.extend(run(above));
        cells.extend(is_rope(gone).then_some(gone));
    }
    cells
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sequenced_limit_holds_the_rope() {
        let mut p = Pulley::new([0, 5, 0], 2, 50, Vec::new());
        p.limit = Some(0.6);
        // 256 RPM: 0.49 a tick, then what is left, then nothing.
        let free = |_: [i32; 3], _: [i32; 3]| true;
        assert_eq!(p.step(256.0, [0, 10, 0], free, |_| false), Step::Move(0.49));
        let Step::Move(v) = p.step(256.0, [0, 10, 0], free, |_| false) else {
            panic!()
        };
        assert!((v - 0.11).abs() < 1e-5);
        assert_eq!(p.step(256.0, [0, 10, 0], free, |_| false), Step::Move(0.0));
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
        assert_eq!(extension_range(100, -64), 163);
        assert_eq!(extension_range(400, -64), 384);
        assert_eq!(extension_range(-64, -64), 0);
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
        assert_eq!(colliders(&got, false), vec![[0, 0, 0], [1, 0, 0]]);
    }

    #[test]
    fn it_extends_until_the_floor_and_stops_at_a_whole_block() {
        // A pulley at y 10, a stone hanging at y 9 (no rope yet), the floor at y 4: it falls
        // 0.125 a tick at 64 rpm and stops resting on the floor, its anchor at y 5.
        let pulley = [0, 10, 0];
        let mut p = Pulley::new([0, 9, 0], 0, extension_range(10, -64), vec![([0, 0, 0], 1)]);
        let free = |c: [i32; 3], _: [i32; 3]| c[1] > 4;
        let mut ticks = 0;
        let stop = loop {
            ticks += 1;
            match p.step(64.0, pulley, free, |_| false) {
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
        let range = extension_range(-60, -64);
        assert_eq!(range, 3);
        let mut p = Pulley::new([0, -61, 0], 0, range, vec![([0, 0, 0], 1)]);
        let stop = loop {
            if let Step::Stop(at) = p.step(256.0, pulley, |_, _| true, |_| false) {
                break at;
            }
        };
        assert_eq!(stop, 3);
        // Going up from offset 2: back to 0, the structure under the pulley.
        let mut up = Pulley::new([0, -63, 0], 2, range, vec![([0, 0, 0], 1)]);
        let stop = loop {
            if let Step::Stop(at) = up.step(-128.0, pulley, |_, _| true, |_| false) {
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
            match p.step(64.0, pulley, |_, _| true, grab) {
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

    impl RopeColumn for Column {
        fn is_rope(&self, p: [i32; 3]) -> bool {
            self.ropes.contains(&p[1])
        }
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

    #[test]
    fn what_hangs_is_what_would_break() {
        for (gone, pulley) in [(10, true), (9, false), (7, false), (4, false)] {
            for left in [gone, i32::MIN] {
                let mut c = column(4..=9, left);
                let mut cells: Vec<_> = hanging(|p| c.is_rope(p), [0, gone, 0], pulley)
                    .iter()
                    .map(|p| p[1])
                    .collect();
                if pulley {
                    break_hanging(&mut c, [0, gone, 0]);
                } else {
                    break_rope(&mut c, [0, gone, 0]);
                }
                cells.sort_unstable();
                c.broke.sort_unstable();
                assert_eq!(cells, c.broke, "{gone} left {left}");
            }
        }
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
        assert!(pulley_breaks(false, false));
        assert!(!pulley_breaks(false, true), "only turned");
        assert!(!pulley_breaks(true, false), "taken by a structure");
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
        assert_eq!(rope_length(own), 3);
        // Another pulley's rope ends it where it hangs, even with own rope below it.
        let mixed = ["rope", "foreign_rope", "rope", "magnet"];
        let own = |i: i32| matches!(mixed.get(i as usize - 1), Some(&("rope" | "magnet")));
        assert_eq!(rope_length(own), 1);
        // Nothing of its own: no rope; all of it: the longest rope Create allows.
        assert_eq!(rope_length(|_| false), 0);
        assert_eq!(rope_length(|_| true), MAX_ROPE_LENGTH);
    }

    #[test]
    fn a_foreign_segment_is_its_anchor_taken_or_refused_as_any_block() {
        // A pulley at y 10, one of its own ropes at y 9, another pulley's magnet at y 8: the
        // structure starts at y 8 under a rope one long.
        let initial = rope_length(|i| i == 1);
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
