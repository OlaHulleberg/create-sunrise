//! Other mods' filter slots (`FilteringBehaviour`), registered with `create::api::filter_slot`.
//! The filter and its amount live in the addon's own block entity, under Java's keys; Create's
//! part on its type sends them to clients, draws the filter and drops a filter item with the
//! block. The clicks come through `values` and `board`, the clipboard's through
//! `redstone::clipboard_values`, a schematic's through `schematics::saved_data`.

use super::addon_settings::{ActiveFn, ValueBoxPlacement, ValueQuery};
use crate::api::filter::CompiledFilter;
use crate::glue::addon_calls::Role;
use crate::glue::items::{self, filters};
use crate::glue::logistics::amount as amounts;
use crate::glue::names::Named as _;
use crate::glue::server::ServerLevel;
use crate::glue::states;
use crate::platform::{
    BlockEntityOnLoadEvent, BlockEntityPart, BlockEntityPartError, BlockEntityRef,
    BlockEntitySubmitEvent, BlockEntityTypeKey, BlockEntityUpdateTagEvent, BlockPart, BlockState,
    ClientHost, Compound, FluidStack, Hand, Host, ItemStack, LevelRandomHost, LevelRef, PlayerRef,
    PreRemoveSideEffectsEvent, Registrar, ServerHost, Tag,
};
use create_engine::board::{self, Settings};
use create_engine::filter_box::Pose;
use create_engine::kinetics::Dir;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// The key the filter is saved under in the block entity's data, as a stack; an empty compound for
/// none (`FilteringBehaviour.write`).
pub const FILTER_KEY: &str = "Filter";
/// The key the amount is saved under (`FilteringBehaviour.write`); 0 is the filter's stack size.
pub const AMOUNT_KEY: &str = "FilterAmount";
/// The key that says whether the amount is a most (`FilteringBehaviour.write`).
pub const UP_TO_KEY: &str = "UpTo";

/// The keys of a slot in its block entity's data.
pub(crate) const KEYS: [&str; 3] = [FILTER_KEY, AMOUNT_KEY, UP_TO_KEY];

/// What a filter slot is called in its hover tip (`FilteringBehaviour.getLabel`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum FilterLabel {
    /// "Filter".
    #[default]
    Items,
    /// "Recipe Filter" (`forRecipes`).
    Recipes,
    /// "Fluid Filter" (`forFluids`).
    Fluids,
    /// The addon's own (`setLabel`).
    Custom(String),
}

/// What a slot is asked to take (`FilteringBehaviour.withPredicate`).
#[non_exhaustive]
pub struct FilterCandidate<'a> {
    /// The server.
    pub host: &'a dyn ServerHost,
    /// The level containing the slot's block.
    pub level: LevelRef,
    /// The block's position.
    pub pos: [i32; 3],
    /// The stack, a filter item as one of it.
    pub stack: &'a ItemStack,
}

/// Whether a slot takes a stack (`withPredicate`). Not asked for an empty hand, which always
/// clears the slot.
pub type AcceptsFn = fn(&FilterCandidate<'_>) -> bool;

/// Context passed to a slot's callback when its filter is set (`FilteringBehaviour.withCallback`).
#[non_exhaustive]
pub struct FilterChange<'a> {
    host: &'a mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    filter: Option<&'a ItemStack>,
}

impl FilterChange<'_> {
    /// The server, read-only.
    pub fn host(&self) -> &dyn ServerHost {
        self.host
    }

    /// The server, to update neighbours, block state or block entity data.
    pub fn host_mut(&mut self) -> &mut dyn ServerHost {
        self.host
    }

    /// The level containing the slot's block.
    pub fn level(&self) -> LevelRef {
        self.level
    }

    /// The block's position.
    pub fn pos(&self) -> [i32; 3] {
        self.pos
    }

    /// The filter set, `None` for a slot cleared.
    pub fn filter(&self) -> Option<&ItemStack> {
        self.filter
    }
}

/// Hears a filter set in the slot (`withCallback`): by a click, a paste or [`set_filter`], the
/// same one again too. Runs once the filter is stored, before the block entity is synced. A
/// change of the amount alone isn't told, as in Create.
pub type FilterChangeFn = fn(&mut FilterChange<'_>);

/// A block's filter slot (`FilteringBehaviour`'s constructor and builder methods).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct FilterSlotSpec {
    /// Where the slot sits and which sides have it (`ValueBoxTransform.Sided`).
    pub placement: ValueBoxPlacement,
    /// Its name in the hover tip.
    pub label: FilterLabel,
    /// What it takes (`withPredicate`); `None` takes anything.
    pub accepts: Option<AcceptsFn>,
    /// When it is there (`onlyActiveWhen`); `None` is always. An inactive slot isn't drawn or
    /// clicked and lets everything through.
    pub active: Option<ActiveFn>,
    /// When its amount board shows (`showCount`, `showCountWhen`); `None` is never. A filter that
    /// doesn't stack never shows it.
    pub show_count: Option<ActiveFn>,
    /// Hears a filter set (`withCallback`).
    pub on_change: Option<FilterChangeFn>,
}

