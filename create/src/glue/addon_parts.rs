//! Kinetic parts of other mods' blocks (`create::api::kinetics::register_part`): their nodes in
//! Create's networks, kept as Create keeps its own kinetic block entities'.
//!
//! A block change places, changes or removes the part (`KineticBlock.onPlace`,
//! `KineticBlockEntity.switchToBlockState`, `onRemove`). The block entity's load sets it again
//! with what was saved (`KineticBlockEntity.read`); its column's unload drops it. Create writes
//! the speeds and the kinetic state into the block entity's data, as it does for its own, and
//! again at each save and `refresh`: a mod that rewrites its data and drops them loses nothing.

use super::addon_calls::Role;
use super::world::{
    level_index, level_index_for_key, level_of, try_with_world, try_with_world_mut, with_world,
};
use crate::api::kinetics::{ForwarderFn, KineticPart, PartFn, PartQuery, engine_part};
use crate::platform::{
    BlockEntityOnLoadEvent, BlockEntityPart, BlockEntityPartError, BlockEntitySaveAdditionalEvent,
    BlockEntityTypeKey, BlockEntityUpdateTagEvent, BlockPart, BlockState, BlockUpdateFlags,
    ClientHost, Compound, LevelHost, LevelRef, Registrar, ServerHost,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};

/// Each registered block (`mymod:motor`) and what its states are as parts.
static PARTS: RwLock<Vec<(String, PartFn)>> = RwLock::new(Vec::new());
static FORWARDERS: RwLock<Vec<(String, ForwarderFn)>> = RwLock::new(Vec::new());
static FORWARDING: AtomicBool = AtomicBool::new(false);

/// Registers `block` as a forwarder whose states pass the axes `axes` gives. The registrar only
/// proves the call comes from registration: a forwarder has no block entity to attach a part to.
pub fn register_forwarder(_r: &mut dyn Registrar, block: &str, axes: ForwarderFn) {
    let mut list = FORWARDERS
        .write()
        .unwrap_or_else(|error| error.into_inner());
    list.retain(|(name, _)| name != block);
    list.push((block.to_owned(), axes));
    Role::Forwarder.registered(block);
    FORWARDING.store(true, Ordering::Relaxed);
}

fn forwarder(block: &str) -> Option<ForwarderFn> {
    FORWARDERS
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .iter()
        .find(|(name, _)| name == block)
        .map(|(_, axes)| *axes)
}

pub fn is_forwarder(block: &str) -> bool {
    forwarder(block).is_some()
}

fn forwarding(state: BlockState, text: &str) -> [bool; 3] {
    let (name, properties) = super::states::split(text);
    forwarder(name)
        .and_then(|axes| {
            let data = Compound::default();
            let query = PartQuery::new(state, &properties, &data);
            Role::Forwarder.call(name, "axes", || axes(&query))
        })
        .unwrap_or_default()
}

pub fn discover_forwarders(lv: &super::server::ServerLevel<'_>) {
    if !FORWARDING.load(Ordering::Relaxed) {
        return;
    }
    let probes = with_world(|world| {
        let kinetics = &mut world.dims[lv.dim].kinetics;
        kinetics.enable_forwarding();
        kinetics.forwarding_probes()
    })
    .unwrap_or_default();
    for pos in probes {
        let Some(state) = lv.level.block_state(&*lv.host, pos) else {
            continue;
        };
        let Some(text) = lv.host.block_state_string(state) else {
            continue;
        };
        let axes = forwarding(state, &text);
        with_world(|world| world.dims[lv.dim].kinetics.set_forwarding(pos, axes));
    }
}

/// Whether any block is registered: the block changes of a game without one cost nothing.
static ANY: AtomicBool = AtomicBool::new(false);
/// The block entity types Create's part is attached to.
static ATTACHED: Mutex<Vec<BlockEntityTypeKey>> = Mutex::new(Vec::new());

/// Whether `kind` is new to `seen`, which then holds it.
fn first<K: PartialEq>(seen: &mut Vec<K>, kind: K) -> bool {
    if seen.contains(&kind) {
        return false;
    }
    seen.push(kind);
    true
}

/// Registers `block`, whose block entity type is `kind`, with what its states are as parts.
pub fn register(
    r: &mut dyn Registrar,
    block: &str,
    kind: &BlockEntityTypeKey,
    part: PartFn,
) -> Result<(), BlockEntityPartError> {
    // Blocks sharing one block entity type share Create's part on it. The registrar refuses
    // the game's start when a part is attached to a type twice, even after answering
    // `Duplicate`, so a second block of the type doesn't attach it again.
    let mut attached = ATTACHED.lock().unwrap_or_else(|e| e.into_inner());
    if first(&mut attached, *kind) {
        if let Err(e) = r.block_entity_part(kind, AddonKinetics) {
            attached.retain(|k| k != kind);
            return Err(e);
        }
        // Its overstress smoke and flash, as on Create's own kinetic block entities.
        super::sources::stress::attach_effects(r, kind);
    }
    let mut parts = PARTS.write().unwrap_or_else(|e| e.into_inner());
    parts.retain(|(b, _)| b != block);
    parts.push((block.to_owned(), part));
    Role::KineticPart.registered(block);
    ANY.store(true, Ordering::Relaxed);
    Ok(())
}

/// Whether block id `block` is registered with its part.
pub(crate) fn is_registered_id(block: &str) -> bool {
    part_fn(block).is_some() || is_forwarder(block)
}

/// Whether Create's part is attached to block entity type `kind`.
pub(crate) fn has_type(kind: &BlockEntityTypeKey) -> bool {
    ATTACHED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(kind)
}

fn part_fn(block: &str) -> Option<PartFn> {
    let parts = PARTS.read().unwrap_or_else(|e| e.into_inner());
    parts.iter().find(|(b, _)| b == block).map(|(_, f)| *f)
}

