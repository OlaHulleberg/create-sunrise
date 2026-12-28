//! Addon mounted fluid storage and portable fluid interfaces (`create::api::trains::fluids`):
//! the blocks registered, their storage kinds and fluid filters, each portable fluid
//! interface block's pairing identity, and the saved `fluids` data carried with a mounted block.
//!
//! A mounted fluid block is a plain addon block holding fluid in its `FLUIDS` capability
//! (`Registrar::block_fluids`); while it rides a structure its tanks are read into mounted
//! storage while its own saved `fluids` list stays in the carried block-entity data. A
//! portable fluid interface is a block acting as Create's `create:portable_fluid_interface`
//! (`blocks::acts_as`), which pairs only with the same block id and reaches the storage kind
//! it was registered for.

use super::actors::{CarriedTank, MountedFluid};
use crate::api::trains::fluids::{
    FluidFilterFn, FluidInterfaceOptions, MountedFluidOptions, RegisterError,
};
use crate::glue::addon_calls::Role;
use crate::glue::names::Named as _;
use crate::glue::server::ServerLevel;
use crate::platform::{
    BlockState, Compound, FLUIDS, FluidResource, FluidStack, Host, ResourceHandler, Tag,
};
use create_engine::Block;
use create_engine::mounted_fluids::{DEFAULT_KIND, Interface, MountedTank};
use create_engine::tank::{Fluid, Tank};
use std::collections::BTreeMap;
use std::sync::RwLock;

struct Storage {
    filter: Option<FluidFilterFn>,
    kind: Option<String>,
    kind_id: u32,
}

struct InterfaceReg {
    identity: u32,
    kind: Option<String>,
    kind_id: u32,
}

#[derive(Default)]
struct Registry {
    storages: BTreeMap<String, Storage>,
    interfaces: BTreeMap<String, InterfaceReg>,
    /// Registered storage kinds by name, with ids above [`DEFAULT_KIND`].
    kinds: BTreeMap<String, u32>,
    next_interface: u32,
    next_kind: u32,
}

static REGISTRY: RwLock<Registry> = RwLock::new(Registry {
    storages: BTreeMap::new(),
    interfaces: BTreeMap::new(),
    kinds: BTreeMap::new(),
    next_interface: 1,
    next_kind: 1,
});

/// A game's registration starts anew: no mounted fluid storage, interface or kind is
/// registered yet.
pub(crate) fn reset() {
    let mut r = REGISTRY.write().unwrap_or_else(|e| e.into_inner());
    r.storages.clear();
    r.interfaces.clear();
    r.kinds.clear();
    r.next_interface = 1;
    r.next_kind = 1;
}

fn claim(block: &str) -> Result<(), RegisterError> {
    if !crate::api::is_id(block) {
        return Err(RegisterError::InvalidId {
            block: block.to_owned(),
        });
    }
    if block.starts_with("create:") || block.starts_with("minecraft:") {
        return Err(RegisterError::ReservedNamespace {
            block: block.to_owned(),
        });
    }
    Ok(())
}

fn claim_kind(kind: &str) -> Result<(), RegisterError> {
    if !crate::api::is_id(kind) {
        return Err(RegisterError::InvalidKind {
            kind: kind.to_owned(),
        });
    }
    if kind.starts_with("create:") || kind.starts_with("minecraft:") {
        return Err(RegisterError::ReservedKind {
            kind: kind.to_owned(),
        });
    }
    Ok(())
}

fn kind_id(r: &mut Registry, kind: Option<&str>) -> u32 {
    let Some(kind) = kind else {
        return DEFAULT_KIND;
    };
    if let Some(&id) = r.kinds.get(kind) {
        return id;
    }
    let id = r.next_kind.max(1);
    r.next_kind = id.wrapping_add(1).max(1);
    r.kinds.insert(kind.to_owned(), id);
    id
}

/// The id of a storage kind saved with a structure, registering a new id if the current game
/// no longer has its mod (its tanks stay unreadable and in raw data).
fn kind_id_for_load(kind: &str) -> u32 {
    let mut r = REGISTRY.write().unwrap_or_else(|e| e.into_inner());
    kind_id(&mut r, Some(kind))
}

/// Registers `block` as mounted fluid storage with `options`.
pub(crate) fn register_mounted_fluid(
    block: &str,
    options: MountedFluidOptions,
) -> Result<(), RegisterError> {
    claim(block)?;
    if let Some(kind) = &options.kind {
        claim_kind(kind)?;
    }
    let MountedFluidOptions { filter, kind } = options;
    let has_filter = filter.is_some();
    let mut r = REGISTRY.write().unwrap_or_else(|e| e.into_inner());
    if r.interfaces.contains_key(block) {
        return Err(RegisterError::ConflictingRole {
            block: block.to_owned(),
        });
    }
    if crate::glue::states::registered_alias(block).is_some() {
        return Err(RegisterError::ActsAsCreate {
            block: block.to_owned(),
        });
    }
    let kind_id = kind_id(&mut r, kind.as_deref());
    r.storages.insert(
        block.to_owned(),
        Storage {
            filter,
            kind,
            kind_id,
        },
    );
    drop(r);
    if has_filter {
        Role::FluidFilter.registered(block);
    }
    Ok(())
}

/// Registers `block` as a portable fluid interface with `options`.
pub(crate) fn register_fluid_interface(
    block: &str,
    options: FluidInterfaceOptions,
) -> Result<(), RegisterError> {
    claim(block)?;
    if let Some(kind) = &options.kind {
        claim_kind(kind)?;
    }
    let mut r = REGISTRY.write().unwrap_or_else(|e| e.into_inner());
    if r.storages.contains_key(block) {
        return Err(RegisterError::ConflictingRole {
            block: block.to_owned(),
        });
    }
    if crate::glue::states::registered_alias(block) != Some(Block::PortableFluidInterface) {
        return Err(RegisterError::NotPortableFluidInterface {
            block: block.to_owned(),
        });
    }
    let kind_id_value = kind_id(&mut r, options.kind.as_deref());
    if let Some(reg) = r.interfaces.get_mut(block) {
        reg.kind = options.kind;
        reg.kind_id = kind_id_value;
    } else {
        let identity = r.next_interface.max(1);
        r.next_interface = identity.wrapping_add(1).max(1);
        r.interfaces.insert(
            block.to_owned(),
            InterfaceReg {
                identity,
                kind: options.kind,
                kind_id: kind_id_value,
            },
        );
    }
    Ok(())
}

fn storage_kind(block: &str) -> Option<(Option<String>, u32)> {
    REGISTRY
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .storages
        .get(block)
        .map(|s| (s.kind.clone(), s.kind_id))
}

/// Whether `block` is registered mounted fluid storage, whether or not its filter was dropped.
pub(crate) fn is_mounted_fluid_name(block: &str) -> bool {
    REGISTRY
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .storages
        .contains_key(block)
}

/// Whether `block` is a registered portable fluid interface.
#[cfg(test)]
pub(crate) fn is_fluid_interface_name(block: &str) -> bool {
    REGISTRY
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .interfaces
        .contains_key(block)
}

fn interface_reg(block: &str) -> Option<(u32, u32)> {
    REGISTRY
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .interfaces
        .get(block)
        .map(|i| (i.identity, i.kind_id))
}

/// The pairing identity of the portable interface block `block`: nonzero for a registered
/// interface, 0 for Create's interface and blocks acting as it without a registration.
pub(crate) fn interface_identity_name(block: &str) -> u32 {
    interface_reg(block).map_or(0, |(identity, _)| identity)
}

/// The storage kind id a portable interface block reaches: [`DEFAULT_KIND`] for Create's own
/// interface and blocks acting as it without a registration.
pub(crate) fn interface_kind_name(block: &str) -> u32 {
    interface_reg(block).map_or(DEFAULT_KIND, |(_, kind)| kind)
}

/// The registered id of `state`'s block, or the name it acts as under `acts_as` when `host`
/// cannot name its key (the test fake inside a transaction).
fn state_block_name(host: &dyn Host, state: BlockState) -> String {
    let key = state.block();
    let name = key.name(host);
    if !name.is_empty() {
        return name;
    }
    crate::glue::states::alias_name(key).unwrap_or_default()
}

/// The pairing identity of `state`'s block.
pub(crate) fn interface_identity_state(host: &dyn Host, state: BlockState) -> u32 {
    interface_identity_name(&state_block_name(host, state))
}

/// The number of storage kind `kind` (None for Create's own), None for one no block has.
pub(crate) fn known_kind(kind: Option<&str>) -> Option<u32> {
    let Some(kind) = kind else {
        return Some(DEFAULT_KIND);
    };
    let r = REGISTRY.read().unwrap_or_else(|e| e.into_inner());
    r.kinds.get(kind).copied()
}

/// The storage kind id `state`'s portable interface reaches.
pub(crate) fn interface_kind_state(host: &dyn Host, state: BlockState) -> u32 {
    interface_kind_name(&state_block_name(host, state))
}

/// The interface `state` is, for kind `fluid` (its Create block's kind): Create's own and plain
/// aliases have identity 0 and [`DEFAULT_KIND`], a registered fluid interface its own id and
/// registered kind.
pub(crate) fn interface_of_state(host: &dyn Host, state: BlockState, fluid: bool) -> Interface {
    if !fluid {
        return Interface::ITEM;
    }
    let block = state_block_name(host, state);
    let (identity, kind) = interface_reg(&block).unwrap_or((0, DEFAULT_KIND));
    Interface::scoped(true, identity, kind)
}

/// Whether `state` is a registered mounted fluid storage block.
pub(crate) fn is_mounted_fluid_state(host: &dyn Host, state: BlockState) -> bool {
    is_mounted_fluid_name(&state_block_name(host, state))
}

/// Whether `fluid` has components (a potion's contents), which a standing mod block's `FLUIDS`
/// handler refuses and mounted addon storage refuses too.
fn stack_if_plain(host: &dyn Host, fluid: Fluid) -> Option<FluidStack> {
    let stack = crate::glue::fluids::handler::stack_of(host, fluid, 1)?;
    (!stack.has_components()).then_some(stack)
}

/// Whether registered storage block `block`'s filter lets `fluid` into its mounted tanks.
///
/// Fluids with components are refused before the optional filter is asked. The filter is
/// called through [`Role::FluidFilter`] so a panic drops that registration; a dropped filter
/// accepts no fluid.
pub(crate) fn accepts_fluid(host: &dyn Host, block: &str, fluid: Fluid) -> bool {
    let Some(stack) = stack_if_plain(host, fluid) else {
        return false;
    };
    let filter = {
        let r = REGISTRY.read().unwrap_or_else(|e| e.into_inner());
        let Some(storage) = r.storages.get(block) else {
            return false;
        };
        storage.filter
    };
    let Some(filter) = filter else {
        return true;
    };
    if Role::FluidFilter.dropped(block) {
        return false;
    }
    Role::FluidFilter.call(block, "accepts", || filter(host, &stack)) == Some(true)
}

/// Whether `entry`'s own filter accepts `fluid` into its tank. Create's own fluid tanks take
/// every fluid their handler accepts; registered storage asks its filter (and refuses fluids
/// with components).
pub(crate) fn accepts_tank(host: &dyn Host, entry: &CarriedTank, fluid: Fluid) -> bool {
    match entry {
        CarriedTank::Create(_) | CarriedTank::Creative(_) => true,
        CarriedTank::Addon { block, .. } => accepts_fluid(host, block, fluid),
    }
}

fn fluid_entry(fluid: &str, amount: u32) -> Tag {
    Tag::Compound(Compound::from([
        ("Fluid".into(), Tag::String(fluid.into())),
        (
            "Amount".into(),
            Tag::Int(amount.min(i32::MAX as u32) as i32),
        ),
    ]))
}

fn read_fluid_entry(tag: &Tag) -> Option<(String, u32)> {
    let Tag::Compound(c) = tag else {
        return None;
    };
    let Tag::String(fluid) = c.get(&"Fluid".into())? else {
        return None;
    };
    let amount = match c.get(&"Amount".into()) {
        Some(Tag::Int(n)) => (*n).max(0) as u32,
        _ => 0,
    };
    Some((fluid.to_string_lossy(), amount))
}

