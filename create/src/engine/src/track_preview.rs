//! What a player with a picked track sees before the second click (`TrackPlacement.clientTick`):
//! the lines along both straight runs and the curve, red while the ends can't be joined and
//! turning green as they can, and how long a line no longer shown lingers (catnip's `Outliner`).

use crate::bezier::Vec3;
use crate::track::Placement;

/// The colours of a join that can't be laid and of one that can, `0xRRGGBB`.
pub const INVALID: u32 = 0xEA_5C2B;
pub const VALID: u32 = 0x95_CD41;

/// `animation.chase(valid ? 1 : 0, 0.25, EXP)`'s speed.
pub const CHASE: f32 = 0.25;

/// `OutlineEntry.FADE_TICKS`.
pub const FADE_TICKS: u32 = 8;

/// How far above the track's foot the lines lie, and how far out from its middle.
const UP: Vec3 = [0.0, 4.0 / 16.0, 0.0];
const RAIL: f64 = 15.0 / 16.0;

/// A line of the preview: a box `width` thick from one point to the other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub from: Vec3,
    pub to: Vec3,
    pub width: f32,
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: Vec3, s: f64) -> Vec3 {
    a.map(|v| v * s)
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn length(a: Vec3) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}
fn normalize(a: Vec3) -> Vec3 {
    let l = length(a);
    if l < 1.0e-5 {
        [0.0; 3]
    } else {
        scale(a, 1.0 / l)
    }
}
fn lerp(t: f64, a: Vec3, b: Vec3) -> Vec3 {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// The preview's lines for `info`, `shown` of the way from invalid (0) to valid (1): four along
/// the ends' straight runs, a step of none when it can't be laid, then two for each segment of
/// the curve, short and thin while red.
pub fn lines(info: &Placement, shown: f32) -> Vec<Line> {
    let mut out = Vec::new();
    for i in 0..2 {
        let axis = normalize(info.axes[i]);
        let side = scale(cross(info.normals[i], axis), RAIL);
        let mut extent = if info.valid { info.extents[i] } else { 0 };
        if i == 0 && info.curve.is_none() && extent > 0 {
            extent -= 2;
        }
        let run = scale(axis, f64::from(extent) * length(info.axes[i]));
        for s in [1.0, -1.0] {
            let at = add(add(info.ends[i], scale(side, s)), UP);
            out.push(Line {
                from: add(at, scale(axis, -0.125)),
                to: add(at, run),
                width: 1.0 / 8.0,
            });
        }
    }
    let Some(curve) = &info.curve else {
        return out;
    };
    let reach = f64::from(shown * 7.0 / 8.0 + 1.0 / 8.0);
    let width = shown / 16.0 + 1.0 / 16.0;
    let rails = |i: usize| {
        let t = f64::from(i as f32 / curve.segments as f32);
        let along = normalize(curve.derivative(t));
        let side = scale(cross(curve.normal(t), along), RAIL);
        [1.0, -1.0].map(|s| add(add(curve.position(t), scale(side, s)), UP))
    };
    let mut last = rails(0);
    for i in 1..=curve.segments {
        let next = rails(i);
        for (a, b) in last.into_iter().zip(next) {
            let middle = lerp(0.5, a, b);
            out.push(Line {
                from: lerp(reach, middle, a),
                to: lerp(reach, middle, b),
                width,
            });
        }
        last = next;
    }
    out
}

/// The lines' colour at `shown`.
pub fn color(shown: f32) -> u32 {
    crate::display::mix_colors(INVALID, VALID, shown)
}

/// `Outline.bufferCuboidLine`: the faces of the box around `line`, `width` thick and reaching
/// half of it past either end.
pub fn cuboid(line: &Line, width: f32) -> [[Vec3; 4]; 6] {
    let half = f64::from(width) / 2.0;
    let along = [0, 1, 2].map(|i| line.to[i] - line.from[i]);
    let along = if length(along) < 1.0e-5 {
        [0.0, 0.0, 1.0]
    } else {
        normalize(along)
    };
    // `rotateY(hAngle)` then `rotateX(vAngle)` of a box along +z.
    let mut across = cross([0.0, 1.0, 0.0], along);
    if length(across) < 1.0e-5 {
        across = [1.0, 0.0, 0.0];
    }
    let across = normalize(across);
    let up = cross(along, across);
    let corner = |end: f64, x: f64, y: f64| {
        let at = if end < 0.0 { line.from } else { line.to };
        let out = add(
            scale(along, end * half),
            add(scale(across, x * half), scale(up, y * half)),
        );
        add(at, out)
    };
    let ring = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    let side = |i: usize| {
        let (a, b) = (ring[i], ring[(i + 1) % 4]);
        [
            corner(-1.0, a.0, a.1),
            corner(1.0, a.0, a.1),
            corner(1.0, b.0, b.1),
            corner(-1.0, b.0, b.1),
        ]
    };
    let cap = |end: f64| ring.map(|(x, y)| corner(end, x, y));
    [side(0), side(1), side(2), side(3), cap(-1.0), cap(1.0)]
}

/// `Outliner.renderOutlines`: what is left of an outline's alpha and width `ticks` (with the
/// frame's partial tick) into its fade, none when it no longer draws.
pub fn fade(ticks: f32) -> Option<f32> {
    let alpha = (1.0 - ticks.max(0.0) / FADE_TICKS as f32).max(0.0).powi(3);
    (alpha >= 1.0 / 8.0).then_some(alpha)
}

/// `clientTick`'s `lookAngle`: the look's way round in steps of 8 degrees.
pub fn look_angle(look: Vec3) -> i32 {
    (22.5 + (look[2].atan2(look[0]).to_degrees() as f32 % 360.0)) as i32 / 8
}

/// The blocks whose ground is hinted at around `pos`: five by five.
pub fn hinted(pos: [i32; 3]) -> impl Iterator<Item = [i32; 3]> {
    (-2..=2).flat_map(move |x| (-2..=2).map(move |z| [pos[0] + x, pos[1], pos[2] + z]))
}

/// `TrackPlacementOverlay`: the alpha of the tip that sprinting lays a wider turn, `warmup`
/// ticks after the join became one that could, none before the fourth.
pub fn tip_alpha(warmup: u32) -> Option<f32> {
    (warmup >= 4).then(|| ((warmup - 4) as f32 / 3.0).clamp(0.1, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::{End, MAX_PLACEMENT_LENGTH, Request, TrackShape, try_connect};

    fn join(a: ([i32; 3], TrackShape), b: ([i32; 3], TrackShape), maximise: bool) -> Placement {
        let look = [0.0, 0.0, -1.0];
        try_connect(
            End::select(a.0, a.1, look),
            End::select(b.0, b.1, look),
            Request {
                original_present: true,
                second_tilted: false,
                max_length: MAX_PLACEMENT_LENGTH,
                maximise_turn: maximise,
                preview: true,
            },
        )
    }

    fn close(a: Vec3, b: Vec3) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1.0e-4)
    }

    #[test]
    fn straight_track_shows_both_rails_from_end_to_end() {
        for (b, shape, along) in [
            ([0, 64, 10], TrackShape::Zo, 2),
            ([10, 64, 0], TrackShape::Xo, 0),
        ] {
            let info = join(([0, 64, 0], shape), (b, shape), false);
            assert!(info.valid && info.curve.is_none());
            let l = lines(&info, 1.0);
            assert_eq!(l.len(), 4);
            let across = 2 - along;
            let mut rails: Vec<f64> = l[..2].iter().map(|l| l.from[across]).collect();
            rails.sort_by(f64::total_cmp);
            assert!((rails[0] - (0.5 - RAIL)).abs() < 1e-6 && (rails[1] - 0.5 - RAIL).abs() < 1e-6);
            for line in &l[..2] {
                assert_eq!(line.from[1], 64.25);
                assert!((line.to[along] - line.from[along] - 9.125).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn a_curve_s_lines_meet_at_its_segments_when_valid_and_shrink_when_not() {
        let info = join(
            ([0, 64, 0], TrackShape::Zo),
            ([12, 64, 12], TrackShape::Xo),
            false,
        );
        let curve = info.curve.as_ref().unwrap();
        assert!(info.valid);
        let green = lines(&info, 1.0);
        assert_eq!(green.len(), 4 + 2 * curve.segments);
        for i in (4..green.len() - 2).step_by(2) {
            assert!(close(green[i].to, green[i + 2].from), "segment {i}");
        }
        // The straight runs end where the curve's rails start.
        for i in 0..2 {
            let near = green[4..6].iter().any(|l| close(l.from, green[i].to));
            assert!(near, "{:?} {:?}", green[i], &green[4..6]);
        }
        let red = lines(&info, 0.0);
        let len = |l: &Line| length([0, 1, 2].map(|i| l.to[i] - l.from[i]));
        assert!((len(&red[6]) / len(&green[6]) - 0.125).abs() < 1e-6);
        assert_eq!((red[6].width, green[6].width), (1.0 / 16.0, 1.0 / 8.0));
    }

    #[test]
    fn what_cannot_be_laid_still_shows_its_ends() {
        let mut info = join(
            ([0, 64, 0], TrackShape::Zo),
            ([2, 64, 2], TrackShape::Xo),
            false,
        );
        assert!(!info.valid);
        info.extents = [5, 5];
        for line in &lines(&info, 0.0)[..4] {
            assert!((length([0, 1, 2].map(|i| line.to[i] - line.from[i])) - 0.125).abs() < 1e-6);
        }
    }

    #[test]
    fn a_wider_turn_has_no_straight_runs() {
        let at = (([0, 64, 0], TrackShape::Zo), ([16, 64, 16], TrackShape::Xo));
        let narrow = join(at.0, at.1, false);
        let wide = join(at.0, at.1, true);
        assert!(narrow.valid && wide.valid);
        assert!(narrow.extents[0] > 0 && wide.extents == [0, 0]);
        assert!(wide.curve.unwrap().length > narrow.curve.unwrap().length);
    }

    #[test]
    fn colour_and_fade() {
        assert_eq!((color(0.0), color(1.0)), (INVALID, VALID));
        assert_eq!(fade(0.0), Some(1.0));
        assert!(fade(3.9).is_some() && fade(4.1).is_none());
        assert_eq!((tip_alpha(3), tip_alpha(4)), (None, Some(0.1)));
    }

    #[test]
    fn a_box_is_as_thick_as_its_line_whichever_way_it_runs() {
        for to in [
            [3.0, 0.0, 0.0],
            [0.0, 0.0, -3.0],
            [2.0, 1.0, 2.0],
            [0.0, 3.0, 0.0],
        ] {
            let line = Line {
                from: [0.0; 3],
                to,
                width: 0.125,
            };
            let along = normalize(to);
            for q in cuboid(&line, 0.125) {
                for c in q {
                    let t = c[0] * along[0] + c[1] * along[1] + c[2] * along[2];
                    let off = length(add(c, scale(along, -t)));
                    assert!((off - 0.0625 * 2.0f64.sqrt()).abs() < 1e-9, "{to:?} {c:?}");
                    assert!((-0.0626..=length(to) + 0.0626).contains(&t));
                }
            }
        }
    }
}
