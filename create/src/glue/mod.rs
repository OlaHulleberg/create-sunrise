//! The game glue: Create's engine driven through the mod API. Each subsystem is one module;
//! `lib.rs` hands every hook to all of them through `SUBSYSTEMS`.

pub(crate) mod addon_calls;
pub mod addon_parts;
pub(crate) mod advancements;
pub mod blocks;
pub(crate) mod cardboard;
pub(crate) mod chain_drives;
pub(crate) mod clients;
pub(crate) mod closing;
mod commands;
pub mod config;
pub mod contraptions;
pub mod copycat;
pub mod cracks;
pub mod creative;
mod data_dir;
pub mod debug_info;
pub mod decor;
#[cfg(test)]
mod deployer_clicks;
#[cfg(test)]
mod deployer_items;
pub mod display;
pub(crate) mod drawn;
pub(crate) mod drops;
pub mod entity_data;
pub mod entityless;
pub mod equipment;
pub mod fluids;
pub mod gauges;
pub mod goggles;
pub(crate) mod hats;
mod heads;
pub mod interaction;
pub mod items;
pub(crate) mod journal;
mod kept;
pub mod keys;
pub mod kinetics;
pub(crate) mod lang;
mod layered_ore;
#[macro_use]
pub mod log;
pub mod logistics;
pub mod models;
pub mod names;
pub mod nearby;
pub(crate) mod nested;
pub mod net;
pub mod outline;
pub(crate) mod overlay;
pub(crate) mod own_speed;
pub mod owned;
pub mod packages;
pub mod persist;
pub(crate) mod pick;
pub mod pipelines;
pub(crate) mod ponder;
pub mod processing;
pub mod redstone;
pub mod schematics;
mod scrolled;
pub mod sequencer;
pub mod server;
pub(crate) mod settings_screen;
pub mod sources;
pub mod states;
pub mod stock;
pub mod subsystem;
mod templates;
pub(crate) mod told;
pub mod trains;
pub mod transmission;
pub mod world;
pub(crate) mod worn;

#[cfg(test)]
mod choices_tests;
#[cfg(test)]
mod configure_tests;
#[cfg(test)]
mod shown_tests;
#[cfg(test)]
mod sound_tests;
#[cfg(test)]
#[path = "../test_support/temp_dir.rs"]
mod temp_dir;
mod world_data;

use crate::platform::text::TextContent;
use crate::platform::{ClientHost, Compound, Host, ItemStack, ServerHost, Tag, Text};
use create_engine::world::StateTable;
use server::ServerLevel;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use subsystem::Subsystem;

/// Resolve a stack's hover name in the caller's language for plain labels and search.
pub(crate) fn item_name(host: &dyn Host, stack: &ItemStack) -> String {
    host.hover_name(stack)
        .map(|name| host.text_string(&name))
        .unwrap_or_default()
}

/// Keep the name as a translation argument: its style and any literal percent signs are data.
pub(crate) fn item_name_message(
    key: &str,
    fallback: Option<&str>,
    mut name: Text,
    count: Option<u32>,
) -> Text {
    if let Some(count) = count {
        name = name.append(Text::literal(format!(" x{count}")));
    }
    Text::new(TextContent::Translatable {
        key: key.to_owned(),
        fallback: fallback.map(str::to_owned),
        arguments: vec![name],
    })
}

/// `BlockState.isAir` by block name: air, cave air, void air.
pub(crate) fn is_air(name: &str) -> bool {
    matches!(
        name,
        "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
    )
}

/// A saved float: the NaN or infinity a damaged save holds reads as 0.
pub(crate) fn finite_f32(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

/// A saved float kept as its bits in an int: the NaN or infinity a damaged save holds reads
/// as 0.
pub(crate) fn f32_from_int_bits(bits: i32) -> f32 {
    finite_f32(f32::from_bits(bits as u32))
}

/// `items` as whole records of `N`; none where a partial record trails, since every record
/// after it would be misaligned.
pub(crate) fn records<const N: usize, T>(items: &[T]) -> Option<&[[T; N]]> {
    let (chunks, rest) = items.as_chunks::<N>();
    rest.is_empty().then_some(chunks)
}

/// `ints` as records of `N` ints, each with the entry of `items` beside it; none when the last
/// record is partial or the counts differ (a damaged save reads as nothing, never as a part).
pub(crate) fn paired<'a, const N: usize>(
    ints: &'a [i32],
    items: &'a [Tag],
) -> Option<impl Iterator<Item = (&'a [i32; N], &'a Tag)>> {
    let chunks = records::<N, _>(ints)?;
    (chunks.len() == items.len()).then(|| chunks.iter().zip(items))
}

/// `tag` under `key` of `data`, or no `key` at all for none: a compound written before keeps no
/// entry that has nothing to say now.
pub(crate) fn put_or_remove(data: &mut Compound, key: &str, tag: Option<Tag>) {
    match tag {
        Some(t) => {
            data.insert(key.into(), t);
        }
        None => {
            data.remove(&key.into());
        }
    }
}

