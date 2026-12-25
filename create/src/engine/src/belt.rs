//! Create's mechanical belt (`BeltBlock`, `BeltBlockEntity`, `BeltHelper`, `BeltInventory`):
//! a chain of segments from a start to an end pulley, turning as one, and the items on it as a
//! plain list on its controller (the start), moved each tick only while the belt turns and holds
//! items.

use crate::kinetics::{Axis, Dir};
use crate::name::Name;

/// World operations used by `BeltBlock.onRemove`'s synchronous chain destruction.
/// Replacing a segment must report its block change to the engine before returning.
pub trait BreakWorld {
    /// Take neighbour positions queued by the engine's `BeltBlock.onRemove` translation.
    fn take_breaks(&mut self) -> Vec<[i32; 3]>;
    /// The live belt segment still at `pos`, or `None` when `pos` no longer holds a belt
    /// (`BeltBlock.onRemove` checks the live state and derives its pulley and axis from it).
    fn segment(&self, pos: [i32; 3]) -> Option<Segment>;
    /// Write the shaft or air replacement, including the normal block-change notification.
    fn replace(&mut self, broken: crate::world::BeltBreak);
}

/// Complete `BeltBlock.onRemove`: `world.setBlock` runs the next segment's removal
/// before returning, so every descendant is replaced before the next sibling.
/// Both game glue and standalone drivers must use this entry before settling belts.
pub fn break_cascade(world: &mut impl BreakWorld) {
    for pos in world.take_breaks() {
        let Some(seg) = world.segment(pos) else {
            continue;
        };
        world.replace(crate::world::BeltBreak {
            pos,
            shaft: seg.has_pulley().then(|| seg.rotation_axis()),
        });
        break_cascade(world);
    }
}

/// `BeltSlope`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slope {
    Horizontal,
    Upward,
    Downward,
    Vertical,
    Sideways,
}

/// `BeltPart`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Start,
    Middle,
    End,
    Pulley,
}

impl Slope {
    /// Its state value.
    pub fn name(self) -> &'static str {
        match self {
            Slope::Horizontal => "horizontal",
            Slope::Upward => "upward",
            Slope::Downward => "downward",
            Slope::Vertical => "vertical",
            Slope::Sideways => "sideways",
        }
    }
}

impl Part {
    /// Its state value.
    pub fn name(self) -> &'static str {
        match self {
            Part::Start => "start",
            Part::Middle => "middle",
            Part::End => "end",
            Part::Pulley => "pulley",
        }
    }
}

/// One belt block's state: `horizontal_facing`, `slope`, `part`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Segment {
    pub facing: Dir,
    pub slope: Slope,
    pub part: Part,
}

impl Segment {
    /// Reads a belt state's properties (None for a state that isn't one).
    pub fn read<'a>(props: impl Iterator<Item = (&'a str, &'a str)>) -> Option<Segment> {
        let (mut facing, mut slope, mut part) = (None, None, None);
        for (k, v) in props {
            match k {
                "facing" => {
                    facing = match v {
                        "north" => Some(Dir::North),
                        "south" => Some(Dir::South),
                        "west" => Some(Dir::West),
                        "east" => Some(Dir::East),
                        _ => None,
                    }
                }
                "slope" => {
                    slope = match v {
                        "horizontal" => Some(Slope::Horizontal),
                        "upward" => Some(Slope::Upward),
                        "downward" => Some(Slope::Downward),
                        "vertical" => Some(Slope::Vertical),
                        "sideways" => Some(Slope::Sideways),
                        _ => None,
                    }
                }
                "part" => {
                    part = match v {
                        "start" => Some(Part::Start),
                        "middle" => Some(Part::Middle),
                        "end" => Some(Part::End),
                        "pulley" => Some(Part::Pulley),
                        _ => None,
                    }
                }
                _ => {}
            }
        }
        Some(Segment {
            facing: facing?,
            slope: slope?,
            part: part?,
        })
    }

    /// `BeltBlock.nextSegmentPosition`: the next segment along the chain (or the one before).
    pub fn next(&self, pos: [i32; 3], forward: bool) -> Option<[i32; 3]> {
        let offset = if forward { 1 } else { -1 };
        if self.part == Part::End && forward || self.part == Part::Start && !forward {
            return None;
        }
        let [x, y, z] = self.vector();
        Some([
            pos[0] + x * offset,
            pos[1] + y * offset,
            pos[2] + z * offset,
        ])
    }

    /// `BeltHelper.getBeltVector`: from one segment to the next toward the end.
    pub fn vector(&self) -> [i32; 3] {
        if self.slope == Slope::Vertical {
            return [0, if self.facing.positive() { 1 } else { -1 }, 0];
        }
        let n = self.facing.offset();
        let up = match self.slope {
            Slope::Upward => 1,
            Slope::Downward => -1,
            _ => 0,
        };
        [n[0], up, n[2]]
    }

    /// `BeltSlicer.hoveringEnd`: a click at `hit` (from the block's centre) on a start or end
    /// segment is on its outer half.
    pub fn hovering_end(&self, hit: [f64; 3]) -> bool {
        if !matches!(self.part, Part::Start | Part::End) {
            return false;
        }
        let v = self.vector();
        let dot: f64 = (0..3).map(|i| hit[i] * f64::from(v[i])).sum();
        (dot > 0.0) == (self.part == Part::End)
    }

    /// `BeltSlicer.beltStatesCompatible`: a belt `other` may join this one end to end.
    pub fn compatible(&self, other: &Segment) -> bool {
        match self.slope {
            Slope::Upward | Slope::Downward => {
                let flipped = if self.slope == Slope::Upward {
                    Slope::Downward
                } else {
                    Slope::Upward
                };
                if other.slope == flipped {
                    return self.facing == other.facing.opposite();
                }
                other.slope == self.slope && self.facing == other.facing
            }
            _ => other.slope == self.slope && other.facing.axis() == self.facing.axis(),
        }
    }

    /// `BeltSlicer.flipBelt`: the same segment seen from the other end.
    pub fn flipped(&self) -> Segment {
        Segment {
            facing: self.facing.opposite(),
            slope: match self.slope {
                Slope::Upward => Slope::Downward,
                Slope::Downward => Slope::Upward,
                s => s,
            },
            part: match self.part {
                Part::End => Part::Start,
                Part::Start => Part::End,
                p => p,
            },
        }
    }

    /// `BeltBlock.transform` (BeltBlock.java:633-725; `rotate` :616): the segment after `turns` quarter turns about `axis`
    /// (`StructureTransform.rotation.ordinal()`, [`crate::contraption::clockwise_turns`]).
    /// About the vertical it is `BeltBlock.rotate`, about a level axis `transformInner`.
    pub fn turned(self, axis: Axis, turns: u8) -> Segment {
        use crate::wrench::clockwise;
        let ccw = |d: Dir| (0..3).fold(d, |d, _| clockwise(d, Axis::Y));
        let mut s = self;
        if axis == Axis::Y {
            let facing = (0..turns).fold(s.facing, |d, _| clockwise(d, Axis::Y));
            if s.slope == Slope::Vertical && facing.positive() != s.facing.positive() {
                s.part = match s.part {
                    Part::Start => Part::End,
                    Part::End => Part::Start,
                    p => p,
                };
            }
            s.facing = facing;
            return s;
        }
        let flip = |slope| match slope {
            Slope::Upward => Slope::Downward,
            Slope::Downward => Slope::Upward,
            s => s,
        };
        if !matches!(s.slope, Slope::Upward | Slope::Downward) {
            for _ in 0..turns {
                let d = s.facing;
                let along = d.axis() == axis;
                (s.facing, s.slope) = match s.slope {
                    Slope::Vertical if along => (ccw(d), Slope::Sideways),
                    Slope::Vertical if d.axis() == Axis::Z => (d.opposite(), Slope::Horizontal),
                    Slope::Vertical => (d, Slope::Horizontal),
                    Slope::Sideways if along => (d, Slope::Horizontal),
                    Slope::Sideways => (ccw(d), Slope::Vertical),
                    // Horizontal.
                    _ if along => (d, Slope::Sideways),
                    _ if d.axis() == Axis::Z => (d, Slope::Vertical),
                    _ => (d.opposite(), Slope::Vertical),
                };
            }
        } else if s.facing.axis() != axis {
            for _ in 0..turns {
                let downward = s.slope == Slope::Downward;
                if s.facing.positive() ^ downward ^ (s.facing.axis() == Axis::Z) {
                    s.slope = flip(s.slope);
                } else {
                    s.facing = s.facing.opposite();
                }
            }
        } else if turns == 2 {
            s.slope = flip(s.slope);
        }
        s
    }

    /// `BeltBlock.getRotationAxis`.
    pub fn rotation_axis(&self) -> Axis {
        if self.slope == Slope::Sideways {
            return Axis::Y;
        }
        // getClockWise of a horizontal facing: the other horizontal axis.
        match self.facing.axis() {
            Axis::X => Axis::Z,
            _ => Axis::X,
        }
    }

    /// `BeltBlockEntity.hasPulley`: every part but the middle has a shaft through it.
    pub fn has_pulley(&self) -> bool {
        self.part != Part::Middle
    }

    /// `BeltBlock.canTransportObjects`.
    pub fn transports(&self) -> bool {
        !matches!(self.slope, Slope::Vertical | Slope::Sideways)
    }

    fn verticality(&self) -> i32 {
        match self.slope {
            Slope::Downward => -1,
            Slope::Upward => 1,
            _ => 0,
        }
    }
}

/// The backward and forward chain walk limit (`BeltBlock.java:416-473, 559-594`).
pub const MAX_CHAIN_LENGTH: usize = 1000;

/// How far outside the receiving segment a belt-to-belt hand-over places an item.
pub const HANDOFF_EXTRA: f32 = 0.26;

/// `BeltBlock.initBelt`'s search for the controller: back along the chain from `pos`.
/// None when the chain is broken or too long.
pub fn controller_of(
    pos: [i32; 3],
    segment_at: impl Fn([i32; 3]) -> Option<Segment>,
) -> Option<[i32; 3]> {
    let mut current = pos;
    for _ in 0..MAX_CHAIN_LENGTH {
        let s = segment_at(current)?;
        match s.next(current, false) {
            None => return Some(current),
            Some(p) => current = p,
        }
    }
    None
}

/// `BeltBlock.getBeltChain`: the segments from the controller to the end.
pub fn chain(
    controller: [i32; 3],
    segment_at: impl Fn([i32; 3]) -> Option<Segment>,
) -> Vec<[i32; 3]> {
    let mut out = Vec::new();
    let mut current = Some(controller);
    while let Some(p) = current {
        if out.len() >= MAX_CHAIN_LENGTH {
            break;
        }
        let Some(s) = segment_at(p) else { break };
        out.push(p);
        current = s.next(p, true);
    }
    out
}

/// `BeltHelper.getPositionForOffset` from the controller's segment.
/// With the controller inside [`crate::sane::place`] and chain lengths and item positions
/// bounded by [`MAX_CHAIN_LENGTH`] (`BeltBlock.java:563`), belt offsets cannot overflow `i32`.
pub fn position_for_offset(
    controller: [i32; 3],
    c: &Segment,
    length: i32,
    offset: i32,
) -> [i32; 3] {
    let [x, _, z] = c.facing.offset();
    [
        controller[0] + offset * x,
        controller[1] + offset.clamp(0, (length - 1).max(0)) * c.verticality(),
        controller[2] + offset * z,
    ]
}

/// `BeltHelper.getVectorForOffset`: the point on the belt `offset` blocks from its start.
pub fn vector_for_offset(controller: [i32; 3], c: &Segment, length: i32, offset: f32) -> [f64; 3] {
    let mut vertical = c.verticality() as f32;
    if offset < 0.5 {
        vertical = 0.0;
    }
    vertical *= offset.min(length as f32 - 0.5) - 0.5;
    let n = c.facing.offset();
    let horizontal = if c.slope == Slope::Vertical {
        [0.0, 0.0]
    } else {
        [n[0] as f32 * (offset - 0.5), n[2] as f32 * (offset - 0.5)]
    };
    [
        f64::from(controller[0]) + 0.5 + f64::from(horizontal[0]),
        f64::from(controller[1]) + 0.5 + f64::from(vertical),
        f64::from(controller[2]) + 0.5 + f64::from(horizontal[1]),
    ]
}

/// `BeltBlockEntity.getBeltMovementSpeed`: blocks a tick.
pub fn movement_speed(rpm: f32) -> f32 {
    rpm / 480.0
}

/// `getDirectionAwareBeltMovementSpeed`: positive moves items from the start to the end.
pub fn direction_aware_speed(rpm: f32, facing: Dir) -> f32 {
    let mut offset = if facing.positive() { 1.0 } else { -1.0 };
    if facing.axis() == Axis::X {
        offset = -offset;
    }
    movement_speed(rpm) * offset
}

/// `getMovementFacing`: the horizontal way items go.
pub fn movement_facing(rpm: f32, facing: Dir) -> Dir {
    let axis = facing.axis();
    let negative = (movement_speed(rpm) < 0.0) ^ (axis == Axis::X);
    Dir::from_axis(axis, !negative)
}

/// `getMovementDirection(true, true)` (`getBeltChainDirection`) of the segment `c` turning at
/// `rpm`: the way items go along it, up or down its slope; none while it stands still.
pub fn chain_direction(rpm: f32, c: &Segment) -> [i32; 3] {
    if rpm == 0.0 {
        return [0; 3];
    }
    let axis = c.facing.axis();
    let mut movement = Dir::from_axis(axis, axis != Axis::X);
    if rpm < 0.0 {
        movement = movement.opposite();
    }
    let o = movement.offset();
    if c.slope == Slope::Horizontal {
        return o;
    }
    let up = c.slope
        == if movement == c.facing {
            Slope::Upward
        } else {
            Slope::Downward
        };
    [o[0], if up { 1 } else { -1 }, o[2]]
}

/// `BeltInventory.eject`: an item thrown off the belt whose controller `c` at `controller`
/// heads a chain `length` long turning at `rpm`, from `position` along it. Where it starts
/// and its motion: along the chain at least an eighth of a block a tick, and an eighth up.
pub fn eject(
    controller: [i32; 3],
    c: &Segment,
    length: i32,
    rpm: f32,
    position: f32,
) -> ([f64; 3], [f64; 3]) {
    let d = chain_direction(rpm, c).map(f64::from);
    let speed = f64::from(movement_speed(rpm).abs().max(1.0 / 8.0));
    let motion = [d[0] * speed, d[1] * speed + 1.0 / 8.0, d[2] * speed];
    let len = motion.iter().map(|v| v * v).sum::<f64>().sqrt();
    let at = vector_for_offset(controller, c, length, position);
    let at = [0, 1, 2].map(|a| at[a] + motion[a] / len * 0.001);
    ([at[0], at[1] + 6.0 / 16.0, at[2]], motion)
}

/// `BeltMovementHandler.transportEntity` up to the lock: the belt turns at least 1 rpm and the
/// entity is on top (more than a quarter block above it). Mobs are slowed from here on
/// (`:92`), before the off-centre return (`:116`) that stops the belt moving them.
pub fn passenger_locked(seg: &Segment, pos: [i32; 3], feet: [f64; 3], rpm: f32) -> bool {
    seg.transports() && rpm.abs() >= 1.0 && feet[1] - 0.25 >= f64::from(pos[1])
}

/// `BeltMovementHandler.transportEntity` for an entity standing on the belt segment `seg` at
/// `pos` (feet at `feet`), the belt turning at `rpm`: its `movement` and whether it goes up or
/// down the slope. None when the belt leaves it be (too slow, the entity not on top or off to
/// the side). `steering`: a living entity walking itself, which is not pulled to the middle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Carry {
    /// `movement`: along the belt at its speed, up or down by as much on a slope, and toward
    /// the middle across it.
    pub movement: [f64; 3],
    /// `onSlope`.
    pub on_slope: bool,
    /// `movingUp`.
    pub up: bool,
    /// `movingDown`.
    pub down: bool,
}

/// What follows the moves (`:192-200`) once a belt is in or under the entity's block: it is set
/// `lift` straight up with no collision, and its motion becomes `velocity`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PastSlope {
    pub lift: f64,
    pub velocity: [f64; 3],
}

impl Carry {
    pub fn new(
        seg: &Segment,
        pos: [i32; 3],
        feet: [f64; 3],
        rpm: f32,
        steering: bool,
    ) -> Option<Self> {
        if !passenger_locked(seg, pos, feet, rpm) {
            return None;
        }
        let axis = seg.facing.axis();
        let speed = f64::from(movement_speed(rpm));
        // `movementDirection`: negative along x, positive along z.
        let along = if axis == Axis::X { -speed } else { speed };
        let mut m = if axis == Axis::X {
            [along, 0.0, 0.0]
        } else {
            [0.0, 0.0, along]
        };
        let diff_center = if axis == Axis::Z {
            f64::from(pos[0] as f32 + 0.5) - feet[0]
        } else {
            f64::from(pos[2] as f32 + 0.5) - feet[2]
        };
        if diff_center.abs() > 48.0 / 64.0 {
            return None;
        }
        let (on_slope, up, down) = slope_travel(seg, pos, feet, rpm);
        if up {
            m[1] = along.abs();
        }
        if down {
            m[1] = -along.abs();
        }
        if !steering {
            // `centering`: toward the middle across the belt.
            let pull = diff_center * speed.abs().min(f64::from(0.1_f32)) * 4.0;
            if axis == Axis::Z {
                m[0] += pull;
            } else {
                m[2] += pull;
            }
        }
        Some(Self {
            movement: m,
            on_slope,
            up,
            down,
        })
    }

    /// The entity's own (SELF) moves, in order (`:168-180`): up a slope it is first pressed down
    /// by at least 0.13, then moved across; down one it is moved across, then down.
    pub fn moves(&self) -> Vec<[f64; 3]> {
        let [x, y, z] = self.movement;
        if self.up {
            vec![[0.0, -y.abs().max(f64::from(0.13_f32)), 0.0], [x, 0.0, z]]
        } else if self.down {
            vec![[x, 0.0, z], [0.0, y, 0.0]]
        } else {
            vec![self.movement]
        }
    }

    /// After the moves, set on the ground (`:182`): `movedPastEndingSlope` on a slope while a
    /// belt is in the block of the entity's feet or the one below (`belt_under`). Not lifted
    /// going down.
    pub fn past_slope(&self, belt_under: bool) -> Option<PastSlope> {
        (self.on_slope && belt_under).then(|| PastSlope {
            lift: if self.down { 0.0 } else { self.movement[1] },
            velocity: self.movement,
        })
    }
}

/// [`Carry`]'s `movement`.
pub fn passenger_motion(
    seg: &Segment,
    pos: [i32; 3],
    feet: [f64; 3],
    rpm: f32,
    steering: bool,
) -> Option<[f64; 3]> {
    Carry::new(seg, pos, feet, rpm, steering).map(|c| c.movement)
}

/// Whether an entity with its feet at `feet` on the segment `seg` at `pos`, the belt turning at
/// `rpm`, is on its slope (the end's top half and the start's bottom half count as on it), and
/// whether it goes up or down it.
fn slope_travel(seg: &Segment, pos: [i32; 3], feet: [f64; 3], rpm: f32) -> (bool, bool, bool) {
    let axis = seg.facing.axis();
    let rel = feet[1] - f64::from(pos[1]);
    let top = 13.0 / 16.0;
    let sloped = seg.slope != Slope::Horizontal;
    let (high_end, low_end) = if seg.slope == Slope::Upward {
        (Part::End, Part::Start)
    } else {
        (Part::Start, Part::End)
    };
    let on_slope = sloped
        && (matches!(seg.part, Part::Middle | Part::Pulley)
            || seg.part == high_end && rel < top
            || seg.part == low_end && rel > top);
    // `movementFacing` from the sign of the speed alone.
    let movement_facing = Dir::from_axis(axis, rpm < 0.0);
    let with_facing = movement_facing == seg.facing;
    let mut down = on_slope
        && seg.slope
            == if with_facing {
                Slope::Downward
            } else {
                Slope::Upward
            };
    let mut up = on_slope
        && seg.slope
            == if with_facing {
                Slope::Upward
            } else {
                Slope::Downward
            };
    if axis == Axis::Z {
        std::mem::swap(&mut down, &mut up);
    }
    (on_slope, up, down)
}

