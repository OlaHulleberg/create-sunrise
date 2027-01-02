//! Deterministic Sunrise 26.3 overlays from Create's pinned, MIT-licensed data.

pub(crate) mod items;
pub(crate) mod visuals;

use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::Path;

/// 1.21.1 ingredients (`{"item": x}`, `{"tag": t}`, lists of them) as 26.3 writes them (`"x"`,
/// `"#t"`, lists of strings). Anything else is left as it is.
fn ingredient(v: &Value) -> Value {
    match v {
        // A `neoforge:block_tag` ingredient (Create's data) keeps its shape; only the tag's 26.3
        // name changes.
        Value::Object(o) if o.get("type").and_then(Value::as_str) == Some("neoforge:block_tag") => {
            let mut o = o.clone();
            if let Some(t) = o.get("tag").and_then(Value::as_str) {
                let t = renamed_tag(t).to_string();
                o.insert("tag".into(), Value::String(t));
            }
            Value::Object(o)
        }
        Value::Object(o) if o.len() == 1 && o.get("item").is_some_and(Value::is_string) => {
            Value::String(renamed_item(o["item"].as_str().unwrap()).to_string())
        }
        Value::String(s) if !s.starts_with('#') => Value::String(renamed_item(s).to_string()),
        Value::Object(o) if o.len() == 1 && o.get("tag").is_some_and(Value::is_string) => {
            Value::String(format!("#{}", o["tag"].as_str().unwrap()))
        }
        Value::Array(a) => {
            let items: Vec<Value> = a.iter().map(ingredient).collect();
            if items.len() == 1 && items[0].as_str().is_some_and(|s| s.starts_with('#')) {
                items[0].clone()
            } else {
                Value::Array(items)
            }
        }
        other => other.clone(),
    }
}

/// A vanilla tag Create's 1.21.1 data names by a name 26.3 changed.
fn renamed_tag(tag: &str) -> &str {
    match tag {
        "minecraft:convertable_to_mud" => "minecraft:convertible_to_mud",
        t => t,
    }
}

/// A vanilla item Create's 1.21.1 data names by a name 26.3 changed (1.21.9 renamed the chain).
fn renamed_item(item: &str) -> &str {
    match item {
        "minecraft:chain" => "minecraft:iron_chain",
        i => i,
    }
}

/// A recipe in 26.3's syntax, or `None` when its `neoforge:conditions` name another mod.
fn convert_recipe(mut doc: Value) -> Option<Value> {
    let o = doc.as_object_mut()?;
    if let Some(Value::Array(conds)) = o.remove("neoforge:conditions") {
        for c in conds {
            let ok = match c["type"].as_str() {
                Some("neoforge:mod_loaded") => {
                    matches!(c["modid"].as_str(), Some("create" | "minecraft"))
                }
                Some("neoforge:not") => match c["value"]["type"].as_str() {
                    Some("neoforge:mod_loaded") => {
                        !matches!(c["value"]["modid"].as_str(), Some("create" | "minecraft"))
                    }
                    _ => false,
                },
                _ => false,
            };
            if !ok {
                return None;
            }
        }
    }
    for key in ["ingredient", "base", "template", "addition"] {
        if let Some(v) = o.get(key) {
            let c = ingredient(v);
            o.insert(key.into(), c);
        }
    }
    if let Some(Value::Object(k)) = o.get_mut("key") {
        for v in k.values_mut() {
            *v = ingredient(v);
        }
    }
    if let Some(Value::Array(list)) = o.get_mut("ingredients") {
        for v in list.iter_mut() {
            *v = ingredient(v);
        }
    }
    // A result names its item by `id` (crafting, cooking) or, in Create's 1.21.1 processing
    // recipes, also by `item`.
    let rename = |r: &mut Value| {
        for key in ["id", "item"] {
            if let Some(Value::String(i)) = r.get_mut(key) {
                *i = renamed_item(i).to_string();
            }
        }
    };
    if let Some(r) = o.get_mut("result") {
        rename(r);
    }
    if let Some(Value::Array(list)) = o.get_mut("results") {
        list.iter_mut().for_each(rename);
    }
    // A sequenced assembly's steps are recipes of their own, nested.
    if let Some(Value::Array(steps)) = o.get_mut("sequence") {
        for step in steps.iter_mut() {
            if let Some(c) = convert_recipe(step.take()) {
                *step = c;
            }
        }
    }
    Some(doc)
}
/// `GearboxBlock.getDrops`: a gearbox on a horizontal axis drops one vertical gearbox, whatever
/// the loot table says (no explosion decay); an upright one keeps the table's drop.
fn gearbox_drops(doc: &mut Value) {
    let Some(pools) = doc.get_mut("pools").and_then(Value::as_array_mut) else {
        return;
    };
    let Some(pool) = pools.first_mut().and_then(Value::as_object_mut) else {
        return;
    };
    let axis_y = json!({
        "type": "minecraft:match_block",
        "blocks": "create:gearbox",
        "state": { "axis": "y" }
    });
    let upright = match pool.shift_remove("condition") {
        Some(condition) => all_of(vec![condition, axis_y.clone()]),
        None => axis_y.clone(),
    };
    pool.insert("condition".into(), upright);
    pools.push(json!({
        "bonus_rolls": 0.0,
        "condition": { "type": "minecraft:inverted", "term": axis_y },
        "entries": [{ "type": "minecraft:item", "name": "create:vertical_gearbox" }],
        "rolls": 1.0
    }));
}

/// Create's blocks whose drop keeps what their item held, in the port's terms: vanilla custom data
/// in place of Create's Java-only component types, read from the block entity's saved fields, and
/// the item's own components as the block entity keeps them (the game stores a placed item's name
/// there, where `copy_name` doesn't look).
fn kept_drops(block: &str, doc: &mut Value) {
    let custom = |ops: Value| json!({ "type": "minecraft:copy_custom_data", "source": "block_entity", "ops": ops });
    let replace = |from: &str, to: &str| json!({ "source": from, "target": to, "op": "replace" });
    let components = json!({ "type": "minecraft:copy_components", "source": "block_entity" });
    let modifiers = if block.ends_with("_toolbox") {
        let mut name = components;
        name["include"] = json!(["minecraft:custom_name"]);
        vec![
            name,
            custom(json!([
                replace("Items", "\"create:toolbox_inventory\".Items"),
                replace("Compartments", "\"create:toolbox_inventory\".Compartments"),
                replace("UniqueId", "\"create:toolbox_uuid\""),
            ])),
        ]
    } else if block.ends_with("_backtank") {
        // `BacktankBlock.getDrops`: every component it was placed with, then the air it has now.
        vec![
            components,
            custom(json!([replace("Air", "\"create:backtank_air\"")])),
        ]
    } else if block == "schematicannon" {
        let option = |i: usize, name: &str| {
            replace(
                &format!("Schematicannon[0].Nums[{i}]"),
                &format!("\"create:schematicannon_options\".{name}"),
            )
        };
        vec![custom(json!([
            option(1, "replace_mode"),
            option(2, "skip_missing"),
            option(3, "replace_block_entities"),
        ]))]
    } else {
        return;
    };
    doc["pools"][0]["entries"][0]["modifier"] = modifiers.into();
}

fn all_of(terms: Vec<Value>) -> Value {
    json!({ "type": "minecraft:all_of", "terms": terms })
}

fn convert_type(o: &mut Map<String, Value>, key: &str) {
    if !o.contains_key("type")
        && let Some(kind @ Value::String(_)) = o.get(key).cloned()
    {
        o.remove(key);
        o.insert("type".into(), kind);
    }
}

