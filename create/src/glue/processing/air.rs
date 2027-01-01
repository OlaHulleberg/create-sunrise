//! The client's half of the encased fan's current (`AirCurrent`, which Create runs on both
//! sides): the server tells each client the turning fans' currents of its level (`create:air`),
//! and the client
//! - pushes its own player along them (`tickAffectedEntities`): a player's client moves it, so
//!   the server's push of a player does nothing, as in Create;
//! - plays the wind while its player is in a current (`AirCurrent.Client`, `AirCurrentSound`);
//! - spawns their air flow particles (`AirFlowParticle`, `create:air_flow`), drifting along the
//!   current and coloured, with their extra flame, lava, smoke, soul flame and bubble particles
//!   (`morphAirFlow`), by the processing type of the segment they cross.

use crate::glue::addon_calls::Role;
use crate::glue::config;
use crate::glue::nearby;
use crate::platform::{
    ClientHost, CustomParticle, ParticleKey, ParticleOptions, ParticleProvider, ParticleSpawn,
    ParticleTickView, Registrar, SoundPlay, SoundRef, SoundSource, SoundState,
};
use create_engine::fan::{self, Kind, Seen};
use create_engine::processing::Rng;
use create_engine::{Block, machine_fx, nozzle};
use std::cell::RefCell;
use std::sync::{Mutex, OnceLock};

/// The server's message: a level's turning fans and their currents.
pub(super) const CHANNEL: &str = "create:air";

/// Create's air flow particle type.
pub(super) const AIR_FLOW: &str = "create:air_flow";

/// The particle types the current spawns.
pub(in crate::glue) struct Keys {
    pub flame: ParticleKey,
    pub block: ParticleKey,
    pub soul_fire_flame: ParticleKey,
    pub smoke: ParticleKey,
    pub large_smoke: ParticleKey,
    pub bubble: ParticleKey,
    pub bubble_pop: ParticleKey,
    pub poof: ParticleKey,
    pub spit: ParticleKey,
    pub dust: ParticleKey,
}

pub(in crate::glue) static KEYS: OnceLock<Keys> = OnceLock::new();
pub(super) static AIR_FLOW_TYPE: OnceLock<crate::platform::ParticleType<()>> = OnceLock::new();

pub(super) fn register(r: &mut dyn Registrar) {
    let air_flow = crate::glue::particle_type(r, AIR_FLOW);
    let _ = AIR_FLOW_TYPE.set(air_flow);
    let _ = KEYS.set(Keys {
        flame: r.particle_key("minecraft:flame"),
        block: r.particle_key("minecraft:block"),
        soul_fire_flame: r.particle_key("minecraft:soul_fire_flame"),
        smoke: r.particle_key("minecraft:smoke"),
        large_smoke: r.particle_key("minecraft:large_smoke"),
        bubble: r.particle_key("minecraft:bubble"),
        bubble_pop: r.particle_key("minecraft:bubble_pop"),
        poof: r.particle_key("minecraft:poof"),
        spit: r.particle_key("minecraft:spit"),
        dust: r.particle_key("minecraft:dust"),
    });
}

/// An extra particle an air flow particle asked for (`spawnExtraParticle`).
enum Extra {
    /// Another mod's fan type's.
    Custom(Box<ParticleOptions>),
    Flame,
    Lava,
    SoulFireFlame,
    Smoke,
    LargeSmoke,
    Bubble,
    BubblePop,
}

/// What the client keeps, shared with the particle ticks (which have no host).
#[derive(Default)]
struct Shared {
    /// The turning fans of the level this client shows.
    fans: Vec<Seen>,
    /// Air flow particles spawned and not yet ticked: where, and their fan.
    spawned: Vec<([f64; 3], [i32; 3])>,
    /// Extra particles to add at the next client tick: which, where, how fast.
    extra: Vec<(Extra, [f64; 3], [f64; 3])>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    fans: Vec::new(),
    spawned: Vec::new(),
    extra: Vec::new(),
});

fn shared<T>(f: impl FnOnce(&mut Shared) -> T) -> T {
    let mut s = SHARED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(&mut s)
}

