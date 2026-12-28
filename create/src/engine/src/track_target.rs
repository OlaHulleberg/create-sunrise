//! What a track-targeting block (station, signal, track observer) shows of its pick, and how a
//! client picks a curve point: `TrackBlock.prepareTrackOverlay` (the marker's pose on its track),
//! `TrackTargetingBehaviour.getPositionForMapMarker` and `TrackBlockOutline.pickCurves` (the
//! curve segment under the crosshair).

use crate::bezier::{Curve, Vec3};
use crate::network::Target;
use crate::track::TrackShape;
use crate::track_render::model_angles;

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: Vec3, s: f64) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn normalize(a: Vec3) -> Vec3 {
    let l = dot(a, a).sqrt();
    if l < 1.0e-4 {
        [0.0; 3]
    } else {
        scale(a, 1.0 / l)
    }
}

/// The marker's pose on its track block (`prepareTrackOverlay`), applied in this order from the
/// track block's corner: `offset`, then turned about the block's centre by `yaw` about y and
/// `pitch` about x (degrees), then `lift`, then on a curve half a turn about the centre's
/// upright when `flip`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayPose {
    pub offset: Vec3,
    pub yaw: f64,
    pub pitch: f64,
    pub lift: Vec3,
    pub flip: bool,
}

/// `prepareTrackOverlay` for `target` on straight track of `shape`: turned to the track's axis
/// times the step (`diff`) with the track's up; on a slope raised 7/16 and moved 2.5/16 along.
pub fn straight_pose(shape: TrackShape, front: bool) -> Option<OverlayPose> {
    let axis = *shape.axes().first()?;
    let step = if front { 1.0 } else { -1.0 };
    let diff = normalize(scale(axis, step));
    let angles = model_angles(shape.normal(), diff);
    let sloped = axis[1] != 0.0;
    Some(OverlayPose {
        offset: [0.0; 3],
        yaw: angles[1].to_degrees(),
        pitch: angles[0].to_degrees(),
        lift: [
            0.0,
            if sloped { 7.0 / 16.0 } else { 0.0 },
            if sloped { step * 2.5 / 16.0 } else { 0.0 },
        ],
        flip: false,
    })
}

/// The `t` of curve point `segment` (`(segment + 1) / floor(length × 2)`), as
/// `prepareTrackOverlay` and `getPositionForMapMarker` take it.
fn segment_t(curve: &Curve, segment: i32, by: i32) -> f64 {
    let length = (curve.length * 2.0).floor();
    f64::from(segment + 1 + by) / length
}

/// `TrackBlock.prepareAssemblyOverlay`: the turn about the block's upright, in degrees, that points
/// the assembly overlay's way on (`+z`) along `direction`.
pub fn assembly_yaw(direction: [i32; 2]) -> f32 {
    use crate::kinetics::Dir;
    crate::decor::horizontal_angle(match direction {
        [0, 1] => Dir::South,
        [-1, 0] => Dir::West,
        [0, -1] => Dir::North,
        _ => Dir::East,
    })
}

/// `prepareTrackOverlay` for a point on `curve` (the track block's connection toward the picked
/// end) at `track`: at the curve's point, 4/16 down, turned along the curve there with its up;
/// then 4/16 up, and half a turn round when not `front`.
pub fn curve_pose(track: [i32; 3], curve: &Curve, target: &Target) -> Option<OverlayPose> {
    let segment = target.bezier?.segment;
    let t = segment_t(curve, segment, 0);
    let offset = curve.position(t);
    let normal = curve.normal(t);
    let diff = normalize(sub(
        curve.position(segment_t(curve, segment, 1)),
        curve.position(segment_t(curve, segment, -1)),
    ));
    let corner = [
        f64::from(track[0]) + 0.5,
        f64::from(track[1]),
        f64::from(track[2]) + 0.5,
    ];
    let angles = model_angles(normal, diff);
    Some(OverlayPose {
        offset: add(sub(offset, corner), [0.0, -4.0 / 16.0, 0.0]),
        yaw: angles[1].to_degrees(),
        pitch: angles[0].to_degrees(),
        lift: [0.0, 4.0 / 16.0, 0.0],
        flip: !target.front,
    })
}

