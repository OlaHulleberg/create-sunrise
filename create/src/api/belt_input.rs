//! Belts, funnels, tunnels and machines handing items straight to an addon's block
//! (`com.simibubi.create.content.kinetics.belt.behaviour.DirectBeltInputBehaviour`).
//!
//! Register a block with [`register_belt_input`] from `Hooks::register`, as a Java addon adds the
//! behaviour to its block entity. A belt that ends at the block then puts its items in, where it
//! would drop them in front of it or stop. So do a tunnel, saw, crushing wheels, mechanical
//! crafter, basin, item drain or ejector that hands items on that way, and a belt funnel on top
//! if [`BeltInput::allowing_belt_funnels`] says so.
//!
//! ```
//! use create::api::belt_input::{BeltInput, register_belt_input};
//!
//! // Through the block's `ITEMS` capability, from every side.
//! register_belt_input("mymod:hopper_table", BeltInput::new().allowing_belt_funnels()).unwrap();
//! ```
//!
//! A machine of an addon hands its own items on with [`accepts`] and [`insert`], and to a funnel
//! on top of it with [`export_to_belt_funnel`].

use crate::platform::{BlockState, Direction, ItemStack, LevelRef, ServerHost};

/// The registered block Create asks about.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct BeltInputBlock {
    /// The level the block is in.
    pub level: LevelRef,
    /// Where it is.
    pub pos: [i32; 3],
    /// Its state when the callback runs.
    pub state: BlockState,
}

/// The items handed over (`TransportedItemStack`).
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Transported<'a> {
    /// The stack, never empty.
    pub stack: &'a ItemStack,
    /// The angle it is drawn at, in degrees (`angle`).
    pub angle: i32,
    /// How far beside the middle of its belt it lay, in blocks (`sideOffset`); 0 when it doesn't
    /// come from a belt.
    pub side_offset: f32,
}

/// Whether something holds for items moving toward the direction given (`AvailabilityPredicate`,
/// `OccupiedPredicate`). An item moving east enters through the block's west side.
pub type BeltInputSideFn = fn(&dyn ServerHost, &BeltInputBlock, Direction) -> bool;

/// Whether the block carries belt funnels now (`allowingBeltFunnelsWhen`'s supplier).
pub type BeltInputFn = fn(&dyn ServerHost, &BeltInputBlock) -> bool;

/// Takes items moving toward the direction given and answers how many of the stack are left
/// (`InsertionCallback`). With `true` (`simulate`) it changes nothing and answers how many would
/// be left; a belt itself doesn't ask first. An ejector, a crafter and [`insert`] call it for a side
/// [`BeltInput::only_insert_when`] refuses too.
///
/// If it panics, what it wrote is undone and the whole stack stays where it was.
pub type BeltInsertFn =
    fn(&mut dyn ServerHost, &BeltInputBlock, &Transported<'_>, Direction, bool) -> u32;

/// How a block takes items (`DirectBeltInputBehaviour`), for [`register_belt_input`].
///
/// As in Java it takes them from every side unless told otherwise, is never occupied, carries no
/// belt funnels, and puts them into its `ITEMS` capability.
#[derive(Clone, Copy, Debug, Default)]
pub struct BeltInput {
    pub(crate) can_insert: Option<BeltInputSideFn>,
    pub(crate) occupied: Option<BeltInputSideFn>,
    pub(crate) funnels: Funnels,
    pub(crate) insert: Option<BeltInsertFn>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum Funnels {
    #[default]
    No,
    Always,
    When(BeltInputFn),
}

impl BeltInput {
    /// Java's defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes items only where `f` says so (`onlyInsertWhen`). Elsewhere a belt keeps its items
    /// waiting at its end, a tunnel passes the block by and a funnel waits. A weighted ejector, and
    /// a mechanical crafter at a block with an `ITEMS` capability, don't ask, as in Java.
    pub fn only_insert_when(mut self, f: BeltInputSideFn) -> Self {
        self.can_insert = Some(f);
        self
    }

    /// Keeps a belt funnel on top from pushing while `f` says so (`considerOccupiedWhen`).
    /// Nothing else asks, as in Java: what takes nothing says so when items are put in.
    pub fn considered_occupied_when(mut self, f: BeltInputSideFn) -> Self {
        self.occupied = Some(f);
        self
    }

    /// Funnels on top turn into belt funnels, as over a depot (`allowingBeltFunnels`).
    pub fn allowing_belt_funnels(mut self) -> Self {
        self.funnels = Funnels::Always;
        self
    }

    /// Funnels on top turn into belt funnels while `f` says so (`allowingBeltFunnelsWhen`). Looked
    /// at when the funnel is placed or a block beside it changes.
    pub fn allowing_belt_funnels_when(mut self, f: BeltInputFn) -> Self {
        self.funnels = Funnels::When(f);
        self
    }

    /// Takes items with `f` in place of the `ITEMS` capability (`setInsertionHandler`).
    pub fn with_insertion(mut self, f: BeltInsertFn) -> Self {
        self.insert = Some(f);
        self
    }
}

/// Why [`register_belt_input`] refused a block id.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterBeltInputError {
    /// The id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:hopper_table`.
    InvalidId { block: String },
    /// The block is Create's or the game's (`create:`, `minecraft:`).
    ReservedNamespace { block: String },
    /// The block acts as one of Create's (`create::api::blocks`) and takes items as that one does.
    ActsAsCreate { block: String },
}

impl std::fmt::Display for RegisterBeltInputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { block } => write!(f, "`{block}` is not a namespaced block id"),
            Self::ReservedNamespace { block } => write!(
                f,
                "`{block}` is in a namespace another mod can't register belt input for"
            ),
            Self::ActsAsCreate { block } => write!(
                f,
                "`{block}` acts as one of Create's blocks and takes items as that one does"
            ),
        }
    }
}

