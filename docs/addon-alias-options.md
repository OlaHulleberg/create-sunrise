# Alias options and exact spin phase

Use `create::api::blocks::acts_as_with` with `AliasOptions` when a block acting as one of
Create's needs its own block-entity renderer or its own replacement block on uncasing and wrench
conversions, and `create::api::kinetics::client::spin_phase` when a renderer needs an exact
starting angle in degrees.

## Exact spin phase (`client::spin_phase`)

`client::spin(draw, pos, axis, cog, rpm)` always starts from `client::rotation_offset(pos, axis,
cog)`. Call `client::spin_phase(draw, axis, rpm, phase)` to turn subsequent draws about `axis`
through `[0.5; 3]` at `rpm * 0.3` degrees per tick from an exact `phase` in degrees (non-finite
`rpm` or `phase` values count as `0.0`).

```rust
use create::api::kinetics::{self as ck, Axis, Cog};
use mod_api::{BlockEntitySubmitEvent, ClientHost};

fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
    let Some(level) = host.level(host.dimension()) else { return };
    let rpm = ck::client::speed(host, level, event.pos).unwrap_or(0.0);
    // e.g. PoweredShaftBlockEntity-style alternating 180-degree offset on even axis coordinates:
    let extra = if event.pos[0] % 2 == 0 { 180.0 } else { 0.0 };
    let phase = ck::client::rotation_offset(event.pos, Axis::X, Cog::None) + extra;

    ck::client::spin_phase(event.draw, Axis::X, rpm, phase);
    event.draw.block(my_part_state);
    ck::client::still(event.draw);
    ck::client::keep(event.draw);
}
```

## Keeping the alias's own renderer (`AliasOptions::keep_own_renderer`)

By default, `acts_as` attaches Create's block-entity draws to the alias's block entity type
(turning shafts and cogs, machine heads, fluid rims/flows/cogs, logistics visuals, brackets,
display boards/nixies, chain conveyors and contraption block-entity draws). Pass
`AliasOptions::new().keep_own_renderer()` to `acts_as_with` to keep those Create renderers from
drawing for that standing alias block while keeping Create's kinetic update-tag sync, overstress effects,
`client::flash_color` and sound scapes:

```rust
use create::api::blocks::{AliasOptions, acts_as_with};

let kind = r
    .block_entity_type("wooden_encased_shaft")
    .blocks(&["wooden_encased_shaft"])
    .build();
// Attach your own BlockEntityPart before acts_as_with if it overrides block_entity_update_tag.
r.block_entity_part(&kind, MyShaftRenderer)?;
acts_as_with(
    r,
    "mymod:wooden_encased_shaft",
    &kind,
    "create:andesite_encased_shaft",
    AliasOptions::new().keep_own_renderer(),
)?;
```

- **Shared block entity types:** renderer suppression is per alias block state, so another alias
  sharing the same `BlockEntityTypeKey` without `keep_own_renderer` still receives Create's draws.
- **Sync and effects:** Create's `block_entity_update_tag` (`Speeds`, `Theory`, `Over`,
  `create:source_face`, `Gen`, `Freezes`), overstress puffs, `client::flash_color` and sound
  scapes stay active. Attach your own `BlockEntityPart` before `acts_as_with` and start its tag
  from `create::api::kinetics::synced_keys` if you also send custom NBT keys.