/// A saved double: the NaN or infinity a damaged save holds reads as 0.
pub(crate) fn finite_f64(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

/// A saved double kept as two ints, high half first: the NaN or infinity a damaged save holds
/// reads as 0.
pub(crate) fn f64_from_halves(hi: i32, lo: i32) -> f64 {
    finite_f64(f64::from_bits(
        (u64::from(hi as u32) << 32) | u64::from(lo as u32),
    ))
}

/// A double as the two ints [`f64_from_halves`] reads, high half first.
pub(crate) fn f64_to_halves(v: f64) -> (i32, i32) {
    let bits = v.to_bits();
    ((bits >> 32) as u32 as i32, bits as u32 as i32)
}

/// A saved fraction (a progress, a lid, a position along a belt): within 0 to 1, and 0 for what
/// is no number.
pub(crate) fn unit_f32(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Every subsystem, in the order their level ticks run.
///
/// Before the kinetic solve, so that what they change turns in this tick's solve:
/// - `Equipment`: backtanks fill (first, ahead of Create's own tick).
/// - `Kinetics`: cranks and valves turn down, water wheels, clutches and gearshifts follow
///   redstone, chain drives, sequenced gearshifts. It declares the `create:kinetic` block entity
///   type in `register`, so whatever attaches to `kinetics::kind()` there comes after it.
/// - `Blocks`: sliding doors (postboxes open and shut at their menu, not here).
/// - `Redstone`: latches, controller rails, diodes, lamps, cuckoo clocks, links, then the
///   contents touched since the last tick.
/// - `Controller` (linked controllers), `Display` (display links), `Contraptions` (what Java runs
///   as entities: every contraption's actors, then gantries, stickers, mounted interfaces and
///   elevators; the other anchors assemble and move in the walk) and its `Drawing`.
/// - `Processing`: what comes before the machines' turns (deployers' redstone, nozzles, crushing
///   wheel controllers, blaze burners).
/// - `Fluids`: pipes and pumps, boilers, valves and hoses, tank states, spouts, drains.
/// - `Carts`, then `Trains` (the controls, the trains, the HUD, curves) and `TrainControls`.
/// - `Logistics`: vaults, chutes, then the level's block-entity walk: every block entity in
///   `Level.blockEntityTickers` order, its `KineticBlockEntity.tick` first, then its own turn
///   (pipes, tanks, spouts, drains, funnels, tunnels, depots, belts whose machines answer
///   `belt_process`, presses, mixers, basins, saws, drills, deployers, millstones, fans,
///   crushers, crafters, sequenced gearshifts and cranks, contraption anchors assembling or
///   moving, cart assemblers); `Colliders`, the structures where the walk left them; and
///   `Entities`, its part of the kinetic type.
/// - `processing::Tools`: what the machines' turns leave for clients, and the entities inside
///   turning saws and drills.
/// - `Arms`: mechanical arms, weighted ejectors.
/// - `redstone::Detectors`: smart observers and threshold switches, reading this tick's tank
///   changes before `fluids::Tanks` hands them on (and drains them).
/// - `kinetics::Solve`: the base ticks of block entities placed since the walk, the network
///   is solved, speeds go to clients.
///
/// After the solve:
/// - `Gauges`: dials the solve moved.
/// - `Packages`, `Stock`, `Schematics`, `Decor`, `Seats`, `Copycats`, `Items`: the
///   subsystems that tick after Create's own.
/// - `Comparators`, last: comparators beside every block whose output changed read it again.
///
/// The same order is the order the shared moments ask them in: the wheel goes to the train
/// controls before the value boxes; a left click to decor before the items; a placement to the
/// equipment before the items; the kinetic world hears of a block change before the others.
pub static SUBSYSTEMS: &[&dyn Subsystem] = &[
    &config::Config,
    &layered_ore::LayeredOres,
    &equipment::Equipment,
    &cardboard::Cardboard,
    &items::potato::PotatoCannon,
    &kinetics::Kinetics,
    &blocks::Blocks,
    &redstone::Redstone,
    &contraptions::controller::Controller,
    &display::Display,
    &contraptions::Contraptions,
    &contraptions::draw::Drawing,
    &processing::Processing,
    &fluids::Fluids,
    &trains::Carts,
    &trains::Trains,
    &trains::TrainControls,
    &interaction::Interaction,
    &logistics::Logistics,
    &contraptions::colliders::Colliders,
    &logistics::Entities,
    &processing::Tools,
    &logistics::Arms,
    &redstone::Detectors,
    &fluids::Tanks,
    &kinetics::Solve,
    &gauges::Gauges,
    &sources::Sources,
    &packages::Packages,
    &stock::Stock,
    &schematics::Schematics,
    &decor::Decor,
    &contraptions::seats::Seats,
    &hats::Hats,
    &copycat::Copycats,
    &items::Items,
    &redstone::Comparators,
    &advancements::Owners,
    &debug_info::DebugInfo,
    &commands::Commands,
    &settings_screen::SettingsScreen,
    &ponder::Ponder,
];

thread_local! {
    /// The subsystems that took what stood at a cell as gone when a structure landed there
    /// (`Subsystem::broken_for_landing`), by level and cell, until the notice of it.
    static BROKEN: RefCell<Broken> = RefCell::new(HashMap::new());
    /// The states blocks had before another of the same block since the level's last pass, by level
    /// and cell, with that one.
    static TURNED: RefCell<Turned> = RefCell::new(HashMap::new());
}

/// By level and cell, a block's state before and after.
type Turned = HashMap<(usize, [i32; 3]), (u32, u32)>;

/// By level and cell, subsystems by their place in [`SUBSYSTEMS`].
type Broken = HashMap<(usize, [i32; 3]), Vec<usize>>;

/// A moving structure broke the Create block `old` at `pos` to land there.
pub(crate) fn broken_for_landing(lv: &mut server::ServerLevel<'_>, pos: [i32; 3], old: u32) {
    entity_data::forget_loaded(lv.level, pos);
    let took: Vec<usize> = (0..SUBSYSTEMS.len())
        .filter(|&i| SUBSYSTEMS[i].broken_for_landing(lv, pos, old))
        .collect();
    BROKEN.with_borrow_mut(|b| b.insert((lv.dim, pos), took));
    for s in SUBSYSTEMS {
        s.entity_gone(lv.dim, pos);
    }
}

/// A level's pass begins: forgets the writes and landings before it whose notice never came. The
/// host sends that of one made in the pass once every subsystem has ticked, and none for a cell
/// back at what stood there before: what was written there is gone.
pub fn settle_unheard(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    BROKEN.with_borrow_mut(|b| b.retain(|(d, _), _| *d != dim));
    TURNED.with_borrow_mut(|t| t.retain(|(d, _), _| *d != dim));
    for (pos, has) in kinetics::take_written_now(dim) {
        if let Some(now) = lv.block_state(pos).map(states::id_or_none)
            && now != has
        {
            block_changed(dim, pos, has, now, server::update_all());
        }
    }
}

/// A committed change of a Create block, told to every subsystem (`Subsystem::block_changed`).
/// Where the engine has had a write there since `old` ([`kinetics::write_now`]) that did not last
/// until the notice, they are told of that one first.
pub fn block_changed(
    dim: usize,
    pos: [i32; 3],
    old: u32,
    new: u32,
    flags: crate::platform::BlockUpdateFlags,
) {
    let took = BROKEN.with_borrow_mut(|b| b.remove(&(dim, pos)));
    let block = |id| states::state(id).map(crate::platform::BlockState::block);
    if old != new && block(old).is_some() && block(old) == block(new) {
        TURNED.with_borrow_mut(|t| t.insert((dim, pos), (old, new)));
    }
    if let Some(has) = kinetics::written_now(dim, pos, old)
        && has != new
    {
        if has == old {
            kinetics::forget_written(dim, pos);
        } else {
            tell_change(dim, pos, old, has, flags, took);
        }
        tell_change(dim, pos, has, new, flags, None);
    } else {
        tell_change(dim, pos, old, new, flags, took);
    }
}

/// Whether nothing the block entity of `old` held drops as `new` replaces it: the write skips
/// its side effects (`/setblock`, `/fill` and the source of `/clone move`).
pub(crate) fn keeps_contents(old: u32, new: u32, flags: crate::platform::BlockUpdateFlags) -> bool {
    let block = |id| states::state(id).map(crate::platform::BlockState::block);
    flags.contains(crate::platform::BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS)
        && block(old) != block(new)
}

/// As `keeps_contents`, for what the `was` there held besides an inventory: a placard's item, a
/// lectern's controller and a bracket drop from the block itself (`onRemove`), unless the write
/// suppresses drops.
pub(crate) fn empties(
    was: create_engine::Block,
    old: u32,
    new: u32,
    flags: crate::platform::BlockUpdateFlags,
) -> bool {
    keeps_contents(old, new, flags)
        && (flags.contains(crate::platform::BlockUpdateFlags::SUPPRESS_DROPS)
            || !decor::drops_by_itself(was))
}

/// A block entity with data took the place of the one at `pos`, whose block has `state` now: where
/// it had that before the host tells no change, else one of the state alone. The old one goes as it
/// stood, as `/setblock` takes it, before the new one's data is read.
pub fn entity_replaced(dim: usize, pos: [i32; 3], state: u32) {
    let cleared = crate::platform::BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS
        | crate::platform::BlockUpdateFlags::KNOWN_SHAPE;
    world::with_world(|w| w.belt_copied_over(dim, pos));
    let turned = TURNED.with_borrow_mut(|t| t.remove(&(dim, pos)));
    let was = match turned {
        Some((was, is)) if is == state => {
            tell_change(dim, pos, state, was, server::update_all(), None);
            was
        }
        _ => state,
    };
    tell_change(dim, pos, was, 0, cleared, None);
    tell_change(dim, pos, 0, state, server::update_all(), None);
}

/// Tells every subsystem of a change, those in `took` without what stood there.
fn tell_change(
    dim: usize,
    pos: [i32; 3],
    old: u32,
    new: u32,
    flags: crate::platform::BlockUpdateFlags,
    took: Option<Vec<usize>>,
) {
    // One broken for a landing was told of as it broke; what landed may have been shown since.
    let block = |id| states::state(id).map(crate::platform::BlockState::block);
    // `TrackBlock.onRemove`: a plain track has none of the curves of the one it replaces.
    let plain = world::with_world(|w| w.loses_curves(old, new)) == Some(true);
    let entity_gone = took.is_none() && old != 0 && (block(old) != block(new) || plain);
    if entity_gone {
        let info = |id| world::with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten();
        let (was, is) = (info(old), info(new));
        if let Some(was) = was
            && (plain || !is.is_some_and(|b| create_engine::world::keeps_block_entity(was, b)))
        {
            entity_data::untold(dim, pos);
            entity_data::saved_gone(dim, pos, was);
            let cleared = keeps_contents(old, new, flags);
            let suppressed = flags.contains(crate::platform::BlockUpdateFlags::SUPPRESS_DROPS);
            entity_data::leaving(dim, pos, was, cleared, !(cleared && suppressed));
            if empties(was, old, new, flags) {
                entity_data::emptied(dim, pos, was);
            }
        }
    }
    for (i, s) in SUBSYSTEMS.iter().enumerate() {
        let gone = took.as_ref().is_some_and(|t| t.contains(&i));
        let old = if gone { 0 } else { old };
        if entity_gone {
            s.entity_gone(dim, pos);
        }
        if (old, new) != (0, 0) {
            s.block_changed(dim, pos, old, new, flags);
        }
    }
}

/// `LevelTickEvent.Post` for level `dim` if the game doesn't tick it in this server tick.
pub fn idle_tick(host: &mut dyn ServerHost, dim: usize) {
    if !world::take_turn(dim) {
        return;
    }
    let Some(dimension) = world::level_id(dim) else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let running = world::running();
    for s in SUBSYSTEMS {
        if running || s.runs_frozen() {
            s.idle_tick(&mut lv);
        }
    }
}

thread_local! {
    /// The columns of each level whose saved data the subsystems have been given.
    static COLUMNS: RefCell<HashSet<(usize, [i32; 2])>> = RefCell::new(HashSet::new());
    /// The client's copy of the engine's state table, for drawing (a client of a remote server
    /// has no server thread of its own to build it).
    static CLIENT_TABLE: RefCell<Option<StateTable>> = const { RefCell::new(None) };
}

/// `FilteringBehaviour.getRenderDistance` for the block at `pos`: whether the camera is that near.
fn slots_near(host: &dyn crate::platform::ClientHost, pos: [i32; 3]) -> bool {
    let camera = || host.camera_entity()?.position(host);
    let max = f64::from(config::client().filter_item_render_distance);
    camera().is_none_or(|p| {
        let off = |i: usize| p[i] - f64::from(pos[i]) - 0.5;
        (0..3).map(|i| off(i) * off(i)).sum::<f64>() <= max * max
    })
}

/// A block entity being drawn (`block_entity_submit`, or one the glue draws itself riding a
/// structure).
pub struct Submit<'a> {
    pub pos: [i32; 3],
    pub block: &'a str,
    pub state: crate::platform::BlockState,
    pub entity: crate::platform::BlockEntityDataView<'a>,
    pub draw: &'a mut dyn crate::platform::BlockEntityDrawContext,
    /// The structure it rides; none for a standing one.
    pub riding: Option<Riding<'a>>,
}

/// Where a riding block entity is in its structure (`ClientContraption`'s level).
#[derive(Clone, Copy)]
pub struct Riding<'a> {
    /// Its own place (its `getBlockPos`).
    pub at: [i32; 3],
    /// The block at a place.
    pub block: &'a dyn Fn([i32; 3]) -> Option<crate::platform::BlockState>,
    /// Its centre in the world as it is drawn.
    pub centre: Option<[f64; 3]>,
    /// The way from its centre to the camera, in its structure's turn.
    pub camera: Option<[f64; 3]>,
}

