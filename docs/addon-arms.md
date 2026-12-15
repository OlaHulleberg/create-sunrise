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

register_point("kitchen:pot", InteractionPoint {
    can_create: |_, properties| !properties.contains(&("sealed", "true")),
    input: Some(Input {
        slots: |_, _| 1,
        extract: take_dish,
    }),
    insert: add_ingredient,
})?;
```

- `take_dish(Transfer<'_>, Point, u16, u8) -> Option<ItemStack>` gets the point's
  level and position, a zero-based logical slot and the maximum amount. Return `None`
  for an empty slot. The logical slot need not be the machine's physical slot.
- `add_ingredient(Transfer<'_>, Point, ItemStack) -> Option<ItemStack>` returns what
  **did not fit**, `None` if all fit. Return the original stack on refusal. A zero-count
  stack is treated as `None`. On `Transfer::Simulate`, report only the unaccepted portion.
  On `Transfer::Commit`, returning the same item clamps any count above the offered stack
  to the offered count; returning a different item (such as a replacement container) replaces
  the arm's held stack, clamped to that item's stack limit (so returning a replacement
  container is only appropriate when the entire offered stack was consumed).
- Read through `transfer.host()` in either mode. Only write on `Transfer::Commit(host)`;
  recheck availability and return the actual result even if the earlier simulation fit.
  The arm can simulate several times without committing. A callback owns its transaction.
- Use `input: None` for an output-only point. Otherwise the first click selects an
  input and the next switches it to an output. Idle arms poll addon inventories.

## Scope

`register_point` takes a static namespaced block id outside `minecraft:` and `create:`.
A second registration replaces the first. Create's own built-in points take precedence
over `register_point`; `acts_as` aliases for `create:belt`, `create:depot`,
`create:deployer`, `create:mechanical_saw`, and `create:blaze_burner` do not inherit
Create's built-in points and may register their own point instead, while any other
built-in point in `point_kind` keeps precedence. No priority list, custom reach
geometry (the claw approaches the top face), per-point addon data or client-side
inventory access. This is an integration surface for addons such as Central Kitchen
and Slice & Dice, not a port of either addon.