- **Rendering scope:** `keep_own_renderer` also skips standing display-board world text but keeps
  Create's render bounds. On a moving contraption or train its own renderer draws it too, as in
  Create, from the release after `6.0.11-0.2.13` (before, Create drew its parts there unless the
  block had a [movement renderer](addon-contraptions.md#drawing-a-moving-block)). Turn its parts with
  `client::spin` and end them with `client::still` and `client::keep`, as [the guide](addon-api.md) says.
  `client::spin` meshes a cogwheel by its place in the structure; `event.pos` is the anchor's there, so a phase of
  your own from `rotation_offset(event.pos, ..)` is the anchor's too. A bare shaft or cogwheel is drawn by its
  renderer alone (`RenderShape.ENTITYBLOCK_ANIMATED`), its block model isn't.
  With the game's own `draw.keep()` a piston's structure stands still in the picture while its blocks move.
  A drill, a saw or another block whose movement draws it in Create is still drawn by Create there,
  unless it has a movement renderer.
  Without this option, that renderer's last argument says whether Create's parts are drawn too.
- **Limits:** Create's private internal NBT fields (such as pipe rims, fluid flow state or machine
  stroke timers) are not part of `create::api`.

## Per-alias uncasing and wrench replacements (`AliasOptions::with_replacement`)

By default, uncasing an encased shaft/cogwheel/pipe or wrenching a straight/glass fluid pipe writes
Create's own `create:shaft`, `create:cogwheel`, `create:large_cogwheel`, `create:fluid_pipe` or
`create:glass_fluid_pipe`. Pass `AliasOptions::new().with_replacement("...")` to write a custom
replacement block instead:

```rust
use create::api::blocks::{AliasOptions, acts_as_with};

let kind = r
    .block_entity_type("oak_encased_shaft")
    .blocks(&["oak_encased_shaft"])
    .build();
acts_as_with(
    r,
    "mymod:oak_encased_shaft",
    &kind,
    "create:andesite_encased_shaft",
    AliasOptions::new().with_replacement("mymod:oak_shaft"),
)?;
```

- **Supported targets:** `create:andesite_encased_shaft`, `create:brass_encased_shaft`,
  `create:andesite_encased_cogwheel`, `create:brass_encased_cogwheel`,
  `create:andesite_encased_large_cogwheel`, `create:brass_encased_large_cogwheel`,
  `create:encased_fluid_pipe`, `create:glass_fluid_pipe` and `create:fluid_pipe`. Other
  `create_block` targets return `ActsAsError::UnsupportedReplacement`.
- **Properties:** when replacing, Create starts from the replacement block's default state, copies
  shared properties from the current alias state (including extra properties such as `wood` or
  `waterlogged`), and applies the conversion's structural properties (`axis`, or pipe side flags
  and `waterlogged`). Properties absent from the replacement block (such as `top_shaft` and
  `bottom_shaft` when uncasing an encased cogwheel, or `waterlogged` on a non-waterloggable
  shaft) are skipped.
- **Validation:** malformed ids return `ActsAsError::InvalidId`. The replacement need not be
  installed at registration. If Create can't resolve it when a world opens, it logs a warning
  and falls back to Create's default replacement block.
- **Limits:** encasing an alias shaft, cogwheel or straight pipe with Create's casings still
  refuses (`EncasingRegistry` covers Create's own blocks only); clicking an alias glass pipe with
  `create:copper_casing` still produces `create:encased_fluid_pipe` (`AxisPipeBlock.useItemOn`);
  and `replacement` does not change middle-click picking or schematic item requirements.

## A pump that turns by itself (`AliasOptions::with_own_speed`)

From the release after `6.0.11-0.2.13`. An electric pump extends `PumpBlock` and `PumpBlockEntity` in Java, but sets its
own `speed` and leaves `attachKinetics` and `setSource` empty. Give a block acting as `create:mechanical_pump` its speed
the same way:

```rust
use create::api::blocks::{AliasOptions, acts_as_with};
use create::api::kinetics::{self as ck, PartQuery};
use create::api::settings::{ScrollValueSpec, register_scroll_value};

fn setting() -> ScrollValueSpec {
    ScrollValueSpec::new("Speed", 0, 256, 32, 1).with_on_change(|change| {
        let (level, pos) = (change.level(), change.pos());
        ck::refresh(change.host(), level, pos);
    })
}

fn pump_speed(q: &PartQuery<'_>) -> f32 {
    let on = q.property("powered") != Some("true");
    if on { setting().value_in(q.data) as f32 } else { 0.0 }
}

// In Hooks::register:
let options = AliasOptions::new().with_own_speed(pump_speed);
acts_as_with(r, "mymod:electric_pump", &kind, "create:mechanical_pump", options)?;
register_scroll_value(r, "mymod:electric_pump", &kind, setting())?;
```

- **Pipes:** it is Create's pump to them: it pushes out of its front (`facing`) and pulls in at its back, as far as
  Create's does, with a pressure of its speed in RPM whichever its sign.
- **Network:** it joins none, takes no stress and gives none. It is no cogwheel (`ICogWheel.isSmallCog`): none meshes
  with it, none is placed by it, and it makes no cogwheel's sound. Goggles and the item's tooltip tell no stress.
- **When it is asked:** as the block's state changes, as its block entity loads, and on
  `kinetics::refresh(host, level, pos)`. Call that when its data changes the speed: energy ran out, a setting changed.
  A speed that isn't finite counts as 0.
- **Setting:** it may have a [scroll value](addon-settings.md), registered before or after it, which no other block
  acting as one of Create's may. A schematic prints it with its value.
- **Clients** read the speed with `client::speed`, as of any kinetic block.
- **Only pumps:** another `create_block` returns `ActsAsError::UnsupportedOwnSpeed`.
