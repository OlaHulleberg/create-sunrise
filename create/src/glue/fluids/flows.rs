//! Client rendering and publication of the engine-owned pipe connections.

use super::super::server::ServerLevel;
use super::super::world::with_world;
use crate::platform::{
    BlockEntityDrawContext, ClientHost, Identifier, ModelRef, ParticleKey, ParticleOptions,
    Registrar, Tag, TerrainModelOptions, TerrainShade, TerrainUvShift,
};
use create_engine::fluids::transport::Source;
use create_engine::kinetics::Dir;
use create_engine::tank::{Codes, Fluid};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::OnceLock;

/// Client flow samples: side (`Dir::ALL` index), fluid (`tank::Codes`, with
/// potion keys in `FLOW_FLUIDS`), inbound/open-end flags, publication time,
/// negative current progress divided by speed, speed bits, and an optional end
/// time. Each sample comes from the live connection; the client interpolates
/// its stored progress between publications.
pub const FLOW: &str = "Flow";

/// The key of the potions' keys beside `FLOW` (`super::fluid_keys`).
pub const FLOW_FLUIDS: &str = "Flow_fluids";

/// Ints per flow in `FLOW`.
const PER_FLOW: usize = 7;

type At = (usize, [i32; 3]);
type Published = Vec<(Dir, create_engine::fluids::transport::SavedConnection)>;
thread_local! {
    static SHOWN: RefCell<HashMap<At,Published>> = RefCell::new(HashMap::new());
}
pub(super) fn reset() {
    SHOWN.with_borrow_mut(HashMap::clear);
}
pub(super) fn forget(dim: usize, pos: [i32; 3]) {
    SHOWN.with_borrow_mut(|s| {
        s.remove(&(dim, pos));
    });
}
pub(super) fn forget_column(dim: usize, chunk: [i32; 2]) {
    SHOWN.with_borrow_mut(|s| {
        s.retain(|(d, p), _| *d != dim || (p[0] >> 4, p[2] >> 4) != (chunk[0], chunk[1]))
    });
}
pub(super) fn has_flow(dim: usize, pos: [i32; 3]) -> bool {
    with_world(|w| {
        w.dims[dim]
            .fluid_transport
            .pipes
            .get(&pos)
            .is_some_and(|p| p.interfaces.iter().any(|(_, c)| c.flow.is_some()))
    })
    .unwrap_or(false)
}
pub(super) fn provided(dim: usize, pos: [i32; 3], _now: i64) -> Vec<(Dir, Fluid)> {
    with_world(|w| {
        w.dims[dim].fluid_transport.pipes.get(&pos).map(|p| {
            p.interfaces
                .iter()
                .filter_map(|(d, c)| c.provided_fluid(true).map(|f| (*d, f)))
                .collect()
        })
    })
    .flatten()
    .unwrap_or_default()
}
pub(super) fn send(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let now = lv.game_time();
    let records = with_world(|w| {
        w.dims[dim]
            .fluid_transport
            .pipes
            .iter()
            .map(|(p, b)| (*p, b.clone()))
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    for (pos, b) in records {
        let saved = b.write();
        if SHOWN.with_borrow(|s| s.get(&(dim, pos)).is_some_and(|old| *old == saved)) {
            continue;
        }
        let mut v = Vec::new();
        let mut codes = Codes::default();
        for (d, c) in &b.interfaces {
            let Some(f) = c.flow else {
                continue;
            };
            let speed = create_engine::fluids::flow_speed(c.pressure()[usize::from(!f.inbound)]);
            v.extend([
                d.index(),
                codes.code(Some(f.fluid)),
                i32::from(f.inbound) | (i32::from(matches!(c.source, Some(Source::Open(_)))) << 1),
                now as i32,
                (-f.progress / speed).to_bits() as i32,
                speed.to_bits() as i32,
                i32::MAX,
            ]);
        }
        let Some(entity) = super::shown_entity(lv, pos) else {
            continue;
        };
        let mut data = super::connections::encode(&b, super::shown_keys);
        data.insert(FLOW.into(), Tag::IntArray(v.clone()));
        data.insert(FLOW_FLUIDS.into(), super::shown_keys(&codes));
        let _ = entity.merge_data(&mut *lv.host, data);
        SHOWN.with_borrow_mut(|s| {
            s.insert((dim, pos), saved);
        });
    }
}

/// A flow as a client reads it from its pipe's block entity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shown {
    side: Dir,
    fluid: Fluid,
    inbound: bool,
    open: bool,
    /// The game time it starts.
    from: f64,
    speed: f32,
    /// The game time it goes.
    to: Option<i64>,
}

impl Shown {
    /// How far it is at game time `now` (with the partial tick); none before it starts or
    /// once it is gone.
    fn progress(&self, now: f64) -> Option<f32> {
        if now < self.from || self.to.is_some_and(|t| now >= t as f64) {
            return None;
        }
        Some((((now - self.from) * f64::from(self.speed)) as f32).clamp(0.0, 1.0))
    }
}

pub(super) fn shown(nbt: &crate::platform::Compound) -> Vec<Shown> {
    let Some(Tag::IntArray(v)) = nbt.get(&FLOW.into()) else {
        return Vec::new();
    };
    let keys = super::fluid_keys(nbt, FLOW);
    v.as_chunks::<PER_FLOW>()
        .0
        .iter()
        .filter_map(|c| {
            let side = Dir::from_index(c[0].clamp(0, 5))?;
            let fluid = Codes::fluid(&keys, c[1])?;
            let speed = f32::from_bits(c[5] as u32);
            let start = f32::from_bits(c[4] as u32);
            if !(speed.is_finite() && speed > 0.0 && start.is_finite()) {
                return None;
            }
            Some(Shown {
                side,
                fluid,
                inbound: c[2] & 1 != 0,
                open: c[2] & 2 != 0,
                from: f64::from(c[3]) + f64::from(start),
                speed,
                to: (c[6] != i32::MAX).then_some(i64::from(c[6])),
            })
        })
        .collect()
}

thread_local! {
    /// The client level's game time at its last tick.
    static CLIENT_NOW: Cell<i64> = const { Cell::new(0) };
}

/// The client's tick: the time its pipes' flows are measured by.
pub(super) fn client_tick(host: &dyn ClientHost) {
    if let Some(t) = host.level(host.dimension()).and_then(|l| l.game_time(host)) {
        CLIENT_NOW.set(t);
    }
}

/// Whether a pipe's flows move this frame: one growing or yet to start or go.
pub(super) fn animated(entity: crate::platform::BlockEntityDataView<'_>) -> bool {
    let now = CLIENT_NOW.get() as f64;
    shown(entity.nbt()).iter().any(|s| {
        let grown = s.from + 1.0 / f64::from(s.speed);
        now <= grown + 1.0 || s.to.is_some()
    })
}

/// `GlassPipeVisual`: the stream in a glass pipe, each flow from the side it comes in by to the
/// middle, or from the middle out, as far as it got. Another mod's fluid, whose flowing sprite the
/// API doesn't name, is a box of its still one, two whole halves along the axis drawn as one.
pub(super) fn draw(event: &mut crate::glue::Submit<'_>) {
    let flows = shown(event.entity.nbt());
    if flows.is_empty() {
        return;
    }
    let now = event.draw.game_time() as f64 + f64::from(event.draw.partial());
    let drawn: Vec<(Shown, f32)> = flows
        .iter()
        .filter_map(|s| s.progress(now).filter(|p| *p > 0.0).map(|p| (*s, p)))
        .collect();
    let r = 3.0 / 16.0;
    let mut done = 0u8;
    for (s, p) in &drawn {
        if done & s.side.bit() != 0 {
            continue;
        }
        // Its end shows while it still runs, and where nothing takes it on.
        let on = drawn.iter().any(|(o, _)| o.side == s.side.opposite());
        let ends = *p < 1.0 || if s.inbound { !on } else { s.open };
        if draw_stream(&mut *event.draw, s, *p, ends) {
            continue;
        }
        let i = axis_index(s.side);
        let (mut min, mut max) = ([0.5 - r; 3], [0.5 + r; 3]);
        // Its whole other half: one box through the pipe.
        let other = drawn
            .iter()
            .find(|(o, q)| o.side == s.side.opposite() && *q >= 1.0 && o.fluid == s.fluid);
        if *p >= 1.0 && other.is_some() {
            min[i] = 0.0;
            max[i] = 1.0;
            done |= s.side.bit() | s.side.opposite().bit();
        } else {
            let face = if s.side.offset()[i] > 0 { 1.0 } else { 0.0 };
            let length = 0.5 * p;
            // Inbound grows from the face in, outward from the middle out.
            let (a, b) = if s.inbound {
                (face, face + (0.5 - face) * 2.0 * length)
            } else {
                (0.5, 0.5 + (face - 0.5) * 2.0 * length)
            };
            min[i] = a.min(b);
            max[i] = a.max(b);
            done |= s.side.bit();
        }
        super::client::fluid_box(&mut *event.draw, s.fluid, 250, min, max);
    }
}

/// The models of a stream and of its end (`FluidMesh`), then milk's box; and the sprites the first
/// two are baked with.
pub(super) const MODELS: [&str; 3] = [
    "create:block/fluid_stream",
    "create:block/fluid_surface",
    "create:block/part_fluid_milk",
];
const BAKED: [&str; 2] = ["minecraft:block/water_flow", "minecraft:block/water_still"];

thread_local! {
    static BAKED_MODELS: Cell<[Option<ModelRef>; 3]> = const { Cell::new([None; 3]) };
}

pub(super) fn models_baked(host: &dyn ClientHost) {
    let model = |id| {
        let id = Identifier::parse(id).ok()?;
        host.render_assets().model(&id).ok()
    };
    BAKED_MODELS.set(MODELS.map(model));
}

/// A block of milk, which the game has no fluid for, as unshaded as the others' boxes. Whether it
/// drew.
pub(super) fn draw_milk(draw: &mut dyn BlockEntityDrawContext) -> bool {
    let options = TerrainModelOptions::default().with_shade(TerrainShade::Off);
    BAKED_MODELS.get()[2].is_some_and(|m| draw.terrain_model(m, options).is_ok())
}

/// The flow `s`, `progress` of its half along: lit as the pipe is, by its own light if that is more,
/// and not shaded by direction (`FluidMesh.material`). Whether it drew.
fn draw_stream(
    draw: &mut dyn BlockEntityDrawContext,
    s: &Shown,
    progress: f32,
    ends: bool,
) -> bool {
    let (Some(still), Some(flowing), [Some(stream_model), Some(surface_model), _]) = (
        still_sprite(s.fluid),
        flowing_sprite(s.fluid),
        BAKED_MODELS.get(),
    ) else {
        return false;
    };
    let stream = create_engine::pipe_stream::stream(s.side, s.inbound, progress);
    let options = TerrainModelOptions::default()
        .with_shade(TerrainShade::Off)
        .with_tint(tint(s.fluid));
    let light = draw.light();
    let glows = s.fluid.without_components() == Fluid::Lava;
    if glows {
        draw.set_light(light & 0xFF | 0xF000);
    }
    draw.push();
    if let Some((axis, degrees)) = stream.turn {
        draw.rotate_about(axis, degrees, [0.5; 3]);
    }
    draw.translate([0.0, stream.start, 0.0]);
    draw.push();
    draw.scale([1.0, stream.length, 1.0]);
    // Half the sprite a block along the pipe too.
    let shift = TerrainUvShift::new(
        BAKED[0],
        flowing,
        [1.0, stream.length * 0.5],
        [0.0, stream.start * 0.5],
    );
    let mut drew = draw
        .terrain_model(stream_model, options.with_uv_shift(shift))
        .is_ok();
    draw.pop();
    if ends {
        draw.translate([0.0, stream.length, 0.0]);
        let shift = TerrainUvShift::new(BAKED[1], still, [1.0; 2], [0.0; 2]);
        drew &= draw
            .terrain_model(surface_model, options.with_uv_shift(shift))
            .is_ok();
    }
    draw.pop();
    if glows {
        draw.set_light(light);
    }
    drew
}

fn axis_index(d: Dir) -> usize {
    match d.axis() {
        create_engine::kinetics::Axis::X => 0,
        create_engine::kinetics::Axis::Y => 1,
        create_engine::kinetics::Axis::Z => 2,
    }
}

/// The particle types the flows spawn.
struct Keys {
    item: ParticleKey,
    dripping_water: ParticleKey,
    dripping_lava: ParticleKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

pub(super) fn register(r: &mut dyn Registrar) {
    let _ = KEYS.set(Keys {
        item: r.particle_key("minecraft:item"),
        dripping_water: r.particle_key("minecraft:dripping_water"),
        dripping_lava: r.particle_key("minecraft:dripping_lava"),
    });
}

thread_local! {
    static RNG: RefCell<create_engine::processing::Rng> =
        RefCell::new(create_engine::processing::Rng::new(0xF10D));
}

fn random() -> f64 {
    RNG.with_borrow_mut(|r| f64::from(r.next_float()))
}

/// `PipeConnection.MAX_PARTICLE_RENDER_DISTANCE`.
const PARTICLE_DISTANCE: f64 = 20.0;
/// `PipeConnection.IDLE_PARTICLE_SPAWN_CHANCE`.
const IDLE_CHANCE: f64 = 1.0 / 1000.0;
/// `PipeConnection.RIM_RADIUS`.
const RIM_RADIUS: f64 = 1.0 / 4.0 + 1.0 / 64.0;

/// `IClientFluidTypeExtensions.getTintColor`, without its alpha.
fn tint(fluid: Fluid) -> u32 {
    match fluid {
        Fluid::Water => 0x3F_76E4,
        Fluid::Potion(p) => p.color(),
        _ => 0xFF_FFFF,
    }
}

/// `FluidFX.getFluidParticle`: `FluidStackParticle`, a crumb of the fluid's still sprite in
/// 0.8 times its tint (`multiplyColor`).
fn fluid_particle(keys: &Keys, fluid: Fluid) -> Option<ParticleOptions> {
    let tint = tint(fluid);
    let [r, g, b] = [16, 8, 0].map(|s| 0.8 * ((tint >> s) & 0xFF) as f32 / 255.0);
    let sprite = still_sprite(fluid)?;
    Some(ParticleOptions::item(keys.item, vec![sprite.into()]).with_color([r, g, b, 1.0]))
}

/// [`fluid_particle`] for the machines' particles (a mixer's, a spout's).
pub(crate) fn fluid_crumb(fluid: Fluid) -> Option<ParticleOptions> {
    fluid_particle(KEYS.get()?, fluid)
}

/// The fluid's still sprite (`IClientFluidTypeExtensions.getStillTexture`); none for another
/// mod's fluid, whose sprite the API doesn't name.
fn still_sprite(fluid: Fluid) -> Option<&'static str> {
    Some(match fluid.without_components() {
        Fluid::Water => "minecraft:block/water_still",
        Fluid::Lava => "minecraft:block/lava_still",
        Fluid::Honey => "create:fluid/honey_still",
        Fluid::Chocolate => "create:fluid/chocolate_still",
        Fluid::Milk => "create:fluid/milk_still",
        Fluid::Tea => "create:fluid/tea_still",
        Fluid::Potion(_) => "create:fluid/potion_still",
        Fluid::Other(_) => return None,
    })
}

/// The fluid's flowing sprite (`getFlowingTexture`), likewise.
fn flowing_sprite(fluid: Fluid) -> Option<&'static str> {
    Some(match fluid.without_components() {
        Fluid::Water => "minecraft:block/water_flow",
        Fluid::Lava => "minecraft:block/lava_flow",
        Fluid::Honey => "create:fluid/honey_flow",
        Fluid::Chocolate => "create:fluid/chocolate_flow",
        Fluid::Milk => "create:fluid/milk_flow",
        Fluid::Tea => "create:fluid/tea_flow",
        Fluid::Potion(_) => "create:fluid/potion_flow",
        Fluid::Other(_) => return None,
    })
}

