//! Rotation indicators (`KineticEffectHandler.spawnRotationIndicators`,
//! `RotationIndicatorParticle`): two ticks after a player places a kinetic block, or after a source
//! that drives its own network changes speed level, twenty sparks of the speed level's colour
//! circle its axis, seen only through goggles.
//!
//! The server sends them as Create does (`sendParticles`), one at a time so each carries its data
//! in its velocity: the colour, the speed, the axis and the two radii. The client's provider reads
//! it from the spawn and turns the spark about its origin from its first tick on.

use super::super::server::ServerLevel;
use super::super::world::with_world;
use crate::glue::config;
use crate::platform::{ParticleProvider, Registrar};
use create_engine::Block;
use create_engine::gauge::SpeedLevel;
use create_engine::kinetics::Axis;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

/// The particle type's name: Create's.
pub const NAME: &str = "create:rotation_indicator";

thread_local! {
    /// Blocks whose indicators are due, by level, with the ticks left (`particleSpawnCountdown`).
    static DUE: RefCell<Vec<(usize, [i32; 3], u8)>> = const { RefCell::new(Vec::new()) };
}

/// The client's animation clock (`AnimationTickHolder.getTicks`) and whether its player wears
/// goggles, for the provider, which has no host.
static TICKS: AtomicI64 = AtomicI64::new(0);
static GOGGLES: AtomicBool = AtomicBool::new(false);

pub(in crate::glue) static TYPE: std::sync::OnceLock<crate::platform::ParticleType<()>> =
    std::sync::OnceLock::new();

pub(super) fn register(r: &mut dyn Registrar) {
    let ty = crate::glue::particle_type(r, NAME);
    let _ = TYPE.set(ty);
}

/// `queueRotationIndicators`: the block at `pos` shows its indicators in two ticks.
pub(super) fn queue(dim: usize, pos: [i32; 3]) {
    DUE.with_borrow_mut(|d| {
        if !d.iter().any(|(dd, p, _)| *dd == dim && *p == pos) {
            d.push((dim, pos, 2));
        }
    });
}

/// `KineticEffectHandler.tick` on the server: indicators whose countdown ran out.
pub(super) fn level_tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let due: Vec<[i32; 3]> = DUE.with_borrow_mut(|d| {
        if d.is_empty() {
            return Vec::new();
        }
        let mut due = Vec::new();
        d.retain_mut(|(dd, pos, left)| {
            if *dd != dim {
                return true;
            }
            *left -= 1;
            if *left == 0 {
                due.push(*pos);
            }
            *left > 0
        });
        due
    });
    for pos in due {
        spawn(lv, pos);
    }
}

/// `KineticBlock.getParticleInitialRadius` and `getParticleTargetRadius`.
pub(in crate::glue) fn radii(block: Block) -> (f32, f32) {
    match block {
        Block::Shaft | Block::PoweredShaft => (0.125, 0.35),
        Block::GantryShaft => (0.25, 0.35),
        Block::Cogwheel => (0.75, 0.65),
        Block::LargeCogwheel => (1.0, 1.125),
        Block::MechanicalMixer | Block::MechanicalCrafter => (0.75, 0.85),
        Block::WaterWheel | Block::CrushingWheel => (1.0, 1.125),
        Block::LargeWaterWheel => (2.25, 2.5),
        Block::Flywheel => (1.75, 2.0),
        _ => (0.75, 0.65),
    }
}

/// A radius a spark can carry ([`encode`]), 0 for one that is no number.
fn within(radius: f32) -> f32 {
    if radius.is_finite() {
        radius.clamp(0.0, 32.0)
    } else {
        0.0
    }
}

/// `spawnRotationIndicators`: twenty sparks at the block's centre, none while it stands still.
fn spawn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some(ty) = TYPE.get() else {
        return;
    };
    let dim = lv.dim;
    // Another mod's part says its own radii (`KineticBlock`'s, unless it changed them).
    let own = super::super::addon_parts::described(&*lv.host, lv.level, pos);
    let own = own.map_or([0.75, 0.65], |p| p.indicator_radii.map(within));
    let Some((speed, axis, (r1, r2))) = with_world(|w| {
        let k = &w.dims[dim].kinetics;
        let speed = k.speed(pos)?;
        let (axis, radii) = match w.state_at(dim, pos).and_then(|s| w.table.get(s)) {
            Some((block, info)) => {
                let axis = create_engine::parts::parts(block, info, &Default::default())?.axis;
                (axis, radii(block))
            }
            None => (k.part(pos)?.axis, own.into()),
        };
        Some((speed, axis, radii))
    })
    .flatten() else {
        return;
    };
    if speed == 0.0 {
        return;
    }
    let level = SpeedLevel::of(speed, &config::rules());
    let particle_speed = level.particle_speed() * speed.signum() as i32;
    let data = encode(level.color(), particle_speed, axis, r1, r2);
    let center = pos.map(|v| f64::from(v) + 0.5);
    let options = ty.options(());
    for _ in 0..20 {
        // One particle, its velocity the "spread" times the speed (vanilla's count 0).
        let _ = lv
            .level
            .send_particles(&mut *lv.host, &options, None, center, data, 1.0, 0);
    }
}

