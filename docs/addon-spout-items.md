# Dynamic item spouting (`create::api::spouting::register_item_filling`)

Use `register_item_filling` to let an addon fill items on belts and depots under a `create:spout`
when Create's built-in filling cannot decide from the item id and fluid alone: items whose
eligibility or result depends on their components or on a fluid's contents, as Some Assembly
Required's filled sandwiches do (`FillingBySpout` / `GenericItemFilling`).

Create's own filling always runs first: `create:filling` recipes, a sequenced assembly's filling
step, glass bottles and empty buckets. A dynamic item-filling callback is asked only when Create
passes an item on a belt or depot under a spout.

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

- **Callbacks are asked in registration order**, and the first valid answer is used. Registering
  the same `id` again replaces its callback where it stands (it isn't moved behind the others) and
  invalidates any cycle the earlier registration started. There is no unregister call.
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

- **`drain`:** fluid in mB to drain from the spout at the commit, above `0` and no more than
  `available`. Results with `drain == 0` or `drain > available` are ignored.
- **`output`:** the replacement stack for the single filled item. It must hold exactly one item
  (and not air); its components are kept. Results with another count or air output are ignored.

The callback is asked twice per cycle, like Create's filling:

1. **Start (`simulate = true`).** While the item is under a spout and Create's own filling returns
   `Pass`, callbacks are asked in order. Returning `None` or an ignored result lets the item pass
   to the next callback and, if none answers validly, on along the belt or off the depot. A valid
   answer holds the item where it is; on the next tick, once the item is locked there and the
   spout is idle, the same check starts the spout's 20-tick cycle (playing Create's spouting
   sound). The `simulate = true` path is therefore asked again as the cycle starts, and must be
   cheap and change nothing.
2. **Commit (`simulate = false`).** Fifteen ticks after the cycle starts, at its 5th-last tick,
   only the callback whose registration started the cycle is asked. Its valid answer drains
   `drain` from the tank and replaces one item with `output`; the spout's cycle runs out over the
   remaining ticks. If that callback returns `None` or an ignored answer, nothing drains and no
   item is made: the item is released and the cycle runs out. The commit is asked with the fluid
   and stack then present, so `available` can be lower than at the start; check it if the amount
   matters.

Validity is checked at the start and again at the commit. A result with `drain == 0`,
`drain > available`, an output count other than one, or an air output is skipped at the start (so
the next callback gets a chance) and makes the commit make nothing.

The spout holds the item for the whole cycle, as it does for its own fills. The cycle's callback
owner is not saved with the spout: saving and loading (or a chunk unload) drops it, the timer
resumes from `ProcessingTicks`, and no callback commits the old cycle. Re-registering the `id`
mid-cycle likewise invalidates it. In both cases the item is released when the cycle passes tick
`5`.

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

## Precedence and limits

- **Create first:** `create:filling` recipes, sequenced assembly filling steps, glass bottles
  (water, tea, potions) and empty buckets are handled by Create's own spout code and never reach
  addon callbacks. An item at a sequenced assembly filling step is left to that step even if the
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
- **Not saved:** the callback owner of an in-progress cycle is dropped by a save/load, like the
  block-spouting callback owner in [Addon spouting](addon-spouting.md). A spout moved by a
  contraption starts idle.
- **No registration removal:** replacing an `id` is the only way to change a callback; the
  registry lasts for the process lifetime.
