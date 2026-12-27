//! Create's contraptions, for other mods.

pub mod hinge;
pub mod render;

use crate::glue::addon_calls::Role;
use crate::glue::contraptions::addon;
use crate::platform::{
    BlockState, Compound, Direction, FluidStack, Hand, Host, ItemResource, ItemStack, LevelRef,
    PlayerRef, Registrar, ResourceHandler, ServerHost,
};
use create_engine::mounted_menu::Storage;
use std::cell::{Cell, RefCell};
use std::sync::RwLock;

/// A server-side `MovementBehaviour` call. A run starts on the first active tick and ends
/// when stopped or disabled. Unloading a level need not deliver a stop.
///
/// `StartMoving` comes on the first active tick, again after a reload, and again after every
/// stop (Create calls it once, at assembly). When a drive stops, one landing gives
/// `StopMoving`, `StartMoving`, `Tick`, `StopMoving`. Turning an actor off by contraption
/// controls sends `StopMoving` (Create only cancels its stall there).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MovementEvent {
    StartMoving,
    VisitNewPosition([i32; 3]),
    Tick,
    StopMoving,
}

/// The actor's original state and local offset, and its centre and movement in world space.
///
/// What it keeps ([`set_data`](Self::set_data), [`set_stalled`](Self::set_stalled)) and the
/// structure it rides are reached through its methods, during the callback it was given to.
#[non_exhaustive]
pub struct MovementContext {
    pub level: LevelRef,
    pub state: BlockState,
    pub local: [i32; 3],
    pub position: [f64; 3],
    pub motion: [f64; 3],
    /// Motion turned back into the contraption's frame.
    pub relative_motion: [f64; 3],
    /// The structure it rides (`MovementContext.contraption`).
    pub contraption: ContraptionId,
    pub(crate) dim: usize,
    pub(crate) key: [i32; 3],
    pub(crate) stall: Cell<bool>,
    pub(crate) data: RefCell<Compound>,
    /// How the structure is turned.
    pub(crate) turns: create_engine::actors::Turns,
    /// The items whose [`register_mounted_dispense`] callbacks run now, each called by the one
    /// before it: none of them is called again.
    pub(crate) dispensing: RefCell<Vec<String>>,
}

/// Which moving structure an actor rides: two actors of one structure have the same, and no other
/// structure moving at that time has it. It lasts until the structure lands, and is not for
/// saving. A clock's hands are each a structure, and so are a train's carriages, each the same one
/// on both sides of a portal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ContraptionId(
    pub(crate) (Option<usize>, [i32; 3]),
    pub(crate) Option<[i32; 3]>,
);

impl MovementContext {
    /// Whether it holds the structure still (`MovementContext.stall`).
    pub fn stalled(&self) -> bool {
        self.stall.get()
    }

    /// Holds the structure still from now on, or lets it go (`MovementContext.stall`), as a drill
    /// does while it breaks a block. A stalled structure stands while any of its actors stalls
    /// it; a stalling actor still gets `Tick`, and no `VisitNewPosition`. It is saved with the
    /// structure. Turning the actor off by contraption controls lets go (`cancelStall`), and so
    /// does landing or a callback that panics; a `StopMoving` alone doesn't.
    pub fn set_stalled(&self, stalled: bool) {
        self.stall.set(stalled);
    }

    /// What [`set_data`](Self::set_data) kept (`MovementContext.data`); empty before that.
    pub fn data(&self) -> Compound {
        self.data.borrow().clone()
    }

    /// Keeps `data` for this actor while the structure moves (`MovementContext.data`), through a
    /// save and a load too. It is gone when the structure lands. Not sent to clients.
    pub fn set_data(&self, data: Compound) {
        *self.data.borrow_mut() = data;
    }

    /// The block entity data its block was taken with (`MovementContext.blockEntityData`), with
    /// its type under `id`; None for a block without a block entity.
    pub fn block_data(&self, host: &dyn Host) -> Option<Compound> {
        crate::glue::contraptions::actors::api_block_data(host, self)
    }

