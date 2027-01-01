# Addon API (`create::api`)

Create exports a public Rust API in `create::api` for other native Sunrise mods, following Create's own addon API
(`com.simibubi.create.api`) and the public methods of the classes addons extend on NeoForge.

- **Stability:** `create::api::VERSION` (currently `1`) stays the same across additive changes and is raised only on a
  breaking change.
- **Types:** `create::api` takes and returns only `mod_api` types and its own value types, never `create_engine`'s.
- **Anchors:** Each item's rustdoc names the upstream Create class or method it ports.

See also [mechanical arm points](addon-arms.md), [moving blocks and drawing them](addon-contraptions.md),
[fan processing types and air current sources](addon-fan.md), [goggles](addon-goggles.md), [display link targets and
sources](addon-display.md), [filter matching](addon-filter.md), [item attributes](addon-item-attributes.md), [schematic item
requirements](addon-schematics.md), [schedule wait conditions](addon-schedule-conditions.md),
[train conductors](addon-conductor-interactions.md),
[railway edge points](addon-edge-points.md), [railway bogeys](addon-bogeys.md), [railway track
materials](addon-track-materials.md), [mounted menus](addon-mounted-menus.md),
[mounted fluids and portable fluid interfaces](addon-mounted-fluids.md), [fuel for trains](addon-train-fuel.md),
[hinges](addon-hinge.md),
[recipe types and deployer recipes](addon-recipes.md), [package unpacking](addon-packages.md),
[sequenced assembly](addon-sequenced-assembly.md), [belts feeding a block](addon-belt-input.md),
[settings widgets](addon-settings.md), [threshold switch readings](addon-threshold.md),
[placement helpers](addon-placement.md), [filter slots](addon-filter-slot.md) and [wrench items](addon-wrench.md).

## Setup

Declare `create` under `[dependencies]` in your mod's `sunrise-mod.toml` (no entry in `Cargo.toml` is needed;
`cargo sunrise-mod` links it):

```toml
[dependencies]
create = "=6.0.11-0.2.2"
```

During local development, check your mod against a `create-sunrise` checkout with `--with`:

```sh
cargo sunrise-mod check --with /path/to/create-sunrise/create
```

Your mod's `register` hook runs after Create's because of the dependency order.

## A callback that panics

Create catches a panic in any callback it calls through this API. It logs the panic once at error level, naming your mod,
the registration and the callback, and drops that registration until the game restarts, as if it had never been
registered. Your other registrations, other mods and Create go on.

```text
create: the mod `mymod` panicked in `fill` of its spouting block `mymod:mould`: index out of bounds: ...
```

- **What was in hand stays:** the spout keeps its fluid, the arm, depot and belt their stack, the block its last
  setting, the link its frequency, the schedule its progress.
- **What your callback wrote before it panicked** is undone where Create holds goods for it: a spouting target's commit,
  an arm point's `insert` and `extract`, a belt machine's `process`, a belt input's insertion and a package's unpacking.
  That covers blocks, block entity data, items, fluids, spawned items, and `apply_recipe` in a basin. Create runs these
  in a transaction of the host, so what the host refuses in one (`player_touch_item`, a fake player's `perform_action`)
  is refused there. Elsewhere it stands, so check first and write last.
- **Not undone, there either:** what your mod keeps in its own memory, and calls that change what Create knows but no
  goods (a link's `set_frequency`, `refresh` and virtual transmitters, `refresh` of a kinetic part or an edge point).
- **Create hears of block changes made in such a callback only once it returned.** A cogwheel set there has no speed yet.
- **The whole registration goes**, not only the callback that panicked: an arm point with its input, a fan type, a
  display target, a link, a filter slot, a settings widget with its formatter. A display source is dropped for the block it panicked on.
  Registrations of another kind on the same block stay.
- **What you answered before stands until the block is next asked:** a kinetic part goes on turning, a link sends its last
  signal and an edge point keeps its cost, until the block changes, is removed or loads again.
- **Saved data is kept** (a train's condition, a link's frequency, a display link's source, an arm's points), so a fixed
  mod finds it after a restart. Only a stack a fan type panicked on is passed over by that type until it is moved, as
  after a `None`.
- **A basin predicate** holds its recipe back: the recipes of its type rest until the game restarts, as if it answered
  `false`.
- **An air current source** counts as `None`: its block stops blowing at once and holds no nozzle.
- **A spout's item-filling callback** counts as `None`: the callbacks after it are asked. At a commit nothing drains and
  nothing is made, and the item goes on. One of `register_fillable_item` counts as `false`: an empty spout asks the others.
- **A block's unpacking callback** counts as not registered: the package goes in through the block's `ITEMS` capability,
  or stays (or drops, once taken) when it has none.
- **A sequenced assembly's step type** stays one: its recipes load and its machine goes on, and its steps read "Invalid"
  in the tooltip.
- **A server and its clients each drop their own.** A tooltip or a formatter that panics on one client is gone on that
  client only. In single player both are one game, so a drop counts for both.
- **Registering the same id again** brings it back.

For a panic in a click on a moving block the game logs its own report too, with a backtrace. This covers only your code
called by Create. A panic in your mod's own hooks is Sunrise's to handle.

---

## 1. Reading Create's kinetics (`create::api::kinetics`)

Available since #815 (`VERSION = 1`). All reads answer for Create's own kinetic blocks, blocks registered with
`register_part`, and blocks registered with `acts_as`.

### Server reads

Server thread only. Every read returns `None` when the position holds no kinetic block, its level isn't open, or the
call is made re-entrantly from inside one of Create's own callbacks (`try_with_world`, never panicking).

| Function | Returns | Create anchor |
|---|---|---|
| `speed(host, level, pos)` | `Option<f32>` | `KineticBlockEntity.getSpeed` — signed RPM along the block's axis; `0.0` while overstressed or `/tick freeze` is active |
| `theoretical_speed(level, pos)` | `Option<f32>` | `KineticBlockEntity.getTheoreticalSpeed` — speed the network drives the block at, ignoring overstress and `/tick freeze` |
| `face_speed(host, level, pos, face)` | `Option<f32>` | `RotationPropagator.getAxisModifier` — speed of the shaft end on `face` (with gearbox/gearshift/clutch/sequencer ratio); `None` on faces without a shaft end; `0.0` while frozen |
| `speed_requirement_fulfilled(host, level, pos)` | `Option<bool>` | `KineticBlockEntity.isSpeedRequirementFulfilled` — whether it turns as fast as its speed level asks, by the server's `mediumSpeed` and `fastSpeed`; `true` for a block that asks none (from the release after `6.0.11-0.2.12`) |
| `stress(level, pos)` | `Option<Stress>` | `KineticNetwork.calculateStress` / `calculateCapacity` / `isOverStressed` — `{ applied, capacity, overstressed }` |

```rust
use create::api::kinetics as create_kinetics;
use mod_api::Direction;

if let Some(rpm) = create_kinetics::face_speed(host, level, neighbor_pos, Direction::West) {
    // Speed of the shaft end facing into this block.
}
if let Some(s) = create_kinetics::stress(level, pos) {
    let available = s.capacity - s.applied;
}
```

### Client reads (`create::api::kinetics::client`)

Read from what the block entity last synced to the client. Return `None` for non-kinetic blocks or before the block
entity has sent its first update tag. Every belt segment (`start`, `middle`, `end`, `pulley`) is answered.

| Function | Returns | Notes |
|---|---|---|
| `client::speed(host, level, pos)` | `Option<f32>` | `0.0` while client tick rate is frozen |
| `client::face_speed(host, level, pos, face)` | `Option<f32>` | Applies the block's source-relative ratio (and reads `Speeds[1]` on a running `create:sequenced_gearshift`); `None` on faces without a shaft end |
| `client::theoretical_speed(host, level, pos)` | `Option<f32>` | As shown in goggles |
| `client::overstressed(host, level, pos)` | `Option<bool>` | As shown in goggles |
| `client::speed_requirement_fulfilled(host, level, pos)` | `Option<bool>` | By `client::speed` and the server's speed levels, as the goggles warn (from the release after `6.0.11-0.2.13`) |

---

## 2. Custom blocks as kinetic parts (`create::api::kinetics`)

Available since #816. Lets an addon's own block carry, generate, or consume rotation (`IRotate`, `ICogWheel`,
`GeneratingKineticBlockEntity`, `BlockStressValues`) while keeping its own block entity, logic, and rendering.

### Describing a part (`KineticPart`)

Start from a shape builder and chain modifiers:

- Shapes: `KineticPart::shaft(axis)`, `KineticPart::half(face)`, `KineticPart::gearbox(axis)`
- Modifiers: `.with_cog(Cog::None | Small | Large)`, `.with_rotation(Rotation::Straight | Gearbox | Split(f32) |
  Faces(...))`, `.with_chain(Chain::new(along, positive, negative).with_modifier(m))`, `.generating(rpm, capacity_per_rpm)`,
  `.with_impact(impact_per_rpm)`, `.with_propagation(channel, [x, y, z], ratio)` (a part it drives at an offset; see
  [extra propagation](addon-propagation.md))
- From the release after `6.0.11-0.2.12`: `.with_minimum_speed(SpeedLevel::Medium)`, the speed level it needs
  (`getMinimumRequiredSpeedLevel`), `.with_indicator_radii(initial, target)`, how wide its rotation indicators
  circle (`getParticleInitialRadius`, `getParticleTargetRadius`; `0.75` and `0.65` unless set),
  and `.with_sequence(Option<Sequence>)`, how far it turns what it drives (below)
- Query: `.has_shaft(face)`
- Limits: non-finite figures count as `0.0`, negative capacity or impact count as `0.0`, and every figure is clamped to
  `±FIGURE_LIMIT` (`1_000_000.0`).

`Rotation::faces(|from, to| ...)` builds a ratio for every pair of faces, `from` the face the rotation comes from
and `to` the face it leaves by (`RotationPropagator.getAxisModifier`); the source face always passes `1`. Use it for
a block whose ratios follow no Create pattern: a six-way gearbox's axis speeds, a brass gearbox's inversions, an
output face that uncouples (a ratio of `0`). Faces index the table in vanilla's order (`Direction.get3DDataValue`):
Down 0, Up 1, North 2, South 3, West 4, East 5.

`Chain` makes the part a chain drive (`ChainDriveBlock`): it turns with the drives beside it on the faces its chain
reaches, at its `modifier` over theirs. Create's own encased chain drives and adjustable chain gearshifts take it into
their chain as they would one of their own (`updateShape`) once its part says so; the addon's own block state is its
own to shape, from the drives beside it. A part's chain counts from its own side: Create's drive reaching it doesn't
let it drive Create's through a chain that doesn't reach back (`getConveyedSpeed`).

- `along` is one of the two axes other than the part's own (`getConnectionAxis` never is the drive's axis); a chain
  along the part's own axis is dropped, and the part is no chain drive.
- `modifier` defaults to `1`. Create's adjustable chain gearshift gives `1` with no signal and `1 + (signal + 1) / 16`,
  `1.125` to `2`, with one (`getModifierForSignal`); any value above `0` up to `FIGURE_LIMIT` works.
- Create's drives beside the part are reshaped when its block changes or `refresh` asks it again, as Java's
  `updateNeighbourShapes` does; not when its chunk loads, as Java reshapes nothing on a load, and not when a contraption
  takes the block (`UPDATE_KNOWN_SHAPE`). A chain saved whole comes back as it was.

From the release after `6.0.11-0.2.12`, `.with_sequence(...)` makes the part own the sequence of what it drives, as a
valve handle and a sequenced gearshift do (`KineticBlockEntity.sequenceContext`, with `copySequenceContextFrom` left
empty). A mechanical bearing it turns stops at exactly `Sequence::angle(degrees, rpm)`, and a piston, rope pulley
or gantry carriage at `Sequence::distance(blocks, rpm)`, scaled by the gears between; `rpm` is the part's own speed.
Read it from the block entity's data as the speed is, and give `None` while the part is at rest:

```rust
let part = KineticPart::half(facing(q));
Some(match turning(q) {
    // `ValveHandleBlockEntity.activate`: overshoot a little, the target stops early.
    Some(degrees) => part.generating(32.0, 8.0).with_sequence(Some(Sequence::angle(degrees, 32.0))),
    None => part.with_sequence(None),
})
```

What it drives takes the sequence as it starts to turn, so the part comes to rest between two turns: one changed in the
middle of a turn waits for the next. The block counts its own ticks and calls `refresh` as it starts and stops: a valve
handle turns for `ceil(degrees / (rpm * 0.3)) + 2` ticks, and `ceil(blocks * 512 / rpm) + 2` is as much for a distance.
The sign of the speed says which way it goes, that of the sequence nothing. As it stops, a bearing rounds its angle to a
whole degree, and a piston or pulley its offset to a whole block. An elevator goes to its floors and takes no sequence.
A turn that is saved goes on with its sequence once it loads. A turn of no degrees or blocks, or at no speed, moves
nothing.

See [extra propagation and connection forwarding](addon-propagation.md) for links beyond adjacent parts
(`.with_propagation`) and blocks that forward connections without a block entity (`register_forwarder(r, block, axes)`).

### Registering and refreshing

Call `register_part` from `Hooks::register` **on both sides**, after creating the block entity type:

