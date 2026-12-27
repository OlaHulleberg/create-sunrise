//! Other mods' blocks as Redstone Link participants (`LinkBehaviour`, `IRedstoneLinkable`,
//! `RedstoneLinkFrequencySlot`, `LinkHandler`, `LinkRenderer`, `RedstoneLinkNetworkHandler`):
//! frequency slots, transmitter signal suppliers, receiver callbacks, persistence across saves
//! and chunk unloads, and virtual transmitters without a block.

use super::client::link_key;
use super::saved::{key_from_nbt, key_to_nbt, pos_as_long};
use super::{frequency_key, frequency_stack};
use crate::glue::addon_calls::Role;
use crate::glue::server::ServerLevel;
use crate::glue::world::{
    known_level_index, level_index, level_index_for_key, level_of, try_with_world,
    try_with_world_mut,
};
use crate::platform::{
    BlockClick, BlockEntityLoadAdditionalEvent, BlockEntityOnLoadEvent, BlockEntityPart,
    BlockEntityPartError, BlockEntitySaveAdditionalEvent, BlockEntitySubmitEvent,
    BlockEntityTypeKey, BlockEntityUpdateTagEvent, BlockKey, BlockPart, BlockState,
    BlockUpdateFlags, ClientHost, Compound, Direction, Flow, Hand, Host, InteractionResult,
    ItemDisplayContext, ItemStack, LevelHost, LevelRef, NeighborChangedEvent, PlayerRef, Registrar,
    RightClickBlockEvent, ServerHost, Tag,
};
use create_engine::filter_box::Pose;
use create_engine::kinetics::Dir;
use create_engine::link::{
    Key, Link, decode, fake_slots_at, hit_slot_at, slot_offset, slot_pose_at, slot_x_rot,
    slot_y_rot,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};

/// A frequency slot on an addon block (`ValueBoxTransform` / `RedstoneLinkFrequencySlot`).
///
/// The fields are public so a slot can be adjusted after it is built; non-finite values (a
/// NaN offset or angle, a zero or negative scale) are ignored when the slot is hit-tested or
/// drawn, falling back to the block's centre and Create's Redstone Link scale.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct FrequencySlot {
    /// Local centre within the block in `[0.0, 1.0]` block units (`ValueBoxTransform.getLocalOffset`).
    pub offset: [f64; 3],
    /// Direction the slot faces (`RedstoneLinkFrequencySlot.rotate`).
    pub facing: Direction,
    /// Value box scale (`ValueBoxTransform.getScale`, `0.4975` on Create's Redstone Link).
    /// Click hits match within `scale / 3.5` (`ValueBoxTransform.Dual.testHit`).
    pub scale: f32,
    /// Optional `[y_rot, x_rot]` angle override in degrees for drawing the item in the slot.
    pub rotation: Option<[f32; 2]>,
}

impl FrequencySlot {
    /// A slot at `offset` (in block units `0.0..=1.0`) facing `facing`, with Create's Redstone Link
    /// scale (`0.4975`) and rotation.
    pub fn new(offset: [f64; 3], facing: Direction) -> Self {
        Self {
            offset,
            facing,
            scale: 0.4975,
            rotation: None,
        }
    }

    /// Sets the value box scale (`ValueBoxTransform.getScale`). Non-finite or negative scales fall
    /// back to `0.4975`.
    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            0.4975
        };
        self
    }

    /// Overrides the `[y_rot, x_rot]` item rotation in degrees applied after translating to
    /// `offset`.
    pub fn with_rotation(mut self, y_deg: f32, x_deg: f32) -> Self {
        if y_deg.is_finite() && x_deg.is_finite() {
            self.rotation = Some([y_deg, x_deg]);
        }
        self
    }

    /// The offset hit tests and poses use: non-finite components sit at the block's centre.
    fn effective_offset(self) -> [f64; 3] {
        self.offset.map(|v| if v.is_finite() { v } else { 0.5 })
    }

    /// The scale hit tests and poses use: Create's Redstone Link scale unless the field is
    /// finite and positive.
    fn effective_scale(self) -> f32 {
        if self.scale.is_finite() && self.scale > 0.0 {
            self.scale
        } else {
            0.4975
        }
    }

    /// The rotation override, only when both angles are finite.
    fn effective_rotation(self) -> Option<[f32; 2]> {
        self.rotation
            .filter(|[y, x]| y.is_finite() && x.is_finite())
    }

    fn hit_box(self) -> ([f64; 3], f32) {
        (self.effective_offset(), self.effective_scale())
    }

    /// Its angles about y and x.
    fn turn(self) -> [f32; 2] {
        let dir = Dir::ALL[self.facing as usize];
        self.effective_rotation()
            .unwrap_or_else(|| [slot_y_rot(dir), slot_x_rot(dir)])
    }

    fn pose(self, block_item: bool) -> create_engine::math::Mat4 {
        let [y_rot, x_rot] = self.turn();
        slot_pose_at(
            self.effective_offset(),
            y_rot,
            x_rot,
            self.effective_scale(),
            block_item,
        )
    }
}

/// The two frequency slots of a Redstone Link participant (`ValueBoxTransform.Dual`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct LinkSlots {
    pub first: Option<FrequencySlot>,
    pub last: Option<FrequencySlot>,
}

impl LinkSlots {
    /// Two interactive, drawn frequency slots (`first` and `last`).
    pub fn new(first: FrequencySlot, last: FrequencySlot) -> Self {
        Self {
            first: Some(first),
            last: Some(last),
        }
    }

    /// Optional frequency slots (either slot may be omitted).
    pub fn with_optional(first: Option<FrequencySlot>, last: Option<FrequencySlot>) -> Self {
        Self { first, last }
    }

    /// Create's `RedstoneLinkFrequencySlot` layout for a thin plate facing `facing`. On a full
    /// cube the slots sit inside the block; use [`Self::new`] to put them on an exposed face.
    pub fn redstone_link(facing: Direction) -> Self {
        let dir = Dir::ALL[facing as usize];
        Self {
            first: Some(FrequencySlot::new(slot_offset(dir, true), facing)),
            last: Some(FrequencySlot::new(slot_offset(dir, false), facing)),
        }
    }

    /// No on-block frequency slots (items are neither hit-tested nor drawn; frequencies are managed
    /// through `set_frequency` or saved data).
    pub fn none() -> Self {
        Self::default()
    }

    fn any(self) -> bool {
        self.first.is_some() || self.last.is_some()
    }
}

/// What an addon link participant is asked from: its block state, properties, and block entity data.
#[non_exhaustive]
pub struct LinkQuery<'a> {
    pub state: BlockState,
    /// The state's properties, as `("facing", "north")`.
    pub properties: &'a [(&'a str, &'a str)],
    /// The block entity's data (`Compound`), empty when unavailable.
    pub data: &'a Compound,
}

impl<'a> LinkQuery<'a> {
    pub(crate) fn new(
        state: BlockState,
        properties: &'a [(&'a str, &'a str)],
        data: &'a Compound,
    ) -> Self {
        Self {
            state,
            properties,
            data,
        }
    }

    /// The value of property `name` (`"north"` for `facing`).
    pub fn property(&self, name: &str) -> Option<&'a str> {
        self.properties
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    }
}

/// What a transmitting addon link is asked when its signal strength is queried (`IntSupplier`).
#[non_exhaustive]
pub struct SignalQuery<'a> {
    host: &'a dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    pub state: BlockState,
    /// The state's properties, as `("powered", "true")`.
    pub properties: &'a [(&'a str, &'a str)],
    /// The block entity's data (`Compound`), empty when unavailable.
    pub data: &'a Compound,
}

impl<'a> SignalQuery<'a> {
    /// The server, to read neighbouring blocks or block entities.
    pub fn host(&self) -> &'a dyn ServerHost {
        self.host
    }

    /// The level containing this link.
    pub fn level(&self) -> LevelRef {
        self.level
    }

    /// The link block's position.
    pub fn pos(&self) -> [i32; 3] {
        self.pos
    }

    /// The value of property `name`.
    pub fn property(&self, name: &str) -> Option<&'a str> {
        self.properties
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    }
}

/// Context passed to an addon receiver's callback when its network signal changes (`IntConsumer`).
#[non_exhaustive]
pub struct SignalChange<'a> {
    host: &'a mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    signal: i32,
}

impl<'a> SignalChange<'a> {
    /// The server, read-only.
    pub fn host(&self) -> &dyn ServerHost {
        self.host
    }

    /// The server, to update the receiver's block state, block entity, or neighbours.
    pub fn host_mut(&mut self) -> &mut dyn ServerHost {
        self.host
    }

    /// The level containing this receiver.
    pub fn level(&self) -> LevelRef {
        self.level
    }

    /// The receiver block's position.
    pub fn pos(&self) -> [i32; 3] {
        self.pos
    }

    /// The strongest signal in range on this receiver's frequency (`0..=15`).
    pub fn signal(&self) -> i32 {
        self.signal
    }
}

/// Supplies a transmitter's signal strength (`0..=15`, clamped; `LinkBehaviour.transmitter`).
pub type SignalFn = fn(&SignalQuery<'_>) -> i32;

/// Receives a changed signal strength (`0..=15`) on the level tick. Unlike Java's
/// `LinkBehaviour.receiver`, this doesn't run synchronously on joining or on unchanged updates.
/// A callback that retunes its own link and changes the received strength queues another call
/// for the next tick.
pub type SignalCallback = fn(&mut SignalChange<'_>);

/// Whether an addon link participant transmits into or listens on its frequency network.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum LinkMode {
    /// Transmits the strength returned by the signal supplier (`0..=15`).
    Transmit(SignalFn),
    /// Listens to the network and notifies the callback whenever the received strength changes.
    Receive(SignalCallback),
}

/// Description of one state of an addon block as a Redstone Link participant (`LinkBehaviour`).
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct LinkParticipant {
    pub slots: LinkSlots,
    pub mode: LinkMode,
}

impl LinkParticipant {
    /// A transmitting participant with `slots` and signal supplier `signal`
    /// (`LinkBehaviour.transmitter`).
    pub fn transmitter(slots: LinkSlots, signal: SignalFn) -> Self {
        Self {
            slots,
            mode: LinkMode::Transmit(signal),
        }
    }

    /// A receiving participant with `slots` and signal callback `on_signal`
    /// (`LinkBehaviour.receiver`).
    pub fn receiver(slots: LinkSlots, on_signal: SignalCallback) -> Self {
        Self {
            slots,
            mode: LinkMode::Receive(on_signal),
        }
    }

    fn is_receiver(self) -> bool {
        matches!(self.mode, LinkMode::Receive(_))
    }
}

/// Maps a block state and its block entity data to its link participant behaviour (`None` if this
/// state leaves its Redstone Link network but keeps both frequencies).
pub type LinkFn = fn(&LinkQuery<'_>) -> Option<LinkParticipant>;

/// Two frequency items (`Couple<Frequency>`), `None` for an empty slot.
///
/// Create compares frequencies by item id and `minecraft:dyed_color` only.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Frequencies {
    pub first: Option<ItemStack>,
    pub last: Option<ItemStack>,
}

impl Frequencies {
    /// Builds a frequency pair from two optional item stacks.
    pub fn new(first: Option<ItemStack>, last: Option<ItemStack>) -> Self {
        Self { first, last }
    }
}

/// Handle to a virtual transmitter (`IRedstoneLinkable` without a block, e.g. a controller entry).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VirtualLinkId(u64);

/// Why [`register_link`] refused a block.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterLinkError {
    /// The block id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:linked_transmitter`.
    InvalidId { block: String },
    /// The block id is in a namespace whose blocks Create or the game already decide
    /// (`create:`, `minecraft:`).
    ReservedNamespace { block: String },
    /// The game refused Create's part on the block entity type.
    BlockEntityPart(BlockEntityPartError),
    /// The block acts as one of Create's (`acts_as`), or its block entity type is Create's own
    /// kinetic type.
    ActsAsCreate { block: String },
    /// The block or its block entity type is already registered for another addon role (a
    /// kinetic part or forwarder, a belt/depot processor, a railway edge point or a railway track
    /// material).
    ConflictingRole { block: String },
    /// The block is already registered as a link with another block entity type.
    AlreadyRegistered { block: String },
}

impl std::fmt::Display for RegisterLinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { block } => write!(f, "`{block}` is not a namespaced block id"),
            Self::ReservedNamespace { block } => {
                write!(
                    f,
                    "`{block}` is in a namespace another mod can't register links in"
                )
            }
            Self::BlockEntityPart(e) => {
                write!(f, "Create's part on the block entity type was refused: {e}")
            }
            Self::ActsAsCreate { block } => {
                write!(
                    f,
                    "`{block}` or its block entity type acts as one of Create's blocks"
                )
            }
            Self::ConflictingRole { block } => write!(
                f,
                "`{block}` or its block entity type is already registered for another addon role"
            ),
            Self::AlreadyRegistered { block } => {
                write!(
                    f,
                    "`{block}` is already registered as a link with another block entity type"
                )
            }
        }
    }
}

