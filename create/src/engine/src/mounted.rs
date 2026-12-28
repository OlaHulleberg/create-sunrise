//! Create's minecart contraptions (`MountedContraption`, `OrientedContraptionEntity`,
//! `MinecartContraptionItem`, `CartAssemblerBlockEntity.CartMovementMode`): the structure a cart
//! carries, the way it turns to follow its cart, where it goes back into the world, and its
//! motion as clients draw it (one part model gliding and turning on the GPU, sent again only
//! when the cart's motion leaves the prediction).

use crate::board::Label;
use crate::kinetics::Dir;

/// `CartAssemblerBlockEntity.CartMovementMode`, the assembler's value box
/// (`contraptions.cart_movement_mode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Rotate,
    RotatePaused,
    RotationLocked,
}

/// The modes' names in Create's lang (`create.contraptions.cart_movement_mode.*`), the board's
/// options in order.
pub const MODE_OPTIONS: [Label; 3] = [
    Label::Key("contraptions.cart_movement_mode.rotate"),
    Label::Key("contraptions.cart_movement_mode.rotate_paused"),
    Label::Key("contraptions.cart_movement_mode.rotation_locked"),
];

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Rotate, Mode::RotatePaused, Mode::RotationLocked];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn from_index(i: i32) -> Option<Mode> {
        usize::try_from(i)
            .ok()
            .and_then(|i| Mode::ALL.get(i).copied())
    }

    /// `NBTHelper.writeEnum` (`RotationMode`).
    pub fn name(self) -> &'static str {
        match self {
            Mode::Rotate => "ROTATE",
            Mode::RotatePaused => "ROTATE_PAUSED",
            Mode::RotationLocked => "ROTATION_LOCKED",
        }
    }

    pub fn read(name: &str) -> Mode {
        Mode::ALL
            .into_iter()
            .find(|m| m.name() == name)
            .unwrap_or_default()
    }

    /// `ScrollOptionBehaviour`: a scroll moves one option per step, clamped.
    pub fn scrolled(self, steps: i32) -> Mode {
        Mode::from_index((self.index() as i32 + steps).clamp(0, 2)).unwrap_or(self)
    }
}

/// `RailShape`, as rails' `shape` property names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailShape {
    NorthSouth,
    EastWest,
    AscendingEast,
    AscendingWest,
    AscendingNorth,
    AscendingSouth,
    SouthEast,
    SouthWest,
    NorthWest,
    NorthEast,
}

impl RailShape {
    pub fn read(v: &str) -> Option<RailShape> {
        Some(match v {
            "north_south" => RailShape::NorthSouth,
            "east_west" => RailShape::EastWest,
            "ascending_east" => RailShape::AscendingEast,
            "ascending_west" => RailShape::AscendingWest,
            "ascending_north" => RailShape::AscendingNorth,
            "ascending_south" => RailShape::AscendingSouth,
            "south_east" => RailShape::SouthEast,
            "south_west" => RailShape::SouthWest,
            "north_west" => RailShape::NorthWest,
            "north_east" => RailShape::NorthEast,
            _ => return None,
        })
    }

    pub fn ascending(self) -> bool {
        matches!(
            self,
            RailShape::AscendingEast
                | RailShape::AscendingWest
                | RailShape::AscendingNorth
                | RailShape::AscendingSouth
        )
    }

    /// `AbstractMinecart.EXITS` (`MinecartSim2020.MATRIX`): the two ends a rail joins, a block
    /// below for the low end of a slope.
    pub fn exits(self) -> ([i32; 3], [i32; 3]) {
        let (w, e, n, s) = ([-1, 0, 0], [1, 0, 0], [0, 0, -1], [0, 0, 1]);
        let below = |v: [i32; 3]| [v[0], -1, v[2]];
        match self {
            RailShape::NorthSouth => (n, s),
            RailShape::EastWest => (w, e),
            RailShape::AscendingEast => (below(w), e),
            RailShape::AscendingWest => (w, below(e)),
            RailShape::AscendingNorth => (n, below(s)),
            RailShape::AscendingSouth => (below(n), s),
            RailShape::SouthEast => (s, e),
            RailShape::SouthWest => (s, w),
            RailShape::NorthWest => (n, w),
            RailShape::NorthEast => (n, e),
        }
    }

