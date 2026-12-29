# Dynamic item spouting (`create::api::spouting::register_item_filling`)

Use `register_item_filling` to let an addon fill items on belts and depots under a `create:spout`
when Create's built-in filling cannot decide from the item id and fluid alone: items whose
eligibility or result depends on their components or on a fluid's contents, as Some Assembly
Required's filled sandwiches do (`FillingBySpout` / `GenericItemFilling`).

Create's own filling always runs first: `create:filling` recipes, a sequenced assembly's filling
step, glass bottles and empty buckets. A dynamic item-filling callback is asked only when Create
passes an item on a belt or depot under a spout.

An item that has a fluid handler (`ITEM_FLUIDS`), such as a canister, needs no callback: it is filled
through its handler, by spouts and by hand from basins and creative tanks, with as much as it takes.
The handler is asked last, when no callback answers for the item.

## Registering a callback

Call `register_item_filling(id, callback)` from `Hooks::register` on the server (or on both sides;
clients never ask). `id` names the registration, not a block or item, and must be a valid
namespaced id outside `create:` and `minecraft:`. Malformed and reserved ids return
`RegisterSpoutingError::InvalidId` or `RegisterSpoutingError::ReservedNamespace`.

```rust
use create::api::spouting::{ItemFill, ItemFillResult, register_item_filling};

fn fill_sandwich(fill: &ItemFill<'_>, _simulate: bool) -> Option<ItemFillResult> {
    // Only this mod's bread with this mod's soup; leave every other item to Create or another
    // callback.
    let Some(id) = fill.stack.item().id(fill.host) else {
        return None;
    };
    if id != "mymod:bread" || fill.fluid != "mymod:tomato_soup" {
        return None;
    }
    let mut output = fill.stack.clone();
    output.set_count(1).ok()?;
    // Change `output`'s components (for example add the filling) from `fill.stack`/`fill.fluid`.
    Some(ItemFillResult::new(250, output))
}

// Inside Hooks::register:
register_item_filling("mymod:bread_soup_fill", fill_sandwich)?;
```

- **Callbacks are asked in registration order**, and the first well-formed answer is used.
  Registering the same `id` again replaces its callback where it stands (it isn't moved behind
  the others); a cycle already running commits through the replacement. There is no unregister
  call.
