//! Create's contraptions, for other mods.

pub mod hinge;

use crate::glue::addon_calls::Role;
use crate::glue::contraptions::addon;
use crate::platform::{
    BlockState, Direction, Hand, ItemStack, LevelRef, PlayerRef, Registrar, ServerHost,
};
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
#[non_exhaustive]
pub struct MovementContext {
    pub level: LevelRef,
    pub state: BlockState,
    pub local: [i32; 3],
    pub position: [f64; 3],
    pub motion: [f64; 3],
    /// Motion turned back into the contraption's frame.
    pub relative_motion: [f64; 3],
}

/// `MovingInteractionBehaviour.handlePlayerInteraction` after reach and spectator checks.
#[non_exhaustive]
pub struct MovingInteraction {
    pub level: LevelRef,
    pub player: PlayerRef,
    pub hand: Hand,
    pub state: BlockState,
    pub local: [i32; 3],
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

/// Why [`register_contraption_use`] refused an item id.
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
/// storage and fluid interfaces, lit campfires, and addon blocks that act as one of these or have
/// a [`register_movement_behaviour`].
///
/// This is shorter than Java's `Contraption.getActors`, which also has, among others, seats,
/// contraption and train controls, funnels, bells, sliding doors, dispensers, droppers, basins,
/// blaze burners, fluid tanks, stabilized bearings and unlit campfires.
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

pub type MovementFn = fn(&mut dyn ServerHost, &MovementContext, MovementEvent);
pub type InteractionFn = fn(&mut dyn ServerHost, &MovingInteraction) -> bool;
/// Whether the block with these state properties hangs from its neighbour in this direction.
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
/// into controls separately with [`controlled`]. Create ticks actors on clockwork bearings
/// too; this port does not yet (#1062).
pub fn register_movement_behaviour(
    _: &mut dyn Registrar,
    block: &str,
    movement: MovementFn,
) -> Result<(), RegisterError> {
    addon::register(block, |entry| entry.movement = Some(movement))?;
    Role::Movement.registered(block);
    Ok(())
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

/// Add faces to `BlockMovementChecks.isBlockAttachedTowards` during assembly.
pub fn register_attachment(
    _: &mut dyn Registrar,
    block: &str,
    attached: AttachmentFn,
) -> Result<(), RegisterError> {
    addon::register(block, |entry| entry.attached = Some(attached))?;
    Role::Attachment.registered(block);
    Ok(())
}

/// Treat this block as a moving seat, like `#create:seats`. Does not add stationary use. A
/// package that lands on the standing block is seated, though players and mobs are not.
pub fn register_seat(_: &mut dyn Registrar, block: &str) -> Result<(), RegisterError> {
    addon::register(block, |entry| entry.seat = true)
}

/// Like `#create:simple_mounted_storage` for a block entity with an unsided item handler.
///
/// Only 27 and 54 slots open Create's own mounted menu; another count opens nothing and the click
/// is used up, unless the block has a menu of its own
/// ([`register_mounted_menu`](super::mounted_menus::register_mounted_menu)). Any slot count still
/// works for actor storage and restoration.
pub fn register_simple_storage(_: &mut dyn Registrar, block: &str) -> Result<(), RegisterError> {
    addon::register(block, |entry| entry.storage = true)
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