/// `getPositionForMapMarker` on a curve: the block holding the picked point.
pub fn curve_marker_block(curve: &Curve, segment: i32) -> [i32; 3] {
    let p = curve.position(segment_t(curve, segment, 0));
    [
        p[0].floor() as i32,
        p[1].floor() as i32,
        p[2].floor() as i32,
    ]
}

/// `BezierConnection.spawnDestroyParticles`' points: at each segment, 14/16 to either side
/// of the curve; on a girder curve also half a block below each.
pub fn destroy_particle_points(curve: &Curve, girder: bool) -> (Vec<Vec3>, Vec<Vec3>) {
    let (mut track, mut girders) = (Vec::new(), Vec::new());
    for i in 0..=curve.segments {
        let t = f64::from(curve.segment_t(i));
        let (p, side) = (curve.position(t), curve.side(t));
        for offset in [1.0, -1.0] {
            let v = add(p, scale(side, f64::from(14.0f32 / 16.0) * offset));
            track.push(v);
            if girder {
                girders.push([v[0], v[1] - 0.5, v[2]]);
            }
        }
    }
    (track, girders)
}

/// An affine map: a 3×3 matrix (rows) and a move.
#[derive(Clone, Copy)]
struct Affine {
    m: [[f64; 3]; 3],
    t: Vec3,
}

impl Affine {
    const ID: Affine = Affine {
        m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        t: [0.0; 3],
    };

    fn apply(&self, p: Vec3) -> Vec3 {
        let r = |i: usize| self.m[i][0] * p[0] + self.m[i][1] * p[1] + self.m[i][2] * p[2];
        [r(0) + self.t[0], r(1) + self.t[1], r(2) + self.t[2]]
    }

    /// `self` after `then`: `then` is applied to a point first (`PoseStack`'s order).
    fn then(self, then: Affine) -> Affine {
        let mut m = [[0.0; 3]; 3];
        for (i, row) in m.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = (0..3).map(|k| self.m[i][k] * then.m[k][j]).sum();
            }
        }
        Affine {
            m,
            t: self.apply(then.t),
        }
    }

    fn translate(v: Vec3) -> Affine {
        Affine { t: v, ..Affine::ID }
    }

    fn scale(s: f64) -> Affine {
        Affine {
            m: [[s, 0.0, 0.0], [0.0, s, 0.0], [0.0, 0.0, s]],
            t: [0.0; 3],
        }
    }

    /// A turn by `deg` about x (0) or y (1) through `pivot` (`rotate_about`).
    fn turn_about(axis: usize, deg: f64, pivot: Vec3) -> Affine {
        let (sin, cos) = deg.to_radians().sin_cos();
        let m = if axis == 0 {
            [[1.0, 0.0, 0.0], [0.0, cos, -sin], [0.0, sin, cos]]
        } else {
            [[cos, 0.0, sin], [0.0, 1.0, 0.0], [-sin, 0.0, cos]]
        };
        Affine::translate(pivot)
            .then(Affine { m, t: [0.0; 3] })
            .then(Affine::translate(scale(pivot, -1.0)))
    }
}

