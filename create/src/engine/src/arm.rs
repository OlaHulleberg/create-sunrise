//! Create's mechanical arm (`ArmBlockEntity`, `ArmInteractionPoint`, `AllArmInteractionPointTypes`,
//! `ArmAngleTarget`, `ArmRenderer`): it takes items from its input points and puts them into its
//! output points, moving to each at a speed from its rotation. Its points, phase and held stack
//! are typed state here; the glue says what each point holds and takes. An arm with nothing to
//! do sleeps until one of its points changes (or, for points whose changes are not reported, a
//! lazy tick comes round), and clients see it again only when its target or phase changes.

use crate::kinetics::Dir;
use crate::math::{Mat4, Vec3};
use crate::place::{mth_cos, mth_sin};
use std::collections::HashMap;

/// The item id of a stack's name: the glue names a stack with components by its id, `#` and
/// data of its own (`glue::logistics::items::key_of`); clients are sent the id alone.
pub fn item_id(key: &str) -> &str {
    key.split_once('#').map_or(key, |(id, _)| id)
}

/// The longest stack name sent to clients with an arm's or ejector's state. The glue cuts a longer
/// one (a package with its contents) to what its picture needs; one still longer is sent as its
/// item id.
pub const SHOWN_NAME_MAX: usize = 1024;

/// A stack's name as clients are sent it: whole (its components drawn: a potion's colour, an
/// enchantment's glint), or its item id when too long.
pub fn shown_name(key: &str) -> &str {
    if key.len() <= SHOWN_NAME_MAX {
        key
    } else {
        item_id(key)
    }
}

/// Whether `a` is closer than `range` (`mechanicalArmRange`) to `b` (`BlockPos.closerThan`).
pub fn in_range(a: [i32; 3], b: [i32; 3], range: i32) -> bool {
    crate::pos::closer_than(a, b, range)
}
/// `SmartBlockEntity`'s lazy tick rate: a lazy tick every 11 ticks (the counter runs 10 to 0).
pub const LAZY_RATE: u8 = 10;

/// Block-local aim offset from the block's `[0, 0, 0]` corner for an addon arm point
/// (`ArmInteractionPoint.getInteractionPositionVector`). Stored as canonical `f32` bit patterns so
/// [`Kind`] and [`Point`] keep `Eq` and `Hash`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Offset([u32; 3]);

impl Offset {
    /// Minimum and maximum permitted block-local offset along any axis.
    pub const MIN: f32 = -1.0;
    pub const MAX: f32 = 2.0;

    /// Validate a block-local `[x, y, z]` offset in `[-1.0, 2.0]` and normalize `-0.0` to `0.0`.
    pub fn from_local(offset: [f32; 3]) -> Option<Self> {
        let mut bits = [0u32; 3];
        for (slot, value) in bits.iter_mut().zip(offset) {
            if !value.is_finite() || !(Self::MIN..=Self::MAX).contains(&value) {
                return None;
            }
            let normalized = if value == 0.0 { 0.0 } else { value };
            *slot = normalized.to_bits();
        }
        Some(Self(bits))
    }

    pub fn vec(self) -> Vec3 {
        Vec3::new(
            f32::from_bits(self.0[0]),
            f32::from_bits(self.0[1]),
            f32::from_bits(self.0[2]),
        )
    }

    /// It in its block as a turned structure leaves it, each side of which looks `dir` of its way.
    pub fn turned(self, dir: impl Fn(Dir) -> Dir) -> Self {
        let from = self.vec() - Vec3::splat(0.5);
        let to = normal(dir(Dir::East)) * from.x
            + normal(dir(Dir::Up)) * from.y
            + normal(dir(Dir::South)) * from.z
            + Vec3::splat(0.5);
        Self::from_local([to.x, to.y, to.z]).unwrap_or(self)
    }
}

/// The interaction point types Create registers, in its registry order (`getPrimaryType` takes
/// the first that fits a block): the ones whose blocks the port has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Basin,
    Belt,
    BlazeBurner,
    Chute,
    Crafter,
    CrushingWheels,
    Deployer,
    Depot,
    Funnel,
    Millstone,
    Saw,
    // Later in Create's order (`packager` comes before `saw` there); added after the saved
    // indices of the first eleven.
    Packager,
    Campfire,
    Composter,
    Jukebox,
    RespawnAnchor,
    /// Another mod's point (`create::api::arms`). `offset`, when `Some`, aims the claw at that
    /// block-local position from the block's `[0, 0, 0]` corner; otherwise `top_face` aims at the
    /// block's top face (`TopFaceArmInteractionPoint`) and `false` aims at its centre
    /// (`ArmInteractionPoint`).
    Addon {
        block: &'static str,
        deposit_only: bool,
        top_face: bool,
        offset: Option<Offset>,
    },
}

impl Kind {
    pub const ALL: [Kind; 16] = [
        Kind::Basin,
        Kind::Belt,
        Kind::BlazeBurner,
        Kind::Chute,
        Kind::Crafter,
        Kind::CrushingWheels,
        Kind::Deployer,
        Kind::Depot,
        Kind::Funnel,
        Kind::Millstone,
        Kind::Saw,
        Kind::Packager,
        Kind::Campfire,
        Kind::Composter,
        Kind::Jukebox,
        Kind::RespawnAnchor,
    ];

    /// The type's name in Create's registry (`AllArmInteractionPointTypes`), without its namespace.
    pub fn named(name: &str) -> Option<Kind> {
        Some(match name {
            "basin" => Kind::Basin,
            "belt" => Kind::Belt,
            "blaze_burner" => Kind::BlazeBurner,
            "campfire" => Kind::Campfire,
            "chute" => Kind::Chute,
            "composter" => Kind::Composter,
            "crafter" => Kind::Crafter,
            "crushing_wheels" => Kind::CrushingWheels,
            "deployer" => Kind::Deployer,
            "depot" => Kind::Depot,
            "funnel" => Kind::Funnel,
            "jukebox" => Kind::Jukebox,
            "millstone" => Kind::Millstone,
            "packager" => Kind::Packager,
            "respawn_anchor" => Kind::RespawnAnchor,
            "saw" => Kind::Saw,
            _ => return None,
        })
    }

    pub fn index(self) -> u8 {
        Self::ALL
            .iter()
            .position(|kind| *kind == self)
            .map_or(u8::MAX, |index| index as u8)
    }

    pub fn from_index(i: u8) -> Option<Kind> {
        Kind::ALL.get(usize::from(i)).copied()
    }

    /// `DepositOnlyArmInteractionPoint`: nothing is taken from these.
    pub fn deposit_only(self) -> bool {
        matches!(
            self,
            Kind::BlazeBurner
                | Kind::CrushingWheels
                | Kind::Funnel
                | Kind::Campfire
                | Kind::RespawnAnchor
                | Kind::Addon {
                    deposit_only: true,
                    ..
                }
        )
    }

    /// Whether the two are the same type, wherever each aims: another mod's may aim by its block's
    /// state.
    pub fn same_type(self, other: Kind) -> bool {
        let unaimed = |mut kind: Kind| {
            if let Kind::Addon { offset, .. } = &mut kind {
                *offset = None;
            }
            kind
        };
        unaimed(self) == unaimed(other)
    }

    /// Whether the glue reports every change of what such a point holds (depots and ejectors,
    /// belts, chutes): an arm waiting on only these points sleeps until one changes.
    pub fn reported(self) -> bool {
        matches!(self, Kind::Depot | Kind::Belt | Kind::Chute)
    }
}

/// `ArmInteractionPoint.Mode`: TAKE (an input) or DEPOSIT (an output).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub pos: [i32; 3],
    pub kind: Kind,
    /// The facing that turns its interaction (a funnel's, a crafter's or a deployer's).
    pub facing: Option<Dir>,
}

fn normal(d: Dir) -> Vec3 {
    let o = d.offset();
    Vec3::new(o[0] as f32, o[1] as f32, o[2] as f32)
}

impl Point {
    /// `ArmInteractionPoint.cycleMode`: a new or replaced point starts in deposit mode.
    pub fn select(self, points: &mut Vec<(Point, bool)>) -> bool {
        let entry = match points.iter().position(|(point, _)| point.pos == self.pos) {
            Some(index) => &mut points[index],
            None => {
                points.push((self, false));
                points.last_mut().unwrap()
            }
        };
        let take = !self.kind.deposit_only() && (!entry.0.kind.same_type(self.kind) || !entry.1);
        *entry = (self, take);
        take
    }

    /// `getInteractionPositionVector` and `getInteractionDirection` (the way the claw points).
    pub fn interaction(&self) -> (Vec3, Dir) {
        let p = Vec3::new(self.pos[0] as f32, self.pos[1] as f32, self.pos[2] as f32);
        let centre = p + Vec3::splat(0.5);
        match self.kind {
            // Addon point with an explicit block-local offset.
            Kind::Addon {
                offset: Some(offset),
                ..
            } => (p + offset.vec(), Dir::Down),
            // TopFaceArmInteractionPoint (chutes, jukeboxes); CrushingWheelPoint;
            // RespawnAnchorPoint.
            Kind::Chute
            | Kind::CrushingWheels
            | Kind::Jukebox
            | Kind::RespawnAnchor
            | Kind::Addon {
                top_face: true,
                offset: None,
                ..
            } => (p + Vec3::new(0.5, 1.0, 0.5), Dir::Down),
            // ComposterPoint.
            Kind::Composter => (p + Vec3::new(0.5, 13.0 / 16.0, 0.5), Dir::Down),
            // DepotPoint (depots, ejectors, saws) and BeltPoint.
            Kind::Depot | Kind::Belt | Kind::Saw => {
                (p + Vec3::new(0.5, 14.0 / 16.0, 0.5), Dir::Down)
            }
            // CrafterPoint: its facing's back, half a block out.
            Kind::Crafter => {
                let d = self.facing.unwrap_or(Dir::South).opposite();
                (centre + normal(d) * 0.5, d)
            }
            // DeployerPoint: its facing's back, 0.65 out.
            Kind::Deployer => {
                let d = self.facing.unwrap_or(Dir::Up).opposite();
                (centre + normal(d) * 0.65, d)
            }
            // FunnelPoint: 0.15 into the funnel, pointing into it.
            Kind::Funnel => match self.facing {
                Some(f) => (centre - normal(f) * 0.15, f.opposite()),
                None => (centre, Dir::Up),
            },
            // ArmInteractionPoint's own: the block's centre, pointing down.
            Kind::Basin
            | Kind::BlazeBurner
            | Kind::Millstone
            | Kind::Packager
            | Kind::Campfire
            | Kind::Addon {
                top_face: false,
                offset: None,
                ..
            } => (centre, Dir::Down),
        }
    }
}

