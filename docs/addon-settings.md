# Settings widgets (`create::api::settings`)

Use `create::api::settings` to give an addon block one or [more](#several-settings-on-one-block) integer scroll-value
settings (`ScrollValueBehaviour`) with
Create's value box, hover tip, settings board (one row, or the creative motor's speed board for
`ScrollValueSpec::kinetic`), value text and clipboard copy/paste. The addon keeps its own
block entity and rules; Create draws and hit-tests the box, opens the board, runs the registered callbacks and stores
the value in the block entity's data.

| Item | What it is | Create anchor |
|---|---|---|
| `register_scroll_value(r, block, &kind, spec)` | Registers or replaces the setting of `block`, whose block entity type is `kind`; `Result<(), SettingsError>` | `ScrollValueBehaviour` registration |
| `ScrollValueSpec::new(label, min, max, default, step)` | Range, default, step and label; chain `.with_milestone`, `.with_requires_wrench`, `.with_placement`, `.with_formatter`, `.with_active`, `.with_on_change`, `.with_on_short_interact`, `.with_clipboard_key`, `.with_data_key`, `.with_row`, `.with_board_formatter` | `ScrollValueBehaviour` constructor, `createBoard`, `onlyActiveWhen`, `onlyVisibleWithWrench`, `formatValue`, `whenScrollValueChanged`, `onShortInteract`, `getClipboardKey` |
| `ScrollValueSpec::kinetic(label, min, max, default)` | A signed speed setting, as the creative motor's; the same `.with_…` methods | `KineticScrollValueBehaviour`, `between` |
| `ScrollValueSpec::options(label, clipboard_key, options)` | A pick from a list of `SettingOption::new(name, column, row)`, on a board of icons; the same `.with_…` methods | `ScrollOptionBehaviour`, `INamedIconOptions` |
| `spec.value_in(&data)` | The setting's value in a block entity's data, for a kinetic part's `PartFn` | `ScrollValueBehaviour.getValue` |
| `ValueBoxPlacement::centred()` | Create's centred side box: `.with_south_offset`, `.with_scale`, `.with_side_active`, `.with_shift`, `.with_turn` | `CenteredSideValueBoxTransform`, `ValueBoxTransform.Sided` |
| `get_value(host, level, pos)` / `set_value(host, level, pos, value)` | Read the clamped value (`None` without a registered block entity) / write a clamped, snapped value; `Result<i32, SettingsError>` | `ScrollValueBehaviour.getValue`, `setValue` |
| `spec_of(block)` | The registered spec, if any | — |
| `get_value_of(host, level, pos, key)`, `set_value_of(host, level, pos, key, value)`, `spec_of_key(block, key)` | The same for the setting kept under `key` | a behaviour's own `BehaviourType` |
| `DATA_KEY` (`"ScrollValue"`), `MAX_BOARD_COLUMNS` (`256`) | Saved data key and largest board span (Create's widest board, the creative motor's) | `ScrollValueBehaviour` NBT key, `KineticScrollValueBehaviour` board |
| `SettingsError` | `InvalidId`, `ReservedNamespace`, `ActsAsCreate`, `ConflictingRole`, `InvalidRange`, `InvalidStep`, `InvalidDefault`, `InvalidMilestone`, `InvalidPlacement`, `BoardTooLarge`, `InvalidOptions`, `InvalidDataKey`, `NotRegistered`, `Unavailable` | — |

## Registration