/// The `fluids` list in `data`, as entries per tank (an absent or malformed list is empty).
fn fluids_list(data: &Compound) -> Vec<Tag> {
    match data.get(&"fluids".into()) {
        Some(Tag::List(list)) => list.clone(),
        _ => Vec::new(),
    }
}

/// Updates `data`'s saved `fluids` list from the live mounted tanks: only entries whose fluid
/// or amount changed are written, and entries of opaque tanks are left untouched. A tank that
/// became empty gets a fresh empty entry; a tank that changed fluid gets a fresh entry for the
/// new fluid.
pub(crate) fn sync_fluids(data: &mut Compound, mounted: &MountedFluid) {
    let had_key = data
        .get(&"fluids".into())
        .is_some_and(|t| matches!(t, Tag::List(_)));
    let mut list = fluids_list(data);
    let mut changed = !had_key && !mounted.tanks.is_empty();
    while list.len() < mounted.tanks.len() {
        list.push(fluid_entry("minecraft:empty", 0));
        changed = true;
    }
    for (i, tank) in mounted.tanks.iter().enumerate() {
        if tank.opaque {
            continue;
        }
        let desired_fluid = tank.tank.fluid.map_or("minecraft:empty", |f| f.id());
        let desired_amount = tank.tank.amount.min(i32::MAX as u32) as i32;
        let current = list.get(i).and_then(|t| {
            let Tag::Compound(c) = t else {
                return None;
            };
            let Tag::String(fluid) = c.get(&"Fluid".into())? else {
                return None;
            };
            let amount = match c.get(&"Amount".into()) {
                Some(Tag::Int(n)) => Some(*n),
                _ => None,
            };
            Some((fluid.to_string_lossy(), amount))
        });
        match current {
            Some((fluid, Some(amount))) if fluid == desired_fluid => {
                if amount != desired_amount
                    && let Some(Tag::Compound(c)) = list.get_mut(i)
                {
                    c.insert("Amount".into(), Tag::Int(desired_amount));
                    changed = true;
                }
            }
            Some((fluid, None)) if fluid == desired_fluid => {
                if let Some(Tag::Compound(c)) = list.get_mut(i) {
                    c.insert("Amount".into(), Tag::Int(desired_amount));
                    changed = true;
                }
            }
            _ => {
                list[i] = fluid_entry(desired_fluid, desired_amount as u32);
                changed = true;
            }
        }
    }
    if changed {
        data.insert("fluids".into(), Tag::List(list));
    }
}

/// The engine's fluid for a capability resource, when it carries no components: a mod block's
/// standing tanks refuse component-carrying fluids, so mounted storage refuses and preserves
/// them too.
fn plain_fluid_of(host: &dyn Host, resource: &FluidResource) -> Option<Fluid> {
    let stack = resource.to_stack(1);
    (!stack.has_components())
        .then(|| crate::glue::fluids::handler::fluid_of(host, resource))
        .flatten()
}

/// Reads the registered mounted fluid storage at `pos` into mounted storage (`take_block_data`),
/// leaving and updating its saved `fluids` list in `data`: entries of tanks the engine can read
/// follow the capability, while entries it cannot map (a removed mod's fluid, a
/// potion without contents, a component-carrying fluid) are kept as they are. Returns `None` for
/// any other block or one whose capability reports no tanks.
pub(crate) fn take_mounted(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    data: &mut Compound,
) -> Option<MountedFluid> {
    let state = lv.block_state(pos)?;
    let block = state_block_name(&*lv.host, state);
    let (kind, kind_id) = storage_kind(&block)?;
    let level = lv.level;
    let host = &mut *lv.host;
    let cap = level.capability(host, &FLUIDS, pos, None)?;
    let count = cap.size(host);
    if count == 0 {
        return None;
    }
    let raw_entries = fluids_list(data);
    let mut tanks = Vec::with_capacity(count);
    for i in 0..count {
        let capacity = cap.capacity(host, i, None);
        let raw = cap.amount(host, i);
        let saved = raw_entries.get(i).and_then(read_fluid_entry);
        let saved_had_fluid = saved.as_ref().is_some_and(|(_, amount)| *amount > 0);
        let mapped = if raw > 0 {
            cap.resource(host, i)
                .and_then(|r| plain_fluid_of(&*host, &r))
        } else {
            None
        };
        let tank = if saved_had_fluid && (raw == 0 || mapped.is_none()) {
            // The capability does not expose or cannot map what the saved data holds (a
            // fluid whose mod is gone, a componentless potion): keep the
            // raw entry and hide the tank from mounted interfaces.
            MountedTank::opaque(capacity, kind_id)
        } else if raw == 0 {
            MountedTank {
                tank: Tank::default(),
                capacity,
                kind: kind_id,
                opaque: false,
                endless: false,
            }
        } else if let Some(fluid) = mapped {
            MountedTank {
                tank: Tank {
                    fluid: Some(fluid),
                    amount: raw,
                },
                capacity,
                kind: kind_id,
                opaque: false,
                endless: false,
            }
        } else {
            MountedTank::opaque(capacity, kind_id)
        };
        tanks.push(tank);
    }
    let mounted = MountedFluid { block, kind, tanks };
    sync_fluids(data, &mounted);
    Some(mounted)
}

/// A mounted tank saved as NBT under a held entry (`target`).
const MOUNTED_KEY: &str = "mounted";

/// Saves `mounted` under `MOUNTED_KEY` in `held` (its live tanks; raw block entity data,
/// including `fluids`, travels in the same held entry's `data`).
pub(crate) fn put_mounted_nbt(held: &mut Compound, mounted: &MountedFluid) {
    let mut c = Compound::new();
    c.insert("block".into(), Tag::String(mounted.block.as_str().into()));
    if let Some(kind) = &mounted.kind {
        c.insert("kind".into(), Tag::String(kind.as_str().into()));
    }
    let tanks: Vec<Tag> = mounted
        .tanks
        .iter()
        .map(|t| {
            let mut e = Compound::new();
            e.insert(
                "capacity".into(),
                Tag::Int(t.capacity.min(i32::MAX as u32) as i32),
            );
            e.insert("opaque".into(), Tag::Byte(t.opaque as i8));
            match t.tank.fluid {
                Some(f) => {
                    e.insert(
                        "fluid".into(),
                        crate::glue::logistics::names::saved_fluid(&f.key()),
                    );
                }
                None => {
                    e.insert("fluid".into(), Tag::String("minecraft:empty".into()));
                }
            }
            e.insert(
                "amount".into(),
                Tag::Int(t.tank.amount.min(i32::MAX as u32) as i32),
            );
            Tag::Compound(e)
        })
        .collect();
    c.insert("tanks".into(), Tag::List(tanks));
    held.insert(MOUNTED_KEY.into(), Tag::Compound(c));
}

/// What [`put_mounted_nbt`] saved in `held`, if any.
pub(crate) fn mounted_from_nbt(held: &Compound) -> Option<MountedFluid> {
    let Some(Tag::Compound(m)) = held.get(&MOUNTED_KEY.into()) else {
        return None;
    };
    let Some(Tag::String(block)) = m.get(&"block".into()) else {
        return None;
    };
    let block = block.to_string_lossy();
    if block.is_empty() {
        return None;
    }
    let kind = match m.get(&"kind".into()) {
        Some(Tag::String(kind)) if !kind.to_string_lossy().is_empty() => {
            Some(kind.to_string_lossy())
        }
        _ => None,
    };
    let kind_id = kind.as_deref().map_or(DEFAULT_KIND, kind_id_for_load);
    let mut tanks = Vec::new();
    if let Some(Tag::List(list)) = m.get(&"tanks".into()) {
        for t in list {
            let Tag::Compound(t) = t else { continue };
            let capacity = match t.get(&"capacity".into()) {
                Some(Tag::Int(n)) => (*n).max(0) as u32,
                _ => 0,
            };
            let opaque = matches!(t.get(&"opaque".into()), Some(Tag::Byte(b)) if *b != 0);
            if opaque {
                tanks.push(MountedTank::opaque(capacity, kind_id));
                continue;
            }
            let amount = match t.get(&"amount".into()) {
                Some(Tag::Int(n)) => (*n).max(0) as u32,
                _ => 0,
            };
            let fluid = crate::glue::logistics::names::read_fluid(t.get(&"fluid".into()))
                .and_then(|key| Fluid::of_key(&key));
            tanks.push(MountedTank {
                tank: Tank {
                    fluid: fluid.filter(|_| amount > 0),
                    amount: if fluid.is_some() { amount } else { 0 },
                },
                capacity,
                kind: kind_id,
                opaque: false,
                endless: false,
            });
        }
    }
    Some(MountedFluid { block, kind, tanks })
}

#[cfg(test)]
pub(in crate::glue) mod fixture {
    use crate::api::trains::fluids::{FluidInterfaceOptions, MountedFluidOptions};
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::platform::prelude::BlockStatesHost as _;
    use crate::platform::{
        BlockEntityTypeKey, Compound, FluidIdentity, FluidStack, ModEntry, ModFluidTanks,
        Registrar, RegistrationContext, Tag,
    };
    use create_engine::world::CreateWorld;
    use std::cell::Cell;

    pub(in crate::glue) const TANK: &str = "example:fuel_tank";
    pub(in crate::glue) const DEFAULT_TANK: &str = "example:tank";
    pub(in crate::glue) const TWO_TANK: &str = "example:two_tank";
    pub(in crate::glue) const FUEL_KIND: &str = "example:fuel";
    pub(crate) const IFACE: &str = "example:docking_port";
    pub(crate) const IFACE_NORTH: &str = "example:docking_port[facing=north,powered=false]";
    pub(crate) const IFACE_SOUTH: &str = "example:docking_port[facing=south,powered=false]";
    pub(crate) const IFACE2: &str = "example:docking_port_two";
    pub(crate) const IFACE2_NORTH: &str = "example:docking_port_two[facing=north,powered=false]";
    pub(crate) const IFACE2_SOUTH: &str = "example:docking_port_two[facing=south,powered=false]";
    pub(crate) const NOT_FLUID: &str = "example:not_fluid";
    pub(crate) const NOT_FLUID_NORTH: &str = "example:not_fluid[facing=north,powered=false]";
    pub(crate) const CREATE_PFI_NORTH: &str =
        "create:portable_fluid_interface[facing=north,powered=false]";
    pub(crate) const CREATE_PFI_SOUTH: &str =
        "create:portable_fluid_interface[facing=south,powered=false]";

    thread_local! {
        static TANK_KIND: Cell<Option<BlockEntityTypeKey>> = const { Cell::new(None) };
        static DEFAULT_TANK_KIND: Cell<Option<BlockEntityTypeKey>> = const { Cell::new(None) };
        static TWO_TANK_KIND: Cell<Option<BlockEntityTypeKey>> = const { Cell::new(None) };
        /// Filters a test switches: true for lava only.
        static LAVA_ONLY: Cell<bool> = const { Cell::new(true) };
        /// The filter panics.
        static PANIC: Cell<bool> = const { Cell::new(false) };
    }

    pub(in crate::glue) fn set_panic(panic: bool) {
        PANIC.with(|p| p.set(panic));
    }

    pub(crate) fn accepts_lava(host: &dyn crate::platform::Host, fluid: &FluidStack) -> bool {
        if PANIC.get() {
            panic!("filter boom");
        }
        if !LAVA_ONLY.get() {
            return true;
        }
        match &fluid.fluid {
            FluidIdentity::Resolved(key) => host.fluid_key("minecraft:lava") == Some(*key),
            _ => false,
        }
    }

    fn tank_declaration(capacities: &[i32]) -> ModFluidTanks {
        let mut tanks = ModFluidTanks::default();
        tanks.tanks.extend_from_slice(capacities);
        let all: Vec<usize> = (0..capacities.len()).collect();
        tanks.faces = std::array::from_fn(|_| all.clone());
        tanks.inputs = all.clone();
        tanks.outputs = all;
        tanks
    }

