//! Dropped chromatic compound, shadow steel and refined radiance (`create_engine::legacy`).

use super::super::owned::OwnedStack as _;
use super::super::server::ServerLevel;
use super::super::world;
use super::{custom, set_custom};
use crate::glue::config;
use crate::platform::{
    BlockKey, BlockMetadata as _, ClientHost, ClipBlock, ClipFluid, ClipOutcome, CollisionContext,
    EntityRef, HostBlockStates as _, ItemBarEvent, ItemPart, ItemStack, LevelRef,
    OnEntityItemUpdateEvent, ParticleKey, ParticleOptions, Registrar, ServerHost, Tag,
};
use create_engine::legacy::{self, Under};
use std::sync::OnceLock;

struct Keys {
    beacon: BlockKey,
    bedrock: BlockKey,
    end_rod: ParticleKey,
    witch: ParticleKey,
    flash: ParticleKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

pub(super) fn register(r: &mut dyn Registrar) {
    let _ = KEYS.set(Keys {
        beacon: r.block_key("minecraft:beacon"),
        bedrock: r.block_key("minecraft:bedrock"),
        end_rod: r.particle_key("minecraft:end_rod"),
        witch: r.particle_key("minecraft:witch"),
        flash: r.particle_key("minecraft:flash"),
    });
    let compound = r.item_key(legacy::CHROMATIC_COMPOUND);
    r.item_part(compound, Compound);
    for id in [legacy::SHADOW_STEEL, legacy::REFINED_RADIANCE] {
        let key = r.item_key(id);
        r.item_part(key, Floating(id));
    }
}

fn light(stack: &ItemStack) -> i32 {
    match custom(stack).get(&legacy::LIGHT.into()) {
        Some(Tag::Int(light)) => *light,
        _ => 0,
    }
}

struct MaxStack;

impl crate::platform::Component for MaxStack {
    type Value = i32;
    fn id(&self) -> &str {
        "minecraft:max_stack_size"
    }
    fn decode(&self, value: &Tag) -> Option<i32> {
        match value {
            Tag::Int(n) => Some(*n),
            _ => None,
        }
    }
    fn encode(&self, value: i32) -> Tag {
        Tag::Int(value)
    }
}

/// A dropped item as its tick begins.
struct Dropped {
    entity: EntityRef,
    level: LevelRef,
    at: [f64; 3],
    motion: [f64; 3],
    stack: ItemStack,
}

fn dropped(event: &mut OnEntityItemUpdateEvent<'_>) -> Option<Dropped> {
    let (item, at, motion) = event
        .subject
        .with_view(|v| (v.handle(), v.position(), v.delta_movement()))?;
    let host = event.subject.host();
    Some(Dropped {
        entity: item.entity(),
        level: item.entity().level(&*host)?,
        at,
        motion,
        stack: item.stack(&*host)?,
    })
}

fn put(event: &mut OnEntityItemUpdateEvent<'_>, stack: Option<ItemStack>) -> bool {
    event
        .subject
        .with_view(|mut v| v.set_stack(stack).unwrap_or(false))
        .unwrap_or(false)
}

fn random<const N: usize>(host: &mut dyn ServerHost, level: LevelRef) -> [f32; N] {
    level
        .with_random(host, |r| std::array::from_fn(|_| r.next_float()))
        .unwrap_or([0.5; N])
}

/// `VecHelper.offsetRandomly`.
fn around(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3], radius: f64) -> [f64; 3] {
    let r: [f32; 3] = random(host, level);
    std::array::from_fn(|i| at[i] + f64::from(r[i] - 0.5) * 2.0 * radius)
}

fn particle(
    host: &mut dyn ServerHost,
    level: LevelRef,
    key: ParticleKey,
    at: [f64; 3],
    motion: [f64; 3],
) {
    let options = ParticleOptions::simple(key);
    let _ = level.send_particles(host, &options, None, at, motion, 1.0, 0);
}

struct Compound;

