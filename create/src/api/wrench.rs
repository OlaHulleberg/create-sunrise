//! Registering addon items that behave as Create's wrench (`WrenchItem`).
//!
//! Call [`register_wrench`] on both sides during mod registration (`Hooks::register`), after
//! registering your item.

use crate::platform::{Host, ItemStack, Registrar};

/// Why [`register_wrench`] refused an item id.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WrenchError {
    /// The id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:brass_wrench`.
    InvalidId { id: String },
    /// The item id is in a namespace another mod cannot register (`create:`, `minecraft:`).
    ReservedNamespace { item: String },
}

impl std::fmt::Display for WrenchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced id"),
            Self::ReservedNamespace { item } => write!(
                f,
                "`{item}` is in a namespace another mod can't register as a wrench"
            ),
        }
    }
}

impl std::error::Error for WrenchError {}

/// Registers `item` (`mymod:brass_wrench`) to behave as Create's wrench (`WrenchItem`):
///
/// - Attaches Create's wrench `ItemPart` to `item` so right-clicking turns `IWrenchable` blocks,
///   sneak-right-clicking dismantles Create blocks and picks up `create:wrench_pickup` blocks,
///   and subsystem wrench hooks (pipe glass, copycat material, belt casing, funnel mode, whistle
///   size, cart assembler rails, brackets, crafter edges, etc.) all respond to it.
/// - Makes Create's held-wrench checks (value boxes, minecart instant pickup, train relocation,
///   deployers, contraptions, logistics and stock gauges) recognize `item` alongside
///   `create:wrench`.
///
/// Call on both sides during `Hooks::register` after declaring the item. Calling twice for the
/// same id in one registration pass is a no-op.
pub fn register_wrench(r: &mut dyn Registrar, item: &str) -> Result<(), WrenchError> {
    if !super::is_id(item) {
        return Err(WrenchError::InvalidId {
            id: item.to_owned(),
        });
    }
    if item.starts_with("create:") || item.starts_with("minecraft:") {
        return Err(WrenchError::ReservedNamespace {
            item: item.to_owned(),
        });
    }
    crate::glue::items::wrench::register_addon(r, item);
    Ok(())
}

/// Whether `item` is `create:wrench` or an addon wrench registered with [`register_wrench`].
pub fn is_wrench(item: &str) -> bool {
    crate::glue::items::wrench::is_wrench_id(item)
}

/// Whether `stack` is `create:wrench` or an addon wrench registered with [`register_wrench`].
pub fn is_wrench_stack(host: &dyn Host, stack: &ItemStack) -> bool {
    stack
        .item()
        .id(host)
        .is_some_and(crate::glue::items::wrench::is_wrench_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_wrench_is_always_recognized() {
        assert!(is_wrench("create:wrench"));
        assert!(!is_wrench("minecraft:stick"));
    }
}
