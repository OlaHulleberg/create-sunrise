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
- **Create's own targets** are dirt, coarse and rooted dirt (250 mB of water to mud), farmland (100 mB of
  water a moisture level), an empty cauldron (250 mB of water, 1000 mB of lava) and a water cauldron
  (250 mB a level). A behaviour registered for one of those blocks is asked first; where it answers `0`,
  Create's own is used. So an addon can give an empty cauldron its own fluid, as
  `CauldronSpoutingBehavior.CAULDRON_INFO` does in Java, by registering `minecraft:cauldron` and answering
  `0` for every other fluid.
- **Ids:** `namespace:path` of lowercase letters, digits and `_-.` (and `/` in the path), outside
  `create:` (`minecraft:` is allowed).

## The callback contract

A single callback `fn(&mut dyn ServerHost, &Fill, bool) -> u32` is asked twice per cycle:

1. **Start (`simulate = true`).** While an idle spout holds fluid over a registered target, it
   calls `Behaviour::fill(host, &fill, true)` on the server thread. Any answer above `0` starts a
   cycle. While the answer is `0` the callback is asked every tick, so the
   `simulate = true` path must be cheap and change nothing.
2. **Commit (`simulate = false`).** Fourteen ticks after the start (when `ProcessingTicks` reaches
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
  item path (`FillingBySpout`/`GenericItemFilling`), which stays Create's own; addons can add
  dynamic item filling for component- or fluid-dependent items there with `register_item_filling`
  (see [Dynamic item spouting](addon-spout-items.md)).
- **Replace instead of refuse:** Java's `BlockSpoutingBehaviour` registry refuses a second
  registration for the same id; this API replaces the first.
- **Alias check is by block id at registration:** `register_block` and `acts_as` refuse the same
  block id in either order; a block entity type id registered here is not matched against block
  aliases.
- **No contraption carry:** a spout's in-progress callback is not carried by a contraption; a
  moved spout starts idle.

## Spouting onto Create's basin (`register_basin_behaviour`)

From the release after `6.0.11-0.2.4`. Use `register_basin_behaviour(id, behaviour)` to spout into
`create:basin` (for example casting into a basin mould). `id` names the registration, not a block,
so several addons can share `create:basin`. It is refused in `create:` and, here only, in
`minecraft:` too (`RegisterSpoutingError::ReservedNamespace`); `register_block` and
`register_block_entity` accept `minecraft:` ids.

```rust
use create::api::spouting::{Behaviour, Fill, register_basin_behaviour};

/// Casts this mod's molten iron into basins standing on its casting table.
fn cast_into_basin(host: &mut dyn mod_api::ServerHost, fill: &Fill, simulate: bool) -> u32 {
    // Not this mod's fluid: not its own, answer 0.
    if fill.fluid != "mymod:molten_iron" {
        return 0;
    }
    // Not a basin this mod handles (one on its casting table): answer 0.
    let below = [fill.target[0], fill.target[1] - 1, fill.target[2]];
    let on_table = fill
        .level
        .block_state(&*host, below)
        .is_some_and(|state| state.block().id(&*host) == Some("mymod:casting_table"));
    if !on_table {
        return 0;
    }
    let take = fill.available.min(144);
    if !simulate {
        // Cast into the basin at `fill.target`, through its `ITEMS` capability, say.
    }
    take
}

// Inside Hooks::register:
register_basin_behaviour("mymod:basin_casting", Behaviour::new(cast_into_basin))?;
```

- **Order:** an idle spout over `create:basin` asks the basin behaviours with `simulate = true` in
  the order they were registered, until one answers above `0`; 14 ticks later only that
  registration is asked to commit. That is the only order promised: between addons that don't
  depend on each other, which registers first is not set, so don't count on being asked before or
  after another.
- **Answer `0` for what isn't yours:** a callback must answer `0` for any fluid or basin that isn't
  its own. One that answers above `0` for everything takes every cycle from the addons asked after
  it.
- **Answer the same at the commit:** a callback that answers above `0` with `simulate = true` and
  then `0` at the commit drains nothing, and once that cycle runs out the spout asks it first again:
  it keeps the spout to itself for good, and the addons after it are never asked. When the commit
  would take nothing, answer `0` to the simulated call.
- **Writing to the basin:** the callback may change the basin at `fill.target` through its `ITEMS`
  and `FLUIDS` capabilities or with `create::api::basin::apply_recipe`; all of them work from the
  callback.
- **Registering again:** registering the same `id` again replaces its behaviour where it stands in
  the order (it isn't moved behind the others) and invalidates any cycle the earlier registration
  started.
