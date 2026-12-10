//! Kinetic parts of other mods' blocks (`create::api::kinetics::register_part`): their nodes in
//! Create's networks, kept as Create keeps its own kinetic block entities'.
//!
//! A block change places, changes or removes the part (`KineticBlock.onPlace`,
//! `KineticBlockEntity.switchToBlockState`, `onRemove`). The block entity's load sets it again
//! with what was saved (`KineticBlockEntity.read`); its column's unload drops it. Create writes
//! the speeds and the kinetic state into the block entity's data, as it does for its own, and
//! again at each save and `refresh`: a mod that rewrites its data and drops them loses nothing.

use super::world::{
    level_index, level_index_for_key, level_of, try_with_world, try_with_world_mut, with_world,
};
use crate::api::kinetics::{PartFn, PartQuery, engine_part};
use crate::platform::{
    BlockEntityOnLoadEvent, BlockEntityPart, BlockEntityPartError, BlockEntitySaveAdditionalEvent,
    BlockEntityTypeKey, BlockEntityUpdateTagEvent, BlockPart, BlockState, BlockUpdateFlags,
    ClientHost, Compound, LevelHost, LevelRef, Registrar, ServerHost,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};

/// Each registered block (`mymod:motor`) and what its states are as parts.
static PARTS: RwLock<Vec<(String, PartFn)>> = RwLock::new(Vec::new());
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
    ANY.store(true, Ordering::Relaxed);
    Ok(())
}

/// Whether block id `block` is registered with its part.
pub(crate) fn is_registered_id(block: &str) -> bool {
    part_fn(block).is_some()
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

/// What `f` makes of `state`, written as `text`, with its block entity's `data`.
fn ask(
    f: PartFn,
    state: BlockState,
    text: &str,
    data: &Compound,
) -> Option<create_engine::kinetics::Part> {
    let (_, properties) = super::states::split(text);
    f(&PartQuery::new(state, &properties, data)).map(engine_part)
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
    part: Option<create_engine::kinetics::Part>,
    flags: BlockUpdateFlags,
) {
    if flags.contains(BlockUpdateFlags::KNOWN_SHAPE) {
        w.set_addon_part_quietly(dim, pos, part);
    } else {
        w.set_addon_part(dim, pos, part);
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
        w.set_addon_part(dim, pos, part);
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
    if !ANY.load(Ordering::Relaxed) {
        return None;
    }
    let state = level.block_state(host, pos)?;
    let data = host
        .block_entity(level, pos)
        .and_then(|e| e.data(host))
        .unwrap_or_default();
    client_part_of(host, state, &data)
}

/// The part of `state`, if its block is registered, with the block entity `data` a client has.
pub(crate) fn client_part_of(
    host: &dyn ClientHost,
    state: BlockState,
    data: &Compound,
) -> Option<create_engine::kinetics::Part> {
    if !ANY.load(Ordering::Relaxed) {
        return None;
    }
    let text = host.block_state_string(state)?;
    let f = part_fn(super::states::split(&text).0)?;
    ask(f, state, &text, data)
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
        super::ensure_column(host, &dimension, [pos[0] >> 4, pos[2] >> 4]);
        let data = entity.data(&*host).unwrap_or_default();
        let part = ask(f, state, &text, &data);
        with_world(|w| {
            // Java's load shapes nothing: Create's drives beside it keep their saved chain.
            w.set_addon_part_quietly(dim, pos, part);
            if let Some(part) = part {
                super::kinetics::restore_addon_state(w, dim, pos, &data);
                // Like Create's sources (`GeneratingKineticBlockEntity`), a generating part
                // tells its clients the speed it generates after the solve, for the goggles. The
                // engine says when it changes after that.
                if part.generated != 0.0 || part.capacity != 0.0 {
                    w.dims[dim].generator_changes.push(pos);
                }
            }
        });
    }

    /// `KineticBlockEntity.getUpdateTag`: the speeds its clients read and draw with.
    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        Some(super::kinetics::synced_speeds(event.entity.nbt()))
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
    use super::first;

    #[test]
    fn a_block_entity_type_takes_creates_part_once() {
        let mut seen = Vec::new();
        assert!(first(&mut seen, 1));
        assert!(first(&mut seen, 2));
        assert!(!first(&mut seen, 1), "a second block of type 1");
        assert_eq!(seen, [1, 2]);
    }
}
