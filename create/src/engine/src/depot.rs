//! Create's depot (`DepotBehaviour`, `SharedDepotBlockMethods`, `DepotRenderer`): one held stack
//! that slides to the centre when put down, and eight output slots processing fills. The stacks
//! live in the block entity's slots (0 held, 1 to 8 outputs); this keeps the held stack's motion
//! and draws them. A depot whose stack has arrived does nothing per tick.

use crate::math::{Mat4, Vec3};
use crate::sound::Played;

/// `AllSoundEvents.DEPOT_SLIDE`'s event (sand breaking).
pub const SLIDE: (&str, f32, f32) = ("minecraft:block.sand.break", 0.125, 1.5);
/// `AllSoundEvents.DEPOT_PLOP`'s event (an item frame's item).
pub const PLOP: (&str, f32, f32) = ("minecraft:entity.item_frame.add_item", 0.25, 1.25);

/// `DepotBehaviour.insert` onto an empty depot: `DEPOT_SLIDE` when the stack came in from a
/// side (`insertedFrom.getAxis().isHorizontal()`), else `DEPOT_PLOP`.
pub fn arrival_sound(horizontal: bool) -> Vec<Played> {
    vec![if horizontal { SLIDE } else { PLOP }]
}

/// The block entity's slots: the held stack, then the processing outputs.
pub const SLOTS: usize = 9;
pub const OUTPUTS: std::ops::Range<usize> = 1..9;

/// `java.util.Random`, for Create's seeded render offsets (`new Random(i + 1)`).
#[derive(Clone, Debug)]
pub struct JavaRandom(u64);

impl JavaRandom {
    const MULT: u64 = 0x5_DEEC_E66D;
    const MASK: u64 = (1 << 48) - 1;
    pub fn new(seed: i64) -> JavaRandom {
        JavaRandom((seed as u64 ^ Self::MULT) & Self::MASK)
    }
    fn next(&mut self, bits: u32) -> i32 {
        self.0 = (self.0.wrapping_mul(Self::MULT).wrapping_add(0xB)) & Self::MASK;
        (self.0 >> (48 - bits)) as i64 as i32
    }
    pub fn next_float(&mut self) -> f32 {
        self.next(24) as f32 / (1 << 24) as f32
    }
}

/// The four horizontal faces, as `Direction` names them (index 0 north, 1 east, 2 south,
/// 3 west, clockwise seen from above).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    North,
    East,
    South,
    West,
}

impl Side {
    fn normal(self) -> Vec3 {
        match self {
            Side::North => Vec3::new(0.0, 0.0, -1.0),
            Side::East => Vec3::new(1.0, 0.0, 0.0),
            Side::South => Vec3::new(0.0, 0.0, 1.0),
            Side::West => Vec3::new(-1.0, 0.0, 0.0),
        }
    }
    pub fn index(self) -> u8 {
        self as u8
    }
    /// A horizontal `Direction` as a side.
    pub fn from_dir(d: crate::kinetics::Dir) -> Option<Side> {
        use crate::kinetics::Dir;
        match d {
            Dir::North => Some(Side::North),
            Dir::East => Some(Side::East),
            Dir::South => Some(Side::South),
            Dir::West => Some(Side::West),
            _ => None,
        }
    }
    pub fn from_index(i: u8) -> Option<Side> {
        [Side::North, Side::East, Side::South, Side::West]
            .get(usize::from(i))
            .copied()
    }
    /// The way a player at `yaw` (degrees, Minecraft's: 0 looks south) faces
    /// (`Entity.getDirection`).
    pub fn of_yaw(yaw: f32) -> Side {
        // Direction.fromYRot: floor(yaw / 90 + 0.5) & 3 over south, west, north, east.
        match ((yaw / 90.0 + 0.5).floor() as i32) & 3 {
            0 => Side::South,
            1 => Side::West,
            2 => Side::North,
            _ => Side::East,
        }
    }
}