/// Catnip's `AngleHelper.getShortestAngleDiff` (float `%`, the sign of the dividend).
pub fn shortest_angle_diff(current: f32, target: f32) -> f32 {
    let (c, t) = (current % 360.0, target % 360.0);
    (((t - c) % 360.0 + 540.0) % 360.0) - 180.0
}

/// Catnip's `AngleHelper.angleLerp`.
pub fn angle_lerp(pct: f32, current: f32, target: f32) -> f32 {
    current + shortest_angle_diff(current, target) * pct
}

/// Catnip's `VecHelper.rotate(vec, deg, axis)` about x (0) or y (1).
fn rotate(v: [f64; 3], deg: f64, axis: u8) -> [f64; 3] {
    if deg == 0.0 {
        return v;
    }
    let angle = (deg / 180.0 * std::f64::consts::PI) as f32;
    let (sin, cos) = (f64::from(mth_sin(angle)), f64::from(mth_cos(angle)));
    let [x, y, z] = v;
    if axis == 0 {
        [x, y * cos - z * sin, z * cos + y * sin]
    } else {
        [x * cos + z * sin, y, z * cos - x * sin]
    }
}

/// `ArmAngleTarget`: the base's yaw and the three joints' angles that reach a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Angles {
    pub base: f32,
    pub lower: f32,
    pub upper: f32,
    pub head: f32,
}

/// `ArmAngleTarget.NO_TARGET`: folded up at rest.
pub const NO_TARGET: Angles = Angles {
    base: 0.0,
    lower: 135.0,
    upper: 45.0,
    head: 0.0,
};

/// `AngleHelper.deg`.
fn deg(rad: f64) -> f32 {
    if rad == 0.0 {
        return 0.0;
    }
    (rad * 180.0 / std::f64::consts::PI) as f32
}

impl Angles {
    /// `new ArmAngleTarget(armPos, pointTarget, clawFacing, ceiling)`: the arm's two segments
    /// (14 and 15 px) reach the point backed off half a block against the claw's facing, by the
    /// law of cosines; the head then points at the point itself.
    pub fn new(arm: [i32; 3], point: Vec3, claw: Dir, ceiling: bool) -> Angles {
        let target = [point.x, point.y, point.z].map(f64::from);
        let origin = [
            f64::from(arm[0]) + 0.5,
            f64::from(arm[1]) + 0.5 + if ceiling { -6.0 / 16.0 } else { 6.0 / 16.0 },
            f64::from(arm[2]) + 0.5,
        ];
        let back = claw.opposite().offset().map(|v| f64::from(v) * 0.5);
        let reach = [0, 1, 2].map(|i| target[i] + back[i]);
        let mut diff = [0, 1, 2].map(|i| reach[i] - origin[i]);
        let horizontal = (diff[0] * diff[0] + diff[2] * diff[2]).sqrt() as f32;
        let mut base = deg(diff[0].atan2(diff[2])) + 180.0;
        if ceiling {
            diff[1] = -diff[1];
            base = 180.0 - base;
        }
        let alpha_offset = deg(diff[1].atan2(f64::from(horizontal)));
        let a = 14.0f32 / 16.0;
        let b = 15.0f32 / 16.0;
        let (a2, b2) = (a * a, b * b);
        let length = ((diff[1] * diff[1]) as f32 + horizontal * horizontal)
            .sqrt()
            .clamp(1.0 / 8.0, a + b);
        let length2 = length * length;
        let alpha_ratio = (-b2 + a2 + length2) / (2.0 * a * length);
        let mut alpha = deg(f64::from(alpha_ratio).acos()) + alpha_offset;
        let beta_ratio = (-length2 + a2 + b2) / (2.0 * b * a);
        let mut beta = deg(f64::from(beta_ratio).acos());
        if alpha.is_nan() {
            alpha = 0.0;
        }
        if beta.is_nan() {
            beta = 0.0;
        }
        let mut head = [0.0, f64::from(b), 0.0];
        head = rotate(head, f64::from(beta + 180.0), 0);
        head[1] += f64::from(a);
        head = rotate(head, f64::from(alpha - 90.0), 0);
        head = rotate(head, f64::from(base), 1);
        if ceiling {
            head = rotate(head, 180.0, 0);
        }
        let head_pos = [0, 1, 2].map(|i| head[i] + origin[i]);
        let mut head_diff = [0, 1, 2].map(|i| target[i] - head_pos[i]);
        if ceiling {
            head_diff[1] = -head_diff[1];
        }
        let horizontal_head =
            (head_diff[0] * head_diff[0] + head_diff[2] * head_diff[2]).sqrt() as f32;
        let head_angle = (f64::from(alpha) + f64::from(beta) + 135.0
            - f64::from(deg(head_diff[1].atan2(f64::from(horizontal_head)))))
            as f32;
        Angles {
            base,
            lower: alpha,
            upper: beta,
            head: -head_angle,
        }
    }

    /// The angles of the arm at `point` (`getTargetAngles`).
    pub fn of(arm: [i32; 3], point: &Point, ceiling: bool) -> Angles {
        let (at, claw) = point.interaction();
        Angles::new(arm, at, claw, ceiling)
    }
}

/// `ArmBlockEntity.Phase`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    SearchInputs,
    MoveToInput,
    SearchOutputs,
    MoveToOutput,
    Dancing,
}

impl Phase {
    pub fn index(self) -> u8 {
        self as u8
    }
    pub fn from_index(i: u8) -> Phase {
        match i {
            1 => Phase::MoveToInput,
            2 => Phase::SearchOutputs,
            3 => Phase::MoveToOutput,
            4 => Phase::Dancing,
            _ => Phase::SearchInputs,
        }
    }
}

/// `ArmBlockEntity.SelectionMode` (round robin by default).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Selection {
    #[default]
    RoundRobin,
    ForcedRoundRobin,
    PreferFirst,
}

impl Selection {
    pub fn index(self) -> i32 {
        self as i32
    }
    pub fn from_index(i: i32) -> Selection {
        match i {
            1 => Selection::ForcedRoundRobin,
            2 => Selection::PreferFirst,
            _ => Selection::RoundRobin,
        }
    }
}

/// A stack the arm holds or moves.
pub type Stack = (String, u8);

/// What an arm's tick asks of its points.
pub trait World {
    /// `isValid`: the block at the point is still of its type (`canCreatePoint`). The point faces
    /// and aims as that block does now (`updateCachedState`).
    fn valid(&mut self, p: &mut Point) -> bool;
    /// `getSlotCount`: the slots of its inventory (0 for deposit-only points).
    fn slots(&mut self, p: &Point) -> usize;
    /// `extract(slot, amount, simulate)`: up to `amount` from slot `slot`.
    fn extract(&mut self, p: &Point, slot: usize, amount: u8, simulate: bool) -> Option<Stack>;
    /// `insert(stack, simulate)`: what is left in the arm's hand, None when nothing is. Most
    /// points leave what did not go in, the same item; a point that uses an item up can leave
    /// another (a blaze burner's lava bucket leaves its bucket, handed back when the arm held
    /// only that one). Simulating, only the same item's count is told.
    fn insert(&mut self, p: &Point, item: &str, count: u8, simulate: bool) -> Option<Stack>;
    /// `depositItem` done by the arm at `arm` (`MECHANICAL_ARM`), `musical` when it put its
    /// whole stack into a jukebox (`MUSICAL_ARM`).
    fn deposited(&mut self, arm: [i32; 3], musical: bool) {
        let _ = (arm, musical);
    }
    /// `keepAlive` while the arm reaches for an input (a belt holds its first item there).
    fn keep_alive(&mut self, p: &Point) {
        let _ = p;
    }
    /// `checkForMusicAmong`: a jukebox point playing a record.
    fn playing(&mut self, p: &Point) -> bool {
        let _ = p;
        false
    }
    /// Whether what the point gives is riding past on a moving belt.
    fn passing(&mut self, p: &Point) -> bool {
        let _ = p;
        false
    }
}

/// A mechanical arm's block entity.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Arm {
    pub inputs: Vec<Point>,
    pub outputs: Vec<Point>,
    pub phase: Phase,
    /// `chasedPointProgress` (1 at the target) and `chasedPointIndex` (-1 none).
    pub progress: f32,
    pub index: i32,
    pub held: Option<Stack>,
    pub selection: Selection,
    pub last_input: i32,
    pub last_output: i32,
    /// `redstoneLocked`.
    pub powered: bool,
    pub ceiling: bool,
    /// `SmartBlockEntity`'s lazy tick (`initialized`, `lazyTickCounter`).
    pub lazy: crate::block_entity::SmartBlockEntity,
    /// The pose the arm comes from (`previousTarget`, None for `NO_TARGET`) and its base's yaw
    /// (`previousBaseAngle`), as clients take them when the target changes.
    pub from: Option<Angles>,
    pub from_base: f32,
    /// The last search found nothing to do: it sleeps until woken.
    pub idle: bool,
    /// The last search found items that no output took.
    pub refused: bool,
    /// `goggles`: put on with goggles (`ArmBlock.useItemOn`).
    pub goggles: bool,
}

impl Arm {
    pub fn new(ceiling: bool) -> Arm {
        Arm {
            progress: 0.0,
            index: 0,
            last_input: -1,
            last_output: -1,
            ceiling,
            lazy: crate::block_entity::SmartBlockEntity::new(i32::from(LAZY_RATE)),
            ..Default::default()
        }
    }

    /// What a print gives an arm at `pos` of this one (`writeSafe`): its selection and its points,
    /// each once and in the range a player could pick it from.
    pub fn printed(&self, pos: [i32; 3], range: i32) -> Arm {
        let mut seen = std::collections::HashSet::new();
        let mut kept = |points: &[Point]| -> Vec<Point> {
            let near = points.iter().filter(|p| in_range(p.pos, pos, range));
            near.filter(|p| seen.insert(p.pos)).copied().collect()
        };
        Arm {
            inputs: kept(&self.inputs),
            outputs: kept(&self.outputs),
            selection: self.selection,
            ..Arm::new(false)
        }
    }

    /// `getTargetedInteractionPoint`.
    pub fn target(&self) -> Option<&Point> {
        let i = usize::try_from(self.index).ok()?;
        match self.phase {
            Phase::MoveToInput => self.inputs.get(i),
            Phase::MoveToOutput => self.outputs.get(i),
            _ => None,
        }
    }

    /// The angles of the target (`NO_TARGET` when none) for an arm at `pos`.
    pub fn target_angles(&self, pos: [i32; 3]) -> Option<Angles> {
        self.target().map(|p| Angles::of(pos, p, self.ceiling))
    }

    /// Clients' `read` when the index or phase changes: the pose it leaves is the point it was
    /// at, and its base's yaw is that point's (else it keeps the yaw it had).
    fn retarget(&mut self, pos: [i32; 3], phase: Phase, index: i32) {
        let before = self.target_angles(pos);
        self.from = before;
        if let Some(a) = before {
            self.from_base = a.base;
        }
        self.phase = phase;
        self.index = index;
        self.progress = 0.0;
    }

