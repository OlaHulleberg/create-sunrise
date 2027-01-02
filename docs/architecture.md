# Architecture

Create as a native Rust mod on the mod SDK (`mod_api`). Paths are under `create/` unless noted.

## Layout

| Path | What it is |
|---|---|
| `sunrise-mod.toml` | Identity, the pinned Sunrise build, Create's jar (`[[jar]]`, by SHA-512). |
| `src/lib.rs` | The one `impl Hooks`. Each hook hands off to every subsystem; every Create block carries the `CreateBlock` part. |
| `src/engine/` | `create-engine`: Create's rules as plain Rust, no game types, unit-tested. |
| `src/platform.rs` | The one place the glue reaches `mod_api`; a plain re-export. Glue files name `crate::platform::...`. |
| `src/api/` | `create::api`: what another mod calls when it declares `create` under `[dependencies]` (kinetic reads, other mods' blocks as kinetic parts, other mods' blocks acting as Create's, railway reads; guide in [addon-api.md](addon-api.md)). |
| `src/glue/` | Game glue on `mod_api`, one module per subsystem. |
| `data/`, `assets/` | Generated block, item and fluid declarations and partial-model block states. |
| `../tools/create-data/` | `compile`: Create's MIT data → `data/`, `assets/`, `src/engine/src/generated.rs`. `registry`: the jar's MIT data, and references to its assets by id. `ponder`: the calls of Create's Ponder scenes (MIT Java) → `src/glue/ponder/scenes.txt`, and the texts of Ponder's own screen from its MIT jar → `lang.txt` beside it. |

## Engine and glue

- **Engine** (`create_engine`): Create's behaviour, ported from its Java (kinetic networks, belts, recipes, fluids,
  contraptions, trains, schedules...). Blocks are engine ids (`create_engine::Block`); one `CreateWorld` holds each
  level's state. No `mod_api`, so everything is testable with `cargo test -p create-engine`.
- **Glue**: reads the world through `mod_api`, calls the engine, writes the result back (block states, block
  entity data, sounds, particles, draws). Rules never live in the glue.

Core glue modules:

