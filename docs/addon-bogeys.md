# Railway bogeys (`create::api::trains::bogeys`)

Use `create::api::trains::bogeys` to make an addon block a train bogey: a station assembles a train on it as on
Create's own bogeys (`AbstractBogeyBlock`), its wheel points stand on the track as far apart as the addon says, its
wheels turn by their own radius, and its styles (`BogeyStyle`) pick the block drawn for it. The placed block rides
with the train and lands back, with its block entity's `BogeyData`.

| Item | What it is | Create anchor |
|---|---|---|
| `register_bogey(r, block, kind, Geometry)` | Registers `block` (block entity type `kind`) as a bogey; `Result<(), RegisterError>` | `AbstractBogeyBlock` |
| `Geometry::new(radius, spacing, default_style)` | Wheel radius and wheel point spacing (blocks), default style id | `getWheelRadius`, `getWheelPointSpacing`, `getDefaultStyle` |
| `TrackTypes::new(on)`, `.with_also(types)`, `.with_routes(types)` | The track type a bogey runs on, further ones it runs on too, and those its train looks for its way over | `getTrackType`, `isOnIncompatibleTrack`, `getValidPathfindingTypes` |
| `Geometry::with_tracks(TrackTypes)`, `Style::with_tracks(TrackTypes)`, `Geometry::with_style_tracks(style, TrackTypes)` | A bogey's track types, a style's in their place, and a bogey's in one style, which stand over both | `getTrackType(style)` |
| `register_style(r, style_id, Style)` | Registers a style; `Result<(), RegisterError>` | `BogeyStyle`, `AllBogeyStyles` |
| `Style::new(blocks, cycle_group)` | Each `Size` and its block, and the group it cycles in | `BogeyStyle.sizes`, `cycleGroup` |
| `Size` | `Small`, `Large` | `BogeySizes` |
| `geometry_of(block)` / `style_of(style)` | What was registered | |
| `block_for(style, size)` | A style's block for a size | `BogeyStyle.getBlockForSize` |
| `register_renderer(r, style_id, Size, render)` | Draws a style's bogeys of a size on moving carriages, wheels turning | `BogeyRenderer`, `BogeyStyle.Builder.size` |
| `register_placed_renderer(r, kind)` | Has placed bogeys of a block entity type drawn by those renderers too | `BogeyBlockEntityRenderer` |
| `next_style(group, current)` | The style after `current` in its group | `BogeyStyle.getNextStyle` |
| `can_assemble(block)` | Whether a station takes the block as a bogey | |
| `BOGEY_DATA_KEY`, `BOGEY_STYLE_KEY` | `"BogeyData"`, `"BogeyStyle"` | `AbstractBogeyBlockEntity` |
| `MIN_GEOMETRY`, `MAX_RADIUS`, `MAX_SPACING` | 1/16, 4 and 8 blocks | |
| `Geometry::with_coupling(up, out)`, `in_pairs()` | Where the coupling hangs; no carriage on it alone | `getConnectorAnchorOffset`, `allowsSingleBogeyCarriage` |
| `Style::with_sound(id)`, `with_particles(contact, smoke)`, `with_particle_options(contact, smoke)` | What its wheels sound as and throw | `soundEvent`, `contactParticle`, `smokeParticle` |
| `Style::with_name(Text)`, `with_default_data(Compound)` | What the wrench calls it, and adds to a bogey that takes it | `displayName`, `defaultData` |
| `RegisterError` | `InvalidId`, `ReservedNamespace`, `Duplicate`, `InvalidGeometry`, `InvalidBlock`, `InvalidStyle`, `UnknownBlock`, `UnknownStyle`, `UnknownType` | |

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

- `InvalidId`: the block, the default style, the style, its cycle group, a block it names, a style the bogey names track
  types for or a track type is not a `namespace:path` id.
- `ReservedNamespace`: a bogey, its default style, a style, a style the bogey names track types for, a style's block or
  a track type other than `create:standard` in `create:` or `minecraft:`. Create's
  own bogeys and styles are its own; this API neither changes nor extends them.
- `Duplicate`: the block or the style is registered already. The first stands.
- `InvalidBlock`: the block, or its block entity type, has another role. It acts as one of Create's blocks
  (`create::api::blocks::acts_as`), is Create's own kinetic or bogey type, or is a kinetic part or forwarder, a
  Redstone Link, a processing block, a spout target, a rope pulley or its parts, a pole, a bracket or an edge point.
  Those registrations refuse bogey blocks, and the types of bogeys, in turn. Bogeys may share a block entity type.
