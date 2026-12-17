//! Create's funnels (`FunnelBlock`, `FunnelBlockEntity`) on an inventory: extracting, a stack
//! leaves the inventory behind every 9 ticks (`startCooldown`'s 8, counted down) while nothing
//! lies in front; inserting, items that land on it go into the inventory. Belt funnels
//! (`BeltFunnelBlock`, `BeltFunnelInteractionHandler`): a funnel over a belt takes the items
//! passing it into the inventory behind it, or puts that inventory's items onto the belt.

use crate::kinetics::Dir;
use crate::sound::Played;

/// `AllSoundEvents.FUNNEL_FLAP`'s events, at their relative volumes and pitches.
pub const FLAP: [(&str, f32, f32); 2] = [
    ("minecraft:entity.item_frame.rotate_item", 0.125, 1.5),
    ("minecraft:block.wool.break", 0.0425, 0.75),
];

/// `FunnelBlockEntity.flap` on the client that hears it: the flap's sound at volume and pitch 1.
/// `BeltTunnelBlockEntity.flap` only swings the tunnel's.
pub fn flap_sound(tunnel: bool) -> Vec<Played> {
    if tunnel {
        return Vec::new();
    }
    crate::sound::entry(&FLAP, 1.0, 1.0)
}

/// Whether a funnel facing `facing` is told to flap: one that gives items out always is
/// (`activateExtractor`), one that takes them in only when it has a flap (`hasFlap`: facing
/// sideways).
pub fn flaps(facing: Dir, inward: bool) -> bool {
    !inward || has_flap(facing)
}

/// `FunnelBlockEntity.hasFlap`: one facing up or down has none to swing.
pub fn has_flap(facing: Dir) -> bool {
    facing.axis() != crate::kinetics::Axis::Y
}

/// Whether a client that last heard of a funnel's flap at game time `seen` hears of a new one with
/// that at `at`: a chunk brings the last flap of a funnel long at rest, which is past.
pub fn new_flap(seen: Option<i32>, at: i32, with_chunk: bool) -> bool {
    !with_chunk && seen != Some(at)
}

/// Whether `block` is a funnel (`AbstractFunnelBlock.isFunnel`).
pub fn is_funnel(block: crate::Block) -> bool {
    use crate::Block;
    matches!(
        block,
        Block::AndesiteFunnel
            | Block::BrassFunnel
            | Block::AndesiteBeltFunnel
            | Block::BrassBeltFunnel
    )
}

/// `defaultExtractionTimer`.
pub const EXTRACTION_COOLDOWN: u32 = 8;

/// `FunnelBlockEntity.extractionCooldown`.
pub fn cooldown(due: u64, now: u64) -> u32 {
    if due == u64::MAX || due <= now + 1 {
        return 0;
    }
    (due - now - 1).min(u64::from(u32::MAX)) as u32
}

/// `FunnelBlockEntity.read`'s `TransferCooldown`.
pub fn due_after(cooldown: u32, now: u64) -> u64 {
    now + 1 + u64::from(cooldown)
}

impl crate::world::CreateWorld {
    /// `FunnelBlockEntity.startCooldown`.
    pub fn schedule_funnel(&mut self, dim: usize, pos: [i32; 3], due: u64, now: u64) {
        let d = &mut self.dims[dim];
        let Some(at) = d.funnels.get_mut(&pos) else {
            return;
        };
        *at = due;
        if cooldown(due, now) > 0 {
            d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        }
    }

    /// `filtering.withCallback(invVersionTracker.reset)`: a dormant funnel at `pos` looks at its
    /// inventory again; one counting down its `extractionCooldown` keeps counting.
    pub fn wake_funnel(&mut self, dim: usize, pos: [i32; 3]) {
        if let Some(due) = self.dims[dim].funnels.get_mut(&pos)
            && *due == u64::MAX
        {
            *due = 0;
        }
    }

    /// Whether the funnel at `pos` has acquired its target inventory capability
    /// (`InvManipulationBehaviour.targetCapability != null`): false after placement, load or a
    /// neighbour change behind it until its own turn in `BlockEntityTicks`.
    pub fn funnel_inv_ready(&self, dim: usize, pos: [i32; 3]) -> bool {
        !self.dims[dim].funnel_inv_pending.contains(&pos)
    }