    /// `MovementBehaviour.collectOrDropItem`: puts `stack` into the structure's storage, and
    /// drops what doesn't fit at `position`.
    pub fn collect_or_drop(&self, host: &mut dyn ServerHost, stack: ItemStack) {
        crate::glue::contraptions::actors::api_collect(host, self, stack);
    }

    /// The fluid in each tank the structure carries that isn't empty
    /// (`contraption.getStorage().getFluids()`): Create's tanks and the
    /// [registered ones](super::trains::fluids::register_mounted_fluid) without a kind of their
    /// own.
    pub fn fluids(&self, host: &dyn Host) -> Vec<FluidStack> {
        crate::glue::contraptions::actors::api_fluids(host, self)
    }

    /// Takes up to `fluid.amount` of `fluid`, components and all, out of the tanks
    /// [`fluids`](Self::fluids) reads (`getFluids().drain(fluid, EXECUTE)`). Returns how much.
    pub fn drain_fluid(&self, host: &mut dyn ServerHost, fluid: &FluidStack) -> u32 {
        crate::glue::contraptions::actors::api_drain(host, self, fluid)
    }

    /// The stacks in the structure's shared storage (`contraption.getStorage().getAllItems()`):
    /// its chests, barrels, vaults, [`register_simple_storage`] blocks and other mods' plain
    /// stores, then its depots and creative crates (a full stack of what one gives), then what
    /// its [`register_mounted_items`] blocks show; not a dispenser's own slots. On a clock's
    /// hand, that hand's.
    pub fn items(&self, host: &mut dyn ServerHost) -> Vec<ItemStack> {
        crate::glue::contraptions::actors::api_items(host, self)
    }

    /// `ItemHelper.extract(getAllItems(), test, mode, amount, false)`: takes up to `amount` of
    /// the first item `test` passes out of the structure's shared storage, or with `exact`
    /// exactly that many of one item, or nothing. Never more than a stack.
    pub fn extract_item(
        &self,
        host: &mut dyn ServerHost,
        amount: u32,
        exact: bool,
        test: &mut dyn FnMut(&ItemStack) -> bool,
    ) -> Option<ItemStack> {
        crate::glue::contraptions::actors::api_extract(host, self, amount, exact, test)
    }

    /// `ItemHandlerHelper.insertItemStacked(getAllItems(), stack, false)`: puts `stack` into the
    /// structure's shared storage, onto the same items first. Returns what doesn't fit.
    pub fn insert_item(&self, host: &mut dyn ServerHost, stack: ItemStack) -> Option<ItemStack> {
        crate::glue::contraptions::actors::api_insert(host, self, stack)
    }

    /// The slots of the actor's own block (`MovementContext.getItemStorage`), when it rides as
    /// storage ([`register_simple_storage`], [`register_dispenser_storage`]).
    pub fn own_items(&self) -> Option<Vec<Option<ItemStack>>> {
        crate::glue::contraptions::actors::api_own_items(self)
    }

    /// Puts `stack` in slot `slot` of the actor's own block (`setStackInSlot`). False, with
    /// nothing changed, where it has no such slot.
    pub fn set_own_item(&self, slot: usize, stack: Option<ItemStack>) -> bool {
        crate::glue::contraptions::actors::api_set_own_item(self, slot, stack)
    }

    /// Fires one of `stack` as a dispenser on a moving structure does in the block `pos`
    /// (`MountedDispenseBehavior.getDispenseBehavior(stack).dispense(stack, context, pos)`), the
    /// way the actor's block's `facing` property points, by the item's own behaviour: Create's, or
    /// one registered with [`register_mounted_dispense`]. Returns what is left of the stack, to
    /// keep; what an item turns into (a filled bucket) goes into the actor's own slots, else the
    /// structure's storage, else it is thrown out.
    pub fn dispense(
        &self,
        host: &mut dyn ServerHost,
        stack: ItemStack,
        pos: [i32; 3],
    ) -> Option<ItemStack> {
        crate::glue::contraptions::dispensing::api_dispense(host, self, stack, pos, false)
    }