    /// `tickMovementProgress` on the server: true when the target was reached this tick.
    fn tick_movement(&mut self, speed: f32) -> bool {
        let before = self.progress >= 1.0;
        self.progress += speed.abs().min(256.0) / 1024.0;
        if self.progress > 1.0 {
            self.progress = 1.0;
        }
        !before && self.progress >= 1.0
    }

    /// Whether ticking it would do anything: moving with speed, or a target reached that it
    /// still has to act on, or a search not yet found fruitless.
    pub fn busy(&self, speed: f32) -> bool {
        if self.progress < 1.0 {
            return speed != 0.0;
        }
        match self.phase {
            Phase::MoveToInput | Phase::MoveToOutput => true,
            _ => !self.idle,
        }
    }

    /// `ArmBlockEntity.tick` on the server for an arm at `pos` turning at `speed`. True when
    /// clients must see it again (`sendData`).
    pub fn tick(&mut self, pos: [i32; 3], speed: f32, world: &mut impl World) -> bool {
        let mut changed = false;
        // SmartBlockEntity.tick: the lazy tick first.
        if self.lazy.tick() {
            changed |= self.lazy_tick(pos, world);
        }
        let reached = self.tick_movement(speed);
        if self.progress < 1.0 {
            if self.phase == Phase::MoveToInput
                && let Some(p) = self.target().copied()
            {
                world.keep_alive(&p);
            }
            return changed;
        }
        match self.phase {
            Phase::MoveToInput => changed |= self.collect(pos, world),
            Phase::MoveToOutput => changed |= self.deposit(pos, world),
            Phase::SearchInputs | Phase::Dancing => changed |= self.search_for_item(pos, world),
            Phase::SearchOutputs => {}
        }
        if reached {
            changed |= self.lazy_tick(pos, world);
        }
        changed
    }

    /// `lazyTick`: an arm at least half way to rest looks for where to put what it holds.
    fn lazy_tick(&mut self, pos: [i32; 3], world: &mut impl World) -> bool {
        if self.progress < 0.5 {
            return false;
        }
        if matches!(self.phase, Phase::SearchInputs | Phase::Dancing) {
            return self.check_for_music(world);
        }
        if self.phase == Phase::SearchOutputs {
            return self.search_for_destination(pos, world);
        }
        false
    }

    /// `checkForMusic`: an arm waiting for items dances while a jukebox among its points plays.
    fn check_for_music(&mut self, world: &mut impl World) -> bool {
        let points: Vec<Point> = self
            .points()
            .filter(|p| p.kind == Kind::Jukebox)
            .copied()
            .collect();
        let music = points.iter().any(|p| world.playing(p));
        if music == (self.phase == Phase::Dancing) {
            return false;
        }
        self.phase = if music {
            Phase::Dancing
        } else {
            Phase::SearchInputs
        };
        true
    }

    /// `getDistributableAmount`: what slot `slot` gives that the outputs would take.
    fn distributable(&mut self, p: &Point, slot: usize, world: &mut impl World) -> u8 {
        let Some((item, count)) = world.extract(p, slot, 64, true) else {
            return 0;
        };
        let mut left = count;
        for k in 0..self.outputs.len() {
            if world.valid(&mut self.outputs[k]) {
                let o = self.outputs[k];
                left = world.insert(&o, &item, left, true).map_or(0, |(_, n)| n);
            }
            if left == 0 {
                break;
            }
        }
        self.refused |= left == count;
        count - left
    }

    /// `searchForItem`.
    fn search_for_item(&mut self, pos: [i32; 3], world: &mut impl World) -> bool {
        self.idle = true;
        self.refused = false;
        if self.powered {
            return false;
        }
        let start = if self.selection == Selection::PreferFirst {
            0
        } else {
            self.last_input + 1
        };
        let len = self.inputs.len() as i32;
        let scan = if self.selection == Selection::ForcedRoundRobin {
            self.last_input + 2
        } else {
            len
        }
        .min(len);
        let last = self.last_input;
        let mut found = false;
        'points: for i in start.max(0)..scan {
            if !world.valid(&mut self.inputs[i as usize]) {
                continue;
            }
            let p = self.inputs[i as usize];
            for slot in 0..world.slots(&p) {
                if self.distributable(&p, slot, world) == 0 {
                    continue;
                }
                self.select(pos, true, i);
                found = true;
                break 'points;
            }
        }
        if !found && self.selection == Selection::RoundRobin {
            self.last_input = -1;
        }
        if self.last_input == len - 1 {
            self.last_input = -1;
        }
        // The next search starts elsewhere.
        self.idle &= self.last_input == last;
        found
    }

    /// `searchForDestination`.
    fn search_for_destination(&mut self, pos: [i32; 3], world: &mut impl World) -> bool {
        self.idle = true;
        let Some((item, count)) = self.held.clone() else {
            return false;
        };
        let start = if self.selection == Selection::PreferFirst {
            0
        } else {
            self.last_output + 1
        };
        let len = self.outputs.len() as i32;
        let scan = if self.selection == Selection::ForcedRoundRobin {
            self.last_output + 2
        } else {
            len
        }
        .min(len);
        let last = self.last_output;
        let mut found = false;
        for i in start.max(0)..scan {
            if !world.valid(&mut self.outputs[i as usize]) {
                continue;
            }
            let p = self.outputs[i as usize];
            if world
                .insert(&p, &item, count, true)
                .is_some_and(|(_, n)| n == count)
            {
                continue;
            }
            self.select(pos, false, i);
            found = true;
            break;
        }
        if !found && self.selection == Selection::RoundRobin {
            self.last_output = -1;
        }
        if self.last_output == len - 1 {
            self.last_output = -1;
        }
        self.idle &= self.last_output == last;
        found
    }

    /// `selectIndex`.
    fn select(&mut self, pos: [i32; 3], input: bool, index: i32) {
        let phase = if input {
            Phase::MoveToInput
        } else {
            Phase::MoveToOutput
        };
        self.retarget(pos, phase, index);
        self.idle = false;
        if input {
            self.last_input = index;
        } else {
            self.last_output = index;
        }
    }

    /// `depositItem`.
    fn deposit(&mut self, pos: [i32; 3], world: &mut impl World) -> bool {
        let mut musical = false;
        if let Some(mut p) = self.target().copied()
            && world.valid(&mut p)
            && let Some((item, count)) = self.held.take()
        {
            self.held = world.insert(&p, &item, count, false);
            musical = p.kind == Kind::Jukebox && self.held.is_none();
        }
        world.deposited(pos, musical);
        let phase = if self.held.is_none() {
            Phase::SearchInputs
        } else {
            Phase::SearchOutputs
        };
        self.retarget(pos, phase, -1);
        self.idle = false;
        true
    }

    /// `collectItem`.
    fn collect(&mut self, pos: [i32; 3], world: &mut impl World) -> bool {
        if let Some(mut p) = self.target().copied()
            && world.valid(&mut p)
        {
            for slot in 0..world.slots(&p) {
                let amount = self.distributable(&p, slot, world);
                if amount == 0 {
                    continue;
                }
                self.held = world.extract(&p, slot, amount, false);
                let phase = if self.held.is_some() {
                    Phase::SearchOutputs
                } else {
                    Phase::SearchInputs
                };
                self.retarget(pos, phase, -1);
                self.idle = false;
                return true;
            }
        }
        self.retarget(pos, Phase::SearchInputs, -1);
        self.idle = false;
        true
    }

    /// `redstoneUpdate`: a new signal locks or frees it; freed, it looks for items at once.
    pub fn set_powered(&mut self, pos: [i32; 3], powered: bool, world: &mut impl World) -> bool {
        if powered == self.powered {
            return false;
        }
        self.powered = powered;
        if !powered {
            self.search_for_item(pos, world);
        }
        true
    }

    /// `ArmBlock.useItemOn` with something held: it goes to the player and the arm looks for
    /// inputs again.
    pub fn take_held(&mut self) -> Option<Stack> {
        let held = self.held.take()?;
        self.phase = Phase::SearchInputs;
        self.idle = false;
        Some(held)
    }

    /// The points an arm at `pos` may use (`ArmInteractionPointHandler.flushSettings`): closer
    /// than the range, inputs not deposit-only.
    pub fn set_points(
        &mut self,
        pos: [i32; 3],
        range: i32,
        inputs: Vec<Point>,
        outputs: Vec<Point>,
    ) {
        let near = |p: &Point| in_range(p.pos, pos, range);
        self.inputs = inputs
            .into_iter()
            .filter(|p| near(p) && !p.kind.deposit_only())
            .collect();
        self.outputs = outputs.into_iter().filter(near).collect();
        self.idle = false;
    }

    /// The points it reaches, inputs first.
    pub fn points(&self) -> impl Iterator<Item = &Point> {
        self.inputs.iter().chain(self.outputs.iter())
    }

    /// Whether a sleeping arm must still be woken by the lazy tick: one of the points it waits
    /// on does not report its changes.
    pub fn polls(&self) -> bool {
        let list = if self.held.is_some() {
            &self.outputs
        } else {
            &self.inputs
        };
        list.iter().any(|p| !p.kind.reported())
            || self
                .points()
                .any(|point| matches!(point.kind, Kind::Jukebox | Kind::Addon { .. }))
    }

    /// Whether items it could take wait for an output that does not report when it has room.
    pub fn blocked(&self) -> bool {
        self.refused && self.held.is_none() && self.outputs.iter().any(|p| !p.kind.reported())
    }
}

/// The arms of a dimension: each arm, the awake ones (the only ones that tick), the arms each
/// point position wakes, the sleeping arms only a lazy tick wakes, and the arms clients must
/// see again.
#[derive(Clone, Debug, Default)]
pub struct Arms {
    pub arms: HashMap<[i32; 3], Arm>,
    pub running: Vec<[i32; 3]>,
    pub watch: HashMap<[i32; 3], Vec<[i32; 3]>>,
    pub pollers: Vec<[i32; 3]>,
    pub changes: Vec<[i32; 3]>,
    /// Arms loaded, waiting for their block.
    pub saved: HashMap<[i32; 3], Arm>,
    /// Positions touched while the arms were moved out to tick (`take_for_tick`): this stands
    /// in for them meanwhile and has no watch map, so it keeps what it is told for `absorb`.
    deferred: Option<Vec<[i32; 3]>>,
}

impl Arms {
    /// An arm placed or loaded at `pos`.
    pub fn placed(&mut self, pos: [i32; 3], ceiling: bool) {
        if let Some(a) = self.arms.get_mut(&pos) {
            a.ceiling = ceiling;
            return;
        }
        let arm = match self.saved.remove(&pos) {
            Some(mut a) => {
                a.ceiling = ceiling;
                a
            }
            None => Arm::new(ceiling),
        };
        self.arms.insert(pos, arm);
        self.watch_points(pos);
        self.wake(pos);
        self.changes.push(pos);
    }

