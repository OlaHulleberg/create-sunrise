//! `BigOutlines.pick`: a block whose outline reaches past its own cell (`IHaveBigOutline`) is
//! picked wherever the look meets it, not only inside that cell.

use crate::ejector::box_clip;
use crate::kinetics::Dir;

type Vec3 = [f64; 3];

/// A look meeting a big outline (`BlockHitResult`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub pos: [i32; 3],
    pub point: Vec3,
    pub face: Dir,
    pub inside: bool,
}

/// One pick from the eye at `origin` toward `target`, for hits nearer than `max_range` (squared).
#[derive(Clone, Copy, Debug)]
pub struct Pick {
    pub origin: Vec3,
    pub target: Vec3,
    pub max_range: f64,
    pub hit: Option<Hit>,
}

fn distance_sqr(a: Vec3, b: Vec3) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

fn centre(pos: [i32; 3]) -> Vec3 {
    pos.map(|v| f64::from(v) + 0.5)
}

/// `Direction.getNearest(v)`.
fn nearest(v: Vec3) -> Dir {
    let along = |d: Dir| {
        let o = d.offset();
        (0..3).map(|i| v[i] * f64::from(o[i])).sum::<f64>()
    };
    Dir::ALL.into_iter().fold(
        Dir::North,
        |best, d| {
            if along(d) > along(best) { d } else { best }
        },
    )
}

/// `VoxelShape.clip` for the boxes of the block at `pos`.
fn clip(from: Vec3, to: Vec3, pos: [i32; 3], boxes: &[[f64; 6]]) -> Option<Hit> {
    let d = [0, 1, 2].map(|i| to[i] - from[i]);
    if boxes.is_empty() || d.iter().map(|v| v * v).sum::<f64>() < 1.0e-7 {
        return None;
    }
    let world = |b: &[f64; 6]| {
        let mut b = *b;
        for i in 0..6 {
            b[i] += f64::from(pos[i % 3]);
        }
        b
    };
    let start = [0, 1, 2].map(|i| from[i] + d[i] * 0.001);
    if boxes
        .iter()
        .map(world)
        .any(|b| (0..3).all(|i| b[i] <= start[i] && start[i] < b[i + 3]))
    {
        return Some(Hit {
            pos,
            point: start,
            face: nearest(d).opposite(),
            inside: true,
        });
    }
    boxes
        .iter()
        .filter_map(|b| box_clip(from, d, &world(b)))
        .reduce(|best, hit| if hit.0 < best.0 { hit } else { best })
        .map(|(t, face)| Hit {
            pos,
            point: [0, 1, 2].map(|i| from[i] + d[i] * t),
            face,
            inside: false,
        })
}

impl Pick {
    /// Tries the blocks around `cell`, one the look passes through; whether something is picked,
    /// which ends the walk. `outline` gives the boxes of a block with a big outline, else none.
    pub fn visit(
        &mut self,
        cell: [i32; 3],
        mut outline: impl FnMut([i32; 3]) -> Option<Vec<[f64; 6]>>,
    ) -> bool {
        for n in 0..27 {
            let offset = [n / 9 - 1, n / 3 % 3 - 1, n % 3 - 1];
            let Some(pos) = crate::pos::checked_add(cell, offset) else {
                continue;
            };
            let Some(mut hit) =
                outline(pos).and_then(|boxes| clip(self.origin, self.target, pos, &boxes))
            else {
                continue;
            };
            if self.hit.is_some_and(|best| {
                distance_sqr(centre(pos), self.origin)
                    >= distance_sqr(centre(best.pos), self.origin)
            }) || distance_sqr(hit.point, self.origin) >= self.max_range
            {
                continue;
            }
            // The server refuses a click more than a block from the block's centre.
            let c = centre(pos);
            hit.point = [0, 1, 2].map(|i| c[i] + (hit.point[i] - c[i]).clamp(-1.0, 1.0));
            self.hit = Some(hit);
        }
        self.hit.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::track_outline;
    use crate::track::TrackShape;

    const TRACK: [i32; 3] = [0, 64, 0];

    fn pick(origin: Vec3, target: Vec3, max_range: f64, shape: TrackShape) -> Option<Hit> {
        let mut pick = Pick {
            origin,
            target,
            max_range,
            hit: None,
        };
        for i in 0..=200 {
            let t = f64::from(i) / 200.0;
            let cell = [0, 1, 2].map(|k| (origin[k] + (target[k] - origin[k]) * t).floor() as i32);
            if pick.visit(cell, |p| (p == TRACK).then(|| track_outline(shape))) {
                break;
            }
        }
        pick.hit
    }

    #[test]
    fn a_rail_outside_the_track_s_own_cell_is_picked() {
        // Straight down on the rail west of the block, and on a ramp's.
        let hit = pick([-0.6, 66.0, 0.5], [-0.6, 60.0, 0.5], 25.0, TrackShape::Zo).unwrap();
        assert_eq!((hit.pos, hit.face), (TRACK, Dir::Up));
        assert!((hit.point[1] - 64.25).abs() < 1.0e-9);
        assert!((hit.point[0] + 0.5).abs() < 1.0e-9, "{:?}", hit.point);
        let hit = pick([-0.6, 66.0, 0.9], [-0.6, 60.0, 0.9], 25.0, TrackShape::As).unwrap();
        assert_eq!((hit.pos, hit.face), (TRACK, Dir::Up));
        assert!((hit.point[1] - 65.0).abs() < 1.0e-9);
    }

    #[test]
    fn nothing_is_picked_past_what_the_look_meets_first() {
        let down = |range| pick([-0.6, 66.0, 0.5], [-0.6, 60.0, 0.5], range, TrackShape::Zo);
        assert_eq!(down(1.75f64.powi(2)), None);
        assert!(down(1.76f64.powi(2)).is_some());
        assert_eq!(
            pick([-1.0, 66.0, 0.5], [-1.0, 60.0, 0.5], 25.0, TrackShape::Zo),
            None
        );
    }

    #[test]
    fn an_eye_inside_the_outline_picks_the_block() {
        let hit = pick([0.5, 64.1, 0.5], [0.5, 64.1, 5.5], 25.0, TrackShape::Zo).unwrap();
        assert_eq!((hit.pos, hit.face, hit.inside), (TRACK, Dir::North, true));
    }
}
