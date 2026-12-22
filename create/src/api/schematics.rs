//! Custom schematic item requirements for addon blocks (`ISpecialBlockItemRequirement`,
//! `ItemRequirement`).
//!
//! Call [`register_item_requirement`] during mod registration (`Hooks::register`) on the server
//! (or on both sides) so Create's schematicannon and material checklist know what items an addon
//! block costs when printed.

use crate::glue::addon_calls::Role;
use crate::platform::{BlockState, Compound, Host};
use std::sync::RwLock;

/// Why [`register_item_requirement`] refused a block id.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SchematicError {
    /// The id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:tweaked_lectern`.
    InvalidId { id: String },
    /// The block id is in a namespace whose blocks Create or the game already decide
    /// (`create:`, `minecraft:`).
    ReservedNamespace { block: String },
}

impl std::fmt::Display for SchematicError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced id"),
            Self::ReservedNamespace { block } => write!(
                f,
                "`{block}` is in a namespace another mod can't register schematic requirements in"
            ),
        }
    }
}

impl std::error::Error for SchematicError {}

/// What a block in a schematic costs to print (`ItemRequirement`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ItemRequirement {
    /// `ItemRequirement.NONE`: costs no items.
    None,
    /// `ItemRequirement.INVALID`: cannot be placed by a schematicannon.
    Invalid,
    /// Items consumed (`ItemUseType.CONSUME`), as `(item_id, count)` pairs. Zero counts and empty
    /// item ids are ignored; an empty result costs nothing, as [`Self::None`].
    Items(Vec<(String, u32)>),
    /// One point of durability on a damageable item (`ItemUseType.DAMAGE`). An empty item id costs
    /// nothing, as [`Self::None`].
    Damage(String),
}

/// What a block's schematic item requirement callback inspects (`ISpecialBlockItemRequirement`).
#[non_exhaustive]
pub struct RequirementQuery<'a> {
    pub host: &'a dyn Host,
    /// The block's namespaced id.
    pub block: &'a str,
    /// The resolved block state, if the block is loaded in this game.
    pub state: Option<BlockState>,
    /// The block state's properties, as `("facing", "north")`.
    pub properties: &'a [(&'a str, &'a str)],
    /// The cell's block entity NBT when the schematic carries it, `None` when it doesn't.
    ///
    /// The callback is asked once a cell, and the material checklist and the cannon's price use
    /// that one answer. Whether the NBT is written to the printed block still follows Create's
    /// `create:safe_nbt` tag. A track's curves aren't in it: the port charges them on top of
    /// the callback's price, with the track that lays them.
    pub data: Option<&'a Compound>,
}

impl<'a> RequirementQuery<'a> {
    /// The value of property `name` (`"north"` for `facing`).
    pub fn property(&self, name: &str) -> Option<&'a str> {
        self.properties
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    }
}

/// Returns the schematic cost of `query`, or `None` to leave the cell to Create's own price (the
/// block's item, or a banner's with its components).
pub type ItemRequirementFn = fn(&RequirementQuery<'_>) -> Option<ItemRequirement>;

static REQUIREMENTS: RwLock<Vec<(String, ItemRequirementFn)>> = RwLock::new(Vec::new());

/// Registers a schematic item requirement callback for `block` (`ISpecialBlockItemRequirement`).
///
/// A second call for `block` replaces the first. Blocks in `create:` or `minecraft:`, or malformed
/// ids, are refused.
pub fn register_item_requirement(
    block: &str,
    requirement: ItemRequirementFn,
) -> Result<(), SchematicError> {
    if !super::is_id(block) {
        return Err(SchematicError::InvalidId {
            id: block.to_owned(),
        });
    }
    if block.starts_with("create:") || block.starts_with("minecraft:") {
        return Err(SchematicError::ReservedNamespace {
            block: block.to_owned(),
        });
    }
    let mut list = REQUIREMENTS.write().unwrap_or_else(|e| e.into_inner());
    list.retain(|(id, _)| id != block);
    list.push((block.to_owned(), requirement));
    Role::ItemRequirement.registered(block);
    Ok(())
}

pub(crate) fn is_registered(block: &str) -> bool {
    lookup(block).is_some()
}

pub(crate) fn lookup(block: &str) -> Option<ItemRequirementFn> {
    REQUIREMENTS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(id, _)| id == block)
        .map(|(_, f)| *f)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(_: &RequirementQuery<'_>) -> Option<ItemRequirement> {
        Some(ItemRequirement::None)
    }

    #[test]
    fn registration_validates_ids_and_reserved_namespaces() {
        assert_eq!(
            register_item_requirement("bad", sample),
            Err(SchematicError::InvalidId { id: "bad".into() })
        );
        for reserved in ["create:basin", "minecraft:lectern"] {
            assert_eq!(
                register_item_requirement(reserved, sample),
                Err(SchematicError::ReservedNamespace {
                    block: reserved.into()
                })
            );
        }
        assert_eq!(
            register_item_requirement("mymod:lectern_ctrl", sample),
            Ok(())
        );
        assert!(is_registered("mymod:lectern_ctrl"));
        assert!(!is_registered("mymod:other"));
    }
}