    /// `ArmBlockEntity.read`: a placed arm takes `arm`'s points, phase, target, movement, held
    /// stack, selection mode, `Powered` and goggles at once, keeping how it hangs, its last
    /// points and its lazy tick; one not found yet takes `arm` when it is.
    pub fn read(&mut self, pos: [i32; 3], arm: Arm) {
        let Some(mut live) = self.arms.remove(&pos) else {
            self.saved.insert(pos, arm);
            return;
        };
        self.unwatch(pos, &live);
        live.inputs = arm.inputs;
        live.outputs = arm.outputs;
        live.phase = arm.phase;
        live.progress = arm.progress;
        live.index = arm.index;
        live.held = arm.held;
        live.selection = arm.selection;
        live.powered = arm.powered;
        live.goggles = arm.goggles;
        self.arms.insert(pos, live);
        self.watch_points(pos);
        self.wake(pos);
        self.changes.push(pos);
    }

    /// An arm gone: what it held, to drop.
    pub fn removed(&mut self, pos: [i32; 3]) -> Option<Stack> {
        let arm = self.arms.remove(&pos)?;
        self.unwatch(pos, &arm);
        self.running.retain(|p| *p != pos);
        self.pollers.retain(|p| *p != pos);
        self.changes.push(pos);
        arm.held
    }

    fn unwatch(&mut self, pos: [i32; 3], arm: &Arm) {
        for p in arm.points() {
            if let Some(list) = self.watch.get_mut(&p.pos) {
                list.retain(|a| *a != pos);
                if list.is_empty() {
                    self.watch.remove(&p.pos);
                }
            }
        }
    }

    fn watch_points(&mut self, pos: [i32; 3]) {
        let Some(arm) = self.arms.get(&pos) else {
            return;
        };
        let points: Vec<[i32; 3]> = arm.points().map(|p| p.pos).collect();
        for p in points {
            let list = self.watch.entry(p).or_default();
            if !list.contains(&pos) {
                list.push(pos);
            }
        }
    }

    /// New points for the arm at `pos` (the debug command, standing in for the arm item).
    pub fn set_points(
        &mut self,
        pos: [i32; 3],
        range: i32,
        inputs: Vec<Point>,
        outputs: Vec<Point>,
    ) {
        let Some(mut arm) = self.arms.remove(&pos) else {
            return;
        };
        self.unwatch(pos, &arm);
        arm.set_points(pos, range, inputs, outputs);
        self.arms.insert(pos, arm);
        self.watch_points(pos);
        self.wake(pos);
        self.changes.push(pos);
    }

    /// The arm at `pos` ticks again.
    pub fn wake(&mut self, pos: [i32; 3]) {
        if let Some(a) = self.arms.get_mut(&pos) {
            a.idle = false;
            if !self.running.contains(&pos) {
                self.running.push(pos);
            }
            self.pollers.retain(|p| *p != pos);
        }
    }

    /// What a point at `at` holds or takes changed: the arms using it wake. A miss is one
    /// lookup in an empty map when no arm is placed.
    pub fn touched(&mut self, at: [i32; 3]) {
        if let Some(log) = &mut self.deferred {
            log.push(at);
            return;
        }
        if self.watch.is_empty() {
            return;
        }
        let Some(list) = self.watch.get(&at) else {
            return;
        };
        for pos in list.clone() {
            self.wake(pos);
        }
    }

    /// Moves the arms out to tick (their points reach into the world that holds them); what
    /// `self` is told meanwhile is kept for `absorb`.
    pub fn take_for_tick(&mut self) -> Arms {
        let arms = std::mem::take(self);
        self.deferred = Some(Vec::new());
        arms
    }

    /// Joins what the stand-in `interim` (left by `take_for_tick`) recorded while `self` ticked:
    /// changes, arms placed or loaded, the points they watch, which of them tick or poll, and
    /// the positions touched, which wake the arms watching them as they would have.
    pub fn absorb(&mut self, interim: Arms) {
        self.changes.extend(interim.changes);
        for (p, arm) in interim.arms {
            self.arms.entry(p).or_insert(arm);
        }
        self.saved.extend(interim.saved);
        for (at, list) in interim.watch {
            let watching = self.watch.entry(at).or_default();
            for pos in list {
                if !watching.contains(&pos) {
                    watching.push(pos);
                }
            }
        }
        for pos in interim.running {
            self.wake(pos);
        }
        for pos in interim.pollers {
            if self.arms.contains_key(&pos)
                && !self.running.contains(&pos)
                && !self.pollers.contains(&pos)
            {
                self.pollers.push(pos);
            }
        }
        for at in interim.deferred.into_iter().flatten() {
            self.touched(at);
        }
    }

    /// Each tick: the lazy tick comes round for sleeping arms whose points don't report changes.
    pub fn poll(&mut self, game_time: u64) {
        if self.pollers.is_empty() || !game_time.is_multiple_of(u64::from(LAZY_RATE) + 1) {
            return;
        }
        for pos in std::mem::take(&mut self.pollers) {
            self.wake(pos);
        }
    }

    /// Ticks the awake arms (`speed_of` their kinetic speed); those that have nothing left to do
    /// sleep, those clients must see again are listed in `changes`.
    pub fn tick(&mut self, speed_of: impl Fn([i32; 3]) -> f32, world: &mut impl World) {
        if self.running.is_empty() {
            return;
        }
        let running = std::mem::take(&mut self.running);
        for pos in running {
            let Some(mut arm) = self.arms.remove(&pos) else {
                continue;
            };
            let speed = speed_of(pos);
            let changed = arm.tick(pos, speed, world);
            if changed {
                self.changes.push(pos);
            }
            let busy = arm.busy(speed);
            let waits = !busy && arm.idle;
            let blocked = waits && arm.blocked();
            let polls = blocked || (waits && arm.polls());
            // Gone by the next poll.
            let passing = blocked && arm.inputs.iter().any(|p| world.passing(p));
            self.arms.insert(pos, arm);
            if busy || passing {
                if !self.running.contains(&pos) {
                    self.running.push(pos);
                }
            } else if polls && !self.pollers.contains(&pos) {
                self.pollers.push(pos);
            }
        }
    }

    /// The arms of a column, to save.
    pub fn column(&self, cx: i32, cz: i32) -> Vec<([i32; 3], Arm)> {
        let mut v: Vec<([i32; 3], Arm)> = self
            .arms
            .iter()
            .filter(|(p, _)| (p[0] >> 4, p[2] >> 4) == (cx, cz))
            .map(|(p, a)| (*p, a.clone()))
            .collect();
        v.sort_by_key(|(p, _)| *p);
        v
    }

    /// A column left: its arms are forgotten (they were saved with it).
    pub fn column_unloaded(&mut self, cx: i32, cz: i32) {
        let gone: Vec<[i32; 3]> = self
            .arms
            .keys()
            .filter(|p| (p[0] >> 4, p[2] >> 4) == (cx, cz))
            .copied()
            .collect();
        for pos in gone {
            if let Some(arm) = self.arms.remove(&pos) {
                self.unwatch(pos, &arm);
            }
            self.running.retain(|p| *p != pos);
            self.pollers.retain(|p| *p != pos);
        }
        self.saved.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
    }
}

/// The arm's parts as `ArmRenderer` poses them, in block units with the base's yaw left out (the
/// GPU turns every part about the block's vertical axis by the yaw, negated on the ceiling):
/// base, lower body, upper body, claw, upper grip, lower grip, and the held item's pose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Poses {
    pub base: Mat4,
    pub lower: Mat4,
    pub upper: Mat4,
    pub claw: Mat4,
    pub upper_grip: Mat4,
    pub lower_grip: Mat4,
    pub item: Mat4,
}

/// The joints at a moment: Create's renderer values (`lowerArmAngle - 135`, `upperArmAngle -
/// 90`, `headAngle`).
pub fn poses(a: &Angles, ceiling: bool, held: Option<bool>) -> Poses {
    let rx = |d: f32| Mat4::from_rotation_x(d.to_radians());
    let t = |x: f32, y: f32, z: f32| Mat4::from_translation(Vec3::new(x, y, z));
    let mut m = t(0.5, 0.5, 0.5);
    if ceiling {
        m *= rx(180.0);
    }
    // transformBase (the yaw is the GPU's).
    m *= t(0.0, 4.0 / 16.0, 0.0);
    let base = m;
    // transformLowerArm(lower - 135): rotateX(lower).
    m *= t(0.0, 2.0 / 16.0, 0.0) * rx(a.lower);
    let lower = m;
    // transformUpperArm(upper - 90): rotateX(upper - 180).
    m *= t(0.0, 0.0, -14.0 / 16.0) * rx(a.upper - 90.0 - 90.0);
    let upper = m;
    // transformHead.
    m *= t(0.0, 0.0, -15.0 / 16.0) * rx(a.head - 45.0);
    let claw = m;
    let grip = |flip: f32| {
        let open = match held {
            Some(true) => 3.0 / 16.0,
            Some(false) => 5.0 / 64.0,
            None => 1.0 / 16.0,
        };
        m * t(0.0, -flip * open, -6.0 / 16.0)
    };
    let block_item = held == Some(true);
    let scale = if block_item { 0.5 } else { 0.625 };
    let item = m
        * rx(90.0)
        * t(
            0.0,
            if block_item {
                -9.0 / 16.0
            } else {
                -10.0 / 16.0
            },
            0.0,
        )
        * Mat4::from_scale(Vec3::splat(scale));
    Poses {
        base,
        lower,
        upper,
        claw,
        upper_grip: grip(-1.0),
        lower_grip: grip(1.0),
        item,
    }
}

/// The arm's joints and yaw at `progress` of a move from `from` (None: `NO_TARGET`) to `to`, its
/// base starting at `from_base` (`tickMovementProgress` on the client): the base turns the
/// whole way; the joints first fold to rest, then reach out.
pub fn at_progress(
    from: Option<Angles>,
    from_base: f32,
    to: Option<Angles>,
    progress: f32,
) -> Angles {
    let base = angle_lerp(progress, from_base, to.map_or(from_base, |t| t.base));
    let (prev, target) = if progress < 0.5 {
        (from.unwrap_or(NO_TARGET), NO_TARGET)
    } else {
        (NO_TARGET, to.unwrap_or(NO_TARGET))
    };
    let p = if progress == 1.0 {
        1.0
    } else {
        (progress % 0.5) * 2.0
    };
    let lerp = |a: f32, b: f32| a + (b - a) * p;
    Angles {
        base,
        lower: lerp(prev.lower, target.lower),
        upper: lerp(prev.upper, target.upper),
        head: angle_lerp(p, prev.head % 360.0, target.head % 360.0),
    }
}

/// The progress a tick adds at kinetic speed `speed`.
pub fn step(speed: f32) -> f32 {
    speed.abs().min(256.0) / 1024.0
}