impl<'a> Submit<'a> {
    /// Keeps what is drawn until its data changes, but not while a head in it may get its skin.
    pub fn keep(&mut self) {
        if self.riding.is_some()
            || !heads::waits(self.pos, self.entity.nbt(), std::time::Instant::now())
        {
            self.draw.keep();
        }
    }

    /// Its position in its own level: the world, or the structure it rides.
    pub fn at(&self) -> [i32; 3] {
        self.riding.map_or(self.pos, |r| r.at)
    }

    /// The block `by` from it in its own level.
    pub fn beside(
        &self,
        host: &dyn crate::platform::ClientHost,
        by: [i32; 3],
    ) -> Option<crate::platform::BlockState> {
        let at = self.at();
        let p = [0, 1, 2].map(|i| at[i] + by[i]);
        match self.riding {
            Some(r) => (r.block)(p),
            None => host.level(host.dimension())?.block_state(host, p),
        }
    }

    /// What the block entity's subsystems kept for it as it was taken (`Subsystem::carry_out`).
    pub fn carried(&self) -> Option<&crate::platform::Compound> {
        let key = contraptions::actors::SHOWN_CARRIED;
        match self.entity.nbt().get(&key.into()) {
            Some(crate::platform::Tag::Compound(c)) => Some(c),
            _ => None,
        }
    }

