# Addon blocks on contraptions

## Design

An addon block need not act as a Create block to travel as an actor, handle use, hang
from another block, seat a passenger or share its inventory. Register each behaviour
separately in `Hooks::register` on both sides, using the same full block id. A second
registration replaces only that callback. Block ids must be outside `minecraft:` and
`create:`. Nothing here changes a tag or registers the block itself.

The engine moves the actor's centre with the structure, computes motion and visits,
and applies controls. The server calls the addon without holding the registry lock.
A train conductor block is registered separately with
[`create::api::trains::conductors`](addon-conductor-interactions.md); its valid states
take Create's conductor clicks on carriages instead of a moving interaction.
It rebuilds actors from the structure's blocks, not saved callback numbers. Bearings,
clockwork bearings (each hand a structure of its own), linear structures, minecart contraptions
and carriages share this actor path. An addon block that holds
and turns a bearing's structure registers as a hinge with
[`create::api::contraptions::hinge`](addon-hinge.md); its moving blocks travel by this same path.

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
moving::register_active_area(r, "example:counter", |_| [0.0, -1.0, 0.0]).unwrap();
moving::controlled(r, "example:counter").unwrap();
moving::register_moving_interaction(r, "example:panel", use_panel).unwrap();
moving::register_attachment(r, "example:panel", |_, face| face == Direction::Down).unwrap();
moving::register_seat(r, "example:bench").unwrap();
moving::register_sliding_door(r, "example:glass_door").unwrap();
moving::register_simple_storage(r, "example:crate").unwrap();
moving::register_mounted_items(r, "example:linked_chest", open_channel).unwrap();
moving::register_contraption_use(r, "example:pattern_schematic", use_pattern).unwrap();
```

- `StartMoving` comes on the first active tick, again after a reload, and again after
  every stop (Create calls it once, at assembly). When a drive stops, one landing gives
  `StopMoving`, `StartMoving`, `Tick`, `StopMoving`. The first nonzero movement and
  subsequent changes of grid cell give `VisitNewPosition` before `Tick`, at most once
  per tick, not once for every intermediate cell. `position` is the world centre;
  `motion` is its displacement and `relative_motion` is that vector turned back into
  the structure's frame. `local` and `state` describe the mounted block, not a block
  in the level at `position`.
- `register_active_area` is `getActiveAreaOffset`: `position` and the cells visited are that far
  from the block's centre, turning with the structure. The callback gets the state properties
  and is asked once, as the structure assembles or loads.
- The `actor` (`MovementContext`) also has, during its callback:
  - `set_stalled(true)` holds the structure still until `set_stalled(false)`, as a drill does
    while it digs: pistons, bearings, pulleys, carts and trains alike. A stalling actor gets
    `Tick` and no `VisitNewPosition`. Controls that turn it off let go, and so does a panic; a
    plain `StopMoving` doesn't.
  - `data()` and `set_data(compound)` are the actor's own `MovementContext.data`: saved with the
    structure, together with its stall, and gone when it lands. After a reload the
    actor goes on with `Tick`, without another `StartMoving`, as Create's do. On a cart put down
    from its item it gets one more, with its data and stall, which Create's don't. Clients don't
    get the data.
  - `block_data(host)` is the block entity data the block was taken with.
  - `collect_or_drop(host, stack)` puts items into the structure's storage and drops the rest.
  - `items(host)`, `extract_item(host, amount, exact, test)` and `insert_item(host, stack)` are the
    structure's shared storage (`contraption.getStorage().getAllItems()`), as Create's funnels
    and deployers use it, [another addon's items](#items-the-addon-keeps-itself) after its own.
    `own_items()` and `set_own_item(slot, stack)` are the slots of the
    actor's own block (`getItemStorage`).
  - `dispense(host, stack, cell)` fires one of a stack as a dispenser on a structure does,
    `dispense_default` throws one out as a dropper does, and `put_back` stores what an item
    turned into. See [Dispensers](#dispensers).
  - `turned(vector)` turns a direction as the structure is turned, and `set_block_data(data)`
    sets the block entity data the block lands with.
  - `fluids(host)` and `drain_fluid(host, &fluid)` read and drain the structure's tanks, those
    with a storage kind of their own left out.
  - `contraption` tells structures apart (an `Eq` and `Hash` id, for the running game only).
- A stop, reversal through Create's stop path or disabling by controls ends an active
  run with `StopMoving`. Resuming starts another. Turning an actor off by controls sends
  `StopMoving` (Create only cancels its stall there). Do not rely on a final callback on
  unload. The controls match the block's own item, not necessarily its block id.
  `controlled` accepts an **item** id as a filter; an itemless block responds only to
  unfiltered controls. `register_always_active` keeps controls of any kind from turning the
  block off, as with a blaze burner. An `acts_as` block with a Create actor keeps that actor.
- `use_panel(&mut dyn ServerHost, &MovingInteraction) -> bool` receives level, player,
  hand, local offset and state after server reach and spectator checks. True consumes
  the click and swings the hand; false allows normal handling, including storage.
  Seats take ordinary use first. Carriages send main-hand use only and reserve the wrench.
- Both callbacks can read and change the structure's blocks: `block(local)` (a click's takes the
  host too) and `set_block(host, local, state)`, as `contraption.getBlocks()` and
  `AbstractContraptionEntity.setBlock` in Java. Players see the new state, and it is saved and
  lands. The block entity data and the actor stay, and `state` in the context stays what it was
  until a reload. What a `StopMoving` changes as the structure comes apart lands. `set_block`
  answers false where the structure has no block.
- `register_sliding_door` is Java's `SlidingDoorMovementBehaviour` on a door block of your own
  (with `facing` and `open`): trains at a station and elevators at a floor open it as the
  station's or floor's door control says, and close it as they leave. It changes the state only;
  the slide is drawn by your block entity renderer or not at all. On any other structure an open
  one shuts as the structure starts moving, with an open door in the world right in front of it.
- From the release after `6.0.11-0.2.11`, `register_unsupportive` adds faces the block pushes nothing with
  (`BlockMovementChecks.registerNotSupportiveCheck`), such as the front of a drill. A block acting as
  Create's drill, saw or portable storage interface needs it for its front: Create's own rule names
  only its own blocks. It answers yes or leaves the face to Create's rules; it can't make a face
  support again. A piston, a chassis, a sticker and slime take nothing by such a face; glue put on by hand and
  what hangs on to the block still do. Register it on both sides, for the
  outlines of super glue and of a chassis' range.
- Attachment predicates get the state properties and direction **toward the support**.
  They add faces to the existing rules, not permission to move an immovable block. Register them on
  both sides, for super glue's outline.
- Seats use Create's moving passenger and landing rules: as in Create, a seat that moves into
  a solid block puts its rider off on top of that block, unless contraption controls turned the
  seats off. This does not install a
  stationary click handler or dyeing. A package that lands on a standing addon seat is
  seated, though players and mobs are not. Storage uses the existing simple mounted storage
  path: provide a block entity exposing an unsided `ITEMS` handler that allows exact
  extraction and reinsertion. Its stacks join the structure's shared inventory and may
  be used while moving. 1 to 6 full rows of 9 slots open a generic mounted menu; give the
  block a custom menu with [`create::api::mounted_menus`](addon-mounted-menus.md) for another
  count or a custom screen.
  Without one, another count opens nothing and the click is used up. Any slot count still works
  for actor storage and restoration. On landing, a stack goes back to its own slot first, then
  to any other slot of the block; only what fits none drops, rather than disappearing.

## Items the addon keeps itself

`register_simple_storage` moves a block's items into the structure. A block that only points at
its items, such as a chest on a shared channel, registers with
`register_mounted_items(r, block, open)` instead, Create's `MountedItemStorageType` for a
storage of the addon's own:

```rust
fn open_channel(block: &MountedItems<'_>) -> Option<Box<dyn ResourceHandler<ItemResource>>> {
    Some(Box::new(ChannelItems(channel_in(block.data)?)))
}
```

- Assembly takes no items. The block's saved data rides with the structure, is in its save, and
  goes back to the block entity when it lands. `MountedItems` gives `open` the block id and
  that data; `None` means the block shares nothing now.
- Create opens the handler each time it uses the structure's shared inventory: actors that
  collect or use items, funnels, droppers and dispensers (to top up their last item and for what
  one turned into), an addon actor's `items`, `extract_item`, `insert_item`, `collect_or_drop`
  and `put_back`, portable storage interfaces, a train's item conditions and its mail at
  a station, and a furnace cart's coal. Nothing is copied, so two carried chests on one channel
  and one that stands show the same items.
- The handler's writes must join the transaction they are given, as any `ITEMS` handler's do.
  An abort then undoes them with the rest.
- These slots come after those the structure carries itself: its storage blocks, then its depots and
  creative crates. Where it takes items it goes slot by slot in that order; where it puts them it
  may fill up the same items everywhere before it uses an empty slot (deployers, funnels). So a
  creative crate on the same structure gives its item before your chest does, and swallows whatever
  your chest doesn't already hold some of. In Java all of them lie in one map by position
  (`MountedStorageManager`), so whether a crate comes before or after another block there depends on
  where they stand.
- Such a block never rides as a [plain store](#storage), also after a panic dropped its
  registration.
- The data does not change while it rides, so a storage that keeps items in its own mounted
  data needs `register_simple_storage`. A block has one of the two; the later registration
  stands.
- Clicking the block opens nothing. Java's default opens a generic menu for 1 to 6 rows of 9
  slots; an addon opens its own menu from `register_moving_interaction`, whose
  `MovingInteraction::block_data(host)` is the data `open` gets.
- A panic in `open` or in the handler undoes what that call wrote and drops the registration.
  A panic in the `SnapshotJournal` your handler writes with isn't caught: it runs when the game ends
  the transaction, and the game then stops Create's level tick until it is started again.
- Create opens the handler again for every slot a hopper or funnel looks at through a portable
  storage interface, so keep `open` cheap.
- Don't put items into the same structure's own storage from inside the handler: a train's and a
  cart's cargo is out of it while Create works on it, and what you add is lost.

## Dispensers

`register_mounted_dispense(r, item, callback)` is `MountedDispenseBehavior.REGISTRY`: what a
dispenser on a moving structure does with an item of yours. The callback gets the host, the
dispenser's `MovementContext`, the stack and the cell reached, and returns what is left of the
stack. An item without one is thrown out, its behaviour in a standing dispenser unused, as the
mod API can't run that without the dispenser.

A dispenser block of your own registers its slots with `register_dispenser_storage` (no other
actor, portable interface or fuel reaches them) and fires from a movement behaviour. This one
throws out one of its first stack in each block it comes to:

```rust
moving::register_dispenser_storage(r, "example:thrower").unwrap();
moving::register_movement_behaviour(r, "example:thrower", |host, actor, event| {
    let MovementEvent::VisitNewPosition(cell) = event else { return };
    let slots = actor.own_items().unwrap_or_default();
    let Some(slot) = slots.iter().position(Option::is_some) else { return };
    let left = actor.dispense(host, slots[slot].clone().unwrap(), cell);
    actor.set_own_item(slot, left);
}).unwrap();
```

## Storage

`register_simple_storage` makes a block's own item slots part of the structure's storage. A block of another mod that isn't
registered rides as such storage all the same if it is a plain store: every slot of its item handler is a slot of its
own block entity and takes any item (`FallbackMountedStorage`). A block with a handler or insert rule of its own rides
as a block and keeps its items, and one registered with `register_mounted_items` is asked for its handler instead. To keep a plain store out, call `register_no_fallback_storage(r, "example:crate")`;
a data pack uses the block tag `create:fallback_mounted_storage_blacklist`, to which a mod's own files can't add. Depots and creative
crates are part of the same storage: `items()`, `extract_item` and `insert_item` reach them, and a creative crate gives
without end and swallows what it is given.

## Mounted fluids and portable fluid interfaces

A plain addon block with a `FLUIDS` capability (`Registrar::block_fluids`) can ride any
contraption, cart or train with its fluid: register it with
`create::api::trains::fluids::register_mounted_fluid(r, block, options)` in `Hooks::register`,
with an optional filter and optional storage kind. When the structure assembles its tanks are
snapshotted, saved with the structure, shown to clients in the carried block entity's `fluids`
data and written back with `replace_data` when it lands or is refused; unreadable fluids,
component fluids and over-capacity amounts stay in that saved data. By default its tanks join
Create's mounted fluid storage; a custom kind is reached only by interfaces registered for
that kind. An addon block acting as `create:portable_fluid_interface` can be registered with
`fluids::register_fluid_interface(r, block, options)` after `blocks::acts_as`: it pairs only
with the same block id and reaches only its chosen kind. See [Mounted fluids and portable
fluid interfaces](addon-mounted-fluids.md) for the contract and limits, and the actors and
storage below for the shared mounted-storage rules.

## Item use, actors and deployer filters

`register_contraption_use(r, item, callback)` registers an item's use on any moving
structure, beside blocks' own click handlers. Register it on both sides: the callback runs on
the server, but a client only sends clicks on blocks with no use of their own (stone, a drill)
for an item it knows. On a player's click on any moving block, train carriages included, before
seats, train conductors and controls, addon interactions, Create's block uses and mounted menus
open, Create asks the callback registered for the item in the main hand; the off hand is never
asked. The click has already passed Create's reach and spectator checks.

```rust
use create::api::contraptions::{self as moving, ContraptionUse};