/// The mod-message channel that brings arms to clients.
pub const CHANNEL: &str = "create:arm";

/// An arm as clients draw it: where it is, which way it hangs, its move (from, to, the base's
/// starting yaw, its progress when sent) and what it holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub pos: [i32; 3],
    pub gone: bool,
    pub ceiling: bool,
    pub goggles: bool,
    pub phase: Phase,
    pub progress: f32,
    pub from: Option<Angles>,
    pub to: Option<Angles>,
    pub from_base: f32,
    pub held: Option<String>,
    /// Its points and whether each is an input, for a wrench held at it
    /// (`ArmInteractionPointHandler.checkForWrench`).
    pub points: Vec<([i32; 3], bool)>,
}

impl Shown {
    /// What clients see of the arm at `pos`.
    pub fn of(pos: [i32; 3], arm: &Arm) -> Shown {
        Shown {
            pos,
            gone: false,
            ceiling: arm.ceiling,
            goggles: arm.goggles,
            phase: arm.phase,
            progress: arm.progress,
            from: arm.from,
            to: arm.target_angles(pos),
            from_base: arm.from_base,
            held: arm.held.as_ref().map(|h| shown_name(&h.0).to_owned()),
            points: arm
                .inputs
                .iter()
                .map(|p| (p.pos, true))
                .chain(arm.outputs.iter().map(|p| (p.pos, false)))
                .take(255)
                .collect(),
        }
    }
}

/// A list of points and whether each is an input, as the messages carry it.
pub fn encode_points(out: &mut Vec<u8>, points: &[([i32; 3], bool)]) {
    let n = points.len().min(255);
    out.push(n as u8);
    for (p, input) in &points[..n] {
        for c in p {
            out.extend_from_slice(&c.to_le_bytes());
        }
        out.push(u8::from(*input));
    }
}

/// `encode_points`' list, from the front of `d`.
pub fn decode_points(d: &mut &[u8]) -> Option<Vec<([i32; 3], bool)>> {
    let (&n, rest) = d.split_first()?;
    let n = usize::from(n);
    if rest.len() < n * 13 {
        return None;
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let e = &rest[i * 13..i * 13 + 13];
        let int = |k: usize| i32::from_le_bytes([e[k], e[k + 1], e[k + 2], e[k + 3]]);
        out.push(([int(0), int(4), int(8)], e[12] != 0));
    }
    *d = &rest[n * 13..];
    Some(out)
}