    /// `FilteringBehaviour.getRenderDistance`: whether the player is near enough to see the items in its
    /// slots; always on a structure. What is drawn by this isn't kept.
    pub fn slots_seen(&self, host: &dyn crate::platform::ClientHost) -> bool {
        self.riding.is_some() || slots_near(host, self.pos)
    }

    /// Begin Create's draw for a standing block entity, unless its alias supplies its own.
    pub fn of(event: &'a mut crate::platform::BlockEntitySubmitEvent<'_>) -> Option<Submit<'a>> {
        Self::standing(
            event.pos,
            event.block,
            event.state,
            event.entity,
            &mut *event.draw,
        )
    }

    fn standing(
        pos: [i32; 3],
        block: &'a str,
        state: crate::platform::BlockState,
        entity: crate::platform::BlockEntityDataView<'a>,
        draw: &'a mut dyn crate::platform::BlockEntityDrawContext,
    ) -> Option<Self> {
        if states::keeps_renderer(state) || ponder::stands_for_scene(entity.nbt()) {
            return None;
        }
        Some(Submit {
            pos,
            block,
            state,
            entity,
            draw,
            riding: None,
        })
    }
}

/// `ConnectivityHandler.isConnected` for connected textures: the block at `pos` joins the blocks
/// of the multiblock whose controller is `controller` (`BlockPos.asLong`), none for None.
pub fn connection_group(
    lv: &mut server::ServerLevel<'_>,
    pos: [i32; 3],
    controller: Option<[i32; 3]>,
) {
    let group = controller.map(|[x, y, z]| {
        ((i64::from(x) & 0x3FF_FFFF) << 38
            | (i64::from(z) & 0x3FF_FFFF) << 12
            | (i64::from(y) & 0xFFF)) as u64
    });
    let level = lv.level;
    let _ = level.set_connection_group(&mut *lv.host, pos, group);
}

/// Registers one of Create's particle types (`ICustomParticleData.createType`, which does not
/// override the limiter). Each particle keeps its own state, so the options carry nothing.
pub fn particle_type(
    r: &mut dyn crate::platform::Registrar,
    id: &str,
) -> crate::platform::ParticleType<()> {
    r.register_particle_type(
        id,
        false,
        crate::platform::ParticleMapCodec::unit(),
        crate::platform::ParticleStreamCodec::wire(),
    )
}

/// The server's block entity of a `block_entity_on_load`, and the host to reach it with.
pub fn loaded_entity<'a>(
    subject: &'a mut crate::platform::BlockEntitySideScope<'_>,
) -> Option<(
    crate::platform::BlockEntityRef,
    &'a mut dyn crate::platform::ServerHost,
)> {
    let crate::platform::BlockEntitySideScope::Server(scope) = subject else {
        return None;
    };
    let entity = scope.with_view(|v| v.handle())?;
    Some((entity, scope.host()))
}

/// Gives the subsystems column `chunk`'s saved data, once while it is loaded: when the column
/// loads, or earlier when one of its block entities loads first.
pub fn ensure_column(host: &mut dyn ServerHost, dimension: &str, chunk: [i32; 2]) {
    if let Some(mut lv) = ServerLevel::new(host, dimension) {
        ensure_column_in(&mut lv, chunk);
    }
}

/// [`ensure_column`] of a level at hand.
pub fn ensure_column_in(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) {
    if !contraptions::log::awaited(lv.dim, chunk)
        && COLUMNS.with_borrow_mut(|c| c.insert((lv.dim, chunk)))
    {
        load_column(lv, chunk);
    }
}

/// Column `chunk` of `lv`, which was in the level before the mod could read it
/// (`contraptions::log::awaited`), is read now, with the block entities the game told of.
pub(crate) fn column_came(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) {
    ensure_column_in(lv, chunk);
    let [x, z] = chunk.map(|v| v << 4);
    let (min, max) = ([x, i32::MIN, z], [x + 16, i32::MAX, z + 16]);
    let all = lv.level.block_entities(&*lv.host, min, max);
    for pos in all.into_iter().flatten().map(|e| e.pos) {
        if let Some(entity) = lv.host.block_entity(lv.level, pos) {
            kinetics::entity_came(&mut *lv.host, entity);
            addon_parts::entity_came(&mut *lv.host, entity);
            contraptions::hinge::entity_came(&mut *lv.host, entity);
        }
    }
}

fn load_column(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) {
    let data = persist::read(lv, chunk);
    // Old keys move into the railway, which is not read yet (the overworld opens it): the column
    // is neither read nor rewritten now, and is asked for again.
    if trains::railway_data::legacy_waits(lv, &data) {
        forget_column(lv.dim, chunk);
        return;
    }
    for s in SUBSYSTEMS {
        s.chunk_load(lv, chunk, &data);
    }
    let legacy = persist::holds_legacy(&data);
    if legacy {
        persist::mark_unsaved(lv.dim, chunk);
    }
    entity_data::load_with_column(lv, chunk, legacy);
}

/// Has the subsystems read the data block entities of `lv` loaded since they last asked: a
/// column's when it comes in, then each one `/data` or a placement gives a block entity.
pub fn load_entities(lv: &mut ServerLevel<'_>) {
    entity_data::drop_left(lv);
    for chunk in entity_data::pending_columns(lv) {
        if contraptions::log::awaited(lv.dim, chunk) {
            continue;
        }
        if COLUMNS.with_borrow_mut(|c| c.insert((lv.dim, chunk))) {
            load_column(lv, chunk);
        } else {
            entity_data::load(lv, chunk, false);
            // What they took of it is not all it held: a copy has its own place.
            persist::mark_unsaved(lv.dim, chunk);
        }
    }
}

/// Column `chunk` of level `dim` left: the next load reads its data again.
pub fn forget_column(dim: usize, chunk: [i32; 2]) {
    COLUMNS.with_borrow_mut(|c| c.remove(&(dim, chunk)));
}

/// Whether the subsystems have had the data of column `chunk` of level `dim`.
fn column_told(dim: usize, chunk: [i32; 2]) -> bool {
    COLUMNS.with_borrow(|c| c.contains(&(dim, chunk)))
}

/// The columns of level `dim` whose data the subsystems have had.
fn columns_told(dim: usize) -> Vec<[i32; 2]> {
    COLUMNS.with_borrow(|c| c.iter().filter(|c| c.0 == dim).map(|c| c.1).collect())
}

/// Whether a level has column `chunk` loaded.
fn column_loaded(chunk: [i32; 2]) -> bool {
    let levels = world::with_world(|w| w.dims.len()).unwrap_or(0);
    COLUMNS.with_borrow(|c| (0..levels).any(|dim| c.contains(&(dim, chunk))))
}

/// Forgets every column, and the writes and landings whose notice never came (the world closed).
pub fn forget_columns() {
    COLUMNS.with_borrow_mut(HashSet::clear);
    told::forget();
    nearby::forget();
    entityless::forget();
    BROKEN.with_borrow_mut(HashMap::clear);
    TURNED.with_borrow_mut(HashMap::clear);
    kinetics::forget_all_written();
}

