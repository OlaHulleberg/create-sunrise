//! `create-data compile`: reads Create's MIT data (`src/generated/`) and registration Java once,
//! and writes the mod's committed outputs, under `create/`: its block, item and fluid declarations
//! (`data/create/sunrise/`), the partial models' block states (`assets/create/`) and the engine's
//! typed block table (`src/engine/src/generated.rs`).
//!
//! `create-data ponder`: writes Ponder's scenes as Create's Java builds them (`ponder.rs`), one line
//! a step, for the mod to play (`src/glue/ponder/scenes.txt`).
//!
//! `create-data registry`: converts the pinned jar's MIT data to 26.3, and writes the item
//! definitions, atlas references and connected-texture rules that name the jar's assets by id. It
//! can also check that these committed outputs are current. With no jar given it downloads the
//! pinned one from Modrinth into the user's cache (`jar.rs`).

mod blocks;
mod c_tags;
#[cfg(test)]
mod committed_assets;
mod ct;
mod equipment;
mod jar;
mod java;
mod ponder;
mod registry;
mod shapes;
mod tabs;

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

fn usage() -> ! {
    eprintln!(
        "usage:\n  create-data compile --create <Create checkout> --out <this repository>\n  \
         create-data ponder --create <Create checkout> --out <this repository> [--jar <pinned jar>]\n  \
         create-data registry --out <mod folder> [--check] [--jar <pinned jar>] [--tree <tree.json>] [--audit <file>]"
    );
    std::process::exit(2)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| -> Option<PathBuf> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .map(PathBuf::from)
    };
    let jar = || {
        flag("--jar")
            .or_else(|| std::env::var_os("CREATE_JAR").map(PathBuf::from))
            .map_or_else(|| jar::fetch(&jar::CREATE), Ok)
    };
    match args.first().map(String::as_str) {
        Some("compile") => {
            let create = flag("--create").unwrap_or_else(|| usage());
            let out = flag("--out").unwrap_or_else(|| usage());
            compile(&create, &out);
        }
        Some("advancements") => {
            let create = flag("--create").unwrap_or_else(|| usage());
            let out = flag("--out").unwrap_or_else(|| usage());
            advancements(&create.join("src/generated/resources"), &out.join("create"));
        }
        Some("ponder") => {
            let create = flag("--create").unwrap_or_else(|| usage());
            let out = flag("--out").unwrap_or_else(|| usage());
            let result = jar().and_then(|jar| ponder::generate(&create, &jar, &out));
            if let Err(e) = result {
                eprintln!("create-data ponder: {e}");
                std::process::exit(1);
            }
        }
        Some("registry") => {
            let out = flag("--out").unwrap_or_else(|| usage());
            let result = jar().and_then(|jar| {
                registry::generate(
                    &out,
                    &jar,
                    flag("--tree").as_deref(),
                    flag("--audit").as_deref(),
                    args.iter().any(|a| a == "--check"),
                )
            });
            if let Err(e) = result {
                eprintln!("create-data registry: {e}");
                std::process::exit(1);
            }
        }
        _ => usage(),
    }
}

/// The templates Create's declarations use that vanilla burns (`FuelValues`).
const FUEL_TEMPLATES: &[&str] = &[
    "minecraft:barrel",
    "minecraft:ladder",
    "minecraft:oak_planks",
    "minecraft:scaffolding",
    "minecraft:stick",
    "minecraft:stripped_spruce_wood",
    "minecraft:white_carpet",
    "minecraft:wooden_sword",
];

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    if fs::read(path).ok().as_deref() != Some(bytes) {
        fs::write(path, bytes).unwrap();
    }
}

fn pretty(v: &Value) -> Vec<u8> {
    let mut s = serde_json::to_string_pretty(v).unwrap();
    s.push('\n');
    s.into_bytes()
}

