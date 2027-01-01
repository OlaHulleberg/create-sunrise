//! Rotational power: Create's blocks with state of their own are one block entity type, so the
//! game tells the mod when each comes into a level and draws its turning parts; the engine's
//! network solves once per level tick, and each part's speed reaches clients in its block
//! entity's data (`Speeds`), from which its renderer turns the part on the animation clock.

use super::finite_f32;
use super::persist;
use super::server::ServerLevel;
use super::states;
use super::subsystem::Subsystem;
use super::world::{level_index, with_world};
use crate::platform::HostBlockStates;
use crate::platform::{
    BlockEntityDrawContext, BlockEntityLoadAdditionalEvent, BlockEntityOnLoadEvent,
    BlockEntityPart, BlockEntityRef, BlockEntityTypeKey, BlockEntityUpdateTagEvent, BlockKey,
    BlockPart, ClientHost, Compound, Registrar, RegistrationContext, Tag,
};
use create_engine::Block;
use create_engine::client::{self, Draw, Model};
use create_engine::kinetics::{Axis, Context, Dir, Event, SavedKineticState, SavedNetwork};
use create_engine::pos::checked_add;
use create_engine::world::keeps_state;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};

/// The type's id: every Create block the world keeps state for.
pub const TYPE: &str = "create:kinetic";

/// The key in a block entity's data under which its parts' speeds are, `[slot 0, slot 1]`.
pub const SPEEDS: &str = "Speeds";
/// The keys of its first part's theoretical speed (`getTheoreticalSpeed`, what the goggles
/// show) and of whether its network is overstressed (`isOverStressed`).
pub const THEORY: &str = "Theory";
pub const OVER: &str = "Over";
/// Whether a speed controller shows its bracket (`SpeedControllerBlockEntity.hasBracket`).
pub(crate) const BRACKET: &str = "Bracket";
/// A belt segment's chain (`BeltBlockEntity.write`'s `Controller`, `Index` and `Length`).
pub(crate) const BELT_STATE: &str = "BeltState";
/// `ScrollValueBehaviour`'s saved value.
pub(crate) const SCROLL_VALUE: &str = "ScrollValue";
/// A speed setting a moving structure carries (`Subsystem::carry_out`).
const CARRIED_SPEED: &str = "Speed";
/// Server-only KineticBlockEntity.write data, one compound per engine port.
pub(crate) const SAVED_KINETICS: &str = "KineticState";
/// `WaterWheelBlockEntity.write`'s `FlowScore`, saved with the wheel's block entity.
const WHEEL: &str = "Wheel";
/// `PoweredShaftBlockEntity.write`'s `Direction` and `EnginePower` (its `EngineType` is always
/// a steam engine here).
pub(crate) const ENGINE: &str = "Engine";
pub(crate) const SOURCE_FACE: &str = "create:source_face";
/// Another mod's part as Create's network counted it, saved with its kinetic state: it loads as
/// it was, and takes the part its mod gives now once its network is loaded.
const ADDON_PART: &str = "create:part";
/// A count a freeze or thaw writes into each turning block entity, so its clients get a new
/// update tag and draw it again (with [`client_speeds`] reading the new tick rate).
const FREEZES: &str = "Freezes";

thread_local! {
    /// Whether the client's world is frozen (`/tick freeze`), read at its tick. Freezing is
    /// server-wide, so every level's parts stand still together.
    static CLIENT_FROZEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The client level's game time at its last tick, and whether that tick moved it.
    static CLIENT_TIME: std::cell::Cell<(Option<i64>, bool)> =
        const { std::cell::Cell::new((None, false)) };
    /// The freeze each level's turning parts were last drawn for (`/tick freeze`), by level.
    static FROZEN_SHOWN: std::cell::RefCell<Vec<bool>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// How many freezes and thaws were shown ([`FREEZES`]).
    static FREEZE_COUNT: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    /// Speed controllers to look at again: one, or the large cog over one, came or went.
    static BRACKETS: std::cell::RefCell<Vec<(usize, [i32; 3])>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// Writes of the mod's own that the engine takes as they are made ([`write_now`]), by level
    /// and cell: the state the first of them replaced, and the one the engine has since the last.
    static WRITTEN_NOW: std::cell::RefCell<WrittenNow> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// By level and cell, a write's replaced state and the one the engine has since, None until then.
type WrittenNow = std::collections::HashMap<(usize, [i32; 3]), (u32, Option<u32>)>;

/// A write that Create makes inside another block's `setBlock` or tick, where what follows reads
/// it at once (`BeltBlock.onRemove`'s cascade, `initBelt`'s `destroyBlock`). The host tells the
/// mod of its own writes after the block-entity walk, once for a cell however often it was
/// written, so the engine takes this one as it is made, and the host's notice of it, whenever it
/// comes, is not applied again. False when the host refused the write.
pub(crate) fn write_now(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    write: impl FnOnce(&mut ServerLevel<'_>) -> bool,
) -> bool {
    let dim = lv.dim;
    let old = lv.block_state(pos).map_or(0, states::id_or_none);
    let earlier = WRITTEN_NOW.with_borrow_mut(|m| m.insert((dim, pos), (old, None)));
    let written = write(lv);
    let pending = WRITTEN_NOW.with_borrow_mut(|m| {
        let pending = m.get(&(dim, pos)).is_some_and(|(_, has)| has.is_none());
        if pending && !written {
            match earlier {
                Some(e) => m.insert((dim, pos), e),
                None => m.remove(&(dim, pos)),
            };
        }
        pending
    });
    if written && pending {
        let new = lv.block_state(pos).map_or(0, states::id_or_none);
        let first = earlier.map_or(old, |(first, _)| first);
        WRITTEN_NOW.with_borrow_mut(|m| m.insert((dim, pos), (first, Some(new))));
        // A write past this one (a drill's, a fake player's) may have come in between, its notice
        // still held.
        let has = earlier.and_then(|(_, has)| has).unwrap_or(old);
        with_world(|w| apply_change(w, dim, pos, has, new, false));
    }
    written
}

/// Whether a write at `pos` is still without its notice.
pub(crate) fn was_written_now(dim: usize, pos: [i32; 3]) -> bool {
    WRITTEN_NOW.with_borrow(|m| m.contains_key(&(dim, pos)))
}

/// The state the engine has at `pos` since a write that replaced `old` there, whose notice is
/// still to come.
pub(super) fn written_now(dim: usize, pos: [i32; 3], old: u32) -> Option<u32> {
    WRITTEN_NOW.with_borrow(|m| match m.get(&(dim, pos)) {
        Some(&(first, has)) if first == old => has,
        _ => None,
    })
}

/// Applies a block change to the engine. Replacing a block with a different Minecraft block
/// that acts as the same Create block (e.g. an alias and Create's own shaft) destroys and
/// recreates the block entity, so the engine sees removal then placement and writes speeds to
/// the new entity.
fn apply_change(
    w: &mut create_engine::world::CreateWorld,
    dim: usize,
    pos: [i32; 3],
    old: u32,
    new: u32,
    skip_shape_updates: bool,
) {
    if states::any_alias()
        && old != 0
        && new != 0
        && states::state(old).map(crate::platform::BlockState::block)
            != states::state(new).map(crate::platform::BlockState::block)
        && w.table.get(old).map(|(b, _)| b) == w.table.get(new).map(|(b, _)| b)
    {
        w.apply_block_change(dim, pos, old, 0, skip_shape_updates);
        w.apply_block_change(dim, pos, 0, new, skip_shape_updates);
    } else {
        w.apply_block_change(dim, pos, old, new, skip_shape_updates);
    }
}

/// Forgets the write at `pos`: its notice came.
pub(super) fn forget_written(dim: usize, pos: [i32; 3]) {
    WRITTEN_NOW.with_borrow_mut(|m| m.remove(&(dim, pos)));
}

/// Forgets every write (the world closed).
pub(super) fn forget_all_written() {
    WRITTEN_NOW.with_borrow_mut(|m| m.clear());
}

/// Level `dim`'s writes that [`write_now`] gave the engine whose notice never came, forgotten:
/// each cell and the state the engine has there.
pub(super) fn take_written_now(dim: usize) -> Vec<([i32; 3], u32)> {
    let mut unheard = Vec::new();
    WRITTEN_NOW.with_borrow_mut(|m| {
        m.retain(|(d, pos), (_, has)| {
            if *d == dim {
                unheard.extend(has.map(|has| (*pos, has)));
            }
            *d != dim
        });
    });
    unheard
}

static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();

/// Create's own block entity types for the blocks that have [`TYPE`] here, with those blocks. What
/// Create saved (a structure file) names them, and the game drops the data of a type it doesn't know.
static CREATE_TYPES: OnceLock<Vec<(BlockEntityTypeKey, Vec<BlockKey>)>> = OnceLock::new();

thread_local! {
    /// The block entities that came with one of [`CREATE_TYPES`] since the last tick, by level and
    /// place, with the data they came with.
    static CREATES: std::cell::RefCell<BTreeMap<(usize, [i32; 3]), Compound>> = const { std::cell::RefCell::new(BTreeMap::new()) };
    /// [`unmarked`]'s, until [`own_types`].
    static UNMARKED: std::cell::RefCell<BTreeMap<(usize, [i32; 3]), Compound>> = const { std::cell::RefCell::new(BTreeMap::new()) };
}

/// The block entity at `pos` of level `dim`, of a type of the port's with Java Create's id, loaded
/// `data` with stacks Java's Create saved: it is read at the next tick, which has the host to bring
/// them up to this game's.
pub(super) fn unmarked(dim: usize, pos: [i32; 3], data: Compound) {
    UNMARKED.with_borrow_mut(|u| u.insert((dim, pos), data));
}

/// Whether [`unmarked`]'s data at `pos` of level `dim` is still to be read.
pub(super) fn is_unmarked(dim: usize, pos: [i32; 3]) -> bool {
    UNMARKED.with_borrow(|u| u.contains_key(&(dim, pos)))
}

/// Lets Create's blocks hold a block entity of Create's own types, until [`own_types`].
pub(crate) fn add_blocks(event: &mut crate::platform::BlockEntityTypeAddBlocksEvent<'_>) {
    for (kind, blocks) in CREATE_TYPES.get().into_iter().flatten() {
        event.modify(*kind, blocks);
    }
}

fn register_create_types(r: &mut dyn Registrar) {
    let ours = Block::ENTITY_TYPES
        .iter()
        .filter(|(_, blocks)| blocks.iter().any(|&b| keeps_state(b)));
    let types = ours
        .map(|(id, blocks)| {
            let kind = r.block_entity_type(&format!("create:{id}")).build();
            if let Err(e) = r.block_entity_part(&kind, CreateEntity) {
                crate::create_log!("[create] the part of create:{id} was refused: {e:?}");
            }
            let key = |b: &Block| r.block_key(&format!("create:{}", b.name()));
            (kind, blocks.iter().map(key).collect())
        })
        .collect();
    let _ = CREATE_TYPES.set(types);
}

/// A block entity of one of [`CREATE_TYPES`].
struct CreateEntity;

#[crate::platform::sunrise_part]
impl BlockPart for CreateEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for CreateEntity {
    fn block_entity_load_additional(&self, event: &mut BlockEntityLoadAdditionalEvent<'_>) {
        if let Some((level, pos)) = event.subject.with_view(|v| (v.level(), v.position()))
            && let Some(dim) = super::world::level_of(level)
        {
            CREATES.with_borrow_mut(|c| c.insert((dim, pos), event.tag.clone()));
        }
    }

    fn block_entity_on_load(&self, event: &mut BlockEntityOnLoadEvent<'_>) {
        if let Some((entity, host)) = crate::glue::loaded_entity(&mut event.subject)
            && let Some(dim) = entity.level(&*host).and_then(super::world::level_of)
            && let Some(pos) = entity.position(&*host)
        {
            CREATES.with_borrow_mut(|c| {
                c.entry((dim, pos)).or_default();
            });
        }
    }
}

/// Gives the blocks that came with a block entity of Create's own types the kinetic one, with
/// their data: clients make a block's own type only.
fn own_types(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let came: Vec<_> =
        UNMARKED.with_borrow_mut(|u| u.extract_if(.., |(at, _), _| *at == dim).collect());
    let any = !came.is_empty();
    for ((_, pos), data) in came {
        let Some(entity) = lv.host.block_entity(lv.level, pos) else {
            if !lv.is_loaded(pos) {
                unmarked(dim, pos, data);
            }
            continue;
        };
        if let Some((block, ..)) = super::blocks::block_at(lv, pos) {
            let own = super::schematics::from_java(&*lv.host, block, &data);
            let mut data = own.unwrap_or(data);
            data.insert(super::entity_data::MARKER.into(), Tag::Byte(1));
            spill(lv, pos, &mut data);
            super::entity_data::merged(lv, pos, block, &data);
            let _ = entity.replace_data(&mut *lv.host, data.clone());
            claim_slots(lv, pos, &data);
        }
    }
    if any {
        // Before its first tick: a cannon without its fuel burns gunpowder.
        super::load_entities(lv);
    }
    let mine: Vec<_> =
        CREATES.with_borrow_mut(|c| c.extract_if(.., |(at, _), _| *at == dim).collect());
    for ((_, pos), data) in mine {
        let kind = (lv.host.block_entity(lv.level, pos)).and_then(|e| e.kind(&*lv.host));
        if !(CREATE_TYPES.get().into_iter().flatten()).any(|(k, _)| Some(*k) == kind) {
            continue;
        }
        let Some((block, ..)) = super::blocks::block_at(lv, pos) else {
            continue;
        };
        if super::entityless::give(lv, pos, block)
            && let Some(own) = lv.host.block_entity(lv.level, pos)
        {
            let read = super::schematics::from_java(&*lv.host, block, &data);
            let mut data = read.unwrap_or(data);
            spill(lv, pos, &mut data);
            super::entity_data::merged(lv, pos, block, &data);
            if block == Block::Deployer {
                // Its entity is new, as is the player whose hand it fills.
                with_world(|w| w.new_deployer(dim, pos));
                super::processing::load_entity(dim, pos, block, &data);
            }
            if let Some(Tag::Compound(depot)) = data.get(&"DepotState".into()) {
                let saved = super::logistics::depot::saved_from_nbt(depot);
                with_world(|w| w.restore_depot(dim, pos, saved));
            }
            let _ = own.replace_data(&mut *lv.host, data.clone());
            claim_slots(lv, pos, &data);
        }
    }
}

/// Drops what of `data` the block at `pos` has no slot for. It waits for a player: a chunk can be
/// loaded with nobody near.
fn spill(lv: &mut ServerLevel<'_>, pos: [i32; 3], data: &mut Compound) {
    const FOREVER: i16 = crate::platform::ItemDrop::UNLIMITED_LIFETIME as i16;
    let Some(Tag::List(stacks)) = data.remove(&create_engine::java_contents::SPILL.into()) else {
        return;
    };
    log::warn!(
        "create: {} stacks at {pos:?} had no slot here and were dropped there",
        stacks.len()
    );
    let [x, y, z] = pos.map(f64::from);
    for stack in stacks {
        let item = Compound::from([
            ("Item".into(), stack),
            ("Age".into(), Tag::Short(FOREVER)),
            ("PickupDelay".into(), Tag::Short(10)),
        ]);
        let at = [x + 0.5, y + 1.0, z + 0.5];
        if !matches!(
            lv.level.summon(&mut *lv.host, "minecraft:item", at, item),
            Ok(Some(_))
        ) {
            log::warn!("create: a stack at {pos:?} could not be dropped");
        }
    }
}

/// Writes the stacks of `data` the game set aside as they were saved, which neither drop nor go to
/// a hopper: it does so with one it would write otherwise, as Java's game wrote many.
fn claim_slots(lv: &mut ServerLevel<'_>, pos: [i32; 3], data: &Compound) {
    use super::logistics::items;
    let Some(Tag::List(saved)) = data.get(&"Items".into()) else {
        return;
    };
    for saved in saved {
        if let Tag::Compound(saved) = saved
            && let Some(Tag::Byte(slot)) = saved.get(&"Slot".into())
            && let slot = u32::from(*slot as u8)
            && items::entity(lv, pos).is_some_and(|e| e.item_slot(&*lv.host, slot) == Ok(None))
            && let Some(stack) = crate::platform::ItemStack::from_nbt(&*lv.host, saved)
        {
            let _ = items::set_slot(lv, pos, slot, Some(stack));
        }
    }
}

/// The block entity type of Create's kept blocks.
pub fn kind() -> Option<BlockEntityTypeKey> {
    KIND.get().copied()
}

/// One subsystem's attachment to Create's kinetic block entity type: its parts and capabilities.
type Attach = Box<dyn Fn(&mut dyn Registrar, &BlockEntityTypeKey) + Send + Sync>;

/// What the subsystems attached to [`kind`], in order, to be attached again to the type of a
/// block acting as one of Create's (`create::api::blocks::acts_as`), as a block entity class
/// extending `KineticBlockEntity` inherits every behaviour Create gives its own.
static ATTACHES: Mutex<Vec<Attach>> = Mutex::new(Vec::new());
/// The other mods' block entity types that have Create's attachments.
static ALIAS_KINDS: Mutex<Vec<BlockEntityTypeKey>> = Mutex::new(Vec::new());

/// Attaches `attach` to Create's kinetic block entity type, and to every type of a block acting
/// as one of Create's, now and later.
pub(crate) fn on_kind(
    r: &mut dyn Registrar,
    attach: impl Fn(&mut dyn Registrar, &BlockEntityTypeKey) + Send + Sync + 'static,
) {
    if let Some(kind) = kind() {
        attach(r, &kind);
    }
    for kind in ALIAS_KINDS.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        attach(r, kind);
    }
    ATTACHES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(Box::new(attach));
}

/// Gives `kind`, another mod's block entity type, everything attached to Create's kinetic type
/// (and what is attached later). Once per type: the registrar refuses a part attached twice.
pub(crate) fn attach_to_alias(r: &mut dyn Registrar, kind: &BlockEntityTypeKey) {
    if Some(*kind) == self::kind() {
        return;
    }
    let mut kinds = ALIAS_KINDS.lock().unwrap_or_else(|e| e.into_inner());
    if kinds.contains(kind) {
        return;
    }
    kinds.push(*kind);
    drop(kinds);
    for attach in ATTACHES.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        attach(r, kind);
    }
}

/// Whether `kind` is Create's kinetic block entity type or the type of a block acting as one
/// of Create's.
pub(crate) fn is_kind(kind: Option<BlockEntityTypeKey>) -> bool {
    kind.is_some_and(|k| {
        Some(k) == self::kind()
            || ALIAS_KINDS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&k)
    })
}

pub struct Kinetics;

pub(crate) fn register_kinetics(r: &mut dyn Registrar) {
    let blocks: Vec<String> = Block::ALL
        .iter()
        .filter(|&&b| keeps_state(b))
        .map(|b| format!("create:{}", b.name()))
        .collect();
    let names: Vec<&str> = blocks.iter().map(String::as_str).collect();
    let kind = r.block_entity_type(TYPE).blocks(&names).build();
    let _ = KIND.set(kind);
    // A second registration (a second game in the process) records its attachments anew;
    // the mods acting as Create's blocks register after Create, so again too.
    ATTACHES.lock().unwrap_or_else(|e| e.into_inner()).clear();
    ALIAS_KINDS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    register_create_types(r);
    on_kind(r, super::entity_data::attach);
    on_kind(r, |r, kind| {
        if let Err(e) = r.block_entity_part(kind, KineticEntity) {
            crate::create_log!("[create] the kinetic block entity's part was refused: {e:?}");
        }
    });
    super::transmission::register(r);
    super::pick::register(r);
    super::templates::register(r);
    super::sequencer::register(r);
}

