//! Evaluating Create's filter items (`FilterItemStack`: list filters, attribute filters, package
//! filters, and plain item stacks) for addon machines and menus.
//!
//! Compile a filter stack once with [`CompiledFilter::compile`] and keep the compiled filter, then
//! test candidates with [`CompiledFilter::test`], [`CompiledFilter::test_exact`] and
//! [`CompiledFilter::test_fluid`]. Compiling decodes the filter's rules, so avoid doing it on every
//! test or every tick.
//!
//! - **No filter:** Create's empty filter lets everything through. Here an addon holds no filter
//!   as `None` (an empty slot, or [`CompiledFilter::from_nbt`] of an empty compound); treat `None`
//!   as "accept everything". That is not the same as a filter that can't be read: a `from_nbt`
//!   that fails on a tag your block entity did save is a broken save, not an open filter.
//! - **Decide on the server.** On a client, recipe attributes (washable, crushable and the like)
//!   and creative tab attributes are always false, so inverted ones are always true. Test filters
//!   on the server and send the client the outcome.
//! - **Keeping a filter:** block entity data is NBT, so save [`CompiledFilter::to_nbt`] and keep
//!   the compiled filter beside it, recompiling after a load or a change to the stack. A
//!   `CompiledFilter` is not `Send`; keep it on the thread that made it.

use crate::glue::fluids::handler::fluid_of;
use crate::glue::items::filters;
use crate::platform::{FluidResource, FluidStack, Host, ItemStack, Tag};
use create_engine::filter::{Filter, FilterItem};

/// A compiled Create filter (`FilterItemStack`): a list filter, attribute filter, package filter,
/// or plain item stack.
///
/// It keeps a copy of the stack it came from for [`Self::to_nbt`], and is not `Send`.
#[derive(Clone, Debug)]
pub struct CompiledFilter(Filter);

impl CompiledFilter {
    /// Compiles `stack` into a filter (`FilterItemStack.of`).
    ///
    /// List filters (`create:filter`), attribute filters (`create:attribute_filter`), and package
    /// filters (`create:package_filter`) decode their stored rules; any other stack, including a
    /// blank filter item, is a plain filter (`FilterItem.testDirect`). An empty filter slot has
    /// no filter at all: hold it as `None` and accept everything, as Create's empty filter does.
    pub fn compile(host: &dyn Host, stack: &ItemStack) -> Self {
        Self(filters::filter_of(host, stack))
    }

    /// The stack this filter was compiled from (`FilterItemStack.item()`), to give it back or
    /// drop it: a filter item as one of it, any other stack with its count. `None` only for a
    /// filter restored from an id string that names no item.
    pub fn item(&self, host: &dyn Host) -> Option<ItemStack> {
        filters::filter_stack(host, &self.0)
    }

    /// Whether this filter was compiled from one of Create's filter items (`create:filter`,
    /// `create:attribute_filter`, `create:package_filter`), as `FilterItemStack.isFilterItem`.
    pub fn is_filter_item(&self) -> bool {
        self.0.is_filter_item()
    }

    /// Whether `candidate` matches this filter (`FilterItemStack.test(level, stack)`).
    ///
    /// Attribute filters read recipes and creative tabs, which a client doesn't know: decide on
    /// the server.
    pub fn test(&self, host: &dyn Host, candidate: &ItemStack) -> bool {
        self.0.test(&filters::Looked::new(host, candidate))
    }

    /// Evaluates `FilterItemStack.test(level, stack, matchNBT)` with `match_components` as
    /// `matchNBT`. Plain stacks compare components when it is `true`; a list filter uses its
    /// stored `respect_nbt` setting for its entries, and attribute and package-address filters
    /// ignore it.
    pub fn test_exact(
        &self,
        host: &dyn Host,
        candidate: &ItemStack,
        match_components: bool,
    ) -> bool {
        self.0
            .test_nbt(&filters::Looked::new(host, candidate), match_components)
    }

    /// Whether `fluid`, with its components, matches this filter
    /// (`FilterItemStack.test(level, fluidStack)`); its amount is ignored.
    ///
    /// A plain stack matches the fluid it empties into (`GenericItemEmptying`): a potion bottle
    /// the potion fluid with the same contents and bottle, an item of a `create:emptying` recipe
    /// (a honey bottle) its fluid, a bucket, another mod's too, the fluid in it. It is looked up
    /// at the first fluid test and again once recipes are reloaded; a client has no recipes. A
    /// list filter tests its entries as Create does: an allow list passes a fluid one of its
    /// entries matches, a deny list passes any fluid none of them matches (so a deny list
    /// holding only a water bucket lets a potion through), and without `respect_nbt` a potion
    /// entry matches any potion. Attribute and package filters match no fluid, and a fluid the
    /// game doesn't have registered never matches.
    pub fn test_fluid(&self, host: &dyn Host, fluid: &FluidStack) -> bool {
        fluid_of(host, &FluidResource::of(fluid))
            .is_some_and(|fluid| filters::passes_fluid(host, Some(&self.0), fluid))
    }

    /// Serializes the filter back to NBT (`FilterItemStack.serializeNBT`): the stack it was
    /// compiled from, which [`Self::from_nbt`] reads back. `None` when there is no such stack,
    /// as for a filter restored from an id string that names no item.
    pub fn to_nbt(&self, host: &dyn Host) -> Option<Tag> {
        filters::filter_to_nbt(host, &self.0)
    }

    /// Restores a filter saved with [`Self::to_nbt`]; `None` for an empty compound (no filter:
    /// accept everything), another tag type, or a compound naming an item the game doesn't have.
    ///
    /// The round trip holds for tags this port wrote; filter settings in a tag from Create on
    /// Java aren't read. A plain non-empty string (`Tag::String`) is taken as an item id and
    /// matches that item, without checking it: `"No Such!"` gives a filter that never matches and
    /// whose [`Self::to_nbt`] is `None`.
    pub fn from_nbt(host: &dyn Host, tag: &Tag) -> Option<Self> {
        filters::filter_from_nbt(host, tag).map(Self)
    }
}

/// Whether `id` is one of Create's filter items (`create:filter`, `create:attribute_filter`,
/// `create:package_filter`).
pub fn is_filter_item_id(id: &str) -> bool {
    FilterItem::of(id).is_some()
}

/// Whether `stack` is one of Create's filter items (`instanceof FilterItem`).
pub fn is_filter_stack(host: &dyn Host, stack: &ItemStack) -> bool {
    stack.item().id(host).is_some_and(is_filter_item_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_create_filter_item_ids() {
        assert!(is_filter_item_id("create:filter"));
        assert!(is_filter_item_id("create:attribute_filter"));
        assert!(is_filter_item_id("create:package_filter"));
        assert!(!is_filter_item_id("minecraft:paper"));
        assert!(!is_filter_item_id("create:wrench"));
    }
}
