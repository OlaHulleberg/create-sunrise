# Contributing

Issues and pull requests are welcome. Bug reports help most with steps to reproduce, the Sunrise build and the
game log.

## Before you start

Read [docs/architecture.md](docs/architecture.md). Rules go in the engine, the glue only uses `mod_api`, and
missing API goes in [API_GAPS.md](API_GAPS.md) instead of a workaround.

## Comments

Don't write comments unless they are necessary. A doc comment may name the Create class and method a function ports
(`/// DepotBehaviour.setCenteredHeldItem`). Otherwise, comment only what the code can't say: why it does something
non-obvious, such as a Java quirk kept on purpose or a constraint from Sunrise. Don't restate what the code does,
narrate a change, or explain a test step by step; use clear names instead.

## Never commit Create's assets

Create's `src/main/resources/assets` is All Rights Reserved. Don't commit it or anything copied or adapted from it
(textures, models, block states, particles, sounds, translations), nor Create's jar. The game layers the
player's jar under the mod. Draw Create's models by id and sample its textures from the atlas; never write its
geometry, UVs or pixel values into code. Where the mod API can't reference something from the jar, leave it out
and record it in [API_GAPS.md](API_GAPS.md). Create's English UI text
(`src/generated/resources/assets/create/lang/en_us.json`) is MIT and may be used.

A test in `tools/create-data` (`committed_assets`) allows generated block states and models, item definitions
that name models by id, the port's connected-texture rules, atlas declarations and shaders,
particles that name only vanilla's textures, and Catnip's placement indicator under
`create/assets`. When Create's jar is at hand
(`$CREATE_JAR` or the download cache), it refuses any file under `create/assets` or `create/data` that copies one of
the jar's assets, byte for byte or as JSON. Code that copies a model's numbers is for review to catch.

Also don't commit binaries or `create/.sunrise/`.

## Keep it MIT

Derive behaviour from Create's MIT code and data, vanilla's data in the game, or first principles. Never read or copy
NeoForge's source or data (LGPL), horizon-rust/horizon at or after `fb1135c6` (LGPL), or code and tables of
Sunrise's own (read it only to learn the API).

The same goes for addons whose licence isn't compatible with MIT, such as the LGPL: don't read their source for a
change here, not even for behaviour. Describe what a player sees in the addon, and take the API's shape from Create's
own Java. If you have read such source, say so in the pull request.

`tools/create-fuzz`'s Java harness builds against NeoForge, Minecraft and Create as Gradle dependencies, to run
Create for comparison. Use only their public APIs, and never commit their jars, the built harness or anything
from their sources.

## Regenerate registry overlays

From `tools/create-data/`, run `cargo run --locked -- registry --out ../../create`. This downloads the pinned jar
and the pinned `src/generated` tree metadata. The generator matches data to MIT source blobs and writes the converted data and
omissions, and item definitions naming models the jar has. It also writes the reference-only
coupling, block atlas, animated tool and connected-texture declarations and the port-owned chain models and shaders. `--check`
compares without writing; `--audit <file>` records the evidence for each item definition accepted or refused.
For an offline run, supply
`--jar <pinned jar>` and `--tree <saved GitHub tree JSON>`. `compile` still owns the startup declarations and top-level advancements.

## Checks

Use `cargo sunrise-mod` for the pinned SDK. Run the checks listed in [VALIDATION.md](VALIDATION.md). In the pull request, say what you ran and what you tried in
game.

`/create debuginfo` reports the commit the mod was built from as `CREATE_GIT_COMMIT`, read when it compiles, and
`unknown` without it. CI sets it for its own checks, which ship nothing. Release and launcher builds don't set it, so
those copies read `unknown`. A local build can set it by hand:
`CREATE_GIT_COMMIT=$(git rev-parse HEAD) cargo sunrise-mod run`.

## Sign-off (DCO)

Commit with `git commit -s`: the `Signed-off-by` line certifies the
[Developer Certificate of Origin](https://developercertificate.org).

## AI-assisted pull requests

Say so in the description if AI tools helped. You are responsible for every line, and must have read and tested it.
