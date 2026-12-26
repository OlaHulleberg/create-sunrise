//! The encased fan (`EncasedFanBlockEntity`, `AirCurrent`): its current pushes entities and
//! processes items in it (`FanProcessing`: washing, haunting, smoking, blasting), on the
//! ground and on depots and belts in it; and the nozzle on its front (`NozzleBlockEntity`).
//! The processing types' effects on the other entities in a current (`affectEntity`): blasting
//! and smoking set them alight and hurt them, washing puts them out and hurts endermen, snow
//! golems and blazes, haunting blinds and slows them. Blasting and smoking hurt with
//! Create's `fan_lava` and `fan_fire` damage types. A horse haunted for 100 ticks turns into a skeleton horse made from its
//! saved data (`Haunted`, its progress kept on the horse as Create's `CreateHaunting`).
//! The processing particles of the items in a current (`spawnProcessingParticles`) are sent from
//! here; the clients get the currents to push their own players and draw the air (`super::air`).
//! Other mods' blocks registered as air sources (`create::api::fan::register_air_source`,
//! `IAirCurrentSource`) blow the same currents, by their callback's answer instead of a speed.

use super::{recipes, stacks};
use crate::api::fan as addon;
use crate::glue::addon_calls::Role;
use crate::glue::config;
use crate::glue::logistics::{items, random_angle, upright};
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::glue::server::ServerLevel;
use crate::glue::states;
use crate::glue::world::with_world;
use crate::glue::{nearby, net};
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentError, AttachmentKey, BlockShapeKind,
    BlockState, Compound, Direction, EntityPart, EntityPartState, EntityRef, ItemStack, LevelHost,
    LevelRef, ParticleOptions, PlayerRef, Registrar, ServerHost, SoundSource, Tag,
};
use create_engine::fan::{self, Catalyst, Current, Heat, Kind, Way};
use create_engine::kinetics::{Axis, Dir};
use create_engine::{Block, belt, depot, nozzle, processing};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::RwLock;

/// Each column's fans' currents, as sent.
type Currents = BTreeMap<[i32; 2], Vec<u8>>;

thread_local! {
    /// Per level: the turning fans' currents as last told, by column.
    static LAST_SENT: RefCell<HashMap<usize, Currents>> =
        RefCell::new(HashMap::new());
    static PARTICLE_RNG: RefCell<processing::Rng> = RefCell::new(processing::Rng::new(0xFA2));
    /// Other mods' air sources to ask again before their level's next tick, by level index: a
    /// block changed, a column loaded or a mod called `refresh_air_source`.
    static AIR_SOURCE_CHECKS: RefCell<HashSet<(usize, [i32; 3])>> =
        RefCell::new(HashSet::new());
}

/// The turning fans and their currents (`AirCurrent`, which Create keeps on both sides in its
/// block entity) of each column of the level that has any, as their clients push their own
/// players and draw the air flow (`super::air`): the column, then its fans.
fn currents(dim: usize) -> Currents {
    let mut columns: BTreeMap<[i32; 2], Vec<fan::Seen>> = BTreeMap::new();
    with_world(|w| {
        for (&pos, f) in &w.dims[dim].fans {
            if f.speed != 0.0
                && f.current.max > 0.0
                && let Some(facing) = f.facing
            {
                let here = columns.entry(nearby::column(pos)).or_default();
                here.push(fan::Seen {
                    pos,
                    facing,
                    speed: f.speed,
                    current: f.current.clone(),
                });
            }
        }
    });
    let told = |(column, mut fans): ([i32; 2], Vec<fan::Seen>)| {
        fans.sort_by_key(|f| f.pos);
        (column, super::air::encode(column, &fans))
    };
    columns.into_iter().map(told).collect()
}

fn send_currents(lv: &mut ServerLevel<'_>, players: &[PlayerRef], column: [i32; 2], data: &[u8]) {
    let key = column.map(i32::to_le_bytes).concat();
    net::send_latest_to_players(&mut *lv.host, players, super::air::CHANNEL, &key, data);
}

/// The currents of each column told to the players watching it when they change.
fn tell_currents(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let now = currents(dim);
    let changed: Vec<([i32; 2], Vec<u8>)> = LAST_SENT.with_borrow_mut(|t| {
        let told = t.entry(dim).or_default();
        if *told == now {
            return Vec::new();
        }
        let gone = told.keys().filter(|c| !now.contains_key(*c));
        let mut changed: Vec<_> = gone.map(|&c| (c, super::air::encode(c, &[]))).collect();
        let new = now.iter().filter(|(c, data)| told.get(*c) != Some(*data));
        changed.extend(new.map(|(c, data)| (*c, data.clone())));
        *told = now;
        changed
    });
    for (column, data) in changed {
        let players = lv.watchers([column[0] << 4, 0, column[1] << 4]);
        send_currents(lv, &players, column, &data);
    }
}

/// The currents in `columns`, to `player` who came to see them.
pub(super) fn show_currents(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    columns: &nearby::Columns,
) {
    for (column, data) in currents(lv.dim) {
        if columns.contains(&column) {
            send_currents(lv, &[player], column, &data);
        }
    }
}

fn particle_random() -> f32 {
    PARTICLE_RNG.with_borrow_mut(processing::Rng::next_float)
}

/// `FanProcessingType.spawnProcessingParticles` for an item at `at` being processed by `kind`
/// (Create spawns them on the client, which sees the same items; here the server sends them).
fn processing_particles(lv: &mut ServerLevel<'_>, kind: Kind, at: [f64; 3]) {
    if let Kind::Custom(id) = kind {
        if let Some(handler) = addon::lookup(id) {
            Role::FanType.call(id, "spawn_processing_particles", || {
                handler.spawn_processing_particles(lv.host, lv.level, at);
            });
        }
        return;
    }
    let Some(keys) = super::air::KEYS.get() else {
        return;
    };
    if particle_random() * 8.0 >= 1.0 {
        return;
    }
    let send = |lv: &mut ServerLevel<'_>, options: ParticleOptions, at: [f64; 3], v| {
        let _ = lv
            .level
            .send_particles(&mut *lv.host, &options, None, at, v, 1.0, 0);
    };
    let [x, y, z] = at;
    match kind {
        Kind::Custom(_) => unreachable!(),
        Kind::Blasting => send(
            lv,
            ParticleOptions::simple(keys.large_smoke),
            [x, y + 0.25, z],
            [0.0, 1.0 / 16.0, 0.0],
        ),
        Kind::Haunting => {
            // `offsetRandomly(ZERO, random, 1).multiply(1, .05, 1).normalize().scale(.15)`.
            let o = [1.0, 0.05, 1.0].map(|m| f64::from((particle_random() - 0.5) * 2.0) * m);
            let len = o.iter().map(|v| v * v).sum::<f64>().sqrt();
            let o = if len < 1e-4 {
                [0.0; 3]
            } else {
                o.map(|v| v / len * 0.15)
            };
            let [x, y, z] = [x + o[0], y + o[1], z + o[2]];
            send(
                lv,
                ParticleOptions::simple(keys.soul_fire_flame),
                [x, y + 0.45, z],
                [0.0; 3],
            );
            if particle_random() < 0.5 {
                send(
                    lv,
                    ParticleOptions::simple(keys.smoke),
                    [x, y + 0.25, z],
                    [0.0; 3],
                );
            }
        }
        Kind::Smoking => send(
            lv,
            ParticleOptions::simple(keys.poof),
            [x, y + 0.25, z],
            [0.0, 1.0 / 16.0, 0.0],
        ),
        Kind::Splashing => {
            let spread = || f64::from((particle_random() - 0.5) * 0.5);
            let dust = ParticleOptions::dust(keys.dust, [0.0, 0x55 as f32 / 255.0, 1.0], 1.0);
            let p = [x + spread(), y + 0.5, z + spread()];
            send(lv, dust, p, [0.0, 1.0 / 8.0, 0.0]);
            let p = [x + spread(), y + 0.5, z + spread()];
            send(
                lv,
                ParticleOptions::simple(keys.spit),
                p,
                [0.0, 1.0 / 8.0, 0.0],
            );
        }
    }
}

static ITEM_PROGRESS: RwLock<Option<AttachmentKey<fan::Progress>>> = RwLock::new(None);

fn saved_progress(progress: fan::Progress) -> Option<Compound> {
    Some(Compound::from([
        ("Type".into(), Tag::String(progress.by?.id().into())),
        ("Time".into(), Tag::Int(progress.time)),
    ]))
}

fn load_progress(saved: &Compound) -> Option<fan::Progress> {
    let Tag::String(id) = saved.get(&"Type".into())? else {
        return None;
    };
    let Tag::Int(time) = saved.get(&"Time".into())? else {
        return None;
    };
    Some(fan::Progress {
        by: Some(addon::resolve(&id.to_string_lossy())?),
        time: *time,
    })
}

/// Before the level's block entities tick: other mods' air sources blow (an `IAirCurrentSource`
/// block entity ticks its own current), then nozzles whose source went break.
pub fn begin_tick(lv: &mut ServerLevel<'_>) {
    tick_air_sources(lv);
    check_nozzles(lv);
}

/// The engine's direction of the API's.
fn engine_dir(d: Direction) -> Dir {
    match d {
        Direction::Down => Dir::Down,
        Direction::Up => Dir::Up,
        Direction::North => Dir::North,
        Direction::South => Dir::South,
        Direction::West => Dir::West,
        Direction::East => Dir::East,
    }
}

fn check_air_source(dim: usize, pos: [i32; 3]) {
    AIR_SOURCE_CHECKS.with_borrow_mut(|c| {
        c.insert((dim, pos));
    });
}

/// Before Create's own subsystems hear of a block change at `pos`: a registered air source that
/// went, or became another block, blows no more.
pub(crate) fn air_source_removed(
    level: &dyn LevelHost,
    dim: usize,
    pos: [i32; 3],
    old: BlockState,
    new: BlockState,
) {
    if !addon::has_air_sources() || old == new {
        return;
    }
    let Some(was) = level.state_block(old) else {
        return;
    };
    if level.state_block(new) == Some(was) || addon::air_source_of(was).is_none() {
        return;
    }
    with_world(|w| w.set_addon_air_source(dim, pos, None));
}

/// After Create's own subsystems heard of a block change at `pos`: a registered air source placed
/// there or changed is asked for its current before the level's next tick.
pub(crate) fn air_source_placed(
    level: &dyn LevelHost,
    dim: usize,
    pos: [i32; 3],
    old: BlockState,
    new: BlockState,
) {
    if !addon::has_air_sources() || old == new {
        return;
    }
    if level
        .state_block(new)
        .is_some_and(|block| addon::air_source_of(block).is_some())
    {
        check_air_source(dim, pos);
    }
}

/// A column of `lv` loaded: the registered air sources with a block entity in it are asked for
/// their current before the level's next tick.
pub(crate) fn air_sources_loaded(lv: &ServerLevel<'_>, [cx, cz]: [i32; 2]) {
    if !addon::has_air_sources() {
        return;
    }
    let (x, z) = (cx << 4, cz << 4);
    let found = lv
        .level
        .block_entities(&*lv.host, [x, i32::MIN, z], [x + 16, i32::MAX, z + 16]);
    for pos in found.into_iter().flatten().map(|e| e.pos) {
        let registered = lv
            .block_state(pos)
            .and_then(|state| lv.host.block_state_string(state))
            .is_some_and(|text| addon::air_source_of(states::split(&text).0).is_some());
        if registered {
            check_air_source(lv.dim, pos);
        }
    }
}

/// A column of level `dim` unloaded: what was to be asked there is not.
pub(crate) fn air_sources_unloaded(dim: usize, [cx, cz]: [i32; 2]) {
    AIR_SOURCE_CHECKS.with_borrow_mut(|c| {
        c.retain(|(d, p)| *d != dim || (p[0] >> 4, p[2] >> 4) != (cx, cz));
    });
}

/// The world closed: nothing is left to ask.
pub(super) fn forget_air_source_checks() {
    AIR_SOURCE_CHECKS.with_borrow_mut(HashSet::clear);
}

/// `create::api::fan::refresh_air_source`.
pub(crate) fn refresh_air_source(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    if !addon::has_air_sources() {
        return;
    }
    let dim = crate::glue::world::level_of(level).or_else(|| {
        level
            .dimension()
            .id(host)
            .and_then(crate::glue::world::known_level_index)
    });
    if let Some(dim) = dim {
        check_air_source(dim, pos);
    }
}

/// The registered air source at `pos` as its callback answers now, into the world: its current
/// from that facing, speed and reach, or none when it answers `None`, panics, or is not a
/// registered air source (any more).
fn ask_air_source(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    let answer = (|| {
        if !lv.is_loaded(pos) {
            return None;
        }
        let state = lv.block_state(pos)?;
        let text = lv.host.block_state_string(state)?;
        let (block, properties) = states::split(&text);
        let callback = addon::air_source_of(block)?;
        let data = lv
            .host
            .block_entity(lv.level, pos)
            .and_then(|e| e.data(&*lv.host))
            .unwrap_or_default();
        let query = addon::AirSourceQuery {
            host: &*lv.host,
            level: lv.level,
            pos,
            state,
            properties: &properties,
            data: &data,
        };
        let source = Role::AirSource.call(block, "air_source", || callback(&query))??;
        let facing = engine_dir(source.facing);
        let speed = fan::signed_speed(source.speed, facing, source.pushing);
        Some((facing, speed, source.max_distance))
    })();
    with_world(|w| w.set_addon_air_source(lv.dim, pos, answer));
}

/// Asks the registered air source at `pos` for its current now, when the block there is one.
/// A placement or nozzle check calls this when the source has not been asked yet.
pub(crate) fn ask_registered_air_source(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    let registered = lv
        .block_state(pos)
        .and_then(|state| lv.host.block_state_string(state))
        .is_some_and(|text| addon::air_source_of(states::split(&text).0).is_some());
    if registered {
        ask_air_source(lv, pos);
    }
}

/// The source facing of another mod's air source at `pos` in `dim`, as the engine last asked
/// it: `None` when it answered no source there (or has not been asked yet).
pub(crate) fn addon_source_facing(dim: usize, pos: [i32; 3]) -> Option<Dir> {
    with_world(|w| w.dims[dim].fans.get(&pos).and_then(|f| f.facing)).flatten()
}