/// Notes that an item stopped or started moving: clients draw it gliding, so they must hear when
/// that changes (Create resends a belt whose items changed, `notifyUpdate`).
fn set_stalled(item: &mut Item, stalled: bool, out: &mut Ticked) {
    if item.stalled != stalled {
        item.stalled = stalled;
        out.changed = true;
    }
}

/// `BeltBlockEntity.read/write`: persistent controller membership, independent of kinetics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedSegment {
    pub controller: [i32; 3],
    pub index: i32,
    pub length: i32,
}

// Processing uses item positions as signed segment offsets. A one-block margin covers
// hand-overs even when a flipped join rounds the mirrored position past the hand-over extent.
fn valid_item_position(position: f32) -> bool {
    (-1.0..=(MAX_CHAIN_LENGTH as f32 + 1.0)).contains(&position)
}

/// A stack on a belt (`TransportedItemStack`): how far along it is, sideways offset, angle, the
/// stack, and whether a machine holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub position: f32,
    pub side_offset: f32,
    pub angle: i32,
    pub item: Name,
    pub count: u8,
    pub locked: bool,
    pub inserted_at: i32,
    pub inserted_from: Option<Dir>,
    /// `processedBy` / `processingTime`: how far a fan's current has processed it.
    pub fan: crate::fan::Progress,
    /// `lockedExternally`: a mechanical arm reaching for it holds it still for a tick.
    pub held_externally: bool,
    /// `BeltInventory.toRemove` holds this stack: taken off the belt, but still in `items`
    /// until the inventory's next tick removes it. Membership is per inventory: an item that
    /// leaves for another belt (the slicer's transfer) is unmarked. Not saved.
    pub removing: bool,
    /// A belt funnel facing against the belt holds it at its entry (drawn standing still).
    pub at_funnel: bool,
    /// It didn't move last tick: queued behind another stack or held at the belt's end. Clients
    /// draw it gliding only while this is false, so they are told when it flips. Not saved.
    pub stalled: bool,
    /// The sequenced assembly it is in (its `SequencedAssembly` component): the only component
    /// a stack keeps on a belt.
    pub progress: Option<crate::sequenced::Progress>,
}

impl Item {
    /// TransportedItemStack.copy/getSimilar preserves the transported stack's motion
    /// and processing data, but starts a new stack without transient locks.
    pub fn processing_copy(&self) -> Self {
        let mut copy = self.clone();
        copy.locked = false;
        copy.at_funnel = false;
        copy.stalled = false;
        copy.removing = false;
        copy
    }

    /// `BeltDeployerCallbacks.activate`'s `left`: one less, its fan processing cleared, an
    /// emptied one too (`BeltInventory.tick` drops it at its next turn).
    pub fn left_of_one(&self) -> Self {
        let mut left = self.processing_copy();
        left.count = left.count.saturating_sub(1);
        left.fan.clear();
        left
    }

    /// `BeltPressingCallbacks.whenItemHeld`'s `left`: `copy()` does not copy `locked`.
    pub fn left_after_one(&self) -> Option<Self> {
        (self.count > 1).then(|| {
            let mut left = self.processing_copy();
            left.count -= 1;
            left
        })
    }

    /// `new TransportedItemStack(stack)`.
    pub fn new(item: impl Into<Name>, count: u8, angle: i32, upright: bool) -> Item {
        let angle = if upright { 180 } else { angle };
        let mut i = Item {
            position: 0.0,
            side_offset: 0.0,
            angle,
            item: item.into(),
            count,
            locked: false,
            inserted_at: 0,
            inserted_from: None,
            fan: Default::default(),
            held_externally: false,
            removing: false,
            at_funnel: false,
            stalled: false,
            progress: None,
        };
        i.side_offset = i.target_side_offset();
        i
    }

    /// `TransportedItemStack.read` (`ItemStack.parseOptional`): an emptied stack (`count == 0`,
    /// or saved as `minecraft:air`) reads back as empty (`minecraft:air`, count 0), never
    /// clamped up to 1.
    pub fn from_saved(
        item: impl Into<String>,
        count: i32,
        angle: i32,
        upright: bool,
        [position, side_offset]: [f32; 2],
    ) -> Item {
        let count = count.clamp(0, 255) as u8;
        let item = if count == 0 {
            String::from("minecraft:air")
        } else {
            item.into()
        };
        let count = if item == "minecraft:air" { 0 } else { count };
        let mut item = Item::new(
            item,
            count,
            angle.clamp(i32::from(i16::MIN), i32::from(i16::MAX)),
            upright,
        );
        if valid_item_position(position) {
            item.position = position;
        }
        if side_offset.is_finite() {
            item.side_offset = side_offset;
        }
        item
    }

    /// `getTargetSideOffset`.
    pub fn target_side_offset(&self) -> f32 {
        (self.angle - 180) as f32 / (360.0 * 3.0)
    }
}

/// Catnip's `AngleHelper.horizontalAngle`: south 0°, west 90°, north 180°, east 270°, the x
/// axis negated.
fn horizontal_angle(d: Dir) -> f32 {
    let y_rot = match d {
        Dir::South => 0.0,
        Dir::West => 90.0,
        Dir::North => 180.0,
        Dir::East => 270.0,
        _ => 0.0,
    };
    if d.axis() == Axis::X { -y_rot } else { y_rot }
}

/// The partial model `BeltRenderer` draws for a segment (`getBeltPartial`), by its partial
/// block's name, top half or `bottom`. A diagonal has one model, drawn in the bottom's pass (the
/// first, which `break`s), so it scrolls with the bottom's offset; None for its top.
pub fn partial(seg: &Segment, bottom: bool) -> Option<&'static str> {
    let diagonal = matches!(seg.slope, Slope::Upward | Slope::Downward);
    let (mut start, mut end) = (seg.part == Part::Start, seg.part == Part::End);
    if seg.slope == Slope::Downward || seg.slope == Slope::Vertical && seg.facing.positive() {
        std::mem::swap(&mut start, &mut end);
    }
    Some(match (diagonal, bottom, start, end) {
        (true, false, ..) => return None,
        (true, true, true, _) => "create:part_belt_diagonal_start",
        (true, true, _, true) => "create:part_belt_diagonal_end",
        (true, true, ..) => "create:part_belt_diagonal_middle",
        (false, true, true, _) => "create:part_belt_start_bottom",
        (false, true, _, true) => "create:part_belt_end_bottom",
        (false, true, ..) => "create:part_belt_middle_bottom",
        (false, false, true, _) => "create:part_belt_start",
        (false, false, _, true) => "create:part_belt_end",
        (false, false, ..) => "create:part_belt_middle",
    })
}

/// Every cased segment's model file (`BeltGenerator`).
pub const CASING_MODELS: [&str; 12] = [
    "create:block/belt_casing/diagonal_end",
    "create:block/belt_casing/diagonal_middle",
    "create:block/belt_casing/diagonal_pulley",
    "create:block/belt_casing/diagonal_start",
    "create:block/belt_casing/horizontal_end",
    "create:block/belt_casing/horizontal_middle",
    "create:block/belt_casing/horizontal_pulley",
    "create:block/belt_casing/horizontal_start",
    "create:block/belt_casing/sideways_end",
    "create:block/belt_casing/sideways_middle",
    "create:block/belt_casing/sideways_pulley",
    "create:block/belt_casing/sideways_start",
];

/// The covers over a cased horizontal belt with a block on it (`BeltModel`): andesite or brass,
/// along x or z.
pub const COVER_MODELS: [&str; 4] = [
    "create:block/belt_cover/andesite_belt_cover_x",
    "create:block/belt_cover/andesite_belt_cover_z",
    "create:block/belt_cover/brass_belt_cover_x",
    "create:block/belt_cover/brass_belt_cover_z",
];

/// `BeltGenerator` for a cased segment: its model file and the variant's x and y turns (in
/// degrees, as a block state variant turns its model).
pub fn casing_model(seg: &Segment) -> (&'static str, i32, i32) {
    let downward = seg.slope == Slope::Downward;
    let diagonal = downward || seg.slope == Slope::Upward;
    let vertical = seg.slope == Slope::Vertical;
    let sideways = seg.slope == Slope::Sideways;
    let negative = !seg.facing.positive();
    let mut part = seg.part;
    if (vertical && negative || downward || sideways && negative)
        && !matches!(part, Part::Middle | Part::Pulley)
    {
        part = if part == Part::End {
            Part::Start
        } else {
            Part::End
        };
    }
    let slope = if diagonal {
        "diagonal_"
    } else if vertical || sideways {
        "sideways_"
    } else {
        "horizontal_"
    };
    let part = part.name();
    let name = CASING_MODELS
        .iter()
        .copied()
        .find(|m| {
            m.strip_prefix("create:block/belt_casing/")
                .and_then(|m| m.strip_prefix(slope))
                == Some(part)
        })
        .unwrap_or(CASING_MODELS[5]);
    let x = if vertical {
        90
    } else if sideways && negative {
        180
    } else {
        0
    };
    let y_rot = match seg.facing {
        Dir::South => 0,
        Dir::West => 90,
        Dir::North => 180,
        Dir::East => 270,
        _ => 0,
    };
    let y =
        y_rot + if seg.slope == Slope::Upward { 180 } else { 0 } + if vertical { 90 } else { 0 };
    (name, x, y % 360)
}

/// The sprite the casing models are textured with (`BeltModel`'s `SPRITE_SHIFT` original): a
/// casing drawn with another sprite has these faces' sprite swapped.
pub const CASING_SPRITE: &str = "create:block/belt/brass_belt_casing";

/// What a belt segment may be cased in (`BeltBlockEntity.CasingType`, and an addon's casing that
/// extends it): the casing block, whose particles show when the casing comes off; the item that
/// cases a belt when used on it; the sprite drawn in place of [`CASING_SPRITE`]; and the cover
/// models over a covered horizontal segment along x and z (`BeltModel`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CasingMaterial {
    pub block: &'static str,
    pub item: &'static str,
    pub sprite: &'static str,
    pub cover_x: &'static str,
    pub cover_z: &'static str,
}

/// `CasingType.ANDESITE`: the brass casing's models with the andesite sprite.
pub const ANDESITE_CASING: CasingMaterial = CasingMaterial {
    block: "create:andesite_casing",
    item: "create:andesite_casing",
    sprite: "create:block/belt/andesite_belt_casing",
    cover_x: COVER_MODELS[0],
    cover_z: COVER_MODELS[1],
};

/// `CasingType.BRASS`: the casing models as they are.
pub const BRASS_CASING: CasingMaterial = CasingMaterial {
    block: "create:brass_casing",
    item: "create:brass_casing",
    sprite: CASING_SPRITE,
    cover_x: COVER_MODELS[2],
    cover_z: COVER_MODELS[3],
};

/// Create's own casings by the name a segment's block entity keeps for them (lower case, as
/// saves before addon casings have it).
const STOCK_CASINGS: [(&str, CasingMaterial); 2] =
    [("andesite", ANDESITE_CASING), ("brass", BRASS_CASING)];

/// What a segment's saved casing names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedCasing<'a> {
    /// No casing (`CasingType.NONE`): an empty name or `none`.
    None,
    /// A casing this game knows.
    Known(CasingMaterial),
    /// A name no casing of this game has, kept as it is: an addon's that isn't here now. It
    /// isn't taken for any other casing, and is drawn as Create's brass casing model without a
    /// cover ([`casing_draw_saved`]).
    Unknown(&'a str),
}

/// What the saved casing name `saved` is: `andesite` or `brass` (in any case, as
/// `CasingType`'s names), nothing, or an addon's casing block id, which `addon` finds.
pub fn saved_casing<'a>(
    saved: &'a str,
    addon: impl Fn(&str) -> Option<CasingMaterial>,
) -> SavedCasing<'a> {
    if saved.is_empty() || saved.eq_ignore_ascii_case("none") {
        return SavedCasing::None;
    }
    if let Some((_, m)) = STOCK_CASINGS
        .iter()
        .find(|(name, _)| saved.eq_ignore_ascii_case(name))
    {
        return SavedCasing::Known(*m);
    }
    match addon(saved) {
        Some(m) if m.block == saved => SavedCasing::Known(m),
        _ => SavedCasing::Unknown(saved),
    }
}

/// The name a segment's block entity keeps for casing `m`: `andesite` or `brass` for Create's,
/// as older saves have them, and the casing block's namespaced id for an addon's.
pub fn saved_name(m: &CasingMaterial) -> &'static str {
    STOCK_CASINGS
        .iter()
        .find(|(_, s)| s == m)
        .map_or(m.block, |(name, _)| name)
}

/// The block whose particles show where the saved casing comes off
/// (`levelEvent(PARTICLES_DESTROY_BLOCK)`): its casing block, or for an unknown name the name
/// itself, which the game may or may not know as a block.
pub fn casing_block<'a>(saved: &SavedCasing<'a>) -> Option<&'a str> {
    match saved {
        SavedCasing::None => None,
        SavedCasing::Known(m) => Some(m.block),
        SavedCasing::Unknown(id) => Some(id),
    }
}

/// `BeltBlock.useItemOn`: the casing that `item` puts on a belt, Create's first, then the addons'
/// in `addons`.
pub fn casing_for_item(item: &str, addons: &[CasingMaterial]) -> Option<CasingMaterial> {
    STOCK_CASINGS
        .iter()
        .map(|(_, m)| m)
        .chain(addons)
        .find(|m| m.item == item)
        .copied()
}

/// How a cased segment's casing is drawn (`BeltModel.getQuads`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CasingDraw {
    /// The casing model file and its variant's x and y turns ([`casing_model`]).
    pub model: (&'static str, i32, i32),
    /// The sprite drawn in place of [`CASING_SPRITE`] on its faces; none for brass.
    pub sprite: Option<&'static str>,
    /// The cover drawn over a covered horizontal segment, along its axis.
    pub cover: Option<&'static str>,
}

/// `BeltModel.getQuads` for segment `seg` cased in `m`, `covered` while a block stands on it
/// (`BeltBlockEntity.covered`, kept apart from the casing): the casing model, its sprite
/// swapped for `m`'s, and the cover along the segment's axis on a horizontal one.
pub fn casing_draw(seg: &Segment, m: &CasingMaterial, covered: bool) -> CasingDraw {
    let cover = (covered && seg.slope == Slope::Horizontal).then(|| {
        if seg.facing.axis() == Axis::X {
            m.cover_x
        } else {
            m.cover_z
        }
    });
    CasingDraw {
        model: casing_model(seg),
        sprite: (m.sprite != CASING_SPRITE).then_some(m.sprite),
        cover,
    }
}

/// `BeltModel.getQuads` for a cased segment `seg` whose saved casing is `saved`, `covered` while
/// a block stands on it: a known casing draws as [`casing_draw`]; no casing name and an unknown
/// one draw Create's brass casing model as it is, with no sprite swapped and no cover, as Java
/// draws a `casing=true` belt whose casing is `NONE` or unreadable.
pub fn casing_draw_saved(seg: &Segment, saved: &SavedCasing<'_>, covered: bool) -> CasingDraw {
    match saved {
        SavedCasing::Known(m) => casing_draw(seg, m, covered),
        SavedCasing::None | SavedCasing::Unknown(_) => casing_draw(seg, &BRASS_CASING, false),
    }
}

/// The model file of a belt partial (`getBeltPartial`), by its partial block's name.
pub fn partial_model(partial: &str) -> Option<&'static str> {
    Some(match partial {
        "create:part_belt_diagonal_start" => "create:block/belt/diagonal_start",
        "create:part_belt_diagonal_end" => "create:block/belt/diagonal_end",
        "create:part_belt_diagonal_middle" => "create:block/belt/diagonal_middle",
        "create:part_belt_start_bottom" => "create:block/belt/start_bottom",
        "create:part_belt_end_bottom" => "create:block/belt/end_bottom",
        "create:part_belt_middle_bottom" => "create:block/belt/middle_bottom",
        "create:part_belt_start" => "create:block/belt/start",
        "create:part_belt_end" => "create:block/belt/end",
        "create:part_belt_middle" => "create:block/belt/middle",
        _ => return None,
    })
}

/// Every belt partial's model file.
pub const PARTIAL_MODELS: [&str; 9] = [
    "create:block/belt/diagonal_start",
    "create:block/belt/diagonal_end",
    "create:block/belt/diagonal_middle",
    "create:block/belt/start_bottom",
    "create:block/belt/end_bottom",
    "create:block/belt/middle_bottom",
    "create:block/belt/start",
    "create:block/belt/end",
    "create:block/belt/middle",
];

/// `BeltRenderer.getSpriteShiftEntry`: the sprite a segment's partial is textured with and the
/// scrolling one drawn in its place, for an undyed belt or one dyed `color` (a `DyeColor` name).
pub fn sprite_shift(seg: &Segment, color: Option<&str>, bottom: bool) -> (&'static str, String) {
    let diagonal = matches!(seg.slope, Slope::Upward | Slope::Downward);
    let source = if diagonal {
        "create:block/belt_diagonal"
    } else if bottom {
        "create:block/belt_offset"
    } else {
        "create:block/belt"
    };
    let target = match (color, diagonal) {
        (Some(c), true) => format!("create:block/belt/{c}_diagonal_scroll"),
        (Some(c), false) => format!("create:block/belt/{c}_scroll"),
        (None, true) => "create:block/belt_diagonal_scroll".to_owned(),
        (None, false) => "create:block/belt_scroll".to_owned(),
    };
    (source, target)
}

/// `BeltRenderer`'s UV scroll of a segment's partial turning at `speed` (its rpm) at render
/// time `tick` (client ticks and the partial tick), in units of the scrolling sprite's height
/// (twice the belt sprite's): None when it is drawn with its own sprite (still and undyed).
pub fn scroll(seg: &Segment, speed: f32, dyed: bool, tick: f64, bottom: bool) -> Option<f32> {
    if speed == 0.0 && !dyed {
        return None;
    }
    let downward = seg.slope == Slope::Downward;
    let diagonal = downward || seg.slope == Slope::Upward;
    let sideways = seg.slope == Slope::Sideways;
    let along_x = seg.facing.axis() == Axis::X;
    let step = if seg.facing.positive() { 1.0 } else { -1.0 };
    let time = tick * step;
    let mut speed = f64::from(speed);
    if diagonal && (downward ^ along_x)
        || !sideways && !diagonal && along_x
        || sideways && !seg.facing.positive()
    {
        speed = -speed;
    }
    let mult = if diagonal { 3.0 / 8.0 } else { 0.5 };
    let s = speed * time / (31.5 * 16.0) + if bottom { 0.5 } else { 0.0 };
    Some(((s - s.floor()) * mult) as f32)
}