impl Subsystem for Kinetics {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        register_kinetics(r);
    }

    fn client_message(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        player: crate::platform::PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        super::sequencer::client_message(host, player, channel, data)
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        super::sequencer::server_message(host, channel, data)
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        super::sequencer::client_tick(host);
    }

    fn client_reset(&self) {
        super::sequencer::client_reset();
    }

    fn screen_render_post(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ScreenRenderPostEvent<'_>,
    ) {
        super::sequencer::screen_render_post(host, event);
    }

    fn screen_mouse_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ScreenMouseButtonPressedPreEvent<'_>,
    ) -> crate::platform::Flow {
        super::sequencer::screen_mouse_pressed(host, event)
    }

    fn screen_mouse_scrolled(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ScreenMouseScrolledPreEvent<'_>,
    ) -> crate::platform::Flow {
        super::sequencer::screen_mouse_scrolled(host, event)
    }

    fn screen_closing(&self, host: &dyn ClientHost, screen: &crate::platform::ScreenView<'_>) {
        super::sequencer::screen_closing(host, screen);
    }

    fn wrench_used(
        &self,
        lv: &mut ServerLevel<'_>,
        _player: crate::platform::PlayerRef,
        pos: [i32; 3],
        block: Block,
        clicked: Dir,
        _point: [f64; 3],
        sneaking: bool,
    ) -> bool {
        super::transmission::wrench_used(lv, pos, block, clicked, sneaking)
    }

    /// The `motors` an older version kept in the column.
    fn chunk_load(&self, lv: &mut ServerLevel<'_>, chunk: [i32; 2], data: &Compound) {
        let saved = settings_from_nbt(data);
        let dim = lv.dim;
        with_world(|w| {
            w.column_loaded(dim, chunk[0], chunk[1]);
            w.load_settings(dim, saved.into_iter());
        });
    }

    /// `ScrollValueBehaviour.write` of a creative motor's or speed controller's speed.
    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut super::entity_data::Entities,
    ) {
        let settings =
            with_world(|w| w.column_settings(lv.dim, chunk[0], chunk[1])).unwrap_or_default();
        for (pos, rpm) in settings {
            out.entry(pos)
                .or_default()
                .insert(SCROLL_VALUE.into(), Tag::Int(rpm));
        }
    }

    /// `ScrollValueBehaviour.read`.
    fn load_entity(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
        if !has_speed_setting(block) {
            return;
        }
        if let Some(Tag::Int(rpm)) = tag.get(&SCROLL_VALUE.into()) {
            let dim = lv.dim;
            // A creative motor or speed controller already placed turns to it at once.
            with_world(|w| w.read_motor_setting(dim, pos, *rpm));
        }
    }

    fn saved_keys(&self, block: Block) -> &'static [&'static str] {
        if has_speed_setting(block) {
            &[SCROLL_VALUE]
        } else {
            &[]
        }
    }

    fn chunk_unload(&self, dim: usize, chunk: [i32; 2]) {
        with_world(|w| w.column_unloaded(dim, chunk[0], chunk[1]));
    }

    fn entity_gone(&self, dim: usize, pos: [i32; 3]) {
        with_world(|w| w.copy_gone(dim, pos));
    }

    /// A creative motor's or speed controller's speed (`ScrollValue`) rides with it.
    fn carry_out(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], _b: Block, out: &mut Compound) {
        if let Some(rpm) = with_world(|w| w.take_motor_setting(lv.dim, pos)).flatten() {
            out.insert(CARRIED_SPEED.into(), Tag::Int(rpm));
        }
    }

    fn carry_saved(
        &self,
        _host: &dyn crate::platform::Host,
        _state: crate::platform::BlockState,
        block: Block,
        own: &Compound,
        out: &mut Compound,
    ) {
        if has_speed_setting(block)
            && let Some(Tag::Int(rpm)) = own.get(&SCROLL_VALUE.into())
        {
            out.insert(CARRIED_SPEED.into(), Tag::Int(*rpm));
        }
    }

    fn carry_in(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        _b: Block,
        data: &Compound,
        _turn: create_engine::contraption::Transform,
    ) {
        if let Some(Tag::Int(rpm)) = data.get(&CARRIED_SPEED.into()) {
            let dim = lv.dim;
            with_world(|w| w.read_motor_setting(dim, pos, *rpm));
        }
    }

    fn block_changed(
        &self,
        dim: usize,
        pos: [i32; 3],
        old: u32,
        new: u32,
        flags: crate::platform::BlockUpdateFlags,
    ) {
        let taken = written_now(dim, pos, old) == Some(new);
        if WRITTEN_NOW.with_borrow(|m| m.get(&(dim, pos)).is_some_and(|(first, _)| *first == old)) {
            forget_written(dim, pos);
        }
        if !taken
            && super::keeps_contents(old, new, flags)
            && !flags.contains(crate::platform::BlockUpdateFlags::INVISIBLE)
            && !flags.contains(crate::platform::BlockUpdateFlags::SUPPRESS_DROPS)
            && with_world(|w| w.table.get(old).map(|(b, _)| b)).flatten()
                == Some(Block::TrackStation)
        {
            super::trains::conductor::slot_cleared(dim, pos);
        }
        let watched = with_world(|w| {
            if !taken {
                let known_shape = flags.contains(crate::platform::BlockUpdateFlags::KNOWN_SHAPE);
                if super::keeps_contents(old, new, flags)
                    && flags.contains(crate::platform::BlockUpdateFlags::INVISIBLE)
                {
                    w.structure_clears(dim, pos);
                } else if super::keeps_contents(old, new, flags) {
                    let drops = !flags.contains(crate::platform::BlockUpdateFlags::SUPPRESS_DROPS);
                    if !drops {
                        w.moved_away(dim, pos);
                    }
                    w.clear_content(dim, pos, drops);
                } else {
                    // `/clone` sets its blocks with flags that ask for the removal's side
                    // effects, and none come. Where they do, they take it (`spill_removed`).
                    w.deployer_leaves(dim, pos);
                }
                apply_change(w, dim, pos, old, new, known_shape);
            }
            [old, new].iter().any(|&s| {
                matches!(
                    w.table.get(s).map(|(b, _)| b),
                    Some(Block::LargeCogwheel | Block::RotationSpeedController)
                )
            })
        });
        if watched == Some(true) {
            BRACKETS.with_borrow_mut(|b| {
                b.push((dim, pos));
                if let Some(below) = checked_add(pos, [0, -1, 0]) {
                    b.push((dim, below));
                }
            });
        }
    }

    fn neighbor_changed(&self, dim: usize, pos: [i32; 3], state: u32) {
        with_world(|w| w.neighbor_changed(dim, pos, state));
    }

    /// Before the rest of the level tick: forwarders, cranks and valves
    /// turning down, water wheels, split shafts following redstone, chain drives and sequenced
    /// gearshifts. The solve is `Solve`'s, later.
    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        own_types(lv);
        super::addon_parts::discover_forwarders(lv);
        tick_inputs(lv);
    }
}

/// `BlockEntity.loadWithComponents` of the Create block entity of `state` at `pos` from its
/// saved `data`, into the engine: the Create block there. One placed with data copied from
/// elsewhere reads no speed, source, network, belt chain (`wasMoved`) or engine, and what the
/// copied data shows of them is written again.
pub(crate) fn read_entity(
    w: &mut create_engine::world::CreateWorld,
    dim: usize,
    pos: [i32; 3],
    state: u32,
    data: &Compound,
) -> Option<Block> {
    super::entity_data::told_of(dim, pos);
    let moved = w.take_moved(dim, pos);
    w.block_loaded(dim, pos, state);
    // `WaterWheelBlockEntity.read` and `PoweredShaftBlockEntity.read`: the fields are
    // the entity's before its first tick, so its part turns as it did when saved.
    if let Some(Tag::Compound(wheel)) = data.get(&WHEEL.into())
        && let Some(Tag::Int(flow)) = wheel.get(&"FlowScore".into())
    {
        w.restore_wheel_flow(dim, pos, *flow);
    }
    if !moved && let Some(Tag::Compound(engine)) = data.get(&ENGINE.into()) {
        w.restore_shaft_steam(dim, pos, engine_from_nbt(engine));
    }
    let signal = match data.get(&"Signal".into()) {
        Some(Tag::Int(signal)) => *signal,
        _ => 0,
    };
    w.restore_chain_signal(dim, pos, signal);
    // BeltBlockEntity.read restores Controller/Index/Length before initialize.
    // Register the saved kinetic part before asking restore_state to read it.
    let segment = match data.get(&BELT_STATE.into()) {
        Some(Tag::Compound(belt)) => belt_segment_from_nbt(belt),
        _ => None,
    };
    w.belt_record_read(dim, pos, segment);
    if !moved && let Some(segment) = segment {
        w.restore_belt_segment(dim, pos, segment);
    }
    if let Some(Tag::Compound(depot)) = data.get(&"DepotState".into()) {
        w.restore_depot(dim, pos, super::logistics::depot::saved_from_nbt(depot));
    }
    if let Some(Tag::Compound(handle)) = data.get(&"HandleState".into()) {
        w.restore_handle(dim, pos, handle_from_nbt(handle));
    }
    if let Some(Tag::Compound(pointer)) = data.get(&"Pointer".into()) {
        w.restore_valve_pointer(dim, pos, valve_pointer_from_nbt(pointer));
    }
    if moved {
        if data.keys().any(|k| network_key(&k.to_string_lossy())) {
            republish(w, dim, pos);
        }
        return w.block_at(dim, pos);
    }
    let saved = match data.get(&SAVED_KINETICS.into()) {
        Some(Tag::Compound(saved)) => Some(saved_kinetics_from_nbt(saved, pos)),
        _ => None,
    };
    match saved {
        Some(SavedKinetics::State(saved)) => {
            w.restore_kinetic_state(dim, pos, saved);
        }
        Some(SavedKinetics::TwoParts) => {
            crate::create_log!(
                "[create] {pos:?} was saved as two kinetic parts, which Create's one \
                     kinetic block entity cannot hold: its rotation is rebuilt from its \
                     network instead"
            );
            w.dims[dim].kinetics.loading_save_without_kinetic_state(pos);
        }
        Some(SavedKinetics::Empty) => {}
        // Previous builds persisted drawing state but no kinetic snapshot.
        None if loading_legacy_save(data) => {
            w.dims[dim].kinetics.loading_save_without_kinetic_state(pos)
        }
        None => {}
    }
    w.block_at(dim, pos)
}

/// The kinetic solve, after every tick that may change what turns: `w.tick` and its events.
pub struct Solve;

impl Subsystem for Solve {
    /// The save hook: the kinetic fields and a handle's state as the engine holds them now, which
    /// the solve and the handles' journal may have changed since publication.
    fn live_fields(
        &self,
        dim: usize,
        _now: i64,
        pos: [i32; 3],
        _block: Block,
        fields: &mut Compound,
    ) {
        for (key, value) in saved_fields(dim, pos) {
            fields.insert(key.into(), value);
        }
        if let Some(saved) = with_world(|w| w.saved_handle(dim, pos)).flatten() {
            fields.insert("HandleState".into(), Tag::Compound(handle_to_nbt(saved)));
        }
    }

    fn write_entities(&self, lv: &mut ServerLevel<'_>) {
        publish_saved(lv);
        let positions = with_world(|w| w.sequencer_positions(lv.dim)).unwrap_or_default();
        for pos in positions {
            super::sequencer::save_run(lv, pos);
        }
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        tick_solve(lv);
    }
}

fn has_speed_setting(block: Block) -> bool {
    matches!(block, Block::CreativeMotor | Block::RotationSpeedController)
}

/// The settings an older version saved with a column: `motors` holds x, y, z and speed for each
/// creative motor.
/// An array that is not whole entries is damaged: none of it is read, since its entries would
/// be misaligned.
fn settings_from_nbt(data: &Compound) -> Vec<([i32; 3], i32)> {
    let Some(Tag::IntArray(v)) = data.get(&"motors".into()) else {
        return Vec::new();
    };
    let Some(entries) = crate::glue::records::<4, _>(v) else {
        crate::create_log!(
            "[create] a column's `motors` ends in a partial entry: its speeds were not read"
        );
        return Vec::new();
    };
    entries
        .iter()
        .map(|&[x, y, z, rpm]| ([x, y, z], rpm))
        .collect()
}

/// Identifies this port's old persisted format, never a newly placed empty entity.
fn loading_legacy_save(data: &Compound) -> bool {
    !data.contains_key(&SAVED_KINETICS.into())
        && (data.contains_key(&SPEEDS.into()) || data.contains_key(&THEORY.into()))
}

/// FluidValveBlockEntity.write/read delegates Pointer to LerpedFloat's three float fields.
fn valve_pointer_to_nbt(pointer: create_engine::fluids::Pointer) -> Compound {
    Compound::from([
        ("Value".into(), Tag::Float(pointer.value.to_bits())),
        ("Target".into(), Tag::Float(pointer.target.to_bits())),
        ("Speed".into(), Tag::Float(pointer.speed.to_bits())),
    ])
}
fn valve_pointer_from_nbt(data: &Compound) -> create_engine::fluids::Pointer {
    let float = |key: &str| match data.get(&key.into()) {
        Some(Tag::Float(bits)) => finite_f32(f32::from_bits(*bits)),
        _ => 0.0,
    };
    create_engine::fluids::Pointer {
        value: float("Value"),
        target: float("Target"),
        speed: float("Speed"),
    }
}

/// Java hand crank / valve use data, independent of the kinetic ports.
fn handle_to_nbt(h: create_engine::valve::SavedHandle) -> Compound {
    Compound::from([
        ("InUse".into(), Tag::Int(i32::from(h.in_use))),
        ("Backwards".into(), Tag::Byte(i8::from(h.backwards))),
        ("ScrollValue".into(), Tag::Int(h.angle)),
        (
            "TotalUseTicks".into(),
            Tag::Int(i32::from(h.total_use_ticks)),
        ),
        ("StartAngle".into(), Tag::Int(h.start_angle)),
        ("TargetAngle".into(), Tag::Int(h.target_angle)),
    ])
}
fn handle_from_nbt(data: &Compound) -> create_engine::valve::SavedHandle {
    let int = |key: &str| match data.get(&key.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    };
    create_engine::valve::SavedHandle {
        in_use: int("InUse").clamp(0, 255) as u8,
        backwards: matches!(data.get(&"Backwards".into()), Some(Tag::Byte(v)) if *v != 0),
        angle: int("ScrollValue"),
        total_use_ticks: int("TotalUseTicks").clamp(0, 255) as u8,
        start_angle: int("StartAngle"),
        target_angle: int("TargetAngle"),
    }
}

/// `PoweredShaftBlockEntity.read`: a direction that is not an `i8` is damaged and reads as the
/// constructor's.
fn engine_from_nbt(data: &Compound) -> create_engine::steam::Output {
    let direction = match data.get(&"Direction".into()) {
        Some(Tag::Int(v)) => i8::try_from(*v).unwrap_or(1),
        _ => 1,
    };
    let efficiency = match data.get(&"EnginePower".into()) {
        Some(Tag::Float(bits)) => finite_f32(f32::from_bits(*bits)),
        _ => 0.0,
    };
    create_engine::steam::Output {
        direction,
        efficiency,
    }
}

/// `BeltBlockEntity.read`'s `Controller`, `Index` and `Length`; none unless the three are there
/// and the index is inside the length.
pub(crate) fn belt_segment_from_nbt(data: &Compound) -> Option<create_engine::belt::SavedSegment> {
    let (Some(Tag::IntArray(c)), Some(Tag::Int(index)), Some(Tag::Int(length))) = (
        data.get(&"Controller".into()),
        data.get(&"Index".into()),
        data.get(&"Length".into()),
    ) else {
        return None;
    };
    let &[x, y, z] = c.as_slice() else {
        return None;
    };
    if !(0..*length).contains(index) {
        return None;
    }
    Some(create_engine::belt::SavedSegment {
        controller: [x, y, z],
        index: *index,
        length: *length,
    })
}

/// The face a source turns the block from, in an update tag; none for a value that is no face.
pub(crate) fn source_face(nbt: &Compound) -> Option<Dir> {
    let Some(Tag::Int(n)) = nbt.get(&SOURCE_FACE.into()) else {
        return None;
    };
    Dir::from_index(*n)
}

/// KineticBlockEntity.write's server fields.
fn saved_to_nbt(saved: SavedKineticState) -> Compound {
    let mut out = Compound::from([
        ("Speed".into(), Tag::Float(saved.speed.to_bits())),
        (
            "NeedsSpeedUpdate".into(),
            Tag::Byte(i8::from(saved.needs_speed_update)),
        ),
    ]);
    if let Some(source) = saved.source {
        out.insert("Source".into(), Tag::IntArray(source.to_vec()));
    }
    if let Some(through) = saved.through {
        let at = through.map_or(Vec::new(), |p| p.to_vec());
        out.insert("Through".into(), Tag::IntArray(at));
    }
    if let Some(n) = saved.network {
        out.insert(
            "Network".into(),
            Tag::Compound(Compound::from([
                ("Id".into(), Tag::Long(n.id)),
                ("Stress".into(), Tag::Float(n.stress.to_bits())),
                ("Capacity".into(), Tag::Float(n.capacity.to_bits())),
                ("Size".into(), Tag::Int(n.size as i32)),
                ("AddedStress".into(), Tag::Float(n.added_stress.to_bits())),
                (
                    "AddedCapacity".into(),
                    Tag::Float(n.added_capacity.to_bits()),
                ),
            ])),
        );
    }
    if let Some((context, relative)) = saved.sequence {
        out.insert(
            "Sequence".into(),
            Tag::Compound(Compound::from([
                ("Distance".into(), Tag::Byte(i8::from(context.distance))),
                ("Value".into(), Tag::Float(context.value.to_bits())),
                ("Run".into(), Tag::Long(i64::from(context.run))),
                ("RelativeValue".into(), Tag::Float(relative.to_bits())),
            ])),
        );
    }
    out
}
/// KineticBlockEntity.read; no saved data means a freshly placed entity or an older save.
fn saved_from_nbt(data: &Compound) -> Option<SavedKineticState> {
    fn float(c: &Compound, k: &str) -> f32 {
        match c.get(&k.into()) {
            Some(Tag::Float(v)) => finite_f32(f32::from_bits(*v)),
            _ => 0.0,
        }
    }
    fn int(c: &Compound, k: &str) -> i32 {
        match c.get(&k.into()) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        }
    }
    let Some(Tag::Float(speed)) = data.get(&"Speed".into()) else {
        return None;
    };
    let source = match data.get(&"Source".into()) {
        Some(Tag::IntArray(p)) if p.len() == 3 => Some([p[0], p[1], p[2]]),
        _ => None,
    };
    let through = match data.get(&"Through".into()) {
        Some(Tag::IntArray(p)) => Some(p.as_slice().try_into().ok()),
        _ => None,
    };
    let network = match data.get(&"Network".into()) {
        Some(Tag::Compound(n)) => match n.get(&"Id".into()) {
            Some(Tag::Long(id)) => Some(SavedNetwork {
                id: *id,
                stress: float(n, "Stress").max(0.0),
                capacity: float(n, "Capacity").max(0.0),
                size: int(n, "Size").max(0) as u32,
                added_stress: float(n, "AddedStress").max(0.0),
                added_capacity: float(n, "AddedCapacity").max(0.0),
            }),
            _ => None,
        },
        _ => None,
    };
    // A run count a `u32` cannot hold is damaged: the sequence is not restored.
    let sequence = match data.get(&"Sequence".into()) {
        Some(Tag::Compound(c)) => {
            let run = match c.get(&"Run".into()) {
                Some(Tag::Long(v)) => u32::try_from(*v).ok(),
                _ => Some(0),
            };
            run.map(|run| {
                let context = Context {
                    distance: matches!(c.get(&"Distance".into()), Some(Tag::Byte(1))),
                    value: float(c, "Value"),
                    run,
                };
                (context, float(c, "RelativeValue"))
            })
        }
        _ => None,
    };
    Some(SavedKineticState {
        speed: finite_f32(f32::from_bits(*speed)),
        source,
        network,
        sequence,
        needs_speed_update: matches!(data.get(&"NeedsSpeedUpdate".into()), Some(Tag::Byte(1))),
        through,
    })
}

