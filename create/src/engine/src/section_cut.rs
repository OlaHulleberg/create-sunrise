//! Faces that become part of the chunk sections they lie in: cut at the sections' borders, and shaded
//! as the game shades a block entity's (its two lamps, `Lighting`).

/// A section's edge in blocks.
const EDGE: f64 = 16.0;

/// A corner: where it is, in blocks of the world, and its texture coordinate.
pub type Corner = ([f64; 3], [f64; 2]);

/// A piece of a quad within one section: its corners from the section's lowest one, each 0 to 16,
/// and their texture coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub section: [i32; 3],
    pub positions: [[f32; 3]; 4],
    pub uvs: [[f32; 2]; 4],
}

/// Where the edge from `a` to `b` meets the plane `at` on `axis`. Both ways along the edge give the
/// same point, so what lies on its two sides meets without a gap.
fn meet(a: Corner, b: Corner, axis: usize, at: f64) -> Corner {
    let (a, b) = if a.0[axis] <= b.0[axis] {
        (a, b)
    } else {
        (b, a)
    };
    let t = (at - a.0[axis]) / (b.0[axis] - a.0[axis]);
    let mut p = [0, 1, 2].map(|i| a.0[i] + (b.0[i] - a.0[i]) * t);
    p[axis] = at;
    (p, [0, 1].map(|i| a.1[i] + (b.1[i] - a.1[i]) * t))
}

/// What of the convex `shape` lies on the lower (`sign` 1) or upper (-1) side of `at` on `axis`.
fn side(shape: &[Corner], axis: usize, at: f64, sign: f64) -> Vec<Corner> {
    let depth = |c: &Corner| (at - c.0[axis]) * sign;
    let mut out = Vec::with_capacity(shape.len() + 1);
    for (i, &a) in shape.iter().enumerate() {
        let b = shape[(i + 1) % shape.len()];
        let (da, db) = (depth(&a), depth(&b));
        if da >= 0.0 {
            out.push(a);
        }
        if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
            out.push(meet(a, b, axis, at));
        }
    }
    out
}

/// Whether the texture coordinate `v` lies on its sprite, 0 to 1 but for a rounding.
pub fn on_sprite(v: f64) -> bool {
    (-1e-3..=1.001).contains(&v)
}

/// Whether a sprite whose texels have these `alphas` has to be blended: more than one in 64 is
/// neither whole nor cut out. Create's track has a stray one, and many that are all but gone.
pub fn see_through(alphas: impl ExactSizeIterator<Item = u8>) -> bool {
    let all = alphas.len();
    64 * alphas.filter(|a| (8..=247).contains(a)).count() > all
}

/// Hands `out` the parts of `quad` in each section it lies in. A quad with a corner that is no
/// number, or further out than a world goes, has none.
pub fn cut(quad: [Corner; 4], out: &mut impl FnMut(Part)) {
    let fits =
        |c: &Corner| c.0.iter().all(|v| v.abs() < 3.2e7) && c.1.iter().all(|&v| on_sprite(v));
    if !quad.iter().all(fits) {
        return;
    }
    along(quad.to_vec(), 0, [0; 3], out);
}

fn along(shape: Vec<Corner>, axis: usize, section: [i32; 3], out: &mut impl FnMut(Part)) {
    if axis == 3 {
        fan(&shape, section, out);
        return;
    }
    let (low, high) = shape.iter().fold((f64::MAX, f64::MIN), |(l, h), c| {
        (l.min(c.0[axis]), h.max(c.0[axis]))
    });
    let first = (low / EDGE).floor() as i32;
    // What only touches the next section stays in this one.
    let last = ((high / EDGE).ceil() as i32 - 1).max(first);
    let mut rest = shape;
    for s in first..=last {
        let mut at = section;
        at[axis] = s;
        if s == last {
            return along(rest, axis + 1, at, out);
        }
        let border = f64::from(s + 1) * EDGE;
        let here = side(&rest, axis, border, 1.0);
        rest = side(&rest, axis, border, -1.0);
        along(here, axis + 1, at, out);
    }
}

/// The convex `shape` as quads; the last one's end is a corner twice where the corners are odd.
fn fan(shape: &[Corner], section: [i32; 3], out: &mut impl FnMut(Part)) {
    let mut i = 1;
    while i + 1 < shape.len() {
        let corners = [
            shape[0],
            shape[i],
            shape[i + 1],
            shape[(i + 2) % shape.len()],
        ];
        let part = Part {
            section,
            positions: corners.map(|c| {
                [0, 1, 2].map(|k| {
                    let v = c.0[k] - f64::from(section[k]) * EDGE;
                    (v as f32).clamp(0.0, EDGE as f32)
                })
            }),
            uvs: corners.map(|c| c.1.map(|v| (v as f32).clamp(0.0, 1.0))),
        };
        out(part);
        i += 2;
    }
}

