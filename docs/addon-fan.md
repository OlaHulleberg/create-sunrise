# Fan processing types and air current sources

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
level, position, state, block id, optional fluid id and the `direction` the air flows through
the block: the fan's facing while it pushes, the opposite while it pulls. Every current gives a
direction; `None` is only for a block asked outside one. The handler decides what counts: no
catalyst tag is derived from the type id. `block_tagged` and `fluid_tagged` test tags of names
it chooses; Create's own types read per-type `fan_processing_catalysts` tags, the pattern the
example follows. Tag names omit `#`. A full collision shape still blocks air unless the block
belongs to `create:fan_transparent`. A catalyst does not itself open a path through a solid
block.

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
split to their limits. Each stack must fit both its own limit (its `max_stack_size` component,
if it has one) and its item's default limit: 32 ender pearls are refused even with a component
that allows 64, because ender pearls stack to 16. An oversized output refuses the whole
conversion and is logged. A refused conversion or a `None` is not tried again while the item
stays in that type's air. On a depot the first result stays in place, the rest go into output
slots and overflow drops. On a belt the new stacks ride on. A loose item's first result rides on
with its progress; the other results are new item entities with the original motion and no fan
progress. Create saves the type id and countdown on transported stacks and item entities.
Missing types do not resume.

`affect_entity` runs for non-item entities in the current. `affect_block` is a native extension:
once per loaded cell of a custom segment per fan tick, including its catalyst. Overlapping fans
can visit the same cell. Use the supplied server and level for writes. `spawn_processing_particles`
runs on the server at the item position; throttle particle sends there. It runs before the item
is processed: a stack it changes or takes is read again first, so a taken stack gives no result.
`morph_air_flow` runs on the client and returns RGBA. From the release after `6.0.11-0.2.12`,
`extra_particles` answers the particles such air lets out on the way, as Create's blasting does flames
(`spawnExtraParticle`). Each starts where the air flow particle is, at the share you give of its speed of the
tick before, so in its first tick it stands still; a share that isn't finite lets nothing out. Both are asked
for each air flow particle every tick, so let one out only now and then:

```rust
fn extra_particles(&self, random: &mut dyn FnMut() -> f32) -> Vec<ExtraParticle> {
    // `SNOWFLAKE` is the key `Registrar::particle_key` gave for "minecraft:snowflake".
    if random() < 1.0 / 32.0 {
        return vec![ExtraParticle::new(ParticleOptions::simple(*SNOWFLAKE.get().unwrap()), 0.125)];
    }
    Vec::new()
}
```

An unknown type renders as plain air.

## Air current sources

A block of your own can blow or pull a current as an encased fan does (`IAirCurrentSource`), without
being kinetic: an electric fan or a spreader. Register it with `register_air_source` during
registration on the server side (both sides is fine). Its callback answers the current the block
blows now, a source with speed 0 while it is off (it keeps its place and facing, and holds a
nozzle), or `None` when no source stands there now (it holds no nozzle either):

```rust
use create::api::fan::{AirCurrentSource, AirSourceQuery, register_air_source};
use mod_api::Direction;

fn electric_fan(q: &AirSourceQuery<'_>) -> Option<AirCurrentSource> {
    let facing = match q.property("facing")? {
        "north" => Direction::North,
        "south" => Direction::South,
        "west" => Direction::West,
        "east" => Direction::East,
        "up" => Direction::Up,
        _ => Direction::Down,
    };
    if q.property("powered") != Some("true") {
        return Some(AirCurrentSource::new(facing, 0.0));
    }
    Some(AirCurrentSource::new(facing, 128.0).with_max_distance(12.0))
}

// In the mod's registration:
register_air_source("example:electric_fan", electric_fan).unwrap();
```

- `AirCurrentSource::new(facing, speed)` blows out through `facing`, as strong as an encased fan
  at `speed` RPM; only the speed's size counts. `.pulling()` pulls air in through `facing`
  instead. Without `.with_max_distance(blocks)` it reaches as far as an encased fan of that speed
  (3 to 20 blocks); with it, from 0 to `MAX_AIR_DISTANCE` (64), clamped. A speed of 0, or a speed
  or distance that is not a finite number, blows nothing; a source with speed 0 is still there,
  off: it keeps its place and facing, and holds its nozzle. Returning `None` is no source there:
  it holds no nozzle.
- The current is Create's own: it processes items on the ground, on depots and on belts with the
  fan processing types, pushes entities, stops at full blocks as an encased fan's does, and its
  clients draw it. A catalyst's `direction` follows `pushing`. A nozzle on its front works with
  the source's speed, pushing direction and reach (its own `getMaxDistance`, or the fan distance
  without one); an off source holds its nozzle and lets go of what the nozzle held once. It earns
  no fan advancement.
- The callback is asked when the block is placed or its state changes, when its column loads
  (for a block with a block entity), and each time the current is looked at again, every 31
  ticks while it blows. Breaking the block, or changing it to another, stops the current at once;
  its column unloading takes it too. After a change Create can't see, such as power or speed kept
  in your block entity, call `refresh_air_source(host, level, pos)`: the block is asked again
  before its level's next tick. A block without a block entity also needs that call when its
  column loads; placing a nozzle on it or a nozzle neighbour change asks it first.
- The query has the server, level, position, state, its properties (`property`) and the block
  entity's saved data (`data`, empty without one). The callback runs on the server and must not
  write to the world.
- Registering a block again replaces its callback. Invalid ids, and `minecraft:` and `create:`
  blocks, are refused. A block that acts as one of Create's blocks (`acts_as`) is that block, not
  an air source.
- A callback that panics counts as `None`: the block stops blowing and its registration is
  [dropped](addon-api.md#a-callback-that-panics).