#[crate::platform::sunrise_part]
impl ItemPart for Compound {
    fn item_bar(&self, _host: &dyn ClientHost, event: &mut ItemBarEvent<'_>) {
        let lights = config::told().light_source_count_for_refined_radiance;
        if let Some(full) = legacy::bar(light(event.stack), lights) {
            let color = super::sequenced::mix(0x413C69, 0xFFFFFF, full);
            *event.bar = Some(((13.0 * full).round() as i32, color));
        }
    }

    /// `ChromaticCompoundItem.onEntityItemUpdate`.
    fn on_entity_item_update(
        &self,
        event: &mut OnEntityItemUpdateEvent<'_>,
    ) -> crate::platform::Flow {
        compound_tick(event);
        crate::platform::Flow::Continue
    }
}

fn compound_tick(event: &mut OnEntityItemUpdateEvent<'_>) -> Option<()> {
    let keys = KEYS.get()?;
    let d = dropped(event)?;
    let host = event.subject.host();
    let light = light(&d.stack);
    let [sparks, looks] = random(host, d.level);
    let rules = config::rules();
    let lights = rules.light_source_count_for_refined_radiance;
    if sparks < legacy::gather_chance(light, lights) {
        let from = around(host, d.level, d.at, 3.0);
        let way: [f64; 3] = std::array::from_fn(|i| d.at[i] - from[i]);
        let length = way.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-6);
        let motion = way.map(|v| v / length * 0.2);
        particle(host, d.level, keys.end_rod, from, motion);
    }
    let (lowest, _) = d.level.height(&*host)?;
    let void = legacy::in_the_void(d.at[1], d.motion[1], lowest);
    if void && rules.enable_shadow_steel_recipe {
        return become_of(event, &d, legacy::SHADOW_STEEL);
    }
    if !rules.enable_refined_radiance_recipe {
        return Some(());
    }
    if light >= lights {
        let made = super::super::logistics::items::stack_of(&*host, legacy::REFINED_RADIANCE, 1)?;
        let rest = d.stack.shrink(1);
        let entity = d
            .level
            .spawn_item_with_motion(
                &mut *host,
                d.at[0],
                d.at[1],
                d.at[2],
                made,
                legacy::refined_radiance_rises(d.motion),
                0,
            )
            .ok()
            .flatten()?;
        entity.set_no_gravity(host, true);
        flash(host, d.level, d.at);
        put(event, rest);
        return Some(());
    }
    if over_beacon(host, &d, lowest) {
        return become_of(event, &d, legacy::REFINED_RADIANCE);
    }
    if looks > legacy::LOOKS || !eat_light(host, &d) {
        return Some(());
    }
    let mut fed = super::super::logistics::items::with_count(&d.stack, 1)?;
    set_custom(&mut fed, &[(legacy::LIGHT, Some(Tag::Int(light + 1)))]);
    let _ = fed.set(&MaxStack, 1);
    let rest = d.stack.shrink(1);
    let [x, y, z] = d.at;
    let _ = d
        .level
        .spawn_item_with_motion(host, x, y, z, fed, d.motion, 10);
    put(event, rest);
    Some(())
}

/// The whole stack becomes `id`, just made (`JustCreated`).
fn become_of(event: &mut OnEntityItemUpdateEvent<'_>, d: &Dropped, id: &str) -> Option<()> {
    let host = event.subject.host();
    let made = super::super::logistics::items::stack_of(&*host, id, d.stack.count())?;
    if !put(event, Some(made)) {
        return None;
    }
    let host = event.subject.host();
    let motion = if id == legacy::SHADOW_STEEL {
        legacy::shadow_steel_rises(d.entity.fall_distance(&*host).unwrap_or(0.0))
    } else {
        legacy::refined_radiance_rises(d.motion)
    };
    d.entity.set_no_gravity(host, true);
    flash(host, d.level, d.at);
    event
        .subject
        .with_view(|mut v| v.set_delta_movement(motion));
    Some(())
}

/// What a new piece shows (`PlayEffects`).
fn flash(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3]) {
    let Some(keys) = KEYS.get() else {
        return;
    };
    particle(host, level, keys.flash, at, [0.0; 3]);
    for _ in 0..20 {
        let motion = around(host, level, [0.0, 1.0, 0.0], 1.0);
        particle(host, level, keys.witch, at, motion);
        particle(host, level, keys.end_rod, at, motion);
    }
}