/// The data a spark carries in its velocity: its colour, and its speed, axis and radii (each
/// radius in fortieths), as whole numbers a float holds exactly.
fn encode(color: u32, speed: i32, axis: Axis, r1: f32, r2: f32) -> [f64; 3] {
    let axis = match axis {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    };
    let r = |v: f32| (v * 40.0).round() as i64;
    [
        f64::from(color),
        ((i64::from(speed) + 64) + 128 * axis + 512 * r(r1)) as f64,
        r(r2) as f64,
    ]
}

/// The data of a spark in a scene on a screen, which shows without goggles and goes by its own age: its second
/// radius is below 0.
pub(in crate::glue) fn encode_in_scene(
    color: u32,
    speed: i32,
    axis: Axis,
    r1: f32,
    r2: f32,
) -> [f64; 3] {
    encode(color, speed, axis, r1, -r2)
}

/// A spark's data: colour, speed, axis, radii.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spark {
    in_scene: bool,
    color: u32,
    speed: i32,
    axis: Axis,
    r1: f64,
    r2: f64,
}

fn decode(v: [f64; 3]) -> Spark {
    let color = v[0].max(0.0) as u32 & 0xFF_FFFF;
    let packed = v[1].max(0.0) as i64;
    let axis = match (packed / 128) % 4 {
        0 => Axis::X,
        1 => Axis::Y,
        _ => Axis::Z,
    };
    Spark {
        color,
        speed: (packed % 128) as i32 - 64,
        axis,
        r1: (packed / 512) as f64 / 40.0,
        r2: v[2].abs() / 40.0,
        in_scene: v[2] < 0.0,
    }
}

/// The client's tick: the animation clock moves on, and goggles are worn or not.
pub(super) fn client_tick(goggles: bool) {
    TICKS.fetch_add(1, Ordering::Relaxed);
    GOGGLES.store(goggles, Ordering::Relaxed);
}

/// Catnip's `VecHelper.rotate`.
fn rotate(v: [f64; 3], deg: f64, axis: Axis) -> [f64; 3] {
    let a = (deg / 180.0 * std::f64::consts::PI) as f32;
    let (sin, cos) = (f64::from(a.sin()), f64::from(a.cos()));
    let [x, y, z] = v;
    match axis {
        Axis::X => [x, y * cos - z * sin, z * cos + y * sin],
        Axis::Y => [x * cos + z * sin, y, z * cos - x * sin],
        Axis::Z => [x * cos - y * sin, y * cos + x * sin, z],
    }
}

/// `RotationIndicatorParticle`: it takes its data from its spawn's velocity, and on its first
/// tick stays only for a player wearing goggles; each tick it stands on its circle, the circle
/// closing from its first radius to its second, and fades in its second half
/// (`SimpleAnimatedParticle`).
pub struct Indicator;

impl ParticleProvider for Indicator {
    fn create_particle(
        &self,
        spawn: &mut crate::platform::ParticleSpawn<'_, ()>,
        _particle: &mut dyn crate::platform::ParticleTickView,
    ) -> Option<Box<dyn crate::platform::CustomParticle>> {
        Some(Box::new(Instance {
            spark: decode(spawn.velocity),
            placed: None,
        }))
    }
}

/// A spark where it stands: the origin it circles and what it carries.
#[derive(Clone, Copy)]
struct Placed {
    origin: [f64; 3],
    spark: Spark,
}

/// One live indicator: `placed` is empty until its first tick.
struct Instance {
    spark: Spark,
    placed: Option<Placed>,
}