/// `TrackTargetingBehaviour.render` of an overlay on the track at `track`: `prepareTrackOverlay`'s
/// `pose`, then the model grown by `scale` about its bottom centre. The model's origin in the
/// world, and its row-major 3×4 transform with no move (the origin places it).
pub fn overlay_transform(track: [i32; 3], pose: &OverlayPose, scale_by: f64) -> (Vec3, [f32; 12]) {
    let c = [0.5, 0.5, 0.5];
    let base = [
        f64::from(track[0]) + pose.offset[0],
        f64::from(track[1]) + pose.offset[1],
        f64::from(track[2]) + pose.offset[2],
    ];
    let mut a = Affine::translate(base)
        .then(Affine::turn_about(1, pose.yaw, c))
        .then(Affine::turn_about(0, pose.pitch, c))
        .then(Affine::translate(pose.lift));
    if pose.flip {
        a = a.then(Affine::turn_about(1, 180.0, c));
    }
    a = a
        .then(Affine::translate([0.5, 0.0, 0.5]))
        .then(Affine::scale(scale_by))
        .then(Affine::translate([-0.5, 0.0, -0.5]));
    let mut m = [0.0f32; 12];
    for i in 0..3 {
        for j in 0..3 {
            m[i * 4 + j] = a.m[i][j] as f32;
        }
    }
    (a.t, m)
}

/// A curve segment under the crosshair (`BezierPointSelection`): the track block whose curve it
/// is, the curve's other end (`curveTarget`), the segment, where it is (`vec`), its model angles
/// (`angles`: pitch and yaw, in degrees) and the way the curve runs there (`direction`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CurvePick {
    pub track: [i32; 3],
    pub key: [i32; 3],
    pub segment: i32,
    pub at: Vec3,
    pub angles: [f64; 2],
    pub direction: Vec3,
}

/// The edges of the upright prism over `corners` (x and z, in sixteenths, in order round it), as
/// high as a track (4/16), with `at` applied.
fn prism(corners: &[[f64; 2]], at: &Affine, edges: &mut Vec<[Vec3; 2]>) {
    let point = |i: usize, y: f64| {
        let [x, z] = corners[i % corners.len()];
        at.apply([x / 16.0, y, z / 16.0])
    };
    for i in 0..corners.len() {
        edges.push([point(i, 0.0), point(i + 1, 0.0)]);
        edges.push([point(i, 0.25), point(i + 1, 0.25)]);
        edges.push([point(i, 0.0), point(i, 0.25)]);
    }
}

/// `TrackBlockOutline.walkShapes`: the edges of the outline of a track of `shape`, from its block's
/// corner: one box along each way it runs, turned as the track is (both ways of a cross as one).
/// None for a track with no shape, which keeps the usual outline.
pub fn track_edges(shape: TrackShape) -> Vec<[Vec3; 2]> {
    use TrackShape as T;
    let rect = |x: [f64; 2], z: [f64; 2]| [[x[0], z[0]], [x[1], z[0]], [x[1], z[1]], [x[0], z[1]]];
    // Two crossed boxes, as wide as a track and from `lo` to `hi` along it.
    let cross = |lo: f64, hi: f64| {
        let (a, b) = (-14.0, 30.0);
        [
            [lo, a],
            [hi, a],
            [hi, lo],
            [b, lo],
            [b, hi],
            [hi, hi],
            [hi, b],
            [lo, b],
            [lo, hi],
            [a, hi],
            [a, lo],
            [lo, lo],
        ]
    };
    const WIDE: [f64; 2] = [-14.0, 30.0];
    const BLOCK: [f64; 2] = [0.0, 16.0];
    /// `TrackVoxelShapes.longOrthogonalZ`.
    const LONG: [f64; 2] = [-3.3, 19.3];
    let turn = |deg: f64| Affine::turn_about(1, deg, [0.5; 3]);
    let mut edges = Vec::new();
    match shape {
        T::Xo | T::CrNdx | T::CrPdx => prism(&rect(BLOCK, WIDE), &Affine::ID, &mut edges),
        T::Zo | T::CrNdz | T::CrPdz => prism(&rect(WIDE, BLOCK), &Affine::ID, &mut edges),
        T::CrO => prism(&cross(0.0, 16.0), &Affine::ID, &mut edges),
        T::CrD => prism(&cross(LONG[0], LONG[1]), &turn(45.0), &mut edges),
        T::Tn | T::Ts | T::Te | T::Tw => {
            let facing = match shape {
                T::Tn => crate::kinetics::Dir::North,
                T::Ts => crate::kinetics::Dir::South,
                T::Te => crate::kinetics::Dir::East,
                _ => crate::kinetics::Dir::West,
            };
            // `longOrthogonalZOffset`.
            let angle = f64::from(crate::decor::horizontal_angle(facing));
            prism(&rect(WIDE, [0.0, 24.0]), &turn(angle), &mut edges);
        }
        T::An | T::As | T::Ae | T::Aw => {
            let at = Affine::translate([0.0, 1.0, 0.0])
                .then(turn(180.0 - f64::from(shape.model_rotation())))
                .then(Affine::turn_about(0, 45.0, [0.0; 3]))
                .then(Affine::translate([0.0, -3.0 / 16.0, 1.0 / 16.0]));
            prism(&rect(WIDE, LONG), &at, &mut edges);
        }
        T::Pd | T::Nd | T::None => {}
    }
    match shape {
        T::Pd | T::CrPdx | T::CrPdz => prism(&rect(WIDE, LONG), &turn(45.0), &mut edges),
        T::Nd | T::CrNdx | T::CrNdz => prism(&rect(WIDE, LONG), &turn(-45.0), &mut edges),
        _ => {}
    }
    edges
}