/// `TransportedItemStack`'s motion on a depot: how far it has come (`beltPosition`, 0.5 is the
/// centre), the side it came from (`insertedFrom`; None from above), its angle, side offset, and
/// whether a machine holds it (`locked`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Held {
    pub position: f32,
    pub from: Option<Side>,
    pub angle: i32,
    pub side_offset: f32,
    pub locked: bool,
    /// `processedBy` / `processingTime`: how far a fan's current has processed it.
    pub fan: crate::fan::Progress,
}

/// `DepotBehaviour.write/read`'s held transport state, independent of host inventory slots,
/// and its `Incoming` stacks (saved only by a merging depot, the only one that has them).
#[derive(Clone, Debug, PartialEq)]
pub struct SavedDepot {
    pub held: Option<Held>,
    pub incoming: Vec<Incoming>,
}

/// One of `DepotBehaviour.incoming`: a stack put on a merging depot (an ejector's) that already
/// held one. It slides to the centre on its own and joins the held stack there; until then it
/// is not among the depot's slots (`getPresentStackSize`, the comparator, an item handler do
/// not see it), but it takes room (`getRemainingSpace`). The item as the engine's belts name it.
#[derive(Clone, Debug, PartialEq)]
pub struct Incoming {
    pub item: String,
    pub count: u8,
    pub motion: Held,
}

/// What an incoming stack did on reaching the centre (`DepotBehaviour.tick`).
#[derive(Clone, Debug, PartialEq)]
pub enum Arrival {
    /// Nothing was held: it is the held stack now, its motion the depot's.
    Held { item: String, count: u8 },
    /// Something was held: it grows by this when the two stack
    /// (`ItemHelper.canItemStackAmountsStack`), else this drops at the depot's centre.
    Onto { item: String, count: u8 },
}

/// The held stack as `DepotBehaviour.insert` compares an arriving stack with it: whether it is
/// the same item with the same components, its count and its own stack size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeldStack {
    pub same: bool,
    pub count: u8,
    pub max: u8,
}

impl Held {
    /// `new TransportedItemStack(stack)`: a random angle (180 for upright items), the side
    /// offset that follows from it.
    pub fn new(angle: i32, upright: bool) -> Held {
        let angle = if upright { 180 } else { angle };
        Held {
            position: 0.5,
            from: None,
            angle,
            side_offset: (angle - 180) as f32 / (360.0 * 3.0),
            locked: false,
            fan: Default::default(),
        }
    }

    /// `DepotBehaviour.setCenteredHeldItem`: what a processing result leaves held
    /// (`applyToAllItems`: its held output, else its first output) is at the centre, its other
    /// motion as it was (`TransportedItemStack.copy`).
    pub fn centred(self) -> Held {
        Held {
            position: 0.5,
            ..self
        }
    }

    /// `SharedDepotBlockMethods.onUse`: put down by a player facing `facing`, a quarter in.
    pub fn put_by_player(angle: i32, upright: bool, facing: Side) -> Held {
        Held {
            position: 0.25,
            from: Some(facing),
            ..Held::new(angle, upright)
        }
    }

    /// `DepotBehaviour.tick(TransportedItemStack)`: a quarter of the way left each tick, turning
    /// a degree while far off; true once it is within 1/16 of the centre.
    pub fn slide(&mut self, upright: bool) -> bool {
        let diff = 0.5 - self.position;
        if diff > 1.0 / 512.0 {
            if diff > 1.0 / 32.0 && !upright {
                self.angle += 1;
            }
            self.position += diff / 4.0;
        }
        diff < 1.0 / 16.0
    }

    /// Whether it still moves (a depot holding it ticks only then).
    pub fn sliding(&self) -> bool {
        0.5 - self.position > 1.0 / 512.0
    }

    /// Where `DepotRenderer` draws it, from the block's top centre: towards the centre from the
    /// side it came in through, and its side offset across.
    pub fn offset(&self) -> Vec3 {
        let Some(from) = self.from else {
            return Vec3::ZERO;
        };
        let along = -from.normal() * (0.5 - self.position);
        // insertedFrom.getClockWise(): north → east, east → south...
        let clockwise = Side::from_index((from.index() + 1) % 4).unwrap();
        let along_x = matches!(clockwise, Side::East | Side::West);
        let side = if along_x {
            Vec3::new(self.side_offset, 0.0, 0.0)
        } else {
            Vec3::new(0.0, 0.0, -self.side_offset)
        };
        along + side
    }
}

