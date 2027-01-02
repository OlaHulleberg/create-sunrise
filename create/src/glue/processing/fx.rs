//! The particles Create's machines throw on a client while they work
//! (`create_engine::machine_fx`): the mixer's crumbs of what is in its basin, the millstone's of
//! its input, the press's of what it pressed, the crushing wheels' and the saw's, the blaze
//! burner's smoke and flames (and a flint-lit one's smoke, embers and souls), the mechanical
//! crafter's crits and crumbs, and the spout's drips and splash.
//!
//! What the client runs on its own comes in its block entities' data: a millstone's input while
//! it mills (`MILL_KEY`), a controller's input while it crushes it (`crusher::HEARD_KEY`), a
//! saw's items and time (`saw::SAW_KEY`), a crafter's phase and countdown
//! (`crafter::CRAFTER_KEY`). The machines that work are noted as their data comes, and [`tick`]
//! goes over those, as Create's client ticks them. What Create's client spawns once, as it reads
//! an update or takes a click (a press's `ParticleItems`, a spout's `Splash`, a burner's burst),
//! comes as a message ([`machine_fx::CHANNEL`]).
//!
//! An item's crumbs are of its stack as the clients are told it: by its id, and the components its
//! picture needs where it has any (`basin::shown`).

use super::stacks;
use crate::glue::kinetics;
use crate::platform::{
    BlockEntityDataReceivedEvent, BlockState, ClientHost, Compound, HostBlockStates, LevelRef,
    ParticleKey, ParticleOptions, Registrar, Tag,
};
use create_engine::Block;
use create_engine::kinetics::Dir;
use create_engine::machine_fx::{self as fx, Spawn, Told};
use create_engine::processing::Rng;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

