# Mounted fluids and portable fluid interfaces (`create::api::trains::fluids`)

Lets an addon block with a `FLUIDS` capability (`Registrar::block_fluids`) ride contraptions,
carts and trains with its fluid, and gives an addon portable fluid interface Create's docking
behaviour. By default registered storage joins Create's mounted fluid storage, which Create's
own portable fluid interface, pumps, observers and train fluid reads see. A storage kind of its
own keeps it apart, reached only by interfaces registered for that kind.

```rust
use create::api::blocks;
use create::api::trains::fluids::{self, FluidInterfaceOptions, MountedFluidOptions};
use mod_api::{FluidIdentity, FluidStack, Host, ModFluidTanks};

fn accepts_lava(host: &dyn Host, fluid: &FluidStack) -> bool {
    matches!(&fluid.fluid, FluidIdentity::Resolved(key)
        if host.fluid_key("minecraft:lava") == Some(*key))
}

// In Hooks::register, on both sides (or the server):
let tank_key = r.block_key("example:fuel_tank");
let _tank_kind = r
    .block_entity_type("example:fuel_tank")
    .blocks(&["example:fuel_tank"])
    .build();
let mut tanks = ModFluidTanks::default();
tanks.tanks.push(8_000);
tanks.faces = std::array::from_fn(|_| vec![0]);
tanks.inputs.push(0);
tanks.outputs.push(0);
r.block_fluids(&tank_key, tanks);
fluids::register_mounted_fluid(
    r,
    "example:fuel_tank",
    MountedFluidOptions::new()
        .with_filter(accepts_lava)
        .with_kind("example:fuel"),
)?;

let iface_kind = r
    .block_entity_type("example:docking_port")
    .blocks(&["example:docking_port"])
    .build();
blocks::acts_as(
    r,
    "example:docking_port",
    &iface_kind,
    "create:portable_fluid_interface",
)?;
fluids::register_fluid_interface(
    r,
    "example:docking_port",
    FluidInterfaceOptions::new().with_kind("example:fuel"),
)?;
```

## Mounted fluid storage

`fluids::register_mounted_fluid(r, block, options)` registers any addon block that already has
a `FLUIDS` capability from `Registrar::block_fluids` (`ModFluidTanks`): its block entity saves
its tanks in its `fluids` list and the game reads that list into the block's capability. Do not
register the block with `blocks::acts_as`; a block acting as one of Create's is refused
(`ActsAsCreate`), and one registered as a fluid interface is refused (`ConflictingRole`).
Malformed ids (`InvalidId`) and ids in `create:` or `minecraft:` (`ReservedNamespace`) are
refused, as are malformed and reserved kinds. Registering the same block again replaces its
options.

`MountedFluidOptions` has two optional parts:

- `with_filter(accepts)` (`FluidFilterFn`) asks whether a component-free fluid may enter the
  block's carried tanks through a pump or portable fluid interface. A `false` answer refuses
  that fluid and the next reached tank is tried. Fluids with components are refused before the
  filter is asked, just as a standing mod tank's own `FLUIDS` handler refuses them. The filter
  runs on the server through `Role::FluidFilter`; a panic drops this registration until the
  game restarts or the block is registered again, leaving the tank unable to accept more fluid
  while what it holds can still be drained and lands with it. With no filter any
  component-free fluid is accepted.
- `with_kind(kind)` keeps the block's tanks in a storage kind of its own (`example:fuel`):
  only a fluid interface registered for that kind reaches them. With no kind the tanks join
  Create's mounted fluid storage (`DEFAULT_KIND`): Create's `create:portable_fluid_interface`,
  pumps, smart observers, comparators and train fluid conditions see them alongside Create's
  fluid tanks. A custom kind is not seen by Create's own fluid interface or train fluid reads.
  Either way, Create's own fluid tanks are outside a custom kind.

When a structure containing the block assembles, each tank in its `FLUIDS` capability is
snapshotted with its capacity, fluid and amount into the structure's mounted storage. The block
entity's saved `fluids` list stays in the carried block-entity data. While it rides:

- A reaching interface, pipe, pump, observer or comparator sees the live carried tanks of its
  kind. A fill asks the filter of each tank with room that holds no other fluid; a tank takes one fluid at a time and fills only up
  to its capacity, and a reached tank's contents can always be drained.
- Each transfer updates only the saved `fluids` entries whose `Amount` or `Fluid` changed;
  other entries and their other keys stay untouched. Shown block-entity data carries the
  current `fluids` list, so clients see the changed amount or fluid.
