//! Create's contraptions, for other mods.

use crate::glue::addon_calls::Role;
use crate::glue::contraptions::addon;
use crate::platform::{BlockState, Direction, Hand, LevelRef, PlayerRef, Registrar, ServerHost};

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
