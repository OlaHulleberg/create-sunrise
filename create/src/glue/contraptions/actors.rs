//! What moving contraptions carry besides their blocks, and Create's glue and stickers: super
//! glue areas the structure search reads (set by the glue item, `superglue`, or
//! `/create_debug glue`), the sticker's redstone, actors (drills, saws, harvesters, ploughs,
//! rollers, deployers, redstone contacts, interfaces, lit campfires; dispensers in `dispensing`,
//! funnels, basins, burners and doors in `working`) ticked only while their contraption moves, mounted storage (chests,
//! barrels, item vaults and toolboxes) that keeps its items and takes what the actors collect
//! (a toolbox takes nothing), and contraption controls
//! (`/create_debug controls`). Create's rules are in `create_engine::glue` and
//! `create_engine::actors`. Saved under `create_glue`.
//! Track observers' filters (the trains' slot, read as the items port reads filters) are kept
//! there too (`observers`).

use super::super::items::filters;
use super::super::persist::{mark_pos_unsaved, mark_unsaved};
use super::super::processing::{saw, stacks::write_slot};
use super::super::server::{ServerLevel, UPDATE_CLIENTS, update_all};
use super::super::states;
use super::super::world::with_world;
use super::draw::Anchor;
use super::{add, center, create_info, dir_of, flag, found, prop};
use crate::glue::config;
use crate::glue::logistics::items::slot_limit;
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::glue::schematics::saved_data;
use crate::glue::subsystem::CommandCall;
use crate::glue::trains::trades;
use crate::platform::{
    BlockHit, BlockPart, BlockShapeKind, ClientHost, Command, CommandArgumentValue, CommandSource,
    Compound, Flow, FluidStack, Hand, Host, HostBlockStates, HostTransaction, Identifier,
    InteractionResult, ItemKey, ItemStack, PlayerAction, PlayerActionSetup, Registrar, ServerHost,
    SetPlacedByEvent, SoundSource, Tag, UseItemOnEvent,
};
use create_engine::Block;
use create_engine::actors::{self, Actor, Bell, Carried, Effect, Kind};
use create_engine::block_use;
use create_engine::deployer::Carrier;
use create_engine::filter::Filter;
use create_engine::glue::{self, Glue};
use create_engine::kinetics::Dir;
use create_engine::mounted::StorageSync;
use create_engine::pos::{checked_add, saturating_sub};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

/// A storage block's slots.
pub(crate) type Slots = Vec<Option<ItemStack>>;

/// A storage block's items while its contraption moves (`MountedItemStorage`): its slots, and
/// whether its type is `AllMountedItemStorageTypeTags.INTERNAL` (a dispenser's or dropper's),
/// which keeps it out of the contraption's shared inventory (`MountedStorageManager.isExposed`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Stored {
    pub(crate) slots: Slots,
    pub(crate) internal: bool,
    pub(crate) source: RidesAs,
}

/// Which mounted storage of Create's a block rides as, for one whose items are saved with its
/// block entity's data and not as a storage block's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RidesAs {
    /// A storage block, saved with its slots.
    #[default]
    Block,
    /// `DepotMountedStorage`: the depot's one stack.
    Depot,
    /// `CreativeCrateMountedStorage`: what it supplies, without end, and an empty slot; it takes
    /// anything and keeps nothing.
    Crate,
}

impl Stored {
    /// Whether the contraption's shared inventory reaches these slots (`isExposed`).
    pub(crate) fn exposed(&self) -> bool {
        !self.internal
    }

    /// Whether it is saved with the block data and not with the storage blocks.
    pub(crate) fn shares_held(&self) -> bool {
        self.source != RidesAs::Block
    }

    /// Whether it gives without end and keeps nothing it is given.
    pub(crate) fn endless(&self) -> bool {
        self.source == RidesAs::Crate
    }
}

impl From<Slots> for Stored {
    fn from(slots: Slots) -> Stored {
        Stored {
            slots,
            ..Stored::default()
        }
    }
}

impl std::ops::Deref for Stored {
    type Target = Slots;
    fn deref(&self) -> &Self::Target {
        &self.slots
    }
}

impl std::ops::DerefMut for Stored {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.slots
    }
}

/// A moving contraption's storage blocks: each one's offset and what it holds.
pub(crate) type Mounted = Vec<([i32; 3], Stored)>;

/// A structure's blocks: each one's offset and numbered state.
type Blocks = Vec<([i32; 3], u32)>;

/// A roller's settings: its pave material and its mode.
type RollerSettings = actors::RollerSettings;

/// A moving contraption's other block entities: each block's offset and what it held.
type Carrying = Vec<([i32; 3], BlockData)>;

/// A chest's or barrel's slots: what a carried container holds at least (a shorter one is padded
/// to it) and the size a save without a `size` is read as.
pub(super) const STORAGE_SLOTS: u32 = 27;

/// The most slots a saved container is read with (`storage_from_nbt` clamps a saved `size` to
/// it): a bound on untrusted save data only, never on what a live container carries.
pub(super) const STORAGE_SLOTS_MAX: usize = 256;

/// Whose a mounted-storage key is: the level of a contraption in the world, none for a train's
/// carriage (`trains::cargo::key`'s x of `i32::MIN`), which a train across a portal ticks in two
/// levels and which keeps one storage.
type Home = (Option<usize>, [i32; 3]);

fn home(dim: usize, key: [i32; 3]) -> Home {
    ((key[0] != i32::MIN).then_some(dim), key)
}

thread_local! {
    /// Storage blocks' items while their contraption moves, by level (none for a train's
    /// carriage) and contraption (a piston's position, a gantry's start): each block's offset and
    /// what it holds.
    static STORAGE: RefCell<HashMap<Home, Mounted>> = RefCell::new(HashMap::new());
    /// `BlockBreakingKineticBlockEntity.NEXT_BREAKER_ID`.
    static NEXT_BREAKER: Cell<i32> = const { Cell::new(0) };
    /// Rollers placed this tick (`setPlacedBy` → `searchForSharedValues`).
    pub(super) static ROLLERS_PLACED: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
    /// What the other block entities of moving contraptions held, by dimension and
    /// contraption, as `STORAGE`: each block's offset and its data.
    static HELD: RefCell<HashMap<Home, Carrying>> = RefCell::new(HashMap::new());
    /// When each contraption's carried tanks last changed (`SyncedMountedStorage.isDirty`), as a
    /// number from [`DIRTY_SERIAL`]. Each entity that shows the contraption keeps the number it
    /// last sent, so a train's stand-ins in two levels each send a change once.
    static DIRTY: RefCell<HashMap<Home, u64>> = RefCell::new(HashMap::new());
    static DIRTY_SERIAL: Cell<u64> = const { Cell::new(0) };
    /// Which of [`DIRTY`] the clients of each anchored contraption have been told
    /// ([`show_changed`]).
    static SHOWN: RefCell<HashMap<Home, StorageSync>> = RefCell::new(HashMap::new());
    /// The blocks of a gantry's or cart's structure while its actors tick
    /// ([`with_blocks_lent`]): it is out of the world's tables then.
    static LENT_BLOCKS: RefCell<HashMap<Home, Blocks>> = RefCell::new(HashMap::new());
}

/// What a carried block's block entity held besides mounted storage
/// (`StructureBlockInfo.nbt`: `Contraption.addBlock` keeps every block entity's data, and
/// `addBlocksToWorld` loads it into the block entity placed back): a Create block entity's item
/// slots (a depot's stack), its own data and what the engine keeps for it (`Subsystem::carry_out`:
/// a motor's speed, a burner's fuel, a link's frequency...), a deployer's hand and mode, a tank
/// controller's fluid, or another block entity's saved data (a furnace's items, a sign's text).
#[derive(Clone, Debug, PartialEq)]
struct BlockData<T = ItemStack> {
    slots: Vec<Option<T>>,
    data: Option<Compound>,
    /// The kind of the non-Create block entity `data` came from (`minecraft:chest`), so it only
    /// loads back into a block entity of that kind. None for data saved before the kind was
    /// kept, which loads into any non-Create block entity as it did.
    entity_kind: Option<String>,
    deployer: Option<create_engine::deployer::Deployer>,
    tank: Option<create_engine::tank::Multi>,
    /// A registered addon block's snapshotted `FLUIDS` tanks (with its block id).
    mounted: Option<MountedFluid>,
    /// The addon block it is, when its items stay the addon's own ([`super::mounted_items`]).
    items_of: Option<String>,
    /// The Create block it was, its block entity's data (but what the kinetics and the
    /// structure's drawing write again), and what the subsystems keep for it (for another mod's
    /// edge point, whose data is `data`, which way its pick pointed).
    block: Option<Block>,
    own: Option<Compound>,
    engine: Option<Compound>,
    /// Where the controller of the item vault or creative tank it is of was: only its clients are
    /// told, to join its blocks. It forms anew as it lands.
    vault: Option<[i32; 3]>,
    /// In-memory drop geometry for staged belt items returned to their original controller.
    staged_belt_length: Option<i32>,
    /// Set by [`stage_held`] when its cell was free: what waited for it is still staged.
    staged: bool,
    /// What another mod's actor there keeps (`MovementContext.data`); gone as the contraption
    /// lands. Its stall is the [`Actor`]'s own, saved with the rest of it.
    kept: Compound,
}

impl<T> Default for BlockData<T> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            data: None,
            entity_kind: None,
            deployer: None,
            tank: None,
            mounted: None,
            items_of: None,
            block: None,
            own: None,
            engine: None,
            vault: None,
            staged_belt_length: None,
            staged: false,
            kept: Compound::new(),
        }
    }
}

impl<T> BlockData<T> {
    fn is_empty(&self) -> bool {
        self.slots.iter().all(Option::is_none)
            && self.data.is_none()
            && self.deployer.is_none()
            && self.tank.is_none()
            && self.mounted.is_none()
            && self.items_of.is_none()
            && self.own.is_none()
            && self.engine.is_none()
            && self.vault.is_none()
    }
}

/// One registered mounted fluid block's live tanks while it rides a moving structure: the
/// block id it came from, its kind name (None for Create's scope) and its `FLUIDS` tanks.
/// Its saved `fluids` list is kept and updated in the block entity data it came with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MountedFluid {
    pub block: String,
    pub kind: Option<String>,
    pub tanks: Vec<create_engine::mounted_fluids::MountedTank>,
}

/// A fluid tank a moving structure carries (`MountedStorageManager.getFluids`): Create's
/// multiblock tank, or one tank of registered addon mounted fluid storage.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CarriedTank {
    Create(create_engine::tank::Multi),
    Addon {
        block: String,
        tank: create_engine::mounted_fluids::MountedTank,
    },
    /// `CreativeFluidTankMountedStorage`: one block of a creative tank.
    Creative(create_engine::mounted_fluids::MountedTank),
}

impl CarriedTank {
    /// The engine view: its contents, capacity, storage kind and whether its contents are
    /// readable.
    pub(crate) fn mounted(&self) -> create_engine::mounted_fluids::MountedTank {
        match self {
            CarriedTank::Create(m) => create_engine::mounted_fluids::MountedTank {
                tank: m.tank,
                capacity: m.capacity(create_engine::tank::block_capacity(&config::rules())),
                kind: create_engine::mounted_fluids::DEFAULT_KIND,
                opaque: false,
                endless: false,
            },
            CarriedTank::Addon { tank, .. } | CarriedTank::Creative(tank) => *tank,
        }
    }

    /// Whether a portable fluid interface of storage kind `kind` reaches it.
    pub(crate) fn reached(&self, kind: u32) -> bool {
        self.mounted().reached(kind)
    }

    /// The addon block it came from; None for Create's own fluid tank.
    #[cfg(test)]
    pub(crate) fn block(&self) -> Option<&str> {
        match self {
            CarriedTank::Create(_) | CarriedTank::Creative(_) => None,
            CarriedTank::Addon { block, .. } => Some(block),
        }
    }

    /// `FluidTank.fill`: as much of `amount` of `fluid` as fits, if `accepts` passes; what went
    /// in. Create's tank takes every fluid; registered storage's filter is asked by the caller.
    pub(crate) fn fill(
        &mut self,
        fluid: create_engine::tank::Fluid,
        amount: u32,
        accepts: bool,
    ) -> u32 {
        match self {
            CarriedTank::Create(m) => {
                if !accepts {
                    return 0;
                }
                let cap = m.capacity(create_engine::tank::block_capacity(&config::rules()));
                m.tank.fill_amount(fluid, amount, cap)
            }
            CarriedTank::Addon { tank, .. } | CarriedTank::Creative(tank) => {
                tank.fill(fluid, amount, accepts)
            }
        }
    }

    /// Its contents, written.
    fn set_contents(&mut self, to: create_engine::tank::Tank) {
        match self {
            CarriedTank::Create(m) => m.tank = to,
            CarriedTank::Addon { tank, .. } => tank.tank = to,
            CarriedTank::Creative(_) => {}
        }
    }

    /// Drains up to `amount` of `fluid`; what came out.
    pub(crate) fn drain(&mut self, fluid: create_engine::tank::Fluid, amount: u32) -> u32 {
        match self {
            CarriedTank::Create(m) => {
                if m.tank.fluid != Some(fluid) {
                    return 0;
                }
                m.tank.drain_amount(amount).map_or(0, |d| d.1)
            }
            CarriedTank::Addon { tank, .. } | CarriedTank::Creative(tank) => {
                tank.drain(fluid, amount)
            }
        }
    }
}

/// Whether the deployer at block `local` of contraption `key` punches (`Mode.PUNCH`).
pub(super) fn deployer_punches(dim: usize, key: [i32; 3], local: [i32; 3]) -> bool {
    HELD.with_borrow(|m| {
        m.get(&home(dim, key)).is_some_and(|held| {
            held.iter().any(|(o, d)| {
                *o == local
                    && d.deployer
                        .as_ref()
                        .is_some_and(|d| d.mode == create_engine::deployer::Mode::Punch)
            })
        })
    })
}

/// Keys of a Create block entity's data that are not carried: its speeds and stress as the
/// network gives them, its source and network (a moved `KineticBlockEntity` reads no kinetic
/// information, `wasMoved`), what it generates, its bracket's look, a structure it draws and its
/// value box's looks, all written again where it goes back; the last flap of a funnel or tunnel,
/// which Create sends and never saves (`FunnelFlapPacket`); a powered shaft's engine, which
/// `PoweredShaftBlockEntity.read` keeps and the port leaves out on purpose (the engine in front
/// drives the shaft again) and what an engine was told of its shaft; a belt segment's chain, which a moved
/// segment does not read (`BeltBlockEntity.read` skips `Controller`, `Index` and `Length` when
/// `wasMoved`) and `initBelt` writes again; and its item slots, carried as slots (`items_as_slots`:
/// not for a block of another mod acting as one of Create's whose block entity has no slots,
/// whose own data may keep something under `Items`).
fn derived_key(block: Option<Block>, k: &str, items_as_slots: bool) -> bool {
    use super::super::kinetics;
    (items_as_slots && k == "Items")
        || kinetics::network_key(k)
        || (block == Some(Block::PoweredShaft)
            && [kinetics::ENGINE, crate::glue::fluids::engine::STEAM].contains(&k))
        || (block == Some(Block::SteamEngine) && k == crate::glue::fluids::engine::SHAFT_STANDS)
        || [
            kinetics::BRACKET,
            super::draw::KEY,
            super::draw::GANTRIES,
            super::super::interaction::values::LOOKS,
            crate::glue::kinetics::BELT_STATE,
            crate::glue::logistics::flaps::KEY,
        ]
        .contains(&k)
}

/// The world closed: what moving contraptions carried goes with it.
pub(super) fn forget() {
    STORAGE.with_borrow_mut(HashMap::clear);
    NEXT_BREAKER.set(0);
    ROLLERS_PLACED.with_borrow_mut(Vec::clear);
    HELD.with_borrow_mut(HashMap::clear);
    DIRTY.with_borrow_mut(HashMap::clear);
    SHOWN.with_borrow_mut(HashMap::clear);
    LENT_BLOCKS.with_borrow_mut(HashMap::clear);
}

pub(super) fn register(r: &mut dyn Registrar) {
    let _ = COSY_SMOKE.set(r.particle_key("minecraft:campfire_cosy_smoke"));
    super::working::register(r);
    let _ = SIGNAL_SMOKE.set(r.particle_key("minecraft:campfire_signal_smoke"));
    super::super::states::block_part(r, Block::ContraptionControls, MountedPart);
    super::super::states::block_part(r, Block::MechanicalRoller, MountedPart);
    super::super::states::block_part(r, Block::MechanicalRoller, RollerPlacement);
}

/// `-NEXT_BREAKER_ID.incrementAndGet()`, wrapping as Java's int does.
fn next_breaker() -> i32 {
    let id = NEXT_BREAKER.get().wrapping_add(1);
    NEXT_BREAKER.set(id);
    id.wrapping_neg()
}

/// The faces of `p` glue holds, for the structure search.
pub(super) fn glued_at(dim: usize, p: [i32; 3]) -> u8 {
    with_world(|w| glue::glued_faces(&w.dims[dim].glue, p)).unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// Mounted storage (`MountedStorageManager` for Create's simple item storages)

/// The item storage type the vanilla block `state` rides as (`AllMountedStorageTypes`: a chest,
/// barrel, shulker box, dispenser or dropper, by Create's block tags).
pub(crate) fn vanilla_storage(
    host: &dyn crate::platform::Host,
    state: crate::platform::BlockState,
) -> Option<create_engine::mounted_menu::Storage> {
    let text = host.block_state_string(state)?;
    let name = states::split(&text).0;
    if let Some(storage) = super::addon::entry(name).storage {
        return Some(storage);
    }
    create_engine::mounted_menu::storage(name, |tag| {
        crate::glue::block_in_tag(host.tags(), state.block(), tag) == Some(true)
    })
}

/// `AllBlockTags.FALLBACK_MOUNTED_STORAGE_BLACKLIST`.
const NO_FALLBACK: &str = "create:fallback_mounted_storage_blacklist";

/// Whether another mod's block of state `state`, of no item storage of its own, may ride as storage all the
/// same (`MountedItemStorageFallbackProvider`), if it has a [`plain_store`].
fn may_fall_back(host: &dyn Host, state: crate::platform::BlockState) -> bool {
    let name = state.block().name(host).to_string();
    !name.starts_with("create:")
        && !name.starts_with("minecraft:")
        && states::aliased(state).is_none()
        && !super::addon::entry(&name).no_fallback
        && crate::glue::block_in_tag(host.tags(), state.block(), NO_FALLBACK) != Some(true)
}

/// The item storage type a click finds block `state` riding as: [`vanilla_storage`], or
/// `FallbackMountedStorage`, a `SimpleMountedStorage`, which only what rides tells for sure.
pub(crate) fn clicked_storage(
    host: &dyn Host,
    state: crate::platform::BlockState,
) -> Option<create_engine::mounted_menu::Storage> {
    vanilla_storage(host, state).or_else(|| {
        let may = crate::glue::decor::has_block_entity(host, state) && may_fall_back(host, state);
        may.then_some(create_engine::mounted_menu::Storage::Simple)
    })
}

/// Whether the block at `pos` is a plain store of items: slots the game keeps for its block
/// entity, all of them for any item, and nothing else behind its item handler. Create asks for a
/// handler that is an `ItemStackHandler` and no class made from it
/// (`FallbackMountedStorage.isValid`); which items a slot takes shows only by asking for one.
fn plain_store(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    entity: crate::platform::BlockEntityRef,
) -> bool {
    let slots = (0..STORAGE_SLOTS_MAX as u32)
        .take_while(|&i| entity.item_slot(&*lv.host, i).is_ok())
        .count();
    let Some(items) = items_at(lv, pos).filter(|_| slots > 0) else {
        return false;
    };
    let own = own_slots(&mut *lv.host, &*items, pos);
    let Some(any) = crate::glue::processing::stacks::stack(&*lv.host, "minecraft:stone", 1) else {
        return false;
    };
    let any = crate::platform::ItemResource::of(&any);
    own.len() == slots
        && items.size(&mut *lv.host) == slots
        && own_container(&mut *lv.host, &*items, &own, pos)
        && takes_in_each(&mut *lv.host, &*items, &own, &any)
}

/// Whether each of `slots`, emptied, takes one of `any`: put in for real, which alone asks the
/// block's own rule (`BlockEntityPart::can_place_item`), and all of it taken back.
fn takes_in_each(
    host: &mut dyn ServerHost,
    items: &dyn crate::platform::ResourceHandler<crate::platform::ItemResource>,
    slots: &[usize],
    any: &crate::platform::ItemResource,
) -> bool {
    let tried = host.transaction(|host, tx| {
        let takes = slots.iter().all(|&i| {
            if let Some(held) = items.resource(host, i) {
                let count = items.amount(host, i);
                if !matches!(items.extract_at(host, tx, i, &held, count), Ok(n) if n == count) {
                    return false;
                }
            }
            matches!(items.insert_at(host, tx, i, any, 1), Ok(1))
        });
        Err::<(), bool>(takes)
    });
    matches!(tried, Err(crate::platform::TransactionError::Aborted(true)))
}

/// The block entity slots of Create's storage blocks that ride as mounted storage
/// (`ItemVaultMountedStorage`: each vault block's 20 stacks; `ToolboxMountedStorage`: a
/// toolbox's compartments and filters), read and written straight in their block entity.
fn slot_storage(name: &str, state: crate::platform::BlockState) -> Option<usize> {
    if name == "create:item_vault"
        || states::aliased(state) == Some(create_engine::Block::ItemVault)
    {
        return Some(create_engine::vault::SLOTS);
    }
    let block = create_engine::Block::from_name(name.strip_prefix("create:")?)?;
    create_engine::dye::is_toolbox(block).then_some(create_engine::toolbox::SLOTS)
}

/// Whether a carried storage block's slots take what actors collect and interfaces bring: a
/// toolbox's don't (its compartments hold one kind each, `ToolboxInventory.isItemValid`).
pub(crate) fn takes_any(stored: &Stored) -> bool {
    stored.exposed() && stored.len() != create_engine::toolbox::SLOTS
}

/// Lends a contraption's storage (each block's offset and slots) to its actors under `key`
/// while they tick (a cart keeps its own: `lent_back` gives it back).
pub(crate) fn lend_storage(dim: usize, key: [i32; 3], mut storage: Mounted) {
    STORAGE.with_borrow_mut(|m| {
        let lent = m.entry(home(dim, key)).or_default();
        lent.retain(|(_, s)| s.source != RidesAs::Block);
        storage.append(lent);
        *lent = storage;
    });
}

/// A carried depot holding what `held` gives, or a creative crate, as storage.
fn shared_store(
    host: &dyn Host,
    block: Block,
    engine: Option<&Compound>,
    held: impl FnOnce() -> Option<ItemStack>,
) -> Option<Stored> {
    let (slots, source) = match block {
        Block::Depot => (vec![held()], RidesAs::Depot),
        Block::CreativeCrate => {
            let supply = engine.and_then(|e| crate::glue::decor::carried_supply(host, e));
            (vec![supply, None], RidesAs::Crate)
        }
        _ => return None,
    };
    Some(Stored {
        slots,
        source,
        ..Stored::default()
    })
}

/// The depots and creative crates among what [`storage_to_nbt`] saved, as [`share_held`] shares
/// them.
pub(crate) fn saved_shared(host: &dyn Host, tag: Option<&Tag>) -> Mounted {
    let Some(Tag::List(list)) = tag else {
        return Vec::new();
    };
    let shared = list.iter().filter_map(|b| {
        let Tag::Compound(b) = b else { return None };
        let (Some(Tag::Compound(h)), Some(Tag::IntArray(p))) =
            (b.get(&"held".into()), b.get(&"pos".into()))
        else {
            return None;
        };
        let Some(Tag::String(block)) = h.get(&"block".into()) else {
            return None;
        };
        if h.contains_key(&ITEMS_OF.into()) {
            return None;
        }
        let engine = match h.get(&"engine".into()) {
            Some(Tag::Compound(engine)) => Some(engine),
            _ => None,
        };
        let held = || match b.get(&"items".into()) {
            Some(Tag::List(items)) => items.iter().find_map(|item| match item {
                Tag::Compound(c) if c.get(&"Slot".into()) == Some(&Tag::Int(0)) => {
                    ItemStack::from_nbt(host, c)
                }
                _ => None,
            }),
            _ => None,
        };
        let block = Block::from_name(&block.to_string_lossy())?;
        let at = <[i32; 3]>::try_from(&p[..]).ok()?;
        Some((at, shared_store(host, block, engine, held)?))
    });
    shared.collect()
}

/// The depots and creative crates among what [`HELD`] keeps of contraption `key` join its
/// storage, a depot's stack out of its held slots, until [`settle`]. Called once their data is
/// all in [`HELD`]: as it is taken, read or given back.
fn share_held(host: &dyn Host, dim: usize, key: [i32; 3]) {
    let shared: Mounted = HELD.with_borrow_mut(|m| {
        let list = m.get_mut(&home(dim, key)).into_iter().flatten();
        list.filter(|(_, d)| d.items_of.is_none())
            .filter_map(|(o, d)| {
                let engine = d.engine.as_ref();
                let held = || d.slots.first_mut().and_then(Option::take);
                Some((*o, shared_store(host, d.block?, engine, held)?))
            })
            .collect()
    });
    STORAGE.with_borrow_mut(|m| {
        if let Some(list) = m.get_mut(&home(dim, key)) {
            list.retain(|(_, s)| s.source == RidesAs::Block);
        }
        if !shared.is_empty() {
            m.entry(home(dim, key)).or_default().extend(shared);
        }
    });
}

/// What [`share_held`] put into contraption `key`'s storage goes back to where it is saved and
/// lands from: a depot's stack as it is now into its held slots, a creative crate's nowhere.
fn settle(dim: usize, key: [i32; 3]) {
    let home = home(dim, key);
    let shared = STORAGE.with_borrow_mut(|m| {
        let list = m.get_mut(&home)?;
        let shared: Mounted = list
            .extract_if(.., |(_, s)| s.source != RidesAs::Block)
            .collect();
        if list.is_empty() && !shared.is_empty() {
            m.remove(&home);
        }
        Some(shared)
    });
    HELD.with_borrow_mut(|m| {
        for (o, s) in shared.into_iter().flatten() {
            if s.source != RidesAs::Depot {
                continue;
            }
            let Some(stack) = s.slots.into_iter().next().flatten() else {
                continue;
            };
            let list = m.entry(home).or_default();
            let i = list.iter().position(|(at, _)| *at == o).unwrap_or_else(|| {
                let block = Some(Block::Depot);
                let depot = BlockData {
                    block,
                    ..BlockData::default()
                };
                list.push((o, depot));
                list.len() - 1
            });
            let slots = &mut list[i].1.slots;
            if slots.is_empty() {
                slots.push(None);
            }
            slots[0] = Some(stack);
        }
    });
}

/// The held slots of `d` at offset `o` of a contraption with storage `stored`, a depot's stack
/// among them.
fn held_slots(stored: Option<&Mounted>, o: [i32; 3], d: &BlockData) -> Slots {
    let mut slots = d.slots.clone();
    let depot = stored
        .into_iter()
        .flatten()
        .find(|(at, s)| *at == o && s.source == RidesAs::Depot);
    if let Some(stack) = depot.and_then(|(_, s)| s.slots[0].clone()) {
        if slots.is_empty() {
            slots.push(None);
        }
        slots[0] = Some(stack);
    }
    slots
}

/// The storage lent under `key`, as the actors left it.
pub(crate) fn lent_back(dim: usize, key: [i32; 3]) -> Mounted {
    settle(dim, key);
    STORAGE
        .with_borrow_mut(|m| m.remove(&home(dim, key)))
        .unwrap_or_default()
}

/// The storage blocks' items contraption `key` carries in level `dim`.
pub(crate) fn carried_storage(dim: usize, key: [i32; 3]) -> Option<Mounted> {
    STORAGE.with_borrow(|m| m.get(&home(dim, key)).cloned())
}

/// `f` changes the items contraption `key` carries as its actors work, and returns whether it
/// did: the structure is saved with them then. None when it carries none.
fn change_storage<R>(
    dim: usize,
    key: [i32; 3],
    f: impl FnOnce(&mut Mounted) -> (R, bool),
) -> Option<R> {
    let (was, (r, changed)) = with_carried_storage(dim, key, |list| (depots(list), f(list)))?;
    if changed {
        contents_changed(dim, key);
        depots_changed(dim, key, &was);
    }
    Some(r)
}

fn depots(storage: &Mounted) -> Mounted {
    let depot = |s: &&([i32; 3], Stored)| s.1.source == RidesAs::Depot;
    storage.iter().filter(depot).cloned().collect()
}

/// What contraption `key` shares changed from `was`: its clients see its depots' stacks
/// (`DepotMountedStorage.isDirty`).
pub(crate) fn depots_changed(dim: usize, key: [i32; 3], was: &Mounted) {
    if with_carried_storage(dim, key, |list| depots(list) != depots(was)) == Some(true) {
        mark_dirty(dim, key);
    }
}

/// `f` on the storage blocks' items contraption `key` carries, if it carries any.
pub(crate) fn with_carried_storage<R>(
    dim: usize,
    key: [i32; 3],
    f: impl FnOnce(&mut Mounted) -> R,
) -> Option<R> {
    STORAGE.with_borrow_mut(|m| m.get_mut(&home(dim, key)).map(f))
}

/// [`with_carried_storage`], of one that carries none so far too.
fn with_carried_storage_or_new(dim: usize, key: [i32; 3], f: impl FnOnce(&mut Mounted)) {
    STORAGE.with_borrow_mut(|m| f(m.entry(home(dim, key)).or_default()));
}

/// Contraption `key`'s storage blocks' items, written.
pub(crate) fn set_carried_storage(dim: usize, key: [i32; 3], storage: Mounted) {
    STORAGE.with_borrow_mut(|m| m.insert(home(dim, key), storage));
}

/// The blocks (offsets and states) of the moving structure keyed at `key` (both of a clock's
/// hands).
pub(crate) fn structure_blocks(dim: usize, key: [i32; 3]) -> Option<Vec<([i32; 3], u32)>> {
    with_structure_blocks(dim, key, |lists| {
        lists.iter().flat_map(|l| l.iter().copied()).collect()
    })
}

/// Whether a stationary interface is connected to contraption `key` (`canTransfer`): what
/// reaches it reaches the storage lent under `key`.
pub(crate) fn interface_holds(dim: usize, key: [i32; 3]) -> bool {
    with_world(|w| {
        w.dims[dim]
            .psis
            .values()
            .any(|s| s.can_transfer() == Some(key))
    })
    .unwrap_or(false)
}

/// The structure keyed at `key` no longer carries what its blocks at the offsets `gone` held, but
/// for the fluid of a tank with blocks that aren't.
pub(crate) fn forget_carried(dim: usize, key: [i32; 3], gone: impl Fn([i32; 3]) -> bool) {
    let home = home(dim, key);
    STORAGE.with_borrow_mut(|m| {
        if let Some(list) = m.get_mut(&home) {
            list.retain(|(o, _)| !gone(*o));
        }
    });
    HELD.with_borrow_mut(|m| {
        if let Some(list) = m.get_mut(&home) {
            list.retain_mut(|(o, data)| {
                if !gone(*o) {
                    return true;
                }
                let tank = data.tank.filter(|m| {
                    create_engine::tank::blocks(*o, m.width, m.height).any(|o| !gone(o))
                });
                *data = BlockData {
                    tank,
                    ..BlockData::default()
                };
                tank.is_some()
            });
        }
    });
}

/// Everything still lent under `key` (its storage and its block data as a save keeps it), taken
/// back; None when nothing was lent.
pub(crate) fn take_lent(lv: &ServerLevel<'_>, key: [i32; 3]) -> Option<(Mounted, Option<Tag>)> {
    settle(lv.dim, key);
    let storage = STORAGE.with_borrow_mut(|m| m.remove(&home(lv.dim, key)));
    if storage.is_none() && !HELD.with_borrow(|m| m.contains_key(&home(lv.dim, key))) {
        return None;
    }
    Some((storage.unwrap_or_default(), held_to_nbt(lv, key)))
}

/// A resolved mounted-storage block at a position: either Create slot storage (vault or
/// toolbox, with its entity and slot count) or a vanilla container at pos, with its type.
enum StorageTarget {
    Slots(crate::platform::BlockEntityRef, usize),
    Container([i32; 3], create_engine::mounted_menu::Storage, bool),
}

/// The storage block at `pos`, resolved once: one block name lookup, and one block entity lookup
/// for a storage block only.
fn storage_at(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> Option<StorageTarget> {
    let name = lv.block_name(pos)?;
    let state = lv.block_state(pos)?;
    if let Some(size) = slot_storage(&name, state) {
        let entity = lv.host.block_entity(lv.level, pos)?;
        if let Some(kind) = states::alias_kind(state)
            && entity.kind(&*lv.host) != Some(kind)
        {
            return None;
        }
        return Some(StorageTarget::Slots(entity, size));
    }
    let entry = super::addon::of(&*lv.host, state);
    if entry.items.is_some() {
        return None;
    }
    let Some(kind) = vanilla_storage(&*lv.host, state) else {
        if !may_fall_back(&*lv.host, state) {
            return None;
        }
        let entity = lv.host.block_entity(lv.level, pos)?;
        let kind = create_engine::mounted_menu::Storage::Simple;
        return plain_store(lv, pos, entity).then_some(StorageTarget::Container(pos, kind, true));
    };
    let addon = entry.storage.is_some();
    if lv.host.block_entity(lv.level, pos).is_some() {
        return Some(StorageTarget::Container(pos, kind, addon));
    }
    None
}

/// Whether `pos` holds a storage block a contraption carries.
pub(crate) fn is_storage(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> bool {
    storage_at(lv, pos).is_some()
}

/// The slots of the vault or toolbox block entity `e`, taken out of it (left empty, so it
/// spills nothing when its block goes). A slot that cannot be read or emptied fails the whole
/// take, which leaves every slot as it was.
pub(super) fn take_slots(
    lv: &mut ServerLevel<'_>,
    e: crate::platform::BlockEntityRef,
    size: usize,
) -> Result<Slots, ()> {
    let slots = u32::try_from(size).map_err(|_| ())?;
    let stored: Slots = (0..slots)
        .map(|i| e.item_slot(&*lv.host, i).map_err(|_| ()))
        .collect::<Result<_, _>>()?;
    empty_slots(lv, e, &stored)?;
    Ok(stored)
}

/// Empties the slots of block entity `e` that `stored` has a stack of: all of them or none.
pub(super) fn empty_slots(
    lv: &mut ServerLevel<'_>,
    e: crate::platform::BlockEntityRef,
    stored: &[Option<ItemStack>],
) -> Result<(), ()> {
    lv.host
        .transaction(|host, tx| {
            for (i, _) in (0..).zip(stored).filter(|(_, s)| s.is_some()) {
                write_slot(host, tx, e, i, None)?;
            }
            Ok::<(), ()>(())
        })
        .map_err(|_| ())
}

/// Writes `stored` into up to `size` slots of block entity `e`, each stack to its own slot;
/// the stacks it refused (and any past `size`).
pub(super) fn put_slots(
    lv: &mut ServerLevel<'_>,
    e: crate::platform::BlockEntityRef,
    size: usize,
    stored: Slots,
) -> Vec<ItemStack> {
    lv.host
        .transaction(|host, tx| {
            Ok::<_, ()>(rejected_slots(&stored, size, |i, stack| {
                write_slot(host, tx, e, i as u32, Some(stack.clone())).map(|()| true)
            }))
        })
        .unwrap_or_else(|_| stored.into_iter().flatten().collect())
}

/// Transfer stacks back to their exact slot; preserve those the destination refused. `put` is
/// the slot write's own result: `Ok(false)` is a valid write of a stack the slot already held,
/// so only `Err` is a refusal.
fn rejected_slots<T: Clone, E>(
    stored: &[Option<T>],
    size: usize,
    mut put: impl FnMut(usize, &T) -> Result<bool, E>,
) -> Vec<T> {
    stored
        .iter()
        .enumerate()
        .filter_map(|(i, stack)| {
            let stack = stack.as_ref()?;
            (i >= size || put(i, stack).is_err()).then(|| stack.clone())
        })
        .collect()
}

/// The `ITEMS` handler of the block at `pos`.
fn items_at(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<
    crate::platform::Capability<
        dyn crate::platform::ResourceHandler<crate::platform::ItemResource>,
    >,
> {
    lv.level
        .capability(&mut *lv.host, &crate::platform::ITEMS, pos, None)
}

/// Takes `n` of each `view` slot's resource out of the container through `extract`
/// (slot, resource, amount: what it took). A slot that gives less than was read from it fails
/// the take, so the transaction around it rolls back rather than commit part of the contents.
fn extract_exactly<R>(
    view: &[Option<(R, u32)>],
    mut extract: impl FnMut(usize, &R, u32) -> Result<u32, ()>,
) -> Result<(), ()> {
    for (i, slot) in view.iter().enumerate() {
        if let Some((r, n)) = slot
            && extract(i, r, *n)? != *n
        {
            return Err(());
        }
    }
    Ok(())
}

/// The items of the storage block at `pos` (a vault's or toolbox's slots, or a vanilla
/// container's: a chest, barrel, shulker box, dispenser or dropper), taken out of it through its
/// `ITEMS` handler (it is left empty, so it spills nothing when its block goes). None for any
/// other block; `Some(Err)` for a storage block whose items could not all be taken, which is
/// then untouched and must not be handled as any other block. (A vanilla container's slots are
/// not a mod block entity's own item slots.)
fn take_storage(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> Option<Result<Stored, ()>> {
    let (pos, kind, addon) = match storage_at(lv, pos)? {
        StorageTarget::Slots(e, size) => return Some(take_slots(lv, e, size).map(Stored::from)),
        StorageTarget::Container(pos, kind, addon) => (pos, kind, addon),
    };
    Some(take_container(lv, pos, kind, addon))
}

/// [`take_storage`] of the container at `pos`, of type `kind`: its slots as its handler has them
/// (`copyToItemStackHandler`), a vanilla chest's or barrel's at least [`STORAGE_SLOTS`].
fn take_container(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    kind: create_engine::mounted_menu::Storage,
    addon: bool,
) -> Result<Stored, ()> {
    let items = items_at(lv, pos).ok_or(())?;
    let host = &mut *lv.host;
    let own = own_slots(host, &*items, pos);
    let view: Vec<Option<(crate::platform::ItemResource, u32)>> = own
        .iter()
        .map(|&i| {
            items
                .resource(host, i)
                .map(|r| (r, items.amount(host, i)))
                .filter(|(_, n)| *n > 0)
        })
        .collect();
    let taken = host.transaction(|host, tx| {
        extract_exactly(&view, |j, r, n| {
            items.extract_at(host, tx, own[j], r, n).map_err(|_| ())
        })?;
        Ok::<Slots, ()>(
            view.iter()
                .map(|slot| slot.as_ref().and_then(|(r, n)| r.to_stack(*n)))
                .collect(),
        )
    });
    let mut slots = taken.map_err(|_| ())?;
    if !kind.internal() && !addon {
        slots.resize(slots.len().max(STORAGE_SLOTS as usize), None);
    }
    Ok(Stored {
        slots,
        internal: kind.internal(),
        ..Stored::default()
    })
}

pub(super) const POT: &str = "minecraft:decorated_pot";

fn is_pot(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    lv.block_name(pos).as_deref() == Some(POT)
}

/// The stack taken out of a decorated pot at `pos`. The API shows no block entity for one, only
/// its item handler.
pub(super) fn take_pot(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> Option<Slots> {
    if !is_pot(lv, pos) {
        return None;
    }
    let kind = create_engine::mounted_menu::Storage::Simple;
    let slots = take_container(lv, pos, kind, true).ok()?.slots;
    slots.iter().any(Option::is_some).then_some(slots)
}

/// `slots` of [`take_pot`] back into the pot at `pos`; the stacks it refused.
pub(super) fn put_pot(lv: &mut ServerLevel<'_>, pos: [i32; 3], slots: Slots) -> Vec<ItemStack> {
    if !is_pot(lv, pos) {
        return slots.into_iter().flatten().collect();
    }
    let kind = create_engine::mounted_menu::Storage::Simple;
    restore_storage_to(lv, StorageTarget::Container(pos, kind, true), slots)
}

/// The indices of `items` (the container's handler as reached at `pos`) that are the slots of
/// the block at `pos` itself, by its own slot number (`ResourceHandler::backing`): half of a
/// double chest, which the handler shows whole. A handler that names no backing is all its own.
fn own_slots(
    host: &mut dyn ServerHost,
    items: &dyn crate::platform::ResourceHandler<crate::platform::ItemResource>,
    pos: [i32; 3],
) -> Vec<usize> {
    let mut own: Vec<(usize, usize)> = (0..items.size(host))
        .filter_map(|i| match items.backing(host, i) {
            Some(b) => (b.pos == pos).then_some((b.slot, i)),
            None => Some((i, i)),
        })
        .collect();
    own.sort_unstable();
    own.into_iter().map(|(_, i)| i).collect()
}

/// Whether the `own` slots of `items` are the container of the block at `pos` itself, each
/// naming its slot there (`ResourceHandler::backing`), so its saved `Items` are what it holds. A
/// handler that names no backing (a mod's own list behind `ITEMS`) is not.
fn own_container(
    host: &mut dyn ServerHost,
    items: &dyn crate::platform::ResourceHandler<crate::platform::ItemResource>,
    own: &[usize],
    pos: [i32; 3],
) -> bool {
    own.iter()
        .all(|&i| items.backing(host, i).is_some_and(|b| b.pos == pos))
}

/// Restore storage only after its block has been placed. Return unaccepted stacks to the caller.
pub(crate) fn restore_storage(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    stored: Slots,
) -> Vec<ItemStack> {
    match storage_at(lv, pos) {
        Some(target) => restore_storage_to(lv, target, stored),
        None => stored.into_iter().flatten().collect(),
    }
}

/// The carried `stored` items written into the resolved storage `target`; the stacks it refused.
///
/// The saved `Items` are written whole only where every slot is the block's own container slot
/// (`ResourceHandler::backing` at `pos`); a handler over a list of its own takes them through
/// insertion. A stack goes to its own slot first, then to any of the block's own slots (one
/// saved past the block's slots too, as a tagged container padded to 27), never to the other
/// half of a double chest; only what fits none of them is handed back.
fn restore_storage_to(
    lv: &mut ServerLevel<'_>,
    target: StorageTarget,
    stored: Slots,
) -> Vec<ItemStack> {
    let pos = match target {
        StorageTarget::Slots(e, size) => return put_slots(lv, e, size, stored),
        StorageTarget::Container(pos, _, _) => pos,
    };
    let Some(items) = items_at(lv, pos) else {
        return stored.into_iter().flatten().collect();
    };
    let own = own_slots(&mut *lv.host, &*items, pos);
    if own.len() == stored.len()
        && own_container(&mut *lv.host, &*items, &own, pos)
        && set_items(lv, pos, &stored)
    {
        return Vec::new();
    }
    lv.host
        .transaction(|host, tx| {
            let mut left = Vec::new();
            for (j, s) in stored.iter().enumerate() {
                let Some(stack) = s else {
                    continue;
                };
                let resource = crate::platform::ItemResource::of(stack);
                let refused = insert_all(stack.count(), own.get(j).copied(), |at, n| {
                    let Some(i) = at else {
                        let mut went = 0u32;
                        for &i in &own {
                            if went >= n {
                                break;
                            }
                            let more = items.insert_at(host, tx, i, &resource, n - went);
                            went = went.saturating_add(more.map_err(|_| ())?);
                        }
                        return Ok(went);
                    };
                    items.insert_at(host, tx, i, &resource, n).map_err(|_| ())
                })?;
                if let Some(rest) = resource.to_stack(refused) {
                    left.push(rest);
                }
            }
            Ok::<Vec<ItemStack>, ()>(left)
        })
        .unwrap_or_else(|_| stored.into_iter().flatten().collect())
}

/// `SimpleMountedStorage.unmount`'s `setStackInSlot` of every slot, with no check of what a
/// slot takes (a shulker box back inside a shulker box): the block entity's `Items` replaced,
/// kept only when it loads them back as written. `Slot` is a byte read unsigned, as vanilla's.
fn set_items(lv: &mut ServerLevel<'_>, pos: [i32; 3], stored: &[Option<ItemStack>]) -> bool {
    if stored.len() > 256 {
        return false;
    }
    let Some(e) = lv.host.block_entity(lv.level, pos) else {
        return false;
    };
    let mut items = Vec::new();
    for (i, s) in stored.iter().enumerate() {
        let Some(s) = s else { continue };
        let Some(mut c) = s.to_nbt(&*lv.host) else {
            return false;
        };
        c.insert("Slot".into(), Tag::Byte(i as u8 as i8));
        items.push(Tag::Compound(c));
    }
    let Some(mut data) = e.data(&*lv.host) else {
        return false;
    };
    data.insert("Items".into(), Tag::List(items));
    lv.host
        .transaction(|host, _| {
            if e.replace_data(host, data) != Ok(true) {
                return Err(());
            }
            if loads_as_written(&*host, e.data(&*host).as_ref(), stored) {
                Ok(())
            } else {
                Err(())
            }
        })
        .is_ok()
}

/// Whether a block entity's saved `data` holds `stored` in its `Items`, slot for slot. A block
/// entity keeping its items under another key, or one with a loot table, saves no such list.
fn loads_as_written(
    host: &dyn ServerHost,
    data: Option<&Compound>,
    stored: &[Option<ItemStack>],
) -> bool {
    data.filter(|d| d.contains_key(&"Items".into()))
        .is_some_and(|d| items_of(host, d, stored.len()) == stored)
}

/// The `size` slots a block entity's saved `Items` hold.
fn items_of(host: &dyn ServerHost, data: &Compound, size: usize) -> Slots {
    let mut slots = vec![None; size];
    let Some(Tag::List(items)) = data.get(&"Items".into()) else {
        return slots;
    };
    for item in items {
        let Tag::Compound(c) = item else { continue };
        let Some(Tag::Byte(i)) = c.get(&"Slot".into()) else {
            continue;
        };
        if let Some(slot) = slots.get_mut(usize::from(*i as u8)) {
            *slot = ItemStack::from_nbt(host, c);
        }
    }
    slots
}

/// How many of `n` items neither `insert` into slot `Some(slot)`, if given, nor then into any
/// slot (`None`, for what the first left) took; `insert` is given where and how many, and
/// returns what went in. Never underflows, whatever a handler says went in, and an empty stack
/// asks for nothing.
fn insert_all(
    n: u32,
    slot: Option<usize>,
    mut insert: impl FnMut(Option<usize>, u32) -> Result<u32, ()>,
) -> Result<u32, ()> {
    if n == 0 {
        return Ok(0);
    }
    let mut went = match slot {
        Some(slot) => insert(Some(slot), n)?,
        None => 0,
    };
    if went < n {
        went = went.saturating_add(insert(None, n - went)?);
    }
    Ok(n.saturating_sub(went))
}

fn same_stack(a: &ItemStack, b: &ItemStack) -> bool {
    a.is_stackable_with(b)
}

fn item_id(lv: &ServerLevel<'_>, stack: &ItemStack) -> String {
    stack.item().name(&*lv.host)
}

fn item_key_of(lv: &ServerLevel<'_>, id: &str) -> Option<ItemKey> {
    lv.host.item_key(&Identifier::parse(id).ok()?)
}

fn stack_of(lv: &ServerLevel<'_>, id: &str) -> Option<ItemStack> {
    item_key_of(lv, id).map(ItemStack::of)
}

// ---------------------------------------------------------------------------------------------
// Glue

/// `/create_debug glue <from> <to>`: what `SuperGlueSelectionPacket` does once the player
/// picked two corners with the glue item (its charges and reach aside).
fn debug_glue(lv: &mut ServerLevel<'_>, from: [i32; 3], to: [i32; 3]) -> String {
    match super::superglue::between(lv, from, to) {
        Ok(g) => {
            super::superglue::add(lv, g);
            format!(
                "glued {} {} {} to {} {} {}",
                g.min[0], g.min[1], g.min[2], g.max[0], g.max[1], g.max[2]
            )
        }
        Err(glue::Refused::TooFar) => "glue: the corners are 25 blocks apart or more".into(),
        Err(glue::Refused::NotConnected) => "glue: the corners don't hold together".into(),
    }
}

/// `ItemStack.saveOptional` of a filter: an empty compound for none. An older version saved the
/// item's name, "" for none, which [`filters::filter_from_nbt`] reads too.
fn filter_tag(filter: &actors::Filter) -> Tag {
    Tag::Compound(filter.as_ref().map(filters::filter_nbt).unwrap_or_default())
}

/// Contraption controls (`Filter`, `Disabled`, `Powered`) as saves keep them: x, y, z and the two
/// flags of each, and each one's filter.
fn controls_to_nbt(controls: &[([i32; 3], actors::Controls)]) -> (Vec<i32>, Vec<Tag>) {
    let nums = controls
        .iter()
        .flat_map(|(p, x)| {
            [
                p[0],
                p[1],
                p[2],
                i32::from(x.disabled) | i32::from(x.powered) << 1,
            ]
        })
        .collect();
    let filters = controls
        .iter()
        .map(|(_, x)| filter_tag(&x.filter))
        .collect();
    (nums, filters)
}

/// The ints and the list saved under `ints` and `list` of `c`, borrowed.
fn int_list<'a>(c: &'a Compound, ints: &str, list: &str) -> Option<(&'a [i32], &'a [Tag])> {
    let (Some(Tag::IntArray(ints)), Some(Tag::List(items))) =
        (c.get(&ints.into()), c.get(&list.into()))
    else {
        return None;
    };
    Some((ints.as_slice(), items.as_slice()))
}

/// Contraption controls as [`controls_to_nbt`] wrote them; none for a damaged record.
fn controls_from_nbt(
    host: &dyn Host,
    nums: &[i32],
    filters: &[Tag],
) -> Option<Vec<([i32; 3], actors::Controls)>> {
    Some(
        crate::glue::paired::<4>(nums, filters)?
            .map(|(n, f)| {
                let c = actors::Controls {
                    filter: filters::filter_from_nbt(host, f),
                    disabled: n[3] & 1 != 0,
                    powered: n[3] & 2 != 0,
                };
                ([n[0], n[1], n[2]], c)
            })
            .collect(),
    )
}

/// Glue areas from their corners (six ints each), each normalized to `min` and `max` as
/// [`Glue::span`] has it; none for a partial area.
fn glue_from_nbt(corners: &[i32]) -> Option<Vec<Glue>> {
    crate::glue::records::<6, _>(corners).map(|areas| {
        areas
            .iter()
            .map(|g| Glue::span([g[0], g[1], g[2]], [g[3], g[4], g[5]]))
            .collect()
    })
}

/// The keys contraption controls, rollers and track observers save
/// (`ContraptionControlsBlockEntity.write`, the `FilteringBehaviour`'s `Filter` and a roller's
/// `ScrollValue`).
pub(super) fn settings_keys(block: Block) -> &'static [&'static str] {
    match block {
        Block::ContraptionControls => &[FILTER, DISABLED, POWERED],
        Block::MechanicalRoller => &[FILTER, ROLLING_MODE],
        Block::TrackObserver => &[FILTER],
        _ => &[],
    }
}

const FILTER: &str = "Filter";
const DISABLED: &str = "Disabled";
const POWERED: &str = "Powered";
const ROLLING_MODE: &str = "ScrollValue";

/// What [`settings_keys`] names, of column `chunk`'s block entities.
pub(super) fn settings_save(
    host: &dyn crate::platform::Host,
    dim: usize,
    chunk: [i32; 2],
    out: &mut crate::glue::entity_data::Entities,
) {
    let here = |p: &[i32; 3]| [p[0] >> 4, p[2] >> 4] == chunk;
    with_world(|w| {
        let d = &w.dims[dim];
        for (p, c) in d.controls.iter().filter(|(p, _)| here(p)) {
            out.entry(*p).or_default().extend([
                (FILTER.into(), filter_tag(&c.filter)),
                (DISABLED.into(), Tag::Byte(i8::from(c.disabled))),
                (POWERED.into(), Tag::Byte(i8::from(c.powered))),
            ]);
        }
        for (p, (filter, mode)) in d.rollers.iter().filter(|(p, _)| here(p)) {
            let mode = actors::RollingMode::ALL.iter().position(|m| m == mode);
            out.entry(*p).or_default().extend([
                (FILTER.into(), filter_tag(filter)),
                (ROLLING_MODE.into(), Tag::Int(mode.unwrap_or(0) as i32)),
            ]);
        }
        for (p, f) in d.observer_filters.iter().filter(|(p, _)| here(p)) {
            if let Some(filter) = filters::filter_to_nbt(host, f) {
                out.entry(*p).or_default().insert(FILTER.into(), filter);
            }
        }
    });
}

/// A controls block's settings in its saved data.
pub(super) fn saved_controls(host: &dyn Host, tag: &Compound) -> Option<actors::Controls> {
    let saved = tag.get(&FILTER.into());
    let flag = |k: &str| matches!(tag.get(&k.into()), Some(Tag::Byte(b)) if *b != 0);
    (saved.is_some() || tag.contains_key(&DISABLED.into())).then(|| actors::Controls {
        filter: saved.and_then(|t| filters::filter_from_nbt(host, t)),
        disabled: flag(DISABLED),
        powered: flag(POWERED),
    })
}

/// A roller's settings in its saved data.
pub(super) fn saved_roller(host: &dyn Host, tag: &Compound) -> Option<RollerSettings> {
    let saved = tag.get(&FILTER.into());
    let mode = match tag.get(&ROLLING_MODE.into()) {
        Some(Tag::Int(mode)) => (*mode).clamp(0, 2) as usize,
        _ => saved.map(|_| 0)?,
    };
    let filter = saved.and_then(|t| filters::filter_from_nbt(host, t));
    Some((filter, actors::RollingMode::ALL[mode]))
}

/// The `read`s of the fields [`settings_save`] writes.
pub(super) fn settings_load(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
    let dim = lv.dim;
    match block {
        Block::ContraptionControls => {
            if let Some(controls) = saved_controls(&*lv.host, tag) {
                with_world(|w| w.dims[dim].controls.insert(pos, controls));
                super::actor_draw::sync_controls(lv, pos);
            }
        }
        Block::MechanicalRoller => {
            if let Some(settings) = saved_roller(&*lv.host, tag) {
                with_world(|w| w.dims[dim].rollers.insert(pos, settings));
            }
        }
        Block::TrackObserver => {
            let saved = tag.get(&FILTER.into());
            if let Some(f) = saved.and_then(|t| filters::filter_from_nbt(&*lv.host, t)) {
                with_world(|w| {
                    let at = create_engine::network::Place { dim, pos };
                    w.railway.set_observer_filtered(at, true);
                    w.dims[dim].observer_filters.insert(pos, f);
                });
            }
        }
        _ => {}
    }
}

/// The glue areas of a column, saved with it under `create_glue`.
pub(super) fn glue_chunk_save(dim: usize, chunk: [i32; 2], data: &mut Compound) {
    let Some(areas) = with_world(|w| {
        w.dims[dim]
            .glue
            .iter()
            .filter(|g| g.column() == (chunk[0], chunk[1]))
            .flat_map(|g| g.min.into_iter().chain(g.max))
            .collect::<Vec<i32>>()
    }) else {
        return;
    };
    // Others' entries stay beside these.
    let mut own = match data.remove(&"create_glue".into()) {
        Some(Tag::Compound(c)) => c,
        _ => Compound::new(),
    };
    for key in OLD_SETTINGS {
        own.remove(&key.into());
    }
    crate::glue::put_or_remove(
        &mut own,
        "areas",
        (!areas.is_empty()).then(|| Tag::IntArray(areas)),
    );
    if !own.is_empty() {
        data.insert("create_glue".into(), Tag::Compound(own));
    }
}

/// The glue in a column's `data` that held the blocks a train took at `cells` goes with them.
/// Whether there was any.
pub(super) fn glue_taken(data: &mut Compound, cells: &[[i32; 3]]) -> bool {
    let Some(Tag::Compound(own)) = data.get_mut(&"create_glue".into()) else {
        return false;
    };
    let Some(Tag::IntArray(areas)) = own.get(&"areas".into()) else {
        return false;
    };
    let areas: Vec<Glue> = glue_from_nbt(areas).unwrap_or_default();
    let used = create_engine::glue::carried(&areas, cells, |_| false).0;
    if used.is_empty() {
        return false;
    }
    let left = areas.iter().enumerate().filter(|(i, _)| !used.contains(i));
    let left: Vec<i32> = left.flat_map(|(_, g)| [g.min, g.max]).flatten().collect();
    let left = (!left.is_empty()).then_some(Tag::IntArray(left));
    crate::glue::put_or_remove(own, "areas", left);
    if own.is_empty() {
        data.remove(&"create_glue".into());
    }
    true
}

/// What an older version kept with the column, and the block entities do now.
const OLD_SETTINGS: [&str; 3] = ["controls", "rollers", "observers"];

/// Whether column data holds [`OLD_SETTINGS`], which are to be saved again.
pub(super) fn holds_old_settings(data: &Compound) -> bool {
    match data.get(&"create_glue".into()) {
        Some(Tag::Compound(c)) => OLD_SETTINGS.iter().any(|k| c.contains_key(&(*k).into())),
        _ => false,
    }
}

/// A column's glue back as it loads, and the contraption controls, rollers and track observers'
/// filters an older version kept with it. A damaged section (a partial record, or a different
/// count of records and filters) loads as nothing. The blocks with such settings of their own:
/// this version takes them out of the column, so they were set after it last saved.
pub(super) fn glue_chunk_load(
    host: &dyn crate::platform::Host,
    dim: usize,
    data: &Compound,
) -> Vec<[i32; 3]> {
    let Some(Tag::Compound(saved)) = data.get(&"create_glue".into()) else {
        return Vec::new();
    };
    let section = |key: &str| match saved.get(&key.into()) {
        Some(Tag::Compound(c)) => Some(c),
        _ => None,
    };
    let controls: Vec<([i32; 3], actors::Controls)> = section("controls")
        .and_then(|c| int_list(c, "nums", "filters"))
        .and_then(|(nums, filters)| controls_from_nbt(host, nums, filters))
        .unwrap_or_default();
    let rollers = section("rollers")
        .map(|c| rollers_from_nbt(host, c))
        .unwrap_or_default();
    let areas: Vec<Glue> = match saved.get(&"areas".into()) {
        Some(Tag::IntArray(v)) => glue_from_nbt(v).unwrap_or_default(),
        _ => Vec::new(),
    };
    let observers: Vec<([i32; 3], create_engine::filter::Filter)> = section("observers")
        .and_then(|c| int_list(c, "pos", "items"))
        .and_then(|(pos, items)| crate::glue::paired::<3>(pos, items))
        .map(|rows| {
            rows.filter_map(|(p, i)| Some((*p, filters::filter_from_nbt(host, i)?)))
                .collect()
        })
        .unwrap_or_default();
    // An untouched block's record holds only its default, or what powers it.
    let set_controls = controls
        .iter()
        .filter(|(_, c)| c.filter.is_some() || c.disabled)
        .map(|(p, _)| *p);
    let set_rollers = rollers
        .iter()
        .filter(|(_, r)| *r != Default::default())
        .map(|(p, _)| *p);
    let set = set_controls
        .chain(set_rollers)
        .chain(observers.iter().map(|(p, _)| *p))
        .collect();
    with_world(|w| {
        let d = &mut w.dims[dim];
        d.controls.extend(controls);
        d.rollers.extend(rollers);
        for (p, f) in observers {
            w.railway
                .set_observer_filtered(create_engine::network::Place { dim, pos: p }, true);
            d.observer_filters.insert(p, f);
        }
        let mut have: HashSet<Glue> = d.glue.iter().copied().collect();
        for g in areas {
            if have.insert(g) {
                d.glue.push(g);
            }
        }
    });
    set
}

/// Rollers' settings (`Filter`, `ScrollValue`) as saves keep them: `nums` (x, y, z and the mode's
/// place in `RollingMode::ALL`) and `filters` ([`filter_tag`]).
fn rollers_to_nbt(rollers: &[([i32; 3], RollerSettings)]) -> Compound {
    let nums = rollers
        .iter()
        .flat_map(|(p, (_, m))| {
            let mode = actors::RollingMode::ALL
                .iter()
                .position(|x| x == m)
                .unwrap_or(0);
            [p[0], p[1], p[2], mode as i32]
        })
        .collect();
    let filters = rollers.iter().map(|(_, (f, _))| filter_tag(f)).collect();
    Compound::from([
        ("nums".into(), Tag::IntArray(nums)),
        ("filters".into(), Tag::List(filters)),
    ])
}

/// What [`rollers_to_nbt`] wrote; nothing from a damaged record.
fn rollers_from_nbt(host: &dyn Host, c: &Compound) -> Vec<([i32; 3], RollerSettings)> {
    let Some((nums, filters)) = int_list(c, "nums", "filters") else {
        return Vec::new();
    };
    let Some(rows) = crate::glue::paired::<4>(nums, filters) else {
        return Vec::new();
    };
    rows.map(|(n, f)| {
        let mode = actors::RollingMode::ALL
            .get(n[3].clamp(0, 2) as usize)
            .copied()
            .unwrap_or_default();
        (
            [n[0], n[1], n[2]],
            (filters::filter_from_nbt(host, f), mode),
        )
    })
    .collect()
}

/// A column's glue leaves with it (its entities unload).
pub(super) fn glue_chunk_unload(dim: usize, chunk: [i32; 2]) {
    with_world(|w| {
        w.dims[dim]
            .glue
            .retain(|g| g.column() != (chunk[0], chunk[1]))
    });
}

// ---------------------------------------------------------------------------------------------
// Stickers

/// Stickers whose neighbour changed (`StickerBlock.neighborChanged`): `powered` follows the
/// signal and each rise flips `extended`. Nothing runs without a change.
pub(super) fn tick_stickers(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut checks =
        with_world(|w| std::mem::take(&mut w.dims[dim].sticker_checks)).unwrap_or_default();
    if checks.is_empty() {
        return;
    }
    checks.sort();
    checks.dedup();
    for pos in checks {
        let Some((name, props)) = lv.name_props(pos) else {
            continue;
        };
        if name != "create:sticker" {
            continue;
        }
        let (powered, extended) = (flag(&props, "powered"), flag(&props, "extended"));
        let signal = lv.has_neighbor_signal(pos);
        let Some((p, e)) = glue::sticker_neighbor(powered, extended, signal) else {
            continue;
        };
        if e != extended
            && let Some(facing) = prop(&props, "facing").and_then(dir_of)
            && sticker_attached(lv, pos, facing)
        {
            // `StickerBlockEntity.playSound`: `.35` volume, `.75` pitch as it extends and `.2`
            // as it pulls back.
            lv.level.play_sound(
                &mut *lv.host,
                "create:slime_added",
                center(pos),
                SoundSource::Blocks,
                0.35,
                if e { 0.75 } else { 0.2 },
                None,
            );
            // `SuperGlueItem.spawnParticles` as it takes hold.
            let ball = crate::glue::processing::stacks::stack(&*lv.host, "minecraft:slime_ball", 1);
            if e && let (Some(ball), Some(&key)) =
                (ball, crate::glue::processing::deployer::ITEM_PARTICLE.get())
            {
                let crumb = crate::platform::ParticleOptions::item_stack(key, ball);
                lv.throw(&crumb, |r| {
                    create_engine::machine_fx::sticker(pos, facing, r)
                });
            }
        }
        lv.set_flags(pos, &[("extended", e), ("powered", p)], UPDATE_CLIENTS);
    }
}

/// `StickerBlockEntity.isAttachedToBlock` (`SuperGlueEntity.isValidFace`): the block the sticker
/// faces hangs on toward it, and it pushes nothing there.
fn sticker_attached(lv: &ServerLevel<'_>, pos: [i32; 3], facing: Dir) -> bool {
    let back = facing.opposite();
    let Some(f) = found(lv, add(pos, facing.offset())) else {
        return false;
    };
    f.attached & back.bit() != 0 || (f.necessary && f.unsupportive & back.bit() == 0)
}

// ---------------------------------------------------------------------------------------------
// Carrying and putting back

/// `Contraption.moveSeat`: whoever sits on a seat among `blocks` rides on with the structure at
/// `key`.
pub(super) fn board_seats(
    lv: &ServerLevel<'_>,
    key: [i32; 3],
    origin: [i32; 3],
    blocks: &[([i32; 3], u32)],
) {
    let seats = super::moving_seats::seats_among(
        &*lv.host,
        blocks.iter().map(|(o, s)| (*o, super::unnum(*s))),
    );
    super::moving_seats::boarding(lv, super::moving_seats::Boarding::Key(key), origin, seats);
}

/// What a contraption takes besides its blocks as it assembles (`Contraption.addBlock`,
/// `removeBlocksFromWorld`): its actors (`startMoving`), its storage blocks' items, and the glue
/// that held it, shrunk to it. `origin` is where offset 0 of `blocks` is in the world; `skip`
/// names the blocks anchoring it. Called before its blocks leave the world. Also returns what
/// an assembly that clears nothing puts back ([`AssemblyRollback`]).
pub(super) fn carry(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    origin: [i32; 3],
    blocks: &[([i32; 3], u32)],
    skip: impl Fn([i32; 3]) -> bool,
) -> (Carried, AssemblyRollback) {
    let (carried, original_glue) = carry_actors(lv, origin, blocks, skip);
    board_seats(lv, key, origin, blocks);
    let (taken_parts, failed_storage) = carry_storage(lv, key, origin, blocks);
    (
        carried,
        AssemblyRollback {
            taken_parts,
            failed_storage,
            original_glue,
        },
    )
}

/// [`carry`] but for its storage and seats: its actors and [`carry_extras`].
pub(super) fn carry_actors(
    lv: &mut ServerLevel<'_>,
    origin: [i32; 3],
    blocks: &[([i32; 3], u32)],
    skip: impl Fn([i32; 3]) -> bool,
) -> (Carried, Vec<(usize, Glue)>) {
    let (mut carried, original_glue) = carry_extras(lv, origin, blocks, skip);
    for (o, state) in blocks {
        if let Some(a) = super::unnum(*state).and_then(|s| actor_of(&*lv.host, *o, s)) {
            carried.actors.push(a);
        }
    }
    apply_rollers(&mut carried);
    apply_disabled(&mut carried);
    (carried, original_glue)
}

/// What any moving structure takes besides its blocks, actors and storage as it assembles: its
/// contraption controls' and rollers' settings (`blockEntityData`, out of the world's tables), the kinds
/// they had turned off (`startMoving`, `disableActorOnStart`), and the glue that held it
/// (`Contraption.superglue`: the glue entities touching it leave the world, each shrunk to the
/// blocks it holds, `removeBlocksFromWorld`). Offsets as `blocks`, from `origin`; `skip` names
/// the blocks anchoring it. Called before its blocks leave the world. The second return value
/// is the unshrunk world-space glue each with its index in the dimension's glue list
/// (ascending), held by the caller until assembly succeeds or aborts.
pub(crate) fn carry_extras(
    lv: &mut ServerLevel<'_>,
    origin: [i32; 3],
    blocks: &[([i32; 3], u32)],
    skip: impl Fn([i32; 3]) -> bool,
) -> (Carried, Vec<(usize, Glue)>) {
    let dim = lv.dim;
    let at = |o: [i32; 3]| add(origin, o);
    let mut carried = Carried::default();
    for (o, state) in blocks {
        if create_info(*state).map(|(b, _)| b) != Some(Block::ContraptionControls) {
            continue;
        }
        let taken = with_world(|w| w.dims[dim].controls.remove(&at(*o))).flatten();
        if taken.is_some() {
            mark_pos_unsaved(dim, at(*o));
        }
        carried.controls.push((*o, taken.unwrap_or_default()));
    }
    for (o, state) in blocks {
        if create_info(*state).map(|(b, _)| b) != Some(Block::MechanicalRoller) {
            continue;
        }
        if let Some(settings) = with_world(|w| w.dims[dim].rollers.remove(&at(*o))).flatten() {
            mark_pos_unsaved(dim, at(*o));
            carried.rollers.push((*o, settings));
        }
    }
    let held = std::mem::take(&mut carried.controls);
    actors::start_moving(&mut carried, held.iter().map(|c| &c.1));
    carried.controls = held;
    let world: Vec<[i32; 3]> = blocks.iter().map(|(o, _)| at(*o)).collect();
    let Some((shrunk, original_glue)) = with_world(|w| {
        let areas = &mut w.dims[dim].glue;
        let (used, shrunk) = glue::carried(areas, &world, &skip);
        let mut original: Vec<(usize, Glue)> = used
            .into_iter()
            .rev()
            .map(|i| (i, areas.remove(i)))
            .collect();
        original.reverse();
        (shrunk, original)
    }) else {
        return (carried, Vec::new());
    };
    let back = saturating_sub([0; 3], origin);
    carried.glue = shrunk.iter().map(|g| g.moved(back)).collect();
    for (_, g) in &original_glue {
        super::log::touch_glue(dim, g);
        let (cx, cz) = g.column();
        mark_unsaved(dim, [cx, cz]);
    }
    (carried, original_glue)
}

/// The kinds a contraption has turned off are off on its actors (`startMoving`'s
/// `setActorsActive(stack, false)`), as its actors are found again.
pub(crate) fn apply_disabled(carried: &mut Carried) {
    let mut effects = Vec::new();
    for f in &carried.disabled {
        actors::set_active(&mut carried.actors, f, false, &mut effects);
    }
}

/// The rollers' actors take the settings their block carried.
fn apply_rollers(carried: &mut Carried) {
    for a in carried.actors.iter_mut().filter(|a| a.kind == Kind::Roller) {
        if let Some((_, (filter, mode))) = carried.rollers.iter().find(|(o, _)| *o == a.local) {
            a.filter.clone_from(filter);
            a.mode = *mode;
        }
    }
}

/// A structure's actors found again from its blocks (`bearing_actors`) with what it carried
/// besides them (`extras`: its controls and rollers' settings, the kinds turned off and its glue).
pub(crate) fn with_extras(mut carried: Carried, extras: &Carried) -> Carried {
    carried.rollers.clone_from(&extras.rollers);
    apply_rollers(&mut carried);
    carried.controls.clone_from(&extras.controls);
    carried.disabled.clone_from(&extras.disabled);
    carried.glue.clone_from(&extras.glue);
    carried.resume(&extras.contexts);
    apply_disabled(&mut carried);
    carried
}

/// Shows the filters of column `chunk`'s rollers, contraption controls and track observers as it
/// loads: an older version's save has none shown.
pub(super) fn show_filters(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) {
    let held: Vec<[i32; 3]> = with_world(|w| {
        let d = &w.dims[lv.dim];
        d.rollers
            .keys()
            .chain(d.controls.keys())
            .chain(d.observer_filters.keys())
            .filter(|p| [p[0] >> 4, p[2] >> 4] == chunk)
            .copied()
            .collect()
    })
    .unwrap_or_default();
    for pos in held {
        crate::glue::logistics::show_held_filter(lv, pos);
    }
}

fn put_controls(lv: &mut ServerLevel<'_>, pos: [i32; 3], controls: actors::Controls) {
    with_world(|w| w.dims[lv.dim].controls.insert(pos, controls));
    super::actor_draw::sync_controls(lv, pos);
    crate::glue::logistics::show_held_filter(lv, pos);
    mark_pos_unsaved(lv.dim, pos);
}

fn put_roller(lv: &mut ServerLevel<'_>, pos: [i32; 3], settings: RollerSettings) {
    with_world(|w| w.dims[lv.dim].rollers.insert(pos, settings));
    crate::glue::logistics::show_held_filter(lv, pos);
    mark_pos_unsaved(lv.dim, pos);
}

/// The filter item of a block that could not go back at `pos` falls there.
fn drop_filter(dim: usize, pos: [i32; 3], filter: actors::Filter) {
    if let Some(f) = filter.filter(Filter::is_filter_item) {
        with_world(|w| w.dims[dim].dropped_filters.push((pos, f)));
    }
}

/// What a structure carried besides its blocks goes back where its blocks go, each offset `o`
/// at `place(o)` (`addBlocksToWorld`): its rollers' settings, only into a cell written back as a
/// roller (`placed`), its contraption controls, only into a cell written back
/// as contraption controls (`placed`), off as the contraption has their kind
/// (`ContraptionControlsMovement.stopMoving`), and its glue, its corners placed as its blocks
/// are (turned with a turning structure), whether or not its blocks were (the glue entities
/// are added whatever happened to the blocks, `Contraption.java:1219-1226`).
pub(crate) fn release_extras(
    lv: &mut ServerLevel<'_>,
    carried: &mut Carried,
    place: impl Fn([i32; 3]) -> [i32; 3],
    placed: impl Fn([i32; 3]) -> bool,
) {
    let dim = lv.dim;
    for (o, settings) in std::mem::take(&mut carried.rollers) {
        let p = place(o);
        if placed(p) && lv.create_block(p) == Some(Block::MechanicalRoller) {
            put_roller(lv, p, settings);
        } else {
            drop_filter(dim, p, settings.0);
        }
    }
    for (o, mut c) in std::mem::take(&mut carried.controls) {
        let p = place(o);
        if placed(p) && lv.create_block(p) == Some(Block::ContraptionControls) {
            c.disabled = actors::stays_disabled(&carried.disabled, &c.filter);
            put_controls(lv, p, c);
        } else {
            drop_filter(dim, p, c.filter);
        }
    }
    let glued: Vec<Glue> = carried
        .glue
        .drain(..)
        .map(|g| Glue::span(place(g.min), place(g.max)))
        .collect();
    put_glue(dim, glued.into_iter().map(|g| (usize::MAX, g)));
}

/// On zero-cleared assembly, discard the shrunk glue and put the original world-space spans
/// back at the indices they were taken from.
pub(crate) fn return_original_glue(
    lv: &mut ServerLevel<'_>,
    carried: &mut Carried,
    original: Vec<(usize, Glue)>,
) {
    carried.glue.clear();
    put_glue(lv.dim, original);
}

/// Puts glue spans into the dimension's list, each `(index, span)` at its index (past the end
/// is the end), and saves their columns. Indices ascending, so the spans taken out of a list
/// go back to the places they left.
pub(crate) fn put_glue(dim: usize, glued: impl IntoIterator<Item = (usize, Glue)>) {
    with_world(|w| {
        let glue = &mut w.dims[dim].glue;
        for (idx, g) in glued {
            let (cx, cz) = g.column();
            mark_unsaved(dim, [cx, cz]);
            super::log::touch_glue(dim, &g);
            glue.insert(idx.min(glue.len()), g);
        }
    });
}

/// What a moving structure carries besides its blocks and actors, as its save keeps it
/// (`Contraption.writeNBT`'s `Superglue`, `DisabledActors`, and the controls' `Filter`,
/// `Disabled` and `Powered`): `Glue` corners, `Controls` (x, y, z and the flags, with `Filters`),
/// `Rollers` (the rollers' settings, [`rollers_to_nbt`]; absent in saves from before they were
/// kept, which load with the rollers' defaults) and `Off` (the kinds turned off, an empty stack for
/// all; an older version's items by name, "*" for all). `Actors` is `actor_state`'s.
pub(crate) fn extras_to_nbt(c: &mut Compound, carried: &Carried) {
    if !carried.glue.is_empty() {
        let v = carried
            .glue
            .iter()
            .flat_map(|g| g.min.into_iter().chain(g.max))
            .collect();
        c.insert("Glue".into(), Tag::IntArray(v));
    }
    if !carried.controls.is_empty() {
        let (nums, filters) = controls_to_nbt(&carried.controls);
        c.insert("Controls".into(), Tag::IntArray(nums));
        c.insert("Filters".into(), Tag::List(filters));
    }
    if !carried.rollers.is_empty() {
        c.insert(
            "Rollers".into(),
            Tag::Compound(rollers_to_nbt(&carried.rollers)),
        );
    }
    if !carried.disabled.is_empty() {
        let off = carried.disabled.iter().map(filter_tag).collect();
        c.insert("Off".into(), Tag::List(off));
    }
    super::actor_state::save(c, carried);
}

/// What [`extras_to_nbt`] wrote; a damaged `Glue` or `Controls` record reads as nothing.
pub(crate) fn extras_from_nbt(host: &dyn Host, c: &Compound) -> Carried {
    let mut carried = Carried::default();
    if let Some(Tag::IntArray(v)) = c.get(&"Glue".into()) {
        carried.glue = glue_from_nbt(v).unwrap_or_default();
    }
    if let Some((nums, filters)) = int_list(c, "Controls", "Filters") {
        carried.controls = controls_from_nbt(host, nums, filters).unwrap_or_default();
    }
    if let Some(Tag::Compound(r)) = c.get(&"Rollers".into()) {
        carried.rollers = rollers_from_nbt(host, r);
    }
    if let Some(Tag::List(off)) = c.get(&"Off".into()) {
        carried.disabled = off
            .iter()
            .filter_map(|t| match t {
                Tag::String(s) if s.to_string_lossy() == "*" => Some(None),
                Tag::Compound(c) if c.is_empty() => Some(None),
                t => filters::filter_from_nbt(host, t).map(Some),
            })
            .collect();
    }
    carried.contexts = super::actor_state::load(c);
    carried
}

/// The items of the storage block at `pos` as a cart's contraption carries them (the cart
/// keeps them), taken out of it; None for a block that is no storage, `Some(Err)` for one whose
/// items could not be taken (they stay in it).
pub(crate) fn take_storage_at(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<Result<Stored, ()>> {
    take_storage(lv, pos)
}

/// The tank blocks an assembly took out of the tank tables with their world positions, as they
/// stood; kept by the assembly alone, to give back the ones that refuse removal.
pub(crate) type TakenParts = HashMap<[i32; 3], create_engine::tank::Part>;

/// What an assembly that clears nothing puts back: the tank blocks it took out of the tables
/// and the glue it took, unshrunk, and the storage blocks whose items could not be taken (world
/// positions), which the assembly must leave standing with them as blocks that refuse to go.
/// Held by the assembling caller, so a successful assembly drops it.
pub(crate) struct AssemblyRollback {
    pub(crate) taken_parts: TakenParts,
    pub(crate) failed_storage: HashSet<[i32; 3]>,
    pub(crate) original_glue: Vec<(usize, Glue)>,
}

/// `MountedStorageManager` as a contraption assembles: the items of its storage blocks
/// (`blocks`, offsets from `origin`) leave them and ride with contraption `key`. Returns the
/// tank blocks it took and the world positions of the storage blocks whose items could not be
/// taken: those stay as they are with their items, and the assembly must not remove them.
pub(crate) fn carry_storage(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    origin: [i32; 3],
    blocks: &[([i32; 3], u32)],
) -> (TakenParts, HashSet<[i32; 3]>) {
    let dim = lv.dim;
    let mut taken_parts = TakenParts::new();
    let mut failed = HashSet::new();
    let mut stored = Vec::new();
    let mut held = Vec::new();
    begin_carry(lv, origin, blocks.iter().map(|(o, _)| *o));
    for (o, _) in blocks {
        let p = add(origin, *o);
        // A storage block whose items could not be taken stays as it is: it is no plain block
        // entity to carry (it would be emptied of what the storage take could not move).
        if let Some(taken) = take_storage(lv, p) {
            match taken {
                Ok(s) => {
                    // What its own block entity shows while it rides (a chest's, a barrel's):
                    // its saved data without the items the storage take keeps.
                    if let Some(d) = take_shown_data(lv, p) {
                        held.push((*o, d));
                    }
                    stored.push((*o, s));
                }
                Err(()) => {
                    failed.insert(p);
                }
            }
        } else if let Some(d) = take_block_data(lv, p, &mut taken_parts) {
            held.push((*o, d));
        }
    }
    if !stored.is_empty() {
        STORAGE.with_borrow_mut(|m| m.insert(home(dim, key), stored));
    }
    if !held.is_empty() {
        HELD.with_borrow_mut(|m| m.insert(home(dim, key), held));
        share_held(&*lv.host, dim, key);
    }
    (taken_parts, failed)
}

/// What the block entities of contraption `key` show its clients (`Contraption.updateTags`,
/// the update tag of each block entity as it was taken): each block's offset and its block
/// entity's data, its item slots (`Items`) and what the engine kept for it (`Carried`), or
/// another mod's whole saved data under its type id.
pub(crate) fn shown_entities(lv: &ServerLevel<'_>, key: [i32; 3]) -> HashMap<[i32; 3], Compound> {
    let host = &*lv.host;
    let stored = carried_storage(lv.dim, key);
    HELD.with_borrow(|m| {
        let Some(list) = m.get(&home(lv.dim, key)) else {
            return HashMap::new();
        };
        let mut shown = list
            .iter()
            .filter(|(_, d)| {
                d.block.is_some() || d.data.is_some() || d.mounted.is_some() || d.vault.is_some()
            })
            .map(|(o, d)| {
                let slots = held_slots(stored.as_ref(), *o, d);
                (*o, shown_data(host, d, &slots))
            })
            .collect();
        crate::glue::logistics::names::cut_fluids(&mut shown);
        shown
    })
}

/// What the block entity of the block at `local` of contraption `key` holds, as a save keeps it
/// with its type under `id`; None for a block without one.
pub(crate) fn carried_data(
    host: &dyn Host,
    dim: usize,
    key: [i32; 3],
    local: [i32; 3],
) -> Option<Compound> {
    STORAGE.with_borrow(|m| {
        with_held(dim, key, local, |d| {
            (d.block.is_some() || d.data.is_some()).then(|| {
                let slots = held_slots(m.get(&home(dim, key)), local, d);
                held_data(host, d, &slots)
            })
        })
        .flatten()
    })
}

/// One carried block entity's shown data: a Create block's own fields, its slots (`Items`) and
/// what the engine kept for it (`Carried`); another's whole saved data and the type its renderer
/// is found by (`id`).
fn shown_data(
    host: &dyn crate::platform::Host,
    d: &BlockData,
    slots: &[Option<ItemStack>],
) -> Compound {
    let mut c = held_data(host, d, slots);
    // Not `c` itself: another mod's or vanilla block has an `id` and `components` as an item has.
    c.for_each_mut(|_, tag| crate::glue::logistics::names::cut_items(tag));
    if let Some(at) = d.vault {
        c.insert(SHOWN_VAULT.into(), Tag::IntArray(at.to_vec()));
    }
    c
}

/// [`shown_data`] with its items whole.
fn held_data(
    host: &dyn crate::platform::Host,
    d: &BlockData,
    slots: &[Option<ItemStack>],
) -> Compound {
    if d.block.is_none() {
        let mut c = d.data.clone().unwrap_or_default();
        if let Some(kind) = &d.entity_kind {
            c.insert("id".into(), Tag::String(kind.as_str().into()));
        }
        return c;
    }
    let mut c = d.own.clone().unwrap_or_default();
    // Its filter in its slot, which a structure taken by an older version doesn't carry.
    if let Some(id) = d
        .block
        .and_then(|b| crate::glue::logistics::saved_filter(b, &c))
    {
        let key = crate::glue::logistics::FILTER_SHOWN;
        c.insert(key.into(), Tag::String(id.as_str().into()));
    }
    // The tank as it is now, not as it was taken (`FluidTankMountedStorage.afterSync`).
    if let Some(tank) = &d.tank {
        c.extend(crate::glue::fluids::tank_data(Some(tank)));
    }
    let items: Vec<Tag> = slots
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let mut c = s.as_ref()?.to_nbt(host)?;
            c.insert("Slot".into(), Tag::Byte(i as i8));
            Some(Tag::Compound(c))
        })
        .collect();
    if !items.is_empty() {
        c.insert("Items".into(), Tag::List(items));
    }
    if let Some(e) = &d.engine {
        c.insert(SHOWN_CARRIED.into(), Tag::Compound(e.clone()));
    }
    c
}

/// [`shown_entities`] of what a contraption saved ([`storage_to_nbt`]): a cart's, kept as a tag
/// while it rides.
pub(crate) fn shown_entities_of(
    lv: &ServerLevel<'_>,
    tag: Option<&Tag>,
) -> HashMap<[i32; 3], Compound> {
    if tag.is_none() {
        return HashMap::new();
    }
    // Read under a key no contraption has, and dropped again.
    let key = [i32::MIN, i32::MIN, i32::MIN];
    storage_from_nbt(lv, key, tag);
    let shown = shown_entities(lv, key);
    STORAGE.with_borrow_mut(|m| m.remove(&home(lv.dim, key)));
    HELD.with_borrow_mut(|m| m.remove(&home(lv.dim, key)));
    shown
}

/// The key of what the engine kept for a block in its moving block entity's data
/// ([`shown_entities`]).
pub(crate) const SHOWN_CARRIED: &str = "Carried";

/// The key of [`BlockData::vault`] in it.
pub(super) const SHOWN_VAULT: &str = "CreateVault";

/// What the block entities of a cart's contraption hold (all but the items of its storage blocks,
/// which the cart keeps, and the anchor at offset 0), taken as it assembles and left in [`HELD`]
/// under `key`: [`return_refused_cargo`] gives back what a refused cell held, and
/// [`held_to_nbt`] then keeps the rest with the cart. Nothing of the blocks at `failed`, which
/// stay as they are with their items. Returns the tank blocks it took.
pub(crate) fn carry_held(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    origin: [i32; 3],
    blocks: &[([i32; 3], u32)],
    failed: &HashSet<[i32; 3]>,
) -> TakenParts {
    let dim = lv.dim;
    let mut taken_parts = TakenParts::new();
    let mut held = Vec::new();
    begin_carry(
        lv,
        origin,
        blocks.iter().map(|(o, _)| *o).filter(|o| *o != [0, 0, 0]),
    );
    for (o, _) in blocks.iter().filter(|(o, _)| *o != [0, 0, 0]) {
        let p = add(origin, *o);
        if failed.contains(&p) {
            continue;
        }
        let data = if is_storage(lv, p) {
            take_shown_data(lv, p)
        } else {
            take_block_data(lv, p, &mut taken_parts)
        };
        held.extend(data.map(|d| (*o, d)));
    }
    if !held.is_empty() {
        HELD.with_borrow_mut(|m| m.insert(home(dim, key), held));
    }
    taken_parts
}

/// What [`carry_held`] left for `key`, out of [`HELD`] and as a save keeps it
/// ([`storage_to_nbt`]), for the cart to keep; none when it holds nothing.
pub(crate) fn held_to_nbt(lv: &ServerLevel<'_>, key: [i32; 3]) -> Option<Tag> {
    settle(lv.dim, key);
    let tag = storage_to_nbt(lv, key);
    HELD.with_borrow_mut(|m| m.remove(&home(lv.dim, key)));
    tag
}

/// One tank as [`storage_to_nbt`] saves it.
#[cfg(test)]
pub(crate) fn saved_test_tank(t: create_engine::tank::Multi) -> Tag {
    let mut codes = create_engine::tank::Codes::default();
    let fluid = codes.code(t.tank.fluid);
    let mut held = Compound::from([
        ("block".into(), Tag::String("fluid_tank".into())),
        (
            "tank".into(),
            Tag::IntArray(vec![
                i32::from(t.width),
                i32::from(t.height),
                i32::from(t.window),
                fluid,
                t.tank.amount as i32,
            ]),
        ),
    ]);
    crate::glue::fluids::put_fluid_keys(&mut held, "tank", codes);
    Tag::List(vec![Tag::Compound(Compound::from([
        ("pos".into(), Tag::IntArray(vec![0, 0, 0])),
        ("items".into(), Tag::List(Vec::new())),
        ("held".into(), Tag::Compound(held)),
    ]))])
}

/// A depot, a creative crate of stone and a creative tank of lava as 0.2.11 saved them.
#[cfg(test)]
pub(crate) fn saved_depot_crate_and_tank(host: &dyn Host, on_depot: &ItemStack) -> Tag {
    let mut lying = on_depot.to_nbt(host).unwrap();
    lying.insert("Slot".into(), Tag::Int(0));
    let mut codes = create_engine::tank::Codes::default();
    let lava = codes.code(Some(create_engine::tank::Fluid::Lava));
    let lava = Compound::from([("CreativeFluid".into(), Tag::Int(lava))]);
    let Tag::List(crates) = saved_crate(host, "minecraft:stone") else {
        unreachable!()
    };
    let mut all = vec![saved_block(
        0,
        "depot",
        vec![Tag::Compound(lying)],
        Compound::new(),
    )];
    all.extend(crates);
    all.push(saved_block(2, "creative_fluid_tank", Vec::new(), lava));
    Tag::List(all)
}

/// What [`storage_to_nbt`] saves of a creative crate of `item`.
#[cfg(test)]
pub(crate) fn saved_crate(host: &dyn Host, item: &str) -> Tag {
    use crate::glue::items::filters;
    let supply = filters::filter_named(host, item).unwrap();
    let supply = filters::filter_to_nbt(host, &supply).unwrap();
    let engine = Compound::from([("CrateSupply".into(), supply)]);
    Tag::List(vec![saved_block(1, "creative_crate", Vec::new(), engine)])
}

#[cfg(test)]
fn saved_block(x: i32, name: &str, items: Vec<Tag>, engine: Compound) -> Tag {
    let held = Compound::from([
        ("block".into(), Tag::String(name.into())),
        ("engine".into(), Tag::Compound(engine)),
    ]);
    Tag::Compound(Compound::from([
        ("pos".into(), Tag::IntArray(vec![x, 1, 0])),
        ("size".into(), Tag::Int(9)),
        ("items".into(), Tag::List(items)),
        ("held".into(), Tag::Compound(held)),
    ]))
}

#[cfg(test)]
pub(crate) fn has_test_held(dim: usize, key: [i32; 3]) -> bool {
    HELD.with_borrow(|m| m.contains_key(&home(dim, key)))
}

/// Prepare placement-time state for the cells the cart's blocks are planned for (as
/// [`expect_back`]). Other saved state is applied only after the caller has confirmed placement.
pub(crate) fn expect_cart_held(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    tag: Option<&Tag>,
    place: impl Fn([i32; 3]) -> [i32; 3],
    planned: impl Fn([i32; 3]) -> bool,
) {
    storage_from_nbt(lv, key, tag);
    stage_held(lv, key, &place, &planned);
}

/// World drops from carried non-storage block entities, returned to the cart teardown to check.
pub(crate) fn release_cart_held(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    place: impl Fn([i32; 3]) -> [i32; 3],
    placed: impl Fn([i32; 3]) -> bool,
) -> Vec<([i32; 3], ItemStack)> {
    let Some(list) = HELD.with_borrow_mut(|m| m.remove(&home(lv.dim, key))) else {
        return Vec::new();
    };
    held_list_drops(lv, list, place, placed, Back::Landed)
}

/// Whether the block entity at `pos` is one of Create's (its state the engine's, its stacks
/// its declared slots), or that of a block acting as one of Create's, not another's whose saved
/// data rides.
fn create_entity(lv: &ServerLevel<'_>, e: crate::platform::BlockEntityRef) -> bool {
    entity_kind(lv, e).is_some_and(|k| k.starts_with("create:"))
        || (crate::glue::kinetics::is_kind(e.kind(&*lv.host))
            && e.position(&*lv.host)
                .and_then(|pos| lv.create_block(pos))
                .is_some())
}

/// The kind of block entity `e` is (`minecraft:chest`).
fn entity_kind(lv: &ServerLevel<'_>, e: crate::platform::BlockEntityRef) -> Option<String> {
    e.kind(&*lv.host).map(|k| k.name(&*lv.host).to_string())
}

/// Whether the `Items` of block entity `e` ride as its slots: always for Create's own blocks, and
/// for a block acting as one of Create's only when its block entity has slots. Without them
/// nothing carries what its own data keeps under `Items`.
fn items_as_slots(lv: &ServerLevel<'_>, e: crate::platform::BlockEntityRef) -> bool {
    e.item_slot(&*lv.host, 0).is_ok()
        || !e
            .position(&*lv.host)
            .is_some_and(|pos| lv.acts_as_create(pos))
}

/// Reads a Create block entity's own carried data and slots, without changing it.
fn read_create_entity(
    lv: &ServerLevel<'_>,
    e: crate::platform::BlockEntityRef,
    out: &mut BlockData,
) {
    if let Some(data) = e.data(&*lv.host) {
        let items_as_slots = items_as_slots(lv, e);
        let own: Compound = data
            .iter()
            .filter(|(k, _)| !derived_key(out.block, &k.to_string_lossy(), items_as_slots))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        out.own = (!own.is_empty()).then_some(own);
    }
    let mut slots = Vec::new();
    loop {
        slots.push(match e.item_slot(&*lv.host, slots.len() as u32) {
            Ok(s) => s,
            // An item the game doesn't know can't ride, but those after it do.
            Err(crate::platform::BlockEntityItemError::StackRejected(_)) => None,
            Err(_) => break,
        });
    }
    if slots.iter().any(Option::is_some) {
        out.slots = slots;
    }
}

/// What a storage block's own block entity keeps and shows while it rides: a chest's or a
/// barrel's saved data without the items the storage take keeps (`prepareBlockEntityData`'s item
/// filter), and the type its renderer is found by; a toolbox's id, name and compartments
/// (`ToolboxBlockEntity.write`); which vault a vault's block is of.
fn take_shown_data(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> Option<BlockData> {
    let e = lv.host.block_entity(lv.level, pos)?;
    if create_entity(lv, e) {
        return toolbox_data(lv, pos).or_else(|| vault_data(lv, pos));
    }
    let mut data = e.data(&*lv.host).unwrap_or_default();
    data.remove(&"Items".into());
    Some(BlockData {
        data: Some(data),
        entity_kind: entity_kind(lv, e),
        ..BlockData::default()
    })
}

/// Which vault the block at `pos` is of.
fn vault_data(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<BlockData> {
    lv.create_block(pos).filter(|b| *b == Block::ItemVault)?;
    let at = with_world(|w| w.dims[lv.dim].vaults.controller_of(pos)).flatten()?;
    Some(BlockData {
        vault: Some(at),
        ..BlockData::default()
    })
}

/// What the block entity of the toolbox at `pos` keeps besides its items.
fn toolbox_data(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<BlockData> {
    let block = lv
        .create_block(pos)
        .filter(|b| create_engine::dye::is_toolbox(*b))?;
    let mut out = BlockData {
        block: Some(block),
        ..BlockData::default()
    };
    read_create_entity(lv, lv.host.block_entity(lv.level, pos)?, &mut out);
    out.slots.clear();
    (!out.is_empty()).then_some(out)
}

/// Each subsystem is told which world positions a structure at `origin` is about to take
/// (`offsets` from it), before any is taken.
fn begin_carry(
    lv: &mut ServerLevel<'_>,
    origin: [i32; 3],
    offsets: impl Iterator<Item = [i32; 3]>,
) {
    let positions: HashSet<[i32; 3]> = offsets.map(|o| add(origin, o)).collect();
    for s in super::super::SUBSYSTEMS {
        s.carry_begin(lv, &positions);
    }
}

/// What the block entity at `pos` held, taken out of it and the engine's tables before its
/// block leaves (so nothing drops as it goes): its item slots or saved data, a deployer's
/// state, a tank's part of its tank (the tank block itself is recorded in `taken_parts`). None
/// when it held nothing.
fn take_block_data(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    taken_parts: &mut TakenParts,
) -> Option<BlockData> {
    let dim = lv.dim;
    let mut out = BlockData::default();
    let block = lv.create_block(pos);
    if matches!(block, Some(Block::ItemVault | Block::FluidTank))
        && let Some(kind) = lv.block_state(pos).and_then(states::alias_kind)
        && lv
            .host
            .block_entity(lv.level, pos)
            .and_then(|entity| entity.kind(&*lv.host))
            != Some(kind)
    {
        return None;
    }
    match block {
        Some(Block::Deployer) => {
            out.deployer = with_world(|w| w.dims[dim].deployers.remove(&pos)).flatten();
        }
        Some(Block::FluidTank) => {
            if let Some((part, tank)) = with_world(|w| w.dims[dim].tanks.take(pos)).flatten() {
                taken_parts.insert(pos, part);
                out.tank = tank;
            }
        }
        Some(Block::CreativeFluidTank) => {
            out.vault = with_world(|w| w.dims[dim].creative_tanks.controller(pos)).flatten();
        }
        Some(Block::Belt) => {
            out.staged_belt_length = with_world(|w| w.staged_belt_length(dim, pos)).flatten();
        }
        _ => {}
    }
    if let Some(b) = block {
        // `getBlockEntityNBT`: what each subsystem keeps for it, taken from its tables.
        let mut engine = Compound::new();
        for s in super::super::SUBSYSTEMS {
            s.carry_out(lv, pos, b, &mut engine);
        }
        out.block = Some(b);
        if !engine.is_empty() {
            // Its column is saved again without it.
            mark_pos_unsaved(dim, pos);
            out.engine = Some(engine);
        }
    }
    if let Some(e) = lv.host.block_entity(lv.level, pos) {
        if create_entity(lv, e) {
            read_create_entity(lv, e, &mut out);
            // Stacks left in the block entity are not carried as well.
            if !out.slots.is_empty()
                && lv
                    .host
                    .transaction(|host, tx| {
                        for (i, _) in out.slots.iter().enumerate().filter(|(_, s)| s.is_some()) {
                            e.set_item_slot(host, tx, i as u32, None).map_err(|_| ())?;
                        }
                        Ok::<(), ()>(())
                    })
                    .is_err()
            {
                out.slots.clear();
            }
        } else if block.is_none() {
            let state = lv.block_state(pos);
            let raw = e.data(&*lv.host);
            let mut data = raw.clone().unwrap_or_default();
            // Read the registered block's `FLUIDS` tanks before the block entity's data is
            // cleared (the game's capability reads that data); the saved `fluids` list stays in
            // `data` and is restored with `replace_data` at landing.
            let mounted = state
                .filter(|s| super::mounted_fluids::is_mounted_fluid_state(&*lv.host, *s))
                .and_then(|_| super::mounted_fluids::take_mounted(lv, pos, &mut data));
            out.entity_kind = entity_kind(lv, e);
            if raw.is_some() || mounted.is_some() {
                // Emptied, so its block leaving spills nothing (`removeBlocksFromWorld` clears
                // containers first).
                let _ = e.replace_data(&mut *lv.host, Compound::new());
                out.data = Some(data);
            }
            out.mounted = mounted;
            // Another mod's edge point: which way its pick points, as for Create's observers.
            if let Some(own) = &raw
                && state.is_some_and(|s| crate::glue::trains::points::is_point_state(&*lv.host, s))
            {
                let mut engine = Compound::new();
                crate::glue::trains::tracks::carry_addon_pick(dim, pos, own, &mut engine);
                out.engine = (!engine.is_empty()).then_some(engine);
            }
        }
    } else if let Some(slots) = take_pot(lv, pos) {
        out.slots = slots;
    }
    if let Some(state) = lv.block_state(pos)
        && super::addon::of(&*lv.host, state).items.is_some()
    {
        out.items_of = Some(state.block().name(&*lv.host).to_string());
    }
    // A pulley's rest is read anew where it lands, and the others are storage with nothing in
    // them too, so they go along even with nothing saved.
    if matches!(
        block,
        Some(Block::RopePulley | Block::Depot | Block::CreativeCrate | Block::CreativeFluidTank)
    ) {
        out.own.get_or_insert_default();
    }
    (!out.is_empty()).then_some(out)
}

/// What contraption `key`'s deployers and tanks held waits for their blocks to be put back,
/// each at `place(offset)` (`addBlocksToWorld` places a block with its block entity's data):
/// a deployer placed there takes its state, a tank its part of its tank, which forms nothing
/// new. Called before the blocks go back; it only stages, so a refused placement changes
/// nothing already there. What the engine kept for the other blocks and the belts' items wait
/// for the blocks written ([`release_held`]).
pub(crate) fn expect_back(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    place: impl Fn([i32; 3]) -> [i32; 3],
    planned: impl Fn([i32; 3]) -> bool,
) {
    stage_held(lv, key, &place, &planned);
}

/// What the engine kept for each block goes to the subsystems (`Subsystem::carry_in`), into the
/// live entries of a cell written back (`placed`) and still holding that Create block. Returns
/// the stacks of those that don't, and where they drop.
fn restore_engine_data(
    lv: &mut ServerLevel<'_>,
    list: &[([i32; 3], BlockData)],
    place: impl Fn([i32; 3]) -> [i32; 3],
    turn: create_engine::contraption::Transform,
    placed: impl Fn([i32; 3]) -> bool,
) -> Vec<([i32; 3], ItemStack)> {
    let dim = lv.dim;
    let mut drops = Vec::new();
    for (o, data) in list {
        let p = place(*o);
        let (Some(engine), Some(b)) = (&data.engine, data.block) else {
            continue;
        };
        if placed(p) && lv.create_block(p) == Some(b) {
            for s in super::super::SUBSYSTEMS {
                s.carry_in(lv, p, b, engine, turn);
            }
            mark_pos_unsaved(dim, p);
        } else {
            for s in super::super::SUBSYSTEMS {
                drops.extend(s.carry_drops(lv, engine).into_iter().map(|i| (p, i)));
                s.carry_lost(engine);
            }
            if b == Block::Clipboard {
                let clipboard = crate::glue::decor::unlanded_clipboard(lv, p, engine, data.staged);
                drops.extend(clipboard.map(|i| (p, i)));
            }
        }
    }
    drops
}

/// Tank blocks put back in an earlier tick whose notice did not take what they held: a tank
/// block there takes it now, any other cell forgets it (`Tanks::settle_arriving`).
pub(super) fn settle_arriving_tanks(lv: &mut ServerLevel<'_>) {
    let (dim, now) = (lv.dim, lv.game_time());
    let stale: Vec<[i32; 3]> = with_world(|w| {
        w.dims[dim]
            .tanks
            .arriving
            .iter()
            .filter(|(_, a)| a.at < now)
            .map(|(p, _)| *p)
            .collect()
    })
    .unwrap_or_default();
    if stale.is_empty() {
        return;
    }
    let tanks: HashSet<[i32; 3]> = stale
        .into_iter()
        .filter(|&p| lv.create_block(p) == Some(Block::FluidTank))
        .collect();
    with_world(|w| {
        w.dims[dim]
            .tanks
            .settle_arriving(now, |p| tanks.contains(&p))
    });
}

fn stage_held(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    place: impl Fn([i32; 3]) -> [i32; 3],
    free: impl Fn([i32; 3]) -> bool,
) {
    use create_engine::tank;
    let (dim, now) = (lv.dim, lv.game_time());
    // Only what staging reads is copied out: each offset, the deployer or the clipboard of a free
    // cell, the tank.
    let Some(list) = HELD.with_borrow_mut(|m| {
        let list = m.get_mut(&home(dim, key))?;
        Some(
            list.iter_mut()
                .map(|(o, data)| {
                    data.staged = free(place(*o));
                    let deployer = data.deployer.clone().filter(|_| data.staged);
                    let clipboard = data.block == Some(Block::Clipboard) && data.staged;
                    let clipboard = data.engine.clone().filter(|_| clipboard);
                    (*o, deployer, clipboard, data.tank)
                })
                .collect::<Vec<_>>(),
        )
    }) else {
        return;
    };
    for (o, _, clipboard, _) in &list {
        if let Some(engine) = clipboard {
            crate::glue::decor::stage_clipboard(lv, place(*o), engine);
        }
    }
    with_world(|w| {
        let d = &mut w.dims[dim];
        for (o, deployer, _, tank) in list {
            let at = place(o);
            if let Some(mut dp) = deployer {
                dp.breaking = None;
                d.deployer_saved_insert(at, dp);
            }
            if let Some(m) = tank {
                let cells: Vec<_> = tank::blocks(o, m.width, m.height).map(&place).collect();
                let cells = d.tanks.whole_again(&cells, &free);
                d.tanks
                    .expect(tank::restore_mounted(d.tanks.a_block, m, at, cells), now);
            }
        }
    });
}

/// What contraption `key`'s other block entities held, back in theirs now at `place(offset)`: its
/// belts landed as the blocks they were ([`crate::glue::logistics::carried::land_belts`]), the
/// engine's state for each block written (`placed`), slots into a Create block entity's
/// slots, saved data loaded into another's; a deployer's stack, or slots with nowhere to go
/// (or no block of theirs written), drop there.
fn release_held(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    place: impl Fn([i32; 3]) -> [i32; 3],
    placed: impl Fn([i32; 3]) -> bool,
) {
    if let Some(list) = HELD.with_borrow_mut(|m| m.remove(&home(lv.dim, key))) {
        release_held_list(lv, list, place, placed, Back::Landed);
    }
}

/// [`release_held`] for a list already taken out of [`HELD`]: what its entries held back at
/// `place(offset)`, with what has nowhere to go dropped there.
fn release_held_list(
    lv: &mut ServerLevel<'_>,
    list: Vec<([i32; 3], BlockData)>,
    place: impl Fn([i32; 3]) -> [i32; 3],
    placed: impl Fn([i32; 3]) -> bool,
    back: Back,
) {
    for (pos, stack) in held_list_drops(lv, list, place, placed, back) {
        lv.drop_stack(center(pos), [0.0; 3], stack, 10);
    }
}

/// What the held-data release reads and writes of the world, so its loop runs as it is. The
/// block entity at a position is looked up once and passed on as an [`Entity`](Self::Entity).
trait HeldRelease<T> {
    /// A block entity found in the world.
    type Entity: Copy;
    /// The deployer that waited for its block at `p`, taken with what else waited there: the
    /// tank parts staged at `tank_cells`. A deployer or tank block written there whose change
    /// notice is still to come keeps what waits for it.
    fn staged_held(
        &mut self,
        p: [i32; 3],
        tank_cells: &[[i32; 3]],
    ) -> Option<create_engine::deployer::Deployer>;
    /// A stack a deployer held, with its wear and components.
    fn deployer_stack(&self, stack: &create_engine::deployer::Stack) -> Option<T>;
    /// The stacks in the saved data `own` of one of Create's block entities that are in no slot
    /// of it.
    fn own_stacks(&self, own: &Compound) -> Vec<T>;
    /// The block entity at `p`.
    fn block_entity(&self, p: [i32; 3]) -> Option<Self::Entity>;
    /// Whether `entity` is one of Create's.
    fn is_create_entity(&self, entity: Self::Entity) -> bool;
    /// The kind of block entity `entity` is.
    fn entity_kind(&self, entity: Self::Entity) -> Option<String>;
    /// Loads `saved` into the vanilla block entity `entity`; whether it took it.
    fn replace_data(&mut self, entity: Self::Entity, saved: &Compound) -> bool;
    /// Streams each stack in the `Items` of `saved` into `push`, and the filter item in an addon's
    /// slot on a block entity of type `kind`.
    fn push_items_of(&self, kind: Option<&str>, saved: &Compound, push: impl FnMut(T));
    /// The Create block at `p`.
    fn create_block(&self, p: [i32; 3]) -> Option<Block>;
    /// Merges `own` into `entity`, the block entity of the `block` at `p`, and reads it as it
    /// loads.
    fn merge_own(&mut self, p: [i32; 3], entity: Self::Entity, block: Block, own: &Compound);
    /// Puts the stack a decorated pot held into the one at `p`; what it refused.
    fn restore_pot(&mut self, p: [i32; 3], slots: Vec<Option<T>>) -> Vec<T>;
    /// Writes `slots` into the slots of `entity`; the stacks it refused.
    fn restore_slots(&mut self, entity: Self::Entity, slots: Vec<Option<T>>) -> Vec<T>;
}

/// [`HeldRelease`] on the server level.
struct ServerHeld<'a, 'b>(&'a mut ServerLevel<'b>, Back);

impl HeldRelease<ItemStack> for ServerHeld<'_, '_> {
    type Entity = crate::platform::BlockEntityRef;

    fn staged_held(
        &mut self,
        p: [i32; 3],
        tank_cells: &[[i32; 3]],
    ) -> Option<create_engine::deployer::Deployer> {
        let dim = self.0.dim;
        // A block written back whose change notice is still to come (it follows the level
        // tick) takes what waited for it then, as `read` takes `deferredInventoryList`.
        let waiting = |b: Block, c: [i32; 3]| self.0.create_block(c) == Some(b);
        let tanks: Vec<bool> = tank_cells
            .iter()
            .map(|&c| waiting(Block::FluidTank, c))
            .collect();
        let deployer = waiting(Block::Deployer, p);
        with_world(|w| {
            let d = &mut w.dims[dim];
            for (cell, tank) in tank_cells.iter().zip(tanks) {
                if !tank || d.tanks.parts.contains_key(cell) {
                    d.tanks.arriving.remove(cell);
                }
            }
            if deployer && !d.deployers.contains_key(&p) {
                return None;
            }
            d.deployer_saved_remove(p)
        })
        .flatten()
    }

    fn deployer_stack(&self, stack: &create_engine::deployer::Stack) -> Option<ItemStack> {
        crate::glue::processing::deployer_item_stack(stack, |id, n| {
            crate::glue::processing::stacks::stack(&*self.0.host, id, n)
        })
    }

    fn own_stacks(&self, own: &Compound) -> Vec<ItemStack> {
        crate::glue::processing::waiting_at_spout(&*self.0.host, own)
    }

    fn block_entity(&self, p: [i32; 3]) -> Option<crate::platform::BlockEntityRef> {
        self.0.host.block_entity(self.0.level, p)
    }

    fn is_create_entity(&self, entity: crate::platform::BlockEntityRef) -> bool {
        create_entity(&*self.0, entity)
    }

    fn entity_kind(&self, entity: crate::platform::BlockEntityRef) -> Option<String> {
        entity_kind(&*self.0, entity)
    }

    fn replace_data(&mut self, entity: crate::platform::BlockEntityRef, saved: &Compound) -> bool {
        let mut saved = saved.clone();
        // Create sets the block down without what `NBTProcessors.process` keeps off it.
        if self.1 == Back::Landed
            && let Some(kind) = self.entity_kind(entity)
            && let Some(state) =
                (entity.position(&*self.0.host)).and_then(|pos| self.0.block_state(pos))
        {
            match saved_data::process_landed(&*self.0.host, state.block(), &kind, saved) {
                Some(processed) => saved = processed,
                None => return true,
            }
        }
        // Another mod's part is moved as Create's are (`KineticBlockEntity.wasMoved`).
        if entity
            .kind(&*self.0.host)
            .is_some_and(|kind| crate::glue::addon_parts::has_type(&kind))
        {
            saved.retain(|k, _| !crate::glue::kinetics::network_key(&k.to_string_lossy()));
        }
        let done = entity.replace_data(&mut *self.0.host, saved) == Ok(true);
        // Another mod's part or edge point, placed before its data came back, is asked again
        // with it.
        if done && let Some(pos) = entity.position(&*self.0.host) {
            crate::glue::addon_parts::data_replaced(&*self.0.host, self.0.level, pos);
            crate::glue::trains::points::data_replaced(&*self.0.host, self.0.level, pos);
        }
        done
    }

    fn push_items_of(&self, kind: Option<&str>, saved: &Compound, mut push: impl FnMut(ItemStack)) {
        if let Some(filter) = kind.and_then(|kind| {
            crate::glue::interaction::addon_filters::unlanded_filter(&*self.0.host, kind, saved)
        }) {
            push(filter);
        }
        let Some(Tag::List(items)) = saved.get(&"Items".into()) else {
            return;
        };
        for item in items {
            let Tag::Compound(item) = item else {
                continue;
            };
            if let Some(stack) = ItemStack::from_nbt(&*self.0.host, item) {
                push(stack);
            }
        }
    }

    fn create_block(&self, p: [i32; 3]) -> Option<Block> {
        self.0.create_block(p)
    }

    fn merge_own(
        &mut self,
        p: [i32; 3],
        entity: crate::platform::BlockEntityRef,
        block: Block,
        own: &Compound,
    ) {
        let lv = &mut *self.0;
        // What a structure saved before a key stopped being carried still holds it.
        let items_as_slots = items_as_slots(lv, entity);
        let own: Compound = own
            .iter()
            .filter(|(k, _)| !derived_key(Some(block), &k.to_string_lossy(), items_as_slots))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        crate::glue::fluids::landed(lv.dim, p, &own);
        let _ = entity.merge_data(&mut *lv.host, own);
        // What a block entity reads from its own data as it loads (`read`).
        if block == Block::SequencedGearshift {
            super::super::sequencer::loaded(&*lv.host, lv.dim, p, entity);
        }
        // One turned over lost its rope; one an older version picked up left it where it was.
        if block == Block::RopePulley {
            let hangs = super::lifts::hanging_rope(lv, p);
            super::draw::set_pulley_rest(lv, p, hangs);
        }
    }

    fn restore_pot(&mut self, p: [i32; 3], slots: Slots) -> Vec<ItemStack> {
        put_pot(&mut *self.0, p, slots)
    }

    fn restore_slots(
        &mut self,
        entity: crate::platform::BlockEntityRef,
        slots: Vec<Option<ItemStack>>,
    ) -> Vec<ItemStack> {
        put_slots(&mut *self.0, entity, slots.len(), slots)
    }
}

/// How a list of held data goes back: to the cells a landing wrote
/// (`Contraption.addBlocksToWorld`), or to blocks that refused to leave with an assembly and
/// stand as they were.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Back {
    Landed,
    Standing,
}

/// The one restore pipeline for a taken list of held data: the engine's state, the belts, then
/// the held data itself. Returns the stacks to drop and where.
fn held_list_drops(
    lv: &mut ServerLevel<'_>,
    mut list: Vec<([i32; 3], BlockData)>,
    place: impl Fn([i32; 3]) -> [i32; 3],
    placed: impl Fn([i32; 3]) -> bool,
    back: Back,
) -> Vec<([i32; 3], ItemStack)> {
    let turn = create_engine::contraption::Transform::from_place(&place);
    if turn.turns() {
        for (o, d) in &mut list {
            if let (Some(Block::TrackSignal | Block::TrackObserver), Some(own)) =
                (d.block, &mut d.own)
            {
                crate::glue::trains::tracks::turn_pick(own, d.engine.as_ref(), turn);
            } else if let (None, Some(data)) = (d.block, &mut d.data)
                && lv
                    .block_state(place(*o))
                    .is_some_and(|s| crate::glue::trains::points::is_point_state(&*lv.host, s))
            {
                // Another mod's edge point landed: Create turns its pick, which the addon has
                // no hook for.
                crate::glue::trains::tracks::turn_pick(data, d.engine.as_ref(), turn);
            }
        }
    }
    let mut drops = restore_engine_data(lv, &list, &place, turn, &placed);
    let belts: Vec<crate::glue::logistics::carried::CarriedBelt<'_>> = list
        .iter()
        .filter(|(_, d)| d.block == Some(Block::Belt))
        .filter_map(|(o, d)| {
            Some(crate::glue::logistics::carried::CarriedBelt {
                at: place(*o),
                engine: d.engine.as_ref()?,
            })
        })
        .collect();
    drops.extend(match back {
        Back::Landed => crate::glue::logistics::carried::land_belts(lv, &belts, turn, &placed),
        Back::Standing => crate::glue::logistics::carried::dropped_belt_items(lv, &belts, turn),
    });
    drops.extend(release_held_data(
        &mut ServerHeld(lv, back),
        list,
        place,
        placed,
    ));
    drops
}

/// The release of what block entities held, each entry `o` at `place(o)`. A deployer's hand
/// left behind drops: what still waited for a cell no deployer was written to when staged by
/// [`expect_back`] or [`expect_cart_held`], else what it carried. A vanilla block entity's saved data loads back
/// into a non-Create block entity of the kind it came from where a block was written
/// (`placed`) and takes it, else its `Items` drop (a block entity of another kind there, as a
/// chest replaced by a furnace as the contraption landed, never has its data replaced). A
/// Create block's own data and slots only go back into a cell written back as
/// the same Create block (`placed` and the Create block it was, turned maybe): its own data
/// into the block entity there, its slots into it too when it is a Create block entity, else
/// they drop. A cell not written is never restored into: a block
/// already there (even one holding an identical stack, where a slot write answers `Ok(false)`)
/// would swallow the carried stacks (`Contraption.addBlocksToWorld` drops what it cannot
/// place, `Contraption.java:1130-1141`). Looks up each entry's block entity once, and not at
/// all for a cell not written. Returns the stacks to drop and where.
fn release_held_data<T>(
    world: &mut impl HeldRelease<T>,
    list: Vec<([i32; 3], BlockData<T>)>,
    place: impl Fn([i32; 3]) -> [i32; 3],
    placed: impl Fn([i32; 3]) -> bool,
) -> Vec<([i32; 3], T)> {
    let mut drops = Vec::new();
    for (o, data) in list {
        let p = place(o);
        // A deployer or tank that didn't go back leaves what waited for it.
        let held = if data.staged {
            let cells: Vec<[i32; 3]> = data
                .tank
                .iter()
                .flat_map(|m| create_engine::tank::blocks(o, m.width, m.height))
                .map(&place)
                .collect();
            world.staged_held(p, &cells)
        } else {
            data.deployer
        };
        if let Some(d) = held {
            let all = create_engine::deployer::discarded(&d, Vec::new());
            drops.extend(
                all.iter()
                    .filter_map(|s| Some((p, world.deployer_stack(s)?))),
            );
        }
        let was_placed = placed(p);
        // The one lookup of this entry's block entity, only where a block was written.
        let entity = was_placed.then(|| world.block_entity(p)).flatten();
        if let Some(saved) = data.data {
            let restored = entity
                .filter(|e| !world.is_create_entity(*e))
                .filter(|e| {
                    data.entity_kind
                        .as_ref()
                        .is_none_or(|kind| world.entity_kind(*e).as_ref() == Some(kind))
                })
                .is_some_and(|e| world.replace_data(e, &saved));
            if !restored {
                let kind = data.entity_kind.as_deref();
                world.push_items_of(kind, &saved, |stack| drops.push((p, stack)));
            }
            continue;
        }
        // The same Create block back (turned, maybe): its data and what the engine kept for it
        // (`loadWithComponents`, `transform`).
        let back = was_placed
            .then_some(data.block)
            .flatten()
            .filter(|&b| world.create_block(p) == Some(b));
        if let (Some(own), Some(block), Some(e)) = (&data.own, back, entity) {
            world.merge_own(p, e, block, own);
        } else if let Some(own) = &data.own {
            drops.extend(world.own_stacks(own).into_iter().map(|stack| (p, stack)));
        }
        if data.slots.is_empty() {
            continue;
        }
        // Only into a Create block entity of the block written back as the same Create block:
        // carried slots of an unplaced position, of another kind of block there, or over an
        // entity that is no Create one, drop.
        let left = if let Some(e) = entity.filter(|e| back.is_some() && world.is_create_entity(*e))
        {
            world.restore_slots(e, data.slots)
        } else if was_placed && data.block.is_none() {
            world.restore_pot(p, data.slots)
        } else {
            data.slots.into_iter().flatten().collect()
        };
        drops.extend(left.into_iter().map(|stack| (p, stack)));
    }
    drops
}

/// What the storage release reads and writes of the world, so its loop runs as it is.
trait StorageRelease<T> {
    /// A storage block found in the world, resolved once.
    type Target;
    /// The storage block at `p` a contraption carries.
    fn storage_target(&mut self, p: [i32; 3]) -> Option<Self::Target>;
    /// Writes `stored` into the storage block `target`; the stacks it refused.
    fn restore_storage(&mut self, target: Self::Target, stored: Vec<Option<T>>) -> Vec<T>;
    /// Drops `stack` at `p`.
    fn drop_stack(&mut self, p: [i32; 3], stack: T);
}

/// [`StorageRelease`] on the server level.
struct ServerStorage<'a, 'b>(&'a mut ServerLevel<'b>);

impl StorageRelease<ItemStack> for ServerStorage<'_, '_> {
    type Target = StorageTarget;

    fn storage_target(&mut self, p: [i32; 3]) -> Option<StorageTarget> {
        storage_at(&mut *self.0, p)
    }

    fn restore_storage(&mut self, target: StorageTarget, stored: Slots) -> Vec<ItemStack> {
        restore_storage_to(&mut *self.0, target, stored)
    }

    fn drop_stack(&mut self, p: [i32; 3], stack: ItemStack) {
        self.0.drop_stack(center(p), [0.0; 3], stack, 10);
    }
}

/// The items contraption `key` carried back into its storage blocks, each now at `place(offset)`
/// (dropped there when no storage block took its place, or `placed` says none was written).
pub(crate) fn release_storage(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    place: impl Fn([i32; 3]) -> [i32; 3],
    placed: impl Fn([i32; 3]) -> bool,
) {
    settle(lv.dim, key);
    release_held(lv, key, &place, &placed);
    let stored = STORAGE
        .with_borrow_mut(|m| m.remove(&home(lv.dim, key)))
        .unwrap_or_default();
    release_stored(&mut ServerStorage(lv), slots_of(stored), &place, placed);
    super::cabins::land(lv, key, place);
}

/// Each block's offset and its bare slots.
fn slots_of(stored: Mounted) -> Vec<([i32; 3], Slots)> {
    stored.into_iter().map(|(o, s)| (o, s.slots)).collect()
}

/// Splits or drops any carried multiblock fluid tank in `list` whose footprint contains a
/// cell that refused removal, using `tank::restore_mounted_with_remainder` over the cells
/// that left the world (`cleared_blocks`, offsets from `origin`) so they keep up to one
/// cell's capacity each (or nothing when the controller refused). Cells in neither
/// `refused` nor `cleared_blocks` were never gathered and count for neither. Returns the
/// standing blocks and the fluid not assigned to the moving blocks, for
/// `Tanks::restore_refused`.
fn prune_held_tanks<T>(
    list: &mut Vec<([i32; 3], BlockData<T>)>,
    origin: [i32; 3],
    cleared_blocks: &HashSet<[i32; 3]>,
    refused: &HashSet<[i32; 3]>,
) -> Vec<StandingTank> {
    use create_engine::tank;
    let mut added = Vec::new();
    let mut standing = Vec::new();
    for (o, data) in list.iter_mut() {
        let Some(m) = data.tank else {
            continue;
        };
        let left: Vec<[i32; 3]> = tank::blocks(*o, m.width, m.height)
            .filter(|&cell| refused.contains(&add(origin, cell)))
            .collect();
        if left.is_empty() {
            continue;
        }
        let cleared: Vec<[i32; 3]> = tank::blocks(*o, m.width, m.height)
            .filter(|cell| cleared_blocks.contains(cell))
            .collect();
        let whole = cleared.is_empty();
        let tank::MountedSplit { parts, remaining } = tank::restore_mounted_with_remainder(
            tank::block_capacity(&config::rules()),
            m,
            *o,
            cleared,
        );
        let left_world = left.into_iter().map(|cell| add(origin, cell)).collect();
        standing.push(StandingTank {
            multi: m,
            controller: add(origin, *o),
            whole,
            remaining,
            refused: left_world,
        });
        data.tank = None;
        for (cell, part) in parts {
            let Some(part) = part else {
                continue;
            };
            if cell == *o {
                data.tank = Some(part);
            } else {
                added.push((cell, part));
            }
        }
    }
    if !added.is_empty() {
        let mut index: HashMap<[i32; 3], usize> =
            list.iter().enumerate().map(|(i, (o, _))| (*o, i)).collect();
        for (cell, part) in added {
            if let Some(&i) = index.get(&cell) {
                list[i].1.tank = Some(part);
            } else {
                index.insert(cell, list.len());
                list.push((
                    cell,
                    BlockData {
                        tank: Some(part),
                        ..Default::default()
                    },
                ));
            }
        }
    }
    standing
}

/// A carried tank that stays standing: the original tank, its world controller, whether it
/// stayed whole, its unassigned fluid, and the world positions of the blocks that stayed.
struct StandingTank {
    multi: create_engine::tank::Multi,
    controller: [i32; 3],
    whole: bool,
    remaining: create_engine::tank::Tank,
    refused: Vec<[i32; 3]>,
}

/// Take the cargo of cells that refused removal, in its original order.
fn take_refused<T>(
    list: &mut Vec<([i32; 3], T)>,
    origin: [i32; 3],
    refused: &HashSet<[i32; 3]>,
) -> Vec<([i32; 3], T)> {
    list.extract_if(.., |(o, _)| refused.contains(&add(origin, *o)))
        .collect()
}

/// Give the items of storage blocks that refused removal back to them, out of `stored`
/// (offsets from `origin`), which keeps only the cleared cells' items.
pub(crate) fn return_refused_stored(
    lv: &mut ServerLevel<'_>,
    origin: [i32; 3],
    refused: &HashSet<[i32; 3]>,
    stored: &mut Mounted,
) {
    let back = take_refused(stored, origin, refused);
    if !back.is_empty() {
        release_stored(
            &mut ServerStorage(lv),
            slots_of(back),
            |o| add(origin, o),
            |_| true,
        );
    }
}

/// What a contraption took from the standing blocks that refused removal as it assembled: their
/// contraption controls' settings and their rollers' (`carry_extras`, `carry`).
#[derive(Default)]
pub(crate) struct RefusedSettings {
    pub(super) controls: Vec<([i32; 3], actors::Controls)>,
    pub(super) rollers: Vec<([i32; 3], RollerSettings)>,
}

/// Put back the settings the standing blocks that refused removal lost to the contraption, as
/// they were: nothing moved, so a control keeps its `disabled` flag.
pub(crate) fn return_refused_settings(lv: &mut ServerLevel<'_>, settings: RefusedSettings) {
    for (p, c) in settings.controls {
        put_controls(lv, p, c);
    }
    for (p, v) in settings.rollers {
        put_roller(lv, p, v);
    }
}

/// Give cargo back to the standing blocks that refused removal. Only cleared cells keep
/// their cargo on the contraption; `blocks` are those cells (offsets from `origin`), what
/// remains of the contraption's blocks once `refused` is dropped from them.
pub(crate) fn return_refused_cargo(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    origin: [i32; 3],
    blocks: &[([i32; 3], u32)],
    taken_parts: &TakenParts,
    refused: &HashSet<[i32; 3]>,
) {
    if refused.is_empty() {
        return;
    }
    let dim = lv.dim;
    settle(dim, key);
    with_world(|w| {
        for &p in refused {
            w.cancel_belt_quiet(dim, p);
        }
    });
    let place = |o| add(origin, o);
    let cleared: HashSet<[i32; 3]> = blocks.iter().map(|(o, _)| *o).collect();
    let (standing, mut refused_held) = HELD
        .with_borrow_mut(|m| {
            let list = m.get_mut(&home(dim, key))?;
            let standing = prune_held_tanks(list, origin, &cleared, refused);
            let out = take_refused(list, origin, refused);
            list.retain(|(_, d)| !d.is_empty());
            if list.is_empty() {
                m.remove(&home(dim, key));
            }
            Some((standing, out))
        })
        .unwrap_or_default();
    // The tank blocks that stayed are live tank blocks again, with the fluid the contraption
    // does not keep (`take_block_data` took them out of the tables).
    with_world(|w| {
        for tank in &standing {
            w.dims[dim].tanks.restore_refused(
                tank.multi,
                tank.controller,
                tank.whole,
                tank.remaining,
                &tank.refused,
                taken_parts,
            );
        }
    });
    for p in standing.iter().flat_map(|tank| &tank.refused) {
        mark_pos_unsaved(dim, *p);
    }
    // A tank block taken without its controller stands as it was, still pointing at the
    // controller (which may be unloaded), unless the restore above already gave it back.
    for (&p, &part) in taken_parts.iter().filter(|(p, _)| refused.contains(*p)) {
        if with_world(|w| w.dims[dim].tanks.restore_part(p, part)) == Some(true) {
            mark_pos_unsaved(dim, p);
        }
    }
    refused_held.retain(|(_, d)| !d.is_empty());
    if !refused_held.is_empty() {
        for (o, data) in &mut refused_held {
            let p = place(*o);
            if let Some(dp) = data.deployer.take() {
                if lv.create_block(p) == Some(Block::Deployer) {
                    // The standing deployer keeps its hand; held-data release must not drop it.
                    with_world(|w| w.dims[dim].deployers.insert(p, dp));
                    mark_pos_unsaved(dim, p);
                } else {
                    data.deployer = Some(dp);
                }
            }
            if data.block == Some(Block::HosePulley)
                && lv.create_block(p) == Some(Block::HosePulley)
            {
                with_world(|w| w.stand_hose(dim, p));
            }
            if data.block == Some(Block::Belt)
                && let Some(engine) = data.engine.as_mut()
            {
                // The standing controller takes its items back even with its member column
                // unloaded; what its cell can no longer take, `Back::Standing` drops.
                with_world(|w| {
                    crate::glue::logistics::carried::return_standing_belt_items(
                        w,
                        dim,
                        p,
                        engine,
                        data.staged_belt_length.take(),
                        |q| lv.block(q),
                    );
                });
                mark_pos_unsaved(dim, p);
            }
        }
        release_held_list(lv, refused_held, place, |_| true, Back::Standing);
    }
    // After the data of their block entities, which has no items and empties them.
    if let Some(mut list) = STORAGE.with_borrow_mut(|m| m.remove(&home(dim, key))) {
        return_refused_stored(lv, origin, refused, &mut list);
        if !list.is_empty() {
            STORAGE.with_borrow_mut(|m| m.insert(home(dim, key), list));
        }
    }
    share_held(&*lv.host, dim, key);
}

/// Each storage block's items `o` back at `place(o)`: a fresh storage block written there
/// (`placed`) takes them, what it refuses drops; a cell not written, or written with a
/// non-storage block, never takes them, they all drop. A storage block that was already there
/// would swallow a stack identical to the one it holds (a slot write answers `Ok(false)`)
/// (`Contraption.addBlocksToWorld` drops what it cannot place, `Contraption.java:1130-1141`).
fn release_stored<T>(
    world: &mut impl StorageRelease<T>,
    stored: Vec<([i32; 3], Vec<Option<T>>)>,
    place: impl Fn([i32; 3]) -> [i32; 3],
    placed: impl Fn([i32; 3]) -> bool,
) {
    for (o, s) in stored {
        let p = place(o);
        let left: Vec<T> =
            if let Some(target) = placed(p).then(|| world.storage_target(p)).flatten() {
                world.restore_storage(target, s)
            } else {
                s.into_iter().flatten().collect()
            };
        for stack in left {
            world.drop_stack(p, stack);
        }
    }
}

/// Every stack contraption `key` carries (`MountedStorageManager.getAllItems`), copied.
pub(crate) fn storage_stacks(
    host: &mut dyn ServerHost,
    dim: usize,
    key: [i32; 3],
) -> Vec<ItemStack> {
    let mut all = own_stacks(dim, key);
    all.extend(super::mounted_items::stacks(
        host,
        &super::mounted_items::carried(dim, key),
    ));
    all
}

/// Those in its storage blocks, without the ones an addon keeps ([`super::mounted_items`]).
pub(crate) fn own_stacks(dim: usize, key: [i32; 3]) -> Vec<ItemStack> {
    STORAGE.with_borrow(|m| {
        m.get(&home(dim, key))
            .map(|list| {
                list.iter()
                    .filter(|(_, s)| s.exposed())
                    .flat_map(|(_, s)| s.iter().flatten().cloned())
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// What each fluid tank contraption `key` carries holds (`MountedStorageManager.getFluids`):
/// Create's tanks and registered tanks of the default kind, not those of a kind of their own.
pub(crate) fn storage_fluids(dim: usize, key: [i32; 3]) -> Vec<(create_engine::tank::Fluid, u32)> {
    carried_tanks(dim, key)
        .into_iter()
        .filter_map(|m| {
            let view = m.mounted();
            view.reached(create_engine::mounted_fluids::DEFAULT_KIND)
                .then_some((view.tank.fluid?, view.tank.amount))
        })
        .collect()
}

/// What contraptions no longer kept (`keep(key)` false) carried is forgotten: their mounted
/// storage and the other block entities' data ([`HELD`]) alike.
pub(crate) fn retain_storage(dim: usize, keep: impl Fn([i32; 3]) -> bool) {
    // A train's carriage has no level of its own: it is kept or forgotten by `keep` alone.
    STORAGE.with_borrow_mut(|m| m.retain(|(d, k), _| d.is_some_and(|d| d != dim) || keep(*k)));
    HELD.with_borrow_mut(|m| m.retain(|(d, k), _| d.is_some_and(|d| d != dim) || keep(*k)));
    DIRTY.with_borrow_mut(|m| m.retain(|(d, k), _| d.is_some_and(|d| d != dim) || keep(*k)));
}

/// A carried tank of contraption `key` changed (`SyncedMountedStorage.onChange`), or another
/// of its block entities' data a click changed.
pub(crate) fn mark_dirty(dim: usize, key: [i32; 3]) {
    let serial = DIRTY_SERIAL.get() + 1;
    DIRTY_SERIAL.set(serial);
    DIRTY.with_borrow_mut(|m| m.insert(home(dim, key), serial));
}

/// `mark_dirty`, and the structure is saved with what its tanks (or a carriage's other block
/// entities) hold now.
pub(crate) fn tanks_changed(dim: usize, key: [i32; 3]) {
    mark_dirty(dim, key);
    contents_changed(dim, key);
}

/// Contraption `key` is saved with what it carries now. A cart's is lent by its rider, which
/// takes it back and saves it.
fn contents_changed(dim: usize, key: [i32; 3]) {
    if crate::glue::trains::is_cart_key(key) {
        return;
    }
    if let Some(source) = super::carried::Source::of(dim, key) {
        super::carried::mark_unsaved(source);
    }
}

/// When contraption `key`'s carried tanks last changed, 0 if they have not: compared with what
/// an entity last sent, it is `SyncedMountedStorage.isDirty` for that entity.
pub(crate) fn dirty_serial(dim: usize, key: [i32; 3]) -> u64 {
    DIRTY.with_borrow(|m| m.get(&home(dim, key)).copied().unwrap_or(0))
}

/// The clients of an anchored contraption are told what its tanks and depots hold as that changes
/// (`MountedStorageManager.tick`); a cart's or carriage's entity tells its own.
pub(super) fn show_changed(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let anchored = |(d, key): &Home| *d == Some(dim) && !crate::glue::trains::is_cart_key(*key);
    let rides = |home: &Home| HELD.with_borrow(|m| m.contains_key(home));
    let changed: Vec<Home> = DIRTY.with_borrow_mut(|m| {
        m.retain(|home, _| !anchored(home) || rides(home));
        m.keys().copied().filter(anchored).collect()
    });
    SHOWN.with_borrow_mut(|m| m.retain(|home, _| home.0 != Some(dim) || changed.contains(home)));
    for home in changed {
        let key = home.1;
        let send = SHOWN.with_borrow_mut(|m| {
            let sync = m.entry(home).or_insert_with(|| StorageSync::given(0));
            sync.tick(|| dirty_serial(dim, key))
        });
        if send {
            let at = gantry_shaft(dim, key).unwrap_or(key);
            super::draw::reshow_entities(lv, Anchor { at, key });
        }
    }
}

/// The structure keyed at `key` carries a block with `data`.
#[cfg(test)]
pub(crate) fn set_carried_data(key: [i32; 3], data: Tag) {
    let held = BlockData {
        data: Some(Compound::from([("data".into(), data)])),
        ..BlockData::default()
    };
    HELD.with_borrow_mut(|m| m.insert(home(0, key), vec![([0, 2, 0], held)]));
}

/// The structure keyed at `key` carries `block`, whose items its mod keeps (`register_mounted_items`).
#[cfg(test)]
pub(crate) fn set_carried_items(key: [i32; 3], block: &str) {
    let held = BlockData {
        items_of: Some(block.to_owned()),
        ..BlockData::default()
    };
    HELD.with_borrow_mut(|m| m.insert(home(0, key), vec![([0, 4, 0], held)]));
}

/// The structure keyed at `key` carries `tank`.
#[cfg(test)]
pub(crate) fn set_carried_tank(key: [i32; 3], tank: create_engine::tank::Multi) {
    let held = BlockData {
        tank: Some(tank),
        ..BlockData::default()
    };
    HELD.with_borrow_mut(|m| m.insert(home(0, key), vec![([0, 3, 0], held)]));
}

/// What a contraption carried, to tell whether [`storage_to_nbt`] would still say the same.
pub(crate) struct Load(Option<Mounted>, Option<Carrying>);

impl Load {
    pub(crate) fn of(dim: usize, key: [i32; 3]) -> Self {
        let home = home(dim, key);
        Self(
            STORAGE.with_borrow(|m| m.get(&home).cloned()),
            HELD.with_borrow(|m| m.get(&home).cloned()),
        )
    }

    pub(crate) fn is_still(&self, dim: usize, key: [i32; 3]) -> bool {
        let home = home(dim, key);
        STORAGE.with_borrow(|m| m.get(&home) == self.0.as_ref())
            && HELD.with_borrow(|m| m.get(&home) == self.1.as_ref())
    }
}

/// The items contraption `key` carries, as a save keeps them: each storage block's offset and
/// its slots (`ItemStack.CODEC`, `Slot`). None when it carries none.
pub(crate) fn storage_to_nbt(lv: &dyn super::Names, key: [i32; 3]) -> Option<Tag> {
    let dim = lv.dim();
    let slots_nbt = |o: &[i32; 3], slots: &[Option<ItemStack>]| {
        let items = slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let mut c = lv.item_nbt(s.as_ref()?)?;
                c.insert("Slot".into(), Tag::Int(i as i32));
                Some(Tag::Compound(c))
            })
            .collect();
        let mut c = Compound::new();
        c.insert("pos".into(), Tag::IntArray(o.to_vec()));
        c.insert("size".into(), Tag::Int(slots.len() as i32));
        c.insert("items".into(), Tag::List(items));
        c
    };
    let mut blocks: Vec<Tag> = STORAGE.with_borrow(|m| {
        m.get(&home(dim, key)).map_or_else(Vec::new, |list| {
            list.iter()
                .filter(|(_, stored)| stored.source == RidesAs::Block)
                .map(|(o, stored)| {
                    let mut c = slots_nbt(o, stored);
                    if stored.internal {
                        c.insert("internal".into(), Tag::Byte(1));
                    }
                    Tag::Compound(c)
                })
                .collect()
        })
    });
    let stored = carried_storage(dim, key);
    // Other block entities' data: marked `held`, with a deployer's and a tank's state.
    HELD.with_borrow(|m| {
        for (o, d) in m.get(&home(dim, key)).into_iter().flatten() {
            let mut c = slots_nbt(o, &held_slots(stored.as_ref(), *o, d));
            let mut held = Compound::new();
            if let Some(data) = &d.data {
                held.insert("data".into(), Tag::Compound(data.clone()));
            }
            if let Some(kind) = &d.entity_kind {
                held.insert("kind".into(), Tag::String(kind.as_str().into()));
            }
            if let Some(b) = d.block {
                held.insert("block".into(), Tag::String(b.name().into()));
            }
            if let Some(own) = &d.own {
                held.insert("own".into(), Tag::Compound(own.clone()));
            }
            if let Some(engine) = &d.engine {
                held.insert("engine".into(), Tag::Compound(engine.clone()));
            }
            if let Some(at) = d.vault {
                held.insert("vault".into(), Tag::IntArray(at.to_vec()));
            }
            if let Some(dp) = &d.deployer {
                super::lost_hands::mark(&mut held);
                held.insert(
                    "deployer".into(),
                    crate::glue::processing::deployers_to_nbt(&[([0; 3], dp.clone())]),
                );
                // Not saved with a standing deployer, but a cart's deployer is saved between
                // its ticks: the block its fake player is breaking goes with it.
                if let Some(([x, y, z], progress)) = dp.breaking {
                    held.insert(
                        "breaking".into(),
                        Tag::Compound(Compound::from([
                            ("pos".into(), Tag::IntArray(vec![x, y, z])),
                            ("progress".into(), Tag::Float(progress.to_bits())),
                        ])),
                    );
                }
            }
            if let Some(t) = d.tank {
                put_tank(&mut held, t);
            }
            if let Some(mounted) = &d.mounted {
                super::mounted_fluids::put_mounted_nbt(&mut held, mounted);
            }
            if !d.kept.is_empty() {
                held.insert(KEPT.into(), Tag::Compound(d.kept.clone()));
            }
            if let Some(block) = &d.items_of {
                held.insert(ITEMS_OF.into(), Tag::String(block.as_str().into()));
            }
            c.insert("held".into(), Tag::Compound(held));
            blocks.push(Tag::Compound(c));
        }
    });
    (!blocks.is_empty()).then_some(Tag::List(blocks))
}

/// The key of what an addon's actor keeps in a saved `held` block.
const KEPT: &str = "actor";

/// Writes what [`tank_from_nbt`] reads.
pub(super) fn put_tank(held: &mut Compound, t: create_engine::tank::Multi) {
    let mut codes = create_engine::tank::Codes::default();
    let fluid = codes.code(t.tank.fluid);
    crate::glue::fluids::put_fluid_keys(held, "tank", codes);
    held.insert(
        "tank".into(),
        Tag::IntArray(vec![
            i32::from(t.width),
            i32::from(t.height),
            i32::from(t.window),
            fluid,
            t.tank.amount as i32,
        ]),
    );
}

/// The tank of a saved `held` block ([`storage_to_nbt`]).
fn tank_from_nbt(h: &Compound) -> Option<create_engine::tank::Multi> {
    let Some(Tag::IntArray(t)) = h.get(&"tank".into()) else {
        return None;
    };
    let [w, hh, win, f, n] = t[..] else {
        return None;
    };
    Some(create_engine::tank::Multi {
        width: w.clamp(1, 3) as u8,
        height: hh.clamp(1, 32) as u8,
        window: win != 0,
        tank: create_engine::tank::Tank {
            fluid: create_engine::tank::Codes::fluid(
                &crate::glue::fluids::fluid_keys(h, "tank"),
                f,
            ),
            amount: n.max(0) as u32,
        },
    })
}

/// The tanks among what [`storage_to_nbt`] saved.
#[cfg(test)]
pub(crate) fn held_tanks(tag: Option<&Tag>) -> Vec<create_engine::tank::Multi> {
    let Some(Tag::List(list)) = tag else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|b| match b {
            Tag::Compound(b) => match b.get(&"held".into()) {
                Some(Tag::Compound(h)) => tank_from_nbt(h),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The endless tank of a carried creative tank block.
fn creative_tank(block: Option<Block>, engine: Option<&Compound>) -> Option<CarriedTank> {
    (block == Some(Block::CreativeFluidTank)).then(|| {
        let fluid = engine.and_then(crate::glue::fluids::carried_creative);
        CarriedTank::Creative(create_engine::mounted_fluids::MountedTank::endless(
            create_engine::tank::block_capacity(&crate::glue::config::rules()),
            fluid,
        ))
    })
}

/// Every tank among what [`storage_to_nbt`] saved: Create's multiblock tanks and
/// registered addon tanks, in save order.
pub(crate) fn held_carried_tanks(tag: Option<&Tag>) -> Vec<CarriedTank> {
    let Some(Tag::List(list)) = tag else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for b in list {
        let Tag::Compound(b) = b else { continue };
        let Some(Tag::Compound(h)) = b.get(&"held".into()) else {
            continue;
        };
        if let Some(multi) = tank_from_nbt(h) {
            out.push(CarriedTank::Create(multi));
        }
        let engine = match h.get(&"engine".into()) {
            Some(Tag::Compound(engine)) => Some(engine),
            _ => None,
        };
        let block = match h.get(&"block".into()) {
            Some(Tag::String(b)) => Block::from_name(&b.to_string_lossy()),
            _ => None,
        };
        out.extend(creative_tank(block, engine));
        if let Some(mounted) = super::mounted_fluids::mounted_from_nbt(h) {
            for tank in mounted.tanks {
                out.push(CarriedTank::Addon {
                    block: mounted.block.clone(),
                    tank,
                });
            }
        }
    }
    out
}

/// The key of [`BlockData::items_of`] in a saved `held` block.
pub(super) const ITEMS_OF: &str = "items_of";

/// The carried blocks of contraption `key` whose items stay the addon's own.
pub(super) fn item_accesses(dim: usize, key: [i32; 3]) -> Vec<super::mounted_items::Access> {
    HELD.with_borrow(|m| {
        m.get(&home(dim, key))
            .into_iter()
            .flatten()
            .filter(|(o, _)| in_reach(*o))
            .filter_map(|(_, d)| {
                let data = d.data.as_ref().or(d.own.as_ref());
                Some((d.items_of.clone()?, data.cloned().unwrap_or_default()))
            })
            .collect()
    })
}

/// The same among what [`held_to_nbt`] saved.
pub(crate) fn saved_item_accesses(tag: Option<&Tag>) -> Vec<super::mounted_items::Access> {
    let Some(Tag::List(list)) = tag else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|b| {
            let Tag::Compound(b) = b else { return None };
            let Some(Tag::Compound(h)) = b.get(&"held".into()) else {
                return None;
            };
            let Some(Tag::String(block)) = h.get(&ITEMS_OF.into()) else {
                return None;
            };
            let data = match (h.get(&"data".into()), h.get(&"own".into())) {
                (Some(Tag::Compound(data)), _) | (None, Some(Tag::Compound(data))) => data.clone(),
                _ => Compound::new(),
            };
            Some((block.to_string_lossy(), data))
        })
        .collect()
}

/// The deployer contraption `key` carries at offset `local`.
#[cfg(test)]
pub(super) fn riding_deployer(
    dim: usize,
    key: [i32; 3],
    local: [i32; 3],
) -> Option<create_engine::deployer::Deployer> {
    with_held(dim, key, local, |data| data.deployer.clone()).flatten()
}

/// What [`storage_to_nbt`] saved, carried again by contraption `key`.
pub(crate) fn storage_from_nbt(lv: &ServerLevel<'_>, key: [i32; 3], tag: Option<&Tag>) {
    let Some(Tag::List(list)) = tag else {
        return;
    };
    let mut stored: Mounted = Vec::new();
    let mut held: Vec<([i32; 3], BlockData)> = Vec::new();
    for b in list {
        let Tag::Compound(b) = b else { continue };
        let (Some(Tag::IntArray(p)), Some(Tag::List(items))) =
            (b.get(&"pos".into()), b.get(&"items".into()))
        else {
            continue;
        };
        let [x, y, z] = p[..] else { continue };
        let size = match b.get(&"size".into()) {
            Some(Tag::Int(n)) => (*n).clamp(0, STORAGE_SLOTS_MAX as i32) as usize,
            _ => STORAGE_SLOTS as usize,
        };
        let mut slots: Slots = vec![None; size];
        for item in items {
            let Tag::Compound(c) = item else { continue };
            let Some(Tag::Int(i)) = c.get(&"Slot".into()) else {
                continue;
            };
            if let Some(slot) = slots.get_mut(usize::from(*i as u8)) {
                *slot = ItemStack::from_nbt(&*lv.host, c);
            }
        }
        let Some(Tag::Compound(h)) = b.get(&"held".into()) else {
            let internal = matches!(b.get(&"internal".into()), Some(Tag::Byte(1)));
            let own = Stored {
                slots,
                internal,
                ..Stored::default()
            };
            stored.push(([x, y, z], own));
            continue;
        };
        let mut d = BlockData {
            slots: if slots.iter().any(Option::is_some) {
                slots
            } else {
                Vec::new()
            },
            ..BlockData::default()
        };
        if let Some(Tag::Compound(data)) = h.get(&"data".into()) {
            d.data = Some(data.clone());
        }
        if let Some(Tag::String(kind)) = h.get(&"kind".into()) {
            d.entity_kind = Some(kind.to_string_lossy());
        }
        if let Some(Tag::String(b)) = h.get(&"block".into()) {
            d.block = Block::from_name(&b.to_string_lossy());
        }
        if let Some(Tag::Compound(own)) = h.get(&"own".into()) {
            d.own = Some(own.clone());
        }
        if let Some(Tag::Compound(engine)) = h.get(&"engine".into()) {
            d.engine = Some(engine.clone());
        }
        if let Some(Tag::IntArray(at)) = h.get(&"vault".into()) {
            d.vault = at.as_slice().try_into().ok();
        }
        if let Some(t) = h.get(&"deployer".into()) {
            let c = Compound::from([("deployers".into(), t.clone())]);
            d.deployer = crate::glue::processing::deployers_from_nbt(&c)
                .into_iter()
                .next()
                .map(|e| e.1);
            if let Some(dp) = &mut d.deployer {
                super::lost_hands::give_back(&*lv.host, h, d.own.as_ref(), dp);
            }
        }
        if let Some(Tag::Compound(b)) = h.get(&"breaking".into())
            && let Some(dp) = &mut d.deployer
            && let (Some(Tag::IntArray(p)), Some(Tag::Float(progress))) =
                (b.get(&"pos".into()), b.get(&"progress".into()))
            && let [x, y, z] = p[..]
        {
            dp.breaking = Some((
                [x, y, z],
                crate::glue::finite_f32(f32::from_bits(*progress)),
            ));
        }
        d.tank = tank_from_nbt(h);
        d.mounted = super::mounted_fluids::mounted_from_nbt(h);
        if let Some(Tag::Compound(kept)) = h.get(&KEPT.into()) {
            d.kept = kept.clone();
        }
        if let Some(Tag::String(block)) = h.get(&ITEMS_OF.into()) {
            d.items_of = Some(block.to_string_lossy());
        }
        held.push(([x, y, z], d));
    }
    if !stored.is_empty() {
        STORAGE.with_borrow_mut(|m| m.insert(home(lv.dim, key), stored));
    }
    if !held.is_empty() {
        HELD.with_borrow_mut(|m| m.insert(home(lv.dim, key), held));
        share_held(&*lv.host, lv.dim, key);
    }
}

/// What a contraption carried goes back with its blocks (`addBlocksToWorld`, `stop`): its
/// storage blocks' items into the storage blocks now at `origin` + their offset (dropped where
/// one couldn't be put back or was not written, `placed`), what the engine kept for its blocks,
/// its rollers' settings and controls only into cells written back as theirs, and its glue. Its
/// actors have stopped ([`stop`]) before its blocks went back.
pub(super) fn release(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    origin: [i32; 3],
    carried: &mut Carried,
    placed: impl Fn([i32; 3]) -> bool,
) {
    let at = |o: [i32; 3]| add(origin, o);
    release_storage(lv, key, at, &placed);
    release_extras(lv, carried, at, placed);
}

// ---------------------------------------------------------------------------------------------
// What actors read of the world

/// What an actor reads of the world (`canBreak`, `FallingBlock`), and the contraption's storage.
pub(super) struct Reader<'a, 'b> {
    lv: &'a ServerLevel<'b>,
    key: [i32; 3],
    /// The stacks in the storage an addon keeps, read before the actor's tick.
    shared: Vec<ItemStack>,
}

impl<'a, 'b> Reader<'a, 'b> {
    pub(super) fn new(lv: &'a ServerLevel<'b>, key: [i32; 3]) -> Self {
        Self {
            lv,
            key,
            shared: Vec::new(),
        }
    }
}

impl ServerLevel<'_> {
    fn in_tag(&self, pos: [i32; 3], tag: &str) -> bool {
        self.block_state(pos)
            .is_some_and(|s| self.state_in_tag(s, tag))
    }

    fn state_in_tag(&self, state: crate::platform::BlockState, tag: &str) -> bool {
        crate::glue::block_in_tag(self.host.tags(), state.block(), tag).unwrap_or(false)
    }

    /// `state`'s collision boxes at `pos` (`getCollisionShape`).
    pub(super) fn collision(
        &self,
        state: crate::platform::BlockState,
        pos: [i32; 3],
    ) -> Vec<[f64; 6]> {
        crate::glue::block_shape(
            self.level,
            &*self.host,
            state,
            pos,
            BlockShapeKind::Collision,
        )
        .unwrap_or_default()
    }
}

/// The block `item` places, a slab doubled (`getStateToPaveWith`): its state and its name.
fn pave_entry(lv: &ServerLevel<'_>, item: &str) -> Option<(u32, String)> {
    let block = lv.host.item_block(item_key_of(lv, item)?)?;
    let state = lv.host.block_state_default(block)?;
    let id = super::num(state);
    let (name, props) = super::name_props(&*lv.host, id)?;
    if name.ends_with("_slab") && prop(&props, "type").is_some() {
        let p: Vec<(String, String)> = props
            .into_iter()
            .map(|(k, v)| {
                if k == "type" {
                    (k, "double".into())
                } else {
                    (k, v)
                }
            })
            .collect();
        let p: Vec<(&str, &str)> = p.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let doubled = super::state_with(&*lv.host, &name, &p)?;
        return Some((doubled, name));
    }
    Some((id, name))
}

fn pave_state(lv: &ServerLevel<'_>, item: &str) -> Option<u32> {
    pave_entry(lv, item).map(|e| e.0)
}

fn pave_name(lv: &ServerLevel<'_>, item: &str) -> Option<String> {
    pave_entry(lv, item).map(|e| e.1)
}

/// `getStateToPaveWithAsSlab`: the slab of `item`'s block, by Create's names (`_slab`, its
/// plural's or its planks' wood), None when there is none.
fn pave_slab(lv: &ServerLevel<'_>, item: &str) -> Option<String> {
    let name = pave_name(lv, item)?;
    if name.ends_with("_slab") {
        return Some(name);
    }
    let (ns, path) = name.split_once(':')?;
    let mut tries = vec![format!("{path}_slab")];
    if path.len() > 1
        && let Some(p) = path.strip_suffix('s')
    {
        tries.push(format!("{p}_slab"));
    }
    if path.len() > 7
        && let Some(p) = path.strip_suffix("planks")
    {
        tries.push(format!("{}_slab", p.trim_end_matches('_')));
    }
    tries
        .into_iter()
        .map(|t| format!("{ns}:{t}"))
        .find(|t| lv.host.block_state_id(t).is_some())
}

/// `RollerBlockEntity.isValidMaterial`: a block item whose block has no block entity, is no
/// stair, and has a full block's collision. No filter item is one.
fn valid_pave_material(lv: &ServerLevel<'_>, item: &str) -> bool {
    let Some((id, name)) = pave_entry(lv, item) else {
        return false;
    };
    let Some(state) = super::unnum(id) else {
        return false;
    };
    let shape = crate::glue::block_shape(
        lv.level,
        &*lv.host,
        state,
        [0, 0, 0],
        BlockShapeKind::Collision,
    )
    .unwrap_or_default();
    let full = shape == [[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]];
    !crate::glue::decor::has_block_entity(&*lv.host, state) && full && !name.ends_with("_stairs")
}

/// The vanilla blocks that are a `FallingBlock` (suspicious sand and gravel, scaffolding and
/// pointed dripstone are `Fallable` only); concrete powder is matched by name.
const FALLING: [&str; 7] = [
    "minecraft:sand",
    "minecraft:red_sand",
    "minecraft:gravel",
    "minecraft:anvil",
    "minecraft:chipped_anvil",
    "minecraft:damaged_anvil",
    "minecraft:dragon_egg",
];

/// `block instanceof FallingBlock`.
fn is_falling(name: &str) -> bool {
    FALLING.contains(&name) || name.ends_with("_concrete_powder")
}

impl actors::Probe for Reader<'_, '_> {
    fn fill_depth(&self) -> i32 {
        config::rules().roller_fill_depth
    }

    /// `RollerMovementBehaviour.visitNewPosition`: read conduction at the visited cell.
    fn conductor(&self, pos: [i32; 3]) -> bool {
        self.lv.level.is_redstone_conductor(&*self.lv.host, pos) == Some(true)
    }
    fn material(&self, filter: Option<&Filter>) -> u32 {
        STORAGE.with_borrow(|m| {
            m.get(&home(self.lv.dim, self.key))
                .into_iter()
                .flatten()
                .filter(|(o, s)| s.exposed() && in_reach(*o))
                .flat_map(|(_, s)| s.iter().flatten())
                .chain(&self.shared)
                .filter(|stack| filters::passes(&*self.lv.host, filter, stack))
                .fold(0u32, |n, stack| n.saturating_add(stack.count()))
        })
    }

    fn paves(&self, item: &str) -> bool {
        pave_entry(self.lv, item).is_some()
    }

    fn fill(&self, pos: [i32; 3], item: Option<&str>) -> actors::Fill {
        let lv = self.lv;
        if !lv.is_loaded(pos) {
            return actors::Fill::Blocked;
        }
        let Some(state) = lv.block_state(pos) else {
            return actors::Fill::Blocked;
        };
        let name = lv.state_name(state).unwrap_or_default();
        let same = match item {
            None => crate::glue::is_air(&name),
            Some(item) => match pave_name(lv, item) {
                Some(p) => p == name,
                None => crate::glue::is_air(&name),
            },
        };
        if same {
            return actors::Fill::Same;
        }
        let replaceable = lv.host.block_states().replaceable(state).unwrap_or(false);
        let empty = lv.collision(state, pos).is_empty();
        if !lv.state_in_tag(state, "minecraft:leaves")
            && !replaceable
            && (!empty || lv.state_in_tag(state, "minecraft:portals"))
        {
            return actors::Fill::Blocked;
        }
        actors::Fill::Open
    }

    fn is_pave(&self, pos: [i32; 3], item: &str, slab: bool) -> bool {
        let lv = self.lv;
        let Some(name) = lv.block_name(pos) else {
            return false;
        };
        if slab {
            return pave_slab(lv, item).is_some_and(|s| s == name);
        }
        pave_name(lv, item).is_some_and(|p| p == name)
    }

    fn pave_falls(&self, item: &str) -> bool {
        pave_name(self.lv, item).is_some_and(|n| is_falling(&n))
    }

    fn breakable(&self, kind: Kind, pos: [i32; 3]) -> Option<f32> {
        let lv = self.lv;
        let state = lv.block_state(pos)?;
        let name = lv.state_name(state).unwrap_or_default();
        let air = crate::glue::is_air(&name);
        let replaceable = lv.host.block_states().replaceable(state).unwrap_or(false);
        let liquid = state
            .fluid_state(&lv.host.block_states())
            .is_some_and(|f| f.amount > 0)
            && replaceable;
        let no_collision = lv.collision(state, pos).is_empty();
        let track = crate::glue::trains::tracks::is_track_state(&*lv.host, state);
        let hardness = lv.host.block_states().destroy_speed(state).unwrap_or(0.0);
        if kind == Kind::Plough {
            let p = actors::Ploughed {
                air,
                farmland_below: lv
                    .block_name([pos[0], pos[1] - 1, pos[2]])
                    .is_some_and(|n| n == "minecraft:farmland"),
                liquid: liquid || name == "minecraft:bubble_column",
                track,
                blacklisted: lv.state_in_tag(state, "create:plough_blacklist"),
                whitelisted: lv.state_in_tag(state, "create:plough_whitelist"),
                no_collision,
            };
            // `getDestroySpeed` still paces it (grass breaks at once).
            return actors::plough_breaks(&p).then_some(hardness.max(0.0));
        }
        // `BlockBreakingKineticBlockEntity.isBreakable`.
        if air || liquid || hardness < 0.0 || lv.state_in_tag(state, "create:non_breakable") {
            return None;
        }
        let ok = match kind {
            Kind::Drill => !no_collision && !track,
            Kind::Saw => saw::sawable(lv, pos),
            // RollerMovementBehaviour.canBreak: nothing beside a portal, not track, not without
            // collision.
            Kind::Roller => {
                !no_collision
                    && !track
                    && !Dir::ALL
                        .into_iter()
                        .any(|d| lv.in_tag(add(pos, d.offset()), "minecraft:portals"))
            }
            _ => false,
        };
        ok.then_some(hardness)
    }

    fn falling(&self, pos: [i32; 3]) -> bool {
        self.lv.block_name(pos).is_some_and(|n| is_falling(&n))
    }

    fn tree_cell(&self, pos: [i32; 3]) -> create_engine::tree::Cell {
        saw::cell(self.lv, pos)
    }

    fn leaves(&self, pos: [i32; 3]) -> bool {
        self.lv.block_tagged(pos, "minecraft:leaves")
    }
}

// ---------------------------------------------------------------------------------------------
// What actors do

/// Each actor of contraption `key` stops (`stopMoving`): a breaker's cracks go, a contact it powered looks again, a
/// bell tolls.
fn stop_actors(lv: &mut ServerLevel<'_>, key: [i32; 3], list: &mut [Actor]) {
    for a in list.iter_mut() {
        super::addon::stop(lv, key, a);
        let mut effects = Vec::new();
        a.stop(&mut effects);
        leave_off(lv, a.breaker_id, effects);
    }
}

/// What the actor `breaker` leaves in the world as it stops or is let go of.
fn leave_off(lv: &mut ServerLevel<'_>, breaker: i32, effects: Vec<Effect>) {
    for e in effects {
        match e {
            Effect::Crack(p, stage) => {
                lv.level
                    .set_break_progress(&mut *lv.host, breaker, p, stage);
            }
            Effect::ContactLeft(p) => contact_left(lv, p),
            Effect::Toll(p, bell) => toll(lv, p, bell),
            _ => {}
        }
    }
}

/// `BellMovementBehaviour.playSound`.
fn toll(lv: &mut ServerLevel<'_>, at: [i32; 3], bell: Bell) {
    let (sound, volume, pitch) = match bell {
        Bell::Vanilla => ("minecraft:block.bell.use", 2.0, 1.0),
        Bell::Desk => ("create:desk_bell", 1.0, 1.0),
        Bell::Peculiar => ("create:peculiar_bell_use", 2.0, 0.94),
        Bell::Haunted => ("create:haunted_bell_use", 4.0, 1.0),
    };
    lv.block_sound(sound, at, volume, pitch);
}

/// `deactivateLastVisitedContact`: the contact at `p` looks at what it faces a tick later.
fn contact_left(lv: &mut ServerLevel<'_>, p: [i32; 3]) {
    let dim = lv.dim;
    let now = lv.game_time();
    with_world(|w| w.dims[dim].lifts.schedule(p, now));
}

/// `ContactMovementBehaviour.visitNewPosition`: a redstone contact at `p` facing the moving
/// contact (which faces `facing` now) is powered.
fn contact_reached(lv: &mut ServerLevel<'_>, p: [i32; 3], facing: Dir) {
    if let Some((Block::RedstoneContact, info)) = create_info(lv.block(p))
        && info.facing == Some(facing.opposite())
    {
        let dim = lv.dim;
        with_world(|w| w.dims[dim].lifts.contact_held.insert(p));
        if !info.powered {
            lv.set_flags(p, &[("powered", true)], update_all());
        }
    }
}

/// `BlockHelper.destroyBlockAs` with no player: the block broken with its loot drawn with
/// `tool` (none when blocks don't drop), mined ice becoming water over a block that holds it.
/// The drops, for the actor to collect or drop.
fn break_block(lv: &mut ServerLevel<'_>, at: [i32; 3], tool: Option<&ItemStack>) -> Vec<ItemStack> {
    let ice = lv.block_name(at).is_some_and(|n| n == "minecraft:ice");
    let Ok(Some(drops)) = lv
        .level
        .destroy_block(&mut *lv.host, at, true, tool, None, true)
    else {
        return Vec::new();
    };
    // `IceBlock.playerDestroy`: over a block that blocks motion or a liquid, water, where the
    // ice left nothing else.
    if ice && lv.block_name(at).is_some_and(|n| crate::glue::is_air(&n)) {
        let under = [at[0], at[1] - 1, at[2]];
        if let Some(below) = lv.block_state(under) {
            let liquid = below
                .fluid_state(&lv.host.block_states())
                .is_some_and(|f| f.amount > 0);
            if (!lv.collision(below, under).is_empty() || liquid)
                && let Some(water) = lv.host.block_state_id("minecraft:water")
            {
                lv.set_state(at, water, update_all());
            }
        }
    }
    drops
}

/// `ItemHandlerHelper.insertItem` into contraption `key`'s storage: what is left of `stack`.
pub(super) fn store(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    stack: ItemStack,
) -> Option<ItemStack> {
    store_as(lv, key, stack, Fill::Along)
}

/// How a stack goes into slots.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Fill {
    /// `ItemHandlerHelper.insertItem`: slot by slot.
    Along,
    /// `ItemHandlerHelper.insertItemStacked`: onto the same items first, then into empty slots.
    Stacked,
    /// Onto the same items only.
    Onto,
}

/// Puts `stack` into the slots contraption `key` shares, those an addon keeps
/// ([`super::mounted_items`]) after its own: what is left of it.
pub(super) fn store_as(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    stack: ItemStack,
    how: Fill,
) -> Option<ItemStack> {
    store_except(lv, key, stack, how, &[])
}

/// [`store_as`], but not in the storage blocks at the offsets `except`.
pub(crate) fn store_except(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    stack: ItemStack,
    how: Fill,
    except: &[[i32; 3]],
) -> Option<ItemStack> {
    use super::mounted_items;
    let merges = how == Fill::Stacked && slot_limit(&*lv.host, &stack) > 1;
    let first = if merges { Fill::Onto } else { how };
    let mut left = store_shared(lv, key, stack, first, except)?;
    let handlers = mounted_items::carried(lv.dim, key);
    if merges {
        left = mounted_items::insert_onto(&mut *lv.host, &handlers, left)?;
        left = store_shared(lv, key, left, how, except)?;
    }
    mounted_items::insert(&mut *lv.host, &handlers, left)
}

/// [`store_except`] in the storage blocks whose items the contraption itself carries.
fn store_shared(
    lv: &ServerLevel<'_>,
    key: [i32; 3],
    stack: ItemStack,
    how: Fill,
    except: &[[i32; 3]],
) -> Option<ItemStack> {
    let limit = slot_limit(&*lv.host, &stack);
    let count = stack.count();
    let left = change_storage(lv.dim, key, |list| {
        let mut slots: Vec<Slot<'_>> = list
            .iter_mut()
            .filter(|(o, s)| takes_any(s) && in_reach(*o) && !except.contains(o))
            .flat_map(|(_, s)| slots_to_fill(s))
            .collect();
        let left = fill_slots(&mut slots, &stack, limit, how);
        (left, left != count)
    })
    .unwrap_or(count);
    crate::glue::logistics::items::with_count(&stack, left)
}

/// A slot to fill, and whether it is a creative crate's, which takes anything and keeps none.
type Slot<'a> = (bool, &'a mut Option<ItemStack>);

fn slots_to_fill(stored: &mut Stored) -> impl Iterator<Item = Slot<'_>> {
    let endless = stored.endless();
    stored.slots.iter_mut().map(move |s| (endless, s))
}

/// Puts `stack` into `slots`, at most `limit` in each: how many are left.
fn fill_slots(slots: &mut [Slot<'_>], stack: &ItemStack, limit: u32, how: Fill) -> u32 {
    let mut left = stack.count();
    let passes: &[Option<bool>] = match how {
        Fill::Along => &[None],
        Fill::Stacked if limit > 1 => &[Some(true), Some(false)],
        Fill::Stacked => &[Some(false)],
        Fill::Onto => &[Some(true)],
    };
    for pass in passes {
        for (endless, slot) in slots.iter_mut() {
            if left == 0 {
                return 0;
            }
            if pass.is_some_and(|filled| filled != slot.is_some()) {
                continue;
            }
            if *endless {
                // `CreativeCrateMountedStorage.insertItem`; stacked, only onto its own kind.
                if pass.is_none() || slot.as_ref().is_none_or(|s| same_stack(s, stack)) {
                    return 0;
                }
                continue;
            }
            match slot.as_mut() {
                None => {
                    let put = left.min(limit);
                    let mut s = stack.clone();
                    let _ = s.set_count(put);
                    **slot = Some(s);
                    left -= put;
                }
                Some(s) if same_stack(s, stack) => {
                    let put = left.min(limit.saturating_sub(s.count()));
                    let _ = s.set_count(s.count() + put);
                    left -= put;
                }
                _ => {}
            }
        }
    }
    left
}

/// `ItemHandlerHelper.insertItem` into the block's own slots at offset `local` of contraption
/// `key` (`MovementContext.getItemStorage`): what is left of `stack`.
pub(super) fn store_own(
    lv: &ServerLevel<'_>,
    key: [i32; 3],
    local: [i32; 3],
    stack: ItemStack,
) -> Option<ItemStack> {
    let limit = slot_limit(&*lv.host, &stack);
    let count = stack.count();
    let left = change_storage(lv.dim, key, |list| {
        let Some((_, s)) = list.iter_mut().find(|(o, _)| *o == local) else {
            return (count, false);
        };
        let mut slots: Vec<_> = slots_to_fill(s).collect();
        let left = fill_slots(&mut slots, &stack, limit, Fill::Along);
        (left, left != count)
    })
    .unwrap_or(count);
    crate::glue::logistics::items::with_count(&stack, left)
}

/// The slots of the storage block at offset `local` of contraption `key`
/// (`MovementContext.getItemStorage`), copied; None for a block without.
pub(crate) fn own_items(dim: usize, key: [i32; 3], local: [i32; 3]) -> Option<Slots> {
    with_carried_storage(dim, key, |list| {
        let (_, s) = list.iter().find(|(o, _)| *o == local)?;
        Some(s.slots.clone())
    })
    .flatten()
}

/// Slot `slot` of the storage block at offset `local` of contraption `key` holds `stack` now
/// (`setStackInSlot`). False where there is no such slot.
pub(crate) fn set_own_slot(
    dim: usize,
    key: [i32; 3],
    local: [i32; 3],
    slot: usize,
    stack: Option<ItemStack>,
) -> bool {
    change_storage(dim, key, |list| {
        let own = list.iter_mut().find(|(o, _)| *o == local);
        let Some((_, own)) = own.filter(|(_, s)| slot < s.len()) else {
            return (false, false);
        };
        // `CreativeCrateMountedStorage.setStackInSlot`.
        if own.endless() {
            return (true, false);
        }
        let held = &mut own[slot];
        let changed = *held != stack;
        *held = stack;
        (true, changed)
    })
    .unwrap_or(false)
}

/// The stacks in the slots contraption `key` shares, as its actors reach them
/// (`contraption.getStorage().getAllItems()`), with where each is.
fn shared_stacks(dim: usize, key: [i32; 3]) -> Vec<([i32; 3], usize, ItemStack)> {
    with_carried_storage(dim, key, |list| {
        let reached = list.iter().filter(|(o, s)| s.exposed() && in_reach(*o));
        reached
            .flat_map(|(o, s)| {
                let slots = s.iter().enumerate();
                slots.filter_map(|(i, s)| Some((*o, i, s.clone()?)))
            })
            .collect()
    })
    .unwrap_or_default()
}

/// The stacks an actor of contraption `key` finds in its shared storage.
pub(super) fn reached_stacks(
    host: &mut dyn ServerHost,
    dim: usize,
    key: [i32; 3],
) -> Vec<ItemStack> {
    let mut stacks: Vec<_> = shared_stacks(dim, key).into_iter().map(|s| s.2).collect();
    let handlers = super::mounted_items::carried(dim, key);
    stacks.extend(super::mounted_items::stacks(host, &handlers));
    stacks
}

/// `ItemHelper.extract(getAllItems(), test, mode, amount, false)`: up to `amount` of the first
/// item `test` passes out of the slots contraption `key` shares, or with `exact` exactly that
/// many of one item or nothing. Those an addon keeps come after its own.
pub(crate) fn extract(
    host: &mut dyn ServerHost,
    dim: usize,
    key: [i32; 3],
    amount: u32,
    exact: bool,
    mut test: impl FnMut(&dyn Host, &ItemStack) -> bool,
) -> Option<ItemStack> {
    use super::mounted_items;
    use crate::glue::logistics::items;
    let stacks = shared_stacks(dim, key);
    let mut offers: Vec<items::Offer> = Vec::with_capacity(stacks.len());
    for (_, _, s) in &stacks {
        let resource = crate::platform::ItemResource::of(s);
        let max = items::max_stack(host, s);
        offers.push(test(host, s).then(|| (items::Kind(resource), s.count(), max)));
    }
    let planned = |offers: &[_]| create_engine::chute::extract(offers, |_| true, exact, amount);
    let own = planned(&offers).iter().map(|(_, n)| n).sum::<u32>();
    let handlers = if !exact && own == amount {
        Vec::new()
    } else {
        mounted_items::carried(dim, key)
    };
    offers.extend(mounted_items::offers(host, &handlers, &mut test));
    loop {
        let plan = planned(&offers);
        let items::Kind(resource) = offers[plan.first()?.0].as_ref()?.0.clone();
        let total: u32 = plan.iter().map(|(_, n)| n).sum();
        let taken = resource.to_stack(total)?;
        let (own, kept): (Vec<_>, Vec<_>) = plan.into_iter().partition(|(i, _)| *i < stacks.len());
        // An addon's slot may give less than it shows: then nothing was taken, and it counts for
        // what it gives.
        if let Err((i, gives)) =
            mounted_items::take(host, &handlers, &resource, stacks.len(), &kept)?
        {
            let offer = offers[i].take().filter(|_| gives > 0);
            offers[i] = offer.map(|(kind, _, max)| (kind, gives, max));
            continue;
        }
        for (i, n) in own {
            let (local, slot, stack) = &stacks[i];
            let rest = items::with_count(stack, stack.count() - n);
            set_own_slot(dim, key, *local, *slot, rest);
        }
        return Some(taken);
    }
}

/// `collectOrDropItem`: into the contraption's storage (`moveItemsToStorage`), what is left
/// dropped at the actor with `(motion + (0, .5, 0)) × random × .3`.
fn collect(lv: &mut ServerLevel<'_>, key: [i32; 3], actor: &Actor, stack: ItemStack) {
    collect_at(lv, key, actor.position, actor.motion, stack);
}

/// [`collect`] for an actor at `at` moving by `m`; what is left is gone when it is nowhere.
fn collect_at(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    at: Option<[f64; 3]>,
    m: [f64; 3],
    stack: ItemStack,
) {
    let kept = if config::rules().move_items_to_storage {
        store(lv, key, stack)
    } else {
        Some(stack)
    };
    let Some(stack) = kept else {
        return;
    };
    let Some(at) = at else {
        return;
    };
    let scale = f64::from(lv.random_float()) * 0.3;
    lv.drop_stack(
        at,
        [m[0] * scale, (m[1] + 0.5) * scale, m[2] * scale],
        stack,
        0,
    );
}

/// The actors of a bearing's structure (its blocks' offsets from the bearing and states):
/// breakers, harvesters, ploughs and rollers, each a breaker of its own, and interfaces. Its
/// storage rides it apart (`carry_storage`); its glue and controls don't.
pub(crate) fn bearing_actors(host: &dyn Host, blocks: &[([i32; 3], u32)]) -> Carried {
    structure_actors(host, blocks, super::unnum)
}

/// [`bearing_actors`] of a structure whose states are numbered as `state` reads them (a cart's
/// or a train's own numbering).
pub(crate) fn structure_actors(
    host: &dyn Host,
    blocks: &[([i32; 3], u32)],
    state: impl Fn(u32) -> Option<crate::platform::BlockState>,
) -> Carried {
    Carried {
        actors: blocks
            .iter()
            .filter_map(|(o, id)| actor_of(host, *o, state(*id)?))
            .collect(),
        ..Carried::default()
    }
}

/// The actor of the block of state `state` at offset `o` (`MovementBehaviour.REGISTRY`): a
/// Create block's, or a lit campfire's (`AllMovementBehaviours`). Another mod's block acting as
/// one of Create's is turned off on contraption controls by its own item (`canBeDisabledVia`);
/// one with no item has the empty stack, so only controls without a filter turn it off.
fn actor_of(host: &dyn Host, o: [i32; 3], state: crate::platform::BlockState) -> Option<Actor> {
    let (kind, facing) = if let Some((block, info)) = states::id(state).and_then(create_info)
        && let Some(mut kind) = Kind::of(block)
    {
        if let Kind::Interface {
            fluid: true,
            identity,
            kind: scope,
        } = &mut kind
        {
            *identity = super::mounted_fluids::interface_identity_state(host, state);
            *scope = super::mounted_fluids::interface_kind_state(host, state);
        }
        let facing = match &mut kind {
            Kind::Funnel { extracting, .. } => {
                let text = host.block_state_string(state)?;
                let (_, props) = states::split(&text);
                *extracting = props.contains(&("extracting", "true"));
                info.facing?
            }
            Kind::Burner { lit } => {
                *lit = info
                    .heat
                    .is_some_and(|h| h != create_engine::fan::Heat::None);
                Dir::Up
            }
            Kind::Basin => Dir::Up,
            _ => info.facing?,
        };
        (kind, facing)
    } else if super::addon::of(host, state).door {
        let facing =
            crate::glue::trains::property(host, state, "facing").and_then(|f| super::dir_of(&f))?;
        (Kind::Door, facing)
    } else if super::addon::of(host, state).movement.is_some() {
        (
            Kind::Addon {
                state: super::num(state),
            },
            Dir::Up,
        )
    } else {
        let text = host.block_state_string(state)?;
        let (name, props) = states::split(&text);
        let kind = Kind::of_vanilla(name, &props)?;
        let facing = match kind {
            Kind::Dispenser { .. } => {
                let (_, f) = props.iter().find(|(k, _)| *k == "facing")?;
                super::dir_of(f)?
            }
            _ => Dir::Up,
        };
        (kind, facing)
    };
    let mut actor = Actor::new(o, kind, facing, next_breaker());
    if matches!(kind, Kind::Addon { .. } | Kind::Door) || states::aliased(state).is_some() {
        actor.item = Some(
            super::own_item(host, state)
                .map(|item| item.name(host))
                .unwrap_or_default(),
        );
    }
    if matches!(kind, Kind::Addon { .. }) {
        actor.area = super::addon::active_area(host, state);
        actor.always_on = super::addon::of(host, state).always_on;
    }
    Some(actor)
}

/// `Contraption.stop` of the pistons', pulleys' and bearings' structures turned round or stopped
/// since their actors last ticked (`LinearActuatorBlockEntity.onSpeedChanged`,
/// `MechanicalBearingBlockEntity.onSpeedChanged`).
pub(crate) fn stop_turned(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let turned =
        with_world(|w| std::mem::take(&mut w.dims[dim].turned_structures)).unwrap_or_default();
    for key in turned {
        let Some((holder, mut carried, _)) = take_carried(lv, key, None) else {
            continue;
        };
        stop(lv, key, &mut carried);
        put_carried(lv, key, holder, carried);
    }
}

/// `Contraption.stop`: its actors stop where they are, and go on if it moves again. A structure
/// that comes apart stops before its blocks go back (`AbstractContraptionEntity.disassemble`).
pub(crate) fn stop(lv: &mut ServerLevel<'_>, key: [i32; 3], carried: &mut Carried) {
    stop_actors(lv, key, &mut carried.actors);
    cancel_deployers(lv, key, carried);
}

/// [`stop`] of contraption `key`, out of the world's tables with its `blocks`: what its addons'
/// actors change there lands with it (`disassemble` stops it before `addBlocksToWorld`). What
/// changed.
pub(crate) fn stop_with(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    blocks: &mut Blocks,
    carried: &mut Carried,
) -> Blocks {
    let dim = lv.dim;
    with_blocks_lent(dim, key, blocks, carried, |carried| stop(lv, key, carried)).1
}

/// `Train.cancelStall` for the actors of the carriage under `key`: none holds it any more, and
/// what they were breaking is left as it was.
pub(crate) fn cancel_stall(lv: &mut ServerLevel<'_>, key: [i32; 3], carried: &mut Carried) {
    for a in &mut carried.actors {
        let mut effects = Vec::new();
        a.cancel_stall(&mut effects);
        leave_off(lv, a.breaker_id, effects);
    }
    cancel_deployers(lv, key, carried);
    carried.stalled = false;
}

/// `DeployerMovementBehaviour.cancelStall` as contraption `key` stops: what its deployers'
/// fake players were breaking is left as it was, their cracks gone.
fn cancel_deployers(lv: &mut ServerLevel<'_>, key: [i32; 3], carried: &Carried) {
    let dim = lv.dim;
    for a in carried.actors.iter().filter(|a| a.kind == Kind::Deployer) {
        let broke = with_held(dim, key, a.local, |data| {
            data.deployer.as_mut()?.breaking.take().map(|(p, _)| p)
        })
        .flatten();
        if let Some(p) = broke {
            lv.level
                .set_break_progress(&mut *lv.host, a.breaker_id, p, -1);
        }
    }
}

/// `tickActors` for a bearing's structure turned `deg` about `axis` through the bearing at
/// `bearing`. Returns whether one stalls it.
pub(super) fn tick_turning_actors(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    carried: &mut Carried,
    bearing: [i32; 3],
    axis: create_engine::kinetics::Axis,
    deg: f64,
) -> bool {
    tick_posed_actors(
        lv,
        key,
        carried,
        center(bearing),
        &actors::one_turn(axis, deg),
    )
}

/// `tickActors` for a turning structure whose anchor block's centre is at `pivot`, turned by
/// `turns` about it: each actor works where it is turned to, facing the way it turned
/// (`toGlobalVector`, `rotation`). Returns whether one stalls it.
pub fn tick_posed_actors(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    carried: &mut Carried,
    pivot: [f64; 3],
    turns: &actors::Turns,
) -> bool {
    tick_each(lv, key, carried, |a| {
        a.turns = *turns;
        (
            actors::posed_position(a, pivot, turns),
            actors::posed_facing(a.facing, turns),
        )
    })
}

/// `ContraptionCollider.isCollidingWithWorld` for an actor: whether the contraption's block at
/// `local`, a breaker (drill, saw, plough, roller), can break the block at `cell` (`canBreak`),
/// or a harvester harvest it (`isValidCrop`, `isValidOther`); none for any other block.
pub(super) fn breaker_clears(
    lv: &ServerLevel<'_>,
    key: [i32; 3],
    carried: &Carried,
    local: [i32; 3],
    cell: [i32; 3],
) -> Option<bool> {
    use actors::Probe;
    let reader = Reader::new(lv, key);
    carried
        .actors
        .iter()
        .find(|a| a.local == local)
        .and_then(|a| match a.kind {
            Kind::Harvester => Some(harvestable(lv, cell)),
            k if k.breaks() => Some(reader.breakable(k, cell).is_some()),
            _ => None,
        })
}

/// A block state's properties by name.
type Props = Vec<(String, String)>;

/// What a harvester reads of the plant at `p`.
fn reached(lv: &ServerLevel<'_>, p: [i32; 3]) -> Option<(String, Props, actors::Reached)> {
    let state = lv.block_state(p)?;
    let (name, props) = super::name_props(&*lv.host, super::num(state))?;
    if crate::glue::is_air(&name) {
        return None;
    }
    let bush =
        lv.state_in_tag(state, "minecraft:flowers") || lv.state_in_tag(state, "minecraft:saplings");
    let age = prop(&props, "age")
        .and_then(|v| v.parse::<u8>().ok())
        .zip(actors::age_max(&name).or_else(|| oldest(&*lv.host, state)));
    let r = actors::Reached {
        plant: actors::plant_of(&name, bush),
        age,
        no_collision: lv.collision(state, p).is_empty(),
        leaves: lv.state_in_tag(state, "minecraft:leaves"),
    };
    Some((name, props, r))
}

/// `isValidCrop || isValidOther` for the block at `p`.
fn harvestable(lv: &ServerLevel<'_>, p: [i32; 3]) -> bool {
    let rules = config::rules();
    reached(lv, p)
        .is_some_and(|(_, _, r)| actors::valid_crop(&r, &rules) || actors::valid_other(&r))
}

/// `AbstractContraptionEntity.tickActors` for a translating contraption whose offset 0 is at
/// `translation` in the world now: each active actor ticks, and what it does happens. Returns
/// whether one stalls the contraption. Only moving contraptions with actors call it.
pub fn tick_actors(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    carried: &mut Carried,
    translation: [f64; 3],
) -> bool {
    tick_each(lv, key, carried, |a| {
        (actors::translated_position(a, translation), a.facing)
    })
}

/// Ticks each of `carried`'s actors where `pose` puts it (its position and facing in the world
/// now), and does what each does. Returns whether one stalls the contraption.
fn tick_each(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    carried: &mut Carried,
    pose: impl Fn(&mut Actor) -> ([f64; 3], Dir),
) -> bool {
    let mut stalled = false;
    let spares = carried.spares();
    for i in 0..carried.actors.len() {
        let mut effects = Vec::new();
        let a = &mut carried.actors[i];
        let (position, facing) = pose(a);
        if matches!(a.kind, Kind::Addon { .. }) {
            stalled |= super::addon::tick(lv, key, a, position);
            continue;
        }
        if let Kind::Interface { .. } = a.kind {
            stalled |= tick_interface(lv, key, a, position);
            continue;
        }
        // A roller counts what an addon's own storage holds too.
        let shared = if a.kind == Kind::Roller {
            super::mounted_items::stacks(&mut *lv.host, &super::mounted_items::carried(lv.dim, key))
        } else {
            Vec::new()
        };
        let mut stall = a.tick(
            position,
            facing,
            actors::lowest_speed(CARRIER.get()),
            &Reader { lv, key, shared },
            &mut effects,
        );
        if spares {
            effects.retain(|e| !matches!(e, Effect::Entities { .. }));
        }
        if !effects.is_empty() {
            let a = carried.actors[i].clone();
            for e in effects {
                if let Some(s) = apply(lv, key, &a, e) {
                    carried.actors[i].stall = s;
                    stall = s;
                }
            }
        }
        stalled |= stall;
    }
    stalled || super::cabins::stall(lv.dim, key)
}

/// What an actor's effect does in the world; a deployer's says whether it stalls now.
fn apply(lv: &mut ServerLevel<'_>, key: [i32; 3], a: &Actor, e: Effect) -> Option<bool> {
    match e {
        Effect::Crack(p, stage) => {
            lv.level
                .set_break_progress(&mut *lv.host, a.breaker_id, p, stage);
        }
        Effect::Hit(p) => {
            // `playSound(.., getHitSound(), NEUTRAL, .25, 1)`.
            if let Some(sound) = lv
                .block_state(p)
                .and_then(|s| lv.host.block_states().sound(s))
            {
                lv.level.play_sound(
                    &mut *lv.host,
                    sound.hit.as_str(),
                    center(p),
                    SoundSource::Neutral,
                    0.25,
                    1.0,
                    None,
                );
            }
        }
        Effect::Destroy(p) => {
            let state = lv.block_state(p);
            // The plough's snow drops as an iron shovel digs it (`onBlockBroken`).
            let snow = a.kind == Kind::Plough
                && state
                    .and_then(|s| lv.state_name(s))
                    .is_some_and(|n| n == "minecraft:snow");
            // `RollerMovementBehaviour.destroyBlock`: nothing from a block needing an iron,
            // stone or diamond tool, else each stack kept one time in two.
            let no_harvest = a.kind == Kind::Roller
                && state.is_some_and(|s| {
                    lv.state_in_tag(s, "minecraft:needs_iron_tool")
                        || lv.state_in_tag(s, "minecraft:needs_stone_tool")
                        || lv.state_in_tag(s, "minecraft:needs_diamond_tool")
                });
            // Snow gives snowballs only to somebody (`LootContextParams.THIS_ENTITY`).
            let snowballs = snow
                .then(|| Some((stack_of(lv, "minecraft:iron_shovel")?, plough_player(lv)?)))
                .flatten()
                .map(|(shovel, plough)| crate::glue::drops::of_block(lv, p, &shovel, plough));
            let drops = break_block(lv, p, None);
            for stack in drops.into_iter().chain(snowballs.into_iter().flatten()) {
                if a.kind == Kind::Roller && (no_harvest || lv.random_float() < 0.5) {
                    continue;
                }
                collect(lv, key, a, stack);
            }
        }
        Effect::Fell { at, broken } => {
            // `dropItemFromCutTree`: into the storage first, the rest flung the way the saw moves.
            saw::fell(lv, at, broken, |lv, from, stack| {
                if let Some(left) = store(lv, key, stack) {
                    let to = create_engine::tree::flung(
                        a.relative_motion,
                        a.position.unwrap_or(from),
                        from,
                    );
                    lv.drop_stack(from, to, left, 0);
                }
            });
        }
        Effect::Pave(p) => pave(lv, key, a, p),
        Effect::Harvest(p) => harvest(lv, key, a, p),
        Effect::Till(p) => till(lv, p),
        Effect::Deploy(p) => return Some(deploy(lv, key, a, Some(p))),
        Effect::Contact(p) => contact_reached(lv, p, actors::posed_facing(a.facing, &a.turns)),
        Effect::ContactLeft(p) => contact_left(lv, p),
        Effect::Toll(p, bell) => toll(lv, p, bell),
        Effect::Pulse(p) => crate::glue::decor::souls::carried(lv.dim, p),
        Effect::Redeploy => return Some(deploy(lv, key, a, None)),
        Effect::Entities { pos, damage, boost } => hit_entities(lv, a, pos, damage, boost),
        Effect::Smoke { at, signal } => campfire_smoke(lv, at, signal),
        Effect::Dispense(p) => super::dispensing::visit(lv, key, a, p),
        Effect::PutDown(p) => super::working::put_down(lv, key, a, p),
        Effect::PickUp(p) => super::working::pick_up(lv, key, a, p),
        Effect::TipOut => super::working::tip_out(lv, key, a),
        Effect::BurnerSmoke(at) => super::working::burner_smoke(lv, at),
        Effect::Shut => super::working::shut(lv, key, a),
    }
    None
}

/// `CampfireMovementBehaviour.tick` (`CampfireBlock.makeParticles`' smoke): two or three puffs,
/// one tick in nine, from the campfire's block on the moving structure. Create adds them on each
/// client; here the structure moves on the server, which sends them to the players near.
fn campfire_smoke(lv: &mut ServerLevel<'_>, at: [f64; 3], signal: bool) {
    let key = if signal { &SIGNAL_SMOKE } else { &COSY_SMOKE };
    let Some(&key) = key.get() else {
        return;
    };
    if lv.random_float() >= 0.11 {
        return;
    }
    let options = crate::platform::ParticleOptions::simple(key);
    let n = 2 + usize::from(lv.random_float() < 0.5);
    for _ in 0..n {
        let mut side = || {
            let d = f64::from(lv.random_float());
            if lv.random_float() < 0.5 {
                d / 3.0
            } else {
                d / -3.0
            }
        };
        let (dx, dz) = (side(), side());
        let dy = f64::from(lv.random_float()) + f64::from(lv.random_float());
        let _ = lv.level.send_particles(
            &mut *lv.host,
            &options,
            None,
            [at[0] + dx, at[1] + dy, at[2] + dz],
            [0.0, 0.07, 0.0],
            1.0,
            0,
        );
    }
}

static COSY_SMOKE: std::sync::OnceLock<crate::platform::ParticleKey> = std::sync::OnceLock::new();
static SIGNAL_SMOKE: std::sync::OnceLock<crate::platform::ParticleKey> = std::sync::OnceLock::new();

/// The channel a thrown player's client is told its push on (`throwEntity` runs on the client
/// for players).
pub const THROW_CHANNEL: &str = "create:actor_throw";

thread_local! {
    /// Entities a moving structure's actors leave alone while they tick: the cart carrying it
    /// (`damageEntities`' minecart test), set by the one ticking them.
    static EXEMPT: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    /// The actors ticking ride a cart or a train (`MountedContraption`, `CarriageContraption`).
    static ON_VEHICLE: Cell<bool> = const { Cell::new(false) };
    /// What carries the actors ticking, for a deployer's look and a breaker's lowest speed.
    static CARRIER: Cell<Carrier> = const { Cell::new(Carrier::Controlled) };
    /// The blocks of the clock hand whose actors tick: a clock keeps the storage of both under
    /// one key, and each hand has only its own.
    static HAND: RefCell<Option<HashSet<[i32; 3]>>> = const { RefCell::new(None) };
}

/// Runs `f` for the actors of the clock hand made of `blocks`.
pub(super) fn on_hand<R>(blocks: HashSet<[i32; 3]>, f: impl FnOnce() -> R) -> R {
    HAND.set(Some(blocks));
    let r = f();
    HAND.set(None);
    r
}

/// Whether the actors ticking now reach the storage block at `local` of their structure.
fn in_reach(local: [i32; 3]) -> bool {
    HAND.with_borrow(|h| h.as_ref().is_none_or(|h| h.contains(&local)))
}

/// Runs `f` for the actors of a structure on a cart or a train (`carrier`), with `ids` left alone
/// by them (`isPassengerOfSameVehicle`, the carrying cart).
pub fn on_vehicle<R>(ids: &[u32], carrier: Carrier, f: impl FnOnce() -> R) -> R {
    EXEMPT.with_borrow_mut(|e| e.extend_from_slice(ids));
    let was = ON_VEHICLE.replace(true);
    let carried_by = CARRIER.replace(carrier);
    let r = f();
    CARRIER.set(carried_by);
    ON_VEHICLE.set(was);
    EXEMPT.with_borrow_mut(|e| e.truncate(e.len().saturating_sub(ids.len())));
    r
}

/// Runs `f` for the actors of a cabin on a structure that rides `cart`, if it does: they leave that
/// alone (`isPassengerOfSameVehicle`), and ride no vehicle themselves (`StabilizedContraption`).
pub(super) fn sparing<R>(cart: Option<u32>, f: impl FnOnce() -> R) -> R {
    EXEMPT.with_borrow_mut(|e| e.extend(cart));
    let r = f();
    EXEMPT.with_borrow_mut(|e| e.truncate(e.len().saturating_sub(usize::from(cart.is_some()))));
    r
}

/// Whether the actors ticking now leave entity `id` alone.
pub(super) fn leaves_alone(id: u32) -> bool {
    EXEMPT.with_borrow(|e| e.contains(&id))
}

/// Whether the actors ticking now ride a cart (`DeployerFakePlayer.onMinecartContraption`).
pub(crate) fn on_minecart() -> bool {
    ON_VEHICLE.get() && EXEMPT.with_borrow(|e| !e.is_empty())
}

/// The entities that stand for moving structures and seats (`AbstractContraptionEntity`, which
/// `damageEntities` passes): the port's own stand-ins and the item displays its seats sit on.
fn drawing_entity(kind: &str) -> bool {
    use super::colliders::{CARRIAGE, GANTRY, STATIONARY};
    use super::footing::FOOTING;
    matches!(
        kind,
        "minecraft:item_display" | STATIONARY | GANTRY | CARRIAGE | FOOTING
    ) || kind == crate::glue::trains::CONTRAPTION
}

/// `BlockBreakingMovementBehaviour.damageEntities` at block `pos`: every entity in it but items
/// and the structure's own (its drawing, what rides it, its cart) is hurt by `damage` (Create's
/// drill, saw and roller damage types) and
/// thrown by `boost`; a player's own client throws it (`thrown`). A plough throwing an
/// anvil hard enough gives `ANVIL_PLOUGH` to the players within 32 blocks.
fn hit_entities(
    lv: &mut ServerLevel<'_>,
    a: &Actor,
    pos: [i32; 3],
    damage: Option<f32>,
    boost: [f64; 3],
) {
    let lo = pos.map(f64::from);
    let hi = pos.map(|v| f64::from(v) + 1.0);
    let Some(found) = lv.level.entities_in(&*lv.host, lo, hi) else {
        return;
    };
    for e in found {
        let host: &dyn crate::platform::Host = &*lv.host;
        if lv.host.item_entity(e).is_some() || leaves_alone(e.id()) {
            continue;
        }
        let kind = e.kind(host).map(|k| k.name(host)).unwrap_or_default();
        if drawing_entity(&kind) {
            continue;
        }
        // A rider of the structure's seats sits on one of its stand-ins.
        let root = e.root_vehicle(host).unwrap_or(e);
        if root != e
            && root
                .kind(host)
                .is_some_and(|k| drawing_entity(&k.name(host)))
        {
            continue;
        }
        if let Some(d) = damage {
            let damage_type = match a.kind {
                Kind::Drill => "create:mechanical_drill",
                Kind::Saw => "create:mechanical_saw",
                Kind::Roller => "create:mechanical_roller",
                _ => continue,
            };
            let _ = e.hurt(&mut *lv.host, damage_type, d, None, None);
        }
        if kind == "minecraft:player" {
            if let Some(p) = e.uuid(&mut *lv.host).and_then(|u| lv.host.player(u)) {
                let mut words = [0u8; 24];
                for (word, v) in words.as_chunks_mut::<8>().0.iter_mut().zip(boost) {
                    *word = v.to_le_bytes();
                }
                crate::glue::net::send_to_player(&mut *lv.host, p, THROW_CHANNEL, &words);
            }
            continue;
        }
        let before = e.delta_movement(&*lv.host).unwrap_or_default();
        let _ = e.push(&mut *lv.host, boost);
        // `PloughMovementBehaviour.throwEntity`: an anvil falling at 0.25 or more.
        if a.kind == Kind::Plough && kind == "minecraft:falling_block" {
            let v = [0, 1, 2].map(|i| before[i] + boost[i]);
            let speed = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            let anvil = e
                .nbt(&mut *lv.host)
                .and_then(|n| match n.get(&"BlockState".into()) {
                    // The state as text (`minecraft:anvil[facing=north]`), or a compound.
                    Some(Tag::String(text)) => Some(text.to_string_lossy()),
                    Some(Tag::Compound(b)) => match b.get(&"Name".into()) {
                        Some(Tag::String(name)) => Some(name.to_string_lossy()),
                        _ => None,
                    },
                    _ => None,
                })
                .is_some_and(|n| {
                    // `instanceof AnvilBlock`: the anvil and its chipped and damaged kinds.
                    let name = n.split('[').next().unwrap_or_default();
                    matches!(
                        name,
                        "minecraft:anvil" | "minecraft:chipped_anvil" | "minecraft:damaged_anvil"
                    )
                });
            if anvil && speed >= 0.25 {
                plough_anvil_award(lv, e);
            }
        }
    }
}

/// `AllAdvancements.ANVIL_PLOUGH` for the players in `AABB(entity.blockPosition()).inflate(32)`.
fn plough_anvil_award(lv: &mut ServerLevel<'_>, anvil: crate::platform::EntityRef) {
    let Some(b) = anvil.block_position(&*lv.host) else {
        return;
    };
    let lo = b.map(|v| f64::from(v) - 32.0);
    let hi = b.map(|v| f64::from(v) + 33.0);
    for p in lv.players() {
        let Some(at) = p.entity().position(&*lv.host) else {
            continue;
        };
        if (0..3).all(|i| at[i] >= lo[i] && at[i] <= hi[i]) {
            crate::glue::advancements::award(&mut *lv.host, p, "anvil_plough");
        }
    }
}

/// The push a thrown player's payload carries: three little-endian doubles, none for any other
/// length. A component that is no number, or too large for a float, reads as 0.
fn throw_kick(data: &[u8]) -> Option<[f32; 3]> {
    let [x, y, z] = crate::glue::records::<8, _>(data)? else {
        return None;
    };
    Some([x, y, z].map(|w| crate::glue::finite_f32(f64::from_le_bytes(*w) as f32)))
}

/// A thrown player's client: the push the structure gave it (`throwEntity` on the client).
pub fn thrown(host: &mut dyn crate::platform::ClientHost, data: &[u8]) {
    if let Some(kick) = throw_kick(data)
        && let Some(player) = host.local_player()
    {
        let _ = player.entity().push(host, kick.map(f64::from));
    }
}

/// `DeployerMovementBehaviour.shouldActivate` (`DeployerHandler.shouldActivate` with no
/// facing): not with a block item at its own block, nor a bucket at its fluid's source.
fn deployer_should_use(lv: &ServerLevel<'_>, held: Option<&(String, u8)>, at: [i32; 3]) -> bool {
    let Some((item, _)) = held else {
        return true;
    };
    let state = lv.block_state(at);
    if let Some(block) = item_key_of(lv, item).and_then(|k| lv.host.item_block(k))
        && state.map(|s| s.block()) == Some(block)
    {
        return false;
    }
    let fluid = match item.as_str() {
        "minecraft:water_bucket" => "minecraft:water",
        "minecraft:lava_bucket" => "minecraft:lava",
        _ => return true,
    };
    let Some(state) = state else {
        return true;
    };
    lv.state_name(state).as_deref() != Some(fluid)
        || lv.state_property(state, "level").is_some_and(|l| l != "0")
}

/// `ItemHelper.extract(storage, filter, 1, false)` for a deployer's empty hand: one of the first
/// stack in contraption `key`'s storage that the deployer's filter (`getFilterFromBE`, carried
/// with its block) passes.
fn take_one(lv: &mut ServerLevel<'_>, key: [i32; 3], local: [i32; 3]) -> Option<ItemStack> {
    let filter = riding_filter(lv, key, local);
    take_passing(lv, key, filter.as_ref())
}

/// `ItemHelper.extract(storage, filter, 1, false)`: one of the first stack contraption `key`
/// carries that `filter` passes.
fn take_passing(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    filter: Option<&Filter>,
) -> Option<ItemStack> {
    extract(&mut *lv.host, lv.dim, key, 1, false, |host, stack| {
        filters::passes(host, filter, stack)
    })
}

/// `getFilterFromBE` of the block at offset `local` of contraption `key`: None when it is empty.
pub(super) fn riding_filter(
    lv: &ServerLevel<'_>,
    key: [i32; 3],
    local: [i32; 3],
) -> Option<create_engine::filter::Filter> {
    HELD.with_borrow(|m| {
        let list = m.get(&home(lv.dim, key))?;
        let (_, d) = list.iter().find(|(o, _)| *o == local)?;
        let engine = d.engine.as_ref()?;
        let tag = engine.get(&crate::glue::logistics::carried::FILTER.into())?;
        filters::filter_from_nbt(&*lv.host, tag)
    })
}

/// The schematic in the filter slot of the deployer at offset `local` of contraption `key`.
fn riding_schematic(lv: &ServerLevel<'_>, key: [i32; 3], local: [i32; 3]) -> Option<ItemStack> {
    let filter = riding_filter(lv, key, local)?;
    let stack = filters::filter_stack(&*lv.host, &filter)?;
    crate::glue::schematics::riding::prints(&*lv.host, &stack).then_some(stack)
}

/// Whether contraption `key` has everything for nothing (`hasUniversalCreativeCrate`): a creative
/// crate that names no item.
fn creative_supply(dim: usize, key: [i32; 3]) -> bool {
    with_carried_storage(dim, key, |list| {
        let mut crates = list.iter().filter(|(_, s)| s.endless());
        crates.any(|(_, s)| s.iter().all(Option::is_none))
    })
    .unwrap_or(false)
}

/// `DeployerMovementBehaviour.activateAsSchematicPrinter` of deployer `a` of contraption `key`: the
/// block `schematic` has at `pos`, for what it costs out of the contraption's storage. Whether it
/// placed a rail or track (`placedTracks`).
pub(super) fn print(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    a: &Actor,
    schematic: &ItemStack,
    pos: [i32; 3],
) -> bool {
    use crate::glue::schematics::riding;
    let dim = lv.dim;
    let Some(piece) = riding::piece(lv, schematic, pos) else {
        return false;
    };
    let own = own_inventory(dim, key);
    let mut taken = Vec::new();
    if !creative_supply(dim, key) {
        let there = reached_stacks(&mut *lv.host, dim, key);
        let has = |held| {
            let pays = riding::pays(&*lv.host, held);
            there.iter().filter(|s| pays(s)).any(|one| {
                let same = there.iter().filter(|s| same_stack(s, one));
                same.map(ItemStack::count).sum::<u32>() >= held.count
            })
        };
        if !piece.takes.iter().all(has) {
            return false;
        }
        for held in &piece.takes {
            let pays = riding::pays(&*lv.host, held);
            match extract(&mut *lv.host, dim, key, held.count, true, |_, s| pays(s)) {
                Some(stack) => taken.push(stack),
                // Two of them asked for the same stack.
                None => {
                    for stack in taken {
                        collect(lv, key, a, stack);
                    }
                    return false;
                }
            }
        }
    }
    if !riding::place(lv, pos, &piece) {
        for stack in taken {
            collect(lv, key, a, stack);
        }
        return false;
    }
    // What it took and what it placed reach the disk together, in whatever columns.
    let cells = [pos].into_iter().chain(piece.other);
    if let Some(anchor) = super::cabins::anchor(dim, key) {
        super::log::touch(dim, cells.chain([anchor]));
    } else if crate::glue::trains::is_cart_key(key) && own_inventory(dim, key) == own {
        super::log::touch_of_cart(dim, cells);
        super::cart_log::moving(dim, key, None);
    }
    piece.stack.is_some_and(|(item, _)| placed_track(lv, &item))
}

/// What a chest minecart has itself, lent with the storage of its structure `key`: that is the
/// cart's own data.
fn own_inventory(dim: usize, key: [i32; 3]) -> Option<Stored> {
    let home = home(dim, key);
    STORAGE.with_borrow(|m| {
        let mut all = m.get(&home)?.iter();
        let own = all.find(|(o, _)| *o == crate::glue::trains::CART_INVENTORY);
        own.map(|(_, stored)| stored.clone())
    })
}

/// What the addon's actor at offset `local` of contraption `key` keeps.
pub(super) fn actor_data(dim: usize, key: [i32; 3], local: [i32; 3]) -> Compound {
    with_held(dim, key, local, |d| d.kept.clone()).unwrap_or_default()
}

/// The addon's actor at offset `local` of contraption `key` keeps `data` from now on: the
/// structure is saved with it when it changed. A cart's is kept only while the cart lends what it
/// carries (its rider's data is the one that is saved).
pub(super) fn set_actor_data(dim: usize, key: [i32; 3], local: [i32; 3], data: Compound) {
    let home = home(dim, key);
    if crate::glue::trains::is_cart_key(key) && !STORAGE.with_borrow(|m| m.contains_key(&home)) {
        return;
    }
    let changed = HELD.with_borrow_mut(|m| {
        let held = m
            .get_mut(&home)
            .and_then(|list| list.iter_mut().find(|(o, _)| *o == local));
        if let Some((_, d)) = held {
            let changed = d.kept != data;
            d.kept = data;
            return changed;
        }
        if data.is_empty() {
            return false;
        }
        let block = BlockData {
            kept: data,
            ..BlockData::default()
        };
        m.entry(home).or_default().push((local, block));
        true
    });
    if changed {
        contents_changed(dim, key);
    }
}

/// Which contraption `key` is, for its addons' actors; each hand of a clock is one.
pub(super) fn contraption_id(dim: usize, key: [i32; 3]) -> crate::api::contraptions::ContraptionId {
    let hand = HAND.with_borrow(|h| h.as_ref()?.iter().min().copied());
    crate::api::contraptions::ContraptionId(home(dim, key), hand)
}

/// `f` on the level an addon's actor of `query` works in.
pub(super) fn in_context<R>(
    host: &mut dyn ServerHost,
    query: &crate::api::contraptions::MovementContext,
    f: impl FnOnce(&mut ServerLevel<'_>) -> R,
) -> Option<R> {
    let dimension = crate::glue::world::level_id(query.dim)?;
    Some(f(&mut ServerLevel {
        host,
        level: query.level,
        dim: query.dim,
        dimension: &dimension,
    }))
}

/// `MovementContext::collect_or_drop`.
pub(crate) fn api_collect(
    host: &mut dyn ServerHost,
    query: &crate::api::contraptions::MovementContext,
    stack: ItemStack,
) {
    in_context(host, query, |lv| {
        collect_at(lv, query.key, Some(query.position), query.motion, stack);
    });
}

/// `MovementContext::block_data`.
pub(crate) fn api_block_data(
    host: &dyn Host,
    query: &crate::api::contraptions::MovementContext,
) -> Option<Compound> {
    carried_data(host, query.dim, query.key, query.local)
}

/// `MovementContext::items`.
pub(crate) fn api_items(
    host: &mut dyn ServerHost,
    query: &crate::api::contraptions::MovementContext,
) -> Vec<ItemStack> {
    reached_stacks(host, query.dim, query.key)
}

/// `MovementContext::extract_item`.
pub(crate) fn api_extract(
    host: &mut dyn ServerHost,
    query: &crate::api::contraptions::MovementContext,
    amount: u32,
    exact: bool,
    test: &mut dyn FnMut(&ItemStack) -> bool,
) -> Option<ItemStack> {
    extract(host, query.dim, query.key, amount, exact, |_, stack| {
        test(stack)
    })
}

/// `MovementContext::insert_item`.
pub(crate) fn api_insert(
    host: &mut dyn ServerHost,
    query: &crate::api::contraptions::MovementContext,
    stack: ItemStack,
) -> Option<ItemStack> {
    let kept = stack.clone();
    in_context(host, query, |lv| {
        store_as(lv, query.key, stack, Fill::Stacked)
    })
    .unwrap_or(Some(kept))
}

/// `MovementContext::own_items`.
pub(crate) fn api_own_items(query: &crate::api::contraptions::MovementContext) -> Option<Slots> {
    own_items(query.dim, query.key, query.local)
}

/// `MovementContext::set_own_item`.
pub(crate) fn api_set_own_item(
    query: &crate::api::contraptions::MovementContext,
    slot: usize,
    stack: Option<ItemStack>,
) -> bool {
    set_own_slot(query.dim, query.key, query.local, slot, stack)
}

/// `MovementContext::set_block_data`.
pub(crate) fn api_set_block_data(
    query: &crate::api::contraptions::MovementContext,
    data: Compound,
) -> bool {
    let changed = with_held(query.dim, query.key, query.local, |d| {
        let held = d.data.as_mut().filter(|_| d.block.is_none())?;
        let mut data = data;
        // Its type is its block's.
        data.remove(&"id".into());
        let changed = *held != data;
        *held = data;
        Some(changed)
    });
    let changed = changed.flatten();
    if changed == Some(true) {
        tanks_changed(query.dim, query.key);
    }
    changed.is_some()
}

/// Whether the addon's actor called now has the tank at offset `local` (`getStorage().getFluids()`):
/// one of its own clock hand, without a kind of its own.
fn actor_reaches(local: [i32; 3], tank: &CarriedTank) -> bool {
    in_reach(local) && tank.reached(create_engine::mounted_fluids::DEFAULT_KIND)
}

/// `MovementContext::fluids`.
pub(crate) fn api_fluids(
    host: &dyn Host,
    query: &crate::api::contraptions::MovementContext,
) -> Vec<FluidStack> {
    fluids_in(host, &carried_tanks_at(query.dim, query.key), actor_reaches)
}

/// The fluid in each of `tanks` that `reaches` and that isn't empty.
pub(crate) fn fluids_in(
    host: &dyn Host,
    tanks: &[([i32; 3], CarriedTank)],
    reaches: impl Fn([i32; 3], &CarriedTank) -> bool,
) -> Vec<FluidStack> {
    (tanks.iter())
        .filter(|(o, t)| reaches(*o, t))
        .filter_map(|(_, t)| {
            let tank = t.mounted().tank;
            crate::glue::fluids::handler::stack_of(host, tank.fluid?, tank.amount)
        })
        .collect()
}

/// `MovementContext::drain_fluid`.
pub(crate) fn api_drain(
    host: &dyn Host,
    query: &crate::api::contraptions::MovementContext,
    fluid: &FluidStack,
) -> u32 {
    let mut tanks = carried_tanks_at(query.dim, query.key);
    let drained = drain_from(host, &mut tanks, fluid, actor_reaches);
    if drained > 0 {
        write_tanks(query.dim, query.key, tanks);
    }
    drained
}

/// Takes up to `fluid.amount` of `fluid` out of those of `tanks` that `reaches`: how much.
pub(crate) fn drain_from(
    host: &dyn Host,
    tanks: &mut [([i32; 3], CarriedTank)],
    fluid: &FluidStack,
    reaches: impl Fn([i32; 3], &CarriedTank) -> bool,
) -> u32 {
    let resource = crate::platform::FluidResource::of(fluid);
    let Some(engine) = crate::glue::fluids::handler::fluid_of(host, &resource) else {
        return 0;
    };
    let mut left = fluid.amount;
    for (o, tank) in tanks {
        if reaches(*o, tank) {
            left -= tank.drain(engine, left);
        }
    }
    fluid.amount - left
}

/// Contraption `key` carries `tanks` now, as [`carried_tanks_at`] gave them and in that order.
pub(crate) fn write_tanks(dim: usize, key: [i32; 3], tanks: Vec<([i32; 3], CarriedTank)>) {
    let tanks: Vec<CarriedTank> = tanks.into_iter().map(|t| t.1).collect();
    set_carried_tanks(dim, key, &tanks);
    tanks_changed(dim, key);
}

/// `f` on the held data of the block at offset `local` of contraption `key`, if it holds any.
fn with_held<R>(
    dim: usize,
    key: [i32; 3],
    local: [i32; 3],
    f: impl FnOnce(&mut BlockData) -> R,
) -> Option<R> {
    HELD.with_borrow_mut(|m| {
        let (_, data) = m
            .get_mut(&home(dim, key))?
            .iter_mut()
            .find(|(o, _)| *o == local)?;
        Some(f(data))
    })
}

/// A deployer riding contraption `key` (`DeployerMovementBehaviour`): at a block it reaches
/// (`at`), or (None) at the block its fake player breaks, 20 ticks after its last punch
/// (`tick`). At a block it reaches, an empty hand takes an item from the contraption's storage
/// (`tryGrabbingItem`), unless a schematic in its filter slot has it [`print`]; a using deployer
/// does nothing where `shouldActivate` says no; its fake player acts as a standing deployer's from where the deployer is now (`activate`), and then
/// what it holds that its filter refuses, and what it ended with besides, goes into the storage
/// or drops (`tryDisposeOfExcess`). Whether it stalls the contraption (its fake player breaks a
/// block).
fn deploy(lv: &mut ServerLevel<'_>, key: [i32; 3], a: &Actor, at: Option<[i32; 3]>) -> bool {
    use create_engine::deployer::Mode;
    let dim = lv.dim;
    // Its deployer is out of [`HELD`] while it works and back before the items it collected go
    // into the storage.
    let Some(mut d) = with_held(dim, key, a.local, |data| data.deployer.take()).flatten() else {
        return false;
    };
    let hand = |d: &create_engine::deployer::Deployer| {
        (d.held.clone(), d.held_damage, d.held_components.clone())
    };
    let was = hand(&d);
    let put_back = |d| {
        let changed = hand(&d) != was;
        with_held(dim, key, a.local, |data| data.deployer = Some(d));
        if changed {
            contents_changed(dim, key);
        }
    };
    let Some(pos) = at.or(d.breaking.map(|b| b.0)) else {
        put_back(d);
        return false;
    };
    let schematic = riding_schematic(lv, key, a.local);
    if at.is_some()
        && d.held.is_none()
        && schematic.is_none()
        && let Some(s) = take_one(lv, key, a.local)
    {
        crate::glue::processing::set_deployer_held(&*lv.host, &mut d, Some(&s));
    }
    let facing = actors::posed_facing(a.facing, &a.turns);
    let mut stall = false;
    let mut other = Vec::new();
    if d.mode == Mode::Punch || deployer_should_use(lv, d.held.as_ref(), pos) {
        // The deployer two back from the block it reaches, as `context.position - facing × 2`.
        let back = facing.offset().map(|v| v.saturating_mul(2));
        let origin = saturating_sub(pos, back);
        let before = d.held.clone();
        let punched = (d.mode == Mode::Punch).then(|| {
            let lo = pos.map(|v| f64::from(v) - 0.25);
            let hi = pos.map(|v| f64::from(v) + 1.25);
            let items: Vec<u32> = lv.items_in(lo, hi).iter().map(|i| i.entity.id()).collect();
            (lo, hi, lv.block_state(pos), items)
        });
        d.look = create_engine::deployer::Look::riding(a.facing, &a.turns, CARRIER.get());
        let printed = schematic.map(|s| print(lv, key, a, &s, pos));
        if printed.is_none() {
            other = crate::glue::processing::activate_deployer(
                lv,
                origin,
                facing,
                &mut d,
                a.breaker_id,
            );
        }
        let make = |id: &str, n| crate::glue::processing::stacks::stack(&*lv.host, id, n);
        let filter = riding_filter(lv, key, a.local);
        let refused = crate::glue::processing::deployer_held_stack(&d, make)
            .is_some_and(|s| !filters::passes_on(lv.host, filter.as_ref(), &s));
        for s in d.dispose_of_excess(!refused) {
            other.extend(crate::glue::processing::deployer_item_stack(&s, |id, n| {
                crate::glue::processing::stacks::stack(&*lv.host, id, n)
            }));
        }
        stall = d.breaking.is_some();
        // `checkForTrackPlacementAdvancement`: on a cart or a train, a rail or track it placed
        // (`placedTracks`) gives its placer `SELF_DEPLOYING`.
        let placed = printed.unwrap_or_else(|| {
            before.as_ref().is_some_and(|(item, n)| {
                d.held.as_ref().is_none_or(|(i, m)| i != item || m < n) && placed_track(lv, item)
            })
        });
        if ON_VEHICLE.get() && placed {
            let owner = with_held(dim, key, a.local, |data| {
                crate::glue::advancements::carried_owner(data.engine.as_ref()?)
            })
            .flatten();
            if let Some(p) = owner.and_then(|u| lv.host.player(u)) {
                crate::glue::advancements::award(&mut *lv.host, p, "self_deploying");
            }
        }
        // `tryHarvestBlock`: the broken block's drops go into the fake player's inventory
        // (the game's break drops them where the block was): the items its break spawned.
        if let Some((lo, hi, block, items)) = punched
            && lv.block_state(pos) != block
        {
            for drop in lv.items_in(lo, hi) {
                if !items.contains(&drop.entity.id()) {
                    other.push(drop.stack.clone());
                    lv.set_dropped(&drop, None, [0.0; 3]);
                }
            }
        }
    }
    put_back(d);
    for s in other {
        collect(lv, key, a, s);
    }
    stall
}

/// Whether `item` places a rail or a track (`IBaseRailBlockExtension`, `ITrackBlock`).
fn placed_track(lv: &ServerLevel<'_>, item: &str) -> bool {
    let Some(key) = item_key_of(lv, item) else {
        return false;
    };
    if crate::glue::trains::tracks::is_track_item_key(lv.host, key) {
        return true;
    }
    let Some(block) = lv.host.item_block(key) else {
        return false;
    };
    crate::glue::block_in_tag(lv.host.tags(), block, "minecraft:rails") == Some(true)
}

/// The plough's hoe on the block a ray down from the block's centre hits (it, if it has a
/// shape, else the one below: `PloughMovementBehaviour.visitNewPosition`), used by a fake
/// player of the mod's own (`PloughFakePlayer`), looking down at its top.
fn till(lv: &mut ServerLevel<'_>, p: [i32; 3]) {
    let Some(above) = checked_add(p, [0, 1, 0]) else {
        return;
    };
    let outline = lv
        .block_state(above)
        .and_then(|s| {
            crate::glue::block_shape(lv.level, &*lv.host, s, above, BlockShapeKind::Outline)
        })
        .unwrap_or_default();
    let target = if outline.is_empty() { p } else { above };
    let Some(hoe) = stack_of(lv, "minecraft:diamond_hoe") else {
        return;
    };
    let Some(player) = plough_player(lv) else {
        return;
    };
    let top = [
        f64::from(target[0]) + 0.5,
        f64::from(target[1]) + 1.0,
        f64::from(target[2]) + 0.5,
    ];
    let eye = [top[0], top[1] + 0.5, top[2]];
    let hit = BlockHit::new(top, [0, 1, 0], false);
    let action = PlayerAction::UseOn {
        hand: Hand::Main,
        pos: target,
        hit,
    };
    let setup = PlayerActionSetup::new(Some(hoe), eye, 0.0, 90.0, false);
    if player
        .perform_action_scoped(&mut *lv.host, action, setup)
        .is_err()
    {
        crate::create_log!("[create] the plough's hoe action at {target:?} was refused");
    }
}

/// The UUID of the plough's fake player.
const PLOUGH_PLAYER: u128 = 0x9e2f_aded_cafe_4ec2_c314_dad1_29ae_971e;

fn plough_player(lv: &mut ServerLevel<'_>) -> Option<crate::platform::PlayerRef> {
    lv.host.fake_player(lv.level, PLOUGH_PLAYER, "Plough")
}

/// The highest `age` of the block of `state`, as its definition has them.
fn oldest(host: &dyn crate::platform::Host, state: crate::platform::BlockState) -> Option<u8> {
    use crate::platform::BlockMetadata as _;
    let states = host.block_states();
    let properties = states.state_definition(state.block()).ok()?;
    let ages = properties.iter().find(|p| p.name == "age")?.values;
    ages.iter().filter_map(|v| v.parse().ok()).max()
}

/// `HarvesterMovementBehaviour.visitNewPosition` on the server.
fn harvest(lv: &mut ServerLevel<'_>, key: [i32; 3], a: &Actor, p: [i32; 3]) {
    let Some((name, props, reached)) = reached(lv, p) else {
        return;
    };
    let rules = config::rules();
    let spared = lv.in_tag(p, "create:non_harvestable");
    let Some((replant, shears, _chance)) = actors::harvest(&reached, spared, &rules) else {
        return;
    };
    let cut = actors::cut(&reached, rules.harvester_replants);
    let tool = shears.then(|| stack_of(lv, "minecraft:shears")).flatten();
    let own = lv
        .block_state(p)
        .and_then(|s| super::own_item(&*lv.host, s))
        .map(|i| i.name(&*lv.host));
    let drops = break_block(lv, p, tool.as_ref());
    let mut seed = actors::planted_by(&name)
        .or(own.as_deref())
        .filter(|_| replant);
    for stack in drops {
        let mut stack = Some(stack);
        if let Some(s) = &stack
            && seed.is_some_and(|i| item_id(lv, s) == i)
        {
            stack = stack.and_then(|s| {
                let n = s.count();
                s.shrink(1).filter(|_| n > 1)
            });
            seed = None;
        }
        if let Some(stack) = stack {
            collect(lv, key, a, stack);
        }
    }
    if let actors::Cut::Age(n) = cut {
        let p2: Vec<(String, String)> = props
            .into_iter()
            .map(|(k, v)| {
                if k == "age" {
                    (k, n.to_string())
                } else {
                    (k, v)
                }
            })
            .collect();
        let p2: Vec<(&str, &str)> = p2.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        // `cutCrop.canSurvive(world, pos) ? cutCrop : AIR`. The lower half of a plant of two goes
        // with its upper half (`DoublePlantBlock.updateShape`), here only after this.
        if !p2.contains(&("half", "upper"))
            && let Some(id) = super::state_with(&*lv.host, &name, &p2)
            && let Some(state) = super::unnum(id)
            && lv.level.can_survive(&*lv.host, p, state) == Ok(true)
        {
            lv.set_num(p, id, update_all());
        }
    }
}

/// A roller's `tryFill` placing: one item its filter passes out of the contraption's storage
/// (`ItemHelper.extract(..., 1, false)`), its block set (`setBlockAndUpdate`; air with no
/// filter or one that is no block item, `getStateToPaveWith`).
pub(super) fn pave(lv: &mut ServerLevel<'_>, key: [i32; 3], a: &Actor, p: [i32; 3]) {
    let filter = a.filter.as_ref();
    let state = filter
        .and_then(|f| pave_state(lv, f.id()))
        .or_else(|| super::state_with(&*lv.host, "minecraft:air", &[]));
    let Some(state) = state else {
        return;
    };
    let taken = take_passing(lv, key, filter);
    if taken.is_some() {
        lv.set_num(p, state, update_all());
    }
}

// ---------------------------------------------------------------------------------------------
// Portable storage interfaces

/// The stationary interfaces a moving one may reach this tick, read out of the world: each one's
/// interface kind and identity, facing and timer; written back after.
struct Interfaces {
    interface: create_engine::mounted_fluids::Interface,
    found: Vec<(
        [i32; 3],
        Dir,
        create_engine::mounted_fluids::Interface,
        create_engine::psi::Stationary,
    )>,
}

impl create_engine::psi::World for Interfaces {
    fn interface_at(
        &self,
        pos: [i32; 3],
        facing: Dir,
        interface: create_engine::mounted_fluids::Interface,
    ) -> bool {
        self.found.iter().any(|(p, f, kind, s)| {
            *p == pos
                && *f == facing.opposite()
                && *kind == interface
                && *kind == self.interface
                && !s.powered
        })
    }
    fn stationary(&mut self, pos: [i32; 3]) -> Option<&mut create_engine::psi::Stationary> {
        self.found
            .iter_mut()
            .find(|(p, _, kind, _)| *p == pos && *kind == self.interface)
            .map(|e| &mut e.3)
    }
}

/// A moving interface's tick (`PortableStorageInterfaceMovement`) against the stationary
/// interfaces at its block, the one beyond and the one it works with; whether it stalls.
fn tick_interface(lv: &ServerLevel<'_>, key: [i32; 3], a: &mut Actor, position: [f64; 3]) -> bool {
    use create_engine::mounted_fluids::Interface;
    let dim = lv.dim;
    let Kind::Interface {
        fluid,
        identity,
        kind,
    } = a.kind
    else {
        return false;
    };
    let interface = Interface::scoped(fluid, identity, kind);
    let grid = position.map(|v| v.floor() as i32);
    let mut near = vec![grid];
    near.extend(actors::facing_if_valid(a.facing, &a.turns).map(|f| add(grid, f.offset())));
    near.extend(a.interface.working);
    let mut world = Interfaces {
        interface,
        found: Vec::new(),
    };
    for p in near {
        let state = lv.block(p);
        let actual = states::state(state);
        let found = with_world(|w| {
            let (b, info) = w.table.get(state)?;
            let fluid = match b {
                Block::PortableStorageInterface => false,
                Block::PortableFluidInterface => true,
                _ => return None,
            };
            let interface = actual
                .map(|s| super::mounted_fluids::interface_of_state(&*lv.host, s, fluid))
                .unwrap_or_else(|| Interface::new(fluid, 0));
            Some((p, info.facing?, interface, *w.dims[dim].psis.get(&p)?))
        })
        .flatten();
        if let Some(e) = found
            && !world.found.iter().any(|x| x.0 == p)
        {
            world.found.push(e);
        }
    }
    a.interface.part = match super::lifts::hand_of(dim, key, a.local) {
        None => 0,
        Some(super::lifts::Hand::First) => 1,
        Some(super::lifts::Hand::Minute) => 2,
    };
    let stalled = a.tick_interface(position, &mut world, key);
    with_world(|w| {
        let d = &mut w.dims[dim];
        for (p, _, _, s) in world.found {
            let was = d.psis.get(&p).copied();
            if was == Some(s) {
                continue;
            }
            if was.is_some_and(|w| w.is_connected()) != s.is_connected() {
                d.analog_checks.push(p);
            }
            if was.is_some_and(|w| w.connected.is_none()) && s.connected.is_some() {
                // `startTransferringTo` → `updateNeighborsAt`: a chute under it looks again.
                d.chute_pulls.wake([p[0], p[1] - 1, p[2]]);
            }
            d.psis.insert(p, s);
            if !d.psi_running.contains(&p) {
                d.psi_running.push(p);
            }
        }
    });
    stalled
}

/// The contraption an interface of kind `kind` at `pos` hands its storage to now
/// (`canTransfer`), if any: whatever reaches the interface reaches that storage.
fn interface_connected(lv: &ServerLevel<'_>, pos: [i32; 3], kind: Block) -> Option<[i32; 3]> {
    if lv.create_block(pos) != Some(kind) {
        return None;
    }
    with_world(|w| w.dims[lv.dim].psis.get(&pos)?.can_transfer()).flatten()
}

/// The blocks whose storage the interface at `pos` reaches, where it is connected to one hand of a
/// clock, which is a contraption of its own; None for all its contraption carries.
pub(super) fn interface_reach(dim: usize, pos: [i32; 3]) -> Option<HashSet<[i32; 3]>> {
    use super::lifts::{Hand, hand_blocks};
    let s = with_world(|w| w.dims[dim].psis.get(&pos).copied()).flatten()?;
    let hand = match s.part {
        1 => Hand::First,
        2 => Hand::Minute,
        _ => return None,
    };
    hand_blocks(dim, s.connected?, hand)
}

/// Which of the carried tanks ([`carried_tanks`]) of contraption `key` are of its blocks `reach`.
pub(super) fn tanks_within(
    dim: usize,
    key: [i32; 3],
    reach: Option<&HashSet<[i32; 3]>>,
) -> Vec<usize> {
    let tanks = carried_tanks_at(dim, key).into_iter().enumerate();
    tanks
        .filter(|(_, (o, _))| reach.is_none_or(|r| r.contains(o)))
        .map(|(i, _)| i)
        .collect()
}

/// The fluid tanks contraption `key` carries (`MountedStorageManager.getFluids`: Create's
/// multiblock tanks and registered addon tanks, in carried order), copied.
pub(crate) fn carried_tanks(dim: usize, key: [i32; 3]) -> Vec<CarriedTank> {
    carried_tanks_option(dim, key).unwrap_or_default()
}

/// As [`carried_tanks`], None when the contraption has no carried block data at all.
fn carried_tanks_option(dim: usize, key: [i32; 3]) -> Option<Vec<CarriedTank>> {
    HELD.with_borrow(|m| m.contains_key(&home(dim, key)))
        .then(|| {
            carried_tanks_at(dim, key)
                .into_iter()
                .map(|t| t.1)
                .collect()
        })
}

/// As [`carried_tanks`], each with the offset of its block.
pub(crate) fn carried_tanks_at(dim: usize, key: [i32; 3]) -> Vec<([i32; 3], CarriedTank)> {
    HELD.with_borrow(|m| {
        let mut out = Vec::new();
        for (o, d) in m.get(&home(dim, key)).into_iter().flatten() {
            if let Some(multi) = d.tank {
                out.push((*o, CarriedTank::Create(multi)));
            }
            out.extend(creative_tank(d.block, d.engine.as_ref()).map(|t| (*o, t)));
            if let Some(mounted) = &d.mounted {
                for tank in &mounted.tanks {
                    let block = mounted.block.clone();
                    out.push((*o, CarriedTank::Addon { block, tank: *tank }));
                }
            }
        }
        out
    })
}

/// The tanks contraption `key` carries, written.
pub(crate) fn set_carried_tanks(dim: usize, key: [i32; 3], to: &[CarriedTank]) {
    HELD.with_borrow_mut(|m| {
        let Some(list) = m.get_mut(&home(dim, key)) else {
            return;
        };
        let mut i = 0;
        for (_, d) in list.iter_mut() {
            if d.tank.is_some() {
                if let Some(CarriedTank::Create(multi)) = to.get(i) {
                    d.tank = Some(*multi);
                }
                i += 1;
            }
            i += usize::from(d.block == Some(Block::CreativeFluidTank));
            if let Some(mounted) = &mut d.mounted {
                for tank in &mut mounted.tanks {
                    if let Some(CarriedTank::Addon { tank: now, .. }) = to.get(i) {
                        *tank = *now;
                    }
                    i += 1;
                }
            }
            if let Some(mounted) = &d.mounted {
                let data = d.data.get_or_insert_with(Compound::new);
                super::mounted_fluids::sync_fluids(data, mounted);
            }
        }
    });
}

/// The storage kind a fluid interface at `pos` (Create's or an alias) reaches, None for any
/// other block.
fn pfi_scope(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<u32> {
    if lv.create_block(pos) != Some(Block::PortableFluidInterface) {
        return None;
    }
    let state = lv.block_state(pos)?;
    Some(super::mounted_fluids::interface_kind_state(
        &*lv.host, state,
    ))
}

/// A portable fluid interface at `pos` as a smart observer's or threshold switch's fluid handler
/// (`PortableFluidInterfaceBlockEntity.capability`): the tanks of the contraption it is connected
/// to (`MountedStorageManager.getFluids`), else one tank of no capacity (`createEmptyHandler`);
/// None for any other block.
pub fn pfi_tanks(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<Vec<create_engine::observe::TankSlot>> {
    use create_engine::observe::TankSlot;
    let kind = pfi_scope(lv, pos)?;
    let empty = || vec![TankSlot::of(None, 0)];
    let Some(key) = interface_connected(lv, pos, Block::PortableFluidInterface) else {
        return Some(empty());
    };
    Some(
        carried_tanks_option(lv.dim, key).map_or_else(empty, |tanks| {
            let reach = interface_reach(lv.dim, pos);
            tanks_within(lv.dim, key, reach.as_ref())
                .into_iter()
                .map(|i| &tanks[i])
                .filter(|m| m.reached(kind))
                .map(|m| {
                    let view = m.mounted();
                    TankSlot::of(
                        view.tank.fluid.map(|f| (f, view.tank.amount)),
                        view.capacity,
                    )
                })
                .collect::<Vec<_>>()
        }),
    )
}

/// A portable fluid interface at `pos` as a pump's end (`InterfaceFluidHandler.drain`, simulated):
/// what the tanks of the contraption it is connected to give, up to `amount` of the first fluid
/// in them; Some(None) when it is connected to nothing, None for any other block.
pub fn pfi_offer(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    amount: u32,
    only: Option<create_engine::tank::Fluid>,
) -> Option<Option<(create_engine::tank::Fluid, u32)>> {
    let kind = pfi_scope(lv, pos)?;
    let Some(key) = interface_connected(lv, pos, Block::PortableFluidInterface) else {
        return Some(None);
    };
    let offer = carried_tanks_option(lv.dim, key).and_then(|tanks| {
        let reach = interface_reach(lv.dim, pos);
        let mine = tanks_within(lv.dim, key, reach.as_ref());
        let view: Vec<_> = mine.iter().map(|i| tanks[*i].mounted()).collect();
        create_engine::mounted_fluids::offer(&view, only, amount, kind)
    });
    Some(offer)
}

/// FluidNetwork keeps a portable source engaged while its frontier is live.
pub fn pfi_keep_flow(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    if pfi_scope(lv, pos).is_some()
        && interface_connected(lv, pos, Block::PortableFluidInterface).is_some()
    {
        psi_transferred(lv.dim, pos);
    }
}

/// What a pump drew from a portable fluid interface leaves the contraption's tanks
/// (`InterfaceFluidHandler.drain`): `amount` of their first fluid, tank by tank.
pub fn pfi_drain(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    amount: u32,
    fluid: create_engine::tank::Fluid,
) -> u32 {
    let Some(kind) = pfi_scope(lv, pos) else {
        return 0;
    };
    let Some(key) = interface_connected(lv, pos, Block::PortableFluidInterface) else {
        return 0;
    };
    let Some(mut tanks) = carried_tanks_option(lv.dim, key) else {
        return 0;
    };
    let mine = tanks_within(lv.dim, key, interface_reach(lv.dim, pos).as_ref());
    let mut views: Vec<_> = mine.iter().map(|i| tanks[*i].mounted()).collect();
    let took = create_engine::mounted_fluids::drain(&mut views, fluid, amount, kind);
    if took > 0 {
        for (i, view) in mine.iter().zip(&views) {
            tanks[*i].set_contents(view.tank);
        }
        set_carried_tanks(lv.dim, key, &tanks);
        tanks_changed(lv.dim, key);
        psi_transferred(lv.dim, pos);
        if !views.iter().any(|v| v.endless) {
            let good = trades::Good::Fluid(fluid);
            trades::through(lv.dim, key, pos, good, -i64::from(took));
        }
    }
    took
}

/// A pump filling a portable fluid interface (`InterfaceFluidHandler.fill`): into the tanks of
/// the contraption it is connected to, tank by tank (`CombinedTankWrapper`); how much went in.
/// None for any other block.
pub fn pfi_fill(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    fluid: create_engine::tank::Fluid,
    amount: u32,
) -> Option<u32> {
    pfi_fill_action(lv, pos, fluid, amount, true)
}

pub fn pfi_fill_action(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    fluid: create_engine::tank::Fluid,
    amount: u32,
    execute: bool,
) -> Option<u32> {
    let kind = pfi_scope(lv, pos)?;
    let Some(key) = interface_connected(lv, pos, Block::PortableFluidInterface) else {
        return Some(0);
    };
    let Some(mut tanks) = carried_tanks_option(lv.dim, key) else {
        return Some(0);
    };
    let mine = tanks_within(lv.dim, key, interface_reach(lv.dim, pos).as_ref());
    let mut views: Vec<_> = mine.iter().map(|i| tanks[*i].mounted()).collect();
    let took = create_engine::mounted_fluids::fill(&mut views, fluid, amount, kind, |i| {
        super::mounted_fluids::accepts_tank(&*lv.host, &tanks[mine[i]], fluid)
    });
    if execute && took > 0 {
        for (i, view) in mine.iter().zip(&views) {
            tanks[*i].set_contents(view.tank);
        }
        set_carried_tanks(lv.dim, key, &tanks);
        tanks_changed(lv.dim, key);
        psi_transferred(lv.dim, pos);
        if !views.iter().any(|v| v.endless) {
            let good = trades::Good::Fluid(fluid);
            trades::through(lv.dim, key, pos, good, i64::from(took));
        }
    }
    Some(took)
}

/// As much of `amount` of `fluid` as contraption `key` has room for goes into its tanks, or as it
/// has comes out; how much that was.
pub(crate) fn change_fluid(
    lv: &ServerLevel<'_>,
    key: [i32; 3],
    fluid: create_engine::tank::Fluid,
    amount: u32,
    fill: bool,
) -> u32 {
    let Some(mut tanks) = carried_tanks_option(lv.dim, key).filter(|_| amount > 0) else {
        return 0;
    };
    let mut left = amount;
    for tank in tanks.iter_mut().filter(|t| !t.mounted().endless) {
        left -= if fill {
            let accepts = super::mounted_fluids::accepts_tank(&*lv.host, tank, fluid);
            tank.fill(fluid, left, accepts)
        } else {
            tank.drain(fluid, left)
        };
    }
    if left < amount {
        set_carried_tanks(lv.dim, key, &tanks);
        tanks_changed(lv.dim, key);
    }
    amount - left
}

/// Whether a fixed portable interface, for items or fluids, stands at `pos`
/// (`PortableStorageInterfaceBlockEntity`).
pub fn is_interface(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    matches!(
        lv.create_block(pos),
        Some(Block::PortableStorageInterface | Block::PortableFluidInterface)
    )
}

/// `onContentTransferred`: the connection holds `getTransferTimeout` ticks more.
pub(super) fn psi_transferred(dim: usize, pos: [i32; 3]) {
    crate::glue::advancements::award_later(dim, pos, "portable_storage_interface");
    with_world(|w| {
        let d = &mut w.dims[dim];
        if let Some(s) = d.psis.get_mut(&pos) {
            s.on_content_transferred();
            if let Some(key) = s.can_transfer() {
                super::cart_log::moving(dim, key, Some(pos));
            }
        }
        if !d.psi_running.contains(&pos) {
            d.psi_running.push(pos);
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Rollers and contraption controls in the world

/// The roller at `pos`: its state and facing.
fn roller_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<(u32, Dir)> {
    let state = lv.block(pos);
    match create_info(state) {
        Some((Block::MechanicalRoller, i)) => Some((state, i.facing?)),
        _ => None,
    }
}

/// The filter of the contraption controls or roller at `pos`.
pub(crate) fn mounted_filter(dim: usize, pos: [i32; 3], roller: bool) -> actors::Filter {
    with_world(|w| {
        let d = &w.dims[dim];
        if roller {
            d.rollers.get(&pos).and_then(|r| r.0.clone())
        } else {
            d.controls.get(&pos).and_then(|c| c.filter.clone())
        }
    })
    .flatten()
}

/// `ContraptionControlsBlockEntity`'s filter predicate: an item in `create:contraption_controlled`,
/// another mod's included.
fn controls_take(host: &dyn Host, item: &str) -> bool {
    crate::glue::processing::stacks::item_tagged(host, item, "create:contraption_controlled")
        || CONTROLLED
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|i| i == item)
}

/// Items other mods let the controls take as their filter as if they were in
/// `create:contraption_controlled` (`create::api::contraptions::controlled`), which a mod can't
/// add to in Sunrise. In the order they were given; each game's registration starts anew.
static CONTROLLED: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());

/// Lets the controls take `item` as their filter ([`CONTROLLED`]); a second call changes nothing.
pub(crate) fn add_controlled(item: &str) {
    let mut items = CONTROLLED.write().unwrap_or_else(|e| e.into_inner());
    if !items.iter().any(|i| i == item) {
        items.push(item.to_owned());
    }
}

/// A game's registration begins: no other mod's item is taken yet ([`CONTROLLED`]).
pub(crate) fn reset_controlled() {
    super::addon::reset();
    super::mounted_fluids::reset();
    CONTROLLED
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

/// Whether the filter slot of contraption controls or a `roller` takes `item`
/// (`FilteringBehaviour.setFilter`'s predicate: `create:contraption_controlled`,
/// `isValidMaterial`); an empty hand always empties it.
pub(crate) fn mounted_takes(lv: &ServerLevel<'_>, roller: bool, item: Option<&str>) -> bool {
    match item {
        None => true,
        Some(i) if roller => valid_pave_material(lv, i),
        Some(i) => controls_take(&*lv.host, i),
    }
}

/// `FilteringBehaviour.setFilter` on the contraption controls or roller at `pos`, with a filter it
/// takes ([`mounted_takes`]); a roller's is shared with the rollers in line.
pub(crate) fn set_mounted_filter(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    roller: bool,
    filter: actors::Filter,
) {
    let dim = lv.dim;
    with_world(|w| {
        let d = &mut w.dims[dim];
        if roller {
            d.rollers.entry(pos).or_default().0 = filter;
        } else {
            d.controls.entry(pos).or_default().filter = filter;
        }
    });
    crate::glue::logistics::show_held_filter(lv, pos);
    if roller {
        if let Some((state, facing)) = roller_at(lv, pos) {
            share_roller(lv, pos, state, facing);
        }
    } else {
        super::actor_draw::sync_controls(lv, pos);
    }
    mark_pos_unsaved(dim, pos);
}

/// `acceptSharedValues`: the roller at `pos` takes another's mode, and its filter if the slot
/// takes it. A filter item it held falls there, where Create loses it.
fn accept_shared(lv: &mut ServerLevel<'_>, pos: [i32; 3], (filter, mode): RollerSettings) {
    let dim = lv.dim;
    let takes = mounted_takes(lv, true, filter.as_ref().map(Filter::id));
    let old = with_world(|w| {
        let held = w.dims[dim].rollers.entry(pos).or_default();
        held.1 = mode;
        takes.then(|| std::mem::replace(&mut held.0, filter))
    })
    .flatten();
    if let Some(old) = old {
        drop_filter(dim, pos, old);
    }
    crate::glue::logistics::show_held_filter(lv, pos);
    mark_pos_unsaved(dim, pos);
}

/// `shareValuesToAdjacent`: the rollers in line across its facing, of the same state, up to 99
/// each way, take its filter and mode.
fn share_roller(lv: &mut ServerLevel<'_>, pos: [i32; 3], state: u32, facing: Dir) {
    let dim = lv.dim;
    let Some(v) = with_world(|w| w.dims[dim].rollers.get(&pos).cloned()).flatten() else {
        return;
    };
    let o = create_engine::display::clockwise(facing).offset();
    for side in [1, -1] {
        for i in 1..100 {
            let p = add(pos, [o[0] * side * i, 0, o[2] * side * i]);
            if lv.block(p) != state {
                break;
            }
            accept_shared(lv, p, v.clone());
        }
    }
    mark_pos_unsaved(dim, pos);
}

/// A roller's mode picked on its value box (`mode`, `onModeChanged`): shared with the rollers
/// in line.
pub(super) fn set_roller_mode(lv: &mut ServerLevel<'_>, pos: [i32; 3], mode: i32) {
    let Some(m) = actors::RollingMode::ALL
        .get(mode.clamp(0, 2) as usize)
        .copied()
    else {
        return;
    };
    let Some((state, facing)) = roller_at(lv, pos) else {
        return;
    };
    let dim = lv.dim;
    with_world(|w| w.dims[dim].rollers.entry(pos).or_default().1 = m);
    share_roller(lv, pos, state, facing);
}

/// After the contraptions moved: rollers placed take a neighbour's settings, contraption
/// controls follow redstone, stationary interfaces read their power and those connected or
/// letting go tick. Nothing runs while none of these has anything to do.
pub(super) fn tick_mounted(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let placed = ROLLERS_PLACED.with_borrow_mut(|r| {
        if r.is_empty() {
            return Vec::new();
        }
        let mine: Vec<[i32; 3]> = r.iter().filter(|e| e.0 == dim).map(|e| e.1).collect();
        r.retain(|e| e.0 != dim);
        mine
    });
    for pos in placed {
        // `searchForSharedValues`: the first roller beside it of the same state.
        let Some((state, facing)) = roller_at(lv, pos) else {
            continue;
        };
        let o = create_engine::display::clockwise(facing).offset();
        for side in [1, -1] {
            let p = add(pos, [o[0] * side, 0, o[2] * side]);
            if lv.block(p) != state {
                continue;
            }
            let Some(v) = with_world(|w| w.dims[dim].rollers.get(&p).cloned()).flatten() else {
                continue;
            };
            accept_shared(lv, pos, v);
            share_roller(lv, pos, state, facing);
            break;
        }
    }
    let Some((mut controls, mut psis, running)) = with_world(|w| {
        let d = &mut w.dims[dim];
        if d.controls_checks.is_empty() && d.psi_checks.is_empty() && d.psi_running.is_empty() {
            return None;
        }
        Some((
            std::mem::take(&mut d.controls_checks),
            std::mem::take(&mut d.psi_checks),
            !d.psi_running.is_empty(),
        ))
    })
    .flatten() else {
        return;
    };
    // A position the checks hold twice is read once.
    controls.sort_unstable();
    controls.dedup();
    psis.sort_unstable();
    psis.dedup();
    for pos in controls {
        let powered = lv.has_neighbor_signal(pos);
        let changed = with_world(|w| {
            w.dims[dim]
                .controls
                .get_mut(&pos)
                .is_some_and(|c| c.powered(powered))
        });
        if changed == Some(true) {
            mark_pos_unsaved(dim, pos);
            super::actor_draw::sync_controls(lv, pos);
        }
    }
    if !psis.is_empty() {
        let powered: Vec<([i32; 3], bool)> = psis
            .into_iter()
            .map(|pos| (pos, lv.has_neighbor_signal(pos)))
            .collect();
        with_world(|w| {
            let d = &mut w.dims[dim];
            let mut running: HashSet<[i32; 3]> = d.psi_running.iter().copied().collect();
            for (pos, powered) in powered {
                let Some(s) = d.psis.get_mut(&pos) else {
                    continue;
                };
                let was = s.can_transfer().is_some();
                s.neighbour_changed(powered);
                if was != s.can_transfer().is_some() {
                    d.analog_checks.push(pos);
                }
                if !s.idle() && running.insert(pos) {
                    d.psi_running.push(pos);
                }
            }
        });
    }
    if !running {
        return;
    }
    let ticked = with_world(|w| {
        let d = &mut w.dims[dim];
        let mut list = std::mem::take(&mut d.psi_running);
        let mut ticked = Vec::new();
        list.retain(|p| {
            let Some(s) = d.psis.get_mut(p) else {
                return false;
            };
            let was = s.is_connected();
            s.tick();
            ticked.push((*p, *s));
            if was != s.is_connected() {
                d.analog_checks.push(*p);
            }
            !s.idle()
        });
        d.psi_running = list;
        ticked
    })
    .unwrap_or_default();
    // Their clients run the timers on, and hear when theirs would be wrong.
    for (p, s) in ticked {
        super::actor_draw::sync_interface(lv, p, &s);
    }
}

/// `RollerBlock.setPlacedBy`: search for a neighbour's shared values at the level's tick,
/// including when a schematic places the roller without a player or block item.
struct RollerPlacement;

#[crate::platform::sunrise_part]
impl BlockPart for RollerPlacement {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut SetPlacedByEvent<'_>) {
        if let Some(dim) = event
            .level
            .dimension()
            .id(&*host)
            .and_then(super::super::world::level_index)
        {
            ROLLERS_PLACED.with_borrow_mut(|r| r.push((dim, event.pos)));
        }
    }
}

struct MountedPart;

#[crate::platform::sunrise_part]
impl BlockPart for MountedPart {
    /// A click on contraption controls or a roller (`useWithoutItem`, `FilteringBehaviour`).
    /// Controls: on the filter slot the held item becomes the kind of actor it switches
    /// (`create:contraption_controlled` only; an empty hand clears it), elsewhere it turns its
    /// kind off or on, with Create's status and click. A roller: on its filter slot the held
    /// block item becomes its pave material (`isValidMaterial`), an empty hand clears it, shared
    /// with the rollers in line; its mode is set on its value box (`interaction::values`).
    fn use_item_on(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            crate::platform::HostSide::Client(host) => return predict_mounted(host, event),
        };
        click_mounted(host, event.state, event.click)
    }
}

/// A click on the controls or a roller on the client: the answer the server's
/// `use_mounted` gives. A roller item held against the roller is left to the server
/// (`RollerBlock` hands it to Catnip's placement helper).
fn predict_mounted(
    host: &mut dyn ClientHost,
    event: &UseItemOnEvent<'_>,
) -> Option<InteractionResult> {
    let click = event.click;
    let (block, info) = crate::glue::client_state(&*host, event.state)?;
    let player = host.player(click.player)?;
    let held = click.stack.map(|s| s.item().name(&*host));
    let roller = block == Block::MechanicalRoller;
    let on_slot = on_mounted_slot(roller, info.facing?, click.pos, click.hit.point);
    block_use::mounted(
        crate::glue::items::is_wrench_opt(held.as_deref()),
        roller,
        on_slot,
        crate::glue::items::sneaking(&*host, player),
        click.stack.is_none(),
    )
    .map(|r| {
        if !roller && (!on_slot || crate::glue::items::sneaking(&*host, player)) {
            super::actor_draw::press_placed(click.pos);
        }
        crate::glue::click_result(r)
    })
}

/// `MountedPart`'s click on the server.
pub(in crate::glue) fn click_mounted(
    host: &mut dyn crate::platform::ServerHost,
    _: crate::platform::BlockState,
    click: &crate::platform::BlockClick<'_>,
) -> Option<InteractionResult> {
    let c = super::clicker(&*host, click);
    super::in_click_level(host, click, |lv| use_mounted(lv, click, &c))?
}

/// Whether `point` is on the filter slot of the roller or the controls at `pos` facing `facing`.
pub(crate) fn on_mounted_slot(roller: bool, facing: Dir, pos: [i32; 3], point: [f64; 3]) -> bool {
    let slot = if roller {
        actors::roller_slot(facing, true)
    } else {
        actors::controls_slot(facing)
    };
    let d2: f64 = (0..3)
        .map(|i| (point[i] - f64::from(pos[i]) - slot.0[i]).powi(2))
        .sum();
    d2.sqrt() < slot.1
}

fn use_mounted(
    lv: &mut ServerLevel<'_>,
    click: &crate::platform::BlockClick<'_>,
    c: &super::Clicker,
) -> Option<InteractionResult> {
    let (pos, point) = (click.pos, click.hit.point);
    let dim = lv.dim;
    let (block, info) = create_info(lv.block(pos))?;
    let facing = info.facing?;
    let roller = block == Block::MechanicalRoller;
    // `ControlsSlot` and `RollerValueBox` have no inactive side: a fake player's click is always
    // the filter's, where a wrench or an arm does nothing (`canShortInteract`).
    if c.fake
        && matches!(
            c.held.as_deref(),
            Some(id) if id == "create:mechanical_arm" || crate::glue::items::is_wrench_id(id)
        )
    {
        return Some(InteractionResult::Success);
    }
    let on_slot = c.fake || on_mounted_slot(roller, facing, pos, point);
    block_use::mounted(
        crate::glue::items::is_wrench_opt(c.held.as_deref()),
        roller,
        on_slot,
        c.sneaking,
        c.held.is_none(),
    )?;
    if !c.sneaking && on_slot {
        set_by_hand(lv, pos, roller, click.hand, c);
        return Some(InteractionResult::Success);
    }
    // ContraptionControlsBlock.useWithoutItem.
    let (on, filter) = with_world(|w| {
        let c = w.dims[dim].controls.entry(pos).or_default();
        let on = c.click();
        (on, c.filter.clone())
    })?;
    controls_status(lv, c.player, pos, filter.as_ref(), on);
    mark_pos_unsaved(dim, pos);
    super::actor_draw::sync_controls(lv, pos);
    Some(InteractionResult::Success)
}

/// `FilteringBehaviour.onShortInteract` on contraption controls or a roller. The predicate refuses
/// every filter item, but a printed one may hold it, which comes back as any other's. A refused
/// click moves nothing: Create gives the old filter item back before it asks, and keeps it too.
fn set_by_hand(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    roller: bool,
    hand: crate::platform::Hand,
    c: &super::Clicker,
) {
    if !mounted_takes(lv, roller, c.held.as_deref()) {
        if let Some(p) = c.player {
            crate::glue::items::action_bar(lv.host, p, "create.logistics.filter.invalid_item");
            filters::deny(lv, p);
        }
        return;
    }
    let Some(player) = c.player else { return };
    let old = mounted_filter(lv.dim, pos, roller);
    filters::swap_filter(lv, player, hand, pos, |lv, filter| {
        set_mounted_filter(lv, pos, roller, filter);
        old
    });
}

/// `ContraptionControlsBlockEntity.sendStatus` and the `controller_click` sound (pitch 1.5 on,
/// 0.8 off).
fn controls_status(
    lv: &mut ServerLevel<'_>,
    player: Option<crate::platform::PlayerRef>,
    at: [i32; 3],
    filter: Option<&Filter>,
    on: bool,
) {
    use crate::platform::Text;
    let state = Text::translate(
        if on {
            "create.contraption.controls.actor_toggle.on"
        } else {
            "create.contraption.controls.actor_toggle.off"
        },
        Vec::new(),
    );
    let name = filter
        .and_then(|f| filters::filter_stack(&*lv.host, f))
        .and_then(|s| lv.host.hover_name(&s).ok());
    let line = match name {
        None => Text::translate("create.contraption.controls.all_actor_toggle", vec![state]),
        Some(name) => Text::translate(
            "create.contraption.controls.specific_actor_toggle",
            vec![name, state],
        ),
    };
    if let Some(p) = player {
        let _ = p.action_bar(&mut *lv.host, line);
    }
    let pitch = if on { 1.5 } else { 0.8 };
    let click = &create_engine::sound::CONTROLLER_CLICK;
    crate::glue::processing::play_entry(
        &mut *lv.host,
        lv.level,
        center(at),
        SoundSource::Blocks,
        click,
        1.0,
        pitch,
    );
}

// ---------------------------------------------------------------------------------------------
// Commands

/// `/create_debug roller <pos> <mode>`: a roller's mode (its value box's scroll), shared with the
/// rollers in line.
fn debug_roller(lv: &mut ServerLevel<'_>, pos: [i32; 3], mode: &str) -> String {
    let Some(m) = actors::RollingMode::read(mode) else {
        return "modes: tunnel_pave, straight_fill, wide_fill".into();
    };
    let Some((state, facing)) = roller_at(lv, pos) else {
        return format!("no roller at {} {} {}", pos[0], pos[1], pos[2]);
    };
    let dim = lv.dim;
    let filter = with_world(|w| {
        let r = w.dims[dim].rollers.entry(pos).or_default();
        r.1 = m;
        r.0.clone()
    })
    .flatten();
    share_roller(lv, pos, state, facing);
    format!(
        "roller {} {} {}: {} {}",
        pos[0],
        pos[1],
        pos[2],
        m.name(),
        filter.map_or("no material".into(), |f| f.describe())
    )
}

/// `/create_debug controls <contraption> <filter|all|block>`: a click on contraption controls
/// carried by the moving contraption keyed at the position (a piston, a gantry carriage's start,
/// a rope pulley, a bearing or windmill, a clockwork bearing, or the block a minecart with a
/// contraption is in) (`ContraptionControlsMovingInteraction.handlePlayerInteraction`; clicking
/// a cart's blocks needs a moving entity). `block` clicks the first contraption controls block
/// it carries, with that block's filter, its status and click sound; a filter names the kind
/// directly.
pub(crate) fn debug_controls(
    lv: &mut ServerLevel<'_>,
    player: Option<crate::platform::PlayerRef>,
    key: [i32; 3],
    filter: Option<actors::Filter>,
) -> String {
    toggle_controls(lv, player, key_at(lv.dim, key), filter, None)
}

/// What the moving structure at `pos` goes by: there, the first of the gantries from it, else
/// the position.
fn key_at(dim: usize, pos: [i32; 3]) -> [i32; 3] {
    let first = with_world(|w| {
        let mut all = w.dims[dim].gantries.iter();
        all.find(|g| g.start == pos).map(|g| g.key())
    });
    first.flatten().unwrap_or(pos)
}

/// A moving structure a player clicked: one an anchor keeps and draws (a piston, rope pulley,
/// bearing, windmill, clock or elevator, or the shaft a gantry carriage started on), by the
/// anchor and the key its contraption is kept under, a cart's, by its contraption entity
/// (and the block the cart is in), or a train's carriage, by its key (`trains::cargo_key`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Clicked {
    Anchored {
        anchor: [i32; 3],
        key: [i32; 3],
    },
    Cart {
        key: [i32; 3],
        rider: crate::platform::EntityRef,
    },
    Carriage {
        key: [i32; 3],
    },
}

impl Clicked {
    fn key(self) -> [i32; 3] {
        match self {
            Clicked::Anchored { key, .. }
            | Clicked::Cart { key, .. }
            | Clicked::Carriage { key } => key,
        }
    }

    /// Who carries the block at offset `local`.
    fn owner(self, dim: usize, local: [i32; 3]) -> Option<super::colliders::Owner> {
        match self {
            Clicked::Anchored { key, .. } => super::moving_seats::owner_at(dim, key, local),
            Clicked::Cart { rider, .. } => super::colliders::owner_of(rider.id()).map(|o| o.1),
            Clicked::Carriage { key } => {
                let (train, car) = crate::glue::trains::carriage_of(key)?;
                Some(super::colliders::Owner::Carriage(train, car))
            }
        }
    }
}

thread_local! {
    /// The id of the [`crate::api::contraptions::register_contraption_use`] callback running,
    /// 0 outside one.
    static USE_CALL: Cell<u64> = const { Cell::new(0) };
    static NEXT_USE_CALL: Cell<u64> = const { Cell::new(0) };
}

/// A `register_contraption_use` callback running: the id its
/// [`crate::api::contraptions::ContraptionRef`] carries, restored when it returns.
pub(super) struct UseCall {
    id: u64,
    previous: u64,
}

impl UseCall {
    pub(super) fn begin() -> Self {
        let id = NEXT_USE_CALL.with(|next| {
            let id = next.get().wrapping_add(1);
            let id = if id == 0 { 1 } else { id };
            next.set(id);
            id
        });
        let previous = USE_CALL.with(|call| call.replace(id));
        Self { id, previous }
    }

    pub(super) fn id(&self) -> u64 {
        self.id
    }
}

impl Drop for UseCall {
    fn drop(&mut self) {
        USE_CALL.with(|call| call.set(self.previous));
    }
}

fn use_call_active(id: u64) -> bool {
    id != 0 && USE_CALL.with(|call| call.get() == id)
}

/// `create::api::contraptions::actors`: the actors of `contraption`, from the same blocks a
/// click on it reads.
pub(crate) fn api_actors(
    host: &mut dyn ServerHost,
    contraption: crate::api::contraptions::ContraptionRef,
) -> Option<Vec<crate::api::contraptions::ContraptionActor>> {
    if !use_call_active(contraption.call) {
        return None;
    }
    let (dim, level, clicked) = (contraption.dim, contraption.level, contraption.clicked);
    let dimension = crate::glue::world::level_id(dim)?;
    if host.level(&dimension) != Some(level) || crate::glue::world::try_with_world(|_| ()).is_none()
    {
        return None;
    }
    let mut lv = ServerLevel {
        host,
        level,
        dim,
        dimension: &dimension,
    };
    let blocks = clicked_blocks(&mut lv, clicked)?;
    let host = &*lv.host;
    Some(
        blocks
            .into_iter()
            .filter_map(|(local, state)| {
                actor_of(host, local, state)
                    .map(|_| crate::api::contraptions::ContraptionActor { local, state })
            })
            .collect(),
    )
}

/// `create::api::contraptions::set_deployer_filters`: sets the filter slot of each deployer
/// actor at one of `locals` in `contraption`'s carried block entities, saving and telling its
/// clients once.
pub(crate) fn api_set_deployer_filters(
    host: &mut dyn ServerHost,
    contraption: crate::api::contraptions::ContraptionRef,
    locals: &[[i32; 3]],
    filter: Option<&ItemStack>,
) -> Option<usize> {
    if !use_call_active(contraption.call) {
        return None;
    }
    let (dim, level, clicked) = (contraption.dim, contraption.level, contraption.clicked);
    let dimension = crate::glue::world::level_id(dim)?;
    if host.level(&dimension) != Some(level) || crate::glue::world::try_with_world(|_| ()).is_none()
    {
        return None;
    }
    // `ItemStack.EMPTY`, which the host's stacks have only as air.
    let filter = filter
        .filter(|stack| crate::glue::processing::stacks::id(&*host, stack) != "minecraft:air")
        .map(|stack| filters::filter_of(&*host, stack));
    // A stack the game can't save as a filter changes nothing.
    let tag = match &filter {
        None => None,
        Some(f) => Some(filters::filter_to_nbt(&*host, f)?),
    };
    let shown = filter
        .as_ref()
        .and_then(|f| filters::filter_stack(&*host, f))
        .map(|s| crate::glue::logistics::items::id_of(&*host, &s));
    let mut lv = ServerLevel {
        host,
        level,
        dim,
        dimension: &dimension,
    };
    clicked_blocks(&mut lv, clicked)?;
    let apply = |key: [i32; 3]| -> usize {
        HELD.with_borrow_mut(|m| {
            let Some(list) = m.get_mut(&home(dim, key)) else {
                return 0;
            };
            let mut count = 0;
            for &local in locals {
                let Some((_, data)) = list.iter_mut().find(|(o, _)| *o == local) else {
                    continue;
                };
                if data.block != Some(Block::Deployer) {
                    continue;
                }
                match &tag {
                    Some(tag) => {
                        data.engine
                            .get_or_insert_with(Compound::new)
                            .insert(crate::glue::logistics::carried::FILTER.into(), tag.clone());
                        let own = data.own.get_or_insert_with(Compound::new);
                        own.insert(crate::glue::logistics::carried::FILTER.into(), tag.clone());
                        match &shown {
                            Some(id) => {
                                own.insert(
                                    crate::glue::logistics::FILTER_SHOWN.into(),
                                    Tag::String(id.as_str().into()),
                                );
                            }
                            None => {
                                own.remove(&crate::glue::logistics::FILTER_SHOWN.into());
                            }
                        }
                    }
                    None => {
                        if let Some(engine) = &mut data.engine {
                            engine.remove(&crate::glue::logistics::carried::FILTER.into());
                        }
                        if let Some(own) = &mut data.own {
                            own.remove(&crate::glue::logistics::carried::FILTER.into());
                            own.remove(&crate::glue::logistics::FILTER_SHOWN.into());
                        }
                    }
                }
                count += 1;
            }
            count
        })
    };
    Some(match clicked {
        Clicked::Carriage { key } => {
            let count = apply(key);
            if count > 0 {
                tanks_changed(dim, key);
            }
            count
        }
        Clicked::Anchored { anchor, key } => {
            let count = apply(key);
            if count > 0 {
                mark_pos_unsaved(dim, key);
                super::draw::reshow_entities(&mut lv, Anchor { at: anchor, key });
            }
            count
        }
        Clicked::Cart { rider, .. } => {
            crate::glue::trains::with_cart_held(&mut lv, rider, |_, key| apply(key))?
        }
    })
}

/// The shaft the gantry kept under `key` started on ([`Clicked::Anchored`]'s anchor); None for
/// any other structure.
pub(super) fn gantry_shaft(dim: usize, key: [i32; 3]) -> Option<[i32; 3]> {
    with_world(|w| {
        let mut all = w.dims[dim].gantries.iter();
        all.find(|g| g.key() == key).map(|g| g.start_shaft())
    })
    .flatten()
}

/// A player's click on the block at offset `local` of the structure the client drew for
/// `anchor`, a gantry's key or a block (`ContraptionInteractionPacket`); on an elevator's
/// controls, the floor its client chose.
pub(super) fn click_moving_controls(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    press: impl Into<super::draw::Press>,
    anchor: [i32; 3],
    local: [i32; 3],
    target: Option<i32>,
) {
    let dim = lv.dim;
    let key = anchor;
    let anchor = gantry_shaft(dim, key).unwrap_or(anchor);
    click_moving(
        lv,
        player,
        press.into(),
        Clicked::Anchored { anchor, key },
        local,
        target,
    );
}

/// A player's click on the block at offset `local` of the structure riding the cart whose
/// contraption entity (its rider) is `rider` on this level.
pub(crate) fn click_cart(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    press: impl Into<super::draw::Press>,
    rider: u32,
    local: [i32; 3],
) {
    let Some((key, rider)) = crate::glue::trains::cart_key_of(lv, rider) else {
        return;
    };
    click_moving(
        lv,
        player,
        press.into(),
        Clicked::Cart { key, rider },
        local,
        None,
    );
}

/// `ContraptionInteractionPacket.handle` and `AbstractContraptionEntity.handlePlayerInteraction`:
/// within reach, the block's `MovingInteractionBehaviour` (`moving_use::interactor`) takes the
/// click; the player swings when it was handled.
pub(crate) fn click_moving(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    super::draw::Press { hand, unheard }: super::draw::Press,
    clicked: Clicked,
    local: [i32; 3],
    target: Option<i32>,
) {
    use create_engine::moving_use::{self as mu, Interactor};
    let key = clicked.key();
    if player.is_spectator(&*lv.host) != Some(false) || !in_click_reach(lv, player, clicked, local)
    {
        return;
    }
    let Some(blocks) = clicked_blocks(lv, clicked) else {
        return;
    };
    let Some(&(_, state)) = blocks.iter().find(|(o, _)| *o == local) else {
        return;
    };
    if super::addon::use_item(lv, player, hand, clicked, state, local) {
        return;
    }
    // The item's use may have taken the structure apart.
    let Some(blocks) = clicked_blocks(lv, clicked) else {
        return;
    };
    if !blocks.contains(&(local, state)) {
        return;
    }
    let Some(text) = lv.host.block_state_string(state) else {
        return;
    };
    let (name, _) = states::split(&text);
    let block = create_info(super::num(state)).map(|(b, _)| b);
    let seat = super::moving_seats::is_seat(&*lv.host, state);
    let wrench = crate::glue::items::held(&*lv.host, player, hand).is_some_and(|s| {
        crate::glue::items::is_wrench_id(&crate::glue::processing::stacks::id(&*lv.host, &s))
    });
    if let Clicked::Carriage { key } = clicked
        && let Some(handled) =
            crate::glue::trains::click_carriage(lv, player, key, local, state, wrench)
    {
        if handled && let Some(l) = lv.host.living(player.entity()) {
            let _ = l.swing(&mut *lv.host, hand, true);
        }
        return;
    }
    if mu::seat_takes(seat, wrench) {
        let owner = clicked.owner(lv.dim, local);
        let handled = owner.is_some_and(|o| super::moving_seats::click(lv, player, o, local));
        if handled && let Some(l) = lv.host.living(player.entity()) {
            let _ = l.swing(&mut *lv.host, hand, true);
        }
        return;
    }
    if super::addon::interact(lv, player, hand, clicked, state, local) {
        return;
    }
    let tags = lv.host.tags();
    let kind = mu::interactor(name, block, |tag| {
        crate::glue::block_in_tag(tags, state.block(), tag) == Some(true)
    });
    let handled = match kind {
        Some(Interactor::Simple(_)) => click_simple(lv, player, unheard, clicked, local, &blocks),
        Some(Interactor::Controls) => {
            if let Clicked::Anchored { anchor, .. } = clicked
                && super::lifts::elevator_controls_clicked(lv, player, anchor, local, target)
            {
                return;
            }
            toggle_controls(lv, Some(player), key, None, Some(local));
            return;
        }
        Some(Interactor::Deployer) => click_deployer(lv, player, clicked, local),
        Some(Interactor::Depot) => click_depot(lv, player, clicked, local),
        None => {
            let owner = clicked.owner(lv.dim, local);
            let carrier = match clicked {
                Clicked::Anchored { .. } | Clicked::Carriage { .. } => {
                    owner.and_then(|o| super::colliders::carrier(lv.dim, o))
                }
                Clicked::Cart { rider, .. } => Some(rider),
            };
            match (owner, carrier) {
                (Some(owner), Some(carrier)) => {
                    super::mounted_menu::open(lv, player, owner, carrier, local, &blocks)
                }
                _ => false,
            }
        }
    };
    if handled {
        if let Some(l) = lv.host.living(player.entity()) {
            let _ = l.swing(&mut *lv.host, hand, true);
        }
    } else if wrench && let Clicked::Carriage { key } = clicked {
        crate::glue::trains::wrench_carriage(lv, player, key, local);
    }
}

/// The blocks of the moving structure keyed at `key` (a piston, a gantry's key, a
/// bearing or windmill, a clock's hands, a rope or elevator pulley), each list of them (a
/// clock's hour hand, then its minute hand) for `f` to read or change.
fn with_structure_blocks<R>(
    dim: usize,
    key: [i32; 3],
    f: impl FnOnce(&mut [&mut Vec<([i32; 3], u32)>]) -> R,
) -> Option<R> {
    with_world(|w| {
        let d = &mut w.dims[dim];
        if let Some(m) = d.pistons.get_mut(&key) {
            return Some(f(&mut [&mut m.blocks]));
        }
        if let Some(g) = d.gantries.iter_mut().find(|g| g.key() == key) {
            return Some(f(&mut [&mut g.blocks]));
        }
        if let Some(m) = d.windmills.get_mut(&key) {
            return Some(f(&mut [&mut m.blocks]));
        }
        if let Some(p) = d.lifts.pulleys.get_mut(&key) {
            return Some(f(&mut [&mut p.blocks]));
        }
        if let Some(e) = d.lifts.elevators.get_mut(&key) {
            return Some(f(&mut [&mut e.blocks]));
        }
        if let Some(c) = d.lifts.clocks.get_mut(&key) {
            return Some(match &mut c.minute {
                Some((_, minute)) => f(&mut [&mut c.hour, minute]),
                None => f(&mut [&mut c.hour]),
            });
        }
        let cabin = d.cabins.iter_mut().find(|c| c.key == key)?;
        Some(f(&mut [&mut cabin.blocks]))
    })
    .flatten()
}

/// The blocks of the structure `clicked` with their states, by offset; None once it is gone (a
/// cart's structure entity, dead, still has them).
fn clicked_blocks(
    lv: &mut ServerLevel<'_>,
    clicked: Clicked,
) -> Option<Vec<([i32; 3], crate::platform::BlockState)>> {
    match clicked {
        Clicked::Anchored { key, .. } => {
            let blocks = with_structure_blocks(lv.dim, key, |lists| {
                lists
                    .iter()
                    .flat_map(|l| l.iter().copied())
                    .collect::<Vec<_>>()
            })?;
            Some(
                blocks
                    .into_iter()
                    .filter_map(|(o, s)| Some((o, super::unnum(s)?)))
                    .collect(),
            )
        }
        Clicked::Cart { rider, .. } => {
            if rider.is_alive(&*lv.host) != Some(true) {
                return None;
            }
            crate::glue::trains::cart_states(lv, rider)
        }
        Clicked::Carriage { key } => crate::glue::trains::carriage_states(key),
    }
}

/// The blocks of the structure `clicked` at these offsets are now these states
/// (`setContraptionBlockData`): kept, and sent to its clients.
fn set_clicked_blocks(
    lv: &mut ServerLevel<'_>,
    clicked: Clicked,
    changed: &[([i32; 3], crate::platform::BlockState)],
) {
    match clicked {
        Clicked::Anchored { anchor, key } => {
            let dim = lv.dim;
            with_structure_blocks(dim, key, |lists| {
                for (at, s) in changed {
                    for l in lists.iter_mut() {
                        // While a clock hand's actor ticks, only that hand changes.
                        if !l.iter().all(|(o, _)| in_reach(*o)) {
                            continue;
                        }
                        if let Some(e) = l.iter_mut().find(|(o, _)| o == at) {
                            e.1 = super::num(*s);
                        }
                    }
                }
            });
            mark_pos_unsaved(dim, key);
            for (at, s) in changed {
                if let Some(text) = lv.host.block_state_string(*s) {
                    super::draw::restate(lv, Anchor { at: anchor, key }, *at, &text);
                }
            }
        }
        Clicked::Cart { rider, .. } => crate::glue::trains::set_cart_states(lv, rider, changed),
        Clicked::Carriage { key } => {
            crate::glue::trains::set_carriage_states(lv, key, changed);
        }
    }
}

/// `tick` ticks the actors `carried` of contraption `key`, which is out of the world's tables with
/// its `blocks`: actors that read or change blocks of it do so there. What `tick` returned, and the
/// blocks that changed.
pub(crate) fn with_blocks_lent<R>(
    dim: usize,
    key: [i32; 3],
    blocks: &mut Blocks,
    carried: &mut Carried,
    tick: impl FnOnce(&mut Carried) -> R,
) -> (R, Blocks) {
    let working = |a: &Actor| match a.kind {
        Kind::Addon { .. } | Kind::Dispenser { .. } => true,
        Kind::Door => !a.done,
        _ => false,
    };
    if !carried.actors.iter().any(working) {
        return (tick(carried), Vec::new());
    }
    LENT_BLOCKS.with_borrow_mut(|m| m.insert(home(dim, key), blocks.clone()));
    let r = tick(carried);
    let now = LENT_BLOCKS
        .with_borrow_mut(|m| m.remove(&home(dim, key)))
        .unwrap_or_default();
    let changed: Blocks = blocks
        .iter()
        .zip(&now)
        .filter(|(was, now)| was != now)
        .map(|(_, now)| *now)
        .collect();
    if !changed.is_empty() {
        *blocks = now;
    }
    (r, changed)
}

/// Whether contraption `key`'s blocks have the numbers carts and trains keep theirs by.
fn on_rails(key: [i32; 3]) -> bool {
    crate::glue::trains::is_cart_key(key) || crate::glue::trains::carriage_of(key).is_some()
}

/// The state numbered `id` among the blocks of contraption `key`, and back.
fn state_numbered(key: [i32; 3], id: u32) -> Option<crate::platform::BlockState> {
    if on_rails(key) {
        crate::glue::trains::car_state(id)
    } else {
        super::unnum(id)
    }
}

fn number_of(key: [i32; 3], state: crate::platform::BlockState) -> u32 {
    if on_rails(key) {
        crate::glue::trains::car_id(state)
    } else {
        super::num(state)
    }
}

/// `MovementContext::block`.
pub(crate) fn api_riding_block(
    query: &crate::api::contraptions::MovementContext,
    local: [i32; 3],
) -> Option<crate::platform::BlockState> {
    riding_block(query.dim, query.key, local)
}

/// The block at offset `local` of contraption `key` as it is now, for its actors.
pub(super) fn riding_block(
    dim: usize,
    key: [i32; 3],
    local: [i32; 3],
) -> Option<crate::platform::BlockState> {
    let at = |list: &Blocks| list.iter().find(|(o, _)| *o == local).map(|(_, s)| *s);
    if let Some(lent) = LENT_BLOCKS.with_borrow(|m| m.get(&home(dim, key)).map(at)) {
        return state_numbered(key, lent?);
    }
    if let Some(blocks) = crate::glue::trains::carriage_states(key) {
        return blocks.iter().find(|(o, _)| *o == local).map(|(_, s)| *s);
    }
    let found = with_structure_blocks(dim, key, |lists| {
        lists
            .iter()
            .filter(|l| l.iter().all(|(o, _)| in_reach(*o)))
            .find_map(|l| at(l))
    });
    state_numbered(key, found.flatten()?)
}

/// The offsets of contraption `key`'s blocks, for its actors: of the hand they are on, for a
/// clock's.
pub(super) fn riding_offsets(dim: usize, key: [i32; 3]) -> Vec<[i32; 3]> {
    let lent = |list: &Blocks| list.iter().map(|(o, _)| *o).collect::<Vec<_>>();
    if let Some(lent) = LENT_BLOCKS.with_borrow(|m| m.get(&home(dim, key)).map(lent)) {
        return lent;
    }
    let blocks = structure_blocks(dim, key).unwrap_or_default();
    let reached = blocks.into_iter().map(|(o, _)| o).filter(|o| in_reach(*o));
    reached.collect()
}

/// The axis the bounds of contraption `key` are swept about (`expandBoundsAroundAxis`): its
/// bearing's or clock's, upright for a cart's, none for one that only slides.
pub(super) fn swept_axis(
    lv: &ServerLevel<'_>,
    key: [i32; 3],
) -> Option<create_engine::kinetics::Axis> {
    if crate::glue::trains::is_cart_key(key) {
        return Some(create_engine::kinetics::Axis::Y);
    }
    let turns = with_world(|w| {
        let d = &w.dims[lv.dim];
        d.windmills.contains_key(&key) || d.lifts.clocks.contains_key(&key)
    });
    (turns == Some(true))
        .then(|| super::anchor_facing(lv, key))
        .flatten()
        .map(Dir::axis)
}

/// `MovementContext::set_block`.
pub(crate) fn api_set_riding_block(
    host: &mut dyn ServerHost,
    query: &crate::api::contraptions::MovementContext,
    local: [i32; 3],
    state: crate::platform::BlockState,
) -> bool {
    in_context(host, query, |lv| {
        set_riding_block(lv, query.key, local, state)
    }) == Some(true)
}

/// The block at offset `local` of contraption `key` is `state` now, for its players, its save
/// and its landing. False where the structure has no block.
pub(super) fn set_riding_block(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    local: [i32; 3],
    state: crate::platform::BlockState,
) -> bool {
    let dim = lv.dim;
    let Some(now) = riding_block(dim, key, local) else {
        return false;
    };
    if now == state {
        return true;
    }
    let lent = LENT_BLOCKS.with_borrow_mut(|m| {
        let list = m.get_mut(&home(dim, key))?;
        list.iter_mut().find(|(o, _)| *o == local)?.1 = number_of(key, state);
        Some(())
    });
    if lent.is_some() {
        return true;
    }
    let clicked = if crate::glue::trains::carriage_of(key).is_some() {
        Clicked::Carriage { key }
    } else {
        // A gantry's clients are told through the shaft it started on, any other's through its
        // anchor.
        let anchor = gantry_shaft(dim, key).unwrap_or(key);
        Clicked::Anchored { anchor, key }
    };
    set_clicked_blocks(lv, clicked, &[(local, state)]);
    true
}

/// How much the filter slot of the block at offset `local` of contraption `key` takes at once
/// (`FilterAmount`, `UpTo` of its `blockEntityData`), a stack or less where it has no setting.
pub(super) fn riding_amount(
    dim: usize,
    key: [i32; 3],
    local: [i32; 3],
) -> create_engine::board::FilterAmount {
    with_held(dim, key, local, |d| {
        crate::glue::logistics::carried::amount(d.engine.as_ref()?)
    })
    .flatten()
    .unwrap_or_default()
}

/// Takes the item slots the block at offset `local` of contraption `key` holds itself, and what
/// its clients draw of them under `shown`.
pub(super) fn take_held(dim: usize, key: [i32; 3], local: [i32; 3], shown: &str) -> Vec<ItemStack> {
    let taken: Vec<ItemStack> = with_held(dim, key, local, |d| {
        if let Some(own) = &mut d.own {
            own.remove(&shown.into());
        }
        d.slots.iter_mut().filter_map(Option::take).collect()
    })
    .unwrap_or_default();
    if !taken.is_empty() {
        tanks_changed(dim, key);
    }
    taken
}

/// `MovingInteraction::block`.
pub(crate) fn api_clicked_block(
    host: &mut dyn ServerHost,
    query: &crate::api::contraptions::MovingInteraction,
    local: [i32; 3],
) -> Option<crate::platform::BlockState> {
    let blocks = in_level(host, query.level, query.dim, |lv| {
        clicked_blocks(lv, query.clicked)
    });
    let blocks = blocks.flatten()?;
    blocks.iter().find(|(o, _)| *o == local).map(|(_, s)| *s)
}

/// `MovingInteraction::block_data`.
pub(crate) fn api_clicked_data(
    host: &mut dyn ServerHost,
    query: &crate::api::contraptions::MovingInteraction,
) -> Option<Compound> {
    let read = |host: &dyn Host, key| carried_data(host, query.dim, key, query.local);
    match query.clicked {
        Clicked::Cart { rider, .. } => in_level(host, query.level, query.dim, |lv| {
            crate::glue::trains::with_cart_held(lv, rider, |lv, key| read(&*lv.host, key))
        })
        .flatten()
        .flatten(),
        Clicked::Anchored { key, .. } | Clicked::Carriage { key } => read(&*host, key),
    }
}

/// `MovingInteraction::set_block`.
pub(crate) fn api_set_clicked_block(
    host: &mut dyn ServerHost,
    query: &crate::api::contraptions::MovingInteraction,
    local: [i32; 3],
    state: crate::platform::BlockState,
) -> bool {
    match api_clicked_block(host, query, local) {
        None => false,
        Some(now) if now == state => true,
        Some(_) => in_level(host, query.level, query.dim, |lv| {
            set_clicked_blocks(lv, query.clicked, &[(local, state)]);
        })
        .is_some(),
    }
}

/// `f` on `level`, whose number is `dim`, for an addon's callback.
fn in_level<R>(
    host: &mut dyn ServerHost,
    level: crate::platform::LevelRef,
    dim: usize,
    f: impl FnOnce(&mut ServerLevel<'_>) -> R,
) -> Option<R> {
    let dimension = crate::glue::world::level_id(dim)?;
    Some(f(&mut ServerLevel {
        host,
        level,
        dim,
        dimension: &dimension,
    }))
}

/// `f` on what the block entities of the structure `clicked` hold ([`HELD`], under the key it
/// gives `f`: a cart's are lent there for the while); what changed is kept and sent to its
/// clients (`Contraption.updateTags`).
fn with_clicked_held<R>(
    lv: &mut ServerLevel<'_>,
    clicked: Clicked,
    f: impl FnOnce(&mut ServerLevel<'_>, [i32; 3]) -> R,
) -> Option<R> {
    match clicked {
        Clicked::Anchored { anchor, key } => {
            let r = f(lv, key);
            mark_pos_unsaved(lv.dim, key);
            super::draw::reshow_entities(lv, Anchor { at: anchor, key });
            Some(r)
        }
        Clicked::Cart { rider, .. } => crate::glue::trains::with_cart_held(lv, rider, f),
        Clicked::Carriage { key } => {
            let r = f(lv, key);
            tanks_changed(lv.dim, key);
            Some(r)
        }
    }
}

/// `SimpleBlockMovingInteraction` for a lever, a wooden door, trapdoor or fence gate at offset
/// `local` of the structure `clicked`, whose blocks are `blocks`: the block changes in the
/// structure and for its clients, and the sound plays at the player for the others, and for
/// them too when it is `unheard`. False when the block stays as it was.
fn click_simple(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    unheard: bool,
    clicked: Clicked,
    local: [i32; 3],
    blocks: &[([i32; 3], crate::platform::BlockState)],
) -> bool {
    let Some(outcome) = super::draw::simple_click(&*lv.host, local, blocks) else {
        return false;
    };
    let block_states = lv.host.block_states();
    let changed: Vec<([i32; 3], crate::platform::BlockState)> = outcome
        .flips
        .iter()
        .filter_map(|f| {
            let (_, s) = blocks.iter().find(|(o, _)| *o == f.at)?;
            let value = if f.value { "true" } else { "false" };
            let mut to = s.with(&block_states, f.property, value).ok()?;
            // A moving sliding door is as wide as it is open, whatever its `visible`
            // (`SlidingDoorBlock.getShape`); here a closed one that isn't visible is slid away.
            if f.property == "open" {
                let visible = if f.value { "false" } else { "true" };
                to = to.with(&block_states, "visible", visible).unwrap_or(to);
            }
            Some((f.at, to))
        })
        .collect();
    set_clicked_blocks(lv, clicked, &changed);
    if let Some((sound, pitch)) = outcome.sound
        && let Some(feet) = player.entity().position(&*lv.host)
    {
        let roll = lv
            .level
            .with_random(&mut *lv.host, |r| r.next_float())
            .unwrap_or(0.0);
        let _ = lv.level.play_sound(
            &mut *lv.host,
            sound,
            feet.map(|v| v.floor() + 0.5),
            crate::platform::SoundSource::Blocks,
            create_engine::moving_use::VOLUME,
            pitch.value(roll),
            (!unheard).then_some(player),
        );
    }
    true
}

/// `DeployerMovingInteraction` on the deployer at offset `local` of the structure `clicked`: a
/// wrench turns its mode over; anything else, an empty hand too, swaps the player's stack with
/// the deployer's. False for a deployer the structure does not run (`actor.right` null).
fn click_deployer(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    clicked: Clicked,
    local: [i32; 3],
) -> bool {
    use create_engine::moving_use::{DeployerClick, deployer_click};
    let hand = crate::platform::Hand::Main;
    let held = crate::glue::items::held(&*lv.host, player, hand);
    let wrench = held.as_ref().is_some_and(|s| {
        crate::glue::items::is_wrench_id(&crate::glue::processing::stacks::id(&*lv.host, s))
    });
    with_clicked_held(lv, clicked, |lv, key| {
        let dim = lv.dim;
        let Some(mut d) = with_held(dim, key, local, |data| data.deployer.take()).flatten() else {
            return false;
        };
        match deployer_click(wrench, d.mode) {
            DeployerClick::Mode(mode) => d.mode = mode,
            DeployerClick::Swap => {
                let theirs = crate::glue::processing::deployer_held_stack(&d, |id, n| {
                    crate::glue::processing::stacks::stack(&*lv.host, id, n)
                });
                if crate::glue::items::set_held(&mut *lv.host, player, hand, theirs) {
                    crate::glue::processing::set_deployer_held(&*lv.host, &mut d, held.as_ref());
                }
            }
        }
        with_held(dim, key, local, |data| data.deployer = Some(d));
        true
    })
    .unwrap_or(false)
}

/// `MountedDepotInteractionBehaviour` on the depot at offset `local` of the structure
/// `clicked`: its stack and the player's swap (none when both are empty), and it plops where
/// the depot is now.
fn click_depot(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    clicked: Clicked,
    local: [i32; 3],
) -> bool {
    let hand = crate::platform::Hand::Main;
    let held = crate::glue::items::held(&*lv.host, player, hand);
    let swapped = with_clicked_held(lv, clicked, |lv, key| {
        let dim = lv.dim;
        // One an older version saved empty isn't among the storage yet.
        with_carried_storage_or_new(dim, key, |list| {
            if !list.iter().any(|(o, _)| *o == local) {
                let depot = Stored {
                    slots: vec![None],
                    source: RidesAs::Depot,
                    ..Stored::default()
                };
                list.push((local, depot));
            }
        });
        let on_depot = own_items(dim, key, local).and_then(|s| s.into_iter().next().flatten());
        if !create_engine::moving_use::depot_swaps(on_depot.is_none(), held.is_none()) {
            return false;
        }
        if !crate::glue::items::set_held(&mut *lv.host, player, hand, on_depot) {
            return false;
        }
        set_own_slot(dim, key, local, 0, held.clone())
    })
    .unwrap_or(false);
    if swapped && let Some((holder, carried, place)) = take_carried(lv, clicked.key(), Some(local))
    {
        let at = place(local);
        put_carried(lv, clicked.key(), holder, carried);
        let (sound, volume, pitch) = create_engine::moving_use::DEPOT_PLOP;
        let _ = lv.level.play_sound(
            &mut *lv.host,
            sound,
            center(at),
            crate::platform::SoundSource::Blocks,
            volume,
            pitch,
            None,
        );
    }
    true
}

/// `ContraptionInteractionPacket.handle`'s reach: the player within their block interaction
/// range, plus 10 and the larger of the structure's x and y size, of its entity (3 less
/// without a line of sight to it). A bearing's or cart's size is the circle it sweeps
/// (`Contraption.expandBoundsAroundAxis`).
pub(super) fn in_click_reach(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    clicked: Clicked,
    local: [i32; 3],
) -> bool {
    let (dim, key) = (lv.dim, clicked.key());
    if let Clicked::Carriage { key } = clicked {
        return crate::glue::trains::in_carriage_reach(lv, player, key);
    }
    let turning = matches!(clicked, Clicked::Anchored { .. })
        && with_world(|w| {
            let d = &w.dims[dim];
            d.windmills.contains_key(&key) || d.lifts.clocks.contains_key(&key)
        })
        .unwrap_or(false);
    // A clock's hands are two structures (`ClockworkContraption`): the one clicked.
    let offsets = |lists: &mut [&mut Vec<([i32; 3], u32)>]| -> Vec<[i32; 3]> {
        let list = lists
            .iter()
            .find(|l| l.iter().any(|(o, _)| *o == local))
            .or(lists.first());
        list.map(|l| l.iter().map(|(o, _)| *o).collect())
            .unwrap_or_default()
    };
    let (origin, blocks, swept) = if turning {
        let Some(facing) = super::anchor_facing(lv, key) else {
            return false;
        };
        let Some(blocks) = with_structure_blocks(dim, key, offsets) else {
            return false;
        };
        let step = facing.offset();
        let axis = (0..3).find(|&i| step[i] != 0).unwrap_or(1);
        (add(key, step).map(f64::from), blocks, Some((axis, step)))
    } else if let Clicked::Cart { rider, .. } = clicked {
        let Some((pos, blocks)) = crate::glue::trains::cart_blocks(lv, rider) else {
            return false;
        };
        (pos, blocks, Some((1, [0; 3])))
    } else if let Some(blocks) = with_structure_blocks(dim, key, offsets) {
        let Some((holder, carried, place)) = take_carried(lv, key, Some(local)) else {
            return false;
        };
        let origin = place([0; 3]).map(f64::from);
        put_carried(lv, key, holder, carried);
        (origin, blocks, None)
    } else {
        return false;
    };
    let host = &*lv.host;
    let (Some(feet), Some(eyes)) = (
        player.entity().position(host),
        player.entity().eye_position(host),
    ) else {
        return false;
    };
    // `Contraption.bounds` starts as the unit cube at the anchor.
    let anchor = swept.map_or([0; 3], |(_, a)| a);
    let mut lo = anchor;
    let mut hi = anchor.map(|v| v + 1);
    for o in &blocks {
        for i in 0..3 {
            lo[i] = lo[i].min(o[i]);
            hi[i] = hi[i].max(o[i] + 1);
        }
    }
    if let Some((axis, _)) = swept {
        let r2 = blocks
            .iter()
            .map(|o| {
                (0..3)
                    .filter(|&i| i != axis)
                    .map(|i| o[i] * o[i])
                    .sum::<i32>()
            })
            .max()
            .unwrap_or(0);
        let radius = f64::from(r2).sqrt().ceil() as i32;
        for i in (0..3).filter(|&i| i != axis) {
            lo[i] = -radius - 1;
            hi[i] = radius + 2;
        }
    }
    let range = host
        .living(player.entity())
        .and_then(|l| l.attribute_value(host, "minecraft:block_interaction_range"))
        .unwrap_or(4.5);
    let mut d = range + 10.0 + f64::from((hi[0] - lo[0]).max(hi[1] - lo[1]));
    let target = [origin[0], origin[1] + 0.85, origin[2]];
    if lv.level.line_of_sight(host, eyes, target) == Some(false) {
        d -= 3.0;
    }
    let dist: f64 = (0..3).map(|i| (feet[i] - origin[i]).powi(2)).sum();
    dist <= d * d
}

/// Where the moving contraption keyed at `key` keeps what it carries.
enum Holder {
    Piston,
    Gantry,
    Bearing,
    Lift(super::lifts::Hand),
    Cabin,
    Cart(crate::platform::EntityRef),
    Carriage,
}

/// Where a block of a moving contraption is in the world now, by its offset.
pub(crate) type Place = Box<dyn Fn([i32; 3]) -> [i32; 3]>;

/// What the moving contraption keyed at `key` carries, taken out to be changed, and where each
/// of its blocks is now; put back with [`put_carried`].
/// Of a clock's hands, the one with the block at `local`, or the hour hand.
fn take_carried(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    local: Option<[i32; 3]>,
) -> Option<(Holder, Carried, Place)> {
    let dim = lv.dim;
    let world = with_world(|w| {
        let d = &mut w.dims[dim];
        if let Some(m) = d.pistons.get_mut(&key) {
            let origin =
                super::bearings::piston_world(m.anchor, [0; 3], m.facing?, m.offset.round() as i32);
            return Some((Holder::Piston, std::mem::take(&mut m.carried), origin));
        }
        let g = d.gantries.iter_mut().find(|g| g.key() == key)?;
        let origin = g.carriage();
        Some((Holder::Gantry, std::mem::take(&mut g.carried), origin))
    })
    .flatten();
    if let Some((holder, carried, origin)) = world {
        return Some((holder, carried, Box::new(move |o| add(origin, o))));
    }
    if let Some((carried, place)) = super::bearings::take_turning(lv, key) {
        return Some((Holder::Bearing, carried, place));
    }
    if let Some((hand, carried, place)) = super::lifts::take_lift(lv, key, local) {
        return Some((Holder::Lift(hand), carried, place));
    }
    if let Some((carried, place)) = super::cabins::take_carried(dim, key) {
        return Some((Holder::Cabin, carried, place));
    }
    if let Some((carried, place)) = crate::glue::trains::take_carriage_carried(lv, key) {
        return Some((Holder::Carriage, carried, place));
    }
    let (rider, carried, place) = crate::glue::trains::take_cart_carried(lv, key)?;
    Some((Holder::Cart(rider), carried, place))
}

/// What [`take_carried`] took goes back.
fn put_carried(lv: &mut ServerLevel<'_>, key: [i32; 3], holder: Holder, carried: Carried) {
    let dim = lv.dim;
    match holder {
        Holder::Piston => {
            super::bearings::put_piston_carried(lv, key, carried);
            mark_pos_unsaved(dim, key);
        }
        Holder::Gantry => {
            let start = with_world(|w| {
                let mut gantries = w.dims[dim].gantries.iter_mut();
                let g = gantries.find(|g| g.key() == key)?;
                g.carried = carried;
                Some(g.start)
            });
            if let Some(start) = start.flatten() {
                mark_pos_unsaved(dim, start);
            }
        }
        Holder::Bearing => super::bearings::put_turning(lv, key, carried),
        Holder::Lift(hand) => super::lifts::put_lift(lv, key, hand, carried),
        Holder::Cabin => super::cabins::put_carried(dim, key, carried),
        Holder::Cart(rider) => crate::glue::trains::put_cart_carried(lv, rider, carried),
        Holder::Carriage => crate::glue::trains::put_carriage_carried(lv, key, carried),
    }
}

/// Whether the blocks named `name` of the moving contraption keyed at `key` are turned off by its
/// controls (`MovementContext.disabled`).
pub(crate) fn turned_off(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    local: [i32; 3],
    name: &str,
) -> bool {
    let Some((holder, carried, _)) = take_carried(lv, key, Some(local)) else {
        return false;
    };
    let off = actors::stays_disabled(
        &carried.disabled,
        &Some(create_engine::filter::Filter::item(name)),
    );
    put_carried(lv, key, holder, carried);
    off
}

/// `Contraption.setActorsActive`: the actors of `carried`, contraption `key`'s, that `filter`
/// names turn on or off. What
/// it returns ends what those turned off were doing (`cancelStall`: cracks go, contacts look
/// again), once `carried` is back in its place.
pub(crate) fn set_actors_active(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    carried: &mut Carried,
    filter: &actors::Filter,
    on: bool,
) -> impl FnOnce(&mut ServerLevel<'_>) + use<> {
    let mut effects = Vec::new();
    for a in &mut carried.actors {
        let was_active = !a.disabled;
        let mut own = Vec::new();
        actors::set_active(std::slice::from_mut(a), filter, on, &mut own);
        if was_active && a.disabled {
            super::addon::stop(lv, key, a);
            a.stall = false;
        }
        effects.extend(own.into_iter().map(|e| (a.breaker_id, e)));
    }
    move |lv| {
        for (breaker, e) in effects {
            match e {
                Effect::Crack(p, stage) => {
                    lv.level
                        .set_break_progress(&mut *lv.host, breaker, p, stage);
                }
                Effect::ContactLeft(p) => contact_left(lv, p),
                _ => {}
            }
        }
    }
}

/// Turns the actors of the moving contraption `key` off or on as contraption controls do:
/// `filter` names the kind (None: the filter of the controls block at offset `which`, or of
/// the first it carries). On an elevator a click on its controls picks a floor instead.
fn toggle_controls(
    lv: &mut ServerLevel<'_>,
    player: Option<crate::platform::PlayerRef>,
    key: [i32; 3],
    filter: Option<actors::Filter>,
    which: Option<[i32; 3]>,
) -> String {
    let Some((holder, mut carried, place)) = take_carried(lv, key, which) else {
        return format!("no moving contraption at {} {} {}", key[0], key[1], key[2]);
    };
    let (filter, at) = match filter {
        Some(f) => (f, None),
        None => {
            let found = match which {
                Some(w) => carried.controls.iter().find(|(o, _)| *o == w),
                None => carried.controls.first(),
            };
            let Some((o, c)) = found else {
                put_carried(lv, key, holder, carried);
                return format!(
                    "no contraption controls on the contraption at {} {} {}",
                    key[0], key[1], key[2]
                );
            };
            (c.filter.clone(), Some(place(*o)))
        }
    };
    let kinds = crate::glue::trains::carriage_kinds(&*lv.host, key).unwrap_or_else(|| {
        let actors = carried.actors.iter().filter(|a| a.controllable());
        actors.map(|a| a.disabled_via().to_owned()).collect()
    });
    let kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
    let disable = actors::toggle(&mut carried.disabled, &filter, &kinds);
    // A cart keeps what its addons' actors do, and lends it to their last callback.
    let any_addon = carried
        .actors
        .iter()
        .any(|a| matches!(a.kind, Kind::Addon { .. }));
    let switch = |lv: &mut ServerLevel<'_>, key, carried: &mut Carried| {
        set_actors_active(lv, key, carried, &filter, !disable)
    };
    let stopped = match holder {
        Holder::Cart(rider) if disable && any_addon => {
            let mut blocks =
                crate::glue::trains::cart_structure(&mut *lv.host, rider).unwrap_or_default();
            // Its actors know it by the key it is lent under.
            let done = crate::glue::trains::with_cart_held(lv, rider, |lv, key| {
                with_blocks_lent(lv.dim, key, &mut blocks, &mut carried, |carried| {
                    switch(lv, key, carried)
                })
            });
            let (stopped, changed) = done.map_or((None, Vec::new()), |(s, c)| (Some(s), c));
            let changed: Vec<_> = changed
                .into_iter()
                .filter_map(|(o, s)| Some((o, crate::glue::trains::car_state(s)?)))
                .collect();
            if !changed.is_empty() {
                crate::glue::trains::set_cart_states(lv, rider, &changed);
            }
            stopped
        }
        Holder::Lift(hand) => super::lifts::hand_blocks(lv.dim, key, hand)
            .map(|blocks| on_hand(blocks, || switch(lv, key, &mut carried))),
        _ => None,
    };
    let stopped = match stopped {
        Some(stopped) => stopped,
        None => switch(lv, key, &mut carried),
    };
    put_carried(lv, key, holder, carried);
    stopped(lv);
    crate::glue::trains::carriage_switched(lv, key, &filter, disable);
    if let Some(at) = at {
        controls_status(lv, player, at, filter.as_ref(), !disable);
    }
    let what = filter.map_or("all actors".into(), |f| f.describe());
    format!("{what} {}", if disable { "off" } else { "on" })
}

/// `/create_debug carried <pos>`: what the moving structure anchored at `pos` carries for its
/// blocks (each offset, its block, data and the engine's state). A standing tank or belt is
/// inspected in place, without detaching it. For other standing blocks, exercise capture and
/// restore.
fn debug_carried(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> String {
    let dim = lv.dim;
    fn compound_text(c: &Compound) -> String {
        let inner: Vec<String> = c
            .iter()
            .map(|(k, v)| format!("{}: {}", k.to_string_lossy(), text(v)))
            .collect();
        format!("{{{}}}", inner.join(", "))
    }
    fn text(t: &Tag) -> String {
        match t {
            Tag::Compound(c) => compound_text(c),
            Tag::List(l) => format!("[{}]", l.iter().map(text).collect::<Vec<_>>().join(", ")),
            Tag::String(s) => format!("{:?}", s.to_string_lossy()),
            Tag::IntArray(v) => format!("{v:?}"),
            other => format!("{other:?}"),
        }
    }
    /// The Create block entity of the standing `block` at `pos`, read where it stands.
    fn observe_standing_block(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block) -> BlockData {
        let mut d = BlockData {
            block: Some(block),
            ..BlockData::default()
        };
        if let Some(e) = lv.host.block_entity(lv.level, pos)
            && create_entity(lv, e)
        {
            read_create_entity(lv, e, &mut d);
        }
        d
    }
    let show = |o: &[i32; 3], d: &BlockData| {
        let slots = d.slots.iter().filter(|s| s.is_some()).count();
        format!(
            "{o:?} {:?} slots={slots} own={} engine={}",
            d.block,
            d.own.as_ref().map_or("-".into(), compound_text),
            d.engine.as_ref().map_or("-".into(), compound_text),
        )
    };
    let carried = HELD.with_borrow(|m| {
        m.get(&home(dim, key_at(dim, pos))).map(|list| {
            list.iter()
                .map(|(o, d)| show(o, d))
                .collect::<Vec<_>>()
                .join("; ")
        })
    });
    if let Some(line) = carried {
        return line;
    }
    let tank = crate::glue::world::try_with_world(|w| w.dims[dim].tanks.saved(pos)).flatten();
    if tank.is_some() || lv.create_block(pos) == Some(Block::FluidTank) {
        // The mounted tank contains no per-member connectivity state. Do not re-load a
        // standing tank from that cargo: it would replace the member's pending state.
        let d = observe_standing_block(lv, pos, Block::FluidTank);
        return format!("{} tank={tank:?}", show(&[0; 3], &d));
    }
    if lv.create_block(pos) == Some(Block::Belt) {
        // Capture would detach the whole belt; read it where it stands.
        let mut d = observe_standing_block(lv, pos, Block::Belt);
        let mut engine = Compound::new();
        crate::glue::logistics::carried::inspect_belt(dim, pos, &mut engine);
        if !engine.is_empty() {
            d.engine = Some(engine);
        }
        return show(&[0; 3], &d);
    }
    let Some(d) = take_block_data(lv, pos, &mut TakenParts::new()) else {
        return "nothing carried".into();
    };
    let breaking = d.deployer.as_ref().and_then(|dp| dp.breaking);
    let line = show(&[0; 3], &d);
    let key = [i32::MIN + 1, pos[1], i32::MIN + 1];
    HELD.with_borrow_mut(|m| m.insert(home(dim, key), vec![([0; 3], d)]));
    expect_back(lv, key, |o| add(pos, o), |_| true);
    // The block stays: it is found again as a loaded one is, taking what waits for it.
    let state = lv.block(pos);
    with_world(|w| w.block_loaded(dim, pos, state));
    release_held(lv, key, |o| add(pos, o), |_| true);
    // The deployer standing here keeps the block it is breaking, with its cracks.
    if breaking.is_some() {
        with_world(|w| {
            if let Some(dp) = w.dims[dim].deployers.get_mut(&pos) {
                dp.breaking = breaking;
            }
        });
    }
    line
}

pub(super) fn register_commands(commands: &mut Vec<crate::platform::Command>) {
    for usage in [
        "create_debug glue <from:block_pos> <to:block_pos>",
        "create_debug roller <pos:block_pos> <mode:word>",
        "create_debug controls <pos:block_pos> <filter:text>",
        "create_debug carried <pos:block_pos>",
    ] {
        commands.push(Command::op(usage, 2));
    }
}

/// Create's contraption debug commands (`glue`, `controls`, `roller`, `carried`).
pub(super) fn run_command(host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
    let cmd = event.command;
    let lits: Vec<&str> = cmd.literals.iter().map(String::as_str).collect();
    let sub = match lits.as_slice() {
        ["create_debug", s] if matches!(*s, "glue" | "roller" | "controls" | "carried") => *s,
        _ => return Flow::Continue,
    };
    let pos = |name: &str| match cmd.argument(name) {
        Some(CommandArgumentValue::BlockPos(p)) => Some(*p),
        _ => None,
    };
    let word = |name: &str| match cmd.argument(name) {
        Some(CommandArgumentValue::String(s)) => Some(s.clone()),
        _ => None,
    };
    let player = match event.source {
        CommandSource::Player { player, .. } => Some(*player),
        _ => None,
    };
    let Some(dimension) = cmd.dimension.id(&*host).map(str::to_owned) else {
        return Flow::Cancel;
    };
    let line = {
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return Flow::Cancel;
        };
        match sub {
            "glue" => match (pos("from"), pos("to")) {
                (Some(from), Some(to)) => debug_glue(&mut lv, from, to),
                _ => "usage: create_debug glue <x> <y> <z> <x> <y> <z>".into(),
            },
            "carried" => match pos("pos") {
                Some(at) => debug_carried(&mut lv, at),
                None => "usage: create_debug carried <x> <y> <z>".into(),
            },
            "roller" => match (pos("pos"), word("mode")) {
                (Some(at), Some(mode)) => debug_roller(&mut lv, at, &mode),
                _ => "usage: create_debug roller <x> <y> <z> <tunnel_pave|straight_fill|wide_fill>"
                    .into(),
            },
            _ => match (pos("pos"), word("filter")) {
                (Some(at), Some(f)) => {
                    let filter = match f.trim() {
                        "block" => None,
                        "all" => Some(None),
                        f => Some(filters::filter_named(&*lv.host, f)),
                    };
                    debug_controls(&mut lv, player, at, filter)
                }
                _ => "usage: create_debug controls <x> <y> <z> <item|all|block>".into(),
            },
        }
    };
    let _ = host
        .commands()
        .feedback(crate::platform::Text::literal(line), false);
    Flow::Cancel
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A harvester cuts what stands at the spot; the block there after, and what it gave.
    fn harvested(
        s: &mut crate::glue::trains::test_server::TestServer,
        crop: &str,
        gives: (&str, u32),
    ) -> (String, Vec<(String, u32)>) {
        const AT: [i32; 3] = [4, 64, 4];
        let (state, gift) = (s.state(crop), s.stack(gives.0, gives.1));
        s.place(AT, crop);
        s.hollow.insert(state);
        s.block_loot.insert(state, gift);
        s.dropped_items.clear();
        s.dropped.clear();
        let mut by = Actor::new([0; 3], Kind::Harvester, Dir::North, -1);
        by.position = Some([4.5, 64.5, 4.5]);
        harvest(&mut s.level(), [100, 64, 100], &by, AT);
        let left = s.level().block_state(AT).unwrap();
        let left = s.level().host.block_state_string(left).unwrap();
        let items = s.dropped_items.iter().map(|d| d.1.clone());
        (left, items.zip(s.dropped.iter().map(|d| d.1)).collect())
    }

    /// `cutCrop.canSurvive(world, pos) ? cutCrop : AIR`: the seed is out of the drops either way.
    #[test]
    fn a_harvester_plants_again_only_what_can_stand_there() {
        use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        const CROPS: [(&str, &str, &str); 6] = [
            (
                "minecraft:wheat[age=7]",
                "minecraft:wheat[age=0]",
                "minecraft:wheat_seeds",
            ),
            (
                "minecraft:beetroots[age=3]",
                "minecraft:beetroots[age=0]",
                "minecraft:beetroot_seeds",
            ),
            (
                "minecraft:nether_wart[age=3]",
                "minecraft:nether_wart[age=0]",
                "minecraft:nether_wart",
            ),
            (
                "minecraft:cocoa[age=2,facing=north]",
                "minecraft:cocoa[age=0,facing=north]",
                "minecraft:cocoa_beans",
            ),
            (
                "minecraft:sweet_berry_bush[age=3]",
                "minecraft:sweet_berry_bush[age=1]",
                "minecraft:sweet_berries",
            ),
            ("example:rice[age=5]", "example:rice[age=0]", "example:rice"),
        ];
        isolated_assembly(
            "glue::contraptions::actors::tests::a_harvester_plants_again_only_what_can_stand_there",
            || {
                let mut states: Vec<(&'static str, u16)> = CROPS
                    .iter()
                    .flat_map(|(ripe, cut, _)| [(*cut, 0), (*ripe, 1)])
                    .collect();
                states.extend([
                    ("minecraft:pitcher_crop[age=0,half=upper]", 0),
                    ("minecraft:pitcher_crop[age=4,half=lower]", 1),
                    ("minecraft:pitcher_crop[age=4,half=upper]", 2),
                ]);
                let mut items = CROPS.map(|c| c.2).to_vec();
                items.push("minecraft:pitcher_pod");
                let (mut s, world) =
                    TestServer::with_extra_states_and_items(&states, &items, |r| {
                        for (ripe, _, _) in CROPS {
                            r.block_key(states::split(ripe).0);
                        }
                        r.block_key("minecraft:pitcher_crop");
                    });
                let rice = (s.state("example:rice[age=0]"), s.stack("example:rice", 1));
                s.block_items.push((rice.0.block(), rice.1.item()));
                with_test_world(world, || {
                    for (ripe, cut, seed) in CROPS {
                        let one_less = vec![(seed.to_owned(), 2)];
                        let done = harvested(&mut s, ripe, (seed, 3));
                        assert_eq!(done, (cut.to_owned(), one_less.clone()));
                        let young = s.state(cut);
                        s.falls.push(young);
                        let done = harvested(&mut s, ripe, (seed, 3));
                        assert_eq!(done, (AIR.to_owned(), one_less), "too dark");
                    }
                    // Its lower half is still there, and goes after.
                    s.place([4, 63, 4], "minecraft:pitcher_crop[age=4,half=lower]");
                    let upper = "minecraft:pitcher_crop[age=4,half=upper]";
                    let (left, _) = harvested(&mut s, upper, ("minecraft:pitcher_pod", 1));
                    assert_eq!(left, AIR);
                });
            },
        );
    }

    /// Snow gives its drops to `PloughBlock.PloughFakePlayer`; every breaker breaks as nobody.
    /// `MovementBehaviour.dropItem` sets no pickup delay.
    #[test]
    fn a_plough_gives_snowballs_and_what_a_breaker_drops_is_there_to_take_at_once() {
        use crate::glue::trains::test_server::{STONE, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        const SNOW: &str = "minecraft:snow[layers=3]";
        const AT: [i32; 3] = [4, 64, 4];
        isolated_assembly(
            "glue::contraptions::actors::tests::a_plough_gives_snowballs_and_what_a_breaker_drops_is_there_to_take_at_once",
            || {
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[(SNOW, 2)],
                    &["minecraft:snowball", "minecraft:iron_shovel"],
                    |r| {
                        r.block_key("minecraft:snow");
                    },
                );
                with_test_world(world, || {
                    let (state, gift) = (s.state(STONE), s.stack(STONE, 3));
                    s.block_loot.insert(state, gift);
                    for (kind, block, gives) in [
                        (Kind::Plough, SNOW, Some("minecraft:snowball")),
                        (Kind::Plough, STONE, Some(STONE)),
                        (Kind::Drill, STONE, Some(STONE)),
                        (Kind::Drill, SNOW, None),
                    ] {
                        s.place(AT, block);
                        let mut by = Actor::new([0; 3], kind, Dir::North, -1);
                        by.position = Some([4.5, 64.5, 4.5]);
                        apply(&mut s.level(), [100, 64, 100], &by, Effect::Destroy(AT));
                        assert_eq!(s.broken_by.pop(), Some(None), "{kind:?} {block}");
                        let dropped = s.dropped_stacks.pop();
                        let wanted = gives.map(|g| s.stack(g, 1).item());
                        assert_eq!(dropped.map(|d| d.item()), wanted, "{kind:?} {block}");
                        assert_eq!(s.pickup_delays.pop(), gives.map(|_| 0));
                    }
                });
            },
        );
    }

    /// `OrientedContraptionEntity.nonDamageTicks`.
    #[test]
    fn a_new_structure_on_a_cart_hurts_nobody_for_ten_ticks() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::prelude::PlayersHost as _;
        isolated_assembly(
            "glue::contraptions::actors::tests::a_new_structure_on_a_cart_hurts_nobody_for_ten_ticks",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.fake.join(1, 101);
                s.standing.push((1, [4.5, 64.0, 4.5]));
                s.in_reach = vec![s.player(1).unwrap().entity()];
                with_test_world(world, || {
                    // The tick in which the drill hurts who stands in each cell it comes to.
                    let mut first = |spare_ticks| {
                        let mut carried = Carried {
                            actors: vec![Actor::new([0; 3], Kind::Drill, Dir::East, -1)],
                            spare_ticks,
                            ..Carried::default()
                        };
                        s.hurts.clear();
                        (1..30).find(|n| {
                            let at = [f64::from(3 + n % 2) + 0.5, 64.5, 4.5];
                            tick_each(&mut s.level(), [100, 64, 100], &mut carried, |_| {
                                (at, Dir::East)
                            });
                            !s.hurts.is_empty()
                        })
                    };
                    let spared = [0, actors::SPARE_TICKS].map(&mut first).map(Option::unwrap);
                    assert!(spared[0] < 4 && (10..13).contains(&spared[1]), "{spared:?}");
                });
            },
        );
    }

    #[test]
    fn addon_storage_rides_only_with_its_registered_entity() {
        use crate::glue::states::tests::{TANKS, VAULTS, storage_rig};
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;
        use create_engine::tank::{Fluid, Tank};

        isolated_assembly(
            "glue::contraptions::actors::tests::addon_storage_rides_only_with_its_registered_entity",
            || {
                const PLAYER: u128 = 42;
                let (mut server, mut world) = storage_rig();
                server.join(PLAYER);
                let stack = server.stack("minecraft:diamond", 7);
                let mut groups = Vec::new();
                for (offset, kind_index, wrong_index) in [(0, 1, 3), (4, 3, 1)] {
                    let vault = [1, 64, offset];
                    let tank = [1, 64, offset + 1];
                    for (pos, name) in [(vault, VAULTS[kind_index]), (tank, TANKS[kind_index])] {
                        server.place(pos, name);
                        let state = states::id(server.state(name)).unwrap();
                        world.apply_block_change(0, pos, 0, state, false);
                    }
                    world.tick_vaults(0);
                    server.container(vault, VAULTS[kind_index], create_engine::vault::SLOTS);
                    server.put_slot(vault, 19, Some(stack.clone()));
                    let mut kinds = Vec::new();
                    for names in [VAULTS, TANKS] {
                        let kind = states::alias_kind(server.state(names[kind_index])).unwrap();
                        let wrong = states::alias_kind(server.state(names[wrong_index])).unwrap();
                        kinds.push((kind, wrong));
                    }
                    for (pos, (kind, _)) in [(vault, kinds[0]), (tank, kinds[1])] {
                        server.set_entity_kind(pos, kind);
                    }
                    world.dims[0].tanks.get_mut(tank).unwrap().1.tank = Tank {
                        fluid: Some(Fluid::Water),
                        amount: 1000,
                    };
                    groups.push((vault, tank, kinds));
                }
                with_test_world(world, || {
                    for (vault, tank, kinds) in &groups {
                        assert!(
                            matches!(
                                storage_at(&mut server.level(), *vault),
                                Some(StorageTarget::Slots(_, _))
                            ),
                            "vault rides as mounted storage"
                        );
                        let told = take_shown_data(&mut server.level(), *vault).unwrap();
                        let shown = shown_data(&*server.level().host, &told, &[]);
                        let of =
                            Compound::from([(SHOWN_VAULT.into(), Tag::IntArray(vault.to_vec()))]);
                        assert_eq!(shown, of, "its clients are told which vault it is of");
                        let key = [500, 64, 500];
                        let kept = vec![([0; 3], told)];
                        HELD.with_borrow_mut(|m| m.insert(home(0, key), kept.clone()));
                        let saved = storage_to_nbt(&server.level(), key);
                        HELD.with_borrow_mut(HashMap::clear);
                        storage_from_nbt(&server.level(), key, saved.as_ref());
                        assert_eq!(
                            HELD.with_borrow(|m| m.get(&home(0, key)).cloned()),
                            Some(kept)
                        );
                        let clicked = crate::api::contraptions::MovingInteraction {
                            level: server.level().level,
                            player: server.level().host.player(PLAYER).unwrap(),
                            hand: crate::platform::Hand::Main,
                            state: server.state(VAULTS[1]),
                            local: [0; 3],
                            dim: 0,
                            clicked: Clicked::Anchored { anchor: key, key },
                        };
                        assert_eq!(clicked.block_data(&mut server), None, "no addon is");
                        HELD.with_borrow_mut(HashMap::clear);
                        let mut taken = TakenParts::new();
                        let data = take_block_data(&mut server.level(), *tank, &mut taken)
                            .expect("tank rides with its fluid");
                        let tank_data = data.tank.expect("the tank's contents");
                        assert_eq!(tank_data.tank.fluid, Some(Fluid::Water));
                        assert_eq!(tank_data.tank.amount, 1000);
                        for (pos, (_, wrong)) in [(vault, kinds[0]), (tank, kinds[1])] {
                            server.set_entity_kind(*pos, wrong);
                        }
                        assert!(
                            storage_at(&mut server.level(), *vault).is_none(),
                            "vault with another type does not ride"
                        );
                        let mut taken = TakenParts::new();
                        assert!(
                            take_block_data(&mut server.level(), *tank, &mut taken).is_none(),
                            "tank with another type does not ride"
                        );
                    }
                });
            },
        );
    }

    #[test]
    fn debug_carried_preserves_standing_tank_state() {
        use crate::glue::trains::test_server::{FLUID_TANK, TestServer, isolated_assembly};
        use crate::glue::world::{try_with_world, with_test_world};
        use create_engine::tank::{Fluid, Multi, Part, SavedTank, Tank};

        isolated_assembly(
            "glue::contraptions::actors::tests::debug_carried_preserves_standing_tank_state",
            || {
                let pos = [10, 64, 20];
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                s.place(pos, FLUID_TANK);
                world.dims[0].tanks.restore(
                    pos,
                    SavedTank {
                        part: Part {
                            controller: pos,
                            window: false,
                            update_connectivity: true,
                        },
                        multi: Some(Multi {
                            window: false,
                            tank: Tank {
                                fluid: Some(Fluid::Water),
                                amount: 1_000,
                            },
                            ..Multi::default()
                        }),
                    },
                );
                let before = world.dims[0].tanks.saved(pos);
                with_test_world(world, || {
                    let mut lv = s.level();
                    assert_eq!(lv.create_block(pos), Some(Block::FluidTank));
                    let line = debug_carried(&mut lv, pos);
                    assert_eq!(
                        try_with_world(|w| w.dims[0].tanks.saved(pos)).unwrap(),
                        before
                    );
                    assert!(line.contains(&format!("tank={before:?}")), "{line}");
                });
            },
        );
    }

    #[test]
    fn debug_carried_leaves_standing_belt_breakable() {
        use crate::glue::trains::test_server::{BELT, BELT_END, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::belt::{Inventory, Item};

        isolated_assembly(
            "glue::contraptions::actors::tests::debug_carried_leaves_standing_belt_breakable",
            || {
                let (controller, end) = ([10, 64, 20], [10, 64, 21]);
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                for (pos, state) in [(controller, BELT), (end, BELT_END)] {
                    s.place(pos, state);
                    world.block_loaded(0, pos, states::id(s.state(state)).unwrap());
                }
                let mut turns = world.block_entity_ticks(0, 0);
                while turns.next(&mut world).is_some() {}
                assert_eq!(world.belt_chain(0, end), Some(vec![controller, end]));
                let item = Item::new("minecraft:iron_ingot", 3, 0, false);
                world.read_belt_items(0, controller, Inventory::fresh(vec![item.clone()]));
                let start_state = states::id(s.state(BELT)).unwrap();

                with_test_world(world, || {
                    let mut lv = s.level();
                    assert_eq!(lv.create_block(end), Some(Block::Belt));
                    let line = debug_carried(&mut lv, end);
                    assert!(line.contains("BeltItems:"), "{line}");
                    assert!(line.contains("minecraft:iron_ingot"), "{line}");
                    assert!(line.contains("BeltShown:"), "{line}");
                    with_world(|w| {
                        // Inspection never detached the belt, so no tick restores it.
                        assert_eq!(w.belt_chain(0, end), Some(vec![controller, end]));
                        // This reaches belt_removed via the same path as a real block break.
                        w.apply_block_change(0, controller, start_state, 0, false);
                        let d = &w.dims[0];
                        let [(at, _, length, dropped, _)] = d.belt_drops.as_slice() else {
                            panic!("the controller should drop its item after inspection");
                        };
                        assert_eq!((*at, *length, dropped), (controller, 2, &item));
                        assert!(d.belt_of.is_empty());
                        assert!(d.belts.is_empty());
                        assert_eq!(d.belt_breaks, [end]);
                    })
                    .unwrap();
                });
            },
        );
    }

    /// A block on a rope pulley's or an elevator's structure is in reach beside where the
    /// structure is now, not where it started or far away.
    #[test]
    fn blocks_hanging_from_a_pulley_are_clicked_where_they_are_now() {
        use crate::glue::trains::test_server::{STONE, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::prelude::PlayersHost as _;
        use create_engine::elevator::{ColumnKey, Elevator};
        use create_engine::pulley::Pulley;

        isolated_assembly(
            "glue::contraptions::actors::tests::blocks_hanging_from_a_pulley_are_clicked_where_they_are_now",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let stone = super::super::num(s.state(STONE));
                    let blocks = vec![([0, 0, 0], stone), ([1, 0, 0], stone)];
                    let (rope, elevator) = ([0, 120, 0], [50, 120, 0]);
                    let (start, now) = (60, 100);
                    let mut p = Pulley::new([0, start, 0], 59, 120, blocks.clone());
                    p.offset = (119 - now) as f32;
                    let column = ColumnKey {
                        x: 48,
                        z: 0,
                        side: Dir::East,
                    };
                    let mut e = Elevator::new(120, [50, start, 0], 59, 120, column, 0, blocks, 384);
                    e.y = f64::from(now) + 0.5;
                    with_world(|w| {
                        w.dims[0].lifts.pulleys.insert(rope, p);
                        w.dims[0].lifts.elevators.insert(elevator, e);
                    });
                    s.fake.join(7, 7);
                    let mut reaches = |key: [i32; 3], y: i32| {
                        let feet = [f64::from(key[0]) + 2.0, f64::from(y), 2.0];
                        s.standing = vec![(7, feet)];
                        let player = s.player(7).unwrap();
                        let clicked = Clicked::Anchored { anchor: key, key };
                        in_click_reach(&mut s.level(), player, clicked, [1, 0, 0])
                    };
                    for key in [rope, elevator] {
                        assert!(reaches(key, now), "{key:?} beside it");
                        assert!(!reaches(key, start), "{key:?} where it started");
                        assert!(!reaches(key, 200), "{key:?} far over it");
                    }
                });
            },
        );
    }

    #[test]
    fn failed_mounted_slot_write_returns_the_exact_stack() {
        let mut calls = Vec::new();
        let left = rejected_slots(
            &[
                Some(("iron", 4)),
                None,
                Some(("gold", 7)),
                Some(("diamond", 2)),
            ],
            3,
            |i, stack| {
                calls.push((i, *stack));
                if i == 0 { Ok(true) } else { Err("refused") }
            },
        );
        assert_eq!(calls, vec![(0, ("iron", 4)), (2, ("gold", 7))]);
        assert_eq!(left, vec![("gold", 7), ("diamond", 2)]);
    }

    #[test]
    fn a_slot_that_already_holds_the_stack_is_not_rejected() {
        let stored = [
            Some(("iron", 4)),
            Some(("gold", 7)),
            None,
            Some(("diamond", 2)),
        ];
        let mut kept = Vec::new();
        let left = rejected_slots(&stored, 4, |i, stack| {
            let put = match i {
                0 => Ok(true),
                1 => Ok(false),
                _ => Err("refused"),
            };
            if put.is_ok() {
                kept.push(*stack);
            }
            put
        });
        assert_eq!(kept, vec![("iron", 4), ("gold", 7)]);
        assert_eq!(left, vec![("diamond", 2)]);
        let count = |it: &[(&str, u32)]| it.iter().map(|s| s.1).sum::<u32>();
        assert_eq!(count(&kept) + count(&left), 13);
    }

    /// A slot write into a block that already holds the identical stack answers `Ok(false)`.
    fn identical(_: usize, _: &(&str, u32)) -> Result<bool, &'static str> {
        Ok(false)
    }

    type Stack = (&'static str, u32);

    /// A world whose accepted slot writes answer `Ok(false)`, as onto an identical stack.
    /// `entity` is `Some(true)` for a Create entity, `Some(false)` for another's, `None` for none.
    #[derive(Default)]
    struct Fake {
        now: Option<Block>,
        storage: bool,
        entity: Option<bool>,
        /// The kind of the block entity in the world.
        kind: Option<&'static str>,
        /// A stack the carried saved data holds in its `Items`.
        saved_items: Option<Stack>,
        replaced: Vec<[i32; 3]>,
        lookups: Cell<usize>,
        storage_lookups: Cell<usize>,
        restores: usize,
        merges: usize,
        restored_storage: Vec<([i32; 3], Vec<Option<Stack>>)>,
        restored_slots: Vec<([i32; 3], Vec<Option<Stack>>)>,
        merged_at: Vec<[i32; 3]>,
        unstaged: Vec<[i32; 3]>,
        held_seen: RefCell<Vec<create_engine::deployer::Stack>>,
        reject_storage: Option<Stack>,
        drops: Vec<([i32; 3], Stack)>,
    }

    impl StorageRelease<Stack> for Fake {
        type Target = [i32; 3];

        fn storage_target(&mut self, p: [i32; 3]) -> Option<Self::Target> {
            self.storage_lookups.set(self.storage_lookups.get() + 1);
            self.storage.then_some(p)
        }

        fn restore_storage(&mut self, p: Self::Target, stored: Vec<Option<Stack>>) -> Vec<Stack> {
            self.restores += 1;
            let mut accepted = vec![None; stored.len().min(20)];
            let left = rejected_slots(&stored, accepted.len(), |i, stack| {
                if self.reject_storage == Some(*stack) {
                    return Err("refused");
                }
                accepted[i] = Some(*stack);
                identical(i, stack)
            });
            self.restored_storage.push((p, accepted));
            left
        }

        fn drop_stack(&mut self, p: [i32; 3], stack: Stack) {
            self.drops.push((p, stack));
        }
    }

    impl HeldRelease<Stack> for Fake {
        type Entity = ([i32; 3], bool);

        fn staged_held(
            &mut self,
            _: [i32; 3],
            tank_cells: &[[i32; 3]],
        ) -> Option<create_engine::deployer::Deployer> {
            self.unstaged.extend_from_slice(tank_cells);
            None
        }

        fn deployer_stack(&self, stack: &create_engine::deployer::Stack) -> Option<Stack> {
            self.held_seen.borrow_mut().push(stack.clone());
            Some(("held", u32::from(stack.count)))
        }

        fn own_stacks(&self, own: &Compound) -> Vec<Stack> {
            let n = own.len() as u32;
            (n > 0).then_some(("own", n)).into_iter().collect()
        }

        fn block_entity(&self, p: [i32; 3]) -> Option<Self::Entity> {
            self.lookups.set(self.lookups.get() + 1);
            self.entity.map(|create| (p, create))
        }

        fn is_create_entity(&self, (_, create): Self::Entity) -> bool {
            create
        }

        fn entity_kind(&self, _: Self::Entity) -> Option<String> {
            self.kind.map(String::from)
        }

        fn replace_data(&mut self, (p, _): Self::Entity, _: &Compound) -> bool {
            self.replaced.push(p);
            true
        }

        fn push_items_of(&self, _: Option<&str>, _: &Compound, mut push: impl FnMut(Stack)) {
            if let Some(stack) = self.saved_items {
                push(stack);
            }
        }

        fn create_block(&self, _: [i32; 3]) -> Option<Block> {
            self.now
        }

        fn merge_own(&mut self, p: [i32; 3], _: Self::Entity, _: Block, _: &Compound) {
            self.merges += 1;
            self.merged_at.push(p);
        }

        fn restore_pot(&mut self, _: [i32; 3], slots: Vec<Option<Stack>>) -> Vec<Stack> {
            slots.into_iter().flatten().collect()
        }

        fn restore_slots(&mut self, (p, _): Self::Entity, slots: Vec<Option<Stack>>) -> Vec<Stack> {
            self.restores += 1;
            let left = rejected_slots(&slots, slots.len(), identical);
            self.restored_slots.push((p, slots));
            left
        }
    }

    fn moved(o: [i32; 3]) -> [i32; 3] {
        [o[0] + 10, o[1], o[2]]
    }

    fn belt(slots: Vec<Option<Stack>>) -> BlockData<Stack> {
        BlockData {
            slots,
            block: Some(Block::Belt),
            own: Some(Compound::new()),
            ..BlockData::default()
        }
    }

    #[test]
    fn return_refused_storage_restores_refused_cell_and_keeps_cleared_cell() {
        let origin = [10, 20, 30];
        let standing = [11, 20, 30];
        let place = |o| add(origin, o);
        let iron = Some(("iron", 4));
        let gold = Some(("gold", 7));
        let stored = vec![([0, 0, 0], vec![iron]), ([1, 0, 0], vec![gold])];
        let partial = HashSet::from([standing]);

        let mut carried = stored.clone();
        let mut world = Fake {
            storage: true,
            ..Fake::default()
        };
        let refused = take_refused(&mut carried, origin, &partial);
        assert_eq!(carried, [([0, 0, 0], vec![iron])]);
        release_stored(&mut world, refused, place, |_| true);
        assert_eq!(world.restored_storage, [(standing, vec![gold])]);
        assert!(world.drops.is_empty());

        let mut carried = stored.clone();
        let refused = take_refused(&mut carried, origin, &HashSet::from([origin, standing]));
        assert!(carried.is_empty());
        world.restored_storage.clear();
        release_stored(&mut world, refused, place, |_| true);
        assert_eq!(
            world.restored_storage,
            [(origin, vec![iron]), (standing, vec![gold])]
        );
        assert!(world.drops.is_empty());

        let mut carried = stored;
        carried[1].1.push(iron);
        world.restored_storage.clear();
        world.reject_storage = gold;
        let refused = take_refused(&mut carried, origin, &partial);
        assert_eq!(carried, [([0, 0, 0], vec![iron])]);
        release_stored(&mut world, refused, place, |_| true);
        assert_eq!(world.restored_storage, [(standing, vec![None, iron])]);
        assert_eq!(world.drops, [(standing, ("gold", 7))]);
    }

    #[test]
    fn return_refused_held_restores_refused_block_entity_and_keeps_cleared_cell() {
        let origin = [10, 20, 30];
        let standing = [11, 20, 30];
        let iron = vec![Some(("iron", 4))];
        let gold = vec![Some(("gold", 7))];
        let mut carried = vec![
            ([0, 0, 0], belt(iron.clone())),
            ([1, 0, 0], belt(gold.clone())),
        ];
        let refused = take_refused(&mut carried, origin, &HashSet::from([standing]));
        let [(offset, data)] = carried.as_slice() else {
            panic!("only the cleared cell should keep its cargo");
        };
        assert_eq!(*offset, [0, 0, 0]);
        assert_eq!(data.slots, iron);
        let mut world = Fake {
            now: Some(Block::Belt),
            entity: Some(true),
            ..Fake::default()
        };
        let drops = release_held_data(&mut world, refused, |o| add(origin, o), |_| true);
        assert_eq!(world.merged_at, [standing]);
        assert_eq!(world.restored_slots, [(standing, gold)]);
        assert!(drops.is_empty());
    }

    /// A chest's saved data held by a contraption, as `take_block_data` keeps it.
    fn chest<T>(kind: Option<&str>) -> BlockData<T> {
        BlockData {
            data: Some(Compound::new()),
            entity_kind: kind.map(String::from),
            ..BlockData::default()
        }
    }

    #[test]
    fn a_non_create_block_entity_shows_its_whole_saved_data_under_its_kind() {
        let mut data = Compound::new();
        data.insert("front_text".into(), Tag::Compound(Compound::new()));
        let d = BlockData::<crate::platform::ItemStack> {
            data: Some(data),
            entity_kind: Some("minecraft:sign".into()),
            ..BlockData::default()
        };
        let shown = shown_data(&crate::platform::testing::FakeHost::new(), &d, &d.slots);
        assert_eq!(
            shown.get(&"id".into()),
            Some(&Tag::String("minecraft:sign".into()))
        );
        assert!(shown.get(&"front_text".into()).is_some());
    }

    /// An older version's save shows no filter in a roller's slot: it is shown as the column
    /// with the roller loads.
    #[test]
    fn an_older_save_s_roller_shows_its_filter_as_its_column_loads() {
        use crate::glue::deployer_clicks::{POS, place, run};
        use crate::glue::trains::test_server::{ROLLER, TestServer};
        use crate::glue::world::with_world;
        run(
            "glue::contraptions::actors::tests::an_older_save_s_roller_shows_its_filter_as_its_column_loads",
            &[(ROLLER, 0)],
            &[],
            |s| {
                place(s, POS, ROLLER);
                s.fake.level.block_entity(POS);
                s.entity_data.insert(POS, Compound::new());
                let cobble = Some("minecraft:cobblestone".into());
                with_world(|w| w.dims[0].rollers.insert(POS, (cobble, Default::default())));
                use crate::glue::subsystem::Subsystem as _;
                let load = |s: &mut TestServer, chunk| {
                    super::super::Contraptions.chunk_load(&mut s.level(), chunk, &Compound::new());
                };
                load(s, [1, 0]);
                assert_eq!(s.entity_data[&POS].get(&FILTER_KEY.into()), None);
                load(s, [0, 0]);
                let shown = Tag::String("minecraft:cobblestone".into());
                assert_eq!(s.entity_data[&POS].get(&FILTER_KEY.into()), Some(&shown));
            },
        );
    }

    const FILTER_KEY: &str = crate::glue::logistics::FILTER_SHOWN;

    /// A crate, content observer or threshold switch taken by an older version carries no shown
    /// filter: its clients are shown the one in its saved data.
    #[test]
    fn a_riding_block_shows_the_filter_in_its_saved_data() {
        let key = crate::glue::logistics::FILTER_SHOWN;
        let filter = Tag::compound([("id", Tag::String("minecraft:gold_ingot".into()))]);
        for (block, own, shown) in [
            (
                Block::CreativeCrate,
                ("Supply", Tag::String("minecraft:diamond".into())),
                "minecraft:diamond",
            ),
            (
                Block::ContentObserver,
                ("Filter", filter.clone()),
                "minecraft:gold_ingot",
            ),
            (
                Block::StockpileSwitch,
                ("Filter", filter),
                "minecraft:gold_ingot",
            ),
        ] {
            let d = BlockData::<crate::platform::ItemStack> {
                block: Some(block),
                own: Some(Compound::from([(own.0.into(), own.1)])),
                ..BlockData::default()
            };
            let data = shown_data(&crate::platform::testing::FakeHost::new(), &d, &d.slots);
            assert_eq!(
                data.get(&key.into()),
                Some(&Tag::String(shown.into())),
                "{block:?}"
            );
        }
        let d = BlockData::<crate::platform::ItemStack> {
            block: Some(Block::CreativeCrate),
            ..BlockData::default()
        };
        let data = shown_data(&crate::platform::testing::FakeHost::new(), &d, &d.slots);
        assert_eq!(data.get(&key.into()), Some(&Tag::String("".into())));
        let d = BlockData::<crate::platform::ItemStack> {
            block: Some(Block::Depot),
            ..BlockData::default()
        };
        let data = shown_data(&crate::platform::testing::FakeHost::new(), &d, &d.slots);
        assert_eq!(data.get(&key.into()), None);
    }

    #[test]
    fn long_items_in_a_moving_block_are_shown_short() {
        use crate::glue::logistics::names::{self, testing};
        let item = || names::saved(&testing::chestplate());
        let items = |key: &str| Compound::from([(key.into(), Tag::List(vec![item()]))]);
        let held = BlockData::<crate::platform::ItemStack> {
            block: Some(Block::MechanicalArm),
            own: Some(items("Own")),
            engine: Some(Compound::from([("held".into(), item())])),
            ..BlockData::default()
        };
        // As vanilla saves every block entity: with `components`, mostly empty.
        let mut data = items("Items");
        data.insert("components".into(), Tag::Compound(Compound::new()));
        let shelf = BlockData::<crate::platform::ItemStack> {
            data: Some(data),
            entity_kind: Some("minecraft:shelf".into()),
            ..BlockData::default()
        };
        let host = crate::platform::testing::FakeHost::new();
        let shown = [
            shown_data(&host, &held, &held.slots),
            shown_data(&host, &shelf, &shelf.slots),
        ];
        assert!(shown[1].contains_key(&"components".into()));
        for (c, key) in [(&shown[0], "Own"), (&shown[1], "Items")] {
            let Some(Tag::List(l)) = c.get(&key.into()) else {
                panic!("a list");
            };
            testing::assert_drawn_the_same(&names::read(l.first()).unwrap(), names::SHOWN_MAX);
        }
        let Some(Tag::Compound(carried)) = shown[0].get(&SHOWN_CARRIED.into()) else {
            panic!("what the engine kept");
        };
        let name = names::read(carried.get(&"held".into())).unwrap();
        testing::assert_drawn_the_same(&name, names::SHOWN_MAX);
    }

    /// A moving spout's fluid, kept whole for its landing.
    #[test]
    fn a_big_fluid_in_a_moving_block_is_shown_short() {
        use crate::glue::logistics::names::testing::goos;
        use create_engine::tank::{Codes, Fluid};
        for key in &goos()[1..] {
            let mut codes = Codes::default();
            codes.code(Fluid::of_key(key));
            let mut engine = Compound::new();
            crate::glue::fluids::put_fluid_keys(&mut engine, "SpoutTank", codes);
            let spout = BlockData::<crate::platform::ItemStack> {
                block: Some(Block::Spout),
                engine: Some(engine),
                ..BlockData::default()
            };
            let host = crate::platform::testing::FakeHost::new();
            let Some(Tag::Compound(shown)) =
                shown_data(&host, &spout, &spout.slots).remove(&SHOWN_CARRIED.into())
            else {
                panic!("what the engine kept");
            };
            assert_eq!(
                crate::glue::fluids::fluid_keys(&shown, "SpoutTank"),
                ["addon:goo"]
            );
        }
    }

    #[test]
    fn saved_data_loads_into_a_block_entity_of_the_kind_it_came_from() {
        let mut world = Fake {
            entity: Some(false),
            kind: Some("minecraft:chest"),
            saved_items: Some(("iron", 4)),
            ..Fake::default()
        };
        let list = vec![([1, 2, 3], chest(Some("minecraft:chest")))];
        let drops = release_held_data(&mut world, list, moved, |_| true);
        assert_eq!(world.replaced, [[11, 2, 3]]);
        assert!(drops.is_empty());
    }

    #[test]
    fn saved_data_of_another_kind_of_block_entity_drops_its_items_unloaded() {
        // A chest landed on a cell where a furnace's block entity now is, and a chest cell
        // with no block entity at all.
        for (entity, kind) in [(Some(false), Some("minecraft:furnace")), (None, None)] {
            let mut world = Fake {
                entity,
                kind,
                saved_items: Some(("iron", 4)),
                ..Fake::default()
            };
            let list = vec![([1, 2, 3], chest(Some("minecraft:chest")))];
            let drops = release_held_data(&mut world, list, moved, |_| true);
            assert!(
                world.replaced.is_empty(),
                "no write into the wrong block entity"
            );
            assert_eq!(drops, [([11, 2, 3], ("iron", 4))]);
        }
    }

    #[test]
    fn saved_data_without_a_kind_loads_into_any_non_create_block_entity() {
        let mut world = Fake {
            entity: Some(false),
            kind: Some("minecraft:furnace"),
            saved_items: Some(("iron", 4)),
            ..Fake::default()
        };
        let list = vec![([1, 2, 3], chest(None))];
        let drops = release_held_data(&mut world, list, moved, |_| true);
        assert_eq!(world.replaced, [[11, 2, 3]]);
        assert!(drops.is_empty());
    }

    #[test]
    fn a_saved_block_entity_kind_round_trips_and_older_saves_have_none() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::actors::tests::a_saved_block_entity_kind_round_trips_and_older_saves_have_none",
            || {
                let key = [10, 64, 20];
                let (mut s, _world) =
                    crate::glue::trains::test_server::TestServer::with_carts(&[], |_| {});
                let lv = s.level();
                let kind_of = |lv: &ServerLevel<'_>| {
                    HELD.with_borrow_mut(|m| m.remove(&home(lv.dim, key)))
                        .map(|list| list[0].1.entity_kind.clone())
                };
                HELD.with_borrow_mut(|m| {
                    m.insert(
                        home(lv.dim, key),
                        vec![([1, 0, 0], chest(Some("minecraft:chest")))],
                    )
                });
                let tag = held_to_nbt(&lv, key).unwrap();
                storage_from_nbt(&lv, key, Some(&tag));
                assert_eq!(kind_of(&lv), Some(Some("minecraft:chest".to_string())));

                // A save from before the kind was kept has no `kind`.
                let Tag::List(mut blocks) = tag else {
                    panic!("a list of blocks");
                };
                let Some(Tag::Compound(block)) = blocks.first_mut() else {
                    panic!("a block");
                };
                let Some(Tag::Compound(held)) = block.get_mut(&"held".into()) else {
                    panic!("its held data");
                };
                assert!(held.remove(&"kind".into()).is_some());
                storage_from_nbt(&lv, key, Some(&Tag::List(blocks)));
                assert_eq!(kind_of(&lv), Some(None));
            },
        );
    }

    #[test]
    fn prune_held_tanks_splits_partial_and_drops_missing_controller() {
        use create_engine::tank::{Fluid, Multi, Tank};

        let origin = [10, 20, 30];
        let tall = Multi {
            width: 1,
            height: 3,
            window: true,
            tank: Tank {
                fluid: Some(Fluid::Water),
                amount: 8_000 * 2 + 1_000,
            },
        };
        let cell = || Multi {
            width: 1,
            height: 1,
            window: true,
            tank: Tank {
                fluid: Some(Fluid::Water),
                amount: 8_000,
            },
        };
        let carried = || -> Vec<([i32; 3], BlockData<Stack>)> {
            vec![(
                [0, 0, 0],
                BlockData {
                    tank: Some(tall),
                    ..BlockData::default()
                },
            )]
        };
        let mut list = carried();
        let cleared = HashSet::from([[0, 0, 0], [0, 1, 0]]);
        let standing =
            prune_held_tanks(&mut list, origin, &cleared, &HashSet::from([[10, 22, 30]]));
        assert_eq!(standing.len(), 1);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].0, [0, 0, 0]);
        assert_eq!(list[0].1.tank, Some(cell()));
        assert_eq!(list[1].0, [0, 1, 0]);
        assert_eq!(list[1].1.tank, Some(cell()));
        let mut list = carried();
        let cleared = HashSet::from([[0, 1, 0], [0, 2, 0]]);
        prune_held_tanks(&mut list, origin, &cleared, &HashSet::from([origin]));
        assert_eq!(list[0].1.tank, None);
        // A tank with no refused cell is left as it is.
        let mut list = carried();
        let all = HashSet::from([[0, 0, 0], [0, 1, 0], [0, 2, 0]]);
        assert!(prune_held_tanks(&mut list, origin, &all, &HashSet::new()).is_empty());
        assert_eq!(list[0].1.tank, Some(tall));
    }

    #[test]
    fn held_slots_of_an_unplaced_position_drop_even_over_an_identical_stack() {
        let slots = vec![Some(("iron", 4)), None, Some(("gold", 7))];
        // Not placed, a different Create block placed, a non-Create block placed, nothing of
        // ours placed there, and the same Create block placed over a non-Create entity (its own
        // data still merges into that entity, the slots drop without a slot write) or over no
        // entity (neither merges nor writes slots).
        for (placed, now, entity, merges) in [
            (false, Some(Block::Belt), Some(true), 0),
            (true, Some(Block::Deployer), Some(true), 0),
            (true, None, Some(false), 0),
            (false, None, None, 0),
            (true, Some(Block::Belt), Some(false), 1),
            (true, Some(Block::Belt), None, 0),
        ] {
            let mut world = Fake {
                now,
                entity,
                ..Fake::default()
            };
            let list = vec![([1, 2, 3], belt(slots.clone()))];
            let drops = release_held_data(&mut world, list, moved, |_| placed);
            assert_eq!(world.restores, 0, "no write onto the block already there");
            assert_eq!(world.merges, merges);
            assert_eq!(
                world.lookups.get(),
                usize::from(placed),
                "one lookup, if placed"
            );
            assert_eq!(
                drops,
                vec![([11, 2, 3], ("iron", 4)), ([11, 2, 3], ("gold", 7))]
            );
        }
    }

    #[test]
    fn mounted_storage_of_an_unplaced_position_drops_even_over_an_identical_stack() {
        let stored = vec![([1, 2, 3], vec![Some(("iron", 4)), Some(("gold", 7)), None])];
        // An unplaced storage cell, and a placed cell that is no storage block.
        for (placed, storage) in [(false, true), (true, false)] {
            let mut world = Fake {
                storage,
                ..Fake::default()
            };
            release_stored(&mut world, stored.clone(), moved, |_| placed);
            assert_eq!(world.restores, 0);
            assert_eq!(
                world.storage_lookups.get(),
                usize::from(placed),
                "no storage lookup for an unplaced cell"
            );
            assert_eq!(
                world.drops,
                vec![([11, 2, 3], ("iron", 4)), ([11, 2, 3], ("gold", 7))]
            );
        }
    }

    #[test]
    fn a_placed_same_block_keeps_an_identical_stack_without_duplicating_it() {
        let slots = vec![Some(("iron", 4)), Some(("gold", 7))];
        let mut world = Fake {
            now: Some(Block::Belt),
            entity: Some(true),
            ..Fake::default()
        };
        let list = vec![([1, 2, 3], belt(slots.clone()))];
        let drops = release_held_data(&mut world, list, moved, |_| true);
        assert_eq!(world.lookups.get(), 1, "one lookup for merge and restore");
        assert_eq!(world.restores, 1);
        assert_eq!(world.merges, 1);
        assert!(drops.is_empty());
        let mut world = Fake {
            storage: true,
            ..Fake::default()
        };
        release_stored(&mut world, vec![([1, 2, 3], slots)], moved, |_| true);
        assert_eq!(world.storage_lookups.get(), 1, "one storage lookup");
        assert_eq!(world.restores, 1);
        assert!(world.drops.is_empty());
    }

    type Standing = Option<([i32; 3], u32, i32, bool)>;

    /// What a refusal of `refused` leaves of a tank `height` blocks high at the origin of a
    /// contraption, filled with `amount` of water: the fluid the contraption carries, and for
    /// each block (bottom first) its tank in the world (controller, fluid, size) and whether
    /// it will form again.
    fn refused_tank(height: u8, amount: u32, refused: &[[i32; 3]]) -> (u32, Vec<Standing>) {
        use crate::glue::trains::test_server::{FLUID_TANK, TestServer};
        use crate::glue::world::with_test_world;
        use create_engine::tank::{Fluid, Multi, Tank};

        let (key, origin) = ([10, 64, 20], [10, 64, 20]);
        let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
        let cells: Vec<[i32; 3]> = (0..i32::from(height))
            .map(|y| add(origin, [0, y, 0]))
            .collect();
        for &p in &cells {
            s.place(p, FLUID_TANK);
        }
        let tank = Multi {
            height,
            tank: Tank {
                fluid: Some(Fluid::Water),
                amount,
            },
            ..Multi::default()
        };
        world.dims[0].tanks.load(origin, Some(tank));
        for &p in &cells[1..] {
            world.dims[0].tanks.load(p, None);
        }
        let id = crate::glue::contraptions::num(s.state(FLUID_TANK));
        let blocks: Vec<([i32; 3], u32)> =
            (0..i32::from(height)).map(|y| ([0, y, 0], id)).collect();
        let refused: HashSet<[i32; 3]> = refused.iter().copied().collect();
        with_test_world(world, || {
            let mut lv = s.level();
            let (taken_parts, _) = carry_storage(&mut lv, key, origin, &blocks);
            assert!(with_world(|w| w.dims[0].tanks.parts.is_empty()).unwrap());
            let cleared: Vec<_> = blocks
                .iter()
                .filter(|(o, _)| !refused.contains(&add(origin, *o)))
                .copied()
                .collect();
            return_refused_cargo(&mut lv, key, origin, &cleared, &taken_parts, &refused);
            let carried = carried_tanks(0, key)
                .iter()
                .map(|m| m.mounted().tank.amount)
                .sum::<u32>();
            let standing = with_world(|w| {
                let tanks = &w.dims[0].tanks;
                cells
                    .iter()
                    .map(|&p| {
                        let (c, m) = tanks.get(p)?;
                        Some((
                            c,
                            m.tank.amount,
                            m.blocks(),
                            tanks.parts[&p].update_connectivity,
                        ))
                    })
                    .collect()
            })
            .unwrap();
            (carried, standing)
        })
    }

    /// A tank of four, `standing` of it on disk already as a crash left it and the rest landing: the
    /// tanks there then, with what they hold.
    fn torn_tank(standing: &[[i32; 3]]) -> Vec<([i32; 3], u8, u32)> {
        use crate::glue::trains::test_server::{FLUID_TANK, TestServer};
        use crate::glue::world::with_test_world;
        use create_engine::tank::{Fluid, Multi, Part, SavedTank, Tank, blocks};

        let (key, origin) = ([10, 64, 20], [15, 64, 20]);
        let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
        let tank = Multi {
            width: 2,
            tank: Tank {
                fluid: Some(Fluid::Water),
                amount: 30_000,
            },
            ..Multi::default()
        };
        let cells: Vec<[i32; 3]> = blocks(origin, 2, 1).collect();
        let stands = |p: [i32; 3]| standing.contains(&p);
        for &p in cells.iter().filter(|p| stands(**p)) {
            s.place(p, FLUID_TANK);
            let part = Part {
                controller: origin,
                window: true,
                update_connectivity: false,
            };
            let multi = (p == origin).then_some(tank);
            world.dims[0].tanks.restore(p, SavedTank { part, multi });
        }
        with_test_world(world, || {
            let held = BlockData {
                tank: Some(tank),
                block: Some(Block::FluidTank),
                ..BlockData::default()
            };
            HELD.with_borrow_mut(|m| m.insert(home(0, key), vec![([0; 3], held)]));
            let place = |o| add(origin, o);
            let lands = |p: [i32; 3]| cells.contains(&p) && !stands(p);
            forget_carried(0, key, |o| !lands(place(o)));
            expect_back(&mut s.level(), key, place, lands);
            for &p in cells.iter().filter(|p| lands(**p)) {
                s.place(p, FLUID_TANK);
            }
            release_storage(&mut s.level(), key, place, lands);
            assert!(s.dropped_items.is_empty() && s.dropped.is_empty());
            with_world(|w| {
                let tanks = &mut w.dims[0].tanks;
                for &p in cells.iter().filter(|p| lands(**p)) {
                    tanks.place(p);
                }
                tanks.settle_arriving(i64::MAX, |_| true);
                for &p in &cells {
                    tanks.tick(p);
                }
                assert!(tanks.arriving.is_empty());
                assert!(cells.iter().all(|p| tanks.get(*p).is_some()));
                let mut all: Vec<_> = tanks.multis.iter().collect();
                all.sort_by_key(|t| *t.0);
                all.into_iter()
                    .map(|(p, m)| (*p, m.width, m.tank.amount))
                    .collect()
            })
            .unwrap()
        })
    }

    #[test]
    fn a_tank_torn_by_a_crash_lands_with_all_its_fluid() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::actors::tests::a_tank_torn_by_a_crash_lands_with_all_its_fluid",
            || {
                let (west, east) = ([[15, 64, 20], [15, 64, 21]], [[16, 64, 20], [16, 64, 21]]);
                for standing in [&[][..], &west, &east] {
                    assert_eq!(
                        torn_tank(standing),
                        [([15, 64, 20], 2, 30_000)],
                        "{standing:?}"
                    );
                }
            },
        );
    }

    #[test]
    fn a_refused_single_block_tank_stands_with_its_fluid() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::actors::tests::a_refused_single_block_tank_stands_with_its_fluid",
            || {
                let amount = 8_000;
                let (carried, standing) = refused_tank(1, amount, &[[10, 64, 20]]);
                assert_eq!(carried, 0);
                assert_eq!(standing, [Some(([10, 64, 20], amount, 1, false))]);
            },
        );
    }

    #[test]
    fn zero_cleared_tank_refusal_keeps_pending_connectivity() {
        use crate::glue::trains::test_server::{FLUID_TANK, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::zero_cleared_tank_refusal_keeps_pending_connectivity",
            || {
                let removed = [10, 63, 20];
                let lower = [10, 64, 20];
                let upper = [10, 65, 20];
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                s.place(lower, FLUID_TANK);
                s.place(upper, FLUID_TANK);
                let tanks = &mut world.dims[0].tanks;
                for p in [removed, lower, upper] {
                    tanks.place(p);
                }
                assert_eq!(tanks.controller(upper), Some(removed));
                tanks.parts.get_mut(&lower).unwrap().window = false;
                tanks.remove(removed);
                let pending = tanks.saved(lower).unwrap();
                assert!(pending.part.update_connectivity);
                assert_eq!(tanks.controller(upper), Some(upper));

                let id = crate::glue::contraptions::num(s.state(FLUID_TANK));
                let blocks = [([0, 0, 0], id)];
                with_test_world(world, || {
                    let mut lv = s.level();
                    let (taken_parts, _) = carry_storage(&mut lv, lower, lower, &blocks);
                    assert_eq!(taken_parts, HashMap::from([(lower, pending.part)]));
                    return_refused_cargo(
                        &mut lv,
                        lower,
                        lower,
                        &[],
                        &taken_parts,
                        &HashSet::from([lower]),
                    );
                    with_world(|w| {
                        let tanks = &mut w.dims[0].tanks;
                        assert_eq!(tanks.saved(lower), Some(pending));
                        tanks.tick(lower);
                        assert_eq!(tanks.controller(upper), Some(lower));
                        assert_eq!(tanks.multis[&lower].height, 2);
                    })
                    .unwrap();
                });
            },
        );
    }

    #[test]
    fn a_wholly_refused_multiblock_tank_stands_whole() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::actors::tests::a_wholly_refused_multiblock_tank_stands_whole",
            || {
                let amount = 8_000 + 1_000;
                let (carried, standing) = refused_tank(2, amount, &[[10, 64, 20], [10, 65, 20]]);
                assert_eq!(carried, 0);
                assert_eq!(
                    standing,
                    [
                        Some(([10, 64, 20], amount, 2, false)),
                        Some(([10, 64, 20], amount, 2, false)),
                    ]
                );
            },
        );
    }

    #[test]
    fn a_refused_tank_spanning_an_unloaded_column_keeps_its_full_fluid() {
        use crate::glue::trains::test_server::{FLUID_TANK, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::tank::{Fluid, Multi, Tank};
        const CAPACITY: u32 = 8000;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_refused_tank_spanning_an_unloaded_column_keeps_its_full_fluid",
            || {
                let origin = [15, 64, 20];
                let loaded = [origin, [15, 64, 21]];
                let unloaded = [[16, 64, 20], [16, 64, 21]];
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                for p in loaded {
                    s.place(p, FLUID_TANK);
                }
                let tank = Multi {
                    width: 2,
                    tank: Tank {
                        fluid: Some(Fluid::Water),
                        amount: CAPACITY + 1_000,
                    },
                    ..Multi::default()
                };
                let tanks = &mut world.dims[0].tanks;
                tanks.load(origin, Some(tank));
                for p in [loaded[1], unloaded[0], unloaded[1]] {
                    tanks.load(p, None);
                }
                tanks.unload_column(1, 1);
                let id = crate::glue::contraptions::num(s.state(FLUID_TANK));
                let blocks = [([0, 0, 0], id), ([0, 0, 1], id)];
                with_test_world(world, || {
                    let mut lv = s.level();
                    let (taken_parts, _) = carry_storage(&mut lv, origin, origin, &blocks);
                    return_refused_cargo(
                        &mut lv,
                        origin,
                        origin,
                        &[],
                        &taken_parts,
                        &HashSet::from(loaded),
                    );
                    let carried = carried_tanks(0, origin)
                        .iter()
                        .map(|m| m.mounted().tank.amount)
                        .sum::<u32>();
                    assert_eq!(carried, 0);
                    with_world(|w| {
                        let tanks = &mut w.dims[0].tanks;
                        for p in loaded {
                            let (controller, standing) = tanks.get(p).unwrap();
                            assert_eq!(controller, origin);
                            assert_eq!(*standing, tank);
                            assert_eq!(standing.blocks(), 4);
                        }
                        for p in unloaded {
                            assert!(!tanks.parts.contains_key(&p));
                            tanks.load(p, None);
                            assert_eq!(tanks.get(p), Some((origin, &tank)));
                        }
                    })
                    .unwrap();
                });
            },
        );
    }

    #[test]
    fn a_refused_member_with_unloaded_controller_keeps_its_controller_pointer() {
        use crate::glue::trains::test_server::{FLUID_TANK, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::tank::{Fluid, Multi, Tank};

        isolated_assembly(
            "glue::contraptions::actors::tests::a_refused_member_with_unloaded_controller_keeps_its_controller_pointer",
            || {
                let origin = [15, 64, 20];
                let member = [16, 64, 20];
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                s.place(member, FLUID_TANK);
                let tank = Multi {
                    width: 2,
                    tank: Tank {
                        fluid: Some(Fluid::Water),
                        amount: 1_000,
                    },
                    ..Multi::default()
                };
                let tanks = &mut world.dims[0].tanks;
                tanks.load(origin, Some(tank));
                tanks.load(member, None);
                tanks.unload_column(0, 1);
                assert_eq!(tanks.parts[&member].controller, origin);
                assert!(tanks.get(member).is_none());
                let id = crate::glue::contraptions::num(s.state(FLUID_TANK));
                let blocks = [([1, 0, 0], id)];
                with_test_world(world, || {
                    let mut lv = s.level();
                    let (taken_parts, _) = carry_storage(&mut lv, origin, origin, &blocks);
                    assert!(with_world(|w| !w.dims[0].tanks.parts.contains_key(&member)).unwrap());
                    return_refused_cargo(
                        &mut lv,
                        origin,
                        origin,
                        &[],
                        &taken_parts,
                        &HashSet::from([member]),
                    );
                    with_world(|w| {
                        let tanks = &mut w.dims[0].tanks;
                        assert_eq!(tanks.parts[&member].controller, origin);
                        assert!(!tanks.multis.contains_key(&member));
                        assert!(tanks.get(member).is_none());
                        tanks.load(origin, Some(tank));
                        assert_eq!(tanks.get(member), Some((origin, &tank)));
                    })
                    .unwrap();
                    assert!(!has_test_held(0, origin));
                });
            },
        );
    }

    #[test]
    fn a_refused_controller_leaves_all_the_fluid_standing() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::actors::tests::a_refused_controller_leaves_all_the_fluid_standing",
            || {
                let amount = 8_000 / 2;
                let (carried, standing) = refused_tank(2, amount, &[[10, 64, 20]]);
                assert_eq!(carried, 0);
                assert_eq!(standing, [Some(([10, 64, 20], amount, 1, true)), None]);
            },
        );
    }

    #[test]
    fn a_refused_upper_block_stands_with_the_fluid_the_controller_does_not_keep() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::contraptions::actors::tests::a_refused_upper_block_stands_with_the_fluid_the_controller_does_not_keep",
            || {
                let cell = 8_000;
                let (carried, standing) = refused_tank(2, cell + 1_000, &[[10, 65, 20]]);
                assert_eq!(carried, cell);
                assert_eq!(standing, [None, Some(([10, 65, 20], 1_000, 1, true))]);
            },
        );
    }

    #[test]
    fn a_refused_tank_landing_unstages_every_cell_of_the_tank() {
        let tank = create_engine::tank::Multi {
            width: 2,
            height: 1,
            ..create_engine::tank::Multi::default()
        };
        let data: BlockData<Stack> = BlockData {
            tank: Some(tank),
            staged: true,
            ..BlockData::default()
        };
        let mut world = Fake::default();
        let drops = release_held_data(&mut world, vec![([1, 2, 3], data)], moved, |_| false);
        assert_eq!(
            world.unstaged,
            [[11, 2, 3], [11, 2, 4], [12, 2, 3], [12, 2, 4]]
        );
        assert!(drops.is_empty());
    }

    #[test]
    fn an_unplaced_deployers_items_drop_with_their_wear_and_components() {
        let drop = create_engine::deployer::Stack {
            count: 5,
            ..create_engine::deployer::Stack::default()
        };
        let deployer = create_engine::deployer::Deployer {
            inventory: vec![(3, drop.clone())],
            held: Some(("minecraft:iron_pickaxe".into(), 1)),
            held_damage: 7,
            held_components: vec![10, 0],
            ..create_engine::deployer::Deployer::default()
        };
        let data: BlockData<Stack> = BlockData {
            deployer: Some(deployer.clone()),
            block: Some(Block::Deployer),
            ..BlockData::default()
        };
        let mut world = Fake::default();
        let drops = release_held_data(&mut world, vec![([1, 2, 3], data)], moved, |_| false);
        let hand = deployer.held_stack().unwrap();
        assert_eq!(hand.count, 1);
        assert_eq!(*world.held_seen.borrow(), [hand, drop]);
        assert_eq!(
            drops,
            [([11, 2, 3], ("held", 1)), ([11, 2, 3], ("held", 5))]
        );
    }

    #[test]
    fn what_an_unplaced_block_kept_outside_its_slots_drops() {
        let data = || BlockData::<Stack> {
            own: Some(Compound::from([("a".into(), Tag::Byte(1))])),
            block: Some(Block::Basin),
            ..BlockData::default()
        };
        for placed in [true, false] {
            let mut world = Fake {
                now: Some(Block::Basin),
                entity: Some(true),
                ..Fake::default()
            };
            let held = vec![([1, 2, 3], data())];
            let drops = release_held_data(&mut world, held, moved, |_| placed);
            let want = if placed {
                vec![]
            } else {
                vec![([11, 2, 3], ("own", 1))]
            };
            assert_eq!(drops, want);
        }
    }

    #[test]
    fn retain_storage_forgets_what_unkept_contraptions_carried_in_both_maps() {
        let (kept, gone) = ([1, 0, 0], [2, 0, 0]);
        let train = [i32::MIN, 5, 0];
        let all = [
            (Some(0), kept),
            (Some(0), gone),
            (Some(1), gone),
            (None, train),
        ];
        STORAGE.with_borrow_mut(|m| {
            for key in all {
                m.insert(key, Vec::new());
            }
        });
        HELD.with_borrow_mut(|m| {
            for key in all {
                m.insert(key, Vec::new());
            }
        });
        // A train's carriage is judged by `keep` in whichever level the pass runs.
        retain_storage(0, |key| key == kept);
        let keys = |m: Vec<&Home>| {
            let mut keys: Vec<_> = m.into_iter().copied().collect();
            keys.sort();
            keys
        };
        let expected = [(Some(0), kept), (Some(1), gone)];
        assert_eq!(STORAGE.with_borrow(|m| keys(m.keys().collect())), expected);
        assert_eq!(HELD.with_borrow(|m| keys(m.keys().collect())), expected);
    }

    #[test]
    fn actors_fill_and_use_a_storage_an_addon_keeps_after_their_own() {
        use super::super::mounted_items::tests as chest;
        use create_engine::actors::Probe as _;
        chest::with_chest(
            "glue::contraptions::actors::tests::actors_fill_and_use_a_storage_an_addon_keeps_after_their_own",
            |s| {
                let key = [5, 64, 5];
                chest::take_chest(s, key);
                let coal = |s: &crate::glue::trains::test_server::TestServer, n| {
                    s.stack("minecraft:coal", n)
                };
                let (some, more) = (coal(s, 60), coal(s, 10));
                set_carried_storage(0, key, vec![([1, 0, 0], vec![Some(some)].into())]);
                assert_eq!(store(&mut s.level(), key, more), None);
                assert_eq!(own_stacks(0, key)[0].count(), 64);
                assert_eq!(chest::counts(1), [6, 0]);
                let full = coal(s, 64);
                chest::fill([Some(full.clone()), Some(full.clone())]);
                let three = coal(s, 3);
                let left = store(&mut s.level(), key, three).unwrap();
                assert_eq!(left.count(), 3);

                // What a roller counts, and its own storage is used up first.
                let filter = filters::filter_of(s, &full);
                let lv = s.level();
                let mut reader = Reader::new(&lv, key);
                reader.shared = vec![full.clone()];
                assert_eq!(reader.material(Some(&filter)), 128);
                set_carried_storage(0, key, vec![([1, 0, 0], vec![Some(coal(s, 1))].into())]);
                for left in [[64, 64], [63, 64]] {
                    assert!(take_passing(&mut s.level(), key, Some(&filter)).is_some());
                    assert_eq!(chest::counts(1), left);
                }
            },
        );
    }

    /// A clock's hands are two contraptions, each with its own storage.
    #[test]
    fn a_clock_s_hand_reaches_only_its_own_chests() {
        use super::super::mounted_items::{self, tests as chest};
        chest::with_chest(
            "glue::contraptions::actors::tests::a_clock_s_hand_reaches_only_its_own_chests",
            |s| {
                let key = [5, 64, 5];
                chest::take_chest(s, key);
                for (hand, reached) in [([0; 3], 1), ([0, 1, 0], 0)] {
                    HAND.with_borrow_mut(|h| *h = Some([hand].into()));
                    let has = mounted_items::carried(0, key).len();
                    let coal = s.stack("minecraft:coal", 1);
                    let left = store_as(&mut s.level(), key, coal, Fill::Stacked);
                    let taken = extract(s, 0, key, 1, true, |_, _| true);
                    let seen = reached_stacks(s, 0, key).len();
                    HAND.with_borrow_mut(|h| *h = None);
                    assert_eq!((has, seen), (reached, 0));
                    assert_eq!(left.is_none(), reached == 1);
                    assert_eq!(taken, left.is_none().then(|| s.stack("minecraft:coal", 1)));
                }
            },
        );
    }

    #[test]
    fn the_breaker_ids_wrap_as_a_java_int_does() {
        NEXT_BREAKER.set(0);
        assert_eq!(next_breaker(), -1);
        NEXT_BREAKER.set(i32::MAX);
        assert_eq!(next_breaker(), i32::MIN);
        assert_eq!(next_breaker(), i32::MAX);
    }

    #[test]
    fn three_saved_tanks_of_i32_max_load_whole() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::contraptions::actors::tests::three_saved_tanks_of_i32_max_load_whole",
            || {
                let key = [10, 64, 20];
                let (mut s, _world) = TestServer::with_carts(&[], |_| {});
                let lv = s.level();
                let block = |x: i32| {
                    Tag::Compound(Compound::from([
                        ("pos".into(), Tag::IntArray(vec![x, 0, 0])),
                        ("items".into(), Tag::List(Vec::new())),
                        (
                            "held".into(),
                            Tag::Compound(Compound::from([(
                                "tank".into(),
                                Tag::IntArray(vec![1, 1, 1, 0, i32::MAX]),
                            )])),
                        ),
                    ]))
                };
                storage_from_nbt(
                    &lv,
                    key,
                    Some(&Tag::List(vec![block(0), block(1), block(2)])),
                );
                let amounts: Vec<u32> = HELD.with_borrow_mut(|m| {
                    m.remove(&home(lv.dim, key))
                        .unwrap()
                        .iter()
                        .map(|(_, d)| d.tank.unwrap().tank.amount)
                        .collect()
                });
                assert_eq!(amounts, [i32::MAX as u32; 3]);
            },
        );
    }

    /// A tank carried by contraption `key`, empty, at its origin.
    fn carried_empty_tank() -> Tag {
        Tag::List(vec![Tag::Compound(Compound::from([
            ("pos".into(), Tag::IntArray(vec![0, 0, 0])),
            ("items".into(), Tag::List(Vec::new())),
            (
                "held".into(),
                Tag::Compound(Compound::from([
                    ("block".into(), Tag::String("fluid_tank".into())),
                    ("tank".into(), Tag::IntArray(vec![1, 1, 0, 255, 0])),
                ])),
            ),
        ]))])
    }

    #[test]
    fn a_pump_changing_a_carried_tank_marks_it_changed_and_shows_its_fluid() {
        use crate::glue::trains::test_server::{
            PORTABLE_FLUID_INTERFACE, TestServer, isolated_assembly,
        };
        use crate::glue::world::with_test_world;
        use create_engine::tank::Fluid;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_pump_changing_a_carried_tank_marks_it_changed_and_shows_its_fluid",
            || {
                let (interface, key) = ([9, 64, 9], [i32::MIN, 7, 0]);
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.place(interface, PORTABLE_FLUID_INTERFACE);
                with_test_world(world, || {
                    let lv = s.level();
                    storage_from_nbt(&lv, key, Some(&carried_empty_tank()));
                    let mut connected = create_engine::psi::Stationary::default();
                    connected.start_transferring_to(key, 1.0);
                    connected.on_content_transferred();
                    with_world(|w| w.dims[0].psis.insert(interface, connected));
                    // What the tank's clients are shown: fluid, amount, width, height, window.
                    let shown = || match shown_entities(&lv, key)[&[0, 0, 0]].get(&"Tank".into()) {
                        Some(Tag::IntArray(v)) => v.clone(),
                        other => panic!("no tank shown: {other:?}"),
                    };
                    let water = Fluid::ALL.iter().position(|f| *f == Fluid::Water).unwrap() as i32;

                    // Nothing happened: nothing to send.
                    let mut seen = dirty_serial(0, key);
                    assert_eq!(seen, 0);
                    // A simulated fill changes nothing.
                    assert_eq!(
                        pfi_fill_action(&lv, interface, Fluid::Water, 100, false),
                        Some(100)
                    );
                    assert_eq!(dirty_serial(0, key), seen);

                    assert_eq!(pfi_fill(&lv, interface, Fluid::Water, 500), Some(500));
                    assert_eq!(shown(), [water, 500, 1, 1, 0]);
                    assert!(dirty_serial(0, key) > seen);
                    seen = dirty_serial(0, key);

                    // Lava does not mix with the water: nothing went in, nothing changed.
                    assert_eq!(pfi_fill(&lv, interface, Fluid::Lava, 100), Some(0));
                    assert_eq!(dirty_serial(0, key), seen);

                    assert_eq!(pfi_drain(&lv, interface, 200, Fluid::Water), 200);
                    assert_eq!(shown(), [water, 300, 1, 1, 0]);
                    assert!(dirty_serial(0, key) > seen);
                });
            },
        );
    }

    #[test]
    fn debug_carried_keeps_a_standing_deployer_breaking() {
        use crate::glue::trains::test_server::{DEPLOYER, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::debug_carried_keeps_a_standing_deployer_breaking",
            || {
                let (pos, target) = ([10, 64, 20], [10, 63, 20]);
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                s.place(pos, DEPLOYER);
                world.block_loaded(0, pos, states::id(s.state(DEPLOYER)).unwrap());
                world.dims[0].deployers.get_mut(&pos).unwrap().breaking = Some((target, 0.5));
                with_test_world(world, || {
                    let mut lv = s.level();
                    debug_carried(&mut lv, pos);
                    let breaking = with_world(|w| w.dims[0].deployers[&pos].breaking).unwrap();
                    assert_eq!(breaking, Some((target, 0.5)));
                });
            },
        );
    }

    /// A world with one dimension and nothing of the glue's in it.
    fn empty_world() -> create_engine::world::CreateWorld {
        create_engine::world::CreateWorld::new(create_engine::world::StateTable::new(
            10,
            [(
                "create:belt",
                [
                    ("facing", "east"),
                    ("slope", "horizontal"),
                    ("part", "start"),
                ]
                .into_iter(),
            )]
            .into_iter(),
        ))
    }

    /// A `create_glue` compound as an older save left it: every section, and `other` beside them
    /// when `with_other`.
    fn stale_save(with_other: bool) -> Compound {
        let mut glue = Compound::new();
        glue.insert("areas".into(), Tag::IntArray(vec![0, 0, 0, 1, 1, 1]));
        for key in ["controls", "rollers", "observers"] {
            glue.insert(key.into(), Tag::Compound(Compound::new()));
        }
        if with_other {
            glue.insert("other".into(), Tag::Int(7));
        }
        let mut data = Compound::new();
        data.insert("create_glue".into(), Tag::Compound(glue));
        data
    }

    fn save_column(data: &mut Compound) {
        glue_chunk_save(0, [0, 0], data);
    }

    fn glue_of(data: &Compound) -> Option<&Compound> {
        match data.get(&"create_glue".into()) {
            Some(Tag::Compound(c)) => Some(c),
            _ => None,
        }
    }

    #[test]
    fn a_column_with_no_glue_left_drops_the_whole_create_glue_record() {
        crate::glue::world::with_test_world(empty_world(), || {
            let mut data = stale_save(false);
            save_column(&mut data);
            assert!(!data.contains_key(&"create_glue".into()));
        });
    }

    #[test]
    fn a_column_with_no_glue_left_keeps_the_entries_of_others() {
        crate::glue::world::with_test_world(empty_world(), || {
            let mut data = stale_save(true);
            save_column(&mut data);
            let glue = glue_of(&data).expect("the other entry keeps the record");
            for key in ["areas", "controls", "rollers", "observers"] {
                assert!(!glue.contains_key(&key.into()), "{key} is stale");
            }
            assert!(matches!(glue.get(&"other".into()), Some(Tag::Int(7))));
        });
    }

    #[test]
    fn a_column_with_nothing_to_save_and_no_record_stays_empty() {
        crate::glue::world::with_test_world(empty_world(), || {
            let mut data = Compound::new();
            save_column(&mut data);
            assert!(data.is_empty());
        });
    }

    #[test]
    fn emptied_sections_drop_their_records_and_the_rest_are_rewritten() {
        let mut world = empty_world();
        world.dims[0].glue.push(Glue {
            min: [1, 64, 1],
            max: [2, 65, 2],
        });
        world.dims[0].controls.insert(
            [3, 64, 3],
            actors::Controls {
                filter: None,
                disabled: true,
                powered: false,
            },
        );
        crate::glue::world::with_test_world(world, || {
            let mut data = stale_save(true);
            save_column(&mut data);
            let glue = glue_of(&data).expect("the column still has glue");
            for key in OLD_SETTINGS {
                assert!(
                    !glue.contains_key(&key.into()),
                    "{key} is the block entities'"
                );
            }
            assert!(matches!(
                glue.get(&"areas".into()),
                Some(Tag::IntArray(v)) if v == &[1, 64, 1, 2, 65, 2]
            ));
            assert!(matches!(glue.get(&"other".into()), Some(Tag::Int(7))));
        });
    }

    #[test]
    fn a_slot_that_gives_less_than_it_held_fails_the_whole_take() {
        let view = [Some(("iron", 4)), None, Some(("gold", 7)), Some(("tin", 2))];
        let mut asked = Vec::new();
        let short = extract_exactly(&view, |i, r, n| {
            asked.push((i, *r, n));
            Ok(if *r == "gold" { n - 1 } else { n })
        });
        assert_eq!(short, Err(()));
        assert_eq!(
            asked,
            [(0, "iron", 4), (2, "gold", 7)],
            "no slot is read after the short one"
        );
        assert_eq!(extract_exactly(&view, |_, _, n| Ok(n)), Ok(()));
        assert_eq!(extract_exactly(&view, |_, _, _| Err(())), Err(()));
        assert_eq!(
            extract_exactly::<&str>(&[None, None], |_, _, _| Err(())),
            Ok(())
        );
    }

    #[test]
    fn inserting_back_never_underflows() {
        let put = |first: Result<u32, ()>, rest: Result<u32, ()>| {
            move |at: Option<usize>, n: u32| match at {
                Some(4) => first,
                Some(_) => panic!("wrong slot"),
                None => rest.map(|r| r.min(n)),
            }
        };
        assert_eq!(insert_all(0, Some(4), put(Err(()), Err(()))), Ok(0));
        assert_eq!(insert_all(5, Some(4), put(Ok(5), Err(()))), Ok(0));
        assert_eq!(
            insert_all(5, Some(4), put(Ok(9), Err(()))),
            Ok(0),
            "more than asked"
        );
        assert_eq!(insert_all(5, Some(4), put(Ok(2), Ok(2))), Ok(1));
        assert_eq!(insert_all(5, Some(4), put(Ok(2), Ok(u32::MAX))), Ok(0));
        assert_eq!(insert_all(5, Some(4), put(Ok(0), Ok(0))), Ok(5));
        assert_eq!(insert_all(5, Some(4), put(Err(()), Ok(5))), Err(()));
        assert_eq!(insert_all(5, Some(4), put(Ok(1), Err(()))), Err(()));
        // A stack saved past the block's slots goes straight to any slot.
        let anywhere = |rest: Result<u32, ()>| {
            move |at: Option<usize>, n: u32| match at {
                Some(_) => panic!("no slot of its own"),
                None => rest.map(|r| r.min(n)),
            }
        };
        assert_eq!(insert_all(5, None, anywhere(Ok(5))), Ok(0));
        assert_eq!(insert_all(5, None, anywhere(Ok(3))), Ok(2));
        assert_eq!(insert_all(0, None, anywhere(Err(()))), Ok(0));
        assert_eq!(insert_all(5, None, anywhere(Err(()))), Err(()));
    }

    #[test]
    fn clients_of_an_anchored_structure_see_a_depot_emptied() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::clients_of_an_anchored_structure_see_a_depot_emptied",
            || {
                let (mut s, world) =
                    TestServer::with_carts(&[], crate::glue::kinetics::register_kinetics);
                let (key, depot) = ([5, 64, 5], [0, 1, 0]);
                let diamonds = s.stack("minecraft:diamond", 3);
                let saved = saved_depot_crate_and_tank(&s, &diamonds);
                with_test_world(world, || {
                    storage_from_nbt(&s.level(), key, Some(&saved));
                    s.place(key, "create:mechanical_bearing[facing=up]");
                    s.set_entity_kind(key, crate::glue::kinetics::kind().unwrap());
                    let told = Compound::from([("Blocks".into(), Tag::IntArray(depot.to_vec()))]);
                    let data = [(super::super::draw::KEY.into(), Tag::Compound(told))];
                    s.set_entity_data(key, Compound::from(data));
                    let drawn = |s: &TestServer| {
                        let told = s.entity_data[&key].get(&super::super::draw::KEY.into());
                        let Some(Tag::Compound(told)) = told else {
                            panic!()
                        };
                        match told.get(&"Entities".into()) {
                            Some(Tag::List(l)) => match &l[0] {
                                Tag::Compound(c) => Some(c.contains_key(&"Items".into())),
                                _ => panic!(),
                            },
                            _ => None,
                        }
                    };
                    let take = |s: &mut TestServer, n| {
                        let diamond = |host: &dyn Host, s: &ItemStack| {
                            *s.item().name(host) == *"minecraft:diamond"
                        };
                        assert!(extract(s, 0, key, n, true, diamond).is_some());
                    };
                    show_changed(&mut s.level());
                    assert_eq!(drawn(&s), None, "nothing changed");
                    let barrel = (
                        ([0, 2, 0]),
                        vec![Some(s.stack("minecraft:stone", 5))].into(),
                    );
                    with_carried_storage(0, key, |list| list.push(barrel));
                    let stone = |_: &dyn Host, st: &ItemStack| *st != diamonds && st.count() == 5;
                    assert!(extract(&mut s, 0, key, 1, true, stone).is_some());
                    show_changed(&mut s.level());
                    assert_eq!(drawn(&s), None, "only a barrel changed");
                    take(&mut s, 2);
                    show_changed(&mut s.level());
                    assert_eq!(drawn(&s), Some(true));
                    take(&mut s, 1);
                    show_changed(&mut s.level());
                    assert_eq!(drawn(&s), Some(true), "`syncCooldown`");
                    for _ in 0..9 {
                        show_changed(&mut s.level());
                    }
                    assert_eq!(drawn(&s), Some(false));
                });
            },
        );
    }

    /// A cart is assembled while the block beside its depot stays standing.
    #[test]
    fn a_depot_rides_on_and_is_saved_after_another_block_was_refused() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_depot_rides_on_and_is_saved_after_another_block_was_refused",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                let key = [5, 64, 5];
                let diamonds = s.stack("minecraft:diamond", 3);
                let saved = saved_depot_crate_and_tank(&s, &diamonds);
                with_test_world(world, || {
                    let mut lv = s.level();
                    storage_from_nbt(&lv, key, Some(&saved));
                    let saved = storage_to_nbt(&lv, key).unwrap();
                    let refused = HashSet::from([[6, 64, 5]]);
                    return_refused_cargo(&mut lv, key, key, &[], &TakenParts::new(), &refused);
                    assert_eq!(own_stacks(0, key).first(), Some(&diamonds));
                    assert_eq!(held_to_nbt(&lv, key).as_ref(), Some(&saved));
                    assert_eq!(carried_storage(0, key), None, "nothing twice");
                });
            },
        );
    }

    #[test]
    fn a_riding_depot_gives_its_stack_and_a_creative_crate_never_runs_out() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::tank::Fluid;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_riding_depot_gives_its_stack_and_a_creative_crate_never_runs_out",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                let (key, other) = ([5, 64, 5], [9, 64, 5]);
                let diamonds = s.stack("minecraft:diamond", 3);
                let coal = s.stack("minecraft:coal", 64);
                let saved = saved_depot_crate_and_tank(&s, &diamonds);
                with_test_world(world, || {
                    let mut lv = s.level();
                    let counts = |lv: &ServerLevel<'_>, key| -> Vec<(String, u32)> {
                        let name = |s: &ItemStack| s.item().name(&*lv.host).to_string();
                        let stacks = own_stacks(0, key);
                        stacks.iter().map(|s| (name(s), s.count())).collect()
                    };
                    let of = |n: &str, c| (format!("minecraft:{n}"), c);
                    let take = |lv: &mut ServerLevel<'_>, n, item: &str| {
                        let item = format!("minecraft:{item}");
                        let is = |host: &dyn Host, s: &ItemStack| *s.item().name(host) == *item;
                        extract(&mut *lv.host, 0, key, n, false, is).map(|s| s.count())
                    };
                    storage_from_nbt(&lv, key, Some(&saved));
                    assert_eq!(counts(&lv, key), [of("diamond", 3), of("stone", 64)]);
                    for _ in 0..3 {
                        assert_eq!(take(&mut lv, 64, "stone"), Some(64));
                    }
                    let told = dirty_serial(0, key);
                    assert_eq!(take(&mut lv, 2, "diamond"), Some(2));
                    assert!(dirty_serial(0, key) > told, "its clients see the depot");
                    // The crate takes what finds no room, and keeps none of it.
                    assert_eq!(store(&mut lv, key, coal.clone()), None);
                    assert_eq!(store_as(&mut lv, key, coal.clone(), Fill::Stacked), None);
                    assert_eq!(counts(&lv, key), [of("diamond", 1), of("stone", 64)]);
                    let shown = shown_entities(&lv, key);
                    assert!(shown[&[0, 1, 0]].contains_key(&"Items".into()));

                    // Saved where 0.2.11 has them, the crate's supply as no stack.
                    let again = storage_to_nbt(&lv, key).unwrap();
                    let Tag::List(blocks) = &again else { panic!() };
                    assert_eq!(blocks.len(), 3, "{blocks:?}");
                    let items = |b: &Tag| match b {
                        Tag::Compound(b) => {
                            assert!(b.contains_key(&"held".into()));
                            match b.get(&"items".into()) {
                                Some(Tag::List(items)) => items.len(),
                                _ => panic!(),
                            }
                        }
                        _ => panic!(),
                    };
                    assert_eq!(blocks.iter().map(items).collect::<Vec<_>>(), [1, 0, 0]);
                    storage_from_nbt(&lv, other, Some(&again));
                    assert_eq!(counts(&lv, other), [of("diamond", 1), of("stone", 64)]);

                    // A cart keeps them with its blocks' data and never among its storage.
                    assert_eq!(lent_back(0, key), Vec::new());
                    let kept = held_to_nbt(&lv, key);
                    assert_eq!(kept.as_ref(), Some(&again));
                    let barrel: Stored = vec![Some(coal.clone()), None].into();
                    for storage_first in [false, true] {
                        if storage_first {
                            lend_storage(0, key, vec![([0, 2, 0], barrel.clone())]);
                        }
                        storage_from_nbt(&lv, key, kept.as_ref());
                        if !storage_first {
                            lend_storage(0, key, vec![([0, 2, 0], barrel.clone())]);
                        }
                        let all = [of("coal", 64), of("diamond", 1), of("stone", 64)];
                        assert_eq!(counts(&lv, key), all);
                        let (storage, held) = take_lent(&lv, key).unwrap();
                        assert_eq!(storage, vec![([0, 2, 0], barrel.clone())]);
                        assert_eq!(held, kept);
                        assert_eq!(carried_storage(0, key), None);
                    }

                    // The creative tank gives its lava and takes anything.
                    let mut tanks = carried_tanks(0, other);
                    assert_eq!(tanks, held_carried_tanks(Some(&again)));
                    assert_eq!(storage_fluids(0, other), [(Fluid::Lava, 8_000)]);
                    assert_eq!(tanks[0].drain(Fluid::Lava, 500), 500);
                    assert_eq!(tanks[0].drain(Fluid::Water, 500), 0);
                    assert_eq!(tanks[0].fill(Fluid::Water, 500, true), 500);
                    set_carried_tanks(0, other, &tanks);
                    assert_eq!(storage_fluids(0, other), [(Fluid::Lava, 8_000)]);
                });
            },
        );
    }

    /// `FallbackMountedStorage`: another mod's block with plain slots rides as storage, but not
    /// one that minds what goes in, one in the blacklist tag or a game's block of no storage type.
    #[test]
    fn another_mods_plain_store_rides_as_storage() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::another_mods_plain_store_rides_as_storage",
            || {
                const SHELF: &str = "example:shelf";
                const KEPT: &str = "example:kept";
                const OWN: &str = "example:own";
                const LINKED: &str = "example:linked";
                const HOPPER: &str = "minecraft:hopper";
                let extra = [(SHELF, 0), (KEPT, 0), (OWN, 0), (LINKED, 0), (HOPPER, 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    r.block_key(SHELF);
                    r.block_key(KEPT);
                    r.block_key(OWN);
                    r.block_key(LINKED);
                    r.block_key(HOPPER);
                    crate::api::contraptions::register_no_fallback_storage(r, OWN).unwrap();
                    let open = |_: &crate::api::contraptions::MountedItems<'_>| panic!("dropped");
                    crate::api::contraptions::register_mounted_items(r, LINKED, open).unwrap();
                });
                s.tag_block(NO_FALLBACK, KEPT);
                s.whole_transactions = true;
                let coal = s.stack("minecraft:coal", 7);
                with_test_world(world, || {
                    for (name, open, rides) in [
                        (SHELF, true, true),
                        (SHELF, false, false),
                        (KEPT, true, false),
                        (OWN, true, false),
                        (LINKED, true, false),
                        (LINKED, true, false),
                        (HOPPER, true, false),
                    ] {
                        let (key, at) = ([5, 64, 5], [5, 64, 5]);
                        s.closed = HashSet::from_iter((!open).then_some(at));
                        s.container(at, name, 5);
                        s.put_slot(at, 3, Some(coal.clone()));
                        carry_storage(&mut s.level(), key, at, &[([0; 3], 0)]);
                        let carried = lent_back(0, key);
                        assert_eq!(carried.len(), usize::from(rides), "{name}");
                        // The linked block's registration is gone after this.
                        assert!(super::super::mounted_items::carried(0, key).is_empty());
                        if name == LINKED {
                            assert_eq!(clicked_storage(&s, s.state(name)), None);
                        }
                        HELD.with_borrow_mut(HashMap::clear);
                        let Some((_, stored)) = carried.into_iter().next() else {
                            continue;
                        };
                        assert!(stored.exposed() && takes_any(&stored));
                        assert_eq!(stored.slots, [None, None, None, Some(coal.clone()), None]);
                        assert!(restore_storage(&mut s.level(), at, stored.slots).is_empty());
                        assert_eq!(s.barrel_slot(at), None, "each stack in its own slot");
                    }
                });
            },
        );
    }

    #[test]
    fn a_container_is_carried_and_restored_whole() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_container_is_carried_and_restored_whole",
            || {
                let (key, pos) = ([5, 64, 5], [5, 64, 5]);
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                let stack = s.barrel(pos, 3);
                with_test_world(world, || {
                    let mut lv = s.level();
                    carry_storage(&mut lv, key, pos, &[([0, 0, 0], 0)]);
                    let mut carried = lent_back(0, key);
                    assert_eq!(carried.len(), 1);
                    let (_, stored) = carried.pop().unwrap();
                    assert_eq!(stored.len(), STORAGE_SLOTS as usize);
                    assert_eq!(stored[0], Some(stack.clone()));
                    assert_eq!(s.barrel_slot(pos), None, "the barrel is left empty");
                    let refused = restore_storage(&mut s.level(), pos, stored.slots);
                    assert!(refused.is_empty());
                    assert_eq!(s.barrel_slot(pos), Some(&stack));
                });
            },
        );
    }

    #[test]
    fn a_carried_container_is_listed_for_its_renderer_without_its_items() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_carried_container_is_listed_for_its_renderer_without_its_items",
            || {
                let (key, pos) = ([5, 64, 5], [5, 64, 5]);
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.barrel(pos, 3);
                with_test_world(world, || {
                    let mut lv = s.level();
                    carry_storage(&mut lv, key, pos, &[([0, 0, 0], 0)]);
                    let shown = shown_entities(&lv, key);
                    let data = shown
                        .get(&[0, 0, 0])
                        .expect("the barrel rides for its renderer");
                    assert!(
                        data.get(&"Items".into()).is_none(),
                        "the storage take keeps the items"
                    );
                });
            },
        );
    }

    #[test]
    fn a_storage_block_that_cannot_be_taken_is_not_carried_as_a_plain_block() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_storage_block_that_cannot_be_taken_is_not_carried_as_a_plain_block",
            || {
                let (key, pos) = ([5, 64, 5], [5, 64, 5]);
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.handlerless_barrel(pos);
                with_test_world(world, || {
                    let mut lv = s.level();
                    assert!(is_storage(&mut lv, pos));
                    assert!(matches!(take_storage(&mut lv, pos), Some(Err(()))));
                    let (_, failed) = carry_storage(&mut lv, key, pos, &[([0, 0, 0], 0)]);
                    assert_eq!(failed, HashSet::from([pos]));
                    assert!(lent_back(0, key).is_empty());
                    assert!(!has_test_held(0, key));
                });
            },
        );
    }

    #[test]
    fn a_container_with_more_slots_than_a_save_reads_is_carried_whole() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_container_with_more_slots_than_a_save_reads_is_carried_whole",
            || {
                let (key, pos) = ([5, 64, 5], [5, 64, 5]);
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                let stack = s.wide_barrel(pos, 3);
                with_test_world(world, || {
                    let mut lv = s.level();
                    let (_, failed) = carry_storage(&mut lv, key, pos, &[([0, 0, 0], 0)]);
                    assert!(failed.is_empty());
                    let (_, stored) = lent_back(0, key).pop().unwrap();
                    assert_eq!(stored.len(), 300);
                    assert_eq!(stored[299], Some(stack.clone()));
                    assert!(restore_storage(&mut s.level(), pos, stored.slots).is_empty());
                });
            },
        );
    }

    #[test]
    fn a_decorated_pot_rides_with_its_stack() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_decorated_pot_rides_with_its_stack",
            || {
                let (key, from, to) = ([5, 64, 5], [5, 64, 5], [9, 64, 5]);
                let pot = [(POT, 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &pot, |r| {
                    r.block_key(POT);
                });
                let stack = s.pot(from, 3);
                s.pot(to, 0);
                with_test_world(world, || {
                    let mut lv = s.level();
                    carry_storage(&mut lv, key, from, &[([0, 0, 0], 0)]);
                    assert_eq!(take_pot(&mut lv, from), None, "it would spill");
                    release_held(&mut lv, key, |_| to, |_| true);
                    assert_eq!(take_pot(&mut lv, to), Some(vec![stack]));
                });
                assert!(s.dropped.is_empty());
            },
        );
    }

    #[test]
    fn storage_types_follow_create_s_block_tags() {
        use crate::glue::trains::test_server::{
            BARREL, DISPENSER, STONE, TestServer, isolated_assembly,
        };

        isolated_assembly(
            "glue::contraptions::actors::tests::storage_types_follow_create_s_block_tags",
            || {
                use create_engine::mounted_menu::{CHEST_TAG, Storage};
                let (mut s, _world) = TestServer::with_carts(&[], |_| {});
                let (barrel, stone) = (s.state(BARREL), s.state(STONE));
                assert_eq!(vanilla_storage(&s, barrel), Some(Storage::Simple));
                assert_eq!(
                    vanilla_storage(&s, s.state(DISPENSER)),
                    Some(Storage::Dispenser)
                );
                assert_eq!(vanilla_storage(&s, stone), None);
                s.tag_block(CHEST_TAG, STONE);
                assert_eq!(vanilla_storage(&s, stone), Some(Storage::Chest));
            },
        );
    }

    #[test]
    fn a_dispenser_rides_as_internal_storage_of_its_own_nine_slots() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_dispenser_rides_as_internal_storage_of_its_own_nine_slots",
            || {
                let (key, pos) = ([5, 64, 5], [5, 64, 5]);
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                let stack = s.dispenser(pos, 3);
                with_test_world(world, || {
                    let mut lv = s.level();
                    carry_storage(&mut lv, key, pos, &[([0, 0, 0], 0)]);
                    let saved = storage_to_nbt(&lv, key);
                    let (_, stored) = lent_back(0, key).pop().unwrap();
                    assert!(stored.internal);
                    assert_eq!(stored.len(), 9);
                    assert_eq!(stored[0], Some(stack.clone()));
                    storage_from_nbt(&lv, key, saved.as_ref());
                    assert_eq!(
                        carried_storage(0, key),
                        Some(vec![([0, 0, 0], stored.clone())])
                    );
                    let refused = restore_storage(&mut s.level(), pos, stored.slots);
                    assert!(refused.is_empty());
                });
            },
        );
    }

    #[test]
    fn a_dispenser_saved_before_it_rode_as_storage_goes_back_with_its_data() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::contraptions::actors::tests::a_dispenser_saved_before_it_rode_as_storage_goes_back_with_its_data",
            || {
                let key = [5, 64, 5];
                let (mut s, _world) = TestServer::with_carts(&[], |_| {});
                let lv = s.level();
                let mut stack = Compound::new();
                stack.insert("Slot".into(), Tag::Byte(4));
                stack.insert("id".into(), Tag::String("minecraft:diamond".into()));
                stack.insert("count".into(), Tag::Int(3));
                let data =
                    Compound::from([("Items".into(), Tag::List(vec![Tag::Compound(stack)]))]);
                let held = Compound::from([
                    ("data".into(), Tag::Compound(data.clone())),
                    ("kind".into(), Tag::String("minecraft:dispenser".into())),
                ]);
                let block = Compound::from([
                    ("pos".into(), Tag::IntArray(vec![0, 1, 0])),
                    ("size".into(), Tag::Int(0)),
                    ("items".into(), Tag::List(Vec::new())),
                    ("held".into(), Tag::Compound(held)),
                ]);
                let old = Tag::List(vec![Tag::Compound(block)]);
                storage_from_nbt(&lv, key, Some(&old));
                assert_eq!(carried_storage(0, key), None);
                assert_eq!(storage_to_nbt(&lv, key), Some(old));
                let list = HELD.with_borrow_mut(|m| m.remove(&home(0, key))).unwrap();
                let [(at, d)] = &list[..] else {
                    panic!("one held block");
                };
                assert_eq!(*at, [0, 1, 0]);
                assert_eq!(d.data, Some(data));
                assert_eq!(d.entity_kind.as_deref(), Some("minecraft:dispenser"));
            },
        );
    }

    #[test]
    fn items_are_kept_only_when_the_block_entity_loads_them_as_written() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::contraptions::actors::tests::items_are_kept_only_when_the_block_entity_loads_them_as_written",
            || {
                let (mut s, _world) = TestServer::with_carts(&[], |_| {});
                let diamond = s.barrel([0, 64, 0], 1);
                let stored = vec![None, Some(diamond.clone())];
                let mut c = diamond.to_nbt(&s).unwrap();
                c.insert("Slot".into(), Tag::Byte(1));
                let items = |list| Compound::from([("Items".into(), Tag::List(list))]);
                let written = items(vec![Tag::Compound(c.clone())]);
                assert!(loads_as_written(&s, Some(&written), &stored));
                let elsewhere = Compound::from([(
                    "Inventory".into(),
                    Tag::List(vec![Tag::Compound(c.clone())]),
                )]);
                assert!(!loads_as_written(&s, Some(&elsewhere), &stored));
                assert!(!loads_as_written(&s, None, &stored));
                c.insert("Slot".into(), Tag::Byte(0));
                assert!(!loads_as_written(
                    &s,
                    Some(&items(vec![Tag::Compound(c)])),
                    &stored
                ));
                assert!(!loads_as_written(&s, Some(&items(Vec::new())), &stored));
                assert!(loads_as_written(
                    &s,
                    Some(&items(Vec::new())),
                    &[None, None]
                ));
            },
        );
    }

    #[test]
    fn items_slots_are_unsigned_bytes() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::contraptions::actors::tests::items_slots_are_unsigned_bytes",
            || {
                let (mut s, _world) = TestServer::with_carts(&[], |_| {});
                let lv = s.level();
                let item = Tag::Compound(Compound::from([
                    ("Slot".into(), Tag::Byte(-56)),
                    ("id".into(), Tag::String("minecraft:diamond".into())),
                    ("count".into(), Tag::Int(1)),
                ]));
                let data = Compound::from([("Items".into(), Tag::List(vec![item]))]);
                let slots = items_of(&*lv.host, &data, 256);
                assert_eq!(slots.len(), 256);
                assert!(slots[200].is_some());
                assert!(slots[..200].iter().all(Option::is_none));
            },
        );
    }

    /// What an actor puts into a structure's storage or takes out of it is saved with the
    /// structure, not at its next save; one that moves nothing saves nothing.
    #[test]
    fn what_actors_move_is_saved_with_the_structure() {
        use crate::glue::persist;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::trains::{cargo_key, take_railway_unsaved};

        isolated_assembly(
            "glue::contraptions::actors::tests::what_actors_move_is_saved_with_the_structure",
            || {
                let (mut s, _world) = TestServer::with_carts(&[], |_| {});
                let diamond = s.barrel([0, 64, 0], 1);
                let harvester = Actor::new([0; 3], Kind::Harvester, Dir::North, -1);
                let key = [40, 64, 40];
                let moved = |s: &mut TestServer, key, mark: &dyn Fn() -> bool| {
                    set_carried_storage(0, key, vec![([0, 1, 0], vec![None].into())]);
                    persist::clear();
                    assert_eq!(
                        extract(&mut *s.level().host, 0, key, 1, false, |_, _| true),
                        None
                    );
                    assert!(!mark(), "an empty chest gave nothing");
                    collect(&mut s.level(), key, &harvester, diamond.clone());
                    assert!(mark(), "the chest took an item");
                    let full = s.stack("minecraft:coal", 1);
                    persist::clear();
                    collect(&mut s.level(), key, &harvester, full);
                    assert!(!mark(), "the full chest took nothing");
                    assert_eq!(
                        extract(&mut *s.level().host, 0, key, 1, false, |_, _| true),
                        Some(diamond.clone())
                    );
                    assert!(mark(), "the chest gave an item");
                };
                moved(&mut s, key, &|| persist::marked(0, key));
                take_railway_unsaved();
                moved(&mut s, cargo_key(3, 1), &take_railway_unsaved);
            },
        );
    }

    #[test]
    fn internal_storage_is_out_of_the_shared_inventory() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::contraptions::actors::tests::internal_storage_is_out_of_the_shared_inventory",
            || {
                let (mut s, _world) = TestServer::with_carts(&[], |_| {});
                let diamond = s.barrel([0, 64, 0], 1);
                let internal = Stored {
                    slots: vec![Some(diamond.clone()), None],
                    internal: true,
                    ..Stored::default()
                };
                let barrel: Stored = vec![None, None].into();
                let list = vec![([0, 0, 0], internal), ([1, 0, 0], barrel)];
                assert!(!list[0].1.exposed() && !takes_any(&list[0].1));
                assert!(list[1].1.exposed() && takes_any(&list[1].1));
                let key = [9, 9, 9];
                lend_storage(0, key, list);
                assert!(own_stacks(0, key).is_empty());
                assert_eq!(
                    extract(&mut *s.level().host, 0, key, 1, false, |_, _| true),
                    None
                );
                assert_eq!(lent_back(0, key)[0].1[0], Some(diamond));
            },
        );
    }

    /// A `controls` record as a column saves it.
    fn controls_record(nums: Vec<i32>, filters: &[&str]) -> Compound {
        Compound::from([
            ("nums".into(), Tag::IntArray(nums)),
            (
                "filters".into(),
                Tag::List(filters.iter().map(|f| Tag::String((*f).into())).collect()),
            ),
        ])
    }

    /// A column's `create_glue` holding only `section` under `key`, loaded into an empty world:
    /// the glue and controls the world has after.
    fn loaded(key: &str, section: Tag) -> (Vec<Glue>, Vec<([i32; 3], actors::Controls)>) {
        let data = Compound::from([(
            "create_glue".into(),
            Tag::Compound(Compound::from([(key.into(), section)])),
        )]);
        let host = crate::platform::testing::FakeHost::new();
        crate::glue::world::with_test_world(empty_world(), || {
            glue_chunk_load(&host, 0, &data);
            with_world(|w| {
                let d = &w.dims[0];
                let mut controls: Vec<_> =
                    d.controls.iter().map(|(p, c)| (*p, c.clone())).collect();
                controls.sort_by_key(|e| e.0);
                (d.glue.clone(), controls)
            })
            .unwrap()
        })
    }

    #[test]
    fn loaded_glue_is_normalized_and_kept_once() {
        let tag = Tag::IntArray(vec![5, 5, 5, 1, 1, 1, 1, 1, 1, 5, 5, 5]);
        let (glue, _) = loaded("areas", tag);
        assert_eq!(
            glue,
            [Glue {
                min: [1, 1, 1],
                max: [5, 5, 5]
            }]
        );
    }

    #[test]
    fn a_ragged_glue_record_loads_as_nothing() {
        let (glue, _) = loaded("areas", Tag::IntArray(vec![0, 0, 0, 1, 1, 1, 9]));
        assert!(glue.is_empty());
        assert_eq!(
            extras_from_nbt(
                &crate::platform::testing::FakeHost::new(),
                &Compound::from([("Glue".into(), Tag::IntArray(vec![0, 0, 0, 1, 1, 1, 9]),)])
            )
            .glue,
            []
        );
    }

    #[test]
    fn saved_controls_load_only_whole_and_matched_to_their_filters() {
        let whole = controls_record(vec![1, 2, 3, 3, 4, 5, 6, 0], &["create:wrench", ""]);
        let (_, controls) = loaded("controls", Tag::Compound(whole));
        let expected = |filter: Option<&str>, disabled, powered| actors::Controls {
            filter: filter.map(Filter::from),
            disabled,
            powered,
        };
        assert_eq!(
            controls,
            [
                ([1, 2, 3], expected(Some("create:wrench"), true, true)),
                ([4, 5, 6], expected(None, false, false)),
            ]
        );
        for damaged in [
            controls_record(vec![1, 2, 3, 1, 9], &["a"]),
            controls_record(vec![1, 2, 3, 1, 4, 5, 6, 0], &["a"]),
            controls_record(vec![1, 2, 3, 1], &["a", "b"]),
        ] {
            let (_, controls) = loaded("controls", Tag::Compound(damaged));
            assert!(controls.is_empty());
        }
    }

    #[test]
    fn a_contraptions_saved_extras_reject_what_is_ragged_or_mismatched() {
        let with = |controls: Compound, glue: Vec<i32>| {
            let mut c = Compound::new();
            c.insert("Glue".into(), Tag::IntArray(glue));
            for (from, to) in [("nums", "Controls"), ("filters", "Filters")] {
                c.insert(to.into(), controls.get(&from.into()).unwrap().clone());
            }
            extras_from_nbt(&crate::platform::testing::FakeHost::new(), &c)
        };
        let ok = with(
            controls_record(vec![1, 2, 3, 2], &["create:saw"]),
            vec![4, 4, 4, 2, 2, 2],
        );
        assert_eq!(
            ok.glue,
            [Glue {
                min: [2, 2, 2],
                max: [4, 4, 4]
            }]
        );
        assert_eq!(ok.controls.len(), 1);
        assert_eq!(ok.controls[0].1.filter, Some("create:saw".into()));
        assert!(ok.controls[0].1.powered);
        let bad = with(controls_record(vec![1, 2, 3, 2, 7], &["a"]), vec![1, 2]);
        assert!(bad.controls.is_empty() && bad.glue.is_empty());
        let bad = with(controls_record(vec![1, 2, 3, 2], &["a", "b"]), vec![]);
        assert!(bad.controls.is_empty());
    }

    #[test]
    fn a_throw_reads_three_doubles_and_nothing_else() {
        let words = |v: [f64; 3]| -> Vec<u8> { v.iter().flat_map(|c| c.to_le_bytes()).collect() };
        assert_eq!(throw_kick(&words([0.5, -1.0, 2.0])), Some([0.5, -1.0, 2.0]));
        assert_eq!(
            throw_kick(&words([f64::NAN, f64::INFINITY, 1e300])),
            Some([0.0, 0.0, 0.0]),
            "no number and too large for a float read as 0"
        );
        assert_eq!(throw_kick(&words([1.0, 2.0, 3.0])[..16]), None);
        assert_eq!(throw_kick(&[0; 25]), None);
        assert_eq!(throw_kick(&[]), None);
    }

    static ALIAS_BE_KIND: std::sync::OnceLock<crate::platform::BlockEntityTypeKey> =
        std::sync::OnceLock::new();

    fn register_alias_and_bad_clutch(r: &mut dyn crate::platform::Registrar) {
        let kind = r
            .block_entity_type("mymod:copper")
            .blocks(&["mymod:copper_shaft", "mymod:bad_clutch"])
            .build();
        let _ = ALIAS_BE_KIND.set(kind);
        assert_eq!(
            crate::glue::states::add_alias(r, "mymod:copper_shaft", Block::Shaft),
            Ok(())
        );
        assert_eq!(
            crate::glue::states::add_alias(r, "mymod:bad_clutch", Block::Clutch),
            Ok(())
        );
        crate::glue::kinetics::attach_to_alias(r, &kind);
    }

    #[test]
    fn contraption_carries_custom_nbt_for_valid_and_failed_aliases_sharing_a_type() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::contraption_carries_custom_nbt_for_valid_and_failed_aliases_sharing_a_type",
            || {
                let extra = [
                    ("mymod:copper_shaft[axis=x,waterlogged=false]", 0),
                    ("create:clutch[axis=x,powered=false]", 0),
                    ("create:clutch[axis=x,powered=true]", 1),
                    ("mymod:bad_clutch", 0),
                ];
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &extra, register_alias_and_bad_clutch);
                let kind = *ALIAS_BE_KIND.get().unwrap();
                let shaft_pos = [1, 64, 0];
                let bad_pos = [2, 64, 0];
                s.place(shaft_pos, "mymod:copper_shaft[axis=x,waterlogged=false]");
                s.set_entity_kind(shaft_pos, kind);
                s.entity_data.insert(
                    shaft_pos,
                    Compound::from([
                        ("Custom".into(), Tag::Int(42)),
                        (
                            crate::glue::kinetics::SPEEDS.into(),
                            Tag::IntArray(vec![16, 0]),
                        ),
                    ]),
                );
                s.place(bad_pos, "mymod:bad_clutch");
                s.set_entity_kind(bad_pos, kind);
                s.entity_data
                    .insert(bad_pos, Compound::from([("Custom".into(), Tag::Int(99))]));

                with_test_world(world, || {
                    let mut lv = s.level();
                    let shaft_be = lv.host.block_entity(lv.level, shaft_pos).unwrap();
                    let bad_be = lv.host.block_entity(lv.level, bad_pos).unwrap();
                    assert!(create_entity(&lv, shaft_be));
                    assert!(!create_entity(&lv, bad_be));

                    let mut taken = TakenParts::new();
                    let shaft_data = take_block_data(&mut lv, shaft_pos, &mut taken).unwrap();
                    assert_eq!(shaft_data.block, Some(Block::Shaft));
                    assert_eq!(
                        shaft_data
                            .own
                            .as_ref()
                            .and_then(|c| c.get(&"Custom".into())),
                        Some(&Tag::Int(42)),
                        "aliased block entity's own NBT must ride with the contraption"
                    );
                    assert!(
                        shaft_data
                            .own
                            .as_ref()
                            .is_none_or(|c| !c.contains_key(&crate::glue::kinetics::SPEEDS.into())),
                        "derived kinetic keys are filtered out"
                    );

                    let bad_data = take_block_data(&mut lv, bad_pos, &mut taken).unwrap();
                    assert_eq!(bad_data.block, None);
                    assert_eq!(
                        bad_data.data.as_ref().and_then(|c| c.get(&"Custom".into())),
                        Some(&Tag::Int(99)),
                        "failed alias sharing the same type still rides via full NBT"
                    );
                });
            },
        );
    }

    /// `KineticBlockEntity.read` of a moved entity (`wasMoved`): no speed, source or network.
    #[test]
    fn a_moved_block_entity_carries_no_kinetic_state() {
        use crate::glue::kinetics;
        use crate::glue::trains::test_server::{SHAFT_X, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_moved_block_entity_carries_no_kinetic_state",
            || {
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[
                        ("mymod:copper_shaft[axis=x,waterlogged=false]", 0),
                        ("mymod:bad_clutch", 0),
                    ],
                    register_alias_and_bad_clutch,
                );
                let pos = [1, 64, 0];
                s.place(pos, SHAFT_X);
                s.set_entity_kind(pos, *ALIAS_BE_KIND.get().unwrap());
                let mut data = Compound::from([("Custom".into(), Tag::Int(42))]);
                let flaps = crate::glue::logistics::flaps::KEY;
                for key in [kinetics::SAVED_KINETICS, kinetics::SOURCE_FACE, flaps] {
                    data.insert(key.into(), Tag::Int(1));
                }
                s.entity_data.insert(pos, data);
                let engine = [kinetics::ENGINE, crate::glue::fluids::engine::STEAM];
                assert!(
                    engine
                        .iter()
                        .all(|k| derived_key(Some(Block::PoweredShaft), k, true))
                );
                assert!(
                    !engine
                        .iter()
                        .any(|k| derived_key(Some(Block::Shaft), k, true))
                );
                let stands = crate::glue::fluids::engine::SHAFT_STANDS;
                assert!(derived_key(Some(Block::SteamEngine), stands, true));
                with_test_world(world, || {
                    let taken = take_block_data(&mut s.level(), pos, &mut TakenParts::new());
                    assert_eq!(
                        taken.unwrap().own,
                        Some(Compound::from([("Custom".into(), Tag::Int(42))]))
                    );
                });
            },
        );
    }

    fn register_machines(r: &mut dyn crate::platform::Registrar) {
        for (name, block) in [
            ("mymod:copper_drill", Block::MechanicalDrill),
            ("mymod:copper_harvester", Block::MechanicalHarvester),
            ("mymod:copper_plough", Block::MechanicalPlough),
            ("mymod:copper_roller", Block::MechanicalRoller),
        ] {
            assert_eq!(crate::glue::states::add_alias(r, name, block), Ok(()));
        }
    }

    const MACHINES_EAST: [(&str, u16); 8] = [
        ("create:mechanical_drill[facing=east,waterlogged=false]", 0),
        ("mymod:copper_drill[facing=east,waterlogged=false]", 0),
        (
            "create:mechanical_harvester[facing=east,waterlogged=false]",
            0,
        ),
        ("mymod:copper_harvester[facing=east,waterlogged=false]", 0),
        ("create:mechanical_plough[facing=east,waterlogged=false]", 0),
        ("mymod:copper_plough[facing=east,waterlogged=false]", 0),
        ("create:mechanical_roller[facing=east,waterlogged=false]", 0),
        ("mymod:copper_roller[facing=east,waterlogged=false]", 0),
    ];

    /// `BlockMovementChecks.registerNotSupportiveCheck`: a drill acting as Create's that its mod says
    /// pushes nothing in front doesn't, for the search and for a sticker. A block that says no is
    /// left to Create's rules, and one whose mod panicked too.
    #[test]
    fn another_mod_s_block_pushes_nothing_with_the_faces_it_says() {
        use crate::api::contraptions::{RegisterError, register_unsupportive};
        use crate::glue::contraptions::{found, pushes_nothing_toward};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::Direction;

        isolated_assembly(
            "glue::contraptions::actors::tests::another_mod_s_block_pushes_nothing_with_the_faces_it_says",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &MACHINES_EAST, |r| {
                    register_machines(r);
                    register_unsupportive(r, "mymod:copper_drill", |props, dir| {
                        let east = ("facing".to_owned(), "east".to_owned());
                        props.contains(&east) && dir == Direction::East
                    })
                    .unwrap();
                    register_unsupportive(r, "mymod:copper_harvester", |_, _| false).unwrap();
                    register_unsupportive(r, "mymod:copper_plough", |_, dir| {
                        assert_ne!(dir, Direction::West, "boom");
                        true
                    })
                    .unwrap();
                    register_unsupportive(r, "mymod:copper_roller", |_, _| true).unwrap();
                    assert!(matches!(
                        register_unsupportive(r, "create:mechanical_drill", |_, _| true),
                        Err(RegisterError::ReservedNamespace { .. })
                    ));
                });
                let front = Dir::East.bit();
                let at = |n: usize| [n as i32 * 2, 64, 0];
                for (n, (text, _)) in MACHINES_EAST.iter().enumerate() {
                    s.place(at(n), text);
                }
                with_test_world(world, || {
                    let lv = s.level();
                    for n in [1, 3, 5] {
                        let text = MACHINES_EAST[n].0;
                        assert_eq!(found(&lv, at(n)).unwrap().unsupportive, front, "{text}");
                        assert!(pushes_nothing_toward(&lv, at(n), Dir::East), "{text}");
                        assert!(!pushes_nothing_toward(&lv, at(n), Dir::Up), "{text}");
                    }
                    // Every face pushes nothing, but the block isn't brittle for that.
                    let mute = found(&lv, at(7)).unwrap();
                    assert_eq!((mute.unsupportive, mute.brittle), (0x3F, false));
                });
            },
        );
    }

    /// `BlockMovementChecks` for another mod's machines acting as Create's. A harvester or
    /// plough is an `AttachedActorBlock` (`instanceof`): it hangs on to the block behind it and
    /// pushes nothing in front, as Create's does. A roller acting as Create's hangs on the same
    /// way but, not being Create's own roller to `isNotSupportiveFallback`, pushes nothing in
    /// front either, where Create's own roller pushes what it faces. A drill is not Create's
    /// drill to `isNotSupportiveFallback` (`AllBlocks.MECHANICAL_DRILL.has`): it pushes what it faces.
    #[test]
    fn another_mods_harvester_hangs_on_as_create_s_and_its_drill_pushes_what_it_faces() {
        use crate::glue::contraptions::{found, pushes_nothing_toward};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::another_mods_harvester_hangs_on_as_create_s_and_its_drill_pushes_what_it_faces",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &MACHINES_EAST, register_machines);
                let at = |n: usize| [n as i32 * 2, 64, 0];
                for (n, (text, _)) in MACHINES_EAST.iter().enumerate() {
                    s.place(at(n), text);
                }
                with_test_world(world, || {
                    let lv = s.level();
                    let f = |n: usize| found(&lv, at(n)).unwrap();
                    let (front, back) = (Dir::East.bit(), Dir::West.bit());
                    // Create's drill pushes nothing ahead; the other mod's pushes what it faces.
                    assert_eq!((f(0).unsupportive, f(1).unsupportive), (front, 0));
                    assert_eq!((f(0).attached, f(1).attached), (0, 0));
                    assert!(pushes_nothing_toward(&lv, at(0), Dir::East));
                    assert!(!pushes_nothing_toward(&lv, at(1), Dir::East));
                    for (n, (text, _)) in MACHINES_EAST.iter().enumerate().skip(2) {
                        assert_eq!(f(n).attached, back, "{text}");
                        let pushes = text.starts_with("create:mechanical_roller[");
                        assert_eq!(f(n).unsupportive, if pushes { 0 } else { front }, "{text}");
                        assert_eq!(
                            pushes_nothing_toward(&lv, at(n), Dir::East),
                            !pushes,
                            "{text}"
                        );
                        assert!(!pushes_nothing_toward(&lv, at(n), Dir::West), "{text}");
                    }
                });
            },
        );
    }

    /// `BlockMovementChecks` for another mod's steam whistle acting as Create's: it is a
    /// `WhistleBlock` (`instanceof`), so it is brittle, hangs on to its tank (down on the floor,
    /// its facing on a wall) and pushes nothing.
    #[test]
    fn another_mods_whistle_rides_attached_and_brittle_as_create_s() {
        use crate::glue::contraptions::{brittle_at, found, pushes_nothing_toward};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        const WHISTLES: [(&str, u16); 4] = [
            (
                "create:steam_whistle[facing=east,powered=false,size=medium,wall=false,waterlogged=false]",
                0,
            ),
            (
                "mymod:brass_whistle[facing=east,powered=false,size=medium,wall=false,waterlogged=false]",
                0,
            ),
            (
                "create:steam_whistle[facing=east,powered=false,size=medium,wall=true,waterlogged=false]",
                1,
            ),
            (
                "mymod:brass_whistle[facing=east,powered=false,size=medium,wall=true,waterlogged=false]",
                1,
            ),
        ];

        isolated_assembly(
            "glue::contraptions::actors::tests::another_mods_whistle_rides_attached_and_brittle_as_create_s",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &WHISTLES, |r| {
                    assert_eq!(
                        crate::glue::states::add_alias(
                            r,
                            "mymod:brass_whistle",
                            Block::SteamWhistle,
                        ),
                        Ok(())
                    );
                });
                let at = |n: usize| [n as i32 * 2, 64, 0];
                for (n, (text, _)) in WHISTLES.iter().enumerate() {
                    s.place(at(n), text);
                }
                with_test_world(world, || {
                    let lv = s.level();
                    let all_dirs = Dir::ALL.iter().fold(0u8, |mask, d| mask | d.bit());
                    for (n, (text, _)) in WHISTLES.iter().enumerate() {
                        let f = found(&lv, at(n)).unwrap();
                        let expected_attached = if n < 2 {
                            Dir::Down.bit()
                        } else {
                            Dir::East.bit()
                        };
                        assert_eq!(f.attached, expected_attached, "{text}");
                        assert_eq!(f.unsupportive, all_dirs, "{text}");
                        assert!(brittle_at(&lv, at(n)), "{text}");
                        assert!(pushes_nothing_toward(&lv, at(n), Dir::Up), "{text}");
                    }
                });
            },
        );
    }

    /// Contraption controls turn another mod's actor off by its own block's item
    /// (`canBeDisabledVia`: `new ItemStack(block)`; empty for a block with no item, not
    /// Create's), and take as a filter any item in `create:contraption_controlled`, another
    /// mod's included.
    #[test]
    fn another_mods_actor_is_turned_off_by_its_own_item_and_tagged_items_filter() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::Identifier;
        use crate::platform::prelude::ItemsHost as _;

        isolated_assembly(
            "glue::contraptions::actors::tests::another_mods_actor_is_turned_off_by_its_own_item_and_tagged_items_filter",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &MACHINES_EAST, register_machines);
                // The diamond stands in for the other mod's drill item.
                let item = |s: &TestServer, id: &str| s.item_key(&Identifier::parse(id).unwrap());
                let (create, copper) = (s.state(MACHINES_EAST[0].0), s.state(MACHINES_EAST[1].0));
                let diamond = item(&s, "minecraft:diamond").unwrap();
                s.block_items.push((copper.block(), diamond));
                with_test_world(world, || {
                    // Their harvester has no item.
                    let harvester = s.state(MACHINES_EAST[3].0);
                    let ids = [
                        ([0, 0, 0], states::id(create).unwrap()),
                        ([1, 0, 0], states::id(copper).unwrap()),
                        ([2, 0, 0], states::id(harvester).unwrap()),
                    ];
                    let carried = structure_actors(&s, &ids, states::state);
                    let [ours, theirs, itemless] = carried.actors.as_slice() else {
                        panic!("two drills and a harvester: {:?}", carried.actors);
                    };
                    assert_eq!((ours.kind, theirs.kind), (Kind::Drill, Kind::Drill));
                    assert_eq!(ours.disabled_via(), "create:mechanical_drill");
                    assert_eq!(theirs.disabled_via(), "minecraft:diamond");
                    assert_eq!(itemless.kind, Kind::Harvester);
                    assert_eq!(itemless.disabled_via(), "");
                    // The filter: only what the tag holds.
                    assert!(!controls_take(&s, "minecraft:diamond"));
                });
                s.tag_item("create:contraption_controlled", "minecraft:diamond");
                assert!(controls_take(&s, "minecraft:diamond"));
                assert!(!controls_take(&s, "minecraft:stone"));
            },
        );
    }

    /// `create::api::contraptions::controlled`: the controls take an item another mod opted in
    /// as their filter, as if it were in `create:contraption_controlled`, without the tag; a
    /// malformed id is refused, and a new game's registration starts with none.
    #[test]
    fn the_controls_take_an_item_another_mod_opted_in_without_the_tag() {
        use crate::api::contraptions::{ControlledError, controlled};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        fn opt_in(r: &mut dyn crate::platform::Registrar) {
            assert_eq!(controlled(r, "minecraft:diamond"), Ok(()));
            assert_eq!(controlled(r, "minecraft:diamond"), Ok(()), "twice");
            for bad in [
                "diamond",
                "Minecraft:diamond",
                "minecraft:",
                ":diamond",
                "a:b c",
            ] {
                assert_eq!(
                    controlled(r, bad),
                    Err(ControlledError::InvalidId {
                        item: bad.to_owned()
                    }),
                    "{bad}"
                );
            }
        }
        fn none(_: &mut dyn crate::platform::Registrar) {}

        isolated_assembly(
            "glue::contraptions::actors::tests::the_controls_take_an_item_another_mod_opted_in_without_the_tag",
            || {
                let (s, _) = TestServer::with_extra_states(&[], &[], opt_in);
                assert!(controls_take(&s, "minecraft:diamond"));
                assert!(!controls_take(&s, "minecraft:stone"));
                assert_eq!(*CONTROLLED.read().unwrap(), ["minecraft:diamond"]);
                // The next game's mods opt nothing in.
                let (s, _) = TestServer::with_extra_states(&[], &[], none);
                assert!(!controls_take(&s, "minecraft:diamond"));
            },
        );
    }

    /// A block acting as one of Create's whose block entity has no slots keeps what its own data
    /// holds under `Items` (Create's own blocks' `Items` are their slots).
    #[test]
    fn an_alias_without_slots_keeps_its_own_items_key_on_a_contraption() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::an_alias_without_slots_keeps_its_own_items_key_on_a_contraption",
            || {
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[
                        ("mymod:copper_shaft[axis=x,waterlogged=false]", 0),
                        ("mymod:bad_clutch", 0),
                    ],
                    register_alias_and_bad_clutch,
                );
                let pos = [1, 64, 0];
                s.place(pos, "mymod:copper_shaft[axis=x,waterlogged=false]");
                s.set_entity_kind(pos, *ALIAS_BE_KIND.get().unwrap());
                let items = Tag::List(vec![Tag::Compound(Compound::from([(
                    "id".into(),
                    Tag::String("mymod:ingot".into()),
                )]))]);
                let own =
                    Compound::from([("Items".into(), items), ("Custom".into(), Tag::Int(42))]);
                s.entity_data.insert(pos, own.clone());
                with_test_world(world, || {
                    let mut lv = s.level();
                    assert!(lv.acts_as_create(pos));
                    let taken = take_block_data(&mut lv, pos, &mut TakenParts::new()).unwrap();
                    assert_eq!(taken.own, Some(own.clone()));
                    // And back onto a block entity that holds none of it.
                    let entity = lv.host.block_entity(lv.level, pos).unwrap();
                    entity.merge_data(&mut *lv.host, Compound::new()).ok();
                    ServerHeld(&mut lv, Back::Landed).merge_own(pos, entity, Block::Shaft, &own);
                });
                for (k, v) in &own {
                    assert_eq!(s.entity_data[&pos].get(k), Some(v), "{k:?}");
                }
            },
        );
    }

    /// A tank whose whistle stayed behind is no boiler before its clients were shown one.
    #[test]
    fn what_lands_no_boiler_or_spout_at_work_shows_none() {
        use crate::glue::fluids::{BOILER, SPOUT_START, Tanks};
        use crate::glue::subsystem::Subsystem as _;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::what_lands_no_boiler_or_spout_at_work_shows_none",
            || {
                const TANK: &str = "create:fluid_tank[bottom=true,shape=plain,top=true]";
                let (mut s, world) =
                    TestServer::with_create(&[(TANK, 0), ("create:spout", 0)], &[]);
                let cases = [
                    (TANK, Block::FluidTank, BOILER, vec![0, 1, 0, 0, 1, 10]),
                    ("create:spout", Block::Spout, SPOUT_START, vec![5]),
                ];
                with_test_world(world, || {
                    for (i, (name, block, key, was)) in cases.into_iter().enumerate() {
                        let pos = [i as i32, 64, 0];
                        let kind = crate::glue::kinetics::kind().unwrap();
                        s.with_entity(pos, name, kind, Compound::new());
                        let own = Compound::from([(key.into(), Tag::IntArray(was))]);
                        let mut lv = s.level();
                        let entity = lv.host.block_entity(lv.level, pos).unwrap();
                        ServerHeld(&mut lv, Back::Landed).merge_own(pos, entity, block, &own);
                        Tanks.level_tick(&mut s.level());
                        let now = s.entity_data[&pos].get(&key.into());
                        assert_eq!(now, Some(&Tag::IntArray(Vec::new())), "{name}");
                    }
                });
            },
        );
    }

    /// A structure an older version saved still holds another mod's part's kinetic state.
    #[test]
    fn another_mods_part_lands_with_its_own_data_and_no_kinetic_state() {
        use crate::glue::kinetics;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        fn register(r: &mut dyn crate::platform::Registrar) {
            r.block_key("mymod:axle");
            let kind = r
                .block_entity_type("mymod:axle")
                .blocks(&["mymod:axle"])
                .build();
            let _ = ALIAS_BE_KIND.set(kind);
            crate::glue::addon_parts::register(r, "mymod:axle", &kind, |_| None).unwrap();
        }
        isolated_assembly(
            "glue::contraptions::actors::tests::another_mods_part_lands_with_its_own_data_and_no_kinetic_state",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[("mymod:axle", 0)], register);
                let pos = [1, 64, 0];
                s.place(pos, "mymod:axle");
                s.set_entity_kind(pos, *ALIAS_BE_KIND.get().unwrap());
                s.entity_data.insert(pos, Compound::new());
                let own = Compound::from([
                    ("Items".into(), Tag::List(Vec::new())),
                    (kinetics::ENGINE.into(), Tag::Int(1)),
                ]);
                let mut saved = own.clone();
                saved.insert(kinetics::SAVED_KINETICS.into(), Tag::Int(1));
                saved.insert(kinetics::SPEEDS.into(), Tag::Int(1));
                with_test_world(world, || {
                    let mut lv = s.level();
                    let entity = lv.host.block_entity(lv.level, pos).unwrap();
                    assert!(ServerHeld(&mut lv, Back::Landed).replace_data(entity, &saved));
                });
                assert_eq!(s.entity_data[&pos], own);
            },
        );
    }

    /// `NBTProcessors.process`, as `Contraption.addBlocksToWorld` calls it. What never left the world
    /// keeps what it has.
    #[test]
    fn what_lands_has_only_the_data_create_lets_it_have() {
        use crate::glue::trains::test_server::{TestServer, game_kinds, isolated_assembly};
        use crate::glue::world::with_test_world;
        const COMMANDS: &str = "minecraft:command_block";
        const SIGN: &str = "minecraft:oak_sign";
        const CHEST: &str = "minecraft:chest";
        const SPAWNER: &str = "minecraft:spawner";
        const LECTERN: &str = "minecraft:lectern";
        const KINDS: [&str; 5] = [
            COMMANDS,
            "minecraft:sign",
            CHEST,
            "minecraft:mob_spawner",
            LECTERN,
        ];
        isolated_assembly(
            "glue::contraptions::actors::tests::what_lands_has_only_the_data_create_lets_it_have",
            || {
                let names = [COMMANDS, SIGN, CHEST, SPAWNER, LECTERN];
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &names.map(|n| (n, 0)), |r| {
                        game_kinds(r, &KINDS);
                        for name in [COMMANDS, SIGN, CHEST, SPAWNER, LECTERN] {
                            r.block_key(name);
                        }
                    });
                s.tag_block("minecraft:all_signs", SIGN);
                // A page whose text can't be read, which the check takes for one to click.
                let pages = Tag::compound([("pages", Tag::List(vec![Tag::Int(1)]))]);
                let book = Tag::compound([(
                    "components",
                    Tag::compound([("minecraft:written_book_content", pages)]),
                )]);
                let cart =
                    Tag::compound([("id", Tag::String("minecraft:command_block_minecart".into()))]);
                let saved = Compound::from([
                    ("front_item".into(), Tag::Int(1)),
                    ("Book".into(), book),
                    ("SpawnData".into(), Tag::compound([("entity", cart)])),
                ]);
                with_test_world(world, || {
                    for (i, (name, kind)) in names.into_iter().zip(KINDS).enumerate() {
                        for (z, back) in [Back::Landed, Back::Standing].into_iter().enumerate() {
                            let pos = [i as i32, 64, z as i32];
                            s.game_entity(pos, name, kind, Compound::new());
                            let mut lv = s.level();
                            let entity = lv.host.block_entity(lv.level, pos).unwrap();
                            let blank =
                                back == Back::Landed && [COMMANDS, SIGN, SPAWNER].contains(&name);
                            assert!(ServerHeld(&mut lv, back).replace_data(entity, &saved));
                            let data = if blank {
                                Compound::new()
                            } else {
                                saved.clone()
                            };
                            assert_eq!(s.entity_data[&pos], data, "{name}");
                        }
                    }
                });
            },
        );
    }

    /// `StickerBlockEntity.playSound`: a sticker attached to a block sounds as it extends
    /// (`.35` volume, `.75` pitch) and as it pulls back (`.2`), once for each.
    #[test]
    fn an_attached_sticker_sounds_as_it_extends_and_pulls_back() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        const OFF_OFF: &str = "create:sticker[facing=east,powered=false,extended=false]";
        const ON_ON: &str = "create:sticker[facing=east,powered=true,extended=true]";
        const OFF_ON: &str = "create:sticker[facing=east,powered=false,extended=true]";
        const ON_OFF: &str = "create:sticker[facing=east,powered=true,extended=false]";

        isolated_assembly(
            "glue::contraptions::actors::tests::an_attached_sticker_sounds_as_it_extends_and_pulls_back",
            || {
                let extra = [(OFF_OFF, 0), (ON_ON, 1), (OFF_ON, 2), (ON_OFF, 3)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
                with_test_world(world, || {
                    let at = [0, 64, 0];
                    s.place(at, OFF_OFF);
                    s.place([1, 64, 0], "minecraft:stone");
                    let step = |s: &mut TestServer, on: bool| {
                        s.power(at, on);
                        with_world(|w| w.dims[0].sticker_checks.push(at));
                        tick_stickers(&mut s.level());
                    };
                    let slime = |s: &TestServer| {
                        s.sounds
                            .iter()
                            .filter(|s| *s == "create:slime_added")
                            .count()
                    };

                    step(&mut s, true);
                    assert_eq!(slime(&s), 1, "it extends onto the block it faces");
                    let (_, p) = s.level().name_props(at).unwrap();
                    assert_eq!(prop(&p, "extended"), Some("true"));

                    step(&mut s, false);
                    assert_eq!(slime(&s), 1, "powered down, it stays out");

                    step(&mut s, true);
                    assert_eq!(slime(&s), 2, "it pulls back");
                    let (_, p) = s.level().name_props(at).unwrap();
                    assert_eq!(prop(&p, "extended"), Some("false"));
                });
            },
        );
    }

    #[test]
    fn addon_simple_storage_keeps_nine_slots_and_drops_overflow_without_rollback() {
        use crate::api::contraptions as api;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::mounted_menu::{Menu, Storage};

        isolated_assembly(
            "glue::contraptions::actors::tests::addon_simple_storage_keeps_nine_slots_and_drops_overflow_without_rollback",
            || {
                const CRATE: &str = "example:crate9";
                let (mut s, world) = TestServer::with_extra_states(&[], &[(CRATE, 0)], |r| {
                    r.block_key(CRATE);
                    api::register_simple_storage(r, CRATE).unwrap();
                });
                let state = s.state(CRATE);
                let (key, origin, dest) = ([5, 64, 5], [5, 64, 5], [7, 64, 5]);
                let diamond = s.stack("minecraft:diamond", 3);
                let coal = s.stack("minecraft:coal", 2);
                s.container(origin, CRATE, 9);
                s.put_slot(origin, 0, Some(diamond.clone()));
                s.put_slot(origin, 8, Some(coal.clone()));
                s.container(dest, CRATE, 9);

                with_test_world(world, || {
                    let blocks = [([0, 0, 0], super::super::num(state))];
                    let (_, failed) = carry_storage(&mut s.level(), key, origin, &blocks);
                    assert!(failed.is_empty());
                    let carried = lent_back(0, key);
                    assert_eq!(carried.len(), 1);
                    let stored = carried.into_iter().next().unwrap().1;
                    assert_eq!(stored.len(), 9, "addon simple storage must not pad to 27");
                    assert!(stored.exposed());
                    assert_eq!(stored[0], Some(diamond.clone()));
                    assert_eq!(stored[8], Some(coal.clone()));
                    assert!(
                        s.fake
                            .level
                            .block_entity_at(origin)
                            .unwrap()
                            .items
                            .as_ref()
                            .unwrap()
                            .slots
                            .iter()
                            .all(Option::is_none)
                    );

                    assert_eq!(vanilla_storage(&s, state), Some(Storage::Simple));
                    assert_eq!(Storage::Simple.menu(stored.len()), Some(Menu::Rows(1)));
                    let moving = create_engine::world::Moving {
                        anchor: key,
                        blocks: blocks.to_vec(),
                        offset: 0.0,
                        range: 2,
                        carried: Default::default(),
                        initial: 0,
                        facing: Some(Dir::East),
                        waiting: false,
                        limit: None,
                    };
                    with_world(|w| w.dims[0].pistons.insert(key, moving));
                    set_carried_storage(0, key, vec![([0, 0, 0], stored.clone())]);
                    let (read_blocks, read_storage) = super::super::mounted_menu::read(
                        &mut s,
                        super::super::carried::Source::Anchored { dim: 0, key },
                    )
                    .unwrap();
                    assert_eq!(read_blocks, vec![([0, 0, 0], Some(state))]);
                    assert_eq!(read_storage[0].1.len(), 9);

                    let refused = restore_storage(&mut s.level(), origin, stored.slots);
                    assert!(refused.is_empty());
                    let restored = &s
                        .fake
                        .level
                        .block_entity_at(origin)
                        .unwrap()
                        .items
                        .as_ref()
                        .unwrap()
                        .slots;
                    assert_eq!(restored[0], Some(diamond.clone()));
                    assert_eq!(restored[8], Some(coal.clone()));

                    // Saved past its nine slots (a tagged container is padded to 27): goes
                    // into a free slot of its own rather than dropping.
                    let mut wide = vec![None; 11];
                    wide[0] = Some(diamond.clone());
                    wide[10] = Some(coal.clone());
                    let dropped = restore_storage(&mut s.level(), dest, wide.clone());
                    assert!(dropped.is_empty(), "{dropped:?}");
                    let slots = |s: &TestServer, at| {
                        s.fake
                            .level
                            .block_entity_at(at)
                            .unwrap()
                            .items
                            .as_ref()
                            .unwrap()
                            .slots
                            .clone()
                    };
                    let landed = slots(&s, dest);
                    assert_eq!(landed[0], Some(diamond.clone()));
                    assert_eq!(landed[1], Some(coal.clone()));

                    // Only what fits none of its slots is handed back.
                    let full = [9, 64, 5];
                    s.container(full, CRATE, 9);
                    let gems = s.stack("minecraft:diamond", 64);
                    for i in 0..9 {
                        s.put_slot(full, i, Some(gems.clone()));
                    }
                    let dropped = restore_storage(&mut s.level(), full, wide);
                    assert_eq!(dropped, vec![diamond, coal]);
                    assert_eq!(slots(&s, full), vec![Some(gems); 9]);
                });
            },
        );
    }

    /// A mod's storage whose block entity declares no slots and answers `ITEMS` over a list of its
    /// own takes what lands through its handler: its unused `Items` are not written. A handler
    /// that is half of a double chest (`backing` names another block for its other slots) gets
    /// nothing in that half; what its own half can't take is handed back.
    #[test]
    fn addon_storage_with_its_own_handler_takes_what_lands_in_its_own_slots() {
        use crate::api::contraptions as api;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::{
            BlockEntityTypeKey, BlockSide, ITEMS, ItemResource, Overanswered, ResourceHandler,
            StorageSlot, TransactionContext, TransactionError,
        };
        use std::cell::{Cell, RefCell};

        const SHELF: &str = "example:shelf";
        const HALF: &str = "example:half_chest";

        thread_local! {
            static LISTS: RefCell<HashMap<[i32; 3], Vec<Option<ItemStack>>>> =
                RefCell::default();
            static KIND: Cell<Option<BlockEntityTypeKey>> = const { Cell::new(None) };
        }

        /// The list kept for the block at `at`; with `other`, its slots from 9 on are that
        /// block's, as a double chest's handler shows its other half.
        struct List {
            at: BlockSide,
            other: Option<[i32; 3]>,
        }

        impl ResourceHandler<ItemResource> for List {
            fn size(&self, _: &mut dyn ServerHost) -> usize {
                LISTS.with_borrow(|l| l[&self.at.pos].len())
            }
            fn resource(&self, _: &mut dyn ServerHost, i: usize) -> Option<ItemResource> {
                LISTS.with_borrow(|l| l[&self.at.pos][i].as_ref().map(ItemResource::of))
            }
            fn amount(&self, _: &mut dyn ServerHost, i: usize) -> u32 {
                LISTS.with_borrow(|l| l[&self.at.pos][i].as_ref().map_or(0, ItemStack::count))
            }
            fn capacity(&self, _: &mut dyn ServerHost, _: usize, _: Option<&ItemResource>) -> u32 {
                64
            }
            fn backing(&self, _: &mut dyn ServerHost, i: usize) -> Option<StorageSlot> {
                let other = self.other?;
                let (pos, slot) = if i < 9 {
                    (self.at.pos, i)
                } else {
                    (other, i - 9)
                };
                Some(StorageSlot {
                    level: self.at.level,
                    pos,
                    slot,
                })
            }
            fn insert_at(
                &self,
                _: &mut dyn ServerHost,
                _: &TransactionContext,
                i: usize,
                resource: &ItemResource,
                n: u32,
            ) -> Result<u32, TransactionError<Overanswered>> {
                LISTS.with_borrow_mut(|l| {
                    let slot = &mut l.get_mut(&self.at.pos).unwrap()[i];
                    let had = match slot {
                        None => 0,
                        Some(s) if resource.matches(s) => s.count(),
                        Some(_) => return Ok(0),
                    };
                    let went = n.min(64 - had);
                    if went > 0 {
                        *slot = resource.to_stack(had + went);
                    }
                    Ok(went)
                })
            }
            fn extract_at(
                &self,
                _: &mut dyn ServerHost,
                _: &TransactionContext,
                _: usize,
                _: &ItemResource,
                _: u32,
            ) -> Result<u32, TransactionError<Overanswered>> {
                Ok(0)
            }
        }

        isolated_assembly(
            "glue::contraptions::actors::tests::addon_storage_with_its_own_handler_takes_what_lands_in_its_own_slots",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(SHELF, 0), (HALF, 0)], |r| {
                        let (shelf, half) = (r.block_key(SHELF), r.block_key(HALF));
                        let kind = r.block_entity_type(SHELF).blocks(&[SHELF, HALF]).build();
                        KIND.set(Some(kind));
                        r.block_capability(&ITEMS, &shelf, |_, at, _, _, offer| {
                            offer.offer(|| {
                                Box::new(List { at, other: None })
                                    as Box<dyn ResourceHandler<ItemResource>>
                            });
                        });
                        r.block_capability(&ITEMS, &half, |_, at, _, _, offer| {
                            let other = Some([at.pos[0] + 1, at.pos[1], at.pos[2]]);
                            offer.offer(|| {
                                Box::new(List { at, other })
                                    as Box<dyn ResourceHandler<ItemResource>>
                            });
                        });
                        api::register_simple_storage(r, SHELF).unwrap();
                        api::register_simple_storage(r, HALF).unwrap();
                    });
                let kind = KIND.get().unwrap();
                let (shelf, half) = ([5, 64, 5], [9, 64, 5]);
                let diamond = s.stack("minecraft:diamond", 3);
                let coal = s.stack("minecraft:coal", 2);
                let gems = s.stack("minecraft:diamond", 64);
                s.with_entity(shelf, SHELF, kind, Compound::new());
                s.with_entity(half, HALF, kind, Compound::new());
                // The test server's own transactions, so a saved `Items` write could stand.
                s.whole_transactions = true;
                LISTS.with_borrow_mut(|l| {
                    l.insert(shelf, vec![None; 9]);
                    let mut both = vec![Some(gems.clone()); 9];
                    both.extend(vec![None; 9]);
                    l.insert(half, both);
                });

                with_test_world(world, || {
                    let mut stored = vec![None; 9];
                    stored[0] = Some(diamond.clone());
                    stored[8] = Some(coal.clone());
                    let refused = restore_storage(&mut s.level(), shelf, stored);
                    assert!(refused.is_empty(), "{refused:?}");
                    let list = LISTS.with_borrow(|l| l[&shelf].clone());
                    assert_eq!(list[0], Some(diamond.clone()));
                    assert_eq!(list[8], Some(coal.clone()));
                    assert!(
                        s.entity_data[&shelf].get(&"Items".into()).is_none(),
                        "the unused Items are not written"
                    );

                    let mut stored = vec![None; 27];
                    stored[0] = Some(coal.clone());
                    stored[10] = Some(diamond.clone());
                    let refused = restore_storage(&mut s.level(), half, stored);
                    assert_eq!(refused, vec![coal, diamond]);
                    let list = LISTS.with_borrow(|l| l[&half].clone());
                    assert_eq!(list[..9], vec![Some(gems); 9]);
                    assert!(
                        list[9..].iter().all(Option::is_none),
                        "other half: {list:?}"
                    );
                });
            },
        );
    }

    const SAW_EAST: &str =
        "create:mechanical_saw[axis_along_first=false,facing=east,flipped=false]";
    const LOG: &str = "minecraft:oak_log[axis=y]";
    const LEAF_1: &str = "minecraft:oak_leaves[distance=1]";
    const LEAF_2: &str = "minecraft:oak_leaves[distance=2]";

    /// A level with a saw's, a log's and leaves' states, one diamond from each log, one coal from
    /// each leaf.
    fn wood_server() -> (
        crate::glue::trains::test_server::TestServer,
        create_engine::world::CreateWorld,
    ) {
        let (mut s, world) = crate::glue::trains::test_server::TestServer::with_extra_states(
            &[],
            &[(SAW_EAST, 0), (LOG, 0), (LEAF_1, 0), (LEAF_2, 1)],
            |r| {
                r.block_key("minecraft:oak_log");
                r.block_key("minecraft:oak_leaves");
            },
        );
        s.tag_block("minecraft:logs", LOG);
        s.tag_block("minecraft:leaves", LEAF_1);
        for (state, item) in [
            (LOG, "minecraft:diamond"),
            (LEAF_1, "minecraft:coal"),
            (LEAF_2, "minecraft:coal"),
        ] {
            let stack = s.stack(item, 1);
            s.block_loot.insert(s.state(state), stack);
        }
        (s, world)
    }

    /// A trunk of `logs` at `foot` with a leaf of distance 1 and one of distance 2 east of its top
    /// and one on top.
    fn plant(
        s: &mut crate::glue::trains::test_server::TestServer,
        foot: [i32; 3],
        logs: i32,
    ) -> Vec<[i32; 3]> {
        let top = foot[1] + logs - 1;
        let mut all: Vec<_> = (0..logs)
            .map(|y| ([foot[0], foot[1] + y, foot[2]], LOG))
            .collect();
        all.push(([foot[0] + 1, top, foot[2]], LEAF_1));
        all.push(([foot[0] + 2, top, foot[2]], LEAF_2));
        all.push(([foot[0], top + 1, foot[2]], LEAF_1));
        for (p, name) in &all {
            s.place(*p, name);
        }
        all.into_iter().map(|(p, _)| p).collect()
    }

    /// Saws at the offsets `saws` from [5, 64, 5], pushed east for `ticks` ticks.
    fn push_saws(
        s: &mut crate::glue::trains::test_server::TestServer,
        saws: &[[i32; 3]],
        ticks: i32,
    ) {
        let key = [5, 64, 5];
        let state = super::super::num(s.state(SAW_EAST));
        let blocks: Vec<_> = saws.iter().map(|&o| (o, state)).collect();
        let mut lv = s.level();
        let mut carried = structure_actors(&*lv.host, &blocks, super::super::unnum);
        let (mut at, mut stalled) = (key.map(f64::from), false);
        for _ in 0..ticks {
            if !stalled {
                at[0] += 0.125;
            }
            stalled = tick_actors(&mut lv, key, &mut carried, at);
        }
    }

    #[test]
    fn a_moving_saw_fells_the_tree_into_its_storage_and_flings_the_rest() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_moving_saw_fells_the_tree_into_its_storage_and_flings_the_rest",
            || {
                let (mut s, world) = wood_server();
                let (key, foot) = ([5, 64, 5], [6, 64, 5]);
                let tree = plant(&mut s, foot, 5);
                let other = [7, 64, 9];
                s.place(other, LOG);
                with_test_world(world, || {
                    // One slot, with room for four diamonds.
                    let held = s.stack("minecraft:diamond", 60);
                    set_carried_storage(0, key, vec![([0, 1, 0], vec![Some(held)].into())]);
                    push_saws(&mut s, &[[0; 3]], 200);
                    assert!(tree.iter().all(|p| s.blocks[p] == s.state("minecraft:air")));
                    assert_eq!(s.blocks[&other], s.state(LOG), "another tree stands");
                    // The foot, the logs, then the leaves; no block twice.
                    let order: Vec<_> = s.destroyed.iter().map(|d| d.0).collect();
                    assert_eq!(order[..5], tree[..5]);
                    assert_eq!(order.len(), tree.len());
                    let stored = carried_storage(0, key).unwrap();
                    assert_eq!(stored[0].1.slots[0].as_ref().unwrap().count(), 64);
                    // The last log and three leaves, each at its own block.
                    let at: Vec<_> = s.dropped.iter().map(|d| d.0).collect();
                    let blocks = order[4..].iter().map(|p| center(*p)).collect::<Vec<_>>();
                    assert_eq!(at, blocks);
                    assert!(s.dropped.iter().all(|d| d.1 == 1));
                    for (v, p) in s.dropped_motions.iter().zip(&at) {
                        let far = (p[1] - 64.5).hypot(p[0] - 6.4);
                        assert!((v[0] - 0.125 * far / 20.0).abs() < 1.0e-6, "{v:?} {p:?}");
                        assert_eq!(v[1..], [0.0, 0.0]);
                    }
                });
            },
        );
    }

    #[test]
    fn a_saw_on_a_cart_cuts_faster_and_on_a_train_faster_still() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_saw_on_a_cart_cuts_faster_and_on_a_train_faster_still",
            || {
                let (mut s, world) = wood_server();
                with_test_world(world, || {
                    let mut ticks = |carrier: Option<Carrier>| {
                        s.place([6, 64, 5], LOG);
                        s.destroyed.clear();
                        (1..400)
                            .find(|&n| {
                                match carrier {
                                    Some(c) => {
                                        on_vehicle(&[], c, || push_saws(&mut s, &[[0; 3]], n));
                                    }
                                    None => push_saws(&mut s, &[[0; 3]], n),
                                }
                                !s.destroyed.is_empty()
                            })
                            .unwrap()
                    };
                    let bearing = ticks(None);
                    let cart = ticks(Some(Carrier::Cart {
                        initial: create_engine::kinetics::Dir::East,
                    }));
                    let train = ticks(Some(Carrier::Carriage { heading: [1, 0] }));
                    assert!(train < cart && cart < bearing, "{train} {cart} {bearing}");
                });
            },
        );
    }

    #[test]
    fn a_moving_saw_leaves_what_leaves_hold_and_what_is_not_loaded() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_moving_saw_leaves_what_leaves_hold_and_what_is_not_loaded",
            || {
                let (mut s, world) = wood_server();
                s.place([6, 64, 5], LEAF_1);
                let above = plant(&mut s, [6, 65, 5], 3);
                // Two saws at the foot of one tree; its farther leaves lie over a chunk border.
                let tree = plant(&mut s, [14, 64, 5], 4);
                with_test_world(world, || {
                    push_saws(&mut s, &[[0; 3]], 60);
                    assert_eq!(s.destroyed, [([6, 64, 5], true)]);
                    assert!(
                        above
                            .iter()
                            .all(|p| s.blocks[p] != s.state("minecraft:air"))
                    );
                    s.destroyed.clear();
                    s.dropped.clear();
                    s.unloaded.insert([1, 0]);
                    push_saws(&mut s, &[[8, 0, 0], [8, 1, 0]], 200);
                    let far = [16, 67, 5];
                    let gone = |p: &&[i32; 3]| s.blocks[*p] == s.state("minecraft:air");
                    assert_eq!(tree.iter().filter(gone).count(), tree.len() - 1);
                    assert_eq!(s.blocks[&far], s.state(LEAF_2), "out of the loaded chunk");
                    assert_eq!(s.destroyed.len(), tree.len() - 1);
                    assert_eq!(s.dropped.len(), tree.len() - 1);
                });
            },
        );
    }

    #[test]
    fn toggle_controls_does_not_double_stop_already_disabled_addon_actor() {
        use crate::api::contraptions::{self as api, MovementEvent};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use std::cell::RefCell;

        thread_local! {
            static STOPS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        }

        isolated_assembly(
            "glue::contraptions::actors::tests::toggle_controls_does_not_double_stop_already_disabled_addon_actor",
            || {
                const A: &str = "example:actor_a";
                const B: &str = "example:actor_b";
                let (mut s, world) =
                    TestServer::with_extra_states_and_items(&[(A, 0), (B, 0)], &[A, B], |r| {
                        r.block_key(A);
                        r.block_key(B);
                        api::register_movement_behaviour(r, A, |_, _, event| {
                            if event == MovementEvent::StopMoving {
                                STOPS.with_borrow_mut(|v| v.push(A.to_owned()));
                            }
                        })
                        .unwrap();
                        api::register_movement_behaviour(r, B, |_, _, event| {
                            if event == MovementEvent::StopMoving {
                                STOPS.with_borrow_mut(|v| v.push(B.to_owned()));
                            }
                        })
                        .unwrap();
                        api::controlled(r, A).unwrap();
                        api::controlled(r, B).unwrap();
                    });
                let (state_a, state_b) = (s.state(A), s.state(B));
                let item_a = s.stack(A, 1).item();
                let item_b = s.stack(B, 1).item();
                s.block_items.push((state_a.block(), item_a));
                s.block_items.push((state_b.block(), item_b));
                let key = [5, 64, 5];
                let blocks = [
                    ([0, 0, 0], super::super::num(state_a)),
                    ([1, 0, 0], super::super::num(state_b)),
                ];

                with_test_world(world, || {
                    let mut lv = s.level();
                    let mut carried = structure_actors(&*lv.host, &blocks, super::super::unnum);
                    tick_actors(&mut lv, key, &mut carried, key.map(f64::from));
                    let moving = create_engine::world::Moving {
                        anchor: key,
                        blocks: blocks.to_vec(),
                        offset: 0.0,
                        range: 2,
                        carried,
                        initial: 0,
                        facing: Some(Dir::East),
                        waiting: false,
                        limit: None,
                    };
                    with_world(|w| w.dims[0].pistons.insert(key, moving));

                    toggle_controls(&mut lv, None, key, Some(Some(A.into())), None);
                    STOPS.with_borrow(|stops| assert_eq!(*stops, [A]));

                    with_world(|w| {
                        let a = &mut w.dims[0].pistons.get_mut(&key).unwrap().carried.actors[0];
                        assert!(a.disabled);
                        a.position = Some(key.map(f64::from));
                    });
                    toggle_controls(&mut lv, None, key, Some(Some(B.into())), None);
                    STOPS.with_borrow(|stops| assert_eq!(*stops, [A, B]));

                    toggle_controls(&mut lv, None, key, Some(Some(A.into())), None);
                    STOPS.with_borrow(|stops| assert_eq!(*stops, [A, B]));
                });
            },
        );
    }

    #[test]
    fn click_moving_dispatches_addon_interaction_and_falls_through_on_false() {
        use crate::api::contraptions as api;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::collider::Pose;
        use std::cell::{Cell, RefCell};

        thread_local! {
            static CONSUME: Cell<bool> = const { Cell::new(true) };
            static CALLS: RefCell<Vec<(Hand, [i32; 3], bool)>> = const { RefCell::new(Vec::new()) };
        }

        isolated_assembly(
            "glue::contraptions::actors::tests::click_moving_dispatches_addon_interaction_and_falls_through_on_false",
            || {
                const CABINET: &str = "example:cabinet";
                const GATE: &str = "example:gate";
                const GATE_CLOSED: &str = "example:gate[open=false]";
                const GATE_OPEN: &str = "example:gate[open=true]";
                let (mut s, world) = TestServer::with_extra_states(
                    &[[5.0, 63.0, 5.0]],
                    &[(CABINET, 0), (GATE_CLOSED, 0), (GATE_OPEN, 1)],
                    |r| {
                        r.block_key(CABINET);
                        r.block_key(GATE);
                        let interact = |_: &mut dyn ServerHost, q: &api::MovingInteraction| {
                            let consume = CONSUME.get();
                            CALLS.with_borrow_mut(|c| c.push((q.hand, q.local, consume)));
                            consume
                        };
                        api::register_simple_storage(r, CABINET).unwrap();
                        api::register_moving_interaction(r, CABINET, interact).unwrap();
                        api::register_moving_interaction(r, GATE, interact).unwrap();
                    },
                );
                s.tag_block("minecraft:fence_gates", GATE_CLOSED);
                let cabinet = s.state(CABINET);
                let gate_closed = s.state(GATE_CLOSED);
                let gate_open = s.state(GATE_OPEN);
                let key = [5, 63, 5];
                let cab_local = [0, 1, 0];
                let gate_local = [1, 1, 0];
                let blocks = vec![
                    (cab_local, super::super::num(cabinet)),
                    (gate_local, super::super::num(gate_closed)),
                ];
                let cart_entity = (&s as &dyn crate::platform::ServerHost).entity(1).unwrap();
                let diamond = s.stack("minecraft:diamond", 1);
                s.join(42);
                s.standing = vec![(42, [5.0, 64.0, 7.0])];
                let player = (&s as &dyn crate::platform::ServerHost)
                    .players()
                    .server_players()[0];

                with_test_world(world, || {
                    let moving = create_engine::world::Moving {
                        anchor: key,
                        blocks: blocks.clone(),
                        offset: 0.0,
                        range: 2,
                        carried: Default::default(),
                        initial: 0,
                        facing: Some(Dir::East),
                        waiting: false,
                        limit: None,
                    };
                    with_world(|w| w.dims[0].pistons.insert(key, moving));
                    set_carried_storage(0, key, vec![(cab_local, vec![Some(diamond); 27].into())]);

                    let mut lv = s.level();
                    super::super::colliders::place(
                        &mut lv,
                        super::super::colliders::Owner::Anchor(key, 0),
                        super::super::colliders::Carrier::Entity(cart_entity),
                        Pose::translated([5.0, 63.0, 5.0]),
                        1,
                        || blocks.clone(),
                        super::super::unnum,
                    );

                    CONSUME.set(true);
                    click_moving_controls(&mut lv, player, Hand::Main, key, cab_local, None);
                    click_moving_controls(&mut lv, player, Hand::Main, key, gate_local, None);
                    assert_eq!(
                        with_world(|w| w.dims[0].pistons[&key].blocks[1].1),
                        Some(super::super::num(gate_closed))
                    );

                    CONSUME.set(false);
                    click_moving_controls(&mut lv, player, Hand::Main, key, cab_local, None);
                    click_moving_controls(&mut lv, player, Hand::Main, key, gate_local, None);
                    assert_eq!(
                        with_world(|w| w.dims[0].pistons[&key].blocks[1].1),
                        Some(super::super::num(gate_open))
                    );
                    CALLS.with_borrow(|calls| {
                        assert_eq!(
                            *calls,
                            [
                                (Hand::Main, cab_local, true),
                                (Hand::Main, gate_local, true),
                                (Hand::Main, cab_local, false),
                                (Hand::Main, gate_local, false),
                            ]
                        );
                    });
                    let (_, storage) = super::super::mounted_menu::read(
                        &mut s,
                        super::super::carried::Source::Anchored { dim: 0, key },
                    )
                    .unwrap();
                    assert_eq!(storage[0].1.len(), 27);
                });
            },
        );
    }

    mod use_probe {
        use super::super::*;
        use crate::api::contraptions as api;
        use crate::glue::processing::stacks;
        use std::cell::{Cell, RefCell};

        pub(super) const ITEM: &str = "example:pattern_schematic";

        #[derive(Clone, Copy, PartialEq, Eq)]
        pub(super) enum Mode {
            Apply,
            Clear,
            FallThrough,
            Panic,
            /// Sets a filter of nothing.
            Empty,
            /// The structure goes, and the click goes on.
            Gone,
        }

        #[derive(Debug, PartialEq, Eq)]
        pub(super) struct Seen {
            pub sneaking: bool,
            pub stack: String,
            pub state: String,
            pub local: [i32; 3],
            pub actors: Vec<([i32; 3], String)>,
            pub count: Option<usize>,
        }

        thread_local! {
            static MODE: Cell<Mode> = const { Cell::new(Mode::Apply) };
            static LOG: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
            static LAST: Cell<Option<api::ContraptionRef>> = const { Cell::new(None) };
        }

        pub(super) fn set_mode(mode: Mode) {
            MODE.with(|m| m.set(mode));
        }

        pub(super) fn take_log() -> Vec<Seen> {
            LOG.with_borrow_mut(std::mem::take)
        }

        pub(super) fn last_ref() -> Option<api::ContraptionRef> {
            LAST.with(Cell::get)
        }

        fn callback(host: &mut dyn ServerHost, q: &api::ContraptionUse<'_>) -> bool {
            let mode = MODE.with(Cell::get);
            let sneaking = q.player.entity().is_shift_key_down(host) == Some(true);
            LAST.with(|last| last.set(Some(q.contraption)));
            if mode == Mode::Panic {
                LOG.with_borrow_mut(|log| {
                    log.push(Seen {
                        sneaking,
                        stack: stacks::id(host, q.stack),
                        state: host.block_state_string(q.state).unwrap_or_default(),
                        local: q.local,
                        actors: Vec::new(),
                        count: None,
                    })
                });
                panic!("probe callback panicked");
            }
            let stack = stacks::id(host, q.stack);
            let state = host.block_state_string(q.state).unwrap_or_default();
            let mut actors = Vec::new();
            let mut locals = vec![[2, 1, 0], [9, 9, 9]];
            let mut count = None;
            if mode == Mode::Gone {
                with_world(|w| w.dims[0].pistons.clear());
                assert!(api::actors(host, q.contraption).is_none());
                count = api::set_deployer_filters(host, q.contraption, &locals, Some(q.stack));
            } else if mode != Mode::FallThrough {
                for a in api::actors(host, q.contraption).unwrap_or_default() {
                    locals.push(a.local);
                    actors.push((
                        a.local,
                        host.block_state_string(a.state).unwrap_or_default(),
                    ));
                }
                match mode {
                    Mode::Apply => {
                        // Not inside one of Create's own writes.
                        let inside = with_world(|_| {
                            api::set_deployer_filters(host, q.contraption, &locals, Some(q.stack))
                        });
                        assert_eq!(inside, Some(None));
                        count =
                            api::set_deployer_filters(host, q.contraption, &locals, Some(q.stack));
                    }
                    Mode::Clear => {
                        count = api::set_deployer_filters(host, q.contraption, &locals, None);
                    }
                    Mode::Empty => {
                        let air = host
                            .item_key(&crate::platform::Identifier::parse("minecraft:air").unwrap())
                            .map(ItemStack::of);
                        count = api::set_deployer_filters(
                            host,
                            q.contraption,
                            &locals,
                            Some(&air.unwrap()),
                        );
                    }
                    Mode::FallThrough | Mode::Panic | Mode::Gone => {}
                }
            }
            LOG.with_borrow_mut(|log| {
                log.push(Seen {
                    sneaking,
                    stack,
                    state,
                    local: q.local,
                    actors,
                    count,
                })
            });
            !matches!(mode, Mode::FallThrough | Mode::Gone)
        }

        pub(super) struct Addon;

        #[crate::platform::__subscriptions]
        impl crate::platform::Hooks for Addon {
            fn register(
                &self,
                r: &mut dyn crate::platform::Registrar,
                _: &crate::platform::RegistrationContext,
            ) {
                api::register_contraption_use(r, ITEM, callback).unwrap();
                r.block_key("minecraft:lever");
            }
        }
    }

    #[test]
    fn contraption_item_use_hook_lists_actors_sets_deployer_filters_and_lands() {
        use crate::api::contraptions as api;
        use crate::glue::items::filters;
        use crate::glue::logistics::FILTER_SHOWN;
        use crate::glue::logistics::carried::FILTER;
        use crate::glue::persist;
        use crate::glue::processing::stacks;
        use crate::glue::trains::test_server::{DEPLOYER, STONE, TestServer, isolated_assembly};
        use crate::glue::world::{note_level, with_test_world};
        use crate::platform::{ModEntry, Tag};
        use create_engine::Block;
        use create_engine::deployer::Deployer;
        use use_probe::{Mode, Seen};

        isolated_assembly(
            "glue::contraptions::actors::tests::contraption_item_use_hook_lists_actors_sets_deployer_filters_and_lands",
            || {
                let (mut s, world) = TestServer::with_create_and_addon(
                    &[],
                    &[use_probe::ITEM],
                    Some(ModEntry::new("example", Box::new(use_probe::Addon))),
                );
                const PLAYER: u128 = 0x43;
                let deployer = s.state(DEPLOYER);
                let stone = s.state(STONE);
                let probe = s.stack(use_probe::ITEM, 1);
                let coal = s.stack("minecraft:coal", 1);
                let diamond = s.stack("minecraft:diamond", 1);
                s.join(PLAYER);
                let player = (&s as &dyn ServerHost).players().server_players()[0];
                with_test_world(world, || {
                    note_level(s.level().level, 0);
                    let key = [5, 63, 5];
                    let (a, b, rock) = ([0, 1, 0], [1, 1, 0], [2, 1, 0]);
                    let blocks = vec![
                        (a, super::super::num(deployer)),
                        (b, super::super::num(deployer)),
                        (rock, super::super::num(stone)),
                    ];
                    with_world(|w| {
                        w.dims[0].pistons.insert(
                            key,
                            create_engine::world::Moving {
                                anchor: key,
                                blocks: blocks.clone(),
                                offset: 0.0,
                                range: 2,
                                carried: Default::default(),
                                initial: 0,
                                facing: Some(Dir::East),
                                waiting: false,
                                limit: None,
                            },
                        )
                    });
                    let old_filter = filters::filter_of(&s, &diamond);
                    let old_tag = filters::filter_to_nbt(&s, &old_filter).unwrap();
                    let old_shown = Tag::String("minecraft:diamond".into());
                    HELD.with_borrow_mut(|m| {
                        m.insert(
                            home(0, key),
                            vec![
                                (
                                    a,
                                    BlockData {
                                        block: Some(Block::Deployer),
                                        deployer: Some(Deployer::default()),
                                        engine: Some(Compound::from([(
                                            FILTER.into(),
                                            old_tag.clone(),
                                        )])),
                                        own: Some(Compound::from([
                                            (FILTER.into(), old_tag.clone()),
                                            (FILTER_SHOWN.into(), old_shown.clone()),
                                        ])),
                                        ..BlockData::default()
                                    },
                                ),
                                (
                                    b,
                                    BlockData {
                                        block: Some(Block::Deployer),
                                        deployer: Some(Deployer::default()),
                                        ..BlockData::default()
                                    },
                                ),
                            ],
                        );
                    });
                    let new_filter = filters::filter_of(&s, &probe);
                    let new_tag = filters::filter_to_nbt(&s, &new_filter).unwrap();
                    s.standing = vec![(PLAYER, [5.0, 64.0, 7.0])];
                    s.sneaking = true;
                    s.act(PLAYER, Some(&probe));

                    // A callback returning false falls through to the deployer's own click.
                    use_probe::set_mode(Mode::FallThrough);
                    {
                        let mut lv = s.level();
                        click_moving_controls(&mut lv, player, Hand::Main, key, a, None);
                    }
                    let seen = use_probe::take_log();
                    assert_eq!(
                        seen,
                        [Seen {
                            sneaking: true,
                            stack: use_probe::ITEM.into(),
                            state: DEPLOYER.into(),
                            local: a,
                            actors: Vec::new(),
                            count: None,
                        }]
                    );
                    assert!(crate::glue::items::held(&s, player, Hand::Main).is_none());
                    assert_eq!(
                        with_held(0, key, a, |d| d
                            .deployer
                            .as_ref()
                            .and_then(|d| d.held.clone()))
                        .flatten(),
                        Some((use_probe::ITEM.to_owned(), 1))
                    );
                    let data = HELD.with_borrow(|m| m.get(&home(0, key)).unwrap()[0].1.clone());
                    assert_eq!(
                        data.engine.as_ref().unwrap().get(&FILTER.into()),
                        Some(&old_tag)
                    );
                    assert_eq!(
                        HELD.with_borrow(|m| m.get(&home(0, key)).unwrap()[1].1.engine.clone()),
                        None
                    );

                    for local in [a, b] {
                        with_held(0, key, local, |d| d.deployer = Some(Deployer::default()));
                    }
                    s.act(PLAYER, Some(&probe));
                    s.swings.clear();
                    persist::clear();
                    use_probe::set_mode(Mode::Apply);
                    {
                        let mut lv = s.level();
                        click_moving_controls(&mut lv, player, Hand::Main, key, a, None);
                    }
                    let seen = use_probe::take_log();
                    assert_eq!(
                        seen,
                        [Seen {
                            sneaking: true,
                            stack: use_probe::ITEM.into(),
                            state: DEPLOYER.into(),
                            local: a,
                            actors: vec![(a, DEPLOYER.into()), (b, DEPLOYER.into())],
                            count: Some(2),
                        }]
                    );
                    assert_eq!(s.swings, [(Hand::Main, true)]);
                    let hand = crate::glue::items::held(&s, player, Hand::Main).unwrap();
                    assert_eq!(stacks::id(&s, &hand), use_probe::ITEM);
                    assert_eq!(hand.count(), 1);
                    for local in [a, b] {
                        assert_eq!(
                            with_held(0, key, local, |d| d
                                .deployer
                                .as_ref()
                                .and_then(|d| d.held.clone()))
                            .flatten(),
                            None
                        );
                    }
                    let data = HELD.with_borrow(|m| m.get(&home(0, key)).unwrap().clone());
                    let at =
                        |local: [i32; 3]| data.iter().find(|(o, _)| *o == local).unwrap().1.clone();
                    for local in [a, b] {
                        let d = at(local);
                        assert_eq!(
                            d.engine.as_ref().unwrap().get(&FILTER.into()),
                            Some(&new_tag),
                            "{local:?}"
                        );
                        let own = d.own.as_ref().unwrap();
                        assert_eq!(own.get(&FILTER.into()), Some(&new_tag), "{local:?}");
                        assert_eq!(
                            own.get(&FILTER_SHOWN.into()),
                            Some(&Tag::String(use_probe::ITEM.into())),
                            "{local:?}"
                        );
                    }
                    assert!(persist::marked(0, key));
                    {
                        let lv = s.level();
                        let shown = shown_entities(&lv, key);
                        assert_eq!(
                            shown[&a].get(&FILTER_SHOWN.into()),
                            Some(&Tag::String(use_probe::ITEM.into()))
                        );
                    }
                    // A reference only works during its callback.
                    let stored = use_probe::last_ref().unwrap();
                    assert!(api::actors(&mut s, stored).is_none());
                    assert_eq!(
                        api::set_deployer_filters(&mut s, stored, &[a], Some(&probe)),
                        None
                    );

                    set_carried_storage(
                        0,
                        key,
                        vec![([0; 3], vec![Some(coal.clone()), Some(probe.clone())].into())],
                    );
                    {
                        let mut lv = s.level();
                        let taken = take_one(&mut lv, key, a).unwrap();
                        assert_eq!(stacks::id(&*lv.host, &taken), use_probe::ITEM);
                    }

                    // Clearing removes the old filter from both the engine and the block data.
                    s.act(PLAYER, Some(&probe));
                    use_probe::set_mode(Mode::Clear);
                    {
                        let mut lv = s.level();
                        click_moving_controls(&mut lv, player, Hand::Main, key, a, None);
                    }
                    let seen = use_probe::take_log();
                    assert_eq!(seen.len(), 1);
                    assert_eq!(seen[0].count, Some(2));
                    let data = HELD.with_borrow(|m| m.get(&home(0, key)).unwrap().clone());
                    for local in [a, b] {
                        let d = data.iter().find(|(o, _)| *o == local).unwrap().1.clone();
                        assert_eq!(
                            d.engine.as_ref().and_then(|e| e.get(&FILTER.into())),
                            None,
                            "{local:?}"
                        );
                        assert_eq!(
                            d.own.as_ref().and_then(|o| o.get(&FILTER.into())),
                            None,
                            "{local:?}"
                        );
                        assert_eq!(
                            d.own.as_ref().and_then(|o| o.get(&FILTER_SHOWN.into())),
                            None,
                            "{local:?}"
                        );
                    }
                    {
                        let mut lv = s.level();
                        let taken = take_one(&mut lv, key, a).unwrap();
                        assert_eq!(stacks::id(&*lv.host, &taken), "minecraft:coal");
                    }
                    // Put the filter back for a save/load and landing.
                    s.act(PLAYER, Some(&probe));
                    use_probe::set_mode(Mode::Apply);
                    {
                        let mut lv = s.level();
                        click_moving_controls(&mut lv, player, Hand::Main, key, a, None);
                    }
                    use_probe::take_log();
                    STORAGE.with_borrow_mut(|m| m.remove(&home(0, key)));

                    // The moving structure's save keeps the filter and shown id.
                    let saved = {
                        let lv = s.level();
                        storage_to_nbt(&lv, key)
                    }
                    .unwrap();
                    let other = [9, 63, 9];
                    {
                        let lv = s.level();
                        storage_from_nbt(&lv, other, Some(&saved));
                    }
                    let reloaded = HELD.with_borrow(|m| m.get(&home(0, other)).unwrap().clone());
                    for local in [a, b] {
                        let d = reloaded
                            .iter()
                            .find(|(o, _)| *o == local)
                            .unwrap()
                            .1
                            .clone();
                        assert_eq!(
                            d.engine.as_ref().unwrap().get(&FILTER.into()),
                            Some(&new_tag),
                            "{local:?}"
                        );
                        let own = d.own.as_ref().unwrap();
                        assert_eq!(own.get(&FILTER.into()), Some(&new_tag), "{local:?}");
                        assert_eq!(
                            own.get(&FILTER_SHOWN.into()),
                            Some(&Tag::String(use_probe::ITEM.into())),
                            "{local:?}"
                        );
                    }
                    HELD.with_borrow_mut(|m| m.remove(&home(0, other)));

                    // Landing puts it back into the deployers' filter slots and block data.
                    let dest = [20, 64, 20];
                    let place = |o: [i32; 3]| add(dest, o);
                    s.entity_block(DEPLOYER, crate::glue::kinetics::kind().unwrap());
                    {
                        let mut lv = s.level();
                        expect_back(&mut lv, key, place, |_| true);
                        let land = [
                            (place(a), super::super::num(deployer)),
                            (place(b), super::super::num(deployer)),
                            (place(rock), super::super::num(stone)),
                        ];
                        let written = super::super::put_back_blocks(&mut lv, &land);
                        assert!(written.contains(&place(a)));
                        assert!(written.contains(&place(b)));
                        release_storage(&mut lv, key, place, |p| written.contains(&p));
                    }
                    for local in [a, b] {
                        let at = place(local);
                        let filter = with_world(|w| w.dims[0].chute_filters.get(&at).cloned())
                            .flatten()
                            .unwrap();
                        assert_eq!(
                            filters::filter_to_nbt(&s, &filter),
                            Some(new_tag.clone()),
                            "{local:?}"
                        );
                        let data = s.entity_data.get(&at).unwrap();
                        assert_eq!(data.get(&FILTER.into()), Some(&new_tag), "{local:?}");
                        assert_eq!(
                            data.get(&FILTER_SHOWN.into()),
                            Some(&Tag::String(use_probe::ITEM.into())),
                            "{local:?}"
                        );
                    }

                    // A panicking callback is dropped: the first click falls through, the next
                    // does not ask it again.
                    s.act(PLAYER, Some(&probe));
                    s.swings.clear();
                    use_probe::set_mode(Mode::Panic);
                    for _ in 0..2 {
                        let mut lv = s.level();
                        click_moving_controls(&mut lv, player, Hand::Main, key, a, None);
                    }
                    let seen = use_probe::take_log();
                    assert_eq!(seen.len(), 1);
                    assert_eq!(seen[0].count, None);
                    assert!(s.swings.is_empty());
                });
            },
        );
    }

    /// A piston's structure of `blocks` at `key`, in reach of player 0x43, who holds the probe.
    fn probed(s: &mut crate::glue::trains::test_server::TestServer, blocks: &[([i32; 3], &str)]) {
        let probe = s.stack(use_probe::ITEM, 1);
        s.join(0x43);
        s.standing = vec![(0x43, [5.0, 64.0, 7.0])];
        s.act(0x43, Some(&probe));
        let blocks = blocks
            .iter()
            .map(|(o, name)| (*o, super::super::num(s.state(name))))
            .collect();
        with_world(|w| {
            w.dims[0].pistons.insert(
                [5, 63, 5],
                create_engine::world::Moving {
                    anchor: [5, 63, 5],
                    blocks,
                    offset: 0.0,
                    range: 2,
                    carried: Default::default(),
                    initial: 0,
                    facing: Some(Dir::East),
                    waiting: false,
                    limit: None,
                },
            )
        });
    }

    #[test]
    fn an_item_used_on_a_lever_leaves_its_sound_to_be_heard_once() {
        use super::super::draw::Press;
        use crate::glue::trains::test_server::{STONE, TestServer, isolated_assembly};
        use crate::glue::world::{note_level, with_test_world};
        use crate::platform::ModEntry;
        use use_probe::Mode;

        isolated_assembly(
            "glue::contraptions::actors::tests::an_item_used_on_a_lever_leaves_its_sound_to_be_heard_once",
            || {
                const OFF: &str = "minecraft:lever[powered=false]";
                const ON: &str = "minecraft:lever[powered=true]";
                let (mut s, world) = TestServer::with_create_and_addon(
                    &[(OFF, 0), (ON, 1)],
                    &[use_probe::ITEM],
                    Some(ModEntry::new("example", Box::new(use_probe::Addon))),
                );
                with_test_world(world, || {
                    note_level(s.level().level, 0);
                    let (key, lever, rock) = ([5, 63, 5], [0, 1, 0], [1, 1, 0]);
                    probed(&mut s, &[(lever, OFF), (rock, STONE)]);
                    let player = (&s as &dyn ServerHost).players().server_players()[0];
                    let unheard = Press {
                        hand: Hand::Main,
                        unheard: true,
                    };
                    let mut click = |mode, press: Press, local| {
                        use_probe::set_mode(mode);
                        s.sounds_except.clear();
                        click_moving_controls(&mut s.level(), player, press, key, local, None);
                        let on = s.state(ON);
                        let powered = with_world(|w| {
                            w.dims[0].pistons[&key].blocks[0].1 == super::super::num(on)
                        });
                        (
                            use_probe::take_log().len(),
                            powered.unwrap(),
                            s.sounds_except.clone(),
                        )
                    };
                    let fall = Mode::FallThrough;
                    assert_eq!(click(fall, unheard, rock), (1, false, vec![]));
                    assert_eq!(click(Mode::Clear, unheard, lever), (1, false, vec![]));
                    assert_eq!(click(fall, unheard, lever), (1, true, vec![None]));
                    // A client that played it itself is left out.
                    let heard = click(fall, Hand::Main.into(), lever);
                    assert_eq!(heard, (1, false, vec![Some(0x43)]));
                });
            },
        );
    }

    #[test]
    fn an_item_use_that_takes_the_structure_ends_the_click() {
        use crate::glue::processing::stacks;
        use crate::glue::trains::test_server::{DEPLOYER, TestServer, isolated_assembly};
        use crate::glue::world::{note_level, with_test_world};
        use crate::platform::ModEntry;
        use use_probe::Mode;

        isolated_assembly(
            "glue::contraptions::actors::tests::an_item_use_that_takes_the_structure_ends_the_click",
            || {
                let (mut s, world) = TestServer::with_create_and_addon(
                    &[],
                    &[use_probe::ITEM],
                    Some(ModEntry::new("example", Box::new(use_probe::Addon))),
                );
                with_test_world(world, || {
                    note_level(s.level().level, 0);
                    let (key, local) = ([5, 63, 5], [0, 1, 0]);
                    probed(&mut s, &[(local, DEPLOYER)]);
                    let player = (&s as &dyn ServerHost).players().server_players()[0];
                    HELD.with_borrow_mut(|m| {
                        let data = BlockData {
                            block: Some(Block::Deployer),
                            deployer: Some(Default::default()),
                            ..BlockData::default()
                        };
                        m.insert(home(0, key), vec![(local, data)])
                    });
                    let filter = || {
                        with_held(0, key, local, |d| {
                            let engine = d.engine.as_ref()?;
                            engine
                                .get(&crate::glue::logistics::carried::FILTER.into())
                                .cloned()
                        })
                        .flatten()
                    };
                    let mut click = |mode| {
                        use_probe::set_mode(mode);
                        let hand = Hand::Main;
                        click_moving_controls(&mut s.level(), player, hand, key, local, None);
                        use_probe::take_log().pop().unwrap().count
                    };
                    assert_eq!(click(Mode::Apply), Some(1));
                    assert!(filter().is_some());
                    assert_eq!(click(Mode::Empty), Some(1), "an empty stack clears");
                    assert_eq!(filter(), None);
                    assert_eq!(click(Mode::Gone), None);
                    let hand = crate::glue::items::held(&s, player, Hand::Main).unwrap();
                    assert_eq!(stacks::id(&s, &hand), use_probe::ITEM);
                });
            },
        );
    }

    /// Stacks by item and count, for [`a_riding_deployer_is_rid_of_what_its_filter_refuses`].
    type Counts = Vec<(String, u32)>;

    #[test]
    fn a_riding_deployer_is_rid_of_what_its_filter_refuses() {
        use crate::glue::processing::stacks;
        use crate::glue::trains::cargo_key;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::deployer::Mode;

        isolated_assembly(
            "glue::contraptions::actors::tests::a_riding_deployer_is_rid_of_what_its_filter_refuses",
            || {
                let (mut s, world) = TestServer::with_create(&[], &["minecraft:stick"]);
                with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    let local = [0, 1, 0];
                    let mut a = Actor::new(local, Kind::Deployer, Dir::East, -1);
                    a.position = Some([5.5, 70.5, 5.5]);
                    let coal = s.stack("minecraft:coal", 5);
                    let stick = s.stack("minecraft:stick", 3);
                    let counts = |s: &TestServer, l: &[ItemStack]| -> Counts {
                        l.iter().map(|i| (stacks::id(s, i), i.count())).collect()
                    };
                    let run = |s: &mut TestServer,
                               key: [i32; 3],
                               filter: Option<&ItemStack>,
                               storage: Option<Vec<Option<ItemStack>>>,
                               at: Option<[i32; 3]>| {
                        let mut d = create_engine::deployer::Deployer {
                            mode: Mode::Use,
                            breaking: at.is_none().then_some(([7, 70, 5], 0.5)),
                            ..Default::default()
                        };
                        crate::glue::processing::set_deployer_held(s, &mut d, Some(&coal));
                        let engine = filter.map(|f| {
                            let tag = filters::filter_to_nbt(s, &filters::filter_of(s, f));
                            Compound::from([(
                                crate::glue::logistics::carried::FILTER.into(),
                                tag.unwrap(),
                            )])
                        });
                        let data = BlockData {
                            block: Some(Block::Deployer),
                            deployer: Some(d),
                            engine,
                            ..BlockData::default()
                        };
                        HELD.with_borrow_mut(|m| m.insert(home(0, key), vec![(local, data)]));
                        STORAGE.with_borrow_mut(|m| m.remove(&home(0, key)));
                        if let Some(slots) = storage {
                            set_carried_storage(0, key, vec![([0; 3], slots.into())]);
                        }
                        s.dropped_stacks.clear();
                        deploy(&mut s.level(), key, &a, at);
                        let hand = with_held(0, key, local, |d| {
                            d.deployer.as_ref().and_then(|d| d.held.clone())
                        })
                        .flatten()
                        .map(|(i, n)| (i, u32::from(n)));
                        let kept = carried_storage(0, key).unwrap_or_default();
                        let kept: Vec<ItemStack> = kept
                            .iter()
                            .flat_map(|(_, s)| s.iter().flatten().cloned())
                            .collect();
                        let dropped = std::mem::take(&mut s.dropped_stacks);
                        (hand, counts(s, &kept), counts(s, &dropped))
                    };
                    let c = |n| ("minecraft:coal".to_owned(), n);
                    let st = |n| ("minecraft:stick".to_owned(), n);
                    let full = || Some(vec![Some(stick.clone())]);
                    let reached = Some([7, 70, 5]);
                    for key in [[5, 63, 5], cargo_key(3, 0)] {
                        let kept = (Some(c(5)), vec![], vec![]);
                        assert_eq!(run(&mut s, key, None, None, reached), kept, "no filter");
                        assert_eq!(
                            run(&mut s, key, Some(&coal), None, reached),
                            kept,
                            "it passes"
                        );
                        assert_eq!(
                            run(&mut s, key, Some(&stick), None, reached),
                            (None, vec![], vec![c(5)]),
                            "no storage"
                        );
                        assert_eq!(
                            run(
                                &mut s,
                                key,
                                Some(&stick),
                                full().map(|mut v| {
                                    v.push(None);
                                    v
                                }),
                                reached
                            ),
                            (None, vec![st(3), c(5)], vec![])
                        );
                        assert_eq!(
                            run(&mut s, key, Some(&stick), full(), reached),
                            (None, vec![st(3)], vec![c(5)]),
                            "full storage"
                        );
                        // At the block it breaks it takes nothing for its empty hand.
                        run(&mut s, key, Some(&stick), full(), None);
                        with_held(0, key, local, |d| {
                            d.deployer.as_mut().unwrap().breaking = Some(([7, 70, 5], 0.5));
                        });
                        deploy(&mut s.level(), key, &a, None);
                        let held = with_held(0, key, local, |d| {
                            d.deployer.as_ref().and_then(|d| d.held.clone())
                        });
                        assert_eq!(held.flatten(), None);
                    }
                });
            },
        );
    }

    /// Each hand of a clock is a structure of its own (`ClockworkContraption`): its actors have
    /// its tanks and its id, not the other's.
    #[test]
    fn an_addon_actor_on_a_clock_hand_has_only_that_hands_tanks() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        isolated_assembly(
            "glue::contraptions::actors::tests::an_addon_actor_on_a_clock_hand_has_only_that_hands_tanks",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[], |_| {});
                let key = [5, 64, 5];
                with_test_world(world, || {
                    let lv = s.level();
                    let mut tag = carried_empty_tank();
                    let Tag::List(l) = &mut tag else { panic!() };
                    let mut other = l[0].clone();
                    let Tag::Compound(c) = &mut other else {
                        panic!()
                    };
                    c.insert("pos".into(), Tag::IntArray(vec![3, 1, 0]));
                    l.push(other);
                    storage_from_nbt(&lv, key, Some(&tag));
                });
                let tanks = carried_tanks_at(0, key);
                assert_eq!(tanks.len(), 2);
                assert!(tanks.iter().all(|(o, t)| actor_reaches(*o, t)));
                let ids = [tanks[0].0, tanks[1].0].map(|o| {
                    on_hand([o].into(), || {
                        let own = tanks.iter().filter(|(o, t)| actor_reaches(*o, t));
                        assert_eq!(own.map(|t| t.0).collect::<Vec<_>>(), [o]);
                        contraption_id(0, key)
                    })
                });
                assert_ne!(ids[0], ids[1]);
                assert_eq!(contraption_id(0, key), contraption_id(0, key));
            },
        );
    }
}