- `InvalidStyle`: a style naming no block, a size twice, or one block under two sizes.
- `UnknownBlock`: a style naming a block not registered as a bogey.
- `UnknownStyle`: a renderer for a style that isn't registered or has no block of that size.
- `UnknownType`: placed bogeys to be drawn of a block entity type no registered bogey has.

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
returns with its mod. Only its look is the default style's meanwhile: a renderer of that style draws it.

## Changing a placed bogey's style and size

From the release after `6.0.11-0.2.13`, as in Create (`AbstractBogeyBlock.useItemOn`), Create's wrench used on a placed
bogey without sneaking gives it the next style of its cycle group, in a station's assembly mode or not. The addon does
nothing for it but register the styles:

- **Order:** the order of registration, and round. A group may hold any mod's styles. Create's own style is the first
  of the group `create:standard`, so a style registered in that group is reached from Create's own bogeys, and back.
  (Java's order is that of a hash map.) Styles whose blocks don't resolve are passed over.
- **Block and size:** the bogey becomes the style's block for its size, with the properties the two blocks share. A
  style without that size gives it the other one.
- **Data:** the bogey keeps its `BogeyData`, and `Style::with_default_data` is merged over it, compounds key by key.
- **Message:** the player is told the style's name (`Style::with_name`, else Create's "Unnamed style").
- **Waiting:** the wrench then waits a second. As in Java it does so whenever any mod registered a style, also when the
  group has no other: such a bogey ignores the wrench. That goes for Create's own bogeys too, which the wrench otherwise
  changes in size: with only styles of other groups registered, it no longer does.