/// Other mods' air sources: those to be asked again are, then each source whose turn is due
/// takes it, asked again whenever its current is due to be looked at.
fn tick_air_sources(lv: &mut ServerLevel<'_>) {
    if !addon::has_air_sources() {
        return;
    }
    let dim = lv.dim;
    let checks: HashSet<[i32; 3]> = AIR_SOURCE_CHECKS.with_borrow_mut(|c| {
        let mut mine = HashSet::new();
        c.retain(|&(d, p)| {
            if d == dim {
                mine.insert(p);
                false
            } else {
                true
            }
        });
        mine
    });
    let mut checked: Vec<[i32; 3]> = checks.iter().copied().collect();
    checked.sort_unstable();
    for pos in checked {
        ask_air_source(lv, pos);
    }
    let turns = with_world(|w| w.addon_fan_turns(dim)).unwrap_or_default();
    for (pos, due) in turns {
        if due && !checks.contains(&pos) {
            ask_air_source(lv, pos);
        }
        fan_turn(lv, pos);
    }
}

/// `EncasedFanBlockEntity.tick` at the fan's turn in the level's block-entity order: the
/// current looked at again when due (`AirCurrent.rebuild`), then the depots and belts in it
/// processed (`tickAffectedHandlers`).
pub(crate) fn fan_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some((rebuild, speed, facing, reach, addon)) = with_world(|w| {
        let f = w.dims[dim].fans.get(&pos)?;
        // A type dropped for a panic leaves the current to what is under it.
        let dropped = |kind| matches!(kind, Some(Kind::Custom(id)) if Role::FanType.dropped(id));
        let stale = f.current.segments.iter().any(|(_, _, kind)| dropped(*kind));
        let addon = w.dims[dim].addon_fans.contains(&pos);
        Some((f.rebuild || stale, f.speed, f.facing, f.max_distance, addon))
    })
    .flatten() else {
        return;
    };
    if rebuild {
        let (current, handlers) = match facing {
            Some(facing) if speed != 0.0 => fan_current(lv, pos, facing, speed, reach),
            _ => Default::default(),
        };
        if current.max > 0.0 && !addon {
            crate::glue::advancements::award_placer(lv, pos, "encased_fan");
        }
        with_world(|w| {
            if let Some(f) = w.dims[dim].fans.get_mut(&pos) {
                f.rebuild = false;
                f.changed |= f.current != current;
                f.current = current;
                f.handlers = handlers;
            }
        });
    }
    // The nozzle on its front (`NozzleBlockEntity.tick`): it does something only while its
    // source turns, so it ticks with it (and once more when it stops, to let go). Any air
    // current source holds one: an encased fan or another mod's registered source.
    if let Some(f) = facing {
        tick_nozzle(lv, super::step(pos, f, 1), (speed, f, reach));
    }
    fan_tick(lv, pos, speed, addon);
}

fn fan_tick(lv: &mut ServerLevel<'_>, pos: [i32; 3], speed: f32, addon: bool) {
    let dim = lv.dim;
    if speed == 0.0 {
        return;
    }
    // `entitySearchCooldown`: the entities in the current are looked for every 6th tick.
    let search = with_world(|w| {
        let f = w.dims[dim].fans.get_mut(&pos)?;
        let search = f.search_cooldown == 0;
        f.search_cooldown = if search { 5 } else { f.search_cooldown - 1 };
        Some(search)
    })
    .flatten()
    .unwrap_or(false);
    fan_on_entities(lv, pos, search);
    if !recipes::ready() {
        return;
    }
    fan_on_items(lv, pos, search, addon);
    let handlers = with_world(|w| w.dims[dim].fans.get(&pos).map(|f| f.handlers.clone()))
        .flatten()
        .unwrap_or_default();
    for (at, kind) in handlers {
        let Some(kind) = kind else {
            continue;
        };
        if (fan_on_depot(lv, at, kind) | fan_on_belt(lv, at, kind)) && !addon {
            crate::glue::advancements::award_placer(lv, pos, "fan_processing");
        }
    }
}

/// After the level's block entities ticked: the currents clients must see again.
pub fn end_tick(lv: &mut ServerLevel<'_>) {
    tell_currents(lv);
}

/// Nozzles whose neighbour changed break, with their drops, when the block behind them is no
/// longer an air source facing their way (`NozzleBlock.neighborChanged`, `canSurvive`): an
/// encased fan, or another mod's registered source (which holds its nozzle while it is off).
fn check_nozzles(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let checks = with_world(|w| {
        let c = &mut w.dims[dim].nozzle_checks;
        if c.is_empty() {
            Vec::new()
        } else {
            std::mem::take(c)
        }
    })
    .unwrap_or_default();
    for pos in checks {
        let Some(facing) = lv.facing_of(pos, Block::Nozzle) else {
            continue;
        };
        let behind = super::step(pos, facing, -1);
        if !lv.is_loaded(behind) {
            // What stands there didn't change. Java's `getBlockEntity` would load it and find it.
            continue;
        }
        let fan = lv.facing_of(behind, Block::EncasedFan).or_else(|| {
            let state = lv.block_state(behind)?;
            let text = lv.host.block_state_string(state)?;
            let (block, _) = states::split(&text);
            addon::air_source_of(block)?;
            addon_source_facing(dim, behind).or_else(|| {
                // A source without a block entity may not have been asked since its column
                // loaded, or its mod has not refreshed it: ask it now, then decide.
                ask_air_source(lv, behind);
                addon_source_facing(dim, behind)
            })
        });
        if !nozzle::survives(facing, fan) {
            lv.destroy_block(pos, true);
        }
    }
}

/// An entity that is not an item, as the fan and the nozzle push it.
struct Pushed {
    entity: EntityRef,
    at: [f64; 3],
    velocity: [f64; 3],
    min: [f64; 3],
    max: [f64; 3],
    sneaking: bool,
    /// `isPlayerCreativeFlying` (and a spectator's flight).
    flying: bool,
    riding: bool,
    player: bool,
}

/// The entities but items in `lo`..`hi`.
fn others_in(lv: &mut ServerLevel<'_>, lo: [f64; 3], hi: [f64; 3]) -> Vec<Pushed> {
    let found = lv.level.entities_in(&*lv.host, lo, hi).unwrap_or_default();
    let mut out = Vec::new();
    for entity in found {
        if lv.host.item_entity(entity).is_some() {
            continue;
        }
        let player = entity.kind(&*lv.host).map(|k| k.name(&*lv.host)).as_deref()
            == Some("minecraft:player");
        let flying = if player {
            entity
                .uuid(&mut *lv.host)
                .and_then(|u| lv.host.player(u))
                .and_then(|p| p.abilities(&*lv.host))
                .is_some_and(|a| a.flying && a.instabuild)
        } else {
            false
        };
        let host = &*lv.host;
        let (Some([min, max]), Some(at)) = (entity.bounding_box(host), entity.position(host))
        else {
            continue;
        };
        out.push(Pushed {
            entity,
            at,
            velocity: entity.delta_movement(host).unwrap_or_default(),
            min,
            max,
            sneaking: entity.is_shift_key_down(host).unwrap_or(false),
            flying,
            riding: entity.vehicle(host).is_some(),
            player,
        });
    }
    out
}

/// `NozzleBlockEntity.tick` for the nozzle at `pos` on the front of a ticking source (`fan`: its
/// speed, facing and own reach): every sixth tick it looks for the entities within half its range
/// that it sees (`lazyTick`, `canSee` through whole blocks); then it takes its range from the
/// source (`calcRange`, `fan::reach`) and pushes (or pulls) each caught one by
/// `(range - distance)` along the line from its centre, 1/128 for items and 1/32 for anything
/// else a tick, forgetting its fall (`fallDistance = 0`). Sneaking players and flyers are let
/// go. Pulling more than 256 discards the items and mobs it holds, after a power 2 explosion that
/// breaks no block (`Level.explode`).
fn tick_nozzle(lv: &mut ServerLevel<'_>, pos: [i32; 3], fan: (f32, Dir, Option<f32>)) {
    use nozzle::{Push, Target};
    let dim = lv.dim;
    let Some(mut n) = with_world(|w| w.dims[dim].nozzles.remove(&pos)).flatten() else {
        return;
    };
    if n.facing != fan.1 {
        with_world(|w| w.dims[dim].nozzles.insert(pos, n));
        return;
    }
    let reach = |range: f32| {
        let c = nozzle::center(pos);
        let r = f64::from(range);
        (c.map(|v| v - r), c.map(|v| v + r))
    };
    if n.lazy_due() && n.range != 0.0 {
        let (lo, hi) = nozzle::search_box(pos, n.range);
        let mut seen: Vec<(Target, [f64; 3])> = Vec::new();
        let (rlo, rhi) = reach(n.range);
        let mut alive: Vec<Target> = Vec::new();
        let items = lv.items_in(rlo, rhi);
        for d in &items {
            alive.push(Target::Item(d.id()));
            if belt::item_touches(d.at, lo, hi) {
                seen.push((Target::Item(d.id()), d.at));
            }
        }
        let others = others_in(lv, rlo, rhi);
        for e in &others {
            let t = Target::Entity(e.entity.id());
            alive.push(t);
            // Sneaking players and flyers are skipped.
            if e.sneaking || e.flying {
                continue;
            }
            if (0..3).all(|a| e.min[a] < hi[a] && e.max[a] > lo[a]) {
                seen.push((t, e.at));
            }
        }
        for (t, at) in seen {
            n.look_at(pos, t, at, || {
                nozzle::sees(pos, at, |p| p != pos && lv.blocked(p))
            });
        }
        n.entities.retain(|t| alive.contains(t));
        if nozzle::overloaded(n.pushing, n.entities.len()) {
            // `level.explode(.., 2, ExplosionInteraction.NONE)`, then what it held vanishes.
            lv.explode_sparing_blocks(nozzle::center(pos), 2.0);
            let gone = std::mem::take(&mut n.entities);
            for d in &items {
                if gone.contains(&Target::Item(d.id())) {
                    lv.set_dropped(d, None, d.velocity);
                }
            }
            for e in &others {
                if gone.contains(&Target::Entity(e.entity.id())) {
                    e.entity.discard(&mut *lv.host);
                }
            }
        }
    }
    n.update_range(Some(fan), &config::rules());
    if !n.entities.is_empty() {
        let (range, pushing) = (n.range, n.pushing);
        let (lo, hi) = reach(range);
        let mut released: Vec<Target> = Vec::new();
        let mut found: Vec<Target> = Vec::new();
        for d in lv.items_in(lo, hi) {
            let t = Target::Item(d.id());
            if !n.entities.contains(&t) {
                continue;
            }
            found.push(t);
            match nozzle::push(pos, range, pushing, d.at, true, false) {
                Push::Release => released.push(t),
                Push::Hold => {}
                Push::Add(add) => {
                    let v = d.velocity;
                    let motion = [v[0] + add[0], v[1] + add[1], v[2] + add[2]];
                    lv.set_dropped(&d, Some(d.stack.clone()), motion);
                }
            }
        }
        if n.entities.iter().any(|t| !t.is_item()) {
            for e in others_in(lv, lo, hi) {
                let t = Target::Entity(e.entity.id());
                if !n.entities.contains(&t) {
                    continue;
                }
                found.push(t);
                match nozzle::push(pos, range, pushing, e.at, false, e.sneaking || e.flying) {
                    Push::Release => released.push(t),
                    Push::Hold => {}
                    Push::Add(add) => {
                        let v = e.velocity;
                        stacks::set_velocity(
                            &mut *lv.host,
                            e.entity,
                            [v[0] + add[0], v[1] + add[1], v[2] + add[2]],
                        );
                        let _ = e.entity.reset_fall_distance(&mut *lv.host);
                    }
                }
            }
        }
        // Gone, or out of the box and so out of range: let go.
        n.entities
            .retain(|t| found.contains(t) && !released.contains(t));
    }
    with_world(|w| w.dims[dim].nozzles.insert(pos, n));
}

/// `AirCurrent.tickAffectedEntities` for items: those its search caught (every 6th tick) and
/// still in its box are pushed along the current, and processed by the type at their distance
/// (`FanProcessing.applyProcessing`): the first result replaces the stack, the others are
/// dropped beside it with its motion, none discards it.
fn fan_on_items(lv: &mut ServerLevel<'_>, pos: [i32; 3], search: bool, addon: bool) {
    let dim = lv.dim;
    let Some((facing, speed, current)) = with_world(|w| {
        let f = w.dims[dim].fans.get(&pos)?;
        Some((f.facing?, f.speed, f.current.clone()))
    })
    .flatten() else {
        return;
    };
    let Some((lo, hi)) = fan::bounds(pos, facing, current.max) else {
        return;
    };
    let items = lv.items_in(lo, hi);
    let caught: Vec<u32> = if search {
        let ids: Vec<u32> = items.iter().map(|i| i.id()).collect();
        with_world(|w| {
            if let Some(f) = w.dims[dim].fans.get_mut(&pos) {
                f.caught = ids.clone();
            }
        });
        ids
    } else {
        with_world(|w| w.dims[dim].fans.get(&pos).map(|f| f.caught.clone()))
            .flatten()
            .unwrap_or_default()
    };
    if items.is_empty() {
        return;
    }
    let flow = if current.pushing {
        facing
    } else {
        facing.opposite()
    };
    let centre = pos.map(|v| f64::from(v) + 0.5);
    let mut rng =
        processing::Rng::new(lv.game_time() as u64 ^ (pos[0] as u64) << 16 ^ pos[2] as u64);
    for d in items {
        if !caught.contains(&d.id()) {
            continue;
        }
        let distance = (0..3)
            .map(|a| (d.at[a] - centre[a]).powi(2))
            .sum::<f64>()
            .sqrt();
        let motion = fan::push(flow, speed, current.max, distance, d.velocity, false);
        let mut d = d;
        let mut next = Some(d.stack.clone());
        if let Some(kind) = current.type_at(fan::aligned_distance(d.at, pos, facing) as f32) {
            processing_particles(lv, kind, d.at);
            // The particle callback gets the host: it may have changed the stack or taken it.
            let Some(now) = lv.dropped(d.id()) else {
                continue;
            };
            d = now;
            next = apply_to_loose(lv, pos, kind, &d, motion, &mut rng, addon);
        }
        lv.set_dropped(&d, next, motion);
    }
}

/// `FanProcessing.applyProcessing` on loose item `d` in the current of the fan at `pos`, one
/// tick: its stack next (None: it is gone). The first result replaces the stack and keeps its
/// progress; the others are new item entities beside it with `motion` and no progress
/// (`new ItemEntity`); no result discards it. Only a conversion with results awards the fan's
/// placer, as `applyProcessing` answers false for an item burnt up.
fn apply_to_loose(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    kind: Kind,
    d: &stacks::Dropped,
    motion: [f64; 3],
    rng: &mut processing::Rng,
    addon: bool,
) -> Option<ItemStack> {
    let Some(mut out) = process_loose(lv, kind, d, rng) else {
        return Some(d.stack.clone());
    };
    if out.is_empty() {
        return None;
    }
    if !addon {
        crate::glue::advancements::award_placer(lv, pos, "fan_processing");
    }
    let (first, n) = out.remove(0);
    for (i, c) in out {
        if let Some(stack) = items::stack_of(lv.host, &i, u32::from(c)) {
            let _ = lv.level.spawn_item_with_motion(
                &mut *lv.host,
                d.at[0],
                d.at[1],
                d.at[2],
                stack,
                motion,
                0,
            );
        }
    }
    items::stack_of(&*lv.host, &first, u32::from(n))
}