    /// Throws one of `stack` out as a dropper does (`DefaultMountedDispenseBehavior`): into a
    /// container before it, else as an item. Returns what is left of the stack.
    pub fn dispense_default(
        &self,
        host: &mut dyn ServerHost,
        stack: ItemStack,
        pos: [i32; 3],
    ) -> Option<ItemStack> {
        crate::glue::contraptions::dispensing::api_dispense(host, self, stack, pos, true)
    }

    /// `MountedDispenseBehavior.placeItemInInventory`: puts `stack` into the actor's own slots,
    /// else the structure's storage, else throws it out of the block `pos`.
    pub fn put_back(&self, host: &mut dyn ServerHost, stack: ItemStack, pos: [i32; 3]) {
        crate::glue::contraptions::dispensing::api_put_back(host, self, stack, pos);
    }

    /// `v`, in the structure's own frame, turned as the structure is
    /// (`MovementContext.rotation`): the way a block facing `v` faces in the world now.
    pub fn turned(&self, v: [f64; 3]) -> [f64; 3] {
        create_engine::actors::turn_all(v, &self.turns)
    }

    /// Makes `data` the block entity data its block lands with (`MovementContext.blockEntityData`),
    /// all but its type and what [`own_items`](Self::own_items) holds. False, with nothing
    /// changed, for a block without a block entity and one of Create's.
    pub fn set_block_data(&self, data: Compound) -> bool {
        crate::glue::contraptions::actors::api_set_block_data(self, data)
    }

    /// The block at offset `local` of the structure as it is now
    /// (`contraption.getBlocks().get(localPos)`); `state` stays what the actor was found as.
    /// None where the structure has no block.
    pub fn block(&self, local: [i32; 3]) -> Option<BlockState> {
        crate::glue::contraptions::actors::api_riding_block(self, local)
    }

    /// Makes the block at offset `local` of the structure `state` for its players, its save and
    /// its landing (`AbstractContraptionEntity.setBlock`); its block entity data stays. False,
    /// with nothing changed, where the structure has no block, and in a `StopMoving` whose
    /// structure is already landing or is a cart's.
    pub fn set_block(&self, host: &mut dyn ServerHost, local: [i32; 3], state: BlockState) -> bool {
        crate::glue::contraptions::actors::api_set_riding_block(host, self, local, state)
    }
}

/// `MovingInteractionBehaviour.handlePlayerInteraction` after reach and spectator checks.
#[non_exhaustive]
pub struct MovingInteraction {
    pub level: LevelRef,
    pub player: PlayerRef,
    pub hand: Hand,
    pub state: BlockState,
    pub local: [i32; 3],
    pub(crate) dim: usize,
    pub(crate) clicked: crate::glue::contraptions::actors::Clicked,
}

impl MovingInteraction {
    /// The block at offset `local` of the structure as it is now
    /// (`contraption.getBlocks().get(localPos)`), a door's other half say. None where the
    /// structure has no block.
    pub fn block(&self, host: &mut dyn ServerHost, local: [i32; 3]) -> Option<BlockState> {
        crate::glue::contraptions::actors::api_clicked_block(host, self, local)
    }

    /// The block entity data the clicked block rides with, with its type under `id`; None for a
    /// block without a block entity.
    pub fn block_data(&self, host: &mut dyn ServerHost) -> Option<Compound> {
        crate::glue::contraptions::actors::api_clicked_data(host, self)
    }

    /// Makes the block at offset `local` of the structure `state` for its players, its save and
    /// its landing (`MovingInteractionBehaviour.setContraptionBlockData`); its block entity data
    /// stays. False, with nothing changed, where the structure has no block.
    pub fn set_block(&self, host: &mut dyn ServerHost, local: [i32; 3], state: BlockState) -> bool {
        crate::glue::contraptions::actors::api_set_clicked_block(host, self, local, state)
    }
}