/// Runs `f` on the client's state table, building it on first use. `None` when Create's blocks
/// are not in the game.
pub fn client_table<R>(host: &dyn Host, f: impl FnOnce(&StateTable) -> R) -> Option<R> {
    CLIENT_TABLE.with_borrow_mut(|t| {
        if t.is_none() {
            *t = states::open(host);
        }
        t.as_ref().map(f)
    })
}

/// The Create block and facts of `state` on this client, as its table knows them.
pub(crate) fn client_state(
    host: &dyn Host,
    state: crate::platform::BlockState,
) -> Option<(create_engine::Block, create_engine::parts::StateInfo)> {
    client_table(host, |t| {
        t.get(states::id(state)?)
            .map(|(block, info)| (block, *info))
    })
    .flatten()
}

/// The player behind a click on the server: the one acting, a fake one (a deployer's) too, else
/// the real player with its UUID (`ServerHost::player` finds no fake one).
pub(crate) fn clicker(
    host: &dyn ServerHost,
    click: &crate::platform::BlockClick<'_>,
) -> Option<crate::platform::PlayerRef> {
    player_of(host, click.player)
}

/// [`clicker`] by its UUID.
pub(crate) fn player_of(host: &dyn ServerHost, uuid: u128) -> Option<crate::platform::PlayerRef> {
    host.players()
        .acting_player()
        .filter(|p| p.uuid() == uuid)
        .or_else(|| host.player(uuid))
}

/// Whether `player` is a fake one (a deployer's).
pub(crate) fn is_fake(
    host: &dyn crate::platform::Host,
    player: crate::platform::PlayerRef,
) -> bool {
    player.is_fake(host) == Some(true)
}

/// Where in its block `player`'s click must land on a value box
/// (`ValueSettingsInputHandler.onBlockActivated`): None for a fake player, whose click is the
/// box's on any side that has it.
pub(crate) fn aim(
    host: &dyn crate::platform::Host,
    player: crate::platform::PlayerRef,
    click: &crate::platform::BlockClick<'_>,
) -> Option<[f64; 3]> {
    (!is_fake(host, player))
        .then(|| [0, 1, 2].map(|i| click.hit.point[i] - f64::from(click.pos[i])))
}

/// A block's answer to a click (`create_engine::block_use`) as the hook's result.
pub(crate) fn click_result(
    answer: create_engine::block_use::Answer,
) -> crate::platform::InteractionResult {
    match answer {
        create_engine::block_use::Answer::Success => crate::platform::InteractionResult::Success,
        create_engine::block_use::Answer::Fail => crate::platform::InteractionResult::Fail,
    }
}

/// What the client's renderers kept by position of the block entity at `pos` goes: another came
/// there.
fn forget_drawn(pos: [i32; 3]) {
    fluids::client::forget_segments(pos);
    contraptions::actor_draw::forget_placed(pos);
    heads::forget(pos);
    interaction::forget_value(pos);
}

/// The same of those no longer there, looked for once a second.
pub fn forget_gone(host: &dyn ClientHost) {
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    if level.game_time(host).is_none_or(|t| t % 20 != 0) {
        return;
    }
    retain_drawn(&|pos| contraptions::draw::rides(pos) || host.block_entity(level, pos).is_some());
}

fn retain_drawn(there: &dyn Fn([i32; 3]) -> bool) {
    fluids::client::retain_segments(there);
    contraptions::actor_draw::retain_placed(there);
    heads::retain(there);
    interaction::retain_values(there);
}

/// The client left its world.
pub fn client_reset(host: &mut dyn ClientHost) {
    schematics::leave(host);
    CLIENT_TABLE.with_borrow_mut(|t| *t = None);
    models::forget();
    contraptions::joined::forget();
    nearby::client_reset();
    heads::client_reset();
    for s in SUBSYSTEMS {
        s.client_reset();
    }
}

/// Whether `block` is in the block tag named `tag` (`minecraft:rails`): the tag's key is looked
/// up in `tags` by its name, and `None` when the name or the tag does not exist.
pub fn block_in_tag(
    tags: &dyn crate::platform::Tags,
    block: crate::platform::BlockKey,
    tag: &str,
) -> Option<bool> {
    tags.block_in_tag(
        block,
        tags.key(&crate::platform::Identifier::parse(tag).ok()?)?
            .typed(),
    )
}

/// The block-local boxes of `state`'s `kind` shape at `pos` (`BlockState.getShape`,
/// `getCollisionShape`), none when the level or state is unavailable.
pub fn block_shape(
    level: crate::platform::LevelRef,
    host: &dyn crate::platform::Host,
    state: crate::platform::BlockState,
    pos: [i32; 3],
    kind: crate::platform::BlockShapeKind,
) -> Option<Vec<[f64; 6]>> {
    let mut boxes = Vec::new();
    level
        .visit_block_shape(host, state, pos, kind, &mut |b| {
            boxes.push(b);
            std::ops::ControlFlow::Continue(())
        })
        .map(|_| boxes)
}

/// Whether Sunrise's sturdy-face answer is `name`'s own: a mod's block gets that of the vanilla
/// block it is declared from, whatever its shapes.
fn answers_its_own_support(name: Option<&str>) -> bool {
    name.is_none_or(|n| n.starts_with("minecraft:"))
}

/// `BlockState.isFaceSturdy(level, pos, face)`; a mod's block by its collision shape, which is
/// what `getBlockSupportShape` gives unless overridden.
pub fn face_sturdy(
    level: crate::platform::LevelRef,
    host: &dyn crate::platform::Host,
    pos: [i32; 3],
    face: create_engine::kinetics::Dir,
) -> bool {
    use crate::platform::{BlockShapeKind, SupportType};
    let Some(state) = level.block_state(host, pos) else {
        return false;
    };
    if answers_its_own_support(state.block().id(host)) {
        return level.block_face_sturdy(host, pos, decor::face_of(face), SupportType::Full)
            == Some(true);
    }
    block_shape(level, host, state, pos, BlockShapeKind::Collision)
        .is_some_and(|boxes| create_engine::shapes::face_full(&boxes, face))
}

/// `face_sturdy` in a callback's level.
pub fn level_face_sturdy(
    level: &dyn crate::platform::LevelHost,
    pos: [i32; 3],
    face: create_engine::kinetics::Dir,
) -> bool {
    use crate::platform::SupportType;
    let Some(state) = level.block_state(pos) else {
        return false;
    };
    if answers_its_own_support(level.state_block(state)) {
        return level.block_face_sturdy(pos, decor::face_of(face), SupportType::Full) == Some(true);
    }
    level.collision_shape(pos).is_some_and(|shape| {
        create_engine::shapes::face_full(&shape.boxes().collect::<Vec<_>>(), face)
    })
}