fn process_loose(
    lv: &mut ServerLevel<'_>,
    kind: Kind,
    dropped: &stacks::Dropped,
    rng: &mut processing::Rng,
) -> Option<Vec<(String, u8)>> {
    let key = ITEM_PROGRESS
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .clone()?;
    let stack = &dropped.stack;
    let holder = crate::platform::Holder::Entity(dropped.entity.id());
    let mut progress = key
        .get_existing(lv.host, holder, |progress| progress.copied())
        .ok()
        .flatten()
        .unwrap_or_default();
    let can = (progress.by == Some(kind) && progress.time >= -1) || can_process(lv, kind, stack);
    if !fan::entity_can(&progress, kind, can) {
        return None;
    }
    let done = fan::advance_entity(
        &mut progress,
        kind,
        stack.count(),
        config::rules().fan_processing_time,
    );
    let _ = key.set(lv.host, holder, progress);
    done.then(|| process(lv, kind, stack, rng)).flatten()
}

fn can_process(lv: &ServerLevel<'_>, kind: Kind, stack: &ItemStack) -> bool {
    let item = stacks::id(lv.host, stack);
    if let Kind::Custom(id) = kind {
        return addon::lookup(id).is_some_and(|handler| {
            let item = addon::FanItem {
                host: lv.host,
                level: lv.level,
                stack,
                item: &item,
            };
            Role::FanType.call(id, "can_process", || handler.can_process(&item)) == Some(true)
        });
    }
    recipes::with(|recipes| fan::can_process(kind, &item, fire_resistant(lv, stack), recipes.fan()))
        == Some(true)
}

/// None, which keeps the stack as it is, also when the handler panicked.
fn process_custom(lv: &ServerLevel<'_>, id: &str, stack: &ItemStack) -> Option<Vec<ItemStack>> {
    let item = stacks::id(lv.host, stack);
    let handler = addon::lookup(id)?;
    let input = addon::FanItem {
        host: lv.host,
        level: lv.level,
        stack,
        item: &item,
    };
    let results = Role::FanType.call(id, "process", || handler.process(&input))??;
    results
        .into_iter()
        .map(|output| {
            if output.count() == 0 || items::id_of(lv.host, &output) == "minecraft:air" {
                return None;
            }
            let key = items::key_of(lv.host, &output);
            // A stack must fit its own limit and its item's default one: the belts, depots and
            // drops it goes to stack by the item's.
            let default_limit = u32::from(items::stack_limit(lv.host, &key));
            let own_limit = output
                .components()
                .and_then(
                    |c| match c.as_nbt().get(&"minecraft:max_stack_size".into()) {
                        Some(Tag::Int(limit)) => u32::try_from(*limit).ok(),
                        _ => None,
                    },
                )
                .map_or(default_limit, |limit| limit.clamp(1, 64));
            if output.count() > own_limit.min(default_limit) {
                log::warn!(
                    "create: fan processing type {id} gave {} of {} from {item}, past its stack \
                     limit ({own_limit}) or its item's default one ({default_limit}): the \
                     conversion is refused",
                    output.count(),
                    items::id_of(lv.host, &output),
                );
                return None;
            }
            items::stack_of(lv.host, &key, output.count())?;
            Some(output)
        })
        .collect()
}

fn process(
    lv: &ServerLevel<'_>,
    kind: Kind,
    stack: &ItemStack,
    rng: &mut processing::Rng,
) -> Option<Vec<(String, u8)>> {
    if let Kind::Custom(id) = kind {
        return Some(
            process_custom(lv, id, stack)?
                .into_iter()
                .map(|output| (items::key_of(lv.host, &output), output.count() as u8))
                .collect(),
        );
    }
    let item = stacks::id(lv.host, stack);
    recipes::with(|recipes| {
        fan::process(
            kind,
            &item,
            stack.count().min(255) as u8,
            recipes.fan(),
            |id| stacks::limit(lv.host, id),
            rng,
        )
    })
    .flatten()
}

fn process_for_belt(
    lv: &ServerLevel<'_>,
    kind: Kind,
    stack: &ItemStack,
    rng: &mut processing::Rng,
) -> Option<Vec<(String, u8, Option<create_engine::sequenced::Progress>)>> {
    if let Kind::Custom(id) = kind {
        return Some(
            process_custom(lv, id, stack)?
                .into_iter()
                .map(|output| {
                    let count = output.count() as u8;
                    let (item, progress) = crate::glue::logistics::belt_name(lv.host, &output);
                    (item, count, progress)
                })
                .collect(),
        );
    }
    Some(
        process(lv, kind, stack, rng)?
            .into_iter()
            .map(|(item, count)| (item, count, None))
            .collect(),
    )
}

/// Whether a stack's item resists fire (`DataComponents.DAMAGE_RESISTANT` with `is_fire`).
fn fire_resistant(lv: &ServerLevel<'_>, stack: &ItemStack) -> bool {
    lv.host
        .item_default_component(stack.item(), "minecraft:damage_resistant")
        .is_some()
}

/// `AirCurrent.tickAffectedEntities` for every entity but items (mobs, players, minecarts,
/// boats, armor stands): those its search caught (`search`, every 6th tick) and still in its box
/// are pushed along the current as items are (`setDeltaMovement`) and forget their fall
/// (`fallDistance = 0`). A rider moves with its vehicle (`rideTick` zeroes its motion), so it is
/// left alone. A player's motion is its client's (`super::air` pushes it there, as Create's
/// client does); here a player only forgets its fall. A flying creative player is let go
/// (`isPlayerCreativeFlying`).
fn fan_on_entities(lv: &mut ServerLevel<'_>, pos: [i32; 3], search: bool) {
    let dim = lv.dim;
    let Some((facing, speed, current, none)) = with_world(|w| {
        let f = w.dims[dim].fans.get(&pos)?;
        Some((f.facing?, f.speed, f.current.clone(), f.others.is_empty()))
    })
    .flatten() else {
        return;
    };
    let (max, pushing) = (current.max, current.pushing);
    for &(start, end, kind) in &current.segments {
        if let Some(Kind::Custom(id)) = kind
            && let Some(handler) = addon::lookup(id)
        {
            for offset in start.min(end) + 1..=start.max(end) {
                let at = super::step(pos, facing, offset);
                if lv.is_loaded(at) {
                    Role::FanType.call(id, "affect_block", || {
                        handler.affect_block(lv.host, lv.level, at);
                    });
                }
            }
        }
    }
    // Nothing caught and no search this tick: nothing to look at.
    if none && !search {
        return;
    }
    let Some((lo, hi)) = fan::bounds(pos, facing, max) else {
        return;
    };
    let inside = others_in(lv, lo, hi);
    let others: Vec<u32> = if search {
        let ids: Vec<u32> = inside.iter().map(|e| e.entity.id()).collect();
        with_world(|w| {
            if let Some(f) = w.dims[dim].fans.get_mut(&pos) {
                f.others = ids.clone();
            }
        });
        ids
    } else {
        with_world(|w| w.dims[dim].fans.get(&pos).map(|f| f.others.clone()))
            .flatten()
            .unwrap_or_default()
    };
    let flow = if pushing { facing } else { facing.opposite() };
    let centre = pos.map(|v| f64::from(v) + 0.5);
    for e in inside {
        let id = e.entity.id();
        if !others.contains(&id) || e.riding {
            continue;
        }
        // `isPlayerCreativeFlying`: let go until the next search.
        if e.flying {
            with_world(|w| {
                if let Some(f) = w.dims[dim].fans.get_mut(&pos) {
                    f.others.retain(|o| *o != id);
                }
            });
            continue;
        }
        let distance = (0..3)
            .map(|a| (e.at[a] - centre[a]).powi(2))
            .sum::<f64>()
            .sqrt();
        // A player's motion is its client's: the server's copy is not written or synced.
        if !e.player {
            let motion = fan::push(flow, speed, max, distance, e.velocity, e.sneaking);
            stacks::set_velocity(&mut *lv.host, e.entity, motion);
        }
        let _ = e.entity.reset_fall_distance(&mut *lv.host);
        // `getTypeAt(alignedDistanceToFace)`, then `affectEntity`.
        if let Some(kind) = current.type_at(fan::aligned_distance(e.at, pos, facing) as f32) {
            affect_entity(lv, e.entity, kind);
        }
    }
}

/// `FanProcessingType.affectEntity` on the server, for an entity (not an item) in a current.
fn affect_entity(lv: &mut ServerLevel<'_>, entity: EntityRef, kind: Kind) {
    let host = &mut *lv.host;
    // `igniteForSeconds`: at least that many ticks of fire.
    let ignite = |host: &mut dyn crate::platform::ServerHost, ticks: i32| {
        if entity.fire_ticks(&*host).unwrap_or(0) < ticks {
            entity.set_remaining_fire_ticks(host, ticks);
        }
    };
    match kind {
        Kind::Custom(id) => {
            if let Some(handler) = addon::lookup(id) {
                Role::FanType.call(id, "affect_entity", || {
                    handler.affect_entity(host, lv.level, entity);
                });
            }
        }
        // `BlastingType`: 10 s of fire and 4 lava damage (`fanLava`), unless fire-immune.
        Kind::Blasting => {
            if entity.fire_immune(&*host) != Some(true) {
                ignite(host, 200);
                let _ = entity.hurt(host, "create:fan_lava", 4.0, None, None);
            }
        }
        // `SmokingType`: 2 s of fire and 2 fire damage (`fanFire`), unless fire-immune.
        Kind::Smoking => {
            if entity.fire_immune(&*host) != Some(true) {
                ignite(host, 40);
                let _ = entity.hurt(host, "create:fan_fire", 2.0, None, None);
            }
        }
        // `SplashingType`: drowning hurts endermen, snow golems and blazes; a burning entity is
        // put out with the extinguish sound (0.7, 1.6 ± 0.4: `Entity.extinguishFire`'s).
        Kind::Splashing => {
            let kind = entity.kind(&*host).map(|k| k.name(&*host));
            if matches!(
                kind.as_deref(),
                Some("minecraft:enderman" | "minecraft:snow_golem" | "minecraft:blaze")
            ) {
                let _ = entity.hurt(host, "minecraft:drown", 2.0, None, None);
            }
            if entity.fire_ticks(&*host).unwrap_or(0) > 0 {
                entity.extinguish_fire(host);
            }
        }
        // `HauntingType`: Blindness for 30 ticks and Slowness II for 20, without particles or
        // icons (`MobEffectInstance(.., false, false)`).
        Kind::Haunting => {
            let Some(living) = host.living(entity) else {
                return;
            };
            for (effect, ticks, amplifier) in [
                ("minecraft:blindness", 30, 0),
                ("minecraft:slowness", 20, 1),
            ] {
                if let Some(key) = host.effect_key(effect) {
                    living.add_effect(
                        host,
                        &crate::platform::ActiveEffect::new(
                            key, ticks, amplifier, false, false, false,
                        ),
                    );
                }
            }
            haunt_horse(lv, entity);
        }
    }
}

/// The key of a horse's haunting progress (`getPersistentData().getInt("CreateHaunting")`),
/// issued when the attachment is registered.
static HAUNTING: RwLock<Option<AttachmentKey<u32>>> = RwLock::new(None);

/// Registers the haunting progress, saved with the horse, and the Part that keeps it.
pub(super) fn register(r: &mut dyn Registrar) {
    let descriptor = AttachmentDescriptor::new("create:fan_processing", fan::Progress::default)
        .serialize(AttachmentCodec {
            encode: |progress, _| Ok(saved_progress(*progress)),
            decode: |saved, _| Ok(load_progress(saved).unwrap_or_default()),
        });
    match r.register_attachment_type(descriptor) {
        Ok(key) => *ITEM_PROGRESS.write().unwrap_or_else(|err| err.into_inner()) = Some(key),
        Err(err) => crate::create_log!("[create] declaring fan processing: {err:?}"),
    }
    let descriptor =
        AttachmentDescriptor::<u32>::new("create:haunting", || 0).serialize(AttachmentCodec {
            encode: |n, _| {
                Ok(Some(
                    [("CreateHaunting".into(), Tag::Int(*n as i32))].into(),
                ))
            },
            decode: |saved: &Compound, _| match saved.get(&"CreateHaunting".into()) {
                Some(Tag::Int(n)) => Ok((*n).max(0) as u32),
                _ => Err(AttachmentError::Decode),
            },
        });
    let key = match r.register_attachment_type(descriptor) {
        Ok(key) => key,
        Err(e) => {
            crate::create_log!("[create] declaring haunting: {e:?}");
            return;
        }
    };
    *HAUNTING
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(key.clone());
    if let Err(e) = r.entity_part_with_state("minecraft:horse", Haunted { key }) {
        crate::create_log!("[create] the haunted horse's progress is refused: {e:?}");
    }
}

/// Keeps the haunting progress on each horse (`HauntingType.affectEntity`'s `Horse`).
pub struct Haunted {
    key: AttachmentKey<u32>,
}
#[crate::platform::sunrise_part]
impl EntityPart for Haunted {}
impl EntityPartState for Haunted {
    type Data = u32;
    fn state_key(&self) -> &AttachmentKey<u32> {
        &self.key
    }
}