    pub(crate) struct Addon;

    #[crate::platform::__subscriptions]
    impl crate::platform::Hooks for Addon {
        fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
            let tank = r.block_key(TANK);
            let tank_kind = r
                .block_entity_type("example:fuel_tank")
                .blocks(&[TANK])
                .build();
            TANK_KIND.with(|k| k.set(Some(tank_kind)));
            r.block_fluids(&tank, tank_declaration(&[8_000]));
            let options = MountedFluidOptions::new()
                .with_filter(accepts_lava)
                .with_kind(FUEL_KIND);
            assert!(crate::api::trains::fluids::register_mounted_fluid(r, TANK, options).is_ok());

            let default_tank = r.block_key(DEFAULT_TANK);
            let default_kind = r
                .block_entity_type("example:tank")
                .blocks(&[DEFAULT_TANK])
                .build();
            DEFAULT_TANK_KIND.with(|k| k.set(Some(default_kind)));
            r.block_fluids(&default_tank, tank_declaration(&[8_000]));
            assert!(
                crate::api::trains::fluids::register_mounted_fluid(
                    r,
                    DEFAULT_TANK,
                    MountedFluidOptions::new(),
                )
                .is_ok()
            );

            let two_tank = r.block_key(TWO_TANK);
            let two_kind = r
                .block_entity_type("example:two_tank")
                .blocks(&[TWO_TANK])
                .build();
            TWO_TANK_KIND.with(|k| k.set(Some(two_kind)));
            r.block_fluids(&two_tank, tank_declaration(&[8_000, 8_000]));
            assert!(
                crate::api::trains::fluids::register_mounted_fluid(
                    r,
                    TWO_TANK,
                    MountedFluidOptions::new(),
                )
                .is_ok()
            );

            let iface = r.block_key(IFACE);
            let iface_kind = r
                .block_entity_type("example:docking_port")
                .blocks(&[IFACE])
                .build();
            assert!(
                crate::api::blocks::acts_as(
                    r,
                    IFACE,
                    &iface_kind,
                    "create:portable_fluid_interface",
                )
                .is_ok()
            );
            assert!(
                crate::api::trains::fluids::register_fluid_interface(
                    r,
                    IFACE,
                    FluidInterfaceOptions::new().with_kind(FUEL_KIND),
                )
                .is_ok()
            );
            let _ = iface;

            let _ = r.block_key(IFACE2);
            let iface2_kind = r
                .block_entity_type("example:docking_port_two")
                .blocks(&[IFACE2])
                .build();
            assert!(
                crate::api::blocks::acts_as(
                    r,
                    IFACE2,
                    &iface2_kind,
                    "create:portable_fluid_interface",
                )
                .is_ok()
            );
            assert!(
                crate::api::trains::fluids::register_fluid_interface(
                    r,
                    IFACE2,
                    FluidInterfaceOptions::new().with_kind(FUEL_KIND),
                )
                .is_ok()
            );

