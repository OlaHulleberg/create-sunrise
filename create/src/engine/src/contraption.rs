//! Create's contraptions (`Contraption.searchMovedStructure`, `BlockMovementChecks`), for the
//! windmill bearing first (`BearingContraption`, `WindmillBearingBlockEntity`): the structure in
//! front of the bearing, as Create gathers it, and the speed its sails give.

use crate::kinetics::Dir;
use crate::pos::{checked_add, dist_sq, saturating_add as add, saturating_sub};
use std::collections::{HashSet, VecDeque};

/// A block as the search reads it: its id, whether it is in `create:windmill_sails` (and so a
/// `SailBlock` and its `facing`), whether it is slime or honey, and whether it can move at all.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub state: u32,
    pub sail_facing: Option<Dir>,
    pub sticky: Option<Sticky>,
    pub movable: bool,
    /// A linear chassis (`LinearChassisBlock`) and what it holds on to.
    pub chassis: Option<Chassis>,
    /// Its faces super glue holds to the block beside them (`SuperGlueEntity.isGlued`, a
    /// `Dir::bit` each).
    pub glued: u8,
    /// An extended sticker's facing (`StickerBlock.EXTENDED`): it takes the block it faces.
    pub sticker: Option<Dir>,
    /// The sides it hangs on to the block beside (`BlockMovementChecks.isBlockAttachedTowards`
    /// for all but sails: a torch down, a ladder or button the way it faces), a `Dir::bit` each.
    pub attached: u8,
    /// The faces that push nothing in front of them (`BlockMovementChecks.isNotSupportive`: a
    /// drill's head, a sail's flat sides, anything brittle), a `Dir::bit` each.
    pub unsupportive: u8,
    /// A belt segment (`BeltBlock`): the whole belt moves with it (`moveBelt`).
    pub belt: Option<crate::belt::Segment>,
}

/// `Contraption.moveBlock`'s extended sticker: the block it faces joins the frontier (an
/// unmovable one there then refuses the structure).
pub(crate) fn sticker_target(pos: [i32; 3], f: &Found) -> Option<[i32; 3]> {
    f.sticker.map(|d| add(pos, d.offset()))
}

/// `Contraption.moveBelt`: a belt segment takes the segments before and after it.
pub(crate) fn belt_neighbours(pos: [i32; 3], f: &Found) -> impl Iterator<Item = [i32; 3]> + '_ {
    [true, false]
        .into_iter()
        .filter_map(move |forward| f.belt.as_ref()?.next(pos, forward))
}

/// `faceHasGlue`: glue on this face of the block takes its neighbour.
pub(crate) fn glued_toward(f: &Found, d: Dir) -> bool {
    f.glued & d.bit() != 0
}

/// A linear chassis as the search reads it: its kind (`sameKind`: linear or secondary), axis,
/// glued ends (`sticky_top` toward the positive end, `sticky_bottom`) and range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chassis {
    pub secondary: bool,
    pub axis: crate::kinetics::Axis,
    pub sticky_top: bool,
    pub sticky_bottom: bool,
    pub range: i32,
    /// A radial chassis (`RadialChassisBlock`): its glued sides (a `Dir::bit` each, across its
    /// axis) instead of glued ends.
    pub radial: Option<u8>,
}

/// `RadialChassisBlock.getGlueableSide`: the `sticky_*` property a face of a radial chassis on
/// `axis` glues (none along its axis).
pub fn radial_side(axis: crate::kinetics::Axis, face: Dir) -> Option<&'static str> {
    use crate::kinetics::Axis;
    Some(match (axis, face) {
        (Axis::X, Dir::North) => "sticky_west",
        (Axis::X, Dir::South) => "sticky_east",
        (Axis::X, Dir::Up) => "sticky_north",
        (Axis::X, Dir::Down) => "sticky_south",
        (Axis::Y, Dir::North) => "sticky_north",
        (Axis::Y, Dir::South) => "sticky_south",
        (Axis::Y, Dir::East) => "sticky_east",
        (Axis::Y, Dir::West) => "sticky_west",
        (Axis::Z, Dir::Up) => "sticky_north",
        (Axis::Z, Dir::Down) => "sticky_south",
        (Axis::Z, Dir::East) => "sticky_east",
        (Axis::Z, Dir::West) => "sticky_west",
        _ => return None,
    })
}

/// `ChassisBlockEntity.getIncludedBlockPositionsRadial`: from each glued side, the blocks in the
/// chassis' plane reached through blocks that need moving, closer than its range and a half.
/// The squared distance ([`dist_sq`]) is compared as `4·d² < (2·range + 1)²`, which is
/// `d² < (range + ½)²` exactly (`closer_than` has whole-block ranges only).
fn radial_reach(
    pos: [i32; 3],
    c: Chassis,
    sides: u8,
    at: &impl Fn([i32; 3]) -> Option<Found>,
) -> Vec<[i32; 3]> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let limit = (2 * i128::from(c.range) + 1).pow(2);
    for facing in Dir::ALL {
        if facing.axis() == c.axis || sides & facing.bit() == 0 {
            continue;
        }
        let mut frontier = VecDeque::from([add(pos, facing.offset())]);
        let mut visited = HashSet::new();
        while let Some(p) = frontier.pop_front() {
            if visited.contains(&p) {
                continue;
            }
            if dist_sq(p, pos) * 4 >= limit {
                continue;
            }
            // `isMovementNecessary`, and nothing brittle.
            let Some(f) = at(p).filter(|f| f.unsupportive != 0x3F) else {
                continue;
            };
            visited.insert(p);
            if p != pos && seen.insert(p) {
                out.push(p);
            }
            for offset in Dir::ALL {
                // Back through the chassis only the way of this glued side.
                if offset.axis() == c.axis
                    || (p == pos && offset != facing)
                    || not_supportive(&f, offset)
                {
                    continue;
                }
                frontier.push_back(add(p, offset.offset()));
            }
        }
    }
    out
}

