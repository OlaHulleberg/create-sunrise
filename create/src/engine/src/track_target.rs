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

/// A curve segment under the crosshair (`BezierPointSelection`): the track block whose curve it
/// is, the curve's other end (`curveTarget`), the segment, where it is (`vec`) and the way the
/// curve runs there (`direction`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CurvePick {
    pub track: [i32; 3],
    pub key: [i32; 3],
    pub segment: i32,
    pub at: Vec3,
    pub direction: Vec3,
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
