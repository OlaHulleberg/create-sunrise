# Belts feeding an addon's block (`create::api::belt_input`)

A belt only puts its items into a block that says it takes them (`DirectBeltInputBehaviour`). At any other block, one
with an inventory too, the belt drops them over an open side or stops at a solid one. Register a block to have belts,
tunnels, funnels and Create's machines hand items to it, as a Java addon adds the behaviour to its block entity.

## Registering

```rust
use create::api::belt_input::{BeltInput, register_belt_input};

// Inside Hooks::register. Into the block's ITEMS capability, from every side:
register_belt_input("mymod:crate_table", BeltInput::new())?;

// A depot-like block: one stack at a time, funnels on top, items from the sides only.
register_belt_input(
    "mymod:trading_depot",
    BeltInput::new()
        .allowing_belt_funnels()
        .only_insert_when(|_host, _block, side| side != mod_api::Direction::Up)
        .considered_occupied_when(|host, block, _side| holds_something(host, block))
        .with_insertion(|host, block, items, side, simulate| {
            put_in(host, block, items.stack, side, simulate) // how many are left
        }),
)?;
```

| `BeltInput` | Create | Without it |
|---|---|---|
| `only_insert_when(f)` | `onlyInsertWhen` | takes items from every side |
| `considered_occupied_when(f)` | `considerOccupiedWhen` | never occupied |
| `allowing_belt_funnels()`, `allowing_belt_funnels_when(f)` | `allowingBeltFunnels`, `allowingBeltFunnelsWhen` | funnels on top stay plain funnels |
| `with_insertion(f)` | `setInsertionHandler` | the block's `ITEMS` capability |

- **Where:** from `Hooks::register`, on the server or on both sides. Clients never ask. Registering a block again
  replaces what it had.
- **Ids:** a block outside `create:` and `minecraft:`. A block that acts as one of Create's (`acts_as`) takes items as
  that one does and is refused, either way round. Any other role is fine beside it: a kinetic part, a setting, an arm
  point.
- **`side` is the way the items move**, as in Java: an item on a belt running east has side `East` and enters through
  the block's west face. A funnel on top gives the way it faces.
- **The `ITEMS` capability is asked with that same side**, not with the face the items come in at. This is Java's
  `defaultInsertionCallback`; a block whose handler differs by side wants `with_insertion`.

## Who asks what

| | `only_insert_when` | occupied | insertion |
|---|---|---|---|
| A belt's end | yes; else the items wait | no | not simulated first |
| A tunnel, for the block beside the belt | yes; else the block is passed by | no | a brass tunnel simulates first |
| Saw, crushing wheels, item drain | yes; else the items wait inside | no | not simulated first |
| Mechanical crafter | only without an `ITEMS` capability on that face: a no throws the result out. With one the insertion is called whatever it says | no | not simulated first |
| Basin | yes; else it doesn't turn its spout there | no | its output goes through the `ITEMS` capability |
| Weighted ejector, onto where it lands | no | no | simulated first |
| A pushing belt funnel on top | yes; else it waits | yes | simulated first |

So a crafter pointing at a belt that stands still or comes toward it keeps its result until the belt takes it, as in
Java. Turn the belt round, or put a depot or a chest there.

An insertion callback answers how many items are left. With `simulate` it changes nothing. Since a belt doesn't simulate
first, answer for the whole stack when it isn't simulated too: what is left stays on the belt and is offered again.

`Transported` also carries the item's `angle` and `side_offset`, for a block that shows it where it came from.

If a callback panics the registration is dropped ([A callback that panics](addon-api.md#a-callback-that-panics)). What
an insertion wrote is undone and the stack stays where it was.

## Belt funnels

Over a block that allows them a funnel placed on top becomes a belt funnel, as over a depot. With a predicate Create
looks when the funnel is placed and when a block beside it changes. A pushing one hands over from the inventory behind
it. A pulling one takes nothing by itself: the block gives its items to it, with `export_to_belt_funnel`.

## Handing items on

An addon machine passes its own items on the way Create's do:

```rust
use create::api::belt_input;

// A pulling belt funnel on top that faces against the way the items go takes them first.
let left = belt_input::export_to_belt_funnel(host, level, pos, Some(side.opposite()), &stack, false);
if left.is_none() && belt_input::accepts(host, level, next, side) == Some(true) {
    let left = belt_input::insert(host, level, next, side, &stack, false);
}
```

- **`accepts`** is `canInsertFromSide` of what stands there, Create's or registered; `None` when nothing takes items
  that way. It says nothing of room.
- **`insert`** is `handleInsertion`, and answers how many are left. It doesn't ask `accepts`.
- **`export_to_belt_funnel`** is `tryExportingToBeltFunnel`: `None` when there is no pulling belt funnel on top (facing
  `side`, if given), else how many are left. A powered funnel takes none.

Call them on the server, outside a transaction or in one; nothing is kept between calls. A transaction that aborts puts
the items back, but not what was told of them: a sound, a funnel's flap, a smart observer's pulse, an advancement.

## Limits compared with Create

- **The insertion answers a count, not a stack.** Java's may give back another item.
- **`Transported` leaves out** the stack's position along the belt, where it was put on and a fan's progress on it.
- **Of a stack that fits only in part a funnel moves that part**, where Java's funnel moves nothing. Create's own depots
  and machines behave so in the port too.
