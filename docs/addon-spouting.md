# Addon spouting (`create::api::spouting`)

`create::api::spouting` lets another mod's block or block entity take fluid from a `create:spout`
standing two blocks above it, the same path Create's own `BlockSpoutingBehaviour` registry uses
for cauldrons, farmland and mud
(`com.simibubi.create.content.fluids.spout.BlockSpoutingBehaviour`).

## Registering a target

Call `register_block` or `register_block_entity` from `Hooks::register` **on both sides**:

```rust
use create::api::spouting::{Behaviour, Fill, register_block, register_block_entity};

fn fill_mould(_host: &mut dyn mod_api::ServerHost, fill: &Fill, simulate: bool) -> u32 {
    let take = fill.available.min(250);
    if !simulate && take > 0 {
        // Fill the block at `fill.target` with `take` mB of `fill.fluid`.
    }
    take
}

// Inside Hooks::register:
register_block("mymod:mould", Behaviour::new(fill_mould)).expect("valid addon target id");
register_block_entity("mymod:casting_table", Behaviour::new(fill_mould))
    .expect("valid addon target id");
```

- **`register_block(id, behaviour)`** registers a block id.
- **`register_block_entity(id, behaviour)`** registers a block entity type id. When a spout has a
  target, it asks the target block's registration first, then its block entity's, as
  `BlockSpoutingBehaviour` looks up the block state before the block entity.
- **Replacing:** registering the same id again replaces the earlier registration (unlike Create's
  Java registry, which refuses a second registration for the same id). A block registration and a
  block entity registration are separate.
- **Ids:** `namespace:path` of lowercase letters, digits and `_-.` (and `/` in the path), outside
  `create:` (`minecraft:` is allowed).

## The callback contract

A single callback `fn(&mut dyn ServerHost, &Fill, bool) -> u32` is asked twice per cycle:

1. **Start (`simulate = true`).** While an idle spout holds fluid over a registered target, it
   calls `Behaviour::fill(host, &fill, true)` on the server thread. Any answer above `0` starts a
   cycle. While the answer is `0` the callback is asked every tick, so the
   `simulate = true` path must be cheap and change nothing.
2. **Commit (`simulate = false`).** Fifteen ticks after the start (when `ProcessingTicks` reaches
   `5`), the spout calls `Behaviour::fill(host, &fill, false)` with the fluid then in its tank
   (`Fill::available` is the current tank amount and `Fill::state` is the target's state then).
   The spout drains what the callback answers, capped to what is actually in the tank; a target
   may therefore take only part of a fill.
3. **Comparator.** A non-zero drain updates the spout's comparator; a `0` answer drains nothing
   and leaves the comparator unchanged.

`Fill` gives `level`, `spout`, `target`, `state`, `fluid` (registry id), `fluid_key` (the fluid
saved whole, a potion as its bottle) and `available`.

- **Called on the server thread**, in the spout's level tick, with the world open. The callback
  may use `create::api` reads and `host`. Block changes made inside the callback reach Create only
  after the round of block entities.
- **Mid-cycle changes:** a cycle whose target block or registration changes or disappears before
  the commit does not call `fill(..., false)`; the spout's timer simply runs out.
- **Not saved:** the in-progress callback identity lives with the spout's block entity and is not
  saved. Saving and loading (or a chunk unload) drops it, as Create drops a spout's in-progress
  callback: the timer resumes from `ProcessingTicks`, but no callback runs for the old cycle.
- **Conflicts:** malformed ids, `create:` ids, and blocks acting as Create's
  (`create::api::blocks::acts_as`) are refused — an aliased depot or belt would have two paths
  driving one spout. `acts_as` refuses a block registered here in turn, while `minecraft:` ids and
  other addon roles (kinetic parts/forwarders, belt processing, Redstone Link participants) are
  allowed in either order.

## Limits compared with Create

- **Block-spouting only:** this is the spout's `BlockSpoutingBehaviour` path for a target two
  below. Filling buckets, bottles and `create:filling` recipes on a belt or depot is the separate
  item path (`FillingBySpout`/`GenericItemFilling`) and stays Create's own.
- **Replace instead of refuse:** Java's `BlockSpoutingBehaviour` registry refuses a second
  registration for the same id; this API replaces the first.
- **Alias check is by block id at registration:** `register_block` and `acts_as` refuse the same
  block id in either order; a block entity type id registered here is not matched against block
  aliases.
- **No contraption carry:** a spout's in-progress callback is not carried by a contraption; a
  moved spout starts idle.