            let _ = r.block_key(NOT_FLUID);
            let not_fluid_kind = r
                .block_entity_type("example:not_fluid")
                .blocks(&[NOT_FLUID])
                .build();
            let _ = crate::api::blocks::acts_as(
                r,
                NOT_FLUID,
                &not_fluid_kind,
                "create:portable_storage_interface",
            );
        }
    }

    /// The block states a fixture server has besides the cart tests' own.
    pub(crate) fn extra_states() -> Vec<(&'static str, u16)> {
        vec![
            (TANK, 0),
            (DEFAULT_TANK, 0),
            (TWO_TANK, 0),
            (IFACE_NORTH, 0),
            (IFACE_SOUTH, 1),
            (IFACE2_NORTH, 0),
            (IFACE2_SOUTH, 1),
            (NOT_FLUID_NORTH, 0),
            (CREATE_PFI_SOUTH, 1),
        ]
    }

    pub(crate) fn resolve_fluids(s: &mut TestServer) {
        let mut ids: Vec<String> = [
            "minecraft:water",
            "minecraft:lava",
            "create:potion",
            "minecraft:empty",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        if let Err(unknown) = s
            .fake
            .registries
            .resolve_fluids(ids.iter().map(String::as_str))
        {
            ids.extend(unknown.into_iter().map(|e| e.id));
            s.fake
                .registries
                .resolve_fluids(ids.iter().map(String::as_str))
                .unwrap();
        }
        s.fluids = ids;
    }

    fn kind_of(block: &str) -> Option<BlockEntityTypeKey> {
        match block {
            TANK => TANK_KIND.with(|k| k.get()),
            DEFAULT_TANK => DEFAULT_TANK_KIND.with(|k| k.get()),
            TWO_TANK => TWO_TANK_KIND.with(|k| k.get()),
            _ => None,
        }
    }

    fn finish(mut s: TestServer, world: CreateWorld) -> (TestServer, CreateWorld) {
        LAVA_ONLY.with(|f| f.set(true));
        PANIC.with(|f| f.set(false));
        let tank = kind_of(TANK).expect("tank kind registered");
        let default = kind_of(DEFAULT_TANK).expect("default tank kind registered");
        let two = kind_of(TWO_TANK).expect("two tank kind registered");
        s.tank_block(TANK, tank, &[8_000]);
        s.tank_block(DEFAULT_TANK, default, &[8_000]);
        s.tank_block(TWO_TANK, two, &[8_000, 8_000]);
        resolve_fluids(&mut s);
        (s, world)
    }

    /// A test server with the mounted-fluid blocks and interfaces registered, the fluids
    /// resolved, and freshly written tanks given their declared capacities.
    pub(crate) fn server() -> (TestServer, CreateWorld) {
        let extra = extra_states();
        let (s, world) = TestServer::with_create_and_addon(
            &extra,
            &[],
            Some(ModEntry::new("example", Box::new(Addon))),
        );
        finish(s, world)
    }

    /// [`server`] with a fake minecart at `cart_positions`.
    pub(in crate::glue) fn cart_server(cart_positions: &[[f64; 3]]) -> (TestServer, CreateWorld) {
        let extra = extra_states();
        let (s, world) = TestServer::with_create_and_addon_carts(
            cart_positions,
            &extra,
            &[],
            Some(ModEntry::new("example", Box::new(Addon))),
        );
        finish(s, world)
    }

    fn stack_of(s: &TestServer, fluid: &str, amount: u32) -> Option<FluidStack> {
        let identity = s
            .fake
            .fluid_key(fluid)
            .map(FluidIdentity::Resolved)
            .or_else(|| FluidIdentity::of_name(fluid))?;
        Some(FluidStack {
            fluid: identity,
            amount,
            components: None,
        })
    }

    /// Puts a tank block at `pos` with `entries` (`Fluid`, `Amount`) saved in its block entity's
    /// `fluids` list and in its exposed `FLUIDS` tanks, whose capacities are `exposed`.
    pub(in crate::glue) fn place_tank_entries(
        s: &mut TestServer,
        pos: [i32; 3],
        block: &str,
        entries: &[(&str, u32)],
        exposed: &[u32],
    ) {
        s.place(pos, block);
        s.give_tanks(pos, exposed);
        let list: Vec<Tag> = entries
            .iter()
            .map(|(fluid, amount)| {
                Tag::Compound(Compound::from([
                    ("Fluid".into(), Tag::String((*fluid).into())),
                    ("Amount".into(), Tag::Int(*amount as i32)),
                ]))
            })
            .collect();
        let data = Compound::from([
            ("Custom".into(), Tag::Int(42)),
            ("fluids".into(), Tag::List(list)),
        ]);
        s.entity_data.insert(pos, data);
        s.set_entity_kind(pos, kind_of(block).expect("registered tank kind"));
        let held: Vec<Option<FluidStack>> = entries
            .iter()
            .map(|(fluid, amount)| (*amount > 0).then(|| stack_of(s, fluid, *amount)).flatten())
            .collect();
        let entity = s.fake.level.block_entity(pos);
        for (tank, held) in entity.tanks.iter_mut().zip(held) {
            tank.held = held;
        }
    }

    /// Puts a single-tank block at `pos` with `fluid` at `amount` in its tank.
    pub(in crate::glue) fn place_tank(
        s: &mut TestServer,
        pos: [i32; 3],
        fluid: Option<&str>,
        amount: u32,
    ) {
        place_tank_entries(
            s,
            pos,
            TANK,
            &[(fluid.unwrap_or("minecraft:empty"), amount)],
            &[8_000],
        );
    }

    /// Places an empty tank block at `pos` with a fresh block entity and data.
    pub(in crate::glue) fn place_empty_tank(s: &mut TestServer, pos: [i32; 3]) {
        place_empty(s, pos, TANK, &[8_000]);
    }

    /// Places an empty tank block at `pos` with the capacities its new entity reports.
    pub(in crate::glue) fn place_empty(
        s: &mut TestServer,
        pos: [i32; 3],
        block: &str,
        capacities: &[u32],
    ) {
        s.place(pos, block);
        s.give_tanks(pos, capacities);
        s.set_entity_kind(pos, kind_of(block).expect("registered tank kind"));
        s.entity_data.insert(pos, Compound::new());
    }

    /// A carried Create fluid tank (water) at offset 0 and an addon fuel tank (lava) at offset
    /// [1, 0, 0], in the form `storage_from_nbt` reads.
    pub(in crate::glue) fn mixed_carried(water: u32, lava: u32) -> Tag {
        use create_engine::tank::{Fluid, Multi, Tank};
        let mut entries = match crate::glue::contraptions::actors::saved_test_tank(Multi {
            tank: Tank {
                fluid: Some(Fluid::Water),
                amount: water,
            },
            ..Multi::default()
        }) {
            Tag::List(l) => l,
            _ => panic!(),
        };
        let mut held = Compound::new();
        let mut m = Compound::new();
        m.insert("block".into(), Tag::String(TANK.into()));
        m.insert("kind".into(), Tag::String(FUEL_KIND.into()));
        let mut t = Compound::new();
        t.insert("capacity".into(), Tag::Int(8_000));
        t.insert("opaque".into(), Tag::Byte(0));
        t.insert("fluid".into(), Tag::String("minecraft:lava".into()));
        t.insert("amount".into(), Tag::Int(lava as i32));
        m.insert("tanks".into(), Tag::List(vec![Tag::Compound(t)]));
        held.insert("mounted".into(), Tag::Compound(m));
        let mut data = Compound::new();
        data.insert("Custom".into(), Tag::Int(42));
        data.insert(
            "fluids".into(),
            Tag::List(vec![Tag::Compound(Compound::from([
                ("Fluid".into(), Tag::String("minecraft:lava".into())),
                ("Amount".into(), Tag::Int(lava as i32)),
            ]))]),
        );
        held.insert("data".into(), Tag::Compound(data));
        entries.push(Tag::Compound(Compound::from([
            ("pos".into(), Tag::IntArray(vec![1, 0, 0])),
            ("items".into(), Tag::List(Vec::new())),
            ("held".into(), Tag::Compound(held)),
        ])));
        Tag::List(entries)
    }

    pub(in crate::glue) fn with_server(
        test: &'static str,
        f: impl FnOnce(TestServer, CreateWorld),
    ) {
        isolated_assembly(test, || {
            let (s, world) = server();
            f(s, world);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::fixture;
    use super::*;
    use crate::glue::contraptions::actors as a;
    use crate::glue::trains::test_server::TestServer;
    use crate::glue::trains::test_server::isolated_assembly;
    use crate::platform::HostTransaction as _;
    use crate::platform::testing::FakeHost;

    const TANK: &str = "example:fuel_tank";
    const INTERFACE: &str = "example:docking_port";

    fn any(_: &dyn Host, _: &FluidStack) -> bool {
        true
    }

    fn tank_options() -> MountedFluidOptions {
        MountedFluidOptions::new().with_filter(any)
    }

    fn interface_options() -> FluidInterfaceOptions {
        FluidInterfaceOptions::new()
    }

    #[test]
    fn registration_validates_ids_roles_and_replaces() {
        // Other tests begin registrations, which clear this registry.
        isolated_assembly(
            "glue::contraptions::mounted_fluids::tests::registration_validates_ids_roles_and_replaces",
            || {
                reset();
                for bad in ["tank", ":tank", "Mod:tank", "a b:tank"] {
                    assert_eq!(
                        register_mounted_fluid(bad, tank_options()),
                        Err(RegisterError::InvalidId {
                            block: bad.to_owned()
                        })
                    );
                }
                for reserved in ["create:shaft", "minecraft:stone"] {
                    assert_eq!(
                        register_mounted_fluid(reserved, tank_options()),
                        Err(RegisterError::ReservedNamespace {
                            block: reserved.to_owned()
                        })
                    );
                }
                for bad_kind in ["fuel", ":fuel", "Mod:fuel", "a b:fuel"] {
                    assert_eq!(
                        register_mounted_fluid(
                            TANK,
                            MountedFluidOptions::new().with_kind(bad_kind)
                        ),
                        Err(RegisterError::InvalidKind {
                            kind: bad_kind.to_owned()
                        })
                    );
                }
                for reserved_kind in ["create:fuel", "minecraft:fuel"] {
                    assert_eq!(
                        register_mounted_fluid(
                            TANK,
                            MountedFluidOptions::new().with_kind(reserved_kind)
                        ),
                        Err(RegisterError::ReservedKind {
                            kind: reserved_kind.to_owned()
                        })
                    );
                    assert_eq!(
                        register_fluid_interface(
                            "example:docking_port",
                            FluidInterfaceOptions::new().with_kind(reserved_kind),
                        ),
                        Err(RegisterError::ReservedKind {
                            kind: reserved_kind.to_owned()
                        })
                    );
                }
                assert_eq!(register_mounted_fluid(TANK, tank_options()), Ok(()));
                assert!(is_mounted_fluid_name(TANK));
                assert!(!is_fluid_interface_name(TANK));
                // Registering again replaces the filter and kind and keeps the tank.
                assert_eq!(
                    register_mounted_fluid(
                        TANK,
                        MountedFluidOptions::new()
                            .with_filter(any)
                            .with_kind("example:fuel")
                    ),
                    Ok(())
                );
                assert_eq!(
                    storage_kind(TANK),
                    Some((
                        Some("example:fuel".to_owned()),
                        storage_kind(TANK).unwrap().1
                    ))
                );
                assert_eq!(
                    register_fluid_interface(TANK, interface_options()),
                    Err(RegisterError::ConflictingRole {
                        block: TANK.to_owned()
                    })
                );
                assert_eq!(
                    register_fluid_interface("example:stone", interface_options()),
                    Err(RegisterError::NotPortableFluidInterface {
                        block: "example:stone".to_owned()
                    })
                );
                reset();
                assert!(!is_mounted_fluid_name(TANK));
            },
        );
    }

    #[test]
    fn a_panicking_filter_is_dropped_and_accepts_no_fluid() {
        // Other tests begin registrations, which clear this registry.
        isolated_assembly(
            "glue::contraptions::mounted_fluids::tests::a_panicking_filter_is_dropped_and_accepts_no_fluid",
            || {
                fn boom(_: &dyn Host, _: &FluidStack) -> bool {
                    panic!("filter boom");
                }
                reset();
                register_mounted_fluid(TANK, MountedFluidOptions::new().with_filter(boom)).unwrap();
                let mut fake = FakeHost::new();
                fake.registries
                    .resolve_fluids(["minecraft:empty", "minecraft:water", "minecraft:lava"])
                    .unwrap();
                // A dropped registration still rides its tanks, but accepts nothing.
                assert!(is_mounted_fluid_name(TANK));
                assert!(!accepts_fluid(&fake, TANK, Fluid::Lava));
                assert!(Role::FluidFilter.dropped(TANK));
                // Registering again gives it a filter that answers again.
                register_mounted_fluid(TANK, MountedFluidOptions::new().with_filter(any)).unwrap();
                assert!(!Role::FluidFilter.dropped(TANK));
                assert!(accepts_fluid(&fake, TANK, Fluid::Lava));
                // Storage without a filter takes plain fluids and refuses component-carrying ones.
                reset();
                register_mounted_fluid(TANK, MountedFluidOptions::new()).unwrap();
                assert!(accepts_fluid(&fake, TANK, Fluid::Water));
                assert!(accepts_fluid(&fake, TANK, Fluid::Lava));
                let potion = Fluid::Potion(create_engine::tank::Potion::new(
                    create_engine::potion::Contents::of("minecraft:swiftness"),
                    create_engine::tank::Bottle::Regular,
                ));
                assert!(!accepts_fluid(&fake, TANK, potion));
                reset();
            },
        );
    }

    #[test]
    fn interface_identities_are_nonzero_and_distinct() {
        // Other tests begin registrations, which clear this registry.
        isolated_assembly(
            "glue::contraptions::mounted_fluids::tests::interface_identities_are_nonzero_and_distinct",
            || {
                reset();
                {
                    let mut r = REGISTRY.write().unwrap();
                    r.interfaces.insert(
                        INTERFACE.to_owned(),
                        InterfaceReg {
                            identity: 7,
                            kind: Some("example:fuel".to_owned()),
                            kind_id: 9,
                        },
                    );
                }
                assert_eq!(interface_identity_name(INTERFACE), 7);
                assert_eq!(interface_kind_name(INTERFACE), 9);
                assert_eq!(
                    interface_identity_name("create:portable_fluid_interface"),
                    0
                );
                assert_eq!(
                    interface_kind_name("create:portable_fluid_interface"),
                    DEFAULT_KIND
                );
                reset();
            },
        );
    }

    #[test]
    fn a_fuel_tank_mounts_rides_saves_and_lands_with_its_fluid() {
        use super::fixture::*;
        use crate::glue::contraptions::actors as a;
        use crate::glue::world::with_test_world;
        use crate::platform::Tag;
        use create_engine::tank::Fluid;

        with_server(
            "glue::contraptions::mounted_fluids::tests::a_fuel_tank_mounts_rides_saves_and_lands_with_its_fluid",
            |mut s, world| {
                with_test_world(world, || {
                    let origin = [5, 64, 5];
                    place_tank(&mut s, origin, Some("minecraft:water"), 3_000);
                    let state = crate::glue::contraptions::num(s.state(TANK));
                    let blocks = vec![([0, 0, 0], state)];
                    let key = [1, 2, 3];
                    let tag = {
                        let mut lv = s.level();
                        let (taken, failed) = a::carry_storage(&mut lv, key, origin, &blocks);
                        assert!(failed.is_empty() && taken.is_empty());
                        let carried = a::carried_tanks(0, key);
                        assert_eq!(carried.len(), 1);
                        let view = carried[0].mounted();
                        assert_eq!(view.tank.fluid, Some(Fluid::Water));
                        assert_eq!(view.tank.amount, 3_000);
                        assert_eq!(view.capacity, 8_000);
                        let fuel_kind = storage_kind(TANK).unwrap().1;
                        assert_eq!(view.kind, fuel_kind);
                        assert_ne!(fuel_kind, DEFAULT_KIND);
                        assert!(!view.opaque);
                        assert_eq!(carried[0].block(), Some(TANK));
                        a::storage_to_nbt(&lv, key)
                    };
                    assert!(tag.is_some());
                    assert!(a::carried_tanks(0, key).len() == 1);
                    // The block was taken: its fresh landing has no fluid until restored.
                    s.place(origin, "minecraft:air");
                    s.fake.level.remove_block_entity(origin);
                    s.entity_data.remove(&origin);
                    // A fuel tank is not part of Create's own mounted fluid storage.
                    assert!(a::storage_fluids(0, key).is_empty());
                    // Saved, read back, and shown to clients.
                    let other = [4, 5, 6];
                    let loaded = {
                        let lv = s.level();
                        a::storage_from_nbt(&lv, other, tag.as_ref());
                        a::shown_entities(&lv, other)
                            .get(&[0, 0, 0])
                            .cloned()
                            .expect("fuel tank shown")
                    };
                    assert_eq!(loaded.get(&"Custom".into()), Some(&Tag::Int(42)));
                    match loaded.get(&"fluids".into()) {
                        Some(Tag::List(list)) => match list.first() {
                            Some(Tag::Compound(c)) => {
                                assert_eq!(
                                    c.get(&"Fluid".into()),
                                    Some(&Tag::String("minecraft:water".into()))
                                );
                                assert_eq!(c.get(&"Amount".into()), Some(&Tag::Int(3_000)));
                            }
                            other => panic!("bad fluids: {other:?}"),
                        },
                        other => panic!("no fluids: {other:?}"),
                    }
                    // Landed where the fresh block stands: its capability has the fluid and its
                    // saved data kept the other field and the `fluids` list.
                    let dest = [8, 64, 8];
                    place_empty_tank(&mut s, dest);
                    {
                        let mut lv = s.level();
                        a::release_storage(
                            &mut lv,
                            other,
                            |o| [dest[0] + o[0], dest[1] + o[1], dest[2] + o[2]],
                            |_| true,
                        );
                        assert!(!a::has_test_held(0, other));
                    }
                    let tank = &s.fake.level.block_entity_at(dest).unwrap().tanks[0];
                    assert_eq!(tank.amount(), 3_000);
                    let data = s.entity_data.get(&dest).unwrap();
                    assert_eq!(data.get(&"Custom".into()), Some(&Tag::Int(42)));
                    match data.get(&"fluids".into()) {
                        Some(Tag::List(list)) => match list.first() {
                            Some(Tag::Compound(c)) => {
                                assert_eq!(
                                    c.get(&"Fluid".into()),
                                    Some(&Tag::String("minecraft:water".into()))
                                );
                                assert_eq!(c.get(&"Amount".into()), Some(&Tag::Int(3_000)));
                            }
                            other => panic!("bad landed fluids: {other:?}"),
                        },
                        other => panic!("no landed fluids: {other:?}"),
                    }
                });
            },
        );
    }

    #[test]
    fn a_fuel_interface_reaches_only_fuel_tanks_and_asks_its_filter() {
        use super::fixture::*;
        use crate::glue::contraptions::actors as a;
        use crate::glue::world::{with_test_world, with_world};
        use crate::platform::{FluidResource, Tag};
        use create_engine::psi::Stationary;
        use create_engine::tank::Fluid;

        with_server(
            "glue::contraptions::mounted_fluids::tests::a_fuel_interface_reaches_only_fuel_tanks_and_asks_its_filter",
            |mut s, world| {
                with_test_world(world, || {
                    let create_iface = [9, 64, 9];
                    let fuel_iface = [9, 64, 10];
                    s.place(create_iface, CREATE_PFI_NORTH);
                    s.place(fuel_iface, IFACE_NORTH);
                    let key = [3, 64, 3];
                    let loaded = {
                        let lv = s.level();
                        a::storage_from_nbt(&lv, key, Some(&mixed_carried(4_000, 1_000)));
                        true
                    };
                    assert!(loaded);
                    for pos in [create_iface, fuel_iface] {
                        let mut st = Stationary::default();
                        st.start_transferring_to(key, 1.0);
                        st.on_content_transferred();
                        with_world(|w| w.dims[0].psis.insert(pos, st));
                    }
                    {
                        let lv = s.level();
                        // Create's fluid interface reaches only Create's mounted fluid tank.
                        let all = a::pfi_tanks(&lv, create_iface).unwrap();
                        assert_eq!(all.len(), 1);
                        assert_eq!(all[0].capacity, 8_000);
                        assert_eq!(all[0].fluid, Some(Fluid::Water));
                        assert_eq!((all[0].amount, all[0].capacity), (4_000, 8_000));
                        // The registered fuel interface reaches only the fuel tank.
                        let fuel = a::pfi_tanks(&lv, fuel_iface).unwrap();
                        assert_eq!(fuel.len(), 1);
                        assert_eq!((fuel[0].fluid, fuel[0].amount), (Some(Fluid::Lava), 1_000));

                        // Filter: lava in, water refused; Create's interface reaches only its
                        // own tank and does not take lava into the fuel tank.
                        assert_eq!(a::pfi_fill(&lv, fuel_iface, Fluid::Water, 500), Some(0));
                        assert_eq!(
                            a::pfi_offer(&lv, fuel_iface, 500, None),
                            Some(Some((Fluid::Lava, 500)))
                        );
                        assert_eq!(
                            a::pfi_offer(&lv, fuel_iface, 500, Some(Fluid::Water)),
                            Some(None)
                        );
                        assert_eq!(
                            a::pfi_offer(&lv, create_iface, 500, None),
                            Some(Some((Fluid::Water, 500)))
                        );
                        assert_eq!(
                            a::pfi_offer(&lv, create_iface, 500, Some(Fluid::Lava)),
                            Some(None)
                        );
                        assert_eq!(a::pfi_fill(&lv, fuel_iface, Fluid::Lava, 500), Some(500));
                        assert_eq!(a::pfi_fill(&lv, create_iface, Fluid::Water, 500), Some(500));
                        assert_eq!(a::pfi_fill(&lv, create_iface, Fluid::Lava, 100), Some(0));
                        assert_eq!(a::pfi_drain(&lv, fuel_iface, 300, Fluid::Lava), 300);
                        assert_eq!(a::pfi_drain(&lv, fuel_iface, 100, Fluid::Water), 0);
                        assert_eq!(a::pfi_drain(&lv, create_iface, 100, Fluid::Water), 100);
                        assert_eq!(a::pfi_drain(&lv, create_iface, 100, Fluid::Lava), 0);
                        let tanks = a::carried_tanks(0, key);
                        assert_eq!(tanks[0].mounted().tank.amount, 4_400);
                        assert_eq!(tanks[1].mounted().tank.amount, 1_200);
                        // The shown carried data updates it for clients.
                        let shown = a::shown_entities(&lv, key);
                        match shown[&[1, 0, 0]].get(&"fluids".into()) {
                            Some(Tag::List(list)) => match list.first() {
                                Some(Tag::Compound(c)) => {
                                    assert_eq!(
                                        c.get(&"Fluid".into()),
                                        Some(&Tag::String("minecraft:lava".into()))
                                    );
                                    assert_eq!(c.get(&"Amount".into()), Some(&Tag::Int(1_200)));
                                }
                                other => panic!("bad shown fluids: {other:?}"),
                            },
                            other => panic!("no shown fluids: {other:?}"),
                        }
                    }
                    // The capability handler of the fixed fuel interface maps its visible tank
                    // 0 to the fuel tank, refuses water, and fills lava.
                    let level = s.level().level;
                    let h = crate::glue::contraptions::interface::fluids(level, 0, fuel_iface);
                    let c = crate::glue::contraptions::interface::fluids(level, 0, create_iface);
                    assert_eq!((h.size(&mut s), c.size(&mut s)), (1, 1));
                    let water = FluidResource::of(
                        &crate::glue::fluids::handler::stack_of(&s, Fluid::Water, 1).unwrap(),
                    );
                    let lava = FluidResource::of(
                        &crate::glue::fluids::handler::stack_of(&s, Fluid::Lava, 1).unwrap(),
                    );
                    // The fuel interface's filter accepts only lava; Create's own takes both.
                    assert!(!h.is_valid(&mut s, 0, &water));
                    assert!(h.is_valid(&mut s, 0, &lava));
                    assert!(c.is_valid(&mut s, 0, &water));
                    assert!(c.is_valid(&mut s, 0, &lava));
                    s.whole_transactions = true;
                    let _ = s.transaction(|host, tx| {
                        assert_eq!(h.insert_at(host, tx, 0, &water, 100).unwrap(), 0);
                        assert_eq!(h.insert_at(host, tx, 0, &lava, 200).unwrap(), 200);
                        assert_eq!(h.extract_at(host, tx, 0, &water, 50).unwrap(), 0);
                        assert_eq!(h.extract_at(host, tx, 0, &lava, 100).unwrap(), 100);
                        assert_eq!(c.insert_at(host, tx, 0, &water, 100).unwrap(), 100);
                        assert_eq!(c.insert_at(host, tx, 0, &lava, 100).unwrap(), 0);
                        assert_eq!(c.extract_at(host, tx, 0, &water, 200).unwrap(), 200);
                        assert_eq!(c.extract_at(host, tx, 0, &lava, 50).unwrap(), 0);
                        Ok::<(), ()>(())
                    });
                    let tanks = a::carried_tanks(0, key);
                    assert_eq!(tanks[0].mounted().tank.amount, 4_300);
                    assert_eq!(tanks[1].mounted().tank.amount, 1_300);
                });
            },
        );
    }

    #[test]
    fn a_moving_interface_pairs_only_with_its_own_block_identity() {
        use super::fixture::*;
        use crate::glue::contraptions::actors as a;
        use crate::glue::trains::test_server::TestServer;
        use crate::glue::world::with_test_world;
        use create_engine::actors::Kind;
        use create_engine::psi::Stationary;

        with_server(
            "glue::contraptions::mounted_fluids::tests::a_moving_interface_pairs_only_with_its_own_block_identity",
            |mut s, world| {
                with_test_world(world, || {
                    let state = |name: &str| s.state(name);
                    let fuel_actor_id = crate::glue::contraptions::num(state(IFACE_NORTH));
                    let create_actor_id = crate::glue::contraptions::num(state(CREATE_PFI_NORTH));
                    let fuel_identity = interface_identity_name(IFACE);
                    let fuel_kind = interface_kind_name(IFACE);
                    assert_ne!(fuel_identity, 0);
                    assert_ne!(fuel_kind, DEFAULT_KIND);
                    let blocks = vec![([0, 0, 0], fuel_actor_id)];
                    let carried = a::structure_actors(&s, &blocks, crate::glue::states::state);
                    assert_eq!(
                        carried.actors[0].kind,
                        Kind::Interface {
                            fluid: true,
                            identity: fuel_identity,
                            kind: fuel_kind,
                        }
                    );
                    let create_carried = a::structure_actors(
                        &s,
                        &[([0, 0, 0], create_actor_id)],
                        crate::glue::states::state,
                    );
                    assert_eq!(
                        create_carried.actors[0].kind,
                        Kind::Interface {
                            fluid: true,
                            identity: 0,
                            kind: DEFAULT_KIND,
                        }
                    );
                    let iface2_actor_id = crate::glue::contraptions::num(s.state(IFACE2_NORTH));
                    let iface2_carried = a::structure_actors(
                        &s,
                        &[([0, 0, 0], iface2_actor_id)],
                        crate::glue::states::state,
                    );
                    assert_eq!(
                        iface2_carried.actors[0].kind,
                        Kind::Interface {
                            fluid: true,
                            identity: interface_identity_name(IFACE2),
                            kind: interface_kind_name(IFACE2),
                        }
                    );

                    fn moving(
                        s: &mut TestServer,
                        key: [i32; 3],
                        carried: &mut create_engine::actors::Carried,
                    ) -> bool {
                        let mut lv = s.level();
                        a::tick_actors(&mut lv, key, carried, [10.0, 64.0, 12.0])
                    }
                    let key = [7, 8, 9];
                    // Moving north at x=10, z=10: looks at [10, 64, 10] and [10, 64, 9].
                    let ahead = [10, 64, 9];
                    // Stationary addon fuel interface facing south pairs with the fuel actor.
                    s.place(ahead, IFACE_SOUTH);
                    crate::glue::world::with_world(|w| {
                        w.dims[0].psis.insert(ahead, Stationary::default())
                    });
                    let mut fuel = carried.clone();
                    assert!(!moving(&mut s, key, &mut fuel));
                    assert!(!moving(&mut s, key, &mut fuel));
                    crate::glue::world::with_world(|w| {
                        assert_eq!(
                            w.dims[0].psis[&ahead].connected,
                            Some(key),
                            "fuel interface pairs with its own block"
                        );
                        w.dims[0].psis.insert(ahead, Stationary::default());
                    });
                    // It does not pair with Create's fluid interface.
                    s.place(ahead, CREATE_PFI_SOUTH);
                    let mut fuel = carried.clone();
                    assert!(!moving(&mut s, key, &mut fuel));
                    assert!(!moving(&mut s, key, &mut fuel));
                    crate::glue::world::with_world(|w| {
                        assert_eq!(w.dims[0].psis[&ahead].connected, None);
                        assert_eq!(fuel.actors[0].interface.working, None);
                    });
                    // Create's fluid interface pairs with Create's own, not the fuel one.
                    s.place(ahead, IFACE_SOUTH);
                    crate::glue::world::with_world(|w| {
                        w.dims[0].psis.insert(ahead, Stationary::default())
                    });
                    let mut create = create_carried.clone();
                    assert!(!moving(&mut s, key, &mut create));
                    assert!(!moving(&mut s, key, &mut create));
                    crate::glue::world::with_world(|w| {
                        assert_eq!(w.dims[0].psis[&ahead].connected, None);
                        w.dims[0].psis.insert(ahead, Stationary::default());
                    });
                    s.place(ahead, CREATE_PFI_SOUTH);
                    let mut create = create_carried.clone();
                    assert!(!moving(&mut s, key, &mut create));
                    assert!(!moving(&mut s, key, &mut create));
                    crate::glue::world::with_world(|w| {
                        assert_eq!(w.dims[0].psis[&ahead].connected, Some(key));
                    });
                    // Two registered fuel interfaces pair only with their own block id.
                    s.place(ahead, IFACE_SOUTH);
                    crate::glue::world::with_world(|w| {
                        w.dims[0].psis.insert(ahead, Stationary::default())
                    });
                    let mut second = iface2_carried.clone();
                    assert!(!moving(&mut s, key, &mut second));
                    assert!(!moving(&mut s, key, &mut second));
                    crate::glue::world::with_world(|w| {
                        assert_eq!(w.dims[0].psis[&ahead].connected, None);
                        w.dims[0].psis.insert(ahead, Stationary::default());
                    });
                    s.place(ahead, IFACE2_SOUTH);
                    let mut first = carried.clone();
                    assert!(!moving(&mut s, key, &mut first));
                    assert!(!moving(&mut s, key, &mut first));
                    crate::glue::world::with_world(|w| {
                        assert_eq!(w.dims[0].psis[&ahead].connected, None);
                        w.dims[0].psis.insert(ahead, Stationary::default());
                    });
                    let mut second = iface2_carried.clone();
                    assert!(!moving(&mut s, key, &mut second));
                    assert!(!moving(&mut s, key, &mut second));
                    crate::glue::world::with_world(|w| {
                        assert_eq!(w.dims[0].psis[&ahead].connected, Some(key));
                    });
                });
            },
        );
    }

    #[test]
    fn registration_with_real_aliases_validates_roles() {
        use super::fixture::*;

        with_server(
            "glue::contraptions::mounted_fluids::tests::registration_with_real_aliases_validates_roles",
            |s, _world| {
                // A block registered as a fluid interface cannot also be mounted storage; one
                // acting as a Create block cannot be mounted storage at all.
                assert_eq!(
                    register_mounted_fluid(IFACE, tank_options()),
                    Err(RegisterError::ConflictingRole {
                        block: IFACE.to_owned()
                    })
                );
                assert_eq!(
                    register_mounted_fluid(NOT_FLUID, tank_options()),
                    Err(RegisterError::ActsAsCreate {
                        block: NOT_FLUID.to_owned()
                    })
                );
                // A portable fluid interface must already act as Create's fluid interface.
                assert_eq!(
                    register_fluid_interface(NOT_FLUID, interface_options()),
                    Err(RegisterError::NotPortableFluidInterface {
                        block: NOT_FLUID.to_owned()
                    })
                );
                assert_eq!(
                    register_fluid_interface("example:unknown", interface_options()),
                    Err(RegisterError::NotPortableFluidInterface {
                        block: "example:unknown".to_owned()
                    })
                );
                // Registering the same interface again keeps its identity; another kind
                // changes what it reaches while keeping that identity.
                let id = interface_identity_name(IFACE);
                let kind = interface_kind_name(IFACE);
                assert_ne!(id, 0);
                assert_ne!(kind, DEFAULT_KIND);
                assert_ne!(interface_identity_name(IFACE2), 0);
                assert_ne!(interface_identity_name(IFACE2), id);
                assert_eq!(
                    register_fluid_interface(
                        IFACE,
                        FluidInterfaceOptions::new().with_kind(FUEL_KIND)
                    ),
                    Ok(())
                );
                assert_eq!(interface_identity_name(IFACE), id);
                assert_eq!(interface_kind_name(IFACE), kind);
                assert_eq!(interface_identity_state(&s, s.state(IFACE_NORTH)), id);
                assert_eq!(
                    register_fluid_interface(
                        IFACE,
                        FluidInterfaceOptions::new().with_kind("example:other")
                    ),
                    Ok(())
                );
                let other_kind = interface_kind_name(IFACE);
                assert_ne!(other_kind, kind);
                assert_ne!(other_kind, DEFAULT_KIND);
                assert_eq!(interface_identity_name(IFACE), id);
                assert_eq!(
                    register_fluid_interface(
                        IFACE,
                        FluidInterfaceOptions::new().with_kind(FUEL_KIND)
                    ),
                    Ok(())
                );
                assert_eq!(interface_kind_name(IFACE), kind);
                assert_eq!(interface_identity_name(NOT_FLUID), 0);
                // A block can have only one role, and re-registering storage replaces its
                // options.
                let fuel_kind_id = storage_kind(TANK).unwrap().1;
                assert_eq!(
                    register_mounted_fluid(
                        TANK,
                        MountedFluidOptions::new()
                            .with_filter(any)
                            .with_kind("example:other")
                    ),
                    Ok(())
                );
                assert_ne!(storage_kind(TANK).unwrap().1, fuel_kind_id);
                assert_eq!(
                    register_mounted_fluid(
                        TANK,
                        MountedFluidOptions::new()
                            .with_filter(any)
                            .with_kind(FUEL_KIND)
                    ),
                    Ok(())
                );
                assert_eq!(storage_kind(TANK).unwrap().1, fuel_kind_id);
                assert_eq!(
                    register_fluid_interface(TANK, interface_options()),
                    Err(RegisterError::ConflictingRole {
                        block: TANK.to_owned()
                    })
                );
                assert_eq!(
                    register_mounted_fluid(IFACE2, tank_options()),
                    Err(RegisterError::ConflictingRole {
                        block: IFACE2.to_owned()
                    })
                );
            },
        );
    }

    #[test]
    fn a_refused_fuel_tank_keeps_its_fluid_when_left_standing() {
        use super::fixture::*;
        use crate::glue::contraptions::actors as a;
        use crate::glue::world::with_test_world;
        use crate::platform::Tag;
        use std::collections::HashSet;

        with_server(
            "glue::contraptions::mounted_fluids::tests::a_refused_fuel_tank_keeps_its_fluid_when_left_standing",
            |mut s, world| {
                with_test_world(world, || {
                    let origin = [5, 64, 5];
                    place_tank(&mut s, origin, Some("minecraft:water"), 3_000);
                    let state = crate::glue::contraptions::num(s.state(TANK));
                    let blocks = vec![([0, 0, 0], state)];
                    let key = [1, 2, 3];
                    let (taken, failed) = {
                        let mut lv = s.level();
                        a::carry_storage(&mut lv, key, origin, &blocks)
                    };
                    assert!(failed.is_empty());
                    // The standing block lost its capability contents when its data was taken.
                    s.fake.level.block_entity(origin).tanks[0].held = None;
                    assert_eq!(a::carried_tanks(0, key).len(), 1);
                    let refused = HashSet::from([origin]);
                    {
                        let mut lv = s.level();
                        a::return_refused_cargo(&mut lv, key, origin, &[], &taken, &refused);
                    }
                    assert!(a::carried_tanks(0, key).is_empty());
                    let tank = &s.fake.level.block_entity(origin).tanks[0];
                    assert_eq!(tank.amount(), 3_000);
                    let data = s.entity_data.get(&origin).unwrap();
                    assert_eq!(data.get(&"Custom".into()), Some(&Tag::Int(42)));
                    match data.get(&"fluids".into()) {
                        Some(Tag::List(list)) => match list.first() {
                            Some(Tag::Compound(c)) => {
                                assert_eq!(
                                    c.get(&"Fluid".into()),
                                    Some(&Tag::String("minecraft:water".into()))
                                );
                                assert_eq!(c.get(&"Amount".into()), Some(&Tag::Int(3_000)));
                            }
                            other => panic!("bad kept fluids: {other:?}"),
                        },
                        other => panic!("no kept fluids: {other:?}"),
                    }
                });
            },
        );
    }

    #[test]
    fn an_aborted_fuel_transfer_restores_the_tank() {
        use super::fixture::*;
        use crate::glue::contraptions::actors as a;
        use crate::glue::contraptions::interface;
        use crate::glue::world::{with_test_world, with_world};
        use crate::platform::FluidResource;
        use create_engine::psi::Stationary;
        use create_engine::tank::Fluid;

        with_server(
            "glue::contraptions::mounted_fluids::tests::an_aborted_fuel_transfer_restores_the_tank",
            |mut s, world| {
                with_test_world(world, || {
                    let key = [3, 64, 3];
                    let iface = [9, 64, 10];
                    s.place(iface, IFACE_NORTH);
                    {
                        let lv = s.level();
                        a::storage_from_nbt(&lv, key, Some(&mixed_carried(4_000, 1_000)));
                    }
                    let mut st = Stationary::default();
                    st.start_transferring_to(key, 1.0);
                    st.on_content_transferred();
                    with_world(|w| w.dims[0].psis.insert(iface, st));
                    let level = s.level().level;
                    let h = interface::fluids(level, 0, iface);
                    let lava = FluidResource::of(
                        &crate::glue::fluids::handler::stack_of(&s, Fluid::Lava, 1).unwrap(),
                    );
                    s.whole_transactions = true;
                    for keep in [false, true] {
                        let before = a::carried_tanks(0, key);
                        let _ = s.transaction(|host, tx| {
                            assert_eq!(h.insert_at(host, tx, 0, &lava, 200).unwrap(), 200);
                            assert_eq!(h.extract_at(host, tx, 0, &lava, 50).unwrap(), 50);
                            if keep { Ok(()) } else { Err(()) }
                        });
                        let after = a::carried_tanks(0, key);
                        if keep {
                            assert_eq!(after[0].mounted().tank.amount, 4_000);
                            assert_eq!(after[1].mounted().tank.amount, 1_150);
                        } else {
                            assert_eq!(after, before);
                        }
                    }
                });
            },
        );
    }

    #[test]
    fn a_panicking_fuel_filter_drops_the_filter_but_drains_stay() {
        use super::fixture::*;
        use crate::glue::contraptions::actors as a;
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::psi::Stationary;
        use create_engine::tank::Fluid;

        with_server(
            "glue::contraptions::mounted_fluids::tests::a_panicking_fuel_filter_drops_the_filter_but_drains_stay",
            |mut s, world| {
                with_test_world(world, || {
                    let key = [3, 64, 3];
                    let iface = [9, 64, 10];
                    s.place(iface, IFACE_NORTH);
                    {
                        let lv = s.level();
                        a::storage_from_nbt(&lv, key, Some(&mixed_carried(1_000, 1_000)));
                    }
                    let mut st = Stationary::default();
                    st.start_transferring_to(key, 1.0);
                    st.on_content_transferred();
                    with_world(|w| w.dims[0].psis.insert(iface, st));
                    set_panic(true);
                    {
                        let lv = s.level();
                        assert_eq!(
                            a::pfi_fill_action(&lv, iface, Fluid::Lava, 100, true),
                            Some(0)
                        );
                    }
                    assert!(Role::FluidFilter.dropped(TANK));
                    assert!(is_mounted_fluid_name(TANK));
                    {
                        let lv = s.level();
                        assert_eq!(a::pfi_drain(&lv, iface, 300, Fluid::Lava), 300);
                    }
                    let tanks = a::carried_tanks(0, key);
                    assert_eq!(tanks[1].mounted().tank.amount, 700);
                    {
                        let lv = s.level();
                        assert_eq!(
                            a::pfi_fill_action(&lv, iface, Fluid::Lava, 100, true),
                            Some(0)
                        );
                    }
                });
            },
        );
    }

    #[test]
    fn a_fuel_interface_on_a_train_pairs_by_block_and_only_moves_slow_enough() {
        use super::fixture::*;
        use crate::glue::trains::tick_interfaces;
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::kinetics::{Axis, Dir};
        use create_engine::network::Place;
        use create_engine::psi::{REACH, Stationary};
        use create_engine::track::TrackShape;
        use create_engine::trains::{Train, TrainOnTrack};

        with_server(
            "glue::contraptions::mounted_fluids::tests::a_fuel_interface_on_a_train_pairs_by_block_and_only_moves_slow_enough",
            |mut s, world| {
                with_test_world(world, || {
                    let iface = crate::glue::contraptions::num(s.state(IFACE_SOUTH));
                    let (id, centre, facing) = with_world(|w| {
                        for x in -5..=5 {
                            w.railway.set_track(
                                Place {
                                    dim: 0,
                                    pos: [x, 64, 0],
                                },
                                TrackShape::Xo,
                            );
                        }
                        w.ensure_railway();
                        let train = Train::on_bogeys(
                            &w.railway.net,
                            &[Place {
                                dim: 0,
                                pos: [0, 64, 0],
                            }],
                            [1.0, 0.0, 0.0],
                        )
                        .expect("the train is on the track");
                        let id = w.railway.next_id();
                        let mut on = TrainOnTrack::new(id, train);
                        on.train.speed = 0.1;
                        on.cars = vec![vec![([0, 0, 0], iface)]];
                        let (pivot, front) = on
                            .train
                            .level_pose(&w.railway.net.graph, 0, 0, on.heading)
                            .unwrap();
                        let (yaw, _) = create_engine::trains::yaw_pitch(front, on.heading);
                        let quarter = ((yaw / 90.0).round() as i32 * 90).rem_euclid(360);
                        let turned = create_engine::contraption::rotate(
                            Dir::South.offset(),
                            quarter,
                            Axis::Y,
                        );
                        let facing = Dir::ALL.into_iter().find(|d| d.offset() == turned).unwrap();
                        let centre = [
                            pivot[0].floor() + 0.5,
                            (pivot[1] + 1.0).round() + 0.5,
                            pivot[2].floor() + 0.5,
                        ];
                        w.railway.trains.push(on);
                        (id, centre, facing)
                    })
                    .unwrap();
                    let key = crate::glue::trains::cargo_key(id, 0);
                    let f = facing.offset();
                    let p = std::array::from_fn(|a| {
                        (centre[a] + f64::from(f[a]) * REACH).floor() as i32
                    });
                    let opposite = match facing {
                        Dir::North => Dir::South,
                        Dir::South => Dir::North,
                        Dir::East => Dir::West,
                        Dir::West => Dir::East,
                        _ => unreachable!(),
                    };
                    let stationary_state = if opposite == Dir::North {
                        CREATE_PFI_NORTH
                    } else {
                        CREATE_PFI_SOUTH
                    };
                    // A Create interface does not pair with the addon fuel interface.
                    s.place(p, stationary_state);
                    with_world(|w| w.dims[0].psis.insert(p, Stationary::default()));
                    {
                        let mut lv = s.level();
                        tick_interfaces(&mut lv);
                    }
                    assert_eq!(with_world(|w| w.dims[0].psis[&p].connected).unwrap(), None);
                    // The same addon block facing back pairs while moving at or below 0.25.
                    let stationary_addon = if opposite == Dir::North {
                        IFACE_NORTH
                    } else {
                        IFACE_SOUTH
                    };
                    s.place(p, stationary_addon);
                    for (speed, connects) in [(0.1, true), (0.25, true), (0.3, false)] {
                        with_world(|w| {
                            w.railway.trains[0].train.speed = speed;
                            w.dims[0].psis.insert(p, Stationary::default());
                        });
                        {
                            let mut lv = s.level();
                            tick_interfaces(&mut lv);
                        }
                        let connected = with_world(|w| w.dims[0].psis[&p].connected).unwrap();
                        if connects {
                            assert_eq!(connected, Some(key), "speed {speed}");
                        } else {
                            assert_eq!(connected, None, "speed {speed}");
                        }
                    }
                });
            },
        );
    }

    #[test]
    fn a_fuel_interface_reads_redstone_and_lets_go_of_its_contraption() {
        use super::fixture::*;
        use crate::glue::contraptions::actors as a;
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::psi::Stationary;

        with_server(
            "glue::contraptions::mounted_fluids::tests::a_fuel_interface_reads_redstone_and_lets_go_of_its_contraption",
            |mut s, world| {
                with_test_world(world, || {
                    let pos = [9, 64, 9];
                    let key = [1, 2, 3];
                    s.place(pos, IFACE_NORTH);
                    let mut st = Stationary::default();
                    st.start_transferring_to(key, 1.0);
                    with_world(|w| {
                        w.dims[0].psis.insert(pos, st);
                        w.dims[0].psi_checks.push(pos);
                    });
                    {
                        let mut lv = s.level();
                        a::tick_mounted(&mut lv);
                    }
                    let now = with_world(|w| w.dims[0].psis[&pos]).unwrap();
                    assert_eq!((now.powered, now.connected), (false, Some(key)));
                    s.signals.insert(pos);
                    with_world(|w| w.dims[0].psi_checks.push(pos));
                    {
                        let mut lv = s.level();
                        a::tick_mounted(&mut lv);
                    }
                    let now = with_world(|w| w.dims[0].psis[&pos]).unwrap();
                    assert_eq!((now.powered, now.connected), (true, None));
                    s.signals.remove(&pos);
                    with_world(|w| w.dims[0].psi_checks.push(pos));
                    {
                        let mut lv = s.level();
                        a::tick_mounted(&mut lv);
                    }
                    let now = with_world(|w| w.dims[0].psis[&pos]).unwrap();
                    assert_eq!((now.powered, now.connected), (false, None));
                });
            },
        );
    }

    fn raw_fluids(data: &Compound) -> Vec<(String, u32)> {
        let Some(Tag::List(list)) = data.get(&"fluids".into()) else {
            panic!("no fluids list in {data:?}");
        };
        list.iter()
            .map(|tag| {
                let Tag::Compound(c) = tag else {
                    panic!("a tank entry is no compound: {tag:?}");
                };
                let Some(Tag::String(fluid)) = c.get(&"Fluid".into()) else {
                    panic!("no Fluid in {c:?}");
                };
                let Some(Tag::Int(amount)) = c.get(&"Amount".into()) else {
                    panic!("no Amount in {c:?}");
                };
                (fluid.to_string_lossy(), *amount as u32)
            })
            .collect()
    }

    fn shown_tank_data(s: &mut TestServer, key: [i32; 3], offset: [i32; 3]) -> Compound {
        let lv = s.level();
        a::shown_entities(&lv, key)
            .get(&offset)
            .cloned()
            .expect("the carried tank is shown")
    }

    fn mount_tank(s: &mut TestServer, key: [i32; 3], origin: [i32; 3], block: &str) {
        let state = crate::glue::contraptions::num(s.state(block));
        let blocks = vec![([0, 0, 0], state)];
        let (taken, failed) = {
            let mut lv = s.level();
            a::carry_storage(&mut lv, key, origin, &blocks)
        };
        assert!(taken.is_empty());
        assert!(failed.is_empty());
        s.place(origin, "minecraft:air");
        s.fake.level.remove_block_entity(origin);
        s.entity_data.remove(&origin);
    }

    fn save_and_load(s: &mut TestServer, from: [i32; 3], to: [i32; 3]) {
        let tag = {
            let lv = s.level();
            a::storage_to_nbt(&lv, from).expect("the structure saved its carried tank")
        };
        {
            let lv = s.level();
            a::storage_from_nbt(&lv, to, Some(&tag));
        }
        assert!(!a::carried_tanks(0, to).is_empty());
    }

    fn land_tank(
        s: &mut TestServer,
        key: [i32; 3],
        dest: [i32; 3],
        block: &str,
        capacities: &[u32],
    ) {
        fixture::place_empty(s, dest, block, capacities);
        {
            let mut lv = s.level();
            a::release_storage(
                &mut lv,
                key,
                |o| [dest[0] + o[0], dest[1] + o[1], dest[2] + o[2]],
                |_| true,
            );
        }
        assert!(!a::has_test_held(0, key));
    }

    #[test]
    fn an_output_only_tank_keeps_its_saved_fluid_through_a_ride() {
        use super::fixture::*;
        use crate::glue::world::with_test_world;
        use create_engine::tank::Fluid;

        with_server(
            "glue::contraptions::mounted_fluids::tests::an_output_only_tank_keeps_its_saved_fluid_through_a_ride",
            |mut s, world| {
                with_test_world(world, || {
                    let (origin, key, other, dest) =
                        ([5, 64, 5], [21, 0, 0], [22, 0, 0], [8, 64, 8]);
                    place_tank_entries(&mut s, origin, TANK, &[("minecraft:water", 4_000)], &[0]);
                    mount_tank(&mut s, key, origin, TANK);
                    let carried = a::carried_tanks(0, key);
                    assert_eq!(carried.len(), 1);
                    let view = carried[0].mounted();
                    assert_eq!(
                        (view.tank.fluid, view.tank.amount, view.capacity),
                        (Some(Fluid::Water), 4_000, 0)
                    );
                    assert!(!view.opaque);
                    assert_eq!(
                        raw_fluids(&shown_tank_data(&mut s, key, [0, 0, 0])),
                        [("minecraft:water".to_owned(), 4_000)]
                    );
                    save_and_load(&mut s, key, other);
                    assert_eq!(
                        raw_fluids(&shown_tank_data(&mut s, other, [0, 0, 0])),
                        [("minecraft:water".to_owned(), 4_000)]
                    );
                    land_tank(&mut s, other, dest, TANK, &[8_000]);
                    let tank = &s.fake.level.block_entity_at(dest).unwrap().tanks[0];
                    assert_eq!(tank.amount(), 4_000);
                    let data = s.entity_data.get(&dest).unwrap();
                    assert_eq!(raw_fluids(data), [("minecraft:water".to_owned(), 4_000)]);
                    assert_eq!(data.get(&"Custom".into()), Some(&Tag::Int(42)));
                });
            },
        );
    }

    #[test]
    fn a_two_tank_blocks_output_tank_keeps_its_saved_fluid_through_a_ride() {
        use super::fixture::*;
        use crate::glue::world::with_test_world;
        use create_engine::tank::Fluid;

        with_server(
            "glue::contraptions::mounted_fluids::tests::a_two_tank_blocks_output_tank_keeps_its_saved_fluid_through_a_ride",
            |mut s, world| {
                with_test_world(world, || {
                    let (origin, key, other, dest) =
                        ([5, 64, 5], [23, 0, 0], [24, 0, 0], [8, 64, 8]);
                    place_tank_entries(
                        &mut s,
                        origin,
                        TWO_TANK,
                        &[("minecraft:water", 1_000), ("minecraft:lava", 2_500)],
                        &[8_000, 0],
                    );
                    mount_tank(&mut s, key, origin, TWO_TANK);
                    let carried = a::carried_tanks(0, key);
                    assert_eq!(carried.len(), 2);
                    let first = carried[0].mounted();
                    let second = carried[1].mounted();
                    assert_eq!(
                        (first.tank.fluid, first.tank.amount, first.capacity),
                        (Some(Fluid::Water), 1_000, 8_000)
                    );
                    assert_eq!(
                        (second.tank.fluid, second.tank.amount, second.capacity),
                        (Some(Fluid::Lava), 2_500, 0)
                    );
                    assert_eq!(
                        raw_fluids(&shown_tank_data(&mut s, key, [0, 0, 0])),
                        [
                            ("minecraft:water".to_owned(), 1_000),
                            ("minecraft:lava".to_owned(), 2_500)
                        ]
                    );
                    save_and_load(&mut s, key, other);
                    assert_eq!(
                        raw_fluids(&shown_tank_data(&mut s, other, [0, 0, 0])),
                        [
                            ("minecraft:water".to_owned(), 1_000),
                            ("minecraft:lava".to_owned(), 2_500)
                        ]
                    );
                    land_tank(&mut s, other, dest, TWO_TANK, &[8_000, 8_000]);
                    let entity = s.fake.level.block_entity_at(dest).unwrap();
                    assert_eq!(entity.tanks[0].amount(), 1_000);
                    assert_eq!(
                        entity.tanks[0].held.as_ref().unwrap().fluid,
                        crate::platform::FluidIdentity::of_name("minecraft:water").unwrap()
                    );
                    assert_eq!(entity.tanks[1].amount(), 2_500);
                    assert_eq!(
                        entity.tanks[1].held.as_ref().unwrap().fluid,
                        crate::platform::FluidIdentity::of_name("minecraft:lava").unwrap()
                    );
                    assert_eq!(
                        raw_fluids(s.entity_data.get(&dest).unwrap()),
                        [
                            ("minecraft:water".to_owned(), 1_000),
                            ("minecraft:lava".to_owned(), 2_500)
                        ]
                    );
                });
            },
        );
    }

    #[test]
    fn a_removed_mods_fluid_keeps_its_saved_data_through_a_ride() {
        use super::fixture::*;
        use crate::glue::world::with_test_world;
        use crate::platform::FluidIdentity;

        with_server(
            "glue::contraptions::mounted_fluids::tests::a_removed_mods_fluid_keeps_its_saved_data_through_a_ride",
            |mut s, world| {
                with_test_world(world, || {
                    let (origin, key, other, dest) =
                        ([5, 64, 5], [25, 0, 0], [26, 0, 0], [8, 64, 8]);
                    place_tank_entries(&mut s, origin, TANK, &[("removed:fluid", 2_000)], &[8_000]);
                    let mut data = s.entity_data.remove(&origin).unwrap();
                    if let Some(Tag::List(list)) = data.remove(&"fluids".into())
                        && let Some(Tag::Compound(entry)) = list.first()
                    {
                        let mut entry = entry.clone();
                        entry.insert("Keep".into(), Tag::Int(7));
                        data.insert("fluids".into(), Tag::List(vec![Tag::Compound(entry)]));
                    }
                    s.entity_data.insert(origin, data);
                    mount_tank(&mut s, key, origin, TANK);
                    let carried = a::carried_tanks(0, key);
                    assert_eq!(carried.len(), 1);
                    assert!(carried[0].mounted().opaque);
                    let shown = shown_tank_data(&mut s, key, [0, 0, 0]);
                    assert_eq!(raw_fluids(&shown), [("removed:fluid".to_owned(), 2_000)]);
                    let Some(Tag::List(list)) = shown.get(&"fluids".into()) else {
                        panic!("no shown fluids");
                    };
                    let Some(Tag::Compound(entry)) = list.first() else {
                        panic!("no shown entry");
                    };
                    assert_eq!(entry.get(&"Keep".into()), Some(&Tag::Int(7)));
                    save_and_load(&mut s, key, other);
                    let shown = shown_tank_data(&mut s, other, [0, 0, 0]);
                    assert_eq!(raw_fluids(&shown), [("removed:fluid".to_owned(), 2_000)]);
                    land_tank(&mut s, other, dest, TANK, &[8_000]);
                    let tank = &s.fake.level.block_entity_at(dest).unwrap().tanks[0];
                    assert_eq!(tank.amount(), 2_000);
                    assert_eq!(
                        tank.held.as_ref().unwrap().fluid,
                        FluidIdentity::of_name("removed:fluid").unwrap()
                    );
                    let data = s.entity_data.get(&dest).unwrap();
                    assert_eq!(raw_fluids(data), [("removed:fluid".to_owned(), 2_000)]);
                    let Some(Tag::List(list)) = data.get(&"fluids".into()) else {
                        panic!("no landed fluids");
                    };
                    let Some(Tag::Compound(entry)) = list.first() else {
                        panic!("no landed entry");
                    };
                    assert_eq!(entry.get(&"Keep".into()), Some(&Tag::Int(7)));
                });
            },
        );
    }

    #[test]
    fn a_potion_without_contents_keeps_its_saved_data_through_a_ride() {
        use super::fixture::*;
        use crate::glue::world::with_test_world;

        with_server(
            "glue::contraptions::mounted_fluids::tests::a_potion_without_contents_keeps_its_saved_data_through_a_ride",
            |mut s, world| {
                with_test_world(world, || {
                    let (origin, key, other, dest) =
                        ([5, 64, 5], [27, 0, 0], [28, 0, 0], [8, 64, 8]);
                    place_tank_entries(&mut s, origin, TANK, &[("create:potion", 3_000)], &[8_000]);
                    mount_tank(&mut s, key, origin, TANK);
                    let carried = a::carried_tanks(0, key);
                    assert_eq!(carried.len(), 1);
                    assert!(carried[0].mounted().opaque);
                    assert_eq!(
                        raw_fluids(&shown_tank_data(&mut s, key, [0, 0, 0])),
                        [("create:potion".to_owned(), 3_000)]
                    );
                    save_and_load(&mut s, key, other);
                    land_tank(&mut s, other, dest, TANK, &[8_000]);
                    let tank = &s.fake.level.block_entity_at(dest).unwrap().tanks[0];
                    assert_eq!(tank.amount(), 3_000);
                    assert_eq!(
                        raw_fluids(s.entity_data.get(&dest).unwrap()),
                        [("create:potion".to_owned(), 3_000)]
                    );
                });
            },
        );
    }

    #[test]
    fn an_over_capacity_tank_keeps_its_saved_amount_through_a_ride() {
        use super::fixture::*;
        use crate::glue::world::with_test_world;
        use create_engine::tank::Fluid;

        with_server(
            "glue::contraptions::mounted_fluids::tests::an_over_capacity_tank_keeps_its_saved_amount_through_a_ride",
            |mut s, world| {
                with_test_world(world, || {
                    let (origin, key, other, dest) =
                        ([5, 64, 5], [29, 0, 0], [30, 0, 0], [8, 64, 8]);
                    place_tank_entries(
                        &mut s,
                        origin,
                        TANK,
                        &[("minecraft:water", 9_000)],
                        &[8_000],
                    );
                    mount_tank(&mut s, key, origin, TANK);
                    let carried = a::carried_tanks(0, key);
                    assert_eq!(carried.len(), 1);
                    let view = carried[0].mounted();
                    assert_eq!(
                        (view.tank.fluid, view.tank.amount, view.capacity),
                        (Some(Fluid::Water), 9_000, 8_000)
                    );
                    assert_eq!(
                        raw_fluids(&shown_tank_data(&mut s, key, [0, 0, 0])),
                        [("minecraft:water".to_owned(), 9_000)]
                    );
                    save_and_load(&mut s, key, other);
                    assert_eq!(a::carried_tanks(0, other)[0].mounted().tank.amount, 9_000);
                    land_tank(&mut s, other, dest, TANK, &[8_000]);
                    let tank = &s.fake.level.block_entity_at(dest).unwrap().tanks[0];
                    assert_eq!(tank.amount(), 9_000);
                    assert_eq!(
                        raw_fluids(s.entity_data.get(&dest).unwrap()),
                        [("minecraft:water".to_owned(), 9_000)]
                    );
                });
            },
        );
    }

    #[test]
    fn a_lowered_capacity_while_riding_keeps_the_saved_fluid_through_landing() {
        use super::fixture::*;
        use crate::glue::world::with_test_world;
        use create_engine::tank::Fluid;

        with_server(
            "glue::contraptions::mounted_fluids::tests::a_lowered_capacity_while_riding_keeps_the_saved_fluid_through_landing",
            |mut s, world| {
                with_test_world(world, || {
                    let (origin, key, other, dest) =
                        ([5, 64, 5], [31, 0, 0], [32, 0, 0], [8, 64, 8]);
                    place_tank_entries(
                        &mut s,
                        origin,
                        TANK,
                        &[("minecraft:water", 5_000)],
                        &[8_000],
                    );
                    mount_tank(&mut s, key, origin, TANK);
                    let mut carried = a::carried_tanks(0, key);
                    assert_eq!(carried.len(), 1);
                    match &mut carried[0] {
                        CarriedTank::Addon { tank, .. } => tank.capacity = 2_000,
                        _ => panic!("an addon tank"),
                    }
                    a::set_carried_tanks(0, key, &carried);
                    let view = a::carried_tanks(0, key)[0].mounted();
                    assert_eq!(
                        (view.tank.fluid, view.tank.amount, view.capacity),
                        (Some(Fluid::Water), 5_000, 2_000)
                    );
                    assert_eq!(
                        raw_fluids(&shown_tank_data(&mut s, key, [0, 0, 0])),
                        [("minecraft:water".to_owned(), 5_000)]
                    );
                    save_and_load(&mut s, key, other);
                    let loaded = a::carried_tanks(0, other);
                    assert_eq!(
                        (
                            loaded[0].mounted().tank.amount,
                            loaded[0].mounted().capacity
                        ),
                        (5_000, 2_000)
                    );
                    land_tank(&mut s, other, dest, TANK, &[2_000]);
                    let tank = &s.fake.level.block_entity_at(dest).unwrap().tanks[0];
                    assert_eq!((tank.amount(), tank.capacity), (5_000, 2_000));
                    assert_eq!(
                        raw_fluids(s.entity_data.get(&dest).unwrap()),
                        [("minecraft:water".to_owned(), 5_000)]
                    );
                });
            },
        );
    }

    #[test]
    fn a_default_kind_tank_is_reached_by_create_interface_pumps_and_train_fluids() {
        use super::fixture::*;
        use crate::glue::contraptions::interface;
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::psi::Stationary;
        use create_engine::tank::Fluid;

        with_server(
            "glue::contraptions::mounted_fluids::tests::a_default_kind_tank_is_reached_by_create_interface_pumps_and_train_fluids",
            |mut s, world| {
                with_test_world(world, || {
                    let (origin, key, iface) = ([5, 64, 5], [33, 0, 0], [9, 64, 10]);
                    place_tank_entries(
                        &mut s,
                        origin,
                        DEFAULT_TANK,
                        &[("minecraft:water", 4_000)],
                        &[8_000],
                    );
                    mount_tank(&mut s, key, origin, DEFAULT_TANK);
                    assert_eq!(
                        a::storage_fluids(0, key),
                        [(Fluid::Water, 4_000)],
                        "a train's fluid condition reads the default-kind tank"
                    );
                    let saved = {
                        let lv = s.level();
                        a::storage_to_nbt(&lv, key).unwrap()
                    };
                    let train_key = crate::glue::trains::cargo_key(5, 0);
                    {
                        let lv = s.level();
                        a::storage_from_nbt(&lv, train_key, Some(&saved));
                    }
                    s.place(iface, CREATE_PFI_NORTH);
                    let mut st = Stationary::default();
                    st.start_transferring_to(key, 1.0);
                    st.on_content_transferred();
                    with_world(|w| w.dims[0].psis.insert(iface, st));
                    {
                        let lv = s.level();
                        let tanks = a::pfi_tanks(&lv, iface).unwrap();
                        assert_eq!(tanks.len(), 1);
                        assert_eq!(
                            (tanks[0].fluid, tanks[0].amount, tanks[0].capacity),
                            (Some(Fluid::Water), 4_000, 8_000)
                        );
                        assert_eq!(a::pfi_fill(&lv, iface, Fluid::Water, 500), Some(500));
                        assert_eq!(a::pfi_fill(&lv, iface, Fluid::Lava, 100), Some(0));
                        assert_eq!(a::pfi_drain(&lv, iface, 200, Fluid::Water), 200);
                    }
                    assert_eq!(a::carried_tanks(0, key)[0].mounted().tank.amount, 4_300);
                    let level = s.level().level;
                    let h = interface::fluids(level, 0, iface);
                    let water = crate::platform::FluidResource::of(
                        &crate::glue::fluids::handler::stack_of(&s, Fluid::Water, 1).unwrap(),
                    );
                    assert_eq!(h.size(&mut s), 1);
                    assert!(h.is_valid(&mut s, 0, &water));
                    s.whole_transactions = true;
                    let _ = s.transaction(|host, tx| {
                        assert_eq!(h.insert_at(host, tx, 0, &water, 100).unwrap(), 100);
                        assert_eq!(h.extract_at(host, tx, 0, &water, 50).unwrap(), 50);
                        Ok::<(), ()>(())
                    });
                    assert_eq!(a::carried_tanks(0, key)[0].mounted().tank.amount, 4_350);
                });
            },
        );
    }

    #[test]
    fn component_carrying_potion_is_refused_by_a_pump_and_interface() {
        use super::fixture::*;
        use crate::glue::contraptions::interface;
        use crate::glue::world::{with_test_world, with_world};
        use crate::platform::FluidResource;
        use create_engine::potion::Contents;
        use create_engine::psi::Stationary;
        use create_engine::tank::{Bottle, Fluid, Potion};

        with_server(
            "glue::contraptions::mounted_fluids::tests::component_carrying_potion_is_refused_by_a_pump_and_interface",
            |mut s, world| {
                with_test_world(world, || {
                    let (origin, key, iface) = ([5, 64, 5], [34, 0, 0], [9, 64, 10]);
                    place_tank_entries(&mut s, origin, DEFAULT_TANK, &[], &[8_000]);
                    mount_tank(&mut s, key, origin, DEFAULT_TANK);
                    s.place(iface, CREATE_PFI_NORTH);
                    let mut st = Stationary::default();
                    st.start_transferring_to(key, 1.0);
                    st.on_content_transferred();
                    with_world(|w| w.dims[0].psis.insert(iface, st));
                    let potion = Fluid::Potion(Potion::new(
                        Contents::of("minecraft:swiftness"),
                        Bottle::Regular,
                    ));
                    {
                        let lv = s.level();
                        assert_eq!(a::pfi_fill(&lv, iface, potion, 500), Some(0));
                    }
                    let stack = crate::glue::fluids::handler::stack_of(&s, potion, 1).unwrap();
                    assert!(stack.has_components());
                    let resource = FluidResource::of(&stack);
                    let water = FluidResource::of(
                        &crate::glue::fluids::handler::stack_of(&s, Fluid::Water, 1).unwrap(),
                    );
                    let level = s.level().level;
                    let h = interface::fluids(level, 0, iface);
                    assert!(!h.is_valid(&mut s, 0, &resource));
                    assert!(h.is_valid(&mut s, 0, &water));
                    s.whole_transactions = true;
                    let _ = s.transaction(|host, tx| {
                        assert_eq!(h.insert_at(host, tx, 0, &resource, 500).unwrap(), 0);
                        Ok::<(), ()>(())
                    });
                    {
                        let lv = s.level();
                        assert_eq!(a::pfi_fill(&lv, iface, Fluid::Water, 250), Some(250));
                    }
                    assert_eq!(a::carried_tanks(0, key)[0].mounted().tank.amount, 250);
                });
            },
        );
    }

    #[test]
    fn a_disconnected_fluid_interface_reports_one_valid_tank() {
        use super::fixture::*;
        use crate::glue::contraptions::interface;
        use crate::glue::world::with_test_world;
        use crate::platform::FluidResource;
        use create_engine::tank::Fluid;

        with_server(
            "glue::contraptions::mounted_fluids::tests::a_disconnected_fluid_interface_reports_one_valid_tank",
            |mut s, world| {
                with_test_world(world, || {
                    let pos = [9, 64, 9];
                    s.place(pos, IFACE_NORTH);
                    let h = interface::fluids(s.level().level, 0, pos);
                    let water = FluidResource::of(
                        &crate::glue::fluids::handler::stack_of(&s, Fluid::Water, 1).unwrap(),
                    );
                    assert_eq!(h.size(&mut s), 1);
                    assert!(h.is_valid(&mut s, 0, &water));
                    assert!(!h.is_valid(&mut s, 1, &water));
                });
            },
        );
    }
}