impl std::error::Error for RegisterBeltInputError {}

/// Has belts, funnels and machines put items straight into `block` as `input` says, replacing an
/// earlier registration for it.
///
/// Call from `Hooks::register`, on the server or on both sides (clients never ask).
///
/// ```
/// use create::api::belt_input::{BeltInput, RegisterBeltInputError, register_belt_input};
///
/// assert_eq!(
///     register_belt_input("create:depot", BeltInput::new()),
///     Err(RegisterBeltInputError::ReservedNamespace { block: "create:depot".into() })
/// );
/// ```
pub fn register_belt_input(block: &str, input: BeltInput) -> Result<(), RegisterBeltInputError> {
    let block_id = || block.to_owned();
    if !super::is_id(block) {
        return Err(RegisterBeltInputError::InvalidId { block: block_id() });
    }
    if block.starts_with("create:") || block.starts_with("minecraft:") {
        return Err(RegisterBeltInputError::ReservedNamespace { block: block_id() });
    }
    if crate::glue::states::is_alias_name(block) {
        return Err(RegisterBeltInputError::ActsAsCreate { block: block_id() });
    }
    crate::glue::logistics::belt_inputs::register(block, input);
    Ok(())
}

/// Whether the block at `pos` takes items moving toward `side` straight from a belt or machine
/// (`BlockEntityBehaviour.get(level, pos, DirectBeltInputBehaviour.TYPE)` and its
/// `canInsertFromSide`): one of Create's (a belt that isn't running against them, a depot, a floor
/// funnel, a chute, a basin, …) or a registered one. That it takes them says nothing of room.
///
/// `None` when nothing there takes items that way, Create isn't running or `pos` isn't loaded.
pub fn accepts(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    side: Direction,
) -> Option<bool> {
    crate::glue::logistics::belt_inputs::api_accepts(host, level, pos, side)
}

/// Hands `stack`, moving toward `side`, to the block at `pos`
/// (`DirectBeltInputBehaviour.handleInsertion`) and answers how many of it are left; with
/// `simulate` nothing changes. `None` as for [`accepts`].
///
/// As in Java this doesn't ask [`accepts`] itself: ask first.
pub fn insert(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    side: Direction,
    stack: &ItemStack,
    simulate: bool,
) -> Option<u32> {
    crate::glue::logistics::belt_inputs::api_insert(host, level, pos, side, stack, simulate)
}

/// Hands `stack` to the belt funnel on top of the block at `pos`, when it pulls and, given a
/// `side`, faces that way (`DirectBeltInputBehaviour.tryExportingToBeltFunnel`), and answers how
/// many of it are left: all when the funnel is powered, its filter refuses the stack or there is
/// no room. With `simulate` nothing changes.
///
/// `None` when there is no such funnel: hand the stack on another way. A block that carries belt
/// funnels calls this for what it gives out, since a pulling funnel doesn't take it by itself.
pub fn export_to_belt_funnel(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    side: Option<Direction>,
    stack: &ItemStack,
    simulate: bool,
) -> Option<u32> {
    crate::glue::logistics::belt_inputs::api_export(host, level, pos, side, stack, simulate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_registration_takes_a_block_of_another_mod() {
        for bad in ["table", ":table", "mymod:", "MyMod:table", "a:b:c"] {
            assert_eq!(
                register_belt_input(bad, BeltInput::new()),
                Err(RegisterBeltInputError::InvalidId { block: bad.into() })
            );
        }
        for taken in ["create:basin", "minecraft:chest"] {
            assert_eq!(
                register_belt_input(taken, BeltInput::new()),
                Err(RegisterBeltInputError::ReservedNamespace {
                    block: taken.into()
                })
            );
        }
        for _ in 0..2 {
            assert_eq!(
                register_belt_input("belt_input_api:table", BeltInput::new()),
                Ok(())
            );
        }
    }
}