/// A moving structure a player clicked, for [`actors`] and [`set_deployer_filters`] while a
/// [`register_contraption_use`] callback runs. Best-effort only: a copy kept after the callback
/// names no structure.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ContraptionRef {
    pub(crate) level: LevelRef,
    pub(crate) dim: usize,
    pub(crate) clicked: crate::glue::contraptions::actors::Clicked,
    /// The [`register_contraption_use`] callback that handed this reference out.
    pub(crate) call: u64,
}

impl std::fmt::Debug for ContraptionRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContraptionRef").finish_non_exhaustive()
    }
}

/// An item's use on a block of a moving structure, before the block's own interaction
/// (`AbstractContraptionEntity.handlePlayerInteraction` and `ContraptionInteractionPacket`).
#[non_exhaustive]
pub struct ContraptionUse<'a> {
    pub level: LevelRef,
    pub player: PlayerRef,
    pub hand: Hand,
    /// The stack in `hand`: the item this callback was registered for, with its components.
    pub stack: &'a ItemStack,
    /// The clicked block's state and offset on the structure (`MovementContext.state` and
    /// `localPos`).
    pub state: BlockState,
    pub local: [i32; 3],
    /// The clicked structure, for [`actors`] and [`set_deployer_filters`].
    pub contraption: ContraptionRef,
}

/// Return true to consume the click (no later handling runs; the player swings `hand`).
pub type ContraptionUseFn = fn(&mut dyn ServerHost, &ContraptionUse<'_>) -> bool;

/// One actor on a moving structure: a block [`actors`] lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContraptionActor {
    /// Its offset from the structure's anchor (`MovementContext.localPos`).
    pub local: [i32; 3],
    /// Its block state (`Contraption.getActorAt(...).getLeft().state()`).
    pub state: BlockState,
}

/// Why [`register_contraption_use`] or [`register_mounted_dispense`] refused an item id.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ContraptionUseError {
    /// The item id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:pattern_schematic`.
    InvalidId { item: String },
    /// The item id is in a namespace another mod cannot register (`create:`, `minecraft:`).
    ReservedNamespace { item: String },
}

impl std::fmt::Display for ContraptionUseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { item } => write!(f, "`{item}` is not a namespaced item id"),
            Self::ReservedNamespace { item } => {
                write!(f, "`{item}` is in a namespace another mod can't register")
            }
        }
    }
}

impl std::error::Error for ContraptionUseError {}

static USES: RwLock<Vec<(String, ContraptionUseFn)>> = RwLock::new(Vec::new());

/// Registers `callback` for uses of `item` on blocks of any moving structure
/// (`AbstractContraptionEntity.handlePlayerInteraction`): a player's click on a moving block
/// while `item` is in their main hand asks `callback` first, before seats and the block's own
/// `MovingInteractionBehaviour` ([`register_moving_interaction`]), on structures with an anchor,
/// carts and train carriages alike. The off hand is never asked. Called on the server only.
///
/// `callback` receives the clicked block's state and offset, the player and hand, the held
/// stack (the item registered here), and a [`ContraptionRef`] for [`actors`] and
/// [`set_deployer_filters`]. Return true to consume the click; false lets the click continue
/// as if this registration were absent. A callback that panics is dropped until the game
/// restarts, and the click continues.
///
/// Call from `Hooks::register` on both sides, once per item: a client only sends clicks on
/// blocks with no use of their own (stone, a drill) when it knows the item. Registering the same
/// item again replaces its callback. Item ids outside `create:` and `minecraft:` are required.
/// Only items in hand trigger it (an empty hand does not).
pub fn register_contraption_use(
    _: &mut dyn Registrar,
    item: &str,
    callback: ContraptionUseFn,
) -> Result<(), ContraptionUseError> {
    register_use(item, callback)
}

