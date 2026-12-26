//! Custom schematic item requirements for addon blocks (`ISpecialBlockItemRequirement`,
//! `ItemRequirement`).
//!
//! Call [`register_item_requirement`] during mod registration (`Hooks::register`) on the server
//! (or on both sides) so Create's schematicannon and material checklist know what items an addon
//! block costs when printed.

use crate::glue::addon_calls::Role;
use crate::platform::{BlockState, Compound, Host, ItemStack};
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

/// Where a schematic item prints its schematic again, beside itself: how many copies lie on each
/// side of the schematic along its own x, y and z (`before` towards the negative side), and how
/// many free blocks lie between two copies; below zero, by how many blocks they overlap. The
/// default prints it once.
///
/// The axes are the schematic file's: copies turn and mirror with a placed schematic. Create has no
/// such thing on Java; this is a deliberate step beyond it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Repeat {
    pub before: [u32; 3],
    pub after: [u32; 3],
    pub gap: [i32; 3],
}

impl Repeat {
    pub fn new(before: [u32; 3], after: [u32; 3], gap: [i32; 3]) -> Self {
        Self { before, after, gap }
    }
}

/// Answers how the schematic item `stack` repeats, read from the stack's own data alone. Asked on
/// the server once each time a print loads its schematic, and on the client each tick a player holds
/// it, for the outline: both must get the same answer.
pub type RepeatFn = fn(&dyn Host, &ItemStack) -> Repeat;

#[derive(Clone)]
struct Item {
    item: String,
    empty: Option<String>,
    repeat: RepeatFn,
}

static ITEMS: RwLock<Vec<Item>> = RwLock::new(Vec::new());

/// Registers `item` as a schematic item: Create's schematic table, schematicannon, placement tools
/// and creative print take it as they take `create:schematic`, and it prints as `repeat` answers.
///
/// `empty` is its blank, as `create:empty_schematic` is for Create's schematic: a schematic table
/// writes `item` for it (and for an `item` put in to be written again), and a schematicannon
/// leaves it when `item` is printed or its file is gone. With `None` the table doesn't make `item`
/// from a blank and the cannon leaves Create's empty schematic.
///
/// Register on both sides. A second call for `item` replaces the first. Ids in `create:` or
/// `minecraft:`, or malformed ones, are refused.
pub fn register_schematic_item(
    item: &str,
    empty: Option<&str>,
    repeat: RepeatFn,
) -> Result<(), SchematicError> {
    for id in std::iter::once(item).chain(empty) {
        if !super::is_id(id) {
            return Err(SchematicError::InvalidId { id: id.to_owned() });
        }
        if id.starts_with("create:") || id.starts_with("minecraft:") {
            return Err(SchematicError::ReservedNamespace {
                block: id.to_owned(),
            });
        }
    }
    let mut list = ITEMS.write().unwrap_or_else(|e| e.into_inner());
    list.retain(|i| i.item != item);
    list.push(Item {
        item: item.to_owned(),
        empty: empty.map(str::to_owned),
        repeat,
    });
    Role::SchematicItem.registered(item);
    Ok(())
}

fn item_with<R>(find: impl Fn(&Item) -> bool, read: impl FnOnce(&Item) -> R) -> Option<R> {
    let list = ITEMS.read().unwrap_or_else(|e| e.into_inner());
    list.iter().find(|i| find(i)).map(read)
}

/// Whether `id` is a registered schematic item.
pub(crate) fn is_schematic_item(id: &str) -> bool {
    item_with(|i| i.item == id, |_| ()).is_some()
}

/// The blank of the registered schematic item `id`.
pub(crate) fn empty_of(id: &str) -> Option<String> {
    item_with(|i| i.item == id, |i| i.empty.clone()).flatten()
}

/// The schematic item a table writes for `id`, a registered one or its blank.
pub(crate) fn written_for(id: &str) -> Option<String> {
    item_with(
        |i| i.item == id || i.empty.as_deref() == Some(id),
        |i| i.item.clone(),
    )
}

/// How the stack of the registered schematic item `id` repeats.
pub(crate) fn repeat_of(host: &dyn Host, id: &str, stack: &ItemStack) -> Option<Repeat> {
    let repeat = item_with(|i| i.item == id, |i| i.repeat)?;
    Role::SchematicItem.call(id, "repeat", || repeat(host, stack))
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

    #[test]
    fn a_schematic_item_is_known_with_its_blank() {
        fn once(_: &dyn Host, _: &ItemStack) -> Repeat {
            Repeat::default()
        }
        for (item, empty) in [("bad", None), ("mymod:a", Some("bad"))] {
            assert_eq!(
                register_schematic_item(item, empty, once),
                Err(SchematicError::InvalidId { id: "bad".into() })
            );
        }
        for (item, empty, reserved) in [
            ("create:schematic", None, "create:schematic"),
            ("mymod:a", Some("minecraft:paper"), "minecraft:paper"),
        ] {
            assert_eq!(
                register_schematic_item(item, empty, once),
                Err(SchematicError::ReservedNamespace {
                    block: reserved.into()
                })
            );
        }
        assert!(!is_schematic_item("mymod:a"));
        register_schematic_item("mymod:plan", None, once).unwrap();
        assert_eq!(empty_of("mymod:plan"), None);
        assert_eq!(
            written_for("mymod:plan").as_deref(),
            Some("mymod:plan"),
            "written again"
        );
        // The last registration of an item counts.
        register_schematic_item("mymod:plan", Some("mymod:empty_plan"), once).unwrap();
        assert!(is_schematic_item("mymod:plan") && !is_schematic_item("mymod:empty_plan"));
        assert_eq!(empty_of("mymod:plan").as_deref(), Some("mymod:empty_plan"));
        assert_eq!(empty_of("mymod:empty_plan"), None);
        assert_eq!(
            written_for("mymod:empty_plan").as_deref(),
            Some("mymod:plan")
        );
        assert_eq!(written_for("create:schematic"), None);
    }
}
