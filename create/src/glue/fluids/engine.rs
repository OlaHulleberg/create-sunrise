//! What clients draw of steam engines (`SteamEngineRenderer`): the piston, its linkage and the
//! connector on the powered shaft two blocks in front, moving with the shaft's turn; and once a
//! turn the steam it lets out (`SteamEngineBlockEntity.spawnParticles`, `client_tick`): a steam
//! jet and the boiler's hiss and steam sounds, at most four a side each two ticks (`SoundPool`).
//! A jet (`SteamJetParticle`) is drawn as Create's renderer draws it, four quads turned along
//! its motion, its frame by its age, through the glue's world pipeline (`render_jets`): as world
//! quads, full bright (no particle light) and not sorted among the other particles.

use super::super::pipelines::{self, Pose, STEAM_JET_FRAMES};
use super::super::server::ServerLevel;
use super::super::states;
use crate::platform::{ClientHost, Compound, Tag};
use create_engine::Block;
use create_engine::kinetics::{Axis, Dir};
use create_engine::parts::StateInfo;

pub(super) fn reset() {
    TOLD.with_borrow_mut(std::collections::HashMap::clear);
    STANDS.with_borrow_mut(std::collections::HashMap::clear);
}

/// The key of what drives a powered shaft (its engine's direction, its efficiency as `f32` bits and
/// the way the engine faces) in its block entity's data, for its clients' goggles
/// (`calculateAddedStressCapacity`) and for the engine that shows its piston on it (`enginePos`).
pub const STEAM: &str = "Steam";

/// A powered shaft's engine's direction, efficiency bits and facing, by level and position.
type Told = std::collections::HashMap<(usize, [i32; 3]), Shown>;
type Shown = (i8, u32, Option<Dir>);

thread_local! {
    /// What each powered shaft's clients were last told drives it.
    static TOLD: std::cell::RefCell<Told> = std::cell::RefCell::new(Told::new());
}

/// What drives the powered shaft whose block entity data is `data`, as its clients last heard.
pub fn shown_steam(data: &Compound) -> create_engine::steam::Output {
    match data.get(&STEAM.into()) {
        Some(Tag::IntArray(v)) if v.len() >= 2 => create_engine::steam::Output {
            direction: v[0] as i8,
            efficiency: crate::glue::f32_from_int_bits(v[1]),
        },
        _ => create_engine::steam::Output::default(),
    }
}

/// The key of how the shaft in front of an engine stands ([`stands`]) in the engine's block entity's
/// data. Its clients look at the shaft itself; the key only lets them keep what they drew of one
/// at rest, and draw it anew when the shaft comes, turns or goes.
pub const SHAFT_STANDS: &str = "ShaftStands";
const TURNS: i32 = 3;
const NONE: i32 = 4;

/// [`SHAFT_STANDS`] of an engine that moves on a shaft along an axis at a speed: at rest, the axis.
pub(super) fn stands(shaft: Option<(Axis, f32)>) -> i32 {
    match shaft {
        Some((axis, 0.0)) => axis as i32,
        Some(_) => TURNS,
        None => NONE,
    }
}