impl FilterSlotSpec {
    /// A slot at `placement` that takes anything, named "Filter", always active and without an
    /// amount.
    pub fn new(placement: ValueBoxPlacement) -> Self {
        Self {
            placement,
            label: FilterLabel::Items,
            accepts: None,
            active: None,
            show_count: None,
            on_change: None,
        }
    }

    /// Names the slot (`forRecipes`, `forFluids`, `setLabel`).
    pub fn with_label(mut self, label: FilterLabel) -> Self {
        self.label = label;
        self
    }

    /// Takes only what `accepts` answers true for (`withPredicate`).
    pub fn with_predicate(mut self, accepts: AcceptsFn) -> Self {
        self.accepts = Some(accepts);
        self
    }

    /// Makes the slot active only while `active` answers true (`onlyActiveWhen`).
    pub fn with_active(mut self, active: ActiveFn) -> Self {
        self.active = Some(active);
        self
    }

    /// Always shows the amount board (`showCount`).
    pub fn with_show_count(self) -> Self {
        self.with_show_count_when(|_| true)
    }

    /// Shows the amount board while `show_count` answers true (`showCountWhen`).
    pub fn with_show_count_when(mut self, show_count: ActiveFn) -> Self {
        self.show_count = Some(show_count);
        self
    }

    /// Calls `on_change` when a filter is set (`withCallback`).
    pub fn with_on_change(mut self, on_change: FilterChangeFn) -> Self {
        self.on_change = Some(on_change);
        self
    }
}

/// The filter item saved in `data`, if it holds one, without the game at hand.
fn filter_item_in(data: &Compound) -> Option<ItemStack> {
    let Some(Tag::Compound(saved)) = data.get(&FILTER_KEY.into()) else {
        return None;
    };
    let Some(Tag::String(id)) = saved.get(&"id".into()) else {
        return None;
    };
    let id = id.to_string_lossy();
    create_engine::filter::FilterItem::of(&id)?;
    let mut stack = crate::glue::processing::stacks::known_stack(&id, 1)?;
    if let Some(Tag::Compound(patch)) = saved.get(&"components".into()) {
        stack.set_components(patch.clone()).ok()?;
    }
    Some(stack)
}

/// How much a slot's block takes at once (`FilteringBehaviour.getAmount`, `upTo`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FilterAmount {
    /// The count, 1 or more.
    pub count: i32,
    /// Whether that is the most ("Up to"), or what it takes or nothing ("Exactly").
    pub up_to: bool,
}

/// Why a filter slot was refused, or couldn't be set.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FilterSlotError {
    /// The block id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path).
    InvalidId { id: String },
    /// The block is in a namespace whose blocks Create or the game decide (`create:`,
    /// `minecraft:`).
    ReservedNamespace { id: String },
    /// The block acts as one of Create's (`acts_as`), or its block entity type is Create's own.
    ActsAsCreate { id: String },
    /// The block or its block entity type has another addon role a filter slot can't share.
    ConflictingRole { id: String },
    /// The slot's offset or scale isn't finite, or the scale isn't positive.
    InvalidPlacement,
    /// The game refused Create's part on the block entity type.
    BlockEntityPart(BlockEntityPartError),
    /// The block at the position has no filter slot.
    NotRegistered,
    /// The block or its block entity is unavailable.
    Unavailable,
    /// The slot doesn't take the stack (`withPredicate`).
    Refused,
}

impl std::fmt::Display for FilterSlotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced block id"),
            Self::ReservedNamespace { id } => {
                write!(f, "`{id}` is in a namespace Create or the game decides")
            }
            Self::ActsAsCreate { id } => write!(
                f,
                "`{id}` or its block entity type acts as one of Create's blocks"
            ),
            Self::ConflictingRole { id } => write!(
                f,
                "`{id}` or its block entity type already has another addon role"
            ),
            Self::InvalidPlacement => write!(
                f,
                "filter slot placement must have finite offsets and a finite positive scale"
            ),
            Self::BlockEntityPart(e) => write!(f, "the block entity type refused the slot: {e:?}"),
            Self::NotRegistered => write!(f, "block has no registered filter slot"),
            Self::Unavailable => write!(f, "block entity is unavailable"),
            Self::Refused => write!(f, "the filter slot doesn't take this stack"),
        }
    }
}

