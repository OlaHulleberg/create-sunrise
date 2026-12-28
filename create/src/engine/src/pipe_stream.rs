//! The stream a client sees in a glass pipe (`GlassPipeVisual`): Create's mesh along y
//! (`FluidMesh`), turned the way the fluid runs, and how far along the pipe it reaches.

use crate::kinetics::Dir;
use crate::math::cross;

/// Where a flow's stream is drawn: along y from `start`, `length` long, turned about the block's
/// middle by `turn` (an axis and degrees).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stream {
    pub turn: Option<([f32; 3], f32)>,
    pub start: f32,
    pub length: f32,
}

/// The flow at side `side` of a pipe, `progress` of its half of the pipe along: `inbound` from that
/// side to the middle, else from the middle out.
pub fn stream(side: Dir, inbound: bool, progress: f32) -> Stream {
    let to = if inbound { side.opposite() } else { side };
    // `rotateTo(Direction.UP, side)`.
    let turn = match to {
        Dir::Up => None,
        Dir::Down => Some(([1.0, 0.0, 0.0], 180.0)),
        _ => Some((cross([0.0, 1.0, 0.0], to.offset().map(|v| v as f32)), 90.0)),
    };
    Stream {
        turn,
        start: if inbound { 0.0 } else { 0.5 },
        length: (progress * 0.5).clamp(0.0, 0.5),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `p` turned by `turn` about the block's middle (Rodrigues' formula).
    fn turned(turn: Option<([f32; 3], f32)>, p: [f32; 3]) -> [f32; 3] {
        let Some((axis, degrees)) = turn else {
            return p;
        };
        let (sin, cos) = degrees.to_radians().sin_cos();
        let v = p.map(|v| v - 0.5);
        let dot: f32 = (0..3).map(|i| axis[i] * v[i]).sum();
        let c = cross(axis, v);
        [0, 1, 2].map(|i| 0.5 + v[i] * cos + c[i] * sin + axis[i] * dot * (1.0 - cos))
    }

    #[test]
    fn a_stream_runs_from_where_it_comes_in_to_the_middle_and_from_there_out() {
        for side in Dir::ALL {
            let out = side.offset().map(|v| v as f32);
            for (inbound, from, end) in [(true, 0.5, 0.25), (false, 0.0, 0.25)] {
                let s = stream(side, inbound, 0.5);
                for (y, want) in [(s.start, from), (s.start + s.length, end)] {
                    let p = turned(s.turn, [0.5, y, 0.5]);
                    for i in 0..3 {
                        assert!(
                            (p[i] - 0.5 - out[i] * want).abs() < 1e-5,
                            "{side:?} {inbound} {p:?}"
                        );
                    }
                }
            }
        }
    }
}
