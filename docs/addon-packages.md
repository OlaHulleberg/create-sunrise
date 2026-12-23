# Unpacking packages into an addon's block (`create::api::packages`)

A packager given a package puts its contents into the block behind it through that block's `ITEMS` capability. A block
that needs them another way registers an unpacking callback, as a Java addon registers an `UnpackingHandler`
(`com.simibubi.create.api.packager.unpacking.UnpackingHandler`): a cooking pot that wants a recipe's items in their
slots, a bridge that hands them on, a machine that takes more than its slots show.

A block whose `ITEMS` capability already does the right thing needs none of this. The items then go onto the stacks
that are there first and into empty slots after that, as in Java.

## Registering

```rust
use create::api::packages::{Unpack, register_unpacking};

fn into_pot(host: &mut dyn mod_api::ServerHost, unpack: &Unpack<'_>, simulate: bool) -> bool {
    let Some(slots) = room_for(host, unpack) else {
        return false;
    };
    if !simulate {
        // Put every stack of `unpack.items` into the pot at `unpack.pos`.
    }
    true
}

// Inside Hooks::register:
register_unpacking("mymod:cooking_pot", into_pot)?;
```

- **Where:** from `Hooks::register`, on the server or on both sides. Clients never ask.
- **Ids:** any block outside `create:`, whose blocks unpack as in Java (below); `minecraft:` is allowed. Each block id
  is registered by itself, also one that acts as one of Create's (`acts_as`). Registering a block again replaces its
  callback (Java refuses the second).
- **It replaces the capability:** a registered block is only asked, and needs no `ITEMS` capability or block entity.
- **Who asks:** every packager with its back to the block, whether the package came by hand, from a funnel or other
  automation, from a mechanical arm, a frogport or another packager. A repackager puts packages in whole and doesn't
  ask.

## The callback contract

`UnpackFn` is `fn(&mut dyn ServerHost, &Unpack<'_>, bool) -> bool`, on the server thread. It answers whether **all** of
the items go in.

1. **`simulate = true`** whenever something offers the packager a package. A funnel may do that every tick, so answer
   cheaply and change nothing. `false` leaves the package where it is.
2. **`simulate = false`** after a `true`: put every item in, and the tray slides in. It comes at once, except for a
   package other blocks' automation puts in: once that transfer is settled the callback is asked again, then told. If
   the answer has become `false` in between, because what went in before it filled the block, the package drops at the
   packager as a package entity.

| `Unpack` field | Meaning |
|---|---|
| `level`, `pos`, `state` | The block, behind the packager |
| `side` | The side of the block the packager is on |
| `items` | The package's stacks, at least one, none empty. An empty package is unpacked without asking |
| `order` | The order the package was packed for, when it carries one |

`OrderContext` is `PackageOrderWithCrafts`: the `stacks` ordered and the `crafts`, each a `pattern` slot by slot, `None`
for an empty slot, and a `count`. `crafting_information()` gives the pattern when the order is for exactly one craft, as
`getCraftingInformation` after `hasCraftingInformation`; use it to put items in a recipe's slots. Of an
order sent in several packages, one carries the context.

A pattern shorter than nine has no places: factory gauges set up in 0.2.8 or older saved the grid without its empty
slots, and keep it so until a player confirms the gauge's screen again. Create's crafters then ignore it.

## When it changes its mind or panics

- **`false` when it isn't simulated:** the package is gone, what the callback wrote stays and the tray doesn't move, as
  in Java: Create has taken the package by then. Check for room when simulated, and keep to the answer.
- **A panic** drops the registration ([A callback that panics](addon-api.md#a-callback-that-panics)), what it wrote is
  undone, and the package goes in as into any other block: through the `ITEMS` capability when there is one, and what
  finds no room there drops as items. When there is none the package stays, or drops if it was already taken.

## Create's own blocks

As Java's `AllUnpackingHandlers`, for a package from a packager:

- **Mechanical crafters** take a package packed for exactly one recipe slot by slot, one item each, and start with the
  recipe's empty slots left empty. A group smaller than the recipe's grid refuses it. Any other package fills them in
  order, also one from a gauge set up in 0.2.8 or older.
- **A basin** takes several stacks of one item, where everything else finds one slot an item.
- **A creative crate** takes everything and keeps nothing.

## Limits compared with Create

- **By block id only.** Java's registry also takes providers (a whole block tag at once).
- **The package itself isn't given**, nor its address: Java's handler gets neither.