/// `BeltRenderer`'s turn of a segment's partials, in block units.
pub fn segment_pose(seg: &Segment) -> crate::math::Mat4 {
    use crate::math::{Mat4, Vec3};
    let upward = seg.slope == Slope::Upward;
    let downward = seg.slope == Slope::Downward;
    let sideways = seg.slope == Slope::Sideways;
    let diagonal = upward || downward;
    let y = horizontal_angle(seg.facing)
        + if upward { 180.0 } else { 0.0 }
        + if sideways { 270.0 } else { 0.0 };
    let z: f32 = if sideways { 90.0 } else { 0.0 };
    let x: f32 = if !diagonal && seg.slope != Slope::Horizontal {
        90.0
    } else {
        0.0
    };
    Mat4::from_translation(Vec3::splat(0.5))
        * Mat4::from_rotation_y(y.to_radians())
        * Mat4::from_rotation_z(z.to_radians())
        * Mat4::from_rotation_x(x.to_radians())
        * Mat4::from_translation(Vec3::splat(-0.5))
}

/// `BeltRenderer`'s pulley (`AllPartialModels.BELT_PULLEY`) turned to its shaft's direction
/// (up for a sideways belt, else the facing's clockwise side), in block units.
pub fn pulley_pose(seg: &Segment) -> crate::math::Mat4 {
    use crate::math::{Mat4, Vec3};
    let axis = seg.rotation_axis();
    let mut m = Mat4::from_translation(Vec3::splat(0.5));
    if axis == Axis::X {
        m *= Mat4::from_rotation_y(90f32.to_radians());
    }
    if axis == Axis::Y {
        m *= Mat4::from_rotation_x(90f32.to_radians());
    }
    m * Mat4::from_rotation_x(90f32.to_radians()) * Mat4::from_translation(Vec3::splat(-0.5))
}

/// Where `BeltRenderer.renderItem` puts an item, from the controller block's corner: its point
/// on the belt (`beltStartOffset` + `offsetVec` + side offset), and on a slope the 45° tilt
/// about `tilt_axis` (x, or z for a belt along x).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub at: crate::math::Vec3,
    pub tilt: f32,
    pub tilt_axis: Axis,
}

pub fn item_place(c: &Segment, length: i32, position: f32, side_offset: f32) -> Place {
    use crate::math::Vec3;
    let n = c.facing.offset();
    let dir = Vec3::new(n[0] as f32, n[1] as f32, n[2] as f32);
    let start = -dir * 0.5 + Vec3::new(0.5, 15.0 / 16.0, 0.5);
    let verticality = c.verticality() as f32;
    let vertical = if position < 0.5 {
        0.0
    } else {
        verticality * (position.min(length as f32 - 0.5) - 0.5)
    };
    let mut at = start + dir * position + Vec3::new(0.0, vertical, 0.0);
    // alongX: the side offset runs across the belt.
    let clockwise_x = c.facing.axis() == Axis::Z;
    let side = if clockwise_x {
        side_offset
    } else {
        -side_offset
    };
    at += if clockwise_x {
        Vec3::new(side, 0.0, 0.0)
    } else {
        Vec3::new(0.0, 0.0, side)
    };
    let on_slope =
        c.slope != Slope::Horizontal && position.clamp(0.5, length as f32 - 0.5) == position;
    let tilt_forward =
        ((c.slope == Slope::Downward) ^ c.facing.positive()) == (c.facing.axis() == Axis::Z);
    let tilt: f32 = if !on_slope {
        0.0
    } else if tilt_forward {
        -45.0
    } else {
        45.0
    };
    if on_slope {
        // translate(0, slopeOffset, 0) after the tilt: up the tilted frame.
        at += crate::math::Quat::from_axis_angle(
            if c.facing.axis() == Axis::X {
                Vec3::Z
            } else {
                Vec3::X
            },
            tilt.to_radians(),
        ) * Vec3::new(0.0, 1.0 / 8.0, 0.0);
    }
    Place {
        at,
        tilt,
        tilt_axis: if c.facing.axis() == Axis::X {
            Axis::Z
        } else {
            Axis::X
        },
    }
}

/// `BeltRenderer.renderItem`'s copies of a stack under its point, without the item's own turn:
/// each copy turned 10° (flat items) and lifted, laid flat (flat items) or nudged by
/// `new Random(angle)` (block items), at half size; a package (`PackageItem.isPackage`, a block
/// item) lifted 4 px at one and a half times its size, never nudged.
pub fn item_copies(
    count: u32,
    block_item: bool,
    angle: i32,
    package: bool,
) -> Vec<crate::math::Mat4> {
    use crate::math::{Mat4, Vec3};
    let copies = crate::depot::copies(count);
    let mut rng = crate::depot::JavaRandom::new(i64::from(angle));
    let mut acc = Mat4::IDENTITY;
    let mut out = Vec::new();
    for i in 0..copies {
        let mut m = acc;
        if !block_item {
            m *= Mat4::from_translation(Vec3::new(0.0, -0.09375, 0.0))
                * Mat4::from_rotation_x(90f32.to_radians());
        } else if !package {
            let (dx, dz) = (rng.next_float(), rng.next_float());
            m *= Mat4::from_translation(Vec3::new(
                dx * 0.0625 * i as f32,
                0.0,
                dz * 0.0625 * i as f32,
            ));
        }
        if package {
            m *= Mat4::from_translation(Vec3::new(0.0, 0.25, 0.0));
            out.push(m * Mat4::from_scale(Vec3::splat(1.5)));
        } else {
            out.push(m * Mat4::from_scale(Vec3::splat(0.5)));
        }
        if !block_item {
            acc *= Mat4::from_rotation_y(10f32.to_radians());
        }
        acc *= Mat4::from_translation(Vec3::new(
            0.0,
            if block_item { 1.0 / 64.0 } else { 1.0 / 16.0 },
            0.0,
        ));
    }
    out
}

/// How an item at `position` moves, in blocks a second, on a belt moving `speed` blocks a tick
/// (direction aware): along the belt, and up or down on its slope.
pub fn item_velocity(c: &Segment, length: i32, position: f32, speed: f32) -> crate::math::Vec3 {
    let n = c.facing.offset();
    let per_second = speed * 20.0;
    let vertical = if (0.5..length as f32 - 0.5).contains(&position) {
        c.verticality() as f32
    } else {
        0.0
    };
    crate::math::Vec3::new(n[0] as f32, vertical, n[2] as f32) * per_second
}

/// What lies past the belt's end (`BeltInventory.Ending`), with the margin items stop short of
/// it by. `Option<Ending>` is Java's `UNRESOLVED`: the end was not looked at because the item
/// did not reach it this tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Eject,
    Insert,
    Blocked,
}

impl Ending {
    fn margin(self) -> f32 {
        match self {
            Ending::Eject => 0.0,
            Ending::Insert => 0.25,
            Ending::Blocked => 0.45,
        }
    }
}

/// `BeltTunnelInteractionHandler.flapTunnelsAndCheckIfStuck`: whether an item entering a tunnel
/// segment may continue, must stop just before it (`stuckAtTunnel`), or wait where it is (a
/// synchronizing brass tunnel holding its turn, or a full andesite side output).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TunnelStep {
    Pass,
    /// `stuckAtTunnel`: clamped to `currentSegment + (positive ? .99 : .01)`.
    Stuck,
    /// Held where it is without clamping (`!canTakeItems()` or full andesite output).
    Hold,
}

/// Whether `block`'s block entity has a `BeltProcessingBehaviour`, working what lies on the belt
/// segment or depot two below it: the press's `PressingBehaviour`, the deployer's and the
/// spout's.
pub fn processes_below(block: crate::Block) -> bool {
    use crate::Block;
    matches!(
        block,
        Block::MechanicalPress | Block::Deployer | Block::Spout
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProcessorSide {
    Above,
    Below,
}

impl ProcessorSide {
    pub fn position(self, [east, height, south]: [i32; 3]) -> Option<[i32; 3]> {
        let offset = match self {
            Self::Above => 2,
            Self::Below => -1,
        };
        Some([east, height.checked_add(offset)?, south])
    }
}

/// `BeltProcessingBehaviour.isBlocked`: whether the block `above` a processing space (a belt
/// segment or a depot), which `collides` says has a collision shape, keeps the machine two above
/// the space from a stack arriving there. A funnel never does (`AbstractFunnelBlock.isFunnel`).
/// `BeltInventory` and `DepotBehaviour.tick` ask it before `handleReceivedItem`, not for a held
/// stack.
pub fn processing_blocked(above: Option<crate::Block>, collides: impl FnOnce() -> bool) -> bool {
    if above.is_some_and(crate::funnel::is_funnel) {
        return false;
    }
    collides()
}

/// What a machine over a segment does with an item (`BeltProcessingBehaviour.ProcessingResult`),
/// or what it turned it into (`TransportedResult`: the item is replaced by `held`, put back
/// just before the segment's centre to be asked again as it arrives, and `outputs` in its
/// place). Create's machines leave at most one stack `held`; another mod's that leaves more than
/// one belt item counts leaves each piece there.
#[derive(Clone, Debug, PartialEq)]
pub enum Process {
    Pass,
    Hold,
    Remove,
    Convert { held: Vec<Item>, outputs: Vec<Item> },
}

/// The belt's stacks as they stand while a machine over it is asked, partway through the tick:
/// those already moved, those still to move, and those waiting to go on. Java's machine asks the
/// live `BeltInventory`, so `canInsertAt` from its callback sees these and the stack asked.
pub struct Live<'a> {
    moved: &'a [Item],
    rest: &'a [Item],
    queued: &'a [Item],
    positive: bool,
}

impl Live<'_> {
    /// The stacks as an inventory, `asked` among them, to check an insert against.
    pub fn inventory(&self, asked: &Item) -> Inventory {
        Inventory {
            items: self
                .moved
                .iter()
                .chain(std::iter::once(asked))
                .chain(self.rest)
                .cloned()
                .collect(),
            positive: self.positive,
            to_insert: self.queued.to_vec(),
        }
    }
}

/// The belt's surroundings as its inventory asks them.
pub trait Surroundings {
    /// `resolveEnding`.
    fn ending(&mut self) -> Ending;
    /// `DirectBeltInputBehaviour.handleInsertion` into what lies past the end, from the way the
    /// belt moves: what is left of `item` (its count), or None when nothing there takes items.
    fn insert(&mut self, item: &Item) -> Option<u8>;
    /// Whether a machine above segment `segment` would act, and what it does:
    /// `handleReceivedItem` (not `locked`) or `handleHeldItem` (`locked`). None when there is no
    /// machine there, or something blocks it (`isBlocked`, received only). `live` is the rest of
    /// the belt as it stands.
    fn process(
        &mut self,
        segment: i32,
        item: &mut Item,
        locked: bool,
        live: &Live<'_>,
    ) -> Option<Process>;
    /// `BeltTunnelInteractionHandler.flapTunnelsAndCheckIfStuck`: `item` enters segment
    /// `segment` (-1 past the start); a tunnel over it may take some of it or stop it.
    fn tunnel(&mut self, segment: i32, item: &mut Item) -> TunnelStep {
        let _ = (segment, item);
        TunnelStep::Pass
    }
    /// The belt funnel over segment `segment` (any offset along the belt's line), with the way
    /// the belt moves; None when there is none.
    fn funnel(&mut self, segment: i32) -> Option<(crate::funnel::OnBelt, Dir)> {
        let _ = segment;
        None
    }
    /// The funnel over `segment` inserts `item` into the inventory behind it
    /// (`InvManipulationBehaviour.insert`): the count left, None when it has no inventory or
    /// takes nothing (the client never inserts).
    fn funnel_insert(&mut self, segment: i32, item: &Item) -> Option<u8> {
        let _ = (segment, item);
        None
    }
}

/// What a tick did that the game must act on.
#[derive(Debug, Default, PartialEq)]
pub struct Ticked {
    /// The items changed in a way clients must see (`notifyUpdate`).
    pub changed: bool,
    /// Persisted inventory changed, including transport without a client notification.
    pub saved_changed: bool,
    /// All that changed of it is where the items are ([`Inventory::moved_from`]).
    pub only_moved: bool,
    /// Items thrown off the end (`eject`).
    pub ejected: Vec<Item>,
    /// Segments that give another stack (`stack_at`) or take one from above again since items
    /// moved; those `changed` by anything else are not told here.
    pub passed: Vec<i32>,
}

impl Ticked {
    /// `item` moved here from `from`, the belt moving its items to the end (`positive`) or the
    /// start, `behind` the one after it.
    fn moved(&mut self, item: &Item, from: f32, positive: bool, behind: Option<&Item>) {
        if item.position == from {
            return;
        }
        let (left, entered) = (segment_at(from), segment_at(item.position));
        if left != entered {
            self.passed.push(entered);
            // The stack behind is now the first in the segment left.
            if behind.is_some_and(|b| segment_at(b.position) == left) {
                self.passed.push(left);
            }
        }
        if item.inserted_from == Some(Dir::Up) {
            let middle = item.inserted_at as f32 + 0.5;
            if blocks(from, middle, positive) && !blocks(item.position, middle, positive) {
                self.passed.push(item.inserted_at);
            }
        }
    }
}

/// The segment whose `getStackAtOffset` finds an item at `position`.
fn segment_at(position: f32) -> i32 {
    position.ceil() as i32 - 1
}

/// `isBlocking`: an item put on at `at` is still within a block of there at `position`.
fn blocks(position: f32, at: f32, positive: bool) -> bool {
    if positive {
        position <= at + 1.0
    } else {
        position >= at - 1.0
    }
}

/// `BeltInventory`: the items, furthest along first in the way the belt moves.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inventory {
    pub items: Vec<Item>,
    pub positive: bool,
    to_insert: Vec<Item>,
}

impl Inventory {
    /// An inventory read back from a save.
    pub fn from_saved(items: Vec<Item>, positive: bool) -> Inventory {
        Inventory {
            items,
            positive,
            to_insert: Vec::new(),
        }
    }

    /// `new BeltInventory(be)`: the inventory a controller that has just become one gets
    /// (`BeltSlicer` sets `inventory = null`, so `getInventory` makes a fresh one). Its
    /// `beltMovementPositive` is false until a tick turns it, and these items are already on
    /// the belt.
    pub fn fresh(items: Vec<Item>) -> Inventory {
        Inventory::from_saved(items, false)
    }

    /// `BeltInventory.ejectAll`: every transported item leaves the belt. Items still waiting to
    /// be inserted are not among them (Java leaves them in the dropped inventory).
    pub fn eject_all(&mut self) -> Vec<Item> {
        std::mem::take(&mut self.items)
    }

    /// `BeltInventory.addItem` for each: on the belt from its next tick.
    pub fn add_all(&mut self, items: impl IntoIterator<Item = Item>) {
        self.to_insert.extend(items);
    }

    /// What a save keeps (`BeltInventory.write`): the items, those still waiting to go on
    /// inserted, and those marked `toRemove` gone.
    pub fn to_save(&self) -> Inventory {
        let mut copy = self.transported();
        copy.items.retain(|s| !s.removing);
        copy
    }

    /// The stacks a belt slicer moves (`getTransportedItems()`, the ones marked `toRemove`
    /// included), with those still waiting to go on inserted.
    pub fn transported(&self) -> Inventory {
        let mut copy = self.clone();
        for i in std::mem::take(&mut copy.to_insert) {
            copy.insert(i);
        }
        copy
    }

    /// Equality of the fields persisted by the belt inventory codec. Queued insertions and
    /// removals participate as in Java's `BeltInventory.write`, and so does an item's fan
    /// processing (`FanProcessingType` / `FanProcessingTime`); client caches do not.
    pub fn saved_eq(&self, other: &Self) -> bool {
        self.eq_but(other, |a, b| {
            a.position == b.position && a.side_offset == b.side_offset && a.angle == b.angle
        })
    }

    /// [`Self::saved_eq`], wherever on the belt the items are.
    pub fn moved_from(&self, other: &Self) -> bool {
        self.eq_but(other, |_, _| true)
    }

    fn eq_but(&self, other: &Self, places: impl Fn(&Item, &Item) -> bool) -> bool {
        let pending = |i: &Self| !i.to_insert.is_empty() || i.items.iter().any(|s| s.removing);
        if pending(self) || pending(other) {
            return self.to_save().eq_but(&other.to_save(), places);
        }
        let (a, b) = (self, other);
        a.positive == b.positive
            && a.items.len() == b.items.len()
            && a.items.iter().zip(&b.items).all(|(a, b)| {
                places(a, b)
                    && a.item == b.item
                    && a.count == b.count
                    && a.locked == b.locked
                    && a.inserted_at == b.inserted_at
                    && a.inserted_from == b.inserted_from
                    && a.progress == b.progress
                    && a.fan == b.fan
            })
    }