/// `TrackBlockOutline.renderShape`: an outline's colour, at 0.4 alpha: black, or with a
/// track in hand white where a curve can start (`joins`) and red where none can.
pub fn outline_color(track_in_hand: bool, joins: bool) -> u32 {
    match (track_in_hand, joins) {
        (false, _) => 0x6600_0000,
        (true, true) => 0x66FF_FFFF,
        (true, false) => 0x66FF_4020,
    }
}

/// `TrackBlockOutline.drawCurveSelection`: the edges of the picked segment's box, lifted by
/// 0.125, turned by its angles (about x, then y) and set on its point, in world space.
pub fn selection_edges(pick: &CurvePick) -> Vec<[Vec3; 2]> {
    let [lo, hi] = SEGMENT_BOX;
    let corner = |i: usize| {
        let local = [
            if i & 1 == 0 { lo[0] } else { hi[0] },
            if i & 2 == 0 { lo[1] } else { hi[1] },
            if i & 4 == 0 { lo[2] } else { hi[2] },
        ];
        let turned = rotate(rotate(local, pick.angles[0], 0), pick.angles[1], 1);
        add(add(pick.at, [0.0, 0.125, 0.0]), turned)
    };
    let mut edges = Vec::with_capacity(12);
    for i in 0..8usize {
        for bit in [1, 2, 4] {
            if i & bit == 0 {
                edges.push([corner(i), corner(i | bit)]);
            }
        }
    }
    edges
}

/// Catnip's `VecHelper.rotate` about x (0) or y (1).
fn rotate(v: Vec3, deg: f64, axis: usize) -> Vec3 {
    if deg == 0.0 {
        return v;
    }
    let angle = (deg / 180.0 * std::f64::consts::PI) as f32;
    let (sin, cos) = (f64::from(angle.sin()), f64::from(angle.cos()));
    let [x, y, z] = v;
    match axis {
        0 => [x, y * cos - z * sin, z * cos + y * sin],
        _ => [x * cos + z * sin, y, z * cos - x * sin],
    }
}

/// `AllShapes.TRACK_ORTHO.get(SOUTH).bounds()` (`TrackVoxelShapes.orthogonal`, turned to south),
/// moved so its centre is the origin: a segment's box.
const SEGMENT_BOX: [Vec3; 2] = [[-1.375, -0.125, -0.5], [1.375, 0.125, 0.5]];

/// `AABB.clip`: where the line from `from` to `to` first enters `bounds`, if it does.
pub fn clip(bounds: [Vec3; 2], from: Vec3, to: Vec3) -> Option<Vec3> {
    let d = sub(to, from);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for i in 0..3 {
        if d[i].abs() < 1.0e-12 {
            if from[i] < bounds[0][i] || from[i] > bounds[1][i] {
                return None;
            }
            continue;
        }
        let (mut a, mut b) = (
            (bounds[0][i] - from[i]) / d[i],
            (bounds[1][i] - from[i]) / d[i],
        );
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        t0 = t0.max(a);
        t1 = t1.min(b);
        if t0 > t1 {
            return None;
        }
    }
    // `clip` finds the entry face; a start already inside meets none.
    if t0 <= 0.0 {
        return None;
    }
    Some(add(from, scale(d, t0)))
}

