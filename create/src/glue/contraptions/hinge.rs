//! Addon hinges (`create::api::contraptions::hinge`): another mod's block holding a mechanical
//! bearing's structure. Registration, Create's part on the block entity type (saving the
//! structure with the block entity, telling and drawing it), assembly, turns and landing, with
//! the machinery the structure shares with a mechanical bearing (`bearings`): the engine keeps it
//! as a [`BearingKind::Hinge`] windmill, its actors run and it lands as a bearing's does.
//!
//! While its column is loaded the structure is the engine's alone: the block entity's own data
//! gives it up when it is read, so nothing that copies that data (`/clone`, a structure block,
//! another structure that carries the hinge) copies the structure. A save and the crash log add
//! the one held then ([`write_held`]). It takes one up only as its column loads or from the crash
//! log, so data put there another way (`/setblock`, a template, a print) holds none.

use super::{Names, actor_draw, actors, add, bearings, draw, kept};
use crate::api::contraptions::hinge::{
    AssembleError, AssemblyRefused, HingeState, RegisterError, TurnError,
};
use crate::glue::server::ServerLevel;
use crate::glue::states;
use crate::glue::world::{
    is_busy, is_open, level_index_for_key, level_of, try_with_world, with_world,
};
use crate::platform::{
    BlockEntityDrawContext, BlockEntityOnLoadEvent, BlockEntityPart, BlockEntityRef,
    BlockEntityRenderBoundingBoxEvent, BlockEntitySaveAdditionalEvent, BlockEntitySubmitEvent,
    BlockEntityTypeKey, BlockEntityUpdateTagEvent, BlockEntityViewDistanceEvent, BlockPart,
    BlockState, ClientHost, CodecContext, Compound, Direction, Host, ItemStack, LevelHost,
    LevelRef, Registrar, ServerHost, Tag,
};
use create_engine::bearing::{self, Turn};
use create_engine::contraption::{self, Refused};
use create_engine::kinetics::Dir;
use create_engine::world::{BearingKind, Windmill};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};

/// The key in a hinge's block entity data holding its saved structure (server save only).
pub(super) const HINGE_CONTRAPTION: &str = "HingeContraption";

/// Create's keys of a hinge's block entity that its clients read: the structure's drawing, its
/// actors' and the last assembly's refusal.
pub(crate) const SYNCED_KEYS: [&str; 3] = [draw::KEY, actor_draw::ACTORS, bearings::LAST_EXCEPTION];

/// The registered hinge blocks.
static HINGES: RwLock<Vec<String>> = RwLock::new(Vec::new());
/// The block entity types Create's hinge part is attached to.
static ATTACHED: Mutex<Vec<BlockEntityTypeKey>> = Mutex::new(Vec::new());
/// Whether any hinge is registered: a block change costs one load otherwise.
static ANY: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Each level's game time at its last tick, for a block change, which is told no time: a
    /// hinge whose block goes lands from where its structure stood then.
    static CLOCK: RefCell<HashMap<usize, i64>> = RefCell::new(HashMap::new());
    /// Saved structures of hinges Create is yet to be told of, or whose column the crash log is
    /// yet to put right.
    static UNREAD: RefCell<HashMap<At, Compound>> = RefCell::new(HashMap::new());
}

/// A level's index and a position in it.
type At = (usize, [i32; 3]);

/// Forgets what goes with the world when it closes.
pub(super) fn forget() {
    CLOCK.with_borrow_mut(HashMap::clear);
    UNREAD.with_borrow_mut(HashMap::clear);
}

/// Column `chunk` of level `dim` left: its hinges are read again when it loads.
pub(super) fn chunk_unload(dim: usize, chunk: [i32; 2]) {
    let stays = |(d, p): &At| *d != dim || [p[0] >> 4, p[2] >> 4] != chunk;
    UNREAD.with_borrow_mut(|u| u.retain(|at, _| stays(at)));
}

