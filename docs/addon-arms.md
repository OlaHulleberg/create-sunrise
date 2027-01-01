# Mechanical arm points

## Design

Give an addon block one arm interaction type, named by its full block id. A cooking pot
can accept ingredients and expose only its finished dish; a slicer can accept produce
without exposing its tool slot. The addon owns these rules and its inventory. Create
owns selection, range, motion, scheduling and the held stack. No machine impersonation
or generic inventory access is required.

Use the same block-state predicate for client prediction and server discovery. Check the
saved identity again before transfer: a replacement block must never inherit the old
point. Save the id alongside the arm's existing relative coordinates and mode, not a
registration index. Skip unknown registrations on load, like `ArmInteractionPoint.deserialize`.

Search and capacity checks give the addon a read-only server; only pickup and delivery
give it a mutable one. Pass SDK stacks, including components, in both cases. Addons
must not change inventory during simulation and must report the actual transfer on commit.

## Registration

Register on both sides during mod registration. For example, with the addon's own
`take_dish` and `add_ingredient` inventory functions:

```rust
use create::api::arms::{Input, InteractionPoint, register_point};

register_point(
    "kitchen:pot",
    InteractionPoint::new(
        |_, properties| !properties.contains(&("sealed", "true")),
        add_ingredient,
    )
    .with_input(Input::new(|_, _| 1, take_dish)),
)?;
```

`InteractionPoint` and `Input` are built with `new` and the `with_` methods, never as struct
literals, so fields added later don't break your code.

- `take_dish(Transfer<'_>, Point, u16, u8) -> Option<ItemStack>` gets the point's
  level and position, a zero-based logical slot and the maximum amount. Return `None`
  for an empty slot. The logical slot need not be the machine's physical slot.
- `add_ingredient(Transfer<'_>, Point, ItemStack) -> Option<ItemStack>` returns what
  **did not fit**, `None` if all fit. Return the original stack on refusal. A zero-count
  stack is treated as `None`. On `Transfer::Simulate`, a remainder of the same item
  reports the unaccepted portion, and returning a different item counts as the whole stack
  accepted (`getDistributableAmount`), so the arm may choose the point. On `Transfer::Commit`, returning the same item clamps any count above the offered stack
  to the offered count; returning a different item (such as a replacement container) replaces
  the arm's held stack, clamped to that item's stack limit (so returning a replacement
  container is only appropriate when the entire offered stack was consumed).
- Read through `transfer.host()` in either mode. Only write on `Transfer::Commit(host)`;
  recheck availability and return the actual result even if the earlier simulation fit.
  The arm can simulate several times without committing. A callback owns its transaction.
- Leave out `with_input` for an output-only point (`DepositOnlyArmInteractionPoint`).
  Otherwise the first click selects an input and the next switches it to an output. Idle
  arms poll addon inventories.
- The claw aims at the block's centre, pointing down
  (`ArmInteractionPoint.getInteractionPositionVector`). Add `.with_top_face()` to aim at
  the centre of its top face instead, as Create's chutes and jukeboxes do
  (`TopFaceArmInteractionPoint`), or `.with_offset([x, y, z])` to aim at an explicit
  block-local position relative to the block's `[0, 0, 0]` corner (for example
  `[0.5, 1.0 / 16.0, 0.5]` for 1/16 above the bottom). Each offset coordinate must be
  finite and in `[-1.0, 2.0]` (one block of margin around the block); `register_point`
  rejects an invalid offset with `RegisterPointError::InvalidOffset`. `.with_offset`
  clears `top_face` and `.with_top_face` clears any offset. That offset is fixed along the
  world's axes: for a block that can be turned, keep its x and z at 0.5 or use the next one.
- From the release after `6.0.11-0.2.15`, `.with_offset_by_state(offset)` asks
  `fn(BlockState, &[(&str, &str)]) -> [f32; 3]` for that offset, with the block's state and its
  properties, as a Java point can read its `cachedState` in `getInteractionPositionVector`:

  ```rust
  /// Over the tray, an eighth from the front.
  fn tray(_: BlockState, properties: &[(&str, &str)]) -> [f32; 3] {
      let facing = properties.iter().find(|(key, _)| *key == "facing");
      match facing.map(|(_, value)| *value) {
          Some("east") => [0.875, 0.0625, 0.5],
          Some("south") => [0.5, 0.0625, 0.875],
          Some("west") => [0.125, 0.0625, 0.5],
          _ => [0.5, 0.0625, 0.125],
      }
  }

  InteractionPoint::new(|_, _| true, add_ingredient).with_offset_by_state(tray)
  ```

  - The server asks it each time the arm looks at the point, so the claw follows a block that is turned where it
    stands. A Java point keeps its first angles until the arm is loaded again.
  - On a structure or in a schematic that is turned, the aim turns with the block.
  - An answer out of `[-1.0, 2.0]` or not finite counts as none: the claw goes by `.with_offset`, called before it,
    else by the block's centre or its top face.
  - `.with_offset` and `.with_top_face` after it take it away.
- **Difference from Java:** a Java point overrides `getInteractionPositionVector` and
  `getInteractionDirection` freely; here the aim is the block's centre, its top face or an
  offset within a block of it, and the claw always points down.

## Scope

`register_point` takes a static namespaced block id outside `minecraft:` and `create:`.
Java lets an addon give any block a point, vanilla ones included; the port keeps the limit
of its other registration calls, so a `minecraft:` block cannot be registered. A second
registration replaces the first. Create's own built-in points take precedence
over `register_point`; `acts_as` aliases for `create:belt`, `create:depot`,
`create:deployer`, `create:mechanical_saw`, and `create:blaze_burner` do not inherit
Create's built-in points and may register their own point instead, while any other
built-in point in `point_kind` keeps precedence. No priority list, custom claw direction
other than straight down, per-point addon data or client-side inventory access.

Not offered yet, though Java has them: `canCreatePoint` receiving the level and the
position (here it gets only the state and its properties), `keepAlive` (called each tick
while an arm moves to the point to take from it), and which arm is asking. This is an integration surface for addons such as Central Kitchen
and Slice & Dice, not a port of either addon.