/// `DepotBehaviour.insert` on a merging depot (an ejector's): how much of an arriving stack of
/// `count` it takes. `getRemainingSpace` first: the stack-size getter's limit (`max_stack`, with
/// 0 standing for 64, as the ejector's scroll value formats it) capped by the held stack's own
/// stack size — `ItemStack.EMPTY.getMaxStackSize()`, 1, with nothing held — less what lies on
/// the depot and slides onto it (`used`: `getPresentStackSize`, the held stack and the output
/// buffer, and every incoming stack). None when there is no room, or when the held stack cannot
/// take the whole arriving stack (`canItemStackAmountsStack(heldItem.stack, inserted)`, its
/// whole count, though only the room's worth goes on).
///
/// ```java
/// int remainingSpace = getRemainingSpace();
/// ItemStack inserted = heldItem.stack;
/// if (remainingSpace <= 0)
///     return inserted;
/// if (this.heldItem != null && !ItemHelper.canItemStackAmountsStack(this.heldItem.stack, inserted))
///     return inserted;
/// ```
pub fn merge_take(max_stack: u8, held: Option<HeldStack>, used: u32, count: u8) -> u8 {
    let from_getter = i32::from(if max_stack == 0 { 64 } else { max_stack })
        .min(i32::from(held.map_or(1, |h| h.max)));
    let room = from_getter.saturating_sub(used.min(i32::MAX as u32) as i32);
    if room <= 0 {
        return 0;
    }
    if held.is_some_and(|h| !h.same || u32::from(h.count) + u32::from(count) > u32::from(h.max)) {
        return 0;
    }
    count.min(room.min(255) as u8)
}

/// `ItemHelper.canItemStackAmountsStack(held, arriving)` for an incoming stack that reached the
/// centre: the same item and components, and both together within the held stack's size.
pub fn joins(held: HeldStack, count: u8) -> bool {
    held.same && u32::from(held.count) + u32::from(count) <= u32::from(held.max)
}

/// `DepotRenderer.renderItem`'s copies of a stack: one more for each two doublings of its count.
pub fn copies(count: u32) -> u32 {
    // Mth.log2: floor(log2(count)).
    (31 - count.max(1).leading_zeros()) / 2 + 1
}

/// `DepotRenderer.renderItem` without its turn (`rotateYDegrees(angle)`, drawn on the GPU as
/// the part's phase): the poses of a stack's copies under the depot's top centre
/// (`translate(.5, 15/16, .5)`), in block units. `block_item` is `isGui3d`; `rng` is the
/// renderer's `Random` (`new Random(0)` for the held stack, `i + 1` for output `i`). A package
/// (`PackageItem.isPackage`, a block item) is lifted 4 px at one and a half times its size.
pub fn stack_poses(count: u32, block_item: bool, package: bool, rng: &mut JavaRandom) -> Vec<Mat4> {
    let mut out = Vec::new();
    let mut m = Mat4::IDENTITY;
    for i in 0..copies(count) {
        let mut c = m;
        if block_item {
            let (dx, dz) = (rng.next_float(), rng.next_float());
            c *= Mat4::from_translation(Vec3::new(
                dx * 0.0625 * i as f32,
                0.0,
                dz * 0.0625 * i as f32,
            ));
        }
        if package {
            c *= Mat4::from_translation(Vec3::new(0.0, 0.25, 0.0));
            c *= Mat4::from_scale(Vec3::splat(1.5));
        } else {
            c *= Mat4::from_scale(Vec3::splat(0.5));
        }
        if !block_item {
            c *= Mat4::from_translation(Vec3::new(0.0, -3.0 / 16.0, 0.0));
            c *= Mat4::from_rotation_x(90f32.to_radians());
        }
        out.push(c);
        if !block_item {
            m *= Mat4::from_rotation_y(10f32.to_radians());
        }
        m *= Mat4::from_translation(Vec3::new(
            0.0,
            if block_item { 1.0 / 64.0 } else { 1.0 / 16.0 },
            0.0,
        ));
    }
    out
}