/// `positions` without repeats, in first-seen order.
fn unique(mut positions: Vec<[i32; 3]>) -> Vec<[i32; 3]> {
    let mut seen = HashSet::new();
    positions.retain(|p| seen.insert(*p));
    positions
}

/// `ChassisBlockEntity`'s range when not set (`maxChassisRange / 2`).
pub const CHASSIS_RANGE: i32 = 8;

/// `Contraption.moveChassis` for the chassis at `pos`: the chassis beside it of its kind on its
/// axis (`addAttachedChasses`), then `getIncludedBlockPositionsLinear`: from each end, along its
/// axis, up to its range of blocks that need moving, while that end is glued or is the way the
/// structure moves.
pub fn chassis_reach(
    pos: [i32; 3],
    c: Chassis,
    forced: Option<Dir>,
    at: &impl Fn([i32; 3]) -> Option<Found>,
) -> Vec<[i32; 3]> {
    // `addAttachedChasses` for a radial chassis: the radial chassis on its axis either side.
    if let Some(sides) = c.radial {
        let mut out = radial_reach(pos, c, sides, at);
        for positive in [true, false] {
            let d = Dir::ALL
                .into_iter()
                .find(|d| d.axis() == c.axis && d.positive() == positive)
                .unwrap_or(Dir::Up);
            let Some(next) = checked_add(pos, d.offset()) else {
                continue;
            };
            // Off the plane of the reach, so never one of its blocks already.
            if let Some(Found {
                chassis: Some(o), ..
            }) = at(next)
                && o.radial.is_some()
                && o.axis == c.axis
            {
                out.push(next);
            }
        }
        return out;
    }
    let mut out = Vec::new();
    for d in Dir::ALL {
        let Some(next) = checked_add(pos, d.offset()) else {
            continue;
        };
        if let Some(Found {
            chassis: Some(o), ..
        }) = at(next)
            && o.radial.is_none()
            && o.secondary == c.secondary
            && o.axis == c.axis
        {
            out.push(next);
        }
    }
    for positive in [true, false] {
        let facing = Dir::ALL
            .into_iter()
            .find(|d| d.axis() == c.axis && d.positive() == positive)
            .unwrap_or(Dir::Up);
        let sticky = if positive {
            c.sticky_top
        } else {
            c.sticky_bottom
        };
        if forced != Some(facing) && !sticky {
            continue;
        }
        let o = facing.offset();
        for i in 1..=c.range {
            let Some(current) = checked_add(pos, o.map(|x| x * i)) else {
                break;
            };
            // Up to air, a brittle block, or a face that pushes nothing on.
            let Some(f) = at(current).filter(|f| f.unsupportive != 0x3F) else {
                break;
            };
            out.push(current);
            if not_supportive(&f, facing) {
                break;
            }
        }
    }
    unique(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sticky {
    Slime,
    Honey,
}

/// Why a structure could not be gathered (`AssemblyException`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    Unmovable([i32; 3]),
    TooLarge,
    NotEnoughSails(u32),
    Empty,
}

/// A gathered structure: each block's offset from the bearing and state, and its sail count.
pub type Gathered = (Vec<([i32; 3], u32)>, u32);

/// `kinetics.maxBlocksMoved`.
pub const MAX_BLOCKS: usize = 2048;
/// `kinetics.minimumWindmillSails` and `windmillSailsPerRPM`.
pub const MIN_SAILS: u32 = 8;
pub const SAILS_PER_RPM: u32 = 8;

/// `BlockMovementChecks.isBlockAttachedTowards`: a sail holds on to the blocks beside it in its
/// own plane; other blocks to the sides they hang on (`Found::attached`).
pub(crate) fn attached_towards(f: &Found, toward: Dir) -> bool {
    f.attached & toward.bit() != 0 || f.sail_facing.is_some_and(|d| toward.axis() != d.axis())
}

/// `BlockMovementChecks.isNotSupportive`: the face `facing` of the block pushes nothing.
pub(crate) fn not_supportive(f: &Found, facing: Dir) -> bool {
    f.unsupportive & facing.bit() != 0 || f.sail_facing.is_some_and(|d| facing.axis() == d.axis())
}

/// `canStickTo` both ways, as vanilla pistons treat sticky blocks: slime and honey blocks stick
/// to any block but each other.
pub(crate) fn sticks(a: &Found, b: &Found) -> bool {
    let either = a.sticky.is_some() || b.sticky.is_some();
    let clash = matches!(
        (a.sticky, b.sticky),
        (Some(Sticky::Slime), Some(Sticky::Honey)) | (Some(Sticky::Honey), Some(Sticky::Slime))
    );
    either && !clash
}

/// `BearingContraption.assemble` for a windmill bearing at `bearing` facing `facing`: the blocks
/// (offset from the bearing, state) and how many of them are sails. `at` reads the world: None
/// for a block that needn't move (air, a fluid).
pub fn gather_windmill(
    bearing: [i32; 3],
    facing: Dir,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Gathered, Refused> {
    gather_bearing(bearing, facing, MIN_SAILS, at)
}

/// `BearingContraption.assemble` for any bearing: a windmill needs `min_sails` (a mechanical
/// bearing none).
pub fn gather_bearing(
    bearing: [i32; 3],
    facing: Dir,
    min_sails: u32,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Gathered, Refused> {
    let start = add(bearing, facing.offset());
    let (blocks, sails) = gather_from(start, bearing, |p| p == bearing, at)?;
    if sails < min_sails {
        return Err(Refused::NotEnoughSails(sails));
    }
    if blocks.is_empty() {
        return Err(Refused::Empty);
    }
    Ok((blocks, sails))
}

/// `Contraption.searchMovedStructure` from `start` with no forced direction: the block there
/// and what holds on to it (slime, honey, sails in their plane, chassis), never a block `skip`
/// names (`isAnchoringBlockAt`, a clock's other hand). Offsets from `origin`, and the sails.
pub fn gather_from(
    start: [i32; 3],
    origin: [i32; 3],
    skip: impl Fn([i32; 3]) -> bool,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Gathered, Refused> {
    search([start], origin, None, false, skip, at)
}

/// `GantryContraption.assemble` (`searchMovedStructure` from the carriage, `moveGantryPinion`):
/// the carriage, the block in front of it and what holds on to them, never the shaft it rides
/// on (`isAnchoringBlockAt`); a chassis reaches along the way it moves. Offsets from the carriage.
pub fn gather_gantry(
    carriage: [i32; 3],
    facing: Dir,
    moving: Dir,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Vec<([i32; 3], u32)>, Refused> {
    let shaft = add(carriage, facing.opposite().offset());
    let starts = [carriage, add(carriage, facing.offset())];
    search(starts, carriage, Some(moving), false, |p| p == shaft, at).map(|(blocks, _)| blocks)
}

/// The breadth-first search both gathers share: from `starts`, each block `at` finds joins the
/// structure with the chassis (reaching along `forced`), sticker, belt segments and neighbours
/// that hold on to it, never a block `skip` names. Offsets from `origin`, and the sails.
/// With `pushes`, the block ahead in `forced` joins too unless the face pushes nothing
/// (`Contraption.moveBlock`'s `forcedDirection`), and an unmovable one there refuses the move
/// (a piston's push); otherwise `forced` only sets how a chassis reaches.
pub(crate) fn search(
    starts: impl IntoIterator<Item = [i32; 3]>,
    origin: [i32; 3],
    forced: Option<Dir>,
    pushes: bool,
    skip: impl Fn([i32; 3]) -> bool,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Gathered, Refused> {
    let mut frontier: VecDeque<[i32; 3]> = starts.into_iter().collect();
    let mut visited: HashSet<[i32; 3]> = HashSet::new();
    let mut blocks = Vec::new();
    let mut sails = 0;
    while let Some(pos) = frontier.pop_front() {
        if skip(pos) || !visited.insert(pos) {
            continue;
        }
        let Some(found) = at(pos) else {
            continue;
        };
        if !found.movable {
            return Err(Refused::Unmovable(pos));
        }
        let chassis = found
            .chassis
            .into_iter()
            .flat_map(|c| chassis_reach(pos, c, forced, &at));
        let sticker = sticker_target(pos, &found);
        for p in chassis.chain(sticker).chain(belt_neighbours(pos, &found)) {
            if !visited.contains(&p) && !skip(p) {
                frontier.push_back(p);
            }
        }
        for d in Dir::ALL {
            let next = add(pos, d.offset());
            if visited.contains(&next) || skip(next) {
                continue;
            }
            let Some(other) = at(next) else {
                continue;
            };
            let pushed = pushes && Some(d) == forced;
            if !other.movable {
                if pushed {
                    return Err(Refused::Unmovable(next));
                }
                continue;
            }
            if sticks(&found, &other)
                || attached_towards(&other, d.opposite())
                || glued_toward(&found, d)
                || (pushed && !not_supportive(&found, d))
            {
                frontier.push_back(next);
            }
        }
        if found.sail_facing.is_some() {
            sails += 1;
        }
        blocks.push((saturating_sub(pos, origin), found.state));
        if blocks.len() > MAX_BLOCKS {
            return Err(Refused::TooLarge);
        }
    }
    Ok((blocks, sails))
}

/// `WindmillBearingBlockEntity.getGeneratedSpeed`: a sail per 8 gives an rpm, 1 to 16,
/// clockwise positive.
pub fn windmill_speed(sails: u32, clockwise: bool) -> f32 {
    let rpm = (sails / SAILS_PER_RPM).clamp(1, 16) as f32;
    if clockwise { rpm } else { -rpm }
}

/// A mechanical bearing's turning (`MechanicalBearingBlockEntity.angle`): the angle at game time
/// `since` and the speed since then; the angle at any later tick follows without ticking.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Turn {
    pub angle: f32,
    pub since: i64,
    pub rpm: f32,
    /// `sequencedAngleLimit`: the degrees it may still turn from `since` (a sequenced
    /// gearshift's or valve handle's turn), none for no limit.
    pub limit: Option<f32>,
}

impl Turn {
    /// `angle += convertToAngular(speed)` (`speed × 0.3`° a tick) each tick, `% 360`.
    /// Each tick's turn is held to the limit left, which it uses up.
    pub fn angle_at(&self, now: i64) -> f32 {
        (self.angle + self.turned(now)) % 360.0
    }

    /// The degrees turned from `since` to `now`. A limit that is NaN or below zero leaves no
    /// turn (`clamp` panics on both).
    fn turned(&self, now: i64) -> f32 {
        let d = self.rpm * 0.3 * now.saturating_sub(self.since) as f32;
        match self.limit {
            Some(l) => {
                let l = l.max(0.0);
                d.clamp(-l, l)
            }
            None => d,
        }
    }

    /// The speed changed at `now`; what is left of the limit goes on.
    pub fn rebase(&mut self, now: i64, rpm: f32) {
        let turned = self.turned(now);
        self.angle = (self.angle + turned) % 360.0;
        self.limit = self.limit.map(|l| (l - turned.abs()).max(0.0));
        self.since = now;
        self.rpm = rpm;
    }
}

/// `StructureTransform`'s angle: the nearest quarter turn (`Math.round(angle / 90) × 90`, in
/// -90..270); none (0) for an angle that is not finite. The angle is held under a turn first
/// (`%` keeps its sign), so the rounding and `× 90` stay in `i32` for any `f32`.
pub fn quarter(angle: f32) -> i32 {
    if !angle.is_finite() {
        return 0;
    }
    let mut a = ((angle % 360.0 / 90.0 + 0.5).floor() as i32 * 90) % 360;
    if a < -90 {
        a += 360;
    }
    a
}

/// `StructureTransform.rotation.ordinal()`: how many `getClockWise(axis)` turns a facing takes.
pub fn clockwise_turns(quarter: i32) -> u8 {
    match quarter {
        -90 | 270 => 1,
        180 => 2,
        90 => 3,
        _ => 0,
    }
}

/// `VecHelper.rotate` by a quarter-turn angle about `axis`, exact for whole blocks.
pub fn rotate(v: [i32; 3], quarter: i32, axis: crate::kinetics::Axis) -> [i32; 3] {
    use crate::kinetics::Axis;
    let (s, c) = match quarter.rem_euclid(360) {
        90 => (1, 0),
        180 => (0, -1),
        270 => (-1, 0),
        _ => (0, 1),
    };
    // `c` and `s` are 0 or ±1: the products only overflow at `i32::MIN`, held at the ends.
    let mul = i32::saturating_mul;
    let [x, y, z] = v;
    match axis {
        Axis::X => [
            x,
            mul(y, c).saturating_sub(mul(z, s)),
            mul(z, c).saturating_add(mul(y, s)),
        ],
        Axis::Y => [
            mul(x, c).saturating_add(mul(z, s)),
            y,
            mul(z, c).saturating_sub(mul(x, s)),
        ],
        Axis::Z => [
            mul(x, c).saturating_sub(mul(y, s)),
            mul(y, c).saturating_add(mul(x, s)),
            z,
        ],
    }
}

/// `StructureTransform` as a moved block sees it: the quarter turns taking its offsets and
/// directions from where it was to where it went back (none for a structure that only slid).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transform {
    /// Column `i` is where unit vector `i` goes.
    m: [[i32; 3]; 3],
}

impl Transform {
    pub const NONE: Transform = Transform {
        m: [[1, 0, 0], [0, 1, 0], [0, 0, 1]],
    };

    /// The turn of `place` (offset in the structure to where it went back), from where it puts
    /// the three unit offsets; none when that is no quarter-turn rotation. A difference that
    /// leaves `i32` is held at its end, which no unit offset is.
    pub fn from_place(place: impl Fn([i32; 3]) -> [i32; 3]) -> Transform {
        let o = place([0; 3]);
        let col = |e: [i32; 3]| saturating_sub(place(e), o);
        let cols = [col([1, 0, 0]), col([0, 1, 0]), col([0, 0, 1])];
        let m = [0, 1, 2].map(|r| [0, 1, 2].map(|c| cols[c][r]));
        let unit = |v: [i32; 3]| v.iter().map(|x| i64::from(*x).abs()).sum::<i64>() == 1;
        let rows_unit = m.iter().all(|r| unit(*r));
        if !(cols.iter().all(|c| unit(*c)) && rows_unit) {
            return Transform::NONE;
        }
        // Every entry is 0 or ±1 now, so the determinant stays in `i32`.
        let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
        if det == 1 {
            Transform { m }
        } else {
            Transform::NONE
        }
    }

    /// Offset `v` turned, a component that leaves `i32` held at its end ([`Self::checked_vec`]
    /// refuses instead).
    pub fn vec(&self, v: [i32; 3]) -> [i32; 3] {
        let row = |r: &[i32; 3]| {
            r[0].saturating_mul(v[0])
                .saturating_add(r[1].saturating_mul(v[1]))
                .saturating_add(r[2].saturating_mul(v[2]))
        };
        [row(&self.m[0]), row(&self.m[1]), row(&self.m[2])]
    }

    /// Offset `v` turned, or none when a component overflows `i32`.
    pub fn checked_vec(&self, v: [i32; 3]) -> Option<[i32; 3]> {
        let row = |r: &[i32; 3]| {
            r[0].checked_mul(v[0])?
                .checked_add(r[1].checked_mul(v[1])?)?
                .checked_add(r[2].checked_mul(v[2])?)
        };
        Some([row(&self.m[0])?, row(&self.m[1])?, row(&self.m[2])?])
    }

    /// Direction `d` turned.
    pub fn dir(&self, d: crate::kinetics::Dir) -> crate::kinetics::Dir {
        let v = self.vec(d.offset());
        crate::kinetics::Dir::ALL
            .into_iter()
            .find(|x| x.offset() == v)
            .unwrap_or(d)
    }

    /// Whether it turns anything.
    pub fn turns(&self) -> bool {
        *self != Transform::NONE
    }

    /// The axis it turns about and by how much ([`rotate`]'s quarter, in degrees); none when it
    /// turns nothing (or is no single quarter turn about an axis).
    pub fn quarter_axis(&self) -> Option<(i32, crate::kinetics::Axis)> {
        use crate::kinetics::Axis;
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            for quarter in [90, 180, 270] {
                let same = [[1, 0, 0], [0, 1, 0], [0, 0, 1]]
                    .into_iter()
                    .all(|e| self.vec(e) == rotate(e, quarter, axis));
                if same {
                    return Some((quarter, axis));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transform_is_the_turn_its_placement_makes() {
        use crate::kinetics::{Axis, Dir};
        let slid = Transform::from_place(|o| [o[0] + 3, o[1] - 2, o[2] + 7]);
        assert_eq!(slid, Transform::NONE);
        assert!(!slid.turns());
        let turned = Transform::from_place(|o| {
            let r = rotate(o, 90, Axis::Y);
            [r[0] + 10, r[1], r[2] - 4]
        });
        assert!(turned.turns());
        for d in Dir::ALL {
            let v = rotate(d.offset(), 90, Axis::Y);
            assert_eq!(turned.dir(d).offset(), v, "{d:?}");
        }
        assert_eq!(turned.dir(Dir::Up), Dir::Up);
        assert_eq!(turned.quarter_axis(), Some((90, Axis::Y)));
        assert_eq!(slid.quarter_axis(), None);
        // Not a rotation (a mirror): none.
        assert_eq!(
            Transform::from_place(|o| [-o[0], o[1], o[2]]),
            Transform::NONE
        );
    }

    #[test]
    fn checked_vec_matches_vec_and_refuses_overflow() {
        use crate::kinetics::Axis;
        let v = [3, -5, 7];
        for quarter in [90, 180, 270] {
            for axis in [Axis::X, Axis::Y, Axis::Z] {
                let t = Transform::from_place(|o| rotate(o, quarter, axis));
                assert_eq!(t.checked_vec(v), Some(t.vec(v)), "{quarter} {axis:?}");
            }
        }
        // Each turn negates one component: `i32::MIN` has no negation.
        let about_y = |quarter| Transform::from_place(move |o| rotate(o, quarter, Axis::Y));
        assert_eq!(about_y(90).checked_vec([i32::MIN, 0, 0]), None);
        assert_eq!(about_y(270).checked_vec([0, 0, i32::MIN]), None);
        assert_eq!(about_y(180).checked_vec([i32::MIN, 0, 0]), None);
        assert_eq!(about_y(180).checked_vec([0, 0, i32::MIN]), None);
        // A turn that negates nothing of it keeps it.
        assert_eq!(
            about_y(90).checked_vec([0, 0, i32::MIN]),
            Some([i32::MIN, 0, 0])
        );
        let corner = [i32::MIN, i32::MAX, i32::MIN];
        assert_eq!(Transform::NONE.checked_vec(corner), Some(corner));
    }

    #[test]
    fn a_sequenced_turn_stops_at_its_limit() {
        // 32 rpm (9.6° a tick) held to 45°: stops after 4.7 ticks, at 45.
        let mut t = Turn {
            angle: 10.0,
            since: 0,
            rpm: -32.0,
            limit: Some(45.0),
        };
        assert!((t.angle_at(2) - (10.0 - 19.2)).abs() < 1e-3);
        assert!((t.angle_at(7) + 35.0).abs() < 1e-3);
        // A stall part way keeps what is left.
        t.rebase(2, 0.0);
        assert!((t.limit.unwrap() - 25.8).abs() < 1e-3);
        t.rebase(5, -32.0);
        assert!((t.angle_at(9) + 35.0).abs() < 1e-3);
    }

    #[test]
    fn a_stopped_bearing_snaps_to_the_nearest_quarter_turn() {
        use crate::kinetics::Axis;
        let mut t = Turn {
            angle: 0.0,
            since: 0,
            rpm: 16.0,
            limit: None,
        };
        // 16 rpm: 4.8° a tick; after 20 ticks 96°.
        assert!((t.angle_at(20) - 96.0).abs() < 1e-3);
        t.rebase(20, -16.0);
        assert!((t.angle_at(30) - 48.0).abs() < 1e-3);
        assert_eq!(
            (
                quarter(96.0),
                quarter(44.0),
                quarter(-100.0),
                quarter(200.0)
            ),
            (90, 0, -90, 180)
        );
        assert_eq!(
            (
                clockwise_turns(90),
                clockwise_turns(-90),
                clockwise_turns(180)
            ),
            (3, 1, 2)
        );
        // East of an up-facing bearing's anchor, a quarter turn about y goes north
        // (counterclockwise from above).
        assert_eq!(rotate([1, 0, 0], 90, Axis::Y), [0, 0, -1]);
        assert_eq!(rotate([0, 1, 0], 90, Axis::X), [0, 0, 1]);
        assert_eq!(rotate([2, 1, 0], 180, Axis::Z), [-2, -1, 0]);
    }

    #[test]
    fn a_chassis_carries_its_glued_end_and_its_linked_chassis() {
        use crate::kinetics::Axis;
        // A vertical chassis at the origin glued on top, a second one above it, stone above
        // both up to y 4, air at 5; another stone below (its bottom isn't glued).
        let chassis = Chassis {
            secondary: false,
            axis: Axis::Y,
            sticky_top: true,
            sticky_bottom: false,
            range: CHASSIS_RANGE,
            radial: None,
        };
        let at = |p: [i32; 3]| -> Option<Found> {
            if p[0] != 0 || p[2] != 0 || !(-1..=4).contains(&p[1]) {
                return None;
            }
            Some(Found {
                state: 1,
                sail_facing: None,
                sticky: None,
                movable: true,
                chassis: (p[1] == 0 || p[1] == 1).then_some(chassis),
                ..Default::default()
            })
        };
        let reach = chassis_reach([0, 0, 0], chassis, None, &at);
        // The chassis beside it is also the first block along its end: listed once.
        assert_eq!(reach, vec![[0, 1, 0], [0, 2, 0], [0, 3, 0], [0, 4, 0]]);
        // Moved down, its bottom end goes too.
        assert!(chassis_reach([0, 0, 0], chassis, Some(Dir::Down), &at).contains(&[0, -1, 0]));
        let range = Chassis {
            range: 2,
            ..chassis
        };
        assert!(!chassis_reach([0, 0, 0], range, None, &at).contains(&[0, 3, 0]));
    }

    #[test]
    fn a_radial_chassis_carries_its_glued_sides_within_its_radius() {
        use crate::kinetics::Axis;
        // A radial chassis on y glued on its east side; a 5x5 floor of stone around it at its
        // height and one stone above it; range 2.
        let chassis = Chassis {
            secondary: false,
            axis: Axis::Y,
            sticky_top: false,
            sticky_bottom: false,
            range: 2,
            radial: Some(Dir::East.bit()),
        };
        let at = |p: [i32; 3]| {
            let floor = p[1] == 0 && p[0].abs() <= 3 && p[2].abs() <= 3;
            (floor || p == [0, 1, 0]).then(|| Found {
                state: 1,
                movable: true,
                chassis: (p == [0, 0, 0]).then_some(chassis),
                ..Found::default()
            })
        };
        let reach = chassis_reach([0, 0, 0], chassis, None, &at);
        assert!(reach.contains(&[1, 0, 0]) && reach.contains(&[2, 0, 0]));
        // Through the plane round the chassis, within 2.5 of it.
        assert!(reach.contains(&[-2, 0, 0]) && reach.contains(&[1, 0, 2]));
        assert!(!reach.contains(&[2, 0, 2]), "2.83 away");
        assert!(!reach.contains(&[3, 0, 0]));
        assert!(!reach.contains(&[0, 1, 0]), "not along its axis");
        assert!(!reach.contains(&[0, 0, 0]));
        assert_eq!(radial_side(Axis::X, Dir::Up), Some("sticky_north"));
        assert_eq!(radial_side(Axis::Z, Dir::North), None);
    }

    fn sail() -> Found {
        Found {
            state: 7,
            sail_facing: Some(Dir::North),
            sticky: None,
            movable: true,
            chassis: None,
            ..Default::default()
        }
    }

    #[test]
    fn sails_in_front_of_the_bearing_gather_in_their_plane() {
        // A bearing at the origin facing north; a cross of sails at z = -1 in the xy plane
        // (facing north), and a stone behind the plane that nothing holds.
        let at = |p: [i32; 3]| match p {
            [x, y, -1]
                if (x == 0 && (-4..=4).contains(&y)) || (y == 0 && (-4..=4).contains(&x)) =>
            {
                Some(sail())
            }
            [0, 0, -2] => Some(Found {
                state: 1,
                sail_facing: None,
                sticky: None,
                movable: true,
                chassis: None,
                ..Default::default()
            }),
            _ => None,
        };
        let (blocks, sails) = gather_windmill([0, 0, 0], Dir::North, at).unwrap();
        assert_eq!(sails, 17);
        assert_eq!(blocks.len(), 17, "the stone behind is not attached");
        assert!(blocks.iter().all(|(o, _)| o[2] == -1));
        assert_eq!(windmill_speed(sails, true), 2.0);
        assert_eq!(windmill_speed(200, false), -16.0);
        assert_eq!(windmill_speed(3, true), 1.0);
    }

    #[test]
    fn too_few_sails_or_an_unmovable_block_refuse() {
        let few = |p: [i32; 3]| (p[2] == -1 && p[0] == 0 && (0..3).contains(&p[1])).then(sail);
        assert_eq!(
            gather_windmill([0, 0, 0], Dir::North, few),
            Err(Refused::NotEnoughSails(3))
        );
        let stuck = |p: [i32; 3]| {
            (p == [0, 0, -1]).then(|| Found {
                movable: false,
                chassis: None,
                ..sail()
            })
        };
        assert_eq!(
            gather_windmill([0, 0, 0], Dir::North, stuck),
            Err(Refused::Unmovable([0, 0, -1]))
        );
    }

    #[test]
    fn a_radial_chassis_takes_only_what_its_glued_side_reaches() {
        // A radial chassis on y at the origin glued north, stone north and south of it.
        let chassis = Chassis {
            secondary: false,
            axis: crate::kinetics::Axis::Y,
            sticky_top: false,
            sticky_bottom: false,
            range: 2,
            radial: Some(Dir::North.bit()),
        };
        let at = |p: [i32; 3]| match p {
            [0, 0, 0] => Some(Found {
                movable: true,
                chassis: Some(chassis),
                ..Default::default()
            }),
            [0, 0, -1] | [0, 0, 1] => Some(Found {
                movable: true,
                ..Default::default()
            }),
            _ => None,
        };
        assert_eq!(
            chassis_reach([0, 0, 0], chassis, None, &at),
            vec![[0, 0, -1]]
        );
    }

    const MAX: i32 = i32::MAX;
    const MIN: i32 = i32::MIN;

    #[test]
    fn a_turn_with_an_unusable_limit_or_extreme_times_never_panics() {
        let turn = |limit| Turn {
            angle: 0.0,
            since: 0,
            rpm: 16.0,
            limit,
        };
        for limit in [f32::NAN, -5.0, f32::NEG_INFINITY, 0.0] {
            assert_eq!(turn(Some(limit)).angle_at(10).abs(), 0.0, "{limit}");
            let mut t = turn(Some(limit));
            t.rebase(10, 8.0);
            assert_eq!((t.angle.abs(), t.limit), (0.0, Some(0.0)), "{limit}");
        }
        // No upper bound to hold it to.
        assert!((turn(Some(f32::INFINITY)).angle_at(2) - 9.6).abs() < 1e-3);
        for (since, now) in [(i64::MIN, i64::MAX), (i64::MAX, i64::MIN), (i64::MIN, 0)] {
            for limit in [None, Some(45.0), Some(f32::NAN)] {
                let t = Turn {
                    since,
                    ..turn(limit)
                };
                assert!(!t.angle_at(now).is_nan(), "{since} {now} {limit:?}");
            }
        }
        let mut t = Turn {
            since: i64::MIN,
            ..turn(Some(30.0))
        };
        t.rebase(i64::MAX, 4.0);
        assert_eq!((t.angle, t.limit, t.since), (30.0, Some(0.0), i64::MAX));
    }

    #[test]
    fn a_quarter_of_an_angle_that_is_not_finite_or_is_huge_stays_in_range() {
        for angle in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
            assert_eq!(quarter(angle), 0, "{angle}");
        }
        for angle in [
            f32::MAX,
            f32::MIN,
            1e10,
            -1e10,
            3.5e9,
            1e20,
            359.99,
            -359.99,
        ] {
            let q = quarter(angle);
            assert!((-90..=270).contains(&q) && q % 90 == 0, "{angle}: {q}");
        }
        // Whole turns away change nothing.
        assert_eq!((quarter(720.0 + 96.0), quarter(-720.0 - 100.0)), (90, -90));
    }

    #[test]
    fn rotating_and_transforming_at_the_edges_of_i32_holds_at_the_ends() {
        use crate::kinetics::Axis;
        assert_eq!(rotate([MIN, MIN, MIN], 90, Axis::Y), [MIN, MIN, MAX]);
        assert_eq!(rotate([0, MIN, MAX], 180, Axis::X), [0, MAX, -MAX]);
        assert_eq!(rotate([MIN, MAX, 5], 270, Axis::Z), [MAX, MAX, 5]);
        assert_eq!(rotate([MIN, MIN, MIN], 0, Axis::Z), [MIN, MIN, MIN]);
        // A difference that overflows is no unit offset: no turn, and no panic.
        let wide = Transform::from_place(|o| if o == [0; 3] { [MIN; 3] } else { [MAX; 3] });
        assert_eq!(wide, Transform::NONE);
        let unmoved = Transform::from_place(|_| [MAX, MIN, MAX]);
        assert_eq!(unmoved, Transform::NONE);
        // A turn placed at the edge is still that turn.
        let turned = Transform::from_place(|o| {
            crate::pos::saturating_add(rotate(o, 90, Axis::Y), [MIN, 0, 0])
        });
        assert_eq!(turned, Transform::from_place(|o| rotate(o, 90, Axis::Y)));
        assert_eq!(turned.quarter_axis(), Some((90, Axis::Y)));
        // `vec` agrees with `rotate` there, and holds at the ends rather than wrapping.
        assert_eq!(turned.vec([MIN, MIN, MIN]), [MIN, MIN, MAX]);
        let flip = Transform::from_place(|o| rotate(o, 180, Axis::Z));
        assert_eq!(flip.vec([MIN, MAX, MIN]), [MAX, -MAX, MIN]);
        assert_eq!(Transform::NONE.vec([MIN, MAX, MIN]), [MIN, MAX, MIN]);
    }

    #[test]
    fn chassis_reach_lists_each_block_once() {
        use crate::kinetics::Axis;
        // A radial chassis glued east and west: both sides reach the same floor.
        let radial = Chassis {
            secondary: false,
            axis: Axis::Y,
            sticky_top: false,
            sticky_bottom: false,
            range: 2,
            radial: Some(Dir::East.bit() | Dir::West.bit()),
        };
        let at = |p: [i32; 3]| {
            let floor = p[1] == 0 && p[0].abs() <= 3 && p[2].abs() <= 3;
            floor.then(|| Found {
                movable: true,
                chassis: (p == [0, 0, 0]).then_some(radial),
                ..Found::default()
            })
        };
        let reach = chassis_reach([0, 0, 0], radial, None, &at);
        let set: HashSet<_> = reach.iter().collect();
        assert_eq!(set.len(), reach.len());
        assert!(reach.contains(&[2, 0, 0]) && reach.contains(&[-2, 0, 0]));
        // A linear chassis glued both ends, another chassis of its kind beside it.
        let linear = Chassis {
            radial: None,
            sticky_top: true,
            sticky_bottom: true,
            ..radial
        };
        let column = |p: [i32; 3]| {
            (p[0] == 0 && p[2] == 0 && (-2..=2).contains(&p[1])).then(|| Found {
                movable: true,
                chassis: (p[1] == 0 || p[1] == 1).then_some(linear),
                ..Found::default()
            })
        };
        let reach = chassis_reach([0, 0, 0], linear, None, &column);
        assert_eq!(reach, vec![[0, 1, 0], [0, 2, 0], [0, -1, 0], [0, -2, 0]]);
    }

    #[test]
    fn chassis_reach_at_the_edge_of_the_world_does_not_overflow() {
        use crate::kinetics::Axis;
        // A linear chassis on x at the positive edge, glued at both ends: the end past the edge
        // reaches nothing, and the chassis is not its own neighbour.
        let linear = Chassis {
            secondary: false,
            axis: Axis::X,
            sticky_top: true,
            sticky_bottom: true,
            range: CHASSIS_RANGE,
            radial: None,
        };
        let high = [MAX, 0, 0];
        let at = |p: [i32; 3]| {
            (p[1] == 0 && p[2] == 0 && p[0] >= MAX - 3).then(|| Found {
                movable: true,
                chassis: (p == high).then_some(linear),
                ..Found::default()
            })
        };
        assert_eq!(
            chassis_reach(high, linear, None, &at),
            vec![[MAX - 1, 0, 0], [MAX - 2, 0, 0], [MAX - 3, 0, 0]]
        );
        // The same at the negative edge.
        let low = [MIN, 0, 0];
        let at = |p: [i32; 3]| {
            (p[1] == 0 && p[2] == 0 && p[0] <= MIN + 3).then(|| Found {
                movable: true,
                chassis: (p == low).then_some(linear),
                ..Found::default()
            })
        };
        assert_eq!(
            chassis_reach(low, linear, None, &at),
            vec![[MIN + 1, 0, 0], [MIN + 2, 0, 0], [MIN + 3, 0, 0]]
        );
        // A radial chassis at the edge: its own side is the chassis itself, not a block to take.
        let radial = Chassis {
            radial: Some(Dir::West.bit() | Dir::East.bit()),
            axis: Axis::Y,
            range: 2,
            ..linear
        };
        let at = |p: [i32; 3]| {
            (p[1] == 0 && p[2] == 0 && p[0] >= MAX - 3).then(|| Found {
                movable: true,
                chassis: (p == high).then_some(radial),
                ..Found::default()
            })
        };
        assert_eq!(
            chassis_reach(high, radial, None, &at),
            vec![[MAX - 1, 0, 0], [MAX - 2, 0, 0]]
        );
    }

    #[test]
    fn a_wide_radial_reach_squares_its_distances_without_overflow() {
        use crate::kinetics::Axis;
        // 50,000 blocks along x: a distance of 46,341 squares past `i32`.
        let radial = Chassis {
            secondary: false,
            axis: Axis::Y,
            sticky_top: false,
            sticky_bottom: false,
            range: 100_000,
            radial: Some(Dir::East.bit()),
        };
        let at = |p: [i32; 3]| {
            (p[1] == 0 && p[2] == 0 && (0..=50_000).contains(&p[0])).then(|| Found {
                movable: true,
                chassis: (p == [0, 0, 0]).then_some(radial),
                ..Found::default()
            })
        };
        let reach = chassis_reach([0, 0, 0], radial, None, &at);
        assert_eq!(reach.len(), 50_000);
        assert_eq!(reach.last(), Some(&[50_000, 0, 0]));
    }

    fn solid(glued: u8) -> Found {
        Found {
            state: 3,
            movable: true,
            glued,
            ..Found::default()
        }
    }

    #[test]
    fn gather_from_follows_glue_and_stops_at_what_it_skips() {
        // A line of glued stone along x from 0 to 4; the block at 3 is skipped.
        let line =
            |p: [i32; 3]| (p[1] == 0 && p[2] == 0 && (0..=4).contains(&p[0])).then(|| solid(0x3F));
        let (blocks, sails) = gather_from([0, 0, 0], [0, 0, 0], |p| p == [3, 0, 0], line).unwrap();
        assert_eq!(sails, 0);
        let offsets: Vec<_> = blocks.iter().map(|(o, _)| *o).collect();
        assert_eq!(offsets, vec![[0, 0, 0], [1, 0, 0], [2, 0, 0]]);
        // Offsets are from the origin.
        let (blocks, _) = gather_from([1, 0, 0], [-1, 0, 0], |_| false, line).unwrap();
        assert_eq!(blocks.first(), Some(&([2, 0, 0], 3)));
        // Past `MAX_BLOCKS` is too large.
        let long = |p: [i32; 3]| (p[1] == 0 && p[2] == 0 && p[0] >= 0).then(|| solid(0x3F));
        assert_eq!(
            gather_from([0, 0, 0], [0, 0, 0], |_| false, long),
            Err(Refused::TooLarge)
        );
        // An unmovable block in the way refuses.
        let stuck = |p: [i32; 3]| {
            (p == [0, 0, 0]).then(|| Found {
                movable: false,
                ..solid(0)
            })
        };
        assert_eq!(
            gather_from([0, 0, 0], [0, 0, 0], |_| false, stuck),
            Err(Refused::Unmovable([0, 0, 0]))
        );
    }

    #[test]
    fn gather_from_offsets_hold_at_the_edge_of_the_world() {
        let at = |p: [i32; 3]| (p == [MAX, 0, 0]).then(|| solid(0));
        let (blocks, _) = gather_from([MAX, 0, 0], [MIN, 0, 0], |_| false, at).unwrap();
        assert_eq!(blocks, vec![([MAX, 0, 0], 3)]);
    }

    #[test]
    fn a_gantry_takes_the_carriage_and_what_is_in_front_but_not_its_shaft() {
        // A carriage at the origin on a shaft below it, stone glued above it and above that.
        let at =
            |p: [i32; 3]| (p[0] == 0 && p[2] == 0 && (-1..=2).contains(&p[1])).then(|| solid(0x3F));
        let mut blocks = gather_gantry([0, 0, 0], Dir::Up, Dir::Up, at).unwrap();
        blocks.sort();
        let offsets: Vec<_> = blocks.iter().map(|(o, _)| *o).collect();
        assert_eq!(offsets, vec![[0, 0, 0], [0, 1, 0], [0, 2, 0]]);
        // An unmovable block in front of the carriage refuses.
        let stuck = |p: [i32; 3]| match p {
            [0, 0, 0] => Some(solid(0)),
            [0, 1, 0] => Some(Found {
                movable: false,
                ..solid(0)
            }),
            _ => None,
        };
        assert_eq!(
            gather_gantry([0, 0, 0], Dir::Up, Dir::Up, stuck),
            Err(Refused::Unmovable([0, 1, 0]))
        );
    }
}