/// The world-space boxes of the block collision shapes meeting `bounds`
/// (`CollisionGetter.getBlockCollisions`), none when the level is unavailable.
pub fn collision_boxes(
    level: crate::platform::LevelRef,
    host: &dyn crate::platform::Host,
    bounds: [f64; 6],
) -> Option<Vec<[f64; 6]>> {
    let mut boxes = Vec::new();
    level
        .visit_block_collisions(host, bounds, &mut |shape| {
            boxes.extend(shape.boxes());
            std::ops::ControlFlow::Continue(())
        })
        .map(|_| boxes)
}

/// The entities riding `entity`, none when it cannot be read.
pub fn passengers(
    entity: crate::platform::EntityRef,
    host: &dyn crate::platform::Host,
) -> Option<Vec<crate::platform::EntityRef>> {
    let mut riders = Vec::new();
    entity
        .visit_passengers(host, &mut |rider| {
            riders.push(rider);
            std::ops::ControlFlow::Continue(())
        })
        .ok()
        .map(|_| riders)
}

/// `living`'s modifiers on `attribute`, none when it cannot be read; one whose id does not parse
/// is left out.
pub fn attribute_modifiers(
    living: crate::platform::LivingRef,
    host: &dyn crate::platform::Host,
    attribute: &str,
) -> Option<Vec<crate::platform::AttributeModifier>> {
    let mut modifiers = Vec::new();
    living
        .visit_attribute_modifiers(host, attribute, &mut |m| {
            if let Ok(id) = crate::platform::Identifier::parse(m.id) {
                modifiers.push(crate::platform::AttributeModifier::new(
                    id,
                    m.amount,
                    m.operation,
                ));
            }
            std::ops::ControlFlow::Continue(())
        })
        .ok()
        .map(|_| modifiers)
}

/// The menu `uuid`'s player has open, when its window is `window`.
pub fn open_menu(
    host: &dyn crate::platform::Host,
    uuid: u128,
    window: i32,
) -> Option<crate::platform::MenuRef> {
    let menu = host.player(uuid)?.container_menu(host)?;
    (menu.container_id(host) == Some(window)).then_some(menu)
}

/// What a player's cursor carried as they died, and where it is dropped, with its motion.
struct Carried {
    player: u128,
    level: crate::platform::LevelRef,
    at: [f64; 3],
    motion: [f64; 3],
    stack: crate::platform::ItemStack,
    /// How much of it is out of the inventory again, and what each slot held without it.
    taken: u32,
    before: Vec<(u32, u32)>,
}

impl Carried {
    /// Takes what the game put in the inventory out again. The stack it joined stays as it is now:
    /// a filter's menu saves into it as it closes.
    fn take_back(
        &mut self,
        host: &mut dyn crate::platform::ServerHost,
        player: crate::platform::PlayerRef,
    ) {
        use owned::OwnedInventory as _;
        for (slot, mut now) in player.inventory_slots(&*host).unwrap_or_default() {
            let had = self.before.iter().find(|(s, _)| *s == slot);
            let had = had.map_or(0, |(_, n)| *n);
            let left = self.stack.count() - self.taken;
            let gained = now.count().saturating_sub(had).min(left);
            if gained == 0 {
                continue;
            }
            let rest = now.count() - gained;
            let kept = (rest > 0 && now.set_count(rest).is_ok()).then_some(now);
            if kept.is_some() == (rest > 0) && player.set_inventory_slot(host, slot, kept).is_ok() {
                self.taken += gained;
            }
        }
    }
}

thread_local! {
    static CARRIED: RefCell<Vec<Carried>> = const { RefCell::new(Vec::new()) };
}

/// Closes the menu `uuid`'s player has open (`ServerPlayer.closeContainer`). A dead player drops
/// what the cursor carries (`AbstractContainerMenu.removed`); the game puts it in the inventory,
/// which has dropped its items already and is gone at the respawn, so it is taken out again.
pub fn close_menu(host: &mut dyn crate::platform::ServerHost, uuid: u128) {
    use owned::OwnedInventory as _;
    let Some(player) = host.player(uuid) else {
        return;
    };
    let Some(menu) = player.container_menu(&*host) else {
        return;
    };
    let dead = player.entity().is_alive(&*host) == Some(false);
    let carried = menu.carried(&*host).flatten().filter(|_| dead);
    let Some((stack, (level, at, motion))) = carried.zip(thrown_from(&*host, player)) else {
        menu.close_container(host);
        return;
    };
    let before = player.inventory_slots(&*host).unwrap_or_default();
    let mut carried = Carried {
        player: uuid,
        level,
        at,
        motion,
        stack,
        taken: 0,
        before: before.iter().map(|(i, s)| (*i, s.count())).collect(),
    };
    menu.close_container(host);
    carried.take_back(host, player);
    CARRIED.with_borrow_mut(|c| c.push(carried));
}

/// Where `Player.drop(stack, false)` throws a stack from, and how; the API refuses it for a dead
/// player.
fn thrown_from(
    host: &dyn crate::platform::ServerHost,
    player: crate::platform::PlayerRef,
) -> Option<(crate::platform::LevelRef, [f64; 3], [f64; 3])> {
    let entity = player.entity();
    let eye = entity.eye_position(host);
    let [x, y, z] = eye.or_else(|| entity.position(host))?;
    let look = entity.view_vector(host).unwrap_or_default();
    let motion = [look[0] * 0.3, look[1] * 0.3 + 0.1, look[2] * 0.3];
    Some((player.level(host)?, [x, y - 0.3, z], motion))
}

/// Drops what the players who died in this tick carried. A chest's drops a tick later too: dropped
/// at the death, an explosion that killed the player would destroy it. Killed by a projectile, the
/// player gets it back only after the projectile's tick.
pub fn drop_carried(host: &mut dyn crate::platform::ServerHost) {
    for mut c in CARRIED.take() {
        if let Some(player) = host.player(c.player) {
            c.take_back(host, player);
        }
        if c.taken == 0 || c.stack.set_count(c.taken).is_err() {
            continue;
        }
        let [x, y, z] = c.at;
        let spawned = c
            .level
            .spawn_item_with_motion(host, x, y, z, c.stack, c.motion, 40);
        if !matches!(spawned, Ok(Some(_))) {
            create_log!("[create] what a dead player carried could not be dropped: {spawned:?}");
        }
    }
}

/// What the blocks of `lv` that went held lies in the level, and the blocks around them are
/// published without it.
pub fn drop_gone(lv: &mut ServerLevel<'_>) {
    let mut dropped = entity_data::any_left(lv.level);
    entity_data::drop_left(lv);
    loop {
        for s in SUBSYSTEMS {
            dropped |= s.drop_gone(lv);
        }
        if !std::mem::take(&mut dropped) {
            return;
        }
        persist::publish(lv);
    }
}