impl crate::platform::CustomParticle for Instance {
    fn tick(
        &mut self,
        p: &mut dyn crate::platform::ParticleTickView,
        _level: &dyn crate::platform::ParticleLevelView,
    ) {
        let Placed { origin, spark: s } = match self.placed {
            Some(placed) => placed,
            None => {
                if !self.spark.in_scene && !GOGGLES.load(Ordering::Relaxed) {
                    p.remove();
                    return;
                }
                let s = self.spark;
                // `lifeSpan + random.nextInt(32)`: the spawn's random size picks the 32.
                let random = p.size().to_bits() % 32;
                p.set_lifetime(if s.in_scene { 20 } else { 10 } + random as i32);
                p.set_size(p.size() * 0.75);
                let white = create_engine::gauge::mix_colors(s.color, 0xFF_FFFF, 0.5);
                p.set_rgba([
                    ((white >> 16) & 0xFF) as f32 / 255.0,
                    ((white >> 8) & 0xFF) as f32 / 255.0,
                    (white & 0xFF) as f32 / 255.0,
                    1.0,
                ]);
                p.set_velocity([0.0; 3]);
                let placed = Placed {
                    origin: p.position(),
                    spark: s,
                };
                self.placed = Some(placed);
                placed
            }
        };
        if !p.advance_age() {
            return;
        }
        let (age, lifetime_ticks) = (p.age(), p.lifetime());
        let age_f = f64::from(age);
        let lifetime = f64::from(lifetime_ticks.max(1));
        // `radius += (radius2 - radius) * .1` after each move, from radius1.
        let radius = s.r2 + (s.r1 - s.r2) * 0.9f64.powi(age - 1);
        let time = match s.in_scene {
            true => age_f,
            false => TICKS.load(Ordering::Relaxed) as f64,
        };
        let speed = f64::from(s.speed);
        let mut angle = (time * speed) % 360.0 - speed / 2.0 * age_f * (age_f / lifetime);
        if s.speed < 0 && s.axis == Axis::Y {
            angle += 180.0;
        }
        let offset = if s.axis == Axis::Y {
            [radius, 0.0, 0.0]
        } else {
            [0.0, radius, 0.0]
        };
        let r = rotate(offset, angle, s.axis);
        p.set_previous_position(p.position());
        p.set_position([origin[0] + r[0], origin[1] + r[1], origin[2] + r[2]]);
        // `setSpriteFromAge` over the eight glitter sprites.
        p.set_sprite_index((age * 7 / lifetime_ticks.max(1)).clamp(0, 7) as usize);
        let half = lifetime_ticks / 2;
        if age > half {
            let mut rgba = p.rgba();
            rgba[3] = 1.0 - (age - half) as f32 / lifetime_ticks as f32;
            // `setFadeColor`: a fifth of the way to the level's colour each tick.
            let fade = [16, 8, 0].map(|sh| ((s.color >> sh) & 0xFF) as f32 / 255.0);
            for (c, f) in rgba.iter_mut().zip(fade) {
                *c += (f - *c) * 0.2;
            }
            p.set_rgba(rgba);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spark_keeps_its_data() {
        let v = encode(0xFF55FF, -30, Axis::Y, 2.25, 2.5);
        let s = decode(v);
        assert_eq!(
            s,
            Spark {
                color: 0xFF55FF,
                speed: -30,
                axis: Axis::Y,
                r1: 2.25,
                r2: 2.5,
                in_scene: false
            }
        );
        assert!(
            v.iter().all(|c| f64::from(*c as f32) == *c),
            "floats carry it"
        );
        assert_eq!(decode(v), s);
        // The widest an addon's part may ask for.
        let wide = [f32::INFINITY, 1000.0, -1.0, 32.0].map(within);
        assert_eq!(wide, [0.0, 32.0, 0.0, 32.0]);
        let v = encode(0xFF55FF, 30, Axis::Z, 32.0, 32.0);
        assert!(v.iter().all(|c| f64::from(*c as f32) == *c));
        assert_eq!((decode(v).r1, decode(v).r2), (32.0, 32.0));
    }

    /// `KineticBlock.getParticleInitialRadius` and `getParticleTargetRadius` of an addon's part.
    #[test]
    fn an_addon_s_part_sparks_at_its_own_radii() {
        use crate::api::kinetics::{Axis, KineticPart, register_part};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::sources::indicators::tests::an_addon_s_part_sparks_at_its_own_radii",
            || {
                const STATES: [(&str, u16); 2] = [("test:wide", 0), ("test:plain", 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &STATES, |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    if TYPE.get().is_none() {
                        register(r);
                    }
                    let parts: [crate::api::kinetics::PartFn; 2] = [
                        |_| Some(KineticPart::shaft(Axis::Y).with_indicator_radii(1.5, 0.25)),
                        |_| Some(KineticPart::shaft(Axis::Y)),
                    ];
                    for ((id, _), part) in STATES.into_iter().zip(parts) {
                        r.block_key(id);
                        let kind = r.block_entity_type(id).blocks(&[id]).build();
                        register_part(r, id, &kind, part).unwrap();
                    }
                });
                crate::glue::world::with_test_world(world, || {
                    for (x, (id, _)) in STATES.into_iter().enumerate() {
                        let pos = [2 * x as i32, 64, 0];
                        s.place(pos, id);
                        with_world(|w| {
                            let part = KineticPart::shaft(Axis::Y).generating(16.0, 8.0);
                            let part = crate::api::kinetics::engine_part(part);
                            w.dims[0].kinetics.set(pos, part);
                            w.dims[0].kinetics.solve(&mut Vec::new());
                        });
                        spawn(&mut s.level(), pos);
                    }
                });
                assert_eq!(s.spreads.len(), 40);
                let radii = |at: usize| {
                    let spark = decode(s.spreads[at]);
                    (spark.r1, spark.r2)
                };
                assert_eq!((radii(0), radii(20)), ((1.5, 0.25), (0.75, 0.65)));
            },
        );
    }
}