fn register_use(item: &str, callback: ContraptionUseFn) -> Result<(), ContraptionUseError> {
    validate(item)?;
    let mut uses = USES.write().unwrap_or_else(|e| e.into_inner());
    uses.retain(|(id, _)| id != item);
    uses.push((item.to_owned(), callback));
    Role::ContraptionUse.registered(item);
    Ok(())
}

fn validate(item: &str) -> Result<(), ContraptionUseError> {
    if !super::is_id(item) {
        return Err(ContraptionUseError::InvalidId {
            item: item.to_owned(),
        });
    }
    if matches!(item.split_once(':'), Some(("create" | "minecraft", _))) {
        return Err(ContraptionUseError::ReservedNamespace {
            item: item.to_owned(),
        });
    }
    Ok(())
}

/// The game's registrations start anew: no addon item use or hinge is registered yet.
pub(crate) fn reset() {
    USES.write().unwrap_or_else(|e| e.into_inner()).clear();
    DISPENSES.write().unwrap_or_else(|e| e.into_inner()).clear();
    hinge::reset();
}

pub(crate) fn use_callback(item: &str) -> Option<ContraptionUseFn> {
    USES.read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(id, _)| id == item)
        .map(|(_, callback)| *callback)
}

/// The actors of `contraption`, in the structure's order: each actor's offset and block state.
/// They are its drills, saws, harvesters, ploughs, rollers, deployers, redstone contacts, portable
/// storage and fluid interfaces, lit campfires, bells, dispensers, droppers, funnels, basins, blaze
/// burners, sliding doors, and addon blocks that act as one of these, are a
/// [`register_sliding_door`] or have a [`register_movement_behaviour`].
///
/// This is shorter than Java's `Contraption.getActors`, which also has, among others, seats,
/// contraption and train controls, fluid tanks, stabilized bearings and unlit campfires.
///
/// Server thread only; `None` once the [`register_contraption_use`] callback returned, when the
/// structure is gone, or when called inside one of Create's own writes.
pub fn actors(
    host: &mut dyn ServerHost,
    contraption: ContraptionRef,
) -> Option<Vec<ContraptionActor>> {
    crate::glue::contraptions::actors::api_actors(host, contraption)
}

/// Sets the filter of every deployer actor at an offset in `locals` on `contraption`, as
/// `FilteringBehaviour.setFilter` does through `MovementContext.blockEntityData["Filter"]`: the
/// deployer's carried `Filter` NBT and the filter its movement reads while riding, and its slot
/// once the structure lands. `None` clears it, as an empty stack does; `Some(stack)` sets it to
/// `stack`'s item and components without consuming anything or changing the hand. Offsets that
/// are not a carried deployer are ignored. The structure's save and clients are updated once for the call.
///
/// Returns how many offsets named a deployer actor on the structure. Server thread only; `None`,
/// with nothing changed, once the [`register_contraption_use`] callback returned, when the
/// structure is gone, when `stack` can't be saved, or when called inside one of Create's own
/// writes.
pub fn set_deployer_filters(
    host: &mut dyn ServerHost,
    contraption: ContraptionRef,
    locals: &[[i32; 3]],
    filter: Option<&ItemStack>,
) -> Option<usize> {
    crate::glue::contraptions::actors::api_set_deployer_filters(host, contraption, locals, filter)
}

/// Fires one of `stack` from the dispenser of `context` in the block it reached, and returns what
/// is left of the stack.
pub type MountedDispenseFn =
    fn(&mut dyn ServerHost, &MovementContext, ItemStack, [i32; 3]) -> Option<ItemStack>;

static DISPENSES: RwLock<Vec<(String, MountedDispenseFn)>> = RwLock::new(Vec::new());

