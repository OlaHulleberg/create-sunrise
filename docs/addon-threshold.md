# Threshold switch readings (`create::api::threshold`)

From the release after `6.0.11-0.2.12`. A threshold switch reads the items and fluids of any block that shows them
(`Registrar::block_container`, `block_fluids`) without the addon's doing. `register_observable` is for a block entity
with a value of its own (`ThresholdSwitchObservable`), as Create's rope pulley has its height:

```rust
use create::api::threshold::{ObservableQuery, Reading, register_observable};
use mod_api::{Tag, Text};

fn charge(query: &ObservableQuery<'_>) -> Option<Reading> {
    let current = match query.data.get(&"Charge".into()) {
        Some(Tag::Int(charge)) => *charge,
        _ => 0,
    };
    Some(Reading::new(current, 100_000)) // From 0 up; `with_min` for another bottom.
}

// In Hooks::register, on both sides:
register_observable("mymod:battery", charge, |value| {
    Text::translate("mymod.threshold.charge", vec![Text::literal(value.to_string())]) // "%s FE"
})?;
```

- **Reading:** `read` is asked on the server every ten ticks by each switch that looks at the block, and by the switch's
  open screen. The query has the block's state, its block entity's data, its position and the host. The switch turns
  its output on and off by its thresholds, sets its `level` and tells its display links, as with items. `current` counts
  as `min` or `max` outside them.
- **Its value comes first**, before items and fluids the block shows too, and the switch's filter doesn't apply. Answer
  `None` to leave the block to those. The screen counts such a block as items or fluid even so, as Create's does.
- **A `None` with nothing else to read** turns the switch off. Its thresholds stay, but opening and closing its
  screen meanwhile sets them to nothing, as with no block there. So answer `None` only where there is no value.
- **`format`** writes a value with its unit in the switch's screen, on the client and in its language. The screen's
  thresholds step by 1, or by 10 with shift, whatever the range; by 64 on a switch last set to count stacks.
- A placed switch turns to a block with items or fluids only (`ThresholdSwitchBlock.getStateForPlacement`), not to one
  with only a value of its own.
- `create:` and `minecraft:` blocks are refused. A callback that panics drops the registration until
  the game restarts: the switch reads the block's items and fluids again, if it shows any. On a server, a `format` that
  panics does so on that player's client only, which then shows the bare number.