/// The particle types the machines spawn.
struct Keys {
    large_smoke: ParticleKey,
    flame: ParticleKey,
    soul_fire_flame: ParticleKey,
    crit: ParticleKey,
    lava: ParticleKey,
    soul: ParticleKey,
    enchanted_hit: ParticleKey,
    end_rod: ParticleKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();
/// `WiFiParticle`'s type.
static WIFI: OnceLock<crate::platform::ParticleType<()>> = OnceLock::new();

pub(super) fn register(r: &mut dyn Registrar) {
    let _ = KEYS.set(Keys {
        large_smoke: r.particle_key("minecraft:large_smoke"),
        flame: r.particle_key("minecraft:flame"),
        soul_fire_flame: r.particle_key("minecraft:soul_fire_flame"),
        crit: r.particle_key("minecraft:crit"),
        lava: r.particle_key("minecraft:lava"),
        soul: r.particle_key("minecraft:soul"),
        enchanted_hit: r.particle_key("minecraft:enchanted_hit"),
        end_rod: r.particle_key("minecraft:end_rod"),
    });
    let _ = WIFI.set(crate::glue::particle_type(r, "create:wifi"));
    crate::glue::states::block_part(r, Block::LitBlazeBurner, LitFlame);
    crate::glue::states::block_part(r, Block::BlazeBurner, Crackle);
    crate::glue::states::block_part(r, Block::CrushingWheelController, Crits);
    crate::glue::states::block_part(r, Block::ExperienceBlock, Sparks);
}

pub(super) fn particle_providers(providers: &mut dyn crate::platform::ParticleProviders) {
    if let Some(&ty) = WIFI.get() {
        providers.register_sprite_set(ty, |_| WiFi);
    }
}

/// A campfire's crackle in the middle of the block at `pos`, heard by this client alone.
fn crackle(host: &mut dyn ClientHost, pos: [i32; 3], (volume, pitch): (f32, f32)) {
    let sound = crate::platform::SoundPlay::at(
        "minecraft:block.campfire.crackle",
        crate::platform::SoundSource::Blocks,
        pos.map(|c| f64::from(c as f32 + 0.5)),
    )
    .with_volume(volume)
    .with_pitch(pitch);
    host.play_local_sound(&sound, 0);
}

/// `BlazeBurnerBlock.animateTick`: a burner with a blaze in it crackles now and then.
struct Crackle;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for Crackle {
    fn animate_tick(
        &self,
        host: &mut dyn ClientHost,
        event: &mut crate::platform::AnimateTickEvent<'_>,
    ) {
        let heat = crate::glue::client_state(&*host, event.state).and_then(|(_, i)| i.heat);
        let lit = heat.is_some_and(|h| h >= create_engine::fan::Heat::Smouldering);
        let r = &mut *event.random;
        if r.next_int_bound(10) != 0 || !lit {
            return;
        }
        let tone = fx::burner_crackle(r.next_float(), r.next_float());
        crackle(host, [event.pos.x, event.pos.y, event.pos.z], tone);
    }
}

/// `CrushingWheelControllerBlock.animateTick`: crits between two wheels that crush.
struct Crits;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for Crits {
    fn animate_tick(
        &self,
        host: &mut dyn ClientHost,
        event: &mut crate::platform::AnimateTickEvent<'_>,
    ) {
        let facts = host.block_states();
        let valid = matches!(event.state.property(&facts, "valid"), Ok(Some("true")));
        if let Some(keys) = KEYS.get().filter(|_| valid) {
            let pos = [event.pos.x, event.pos.y, event.pos.z];
            let at = fx::crusher_crit(pos, &mut || event.random.next_float());
            host.add_particle(&ParticleOptions::simple(keys.crit), at, [0.0; 3]);
        }
    }
}

/// `ExperienceBlock.animateTick`: a block of experience sparkles.
struct Sparks;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for Sparks {
    fn animate_tick(
        &self,
        host: &mut dyn ClientHost,
        event: &mut crate::platform::AnimateTickEvent<'_>,
    ) {
        let Some(keys) = KEYS.get() else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let drift = [0; 3].map(|_| event.random.next_gaussian());
        if let Some(s) = fx::experience(pos, drift, &mut || event.random.next_float()) {
            add(host, &ParticleOptions::simple(keys.end_rod), s);
        }
    }
}

/// `LitBlazeBurnerBlock.animateTick`: a burner lit with flint and steel smokes, crackles
/// and throws embers, or souls from a soul flame.
struct LitFlame;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for LitFlame {
    fn animate_tick(
        &self,
        host: &mut dyn ClientHost,
        event: &mut crate::platform::AnimateTickEvent<'_>,
    ) {
        let Some(keys) = KEYS.get() else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let r = &mut *event.random;
        let x = (r.next_double(), r.next_boolean());
        let y = (r.next_double(), r.next_double());
        let z = (r.next_double(), r.next_boolean());
        add(
            host,
            &ParticleOptions::simple(keys.large_smoke),
            fx::lit_burner_smoke(pos, x, y, z),
        );
        if r.next_int_bound(10) == 0 {
            let tone = fx::lit_burner_crackle(r.next_float(), r.next_float());
            crackle(host, pos, tone);
        }
        let soul = crate::glue::client_state(&*host, event.state).is_some_and(|(_, i)| i.soul);
        if soul {
            if r.next_int_bound(8) == 0 {
                let x = (r.next_double(), r.next_boolean());
                let y = r.next_double();
                let z = (r.next_double(), r.next_boolean());
                let s = fx::lit_burner_soul(pos, x, y, z, r.next_double());
                add(host, &ParticleOptions::simple(keys.soul), s);
            }
        } else if r.next_int_bound(5) == 0 {
            let s = fx::lit_burner_ember(pos, r.next_float(), r.next_float());
            add(host, &ParticleOptions::simple(keys.lava), s);
        }
    }
}

/// A crafter handing its grid on or crafting, as its data told: the phase and its countdown,
/// whether it holds items and whether its crumbs flew this craft.
#[derive(Clone, Copy)]
struct Crafting {
    phase: i32,
    clock: super::crafter::Clock,
    filled: bool,
    burst: bool,
}

thread_local! {
    static RNG: RefCell<Rng> = RefCell::new(Rng::new(0x860F_A11E));
    /// Each stack's crumb (`ItemParticleOption`), resolved once after each resource load; at most
    /// [`CRUMBS_KEPT`].
    static CRUMBS: RefCell<HashMap<String, Option<ParticleOptions>>> = RefCell::new(HashMap::new());
    /// The block each item is, if any (`block_or_item`), asked once after each resource load.
    static BLOCKS: RefCell<HashMap<String, Option<BlockState>>> = RefCell::new(HashMap::new());
    /// Millstones milling, and their input.
    static MILLS: RefCell<HashMap<[i32; 3], String>> = RefCell::new(HashMap::new());
    /// Crushing wheel controllers crushing their input: what, and their crushing speed.
    static CRUSHERS: RefCell<HashMap<[i32; 3], (String, f32)>> = RefCell::new(HashMap::new());
    /// Saws holding items.
    static SAWS: RefCell<HashMap<[i32; 3], ()>> = RefCell::new(HashMap::new());
    /// Crafters handing their grid on or crafting.
    static CRAFTERS: RefCell<HashMap<[i32; 3], Crafting>> = RefCell::new(HashMap::new());
    /// What block entity data told to spawn once, for the next client tick: the data comes
    /// with a host that only reads.
    static PENDING: RefCell<Vec<Pending>> = const { RefCell::new(Vec::new()) };
}

/// A particle told by block entity data.
enum Pending {
    /// The saw at a position cut an item (`PlayEvent`).
    SawCut([i32; 3], String),
    /// A crafter passed its items on: a crit here.
    Crit([f64; 3]),
}

pub(crate) fn random() -> f32 {
    RNG.with_borrow_mut(Rng::next_float)
}

/// The client left its world.
pub fn reset() {
    models_baked();
    MILLS.with_borrow_mut(HashMap::clear);
    CRUSHERS.with_borrow_mut(HashMap::clear);
    SAWS.with_borrow_mut(HashMap::clear);
    CRAFTERS.with_borrow_mut(HashMap::clear);
    PENDING.with_borrow_mut(Vec::clear);
}

/// The resources were loaded again: the items' sprites may have changed.
pub fn models_baked() {
    CRUMBS.with_borrow_mut(HashMap::clear);
    BLOCKS.with_borrow_mut(HashMap::clear);
}

/// A chunk went from the client.
pub fn forget(pos: [i32; 3]) {
    MILLS.with_borrow_mut(|m| m.remove(&pos));
    CRUSHERS.with_borrow_mut(|m| m.remove(&pos));
    SAWS.with_borrow_mut(|m| m.remove(&pos));
    CRAFTERS.with_borrow_mut(|m| m.remove(&pos));
}

/// Stacks with components can be any number.
const CRUMBS_KEPT: usize = 512;

/// `new ItemParticleOption(ParticleTypes.ITEM, stack)` for the stack named `item`.
fn item_crumb(host: &dyn ClientHost, item: &str) -> Option<ParticleOptions> {
    if let Some(known) = CRUMBS.with_borrow(|c| c.get(item).cloned()) {
        return known;
    }
    let options = stacks::stack(host, item, 1).and_then(|s| host.item_particle_options(&s));
    keep_crumb(item, options.clone());
    options
}

fn keep_crumb(item: &str, options: Option<ParticleOptions>) {
    CRUMBS.with_borrow_mut(|c| {
        if c.len() >= CRUMBS_KEPT {
            c.clear();
        }
        c.insert(item.to_owned(), options)
    });
}

/// What the crushing wheels and the saw throw of `item`: its block's crumbs for a block's item
/// (`BlockParticleOption` of its default state), else the item's.
enum Crumb {
    Block(BlockState),
    Item(Box<ParticleOptions>),
}

fn block_or_item(host: &dyn ClientHost, item: &str) -> Option<Crumb> {
    let id = crate::glue::logistics::items::base(item);
    let known = BLOCKS.with_borrow(|b| b.get(id).copied());
    let block = known.unwrap_or_else(|| {
        let block = stacks::key(host, id)
            .and_then(|k| host.item_block(k))
            .and_then(|b| host.block_state_default(b));
        BLOCKS.with_borrow_mut(|b| b.insert(id.to_owned(), block));
        block
    });
    match block {
        Some(state) => Some(Crumb::Block(state)),
        None => item_crumb(host, item).map(|o| Crumb::Item(Box::new(o))),
    }
}

fn level(host: &dyn ClientHost) -> Option<LevelRef> {
    host.level(host.dimension())
}

fn add(host: &mut dyn ClientHost, options: &ParticleOptions, s: Spawn) {
    host.add_particle(options, s.at, s.motion);
}

fn add_crumb(host: &mut dyn ClientHost, crumb: &Crumb, s: Spawn) {
    match crumb {
        Crumb::Item(o) => add(host, o, s),
        Crumb::Block(state) => {
            if let Some(level) = level(host) {
                let source = s.at.map(|v| v.floor() as i32);
                let _ = level.add_terrain_particle(host, *state, source, s.at, s.motion);
            }
        }
    }
}

/// The block at `pos` on this client, when it is one of Create's.
fn block_at(
    host: &dyn ClientHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<(Block, create_engine::parts::StateInfo)> {
    let state = level.block_state(host, pos)?;
    crate::glue::client_state(host, state)
}

/// What a machine's block entity data tells its particles, as it comes (`read`).
pub(super) fn told(event: &mut BlockEntityDataReceivedEvent<'_>) {
    let told = |key: &str| event.tag.get(&key.into()).is_some();
    if told(super::millstone::MILL_KEY) {
        let seen = event.subject.with_view(|v| {
            let item = match kinetics::synced(v.nbt(), super::millstone::MILL_KEY) {
                Some(Tag::String(s)) => s.to_string().ok(),
                _ => None,
            };
            (v.position(), item)
        });
        if let Some((pos, item)) = seen {
            MILLS.with_borrow_mut(|m| match item {
                Some(i) => m.insert(pos, i),
                None => m.remove(&pos),
            });
        }
    }
    if told(super::crusher::HEARD_KEY) {
        let seen = event.subject.with_view(|v| {
            let crushing = match kinetics::synced(v.nbt(), super::crusher::HEARD_KEY) {
                Some(Tag::Compound(c)) => match (c.get(&"I".into()), c.get(&"S".into())) {
                    (Some(Tag::String(i)), Some(Tag::Float(s))) => {
                        i.to_string().ok().map(|i| (i, f32::from_bits(*s)))
                    }
                    _ => None,
                },
                _ => None,
            };
            (v.position(), crushing)
        });
        if let Some((pos, crushing)) = seen {
            CRUSHERS.with_borrow_mut(|m| match crushing {
                Some(c) => m.insert(pos, c),
                None => m.remove(&pos),
            });
        }
    }
    if told(super::saw::SAW_KEY) {
        let seen = event.subject.with_view(|v| {
            let holds = kinetics::synced(v.nbt(), super::saw::SAW_KEY).is_some();
            (v.position(), holds)
        });
        if let Some((pos, holds)) = seen {
            SAWS.with_borrow_mut(|m| {
                if holds {
                    m.insert(pos, ());
                } else {
                    m.remove(&pos);
                }
            });
        }
    }
    if told(super::crafter::CRAFTER_KEY) {
        crafter_told(event);
    }
}

const EXPORTING: i32 = 3;
const WAITING: i32 = 4;
const CRAFTING: i32 = 5;

/// A crafter's phase, its countdown and whether it holds items (`G`), as its data tells.
fn crafter_of(nbt: &Compound) -> Option<(i32, super::crafter::Clock, bool)> {
    let Some(Tag::Compound(c)) = kinetics::synced(nbt, super::crafter::CRAFTER_KEY) else {
        return None;
    };
    let phase = match c.get(&"P".into()) {
        Some(Tag::Int(p)) => *p,
        _ => 0,
    };
    let filled = matches!(c.get(&"G".into()), Some(Tag::List(l)) if !l.is_empty());
    Some((phase, super::crafter::Clock::of(c), filled))
}

/// `MechanicalCrafterBlockEntity.read` on a client: a crafter that held items and has passed
/// them on (`EXPORTING` to `WAITING`) crits between it and the one it points to.
fn crafter_told(event: &mut BlockEntityDataReceivedEvent<'_>) {
    let Some((pos, state, now)) = event
        .subject
        .with_view(|v| (v.position(), v.state(), crafter_of(v.nbt())))
    else {
        return;
    };
    let before = CRAFTERS.with_borrow(|m| m.get(&pos).copied());
    let Some((phase, clock, filled)) = now else {
        CRAFTERS.with_borrow_mut(|m| m.remove(&pos));
        return;
    };
    let burst = before.is_some_and(|b| b.phase == CRAFTING && b.burst) && phase == CRAFTING;
    CRAFTERS.with_borrow_mut(|m| {
        if phase == EXPORTING || phase == CRAFTING {
            m.insert(
                pos,
                Crafting {
                    phase,
                    clock,
                    filled,
                    burst,
                },
            );
        } else {
            m.remove(&pos);
        }
    });
    let Some(before) = before else {
        return;
    };
    if before.phase != EXPORTING || phase != WAITING || !before.filled {
        return;
    }
    let host = event.subject.host();
    let Some((Block::MechanicalCrafter, info)) = crate::glue::client_state(host, state) else {
        return;
    };
    let Some(facing) = info.facing else {
        return;
    };
    let pointing = level(host)
        .and_then(|l| l.block_property(host, pos, "pointing"))
        .and_then(create_engine::crafter::Pointing::read)
        .unwrap_or(create_engine::crafter::Pointing::Up);
    let target = create_engine::crafter::target(facing, pointing);
    let at = fx::crafter_passed(pos, facing, target);
    PENDING.with_borrow_mut(|p| p.push(Pending::Crit(at)));
}

/// `SawBlockEntity.spawnEventParticles`: the saw at `pos` cut `item` (`PlayEvent`).
pub(super) fn saw_cut(pos: [i32; 3], item: &str) {
    PENDING.with_borrow_mut(|p| p.push(Pending::SawCut(pos, item.to_owned())));
}

/// The working machines' particles, each client tick.
pub(super) fn tick(host: &mut dyn ClientHost) {
    for p in PENDING.with_borrow_mut(std::mem::take) {
        match p {
            Pending::SawCut(pos, item) => {
                if let Some(crumb) = block_or_item(&*host, &item) {
                    for s in fx::saw_cut(pos, &mut random) {
                        add_crumb(host, &crumb, s);
                    }
                }
            }
            Pending::Crit(at) => {
                if let Some(keys) = KEYS.get() {
                    host.add_particle(&ParticleOptions::simple(keys.crit), at, [0.0; 3]);
                }
            }
        }
    }
    if !kinetics::client_entities_tick() {
        return;
    }
    let empty = MILLS.with_borrow(HashMap::is_empty)
        && CRUSHERS.with_borrow(HashMap::is_empty)
        && SAWS.with_borrow(HashMap::is_empty)
        && CRAFTERS.with_borrow(HashMap::is_empty);
    if empty {
        return;
    }
    let Some(level) = level(host) else {
        return;
    };
    mills(host, level);
    crushers(host, level);
    saws(host, level);
    crafters(host, level);
}

/// The shaft speed the block entity at `pos` shows, and its data.
fn shown(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<(f32, Compound)> {
    let data = host.block_entity(level, pos)?.data(host)?;
    Some((kinetics::speeds_of(&data)[0], data))
}

/// `MillstoneBlockEntity.tick` on a client: a crumb of its input while it mills.
fn mills(host: &mut dyn ClientHost, level: LevelRef) {
    let all: Vec<([i32; 3], String)> =
        MILLS.with_borrow(|m| m.iter().map(|(p, i)| (*p, i.clone())).collect());
    for (pos, item) in all {
        if !matches!(block_at(&*host, level, pos), Some((Block::Millstone, _))) {
            MILLS.with_borrow_mut(|m| m.remove(&pos));
            continue;
        }
        let speed = shown(&*host, level, pos).map_or(0.0, |s| s.0);
        if speed == 0.0 {
            continue;
        }
        if let Some(o) = item_crumb(&*host, &item) {
            let s = fx::millstone(pos, speed, &mut random);
            add(host, &o, s);
        }
    }
}

/// `CrushingWheelControllerBlockEntity.tick` on a client: four crumbs of its input.
fn crushers(host: &mut dyn ClientHost, level: LevelRef) {
    let all: Vec<([i32; 3], (String, f32))> =
        CRUSHERS.with_borrow(|m| m.iter().map(|(p, c)| (*p, c.clone())).collect());
    for (pos, (item, speed)) in all {
        if !matches!(
            block_at(&*host, level, pos),
            Some((Block::CrushingWheelController, _))
        ) {
            CRUSHERS.with_borrow_mut(|m| m.remove(&pos));
            continue;
        }
        if speed == 0.0 {
            continue;
        }
        let Some(crumb) = block_or_item(&*host, &item) else {
            continue;
        };
        for s in fx::crusher(pos, &mut random) {
            add_crumb(host, &crumb, s);
        }
    }
}

/// `SawBlockEntity.tick` on a client facing up: a crumb of its input where it is cut.
fn saws(host: &mut dyn ClientHost, level: LevelRef) {
    let all: Vec<[i32; 3]> = SAWS.with_borrow(|m| m.keys().copied().collect());
    let now = level.game_time(&*host).unwrap_or(0);
    for pos in all {
        let Some((Block::MechanicalSaw, info)) = block_at(&*host, level, pos) else {
            SAWS.with_borrow_mut(|m| m.remove(&pos));
            continue;
        };
        if info.facing != Some(Dir::Up) {
            continue;
        }
        let Some((speed, data)) = shown(&*host, level, pos) else {
            continue;
        };
        if speed == 0.0 {
            continue;
        }
        let Some(Tag::Compound(c)) = kinetics::synced(&data, super::saw::SAW_KEY) else {
            continue;
        };
        let float = |k: &str| match c.get(&k.into()) {
            Some(Tag::Float(v)) => crate::glue::finite_f32(f32::from_bits(*v)),
            _ => 0.0,
        };
        let item = match c.get(&"Items".into()) {
            Some(Tag::List(l)) => l.first().and_then(|t| match t {
                Tag::Compound(i) => match i.get(&"id".into()) {
                    Some(Tag::String(s)) => s.to_string().ok(),
                    _ => None,
                },
                _ => None,
            }),
            _ => None,
        };
        let Some(item) = item else {
            continue;
        };
        let told_at = match c.get(&"S".into()) {
            Some(Tag::Long(t)) => *t,
            _ => now,
        };
        let crumb = block_or_item(&*host, &item);
        let work = fx::SawWork {
            remaining: fx::saw_remaining(float("R"), speed, now - told_at),
            duration: float("D"),
            applied: matches!(c.get(&"A".into()), Some(Tag::Byte(1))),
            movement: create_engine::saw::movement(info.along_first, speed),
            block: matches!(crumb, Some(Crumb::Block(_))),
        };
        if let (Some(crumb), Some(s)) = (crumb, fx::saw(pos, &work, &mut random)) {
            add_crumb(host, &crumb, s);
        }
    }
}

/// `MechanicalCrafterBlockEntity.tick` on a client while it crafts: crits over its front and,
/// past half its countdown, once, crumbs of what it makes.
fn crafters(host: &mut dyn ClientHost, level: LevelRef) {
    let all: Vec<([i32; 3], Crafting)> =
        CRAFTERS.with_borrow(|m| m.iter().map(|(p, c)| (*p, *c)).collect());
    let now = level.game_time(&*host).unwrap_or(0);
    for (pos, crafting) in all {
        let Some((Block::MechanicalCrafter, info)) = block_at(&*host, level, pos) else {
            CRAFTERS.with_borrow_mut(|m| m.remove(&pos));
            continue;
        };
        if crafting.phase != CRAFTING {
            continue;
        }
        let Some(facing) = info.facing else {
            continue;
        };
        let count_down = crafting.clock.shown(now).0 as f32;
        let Some(keys) = KEYS.get() else {
            return;
        };
        if let Some(at) = fx::crafter_crit(pos, facing, count_down, &mut random) {
            host.add_particle(&ParticleOptions::simple(keys.crit), at, [0.0; 3]);
        }
        if crafting.burst || count_down / 2000.0 >= 0.5 {
            continue;
        }
        let Some(made) = super::client::crafter_makes(&*host, pos) else {
            continue;
        };
        CRAFTERS.with_borrow_mut(|m| {
            if let Some(c) = m.get_mut(&pos) {
                c.burst = true;
            }
        });
        if let Some(o) = item_crumb(&*host, &made) {
            for s in fx::crafter_burst(pos, facing, &mut random) {
                add(host, &o, s);
            }
        }
    }
}

/// `MechanicalMixerBlockEntity.renderParticles`: a crumb of each stack and each fluid in the
/// basin under the mixer at `pos`, spun the way it turns.
pub(super) fn mixer(
    host: &mut dyn ClientHost,
    pos: [i32; 3],
    speed: f32,
    items: &[(String, u32)],
    fluids: &[create_engine::tank::Fluid],
) {
    for (item, _) in items {
        if let Some(o) = item_crumb(&*host, item) {
            let s = fx::mixer_spill(pos, speed, &mut random);
            add(host, &o, s);
        }
    }
    for fluid in fluids {
        if let Some(o) = crate::glue::fluids::fluid_crumb(*fluid) {
            let s = fx::mixer_spill(pos, speed, &mut random);
            add(host, &o, s);
        }
    }
}

/// `BlazeBurnerBlockEntity.spawnParticles` on a client, each tick.
pub(super) fn burner(host: &mut dyn ClientHost, pos: [i32; 3], heat: create_engine::fan::Heat) {
    if heat == create_engine::fan::Heat::None {
        return;
    }
    let Some(level) = level(host) else {
        return;
    };
    let Some(keys) = KEYS.get() else {
        return;
    };
    let above = [pos[0], pos[1] + 1, pos[2]];
    let open = || {
        level.block_state(&*host, above).is_none_or(|state| {
            crate::glue::block_shape(
                level,
                &*host,
                state,
                above,
                crate::platform::BlockShapeKind::Collision,
            )
            .is_none_or(|b| b.is_empty())
        })
    };
    let thrown = fx::burner(pos, heat, open, &mut random);
    for (kind, s) in thrown {
        let key = match kind {
            fx::BurnerFx::LargeSmoke => keys.large_smoke,
            fx::BurnerFx::Flame => keys.flame,
            fx::BurnerFx::SoulFireFlame => keys.soul_fire_flame,
        };
        add(host, &ParticleOptions::simple(key), s);
    }
}

/// A burner's smoke on a moving structure.
pub(super) fn riding_burner(host: &mut dyn ClientHost, at: [f64; 3], by: [f64; 3]) {
    if let (Some(keys), Some(s)) = (KEYS.get(), fx::riding_burner(at, by, &mut random)) {
        add(host, &ParticleOptions::simple(keys.large_smoke), s);
    }
}

/// A message on [`fx::CHANNEL`]: one of the machines' particles the server told of.
pub(super) fn server_message(host: &mut dyn ClientHost, data: &[u8]) {
    let Some(told) = fx::decode(data) else {
        return;
    };
    match told {
        Told::Press { pos, mode, items } => {
            for item in items {
                if let Some(o) = item_crumb(&*host, &item) {
                    for s in fx::press(pos, mode, &mut random) {
                        add(host, &o, s);
                    }
                }
            }
        }
        Told::Splash { pos, fluid } => {
            let crumb = create_engine::tank::Fluid::of_key(&fluid)
                .and_then(crate::glue::fluids::fluid_crumb);
            if let Some(o) = crumb {
                for s in fx::spout_splash(pos, &mut random) {
                    add(host, &o, s);
                }
            }
        }
        Told::Waves { pos } => waves(host, pos),
        Told::Asked { pos, denied } => asked(host, pos, denied),
        Told::Sploosh { pos, fluid } => {
            // The game's own bits of water are grey.
            let water = create_engine::tank::Fluid::of_key(&fluid)
                .filter(|f| *f == create_engine::tank::Fluid::Water)
                .and_then(crate::glue::fluids::fluid_crumb);
            let block = (host.fluid_key(&fluid))
                .and_then(|key| crate::glue::fluids::source_block(&*host, key));
            if let Some(o) = water {
                for s in fx::sploosh(pos, &mut random) {
                    add(host, &o, s);
                }
            } else if let Some(state) = block {
                for s in fx::sploosh(pos, &mut random) {
                    add_crumb(host, &Crumb::Block(state), s);
                }
            }
        }
        Told::Burst { pos, soul } => {
            if let Some(keys) = KEYS.get() {
                let key = if soul {
                    keys.soul_fire_flame
                } else {
                    keys.flame
                };
                for s in fx::burner_burst(pos, &mut random) {
                    add(host, &ParticleOptions::simple(key), s);
                }
            }
        }
    }
}

/// `CatnipServices.NETWORK.sendToClientsAround`: `told` to the players within `range` of `pos`.
pub(crate) fn tell_around(
    lv: &mut crate::glue::server::ServerLevel<'_>,
    pos: [i32; 3],
    range: f64,
    told: &Told,
) {
    let near: Vec<_> = (lv.players().into_iter())
        .filter(|p| {
            p.entity().position(&*lv.host).is_some_and(|at| {
                let d = [0, 1, 2].map(|i| at[i] - f64::from(pos[i]));
                d.iter().map(|v| v * v).sum::<f64>() < range * range
            })
        })
        .collect();
    crate::glue::net::send_to_players(lv.host, &near, fx::CHANNEL, &fx::encode(told));
}

/// A sound of this client's alone in the middle of the block at `pos` (`playAt`).
fn sound(host: &dyn ClientHost, pos: [i32; 3], id: &'static str, volume: f32, pitch: f32) {
    let source = crate::platform::SoundSource::Blocks;
    super::play_locally(host, fx::centre(pos), source, &[(id, volume, pitch)]);
}

/// `WiFiParticle`'s waves from `at`, going down with `down`.
fn waves_from(host: &mut dyn ClientHost, at: [f64; 3], down: bool) {
    if let Some(ty) = WIFI.get() {
        let motion = [1.0, if down { -1.0 } else { 1.0 }, 1.0];
        add(host, &ty.options(()), Spawn { at, motion });
    }
}

/// `PackagerLinkBlockEntity.playEffect` and `StockTickerBlockEntity.playEffect`.
fn waves(host: &mut dyn ClientHost, pos: [i32; 3]) {
    let found = level(host).and_then(|level| block_at(host, level, pos));
    match found {
        Some((Block::StockLink, info)) => {
            sound(host, pos, "create:stock_link", 0.75, 1.25);
            let face = info.face.unwrap_or(create_engine::steam::Face::Floor);
            let facing = info.facing.unwrap_or(Dir::South);
            let (at, down) = create_engine::stock::link_waves(pos, face, facing);
            waves_from(host, at, down);
        }
        Some((Block::StockTicker, _)) => {
            sound(host, pos, "create:stock_link", 1.0, 1.0);
            waves_from(host, fx::centre(pos), false);
        }
        _ => {}
    }
}

/// `RedstoneRequesterBlockEntity.playEffect`.
fn asked(host: &mut dyn ClientHost, pos: [i32; 3], denied: bool) {
    let at = fx::centre(pos);
    if !denied {
        let confirm = create_engine::sound::entry(&create_engine::sound::CONFIRM, 0.5, 1.5);
        super::play_locally(host, at, crate::platform::SoundSource::Players, &confirm);
        sound(host, pos, "create:stock_link", 1.0, 1.0);
        waves_from(host, at, false);
    } else if let Some(keys) = KEYS.get() {
        let deny = create_engine::sound::entry(&create_engine::sound::DENY, 0.5, 1.0);
        super::play_locally(host, at, crate::platform::SoundSource::Players, &deny);
        let s = Spawn {
            at: [at[0], at[1] + 1.0, at[2]],
            motion: [0.0; 3],
        };
        add(host, &ParticleOptions::simple(keys.enchanted_hit), s);
    }
}

/// `WiFiParticle`: 16 pictures in 16 ticks a block over where it starts, or under it upside down,
/// turned to the camera's yaw.
pub(super) struct WiFi;

impl crate::platform::ParticleProvider for WiFi {
    fn create_particle(
        &self,
        spawn: &mut crate::platform::ParticleSpawn<'_, ()>,
        particle: &mut dyn crate::platform::ParticleTickView,
    ) -> Option<Box<dyn crate::platform::CustomParticle>> {
        let down = spawn.velocity[1] < 0.0;
        let [x, y, z] = spawn.position;
        let at = [x, if down { y - 1.0 } else { y + 1.0 }, z];
        particle.set_position(at);
        particle.set_previous_position(at);
        particle.set_velocity([0.0; 3]);
        particle.set_size(0.5);
        particle.set_lifetime(16);
        particle.set_facing(crate::platform::ParticleFacing::AroundY);
        if down {
            particle.set_roll(std::f32::consts::PI);
        }
        particle.set_sprite_from_age();
        Some(Box::new(Waves))
    }
}

struct Waves;

impl crate::platform::CustomParticle for Waves {
    fn tick(
        &mut self,
        particle: &mut dyn crate::platform::ParticleTickView,
        _level: &dyn crate::platform::ParticleLevelView,
    ) {
        particle.set_sprite_from_age();
        particle.advance_age();
    }
}

/// `SpoutBlockEntity.tick` on a client: a drop of what it pours while it fills.
pub fn spout_drip(
    host: &mut dyn ClientHost,
    pos: [i32; 3],
    elapsed: i64,
    fluid: create_engine::tank::Fluid,
) {
    if !fx::spout_drips(elapsed) {
        return;
    }
    if let Some(o) = crate::glue::fluids::fluid_crumb(fluid) {
        add(host, &o, fx::spout_drip(pos));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    const CRAFTER: &str = "create:mechanical_crafter[facing=south,pointing=up]";

    /// Crafting, its countdown standing at `count_down`.
    fn crafting(count_down: i32, burst: bool) -> Crafting {
        let told = Compound::from([
            ("S".into(), Tag::Long(0)),
            ("D".into(), Tag::Int(count_down)),
            ("V".into(), Tag::Int(0)),
        ]);
        Crafting {
            phase: CRAFTING,
            clock: super::super::crafter::Clock::of(&told),
            filled: true,
            burst,
        }
    }

    /// A craft's crumbs fly once past half its countdown, of what it makes, where this client
    /// holds the grid it crafts, which its data no longer tells.
    #[test]
    fn a_craft_bursts_where_its_ingredients_are_known() {
        isolated_assembly(
            "glue::processing::fx::tests::a_craft_bursts_where_its_ingredients_are_known",
            || {
                const STICK: &str = "minecraft:stick";
                let (mut s, world) = TestServer::with_create(&[(CRAFTER, 0)], &[STICK]);
                with_test_world(world, || {
                    let pos = [2, 64, 1];
                    s.container(pos, CRAFTER, 1);
                    let cell = |id: &str| {
                        Tag::List(vec![Tag::Compound(Compound::from([
                            ("x".into(), Tag::Int(0)),
                            ("y".into(), Tag::Int(0)),
                            ("id".into(), Tag::String(id.into())),
                        ]))])
                    };
                    let shown = Compound::from([
                        ("P".into(), Tag::Int(CRAFTING)),
                        ("G".into(), cell(STICK)),
                    ]);
                    let held = cell(STICK);
                    let crumb = ParticleOptions::simple(KEYS.get().unwrap().flame);
                    CRUMBS.with_borrow_mut(|c| c.insert(STICK.into(), Some(crumb.clone())));
                    for (count_down, held, crumbs) in [
                        (900, None, 0),
                        (1500, Some(&held), 0),
                        (900, Some(&held), 10),
                    ] {
                        s.thrown.clear();
                        super::super::client::reset();
                        super::super::client::crafter_shown(&s, pos, Some(&shown), held);
                        CRAFTERS.with_borrow_mut(|m| m.insert(pos, crafting(count_down, false)));
                        for _ in 0..3 {
                            s.game_time += 1;
                            kinetics::set_client_time(Some(s.game_time));
                            tick(&mut s);
                        }
                        let flew = s.thrown.iter().filter(|(o, _)| *o == crumb).count();
                        assert_eq!(flew, crumbs, "{count_down}");
                    }
                });
            },
        );
    }

    /// A crafter that lost its power halfway: told a countdown that stands, its client throws
    /// crits only if it stands in the first half, however long it stood.
    #[test]
    fn a_still_crafter_crits_only_in_its_first_half() {
        isolated_assembly(
            "glue::processing::fx::tests::a_still_crafter_crits_only_in_its_first_half",
            || {
                let (mut s, world) = TestServer::with_create(&[(CRAFTER, 0)], &[]);
                with_test_world(world, || {
                    let pos = [2, 64, 1];
                    s.container(pos, CRAFTER, 1);
                    for (count_down, crits) in [(900, 0), (1500, 20)] {
                        let craft = crafting(count_down, true);
                        CRAFTERS.with_borrow_mut(|m| m.insert(pos, craft));
                        s.thrown.clear();
                        for t in 100..120 {
                            s.game_time = t;
                            kinetics::set_client_time(Some(t + i64::from(count_down)));
                            tick(&mut s);
                        }
                        assert_eq!(s.thrown.len(), crits, "{count_down}");
                    }
                });
            },
        );
    }

    #[test]
    fn only_so_many_crumbs_are_kept() {
        CRUMBS.take();
        for i in 0..=CRUMBS_KEPT {
            keep_crumb(&i.to_string(), None);
            assert_eq!(CRUMBS.with_borrow(HashMap::len), i % CRUMBS_KEPT + 1);
        }
        CRUMBS.take();
    }
}