    /// Whether it has anything to move or insert.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.to_insert.is_empty()
    }

    /// `addItem`: inserted at the start of the next tick.
    pub fn add(&mut self, item: Item) {
        self.to_insert.push(item);
    }

    fn insert(&mut self, item: Item) {
        // TransportedItemStack.compareTo: further along sorts first.
        let index = self
            .items
            .iter()
            .position(|s| (s.position < item.position) == self.positive)
            .unwrap_or(self.items.len());
        self.items.insert(index, item);
    }

    /// `canInsertAtFromSide`: no item just put on segment `segment` from `side` is still in
    /// the way. `movement` is the belt's movement facing.
    pub fn can_insert_at_from_side(&self, segment: i32, side: Dir, movement: Dir) -> bool {
        self.can_insert_with(&Inventory::default(), segment, side, movement)
    }

    /// `canInsertAtFromSide` with `queued`'s stacks waiting to go on as well: the stacks put on
    /// a belt while its turn runs, kept apart from it until the turn ends.
    pub fn can_insert_with(
        &self,
        queued: &Inventory,
        segment: i32,
        side: Dir,
        movement: Dir,
    ) -> bool {
        let mut at = segment as f32;
        if movement == side.opposite() {
            return false;
        }
        if movement != side {
            at += 0.5;
        } else if !self.positive {
            at += 1.0;
        }
        let blocking = |s: &Item| {
            s.inserted_at == segment
                && s.inserted_from == Some(side)
                && blocks(s.position, at, self.positive)
        };
        !self
            .items
            .iter()
            .chain(&self.to_insert)
            .chain(&queued.items)
            .chain(&queued.to_insert)
            .any(blocking)
    }

    /// Takes `other`'s stacks in: its items onto the belt where they stand, and those waiting to
    /// go on still waiting (`addItem`).
    pub fn absorb(&mut self, other: Inventory) {
        for item in other.items {
            self.insert(item);
        }
        self.to_insert.extend(other.to_insert);
    }

    /// `applyToEachWithin` taking every item within `max` of `position` off the belt (a player's
    /// empty hand, `BeltBlock.useItemOn`): the stacks are returned for the caller, and each one
    /// left on the belt is emptied where it stands (`placeItemBackInInventory` fills the very
    /// stack) and only marked `toRemove` — it stays in `items`, blocking inserts, until the
    /// inventory's next tick removes it.
    pub fn take_within(&mut self, position: f32, max: f32) -> Vec<Item> {
        let mut taken = Vec::new();
        for s in &mut self.items {
            if s.removing || (position - s.position).abs() >= max {
                continue;
            }
            taken.push(s.clone());
            s.item = "minecraft:air".into();
            s.count = 0;
            s.removing = true;
        }
        taken
    }

    /// `getStackAtOffset`: the first item within segment `offset` (`offset < position <= offset
    /// + 1`), skipping one already marked `toRemove`.
    pub fn stack_at(&self, offset: i32) -> Option<&Item> {
        let (min, max) = (offset as f32, offset as f32 + 1.0);
        self.items
            .iter()
            .find(|s| !s.removing && s.position <= max && s.position > min)
    }

    /// `ItemHandlerBeltSegment.extractItem`: up to `amount` of the stack at segment `offset`
    /// splits off (the item's stack shrinks in place; `simulate` leaves it untouched); one it
    /// empties is only marked `toRemove`. None when the request is for zero or no stack is at
    /// the segment (`ItemHandlerBeltSegment.java:51-67`). What was taken, and its name.
    pub fn extract_at(&mut self, offset: i32, amount: u8, simulate: bool) -> Option<(String, u8)> {
        if amount == 0 {
            return None;
        }
        let (min, max) = (offset as f32, offset as f32 + 1.0);
        let within = |s: &Item| !s.removing && s.position <= max && s.position > min;
        let i = self.items.iter().position(within)?;
        let name = self.items[i].item.clone();
        let taken = amount.min(self.items[i].count);
        if simulate {
            return Some((name.into(), taken));
        }
        let s = &mut self.items[i];
        s.count -= taken;
        if s.count == 0 {
            s.item = "minecraft:air".into();
            s.removing = true;
        }
        Some((name.into(), taken))
    }

    /// `applyToEachWithin`: `f` processes each item within `max` of `position`; one it converts
    /// is only marked `toRemove` (it stays in `items` until the next tick's top), its held
    /// output put back at the segment's middle and its outputs where it was, all on the belt
    /// from the next tick. True when anything changed.
    pub fn apply_within(
        &mut self,
        position: f32,
        max: f32,
        mut f: impl FnMut(&mut Item) -> Process,
    ) -> bool {
        let mut dirty = false;
        let mut i = 0;
        while i < self.items.len() {
            if self.items[i].removing || (position - self.items[i].position).abs() >= max {
                i += 1;
                continue;
            }
            match f(&mut self.items[i]) {
                Process::Convert { held, outputs } => {
                    dirty = true;
                    self.items[i].removing = true;
                    let nudge = if self.positive {
                        1.0 / 512.0
                    } else {
                        -1.0 / 512.0
                    };
                    for mut h in held {
                        h.position = position.trunc() + 0.5 - nudge;
                        self.to_insert.push(h);
                    }
                    self.to_insert.extend(outputs);
                    i += 1;
                }
                _ => i += 1,
            }
        }
        dirty
    }

    /// `BeltInventory.tick`'s nonzero-speed direction update. On an empty inventory
    /// this is the whole observable server tick: no surroundings are consulted.
    pub(crate) fn update_direction(&mut self, speed: f32) -> bool {
        if speed == 0.0 || self.positive == (speed > 0.0) {
            return false;
        }
        self.positive = !self.positive;
        self.items.reverse();
        true
    }

    /// `BeltInventory.tick` on the server for a belt of `length` turning at `speed` (direction
    /// aware, blocks a tick); `horizontal` whether machines over it may process.
    pub fn tick(
        &mut self,
        length: i32,
        speed: f32,
        horizontal: bool,
        world: &mut impl Surroundings,
    ) -> Ticked {
        // BeltInventory.write already includes pending insertions and excludes removals;
        // flushing them on a stopped belt doesn't change what is saved.
        let before = (speed != 0.0 && !self.is_empty()).then(|| self.clone());
        let positive = self.positive;
        let mut out = self.tick_items(length, speed, horizontal, world);
        out.saved_changed = self.positive != positive
            || before.as_ref().is_some_and(|before| !self.saved_eq(before));
        out.only_moved = out.saved_changed && before.is_some_and(|before| self.moved_from(&before));
        out
    }

    fn tick_items(
        &mut self,
        length: i32,
        speed: f32,
        horizontal: bool,
        world: &mut impl Surroundings,
    ) -> Ticked {
        let mut out = Ticked::default();
        // Added/removed items from previous cycle (`BeltInventory.tick`'s top): the queued
        // insertions go on, the stacks marked `toRemove` leave, both before the speed check.
        if !self.to_insert.is_empty() || self.items.iter().any(|s| s.removing) {
            for item in std::mem::take(&mut self.to_insert) {
                self.insert(item);
            }
            self.items.retain(|s| !s.removing);
            out.changed = true;
        }
        if speed == 0.0 {
            return out;
        }
        out.changed |= self.update_direction(speed);
        let positive = self.positive;
        let spacing = 1.0;
        let mut ending: Option<Ending> = None;
        let mut front: Option<f32> = None;
        // BeltInventory.tick retains currentItem after iterator.remove(); only an item
        // already empty at entry clears it. Keep ownership through every exit path so
        // processing, funnels, insertion and ejection all leave their final position.
        let mut rest = std::mem::take(&mut self.items).into_iter();
        while let Some(mut item) = rest.next() {
            if item.count == 0 {
                front = None;
                out.passed
                    .extend([segment_at(item.position), item.inserted_at]);
                continue;
            }
            let from = item.position;
            let keep = (|| {
                // Held still for a tick by a mechanical arm reaching for it (`lockedExternally`).
                if item.held_externally {
                    item.held_externally = false;
                    return true;
                }
                let mut movement = speed;
                let mut no_movement = false;
                let current = item.position;
                if let Some(f) = front {
                    let diff = f - current;
                    if diff.abs() <= spacing {
                        no_movement = true;
                    }
                    movement = if positive {
                        movement.min(diff - spacing)
                    } else {
                        movement.max(diff + spacing)
                    };
                }
                let mut to_end = if positive {
                    length as f32 - current
                } else {
                    -current
                };
                if to_end.abs() < movement.abs() + 1.0 {
                    let e = *ending.get_or_insert_with(|| world.ending());
                    to_end += if positive { -e.margin() } else { e.margin() };
                }
                let limited = if positive {
                    movement.min(to_end)
                } else {
                    movement.max(to_end)
                };
                let next = current + limited;

                if horizontal {
                    match self.process(
                        &mut item,
                        next,
                        no_movement,
                        world,
                        &mut out,
                        rest.as_slice(),
                    ) {
                        Step::Removed => return false,
                        Step::Replaced => return false,
                        Step::Held => {
                            let still = current == item.position;
                            set_stalled(&mut item, still, &mut out);
                            return true;
                        }
                        Step::Free => {}
                    }
                }
                // Belt funnels: a funnel over a segment the item reaches takes what it can of it.
                match self.funnels(&mut item, next, length, world, &mut out) {
                    FunnelStep::Held => {
                        return true;
                    }
                    FunnelStep::Free => {}
                }
                if no_movement {
                    set_stalled(&mut item, true, &mut out);
                    return true;
                }
                // Belt tunnels, when the item enters another segment.
                let mut upcoming = next as i32;
                if !positive && next == 0.0 {
                    upcoming = -1;
                }
                let current_segment = current as i32;
                if current_segment != upcoming {
                    let before = item.count;
                    let step = world.tunnel(upcoming, &mut item);
                    if item.count != before {
                        out.changed = true;
                    }
                    match step {
                        TunnelStep::Stuck => {
                            // `BeltTunnelInteractionHandler.flapTunnelsAndCheckIfStuck` (:42)
                            item.position =
                                current_segment as f32 + if positive { 0.99 } else { 0.01 };
                            let still = current == item.position;
                            set_stalled(&mut item, still, &mut out);
                            return true;
                        }
                        TunnelStep::Hold => {
                            set_stalled(&mut item, true, &mut out);
                            return true;
                        }
                        TunnelStep::Pass => {}
                    }
                }
                // Held at the end the move is a float's rounding away from none: what counts is
                // whether the position changes.
                let still = item.position + limited == item.position;
                set_stalled(&mut item, still, &mut out);
                let item = &mut item;
                item.position += limited;
                let to_middle = item.target_side_offset() - item.side_offset;
                item.side_offset +=
                    (to_middle * limited.abs() * 6.0).clamp(-to_middle.abs(), to_middle.abs());
                if limited == movement {
                    return true;
                }
                // The end is reached. An unresolved ending leaves the item where the limited
                // movement put it, as Java's `Ending.UNRESOLVED` matches none of its branches
                // (an item already past the end slides back to it and stops there).
                match ending {
                    None => {}
                    Some(Ending::Insert) => {
                        let Some(left) = world.insert(item) else {
                            return true;
                        };
                        if left == item.count {
                            return true;
                        }
                        out.changed = true;
                        if left == 0 {
                            return false;
                        }
                        item.count = left;
                    }
                    Some(Ending::Blocked) => {}
                    Some(Ending::Eject) => {
                        out.ejected.push(item.clone());
                        out.changed = true;
                        return false;
                    }
                }
                true
            })();
            front = Some(item.position);
            out.moved(&item, from, positive, rest.as_slice().first());
            if keep {
                self.items.push(item);
            }
        }
        out
    }

    /// The belt as it stands partway through the tick, `rest` still to move.
    fn live<'a>(&'a self, rest: &'a [Item]) -> Live<'a> {
        Live {
            moved: &self.items,
            rest,
            queued: &self.to_insert,
            positive: self.positive,
        }
    }

    /// `handleBeltProcessingAndCheckIfRemoved` for an item about to move to `next`.
    fn process(
        &mut self,
        item: &mut Item,
        next: f32,
        no_movement: bool,
        world: &mut impl Surroundings,
        out: &mut Ticked,
        rest: &[Item],
    ) -> Step {
        let positive = self.positive;
        let segment = item.position as i32;
        if item.locked {
            let count = item.count;
            let result = world.process(segment, item, true, &self.live(rest));
            return match result {
                None => {
                    item.locked = false;
                    out.changed = true;
                    Step::Free
                }
                Some(Process::Hold) => {
                    // A spout's fill that made nothing used one of the stack up.
                    out.changed |= item.count != count;
                    Step::Held
                }
                Some(Process::Remove) => {
                    out.changed = true;
                    Step::Removed
                }
                Some(Process::Convert { held, outputs }) => {
                    self.replace(segment, held, outputs);
                    out.changed = true;
                    Step::Replaced
                }
                Some(Process::Pass) => {
                    item.locked = false;
                    out.changed = true;
                    Step::Free
                }
            };
        }
        if no_movement {
            return Step::Free;
        }
        if !(item.position > 0.5 || positive) {
            return Step::Free;
        }
        let first = (item.position + if positive { 0.5 } else { -0.5 }) as i32;
        let step = if positive { 1 } else { -1 };
        let mut segment = first;
        while if positive {
            segment as f32 + 0.5 <= next
        } else {
            segment as f32 + 0.5 >= next
        } {
            match world.process(segment, item, false, &self.live(rest)) {
                None | Some(Process::Pass) => {}
                Some(Process::Remove) => {
                    out.changed = true;
                    return Step::Removed;
                }
                // A machine that converts the item as it arrives (`handleProcessingOnItem` in
                // `handleReceivedItem`): the belt's `applyToEachWithin` reaches it only within
                // .51 of the segment's centre; farther, only the HOLD that follows counts.
                Some(Process::Convert { held, outputs })
                    if (segment as f32 + 0.5 - item.position).abs() < 0.51 =>
                {
                    self.replace(segment, held, outputs);
                    out.changed = true;
                    return Step::Replaced;
                }
                Some(Process::Hold) | Some(Process::Convert { .. }) => {
                    item.position =
                        segment as f32 + 0.5 + if positive { 1.0 / 512.0 } else { -1.0 / 512.0 };
                    item.locked = true;
                    out.changed = true;
                    return Step::Held;
                }
            }
            segment += step;
        }
        Step::Free
    }

    /// `BeltFunnelInteractionHandler.checkForFunnels` for an item about to move to `next`: each
    /// funnel it reaches takes what it can into the inventory behind it; one facing against the
    /// belt holds it at its entry.
    fn funnels(
        &mut self,
        item: &mut Item,
        next: f32,
        length: i32,
        world: &mut impl Surroundings,
        out: &mut Ticked,
    ) -> FunnelStep {
        use crate::funnel::Check;
        let positive = self.positive;
        let mut held = false;
        item.at_funnel = false;
        for segment in crate::funnel::segments(item.position, next, positive, length) {
            let Some((f, movement)) = world.funnel(segment) else {
                continue;
            };
            let (blocking, entry) =
                match crate::funnel::check(&f, movement, positive, segment, next) {
                    Check::Skip => continue,
                    Check::Stop => break,
                    Check::Crossed { blocking, entry } => (blocking, entry),
                };
            if blocking && item.position != entry {
                item.position = entry;
                out.changed = true;
            }
            let before = item.count;
            let left = if f.powered {
                None
            } else {
                world.funnel_insert(segment, &*item)
            };
            if let Some(left) = left.filter(|l| *l != before) {
                // `currentItem.stack = remainder`: an empty remainder is assigned too — the
                // item stays until the next tick's movement loop drops empty stacks
                // (`BeltInventory.java:109-113`), still blocking inserts for that tick.
                if left == 0 {
                    item.item = "minecraft:air".into();
                }
                item.count = left;
                out.changed = true;
            }
            if blocking {
                held = true;
                break;
            }
        }
        if held {
            item.at_funnel = true;
            FunnelStep::Held
        } else {
            FunnelStep::Free
        }
    }

    /// `applyToEachWithin` applying a `TransportedResult`: the item is replaced by what it was
    /// turned into, inserted next tick (`toInsert`).
    fn replace(&mut self, segment: i32, held: Vec<Item>, outputs: Vec<Item>) {
        for mut h in held {
            h.position = segment as f32 + 0.5
                - if self.positive {
                    1.0 / 512.0
                } else {
                    -1.0 / 512.0
                };
            self.to_insert.push(h);
        }
        self.to_insert.extend(outputs);
    }
}

enum Step {
    Free,
    Held,
    Removed,
    Replaced,
}

enum FunnelStep {
    Free,
    Held,
}

/// The mod-message channel that brings belts' items to clients.
pub const CHANNEL: &str = "create:belt";

/// A belt as clients draw and run it: its controller, controller segment, length (0: gone),
/// what lies past its end, which way its list runs, and its items.
#[derive(Clone, Debug, PartialEq)]
pub struct Contents {
    pub controller: [i32; 3],
    pub segment: Segment,
    pub length: u16,
    pub ending: Ending,
    pub items: Inventory,
}

impl Contents {
    /// The positions of the belt's segments, from its controller.
    pub fn chain(&self) -> impl Iterator<Item = [i32; 3]> + '_ {
        let length = i32::from(self.length);
        (0..length).map(move |i| position_for_offset(self.controller, &self.segment, length, i))
    }
}

/// `BeltMovementHandler.TransportedEntityInfo`: when a passenger last touched the belt, where
/// and on what segment state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransportedEntityInfo {
    pub ticks_since_last_collision: i32,
    pub last_collided_pos: [i32; 3],
    pub last_collided_state: Segment,
}

/// `BeltBlockEntity.passengers`: the entities a belt's controller carries, by id. Null (here
/// `None`) until the controller first ticks while turning.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Passengers(Option<std::collections::BTreeMap<u32, TransportedEntityInfo>>);

/// What a controller's turn leaves of its passengers (`BeltBlockEntity.tick`): whether one left,
/// and those that stay, to be transported.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PassengersTurn {
    pub left: bool,
    pub carried: Vec<(u32, TransportedEntityInfo)>,
}

impl Passengers {
    /// `passengers != null && passengers.containsKey(entity)`.
    pub fn contains(&self, entity: u32) -> bool {
        self.0.as_ref().is_some_and(|m| m.contains_key(&entity))
    }

    pub fn is_empty(&self) -> bool {
        self.0.as_ref().is_none_or(|m| m.is_empty())
    }

    /// The map `BeltBlockEntity.tick` makes on its first turning tick. The port turns an empty
    /// belt only when something rides it, so an entity coming onto a turning belt makes it here.
    pub fn open(&mut self, turning: bool) {
        if turning {
            self.0.get_or_insert_with(Default::default);
        }
    }

    /// The ids, in order.
    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.iter().flat_map(|m| m.keys().copied())
    }

    /// The end of `BeltBlock.entityInside` (`BeltBlock.java:226-235`): `entity`, whose feet are in
    /// the block `entity_block`, is inside the segment `pos` (state `state`) of the belt. It joins
    /// the passengers, or `refresh`es its info when it had not touched the belt this tick or
    /// is in that segment's block. Nothing while the belt has no passengers map. True when it
    /// joined, where Create calls `setOnGround(true)`.
    pub fn inside(
        &mut self,
        entity: u32,
        pos: [i32; 3],
        state: Segment,
        entity_block: [i32; 3],
    ) -> bool {
        use std::collections::btree_map::Entry;
        let Some(carried) = &mut self.0 else {
            return false;
        };
        let fresh = TransportedEntityInfo {
            ticks_since_last_collision: 0,
            last_collided_pos: pos,
            last_collided_state: state,
        };
        match carried.entry(entity) {
            Entry::Occupied(mut known) => {
                let info = known.get_mut();
                if info.ticks_since_last_collision != 0 || pos == entity_block {
                    *info = fresh;
                }
                false
            }
            Entry::Vacant(slot) => {
                slot.insert(fresh);
                true
            }
        }
    }

    /// The passengers' part of `BeltBlockEntity.tick` (`BeltBlockEntity.java:130-151`), once the
    /// controller has run its inventory: nothing while the belt stands still, else the map exists
    /// and every passenger that cannot be transported or has been out of contact for more than
    /// 3 ticks (1 on a horizontal belt) leaves; the others count a tick and are handed back to
    /// be transported.
    pub fn tick(
        &mut self,
        turning: bool,
        horizontal: bool,
        mut can_be_transported: impl FnMut(u32) -> bool,
    ) -> PassengersTurn {
        if !turning {
            return PassengersTurn::default();
        }
        let carried = self.0.get_or_insert_with(Default::default);
        let limit = if horizontal { 1 } else { 3 };
        let before = carried.len();
        carried.retain(|&id, info| {
            if !can_be_transported(id) || info.ticks_since_last_collision > limit {
                return false;
            }
            info.ticks_since_last_collision += 1;
            true
        });
        PassengersTurn {
            left: carried.len() != before,
            carried: carried.iter().map(|(&id, info)| (id, *info)).collect(),
        }
    }

    /// `info.ticksSinceLastCollision--` of `BeltMovementHandler.transportEntity`, for a passenger
    /// another entity blocks.
    pub fn blocked(&mut self, entity: u32) {
        if let Some(info) = self.0.as_mut().and_then(|m| m.get_mut(&entity)) {
            info.ticks_since_last_collision -= 1;
        }
    }
}

/// `BeltBlock.getCollisionShape` (`BeltBlock.java:384-406`): whether a belt answers a collision
/// query with its whole outline (`BeltShapes.getShape`) and not the shape cut at 19 px
/// (`BeltShapes.getCollisionShape`). It does for a query with no entity, a segment with no
/// controller (`carries`: None) and an entity its controller carries.
pub fn collides_whole(entity: Option<u32>, carries: Option<&dyn Fn(u32) -> bool>) -> bool {
    match (entity, carries) {
        (Some(entity), Some(carries)) => carries(entity),
        _ => true,
    }
}

/// The mod-message channel that brings a belt's passengers to clients.
pub const PASSENGERS_CHANNEL: &str = "create:belt_passengers";

/// A belt's passengers as clients are told: its controller, then each id.
pub fn encode_passengers(controller: [i32; 3], passengers: &Passengers) -> Vec<u8> {
    let mut out = Vec::new();
    for v in controller {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for id in passengers.ids() {
        out.extend_from_slice(&id.to_le_bytes());
    }
    out
}

/// The controller and the ids a client is told of.
pub fn decode_passengers(d: &[u8]) -> Option<([i32; 3], Vec<u32>)> {
    let (head, ids) = d.split_at_checked(12)?;
    let (ids, rest) = ids.as_chunks::<4>();
    if !rest.is_empty() {
        return None;
    }
    let controller =
        [0, 4, 8].map(|i| i32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]));
    crate::sane::place(controller).then(|| {
        (
            controller,
            ids.iter().map(|id| u32::from_le_bytes(*id)).collect(),
        )
    })
}

fn slope_of(i: u8) -> Slope {
    [
        Slope::Horizontal,
        Slope::Upward,
        Slope::Downward,
        Slope::Vertical,
        Slope::Sideways,
    ][usize::from(i.min(4))]
}

