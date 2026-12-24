# Filter slots (`create::api::filter_slot`)

A filter slot is the value box on a funnel, a saw or a basin that takes a filter or a plain item from the player's hand
(`FilteringBehaviour`). Register one for an addon block and Create draws it, takes the clicks on it, shows its hover tip
and amount board, copies and pastes it with the clipboard, prints and charges it in a schematic and drops its filter
item with the block. The addon's machine only asks it what passes.

## Registering

```rust
use create::api::filter_slot::{FilterLabel, FilterSlotSpec, ValueBoxPlacement, register_filter_slot};
use mod_api::Direction;

// Inside Hooks::register, on both sides, after declaring the block:
let kind = r
    .block_entity_type("mymod:smart_hopper")
    .blocks(&["mymod:smart_hopper"])
    .build();
register_filter_slot(
    r,
    "mymod:smart_hopper",
    &kind,
    FilterSlotSpec::new(
        ValueBoxPlacement::centred()
            .with_scale(0.4)
            .with_side_active(|side, _| side != Direction::Up && side != Direction::Down),
    )
    .with_show_count()
    .with_on_change(|change| wake(change)),
)?;
```

| `FilterSlotSpec` | Create | Without it |
|---|---|---|
| `new(placement)` | `ValueBoxTransform.Sided` | |
| `with_label(FilterLabel)` | `forRecipes`, `forFluids`, `setLabel` | "Filter" |
| `with_predicate(f)` | `withPredicate` | takes anything |
| `with_active(f)` | `onlyActiveWhen` | always there |
| `with_show_count()`, `with_show_count_when(f)` | `showCount`, `showCountWhen` | no amount |
| `with_on_change(f)` | `withCallback` | |

- **The block entity:** the filter lives in its data, so `kind` must list the block. Several blocks may share a `kind`.
  Registering a block again replaces its slot.
- **Placement** is that of a [settings widget](addon-settings.md#value-box-board-and-callbacks): a centred side box with
  an offset, a scale, a shift and a predicate for its sides.
- **Refused** are malformed ids, ids in `create:` and `minecraft:`, blocks acting as one of Create's (`ActsAsCreate`),
  and blocks or types with a role their block entity can't share (`ConflictingRole`): a scroll value, a kinetic part or
  forwarder, a hinge, a Redstone Link, a railway edge point, a bogey, a track material, a rope pulley, an encased pole
  or a bracket. Those refuse a block with a filter slot too. A belt processor, a spouting target and an unpacking block
  may have one.

## Asking it

| Function | Answers | Create |
|---|---|---|
| `test(host, level, pos, &stack)` | whether the stack passes; everything does with no filter or while the slot is inactive | `test(ItemStack)` |
| `test_fluid(host, level, pos, &fluid)` | the same for a fluid | `test(FluidStack)` |
| `amount(host, level, pos)` | `FilterAmount { count, up_to }` | `getAmount`, `upTo` |
| `filter(host, level, pos)` | the stack in the slot | `getFilter` |
| `compiled(host, level, pos)` | that stack as a [`CompiledFilter`](addon-filter.md) | |

Each answers `None` for a block without a slot, and `filter` and `compiled` for an empty one too. `test` compiles the
filter each time: a machine that asks often keeps `compiled`'s answer until its `with_on_change` runs, and after a load
asks again. `compiled` doesn't look at whether the slot is active. Decide on the server, as clients know no recipes or
creative tabs.

`set_filter` and `set_amount` change the slot from code. `set_filter` asks the predicate (`Refused`), and takes nothing
from anyone: the filter item the slot held is the caller's to give back.

## What the player sees

- **A click on the box** sets what is in the hand, and an empty hand clears it. A filter item leaves the hand outside
  creative, and the one that was in the slot comes back. Any other item is only shown. With a wrench or a mechanical arm
  in hand the click does nothing.
- **What the predicate refuses** moves nothing, says "Cannot use this item here." and plays Create's deny sound. Java
  gives the filter item in the slot back here and keeps it in the slot as well, which makes a second one; that isn't
  ported.
- **The amount board** opens while the button is held: "Up to" and "Exactly", as many as the filter stacks to. A filter
  that doesn't stack has none. An exact amount is cut to the stack size of a new filter.
- **The clipboard** copies the filter, and the amount while its board shows, under Create's `Filtering` key, so it
  pastes to and from Create's own filtered blocks. A pasted filter item is taken from the inventory; without one there,
  nothing is pasted.
- **`with_on_change`** runs on the server for a click, a paste and `set_filter`, the same filter again too, once it is
  stored and before clients are told. A change of the amount alone isn't told, as in Java.

## Saved data and clients

The slot's keys in the block entity's data are Java's: `Filter` (`FILTER_KEY`, a stack, an empty compound for none),
`FilterAmount` (`AMOUNT_KEY`, 0 for the stack size) and `UpTo` (`UP_TO_KEY`). Leave them in when the addon writes the
data itself. A movement behaviour reads a moving block's filter from them with `CompiledFilter::from_nbt`.

Create's part on `kind` sends them to clients. The game sends only the first update tag the parts of a type give, in
the order they were attached. So a block entity with an update tag of its own attaches its part **before**
`register_filter_slot` and puts `synced_keys(data)` in the tag; else its own keys never reach clients.

The predicates for activity, sides and the amount run on both sides. What they read from the data must be in that tag,
or be a block state property.

If a callback panics the slot is dropped whole ([A callback that panics](addon-api.md#a-callback-that-panics)): it isn't
drawn or clicked, and `test` answers `None`. What it holds stays saved, and a filter item still drops with the block.

## Limits compared with Create

- **One slot a block, the same on every side** (`SidedFilteringBehaviour` isn't exposed).
- **Not beside a scroll value, a kinetic part or a Redstone Link**, though a Java block entity may have all of them.
- **The box sits as a centred side box does**, with the same offset, scale, shift and side predicate as a settings
  widget; another turn or a place of its own (`ValueBoxTransform`) isn't exposed.
- **The count isn't written on the box**, nor its outline drawn, as on the port's own filter slots. The hover tip and
  the board show it.