thread_local! {
    static RNG: RefCell<Rng> = RefCell::new(Rng::new(0xA1F));
    /// `entitySearchCooldown` of each fan for the local player, and whether its last search
    /// caught the player (`caughtEntities`).
    static CAUGHT: RefCell<Vec<([i32; 3], u8, bool)>> = const { RefCell::new(Vec::new()) };
    /// `AirCurrent.Client`: whether a fan pushed the player since the last sound tick
    /// (`isClientPlayerInAirCurrent`), and the wind (`flyingSound`) with its volume.
    static IN_CURRENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static WIND: std::cell::Cell<Option<(SoundRef, f32)>> = const { std::cell::Cell::new(None) };
}

/// `AirCurrentSound`'s volume steps (`fadeIn`, `fadeOut`) and its starting volume.
const WIND_STEP: f32 = 0.05;
const WIND_START: f32 = 0.01;

/// `AirCurrent.Client.enableClientPlayerSound`: a fan pushed the player (to `motion`); the wind,
/// the elytra's (`SoundEvents.ELYTRA_FLYING`, looping, at the listener, on the block source),
/// starts if it isn't playing, at a pitch of half the player's speed (0.5 to 2), and grows a
/// step toward `max_volume`, updating its pitch on every push.
fn enable_wind(host: &dyn ClientHost, motion: [f64; 3], max_volume: f32) {
    IN_CURRENT.set(true);
    let mut wind = WIND
        .get()
        .filter(|(s, _)| s.state(host) != Some(SoundState::Stopped));
    let speed = motion.iter().map(|v| v * v).sum::<f64>().sqrt();
    let pitch = (speed * 0.5).clamp(0.5, 2.0) as f32;
    if wind.is_none() {
        let mut play = SoundPlay::ui("minecraft:item.elytra.flying")
            .with_volume(WIND_START)
            .with_pitch(pitch)
            .looping(0);
        play.source = SoundSource::Blocks;
        wind = host.play_local_sound(&play, 0).map(|s| (s, WIND_START));
    }
    if let Some((sound, volume)) = wind {
        sound.set_pitch(host, pitch);
        let next = max_volume.min(volume + WIND_STEP);
        if next != volume {
            sound.fade(host, next, 1);
        }
        WIND.set(Some((sound, next)));
    }
}

/// `AirCurrent.Client.tickClientPlayerSounds`, each client tick: out of every current, the wind
/// fades a step, and stops once silent.
fn tick_wind(host: &dyn ClientHost) {
    if !IN_CURRENT.replace(false)
        && let Some((sound, volume)) = WIND.get()
    {
        if volume <= 0.0 {
            sound.stop(host);
            WIND.set(None);
        } else {
            let next = (volume - WIND_STEP).max(0.0);
            // A fade to 0 stops the sound when it ends.
            sound.fade(host, next, 1);
            WIND.set(Some((sound, next)));
        }
    }
}

fn random() -> f32 {
    RNG.with_borrow_mut(Rng::next_float)
}

/// The client left its world.
pub(super) fn reset() {
    shared(|s| *s = Shared::default());
    IN_CURRENT.set(false);
    WIND.set(None);
    CAUGHT.with_borrow_mut(Vec::clear);
}

/// `create:air`: a column and its turning fans.
pub(super) fn encode(column: [i32; 2], fans: &[Seen]) -> Vec<u8> {
    let mut out = column.map(i32::to_le_bytes).concat();
    out.extend(fan::encode_seen(fans));
    out
}

/// The server's `create:air`: all the turning fans of one column.
pub(super) fn from_server(data: &[u8]) {
    let Some((column, data)) = data.split_first_chunk::<8>() else {
        return;
    };
    let [x, z] = [0, 4].map(|i| i32::from_le_bytes(std::array::from_fn(|k| column[i + k])));
    if let Some(mut fans) = fan::decode_seen(data, crate::api::fan::resolve) {
        fans.retain(|f| nearby::column(f.pos) == [x, z]);
        forget_columns(&[[x, z]].into());
        shared(|s| s.fans.extend(fans));
    }
}

/// `columns` left this client's view, or are told anew.
pub(super) fn forget_columns(columns: &nearby::Columns) {
    shared(|s| {
        s.fans.retain(|f| !columns.contains(&nearby::column(f.pos)));
    });
}