```rust
use create::api::kinetics::{self as ck, Axis, KineticPart, PartQuery};
use mod_api::{Direction, Registrar, RegistrationContext};

fn facing(q: &PartQuery<'_>) -> Direction {
    match q.property("facing") {
        Some("down") => Direction::Down,
        Some("up") => Direction::Up,
        Some("north") => Direction::North,
        Some("south") => Direction::South,
        Some("west") => Direction::West,
        _ => Direction::East,
    }
}

fn motor_part(q: &PartQuery<'_>) -> Option<KineticPart> {
    let rpm = match q.data.get(&"rpm".into()) {
        Some(mod_api::Tag::Int(n)) => *n as f32,
        _ => 16.0,
    };
    // Switched off? Return Some with zero figures rather than None.
    Some(KineticPart::half(facing(q)).generating(rpm, 8.0))
}

// Inside Hooks::register:
let kind = r.block_entity_type("motor").blocks(&["motor"]).build();
ck::register_part(r, "mymod:motor", &kind, motor_part)?;
```

- **State changes** are picked up automatically—no call needed.
- **Block entity data changes** (e.g. a speed setting changed in code or a screen): call
  `ck::refresh(host, level, pos)` on the server after updating the block entity's data.
  - A [settings widget](addon-settings.md#a-setting-on-a-kinetic-part) on the block calls it from its change callback.
  - Shape changes (axis, shafts, cog, rotation) detach and reattach on Create's next tick (`switchToBlockState`).
  - Generated speed changes apply immediately (`updateGeneratedRotation`).
  - Stress figure changes alone update the network in place (`updateCapacityFor` / `updateStressFor`) with no detach
    and no flicker.

### Contracts and pitfalls

- **Switched-off or idle parts:** return `Some(part)` with `0.0` speed, capacity, and impact rather than `None`.
  Reserve `None` for genuinely non-kinetic states. Returning `None` on load for a block that was saved in a network
  leaves its saved stress counted on that network. When a block is saved with no part, Create drops its saved
  `KineticState`, `create:part`, and `Gen` keys so stale state isn't restored on a later load.
- **Shared block entity types:** multiple blocks sharing one `BlockEntityTypeKey` each call `register_part`; Create
  attaches its internal part to that type once. A second call for the same block id replaces the first `PartFn`.
- **Reserved ids & conflicts:** ids must be valid `namespace:path`, cannot be in `create:` or `minecraft:`, and cannot
  also be registered with `create::api::blocks::acts_as`.
- **Block entity NBT:** Create stores its keys (`Speeds`, `Theory`, `Over`, `KineticState`, `create:source_face`,
  `create:part`, `Gen`, `Freezes`) alongside your block entity's own data. If your mod calls `replace_data` and drops
  Create's keys, Create rewrites them on save and on `refresh` (including `Gen` for generators).
- **Chunk reloads and contraptions:** saved parts reload with their saved network snapshot and apply any change from
  your `PartFn` once the chunk's loaded parts have had their first tick, so network totals are counted once. Blocks
  re-placed by a contraption are queried again with their returned NBT. They, and blocks placed with
  copied data (`/clone`, structures, items), keep your data and start still, outside their old network.

---

## 3. Client rendering, goggles, and effects (`create::api::kinetics`)

See [addon goggles](addon-goggles.md) for additional ways to wear goggles, show hover/goggle tooltip
lines and replace the overlay's corner icon.

Available since #817.

### What works automatically

Once a block is registered with `register_part` (on both sides):

- **Goggles:** Create's goggle overlay shows stress impact (`impact * |theoretical_speed|`), generator capacity
  (`capacity * |Gen|`, `0` while stopped), and the overstressed warning (with or without goggles). A part turning slower
  than its `minimum_speed` warns that it isn't fast enough, also with or without goggles. Create doesn't stop it: your
  machine asks `speed_requirement_fulfilled` before it works, as Create's mixer does.
- **Overstress effects:** smoke puffs on overstress, cloud puffs on recovery, and flash timing (`KineticEffectHandler`).
- **Rotation indicator sparks:** goggles-only sparks when a player places the block or when a driving generator changes
  speed level (`KineticBlock` default radii `0.75` / `0.65`, or the part's `with_indicator_radii`).

### Syncing update tags (`synced_keys`)

Create attaches an update-tag handler to your block entity type that sends `Speeds`, `Theory`, `Over`,
`create:source_face`, `Gen`, and `Freezes`, and `ScrollValue` (or each setting's own data key) when the block has a
[setting](addon-settings.md#a-setting-on-a-kinetic-part).

The Sunrise SDK sends the **first** update tag returned by a block entity type's parts, in attachment order. If your
block entity sends an update tag of its own (for example, to sync a custom setting your `PartFn` reads on the client):

1. Attach **your own** `BlockEntityPart` to `kind` **before** calling `register_part`.
2. Start your tag from `create::api::kinetics::synced_keys(event.entity.nbt())`, then insert your own keys.

```rust
fn block_entity_update_tag(
    &self,
    event: &mut BlockEntityUpdateTagEvent<'_>,
) -> Option<Compound> {
    let mut tag = create::api::kinetics::synced_keys(event.entity.nbt());
    if let Some(rpm) = event.entity.nbt().get(&"rpm".into()).cloned() {
        tag.insert("rpm".into(), rpm);
    }
    Some(tag)
}
```

> **Note:** On the client, `PartFn` is called with the data the client received (Create's synced keys plus whatever
> your update tag included). If your stress figures or shaft shape depend on custom NBT fields, include those fields in
> your update tag so `client::*` reads and goggles see them.

### Drawing rotating parts (`client::spin`, `rotation_offset`, `flash_color`)

See [alias options](addon-alias-options.md) to choose an exact phase or supply your own renderer.

| Function | Purpose |
|---|---|
| `client::rotation_offset(pos, axis, cog) -> f32` | Starting phase in degrees (`KineticBlockEntityVisual.rotationOffset`) so shafts and cogs mesh with Create's |
| `client::spin(draw, pos, axis, cog, rpm)` | Rotates subsequent draws around `axis` through `[0.5; 3]` at `rpm * 0.3` deg/tick from `rotation_offset`, until `client::still` |
| `client::still(draw)` | `draw.still()`; on a moving structure what comes next rides along again |
| `client::keep(draw)` | `draw.keep()`, except while a moving structure carries the block |
| `client::flash_color(pos) -> Option<u32>` | Overstress (red) or recovery (green) ARGB tint fading back to white; `None` when not flashing |

```rust
use create::api::kinetics::{self as ck, Axis, Cog};
use mod_api::{BlockEntitySubmitEvent, ClientHost, TerrainModelOptions};

fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
    let Some(level) = host.level(host.dimension()) else { return };
    let rpm = ck::client::speed(host, level, event.pos).unwrap_or(0.0);

    ck::client::spin(event.draw, event.pos, Axis::X, Cog::None, rpm);
    let tinted = ck::client::flash_color(event.pos).and_then(|color| {
        let model = host.render_assets().block_state_model(my_shaft_state).ok()?;
        event.draw.terrain_model(model, TerrainModelOptions::default().with_color(color)).ok()
    });
    if tinted.is_none() {
        event.draw.block(my_shaft_state);
    }
    ck::client::still(event.draw);
    // Keep the draw on the animation clock when idle; redraw each frame while flashing.
    if tinted.is_none() {
        ck::client::keep(event.draw);
    }
}
```

A moving structure (a bearing's, a piston's, a train) draws the block entities it carries with your renderer. Your part
then stands still at its phase in its block, as Create's own do, if you turn it with `client::spin` or `spin_phase`, end that
with `client::still` and keep it with `client::keep`. The game lends your renderer the structure's own draw, so there
`draw.spin` turns a part about the wrong place, what is drawn after `draw.still()` doesn't ride along on a bearing, and
`draw.keep()` stops a structure that is drawn anew each frame.

While your renderer draws a block that rides, `event.pos` is the position of the structure's anchor. From the release after
`6.0.11-0.2.15`, `client::speed`, `face_speed`, `theoretical_speed`, `overstressed` and `speed_requirement_fulfilled` answer
at `event.pos` for the riding block itself, from the data it rides with, as Create's own renderers read it
(`ClientContraption.readBlockEntity`), and `client::flash_color` answers `None`. Before, they answered for the anchor.
At another position they answer for the block there, as they did.
Read the block's other data from `event.entity`. Don't read the block entity at `event.pos` yourself:
it is the anchor's, and its data holds the whole structure, which `data` copies at each call.

Because `synced_keys` includes `Freezes`, kept draws (`client::keep`) stop cleanly on `/tick freeze` and re-submit
automatically on `/tick unfreeze`, including when a player first sees the block while frozen.

---

## 4. Blocks acting as Create's (`create::api::blocks`)

Available since #818.

For addon blocks that *are* one of Create's own blocks in another skin (such as Create Encased's
shafts/gearboxes/cogwheels or Copycats+ / Extended Cogwheels)—the equivalent of subclassing `ShaftBlock`,
`CogWheelBlock`, `EncasedShaftBlock`, `GearboxBlock`, etc.

### Usage (`acts_as`)

Call `acts_as` on **both sides** during `Hooks::register`, after declaring the block and its block entity type. The
type must list the block: the registrar can't check this when `acts_as` is called. If the block's block entity is of
another type, or it has none, the block can still turn or carry fluids, but what Create keeps in its
block entity (its kinetic state, a pipe's flows) isn't saved or drawn, and the game's log warns once for that block.
Without the specified type, breaking a deployer loses its held item, breaking a saw loses its processing inventory, and
a chain conveyor draws no chains and loses its connections on reload.

```rust
let kind = r
    .block_entity_type("mymod:copper_shaft")
    .blocks(&["mymod:copper_shaft"])
    .build();
create::api::blocks::acts_as(r, "mymod:copper_shaft", &kind, "create:shaft")?;
```

What `acts_as` gives your block automatically:
- Full Create kinetic behaviour, stress, wrench rotation, redstone (clutches/gearshifts), brackets, goggles,
  overstress effects, and turning animation.
- Your block keeps its own models, shapes, loot, and sounds:
  - Bare shafts, cogwheels, and large cogwheels (`create:shaft`, `create:cogwheel`, `create:large_cogwheel`) draw
    your block's own model turning (set `"render_shape": "ENTITYBLOCK_ANIMATED"` in your block JSON).
  - Encased shafts/cogwheels, gearboxes, clutches, and gearshifts render your block's static casing model with
    Create's turning shafts/cogs inside.
  - Pipes, pumps, and valves render your block's model with what Create draws on its block entity: the rims where a
    pipe meets another block, the fluid flowing through a glass pipe, a pump's turning cog, a valve's pointer, and a
    smart pipe's filter item.
- When Create updates a property on the block (e.g. a clutch's `powered` or wrenching an axis), it stays your block
  with the updated property and keeps any extra properties of your own. When a Create rule replaces the block with a
  different Create block (e.g. wrenching the casing off an encased shaft), it becomes that Create block
  (`create:shaft`) by default. See [alias options](addon-alias-options.md) for custom replacements.

### Supported Create blocks

`acts_as` accepts the following Create blocks (others return `ActsAsError::Unsupported`):

| Create block(s) | Required block-state properties |
|---|---|
| `create:shaft`, `create:cogwheel`, `create:large_cogwheel` | `axis` (`x`, `y`, `z`), `waterlogged` (`true`, `false`) |
| `create:andesite_encased_shaft`, `create:brass_encased_shaft`, `create:gearbox` | `axis` (`x`, `y`, `z`) |
| `create:andesite_encased_cogwheel`, `create:brass_encased_cogwheel`, `create:andesite_encased_large_cogwheel`, `create:brass_encased_large_cogwheel` | `axis` (`x`, `y`, `z`), `top_shaft` (`true`, `false`), `bottom_shaft` (`true`, `false`) |
| `create:clutch`, `create:gearshift` | `axis` (`x`, `y`, `z`), `powered` (`true`, `false`) |
| `create:mechanical_press` | `facing` (`north`, `south`, `west`, `east`) |
| `create:mechanical_mixer` | none |
| `create:mechanical_drill` | `facing` (`up`, `down`, `north`, `south`, `west`, `east`), `waterlogged` (`true`, `false`) |
| `create:mechanical_harvester`, `create:mechanical_plough` | `facing` (`north`, `south`, `west`, `east`), `waterlogged` (`true`, `false`) |
| `create:fluid_pipe` | `north`, `south`, `west`, `east`, `up`, `down` (`true`, `false`), `waterlogged` (`true`, `false`) |
| `create:encased_fluid_pipe` | `north`, `south`, `west`, `east`, `up`, `down` (`true`, `false`) |
| `create:glass_fluid_pipe` | `axis` (`x`, `y`, `z`), `alt` (`true`, `false`), `waterlogged` (`true`, `false`) |
| `create:smart_fluid_pipe` | `face` (`floor`, `wall`, `ceiling`), `facing` (`north`, `south`, `west`, `east`), `waterlogged` (`true`, `false`) |
| `create:mechanical_pump` | `facing` (`up`, `down`, `north`, `south`, `west`, `east`), `waterlogged` (`true`, `false`) |
| `create:fluid_valve` | `facing` (`up`, `down`, `north`, `south`, `west`, `east`), `axis_along_first` (`true`, `false`), `enabled` (`true`, `false`), `waterlogged` (`true`, `false`) |
| `create:spout`, `create:item_drain` | none |
| `create:hose_pulley` | `facing` (`north`, `south`, `west`, `east`) |
| `create:depot` | `facing` (`up`, `down`, `north`, `south`, `west`, `east`), `open` (`true`, `false`) |
| `create:belt` | `casing`, `facing` (north, south, west, east), `part` (start, middle, end, pulley), `slope` (horizontal, upward, downward, vertical, sideways), `waterlogged` |
| `create:deployer` | `axis_along_first`, `facing` (up, down, north, south, west, east) |
| `create:mechanical_saw` | `axis_along_first`, `facing` (up, down, north, south, west, east), `flipped` |
| `create:mechanical_roller` | `facing` (north, south, west, east), `waterlogged` |
| `create:encased_fan` | `facing` (up, down, north, south, west, east) |
| `create:crushing_wheel` | `axis` (x, y, z), `waterlogged` (required by the port's template, not present in Java) |
| `create:chain_conveyor` | `waterlogged` (required by the port's template, not present in Java) |
| `create:display_board` | `down`, `facing` (north, south, west, east), `up`, `waterlogged` |
| `create:portable_fluid_interface` | `facing` (down, up, north, south, west, east) |
| `create:portable_storage_interface` | `facing` (down, up, north, south, west, east) |
| `create:item_vault` | `axis` (x, z), `large`; `facing` (up, down, north, south, west, east) and `open` (required by the port's template, not present in Java) |
| `create:fluid_tank` | `bottom`, `shape` (window, plain, window_nw, window_sw, window_ne, window_se), `top` |
| `create:steam_engine` | `face` (floor, wall, ceiling), `facing` (north, south, west, east), `waterlogged` |
| `create:steam_whistle` | `facing` (north, south, west, east), `powered`, `size` (medium, small, large), `wall`, `waterlogged` (required by the port's template, not present in Java) |
| `create:blaze_burner` | `blaze` (none, smouldering, fading, kindled, seething), `facing` (north, south, west, east) |

The press, mixer, drill, harvester and plough are the first of Create's machines: they keep nothing in an inventory and
Create never writes another block over them. The pipes, the pump and the valve (from `6.0.11-0.2.2`) move fluids
but keep none in an inventory of their own. The saw keeps its processing inventory in Create's state. `acts_as` registers the
deployer's overflow slots; don't register another container or store other data in `Items`.

### Contracts and constraints

- **Properties:** your block must declare every block-state property of `create_block` and accept every value Create
  writes for them; it may declare additional properties of its own (e.g. `oxidation`). Properties are validated when a
  world opens—an incompatible block logs a warning and acts as nothing.
- **One path per block and block entity type:** a block (or its `BlockEntityTypeKey`) cannot be registered with both
  `acts_as` and `kinetics::register_part`, nor can `create:kinetic` itself or a rope pulley family's block entity type
  be passed. Either call returns an error (`ActsAsError::AlreadyRegistered` or `RegisterPartError::ActsAsCreate`).
- **Namespaces:** `create:` and `minecraft:` block ids are refused.
- **Processing (from `6.0.11-0.2.2`):** a deployer or saw isn't one of Create's own arm points (give it one with
  [`arms::register_point`](#8-mechanical-arm-points-createapiarms)), and a chute only counts Create's own
  fan for push and pull. A working fan still processes items. To support replacement machines the port intentionally
  treats crushing wheel aliases as partners for the stock controller and uses the deployer's actual facing for its
  hand. Java's stock `CrushingWheelBlock` and `DeployerBlockEntity.getMovementVector` use exact registry checks
  there. Working on a moving structure also goes beyond a Java subclass: `AllBlocks` registers movement
  behaviour separately for each block.
- **Belts (from `6.0.11-0.2.2`):** place a complete chain of segments with consistent `part`, `facing` and `slope`. Your addon supplies
  its connector item, loot and cut collision shape. Create supplies transport, the passenger outline and its belt
  renderer. The native port deliberately lets aliases form working chains where Java's stock `BeltBlock` checks
  `AllBlocks.BELT`. A stock connector still builds Create's belt. Create's own arm point and the assembly operator
  placement helper still require the original belt; give your belt an arm point with
  [`arms::register_point`](#8-mechanical-arm-points-createapiarms). A funnel stays valid on your belt and takes the perpendicular shape
  (pushing or pulling). A tunnel can't be placed on it. A piston moves the whole chain.
- **Depot (from `6.0.11-0.2.2`):** `acts_as` registers the standard depot inventory for your block. Don't register a
  second container or use `Items` for other data. Only the held slot accepts input; the eight processing outputs can
  be extracted. Create draws the held and output items, so leave them out of your model. Create's own arm point
  doesn't take your depot (give it one with [`arms::register_point`](#8-mechanical-arm-points-createapiarms)), and
  placing an assembly operator on it doesn't move the click two blocks up: `DepotType` and
  `AssemblyOperatorBlockItem` check for Create's own depot, not the block entity class. Beyond a Java subclass, your
  depot also reads on display links and can be clicked while riding a contraption.
- **Steam (from `6.0.11-0.2.3`):** these three need the block entity type given to `acts_as`; with a wrong or missing
  one, after a restart an engine keeps giving power without fire or water and a burner never goes out. Beyond a Java
  subclass, a boiler accepts opted-in engines and whistles even where Java's `BoilerData` checks the original blocks,
  your burner heats boilers, your engine gives power, and Create's extensions stand on your whistle. As in Java, the
  shaft must still be Create's, Create's own arm point takes only Create's own blaze burner (give yours one with
  [`arms::register_point`](#8-mechanical-arm-points-createapiarms)), only Create's whistle item adds an
  extension, flint and steel on an empty addon burner makes Create's lit burner, and an addon burner can't conduct a
  train. The lit burner and whistle extension are separate blocks, not new targets.
- **Conveyors and interfaces (from `6.0.11-0.2.3`):** beyond a Java subclass, the port lets opted-in chain conveyors
  connect and renders the fluid interface as fluid, rather than requiring the original block as Java's connection
  handler and renderer do. Boards of both kinds join, display links write to an addon board, addon and Create
  interfaces pair up, addon interfaces work on moving structures, and a packager refuses an addon storage interface
  as it does Create's. A fluid interface registered through
  `trains::fluids::register_fluid_interface` is the exception: it pairs only with its own block id and reaches only
  the storage kind it was registered for ([Mounted fluids and portable fluid
  interfaces](addon-mounted-fluids.md)).
  As a subclass would, your conveyor gives back the chains that joined it: dropped when it is destroyed, to the player
  when a sneaking wrench takes it, none in creative. Your loot table only holds the conveyor itself.
- **Where Create asks for its own block:** outside the exceptions above, a check against Create's own block (such as
  `AllBlocks.SHAFT.has`) doesn't take yours. A casing doesn't encase a block acting as a shaft, and the belt
  connector doesn't connect one. A steam engine powers only Create's own shaft (`SteamEngineBlock.isShaftValid`): your
  shaft in front of one stays your block and isn't driven by it. Copper casing encases only Create's own fluid pipe
  (`EncasingRegistry` lists casings for `AllBlocks.FLUID_PIPE` alone): a click on your pipe places the casing as a
  block, as on any other block.
- **Picking:** middle-clicking your block picks its own item, whatever it acts as. This is a choice of the port: a
  Java subclass would inherit `getCloneItemStack`, so a glass pipe would give `create:fluid_pipe`. A block without an
  item gives Create's pick where that isn't the Create block itself (a gearbox on its side, a belt, a pipe).
- **Placement helper:** your shaft or cog item extends a line of shafts, as Create's do (`ShaftBlock.PlacementHelper`
  takes any `AbstractSimpleShaftBlock` item), and places your block. A click on your shaft with a shaft item extends
  its line too, but the placement preview shows only on Create's own shafts, as upstream.
- **Contraptions:** a contraption carries the block and puts it back as itself, preserving both its own block-state
  properties and custom NBT fields on its block entity, including a key `Items` where its block entity has no item
  slots. Where your block entity has slots, `Items` rides as those slots, as Create's does: anything else you keep
  under `Items` is lost on a contraption (a Java subclass keeps its whole NBT), so keep it under another key.
- **Vaults and tanks (from `6.0.11-0.2.3`):** `acts_as` gives each vault block 20 slots. Don't register your own
  container or use the `Items` key for your data. As in Java's `ConnectivityHandler`, only parts with the same
  block entity type join. Two finishes sharing your type can join; neither joins Create's own storage.
  - Beyond a Java subclass, Create's steam engine runs on your tank, both kinds of storage ride contraptions
    with their contents, and a three-wide vault gets the large look. Use Create's matching item on the end of
    your wide vault or tank to fill a whole layer with Create's blocks. Your item places one block at a time.
  - **The block entity type given to `acts_as`:** a tank whose block entity is not that type but another addon
    type's loses its fluid when a moving structure takes it, and a vault drops its items.
  - **Connected textures:** if each finish connects only to itself, a mixed vault can lose its end faces and a
    mixed tank its top. Keep each finish's own sheets in the block atlas, but let each finish's rules connect to
    both blocks. For example, use `"connect": {"height": {"same": true, "of": ["mymod:copper_vault", "mymod:aged_vault"]}}`
    and `"connect_group": true` for both vault finishes, in place of Create's `"connect": "state"`. For tanks,
    list both tank ids instead and replace `"connect": "block"` on all three sheets: sides, top and inner.
    Keep `"connect_group": true` so touching multiblocks still draw a seam between them.
- **Machines:** your machine works as Create's does: a press over a depot, belt or basin, a mixer over a basin, and a
  drill, harvester or plough on a moving contraption. On a contraption:
  - A harvester or plough acting as Create's is an `AttachedActorBlock`, as upstream's subclasses are: it hangs on to
    the block behind it and pushes nothing in front.
  - A drill acting as Create's is not Create's drill to the contraption search (`isNotSupportiveFallback` takes only
    `AllBlocks.MECHANICAL_DRILL`), so, as upstream's subclass, it pushes the block it faces.
    `create::api::contraptions::register_unsupportive` takes that face off.
  - Contraption controls turn your actor off by your block's own item (`MovementBehaviour.canBeDisabledVia`), not by
    Create's. A block without an item is turned off only by controls with no filter (all actors), as upstream's empty
    `new ItemStack(block)`. A controls block takes as its filter any item in `#create:contraption_controlled`, and
    any item a mod opted in with `create::api::contraptions::controlled` (below): opt your block's item in so players
    can pick your actor.
- **Pipes, pumps and valves:** yours connect to and carry fluids with Create's and each other, as a subclass of
  `FluidPipeBlock`, `PumpBlock` or `FluidValveBlock` does: the pipe rules ask what a block is (`instanceof`), not
  which. The wrench turns your pump around, whichever face is clicked (`PumpBlock.getRotatedBlockState`). Where Create
  makes a pipe another kind, it writes its own block, as upstream does with `AllBlocks`:
  - the wrench on your straight pipe leaves `create:glass_fluid_pipe`, and on your glass pipe `create:fluid_pipe`;
  - the wrench on your encased pipe takes the casing off, leaving `create:fluid_pipe`;
  - copper casing on your glass pipe leaves `create:encased_fluid_pipe` (`AxisPipeBlock.useItemOn`), with no sound,
    as on Create's own.
- **Spouts and item drains (from `6.0.11-0.2.2`):** Create provides the tank and the drain's travelling stack, not item
  slots, and draws the spout's nozzle and fluid and the drain's fluid and item, so your model leaves them out. A spout
  fills items and accepts fluid except from below. A drain empties items and offers fluid for extraction except from
  above. As in Java, an ordinary block item doesn't inherit the spout item's two-block placement helper.
- **Hose pulleys (from `6.0.11-0.2.2`):** Create draws the shaft, the coil, the hose and its magnet, so your model
  leaves them out. The shaft connects clockwise from `facing`, the pipe counterclockwise. A pipe joining your pulley's
  fluid port ends in a drain there, the end piece a pipe shows where it meets a block holding fluid, such as a tank. Only Create's
  own pulley gets a plain rim instead (`FluidTransportBehaviour.getRenderedRimAttachment`). The hose is shown only by
  the block entity type you name in `acts_as`.
  A moving structure carries your pulley's hose and fluid and puts them back with it, as Create's own (from
  `6.0.11-0.2.3`; before, both lost them), and shows the hose while it rides.

### Belt casings (`register_belt_casing`)

From `6.0.11-0.2.4`. In Java an addon adds a casing to Create's belt by mixing into `BeltBlock`, `BeltBlockEntity`
and `BeltModel`, as Alloyed does for bronze and steel. Here, call this from `Hooks::register` on both sides, once per
casing, keyed by your casing block:

```rust
use create::api::blocks::{BeltCasing, register_belt_casing};
register_belt_casing(r, "mymod:steel_casing", BeltCasing::new(
    "mymod:steel_casing",                        // item
    "mymod:block/steel_belt_casing",             // sprite
    "mymod:block/belt_cover/steel_belt_cover_x", // cover_x
    "mymod:block/belt_cover/steel_belt_cover_z", // cover_z
))?;
```

- **Use:** your item on a belt cases the clicked segment as Create's casings do (`BeltBlock.useItemOn`), on any slope:
  nothing is used up, your block's place sound plays, and a casing the segment had breaks with its block's particles.
  The wrench on a side or the bottom takes it off with your block's particles and gives nothing back, as Create's.
- **Saved:** the segment's block entity keeps your casing block's id in `Casing` (Create's own keep `andesite` and
  `brass`, so older saves read as before). `Covered`, whether a block above covers a horizontal segment, is Create's
  and stays apart from the casing.
- **Drawn:** clients draw Create's casing models with `sprite` where they have `create:block/belt/brass_belt_casing`,
  as the andesite casing does, and the cover along the belt's axis over a covered horizontal segment. Create loads
  `cover_x` and `cover_z` as standalone models at the next resource load. Naming `sprite` under a model's `textures`
  is not enough for the block atlas to hold it: a face of one of your own block models must use it. Your casing
  block's model can do that:

  ```json
  {"parent": "minecraft:block/cube_all", "textures": {"all": "mymod:block/steel_belt_casing"}}
  ```

  Every face of `cube_all` uses the texture key `#all`, so each face draws `sprite` and the atlas takes it in.
- **Checked:** ids must be namespaced (`BeltCasingError::InvalidId`). This API takes only casing blocks and items
  outside `create:` and `minecraft:` (`BeltCasingError::ReservedNamespace`): that is a limit of the API, not something
  Create or the game do with other casings there. A second casing with the same block or item is refused
  (`BeltCasingError::Duplicate`). When a world opens, a casing whose block or item the game hasn't is left unused and
  a warning in the game's log says why.
- **Missing:** a belt saved with a casing no registration names (your mod removed) keeps the id. It is drawn as
  Create's brass casing model without a cover, as Java draws a cased belt with no casing or one it can't read, takes
  another casing or the wrench as usual, and is cased in yours again once you register it. A cased belt with no casing
  name is drawn the same way.
- **Not included:** what lies on the belt, and model geometry or a renderer of your own. A schematicannon prints your
  casing's segments uncased, as Create's `CasingType` ordinals do in Java with Alloyed.

### Girder families and brackets (`register_girder`, `register_bracket`)

In Java an addon's girder subclasses `GirderBlock` and `GirderEncasedShaftBlock`, and its bracket `BracketBlock` with
a `BracketBlockItem`, as Bits n' Bobs does for its weathered girder and bracket. Here, call these from
`Hooks::register` on both sides, after declaring the blocks, their items and the encased shaft's block entity type:

```rust
use create::api::blocks::{register_bracket, register_girder};
let shaft = r
    .block_entity_type("mymod:weathered_girder_encased_shaft")
    .blocks(&["mymod:weathered_girder_encased_shaft"])
    .build();
register_girder(r, "mymod:weathered_girder", "mymod:weathered_girder_encased_shaft", &shaft)?;
register_bracket(r, "mymod:weathered_bracket")?;
```

- **Girders:** your girder acts as `create:metal_girder` and your encased shaft as `create:metal_girder_encased_shaft`
  ([`acts_as`](#usage-acts_as)'s rules: Create's properties, checked when a world opens, a block that fails acting as
  nothing). If either half fails, the whole family is off in that world: no shaft goes into or out of it, no helper
  extends it and the wrench pairs nothing with it. `shaft` gets Create's kinetic parts, so the encased shaft turns and
  keeps its kinetic state.
- **Joining:** girders and encased shafts of every family join each other under Create's rules (`instanceof
  GirderBlock`): beams, tops and bottoms, brackets, placards and lanterns beside them, and support lost
  (`GirderBlock.updateShape`).
- **Staying in the family:** Create's shaft on your girder makes it your encased shaft, and the wrench gives your
  girder back and the shaft to the player. The wrench pairs a girder's top or bottom only with a girder of the same
  family beyond (`AllBlocks.METAL_GIRDER.has`). Your girder item (the girder's id) placed on your girder extends the
  line with your girder (your `GirderPlacementHelper`), never Create's, and Create's item never extends yours. This
  assumes the addon brings its own placement helper and wrench behaviour in Java, as Bits n' Bobs does; Create's
  `GirderBlock`, `GirderPlacementHelper` and `GirderWrenchBehavior` only know Create's `metal_girder` and its encased
  shaft. Create's metal girder item on a shaft still makes Create's encased shaft (`ShaftBlock.useItemOn`). Drops are
  your loot tables'.
- **Brackets:** your bracket item goes on what Create's go on (shafts, cogwheels, large cogwheels, fluid pipes, and
  blocks acting as them), never anything else, with your block's place sound. The bracket keeps your block's id while
  it is on: saved (`Block` beside Create's fields, so older saves read as before), carried on a moving structure, drawn
  by clients as your block's model with Create's `facing`, `axis_along_first` and `type`, taken off by the wrench, given
  back when another replaces it and dropped when its block goes, each time as your item. Your item paves no track.
- **Checked:** ids must be namespaced and outside `create:` and `minecraft:` (`FamilyError::InvalidId`,
  `ReservedNamespace`); a girder and encased shaft that are one block, or a bracket registered twice, are refused
  (`Duplicate`); a block that already acts as Create's, is a kinetic part, a forwarder, a belt machine, an addon
  redstone link or spout target, or a girder family, bracket or rope pulley family of another registration, or a
  `shaft` type that is Create's, a kinetic part's, a redstone link's or a rope pulley family's, is refused
  (`ConflictingRole`). When a world opens, a bracket whose block lacks one of Create's bracket states or whose item
  the game hasn't is no bracket, and the game's log says why.
- **Missing:** a bracket saved by a mod that is gone keeps its id, is drawn as nothing and paves nothing, and is your
  bracket again once you register it.
- **Not included:** connected textures and your girder's own model (`GirderCTBehaviour`, a custom baked model), new
  bracket hosts, and a schematic's item requirements for your encased shaft.

### Rope pulleys (`register_rope_pulley`)

For a rope pulley with its own rope and magnet blocks, as Bits n' Bobs' `ChainPulleyBlockEntity` subclasses Create's
`PulleyBlockEntity` to scan and restore its own pair. Call this from `Hooks::register` on **both sides**, after
declaring the three blocks and the pulley's block entity type (`kind` must list `pulley`):

```rust
use create::api::blocks::{RopeParts, register_rope_pulley};

let kind = r
    .block_entity_type("mymod:chain_pulley")
    .blocks(&["mymod:chain_pulley"])
    .build();
register_rope_pulley(
    r,
    "mymod:chain_pulley",
    &kind,
    RopeParts {
        rope: "mymod:chain_rope",
        magnet: "mymod:chain_pulley_magnet",
    },
)?;
```

- **Roles:** all three ids are claimed atomically (`FamilyError::InvalidId`, `ReservedNamespace`, `Duplicate`,
  `ConflictingRole`, `NoCreate`). None of the three may be in `create:` or `minecraft:`, duplicated within or across
  families, or already registered with `acts_as`, `kinetics::register_part`, `kinetics::register_forwarder`, or
  `processing::register_belt_processing*`; a registered rope or magnet is likewise refused by those calls and by
  `register_bracket`, `register_girder`, Redstone Links and spouting targets. `kind` may not be Create's kinetic
  block entity type, a type already used by a block acting as one of Create's (`acts_as`, a girder family's encased
  shaft or another rope pulley family), a kinetic part's, or an addon Redstone Link's; `acts_as`,
  `register_part`, `register_girder` and Redstone Links likewise refuse a rope pulley family's type.
- **Properties:** checked when a world opens. `pulley` must declare `axis` (`x`, `z`), as `create:rope_pulley` does;
  both `parts.rope` and `parts.magnet` must exist and declare `waterlogged` (`true`, `false`). If any check fails, the
  game's log says why and the pulley stays idle rather than hanging Create's rope.
- **Scan and restore:** the pulley runs at Create's speed and range. It scans only its own `parts.rope` and
  `parts.magnet` (wet or dry); the first other block — including Create's rope or another addon's rope — ends the scan
  and is evaluated as the structure's anchor under normal movement rules. On stop, it restores `parts.magnet` at the
  end and `parts.rope` above it, waterlogged in water, breaking blocks in the column as Create's pulley does.
- **Breaking:** registering says that your blocks are what Java's `PulleyBlock`, `PulleyBlock.RopeBlock` and
  `MagnetBlock` subclasses are, so they break as Create's do: where the pulley or any one block of the rope goes, the
  rest of the rope breaks with its drops, leaving its water, and a resting pulley starts from its top again. Don't do it
  in your own blocks as well. It goes by the kind of block, as Java's `instanceof` does, so a rope joined to another
  pulley's breaks with it. Changing only `waterlogged`, or writing with `MOVE_BY_PISTON`, breaks nothing, and a
  structure loaded over a hanging pulley leaves the rope it loads. There is no way to opt out; blocks that should stay
  standing aren't a pair for this call.
- **Persistence:** a running pulley saves its pulley block id with the moving structure. If that family is no longer
  registered when the world reloads (mod removed), the structure still lands and no rope is restored (never Create's).
- **Rendering:** while running and at rest, clients draw `parts.rope` and `parts.magnet` down to the structure instead
  of Create's rope and magnet (skipping Create's stock half-rope and half-magnet partials).
- **Not included:** custom pulley speed, arbitrary placement callbacks, wrench conversions between pulley types, or
  hose-pulley fluid mechanics.

### Encased piston extension poles (`register_encased_pole`)

In Java an addon's encased piston pole subclasses `PistonExtensionPoleBlock` and implements `EncasedBlock`, as
Bits n' Bobs does for its sleeve variants. Call this from `Hooks::register` on **both sides**, once per variant,
after declaring the block:

```rust
use create::api::blocks::register_encased_pole;
register_encased_pole(r, "mymod:brass_encased_pole")?;
```

The block must declare `facing` (the six directions) and boolean `empty`. This is checked when a world opens: a
variant without every such state is off in that world (it acts as an ordinary block) and the game's log says why.

- **Extension line:** an occupied, aligned encased pole (`empty=false`, `facing`'s axis matching the piston), behind
  or in front of a mechanical piston's base, counts as an extension pole when Create forms the piston's pole line
  (range and `maxPistonPoles`). During assembly Create leaves the sleeve at its cell with `empty=true` and carries a
  stock `create:piston_extension_pole` in the moving structure, so saving and moving work as for Create's own
  poles.
- **Returning poles:** when a moving piston pole lands on an empty encased pole on the same axis, Create refills it
  in place (`empty=false`) instead of placing a stock pole.
- **Nothing else goes through a sleeve:** the piston's own poles pass an empty aligned sleeve, as they pass through
  its base; its head, the blocks it carries (a stock pole among them) and whatever a gantry or pulley moves stop
  in front of it. So with a sleeve in front of it a piston goes back only until its head
  meets the sleeve: it comes to rest there, still `extended` with a pole in the sleeve, and goes out again from
  there. With the head right at the sleeve it doesn't start to go back, so a fully extended piston whose pole next to the
  head is cased moves neither way until that sleeve is uncased or a stock pole takes its place. A bearing's arm isn't
  stopped by blocks in Create either: where it lands on a sleeve, the sleeve breaks and drops. No block is lost, dropped or doubled, and the
  line breaks as one, as with Create's own poles. Bits n' Bobs' `ContraptionColliderMixin` lets any contraption block
  into an empty aligned sleeve instead.
- **Structures:** a train, bearing or other structure that takes a piston, head or pole takes the encased poles on its
  line too, filled or empty, each as the block it is.
- **Replacement:** if the sleeve cell no longer holds an empty aligned sleeve when the pole lands (another block
  replaced it), refill is skipped and the normal landing rules apply, never refilling over the replacement.
- **Breaking:** Create's piston, piston head and extension pole break rules recognize registered encased poles as
  extension poles on the piston's axis, empty sleeves included, so breaking one of them destroys or retracts the rest
  of the line as it does for Create's own poles. The rules run from Create's `BlockPart::on_destroyed_by_player`, once
  the break is allowed, so a mod cancelling the break leaves the line standing. A piston removed while it moves, by a
  player, `/setblock` or anything else, puts its structure back and then breaks its line the same way, always with
  drops; the blocks it carried stay.
- **Message:** a filled sleeve placed behind a piston clears its "no poles" message, as an extension pole does.
- **Checked:** ids must be namespaced and outside `create:` and `minecraft:` (`FamilyError::InvalidId`,
  `ReservedNamespace`); registering a block twice is `Duplicate`; a block that already acts as Create's, is a
  kinetic part, a forwarder, a belt machine, an addon redstone link or spout target, or a girder family, bracket,
  rope pulley family or encased pole of another registration is `ConflictingRole`, and a registered encased pole
  is refused by those other addon role registrations too.
- **Addon's own:** casing a block, refilling an empty sleeve by hand, uncasing/wrenching it and its model, drops
  and recipes are not done by this API; the addon implements those, as Bits n' Bobs does for its
  `EncasedPistonExtensionPoleBlock`.

### Contraption controls' filter (`create::api::contraptions::controlled`)

In Java an addon adds its item to `#create:contraption_controlled` so that contraption controls take it as their
filter. Sunrise doesn't let a mod add to another namespace's tags (`API_GAPS.md`), so call this instead, from
`Hooks::register`, once per item:

```rust
create::api::contraptions::controlled(r, "mymod:copper_drill")?;
```

It's opt-in per item, as tagging is in Java: `acts_as` doesn't do it for you, and the item needn't be an actor's own.
A malformed id is refused (`ControlledError::InvalidId`). The item still isn't *in* the tag: datapacks, other mods'
tag queries and recipe viewers don't see it there.

---

## 5. Reading Create's railway (`create::api::trains`)

Server thread only, but for `signals::client_state`. Returns snapshots of Create's live railway
(`GlobalRailwayManager`, `Train`, `ScheduleRuntime`), `None` while no world is open, before the overworld's first tick
loads the railway, or when called re-entrantly from inside one of Create's own callbacks. So an empty list always means
an empty railway.

| Function | Returns | Create anchor |
|---|---|---|
| `stations()` | `Option<Vec<Station>>` | Each track graph's `EdgePointType.STATION` points (`GlobalStation`) — sorted by `(dimension, pos)` |
| `trains()` | `Option<Vec<Train>>` | `GlobalRailwayManager.trains` (`Train`, `getCurrentStation`, `navigation.destination`) — sorted by `id` |
| `schedule::entries(train_id)` | `Option<Vec<EntryView>>` | `Schedule.entries` (`ScheduleEntry`, `ScheduleInstruction`, `ScheduleWaitCondition`) — owned copies of definition data only |
| `fuel::register_fuel(id, FuelFn)` | `Result<(), RegisterError>` | `Train.burnFuel` — a fuel of an addon's own, asked when a train looks for some and carries no item that burns ([Fuel for trains](addon-train-fuel.md)); `Train::fuel_ticks` is what is left (`fuelTicks`) |
| `schedule::register_condition(id, ConditionFn)` | `Result<(), RegisterError>` | `Schedule.CONDITION_TYPES` — a pure wait condition, asked as `ScheduleWaitCondition.tickCompletion` with a `ConditionContext` and its `Data`, answering `Wait::{Pending, Complete}` |
| `schedule::register_instruction(id, takes_conditions, InstructionFn)` | `Result<(), RegisterError>` | `Schedule.INSTRUCTION_TYPES` — an instruction, asked as `ScheduleInstruction.start` with a `StartContext` and its `Data`, answering `Start::{Next, Retry, Travel, TravelTo}` |
| `schedule::register_editor(PartKind, id, Editor)` | `Result<(), RegisterError>` | `IScheduleInput` — the instruction's or condition's inputs, first `Data`, icon and summary on the schedule's screen |
| `conductors::register_conductor(r, block, ConductorCheckFn, Option<ScheduleUpdateFn>)` | `Result<(), RegisterError>` | `ConductorBlockInteractionBehavior` — an addon block that conducts a train beside controls, takes Create's conductor clicks (hand over, continue, take back a schedule) and may update its own state on the carriage when a click gives or takes one (`ScheduleUpdate`) |
| `points::register_point(r, block, kind, PointFn)` | `Result<(), RegisterError>` | `TrackEdgePoint` bound as a `TrackObserver` — an addon block on the track whose `PointSpec` cost route searches pay for crossing it (`Navigation.search`'s penalties) |
| `points::refresh(host, level, pos)` / `points::bound(level, pos)` | `Result<(), RefreshError>` / `Option<bool>` | Asks the block's callback again after its data changed / whether the point stands on the track |
| `signals::state(level, pos)` / `signals::client_state(host, level, pos)` | `Option<signals::State>` | `SignalBlockEntity.getState` — `Red`, `Yellow`, `Green` or `Invalid` of the train signal at `pos`. `state` is the server's, and `None` on a client; `client_state` is for a renderer or a goggles callback. Nothing tells of a change: ask again each tick (from the release after `6.0.11-0.2.12`) |
| `points::train_over(level, pos)` | `Option<TrainKey>` | `TrackObserver.getCurrentTrain` — the train over the point. Server only; nothing tells of a change: ask again each tick (from the release after `6.0.11-0.2.12`) |
| `bogeys::register_bogey(r, block, kind, Geometry)` / `bogeys::register_style(r, id, Style)` | `Result<(), RegisterError>` | `AbstractBogeyBlock` (`getWheelRadius`, `getWheelPointSpacing`, `getDefaultStyle`) / `BogeyStyle` — an addon bogey a station assembles trains on, and the styles that pick the block drawn for it |
| `bogeys::register_renderer(r, style, Size, BogeyRenderFn)` | `Result<(), RegisterError>` | `BogeyRenderer`, `BogeyStyle.Builder.size` — draws a style's bogeys on moving carriages, their wheels turning |
| `bogeys::register_placed_renderer(r, kind)` | `Result<(), RegisterError>` | `BogeyBlockEntityRenderer` — draws placed bogeys of a block entity type by their styles' renderers |
| `bogeys::geometry_of`, `style_of`, `block_for`, `next_style`, `can_assemble` | Registered geometry and styles | `BogeyStyle.getBlockForSize`, `getNextStyle` |
| `track::register_material(r, id, kind, Material)` | `Result<(), RegisterError>` | `TrackMaterial` — an addon block acting as `create:track`, its laying/refunding item, optional curve tie and rail blocks (`Material::with_curve_models`, `TrackModelHolder`) and the material id its curves keep |
| `track::material_at(host, level, pos)` | `Option<String>` | `TrackBlock.getMaterial` — the loaded block's material id (`create:andesite` for stock), not curves crossing the cell |
| `fluids::register_mounted_fluid(r, block, MountedFluidOptions)` / `fluids::register_fluid_interface(r, block, FluidInterfaceOptions)` | `Result<(), RegisterError>` | Mounted fluid storage and portable fluid interfaces on contraptions, carts and trains; see §20 and [Mounted fluids and portable fluid interfaces](addon-mounted-fluids.md) |

A station block standing on no track is no station on a graph, so `stations()` leaves it out, as Create has it only as
an edge point.

`Train` carries `id` (a live `u32` handle, never reused while the world runs, nor after a reload: the counter is saved
with the railway; a train is given a new one as the railway loads), `key` (`TrainKey`, durable identity persisted
across reloads and generated once for legacy saves — key durable addon state such as departure history by `key`, not
`id`; a world taken back to an older build that does not save train keys and then reopened here gives its trains new
keys), `name` (empty when unnamed), `derailed`, `speed`
(blocks/tick along the track, `0.0` if non-finite), `schedule`, `station` (`None` when off the track or crashed), and
`destination` (`None` when off the track or crashed). `Schedule` carries `entries` (each with `instruction`, including
`Instruction::Addon { id }` for non-built-in instructions, a running average of `transit` ticks, and delay-only `dwell`
ticks; `dwell` and `waited` remain `None` for entries with unavailable parts), `cyclic`, `current` (may briefly equal
`entries.len()` for one tick before wrapping or pausing), `phase` (`BeforeTransit`, `InTransit`, `AfterTransit`),
`waited` (while it waits at the current entry, the ticks of that entry's `dwell` already waited, kept across a reload
as Create keeps them, so `dwell - waited` is left), `paused`, and `title`. `schedule::entries(train_id)` returns owned
`EntryView { instruction: PartView, conditions: Vec<Vec<PartView>> }` copies (`PartView { id, data, available }`)
without touching `trains()`'s lightweight summary cost. All exported types are `#[non_exhaustive]`.

Unknown, addon, versioned or malformed schedule instructions, conditions, columns and entries are kept losslessly
across items, station auto-schedules, the railway save and the schedule screen: each part keeps its original compound
verbatim (including any `Version` or extra siblings, or malformed `Id`/`Data`/column tags), and no `Version` is written
for parts built in code. Their `PartView.available` is `false`, except a part whose id an addon registered
(below); Create's own parts are always available. A train pauses before executing or evaluating any entry whose
instruction, or whose condition when the instruction takes conditions, holds an unavailable part; it keeps condition
progress and never resumes by itself; `dwell` and `waited` are `None` for such entries. The screen
shows condition columns on marker entries only when one of their conditions is unknown, and unknown parts can only be
removed deliberately, never silently dropped, mutated or forged. Create Java instead coerces an unknown instruction to a blank
destination and drops or nulls unknown conditions, so this port deliberately preserves more than Java. Key durable
addon state such as departure history by `Train::key`, not the live `Train::id` handle.

From the release after `6.0.11-0.2.4`, `schedule::register_condition(id, callback)` makes an addon wait condition
run. Call it from `Hooks::register`; ids in `create:` or `minecraft:` and malformed ids are refused, and
re-registering an id replaces its callback. The callback is a plain function pointer, asked on the server only during
the railway's condition evaluation (`ScheduleRuntime.tickConditions`), once a tick for each column it heads while its
train waits at a station, and never while the train is paused, travelling, cooling down or on an entry holding an
unregistered part. It gets a `ConditionContext` (the live `train_id`, the durable `key` as `Train::key`, the `entry`
index, the `Station` it stands at, the overworld's `day_time`, the `elapsed_ticks` it has waited before this evaluation
and `station_entity_ticking`) and the condition's saved `Data` compound. `station_entity_ticking` is read as Create's
`Unloaded` condition reads the station, without loading its chunk: `Some(false)` when the chunk is unloaded or doesn't
tick entities, and `None` only when the train stands at no station. `Wait::Pending` holds the train and adds one
saturating tick to its column's timer; `Wait::Complete` moves its column on and resets the timer. A train held by
`Pending` still gives its schedule back to an empty-handed click on its conductor, as with Create's own conditions. The
callback must be pure: it is asked while the railway is held, so reads of `create::api::trains` from it answer `None`,
and it must not change the world. If it panics it is [dropped](#a-callback-that-panics), and its trains pause as for an
unregistered condition. A registered condition reads `available: true` and keeps its entry's `dwell`,
`waited` and predictions; an unregistered one still pauses its train with its data and progress kept.

From the release after `6.0.11-0.2.11`, `schedule::register_instruction` runs an addon's instruction the same way, which
sends the train to a station or on to the next entry, and `schedule::register_editor` lets players add and change either on
the schedule's screen; the server checks what the screen sends. Status text for addon conditions, metadata entries, paths
of an addon's own and timed effects are left for later slices. See
[Schedule instructions and wait conditions](addon-schedule-conditions.md) for an example and the full semantics.

`points::register_point` makes an addon block a railway edge point: it binds to the track it picked in its block
entity data (or the straight track beside it) as a track observer does, only where nothing else stands within 0.75,
and each route search that crosses it pays the `PointSpec` cost its callback gives from a `PointQuery` (the block's
state, its properties by name and its data), both ways or `directional`ly the way its pick faces. That cost goes beyond
Create, which charges only for stations, signals and other trains. A new cost is paid from the next search; trains on
their way keep their path. A point that switches often should answer cost 0 rather than `None`: only a point coming or
going builds the graph again. Points stay on the graph while unloaded, are saved with the railway, keep their place
from points placed later and turn with structures. See [Railway edge points](addon-edge-points.md).

`conductors::register_conductor` makes an addon block a train conductor where its
`ConductorCheckFn` accepts the state: it counts beside train controls on a carriage and drives it
as a lit blaze burner does, and its carriage clicks run Create's conductor interactions (hand a
held `create:schedule` over, continue a paused train, take the schedule back with an empty hand,
with the messages, sounds and advancement). Its optional `ScheduleUpdateFn` is
`ConductorBlockInteractionBehavior.onScheduleUpdate`: called with `has_schedule` true before a
click hands a schedule over and false after a click takes one back, returning a state of the same
block to put on the carriage (synced to clients with the carriage's blocks, saved with the train)
or `None` to leave it. `is_valid` runs on the server when a carriage is assembled (the count is saved with the train) and on
each click, and must be pure; a panic in either callback drops the whole conductor registration
until restart, as elsewhere in this API. A state its predicate refuses takes the ordinary
movement-interaction or storage click path on a carriage. See
[Train conductors](addon-conductor-interactions.md).

`bogeys::register_bogey` makes an addon block a bogey of its own wheel radius and wheel point spacing (finite, from
1/16 up to 4 and 8 blocks), and `bogeys::register_style` a style naming its block for each `Size`. A station assembles
a train on an addon bogey once it resolves: its default style is registered and names it, and no style names it under
another size; otherwise the station assembles nothing, says it can't move that block (Create's `unmovableBlock`
message) and Create's diagnostic log (`CREATE_DEBUG_LOG`) says why. The placed block rides, gives the train its
geometry and lands back, as Create's `CarriageBogey.type` does. The style its block entity's `BogeyData` names (else
its default style) only picks what is drawn: its block for the bogey's size, with the properties both blocks share; a
style no mod registered is kept and draws the placed block. Each bogey's own spacing places its wheel points, its
carriage's anchors and stress, and its radius turns its wheels on each client. The train keeps the whole
`BogeyData`, saves it, and writes it back when taken apart; its blocks land counted in whole blocks from the station,
as `Train.disassemble` counts them. A moving carriage draws the style's block's model rigidly at the bogey's pose. A
train whose bogey's mod is gone keeps its data and stands still. A registered bogey with a horizontal `axis` holds the
blocks at its axle's ends in a structure, as Create's do. From the release after `6.0.11-0.2.12`,
`bogeys::register_renderer` draws a style's bogeys of a size on moving carriages in place of the block's model, told
how far the wheels have turned and the bogey's data (`BogeyRenderer`); `Style::with_sound` and `with_particles` give its
rolling sound and its wheels' particles; `Geometry::with_coupling` places the coupling's end and `Geometry::in_pairs`
keeps a carriage from standing on the bogey alone. From the release after `6.0.11-0.2.12`,
`Geometry::with_tracks` and `Style::with_tracks` name the track types it runs on (`create:standard` otherwise): its
train stops on any other, and looks for its way over those all its bogeys take. From the release after
`6.0.11-0.2.13`, `TrackTypes::with_also` names further types it runs on, and `Geometry::with_style_tracks` a bogey's
own in one style. From the same release Create's wrench takes a placed bogey through the styles of its cycle group
(`Style::with_name`, `with_default_data`), Create's own bogeys with those in `create:standard`; a click on a station's
assembly track changes its size; `bogeys::register_placed_renderer` draws placed bogeys by their styles' renderers; and
`Style::with_particle_options` takes particles with options. Upside-down bogeys and the railway casing schematics ask
for are not ported. See [Railway bogeys](addon-bogeys.md).

`track::register_material` makes an addon block a track material acting as `create:track`, with its
placing and refunding item (`Material::new(block, item)`) and, optionally, the blocks drawn for its curves' tie, left
rail and right rail (`with_curve_models`). The block must declare Create's `shape`, `turn` and `waterlogged` track
states with all their values, and its item must place the block; synchronous refusals are malformed ids (curve model
blocks included) and material ids over 1024 bytes, material, block or item ids in `create:` or `minecraft:`, duplicates and blocks or block entity
types with another Create role. Missing blocks or items, an item not placing the block and incompatible states are
checked when a world opens: the material is then inactive with one diagnostic in Create's opt-in log, its block is not
track and its item lays nothing. A curve takes the material of the stack that laid it at both ends, whichever end is
picked up or wrenched, costs, drops and refunds that material's item and draws its curve model blocks where Create
draws its own pieces; a model block that is missing or air draws Create's own piece. The three blocks need an
ordinary, non-empty block model: a barrier or structure void draws nothing and a chest or water as a rail leaves that
rail out, as the mod API does not say when a model is empty.
Mixed-material joins keep each endpoint's block. Untyped legacy curves read as stock `create:andesite`, and so does
a saved `Material` that is not a `namespace:path` id or is over 1024 bytes. A curve whose
material is unknown or inactive keeps its id in saves and otherwise works as Create's own track, as Create falls back
to andesite: trains cross it, Create's pieces draw it and it is charged, dropped and refunded in `create:track`.
`material_at` reports the loaded block's material, not every curve crossing the cell. From the release after
`6.0.11-0.2.12`, `with_track_type` gives its track a type (`mymod:narrow`) that only bogeys naming it run on; the
track's geometry stays Create's. See [Railway track materials](addon-track-materials.md).

```rust
for train in create::api::trains::trains().unwrap_or_default() {
    if let Some(dest) = train.destination {
        log::info!("{} heading to {}", train.name, dest.name);
    }
}
```

## 6. Machines over or under a belt or depot (`create::api::processing`)

For a block that works the item on the belt segment or depot two below it, as Create's press,
deployer and spout do (`BeltProcessingBehaviour`, `BeltProcessingCallbacks`).

```rust
use create::api::processing::{self, Process, ProcessingQuery};

fn energise(q: &mut ProcessingQuery<'_>) -> Process {
    // q.item(), q.pos(), q.block_pos(), q.level(), q.host(), q.locked()
    // q.host_mut(): the machine's own state, its block entity at q.block_pos(), say
    Process::Pass // or Hold, Remove, Process::convert(held, outputs)
}

// Inside Hooks::register, on the server:
processing::register_belt_processing("mymod:energiser", energise)?;
```

| Item | Create anchor |
|---|---|
| `Process` (`Pass`, `Hold`, `Remove`, `Convert { held, outputs }`, built with `Process::convert(held, outputs)`) | `BeltProcessingBehaviour.ProcessingResult`; `TransportedResult.convertTo`, `convertToAndLeaveHeld` |
| `ProcessingQuery` (`item`, `pos`, `block_pos`, `level`, `host`, `host_mut`, `locked`) | what the callbacks are given |
| `register_belt_processing(block, fn(&mut ProcessingQuery) -> Process)` | the block's `BeltProcessingBehaviour` |
| `register_belt_processing_below(block, fn(&mut ProcessingQuery) -> Process)` | Addon extension; stock Create checks only above |

- `pos` is the belt segment or depot. `block_pos` is the registered block two above it, or one
  below for `register_belt_processing_below`. Only one machine gets the stack per call. An upper
  machine takes priority even when it passes. Both positions respect a blocked space above the
  item on arrival, not while held. A belt asks its machines only where it is horizontal, as Create's
  does, so a machine below a sloped belt is never asked.
- `locked` is whether the item is held there being worked (`handleHeldItem`) rather than arriving
  (`handleReceivedItem`).
- `Pass` lets it move on, `Hold` keeps it in place and `Remove` takes it away (Create's
  `ProcessingResult`). `Convert { held, outputs }` is what Create's press, spout and deployer do when
  they finish: `handleProcessingOnItem` with a `TransportedResult`, then HOLD. On a belt, `held` goes
  back to the segment's centre unlocked and `outputs` take the item's place locked; an arriving
  item is converted only within half a block of the centre. On a depot, `held` (else the first
  output) stays on it, locked, and the other outputs go into its output slots. The stacks are copied
  as the press copies them: fan processing cleared, the outputs at a new angle. A stack too big for one
  place is split, not cut: on a belt into stacks of 255 (the most one belt item holds), each piece of
  `held` put back as `held` is and asked again; on a depot into stacks of its own stack size (the most
  its slots hold, where Java's depot holds any count), the pieces of `held` past the first going
  with the outputs. `Convert` is built with `Process::convert`,
  so it can grow fields.
- Each tick an item is held there, the function is asked again with `locked` true, as
  `handleHeldItem` is: it keeps its own progress (a timer in its block entity, say, written through
  `host_mut`, as Create's callbacks start the press or fill the spout) and answers `Hold` until it
  converts or lets the item go. What it changes is in place before its answer is applied. An answer
  for a depot whose stack is no longer the one it was asked about (it took it, say) is not applied.
- A stack it puts on the belt it is asked about, through the belt's `ITEMS`, goes on as Create's `insertItem`
  puts it: refused where a stack put on that segment from above is still within a block, else on from the
  belt's next tick. While it is asked, that belt's own stacks are out of the world for the belt's tick, so
  `ITEMS` finds none there to read or take; a depot's are there.
- Register on the server. It is asked only while your block stands at its registered offset; with it
  gone, a held item on a belt is let go, as Create's belt does.
- Registering the same block again replaces its function and offset. A block acting as one of Create's
  (`create::api::blocks::acts_as`) can't be registered, nor can a registered block act as one.

---

## 7. Boiler heaters (`create::api::boiler`)

For a block that heats Create's boilers by a level of its own (`com.simibubi.create.api.boiler.BoilerHeater`), as
Crafts & Additions' liquid blaze burner does. A block that only needs passive heat goes in the
`create:passive_boiler_heaters` block tag instead, and a fuel item in `create:blaze_burner_fuel/regular` or
`.../special`; neither needs code.

| Item | Create anchor |
|---|---|
| `register_heater(block, fn(&HeaterQuery) -> f32)` | `BoilerHeater.REGISTRY.register` |
| `find_heat(host, level, pos) -> f32` | `BoilerHeater.findHeat` |
| `boiler(level, pos) -> Option<Boiler>` | `FluidTankBlockEntity.boiler` (`BoilerData`) |
| `HeaterQuery`: `state`, `properties`, `property(name)`, `host()`, `level()`, `pos()` | `BoilerHeater.getHeat(Level, BlockPos, BlockState)` |
| `NO_HEAT` (`-1.0`), `PASSIVE_HEAT` (`0.0`) | `BoilerHeater.NO_HEAT`, `PASSIVE_HEAT` |
| `blaze_burner` | `BoilerHeater.BLAZE_BURNER` |

```rust
use create::api::boiler::{self, HeaterQuery, NO_HEAT, PASSIVE_HEAT};

// A block whose `level` property says how hot it is.
fn coil_heat(q: &HeaterQuery<'_>) -> f32 {
    match q.property("level") {
        Some("off") => NO_HEAT,
        Some("warm") => PASSIVE_HEAT,
        Some(n) => n.parse().unwrap_or(NO_HEAT),
        None => NO_HEAT,
    }
}

// Inside Hooks::register:
boiler::register_heater("mymod:heating_coil", coil_heat)?;
// A block with a `blaze` property heating as Create's burner does:
boiler::register_heater("mymod:liquid_burner", boiler::blaze_burner)?;
```

- **Reading heat:** `boiler::find_heat(host, level, pos)` reads one loaded block on the server,
  including another mod's heater. It calls the heater now, not a boiler's cached total. Unloaded
  positions, missing heaters, cycles and calls beyond 32 nested registered heaters give `NO_HEAT`.
  Compare against zero, not just `NO_HEAT`: a registered heater may return any negative value.
- **Reading a boiler:** from the release after `6.0.11-0.2.12`, `boiler::boiler(level, pos)` reads the boiler of the
  tank any of whose blocks is at `pos`: its `controller`, `size`, `water_supply`, `active_heat`, `passive_heat`,
  `engines` and `whistles`, and from those `level()`, `is_passive()`, `max_heat_for_size()`, `max_heat_for_water()` and
  `engine_efficiency()` as Create works them out. It is a copy, read on the server thread: read it again for the next
  tick. A display source, a threshold switch reading, a heater or a movement behaviour may read it too.
  - A tank with nothing on it gives one whose `is_active()` is false. So can, until Create's next tick, a tank that
    just grew, split or joined another, whatever stands on it (in Java one that grows counts again at once). Its
    water and heat then start over, as in Java. A gauge that must not flicker waits a few ticks before it shows "no engines".
  - `None` is "no answer", not "no engines": no tank there, a tank whose `controller` isn't loaded, a level Create
    hasn't opened (as just after the world opens), or a call from inside one of Create's own changes, a schedule's wait
    condition among them.
  - A creative tank answers too, with 200 mB of water a tick once its boiler runs. Its `engines` are counted but turn
    nothing, whatever `engine_efficiency()` says, as in Java.
  - A client always gets `None`, a goggles callback in single player too: send what it shows in your block entity's
    update tag.
  - `engine_efficiency()` is infinite for a passive boiler with whistles and no engine, as in Java.
- **What counts:** for each block under a boiler, a negative heat is none and `0.0` is passive. A positive heat adds to
  the boiler's level the way Create adds it (`activeHeat += heat`, onto a whole number), so `1.5` counts as `1`, and
  anything below `1.0` adds nothing and doesn't count as passive either. Passive heat counts only while no block under
  the boiler gives a positive one. Create's burner gives `1` fading or kindled and `2` seething.
- **Order:** a block's own registration is asked first, then Create's blaze burner rule and the
  `create:passive_boiler_heaters` tag, as Create's one registry (`SimpleRegistry.get`) takes a block's registration
  before any provider. Create's own blaze burner keeps its rule.
- **When it's asked:** when the boiler forms, when its engines or whistles change, and when a block under it changes
  state (`FluidTankBlock.updateShape` from below: any write that updates shapes, a `BlockUpdateFlags::CLIENTS` one
  included). A change beside or above the boiler doesn't ask again, and neither does loading the world: a loaded boiler
  keeps the heat it saved. A heater whose heat depends on its block entity's data should change its block state when
  that heat changes, as Create's burner changes its `blaze` property: a change of its data alone isn't seen.
- **Where it runs:** on the server thread, outside Create's own writes, so it may read the block's block entity through
  `host()` or call the other `create::api` reads.
- **Ids:** ids must be valid `namespace:path`, outside `create:` and `minecraft:`. Registering a block again replaces
  its function (Create's registry refuses a second registration; here a mod's registration may run on both sides of
  one process).

Feeding Create's own blaze burner from another mod (Liquid Fuel's liquid burning) isn't offered yet: it sets the
burner's heat and burn time directly, which needs more of the burner than this section covers. It is on
[issue #814](https://github.com/OlaHulleberg/create-sunrise/issues/814).

---

## 8. Mechanical arm points (`create::api::arms`)

From `6.0.11-0.2.3`. For a block a mechanical arm takes from or delivers to, as Create's own points do
(`ArmInteractionPointType`, `ArmInteractionPoint`). The addon keeps its inventory and its rules; Create keeps the
selection, range, motion and the held stack. The full contract is in [mechanical arm points](addon-arms.md).

| Item | Create anchor |
|---|---|
| `register_point(block, InteractionPoint)` | `ArmInteractionPointType` registration |
| `InteractionPoint::new(can_create, insert)` | `canCreatePoint`, `insert` (a `DepositOnlyArmInteractionPoint`) |
| `.with_input(Input::new(slots, extract))` | `getSlotCount`, `extract` |
| `.with_top_face()` | `TopFaceArmInteractionPoint` (the claw aims at the centre otherwise) |
| `.with_offset([x, y, z])` | `ArmInteractionPoint.getInteractionPositionVector` at a block-local offset in `[-1.0, 2.0]` |
| `.with_offset_by_state(fn)` | the same, by the point's `cachedState`; from the release after `6.0.11-0.2.15` |
| `Transfer::Simulate`, `Transfer::Commit` | the `simulate` flag |

Each offset coordinate must be finite and in `[-1.0, 2.0]`; `register_point` refuses any other with
`RegisterPointError::InvalidOffset`. `.with_offset` overrides `.with_top_face()`, and `.with_top_face()` clears an
offset. Java subclasses can also return any vector and point the claw in another direction; here the claw points down.
`.with_offset` is fixed along the world's axes; for a block that can be turned, `.with_offset_by_state` gives the offset by
its state.

```rust
use create::api::arms::{Input, InteractionPoint, register_point};

// Inside Hooks::register, with the addon's own `take_dish` and `add_ingredient`:
register_point(
    "kitchen:pot",
    InteractionPoint::new(|_, _| true, add_ingredient).with_input(Input::new(|_, _| 1, take_dish)),
)?;
```

- **Insert:** return what didn't fit, `None` if all fit, the offered stack on refusal. On `Transfer::Simulate`, a
  remainder of the same item is the unaccepted part, and a different item counts as the whole stack accepted
  (`getDistributableAmount`). On `Transfer::Commit`, a different item replaces what the arm holds.
- **Writes:** only on `Transfer::Commit`; read through `transfer.host()` in either mode.
- **Ids:** valid `namespace:path`, outside `create:` and `minecraft:`. Create's own points come first; an `acts_as`
  belt, depot, deployer, saw or blaze burner has none of Create's and may register its own.

---

## 9. Redstone Link participants (`create::api::links`)

For a block or controller that joins Create's Redstone Link networks (`LinkBehaviour`, `IRedstoneLinkable`,
`RedstoneLinkNetworkHandler`), with slot tuning, drawing and clipboard copies (`RedstoneLinkFrequencySlot`,
`LinkHandler`, `LinkRenderer`), as Create's own `create:redstone_link` and Linked Controller do. A registered state
is a transmitter with a signal supplier or a receiver with a tick-delivered callback when the signal changes.
Create tunes, draws, copies and persists its two frequency slots. Unlike in Java, a Linked Controller can bind to
an addon's link as well as Create's own.

See [Addon Redstone Links](addon-links.md) for the registration, callback and network rules. In short:
`register_link(r, block, &kind, LinkFn)` from `Hooks::register` on both sides, `LinkParticipant::transmitter(slots,
signal)` or `::receiver(slots, callback)`, `LinkSlots::new` for custom slots or `LinkSlots::redstone_link(facing)`
for thin plates, and `notify_signal_change` / `refresh` after the block entity changes what the state would answer.

---

## 10. Addon basin recipe types and basin processing (`create::api::basin`)

For an addon's own `BasinRecipe` type, for letting Create's mechanical press accept it over a basin, and for querying
or running loaded basin recipes from an addon machine. See [Addon basin recipe types](addon-basin.md) for the recipe
JSON, press selection and the query/apply table. Registration is `register_recipe_type(r, "mymod:fermenting")` or
`register_press_recipe_type(r, "mymod:compression_molding")` from `Hooks::register` on both sides, after which
`recipes`, `matching_recipes`, `recipe_matches` and `apply_recipe` read the same books Create's machines run.
If any registration for a type opts into the press, the type is accepted; this extends the built-in Java press,
which only accepts compacting and square crafting recipes over a basin. `contents(host, level, pos)` (taking
`&dyn ServerHost`) snapshots a loaded basin's non-empty input and output slots and tanks, its fluids as `FluidStack`s;
results waiting in a sideways basin's spout buffers aren't in it. `recipe_json` reads a loaded addon recipe's raw JSON
under its own type. `register_recipe_predicate` gives an addon recipe type one predicate (a second registration
replaces the first), asked wherever the type's recipes are found: by Create's press over a basin when it looks, applies
and restarts, and by `matching_recipes`, `recipe_matches` and `apply_recipe` whether asked for by the recipe's own type
or `create:compacting`. It is asked last, only about a recipe whose ingredients, heat and outputs fit.
Another mod's basin-like block under a mechanical press can read that press's cycle with
`press_state(host, level, pos)`, start one with `start_press_basin(host, level, pos)`
(`PressingBehaviour.start(Mode.BASIN)`) and clear its basin link with
`clear_press_basin(host, level, pos)` (`basinRemoved = true`), all with the press's position;
`PressState` gives `running`, `ticks`, `mode`, `finished`, `speed` and `tick_speed`, and
`PRESS_CYCLE` is the 240-tick cycle (processing at `120`). See
[Press cycles over addon basin-like blocks](addon-basin-press.md).

---

## 11. Spouting targets and dynamic item filling (`create::api::spouting`)

For a block or block entity two below a `create:spout` that takes the spout's fluid
(`BlockSpoutingBehaviour`), the path Create uses for cauldrons, farmland and mud. Register with
`register_block(id, Behaviour::new(fill))` or `register_block_entity(id, ...)` from
`Hooks::register` on both sides. Block and block entity ids may be in `minecraft:`, not in
`create:`. `register_basin_behaviour(id, Behaviour::new(fill))` adds an addon behaviour for
Create's own `create:basin`, under an id outside both `create:` and `minecraft:`. Basin behaviours
are asked in the order they were registered, so each answers `0` for a fluid or basin that isn't
its own.

See [Addon spouting](addon-spouting.md) for the callback contract: the callback runs with
`simulate = true` to start a cycle (any answer above `0`), then 15 ticks later with
`simulate = false` to commit and drain the answered amount capped to what is in the tank.

For items on belts and depots under a spout, `register_item_filling(id, callback)` adds callbacks
asked in registration order after Create's `create:filling` and sequenced assembly recipes pass
an item. `ItemFill` gives the full stack (components included), fluid id and whole `fluid_key`,
`available` and `spout`/`level`/`host`; `callback(..., simulate)` returns an
`ItemFillResult::new(drain, output)` with a one-item output. The first well-formed answer holds
the item, as it arrives whatever the spout is doing and for as long as the tank holds less than
`drain`, and starts the 20-tick cycle once it is locked under an idle spout with enough fluid. At
the commit tick the callbacks are asked in order again, the first to answer then with
`simulate = false`; nothing remembers which started the cycle, so a restart or a re-registered
`id` mid-cycle still fills the item. Results with `drain == 0`, another output count or air output
are ignored; a panic counts as `None`. Callbacks are server-only and read-only, and need a fluid
to be asked: an empty spout lets items only they can fill pass, unless `register_fillable_item`
says it can be filled. See [Dynamic item spouting](addon-spout-items.md).

From the release after `6.0.11-0.2.12`, `register_fillable_item(id, callback)` lets an empty spout
hold an addon's item until it has fluid (`FillingBySpout.canItemBeFilled`;
[details](addon-spout-items.md#holding-items-under-an-empty-spout)).

---

## 12. Display link targets and sources (`create::api::display`)

From the release after `6.0.11-0.2.4`. For an addon block that is a display link target
(`DisplayTarget`, `DisplayTarget.BY_BLOCK`) or source (`DisplaySource`, `DisplaySource.BY_BLOCK`),
called from `Hooks::register`. Register targets with
`register_target(block, DisplayTarget::new(stats, accept_text))` and sources with
`register_source(block, DisplaySource::new(id, label, provide_text))`; a block may have several
sources, each identified by its id in the link screen and saved data. `accept_text` receives a
`TargetText` context; `TargetQuery` and `SourceQuery` carry the link position. Call
`notify_source_changed(host, level, pos)` when a source block's displayed data changes.

A source can have a list of modes in the link's screen (`with_modes`, read from `SourceQuery::mode`), a label
(`with_label`) and a progress bar (`with_progress_bar`, `SourceQuery::progress_bar`), as Create's
`SingleLineDisplaySource` and `PercentOrProgressBarDisplaySource`.

From the release after `6.0.11-0.2.12` a target can share its lines between links (`TargetText::reserve`,
`is_reserved`), give the box a link item outlines (`with_bounds`) and name its lines (`with_line_name`).

See [Addon display links](addon-display.md) for the callback contracts, the default 100-tick
refresh, persistence and what is not exposed (other configuration widgets, custom flap layouts and
block-entity-type registration).

---

## 13. Filter matching (`create::api::filter`)

From the release after `6.0.11-0.2.4`. Use `create::api::filter` to compile and evaluate Create's
filters (`FilterItemStack`): list filters (`create:filter`), attribute filters (`create:attribute_filter`),
package filters (`create:package_filter`) and plain item stacks, in addon machines and menus.

`CompiledFilter::compile(host, stack)` compiles the filter once, to keep and reuse; `test` and
`test_exact(host, candidate, match_components)` test item stacks, and `test_fluid(host, fluid)` tests a
whole `FluidStack`, components included, so potions are told apart. `item(host)` gives the stack it was
compiled from, `to_nbt` and `from_nbt` save and restore a filter this port wrote, and `is_filter_item_id`, `is_filter_stack` and
`CompiledFilter::is_filter_item` check Create's filter items. No filter (an empty slot, a `None`) means
accept everything, as Create's empty filter does. Decide on the server: recipe and creative tab
attributes are always false on a client.

See [Addon filter matching](addon-filter.md) for the rules each filter type applies, fluids (deny lists
and potion bottles), keeping a filter in a block entity, and the read-only limits: editing filter
stacks and opening their menus are not exposed. The box a player puts a filter in is
[§24](#24-filter-slots-createapifilter_slot).

---

## 14. Schematic item requirements (`create::api::schematics`)

From the release after `6.0.11-0.2.4`. For an addon block whose price a schematicannon charges
(`ISpecialBlockItemRequirement`, `ItemRequirement`), register a callback with
`register_item_requirement(block, callback)` from `Hooks::register` on the server (or both
sides). The callback receives a `RequirementQuery` (host, block id, resolved block state and
properties, and the cell's block entity NBT when the schematic carries it) for each cell and
returns `Some(ItemRequirement)` (`None`, `Invalid`, `Items`, `Damage`) or `None` to keep Create's
own price for the block. Re-registering a block replaces its callback; malformed ids and blocks in
`create:` or `minecraft:` are refused.

See [Addon schematic item requirements](addon-schematics.md) for the checklist and per-shot
pricing rules and the limits: only block-item requirements are exposed; block-entity and entity
requirement registries and schematic state filters are not.

From the release after `6.0.11-0.2.11`, `register_schematic_item(item, empty, repeat)` makes an
addon's item a schematic that Create's table, cannon and placement tools take, and that may print its
schematic [several times over](addon-schematics.md#schematic-items-that-repeat). Java has no such
registration: it is a deliberate step beyond Create.

For connected deployers, [`create::api::contraptions`](#19-item-use-actors-and-deployer-filters-on-moving-structures-createapicontraptions)
adds the moving-item use hook, actor list and deployer filter writes a port uses to bulk-apply an
item to them, not a clone tool.

---

## 15. Settings widgets (`create::api::settings`)

For an addon block with an integer scroll-value setting (`ScrollValueBehaviour`), as Create's gauge, ejector or
motor settings: register it with `register_scroll_value(r, block, &kind, ScrollValueSpec::new(label, min, max,
default, step))` from `Hooks::register` on both sides, after declaring the block and its block entity type `kind`,
which must list the block (the value lives in that block entity). The spec adds a milestone interval, wrench
requirement, value-box placement (`ValueBoxPlacement::centred()` with a south offset, scale and side predicate),
formatter, activity predicate, change and short-click callbacks and clipboard key; `get_value` and `set_value` read
and write the clamped, step-snapped value stored in the block entity's data under `DATA_KEY` (`"ScrollValue"`).
Create draws and hit-tests the value box, shows its hover tip and numeric value text, opens a one-row board on hold,
plays the feedback sound on a change and copies and pastes the value itself (`{Value, Row: 0}`) under
`clipboard_key`. The server refuses picks, short clicks and pastes on an inactive box and works out a short click's
wrench from the player's hand. Clients see the value Create sends them; any other data an activity or side predicate
reads must be synced by the addon's own update tag ([§3](#syncing-update-tags-synced_keys)). Registration validates
the id, reserved namespace, roles of the block and its type both ways (`ActsAsCreate`, `ConflictingRole`), range,
step, default grid, milestone, placement and board size (`MAX_BOARD_COLUMNS`, 256). See [Settings
widgets](addon-settings.md) for the callback contexts, clamping and board rules, client/server interaction and
limits (none on a Redstone Link, no arbitrary
`ValueBoxTransform` or custom value-box contents).
A kinetic part may have a setting too: `ScrollValueSpec::kinetic` is the creative motor's speed setting, and
`value_in` reads the value in the part's `PartFn` ([a setting on a kinetic
part](addon-settings.md#a-setting-on-a-kinetic-part)). From the release after `6.0.11-0.2.11`,
`ScrollValueSpec::options` is a pick from a list on a board of icons ([a pick from a
list](addon-settings.md#a-pick-from-a-list)). From the release after `6.0.11-0.2.13`, a block may have [several
settings](addon-settings.md#several-settings-on-one-block), each kept under its own `with_data_key`, and so may a
[hinge](addon-settings.md#settings-on-a-hinge).
A printed schematic keeps the values, as with Create's own blocks.

---

## 16. Mounted menus for addon containers (`create::api::mounted_menus`)

An addon block registered with `contraptions::register_simple_storage` opens Create's generic
mounted menu for 1 to 6 full rows of 9 slots.
Use `mounted_menus::register_mounted_menu(r, block, MenuSpec::new("mymod:crate_menu"))` in
`Hooks::register` on both sides, beside the storage registration, to open a content mod menu type
declared in `data/<namespace>/sunrise/menu/<name>.json` instead for any slot count: Create opens
it, backs its first slots with the clicked block's carried storage, keeps it open while the
structure exists and the player is within 8 blocks, resyncs it when the stacks change and plays the spec's opening and
closing sounds. `MenuSpec::with_title`, `extra`, `data`, `opening_sound` and `closing_sound`
customize the opening; leaving `title` unset uses Create's "Moving <block>" translation, and the
default opening sound is a barrel opening with no closing sound. Registration validates the block,
menu and sound ids and replaces an earlier registration for the same block. See
[Mounted menus for addon containers](addon-mounted-menus.md) for the menu type declaration,
backing slots, the built-in menu precedence and limits.

---

## 17. What comes next

The planned order of the next API areas, and progress on each, is kept on
[issue #814](https://github.com/OlaHulleberg/create-sunrise/issues/814). `create::api` grows only for what a ported
addon needs, one area at a time.

**Not needed in `create::api`:**
- **Items:** Create's funnels, chutes and belts already interact with other mods through Sunrise's
  `ITEMS` capability; mechanical arms reach addon blocks through `register_point` (§8), and a belt that ends at one
  through `register_belt_input` (§23).
- **Fluids:** Create's pumps and pipes already reach other mods' `FLUIDS` handlers.

---

## 18. Mechanical crafting that keeps a source's data (`copy_from`)

From `6.0.11-0.2.4`. Data only, no Rust: a `create:mechanical_crafting` recipe may name one symbol of its pattern
in `copy_from`; the stack in that cell lends its components to the result, as Create: Jetpack's
`CopyComponentsMechanicalCraftingRecipe` does for a backtank's air and enchantments.

```json
{
  "type": "create:mechanical_crafting",
  "accept_mirrored": true,
  "pattern": [" PSP ", "PYXYP", "PCECP", " C C "],
  "key": { "X": "create:copper_backtank", "E": "minecraft:elytra", "...": "..." },
  "result": { "id": "create_jetpack:jetpack", "count": 1 },
  "copy_from": "X"
}
```

- **The field:** one symbol other than a space, in `key`, in `pattern` exactly once, and a result of one item.
  Anything else is logged at load and reload (`[create] mechanical crafting recipe <id>: ...`, in Create's debug log
  when `CREATE_DEBUG_LOG` is set) and the recipe is left out; without the field the recipe is as before.
- **Which cell:** the symbol's own cell, through the way round the grid fits (as written, or mirrored when
  `accept_mirrored`). When the grid fits both ways round and the two cells hold different stacks, it makes nothing
  and the crafters throw their items out: no other cell is taken in its place.
- **What is copied:** each component the source stack holds of its own (its patch: a name, enchantments, custom data,
  damage...) replaces the result's of the same key, whole: two `minecraft:custom_data` compounds are not merged. The
  result keeps its item, its count and every component only it has. What the source removed from its item's
  defaults leaves the result's alone. The source item's defaults are deliberately not copied: a backtank's include
  `item_model`, `item_name` and `equippable`, which would draw the jetpack as a backtank, name it "Copper Backtank"
  and equip it as armour, while the air and Capacity Jetpack reads are the tank's own.
- **A result the game refuses** (a durable item made to stack, a bad stack size...) is not made: the crafters throw
  their items out as they were.
- **Ordinary crafting first:** as Create does, a grid of up to 3 × 3 that a crafting recipe takes makes that recipe's
  result; `copy_from` applies only to the mechanical crafting recipe.

---

## 19. Item use, actors and deployer filters on moving structures (`create::api::contraptions`)

For a port that acts on a moving structure when a player clicks with an item (such as applying
a pattern schematic to connected deployers), in `Hooks::register` on both sides:

```rust
use create::api::contraptions::{self as moving, ContraptionUse};

fn use_pattern(host: &mut dyn ServerHost, q: &ContraptionUse<'_>) -> bool {
    if q.player.entity().is_shift_key_down(host) != Some(true) {
        return false;
    }
    let Some(actors) = moving::actors(host, q.contraption) else {
        return false;
    };
    let connected = connected_deployers(host, q, &actors);
    moving::set_deployer_filters(host, q.contraption, &connected, Some(q.stack)).is_some()
}

moving::register_contraption_use(r, "example:pattern_schematic", use_pattern).unwrap();
```

`register_contraption_use(r, item, callback)` registers a `ContraptionUseFn` for an item id
outside `create:` and `minecraft:`; re-registering the item replaces its callback, and a
panicking callback is dropped until the game restarts or the item is registered again. Register
on the client too: it only sends clicks on blocks with no use of their own (stone, a drill) for
an item it knows. On a player's click on any block of a moving structure (anchored, cart or
train carriage), after Create's reach and spectator checks and before seats, train conductors
and controls, addon interactions, Create block uses and mounted menus, Create calls the callback
for the item in the main hand (the off hand is never asked) with a `ContraptionUse`: level, player, hand, the held `stack` (components included), the clicked block's `state` and `local`
offset, and a `ContraptionRef` for the two reads/writes below.
Return `true` to consume the click and swing the hand; `false` lets the click continue as if
unregistered. An empty hand does not trigger it, and nothing is consumed or changed in the
hand. A `ContraptionRef` is valid only during the callback that handed it out; a copy kept
after it names no structure (`actors` and `set_deployer_filters` return `None`).

`actors(host, contraption) -> Option<Vec<ContraptionActor>>` lists the structure's actors in its
order, each with `local` and `state`: drills, saws, harvesters, ploughs, rollers, deployers,
redstone contacts, portable storage and fluid interfaces, lit campfires, bells, and addon blocks
that act as one of these or are registered with `register_movement_behaviour`. Java's
`Contraption.getActors` lists more, such as seats, controls and funnels. It returns `None` when the structure is gone, outside the callback, or inside Create's own writes.
`ContraptionActor` has `local: [i32; 3]` and `state: BlockState`.

`set_deployer_filters(host, contraption, locals, filter) -> Option<usize>` batch-sets the filter slot
of every carried deployer actor at an offset in `locals`: `Some(stack)` sets it to that item
and its components (not consuming or changing the hand), `None` or an empty stack clears it; other
offsets and blocks are ignored, and `Some(n)` is how many offsets named a carried deployer. `None`
means nothing was changed: the stack can't be saved, the structure is gone, or the call came
outside the callback or inside Create's own writes. It writes the deployer's carried `Filter`
block-entity data and the filter its movement reads while riding (what an empty hand takes
from moving storage must pass it, and a held item that doesn't goes back into the storage, or
drops, after its next use); when the structure lands the standing deployer gets the filter in its
block data and filter slot, with `FilterShown` for its renderer. `FilterAmount` and `UpTo` stay as
they were. The structure's save is marked and clients told once per batch.

Not exposed: a moving deployer's repeating print, the schematicannon and schematic table internals,
the clone tool and quill upload handler, and a connected-deployer
search (done by the addon over `actors`). See
[Addon blocks on contraptions](addon-contraptions.md#item-use-actors-and-deployer-filters) for
the contracts, persistence and full limits.

---

## 20. Mounted fluids and portable fluid interfaces (`create::api::trains::fluids`)

`trains::fluids::register_mounted_fluid(r, block, options)` registers a plain addon block with
a `FLUIDS` capability (`Registrar::block_fluids`, `ModFluidTanks`) as mounted fluid storage on
contraptions, carts and trains. The block may be any addon block not acting as one of Create's;
it does not call `blocks::acts_as`. `MountedFluidOptions` carries an optional filter, asked
through `Role::FluidFilter` before mounted fluid enters a carried tank through a pump or fluid
interface (`FluidFilterFn`; a panic drops it until restart or re-registration, while what the
tank holds can still be drained and lands), and an optional storage kind (`with_kind`, such as
`mymod:fuel`). With no kind, the tanks join Create's mounted fluid storage
(`DEFAULT_KIND`): Create's `create:portable_fluid_interface`, pumps, smart observers and train
fluid conditions see them alongside Create's fluid tanks. With a kind, only fluid interfaces
registered for that kind reach them; Create's fluid interface and train fluid reads do not. A
`MountedFluidOptions::with_filter` callback is asked only for fluids without components;
fluids carrying components are refused before the filter, as a standing mod tank's `FLUIDS`
handler refuses them.

When the block rides, its capability's tanks are snapshotted into the structure's mounted
storage (capacity, fluid, amount) while the block entity's own `fluids` list stays in its
carried data. Transfers through a reached interface update only the `Amount` and `Fluid`
entries that changed, and shown block-entity data carries the current list to clients. On
landing or a refused removal the block entity's saved data is written back with `replace_data`
instead of inserting through the capability, so a fluid whose mod is gone, a componentless
potion, an unreadable or component-carrying value, an output-only tank, and amounts above a
lowered capacity survive unchanged. Tanks whose contents the engine cannot map are opaque:
interfaces do not reach, fill or drain them. Output-only tanks keep their fluid with reported
capacity zero (refusing fills), and over-capacity amounts are not clamped. The block's standing
`FLUIDS` handler remains what decides standing pipes, pumps and buckets; the filter is for
mounted transfers.

`trains::fluids::register_fluid_interface(r, block, options)` registers a block already acting
as Create's `create:portable_fluid_interface` with
`blocks::acts_as(r, block, &kind, "create:portable_fluid_interface")?`. Its
`FluidInterfaceOptions::with_kind` selects the storage kind it reaches; with no kind it reaches
Create's fluid tanks and default-kind registered storage. While connected, its `FLUIDS`
handler, pumps, pipes, observers and comparator see only the reached tanks; disconnected it
reports Create's one-tank-of-capacity-zero handler. It pairs only with the same registered
block id (Create's interface and other registered interfaces do not pair with it; plain
unregistered aliases keep the port's existing pairing) and otherwise behaves as Create's
interface: facing, stalling a contraption, slow-carriage connection without stalling a train
(speed `<= 0.25` blocks/tick), redstone disconnect, comparator and alias validation.

Registration refuses malformed ids and kinds (`InvalidId`, `InvalidKind`), the `create:` and
`minecraft:` namespaces (`ReservedNamespace`, `ReservedKind`), an interface block not acting
as Create's fluid interface (`NotPortableFluidInterface`), mounted storage that acts as one of
Create's blocks (`ActsAsCreate`), and a block already registered as the other role
(`ConflictingRole`). Registering a block again replaces its options (and an interface keeps its
pairing identity).

See [Mounted fluids and portable fluid interfaces](addon-mounted-fluids.md) for the example,
persistence, validation and limits (no standing validity filter, no custom renderer, one role
per block). A train burns fluid from these tanks where an addon
[registers it as fuel](addon-train-fuel.md).

---

## 21. Hinges (`create::api::contraptions::hinge`)

`hinge::register(r, block, &kind)` lets an addon block outside `create:` and `minecraft:` hold
a mechanical bearing's structure, called on both sides after declaring its block entity type.
It refuses malformed or reserved ids, blocks acting as Create's and other addon roles its block
entity can't share (`RegisterError`). A kinetic part (`kinetics::register_part`) on the same
block and type is allowed, in either order.

On the server, `assemble(host, level, pos, facing)` gathers the structure in front of the block
on `facing` as `MechanicalBearingBlockEntity.assemble` does. It returns Create's refusal as
`AssembleError::Refused(AssemblyRefused)` and writes `LastException`. `turn_to(host, level,
pos, angle, rpm)` turns it the short way toward `angle` at `rpm` and stops there: clients are
told once per target and interpolate the turn themselves, and an actor stall holds it.
`disassemble` puts it back into the world at the nearest quarter turn. `state` reads
`HingeState { assembled, angle, stalled }`. Create saves the structure under the block entity's
`HingeContraption`, and lands it when the block goes. A block entity with
its own update tag puts `hinge::synced_keys` in it. From the release after `6.0.11-0.2.13`,
`hinge::client::angle(data, draw)` gives its own drawing the angle the structure is drawn at, for a
top that turns with it. See [Addon hinges](addon-hinge.md) for the
example, the errors, turning, persistence and limits.

---

## 22. Recipe types and recipes for Create's saw and deployer (`create::api::recipes`)

`recipes::register_recipe_type(r, "mymod:magnetizing", RecipeLimits::new(1, 4).with_duration())`
registers an addon machine's processing recipe type from `Hooks::register` on both sides. Create
registers its type and raw JSON serializer, reads its files as Create's `ProcessingRecipe`s
(item and fluid ingredients and results, optional `processing_time` and `heat_requirement`, own
fields in `ProcessingRecipe::json`) and leaves out files over `RecipeLimits`, with an unknown
item or fluid, a chance not above 0 or an unknown heat. `recipes` lists a type's loaded
recipes, `find` finds the first whose one item ingredient takes a stack, and `roll` rolls its
results.

`recipes::register_conversion(id, source_type, convert)` runs `convert` for every recipe of
`source_type` each time data loads, joining what it answers as `Converted::Cutting` or
`Converted::Deploying` to Create's saw and deployer after their own recipes. Made recipes keep
the source recipe's id, and so its `_manual_only` exclusion, and keep result components.
`recipes::register_deployer_search(id, search)` is the deployer's
`DeployerRecipeSearchEvent`, asked in registration order after Create's own recipe; only a
recipe above the priority found so far is taken, and `DeployerAnswer::Cancel` ends the search.
See [Addon recipe types and recipes for Create's saw and deployer](addon-recipes.md) for the
JSON, callbacks, priorities and limits.

## 23. Belts feeding a block (`create::api::belt_input`)

`belt_input::register_belt_input("mymod:table", BeltInput::new())` from `Hooks::register` has belts, tunnels and Create's
machines put items into the block (`DirectBeltInputBehaviour`), through its `ITEMS` capability or a callback
(`with_insertion`). `only_insert_when` limits the sides, and `allowing_belt_funnels` has funnels on top become belt
funnels, which `considered_occupied_when` holds back. An addon machine hands its own items on with `accepts`, `insert`
and `export_to_belt_funnel`. See [Belts feeding an addon's block](addon-belt-input.md).

---

## 24. Filter slots (`create::api::filter_slot`)

`filter_slot::register_filter_slot(r, "mymod:hopper", &kind, FilterSlotSpec::new(ValueBoxPlacement::centred()))` from
`Hooks::register` on both sides gives a block the value box that takes a filter or a plain item (`FilteringBehaviour`),
kept in its block entity of type `kind`. Create draws it, takes its clicks and pastes, prints it and drops its filter
item. The machine asks `test`, `test_fluid` and `amount`. The spec adds a label, a predicate, an activity predicate, the
amount board and a change callback. A block entity with an update tag of its own puts `synced_keys` in it. See [Filter
slots](addon-filter-slot.md) for clicks, saved data, syncing and limits.

## 25. Item attributes (`create::api::attributes`)

From the release after `6.0.11-0.2.12`, `attributes::register_attribute("mymod:has_filling", AttributeType)` from
`Hooks::register` on both sides adds an attribute to Create's attribute filter (`ItemAttributeType`): a flag a stack has
or not, or one with a value. The filter's screen offers it after Create's own, and every attribute filter tests it. See
[Item attributes](addon-item-attributes.md).

## 26. Threshold switch readings (`create::api::threshold`)

From the release after `6.0.11-0.2.12`, `threshold::register_observable("mymod:battery", read, format)` from
`Hooks::register` on both sides gives a threshold switch a value of a block's own to compare, as a battery's charge
(`ThresholdSwitchObservable`). See [Threshold switch readings](addon-threshold.md).

## 27. Placement helpers (`create::api::placement`)

From the release after `6.0.11-0.2.12`,
`placement::register_placement_helper("mymod:rod", PlacementHelper::new(item, state, offset))` from `Hooks::register`
has Create show the ghost and the arrow for a held block (`PlacementHelpers.register`), and
`placement::use_helper(host, "mymod:rod", click)` in the block's `use_item_on` places it there. See [Placement
helpers](addon-placement.md).