impl std::error::Error for RegisterLinkError {}

/// Maximum range in blocks between a transmitter and a receiver, where the server's `linkRange` is
/// Create's default.
pub const LINK_RANGE: i32 = 256;

const FREQUENCY_FIRST: &str = "FrequencyFirst";
const FREQUENCY_LAST: &str = "FrequencyLast";
const TRANSMIT: &str = "Transmit";
const RECEIVE: &str = "Receive";
const LAST_KNOWN_POSITION: &str = "LastKnownPosition";
const LINK_FIELDS: [&str; 5] = [
    FREQUENCY_FIRST,
    FREQUENCY_LAST,
    TRANSMIT,
    RECEIVE,
    LAST_KNOWN_POSITION,
];

static SPECS: RwLock<Vec<(String, LinkFn)>> = RwLock::new(Vec::new());
static ANY: AtomicBool = AtomicBool::new(false);
static ATTACHED_TYPES: Mutex<Vec<BlockEntityTypeKey>> = Mutex::new(Vec::new());
static ATTACHED_BLOCKS: Mutex<Vec<BlockKey>> = Mutex::new(Vec::new());
/// Each registered block and the block entity type it was registered with, so a block is never
/// rebound to another type (which would leave Create's part on the old one).
static BLOCK_KINDS: Mutex<Vec<(String, BlockEntityTypeKey)>> = Mutex::new(Vec::new());
static NEXT_VIRTUAL: AtomicU64 = AtomicU64::new(1 << 63);

#[derive(Clone, Copy)]
struct ActiveEntry {
    slots: LinkSlots,
    mode: LinkMode,
}

struct PendingLoad {
    block: BlockKey,
    fields: Compound,
}

thread_local! {
    static ACTIVE: RefCell<HashMap<(usize, [i32; 3]), ActiveEntry>> = RefCell::new(HashMap::new());
    static DORMANT: RefCell<HashMap<(usize, [i32; 3]), Key>> = RefCell::new(HashMap::new());
    static PENDING: RefCell<HashMap<(LevelRef, [i32; 3]), PendingLoad>> = RefCell::new(HashMap::new());
    static DIRTY: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
}

fn first<K: PartialEq>(seen: &mut Vec<K>, item: K) -> bool {
    if seen.contains(&item) {
        return false;
    }
    seen.push(item);
    true
}

fn claimable(block: &str) -> Result<(), RegisterLinkError> {
    if !crate::api::is_id(block) {
        return Err(RegisterLinkError::InvalidId {
            block: block.to_owned(),
        });
    }
    if matches!(block.split_once(':'), Some(("create" | "minecraft", _))) {
        return Err(RegisterLinkError::ReservedNamespace {
            block: block.to_owned(),
        });
    }
    Ok(())
}

/// Registers `block` (with block entity type `kind`) as a Redstone Link participant (`LinkBehaviour`).
pub fn register_link(
    r: &mut dyn Registrar,
    block: &str,
    kind: &BlockEntityTypeKey,
    spec: LinkFn,
) -> Result<(), RegisterLinkError> {
    claimable(block)?;
    if crate::glue::states::is_alias_name(block) || crate::glue::kinetics::is_kind(Some(*kind)) {
        return Err(RegisterLinkError::ActsAsCreate {
            block: block.to_owned(),
        });
    }
    if crate::glue::addon_parts::is_registered_id(block)
        || crate::glue::addon_parts::has_type(kind)
        || crate::glue::contraptions::hinge::is_registered_id(block)
        || crate::glue::contraptions::hinge::has_type(kind)
        || crate::glue::processing::addon::process_fn(block).is_some()
        || crate::glue::contraptions::ropes::is_rope_part(block)
        || crate::glue::contraptions::poles::is_registered(block)
        || crate::glue::trains::points::is_registered_id(block)
        || crate::glue::trains::points::has_type(kind)
        || crate::glue::trains::bogeys::is_registered_id(block)
        || crate::glue::trains::bogeys::has_type(kind)
        || crate::glue::trains::track_materials::is_registered_id(block)
        || crate::glue::trains::track_materials::has_type(kind)
        || crate::glue::interaction::addon_settings::is_registered_id(block)
        || crate::glue::interaction::addon_filters::is_registered_id(block)
        || crate::glue::interaction::addon_settings::has_type(kind)
        || crate::glue::interaction::addon_filters::has_type(kind)
    {
        return Err(RegisterLinkError::ConflictingRole {
            block: block.to_owned(),
        });
    }
    {
        let mut kinds = BLOCK_KINDS.lock().unwrap_or_else(|e| e.into_inner());
        match kinds.iter().find(|(b, _)| b == block) {
            Some((_, old)) if old != kind => {
                return Err(RegisterLinkError::AlreadyRegistered {
                    block: block.to_owned(),
                });
            }
            Some(_) => {}
            None => kinds.push((block.to_owned(), *kind)),
        }
    }
    {
        let mut attached = ATTACHED_TYPES.lock().unwrap_or_else(|e| e.into_inner());
        if first(&mut attached, *kind)
            && let Err(e) = r.block_entity_part(kind, AddonLink)
        {
            attached.retain(|k| k != kind);
            BLOCK_KINDS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(b, _)| b != block);
            return Err(RegisterLinkError::BlockEntityPart(e));
        }
    }
    let block_key = r.block_key(block);
    {
        let mut blocks = ATTACHED_BLOCKS.lock().unwrap_or_else(|e| e.into_inner());
        if first(&mut blocks, block_key) {
            r.block_part(block_key, AddonLinkBlock);
        }
    }
    let mut specs = SPECS.write().unwrap_or_else(|e| e.into_inner());
    specs.retain(|(b, _)| b != block);
    specs.push((block.to_owned(), spec));
    Role::Link.registered(block);
    ANY.store(true, Ordering::Release);
    Ok(())
}

pub(crate) fn is_registered_id(block: &str) -> bool {
    spec_fn(block).is_some()
}

/// Whether Create's link part is attached to block entity type `kind`.
pub(crate) fn has_type(kind: &BlockEntityTypeKey) -> bool {
    ATTACHED_TYPES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(kind)
}

fn spec_fn(block: &str) -> Option<LinkFn> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    SPECS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(b, _)| b == block)
        .map(|(_, f)| *f)
}

fn ask_spec(f: LinkFn, state: BlockState, text: &str, data: &Compound) -> Option<LinkParticipant> {
    let (block, properties) = crate::glue::states::split(text);
    let query = LinkQuery::new(state, &properties, data);
    Role::Link.call(block, "spec", || f(&query))?
}

/// Whether the block at `pos` is of a registration dropped for a panic: its link then leaves its
/// network with [`suspend_link`], which keeps its frequencies.
fn is_dropped(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    level
        .block_state(host, pos)
        .and_then(|state| host.block_state_string(state))
        .is_some_and(|text| Role::Link.dropped(crate::glue::states::split(&text).0))
}

fn spec_on_server(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<(BlockState, String, Compound, LinkParticipant)> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let state = level.block_state(host, pos)?;
    let text = host.block_state_string(state)?;
    let f = spec_fn(crate::glue::states::split(&text).0)?;
    let data = host
        .block_entity(level, pos)
        .and_then(|e| e.data(host))
        .unwrap_or_default();
    let spec = ask_spec(f, state, &text, &data)?;
    Some((state, text, data, spec))
}

fn spec_on_client(
    host: &dyn ClientHost,
    state: BlockState,
    data: &Compound,
) -> Option<LinkParticipant> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let text = host.block_state_string(state)?;
    let f = spec_fn(crate::glue::states::split(&text).0)?;
    ask_spec(f, state, &text, data)
}

fn level_dim(host: &dyn Host, level: LevelRef) -> Option<usize> {
    level_dim_only(level).or_else(|| level.dimension().id(host).and_then(known_level_index))
}

fn level_dim_only(level: LevelRef) -> Option<usize> {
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

fn mark_dirty(dim: usize, pos: [i32; 3]) {
    DIRTY.with_borrow_mut(|d| {
        if !d.contains(&(dim, pos)) {
            d.push((dim, pos));
        }
    });
}

fn mark_entity_changed(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    if let Some(entity) = host.block_entity(level, pos) {
        let _ = entity.set_changed(host);
    }
}

/// Writes the link's current fields into the block entity's resident data without a client
/// sync, so `/clone` and structures copy a tuning made since the last save. Direct data
/// merges do not notify `block_entity_load_additional`, so this queues no link reload.
fn sync_entity_nbt(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    let Some(state) = level.block_state(host, pos) else {
        return;
    };
    let Some(entity) = host.block_entity(level, pos) else {
        return;
    };
    let Some(mut data) = entity.data(&*host) else {
        let _ = entity.set_changed(host);
        return;
    };
    let mut fields = Compound::new();
    write_link_nbt(level, pos, state.block(), &mut fields);
    for key in LINK_FIELDS {
        data.remove(&key.into());
    }
    data.extend(fields);
    let _ = entity.replace_data_quiet(host, data);
    let _ = entity.set_changed(host);
}

/// Syncs an addon link's current tuning into its block entity if one is there.
pub(super) fn sync_entity_at(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    if is_link_at(lv.dim, pos) {
        sync_entity_nbt(&mut *lv.host, lv.level, pos);
    }
}

fn set_entry(dim: usize, pos: [i32; 3], spec: LinkParticipant) {
    ACTIVE.with_borrow_mut(|a| {
        a.insert(
            (dim, pos),
            ActiveEntry {
                slots: spec.slots,
                mode: spec.mode,
            },
        );
    });
}

fn remove_entry(dim: usize, pos: [i32; 3]) -> Option<ActiveEntry> {
    ACTIVE.with_borrow_mut(|a| a.remove(&(dim, pos)))
}

fn entry_at(dim: usize, pos: [i32; 3]) -> Option<ActiveEntry> {
    ACTIVE.with_borrow(|a| a.get(&(dim, pos)).copied())
}

pub(crate) fn is_link_at(dim: usize, pos: [i32; 3]) -> bool {
    ANY.load(Ordering::Acquire) && entry_at(dim, pos).is_some()
}

pub(crate) fn has_slots_at(dim: usize, pos: [i32; 3]) -> bool {
    ANY.load(Ordering::Acquire) && entry_at(dim, pos).is_some_and(|e| e.slots.any())
}

pub(crate) fn is_client_frequency_block(host: &dyn ClientHost, pos: [i32; 3]) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    let Some(level) = host.level(host.dimension()) else {
        return false;
    };
    let Some(state) = level.block_state(host, pos) else {
        return false;
    };
    let data = host
        .block_entity(level, pos)
        .and_then(|e| e.data(host))
        .unwrap_or_default();
    spec_on_client(host, state, &data).is_some_and(|s| s.slots.any())
}

/// Which slot of an addon's link a hit at `local` in the block at `pos` is on, and its value box.
pub(super) fn client_slot(
    host: &dyn ClientHost,
    pos: [i32; 3],
    local: [f64; 3],
) -> Option<(bool, Pose)> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let level = host.level(host.dimension())?;
    let state = level.block_state(host, pos)?;
    let data = host.block_entity(level, pos).and_then(|e| e.data(host));
    let slots = spec_on_client(host, state, &data.unwrap_or_default())?.slots;
    let hit_box = |s: Option<FrequencySlot>| s.map(FrequencySlot::hit_box);
    let first = hit_slot_at(hit_box(slots.first), hit_box(slots.last), local)?;
    let slot = if first { slots.first } else { slots.last }?;
    let [y, x] = slot.turn();
    let pose = Pose {
        at: slot.effective_offset().map(|v| v as f32),
        turn: [y, x, 0.0],
        scale: slot.effective_scale(),
    };
    Some((first, pose))
}

fn skips_slot_click(host: &dyn Host, click: &BlockClick<'_>, player: Option<PlayerRef>) -> bool {
    let skips = |stack: &ItemStack| {
        matches!(
            stack.item().id(host),
            Some(id) if id == "create:linked_controller" || crate::glue::items::is_wrench_id(id)
        )
    };
    click.stack.is_some_and(skips)
        || (click.hand == Hand::Off
            && player
                .and_then(|player| crate::glue::items::held(host, player, Hand::Main))
                .as_ref()
                .is_some_and(skips))
}

pub(crate) fn client_hit_slot(host: &dyn ClientHost, event: &RightClickBlockEvent<'_>) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    let click = event.click;
    let player = host.local_player();
    if skips_slot_click(host, click, player)
        || player.is_some_and(|p| {
            p.entity().is_shift_key_down(host) == Some(true) || p.is_spectator(host) == Some(true)
        })
    {
        return false;
    }
    let Some(level) = host.level(host.dimension()) else {
        return false;
    };
    let Some(state) = level.block_state(host, click.pos) else {
        return false;
    };
    let data = host
        .block_entity(level, click.pos)
        .and_then(|e| e.data(host))
        .unwrap_or_default();
    let Some(spec) = spec_on_client(host, state, &data) else {
        return false;
    };
    if !spec.slots.any() {
        return false;
    }
    let local = [0, 1, 2].map(|i| click.hit.point[i] - f64::from(click.pos[i]));
    hit_slot_at(
        spec.slots.first.map(FrequencySlot::hit_box),
        spec.slots.last.map(FrequencySlot::hit_box),
        local,
    )
    .is_some()
}