fn use_pattern(host: &mut dyn ServerHost, q: &ContraptionUse<'_>) -> bool {
    if q.player.entity().is_shift_key_down(host) != Some(true) {
        return false;
    }
    let Some(actors) = moving::actors(host, q.contraption) else {
        return false;
    };
    // Flood-fill the connected same-facing deployers from the clicked actor (at most 512).
    let connected = connected_deployers(host, q, &actors);
    let Some(applied) =
        moving::set_deployer_filters(host, q.contraption, &connected, Some(q.stack))
    else {
        return false;
    };
    // Show `applied` in the action bar.
    let _ = applied;
    true
}

// In Hooks::register:
moving::register_contraption_use(r, "example:pattern_schematic", use_pattern).unwrap();
```

- The callback receives `ContraptionUse`: level, player, hand, the held `stack` (the item
  registered for, with its components), the clicked block's `state` and `local` offset on the
  structure, and a `ContraptionRef` for `actors` and `set_deployer_filters`. Return `true` to
  consume the click and swing the hand; return `false` to let the click continue as if the
  registration were absent. Only an item whose id is registered triggers it; an empty hand
  does not. Sneaking and item components are read from the query and host (`EntityRef`'s
  shift-key read, `ItemStack` components); the item is not consumed or changed.
- `actors(host, contraption)` lists the structure's actors in the structure's order, each
  with its `local` offset and block `state`: drills, saws, harvesters, ploughs, rollers,
  deployers, redstone contacts, portable storage and fluid interfaces, lit campfires, bells,
  dispensers, droppers, funnels, basins, blaze burners, sliding doors (not on elevators and
  trains), and addon blocks that act as one of these or are registered with
  `register_movement_behaviour`. This is shorter than Java's `Contraption.getActors`, which also
  has, among others, seats, contraption and train controls, fluid tanks, stabilized bearings and
  unlit campfires. It works on anchored structures (pistons, bearings, gantries,
  pulleys, elevators, clocks...), carts and train carriages alike. `actors` returns `None`
  when the structure is gone, outside the callback that handed out the reference, or inside
  one of Create's own writes.
- `set_deployer_filters(host, contraption, locals, filter)` sets the filter slot of every
  carried deployer actor at an offset in `locals`, in one batch: `Some(stack)` sets the filter
  to that item with its components without consuming anything or changing the hand, and
  `None` or an empty stack clears it. Other offsets and blocks are ignored; it returns `Some` of
  how many offsets named a carried deployer. `None` means nothing was changed: the stack can't be
  saved, the structure is gone, or the call came outside the callback or inside one of Create's
  own writes. The filter becomes the carried `Filter` block-entity data and the filter its
  movement reads while riding (what an empty hand takes from moving storage must pass it, and a
  held item that doesn't goes back into the storage, or drops, after its next use); when the
  structure lands the standing deployer gets the filter in its block data and filter slot, with
  `FilterShown` for its renderer. `FilterAmount` and `UpTo` are untouched. The structure's save
  is marked and its clients told once for the batch.
- A `ContraptionRef` is a copyable handle for the callback that handed it out only: a copy
  kept after the callback names no structure (`actors` and `set_deployer_filters` return
  `None`). `register_contraption_use` accepts item ids outside
  `create:` and `minecraft:`, replaces an earlier callback for the same item, and drops a
  callback that panics until the game restarts or the item is registered again, like the
  other hooks in [the API guide](addon-api.md).

Not exposed: Create's deployer movement behaviour as a blueprint/schematic printer (a moving
deployer repeating a pattern), the schematicannon's printer and blueprint, the schematic
table's pattern slot and source tracking, the clone tool and quill upload handler. The
connected-deployer search is the addon's (using `actors`); this API only supplies the click
hook, actor list and filter write bulk-applying a pattern schematic needs, as an addon doing
the same in Java through `AbstractContraptionEntity` and `MovementContext` does.

## Drawing a moving block

From the release after `6.0.11-0.2.11`, `register_movement_renderer` draws a block while it moves
(`MovementBehaviour.renderInContraption`), over the model of its state, which Create draws as
before:

```rust
use create::api::contraptions::render::{MovingRender, register_movement_renderer};
use mod_api::{BlockEntityDrawContext, ClientHost};