/// Create's advancements (`AllAdvancements`, its data generator's
/// `data/create/advancement/*.json`, MIT; the recipe unlocks under `recipes/` are left out) as
/// 26.3 reads them: the display's `background` is a texture id under `textures/` without its
/// extension (`create:gui/advancements`).
fn advancements(generated: &Path, out: &Path) {
    let from = generated.join("data/create/advancement");
    let to = out.join("data/create/advancement");
    // `registry` owns suppression overlays in subdirectories, including recipe unlocks.
    if let Ok(entries) = fs::read_dir(&to) {
        for entry in entries {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file()
                && entry.path().extension().is_some_and(|x| x == "json")
            {
                fs::remove_file(entry.path()).unwrap();
            }
        }
    }
    let mut names: Vec<_> = fs::read_dir(&from)
        .unwrap_or_else(|e| panic!("{}: {e}", from.display()))
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    names.sort();
    for p in names {
        let mut doc: Value = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
        if let Some(bg) = doc["display"]["background"].as_str() {
            doc["display"]["background"] = json!(advancement_background(bg));
        }
        write(&to.join(p.file_name().unwrap()), &pretty(&doc));
    }
}

/// A 1.21.1 background texture path (`create:textures/gui/advancements.png`) as 26.3's id.
fn advancement_background(path: &str) -> String {
    let (ns, rest) = path.split_once(':').unwrap_or(("minecraft", path));
    let rest = rest.strip_prefix("textures/").unwrap_or(rest);
    let rest = rest.strip_suffix(".png").unwrap_or(rest);
    format!("{ns}:{rest}")
}

