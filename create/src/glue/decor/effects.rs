//! The vanilla particles of the placard, the bells and a caught blaze.

use crate::platform::{ParticleKey, ParticleOptions, Registrar};
use std::sync::OnceLock;

static KEYS: OnceLock<[ParticleKey; 3]> = OnceLock::new();

pub(super) fn register(r: &mut dyn Registrar) {
    let ids = [
        "minecraft:dust",
        "minecraft:soul_fire_flame",
        "minecraft:flame",
    ];
    let _ = KEYS.set(ids.map(|id| r.particle_key(id)));
}

/// `PlacardBlockEntity.spawnParticles`' red dust.
pub(super) fn placard() -> Option<ParticleOptions> {
    Some(ParticleOptions::dust(KEYS.get()?[0], [1.0, 0.2, 0.0], 1.0))
}

pub(super) fn soul_fire_flame() -> Option<ParticleOptions> {
    Some(ParticleOptions::simple(KEYS.get()?[1]))
}

pub(super) fn flame() -> Option<ParticleOptions> {
    Some(ParticleOptions::simple(KEYS.get()?[2]))
}