/// The crash log put the block at `pos` right: what waits there now is what its `data` holds.
pub(super) fn put_right(dim: usize, pos: [i32; 3], data: Option<&Compound>) {
    UNREAD.with_borrow_mut(|u| u.remove(&(dim, pos)));
    let saved = data.and_then(|d| d.get(&HINGE_CONTRAPTION.into()).cloned());
    note_unread(dim, pos, saved);
}

/// Forgets the API's registrations.
pub(crate) fn reset_api() {
    HINGES.write().unwrap_or_else(|e| e.into_inner()).clear();
    ATTACHED.lock().unwrap_or_else(|e| e.into_inner()).clear();
    ANY.store(false, Ordering::Release);
}

/// Whether block id `block` is a registered hinge.
pub(crate) fn is_registered_id(block: &str) -> bool {
    ANY.load(Ordering::Acquire)
        && HINGES
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|id| id == block)
}

/// Whether Create's hinge part is attached to block entity type `kind`.
pub(crate) fn has_type(kind: &BlockEntityTypeKey) -> bool {
    ANY.load(Ordering::Acquire)
        && ATTACHED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(kind)
}

/// Whether `block` or its type `kind` has an addon role a hinge's block entity can't share: a
/// kinetic part can (Create's bearing is both) and so can settings (its movement mode is one), a
/// forwarder has no block entity, and the rest keep block entity parts of their own that send their
/// own update tag.
fn conflicting_role(block: &str, kind: &BlockEntityTypeKey) -> bool {
    crate::glue::addon_parts::is_forwarder(block)
        || crate::glue::redstone::addon_links::is_registered_id(block)
        || crate::glue::redstone::addon_links::has_type(kind)
        || crate::glue::trains::points::is_registered_id(block)
        || crate::glue::trains::points::has_type(kind)
        || crate::glue::trains::bogeys::is_registered_id(block)
        || crate::glue::trains::bogeys::has_type(kind)
        || crate::glue::trains::track_materials::is_registered_id(block)
        || crate::glue::trains::track_materials::has_type(kind)
        || crate::glue::interaction::addon_filters::is_registered_id(block)
        || crate::glue::interaction::addon_filters::has_type(kind)
        || crate::glue::contraptions::ropes::is_rope_part(block)
        || crate::glue::contraptions::poles::is_registered(block)
}

/// Registers `block` as a hinge and attaches Create's part to `kind`.
pub(crate) fn register(
    r: &mut dyn Registrar,
    block: &str,
    kind: &BlockEntityTypeKey,
) -> Result<(), RegisterError> {
    let block_name = || block.to_owned();
    if !crate::api::is_id(block) {
        return Err(RegisterError::InvalidId {
            block: block_name(),
        });
    }
    if matches!(block.split_once(':'), Some(("create" | "minecraft", _))) {
        return Err(RegisterError::ReservedNamespace {
            block: block_name(),
        });
    }
    if states::is_alias_name(block) || crate::glue::kinetics::is_kind(Some(*kind)) {
        return Err(RegisterError::ActsAsCreate {
            block: block_name(),
        });
    }
    if conflicting_role(block, kind) {
        return Err(RegisterError::ConflictingRole {
            block: block_name(),
        });
    }
    // Blocks sharing one block entity type share Create's part on it: the registrar refuses
    // the game's start when a part is attached to a type twice.
    let mut attached = ATTACHED.lock().unwrap_or_else(|e| e.into_inner());
    if !attached.contains(kind) {
        r.block_entity_part(kind, HingePart)
            .map_err(RegisterError::BlockEntityPart)?;
        attached.push(*kind);
    }
    drop(attached);
    let mut hinges = HINGES.write().unwrap_or_else(|e| e.into_inner());
    if !hinges.iter().any(|id| id == block) {
        hinges.push(block.to_owned());
    }
    ANY.store(true, Ordering::Release);
    Ok(())
}