/// `BezierConnection.getBounds`: the box of the curve's ends and its points at each of its
/// `segments` steps, grown by 1.375.
fn curve_bounds(c: &Curve) -> [Vec3; 2] {
    let mut lo = c.starts[0];
    let mut hi = c.starts[0];
    let mut grow = |p: Vec3| {
        for i in 0..3 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    };
    grow(c.starts[1]);
    for i in 0..=c.segments {
        grow(c.position(f64::from(i as f32 / c.segments as f32)));
    }
    let r = f64::from(1.375f32);
    [sub(lo, [r, r, r]), add(hi, [r, r, r])]
}

fn contains(b: [Vec3; 2], p: Vec3) -> bool {
    (0..3).all(|i| p[i] >= b[0][i] && p[i] < b[1][i])
}

/// `TrackBlockOutline.pickCurves`: from the eye at `origin` toward `target` (the reach plus one
/// along the look), the nearest primary curve segment of `curves` (each with its track block
/// and other end) hit nearer than `max_range` (squared; the vanilla hit's distance), each segment
/// boxed as a straight track piece along it.
pub fn pick_curves<'a>(
    origin: Vec3,
    target: Vec3,
    mut max_range: f64,
    curves: impl IntoIterator<Item = ([i32; 3], [i32; 3], &'a Curve)>,
) -> Option<CurvePick> {
    let mut result = None;
    for (track, key, bc) in curves {
        let bounds = curve_bounds(bc);
        if !contains(bounds, origin) && clip(bounds, origin, target).is_none() {
            continue;
        }
        let lut = &bc.step_lut;
        let segments = bc.segments as f32;
        let mut best_segment = None;
        let mut best_distance = f64::MAX;
        let mut new_max_range = max_range;
        for i in 0..lut.len().saturating_sub(2) {
            let t = f64::from(lut[i] * i as f32 / segments);
            let t1 = f64::from(lut[i + 1] * (i + 1) as f32 / segments);
            let t2 = f64::from(lut[i + 2] * (i + 2) as f32 / segments);
            let v1 = bc.position(t);
            let v2 = bc.position(t2);
            let diff = sub(v2, v1);
            let angles = model_angles(bc.normal(t1), diff);
            let anchor = add(v1, scale(diff, 0.5));
            let mut local_origin = sub(origin, anchor);
            let mut local_direction = sub(target, origin);
            let (pitch, yaw) = (angles[0].to_degrees(), angles[1].to_degrees());
            local_origin = rotate(rotate(local_origin, -pitch, 0), -yaw, 1);
            local_direction = rotate(rotate(local_direction, -pitch, 0), -yaw, 1);
            let Some(hit) = clip(
                SEGMENT_BOX,
                local_origin,
                add(local_origin, local_direction),
            ) else {
                continue;
            };
            let centre_d = {
                let d = sub(hit, [0.0, 0.25, 0.0]);
                dot(d, d)
            };
            if best_segment.is_some() && best_distance < centre_d {
                continue;
            }
            let d = sub(hit, local_origin);
            let distance = dot(d, d);
            if distance > max_range {
                continue;
            }
            best_segment = Some(i);
            new_max_range = distance;
            best_distance = centre_d;
            result = Some(CurvePick {
                track,
                key,
                segment: i as i32,
                at: anchor,
                angles: [pitch, yaw],
                direction: normalize(diff),
            });
        }
        if best_segment.is_some() {
            max_range = new_max_range;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quarter() -> Curve {
        // A quarter turn from (0.5, 64, 0) heading south to (8, 64, 7.5) heading east.
        Curve::new(
            [[0.5, 64.0, 0.0], [8.0, 64.0, 7.5]],
            [[0.0, 0.0, 1.0], [-1.0, 0.0, 0.0]],
            [[0.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
        )
    }

    #[test]
    fn the_assembly_overlay_runs_along_the_assembly_direction() {
        for d in [[1, 0], [-1, 0], [0, 1], [0, -1]] {
            let [x, _, z] = crate::ejector::rotate_y([0.0, 0.0, 1.0], f64::from(assembly_yaw(d)));
            assert_eq!([x.round() as i32, z.round() as i32], d, "{d:?}");
        }
    }

    /// Each box of a track's outline lies along the way the track runs, about its middle.
    #[test]
    fn a_track_s_outline_is_a_box_turned_along_each_way_it_runs() {
        for shape in TrackShape::ALL {
            let edges = track_edges(shape);
            let boxes = match shape {
                TrackShape::None => 0,
                // Two crossed boxes in one outline of twelve corners.
                TrackShape::CrO | TrackShape::CrD => 3,
                s => s.axes().len(),
            };
            assert_eq!(edges.len(), boxes * 12, "{shape:?}");
            for axis in shape.axes().iter().filter(|_| boxes > 0) {
                let along = normalize(*axis);
                let runs = edges
                    .iter()
                    .any(|[a, b]| dot(normalize(sub(*b, *a)), along).abs() > 0.999);
                assert!(runs, "{shape:?} along {axis:?}");
            }
            // Flat on the ground, and on a ramp round the slope through the block's middle.
            let ramp = matches!(shape.axes(), [a] if a[1] != 0.0);
            for p in edges.iter().flatten() {
                let (height, range) = if ramp {
                    let up = normalize(shape.normal());
                    (dot(sub(*p, [0.5; 3]), up), -0.1876..=0.0626)
                } else {
                    (p[1], 0.0..=0.25)
                };
                assert!(range.contains(&height), "{shape:?} {p:?} {height}");
            }
        }
    }

    #[test]
    fn a_track_s_outline_is_coloured_only_with_a_track_in_hand() {
        assert_eq!(outline_color(false, true), outline_color(false, false));
        assert_eq!(outline_color(true, true), 0x66FF_FFFF);
        assert_eq!(outline_color(true, false), 0x66FF_4020);
    }

    #[test]
    fn a_look_down_at_a_curve_picks_the_segment_below() {
        let c = quarter();
        let below = c.position(f64::from(c.segment_t(4)));
        let origin = add(below, [0.0, 3.0, 0.0]);
        let target = add(below, [0.0, -2.0, 0.0]);
        let pick = pick_curves(origin, target, f64::MAX, [([0, 64, 0], [8, 64, 7], &c)])
            .expect("a segment");
        assert!((3..=4).contains(&pick.segment), "{pick:?}");
        assert_eq!(pick.key, [8, 64, 7]);
        // A vanilla hit nearer than the curve keeps the vanilla hit.
        assert_eq!(
            pick_curves(origin, target, 1.0, [([0, 64, 0], [8, 64, 7], &c)]),
            None
        );
    }

    #[test]
    fn the_selection_box_lies_along_the_picked_segment() {
        let pick = CurvePick {
            track: [0, 64, 0],
            key: [8, 64, 7],
            segment: 0,
            at: [10.0, 64.0, 20.0],
            angles: [0.0, 90.0],
            direction: [1.0, 0.0, 0.0],
        };
        let edges = selection_edges(&pick);
        assert_eq!(edges.len(), 12);
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        for p in edges.iter().flatten() {
            for i in 0..3 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        // Turned a quarter about y: 2.75 long across z, 1 wide along x, at the point lifted.
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        assert!(near(lo[0], 9.5) && near(hi[0], 10.5), "{lo:?} {hi:?}");
        assert!(near(lo[1], 64.0) && near(hi[1], 64.25), "{lo:?} {hi:?}");
        assert!(near(lo[2], 18.625) && near(hi[2], 21.375), "{lo:?} {hi:?}");
    }

    #[test]
    fn the_overlay_turns_about_the_block_centre_then_grows_from_its_bottom_centre() {
        let pose = OverlayPose {
            offset: [0.0; 3],
            yaw: 90.0,
            pitch: 0.0,
            lift: [0.0; 3],
            flip: false,
        };
        let (origin, m) = overlay_transform([10, 64, 20], &pose, 1.0);
        let at = |p: Vec3| {
            let r = |i: usize| {
                f64::from(m[i * 4]) * p[0]
                    + f64::from(m[i * 4 + 1]) * p[1]
                    + f64::from(m[i * 4 + 2]) * p[2]
            };
            [r(0) + origin[0], r(1) + origin[1], r(2) + origin[2]]
        };
        let near = |a: Vec3, b: Vec3| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-5);
        assert!(
            near(at([1.0, 0.0, 0.5]), [10.5, 64.0, 20.0]),
            "{:?}",
            at([1.0, 0.0, 0.5])
        );
        assert!(near(at([0.5, 0.5, 0.5]), [10.5, 64.5, 20.5]));
        // Grown about the bottom centre, which stays put.
        let (origin, m) = overlay_transform([0, 0, 0], &OverlayPose { yaw: 0.0, ..pose }, 2.0);
        assert!(near(origin, [-0.5, 0.0, -0.5]) && (f64::from(m[5]) - 2.0).abs() < 1e-6);
    }

    #[test]
    fn a_destroyed_curve_scatters_two_points_a_segment_beside_it() {
        let c = quarter();
        let (track, girders) = destroy_particle_points(&c, true);
        assert_eq!(track.len(), 2 * (c.segments + 1));
        assert_eq!(girders.len(), track.len());
        let mid = add(track[0], track[1]);
        let p = c.position(0.0);
        assert!((0..3).all(|i| (mid[i] / 2.0 - p[i]).abs() < 1e-5));
        let d = sub(track[0], track[1]);
        assert!((dot(d, d).sqrt() - 1.75).abs() < 1e-5);
        assert!((girders[0][1] - (track[0][1] - 0.5)).abs() < 1e-9);
    }

    #[test]
    fn a_look_away_from_a_curve_picks_nothing() {
        let c = quarter();
        let origin = [0.5, 70.0, 0.0];
        assert_eq!(
            pick_curves(
                origin,
                [0.5, 75.0, 0.0],
                f64::MAX,
                [([0, 64, 0], [8, 64, 7], &c)]
            ),
            None
        );
    }

    #[test]
    fn the_straight_marker_turns_to_the_axis_times_the_step() {
        let east = straight_pose(TrackShape::Xo, true).unwrap();
        assert!((east.yaw - 90.0).abs() < 1e-6 && east.pitch.abs() < 1e-6);
        let west = straight_pose(TrackShape::Xo, false).unwrap();
        assert!((west.yaw + 90.0).abs() < 1e-6);
        let ramp = straight_pose(TrackShape::As, true).unwrap();
        assert_eq!(ramp.lift, [0.0, 7.0 / 16.0, 2.5 / 16.0]);
    }

    #[test]
    fn the_curve_marker_stands_on_the_picked_point() {
        let c = quarter();
        let target = Target {
            track: [0, 64, 0],
            front: false,
            bezier: Some(crate::network::Bezier {
                key: [8, 64, 7],
                segment: 5,
            }),
        };
        let pose = curve_pose([0, 64, 0], &c, &target).unwrap();
        let t = 6.0 / (c.length * 2.0).floor();
        let p = c.position(t);
        assert!((pose.offset[0] - (p[0] - 0.5)).abs() < 1e-9);
        assert!((pose.offset[1] - (p[1] - 64.0 - 0.25)).abs() < 1e-9);
        assert!(pose.flip);
        assert_eq!(
            curve_marker_block(&c, 5),
            [
                p[0].floor() as i32,
                p[1].floor() as i32,
                p[2].floor() as i32
            ]
        );
    }
}
