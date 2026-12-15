# Addon blocks on contraptions

## Design

An addon block need not act as a Create block to travel as an actor, handle use, hang
from another block, seat a passenger or share its inventory. Register each behaviour
separately in `Hooks::register` on both sides, using the same full block id. A second
registration replaces only that callback. Block ids must be outside `minecraft:` and
`create:`. Nothing here changes a tag or registers the block itself.

The engine moves the actor's centre with the structure, computes motion and visits,
and applies controls. The server calls the addon without holding the registry lock.
It rebuilds actors from the structure's blocks, not saved callback numbers. Bearings,
linear structures, minecart contraptions and carriages share this actor path; clockwork
bearings do not tick actors (matching Create's own actors).

## Registration

For example, inside registration with the addon's `record_visit` and `use_panel`:

```rust
use create::api::contraptions::{self as moving, MovementEvent};
use mod_api::Direction;

moving::register_movement_behaviour(r, "example:counter", |host, actor, event| {
    if let MovementEvent::VisitNewPosition(cell) = event {
        record_visit(host, actor.level, cell);
    }
}).unwrap();
moving::controlled(r, "example:counter").unwrap();
moving::register_moving_interaction(r, "example:panel", use_panel).unwrap();
moving::register_attachment(r, "example:panel", |_, face| face == Direction::Down).unwrap();
moving::register_seat(r, "example:bench").unwrap();
moving::register_simple_storage(r, "example:crate").unwrap();
```

- `StartMoving` precedes the first active `Tick`. The first nonzero movement and
  subsequent changes of grid cell give `VisitNewPosition` before `Tick`, at most once
  per tick, not once for every intermediate cell. `position` is the world centre;
  `motion` is its displacement and `relative_motion` is that vector turned back into
  the structure's frame. `local` and `state` describe the mounted block, not a block
  in the level at `position`.
- A stop, reversal through Create's stop path or disabling by controls ends an active
  run with `StopMoving`. Resuming starts another. Do not rely on a final callback on
  unload. The controls match the block's own item, not necessarily its block id.
  `controlled` accepts an **item** id as a filter; an itemless block responds only to
  unfiltered controls. An `acts_as` block with a Create actor keeps that actor.
- `use_panel(&mut dyn ServerHost, &MovingInteraction) -> bool` receives level, player,
  hand, local offset and state after server reach and spectator checks. True consumes
  the click and swings the hand; false allows normal handling, including storage.
  Seats take ordinary use first. Carriages send main-hand use only and reserve the wrench.
- Attachment predicates get the state properties and direction **toward the support**.
  They add faces to the existing rules, not permission to move an immovable block.
- Seats use Create's moving passenger and landing rules. This does not install a
  stationary click handler or dyeing. Storage uses the existing simple mounted storage
  path: provide a block entity exposing an unsided `ITEMS` handler that allows exact
  extraction and reinsertion. Its stacks join the structure's shared inventory and may
  be used while moving. Mounted menu opening supports chest row multiples (`9, 18, 27, 36,
  45, 54`, with 27- and 54-slot container screens registered), while any slot count still
  works for actor storage and restoration. Refused stacks on landing drop rather than
  disappearing.

This is a server behaviour subset, not a virtual level, a saved per-actor data API,
custom rendering, arbitrary active offsets, stalling or mounted kinetic networks.