fn draw_fan(host: &dyn ClientHost, draw: &mut dyn BlockEntityDrawContext, at: &MovingRender<'_>) {
    let turned = at.time as f32 * at.animation_speed / 20.0;
    draw_blades(host, draw, at.state, turned);
}

register_movement_renderer(r, "example:fan", draw_fan, false).unwrap();
```

- Draw from the block's own corner: Create has put the draw where the block is, turned as the
  structure is. The renderer is called on clients only, every frame on anchored structures and once
  a tick on trains and minecart contraptions.
- `MovingRender` has the block's `state`, its offset `local`, its block entity's client `data`,
  the `time` in ticks, its `motion` in the structure's own frame, `animation_speed` as Create's
  `getAnimationSpeed`, and whether it is `disabled` by controls or the structure `stalled`.
- The last argument is whether the block entity's own renderer draws it too
  (`disableBlockEntityRendering` is its opposite).
- An `acts_as` block is drawn without the parts Create draws for its own block if it keeps its own
  renderer or the last argument is `false`.
- It needs no movement behaviour, though controls turn off only blocks that have one.
- Transforms and lights left on the draw are taken off again. A renderer that panics is
  [dropped](addon-api.md#a-callback-that-panics).
- On a clockwork bearing's hands `motion` is zero, and `disabled` and `stalled` are false.

This is a server behaviour subset, not a virtual level or mounted kinetic
networks. Of Java's `MovementBehaviour`, `mustTickWhileDisabled`, `onSpeedChanged` (compare
`motion` between ticks), `canBeDisabledVia` other than the block's own item, an active area that
changes on the way are not here.