    /// `MinecartSim2020.getRailVec`.
    pub fn vec(self) -> [f64; 3] {
        let d = std::f64::consts::FRAC_1_SQRT_2;
        match self {
            RailShape::AscendingNorth | RailShape::AscendingSouth | RailShape::NorthSouth => {
                [0.0, 0.0, 1.0]
            }
            RailShape::AscendingEast | RailShape::AscendingWest | RailShape::EastWest => {
                [1.0, 0.0, 0.0]
            }
            RailShape::NorthEast | RailShape::SouthWest => [d, 0.0, d],
            RailShape::NorthWest | RailShape::SouthEast => [d, 0.0, -d],
        }
    }
}

fn length(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// `Vec3.normalize`.
pub fn normalize(v: [f64; 3]) -> [f64; 3] {
    let d = length(v);
    if d < 1.0e-4 {
        [0.0; 3]
    } else {
        v.map(|c| c / d)
    }
}

/// `VecHelper.project`.
pub fn project(v: [f64; 3], onto: [f64; 3]) -> [f64; 3] {
    let l2 = onto[0] * onto[0] + onto[1] * onto[1] + onto[2] * onto[2];
    if l2 == 0.0 {
        return [0.0; 3];
    }
    let dot = v[0] * onto[0] + v[1] * onto[1] + v[2] * onto[2];
    onto.map(|c| c * dot / l2)
}

/// `AbstractContraptionEntity.yawFromVector`: degrees, the way `Direction.toYRot` counts them
/// (south 0, west 90, north 180, east 270).
pub fn yaw_from_vector(v: [f64; 3]) -> f32 {
    ((3.0 * std::f64::consts::PI / 2.0 + v[2].atan2(v[0])) / std::f64::consts::PI * 180.0) as f32
}

/// `Direction.toYRot`.
pub fn y_rot(d: Dir) -> f32 {
    match d {
        Dir::South => 0.0,
        Dir::West => 90.0,
        Dir::North => 180.0,
        Dir::East => 270.0,
        _ => 0.0,
    }
}

/// `AngleHelper.getShortestAngleDiff` (Java's `%`: the dividend's sign).
pub fn shortest_angle_diff(current: f64, target: f64) -> f32 {
    let current = current % 360.0;
    let target = target % 360.0;
    ((((target - current) % 360.0) + 540.0) % 360.0 - 180.0) as f32
}

/// `AngleHelper.getShortestAngleDiff(current, target, hint)`: a half turn goes the way `hint`
/// says.
pub fn shortest_angle_diff_hint(current: f64, target: f64, hint: f32) -> f32 {
    let diff = shortest_angle_diff(current, target);
    if (diff.abs() - 180.0).abs() < 1.0e-5 && diff.signum() != hint.signum() {
        return diff + 360.0 * hint.signum();
    }
    diff
}

/// `Contraption.getRadius(blocks, Y)` then `expandBoundsAroundAxis(Y)`: the contraption's
/// bounding box width along x (`getBoundingBox().getXsize()`).
pub fn x_size(blocks: &[([i32; 3], u32)]) -> f64 {
    let max = blocks
        .iter()
        .map(|(o, _)| o[0] * o[0] + o[2] * o[2])
        .max()
        .unwrap_or(0);
    let radius = f64::from(max).sqrt().ceil() as i32;
    f64::from(2 * radius + 3)
}

/// `OrientedContraptionEntity`'s `yaw`, `prevYaw`, `targetYaw` and `pitch` (only a contraption
/// on a coupling pitches, along the line between its carts).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Orientation {
    pub yaw: f32,
    pub prev_yaw: f32,
    pub target_yaw: f32,
    pub pitch: f32,
}

impl Orientation {
    /// `startAtYaw`.
    pub fn at(yaw: f32) -> Orientation {
        Orientation {
            yaw,
            prev_yaw: yaw,
            target_yaw: yaw,
            pitch: 0.0,
        }
    }
}

/// How a client has a contraption turned: `yaw` and `pitch` at its last tick and at this one.
/// Create's own entity turns in the client's tick; here the server's word may come between two
/// frames of one tick, and counts from the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClientTurn {
    pub yaw: [f32; 2],
    pub pitch: [f32; 2],
}

impl ClientTurn {
    pub fn at(yaw: f32, pitch: f32) -> ClientTurn {
        ClientTurn {
            yaw: [yaw; 2],
            pitch: [pitch; 2],
        }
    }