/// The keys a hinge's update tag tells: its own, its settings' where its block entity type has any,
/// and a kinetic part's where it has one too. The game sends the first update tag of a type's parts,
/// so whichever of the two parts was attached first tells both ([`crate::glue::addon_parts`] does
/// the same).
pub(crate) fn update_keys(kind: Option<BlockEntityTypeKey>) -> impl Iterator<Item = &'static str> {
    let kinetic = kind.is_some_and(|k| crate::glue::addon_parts::has_type(&k));
    let settings = kind.map(|k| crate::glue::interaction::addon_settings::type_keys(&k));
    SYNCED_KEYS
        .into_iter()
        .chain(settings.into_iter().flatten())
        .chain(
            kinetic
                .then_some(crate::glue::kinetics::SPEED_KEYS)
                .into_iter()
                .flatten(),
        )
}

/// Whether Create keeps something of a hinge's under `key` of its data.
pub(crate) fn own_key(key: &str) -> bool {
    key == HINGE_CONTRAPTION || SYNCED_KEYS.contains(&key)
}

/// `create::api::contraptions::hinge::synced_keys`: Create's hinge keys of `data`, a gone one as
/// gone.
pub(crate) fn synced_keys(data: &Compound) -> Compound {
    SYNCED_KEYS
        .into_iter()
        .map(|k| {
            let value = data
                .get(&k.into())
                .cloned()
                .unwrap_or_else(crate::glue::kinetics::absent);
            (k.into(), value)
        })
        .collect()
}

/// Create's part on a hinge's block entity type.
struct HingePart;

#[crate::platform::sunrise_part]
impl BlockPart for HingePart {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for HingePart {
    /// The block entity came: its saved structure goes on (`MechanicalBearingBlockEntity.read`).
    fn block_entity_on_load(&self, event: &mut BlockEntityOnLoadEvent<'_>) {
        let kind = event.id;
        let Some((entity, host)) = crate::glue::loaded_entity(&mut event.subject) else {
            return;
        };
        // A kinetic part on the same type tells clients of it anew already.
        if !crate::glue::addon_parts::has_type(&kind) {
            crate::glue::told::loaded(&*host, entity);
        }
        entity_came(host, entity);
    }

    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        crate::glue::told::update_tag(
            event.pos,
            event.entity.nbt(),
            update_keys(event.entity.kind()),
        )
    }

    fn block_entity_save_additional(
        &self,
        level: &dyn LevelHost,
        event: &mut BlockEntitySaveAdditionalEvent<'_>,
    ) {
        let Some(dim) = level_dim(event.level) else {
            return;
        };
        save_additional(level, dim, event.pos, event.tag);
    }

    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        if !is_registered_id(event.block) {
            return;
        }
        let Some(mut event) = crate::glue::Submit::of(event) else {
            return;
        };
        draw::submit_hinge(host, &mut event);
    }

    /// A structure is drawn wherever it turns to: never culled.
    fn block_entity_render_bounding_box(
        &self,
        _host: &dyn ClientHost,
        event: &mut BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        if is_registered_id(event.block) && draw::holds_structure(event.entity.nbt()) {
            *event.bounds = [
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
                f32::INFINITY,
                f32::INFINITY,
                f32::INFINITY,
            ];
        }
    }

    fn block_entity_view_distance(
        &self,
        _host: &dyn ClientHost,
        event: &mut BlockEntityViewDistanceEvent<'_>,
    ) {
        if is_registered_id(event.block) {
            event.distance = event.distance.max(draw::VIEW_DISTANCE);
        }
    }
}

/// The engine's index of `level`, the game's three levels before any is noted.
fn level_dim(level: LevelRef) -> Option<usize> {
    level_of(level)
        .or_else(|| level_index_for_key(level.dimension()))
        .or_else(|| {
            let key = level.dimension();
            if key == crate::platform::DimensionKey::OVERWORLD {
                Some(0)
            } else if key == crate::platform::DimensionKey::NETHER {
                Some(1)
            } else if key == crate::platform::DimensionKey::END {
                Some(2)
            } else {
                None
            }
        })
}