    /// `FunnelBlockEntity.write`'s `TransferCooldown` for the funnel at `pos` at game time `now`.
    pub fn saved_funnel_cooldown(&self, dim: usize, pos: [i32; 3], now: u64) -> Option<u32> {
        self.dims[dim]
            .funnels
            .get(&pos)
            .map(|&due| cooldown(due, now))
    }

    /// `FunnelBlockEntity.write`'s `TransferCooldown`.
    pub fn column_funnels(&self, dim: usize, cx: i32, cz: i32, now: u64) -> Vec<([i32; 3], u32)> {
        let mut out: Vec<_> = self.dims[dim]
            .funnels
            .iter()
            .filter(|(p, _)| (p[0] >> 4, p[2] >> 4) == (cx, cz))
            .map(|(p, &due)| (*p, cooldown(due, now)))
            .filter(|&(_, c)| c > 0)
            .collect();
        out.sort_by_key(|e| e.0);
        out
    }

    /// `FunnelBlockEntity.read`'s `TransferCooldown`.
    pub fn load_funnels(
        &mut self,
        dim: usize,
        now: u64,
        saved: impl Iterator<Item = ([i32; 3], u32)>,
    ) {
        let d = &mut self.dims[dim];
        d.funnel_saved
            .extend(saved.map(|(p, c)| (p, due_after(c, now))));
    }
}

/// `FunnelBlockEntity.getAmountToExtract`, up to (no filter set): an andesite funnel's filter
/// is never active (`supportsFiltering`), so it moves one item at a time; a brass funnel's empty
/// filter allows a stack.
pub fn amount(brass: bool) -> u32 {
    if brass { 64 } else { 1 }
}

/// Where an extracted stack appears and how it moves (`activateExtractor`).
pub fn output(pos: [i32; 3], facing: Dir) -> ([f64; 3], [f64; 3]) {
    let o = facing.offset().map(f64::from);
    let vertical = facing.axis() == crate::kinetics::Axis::Y;
    let scale = match facing {
        Dir::Up => 0.15,
        Dir::Down => 0.5,
        _ => 0.25,
    };
    let mut at = [0, 1, 2].map(|a| f64::from(pos[a]) + 0.5 + o[a] * scale);
    if !vertical {
        at[1] -= 0.45;
    }
    let motion = if facing == Dir::Up {
        [0.0, 0.25, 0.0]
    } else {
        [0.0; 3]
    };
    (at, motion)
}

/// `BeltFunnelBlock.Shape`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BeltShape {
    #[default]
    Retracted,
    Extended,
    Pushing,
    Pulling,
}

impl BeltShape {
    pub fn read(v: &str) -> Option<BeltShape> {
        Some(match v {
            "retracted" => BeltShape::Retracted,
            "extended" => BeltShape::Extended,
            "pushing" => BeltShape::Pushing,
            "pulling" => BeltShape::Pulling,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            BeltShape::Retracted => "retracted",
            BeltShape::Extended => "extended",
            BeltShape::Pushing => "pushing",
            BeltShape::Pulling => "pulling",
        }
    }
}

/// `BeltFunnelBlock.getShapeForPosition`: across a belt below it (`belt`, its facing) it is
/// retracted, else perpendicular: pushing when extracting, pulling when not.
pub fn shape_for_position(belt: Option<Dir>, facing: Dir, extracting: bool) -> BeltShape {
    match belt {
        Some(b) if b.axis() == facing.axis() => BeltShape::Retracted,
        _ if extracting => BeltShape::Pushing,
        _ => BeltShape::Pulling,
    }
}

/// `BeltFunnelBlock.updateShape` on a valid belt: the shape its place gives, except that a
/// wrenched state is kept (pulling over pushing, extended over retracted).
pub fn updated_shape(current: BeltShape, updated: BeltShape) -> BeltShape {
    match (current, updated) {
        (BeltShape::Pulling, BeltShape::Pushing) | (BeltShape::Extended, BeltShape::Retracted) => {
            current
        }
        _ => updated,
    }
}

/// `FunnelBlockEntity.Mode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Invalid,
    Paused,
    Collect,
    PushingToBelt,
    TakingFromBelt,
    Extract,
}

/// `determineCurrentMode` for a belt funnel: pulling takes, pushing puts; otherwise by the way
/// the belt below moves (`movement`, None without a belt): with its facing it puts.
pub fn belt_mode(powered: bool, shape: BeltShape, movement: Option<Dir>, facing: Dir) -> Mode {
    if powered {
        return Mode::Paused;
    }
    match shape {
        BeltShape::Pulling => Mode::TakingFromBelt,
        BeltShape::Pushing => Mode::PushingToBelt,
        _ => match movement {
            Some(m) if m == facing => Mode::PushingToBelt,
            Some(_) => Mode::TakingFromBelt,
            None => Mode::Invalid,
        },
    }
}