thread_local! {
    /// What the clients of each engine were last told of its shaft.
    static STANDS: std::cell::RefCell<std::collections::HashMap<(usize, [i32; 3]), i32>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Engines whose shaft came, went, stopped or set off tell their clients. One that stands on after
/// its tank went is looked at no more: it tells them to draw it anew each frame.
fn send_stands(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let changed: Vec<([i32; 3], i32)> = super::super::world::with_world(|w| {
        let boilers = w.dims[dim].boilers.values();
        let mut now: std::collections::HashMap<[i32; 3], i32> = boilers
            .flat_map(|b| &b.engines)
            .map(|engine| (*engine, stands(w.engine_shaft(dim, *engine))))
            .collect();
        STANDS.with_borrow_mut(|told| {
            for (_, p) in told.keys().filter(|(d, _)| *d == dim) {
                if !now.contains_key(p) && w.engine_at(dim, *p).is_some() {
                    now.insert(*p, TURNS);
                }
            }
            told.retain(|(d, p), _| *d != dim || now.contains_key(p));
            (now.into_iter())
                .filter(|(p, v)| told.get(&(dim, *p)) != Some(v))
                .collect()
        })
    })
    .unwrap_or_default();
    for (pos, v) in changed {
        let Some(entity) = super::shown_entity(lv, pos) else {
            continue;
        };
        STANDS.with_borrow_mut(|told| told.insert((dim, pos), v));
        let data = Compound::from([(SHAFT_STANDS.into(), Tag::Int(v))]);
        let _ = entity.merge_data(&mut *lv.host, data);
    }
}

/// Whether what a client draws of the engine at `pos` can be kept until its `data` changes: its
/// shaft is at rest or there is none, and the engine's own data tells so too. One off its tank may
/// have copied data, which nobody changes.
pub(crate) fn rests(
    host: &dyn ClientHost,
    pos: [i32; 3],
    info: &StateInfo,
    data: &Compound,
) -> bool {
    let Some(Tag::Int(told)) = data.get(&SHAFT_STANDS.into()) else {
        return false;
    };
    *told != TURNS
        && on_tank(host, pos, info)
        && *told == stands(shaft(host, pos, info).map(|s| (s.axis, s.speed)))
}

fn on_tank(host: &dyn ClientHost, pos: [i32; 3], info: &StateInfo) -> bool {
    let tank = || {
        let facing = create_engine::steam::connected_direction(info.face?, info.facing?);
        let o = facing.opposite().offset();
        let at = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
        let state = host.level(host.dimension())?.block_state(host, at)?;
        Some(super::super::client_state(host, state)?.0)
    };
    matches!(tank(), Some(Block::FluidTank | Block::CreativeFluidTank))
}

/// The way the engine that drives the powered shaft with `data` faces, once one does.
fn shown_engine(data: &Compound) -> Option<Dir> {
    match data.get(&STEAM.into()) {
        Some(Tag::IntArray(v)) => v.get(2).copied().and_then(Dir::from_index),
        _ => None,
    }
}

/// Powered shafts whose engine or its output changed tell their clients.
fn send_steam(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let changed: Vec<([i32; 3], Shown)> = super::super::world::with_world(|w| {
        let shafts: Vec<([i32; 3], [i32; 3])> = w.dims[dim]
            .shaft_engine
            .iter()
            .map(|(s, e)| (*s, *e))
            .collect();
        TOLD.with_borrow_mut(|told| {
            let mut out = Vec::new();
            for (s, engine) in shafts {
                let o = w.shaft_steam(dim, s);
                let faces = Dir::ALL
                    .into_iter()
                    .find(|d| create_engine::steam::shaft_pos(engine, *d) == s);
                let now = (o.direction, o.efficiency.to_bits(), faces);
                if told.insert((dim, s), now) != Some(now) {
                    out.push((s, now));
                }
            }
            told.retain(|(d, p), _| *d != dim || w.dims[dim].shaft_engine.contains_key(p));
            out
        })
    })
    .unwrap_or_default();
    for (pos, (direction, efficiency, faces)) in changed {
        let Some(entity) = super::shown_entity(lv, pos) else {
            continue;
        };
        let faces = faces.map_or(-1, Dir::index);
        let v = vec![i32::from(direction), efficiency as i32, faces];
        let data = Compound::from([(STEAM.into(), Tag::IntArray(v))]);
        let _ = entity.merge_data(&mut *lv.host, data);
    }
}

pub(super) fn tick(lv: &mut ServerLevel<'_>) {
    send_steam(lv);
    send_stands(lv);
    super::super::advancements::steam_engines(lv);
}

/// `SteamEngineBlockEntity.getShaft().hasSource()`: another source turns the shaft in front
/// of the engine at `pos` (its value box is then inactive).
pub(crate) fn engine_sourced(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    super::super::world::with_world(|w| !w.value_box_active(lv.dim, pos)) == Some(true)
}

/// The powered shaft an engine moves on (`getShaft`).
struct Shaft {
    facing: Dir,
    at: [i32; 3],
    axis: Axis,
    speed: f32,
}

/// The shaft of the engine at `pos`, looked for anew each time as Create does. None on a shaft
/// another engine drives (`canBePoweredBy`).
fn shaft(host: &dyn ClientHost, pos: [i32; 3], info: &StateInfo) -> Option<Shaft> {
    let facing = create_engine::steam::connected_direction(info.face?, info.facing?);
    let at = create_engine::steam::shaft_pos(pos, facing);
    let level = host.level(host.dimension())?;
    let (block, shaft) = super::super::client_state(host, level.block_state(host, at)?)?;
    if block != Block::PoweredShaft {
        return None;
    }
    let data = host.block_entity(level, at)?.data(host)?;
    if shown_engine(&data).is_some_and(|d| d != facing) {
        return None;
    }
    Some(Shaft {
        facing,
        at,
        axis: shaft.axis?,
        speed: super::super::kinetics::client_speeds(host, &data)[0],
    })
}

/// `AngleHelper.horizontalAngle`.
fn horizontal_angle(d: Dir) -> f32 {
    match d {
        Dir::South => 0.0,
        Dir::North => 180.0,
        Dir::West => -90.0,
        Dir::East => -270.0,
        _ => 0.0,
    }
}

/// `AngleHelper.verticalAngle`.
fn vertical_angle(d: Dir) -> f32 {
    match d {
        Dir::Up => -90.0,
        Dir::Down => 90.0,
        _ => 0.0,
    }
}

#[cfg(test)]
pub(super) fn shown_shaft_speed(
    host: &dyn ClientHost,
    pos: [i32; 3],
    info: &StateInfo,
) -> Option<f32> {
    shaft(host, pos, info).map(|s| s.speed)
}

pub(super) fn draw(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>, info: &StateInfo) {
    let Some(Shaft {
        facing,
        at,
        axis,
        speed,
    }) = shaft(host, event.pos, info)
    else {
        return;
    };
    // `getTargetAngle`: the shaft's turn (`getAngleForBe`).
    if axis == facing.axis() {
        return;
    }
    let draw = &mut *event.draw;
    let offset = create_engine::client::rotation_offset(Block::PoweredShaft, axis, at);
    let degrees = (draw.animation_time() as f32 * speed * 0.3 + offset) % 360.0;
    let mut angle = degrees.to_radians();
    if axis != Axis::Y && ((facing.axis() == Axis::X) ^ facing.positive()) {
        angle = -angle;
    }
    if axis == Axis::X && facing == Dir::Down {
        angle = -angle;
    }
    let roll90 = (facing.axis() != Axis::Y && axis == Axis::Y)
        || (facing.axis() == Axis::Y && axis == Axis::Z);
    let piston = 6.0 / 16.0 * angle.sin()
        - ((14.0f32 / 16.0).powi(2) - (6.0f32 / 16.0).powi(2) * angle.cos().powi(2)).sqrt();
    let distance = (piston - 6.0 / 16.0 * angle.sin()).abs();
    let sign = if angle.cos() >= 0.0 { 1.0 } else { -1.0 };
    let angle2 = (distance / (14.0 / 16.0)).clamp(-1.0, 1.0).acos() * sign;
    let c = [0.5; 3];
    let transformed = |draw: &mut dyn crate::platform::BlockEntityDrawContext| {
        draw.rotate_about([0.0, 1.0, 0.0], horizontal_angle(facing), c);
        draw.rotate_about([1.0, 0.0, 0.0], vertical_angle(facing) + 90.0, c);
        if roll90 {
            draw.rotate_about([0.0, 1.0, 0.0], -90.0, c);
        }
    };
    let part = |name: &str| states::partial(name);
    if let Some(p) = part("part_engine_piston") {
        draw.push();
        transformed(draw);
        draw.translate([0.0, piston + 20.0 / 16.0, 0.0]);
        crate::glue::states::draw_block(&mut *draw, p, &[("facing", "up")]);
        draw.pop();
    }
    if let Some(p) = part("part_engine_linkage") {
        draw.push();
        transformed(draw);
        draw.translate([0.0, 1.0 + piston + 20.0 / 16.0, 0.0]);
        draw.rotate_about(
            [1.0, 0.0, 0.0],
            angle2.to_degrees(),
            [0.0, 4.0 / 16.0, 8.0 / 16.0],
        );
        crate::glue::states::draw_block(&mut *draw, p, &[("facing", "up")]);
        draw.pop();
    }
    if let Some(p) = part("part_engine_connector") {
        draw.push();
        transformed(draw);
        draw.translate([0.0, 2.0, 0.0]);
        draw.rotate_about(
            [1.0, 0.0, 0.0],
            -(angle + std::f32::consts::FRAC_PI_2).to_degrees(),
            c,
        );
        crate::glue::states::draw_block(&mut *draw, p, &[("facing", "up")]);
        draw.pop();
    }
}

/// A client's steam engines (`SteamEngineBlockEntity.spawnParticles`): each engine's last
/// angle, and each boiler side's sounds waiting to be merged (`BoilerData.pools`: a
/// `SoundPool` of 4 at most every 2 ticks).
#[derive(Default)]
struct Client {
    angles: std::collections::HashMap<[i32; 3], f32>,
    pools: std::collections::HashMap<([i32; 3], Dir), Pool>,
    /// The game time the pools last ticked at, so they tick once a tick.
    pooled_at: i64,
    rng: Option<create_engine::processing::Rng>,
}

#[derive(Default)]
struct Pool {
    queued: Vec<([i32; 3], i32)>,
    ticks: u32,
}

thread_local! {
    static CLIENT: std::cell::RefCell<Client> = std::cell::RefCell::new(Client::default());
}

/// A steam jet (`SteamJetParticle`): where and when it was spawned, turned along its motion
/// and rolled at random.
struct Jet {
    at: [f64; 3],
    born: i64,
    yaw: f32,
    pitch: f32,
    roll: f32,
}

thread_local! {
    static JETS: std::cell::RefCell<Vec<Jet>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `SteamJetParticle`'s lifetime (`setLifetime(21)`), size (`quadSize`) and frames
/// (`particles/steam_jet.json`).
const JET_LIFETIME: i64 = 21;
const JET_SIZE: f64 = 0.375;

pub(super) fn register_client(_r: &mut dyn crate::platform::Registrar) {}

pub(super) fn reset_client() {
    CLIENT.with_borrow_mut(|c| *c = Client::default());
    JETS.with_borrow_mut(Vec::clear);
}

/// `level.addParticle(new SteamJetParticleData(1), at, motion)`: a jet starting now.
fn spawn_jet(host: &dyn ClientHost, at: [f64; 3], motion: [f32; 3]) {
    let Some(born) = host.level(host.dimension()).and_then(|l| l.game_time(host)) else {
        return;
    };
    let [dx, dy, dz] = motion;
    let roll = next_float() * std::f32::consts::PI;
    JETS.with_borrow_mut(|j| {
        j.push(Jet {
            at,
            born,
            yaw: dx.atan2(dz) - std::f32::consts::PI,
            pitch: dy.atan2((dx * dx + dz * dz).sqrt()) - std::f32::consts::FRAC_PI_2,
            roll,
        })
    });
}

/// `SteamJetParticle.render` for every live jet: four quads turned along the jet, each a
/// quarter turn about it from the last, the frame its age picks (`setSpriteFromAge`).
pub(super) fn render_jets(event: &mut crate::platform::SubmitCustomGeometryEvent<'_>) {
    let now = event.view.game_time;
    let mut quads: [Vec<_>; STEAM_JET_FRAMES] = std::array::from_fn(|_| Vec::new());
    JETS.with_borrow_mut(|jets| {
        jets.retain(|j| {
            let age = now - j.born;
            if !(0..JET_LIFETIME).contains(&age) {
                return age < 0;
            }
            let frame = age as usize * (STEAM_JET_FRAMES - 1) / JET_LIFETIME as usize;
            for i in 0..4 {
                let turn = 2.0 * j.roll + std::f32::consts::FRAC_PI_2 * i as f32;
                let pose = Pose::at(j.at)
                    .rotate([0.0, 1.0, 0.0], f64::from(j.yaw.to_degrees()), [0.0; 3])
                    .rotate([1.0, 0.0, 0.0], f64::from(j.pitch.to_degrees()), [0.0; 3])
                    .rotate([0.0, 1.0, 0.0], f64::from(turn.to_degrees()), [0.0; 3])
                    .scale([JET_SIZE; 3]);
                let c = |x: f64, y: f64| pose.apply([x, y + 1.0, 0.0]);
                quads[frame].push(crate::platform::PipelineQuad::new(
                    [c(-1.0, -1.0), c(-1.0, 1.0), c(1.0, 1.0), c(1.0, -1.0)],
                    [[1.0, 1.0], [1.0, 0.0], [0.0, 0.0], [0.0, 1.0]],
                    0xFFFF_FFFF,
                ));
            }
            true
        });
    });
    // Keep older jets first, as in spawn order, while batching jets that sample the same sprite.
    for (batch, pipe) in quads.iter().zip(pipelines::steam_jets()).rev() {
        if let Some(pipe) = pipe
            && !batch.is_empty()
        {
            let _ = event.draw.pipeline_quads(pipe, batch);
        }
    }
}

fn next_float() -> f32 {
    CLIENT.with_borrow_mut(|c| {
        c.rng
            .get_or_insert_with(|| create_engine::processing::Rng::new(0x57EA))
            .next_float()
    })
}

/// `SoundPool.play` for every boiler side, once a game tick: a pool waits 2 ticks for more,
/// then plays all it has if 4 or fewer, else 4 of them at random; each is the boiler's sound
/// (`BoilerData.sound`): a candle going out and Create's steam, quieter with more engines.
fn play_pools(host: &mut dyn ClientHost, now: i64) {
    let due: Vec<([i32; 3], i32)> = CLIENT.with_borrow_mut(|c| {
        if c.pooled_at == now {
            return Vec::new();
        }
        c.pooled_at = now;
        let mut due = Vec::new();
        c.pools.retain(|_, p| {
            if p.queued.is_empty() {
                return false;
            }
            p.ticks += 1;
            if p.ticks < 2 {
                return true;
            }
            p.ticks = 0;
            due.push(std::mem::take(&mut p.queued));
            true
        });
        let rng = c
            .rng
            .get_or_insert_with(|| create_engine::processing::Rng::new(0x57EA));
        due.into_iter()
            .flat_map(|mut q| {
                if q.len() <= 4 {
                    return q;
                }
                let mut out = Vec::with_capacity(4);
                while out.len() < 4 {
                    let i = (rng.next_float() * q.len() as f32) as usize;
                    out.push(q.swap_remove(i.min(q.len() - 1)));
                }
                out
            })
            .collect()
    });
    for (pos, engines) in due {
        let volume = 3.0 / (engines / 6).max(2) as f32;
        let pitch = 1.18 - next_float() * 0.25;
        let candle = crate::platform::SoundPlay::at(
            "minecraft:block.candle.extinguish",
            crate::platform::SoundSource::Blocks,
            pos.map(f64::from),
        )
        .with_volume(volume)
        .with_pitch(pitch);
        host.play_local_sound(&candle, 0);
        let steam = crate::platform::SoundPlay::at(
            "create:steam",
            crate::platform::SoundSource::Neutral,
            pos.map(|v| f64::from(v) + 0.5),
        )
        .with_volume(volume / 16.0)
        .with_pitch(0.8);
        host.play_local_sound(&steam, 0);
    }
}

/// A client tick of the engine at `pos` (`SteamEngineBlockEntity.tick` on the client): while its
/// boiler drives its shaft, each time the piston passes the end of its stroke a sound is queued
/// on the boiler's side and a jet of steam leaves the engine (`spawnParticles`).
pub(super) fn client_tick(host: &mut dyn ClientHost, now: i64, pos: [i32; 3], info: &StateInfo) {
    play_pools(host, now);
    let Some(Shaft {
        facing,
        at,
        axis,
        speed,
    }) = shaft(&*host, pos, info)
    else {
        return;
    };
    if speed == 0.0 || axis == facing.axis() {
        return;
    }
    // The tank behind it, as a working boiler (`isValid`, `engineEfficiency`).
    let o = facing.opposite().offset();
    let tank = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
    // `isValid`: an engine on a creative tank does nothing, though its boiler counts it.
    let block = (host.level(host.dimension()))
        .and_then(|l| crate::glue::client_state(&*host, l.block_state(&*host, tank)?));
    if block.is_none_or(|(b, _)| b != Block::FluidTank) {
        return;
    }
    let Some((controller, m)) = super::goggles::tank_controller(&*host, tank) else {
        return;
    };
    let Some(boiler) = super::goggles::boiler_at(&*host, controller) else {
        return;
    };
    if boiler.engine_efficiency(m.blocks()) == 0.0 {
        return;
    }
    // `getTargetAngle` in degrees, then turned so the stroke's end is at 0 / ±180.
    let offset = create_engine::client::rotation_offset(Block::PoweredShaft, axis, at);
    let mut angle = (now as f32 * speed * 0.3 + offset) % 360.0;
    if axis != Axis::Y && ((facing.axis() == Axis::X) ^ facing.positive()) {
        angle = -angle;
    }
    if axis == Axis::X && facing == Dir::Down {
        angle = -angle;
    }
    angle += if angle < 0.0 {
        -180.0 + 75.0
    } else {
        360.0 - 75.0
    };
    angle %= 360.0;
    let Some(prev) = CLIENT.with_borrow_mut(|c| c.angles.insert(pos, angle)) else {
        return;
    };
    let crossed = if angle >= 0.0 {
        prev > 180.0 && angle < 180.0
    } else {
        prev < -180.0 && angle > -180.0
    };
    if !crossed {
        return;
    }
    CLIENT.with_borrow_mut(|c| {
        c.pools
            .entry((controller, facing))
            .or_default()
            .queued
            .push((pos, boiler.attached_engines));
    });
    // The jet, half a block out of the engine's face and up to a quarter off its middle,
    // moving out of it (`offset - facing * 0.75`).
    let (mut x, mut y) = (next_float() - 0.5, next_float() - 0.5);
    let len = (x * x + y * y).sqrt();
    if len > 0.0 {
        x /= len;
        y /= len;
    }
    let f = facing.offset().map(|v| v as f32);
    let (u, v) = match facing.axis() {
        Axis::X => ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        Axis::Y => ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        Axis::Z => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    };
    let offset = [0, 1, 2].map(|i| f[i] + (u[i] * x + v[i] * y) * 0.5);
    let at = [0, 1, 2].map(|i| f64::from(pos[i]) + 0.5 + f64::from(offset[i] * 0.5));
    spawn_jet(host, at, [0, 1, 2].map(|i| offset[i] - f[i] * 0.75));
}

/// `WhistleBlockEntity.tickAudio`'s jet of steam out of a blowing whistle's mouth: up and out
/// of its face, lower and further out for a bigger whistle.
pub(super) fn whistle_jet(host: &mut dyn ClientHost, pos: [i32; 3], info: &StateInfo) {
    let facing = info.facing.unwrap_or(Dir::South);
    let size = match info.size.unwrap_or_default() {
        create_engine::whistle::Size::Small => 0.0,
        create_engine::whistle::Size::Medium => 1.0,
        create_engine::whistle::Size::Large => 2.0,
    };
    // `VecHelper.rotate(v, 180 + horizontalAngle(facing), Y)`.
    let (sin, cos) = (180.0 + horizontal_angle(facing)).to_radians().sin_cos();
    let rotate = |v: [f32; 3]| [v[0] * cos + v[2] * sin, v[1], v[2] * cos - v[0] * sin];
    let size_offset = rotate([0.0, -0.4, size / 16.0]);
    let offset = rotate([0.0, 1.0, 0.75]);
    let at =
        [0, 1, 2].map(|i| f64::from(pos[i]) + 0.5 + f64::from(offset[i] * 0.45 + size_offset[i]));
    let f = facing.offset().map(|v| v as f32);
    spawn_jet(host, at, [0, 1, 2].map(|i| offset[i] - f[i] * 0.75));
}
