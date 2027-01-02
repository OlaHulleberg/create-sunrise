//! Water in a scene, as the game draws it in the world: a surface that slopes to where it flows,
//! and sides where no water is beside it.

use super::Pos;

/// A face of water: its corners from the top left on, the texture's rectangle in sixteenths of it, and how
/// bright its side is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub flowing: bool,
    pub corners: [[f32; 3]; 4],
    pub uv: [f32; 4],
    pub shade: f32,
}

const IN: f32 = 0.001;
const SIDES: [([i32; 2], f32); 4] = [([0, -1], 0.8), ([1, 0], 0.6), ([0, 1], 0.8), ([-1, 0], 0.6)];

/// The faces of the water at `at`; `level` is the `level` of the water at a place.
pub fn faces(at: Pos, level: &dyn Fn(Pos) -> Option<u8>) -> Vec<Face> {
    let by = |x: i32, y: i32, z: i32| [at[0] + x, at[1] + y, at[2] + z];
    let Some(own) = height(at, level) else {
        return Vec::new();
    };
    let corner = |x: i32, z: i32| corner_height(own, [x, z], &|x, z| height(by(x, 0, z), level));
    // The corners clockwise from the north west, seen from above.
    let places = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0f32]];
    let high = [corner(-1, -1), corner(1, -1), corner(1, 1), corner(-1, 1)];
    let mut out = Vec::new();
    if level(by(0, 1, 0)).is_none() {
        let top: [[f32; 3]; 4] =
            std::array::from_fn(|i| [places[i][0], high[i] - IN, places[i][1]]);
        let flow = [[1, 0], [0, 1]].map(|[x, z]| {
            let beside = |s: i32| fall(level(by(x * s, 0, z * s)), level(at));
            beside(1) - beside(-1)
        });
        let flowing = flow != [0.0; 2];
        // The texture flows down; the corner it starts at is where the water comes from.
        let first = match flow {
            [x, z] if z.abs() >= x.abs() => usize::from(z < 0.0) * 2,
            [x, _] => 1 + usize::from(x > 0.0) * 2,
        };
        let uv = if flowing {
            [4.0, 4.0, 12.0, 12.0]
        } else {
            [0.0, 0.0, 16.0, 16.0]
        };
        out.push(Face {
            flowing,
            corners: [first, first + 3, first + 2, first + 1].map(|i| top[i % 4]),
            uv,
            shade: 1.0,
        });
    }
    if level(by(0, -1, 0)).is_none() {
        out.push(Face {
            flowing: false,
            corners: [3, 0, 1, 2].map(|i: usize| [places[i][0], IN, places[i][1]]),
            uv: [0.0, 0.0, 16.0, 16.0],
            shade: 0.5,
        });
    }
    for (i, ([x, z], shade)) in SIDES.into_iter().enumerate() {
        if level(by(x, 0, z)).is_some() {
            continue;
        }
        let (right, left) = (i, (i + 1) % 4);
        let point = |i: usize, y: f32| {
            let [px, pz] = places[i];
            let inward = |v: f32, to: i32| if to == 0 { v } else { v - to as f32 * IN };
            [inward(px, x), y, inward(pz, z)]
        };
        let top = high[left].max(high[right]);
        out.push(Face {
            flowing: true,
            corners: [
                point(left, high[left]),
                point(left, 0.0),
                point(right, 0.0),
                point(right, high[right]),
            ],
            uv: [0.0, (1.0 - top) * 8.0, 8.0, 8.0],
            shade,
        });
    }
    out
}

fn amount(level: u8) -> f32 {
    f32::from(if level >= 8 { 8 } else { 8 - level }) / 9.0
}

fn height(at: Pos, level: &dyn Fn(Pos) -> Option<u8>) -> Option<f32> {
    let own = level(at)?;
    let above = level([at[0], at[1] + 1, at[2]]);
    Some(if above.is_some() { 1.0 } else { amount(own) })
}

/// How much lower the water beside is, none for no water.
fn fall(beside: Option<u8>, own: Option<u8>) -> f32 {
    match (beside, own) {
        (Some(beside), Some(own)) => amount(own) - amount(beside),
        _ => 0.0,
    }
}

/// The height between four places, higher water counting more.
fn corner_height(own: f32, [x, z]: [i32; 2], height: &dyn Fn(i32, i32) -> Option<f32>) -> f32 {
    let sides = [height(x, 0), height(0, z)];
    if sides.iter().flatten().any(|h| *h >= 1.0) || own >= 1.0 {
        return 1.0;
    }
    let mut all = vec![Some(own), sides[0], sides[1]];
    if sides.iter().any(Option::is_some) {
        let far = height(x, z);
        if far.is_some_and(|h| h >= 1.0) {
            return 1.0;
        }
        all.push(far);
    }
    let weighed = all.into_iter().map(|h| h.unwrap_or(0.0));
    let (sum, count) = weighed.fold((0.0, 0.0), |(sum, count), h| {
        let weight = if h >= 0.8 { 10.0 } else { 1.0 };
        (sum + h * weight, count + weight)
    });
    sum / count
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A source, two steps of flow to the north, and the fall at its end.
    fn stream(at: Pos) -> Option<u8> {
        match at {
            [0, 1, 2] => Some(0),
            [0, 1, 1] => Some(1),
            [0, 1, 0] => Some(2),
            [0, 0, 0] => Some(8),
            _ => None,
        }
    }

    fn sides(at: Pos) -> usize {
        let upright = |f: &&Face| matches!(f.shade, 0.6 | 0.8);
        faces(at, &stream).iter().filter(upright).count()
    }

    #[test]
    fn water_has_no_face_between_itself() {
        assert_eq!(sides([0, 1, 1]), 2);
        assert_eq!(sides([0, 1, 2]), 3);
        assert_eq!(sides([0, 0, 0]), 4);
        assert_eq!(faces([0, 1, 1], &stream).len(), 4);
        // No surface under more water.
        assert_eq!(faces([0, 0, 0], &stream).len(), 5);
        assert!(faces([5, 0, 0], &stream).is_empty());
    }

    #[test]
    fn a_surface_slopes_down_the_stream() {
        let top = faces([0, 1, 1], &stream)[0];
        assert!(top.flowing);
        let y = |z: f32| top.corners.iter().find(|c| c[2] == z).unwrap()[1];
        assert!(y(1.0) > y(0.0));
        // The texture starts where the water comes from, in the south.
        assert_eq!((top.corners[0][2], top.corners[1][2]), (1.0, 0.0));
    }

    #[test]
    fn still_water_doesn_t_flow() {
        let alone = |at: Pos| (at == [0, 0, 0]).then_some(0);
        let top = faces([0, 0, 0], &alone)[0];
        assert!(!top.flowing);
        assert_eq!(top.uv, [0.0, 0.0, 16.0, 16.0]);
        // All around it is lower: eight ninths ten times, and nothing twice.
        assert!((top.corners[0][1] - (80.0 / 9.0 / 12.0 - IN)).abs() < 1e-6);
    }
}