/// Where `DepotRenderer.renderItem` puts copy `i` of a stack it stands up (`alwaysUpright`: on a
/// table cloth), and its scale: a flat item or a package (`upright`, turned to the camera first)
/// 3/32 up and each copy 1/16 further back, any other block item on the cloth, copies stacked.
pub fn standing_copy(i: u32, block_item: bool, upright: bool) -> ([f32; 3], f32) {
    let (lift, scale) = if block_item {
        (1.0 / 16.0, 0.755)
    } else {
        (0.0, 0.5)
    };
    let i = i as f32;
    let at = if upright {
        [0.0, 3.0 / 32.0 + lift, -(i + 1.0) / 16.0]
    } else {
        [0.0, i / 64.0 + lift, 0.0]
    };
    (at, scale)
}

/// The depot's top centre in its block (`translate(.5f, 15 / 16f, .5f)`).
pub fn top_centre() -> Mat4 {
    Mat4::from_translation(Vec3::new(0.5, 15.0 / 16.0, 0.5))
}

/// Output `i`'s (0 to 7) place: turned by 45° × i about the centre, 0.35 out, at its own seeded
/// angle. Returns the pose under the turn and the turn (the part's phase).
pub fn output_place(i: usize, count: u32, block_item: bool, package: bool) -> (Vec<Mat4>, f32) {
    let mut rng = JavaRandom::new(i as i64 + 1);
    let angle = (360.0 * rng.next_float()) as i32;
    let out = Mat4::from_translation(Vec3::new(0.35, 0.0, 0.0))
        * Mat4::from_rotation_y((angle as f32).to_radians());
    let poses = stack_poses(count, block_item, package, &mut rng)
        .into_iter()
        .map(|p| out * p)
        .collect();
    (poses, 45.0 * i as f32)
}

/// Inventory boundary for `SharedDepotBlockMethods.onUse`. Giving stacks back may
/// grow the selected stack; `place_hand` must read it after every refund.
pub trait PlayerUse {
    type Stack;
    /// Remove the held stack and output buffer, in that order. None means no commit.
    fn take_contents(&mut self) -> Option<Vec<Self::Stack>>;
    fn give_back(&mut self, stack: Self::Stack);
    fn place_hand(&mut self);
}

/// `SharedDepotBlockMethods.onUse`: remember placement eligibility before refunds,
/// refund held and output stacks, then place the now updated hand. An initially
/// empty hand or a mechanical arm only collects, even if refunds fill the hand.
pub fn use_top(inventory: &mut impl PlayerUse, hand_empty: bool, mechanical_arm: bool) {
    let Some(contents) = inventory.take_contents() else {
        return;
    };
    for stack in contents {
        inventory.give_back(stack);
    }
    if !hand_empty && !mechanical_arm {
        inventory.place_hand();
    }
}

/// The mod-message channel that brings depots' contents to clients.
pub const CHANNEL: &str = "create:depot";

/// A depot's contents as clients draw them: the held stack's motion and every stack by slot
/// (none: the depot is empty or gone).
#[derive(Clone, Debug, PartialEq)]
pub struct Contents {
    pub pos: [i32; 3],
    pub held: Held,
    pub stacks: Vec<(u8, String, u8)>,
}

