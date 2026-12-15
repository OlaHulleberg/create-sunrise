# Add a fan processing type

Declare `create` as a dependency and call `register_fan_type` during registration on both sides.
Give the type a stable id in your namespace. Invalid ids and `minecraft:` or `create:` ids are
errors; registering the same id again replaces its priority and handler. The registry keeps a
static reference to the handler. For example, this type freezes a stack of clay balls into the same
number of snowballs:

```rust
use create::api::fan::{Catalyst, FanItem, FanProcessingType, register_fan_type};
use mod_api::{Identifier, ItemStack};

struct Freezing;

impl FanProcessingType for Freezing {
    fn is_valid_at(&self, at: &Catalyst<'_>) -> bool {
        at.block == "minecraft:powder_snow"
            || at.block_tagged("example:fan_processing_catalysts/freezing")
            || at.fluid_tagged("example:fan_processing_catalysts/freezing")
    }

    fn can_process(&self, input: &FanItem<'_>) -> bool {
        input.item == "minecraft:clay_ball"
    }

    fn process(&self, input: &FanItem<'_>) -> Option<Vec<ItemStack>> {
        if !self.can_process(input) {
            return None;
        }
        let snow = input.host.item_key(&Identifier::parse("minecraft:snowball").ok()?)?;
        let mut left = input.stack.count();
        let mut results = Vec::new();
        while left > 0 {
            let count = left.min(16);
            results.push(ItemStack::new(snow, count)?);
            left -= count;
        }
        Some(results)
    }

    fn morph_air_flow(&self, random: f32) -> [f32; 4] {
        [0.6 + 0.3 * random, 0.9, 1.0, 0.75]
    }
}

// In the mod's registration:
register_fan_type("example:freezing", 350, &Freezing).unwrap();
```

## Catalysts

The server checks `is_valid_at` when it rebuilds a current. `Catalyst` includes the server,
level, position, state, block id and optional fluid id. Tag names omit `#`. A full collision
shape still blocks air unless the block belongs to `create:fan_transparent`. A catalyst does
not itself open a path through a solid block.

The highest priority that matches at each position wins. Create registers splashing (400),
haunting (300), smoking (200) and blasting (100) first. Ties keep registration order. Thus
350 beats soul fire but not water. A later catalyst along the flow starts another segment;
priorities do not compete across positions.

## Items and effects

`can_process` should be a cheap, read-only recipe check. `process` runs on completion for the
whole stack. Both receive the level and the actual stack, including its components. Supply your
own recipe lookup; there is no separate JSON fan type loader. This supports distinct rules such
as Dragons Plus's ending and freezing or Dreams & Desires' sanding, seething and dragon breathing
without installing any of those recipes or effects.

Return `None` for no conversion, `Some(vec![])` to consume the input, or valid output stacks
split to their item limits (at most 64 per stack). An oversized output refuses the conversion.
On a depot the first result stays in place, the rest go into output slots and overflow drops.
On a belt the new stacks ride on; extra loose stacks inherit the original motion. Create saves
the type id and countdown on transported stacks and item entities. Missing types do not resume.

`affect_entity` runs for non-item entities in the current. `affect_block` is a native extension:
once per loaded cell of a custom segment per fan tick, including its catalyst. Overlapping fans
can visit the same cell. Use the supplied server and level for writes. `spawn_processing_particles`
runs on the server at the item position; throttle particle sends there. `morph_air_flow` runs on
the client and returns RGBA, not arbitrary extra particles. An unknown type renders as plain air.