impl std::error::Error for FilterSlotError {}

/// A registered slot, shared between lookups.
struct Registered {
    block: String,
    spec: FilterSlotSpec,
    kind: BlockEntityTypeKey,
}

impl Registered {
    /// Calls one of the spec's callbacks. The slot is one registration: a panic in any of them
    /// drops it whole.
    fn call<R>(&self, name: &str, callback: impl FnOnce() -> R) -> Option<R> {
        Role::FilterSlot.call(&*self.block, name, callback)
    }

    fn is_active(&self, query: &ValueQuery<'_>) -> bool {
        self.spec
            .active
            .is_none_or(|f| self.call("active", || f(query)) == Some(true))
    }

    fn side_ok(&self, side: Dir, query: &ValueQuery<'_>) -> bool {
        self.call("side_active", || self.spec.placement.side_ok(side, query)) == Some(true)
    }

    fn accepts(&self, candidate: &FilterCandidate<'_>) -> bool {
        self.spec
            .accepts
            .is_none_or(|f| self.call("predicate", || f(candidate)) == Some(true))
    }
}

static SLOTS: RwLock<Vec<Arc<Registered>>> = RwLock::new(Vec::new());
static ANY: AtomicBool = AtomicBool::new(false);
/// The block entity types [`FilterPart`] is on.
static ATTACHED: Mutex<Vec<BlockEntityTypeKey>> = Mutex::new(Vec::new());

fn entry_of(block: &str) -> Option<Arc<Registered>> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let slots = SLOTS.read().unwrap_or_else(|e| e.into_inner());
    slots.iter().find(|s| s.block == block).cloned()
}

/// Whether `block` is registered with a filter slot, dropped after a panic or not.
pub(crate) fn is_registered_id(block: &str) -> bool {
    entry_of(block).is_some()
}

/// Whether a block registered with a filter slot has block entity type `kind`.
pub(crate) fn has_type(kind: &BlockEntityTypeKey) -> bool {
    ANY.load(Ordering::Acquire)
        && SLOTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|s| s.kind == *kind)
}

/// Registers the filter slot of `block`, whose block entity type is `kind`
/// (`FilteringBehaviour`). Call it from `Hooks::register` on both sides, after declaring the block
/// and `kind`, which must list `block`.
///
/// The filter lives in the block entity's data, so a block without one of type `kind` has no slot.
/// Create attaches a part to `kind` that syncs the slot, draws it and drops a filter item with the
/// block; a block entity with an update tag of its own attaches its part first and puts
/// [`synced_keys`] in the tag. Several blocks may share a `kind`.
///
/// Registering `block` again replaces its slot. Refused are malformed ids, ids in `create:` or
/// `minecraft:`, blocks acting as one of Create's, and blocks or types with another addon role
/// their block entity can't share: a scroll value, a kinetic part or forwarder, a hinge, a Redstone
/// Link, a railway edge point, a bogey, a track material, a rope pulley, an encased pole or a
/// bracket. A belt processor, a spouting target and an unpacking block may have a filter slot.
pub fn register_filter_slot(
    r: &mut dyn Registrar,
    block: &str,
    kind: &BlockEntityTypeKey,
    spec: FilterSlotSpec,
) -> Result<(), FilterSlotError> {
    let id = || block.to_owned();
    if !crate::api::is_id(block) {
        return Err(FilterSlotError::InvalidId { id: id() });
    }
    if block.starts_with("create:") || block.starts_with("minecraft:") {
        return Err(FilterSlotError::ReservedNamespace { id: id() });
    }
    if spec.placement.placement().is_err() {
        return Err(FilterSlotError::InvalidPlacement);
    }
    if states::is_alias_name(block) || crate::glue::kinetics::is_kind(Some(*kind)) {
        return Err(FilterSlotError::ActsAsCreate { id: id() });
    }
    if super::addon_settings::has_entity_role(block, kind)
        || super::addon_settings::is_registered_id(block)
        || super::addon_settings::has_type(kind)
    {
        return Err(FilterSlotError::ConflictingRole { id: id() });
    }
    {
        let mut attached = ATTACHED.lock().unwrap_or_else(|e| e.into_inner());
        if !attached.contains(kind) {
            r.block_entity_part(kind, FilterPart)
                .map_err(FilterSlotError::BlockEntityPart)?;
            attached.push(*kind);
        }
    }
    let mut slots = SLOTS.write().unwrap_or_else(|e| e.into_inner());
    slots.retain(|s| s.block != block);
    slots.push(Arc::new(Registered {
        block: id(),
        spec,
        kind: *kind,
    }));
    Role::FilterSlot.registered(block);
    ANY.store(true, Ordering::Release);
    Ok(())
}