fn convert_match_block(o: &mut Map<String, Value>) {
    // 26.3's `match_block` takes a `BlockPredicate`, not a `block_state_property`.
    if o.get("type").and_then(Value::as_str) == Some("minecraft:block_state_property") {
        o.insert("type".into(), json!("minecraft:match_block"));
        if let Some(block) = o.remove("block") {
            o.insert("blocks".into(), block);
        }
        if let Some(properties) = o.remove("properties") {
            o.insert("state".into(), properties);
        }
    }
}

#[derive(Clone, Copy)]
enum LootNode {
    Table,
    Pool,
    Entry,
    Modifier,
    Predicate,
}

/// Follow the loot slots, not arbitrary modifier or predicate payloads (which can contain NBT).
fn visit_loot(
    doc: &mut Value,
    node: LootNode,
    at: &str,
    visit: &mut impl FnMut(LootNode, &mut Map<String, Value>, &str) -> Result<(), String>,
) -> Result<(), String> {
    use LootNode::*;
    enum Shape {
        Single,
        List,
        SingleOrList,
    }
    use Shape::*;

    let o = doc
        .as_object_mut()
        .ok_or_else(|| format!("{at}: expected an object"))?;
    visit(node, o, at)?;
    let kind = o
        .get("type")
        .and_then(Value::as_str)
        .filter(|kind| !kind.is_empty());
    if matches!(node, Modifier | Predicate) && kind.is_none() {
        return Err(format!("{at}.type: expected a type string"));
    }
    let kind = kind.map(|kind| kind.strip_prefix("minecraft:").unwrap_or(kind).to_owned());
    for (field, child) in o {
        let (next, shape) = match (node, field.as_str(), kind.as_deref()) {
            (Table, "pools", _) => (Pool, List),
            (Pool, "entries", _)
            | (Entry, "children", Some("alternatives" | "group" | "sequence"))
            | (Modifier, "entries", Some("set_contents")) => (Entry, List),
            (Pool | Entry | Modifier, "condition", _) => (Predicate, Single),
            (Table | Pool | Entry, "modifier", _)
            | (Modifier, "modifier", Some("modify_contents"))
            | (Modifier, "on_pass" | "on_fail", Some("filtered")) => (Modifier, SingleOrList),
            (Entry, "value", Some("loot_table")) => (Table, SingleOrList),
            (Modifier, "functions", Some("sequence")) => (Modifier, List),
            (Predicate, "terms", Some("all_of" | "any_of")) => (Predicate, List),
            (Predicate, "term", Some("inverted")) => (Predicate, Single),
            _ => continue,
        };
        let path = format!("{at}.{field}");
        let accepts_ref = matches!(next, Table | Modifier | Predicate);
        match child {
            Value::Array(children) if !matches!(shape, Single) => {
                for (i, child) in children.iter_mut().enumerate() {
                    if !accepts_ref || !child.is_string() {
                        visit_loot(child, next, &format!("{path}[{i}]"), visit)?;
                    }
                }
            }
            Value::String(_) if accepts_ref => (),
            _ if matches!(shape, List) => return Err(format!("{path}: expected an array")),
            child => visit_loot(child, next, &path, visit)?,
        }
    }
    Ok(())
}

/// A 1.21.1 loot table with 26.3's singular conditions, type discriminators and modifiers.
fn convert_loot(doc: &mut Value) -> Result<(), String> {
    use LootNode::*;
    visit_loot(doc, Table, "$", &mut |node, o, at| {
        match node {
            Predicate => {
                convert_type(o, "condition");
                convert_match_block(o);
            }
            Modifier => convert_type(o, "function"),
            _ => {}
        }
        if matches!(node, Pool | Entry | Modifier)
            && let Some(conditions) = o.shift_remove("conditions")
        {
            if o.contains_key("condition") {
                return Err(format!("{at}.conditions: conflicts with condition"));
            }
            let Value::Array(mut terms) = conditions else {
                return Err(format!("{at}.conditions: expected an array"));
            };
            let condition = match terms.len() {
                0 => None,
                1 => terms.pop(),
                _ => Some(all_of(terms)),
            };
            if let Some(condition) = condition {
                o.insert("condition".into(), condition);
            }
        }
        if matches!(node, Table | Pool | Entry)
            && let Some(f) = o.remove("functions")
        {
            o.insert("modifier".into(), f);
        }
        Ok(())
    })
}

// Enchantment effects keep their existing conversion; their payloads are not loot tables.
fn convert_enchantment_loot(doc: &mut Value) {
    match doc {
        Value::Object(o) => {
            if let Some(f) = o.remove("functions") {
                o.insert("modifier".into(), f);
            }
            convert_type(o, "condition");
            convert_type(o, "function");
            convert_match_block(o);
            o.values_mut().for_each(convert_enchantment_loot);
        }
        Value::Array(a) => a.iter_mut().for_each(convert_enchantment_loot),
        _ => {}
    }
}

/// A configured feature as 26.3 reads it. Its configuration is beside its type, not under
/// `config`, and its block states are `{"id", "properties"}`, or a bare id without properties. A
/// mod's feature takes no lists, so `create:layered_ore` (`glue::layered_ore`) has its patterns
/// as JSON in a text.
fn convert_feature(doc: &mut Value) {
    convert_states(doc);
    let Some(o) = doc.as_object_mut() else {
        return;
    };
    if let Some(Value::Object(config)) = o.remove("config") {
        o.extend(config);
    }
    if let Some(patterns) = o.get_mut("layer_patterns") {
        *patterns = Value::String(patterns.to_string());
    }
}

/// 1.21.1's block states (`{"Name", "Properties"}`) as 26.3's codec reads them, everywhere inside.
fn convert_states(v: &mut Value) {
    match v {
        Value::Object(o) => {
            if let Some(Value::String(name)) = o.get("Name").cloned() {
                *v = match o.get("Properties") {
                    Some(p @ Value::Object(_)) => json!({"id": name, "properties": p}),
                    _ => Value::String(name),
                };
                return;
            }
            o.values_mut().for_each(convert_states);
        }
        Value::Array(a) => a.iter_mut().for_each(convert_states),
        _ => {}
    }
}

const TELEPORTING: &str = "data/c/tags/entity_type/teleporting_not_supported.json";

/// Create's moving structures in `c:teleporting_not_supported`, each only if it is there: the game
/// takes no mod's entity into an entity tag, and one it can't find leaves the whole tag empty,
/// what other mods put in it too.
fn not_teleported(files: &BTreeMap<String, Vec<u8>>) -> Option<Value> {
    let doc: Value = serde_json::from_slice(files.get(TELEPORTING)?).ok()?;
    let names = doc["values"].as_array()?.iter();
    let values: Vec<Value> = names
        .map(|id| json!({ "id": id, "required": false }))
        .collect();
    Some(json!({ "replace": true, "values": values }))
}

/// The data 26.3 reads, outside loadable Create data that needs an omission overlay.
fn kept(path: &str) -> bool {
    path.ends_with(".json")
        && !path.contains("/.")
        && [
            "data/create/recipe/",
            "data/create/loot_table/",
            "data/create/tags/",
            "data/minecraft/tags/",
            "data/c/tags/",
            "data/create/worldgen/",
            "data/create/neoforge/biome_modifier/",
            "data/create/enchantment/",
            "data/create/damage_type/",
        ]
        .iter()
        .any(|prefix| path.starts_with(prefix))
}

