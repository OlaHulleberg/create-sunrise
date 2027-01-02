<p align="center">
  <img src="docs/media/banner.webp" alt="Create for Sunrise: a copper locomotive on a stone viaduct at sunset beside a Create factory and windmill" width="100%">
</p>

<p align="center">
  <a href="#install"><b>Install</b></a> ·
  <a href="#documentation"><b>Docs</b></a> ·
  <a href="CONTRIBUTING.md"><b>Contributing</b></a>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-MIT-E2AC52" alt="Licence: MIT"></a>
  <a href="https://modrinth.com/mod/create"><img src="https://img.shields.io/badge/Create-6.0.11-966828" alt="Create 6.0.11"></a>
  <a href="https://playsunrise.net"><img src="https://img.shields.io/badge/runs%20on-Sunrise%20(Minecraft%2026.3)-F0795A" alt="Runs on Sunrise, Minecraft 26.3"></a>
</p>

# Create for Sunrise

**[Create](https://github.com/Creators-of-Create/Create) 6.0.11, ported to native Rust.** A native mod for
Sunrise. No Java at build time or play time, and no mixins.

- **[Sunrise](https://playsunrise.net)** ([GitHub](https://github.com/sunrise-org/sunrise)): works now.
- **Horizon**: [Create for Horizon](https://github.com/atlas-jedi/create-for-horizon), a fork maintained by
  [André Pestana Silva](https://github.com/atlas-jedi).

Create is the mod by the Create Team: shafts and cogs, belts and presses, contraptions and trains. This port
brings it to Minecraft 26.3 in Rust. It is built on the game's mod SDK (`mod_api`) and nothing else.

<table>
  <tr>
    <td width="50%"><img src="docs/media/readme/panel-machines.avif" alt="A Create factory hall with belts, mechanical arms, presses, mixers on blaze burners, a chain conveyor carrying packages and a display board"></td>
    <td width="50%"><img src="docs/media/readme/panel-trains.avif" alt="A copper-and-brass locomotive on large bogeys on a stone viaduct, a harbour crane and windmill behind"></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/media/readme/panel-kinetics.avif" alt="An eight-bladed windmill turning on a tall tower against the sunset"></td>
    <td width="50%"><img src="docs/media/readme/panel-world.avif" alt="Aerial view of a coastal Create works: a train leaving along the viaduct, a slewing crane, the hall, a windmill and water wheels"></td>
  </tr>
</table>

## What works

Every subsystem of Create is ported to the mod API. Highlights:

- **Kinetics.** Shafts, cogs, gearboxes, belts, water wheels, windmills, steam engines, gauges.
- **Logistics.** Funnels, chutes, tunnels, mechanical arms, ejectors, filters, item hatches.
- **Processing.** Presses, mixers and basins, blaze burners, saws, millstones, crushing wheels, deployers, fans.
- **Fluids.** Pumps, pipes, tanks, spouts, item drains, honey and chocolate.
- **Contraptions.** Bearings, pistons, pulleys, gantries, elevators, minecart contraptions, with their actors.
- **Trains.** Tracks and girder curves, stations, schedules, signals, bogeys and train controls.
- **Packages and stock.** Packagers, frogports, postboxes, chain conveyors, stock tickers, factory gauges, shops.
- **Redstone and display.** Redstone links, smart observers, display links and boards, nixie tubes.
- **Equipment.** Wrench, goggles, backtank and diving gear, potato cannon, extendo grip, toolboxes, worldshaper,
  Crafting Blueprint.
- **Schematics.** Schematic tools, the schematic table and schematicannon.
- **Advancements.** Create's advancement tree, awarded where Create awards them.
- **Settings.** Create's rules and a player's own choices, in Create's own files ([docs/settings.md](docs/settings.md)).
- **Ponder.** Hold W over an item for Create's animated guides: shafts, cogs, belts, gearboxes, water wheels, gauges
  and more of kinetics so far, 20 scenes. The rest are on their way: [#898](https://github.com/OlaHulleberg/create-sunrise/issues/898).
- **Commands.** `/create`, or `/c`: find, reach or remove trains, clone and glue areas, couple carts, and more.

Some things need API that the game doesn't have yet, so they are left out for now. Examples: a thrown
package as Create's own entity, potato cannon shots seen from far away, and culling between different glass kinds.
The full list: **[API_GAPS.md](API_GAPS.md)**.

## Install

> [!NOTE]
> Create's textures, models and sounds are All Rights Reserved, so they are not in this repository. Your own
> machine downloads Create's official jar from Modrinth, where the Create Team publishes it, and checks it
> against the hash pinned here; the game reads Create's assets from it by id. This repository ships MIT data,
> asset references and the port's own assets, never the jar or its protected assets.

You need **the Sunrise launcher**, from [playsunrise.net/download](https://playsunrise.net/download), and a
Minecraft: Java Edition account. Play once so the launcher has an instance. Then:

```sh
git clone https://github.com/OlaHulleberg/create-sunrise.git
cd create-sunrise

# Build the mod into your instance, then play. Playing downloads Create's official jar from Modrinth
# and checks its SHA-512.
sunrise-launcher native-build create --instance "My Instance" --trust-native-code
sunrise-launcher play --instance "My Instance" --allow-jar-downloads
```

Or start the instance from the launcher's window: it asks before downloading Create's jar into the instance.
Native mods run with your rights, which is why the launcher asks for `--trust-native-code`.

> [!NOTE]
> The port follows Create 6.0.11's source. Its assets come from the newest published jar, 1.21.1-6.0.10
> (6.0.11 isn't released yet); the two differ in only two textures.

> [!WARNING]
> Back up a world of Create for Java before you open it here. Its blocks are read once and saved as the port's; what
> the game has no place for (another mod's items, say) is left out, named once in the log, and can't be brought back.
> Take moving structures apart in Create for Java first (on pistons, bearings, gantries, elevators and minecarts): one
> that is assembled as you open the world here is lost. A minecart's structure kept as an item can be placed on a rail.
> Its railway's tracks, stations with their names, signals and observers come along, a station as you first come near it.
> So do its trains, whole and where they stood, each as you first come near it: with their cargo, mobs, schedule and the
> place in it, and they drive on. Players have to sit down again. A train needs its track to be known here: one that finds no way
> to a station does once somebody has been along the track. In a world opened here with an older version of this mod
> already, a train comes standing, its schedule paused, and only if its track is there (one that had crashed needs none) and nothing stands in its way; else it waits, and the log says why.
> What else isn't read is listed in [#1493](https://github.com/OlaHulleberg/create-sunrise/issues/1493).

> The pin is the interim Sunrise Dev build `814d486` (a test build with no stable mod API). Its official signed SDK
> (`sdk-814d486a73389a36d02a4e5b1e04e43edd13a439`) is fetched automatically by `cargo sunrise-mod`. In-game results on this build are in [VALIDATION.md](VALIDATION.md).

## See it running

Every capture is in game on Sunrise, with every machine running. Nothing is painted over.

<table>
  <tr>
    <td width="50%"><img src="docs/media/readme/anim-factory.webp" alt="Belts, mechanical arms, mixers and presses working in a factory hall"><br><sub>The factory at work</sub></td>
    <td width="50%"><img src="docs/media/readme/anim-train-arrival.webp" alt="A train arriving over a viaduct"><br><sub>A train on its schedule</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/media/readme/anim-windmill.webp" alt="Windmill sails turning"><br><sub>Windmill bearing</sub></td>
    <td width="50%"><img src="docs/media/readme/anim-water-wheel.webp" alt="A large water wheel turning in a stream"><br><sub>Water wheel and gearing</sub></td>
  </tr>
</table>

<table>
  <tr>
    <td width="50%"><img src="docs/media/readme/sunset-line.webp" alt="A train on a viaduct at sunset beside a factory and windmill"></td>
    <td width="50%"><img src="docs/media/readme/approach.webp" alt="A railway viaduct leading to a factory and windmill"></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/media/readme/locomotive.webp" alt="A Create locomotive on large bogeys, head-on"></td>
    <td width="50%"><img src="docs/media/readme/factory-floor.webp" alt="A mechanical arm moving items from a belt to depots"></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/media/readme/water-wheel.webp" alt="A large water wheel in a stream beside a factory"></td>
    <td width="50%"><img src="docs/media/readme/gearworks.webp" alt="Cogwheels and large cogwheels meshing to drive a press line"></td>
  </tr>
</table>

<sub>Sunrise, Minecraft 26.3, HUD hidden. Screenshots show Create's textures and models, © the Create Team.</sub>

## Build from source

Install Rust 1.99.1 with the `wasm32-unknown-unknown` target and the signed `cargo sunrise-mod` tool from the
SDK release for `[native] sunrise` in [create/sunrise-mod.toml](create/sunrise-mod.toml). Follow Sunrise's
[tool installation guide](https://github.com/sunrise-org/sunrise/blob/814d486a73389a36d02a4e5b1e04e43edd13a439/docs/modding/src/start/install-tool.md),
setting `RELEASE=sdk-814d486a73389a36d02a4e5b1e04e43edd13a439` to install and verify that release's tool.

```sh
rustup toolchain install 1.99.1 --target wasm32-unknown-unknown
```

```sh
cd create && cargo sunrise-mod check        # fetches the pinned SDK into create/.sunrise/, then checks
```

`native-build` (see [Install](#install)) turns the checkout into a playable mod.
After a change to Create's data, regenerate the committed tables and declarations from a Create checkout:

```sh
cd tools/create-data && cargo run -- compile --create /path/to/Create --out ../..
cargo run -- ponder --create /path/to/Create --out ../..    # Ponder's scenes
```

### Validation

```sh
cd create
cargo +1.99.1 fmt --check
cargo +1.99.1 clippy --all-targets -- -D warnings
cargo +1.99.1 test                      # the glue's tests
cargo +1.99.1 test -p create-engine     # the engine's tests
cargo sunrise-mod check                 # Sunrise's package rules, then cargo check for the pinned build
cd src/engine                           # the engine crate's own format and lints
cargo +1.99.1 fmt --check
cargo +1.99.1 clippy --all-targets -- -D warnings
cd ../../../tools/create-data
cargo +1.99.1 fmt --check
cargo +1.99.1 clippy --locked --all-targets -- -D warnings
cargo +1.99.1 test --locked
```

The latest results, and what was tried in game: [VALIDATION.md](VALIDATION.md).

### Layout

```text
create/                 The native mod: what the launcher builds
  sunrise-mod.toml      Identity and the pinned Sunrise build
  src/lib.rs            The one `impl Hooks`, handing each hook to every subsystem
  src/glue/             The game glue on the mod API, one module per subsystem
  src/engine/           create-engine: Create's rules as plain Rust, no game types
  data/, assets/        Generated block, item and fluid declarations
tools/create-data/      compile: tables; registry: MIT overlays and asset references; ponder: scenes
tools/create-fuzz/      Differential fuzzer: the engine against Create's Java (development only)
docs/                   Architecture and README media
```

## Documentation

- [docs/architecture.md](docs/architecture.md): how the mod is put together, and how to add to it.
- [docs/settings.md](docs/settings.md): Create's settings: the files, who they count for, and which are left out.
- [docs/addon-api.md](docs/addon-api.md): how other mods use `create::api`; the plan for what comes next is on #814.
- [API_GAPS.md](API_GAPS.md): what the port still needs from Sunrise's mod API.
- [VALIDATION.md](VALIDATION.md): what was checked, on which build, and what was not.
- [tools/create-fuzz](tools/create-fuzz/README.md): how the engine is compared with Create's Java.

## Licences

This repository is [MIT](LICENSE). It translates Create's code and compiles its data, which are MIT too.

Create's textures, models and sounds are All Rights Reserved, © the Create Team. They are not in this
repository and are never shipped from it: they come from Create's official jar. Details:
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

This is an unofficial port. Create is made by [the Create Team](https://github.com/Creators-of-Create).

## Contributing

Issues and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first. In short:

- Sign off every commit (`git commit -s`, the [Developer Certificate of Origin](https://developercertificate.org)).
- Say in the pull request if AI tools helped write it.
- Never commit Create's assets.