/// `AirCurrent.tickAffectedEntities` for the local player, at the start of its tick: each fan
/// looks for it every 6th tick (`entitySearchCooldown`, `findEntities`) and, while it stays in
/// the current, pushes it (`setDeltaMovement`, a sneaking player an eighth as hard). A creative
/// player flying is let go (`isPlayerCreativeFlying`).
pub(super) fn push_player(host: &mut dyn ClientHost, player: crate::platform::PlayerRef) {
    if host.local_player() != Some(player) {
        return;
    }
    let fans = shared(|s| s.fans.clone());
    if fans.is_empty() {
        CAUGHT.with_borrow_mut(Vec::clear);
        return;
    }
    let h: &dyn crate::platform::Host = &*host;
    let e = player.entity();
    let (Some([lo, hi]), Some(at), Some(mut motion)) =
        (e.bounding_box(h), e.position(h), e.delta_movement(h))
    else {
        return;
    };
    let sneaking = e.is_shift_key_down(h).unwrap_or(false);
    let creative_flying = player
        .abilities(h)
        .is_some_and(|a| a.flying && a.instabuild);
    let start = motion;
    let mut winds = Vec::new();
    CAUGHT.with_borrow_mut(|caught| {
        caught.retain(|(p, _, _)| fans.iter().any(|f| f.pos == *p));
        for f in &fans {
            let Some((blo, bhi)) = f.bounds() else {
                continue;
            };
            let inside = (0..3).all(|a| lo[a] < bhi[a] && hi[a] > blo[a]);
            let i = match caught.iter().position(|(p, _, _)| *p == f.pos) {
                Some(i) => i,
                None => {
                    caught.push((f.pos, 0, false));
                    caught.len() - 1
                }
            };
            let (_, cooldown, held) = &mut caught[i];
            if *cooldown == 0 {
                *cooldown = 5;
                *held = inside;
            } else {
                *cooldown -= 1;
            }
            if !*held || !inside || creative_flying {
                *held = false;
                continue;
            }
            motion = f.push(at, motion, sneaking);
            winds.push((motion, (f.speed.abs() / 128.0 * 0.4).clamp(0.01, 0.4)));
        }
    });
    for (motion, max_volume) in winds {
        enable_wind(&*host, motion, max_volume);
    }
    if motion != start {
        let _ = e.set_delta_movement(&mut *host, motion);
    }
}

/// The client's tick: each turning fan's air flow particle (`AirCurrent.tick`, half the ticks at
/// the default density), and the extra particles the air flow particles asked for.
pub(super) fn tick(host: &mut dyn ClientHost) {
    tick_wind(&*host);
    let Some(keys) = KEYS.get() else {
        return;
    };
    let (fans, extra) = shared(|s| (s.fans.clone(), std::mem::take(&mut s.extra)));
    for (kind, at, v) in extra {
        let options = match kind {
            Extra::Custom(options) => *options,
            Extra::Flame => ParticleOptions::simple(keys.flame),
            Extra::Lava => ParticleOptions::block(keys.block, "block/lava_still".into(), 0xFF_FFFF),
            Extra::SoulFireFlame => ParticleOptions::simple(keys.soul_fire_flame),
            Extra::Smoke => ParticleOptions::simple(keys.smoke),
            Extra::LargeSmoke => ParticleOptions::simple(keys.large_smoke),
            Extra::Bubble => ParticleOptions::simple(keys.bubble),
            Extra::BubblePop => ParticleOptions::simple(keys.bubble_pop),
        };
        host.add_particle(&options, at, v);
    }
    let Some(options) = AIR_FLOW_TYPE.get().map(|t| t.options(())) else {
        return;
    };
    let density = config::client().fan_particle_density;
    for f in &fans {
        nozzle_puff(host, f, keys.poof);
        if f.current.max <= 0.0 || random() >= density {
            continue;
        }
        // The particle's `offsetRandomly(ZERO, random, .25f)`.
        let origin = f.particle_origin();
        let at = origin.map(|v| v + f64::from((random() - 0.5) * 0.5));
        // A particle the game turned away (too far, too many) never ticks: forget the oldest.
        shared(|s| {
            if s.spawned.len() >= 256 {
                s.spawned.remove(0);
            }
            s.spawned.push((at, f.pos));
        });
        if !host.add_particle(&options, at, [0.0; 3]) {
            shared(|s| s.spawned.retain(|(p, _)| *p != at));
        }
    }
}

