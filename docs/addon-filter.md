# Filter matching (`create::api::filter`)

From the release after `6.0.11-0.2.4`. Use `create::api::filter` to compile and evaluate Create's filters
(`FilterItemStack`): list filters (`create:filter`), attribute filters (`create:attribute_filter`),
package filters (`create:package_filter`) and plain item stacks, in addon machines and menus.

## Compiling and testing filters

```rust
use create::api::filter::CompiledFilter;
use mod_api::{FluidStack, Host, ItemStack};

/// The filter a machine keeps: `None` when its filter slot is empty.
struct Machine {
    filter: Option<CompiledFilter>,
}

impl Machine {
    fn set_filter(&mut self, host: &dyn Host, stack: Option<&ItemStack>) {
        self.filter = stack.map(|s| CompiledFilter::compile(host, s));
    }

    /// Decided on the server. No filter lets everything through, as in Create.
    fn accepts_item(&self, host: &dyn Host, candidate: &ItemStack) -> bool {
        self.filter.as_ref().is_none_or(|f| f.test(host, candidate))
    }

    fn accepts_fluid(&self, host: &dyn Host, fluid: &FluidStack) -> bool {
        self.filter.as_ref().is_none_or(|f| f.test_fluid(host, fluid))
    }
}
```

- `CompiledFilter::compile(host, stack)` compiles `FilterItemStack.of`. A filter item with any
  data components becomes its typed filter; any other stack, including a blank filter item, is a
  plain filter. Compiling decodes the filter's rules, so compile when the filter is set or loaded
  and reuse the compiled filter with `test`, `test_exact` and `test_fluid`, rather than compiling on
  every test or every tick.
- `test(host, candidate)` evaluates `FilterItemStack.test(level, stack)` with `matchNBT = false`:
  a plain iron ingot filter passes a renamed iron ingot.
- `test_exact(host, candidate, match_components)` evaluates
  `FilterItemStack.test(level, stack, matchNBT)` with `match_components` as `matchNBT`. Plain
  stacks use it to compare components; a list filter uses its stored `respect_nbt` setting for
  its entries instead, and attribute and package-address filters ignore it.
- `test_fluid(host, fluid)` evaluates `FilterItemStack.test(level, FluidStack)` for a whole
  `FluidStack`, components included; the amount is ignored. See [Fluids](#fluids).
- `to_nbt(host)` / `from_nbt(host, tag)` save and restore a filter; see
  [Keeping a filter](#keeping-a-filter).
- `item(host)` gives back the stack the filter was compiled from (`FilterItemStack.item()`), to
  return it to a player or drop it: one of a filter item, any other stack with its count. It is
  `None` only for a filter restored from an id string that names no item.
- `is_filter_item_id(id)` and `is_filter_stack(host, stack)` check whether an item is one of
  Create's filter items. `CompiledFilter::is_filter_item` reports whether a compiled filter came
  from one.

How each filter type tests a stack follows Create:

- **List filters** allow only their listed entries or, in deny mode, reject them. Each entry is
  itself compiled as a filter; empty slots are skipped. `respect_nbt` makes an allow or deny
  entry compare components too. A deny list whose entries were all taken out again passes
  everything, an allow list nothing.
- **Attribute filters** test Create's item attributes from the stack and the host's data
  (items, tags, recipes, creative tabs, enchantments, colours and fluids) and
  [those of addons](addon-item-attributes.md), in any-of
  (`whitelist_disj`), all-of (`whitelist_conj`) or none-of (`blacklist`) mode.
- **Package filters** match package items by address using Create's address glob rule.
- **Plain stacks** match by item, except that two package items match each other when exact
  matching is off; with exact matching components are compared too (`FilterItem.testDirect`).

## No filter

Create's empty filter lets everything through. Here there is no compiled form of an empty
filter: an empty filter slot is a `None`, and so is `from_nbt` of an empty compound. Treat `None`
as "accept everything", as the example above does.

That is not the same as a filter that can't be read. `from_nbt` also returns `None` for a tag of
another type or a compound naming an item the game doesn't have; if your block entity saved a
filter there, that `None` is a broken or foreign save, and you decide whether it means no filter.

## Decide on the server

Test filters on the server and send clients the outcome. On a client, recipe attributes
(washable, crushable and the like) are always false, so inverted ones are always true, and creative
tab attributes are false as well.

## Keeping a filter

Block entity data is NBT: save `to_nbt(host)` in your block entity's data and keep the compiled
filter beside it in memory, compiling it again after a load. `to_nbt` saves the stack the filter
was compiled from (`FilterItemStack.serializeNBT`), and `from_nbt` compiles it again. A
`CompiledFilter` is not `Send`; keep it on the thread that made it.

- The round trip holds for tags this port wrote. Filter settings in a tag written by Create on
  Java aren't read.
- `from_nbt` also takes a plain string tag as an item id, for filters saved as one. It accepts any
  non-empty string without checking it: `"No Such!"` gives a filter that never matches and whose
  `to_nbt` is `None`.

## Fluids

`test_fluid` takes the fluid as a `FluidStack` with its components, the way the game hands it to
you, so potion fluids are told apart by their contents and bottle.

- A plain stack matches the fluid it empties into (`GenericItemEmptying`): a potion bottle
  (potion, splash or lingering) the potion fluid with the same contents and bottle; an item of a
  `create:emptying` recipe its fluid (a honey bottle honey, Builder's Tea tea); a bucket its
  fluid, another mod's too, whether the game makes the bucket or the fluid names it
  (`bucket_item`).
- The fluid is looked up at the first fluid test, as in Create, and again after the server's
  recipes are reloaded. A client has no recipes, so a honey bottle matches nothing there.
- An item that holds its fluid another way (its own `ITEM_FLUIDS` handler) matches none, where
  Create asks the handler: asking needs the server mutably, and a fluid test only borrows the host.
- A list filter tests its entries as Create does. An allow list passes a fluid one of its entries
  matches; a deny list passes any fluid none of its entries matches, so a deny list holding only a
  water bucket lets lava and potions through. Without `respect_nbt` a potion entry matches any
  potion fluid; with it, only the same potion.
- Attribute and package filters match no fluid, and neither does a plain stack that holds none.
- A fluid the game doesn't have registered (an unresolved `FluidStack`) never matches.

## Limits compared with Create

This slice evaluates filters; it is read-only. It does not expose editing or building filter
stacks, opening or saving `FilterMenu`/`AttributeFilterMenu`, or the attribute list.
The value box a player puts a filter in is in [Filter slots](addon-filter-slot.md), scroll values in
[Addon settings](addon-settings.md). Fluid matching is only promised
for the cases under [Fluids](#fluids); filter tags written by Create on Java aren't read.