/// `HauntingType.affectEntity` for a horse: 100 ticks in a haunting current, with the soul
/// escape sound every 10th rising in pitch, then the extinguish sound and a skeleton horse from
/// the horse's saved data (its UUID left out) where it stood, its armour dropped, the horse gone.
fn haunt_horse(lv: &mut ServerLevel<'_>, entity: EntityRef) {
    let host = &mut *lv.host;
    if entity.kind(&*host).map(|k| k.name(&*host)).as_deref() != Some("minecraft:horse") {
        return;
    }
    let Some(at) = entity.position(&*host) else {
        return;
    };
    let block = at.map(|v| v.floor() + 0.5);
    let Some(key) = HAUNTING
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
    else {
        return;
    };
    let Ok(progress) = Haunted { key }.edit_state(host, entity, |_, _tx, n| {
        let was = *n;
        if was < 100 {
            *n = was + 1;
        }
        was
    }) else {
        return;
    };
    if progress < 100 {
        if progress % 10 == 0 {
            let pitch = 1.5 * progress as f32 / 100.0;
            let _ = lv.level.play_sound(
                &mut *lv.host,
                "minecraft:particle.soul_escape",
                block,
                SoundSource::Neutral,
                1.0,
                pitch,
                None,
            );
        }
        return;
    }
    let _ = lv.level.play_sound(
        &mut *lv.host,
        "minecraft:block.fire.extinguish",
        block,
        SoundSource::Neutral,
        1.25,
        0.65,
        None,
    );
    let host = &mut *lv.host;
    let Some(mut saved) = entity.nbt(host) else {
        return;
    };
    saved.remove(&"UUID".into());
    // `getBodyArmorItem`: the horse's body slot (`equipment.body`), dropped where it stood.
    let armour = match saved.get(&"equipment".into()) {
        Some(Tag::Compound(e)) => match e.get(&"body".into()) {
            Some(Tag::Compound(body)) => ItemStack::from_nbt(&*host, body),
            _ => None,
        },
        _ => None,
    };
    if let Some(armour) = armour {
        let _ = lv
            .level
            .spawn_item(&mut *lv.host, at[0], at[1], at[2], armour, 10);
    }
    // `EntityType.SKELETON_HORSE.create`, then `deserializeNBT` of the horse's data.
    let spawned = lv
        .level
        .summon(
            &mut *lv.host,
            "minecraft:skeleton_horse",
            at,
            Compound::new(),
        )
        .ok()
        .flatten();
    if let Some(s) = spawned {
        s.merge_nbt(&mut *lv.host, saved);
    }
    entity.discard(&mut *lv.host);
}

/// The depots and belts in a current, with the processing type each is in.
type Handlers = Vec<([i32; 3], Option<Kind>)>;

/// `AirCurrent.getFlowLimit` from `pos` along `facing`, up to `max` blocks.
pub(crate) fn flow_limit_from(lv: &ServerLevel<'_>, pos: [i32; 3], facing: Dir, max: f32) -> f32 {
    let way = |i: i32| {
        let p = super::step(pos, facing, i);
        if !lv.is_loaded(p) {
            return Way::Unloaded;
        }
        if lv.block_tagged(p, "create:fan_transparent") {
            return Way::Open;
        }
        let shape = lv.shape(p, BlockShapeKind::Collision);
        if shape.is_empty() {
            Way::Open
        } else if shape.len() == 1 && shape[0] == [0.0, 0.0, 0.0, 1.0, 1.0, 1.0] {
            Way::Full
        } else {
            Way::Depth(max_depth(&shape, facing))
        }
    };
    fan::flow_limit(max, way)
}

/// `AirCurrent.rebuild` and `findAffectedHandlers` for the fan at `pos`, reaching as far as
/// `reach` (another mod's source's own `getMaxDistance`) or its speed says.
fn fan_current(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    facing: Dir,
    speed: f32,
    reach: Option<f32>,
) -> (Current, Handlers) {
    let dim = lv.dim;
    let at = |i: i32| super::step(pos, facing, i);
    let max = flow_limit_from(lv, pos, facing, fan::reach(reach, speed, &config::rules()));
    let flow = Some(crate::glue::interaction::values::direction(
        fan::flow_direction(speed, facing),
    ));
    let current = Current::build(max, fan::pushing(speed, facing), |i| {
        catalyst_at(lv, at(i), flow)
    });
    let mut handlers = Vec::new();
    for i in 1..=current.limit() {
        let segment = current.type_at((i - 1) as f32);
        for below in 0..2 {
            let p = at(i);
            let p = [p[0], p[1] - below, p[2]];
            if super::takes_from_side(dim, p) {
                handlers.push((p, catalyst_at(lv, p, flow).or(segment)));
            }
            if facing.axis() == Axis::Y {
                break;
            }
        }
    }
    (current, handlers)
}

/// `AirCurrent.findMaxDepth`: how far air gets into a shape (its boxes) going `facing`,
/// sampled at five points of the face; infinite where a sample finds a hole.
fn max_depth(shape: &[[f64; 6]], facing: Dir) -> f32 {
    let axis = match facing.axis() {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    };
    let (u, v) = match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let positive = facing.positive();
    let mut depth = 0.0f64;
    for (a, b) in [
        (0.25, 0.25),
        (0.25, 0.75),
        (0.5, 0.5),
        (0.75, 0.25),
        (0.75, 0.75),
    ] {
        let hit = shape
            .iter()
            .filter(|s| s[u] <= a && a <= s[u + 3] && s[v] <= b && b <= s[v + 3]);
        let d = if positive {
            let min = hit.map(|s| s[axis]).fold(f64::INFINITY, f64::min);
            if min == f64::INFINITY {
                return f32::INFINITY;
            }
            min
        } else {
            let max = hit.map(|s| s[axis + 3]).fold(f64::NEG_INFINITY, f64::max);
            if max == f64::NEG_INFINITY {
                return f32::INFINITY;
            }
            1.0 - max
        };
        depth = depth.max(d);
    }
    depth as f32
}

/// `FanProcessingType.getAt` at a block: its fluid and the catalyst block tags with the state
/// properties they check (a campfire's `lit`, a blaze burner's `blaze` and `flame_type`). An
/// addon type is told the way the air flows through it (`direction`).
fn catalyst_at(lv: &ServerLevel<'_>, p: [i32; 3], direction: Option<Direction>) -> Option<Kind> {
    let fluid_key = lv
        .level
        .fluid_state(&*lv.host, p)
        .filter(|f| f.amount > 0)
        .map(|f| f.fluid);
    catalyst_with_fluid(lv, p, fluid_key, direction)
}

fn catalyst_with_fluid(
    lv: &ServerLevel<'_>,
    p: [i32; 3],
    fluid_key: Option<crate::platform::FluidKey>,
    direction: Option<Direction>,
) -> Option<Kind> {
    let fluid = fluid_key.map(|key| key.name(lv.host));
    let mut c = Catalyst {
        water: matches!(
            fluid.as_deref(),
            Some("minecraft:water" | "minecraft:flowing_water")
        ),
        lava: matches!(
            fluid.as_deref(),
            Some("minecraft:lava" | "minecraft:flowing_lava")
        ),
        splashing: lv.block_tagged(p, "create:fan_processing_catalysts/splashing"),
        haunting: lv.block_tagged(p, "create:fan_processing_catalysts/haunting"),
        smoking: lv.block_tagged(p, "create:fan_processing_catalysts/smoking"),
        blasting: lv.block_tagged(p, "create:fan_processing_catalysts/blasting"),
        ..Default::default()
    };
    if c.haunting || c.smoking || c.blasting {
        if lv.block_tagged(p, "minecraft:campfires") {
            c.campfire_lit = lv.property(p, "lit").map(|v| v == "true");
        }
        c.soul_flame = lv.property(p, "flame_type").map(|v| v == "soul");
        c.heat = lv.property(p, "blaze").as_deref().and_then(Heat::from_name);
    }
    addon::select(fan::kind_at(&c), || {
        let state = lv.block_state(p)?;
        Some(addon::Catalyst {
            host: lv.host,
            level: lv.level,
            pos: p,
            state,
            block: state.block().name(lv.host),
            fluid: fluid.as_deref(),
            direction,
            fluid_key,
        })
    })
}

/// `DepotBehaviour.applyToAllItems` with `FanProcessing.applyProcessing`: the held stack's
/// progress, and when done, its results: the first held (centred), the rest in the outputs,
/// what finds no room dropped; none, and the stack is gone.
fn fan_on_depot(lv: &mut ServerLevel<'_>, at: [i32; 3], kind: Kind) -> bool {
    let dim = lv.dim;
    let holds = || with_world(|w| w.dims[dim].depots.get(&at).copied()).flatten();
    if !matches!(holds(), Some(Some(_))) || lv.slot(at, 0).is_none() {
        return false;
    }
    // `getWorldPositionOf`: the depot's centre. Before the stack is read: the particle callback
    // gets the host and may change the depot's stack or take it.
    processing_particles(lv, kind, at.map(|v| f64::from(v) + 0.5));
    let Some(Some(mut held)) = holds() else {
        return false;
    };
    let (Some(stack), Some(mut outputs)) = (lv.slot(at, 0), lv.room_slots(at, depot::OUTPUTS))
    else {
        return false;
    };
    let host = &*lv.host;
    let can = held.fan.by == Some(kind) || can_process(lv, kind, &stack);
    let done = fan::advance(
        &mut held.fan,
        kind,
        stack.count(),
        can,
        config::rules().fan_processing_time,
    );
    if !done {
        with_world(|w| w.dims[dim].depots.insert(at, Some(held)));
        return false;
    }
    let mut rng = processing::Rng::new(lv.seed_at(at));
    let max = |i: &str| items::stack_limit(host, i);
    let results = process(lv, kind, &stack, &mut rng);
    let Some(results) = results else {
        with_world(|w| w.dims[dim].depots.insert(at, Some(held)));
        return false;
    };
    let mut first = None;
    let original = outputs.clone();
    let mut dropped = Vec::new();
    for (i, n) in &results {
        if first.is_none() {
            first = items::stack_of(host, i, u32::from(*n));
            continue;
        }
        let left = processing::insert_stacked(&mut outputs, i, *n, max(i));
        if left > 0 {
            dropped.push((i.clone(), left));
        }
    }
    let mut changes = vec![(0, first)];
    for (k, s) in outputs.iter().enumerate() {
        let i = depot::OUTPUTS.start + k;
        if original[k] != *s {
            changes.push((
                i,
                s.as_ref()
                    .and_then(|(key, count)| items::stack_of(host, key, u32::from(*count))),
            ));
        }
    }
    if !lv.set_slots(at, &changes) {
        with_world(|w| w.dims[dim].depots.insert(at, Some(held)));
        return false;
    }
    for (i, n) in dropped {
        let p = [
            f64::from(at[0]) + 0.5,
            f64::from(at[1] + 1),
            f64::from(at[2]) + 0.5,
        ];
        if let Some(stack) = items::stack_of(lv.host, &i, u32::from(n)) {
            lv.spawn_stack(p, stack, [0.0; 3]);
        }
    }
    // getSimilar keeps the motion and the progress (done: -1, never again by this type).
    let next = (!results.is_empty()).then_some(held.centred());
    with_world(|w| {
        w.dims[dim].depots.insert(at, next);
        w.depot_changed(dim, at);
    });
    true
}

