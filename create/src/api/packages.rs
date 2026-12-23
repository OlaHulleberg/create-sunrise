//! Unpacking packages into an addon's block
//! (`com.simibubi.create.api.packager.unpacking.UnpackingHandler`).
//!
//! A packager given a package puts its contents into the block behind it, stack by stack, through
//! that block's `ITEMS` capability. Register a block with [`register_unpacking`] from
//! `Hooks::register` to put them in its own way instead: a cooking pot that wants a recipe's items
//! in their slots, a bridge that hands them on, a machine that takes more than one stack a slot.
//!
//! ```
//! use create::api::packages::register_unpacking;
//!
//! register_unpacking("mymod:cooking_pot", |_host, unpack, simulate| {
//!     let room = unpack.items.len() <= 6;
//!     if room && !simulate {
//!         // Put every stack of `unpack.items` into the pot at `unpack.pos`.
//!     }
//!     room
//! })
//! .unwrap();
//! ```

use crate::platform::{BlockState, Direction, ItemStack, LevelRef, ServerHost};

/// A package being unpacked into a registered block (`UnpackingHandler.unpack`'s arguments).
#[non_exhaustive]
pub struct Unpack<'a> {
    /// The level the block is in.
    pub level: LevelRef,
    /// The block behind the packager, which the items go into.
    pub pos: [i32; 3],
    /// The block's state when the callback runs.
    pub state: BlockState,
    /// The side of the block the packager is on.
    pub side: Direction,
    /// The package's stacks, none of them empty. At least one: an empty package is unpacked
    /// without asking.
    pub items: &'a [ItemStack],
    /// The order the package was packed for, when it carries one
    /// (`PackageItem.getOrderContext`): of an order sent in several packages, one does.
    pub order: Option<&'a OrderContext>,
}

/// What a package's order asked for (`PackageOrderWithCrafts`).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct OrderContext {
    /// The ordered stacks, each with how many were ordered (`orderedStacks`).
    pub stacks: Vec<(ItemStack, u32)>,
    /// The crafts ordered (`orderedCrafts`).
    pub crafts: Vec<Craft>,
}

/// A craft of an order (`PackageOrderWithCrafts.CraftingEntry`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Craft {
    /// The recipe's grid, slot by slot, row after row, one of each item; `None` for an empty
    /// slot.
    pub pattern: Vec<Option<ItemStack>>,
    /// How many times it is crafted.
    pub count: u32,
}

impl OrderContext {
    /// The grid of the one craft the order holds (`getCraftingInformation`); `None` when it holds
    /// none or several (`hasCraftingInformation`).
    pub fn crafting_information(&self) -> Option<&[Option<ItemStack>]> {
        match self.crafts.as_slice() {
            [craft] => Some(&craft.pattern),
            _ => None,
        }
    }
}

/// Unpacks a package into the block it is registered for (`UnpackingHandler.unpack`), answering
/// whether all of its items go in.
///
/// Called on the server thread with the third argument (`simulate`) `true` whenever something
/// offers the packager a package, which a funnel or hopper may do every tick: answer cheaply and
/// change nothing. After `true` it is called again with `simulate` `false`, and puts every item
/// in. A package put in by other blocks' automation is asked about once more and then unpacked
/// when that transfer is settled.
///
/// Create has taken the package by the second call, so mean the `true`: answered `false` then, the
/// package is gone and what the callback wrote stays, as in Java. If it panics, what it wrote is
/// undone and the package goes in as into any other block, or drops.
pub type UnpackFn = fn(&mut dyn ServerHost, &Unpack<'_>, bool) -> bool;

/// Why [`register_unpacking`] refused a block id.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterUnpackingError {
    /// The id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:cooking_pot`.
    InvalidId { block: String },
    /// The block is Create's (`create:`), which unpacks its own way.
    ReservedNamespace { block: String },
}

impl std::fmt::Display for RegisterUnpackingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { block } => write!(f, "`{block}` is not a namespaced block id"),
            Self::ReservedNamespace { block } => write!(
                f,
                "`{block}` is in a namespace another mod can't register unpacking for"
            ),
        }
    }
}

impl std::error::Error for RegisterUnpackingError {}

/// Has `callback` unpack packages into block `block` (`UnpackingHandler.REGISTRY.register`),
/// replacing an earlier registration for it.
///
/// Call from `Hooks::register`, on the server or on both sides (clients never ask). Every
/// packager facing away from the block uses it, however the package reached it: by hand, by
/// automation, by a mechanical arm, from a frogport or another packager. It takes the place of
/// putting the items in through the `ITEMS` capability, so the block needs none. A repackager puts
/// packages in whole and doesn't ask. `minecraft:` blocks are allowed.
///
/// ```
/// use create::api::packages::{RegisterUnpackingError, register_unpacking};
///
/// assert_eq!(
///     register_unpacking("create:basin", |_, _, _| true),
///     Err(RegisterUnpackingError::ReservedNamespace { block: "create:basin".into() })
/// );
/// ```
pub fn register_unpacking(block: &str, callback: UnpackFn) -> Result<(), RegisterUnpackingError> {
    if !super::is_id(block) {
        return Err(RegisterUnpackingError::InvalidId {
            block: block.to_owned(),
        });
    }
    if block.starts_with("create:") {
        return Err(RegisterUnpackingError::ReservedNamespace {
            block: block.to_owned(),
        });
    }
    crate::glue::packages::unpacking::register(block, callback);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_registration_takes_a_block_outside_create() {
        for bad in ["pot", ":pot", "mymod:", "MyMod:pot", "a:b:c"] {
            assert_eq!(
                register_unpacking(bad, |_, _, _| true),
                Err(RegisterUnpackingError::InvalidId { block: bad.into() })
            );
        }
        let refused = register_unpacking("create:mechanical_crafter", |_, _, _| true).unwrap_err();
        assert_eq!(
            refused.to_string(),
            "`create:mechanical_crafter` is in a namespace another mod can't register unpacking for"
        );
        for good in ["packages_api:pot", "minecraft:lodestone"] {
            assert_eq!(register_unpacking(good, |_, _, _| true), Ok(()));
        }
    }

    #[test]
    fn only_an_order_of_one_craft_has_crafting_information() {
        let craft = || Craft {
            pattern: Vec::new(),
            count: 2,
        };
        let mut order = OrderContext::default();
        assert_eq!(order.crafting_information(), None);
        order.crafts.push(craft());
        assert_eq!(order.crafting_information(), Some(&[][..]));
        order.crafts.push(craft());
        assert_eq!(order.crafting_information(), None);
    }
}
