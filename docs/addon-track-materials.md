# Railway track materials (`create::api::trains::track`)

Use `create::api::trains::track` to make an addon block a track material: its blocks act as Create's
`create:track` when placed and joined, its item lays, picks and joins track, and each curve remembers the material of
the stack that laid it (`TrackMaterial`). Create's own track is the material `create:andesite`.

| Item | What it is | Create anchor |
|---|---|---|
| `register_material(r, id, kind, Material)` | Registers material `id` (`mymod:copper`) for block item type `kind`; `Result<(), RegisterError>` | `TrackMaterial`, `ITrackBlock.getTrackMaterial` |
| `Material::new(block, item)` | The material's track block and its placing/refunding item | `TrackMaterial.trackBlock`, `trackItem` |
| `Material::with_curve_models(tie, left_rail, right_rail)` (or the `tie`, `left_rail`, `right_rail` fields) | Optional blocks drawn for a curve's sleepers and rails | `TrackMaterial`'s `TrackModelHolder` (`tie`, `segment_left`, `segment_right`) |
| `Material::with_track_type(id)` (or the `track_type` field) | The type of its track (`mymod:narrow`), which bogeys name to run on it; `create:standard` by default | `TrackMaterial.trackType`, `TrackType` |
| `STANDARD_TRACK_TYPE` | `"create:standard"`, the type of Create's own track | `TrackType.STANDARD` |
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
    Material::new("mymod:copper_track", "mymod:copper_track").with_curve_models(
        "mymod:copper_tie",
        "mymod:copper_rail_left",
        "mymod:copper_rail_right",
    ),
)?;
```

The block's states are mapped to `create:track`'s states where their shared properties (`shape`, `turn`,
`waterlogged`) agree; other properties are kept on the addon block and its states read as Create's state with the same
shape, turn and waterlogging. The block's `kind` receives the track's curves and bound portal (`TrackEntity`), and the
addon's item receives Create's track-item behaviour. Several material blocks may share one block entity type; Create's
parts are attached once.

Refused synchronously:

- `InvalidId`: the material id, block id, item id or track type, or a curve model block id, is not a `namespace:path`
  id, or
  the material id is longer than 1024 bytes, the longest a curve keeps.
- `ReservedNamespace`: the material id, block id, item id or a track type other than `create:standard` is in `create:`
  or `minecraft:`. Curve model blocks may
  be any block, the game's and Create's included.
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
curve shape, plough/drill protection and girder placement all ignore it) and its item places and joins nothing; stock
track is never laid in its place. Its curves keep its id and work as Create's own track, as any curve of an unknown
material does (below). Create's opt-in diagnostic log (`CREATE_DEBUG_LOG`) says why once for each material and reason.
The checks run as the server's world opens (`world_opened`) and again as a client loads its level.

The same checks look up an active material's curve model blocks. They are resolved when a world opens, not requested at
registration, so naming a block from an addon that is not installed is safe. A named block that is not in the game, or
is air, draws Create's own piece in its place, with one line in the diagnostic log; the material stays active. Any
other block is drawn by its default state's block model, so the three blocks need an ordinary, non-empty block model:
the mod API does not say when a model is empty, so a barrier or structure void draws nothing and a block drawn by its
own renderer or as a fluid (a chest, water) leaves that piece out.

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
  the track's own item for its own curves and one of the other material's item for each curve of another material
  (`create:track` for a curve whose material is unknown or inactive, as andesite). Girders stay
  `create:metal_girder`. A printed addon track keeps its curves, turned and mirrored with the print, at either end.
- **Legacy curves:** a saved curve with no `Material` (or a blank one) reads as stock `create:andesite`. New saves
  always write `Material` at both ends of a curve (`Connections`).
- **Malformed material ids:** a saved `Material` that is not a `namespace:path` id (`ResourceLocation`'s characters,
  with a namespace of its own) or is longer than 1024 bytes reads as stock `create:andesite` and is saved as that,
  as Create reads it as andesite.
- **Unknown or inactive material ids:** a curve whose material id is not registered (its mod was removed) or is
  registered but inactive in this game works as Create's own track, as Create's `TrackMaterial.deserialize` falls back
  to andesite: trains cross it, Create's tie and rails draw it, and it drops, refunds and is charged in `create:track`.
  Unlike Create, the port keeps the curve's own id through saves and reloads at both ends, so once its material is
  back the curve draws, drops and refunds as that material again.
- **Drawing:** a curve draws its material's curve model blocks, each block's default state drawn where Create draws its
  own piece (Create's partials face south) and stretched and turned along the curve as that piece is, in the same loop
  and with the same girder beams. A curve of stock, of a material that names no curve models, or of an unknown or
  inactive material draws Create's own tie and rails; so does any one piece whose block is missing or air. A piece
  whose block's model is empty draws nothing (see Registration). The addon block's own model is drawn at its blocks.

`material_at(host, level, pos)` reads the loaded block at `pos`: `Some("create:andesite")` for Create's own track,
the registered active material id for an addon material block that is active, and `None` for any other block,
inactive material or unloaded position. It answers by the block there, not by every curve crossing the cell. It is a
server-thread call and returns `None` when no world is open.

## Track types

From the release after `6.0.11-0.2.12`. A material's track type says which bogeys run on it (`TrackMaterial.trackType`);
several materials may share one. A bogey names the types it runs on and those its train looks for its way over ([Railway
bogeys](addon-bogeys.md)); Create's own bogeys run on `create:standard` alone.

- **Routes:** a train looks for its way over the types every one of its bogeys names, so it goes round track of another
  type, or finds no way (`Navigation.search`). The piece of track it stands on is not asked.
- **Driving:** a train whose first or last wheels in a carriage come onto a type their bogey doesn't run on stops there,
  loses its way and says that the track ends (`Carriage.isOnIncompatibleTrack`). It doesn't derail. By hand it only
  creeps from there, on or back to its own track.
- **Where materials meet:** a run of track ends where its material changes, also between two of one type
  (`DiscoveredLocation.differentMaterials`). A curve is of its own material, whatever the track at its ends.

Tracks of different types join as any do, as in Create, and a station assembles a train on a type its bogeys don't run
on; it then doesn't leave. The railway's save keeps each track block's material, so a train's way is the same with its
track unloaded. Track laid before that release has its type once its chunks have loaded. Track of an unknown or
inactive material is `create:standard`.

## Limits

A track type changes nothing but which bogeys run on it: the track's shape, its curves, its collision and where the
wheels stand are Create's, so narrow, wide or monorail track looks as its models make it. Switch controllers and
universal adapters are left to later rounds. A curve model is a block's default state: Create's per-material
partial models, render types and the model's own lighting choices are not offered. An addon's own block model, sounds,
drops and crafting are its own.