/// `BeltBlockEntity.applyToAllItems` with `FanProcessing.applyProcessing`: the items over the
/// segment at `at` (within .51 of its middle).
fn fan_on_belt(lv: &mut ServerLevel<'_>, at: [i32; 3], kind: Kind) -> bool {
    let dim = lv.dim;
    let Some((c, index)) = with_world(|w| {
        let d = &w.dims[dim];
        let c = *d.belt_of.get(&at)?;
        let index = d.belts.get(&c)?.chain.iter().position(|p| *p == at)? as f32;
        let any = d.belts[&c]
            .items
            .items
            .iter()
            .any(|i| (index + 0.5 - i.position).abs() < 0.51);
        any.then_some((c, index))
    })
    .flatten() else {
        return false;
    };
    // `getWorldPositionOf` for each item over the segment: here its middle.
    let over = with_world(|w| {
        w.dims[dim].belts[&c]
            .items
            .items
            .iter()
            .filter(|i| (index + 0.5 - i.position).abs() < 0.51)
            .count()
    })
    .unwrap_or(0);
    for _ in 0..over {
        processing_particles(lv, kind, at.map(|v| f64::from(v) + 0.5));
    }
    let Some(mut inv) = with_world(|w| {
        w.dims[dim]
            .belts
            .get_mut(&c)
            .map(|b| std::mem::take(&mut b.items))
    })
    .flatten() else {
        return false;
    };
    let mut rng = processing::Rng::new(lv.seed_at(at));
    let mut made = 0;
    let lvr = &*lv;
    let host = &*lvr.host;
    let before = inv.clone();
    let time = config::rules().fan_processing_time;
    let dirty = inv.apply_within(index + 0.5, 0.51, |it| {
        let Some(stack) = crate::glue::logistics::belt_stack(lvr, it) else {
            return belt::Process::Pass;
        };
        let can = it.fan.by == Some(kind) || can_process(lvr, kind, &stack);
        if !fan::advance(&mut it.fan, kind, u32::from(it.count), can, time) {
            return belt::Process::Pass;
        }
        let Some(results) = process_for_belt(lvr, kind, &stack, &mut rng) else {
            return belt::Process::Pass;
        };
        let outputs = results
            .into_iter()
            .map(|(item, count, progress)| {
                // getSimilar: a new stack's angle (`R.nextInt(360)`), the old one's place
                // and progress.
                made += 1;
                let angle = random_angle(lvr, [at[0] + made, at[1], at[2]]);
                let mut out = belt::Item::new(&item, count, angle, upright(host, &item));
                out.position = it.position;
                out.inserted_at = it.inserted_at;
                out.inserted_from = it.inserted_from;
                out.fan = it.fan;
                out.progress = progress;
                out
            })
            .collect();
        belt::Process::Convert {
            held: Vec::new(),
            outputs,
        }
    });
    let saved_changed = !inv.saved_eq(&before);
    with_world(|w| {
        if let Some(b) = w.dims[dim].belts.get_mut(&c) {
            b.items = inv;
        }
        if saved_changed {
            w.belt_inventory_changed(dim, c);
        }
        if dirty {
            w.dims[dim].belt_changes.push(c);
        }
    });
    dirty
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::logistics::depot as saved;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    struct Freezing;
    impl addon::FanProcessingType for Freezing {
        fn is_valid_at(&self, query: &addon::Catalyst<'_>) -> bool {
            query.block_tagged("test:freezing")
        }
        fn can_process(&self, input: &addon::FanItem<'_>) -> bool {
            input.item == "minecraft:coal"
        }
        fn process(&self, input: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
            Some(vec![stacks::stack(
                input.host,
                "minecraft:diamond",
                input.stack.count(),
            )?])
        }
    }

    #[test]
    fn fan_addon_competes_and_resumes_processing() {
        isolated_assembly(
            "glue::processing::fan::tests::fan_addon_competes_and_resumes_processing",
            || {
                use addon::{RegisterFanError, register_fan_type};
                let id = "test:freezing";
                let kind = Kind::Custom(id);
                assert_eq!(
                    register_fan_type("Bad", 350, &Freezing),
                    Err(RegisterFanError::InvalidId)
                );
                assert_eq!(
                    register_fan_type("create:test", 350, &Freezing),
                    Err(RegisterFanError::ReservedNamespace)
                );
                register_fan_type(id, 350, &Freezing).unwrap();
                register_fan_type(id, 351, &Freezing).unwrap();
                struct Both;
                impl addon::FanProcessingType for Both {
                    fn is_valid_at(&self, _: &addon::Catalyst<'_>) -> bool {
                        false
                    }
                    fn can_process(&self, _: &addon::FanItem<'_>) -> bool {
                        true
                    }
                    fn process(&self, input: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        let made = Freezing.process(input)?.pop()?;
                        Some(vec![made, input.stack.clone()])
                    }
                }
                register_fan_type("test:both", 1, &Both).unwrap();
                let both = Kind::Custom("test:both");
                let (mut server, world) =
                    TestServer::with_extra_states(&[], &[("create:depot", 0)], |_| {});
                server.whole_transactions = true;
                let at = [0, 64, 0];
                with_test_world(world, || {
                    server.container(at, "create:depot", depot::SLOTS);
                    server.tag_block("create:fan_processing_catalysts/haunting", "create:depot");
                    assert_eq!(
                        catalyst_with_fluid(&server.level(), at, None, None),
                        Some(Kind::Haunting)
                    );
                    server.tag_block(id, "create:depot");
                    assert_eq!(
                        catalyst_with_fluid(&server.level(), at, None, None),
                        Some(kind)
                    );
                    server.tag_block("create:fan_processing_catalysts/splashing", "create:depot");
                    assert_eq!(
                        catalyst_with_fluid(&server.level(), at, None, None),
                        Some(Kind::Splashing)
                    );
                    server.put_slot(at, 0, Some(server.stack("minecraft:coal", 3)));
                    with_world(|world| {
                        world.dims[0]
                            .depots
                            .insert(at, Some(depot::Held::new(0, false)))
                    });
                    assert!(!fan_on_depot(&mut server.level(), at, kind));
                    let snapshot = with_world(|world| world.saved_depot(0, at))
                        .flatten()
                        .unwrap();
                    let restored = saved::saved_from_nbt(&saved::saved_to_nbt(snapshot));
                    let progress = restored.held.unwrap().fan;
                    assert_eq!(progress.by, Some(kind));
                    assert_eq!(progress.time, 150 + 1);
                    assert_eq!(
                        load_progress(&saved_progress(progress).unwrap()),
                        Some(progress)
                    );
                    with_world(|world| world.restore_depot(0, at, restored));
                    for _ in 0..progress.time {
                        assert!(!fan_on_depot(&mut server.level(), at, kind));
                    }
                    assert!(fan_on_depot(&mut server.level(), at, kind));
                    assert_eq!(
                        server.barrel_slot(at),
                        Some(&server.stack("minecraft:diamond", 3))
                    );
                    assert!(!fan_on_depot(&mut server.level(), at, kind));

                    // Past an unknown item in an output (a splash of two results).
                    server.put_slot(at, 0, Some(server.stack("minecraft:coal", 3)));
                    server.unknown_slots.insert((at, 1));
                    let last = depot::Held {
                        fan: fan::Progress {
                            by: Some(both),
                            time: 0,
                        },
                        ..depot::Held::new(0, false)
                    };
                    with_world(|world| world.dims[0].depots.insert(at, Some(last)));
                    assert!(fan_on_depot(&mut server.level(), at, both));
                    let coal = server.stack("minecraft:coal", 3);
                    assert_eq!(server.level().slot(at, 2), Some(coal));
                    assert!(server.unknown_slots.contains(&(at, 1)));
                    let controller = [3, 64, 0];
                    let mut coal = belt::Item::new("minecraft:coal", 2, 0, false);
                    coal.position = 0.5;
                    coal.fan = fan::Progress {
                        by: Some(kind),
                        time: 0,
                    };
                    let inventory = belt::Inventory::fresh(vec![coal]);
                    let Tag::List(encoded) =
                        crate::glue::logistics::belts_to_nbt(&[(controller, inventory)])
                    else {
                        panic!()
                    };
                    let (_, inventory) = crate::glue::logistics::belts_from_list(&encoded)
                        .pop()
                        .unwrap();
                    with_world(|world| {
                        let dimension = &mut world.dims[0];
                        dimension.belt_of.insert(controller, controller);
                        dimension.belts.insert(
                            controller,
                            create_engine::world::Belt {
                                chain: vec![controller, [3, 64, 1]],
                                segment: belt::Segment {
                                    facing: Dir::South,
                                    slope: belt::Slope::Horizontal,
                                    part: belt::Part::Start,
                                },
                                items: inventory,
                                passengers: Default::default(),
                            },
                        );
                    });
                    assert!(fan_on_belt(&mut server.level(), controller, kind));
                    let output =
                        with_world(|world| world.dims[0].belts[&controller].items.to_save())
                            .unwrap();
                    assert_eq!(output.items.len(), 1);
                    assert_eq!(output.items[0].item, "minecraft:diamond");
                    assert_eq!(output.items[0].count, 2);
                    assert_eq!(output.items[0].fan.time, -1);
                });
            },
        );
    }

    #[test]
    fn custom_fan_reregistration_replaces_priority_handler_and_short_circuits_select() {
        isolated_assembly(
            "glue::processing::fan::tests::custom_fan_reregistration_replaces_priority_handler_and_short_circuits_select",
            || {
                struct HandlerA;
                impl addon::FanProcessingType for HandlerA {
                    fn is_valid_at(&self, query: &addon::Catalyst<'_>) -> bool {
                        query.block == "create:depot"
                    }
                    fn can_process(&self, input: &addon::FanItem<'_>) -> bool {
                        input.item == "minecraft:coal"
                    }
                    fn process(&self, input: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        Some(vec![stacks::stack(input.host, "minecraft:diamond", 1)?])
                    }
                }
                struct HandlerB;
                impl addon::FanProcessingType for HandlerB {
                    fn is_valid_at(&self, query: &addon::Catalyst<'_>) -> bool {
                        query.block == "create:depot"
                    }
                    fn can_process(&self, input: &addon::FanItem<'_>) -> bool {
                        input.item == "minecraft:coal"
                    }
                    fn process(&self, input: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        Some(vec![stacks::stack(input.host, "minecraft:coal", 2)?])
                    }
                }

                let id = "test:re_reg";
                let kind = Kind::Custom(id);
                addon::register_fan_type(id, 250, &HandlerA).unwrap();
                assert_eq!(
                    addon::select(Some(Kind::Splashing), || panic!("splashing short-circuits")),
                    Some(Kind::Splashing)
                );
                assert_eq!(
                    addon::select(Some(Kind::Haunting), || panic!("haunting short-circuits")),
                    Some(Kind::Haunting)
                );

                let (mut server, world) =
                    TestServer::with_extra_states(&[], &[("create:depot", 0)], |_| {});
                let at = [0, 64, 0];
                with_test_world(world, || {
                    server.place(at, "create:depot");
                    assert_eq!(
                        catalyst_with_fluid(&server.level(), at, None, None),
                        Some(kind)
                    );
                    server.tag_block("create:fan_processing_catalysts/haunting", "create:depot");
                    assert_eq!(
                        catalyst_with_fluid(&server.level(), at, None, None),
                        Some(Kind::Haunting)
                    );

                    // Re-registering raises priority above splashing and swaps the handler.
                    addon::register_fan_type(id, 450, &HandlerB).unwrap();
                    server.tag_block("create:fan_processing_catalysts/splashing", "create:depot");
                    assert_eq!(
                        catalyst_with_fluid(&server.level(), at, None, None),
                        Some(kind)
                    );
                    let coal = server.stack("minecraft:coal", 1);
                    let mut rng = processing::Rng::new(1);
                    assert_eq!(
                        process(&server.level(), kind, &coal, &mut rng),
                        Some(vec![("minecraft:coal".into(), 2)])
                    );

                    // Lowering priority below blasting restores builtin priority and short-circuits.
                    addon::register_fan_type(id, 50, &HandlerB).unwrap();
                    assert_eq!(
                        addon::select(Some(Kind::Blasting), || panic!("blasting short-circuits")),
                        Some(Kind::Blasting)
                    );
                    assert_eq!(
                        catalyst_with_fluid(&server.level(), at, None, None),
                        Some(Kind::Splashing)
                    );
                });

                assert_eq!(
                    load_progress(&Compound::from([
                        ("Type".into(), Tag::String("test:missing".into())),
                        ("Time".into(), Tag::Int(12)),
                    ])),
                    None
                );
            },
        );
    }

    #[test]
    fn custom_fan_output_validation_and_modes() {
        isolated_assembly(
            "glue::processing::fan::tests::custom_fan_output_validation_and_modes",
            || {
                struct AirOut;
                impl addon::FanProcessingType for AirOut {
                    fn is_valid_at(&self, _: &addon::Catalyst<'_>) -> bool {
                        false
                    }
                    fn can_process(&self, _: &addon::FanItem<'_>) -> bool {
                        true
                    }
                    fn process(&self, input: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        let key = input
                            .host
                            .item_key(&crate::platform::Identifier::parse("minecraft:air").ok()?)?;
                        Some(vec![ItemStack::of(key)])
                    }
                }
                struct ZeroOut;
                impl addon::FanProcessingType for ZeroOut {
                    fn is_valid_at(&self, _: &addon::Catalyst<'_>) -> bool {
                        false
                    }
                    fn can_process(&self, _: &addon::FanItem<'_>) -> bool {
                        true
                    }
                    fn process(&self, input: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        let mut stack = stacks::stack(input.host, "minecraft:diamond", 1)?;
                        let _ = stack.set_count(0);
                        Some(vec![stack])
                    }
                }
                struct Over64Out;
                impl addon::FanProcessingType for Over64Out {
                    fn is_valid_at(&self, _: &addon::Catalyst<'_>) -> bool {
                        false
                    }
                    fn can_process(&self, _: &addon::FanItem<'_>) -> bool {
                        true
                    }
                    fn process(&self, input: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        Some(vec![stacks::stack(input.host, "minecraft:diamond", 65)?])
                    }
                }
                struct OverCompOut;
                impl addon::FanProcessingType for OverCompOut {
                    fn is_valid_at(&self, _: &addon::Catalyst<'_>) -> bool {
                        false
                    }
                    fn can_process(&self, _: &addon::FanItem<'_>) -> bool {
                        true
                    }
                    fn process(&self, input: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        let mut stack = stacks::stack(input.host, "minecraft:diamond", 17)?;
                        let _ = stack.apply_components(&Compound::from([(
                            "minecraft:max_stack_size".into(),
                            Tag::Int(16),
                        )]));
                        Some(vec![stack])
                    }
                }
                struct MultiOut;
                impl addon::FanProcessingType for MultiOut {
                    fn is_valid_at(&self, _: &addon::Catalyst<'_>) -> bool {
                        false
                    }
                    fn can_process(&self, _: &addon::FanItem<'_>) -> bool {
                        true
                    }
                    fn process(&self, input: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        Some(vec![
                            stacks::stack(input.host, "minecraft:diamond", 2)?,
                            stacks::stack(input.host, "minecraft:coal", 3)?,
                        ])
                    }
                }
                struct ConsumeOut;
                impl addon::FanProcessingType for ConsumeOut {
                    fn is_valid_at(&self, _: &addon::Catalyst<'_>) -> bool {
                        false
                    }
                    fn can_process(&self, _: &addon::FanItem<'_>) -> bool {
                        true
                    }
                    fn process(&self, _: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        Some(Vec::new())
                    }
                }
                struct RefuseOut;
                impl addon::FanProcessingType for RefuseOut {
                    fn is_valid_at(&self, _: &addon::Catalyst<'_>) -> bool {
                        false
                    }
                    fn can_process(&self, _: &addon::FanItem<'_>) -> bool {
                        true
                    }
                    fn process(&self, _: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        None
                    }
                }

                addon::register_fan_type("test:air_out", 10, &AirOut).unwrap();
                addon::register_fan_type("test:zero_out", 10, &ZeroOut).unwrap();
                addon::register_fan_type("test:over_64", 10, &Over64Out).unwrap();
                addon::register_fan_type("test:over_comp", 10, &OverCompOut).unwrap();
                addon::register_fan_type("test:multi_out", 10, &MultiOut).unwrap();
                addon::register_fan_type("test:consume_out", 10, &ConsumeOut).unwrap();
                addon::register_fan_type("test:refuse_out", 10, &RefuseOut).unwrap();

                let (mut server, world) =
                    TestServer::with_extra_states(&[], &[("create:depot", 0)], |_| {});
                server.whole_transactions = true;
                let coal = server.stack("minecraft:coal", 1);
                let mut rng = processing::Rng::new(7);
                with_test_world(world, || {
                    assert_eq!(
                        process(
                            &server.level(),
                            Kind::Custom("test:air_out"),
                            &coal,
                            &mut rng
                        ),
                        None
                    );
                    if let Some(mut s) = stacks::stack(&server, "minecraft:diamond", 1)
                        && s.set_count(0).is_ok()
                    {
                        assert_eq!(
                            process(
                                &server.level(),
                                Kind::Custom("test:zero_out"),
                                &coal,
                                &mut rng
                            ),
                            None
                        );
                    }
                    assert_eq!(
                        process(
                            &server.level(),
                            Kind::Custom("test:over_64"),
                            &coal,
                            &mut rng
                        ),
                        None
                    );
                    assert_eq!(
                        process(
                            &server.level(),
                            Kind::Custom("test:over_comp"),
                            &coal,
                            &mut rng
                        ),
                        None
                    );

                    // Multi-output, empty-output (consume), and None refusal on a depot.
                    let depot_pos = [0, 64, 0];
                    server.container(depot_pos, "create:depot", depot::SLOTS);
                    let setup_depot = |server: &mut TestServer, kind: Kind| {
                        server.put_slot(depot_pos, 0, Some(server.stack("minecraft:coal", 1)));
                        for slot in depot::OUTPUTS {
                            server.put_slot(depot_pos, slot, None);
                        }
                        let mut held = depot::Held::new(0, false);
                        held.fan = fan::Progress {
                            by: Some(kind),
                            time: 0,
                        };
                        with_world(|world| {
                            world.dims[0].depots.insert(depot_pos, Some(held));
                        });
                    };

                    setup_depot(&mut server, Kind::Custom("test:multi_out"));
                    assert!(fan_on_depot(
                        &mut server.level(),
                        depot_pos,
                        Kind::Custom("test:multi_out")
                    ));
                    assert_eq!(
                        server.barrel_slot(depot_pos),
                        Some(&server.stack("minecraft:diamond", 2))
                    );
                    assert_eq!(
                        items::slot(&server.level(), depot_pos, depot::OUTPUTS.start as u32),
                        Some(server.stack("minecraft:coal", 3))
                    );

                    setup_depot(&mut server, Kind::Custom("test:consume_out"));
                    assert!(fan_on_depot(
                        &mut server.level(),
                        depot_pos,
                        Kind::Custom("test:consume_out")
                    ));
                    assert_eq!(server.barrel_slot(depot_pos), None);
                    assert_eq!(
                        with_world(|world| world.dims[0].depots[&depot_pos]),
                        Some(None)
                    );

                    setup_depot(&mut server, Kind::Custom("test:refuse_out"));
                    assert!(!fan_on_depot(
                        &mut server.level(),
                        depot_pos,
                        Kind::Custom("test:refuse_out")
                    ));
                    assert_eq!(
                        server.barrel_slot(depot_pos),
                        Some(&server.stack("minecraft:coal", 1))
                    );

                    // Multi-output, empty-output (consume), and None refusal on a belt.
                    let controller = [3, 64, 0];
                    let setup_belt = |kind: Kind| {
                        let mut item = belt::Item::new("minecraft:coal", 1, 0, false);
                        item.position = 0.5;
                        item.fan = fan::Progress {
                            by: Some(kind),
                            time: 0,
                        };
                        with_world(|world| {
                            let dim = &mut world.dims[0];
                            dim.belt_of.insert(controller, controller);
                            dim.belts.insert(
                                controller,
                                create_engine::world::Belt {
                                    chain: vec![controller, [3, 64, 1]],
                                    segment: belt::Segment {
                                        facing: Dir::South,
                                        slope: belt::Slope::Horizontal,
                                        part: belt::Part::Start,
                                    },
                                    items: belt::Inventory::fresh(vec![item]),
                                    passengers: Default::default(),
                                },
                            );
                        });
                    };

                    setup_belt(Kind::Custom("test:multi_out"));
                    assert!(fan_on_belt(
                        &mut server.level(),
                        controller,
                        Kind::Custom("test:multi_out")
                    ));
                    let saved =
                        with_world(|world| world.dims[0].belts[&controller].items.to_save())
                            .unwrap();
                    assert_eq!(saved.items.len(), 2);
                    assert_eq!(
                        saved
                            .items
                            .iter()
                            .map(|item| (item.item.as_str(), item.count, item.fan.time))
                            .collect::<Vec<_>>(),
                        [("minecraft:coal", 3, -1), ("minecraft:diamond", 2, -1)]
                    );

                    setup_belt(Kind::Custom("test:consume_out"));
                    assert!(fan_on_belt(
                        &mut server.level(),
                        controller,
                        Kind::Custom("test:consume_out")
                    ));
                    let saved =
                        with_world(|world| world.dims[0].belts[&controller].items.to_save())
                            .unwrap();
                    assert!(saved.items.is_empty());

                    setup_belt(Kind::Custom("test:refuse_out"));
                    assert!(!fan_on_belt(
                        &mut server.level(),
                        controller,
                        Kind::Custom("test:refuse_out")
                    ));
                    let saved =
                        with_world(|world| world.dims[0].belts[&controller].items.to_save())
                            .unwrap();
                    assert_eq!(saved.items.len(), 1);
                    assert_eq!(saved.items[0].item, "minecraft:coal");
                    assert_eq!(saved.items[0].fan.time, -1);
                });
            },
        );
    }

    #[test]
    fn custom_fan_preserves_sequenced_assembly_on_belt() {
        isolated_assembly(
            "glue::processing::fan::tests::custom_fan_preserves_sequenced_assembly_on_belt",
            || {
                struct SequencedFan;
                impl addon::FanProcessingType for SequencedFan {
                    fn is_valid_at(&self, _: &addon::Catalyst<'_>) -> bool {
                        false
                    }
                    fn can_process(&self, input: &addon::FanItem<'_>) -> bool {
                        stacks::sequenced_progress(input.stack).is_some_and(|progress| {
                            progress.id == "test:assembly" && progress.step == 1
                        })
                    }
                    fn process(&self, input: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        let progress = stacks::sequenced_progress(input.stack)?;
                        let mut out = stacks::stack(input.host, "minecraft:diamond", 1)?;
                        stacks::set_sequenced_progress(
                            &mut out,
                            &progress.id,
                            progress.step + 1,
                            0.75,
                        );
                        Some(vec![out])
                    }
                }

                let kind = Kind::Custom("test:sequenced_fan");
                addon::register_fan_type("test:sequenced_fan", 100, &SequencedFan).unwrap();
                let (mut server, world) = TestServer::with_carts(&[], |_| {});
                let mut input = server.stack("minecraft:coal", 1);
                stacks::set_sequenced_progress(&mut input, "test:assembly", 1, 0.5);
                let input_key = items::key_of(&server, &input);
                let controller = [0, 64, 0];
                with_test_world(world, || {
                    let mut item = belt::Item::new(&input_key, 1, 0, false);
                    item.position = 0.5;
                    item.fan = fan::Progress {
                        by: Some(kind),
                        time: 0,
                    };
                    with_world(|world| {
                        let dim = &mut world.dims[0];
                        dim.belt_of.insert(controller, controller);
                        dim.belts.insert(
                            controller,
                            create_engine::world::Belt {
                                chain: vec![controller, [0, 64, 1]],
                                segment: belt::Segment {
                                    facing: Dir::South,
                                    slope: belt::Slope::Horizontal,
                                    part: belt::Part::Start,
                                },
                                items: belt::Inventory::fresh(vec![item]),
                                passengers: Default::default(),
                            },
                        );
                    });
                    assert!(fan_on_belt(&mut server.level(), controller, kind));
                    let saved =
                        with_world(|world| world.dims[0].belts[&controller].items.to_save())
                            .unwrap();
                    assert_eq!(saved.items.len(), 1);
                    assert_eq!(saved.items[0].item, "minecraft:diamond");
                    assert_eq!(
                        saved.items[0].progress,
                        Some(create_engine::sequenced::Progress {
                            id: "test:assembly".into(),
                            step: 2,
                        })
                    );
                    assert_eq!(saved.items[0].fan.time, -1);
                });
            },
        );
    }

    #[test]
    fn a_loose_item_keeps_its_progress_and_its_other_results_start_fresh() {
        isolated_assembly(
            "glue::processing::fan::tests::a_loose_item_keeps_its_progress_and_its_other_results_start_fresh",
            || {
                struct Splitting;
                impl addon::FanProcessingType for Splitting {
                    fn is_valid_at(&self, _: &addon::Catalyst<'_>) -> bool {
                        false
                    }
                    fn can_process(&self, input: &addon::FanItem<'_>) -> bool {
                        input.item == "minecraft:coal"
                    }
                    fn process(&self, input: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        Some(vec![
                            stacks::stack(input.host, "minecraft:diamond", input.stack.count())?,
                            stacks::stack(input.host, "minecraft:coal", 1)?,
                        ])
                    }
                }
                let id = "test:splitting";
                let kind = Kind::Custom(id);
                addon::register_fan_type(id, 350, &Splitting).unwrap();
                let (mut server, world) = TestServer::with_extra_states(&[], &[], register);
                server.item_entities = Some(Vec::new());
                let key = ITEM_PROGRESS.read().unwrap().clone().unwrap();
                let progress = |server: &mut TestServer, entity: EntityRef| {
                    key.get_existing(server, crate::platform::Holder::Entity(entity.id()), |p| {
                        p.copied()
                    })
                    .ok()
                    .flatten()
                };
                let loose = |server: &mut TestServer, id: u32, stack: ItemStack| {
                    use crate::platform::prelude::EntitiesHost as _;
                    server.fake.level.entity(id, "minecraft:item");
                    let entity = server.fake.entity(id).unwrap();
                    stacks::Dropped {
                        entity,
                        item: crate::platform::ItemEntityRef::new(entity),
                        stack,
                        at: [0.5, 65.0, 0.5],
                        velocity: [0.0; 3],
                    }
                };
                let fan_at = [0, 64, -2];
                let motion = [0.0, 0.0, 0.1];
                let mut rng = processing::Rng::new(3);
                with_test_world(world, || {
                    let coal = server.stack("minecraft:coal", 3);
                    let mut d = loose(&mut server, 40, coal.clone());
                    // Each tick in the air counts down the item's own progress.
                    for left in (1..=150).rev() {
                        let next = apply_to_loose(
                            &mut server.level(),
                            fan_at,
                            kind,
                            &d,
                            motion,
                            &mut rng,
                            false,
                        );
                        assert_eq!(next, Some(coal.clone()));
                        assert_eq!(
                            progress(&mut server, d.entity),
                            Some(fan::Progress {
                                by: Some(kind),
                                time: left,
                            })
                        );
                    }
                    let next = apply_to_loose(
                        &mut server.level(),
                        fan_at,
                        kind,
                        &d,
                        motion,
                        &mut rng,
                        false,
                    );
                    let diamonds = server.stack("minecraft:diamond", 3);
                    assert_eq!(next, Some(diamonds.clone()));
                    // The first result rides on with the progress, and nothing writes progress
                    // for the other: the fake keeps one attachment map for every holder, so the
                    // `-1` once written for it would show here.
                    assert_eq!(
                        progress(&mut server, d.entity),
                        Some(fan::Progress {
                            by: Some(kind),
                            time: 0,
                        })
                    );
                    // The other is a new item entity beside it.
                    let spawned = server.item_entities.clone().unwrap();
                    assert_eq!(spawned.len(), 1, "one other result is spawned");
                    assert_eq!(
                        server.dropped_items,
                        [([0.5, 65.0, 0.5], "minecraft:coal".to_owned())]
                    );
                    // The converted item: one more tick ends its countdown, and the type never
                    // takes it again.
                    d.stack = diamonds.clone();
                    for time in [-1, -1] {
                        let next = apply_to_loose(
                            &mut server.level(),
                            fan_at,
                            kind,
                            &d,
                            motion,
                            &mut rng,
                            false,
                        );
                        assert_eq!(next, Some(diamonds.clone()));
                        assert_eq!(
                            progress(&mut server, d.entity),
                            Some(fan::Progress {
                                by: Some(kind),
                                time,
                            })
                        );
                    }
                    assert_eq!(server.item_entities.as_ref().map(Vec::len), Some(1));
                });
            },
        );
    }

    #[test]
    fn a_particle_callback_taking_the_depot_stack_leaves_no_result() {
        isolated_assembly(
            "glue::processing::fan::tests::a_particle_callback_taking_the_depot_stack_leaves_no_result",
            || {
                use std::sync::atomic::{AtomicBool, Ordering};
                static TAKE: AtomicBool = AtomicBool::new(false);
                struct Taking;
                impl addon::FanProcessingType for Taking {
                    fn is_valid_at(&self, _: &addon::Catalyst<'_>) -> bool {
                        false
                    }
                    fn can_process(&self, _: &addon::FanItem<'_>) -> bool {
                        true
                    }
                    fn process(&self, input: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        Some(vec![stacks::stack(
                            input.host,
                            "minecraft:diamond",
                            input.stack.count(),
                        )?])
                    }
                    fn spawn_processing_particles(
                        &self,
                        host: &mut dyn crate::platform::ServerHost,
                        level: crate::platform::LevelRef,
                        at: [f64; 3],
                    ) {
                        use crate::platform::HostTransaction as _;
                        if !TAKE.load(Ordering::Relaxed) {
                            return;
                        }
                        let pos = at.map(|v| v.floor() as i32);
                        if let Some(depot) = host.block_entity(level, pos) {
                            let _ = host.transaction(|host, tx| {
                                depot.set_item_slot(host, tx, 0, None).map_err(|_| ())
                            });
                        }
                    }
                }
                let id = "test:taking";
                let kind = Kind::Custom(id);
                addon::register_fan_type(id, 350, &Taking).unwrap();
                let (mut server, world) =
                    TestServer::with_extra_states(&[], &[("create:depot", 0)], |_| {});
                server.whole_transactions = true;
                let at = [0, 64, 0];
                with_test_world(world, || {
                    server.container(at, "create:depot", depot::SLOTS);
                    server.put_slot(at, 0, Some(server.stack("minecraft:coal", 2)));
                    let mut held = depot::Held::new(0, false);
                    held.fan = fan::Progress {
                        by: Some(kind),
                        time: 1,
                    };
                    with_world(|world| world.dims[0].depots.insert(at, Some(held)));
                    // A tick before the last: the callback leaves the stack.
                    assert!(!fan_on_depot(&mut server.level(), at, kind));
                    assert_eq!(
                        server.barrel_slot(at),
                        Some(&server.stack("minecraft:coal", 2))
                    );
                    // The completing tick: the callback takes the stack first, so nothing is
                    // processed and no result appears.
                    TAKE.store(true, Ordering::Relaxed);
                    assert!(!fan_on_depot(&mut server.level(), at, kind));
                    assert_eq!(server.barrel_slot(at), None);
                    for slot in depot::OUTPUTS {
                        assert_eq!(items::slot(&server.level(), at, slot as u32), None);
                    }
                    assert!(server.dropped.is_empty());
                });
            },
        );
    }

    #[test]
    fn an_output_must_fit_its_own_and_its_items_default_limit() {
        isolated_assembly(
            "glue::processing::fan::tests::an_output_must_fit_its_own_and_its_items_default_limit",
            || {
                use std::sync::atomic::{AtomicU32, Ordering};
                static COUNT: AtomicU32 = AtomicU32::new(0);
                struct Raising;
                impl addon::FanProcessingType for Raising {
                    fn is_valid_at(&self, _: &addon::Catalyst<'_>) -> bool {
                        false
                    }
                    fn can_process(&self, _: &addon::FanItem<'_>) -> bool {
                        true
                    }
                    fn process(&self, input: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        let count = COUNT.load(Ordering::Relaxed);
                        let mut stack = stacks::stack(input.host, "minecraft:diamond", count)?;
                        let _ = stack.apply_components(&Compound::from([(
                            "minecraft:max_stack_size".into(),
                            Tag::Int(64),
                        )]));
                        Some(vec![stack])
                    }
                }
                let id = "test:raising";
                let kind = Kind::Custom(id);
                addon::register_fan_type(id, 10, &Raising).unwrap();
                let (mut server, world) = TestServer::with_extra_states(&[], &[], |_| {});
                // Diamonds stack to 16 here, as ender pearls do.
                server.fake.registries.item_component(
                    "minecraft:diamond",
                    "minecraft:max_stack_size",
                    Tag::Int(16),
                );
                let coal = server.stack("minecraft:coal", 1);
                let mut rng = processing::Rng::new(7);
                with_test_world(world, || {
                    // Past the item's 16, within the component's 64: refused.
                    COUNT.store(32, Ordering::Relaxed);
                    assert_eq!(process(&server.level(), kind, &coal, &mut rng), None);
                    // Within both.
                    COUNT.store(16, Ordering::Relaxed);
                    let out = process(&server.level(), kind, &coal, &mut rng).unwrap();
                    assert_eq!(out.len(), 1);
                    assert_eq!(out[0].1, 16);
                    assert!(out[0].0.starts_with("minecraft:diamond#"));
                });
            },
        );
    }

    #[test]
    fn a_panicking_type_keeps_the_stack_and_leaves_the_current() {
        isolated_assembly(
            "glue::processing::fan::tests::a_panicking_type_keeps_the_stack_and_leaves_the_current",
            || {
                struct Bad;
                impl addon::FanProcessingType for Bad {
                    fn is_valid_at(&self, _: &addon::Catalyst<'_>) -> bool {
                        true
                    }
                    fn can_process(&self, _: &addon::FanItem<'_>) -> bool {
                        true
                    }
                    fn process(&self, _: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        panic!("boom")
                    }
                }
                let kind = Kind::Custom("test:bad");
                addon::register_fan_type("test:bad", 1000, &Bad).unwrap();
                let (mut server, world) =
                    TestServer::with_extra_states(&[], &[("create:depot", 0)], |_| {});
                server.whole_transactions = true;
                let at = [0, 64, 0];
                with_test_world(world, || {
                    server.container(at, "create:depot", depot::SLOTS);
                    server.tag_block("create:fan_processing_catalysts/haunting", "create:depot");
                    assert_eq!(
                        catalyst_with_fluid(&server.level(), at, None, None),
                        Some(kind)
                    );
                    server.put_slot(at, 0, Some(server.stack("minecraft:coal", 3)));
                    let fan = [0, 64, 5];
                    with_world(|w| {
                        let dim = &mut w.dims[0];
                        dim.depots.insert(at, Some(depot::Held::new(0, false)));
                        let fan = dim.fans.entry(fan).or_default();
                        fan.rebuild = false;
                        fan.current.segments = vec![(0, 3, Some(kind))];
                    });
                    for _ in 0..150 + 4 {
                        fan_on_depot(&mut server.level(), at, kind);
                    }
                    assert!(Role::FanType.dropped("test:bad"));
                    assert_eq!(
                        server.barrel_slot(at),
                        Some(&server.stack("minecraft:coal", 3))
                    );
                    // The next look leaves it out, and a current that had it looks again.
                    assert_eq!(
                        catalyst_with_fluid(&server.level(), at, None, None),
                        Some(Kind::Haunting)
                    );
                    fan_turn(&mut server.level(), fan);
                    let current = with_world(|w| w.dims[0].fans[&fan].current.clone()).unwrap();
                    assert!(current.segments.is_empty());
                });
            },
        );
    }

    #[test]
    fn another_mods_air_source_blows_a_current_that_flows_its_way() {
        isolated_assembly(
            "glue::processing::fan::tests::another_mods_air_source_blows_a_current_that_flows_its_way",
            || {
                use crate::api::fan::{
                    AirCurrentSource, AirSourceQuery, refresh_air_source, register_air_source,
                };
                use crate::glue::trains::test_server::{AIR, LevelView};
                use std::sync::Mutex;
                use std::sync::atomic::{AtomicBool, Ordering};

                static PULLING: AtomicBool = AtomicBool::new(false);
                static PANICS: AtomicBool = AtomicBool::new(false);
                static SEEN: Mutex<Vec<Option<Direction>>> = Mutex::new(Vec::new());

                struct Breath;
                impl addon::FanProcessingType for Breath {
                    fn is_valid_at(&self, at: &addon::Catalyst<'_>) -> bool {
                        SEEN.lock().unwrap().push(at.direction);
                        at.block == "mymod:dragon_head" && at.direction == Some(Direction::East)
                    }
                    fn can_process(&self, _: &addon::FanItem<'_>) -> bool {
                        false
                    }
                    fn process(&self, _: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        None
                    }
                }

                fn electric_fan(q: &AirSourceQuery<'_>) -> Option<AirCurrentSource> {
                    assert!(!PANICS.load(Ordering::Relaxed), "short circuit");
                    let speed = if q.property("powered") == Some("true") {
                        64.0
                    } else {
                        0.0
                    };
                    let source =
                        AirCurrentSource::new(Direction::East, speed).with_max_distance(5.0);
                    Some(if PULLING.load(Ordering::Relaxed) {
                        source.pulling()
                    } else {
                        source
                    })
                }

                const ON: &str = "mymod:electric_fan[powered=true]";
                const OFF: &str = "mymod:electric_fan[powered=false]";
                const HEAD: &str = "mymod:dragon_head";
                let kind = Kind::Custom("mymod:east_breath");
                addon::register_fan_type("mymod:east_breath", 500, &Breath).unwrap();
                register_air_source("mymod:electric_fan", electric_fan).unwrap();
                let (mut server, world) =
                    TestServer::with_extra_states(&[], &[(ON, 0), (OFF, 1), (HEAD, 0)], |r| {
                        r.block_key("mymod:electric_fan");
                        r.block_key("mymod:dragon_head");
                        crate::glue::trains::test_server::game_kinds(r, &["mymod:electric_fan"]);
                    });
                let (fan_at, head_at) = ([0, 64, 0], [1, 64, 0]);
                server.place(fan_at, ON);
                server.place(head_at, HEAD);
                let head = server.state(HEAD);
                server.hollow.insert(head);
                let (on, off, air) = (server.state(ON), server.state(OFF), server.state(AIR));
                with_test_world(world, || {
                    let level = server.level().level;
                    let blowing = |server: &mut TestServer| {
                        begin_tick(&mut server.level());
                        with_world(|w| w.dims[0].fans.get(&fan_at).cloned()).flatten()
                    };
                    // Nothing blows before it is asked.
                    assert!(blowing(&mut server).is_none());
                    refresh_air_source(&server, level, fan_at);
                    let fan = blowing(&mut server).expect("an air source blows once asked");
                    assert_eq!((fan.facing, fan.max_distance), (Some(Dir::East), Some(5.0)));
                    assert!(fan.current.pushing);
                    assert_eq!(fan.current.max, 5.0);
                    assert_eq!(fan.current.type_at(0.5), Some(kind));
                    assert!(
                        SEEN.lock()
                            .unwrap()
                            .iter()
                            .all(|d| *d == Some(Direction::East))
                    );
                    // Its clients see it as they see an encased fan's.
                    assert!(currents(0).values().any(|told| {
                        !fan::decode_seen(&told[8..], addon::resolve)
                            .unwrap()
                            .is_empty()
                    }));

                    // Pulling, the air flows west through the head: no longer this type's.
                    PULLING.store(true, Ordering::Relaxed);
                    SEEN.lock().unwrap().clear();
                    refresh_air_source(&server, level, fan_at);
                    let fan = blowing(&mut server).unwrap();
                    assert!(!fan.current.pushing);
                    assert_eq!(fan.current.type_at(0.5), None);
                    let seen = SEEN.lock().unwrap().clone();
                    assert!(!seen.is_empty() && seen.iter().all(|d| *d == Some(Direction::West)));
                    PULLING.store(false, Ordering::Relaxed);

                    // A state change is heard without a refresh: unpowered, it is off, keeping
                    // its place and facing, out of the running fans and with no current.
                    server.place(fan_at, OFF);
                    let view = LevelView(&server);
                    air_source_removed(&view, 0, fan_at, on, off);
                    air_source_placed(&view, 0, fan_at, on, off);
                    begin_tick(&mut server.level());
                    assert_eq!(
                        with_world(|w| {
                            let d = &w.dims[0];
                            (
                                d.fans
                                    .get(&fan_at)
                                    .map(|f| (f.facing, f.speed, f.current.max)),
                                d.addon_fans.contains(&fan_at),
                                d.running_fans.contains(&fan_at),
                            )
                        }),
                        Some((Some((Some(Dir::East), 0.0, 0.0)), true, false))
                    );
                    assert!(currents(0).is_empty());
                    server.place(fan_at, ON);
                    let view = LevelView(&server);
                    air_source_placed(&view, 0, fan_at, off, on);
                    assert!(blowing(&mut server).is_some());

                    // Broken, it stops at once, before the next tick.
                    server.place(fan_at, AIR);
                    air_source_removed(&LevelView(&server), 0, fan_at, on, air);
                    assert!(with_world(|w| w.dims[0].fans.contains_key(&fan_at)) == Some(false));
                    server.place(fan_at, ON);
                    air_source_placed(&LevelView(&server), 0, fan_at, air, on);
                    assert!(blowing(&mut server).is_some());

                    // Its column unloading takes it; loading it again finds its block entity.
                    with_world(|w| w.column_unloaded(0, 0, 0));
                    assert!(with_world(|w| w.dims[0].addon_fans.is_empty()) == Some(true));
                    assert!(blowing(&mut server).is_none());
                    server.game_entity(fan_at, ON, "mymod:electric_fan", Compound::new());
                    air_sources_loaded(&server.level(), [0, 0]);
                    assert!(blowing(&mut server).is_some());

                    // A refresh elsewhere, or of another block, blows nothing.
                    refresh_air_source(&server, level, head_at);
                    refresh_air_source(&server, level, [100, 64, 100]);
                    begin_tick(&mut server.level());
                    assert!(with_world(|w| w.dims[0].addon_fans.len()) == Some(1));

                    // A panic counts as no current and drops the registration.
                    PANICS.store(true, Ordering::Relaxed);
                    refresh_air_source(&server, level, fan_at);
                    assert!(blowing(&mut server).is_none());
                    assert!(Role::AirSource.dropped("mymod:electric_fan"));
                    PANICS.store(false, Ordering::Relaxed);
                    refresh_air_source(&server, level, fan_at);
                    assert!(blowing(&mut server).is_none());
                    // Registered again, it blows again.
                    register_air_source("mymod:electric_fan", electric_fan).unwrap();
                    refresh_air_source(&server, level, fan_at);
                    assert!(blowing(&mut server).is_some());
                });
            },
        );
    }

    #[test]
    fn without_air_sources_block_changes_and_refreshes_cost_nothing() {
        isolated_assembly(
            "glue::processing::fan::tests::without_air_sources_block_changes_and_refreshes_cost_nothing",
            || {
                use crate::glue::trains::test_server::{AIR, LevelView, STONE};
                let (mut server, world) = TestServer::with_extra_states(&[], &[], |_| {});
                let (stone, air) = (server.state(STONE), server.state(AIR));
                with_test_world(world, || {
                    let level = server.level().level;
                    air_source_placed(&LevelView(&server), 0, [0, 64, 0], air, stone);
                    crate::api::fan::refresh_air_source(&server, level, [0, 64, 0]);
                    assert!(AIR_SOURCE_CHECKS.with_borrow(HashSet::is_empty));
                    begin_tick(&mut server.level());
                    assert!(with_world(|w| w.dims[0].fans.is_empty()) == Some(true));
                });
            },
        );
    }

    #[test]
    fn an_addon_air_source_awards_no_fan_advancements() {
        isolated_assembly(
            "glue::processing::fan::tests::an_addon_air_source_awards_no_fan_advancements",
            || {
                use crate::api::fan::{
                    AirCurrentSource, AirSourceQuery, refresh_air_source, register_air_source,
                };
                use crate::glue::advancements::{self, Owners};
                use crate::glue::subsystem::Subsystem as _;
                use crate::glue::trains::test_server::TestServer;
                use crate::platform::prelude::PlayersHost as _;
                const PLAYER: u128 = 0xA11CE;
                const FAN: [i32; 3] = [0, 64, 0];
                const DEPOT: [i32; 3] = [1, 64, 0];

                struct Processing;
                impl addon::FanProcessingType for Processing {
                    fn is_valid_at(&self, catalyst: &addon::Catalyst<'_>) -> bool {
                        catalyst.block == "create:depot"
                    }
                    fn can_process(&self, input: &addon::FanItem<'_>) -> bool {
                        input.item == "minecraft:coal"
                    }
                    fn process(&self, input: &addon::FanItem<'_>) -> Option<Vec<ItemStack>> {
                        Some(vec![stacks::stack(input.host, "minecraft:diamond", 1)?])
                    }
                }
                fn source(_: &AirSourceQuery<'_>) -> Option<AirCurrentSource> {
                    Some(AirCurrentSource::new(Direction::East, 128.0).with_max_distance(4.0))
                }
                fn install(r: &mut dyn crate::platform::Registrar) {
                    super::register(r);
                    r.block_key("mymod:electric_fan");
                    crate::glue::trains::test_server::game_kinds(r, &["mymod:electric_fan"]);
                }

                addon::register_fan_type("test:award", 500, &Processing).unwrap();
                register_air_source("mymod:electric_fan", source).unwrap();
                let (mut server, world) = TestServer::with_extra_states(
                    &[],
                    &[("create:depot", 0), ("mymod:electric_fan", 0)],
                    install,
                );
                server.whole_transactions = true;
                server.item_entities = Some(Vec::new());
                let depot_state = server.state("create:depot");
                server.hollow.insert(depot_state);
                server.join(PLAYER);
                server.place(FAN, "mymod:electric_fan");
                server.container(DEPOT, "create:depot", depot::SLOTS);
                server.put_slot(DEPOT, 0, Some(server.stack("minecraft:coal", 1)));
                let owner =
                    Compound::from([("Owner".into(), Tag::IntArray(vec![0, 0, 0, PLAYER as i32]))]);
                Owners.load_entity(&mut server.level(), FAN, Block::EncasedFan, &owner);
                let kind = Kind::Custom("test:award");
                with_test_world(world, || {
                    crate::glue::processing::recipes::install_empty();
                    // The depot is one tick from completing, so the handler's turn does work.
                    let held = depot::Held {
                        fan: fan::Progress {
                            by: Some(kind),
                            time: 0,
                        },
                        ..depot::Held::new(0, false)
                    };
                    with_world(|w| {
                        w.dims[0].depots.insert(DEPOT, Some(held));
                    });
                    assert_eq!(advancements::owner(0, FAN), Some(PLAYER));
                    assert!(server.player(PLAYER).is_some());

                    // The source's current is built and its depot handler converts an item.
                    let level = server.level().level;
                    refresh_air_source(&server, level, FAN);
                    begin_tick(&mut server.level());
                    assert_eq!(
                        with_world(|w| {
                            let f = w.dims[0].fans.get(&FAN)?;
                            Some((f.current.max, f.handlers.clone()))
                        }),
                        Some(Some((4.0, vec![(DEPOT, Some(kind))])))
                    );
                    assert_eq!(
                        server.barrel_slot(DEPOT),
                        Some(&server.stack("minecraft:diamond", 1))
                    );
                    assert!(
                        server.criteria.is_empty(),
                        "the fan turn and depot handler award nothing for an addon source: {:?}",
                        server.criteria
                    );

                    // A loose item converted in its current awards nothing either.
                    {
                        server.fake.level.entity(41, "minecraft:item");
                        let entity =
                            crate::platform::prelude::EntitiesHost::entity(&server.fake, 41)
                                .unwrap();
                        let coal = server.stack("minecraft:coal", 1);
                        let d = stacks::Dropped {
                            entity,
                            item: crate::platform::ItemEntityRef::new(entity),
                            stack: coal,
                            at: [0.5, 65.0, 0.5],
                            velocity: [0.0; 3],
                        };
                        let mut rng = processing::Rng::new(3);
                        let motion = [0.0, 0.0, 0.1];
                        let mut result = None;
                        for _ in 0..150 + 4 {
                            result = apply_to_loose(
                                &mut server.level(),
                                FAN,
                                kind,
                                &d,
                                motion,
                                &mut rng,
                                true,
                            );
                            if result.as_ref().is_some_and(|s| s != &d.stack) {
                                break;
                            }
                        }
                        assert_eq!(result, Some(server.stack("minecraft:diamond", 1)));
                        assert!(
                            server.criteria.is_empty(),
                            "a loose item's conversion awards nothing for an addon source: {:?}",
                            server.criteria
                        );
                    }
                });
            },
        );
    }

    static NOZZLE_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static NOZZLE_NONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    #[test]
    fn an_addon_air_sources_nozzle_uses_its_reach_and_holds_while_off() {
        isolated_assembly(
            "glue::processing::fan::tests::an_addon_air_sources_nozzle_uses_its_reach_and_holds_while_off",
            || {
                use crate::api::fan::{
                    AirCurrentSource, AirSourceQuery, refresh_air_source, register_air_source,
                };
                use crate::glue::trains::test_server::{AIR, TestServer};
                use std::sync::atomic::Ordering;
                fn source(_: &AirSourceQuery<'_>) -> Option<AirCurrentSource> {
                    if NOZZLE_NONE.load(Ordering::Relaxed) {
                        return None;
                    }
                    let speed = if NOZZLE_OFF.load(Ordering::Relaxed) {
                        0.0
                    } else {
                        128.0
                    };
                    Some(AirCurrentSource::new(Direction::East, speed).with_max_distance(7.0))
                }
                register_air_source("mymod:electric_fan", source).unwrap();
                let mut extra = states::tests::every_state(
                    "create:nozzle",
                    &[("facing", &["down", "up", "north", "south", "west", "east"])],
                    &[],
                );
                extra.extend([
                    ("mymod:electric_fan[powered=true]", 0),
                    ("mymod:electric_fan[powered=false]", 1),
                ]);
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    r.block_key("mymod:electric_fan");
                    crate::glue::trains::test_server::game_kinds(r, &["mymod:electric_fan"]);
                });
                const SOURCE: [i32; 3] = [0, 64, 0];
                const NOZZLE: [i32; 3] = [1, 64, 0];
                const NOZZLE_EAST: &str = "create:nozzle[facing=east]";
                server.place(SOURCE, "mymod:electric_fan[powered=true]");
                server.place(NOZZLE, NOZZLE_EAST);
                let nozzle_state = server.state(NOZZLE_EAST);
                with_test_world(world, || {
                    let nozzle_id = states::id(nozzle_state).unwrap();
                    with_world(|w| {
                        w.apply_block_change(0, NOZZLE, 0, nozzle_id, false);
                        w.dims[0]
                            .nozzles
                            .insert(NOZZLE, nozzle::Nozzle::new(Dir::East));
                        w.dims[0].nozzle_checks.push(NOZZLE);
                    });
                    let level = server.level().level;
                    refresh_air_source(&server, level, SOURCE);
                    begin_tick(&mut server.level());
                    assert_eq!(
                        with_world(|w| w.dims[0]
                            .nozzles
                            .get(&NOZZLE)
                            .map(|n| { (n.range, n.pushing, n.entities.len()) })),
                        Some(Some((7.0, true, 0))),
                        "the nozzle takes the source's own reach and pushing"
                    );
                    assert_eq!(server.blocks[&NOZZLE], nozzle_state);
                    let source_facing = with_world(|w| {
                        let d = &w.dims[0];
                        (
                            d.fans[&SOURCE].facing,
                            d.fans[&SOURCE].speed,
                            d.addon_fans.contains(&SOURCE),
                            d.running_fans.contains(&SOURCE),
                        )
                    });
                    assert_eq!(source_facing, Some((Some(Dir::East), 128.0, true, true)));
                    with_world(|w| {
                        w.dims[0]
                            .nozzles
                            .get_mut(&NOZZLE)
                            .unwrap()
                            .entities
                            .push(nozzle::Target::Item(77));
                    });

                    // Off: the source keeps its place and facing, holds the nozzle, and the
                    // nozzle takes a range of 0 once, letting go of what it held.
                    NOZZLE_OFF.store(true, Ordering::Relaxed);
                    server.place(SOURCE, "mymod:electric_fan[powered=false]");
                    refresh_air_source(&server, level, SOURCE);
                    begin_tick(&mut server.level());
                    assert_eq!(
                        with_world(|w| {
                            let d = &w.dims[0];
                            let n = d.nozzles.get(&NOZZLE)?;
                            Some((
                                (
                                    d.fans.get(&SOURCE).map(|f| (f.facing, f.speed)),
                                    d.running_fans.contains(&SOURCE),
                                ),
                                (n.range, n.entities.len()),
                            ))
                        }),
                        Some(Some(((Some((Some(Dir::East), 0.0)), false), (0.0, 0))))
                    );
                    assert_eq!(
                        server.blocks[&NOZZLE], nozzle_state,
                        "an off source still holds its nozzle"
                    );

                    // No source now (`None`): the nozzle goes at its next check.
                    NOZZLE_NONE.store(true, Ordering::Relaxed);
                    refresh_air_source(&server, level, SOURCE);
                    begin_tick(&mut server.level());
                    assert!(with_world(|w| !w.dims[0].fans.contains_key(&SOURCE)).unwrap_or(false));
                    assert_eq!(
                        server.blocks.get(&NOZZLE).copied(),
                        Some(server.state(AIR)),
                        "no source does not hold a nozzle"
                    );
                });
            },
        );
    }

    /// `NozzleBlock.canSurvive` behind a chunk border: Java's `getBlockEntity` loads the chunk and
    /// finds the fan.
    #[test]
    fn a_nozzle_stays_while_the_chunk_of_its_fan_is_not_loaded() {
        isolated_assembly(
            "glue::processing::fan::tests::a_nozzle_stays_while_the_chunk_of_its_fan_is_not_loaded",
            || {
                use crate::api::fan::{AirCurrentSource, AirSourceQuery, register_air_source};
                use crate::glue::trains::test_server::{AIR, TestServer};
                fn source(_: &AirSourceQuery<'_>) -> Option<AirCurrentSource> {
                    Some(AirCurrentSource::new(Direction::East, 64.0))
                }
                register_air_source("mymod:electric_fan", source).unwrap();
                const FAN: &str =
                    "create:encased_fan[axis_along_first=false,facing=east,waterlogged=false]";
                const ADDON: &str = "mymod:electric_fan[powered=true]";
                const NOZZLE_EAST: &str = "create:nozzle[facing=east]";
                let mut extra = states::tests::every_state(
                    "create:nozzle",
                    &[("facing", &["down", "up", "north", "south", "west", "east"])],
                    &[],
                );
                extra.push((FAN, 0));
                extra.push((ADDON, 0));
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    r.block_key("mymod:electric_fan");
                });
                let nozzle_state = server.state(NOZZLE_EAST);
                let nozzle_id = states::id(nozzle_state).unwrap();
                let air = server.state(AIR);
                with_test_world(world, || {
                    for (z, fan) in [(0, FAN), (4, ADDON)] {
                        let (source, nozzle) = ([15, 64, z], [16, 64, z]);
                        server.place(source, fan);
                        server.place(nozzle, NOZZLE_EAST);
                        with_world(|w| {
                            w.apply_block_change(0, nozzle, 0, nozzle_id, false);
                            w.dims[0]
                                .nozzles
                                .insert(nozzle, nozzle::Nozzle::new(Dir::East));
                        });
                        let check = |server: &mut TestServer| {
                            with_world(|w| w.dims[0].nozzle_checks.push(nozzle));
                            begin_tick(&mut server.level());
                            server.blocks[&nozzle]
                        };
                        server.unloaded.insert([0, 0]);
                        assert_eq!(check(&mut server), nozzle_state, "{fan}");
                        // Loaded again with nothing there, it breaks.
                        server.unloaded.clear();
                        server.place(source, AIR);
                        assert_eq!(check(&mut server), air, "{fan}");
                    }
                });
            },
        );
    }

    #[test]
    fn a_nozzle_on_an_unasked_source_asks_it_before_deciding() {
        isolated_assembly(
            "glue::processing::fan::tests::a_nozzle_on_an_unasked_source_asks_it_before_deciding",
            || {
                use crate::api::fan::{AirCurrentSource, AirSourceQuery, register_air_source};
                use crate::glue::trains::test_server::{AIR, TestServer};
                use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
                static MODE: AtomicU8 = AtomicU8::new(0);
                static ASKS: AtomicU32 = AtomicU32::new(0);
                fn source(_: &AirSourceQuery<'_>) -> Option<AirCurrentSource> {
                    ASKS.fetch_add(1, Ordering::Relaxed);
                    match MODE.load(Ordering::Relaxed) {
                        0 => Some(AirCurrentSource::new(Direction::East, 64.0)),
                        1 => Some(AirCurrentSource::new(Direction::East, 0.0)),
                        _ => None,
                    }
                }
                register_air_source("mymod:electric_fan", source).unwrap();
                let mut extra = states::tests::every_state(
                    "create:nozzle",
                    &[("facing", &["down", "up", "north", "south", "west", "east"])],
                    &[],
                );
                extra.push(("mymod:electric_fan[powered=true]", 0));
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    r.block_key("mymod:electric_fan");
                });
                const SOURCE: [i32; 3] = [0, 64, 0];
                const NOZZLE: [i32; 3] = [1, 64, 0];
                const NOZZLE_EAST: &str = "create:nozzle[facing=east]";
                server.place(SOURCE, "mymod:electric_fan[powered=true]");
                server.place(NOZZLE, NOZZLE_EAST);
                let nozzle_state = server.state(NOZZLE_EAST);
                let air = server.state(AIR);
                with_test_world(world, || {
                    let nozzle_id = states::id(nozzle_state).unwrap();
                    with_world(|w| {
                        w.apply_block_change(0, NOZZLE, 0, nozzle_id, false);
                        w.dims[0]
                            .nozzles
                            .insert(NOZZLE, nozzle::Nozzle::new(Dir::East));
                        w.dims[0].nozzle_checks.clear();
                    });
                    let queue_check = || {
                        with_world(|w| w.dims[0].nozzle_checks.push(NOZZLE));
                    };
                    let unask = || {
                        with_world(|w| {
                            w.dims[0].fans.remove(&SOURCE);
                            w.dims[0].addon_fans.remove(&SOURCE);
                            w.dims[0].running_fans.remove(&SOURCE);
                        });
                    };

                    // The source has never answered: a neighbour check must ask it, not
                    // break a nozzle on a working (on) source.
                    queue_check();
                    begin_tick(&mut server.level());
                    assert_eq!(ASKS.load(Ordering::Relaxed), 1);
                    assert_eq!(
                        with_world(|w| w.dims[0].fans[&SOURCE].facing),
                        Some(Some(Dir::East))
                    );
                    assert_eq!(server.blocks[&NOZZLE], nozzle_state);

                    // An off source also holds its nozzle once asked.
                    unask();
                    MODE.store(1, Ordering::Relaxed);
                    queue_check();
                    begin_tick(&mut server.level());
                    assert_eq!(ASKS.load(Ordering::Relaxed), 2);
                    assert_eq!(
                        with_world(|w| {
                            let f = &w.dims[0].fans[&SOURCE];
                            Some((f.facing, f.speed))
                        }),
                        Some(Some((Some(Dir::East), 0.0)))
                    );
                    assert_eq!(server.blocks[&NOZZLE], nozzle_state);

                    // No source there now: once asked, the nozzle goes.
                    unask();
                    MODE.store(2, Ordering::Relaxed);
                    queue_check();
                    begin_tick(&mut server.level());
                    assert_eq!(ASKS.load(Ordering::Relaxed), 3);
                    assert!(with_world(|w| !w.dims[0].fans.contains_key(&SOURCE)).unwrap_or(false));
                    assert_eq!(server.blocks.get(&NOZZLE).copied(), Some(air));
                });
            },
        );
    }

    #[test]
    fn a_nozzle_on_the_old_face_goes_when_a_source_turns() {
        isolated_assembly(
            "glue::processing::fan::tests::a_nozzle_on_the_old_face_goes_when_a_source_turns",
            || {
                use crate::api::fan::{
                    AirCurrentSource, AirSourceQuery, refresh_air_source, register_air_source,
                };
                use crate::glue::trains::test_server::{AIR, TestServer};
                use std::sync::atomic::{AtomicBool, Ordering};
                static NORTH: AtomicBool = AtomicBool::new(false);
                fn source(_: &AirSourceQuery<'_>) -> Option<AirCurrentSource> {
                    let facing = if NORTH.load(Ordering::Relaxed) {
                        Direction::North
                    } else {
                        Direction::East
                    };
                    Some(AirCurrentSource::new(facing, 64.0))
                }
                register_air_source("mymod:electric_fan", source).unwrap();
                let mut extra = states::tests::every_state(
                    "create:nozzle",
                    &[("facing", &["down", "up", "north", "south", "west", "east"])],
                    &[],
                );
                extra.push(("mymod:electric_fan[powered=true]", 0));
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    r.block_key("mymod:electric_fan");
                });
                const SOURCE: [i32; 3] = [0, 64, 0];
                const NOZZLE: [i32; 3] = [1, 64, 0];
                const NOZZLE_EAST: &str = "create:nozzle[facing=east]";
                server.place(SOURCE, "mymod:electric_fan[powered=true]");
                server.place(NOZZLE, NOZZLE_EAST);
                let nozzle_state = server.state(NOZZLE_EAST);
                let air = server.state(AIR);
                with_test_world(world, || {
                    let nozzle_id = states::id(nozzle_state).unwrap();
                    with_world(|w| {
                        w.apply_block_change(0, NOZZLE, 0, nozzle_id, false);
                        w.dims[0]
                            .nozzles
                            .insert(NOZZLE, nozzle::Nozzle::new(Dir::East));
                    });
                    let level = server.level().level;
                    refresh_air_source(&server, level, SOURCE);
                    begin_tick(&mut server.level());
                    assert_eq!(server.blocks[&NOZZLE], nozzle_state);
                    assert_eq!(
                        with_world(|w| w.dims[0].fans[&SOURCE].facing),
                        Some(Some(Dir::East))
                    );

                    // Turning the source makes the old front a neighbour check: its nozzle goes.
                    NORTH.store(true, Ordering::Relaxed);
                    refresh_air_source(&server, level, SOURCE);
                    begin_tick(&mut server.level());
                    assert_eq!(
                        with_world(|w| w.dims[0].fans[&SOURCE].facing),
                        Some(Some(Dir::North))
                    );
                    assert_eq!(server.blocks.get(&NOZZLE).copied(), Some(air));
                });
            },
        );
    }
}