fn part_of(i: u8) -> Part {
    [Part::Start, Part::Middle, Part::End, Part::Pulley][usize::from(i.min(3))]
}

fn dir_of(i: u8) -> Dir {
    Dir::ALL[usize::from(i.min(5))]
}

/// The longest item name the belt and depot messages carry (a package named with its
/// contents is a few thousand bytes).
pub const NAME_MAX: usize = 8192;

// Mod messages carry at most 30,000 bytes (client.rs:649-652).
const PAYLOAD_MAX: usize = 30_000;
const BELT_HEADER: usize = 12 + 5 + 2 + 2;
const ITEM_HEADER: usize = 4 + 4 + 2 + 1 + 1 + 2;

/// The longest name, of at most [`NAME_MAX`] bytes, with which the items of a belt fit one message,
/// when those with longer ones are cut to it: `lengths` are their names'.
pub fn name_room(lengths: impl Iterator<Item = usize>) -> usize {
    let mut lengths: Vec<usize> = lengths.collect();
    lengths.sort_unstable();
    let mut left = PAYLOAD_MAX.saturating_sub(BELT_HEADER + ITEM_HEADER * lengths.len());
    for (i, &n) in lengths.iter().enumerate() {
        let share = left / (lengths.len() - i);
        if n > share {
            return share.min(NAME_MAX);
        }
        left -= n;
    }
    NAME_MAX
}

fn encode_one(c: &Contents, out: &mut Vec<u8>) {
    for v in c.controller {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[
        match c.segment.facing {
            Dir::Down => 0,
            Dir::Up => 1,
            Dir::North => 2,
            Dir::South => 3,
            Dir::West => 4,
            Dir::East => 5,
        },
        match c.segment.slope {
            Slope::Horizontal => 0,
            Slope::Upward => 1,
            Slope::Downward => 2,
            Slope::Vertical => 3,
            Slope::Sideways => 4,
        },
        match c.segment.part {
            Part::Start => 0,
            Part::Middle => 1,
            Part::End => 2,
            Part::Pulley => 3,
        },
        match c.ending {
            Ending::Eject => 0,
            Ending::Insert => 1,
            Ending::Blocked => 2,
        },
        u8::from(c.items.positive),
    ]);
    out.extend_from_slice(&c.length.to_le_bytes());
    let count_at = out.len();
    let mut count = 0u16;
    out.extend_from_slice(&count.to_le_bytes());
    for i in &c.items.items {
        // An item named with its components (a package's contents) runs long: two bytes of
        // length; one too long to send whole is left nameless.
        let name = if i.item.len() <= NAME_MAX {
            i.item.as_bytes()
        } else {
            &[]
        };
        if out.len() + ITEM_HEADER + name.len() > PAYLOAD_MAX {
            break;
        }
        out.extend_from_slice(&i.position.to_le_bytes());
        out.extend_from_slice(&i.side_offset.to_le_bytes());
        let angle = i.angle.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        out.extend_from_slice(&angle.to_le_bytes());
        // Standing still, by why: bit 0 locked, 1 held at a funnel, 2 stalled.
        let still = u8::from(i.locked) | u8::from(i.at_funnel) << 1 | u8::from(i.stalled) << 2;
        out.extend_from_slice(&[i.count, still]);
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(name);
        count += 1;
    }
    out[count_at..][..2].copy_from_slice(&count.to_le_bytes());
}

/// Messages of at most 30,000 bytes, whole belts in each. Only whole items fit in a long belt's
/// message.
pub fn encode(all: &[Contents]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut one = Vec::new();
    for c in all {
        encode_one(c, &mut one);
        match out.last_mut() {
            Some(m) if m.len() + one.len() <= PAYLOAD_MAX => {
                m.extend_from_slice(&one);
                one.clear();
            }
            _ => out.push(std::mem::take(&mut one)),
        }
    }
    out
}

