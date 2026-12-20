# Railway track materials (`create::api::trains::track`)

Use `create::api::trains::track` to make an addon block a standard-gauge track material: its blocks act as Create's
`create:track` when placed and joined, its item lays, picks and joins track, and each curve remembers the material of
the stack that laid it (`TrackMaterial`). Create's own track is the material `create:andesite`.

| Item | What it is | Create anchor |
|---|---|---|
| `register_material(r, id, kind, Material)` | Registers material `id` (`mymod:copper`) for block item type `kind`; `Result<(), RegisterError>` | `TrackMaterial`, `ITrackBlock.getTrackMaterial` |
| `Material::new(block, item)` | The material's track block and its placing/refunding item | `TrackMaterial.trackBlock`, `trackItem` |
| `material_at(host, level, pos)` | The material id of the loaded block at `pos` (`Some("create:andesite")` for Create's own track); server thread only | `TrackBlock.getMaterial` |
| `RegisterError` | `InvalidId`, `ReservedNamespace`, `Duplicate`, `UnknownBlock`, `UnknownItem`, `IncompatibleState` | |

## Registration

Call `register_material` once at registration, on both sides, after declaring the block, its item and its block entity
type. A material's block must declare Create's track properties (`shape`, `turn`, `waterlogged`) with every value
Create's track takes; its item must place that block.

```rust
use create::api::trains::track::{Material, register_material};

// Inside Hooks::register, on both sides, after declaring the block and item:
let kind = r
    .block_entity_type("mymod:copper_track")
    .blocks(&["mymod:copper_track"])
    .build();
register_material(
    r,
    "mymod:copper",
    &kind,
    Material::new("mymod:copper_track", "mymod:copper_track"),
)?;
```

The block's states are mapped to `create:track`'s states where their shared properties (`shape`, `turn`,
`waterlogged`) agree; other properties are kept on the addon block and its states read as Create's state with the same
shape, turn and waterlogging. The block's `kind` receives the track's curves and bound portal (`TrackEntity`), and the
addon's item receives Create's track-item behaviour. Several material blocks may share one block entity type; Create's
parts are attached once.

Refused synchronously:

- `InvalidId`: the material id, block id or item id is not a `namespace:path` id.
- `ReservedNamespace`: any of them is in `create:` or `minecraft:`.
- `Duplicate`: the material id, block id or item id is registered already, or the block or its block entity type has
  another Create role. The first registration stands. Conflicts are refused both ways: a track material block or type
  cannot be an `acts_as` block, a kinetic part or forwarder, a Redstone Link, a belt processor, a spout target, a rope
  pulley or its parts, a pole, a bracket, an edge point or a bogey, and those registrations refuse track material
  blocks and types in turn.

The rest is checked when a world opens, because only then are the game's registries and block states known:

- `UnknownBlock`: the material's block is not in the game.
- `UnknownItem`: the material's item is not in the game.
- `IncompatibleState`: the item does not place the block, Create's blocks are not in this game, or the block's states
  do not map one-to-one to Create's track states (a missing property or value, or an extra state Create's track
  cannot take).

A material that fails these checks is inactive in that world: its block is not treated as track (placement, joining,
curve shape and traversal, plough/drill protection and girder placement all ignore it), its curves are not traversed,
and its item places and joins nothing. Create's opt-in diagnostic log (`CREATE_DEBUG_LOG`) says why once for each
material and reason. Stock track and Create's track item are never substituted for it.

## Placement and curves

A track material's block behaves as Create's track for straight and curved placement, joining, picking, junctions and
waterlogging. A new straight run is laid on the held material's block with the properties shared with the endpoint
state (`shape`, `turn`, `waterlogged`); a block already holding track stays as it is, except where the same block is
crossed by the new line (`TrackBlock.overlay`). A curve laid from a stack of material `M` belongs to `M` as one
logical material: its primary copy and the reversed copy at the other end both save and draw `M`, whichever end is
picked up or wrenched, and `M`'s item is charged for it, dropped when its track goes, and refunded when it is taken up.
Neither endpoint's block decides the curve's material; existing stock and addon endpoints stay their own blocks when a
mixed-material curve joins them.

- **Costs:** preview and placement pay the held material item; a creative join charges nothing. A schematic charges
  the track's own item for its own curves and each registered other material's item for a curve of that material;
  curves of an unknown material add nothing. Girders stay `create:metal_girder`.
- **Legacy curves:** a saved curve with no `Material` (or a blank one) reads as stock `create:andesite`. New saves
  always write `Material` at both ends of a curve (`Connections`).
- **Unknown material ids:** a curve whose material id is not registered (its mod was removed, or the id is unknown)
  keeps its id through saves and reloads. It is never treated as, drawn as, or refunded with stock or another
  material: it is left out of the track graph so trains cannot cross it, draws no Create track pieces, and drops and
  refunds no track item (a girder curve still drops its metal girders). If its material is registered again, the curve
  is traversed again.
- **Turning and picking:** picking a curve keeps the curve point; a curve of another material shows no Create track
  model between its endpoint blocks, though girder beams still draw. The addon block's own model is drawn at its
  blocks. Procedural models for addon-material curves are not offered yet (`API_GAPS.md`).

`material_at(host, level, pos)` reads the loaded block at `pos`: `Some("create:andesite")` for Create's own track,
the registered active material id for an addon material block that is active, and `None` for any other block,
inactive material or unloaded position. It answers by the block there, not by every curve crossing the cell. It is a
server-thread call and returns `None` when no world is open.

## Limits

This slice covers standard-gauge materials only. Gauge-specific routing and bogey physical compatibility, switch
controllers, universal adapters, monorail and altered collision or curve geometry are left to later rounds; layout
and joining here do not check a bogey's compatibility. An addon's own block model, sounds, drops and crafting are its
own.