/// Where the light on a level's block entities comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lamps {
    Above,
    /// From below too.
    Nether,
}

/// How bright a face with `corners`, counter-clockwise, is under `lamps`, up to 1.
pub fn shade(corners: &[Corner; 4], lamps: Lamps) -> f64 {
    let side = |a: usize, b: usize| [0, 1, 2].map(|i| corners[b].0[i] - corners[a].0[i]);
    let (u, v) = (side(0, 2), side(1, 3));
    let normal: [f64; 3] = std::array::from_fn(|i| {
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        u[j] * v[k] - u[k] * v[j]
    });
    let dot = |a: [f64; 3], b: [f64; 3]| -> f64 { (0..3).map(|i| a[i] * b[i]).sum() };
    let long = dot(normal, normal).sqrt();
    if long == 0.0 {
        return 1.0;
    }
    let second = match lamps {
        Lamps::Above => [-0.2, 1.0, 0.7],
        Lamps::Nether => [-0.2, -1.0, 0.7],
    };
    let lit: f64 = [[0.2, 1.0, -0.7], second]
        .iter()
        .map(|l| (dot(*l, normal) / (long * dot(*l, *l).sqrt())).max(0.0))
        .sum();
    (lit * 0.6 + 0.4).min(1.0)
}

/// `argb` at `bright` of its brightness.
pub fn dimmed(argb: u32, bright: f64) -> u32 {
    let channel = |shift: u32| {
        let v = f64::from(argb >> shift & 0xFF) * bright;
        (v.round() as u32) << shift
    };
    argb & 0xFF00_0000 | channel(16) | channel(8) | channel(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(quad: [Corner; 4]) -> Vec<Part> {
        let mut out = Vec::new();
        cut(quad, &mut |p| out.push(p));
        out
    }

    /// Where a part's corners are in the world.
    fn world(p: &Part) -> [[f64; 3]; 4] {
        p.positions
            .map(|c| [0, 1, 2].map(|i| f64::from(c[i]) + f64::from(p.section[i]) * EDGE))
    }

    fn cross(p: &[[f64; 3]; 4]) -> [f64; 3] {
        let d = |a: usize, b: usize| [0, 1, 2].map(|i| p[b][i] - p[a][i]);
        let (u, v) = (d(0, 2), d(1, 3));
        [0, 1, 2].map(|i| {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            (u[j] * v[k] - u[k] * v[j]) / 2.0
        })
    }

    /// A slanted parallelogram across borders on all three axes, texture 0 to 1.
    fn slanted() -> [Corner; 4] {
        let (o, u, v) = ([14.3, 63.1, -1.7], [3.4, 2.2, 0.9], [-0.8, 0.6, 3.1]);
        [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]
            .map(|[a, b]| ([0, 1, 2].map(|i| o[i] + u[i] * a + v[i] * b), [a, b]))
    }

    #[test]
    fn a_quad_within_a_section_stays_as_it_is() {
        // It touches the section to the east; on a border itself, it is the upper one's.
        let quad = [[0.0, 0.0], [16.0, 0.0], [16.0, 16.0], [0.0, 16.0]]
            .map(|[x, z]| ([x, 16.0, z], [x / 16.0, z / 16.0]));
        let [p] = parts(quad)[..] else {
            panic!("one part")
        };
        assert_eq!(p.section, [0, 1, 0]);
        assert_eq!(world(&p), quad.map(|c| c.0));
        assert_eq!(p.uvs, quad.map(|c| c.1.map(|v| v as f32)));
    }

    #[test]
    fn the_parts_make_up_the_whole_quad() {
        let quad = slanted();
        let whole = cross(&quad.map(|c| c.0));
        let parts = parts(quad);
        let sections: std::collections::HashSet<_> = parts.iter().map(|p| p.section).collect();
        assert!(sections.len() >= 5, "{sections:?}");
        let mut sum = [0.0; 3];
        for p in &parts {
            let inside = |v: &f32| (0.0..=16.0).contains(v);
            assert!(p.positions.iter().flatten().all(inside));
            let c = cross(&world(p));
            // Each faces the way the whole does.
            assert!((0..3).map(|i| c[i] * whole[i]).sum::<f64>() >= 0.0);
            (0..3).for_each(|i| sum[i] += c[i]);
            // And its texture lies where the whole's does.
            for (at, uv) in world(p).iter().zip(p.uvs) {
                let [a, b] = uv.map(f64::from);
                for i in 0..3 {
                    let q = |k: usize| quad[k].0[i];
                    let want = q(0) + (q(1) - q(0)) * a + (q(3) - q(0)) * b;
                    assert!((at[i] - want).abs() < 1e-4, "{at:?} {want}");
                }
            }
        }
        assert!(
            (0..3).all(|i| (sum[i] - whole[i]).abs() < 1e-4),
            "{sum:?} {whole:?}"
        );
    }

    #[test]
    fn both_sides_of_a_border_meet_in_the_same_points() {
        let quad = slanted();
        let turned = [quad[2], quad[3], quad[0], quad[1]].map(|c| (c.0, c.1));
        let on_border = |quad| {
            let mut sides = [Vec::new(), Vec::new()];
            for p in parts(quad) {
                for at in world(&p).iter().filter(|c| c[0] == 16.0) {
                    let bits = at.map(|v| (v as f32).to_bits());
                    sides[usize::from(p.section[0] == 1)].push(bits);
                }
            }
            sides.iter_mut().for_each(|s| {
                s.sort_unstable();
                s.dedup();
            });
            sides
        };
        let [west, east] = on_border(quad);
        assert!(west.len() >= 2);
        assert_eq!(west, east);
        assert_eq!(on_border(turned), [west, east]);
        for i in 0..100 {
            let far = [0.1, 0.7, -0.3].map(|v| v * f64::from(i) + 16.3);
            let (a, b) = ((far, [0.9, 0.1]), quad[0]);
            assert_eq!(meet(a, b, 0, 16.0), meet(b, a, 0, 16.0));
        }
    }

    #[test]
    fn numbers_that_are_none_give_no_part() {
        for bad in [f64::NAN, f64::INFINITY, 1e30] {
            let mut quad = slanted();
            quad[2].0[1] = bad;
            assert!(parts(quad).is_empty());
            let mut quad = slanted();
            quad[1].1[0] = bad;
            assert!(parts(quad).is_empty());
        }
    }

    #[test]
    fn faces_are_as_bright_as_a_block_entity_s() {
        let flat = |y: [f64; 4]| {
            [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]]
                .iter()
                .zip(y)
                .map(|(&[x, z], y)| ([x, y, z], [0.0; 2]))
                .collect::<Vec<_>>()
        };
        let up: [Corner; 4] = flat([0.0; 4]).try_into().unwrap();
        let mut down = up;
        down.reverse();
        assert_eq!(shade(&up, Lamps::Above), 1.0);
        assert!((shade(&down, Lamps::Above) - 0.4).abs() < 1e-9);
        let one = 1.0 / 1.53f64.sqrt();
        assert!((shade(&up, Lamps::Nether) - (0.4 + 0.6 * one)).abs() < 1e-9);
        assert!((shade(&down, Lamps::Nether) - (0.4 + 0.6 * one)).abs() < 1e-9);
        let east =
            [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]].map(|[y, z]| ([0.0, -y, z], [0.0; 2]));
        let side = shade(&east, Lamps::Above);
        assert!((side - (0.4 + 0.6 * 0.2 * one)).abs() < 1e-9, "{side}");
        assert_eq!(shade(&[up[0]; 4], Lamps::Above), 1.0);
    }

    #[test]
    fn a_stray_texel_makes_no_sprite_see_through() {
        let with = |some: usize, alpha: u8| {
            see_through((0..1024).map(|i| if i < some { alpha } else { 255 }))
        };
        assert!(!with(1, 127) && !with(712, 1) && !with(10, 254) && !with(512, 0));
        assert!(with(17, 127) && with(1024, 40));
    }

    #[test]
    fn a_texture_coordinate_past_the_sprite_isn_t_on_it() {
        assert!(on_sprite(0.0) && on_sprite(1.0) && on_sprite(1.0005));
        assert!(!on_sprite(1.5) && !on_sprite(-0.1) && !on_sprite(f64::NAN));
    }

    #[test]
    fn dimming_leaves_what_is_see_through() {
        assert_eq!(dimmed(0x80FF_8001, 0.5), 0x8080_4001);
        assert_eq!(dimmed(0xFFAB_CDEF, 1.0), 0xFFAB_CDEF);
    }
}
