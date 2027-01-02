//! The cubes a carriage throws off as it goes through a portal
//! (`CarriageContraptionEntity.spawnPortalParticles`, `CubeParticle`).

use super::tracks::shape_of;
use crate::platform::{
    ClientHost, CustomParticle, ParticleBlend, ParticleExtractView, ParticleProvider,
    ParticleProviders, ParticleQuad, ParticleSpawn, ParticleTickView, ParticleType, ParticleView,
    QuadParticleRenderState, Registrar,
};
use create_engine::processing::Rng;
use create_engine::trains::{
    PORTAL_CUBE_COLOUR, portal_cube, portal_cube_shrunk, portal_cubes, portal_node,
};
use std::cell::RefCell;
use std::sync::OnceLock;

/// Its description is the mod's own: Create's `create:cube` names no texture.
const ID: &str = "create:portal_cube";

/// How far along its rails from where a carriage is cut off the portal's track is looked for.
const NEAR: i32 = 3;

/// `LightTexture.FULL_BRIGHT`.
const FULL_BRIGHT: u32 = 0x00F0_00F0;

static CUBE: OnceLock<ParticleType<()>> = OnceLock::new();

thread_local! {
    static RNG: RefCell<Rng> = RefCell::new(Rng::new(0xC0BE));
}

pub fn register(r: &mut dyn Registrar) {
    let _ = CUBE.set(crate::glue::particle_type(r, ID));
}

pub fn particle_providers(providers: &mut dyn ParticleProviders) {
    if let Some(&ty) = CUBE.get() {
        providers.register_sprite_set(ty, |_| Cube);
    }
}

/// A carriage cut off by a portal: the middles of its blocks at the seam, where its rails are there,
/// which way they go, and how far it moves in a tick.
pub struct Cut {
    pub seam: Vec<[f64; 3]>,
    pub rail: [f64; 3],
    pub along: [f64; 3],
    pub speed: f64,
}

/// The portal's track by `cut`, as `shape` tells each block's.
fn portal(
    cut: &Cut,
    shape: impl Fn([i32; 3]) -> Option<create_engine::track::TrackShape>,
) -> Option<([f64; 3], bool)> {
    (0..=NEAR).flat_map(|d| [d, -d]).find_map(|d| {
        let at = [0, 1, 2].map(|i| (cut.rail[i] + cut.along[i] * f64::from(d)).floor() as i32);
        portal_node(at, shape(at)?)
    })
}

/// A client tick's cubes.
pub fn tick(host: &mut dyn ClientHost) {
    let cuts = super::client::cuts();
    let (false, Some(ty)) = (cuts.is_empty(), CUBE.get()) else {
        return;
    };
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    for cut in cuts {
        let shape = |pos| shape_of(&*host, level.block_state(&*host, pos)?);
        let Some(portal) = portal(&cut, shape) else {
            continue;
        };
        let cubes = RNG.with_borrow_mut(|rng| {
            portal_cubes(portal, &cut.seam, cut.speed, &mut || rng.next_float())
        });
        for (at, motion) in cubes {
            host.add_particle(&ty.options(()), at, motion);
        }
    }
}

struct Cube;

impl ParticleProvider for Cube {
    fn create_particle(
        &self,
        spawn: &mut ParticleSpawn<'_, ()>,
        particle: &mut dyn ParticleTickView,
    ) -> Option<Box<dyn CustomParticle>> {
        let (size, lifetime) = portal_cube(spawn.random.next_float(), spawn.random.next_double());
        let [r, g, b] = PORTAL_CUBE_COLOUR;
        particle.set_velocity(spawn.velocity);
        particle.set_size(size);
        particle.set_lifetime(lifetime);
        particle.set_rgba([r, g, b, 1.0]);
        Some(Box::new(Cube))
    }
}

/// Each side's way out and the turn of a quad that faces it.
const SIDES: [([f32; 3], [f32; 4]); 6] = {
    const H: f32 = std::f32::consts::FRAC_1_SQRT_2;
    [
        ([0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]),
        ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0, 0.0]),
        ([1.0, 0.0, 0.0], [0.0, H, 0.0, H]),
        ([-1.0, 0.0, 0.0], [0.0, -H, 0.0, H]),
        ([0.0, 1.0, 0.0], [-H, 0.0, 0.0, H]),
        ([0.0, -1.0, 0.0], [H, 0.0, 0.0, H]),
    ]
};

impl CustomParticle for Cube {
    fn extract(
        &self,
        particle: &dyn ParticleView,
        view: &ParticleExtractView,
        output: &mut dyn QuadParticleRenderState,
    ) {
        let partial = view.partial_tick;
        let (was, now) = (particle.previous_position(), particle.position());
        let at: [f32; 3] = std::array::from_fn(|i| {
            (was[i] + (now[i] - was[i]) * f64::from(partial) - view.camera[i]) as f32
        });
        let age = particle.age() as f32 + partial;
        let half = particle.size() * portal_cube_shrunk(age, particle.lifetime());
        let color = (particle.rgba().iter().zip([16, 8, 0, 24]))
            .fold(0, |c, (v, shift)| c | ((v * 255.0) as u32) << shift);
        for (out, rotation) in SIDES {
            let mut side = ParticleQuad::default();
            side.layer = ParticleBlend::Translucent;
            side.center = std::array::from_fn(|i| at[i] + out[i] * half);
            side.rotation = rotation;
            side.half_size = half;
            // The middle of the round puff is all white.
            side.uv = [0.45, 0.45, 0.55, 0.55];
            side.color = color;
            side.light_coords = FULL_BRIGHT;
            output.add(side);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::track::TrackShape;

    #[test]
    fn the_portal_is_found_along_the_rails() {
        let cut = |x: f64, way: f64| Cut {
            seam: Vec::new(),
            rail: [x, 64.5, 0.5],
            along: [way, 0.0, 0.0],
            speed: 0.0,
        };
        let shape = |p: [i32; 3]| match p {
            [40, 64, 0] => Some(TrackShape::Te),
            [x, 64, 0] if x < 40 => Some(TrackShape::Xo),
            _ => None,
        };
        for (x, way) in [(39.2, 1.0), (41.9, 1.0), (40.5, -1.0), (38.4, -1.0)] {
            assert_eq!(
                portal(&cut(x, way), shape),
                Some(([41.0, 64.0, 0.5], true)),
                "{x}"
            );
        }
        assert!(portal(&cut(20.0, 1.0), shape).is_none());
    }

    /// Each side's quad lies across its way out: its corners are as far out as its middle.
    #[test]
    fn a_cubes_sides_close_it() {
        for (out, [x, y, z, w]) in SIDES {
            let turn = |v: [f32; 3]| {
                let t = [
                    2.0 * (y * v[2] - z * v[1]),
                    2.0 * (z * v[0] - x * v[2]),
                    2.0 * (x * v[1] - y * v[0]),
                ];
                [
                    v[0] + w * t[0] + y * t[2] - z * t[1],
                    v[1] + w * t[1] + z * t[0] - x * t[2],
                    v[2] + w * t[2] + x * t[1] - y * t[0],
                ]
            };
            let faces = turn([0.0, 0.0, 1.0]);
            assert!((0..3).all(|i| (faces[i] - out[i]).abs() < 1e-6), "{out:?}");
        }
    }
}
