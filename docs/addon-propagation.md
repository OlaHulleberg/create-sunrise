# Extra kinetic connections

Use `create::api::kinetics` for both. Pick a **forwarder** for a block that passes a shaft through
without turning itself, and **propagation locations** for two kinetic parts that turn one another
outside the usual shaft and cog rules. Neither requires a second network solver.

## Crossing shafts without a block entity

Register the block from `Hooks::register`, on both sides, with the registrar as `register_part` takes it.
The callback sees its state and properties, with empty `data`. Return the axes to pass in **X, Y, Z**
order. For a Create Connected-style cross connector that passes the two axes perpendicular to its `axis`:

```rust
use create::api::kinetics::register_forwarder;

register_forwarder(r, "example:cross", |query| match query.property("axis") {
    Some("x") => [false, true, true],
    Some("y") => [true, false, true],
    Some("z") => [true, true, false],
    _ => [false; 3],
})?;
```

With `axis=y`, west and east turn together, north and south separately. Each pair needs opposing shaft
ends. A gearbox sees the face toward the connector and keeps its usual reversals. The middle position
has no speed, stress, network membership or block entity of Create's. Removing or changing the block
updates the affected pairs. A forwarder placed between two networks turning opposite ways breaks a shaft
at one end, not the forwarder. On load Create checks the middle when both endpoints are present.

Only one intervening block is supported. No corners, chains of forwarders or forwarding a cog mesh.
The last registration wins; the block cannot also `register_part` or `acts_as` another block.

## Driving another part at an offset

Return a `KineticPart` from each block's usual `register_part` callback. For a Bits 'n' Bobs-style
5:1 pair turning on Z, with the smaller gear three blocks east of the larger one:

```rust
use create::api::kinetics::{Axis, KineticPart};

let large = KineticPart::shaft(Axis::Z).with_propagation("example:gears", [3, 0, 0], -5.0);
let small = KineticPart::shaft(Axis::Z).with_propagation("example:gears", [-3, 0, 0], -0.2);
```

At 16 RPM on the large gear, the small one turns at -80 RPM. Its impact counts at 80 RPM. Drive the
small one at -80 instead and the large one turns at 16. The ratio is from **this** part to the other.
Use the same channel at both ends, opposite relative `[x, y, z]` offsets and reciprocal signed ratios.
Use a distinct namespaced channel per compatible family. Matching declarations override ordinary
shaft or cog transmission between that pair; unmatched ones leave ordinary connections alone.

For an Escalated-style diagonal rising toward the east, an interior segment can name both neighbours:

```rust
use create::api::kinetics::{Axis, KineticPart};

let segment = KineticPart::shaft(Axis::Z)
    .with_propagation("example:slope", [1, 1, 0], 1.0)
    .with_propagation("example:slope", [-1, -1, 0], 1.0);
```

Offsets are relative to the block in world axes; compute them from the current orientation. Create
asks again on placement, state changes and block entity load. Call `kinetics::refresh` after changing
the addon's own data. Keep the inputs in the block state or the addon's saved data, not the solved speed.
Only loaded nodes connect; Create neither loads chunks nor checks obstructions along an offset.

The first eight declarations count, first valid one per offset. Empty channels, zero offsets, components
outside `-64..=64`, nonfinite ratios and magnitudes outside `0.000001..=1_000_000` are ignored, with a
warning in the log once per declaration. The product of the two ratios must be within `f32::EPSILON` of
one: write the reciprocal as `1.0 / r`, since `3.0` with a hand-typed `0.333333` never connects. Use the
usual Create limits for actual RPM: conflicting sources and overspeed can break parts. There is no
arbitrary world callback during propagation, no one-sided link to a stock block, and no new placement,
rendering or transport behaviour.