/// A read-only level's names for a saved structure (`saveAdditional` has no `ServerHost` to ask
/// an item's NBT from; the item id comes from the codec, as `kept::Read`'s).
struct HostNames<'a>(&'a dyn LevelHost, usize);

impl Names for HostNames<'_> {
    fn dim(&self) -> usize {
        self.1
    }
    fn state_text(&self, id: u32) -> Option<String> {
        let state = super::unnum(id)?;
        self.0.state_string(state)
    }
    fn item_nbt(&self, stack: &ItemStack) -> Option<Compound> {
        let mut patch = stack
            .components()
            .map(|c| c.as_nbt().clone())
            .unwrap_or_default();
        if let Some(damage) = stack.damage_component() {
            patch.insert("minecraft:damage".into(), Tag::Int(damage as i32));
        }
        let id = CodecContext::empty().item_key_id(stack.item())?.into();
        let mut c = Compound::from([
            ("id".into(), Tag::String(id)),
            ("count".into(), Tag::Int(stack.count() as i32)),
        ]);
        if !patch.is_empty() {
            c.insert("components".into(), Tag::Compound(patch));
        }
        Some(c)
    }
}

/// The facing the hinge at `pos` of `dim` keeps while it holds a structure.
pub(super) fn facing_at(dim: usize, pos: [i32; 3]) -> Option<Dir> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    try_with_world(|w| {
        w.dims
            .get(dim)?
            .windmills
            .get(&pos)?
            .hinge
            .map(|h| h.facing)
    })
    .flatten()
}

/// The hinge structure the engine keeps at `pos` of `dim`.
fn hinge_at(dim: usize, pos: [i32; 3]) -> Option<Windmill> {
    try_with_world(|w| {
        w.dims
            .get(dim)?
            .windmills
            .get(&pos)
            .filter(|m| m.kind == BearingKind::Hinge)
            .cloned()
    })
    .flatten()
}

/// The block name of `state`, as `level` writes it.
fn block_name(level: &dyn LevelHost, state: BlockState) -> Option<String> {
    let text = level.state_string(state)?;
    Some(states::split(&text).0.to_owned())
}

/// Whether `pos` holds a loaded registered hinge block.
pub(super) fn is_block_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    lv.block_state(pos)
        .and_then(|state| lv.host.block_state_string(state))
        .is_some_and(|text| is_registered_id(states::split(&text).0))
}

/// Block entity `entity` came into its level: a hinge's saved structure goes on.
pub(crate) fn entity_came(host: &mut dyn ServerHost, entity: BlockEntityRef) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let (Some(level), Some(pos)) = (entity.level(&*host), entity.position(&*host)) else {
        return;
    };
    let Some(dimension) = level.dimension().id(&*host).map(str::to_owned) else {
        return;
    };
    if let Some(mut lv) = ServerLevel::new(host, &dimension) {
        restore_loaded(&mut lv, pos);
    }
}

/// A hinge's block entity at `pos` loaded: its saved structure goes on, if its block is a
/// registered hinge, and leaves the block entity's data. True when it was a hinge.
pub(super) fn restore_loaded(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> bool {
    if !is_block_at(lv, pos) {
        return false;
    }
    let dim = lv.dim;
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return true;
    };
    let mut data = entity.data(&*lv.host).unwrap_or_default();
    let saved = data.remove(&HINGE_CONTRAPTION.into());
    let chunk = [pos[0] >> 4, pos[2] >> 4];
    if super::log::awaited(dim, chunk) {
        note_unread(dim, pos, saved);
        return true;
    }
    // A structure comes only with its column: any other data that names one is a copy.
    let unread = UNREAD.with_borrow_mut(|u| u.remove(&(dim, pos)));
    let copy = saved.is_some();
    let saved = if crate::glue::entity_data::is_coming(dim, chunk) {
        saved
    } else {
        unread.map(Tag::Compound)
    };
    if draw::holds_structure(&data) {
        // Drawn when saved: the level tick hides it where nothing turns any more.
        draw::note_loaded(dim, pos);
    }
    if saved.is_none() && !copy {
        return true;
    }
    if let Some(Tag::Compound(saved)) = saved
        && let Some((_, w)) = bearings::windmills_from_nbt(lv, &saved)
            .into_iter()
            .find(|(p, w)| *p == pos && w.kind == BearingKind::Hinge)
    {
        with_world(|world| world.hinge_loaded(dim, pos, w));
    }
    if let Err(e) = entity.replace_data_quiet(&mut *lv.host, data) {
        crate::create_log!("[create] the hinge at {pos:?} keeps its saved structure: {e:?}");
    }
    true
}