/// Before the world is saved: what gone blocks held lies in the level, as the save no longer has
/// the blocks.
pub fn drop_before_save(host: &mut dyn crate::platform::ServerHost) {
    for dim in 0..world::with_world(|w| w.dims.len()).unwrap_or(0) {
        let Some(id) = world::level_id(dim) else {
            continue;
        };
        let Some(mut lv) = ServerLevel::new(host, &id) else {
            continue;
        };
        if lv.level.in_place(&*lv.host) {
            contraptions::cabins::land_waiting(&mut lv);
            load_entities(&mut lv);
            drop_gone(&mut lv);
        }
    }
}

/// The server is gone, and its levels.
pub fn forget_carried() {
    CARRIED.take();
}

/// A dead player's menu of ours is closed at once: the game closes it later, and loses what the
/// cursor carries when the client asks for the close first.
pub fn close_dead_players_menu(
    host: &mut dyn crate::platform::ServerHost,
    player: crate::platform::PlayerRef,
) {
    let ours = || {
        let kind = player.container_menu(&*host)?.kind(&*host)??;
        Some(kind.starts_with("create:"))
    };
    if player.entity().is_alive(&*host) == Some(false) && ours() == Some(true) {
        close_menu(host, player.uuid());
    }
}

#[cfg(test)]
mod close_menu_tests {
    use super::owned::OwnedInventory as _;
    use super::trains::test_server::{TestServer, isolated_assembly};
    use crate::platform::{PlayerRef, calls::LivingDeathPostCall};

    fn in_game(test: &str, run: impl FnOnce(&mut TestServer, PlayerRef)) {
        isolated_assembly(test, || {
            let items = ["minecraft:coal", "create:filter"];
            let (mut s, world) = TestServer::with_create(&[], &items);
            crate::glue::world::with_test_world(world, || {
                s.whole_transactions = true;
                s.join(1);
                s.standing.push((1, [0.0; 3]));
                let player = (&s as &dyn crate::platform::ServerHost).player(1).unwrap();
                run(&mut s, player);
            });
        });
    }

    /// The player's menu open with 5 coal on its cursor.
    fn open(s: &mut TestServer, player: PlayerRef) {
        s.dead.clear();
        s.menu = Some((player, Some(s.stack("minecraft:coal", 5))));
    }

    /// The player dies, as the game tells the mod.
    fn die(s: &mut TestServer, player: PlayerRef) {
        s.dead = vec![player.entity()];
        let call = LivingDeathPostCall {
            entity: 1,
            kind: "minecraft:player",
            damage_type: "minecraft:explosion",
            attacker: 0,
            player: Some(player.uuid()),
            credited_player: None,
            message_key: None,
        };
        crate::platform::dispatch_living_death_post(s, call);
    }

    fn dropped(s: &mut TestServer) -> Vec<u32> {
        s.dropped_stacks.drain(..).map(|s| s.count()).collect()
    }

    fn bag(s: &TestServer) -> u32 {
        s.carried(1).iter().map(|c| c.1).sum()
    }

    /// What lies in the level as the death is told may be destroyed by what killed the player.
    #[test]
    fn a_dead_player_drops_what_the_cursor_carries_once_the_tick_ends() {
        in_game(
            "glue::close_menu_tests::a_dead_player_drops_what_the_cursor_carries_once_the_tick_ends",
            |s, player| {
                let ends: [fn(&mut TestServer); 3] = [
                    |s| s.server_tick(true, &[]),
                    |s| crate::platform::dispatch_world_save_start(s, true),
                    |s| crate::platform::dispatch_server_stopping(s, true),
                ];
                for end in ends {
                    open(s, player);
                    die(s, player);
                    assert!(s.menu.is_none());
                    assert_eq!((dropped(s), bag(s)), (vec![], 0));
                    end(s);
                    assert_eq!((dropped(s), bag(s)), (vec![5], 0));
                    s.server_tick(true, &[]);
                    assert_eq!((dropped(s), bag(s)), (vec![], 0));
                }
            },
        );
    }

    #[test]
    fn who_leaves_in_the_tick_of_the_death_still_drops_it() {
        in_game(
            "glue::close_menu_tests::who_leaves_in_the_tick_of_the_death_still_drops_it",
            |s, player| {
                open(s, player);
                die(s, player);
                s.everyone_leaves();
                s.server_tick(true, &[]);
                assert_eq!(dropped(s), [5]);
            },
        );
    }

    /// Killed by a projectile, a player gets the cursor's stack back only after its tick.
    #[test]
    fn what_comes_back_after_the_death_is_dropped_too() {
        in_game(
            "glue::close_menu_tests::what_comes_back_after_the_death_is_dropped_too",
            |s, player| {
                let held = s.stack("minecraft:coal", 62);
                player.set_inventory_slot(s, 3, Some(held)).unwrap();
                open(s, player);
                s.returned_late = Some(Vec::new());
                die(s, player);
                let late = s.returned_late.take().unwrap();
                assert_eq!((late[0].count(), bag(s)), (5, 62));
                let joined = s.stack("minecraft:coal", 64);
                player.set_inventory_slot(s, 3, Some(joined)).unwrap();
                let rest = s.stack("minecraft:coal", 3);
                player.set_inventory_slot(s, 4, Some(rest)).unwrap();
                s.server_tick(true, &[]);
                assert_eq!((dropped(s), bag(s)), (vec![5], 62));
            },
        );
    }

    #[test]
    fn only_a_dead_player_and_only_our_menus_drop() {
        in_game(
            "glue::close_menu_tests::only_a_dead_player_and_only_our_menus_drop",
            |s, player| {
                open(s, player);
                s.menu_kind = "minecraft:generic_9x3";
                die(s, player);
                assert!(s.menu.is_some());
                s.menu_kind = "create:filter";
                open(s, player);
                super::close_dead_players_menu(s, player);
                assert!(s.menu.is_some());
                super::close_menu(s, 1);
                s.server_tick(true, &[]);
                assert_eq!((dropped(s), bag(s)), (vec![], 5));
            },
        );
    }