fn put_angles(out: &mut Vec<u8>, a: Option<Angles>) {
    match a {
        Some(a) => {
            out.push(1);
            for v in [a.base, a.lower, a.upper, a.head] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        None => out.push(0),
    }
}

/// Catnip's `Color.rainbowColor`: a hue round the wheel by `step` (1536 to a turn), as 0xRRGGBB.
pub fn rainbow_color(step: i32) -> u32 {
    fn in_phase(phase: i32, progress: i32) -> i32 {
        match phase % 6 {
            0 | 1 => 0,
            2 => progress,
            3 | 4 => 255,
            _ => 255 - progress,
        }
    }
    let local = step.unsigned_abs() % 1536;
    let (progress, blue_phase) = ((local % 256) as i32, (local / 256) as i32);
    let r = in_phase(blue_phase + 4, progress);
    let g = in_phase(blue_phase + 2, progress);
    let b = in_phase(blue_phase, progress);
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

/// Arms as messages (each well under the 30,000-byte limit).
pub fn encode(all: &[Shown]) -> Vec<Vec<u8>> {
    all.chunks(16)
        .map(|chunk| {
            let mut out = Vec::new();
            for s in chunk {
                for c in s.pos {
                    out.extend_from_slice(&c.to_le_bytes());
                }
                out.push(u8::from(s.gone) | u8::from(s.ceiling) << 1 | u8::from(s.goggles) << 2);
                out.push(s.phase.index());
                out.extend_from_slice(&s.progress.to_le_bytes());
                out.extend_from_slice(&s.from_base.to_le_bytes());
                put_angles(&mut out, s.from);
                put_angles(&mut out, s.to);
                let held = s.held.as_deref().map_or("", shown_name);
                out.extend_from_slice(&(held.len() as u16).to_le_bytes());
                out.extend_from_slice(held.as_bytes());
                encode_points(&mut out, &s.points);
            }
            out
        })
        .collect()
}

/// A message's arms; a malformed tail is dropped.
pub fn decode(mut d: &[u8]) -> Vec<Shown> {
    fn take<'a>(d: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        if d.len() < n {
            return None;
        }
        let (a, b) = d.split_at(n);
        *d = b;
        Some(a)
    }
    fn f32_of(d: &mut &[u8]) -> Option<f32> {
        Some(f32::from_le_bytes(take(d, 4)?.try_into().ok()?))
    }
    fn angles(d: &mut &[u8]) -> Option<Option<Angles>> {
        if take(d, 1)?[0] == 0 {
            return Some(None);
        }
        Some(Some(Angles {
            base: f32_of(d)?,
            lower: f32_of(d)?,
            upper: f32_of(d)?,
            head: f32_of(d)?,
        }))
    }
    let mut out = Vec::new();
    let one = |d: &mut &[u8]| -> Option<Shown> {
        let p = take(d, 12)?;
        let int = |i: usize| i32::from_le_bytes(p[i..i + 4].try_into().unwrap());
        let pos = [int(0), int(4), int(8)];
        let flags = take(d, 1)?[0];
        let phase = Phase::from_index(take(d, 1)?[0]);
        let progress = f32_of(d)?;
        let from_base = f32_of(d)?;
        let from = angles(d)?;
        let to = angles(d)?;
        let n = usize::from(u16::from_le_bytes(take(d, 2)?.try_into().ok()?));
        let held = String::from_utf8_lossy(take(d, n)?).into_owned();
        let points = decode_points(d)?;
        Some(Shown {
            pos,
            gone: flags & 1 != 0,
            ceiling: flags & 2 != 0,
            goggles: flags & 4 != 0,
            phase,
            progress,
            from,
            to,
            from_base,
            held: (!held.is_empty()).then_some(held),
            points,
        })
    };
    while !d.is_empty() {
        match one(&mut d) {
            Some(s) => out.push(s),
            None => break,
        }
    }
    out.retain(|s| {
        let angles = [s.from, s.to].into_iter().flatten();
        let angles = angles.flat_map(|a| [a.base, a.lower, a.upper, a.head]);
        crate::sane::place(s.pos)
            && s.points.iter().all(|(p, _)| crate::sane::place(*p))
            && crate::sane::finite(angles.chain([s.progress, s.from_base]))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_keeps_how_a_placed_arm_hangs_and_waits_for_an_unplaced_one() {
        let mut arms = Arms::default();
        let p = [0, 64, 0];
        arms.placed(p, true);
        let mut saved = Arm::new(false);
        saved.powered = true;
        arms.read(p, saved.clone());
        assert!(arms.arms[&p].powered && arms.arms[&p].ceiling);
        let q = [3, 64, 0];
        arms.read(q, saved);
        assert!(!arms.arms.contains_key(&q));
        arms.placed(q, false);
        assert!(arms.arms[&q].powered && !arms.arms[&q].ceiling);
    }

    #[test]
    fn read_keeps_the_last_points_of_a_placed_arm() {
        let mut arms = Arms::default();
        let p = [0, 64, 0];
        arms.placed(p, false);
        arms.arms.get_mut(&p).unwrap().last_input = 2;
        let mut saved = Arm::new(false);
        saved.index = 1;
        arms.read(p, saved);
        assert_eq!((arms.arms[&p].index, arms.arms[&p].last_input), (1, 2));
    }

    #[test]
    fn the_rainbow_goes_red_yellow_green() {
        assert_eq!(rainbow_color(0), 0xFF0000);
        assert_eq!(rainbow_color(256), 0xFFFF00);
        assert_eq!(rainbow_color(512), 0x00FF00);
        assert_eq!(rainbow_color(1536), 0xFF0000);
        assert_eq!(rainbow_color(-256), 0xFFFF00);
    }

    /// Depots as a world: their stack by position (a depot takes into its one held slot while
    /// it holds the same item, up to 64).
    #[derive(Default)]
    struct Depots {
        stacks: HashMap<[i32; 3], Stack>,
        locked: Vec<[i32; 3]>,
        /// The way they face.
        facing: Option<Dir>,
    }

    impl World for Depots {
        fn valid(&mut self, p: &mut Point) -> bool {
            p.facing = self.facing;
            true
        }
        fn slots(&mut self, p: &Point) -> usize {
            if p.kind.deposit_only() { 0 } else { 1 }
        }
        fn extract(&mut self, p: &Point, _: usize, amount: u8, simulate: bool) -> Option<Stack> {
            let s = self.stacks.get_mut(&p.pos)?;
            let n = s.1.min(amount);
            let out = (s.0.clone(), n);
            if !simulate {
                s.1 -= n;
                if s.1 == 0 {
                    self.stacks.remove(&p.pos);
                }
            }
            Some(out)
        }
        fn insert(&mut self, p: &Point, item: &str, count: u8, simulate: bool) -> Option<Stack> {
            let have = self.stacks.get(&p.pos).cloned();
            if have.as_ref().is_some_and(|h| h.0 != item) {
                return Some((item.to_owned(), count));
            }
            let room = 64 - have.as_ref().map_or(0, |h| h.1);
            let n = count.min(room);
            if !simulate && n > 0 {
                self.stacks
                    .insert(p.pos, (item.to_owned(), have.map_or(0, |h| h.1) + n));
            }
            (count > n).then(|| (item.to_owned(), count - n))
        }
        fn keep_alive(&mut self, p: &Point) {
            self.locked.push(p.pos);
        }
    }

    /// A blaze burner as a world: it uses up one lava bucket at a time, whose bucket it leaves
    /// (told only when the arm held that one alone).
    #[derive(Default)]
    struct Burner {
        fed: u8,
    }

    impl World for Burner {
        fn valid(&mut self, _: &mut Point) -> bool {
            true
        }
        fn slots(&mut self, _: &Point) -> usize {
            0
        }
        fn extract(&mut self, _: &Point, _: usize, _: u8, _: bool) -> Option<Stack> {
            None
        }
        fn insert(&mut self, _: &Point, item: &str, count: u8, simulate: bool) -> Option<Stack> {
            if item != "minecraft:lava_bucket" {
                return Some((item.to_owned(), count));
            }
            if !simulate {
                self.fed += 1;
            }
            match count {
                1 if simulate => None,
                1 => Some(("minecraft:bucket".into(), 1)),
                _ => Some((item.to_owned(), count - 1)),
            }
        }
    }

    fn depot(pos: [i32; 3]) -> Point {
        Point {
            pos,
            kind: Kind::Depot,
            facing: None,
        }
    }

    /// A point from a file that doesn't say which way it faces, and one whose block was turned.
    #[test]
    fn an_arm_aims_at_a_point_as_its_block_faces_now() {
        let mut points = Depots::default();
        points.stacks.insert([2, 0, 0], ("stick".into(), 1));
        let mut arm = Arm::new(false);
        arm.set_points([0; 3], 5, vec![depot([2, 0, 0])], vec![depot([0, 0, 2])]);
        points.facing = Some(Dir::East);
        assert!(arm.search_for_item([0; 3], &mut points));
        assert_eq!(arm.target().unwrap().facing, Some(Dir::East));
        assert!(arm.collect([0; 3], &mut points));
        points.facing = Some(Dir::North);
        assert!(arm.search_for_destination([0; 3], &mut points));
        assert_eq!(arm.target().unwrap().facing, Some(Dir::North));
    }

    #[test]
    fn addon_point_modes_follow_the_selected_type() {
        let mut selected = Vec::new();
        let mut point = depot([2, 0, 0]);
        point.kind = Kind::Addon {
            block: "test:pot",
            deposit_only: false,
            top_face: false,
            offset: None,
        };
        assert!(point.select(&mut selected));
        assert!(!point.select(&mut selected));
        assert!(point.select(&mut selected));
        point.kind = Kind::Addon {
            block: "test:slicer",
            deposit_only: true,
            top_face: true,
            offset: None,
        };
        assert!(!point.select(&mut selected));
        assert!(!point.select(&mut selected));
        assert_eq!(selected, [(point, false)]);
        assert!(!point.kind.reported());
        let mut machine = Arm::new(false);
        machine.set_points([0; 3], 5, vec![depot([-1, 0, 0])], vec![point]);
        assert!(
            machine.polls(),
            "a full addon output may free up before pickup"
        );
        assert_eq!(point.interaction(), (Vec3::new(2.5, 1.0, 0.5), Dir::Down));
        point.kind = Kind::Addon {
            block: "test:pot",
            deposit_only: false,
            top_face: false,
            offset: None,
        };
        assert_eq!(point.interaction(), (Vec3::new(2.5, 0.5, 0.5), Dir::Down));
        let low = Offset::from_local([0.5, 1.0 / 16.0, 0.5]).unwrap();
        point.kind = Kind::Addon {
            block: "test:board",
            deposit_only: false,
            top_face: true,
            offset: Some(low),
        };
        assert_eq!(
            point.interaction(),
            (Vec3::new(2.5, 1.0 / 16.0, 0.5), Dir::Down)
        );
        assert_eq!(
            Offset::from_local([-0.0, 0.0, -0.0]),
            Offset::from_local([0.0, 0.0, 0.0])
        );
        // The same type however it aims: the next click takes from it still.
        let mut aimed = Vec::new();
        let mut board = point;
        assert!(board.select(&mut aimed));
        if let Kind::Addon { offset, .. } = &mut board.kind {
            *offset = Offset::from_local([0.25, 0.0, 0.5]);
        }
        assert!(!board.select(&mut aimed));
        assert_eq!(aimed, [(board, false)]);
        let quarter = |d| match d {
            Dir::East => Dir::South,
            Dir::South => Dir::West,
            d => d,
        };
        assert_eq!(
            Offset::from_local([0.25, 2.0, -1.0])
                .unwrap()
                .turned(quarter),
            Offset::from_local([2.0, 2.0, 0.25]).unwrap()
        );
        assert!(Offset::from_local([f32::NAN, 0.5, 0.5]).is_none());
        assert!(Offset::from_local([0.5, f32::INFINITY, 0.5]).is_none());
        assert!(Offset::from_local([0.5, -1.0001, 0.5]).is_none());
        assert!(Offset::from_local([0.5, 2.0001, 0.5]).is_none());
        assert!(Offset::from_local([-1.0, 0.0, 2.0]).is_some());
        assert_eq!(
            Offset::from_local([-1.0, 2.0, 0.0]).unwrap().vec(),
            Vec3::new(-1.0, 2.0, 0.0)
        );
        for (index, kind) in Kind::ALL.into_iter().enumerate() {
            assert_eq!(kind.index() as usize, index);
            assert_eq!(Kind::from_index(kind.index()), Some(kind));
        }
    }

    #[test]
    fn an_arm_carries_a_stack_from_input_to_output() {
        let pos = [0, 0, 0];
        let mut arm = Arm::new(false);
        arm.set_points(pos, 5, vec![depot([2, 0, 0])], vec![depot([-2, 0, 0])]);
        let mut w = Depots::default();
        w.stacks
            .insert([2, 0, 0], ("minecraft:iron_ingot".into(), 16));
        // At 64 rpm the arm moves 1/16 a move per tick: 16 ticks to reach a point.
        let speed = 64.0;
        assert_eq!(step(speed), 1.0 / 16.0);
        // A fresh arm starts at progress 0: 16 ticks to settle, then it searches on the 16th.
        let mut ticks = 0;
        while arm.phase == Phase::SearchInputs {
            arm.tick(pos, speed, &mut w);
            ticks += 1;
        }
        assert_eq!(ticks, 16);
        assert_eq!((arm.phase, arm.index), (Phase::MoveToInput, 0));
        assert_eq!(arm.progress, 0.0);
        // Reaching for it keeps the belt item there; 16 ticks later it takes the whole stack.
        for _ in 0..15 {
            arm.tick(pos, speed, &mut w);
        }
        assert_eq!(w.locked.len(), 15);
        assert!(arm.held.is_none());
        arm.tick(pos, speed, &mut w);
        assert_eq!(arm.held, Some(("minecraft:iron_ingot".into(), 16)));
        assert_eq!((arm.phase, arm.index), (Phase::SearchOutputs, -1));
        assert!(!w.stacks.contains_key(&[2, 0, 0]));
        // It leaves the input's pose; the base keeps the input's yaw.
        let at_input = Angles::of(pos, &depot([2, 0, 0]), false);
        assert_eq!(arm.from, Some(at_input));
        assert_eq!(arm.from_base, at_input.base);
        // Folding back, it looks for an output at its lazy tick (on its first tick, then every 11
        // ticks from its 11th):
        // the 44th tick of its life, 12 into this move (progress 12/16, past half way), so it
        // turns to the output before reaching rest; 16 ticks later it puts the stack down.
        let mut ticks = 0;
        while arm.phase != Phase::MoveToOutput {
            arm.tick(pos, speed, &mut w);
            ticks += 1;
        }
        assert_eq!(ticks, 12);
        assert_eq!(arm.from, None, "it comes from rest");
        for _ in 0..16 {
            arm.tick(pos, speed, &mut w);
        }
        assert_eq!(arm.phase, Phase::SearchInputs);
        assert!(arm.held.is_none());
        assert_eq!(w.stacks[&[-2, 0, 0]], ("minecraft:iron_ingot".into(), 16));
        // Nothing left: the next search finds nothing and it sleeps.
        for _ in 0..16 {
            arm.tick(pos, speed, &mut w);
        }
        assert!(!arm.busy(speed));
    }

    #[test]
    fn what_a_point_hands_back_stays_in_the_arms_hand() {
        let pos = [0, 0, 0];
        let burner = Point {
            pos: [2, 0, 0],
            kind: Kind::BlazeBurner,
            facing: None,
        };
        let at_burner = |held: Stack| {
            let mut arm = Arm::new(false);
            arm.set_points(pos, 5, Vec::new(), vec![burner]);
            arm.phase = Phase::MoveToOutput;
            arm.index = 0;
            arm.progress = 1.0;
            arm.held = Some(held);
            arm
        };
        // The last lava bucket is used up and its bucket is the arm's to carry on.
        let mut w = Burner::default();
        let mut arm = at_burner(("minecraft:lava_bucket".into(), 1));
        assert!(arm.deposit(pos, &mut w));
        assert_eq!(w.fed, 1);
        assert_eq!(arm.held, Some(("minecraft:bucket".into(), 1)));
        assert_eq!((arm.phase, arm.index), (Phase::SearchOutputs, -1));
        // With more in hand one is used up and the rest stays.
        let mut arm = at_burner(("minecraft:lava_bucket".into(), 3));
        assert!(arm.deposit(pos, &mut w));
        assert_eq!(w.fed, 2);
        assert_eq!(arm.held, Some(("minecraft:lava_bucket".into(), 2)));
        assert_eq!(arm.phase, Phase::SearchOutputs);
        // A point that takes the whole stack leaves the hand empty.
        let mut w = Depots::default();
        let mut arm = at_burner(("minecraft:dirt".into(), 5));
        arm.outputs = vec![depot([-2, 0, 0])];
        assert!(arm.deposit(pos, &mut w));
        assert_eq!(arm.held, None);
        assert_eq!(arm.phase, Phase::SearchInputs);
        assert_eq!(w.stacks[&[-2, 0, 0]], ("minecraft:dirt".into(), 5));
    }

    #[test]
    fn round_robin_takes_inputs_in_turn() {
        let pos = [0, 0, 0];
        let mut arm = Arm::new(false);
        let inputs = vec![depot([1, 0, 0]), depot([0, 0, 1]), depot([-1, 0, 0])];
        arm.set_points(pos, 5, inputs, vec![depot([0, 0, -2])]);
        let mut w = Depots::default();
        for p in [[1, 0, 0], [0, 0, 1], [-1, 0, 0]] {
            w.stacks.insert(p, ("minecraft:dirt".into(), 1));
        }
        arm.progress = 1.0;
        let mut order = Vec::new();
        for _ in 0..400 {
            let before = (arm.phase, arm.index);
            arm.tick(pos, 256.0, &mut w);
            if arm.phase == Phase::MoveToInput && before.0 != Phase::MoveToInput {
                order.push(arm.index);
            }
        }
        assert_eq!(order, [0, 1, 2]);
        assert_eq!(w.stacks[&[0, 0, -2]].1, 3);
        // Prefer first always starts at the first: with only the last filled it still finds it.
        let mut arm = Arm::new(false);
        arm.selection = Selection::PreferFirst;
        arm.set_points(
            pos,
            5,
            vec![depot([1, 0, 0]), depot([2, 0, 0])],
            vec![depot([0, 0, -2])],
        );
        arm.progress = 1.0;
        let mut w = Depots::default();
        w.stacks.insert([2, 0, 0], ("minecraft:dirt".into(), 1));
        arm.tick(pos, 256.0, &mut w);
        assert_eq!((arm.phase, arm.index), (Phase::MoveToInput, 1));
    }

    #[test]
    fn full_outputs_and_redstone_hold_it() {
        let pos = [0, 0, 0];
        let mut arm = Arm::new(false);
        arm.set_points(pos, 5, vec![depot([2, 0, 0])], vec![depot([-2, 0, 0])]);
        arm.progress = 1.0;
        let mut w = Depots::default();
        w.stacks.insert([2, 0, 0], ("minecraft:dirt".into(), 4));
        // The output holds something else: nothing is distributable, the arm sleeps.
        w.stacks.insert([-2, 0, 0], ("minecraft:stone".into(), 1));
        arm.tick(pos, 32.0, &mut w);
        assert_eq!(arm.phase, Phase::SearchInputs);
        assert!(!arm.busy(32.0));
        // Room again; powered it still takes nothing, freed it searches at once.
        w.stacks.remove(&[-2, 0, 0]);
        assert!(arm.set_powered(pos, true, &mut w));
        arm.idle = false;
        arm.tick(pos, 32.0, &mut w);
        assert_eq!(arm.phase, Phase::SearchInputs);
        assert!(arm.set_powered(pos, false, &mut w));
        assert_eq!(arm.phase, Phase::MoveToInput);
        // Without speed it never gets there, and costs nothing.
        assert!(!arm.busy(0.0));
    }

    #[test]
    fn points_out_of_range_or_deposit_only_inputs_are_dropped() {
        let mut arm = Arm::new(false);
        let funnel = Point {
            pos: [1, 0, 0],
            kind: Kind::Funnel,
            facing: Some(Dir::East),
        };
        arm.set_points(
            [0, 0, 0],
            5,
            vec![depot([4, 3, 0]), depot([3, 3, 2]), funnel],
            vec![funnel, depot([5, 0, 0])],
        );
        // 4² + 3² = 25 is not closer than 5; 9 + 9 + 4 = 22 is.
        assert_eq!(arm.inputs, [depot([3, 3, 2])]);
        assert_eq!(arm.outputs, [funnel]);
    }

    #[test]
    fn points_at_extreme_coordinates_neither_overflow_nor_wrap_into_range() {
        let (lo, hi) = (i32::MIN, i32::MAX);
        // Distances of 2^32 - 1 per axis: the subtraction and its square both overflow i32/i64.
        let mut arm = Arm::new(false);
        arm.set_points(
            [lo, 0, lo],
            5,
            vec![depot([hi, 0, hi])],
            vec![depot([hi, 0, hi])],
        );
        assert!(arm.inputs.is_empty() && arm.outputs.is_empty());
        arm.set_points(
            [hi, 0, hi],
            5,
            vec![depot([lo, 0, lo])],
            vec![depot([lo, 0, lo])],
        );
        assert!(arm.inputs.is_empty() && arm.outputs.is_empty());
        // Near the boundary a point still counts (9 + 9 = 18 < 25); one 5 away on an axis does not.
        let near = depot([hi - 3, 0, hi - 3]);
        let far = depot([hi - 5, 0, hi]);
        arm.set_points([hi, 0, hi], 5, vec![near, far], vec![near, far]);
        assert_eq!(arm.inputs, [near]);
        assert_eq!(arm.outputs, [near]);
    }

    #[test]
    fn angles_reach_down_to_a_depot_beside_it() {
        // A depot two blocks south of an arm on the floor: the base turns to face south
        // (atan2(0, 2) + 180 = 180), the joints reach out and down.
        let a = Angles::of([0, 0, 0], &depot([0, 0, 2]), false);
        assert!((a.base - 180.0).abs() < 1e-4, "{a:?}");
        assert!(a.lower < 135.0 && a.lower > 0.0, "{a:?}");
        assert!(a.upper > 45.0, "{a:?}");
        // East: atan2(2, 0) + 180 = 270.
        let e = Angles::of([0, 0, 0], &depot([2, 0, 0]), false);
        assert!((e.base - 270.0).abs() < 1e-4);
        // On the ceiling the yaw mirrors: 180 - 270 = -90.
        let c = Angles::of([0, 4, 0], &depot([2, 2, 0]), true);
        assert!((c.base + 90.0).abs() < 1e-4);
        // Too far to reach: the segments stretch out straight (beta 180).
        let far = Angles::new([0, 0, 0], Vec3::new(8.5, 0.5, 0.5), Dir::Down, false);
        assert!((far.upper - 180.0).abs() < 1e-3, "{far:?}");
    }

    #[test]
    fn a_move_folds_then_reaches() {
        let to = Angles {
            base: 90.0,
            lower: 60.0,
            upper: 100.0,
            head: -30.0,
        };
        // Half way: at rest, the base half turned.
        let half = at_progress(None, 0.0, Some(to), 0.5);
        assert_eq!((half.lower, half.upper), (NO_TARGET.lower, NO_TARGET.upper));
        assert_eq!(half.base, 45.0);
        let end = at_progress(None, 0.0, Some(to), 1.0);
        assert_eq!(end, to);
        // The base turns the short way round: 350 → 10 passes 0.
        let short = at_progress(None, 350.0, Some(Angles { base: 10.0, ..to }), 0.5);
        assert_eq!(short.base, 360.0);
        // Without a target the base stays.
        assert_eq!(at_progress(Some(to), 90.0, None, 0.3).base, 90.0);
        assert_eq!(shortest_angle_diff(-170.0, 170.0), -20.0);
    }

    #[test]
    fn poses_chain_the_joints() {
        let p = poses(&NO_TARGET, false, None);
        // The base sits 4 px above the centre.
        let b = p.base.transform_point3(Vec3::ZERO);
        assert!((b - Vec3::new(0.5, 0.75, 0.5)).length() < 1e-6);
        // Folded at rest, the claw is back near the base and above it.
        let claw = p.claw.transform_point3(Vec3::ZERO);
        assert!(claw.y > 0.75, "{claw}");
        // Hung from the ceiling, everything is mirrored below the centre.
        let c = poses(&NO_TARGET, true, None);
        assert!(c.base.transform_point3(Vec3::ZERO).y < 0.5);
        // Holding a block item opens the grips wider.
        let open = poses(&NO_TARGET, false, Some(true));
        let d = |q: &Poses| {
            (q.upper_grip.transform_point3(Vec3::ZERO) - q.lower_grip.transform_point3(Vec3::ZERO))
                .length()
        };
        assert!(d(&open) > d(&p));
    }

    #[test]
    fn messages_round_trip() {
        let s = Shown {
            pos: [1, -64, 3],
            gone: false,
            ceiling: true,
            goggles: true,
            phase: Phase::MoveToOutput,
            progress: 0.25,
            from: None,
            to: Some(NO_TARGET),
            from_base: 12.5,
            held: Some("minecraft:dirt".into()),
            points: vec![([2, -64, 3], true), ([-1, -63, 3], false)],
        };
        let gone = Shown {
            gone: true,
            held: None,
            ..s.clone()
        };
        let m = encode(&[s.clone(), gone.clone()]);
        assert_eq!(decode(&m[0]), [s, gone]);
    }

    #[test]
    fn idle_arms_sleep_until_a_point_changes() {
        let mut arms = Arms::default();
        let pos = [0, 0, 0];
        arms.placed(pos, false);
        arms.set_points(pos, 5, vec![depot([2, 0, 0])], vec![depot([-2, 0, 0])]);
        let mut d = Depots::default();
        for _ in 0..20 {
            arms.tick(|_| 64.0, &mut d);
        }
        assert!(arms.running.is_empty(), "nothing to take: asleep");
        assert!(arms.pollers.is_empty(), "depots report their changes");
        // A stack arrives on the input depot: the arm wakes and takes it.
        d.stacks.insert([2, 0, 0], ("minecraft:dirt".into(), 2));
        arms.touched([1, 0, 0]);
        assert!(arms.running.is_empty(), "not one of its points");
        arms.touched([2, 0, 0]);
        assert_eq!(arms.running, [pos]);
        for _ in 0..20 {
            arms.tick(|_| 64.0, &mut d);
        }
        assert_eq!(arms.arms[&pos].held, Some(("minecraft:dirt".into(), 2)));
        // A millstone input is not reported: the arm is woken by its lazy tick instead.
        let mut a2 = Arms::default();
        a2.placed(pos, false);
        let mill = Point {
            pos: [0, 0, 2],
            kind: Kind::Millstone,
            facing: None,
        };
        a2.set_points(pos, 5, vec![mill], vec![depot([0, 0, -2])]);
        let mut empty = Depots::default();
        for _ in 0..20 {
            a2.tick(|_| 64.0, &mut empty);
        }
        assert!(a2.running.is_empty());
        assert_eq!(a2.pollers, [pos]);
        a2.poll(10);
        assert!(a2.running.is_empty());
        a2.poll(11);
        assert_eq!(a2.running, [pos]);
        // Removed: what it held drops, nothing watches its points any more.
        assert_eq!(arms.removed(pos), Some(("minecraft:dirt".into(), 2)));
        assert!(arms.watch.is_empty());
    }

    /// A belt of seven going east, the arm's input or output its fourth segment, and a depot.
    struct Line {
        belt: crate::belt::Inventory,
        rpm: f32,
        depot: Depots,
        /// A depot takes one stack at a time; false also refuses it.
        room: bool,
    }

    const SEGMENT: [i32; 3] = [3, 0, 0];

    impl Line {
        fn new(rpm: f32) -> Line {
            Line {
                belt: crate::belt::Inventory::from_saved(Vec::new(), true),
                rpm,
                depot: Depots::default(),
                room: true,
            }
        }

        fn put(&mut self, at: f32, item: &str) {
            let mut i = crate::belt::Item::new(item, 1, 0, false);
            i.position = at;
            self.belt.add(i);
        }

        /// The belt's tick and what the glue tells the arms of it.
        fn tick(&mut self, arms: &mut Arms) {
            struct Open;
            impl crate::belt::Surroundings for Open {
                fn ending(&mut self) -> crate::belt::Ending {
                    crate::belt::Ending::Eject
                }
                fn insert(&mut self, _: &crate::belt::Item) -> Option<u8> {
                    None
                }
                fn process(
                    &mut self,
                    _: i32,
                    _: &mut crate::belt::Item,
                    _: bool,
                    _: &crate::belt::Live<'_>,
                ) -> Option<crate::belt::Process> {
                    None
                }
            }
            let speed = crate::belt::movement_speed(self.rpm);
            let out = self.belt.tick(7, speed, true, &mut Open);
            if out.changed {
                arms.touched(SEGMENT);
            }
            for i in out.passed {
                arms.touched([i, 0, 0]);
            }
        }
    }

    impl World for Line {
        fn valid(&mut self, _: &mut Point) -> bool {
            true
        }
        fn slots(&mut self, _: &Point) -> usize {
            1
        }
        fn extract(&mut self, p: &Point, slot: usize, n: u8, simulate: bool) -> Option<Stack> {
            if p.kind == Kind::Belt {
                self.belt.extract_at(p.pos[0], n, simulate)
            } else {
                self.depot.extract(p, slot, n, simulate)
            }
        }
        fn insert(&mut self, p: &Point, item: &str, count: u8, simulate: bool) -> Option<Stack> {
            if p.kind != Kind::Belt {
                if self.room && item == "iron" {
                    return self.depot.insert(p, item, count, simulate);
                }
                return Some((item.to_owned(), count));
            }
            let at = p.pos[0];
            if !self.belt.can_insert_at_from_side(at, Dir::Up, Dir::East) {
                return Some((item.to_owned(), count));
            }
            if !simulate {
                let mut i = crate::belt::Item::new(item, count, 0, false);
                i.position = at as f32 + 0.5 - 1.0 / 16.0;
                i.inserted_at = at;
                i.inserted_from = Some(Dir::Up);
                self.belt.add(i);
            }
            None
        }
        fn keep_alive(&mut self, p: &Point) {
            let middle = p.pos[0] as f32 + 0.5;
            let near = |s: &&mut crate::belt::Item| (s.position - middle).abs() < 0.51;
            if p.kind == Kind::Belt
                && let Some(s) = self.belt.items.iter_mut().find(near)
            {
                s.held_externally = true;
            }
        }
        fn passing(&mut self, p: &Point) -> bool {
            p.kind == Kind::Belt && self.belt.stack_at(p.pos[0]).is_some_and(|s| !s.stalled)
        }
    }

    /// Ticks an arm between `input` and `output`, `each` changing the line first; as Java's when
    /// `awake`, searching every tick. When it held something, by tick, and the ticks it ran.
    fn run_line(
        mut line: Line,
        rpm: f32,
        (input, output): (Point, Point),
        awake: bool,
        mut each: impl FnMut(u32, &mut Line, &mut Arms),
    ) -> (Vec<u32>, usize) {
        let pos = [3, 0, 2];
        let mut arms = Arms::default();
        arms.placed(pos, false);
        arms.set_points(pos, 5, vec![input], vec![output]);
        arms.arms.get_mut(&pos).unwrap().progress = 1.0;
        let (mut taken, mut ran) = (Vec::new(), 0);
        for t in 0..1200 {
            each(t, &mut line, &mut arms);
            line.tick(&mut arms);
            arms.poll(u64::from(t));
            if awake {
                arms.wake(pos);
            }
            ran += arms.running.len();
            let held = arms.arms[&pos].held.is_some();
            arms.tick(|_| rpm, &mut line);
            if !held && arms.arms[&pos].held.is_some() {
                taken.push(t);
            }
        }
        (taken, ran)
    }

    fn segment() -> Point {
        Point {
            pos: SEGMENT,
            kind: Kind::Belt,
            facing: None,
        }
    }

    #[test]
    fn a_sleeping_arm_takes_the_passing_items_one_that_looks_every_tick_takes() {
        for belt in [8.0, 16.0, 64.0, 128.0, 256.0] {
            for rpm in [16.0, 64.0, 256.0] {
                let run = |awake| {
                    let points = (segment(), depot([3, 0, 4]));
                    run_line(Line::new(belt), rpm, points, awake, |t, line, arms| {
                        if t % 600 == 5 {
                            line.put(0.5, "iron");
                        }
                        if t % 600 == 590 {
                            line.depot.stacks.clear();
                            arms.touched([3, 0, 4]);
                        }
                    })
                };
                let (java, (taken, ran)) = (run(true), run(false));
                assert_eq!(java.0, taken, "belt {belt}, arm {rpm}");
                assert!(belt > 200.0 || taken.len() == 2, "{belt} {rpm} {taken:?}");
                assert!(ran < 700, "asleep while nothing passes: {ran}");
            }
        }
    }

    #[test]
    fn a_sleeping_arm_puts_the_next_stack_on_a_belt_once_there_is_room() {
        for belt in [8.0, 16.0, 64.0, 256.0] {
            let run = |awake| {
                let points = (depot([3, 0, 4]), segment());
                let fill = |_, line: &mut Line, arms: &mut Arms| {
                    line.depot.stacks.entry([3, 0, 4]).or_insert_with(|| {
                        arms.touched([3, 0, 4]);
                        ("iron".into(), 1)
                    });
                };
                run_line(Line::new(belt), 256.0, points, awake, fill)
                    .0
                    .len()
            };
            let (java, now) = (run(true), run(false));
            // Asleep its lazy tick stands still, which shifts when it looks for an output.
            assert!(java.abs_diff(now) <= 3, "belt {belt}: {java} {now}");
        }
    }

    #[test]
    fn an_arm_takes_an_item_in_reach_when_an_output_that_tells_nothing_frees_up() {
        let addon = Kind::Addon {
            block: "test:pot",
            deposit_only: true,
            top_face: false,
            offset: None,
        };
        for kind in [Kind::Depot, Kind::Saw, addon] {
            for free in 200..240 {
                let run = |awake| {
                    let output = Point {
                        kind,
                        ..depot([3, 0, 4])
                    };
                    let points = (segment(), output);
                    run_line(Line::new(32.0), 64.0, points, awake, |t, line, arms| {
                        if t == 150 {
                            line.room = false;
                            line.put(0.5, "iron");
                        }
                        if t == free {
                            line.room = true;
                            if kind.reported() {
                                arms.touched([3, 0, 4]);
                            }
                        }
                    })
                };
                let (java, (taken, ran)) = (run(true), run(false));
                assert_eq!(java.0, taken, "{kind:?}, free at {free}");
                assert!(ran < 250, "asleep while nothing passes: {ran}");
            }
        }
    }

    #[test]
    fn an_arm_sees_the_stack_behind_one_its_output_refuses() {
        let run = |awake| {
            let points = (segment(), depot([3, 0, 4]));
            run_line(Line::new(8.0), 64.0, points, awake, |t, line, _| {
                if t == 5 {
                    line.put(2.0, "gold");
                    line.put(1.25, "iron");
                }
            })
        };
        assert_eq!(run(true).0, run(false).0);
        assert_eq!(run(false).0.len(), 1);
    }

    #[test]
    fn an_arm_past_its_last_point_looks_at_the_first_again() {
        // Its first input still holds items when the rest of the round has none.
        let pos = [0, 0, 0];
        let mut arms = Arms::default();
        arms.placed(pos, false);
        let (a, b) = (depot([2, 0, 0]), depot([2, 0, 2]));
        arms.set_points(pos, 5, vec![a, b], vec![depot([-2, 0, 0])]);
        arms.arms.get_mut(&pos).unwrap().last_input = 0;
        let mut d = Depots::default();
        d.stacks.insert(a.pos, ("iron".into(), 2));
        for _ in 0..60 {
            arms.tick(|_| 64.0, &mut d);
        }
        assert!(!d.stacks.contains_key(&a.pos));
    }

    #[test]
    fn a_point_touched_while_the_arms_tick_still_wakes_its_arms() {
        let mut arms = Arms::default();
        let (a, b) = ([0, 0, 0], [0, 0, 8]);
        for pos in [a, b] {
            arms.placed(pos, false);
            arms.set_points(pos, 5, vec![depot([2, 0, 4])], vec![depot([-2, 0, 4])]);
        }
        let mut d = Depots::default();
        for _ in 0..20 {
            arms.tick(|_| 64.0, &mut d);
        }
        assert!(arms.running.is_empty(), "both asleep");
        // Both are woken by [2, 0, 4]; one is ticking when the point changes.
        arms.wake(a);
        let mut ticking = arms.take_for_tick();
        arms.touched([2, 0, 4]);
        arms.touched([9, 9, 9]);
        assert!(
            arms.running.is_empty() && arms.watch.is_empty(),
            "kept, not acted on"
        );
        ticking.tick(|_| 64.0, &mut d);
        ticking.running.clear();
        ticking.absorb(arms);
        assert!(ticking.running.contains(&a) && ticking.running.contains(&b));
        assert!(!ticking.arms[&b].idle);
    }

    #[test]
    fn arms_that_do_not_tick_record_no_touches() {
        let mut arms = Arms::default();
        arms.touched([1, 2, 3]);
        let mut ticking = arms.take_for_tick();
        ticking.absorb(arms);
        assert!(ticking.running.is_empty() && ticking.deferred.is_none());
    }

    #[test]
    fn commit_extract_returning_none_recovers_to_search_inputs() {
        struct FlakyInput {
            simulated: Option<Stack>,
            committed: Option<Stack>,
            deposited: Option<Stack>,
        }
        impl World for FlakyInput {
            fn valid(&mut self, _: &mut Point) -> bool {
                true
            }
            fn slots(&mut self, p: &Point) -> usize {
                if p.kind.deposit_only() { 0 } else { 1 }
            }
            fn extract(
                &mut self,
                p: &Point,
                _: usize,
                amount: u8,
                simulate: bool,
            ) -> Option<Stack> {
                if p.pos != [2, 0, 0] {
                    return None;
                }
                let stack = if simulate {
                    self.simulated.clone()?
                } else {
                    self.committed.take()?
                };
                Some((stack.0.clone(), stack.1.min(amount)))
            }
            fn insert(
                &mut self,
                p: &Point,
                item: &str,
                count: u8,
                simulate: bool,
            ) -> Option<Stack> {
                if p.pos != [-2, 0, 0] {
                    return Some((item.to_owned(), count));
                }
                if !simulate {
                    self.deposited = Some((item.to_owned(), count));
                }
                None
            }
        }

        let pos = [0, 0, 0];
        let mut arm = Arm::new(false);
        arm.set_points(pos, 5, vec![depot([2, 0, 0])], vec![depot([-2, 0, 0])]);
        arm.progress = 1.0;
        let mut world = FlakyInput {
            simulated: Some(("minecraft:dirt".into(), 2)),
            committed: None,
            deposited: None,
        };
        arm.tick(pos, 64.0, &mut world);
        assert_eq!(arm.phase, Phase::MoveToInput);
        for _ in 0..16 {
            arm.tick(pos, 64.0, &mut world);
        }
        assert_eq!(arm.held, None);
        assert_eq!((arm.phase, arm.index), (Phase::SearchInputs, -1));
        assert!(!arm.idle);
        world.committed = Some(("minecraft:dirt".into(), 2));
        for _ in 0..80 {
            arm.tick(pos, 64.0, &mut world);
        }
        assert_eq!(world.deposited, Some(("minecraft:dirt".into(), 2)));
        assert_eq!(arm.held, None);
    }

    #[test]
    fn a_print_keeps_an_arms_points_in_reach_and_its_selection() {
        let at = |pos| Point {
            pos,
            kind: Kind::Depot,
            facing: None,
        };
        let mut arm = Arm::new(false);
        arm.inputs = vec![at([12, 64, 0]), at([12, 64, 0]), at([99, 64, 0])];
        arm.outputs = vec![at([12, 64, 0]), at([10, 64, 3])];
        arm.selection = Selection::PreferFirst;
        arm.held = Some(("minecraft:diamond".into(), 64));
        let printed = arm.printed([10, 64, 0], 5);
        assert_eq!(printed.inputs, [at([12, 64, 0])]);
        assert_eq!(printed.outputs, [at([10, 64, 3])]);
        assert_eq!(printed.selection, Selection::PreferFirst);
        assert_eq!(printed.held, None);
    }
}
