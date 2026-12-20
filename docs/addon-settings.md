# Settings widgets (`create::api::settings`)

Use `create::api::settings` to give an addon block an integer scroll-value setting (`ScrollValueBehaviour`) with
Create's value box, hover tip, one-row settings board, value text and clipboard copy/paste. The addon keeps its own
block entity and rules; Create draws and hit-tests the box, opens the board, runs the registered callbacks and stores
the value in the block entity's data.

| Item | What it is | Create anchor |
|---|---|---|
| `register_scroll_value(block, spec)` | Registers or replaces a block's setting; `Result<(), SettingsError>` | `ScrollValueBehaviour` registration |
| `ScrollValueSpec::new(label, min, max, default, step)` | Range, default, step and label; chain `.with_milestone`, `.with_requires_wrench`, `.with_placement`, `.with_formatter`, `.with_active`, `.with_on_change`, `.with_on_short_interact`, `.with_clipboard_key` | `ScrollValueBehaviour` constructor, `createBoard`, `onlyActiveWhen`, `onlyVisibleWithWrench`, `formatValue`, `whenScrollValueChanged`, `onShortInteract`, `getClipboardKey` |
| `ValueBoxPlacement::centred()` | Create's centred side box: `.with_south_offset`, `.with_scale`, `.with_side_active` | `CenteredSideValueBoxTransform`, `ValueBoxTransform.Sided` |
| `get_value(host, level, pos)` / `set_value(host, level, pos, value)` | Read the clamped value (`None` without a registered block entity) / write a clamped, snapped value; `Result<i32, SettingsError>` | `ScrollValueBehaviour.getValue`, `setValue` |
| `spec_of(block)` | The registered spec, if any | — |
| `DATA_KEY` (`"ScrollValue"`), `MAX_BOARD_COLUMNS` (`1024`) | Saved data key and largest board span | `ScrollValueBehaviour` NBT key |
| `SettingsError` | `InvalidId`, `ReservedNamespace`, `ActsAsCreate`, `ConflictingRole`, `InvalidRange`, `InvalidStep`, `InvalidDefault`, `InvalidMilestone`, `InvalidPlacement`, `BoardTooLarge`, `NotRegistered`, `Unavailable` | — |

## Registration

Call `register_scroll_value` from `Hooks::register` **on both sides**, after declaring the block and its block
entity type. Re-registering the same block replaces its spec. The block id must be a valid `namespace:path` outside
`create:` and `minecraft:`; malformed ids, reserved namespaces, blocks acting as one of Create's (`acts_as`), and
blocks with another addon role are refused. Roles that may not also be a settings block are an `acts_as` block, a
kinetic part or forwarder, a belt processor, a Redstone Link, a spouting target, a railway edge point, a bogey, a
track material, a rope pulley family member, an encased pole, a bracket or a girder; those registrations also refuse
a block already registered here.

The spec is validated at registration:

- `min <= max`; `step > 0`; `default` in `min..=max` and on the grid `min + k * step`.
- `milestone > 0`; the board spans `(max - min) / step` columns, which must be at most `MAX_BOARD_COLUMNS`.
- The placement's south offset has finite coordinates and its scale is finite and positive.

```rust
use create::api::settings::{ScrollValueSpec, ValueBoxPlacement, register_scroll_value};

// Inside Hooks::register, on both sides, after declaring the block entity type:
let kind = r
    .block_entity_type("mymod:vendor")
    .blocks(&["mymod:vendor"])
    .build();
register_scroll_value(
    "mymod:vendor",
    ScrollValueSpec::new("Price", 0, 100, 10, 5)
        .with_milestone(10)
        .with_formatter(|v| format!("${v}"))
        .with_placement(
            ValueBoxPlacement::centred()
                .with_south_offset([0.5, 0.5, 15.5 / 16.0])
                .with_scale(0.4),
        ),
)?;
```