/// Whether the one part of the block entity at `pos` turns in its saved `data`.
pub(crate) fn saved_turning(data: &Compound, pos: [i32; 3]) -> bool {
    let Some(Tag::Compound(saved)) = data.get(&SAVED_KINETICS.into()) else {
        return false;
    };
    matches!(saved_kinetics_from_nbt(saved, pos), SavedKinetics::State(s) if s.speed != 0.0)
}

/// The keys Create's networks write into a block entity's data, its own or another mod's part's,
/// which mean nothing in another place.
pub(crate) fn network_key(k: &str) -> bool {
    [
        SPEEDS,
        THEORY,
        OVER,
        SAVED_KINETICS,
        SOURCE_FACE,
        ADDON_PART,
        super::sources::GENERATED,
    ]
    .contains(&k)
}

/// `KineticState` keeps the entity's fields under `"0"`, the key every build since the
/// compound was introduced reads.
const SAVED_ENTITY: &str = "0";

/// The block entity's `KineticState` compound.
pub(super) fn saved_kinetics_to_nbt(saved: SavedKineticState) -> Compound {
    Compound::from([(SAVED_ENTITY.into(), Tag::Compound(saved_to_nbt(saved)))])
}

/// What a block entity's `KineticState` restores.
#[derive(Debug, PartialEq)]
enum SavedKinetics {
    State(SavedKineticState),
    /// Saved by a build that split a shaft into two parts at one position: a second part
    /// (`"1"`), or a part sourced from its own position's other half. The one entity Create has
    /// there cannot take either half's figures, so the part loads as a save without kinetic
    /// state and its network rebuilds it.
    TwoParts,
    Empty,
}

/// `KineticState` as any build wrote it. `SourcePort`, the half of the source position that
/// those builds also wrote, is not read: a source is its position's one entity.
fn saved_kinetics_from_nbt(data: &Compound, pos: [i32; 3]) -> SavedKinetics {
    if data.contains_key(&"1".into()) {
        return SavedKinetics::TwoParts;
    }
    match data.get(&SAVED_ENTITY.into()) {
        Some(Tag::Compound(entity)) => match saved_from_nbt(entity) {
            Some(saved) if saved.source == Some(pos) => SavedKinetics::TwoParts,
            Some(saved) => SavedKinetics::State(saved),
            None => SavedKinetics::Empty,
        },
        _ => SavedKinetics::Empty,
    }
}

/// `KineticBlockEntity.read` of the kinetic state another mod's block entity holds (`data`, its
/// block entity's data, where Create's publication wrote it): the part at `pos`, just set, turns
/// as it did when saved, or stands still when it was placed with copied data (`wasMoved`).
pub(crate) fn restore_addon_state(
    w: &mut create_engine::world::CreateWorld,
    dim: usize,
    pos: [i32; 3],
    data: &Compound,
) {
    if w.take_moved(dim, pos) {
        republish(w, dim, pos);
        return;
    }
    let Some(Tag::Compound(saved)) = data.get(&SAVED_KINETICS.into()) else {
        return;
    };
    match saved_kinetics_from_nbt(saved, pos) {
        SavedKinetics::State(saved) => {
            if w.restore_kinetic_state(dim, pos, saved) {
                let part = match data.get(&ADDON_PART.into()) {
                    Some(Tag::Compound(part)) => addon_part_from_nbt(part),
                    _ => None,
                };
                w.dims[dim].kinetics.restore_addon_part(pos, part);
                // Its block entity is another mod's: other data it loads isn't told here.
                w.data_given(dim, pos);
            }
        }
        SavedKinetics::TwoParts => w.dims[dim].kinetics.loading_save_without_kinetic_state(pos),
        SavedKinetics::Empty => {}
    }
}

/// Another mod's part as its block entity saves it (`create:part`): its shape and figures.
fn addon_part_to_nbt(part: create_engine::kinetics::Part) -> Compound {
    use create_engine::kinetics::{Cog, ShaftRotation as R};
    let float = |v: f32| Tag::Float(v.to_bits());
    let (rotation, split) = match part.rotation {
        R::Straight => (0, 1.0),
        R::Gearbox => (1, 1.0),
        R::Split(m) => (2, m),
        // The face table is saved below as its 36 ratios' bits.
        R::Faces(_) => (3, 1.0),
    };
    let mut nbt = Compound::from([
        ("Axis".into(), Tag::Byte(part.axis as i8)),
        ("Shafts".into(), Tag::Byte(part.shafts as i8)),
        ("Rotation".into(), Tag::Byte(rotation)),
        ("Split".into(), float(split)),
        (
            "Cog".into(),
            Tag::Byte(match part.cog {
                Cog::None => 0,
                Cog::Small => 1,
                Cog::Large => 2,
            }),
        ),
        ("Generated".into(), float(part.generated)),
        ("Capacity".into(), float(part.capacity)),
        ("Impact".into(), float(part.impact)),
    ]);
    if let R::Faces(ratios) = part.rotation {
        let bits = ratios
            .into_iter()
            .flatten()
            .map(|v| v.to_bits() as i32)
            .collect();
        nbt.insert("Faces".into(), Tag::IntArray(bits));
    }
    if let Some(chain) = part.chain {
        nbt.insert("ChainAxis".into(), Tag::Byte(chain.along as i8));
        nbt.insert("ChainPositive".into(), Tag::Byte(chain.positive as i8));
        nbt.insert("ChainNegative".into(), Tag::Byte(chain.negative as i8));
        nbt.insert("ChainModifier".into(), float(chain.modifier));
    }
    if part.context == create_engine::kinetics::SequenceContextSource::Owned {
        nbt.insert("OwnSequence".into(), Tag::Byte(1));
    }
    nbt
}

/// [`addon_part_to_nbt`]'s part, or `None` for one it didn't write: a value out of range, or a
/// figure that isn't finite or is past [`crate::api::kinetics::FIGURE_LIMIT`].
fn addon_part_from_nbt(nbt: &Compound) -> Option<create_engine::kinetics::Part> {
    use create_engine::kinetics::{Cog, Part, SequenceContextSource, ShaftRotation as R};
    let byte = |k: &str| match nbt.get(&k.into()) {
        Some(Tag::Byte(v)) => Some(*v),
        _ => None,
    };
    let float = |k: &str| match nbt.get(&k.into()) {
        Some(Tag::Float(v)) => Some(f32::from_bits(*v))
            .filter(|v| v.is_finite() && v.abs() <= crate::api::kinetics::FIGURE_LIMIT),
        _ => None,
    };
    let axis = match byte("Axis")? {
        0 => Axis::X,
        1 => Axis::Y,
        2 => Axis::Z,
        _ => return None,
    };
    let rotation = match byte("Rotation")? {
        0 => R::Straight,
        1 => R::Gearbox,
        2 => R::Split(float("Split")?),
        3 => {
            let Some(Tag::IntArray(bits)) = nbt.get(&"Faces".into()) else {
                return None;
            };
            if bits.len() != 36 {
                return None;
            }
            let mut ratios = [[0.0; 6]; 6];
            for (entry, bits) in ratios.iter_mut().flatten().zip(bits) {
                let v = f32::from_bits(*bits as u32);
                if !v.is_finite() || v.abs() > crate::api::kinetics::FIGURE_LIMIT {
                    return None;
                }
                *entry = v;
            }
            R::Faces(ratios)
        }
        _ => return None,
    };
    // No `ChainAxis` is no chain; one that isn't a byte, isn't an axis, or is the part's own axis
    // (`ChainDriveBlock.getConnectionAxis` never is) is a broken save, and the part is refused.
    let chain = match nbt.get(&"ChainAxis".into()) {
        None => None,
        Some(Tag::Byte(along)) => Some(create_engine::kinetics::Chain {
            along: match along {
                0 if axis != Axis::X => Axis::X,
                1 if axis != Axis::Y => Axis::Y,
                2 if axis != Axis::Z => Axis::Z,
                _ => return None,
            },
            positive: byte("ChainPositive")? != 0,
            negative: byte("ChainNegative")? != 0,
            modifier: float("ChainModifier").filter(|m| *m > 0.0)?,
        }),
        Some(_) => return None,
    };
    let cog = match byte("Cog")? {
        0 => Cog::None,
        1 => Cog::Small,
        2 => Cog::Large,
        _ => return None,
    };
    let shafts = byte("Shafts")? as u8;
    if shafts >= 1 << 6 {
        return None;
    }
    Some(Part {
        shafts,
        rotation,
        cog,
        chain,
        generated: float("Generated")?,
        capacity: float("Capacity")?.max(0.0),
        impact: float("Impact")?.max(0.0),
        context: match byte("OwnSequence") {
            Some(1) => SequenceContextSource::Owned,
            _ => SequenceContextSource::Inherited,
        },
        ..Part::shaft(axis)
    })
}

/// `KineticBlockEntity.write` of another mod's block entity at `pos` of level `dim`, at its save:
/// Create's keys as the engine holds them now, over whatever the block entity's own data kept of
/// them, so a mod that rewrote its data loads its part as it was. When there is no part at `pos`,
/// any stale `KineticState`, `create:part` and `Gen` are dropped so a later load doesn't restore
/// an old network snapshot.
pub(crate) fn write_addon_fields(dim: usize, pos: [i32; 3], tag: &mut Compound) {
    let Some(state) = with_world(|w| {
        let k = &w.dims.get(dim)?.kinetics;
        Some(match (k.speed(pos), k.theoretical(pos), k.part(pos)) {
            (Some(speed), Some(first), Some(part)) => Some((speed, first, part)),
            _ => None,
        })
    })
    .flatten() else {
        return;
    };
    let Some((speed, first, part)) = state else {
        tag.remove(&SAVED_KINETICS.into());
        tag.remove(&ADDON_PART.into());
        tag.remove(&super::sources::GENERATED.into());
        return;
    };
    tag.insert(ADDON_PART.into(), Tag::Compound(addon_part_to_nbt(part)));
    tag.extend(
        saved_fields(dim, pos)
            .into_iter()
            .map(|(k, v)| (k.into(), v)),
    );
    tag.extend(speed_fields(dim, pos, [speed, 0.0], Some(first)));
    if part.generated != 0.0 || part.capacity != 0.0 {
        tag.insert(
            super::sources::GENERATED.into(),
            Tag::Float(part.generated.to_bits()),
        );
    } else {
        tag.remove(&super::sources::GENERATED.into());
    }
}

/// The block entities that came into a level, each with what it holds.
type Came = HashMap<[i32; 3], (BlockEntityRef, Compound)>;