pub fn decode(mut d: &[u8]) -> Vec<Contents> {
    fn take_array<const N: usize>(d: &mut &[u8]) -> Option<[u8; N]> {
        let (head, rest) = d.split_first_chunk()?;
        *d = rest;
        Some(*head)
    }

    std::iter::from_fn(|| {
        let controller = [
            i32::from_le_bytes(take_array(&mut d)?),
            i32::from_le_bytes(take_array(&mut d)?),
            i32::from_le_bytes(take_array(&mut d)?),
        ];
        if !crate::sane::place(controller) {
            return None;
        }
        let [facing, slope, part, ending, positive] = take_array(&mut d)?;
        let length = u16::from_le_bytes(take_array(&mut d)?);
        let count = u16::from_le_bytes(take_array(&mut d)?);
        // Length zero removes the belt from the client's view; it cannot carry items.
        if usize::from(length) > MAX_CHAIN_LENGTH || (length == 0 && count != 0) {
            return None;
        }
        let mut items = Inventory {
            positive: positive != 0,
            ..Inventory::default()
        };
        for _ in 0..count {
            let position = f32::from_le_bytes(take_array(&mut d)?);
            let side_offset = f32::from_le_bytes(take_array(&mut d)?);
            let angle = i32::from(i16::from_le_bytes(take_array(&mut d)?));
            let [count, still] = take_array(&mut d)?;
            let name_len = usize::from(u16::from_le_bytes(take_array(&mut d)?));
            if !valid_item_position(position) || !side_offset.is_finite() || name_len > NAME_MAX {
                return None;
            }
            let (name, rest) = d.split_at_checked(name_len)?;
            d = rest;
            items.items.push(Item {
                position,
                side_offset,
                angle,
                count,
                locked: still & 1 != 0,
                item: std::str::from_utf8(name).ok()?.into(),
                inserted_at: 0,
                inserted_from: None,
                fan: Default::default(),
                held_externally: false,
                removing: false,
                at_funnel: still & 2 != 0,
                stalled: still & 4 != 0,
                progress: None,
            });
        }
        Some(Contents {
            controller,
            segment: Segment {
                facing: dir_of(facing),
                slope: slope_of(slope),
                part: part_of(part),
            },
            ending: match ending {
                1 => Ending::Insert,
                2 => Ending::Blocked,
                _ => Ending::Eject,
            },
            length,
            items,
        })
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each case's result was found by turning the segment's `vector` about the axis by hand.
    #[test]
    fn a_belt_turns_about_a_level_axis_as_its_vector_does() {
        use Slope::{Downward, Horizontal, Sideways, Upward, Vertical};
        let p = Part::Middle;
        for (from, axis, turns, to) in [
            // South (+z) about x goes up, east (+x) about z goes down, north about x goes down.
            ((Dir::South, Horizontal), Axis::X, 1, (Dir::South, Vertical)),
            ((Dir::East, Horizontal), Axis::Z, 1, (Dir::West, Vertical)),
            ((Dir::North, Horizontal), Axis::X, 1, (Dir::North, Vertical)),
            // Along the axis it only lies on its side.
            ((Dir::East, Horizontal), Axis::X, 1, (Dir::East, Sideways)),
            (
                (Dir::South, Horizontal),
                Axis::X,
                2,
                (Dir::North, Horizontal),
            ),
            // Up (facing south) about x goes north; up (facing east) about x goes north, sideways.
            ((Dir::South, Vertical), Axis::X, 1, (Dir::North, Horizontal)),
            ((Dir::East, Vertical), Axis::X, 1, (Dir::North, Sideways)),
            // Sideways south (+z) about x goes up.
            ((Dir::South, Sideways), Axis::X, 1, (Dir::East, Vertical)),
            // (1, 1, 0) about z: a quarter turn gives (1, -1, 0), a half turn (-1, -1, 0).
            ((Dir::East, Upward), Axis::Z, 1, (Dir::East, Downward)),
            ((Dir::East, Upward), Axis::Z, 2, (Dir::West, Downward)),
            // About x it has no quarter turn form, and a half turn gives (1, -1, 0).
            ((Dir::East, Upward), Axis::X, 1, (Dir::East, Upward)),
            ((Dir::East, Upward), Axis::X, 2, (Dir::East, Downward)),
        ] {
            let turned = seg(from.0, from.1, p).turned(axis, turns);
            assert_eq!((turned.facing, turned.slope, turned.part), (to.0, to.1, p));
        }
    }

    /// `BeltBlock.rotate`: a vertical belt turned to the other end of its axis swaps its ends.
    #[test]
    fn a_vertical_belt_turned_about_y_swaps_its_ends_when_its_direction_flips() {
        let start = seg(Dir::South, Slope::Vertical, Part::Start);
        let turned = start.turned(Axis::Y, 1);
        assert_eq!((turned.facing, turned.part), (Dir::West, Part::End));
        let turned = seg(Dir::East, Slope::Vertical, Part::Start).turned(Axis::Y, 1);
        assert_eq!((turned.facing, turned.part), (Dir::South, Part::Start));
        let flat = seg(Dir::South, Slope::Horizontal, Part::Start).turned(Axis::Y, 1);
        assert_eq!((flat.facing, flat.part), (Dir::West, Part::Start));
    }

    #[test]
    fn eject_goes_along_the_chain_from_just_past_its_end() {
        let flat = Segment {
            facing: Dir::South,
            slope: Slope::Horizontal,
            part: Part::Start,
        };
        let (at, motion) = eject([0, 8, 0], &flat, 7, 16.0, 7.0);
        let o = 0.001 / 2f64.sqrt();
        assert_eq!(motion, [0.0, 0.125, 0.125]);
        assert!((at[1] - (8.875 + o)).abs() < 1e-12 && (at[2] - (7.0 + o)).abs() < 1e-12);
        assert_eq!(eject([0, 8, 0], &flat, 7, 0.0, 3.0).1, [0.0, 0.125, 0.0]);
        let up = Segment {
            slope: Slope::Upward,
            ..flat
        };
        assert_eq!(chain_direction(16.0, &up), [0, 1, 1]);
        assert_eq!(chain_direction(-16.0, &up), [0, -1, -1]);
    }

    #[test]
    fn processing_copy_clears_the_source_stack_lock() {
        let mut item = Item::new("minecraft:bucket", 1, 0, false);
        item.locked = true;
        item.position = 2.5019531;
        let copy = item.processing_copy();
        assert!(!copy.locked);
        assert_eq!(copy.position, item.position);
        assert!(item.locked);
    }

    #[test]
    fn the_rest_of_a_pressed_stack_is_not_locked() {
        let mut item = Item::new("minecraft:gold_ingot", 2, 0, false);
        item.locked = true;
        item.position = 1.5019531;
        let left = item.left_after_one().unwrap();
        assert_eq!(
            (left.count, left.locked, left.position),
            (1, false, 1.5019531)
        );
        item.count = 1;
        assert_eq!(item.left_after_one(), None);
    }

    #[test]
    fn a_belt_carries_what_stands_on_top_of_it_its_way() {
        let seg = Segment {
            facing: Dir::South,
            slope: Slope::Horizontal,
            part: Part::Middle,
        };
        let speed = f64::from(0.1_f32);
        let feet = [0.75, 64.8125, 0.5];
        assert_eq!(
            passenger_motion(&seg, [0, 64, 0], feet, 48.0, false),
            Some([-speed, 0.0, speed])
        );
        assert_eq!(
            passenger_motion(&seg, [0, 64, 0], feet, 48.0, true),
            Some([0.0, 0.0, speed])
        );
        // Java rounds the block coordinate plus half to f32 before subtraction.
        let far_x = 16_777_216;
        assert_eq!(
            passenger_motion(
                &seg,
                [far_x, 64, 0],
                [f64::from(far_x), feet[1], feet[2]],
                48.0,
                false
            ),
            Some([0.0, 0.0, speed])
        );
        // Nothing for one inside the belt, or on a belt too slow.
        assert!(passenger_motion(&seg, [0, 64, 0], [0.5, 64.1, 0.5], 48.0, false).is_none());
        assert!(passenger_motion(&seg, [0, 64, 0], [0.5, 64.8, 0.5], 0.5, false).is_none());
    }

    #[test]
    fn a_rider_up_a_slope_is_pressed_down_moved_across_then_lifted_by_the_belt_speed() {
        let up = Segment {
            facing: Dir::South,
            slope: Slope::Upward,
            part: Part::Middle,
        };
        let pos = [0, 64, 0];
        let feet = [0.5, 64.5, 0.5];
        // At 32 rpm the belt moves 1/15 a block a tick: the press down is the 0.13 floor.
        let speed = f64::from(movement_speed(32.0));
        let press = f64::from(0.13_f32);
        let c = Carry::new(&up, pos, feet, 32.0, false).unwrap();
        assert!(c.on_slope && c.up && !c.down);
        assert_eq!(c.movement, [0.0, speed, speed]);
        assert_eq!(c.moves(), vec![[0.0, -press, 0.0], [0.0, 0.0, speed]]);
        assert_eq!(
            c.past_slope(true),
            Some(PastSlope {
                lift: speed,
                velocity: [0.0, speed, speed]
            })
        );
        // No belt in or under its feet block after the move: neither lifted nor given motion.
        assert_eq!(c.past_slope(false), None);
        // Faster than 0.13 a tick, the press down is the belt's speed.
        let fast = f64::from(movement_speed(128.0));
        let c = Carry::new(&up, pos, feet, 128.0, false).unwrap();
        assert_eq!(c.moves()[0], [0.0, -fast, 0.0]);
        // Above 13/16 on the high end it is off the slope: one move, nothing after it.
        let end = Segment {
            part: Part::End,
            ..up
        };
        let c = Carry::new(&end, pos, [0.5, 64.9, 0.5], 32.0, false).unwrap();
        assert!(!c.on_slope);
        assert_eq!(c.moves(), vec![[0.0, 0.0, speed]]);
        assert_eq!(c.past_slope(true), None);
    }

    #[test]
    fn a_rider_down_a_slope_is_moved_across_then_down_and_not_lifted() {
        let up = Segment {
            facing: Dir::South,
            slope: Slope::Upward,
            part: Part::Middle,
        };
        let speed = f64::from(movement_speed(32.0));
        let c = Carry::new(&up, [0, 64, 0], [0.5, 64.5, 0.5], -32.0, false).unwrap();
        assert!(c.on_slope && c.down && !c.up);
        assert_eq!(c.movement, [0.0, -speed, -speed]);
        assert_eq!(c.moves(), vec![[0.0, 0.0, -speed], [0.0, -speed, 0.0]]);
        assert_eq!(
            c.past_slope(true),
            Some(PastSlope {
                lift: 0.0,
                velocity: [0.0, -speed, -speed]
            })
        );
    }

    #[test]
    fn a_rider_on_a_flat_belt_moves_once_and_off_centre_is_pulled_in() {
        let flat = Segment {
            facing: Dir::East,
            slope: Slope::Horizontal,
            part: Part::Middle,
        };
        let speed = f64::from(movement_speed(32.0));
        let c = Carry::new(&flat, [0, 64, 0], [0.5, 64.8125, 0.75], 32.0, false).unwrap();
        let pull = -0.25 * speed.min(f64::from(0.1_f32)) * 4.0;
        assert_eq!(c.moves(), vec![[-speed, 0.0, pull]]);
        assert_eq!(c.past_slope(true), None);
    }

    #[test]
    fn a_mob_too_far_off_the_middle_to_be_moved_is_still_slowed() {
        let seg = Segment {
            facing: Dir::South,
            slope: Slope::Horizontal,
            part: Part::Middle,
        };
        // A block and a quarter across, beyond 48/64 of the middle: not moved, but locked
        // (`BeltMovementHandler.java:92` runs before the return at `:116`).
        let feet = [1.75, 64.8125, 0.5];
        assert!(passenger_motion(&seg, [0, 64, 0], feet, 48.0, false).is_none());
        assert!(passenger_locked(&seg, [0, 64, 0], feet, 48.0));
        assert!(!passenger_locked(&seg, [0, 64, 0], [0.5, 64.1, 0.5], 48.0));
        assert!(!passenger_locked(&seg, [0, 64, 0], feet, 0.5));
    }

    #[test]
    fn saved_changed_tracks_persisted_inventory_not_client_notifications() {
        let mut world = Open(Ending::Eject);
        let mut inv = Inventory::from_saved(Vec::new(), true);
        assert!(!inv.tick(4, 0.25, true, &mut world).saved_changed);
        assert!(inv.tick(4, -0.25, true, &mut world).saved_changed);

        let mut item = Item::new("minecraft:iron_ingot", 1, 180, false);
        item.position = 0.5;
        inv.add(item.clone());
        let queued = inv.clone();
        let stopped = inv.tick(4, 0.0, true, &mut world);
        assert!(stopped.changed);
        assert!(!stopped.saved_changed);
        assert!(inv.saved_eq(&queued));
        assert!(!inv.tick(4, 0.0, true, &mut world).saved_changed);

        let moved = inv.tick(4, -0.25, true, &mut world);
        assert!(moved.saved_changed && moved.only_moved);
        assert!(!moved.changed);
        assert_eq!(inv.items[0].position, 0.25);
        let ejected = inv.tick(4, -0.5, true, &mut world);
        assert!(ejected.saved_changed && !ejected.only_moved);
        assert_eq!(ejected.ejected.len(), 1);
        assert!(inv.is_empty());

        inv.add(item.clone());
        assert!(inv.tick(4, -0.25, true, &mut world).saved_changed);
        assert_eq!(
            inv.extract_at(0, 1, false),
            Some((item.item.to_string(), 1))
        );
        assert!(!inv.tick(4, 0.0, true, &mut world).saved_changed);
        assert!(inv.is_empty());

        item.position = 0.45;
        inv.items.push(item);
        let stalled = inv.tick(4, -0.25, true, &mut Open(Ending::Blocked));
        assert!(inv.items[0].stalled);
        assert!(stalled.changed);
        assert!(!stalled.saved_changed, "the stall flag itself isn't saved");
    }

    #[test]
    fn empty_direction_update_equals_full_inventory_tick() {
        // Java's server tick has no item-loop effects when items/toInsert are empty.
        // Compare every state transition, including stop, restart and reversal.
        for positive in [false, true] {
            let mut full = Inventory::from_saved(Vec::new(), positive);
            let mut idle = full.clone();
            for speed in [0.0, 32.0 / 480.0, 0.0, -32.0 / 480.0, 0.0, 32.0 / 480.0] {
                let ticked = full.tick(5, speed, true, &mut Open(Ending::Eject));
                assert_eq!(idle.update_direction(speed), ticked.changed);
                assert_eq!(idle, full);
                assert!(ticked.ejected.is_empty());
            }
        }
    }

    #[test]
    fn removed_end_stack_blocks_for_the_rest_of_the_tick() {
        // Java issue #27: tick 161 holds pearls at 3.75; tick 162 reaches 3.8166666.
        for horizontal in [false, true] {
            for positive in [false, true] {
                for ending in [Ending::Insert, Ending::Eject] {
                    let end = if ending == Ending::Insert { 4.75 } else { 5.0 };
                    let mut lead = Item::new("minecraft:gold_ingot", 7, 0, false);
                    lead.position = if positive { end } else { 5.0 - end };
                    let mut follower = Item::new("minecraft:ender_pearl", 16, 0, false);
                    follower.position = lead.position + if positive { -1.0 } else { 1.0 };
                    let at = follower.position;
                    let mut inv = Inventory::from_saved(vec![lead, follower], positive);
                    let speed = if positive {
                        32.0 / 480.0
                    } else {
                        -32.0 / 480.0
                    };
                    let mut world = Open(ending);
                    inv.tick(5, speed, horizontal, &mut world);
                    assert_eq!(inv.items.len(), 1);
                    assert_eq!(inv.items[0].position, at);
                    assert!(inv.items[0].stalled);
                    inv.tick(5, speed, horizontal, &mut world);
                    assert_eq!(inv.items[0].position, at + speed);
                    assert!(!inv.items[0].stalled);
                }
            }
        }
    }

    #[test]
    fn empty_stack_clears_the_previous_blocker() {
        let mut lead = Item::new("lead", 1, 0, false);
        lead.position = 2.0;
        lead.held_externally = true;
        let mut empty = Item::new("empty", 0, 0, false);
        empty.position = 1.5;
        let mut follower = Item::new("follower", 1, 0, false);
        follower.position = 1.0;
        let mut inv = Inventory::from_saved(vec![lead, empty, follower], true);
        inv.tick(5, 0.1, true, &mut Open(Ending::Eject));
        assert_eq!(inv.items[1].position, 1.1);
    }

    struct Open(Ending);
    impl Surroundings for Open {
        fn ending(&mut self) -> Ending {
            self.0
        }
        fn insert(&mut self, _: &Item) -> Option<u8> {
            Some(0)
        }
        fn process(&mut self, _: i32, _: &mut Item, _: bool, _: &Live<'_>) -> Option<Process> {
            None
        }
    }

    fn seg(facing: Dir, slope: Slope, part: Part) -> Segment {
        Segment {
            facing,
            slope,
            part,
        }
    }

    #[test]
    fn chains_walk_from_the_start_to_the_end() {
        // A belt of three going east and up one: start, middle, end.
        let at = |p: [i32; 3]| match p {
            [0, 0, 0] => Some(seg(Dir::East, Slope::Upward, Part::Start)),
            [1, 1, 0] => Some(seg(Dir::East, Slope::Upward, Part::Middle)),
            [2, 2, 0] => Some(seg(Dir::East, Slope::Upward, Part::End)),
            _ => None,
        };
        assert_eq!(controller_of([2, 2, 0], at), Some([0, 0, 0]));
        assert_eq!(chain([0, 0, 0], at), [[0, 0, 0], [1, 1, 0], [2, 2, 0]]);
        let c = at([0, 0, 0]).unwrap();
        assert_eq!(position_for_offset([0, 0, 0], &c, 3, 2), [2, 2, 0]);
        assert_eq!(
            position_for_offset([0, 0, 0], &c, 3, 3),
            [3, 2, 0],
            "past the end: level"
        );
        assert_eq!(c.rotation_axis(), Axis::Z);
        assert!(c.has_pulley() && !at([1, 1, 0]).unwrap().has_pulley());
    }

    #[test]
    fn items_sit_on_the_belt_as_create_draws_them() {
        let c = seg(Dir::South, Slope::Horizontal, Part::Start);
        // Half way along the first segment of a belt going south: the block's centre, on top.
        let p = item_place(&c, 3, 0.5, 0.0);
        assert!((p.at - crate::math::Vec3::new(0.5, 15.0 / 16.0, 0.5)).length() < 1e-6);
        assert_eq!(p.tilt, 0.0);
        // A belt going up east: past the first half it climbs one per block and tilts.
        let up = seg(Dir::East, Slope::Upward, Part::Start);
        let q = item_place(&up, 3, 1.5, 0.0);
        // The 1/8 lift is in the tilted frame: it also moves it sin 45° / 8 along x.
        let expected_x = 1.5 - 0.125 * 45f32.to_radians().sin();
        assert!((q.at.x - expected_x).abs() < 1e-5);
        assert!(q.at.y > 15.0 / 16.0 + 1.0);
        assert!(q.tilt != 0.0);
        assert_eq!(
            item_velocity(&up, 3, 1.0, 0.1),
            crate::math::Vec3::new(2.0, 2.0, 0.0)
        );
        assert_eq!(
            item_velocity(&up, 3, 0.2, 0.1),
            crate::math::Vec3::new(2.0, 0.0, 0.0)
        );
        assert_eq!(item_copies(16, false, 0, false).len(), 3);
    }

    /// A belt with funnels over some of its segments, each taking up to `room` items.
    struct Funnels {
        at: Vec<(i32, crate::funnel::OnBelt)>,
        movement: Dir,
        room: u8,
        taken: Vec<(i32, u8)>,
    }
    impl Surroundings for Funnels {
        fn ending(&mut self) -> Ending {
            Ending::Blocked
        }
        fn insert(&mut self, _: &Item) -> Option<u8> {
            None
        }
        fn process(&mut self, _: i32, _: &mut Item, _: bool, _: &Live<'_>) -> Option<Process> {
            None
        }
        fn funnel(&mut self, segment: i32) -> Option<(crate::funnel::OnBelt, Dir)> {
            let f = self.at.iter().find(|(s, _)| *s == segment)?.1;
            Some((f, self.movement))
        }
        fn funnel_insert(&mut self, segment: i32, item: &Item) -> Option<u8> {
            let n = item.count.min(self.room);
            self.room -= n;
            self.taken.push((segment, n));
            Some(item.count - n)
        }
    }

    #[test]
    fn funnels_over_a_belt_take_what_passes_them() {
        use crate::funnel::{BeltShape, OnBelt};
        // A belt of four moving south (positive) at a tenth of a block a tick; a funnel facing
        // north over segment 2 (against the belt) with room for 3 of a stack of 5.
        let blocking = OnBelt {
            facing: Dir::North,
            shape: BeltShape::Retracted,
            powered: false,
        };
        let mut world = Funnels {
            at: vec![(2, blocking)],
            movement: Dir::South,
            room: 3,
            taken: Vec::new(),
        };
        let mut inv = Inventory {
            positive: true,
            ..Default::default()
        };
        let mut item = Item::new("minecraft:iron_ingot", 5, 180, false);
        item.position = 2.0;
        inv.add(item);
        // Once a tick's move would cross the entry at 2.5, 3 go in and the other 2 wait there.
        for _ in 0..6 {
            inv.tick(4, 0.1, true, &mut world);
        }
        assert_eq!(world.taken, [(2, 3)]);
        assert_eq!(inv.items.len(), 1);
        assert_eq!(inv.items[0].count, 2);
        assert_eq!(inv.items[0].position, 2.5);
        // Room again: the rest goes in. The emptied stack stays for the rest of this tick
        // (`currentItem.stack = remainder`), held at the funnel's entry, and leaves at the
        // next tick's loop top.
        world.room = 64;
        inv.tick(4, 0.1, true, &mut world);
        assert_eq!(inv.items.len(), 1);
        assert_eq!(inv.items[0].count, 0);
        assert_eq!(inv.items[0].item, "minecraft:air");
        assert_eq!(inv.items[0].position, 2.5);
        inv.tick(4, 0.1, true, &mut world);
        assert!(inv.items.is_empty());
        // Powered, a blocking funnel still holds items but takes none.
        world.at[0].1.powered = true;
        let mut item = Item::new("minecraft:iron_ingot", 1, 180, false);
        item.position = 2.45;
        inv.add(item);
        world.taken.clear();
        for _ in 0..3 {
            inv.tick(4, 0.1, true, &mut world);
        }
        assert!(world.taken.is_empty());
        assert_eq!(inv.items[0].position, 2.5);
        // A pulling funnel beside the belt takes from items passing under it, and lets the rest
        // go on.
        let mut world = Funnels {
            at: vec![(
                1,
                OnBelt {
                    facing: Dir::East,
                    shape: BeltShape::Pulling,
                    powered: false,
                },
            )],
            movement: Dir::South,
            room: 1,
            taken: Vec::new(),
        };
        let mut inv = Inventory {
            positive: true,
            ..Default::default()
        };
        let mut item = Item::new("minecraft:dirt", 2, 180, false);
        item.position = 1.3;
        inv.add(item);
        inv.tick(4, 0.1, true, &mut world);
        inv.tick(4, 0.1, true, &mut world);
        inv.tick(4, 0.1, true, &mut world);
        assert_eq!(world.taken, [(1, 1)]);
        assert_eq!(inv.items[0].count, 1);
        assert!(inv.items[0].position > 1.5);
        // An item an arm reaches for stays still for a tick.
        inv.items[0].held_externally = true;
        let at = inv.items[0].position;
        inv.tick(4, 0.1, true, &mut world);
        assert_eq!(inv.items[0].position, at);
        assert!(!inv.items[0].held_externally);
    }

    #[test]
    fn a_funnels_emptied_stack_lingers_one_tick_where_it_was_taken() {
        // Java issue #136: `BeltFunnelInteractionHandler` assigns the empty remainder
        // (`currentItem.stack = remainder`), so the stack is still in the item list — and the
        // saved inventory, blocking `canInsertAt` — until `BeltInventory.tick`'s loop top
        // removes it next tick (BeltInventory.java:109-113). Observed in Java: an extended
        // funnel facing against a belt of length 5 moving at -32 RPM takes a whole stack at
        // its entry 2.999 (2 + .5 + .499); the empty (minecraft:air, 0) item sits there one
        // tick, gone the next.
        use crate::funnel::{BeltShape, OnBelt};
        let blocking = OnBelt {
            facing: Dir::South,
            shape: BeltShape::Extended,
            powered: false,
        };
        let mut world = Funnels {
            at: vec![(2, blocking)],
            movement: Dir::North,
            room: 10,
            taken: Vec::new(),
        };
        let mut inv = Inventory::from_saved(Vec::new(), false);
        let mut item = Item::new("minecraft:diamond", 10, 180, false);
        item.position = 2.6;
        item.inserted_at = 2;
        item.inserted_from = Some(Dir::Up);
        inv.add(item);
        inv.tick(5, -0.1, true, &mut world);
        assert_eq!(world.taken, [(2, 10)]);
        assert_eq!(inv.items.len(), 1);
        assert_eq!(
            (inv.items[0].item.as_str(), inv.items[0].count),
            ("minecraft:air", 0)
        );
        assert!((inv.items[0].position - 2.999).abs() < 1e-6);
        // Still blocking a stack put on from above at that segment this tick.
        assert!(!inv.can_insert_at_from_side(2, Dir::Up, Dir::North));
        // The saved inventory holds it for this one tick (Create saves `items` as they are).
        assert_eq!(inv.to_save().items.len(), 1);
        inv.tick(5, -0.1, true, &mut world);
        assert!(inv.items.is_empty());
        assert!(
            world.taken.len() == 1,
            "an empty stack is not offered again"
        );
    }

    #[test]
    fn taken_stacks_leave_at_the_next_tick_even_while_stopped() {
        // Java issue #137: `applyToEachWithin` only marks a taken stack `toRemove`
        // (BeltInventory.java:476); it stays in `items` — where it still blocks
        // `canInsertAtFromSide` — until the inventory's next tick, whose top removes it
        // before the stopped-belt return (`BeltInventory.tick`).
        let mut item = Item::new("minecraft:iron_ingot", 5, 0, false);
        item.position = 2.5;
        item.inserted_at = 2;
        item.inserted_from = Some(Dir::Up);
        let mut inv = Inventory::from_saved(vec![item], true);
        let taken = inv.take_within(2.5, 0.55);
        assert_eq!(
            taken
                .iter()
                .map(|i| (i.item.as_str(), i.count))
                .collect::<Vec<_>>(),
            [("minecraft:iron_ingot", 5)]
        );
        assert_eq!(inv.items.len(), 1, "the stack is only marked");
        assert_eq!(
            (inv.items[0].item.as_str(), inv.items[0].count),
            ("minecraft:air", 0)
        );
        assert!(inv.items[0].removing);
        assert!(!inv.can_insert_at_from_side(2, Dir::Up, Dir::South));
        // A save writes it gone (`write` removes `toRemove` first).
        assert!(inv.to_save().items.is_empty());
        // A second take in the same tick does not take it twice.
        assert!(inv.take_within(2.5, 0.55).is_empty());
        // The next tick removes it, stopped belt included.
        inv.tick(4, 0.0, true, &mut Open(Ending::Eject));
        assert!(inv.items.is_empty());
    }

    #[test]
    fn the_handler_takes_from_the_segment_and_only_marks_when_empty() {
        // `ItemHandlerBeltSegment`: `getStackAtOffset` finds the first stack inside the
        // segment (skipping one already marked `toRemove`); `extractItem` splits it in place,
        // and one it empties is only marked `toRemove` (itself skipped from then on).
        let mut a = Item::new("minecraft:gold_ingot", 8, 0, false);
        a.position = 2.25;
        a.inserted_at = 2;
        let mut b = Item::new("minecraft:diamond", 3, 0, false);
        b.position = 2.75;
        b.inserted_at = 2;
        let mut inv = Inventory::from_saved(vec![a, b], true);
        assert_eq!(inv.stack_at(2).unwrap().item, "minecraft:gold_ingot");
        assert_eq!(
            inv.extract_at(2, 5, true),
            Some(("minecraft:gold_ingot".into(), 5))
        );
        assert_eq!(inv.items[0].count, 8, "a simulated extract changes nothing");
        assert_eq!(
            inv.extract_at(2, 5, false),
            Some(("minecraft:gold_ingot".into(), 5))
        );
        assert_eq!(inv.items[0].count, 3);
        assert!(!inv.items[0].removing);
        assert_eq!(
            inv.extract_at(2, 4, false),
            Some(("minecraft:gold_ingot".into(), 3))
        );
        assert_eq!(
            (
                inv.items[0].item.as_str(),
                inv.items[0].count,
                inv.items[0].removing
            ),
            ("minecraft:air", 0, true)
        );
        assert_eq!(inv.stack_at(2).unwrap().item, "minecraft:diamond");
        inv.tick(4, 0.0, true, &mut Open(Ending::Eject));
        assert_eq!(inv.items.len(), 1);
        assert_eq!(inv.items[0].item, "minecraft:diamond");
    }

    #[test]
    fn zero_extraction_leaves_the_stack_untouched() {
        let mut item = Item::new("minecraft:iron_ingot", 2, 180, false);
        item.position = 0.5;
        let mut inv = Inventory::from_saved(vec![item], true);
        let before = inv.clone();
        for simulate in [false, true] {
            assert_eq!(inv.extract_at(0, 0, simulate), None);
            assert_eq!(inv, before);
        }
    }

    #[test]
    fn speeds_follow_the_facing() {
        // getDirectionAwareBeltMovementSpeed: x axis flips the sign.
        assert_eq!(direction_aware_speed(48.0, Dir::South), 0.1);
        assert_eq!(direction_aware_speed(48.0, Dir::East), -0.1);
        assert_eq!(movement_facing(48.0, Dir::East), Dir::West);
        assert_eq!(movement_facing(-48.0, Dir::East), Dir::East);
    }

    #[test]
    fn items_keep_a_block_apart_and_fall_off_the_end() {
        let mut inv = Inventory::default();
        let mut a = Item::new("a", 1, 180, false);
        a.position = 0.5;
        let mut b = Item::new("b", 1, 180, false);
        b.position = 0.0;
        inv.add(a);
        inv.add(b);
        let mut world = Open(Ending::Eject);
        // 96 rpm: 0.2 blocks a tick.
        let speed = movement_speed(96.0);
        inv.tick(3, speed, true, &mut world);
        assert_eq!(inv.items[0].item, "a", "furthest first");
        assert!((inv.items[0].position - 0.7).abs() < 1e-5);
        // Less than a block behind the one ahead, it waits.
        assert_eq!(inv.items[1].position, 0.0);
        let mut ejected = Vec::new();
        for _ in 0..30 {
            ejected.extend(inv.tick(3, speed, true, &mut world).ejected);
        }
        assert_eq!(ejected.len(), 2, "both thrown off the end");
        assert!(inv.items.is_empty());
    }

    #[test]
    fn a_tunnel_takes_part_of_a_stack_as_it_enters_its_segment() {
        // A junction over segment 2 hands one to each of two sides (keeping one on the belt);
        // once its outputs are full the next stack waits before it.
        struct Tunnel {
            entered: Vec<i32>,
            room: u8,
        }
        impl Surroundings for Tunnel {
            fn ending(&mut self) -> Ending {
                Ending::Blocked
            }
            fn insert(&mut self, _: &Item) -> Option<u8> {
                None
            }
            fn process(&mut self, _: i32, _: &mut Item, _: bool, _: &Live<'_>) -> Option<Process> {
                None
            }
            fn tunnel(&mut self, segment: i32, item: &mut Item) -> TunnelStep {
                self.entered.push(segment);
                if segment != 2 {
                    return TunnelStep::Pass;
                }
                for _ in 0..2 {
                    if item.count <= 1 {
                        break;
                    }
                    if self.room == 0 {
                        return TunnelStep::Hold;
                    }
                    self.room -= 1;
                    item.count -= 1;
                }
                TunnelStep::Pass
            }
        }
        let mut inv = Inventory::default();
        inv.add(Item::new("a", 5, 180, false));
        let mut world = Tunnel {
            entered: vec![],
            room: 2,
        };
        for _ in 0..40 {
            inv.tick(4, movement_speed(96.0), true, &mut world);
        }
        assert_eq!(
            world.entered,
            vec![1, 2, 3],
            "asked once per segment entered"
        );
        assert_eq!(inv.items[0].count, 3);
        let mut inv = Inventory::default();
        inv.add(Item::new("b", 5, 180, false));
        for _ in 0..40 {
            inv.tick(4, movement_speed(96.0), true, &mut world);
        }
        assert!(inv.items[0].position < 2.0, "waits before the full tunnel");
    }

    #[test]
    fn a_blocked_end_stops_items_short() {
        let mut inv = Inventory::default();
        inv.add(Item::new("a", 1, 180, false));
        let mut world = Open(Ending::Blocked);
        for _ in 0..40 {
            inv.tick(2, movement_speed(96.0), true, &mut world);
        }
        assert!((inv.items[0].position - (2.0 - 0.45)).abs() < 1e-5);
    }

    /// `o3-funnel-blocks-spout`: a pulling belt funnel stands on the depot under a spout (its
    /// collision shape fills the space); Java's spout still takes the sweet berries arriving
    /// there (`isBlocked` lets funnels through), a stone block there stops it, air does not.
    #[test]
    fn a_funnel_over_the_processing_space_never_blocks_it() {
        use crate::Block;
        for funnel in [
            Block::AndesiteBeltFunnel,
            Block::BrassBeltFunnel,
            Block::AndesiteFunnel,
            Block::BrassFunnel,
        ] {
            assert!(!processing_blocked(Some(funnel), || true), "{funnel:?}");
        }
        assert!(processing_blocked(None, || true), "a solid block");
        assert!(processing_blocked(Some(Block::Depot), || true));
        assert!(!processing_blocked(None, || false), "nothing there");
    }

    /// A machine over segment 1 holds the item at the segment's centre, then turns it into
    /// something else.
    #[test]
    fn processing_holds_items_at_the_segment_centre() {
        struct Press(u32);
        impl Surroundings for Press {
            fn ending(&mut self) -> Ending {
                Ending::Blocked
            }
            fn insert(&mut self, _: &Item) -> Option<u8> {
                None
            }
            fn process(
                &mut self,
                segment: i32,
                item: &mut Item,
                locked: bool,
                _: &Live<'_>,
            ) -> Option<Process> {
                if segment != 1 {
                    return None;
                }
                self.0 += 1;
                if !locked || self.0 < 5 {
                    return Some(Process::Hold);
                }
                if item.item == "ingot" {
                    let mut sheet = item.clone();
                    sheet.item = "sheet".into();
                    return Some(Process::Convert {
                        held: Vec::new(),
                        outputs: vec![sheet],
                    });
                }
                Some(Process::Pass)
            }
        }
        let mut inv = Inventory::default();
        inv.add(Item::new("ingot", 1, 180, false));
        let mut press = Press(0);
        // 0.2 a tick: at 1.4 it crosses the segment's centre and is held (tick 8), pressed on
        // the fifth ask (tick 12), the sheet inserted the tick after.
        for n in 1..=13 {
            let before = inv.clone();
            let ticked = inv.tick(3, movement_speed(96.0), true, &mut press);
            assert_eq!(ticked.saved_changed, !inv.saved_eq(&before), "tick {n}");
            if n == 8 {
                assert!(inv.items[0].locked);
                assert!(ticked.saved_changed);
            }
        }
        assert_eq!(inv.items.len(), 1);
        assert_eq!(inv.items[0].item, "sheet");
    }

    /// A spout whose fill made nothing used one of the held stack up (`applyToAllItems`): the
    /// belt is sent and saved with what is left, though nothing moved.
    #[test]
    fn a_held_stack_used_up_by_one_changes_the_belt() {
        struct Miss(bool);
        impl Surroundings for Miss {
            fn ending(&mut self) -> Ending {
                Ending::Blocked
            }
            fn insert(&mut self, _: &Item) -> Option<u8> {
                None
            }
            fn process(
                &mut self,
                segment: i32,
                item: &mut Item,
                _: bool,
                _: &Live<'_>,
            ) -> Option<Process> {
                if segment != 1 {
                    return None;
                }
                item.count -= u8::from(std::mem::take(&mut self.0));
                Some(Process::Hold)
            }
        }
        let mut inv = Inventory::default();
        inv.add(Item::new("bucket", 3, 0, false));
        let mut spout = Miss(false);
        for _ in 0..20 {
            inv.tick(3, movement_speed(96.0), true, &mut spout);
        }
        assert!(inv.items[0].locked);
        assert!(!inv.tick(3, movement_speed(96.0), true, &mut spout).changed);
        spout.0 = true;
        assert!(inv.tick(3, movement_speed(96.0), true, &mut spout).changed);
        assert_eq!(inv.items[0].count, 2);
    }

    /// Each stack a conversion leaves held is put back just before the segment's centre, so each
    /// is asked again as it arrives: another mod's machine leaving more than one belt item counts.
    #[test]
    fn every_stack_a_conversion_leaves_held_is_asked_again_as_it_arrives() {
        struct Split(Vec<(String, u8, bool)>);
        impl Surroundings for Split {
            fn ending(&mut self) -> Ending {
                Ending::Blocked
            }
            fn insert(&mut self, _: &Item) -> Option<u8> {
                None
            }
            fn process(
                &mut self,
                segment: i32,
                item: &mut Item,
                locked: bool,
                _: &Live<'_>,
            ) -> Option<Process> {
                if segment != 1 {
                    return None;
                }
                self.0.push((item.item.to_string(), item.count, locked));
                if item.item != "ingot" {
                    return Some(Process::Pass);
                }
                if !locked {
                    return Some(Process::Hold);
                }
                let mut a = item.processing_copy();
                a.item = "plate".into();
                a.count = 255;
                let mut b = a.clone();
                b.count = 45;
                Some(Process::Convert {
                    held: vec![a, b],
                    outputs: Vec::new(),
                })
            }
        }
        let mut inv = Inventory::default();
        inv.add(Item::new("ingot", 1, 0, false));
        let mut machine = Split(Vec::new());
        for _ in 0..60 {
            inv.tick(4, movement_speed(96.0), true, &mut machine);
        }
        for count in [255, 45] {
            assert!(
                machine.0.contains(&("plate".into(), count, false)),
                "{count}: {:?}",
                machine.0
            );
        }
        // Both went on past the machine.
        assert!(
            inv.items
                .iter()
                .all(|i| i.item == "plate" && i.position > 1.5)
        );
        assert_eq!(inv.items.len(), 2);
    }

    /// A machine is asked with the belt as it stands (Java's live `BeltInventory`): the stacks
    /// already moved this tick, the one asked and those still to move.
    #[test]
    fn a_machine_is_asked_with_the_belt_as_it_stands() {
        struct Look(Vec<(Vec<(String, f32)>, bool)>);
        impl Surroundings for Look {
            fn ending(&mut self) -> Ending {
                Ending::Blocked
            }
            fn insert(&mut self, _: &Item) -> Option<u8> {
                None
            }
            fn process(
                &mut self,
                segment: i32,
                item: &mut Item,
                _: bool,
                live: &Live<'_>,
            ) -> Option<Process> {
                if segment != 1 || item.item != "ingot" {
                    return None;
                }
                let inv = live.inventory(item);
                let mut seen: Vec<_> = inv
                    .items
                    .iter()
                    .map(|i| (i.item.to_string(), i.position))
                    .collect();
                seen.sort_by(|a, b| a.1.total_cmp(&b.1));
                self.0.push((seen, inv.positive));
                Some(Process::Hold)
            }
        }
        let at = |name: &str, position: f32| {
            let mut i = Item::new(name, 1, 0, false);
            i.position = position;
            i
        };
        let mut inv = Inventory::from_saved(
            vec![at("ahead", 3.0), at("ingot", 1.45), at("behind", 0.2)],
            true,
        );
        let mut machine = Look(Vec::new());
        let speed = movement_speed(96.0);
        inv.tick(5, speed, true, &mut machine);
        let (seen, positive) = &machine.0[0];
        assert!(*positive);
        // The one ahead has moved; the ingot and the one behind have not yet.
        assert_eq!(
            seen.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            ["behind", "ingot", "ahead"]
        );
        assert_eq!((seen[0].1, seen[1].1), (0.2, 1.45));
        assert!(seen[2].1 > 3.0);
    }

    /// `canInsertAtFromSide` counts the stacks put on while the belt's turn runs, kept apart, and
    /// `absorb` leaves those waiting to go on still waiting.
    #[test]
    fn stacks_put_on_during_the_turn_block_and_wait_to_go_on() {
        let mut live = Inventory::from_saved(Vec::new(), true);
        let mut queued = Inventory::default();
        assert!(live.can_insert_with(&queued, 1, Dir::Up, Dir::South));
        let mut put = Item::new("coal", 1, 0, false);
        put.inserted_at = 1;
        put.inserted_from = Some(Dir::Up);
        put.position = 1.5 - 1.0 / 16.0;
        queued.add(put);
        assert!(!live.can_insert_with(&queued, 1, Dir::Up, Dir::South));
        assert!(live.can_insert_with(&queued, 2, Dir::Up, Dir::South));
        live.absorb(queued);
        assert!(live.items.is_empty());
        assert_eq!(live.to_insert.len(), 1);
        assert!(!live.can_insert_at_from_side(1, Dir::Up, Dir::South));
    }

    /// A machine that converts an item as it arrives (`handleReceivedItem` calling
    /// `handleProcessingOnItem`, then HOLD): the belt's `applyToEachWithin` reaches the item only
    /// within .51 of the segment's centre, so a near one is converted and a far one only held.
    #[test]
    fn a_conversion_as_an_item_arrives_reaches_it_only_near_the_segment_centre() {
        struct Instant;
        impl Surroundings for Instant {
            fn ending(&mut self) -> Ending {
                Ending::Blocked
            }
            fn insert(&mut self, _: &Item) -> Option<u8> {
                None
            }
            fn process(
                &mut self,
                segment: i32,
                item: &mut Item,
                locked: bool,
                _: &Live<'_>,
            ) -> Option<Process> {
                if segment != 1 || locked || item.item != "ingot" {
                    return None;
                }
                let mut sheet = item.clone();
                sheet.item = "sheet".into();
                Some(Process::Convert {
                    held: Vec::new(),
                    outputs: vec![sheet],
                })
            }
        }
        // From 1.3, 0.25 a tick: it reaches the centre (1.5) 0.2 away, and is converted.
        let mut near = Inventory {
            positive: true,
            ..Inventory::default()
        };
        let mut i = Item::new("ingot", 1, 0, false);
        i.position = 1.3;
        near.items.push(i);
        near.tick(3, 0.25, true, &mut Instant);
        near.tick(3, 0.25, true, &mut Instant);
        assert_eq!(near.items.len(), 1);
        assert_eq!(near.items[0].item, "sheet");
        // From 0.6, a whole block a tick: it crosses the centre 0.9 away, and is only held.
        let mut far = Inventory {
            positive: true,
            ..Inventory::default()
        };
        let mut i = Item::new("ingot", 1, 0, false);
        i.position = 0.6;
        far.items.push(i);
        far.tick(3, 1.0, true, &mut Instant);
        assert_eq!(far.items.len(), 1);
        assert_eq!(far.items[0].item, "ingot");
        assert!(far.items[0].locked);
        assert!((far.items[0].position - (1.5 + 1.0 / 512.0)).abs() < 1e-6);
    }

    #[test]
    fn a_stack_that_stops_at_a_blocked_end_is_sent_once_and_starts_again() {
        let mut belt = Inventory {
            positive: true,
            ..Inventory::default()
        };
        let mut i = Item::new("minecraft:iron_ingot", 8, 0, false);
        i.position = 2.5;
        belt.items.push(i);
        let mut blocked = Open(Ending::Blocked);
        // Rolling toward the end of a 4-long belt: the ticks that move it report nothing new.
        let mut changes = Vec::new();
        for _ in 0..40 {
            changes.push(belt.tick(4, 0.1, true, &mut blocked).changed);
        }
        let item = &belt.items[0];
        assert!(item.stalled, "held at the end");
        assert_eq!(
            changes.iter().filter(|c| **c).count(),
            1,
            "told once, when it stopped: {changes:?}"
        );
        // Turned the other way it moves off again, and that is a change too.
        assert!(belt.tick(4, -0.1, true, &mut blocked).changed);
        assert!(!belt.items[0].stalled);
    }

    #[test]
    fn a_diagonal_belt_scrolls_in_the_bottom_pass() {
        let seg = Segment {
            facing: Dir::North,
            slope: Slope::Upward,
            part: Part::Start,
        };
        assert_eq!(partial(&seg, false), None);
        assert_eq!(partial(&seg, true), Some("create:part_belt_diagonal_start"));
        assert_eq!(scroll(&seg, -256.0, false, 0.0, true), Some(0.1875));
    }

    #[test]
    fn belts_round_trip_in_messages() {
        let mut items = Inventory {
            positive: true,
            ..Inventory::default()
        };
        let mut i = Item::new("minecraft:iron_ingot", 12, 33, false);
        i.position = 1.25;
        i.locked = true;
        items.items.push(i);
        // Each way of standing still reaches the client on its own.
        for (at_funnel, stalled) in [(true, false), (false, true)] {
            let mut i = Item::new("minecraft:gold_ingot", 3, 0, false);
            (i.at_funnel, i.stalled) = (at_funnel, stalled);
            items.items.push(i);
        }
        let c = Contents {
            controller: [4, 70, -9],
            segment: seg(Dir::West, Slope::Downward, Part::Start),
            length: 5,
            ending: Ending::Insert,
            items,
        };
        let m = encode(std::slice::from_ref(&c));
        assert_eq!(decode(&m[0]), vec![c]);
    }

    #[test]
    fn payload_budget_counts_only_whole_items_and_keeps_later_belts() {
        let item = Item::new("a".repeat(NAME_MAX), 1, 180, false);
        let long = Contents {
            controller: [1, 0, 0],
            segment: seg(Dir::South, Slope::Horizontal, Part::Start),
            length: 5,
            ending: Ending::Eject,
            items: Inventory::from_saved(vec![item; 5], true),
        };
        let gone = Contents {
            controller: [2, 0, 0],
            length: 0,
            items: Inventory::default(),
            ..long.clone()
        };
        let messages = encode(&[long.clone(), gone.clone(), long.clone()]);
        assert_eq!(messages.len(), 2);
        assert!(messages.iter().all(|m| m.len() <= 30_000));
        assert_eq!(u16::from_le_bytes([messages[0][19], messages[0][20]]), 3);
        assert_eq!(messages[0].len(), 2 * 21 + 3 * (14 + NAME_MAX));
        let mut whole = long;
        whole.items.items.truncate(3);
        assert_eq!(decode(&messages[0]), vec![whole.clone(), gone]);
        assert_eq!(decode(&messages[1]), vec![whole]);
    }

    #[test]
    fn invalid_belt_geometry_stops_decoding_after_the_valid_prefix() {
        let valid = Contents {
            controller: [29_999_999, 2031, -30_000_000],
            segment: seg(Dir::West, Slope::Horizontal, Part::Start),
            length: 1000,
            ending: Ending::Eject,
            items: Inventory::default(),
        };
        let later = Contents {
            controller: [0; 3],
            ..valid.clone()
        };
        for (controller, length) in [([30_000_000, 0, 0], 2), ([0, 2032, 0], 2), ([0; 3], 1001)] {
            let invalid = Contents {
                controller,
                length,
                ..valid.clone()
            };
            let messages = encode(&[valid.clone(), invalid, later.clone()]);
            assert_eq!(messages.len(), 1);
            assert_eq!(decode(&messages[0]), vec![valid.clone()]);
        }
    }

    #[test]
    fn handoff_extent_positions_survive_a_full_length_belt_roundtrip() {
        let end = MAX_CHAIN_LENGTH as f32 + HANDOFF_EXTRA;
        let mirrored = 16.0f32 - (16.0f32 + HANDOFF_EXTRA);
        let mut items = Vec::new();
        for position in [-HANDOFF_EXTRA, mirrored, end] {
            let item = Item::from_saved("test", 1, 180, false, [position, 0.0]);
            assert_eq!(item.position, position);
            items.push(item);
        }
        let contents = Contents {
            controller: [0; 3],
            segment: seg(Dir::East, Slope::Horizontal, Part::Start),
            length: MAX_CHAIN_LENGTH as u16,
            ending: Ending::Eject,
            items: Inventory::from_saved(items, true),
        };
        let messages = encode(std::slice::from_ref(&contents));
        assert_eq!(decode(&messages[0]), vec![contents]);
    }

    #[test]
    fn malformed_item_records_are_not_decoded() {
        let mut contents = Contents {
            controller: [0; 3],
            segment: seg(Dir::East, Slope::Upward, Part::Start),
            length: 3,
            ending: Ending::Eject,
            items: Inventory::from_saved(vec![Item::new("test", 1, 180, false)], true),
        };
        let good = encode(std::slice::from_ref(&contents)).pop().unwrap();
        for start in [21, 25] {
            for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                let mut bytes = good.clone();
                bytes[start..start + 4].copy_from_slice(&bad.to_le_bytes());
                assert!(decode(&bytes).is_empty());
            }
        }
        for position in [-2000.0f32, -2.0, 1002.0, 2000.0] {
            let mut bytes = good.clone();
            bytes[21..25].copy_from_slice(&position.to_le_bytes());
            assert!(decode(&bytes).is_empty());
        }
        let mut oversized = good;
        oversized[33..35].copy_from_slice(&((NAME_MAX + 1) as u16).to_le_bytes());
        oversized.resize(35 + NAME_MAX + 1, b'a');
        assert!(decode(&oversized).is_empty());
        contents.length = 0;
        assert!(decode(&encode(&[contents])[0]).is_empty());
    }

    #[test]
    fn saved_stack_normalizes_its_angle_and_invalid_offsets() {
        let angle = i32::MIN;
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let item = Item::from_saved("minecraft:iron_ingot", 5, angle, false, [bad, bad]);
            assert_eq!(item.angle, i32::from(i16::MIN));
            assert_eq!(item.position, 0.0);
            assert_eq!(item.side_offset, item.target_side_offset());
            assert!(item.side_offset.is_finite());
        }
        for position in [-2000.0, -2.0, 1002.0, 2000.0, f32::MAX] {
            let item = Item::from_saved("minecraft:iron_ingot", 5, angle, false, [position, 0.25]);
            assert_eq!((item.position, item.side_offset), (0.0, 0.25));
        }
        for position in [-HANDOFF_EXTRA, MAX_CHAIN_LENGTH as f32 + HANDOFF_EXTRA] {
            let item = Item::from_saved("minecraft:iron_ingot", 5, angle, false, [position, 0.25]);
            assert_eq!((item.position, item.side_offset), (position, 0.25));
        }
        let item = Item::from_saved("minecraft:iron_ingot", 5, -5, false, [0.5, f32::NAN]);
        assert_eq!(item.angle, -5);
        assert_eq!(item.side_offset, item.target_side_offset());
    }

    #[test]
    fn emptied_stack_reads_back_empty_and_clears_on_next_tick() {
        // Observed in s3-emptied-stack-saved-as-one: a 4-item iron ingot stack at 1.9708341 on a
        // 5-long belt at 32 rpm enters segment 2 where a brass tunnel empties it; that tick's save
        // holds an empty stack (`minecraft:air`, 0) that survives a stopped reload and is removed
        // on the next moving tick.
        struct TakeAll;
        impl Surroundings for TakeAll {
            fn ending(&mut self) -> Ending {
                Ending::Eject
            }
            fn insert(&mut self, _: &Item) -> Option<u8> {
                None
            }
            fn process(&mut self, _: i32, _: &mut Item, _: bool, _: &Live<'_>) -> Option<Process> {
                None
            }
            fn tunnel(&mut self, segment: i32, item: &mut Item) -> TunnelStep {
                if segment == 2 {
                    item.count = 0;
                    return TunnelStep::Hold;
                }
                TunnelStep::Pass
            }
        }
        let mut stack = Item::new("minecraft:iron_ingot", 4, 180, false);
        stack.position = 1.9708341;
        let mut inv = Inventory::from_saved(vec![stack], true);
        inv.tick(5, movement_speed(32.0), true, &mut TakeAll);
        let saved = inv.to_save();
        assert_eq!(saved.items.len(), 1);
        assert_eq!(saved.items[0].count, 0);

        let reloaded_item = Item::from_saved(
            saved.items[0].item.as_str(),
            i32::from(saved.items[0].count),
            saved.items[0].angle,
            false,
            [saved.items[0].position, saved.items[0].side_offset],
        );
        assert_eq!(reloaded_item.item, "minecraft:air");
        assert_eq!(reloaded_item.count, 0);

        let mut reloaded = Inventory::from_saved(vec![reloaded_item], true);
        reloaded.tick(5, 0.0, true, &mut TakeAll);
        assert_eq!(reloaded.items.len(), 1);
        assert_eq!(reloaded.items[0].count, 0);
        reloaded.tick(5, movement_speed(32.0), true, &mut TakeAll);
        assert!(reloaded.items.is_empty());
    }

    #[test]
    fn the_room_for_names_leaves_room_for_what_is_written_beside_them() {
        for n in [4, 40, 400] {
            let room = name_room(std::iter::repeat_n(NAME_MAX, n));
            let full = BELT_HEADER + n * (ITEM_HEADER + room);
            assert!(full <= PAYLOAD_MAX && full + n > PAYLOAD_MAX, "{n}: {room}");
        }
        assert_eq!(name_room([5, 5000, 60_000].into_iter()), NAME_MAX);
    }

    #[test]
    fn each_segment_with_another_stack_or_room_again_is_told() {
        let what = |inv: &Inventory, i: i32| {
            let stack = inv.stack_at(i).map(|s| (s.angle, s.count));
            (stack, inv.can_insert_at_from_side(i, Dir::Up, Dir::East))
        };
        let mut told = 0;
        for case in 0..400 {
            let mut rng = crate::processing::Rng::new(case * 0x9E37_79B9);
            let mut next = |n: u32| (rng.next_float() * n as f32) as u32;
            let positive = next(2) == 0;
            let mut items: Vec<Item> = (0..next(5) as i32)
                .map(|i| {
                    let mut item = Item::new("iron", next(4) as u8, i, false);
                    item.position = next(25) as f32 / 4.0;
                    item.inserted_at = next(6) as i32;
                    item.inserted_from = [None, Some(Dir::Up), Some(Dir::East)][next(3) as usize];
                    item
                })
                .collect();
            items.sort_by(|a, b| b.position.total_cmp(&a.position));
            if !positive {
                items.reverse();
            }
            let mut inv = Inventory::from_saved(items, positive);
            let rpm = [8.0, 30.0, 120.0, 256.0][next(4) as usize];
            let speed = movement_speed(if positive { rpm } else { -rpm });
            let ending = [Ending::Eject, Ending::Blocked][next(2) as usize];
            for _ in 0..200 {
                let before: Vec<_> = (0..6).map(|i| what(&inv, i)).collect();
                let out = inv.tick(6, speed, true, &mut Open(ending));
                for (i, before) in (0..6).zip(before) {
                    let after = what(&inv, i);
                    let stack = after.0.is_some() && after.0 != before.0;
                    if (stack || (after.1 && !before.1)) && !out.changed {
                        told += 1;
                        assert!(out.passed.contains(&i), "{case}: {i} {before:?} {after:?}");
                    }
                }
            }
        }
        assert!(told > 1000, "{told}");
    }

    #[test]
    fn item_stuck_at_tunnel_stops_at_99_or_01_and_clears_stalled_that_tick() {
        // Observed in t4-brass-stuck-position: a 4-item iron ingot stack at 1.9708341 moving
        // positively at 32 rpm is stuck at a brass tunnel over segment 2; Java clamps it to 1.99
        // with stalled=false that tick and stalled=true on the next. Negative belts clamp to .01.
        struct StuckAt(i32, TunnelStep);
        impl Surroundings for StuckAt {
            fn ending(&mut self) -> Ending {
                Ending::Blocked
            }
            fn insert(&mut self, _: &Item) -> Option<u8> {
                None
            }
            fn process(&mut self, _: i32, _: &mut Item, _: bool, _: &Live<'_>) -> Option<Process> {
                None
            }
            fn tunnel(&mut self, segment: i32, _: &mut Item) -> TunnelStep {
                if segment == self.0 {
                    self.1
                } else {
                    TunnelStep::Pass
                }
            }
        }
        let mut stack = Item::new("minecraft:iron_ingot", 4, 180, false);
        stack.position = 1.9708341;
        let mut inv = Inventory::from_saved(vec![stack], true);
        let mut world = StuckAt(2, TunnelStep::Stuck);
        assert!(
            inv.tick(5, movement_speed(32.0), true, &mut world)
                .saved_changed
        );
        assert_eq!(inv.items[0].position, 1.99);
        assert!(!inv.items[0].stalled);
        assert!(
            !inv.tick(5, movement_speed(32.0), true, &mut world)
                .saved_changed
        );
        assert_eq!(inv.items[0].position, 1.99);
        assert!(inv.items[0].stalled);

        // Negative belt entering segment 1 from segment 2 clamps to 2.01.
        let mut neg_stack = Item::new("minecraft:iron_ingot", 4, 180, false);
        neg_stack.position = 2.029166;
        let mut neg_inv = Inventory::from_saved(vec![neg_stack], false);
        let mut neg_world = StuckAt(1, TunnelStep::Stuck);
        neg_inv.tick(5, -movement_speed(32.0), true, &mut neg_world);
        assert_eq!(neg_inv.items[0].position, 2.01);
        assert!(!neg_inv.items[0].stalled);
        neg_inv.tick(5, -movement_speed(32.0), true, &mut neg_world);
        assert_eq!(neg_inv.items[0].position, 2.01);
        assert!(neg_inv.items[0].stalled);

        // Hold keeps the current position without clamping.
        let mut hold_stack = Item::new("minecraft:iron_ingot", 4, 180, false);
        hold_stack.position = 1.9708341;
        let mut hold_inv = Inventory::from_saved(vec![hold_stack], true);
        let mut hold_world = StuckAt(2, TunnelStep::Hold);
        hold_inv.tick(5, movement_speed(32.0), true, &mut hold_world);
        assert_eq!(hold_inv.items[0].position, 1.9708341);
        assert!(hold_inv.items[0].stalled);
    }
}