/// A belt funnel as a belt sees it over one of its segments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnBelt {
    pub facing: Dir,
    pub shape: BeltShape,
    pub powered: bool,
}

/// What `checkForFunnels` does at one segment for an item moving to `next`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Check {
    /// Not a funnel that takes from this belt: look at the next segment.
    Skip,
    /// The item has not reached the funnel's entry: stop looking (`return false`).
    Stop,
    /// It reached the entry at `entry`; a `blocking` funnel (facing against the belt) holds it
    /// there.
    Crossed { blocking: bool, entry: f32 },
}

/// `BeltFunnelInteractionHandler.checkForFunnels` for the funnel `f` over `segment`, the belt
/// moving toward `movement` (positive along its offsets or not).
pub fn check(f: &OnBelt, movement: Dir, positive: bool, segment: i32, next: f32) -> Check {
    let blocking = f.facing == movement.opposite();
    if f.facing == movement || f.shape == BeltShape::Pushing {
        return Check::Skip;
    }
    let mut entry = segment as f32 + 0.5;
    if f.shape == BeltShape::Extended {
        entry += 0.499 * if positive { -1.0 } else { 1.0 };
    }
    let crossed = (next > entry && positive) || (next < entry && !positive);
    if !crossed {
        return Check::Stop;
    }
    Check::Crossed { blocking, entry }
}

/// The segments `checkForFunnels` looks at, in order: from the item's own (clamped to the
/// belt) while the segment is not past `next`.
pub fn segments(
    position: f32,
    next: f32,
    positive: bool,
    length: i32,
) -> impl Iterator<Item = i32> {
    let first = (position.floor() as i32).clamp(0, (length - 1).max(0));
    let step = if positive { 1 } else { -1 };
    (0..).map(move |i| first + i * step).take_while(move |&s| {
        if positive {
            s as f32 <= next
        } else {
            (s + 1) as f32 >= next
        }
    })
}

/// The inventory a funnel facing `facing` works on: the block behind it.
pub fn behind(pos: [i32; 3], facing: Dir) -> [i32; 3] {
    let o = facing.offset();
    [pos[0] - o[0], pos[1] - o[1], pos[2] - o[2]]
}

/// `FunnelFilterSlotPositioning`: where a brass funnel facing `facing` (a belt funnel: its
/// `shape`) shows its filter slot on `side`, in the block; None on a side without one
/// (`isSideActive`: the front, any side of a vertical funnel, the top of an extended belt
/// funnel).
pub fn filter_slot(facing: Dir, shape: Option<BeltShape>, side: Dir) -> Option<[f64; 3]> {
    use crate::board::sided_offset;
    let px = |x: f64, y: f64, z: f64| [x / 16.0, y / 16.0, z / 16.0];
    let vertical = facing.axis() == crate::kinetics::Axis::Y;
    let active = if vertical {
        side.axis() != crate::kinetics::Axis::Y
    } else if shape == Some(BeltShape::Extended) {
        side == Dir::Up
    } else {
        side == facing
    };
    if !active {
        return None;
    }
    Some(match shape {
        Some(BeltShape::Extended) => sided_offset(px(8.0, 15.5, 13.0), facing),
        Some(BeltShape::Pulling | BeltShape::Pushing) => sided_offset(px(8.0, 12.0, 8.675), side),
        Some(BeltShape::Retracted) => sided_offset(px(8.0, 13.0, 7.5), side),
        None if vertical => {
            let y = if facing == Dir::Down { 14.0 } else { 2.0 };
            sided_offset(px(8.0, y, 15.5), side)
        }
        None => sided_offset(px(8.0, 12.2, 8.55), side),
    })
}

/// `FunnelBlock.entityInside`'s test for an item at `at` in the funnel at `pos` facing `facing`:
/// on the open side of its opening (the centre moved a quarter block toward its back), seen
/// along its facing.
pub fn past_opening(pos: [i32; 3], facing: Dir, at: [f64; 3]) -> bool {
    past_opening_by(pos, facing, at, 0.25)
}