    /// A client tick, with the turn last heard of.
    pub fn tick(&mut self, yaw: f32, pitch: f32) {
        self.yaw = [self.yaw[1], yaw];
        self.pitch = [self.pitch[1], pitch];
    }
}

/// `OrientedContraptionEntity.updateOrientation` for a contraption on one cart (not on a
/// coupling): one its actors held still last tick (`wasStalled`) keeps the way it faces;
/// otherwise, unless its rotation is locked, it turns toward the cart's motion
/// (`deltaMovement`, along the rail it is on), at most `12 × |motion| / max(1, xSize / 6)`
/// degrees a tick, a half turn going the way the cart moved (`moved`). Whether it is still
/// turning.
pub fn orient(
    o: &mut Orientation,
    mode: Mode,
    was_stalled: bool,
    motion: [f64; 3],
    moved: [f64; 3],
    rail: Option<RailShape>,
    x_size: f64,
) -> bool {
    o.prev_yaw = o.yaw;
    if was_stalled || mode == Mode::RotationLocked {
        return false;
    }
    let mut m = normalize(motion);
    if let Some(shape) = rail {
        m = project(m, shape.vec());
    }
    let len = length(m);
    if len > 0.0 {
        o.target_yaw = yaw_from_vector(m);
        if o.target_yaw < 0.0 {
            o.target_yaw += 360.0;
        }
        if o.yaw < 0.0 {
            o.yaw += 360.0;
        }
    }
    o.prev_yaw = o.yaw;
    let max = (len * 12.0 / (x_size / 6.0).max(1.0)) as f32;
    let hint = shortest_angle_diff(f64::from(o.yaw), f64::from(yaw_from_vector(moved)));
    let approach =
        shortest_angle_diff_hint(f64::from(o.yaw), f64::from(o.target_yaw), hint).clamp(-max, max);
    o.yaw += approach;
    if shortest_angle_diff(f64::from(o.yaw), f64::from(o.target_yaw)).abs() < 1.0 {
        o.yaw = o.target_yaw;
        false
    } else {
        true
    }
}

/// `makeStructureTransform` (`-yaw + initialYaw`, to the nearest quarter): where each block
/// goes back, offset from the block the cart is in (`BlockPos.containing(anchor + .5)`), and the
/// quarter turn its state takes. The anchor (offset 0, `MinecartAnchorBlock`) is not placed
/// (`customBlockPlacement`).
pub fn placed_back(
    blocks: &[([i32; 3], u32)],
    initial_yaw: f32,
    yaw: f32,
) -> (i32, Vec<([i32; 3], u32)>) {
    let angle = -yaw + initial_yaw;
    let quarter = if angle == 0.0 {
        0
    } else {
        crate::contraption::quarter(angle)
    };
    let turned = blocks
        .iter()
        .filter(|(o, _)| *o != [0, 0, 0])
        .map(|(o, s)| {
            (
                crate::contraption::rotate(*o, quarter, crate::kinetics::Axis::Y),
                *s,
            )
        })
        .collect();
    (quarter, turned)
}

/// `MinecartContraptionItem.useOn`: a cart placed on a rail stands 1/16 up, half a block more
/// on a slope.
pub fn placed_cart(pos: [i32; 3], shape: Option<RailShape>) -> [f64; 3] {
    let up = if shape.is_some_and(RailShape::ascending) {
        0.5
    } else {
        0.0
    };
    [
        f64::from(pos[0]) + 0.5,
        f64::from(pos[1]) + 0.0625 + up,
        f64::from(pos[2]) + 0.5,
    ]
}

/// `MinecartContraptionItem.DISPENSER_BEHAVIOR`: where the dispenser at `pos` puts a cart on a
/// rail of `shape` before it (`on_front`) or below that.
pub fn dispensed_cart(pos: [i32; 3], facing: Dir, shape: RailShape, on_front: bool) -> [f64; 3] {
    let up = match (on_front, shape.ascending()) {
        (true, true) => 0.6,
        (true, false) => 0.1,
        (false, true) if facing != Dir::Down => -0.4,
        (false, _) => -0.9,
    };
    let step = facing.offset().map(f64::from);
    [
        f64::from(pos[0]) + 0.5 + step[0] * 1.125,
        f64::from(pos[1]) + step[1] + up,
        f64::from(pos[2]) + 0.5 + step[2] * 1.125,
    ]
}

