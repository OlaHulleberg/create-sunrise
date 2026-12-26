//! The stream a client sees in a glass pipe (`GlassPipeVisual`, `FluidMesh`): four sides 3/16 of a
//! block from the pipe's middle whose texture runs the way the fluid does, and its still end.

use crate::kinetics::Dir;

/// `PipeConnection`'s stream radius (`FluidMesh.PIPE_RADIUS`).
const RADIUS: f32 = 3.0 / 16.0;

/// One face: its corners from the top left, the way a model's are, with the fluid coming from its
/// top; its uv in texels of 16 a side; and whether it is of the still sprite, else the flowing one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub corners: [[f32; 3]; 4],
    pub uv: [f32; 4],
    pub still: bool,
}

/// The flow at side `side` of a pipe, `progress` of its half of the pipe along: `inbound` from that
/// side to the middle, else from the middle out. Its end is drawn if it `ends` there.
pub fn faces(side: Dir, inbound: bool, progress: f32, ends: bool) -> Vec<Face> {
    let to = if inbound { side.opposite() } else { side };
    let start = if inbound { 0.0 } else { 0.5 };
    let end = start + (progress * 0.5).clamp(0.0, 0.5);
    let axis = |d: Dir| d.offset().map(|v| v as f32);
    let along = axis(to);
    let point = |y: f32, a: ([f32; 3], f32), b: ([f32; 3], f32)| {
        [0, 1, 2].map(|i| 0.5 + along[i] * (y - 0.5) + a.0[i] * a.1 + b.0[i] * b.1)
    };
    // Each face is in two strips, split where the block's middle starts the texture again.
    let halves = [(-RADIUS, 0.0, 1.0 - RADIUS), (0.0, RADIUS, 0.0)];
    let mut out = Vec::with_capacity(12);
    let around = Dir::ALL.into_iter().filter(|d| d.axis() != to.axis());
    for n in around {
        let n = axis(n);
        let right = cross(n, along);
        for (a, b, u) in halves {
            let at = |y, x| point(y, (n, RADIUS), (right, x));
            out.push(Face {
                corners: [at(start, a), at(end, a), at(end, b), at(start, b)],
                // Half the sprite a block, both ways.
                uv: [u * 8.0, start * 8.0, (u + RADIUS) * 8.0, end * 8.0],
                still: false,
            });
        }
    }
    if ends {
        let down = if along[1] == 0.0 {
            [0.0, -1.0, 0.0]
        } else {
            [0.0, 0.0, 1.0]
        };
        let right = cross(along, down);
        for (y0, y1, v) in halves {
            for (x0, x1, u) in halves {
                let at = |y, x| point(end, (down, y), (right, x));
                out.push(Face {
                    corners: [at(y0, x0), at(y1, x0), at(y1, x1), at(y0, x1)],
                    uv: [u * 16.0, v * 16.0, (u + RADIUS) * 16.0, (v + RADIUS) * 16.0],
                    still: true,
                });
            }
        }
    }
    out
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The outward normal of a face by its corners' order (counterclockwise from its front).
    fn front(f: &Face) -> [f32; 3] {
        let [a, b, c, _] = f.corners;
        let d = |p: [f32; 3], q: [f32; 3]| [0, 1, 2].map(|i| q[i] - p[i]);
        cross(d(a, b), d(b, c)).map(|v| if v.abs() < 1e-6 { 0.0 } else { v.signum() })
    }

    #[test]
    fn a_flows_texture_runs_the_way_it_goes() {
        for side in Dir::ALL {
            for inbound in [true, false] {
                let to = if inbound { side.opposite() } else { side };
                let along = to.offset().map(|v| v as f32);
                let at = |p: [f32; 3]| (0..3).map(|i| (p[i] - 0.5) * along[i]).sum::<f32>() + 0.5;
                for f in faces(side, inbound, 0.5, false) {
                    let (from, end) = if inbound { (0.0, 0.25) } else { (0.5, 0.75) };
                    assert_eq!(
                        [0, 1, 2, 3].map(|i| at(f.corners[i])),
                        [from, end, end, from]
                    );
                    assert_eq!((f.uv[1], f.uv[3]), (from * 8.0, end * 8.0));
                    // It shows outward, away from the pipe's middle line.
                    let n = front(&f);
                    let middle =
                        [0, 1, 2].map(|i| f.corners.iter().map(|c| c[i]).sum::<f32>() / 4.0 - 0.5);
                    let out: f32 = (0..3).map(|i| n[i] * middle[i]).sum();
                    assert!((out - RADIUS).abs() < 1e-5, "{side:?} {f:?}");
                }
            }
        }
    }

    #[test]
    fn its_end_shows_ahead_only_where_it_ends() {
        assert!(faces(Dir::East, true, 1.0, false).iter().all(|f| !f.still));
        let open = faces(Dir::Up, false, 1.0, true);
        let end: Vec<_> = open.iter().filter(|f| f.still).collect();
        assert_eq!(end.len(), 4);
        for f in end {
            assert_eq!(front(f), [0.0, 1.0, 0.0]);
            assert!(f.corners.iter().all(|c| c[1] == 1.0));
        }
    }
}