/// [`past_opening`] with the opening `inset` in from the centre (a package's is an eighth).
pub fn past_opening_by(pos: [i32; 3], facing: Dir, at: [f64; 3], inset: f64) -> bool {
    let o = facing.offset();
    let open = [0, 1, 2].map(|i| f64::from(pos[i]) + 0.5 - f64::from(o[i]) * inset);
    let i = match facing.axis() {
        crate::kinetics::Axis::X => 0,
        crate::kinetics::Axis::Y => 1,
        crate::kinetics::Axis::Z => 2,
    };
    let diff = at[i] - open[i];
    // `if (projectedDiff < 0 == positive) return`.
    (diff < 0.0) != facing.positive()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_save_writes_the_live_transfer_cooldown() {
        // Seed 9767: the funnel's record says `TransferCooldown` 5, but its cooldown has run down
        // to its due tick 129; saved at game time 128, Java writes 0, and the record's 5 would
        // come back as 4 a tick after the load.
        let mut w = crate::world::CreateWorld::new(crate::world::StateTable::new(
            10,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        ));
        let at = [0, 9, 1];
        w.dims[0].funnels.insert(at, 129);
        assert_eq!(w.saved_funnel_cooldown(0, at, 128), Some(0));
        assert_eq!(cooldown(super::due_after(5, 128), 129), 4);
        w.dims[0].funnels.insert(at, super::due_after(5, 120));
        assert_eq!(w.saved_funnel_cooldown(0, at, 123), Some(2));
        assert_eq!(w.saved_funnel_cooldown(0, [0, 9, 2], 128), None);
    }

    #[test]
    fn a_filter_change_keeps_the_extraction_cooldown() {
        // Seed 2471: a brass belt funnel that just pushed 5 gold onto its belt saves
        // `TransferCooldown` 7 after tick 106; its amount set to 62 then, Java saves 6 after 107.
        use super::{cooldown, due_after};
        let mut w = crate::world::CreateWorld::new(crate::world::StateTable::new(
            10,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        ));
        let at = [0, 9, 4];
        w.dims[0].funnels.insert(at, due_after(7, 106));
        w.wake_funnel(0, at);
        assert_eq!(cooldown(w.dims[0].funnels[&at], 107), 6);
        w.dims[0].funnels.insert(at, u64::MAX);
        w.wake_funnel(0, at);
        assert_eq!(w.dims[0].funnels[&at], 0);
    }

    #[test]
    fn funnels_take_items_on_their_open_side() {
        use super::past_opening;
        use crate::kinetics::Dir;
        // A floor funnel: its opening a quarter block up from the centre.
        assert!(past_opening([0, 0, 0], Dir::Up, [0.5, 0.3, 0.5]));
        assert!(!past_opening([0, 0, 0], Dir::Up, [0.5, 0.2, 0.5]));
        // A wall funnel facing north takes what lies north of z 0.75.
        assert!(past_opening([0, 0, 0], Dir::North, [0.5, 0.5, 0.6]));
        assert!(!past_opening([0, 0, 0], Dir::North, [0.5, 0.5, 0.9]));
    }

    use super::*;

    #[test]
    fn a_funnels_filter_slot_is_on_its_front_or_around_a_vertical_one() {
        // A funnel facing east: on the east face, 12.2 px up, 8.55 px out from the centre line.
        let s = filter_slot(Dir::East, None, Dir::East).unwrap();
        assert!((s[0] - 8.55 / 16.0).abs() < 1e-9 && (s[1] - 12.2 / 16.0).abs() < 1e-9);
        assert!(filter_slot(Dir::East, None, Dir::North).is_none());
        // A funnel facing up: on each horizontal side, 2 px up; none on top.
        assert!(filter_slot(Dir::Up, None, Dir::North).is_some());
        assert!(filter_slot(Dir::Up, None, Dir::Up).is_none());
        // An extended belt funnel: on top only.
        assert!(filter_slot(Dir::North, Some(BeltShape::Extended), Dir::Up).is_some());
        assert!(filter_slot(Dir::North, Some(BeltShape::Extended), Dir::North).is_none());
    }

    #[test]
    fn stacks_come_out_in_front() {
        let (at, v) = output([0, 0, 0], Dir::East);
        assert_eq!(at, [0.75, 0.04999999999999999, 0.5]);
        assert_eq!(v, [0.0; 3]);
        assert_eq!(output([0, 0, 0], Dir::Up).1, [0.0, 0.25, 0.0]);
    }

    #[test]
    fn belt_funnel_shapes_follow_the_belt_and_keep_wrenched_states() {
        // Across a belt running north-south a funnel facing north is retracted; one facing east
        // sits beside it: pushing when it extracts, pulling when it inserts.
        assert_eq!(
            shape_for_position(Some(Dir::South), Dir::North, true),
            BeltShape::Retracted
        );
        assert_eq!(
            shape_for_position(Some(Dir::South), Dir::East, true),
            BeltShape::Pushing
        );
        assert_eq!(
            shape_for_position(None, Dir::East, false),
            BeltShape::Pulling
        );
        assert_eq!(
            updated_shape(BeltShape::Extended, BeltShape::Retracted),
            BeltShape::Extended
        );
        assert_eq!(
            updated_shape(BeltShape::Pulling, BeltShape::Pushing),
            BeltShape::Pulling
        );
        assert_eq!(
            updated_shape(BeltShape::Pushing, BeltShape::Retracted),
            BeltShape::Retracted
        );
        // Retracted over a belt moving the way it faces: it puts items on; against it, takes.
        assert_eq!(
            belt_mode(false, BeltShape::Retracted, Some(Dir::North), Dir::North),
            Mode::PushingToBelt
        );
        assert_eq!(
            belt_mode(false, BeltShape::Retracted, Some(Dir::South), Dir::North),
            Mode::TakingFromBelt
        );
        assert_eq!(
            belt_mode(true, BeltShape::Pulling, None, Dir::North),
            Mode::Paused
        );
        assert_eq!(amount(false), 1);
        assert_eq!(amount(true), 64);
    }

    #[test]
    fn items_cross_a_funnel_at_its_entry() {
        let f = OnBelt {
            facing: Dir::North,
            shape: BeltShape::Retracted,
            powered: false,
        };
        // A belt moving south (positive z): the funnel faces against it and blocks at 2.5.
        assert_eq!(check(&f, Dir::South, true, 2, 2.4), Check::Stop);
        assert_eq!(
            check(&f, Dir::South, true, 2, 2.6),
            Check::Crossed {
                blocking: true,
                entry: 2.5
            }
        );
        // Extended, the entry is nearly half a segment earlier.
        let e = OnBelt {
            shape: BeltShape::Extended,
            ..f
        };
        assert_eq!(
            check(&e, Dir::South, true, 2, 2.1),
            Check::Crossed {
                blocking: true,
                entry: 2.001
            }
        );
        // Facing the way the belt moves: not a taker.
        assert_eq!(check(&f, Dir::North, false, 2, 2.4), Check::Skip);
        // A pulling funnel beside the belt takes as items pass under it.
        let side = OnBelt {
            facing: Dir::East,
            shape: BeltShape::Pulling,
            powered: false,
        };
        assert_eq!(
            check(&side, Dir::South, true, 0, 0.7),
            Check::Crossed {
                blocking: false,
                entry: 0.5
            }
        );
        assert_eq!(segments(1.2, 2.6, true, 4).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(segments(2.7, 1.9, false, 4).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(segments(3.9, 4.0, true, 4).collect::<Vec<_>>(), [3, 4]);
    }

    /// A funnel's flap is an item frame's turn and a little wool, at volume and pitch 1; a
    /// tunnel's is silent.
    #[test]
    fn a_funnel_flap_sounds_like_a_turning_item_frame_and_a_tunnels_is_silent() {
        assert_eq!(
            flap_sound(false),
            vec![
                ("minecraft:entity.item_frame.rotate_item", 0.125, 1.5),
                ("minecraft:block.wool.break", 0.0425, 0.75),
            ]
        );
        assert!(flap_sound(true).is_empty());
    }

    /// `activateExtractor` flaps without asking `hasFlap`; what takes items in asks it.
    #[test]
    fn a_vertical_funnel_flaps_giving_items_out_only() {
        for d in Dir::ALL {
            assert!(flaps(d, false), "{d:?} out");
            assert_eq!(flaps(d, true), !matches!(d, Dir::Up | Dir::Down), "{d:?}");
        }
    }

    #[test]
    fn a_flap_that_came_with_its_chunk_is_past() {
        assert!(!new_flap(None, 4, true));
        assert!(!new_flap(Some(3), 4, true));
        assert!(!new_flap(Some(4), 4, false), "another change of its data");
        assert!(new_flap(Some(3), 4, false));
        assert!(new_flap(None, 1, false), "its first");
    }
}