- **A panic counts as `None`:** a callback that panics is logged once naming your mod, and that
  registration is dropped until the game restarts (or the `id` is registered again); callbacks
  after it are asked as if it had answered `None`. See
  [A callback that panics](addon-api.md#a-callback-that-panics).
- **Do not claim other mods' items:** answer `None` for anything that isn't yours, so callbacks
  registered after yours can answer. Between independent addons the order isn't otherwise promised.

## The callback contract

`ItemFillFn` is `fn(&ItemFill<'_>, bool) -> Option<ItemFillResult>`. It runs on the server thread,
with reads through `ItemFill::host`, and must change nothing itself: it returns the replacement
stack and the fluid to drain.

| `ItemFill` field | Meaning |
|---|---|
| `host: &dyn ServerHost` | The server, for `create::api` reads (filters, tags, item keys, ...) |
| `level: LevelRef` | The level containing the spout, belt or depot |
| `spout: [i32; 3]` | The spout's position, two blocks above the belt or depot |
| `stack: &ItemStack` | The stack on the belt or depot, with its components as the game holds them |
| `fluid: &'static str` | The fluid's registry id (`minecraft:water`, `create:potion`, ...) |
| `fluid_key: String` | The fluid saved whole, a potion as its filled bottle (`tank::Fluid::key`) |
| `available: u32` | Fluid currently in the spout's tank, in mB |

`ItemFillResult::new(drain, output)` carries:

- **`drain`:** fluid in mB to drain from the spout at the commit, above `0`. Results with
  `drain == 0` are ignored. A `drain` above `available` is not ignored: the item is held under the
  spout until the tank holds that much, as Create holds a bucket under a spout with less than a
  bucket in it.
- **`output`:** the replacement stack for the single filled item. It must hold exactly one item
  (and not air); its components are kept. Results with another count or air output are ignored.

The callbacks are asked as Create asks its own filling (`SpoutBlockEntity` asking
`GenericItemFilling`): every time, in registration order, until one gives a well-formed answer
(`drain` above `0`, one item, not air). `None`, an ill-formed answer and a panic go on to the next
callback. That first answer decides:

1. **Arriving (`simulate = true`).** An item arriving under a spout that holds fluid is held if a
   callback answers, whatever the spout is doing: idle, in the middle of another item's cycle or
   at its commit tick, and whether or not the tank holds `drain`. If none answers, the item
   passes on along the belt or is left unlocked on the depot.
2. **Held (`simulate = true`).** While a cycle runs the held item waits and no callback is asked.
   Once the spout is idle the callbacks are asked again each tick: while the answer's `drain` is
   more than the tank holds the item stays held; once it is not, the spout's 20-tick cycle starts
   (playing Create's spouting sound).
3. **Commit (`simulate = false`).** Fifteen ticks after the cycle starts, at its 5th-last tick, the
   callbacks are asked in order again with `simulate = true`, and the first to answer is asked with
   `simulate = false`. Its answer drains `drain` from the tank and replaces one item with `output`;
   the spout's cycle runs out over the remaining ticks. A `drain` above what is in the tank then
   (in either answer) drains nothing and makes nothing: the item stays held, and the next cycle
   starts once there is enough. If the commit answers `None` or an ill-formed result, nothing
   drains and no item is made. On a depot the item stays and the spout tries it again: a new
   20-tick cycle starts, with its sound, for as long as the callback answers `simulate = true`. On
   a belt the item goes on. So answer `None` to `simulate = true` too for an item you won't fill. A
   callback that panics is dropped and not asked again.

The `simulate = true` path is asked often (as an item arrives, each idle tick it is held and at
the commit), so it must be cheap and change nothing. The commit is asked with the fluid and stack
then present, so `available` can be lower than at the start.

Nothing remembers which callback started a cycle: the spout saves only its `ProcessingTicks`, as
Create's does. A spout saved and loaded (or unloaded with its chunk) in the middle of a cycle
resumes its timer, and at the commit tick the callbacks are asked in order as above, so an item
held there is filled as it would have been without the restart. Re-registering an `id` mid-cycle
likewise lets the replacement answer at the commit.

## On belts and depots

Create's spout path applies the answer to one item, leaving the rest of a stack as it was:

- **On a belt:** one item of the stack becomes `output` (components and all, carried by the belt's
  item key) and the rest stays held with its original components. Fan processing is cleared; the
  new item is not locked, so it is offered again as it arrives.
- **On a depot:** if one item was held, `output` becomes the depot's held item; if more were held,
  one is taken and the rest stays held while `output` goes into the depot's output slots (onto a
  stackable item with room, else an empty slot, else dropped half a block above the depot). The
  held stack's fan processing is cleared and it is put back at the centre; the held item stays
  locked as after Create's own fill.

As with Create's filling, the spout plays its sound when the cycle starts, splashes and updates
its comparator when it drains, and awards the spout advancement for the produced item.

## Holding items under an empty spout

Create holds an item it can fill under a spout with an empty tank until fluid comes
(`FillingBySpout.canItemBeFilled` asks without a fluid). From the release after `6.0.11-0.2.12`,
`register_fillable_item(id, callback)` answers that question for an addon's items:

```rust
use create::api::spouting::register_fillable_item;

register_fillable_item("mymod:bread_soup_fill", |ask| {
    ask.stack.item().id(ask.host) == Some("mymod:bread")
})?;
```

It is asked only while the tank is empty, for an item Create's own filling passes, on belts and
depots. As soon as the spout holds any fluid the filling callbacks alone decide, so an item they
don't take with that fluid passes on. It runs on the server thread each tick the item waits and must
change nothing; its `id` follows the same rules, may be the one the filling callback has, and a
panic counts as `false` and drops the registration. Clicking a basin or tank with such an item isn't
part of this.

`Fillable` gives the `host`, the `level`, the `spout`'s position and the `stack`, as `ItemFill`
does; there is no fluid.

## Precedence and limits

- **Create first:** `create:filling` recipes, sequenced assembly filling steps, glass bottles
  (water, tea, potions) and empty buckets are handled by Create's own spout code and never reach
  addon callbacks. The item's own fluid handler comes after them. An item at a sequenced assembly filling step is left to that step even if the
  spout holds another fluid. Callbacks only see items Create's own path passed.
- **One item in, one item out:** `output` must hold one item; fill results cannot duplicate or
  split an item, and only one item of a stack is filled per cycle.
- **Belts and depots only:** this is the spout's `FillingBySpout` / `GenericItemFilling` path for
  items on a belt segment or depot two blocks below. Block targets (`register_block`,
  `register_block_entity`) and spouting into `create:basin` (`register_basin_behaviour`) are
  separate registrations. Item drains, loose items on the ground and other machines are not part
  of this path.
- **Read-only callbacks:** `ItemFill` borrows the server immutably. The callback decides from the
  stack, fluid and world reads (including `create::api::filter`) and returns what to make and
  drain; it cannot change blocks or block entities itself.
- **No client side:** callbacks run only on the server. Registering on a client is harmless but
  never asked.
- **An empty spout** has no fluid to ask the callbacks about, so with nothing else an item only a
  callback can fill passes along the belt (or is left unlocked on a depot). See
  [Holding items under an empty spout](#holding-items-under-an-empty-spout).
- **Saved as Create saves it:** only the spout's `ProcessingTicks` is saved; the callbacks are
  asked again at the commit tick (above). A spout moved by a contraption starts idle.
- **No registration removal:** replacing an `id` is the only way to change a callback; the
  registry lasts for the process lifetime.