/// The `c:` tag files the port writes (`c_tags`), item tags or (`blocks`) block tags: for each
/// `c:` tag Create's recipes and item tags (or its block tags) name (and the `c:` tags those name
/// in turn), the vanilla members the port gives it after the members of Create's own file at that
/// path, if there is one; (file, contents). A mod's block tag naming a `c:` tag nothing defines
/// stops the game at startup.
fn c_tag_files(files: &BTreeMap<String, Vec<u8>>, blocks: bool) -> Vec<(String, Value)> {
    let (kind, members): (_, fn(&str) -> Vec<String>) = if blocks {
        ("block", crate::c_tags::block_members)
    } else {
        ("item", crate::c_tags::members)
    };
    let mut named = std::collections::BTreeSet::new();
    for (path, bytes) in files {
        let data = if blocks {
            path.contains("/tags/block/")
        } else {
            path.starts_with("data/create/recipe/") || path.contains("/tags/item/")
        };
        if data
            && kept(path)
            && let Ok(doc) = serde_json::from_slice::<Value>(bytes)
        {
            crate::c_tags::named(&doc, &mut named);
        }
    }
    let mut out = Vec::new();
    let mut done = std::collections::BTreeSet::new();
    while let Some(path) = named.pop_first() {
        if !done.insert(path.clone()) {
            continue;
        }
        let members = members(&path);
        if members.is_empty() {
            continue;
        }
        for m in &members {
            if let Some(t) = m.strip_prefix("#c:") {
                named.insert(t.to_owned());
            }
        }
        let rel = format!("data/c/tags/{kind}/{path}.json");
        let mut values: Vec<Value> = files
            .get(&rel)
            .and_then(|b| serde_json::from_slice::<Value>(b).ok())
            .and_then(|d| d["values"].as_array().cloned())
            .unwrap_or_default();
        for m in members {
            if !values.iter().any(|v| v.as_str() == Some(m.as_str())) {
                values.push(Value::String(m));
            }
        }
        out.push((rel, json!({ "values": values })));
    }
    out
}

/// The mod's own file that keeps a data file of the jar layer from loading: a data map removes
/// the jar's entries (layers of data maps merge, and the host reads a data map's `remove` list),
/// any other file fails a load condition (the top layer's file is the one read): Create's own
/// condition form, `neoforge:mod_loaded`, naming a mod id no mod has. `None` where the mod cannot: tags merge and have no removal in
/// 26.3, and a mod's files stay in its own namespace (the jar's `data/neoforge/data_maps` load).
fn left_out(path: &str, bytes: &[u8]) -> Option<Value> {
    // Create's damage types are data (`kept`), not omission overlays: `EntityRef::hurt` takes a
    // data-driven type.
    if !path.starts_with("data/create/")
        || path.contains("/tags/")
        || path.starts_with("data/create/damage_type/")
        // The game no longer reads the folder (`worldgen/feature` has them).
        || path.starts_with("data/create/worldgen/configured_feature/")
    {
        return None;
    }
    if path.contains("/data_maps/") {
        let doc: Value = serde_json::from_slice(bytes).ok()?;
        let keys: Vec<&String> = doc["values"].as_object()?.keys().collect();
        return Some(json!({ "remove": keys }));
    }
    Some(json!({ "neoforge:conditions": [
        { "type": "neoforge:mod_loaded", "modid": NO_MOD }
    ] }))
}

/// A mod id no mod has (ids are lower case, and this one is the port's own).
const NO_MOD: &str = "create_horizon_left_out";

// The tag points to ac0c444d9828da3453ae8cc65338e8de063286fb, matching the pinned 6.0.10 jar.
// Pin the src/generated subtree rather than walking src/main/resources/assets (All Rights Reserved).
const GENERATED_TREE: &str = "a537ebce356393ce32d5fbcf209c5c447a53683f";
// SHA-256 of the sorted `resources/` blob paths (relative to resources), each followed by
// a NUL, its Git blob id and a newline. A saved tree is the same input as the API response.
const GENERATED_BLOBS: &str = "8bd3ff1825175b5fdacccfe70a92cbf49287014bdf67c420cb1ec2447d46a996";

fn generated_tree(local: Option<&Path>) -> Result<BTreeMap<String, String>, String> {
    let input: Box<dyn Read> = if let Some(path) = local {
        Box::new(fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?)
    } else {
        let url = format!(
            "https://api.github.com/repos/Creators-of-Create/Create/git/trees/{GENERATED_TREE}?recursive=1"
        );
        // Send the CI credential only to the pinned GitHub API URL, never to a redirect.
        let agent = ureq::AgentBuilder::new()
            .user_agent("create-data")
            .redirects(0)
            .build();
        let mut request = agent.get(&url);
        if let Ok(token) = std::env::var("GITHUB_TOKEN")
            && !token.is_empty()
        {
            request = request.set("Authorization", &format!("Bearer {token}"));
        }
        request
            .call()
            .map_err(|e| format!("{url}: {e}"))?
            .into_reader()
    };
    let tree: Value = serde_json::from_reader(input).map_err(|e| format!("MIT tree: {e}"))?;
    if tree["sha"] != GENERATED_TREE || tree["truncated"] != false {
        return Err("expected the complete pinned Create src/generated tree".into());
    }
    let entries = tree["tree"].as_array().ok_or("missing MIT tree entries")?;
    let blobs: BTreeMap<String, String> = entries
        .iter()
        .filter(|entry| entry["type"] == "blob")
        .filter_map(|entry| {
            let path = entry["path"].as_str()?.strip_prefix("resources/")?;
            Some((path.to_owned(), entry["sha"].as_str()?.to_owned()))
        })
        .collect();
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    for (path, sha) in &blobs {
        digest.update(path);
        digest.update(b"\0");
        digest.update(sha);
        digest.update(b"\n");
    }
    if format!("{:x}", digest.finalize()) != GENERATED_BLOBS {
        return Err("MIT tree blob list differs from the pinned source".into());
    }
    Ok(blobs)
}

fn open_jar(path: &Path) -> Result<zip::ZipArchive<fs::File>, String> {
    let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    zip::ZipArchive::new(file).map_err(|e| format!("{}: {e}", path.display()))
}

fn jar_bytes(jar: &mut zip::ZipArchive<fs::File>, path: &str) -> Result<Vec<u8>, String> {
    let mut entry = jar.by_name(path).map_err(|e| format!("{path}: {e}"))?;
    let mut bytes = Vec::with_capacity(entry.size() as usize);
    entry
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{path}: {e}"))?;
    Ok(bytes)
}

fn read_data(jar: &mut zip::ZipArchive<fs::File>) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let paths: Vec<String> = jar
        .file_names()
        .filter(|p| {
            p.ends_with(".json")
                && !p.contains("/.")
                && (p.starts_with("data/create/")
                    || p.starts_with("data/minecraft/tags/")
                    || p.starts_with("data/c/tags/"))
        })
        .map(str::to_owned)
        .collect();
    paths
        .into_iter()
        .map(|p| Ok((p.clone(), jar_bytes(jar, &p)?)))
        .collect()
}