fn put_i32(out: &mut Vec<u8>, v: i32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn encode_one(c: &Contents, out: &mut Vec<u8>) {
    for v in c.pos {
        put_i32(out, v);
    }
    out.push(c.held.from.map_or(255, Side::index));
    out.push(u8::from(c.held.locked));
    put_i32(out, c.held.angle);
    out.extend_from_slice(&c.held.position.to_le_bytes());
    out.extend_from_slice(&c.held.side_offset.to_le_bytes());
    out.push(c.stacks.len() as u8);
    for (slot, item, count) in &c.stacks {
        // A stack named with its components (a package's contents) runs long: two bytes of
        // length; one too long to send whole is left nameless.
        let name = if item.len() <= crate::belt::NAME_MAX {
            item.as_bytes()
        } else {
            &[]
        };
        out.extend_from_slice(&[*slot, *count]);
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(name);
    }
}

/// Messages of at most 30,000 bytes (a mod message's limit), whole depots in each.
pub fn encode(all: &[Contents]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut one = Vec::new();
    for c in all {
        one.clear();
        encode_one(c, &mut one);
        match out.last_mut() {
            Some(m) if m.len() + one.len() <= 30_000 => m.extend_from_slice(&one),
            _ => out.push(one.clone()),
        }
    }
    out
}

/// What a message holds; a malformed tail is dropped.
pub fn decode(mut d: &[u8]) -> Vec<Contents> {
    let mut out = Vec::new();
    let take = |d: &mut &[u8], n: usize| -> Option<Vec<u8>> {
        let (a, b) = (d.get(..n)?.to_vec(), d.get(n..)?);
        *d = b;
        Some(a)
    };
    let i32_of = |b: &[u8]| i32::from_le_bytes(b.try_into().unwrap());
    let f32_of = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap());
    while !d.is_empty() {
        let Some(head) = take(&mut d, 12 + 2 + 12 + 1) else {
            break;
        };
        let mut c = Contents {
            pos: [
                i32_of(&head[0..4]),
                i32_of(&head[4..8]),
                i32_of(&head[8..12]),
            ],
            held: Held {
                from: Side::from_index(head[12]),
                locked: head[13] != 0,
                angle: i32_of(&head[14..18]),
                position: f32_of(&head[18..22]),
                side_offset: f32_of(&head[22..26]),
                fan: Default::default(),
            },
            stacks: Vec::new(),
        };
        for _ in 0..head[26] {
            let Some(s) = take(&mut d, 4) else {
                return out;
            };
            let Some(name) = take(&mut d, usize::from(u16::from_le_bytes([s[2], s[3]]))) else {
                return out;
            };
            c.stacks
                .push((s[0], String::from_utf8_lossy(&name).into_owned(), s[1]));
        }
        if crate::sane::place(c.pos) && crate::sane::finite([c.held.position, c.held.side_offset]) {
            out.push(c);
        }
    }
    out
}

/// A stack on a depot as the engine names it (by `key_of`, its components in the name) and its
/// count.
pub type Stack = (String, u8);

/// What a processing result leaves on a depot (`DepotBehaviour.applyToAllItems` applying a
/// `TransportedResult`).
#[derive(Clone, Debug, PartialEq)]
pub struct Converted {
    /// The new held stack: the held output, else the first output (`setCenteredHeldItem`).
    pub held: Option<Stack>,
    /// Whether `held` is the first output rather than a held output, so it comes to rest at an
    /// output's angle.
    pub first_output_held: bool,
    /// The output slots after the other outputs went in (`insertItemStacked`).
    pub buffer: Vec<crate::processing::Slot>,
    /// What found no room, dropped above the depot.
    pub dropped: Vec<Stack>,
}