/// A contraption on a cart: its blocks (offset from the anchor, which the cart is in), its
/// assembler's mode, the way it faced when assembled (`InitialOrientation`), how it is turned
/// now and whether a player placed it (`Placed`).
#[derive(Clone, Debug, PartialEq)]
pub struct Mounted {
    pub blocks: Vec<([i32; 3], u32)>,
    pub mode: Mode,
    pub initial: Dir,
    pub turn: Orientation,
    pub placed: bool,
}

impl Mounted {
    /// `OrientedContraptionEntity.create`: it starts facing its initial orientation.
    pub fn new(blocks: Vec<([i32; 3], u32)>, mode: Mode, initial: Dir) -> Mounted {
        Mounted {
            blocks,
            mode,
            initial,
            turn: Orientation::at(y_rot(initial)),
            placed: false,
        }
    }

    /// `createAtYaw`: placed by a player, facing `yaw`.
    pub fn placed_at(blocks: Vec<([i32; 3], u32)>, mode: Mode, initial: Dir, yaw: f32) -> Mounted {
        Mounted {
            turn: Orientation::at(yaw),
            placed: true,
            ..Mounted::new(blocks, mode, initial)
        }
    }

    /// The turn about up the structure is drawn at, degrees counterclockwise looking down
    /// (`applyLocalTransforms`: `rotateY(-yaw)` then `rotateY(initialYaw)`).
    pub fn angle(&self) -> f32 {
        y_rot(self.initial) - self.turn.yaw
    }
}

/// Where a cart's structure stands (`OrientedContraptionEntity`): its anchor's centre half a
/// block over the cart at `cart`, turned `Y(angle - base) Z(pitch) Y(base)`.
pub fn pose(cart: [f64; 3], initial: Dir, turn: &Orientation) -> crate::collider::Pose {
    posed_at(
        [cart[0], cart[1] + 0.5, cart[2]],
        f64::from(y_rot(initial)),
        f64::from(turn.yaw),
        f64::from(turn.pitch),
    )
}

/// The structure of a contraption whose anchor's centre is `centre`, its initial orientation turned
/// `base` degrees and its `yaw` and `pitch` as an `OrientedContraptionEntity` has them: drawn
/// `Y(angle - base) Z(pitch) Y(base)` about the centre (`applyLocalTransforms`), which is
/// `Y(angle - base - 90) X(pitch) Y(base + 90)`.
pub fn posed_at(centre: [f64; 3], base: f64, yaw: f64, pitch: f64) -> crate::collider::Pose {
    use crate::kinetics::Axis;
    let angle = base - yaw;
    let yaw = -(angle - base - 90.0);
    crate::collider::Pose {
        centre,
        turns: [(Axis::Y, base + 90.0), (Axis::X, pitch), (Axis::Y, -yaw)],
    }
}

/// `OrientedContraptionEntity.applyLocalTransforms`: the turns a client draws the structure with
/// `partial` of the way from its last tick to this one, outermost first, each an axis and degrees:
/// `rotateY(getViewYRot)`, `rotateZ(getViewXRot)`, `rotateY(initialYaw)`. `yaw` and `pitch` are
/// the last tick's and this tick's.
pub fn view_turns(
    yaw: [f32; 2],
    pitch: [f32; 2],
    initial_yaw: f32,
    partial: f32,
) -> [([f32; 3], f32); 3] {
    use crate::arm::angle_lerp;
    [
        ([0.0, 1.0, 0.0], -angle_lerp(partial, yaw[0], yaw[1])),
        ([0.0, 0.0, 1.0], angle_lerp(partial, pitch[0], pitch[1])),
        ([0.0, 1.0, 0.0], initial_yaw),
    ]
}

/// `AllDataComponents.MINECRAFT_CONTRAPTION_DATA`, kept in `minecraft:custom_data`.
pub const DATA_KEY: &str = "create:minecart_contraption_data";

/// `ContraptionPickupLimiting.LIMIT`: the most a picked-up contraption's whole item may take of
/// the client's NBT quota (`FriendlyByteBuf.readNbt`'s, less room for the rest of the packet).
pub const PICKUP_NBT_LIMIT: u64 = 2_097_152 - 20_000;

/// The messages a pickup is refused with, on the action bar in red.
pub const ILLEGAL_PICKUP: &str = "create.contraption.minecart_contraption_illegal_pickup";
pub const TOO_BIG: &str = "create.contraption.minecart_contraption_too_big";