/// The one file of Create 6.0.11's data that asks for something else than the jar's (6.0.10): a
/// mechanical crafter is made of any crafting table (`PLAYER_WORKSTATIONS_CRAFTING_TABLES`).
fn as_in_6_0_11(data: &mut BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    const CRAFTER: &str = "data/create/recipe/crafting/kinetics/mechanical_crafter.json";
    let bytes = data.get_mut(CRAFTER).ok_or(CRAFTER)?;
    let mut doc: Value = serde_json::from_slice(bytes).map_err(|e| format!("{CRAFTER}: {e}"))?;
    let table = &mut doc["key"]["R"];
    if *table != json!({ "item": "minecraft:crafting_table" }) {
        return Err(format!("{CRAFTER}: no crafting table in its key"));
    }
    *table = json!({ "tag": "c:player_workstations/crafting_tables" });
    *bytes = crate::pretty(&doc);
    Ok(())
}

/// The files under `dir`, by their paths from `root`.
fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    for e in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let p = e.map_err(|e| e.to_string())?.path();
        if p.is_dir() {
            walk(root, &p, out)?;
        } else {
            let rel = p
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.insert(rel, fs::read(&p).map_err(|e| e.to_string())?);
        }
    }
    Ok(())
}

fn git_blob(bytes: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    let mut digest = Sha1::new();
    digest.update(format!("blob {}\0", bytes.len()));
    digest.update(bytes);
    format!("{:x}", digest.finalize())
}

/// `compile` owns the startup declarations, top-level advancements and the block tags of
/// [`crate::blocks::CLASS_TAGS`] and [`crate::blocks::SOURCE_TAGS`]. `registry` owns all other
/// Create data JSON, its additions to vanilla and convention tags, and simple item definitions.
fn compile_advancement(path: &str) -> bool {
    path.strip_prefix("data/create/advancement/")
        .is_some_and(|name| !name.contains('/') && name.ends_with(".json"))
}

fn compile_tag(path: &str) -> bool {
    (crate::blocks::CLASS_TAGS.iter().map(|(name, _)| name))
        .chain(&crate::blocks::SOURCE_TAGS)
        .any(|name| path == format!("data/create/tags/block/{name}.json"))
}

const MANDATORY_NOTICES: &[(&str, &[u8])] = &[
    ("LICENSE", include_bytes!("../../../LICENSE")),
    (
        "NOTICE.md",
        include_bytes!("../../../THIRD_PARTY_NOTICES.md"),
    ),
];

fn owned(path: &str) -> bool {
    (path.starts_with("data/create/")
        && !path.starts_with("data/create/sunrise/")
        && !compile_advancement(path)
        && !compile_tag(path))
        || path.starts_with("data/minecraft/tags/")
        || path.starts_with("data/c/tags/")
        || path.starts_with("assets/create/items/")
        || visuals::owns(path)
}

fn data_overlays(files: &BTreeMap<String, Vec<u8>>) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut out = BTreeMap::new();
    for (path, bytes) in files {
        if !owned(path) || !kept(path) || path.contains("/tags/") {
            continue;
        }
        let mut doc: Value = serde_json::from_slice(bytes).map_err(|e| format!("{path}: {e}"))?;
        if path.starts_with("data/create/recipe/") {
            let Some(converted) = convert_recipe(doc) else {
                continue;
            };
            doc = converted;
        } else if path.starts_with("data/create/worldgen/configured_feature/") {
            convert_feature(&mut doc);
        } else if path.starts_with("data/create/loot_table/") {
            convert_loot(&mut doc).map_err(|e| format!("{path}: {e}"))?;
            let block = path
                .strip_prefix("data/create/loot_table/blocks/")
                .and_then(|p| p.strip_suffix(".json"));
            match block {
                Some("gearbox") => gearbox_drops(&mut doc),
                Some(block) => kept_drops(block, &mut doc),
                None => {}
            }
        } else if path.starts_with("data/create/enchantment/") {
            convert_enchantment_loot(&mut doc);
        }
        // 26.3's directory for configured features is `feature`.
        let dest = path.replace("/worldgen/configured_feature/", "/worldgen/feature/");
        out.insert(dest, crate::pretty(&doc));
    }
    // Omission overlays also cover source paths renamed above, but leave the mergeable tags
    // and compile-owned advancements alone. The jar still supplies unchanged files.
    for (path, bytes) in files {
        if owned(path)
            && !out.contains_key(path)
            && let Some(doc) = left_out(path, bytes)
        {
            out.insert(path.clone(), crate::pretty(&doc));
        }
    }
    if let Some(doc) = not_teleported(files) {
        out.insert(TELEPORTING.into(), crate::pretty(&doc));
    }
    for blocks in [false, true] {
        for (path, doc) in c_tag_files(files, blocks) {
            out.insert(path, crate::pretty(&doc));
        }
    }
    Ok(out)
}