/// The puffs of the nozzle in front of `fan`, if there is one (`NozzleBlockEntity.tick`).
fn nozzle_puff(host: &mut dyn ClientHost, fan: &Seen, poof: ParticleKey) {
    let pos = nozzle::in_front(fan.pos, fan.facing);
    let seen = host
        .level(host.dimension())
        .and_then(|level| level.block_state(&*host, pos))
        .and_then(|state| crate::glue::client_state(&*host, state));
    if !seen.is_some_and(|(b, i)| b == Block::Nozzle && i.facing == Some(fan.facing)) {
        return;
    }
    let rules = config::told();
    let range = fan::reach(None, fan.speed, &rules);
    let pushing = fan::pushing(fan.speed, fan.facing);
    let distance = rules.fan_push_distance;
    if let Some(s) = machine_fx::nozzle(pos, range, pushing, distance, &mut random) {
        host.add_particle(&ParticleOptions::simple(poof), s.at, s.motion);
    }
}

/// A number from 0 to 1 for a particle's tick: its position and age hashed with `salt`.
fn roll(position: [f64; 3], age: u64, salt: u64) -> f32 {
    let mut h = salt.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ age;
    for v in position {
        h = (h ^ v.to_bits()).wrapping_mul(0x0100_0000_01B3);
    }
    h ^= h >> 29;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 32;
    (h % 1_000_000) as f32 / 1_000_000.0
}

/// `Color.mixColors(a, b, t)` as the particle's colour.
fn mix(rgba: &mut [f32; 4], a: u32, b: u32, t: f32) {
    for (i, s) in [16, 8, 0].into_iter().enumerate() {
        let (x, y) = (((a >> s) & 255) as f32, ((b >> s) & 255) as f32);
        rgba[i] = (x + (y - x) * t) as u32 as f32 / 255.0;
    }
}

/// `setColor(0xEEEEEE)`.
fn plain(rgba: &mut [f32; 4]) {
    let c = f32::from(0xEEu8) / 255.0;
    *rgba = [c, c, c, 0.25];
}

/// `AirFlowParticle`: 40 ticks, a quarter smaller, its fan the one that spawned it; it goes
/// with the current, faster nearer the fan, and is removed when it leaves it or its fan stops.
/// In plain air it is a faint white puff (`generic_7`..`generic_0` by its distance); in a
/// processing segment it takes the type's colour and now and then lets out that type's
/// particle (`morphAirFlow`).
pub(super) struct AirFlow;

impl ParticleProvider for AirFlow {
    fn create_particle(
        &self,
        spawn: &mut ParticleSpawn<'_, ()>,
        particle: &mut dyn ParticleTickView,
    ) -> Option<Box<dyn CustomParticle>> {
        // The spawn: its fan, from where `tick` put it.
        let at = spawn.position;
        let fan = shared(|s| {
            let i = s.spawned.iter().position(|(p, _)| *p == at)?;
            Some(s.spawned.swap_remove(i).1)
        })?;
        // `quadSize *= 0.75` of `Particle`'s `0.1 * (random * .5 + .5) * 2`.
        particle.set_size(0.1 * (roll(at, particle.age() as u64, 1) * 0.5 + 0.5) * 2.0 * 0.75);
        particle.set_lifetime(40);
        particle.set_velocity([0.0; 3]);
        particle.set_has_physics(false);
        let mut rgba = [0.0; 4];
        plain(&mut rgba);
        particle.set_rgba(rgba);
        // `selectSprite(7)`: `sprites.get(7, 8)` of the 8.
        particle.set_sprite_index(7 * 7 / 8);
        Some(Box::new(AirFlowParticle { fan }))
    }
}

fn sanitize_rgba(rgba: [f32; 4]) -> [f32; 4] {
    rgba.map(|channel| {
        if channel.is_finite() {
            channel.clamp(0.0, 1.0)
        } else {
            0.0
        }
    })
}

/// The particles another mod's fan type `id` lets out of an air flow particle of this `age` at
/// `position` that goes as `motion` says, and how fast each goes; those whose speed isn't finite
/// are left out.
fn extras(
    id: &'static str,
    position: [f64; 3],
    age: u64,
    motion: [f64; 3],
) -> Vec<(Extra, [f64; 3])> {
    let mut salt = 3;
    let mut random = || {
        salt += 1;
        roll(position, age, salt)
    };
    let handler = crate::api::fan::lookup(id);
    let asked = handler.and_then(|handler| {
        Role::FanType.call(id, "extra_particles", || {
            handler.extra_particles(&mut random)
        })
    });
    let asked = asked.unwrap_or_default().into_iter();
    asked
        .map(|extra| {
            let v = motion.map(|v| v * f64::from(extra.speed));
            (Extra::Custom(Box::new(extra.options)), v)
        })
        .filter(|(_, v)| v.iter().all(|v| v.is_finite()))
        .collect()
}