/// `LinkHandler.onBlockActivated` for addon link blocks on the server.
pub(crate) fn right_click_block(
    host: &mut dyn ServerHost,
    event: &mut RightClickBlockEvent<'_>,
) -> Flow {
    let Some(result) = handle_right_click(host, event.click) else {
        return Flow::Continue;
    };
    *event.cancellation_result = result;
    Flow::Cancel
}

fn handle_right_click(
    host: &mut dyn ServerHost,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let player = crate::glue::clicker(&*host, click)?;
    if skips_slot_click(&*host, click, Some(player))
        || player.is_spectator(&*host) == Some(true)
        || player.entity().is_shift_key_down(&*host) == Some(true)
    {
        return None;
    }
    let dimension = click.dimension.key().id().to_owned();
    let dim = level_index(&dimension)?;
    let mut lv = ServerLevel::new(host, &dimension)?;
    let pos = click.pos;
    let slots = entry_at(dim, pos)
        .map(|e| e.slots)
        .or_else(|| spec_on_server(&*lv.host, lv.level, pos).map(|(_, _, _, s)| s.slots))?;
    if !slots.any() {
        return None;
    }
    let first_box = slots.first.map(FrequencySlot::hit_box);
    let second_box = slots.last.map(FrequencySlot::hit_box);
    let fake = crate::glue::is_fake(&*lv.host, player);
    let hit_slots = if fake {
        let face = Dir::from_offset(click.hit.face)?;
        let (from, to) = create_engine::deployer::look_ray(pos, face);
        let hit = lv.level.clip(
            &*lv.host,
            from,
            to,
            crate::platform::ClipBlock::Collider,
            crate::platform::ClipFluid::None,
            crate::platform::CollisionContext::Empty,
        );
        let (at, side) = match hit {
            Ok(crate::platform::ClipOutcome::Hit(hit)) => {
                (hit.location, Dir::ALL[hit.face as usize])
            }
            _ => (to, face),
        };
        let local = [0, 1, 2].map(|i| at[i] - f64::from(pos[i]));
        fake_slots_at(first_box, second_box, local, side)
    } else {
        let local = [0, 1, 2].map(|i| click.hit.point[i] - f64::from(pos[i]));
        hit_slot_at(first_box, second_box, local)
            .into_iter()
            .collect()
    };
    if hit_slots.is_empty() {
        return None;
    }
    let key = frequency_key(&*lv.host, click.stack);
    for first in hit_slots {
        try_with_world_mut(|w| w.link_frequency(dim, pos, first, &key))?;
        lv.play_block_sound("minecraft:entity.item_frame.add_item", pos, 0.25, 0.1);
    }
    sync_entity_nbt(&mut *lv.host, lv.level, pos);
    Some(InteractionResult::Success)
}

/// Removes the link at `pos` from the level's networks, queueing the receivers it powered, the
/// renderer and a save, and forgetting checks and changes queued for it. Returns its frequency.
fn drop_link(dim: usize, pos: [i32; 3]) -> Option<Key> {
    try_with_world_mut(|w| {
        let d = w.dims.get_mut(dim)?;
        d.link_checks.retain(|p| *p != pos);
        d.link_changes.retain(|p| *p != pos);
        let key = d.links.links.get(&pos)?.key.clone();
        let changed = d.links.remove(pos);
        d.link_changes.extend(changed);
        d.link_shown.push(pos);
        d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        Some(key)
    })
    .flatten()
}

fn suspend_link(dim: usize, pos: [i32; 3], loaded_key: Option<Key>) -> bool {
    let was_active = remove_entry(dim, pos).is_some();
    let key = drop_link(dim, pos);
    let had_link = key.is_some();
    if let Some(key) = loaded_key.or(key) {
        DORMANT.with_borrow_mut(|entries| entries.insert((dim, pos), key));
        mark_dirty(dim, pos);
    }
    was_active || had_link
}

fn take_dormant_key(dim: usize, pos: [i32; 3]) -> Option<Key> {
    DORMANT.with_borrow_mut(|entries| entries.remove(&(dim, pos)))
}

/// Before Create's subsystems hear a block change at `pos`: removes a gone addon link block.
pub(crate) fn removed(
    level: &dyn LevelHost,
    dim: usize,
    pos: [i32; 3],
    old: BlockState,
    new: BlockState,
    _flags: BlockUpdateFlags,
) {
    if !ANY.load(Ordering::Acquire) || old == new {
        return;
    }
    let Some(was) = level.state_block(old) else {
        return;
    };
    if level.state_block(new) == Some(was) || spec_fn(was).is_none() {
        return;
    }
    remove_entry(dim, pos);
    take_dormant_key(dim, pos);
    PENDING.with_borrow_mut(|pending| {
        pending.retain(|(level, at), load| {
            *at != pos || load.block != old.block() || level_dim_only(*level) != Some(dim)
        });
    });
    DIRTY.with_borrow_mut(|d| d.retain(|x| *x != (dim, pos)));
    drop_link(dim, pos);
}

/// After Create's subsystems heard a block change at `pos`: registers or updates an addon link block.
pub(crate) fn placed(
    level: &dyn LevelHost,
    dim: usize,
    pos: [i32; 3],
    _old: BlockState,
    new: BlockState,
    _flags: BlockUpdateFlags,
) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let Some(block) = level.state_block(new) else {
        return;
    };
    let Some(f) = spec_fn(block) else {
        return;
    };
    let Some(text) = level.state_string(new) else {
        return;
    };
    let data = level
        .block_entity(pos)
        .and_then(|e| level.block_entity_data(e))
        .unwrap_or_default();
    let Some(spec) = ask_spec(f, new, &text, &data) else {
        suspend_link(dim, pos, None);
        return;
    };
    let prev_slots = entry_at(dim, pos).map(|e| e.slots);
    set_entry(dim, pos, spec);
    let receiver = spec.is_receiver();
    try_with_world_mut(|w| {
        let Some(d) = w.dims.get_mut(dim) else {
            return;
        };
        if d.links.links.contains_key(&pos) {
            let changed = d.links.set_receiver(pos, receiver);
            d.link_changes.extend(changed);
            if prev_slots != Some(spec.slots)
                && d.links
                    .links
                    .get(&pos)
                    .is_some_and(|l| l.key != Key::default())
            {
                d.link_shown.push(pos);
            }
        } else {
            let dormant = take_dormant_key(dim, pos);
            let same_pos = dormant.is_none()
                && matches!(
                    data.get(&LAST_KNOWN_POSITION.into()),
                    Some(Tag::Long(v)) if *v == pos_as_long(pos)
                );
            let transmit = if !receiver && same_pos {
                nbt_int(&data, TRANSMIT).clamp(0, 15)
            } else {
                0
            };
            let received = if receiver && same_pos {
                nbt_int(&data, RECEIVE).clamp(0, 15)
            } else {
                0
            };
            let link = Link {
                key: dormant.unwrap_or_else(|| nbt_key(None, &data)),
                receiver,
                transmit,
                received,
            };
            if link.key != Key::default() {
                d.link_shown.push(pos);
            }
            let changed = d.links.add(pos, link);
            d.link_changes.extend(changed);
        }
        if !receiver {
            d.link_checks.push(pos);
        }
    });
    mark_dirty(dim, pos);
}

fn nbt_int(data: &Compound, key: &str) -> i32 {
    match data.get(&key.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    }
}

fn nbt_key(host: Option<&dyn Host>, data: &Compound) -> Key {
    (
        key_from_nbt(host, data.get(&FREQUENCY_FIRST.into())),
        key_from_nbt(host, data.get(&FREQUENCY_LAST.into())),
    )
}

fn has_link_nbt(data: &Compound) -> bool {
    LINK_FIELDS
        .iter()
        .any(|key| data.contains_key(&(*key).into()))
}

fn query_transmitter(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    signal: SignalFn,
) -> Option<i32> {
    let state = level.block_state(host, pos)?;
    let text = host.block_state_string(state)?;
    let (block, properties) = crate::glue::states::split(&text);
    let data = host
        .block_entity(level, pos)
        .and_then(|e| e.data(host))
        .unwrap_or_default();
    let q = SignalQuery {
        host,
        level,
        pos,
        state,
        properties: &properties,
        data: &data,
    };
    let power = Role::Link.call(block, "signal", || signal(&q))?;
    Some(power.clamp(0, 15))
}

/// Evaluates an addon transmitter in `tick_links` (`checks`). Returns `true` when `pos` is an
/// addon link participant (so `tick_links` skips Create's `RedstoneLink` survival/power logic).
pub(crate) fn tick_transmitter(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    let dim = lv.dim;
    let Some(entry) = entry_at(dim, pos) else {
        return false;
    };
    let LinkMode::Transmit(signal) = entry.mode else {
        return true;
    };
    let Some(power) = query_transmitter(&*lv.host, lv.level, pos, signal) else {
        if is_dropped(&*lv.host, lv.level, pos) {
            suspend_link(dim, pos, None);
        }
        return true;
    };
    let prev =
        try_with_world(|w| w.dims.get(dim)?.links.links.get(&pos).map(|l| l.transmit)).flatten();
    try_with_world_mut(|w| w.link_transmit(dim, pos, power));
    if prev != Some(power) {
        mark_dirty(dim, pos);
    }
    true
}

/// Notifies an addon receiver in `tick_links` (`changes`). Returns `true` when `pos` is an addon
/// link participant.
pub(crate) fn notify_receiver(lv: &mut ServerLevel<'_>, pos: [i32; 3], received: i32) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    let dim = lv.dim;
    let Some(entry) = entry_at(dim, pos) else {
        return false;
    };
    let LinkMode::Receive(callback) = entry.mode else {
        return true;
    };
    let text = lv
        .block_state(pos)
        .and_then(|state| lv.host.block_state_string(state))
        .unwrap_or_default();
    let block = crate::glue::states::split(&text).0;
    let mut ctx = SignalChange {
        host: &mut *lv.host,
        level: lv.level,
        pos,
        signal: received.clamp(0, 15),
    };
    if Role::Link
        .call(block, "on_signal", || callback(&mut ctx))
        .is_none()
    {
        suspend_link(dim, pos, None);
    }
    mark_dirty(dim, pos);
    true
}

/// Marks addon link block entities dirty (`set_changed`) after their network state changed.
pub(crate) fn mark_dirty_entities(lv: &mut ServerLevel<'_>) {
    if DIRTY.with_borrow(Vec::is_empty) {
        return;
    }
    let dim = lv.dim;
    let mine: Vec<[i32; 3]> = DIRTY.with_borrow_mut(|d| {
        let (mine, rest): (Vec<_>, Vec<_>) = d.drain(..).partition(|(x, _)| *x == dim);
        *d = rest;
        mine.into_iter().map(|(_, p)| p).collect()
    });
    for pos in mine {
        mark_entity_changed(&mut *lv.host, lv.level, pos);
    }
}

pub(crate) fn chunk_unload(dim: usize, chunk: [i32; 2]) {
    let outside = |pos: &[i32; 3]| [pos[0] >> 4, pos[2] >> 4] != chunk;
    ACTIVE.with_borrow_mut(|a| a.retain(|(level, pos), _| *level != dim || outside(pos)));
    DORMANT.with_borrow_mut(|a| a.retain(|(level, pos), _| *level != dim || outside(pos)));
    PENDING.with_borrow_mut(|p| {
        p.retain(|(level, pos), _| outside(pos) || level_dim_only(*level) != Some(dim))
    });
    DIRTY.with_borrow_mut(|d| d.retain(|(level, pos)| *level != dim || outside(pos)));
}

pub(crate) fn world_closed() {
    ACTIVE.with_borrow_mut(HashMap::clear);
    DORMANT.with_borrow_mut(HashMap::clear);
    PENDING.with_borrow_mut(HashMap::clear);
    DIRTY.with_borrow_mut(Vec::clear);
}

/// Notifies Create that the addon transmitter at `pos` may have changed its output strength
/// (`LinkBehaviour.notifySignalChange`). Returns `false` if no active addon transmitter is there,
/// the level isn't open, or called re-entrantly from inside Create.
pub fn notify_signal_change(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    let Some(dim) = level_dim(host, level) else {
        return false;
    };
    let Some(entry) = entry_at(dim, pos) else {
        return false;
    };
    let LinkMode::Transmit(signal) = entry.mode else {
        return false;
    };
    let Some(power) = query_transmitter(host, level, pos, signal) else {
        if is_dropped(host, level, pos) {
            suspend_link(dim, pos, None);
        }
        return false;
    };
    let updated = try_with_world_mut(|w| {
        let prev = w.dims.get(dim)?.links.links.get(&pos).map(|l| l.transmit);
        w.link_transmit(dim, pos, power);
        Some(prev != Some(power))
    })
    .flatten();
    match updated {
        Some(changed) => {
            if changed {
                mark_entity_changed(host, level, pos);
            }
            true
        }
        None => false,
    }
}