pub fn generate(
    mod_dir: &Path,
    jar_path: &Path,
    tree_path: Option<&Path>,
    audit_path: Option<&Path>,
    check: bool,
) -> Result<(), String> {
    let pin = &crate::jar::CREATE;
    let sha =
        crate::jar::sha512_of(jar_path).map_err(|e| format!("{}: {e}", jar_path.display()))?;
    if sha != pin.sha512 {
        return Err(format!(
            "{}: expected pinned Create {} (SHA-512 {})",
            jar_path.display(),
            pin.version,
            pin.sha512
        ));
    }
    let tree = generated_tree(tree_path)?;
    let mut jar = open_jar(jar_path)?;
    let mut data = read_data(&mut jar)?;
    for (path, bytes) in &data {
        if tree.get(path) != Some(&git_blob(bytes)) {
            return Err(format!(
                "{path}: the pinned jar entry does not match an MIT source blob"
            ));
        }
    }
    as_in_6_0_11(&mut data)?;
    let mut output = data_overlays(&data)?;
    let data_count = output.len();

    let visual_assets = visuals::assets(|path| jar.index_for_name(path).is_some())?;
    let visual_count = visual_assets.len();
    let mut declarations = BTreeMap::new();
    walk(
        mod_dir,
        &mod_dir.join("data/create/sunrise"),
        &mut declarations,
    )?;
    let models = items::item_models(&declarations, |p| jar.index_for_name(p).is_some());
    let mut audit = String::from(
        "# Create registry item-definition licence audit\n\nPinned jar: Create 6.0.10 for Minecraft 1.21.1, Modrinth `UjX6dr61`. Source: `mc1.21.1-6.0.10` (`ac0c444d9828da3453ae8cc65338e8de063286fb`), MIT `src/generated` tree `a537ebce356393ce32d5fbcf209c5c447a53683f`. Create's `LICENSE.md` excludes `src/main/resources/assets/`, which is not used. An item definition names models by id only, never their geometry or textures, and every model it names must be in the pinned jar, where it stays: the player's game reads it from there. The audit notes where a named model is also an MIT generated blob.\n\n| Definition | Decision | Evidence or reason |\n|---|---|---|\n",
    );
    use std::fmt::Write as _;
    for (path, model) in models {
        let (decision, reason) = if visual_assets.contains_key(&path) {
            (
                "In",
                "Port-authored special model; only references original part IDs".to_owned(),
            )
        } else {
            let definition = model.definition();
            let named = items::named_models(&definition);
            match named
                .iter()
                .map(|id| items::model_path(id))
                .find(|target| jar.index_for_name(target).is_none())
            {
                Some(target) => ("Out", format!("No `{target}` in the pinned jar")),
                None => {
                    let mut reasons = Vec::new();
                    for id in &named {
                        let target = items::model_path(id);
                        reasons.push(match tree.get(&target) {
                            Some(blob) if git_blob(&jar_bytes(&mut jar, &target)?) == *blob => {
                                format!("`{target}` matches MIT blob `{blob}`")
                            }
                            _ => format!("names `{target}` by id"),
                        });
                    }
                    output.insert(path.clone(), crate::pretty(&definition));
                    ("In", reasons.join("; "))
                }
            }
        };
        writeln!(audit, "| `{path}` | {decision} | {reason} |").unwrap();
    }
    if let Some(path) = audit_path {
        fs::write(path, audit).map_err(|e| format!("{}: {e}", path.display()))?;
    }

    let item_count = output.len() - data_count;
    output.extend(visual_assets);

    let mut current = BTreeMap::new();
    for tree in ["data", "assets"] {
        let dir = mod_dir.join(tree);
        if dir.exists() {
            walk(mod_dir, &dir, &mut current)?;
        }
    }
    current.retain(|path, _| owned(path));
    for &(path, bytes) in MANDATORY_NOTICES {
        output.insert(path.into(), bytes.to_vec());
        match fs::read(mod_dir.join(path)) {
            Ok(bytes) => {
                current.insert(path.into(), bytes);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{path}: {e}")),
        }
    }
    for stale in current.keys().filter(|path| !output.contains_key(*path)) {
        if check {
            return Err(format!(
                "stale registry output: {stale} (rerun create-data registry)"
            ));
        }
        fs::remove_file(mod_dir.join(stale)).map_err(|e| format!("{stale}: {e}"))?;
    }
    for (path, bytes) in output {
        if current.get(&path) == Some(&bytes) {
            continue;
        }
        if check {
            return Err(format!(
                "missing or changed registry output: {path} (rerun create-data registry)"
            ));
        }
        let file = mod_dir.join(path);
        fs::create_dir_all(file.parent().unwrap())
            .map_err(|e| format!("{}: {e}", file.display()))?;
        fs::write(&file, bytes).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    println!(
        "{data_count} data overlays, {item_count} verified item definitions and {visual_count} visual assets"
    );
    Ok(())
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn registry_overlays_do_not_replace_compile_outputs_or_unchanged_tags() {
        let files = BTreeMap::from([
            ("data/create/advancement/root.json".into(), b"{}".to_vec()),
            (
                "data/create/advancement/recipes/chain.json".into(),
                b"{}".to_vec(),
            ),
            (
                "data/create/sunrise/block/shaft.json".into(),
                b"{}".to_vec(),
            ),
            ("data/create/tags/item/raw.json".into(), b"{}".to_vec()),
            (
                "data/c/tags/fluid/tea.json".into(),
                br#"{"values": ["create:flowing_tea", "create:tea"]}"#.to_vec(),
            ),
            (
                "data/create/recipe/shaft.json".into(),
                br#"{ "ingredient": { "item": "minecraft:chain" } }"#.to_vec(),
            ),
        ]);
        let overlays = data_overlays(&files).unwrap();
        assert_eq!(overlays.len(), 2);
        assert!(!overlays.contains_key("data/create/tags/item/raw.json"));
        assert!(!overlays.contains_key("data/c/tags/fluid/tea.json"));
        let recipe: Value =
            serde_json::from_slice(&overlays["data/create/recipe/shaft.json"]).unwrap();
        assert_eq!(recipe["ingredient"], "minecraft:iron_chain");
        let unlock: Value =
            serde_json::from_slice(&overlays["data/create/advancement/recipes/chain.json"])
                .unwrap();
        assert_eq!(unlock["neoforge:conditions"][0]["modid"], NO_MOD);
    }

    #[test]
    fn keeps_left_out_jar_data_out() {
        let recipe = left_out("data/create/recipe/crushing/tin_ore.json", b"{}").unwrap();
        assert_eq!(
            recipe["neoforge:conditions"][0],
            json!({ "type": "neoforge:mod_loaded", "modid": NO_MOD })
        );
        let old = "data/create/worldgen/configured_feature/zinc_ore.json";
        assert!(left_out(old, b"{}").is_none());
        let map = left_out(
            "data/create/data_maps/item/fuels.json",
            br#"{"values": {"create:a": 1, "create:b": 2}}"#,
        )
        .unwrap();
        assert_eq!(map, json!({ "remove": ["create:a", "create:b"] }));
        assert!(left_out("data/create/tags/item/x.json", b"{}").is_none());
        assert!(left_out("data/create/damage_type/crush.json", b"{}").is_none());
        assert!(left_out("data/neoforge/data_maps/block/waxables.json", b"{}").is_none());
    }

    #[test]
    fn keeps_damage_types() {
        assert!(kept("data/create/damage_type/crush.json"));
        assert!(kept("data/create/damage_type/mechanical_saw.json"));
    }

    #[test]
    fn converts_1_21_1_ingredients() {
        let r = json!({"type": "minecraft:crafting_shaped",
            "key": {"A": {"item": "create:andesite_alloy"}, "B": {"tag": "c:ingots/iron"}},
            "pattern": ["AB"], "result": {"id": "create:shaft", "count": 8}});
        let c = convert_recipe(r).unwrap();
        assert_eq!(c["key"]["A"], "create:andesite_alloy");
        assert_eq!(c["key"]["B"], "#c:ingots/iron");
        let s = json!({"type": "minecraft:crafting_shapeless",
            "ingredients": [[{"item": "a:b"}, {"item": "c:d"}], {"tag": "x:y"}]});
        let c = convert_recipe(s).unwrap();
        assert_eq!(c["ingredients"][0], json!(["a:b", "c:d"]));
        assert_eq!(c["ingredients"][1], "#x:y");
        let a = json!({"type": "create:sequenced_assembly", "ingredient": {"tag": "c:plates/gold"},
            "sequence": [{"type": "create:deploying",
                "ingredients": [{"item": "a:b"}, [{"tag": "c:nuggets/iron"}, {"tag": "c:nuggets/zinc"}]]}]});
        let c = convert_recipe(a).unwrap();
        assert_eq!(c["ingredient"], "#c:plates/gold");
        assert_eq!(c["sequence"][0]["ingredients"][0], "a:b");
        assert_eq!(
            c["sequence"][0]["ingredients"][1],
            json!(["#c:nuggets/iron", "#c:nuggets/zinc"])
        );
        let m = json!({"type": "create:mixing", "ingredients": [
            {"type": "neoforge:block_tag", "tag": "minecraft:convertable_to_mud"}]});
        let c = convert_recipe(m).unwrap();
        assert_eq!(c["ingredients"][0]["tag"], "minecraft:convertible_to_mud");
        // 26.3's names for items 1.21.9 renamed, in results and ingredients alike.
        let z = json!({"type": "minecraft:crafting_shaped", "key": {"N": {"item": "minecraft:chain"}},
            "pattern": ["N"], "result": {"id": "minecraft:chain", "count": 1}});
        let c = convert_recipe(z).unwrap();
        assert_eq!(c["result"]["id"], "minecraft:iron_chain");
        assert_eq!(c["key"]["N"], "minecraft:iron_chain");
    }

    #[test]
    fn writes_the_c_tags_create_s_data_names() {
        let mut files = BTreeMap::new();
        files.insert(
            "data/create/recipe/a.json".to_owned(),
            br##"{"key": {"A": {"tag": "c:ingots/iron"}, "B": {"tag": "c:glass_blocks"},
                 "C": {"tag": "c:ingots/tin"}}}"##
                .to_vec(),
        );
        files.insert(
            "data/c/tags/item/glass_blocks/colorless.json".to_owned(),
            br#"{"values": ["create:framed_glass"]}"#.to_vec(),
        );
        let tags = c_tag_files(&files, false);
        let get = |p: &str| {
            let rel = format!("data/c/tags/item/{p}.json");
            tags.iter().find(|(r, _)| *r == rel).map(|(_, d)| d.clone())
        };
        assert_eq!(
            get("ingots/iron").unwrap()["values"],
            json!(["minecraft:iron_ingot"])
        );
        // A tag a member names is written too, after Create's own members.
        assert_eq!(
            get("glass_blocks/colorless").unwrap()["values"],
            json!(["create:framed_glass", "minecraft:glass"])
        );
        assert!(get("glass_blocks").is_some());
        assert!(get("ingots/tin").is_none());
    }

    #[test]
    fn writes_the_c_block_tags_create_s_block_tags_name() {
        let mut files = BTreeMap::new();
        files.insert(
            "data/create/tags/block/single_block_inventories.json".to_owned(),
            br##"{"values": ["minecraft:chest", "#c:barrels", "#c:ingots/iron"]}"##.to_vec(),
        );
        let tags = c_tag_files(&files, true);
        let get = |p: &str| {
            let rel = format!("data/c/tags/block/{p}.json");
            tags.iter().find(|(r, _)| *r == rel).map(|(_, d)| d.clone())
        };
        assert_eq!(
            get("barrels").unwrap()["values"],
            json!(["minecraft:barrel"])
        );
        // An item-only tag has no block members.
        assert!(get("ingots/iron").is_none());
        assert!(c_tag_files(&files, false).is_empty());
    }

    #[test]
    fn a_mechanical_crafter_takes_any_crafting_table() {
        let path = "data/create/recipe/crafting/kinetics/mechanical_crafter.json";
        let recipe = br#"{"type": "minecraft:crafting_shaped", "pattern": ["R"],
            "key": {"R": {"item": "minecraft:crafting_table"}},
            "result": {"id": "create:mechanical_crafter", "count": 3}}"#;
        let mut files = BTreeMap::from([(path.to_owned(), recipe.to_vec())]);
        as_in_6_0_11(&mut files).unwrap();
        let out = data_overlays(&files).unwrap();
        let doc = |p: &str| serde_json::from_slice::<Value>(&out[p]).unwrap();
        let tag = "c:player_workstations/crafting_tables";
        assert_eq!(doc(path)["key"]["R"], format!("#{tag}"));
        let members = doc("data/c/tags/item/player_workstations/crafting_tables.json");
        assert_eq!(members["values"], json!(["minecraft:crafting_table"]));
        assert!(as_in_6_0_11(&mut files).is_err());
    }

    #[test]
    fn drops_recipes_for_other_mods() {
        let r = json!({"type": "create:milling", "neoforge:conditions": [
            {"type": "neoforge:mod_loaded", "modid": "byg"}]});
        assert!(convert_recipe(r).is_none());
        let r = json!({"type": "create:milling", "neoforge:conditions": [
            {"type": "neoforge:not", "value": {"type": "neoforge:mod_loaded", "modid": "byg"}}]});
        assert!(convert_recipe(r).is_some());
    }

    #[test]
    fn converts_1_21_1_loot_tables() {
        let mut t = json!({"type": "minecraft:block", "pools": [{
            "conditions": [{"condition": "minecraft:survives_explosion"}],
            "entries": [{"type": "minecraft:alternatives", "children": [{
                "type": "minecraft:item", "name": "create:shaft",
                "conditions": ["create:first", {"condition": "minecraft:inverted", "term": "create:second"}],
                "functions": [{"function": "minecraft:set_count", "count": 2.0,
                    "conditions": [{"condition": "minecraft:random_chance", "chance": 0.5}]}]
            }]}],
            "rolls": 1.0}]});
        convert_loot(&mut t).unwrap();
        assert_eq!(
            t,
            json!({"type": "minecraft:block", "pools": [{
            "condition": {"type": "minecraft:survives_explosion"},
            "entries": [{"type": "minecraft:alternatives", "children": [{
                "type": "minecraft:item", "name": "create:shaft",
                "condition": {"type": "minecraft:all_of", "terms": [
                    "create:first", {"type": "minecraft:inverted", "term": "create:second"}]},
                "modifier": [{"type": "minecraft:set_count", "count": 2.0,
                    "condition": {"type": "minecraft:random_chance", "chance": 0.5}}]
            }]}],
            "rolls": 1.0}]})
        );
    }

    #[test]
    fn visits_inline_loot_and_sequence_elements_but_not_custom_data() {
        let payload =
            json!({"conditions": [1], "condition": "keep", "function": "keep", "functions": [2]});
        let mut t = json!({"pools": [{"conditions": [], "entries": [{
            "type": "minecraft:loot_table", "condition": "create:entry", "value": ["create:other_table", {
                "pools": [{"conditions": ["create:one"], "entries": []},
                    {"condition": {"type": "minecraft:all_of", "terms": "#create:predicates"},
                        "modifier": "create:pool_modifier"}],
                "functions": [{"function": "minecraft:sequence", "functions": ["create:step", {
                    "type": "minecraft:set_custom_data", "conditions": ["create:modifier"],
                    "tag": payload
                }]}, {"type": "minecraft:sequence", "functions": "#create:steps"}]
            }]
        }, {"type": "minecraft:loot_table", "value": "create:other_table"},
           {"type": "minecraft:loot_table", "value": {"pools": []}}]}]});
        convert_loot(&mut t).unwrap();
        assert_eq!(
            t,
            json!({"pools": [{"entries": [{
                "type": "minecraft:loot_table", "condition": "create:entry", "value": ["create:other_table", {
                    "pools": [{"condition": "create:one", "entries": []},
                        {"condition": {"type": "minecraft:all_of", "terms": "#create:predicates"},
                            "modifier": "create:pool_modifier"}],
                    "modifier": [{"type": "minecraft:sequence", "functions": ["create:step", {
                        "type": "minecraft:set_custom_data", "condition": "create:modifier",
                        "tag": payload
                    }]}, {"type": "minecraft:sequence", "functions": "#create:steps"}]
                }]
            }, {"type": "minecraft:loot_table", "value": "create:other_table"},
               {"type": "minecraft:loot_table", "value": {"pools": []}}]}]})
        );
        validate_loot_format(&mut t).unwrap();
    }

    #[test]
    fn finds_legacy_conditions_in_nested_modifier_entries() {
        let mut t = json!({"modifier": {
            "type": "minecraft:filtered", "item_filter": {"items": "minecraft:shulker_box"},
            "on_pass": {"type": "minecraft:modify_contents", "component": "minecraft:container",
                "modifier": {"type": "minecraft:set_contents", "component": "minecraft:container",
                    "entries": [{"type": "minecraft:item", "name": "create:shaft",
                        "conditions": [{"condition": "minecraft:survives_explosion"}]}]
                }
            },
            "on_fail": "create:other_modifier"
        }});
        assert_eq!(
            validate_loot_format(&mut t).unwrap_err(),
            "$.modifier.on_pass.modifier.entries[0].conditions: legacy plural conditions"
        );

        convert_loot(&mut t).unwrap();
        validate_loot_format(&mut t).unwrap();
        assert_eq!(
            t.pointer("/modifier/on_pass/modifier/entries/0"),
            Some(&json!({"type": "minecraft:item", "name": "create:shaft",
                "condition": {"type": "minecraft:survives_explosion"}}))
        );
        assert_eq!(t["modifier"]["on_fail"], "create:other_modifier");
    }

    #[test]
    fn rejects_ambiguous_loot_conditions() {
        let path = "data/create/loot_table/blocks/example.json";
        let bytes = br#"{"pools": [{"conditions": [], "condition": "create:existing"}]}"#;
        assert_eq!(
            data_overlays(&BTreeMap::from([(path.into(), bytes.to_vec())])).unwrap_err(),
            format!("{path}: $.pools[0].conditions: conflicts with condition")
        );
    }

    #[test]
    fn block_state_property_becomes_match_block() {
        let mut t = json!({"pools": [{"conditions": [{"condition": "minecraft:block_state_property",
            "block": "create:cut_limestone_slab", "properties": {"type": "double"}}]}]});
        convert_loot(&mut t).unwrap();
        assert_eq!(
            t["pools"][0]["condition"],
            json!({"type": "minecraft:match_block", "blocks": "create:cut_limestone_slab",
                "state": {"type": "double"}})
        );
    }

    #[test]
    fn horizontal_gearboxes_drop_vertical_gearboxes() {
        let path = "data/create/loot_table/blocks/gearbox.json";
        let bytes = br#"{"type": "minecraft:block", "pools": [{
            "conditions": [{"condition": "minecraft:survives_explosion"}],
            "entries": [{"type": "minecraft:item", "name": "create:gearbox"}],
            "rolls": 1.0}]}"#;
        let overlays = data_overlays(&BTreeMap::from([(path.into(), bytes.to_vec())])).unwrap();
        let t: Value = serde_json::from_slice(&overlays[path]).unwrap();
        let axis_y = json!({"type": "minecraft:match_block", "blocks": "create:gearbox", "state": {"axis": "y"}});
        assert_eq!(
            t["pools"],
            json!([
                {
                    "condition": {"type": "minecraft:all_of", "terms": [
                        {"type": "minecraft:survives_explosion"}, axis_y]},
                    "entries": [{"type": "minecraft:item", "name": "create:gearbox"}],
                    "rolls": 1.0
                },
                {
                    "bonus_rolls": 0.0,
                    "condition": {"type": "minecraft:inverted", "term": axis_y},
                    "entries": [{"type": "minecraft:item", "name": "create:vertical_gearbox"}],
                    "rolls": 1.0
                }
            ])
        );
    }

    fn validate_loot_format(doc: &mut Value) -> Result<(), String> {
        use LootNode::*;
        visit_loot(doc, Table, "$", &mut |node, o, at| {
            if matches!(node, Table | Pool | Entry | Modifier) && o.contains_key("conditions") {
                return Err(format!("{at}.conditions: legacy plural conditions"));
            }
            if matches!(node, Predicate) && o.contains_key("condition") {
                return Err(format!("{at}.condition: legacy predicate discriminator"));
            }
            if matches!(node, Modifier) && o.contains_key("function") {
                return Err(format!("{at}.function: legacy modifier discriminator"));
            }
            if matches!(node, Table | Pool | Entry) && o.contains_key("functions") {
                return Err(format!("{at}.functions: legacy container functions"));
            }
            Ok(())
        })
    }

    #[test]
    fn loot_format_check_reports_nested_bad_fields() {
        for (mut doc, field) in [
            (json!({"conditions": []}), "$.conditions"),
            (
                json!({"pools": [{"conditions": []}]}),
                "$.pools[0].conditions",
            ),
            (
                json!({"pools": [{"condition": []}]}),
                "$.pools[0].condition",
            ),
            (
                json!({"pools": [{"condition": {"type": "minecraft:all_of", "terms": [
                {"condition": "minecraft:survives_explosion"}]}}]}),
                "$.pools[0].condition.terms[0].condition",
            ),
            (
                json!({"pools": [{"condition": {"type": "minecraft:all_of", "terms": false}}]}),
                "$.pools[0].condition.terms",
            ),
            (
                json!({"pools": [{"condition": {"type": "minecraft:survives_explosion",
                    "condition": "minecraft:survives_explosion"}}]}),
                "$.pools[0].condition.condition",
            ),
            (json!({"functions": []}), "$.functions"),
            (json!({"modifier": false}), "$.modifier"),
            (
                json!({"modifier": {"type": "minecraft:set_count",
                    "function": "minecraft:set_count", "count": 1}}),
                "$.modifier.function",
            ),
            (
                json!({"modifier": [{"type": "minecraft:sequence", "functions": [
                {"function": "minecraft:set_count"}]}]}),
                "$.modifier[0].functions[0].function",
            ),
        ] {
            let error = validate_loot_format(&mut doc).unwrap_err();
            assert!(error.starts_with(&format!("{field}:")), "{error}");
        }
    }

    #[test]
    fn shipped_loot_uses_26_3_format() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../create");
        let mut files = BTreeMap::new();
        walk(&root, &root.join("data/create/loot_table"), &mut files).unwrap();
        let mut tables = files
            .into_iter()
            .filter(|(path, _)| path.ends_with(".json"))
            .peekable();
        assert!(tables.peek().is_some(), "no shipped loot tables");
        for (path, bytes) in tables {
            let mut doc = serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
            validate_loot_format(&mut doc).unwrap_or_else(|e| panic!("{path}: {e}"));
        }
    }

    /// The port has none of Create's component types, and the game keeps a placed item's name with
    /// its components: a table copying either the Java way drops the item without them.
    #[test]
    fn shipped_drops_copy_what_the_port_keeps() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../create");
        let mut files = BTreeMap::new();
        walk(
            &root,
            &root.join("data/create/loot_table/blocks"),
            &mut files,
        )
        .unwrap();
        let (mut tanks, mut toolboxes, mut cannons) = (0, 0, 0);
        for (path, bytes) in files {
            let text = String::from_utf8(bytes).unwrap();
            assert!(!text.contains("minecraft:copy_name"), "{path}");
            let doc: Value = serde_json::from_str(&text).unwrap();
            let modifiers = doc["pools"][0]["entries"][0]["modifier"].as_array();
            let modifiers = modifiers.map_or(&[][..], Vec::as_slice);
            let components = modifiers
                .iter()
                .find(|m| m["type"] == "minecraft:copy_components");
            let included = components.and_then(|m| m["include"].as_array());
            for id in included.into_iter().flatten() {
                let id = id.as_str().unwrap();
                assert!(!id.starts_with("create:"), "{path}: {id}");
            }
            let targets: Vec<&str> = modifiers
                .iter()
                .filter_map(|m| m["ops"].as_array())
                .flatten()
                .filter_map(|op| op["target"].as_str())
                .collect();
            if path.ends_with("_backtank.json") {
                assert!(components.is_some() && included.is_none(), "{path}");
                // After the components, whose custom data holds the air it was placed with.
                assert_eq!(modifiers[1]["ops"][0]["source"], "Air", "{path}");
                assert_eq!(targets, ["\"create:backtank_air\""], "{path}");
                tanks += 1;
            } else if path.ends_with("_toolbox.json") {
                assert_eq!(included.unwrap(), &[json!("minecraft:custom_name")]);
                assert_eq!(targets.len(), 3, "{path}");
                toolboxes += 1;
            } else if path.ends_with("/schematicannon.json") {
                assert_eq!(targets.len(), 3, "{path}");
                cannons += 1;
            }
        }
        assert_eq!((tanks, toolboxes, cannons), (2, 16, 1));
    }

    #[test]
    fn keeps_only_the_fence() {
        assert!(kept("data/create/recipe/a.json"));
        assert!(kept("data/minecraft/tags/block/mineable/pickaxe.json"));
        assert!(!kept("data/create/.wiki/block_info/a.json"));
        assert!(!kept("data/neoforge/data_maps/x.json"));
        assert!(kept("data/create/worldgen/placed_feature/zinc_ore.json"));
        assert!(kept("data/create/neoforge/biome_modifier/zinc_ore.json"));
        assert!(kept("data/create/enchantment/capacity.json"));
    }

    #[test]
    fn a_structure_the_game_lacks_leaves_the_teleporting_tag_whole() {
        let tag = br#"{"values": ["create:contraption", "create:carriage_contraption"]}"#;
        let files = BTreeMap::from([(TELEPORTING.to_owned(), tag.to_vec())]);
        let out = data_overlays(&files).unwrap();
        let tag: Value = serde_json::from_slice(&out[TELEPORTING]).unwrap();
        assert_eq!(tag["replace"], true);
        let names = tag["values"].as_array().unwrap();
        assert!(names.len() == 2 && names.iter().all(|v| v["required"] == false));
        assert_eq!(names[0]["id"], "create:contraption");
    }

    #[test]
    fn configured_features_are_written_as_the_game_reads_them() {
        let target = json!({"state": {"Name": "create:x", "Properties": {"axis": "y"}},
            "target": {"predicate_type": "minecraft:tag_match", "tag": "minecraft:a"}});
        let layer = json!({"targets": [[target]], "min_size": 1, "max_size": 2, "weight": 3});
        let path = "data/create/worldgen/configured_feature/";
        let files = BTreeMap::from([
            (
                format!("{path}zinc_ore.json"),
                json!({"type": "minecraft:ore", "config": {"size": 12, "targets": [
                    {"state": {"Name": "create:zinc_ore"}}]}})
                .to_string()
                .into_bytes(),
            ),
            (
                format!("{path}striated.json"),
                json!({"type": "create:layered_ore", "config": {"size": 32,
                    "layer_patterns": [[layer]]}})
                .to_string()
                .into_bytes(),
            ),
        ]);
        let out = data_overlays(&files).unwrap();
        assert!(out.keys().all(|p| !p.contains("configured_feature")));
        let read = |name: &str| -> Value {
            let path = format!("data/create/worldgen/feature/{name}.json");
            serde_json::from_slice(&out[&path]).unwrap()
        };
        let zinc = read("zinc_ore");
        assert_eq!(zinc["size"], 12);
        assert!(zinc.get("config").is_none());
        assert_eq!(zinc["targets"][0]["state"], "create:zinc_ore");
        let striated = read("striated");
        assert_eq!(striated["size"], 32);
        let patterns: Value =
            serde_json::from_str(striated["layer_patterns"].as_str().unwrap()).unwrap();
        assert_eq!(patterns[0][0]["weight"], 3);
        assert_eq!(
            patterns[0][0]["targets"][0][0]["state"],
            json!({"id": "create:x", "properties": {"axis": "y"}})
        );
    }
}