/// The filter saved in `data`, if any.
fn stack_in(host: &dyn Host, data: &Compound) -> Option<ItemStack> {
    match data.get(&FILTER_KEY.into()) {
        Some(Tag::Compound(c)) if !c.is_empty() => ItemStack::from_nbt(host, c),
        _ => None,
    }
}

/// `FilteringBehaviour.read`'s `FilterAmount` and `UpTo`.
fn amount_in(data: &Compound) -> board::FilterAmount {
    let int = |key: &str| {
        data.get(&key.into())
            .and_then(super::addon_settings::numeric_int)
            .unwrap_or(0)
    };
    board::FilterAmount::new(int(AMOUNT_KEY).clamp(0, 255) as u8, int(UP_TO_KEY) != 0)
}

/// `getMaxStackSize`: 64 for an empty slot.
fn max_of(host: &dyn Host, stack: Option<&ItemStack>) -> i32 {
    stack.map_or(64, |s| {
        i32::from(crate::glue::logistics::items::stack_limit(
            host,
            &s.item().name(host),
        ))
    })
}

/// The slot of a block standing in a level, on either side, with its block entity's data.
struct Slot {
    entry: Arc<Registered>,
    state: BlockState,
    text: String,
    data: Compound,
    /// The filter's stack size (`getMaxStackSize`).
    max: i32,
}

impl Slot {
    /// The slot of a block in `state` with `data`.
    fn of(host: &dyn Host, state: BlockState, data: Compound) -> Option<Self> {
        let (entry, text) = registered(host, state)?;
        let max = max_of(host, stack_in(host, &data).as_ref());
        Some(Self {
            entry,
            state,
            text,
            data,
            max,
        })
    }

    fn at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Self> {
        let state = level.block_state(host, pos)?;
        registered(host, state)?;
        let entity = host.block_entity(level, pos)?;
        Self::of(host, state, entity.data(host).unwrap_or_default())
    }

    fn at_client(host: &dyn ClientHost, pos: [i32; 3]) -> Option<Self> {
        Self::at(host, host.level(host.dimension())?, pos)
    }

    fn ask<R>(&self, f: impl FnOnce(&ValueQuery<'_>) -> R) -> R {
        let (_, properties) = states::split(&self.text);
        let count = amount_in(&self.data).count(self.max);
        f(&ValueQuery::new(self.state, &properties, &self.data, count))
    }

    fn is_active(&self) -> bool {
        self.ask(|q| self.entry.is_active(q))
    }

    /// `isCountVisible`: the board's top value while it shows.
    fn shown(&self) -> Option<i32> {
        let show = self.entry.spec.show_count?;
        let shown =
            self.max > 1 && self.ask(|q| self.entry.call("show_count", || show(q))) == Some(true);
        shown.then_some(self.max)
    }

    /// The centre of the slot on `side`, where it has one: active, and that side's.
    fn on_side(&self, side: Dir) -> Option<[f64; 3]> {
        self.ask(|q| {
            (self.entry.is_active(q) && self.entry.side_ok(side, q))
                .then(|| self.entry.spec.placement.slot(side, q))
        })
    }

    /// The value box of the slot on `side` (`ValueBoxTransform.Sided.rotate`).
    fn pose_on(&self, side: Dir) -> Option<Pose> {
        let x = match side {
            Dir::Up => 90.0,
            Dir::Down => 270.0,
            _ => 0.0,
        };
        Some(Pose {
            at: self.on_side(side)?.map(|v| v as f32),
            turn: [create_engine::decor::horizontal_angle(side) + 180.0, x, 0.0],
            scale: self.entry.spec.placement.scale,
        })
    }

    /// Whether `local`, in the block, is on the slot of `side` (`testHit`); a fake player (None)
    /// needs no aim.
    fn is_hit(&self, side: Dir, local: Option<[f64; 3]>) -> bool {
        self.on_side(side).is_some_and(|slot| {
            local.is_none_or(|local| {
                board::hits_box_scaled(slot, local, self.entry.spec.placement.scale)
            })
        })
    }
}

/// The slot registered for `state`'s block, unless a panic dropped it, and the state's text.
fn registered(host: &dyn Host, state: BlockState) -> Option<(Arc<Registered>, String)> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let text = host.block_state_string(state)?;
    let block = states::split(&text).0;
    let entry = entry_of(block).filter(|_| !Role::FilterSlot.dropped(block))?;
    Some((entry, text))
}