    /// With `keep_inventory` the carried stack joins those like it: they keep their counts, and
    /// what the menu saved in one as it closed.
    #[test]
    fn a_stack_the_carried_one_joined_stays() {
        in_game(
            "glue::close_menu_tests::a_stack_the_carried_one_joined_stays",
            |s, player| {
                let coal = |s: &TestServer, n| Some(s.stack("minecraft:coal", n));
                let (a, b) = (coal(s, 62), coal(s, 61));
                player.set_inventory_slot(s, 3, a).unwrap();
                player.set_inventory_slot(s, 4, b).unwrap();
                open(s, player);
                die(s, player);
                s.server_tick(true, &[]);
                let mut counts: Vec<u32> = s.carried(1).iter().map(|c| c.1).collect();
                counts.sort_unstable();
                assert_eq!((dropped(s), counts), (vec![5], vec![61, 62]));

                player.set_inventory_slot(s, 3, None).unwrap();
                player.set_inventory_slot(s, 4, None).unwrap();
                let filter = s.stack("create:filter", 1);
                player
                    .set_inventory_slot(s, 0, Some(filter.clone()))
                    .unwrap();
                s.dead.clear();
                s.menu = Some((player, Some(filter.clone())));
                s.menu_saves = Some(|held| {
                    let saved = crate::platform::Tag::Byte(1);
                    crate::glue::items::filters::testing::save(held, saved);
                });
                die(s, player);
                s.server_tick(true, &[]);
                let fell = s.dropped_stacks.pop().unwrap();
                assert!(fell.count() == 1 && fell.is_stackable_with(&filter));
                let kept = player.inventory_slots(&*s).unwrap();
                assert_eq!(kept.len(), 1);
                assert_eq!(kept[0].1.count(), 1);
                assert!(!kept[0].1.is_stackable_with(&filter));
            },
        );
    }
}

#[cfg(test)]
mod item_name_tests {
    use super::*;
    use crate::platform::text::TextStyle;

    #[test]
    fn item_name_message_keeps_the_style_and_count() {
        let mut style = TextStyle::default();
        style.color = Some("#9E57CE".into());
        style.italic = Some(true);
        let name = Text::literal("Cogwheel").with_style(style);
        let message = item_name_message("create.send", Some("Send %1$s"), name.clone(), Some(4));
        assert_eq!(
            message.content,
            TextContent::Translatable {
                key: "create.send".into(),
                fallback: Some("Send %1$s".into()),
                arguments: vec![name.append(Text::literal(" x4"))],
            }
        );
    }

    #[test]
    fn item_name_message_never_treats_an_items_percent_signs_as_placeholders() {
        let name = Text::literal("Cog %s %1$s");
        let message = item_name_message("create.send", Some("Send %s"), name.clone(), None);
        assert_eq!(
            message.content,
            TextContent::Translatable {
                key: "create.send".into(),
                fallback: Some("Send %s".into()),
                arguments: vec![name],
            }
        );
    }
}

#[cfg(test)]
mod float_tests {
    use super::*;

    #[test]
    fn saved_floats_that_are_not_finite_read_as_zero() {
        for v in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(finite_f32(v), 0.0);
            assert_eq!(unit_f32(v), 0.0);
        }
        for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(finite_f64(v), 0.0);
        }
        assert_eq!(finite_f32(-90.5), -90.5);
        assert_eq!(finite_f64(12.25), 12.25);
    }

    #[test]
    fn a_double_kept_as_two_ints_round_trips() {
        for v in [0.0, 12.25, -3.5e10, f64::MIN_POSITIVE, f64::MAX, -64.0] {
            let (hi, lo) = f64_to_halves(v);
            assert_eq!(f64_from_halves(hi, lo), v);
        }
        let (hi, lo) = f64_to_halves(-2.0);
        assert!(hi < 0);
        assert_eq!(f64_from_halves(hi, lo), -2.0);
        for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let (hi, lo) = f64_to_halves(v);
            assert_eq!(f64_from_halves(hi, lo), 0.0);
        }
    }

    #[test]
    fn a_float_kept_as_int_bits_reads_finite() {
        for v in [0.0f32, 1.5, -90.5, f32::MAX] {
            assert_eq!(f32_from_int_bits(v.to_bits() as i32), v);
        }
        assert_eq!(f32_from_int_bits((-1.0f32).to_bits() as i32), -1.0);
        for v in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(f32_from_int_bits(v.to_bits() as i32), 0.0);
        }
    }

    #[test]
    fn records_split_whole_records_and_refuse_a_ragged_tail() {
        assert_eq!(
            records::<3, _>(&[1, 2, 3, 4, 5, 6]),
            Some(&[[1, 2, 3], [4, 5, 6]][..])
        );
        assert_eq!(records::<4, i32>(&[]), Some(&[][..]));
        assert_eq!(records::<3, _>(&[1, 2, 3, 4]), None);
        assert_eq!(records::<2, _>(&[7]), None);
    }

    #[test]
    fn records_split_bytes_too() {
        assert_eq!(records::<2, u8>(&[1, 2, 3, 4]), Some(&[[1, 2], [3, 4]][..]));
        assert_eq!(records::<2, u8>(&[1, 2, 3]), None);
    }

    #[test]
    fn put_or_remove_inserts_a_tag_and_drops_the_key_for_none() {
        let mut data = Compound::from([("keep".into(), Tag::Int(1))]);
        put_or_remove(&mut data, "a", Some(Tag::Int(5)));
        assert_eq!(data.get(&"a".into()), Some(&Tag::Int(5)));
        put_or_remove(&mut data, "a", Some(Tag::Int(6)));
        assert_eq!(data.get(&"a".into()), Some(&Tag::Int(6)));
        put_or_remove(&mut data, "a", None);
        assert_eq!(data.get(&"a".into()), None);
        put_or_remove(&mut data, "never", None);
        assert_eq!(data.get(&"never".into()), None);
        assert_eq!(data.get(&"keep".into()), Some(&Tag::Int(1)));
    }

    #[test]
    fn paired_zips_records_with_their_entries_only_when_the_counts_agree() {
        let items = [Tag::Int(10), Tag::Int(20)];
        let rows: Vec<_> = paired::<2>(&[1, 2, 3, 4], &items).unwrap().collect();
        assert_eq!(
            rows,
            vec![(&[1, 2], &Tag::Int(10)), (&[3, 4], &Tag::Int(20))]
        );
        assert!(paired::<2>(&[1, 2, 3, 4, 5], &items).is_none());
        assert!(paired::<2>(&[1, 2, 3, 4], &items[..1]).is_none());
        assert!(paired::<2>(&[1, 2], &items).is_none());
        assert_eq!(paired::<3>(&[], &[]).unwrap().count(), 0);
        assert!(paired::<3>(&[], &items).is_none());
    }

    #[test]
    fn saved_fractions_stay_within_zero_to_one() {
        assert_eq!(unit_f32(-3.5), 0.0);
        assert_eq!(unit_f32(7.0), 1.0);
        assert_eq!(unit_f32(0.25), 0.25);
        assert_eq!(unit_f32(1.0), 1.0);
    }
}

#[cfg(test)]
mod air_tests {
    use super::is_air;

    #[test]
    fn air_is_the_three_air_blocks_only() {
        for name in ["minecraft:air", "minecraft:cave_air", "minecraft:void_air"] {
            assert!(is_air(name), "{name}");
        }
        for name in [
            "minecraft:structure_void",
            "minecraft:water",
            "air",
            "create:shaft",
        ] {
            assert!(!is_air(name), "{name}");
        }
    }
}
