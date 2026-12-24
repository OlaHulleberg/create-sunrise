//! The filter slot of an addon block (`FilteringBehaviour`): a value box that takes a filter or a
//! plain item from the player's hand, with Create's amount board where the block asks for it.
//!
//! Call [`register_filter_slot`] from `Hooks::register` on both sides, after declaring the block
//! and its block entity type. Create draws the item in the slot, shows its hover tip, takes the
//! clicks on it, opens the amount board, copies and pastes with the clipboard, prints and charges
//! it in a schematic, and drops a filter item when the block is broken. The filter lives in the
//! block entity's data, where the addon's machine asks it with [`test`] and [`test_fluid`], or
//! keeps [`compiled`]'s answer.

#[doc(inline)]
pub use crate::glue::interaction::addon_filters::{
    AMOUNT_KEY, AcceptsFn, FILTER_KEY, FilterAmount, FilterCandidate, FilterChange, FilterChangeFn,
    FilterLabel, FilterSlotError, FilterSlotSpec, UP_TO_KEY, amount, compiled, filter,
    register_filter_slot, set_amount, set_filter, synced_keys, test, test_fluid,
};
#[doc(inline)]
pub use crate::glue::interaction::addon_settings::{
    ActiveFn, SideFn, ValueBoxPlacement, ValueQuery,
};