/// What a dispenser on a moving structure does with `item`
/// (`MountedDispenseBehavior.REGISTRY.register(item, behavior)`). An item without one is thrown
/// out; a standing dispenser's behaviour for it is not used, which the mod API can't run without
/// the dispenser. The callback draws its own sound and smoke;
/// [`MovementContext::dispense_default`] throws the item out as any other.
///
/// Call from `Hooks::register`, once per item: a second call replaces the first. Item ids outside
/// `create:` and `minecraft:` are required. The slot keeps the stack when the callback panics.
pub fn register_mounted_dispense(
    _: &mut dyn Registrar,
    item: &str,
    callback: MountedDispenseFn,
) -> Result<(), ContraptionUseError> {
    validate(item)?;
    let mut all = DISPENSES.write().unwrap_or_else(|e| e.into_inner());
    all.retain(|(id, _)| id != item);
    all.push((item.to_owned(), callback));
    Role::DispenseBehaviour.registered(item);
    Ok(())
}

pub(crate) fn dispense_callback(item: &str) -> Option<MountedDispenseFn> {
    let all = DISPENSES.read().unwrap_or_else(|e| e.into_inner());
    let (_, callback) = all.iter().find(|(id, _)| id == item)?;
    (!Role::DispenseBehaviour.dropped(item)).then_some(*callback)
}

pub type MovementFn = fn(&mut dyn ServerHost, &MovementContext, MovementEvent);
/// Where the block with these state properties acts, from its centre, in blocks and in the
/// structure's frame.
pub type ActiveAreaFn = fn(&[(String, String)]) -> [f64; 3];
pub type InteractionFn = fn(&mut dyn ServerHost, &MovingInteraction) -> bool;
/// Whether the block with these state properties hangs from its neighbour in this direction, or
/// pushes nothing there ([`register_unsupportive`]).
pub type AttachmentFn = fn(&[(String, String)], Direction) -> bool;

/// Block registrations accept namespaced addon ids only.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterError {
    InvalidId { block: String },
    ReservedNamespace { block: String },
}

impl std::fmt::Display for RegisterError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { block } => {
                write!(formatter, "`{block}` is not a namespaced block id")
            }
            Self::ReservedNamespace { block } => {
                write!(formatter, "`{block}` is not an addon block")
            }
        }
    }
}

impl std::error::Error for RegisterError {}

/// Register during `Hooks::register`. Replaces the previous movement function for this block.
/// A Create actor inherited through `acts_as` keeps its own behaviour. Opt its filter item
/// into controls separately with [`controlled`].
pub fn register_movement_behaviour(
    _: &mut dyn Registrar,
    block: &str,
    movement: MovementFn,
) -> Result<(), RegisterError> {
    addon::register(block, |entry| entry.movement = Some(movement))?;
    Role::Movement.registered(block);
    Ok(())
}

/// `MovementBehaviour.getActiveAreaOffset` for a block with a [`register_movement_behaviour`]:
/// its [`MovementContext::position`], and with it the positions it visits, are that far from its
/// centre, turning with the structure. Create's drill has 0.65 blocks along its facing. Read once
/// as the structure assembles or loads. Without one the actor works at its centre; so does one
/// whose callback panics or answers what is no number.
pub fn register_active_area(
    _: &mut dyn Registrar,
    block: &str,
    area: ActiveAreaFn,
) -> Result<(), RegisterError> {
    addon::register(block, |entry| entry.area = Some(area))?;
    Role::ActiveArea.registered(block);
    Ok(())
}

/// Contraption controls never turn this block's [`register_movement_behaviour`] off, those without
/// a filter included (`MovementBehaviour.canBeDisabledVia` is null), as with a blaze burner.
pub fn register_always_active(_: &mut dyn Registrar, block: &str) -> Result<(), RegisterError> {
    addon::register(block, |entry| entry.always_on = true)
}

/// Register on both sides. Return true on the server to consume a use before storage opens.
pub fn register_moving_interaction(
    _: &mut dyn Registrar,
    block: &str,
    interaction: InteractionFn,
) -> Result<(), RegisterError> {
    addon::register(block, |entry| entry.interaction = Some(interaction))?;
    Role::MovingInteraction.registered(block);
    Ok(())
}