/// Whether an item entity at `position` touches the box `min`..`max` (`ItemEntity`'s box, a
/// quarter block wide and tall from its feet, against `AABB.intersects`).
pub fn item_touches(position: [f64; 3], min: [f64; 3], max: [f64; 3]) -> bool {
    const W: f64 = 0.25;
    let h = W / 2.0;
    let lo = [position[0] - h, position[1], position[2] - h];
    let hi = [position[0] + h, position[1] + W, position[2] + h];
    (0..3).all(|a| lo[a] < max[a] && hi[a] > min[a])
}

#[cfg(test)]
mod item_box_tests {
    #[test]
    fn an_item_touches_a_box_its_quarter_block_reaches() {
        let b = ([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
        assert!(super::item_touches([0.5, 0.5, 0.5], b.0, b.1));
        // Its box reaches 1/8 sideways and 1/4 up.
        assert!(super::item_touches([1.1, 0.5, 0.5], b.0, b.1));
        assert!(!super::item_touches([1.2, 0.5, 0.5], b.0, b.1));
        assert!(super::item_touches([0.5, -0.2, 0.5], b.0, b.1));
        assert!(!super::item_touches([0.5, 1.0, 0.5], b.0, b.1));
    }
}

#[cfg(test)]
mod passenger_tests {
    use super::*;

    const STATE: Segment = Segment {
        facing: Dir::South,
        slope: Slope::Horizontal,
        part: Part::Middle,
    };
    const HERE: [i32; 3] = [4, 70, 4];
    const ELSEWHERE: [i32; 3] = [9, 70, 9];

    fn turning(ids: &[u32]) -> Passengers {
        let mut passengers = Passengers::default();
        passengers.tick(true, true, |_| true);
        for &id in ids {
            passengers.inside(id, HERE, STATE, HERE);
        }
        passengers
    }

    fn info(passengers: &Passengers, id: u32) -> TransportedEntityInfo {
        passengers.0.as_ref().unwrap()[&id]
    }

    fn carries(passengers: &Passengers) -> impl Fn(u32) -> bool + '_ {
        |id| passengers.contains(id)
    }

    #[test]
    fn a_belt_is_whole_only_to_a_query_with_no_entity_no_controller_or_a_passenger() {
        let carried = turning(&[7]);
        assert!(collides_whole(Some(7), Some(&carries(&carried))));
        assert!(!collides_whole(Some(8), Some(&carries(&carried))));
        assert!(collides_whole(None, Some(&carries(&carried))));
        assert!(collides_whole(Some(8), None));
        // A controller that never ran has no map, so it carries nobody.
        let never = Passengers::default();
        assert!(!collides_whole(Some(7), Some(&carries(&never))));
    }

    #[test]
    fn nobody_joins_before_the_belt_has_turned() {
        let mut passengers = Passengers::default();
        assert!(!passengers.inside(7, HERE, STATE, HERE));
        assert_eq!(
            passengers.tick(false, true, |_| true),
            PassengersTurn::default()
        );
        assert!(!passengers.inside(7, HERE, STATE, HERE));
        assert!(!passengers.tick(true, true, |_| true).left);
        assert!(passengers.inside(7, HERE, STATE, HERE));
        assert!(!passengers.inside(7, HERE, STATE, HERE));
    }

    #[test]
    fn a_passenger_out_of_contact_is_kept_two_ticks_on_a_flat_belt_and_four_on_a_slope() {
        for (horizontal, stays) in [(true, 2), (false, 4)] {
            let mut passengers = turning(&[7]);
            for tick in 0..stays {
                assert!(
                    !passengers.tick(true, horizontal, |_| true).left,
                    "tick {tick}"
                );
                assert!(passengers.contains(7));
            }
            assert!(passengers.tick(true, horizontal, |_| true).left);
            assert!(!passengers.contains(7));
        }
    }

    #[test]
    fn contact_starts_a_passenger_counting_again_at_the_segment_it_touched() {
        let mut passengers = turning(&[7]);
        passengers.tick(true, true, |_| true);
        assert_eq!(info(&passengers, 7).ticks_since_last_collision, 1);
        // Out of contact for a tick, it touches another segment than the one it stands in:
        // `refresh` only when it is in that segment's block or had been out of contact.
        assert!(!passengers.inside(7, ELSEWHERE, STATE, HERE));
        let touched = info(&passengers, 7);
        assert_eq!(touched.ticks_since_last_collision, 0);
        assert_eq!(touched.last_collided_pos, ELSEWHERE);
        // Touching a second segment the same tick keeps the first, unless it is the one it
        // stands in.
        assert!(!passengers.inside(7, HERE, STATE, ELSEWHERE));
        assert_eq!(info(&passengers, 7).last_collided_pos, ELSEWHERE);
        assert!(!passengers.inside(7, HERE, STATE, HERE));
        assert_eq!(info(&passengers, 7).last_collided_pos, HERE);
    }

    #[test]
    fn a_turn_hands_back_each_passenger_with_where_it_last_touched() {
        let mut passengers = turning(&[7]);
        let uphill = Segment {
            slope: Slope::Upward,
            ..STATE
        };
        passengers.inside(7, ELSEWHERE, uphill, ELSEWHERE);
        passengers.tick(true, true, |_| true);
        let turn = passengers.tick(true, true, |_| true);
        assert_eq!(
            turn.carried,
            [(
                7,
                TransportedEntityInfo {
                    ticks_since_last_collision: 2,
                    last_collided_pos: ELSEWHERE,
                    last_collided_state: uphill,
                }
            )]
        );
    }

    #[test]
    fn a_passenger_that_is_blocked_does_not_run_out() {
        let mut passengers = turning(&[7]);
        for _ in 0..10 {
            for (id, _) in passengers.tick(true, true, |_| true).carried {
                passengers.blocked(id);
            }
            assert_eq!(info(&passengers, 7).ticks_since_last_collision, 0);
        }
        assert!(passengers.contains(7));
        passengers.tick(true, true, |_| true);
        passengers.tick(true, true, |_| true);
        assert!(passengers.tick(true, true, |_| true).left);
    }

    #[test]
    fn a_passenger_that_cannot_be_transported_leaves_at_once() {
        let mut passengers = turning(&[7, 8]);
        let turn = passengers.tick(true, true, |id| id != 8);
        assert!(turn.left);
        assert_eq!(turn.carried.iter().map(|c| c.0).collect::<Vec<_>>(), [7]);
        assert!(passengers.contains(7) && !passengers.contains(8));
        assert_eq!(passengers.ids().collect::<Vec<_>>(), [7]);
    }

    #[test]
    fn a_belts_passengers_are_told_to_clients_as_its_controller_and_ids() {
        let passengers = turning(&[9, 3]);
        let bytes = encode_passengers([1, -2, 3], &passengers);
        assert_eq!(
            bytes,
            [
                1, 0, 0, 0, 254, 255, 255, 255, 3, 0, 0, 0, 3, 0, 0, 0, 9, 0, 0, 0
            ]
        );
        let (controller, told) = decode_passengers(&bytes).unwrap();
        assert_eq!(controller, [1, -2, 3]);
        assert_eq!(told, [3, 9]);
        assert!(decode_passengers(&bytes[..13]).is_none());
        assert!(decode_passengers(&bytes[..11]).is_none());
        let (_, none) = decode_passengers(&bytes[..12]).unwrap();
        assert!(none.is_empty());
    }

    #[test]
    fn processor_side_position_checks_height_overflow() {
        assert_eq!(ProcessorSide::Above.position([1, i32::MAX, 2]), None);
        assert_eq!(ProcessorSide::Above.position([1, i32::MAX - 1, 2]), None);
        assert_eq!(
            ProcessorSide::Above.position([1, i32::MAX - 2, 2]),
            Some([1, i32::MAX, 2])
        );
        assert_eq!(ProcessorSide::Below.position([1, i32::MIN, 2]), None);
        assert_eq!(
            ProcessorSide::Below.position([1, i32::MIN + 1, 2]),
            Some([1, i32::MIN, 2])
        );
    }
}

#[cfg(test)]
mod casing_tests {
    use super::*;