fn note_unread(dim: usize, pos: [i32; 3], saved: Option<Tag>) {
    if let Some(Tag::Compound(saved)) = saved {
        UNREAD.with_borrow_mut(|u| u.insert((dim, pos), saved));
    }
}

/// Whether what the hinge at `pos` holds is yet to be read.
fn is_unread(dim: usize, pos: [i32; 3]) -> bool {
    super::log::awaited(dim, [pos[0] >> 4, pos[2] >> 4])
        || UNREAD.with_borrow(|u| u.contains_key(&(dim, pos)))
}

/// The block entity `entity` at `pos` of level `dim` is there before Create is told of it, where a
/// command can take its block first (`entity_data::arrive`).
pub(crate) fn arrived(
    host: &dyn Host,
    dim: usize,
    pos: [i32; 3],
    state: Option<BlockState>,
    entity: Option<BlockEntityRef>,
) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let text = state.and_then(|state| host.block_state_string(state));
    if text.is_some_and(|text| is_registered_id(states::split(&text).0)) {
        let data = entity.and_then(|e| e.data(host));
        note_unread(
            dim,
            pos,
            data.and_then(|mut d| d.remove(&HINGE_CONTRAPTION.into())),
        );
    }
}

/// What a hinge's block entity at `pos` saves into `tag` besides its own: its structure
/// (`HingeContraption`), none when it holds none.
pub(super) fn save_additional(
    level: &dyn LevelHost,
    dim: usize,
    pos: [i32; 3],
    tag: &mut Compound,
) {
    let registered = level
        .block_state(pos)
        .and_then(|state| block_name(level, state))
        .is_some_and(|name| is_registered_id(&name));
    if registered {
        write_held(&HostNames(level, dim), pos, tag);
    }
}

/// Block entity data `data` of the block at `pos` as the game saves it: a hinge's with the
/// structure it holds.
pub(crate) fn saved(lv: &ServerLevel<'_>, pos: [i32; 3], data: &mut Compound) {
    if ANY.load(Ordering::Acquire) && is_block_at(lv, pos) {
        write_held(lv, pos, data);
    }
}

