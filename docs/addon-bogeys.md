# Railway bogeys (`create::api::trains::bogeys`)

Use `create::api::trains::bogeys` to make an addon block a train bogey: a station assembles a train on it as on
Create's own bogeys (`AbstractBogeyBlock`), its wheel points stand on the track as far apart as the addon says, its
wheels turn by their own radius, and its styles (`BogeyStyle`) pick the block drawn for it. The placed block rides
with the train and lands back, with its block entity's `BogeyData`.

| Item | What it is | Create anchor |
|---|---|---|
| `register_bogey(r, block, kind, Geometry)` | Registers `block` (block entity type `kind`) as a bogey; `Result<(), RegisterError>` | `AbstractBogeyBlock` |
| `Geometry::new(radius, spacing, default_style)` | Wheel radius and wheel point spacing (blocks), default style id | `getWheelRadius`, `getWheelPointSpacing`, `getDefaultStyle` |
| `register_style(r, style_id, Style)` | Registers a style; `Result<(), RegisterError>` | `BogeyStyle`, `AllBogeyStyles` |
| `Style::new(blocks, cycle_group)` | Each `Size` and its block, and the group it cycles in | `BogeyStyle.sizes`, `cycleGroup` |
| `Size` | `Small`, `Large` | `BogeySizes` |
| `geometry_of(block)` / `style_of(style)` | What was registered | |
| `block_for(style, size)` | A style's block for a size | `BogeyStyle.getBlockForSize` |
| `next_style(group, current)` | The style after `current` in its group | `BogeyStyle.getNextStyle` |
| `can_assemble(block)` | Whether a station takes the block as a bogey | |
| `BOGEY_DATA_KEY`, `BOGEY_STYLE_KEY` | `"BogeyData"`, `"BogeyStyle"` | `AbstractBogeyBlockEntity` |
| `MIN_GEOMETRY`, `MAX_RADIUS`, `MAX_SPACING` | 1/16, 4 and 8 blocks | |
| `RegisterError` | `InvalidId`, `ReservedNamespace`, `Duplicate`, `InvalidGeometry`, `InvalidBlock`, `InvalidStyle`, `UnknownBlock` | |

## Registration

Call both at registration, on both sides, after declaring the blocks and their block entity type. Register each bogey
before the styles that name it; a bogey's default style may come later.

```rust
use create::api::trains::bogeys::{Geometry, Size, Style, register_bogey, register_style};

// Inside Hooks::register, after declaring the blocks:
let kind = r
    .block_entity_type("mymod:bogey")
    .blocks(&["mymod:wide_bogey", "mymod:narrow_bogey", "mymod:fancy_bogey"])
    .build();
register_bogey(r, "mymod:wide_bogey", &kind, Geometry::new(0.5, 3.0, "mymod:wide"))?;
register_bogey(r, "mymod:narrow_bogey", &kind, Geometry::new(0.25, 1.5, "mymod:wide"))?;
register_bogey(r, "mymod:fancy_bogey", &kind, Geometry::new(0.75, 2.5, "mymod:fancy"))?;
register_style(
    r,
    "mymod:wide",
    Style::new(
        vec![
            (Size::Large, "mymod:wide_bogey".into()),
            (Size::Small, "mymod:narrow_bogey".into()),
        ],
        "mymod:standard",
    ),
)?;
register_style(
    r,
    "mymod:fancy",
    Style::new(vec![(Size::Large, "mymod:fancy_bogey".into())], "mymod:standard"),
)?;
```

`radius` is how far the wheels turn for a block run (Create's small bogey's is 6.5/16, its large one's 12.5/16).
`spacing` is how far apart the bogey's two wheel points stand on the track (Create's are 2), about the middle of its
block. Both must be finite, at least `MIN_GEOMETRY` (a pixel), `radius` at most `MAX_RADIUS` (4) and `spacing` at most
`MAX_SPACING` (8): `InvalidGeometry` otherwise. Create has no such bounds; they keep a train's wheels on its track
and its messages exact.

Refused:

- `InvalidId`: the block, the default style, the style, its cycle group or a block it names is not a `namespace:path`
  id.
- `ReservedNamespace`: a bogey, its default style, a style or a style's block in `create:` or `minecraft:`. Create's
  own bogeys and styles are its own; this API neither changes nor extends them.
- `Duplicate`: the block or the style is registered already. The first stands.
- `InvalidBlock`: the block, or its block entity type, has another role. It acts as one of Create's blocks
  (`create::api::blocks::acts_as`), is Create's own kinetic or bogey type, or is a kinetic part or forwarder, a
  Redstone Link, a processing block, a spout target, a rope pulley or its parts, a pole, a bracket or an edge point.
  Those registrations refuse bogey blocks, and the types of bogeys, in turn. Bogeys may share a block entity type.
- `InvalidStyle`: a style naming no block, a size twice, or one block under two sizes.
- `UnknownBlock`: a style naming a block not registered as a bogey.

## Which bogeys a station takes

A block's size is the one its default style names it under. Whether the styles agree is only known once every mod
has registered, so a station checks when it assembles (`can_assemble` answers the same):

- the bogey's default style is registered and names it;
- no registered style names it under another size;
- every block of its default style resolves in the same way.

Its block entity must hold a style that is either unregistered, or registered with a block for the bogey's size. A
block on the assembly track that fails any of these assembles nothing. Nothing is taken from the world, the station's
screen says it can't move that block (Create's `unmovableBlock` message, with the block's name and place), and
Create's opt-in diagnostic log (`CREATE_DEBUG_LOG`) says why, once for each block and reason. Create has no such case:
its styles are its own and always agree.