    /// An addon's casing, as `create::api::blocks::register_belt_casing` keeps it.
    const STEEL: CasingMaterial = CasingMaterial {
        block: "alloyed:steel_casing",
        item: "alloyed:steel_casing",
        sprite: "alloyed:block/steel_belt_casing",
        cover_x: "alloyed:block/belt_cover/steel_belt_cover_x",
        cover_z: "alloyed:block/belt_cover/steel_belt_cover_z",
    };
    const BRONZE: CasingMaterial = CasingMaterial {
        block: "alloyed:bronze_casing",
        item: "alloyed:bronze_casing",
        sprite: "alloyed:block/bronze_belt_casing",
        cover_x: "alloyed:block/belt_cover/bronze_belt_cover_x",
        cover_z: "alloyed:block/belt_cover/bronze_belt_cover_z",
    };

    fn addons(id: &str) -> Option<CasingMaterial> {
        [STEEL, BRONZE].into_iter().find(|m| m.block == id)
    }

    fn none(_: &str) -> Option<CasingMaterial> {
        None
    }

    fn every_segment() -> impl Iterator<Item = Segment> {
        let slopes = [
            Slope::Horizontal,
            Slope::Upward,
            Slope::Downward,
            Slope::Vertical,
            Slope::Sideways,
        ];
        let parts = [Part::Start, Part::Middle, Part::End, Part::Pulley];
        let facings = [Dir::North, Dir::South, Dir::East, Dir::West];
        slopes.into_iter().flat_map(move |slope| {
            parts.into_iter().flat_map(move |part| {
                facings.into_iter().map(move |facing| Segment {
                    facing,
                    slope,
                    part,
                })
            })
        })
    }

    /// Saves from before addon casings keep `andesite` and `brass`, and read the same; the enum
    /// names `CasingType` writes read too.
    #[test]
    fn old_saves_keep_andesite_and_brass() {
        for (saved, m) in [
            ("andesite", ANDESITE_CASING),
            ("brass", BRASS_CASING),
            ("ANDESITE", ANDESITE_CASING),
            ("BRASS", BRASS_CASING),
        ] {
            assert_eq!(saved_casing(saved, none), SavedCasing::Known(m), "{saved}");
            assert_eq!(
                saved_casing(saved, addons),
                SavedCasing::Known(m),
                "{saved}"
            );
        }
        assert_eq!(saved_name(&ANDESITE_CASING), "andesite");
        assert_eq!(saved_name(&BRASS_CASING), "brass");
        for saved in ["", "none", "NONE"] {
            assert_eq!(saved_casing(saved, addons), SavedCasing::None, "{saved:?}");
        }
    }

    /// An addon's casing is kept by its namespaced block id and read back as itself.
    #[test]
    fn an_addon_casing_is_saved_by_its_block_id() {
        for m in [STEEL, BRONZE] {
            assert_eq!(saved_name(&m), m.block);
            assert_eq!(saved_casing(saved_name(&m), addons), SavedCasing::Known(m));
        }
    }

    /// An id no registered casing has stays as it is, and isn't read as brass, andesite or any
    /// other casing (it is only drawn with the brass model: `casing_draw_saved`).
    #[test]
    fn an_unknown_casing_id_is_kept_and_is_no_other_casing() {
        for saved in ["alloyed:steel_casing", "gone:casing", "copper"] {
            assert_eq!(saved_casing(saved, none), SavedCasing::Unknown(saved));
        }
        assert_eq!(
            saved_casing("gone:casing", addons),
            SavedCasing::Unknown("gone:casing")
        );
        // A lookup that answers with another block's casing isn't believed.
        let wrong = |_: &str| Some(STEEL);
        assert_eq!(
            saved_casing("alloyed:bronze_casing", wrong),
            SavedCasing::Unknown("alloyed:bronze_casing")
        );
        assert_eq!(
            casing_block(&SavedCasing::Unknown("gone:casing")),
            Some("gone:casing")
        );
        assert_eq!(casing_block(&SavedCasing::None), None);
        assert_eq!(
            casing_block(&SavedCasing::Known(BRASS_CASING)),
            Some("create:brass_casing")
        );
    }

    /// `BeltBlock.useItemOn`: Create's casings first, then each addon's own item.
    #[test]
    fn each_casing_item_cases_in_its_own_material() {
        let addons = [STEEL, BRONZE];
        assert_eq!(
            casing_for_item("create:andesite_casing", &addons),
            Some(ANDESITE_CASING)
        );
        assert_eq!(
            casing_for_item("create:brass_casing", &addons),
            Some(BRASS_CASING)
        );
        assert_eq!(
            casing_for_item("alloyed:steel_casing", &addons),
            Some(STEEL)
        );
        assert_eq!(
            casing_for_item("alloyed:bronze_casing", &addons),
            Some(BRONZE)
        );
        assert_eq!(casing_for_item("alloyed:steel_casing", &[]), None);
        assert_eq!(casing_for_item("minecraft:stone", &addons), None);
    }

    /// `BeltModel.getQuads`: every slope, part and facing draws the same casing model for each
    /// material; only the sprite differs (none for brass), and the cover shows on a covered
    /// horizontal segment alone, along its axis, in the material's own model.
    #[test]
    fn every_segment_draws_its_material_s_sprite_and_cover() {
        for seg in every_segment() {
            for m in [ANDESITE_CASING, BRASS_CASING, STEEL, BRONZE] {
                for covered in [false, true] {
                    let d = casing_draw(&seg, &m, covered);
                    assert_eq!(d.model, casing_model(&seg), "{seg:?}");
                    let sprite = (m != BRASS_CASING).then_some(m.sprite);
                    assert_eq!(d.sprite, sprite, "{seg:?} {m:?}");
                    let cover = match (covered, seg.slope, seg.facing.axis()) {
                        (true, Slope::Horizontal, Axis::X) => Some(m.cover_x),
                        (true, Slope::Horizontal, _) => Some(m.cover_z),
                        _ => None,
                    };
                    assert_eq!(d.cover, cover, "{seg:?} {m:?} {covered}");
                }
            }
        }
        // Create's own covers are the ones it had.
        let flat_x = Segment {
            facing: Dir::East,
            slope: Slope::Horizontal,
            part: Part::Middle,
        };
        let flat_z = Segment {
            facing: Dir::North,
            ..flat_x
        };
        let covers: Vec<_> = [ANDESITE_CASING, BRASS_CASING]
            .iter()
            .flat_map(|m| [flat_x, flat_z].map(|s| casing_draw(&s, m, true).cover.unwrap()))
            .collect();
        assert_eq!(covers, COVER_MODELS);
    }

    /// `BeltModel.getQuads` for a `casing=true` segment with no casing name or an unknown one:
    /// Create's brass casing model as it is, with no sprite swapped and no cover even where a
    /// block stands on it; a known casing still draws its own sprite and cover.
    #[test]
    fn no_or_unknown_saved_casing_draws_brass_without_a_cover() {
        for seg in every_segment() {
            for covered in [false, true] {
                for saved in [SavedCasing::None, SavedCasing::Unknown("gone:casing")] {
                    let d = casing_draw_saved(&seg, &saved, covered);
                    assert_eq!(d.model, casing_model(&seg), "{seg:?} {saved:?}");
                    assert_eq!(d.sprite, None, "{seg:?} {saved:?}");
                    assert_eq!(d.cover, None, "{seg:?} {saved:?} {covered}");
                    assert_eq!(d, casing_draw(&seg, &BRASS_CASING, false));
                }
                for m in [ANDESITE_CASING, BRASS_CASING, STEEL, BRONZE] {
                    assert_eq!(
                        casing_draw_saved(&seg, &SavedCasing::Known(m), covered),
                        casing_draw(&seg, &m, covered),
                        "{seg:?} {m:?} {covered}"
                    );
                }
            }
        }
        // A known addon casing over a covered horizontal segment keeps its sprite and cover.
        let flat = Segment {
            facing: Dir::East,
            slope: Slope::Horizontal,
            part: Part::Middle,
        };
        let d = casing_draw_saved(&flat, &SavedCasing::Known(STEEL), true);
        assert_eq!(d.sprite, Some(STEEL.sprite));
        assert_eq!(d.cover, Some(STEEL.cover_x));
    }
}