/// `FluidFX.getDrippingParticle`: the game's dripping water or lava, else the fluid particle.
fn dripping_particle(keys: &Keys, fluid: Fluid) -> Option<ParticleOptions> {
    match fluid {
        Fluid::Water => Some(ParticleOptions::simple(keys.dripping_water)),
        Fluid::Lava => Some(ParticleOptions::simple(keys.dripping_lava)),
        f => fluid_particle(keys, f),
    }
}

/// A pipe's client tick (`tickFlowProgress` on the client): each flow there pours at an open end
/// or now and then drips on its rim (`spawnParticles`), and splashes on its rim the tick it
/// arrives (`spawnSplashOnRim`), within 20 blocks of the camera.
pub(super) fn client_pipe_tick(host: &mut dyn ClientHost, pos: [i32; 3], flows: Vec<Shown>) {
    if flows.is_empty() {
        return;
    }
    let Some(keys) = KEYS.get() else {
        return;
    };
    let center = pos.map(|c| f64::from(c) + 0.5);
    let near = host.camera().is_some_and(|c| {
        let d = [0, 1, 2].map(|i| c.position[i] - center[i]);
        (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() <= PARTICLE_DISTANCE
    });
    if !near {
        return;
    }
    let now = CLIENT_NOW.get() as f64;
    for s in flows {
        if s.progress(now).is_none() {
            continue;
        }
        let arrived = now - 1.0 < s.from;
        if s.open {
            if let Some(o) = fluid_particle(keys, s.fluid) {
                pour(host, &o, center, s.side, s.inbound);
            }
            continue;
        }
        if (arrived || random() < IDLE_CHANCE)
            && let Some(o) = dripping_particle(keys, s.fluid)
        {
            rim(host, &o, center, s.side);
        }
    }
}

/// `FluidFX.spawnRimParticles`, one: somewhere on the rim of `side`, drifting out.
fn rim(host: &mut dyn ClientHost, o: &ParticleOptions, center: [f64; 3], side: Dir) {
    let dir = side.offset().map(f64::from);
    // `offsetRandomly(ZERO, r, 1).normalize()`, clamped to the rim, on the side's plane.
    let mut v = [0.0; 3].map(|_: f64| (random() - 0.5) * 2.0);
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-9);
    let out = 0.45 + random() / 16.0;
    for i in 0..3 {
        let c = (v[i] / len).clamp(-RIM_RADIUS, RIM_RADIUS);
        v[i] = if dir[i] != 0.0 { 0.0 } else { c } + dir[i] * out;
    }
    let m = v.map(|c| c * 0.05);
    let at = [
        center[0] + v[0],
        center[1] + v[1] - 1.0 / 16.0,
        center[2] + v[2],
    ];
    host.add_particle(o, at, m);
}