/// The filter in the slot of the block at `pos` (`FilteringBehaviour.getFilter`), on either side;
/// `None` for an empty slot or a block without one.
pub fn filter(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<ItemStack> {
    stack_in(host, &Slot::at(host, level, pos)?.data)
}

/// [`filter`] compiled, to keep while it stays (until the next change callback, or a load):
/// [`test`] compiles it anew each time. `None` accepts everything, as an inactive slot does,
/// which this doesn't look at.
pub fn compiled(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<CompiledFilter> {
    Some(CompiledFilter::compile(host, &filter(host, level, pos)?))
}

/// How much the slot's block is to take at once (`getAmount`, `upTo`): up to the filter's stack
/// size until a player sets it. It is what was set, whether or not the board shows now; `None` for
/// a block without a slot.
pub fn amount(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<FilterAmount> {
    let slot = Slot::at(host, level, pos)?;
    let amount = amount_in(&slot.data);
    Some(FilterAmount {
        count: amount.count(slot.max),
        up_to: amount.up_to,
    })
}

/// Whether `stack` passes the slot of the block at `pos` (`FilteringBehaviour.test`): anything
/// does with no filter or while the slot is inactive. `None` for a block without a slot. Decide on
/// the server: a client knows no recipes or creative tabs.
pub fn test(host: &dyn Host, level: LevelRef, pos: [i32; 3], stack: &ItemStack) -> Option<bool> {
    passes(host, level, pos, |f| f.test(host, stack))
}

/// Whether `fluid` passes the slot of the block at `pos` (`FilteringBehaviour.test(FluidStack)`),
/// as [`test`] says for an item.
pub fn test_fluid(
    host: &dyn Host,
    level: LevelRef,
    pos: [i32; 3],
    fluid: &FluidStack,
) -> Option<bool> {
    passes(host, level, pos, |f| f.test_fluid(host, fluid))
}

fn passes(
    host: &dyn Host,
    level: LevelRef,
    pos: [i32; 3],
    test: impl FnOnce(&CompiledFilter) -> bool,
) -> Option<bool> {
    let slot = Slot::at(host, level, pos)?;
    if !slot.is_active() {
        return Some(true);
    }
    Some(stack_in(host, &slot.data).is_none_or(|s| test(&CompiledFilter::compile(host, &s))))
}

/// Sets the filter of the block at `pos` (`FilteringBehaviour.setFilter`): a copy of `stack`, a
/// filter item as one of it, or none. Nothing is taken from or given to anyone, so the filter item
/// the slot held is the caller's to give back ([`filter`] first).
pub fn set_filter(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    stack: Option<&ItemStack>,
) -> Result<(), FilterSlotError> {
    let slot = slot_or(&*host, level, pos)?;
    let stack = stack.map(|s| as_filter(&*host, s));
    if !takes(&*host, level, pos, &slot, stack.as_ref()) {
        return Err(FilterSlotError::Refused);
    }
    write_filter(host, level, pos, slot, stack.as_ref())
}

/// Sets the amount of the slot at `pos`, `count` within 1 and the filter's stack size
/// (`FilteringBehaviour.setValueSettings`), without the feedback sound.
pub fn set_amount(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    count: i32,
    up_to: bool,
) -> Result<(), FilterSlotError> {
    let slot = slot_or(&*host, level, pos)?;
    let pick = Settings {
        row: i32::from(!up_to),
        value: count,
    };
    write_amount(host, level, pos, slot, pick).map(|_| ())
}

/// The slot's keys of a block entity's `data` that its clients read, for a block entity that sends
/// an update tag of its own: the game sends the first one the block entity type's parts give, in
/// the order they were attached. So it attaches its part before [`register_filter_slot`] and puts
/// these in its tag. A key that is gone is in the tag as gone. Server side.
pub fn synced_keys(data: &Compound) -> Compound {
    use crate::glue::kinetics::absent;
    KEYS.into_iter()
        .map(|k| {
            (
                k.into(),
                data.get(&k.into()).cloned().unwrap_or_else(absent),
            )
        })
        .collect()
}

fn slot_or(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Result<Slot, FilterSlotError> {
    let state = level
        .block_state(host, pos)
        .ok_or(FilterSlotError::Unavailable)?;
    registered(host, state).ok_or(FilterSlotError::NotRegistered)?;
    Slot::at(host, level, pos).ok_or(FilterSlotError::Unavailable)
}

/// `stack` as a slot holds it: a filter item as one of it (`onShortInteract`'s `setCount(1)`).
fn as_filter(host: &dyn Host, stack: &ItemStack) -> ItemStack {
    let mut stack = stack.clone();
    if crate::api::filter::is_filter_stack(host, &stack) {
        let _ = stack.set_count(1);
    }
    stack
}

/// Whether the slot takes `stack` (`predicate`), and the game can save it.
fn takes(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    slot: &Slot,
    stack: Option<&ItemStack>,
) -> bool {
    stack.is_none_or(|stack| {
        stack.to_nbt(host).is_some()
            && slot.entry.accepts(&FilterCandidate {
                host,
                level,
                pos,
                stack,
            })
    })
}

/// Puts `amount` and `filter` in the block entity's data. The whole data is replaced: a merge
/// would keep what the filter there before had and this one hasn't.
fn store(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    mut data: Compound,
    filter: Option<Compound>,
    amount: board::FilterAmount,
) -> Result<BlockEntityRef, FilterSlotError> {
    let entity = host
        .block_entity(level, pos)
        .ok_or(FilterSlotError::Unavailable)?;
    if let Some(filter) = filter {
        data.insert(FILTER_KEY.into(), Tag::Compound(filter));
    }
    data.insert(AMOUNT_KEY.into(), Tag::Int(i32::from(amount.count)));
    data.insert(UP_TO_KEY.into(), Tag::Byte(i8::from(amount.up_to)));
    entity
        .replace_data_quiet(host, data)
        .map_err(|_| FilterSlotError::Unavailable)?;
    Ok(entity)
}

/// `FilteringBehaviour.setFilter` with a `stack` the slot takes: an exact amount fits the new
/// filter's stack size, then the callback, then clients are told.
fn write_filter(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    slot: Slot,
    stack: Option<&ItemStack>,
) -> Result<(), FilterSlotError> {
    let mut amount = amount_in(&slot.data);
    if stack.is_some() {
        amount = amount.fitted(max_of(&*host, stack));
    }
    let saved = match stack {
        Some(stack) => stack.to_nbt(&*host).ok_or(FilterSlotError::Refused)?,
        None => Compound::new(),
    };
    let entity = store(host, level, pos, slot.data, Some(saved), amount)?;
    if let Some(callback) = slot.entry.spec.on_change {
        let mut change = FilterChange {
            host: &mut *host,
            level,
            pos,
            filter: stack,
        };
        slot.entry.call("on_change", || callback(&mut change));
    }
    let _ = entity.sync(host);
    Ok(())
}

/// `FilteringBehaviour.setValueSettings`: whether `pick` changed the amount.
fn write_amount(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    slot: Slot,
    pick: Settings,
) -> Result<bool, FilterSlotError> {
    if amount_in(&slot.data).settings(slot.max) == pick {
        return Ok(false);
    }
    let amount = board::FilterAmount::from_settings(pick, slot.max);
    let entity = store(host, level, pos, slot.data, None, amount)?;
    let _ = entity.sync(host);
    Ok(true)
}

/// A click on a block with a filter slot, on the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hit {
    /// Its amount board shows: the click sets nothing yet, the client says what it does
    /// (`acceptsValueSettings`).
    Held,
    /// The click sets the filter at once (`onShortInteract`).
    Now,
}

/// Whether a click on `side` of the block at `pos`, at `local` in it (None for a fake player's),
/// is on its filter slot (`ValueSettingsInputHandler.onBlockActivated`).
pub(super) fn server_hit(
    host: &dyn Host,
    level: LevelRef,
    pos: [i32; 3],
    side: Dir,
    local: Option<[f64; 3]>,
) -> Option<Hit> {
    let slot = Slot::at(host, level, pos).filter(|s| s.is_hit(side, local))?;
    Some(if local.is_some() && slot.shown().is_some() {
        Hit::Held
    } else {
        Hit::Now
    })
}

/// `FilteringBehaviour.onShortInteract`: the filter set from `player`'s `hand`, a filter item out
/// of it outside creative, and the one the slot held given back. What the slot refuses moves
/// nothing, where Create gives the old filter item back and keeps it in the slot too.
pub(super) fn click(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3], hand: Hand) {
    let held = items::held(&*lv.host, player, hand);
    // `canShortInteract`.
    if held.as_ref().is_some_and(|s| {
        let id = s.item().name(&*lv.host);
        id == "create:mechanical_arm" || items::is_wrench_id(&id)
    }) {
        return;
    }
    let Some(slot) = Slot::at(&*lv.host, lv.level, pos) else {
        return;
    };
    let stack = held.map(|s| as_filter(&*lv.host, &s));
    if !takes(&*lv.host, lv.level, pos, &slot, stack.as_ref()) {
        items::action_bar(lv.host, player, "create.logistics.filter.invalid_item");
        filters::deny(lv, player);
        return;
    }
    filters::swap_filter(lv, player, hand, pos, |lv, filter| {
        let old = stack_in(&*lv.host, &slot.data).map(|s| filters::filter_of(&*lv.host, &s));
        match write_filter(&mut *lv.host, lv.level, pos, slot, stack.as_ref()) {
            Ok(_) => old,
            Err(_) => filter,
        }
    });
}

/// Whether `state`'s block has a filter slot.
pub(crate) fn is_registered_state(host: &dyn Host, state: BlockState) -> bool {
    registered(host, state).is_some()
}

/// Whether the block at `pos` has a filter slot, and the block entity it lives in, on either side.
pub(crate) fn is_slot(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    ANY.load(Ordering::Acquire)
        && level
            .block_state(host, pos)
            .is_some_and(|s| is_registered_state(host, s))
        && host.block_entity(level, pos).is_some()
}

/// [`is_slot`] in the level this client shows.
pub(crate) fn is_client_slot(host: &dyn ClientHost, pos: [i32; 3]) -> bool {
    ANY.load(Ordering::Acquire)
        && host
            .level(host.dimension())
            .is_some_and(|l| is_slot(host, l, pos))
}

/// `ValueSettingsPacket` on the slot at `pos`, while its amount board shows and it is active: a
/// `short` click sets the filter from the main hand, a `pick` the amount, with Create's sound when
/// it changed. The amount after, as `create:value` carries it.
pub(super) fn settings_at(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    pick: Option<Settings>,
    short: bool,
) -> Option<i32> {
    let slot = Slot::at(&*lv.host, lv.level, pos).filter(Slot::is_active)?;
    slot.shown()?;
    if let Some(pick) = pick {
        paste_amount(lv, pos, pick);
    } else if short {
        click(lv, player, pos, Hand::Main);
    }
    let slot = Slot::at(&*lv.host, lv.level, pos)?;
    Some(amount_in(&slot.data).word(slot.max))
}

/// The filter in the slot at `pos`.
pub(crate) fn filter_now(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<ItemStack> {
    filter(&*lv.host, lv.level, pos)
}

/// The slot's amount while its board shows (`acceptsValueSettings`), as the clipboard copies it.
pub(crate) fn amount_shown(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Settings> {
    let slot = Slot::at(&*lv.host, lv.level, pos)?;
    let max = slot.shown()?;
    Some(amount_in(&slot.data).settings(max))
}

/// `setValueSettings`, with Create's sound when `pick` changes the amount.
pub(crate) fn paste_amount(lv: &mut ServerLevel<'_>, pos: [i32; 3], pick: Settings) {
    let Some(slot) = Slot::at(&*lv.host, lv.level, pos) else {
        return;
    };
    if write_amount(&mut *lv.host, lv.level, pos, slot, pick) == Ok(true) {
        amounts::feedback_sound(lv, pos);
    }
}

/// Whether the slot at `pos` takes `stack`, before a paste moves any filter item.
pub(crate) fn would_take(lv: &ServerLevel<'_>, pos: [i32; 3], stack: Option<&ItemStack>) -> bool {
    let stack = stack.map(|s| as_filter(&*lv.host, s));
    Slot::at(&*lv.host, lv.level, pos)
        .is_some_and(|slot| takes(&*lv.host, lv.level, pos, &slot, stack.as_ref()))
}

/// [`set_filter`] by the clipboard: whether the slot took it.
pub(crate) fn paste_filter(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    stack: Option<&ItemStack>,
) -> bool {
    set_filter(&mut *lv.host, lv.level, pos, stack).is_ok()
}

/// The filter item in the slot at `pos`, taken out of the block entity's data with the tag it was
/// saved as: where the block's own kind lands on it, the game keeps the block entity and
/// [`FilterPart`] drops nothing.
pub(crate) fn take_filter_item(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<(ItemStack, Tag)> {
    let block = lv.block_state(pos)?.block().name(&*lv.host);
    if !is_registered_id(&block) {
        return None;
    }
    let entity = lv.host.block_entity(lv.level, pos)?;
    let mut data = entity.data(&*lv.host)?;
    let stack = filter_item_in(&data)?;
    let saved = data.remove(&FILTER_KEY.into())?;
    (entity.replace_data_quiet(&mut *lv.host, data) == Ok(true)).then_some((stack, saved))
}

/// Puts back what [`take_filter_item`] took.
pub(crate) fn put_filter_item(lv: &mut ServerLevel<'_>, pos: [i32; 3], saved: Tag) {
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let mut data = entity.data(&*lv.host).unwrap_or_default();
    data.insert(FILTER_KEY.into(), saved);
    let _ = entity.replace_data_quiet(&mut *lv.host, data);
}

/// The filter item in `data`, a block entity's of type `kind` that has nowhere to land.
pub(crate) fn unlanded_filter(host: &dyn Host, kind: &str, data: &Compound) -> Option<ItemStack> {
    let has_slot = |s: &Arc<Registered>| s.kind.name(host) == *kind;
    let slots = SLOTS.read().unwrap_or_else(|e| e.into_inner());
    slots.iter().any(has_slot).then(|| filter_item_in(data))?
}

/// Whether a client's hit at `point` on `face` of the block at `pos` is on an addon's filter slot;
/// None for a block that has none.
pub(crate) fn client_hit(
    host: &dyn ClientHost,
    pos: [i32; 3],
    face: [i32; 3],
    point: [f64; 3],
) -> Option<bool> {
    let slot = Slot::at_client(host, pos)?;
    let local = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]));
    Some(Dir::from_offset(face).is_some_and(|side| slot.is_hit(side, Some(local))))
}

/// The top value of the slot's amount board while it shows, as this client sees it.
pub(crate) fn client_shown(host: &dyn ClientHost, pos: [i32; 3]) -> Option<i32> {
    Slot::at_client(host, pos)?.shown()
}

/// The amount the slot's board opens on, as this client has it, and the board's top value.
pub(super) fn client_board(host: &dyn ClientHost, pos: [i32; 3]) -> Option<(Settings, i32)> {
    let slot = Slot::at_client(host, pos)?;
    let max = slot.shown()?;
    Some((amount_in(&slot.data).settings(max), max))
}

/// The slot on `side`, its name, and whether it holds a filter.
pub(super) fn client_slot(
    host: &dyn ClientHost,
    pos: [i32; 3],
    side: Dir,
) -> Option<(Pose, String, bool)> {
    let slot = Slot::at_client(host, pos)?;
    let pose = slot.pose_on(side)?;
    let named = |key: &str, en: &str| host.translate(key).unwrap_or_else(|| en.to_owned());
    let label = match &slot.entry.spec.label {
        FilterLabel::Items => named("create.logistics.filter", "Filter"),
        FilterLabel::Recipes => named("create.logistics.recipe_filter", "Recipe Filter"),
        FilterLabel::Fluids => named("create.logistics.fluid_filter", "Fluid Filter"),
        FilterLabel::Custom(label) => label.clone(),
    };
    Some((pose, label, stack_in(host, &slot.data).is_some()))
}

/// Create's part on the block entity type of a block with a filter slot.
struct FilterPart;

#[crate::platform::sunrise_part]
impl BlockPart for FilterPart {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for FilterPart {
    fn block_entity_on_load(&self, event: &mut BlockEntityOnLoadEvent<'_>) {
        if let Some((entity, host)) = crate::glue::loaded_entity(&mut event.subject) {
            crate::glue::told::loaded(&*host, entity);
        }
    }

    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        crate::glue::told::update_tag(event.pos, event.entity.nbt(), KEYS.into_iter())
    }

    /// `FilteringBehaviour.destroy`: a filter item drops at the block's centre. It does after a
    /// panic took the slot too, as nothing else would give it back.
    fn pre_remove_side_effects(
        &self,
        level: &mut dyn LevelRandomHost,
        event: &mut PreRemoveSideEffectsEvent<'_>,
    ) {
        if !level.state_block(event.state).is_some_and(is_registered_id) {
            return;
        }
        let Some(stack) = filter_item_in(event.entity.nbt()) else {
            return;
        };
        let at = [event.pos.x, event.pos.y, event.pos.z].map(|v| f64::from(v) + 0.5);
        if let Err(e) = event.effects.spawn_item(stack, at, None) {
            crate::create_log!("[create] a filter slot's filter was lost at {at:?}: {e:?}");
        }
    }

    /// `FilteringRenderer.renderOnBlockEntity`: the filter on every side that has the slot.
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some(event) = &mut crate::glue::Submit::of(event) else {
            return;
        };
        let Some(slot) = Slot::of(host, event.state, event.entity.nbt().clone()) else {
            return;
        };
        let Some(stack) = stack_in(host, &slot.data) else {
            return;
        };
        if !event.slots_seen(host) {
            return;
        }
        for side in Dir::ALL {
            if let Some(pose) = slot.pose_on(side) {
                crate::glue::logistics::client::draw_posed_item(event.draw, host, &stack, &pose);
            }
        }
    }
}

#[cfg(test)]
mod tests;