Call `register_scroll_value(r, block, &kind, spec)` from `Hooks::register` **on both sides**, after declaring the
block and its block entity type `kind`. The value lives in that block entity, so `kind` must list `block`
(`.blocks(&[block])`): the registrar can't check the type's block list, and a block placed without a block entity of
its own shows no value box, and `get_value` and `set_value` find nothing there. Several blocks may share one `kind`.
Re-registering the same block replaces its spec and type; a spec with another data key [adds a
setting](#several-settings-on-one-block).

The block id must be a valid `namespace:path` outside `create:` and `minecraft:`; malformed ids, reserved namespaces,
blocks acting as one of Create's (`acts_as`) and Create's kinetic block entity type (or that of a block acting as one of
Create's) are refused (`ActsAsCreate`), except a [pump that turns by
itself](addon-alias-options.md#a-pump-that-turns-by-itself-aliasoptionswith_own_speed). So are blocks or block entity
types with another addon role (`ConflictingRole`), except a kinetic part ([below](#a-setting-on-a-kinetic-part)) and a
[hinge](addon-hinge.md) ([below](#settings-on-a-hinge)). Roles
that may not also be a settings block or share its type are an `acts_as` block, a kinetic forwarder, a belt processor, a
Redstone Link, a spouting target, a railway edge point, a bogey, a track material, a rope pulley family member, an
encased pole, a bracket or a girder; those registrations also refuse a block or type already registered here.

The spec is validated at registration:

- `min <= max`; `step > 0`; `default` in `min..=max` and on the grid `min + k * step`.
- `milestone > 0`; the board spans `(max - min) / step` columns, which must be at most `MAX_BOARD_COLUMNS` (`256`, the
  creative motor's board).
- The placement's south offset has finite coordinates and its scale is finite and positive.

```rust
use create::api::settings::{ScrollValueSpec, ValueBoxPlacement, register_scroll_value};

// Inside Hooks::register, on both sides, after declaring the block entity type:
let kind = r
    .block_entity_type("mymod:vendor")
    .blocks(&["mymod:vendor"])
    .build();
register_scroll_value(
    r,
    "mymod:vendor",
    &kind,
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

## A setting on a kinetic part

A block registered with `create::api::kinetics::register_part` may have a setting too, registered before or after it, as
a `KineticBlockEntity` in Java has a `ScrollValueBehaviour`. The part reads the value from its data, and the change
callback has Create look at the part again (`updateGeneratedRotation`):

```rust
use create::api::kinetics::{self as ck, KineticPart};
use create::api::settings::{ScrollValueSpec, register_scroll_value};

fn speed() -> ScrollValueSpec {
    ScrollValueSpec::kinetic("Generated Speed", -256, 256, 16).with_on_change(|change| {
        let (level, pos) = (change.level(), change.pos());
        ck::refresh(change.host(), level, pos);
    })
}

// In the block's PartFn:
let rpm = speed().value_in(query.data) as f32;
```

- **`kinetic`** is the creative motor's setting (`KineticScrollValueBehaviour`): the board has a counter-clockwise row
  (positive values) and a clockwise one (negative values), always 256 columns wide with a milestone every 32. The first
  column is 1, never 0. A pick past `min..=max` is set to its end, so one on the clockwise row of `0..=64` sets 0. The
  value box shows the magnitude, and the board its own text whatever the formatter. The range must lie within
  `-256..=256` and has no step.
- **Clipboard:** its key is `"Speed"`, with the magnitude and the row, so a speed is copied between an addon's motor
  and Create's.
- **Any other setting works as well** (`ScrollValueSpec::new`): a stress figure, a ratio.
- **`with_shift`** moves the box from where the south offset puts it, for each side and state
  (`ValueBoxTransform.getLocalOffset`): the creative motor's lies a pixel back from its shaft.
- **Clients:** Create's update tag for a kinetic part carries `ScrollValue`, or each setting's data key, beside its own
  keys, so a `PartFn` reads the same value there. A block entity sending its own tag starts from `synced_keys`, which
  doesn't have them: insert `DATA_KEY` and the others too.
- **Schematics:** a printed part turns at its printed setting at once.
- **Data written past Create** (`/data merge`, another mod) doesn't run the change callback: the part keeps its figures
  until something calls `refresh` for it.

## Several settings on one block

From the release after `6.0.11-0.2.13`, a block may have several settings, as a `SmartBlockEntity` has several
behaviours. Call `register_scroll_value` once for each, every spec with a data key of its own:

```rust
use create::api::settings::{ScrollValueSpec, ValueBoxPlacement, register_scroll_value};
use mod_api::Direction;

let centred = ValueBoxPlacement::centred();
let speed = ScrollValueSpec::kinetic("Speed", -256, 256, 32)
    .with_placement(centred.with_side_active(|side, _| side == Direction::North));
let angle = ScrollValueSpec::new("Max Angle", 0, 180, 90, 1)
    .with_data_key("MaxAngle")
    .with_milestone(5)
    .with_row("°")
    .with_board_formatter(|v| format!("{v}°"))
    .with_placement(centred.with_side_active(|side, _| side == Direction::Up));
for spec in [speed, angle] {
    register_scroll_value(r, "mymod:servo", &kind, spec)?;
}
```

- **The data key** is where the value is kept in the block entity's data: in Java, the key the behaviour's own `write`
  and `read` name. A spec without one is kept under `DATA_KEY`, so at most one of a block's settings can do without.
  `get_value`, `set_value` and `spec_of` are about that one, and `get_value_of`, `set_value_of` and `spec_of_key` about
  the one under a key. `spec.value_in(&data)` reads its own spec's key.
- **Refused** with `InvalidDataKey`: an empty key, those of every block entity (`id`, `x`, `y`, `z`, `components`), any in
  `create:`, and those Create keeps in a kinetic part's or a hinge's data (`Speeds`, `Theory`, `Over`, `Gen`, `Freezes`,
  `KineticState`, `Contraption`, `Actors`, `LastException`, `HingeContraption`). A pump that turns by itself can't use
  the keys Create's pump saves or sends either (`Owner`, `Connections`, `Flow`): `InvalidDataKey`, or `AlreadyRegistered`
  from `acts_as_with` when the setting came first. Nothing checks a key against the addon's own.
- **Registering a key again** replaces that spec and leaves the others. All of a block's settings are kept in one block
  entity, so the type of the last call is every setting's.
- **Boxes:** each setting has its own sides, activity, board and callbacks. On a side with several boxes all are drawn,
  and where two lie over each other the one registered first takes the click, as the first behaviour does in Java. A
  press that leaves the box it began on is given up.
- **Predicates:** `query.value` is the setting's own value. The block's other settings are in `query.data` on both sides,
  as far as the side knows them; read them with their spec's `value_in`.
- **Clipboard:** each is copied under its own clipboard key, and each takes what a clipboard holds under it. Of settings
  sharing a key, as numbers do unless given another, the last registered is copied, as in Java, and all of them whose
  box is active take it.
- **A block placed before a setting was added** has no value for it, and reads its default.
- **A panic** in a callback drops the setting it belongs to and leaves the block its others.

`with_row` names a number board's row, `"Value"` unless set, and `with_board_formatter` gives the board a text the value
box doesn't have (`createBoard`'s `rows` and `ValueSettingsFormatter`), as a servo's lower end, `-90°` on the board and
`90` on the box. Neither changes a speed's board or one of options.

## Settings on a hinge

From the release after `6.0.11-0.2.13`, a [hinge](addon-hinge.md) may have settings, registered before or after
`hinge::register`, as Create's bearing has its movement mode. They can be changed while the structure is assembled.
Create's update tag for the hinge carries every setting's data key.

## A pick from a list

From the release after `6.0.11-0.2.11`, `ScrollValueSpec::options` is Create's setting with named options
(`ScrollOptionBehaviour`), as a mechanical bearing's movement mode or a brass tunnel's distribution:

```rust
use create::api::settings::{ScrollValueSpec, SettingOption};

let spec = ScrollValueSpec::options(
    "Loader Mode",
    "LoaderMode",
    vec![
        SettingOption::new("Always load", 3, 1),
        SettingOption::new("Load when powered", 4, 5),
    ],
);
```

- The value is the option's index in the list. It is `0` before one is picked; set `spec.default` for another.
- `SettingOption::new` takes the option's name, a translation key of the client's or the text itself, and the column and
  row of its icon on Create's icon sheet (`AllIcons`, `create:textures/gui/icons.png`: 16 by 16 icons, counted from 0). An
  icon of the addon's own can't be used. Those of Create's own options:

  | Icons | Column, row |
  |---|---|
  | `I_REFRESH` (clockwise), `I_ROTATE_CCW` | `3, 1`; `4, 5` |
  | `I_ROTATE_PLACE`, `I_ROTATE_PLACE_RETURNED`, `I_ROTATE_NEVER_PLACE` | `6, 1` to `8, 1` |
  | `I_MOVE_PLACE`, `I_MOVE_PLACE_RETURNED`, `I_MOVE_NEVER_PLACE` | `9, 1` to `11, 1` |
  | `I_CART_ROTATE`, `I_CART_ROTATE_PAUSED`, `I_CART_ROTATE_LOCKED` | `12, 1` to `14, 1` |
  | `I_TUNNEL_SPLIT`, `_FORCED_SPLIT`, `_ROUND_ROBIN`, `_FORCED_ROUND_ROBIN`, `_PREFER_NEAREST`, `_RANDOMIZE`, `_SYNCHRONIZE` | `4, 3` to `10, 3` |
  | `I_ARM_ROUND_ROBIN`, `I_ARM_FORCED_ROUND_ROBIN`, `I_ARM_PREFER_FIRST` | `4, 4` to `6, 4` |
  | `I_HOUR_HAND_FIRST`, `I_MINUTE_HAND_FIRST`, `I_HOUR_HAND_FIRST_24` | `5, 5` to `7, 5` |
- The board shows the options' marks with the icon and the name of the one under the cursor, and the value box the icon of
  the one picked. `with_formatter` and `with_milestone` change nothing.
- The clipboard key is the simple name of the options' enum in Java. Settings with the same key paste onto each other
  by index, so a key of Create's (`"RotationMode"`) shares with Create's blocks. A pasted index past the last option
  picks the last one.
- An option takes 10 GUI pixels of the board, as in Java: a screen 427 wide (1280 at GUI scale 3) shows about 40. More
  can still be picked, off the screen. At most 257 are taken (`BoardTooLarge`).
- An empty list is refused with `InvalidRange`, and an icon off the sheet, or a changed range or step, with
  `InvalidOptions`.

## Value box, board and callbacks

The value box is drawn, hovered and right-clicked through Create's value-box interaction (`ValueSettingsInputHandler`,
`ValueSettingsClient`, `ValueSettingsScreen`, `TextValueBox`):

- **Placement:** `ValueBoxPlacement::centred()` is `[0.5, 0.5, 15.5 / 16.0]` south at scale `0.5`. `south_offset` is
  the box centre on the block's south side and is turned to the other sides the same way Create's sided transform
  turns it; `scale` scales the drawn frame, value text and hit box. The hit test measures the 3D distance from the
  face hit to the box centre against `scale / 2`, so an offset further inside the block than `scale / 2` from the face
  cannot be hit. `with_side_active`
  limits the sides that show the box. From the release after `6.0.11-0.2.13`, `with_turn` turns the drawn box about the
  vertical axis, in degrees (`ValueBoxTransform.rotate`): on the top and bottom, Create's bearings turn theirs by their
  facing. `with_active` and `with_requires_wrench` hide and disable it per block state,
  properties, data, current value and held wrench (`onlyActiveWhen`, `onlyVisibleWithWrench`). On the server an
  inactive box takes no pick, short click or clipboard paste: nothing is written and no callback runs. Sneaking and
  holding a clipboard also bypass the value box, as for Create's blocks.
- **Board:** holding use or right-clicking on the box opens Create's board with one row (`"Value"`), columns `0` to
  `(max - min) / step`, and a milestone every `milestone` columns. The title is the spec's `label`: a translation key
  of the client's, or the text itself. Picking a column maps it through `value_at_column`; choosing the current value changes nothing and
  plays no sound, a change runs the change callback and plays Create's feedback sounds. The board starts on the value
  the server last sent (see [Client and server](#client-and-server)) and follows updates while the wheel has not moved
  the pick.
- **Value text:** looking at a block with an active box on the looked-at side shows the formatted value on the box
  (`ScrollValueRenderer` / `TextValueBox`), in white with Create's outline. The server sends the value while the block
  is looked at, so clients without their own copy of a setting see it.
- **Formatting:** `with_formatter` formats the board text and value-box text; without one, Create's grouped whole
  numbers (`1,000`) are used.
- **Callbacks:** `with_on_change` runs on the server with a `ValueChange` context (`host`, `host_mut`, `level`, `pos`,
  `old_value`, `new_value`) after the new value is stored and before the block entity is synced. `with_on_short_interact`
  runs on a short click of the box with a `ShortInteract` context (`host`, `host_mut`, `level`, `pos`, `player`,
  `value`, `holding_wrench`); `set_value` from it updates the value and its callback. `holding_wrench` is worked out
  on the server from the player's main hand (Create's wrench or a registered one), for real and fake players alike,
  never taken from the client. A fake player's short click
  without a short callback runs the block's own use (`use_item_on`, then `use_without_item` when empty); a real short
  packet without one does nothing beyond answering with the current value.
- **Clipboard:** the clipboard copies the block's setting under `clipboard_key` (default `"Settings"`) as
  `{Value: <value>, Row: 0}`: the value itself, not its board column (`ScrollValueBehaviour.writeToClipboard`). A paste
  needs both entries, reads `Value` as a value, clamps it into `min..=max` and snaps it down onto the step grid, then
  sets it as a board pick does (change callback, sync and feedback sound on a change; refused on an inactive box). So a
  value copied from an addon block pastes onto another addon block with a different range or step, and onto any of
  Create's blocks that read `Value` under the same key (a weighted ejector's stack size under `"Settings"`), and back.
  Right-clicking the box with a clipboard copies it, left-clicking a block with a matching tag pastes it, and the
  clipboard hover tip names copy and paste when a matching tag is held.

## Client and server

Clients have only what the server sends them. The predicates and formatter run on both sides; `ValueQuery` is filled
from what each side knows:

- **Server:** `data` is the block entity's saved data and `value` the stored value (`default` when none is stored).
- **Client:** `value` is the value Create last sent for the block, clamped to the spec; before one arrives, the value
  in the client's copy of the data, else `default`. Create sends it in answer to the client's question while the block
  is looked at (every half second) or its box is held, **whether or not the box is active**, and to the player who
  picks a value, so a predicate on `query.value` turns the box on or off on clients as on the server. The board opens
  on the same value.
- **Other data:** `data` on a client is its copy of the block entity's data, which holds only what the block entity's
  update tag carries, and the values Create sent of the block's settings. Create attaches no update tag to a settings
  block's type (a kinetic part's and a hinge's have one), and its value packets carry only the values. Any other key an `ActiveFn` or `SideFn` reads (and `ScrollValue` itself, if the addon's
  client code reads it from data) must be synced by the addon: attach a `BlockEntityPart` to `kind` whose
  `block_entity_update_tag` includes those keys, and sync the block entity when they change (see [addon API §3, Syncing
  update tags](addon-api.md#syncing-update-tags-synced_keys)). Block state properties need no syncing.

`get_value` and `set_value` are server functions. The change and short-click callbacks run on the server only.

## Limits

A setting is an integer `ScrollValueBehaviour`, with Create's one-row board or its motor's two rows. A Redstone Link
(`register_link`) can't also have a setting, though in Java an addon may put a `ScrollValueBehaviour` beside a
`LinkBehaviour`: a link owns its block and block entity type here, and combining their parts, saved data and syncing
with a setting's isn't designed yet. Such a block is refused with `ConflictingRole`, either way round; so is a kinetic
forwarder.

A schematic keeps the settings: a printed block has the values it was saved with, each clamped to its spec, as
`SmartBlockEntity.writeSafe` does for Create's own blocks. Nothing else in the block entity's data is printed unless the
block is tagged `create:safe_nbt`. `on_change` doesn't run for a print.

Also not exposed: an option's icon from an addon's own sheet (a subclass of `AllIcons`), more rows than Create's boards have, dynamic
milestone intervals, custom `ValueBox` contents such as item icons, arbitrary `ValueBoxTransform` geometry beyond a
centred side box with an offset, shift, turn, scale and side predicate, client-side change or
short-click callbacks, custom feedback sounds, and `ValueSettingsBoard`/screen
extensions. The block's model, drops,
saving its own other data and its block entity's sync handler are the addon's own.