/// Every `c:` item tag a recipe the port loads names (Create's processing, sequenced assembly,
/// mechanical crafting, crafting, cooking and stonecutting recipes alike) holds at least one
/// item: a recipe whose ingredient names an empty or missing tag finds nothing, so a machine or
/// crafting table never takes its items. Runs where Create's jar is at hand (`$CREATE_JAR`, else
/// the registry's download cache).
#[cfg(test)]
mod c_tags_resolve {
    use super::*;
    use std::collections::{BTreeSet, HashSet};
    use std::path::PathBuf;

    /// The `c:` item tags `v` names: `#c:` strings and `{"tag": "c:.."}` objects, not fluid
    /// ingredients (those with an `amount`).
    fn item_tags(v: &Value, out: &mut BTreeSet<String>) {
        match v {
            Value::String(s) => {
                if let Some(t) = s.strip_prefix("#c:") {
                    out.insert(t.to_owned());
                }
            }
            Value::Array(a) => a.iter().for_each(|x| item_tags(x, out)),
            Value::Object(o) => {
                if o.get("amount").is_none()
                    && let Some(t) = o.get("tag").and_then(Value::as_str)
                    && let Some(t) = t.strip_prefix("c:")
                {
                    out.insert(t.to_owned());
                }
                o.values().for_each(|x| item_tags(x, out));
            }
            _ => {}
        }
    }

