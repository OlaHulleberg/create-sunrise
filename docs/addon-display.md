# Display link targets and sources (`create::api::display`)

From the release after `6.0.11-0.2.4`. Use `create::api::display` to register an addon block as a display link
target (`DisplayTarget`) or source (`DisplaySource`), the block registries behind Create's
`CreateBuiltInRegistries.DISPLAY_TARGET` and `DISPLAY_SOURCE` (`DisplayTarget.BY_BLOCK`,
`DisplaySource.BY_BLOCK`). Call `register_target` and `register_source` during mod registration
(`Hooks::register`) on the server (or on both sides). Display links run on the server and the
screen's source names, labels and choices come from the server, so server-only registration is
enough.

## Targets (`register_target`)

```rust
use create::api::display::{DisplayStats, DisplayTarget, TargetQuery, TargetText, register_target};

fn board_stats(_: &TargetQuery<'_>) -> DisplayStats {
    DisplayStats::new(4, 32)
}

fn accept_lines(ctx: &mut TargetText<'_>) {
    // Store `ctx.text` on the target starting at `ctx.line`; `ctx.host`, `ctx.level`,
    // `ctx.pos` and `ctx.link` say where.
}

register_target("example:station_board", DisplayTarget::new(board_stats, accept_lines))?;
```

- `stats` runs when Create needs the target's size (`DisplayTarget.provideStats`); rows are
  clamped to `1..=MAX_ROWS` (256) and columns to `1..=MAX_COLUMNS` (1024). `TargetQuery` gives
  the host, level, target position, link position and block state.
- `accept_text` receives a `TargetText` (`DisplayTarget.acceptText`) with the server host, level,
  target position, link position, first `line` and formatted plain-text lines starting there.
  Write them through `ctx.host` into the target or its block entity's synced data. `line` is the
  link's target line (`0` unless configured otherwise); it can be past the target's rows, so
  check or clamp it before indexing rows.
- An addon target is looked up before Create's own target types, so a registered block that also
  acts as one of Create's or is named like a sign keeps its addon target. One target is
  registered per block id. Re-registering the block replaces its callbacks. Blocks in `create:`
  or `minecraft:` and malformed ids are refused (`DisplayError::ReservedNamespace`,
  `DisplayError::InvalidId`).

## Sources (`register_source`, `notify_source_changed`)

```rust
use create::api::display::{DisplaySource, SourceQuery, notify_source_changed, register_source};

fn read_meter(_: &SourceQuery<'_>) -> Vec<String> {
    vec!["420 FE/t".into()]
}

register_source(
    "example:energy_meter",
    DisplaySource::new("example:energy_output", "Energy Output", read_meter),
)?;

// Later, after the meter's data changes (from the server):
notify_source_changed(host, level, meter_pos);
```

- A source has a namespaced `id` (outside `create:` and `minecraft:`) and a `label`. The label is
  shown as the source's title in the display link screen; the id identifies the selected source
  in saved link data. A block may register several sources with distinct ids; they are offered in
  registration order. Registering the same block id and source id again replaces that source's
  callback in place.
- `provide_text` runs on the server when a link reading this source refreshes
  (`DisplaySource.provideText`) and returns the lines it should show. `SourceQuery` gives the
  read-only host, level, source position, link position, block state, and the target's
  `DisplayStats` (rows and columns). Lines are plain text (no coloured runs or click events) and
  are written to the target as-is (a nixie tube shows the first line); an empty list becomes one
  empty line, as `DisplaySource.transferData` gives a target. An addon source returns complete
  lines and is never labeled: Create has no single-line label split for it, and the link's
  `label` setting is ignored.
- Links refresh every 100 game ticks by default and on `notify_source_changed` (equivalent to
  `DisplayLinkBlock.notifyGatherers`): pass the source block's position on the server to have
  adjacent Create display links refresh at the next tick.
- A link's selected source id is saved and carried with moving contraptions. If a link's source
  block no longer provides that source, the link drops the source and its settings, as for
  Create's own sources.

## Not exposed yet

This slice covers what the current ports need. Compared with Create's Java API, it does not offer:

- source-side configuration widgets, `sourceConfig()`, `initConfigurationWidgets`,
  `onSignalReset`, `populateData`, `shouldPassiveReset`, single-line labeling, or a custom
  passive refresh interval (every source refreshes every 100 ticks here);
- per-source flap-display layouts (`loadFlapDisplayLayout`, `provideFlapDisplayText`);
- target-side line labels (`getLineOptionText`), client multiblock bounds
  (`getMultiblockBounds`), line reservation (`isReserved`/`reserve`) or component sanitisation;
- registration by block entity type (`BY_BLOCK_ENTITY`) rather than block id, or coloured and
  interactive text components.

## Not part of the API

Display links, boards, nixie tubes, signs and lecterns still keep their own placement, linking,
persistence, reservation and rendering in Create.