The value is an `i32` stored in the block entity's compound data under `DATA_KEY` (`"ScrollValue"`). A missing entry
reads `default`; a non-numeric entry reads as `0` clamped to the spec, as Java's `getInt` does. `get_value` and
`set_value` need the block state and block entity to exist. `set_value` clamps to `min..=max` and snaps **downward**
onto the step grid from `min`, returns the stored value, writes nothing and runs no callback when the value is
already there, otherwise stores the value, runs the change callback and syncs the block entity. Ranges whose `max`
is not on the step grid have `min + columns * step` as their highest reachable value.

## Value box, board and callbacks

The value box is drawn, hovered and right-clicked through Create's value-box interaction (`ValueSettingsInputHandler`,
`ValueSettingsClient`, `ValueSettingsScreen`, `TextValueBox`):

- **Placement:** `ValueBoxPlacement::centred()` is `[0.5, 0.5, 15.5 / 16.0]` south at scale `0.5`. `south_offset` is
  the box centre on the block's south side and is turned to the other sides the same way Create's sided transform
  turns it; `scale` scales the drawn frame, value text and hit box. The hit test measures the 3D distance from the
  face hit to the box centre against `scale / 2`, so an offset further inside the block than `scale / 2` from the face
  cannot be hit. `with_side_active`
  limits the sides that show the box. `with_active` and `with_requires_wrench` hide and disable it per block state,
  properties, data, current value and held wrench (`onlyActiveWhen`, `onlyVisibleWithWrench`). Sneaking and holding a
  clipboard also bypass the value box, as for Create's blocks.
- **Board:** holding use or right-clicking on the box opens Create's board with one `"Value"` row, columns `0` to
  `(max - min) / step`, and a milestone every `milestone` columns. The title is the spec's `label` as given (it is not
  translated). Picking a column maps it through `value_at_column`; choosing the current value changes nothing and
  plays no sound, a change runs the change callback and plays Create's feedback sounds. The board starts on the
  server's synced value and follows updates while the wheel has not moved the pick.
- **Value text:** looking at a block with an active box on the looked-at side shows the formatted value on the box
  (`ScrollValueRenderer` / `TextValueBox`), in white with Create's outline. The server syncs the value on look and on
  change, so clients without their own copy of a setting see it.
- **Formatting:** `with_formatter` formats the board text and value-box text; without one, Create's grouped whole
  numbers (`1,000`) are used.
- **Callbacks:** `with_on_change` runs on the server with a `ValueChange` context (`host`, `host_mut`, `level`, `pos`,
  `old_value`, `new_value`) after the new value is stored and before the block entity is synced. `with_on_short_interact`
  runs on a short click of the box with a `ShortInteract` context (`host`, `host_mut`, `level`, `pos`, `player`,
  `value`, `holding_wrench`); `set_value` from it updates the value and its callback. A fake player's short click
  without a short callback runs the block's own use (`use_item_on`, then `use_without_item` when empty); a real short
  packet without one does nothing beyond answering with the current value.
- **Clipboard:** the clipboard copies the block's setting under `clipboard_key` (default `"Settings"`) as
  `{Value: column, Row: 0}`, and pastes it back through the normal placeholder flow, including the sound on a change.
  Right-clicking the box with a clipboard copies it, left-clicking a block with a matching tag pastes it, and the
  clipboard hover tip names copy and paste when a matching tag is held.

## Limits

This slice ports one integer `ScrollValueBehaviour` per block with Create's one-row board. Not exposed: option boards
and icons boards (`ScrollOptionBehaviour`), multiple rows or custom row labels, dynamic milestone intervals, custom
`ValueBox` contents such as item icons, arbitrary `ValueBoxTransform` geometry beyond a centred side box with an
offset, scale and side predicate, translation keys for the label, client-side change or short-click callbacks, custom
feedback sounds, multiple settings on one block, and `ValueSettingsBoard`/screen extensions. The block's model, drops,
saving its own other data and its block entity's sync handler are the addon's own.
