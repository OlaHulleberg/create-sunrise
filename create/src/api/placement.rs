//! Placement helpers: a held block put on from the block looked at, with a ghost and an arrow
//! showing where (Catnip's `IPlacementHelper` and `PlacementHelpers`, as Create's shafts, cogs,
//! girders and sails have them).
//!
//! Register a helper with [`register_placement_helper`] from `Hooks::register`. While a player
//! holds an item it takes and looks at a block it takes, Create draws the ghost and the arrow.
//! As in Java, registering doesn't place anything yet: the block's own `use_item_on` hands the
//! click to its helper with [`use_helper`].
//!
//! From the release after `6.0.11-0.2.12`.
//!
//! ```
//! use create::api::placement::{PlacementHelper, PlacementOffset, register_placement_helper};
//!
//! // A rod on a rod goes on top of it.
//! register_placement_helper(
//!     "mymod:rod",
//!     PlacementHelper::new(
//!         |host, stack| stack.item().id(host) == Some("mymod:rod"),
//!         |host, state| state.block().id(host) == Some("mymod:rod"),
//!         |_host, look| {
//!             let [x, y, z] = look.pos;
//!             Some(PlacementOffset::new([x, y + 1, z]).with_state(look.state))
//!         },
//!     ),
//! )
//! .unwrap();
//! ```

use crate::platform::{
    BlockClick, BlockHit, BlockState, InteractionResult, ItemStack, LevelRef, PlayerRef, ServerHost,
};

/// What a player looks at or clicks with a helper's item (`getOffset`'s arguments).
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct PlacementLook<'a> {
    /// The level the block is in.
    pub level: LevelRef,
    /// The block looked at.
    pub pos: [i32; 3],
    /// Its state, one the helper takes.
    pub state: BlockState,
    /// Where on it the player looks.
    pub hit: BlockHit,
    /// The player.
    pub player: PlayerRef,
    /// The stack in their hand, one the helper takes.
    pub stack: &'a ItemStack,
}

/// Where a helper puts the block (`PlacementOffset.success`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlacementOffset {
    pub(crate) pos: [i32; 3],
    pub(crate) state: Option<BlockState>,
}

impl PlacementOffset {
    /// At `pos`, as the held block's default state. An item without a block needs
    /// [`with_state`](Self::with_state), or nothing shows and nothing is placed.
    pub fn new(pos: [i32; 3]) -> Self {
        Self { pos, state: None }
    }

    /// As `state` (`withTransform`), which the ghost shows too. Water at the place is kept by a
    /// state that has `waterlogged`, whatever `state` says.
    pub fn with_state(mut self, state: BlockState) -> Self {
        self.state = Some(state);
        self
    }
}

/// Whether the helper takes the held stack (`getItemPredicate`).
pub type PlacementItemFn = fn(&dyn ServerHost, &ItemStack) -> bool;

/// Whether the helper takes the block looked at (`getStatePredicate`).
pub type PlacementStateFn = fn(&dyn ServerHost, BlockState) -> bool;

/// Where the held block goes, or `None` for nowhere (`getOffset`, `PlacementOffset.fail`). Asked
/// each tick a player looks at such a block with such an item, so it only reads.
pub type PlacementOffsetFn = fn(&dyn ServerHost, &PlacementLook<'_>) -> Option<PlacementOffset>;

/// A helper (`IPlacementHelper`), for [`register_placement_helper`].
#[derive(Clone, Copy, Debug)]
pub struct PlacementHelper {
    pub(crate) item: PlacementItemFn,
    pub(crate) state: PlacementStateFn,
    pub(crate) offset: PlacementOffsetFn,
}

impl PlacementHelper {
    /// A helper for the stacks `item` takes, on the blocks `state` takes, which puts them where
    /// `offset` says.
    pub fn new(item: PlacementItemFn, state: PlacementStateFn, offset: PlacementOffsetFn) -> Self {
        Self {
            item,
            state,
            offset,
        }
    }
}

/// Why [`register_placement_helper`] refused an id.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterPlacementHelperError {
    /// The id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:rod`.
    InvalidId { id: String },
    /// The id is in Create's or the game's namespace (`create:`, `minecraft:`).
    ReservedNamespace { id: String },
}

impl std::fmt::Display for RegisterPlacementHelperError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced id"),
            Self::ReservedNamespace { id } => write!(
                f,
                "`{id}` is in a namespace another mod can't register a placement helper in"
            ),
        }
    }
}

impl std::error::Error for RegisterPlacementHelperError {}

/// Registers `helper` as `id`, a name of the addon's own (`PlacementHelpers.register`), in place
/// of an earlier one with that id.
///
/// Call from `Hooks::register`, on the server or on both sides (clients never ask). Create's own
/// helpers come first, then addons' in the order they registered.
///
/// # Errors
///
/// If the id isn't one, or is in `create:` or `minecraft:`.
pub fn register_placement_helper(
    id: &str,
    helper: PlacementHelper,
) -> Result<(), RegisterPlacementHelperError> {
    if !super::is_id(id) {
        return Err(RegisterPlacementHelperError::InvalidId { id: id.to_owned() });
    }
    if id.starts_with("create:") || id.starts_with("minecraft:") {
        return Err(RegisterPlacementHelperError::ReservedNamespace { id: id.to_owned() });
    }
    crate::glue::interaction::addon_helpers::register(id, helper);
    Ok(())
}

/// Has the helper registered as `id` place the held block for `click`, a click on the block it
/// helps (`getOffset(..).placeInWorld(..)`), and answers the click. Call it from the block's
/// `use_item_on` on the server; the client needs no call, Create answers there while the ghost
/// shows.
///
/// The block is placed as by the player, so other mods may refuse it; its sound plays and one
/// item is used up outside creative.
///
/// `Some(Success)` once it is placed, and `Some(Fail)` when it was refused. As in Java the game
/// goes on to the item's own use after a `Fail`, which may put the block on the face clicked:
/// answer `Success` in its place to keep the click.
///
/// `None` when the click isn't the helper's and goes on: no helper is registered as `id` (or it
/// panicked), the hand is empty, the player sneaks or may not build, the helper doesn't take the
/// item or the block, finds no place, or finds one that is taken or outside the world border.
pub fn use_helper(
    host: &mut dyn ServerHost,
    id: &str,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    crate::glue::interaction::addon_helpers::click(host, id, click)
}

/// How many blocks a helper that follows a line of blocks looks along it for `player`
/// (`PoleHelper.getOffset`'s range): the `placementAssistRange` setting, and 4 more with an
/// extendo grip in a hand. The setting is the server's, and may change while the game runs.
pub fn assist_range(host: &dyn ServerHost, player: PlayerRef) -> usize {
    crate::glue::interaction::helpers::range_of(host, player)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_registration_takes_an_id_of_another_mod() {
        let helper = || PlacementHelper::new(|_, _| false, |_, _| false, |_, _| None);
        assert_eq!(
            register_placement_helper("rod", helper()),
            Err(RegisterPlacementHelperError::InvalidId { id: "rod".into() })
        );
        for id in ["create:shaft", "minecraft:rod"] {
            assert_eq!(
                register_placement_helper(id, helper()),
                Err(RegisterPlacementHelperError::ReservedNamespace { id: id.into() })
            );
        }
        for _ in 0..2 {
            assert_eq!(
                register_placement_helper("placement_api:rod", helper()),
                Ok(())
            );
        }
    }
}
