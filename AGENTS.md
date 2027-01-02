# Working on the Create native mod

Read [README.md](README.md) and [docs/architecture.md](docs/architecture.md) first.

- The mod is `create/`, built on Sunrise's mod SDK at the build pinned in `create/sunrise-mod.toml`.
- Rules go in the engine (`create/src/engine`); the glue (`create/src/glue`) only reads the world, calls the
  engine and writes back. Only `mod_api` and `create_engine`; no game internals or mixins.
- If the API can't do something, leave it out and record it in [API_GAPS.md](API_GAPS.md). No stubs or shims.
- Never edit generated files by hand (`create/src/engine/src/generated.rs`, `create/data/`, `create/assets/`,
  `create/src/glue/ponder/*.txt`); they come from `tools/create-data` (`compile`, `registry`, `ponder`).
- Never commit Create's All Rights Reserved assets, anything derived from them, the jar itself, binaries or
  `create/.sunrise/`. Draw Create's models by id and sample its textures; never transcribe their numbers. The
  `committed_assets` test allows generated block states and models, item definitions naming models by id, the port's
  atlas declarations, connected-texture rules and shaders, particles naming only vanilla's textures, and Catnip's placement
  indicator in `create/assets`. It refuses copies of the jar's assets when the jar is at hand. Details: [CONTRIBUTING.md](CONTRIBUTING.md).
- Keep the repository MIT: never read or copy NeoForge source or data (LGPL), horizon-rust/horizon at or after
  `fb1135c6` (LGPL), addons under the LGPL or another licence MIT can't take from, or Sunrise's own code and tables.
- Run the checks in [VALIDATION.md](VALIDATION.md) and report honestly what was run and what was tried in game.