/// Re-evaluates the registered `LinkFn` at `pos` after block entity data changed (without a block
/// state change), updating its slots, tx/rx mode, and transmitted signal.
pub fn refresh(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    let Some(dim) = level_dim(host, level) else {
        return false;
    };
    let Some((state, text, data, spec)) = spec_on_server(host, level, pos) else {
        // A block that isn't one of ours (Create's own link, say) is left alone: only a
        // registered block's link, or a stale entry, is removed.
        let ours = entry_at(dim, pos).is_some()
            || level
                .block_state(host, pos)
                .and_then(|s| host.block_state_string(s))
                .is_some_and(|text| spec_fn(crate::glue::states::split(&text).0).is_some());
        if !ours {
            return false;
        }
        return suspend_link(dim, pos, None);
    };
    let prev_slots = entry_at(dim, pos).map(|e| e.slots);
    let receiver = spec.is_receiver();
    let power = match spec.mode {
        LinkMode::Transmit(signal) => {
            let (block, properties) = crate::glue::states::split(&text);
            let q = SignalQuery {
                host,
                level,
                pos,
                state,
                properties: &properties,
                data: &data,
            };
            let Some(power) = Role::Link.call(block, "signal", || signal(&q)) else {
                return suspend_link(dim, pos, None);
            };
            Some(power.clamp(0, 15))
        }
        LinkMode::Receive(_) => None,
    };
    let updated = try_with_world_mut(|w| {
        let Some(d) = w.dims.get_mut(dim) else {
            return false;
        };
        if d.links.links.contains_key(&pos) {
            let changed = d.links.set_receiver(pos, receiver);
            d.link_changes.extend(changed);
            if prev_slots != Some(spec.slots)
                && d.links
                    .links
                    .get(&pos)
                    .is_some_and(|l| l.key != Key::default())
            {
                d.link_shown.push(pos);
            }
        } else {
            let link = Link {
                key: take_dormant_key(dim, pos).unwrap_or_else(|| nbt_key(Some(host), &data)),
                receiver,
                transmit: power.unwrap_or(0),
                received: 0,
            };
            if link.key != Key::default() {
                d.link_shown.push(pos);
            }
            let changed = d.links.add(pos, link);
            d.link_changes.extend(changed);
        }
        if let Some(power) = power {
            w.link_transmit(dim, pos, power);
        }
        true
    });
    if updated != Some(true) {
        return false;
    }
    set_entry(dim, pos, spec);
    mark_entity_changed(host, level, pos);
    true
}

/// Reads the two frequency stacks of the Redstone Link (Create's or an addon's) at `pos`
/// (`LinkBehaviour.getNetworkKey`).
pub fn frequencies(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<Frequencies> {
    let dim = level_dim(host, level)?;
    let key = try_with_world(|w| {
        w.dims
            .get(dim)?
            .links
            .links
            .get(&pos)
            .map(|l| l.key.clone())
    })
    .flatten()?;
    Some(Frequencies {
        first: frequency_stack(host, &key.0),
        last: frequency_stack(host, &key.1),
    })
}

/// Sets the first (`first == true`) or second (`first == false`) frequency slot of the Redstone
/// Link (Create's or an addon's) at `pos` (`LinkBehaviour.setFrequency`).
pub fn set_frequency(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    first: bool,
    stack: Option<&ItemStack>,
) -> bool {
    let Some(dim) = level_dim(host, level) else {
        return false;
    };
    let key = frequency_key(host, stack);
    let updated = try_with_world_mut(|w| {
        let Some(d) = w.dims.get(dim) else {
            return false;
        };
        if !d.links.links.contains_key(&pos) {
            return false;
        }
        w.link_frequency(dim, pos, first, &key);
        true
    });
    if updated == Some(true) {
        if is_link_at(dim, pos) {
            sync_entity_nbt(host, level, pos);
        }
        true
    } else {
        false
    }
}

/// The received signal strength (`0..=15`) of the link at `pos` (`0` for a transmitter; `None` if
/// no link is there, the level isn't open, or called re-entrantly).
pub fn received_signal(level: LevelRef, pos: [i32; 3]) -> Option<i32> {
    let dim = level_dim_only(level)?;
    try_with_world(|w| {
        let d = w.dims.get(dim)?;
        d.links
            .links
            .get(&pos)
            .map(|l| if l.receiver { l.received } else { 0 })
    })
    .flatten()
}

/// The transmitted signal strength (`0..=15`) of the link at `pos` (`0` for a receiver; `None` if
/// no link is there, the level isn't open, or called re-entrantly).
pub fn transmitted_signal(level: LevelRef, pos: [i32; 3]) -> Option<i32> {
    let dim = level_dim_only(level)?;
    try_with_world(|w| {
        let d = w.dims.get(dim)?;
        d.links
            .links
            .get(&pos)
            .map(|l| if l.receiver { 0 } else { l.transmit })
    })
    .flatten()
}

/// Whether any loaded transmitter (placed or virtual) in any open dimension transmits on
/// `(first, last)` (`RedstoneLinkNetworkHandler.hasAnyLoadedPower`, which looks across levels).
pub fn has_loaded_power(
    host: &dyn ServerHost,
    first: Option<&ItemStack>,
    last: Option<&ItemStack>,
) -> Option<bool> {
    let key = (frequency_key(host, first), frequency_key(host, last));
    try_with_world(|w| w.any_link_power(&key))
}

/// Whether any receiver in `level` listens on `(first, last)` (`RedstoneLinkNetworkHandler.getNetworkOf`
/// with `IRedstoneLinkable.isListening`).
pub fn is_listened(
    host: &dyn ServerHost,
    level: LevelRef,
    first: Option<&ItemStack>,
    last: Option<&ItemStack>,
) -> Option<bool> {
    let dim = level_dim(host, level)?;
    let key = (frequency_key(host, first), frequency_key(host, last));
    try_with_world(|w| w.dims.get(dim).map(|d| d.links.listened(&key))).flatten()
}

/// Adds a virtual transmitter (`IRedstoneLinkable` without a block) at `pos` in `level` with
/// frequency `(first, last)` and `strength` (`0..=15`).
///
/// The caller owns it: it is not tied to a block or chunk, survives chunk unloads, and stays
/// until [`remove_virtual_transmitter`] or the world closes. Remove it when its controller
/// unloads or is gone.
pub fn add_virtual_transmitter(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    first: Option<&ItemStack>,
    last: Option<&ItemStack>,
    strength: i32,
) -> Option<VirtualLinkId> {
    let dim = level_dim(host, level)?;
    let key = (frequency_key(host, first), frequency_key(host, last));
    let id = NEXT_VIRTUAL.fetch_add(1, Ordering::Relaxed);
    let added = try_with_world_mut(|w| w.add_virtual_link(dim, id, pos, key, strength))?;
    added.then_some(VirtualLinkId(id))
}

/// Updates the position and `strength` (`0..=15`) of a virtual transmitter added by
/// [`add_virtual_transmitter`]. Returns `false` if unknown or re-entrant.
pub fn update_virtual_transmitter(
    level: LevelRef,
    id: VirtualLinkId,
    pos: [i32; 3],
    strength: i32,
) -> bool {
    let Some(dim) = level_dim_only(level) else {
        return false;
    };
    try_with_world_mut(|w| w.update_virtual_link(dim, id.0, pos, strength)) == Some(true)
}

/// Removes a virtual transmitter added by [`add_virtual_transmitter`].
pub fn remove_virtual_transmitter(level: LevelRef, id: VirtualLinkId) -> bool {
    let Some(dim) = level_dim_only(level) else {
        return false;
    };
    try_with_world_mut(|w| w.remove_virtual_link(dim, id.0)) == Some(true)
}

fn copy_link_nbt(from: &Compound, to: &mut Compound) {
    for key in LINK_FIELDS {
        if let Some(value) = from.get(&key.into()) {
            to.insert(key.into(), value.clone());
        } else {
            to.remove(&key.into());
        }
    }
}

fn write_link_nbt(level: LevelRef, pos: [i32; 3], block: BlockKey, tag: &mut Compound) {
    let pending = PENDING.with_borrow(|pending| {
        let Some(load) = pending
            .get(&(level, pos))
            .filter(|load| load.block == block)
        else {
            return false;
        };
        copy_link_nbt(&load.fields, tag);
        true
    });
    if pending {
        return;
    }
    let Some(dim) = level_dim_only(level) else {
        return;
    };
    let link = try_with_world(|w| w.dims.get(dim)?.links.links.get(&pos).cloned())
        .flatten()
        .or_else(|| {
            DORMANT.with_borrow(|entries| {
                entries.get(&(dim, pos)).cloned().map(|key| Link {
                    key,
                    ..Link::default()
                })
            })
        });
    let Some(link) = link else {
        for key in LINK_FIELDS {
            tag.remove(&key.into());
        }
        return;
    };
    tag.insert(FREQUENCY_FIRST.into(), key_to_nbt(&link.key.0));
    tag.insert(FREQUENCY_LAST.into(), key_to_nbt(&link.key.1));
    tag.insert(TRANSMIT.into(), Tag::Int(link.transmit));
    tag.insert(RECEIVE.into(), Tag::Int(link.received));
    tag.insert(LAST_KNOWN_POSITION.into(), Tag::Long(pos_as_long(pos)));
}

struct AddonLinkBlock;

#[crate::platform::sunrise_part]
impl BlockPart for AddonLinkBlock {
    fn neighbor_changed(
        &self,
        _level: &mut dyn crate::platform::LevelWriteHost,
        event: &mut NeighborChangedEvent,
    ) {
        if !ANY.load(Ordering::Acquire) {
            return;
        }
        let Some(dim) = level_index(event.dimension.key().id()) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        if entry_at(dim, pos).is_some_and(|e| matches!(e.mode, LinkMode::Transmit(_))) {
            let _ = try_with_world_mut(|w| {
                if let Some(d) = w.dims.get_mut(dim) {
                    d.link_checks.push(pos);
                }
            });
        }
    }
}

struct AddonLink;

#[crate::platform::sunrise_part]
impl BlockPart for AddonLink {}

fn queue_link_load(level: LevelRef, pos: [i32; 3], block: BlockKey, tag: &Compound) {
    if !has_link_nbt(tag) {
        return;
    }
    let mut fields = Compound::new();
    copy_link_nbt(tag, &mut fields);
    PENDING.with_borrow_mut(|pending| pending.insert((level, pos), PendingLoad { block, fields }));
}

pub(super) fn load_pending(lv: &mut ServerLevel<'_>) {
    if PENDING.with_borrow(HashMap::is_empty) {
        return;
    }
    let level = lv.level;
    let loads: Vec<_> =
        PENDING.with_borrow_mut(|pending| pending.extract_if(|(at, _), _| *at == level).collect());
    for ((_, pos), load) in loads {
        if lv
            .block_state(pos)
            .is_none_or(|state| state.block() != load.block)
        {
            continue;
        }
        let Some(entity) = lv.host.block_entity(level, pos) else {
            continue;
        };
        let mut data = entity.data(&*lv.host).unwrap_or_default();
        copy_link_nbt(&load.fields, &mut data);
        load_entity_data(lv.host, level, pos, &data);
    }
}

fn load_entity_data(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], data: &Compound) {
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
    let Some(f) = spec_fn(crate::glue::states::split(&text).0) else {
        return;
    };
    crate::glue::ensure_column(host, &dimension, [pos[0] >> 4, pos[2] >> 4]);
    let has_nbt = has_link_nbt(data);
    let Some(spec) = ask_spec(f, state, &text, data) else {
        suspend_link(dim, pos, has_nbt.then(|| nbt_key(Some(&*host), data)));
        return;
    };
    set_entry(dim, pos, spec);
    let receiver = spec.is_receiver();
    let same_pos = matches!(
        data.get(&LAST_KNOWN_POSITION.into()),
        Some(Tag::Long(v)) if *v == pos_as_long(pos)
    );
    let transmit = if !receiver && same_pos {
        nbt_int(data, TRANSMIT).clamp(0, 15)
    } else {
        0
    };
    // A cloned block's saved Receive says nothing of this position: it is recomputed from the
    // network, as Create's block entity tick does.
    let received = if receiver && same_pos {
        nbt_int(data, RECEIVE).clamp(0, 15)
    } else {
        0
    };
    let _ = try_with_world_mut(|w| {
        let d = w.dims.get_mut(dim)?;
        if d.links.links.contains_key(&pos) && !has_nbt {
            let changed = d.links.set_receiver(pos, receiver);
            d.link_changes.extend(changed);
            return Some(());
        }
        let had_link = d.links.links.contains_key(&pos);
        if had_link {
            let changed = d.links.remove(pos);
            d.link_changes.extend(changed);
        }
        let dormant = take_dormant_key(dim, pos);
        let link = Link {
            key: if has_nbt {
                nbt_key(Some(&*host), data)
            } else {
                dormant.unwrap_or_default()
            },
            receiver,
            transmit,
            received,
        };
        if had_link || link.key != Key::default() {
            d.link_shown.push(pos);
        }
        let changed = d.links.add(pos, link);
        d.link_changes.extend(changed);
        if !receiver && !same_pos {
            d.link_checks.push(pos);
        }
        Some(())
    });
    mark_dirty(dim, pos);
}