thread_local! {
    /// Those that came since their level's last publication, by level: what the engine gives back
    /// as it read it is not written to them again.
    static CAME: std::cell::RefCell<Vec<Came>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Parts whose keys are written again at their level's next publication.
    static REPUBLISH: std::cell::RefCell<Vec<(usize, [i32; 3])>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Writes the kinetic keys of the block entity at `pos` again at the level's next publication,
/// whatever another mod or copied data made of them.
pub(crate) fn republish(w: &mut create_engine::world::CreateWorld, dim: usize, pos: [i32; 3]) {
    w.data_given(dim, pos);
    w.dims[dim].kinetics.mark_saved_changed(pos);
    REPUBLISH.with_borrow_mut(|r| r.push((dim, pos)));
}

/// `GearshiftBlock.neighborChanged` and `ClutchBlock.neighborChanged` at the neighbour change:
/// the engine detaches and takes the new state, which is written here as Java's `setBlock` does.
pub(crate) fn transmission_neighbor_changed(
    level: &mut dyn crate::platform::LevelWriteHost,
    dim: usize,
    pos: [i32; 3],
    state: u32,
) {
    if with_world(|w| w.is_transmission(state)) != Some(true) {
        return;
    }
    let Some(signal) = level.has_neighbor_signal(pos) else {
        return;
    };
    let Some(write) = with_world(|w| w.transmission_neighbor_changed(dim, pos, signal)).flatten()
    else {
        return;
    };
    let value = if signal { "true" } else { "false" };
    let flags = if write.known_shape {
        super::server::UPDATE_CLIENTS | crate::platform::BlockUpdateFlags::KNOWN_SHAPE
    } else {
        super::server::UPDATE_CLIENTS
    };
    level.set_block_property(pos, "powered", value, flags);
}

/// The level's block-tick phase, before its own block ticks: the transmissions' scheduled
/// re-attach (`GearshiftBlock.tick`, `EXTREMELY_HIGH`), so it runs before any base tick, and
/// the effects of what was detached since the last tick.
pub(crate) fn block_ticks(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    refresh_sequencer_signals(lv);
    let mut scheduled = Vec::new();
    with_world(|w| w.reattach_scheduled_transmissions(dim, &mut scheduled));
    apply_events(lv, scheduled);
    with_world(|w| w.flush_kinetic_callbacks(dim));
    apply_sequencer_writes(lv);
}

/// What feeds a level's solve: blocks following redstone, cranks and valves turning down,
/// water wheels' flow, chain drives' places and sequenced gearshifts.
fn tick_inputs(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    refresh_sequencer_signals(lv);
    for pos in with_world(|w| w.take_redstone(dim)).unwrap_or_default() {
        let state = lv.block(pos);
        let Some(was) = with_world(|w| w.powered(state)).flatten() else {
            continue;
        };
        // `GantryShaftBlock.neighborChanged`: a signal powers its whole line, and the line
        // stays powered while any shaft in it has one.
        if lv.info(pos).is_some_and(|(b, _)| b == Block::GantryShaft) {
            power_gantry_line(lv, pos);
            continue;
        }
        let reads_signal = with_world(|w| w.reads_signal(state)) == Some(true);
        let now = lv.has_neighbor_signal(pos);
        if now != was {
            let value = if now { "true" } else { "false" };
            // The block now has the other value, so a write that changes nothing was refused.
            let written = if reads_signal {
                lv.block_state(pos)
                    .and_then(|s| s.with(&lv.host.block_states(), "powered", value).ok())
                    .is_some_and(|next| {
                        lv.set_state(
                            pos,
                            next,
                            super::server::UPDATE_CLIENTS
                                | crate::platform::BlockUpdateFlags::KNOWN_SHAPE,
                        )
                    })
            } else {
                lv.set_property(pos, "powered", value, super::server::UPDATE_CLIENTS)
            };
            if !written {
                crate::create_log!("[create] the powered state of {pos:?} was not written");
            }
        }
        // `ChainGearshiftBlockEntity.neighbourChanged`: the signal's strength sets its chain.
        if reads_signal {
            let signal = lv.best_neighbor_signal(pos);
            with_world(|w| w.set_chain_signal(dim, pos, signal));
        }
    }
    with_world(|w| w.flush_kinetic_callbacks(dim));
    apply_sequencer_writes(lv);
    with_world(|w| w.tick_cranks(dim));
    // Water wheels whose block tick came: placed, or their surroundings changed.
    for (pos, axis, large) in with_world(|w| w.take_wheel_checks(dim)).unwrap_or_default() {
        super::sources::waterwheels::determine_flow(lv, pos, axis, large);
    }
    apply_chain_shapes(lv);
    tick_sequencers(lv);
    tick_brackets(lv);
}

/// `GantryShaftBlock.neighborChanged`: the signal at `pos` sets the power of every shaft in its
/// line, and clears it only when no shaft in the line has a signal.
fn power_gantry_line(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some(facing) = lv
        .info(pos)
        .filter(|(b, _)| *b == Block::GantryShaft)
        .and_then(|(_, i)| i.facing)
    else {
        return;
    };
    let (line, powered) = create_engine::gantry::line_power(
        pos,
        facing,
        |p| {
            let (b, i) = lv.info(p)?;
            (b == Block::GantryShaft).then_some((i.facing?, i.powered))
        },
        |p| lv.has_neighbor_signal(p),
    );
    let value = if powered { "true" } else { "false" };
    for p in line {
        if lv.info(p).is_some_and(|(_, i)| i.powered == powered) {
            continue;
        }
        if !lv.set_property(p, "powered", value, super::server::UPDATE_CLIENTS) {
            crate::create_log!("[create] the gantry shaft's power at {p:?} was not written");
        }
    }
}

/// The chain drives beside another mod's part that changed take their place in its chain. A
/// block change shapes them itself ([`super::chain_drives`]).
fn apply_chain_shapes(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    for (pos, drive) in with_world(|w| w.take_chain_shapes(dim)).unwrap_or_default() {
        let facts = lv.host.block_states();
        let next = lv.block_state(pos).and_then(|state| {
            super::chain_drives::with_shape(|s, k, v| s.with(&facts, k, v).ok(), state, drive)
        });
        if let Some(next) = next {
            lv.set_state(pos, next, super::server::update_all());
        }
    }
}

/// `SpeedControllerBlockEntity.updateBracket`: a controller under a large cog on a horizontal
/// axis (`isCogwheelPresent`) shows its bracket; its block entity's data tells its clients.
fn tick_brackets(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let due: Vec<[i32; 3]> = BRACKETS.with_borrow_mut(|b| {
        let (now, later): (Vec<_>, Vec<_>) = b.drain(..).partition(|(d, _)| *d == dim);
        *b = later;
        now.into_iter().map(|(_, p)| p).collect()
    });
    for pos in due {
        let Some(above) = checked_add(pos, [0, 1, 0]) else {
            continue;
        };
        let Some(bracket) = with_world(|w| {
            (w.block_at(dim, pos) == Some(Block::RotationSpeedController)).then(|| {
                w.state_at(dim, above)
                    .and_then(|s| w.table.get(s))
                    .is_some_and(|(b, i)| {
                        b == Block::LargeCogwheel && i.axis.is_some_and(|a| a != Axis::Y)
                    })
            })
        })
        .flatten() else {
            continue;
        };
        let Some(entity) = lv.host.block_entity(lv.level, pos) else {
            continue;
        };
        let shown = entity
            .data(&*lv.host)
            .is_some_and(|d| matches!(d.get(&BRACKET.into()), Some(Tag::Byte(1))));
        if shown != bracket {
            let data = Compound::from([(BRACKET.into(), Tag::Byte(i8::from(bracket)))]);
            let _ = entity.merge_data(&mut *lv.host, data);
        }
    }
}

/// Apply synchronous propagation effects before any interaction or tick publication.
pub(crate) fn drain_effects(lv: &mut ServerLevel<'_>) {
    apply_events(lv, Vec::new());
    apply_sequencer_writes(lv);
}

/// What the sequenced gearshifts' `run` and `onRedstoneUpdate` read of the level
/// (`hasNeighborSignal`), given to the engine before it may run them.
pub(super) fn refresh_sequencer_signals(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    for pos in with_world(|w| w.sequencer_positions(dim)).unwrap_or_default() {
        let signal = lv.has_neighbor_signal(pos);
        with_world(|w| w.set_sequencer_signal(dim, pos, signal));
    }
}

/// A level's solve: the network solved, the blocks Create breaks broken, and every changed
/// part's speed put in its block entity's data for its clients.
fn tick_solve(lv: &mut ServerLevel<'_>) {
    super::addon_parts::discover_forwarders(lv);
    let dim = lv.dim;
    refresh_sequencer_signals(lv);
    let mut events = Vec::new();
    let Some((writes, removed, unsaved)) = with_world(|w| {
        let (_, writes) = w.tick(dim, &mut events);
        (
            writes,
            w.dims[dim].kinetics.take_removed(),
            w.take_unsaved(dim),
        )
    }) else {
        return;
    };
    show_sequencer_states(lv, writes);
    for (cx, cz) in unsaved {
        persist::mark_unsaved(dim, [cx, cz]);
    }
    for pos in removed {
        set_speeds(lv, pos, None, Some((0.0, false)));
    }
    apply_events(lv, events);
    super::contraptions::actors::stop_turned(lv);
}

/// The breaks of a turn in the level's walk, destroyed before the next entity's turn.
pub(crate) fn apply_breaks(lv: &mut ServerLevel<'_>, events: Vec<Event>) {
    apply_events(lv, events);
}

/// World callbacks can enqueue more breaks.
fn apply_events(lv: &mut ServerLevel<'_>, mut events: Vec<Event>) {
    loop {
        for e in events {
            match e {
                // Create's `world.destroyBlock(pos, true)`: the block breaks with its drops.
                Event::Break { pos } => {
                    lv.destroy_block(pos, true);
                }
                Event::Speed {
                    pos,
                    speed,
                    overstressed,
                    theoretical,
                } => {
                    let mut speeds = current_speeds(lv, pos);
                    speeds[0] = speed;
                    // `SequencedGearshiftBlockEntity.getRotationSpeedModifier`: its output face
                    // turns at the running instruction's modifier times its speed.
                    if let Some(modifier) =
                        with_world(|w| w.sequencer_modifier(lv.dim, pos)).flatten()
                    {
                        speeds[1] = speed * modifier;
                    }
                    set_speeds(lv, pos, Some(speeds), Some((theoretical, overstressed)));
                    for s in super::SUBSYSTEMS {
                        s.speed_changed(lv, pos, speed);
                    }
                }
            }
        }
        events = with_world(|w| w.dims[lv.dim].kinetics.take_pending_events()).unwrap_or_default();
        if events.is_empty() {
            break;
        }
    }
}

/// Publish the engine saved-change journals without advancing simulation.
pub(in crate::glue) fn publish_saved(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let again: Vec<[i32; 3]> = REPUBLISH.with_borrow_mut(|r| {
        let (now, later): (Vec<_>, Vec<_>) = r.drain(..).partition(|(d, _)| *d == dim);
        *r = later;
        now.into_iter().map(|(_, p)| p).collect()
    });
    for pos in again {
        let now = with_world(|w| {
            let k = &w.dims[dim].kinetics;
            let (speed, first, part) = (k.speed(pos)?, k.theoretical(pos)?, k.part(pos)?);
            let output = speed * w.sequencer_modifier(dim, pos).unwrap_or(0.0);
            Some(([speed, output], first, part))
        });
        let entity = lv.host.block_entity(lv.level, pos);
        if states::any_alias() && !alias_entity_kept(lv, pos, entity) {
            continue;
        }
        if let Some(Some((speeds, first, part))) = now
            && let Some(entity) = entity
        {
            let mut data = speed_fields(dim, pos, speeds, Some(first));
            if part.generated != 0.0 || part.capacity != 0.0 {
                data.insert(
                    super::sources::GENERATED.into(),
                    Tag::Float(part.generated.to_bits()),
                );
            }
            let _ = entity.merge_data(&mut *lv.host, data);
        }
    }
    with_world(|w| w.flush_kinetic_callbacks(dim));
    let handles = with_world(|w| w.take_handle_changes(dim)).unwrap_or_default();
    for pos in handles {
        if let Some(saved) = with_world(|w| w.saved_handle(dim, pos)).flatten() {
            lv.write_entity_field(pos, "HandleState", handle_to_nbt(saved));
        }
    }
    let changed = with_world(|w| w.take_kinetic_changes(dim)).unwrap_or_default();
    let mut written = Vec::with_capacity(changed.len());
    for pos in changed {
        let entity = lv.host.block_entity(lv.level, pos);
        if states::any_alias() && !alias_entity_kept(lv, pos, entity) {
            continue;
        }
        let Some((entity, mut data)) = entity.and_then(|e| Some((e, e.data(&*lv.host)?))) else {
            continue;
        };
        for (key, value) in saved_fields(dim, pos) {
            data.insert(key.into(), value);
        }
        if entity.replace_data(&mut *lv.host, data).is_ok() {
            written.push(pos);
        }
    }
    with_world(|w| w.kinetic_written(dim, &written));
    CAME.with_borrow_mut(|c| {
        if let Some(c) = c.get_mut(dim) {
            *c = HashMap::new();
        }
    });
}

/// `f` of what the block entity `entity` at `pos` of level `dim` holds, if it came in since the
/// level's last publication and nothing of it changed.
fn with_came<R>(
    dim: usize,
    pos: [i32; 3],
    entity: BlockEntityRef,
    f: impl FnOnce(&Compound) -> R,
) -> Option<R> {
    CAME.with_borrow(|c| {
        let (came, data) = c.get(dim)?.get(&pos)?;
        (*came == entity).then(|| f(data))
    })
}

/// The world closed.
pub(crate) fn clear() {
    CAME.with_borrow_mut(Vec::clear);
    CREATES.take();
    UNMARKED.take();
}

/// The block entity at `pos` of level `dim` does not hold what it came with any more.
fn changed_since(dim: usize, pos: [i32; 3]) {
    CAME.with_borrow_mut(|c| c.get_mut(dim).and_then(|c| c.remove(&pos)));
}

/// `KineticBlockEntity.write` and its subclasses' of the block at `pos` of level `dim`, from the
/// engine's live state: the valve's `Pointer`, the ports' `KineticState` (a `Source` or
/// `Network` the entity no longer has is gone), a water wheel's `FlowScore`, a powered shaft's
/// engine and a chain drive's `Signal`. Nothing past `Pointer` while the block still waits for
/// its legacy load, which must not be overwritten with an invented empty state. Shared by
/// publication and the save hook.
fn saved_fields(dim: usize, pos: [i32; 3]) -> Vec<(&'static str, Tag)> {
    let mut fields = Vec::new();
    // One look at the world for every field.
    let Some((pointer, state, flow, steam, signal)) = with_world(|w| {
        let pointer = w.saved_valve_pointer(dim, pos);
        if w.dims[dim].kinetics.awaiting_legacy_load(pos) {
            return (pointer, None, None, None, None);
        }
        let block = w.block_at(dim, pos);
        let flow = matches!(block, Some(Block::WaterWheel | Block::LargeWaterWheel))
            .then(|| w.wheel_flow(dim, pos))
            .flatten();
        let steam = (block == Some(Block::PoweredShaft)).then(|| w.shaft_steam(dim, pos));
        (
            pointer,
            w.dims[dim].kinetics.saved_state(pos),
            flow,
            steam,
            w.saved_chain_signal(dim, pos),
        )
    }) else {
        return fields;
    };
    if let Some(pointer) = pointer {
        fields.push(("Pointer", Tag::Compound(valve_pointer_to_nbt(pointer))));
    }
    if let Some(state) = state {
        fields.push((SAVED_KINETICS, Tag::Compound(saved_kinetics_to_nbt(state))));
    }
    // `WaterWheelBlockEntity.write`: the flow score its first tick after a load reads back.
    if let Some(flow) = flow {
        let flow = Compound::from([("FlowScore".into(), Tag::Int(i32::from(flow)))]);
        fields.push((WHEEL, Tag::Compound(flow)));
    }
    // `PoweredShaftBlockEntity.write`: the engine it is powered by.
    if let Some(out) = steam {
        let engine = Compound::from([
            ("Direction".into(), Tag::Int(i32::from(out.direction))),
            ("EnginePower".into(), Tag::Float(out.efficiency.to_bits())),
        ]);
        fields.push((ENGINE, Tag::Compound(engine)));
    }
    if let Some(signal) = signal {
        fields.push(("Signal", Tag::Int(signal)));
    }
    fields
}

/// Sequenced gearshifts: those whose neighbour changed look at their power
/// (`SequencedGearshiftBlock.tick`). Instruction ticks run after the base kinetic tick in
/// `CreateWorld::tick`.
fn tick_sequencers(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    for (pos, running) in with_world(|w| w.take_sequencer_checks(dim)).unwrap_or_default() {
        let powered = lv.has_neighbor_signal(pos);
        with_world(|w| w.sequencer_redstone(dim, pos, powered, running));
    }
    apply_sequencer_writes(lv);
}

/// Show the states the engine's sequenced gearshifts set so far.
pub(super) fn apply_sequencer_writes(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let writes = with_world(|w| w.take_sequencer_writes(dim)).unwrap_or_default();
    show_sequencer_states(lv, writes);
}

/// The block-state writes of `SequencedGearshiftBlockEntity.run` and `onRedstoneUpdate`
/// (`UPDATE_ALL`), whose kinetic effect the engine already made: the level shows them and
/// tells the neighbours.
fn show_sequencer_states(lv: &mut ServerLevel<'_>, writes: Vec<([i32; 3], u8)>) {
    const STATES: [&str; 6] = ["0", "1", "2", "3", "4", "5"];
    for (pos, state) in writes {
        super::sequencer::save_run(lv, pos);
        lv.set_property(
            pos,
            "state",
            STATES[usize::from(state.min(5))],
            super::server::update_all(),
        );
    }
}

/// The speeds a block entity shows now.
fn current_speeds(lv: &ServerLevel<'_>, pos: [i32; 3]) -> [f32; 2] {
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return [0.0; 2];
    };
    with_came(lv.dim, pos, entity, speeds_of)
        .or_else(|| entity.data(&*lv.host).map(|d| speeds_of(&d)))
        .unwrap_or_default()
}

/// The speeds in a block entity's data, as a client draws them: 0 while the client's tick rate
/// is frozen (`KineticBlockEntity.getSpeed`), so the parts stand at their resting angle.
pub fn speeds_of(data: &Compound) -> [f32; 2] {
    displayed_speeds(data, CLIENT_FROZEN.get())
}

/// [`speeds_of`] with the freeze given (`KineticBlockEntity.getSpeed`: 0 while frozen).
pub fn displayed_speeds(data: &Compound, frozen: bool) -> [f32; 2] {
    if frozen {
        return [0.0; 2];
    }
    match data.get(&SPEEDS.into()) {
        Some(Tag::List(l)) => {
            let at = |i: usize| match l.get(i) {
                Some(Tag::Float(bits)) => finite_f32(f32::from_bits(*bits)),
                _ => 0.0,
            };
            [at(0), at(1)]
        }
        _ => [0.0; 2],
    }
}

/// The speeds a client draws with, reading this frame's tick rate (`ClientLevel`'s, as the
/// server last sent it).
pub fn client_speeds(host: &dyn ClientHost, data: &Compound) -> [f32; 2] {
    displayed_speeds(
        data,
        host.tick_rate().is_some_and(|t| t.frozen) || CLIENT_FROZEN.get(),
    )
}

/// The client tick's tick rate, for the draws that are not handed a host (`animated`, a block
/// entity's client tick's helpers).
pub fn set_client_frozen(frozen: bool) {
    CLIENT_FROZEN.set(frozen);
}

pub fn client_frozen() -> bool {
    CLIENT_FROZEN.get()
}

/// The client ticked with its level at `time`: the game still ticks while it is paused or frozen,
/// the level's block entities do not.
pub fn set_client_time(time: Option<i64>) {
    let (last, _) = CLIENT_TIME.get();
    CLIENT_TIME.set((time, time.is_some() && time != last));
}

/// Whether the client's block entities tick in this client tick.
pub fn client_entities_tick() -> bool {
    CLIENT_TIME.get().1
}

/// Puts `speeds` (none: stopped, it left the network) in the block entity at `pos`, which
/// sends them to the clients that see it.
fn set_speeds(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    speeds: Option<[f32; 2]>,
    first: Option<(f32, bool)>,
) {
    let entity = lv.host.block_entity(lv.level, pos);
    if states::any_alias() && !alias_entity_kept(lv, pos, entity) {
        return;
    }
    let Some(entity) = entity else {
        return;
    };
    let speeds = speeds.unwrap_or_default();
    if with_came(lv.dim, pos, entity, |d| {
        shows(d, lv.dim, pos, speeds, first)
    }) == Some(true)
    {
        return;
    }
    changed_since(lv.dim, pos);
    let data = speed_fields(lv.dim, pos, speeds, first);
    let _ = entity.merge_data(&mut *lv.host, data);
}

/// Whether the block entity at `pos` keeps Create's kinetic state, when the block there acts as
/// Create's (`create::api::blocks::acts_as`): its type must be the one given to `acts_as`,
/// which the registrar can't check against the block. A block whose block entity is of another
/// type (or which has none) still works (turns, carries fluids), but nothing is saved or drawn
/// for it, so its block entity is left alone and the game's log warns once for that block. True
/// for other blocks.
pub(crate) fn alias_entity_kept(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    entity: Option<crate::platform::BlockEntityRef>,
) -> bool {
    let Some(state) = lv.block_state(pos) else {
        return true;
    };
    let Some(create) = states::aliased(state) else {
        return true;
    };
    if is_kind(entity.and_then(|e| e.kind(&*lv.host))) {
        return true;
    }
    static WARNED: Mutex<Vec<crate::platform::BlockKey>> = Mutex::new(Vec::new());
    let mut warned = WARNED.lock().unwrap_or_else(|e| e.into_inner());
    if !warned.contains(&state.block()) {
        warned.push(state.block());
        log::warn!(
            "create: {} acts as create:{}, but its block entity isn't of the type given to \
             acts_as: it works, but what Create keeps in its block entity isn't saved or drawn",
            crate::glue::names::Named::name(state.block(), &*lv.host),
            create.name()
        );
    }
    false
}

/// The speeds a block entity shows (`Speeds`, and `Theory` and `Over` with `first`), with the
/// face its source drives it through.
fn speed_fields(
    dim: usize,
    pos: [i32; 3],
    [a, b]: [f32; 2],
    first: Option<(f32, bool)>,
) -> Compound {
    let mut data = Compound::from([(
        SPEEDS.into(),
        Tag::List(vec![Tag::Float(a.to_bits()), Tag::Float(b.to_bits())]),
    )]);
    if let Some((theory, over)) = first {
        data.insert(THEORY.into(), Tag::Float(theory.to_bits()));
        data.insert(OVER.into(), Tag::Byte(i8::from(over)));
    }
    let source = with_world(|w| w.dims[dim].kinetics.source_facing(pos)).flatten();
    data.insert(SOURCE_FACE.into(), Tag::Int(source.map_or(-1, Dir::index)));
    data
}

/// Whether `data` holds what [`speed_fields`] would put there.
fn shows(
    data: &Compound,
    dim: usize,
    pos: [i32; 3],
    [a, b]: [f32; 2],
    first: Option<(f32, bool)>,
) -> bool {
    let is = |tag: Option<&Tag>, v: f32| matches!(tag, Some(Tag::Float(b)) if *b == v.to_bits());
    let get = |key: &str| data.get(&key.into());
    let source = || with_world(|w| w.dims[dim].kinetics.source_facing(pos)).flatten();
    matches!(get(SPEEDS), Some(Tag::List(l)) if l.len() == 2 && is(l.first(), a) && is(l.get(1), b))
        && first.is_none_or(|(theory, over)| {
            is(get(THEORY), theory) && get(OVER) == Some(&Tag::Byte(i8::from(over)))
        })
        && get(SOURCE_FACE) == Some(&Tag::Int(source().map_or(-1, Dir::index)))
}

/// `/tick freeze` and its end in level `lv`: every block entity with a turning part gets a new
/// update tag, so its clients draw its parts again and read the tick fence's new state
/// ([`client_speeds`]). Freezing is server-wide, but each level's parts need their own redraw.
/// Runs each level tick, frozen or not; nothing happens without a change.
pub fn show_freeze(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    // KineticBlockEntity.getSpeed consults isFrozen even during /tick step.
    let frozen = lv.host.tick_rate_is_frozen().unwrap_or(false);
    let changed = FROZEN_SHOWN.with_borrow_mut(|f| {
        if f.len() <= dim {
            f.resize(dim + 1, false);
        }
        std::mem::replace(&mut f[dim], frozen) != frozen
    });
    if !changed {
        return;
    }
    let mut turning: Vec<[i32; 3]> = with_world(|w| {
        w.dims[dim]
            .kinetics
            .parts()
            .filter(|&(_, speed, _)| speed != 0.0)
            .map(|(pos, ..)| pos)
            .collect()
    })
    .unwrap_or_default();
    turning.sort_unstable();
    let count = FREEZE_COUNT.get().wrapping_add(1);
    FREEZE_COUNT.set(count);
    for pos in turning {
        let entity = lv.host.block_entity(lv.level, pos);
        if states::any_alias() && !alias_entity_kept(lv, pos, entity) {
            continue;
        }
        if let Some(entity) = entity {
            let data = Compound::from([(FREEZES.into(), Tag::Int(count))]);
            let _ = entity.merge_data(&mut *lv.host, data);
        }
    }
}

/// The world closed: the next one starts unfrozen.
pub fn forget_freeze() {
    CLIENT_FROZEN.set(false);
    CLIENT_TIME.set((None, false));
    FROZEN_SHOWN.with_borrow_mut(Vec::clear);
    BRACKETS.with_borrow_mut(Vec::clear);
}

/// The theoretical speed of the first part of the block entity at `pos` of `level`, and whether
/// its network is overstressed, as its clients last heard.
pub fn shown_theory(
    host: &dyn crate::platform::Host,
    level: crate::platform::LevelRef,
    pos: [i32; 3],
) -> (f32, bool) {
    host.block_entity(level, pos)
        .and_then(|e| e.data(host))
        .map_or((0.0, false), |d| theory_of(&d))
}

/// The theoretical speed of the first part a kinetic block entity's data holds, and whether its
/// network is overstressed: what its clients last heard.
pub fn theory_of(d: &Compound) -> (f32, bool) {
    let theory = match d.get(&THEORY.into()) {
        Some(Tag::Float(bits)) => finite_f32(f32::from_bits(*bits)),
        _ => speeds_of(d)[0],
    };
    let over = matches!(d.get(&OVER.into()), Some(Tag::Byte(b)) if *b != 0);
    (theory, over)
}

/// The speeds the block entity at `pos` of `level` shows on a client (what its update tag
/// brought, at rest while the tick rate is frozen).
pub fn shown_speeds(
    host: &dyn ClientHost,
    level: crate::platform::LevelRef,
    pos: [i32; 3],
) -> [f32; 2] {
    host.block_entity(level, pos)
        .and_then(|e| e.data(&*host))
        .map_or([0.0; 2], |d| client_speeds(&*host, &d))
}

