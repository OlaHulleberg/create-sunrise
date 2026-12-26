# Settings

The port reads Create's settings from files with Create's names, sections and keys, so a server's file from Create can
be taken along. Each value has its default, its range and Create's comment in the file.

| File | What it holds |
|---|---|
| `config/create-server.toml` | The rules: stress, speeds, sizes, ranges, trains, recipes, the schematicannon |
| `<world>/serverconfig/create-server.toml` | The same for one world. If it is there, the one in `config/` doesn't count for that world |
| `config/create-client.toml` | What a player chooses for themselves: tooltips, the goggle overlay, sounds, the camera on trains |

- A change counts within seconds of the file being saved, with the world open.
- On a server the server's rules count. Players' goggles, tooltips and ranges go by them, also after a change; the
  `create-server.toml` on a player's own machine counts only in worlds they open themselves.
- A number outside its range counts as the nearest one allowed. A value of the wrong kind, or too
  large for a number, counts as Create's default. So does one that is missing: an empty or half-written file brings
  Create's values until it is whole again.
  Both, and names the port doesn't know, are named in the log (on a server, `logs/latest.log`). The file isn't rewritten.
- There is no screen for the settings yet.

## What the port has no rule for

These settings of Create are not in the port's files, and are passed over in a file taken along from Create.

| Setting | Why |
|---|---|
| `bulkPressing`, `bulkCutting` | The port's press and saw take one item of a stack at a time |
| `vaultCapacity` | A container's slots are fixed as its block is registered ([API_GAPS.md](../API_GAPS.md)) |
| `poweredTrainTopSpeed`, `poweredTrainTurningTopSpeed`, `poweredTrainAcceleration` | The port's trains take no fuel |
| `ignoreDeployerAttacks` | The port doesn't choose which mobs turn on a deployer |
| `stabiliseStableContraptions` | The port keeps a bearing upright only on what turns, and on carts |
| `syncPlayerPickupHitboxWithContraptionHitbox` | A mixin of Create's into how players pick items up |
| `disableWorldGen` | Not done yet: the ores come without Create's `config_filter` step, which a placement modifier of the port could be |
| `filterItemRenderDistance` | A slot's item is drawn as far as its block's other parts |
| `honey`, `chocolate` | The port's honey and chocolate have no fog |
| `mainMenuConfigButtonRow` and `OffsetX`, `ingameMenuConfigButtonRow` and `OffsetX` | No button in the menus yet |
| `showTrackGraphOnF3`, `showExtendedTrackGraphOnF3` | No debug drawing of the track graph |
| `ignoreFabulousWarning`, `explainRenderErrors` | Warnings about drawing the port doesn't do |
| `allowCastingBySpout`, `displayLogStrippingRecipes`, `syncRecipeViewerSearch`, `showTrainMapOverlay`, `trainMapColorTheme` | For other mods |

## In the code

`create_engine::config` has the one table: name, default, range and comment, the structs `Server` and `Client` made from
it, and the reading and writing of the files. The engine's functions are handed the `Server` they need. `glue/config.rs`
registers the files (`Registrar::register_config`) and keeps who goes by what:

| Call | Answers |
|---|---|
| `config::rules()` | On the server: the rules of the open world |
| `config::told()` | On the client: what its server said it goes by, in single player too |
| `config::in_force()` | Either, where the code runs on both sides |
| `config::client()` | The player's own choices |

A joining player is told all that differs from Create's defaults, and again after each change. Read a rule where it is
used; don't keep it, or a change won't reach it. What a machine worked out from a rule is set again in
`CreateWorld::configure`.