/// Add faces to `BlockMovementChecks.isBlockAttachedTowards` during assembly. Register on both sides:
/// super glue's outline asks it on the client.
pub fn register_attachment(
    _: &mut dyn Registrar,
    block: &str,
    attached: AttachmentFn,
) -> Result<(), RegisterError> {
    addon::register(block, |entry| entry.attached = Some(attached))?;
    Role::Attachment.registered(block);
    Ok(())
}

/// Add faces to `BlockMovementChecks.isNotSupportive`: `unsupportive` says whether the block pushes
/// nothing in this direction, as Create's drill doesn't push the block it faces. A block that
/// [acts as](crate::api::blocks::acts_as) Create's drill, saw or storage interface is not Create's
/// own to that rule and pushes what it faces unless this says otherwise.
///
/// Register on both sides: the outlines of super glue and of a chassis' range ask it on the client.
pub fn register_unsupportive(
    _: &mut dyn Registrar,
    block: &str,
    unsupportive: AttachmentFn,
) -> Result<(), RegisterError> {
    addon::register(block, |entry| entry.unsupportive = Some(unsupportive))?;
    Role::Unsupportive.registered(block);
    Ok(())
}

/// Treat this block as a moving seat, like `#create:seats`. Does not add stationary use. A
/// package that lands on the standing block is seated, though players and mobs are not.
pub fn register_seat(_: &mut dyn Registrar, block: &str) -> Result<(), RegisterError> {
    addon::register(block, |entry| entry.seat = true)
}

/// Lets a door block open by itself on moving structures, as an addon does in Java by registering
/// a `SlidingDoorMovementBehaviour` for its `SlidingDoorBlock`: on a train that stands at a
/// station and on an elevator that arrived at a floor, it opens on the sides the station's or
/// floor's door control lets open, with the door in the world in front of it, and closes as they
/// leave. Contraption controls that turn it off keep it closed. On any other structure a door left
/// open shuts as the structure starts moving, with the door in the world in front of it.
///
/// The block needs a horizontal `facing` and an `open` property; each half of a door is a block
/// of its own. Only its state changes (a `visible` property too, on a train, as on Create's
/// doors): how it slides is its own renderer's or model's.
pub fn register_sliding_door(_: &mut dyn Registrar, block: &str) -> Result<(), RegisterError> {
    addon::register(block, |entry| entry.door = true)
}

/// Like `#create:simple_mounted_storage` for a block entity with an unsided item handler.
///
/// Only 1 to 6 full rows of 9 slots open Create's own mounted menu; another count opens nothing and the click
/// is used up, unless the block has a menu of its own
/// ([`register_mounted_menu`](super::mounted_menus::register_mounted_menu)). Any slot count still
/// works for actor storage and restoration.
pub fn register_simple_storage(_: &mut dyn Registrar, block: &str) -> Result<(), RegisterError> {
    addon::register(block, |entry| {
        entry.storage = Some(Storage::Simple);
        entry.items = None;
    })
}

/// Like `#create:fallback_mounted_storage_blacklist`, to which a mod's own files can't add: the
/// block's slots stay its own on a moving structure. Without this a block of another mod with
/// a plain store of items rides as [`register_simple_storage`] has it, registered or not.
pub fn register_no_fallback_storage(
    _: &mut dyn Registrar,
    block: &str,
) -> Result<(), RegisterError> {
    addon::register(block, |entry| entry.no_fallback = true)
}

/// Like [`register_simple_storage`], but only the block's own actor reaches its slots
/// ([`MovementContext::own_items`]), as with a dispenser (`AllMountedStorageTypes.DISPENSER`,
/// `#create:internal`): no other actor, portable interface or fuel does. 9 slots open the
/// dispenser's menu.
pub fn register_dispenser_storage(_: &mut dyn Registrar, block: &str) -> Result<(), RegisterError> {
    addon::register(block, |entry| {
        entry.storage = Some(Storage::Dispenser);
        entry.items = None;
    })
}