/// Whether picking up a contraption of `blocks` blocks awards `cart_pickup`.
pub fn pickup_awards(blocks: usize) -> bool {
    blocks > 200
}

/// What clients last heard of a contraption's motion, and when (game ticks).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sent {
    pub at: [f64; 3],
    pub velocity: [f32; 3],
    pub angle: f32,
    pub rate: f32,
    pub pitch: f32,
    pub tick: i64,
}

/// How far a client's glide may be off before it is told again: a 32nd of a block, half a
/// degree.
pub const DRIFT: f64 = 1.0 / 32.0;
pub const TURN_DRIFT: f32 = 0.5;

impl Sent {
    /// Whether clients, gliding on from what they heard, are off the contraption's motion now
    /// (its pitch is drawn as heard, to half a degree).
    pub fn due(&self, at: [f64; 3], angle: f32, pitch: f32, tick: i64) -> bool {
        let t = (tick - self.tick) as f64 / 20.0;
        let off = (0..3)
            .map(|k| {
                let p = self.at[k] + f64::from(self.velocity[k]) * t;
                (p - at[k]).powi(2)
            })
            .sum::<f64>()
            .sqrt();
        let turned = self.angle + self.rate * t as f32;
        off > DRIFT
            || shortest_angle_diff(f64::from(turned), f64::from(angle)).abs() > TURN_DRIFT
            || (pitch - self.pitch).abs() > TURN_DRIFT
    }
}

/// Ticks a structure's mounted storage waits after sending (`MountedStorageManager.tick`).
pub const STORAGE_SYNC_COOLDOWN: u8 = 8;

/// `MountedStorageManager.syncCooldown` and what one entity showing a structure last sent: how
/// long until its changed storages are sent again. Each entity that shows the structure (a
/// train's stand-in in each level) has its own, as each has its own `MountedStorageManager`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageSync {
    cooldown: u8,
    /// The change this entity last sent, or was given whole with its blocks.
    seen: u64,
}

impl StorageSync {
    /// An entity just given its structure whole, when the storages last changed at `changed_at`
    /// (0 when they have not).
    pub fn given(changed_at: u64) -> StorageSync {
        StorageSync {
            cooldown: 0,
            seen: changed_at,
        }
    }