fn compile(create: &Path, repo: &Path) {
    let out = &repo.join("create");
    let generated = create.join("src/generated/resources");
    advancements(&generated, out);
    let java_root = create.join("src/main/java");
    let block_java = java::read_all(&java_root);
    let item_java = java::read_items(&java_root);
    let all = blocks::read_blocks(&generated, &block_java);
    let shapes = BTreeMap::new();

    let _ = fs::remove_dir_all(out.join("data/create/horizon"));
    let decl_dir = out.join("data/create/sunrise");
    let _ = fs::remove_dir_all(&decl_dir);
    let mut pending: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut declared = Vec::new();
    let mut block_items = Vec::new();
    for b in &all {
        let d = blocks::decide(b, &shapes);
        match blocks::declaration(b, &d) {
            Some(doc) => {
                write(
                    &decl_dir.join(format!("block/{}.json", b.name)),
                    &pretty(&doc),
                );
                declared.push(b.name.clone());
                if doc["item"] == true {
                    block_items.push(b.name.clone());
                }
            }
            None => {
                if let blocks::Decision::Pending(why) = d {
                    pending.entry(why).or_default().push(b.name.clone());
                }
            }
        }
    }

    // The block tags the face rules name (`blocks::CLASS_TAGS`).
    for (name, classes) in blocks::CLASS_TAGS {
        let values = blocks::class_tag_members(&all, classes);
        write(
            &out.join(format!("data/create/tags/block/{name}.json")),
            &pretty(&json!({ "values": values })),
        );
    }

    for name in blocks::SOURCE_TAGS {
        let rel = format!("data/create/tags/block/{name}.json");
        let from = generated.join(&rel);
        let bytes = fs::read(&from).unwrap_or_else(|e| panic!("{}: {e}", from.display()));
        let doc: Value = serde_json::from_slice(&bytes).unwrap();
        write(&out.join(&rel), &pretty(&doc));
    }

    // Partial models as hidden blocks, with their own blockstates.
    let states_dir = out.join("assets/create/blockstates");
    let _ = fs::remove_dir_all(&states_dir);
    for (name, model, points) in blocks::PARTIALS {
        let (decl, states) = blocks::partial_files(model, points);
        write(&decl_dir.join(format!("block/{name}.json")), &pretty(&decl));
        write(&states_dir.join(format!("{name}.json")), &pretty(&states));
    }
    let wheels = blocks::wheel_partials();
    for (name, model, _) in &wheels {
        let (decl, states) = blocks::partial_files(model, "up");
        write(&decl_dir.join(format!("block/{name}.json")), &pretty(&decl));
        write(&states_dir.join(format!("{name}.json")), &pretty(&states));
    }
    for (name, states, models) in blocks::cloth_partials() {
        let (decl, _) = blocks::partial_files("", "up");
        write(&decl_dir.join(format!("block/{name}.json")), &pretty(&decl));
        write(&states_dir.join(format!("{name}.json")), &pretty(&states));
        for (file, model) in models {
            write(
                &out.join(format!("assets/create/models/block/{file}.json")),
                &pretty(&model),
            );
        }
    }
    write(
        &states_dir.join("blaze_burner.json"),
        &pretty(&blocks::blaze_burner_states()),
    );
    for (name, states) in blocks::sliding_door_states() {
        write(&states_dir.join(format!("{name}.json")), &pretty(&states));
    }
    let models_dir = out.join("assets/create/models/block");
    for (name, model) in blocks::fluid_models() {
        write(&models_dir.join(format!("{name}.json")), &pretty(&model));
    }
    for (_, model, json) in &wheels {
        let file = model.trim_start_matches("create:block/");
        write(&models_dir.join(format!("{file}.json")), &pretty(json));
    }
    for (name, model) in blocks::sprite_models() {
        write(&models_dir.join(format!("{name}.json")), &pretty(&model));
    }
    write(
        &models_dir.join("blaze_burner_flame_scrolls.json"),
        &pretty(&blocks::flame_scroll_model()),
    );

    // Items that are not blocks: plain ingredients now, the rest with their subsystem.
    let block_names: std::collections::BTreeSet<&str> =
        all.iter().map(|b| b.name.as_str()).collect();
    let mut items = Vec::new();
    for (name, facts) in &item_java {
        if block_names.contains(name.as_str()) {
            continue;
        }
        if facts.class.as_deref() == Some("Item") && !facts.food {
            // AllItems.EMPTY_SCHEMATIC: `stacksTo(1)`.
            let doc = if name == "empty_schematic" {
                json!({ "template": "minecraft:stick", "max_stack_size": 1 })
            } else {
                json!({ "template": "minecraft:stick" })
            };
            write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
            items.push(name.clone());
        } else if facts.class.as_deref() == Some("SequencedAssemblyItem") {
            // SequencedAssemblyItem: a sequenced assembly's transitional item, `stacksTo(1)`;
            // its progress bar is the native mod's.
            let doc = json!({ "template": "minecraft:stick", "max_stack_size": 1 });
            write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
            items.push(name.clone());
        } else if name == "goggles" {
            // GogglesItem: `stacksTo(1)`, worn on the head (`Equipable`); its overlay is the
            // native mod's.
            let doc = json!({
                "template": "minecraft:stick",
                "max_stack_size": 1,
                "components": { "minecraft:equippable": { "slot": "head" } }
            });
            write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
            items.push(name.clone());
        } else if let Some((nutrition, modifier)) = food(name) {
            // AllItems' FoodProperties: nutrition and saturation (`nutrition × modifier × 2`).
            let saturation = (f64::from(nutrition) * f64::from(modifier) * 200.0).round() / 100.0;
            // An apple composts; none of Create's food does.
            let doc = json!({
                "template": "minecraft:apple",
                "components": {
                    "minecraft:food": { "nutrition": nutrition, "saturation": saturation },
                    "!minecraft:compostable": {}
                }
            });
            write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
            items.push(name.clone());
        } else if facts.class.as_deref() == Some("TagDependentIngredientItem") {
            // Crushed ores: plain ingredients (Create hides them from creative when their metal's
            // tag is empty; they are registered either way). `compatCrushedOre` builds its names
            // (`"crushed_raw_" + metal`): those are read from the generated item models.
            let names = if name.ends_with('_') {
                let mut found: Vec<String> =
                    fs::read_dir(generated.join("assets/create/models/item"))
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter_map(|e| {
                            e.file_name()
                                .to_str()?
                                .strip_suffix(".json")
                                .map(str::to_owned)
                        })
                        .filter(|n| n.starts_with(name.as_str()) && !item_java.contains_key(n))
                        .collect();
                found.sort();
                found
            } else {
                vec![name.clone()]
            };
            for name in names {
                let doc = json!({ "template": "minecraft:stick" });
                write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
                items.push(name);
            }
        } else if matches!(
            facts.class.as_deref(),
            Some("ShadowSteelItem" | "RefinedRadianceItem" | "ChromaticCompoundItem")
        ) {
            // `rarity(UNCOMMON)` ingredients; their item entities' floating and light-driven
            // changes are the native mod's. A compound stacks to 16 (`getMaxStackSize`), and
            // radiance always glints (`isFoil`).
            let mut doc = json!({
                "template": "minecraft:stick",
                "rarity": "uncommon"
            });
            if name == "chromatic_compound" {
                doc["max_stack_size"] = json!(16);
            }
            if name == "refined_radiance" {
                doc["components"] = json!({ "minecraft:enchantment_glint_override": true });
            }
            write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
            items.push(name.clone());
        } else if name == "experience_nugget" {
            // ExperienceNuggetItem: uncommon, always glinting (`isFoil`); its use (orbs) is the
            // native mod's.
            let doc = json!({
                "template": "minecraft:stick",
                "rarity": "uncommon",
                "components": { "minecraft:enchantment_glint_override": true }
            });
            write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
            items.push(name.clone());
        } else if name == "builders_tea" {
            // BuildersTeaItem: 16 a stack, drunk over 42 ticks (`UseAnim.DRINK`), always edible,
            // 1 nutrition at .6 (1.2 saturation), Haste I for 3 minutes without particles or
            // icon, leaving a glass bottle.
            let doc = json!({
                "template": "minecraft:honey_bottle",
                "max_stack_size": 16,
                "components": {
                    "minecraft:food": { "nutrition": 1, "saturation": 1.2, "can_always_eat": true },
                    "minecraft:consumable": {
                        "consume_seconds": 2.1,
                        "animation": "drink",
                        "sound": "minecraft:entity.generic.drink",
                        "has_consume_particles": false,
                        "on_consume_effects": [{
                            "type": "minecraft:apply_effects",
                            "effects": [{
                                "id": "minecraft:haste",
                                "duration": 3600,
                                "amplifier": 0,
                                "ambient": false,
                                "show_particles": false,
                                "show_icon": false
                            }],
                            "probability": 1.0
                        }]
                    },
                    "minecraft:use_remainder": { "id": "minecraft:glass_bottle", "count": 1 }
                }
            });
            write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
            items.push(name.clone());
        } else if let Some(doc) = equipment::item(name) {
            // Diving gear, the extendo grip and sand paper: Create's numbers as components.
            write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
            items.push(name.clone());
        } else if facts.class.as_deref() == Some("BacktankBlockItem") {
            // `*_backtank_placeable`: Create's hidden block item; the backtank's own item places
            // its block here.
            continue;
        } else if matches!(name.as_str(), "schematic" | "schematic_and_quill") {
            // SchematicItem, SchematicAndQuillItem: `stacksTo(1)`; a schematic's file, anchor,
            // rotation and mirror are kept in `minecraft:custom_data` by the native mod, which
            // works their clicks.
            let doc = json!({ "template": "minecraft:stick", "max_stack_size": 1 });
            write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
            items.push(name.clone());
        } else if matches!(
            facts.class.as_deref(),
            Some("MinecartContraptionItem" | "MinecartCouplingItem")
        ) {
            // MinecartContraptionItem (a cart with its contraption in
            // `create:minecart_contraption_data`, placed on a rail by the native mod) and
            // MinecartCouplingItem (its clicks on carts are the native mod's): plain items of
            // Create's default stack size.
            let doc = json!({ "template": "minecraft:stick" });
            write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
            items.push(name.clone());
        } else if matches!(
            facts.class.as_deref(),
            Some("VerticalGearboxItem" | "BlazeBurnerBlockItem")
        ) {
            // VerticalGearboxItem (a gearbox on a vertical axis) and the empty blaze burner
            // (`BlazeBurnerBlockItem.empty`): block items of blocks that have their own item, so
            // plain items here whose placing (and the burner's capture) is the native mod's.
            let doc = json!({ "template": "minecraft:stick" });
            write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
            items.push(name.clone());
        } else if name == "belt_connector" {
            // BeltConnectorItem: a block item of the belt that never places it; its two clicks
            // on shafts are the native mod's (the first shaft kept in `minecraft:custom_data`).
            let doc = json!({ "template": "minecraft:stick" });
            write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
            items.push(name.clone());
        } else if name == "wrench" {
            // WrenchItem: `stacksTo(1)`; its use is the native mod's.
            let doc = json!({ "template": "minecraft:stick", "max_stack_size": 1 });
            write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
            items.push(name.clone());
        } else {
            let why = format!(
                "item {}: ported with its subsystem",
                facts.class.as_deref().unwrap_or("?")
            );
            pending.entry(why).or_default().push(name.clone());
        }
    }

    for (name, doc) in blocks::fluid_declarations() {
        write(&decl_dir.join(format!("fluid/{name}.json")), &pretty(&doc));
    }

    // AllFluids' blocks and buckets come with their fluids (`world`), not as declarations.

    // PackageStyles.STYLES' items (AllItems registers them in a loop, so the Java scan misses
    // them): `stacksTo(1)`; their address and contents are the native mod's, kept in
    // `minecraft:custom_data`. Throwing and placing them (PackageEntity) are not ported.
    for name in PACKAGES {
        let doc = package_item(name);
        write(&decl_dir.join(format!("item/{name}.json")), &pretty(&doc));
        items.push(name.to_owned());
    }

    // Furnace fuels: Create's (`data_maps/item/furnace_fuels`, read through `getBurnTime`) and no
    // other. A declaration copies its template's components, so a stick's or a barrel's fuel
    // would make every plain ingredient or basin burn in furnaces and blaze burners.
    let fuels: Value = fs::read(generated.join("data/neoforge/data_maps/item/furnace_fuels.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let burn_time = |name: &str| fuels["values"][format!("create:{name}")]["burn_time"].as_i64();
    let item_docs = items
        .iter()
        .map(|n| decl_dir.join(format!("item/{n}.json")))
        .chain(
            block_items
                .iter()
                .map(|n| decl_dir.join(format!("block/{n}.json"))),
        );
    for path in item_docs {
        let Some(mut doc) = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        else {
            continue;
        };
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let template = doc["template"].as_str().unwrap_or_default().to_owned();
        let components = doc
            .as_object_mut()
            .unwrap()
            .entry("components")
            .or_insert_with(|| json!({}));
        match burn_time(name) {
            Some(t) => {
                components["minecraft:cooking_fuel"] = json!({
                    "burn_time": t,
                    "speed_multiplier": "minecraft:cooking/speed_default"
                });
            }
            None if FUEL_TEMPLATES.contains(&template.as_str()) => {
                components["!minecraft:cooking_fuel"] = json!({});
            }
            None => continue,
        }
        write(&path, &pretty(&doc));
    }

    // AllCreativeModeTabs: the base and palettes tabs (with AllFluids' buckets).
    let mut tab_items = items.clone();
    tab_items.extend(["honey_bucket".to_owned(), "chocolate_bucket".to_owned()]);
    for (name, doc) in tabs::tabs(&java_root, &block_items, &tab_items) {
        write(
            &decl_dir.join(format!("creative_tab/{name}.json")),
            &pretty(&doc),
        );
    }

    // AllMenuTypes' menus: those opened with no block, as many slots as their ghost inventories
    // (`ListFilterItem.getFilterItemHandler`, `AttributeFilterMenu.createGhostInventory`,
    // `LinkedControllerItem.getFrequencyItems`, `BlueprintSection.getItems`,
    // `ScheduleMenu.slots`), and those of the blocks the port gives a
    // container of its own (a hopper's five slots for the schematicannon and table, a 9x4
    // chest's for the toolbox, `PackagePortBlockEntity`'s 18 for the frogport and postbox), and
    // the stock keeper's request menu with none of its own (`StockKeeperRequestMenu.addSlots`),
    // and a moving structure's chest, barrel, shulker box or other mod's container of one to six
    // rows (`MountedStorageMenus.createGeneric`) or dispenser (`createGeneric9x9`: its 3x3).
    // The schematicannon and table have data slots for what their screens show.
    for (name, slots) in [
        ("filter", 18),
        ("attribute_filter", 2),
        ("linked_controller", 12),
        ("crafting_blueprint", 11),
        ("schedule", 2),
        ("schematicannon", 5),
        ("schematic_table", 5),
        ("toolbox", 36),
        ("package_port", 18),
        ("stock_keeper_request", 0),
        ("moving_container_1", 9),
        ("moving_container_2", 18),
        ("moving_container_3", 27),
        ("moving_container_4", 36),
        ("moving_container_5", 45),
        ("moving_container_6", 54),
        ("moving_container_3x3", 9),
    ] {
        let doc = match name {
            "schematicannon" => json!({ "slots": slots, "data_slots": 8 }),
            "schematic_table" => json!({ "slots": slots, "data_slots": 1 }),
            _ => json!({ "slots": slots }),
        };
        write(&decl_dir.join(format!("menu/{name}.json")), &pretty(&doc));
    }

    // The engine's table: every Create block, in registry order, as a `Block` enum.
    let mut rs = String::from(
        "// @generated by tools/create-data from Create 6.0.11's MIT data. Do not edit.\n\n\
         /// Every Create block, in the order Horizon registers them (sorted by id).\n\
         #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]\n\
         #[repr(u16)]\npub enum Block {\n",
    );
    for b in &all {
        writeln!(rs, "    {},", camel(&b.name)).unwrap();
    }
    rs.push_str(
        "}\n\nimpl Block {\n    /// `create:<name>` without its namespace, by `Block as usize`.\n",
    );
    writeln!(rs, "    pub const NAMES: [&'static str; {}] = [", all.len()).unwrap();
    for b in &all {
        writeln!(rs, "        {:?},", b.name).unwrap();
    }
    rs.push_str("    ];\n\n    /// Stress impact per RPM (CStress.setImpact; 0 when Create sets none), by `Block as usize`.\n");
    writeln!(rs, "    pub const IMPACT: [f32; {}] = [", all.len()).unwrap();
    for b in &all {
        writeln!(rs, "        {:?},", b.java.impact.unwrap_or(0.0) as f32).unwrap();
    }
    rs.push_str("    ];\n\n    /// Stress capacity per RPM generated (CStress.setCapacity), by `Block as usize`.\n");
    writeln!(rs, "    pub const CAPACITY: [f32; {}] = [", all.len()).unwrap();
    for b in &all {
        writeln!(rs, "        {:?},", b.java.capacity.unwrap_or(0.0) as f32).unwrap();
    }
    for (name, what, set) in [
        (
            "IMPACT_SET",
            "an impact, 0 too",
            { |b: &java::JavaFacts| b.impact.is_some() } as fn(&java::JavaFacts) -> bool,
        ),
        ("CAPACITY_SET", "a capacity", |b| b.capacity.is_some()),
    ] {
        let set: Vec<_> = all.iter().filter(|b| set(&b.java)).collect();
        writeln!(
            rs,
            "    ];\n\n    /// The blocks `CStress` has {what}, sorted.\n    \
             pub const {name}: [Block; {}] = [",
            set.len()
        )
        .unwrap();
        for b in set {
            writeln!(rs, "        Block::{},", camel(&b.name)).unwrap();
        }
    }
    rs.push_str("    ];\n\n    /// Every block, by `Block as usize`.\n");
    writeln!(rs, "    pub const ALL: [Block; {}] = [", all.len()).unwrap();
    for b in &all {
        writeln!(rs, "        Block::{},", camel(&b.name)).unwrap();
    }
    let names: Vec<String> = all.iter().map(|b| b.name.clone()).collect();
    let types = java::block_entity_types(&java_root, &names);
    let entities: std::collections::BTreeSet<_> = types.values().flatten().collect();
    rs.push_str(
        "    ];\n\n    /// The blocks with a block entity (`EntityBlock`: the blocks `AllBlockEntityTypes`\n    \
         /// registers one for), sorted.\n",
    );
    writeln!(
        rs,
        "    pub const WITH_ENTITY: [Block; {}] = [",
        entities.len()
    )
    .unwrap();
    for n in &entities {
        writeln!(rs, "        Block::{},", camel(n)).unwrap();
    }
    rs.push_str(
        "    ];\n\n    /// Create's block entity types (without `create:`), sorted, and the blocks with each.\n",
    );
    writeln!(
        rs,
        "    pub const ENTITY_TYPES: [(&str, &[Block]); {}] = [",
        types.len()
    )
    .unwrap();
    for (id, blocks) in &types {
        let blocks: Vec<_> = (blocks.iter().map(|n| format!("Block::{}", camel(n)))).collect();
        writeln!(rs, "        ({id:?}, &[{}]),", blocks.join(", ")).unwrap();
    }
    let safe = generated.join("data/create/tags/block/safe_nbt.json");
    let safe = safe_nbt(&fs::read(&safe).unwrap_or_else(|e| panic!("{}: {e}", safe.display())));
    rs.push_str("    ];\n\n    /// Create's own blocks in its tag `create:safe_nbt`, sorted.\n");
    writeln!(rs, "    pub const SAFE_NBT: [Block; {}] = [", safe.len()).unwrap();
    for n in &safe {
        assert!(names.contains(n), "create:safe_nbt names no block {n}");
        writeln!(rs, "        Block::{},", camel(n)).unwrap();
    }
    rs.push_str(
        "    ];\n\n    /// The block named `name` (without `create:`); a binary search, done once per state\n    \
         /// when a world opens, never in a tick.\n    \
         pub fn from_name(name: &str) -> Option<Block> {\n        \
         Self::NAMES.binary_search(&name).ok().map(|i| Self::ALL[i])\n    }\n\n    \
         pub fn name(self) -> &'static str {\n        Self::NAMES[self as usize]\n    }\n\n    \
         pub fn impact(self) -> f32 {\n        Self::IMPACT[self as usize]\n    }\n\n    \
         pub fn capacity(self) -> f32 {\n        Self::CAPACITY[self as usize]\n    }\n\n    \
         /// Whether Create gives the block a block entity.\n    \
         pub fn has_block_entity(self) -> bool {\n        \
         Self::WITH_ENTITY.binary_search(&self).is_ok()\n    }\n\n    \
         /// Whether Create tags the block `create:safe_nbt`.\n    \
         pub fn has_safe_nbt(self) -> bool {\n        \
         Self::SAFE_NBT.binary_search(&self).is_ok()\n    }\n}\n",
    );
    let generated = out.join("src/engine/src/generated.rs");
    write(&generated, rs.as_bytes());
    // Keep the committed file in rustfmt's layout, so regenerating it changes nothing.
    let formatted = std::process::Command::new("rustfmt")
        .args(["--edition", "2024"])
        .arg(&generated)
        .status();
    if !formatted.is_ok_and(|s| s.success()) {
        eprintln!("create-data: rustfmt failed on {}", generated.display());
    }

    println!(
        "{} Create blocks: {} declared, {} items declared",
        all.len(),
        declared.len(),
        items.len()
    );
    for (why, names) in &pending {
        println!(
            "pending ({}): {} [{}...]",
            names.len(),
            why,
            names[..names.len().min(4)].join(", ")
        );
    }
}

/// The blocks of Create's that its block tag `safe_nbt` lists, sorted, without `create:`. The game's
/// tags in it have none of them; one of Create's own would have to be looked into.
fn safe_nbt(json: &[u8]) -> Vec<String> {
    let tag: Value = serde_json::from_slice(json).unwrap();
    let mut names: Vec<String> = (tag["values"].as_array().unwrap().iter())
        .filter_map(|v| {
            let id = v.as_str().or_else(|| v["id"].as_str()).unwrap();
            assert!(
                !id.starts_with("#create:"),
                "create:safe_nbt has {id} in it"
            );
            id.strip_prefix("create:").map(str::to_owned)
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

fn camel(name: &str) -> String {
    let mut out = String::new();
    for part in name.split('_') {
        let mut c = part.chars();
        if let Some(f) = c.next() {
            if out.is_empty() && f.is_ascii_digit() {
                out.push('N');
            }
            out.push(f.to_ascii_uppercase());
            out.extend(c);
        }
    }
    out
}

/// A package item's declaration: `PackageItem.getDescriptionId` names both kinds from one key,
/// `item.create.package` or `item.create.rare_package`, which the jar's language provides.
fn package_item(name: &str) -> Value {
    let key = if name.starts_with("rare_") {
        "item.create.rare_package"
    } else {
        "item.create.package"
    };
    json!({
        "template": "minecraft:stick",
        "max_stack_size": 1,
        "components": { "minecraft:item_name": { "translate": key } }
    })
}

/// `PackageStyles.STYLES`' item ids, in Create's order (the engine's `package::STYLES`).
const PACKAGES: [&str; 14] = [
    "cardboard_package_12x12",
    "cardboard_package_10x12",
    "cardboard_package_10x8",
    "cardboard_package_12x10",
    "rare_creeper_package",
    "rare_darcy_package",
    "rare_evan_package",
    "rare_jinx_package",
    "rare_kryppers_package",
    "rare_simi_package",
    "rare_starlotte_package",
    "rare_thunder_package",
    "rare_up_package",
    "rare_vector_package",
];

/// AllItems' plain foods: nutrition and saturation modifier.
fn food(name: &str) -> Option<(u32, f32)> {
    Some(match name {
        "bar_of_chocolate" => (6, 0.3),
        "sweet_roll" => (6, 0.8),
        "chocolate_glazed_berries" => (7, 0.8),
        "honeyed_apple" => (8, 0.8),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blocks_of_create_s_safe_nbt_come_sorted_without_the_game_s_tags() {
        let tag = r##"{"values": ["create:placard", "#minecraft:banners",
            {"id": "create:clipboard", "required": false}, "create:placard"]}"##;
        assert_eq!(safe_nbt(tag.as_bytes()), ["clipboard", "placard"]);
    }

    #[test]
    fn packages_take_create_s_shared_name_keys() {
        for name in PACKAGES {
            let doc = package_item(name);
            let expected = if name.starts_with("rare_") {
                "item.create.rare_package"
            } else {
                "item.create.package"
            };
            assert_eq!(
                doc["components"]["minecraft:item_name"]["translate"],
                json!(expected),
                "{name}"
            );
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../../create/data/create/sunrise/item/{name}.json"));
            let committed: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(
                committed["components"]["minecraft:item_name"]["translate"],
                json!(expected),
                "{name} committed"
            );
        }
    }
}