/// The hinge at `pos` turned: its chunk's save takes where its structure is then
/// ([`write_held`]). False where there is no hinge.
pub(super) fn went_on(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> bool {
    ANY.load(Ordering::Acquire)
        && is_block_at(lv, pos)
        && lv
            .host
            .block_entity(lv.level, pos)
            .is_some_and(|e| e.set_changed(&mut *lv.host).is_ok())
}

/// The structure the hinge at `pos` holds now into `tag`. What it was saved with stays where
/// that is yet to be read.
fn write_held(names: &dyn Names, pos: [i32; 3], tag: &mut Compound) {
    let dim = names.dim();
    if is_unread(dim, pos) {
        return;
    }
    let held = hinge_at(dim, pos).map(|mut w| {
        if let Some(now) = CLOCK.with_borrow(|c| c.get(&dim).copied()) {
            w.turn.settle(now);
        }
        let windmills = bearings::windmills_to_nbt(names, &[(pos, w)]);
        Tag::Compound(Compound::from([("windmills".into(), windmills)]))
    });
    crate::glue::put_or_remove(tag, HINGE_CONTRAPTION, held);
}

/// A block changed at `pos` (another mod's states, whose engine ids are zero, included): a hinge
/// block that went, or became another block, puts its structure back at the next safe turn.
pub(crate) fn block_changed(
    level: &dyn LevelHost,
    dim: usize,
    pos: [i32; 3],
    old: BlockState,
    new: BlockState,
) {
    if !ANY.load(Ordering::Acquire) || old == new {
        return;
    }
    let [was, is] = [old, new].map(|s| block_name(level, s).filter(|name| is_registered_id(name)));
    if was.is_none() || was == is {
        return;
    }
    if let Some(saved) = UNREAD.with_borrow_mut(|u| u.remove(&(dim, pos))) {
        kept::unread_waits(dim, pos, saved);
        return;
    }
    // Before the level's first tick, where it was last set.
    let now = CLOCK
        .with_borrow(|c| c.get(&dim).copied())
        .or_else(|| hinge_at(dim, pos).map(|w| w.turn.since))
        .unwrap_or(0);
    let removed = with_world(|w| w.hinge_removed(dim, pos, now)).unwrap_or(false);
    if removed {
        kept::note_removed(level, dim);
    }
}

/// The level tick, before the bearings' actors: the level's clock for block changes, and a hinge
/// structure whose block went without a change Create was told of (a loaded position whose block
/// is no registered hinge) goes back.
pub(super) fn level_tick(lv: &mut ServerLevel<'_>) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let (dim, now) = (lv.dim, lv.game_time());
    CLOCK.with_borrow_mut(|c| c.insert(dim, now));
    let hinges: Vec<[i32; 3]> = try_with_world(|w| {
        let d = w.dims.get(dim)?;
        let mut hinges: Vec<[i32; 3]> = d
            .windmills
            .iter()
            .filter(|(_, m)| m.kind == BearingKind::Hinge)
            .map(|(p, _)| *p)
            .collect();
        hinges.sort();
        Some(hinges)
    })
    .flatten()
    .unwrap_or_default();
    for pos in hinges {
        if lv.is_loaded(pos) && lv.block_state(pos).is_some() && !is_block_at(lv, pos) {
            with_world(|w| w.hinge_removed(dim, pos, now));
        }
    }
}

/// Where an API call reaches: the open world's level, a loaded registered hinge at `pos`.
enum Unreached {
    Closed,
    Busy,
    NotLoaded,
    NotRegistered,
}

/// Runs `f` in `level` for the loaded registered hinge at `pos`.
fn in_hinge<R>(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    f: impl FnOnce(&mut ServerLevel<'_>) -> R,
) -> Result<R, Unreached> {
    if is_busy() {
        return Err(Unreached::Busy);
    }
    if !is_open() {
        return Err(Unreached::Closed);
    }
    let dimension = level
        .dimension()
        .id(&*host)
        .map(str::to_owned)
        .ok_or(Unreached::NotLoaded)?;
    let mut lv = ServerLevel::new(host, &dimension).ok_or(Unreached::NotLoaded)?;
    if lv.level != level
        || !lv.is_loaded(pos)
        || lv.block_state(pos).is_none()
        || is_unread(lv.dim, pos)
    {
        return Err(Unreached::NotLoaded);
    }
    if !is_block_at(&lv, pos) {
        return Err(Unreached::NotRegistered);
    }
    let now = lv.game_time();
    CLOCK.with_borrow_mut(|c| c.insert(lv.dim, now));
    Ok(f(&mut lv))
}

impl From<Unreached> for AssembleError {
    fn from(u: Unreached) -> Self {
        match u {
            Unreached::Closed => Self::WorldClosed,
            Unreached::Busy => Self::Busy,
            Unreached::NotLoaded => Self::NotLoaded,
            Unreached::NotRegistered => Self::NotRegistered,
        }
    }
}

impl From<Unreached> for TurnError {
    fn from(u: Unreached) -> Self {
        match u {
            Unreached::Closed => Self::WorldClosed,
            Unreached::Busy => Self::Busy,
            Unreached::NotLoaded => Self::NotLoaded,
            Unreached::NotRegistered => Self::NotRegistered,
        }
    }
}

/// Create's reason for refusing the structure, as the API tells it.
fn refusal(lv: &ServerLevel<'_>, r: &Refused) -> AssemblyRefused {
    match r {
        Refused::Unmovable(p) => AssemblyRefused::Unmovable {
            pos: *p,
            block: lv.name_props(*p).map(|(name, _)| name),
        },
        Refused::Unloaded(p) => AssemblyRefused::Unloaded { pos: *p },
        Refused::TooLarge => AssemblyRefused::TooLarge,
        Refused::PistonMoving => AssemblyRefused::PistonMoving,
        _ => AssemblyRefused::Empty,
    }
}

/// `create::api::contraptions::hinge::assemble`.
pub(crate) fn assemble(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    facing: Direction,
) -> Result<(), AssembleError> {
    in_hinge(host, level, pos, |lv| {
        let dim = lv.dim;
        if with_world(|w| w.dims[dim].windmills.contains_key(&pos)) != Some(false) {
            return Err(AssembleError::AlreadyAssembled);
        }
        if !lv.level.in_place(&*lv.host) {
            return Err(AssembleError::LevelParked);
        }
        let facing = Dir::ALL[facing as usize];
        let done = gather(lv, pos, facing).map_err(AssembleError::Refused);
        super::log::publish_landed(lv);
        done
    })?
}

/// `MechanicalBearingBlockEntity.assemble` for the hinge at `pos` facing `facing`.
fn gather(lv: &mut ServerLevel<'_>, pos: [i32; 3], facing: Dir) -> Result<(), AssemblyRefused> {
    let dim = lv.dim;
    let gather = |lv: &ServerLevel<'_>| {
        contraption::gather_bearing_loaded(
            &crate::glue::config::rules(),
            pos,
            facing,
            0,
            |p| super::reach(lv, p),
            |p| super::found(lv, p),
        )
    };
    let cells = |(blocks, _): &contraption::Gathered| bearings::cells_of(pos, blocks);
    let gathered = super::gather_with_windmills(lv, gather, cells);
    let (mut blocks, sails) = match gathered {
        Ok(g) => g,
        Err(r) => {
            bearings::set_exception(lv, pos, Some(&r));
            return Err(refusal(lv, &r));
        }
    };
    bearings::set_exception(lv, pos, None);
    let Some(air) = super::preflight_cells(lv, blocks.iter().map(|(o, _)| add(pos, *o))) else {
        return Err(AssemblyRefused::Empty);
    };
    let (taken_parts, failed_storage) = actors::carry_storage(lv, pos, pos, &blocks);
    let (mut extras, original_glue) = actors::carry_extras(lv, pos, &blocks, |p| p == pos);
    actors::board_seats(lv, pos, pos, &blocks);
    let refused = super::take_blocks(lv, pos, &blocks, air, &failed_storage);
    super::drop_refused_for(
        lv,
        pos,
        pos,
        &refused,
        &taken_parts,
        &mut blocks,
        &mut extras,
    );
    if blocks.is_empty() {
        actors::release_storage(lv, pos, |o| add(pos, o), |_| false);
        actors::return_original_glue(lv, &mut extras, original_glue);
        return Err(AssemblyRefused::Empty);
    }
    super::contraption_sound(lv, pos, true);
    crate::glue::advancements::assembled(lv, pos, &blocks);
    let sails = sails.saturating_sub(super::sails_standing(lv, &refused));
    let w = Windmill {
        extras,
        blocks,
        sails,
        clockwise: true,
        kind: BearingKind::Hinge,
        turn: Turn {
            angle: 0.0,
            since: lv.game_time(),
            rpm: 0.0,
            limit: None,
        },
        stalled: false,
        hinge: Some(bearing::Hinge { facing, rpm: 0.0 }),
    };
    with_world(|world| world.bearing_assembled(dim, pos, w));
    let steadies = create_engine::contraption::Steadies::Bearing {
        facing,
        anchor: add(pos, facing.offset()),
    };
    super::cabins::ride(lv, super::colliders::Owner::Anchor(pos, 0), pos, steadies);
    super::log::touch(dim, [pos]);
    bearings::show_windmill_changes(lv);
    Ok(())
}

/// `create::api::contraptions::hinge::turn_to`.
pub(crate) fn turn_to(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    angle: f32,
    rpm: f32,
) -> Result<(), TurnError> {
    if !angle.is_finite() {
        return Err(TurnError::InvalidAngle);
    }
    if !rpm.is_finite() || rpm < 0.0 {
        return Err(TurnError::InvalidSpeed);
    }
    in_hinge(host, level, pos, |lv| {
        let (dim, now) = (lv.dim, lv.game_time());
        let turned = with_world(|w| {
            let d = &mut w.dims[dim];
            let m = d
                .windmills
                .get_mut(&pos)
                .filter(|m| m.kind == BearingKind::Hinge)?;
            let asked = m.hinge.map_or(0.0, |h| h.rpm);
            if m.turn.heads_already(now, asked, angle, rpm) {
                return Some(false);
            }
            let signed = m.turn.head_for(now, angle, rpm);
            if let Some(h) = m.hinge.as_mut() {
                h.rpm = signed;
            }
            if m.stalled {
                // Held by an actor: it goes on from here when the actor lets go.
                m.turn.rpm = 0.0;
            }
            d.windmill_changes.push(pos);
            d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
            Some(true)
        })
        .flatten();
        match turned {
            None => Err(TurnError::NotAssembled),
            Some(false) => Ok(()),
            Some(true) => {
                // Else its level's own tick tells: the game writes no data while it is parked.
                if lv.level.in_place(&*lv.host) {
                    bearings::show_windmill_changes(lv);
                }
                Ok(())
            }
        }
    })?
}

/// `create::api::contraptions::hinge::disassemble`.
pub(crate) fn disassemble(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    in_hinge(host, level, pos, |lv| {
        if !lv.level.in_place(&*lv.host) {
            return false;
        }
        let (dim, now) = (lv.dim, lv.game_time());
        // From where it stands now.
        let facing = with_world(|w| {
            let m = w.dims[dim]
                .windmills
                .get_mut(&pos)
                .filter(|m| m.kind == BearingKind::Hinge)?;
            m.turn.settle(now);
            m.hinge.map(|h| h.facing)
        })
        .flatten();
        let Some(facing) = facing else {
            return false;
        };
        let landed = bearings::take_apart(lv, pos, facing);
        bearings::show_windmill_changes(lv);
        super::log::publish_landed(lv);
        landed
    })
    .unwrap_or(false)
}

/// `create::api::contraptions::hinge::state`.
pub(crate) fn state(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<HingeState> {
    if is_busy() || !is_open() {
        return None;
    }
    let dim = level_dim(level)?;
    if !level.is_loaded(host, pos) || is_unread(dim, pos) {
        return None;
    }
    let state = level.block_state(host, pos)?;
    let text = host.block_state_string(state)?;
    if !is_registered_id(states::split(&text).0) {
        return None;
    }
    let now = level.game_time(host)?;
    let held = try_with_world(|w| {
        w.dims
            .get(dim)?
            .windmills
            .get(&pos)
            .filter(|m| m.kind == BearingKind::Hinge)
            .map(|m| (m.turn.angle_at(now), m.stalled))
    })?;
    Some(match held {
        Some((angle, stalled)) => HingeState {
            assembled: true,
            angle: bearing::normalize_angle(angle),
            stalled,
        },
        None => HingeState {
            assembled: false,
            angle: 0.0,
            stalled: false,
        },
    })
}

/// `create::api::contraptions::hinge::client::angle`.
pub(crate) fn drawn_angle(data: &Compound, draw: &dyn BlockEntityDrawContext) -> Option<f32> {
    let now = draw.game_time() as f64 + f64::from(draw.partial());
    draw::told_angle(data, now).map(bearing::normalize_angle)
}