/// `FluidFX.spawnPouringLiquid`, one: a drop leaving the rim of the open `side`, or flying back
/// into the pipe when it is drawn in (`inbound`).
fn pour(
    host: &mut dyn ClientHost,
    o: &ParticleOptions,
    center: [f64; 3],
    side: Dir,
    inbound: bool,
) {
    let dir = side.offset().map(f64::from);
    // `offsetRandomly(ZERO, r, RIM_RADIUS * .75)` across the side, then out to the rim.
    let across = RIM_RADIUS * 0.75;
    let mut v = [0.0; 3];
    for i in 0..3 {
        let a = (random() - 0.5) * 2.0 * across;
        v[i] = if dir[i] != 0.0 { 0.0 } else { a };
    }
    let out = 0.5 + random() / 4.0;
    for i in 0..3 {
        v[i] += dir[i] * out;
    }
    let mut m = v.map(|c| c / 4.0);
    let mut at = [0, 1, 2].map(|i| center[i] + v[i]);
    if inbound {
        at = [0, 1, 2].map(|i| at[i] + m[i]);
        m = [0, 1, 2].map(|i| (center[i] + dir[i] * 0.5 - at[i]) / 16.0);
    }
    at[1] -= 1.0 / 16.0;
    host.add_particle(o, at, m);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(from: f64, speed: f32, to: Option<i64>) -> Shown {
        Shown {
            side: Dir::East,
            fluid: Fluid::Water,
            inbound: true,
            open: false,
            from,
            speed,
            to,
        }
    }

    #[test]
    fn a_flow_grows_from_when_it_starts_and_is_gone_when_it_goes() {
        let s = shown(10.0, 0.25, Some(20));
        assert_eq!(s.progress(9.0), None);
        assert_eq!(s.progress(10.0), Some(0.0));
        assert_eq!(s.progress(12.0), Some(0.5));
        assert_eq!(s.progress(19.0), Some(1.0));
        assert_eq!(s.progress(20.0), None);
    }
}