/// Block entity `entity` came into its level: the engine reads it if it is of a block of Create's.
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
    let Some(block_state) = level.block_state(&*host, pos) else {
        return;
    };
    let Some(state) = states::id(block_state) else {
        return;
    };
    let chunk = [pos[0] >> 4, pos[2] >> 4];
    if super::contraptions::log::awaited(dim, chunk) {
        return;
    }
    super::ensure_column(host, &dimension, chunk);
    let data = super::entity_data::data_of(&*host, dim, pos, entity).unwrap_or_default();
    super::own_speed::loaded(&*host, dim, pos, block_state, &data);
    let block = with_world(|w| read_entity(w, dim, pos, state, &data)).flatten();
    if block.is_some() {
        CAME.with_borrow_mut(|c| {
            if c.len() <= dim {
                c.resize_with(dim + 1, HashMap::new);
            }
            c[dim].insert(pos, (entity, data));
        });
    }
    if block == Some(Block::SequencedGearshift) {
        super::sequencer::loaded(&*host, dim, pos, entity);
    }
}

/// The block entity at `pos` of `level` loads other data, as `/data` has it do.
pub(crate) fn data_loaded(level: crate::platform::LevelRef, pos: [i32; 3]) {
    if let Some(dim) = super::world::level_of(level) {
        changed_since(dim, pos);
        super::world::try_with_world_mut(|w| w.data_given(dim, pos));
    }
}

/// The kinetic block entity: found by the world when it loads, drawn by its parts.
struct KineticEntity;

#[crate::platform::sunrise_part]
impl BlockPart for KineticEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for KineticEntity {
    fn can_place_item(&self, event: &mut crate::platform::CanPlaceItemEvent<'_>) -> Option<bool> {
        super::processing::can_place_item(event)
    }

    fn pre_remove_side_effects(
        &self,
        level: &mut dyn crate::platform::LevelRandomHost,
        event: &mut crate::platform::PreRemoveSideEffectsEvent<'_>,
    ) {
        super::processing::spill_removed(level, event);
    }

    fn block_entity_on_load(&self, event: &mut BlockEntityOnLoadEvent<'_>) {
        if let Some((entity, host)) = crate::glue::loaded_entity(&mut event.subject) {
            entity_came(host, entity);
        }
    }

    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        Self::update_tag(event.pos, event.entity.nbt())
    }

    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        if let Some(mut event) = crate::glue::Submit::of(event) {
            self.submit(host, &mut event);
        }
    }
}

impl KineticEntity {
    fn update_tag(pos: [i32; 3], nbt: &Compound) -> Option<Compound> {
        // The speeds, and what other subsystems keep in the same block entity for its clients.
        let keys = [
            SPEEDS,
            THEORY,
            OVER,
            BRACKET,
            SAVED_KINETICS,
            SOURCE_FACE,
            FREEZES,
        ]
        .into_iter()
        .chain(
            super::SUBSYSTEMS
                .iter()
                .flat_map(|s| s.synced_keys().iter().copied()),
        );
        let mut shown = super::told::update_tag(pos, nbt, keys).unwrap_or_default();
        // `/tick freeze`: a new tag makes clients draw the parts again, at rest or turning.
        // How often a player looked at its value box: a new number makes clients draw it again
        // (`interaction::value_text`).
        if let Some(n) = super::interaction::values::looks(pos) {
            shown.insert(super::interaction::values::LOOKS.into(), Tag::Int(n));
        }
        if let Some(n) = super::trains::tracks::relit(pos) {
            shown.insert(super::trains::tracks::RELIT.into(), Tag::Int(n));
        }
        (!shown.is_empty()).then_some(shown)
    }

    fn submit(&self, host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) {
        // Nothing here to draw, and kept it wouldn't be asked for its crack any more.
        if event.riding.is_none() && super::trains::curve_sections::holds(event.pos) {
            return;
        }
        let Some((block, info)) = super::client_state(host, event.state) else {
            return;
        };
        let speeds = client_speeds(host, event.entity.nbt());
        let aliased_large_cog = states::aliased(event.state) == Some(Block::LargeCogwheel);
        // Parts another subsystem draws itself (a gauge's dials, a flywheel's wheel) are left
        // to it; a block another subsystem animates this frame is drawn again next frame, the
        // rest kept turning on the animation clock until the block entity changes.
        let systems = super::SUBSYSTEMS;
        let source = source_face(event.entity.nbt());
        let flash = super::sources::stress::flash_color(event.pos);
        for d in client::draws_from_source(block, &info, event.pos, speeds, source)
            .into_iter()
            .filter_map(|d| alias_draw(aliased_large_cog, d))
        {
            if systems.iter().any(|s| s.draws_itself(block, &d)) {
                continue;
            }
            match flash {
                Some(color) => {
                    draw_turning_colored(host, event.draw, block, event.state, &d, color);
                }
                None => draw_turning(event.draw, block, event.state, &d),
            }
        }
        // SpeedControllerRenderer: the bracket a block up, turned across the controller's axis.
        if block == Block::RotationSpeedController
            && matches!(event.entity.nbt().get(&BRACKET.into()), Some(Tag::Byte(1)))
            && let Some(part) = states::partial("part_speed_controller_bracket")
        {
            let draw = &mut *event.draw;
            draw.push();
            draw.translate([0.0, 1.0, 0.0]);
            if info.axis != Some(Axis::X) {
                draw.rotate_about([0.0, 1.0, 0.0], 90.0, [0.5; 3]);
            }
            crate::glue::states::draw_block(&mut *draw, part, &[("facing", "up")]);
            draw.pop();
        }
        super::interaction::value_text::draw(host, event.pos, event.draw);
        if super::nearby::known(event.pos)
            && !super::logistics::client::shows_slots(block, event.entity.nbt())
            && !systems
                .iter()
                .any(|s| s.animated(block, event.pos, event.entity))
            && (block != Block::SteamEngine
                || super::fluids::engine::rests(host, event.pos, &info, event.entity.nbt()))
        {
            event.keep();
        }
    }
}

/// What an update tag carries for a synced key (`Subsystem::synced_keys`) its clients were told
/// with a value and the block entity holds no more ([`told::update_tag`](super::told::update_tag)).
/// No synced key holds an empty long array.
pub fn absent() -> Tag {
    Tag::LongArray(Vec::new())
}

/// The speed keys of a kinetic block entity's data, with the speed it generates and the
/// `/tick freeze` count.
pub(crate) const SPEED_KEYS: [&str; 6] = [
    SPEEDS,
    THEORY,
    OVER,
    SOURCE_FACE,
    super::sources::GENERATED,
    FREEZES,
];

/// [`SPEED_KEYS`] of `nbt` as an addon sends them in a tag of its own: `absent()` for one it
/// doesn't hold.
pub(crate) fn synced_speeds(nbt: &Compound) -> Compound {
    SPEED_KEYS
        .into_iter()
        .map(|k| (k.into(), nbt.get(&k.into()).cloned().unwrap_or_else(absent)))
        .collect()
}

/// Synced key `key` of a block entity's data as its clients should read it: None when the server
/// took it away (`absent`).
pub fn synced<'a>(nbt: &'a Compound, key: &str) -> Option<&'a Tag> {
    nbt.get(&key.into())
        .filter(|t| !matches!(t, Tag::LongArray(v) if v.is_empty()))
}

/// The unit vector of `axis`.
pub fn axis_vector(axis: Axis) -> [f32; 3] {
    match axis {
        Axis::X => [1.0, 0.0, 0.0],
        Axis::Y => [0.0, 1.0, 0.0],
        Axis::Z => [0.0, 0.0, 1.0],
    }
}

fn axis_name(axis: Axis) -> &'static str {
    match axis {
        Axis::X => "x",
        Axis::Y => "y",
        Axis::Z => "z",
    }
}

pub fn dir_name(d: Dir) -> &'static str {
    match d {
        Dir::Down => "down",
        Dir::Up => "up",
        Dir::North => "north",
        Dir::South => "south",
        Dir::West => "west",
        Dir::East => "east",
    }
}

/// The block and properties whose model a part is: the block's own, Create's shaft, or one of
/// the content's partial models (`create:part_*` blocks, never placed, one model per facing).
fn model_block(
    block: Block,
    model: Model,
) -> Option<(BlockKey, Option<(&'static str, &'static str)>)> {
    let part = |name: &str, facing: &'static str| {
        states::partial(name).map(|b| (b, Some(("facing", facing))))
    };
    match model {
        Model::Own => Some((states::key(block), None)),
        Model::Shaft(a) => Some((states::key(Block::Shaft), Some(("axis", axis_name(a))))),
        Model::ShaftHalf(d) => part("part_shaft_half", dir_name(d)),
        Model::CrankHandle(d) => part("part_hand_crank_handle", dir_name(d)),
        Model::CrankBase(d) => part("part_hand_crank_base", dir_name(d)),
        Model::Cog { large, axis } => part(
            if large {
                "part_large_cogwheel_shaftless"
            } else {
                "part_cogwheel_shaftless"
            },
            dir_name(Dir::from_axis(axis, true)),
        ),
        Model::CogShaft(a) => part("part_cogwheel_shaft", dir_name(Dir::from_axis(a, true))),
        Model::WaterWheel(d) => part("part_water_wheel", dir_name(d)),
        Model::MillstoneCog => part("part_millstone_cog", "up"),
        Model::BearingTop(d) => part("part_bearing_top_wooden", dir_name(d)),
        Model::BearingTopMetal(d) => part("part_bearing_top", dir_name(d)),
        Model::FanPropeller(d) => part("part_fan_propeller", dir_name(d)),
        Model::ShaftlessCog => part("part_cogwheel_shaftless", "up"),
        Model::PumpCog(d) => part("part_pump_cog", dir_name(d)),
        Model::DrillHead(d) => part("part_drill_head", dir_name(d)),
        Model::GaugeHead(d, create_engine::gauge::Kind::Speed) => {
            part("part_gauge_head_speed", dir_name(d))
        }
        Model::GaugeHead(d, create_engine::gauge::Kind::Stress) => {
            part("part_gauge_head_stress", dir_name(d))
        }
        Model::GaugeDial(d) => part("part_gauge_dial", dir_name(d)),
        Model::ArmCog => part("part_arm_cog", "up"),
        Model::HoseCoil(d) => part("part_hose_coil", dir_name(d)),
        Model::RopeCoil(d) => part("part_rope_coil", dir_name(d)),
        Model::ElevatorCoil(d) => part("part_elevator_coil", dir_name(d)),
        Model::BacktankShaft { netherite } => part(
            if netherite {
                "part_netherite_backtank_shaft"
            } else {
                "part_copper_backtank_shaft"
            },
            "up",
        ),
        // Posed partials (belts, the mixer's pole and head) and the press head on its stroke
        // are drawn by their own systems.
        Model::Belt(..)
        | Model::BeltPulley(_)
        | Model::MixerPole
        | Model::MixerHead
        | Model::PressHead(_) => None,
    }
}

/// The model of part `model` of `block` and the property it is drawn with (None: `block`'s
/// own properties); None for parts drawn by their own systems.
pub fn part_model(
    block: Block,
    model: Model,
) -> Option<(BlockKey, Option<(&'static str, &'static str)>)> {
    model_block(block, model)
}

/// Adjusts a `client::draws_from_source` entry for a block acting as `create:large_cogwheel`:
/// draws the block's own model at the large cogwheel's meshing phase rather than Create's split
/// spruce partial and shaft.
pub(super) fn alias_draw(aliased_large_cog: bool, mut d: Draw) -> Option<Draw> {
    if !aliased_large_cog {
        return Some(d);
    }
    match d.model {
        Model::CogShaft(_) => None,
        Model::Cog { large: true, .. } => {
            d.model = Model::Own;
            Some(d)
        }
        _ => Some(d),
    }
}

/// Draws one turning part of `block` (at `state`): its model at rest, turning at its speed
/// about its axis through the block's centre (`rpm * 0.3` degrees a tick), from its starting
/// angle.
pub fn draw_turning(
    draw: &mut dyn BlockEntityDrawContext,
    block: Block,
    state: crate::platform::BlockState,
    d: &Draw,
) {
    if d.model == Model::Own {
        draw.spin(axis_vector(d.axis), [0.5; 3], d.rpm * 0.3, d.phase);
        draw.block(state);
        draw.still();
        return;
    }
    let Some((model, Some(prop))) = model_block(block, d.model) else {
        return;
    };
    draw.spin(axis_vector(d.axis), [0.5; 3], d.rpm * 0.3, d.phase);
    crate::glue::states::draw_block(&mut *draw, model, &[prop]);
    draw.still();
}

/// [`draw_turning`] in the draw colour `color` (`SuperByteBuffer.color`), through the block
/// state's model: `block` draws with its default tints only.
fn draw_turning_colored(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    block: Block,
    state: crate::platform::BlockState,
    d: &Draw,
    color: u32,
) {
    let drawn = if d.model == Model::Own {
        state
    } else {
        let Some((key, Some(prop))) = model_block(block, d.model) else {
            return;
        };
        let Some(s) = states::resolve(key, &[prop]) else {
            return;
        };
        s
    };
    let Ok(model) = host.render_assets().block_state_model(drawn) else {
        return draw_turning(draw, block, state, d);
    };
    draw.spin(axis_vector(d.axis), [0.5; 3], d.rpm * 0.3, d.phase);
    let options = crate::platform::TerrainModelOptions::default().with_color(color);
    if draw.terrain_model(model, options).is_err() {
        draw.block(drawn);
    }
    draw.still();
}

#[cfg(test)]
mod redstone_tests {
    use super::*;
    use crate::glue::trains::test_server::{
        GANTRY_END, GANTRY_MIDDLE, GANTRY_START, TestServer, isolated_assembly,
    };
    use crate::glue::world::with_test_world;

    fn powered(s: &mut TestServer, pos: [i32; 3]) -> Option<bool> {
        let lv = s.level();
        let (_, props) = lv.name_props(pos)?;
        props
            .iter()
            .find(|(k, _)| k == "powered")
            .map(|(_, v)| v == "true")
    }

    /// `GantryShaftBlock.neighborChanged`: a signal at either end of a line powers every shaft
    /// of it, and the line lets go only when no shaft in it has a signal.
    #[test]
    fn a_signal_powers_every_shaft_of_the_gantry_line() {
        isolated_assembly(
            "glue::kinetics::redstone_tests::a_signal_powers_every_shaft_of_the_gantry_line",
            || {
                let extra = [
                    (
                        "create:gantry_shaft[facing=east,part=start,powered=true]",
                        3,
                    ),
                    (
                        "create:gantry_shaft[facing=east,part=middle,powered=true]",
                        4,
                    ),
                    ("create:gantry_shaft[facing=east,part=end,powered=true]", 5),
                ];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
                with_test_world(world, || {
                    let line = [[0, 64, 0], [1, 64, 0], [2, 64, 0]];
                    s.place(line[0], GANTRY_START);
                    s.place(line[1], GANTRY_MIDDLE);
                    s.place(line[2], GANTRY_END);
                    let end = states::id(s.state(GANTRY_END)).unwrap();
                    // A lever at the far end of the line: every shaft hears of the change.
                    s.power(line[2], true);
                    with_world(|w| w.neighbor_changed(0, line[2], end));
                    tick_inputs(&mut s.level());
                    for p in line {
                        assert_eq!(powered(&mut s, p), Some(true), "{p:?}");
                    }
                    // Lifted, no shaft of the line has a signal: all let go.
                    s.power(line[2], false);
                    with_world(|w| w.neighbor_changed(0, line[2], end));
                    tick_inputs(&mut s.level());
                    for p in line {
                        assert_eq!(powered(&mut s, p), Some(false), "{p:?}");
                    }
                    // A signal on a middle shaft keeps the line powered as another goes.
                    s.power(line[1], true);
                    let start = states::id(s.state(GANTRY_START)).unwrap();
                    with_world(|w| w.neighbor_changed(0, line[0], start));
                    tick_inputs(&mut s.level());
                    for p in line {
                        assert_eq!(powered(&mut s, p), Some(true), "{p:?}");
                    }
                });
            },
        );
    }
}

#[cfg(test)]
mod saved_state_tests {
    #[test]
    fn valve_pointer_nbt_round_trip_preserves_all_fields() {
        let pointer = create_engine::fluids::Pointer {
            value: 0.3,
            target: 1.0,
            speed: 0.1,
        };
        assert_eq!(
            super::valve_pointer_from_nbt(&super::valve_pointer_to_nbt(pointer)),
            pointer
        );
    }

    #[test]
    fn handle_use_nbt_roundtrip() {
        let saved = create_engine::valve::SavedHandle {
            in_use: 6,
            backwards: true,
            angle: -45,
            total_use_ticks: 7,
            start_angle: 0,
            target_angle: -90,
        };
        assert_eq!(super::handle_from_nbt(&super::handle_to_nbt(saved)), saved);
    }

    use super::*;
    #[test]
    fn only_old_persisted_data_requests_legacy_migration() {
        assert!(!loading_legacy_save(&Compound::new()));
        let mut old = Compound::from([(
            SPEEDS.into(),
            Tag::List(vec![Tag::Float(16.0f32.to_bits()), Tag::Float(0)]),
        )]);
        assert!(loading_legacy_save(&old));
        old.insert(SAVED_KINETICS.into(), Tag::Compound(Compound::new()));
        assert!(!loading_legacy_save(&old));
    }
    #[test]
    fn kinetic_block_entity_data_round_trips_all_server_fields() {
        let saved = SavedKineticState {
            speed: -32.0,
            sequence: Some((
                Context {
                    distance: true,
                    value: 90.0,
                    run: 7,
                },
                2.5,
            )),
            source: Some([-17, 64, 18]),
            network: Some(SavedNetwork {
                id: create_engine::kinetics::network_id([-17, 64, 18]),
                stress: 256.0,
                capacity: 2048.0,
                size: 3,
                added_stress: 8.0,
                added_capacity: 64.0,
            }),
            needs_speed_update: false,
            through: Some(Some([1, -2, 3])),
        };
        assert_eq!(saved_from_nbt(&saved_to_nbt(saved)), Some(saved));
        let stopped = SavedKineticState {
            source: None,
            network: None,
            sequence: None,
            speed: 0.0,
            needs_speed_update: true,
            through: Some(None),
        };
        assert_eq!(saved_from_nbt(&saved_to_nbt(stopped)), Some(stopped));
        assert_eq!(saved_from_nbt(&Compound::new()), None);
    }

    fn float(v: f32) -> Tag {
        Tag::Float(v.to_bits())
    }

    /// The `KineticState` main wrote at `e0d06a7b` for the part at `[x, 8, 0]` of a creative
    /// motor at 32 rpm, a gearshift, a shaft, a clutch and a cogwheel placed east of it a tick
    /// apart, 30 ticks after the last.
    fn written_by_main(x: i32) -> Compound {
        let mut part = Compound::from([
            ("Speed".into(), float(32.0)),
            ("NeedsSpeedUpdate".into(), Tag::Byte(0)),
            (
                "Network".into(),
                Tag::Compound(Compound::from([
                    ("Id".into(), Tag::Long(8)),
                    ("Stress".into(), float(0.0)),
                    ("Capacity".into(), float(524288.0)),
                    ("Size".into(), Tag::Int(x + 1)),
                    ("AddedStress".into(), float(0.0)),
                    (
                        "AddedCapacity".into(),
                        float(if x == 0 { 16384.0 } else { 0.0 }),
                    ),
                ])),
            ),
        ]);
        if x > 0 {
            part.insert("Source".into(), Tag::IntArray(vec![x - 1, 8, 0]));
            part.insert("SourcePort".into(), Tag::Byte(0));
        }
        Compound::from([("0".into(), Tag::Compound(part))])
    }