/// A carried block registered with [`register_mounted_items`].
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct MountedItems<'a> {
    /// The addon block's id.
    pub block: &'a str,
    /// What its block entity had saved when the structure took it; empty when that was nothing.
    /// It goes back to the block entity unchanged when the structure lands.
    pub data: &'a Compound,
}

/// Makes the item handler of a carried block; None while it has no items to share.
pub type MountedItemsFn = fn(&MountedItems<'_>) -> Option<Box<dyn ResourceHandler<ItemResource>>>;

/// Shares a block's items with the structure that carries it while they stay where the addon
/// keeps them, as a `MountedItemStorageType` does in Java for a block that only points at its
/// items (a wireless chest). A block that holds its own items registers with
/// [`register_simple_storage`] instead; the later of the two registrations stands.
///
/// Create asks for the handler each time the structure's shared inventory is used, so `open`
/// only builds it from the block's data and keeps nothing. Register it on both sides.
pub fn register_mounted_items(
    _: &mut dyn Registrar,
    block: &str,
    open: MountedItemsFn,
) -> Result<(), RegisterError> {
    crate::glue::contraptions::mounted_items::register(block, open)
}

/// Why [`controlled`] refused an item.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ControlledError {
    /// The item id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:copper_drill`.
    InvalidId { item: String },
}

/// Lets contraption controls take `item` as their filter, as an addon does in Java by adding its
/// item to `#create:contraption_controlled` (`ContraptionControlsBlockEntity`'s filter,
/// `AllItemTags.CONTRAPTION_CONTROLLED::matches`), which a mod can't do in Sunrise: it can't add
/// to another namespace's tags. Call it from `Hooks::register`, once per item; a second call
/// changes nothing.
///
/// The controls turn off an actor whose block's own item matches their filter
/// (`MovementBehaviour.canBeDisabledVia`), so a block acting as Create's drill
/// ([`acts_as`](super::blocks::acts_as)) usually opts its own item in. The filter item needn't be
/// an actor's, and `acts_as` doesn't opt anything in by itself.
///
/// The item is not in the tag itself: datapacks, other mods' tag queries and recipe viewers
/// don't see it there.
///
/// From a mod's `register`: `create::api::contraptions::controlled(r, "mymod:copper_drill")?`.
pub fn controlled(r: &mut dyn Registrar, item: &str) -> Result<(), ControlledError> {
    // Registration only: the list is the game's, built anew as its mods register.
    let _ = r;
    if !super::is_id(item) {
        return Err(ControlledError::InvalidId {
            item: item.to_owned(),
        });
    }
    crate::glue::contraptions::actors::add_controlled(item);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(_: &mut dyn ServerHost, _: &ContraptionUse<'_>) -> bool {
        false
    }

    fn second(_: &mut dyn ServerHost, _: &ContraptionUse<'_>) -> bool {
        true
    }

    #[test]
    fn registration_validates_ids_replaces_and_resets() {
        for bad in ["box", ":box", "mymod:", "MyMod:box", "a b:box"] {
            assert_eq!(
                register_use(bad, first),
                Err(ContraptionUseError::InvalidId { item: bad.into() }),
                "{bad}"
            );
        }
        for reserved in ["create:filter", "minecraft:stick"] {
            assert_eq!(
                register_use(reserved, first),
                Err(ContraptionUseError::ReservedNamespace {
                    item: reserved.into()
                }),
                "{reserved}"
            );
        }
        assert!(use_callback("mymod:pattern_schematic").is_none());
        assert_eq!(register_use("mymod:pattern_schematic", first), Ok(()));
        let probe = use_callback("mymod:pattern_schematic").unwrap();
        assert!(std::ptr::fn_addr_eq(probe, first as ContraptionUseFn));
        assert_eq!(register_use("mymod:pattern_schematic", second), Ok(()));
        let probe = use_callback("mymod:pattern_schematic").unwrap();
        assert!(std::ptr::fn_addr_eq(probe, second as ContraptionUseFn));
        reset();
        assert!(use_callback("mymod:pattern_schematic").is_none());
    }
}
