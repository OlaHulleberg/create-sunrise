//! The cubes a carriage throws off as it goes through a portal
//! (`CarriageContraptionEntity.spawnPortalParticles`, `CubeParticle`).

use super::geometry::{length, sub, unit};
use crate::bezier::Vec3;
use crate::track::TrackShape;

/// `CubeParticleData`'s colour.
pub const PORTAL_CUBE_COLOUR: [f32; 3] = [0.25, 0.0, 0.5];

/// The node the track of `shape` at `pos` leads into its portal by (`DimensionalCarriageEntity.pivot`),
/// and whether that is along x.
pub fn portal_node(pos: [i32; 3], shape: TrackShape) -> Option<(Vec3, bool)> {
    let [x, y, z] = pos.map(f64::from);
    Some(match shape {
        TrackShape::Te => ([x + 1.0, y, z + 0.5], true),
        TrackShape::Tw => ([x, y, z + 0.5], true),
        TrackShape::Ts => ([x + 0.5, y, z + 1.0], false),
        TrackShape::Tn => ([x + 0.5, y, z], false),
        _ => return None,
    })
}

/// Where cubes come from this tick and how they fly: of the carriage's blocks at the portal's seam,
/// their middles in `seam`, as it moves `speed` a tick through the portal at `node`.
pub fn portal_cubes(
    (node, along_x): (Vec3, bool),
    seam: &[Vec3],
    speed: f64,
    random: &mut dyn FnMut() -> f32,
) -> Vec<(Vec3, Vec3)> {
    let size = (seam.len() as f64 * (4.0 - speed * 4.0).clamp(0.0, 4.0)) as u32;
    let level = seam.iter().map(|s| s[1]).sum::<f64>() / seam.len().max(1) as f64;
    let emitter = [node[0], level, node[2]];
    let mut cubes = Vec::new();
    for s in seam {
        if size != 0 && random() * size as f32 >= 1.0 {
            continue;
        }
        let at = if along_x {
            [node[0], s[1], s[2]]
        } else {
            [s[0], s[1], node[2]]
        };
        let out = sub(at, emitter);
        let out = if length(out) < 1.0e-4 {
            [0.0; 3]
        } else {
            unit(out).map(|v| v * 0.325)
        };
        let (sin, cos) = f64::from(random() * 360.0).to_radians().sin_cos();
        let turned = if along_x {
            let [x, y, z] = out;
            [x, y * cos - z * sin, z * cos + y * sin]
        } else {
            let [x, y, z] = out;
            [x * cos - y * sin, y * cos + x * sin, z]
        };
        cubes.push((
            at,
            turned.map(|v| v + f64::from(random() - 0.5) * 2.0 * 0.25),
        ));
    }
    cubes
}

/// A cube's half width and its ticks (`averageAge(4)`), from two numbers of 0..1.
pub fn portal_cube(size: f32, age: f64) -> (f32, i32) {
    let scale = 0.65 + (size - 0.5) * 0.25;
    (scale, (4.0 + (age * 2.0 - 1.0) * 8.0) as i32)
}

/// What is left of a cube's width at `age`, the partial tick in it, of `lifetime`.
pub fn portal_cube_shrunk(age: f32, lifetime: i32) -> f32 {
    let lifetime = lifetime as f32;
    if lifetime <= 0.0 {
        return 0.0;
    }
    1.0 - (age.clamp(0.0, lifetime) / lifetime).powi(3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::processing::Rng;

    #[test]
    fn cubes_come_out_of_the_portal_where_the_carriage_goes_into_it() {
        let portal = portal_node([40, 64, 0], TrackShape::Te).unwrap();
        assert_eq!(portal, ([41.0, 64.0, 0.5], true));
        assert_eq!(portal_node([40, 64, 0], TrackShape::Xo), None);
        // Three blocks in a row and one above, the cut a little before the portal.
        let seam = [
            [40.5, 65.5, -0.5],
            [40.5, 65.5, 0.5],
            [40.5, 65.5, 1.5],
            [40.5, 66.5, 0.5],
        ];
        let mut rng = Rng::new(7);
        let mut thrown = |speed: f64, ticks: usize| -> Vec<(Vec3, Vec3)> {
            (0..ticks)
                .flat_map(|_| portal_cubes(portal, &seam, speed, &mut || rng.next_float()))
                .collect()
        };
        assert_eq!(thrown(1.0, 10).len(), 40);
        let slow = thrown(0.0, 1000);
        assert!((150..350).contains(&slow.len()), "{}", slow.len());
        for (at, motion) in slow {
            assert!(at[0] == 41.0 && seam.iter().any(|s| s[1..] == at[1..]));
            assert!(motion[0].abs() <= 0.25, "{motion:?}");
            assert!(length(motion) <= 0.325 + 0.25 * 3.0_f64.sqrt() + 1e-6);
        }
        assert!(portal_cubes(portal, &[], 0.5, &mut || 0.0).is_empty());
    }

    #[test]
    fn a_cube_shrinks_to_nothing() {
        assert_eq!(portal_cube(0.5, 0.5), (0.65, 4));
        assert_eq!(portal_cube(0.0, 0.0).1, -4);
        let left = [0.0, 2.0, 4.0, 5.0].map(|age| portal_cube_shrunk(age, 4));
        assert_eq!(left, [1.0, 0.875, 0.0, 0.0]);
        assert_eq!(portal_cube_shrunk(0.0, -3), 0.0);
    }
}