- A tank whose contents the engine cannot map to a fluid (a fluid whose mod is gone, a
  componentless potion, a fluid carrying components or another unreadable value) stays in the
  saved `fluids` data and is opaque to interfaces: it is not reached, filled or drained, and
  lands as saved. An output-only tank keeps its saved fluid with the capacity its capability
  reports (zero refuses fills); amounts above the current capacity or a capacity lowered while
  riding are kept, not clamped, and land as saved.
- When the block lands, or a refused removal leaves it standing, its carried block-entity data
  (including the updated `fluids` list) is written back with `replace_data`. The carried tanks
  are not inserted through the block's capability, so what the capability cannot map or fit is
  not lost and no second copy of `fluids` is written.

Its own standing `FLUIDS` handler remains what decides pipes, pumps and buckets beside a block
in the world (the optional filter is for mounted transfers; `API_GAPS.md` records that
`Registrar::block_fluids` has no per-block standing validity callback). A block whose
capability reports no tanks carries no mounted entry. If the block is gone when the structure
lands, its saved data drops as other carried block entities' data does.

## Portable fluid interfaces

`fluids::register_fluid_interface(r, block, options)` registers a block already made an alias
of Create's `create:portable_fluid_interface` with
`blocks::acts_as(r, block, &kind, "create:portable_fluid_interface")?`. Call `acts_as` first. A
block not acting as Create's fluid interface is refused (`NotPortableFluidInterface`), a block
registered as mounted fluid storage is refused (`ConflictingRole`), and malformed or reserved
ids and kinds are refused. Registering the same interface again replaces its kind while
keeping its pairing identity.

`FluidInterfaceOptions::with_kind(kind)` makes the interface reach only mounted storage of
that kind (`example:fuel`). With no kind it reaches Create's mounted fluid tanks and
default-kind registered storage (`DEFAULT_KIND`), never a custom kind. While connected its
`FLUIDS` handler, pump/pipe fills and drains, smart observer and threshold-switch readings, and
comparator see only the reached tanks; a structure with no reached tanks reports zero tanks,
like an empty handler, and a disconnected interface reports Create's one-tank-of-capacity-zero
handler.

The block otherwise behaves as Create's portable fluid interface does: its states declare
Create's `facing` property (the alias validation applies), it faces and connects as Create's
does, stalls a contraption when it meets a stationary interface, rides slow carriages (speed
`<= 0.25` blocks/tick) without stalling a train, disconnects on redstone power and has Create's
comparator (15 while connected). Pipes, pumps and observers use its `FLUIDS` capability, and
moved `fluids` updates reach clients.

- **Pairs only with its own block id.** A moving interface meets a stationary one only when
  both are the same registered interface block id. Create's `create:portable_fluid_interface`
  and another registered fluid interface do not pair with it, and it does not pair with them,
  for anchored contraptions, carts and trains alike. The block id decides
  this, so it holds after a reload. Plain blocks acting as
  `create:portable_fluid_interface` without a registration keep the port's existing pairing
  with Create's interface and one another.
- **Carriages use Create's carriage rule.** While a train is running faster than `0.25`
  blocks/tick its moving interfaces do not look for a stationary one; a connection never
  stalls the train.

## Limits

- The kind is saved with a structure. If an update of your addon changes a block's kind, what already rides keeps the old
  one until it is taken apart.
- A block also registered with `register_simple_storage` carries its fluid safely, but no interface reaches it.
- While riding, a tank that is input-only when it stands can be drained through an interface.
- Only blocks holding their fluid in the `FLUIDS` capability declared with
  `Registrar::block_fluids` and saved under `fluids` are supported. A block with another fluid
  capability or a multiblock controller whose fluid is not in that capability is not
  snapshotted.
- The filter is asked only for fluids entering carried tanks through reaching interfaces and
  pumps. It does not replace the standing `FLUIDS` handler's own validity logic; that handler
  decides buckets, pipes and pumps on a standing block.
- The interface is an `acts_as` alias, not a new block-entity class: it uses the port's
  interface renderer and block-entity parts. Custom interface renderers are not part of this
  API.
- One block id has one of the two roles; a block cannot be both mounted storage and a portable
  fluid interface.
- This API moves, saves and exposes carried fluids. It adds no fuel consumption to a running
  train: deciding what burns and draining it while a train moves remains the addon's own
  railway logic.
