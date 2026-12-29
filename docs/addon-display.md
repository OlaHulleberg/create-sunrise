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
- From the release after `6.0.11-0.2.12` a target can share its lines between links, outline several blocks and name
  its lines: see [below](#shared-lines-outline-and-line-names).
- An addon target is looked up before Create's own target types, so a registered block that also
  acts as one of Create's or is named like a sign keeps its addon target. One target is
  registered per block id. Re-registering the block replaces its callbacks. Blocks in `create:`
  or `minecraft:` and malformed ids are refused (`DisplayError::ReservedNamespace`,
  `DisplayError::InvalidId`).

### Shared lines, outline and line names

From the release after `6.0.11-0.2.12`:

```rust
use create::api::display::{DisplayTarget, TargetBounds, TargetText, register_target};
use mod_api::{ClientHost, Text};

fn accept_lines(ctx: &mut TargetText<'_>) {
    for (i, text) in ctx.text.iter().enumerate() {
        let line = ctx.line + i as i32;
        if line >= ROWS {
            break;
        }
        if line < 0 {
            continue;
        }
        if i == 0 {
            ctx.reserve(ctx.pos, line);
        } else if ctx.is_reserved(ctx.pos, line) {
            break; // From here on it is another link's.
        }
        write_line(ctx.host, ctx.pos, line, text);
    }
}

/// Three blocks wide, from the one at `pos`.
fn whole_board(_: &dyn ClientHost, pos: [i32; 3]) -> Option<TargetBounds> {
    let min = pos.map(f64::from);
    Some(TargetBounds::new(min, [min[0] + 3.0, min[1] + 1.0, min[2] + 1.0]))
}

fn platform(line: i32) -> Text {
    let number = Text::literal((line + 1).to_string());
    Text::translate("example.display_target.platform", vec![number]) // "Platform %s"
}

register_target(
    "example:platform_board",
    DisplayTarget::new(board_stats, accept_lines)
        .with_bounds(whole_board)
        .with_line_name(platform),
)?;
```

- **`reserve(on, line)` and `is_reserved(on, line)`** are `DisplayTarget.reserve` and `isReserved`. `on` is the block
  that holds the lines: the target, or its controller where it has several blocks. Create reserves nothing by itself
  for an addon's target. Its own boards and signs do as above: they reserve the first line a link writes and stop at a
  later one that another link reserved. Line 0 is never reserved. Asking `is_reserved` about a line the link keeps
  itself gives it up, as in Java, so don't ask about the one just reserved. A line is free again once no display link
  stands where the one that reserved it stood; a link set to another line keeps the old one too, as in Java.
- Reservations are saved with the chunk of `on` (in Java in its block entity's data), and hold while the link's chunk
  isn't loaded. They outlast another block in its place, unless `on` is air when the world is saved.
- **`with_bounds`** is the box a display link item outlines round the target it selected (`getMultiblockBounds`), in
  world coordinates. The first box given for a selection is kept; until then, for `None` or for a corner that isn't
  finite, it is the box of the block's own shape, or the whole block where that is empty. So it may answer `None` until
  the client knows the target's size.
- **`with_line_name`** names a line, counted from 0, in the link's screen (`getLineOptionText`). Without it that is
  Create's "Line 1" and on. The name isn't cut and its style isn't shown, so keep it short and plain.
- The outline and the names are asked on the client, so register the target on both sides for them. A callback
  that panics there drops the target for that game, which then shows Create's own. On a client that joined a server the
  server's target goes on; in single player and for the host of a LAN world links stop writing to it as well.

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

- A source has a namespaced `id` (outside `create:` and `minecraft:`) and a `label`. The id
  identifies the selected source in saved link data and in what the link's screen sends back. A
  block may register any number of sources with distinct ids; they are offered in registration
  order. Registering the same block id and source id again replaces that source's callback in place.
- The display link screen names a source as Create does (`DisplaySource.getName`): by the language
  key `<namespace>.display_source.<path>`, for the example `example.display_source.energy_output`
  in the addon's `assets/example/lang/*.json`. Where the player's language has no such key, it shows
  `label`. A name too long for its field is cut and ends in `...`.
- `provide_text` runs on the server when a link reading this source refreshes
  (`DisplaySource.provideText`) and returns the lines it should show. `SourceQuery` gives the
  read-only host, level, source position, link position, block state, and the target's
  `DisplayStats` (rows and columns). Lines are plain text (no coloured runs or click events) and
  are written to the target as-is (a nixie tube shows the first line), up to `MAX_ROWS` (256) lines
  of `MAX_COLUMNS` (1024) characters: more is cut off, as a block with very long text can't be
  saved. The characters `U+E000` and `U+E001`, which mark Create's own coloured text, are left out.
  An empty list becomes one empty line, as `DisplaySource.transferData` gives a target. By default
  an addon source returns complete lines and is never labeled; the builders below make it a single
  line, label it or turn it into a progress bar.
- Links refresh every 100 game ticks by default and on `notify_source_changed` (equivalent to
  `DisplayLinkBlock.notifyGatherers`): pass the source block's position on the server to have
  adjacent Create display links refresh in that level's next tick. It may be called from any
  server hook, also from one that runs while Create changes a block; several calls in a tick
  refresh a link once.
- For testing, `/create_debug display_link <link> <target> <source>` binds a link by a source's id
  (`example:energy_output`), or by the word `addon` to the first addon source of the block.
- A link's selected source id is saved and carried with moving contraptions. If a link's source
  block no longer provides that source, the link drops the source and its settings, as for
  Create's own sources.

### Modes, labels and progress bars

By default a source gives several lines and has no settings. In Java most sources extend
`SingleLineDisplaySource` or one of its subclasses instead, and add an input to the link's screen:

```rust
use create::api::display::{DisplaySource, SourceModes, SourceQuery, register_source};

fn charge(q: &SourceQuery<'_>) -> Vec<String> {
    let (stored, capacity) = read(q.host, q.level, q.pos);
    let full = stored as f32 / capacity as f32;
    match q.mode {
        0 => q.progress_bar(full),
        1 => vec![format!("{}%", (full * 100.0) as i32)],
        _ => vec![format!("{stored} FE")],
    }
}

let modes = SourceModes::new(
    "mymod.display_source.battery.display",
    &[
        "mymod.display_source.battery.progress_bar",
        "mymod.display_source.battery.percent",
        "mymod.display_source.battery.stored",
    ],
);
register_source(
    "mymod:battery",
    DisplaySource::new("mymod:battery_charge", "Battery Charge", charge)
        .with_modes(modes)
        .with_label()
        .with_progress_bar(|q| q.mode == 0),
)?;
```

| `DisplaySource` | Create |
|---|---|
| `with_modes(SourceModes)` | `initConfigurationWidgets` with one `addSelectionScrollInput` on the second row |
| `single_line()` | `SingleLineDisplaySource`, `allowsLabeling` false |
| `with_label()` | `SingleLineDisplaySource`, `allowsLabeling` true |
| `numeric()` | `NumericSingleLineDisplaySource` |
| `with_progress_bar(active)` | `PercentOrProgressBarDisplaySource.progressBarActive` |

- **Modes:** `SourceQuery::mode` is the index of the option chosen, 0 until a player picks another. The title and the
  options are translation keys of the client's or the text itself. `with_width` sets the input's width, 120 unless set
  and 137 at most; a longer option is cut in it and ends in `...`. No options, more than 64 or a width out of range is
  refused (`DisplayError::InvalidModes`).
- **A single line** shows the first line `provide_text` gives; none is an empty line (`EMPTY_LINE`). On a display board
  it leaves the lines below as they are, where a source of several lines clears them. `with_label`, `numeric` and
  `with_progress_bar` each make the source a single line.
- **Label:** the screen has a text box for it. Create writes it before the line, in a section of its own on a display
  board, and not at all before an empty line on other targets. `SourceQuery::label` is the label typed, for a line that
  has to fit beside it.
- **Progress bar:** `SourceQuery::progress_bar(progress)` is the bar as Create draws it: as long as the target has
  columns beside the label, 128 at most, shorter on signs and display boards. `with_progress_bar` tells a display board when to
  show the line on its wide flaps; otherwise the line is numeric.
- **Saved:** the link keeps the mode and the label as Create's own sources do (`Mode`, `Label`), on contraptions and in
  schematics too. On the screen another source shows the link's saved label and its own modes from the first.

## Changed after `6.0.11-0.2.8`

No signature changed, so addons compile as before. What is different:

- New: modes, single lines, labels, digits and progress bars (`with_modes`, `single_line`, `with_label`, `numeric`,
  `with_progress_bar`; `SourceQuery::mode`, `label` and `progress_bar`).
- `provide_text`: at most 256 lines of 1,024 characters are taken, without `U+E000` and `U+E001`.
- A source's name comes from `<namespace>.display_source.<path>` if the player's language has it; a long one is cut.
- `notify_source_changed` may be called from any server hook; the links refresh in the level's next tick.
- A block may have 256 sources and more, and a change of its sources while the screen is open no longer sets another one.

## Not exposed yet

This slice covers what the current ports need. Compared with Create's Java API, it does not offer:

- any other input than one list of modes on the screen's second row (number and text inputs,
  several inputs, the first row), or settings of a source's own in `sourceConfig()`;
- `onSignalReset`, `populateData`, `shouldPassiveReset`, or a custom passive refresh interval
  (every source refreshes every 100 ticks here);
- a label only on some targets (`allowsLabeling` is asked without the link's context);
- flap-display layouts beyond text, digits and the progress bar (`loadFlapDisplayLayout`,
  `provideFlapDisplayText`);
- component sanitisation of a target (`requiresComponentSanitization`): its text is plain;
- sources or targets on `create:` and `minecraft:` blocks (an addon can't add a source to a chest or
  to Create's own machines), or Create's own sources and targets on an addon's block;
- registration by block entity type (`BY_BLOCK_ENTITY`) rather than block id, or coloured and
  interactive text components.

## Not part of the API

Display links, boards, nixie tubes, signs and lecterns still keep their own placement, linking,
persistence, reservation and rendering in Create.