#[crate::platform::sunrise_part]
impl BlockEntityPart for AddonLink {
    fn block_entity_on_load(&self, event: &mut BlockEntityOnLoadEvent<'_>) {
        let Some((entity, host)) = crate::glue::loaded_entity(&mut event.subject) else {
            return;
        };
        crate::glue::told::loaded(&*host, entity);
        let (Some(level), Some(pos)) = (entity.level(&*host), entity.position(&*host)) else {
            return;
        };
        if PENDING.with_borrow(|pending| pending.contains_key(&(level, pos))) {
            return;
        }
        let data = entity.data(&*host).unwrap_or_default();
        load_entity_data(host, level, pos, &data);
    }

    fn block_entity_load_additional(&self, event: &mut BlockEntityLoadAdditionalEvent<'_>) {
        let Some((level, pos, state)) = event
            .subject
            .with_view(|view| (view.level(), view.position(), view.state()))
        else {
            return;
        };
        if event
            .subject
            .host()
            .state_block(state)
            .is_some_and(is_registered_id)
        {
            queue_link_load(level, pos, state.block(), event.tag);
        }
    }

    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        crate::glue::told::update_tag(
            event.pos,
            event.entity.nbt(),
            [crate::glue::drawn::SHOWN].into_iter(),
        )
    }

    fn block_entity_save_additional(
        &self,
        level: &dyn LevelHost,
        event: &mut BlockEntitySaveAdditionalEvent<'_>,
    ) {
        if let Some(state) = level.block_state(event.pos)
            && level.state_block(state).is_some_and(is_registered_id)
        {
            write_link_nbt(event.level, event.pos, state.block(), event.tag);
        }
    }

    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some(event) = &mut crate::glue::Submit::of(event) else {
            return;
        };
        let Some(spec) = spec_on_client(host, event.state, event.entity.nbt()) else {
            return;
        };
        if !spec.slots.any() || !event.slots_seen(host) {
            return;
        }
        let key = link_key(event.pos).or_else(|| {
            let Tag::List(list) = event.entity.nbt().get(&crate::glue::drawn::SHOWN.into())? else {
                return None;
            };
            let Tag::ByteArray(bytes) = list.first()? else {
                return None;
            };
            decode(bytes).into_iter().next().map(|(_, _, k)| k)
        });
        let Some(key) = key else {
            return;
        };
        if key.0.is_empty() && key.1.is_empty() {
            return;
        }
        for (i, (slot, item)) in [(spec.slots.first, &key.0), (spec.slots.last, &key.1)]
            .into_iter()
            .enumerate()
        {
            let Some(slot) = slot else {
                continue;
            };
            if item.is_empty() {
                continue;
            }
            let Some(stack) = frequency_stack(host, item) else {
                continue;
            };
            let block_item = host.item_uses_block_light(&stack, ItemDisplayContext::Fixed);
            let pose = slot.pose(block_item);
            event.draw.push();
            super::pose::apply(event.draw, &pose);
            event
                .draw
                .item(&stack, ItemDisplayContext::Fixed, None, i as i32);
            event.draw.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::{
        BlockEntityTypeKey, BlockMetadata as _, HostBlockStates as _, LevelHost,
    };
    use std::sync::OnceLock;

    const COAL: &str = "minecraft:coal";

    const TX_OFF: &str = "mymod:linked_tx[facing=north,power=0]";
    const TX_9: &str = "mymod:linked_tx[facing=north,power=9]";
    const TX_HIGH: &str = "mymod:linked_tx[facing=north,power=25]";
    const TX_NEG: &str = "mymod:linked_tx[facing=north,power=-3]";
    const RX_OFF: &str = "mymod:linked_rx[lit=false]";
    const RX_ON: &str = "mymod:linked_rx[lit=true]";
    const HYBRID_TX: &str = "mymod:linked_hybrid[mode=tx]";
    const HYBRID_RX: &str = "mymod:linked_hybrid[mode=rx]";
    const HYBRID_NONE: &str = "mymod:linked_hybrid[mode=off]";
    const CREATE_RX_OFF: &str = "create:redstone_link[facing=up,powered=false,receiver=true]";
    const CREATE_RX_ON: &str = "create:redstone_link[facing=up,powered=true,receiver=true]";
    const CREATE_TX_OFF: &str = "create:redstone_link[facing=up,powered=false,receiver=false]";

    static TX_KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
    static RX_KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
    static HYBRID_KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
    static RX_SIGNALS: Mutex<Vec<([i32; 3], i32)>> = Mutex::new(Vec::new());
    static DATA_RX_STATE: OnceLock<BlockState> = OnceLock::new();

    fn tx_signal(q: &SignalQuery<'_>) -> i32 {
        debug_assert!(q.level().block_state(q.host(), q.pos()).is_some());
        if let Some(Tag::Int(n)) = q.data.get(&"ManualPower".into()) {
            return *n;
        }
        q.property("power")
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or(0)
    }

    fn rx_callback(ctx: &mut SignalChange<'_>) {
        RX_SIGNALS.lock().unwrap().push((ctx.pos(), ctx.signal()));
        if let Some(on_state) = DATA_RX_STATE.get().copied()
            && ctx
                .level()
                .block_state(ctx.host(), ctx.pos())
                .is_some_and(|s| {
                    ctx.host().block_states().name(s.block()).ok() == Some("mymod:linked_rx")
                })
        {
            let target = if ctx.signal() > 0 {
                on_state
            } else {
                // Use default / off state via block_state_default when 0.
                ctx.host()
                    .block_state_default(on_state.block())
                    .unwrap_or(on_state)
            };
            let level = ctx.level();
            let pos = ctx.pos();
            let _ = level.set_block(
                ctx.host_mut(),
                pos,
                target,
                crate::glue::server::update_all(),
            );
        }
    }

    fn tx_spec(q: &LinkQuery<'_>) -> Option<LinkParticipant> {
        let facing = match q.property("facing") {
            Some("south") => Direction::South,
            Some("east") => Direction::East,
            Some("west") => Direction::West,
            Some("up") => Direction::Up,
            Some("down") => Direction::Down,
            _ => Direction::North,
        };
        Some(LinkParticipant::transmitter(
            LinkSlots::redstone_link(facing),
            tx_signal,
        ))
    }

    fn rx_spec(_: &LinkQuery<'_>) -> Option<LinkParticipant> {
        let slots = LinkSlots::new(
            FrequencySlot::new([0.25, 0.75, 0.05], Direction::North),
            FrequencySlot::new([0.75, 0.25, 0.05], Direction::North),
        );
        Some(LinkParticipant::receiver(slots, rx_callback))
    }

    fn hybrid_spec(q: &LinkQuery<'_>) -> Option<LinkParticipant> {
        if let Some(Tag::String(m)) = q.data.get(&"DataMode".into()) {
            let mode = m.to_string_lossy();
            return match mode.as_str() {
                "tx" => Some(LinkParticipant::transmitter(LinkSlots::none(), tx_signal)),
                "rx" => Some(LinkParticipant::receiver(LinkSlots::none(), rx_callback)),
                _ => None,
            };
        }
        match q.property("mode") {
            Some("tx") => Some(LinkParticipant::transmitter(LinkSlots::none(), tx_signal)),
            Some("rx") => Some(LinkParticipant::receiver(LinkSlots::none(), rx_callback)),
            _ => None,
        }
    }

    fn setup_links(r: &mut dyn Registrar) {
        crate::glue::redstone::parts::register(r);
        let tx = r
            .block_entity_type("mymod:linked_tx")
            .blocks(&["mymod:linked_tx"])
            .build();
        let rx = r
            .block_entity_type("mymod:linked_rx")
            .blocks(&["mymod:linked_rx"])
            .build();
        let hybrid = r
            .block_entity_type("mymod:linked_hybrid")
            .blocks(&["mymod:linked_hybrid"])
            .build();
        let _ = TX_KIND.set(tx);
        let _ = RX_KIND.set(rx);
        let _ = HYBRID_KIND.set(hybrid);
        register_link(r, "mymod:linked_tx", &tx, tx_spec).unwrap();
        register_link(r, "mymod:linked_rx", &rx, rx_spec).unwrap();
        register_link(r, "mymod:linked_hybrid", &hybrid, hybrid_spec).unwrap();
    }

    fn extra_states() -> [(&'static str, u16); 12] {
        [
            (TX_OFF, 0),
            (TX_9, 1),
            (TX_HIGH, 2),
            (TX_NEG, 3),
            (RX_OFF, 0),
            (RX_ON, 1),
            (HYBRID_TX, 0),
            (HYBRID_RX, 1),
            (HYBRID_NONE, 2),
            (CREATE_RX_OFF, 0),
            (CREATE_RX_ON, 1),
            (CREATE_TX_OFF, 2),
        ]
    }

    fn place_block_with_hooks(s: &mut TestServer, pos: [i32; 3], state_name: &str) {
        let old = s.blocks.get(&pos).copied().unwrap_or_else(|| s.state(AIR));
        let new = s.state(state_name);
        s.place(pos, state_name);
        let flags = crate::glue::server::update_all();
        let (old_id, new_id) = (
            crate::glue::states::id_or_none(old),
            crate::glue::states::id_or_none(new),
        );
        let lv = s.level_view();
        removed(&lv, 0, pos, old, new, flags);
        if old_id != 0 || new_id != 0 {
            crate::glue::block_changed(0, pos, old_id, new_id, flags);
        }
        placed(&lv, 0, pos, old, new, flags);
    }

    fn place_addon(
        s: &mut TestServer,
        pos: [i32; 3],
        state_name: &str,
        kind: BlockEntityTypeKey,
        data: Compound,
    ) {
        let old = s.blocks.get(&pos).copied().unwrap_or_else(|| s.state(AIR));
        let new = s.state(state_name);
        s.with_entity(pos, state_name, kind, data);
        let flags = crate::glue::server::update_all();
        let lv = s.level_view();
        removed(&lv, 0, pos, old, new, flags);
        placed(&lv, 0, pos, old, new, flags);
    }

    fn tick_redstone(s: &mut TestServer) {
        let mut lv = s.level();
        crate::glue::redstone::Redstone.level_tick(&mut lv);
        crate::glue::redstone::Redstone.write_entities(&mut lv);
    }

    fn save_addon_nbt(s: &TestServer, pos: [i32; 3]) -> Compound {
        let mut tag = s.entity_data.get(&pos).cloned().unwrap_or_default();
        let lv = s.level_view();
        if let Some(state) = lv.block_state(pos)
            && lv.state_block(state).is_some_and(is_registered_id)
        {
            write_link_nbt(s.fake.level.level(), pos, state.block(), &mut tag);
        }
        tag
    }

    fn load_addon_nbt(
        s: &mut TestServer,
        pos: [i32; 3],
        state_name: &str,
        kind: BlockEntityTypeKey,
        data: Compound,
    ) {
        s.place(pos, state_name);
        s.set_entity_kind(pos, kind);
        s.entity_data.insert(pos, data.clone());
        let level = s.fake.level.level();
        load_entity_data(s, level, pos, &data);
    }

    #[test]
    fn addon_tx_and_rx_interoperate_with_create_links_and_tune_via_clicks() {
        isolated_assembly(
            "glue::redstone::addon_links::tests::addon_tx_and_rx_interoperate_with_create_links_and_tune_via_clicks",
            || {
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &extra_states(),
                    &["minecraft:leather_boots"],
                    setup_links,
                );
                let _ = DATA_RX_STATE.set(s.state(RX_ON));
                RX_SIGNALS.lock().unwrap().clear();
                with_test_world(world, || {
                    s.join(0xA11CE);
                    let tx_pos = [0, 64, 0];
                    let create_rx_pos = [10, 64, 0];
                    let addon_rx_pos = [12, 64, 0];
                    let tx_kind = *TX_KIND.get().unwrap();
                    let rx_kind = *RX_KIND.get().unwrap();

                    // Place Create receiver and addon receiver + addon transmitter.
                    place_block_with_hooks(&mut s, create_rx_pos, CREATE_RX_OFF);
                    place_addon(&mut s, tx_pos, TX_OFF, tx_kind, Compound::new());
                    place_addon(&mut s, addon_rx_pos, RX_OFF, rx_kind, Compound::new());
                    // Give Create's receiver a stone block behind it so canSurvive keeps it.
                    s.place([10, 63, 0], crate::glue::trains::test_server::STONE);

                    // Clicking off-slot on the addon transmitter does not tune or cancel.
                    let coal = s.stack(COAL, 1);
                    let level = s.fake.level.level();
                    // Refreshing a block that isn't an addon link leaves Create's own link alone.
                    assert!(!refresh(&mut s, level, create_rx_pos));
                    let off_hit = crate::platform::__private::parts_installation::block_click(
                        crate::platform::LogicalSide::Server,
                        crate::platform::LevelDimension::Overworld,
                        tx_pos,
                        crate::platform::BlockHit::new(
                            [0.1, 64.1, 0.9],
                            Dir::North.offset(),
                            false,
                        ),
                        crate::platform::Hand::Main,
                        Some(&coal),
                        (0xA11CE, 0),
                    );
                    assert_eq!(handle_right_click(&mut s, &off_hit), None);

                    // Clicking the first frequency slot tunes it and cancels the block click.
                    let first_slot = slot_offset(Dir::North, true);
                    let on_hit = crate::platform::__private::parts_installation::block_click(
                        crate::platform::LogicalSide::Server,
                        crate::platform::LevelDimension::Overworld,
                        tx_pos,
                        crate::platform::BlockHit::new(
                            [
                                f64::from(tx_pos[0]) + first_slot[0],
                                f64::from(tx_pos[1]) + first_slot[1],
                                f64::from(tx_pos[2]) + first_slot[2],
                            ],
                            Dir::North.offset(),
                            false,
                        ),
                        crate::platform::Hand::Main,
                        Some(&coal),
                        (0xA11CE, 0),
                    );
                    assert_eq!(
                        handle_right_click(&mut s, &on_hit),
                        Some(InteractionResult::Success)
                    );

                    // Tune both receivers to coal via set_frequency as well.
                    assert!(set_frequency(
                        &mut s,
                        level,
                        create_rx_pos,
                        true,
                        Some(&coal)
                    ));
                    assert!(set_frequency(
                        &mut s,
                        level,
                        addon_rx_pos,
                        true,
                        Some(&coal)
                    ));

                    // Also check dyed item separation: dyed leather_boots differs from plain.
                    let mut dyed_a = s.stack("minecraft:leather_boots", 1);
                    dyed_a
                        .set_components(Compound::from([(
                            "minecraft:dyed_color".into(),
                            Tag::Compound(Compound::from([("rgb".into(), Tag::Int(0xFF0000))])),
                        )]))
                        .unwrap();
                    let mut dyed_b = s.stack("minecraft:leather_boots", 1);
                    dyed_b
                        .set_components(Compound::from([(
                            "minecraft:dyed_color".into(),
                            Tag::Compound(Compound::from([("rgb".into(), Tag::Int(0x0000FF))])),
                        )]))
                        .unwrap();
                    assert!(set_frequency(&mut s, level, tx_pos, false, Some(&dyed_a)));
                    assert!(set_frequency(
                        &mut s,
                        level,
                        create_rx_pos,
                        false,
                        Some(&dyed_b)
                    ));
                    assert!(set_frequency(
                        &mut s,
                        level,
                        addon_rx_pos,
                        false,
                        Some(&dyed_a)
                    ));

                    // A frequency read from saved data without a host keeps its components: the
                    // decode is lossless even where only a `LevelHost` is at hand.
                    let dyed_key = crate::glue::redstone::frequency_key(&s, Some(&dyed_a));
                    assert_eq!(key_from_nbt(None, Some(&key_to_nbt(&dyed_key))), dyed_key);

                    // Change transmitter power to 9 -> addon receiver turns on, Create receiver with wrong dye stays off.
                    place_block_with_hooks(&mut s, tx_pos, TX_9);
                    tick_redstone(&mut s);
                    assert_eq!(transmitted_signal(level, tx_pos), Some(9));
                    assert_eq!(received_signal(level, addon_rx_pos), Some(9));
                    assert_eq!(received_signal(level, create_rx_pos), Some(0));
                    assert_eq!(s.blocks[&create_rx_pos], s.state(CREATE_RX_OFF));
                    assert_eq!(s.blocks[&addon_rx_pos], s.state(RX_ON));
                    assert!(RX_SIGNALS.lock().unwrap().contains(&(addon_rx_pos, 9)));

                    // Retune Create receiver to dyed_a -> Create receiver now hears 9!
                    assert!(set_frequency(
                        &mut s,
                        level,
                        create_rx_pos,
                        false,
                        Some(&dyed_a)
                    ));
                    tick_redstone(&mut s);
                    assert_eq!(received_signal(level, create_rx_pos), Some(9));
                    assert_eq!(s.blocks[&create_rx_pos], s.state(CREATE_RX_ON));

                    // Signal clamping: >15 clamps to 15, <0 clamps to 0.
                    place_block_with_hooks(&mut s, tx_pos, TX_HIGH);
                    tick_redstone(&mut s);
                    assert_eq!(transmitted_signal(level, tx_pos), Some(15));
                    assert_eq!(received_signal(level, create_rx_pos), Some(15));

                    place_block_with_hooks(&mut s, tx_pos, TX_NEG);
                    tick_redstone(&mut s);
                    assert_eq!(transmitted_signal(level, tx_pos), Some(0));
                    assert_eq!(received_signal(level, create_rx_pos), Some(0));
                    assert_eq!(received_signal(level, addon_rx_pos), Some(0));

                    // Manual data change + notify_signal_change without block state change.
                    s.entity_data
                        .get_mut(&tx_pos)
                        .unwrap()
                        .insert("ManualPower".into(), Tag::Int(6));
                    assert!(notify_signal_change(&mut s, level, tx_pos));
                    tick_redstone(&mut s);
                    assert_eq!(received_signal(level, create_rx_pos), Some(6));
                    assert_eq!(received_signal(level, addon_rx_pos), Some(6));

                    // Removing transmitter turns receivers off.
                    place_block_with_hooks(&mut s, tx_pos, AIR);
                    tick_redstone(&mut s);
                    assert_eq!(received_signal(level, create_rx_pos), Some(0));
                    assert_eq!(received_signal(level, addon_rx_pos), Some(0));
                    assert_eq!(s.blocks[&create_rx_pos], s.state(CREATE_RX_OFF));
                });
            },
        );
    }

    #[test]
    fn persistence_chunk_unload_reload_and_new_position_reset() {
        isolated_assembly(
            "glue::redstone::addon_links::tests::persistence_chunk_unload_reload_and_new_position_reset",
            || {
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &extra_states(),
                    &["minecraft:leather_boots"],
                    setup_links,
                );
                let tx_pos = [2, 64, 2]; // chunk [0, 0]
                let rx_pos = [20, 64, 2]; // chunk [1, 0]
                let tx_kind = *TX_KIND.get().unwrap();
                let saved_tx = with_test_world(world, || {
                    let level = s.fake.level.level();
                    place_block_with_hooks(&mut s, rx_pos, CREATE_RX_OFF);
                    s.place([20, 63, 2], crate::glue::trains::test_server::STONE);
                    place_addon(&mut s, tx_pos, TX_9, tx_kind, Compound::new());

                    let coal = s.stack(COAL, 1);
                    let mut dyed = s.stack("minecraft:leather_boots", 1);
                    dyed.set_components(Compound::from([(
                        "minecraft:dyed_color".into(),
                        Tag::Compound(Compound::from([("rgb".into(), Tag::Int(0x00FF00))])),
                    )]))
                    .unwrap();
                    assert!(set_frequency(&mut s, level, tx_pos, true, Some(&coal)));
                    assert!(set_frequency(&mut s, level, tx_pos, false, Some(&dyed)));
                    assert!(set_frequency(&mut s, level, rx_pos, true, Some(&coal)));
                    assert!(set_frequency(&mut s, level, rx_pos, false, Some(&dyed)));
                    tick_redstone(&mut s);
                    assert_eq!(received_signal(level, rx_pos), Some(9));

                    // Save NBT from block entity while active.
                    let saved = save_addon_nbt(&s, tx_pos);
                    assert_eq!(saved.get(&TRANSMIT.into()), Some(&Tag::Int(9)));
                    assert!(saved.contains_key(&LAST_KNOWN_POSITION.into()));

                    // Chunk unload of [0, 0] removes tx from network and drops rx in chunk [1, 0] to 0.
                    crate::glue::kinetics::Kinetics.chunk_unload(0, [0, 0]);
                    crate::glue::forget_column(0, [0, 0]);
                    crate::glue::redstone::Redstone.chunk_unload(0, [0, 0]);
                    tick_redstone(&mut s);
                    assert_eq!(received_signal(level, rx_pos), Some(0));
                    assert!(!is_link_at(0, tx_pos));

                    // Reload at same position restores frequencies & Transmit=9 without needing neighbor signal.
                    load_addon_nbt(&mut s, tx_pos, TX_OFF, tx_kind, saved.clone());
                    tick_redstone(&mut s);
                    assert_eq!(received_signal(level, rx_pos), Some(9));
                    let read_back = frequencies(&s, level, tx_pos).unwrap();
                    assert_eq!(read_back.first, Some(coal));
                    assert_eq!(read_back.last, Some(dyed));
                    saved
                });

                // Loading the same NBT at a different position (LastKnownPosition mismatch) treats it
                // as a new position: keeps frequencies, clears old Transmit=9 and evaluates TX_OFF -> 0.
                let (mut s2, world2) = TestServer::with_extra_states_and_items(
                    &extra_states(),
                    &["minecraft:leather_boots"],
                    setup_links,
                );
                with_test_world(world2, || {
                    let level = s2.fake.level.level();
                    let moved_tx = [6, 64, 6];
                    place_block_with_hooks(&mut s2, rx_pos, CREATE_RX_OFF);
                    s2.place([20, 63, 2], crate::glue::trains::test_server::STONE);
                    let coal = s2.stack(COAL, 1);
                    let mut dyed = s2.stack("minecraft:leather_boots", 1);
                    dyed.set_components(Compound::from([(
                        "minecraft:dyed_color".into(),
                        Tag::Compound(Compound::from([("rgb".into(), Tag::Int(0x00FF00))])),
                    )]))
                    .unwrap();
                    assert!(set_frequency(&mut s2, level, rx_pos, true, Some(&coal)));
                    assert!(set_frequency(&mut s2, level, rx_pos, false, Some(&dyed)));

                    // `/clone` and structure placement deliver the block entity first and its
                    // saved NBT to `load_additional` afterwards.
                    place_addon(
                        &mut s2,
                        moved_tx,
                        TX_OFF,
                        *TX_KIND.get().unwrap(),
                        Compound::new(),
                    );
                    load_entity_data(&mut s2, level, moved_tx, &Compound::new());
                    assert_eq!(
                        frequencies(&s2, level, moved_tx),
                        Some(Frequencies::default())
                    );
                    s2.entity_data.insert(moved_tx, saved_tx.clone());
                    queue_link_load(level, moved_tx, s2.state(TX_OFF).block(), &saved_tx);
                    assert_eq!(save_addon_nbt(&s2, moved_tx), saved_tx);
                    assert_eq!(
                        frequencies(&s2, level, moved_tx),
                        Some(Frequencies::default())
                    );
                    tick_redstone(&mut s2);
                    assert_eq!(
                        frequencies(&s2, level, moved_tx),
                        Some(Frequencies::new(Some(coal), Some(dyed)))
                    );
                    assert_eq!(transmitted_signal(level, moved_tx), Some(0));
                    assert_eq!(received_signal(level, rx_pos), Some(0));
                    assert_eq!(
                        save_addon_nbt(&s2, moved_tx).get(&LAST_KNOWN_POSITION.into()),
                        Some(&Tag::Long(pos_as_long(moved_tx)))
                    );
                });
            },
        );
    }

    #[test]
    fn offhand_slot_click_does_not_override_main_hand_tools() {
        isolated_assembly(
            "glue::redstone::addon_links::tests::offhand_slot_click_does_not_override_main_hand_tools",
            || {
                let (mut server, world) = TestServer::with_extra_states_and_items(
                    &extra_states(),
                    &[
                        "minecraft:redstone",
                        "create:linked_controller",
                        "create:wrench",
                    ],
                    setup_links,
                );
                with_test_world(world, || {
                    let player = 0xA11CE;
                    server.join(player);
                    let level = server.fake.level.level();
                    let pos = [0, 64, 0];
                    place_addon(
                        &mut server,
                        pos,
                        RX_OFF,
                        *RX_KIND.get().unwrap(),
                        Compound::new(),
                    );
                    let coal = server.stack(COAL, 1);
                    let replacement = server.stack("minecraft:redstone", 1);
                    assert!(set_frequency(&mut server, level, pos, true, Some(&coal)));
                    let click = |stack| {
                        crate::platform::__private::parts_installation::block_click(
                            crate::platform::LogicalSide::Server,
                            crate::platform::LevelDimension::Overworld,
                            pos,
                            crate::platform::BlockHit::new(
                                [0.25, 64.75, 0.05],
                                Dir::North.offset(),
                                false,
                            ),
                            Hand::Off,
                            stack,
                            (player, 0),
                        )
                    };
                    for tool in ["create:linked_controller", "create:wrench"] {
                        let tool = server.stack(tool, 1);
                        server.act(player, Some(&tool));
                        for held in [None, Some(&replacement)] {
                            assert_eq!(handle_right_click(&mut server, &click(held)), None);
                            assert_eq!(
                                frequencies(&server, level, pos),
                                Some(Frequencies::new(Some(coal.clone()), None))
                            );
                        }
                    }
                    server.act(player, None);
                    assert_eq!(
                        handle_right_click(&mut server, &click(Some(&replacement))),
                        Some(InteractionResult::Success)
                    );
                    assert_eq!(
                        frequencies(&server, level, pos),
                        Some(Frequencies::new(Some(replacement), None))
                    );
                });
            },
        );
    }

    #[test]
    fn tuning_syncs_entity_data_for_clone_without_loading_it() {
        isolated_assembly(
            "glue::redstone::addon_links::tests::tuning_syncs_entity_data_for_clone_without_loading_it",
            || {
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &extra_states(),
                    &["minecraft:redstone", "minecraft:leather_boots"],
                    setup_links,
                );
                with_test_world(world, || {
                    let level = s.fake.level.level();
                    let tx_pos = [0, 64, 0];
                    let rx_pos = [10, 64, 0];
                    let rx2_pos = [12, 64, 0];
                    let tx_kind = *TX_KIND.get().unwrap();
                    let rx_kind = *RX_KIND.get().unwrap();
                    place_addon(&mut s, tx_pos, TX_OFF, tx_kind, Compound::new());
                    place_addon(&mut s, rx_pos, RX_OFF, rx_kind, Compound::new());
                    place_addon(&mut s, rx2_pos, RX_OFF, rx_kind, Compound::new());
                    s.join(0xA11CE);
                    let coal = s.stack(COAL, 1);
                    let redstone = s.stack("minecraft:redstone", 1);
                    let coal_key = frequency_key(&s, Some(&coal));
                    let redstone_key = frequency_key(&s, Some(&redstone));

                    // set_frequency writes the resident data immediately, with no queued reload.
                    assert!(set_frequency(&mut s, level, rx_pos, true, Some(&coal)));
                    assert!(set_frequency(&mut s, level, rx_pos, false, Some(&redstone)));
                    let data = s.entity_data.get(&rx_pos).cloned().unwrap_or_default();
                    assert_eq!(
                        nbt_key(Some(&s), &data),
                        (coal_key.clone(), redstone_key.clone())
                    );
                    assert_eq!(
                        data.get(&LAST_KNOWN_POSITION.into()),
                        Some(&Tag::Long(pos_as_long(rx_pos)))
                    );
                    assert!(PENDING.with_borrow(HashMap::is_empty));

                    // click tuning does the same.
                    let first_slot = slot_offset(Dir::North, true);
                    let on_hit = crate::platform::__private::parts_installation::block_click(
                        crate::platform::LogicalSide::Server,
                        crate::platform::LevelDimension::Overworld,
                        tx_pos,
                        crate::platform::BlockHit::new(
                            [
                                f64::from(tx_pos[0]) + first_slot[0],
                                f64::from(tx_pos[1]) + first_slot[1],
                                f64::from(tx_pos[2]) + first_slot[2],
                            ],
                            Dir::North.offset(),
                            false,
                        ),
                        crate::platform::Hand::Main,
                        Some(&coal),
                        (0xA11CE, 0),
                    );
                    assert_eq!(
                        handle_right_click(&mut s, &on_hit),
                        Some(InteractionResult::Success)
                    );
                    let data = s.entity_data.get(&tx_pos).cloned().unwrap_or_default();
                    assert_eq!(nbt_key(Some(&s), &data), (coal_key.clone(), String::new()));
                    assert_eq!(
                        data.get(&LAST_KNOWN_POSITION.into()),
                        Some(&Tag::Long(pos_as_long(tx_pos)))
                    );
                    assert!(PENDING.with_borrow(HashMap::is_empty));

                    // clipboard paste writes the destination's resident data too.
                    {
                        let mut lv = s.level();
                        let player = lv.host.fake_player(lv.level, 43, "Tester").unwrap();
                        let copied = crate::glue::redstone::clipboard_values::write(
                            &mut lv,
                            player,
                            rx_pos,
                            Dir::North,
                        )
                        .expect("addon link writes Frequencies to clipboard");
                        assert!(crate::glue::redstone::clipboard_values::read(
                            &mut lv,
                            player,
                            rx2_pos,
                            Dir::North,
                            &copied,
                        ));
                    }
                    let data = s.entity_data.get(&rx2_pos).cloned().unwrap_or_default();
                    assert_eq!(
                        nbt_key(Some(&s), &data),
                        (coal_key.clone(), redstone_key.clone())
                    );
                    assert_eq!(
                        data.get(&LAST_KNOWN_POSITION.into()),
                        Some(&Tag::Long(pos_as_long(rx2_pos)))
                    );
                    assert!(PENDING.with_borrow(HashMap::is_empty));

                    // An empty-hand click clears the slot in the resident data too.
                    let clear_hit = crate::platform::__private::parts_installation::block_click(
                        crate::platform::LogicalSide::Server,
                        crate::platform::LevelDimension::Overworld,
                        tx_pos,
                        crate::platform::BlockHit::new(
                            [
                                f64::from(tx_pos[0]) + first_slot[0],
                                f64::from(tx_pos[1]) + first_slot[1],
                                f64::from(tx_pos[2]) + first_slot[2],
                            ],
                            Dir::North.offset(),
                            false,
                        ),
                        crate::platform::Hand::Main,
                        None,
                        (0xA11CE, 0),
                    );
                    assert_eq!(
                        handle_right_click(&mut s, &clear_hit),
                        Some(InteractionResult::Success)
                    );
                    let data = s.entity_data.get(&tx_pos).cloned().unwrap_or_default();
                    assert_eq!(nbt_key(Some(&s), &data), (String::new(), String::new()));
                    assert!(PENDING.with_borrow(HashMap::is_empty));

                    // A clone copies the resident data without save_additional; the late load
                    // applies its tuning on the next tick.
                    let snapshot = s.entity_data.get(&rx_pos).cloned().unwrap();
                    let clone_pos = [20, 64, 0];
                    place_addon(&mut s, clone_pos, RX_OFF, rx_kind, Compound::new());
                    queue_link_load(level, clone_pos, s.state(RX_OFF).block(), &snapshot);
                    assert!(PENDING.with_borrow(|p| p.contains_key(&(level, clone_pos))));
                    tick_redstone(&mut s);
                    assert_eq!(
                        frequencies(&s, level, clone_pos),
                        Some(Frequencies::new(Some(coal.clone()), Some(redstone.clone())))
                    );
                    assert!(PENDING.with_borrow(HashMap::is_empty));

                    // Clearing one slot replaces the old item rather than merging over it.
                    assert!(set_frequency(&mut s, level, rx_pos, true, None));
                    let data = s.entity_data.get(&rx_pos).cloned().unwrap_or_default();
                    assert_eq!(
                        nbt_key(Some(&s), &data),
                        (String::new(), redstone_key.clone())
                    );
                    let snapshot = s.entity_data.get(&rx_pos).cloned().unwrap();
                    let clone_cleared = [22, 64, 0];
                    place_addon(&mut s, clone_cleared, RX_OFF, rx_kind, Compound::new());
                    queue_link_load(level, clone_cleared, s.state(RX_OFF).block(), &snapshot);
                    tick_redstone(&mut s);
                    assert_eq!(
                        frequencies(&s, level, clone_cleared),
                        Some(Frequencies::new(None, Some(redstone.clone())))
                    );

                    // Clearing both slots leaves both empty.
                    assert!(set_frequency(&mut s, level, rx_pos, false, None));
                    let data = s.entity_data.get(&rx_pos).cloned().unwrap_or_default();
                    assert_eq!(nbt_key(Some(&s), &data), (String::new(), String::new()));
                    let snapshot = s.entity_data.get(&rx_pos).cloned().unwrap();
                    let clone_empty = [24, 64, 0];
                    place_addon(&mut s, clone_empty, RX_OFF, rx_kind, Compound::new());
                    queue_link_load(level, clone_empty, s.state(RX_OFF).block(), &snapshot);
                    tick_redstone(&mut s);
                    assert_eq!(
                        frequencies(&s, level, clone_empty),
                        Some(Frequencies::new(None, None))
                    );

                    // Replacing dyed boots with plain ones drops the old components.
                    let plain = s.stack("minecraft:leather_boots", 1);
                    let mut dyed = plain.clone();
                    dyed.set_components(Compound::from([(
                        "minecraft:dyed_color".into(),
                        Tag::Compound(Compound::from([("rgb".into(), Tag::Int(0x00FF00))])),
                    )]))
                    .unwrap();
                    let dyed_key = frequency_key(&s, Some(&dyed));
                    let plain_key = frequency_key(&s, Some(&plain));
                    assert_ne!(dyed_key, plain_key);
                    assert!(set_frequency(&mut s, level, rx_pos, true, Some(&dyed)));
                    let data = s.entity_data.get(&rx_pos).cloned().unwrap_or_default();
                    assert_eq!(
                        key_from_nbt(Some(&s), data.get(&FREQUENCY_FIRST.into())),
                        dyed_key
                    );
                    assert!(set_frequency(&mut s, level, rx_pos, true, Some(&plain)));
                    let data = s.entity_data.get(&rx_pos).cloned().unwrap_or_default();
                    assert_eq!(
                        key_from_nbt(Some(&s), data.get(&FREQUENCY_FIRST.into())),
                        plain_key
                    );
                    let snapshot = s.entity_data.get(&rx_pos).cloned().unwrap();
                    let clone_plain = [26, 64, 0];
                    place_addon(&mut s, clone_plain, RX_OFF, rx_kind, Compound::new());
                    queue_link_load(level, clone_plain, s.state(RX_OFF).block(), &snapshot);
                    tick_redstone(&mut s);
                    assert_eq!(
                        frequencies(&s, level, clone_plain),
                        Some(Frequencies::new(Some(plain), None))
                    );
                    assert!(PENDING.with_borrow(HashMap::is_empty));
                });
            },
        );
    }

    #[test]
    fn inactive_links_keep_current_frequencies_across_state_changes_and_saves() {
        isolated_assembly(
            "glue::redstone::addon_links::tests::inactive_links_keep_current_frequencies_across_state_changes_and_saves",
            || {
                let (mut server, world) = TestServer::with_extra_states_and_items(
                    &extra_states(),
                    &["minecraft:redstone"],
                    setup_links,
                );
                with_test_world(world, || {
                    let level = server.fake.level.level();
                    let pos = [0, 64, 0];
                    let kind = *HYBRID_KIND.get().unwrap();
                    let original = Compound::from([(FREQUENCY_FIRST.into(), key_to_nbt(COAL))]);
                    let redstone = server.stack("minecraft:redstone", 1);
                    place_addon(&mut server, pos, HYBRID_TX, kind, original.clone());
                    assert!(set_frequency(&mut server, level, pos, true, None));
                    assert!(set_frequency(
                        &mut server,
                        level,
                        pos,
                        false,
                        Some(&redstone)
                    ));
                    let tuned = Some(Frequencies::new(None, Some(redstone)));

                    place_addon(&mut server, pos, HYBRID_NONE, kind, original.clone());
                    assert_eq!(frequencies(&server, level, pos), None);
                    let saved = save_addon_nbt(&server, pos);
                    assert_eq!(
                        nbt_key(Some(&server), &saved),
                        (String::new(), "minecraft:redstone".into())
                    );
                    place_addon(&mut server, pos, HYBRID_RX, kind, original.clone());
                    assert_eq!(frequencies(&server, level, pos), tuned);

                    let data = server.entity_data.get_mut(&pos).unwrap();
                    data.insert("DataMode".into(), Tag::String("off".into()));
                    assert!(refresh(&mut server, level, pos));
                    assert_eq!(frequencies(&server, level, pos), None);
                    let data = server.entity_data.get_mut(&pos).unwrap();
                    data.insert("DataMode".into(), Tag::String("rx".into()));
                    assert!(refresh(&mut server, level, pos));
                    assert_eq!(frequencies(&server, level, pos), tuned);

                    place_addon(&mut server, pos, HYBRID_NONE, kind, original);
                    chunk_unload(0, [0, 0]);
                    load_addon_nbt(&mut server, pos, HYBRID_NONE, kind, saved);
                    assert_eq!(frequencies(&server, level, pos), None);
                    place_addon(&mut server, pos, HYBRID_RX, kind, Compound::new());
                    assert_eq!(frequencies(&server, level, pos), tuned);
                });
            },
        );
    }

    #[test]
    fn tx_rx_mode_toggle_refresh_virtual_transmitters_clipboard_and_controller() {
        isolated_assembly(
            "glue::redstone::addon_links::tests::tx_rx_mode_toggle_refresh_virtual_transmitters_clipboard_and_controller",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states_and_items(&extra_states(), &[], setup_links);
                RX_SIGNALS.lock().unwrap().clear();
                with_test_world(world, || {
                    let level = s.fake.level.level();
                    let h_pos = [0, 64, 0];
                    let rx_pos = [10, 64, 0];
                    let far_rx = [300, 64, 0];
                    let hybrid_kind = *HYBRID_KIND.get().unwrap();
                    let rx_kind = *RX_KIND.get().unwrap();

                    // Hybrid starts as TX with ManualPower=11, addon RX listens.
                    place_addon(
                        &mut s,
                        h_pos,
                        HYBRID_TX,
                        hybrid_kind,
                        Compound::from([("ManualPower".into(), Tag::Int(11))]),
                    );
                    place_addon(&mut s, rx_pos, RX_OFF, rx_kind, Compound::new());
                    let coal = s.stack(COAL, 1);
                    assert!(set_frequency(&mut s, level, h_pos, true, Some(&coal)));
                    assert!(set_frequency(&mut s, level, rx_pos, true, Some(&coal)));
                    tick_redstone(&mut s);
                    assert_eq!(received_signal(level, rx_pos), Some(11));
                    assert_eq!(has_loaded_power(&s, Some(&coal), None), Some(true));
                    assert_eq!(is_listened(&s, level, Some(&coal), None), Some(true));

                    // Refresh via block entity DataMode="rx" switches hybrid from tx to rx!
                    s.entity_data
                        .get_mut(&h_pos)
                        .unwrap()
                        .insert("DataMode".into(), Tag::String("rx".into()));
                    assert!(refresh(&mut s, level, h_pos));
                    tick_redstone(&mut s);
                    assert_eq!(received_signal(level, rx_pos), Some(0));
                    assert_eq!(has_loaded_power(&s, Some(&coal), None), Some(false));

                    // Virtual transmitter (Tweaked Controllers analog strength) powers both receivers.
                    let vid = add_virtual_transmitter(&s, level, [5, 64, 0], Some(&coal), None, 7)
                        .unwrap();
                    tick_redstone(&mut s);
                    assert_eq!(received_signal(level, rx_pos), Some(7));
                    assert_eq!(received_signal(level, h_pos), Some(7));
                    assert_eq!(has_loaded_power(&s, Some(&coal), None), Some(true));

                    // Place far receiver outside 256 blocks, update & move virtual transmitter there.
                    place_addon(&mut s, far_rx, RX_OFF, rx_kind, Compound::new());
                    assert!(set_frequency(&mut s, level, far_rx, true, Some(&coal)));
                    assert!(update_virtual_transmitter(level, vid, [290, 64, 0], 13));
                    tick_redstone(&mut s);
                    assert_eq!(received_signal(level, rx_pos), Some(0));
                    assert_eq!(received_signal(level, far_rx), Some(13));

                    assert!(remove_virtual_transmitter(level, vid));
                    tick_redstone(&mut s);
                    assert_eq!(received_signal(level, far_rx), Some(0));

                    // Slot presence: hybrid uses LinkSlots::none(), rx_pos uses custom slots.
                    assert!(!has_slots_at(0, h_pos));
                    assert!(has_slots_at(0, rx_pos));

                    // Refresh to DataMode="off" removes hybrid from the network.
                    s.entity_data
                        .get_mut(&h_pos)
                        .unwrap()
                        .insert("DataMode".into(), Tag::String("off".into()));
                    assert!(refresh(&mut s, level, h_pos));
                    assert!(!is_link_at(0, h_pos));

                    // Clipboard copy/paste works on addon link blocks with slots.
                    let rx2_pos = [14, 64, 0];
                    place_addon(&mut s, rx2_pos, RX_OFF, rx_kind, Compound::new());
                    assert!(set_frequency(&mut s, level, rx_pos, true, Some(&coal)));
                    let mut lv = s.level();
                    let player = lv.host.fake_player(lv.level, 42, "Tester").unwrap();
                    let copied = crate::glue::redstone::clipboard_values::write(
                        &mut lv,
                        player,
                        rx_pos,
                        Dir::North,
                    )
                    .expect("addon link writes Frequencies to clipboard");
                    assert!(crate::glue::redstone::clipboard_values::read(
                        &mut lv,
                        player,
                        rx2_pos,
                        Dir::North,
                        &copied,
                    ));
                    assert_eq!(
                        frequencies(&s, level, rx2_pos),
                        Some(Frequencies::new(Some(coal), None))
                    );
                    assert_eq!(LINK_RANGE, 256);
                    let custom_slot = FrequencySlot::new([0.25, 0.75, 0.05], Direction::North)
                        .with_scale(0.3)
                        .with_rotation(90.0, 15.0);
                    let opt_slots = LinkSlots::with_optional(Some(custom_slot), None);
                    assert!(
                        opt_slots.any() && opt_slots.first.is_some() && opt_slots.last.is_none()
                    );
                    let _pose = custom_slot.pose(false);
                });
            },
        );
    }

    #[test]
    fn register_link_refuses_alias_blocks_and_create_kinetic_kind() {
        isolated_assembly(
            "glue::redstone::addon_links::tests::register_link_refuses_alias_blocks_and_create_kinetic_kind",
            || {
                let _ = TestServer::with_extra_states(&[], &[], |r| {
                    crate::glue::states::register(r);
                    crate::glue::kinetics::register_kinetics(r);
                    let own_kind = r
                        .block_entity_type("mymod:other")
                        .blocks(&["mymod:alias_shaft"])
                        .build();
                    let create_kind = crate::glue::kinetics::kind().unwrap();
                    assert_eq!(
                        crate::glue::states::add_alias(
                            r,
                            "mymod:alias_shaft",
                            create_engine::Block::Shaft
                        ),
                        Ok(())
                    );
                    assert_eq!(
                        register_link(r, "mymod:alias_shaft", &own_kind, hybrid_spec),
                        Err(RegisterLinkError::ActsAsCreate {
                            block: "mymod:alias_shaft".into()
                        })
                    );
                    assert_eq!(
                        register_link(r, "mymod:not_alias", &create_kind, hybrid_spec),
                        Err(RegisterLinkError::ActsAsCreate {
                            block: "mymod:not_alias".into()
                        })
                    );
                });
            },
        );
    }

    #[test]
    fn register_link_validates_ids_and_reserved_namespaces() {
        isolated_assembly(
            "glue::redstone::addon_links::tests::register_link_validates_ids_and_reserved_namespaces",
            || {
                let _ = TestServer::with_extra_states(&[], &[], |r| {
                    let kind = r
                        .block_entity_type("apitest:links")
                        .blocks(&["apitest:link_tx"])
                        .build();
                    for bad in ["tx", ":tx", "mymod:", "MyMod:tx", "my mod:tx", "a:b:c"] {
                        assert_eq!(
                            register_link(r, bad, &kind, hybrid_spec),
                            Err(RegisterLinkError::InvalidId { block: bad.into() }),
                            "{bad}"
                        );
                    }
                    for reserved in ["create:redstone_link", "minecraft:redstone_lamp"] {
                        assert_eq!(
                            register_link(r, reserved, &kind, hybrid_spec),
                            Err(RegisterLinkError::ReservedNamespace {
                                block: reserved.into()
                            }),
                            "{reserved}"
                        );
                    }
                    assert_eq!(
                        register_link(r, "apitest:link_tx", &kind, hybrid_spec),
                        Ok(())
                    );
                    // A second registration for the same block replaces the callback cleanly.
                    assert_eq!(
                        register_link(r, "apitest:link_tx", &kind, hybrid_spec),
                        Ok(())
                    );
                });
            },
        );
    }

    #[test]
    fn register_link_refuses_other_addon_roles_and_rebinding() {
        isolated_assembly(
            "glue::redstone::addon_links::tests::register_link_refuses_other_addon_roles_and_rebinding",
            || {
                let _ = TestServer::with_extra_states(&[], &[], |r| {
                    crate::glue::states::register(r);
                    crate::glue::kinetics::register_kinetics(r);
                    let kind = r
                        .block_entity_type("mymod:link_conflict")
                        .blocks(&["mymod:link_conflict"])
                        .build();
                    let other = r
                        .block_entity_type("mymod:link_other")
                        .blocks(&["mymod:link_other"])
                        .build();
                    assert_eq!(
                        register_link(r, "mymod:link_conflict", &kind, hybrid_spec),
                        Ok(())
                    );
                    assert_eq!(
                        register_link(r, "mymod:link_conflict", &other, hybrid_spec),
                        Err(RegisterLinkError::AlreadyRegistered {
                            block: "mymod:link_conflict".into()
                        })
                    );
                    assert_eq!(
                        crate::api::kinetics::register_part(
                            r,
                            "mymod:link_conflict",
                            &kind,
                            |_| None
                        ),
                        Err(crate::api::kinetics::RegisterPartError::ConflictingRole {
                            block: "mymod:link_conflict".into()
                        })
                    );
                    assert_eq!(
                        crate::api::processing::register_belt_processing(
                            "mymod:link_conflict",
                            |_| crate::api::processing::Process::Pass
                        ),
                        Err(
                            crate::api::processing::RegisterProcessingError::ConflictingRole {
                                block: "mymod:link_conflict".into()
                            }
                        )
                    );
                    assert_eq!(
                        crate::api::blocks::acts_as(
                            r,
                            "mymod:link_conflict",
                            &kind,
                            "create:shaft"
                        ),
                        Err(crate::api::blocks::ActsAsError::AlreadyRegistered {
                            block: "mymod:link_conflict".into()
                        })
                    );

                    // The other direction: a belt machine's block can't become a link.
                    crate::api::processing::register_belt_processing("mymod:proc_conflict", |_| {
                        crate::api::processing::Process::Pass
                    })
                    .unwrap();
                    let proc_kind = r
                        .block_entity_type("mymod:proc_conflict")
                        .blocks(&["mymod:proc_conflict"])
                        .build();
                    assert_eq!(
                        register_link(r, "mymod:proc_conflict", &proc_kind, hybrid_spec),
                        Err(RegisterLinkError::ConflictingRole {
                            block: "mymod:proc_conflict".into()
                        })
                    );
                });
            },
        );
    }

    #[test]
    fn a_panicking_link_leaves_its_network_and_keeps_its_frequency() {
        isolated_assembly(
            "glue::redstone::addon_links::tests::a_panicking_link_leaves_its_network_and_keeps_its_frequency",
            || {
                fn setup(r: &mut dyn Registrar) {
                    crate::glue::redstone::parts::register(r);
                    for id in ["mymod:linked_tx", "mymod:linked_rx", "mymod:linked_hybrid"] {
                        r.block_key(id);
                    }
                    let kinds = ["mymod:linked_tx", "mymod:linked_rx"]
                        .map(|id| r.block_entity_type(id).blocks(&[id]).build());
                    let _ = TX_KIND.set(kinds[0]);
                    let _ = RX_KIND.set(kinds[1]);
                    register_link(r, "mymod:linked_tx", &kinds[0], |_| {
                        Some(LinkParticipant::transmitter(LinkSlots::none(), |q| {
                            let power = tx_signal(q);
                            assert_eq!(power, 9, "boom");
                            power
                        }))
                    })
                    .unwrap();
                    register_link(r, "mymod:linked_rx", &kinds[1], |_| {
                        Some(LinkParticipant::receiver(LinkSlots::none(), |_| {
                            panic!("boom")
                        }))
                    })
                    .unwrap();
                }
                let (mut s, world) =
                    TestServer::with_extra_states_and_items(&extra_states(), &[], setup);
                with_test_world(world, || {
                    let (tx, rx, own) = ([0, 64, 0], [12, 64, 0], [10, 64, 0]);
                    s.place([10, 63, 0], crate::glue::trains::test_server::STONE);
                    place_block_with_hooks(&mut s, own, CREATE_RX_OFF);
                    place_addon(&mut s, tx, TX_9, *TX_KIND.get().unwrap(), Compound::new());
                    place_addon(&mut s, rx, RX_OFF, *RX_KIND.get().unwrap(), Compound::new());
                    let coal = s.stack(COAL, 1);
                    let level = s.fake.level.level();
                    for pos in [tx, rx, own] {
                        assert!(set_frequency(&mut s, level, pos, true, Some(&coal)));
                    }
                    // Told its signal, the receiver panics; Create's own beside it lights.
                    tick_redstone(&mut s);
                    tick_redstone(&mut s);
                    assert_eq!(s.blocks[&own], s.state(CREATE_RX_ON));
                    assert_eq!(received_signal(level, rx), None);
                    assert!(!is_link_at(0, rx));
                    // Asked its signal, the transmitter panics: Create's receiver goes out.
                    place_block_with_hooks(&mut s, tx, TX_HIGH);
                    tick_redstone(&mut s);
                    tick_redstone(&mut s);
                    assert_eq!(transmitted_signal(level, tx), None);
                    assert_eq!(s.blocks[&own], s.state(CREATE_RX_OFF));
                    // Both keep the frequency they were tuned to in their saved data.
                    let key = crate::glue::redstone::frequency_key(&s, Some(&coal));
                    for pos in [tx, rx] {
                        let saved = save_addon_nbt(&s, pos);
                        let first = saved.get(&FREQUENCY_FIRST.into());
                        assert_eq!(key_from_nbt(None, first), key, "{pos:?}");
                    }
                    assert!(!refresh(&mut s, level, tx));
                });
            },
        );
    }
}