fn over_beacon(host: &dyn ServerHost, d: &Dropped, lowest: i32) -> bool {
    let Some(keys) = KEYS.get() else {
        return false;
    };
    let [x, y, z] = d.at.map(|v| v.floor() as i32);
    let mut top = None;
    let _ = d.level.visit_surface_heights(
        host,
        &[(x, z)],
        crate::platform::Heightmap::WorldSurface,
        &mut |_, height| {
            top = height;
            std::ops::ControlFlow::Continue(())
        },
    );
    let Some(top) = top else {
        return false;
    };
    let block = |y: i32| {
        let state = d.level.block_state(host, [x, y, z])?;
        Some(match state.block() {
            b if b == keys.beacon => Under::Beacon,
            b if b == keys.bedrock => Under::Bedrock,
            _ => Under::Block(host.block_states().light_dampening(state).unwrap_or(0)),
        })
    };
    let start = y.min(top) - 1;
    legacy::in_beam((lowest..=start).rev().map_while(block), |depth| {
        (start - depth as i32 + 1..top).filter_map(block).collect()
    })
}

/// Takes one light near the compound: a block in the world, or one an item on a belt or depot
/// would place.
fn eat_light(host: &mut dyn ServerHost, d: &Dropped) -> bool {
    let Some(dimension) = world::level_of(d.level).and_then(world::level_id) else {
        return false;
    };
    let pos = around(host, d.level, d.at, legacy::RANGE).map(|v| v.floor() as i32);
    let is_light = |host: &dyn ServerHost, state: crate::platform::BlockState| {
        let states = host.block_states();
        legacy::is_light(
            states.light_emission(state).unwrap_or(0),
            states.destroy_speed(state).unwrap_or(-1.0),
            KEYS.get().is_some_and(|k| state.block() == k.beacon),
        )
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return false;
    };
    let from = [d.at[0], d.at[1] + 0.5, d.at[2]];
    let reached = match lv.level.clip(
        &*lv.host,
        from,
        pos.map(|v| f64::from(v) + 0.5),
        ClipBlock::Collider,
        ClipFluid::None,
        CollisionContext::Entity(d.entity),
    ) {
        Ok(ClipOutcome::Hit(hit)) => hit.block == pos,
        Ok(ClipOutcome::Miss) => true,
        _ => false,
    };
    if !reached {
        return false;
    }
    let wanted = |host: &dyn ServerHost, stack: &ItemStack| {
        host.item_block(stack.item())
            .and_then(|b| host.block_states().default_state(b).ok())
            .is_some_and(|state| is_light(host, state))
    };
    match super::super::logistics::take_transported(&mut lv, pos, wanted) {
        Some(taken) => taken,
        None => {
            let lit = lv
                .block_state(pos)
                .is_some_and(|state| is_light(&*lv.host, state));
            // Lava stays where it is, and is taken in all the same.
            if lit {
                lv.destroy_block(pos, false);
            }
            lit
        }
    }
}

/// `NoGravMagicalDohickyItem`.
struct Floating(&'static str);

#[crate::platform::sunrise_part]
impl ItemPart for Floating {
    fn on_entity_item_update(
        &self,
        event: &mut OnEntityItemUpdateEvent<'_>,
    ) -> crate::platform::Flow {
        let (Some(d), Some(keys)) = (dropped(event), KEYS.get()) else {
            return crate::platform::Flow::Continue;
        };
        let host = event.subject.host();
        if d.entity.no_gravity(&*host) != Some(true) {
            d.entity.set_no_gravity(host, true);
        }
        let [spark] = random(host, d.level);
        if spark < legacy::spark_chance(self.0, d.stack.count(), d.motion[1]) {
            let mut at = around(host, d.level, d.at, 0.5);
            at[1] = d.at[1];
            particle(host, d.level, keys.end_rod, at, [0.0, -0.1, 0.0]);
        }
        crate::platform::Flow::Continue
    }
}