    #[test]
    fn every_c_tag_a_loaded_recipe_names_holds_an_item() {
        let jar = std::env::var_os("CREATE_JAR")
            .map(PathBuf::from)
            .or_else(|| {
                crate::jar::cache_dir()
                    .ok()
                    .map(|d| d.join(crate::jar::CREATE.file))
            })
            .filter(|p| p.is_file());
        let Some(jar) = jar else {
            eprintln!("no Create jar at hand ($CREATE_JAR or the registry's cache): skipped");
            return;
        };
        let files = read_data(&mut open_jar(&jar).unwrap()).unwrap();
        // The port's file stands over the jar's at the same path.
        let written: BTreeMap<String, Value> = c_tag_files(&files, false).into_iter().collect();
        let values = |path: &str| -> Option<Vec<Value>> {
            let rel = format!("data/c/tags/item/{path}.json");
            let doc = written
                .get(&rel)
                .cloned()
                .or_else(|| serde_json::from_slice(files.get(&rel)?).ok())?;
            doc["values"].as_array().cloned()
        };
        let decl = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../create/data/create/sunrise");
        let mut items = HashSet::new();
        for kind in ["item", "block"] {
            for e in fs::read_dir(decl.join(kind)).unwrap() {
                let name = e.unwrap().file_name().to_string_lossy().into_owned();
                if let Some(n) = name.strip_suffix(".json")
                    && !n.starts_with("part_")
                {
                    items.insert(format!("create:{n}"));
                }
            }
        }
        fn holds(
            path: &str,
            values: &dyn Fn(&str) -> Option<Vec<Value>>,
            items: &HashSet<String>,
            seen: &mut Vec<String>,
        ) -> bool {
            if seen.iter().any(|s| s == path) {
                return false;
            }
            seen.push(path.to_owned());
            values(path).unwrap_or_default().iter().any(|v| {
                let id = v.as_str().or_else(|| v["id"].as_str()).unwrap_or("");
                match id.strip_prefix('#') {
                    Some(t) => match t.strip_prefix("c:") {
                        Some(c) => holds(c, values, items, seen),
                        // Vanilla's own item tags.
                        None => t.starts_with("minecraft:"),
                    },
                    None => id.starts_with("minecraft:") || items.contains(id),
                }
            })
        }
        let (mut recipes, mut named) = (0, BTreeSet::new());
        let mut empty = Vec::new();
        for (path, bytes) in &files {
            if !path.starts_with("data/create/recipe/") || !kept(path) {
                continue;
            }
            let doc: Value = serde_json::from_slice(bytes).unwrap();
            if convert_recipe(doc.clone()).is_none() {
                continue;
            }
            recipes += 1;
            let mut tags = BTreeSet::new();
            item_tags(&doc, &mut tags);
            for t in tags {
                if !holds(&t, &values, &items, &mut Vec::new()) {
                    empty.push(format!("{path}: c:{t}"));
                }
                named.insert(t);
            }
        }
        assert!(recipes > 1000, "{recipes} recipes read from the jar");
        assert!(named.contains("nuggets/iron") && named.contains("nuggets/zinc"));
        assert!(
            empty.is_empty(),
            "recipes naming a c: tag that holds no item: {empty:?}"
        );
    }
}