| Module | Job |
|---|---|
| `glue/subsystem.rs` | `trait Subsystem`: every moment a subsystem can take part in, defaulting to nothing. |
| `glue/mod.rs` | `SUBSYSTEMS`, in level-tick order (also the order shared moments ask them in). |
| `glue/states.rs` | Create's block states ↔ engine ids, and the states of other mods' blocks acting as Create's (`create::api::blocks::acts_as`), each with an id of its own read as Create's state; block keys (`states::key(Block)`); the parts attached to Create's blocks (`states::block_part`). |
| `glue/world.rs` | The engine's `CreateWorld` (`with_world`) and level indices. |
| `glue/server.rs` | `ServerLevel`: a server level in engine terms (blocks as engine ids, redstone, set/destroy). |
| `glue/persist.rs` | Per-column saved data that belongs to no block entity (superglue...), in one chunk attachment. |
| `glue/nested.rs` | Boxes in boxes: what is nested deeper than the game reads back of an attachment or a file is kept as bytes, and only what it can read nowhere is left out. |
| `glue/world_data.rs` | What Create keeps as the overworld's `SavedData`: a file each in `<world>/sunrise-mod-data/create/`. Worlds from before 0.2.1 keep it in the overworld's attachment, read when there is no file. |
| `glue/trains/railway_data.rs` | The railway (trains, track, signals, stations, curves), which loads with the world and ticks whether or not its columns are loaded. |
| `glue/entity_data.rs` | Create's block entity fields (`write`/`read`) through `saveAdditional` and `loadAdditional`. |
| `glue/entityless.rs` | Blocks that 0.2.0 saved without the block entity they have since: given one once, as their column loads. |
| `glue/clients.rs` | What the server keeps for each player's client (`PerClient`): what it was last told, and what the player chose for a click to come (arm points, ejector, frogport and postbox targets, track or glue corner, a train to relocate). All of it goes when the player joins, changes dimension or leaves; what was chosen with an item goes once that item leaves the hand (`ChosenWith`). |
| `glue/config.rs` | Create's settings ([settings.md](settings.md)): their files, the rules a server world goes by, and what a client was told of them. The table is the engine's `config.rs`. |
| `glue/settings_screen/` | Create's menu, the screens to change its settings on (Catnip's `config/ui`), the button in the game's menus and `/create overlay`'s sample. What is shown, pressed, changed and saved is `create_engine::settings_screen`; `config.rs` writes the files and asks the server. |
| `glue/ponder/` | Ponder: the key held over an item (`PonderTooltipHandler`) and the screen it opens (`PonderUI`). `create_engine::ponder` has all that needs no game: what a scene does at each tick (`stage`), where it lies on the screen and what the mouse is on (`view`), the controls (`screen`) and the held key (`hold`). `machines.rs` reads a scene's structure from the player's jar and lets its machines turn, `draw.rs` draws a scene as one block entity, which alone may move and turn what it draws, and `ui.rs` the rest. Which scenes are in is the list `SHIPPED` in `tools/create-data/src/ponder.rs`. |
| `glue/net.rs` | One payload, `create:net`, with named channels; an outbox for backpressure. A client takes it on the network thread and runs it on the main one, as the game runs one main-thread handler a frame. |
| `glue/nearby.rs` | Who is told of a machine: the players who have its block entity's column in view (`by_watchers`). One who comes to see a column is told all of it once the game has sent it to them (`Subsystem::show_columns`), and their client drops what it kept of a column that leaves (`forget_columns`). A machine a client follows by messages takes part in all three. |
| `glue/kinetics.rs` | The `create:kinetic` block entity type and what is attached to it (`kinetics::on_kind`), the network solve, speeds to clients, part drawing. |
| `glue/addon_calls.rs` | The one way to call another mod's callback (`Role::call`): a panic in it is caught, logged once with the mod, and drops that registration; `Role::commit` also undoes what it wrote ([addon-api.md](addon-api.md#a-callback-that-panics)). Every new callback in `create::api` goes through it. |
| `glue/addon_parts.rs` | Other mods' blocks registered with `create::api::kinetics::register_part`: their parts placed, changed and removed with their states, set again as their block entities load. |
| `glue/contraptions/hinge.rs` | Other mods' blocks registered with `create::api::contraptions::hinge::register`: assembling a bearing's structure, turning it to a target (`create_engine::bearing::Turn::head_for`, `create_engine::world::BearingKind::Hinge`), disassembly, `HingeContraption` save and load, the update tag beside a kinetic part, and landing when the block goes. |
| `glue/contraptions/cabins.rs` | What a mechanical bearing on a structure holds, as a structure of its own that stays level (`StabilizedContraption`, `OrientedContraptionEntity`): split off as the outer one starts, posed after it each tick, saved with it, and landed right after it. Which bearings do so on what, and the turn that keeps one level, are `create_engine::cabin`. |
| `glue/schematics/riding.rs` | What a deployer on a structure prints from the schematic in its filter slot (`activateAsSchematicPrinter`). What a block costs and what of its data is placed are the schematicannon's (`create_engine::schematicannon::Loaded::piece`). |
| `glue/contraptions/superglue.rs`, `glue_client.rs` | Super glue on the server (its areas, and glue in the off hand as a block is put down) and on the client (`SuperGlueSelectionHandler`: the selection, its hints and outlines, the area a hit takes off). |
| `glue/interaction/helpers.rs` | Create's placement helpers that set a block beside, above or in line with the one clicked. The ghost and the click read the same table, `create_engine::placement_helpers`; every helper, those with rules of their own too, puts its block down through `place_in_world`. |
| `glue/packages/chain_preview.rs` | Joining two chain conveyors (`ChainConveyorConnectionHandler`): the client keeps the first one, shows whether the second can be joined and what it costs, and asks the server, which checks it again (`create_engine::chain_preview`). |
| `glue/interaction/filter_slots.rs` | Clicks on the filter slots of Create's own blocks (`ValueSettingsInputHandler`): the client takes them all, and the server ends one with a wrench or an arm. The blocks' own clicks set the filter. Also the box and tip of the slot looked at (`FilteringRenderer.tick`); a slot's place and turn are `create_engine::filter_box`. |
| `glue/interaction/addon_helpers.rs` | Other mods' placement helpers registered with `create::api::placement::register_placement_helper` (Catnip's `PlacementHelpers`): asked for the ghost after Create's own, and placing on the click their block hands them ([addon-placement.md](addon-placement.md)). |
| `glue/interaction/addon_filters.rs` | Other mods' blocks registered with `create::api::filter_slot::register_filter_slot` (`FilteringBehaviour`): the filter and amount in their block entity's data, Create's part that syncs, draws and drops it, and what `values`, `board`, the clipboard and the schematics ask of it ([addon-filter-slot.md](addon-filter-slot.md)). |
| `glue/templates.rs` | How Create's blocks turn in a structure the game places itself (`BlockPart::rotate` and `mirror`, asked on its worldgen threads too). |
| `glue/layered_ore.rs` | The feature of Create's striated stones (`create:layered_ore`, `LayeredOreFeature`): reads a feature's layers; `create_engine::layered_ore` lays them, on the threads that make chunks. |
| `glue/chain_drives.rs` | The shape of encased chain drives and chain gearshifts (`part`, `axis_along_first`): as they are placed, and when a neighbour changes. The game asks for that inside a player's, a command's or its own `setBlock`, but only after the mod's pass for one the mod makes. So the mod's own writes (`ServerLevel::set_state`, `replace_state`, `destroy_block`) shape the drives beside them themselves and give the engine both as they are made. |
| `glue/outline.rs` | Catnip's outlines (`Outliner.showCluster`, `showAABB`) as world quads, shared by the worldshaper, the chassis range, the linked blocks, super glue, the girders, the display link, a chain conveyor being joined and the track preview; when one shows and fades is `create_engine::outline`. |
| `glue/schematics/renderer.rs` | A deployed schematic's ghost: its blocks drawn once into a recording as a moving structure's are (`contraptions::draw::draw_blocks`), then as model copies, and as lit faces of any sprite (`pipelines::faces`) where no model is what shows. |
| `glue/schematics/sheets.rs` | The textures those faces are drawn with: each block sprite's own copy, made on the client's tick, or the file of a joined sheet. |
| `glue/schematics/shots.rs` | What a schematicannon has in the air: told to clients once a shot, and drawn from the game time (`create_engine::schematicannon::Shot`). |
| `glue/trains/curve_sections.rs` | Curved track as part of the chunk sections it lies in (`add_section_geometry`): a curve's faces are cut at the sections' borders (`create_engine::section_cut`) when its track's data comes, and handed out as the sections are built. The track's block entity draws only a curve's crack, the curves sections can't show (partly outside the level's height, or with an addon's or a resource pack's models that are half see-through, tinted, varied or have texture coordinates past their sprite; plain holes are fine), and for a second those the sections just took over from it. A section takes 262,144 quads: past about 170 girder curves of 9 by 9 in one section, the rest isn't drawn. |
| `glue/trains/section_view.rs` | The signal sections near a player with a signal in hand: worked out on the server (`create_engine::section_view`), sent when they change, drawn along the track by the client. |
| `glue/decor/girder_brackets.rs` | The brackets of girders (`ConnectedGirderModel`): found as their section is meshed, set as the block's extra models. |
| `glue/redstone/observables.rs` | Other mods' blocks registered with `create::api::threshold::register_observable`: read by a threshold switch before the items and fluids they show (`ThresholdSwitchObservable`). |
| `glue/fluids/heaters.rs` | Other mods' blocks registered with `create::api::boiler::register_heater`: asked for their heat when a boiler reads its heat, before Create's burner rule and the passive tag (`BoilerHeater.REGISTRY`). |
| `glue/processing/recipe_forms.rs` | How recipe files write an ingredient (item, tag, list, `neoforge:compound`, `neoforge:block_tag`, and `neoforge:components` for the spout), what makes one a fluid, and the log of the files left out with the reason. |
| `glue/processing/automation.rs` | The recipe types machines leave to hands (`create:automation_ignore`), read from the data packs' tag files and told to clients. |
| `glue/display/saved_board.rs` | A display board's data as Create itself saves it. |
| `glue/processing/addon_recipes.rs` | `create::api::recipes`: the recipe types of addons' own machines, recipes made from other types' for the saw and deployer as data loads, and addons' answers to a deployer's search ([addon-recipes.md](addon-recipes.md)). |
| `glue/logistics/belt_inputs.rs` | Other mods' blocks registered with `create::api::belt_input::register_belt_input` (`DirectBeltInputBehaviour`): what `belt::direct_input_at`, `direct_input_accepts` and `handle_insertion` ask after Create's own blocks, and what a belt funnel over one asks ([addon-belt-input.md](addon-belt-input.md)). |
| `glue/text_box.rs` | The text box of every screen (`EditBox`) over the mod API's `TextEdit`, and the one that offers names in a list (`DestinationSuggestions`). Each subsystem lends its boxes (`text_boxes`), so a drag reaches them in one place. |
| `glue/stock/address_box.rs` | The box for an address (`AddressEditBox`): 25 letters, with the addresses of held and nearby clipboards. |
| `glue/stock/levels.rs` | A stock network's links in other levels: each level looks at its own and packs what another ordered in its own tick, and what needs the stock waits for those looks. |
| `glue/packages/unpacking.rs` | Other mods' blocks registered with `create::api::packages::register_unpacking`: asked by the packager in front of them in place of putting the items in ([addon-packages.md](addon-packages.md)). |
| `glue/processing/sequenced_api.rs` | `create::api::sequenced`: the step an item is at for an addon's machine, and what running it makes ([addon-sequenced-assembly.md](addon-sequenced-assembly.md)). |
| `glue/processing/assembly_steps.rs` | The recipe types a sequenced assembly's steps may have: Create's four, and those registered with `create::api::sequenced::register_step_type` (`IAssemblyRecipe`). A client writes the steps before an item in its tooltip (`SequencedAssemblyRecipe.addToTooltip`) from the recipes `datapack_sync` has the server send it. |
| `glue/processing/addon.rs` | Other mods' blocks registered with `create::api::processing::register_belt_processing`: asked about the item on the belt segment or depot two below them after Create's own machines, and their answers applied as Create's `TransportedResult`. |
| `glue/commands/` | `/create` and `/c` (`AllCommands`): what is typed, who may, and what runs. The report of `trains` is the engine's `trains/report.rs`, the turning view of `util angle` its `camera_angle.rs`. |

## Subsystems

Each module under `glue/` is a subsystem: kinetics and transmission, blocks, redstone, display, contraptions
(bearings, pistons, gantries, lifts, seats, controllers, drawing), processing, fluids, trains and carts,
interaction (value boxes, cranks), logistics (belts, funnels, chutes, tunnels, arms), gauges, sources (stress,
ambience), packages, stock, schematics, decor, copycats, items and equipment, advancements.

## Data flow

1. **Registration.** `lib.rs` registers states, the `CreateBlock` part on every block, the network channels, then
   each subsystem's parts, block entity types and commands.
2. **Changes.** Each subsystem hears block changes (`block_changed`), the kinetic world first.
   It may not write inside one: what breaks with a rope or its pulley (`contraptions/ropes.rs`) goes as the level's
   turn begins, before the subsystems run.
3. **Level tick.** `SUBSYSTEMS` run in order: inputs (redstone, cranks), machines, fluids, trains, logistics, then
   the kinetic solve, then what reads its result (gauges, comparators). Within logistics,
   depots, belt controllers, tanks, valves, spouts, item drains and pumps share the level registration order:
   each transfer and processing callback is applied before visiting the next entity.
   Depots dispatch received items before held items, retaining the callback's lock. New belt chains attach kinetics before their inventory tick.
   The drills and saws break at their own turns in that same order, each with its kinetic base tick first.
   Contraption anchors (bearings, pistons, pulleys, elevators) and cart assemblers assemble and move at their own turns there too
   (`contraptions::anchor_turn`, `carts::assembler_turn`); their actors run before the walk, as Java's entities tick
   before its block entities. What the actors are in the middle of (a dig, a stall) is saved beside the structure's
   blocks (`contraptions/actor_state.rs`).
   The game doesn't tick a level nobody is in and nothing is force-loaded in, the overworld too. What Create runs from
   the level's own tick and not from loaded blocks (the railway, mail at stations, contraption controls, ...) then runs
   from `Subsystem::idle_tick`: the overworld's before the first other level's tick, else at the end of the server tick.
   So each level has one turn in every server tick (`world::take_turn`). Such a level can be read but not written: what
   the trains change in its blocks waits for its own tick (`railway.rs`, `Changes`).
4. **Clients.** The server writes what clients draw into block entity data (synced keys) or sends it on
   `create:net`; client hooks and block entity parts draw it.
   A structure on a gantry or a piston leaves its anchor's column. While a player sees its stand-in and not that column, the
   stand-in tells of it and draws it (`contraptions/stand_in.rs`).
   Where a player stands or sits on a moving structure goes into their own data as they log out. The server keeps which
   structure it had each player on: one whose pose of the last two seconds had its floor at their feet, give or take a
   tick of its way, in their level.
   Their client tells the place it draws them at, as it draws the structure some ticks ahead of the server or behind it.
   The server takes that only on the structure it had them on, near them, on a floor and with nothing between it and its
   own place, and else its own place; a change of level or a death forgets both. Back in the world, their
   client holds them until it draws the structure and puts them at that place on it (`contraptions/rejoin.rs`,
   `create_engine::rejoin`); a structure that is no more leaves them on the ground below.
   Their place is written as they leave and at the start of every world save, so a server killed after one has it too.
5. **Saving.** After all subsystem ticks, `write_entities` publishes live entity state (including
   mutations made by later subsystems) into its attachments, whose codecs encode it when the holder
   is saved (a cart's contraption, `glue/trains/carts.rs`). Then each changed column is
   published: every subsystem writes its block entities' fields (`save_entities`, Create's `write`),
   which `saveAdditional` gives each entity and a changed one is marked for its chunk's save, and
   what belongs to no block entity goes into the column's attachment (`chunk_data_save`). A block
   entity's loaded data reaches every subsystem's `load_entity` (Create's `read`) once its column's
   attachment is read (`chunk_load`, which also reads what older versions kept there for block
   entities). The game runs commands and functions before it tells of a column that came, so the data is
   also taken as the tick starts, before a player's command and as a block breaks (`entity_data::arrive`,
   `arrive_at`), and a block that goes with data not read yet goes by that data (`entity_data::leaving`).
   A structure file of Java Create names its block entities as Create does (`create:track`), and the game drops the data
   of a type it doesn't know. So those names are registered too (`Block::ENTITY_TYPES`); a block that comes with one gets
   its `create:kinetic` one with the data on the next tick, read under the port's keys (`schematics::from_java`).
   What Java's blocks held (items, fluids, packages) is read there too, once, by one reader for its two forms
   (`create_engine::java_contents`), and the game brings each stack up to its own version. The port's own keys win. A
   cannon's print reads the filters alone. Data of the port's types with Java's ids (a toolbox) waits for the same tick
   (`kinetics::unmarked`), since a loading block entity has no server to bring stacks up with. A world of Create for Java
   takes the same way. Its logistics networks are read from its own file in the world's folder (`world_data::read_javas`), once, where the
   port has none, and a stack's components as it comes into a player's inventory, or as one of
   Create's blocks is to take it out of a container (`items::javas`). In a world another game had (`world_data::may_be_javas`:
   its `create_tracks.dat` or `create_logistics.dat`, or a brand in `level.dat` that isn't Sunrise's or the game's own) what the game's
   containers hold is read as their column loads, before the level ticks, so no hopper has to wait for it. In any other
   world no container is looked into.
   A structure on a minecart, kept as an item, is read as its cart is placed: `create_engine::java_contraption` reads
   `Contraption.writeNBT` in its new and old forms, each block's data with what its mounted storage and its actor hold by
   then, and `contraptions::java` writes it as the port saves its own. A block's subsystem says what of its saved state
   rides (`Subsystem::carry_saved`), as it does for one assembled here. From there on it is one of the port's own.
   Its railway is built from the blocks, as the port's own; only what `create_tracks.dat` alone has of a station is read there
   (`trains::javas`, `create_engine::java_railway`: name, assembly mode, mail waiting for its postboxes), once: `JavasRead` in the port's
   `railway.nbt` names the parts taken (`points`). A station whose column hasn't loaded waits
   in `Awaited` there, for as long as it takes, and is let go if its block is gone when the column comes.
   Its trains come one by one from the same file (`trains::javas_trains`, `create_engine::java_train`, each carriage's structure by
   `java_contraption`), as the columns of their wheels, of the track they are on and of their station are here (`settle`, before the
   trains tick). Until then they are in Java's file alone, which is never written. Their wheels are found on the port's own graph by
   the places of their nodes. Which came is in `railway.nbt` with the trains (`JavasTrains`) and in `java_trains.nbt`, since an older
   version drops the first: a train comes once, by its id. In a world that opens here first, a train comes as it was, or stands off the track if
   that is gone. Where an older version has played (a railway without the mark), anything may have been built since: there a train comes only onto
   its track (a crashed one where it lay), with no blocks and no train in its way, standing and paused, and waits otherwise. A
   damaged `java_trains.nbt` is put aside and the world taken as played, if `railway.nbt` has its mark. Items a train has no place
   for fall beside it, and `railway.nbt` has them too until a save wrote them, or the column of what took them
   (`trains::left_over`).
   A station, signal or observer whose block a loaded column lacks goes (`tracks::drop_lost_points`): the column was written and the railway not.
   What a block entity holds as it comes is not written back to it: its speeds, its kinetic state and a belt segment's
   place in its chain are written only where they differ from what was read (`kinetics::CAME`,
   `CreateWorld::take_kinetic_changes`, `take_belt_records`). Data that a command gives it ends that knowledge
   (`kinetics::data_loaded`).
   A belt cut where the rest of it isn't loaded is kept in the column's attachment, and that rest breaks once its column is there
   (`cut_belts_came`). Where a chain of mechanical crafters was cut is kept in `crafter_cuts.nbt` in the world's folder, so that the
   rest is thrown out as soon as its own column comes (`cut_chains_came`). Accepted value settings and handle interactions run the same publication and column
   flush immediately, without advancing simulation. What Create keeps as the overworld's `SavedData` (the railway,
   the logistics networks, the station ports, the cart couplings) is written to files in the world's folder
   (`glue/world_data.rs`), when it changed, as the server starts a world save (`world_save_start`).
   What a gone block held drops from `Subsystem::drop_gone`, before the level's tick and before a save as well as in the
   level's turn, so that no save has the block gone and the items not there yet. The blocks around it are published again then.
   The game also writes a column by itself, in the middle of a tick. One written while the structure of an anchor that went
   waits to land has that structure put in its record alone (the game's `chunk_data_save`, `contraptions/kept.rs`), and a
   column written after the landing names it, so that a game that dies in between neither loses nor doubles it.
   What moved on an anchor that went before its saved data was read, or before its block was told of, waits and lands the same way.
   A structure that is taken or set down over a chunk border changes columns that are written at different moments, and a game
   that dies in between would find its blocks twice or nowhere. `contraptions/log.rs` keeps the cells each such change left, with
   what their blocks held, in `structures.nbt` in the world's folder. It is written before the first column that has a change
   others share, and goes once all of them are on disk. A column names the last change it has; as the world opens, one that
   names an older one is brought up to the file before the mod reads it, if another column on disk has a change they share. A
   change that reached no column is left out: the disk is whole without it. How a block turns isn't in the file: that is what the
   column on disk says, as its motor is there too. The file has the world's time at the last save and at the one going on. A
   world opened at any other time was played without the file, so it is dropped with a warning. A file that can't be read is
   kept as `structures.nbt.damaged`. The rules are `engine/src/structure_log.rs`. Blocks lying about as items
   aren't covered.
   A structure on a cart is in the game's file for entities, or as an item with a player, in a container or on the
   ground. All of these are written at other moments than the columns. So the same file has the carts too
   (`engine/src/cart_log.rs`, `contraptions/cart_log.rs`): the structure itself since the cart last took it, put it down or
   became an item, and every place the game may have written the cart since, noted as a save begins and as a column
   stops ticking or leaves. What the cart holds is told anew at a save, as a player leaves, and once a column is
   written beside an interface that held it. As a world opens after a crash, the places are loaded with a ticket, all
   of them until the cart is compared, and looked at. One that doesn't come in 5 minutes, or whose level is gone,
   counts as empty. A copy there counts, unless the number of its change is older than the file's; then it goes, and a
   structure that is in none of the places is put down at its assembler. An item can be anywhere, so the file notes
   each player and column it was seen in as they were written (`item_in`). A player's own data has it for certain; the
   columns are looked into as the world opens, and the structure itself counts only while none of them has the item. A
   cart leaves the file one save after it was compared, or changed.
   A cart the game has saved rides on, and the column it left may be written without it before the one it is in is
   written with it. So the tick it leaves the place it was last written at, the file takes the whole cart, its own data too,
   once for each save, and lets go of it after two saves where it stands, or one flushed. If none of the places has it as
   the world opens, it is made again with its own UUID.
   A cart or structure that left a loaded place and is in no level two ticks later was killed and leaves the log, unless
   the game said it goes through a portal: then the level behind may still load. After a trip to another level both levels'
   files can have the cart. The game refuses a UUID it has already within one level only, so the port waits for both, keeps the one written last
   and takes the other away, its own chest too, in its level's next tick. Until then no interface moves items to or from it.
   Items an interface or a printing deployer moves to or from such a cart are in a column and on the cart, written at
   different moments. Each such move has a number. The column names it, the cart keeps it (`Since`), and the file has what
   the cart held after each move a column on disk can name (`engine/src/cargo_log.rs`). As the world opens the cart gets
   what it held after the last one the columns have. If columns it met disagree, no state fits, and it gets the least of
   each slot: rather too little than what a chest has already. What went through the cart from one chest to another is in both if only
   the second one's column was written, as nothing says so to the first.
   Taken apart, it is in the log as it landed, without its moves: what it gave a chest since that was written is lost.
   Couplings are in a file of their own, written with a save, and as the player who paid for one is.
   A landing outside a level's tick (a click) publishes at once (`log::publish_landed`), as a train's does.
   An anchor that turned as it was logged is marked so, as one a click landed does with its motor running: brought up, it
   doesn't move its blocks again.
   A schematicannon pays from stores that can be in other columns than what it places. The cannon, what it placed and how
   many of each item it took from which block go in that log as one change (`Taken` in `engine/src/structure_log.rs`). Not
   what the store holds: a player, a hopper or a second cannon change that too, and what they did may not be on disk. As the
   world opens, a store on disk from before a shot gives up what the shot took (`schematics::collect`). What isn't there any
   more came into it after the game wrote it, so it is still in the hopper or with the player it came from, and nobody is
   charged for it. What a portable storage interface gave isn't covered. Item frames and other entities a schematic has are in
   the entities' files, so they aren't covered.
   A deployer that prints on a structure pays from its storage: the structure's column and the printed cells go in the log as
   one change.
   Kinetic parts keep their speed in their own columns. Two columns that load from different moments can disagree about a
   line. The engine then takes the speed of the side its source is on (`join_moments` in
   `engine/src/kinetics/propagation.rs`), and stress, the speed limit and other motors on it count as after any change. Create's rules, which break a part, hold between parts of one moment. A
   kinetic part that goes before the engine has read its column tells its neighbours over the border too (`gone_unread`).
   A line can also change with no crash while a part of it is unloaded. As a column goes, the engine notes what turned its
   parts and what stress and capacity they gave (`await_return`, `networks::unload`), and counts that share until the column
   is back. Parts that come back turning, with a source that stands or no longer turns them, are let go (`let_go`), all of
   them in the tick their columns are read, before anything takes a speed from them; so are parts that only turn each other
   in a ring. This is where the port leaves Create: there each reloaded part keeps its saved speed and turns the stopped
   line again, and an unloaded part's stress is forgotten at the next count. What a column was
   driven by is known while the world is open. For after a restart, each part that an unloaded one turns is saved with what
   turns that one in turn (`Through`), by way of all that are unloaded. Without it (version 0.2.13 and older, and columns
   that didn't come together since) the saved sources and speeds alone decide.
   A speed over the limit isn't handed on: the part that would give it attaches again and breaks by Create's rule.
   A train takes its blocks out of columns that are written apart from the railway's file. That file is therefore also written as
   a train is assembled or taken apart, and the whole log goes in it: the train with its cargo, and the cells it took or gave
   back with what they hold, are on disk in one write or not at all. Of that log and `structures.nbt` the later one counts (each
   has a number that only goes up). `structures.nbt` is written right after the railway's file as well, for version 0.2.8, which
   reads only that one. The write is in the tick, so with many trains it has to be cheap: what a train is built of and carries, and
   each change, is kept encoded and encoded again only when it isn't what it was (`glue/trains/encoded.rs`, `engine/src/nbt_parts.rs`).
   If the file can't be written, the train just assembled goes back into the world at once.
   The railway's file also has the change itself (`glue/trains/changes.rs`), and columns written after name it, in the order
   the changes happened: a column names none while an earlier one is still to land there. That is for what a train let off,
   and for a world left by a version without the log in there: as such a world opens, the changes a column doesn't name are
   added up, so a block taken and given back again and again is handled once. What trains took goes from the column in the
   same write as the log's cells, before the mod reads it. What they gave back lands at the end of that tick, when the
   columns were read. What a train
   taken apart let off (its riders, its schedule) is put back only while no save can have written it: a world save, its chunk
   30 seconds after it unloaded (the game tells of that as it queues the write), or, for a schedule in a player's inventory,
   that player's own file. Where that isn't sure it is put back, as one too many is the smaller harm. The rules of when the file
   forgets a change are `engine/src/train_changes.rs`; it forgets it once all of its columns are on disk and nothing it let off
   waits, and those columns then stop naming it; until each is written so, the file lists them.
   What a train trades at a stop is in two files too: in the railway's, and in a column, the postboxes' file or a player's. So that
   log also has each trade, numbered, with what the train got of each item and fluid or gave (`engine/src/trade_log.rs`,
   `glue/trains/trades.rs`): mail, what goes through an interface, what players take out of a carriage or put in (by the one
   who clicked, where several have it open), and schedules. The column names the last one it has, the postboxes' file one for each postbox (`Traded`), a player's own data theirs
   (`create:traded`), the railway's file the last of all (`traded`). The log is on disk before any of these but the railway's. As
   the world opens, the train gets or loses what the world's side has and it lacks, or the other way around, in one write
   with the log that says so no more. The railway's file itself isn't written at a stop. A postbox that took what waited in the
   postboxes' file stays in there as it was until its column is on disk. A player counts as they join; the log
   also has how much of the goods they still held (`held`), so that what they had put down by then isn't given back. What went through a
   train from one of these files to another can be in both after a crash: a train can't have less than nothing.
   A curve is kept in the data of the track that draws it. Taken up from its other end, it goes from there too: that
   column is loaded for it, as Create loads it (`tracks::take_up_both_ends`).

## Adding a block

1. Make sure `tools/create-data compile` declares it (`tools/create-data/src/blocks.rs` picks the vanilla
   template whose properties and shapes it needs); regenerate, never edit `data/`, `assets/` or `generated.rs`.
2. Put the rules in the engine, with tests.
3. In the subsystem's glue: handle its moments (`Subsystem` methods, or a `BlockPart` / `ItemPart` /
   `BlockEntityPart` on its own block or item), call the engine, write back.
4. If the API can't do part of it, leave that part out, say so in the module doc and add an entry to
   [API_GAPS.md](../API_GAPS.md). No stubs, shims or game internals.

## Rules

- Glue uses only `mod_api` and `create_engine`; no game internals or `[[native.mixin]]`. It and `create::api` reach
  `mod_api` through `src/platform.rs`, never by name (a test checks). The engine uses pinned `flate2` for schematic DEFLATE
  and CRC.
- Hot paths (block changes, ticks, per-block parts) return early for anything not Create's and allocate nothing
  when nothing changed.
- Per-object helpers go on the handle they act on, in the subsystem's own module.
- A part for one of Create's blocks is attached with `states::block_part`, and a part or capability for the
  `create:kinetic` block entity type with `kinetics::on_kind`: both attach it again to other mods' blocks acting as
  Create's, as their subclasses would inherit it.
- A new hook: add a method to `Subsystem` and its one call in `lib.rs`.
- `create::api` takes and returns `mod_api` types and its own, never `create_engine`'s, so the engine can change
  without breaking another mod. Each item names the Create method it ports. An addition keeps `api::VERSION`; a
  change that breaks a caller raises it. A read made from inside one of Create's own writes answers `None`
  (`try_with_world`) rather than panicking.

## Create default states

`tools/create-data/src/default_states.json` records all 643 registered Create blocks' default
properties, measured from Create 6.0.11 running on Minecraft 1.21.1 / NeoForge 21.1.219.
It contains runtime observations, not extracted implementation data or assets. `compile` uses
these defaults for properties declared by the block itself, independently of domain ordering.
Inherited properties keep main's existing `TEMPLATE_PROPERTIES` table and handling. No new
template facts are included. Proposed own properties absent from Create's runtime are excluded.
A missing declared default or a value outside its declared domain fails compilation.

To refresh it: start [create-fuzz](https://github.com/OlaHulleberg/create-fuzz)'s server (`./run.sh server`), which
writes `work/default-states.json` (each Create block's `defaultBlockState()`, property and value names as serialized),
copy that file here, then regenerate with `create-data compile`.

## Copper-sound blocks

`tools/create-data/src/copper_sounds.json` lists the blocks whose base sound type is `SoundType.COPPER`, which a copper
roof joins at its own height (`RoofBlockCTBehaviour.connects`). It is a runtime observation through the mod API
(`BlockStates::sound`: every event `minecraft:block.copper.*`), not extracted implementation data. `registry` reads
vanilla's ids from it and takes Create's from the port's declarations (a block's `sounds`, or else its `template`,
among those ids); a test checks that both halves equal the file. To refresh it: in a world with the mod, run
`/create_debug copper_sounds` as an operator, copy `sunrise-mod-data/create/copper_sounds.json` from the instance
here, then regenerate with `create-data registry`.

`pending_template_decisions.json` lists 975 runtime block/property pairs neither declared nor
covered by main's partial template table, and nine inherited defaults differing from that
table's known defaults. Each has a one-line reason and awaits the owner's decision about
template data. The first list covers 263 blocks and includes the previously identified 61
modelling omissions; the partial table cannot resolve the remaining entries. The second
covers nine blocks. Neither list causes new defaults to be emitted or changes main's
inherited-property handling. Exact-list tests prevent either list from drifting silently.

Every emitted default key must exist among the declared properties or main's table.
Shape references must also be known there or explicitly tracked as unresolved Create runtime
properties. Constant spout, turntable and frogport shapes need no property selector, matching
those blocks' Java `getShape` methods. No vanilla report extract is committed on this branch.