    fn line() -> create_engine::world::CreateWorld {
        let names = [
            ("create:creative_motor", vec![("facing", "east")]),
            (
                "create:gearshift",
                vec![("axis", "x"), ("powered", "false")],
            ),
            ("create:shaft", vec![("axis", "x")]),
            ("create:clutch", vec![("axis", "x"), ("powered", "false")]),
            ("create:cogwheel", vec![("axis", "x")]),
        ];
        let mut w = create_engine::world::CreateWorld::new(create_engine::world::StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.load_settings(0, [([0, 8, 0], 32)].into_iter());
        w
    }

    fn load(w: &mut create_engine::world::CreateWorld, saves: &[Compound]) {
        for (x, data) in saves.iter().enumerate() {
            let pos = [x as i32, 8, 0];
            w.block_loaded(0, pos, 10 + x as u32);
            match saved_kinetics_from_nbt(data, pos) {
                SavedKinetics::State(saved) => assert!(w.restore_kinetic_state(0, pos, saved)),
                SavedKinetics::TwoParts => {
                    w.dims[0].kinetics.loading_save_without_kinetic_state(pos);
                    assert!(w.dims[0].kinetics.awaiting_legacy_load(pos));
                }
                SavedKinetics::Empty => panic!("{pos:?} saved nothing"),
            }
        }
        w.column_loaded(0, 0, 0);
        let mut events = Vec::new();
        for _ in 0..80 {
            w.tick(0, &mut events);
        }
    }

    fn sources(w: &create_engine::world::CreateWorld) -> Vec<Option<[i32; 3]>> {
        (0..5)
            .map(|x| w.dims[0].kinetics.saved_state([x, 8, 0]).unwrap().source)
            .collect()
    }

    #[test]
    fn a_save_written_by_main_loads_and_turns() {
        let saves: Vec<_> = (0..5).map(written_by_main).collect();
        let mut w = line();
        load(&mut w, &saves);
        for x in 0..5 {
            assert_eq!(w.speed(0, [x, 8, 0]), Some(32.0), "{x}");
        }
        assert_eq!(
            sources(&w),
            [
                None,
                Some([0, 8, 0]),
                Some([1, 8, 0]),
                Some([2, 8, 0]),
                Some([3, 8, 0])
            ]
        );
        let again = saved_kinetics_to_nbt(w.dims[0].kinetics.saved_state([2, 8, 0]).unwrap());
        let Some(Tag::Compound(part)) = again.get(&"0".into()) else {
            panic!("{again:?}");
        };
        assert!(!part.contains_key(&"SourcePort".into()));
    }

    /// `KineticBlockEntity.read` with `wasMoved`: `/clone`, a structure or an item gives a placed
    /// block entity another's data, at any position.
    #[test]
    fn a_block_placed_with_copied_data_stands_still_and_a_loaded_one_turns() {
        let pos = [2, 8, 0];
        let saved = Compound::from([(SAVED_KINETICS.into(), Tag::Compound(written_by_main(2)))]);
        let older = Compound::from([(THEORY.into(), float(32.0))]);
        let part = create_engine::kinetics::Part::shaft(Axis::X);
        for data in [&saved, &older] {
            let mut w = line();
            w.apply_block_change(0, pos, 0, 12, false);
            read_entity(&mut w, 0, pos, 12, data);
            assert_eq!(w.speed(0, pos), Some(0.0));
            assert!(!w.dims[0].kinetics.awaiting_legacy_load(pos));
            w.column_unloaded(0, 0, 0);
            read_entity(&mut w, 0, pos, 12, &saved);
            assert_eq!(w.speed(0, pos), Some(32.0));
        }
        // Another state of a block loaded with its column is not a placement.
        let mut w = line();
        w.apply_block_change(0, pos, 12, 12, false);
        read_entity(&mut w, 0, pos, 12, &saved);
        assert_eq!(w.speed(0, pos), Some(32.0));
        // Another mod's part.
        for (placed, speed) in [(true, 0.0), (false, 32.0)] {
            let mut w = line();
            w.set_addon_part(0, pos, Some(part));
            if placed {
                w.mark_moved(0, pos);
            }
            restore_addon_state(&mut w, 0, pos, &saved);
            assert_eq!(w.speed(0, pos), Some(speed));
        }
    }

    #[test]
    fn a_source_port_names_its_position_s_one_entity() {
        let mut saves: Vec<_> = (0..5).map(written_by_main).collect();
        if let Some(Tag::Compound(part)) = saves[2].get_mut(&"0".into()) {
            part.insert("SourcePort".into(), Tag::Byte(1));
        }
        let SavedKinetics::State(saved) = saved_kinetics_from_nbt(&saves[2], [2, 8, 0]) else {
            panic!();
        };
        assert_eq!(saved.source, Some([1, 8, 0]));
        let mut w = line();
        load(&mut w, &saves);
        assert_eq!(w.speed(0, [4, 8, 0]), Some(32.0));
        assert_eq!(sources(&w)[2], Some([1, 8, 0]));
    }

    #[test]
    fn a_two_part_save_is_rebuilt_whole() {
        let mut saves: Vec<_> = (0..5).map(written_by_main).collect();
        let Some(Tag::Compound(first)) = saves[1].get(&"0".into()).cloned() else {
            panic!();
        };
        let mut second = first.clone();
        second.insert("Speed".into(), float(-16.0));
        second.insert("Source".into(), Tag::IntArray(vec![1, 8, 0]));
        second.insert(
            "Network".into(),
            Tag::Compound(Compound::from([
                (
                    "Id".into(),
                    Tag::Long(create_engine::kinetics::network_id([9, 8, 0])),
                ),
                ("Stress".into(), float(0.0)),
                ("Capacity".into(), float(262144.0)),
                ("Size".into(), Tag::Int(4)),
                ("AddedStress".into(), float(0.0)),
                ("AddedCapacity".into(), float(0.0)),
            ])),
        );
        saves[1].insert("1".into(), Tag::Compound(second));
        assert_eq!(
            saved_kinetics_from_nbt(&saves[1], [1, 8, 0]),
            SavedKinetics::TwoParts
        );
        let mut own = written_by_main(3);
        if let Some(Tag::Compound(part)) = own.get_mut(&"0".into()) {
            part.insert("Source".into(), Tag::IntArray(vec![3, 8, 0]));
            part.insert("SourcePort".into(), Tag::Byte(1));
        }
        assert_eq!(
            saved_kinetics_from_nbt(&own, [3, 8, 0]),
            SavedKinetics::TwoParts
        );
        let mut w = line();
        load(&mut w, &saves);
        for x in 0..5 {
            assert_eq!(w.speed(0, [x, 8, 0]), Some(32.0), "{x}");
        }
        assert!(!w.dims[0].kinetics.awaiting_legacy_load([1, 8, 0]));
        assert_eq!(sources(&w)[1], Some([0, 8, 0]));
        let network = |x| {
            w.dims[0]
                .kinetics
                .saved_state([x, 8, 0])
                .unwrap()
                .network
                .unwrap()
                .id
        };
        assert!((0..5).all(|x| network(x) == network(0)));
    }

    fn nan() -> Tag {
        float(f32::NAN)
    }

    fn state_with_network(speed: f32) -> SavedKineticState {
        SavedKineticState {
            speed,
            source: None,
            network: Some(SavedNetwork {
                id: 1,
                stress: 2.0,
                capacity: 3.0,
                size: 1,
                added_stress: 0.0,
                added_capacity: 0.0,
            }),
            sequence: None,
            needs_speed_update: false,
            through: None,
        }
    }

    #[test]
    fn damaged_floats_read_as_zero() {
        let damaged = Tag::List(vec![nan(), float(f32::INFINITY)]);
        let speeds = Compound::from([(SPEEDS.into(), damaged)]);
        assert_eq!(speeds_of(&speeds), [0.0; 2]);
        let good = Compound::from([(SPEEDS.into(), Tag::List(vec![float(8.0), float(-4.0)]))]);
        assert_eq!(speeds_of(&good), [8.0, -4.0]);
        assert_eq!(displayed_speeds(&good, true), [0.0, 0.0]);
        assert_eq!(displayed_speeds(&good, false), [8.0, -4.0]);

        let pointer = Compound::from([
            ("Value".into(), nan()),
            ("Target".into(), float(1.0)),
            ("Speed".into(), float(f32::NEG_INFINITY)),
        ]);
        assert_eq!(
            valve_pointer_from_nbt(&pointer),
            create_engine::fluids::Pointer {
                value: 0.0,
                target: 1.0,
                speed: 0.0,
            }
        );

        let mut data = saved_to_nbt(state_with_network(4.0));
        data.insert("Speed".into(), nan());
        if let Some(Tag::Compound(network)) = data.get_mut(&"Network".into()) {
            network.insert("Stress".into(), float(f32::INFINITY));
            network.insert("AddedStress".into(), float(-12.0));
            network.insert("AddedCapacity".into(), float(-1e30));
        }
        let saved = saved_from_nbt(&data).unwrap();
        assert_eq!(saved.speed, 0.0);
        let network = saved.network.unwrap();
        assert_eq!(
            (
                network.stress,
                network.capacity,
                network.added_stress,
                network.added_capacity
            ),
            (0.0, 3.0, 0.0, 0.0)
        );
        if let Some(Tag::Compound(network)) = data.get_mut(&"Network".into()) {
            network.insert("Stress".into(), float(-5.0));
            network.insert("Capacity".into(), float(-8.0));
        }
        let network = saved_from_nbt(&data).unwrap().network.unwrap();
        assert_eq!((network.stress, network.capacity), (0.0, 0.0));

        let engine = Compound::from([
            ("Direction".into(), Tag::Int(-1)),
            ("EnginePower".into(), nan()),
        ]);
        let steam = engine_from_nbt(&engine);
        assert_eq!((steam.direction, steam.efficiency), (-1, 0.0));
    }

    #[test]
    fn a_run_count_past_u32_drops_the_sequence() {
        let saved = SavedKineticState {
            sequence: Some((
                Context {
                    distance: false,
                    value: 1.0,
                    run: 5,
                },
                2.0,
            )),
            ..state_with_network(1.0)
        };
        let with_run = |run: i64| {
            let mut data = saved_to_nbt(saved);
            if let Some(Tag::Compound(sequence)) = data.get_mut(&"Sequence".into()) {
                sequence.insert("Run".into(), Tag::Long(run));
            }
            saved_from_nbt(&data).unwrap().sequence
        };
        assert_eq!(with_run(5).map(|(c, _)| c.run), Some(5));
        assert_eq!(
            with_run(i64::from(u32::MAX)).map(|(c, _)| c.run),
            Some(u32::MAX)
        );
        assert_eq!(with_run(i64::from(u32::MAX) + 1), None);
        assert_eq!(with_run(-1), None);
    }

    #[test]
    fn an_addon_part_saves_and_loads_as_it_was() {
        use create_engine::kinetics::{Cog, Part, ShaftRotation};
        let parts = [
            Part::half(Dir::East),
            Part {
                generated: -64.0,
                capacity: 8.0,
                ..Part::half(Dir::Up)
            },
            Part {
                impact: 2.5,
                cog: Cog::Large,
                ..Part::shaft(Axis::Z)
            },
            Part {
                rotation: ShaftRotation::Split(-0.5),
                ..Part::shaft(Axis::Y)
            },
            Part::gearbox(Axis::Y),
            Part {
                context: create_engine::kinetics::SequenceContextSource::Owned,
                ..Part::half(Dir::South)
            },
            Part {
                rotation: ShaftRotation::Faces([[0.5; 6]; 6]),
                ..Part::shaft(Axis::X)
            },
            Part {
                chain: Some(create_engine::kinetics::Chain {
                    along: Axis::Z,
                    positive: true,
                    negative: false,
                    modifier: 1.5,
                }),
                ..Part::shaft(Axis::X)
            },
        ];
        for part in parts {
            assert_eq!(addon_part_from_nbt(&addon_part_to_nbt(part)), Some(part));
        }
        let unreadable = [
            ("Axis", Tag::Byte(3)),
            ("Shafts", Tag::Byte(64)),
            ("Rotation", Tag::Byte(-1)),
            ("Cog", Tag::Byte(3)),
            ("Generated", Tag::Float(f32::NAN.to_bits())),
            ("Capacity", Tag::Float(f32::INFINITY.to_bits())),
            ("Impact", Tag::Float(2e6f32.to_bits())),
            ("Impact", Tag::Int(1)),
        ];
        for (key, value) in unreadable {
            let mut nbt = addon_part_to_nbt(Part::half(Dir::East));
            nbt.insert(key.into(), value);
            assert_eq!(addon_part_from_nbt(&nbt), None, "{key}");
        }
        let mut nbt = addon_part_to_nbt(Part {
            rotation: ShaftRotation::Split(2.0),
            ..Part::shaft(Axis::X)
        });
        nbt.insert("Split".into(), Tag::Float(f32::NAN.to_bits()));
        assert_eq!(addon_part_from_nbt(&nbt), None);
        // A face table's bits must be 36 finite ratios within the limit, and a chain complete.
        let faces = |bits: Vec<i32>| {
            let mut nbt = addon_part_to_nbt(Part {
                rotation: ShaftRotation::Faces([[0.5; 6]; 6]),
                ..Part::shaft(Axis::X)
            });
            nbt.insert("Faces".into(), Tag::IntArray(bits));
            addon_part_from_nbt(&nbt)
        };
        let one = |v: f32| v.to_bits() as i32;
        assert!(faces(vec![one(0.5); 36]).is_some());
        assert_eq!(faces(vec![one(0.5); 35]), None);
        assert_eq!(faces(vec![one(0.5); 37]), None);
        let mut bad = vec![one(0.5); 36];
        bad[17] = one(f32::NAN);
        assert_eq!(faces(bad.clone()), None);
        bad[17] = one(2e6);
        assert_eq!(faces(bad), None);
        let mut no_faces = addon_part_to_nbt(Part {
            rotation: ShaftRotation::Faces([[0.5; 6]; 6]),
            ..Part::shaft(Axis::X)
        });
        no_faces.remove(&"Faces".into());
        assert_eq!(addon_part_from_nbt(&no_faces), None);
        for key in ["ChainPositive", "ChainNegative", "ChainModifier"] {
            let mut nbt = addon_part_to_nbt(Part {
                chain: Some(create_engine::kinetics::Chain {
                    along: Axis::Z,
                    positive: true,
                    negative: true,
                    modifier: 1.0,
                }),
                ..Part::shaft(Axis::X)
            });
            nbt.remove(&key.into());
            assert_eq!(addon_part_from_nbt(&nbt), None, "{key}");
        }
        let mut bad_axis = addon_part_to_nbt(Part {
            chain: Some(create_engine::kinetics::Chain {
                along: Axis::Z,
                positive: true,
                negative: true,
                modifier: 1.0,
            }),
            ..Part::shaft(Axis::X)
        });
        bad_axis.insert("ChainAxis".into(), Tag::Byte(3));
        assert_eq!(addon_part_from_nbt(&bad_axis), None);
        // A chain axis is a byte, not some other tag that happens to hold an axis.
        for value in [Tag::Int(2), Tag::Short(2), Tag::Float(2.0f32.to_bits())] {
            let mut nbt = bad_axis.clone();
            nbt.insert("ChainAxis".into(), value.clone());
            assert_eq!(addon_part_from_nbt(&nbt), None, "{value:?}");
        }
        // `ChainDriveBlock.getConnectionAxis` is never the drive's own axis, and the API never
        // writes one: a save that says so is broken.
        for (along, kept) in [(0, false), (1, true), (2, true)] {
            let mut nbt = bad_axis.clone();
            nbt.insert("ChainAxis".into(), Tag::Byte(along));
            assert_eq!(addon_part_from_nbt(&nbt).is_some(), kept, "along {along}");
        }
        // Speeds across a chain divide by its modifier: none at 0 or below.
        for m in [0.0f32, -1.0] {
            let mut nbt = addon_part_to_nbt(Part {
                chain: Some(create_engine::kinetics::Chain {
                    along: Axis::Z,
                    positive: true,
                    negative: true,
                    modifier: 1.0,
                }),
                ..Part::shaft(Axis::X)
            });
            nbt.insert("ChainModifier".into(), Tag::Float(m.to_bits()));
            assert_eq!(addon_part_from_nbt(&nbt), None, "{m}");
        }
        assert_eq!(addon_part_from_nbt(&Compound::new()), None);
    }

    #[test]
    fn a_source_face_is_a_face_or_none() {
        let face = |n: i32| source_face(&Compound::from([(SOURCE_FACE.into(), Tag::Int(n))]));
        assert_eq!(face(-1), None);
        assert_eq!(face(i32::MIN), None);
        assert_eq!(face(0), Some(Dir::ALL[0]));
        assert_eq!(face(6), None);
        assert_eq!(source_face(&Compound::new()), None);
    }

    #[test]
    fn a_powered_shaft_direction_must_fit_an_i8() {
        let engine = |v: i32| Compound::from([("Direction".into(), Tag::Int(v))]);
        assert_eq!(engine_from_nbt(&engine(-1)).direction, -1);
        assert_eq!(
            engine_from_nbt(&engine(i32::from(i8::MAX) + 1)).direction,
            1
        );
        assert_eq!(engine_from_nbt(&engine(i32::MIN)).direction, 1);
    }

    #[test]
    fn a_belt_segment_needs_its_index_inside_its_length() {
        let belt = |index: i32, length: i32| {
            belt_segment_from_nbt(&Compound::from([
                ("Controller".into(), Tag::IntArray(vec![1, 2, 3])),
                ("Index".into(), Tag::Int(index)),
                ("Length".into(), Tag::Int(length)),
            ]))
        };
        let segment = belt(1, 4).unwrap();
        assert_eq!(
            (segment.controller, segment.index, segment.length),
            ([1, 2, 3], 1, 4)
        );
        assert_eq!(belt(-1, 4), None);
        assert_eq!(belt(4, 4), None);
        assert_eq!(belt(0, -2), None);
        assert_eq!(belt(0, 0), None);
        let short = Compound::from([
            ("Controller".into(), Tag::IntArray(vec![1, 2])),
            ("Index".into(), Tag::Int(0)),
            ("Length".into(), Tag::Int(2)),
        ]);
        assert_eq!(belt_segment_from_nbt(&short), None);
    }

    #[test]
    fn legacy_motors_with_stray_numbers_are_not_read() {
        let data = |v: Vec<i32>| Compound::from([("motors".into(), Tag::IntArray(v))]);
        assert_eq!(
            settings_from_nbt(&data(vec![1, 2, 3, 32, 4, 5, 6, -64])),
            [([1, 2, 3], 32), ([4, 5, 6], -64)]
        );
        assert!(settings_from_nbt(&data(vec![1, 2, 3, 32, 4])).is_empty());
        assert!(settings_from_nbt(&data(vec![1, 2, 3])).is_empty());
        assert!(settings_from_nbt(&data(Vec::new())).is_empty());
    }

    #[test]
    fn a_closed_world_forgets_its_freeze_and_its_brackets() {
        FROZEN_SHOWN.with_borrow_mut(|f| f.push(true));
        BRACKETS.with_borrow_mut(|b| b.push((0, [0, 64, 0])));
        forget_freeze();
        assert!(FROZEN_SHOWN.with_borrow(Vec::is_empty));
        assert!(BRACKETS.with_borrow(Vec::is_empty));
    }

    fn register_copper_shaft_and_large_cog(r: &mut dyn Registrar) {
        assert_eq!(
            states::add_alias(r, "mymod:copper_shaft", Block::Shaft),
            Ok(())
        );
        assert_eq!(
            states::add_alias(r, "mymod:copper_large_cogwheel", Block::LargeCogwheel),
            Ok(())
        );
    }

    #[test]
    fn replacing_an_alias_with_creates_same_block_resyncs_the_new_entity() {
        use crate::glue::trains::test_server::{MOTOR, SHAFT_X, TestServer, isolated_assembly};
        use crate::glue::world::{with_test_world, with_world};

        isolated_assembly(
            "glue::kinetics::saved_state_tests::replacing_an_alias_with_creates_same_block_resyncs_the_new_entity",
            || {
                let extra = [
                    (
                        "mymod:copper_shaft[axis=x,oxidation=bare,waterlogged=false]",
                        0,
                    ),
                    (
                        "mymod:copper_shaft[axis=x,oxidation=weathered,waterlogged=false]",
                        1,
                    ),
                    ("create:large_cogwheel[axis=x]", 0),
                    ("mymod:copper_large_cogwheel[axis=x,oxidation=bare]", 0),
                ];
                let (s, world) =
                    TestServer::with_extra_states(&[], &extra, register_copper_shaft_and_large_cog);
                with_test_world(world, || {
                    let motor = states::id(s.state(MOTOR)).unwrap();
                    let create_shaft = states::id(s.state(SHAFT_X)).unwrap();
                    let bare = states::id(
                        s.state("mymod:copper_shaft[axis=x,oxidation=bare,waterlogged=false]"),
                    )
                    .unwrap();
                    let weathered = states::id(
                        s.state("mymod:copper_shaft[axis=x,oxidation=weathered,waterlogged=false]"),
                    )
                    .unwrap();
                    let motor_pos = [0, 64, 0];
                    let shaft_pos = [1, 64, 0];

                    // Place motor + copper shaft and let them attach and solve.
                    with_world(|w| {
                        apply_change(w, 0, motor_pos, 0, motor, false);
                        apply_change(w, 0, shaft_pos, 0, bare, false);
                        let mut events = Vec::new();
                        w.tick(0, &mut events);
                        assert_eq!(w.speed(0, shaft_pos), Some(16.0));
                    });

                    // Changing an extra property on the same block keeps the entity without
                    // detaching or re-emitting a speed event.
                    let events = with_world(|w| {
                        apply_change(w, 0, shaft_pos, bare, weathered, false);
                        let mut events = Vec::new();
                        w.tick(0, &mut events);
                        events
                    })
                    .unwrap();
                    assert!(
                        !events
                            .iter()
                            .any(|e| matches!(e, Event::Speed { pos, .. } if *pos == shaft_pos)),
                        "same-block extra property change must not detach: {events:?}"
                    );

                    // Replacing the aliased shaft with Create's shaft on the same axis destroys
                    // and recreates the block entity, so it must re-emit Event::Speed for the
                    // new blank entity.
                    let events = with_world(|w| {
                        apply_change(w, 0, shaft_pos, weathered, create_shaft, false);
                        let mut events = Vec::new();
                        w.tick(0, &mut events);
                        assert_eq!(w.speed(0, shaft_pos), Some(16.0));
                        events
                    })
                    .unwrap();
                    assert!(
                        events.iter().any(|e| matches!(
                            e,
                            Event::Speed { pos, speed, .. } if *pos == shaft_pos && *speed == 16.0
                        )),
                        "distinct block aliasing the same Create block must re-emit Speed: {events:?}"
                    );
                });
            },
        );
    }

    static COPPER_KIND: std::sync::OnceLock<crate::platform::BlockEntityTypeKey> =
        std::sync::OnceLock::new();
    static OTHER_KIND: std::sync::OnceLock<crate::platform::BlockEntityTypeKey> =
        std::sync::OnceLock::new();

    /// A copper shaft acting as Create's with the type `mymod:copper`, and another type,
    /// `mymod:other`, that `acts_as` wasn't given.
    fn copper_shaft_and_another_type(r: &mut dyn Registrar) {
        let copper = r
            .block_entity_type("mymod:copper")
            .blocks(&["mymod:copper_shaft"])
            .build();
        let other = r
            .block_entity_type("mymod:other")
            .blocks(&["mymod:copper_shaft"])
            .build();
        let _ = COPPER_KIND.set(copper);
        let _ = OTHER_KIND.set(other);
        assert_eq!(
            states::add_alias(r, "mymod:copper_shaft", Block::Shaft),
            Ok(())
        );
        super::attach_to_alias(r, &copper);
    }

    #[test]
    fn speeds_are_kept_only_by_the_block_entity_type_given_to_acts_as() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::{Compound, Tag};

        isolated_assembly(
            "glue::kinetics::saved_state_tests::speeds_are_kept_only_by_the_block_entity_type_given_to_acts_as",
            || {
                const COPPER: &str = "mymod:copper_shaft[axis=x,oxidation=bare,waterlogged=false]";
                let extra = [(COPPER, 0)];
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &extra, copper_shaft_and_another_type);
                let (kept, other) = ([0, 64, 0], [2, 64, 0]);
                for (pos, kind) in [(kept, &COPPER_KIND), (other, &OTHER_KIND)] {
                    s.place(pos, COPPER);
                    s.set_entity_kind(pos, *kind.get().unwrap());
                    s.entity_data
                        .insert(pos, Compound::from([("Custom".into(), Tag::Int(1))]));
                }
                with_test_world(world, || {
                    let shaft_id = states::id(s.state(COPPER)).unwrap();
                    with_world(|w| {
                        for pos in [kept, other] {
                            super::apply_change(w, 0, pos, 0, shaft_id, false);
                        }
                        let mut events = Vec::new();
                        w.tick(0, &mut events);
                    });
                    super::publish_saved(&mut s.level());
                    assert!(s.entity_data[&kept].contains_key(&super::SAVED_KINETICS.into()));
                    assert!(!s.entity_data[&other].contains_key(&super::SAVED_KINETICS.into()));
                    // Also cover the `REPUBLISH` path (copied/moved blocks from #820).
                    with_world(|w| {
                        for pos in [kept, other] {
                            super::republish(w, 0, pos);
                        }
                    });
                    super::publish_saved(&mut s.level());
                    assert!(s.entity_data[&kept].contains_key(&super::SPEEDS.into()));
                    assert!(!s.entity_data[&other].contains_key(&super::SPEEDS.into()));
                    // Its mod replaced the data without Create's keys: they come back on `refresh`.
                    let data = s.entity_data.get_mut(&kept).unwrap();
                    data.remove(&super::SAVED_KINETICS.into());
                    with_world(|w| super::republish(w, 0, kept));
                    super::publish_saved(&mut s.level());
                    assert!(s.entity_data[&kept].contains_key(&super::SAVED_KINETICS.into()));
                    {
                        let mut lv = s.level();
                        for pos in [kept, other] {
                            super::set_speeds(&mut lv, pos, Some([16.0, 0.0]), Some((16.0, false)));
                        }
                    }
                    let has = |pos, key: &str| s.entity_data[&pos].contains_key(&key.into());
                    assert!(has(kept, super::SPEEDS));
                    // The other type keeps its own data only: neither speeds, republished
                    // fields nor KineticState are written in.
                    assert!(!has(other, super::SPEEDS));
                    assert!(!has(other, super::SAVED_KINETICS));
                    assert_eq!(s.entity_data[&other].len(), 1);
                });
            },
        );
    }

    /// A client makes a block entity of a block's own type only.
    #[test]
    fn a_board_of_create_s_own_type_gets_the_kinetic_one_with_its_data() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::{Compound, Tag};

        isolated_assembly(
            "glue::kinetics::saved_state_tests::a_board_of_create_s_own_type_gets_the_kinetic_one_with_its_data",
            || {
                const BOARD: &str =
                    "create:display_board[down=false,facing=south,up=false,waterlogged=false]";
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(BOARD, 0)], super::register_kinetics);
                let (at, kinetic) = ([0, 64, 0], super::kind().unwrap());
                let ours =
                    |t: &&(&str, &[super::Block])| t.1.iter().any(|b| super::keeps_state(*b));
                let mut names = super::Block::ENTITY_TYPES.iter().filter(ours).map(|t| t.0);
                let owns = [
                    "bogey",
                    "clipboard",
                    "copycat",
                    "creative_crate",
                    "item_hatch",
                    "placard",
                    "schematic_table",
                    "schematicannon",
                    "sliding_door",
                    "table_cloth",
                    "toolbox",
                ];
                for own in owns {
                    assert!(names.clone().all(|name| name != own), "{own}");
                }
                let board = names.position(|name| name == "flap_display").unwrap();
                let creates = super::CREATE_TYPES.get().unwrap()[board].0;
                let data = Compound::from([("XSize".into(), Tag::Int(2))]);
                s.with_entity(at, BOARD, kinetic, data.clone());
                s.set_entity_kind(at, creates);
                with_test_world(world, || {
                    let kind = |s: &mut TestServer| {
                        let lv = s.level();
                        let entity = lv.host.block_entity(lv.level, at).unwrap();
                        entity.kind(&*lv.host)
                    };
                    assert_eq!(kind(&mut s), Some(creates));
                    crate::glue::world::note_level(s.level().level, 0);
                    crate::glue::told::tests::load(&s, at, creates, &data);
                    super::own_types(&mut s.level());
                    assert_eq!(kind(&mut s), Some(kinetic));
                    assert_eq!(s.entity_data[&at], data);
                    let writes = s.writes.len();
                    super::own_types(&mut s.level());
                    assert_eq!(s.writes.len(), writes, "once");
                });
            },
        );
    }

    /// What Java's Create saved a block with: a vault's stacks, of a block entity of Create's own
    /// type, and a hatch's filter, of the port's type with the same id.
    #[test]
    fn a_block_java_s_create_saved_has_its_contents_at_the_next_tick() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::{Compound, Tag};

        isolated_assembly(
            "glue::kinetics::saved_state_tests::a_block_java_s_create_saved_has_its_contents_at_the_next_tick",
            || {
                const VAULT: &str = "create:item_vault[axis=x,large=false]";
                const HATCH: &str = "create:item_hatch[facing=north,open=false,waterlogged=false]";
                let states = [(VAULT, 0), (HATCH, 0)];
                let (mut s, world) = TestServer::with_create(&states, &[]);
                resolve_block_entity_types(["create:item_hatch"], |_| Some(())).unwrap();
                let hatch = block_entity_type_key("create:item_hatch").unwrap();
                let of = |id: &str, more: Vec<(&str, Tag)>| {
                    let mut all = vec![("id", Tag::String(id.into())), ("count", Tag::Int(1))];
                    all.extend(more);
                    Tag::compound(all)
                };
                let compound = |tag| match tag {
                    Tag::Compound(c) => c,
                    _ => Compound::new(),
                };
                let gem = of("minecraft:diamond", vec![("Slot", Tag::Int(3))]);
                let gone = of("made:gone", vec![("Slot", Tag::Int(4))]);
                let boxed = |slot, inside| {
                    let inside = Tag::compound([("minecraft:container", Tag::List(inside))]);
                    let more = vec![("Slot", slot), ("components", inside)];
                    of("minecraft:shulker_box", more)
                };
                let in_box = |item| Tag::compound([("slot", Tag::Int(0)), ("item", item)]);
                let (one, lost) = (of("minecraft:diamond", vec![]), of("made:gone", vec![]));
                let full = boxed(Tag::Int(5), vec![in_box(one), in_box(lost)]);
                let inside = Tag::compound([("Items", Tag::List(vec![gem, gone, full]))]);
                let vault = compound(Tag::compound([("Inventory", inside)]));
                let deny = || Tag::compound([("create:filter_items_blacklist", Tag::Byte(1))]);
                let filter = of("create:filter", vec![("components", deny())]);
                let hatched = compound(Tag::compound([("Filter", filter)]));
                let (a, b) = ([0, 64, 0], [4, 64, 0]);
                let mut names = (super::Block::ENTITY_TYPES.iter())
                    .filter(|t| t.1.iter().any(|b| super::keeps_state(*b)));
                let kind = names.position(|t| t.0 == "item_vault").unwrap();
                let javas = super::CREATE_TYPES.get().unwrap()[kind].0;
                s.with_entity(a, VAULT, super::kind().unwrap(), vault.clone());
                s.set_entity_kind(a, javas);
                s.with_entity(b, HATCH, hatch, hatched.clone());
                with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    crate::glue::told::tests::load(&s, a, javas, &vault);
                    crate::glue::told::tests::load(&s, b, hatch, &hatched);
                    // Saved before its next tick, it is as it came.
                    let lv = s.level();
                    let entity = lv.host.block_entity(lv.level, b).unwrap();
                    let kept = crate::glue::entity_data::saved(&lv, b, entity);
                    assert_eq!(kept, Some(hatched.clone()));
                    super::own_types(&mut s.level());
                    let gem = of("minecraft:diamond", vec![("Slot", Tag::Byte(3))]);
                    let items = s.entity_data[&a].get(&"Items".into());
                    // The game writes no count of 1 in a box.
                    let one = Tag::compound([("id", Tag::String("minecraft:diamond".into()))]);
                    let full = boxed(Tag::Byte(5), vec![in_box(one)]);
                    assert_eq!(items, Some(&Tag::List(vec![gem, full])));
                    let custom = [("minecraft:custom_data", deny())];
                    let components = ("components", Tag::compound(custom));
                    let filter = of("create:filter", vec![components]);
                    let own = s.entity_data[&b].clone();
                    assert_eq!(own.get(&"HatchFilter".into()), Some(&filter));
                    assert_eq!(own.get(&"create:fields".into()), Some(&Tag::Byte(1)));
                    assert!(
                        !crate::glue::entity_data::unread(0, b),
                        "read before its tick"
                    );
                    let writes = s.writes.len();
                    super::own_types(&mut s.level());
                    assert_eq!(s.writes.len(), writes, "once");
                    assert_eq!(s.entity_data[&b], own);
                });
            },
        );
    }

    /// The game tells the mod of no data the mod itself writes: a depot's motion is given to it.
    #[test]
    fn an_ejector_of_java_s_create_keeps_what_was_sliding_in_and_a_vault_drops_what_has_no_slot() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::{Compound, Tag};

        isolated_assembly(
            "glue::kinetics::saved_state_tests::an_ejector_of_java_s_create_keeps_what_was_sliding_in_and_a_vault_drops_what_has_no_slot",
            || {
                const EJECTOR: &str = "create:weighted_ejector[facing=north,waterlogged=false]";
                const VAULT: &str = "create:item_vault[axis=x,large=false]";
                let states = [(EJECTOR, 0), (VAULT, 0)];
                let (mut s, world) = TestServer::with_create(&states, &["minecraft:diamond"]);
                s.saves_apart = true;
                let gems = |count, more: Vec<(&str, Tag)>| {
                    let id = ("id", Tag::String("minecraft:diamond".into()));
                    let all = [id, ("count", Tag::Int(count))];
                    Tag::compound(all.into_iter().chain(more))
                };
                let sliding = |count| {
                    Tag::compound([
                        ("Item", gems(count, vec![])),
                        ("Pos", Tag::Float(0.25f32.to_bits())),
                        ("InDirection", Tag::Int(5)),
                    ])
                };
                let ejector = Compound::from([
                    ("HeldItem".into(), sliding(9)),
                    ("Incoming".into(), Tag::List(vec![sliding(3)])),
                ]);
                let slots = (0..22).map(|n| gems(n + 1, vec![("Slot", Tag::Int(n))]));
                let inside = [
                    ("Size", Tag::Int(40)),
                    ("Items", Tag::List(slots.collect())),
                ];
                let vault = Compound::from([("Inventory".into(), Tag::compound(inside))]);
                let (a, b) = ([0, 64, 0], [4, 64, 0]);
                let kinds = || {
                    (super::Block::ENTITY_TYPES.iter())
                        .filter(|t| t.1.iter().any(|b| super::keeps_state(*b)))
                };
                let came = [
                    (a, EJECTOR, "weighted_ejector", ejector),
                    (b, VAULT, "item_vault", vault),
                ];
                let came = came.map(|(at, state, id, data)| {
                    let kind = kinds().position(|t| t.0 == id).unwrap();
                    let javas = super::CREATE_TYPES.get().unwrap()[kind].0;
                    s.with_entity(at, state, super::kind().unwrap(), data.clone());
                    s.set_entity_kind(at, javas);
                    (at, javas, data)
                });
                with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    super::with_world(|w| w.dims[0].depots.insert(a, None));
                    for (at, javas, data) in &came {
                        crate::glue::told::tests::load(&s, *at, *javas, data);
                    }
                    super::own_types(&mut s.level());
                    let (held, coming) = super::with_world(|w| {
                        let held = w.dims[0].depots[&a].map(|held| held.position);
                        (held, w.depot_incoming(0, a).to_vec())
                    })
                    .unwrap();
                    assert_eq!(held, Some(0.25));
                    assert_eq!(coming.len(), 1);
                    assert_eq!((coming[0].count, coming[0].motion.position), (3, 0.25));
                    let dropped: Vec<_> = (s.summons.iter())
                        .map(|(kind, _, nbt)| {
                            let item = nbt.get(&"Item".into()).cloned();
                            (kind.as_str(), item, nbt.get(&"Age".into()).cloned())
                        })
                        .collect();
                    let of = |n| {
                        let age = Some(Tag::Short(-32768));
                        ("minecraft:item", Some(gems(n, vec![])), age)
                    };
                    assert_eq!(dropped, [of(21), of(22)]);
                    let own = &s.entity_data[&b];
                    let left = create_engine::java_contents::SPILL;
                    assert!(!own.contains_key(&left.into()), "{own:?}");
                });
            },
        );
    }

    #[test]
    fn what_waits_for_its_tick_is_forgotten_with_the_world() {
        super::unmarked(0, [1, 2, 3], crate::platform::Compound::new());
        assert!(super::is_unmarked(0, [1, 2, 3]));
        super::clear();
        assert!(!super::is_unmarked(0, [1, 2, 3]));
    }

    #[test]
    fn a_cannon_without_items_is_read_for_its_fuel() {
        use super::Block;
        use crate::glue::schematics::holds_javas;
        use crate::platform::{Compound, Tag};

        let options = Tag::compound([("replace_mode", Tag::Int(3))]);
        let java = Compound::from([
            ("Options".into(), options),
            ("RemainingFuel".into(), Tag::Int(321)),
        ]);
        assert!(holds_javas(Block::Schematicannon, &java));
        let own = Compound::from([("Schematicannon".into(), Tag::List(vec![]))]);
        assert!(!holds_javas(Block::Schematicannon, &own));
    }

    #[test]
    fn a_cannon_s_shot_without_its_block_here_comes_back_as_its_item() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::{Compound, Tag};

        isolated_assembly(
            "glue::kinetics::saved_state_tests::a_cannon_s_shot_without_its_block_here_comes_back_as_its_item",
            || {
                const CANNON: &str = "create:schematicannon";
                const DEPOT: &str = "create:depot[waterlogged=false]";
                let states = [(CANNON, 0), (DEPOT, 0)];
                let (mut s, world) = TestServer::with_create(&states, &["minecraft:diamond"]);
                s.saves_apart = true;
                resolve_block_entity_types([CANNON], |_| Some(())).unwrap();
                let kind = block_entity_type_key(CANNON).unwrap();
                let stack = |count| {
                    let id = ("id", Tag::String("minecraft:diamond".into()));
                    Tag::compound([id, ("count", Tag::Int(count))])
                };
                let shot = |name: &str, count| {
                    let props = [("waterlogged", "false"), ("shape", "bent")];
                    let props = props.map(|(k, v)| (k, Tag::String(v.into())));
                    let state = [
                        ("Name", Tag::String(name.into())),
                        ("Properties", Tag::compound(props)),
                    ];
                    Tag::compound([
                        ("BlockState", Tag::compound(state)),
                        ("Stack", stack(count)),
                        ("Target", Tag::IntArray(vec![5, 71, 6])),
                        ("TicksLeft", Tag::Int(12)),
                        ("TotalTicks", Tag::Int(40)),
                    ])
                };
                let flying = vec![shot("create:depot", 1), shot("made:gone", 7)];
                let options = Tag::compound([("replace_mode", Tag::Int(3))]);
                let data = Compound::from([
                    ("Options".into(), options),
                    ("FlyingBlocks".into(), Tag::List(flying)),
                ]);
                let at = [0, 64, 0];
                s.with_entity(at, CANNON, kind, data.clone());
                with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    crate::glue::told::tests::load(&s, at, kind, &data);
                    super::own_types(&mut s.level());
                    super::own_types(&mut s.level());
                    let dropped: Vec<_> = (s.summons.iter())
                        .map(|(_, _, nbt)| nbt.get(&"Item".into()).cloned())
                        .collect();
                    assert_eq!(dropped, [Some(stack(7))], "once");
                    let own = &s.entity_data[&at];
                    let left = create_engine::java_contents::SPILL;
                    assert!(!own.contains_key(&left.into()), "{own:?}");
                    let Some(Tag::List(cannons)) = own.get(&"Schematicannon".into()) else {
                        panic!("{own:?}");
                    };
                    let Tag::Compound(cannon) = &cannons[0] else {
                        panic!("{own:?}");
                    };
                    let Some(Tag::List(flying)) = cannon.get(&"FlyingBlocks".into()) else {
                        panic!("{own:?}");
                    };
                    assert_eq!(flying.len(), 1);
                    let Tag::Compound(shot) = &flying[0] else {
                        panic!("{own:?}");
                    };
                    let state = shot.get(&"BlockState".into());
                    assert_eq!(state, Some(&Tag::String(DEPOT.into())));
                });
            },
        );
    }

    #[test]
    fn what_a_block_of_the_port_s_still_has_of_java_s_is_not_read_again() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::{Compound, Tag};

        isolated_assembly(
            "glue::kinetics::saved_state_tests::what_a_block_of_the_port_s_still_has_of_java_s_is_not_read_again",
            || {
                const CANNON: &str = "create:schematicannon";
                let (mut s, world) = TestServer::with_create(&[(CANNON, 0)], &[]);
                resolve_block_entity_types([CANNON], |_| Some(())).unwrap();
                let kind = block_entity_type_key(CANNON).unwrap();
                let shot = Tag::compound([("Target", Tag::IntArray(vec![5, 71, 6]))]);
                let java = Compound::from([
                    (
                        "Options".into(),
                        Tag::compound([("replace_mode", Tag::Int(3))]),
                    ),
                    ("FlyingBlocks".into(), Tag::List(vec![shot])),
                ]);
                let mut own = java.clone();
                own.insert(crate::glue::entity_data::MARKER.into(), Tag::Byte(1));
                let at = [0, 64, 0];
                s.with_entity(at, CANNON, kind, java.clone());
                with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    crate::glue::told::tests::load(&s, at, kind, &own);
                    assert!(!super::is_unmarked(0, at));
                    crate::glue::told::tests::load(&s, at, kind, &java);
                    assert!(super::is_unmarked(0, at));
                });
            },
        );
    }

    #[test]
    fn a_stack_the_game_set_aside_gets_its_slot() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::{Compound, Tag};

        isolated_assembly(
            "glue::kinetics::saved_state_tests::a_stack_the_game_set_aside_gets_its_slot",
            || {
                const CHUTE: &str = "create:chute[facing=down,shape=normal,waterlogged=false]";
                let (mut s, world) = TestServer::with_create(&[(CHUTE, 0)], &["minecraft:diamond"]);
                let at = [0, 64, 0];
                let holds = |count| {
                    let gem = Tag::compound([
                        ("id", Tag::String("minecraft:diamond".into())),
                        ("count", Tag::Int(count)),
                        ("Slot", Tag::Byte(0)),
                    ]);
                    Compound::from([("Items".into(), Tag::List(vec![gem]))])
                };
                s.container(at, CHUTE, 1);
                s.whole_transactions = true;
                with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    super::claim_slots(&mut s.level(), at, &holds(3));
                    let gems = s.stack("minecraft:diamond", 3);
                    assert_eq!(s.barrel_slot(at), Some(&gems));
                    super::claim_slots(&mut s.level(), at, &holds(5));
                    assert_eq!(s.barrel_slot(at), Some(&gems), "one it read stays");
                });
            },
        );
    }

    #[test]
    fn a_loaded_part_is_written_only_where_it_differs_from_what_it_holds() {
        use crate::glue::trains::test_server::{SHAFT_X, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::{Compound, Tag};

        isolated_assembly(
            "glue::kinetics::saved_state_tests::a_loaded_part_is_written_only_where_it_differs_from_what_it_holds",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(SHAFT_X, 0)], |_| {});
                let at = [0, 64, 0];
                s.place(at, SHAFT_X);
                s.stand_entity(at);
                with_test_world(world, || {
                    s.entity_data.insert(at, Compound::new());
                    let comes = |s: &mut TestServer| {
                        with_world(|w| w.dims[0] = Default::default());
                        let lv = s.level();
                        let entity = lv.host.block_entity(lv.level, at).unwrap();
                        super::entity_came(&mut *lv.host, entity);
                    };
                    let writes = |s: &mut TestServer| {
                        super::set_speeds(&mut s.level(), at, Some([0.0; 2]), Some((0.0, false)));
                        super::publish_saved(&mut s.level());
                    };
                    comes(&mut s);
                    writes(&mut s);
                    let whole = s.entity_data[&at].clone();
                    assert!(whole.contains_key(&super::SPEEDS.into()));
                    assert!(whole.contains_key(&super::SAVED_KINETICS.into()));

                    // Emptied behind the mod's back, it stays so: nothing was written.
                    comes(&mut s);
                    s.entity_data.insert(at, Compound::new());
                    writes(&mut s);
                    assert_eq!(s.entity_data[&at], Compound::new());

                    // What it holds is another thing by then, or was another from the start.
                    s.entity_data.insert(at, whole.clone());
                    comes(&mut s);
                    s.entity_data.insert(at, Compound::new());
                    let level = s.level().level;
                    super::data_loaded(level, at);
                    writes(&mut s);
                    assert_eq!(s.entity_data[&at], whole);
                    let mut older = whole.clone();
                    older.insert(super::THEORY.into(), Tag::Float(8f32.to_bits()));
                    s.entity_data.insert(at, older);
                    comes(&mut s);
                    writes(&mut s);
                    assert_eq!(s.entity_data[&at], whole);
                });
            },
        );
    }

    #[test]
    fn draw_turning_draws_aliased_shaft_and_large_cog_with_their_own_state() {
        use crate::glue::trains::test_server::{SHAFT_X, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::{
            BlockEntityDrawContext, BlockState, CubeFace, FluidBoxOptions, FluidStack,
            ItemDisplayContext, ItemStack, ModelError, ModelPart, ModelRef, RenderTypeRef,
            TerrainModelOptions, Text, TextFormError,
        };

        #[derive(Default)]
        struct Capture(Vec<BlockState>);

        impl BlockEntityDrawContext for Capture {
            fn push(&mut self) {}
            fn pop(&mut self) {}
            fn translate(&mut self, _: [f32; 3]) {}
            fn rotate_about(&mut self, _: [f32; 3], _: f32, _: [f32; 3]) {}
            fn scale(&mut self, _: [f32; 3]) {}
            fn keep(&mut self) {}
            fn partial(&self) -> f32 {
                0.0
            }
            fn game_time(&self) -> i64 {
                0
            }
            fn animation_time(&self) -> f64 {
                0.0
            }
            fn light(&self) -> u32 {
                0
            }
            fn set_light(&mut self, _: u32) {}
            fn level_light(&mut self) {}
            fn unlit(&mut self, _: bool) {}
            fn quad(&mut self, _: &str, _: [[f32; 3]; 4], _: [f32; 4], _: u32) -> bool {
                true
            }
            fn textured_quad(
                &mut self,
                _: RenderTypeRef,
                _: [[f32; 3]; 4],
                _: [[f32; 2]; 4],
                _: u32,
            ) -> bool {
                true
            }
            fn cube(
                &mut self,
                _: [f32; 3],
                _: [f32; 3],
                _: [Option<CubeFace<'_>>; 6],
                _: u32,
            ) -> bool {
                true
            }
            fn block(&mut self, state: BlockState) -> bool {
                self.0.push(state);
                true
            }
            fn item(
                &mut self,
                _: &ItemStack,
                _: ItemDisplayContext,
                _: Option<f32>,
                _: i32,
            ) -> bool {
                true
            }
            fn spin(&mut self, _: [f32; 3], _: [f32; 3], _: f32, _: f32) {}
            fn still(&mut self) {}
            fn model(&mut self, _: ModelRef, _: u32) -> Result<(), ModelError> {
                Ok(())
            }
            fn terrain_model(
                &mut self,
                _: ModelRef,
                _: TerrainModelOptions<'_>,
            ) -> Result<(), ModelError> {
                Ok(())
            }
            fn text(
                &mut self,
                _: &Text,
                _: [f32; 2],
                _: u32,
                _: bool,
                _: Option<u32>,
            ) -> Result<f32, TextFormError> {
                Ok(0.0)
            }
            fn text_width(&self, _: &Text) -> f32 {
                0.0
            }
            fn model_part(&mut self, _: &ModelPart, _: &str, _: u32) -> bool {
                true
            }
            fn fluid_box(&mut self, _: &FluidStack, _: [f32; 6], _: FluidBoxOptions) {}
        }

        isolated_assembly(
            "glue::kinetics::saved_state_tests::draw_turning_draws_aliased_shaft_and_large_cog_with_their_own_state",
            || {
                let extra = [
                    ("mymod:copper_shaft[axis=x,oxidation=weathered]", 0),
                    ("create:large_cogwheel[axis=x]", 0),
                    ("mymod:copper_large_cogwheel[axis=x,oxidation=weathered]", 0),
                    ("create:part_large_cogwheel_shaftless[facing=east]", 0),
                    ("create:part_cogwheel_shaft[facing=east]", 0),
                ];
                let (s, world) =
                    TestServer::with_extra_states(&[], &extra, register_copper_shaft_and_large_cog);
                with_test_world(world, || {
                    let copper_shaft = s.state("mymod:copper_shaft[axis=x,oxidation=weathered]");
                    let create_shaft = s.state(SHAFT_X);
                    let mut cap = Capture::default();
                    let d = Draw {
                        slot: 0,
                        model: Model::Own,
                        axis: Axis::X,
                        rpm: 16.0,
                        phase: 0.0,
                    };
                    draw_turning(&mut cap, Block::Shaft, copper_shaft, &d);
                    assert_eq!(cap.0, vec![copper_shaft]);
                    assert_ne!(cap.0, vec![create_shaft]);

                    // Aliased large cogwheel draws its own state at large-cog phase, not Create's
                    // shaftless spruce partial + cog shaft; Create's own still draws both partials.
                    let copper_large =
                        s.state("mymod:copper_large_cogwheel[axis=x,oxidation=weathered]");
                    let info = create_engine::parts::StateInfo {
                        axis: Some(Axis::X),
                        ..Default::default()
                    };
                    let mut cap = Capture::default();
                    let aliased_large_cog =
                        states::aliased(copper_large) == Some(Block::LargeCogwheel);
                    assert!(aliased_large_cog);
                    for d in client::draws_from_source(
                        Block::LargeCogwheel,
                        &info,
                        [0, 64, 0],
                        [16.0, 0.0],
                        None,
                    )
                    .into_iter()
                    .filter_map(|d| alias_draw(aliased_large_cog, d))
                    {
                        draw_turning(&mut cap, Block::LargeCogwheel, copper_large, &d);
                    }
                    assert_eq!(cap.0, vec![copper_large]);
                });
            },
        );
    }

    #[test]
    fn alias_with_keep_own_renderer_skips_creates_draw_but_keeps_sync() {
        use crate::api::blocks::{AliasOptions, acts_as_with};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::{
            BlockEntityDrawContext, BlockState, CubeFace, FluidBoxOptions, FluidStack,
            ItemDisplayContext, ItemStack, ModelError, ModelPart, ModelRef, RenderTypeRef,
            TerrainModelOptions, Text, TextFormError,
        };

        struct Client;
        crate::platform::__mod_api_impl_host_areas!(Client);
        crate::platform::__mod_api_impl_client_host_areas!(Client, except(client_view));
        impl crate::platform::Host for Client {}
        impl ClientHost for Client {}
        impl crate::platform::prelude::ClientViewClientHost for Client {
            fn tick_rate(&self) -> Option<crate::platform::ClientTickRate> {
                None
            }
            fn crosshair_target(&self) -> Option<crate::platform::CrosshairTarget> {
                None
            }
        }

        #[derive(Default)]
        struct Capture {
            blocks: Vec<BlockState>,
            kept: usize,
        }

        impl BlockEntityDrawContext for Capture {
            fn push(&mut self) {}
            fn pop(&mut self) {}
            fn translate(&mut self, _: [f32; 3]) {}
            fn rotate_about(&mut self, _: [f32; 3], _: f32, _: [f32; 3]) {}
            fn scale(&mut self, _: [f32; 3]) {}
            fn keep(&mut self) {
                self.kept += 1;
            }
            fn partial(&self) -> f32 {
                0.0
            }
            fn game_time(&self) -> i64 {
                0
            }
            fn animation_time(&self) -> f64 {
                0.0
            }
            fn light(&self) -> u32 {
                0
            }
            fn set_light(&mut self, _: u32) {}
            fn level_light(&mut self) {}
            fn unlit(&mut self, _: bool) {}
            fn quad(&mut self, _: &str, _: [[f32; 3]; 4], _: [f32; 4], _: u32) -> bool {
                true
            }
            fn textured_quad(
                &mut self,
                _: RenderTypeRef,
                _: [[f32; 3]; 4],
                _: [[f32; 2]; 4],
                _: u32,
            ) -> bool {
                true
            }
            fn cube(
                &mut self,
                _: [f32; 3],
                _: [f32; 3],
                _: [Option<CubeFace<'_>>; 6],
                _: u32,
            ) -> bool {
                true
            }
            fn block(&mut self, state: BlockState) -> bool {
                self.blocks.push(state);
                true
            }
            fn item(
                &mut self,
                _: &ItemStack,
                _: ItemDisplayContext,
                _: Option<f32>,
                _: i32,
            ) -> bool {
                true
            }
            fn spin(&mut self, _: [f32; 3], _: [f32; 3], _: f32, _: f32) {}
            fn still(&mut self) {}
            fn model(&mut self, _: ModelRef, _: u32) -> Result<(), ModelError> {
                Ok(())
            }
            fn terrain_model(
                &mut self,
                _: ModelRef,
                _: TerrainModelOptions<'_>,
            ) -> Result<(), ModelError> {
                Ok(())
            }
            fn text(
                &mut self,
                _: &Text,
                _: [f32; 2],
                _: u32,
                _: bool,
                _: Option<u32>,
            ) -> Result<f32, TextFormError> {
                Ok(0.0)
            }
            fn text_width(&self, _: &Text) -> f32 {
                0.0
            }
            fn model_part(&mut self, _: &ModelPart, _: &str, _: u32) -> bool {
                true
            }
            fn fluid_box(&mut self, _: &FluidStack, _: [f32; 6], _: FluidBoxOptions) {}
        }

        isolated_assembly(
            "glue::kinetics::saved_state_tests::alias_with_keep_own_renderer_skips_creates_draw_but_keeps_sync",
            || {
                let extra = [
                    ("create:shaft[axis=x,waterlogged=false]", 0),
                    ("mymod:own_shaft[axis=x,waterlogged=false]", 0),
                    ("mymod:default_shaft[axis=x,waterlogged=false]", 0),
                ];
                let (s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    register_kinetics(r);
                    let shared = r
                        .block_entity_type("mymod:shared")
                        .blocks(&["mymod:own_shaft", "mymod:default_shaft"])
                        .build();
                    assert_eq!(
                        acts_as_with(
                            r,
                            "mymod:own_shaft",
                            &shared,
                            "create:shaft",
                            AliasOptions::new().keep_own_renderer(),
                        ),
                        Ok(())
                    );
                    assert_eq!(
                        acts_as_with(
                            r,
                            "mymod:default_shaft",
                            &shared,
                            "create:shaft",
                            AliasOptions::new(),
                        ),
                        Ok(())
                    );
                });
                with_test_world(world, || {
                    let own = s.state("mymod:own_shaft[axis=x,waterlogged=false]");
                    let default = s.state("mymod:default_shaft[axis=x,waterlogged=false]");
                    let nbt = Compound::from([(
                        SPEEDS.into(),
                        Tag::IntArray(vec![32.0_f32.to_bits() as i32, 0]),
                    )]);
                    let detached =
                        crate::platform::DetachedBlockEntityData::new("mymod:shared", &nbt);

                    // Populate client state table with the server's registered states before calling `submit`.
                    assert!(super::super::client_state(&s, own).is_some());
                    let client = Client;

                    crate::glue::nearby::tell([0, 64, 0]);

                    // Create's draw skips `own` (and does not call `keep()`), while drawing `default`.
                    let mut cap = Capture::default();
                    let event = crate::glue::Submit::standing(
                        [0, 64, 0],
                        "mymod:own_shaft",
                        own,
                        detached.view(),
                        &mut cap,
                    );
                    assert!(event.is_none());
                    assert!(cap.blocks.is_empty());
                    assert_eq!(cap.kept, 0);

                    let mut cap = Capture::default();
                    let mut event = crate::glue::Submit::standing(
                        [1, 64, 0],
                        "mymod:default_shaft",
                        default,
                        detached.view(),
                        &mut cap,
                    )
                    .expect("Create draws the default alias");
                    KineticEntity.submit(&client, &mut event);
                    assert_eq!(cap.blocks, vec![default]);
                    assert_eq!(cap.kept, 1);

                    // What the sections show of a track isn't kept, so it is asked for its crack.
                    crate::glue::trains::curve_sections::hold([1, 64, 0]);
                    let mut cap = Capture::default();
                    let mut event = crate::glue::Submit::standing(
                        [1, 64, 0],
                        "mymod:default_shaft",
                        default,
                        detached.view(),
                        &mut cap,
                    )
                    .unwrap();
                    KineticEntity.submit(&client, &mut event);
                    assert_eq!((cap.blocks.len(), cap.kept), (0, 0));

                    // Update-tag sync still emits what `own` holds, and no word of the keys it never had.
                    let synced = KineticEntity::update_tag([0, 64, 0], &nbt).expect("update tag");
                    assert_eq!(synced, nbt);
                });
            },
        );
    }
}