- **A deployer** with the wrench changes the style on every use, without that wait. (In Java it does so once: its
  player's wait never runs out.)

```rust
use create::api::trains::bogeys::{Size, Style, register_style};
use mod_api::{Compound, Tag, Text};

let paint = Compound::from([("Colour".into(), Tag::Int(0xB02E26))]);
register_style(
    r,
    "mymod:red",
    Style::new(vec![(Size::Large, "mymod:red_bogey".into())], "create:standard")
        .with_name(Text::translate("mymod.bogey.style.red", Vec::new()))
        .with_default_data(paint),
)?;
```

A click by a bogey on a station's assembly track gives it its style's next size (`getNextSize`), its data kept, or says
that the style has no other. The wrench used sneaking picks a bogey up (`IWrenchable.onSneakWrenched`).

An addon that wants the wrench for something else registers its own block part with `use_item_on` on the block before
`register_bogey`: the first part that answers has the click. An addon that cycled styles itself in `right_click_block`
goes on as before, as that comes first; it can now drop it. `next_style` lists other mods' styles alone, without
Create's.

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

## Track types

From the release after `6.0.11-0.2.12`. A bogey runs on one type of track ([Railway track
materials](addon-track-materials.md#track-types)): `create:standard`, as Create's own do, unless `Geometry::with_tracks`
names another. A style may name its own (`Style::with_tracks`), as `getTrackType` is asked with the style; a style no
mod registered counts as the block's default one. From the release after `6.0.11-0.2.13` a bogey may name its own for
one style (`Geometry::with_style_tracks`): those stand first, then the style's, then the bogey's for any style.

```rust
use create::api::trains::bogeys::TrackTypes;

Geometry::new(0.25, 1.5, "mymod:narrow").with_tracks(TrackTypes::new("mymod:narrow"));

// Runs on Create's track and on narrow track, and finds its way over both; on narrow track alone when in the
// style "mymod:thin".
Geometry::new(0.4, 2.0, "mymod:dual")
    .with_tracks(
        TrackTypes::default()
            .with_also(vec!["mymod:narrow".into()])
            .with_routes(vec!["create:standard".into(), "mymod:narrow".into()]),
    )
    .with_style_tracks("mymod:thin", TrackTypes::new("mymod:narrow"));
```

On track of any other type its train stops as at the end of a track, without derailing. From the release after
`6.0.11-0.2.13`, `with_also` names further types it runs on, as a Java bogey does by overriding `isOnIncompatibleTrack`.
`with_routes` gives the types its train looks for its way over (`getValidPathfindingTypes`), else the one it runs on. As
in Java the two don't follow from each other: a train is driven by hand onto a type named in `with_also` alone, but no
schedule leads it there. Each bogey is asked on its own, so a train comes over only what all its bogeys run on. A train
takes those every one of its bogeys names; with none in common it finds no way anywhere. The types are read from the
registration as a train is assembled and as it is loaded, not saved with it.

## Drawing

Without a renderer a moving carriage draws an addon bogey as its style's block's own block state model at the bogey's
pose: turned and tilted with its carriage, centred on its anchor, a block over the track. It draws none of Create's bogey parts and not
the block entity's own renderer, and the model does not turn with the wheels. The bogey's cell among the carriage's
blocks, where its placed block rides, is left out (only that cell: another block of the same state elsewhere stays
drawn). A client that can't resolve the drawn state draws Create's bogey of its size instead. The placed block draws as
the addon declared it.

### With wheels that turn

From the release after `6.0.11-0.2.12`, `register_renderer` draws the bogey instead, as a Java style's `BogeyRenderer` does:

```rust
use create::api::trains::bogeys::{BogeyRender, Size, register_renderer};

// Inside Hooks::register, after the style:
register_renderer(r, "mymod:wide", Size::Large, |draw, bogey: &BogeyRender<'_>| {
    draw.block(frame_state());
    draw.push();
    draw.translate([0.0, 0.5, 0.0]);
    draw.rotate_about([1.0, 0.0, 0.0], bogey.wheel_angle, [0.0; 3]);
    draw.block(wheel_state());
    draw.pop();
})?;
```

It draws from the bogey's anchor in the middle of the track, running along z, where Create's bogey models have their
origin; a block is drawn from its corner. `wheel_angle` is `CarriageBogey.wheelAngle` in degrees, by the placed bogey's
own radius, and `data` its `BogeyData` as the train was assembled (empty when that takes over 4096 bytes). It is called
each frame on clients, for moving carriages, and for placed bogeys as told below. It is told
no host, so `frame_state()` and `wheel_state()` above are block states the addon found before, in a client tick. If it
panics it is dropped and the block's model is drawn.

### Placed bogeys

From the release after `6.0.11-0.2.13`, `register_placed_renderer(r, &kind)` has the placed bogeys of a block entity
type drawn by the same renderers, as a Java mod does by giving its type Create's `BogeyBlockEntityRenderer`: from the
anchor on the track below, turned to the block's `axis`, `wheel_angle` 0. Call it after `register_bogey`.

```rust
register_placed_renderer(r, &kind)?;
```

`BogeyRender::in_contraption` tells the two apart, true on a moving carriage. The block's own model is still drawn as
well, so give a block that is drawn this way alone a model without elements. A bogey whose style has no renderer for
its size shows its model alone. Clients are sent the block entity's `BogeyData` for it (`SyncedBlockEntity`): a part
of the mod's own with a `block_entity_update_tag`, registered before, answers in its place and has to give `BogeyData`
too. A bogey whose style no mod registered is drawn as its block's default style, placed and riding.

## Sounds, particles and couplings

From the release after `6.0.11-0.2.12`:

- **Sound:** a train rolls with the sound of one bogey of its first carriage, the farther one from the listener as the
  train is first heard. That is Create's choice (`CarriageSounds`). The other two of the train's loops are Create's own.
- **Particles:** each bogey throws its own style's, by Create's rules: `contact` off the track, `smoke` as it lets off
  steam. `with_particles` names particles without options; they must exist, as the game refuses to load a mod that names
  an unknown one. From the release after `6.0.11-0.2.13`, `with_particle_options` takes ones with options:
  `let dust = ParticleOptions::dust(r.particle_key("minecraft:dust"), [0.7, 0.2, 0.1], 1.0);`, made before the call of
  `register_style`, which borrows `r` too.
- An unregistered style sounds and throws as the block's default style does.
- **Coupling:** `with_coupling(up, out)` places the coupling's end `up` over the anchor and `out` toward the next
  carriage, tilting with the bogey. Create's bogeys have 7/32 and 1. Neither may be over `MAX_SPACING`.
- **`in_pairs()`:** a station refuses a carriage that stands on this bogey alone, with Create's own message
  (`single_bogey_carriage`). As in Java only a carriage's first bogey is asked.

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
- `getBogeyBlockCycle`, by which a mod's blocks change into each other under the wrench without styles.
- `BogeyData` on Create's own bogeys: one that an addon bogey became by the wrench keeps the data while it stands and as
  its size changes on a station's track, but a train of it doesn't.
- The railway casing a schematic asks for a bogey (`AbstractBogeyBlock.getRequiredItems`).
- Changing Create's own bogeys or styles.