/// One air flow particle: the fan that spawned it.
struct AirFlowParticle {
    fan: [i32; 3],
}

impl CustomParticle for AirFlowParticle {
    fn tick(
        &mut self,
        particle: &mut dyn ParticleTickView,
        _level: &dyn crate::platform::ParticleLevelView,
    ) {
        if !particle.advance_age() {
            return;
        }
        let fan = self.fan;
        let position = particle.position();
        let age = particle.age() as u64;
        let Some(seen) = shared(|s| s.fans.iter().find(|f| f.pos == fan).cloned()) else {
            particle.remove();
            return;
        };
        let Some((motion, kind)) = seen.particle_step(position) else {
            particle.remove();
            return;
        };
        let pick = |salt| roll(position, age, salt);
        let mut rgba = particle.rgba();
        match kind {
            None => {
                plain(&mut rgba);
                let max = f64::from(seen.current.max).max(1e-3);
                let o = seen.facing.offset();
                let distance = (0..3)
                    .map(|a| ((position[a] - (f64::from(fan[a]) + 0.5)) * f64::from(o[a])).powi(2))
                    .sum::<f64>()
                    .sqrt()
                    - 0.5;
                let i = ((distance / max) * 8.0 + f64::from((pick(2) * 4.0) as i32)).clamp(0.0, 7.0)
                    as usize;
                particle.set_sprite_index(i * 7 / 8);
            }
            Some(kind) => {
                let t = pick(3);
                let mut extra = Vec::new();
                // `spawnExtraParticle` reads `xd`, which is still the last tick's: none in the first.
                let last = particle.velocity();
                let speed = |m: f64| last.map(|v| v * m);
                match kind {
                    Kind::Custom(id) => {
                        if let Some(colour) = crate::api::fan::lookup(id).and_then(|handler| {
                            Role::FanType.call(id, "morph_air_flow", || handler.morph_air_flow(t))
                        }) {
                            rgba = sanitize_rgba(colour);
                        }
                        extra.extend(extras(id, position, age, last));
                    }
                    Kind::Blasting => {
                        mix(&mut rgba, 0xFF4400, 0xFF8855, t);
                        rgba[3] = 0.5;
                        if pick(4) < 1.0 / 32.0 {
                            extra.push((Extra::Flame, speed(0.25)));
                        }
                        if pick(5) < 1.0 / 16.0 {
                            extra.push((Extra::Lava, speed(0.25)));
                        }
                    }
                    Kind::Haunting => {
                        mix(&mut rgba, 0x0, 0x126568, t);
                        rgba[3] = 1.0;
                        if pick(4) < 1.0 / 128.0 {
                            extra.push((Extra::SoulFireFlame, speed(0.125)));
                        }
                        if pick(5) < 1.0 / 32.0 {
                            extra.push((Extra::Smoke, speed(0.125)));
                        }
                    }
                    Kind::Smoking => {
                        mix(&mut rgba, 0x0, 0x555555, t);
                        rgba[3] = 1.0;
                        if pick(4) < 1.0 / 32.0 {
                            extra.push((Extra::Smoke, speed(0.125)));
                        }
                        if pick(5) < 1.0 / 32.0 {
                            extra.push((Extra::LargeSmoke, speed(0.125)));
                        }
                    }
                    Kind::Splashing => {
                        mix(&mut rgba, 0x4499FF, 0x2277FF, t);
                        rgba[3] = 1.0;
                        if pick(4) < 1.0 / 32.0 {
                            extra.push((Extra::Bubble, speed(0.125)));
                        }
                        if pick(5) < 1.0 / 32.0 {
                            extra.push((Extra::BubblePop, speed(0.125)));
                        }
                    }
                }
                // `selectSprite(random.nextInt(3))`.
                particle.set_sprite_index(((pick(6) * 3.0) as usize).min(2) * 7 / 8);
                if !extra.is_empty() {
                    shared(|s| {
                        s.extra
                            .extend(extra.into_iter().map(|(e, v)| (e, position, v)));
                    });
                }
            }
        }
        particle.set_rgba(rgba);
        // `move(xd, yd, zd)` without physics.
        particle.set_previous_position(position);
        particle.set_velocity(motion);
        particle.move_by(motion);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::fan::{Catalyst, ExtraParticle, FanItem, FanProcessingType, register_fan_type};
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::platform::{
        BlockState, ItemStack, LightLayer, ParticleFacing, ParticleLevelView, ParticleView,
    };
    use create_engine::fan::Current;
    use create_engine::kinetics::Dir;

    /// An air flow particle without a game: where it is, how fast, how old, its colour.
    struct Flying {
        at: [f64; 3],
        v: [f64; 3],
        age: i32,
        rgba: [f32; 4],
        alive: bool,
    }

    impl ParticleView for Flying {
        fn position(&self) -> [f64; 3] {
            self.at
        }
        fn previous_position(&self) -> [f64; 3] {
            self.at
        }
        fn velocity(&self) -> [f64; 3] {
            self.v
        }
        fn age(&self) -> i32 {
            self.age
        }
        fn lifetime(&self) -> i32 {
            40
        }
        fn on_ground(&self) -> bool {
            false
        }
        fn is_alive(&self) -> bool {
            self.alive
        }
        fn size(&self) -> f32 {
            0.1
        }
        fn rgba(&self) -> [f32; 4] {
            self.rgba
        }
        fn sprite_index(&self) -> usize {
            0
        }
        fn facing(&self) -> ParticleFacing {
            unreachable!()
        }
        fn roll(&self) -> f32 {
            0.0
        }
        fn previous_roll(&self) -> f32 {
            0.0
        }
    }

    impl ParticleTickView for Flying {
        fn set_position(&mut self, position: [f64; 3]) -> bool {
            self.at = position;
            true
        }
        fn set_previous_position(&mut self, _: [f64; 3]) -> bool {
            true
        }
        fn set_velocity(&mut self, velocity: [f64; 3]) -> bool {
            self.v = velocity;
            true
        }
        fn set_age(&mut self, age: i32) {
            self.age = age;
        }
        fn set_lifetime(&mut self, _: i32) {}
        fn set_gravity(&mut self, _: f32) -> bool {
            true
        }
        fn set_friction(&mut self, _: f32) -> bool {
            true
        }
        fn set_has_physics(&mut self, _: bool) {}
        fn set_size(&mut self, _: f32) -> bool {
            true
        }
        fn set_rgba(&mut self, rgba: [f32; 4]) -> bool {
            self.rgba = rgba;
            true
        }
        fn set_sprite_index(&mut self, _: usize) -> bool {
            true
        }
        fn set_sprite_from_age(&mut self) -> bool {
            true
        }
        fn set_facing(&mut self, _: ParticleFacing) -> bool {
            true
        }
        fn set_roll(&mut self, _: f32) -> bool {
            true
        }
        fn move_by(&mut self, d: [f64; 3]) -> bool {
            self.at = [0, 1, 2].map(|a| self.at[a] + d[a]);
            true
        }
        fn advance_age(&mut self) -> bool {
            self.age += 1;
            self.alive = self.age <= 40;
            self.alive
        }
        fn tick_base(&mut self) {}
        fn remove(&mut self) {
            self.alive = false;
        }
    }

    struct Nowhere;
    impl ParticleLevelView for Nowhere {
        fn block_state(&self, _: [i32; 3]) -> BlockState {
            unreachable!()
        }
        fn brightness(&self, _: LightLayer, _: [i32; 3]) -> u8 {
            unreachable!()
        }
    }

    /// Every extra particle a fan blowing east through air of this `kind` gets in one air flow
    /// particle's life, with where that particle was and how fast it had come there.
    fn flight(kind: Kind, z: f64) -> Vec<([f64; 3], [f64; 3], Vec<Extra>)> {
        let current = Current {
            max: 10.0,
            pushing: true,
            segments: vec![(0, 10, Some(kind))],
        };
        let pos = [0, 64, 0];
        let fan = Seen {
            pos,
            facing: Dir::East,
            speed: 256.0,
            current,
        };
        shared(|s| {
            s.fans = vec![fan];
            s.extra.clear();
        });
        let mut particle = Flying {
            at: [1.0, 64.5, z],
            v: [0.0; 3],
            age: 0,
            rgba: [1.0; 4],
            alive: true,
        };
        let mut air = AirFlowParticle { fan: pos };
        let mut out = Vec::new();
        loop {
            let (at, v) = (particle.at, particle.v);
            air.tick(&mut particle, &Nowhere);
            let extra = shared(|s| std::mem::take(&mut s.extra));
            if !particle.alive {
                assert!(extra.is_empty());
                return out;
            }
            let mut kinds = Vec::new();
            for (kind, from, speed) in extra {
                assert_eq!(from, at);
                let share = if matches!(kind, Extra::Flame | Extra::Lava) {
                    0.25
                } else {
                    0.5
                };
                assert_eq!(speed, v.map(|v| v * share));
                kinds.push(kind);
            }
            out.push((at, v, kinds));
        }
    }

    /// `spawnExtraParticle`: another mod's type lets its particles out at a share of the air's own
    /// speed, by samples that differ within a tick; one that panics lets out none from then on.
    #[test]
    fn another_mod_s_fan_type_lets_out_particles_of_its_own() {
        static SNOW: OnceLock<ParticleKey> = OnceLock::new();
        struct Freezing(bool);
        impl FanProcessingType for Freezing {
            fn is_valid_at(&self, _: &Catalyst<'_>) -> bool {
                false
            }
            fn can_process(&self, _: &FanItem<'_>) -> bool {
                false
            }
            fn process(&self, _: &FanItem<'_>) -> Option<Vec<ItemStack>> {
                None
            }
            fn extra_particles(&self, random: &mut dyn FnMut() -> f32) -> Vec<ExtraParticle> {
                assert!(!self.0, "boom");
                let (a, b) = (random(), random());
                assert!(a != b && [a, b].iter().all(|v| (0.0..1.0).contains(v)));
                let snow = ParticleOptions::simple(*SNOW.get().unwrap());
                [0.5, f32::NAN]
                    .map(|speed| ExtraParticle::new(snow.clone(), speed))
                    .into()
            }
        }
        isolated_assembly(
            "glue::processing::air::tests::another_mod_s_fan_type_lets_out_particles_of_its_own",
            || {
                let _ = TestServer::with_extra_states(&[], &[], |r| {
                    let _ = SNOW.set(r.particle_key("minecraft:snowflake"));
                });
                register_fan_type("test:freezing", 0, &Freezing(false)).unwrap();
                register_fan_type("test:bad", 0, &Freezing(true)).unwrap();
                let ask = |id| extras(id, [1.5, 2.0, 3.0], 4, [0.5, 0.0, -1.0]);
                let out = ask("test:freezing");
                let speeds: Vec<_> = out.iter().map(|(_, v)| *v).collect();
                assert_eq!(speeds, [[0.25, 0.0, -0.5]]);
                for (extra, _) in &out {
                    let Extra::Custom(options) = extra else {
                        panic!("its own");
                    };
                    assert_eq!(Some(&options.key()), SNOW.get());
                }
                // On a particle's way: one a tick, from where it is before it moves, as fast as it
                // came there (`xd` is set after `morphAirFlow`), so standing in its first.
                let kind = |id| crate::api::fan::resolve(id).unwrap();
                let way = flight(kind("test:freezing"), 0.5);
                assert!(way.len() > 10, "{}", way.len());
                assert_eq!(way[0].1, [0.0; 3]);
                assert!(way[1..].iter().all(|(_, v, _)| v[0] > 0.0));
                // The last quarter block is past the air of any type.
                assert!(
                    way.iter()
                        .all(|(at, _, out)| out.len() == usize::from(at[0] <= 11.0))
                );
                // Create's own types' go by the same speed.
                let own = (0..40).flat_map(|z| flight(Kind::Blasting, 0.3 + f64::from(z) / 100.0));
                assert!(own.map(|(_, _, out)| out.len()).sum::<usize>() > 10);
                for _ in 0..2 {
                    assert!(ask("test:bad").is_empty());
                }
                assert!(ask("test:unknown").is_empty());
            },
        );
    }

    #[test]
    fn morph_air_flow_sanitizes_non_finite_and_out_of_range_channels() {
        assert_eq!(
            sanitize_rgba([f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1.5]),
            [0.0, 0.0, 0.0, 1.0]
        );
        assert_eq!(
            sanitize_rgba([-0.25, 0.25, 0.5, 1.0]),
            [0.0, 0.25, 0.5, 1.0]
        );
    }
}