/// What `f` makes of `state`, written as `text`, with its block entity's `data`: no part once `f`
/// panicked.
fn ask(f: PartFn, state: BlockState, text: &str, data: &Compound) -> Option<KineticPart> {
    let (block, properties) = super::states::split(text);
    let query = PartQuery::new(state, &properties, data);
    let part = Role::KineticPart.call(block, "part", || f(&query))?;
    if let Some(part) = &part {
        warn_ignored_links(block, part);
    }
    part
}

/// Warns once for each propagation location of `block`'s parts that the engine ignores
/// (`KineticPart::with_propagation`): the same declaration asked again warns no more. The
/// number of warnings given.
fn warn_ignored_links(block: &str, part: &KineticPart) -> usize {
    use create_engine::kinetics::{Ignored, Propagation};
    if part.past_eighth.is_none() && part.propagation[0].is_none() {
        return 0;
    }
    let declared = part
        .propagation
        .into_iter()
        .flatten()
        .chain(part.past_eighth);
    let (_, ignored) = Propagation::sort(declared);
    if ignored.is_empty() {
        return 0;
    }
    /// A warned link: the block, then the link's channel, offset and ratio bits.
    type WarnedLink = (String, &'static str, [i32; 3], u32);
    static WARNED: Mutex<Vec<WarnedLink>> = Mutex::new(Vec::new());
    let mut warned = WARNED.lock().unwrap_or_else(|e| e.into_inner());
    let mut count = 0;
    for (link, why) in ignored {
        let key = (
            block.to_owned(),
            link.channel,
            link.offset,
            link.ratio.to_bits(),
        );
        if warned.contains(&key) {
            continue;
        }
        warned.push(key);
        count += 1;
        let why = match why {
            Ignored::PastEighth => "only a part's first eight count",
            Ignored::Invalid => {
                "its channel is empty, its offset is zero or reaches past 64, or its ratio's \
                 magnitude is outside 0.000001..=1000000"
            }
            Ignored::SameOffset => "an earlier one at the same offset counts",
        };
        log::warn!(
            "create: {block} declares a propagation location ({:?}, {:?}, {}) that is ignored: \
             {why}. Both parts name the same channel, opposite offsets and ratios whose product \
             is within f32::EPSILON of 1: write the reciprocal as 1.0 / r (3.0 with a typed \
             0.333333 never connects)",
            link.channel,
            link.offset,
            link.ratio,
        );
    }
    count
}

/// The part of `state` at `pos`, if its block is registered, on either side.
pub(crate) fn level_part(
    level: &dyn LevelHost,
    pos: [i32; 3],
    state: BlockState,
) -> Option<create_engine::kinetics::Part> {
    if !ANY.load(Ordering::Relaxed) {
        return None;
    }
    let f = level.state_block(state).and_then(part_fn)?;
    let text = level.state_string(state)?;
    let data = level
        .block_entity(pos)
        .and_then(|e| level.block_entity_data(e))
        .unwrap_or_default();
    ask(f, state, &text, &data).map(engine_part)
}

/// [`level_part`] in a server level of the glue's own.
pub(super) fn server_part(
    lv: &super::server::ServerLevel<'_>,
    pos: [i32; 3],
    state: BlockState,
) -> Option<create_engine::kinetics::Part> {
    if !ANY.load(Ordering::Relaxed) {
        return None;
    }
    let text = lv.host.block_state_string(state)?;
    let f = part_fn(super::states::split(&text).0)?;
    let data = lv
        .host
        .block_entity(lv.level, pos)
        .and_then(|e| e.data(&*lv.host))
        .unwrap_or_default();
    ask(f, state, &text, &data).map(engine_part)
}

/// Before Create's own subsystems hear a block change at `pos`: the part of a registered block
/// that went, so the block replacing it starts clean. A change between two states of one
/// block is [`placed`]'s.
pub fn removed(
    level: &dyn LevelHost,
    dim: usize,
    pos: [i32; 3],
    old: BlockState,
    new: BlockState,
    flags: BlockUpdateFlags,
) {
    if !ANY.load(Ordering::Relaxed) || old == new {
        return;
    }
    let Some(was) = level.state_block(old) else {
        return;
    };
    if level.state_block(new) == Some(was) || part_fn(was).is_none() {
        return;
    }
    with_world(|w| set_part(w, dim, pos, None, flags));
}

/// A registered block's part after a block change written with `flags`: Create's chain drives
/// beside it are told unless the write skipped neighbour shape updates (`UPDATE_KNOWN_SHAPE`,
/// as a contraption takes its blocks from the level).
fn set_part(
    w: &mut create_engine::world::CreateWorld,
    dim: usize,
    pos: [i32; 3],
    part: Option<KineticPart>,
    flags: BlockUpdateFlags,
) {
    // `ValveHandleBlockEntity.activate` sets its sequence before it turns: what it drives copies
    // it as it starts to.
    let sequence = part.and_then(|p| p.sequence);
    let own_sequence = |w: &mut create_engine::world::CreateWorld| {
        if let Some(sequence) = sequence {
            let sequence = sequence.map(crate::api::kinetics::engine_sequence);
            w.dims[dim].kinetics.set_sequence_context(pos, sequence);
        }
    };
    own_sequence(w);
    if flags.contains(BlockUpdateFlags::KNOWN_SHAPE) {
        w.set_addon_part_quietly(dim, pos, part.map(engine_part));
    } else {
        w.set_addon_part(dim, pos, part.map(engine_part));
    }
    // A part placed just now.
    own_sequence(w);
    if let Some(part) = part {
        w.dims[dim]
            .kinetics
            .set_propagation(pos, part.propagation.into_iter().flatten());
    }
}

/// After Create's own subsystems heard a block change at `pos`: the part of the registered
/// block there now, placed or changed.
pub fn placed(
    level: &dyn LevelHost,
    dim: usize,
    pos: [i32; 3],
    old: BlockState,
    new: BlockState,
    flags: BlockUpdateFlags,
) {
    if FORWARDING.load(Ordering::Relaxed)
        && old != new
        && (level.state_block(old).is_some_and(is_forwarder)
            || level.state_block(new).is_some_and(is_forwarder))
    {
        let axes = level
            .state_string(new)
            .map(|text| forwarding(new, &text))
            .unwrap_or_default();
        with_world(|world| world.dims[dim].kinetics.set_forwarding(pos, axes));
    }
    if !ANY.load(Ordering::Relaxed) {
        return;
    }
    let Some(f) = level.state_block(new).and_then(part_fn) else {
        return;
    };
    let Some(text) = level.state_string(new) else {
        return;
    };
    let data = level
        .block_entity(pos)
        .and_then(|e| level.block_entity_data(e))
        .unwrap_or_default();
    let part = ask(f, new, &text, &data);
    with_world(|w| {
        set_part(w, dim, pos, part, flags);
        if old.block() != new.block() {
            w.mark_moved(dim, pos);
        }
    });
}

/// `create::api::kinetics::refresh`: asks the registered block at `pos` for its part again.
pub fn refresh(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    if let Some(done) = super::own_speed::refresh(host, level, pos) {
        return done;
    }
    if !ANY.load(Ordering::Relaxed) {
        return false;
    }
    let Some(dim) = level_of(level).or_else(|| level_index_for_key(level.dimension())) else {
        return false;
    };
    let Some(state) = level.block_state(host, pos) else {
        return false;
    };
    let Some(text) = host.block_state_string(state) else {
        return false;
    };
    let Some(f) = part_fn(super::states::split(&text).0) else {
        return false;
    };
    let data = host
        .block_entity(level, pos)
        .and_then(|e| e.data(host))
        .unwrap_or_default();
    let part = ask(f, state, &text, &data);
    try_with_world_mut(|w| {
        set_part(w, dim, pos, part, BlockUpdateFlags::CLIENTS);
        if part.is_some() {
            super::kinetics::republish(w, dim, pos);
        }
    })
    .is_some()
}

/// A block entity's data came back (a contraption put the block back): the part of another
/// mod's block at `pos`, if there is one, is asked again with it. Two lookups in Create's world
/// for any other block entity.
pub fn data_replaced(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    if super::own_speed::refresh(host, level, pos).is_some() {
        return;
    }
    if !ANY.load(Ordering::Relaxed) {
        return;
    }
    let Some(dim) = level_of(level) else {
        return;
    };
    let addon = try_with_world(|w| {
        w.state_at(dim, pos).is_none()
            && w.dims
                .get(dim)
                .is_some_and(|d| d.kinetics.generated(pos).is_some())
    });
    if addon == Some(true) {
        refresh(host, level, pos);
    }
}

/// Whether the block at `pos` (`state`) is a block another mod registered a part for. Every
/// registered part has a block entity, so plain blocks return without formatting `state`.
pub(crate) fn is_part(host: &dyn ClientHost, pos: [i32; 3], state: BlockState) -> bool {
    if !ANY.load(Ordering::Relaxed) {
        return false;
    }
    let Some(level) = host.level(host.dimension()) else {
        return false;
    };
    if host.block_entity(level, pos).is_none() {
        return false;
    }
    is_registered(host, state)
}

/// Whether `state` is of a block another mod registered a part for.
pub(crate) fn is_registered(host: &dyn crate::platform::Host, state: BlockState) -> bool {
    ANY.load(Ordering::Relaxed)
        && host
            .block_state_string(state)
            .is_some_and(|text| part_fn(super::states::split(&text).0).is_some())
}

/// The part of the registered block at `pos` of `level` as a client sees it: asked of its state
/// and of what its block entity was last sent.
pub(crate) fn client_part(
    host: &dyn ClientHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<create_engine::kinetics::Part> {
    described(host, level, pos).map(engine_part)
}

/// The part the registered block at `pos` of `level` says it is, on either side.
pub(crate) fn described(
    host: &dyn crate::platform::Host,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<KineticPart> {
    if !ANY.load(Ordering::Relaxed) {
        return None;
    }
    let state = level.block_state(host, pos)?;
    let data = host
        .block_entity(level, pos)
        .and_then(|e| e.data(host))
        .unwrap_or_default();
    part_of(host, state, &data)
}

/// The speed the kinetic block at `pos` needs to work (`IRotate.getMinimumRequiredSpeedLevel`),
/// None for one that needs none: Create's `block`, or without one a registered part.
pub(crate) fn minimum_speed(
    host: &dyn crate::platform::Host,
    level: LevelRef,
    pos: [i32; 3],
    block: Option<create_engine::Block>,
    rules: &create_engine::config::Server,
) -> Option<f32> {
    minimum_speed_of(block, rules, || described(host, level, pos))
}

/// [`minimum_speed`] of Create's `block`, or without one of `part()`.
pub(crate) fn minimum_speed_of(
    block: Option<create_engine::Block>,
    rules: &create_engine::config::Server,
    part: impl FnOnce() -> Option<KineticPart>,
) -> Option<f32> {
    if let Some(block) = block {
        return create_engine::gauge::minimum_speed(block, rules);
    }
    let needs = crate::api::kinetics::engine_speed_level(part()?.minimum_speed);
    (needs != create_engine::gauge::SpeedLevel::None).then(|| needs.speed_value(rules))
}

/// The part of `state`, if its block is registered, with the block entity `data` a client has.
pub(crate) fn client_part_of(
    host: &dyn ClientHost,
    state: BlockState,
    data: &Compound,
) -> Option<create_engine::kinetics::Part> {
    part_of(host, state, data).map(engine_part)
}

/// The part of `state`, if its block is registered, with its block entity's `data`.
pub(crate) fn part_of(
    host: &dyn crate::platform::Host,
    state: BlockState,
    data: &Compound,
) -> Option<KineticPart> {
    if !ANY.load(Ordering::Relaxed) {
        return None;
    }
    let text = host.block_state_string(state)?;
    let f = part_fn(super::states::split(&text).0)?;
    ask(f, state, &text, data)
}

/// Block entity `entity` came into its level: a registered block's part turns as it was saved.
pub(crate) fn entity_came(
    host: &mut dyn crate::platform::ServerHost,
    entity: crate::platform::BlockEntityRef,
) {
    let (Some(level), Some(pos)) = (entity.level(&*host), entity.position(&*host)) else {
        return;
    };
    let Some(dimension) = level.dimension().id(&*host).map(str::to_owned) else {
        return;
    };
    let Some(dim) = level_index(&dimension) else {
        return;
    };
    let Some(state) = level.block_state(&*host, pos) else {
        return;
    };
    let Some(text) = host.block_state_string(state) else {
        return;
    };
    let Some(f) = part_fn(super::states::split(&text).0) else {
        return;
    };
    let chunk = [pos[0] >> 4, pos[2] >> 4];
    if super::contraptions::log::awaited(dim, chunk) {
        return;
    }
    super::ensure_column(host, &dimension, chunk);
    let data = entity.data(&*host).unwrap_or_default();
    let part = ask(f, state, &text, &data);
    with_world(|w| {
        // Java's load shapes nothing: Create's drives beside it keep their saved chain.
        w.set_addon_part_quietly(dim, pos, part.map(engine_part));
        if let Some(part) = part {
            super::kinetics::restore_addon_state(w, dim, pos, &data);
            w.dims[dim]
                .kinetics
                .set_propagation(pos, part.propagation.into_iter().flatten());
            // Like Create's sources (`GeneratingKineticBlockEntity`), a generating part
            // tells its clients the speed it generates after the solve, for the goggles. The
            // engine says when it changes after that.
            if part.generated != 0.0 || part.capacity != 0.0 {
                w.dims[dim].generator_changes.push(pos);
            }
        }
    });
}

/// The keys a part's update tag tells: Create's speeds, its scroll values' where its block entity
/// type has any (`ScrollValueBehaviour.write`: the part's figures may go by it on a client too),
/// and an addon hinge's where it is one. The game sends the first update tag of a type's parts, so whichever
/// of the two parts was attached first tells both
/// ([`crate::glue::contraptions::hinge::update_keys`] does the same).
pub(crate) fn update_keys(kind: Option<BlockEntityTypeKey>) -> impl Iterator<Item = &'static str> {
    let hinge = kind.is_some_and(|k| super::contraptions::hinge::has_type(&k));
    let settings = kind.map(|k| super::interaction::addon_settings::type_keys(&k));
    super::kinetics::SPEED_KEYS
        .into_iter()
        .chain(settings.into_iter().flatten())
        .chain(
            hinge
                .then_some(super::contraptions::hinge::SYNCED_KEYS)
                .into_iter()
                .flatten(),
        )
}

/// Create's part on a registered block's block entity type.
struct AddonKinetics;

#[crate::platform::sunrise_part]
impl BlockPart for AddonKinetics {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for AddonKinetics {
    /// `KineticBlockEntity.read`, then its first tick: the part, turning as it was saved.
    fn block_entity_on_load(&self, event: &mut BlockEntityOnLoadEvent<'_>) {
        let Some((entity, host)) = super::loaded_entity(&mut event.subject) else {
            return;
        };
        super::told::loaded(&*host, entity);
        entity_came(host, entity);
    }

    /// `KineticBlockEntity.getUpdateTag`: the speeds its clients read and draw with, and an addon
    /// hinge's keys on a type that is one too.
    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        super::told::update_tag(
            event.pos,
            event.entity.nbt(),
            update_keys(event.entity.kind()),
        )
    }

    /// `KineticBlockEntity.write`: Create's keys as they are now, whatever the block entity's
    /// own data kept of them.
    fn block_entity_save_additional(
        &self,
        _level: &dyn LevelHost,
        event: &mut BlockEntitySaveAdditionalEvent<'_>,
    ) {
        if let Some(dim) = level_of(event.level) {
            super::kinetics::write_addon_fields(dim, event.pos, event.tag);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::kinetics::{Axis, register_forwarder};
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    #[test]
    fn a_forwarder_is_discovered_without_an_entity_and_tracks_its_state() {
        isolated_assembly(
            "glue::addon_parts::tests::a_forwarder_is_discovered_without_an_entity_and_tracks_its_state",
            || {
                const OPEN: &str = "test:cross[open=true]";
                const CLOSED: &str = "test:cross[open=false]";
                let (mut server, world) =
                    TestServer::with_extra_states(&[], &[(OPEN, 0), (CLOSED, 1)], |registrar| {
                        registrar.block_key("test:cross");
                        register_forwarder(registrar, "test:cross", |query| {
                            assert!(query.data.is_empty());
                            [query.property("open") == Some("true"), false, true]
                        })
                        .unwrap();
                    });
                let middle = [1, 64, 0];
                let load = [2, 64, 0];
                server.place(middle, OPEN);
                with_test_world(world, || {
                    with_world(|world| {
                        let graph = &mut world.dims[0].kinetics;
                        graph.set(
                            [0, 64, 0],
                            engine_part(KineticPart::shaft(Axis::X).generating(16.0, 8.0)),
                        );
                        graph.set(load, engine_part(KineticPart::shaft(Axis::X)));
                    });
                    discover_forwarders(&server.level());
                    let speed = || {
                        with_world(|world| {
                            let graph = &mut world.dims[0].kinetics;
                            graph.solve(&mut Vec::new());
                            assert!(!graph.has_part(middle));
                            graph.speed(load)
                        })
                        .flatten()
                    };
                    assert_eq!(speed(), Some(16.0));
                    server.place(middle, CLOSED);
                    placed(
                        &server.level_view(),
                        0,
                        middle,
                        server.state(OPEN),
                        server.state(CLOSED),
                        BlockUpdateFlags::CLIENTS,
                    );
                    assert_eq!(speed(), Some(0.0));
                });
            },
        );
    }

    #[test]
    fn refreshing_a_parts_links_updates_the_network_without_replacing_the_part() {
        let mut world =
            create_engine::world::CreateWorld::new(create_engine::world::StateTable::new(
                10,
                std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
            ));
        let driver = KineticPart::shaft(Axis::Z).generating(16.0, 8.0);
        let load = KineticPart::shaft(Axis::Z).with_propagation("test:gears", [-3, 0, 0], -0.2);
        let flags = BlockUpdateFlags::KNOWN_SHAPE;
        set_part(&mut world, 0, [3, 64, 0], Some(load), flags);
        for (part, expected) in [
            (
                driver.with_propagation("test:gears", [3, 0, 0], -5.0),
                -80.0,
            ),
            (driver, 0.0),
        ] {
            set_part(&mut world, 0, [0, 64, 0], Some(part), flags);
            let graph = &mut world.dims[0].kinetics;
            graph.solve(&mut Vec::new());
            assert_eq!(graph.speed([3, 64, 0]), Some(expected));
        }
    }

    /// An addon's valve handle: a bearing's limit (`sequencedAngleLimit`) follows its turn, one at
    /// rest passes no sequence on, and a plain part passes its source's.
    #[test]
    fn a_part_turns_what_it_drives_so_far() {
        use crate::api::kinetics::Sequence;
        let mut world =
            create_engine::world::CreateWorld::new(create_engine::world::StateTable::new(
                10,
                std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
            ));
        let flags = BlockUpdateFlags::KNOWN_SHAPE;
        let (handle, shaft, end) = ([0, 64, 0], [0, 64, 1], [0, 64, 2]);
        let rest = KineticPart::shaft(Axis::Z).with_sequence(None);
        let turning = |s| rest.generating(32.0, 8.0).with_sequence(Some(s));
        set_part(&mut world, 0, handle, Some(rest), flags);
        for pos in [shaft, end] {
            set_part(&mut world, 0, pos, Some(KineticPart::shaft(Axis::Z)), flags);
        }
        let mut limits = |part: KineticPart, distance| {
            set_part(&mut world, 0, handle, Some(part), flags);
            let graph = &mut world.dims[0].kinetics;
            graph.solve(&mut Vec::new());
            (graph.speed(end), graph.sequence_limit(end, distance))
        };
        assert_eq!(limits(rest, false), (Some(0.0), None));
        let angle = Sequence::angle(45.0, 32.0);
        assert_eq!(limits(turning(angle), false), (Some(32.0), Some(45.0)));
        assert_eq!(limits(turning(angle), true).1, None, "not a distance");
        assert_eq!(limits(rest, false), (Some(0.0), None));
        let blocks = Sequence::distance(3.0, 32.0);
        assert_eq!(limits(turning(blocks), true), (Some(32.0), Some(3.0)));
        assert_eq!(limits(rest, true), (Some(0.0), None));
        // A turn at no speed, or by no number, is none.
        for odd in [Sequence::angle(45.0, 0.0), Sequence::angle(f32::NAN, 32.0)] {
            assert_eq!(limits(turning(odd), false).1, Some(0.0));
            limits(rest, false);
        }
        // One that no longer gives a sequence, as it turns or at rest, turns without a limit.
        let plain = KineticPart::shaft(Axis::Z);
        limits(turning(angle), false);
        assert_eq!(limits(plain, false), (Some(0.0), None));
        assert_eq!(limits(plain.generating(32.0, 8.0), false).1, None);
        limits(turning(angle), false);
        assert_eq!(limits(plain.generating(16.0, 8.0), false).1, None);
        limits(rest, false);
        // Driven from the other side it keeps its own, which is none.
        let source = KineticPart::shaft(Axis::Z)
            .generating(16.0, 8.0)
            .with_sequence(Some(Sequence::angle(90.0, 16.0)));
        set_part(&mut world, 0, [0, 64, 3], Some(source), flags);
        let graph = &mut world.dims[0].kinetics;
        graph.solve(&mut Vec::new());
        assert_eq!(graph.speed(handle), Some(16.0));
        assert_eq!(graph.sequence_limit(end, false), Some(90.0));
        assert_eq!(graph.sequence_limit(handle, false), None);
    }

    #[test]
    fn an_ignored_propagation_location_warns_once() {
        let mut part = KineticPart::shaft(Axis::Z)
            .with_propagation("test:warn", [0; 3], 1.0)
            .with_propagation("test:warn", [1, 0, 0], 1.0)
            .with_propagation("test:warn", [1, 0, 0], 2.0);
        for x in 2..=6 {
            part = part.with_propagation("test:warn", [x, 0, 0], 1.0);
        }
        let part = part.with_propagation("test:warn", [9, 0, 0], 1.0);
        assert_eq!(part.past_eighth.map(|link| link.offset), Some([9, 0, 0]));
        assert_eq!(warn_ignored_links("test:warned", &part), 3);
        assert_eq!(warn_ignored_links("test:warned", &part), 0, "asked again");
        let fine = KineticPart::shaft(Axis::Z).with_propagation("test:warn", [3, 0, 0], 1.0 / 3.0);
        assert_eq!(warn_ignored_links("test:warned", &fine), 0);
        assert_eq!(warn_ignored_links("test:warned_too", &part), 3);
    }

    #[test]
    fn a_block_entity_type_takes_creates_part_once() {
        let mut seen = Vec::new();
        assert!(first(&mut seen, 1));
        assert!(first(&mut seen, 2));
        assert!(!first(&mut seen, 1), "a second block of type 1");
        assert_eq!(seen, [1, 2]);
    }

    #[test]
    fn register_forwarder_validates_conflicts_ids_and_replaces_callback() {
        isolated_assembly(
            "glue::addon_parts::tests::register_forwarder_validates_conflicts_ids_and_replaces_callback",
            || {
                use crate::api::blocks::{ActsAsError, acts_as};
                use crate::api::kinetics::{RegisterPartError, register_part};

                const CROSS: &str = "test:cross[open=true]";
                let (mut server, world) = TestServer::with_extra_states(&[], &[(CROSS, 0)], |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    r.block_key("test:cross");
                    let motors = r
                        .block_entity_type("test:motors")
                        .blocks(&["test:motor"])
                        .build();
                    let crosses = r
                        .block_entity_type("test:crosses")
                        .blocks(&["test:cross_be"])
                        .build();
                    let copper = r
                        .block_entity_type("test:copper")
                        .blocks(&["test:copper_shaft"])
                        .build();

                    assert_eq!(register_part(r, "test:motor", &motors, |_| None), Ok(()));
                    assert_eq!(
                        register_forwarder(r, "test:motor", |_| [true; 3]),
                        Err(RegisterPartError::ConflictingRole {
                            block: "test:motor".into()
                        })
                    );

                    assert_eq!(
                        register_forwarder(r, "test:cross_be", |_| [true; 3]),
                        Ok(())
                    );
                    assert_eq!(
                        register_part(r, "test:cross_be", &crosses, |_| None),
                        Err(RegisterPartError::ConflictingRole {
                            block: "test:cross_be".into()
                        })
                    );

                    assert_eq!(
                        acts_as(r, "test:copper_shaft", &copper, "create:shaft"),
                        Ok(())
                    );
                    assert_eq!(
                        register_forwarder(r, "test:copper_shaft", |_| [true; 3]),
                        Err(RegisterPartError::ActsAsCreate {
                            block: "test:copper_shaft".into()
                        })
                    );
                    assert_eq!(
                        acts_as(r, "test:cross_be", &crosses, "create:shaft"),
                        Err(ActsAsError::AlreadyRegistered {
                            block: "test:cross_be".into()
                        })
                    );

                    for bad in ["cross", ":cross", "test:", "Test:cross", "test:Cross", ""] {
                        assert_eq!(
                            register_forwarder(r, bad, |_| [false; 3]),
                            Err(RegisterPartError::InvalidId { block: bad.into() }),
                            "{bad}"
                        );
                    }
                    for reserved in ["create:shaft", "minecraft:stone"] {
                        assert_eq!(
                            register_forwarder(r, reserved, |_| [false; 3]),
                            Err(RegisterPartError::ReservedNamespace {
                                block: reserved.into()
                            }),
                            "{reserved}"
                        );
                    }

                    // Re-registration replaces the callback; last registration wins.
                    assert_eq!(register_forwarder(r, "test:cross", |_| [false; 3]), Ok(()));
                    assert_eq!(
                        register_forwarder(r, "test:cross", |_| [true, false, false]),
                        Ok(())
                    );
                    assert!(is_forwarder("test:cross"));
                });

                let middle = [1, 64, 0];
                let load = [2, 64, 0];
                server.place(middle, CROSS);
                with_test_world(world, || {
                    with_world(|world| {
                        let graph = &mut world.dims[0].kinetics;
                        graph.set(
                            [0, 64, 0],
                            engine_part(KineticPart::shaft(Axis::X).generating(16.0, 8.0)),
                        );
                        graph.set(load, engine_part(KineticPart::shaft(Axis::X)));
                    });
                    discover_forwarders(&server.level());
                    let speed = with_world(|world| {
                        let graph = &mut world.dims[0].kinetics;
                        graph.solve(&mut Vec::new());
                        graph.speed(load)
                    })
                    .flatten();
                    assert_eq!(speed, Some(16.0));
                });
            },
        );
    }

    #[test]
    fn reload_with_forwarder_has_no_speed_drop_or_flicker_in_either_tick_order() {
        isolated_assembly(
            "glue::addon_parts::tests::reload_with_forwarder_has_no_speed_drop_or_flicker_in_either_tick_order",
            || {
                use crate::glue::subsystem::Subsystem;
                const OPEN: &str = "test:cross[open=true]";
                let (mut server, world) = TestServer::with_extra_states(&[], &[(OPEN, 0)], |r| {
                    r.block_key("test:cross");
                    register_forwarder(r, "test:cross", |query| {
                        [query.property("open") == Some("true"), false, false]
                    })
                    .unwrap();
                });
                let motor = [0, 64, 0];
                let middle = [1, 64, 0];
                let load = [2, 64, 0];
                let motor_part = KineticPart::shaft(Axis::X).generating(16.0, 8.0);
                let load_part = KineticPart::shaft(Axis::X).with_impact(2.0);
                server.place(middle, OPEN);

                // 1. Settle and snapshot saved kinetic state.
                let (saved_motor, saved_load) = {
                    let mut orig = create_engine::world::CreateWorld::new(
                        create_engine::world::StateTable::new(
                            10,
                            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
                        ),
                    );
                    orig.set_addon_part_quietly(0, motor, Some(engine_part(motor_part)));
                    orig.set_addon_part_quietly(0, load, Some(engine_part(load_part)));
                    orig.dims[0]
                        .kinetics
                        .set_forwarding(middle, [true, false, false]);
                    let mut events = Vec::new();
                    for _ in 0..3 {
                        orig.tick(0, &mut events);
                    }
                    assert_eq!(orig.dims[0].kinetics.speed(load), Some(16.0));
                    (
                        orig.dims[0].kinetics.saved_state(motor).unwrap(),
                        orig.dims[0].kinetics.saved_state(load).unwrap(),
                    )
                };

                // 2. Simulate block_entity_ticks running before Solve::level_tick (discover_forwarders in tick_solve).
                with_test_world(world, || {
                    with_world(|w| {
                        w.set_addon_part_quietly(0, motor, Some(engine_part(motor_part)));
                        w.restore_kinetic_state(0, motor, saved_motor);
                        w.dims[0]
                            .kinetics
                            .restore_addon_part(motor, Some(engine_part(motor_part)));

                        w.set_addon_part_quietly(0, load, Some(engine_part(load_part)));
                        w.restore_kinetic_state(0, load, saved_load);
                        w.dims[0]
                            .kinetics
                            .restore_addon_part(load, Some(engine_part(load_part)));

                        let mut turns = w.block_entity_ticks(0, 0);
                        while turns.next(w).is_some() {}
                        assert_eq!(w.dims[0].kinetics.speed(load), Some(16.0));
                        assert_eq!(w.dims[0].kinetics.flicker_score(load), 0);
                    });
                    crate::glue::kinetics::Solve.level_tick(&mut server.level());
                    with_world(|w| {
                        assert_eq!(w.dims[0].kinetics.speed(load), Some(16.0));
                        assert_eq!(w.dims[0].kinetics.flicker_score(load), 0);
                        assert_eq!(
                            w.dims[0].kinetics.network_totals(motor),
                            Some((32.0, 128.0))
                        );
                    });
                });

                // 3. Normal subsystem tick order: Kinetics::level_tick discovers forwarders BEFORE block_entity_ticks.
                let world2 =
                    create_engine::world::CreateWorld::new(create_engine::world::StateTable::new(
                        10,
                        std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
                    ));
                with_test_world(world2, || {
                    with_world(|w| {
                        w.set_addon_part_quietly(0, motor, Some(engine_part(motor_part)));
                        w.restore_kinetic_state(0, motor, saved_motor);
                        w.dims[0]
                            .kinetics
                            .restore_addon_part(motor, Some(engine_part(motor_part)));

                        w.set_addon_part_quietly(0, load, Some(engine_part(load_part)));
                        w.restore_kinetic_state(0, load, saved_load);
                        w.dims[0]
                            .kinetics
                            .restore_addon_part(load, Some(engine_part(load_part)));
                    });
                    crate::glue::kinetics::Kinetics.level_tick(&mut server.level());
                    with_world(|w| {
                        let mut turns = w.block_entity_ticks(0, 0);
                        while turns.next(w).is_some() {}
                    });
                    crate::glue::kinetics::Solve.level_tick(&mut server.level());
                    with_world(|w| {
                        assert_eq!(w.dims[0].kinetics.speed(load), Some(16.0));
                        assert_eq!(w.dims[0].kinetics.flicker_score(load), 0);
                    });
                });
            },
        );
    }

    #[test]
    fn set_part_defers_propagation_links_with_waiting_and_applies_link_only_changes() {
        let mut world =
            create_engine::world::CreateWorld::new(create_engine::world::StateTable::new(
                10,
                std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
            ));
        let motor_pos = [0, 64, 0];
        let load_pos = [3, 64, 0];
        let flags = BlockUpdateFlags::KNOWN_SHAPE;
        let driver = KineticPart::shaft(Axis::Z).generating(16.0, 8.0);
        let load = KineticPart::shaft(Axis::Z).with_propagation("test:gears", [-3, 0, 0], -0.2);

        // 1. Settle and snapshot saved states with an active link.
        set_part(
            &mut world,
            0,
            motor_pos,
            Some(driver.with_propagation("test:gears", [3, 0, 0], -5.0)),
            flags,
        );
        set_part(&mut world, 0, load_pos, Some(load), flags);
        world.dims[0].kinetics.solve(&mut Vec::new());
        assert_eq!(world.dims[0].kinetics.speed(load_pos), Some(-80.0));
        let saved_motor = world.dims[0].kinetics.saved_state(motor_pos).unwrap();
        let saved_load = world.dims[0].kinetics.saved_state(load_pos).unwrap();

        // 2. Reload both; motor changes ONLY its propagation links while self.loading == true.
        let mut reloaded =
            create_engine::world::CreateWorld::new(create_engine::world::StateTable::new(
                10,
                std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
            ));
        set_part(&mut reloaded, 0, load_pos, Some(load), flags);
        reloaded.restore_kinetic_state(0, load_pos, saved_load);
        reloaded.dims[0]
            .kinetics
            .restore_addon_part(load_pos, Some(engine_part(load)));

        set_part(
            &mut reloaded,
            0,
            motor_pos,
            Some(driver.with_propagation("test:gears", [3, 0, 0], -5.0)),
            flags,
        );
        reloaded.restore_kinetic_state(0, motor_pos, saved_motor);
        reloaded.dims[0]
            .kinetics
            .restore_addon_part(motor_pos, Some(engine_part(driver)));

        // Mid-load update removes the link (Part is unchanged, only links differ): must defer into waiting!
        set_part(&mut reloaded, 0, motor_pos, Some(driver), flags);
        // Before solve (waiting hasn't applied yet), the old link is still intact or speed hasn't updated prematurely.
        assert_eq!(reloaded.dims[0].kinetics.speed(load_pos), Some(-80.0));

        // Solve ticks both, applies waiting atomically (including link-only removal), and stops load.
        for _ in 0..3 {
            reloaded.dims[0].kinetics.advance();
            reloaded.dims[0].kinetics.solve(&mut Vec::new());
        }
        assert_eq!(reloaded.dims[0].kinetics.speed(load_pos), Some(0.0));
    }

    /// `KineticBlockEntity.isSpeedRequirementFulfilled`: turning at least as fast as its speed level
    /// asks, by the world's settings.
    #[test]
    fn a_part_is_fast_enough_by_the_worlds_speed_levels() {
        isolated_assembly(
            "glue::addon_parts::tests::a_part_is_fast_enough_by_the_worlds_speed_levels",
            || {
                use crate::api::kinetics::{SpeedLevel, speed_requirement_fulfilled};
                let states = [
                    ("test:part[needs=any]", 0),
                    ("test:part[needs=slow]", 1),
                    ("test:part[needs=medium]", 2),
                    ("test:part[needs=fast]", 3),
                ];
                let own = [
                    ("create:mechanical_mixer", 0),
                    ("create:display_board[facing=north,waterlogged=false]", 0),
                ];
                let all = [&states[..], &own].concat();
                let (mut server, world) = TestServer::with_extra_states(&[], &all, |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    r.block_key("test:part");
                    let kind = r
                        .block_entity_type("test:part")
                        .blocks(&["test:part"])
                        .build();
                    crate::api::kinetics::register_part(r, "test:part", &kind, |q| {
                        Some(KineticPart::shaft(Axis::X).with_minimum_speed(
                            match q.property("needs")? {
                                "slow" => SpeedLevel::Slow,
                                "medium" => SpeedLevel::Medium,
                                "fast" => SpeedLevel::Fast,
                                _ => SpeedLevel::None,
                            },
                        ))
                    })
                    .unwrap();
                });
                let at = |i: usize| [i as i32, 64, 0];
                for (i, (id, _)) in states.iter().enumerate() {
                    server.place(at(i), id);
                }
                with_test_world(world, || {
                    let mut answers = |rpm: f32| {
                        with_world(|w| {
                            let graph = &mut w.dims[0].kinetics;
                            let motor = KineticPart::shaft(Axis::X).generating(rpm, 8.0);
                            graph.set([-1, 64, 0], engine_part(motor));
                            for i in 0..states.len() {
                                graph.set(at(i), engine_part(KineticPart::shaft(Axis::X)));
                            }
                            graph.solve(&mut Vec::new());
                        });
                        let lv = server.level();
                        crate::glue::world::note_level(lv.level, 0);
                        let ask = |pos| speed_requirement_fulfilled(&*lv.host, lv.level, pos);
                        assert_eq!(ask([9, 64, 0]), None);
                        std::array::from_fn(|i| ask(at(i)).unwrap())
                    };
                    assert_eq!(answers(0.0), [true, false, false, false]);
                    assert_eq!(answers(29.0), [true, true, false, false]);
                    assert_eq!(answers(-30.0), [true, true, true, false]);
                    assert_eq!(answers(100.0), [true; 4]);
                    crate::glue::config::set_rules(create_engine::config::Server {
                        medium_speed: 16.0,
                        fast_speed: 128.0,
                        ..Default::default()
                    });
                    assert_eq!(answers(16.0), [true, true, true, false]);
                    assert_eq!(answers(100.0), [true, true, true, false]);

                    // Create's own ask for medium.
                    crate::glue::config::set_rules(Default::default());
                    for (z, (id, _)) in own.into_iter().enumerate() {
                        let pos = [0, 64, 2 + z as i32];
                        server.place(pos, id);
                        let state = server.level().block(pos);
                        with_world(|w| w.block_loaded(0, pos, state));
                        let fast = |rpm: f32| {
                            with_world(|w| {
                                let part = KineticPart::shaft(Axis::X).generating(rpm, 8.0);
                                w.dims[0].kinetics.set(pos, engine_part(part));
                                w.dims[0].kinetics.solve(&mut Vec::new());
                            });
                            let lv = server.level();
                            speed_requirement_fulfilled(&*lv.host, lv.level, pos)
                        };
                        assert_eq!([29.0, 30.0].map(fast), [Some(false), Some(true)], "{id}");
                    }
                });
            },
        );
    }

    #[test]
    fn a_panicking_part_leaves_the_network_and_no_ghost() {
        isolated_assembly(
            "glue::addon_parts::tests::a_panicking_part_leaves_the_network_and_no_ghost",
            || {
                const ON: &str = "test:motor[on=true]";
                const OFF: &str = "test:motor[on=false]";
                const CROSS: &str = "test:cross";
                const AIR: &str = crate::glue::trains::test_server::AIR;
                let states = [(ON, 0), (OFF, 1), (CROSS, 0)];
                let (mut server, world) = TestServer::with_extra_states(&[], &states, |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    for id in ["test:motor", CROSS] {
                        r.block_key(id);
                    }
                    let motors = r
                        .block_entity_type("test:motors")
                        .blocks(&["test:motor"])
                        .build();
                    crate::api::kinetics::register_part(r, "test:motor", &motors, |q| {
                        assert_eq!(q.property("on"), Some("true"), "boom");
                        Some(KineticPart::shaft(Axis::X).generating(16.0, 8.0))
                    })
                    .unwrap();
                    register_forwarder(r, CROSS, |_| panic!("boom")).unwrap();
                });
                let (motor, second, load) = ([0, 64, 0], [0, 64, 5], [1, 64, 0]);
                with_test_world(world, || {
                    with_world(|w| {
                        let graph = &mut w.dims[0].kinetics;
                        graph.set(load, engine_part(KineticPart::shaft(Axis::X)));
                    });
                    let turn = |server: &mut TestServer, pos, from: &str, to: &str| {
                        server.place(pos, to);
                        let (old, new) = (server.state(from), server.state(to));
                        let flags = BlockUpdateFlags::CLIENTS;
                        removed(&server.level_view(), 0, pos, old, new, flags);
                        placed(&server.level_view(), 0, pos, old, new, flags);
                        with_world(|w| {
                            let graph = &mut w.dims[0].kinetics;
                            graph.solve(&mut Vec::new());
                            (graph.speed(load), graph.has_part(pos))
                        })
                        .unwrap()
                    };
                    assert_eq!(turn(&mut server, motor, AIR, ON), (Some(16.0), true));
                    assert_eq!(turn(&mut server, second, AIR, ON), (Some(16.0), true));
                    assert_eq!(turn(&mut server, motor, ON, OFF), (Some(0.0), false));
                    assert_eq!(turn(&mut server, motor, OFF, ON), (Some(0.0), false));
                    // The part another block of it had already goes with that block.
                    assert_eq!(turn(&mut server, second, ON, AIR), (Some(0.0), false));
                    // A forwarder that panicked passes nothing on.
                    let cross = server.state(CROSS);
                    assert_eq!(forwarding(cross, CROSS), [false; 3]);
                    assert!(Role::Forwarder.dropped(CROSS));
                });
            },
        );
    }
}