## Styles and what rides

The placed block is what rides, as Create's `CarriageBogey.type` is: the carriage carries it as placed, the train
takes its geometry and size, and it lands back when the train is taken apart. A player gets back the block they
placed.

The style only changes how the bogey is drawn. The bogey takes the style its block entity's `BogeyData` compound
names in `BogeyStyle`, else a top-level `BogeyStyle` in its data, else its default style. A moving carriage draws that
style's block for the bogey's size (`BogeyStyle.getBlockForSize`), with the properties the two blocks share (`axis`,
`waterlogged`, ...) as placed. A wide bogey whose data names `mymod:fancy` rides as `mymod:wide_bogey`, with 3 between
its wheel points, and is drawn as `mymod:fancy_bogey`.

A style no mod has registered (its mod gone, a typo) is kept as it is and draws the placed block. Create instead falls
back to the block's default style (`AbstractBogeyBlockEntity.getStyle`); the port keeps the name so that the style
returns with its mod.

This API cycles nothing itself. In Create the wrench swaps the block: to change a placed bogey's style, an addon writes
the new style id into its block entity's `BogeyData` (`next_style` gives the group's next one, `block_for` its block for
the size) and, where that block differs, sets it.

## BogeyData

The train keeps the whole `BogeyData` compound, as Create's `CarriageBogey.bogeyData` does, with any keys of the
addon's own. A bogey with none takes `{BogeyStyle: <its style>, UpsideDown: 0b}` (`createBogeyData`); one with a
compound but no `BogeyStyle` gains it. The compound is saved with the train and goes back when the train is taken
apart: merged over the landed block entity's own `BogeyData`. The rest of the block entity's data rides as any carried
block's does. Each bogey of a carriage lands its own.

## Wheels on the track

Each bogey uses its own spacing where Create uses `getWheelPointSpacing`: the wheel points a station places
(`StationBlockEntity.assemble`), the carriage's anchors and portal cutoff (`Carriage.updateContraptionAnchors`,
`updateCutoff`), the stress between its points (`CarriageBogey.getStress`), how a derailed train is put back
(`Train.forEachTravellingPointBackwards`) and where a train stops short of a station. Two bogeys of one carriage must
not overlap: their wheel points are checked as Create checks bogeys standing too close. Addon bogeys and Create's
mix in one train and in one carriage.

The server tells clients each bogey's radius, spacing, the state its style draws and the cell of its placed block in
the carriage's blocks, with the carriages' blocks. Each client turns the wheels by their own radius
(`CarriageBogey.updateAngles`) and keeps a stopping train's path to the station by each bogey's spacing.

## Drawing

A moving carriage draws an addon bogey as its style's block's own block state model at the bogey's pose: turned and
tilted with its carriage, centred on its anchor, a block over the track. It draws none of Create's bogey parts and not
the block entity's own renderer, and the model does not turn with the wheels. The bogey's cell among the carriage's
blocks, where its placed block rides, is left out (only that cell: another block of the same state elsewhere stays
drawn). A client that can't resolve the drawn state draws Create's bogey of its size instead. The placed block draws as
the addon declared it.

## In a structure

A registered bogey whose state has an `axis` of `x` or `z` holds the blocks at its axle's two ends, as Create's bogeys
do (`AbstractBogeyBlock.getStickySurfaces`): in a carriage a station assembles, and in any other structure Create
moves. A state without such an `axis` holds nothing that way.

## Saving, and a mod gone

A train saves an `addon_bogeys` list beside Create's `bogeys` sizes: for each addon bogey its index, placed block,
style, placed state, the state drawn for it (`Model`), `BogeyData`, radius and spacing. A train of Create's bogeys
alone is saved as before, and older saves read as before.

A train loaded without its bogey's mod keeps that record and its geometry unchanged. It stands where it is: it does
not move, its speed is 0, its station can't take it apart, and it saves the record back as it was. The carriage
draws Create's bogey of its size in its place. With the mod back, the train runs again.

When the train is taken apart its blocks land as `Train.disassemble` places them: each carriage's leading bogey counted
in whole blocks from the station's track (a block on for the carriage at the station, then each carriage's bogey
spacing and the gap after it), not from where its wheels stand, so a train lands where it was assembled whatever its
bogeys' spacing. Its bogey blocks land turned as it stands, as its other blocks do.

## Not ported

- Upside-down bogeys: `UpsideDown` is kept in the data, but every addon bogey rides upright.
- A style's own renderers per size (`BogeyRenderer`), wheels drawn turning, and its sounds and particles
  (`BogeyStyle.soundEvent`, `contactParticle`, `smokeParticle`).
- Track types a bogey can run on (`getValidPathfindingTypes`): addon bogeys run on every track.
- The wrench on an addon bogey. In Create a wrench used without sneaking cycles the style of any bogey, in a station's
  assembly mode or not, setting the next style's block where it differs; wrenched as a block (`IWrenchable`), a
  bogey changes size and turns. `next_style` and `block_for` let an addon cycle styles itself.
- Clicking a bogey on a station's assembly track to change its size (`AbstractBogeyBlock.getNextSize`): only Create's
  own bogeys change size there.
- The railway casing a schematic asks for a bogey (`AbstractBogeyBlock.getRequiredItems`).
- `allowsSingleBogeyCarriage`: every addon bogey may carry a carriage alone.
- `getConnectorAnchorOffset`: the couplings between carriages hang from a block out of an addon bogey and 7/32 up,
  as from Create's.
- Changing Create's own bogeys or styles.