    /// `MountedStorageManager.tick`: while the cooldown runs it only counts down; once it is out,
    /// `changed_at` (when a synced storage last changed, 0 if never) decides whether there is
    /// something new to send now, which marks it sent and starts the cooldown again.
    pub fn tick(&mut self, changed_at: impl FnOnce() -> u64) -> bool {
        if self.cooldown > 0 {
            self.cooldown -= 1;
            return false;
        }
        let at = changed_at();
        if at <= self.seen {
            return false;
        }
        self.seen = at;
        self.cooldown = STORAGE_SYNC_COOLDOWN;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_heard_of_late_in_a_tick_does_not_jump() {
        let mut turn = ClientTurn::at(350.0, 4.0);
        let mut last = 350.0;
        for tick in 1..=20 {
            turn.tick(350.0 + 12.0 * tick as f32, 4.0);
            for partial in [0.0, 0.5, 1.0] {
                let [(_, yaw), (_, pitch), _] = view_turns(turn.yaw, turn.pitch, 0.0, partial);
                assert_eq!(pitch, 4.0);
                assert!((-yaw - last - 12.0 * 0.5 * f32::from(partial > 0.0)).abs() < 1.0e-3);
                last = -yaw;
            }
        }
    }

    #[test]
    fn yaw_counts_as_directions_do() {
        assert_eq!(yaw_from_vector([1.0, 0.0, 0.0]), 270.0);
        assert!((yaw_from_vector([0.0, 0.0, 1.0]) - 360.0).abs() < 1e-4);
        assert_eq!(yaw_from_vector([-1.0, 0.0, 0.0]), 450.0);
        assert_eq!(y_rot(Dir::East), 270.0);
        assert_eq!(shortest_angle_diff(350.0, 10.0), 20.0);
        assert_eq!(shortest_angle_diff(10.0, 350.0), -20.0);
        // A half turn goes the way the hint says.
        assert_eq!(shortest_angle_diff_hint(0.0, 180.0, 5.0), 180.0);
        assert_eq!(shortest_angle_diff_hint(0.0, 180.0, -5.0), -180.0);
        assert_eq!(Mode::Rotate.scrolled(5), Mode::RotationLocked);
        assert_eq!(Mode::read("ROTATE_PAUSED"), Mode::RotatePaused);
    }

    #[test]
    fn it_turns_toward_the_cart_s_motion_at_create_s_rate() {
        // Assembled facing west (90), the cart going east on an east-west rail: 12° a tick for a
        // small contraption, the half turn the way it moved.
        let mut o = Orientation::at(90.0);
        let blocks = vec![([0, 0, 0], 1), ([0, 1, 0], 2)];
        let size = x_size(&blocks);
        assert_eq!(size, 3.0);
        let rail = Some(RailShape::EastWest);
        assert!(orient(
            &mut o,
            Mode::Rotate,
            false,
            [0.4, 0.0, 0.0],
            [0.4, 0.0, 0.0],
            rail,
            size
        ));
        assert_eq!(o.target_yaw, 270.0);
        assert!(
            (o.yaw - 102.0).abs() < 1e-4 || (o.yaw - 78.0).abs() < 1e-4,
            "{o:?}"
        );
        let mut ticks = 1;
        while orient(
            &mut o,
            Mode::Rotate,
            false,
            [0.4, 0.0, 0.0],
            [0.4, 0.0, 0.0],
            rail,
            size,
        ) {
            ticks += 1;
        }
        assert_eq!(o.yaw, 270.0);
        assert_eq!(ticks + 1, 15, "180° at 12° a tick: the 15th ends it");
        // A wide contraption turns slower; a locked one not at all.
        assert_eq!(x_size(&[([5, 0, 0], 1)]), 13.0);
        let mut locked = Orientation::at(90.0);
        assert!(!orient(
            &mut locked,
            Mode::RotationLocked,
            false,
            [0.4, 0.0, 0.0],
            [0.4, 0.0, 0.0],
            rail,
            3.0
        ));
        assert_eq!(locked.yaw, 90.0);
        // A still cart keeps the way it faces.
        let mut still = Orientation::at(90.0);
        assert!(!orient(
            &mut still,
            Mode::Rotate,
            false,
            [0.0; 3],
            [0.0; 3],
            rail,
            3.0
        ));
        assert_eq!(still.yaw, 90.0);
        // Held still by its actors last tick, it keeps the way it faces whatever the cart does.
        let mut held = Orientation::at(90.0);
        assert!(!orient(
            &mut held,
            Mode::Rotate,
            true,
            [0.4, 0.0, 0.0],
            [0.4, 0.0, 0.0],
            rail,
            3.0
        ));
        assert_eq!((held.yaw, held.prev_yaw), (90.0, 90.0));
    }

    #[test]
    fn blocks_go_back_turned_to_the_nearest_quarter() {
        let blocks = vec![([0, 0, 0], 9), ([1, 1, 0], 5)];
        // Facing as assembled: where they were, the anchor left out.
        assert_eq!(placed_back(&blocks, 90.0, 90.0), (0, vec![([1, 1, 0], 5)]));
        // Assembled facing west, now east: a half turn.
        assert_eq!(
            placed_back(&blocks, 90.0, 270.0),
            (180, vec![([-1, 1, 0], 5)])
        );
        // 80° off rounds to a quarter: `-yaw + initial` = 90 (counterclockwise looking down).
        let (q, b) = placed_back(&blocks, 90.0, 10.0);
        assert_eq!(q, 90);
        assert_eq!(b, vec![([0, 1, -1], 5)]);
        assert_eq!(
            placed_cart([1, 2, 3], Some(RailShape::AscendingEast)),
            [1.5, 2.5625, 3.5]
        );
    }

    #[test]
    fn a_dispenser_puts_a_cart_on_the_rail_before_it_or_the_one_below() {
        use RailShape::{AscendingEast, EastWest};
        let at = |facing, shape, front| dispensed_cart([1, 2, 3], facing, shape, front);
        assert_eq!(at(Dir::East, EastWest, true), [2.625, 2.1, 3.5]);
        assert_eq!(at(Dir::North, AscendingEast, true), [1.5, 2.6, 2.375]);
        assert_eq!(at(Dir::East, EastWest, false), [2.625, 1.1, 3.5]);
        assert_eq!(at(Dir::East, AscendingEast, false), [2.625, 1.6, 3.5]);
        assert_eq!(at(Dir::Down, AscendingEast, false), [1.5, 1.0 - 0.9, 3.5]);
        assert_eq!(at(Dir::Up, EastWest, true), [1.5, 3.1, 3.5]);
    }

    #[test]
    fn the_view_turns_put_a_block_where_the_collider_pose_does() {
        // `Y(-yaw) Z(pitch) Y(initial)` is applied last turn first: a block one east of the anchor, on
        // a cart that faced south when assembled (initial 0) and now turns by 90, is one south.
        let turns = view_turns([90.0; 2], [0.0; 2], 0.0, 0.5);
        let seen = turns
            .iter()
            .rev()
            .fold([1.0_f64, 0.0, 0.0], |v, (axis, deg)| {
                let axis = if axis[1] == 1.0 {
                    crate::kinetics::Axis::Y
                } else {
                    crate::kinetics::Axis::Z
                };
                crate::actors::turn_vec(v, axis, f64::from(*deg))
            });
        let [x, y, z] = seen;
        assert!(x.abs() < 1e-9 && y.abs() < 1e-9 && (z - 1.0).abs() < 1e-9);
        let pose = posed_at([0.0; 3], 0.0, 90.0, 0.0);
        let [x, y, z] = pose.to_world([1.5, 0.5, 0.5]);
        assert!(x.abs() < 1e-9 && y.abs() < 1e-9 && (z - 1.0).abs() < 1e-9);
    }

    #[test]
    fn the_view_turns_go_halfway_between_ticks_by_the_shortest_way() {
        // 350 to 10 degrees is 20 degrees, not 340: halfway is 0.
        let turns = view_turns([350.0, 10.0], [4.0, 8.0], 180.0, 0.5);
        assert_eq!(turns[0].1, -360.0);
        assert_eq!(turns[1].1, 6.0);
        assert_eq!(turns[2].1, 180.0);
    }

    #[test]
    fn a_glide_drifts_after_its_velocity_and_turn_run_out_of_the_pose_heard() {
        let s = Sent {
            at: [0.0; 3],
            velocity: [8.0, 0.0, 0.0],
            angle: 0.0,
            rate: 0.0,
            pitch: 0.0,
            tick: 100,
        };
        // Two ticks on at 0.4 a tick: on the glide.
        assert!(!s.due([0.8, 0.0, 0.0], 0.0, 0.0, 102));
        // Slowed down: off by more than a 32nd.
        assert!(s.due([0.7, 0.0, 0.0], 0.0, 0.0, 102));
        assert!(s.due([0.8, 0.0, 0.0], 2.0, 0.0, 102));
        // Onto a slope: the pitch changed.
        assert!(s.due([0.8, 0.0, 0.0], 0.0, 45.0, 102));
        let m = Mounted::new(vec![], Mode::Rotate, Dir::West);
        assert_eq!(m.angle(), 0.0);
        let placed = Mounted::placed_at(vec![], Mode::Rotate, Dir::West, 270.0);
        assert_eq!(placed.angle(), -180.0);
    }

    #[test]
    fn changed_storages_are_sent_once_the_cooldown_is_out_and_not_before() {
        let mut sync = StorageSync::default();
        // Nothing changed: nothing is sent, and no cooldown starts.
        assert!(!sync.tick(|| 0));
        assert!(sync.tick(|| 1));
        // The same change is not sent again.
        assert!(!sync.tick(|| panic!("storages are not read during the cooldown")));
        // `syncCooldown = 8`: the next eight ticks only count down, and leave a change dirty.
        for _ in 1..8 {
            assert!(!sync.tick(|| panic!("storages are not read during the cooldown")));
        }
        assert!(!sync.tick(|| 1));
        assert!(sync.tick(|| 2));
    }

    #[test]
    fn each_entity_showing_a_structure_sends_a_change_once() {
        // A train's stand-ins in two levels share a storage: a change made while both are
        // idle reaches each of them, and one sending does not clear the other's.
        let (mut here, mut there) = (StorageSync::given(0), StorageSync::given(0));
        assert!(here.tick(|| 5));
        assert!(there.tick(|| 5));
        // An entity given the structure whole already has what changed before.
        let mut fresh = StorageSync::given(5);
        assert!(!fresh.tick(|| 5));
    }
}