/// [`Converted`] for the held stack `before` turned into `held` and `outputs`, with the output
/// slots `buffer` and each item's stack limit `limit`. None when the result leaves the stack as
/// it was (`TransportedResult.didntChangeFrom`: one output equal to it, and nothing held).
pub fn convert(
    before: &Stack,
    held: Option<Stack>,
    outputs: Vec<Stack>,
    buffer: &[crate::processing::Slot],
    limit: impl Fn(&str) -> u8,
) -> Option<Converted> {
    if held.is_none() && outputs.len() == 1 && outputs[0] == *before {
        return None;
    }
    let mut out = Converted {
        first_output_held: false,
        held,
        buffer: buffer.to_vec(),
        dropped: Vec::new(),
    };
    for (item, n) in outputs {
        if out.held.is_none() {
            out.held = Some((item, n));
            out.first_output_held = true;
            continue;
        }
        let left = crate::processing::insert_stacked(&mut out.buffer, &item, n, limit(&item));
        if left > 0 {
            out.dropped.push((item, left));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_on_a_cloth_stand_up_and_blocks_sit_on_it() {
        assert_eq!(
            standing_copy(0, false, true),
            ([0.0, 3.0 / 32.0, -1.0 / 16.0], 0.5)
        );
        assert_eq!(standing_copy(2, false, true).0[2], -3.0 / 16.0);
        assert_eq!(
            standing_copy(1, true, false),
            ([0.0, 1.0 / 64.0 + 1.0 / 16.0, 0.0], 0.755)
        );
        // A package stands up too, at a block's size.
        assert_eq!(
            standing_copy(0, true, true),
            ([0.0, 5.0 / 32.0, -1.0 / 16.0], 0.755)
        );
    }

    #[test]
    fn a_conversion_holds_its_held_output_else_its_first_and_stacks_the_rest() {
        let s = |i: &str, n: u8| (i.to_owned(), n);
        let empty = vec![None; 8];
        // Pressed in bulk with no held output: the first output is held, the second goes in.
        let c = convert(
            &s("ingot", 2),
            None,
            vec![s("sheet", 2), s("nugget", 1)],
            &empty,
            |_| 64,
        )
        .unwrap();
        assert_eq!(c.held, Some(s("sheet", 2)));
        assert!(c.first_output_held);
        assert_eq!(c.buffer[0], Some(s("nugget", 1)));
        // One of a stack: the rest stays held and every output goes in.
        let c = convert(
            &s("ingot", 2),
            Some(s("ingot", 1)),
            vec![s("sheet", 1)],
            &empty,
            |_| 64,
        )
        .unwrap();
        assert_eq!(c.held, Some(s("ingot", 1)));
        assert!(!c.first_output_held);
        assert_eq!(c.buffer[0], Some(s("sheet", 1)));
        // Nothing at all: the depot is left empty.
        let c = convert(&s("ingot", 1), None, vec![], &empty, |_| 64).unwrap();
        assert_eq!(c.held, None);
        // Onto a stack of the same item first, then empty slots; the rest is dropped.
        let mut full = vec![Some(s("sheet", 60)); 8];
        full[3] = Some(s("nugget", 1));
        let c = convert(
            &s("ingot", 1),
            Some(s("x", 1)),
            vec![s("sheet", 40)],
            &full,
            |_| 64,
        )
        .unwrap();
        assert_eq!(c.buffer[0], Some(s("sheet", 64)));
        assert_eq!(c.buffer[6], Some(s("sheet", 64)));
        assert_eq!(c.buffer[7], Some(s("sheet", 64)));
        assert_eq!(c.dropped, vec![s("sheet", 12)]);
        // The same stack back, nothing held: unchanged.
        assert_eq!(
            convert(&s("ingot", 1), None, vec![s("ingot", 1)], &empty, |_| 64),
            None
        );
        assert!(
            convert(
                &s("ingot", 1),
                Some(s("ingot", 1)),
                vec![s("ingot", 1)],
                &empty,
                |_| 64
            )
            .is_some()
        );
    }

    #[test]
    fn a_stack_arrives_while_it_still_slides() {
        // Seed 5687: berries put on a depot under a pulling belt funnel are at 0.125, 0.219 and
        // 0.289 after their first three ticks and 0.45 after the eighth; Java's ninth `tick`
        // reports them arrived, so `handleBeltFunnelOutput` moves them on before they rest.
        let start = Held {
            position: 0.0,
            ..Held::new(0, false)
        };
        let mut h = start;
        let arrived: Vec<bool> = (0..9).map(|_| h.slide(false)).collect();
        assert_eq!(
            arrived,
            [false; 8].into_iter().chain([true]).collect::<Vec<_>>()
        );
        assert!(h.sliding());
        let mut h = start;
        let seen: Vec<f32> = (0..8)
            .map(|_| {
                h.slide(false);
                h.position
            })
            .collect();
        assert_eq!(seen[0], 0.125);
        assert!((seen[1] - 0.219).abs() < 1e-3 && (seen[2] - 0.289).abs() < 1e-3);
        assert!((seen[7] - 0.45).abs() < 1e-3);
    }

    #[test]
    fn java_random_matches_the_jdk() {
        // new java.util.Random(1).nextFloat() and new Random(0).nextFloat(), from the JDK.
        assert_eq!(JavaRandom::new(1).next_float(), 0.7308782);
        assert_eq!(JavaRandom::new(0).next_float(), 0.73096776);
    }

    #[test]
    fn an_empty_merging_depot_takes_one_item_of_a_landing_stack() {
        let iron = |count| {
            Some(HeldStack {
                same: true,
                count,
                max: 64,
            })
        };
        // e1-ejector-empty-takes-one: a 12-stack lands on an empty, charged ejector. Java
        // keeps 11 in the entity: with no held stack, `getHeldItemStack().getMaxStackSize()`
        // is `ItemStack.EMPTY`'s 1, so however much the value board allows, only one goes on.
        assert_eq!(merge_take(0, None, 0, 12), 1);
        assert_eq!(merge_take(64, None, 0, 12), 1);
        // With one iron already held (its own stack size 64), the scroll value 16 leaves
        // room for 15 more; 12 all go on.
        assert_eq!(merge_take(16, iron(1), 1, 12), 12);
        // Five held of the same 16: 11 fit, the 12th stays in the entity.
        assert_eq!(merge_take(16, iron(5), 5, 12), 11);
        // The value 0 stands for 64: four more join 60 held.
        assert_eq!(merge_take(0, iron(60), 60, 12), 0, "60 + 12 cannot stack");
        assert_eq!(merge_take(0, iron(60), 60, 4), 4);
        // Full already: none.
        assert_eq!(merge_take(0, iron(64), 64, 12), 0);
        // What it holds also counts the output buffer (`getPresentStackSize`).
        assert_eq!(merge_take(16, iron(1), 16, 12), 0);
        // Another item: none.
        let gold = Some(HeldStack {
            same: false,
            count: 1,
            max: 64,
        });
        assert_eq!(merge_take(0, gold, 1, 1), 0);
    }

    #[test]
    fn incoming_stacks_take_room_on_a_merging_depot() {
        // Issue #202, seed 126: an ejector (stack size 0, so 64) holds one iron ingot; a
        // handler inserts 16 (`DepotItemHandler.insertItem`), and all 16 go into `incoming`.
        let one = HeldStack {
            same: true,
            count: 1,
            max: 64,
        };
        assert_eq!(merge_take(0, Some(one), 1, 16), 16);
        // 16 more while those slide in: `getRemainingSpace` counts them, 64 - 1 - 16 = 47.
        assert_eq!(merge_take(0, Some(one), 1 + 16, 16), 16);
        assert_eq!(merge_take(0, Some(one), 1 + 16 + 32, 16), 15);
        // `canItemStackAmountsStack` on arrival: 1 + 16 stack, 60 + 16 do not.
        assert!(joins(one, 16));
        assert!(!joins(
            HeldStack {
                same: true,
                count: 60,
                max: 64
            },
            16
        ));
    }

    #[test]
    fn a_stack_put_down_slides_to_the_centre_in_five_ticks() {
        let mut h = Held::put_by_player(90, false, Side::North);
        let mut ticks = 0;
        while !h.slide(false) {
            ticks += 1;
        }
        // 0.25 · 0.75^n < 1/16 first at n = 5; the tick that sees it says so.
        assert_eq!(ticks, 5);
        assert!(h.sliding(), "it keeps creeping until within 1/512");
        // Every call while more than 1/32 away turns a degree, the arriving one too.
        assert_eq!(h.angle, 90 + 6);
        let mut more = 0;
        while h.sliding() {
            h.slide(false);
            more += 1;
        }
        assert!(more < 20);
        assert!(h.offset().z.abs() < 1.0 / 512.0 + 1e-6);
    }

    #[test]
    fn its_offset_runs_from_the_side_it_came_in_through() {
        // A player facing north put it down: it came from the north edge... insertedFrom north,
        // so it is drawn toward the south of the centre (offsetVec = south · (0.5 - 0.25)).
        let h = Held {
            side_offset: 0.0,
            ..Held::put_by_player(180, false, Side::North)
        };
        assert_eq!(h.offset(), Vec3::new(0.0, 0.0, 0.25));
        let h = Held {
            side_offset: 0.1,
            position: 0.5,
            ..Held::put_by_player(0, false, Side::North)
        };
        // north.getClockWise() is east: along x, not negated.
        assert_eq!(h.offset(), Vec3::new(0.1, 0.0, 0.0));
    }

    #[test]
    fn copies_grow_with_two_doublings() {
        assert_eq!([1, 3, 4, 15, 16, 64].map(copies), [1, 1, 2, 2, 3, 4]);
    }

    #[test]
    fn flat_items_lie_down_and_block_items_stand() {
        let flat = stack_poses(1, false, false, &mut JavaRandom::new(0));
        // Scaled by half, laid on its back: +y of the item points to -z... its up is now z.
        let up = flat[0].transform_vector3(Vec3::Y);
        assert!((up - Vec3::new(0.0, 0.0, 0.5)).length() < 1e-6, "{up}");
        let block = stack_poses(1, true, false, &mut JavaRandom::new(0));
        assert!((block[0].transform_vector3(Vec3::Y) - Vec3::new(0.0, 0.5, 0.0)).length() < 1e-6);
        assert_eq!(
            stack_poses(64, true, false, &mut JavaRandom::new(0)).len(),
            4
        );
    }

    #[test]
    fn using_the_top_refunds_before_reading_the_hand() {
        // Java issue #26: 16 iron, then use one iron -> 17 on the depot;
        // an empty-hand use retrieves all 17. Also exercise the 64-item boundary.
        struct Inventory {
            hand: u32,
            depot: u32,
            pocket: u32,
        }
        impl PlayerUse for Inventory {
            type Stack = u32;
            fn take_contents(&mut self) -> Option<Vec<u32>> {
                Some(vec![std::mem::take(&mut self.depot)])
            }
            fn give_back(&mut self, count: u32) {
                let merged = count.min(64 - self.hand);
                self.hand += merged;
                self.pocket += count - merged;
            }
            fn place_hand(&mut self) {
                self.depot = std::mem::take(&mut self.hand);
            }
        }
        let mut inv = Inventory {
            hand: 1,
            depot: 16,
            pocket: 0,
        };
        use_top(&mut inv, false, false);
        assert_eq!((inv.hand, inv.depot, inv.pocket), (0, 17, 0));
        use_top(&mut inv, true, false);
        assert_eq!((inv.hand, inv.depot), (17, 0));
        inv.hand = 60;
        inv.depot = 16;
        use_top(&mut inv, false, false);
        assert_eq!((inv.hand, inv.depot, inv.pocket), (0, 64, 12));
        inv.hand = 1;
        inv.depot = 16;
        use_top(&mut inv, false, true);
        assert_eq!((inv.hand, inv.depot), (17, 0));
    }

    #[test]
    fn contents_round_trip_in_messages() {
        let one = Contents {
            pos: [-5, 70, 1_000_000],
            held: Held::put_by_player(33, false, Side::West),
            stacks: vec![
                (0, "minecraft:iron_ingot".into(), 64),
                (4, "create:iron_sheet".into(), 3),
            ],
        };
        let empty = Contents {
            pos: [1, 2, 3],
            held: Held::new(0, false),
            stacks: vec![],
        };
        let messages = encode(&[one.clone(), empty.clone()]);
        assert_eq!(messages.len(), 1);
        assert_eq!(decode(&messages[0]), vec![one.clone(), empty]);
        let many: Vec<Contents> = (0..2000).map(|_| one.clone()).collect();
        let messages = encode(&many);
        assert!(messages.len() > 1 && messages.iter().all(|m| m.len() <= 30_000));
        assert_eq!(
            messages.iter().map(|m| decode(m).len()).sum::<usize>(),
            2000
        );
    }

    /// A stack slid in from a side, or dropped from above.
    #[test]
    fn a_depot_slides_a_stack_in_from_the_side_and_plops_one_from_above() {
        assert_eq!(
            arrival_sound(true),
            vec![("minecraft:block.sand.break", 0.125, 1.5)]
        );
        assert_eq!(
            arrival_sound(false),
            vec![("minecraft:entity.item_frame.add_item", 0.25, 1.25)]
        );
    }
}
