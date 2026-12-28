//! Reference-only visuals and port-authored assets for the registry package.

use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const COUPLING: &str = "assets/create/models/block/minecart_coupling/";
const CHAIN: &str = "assets/create/models/block/chain_conveyor/chain_";
const BLOCK_ATLAS: &str = "assets/minecraft/atlases/blocks.json";
const EQUIPMENT: &str = "assets/create/equipment/";
const WORN_TANK: &str = "assets/create/items/worn_";
const SHADER: &str = "assets/create/shaders/core/textured.fsh";
const SOLID: &str = "assets/create/shaders/core/solid.fsh";
const CONNECTED: &str = "assets/create/sunrise/connected/";
const CONNECTED_TABLES: &str = "assets/create/sunrise/connected_tables/";

/// The jar's textures the glue samples from the block atlas that its own atlas doesn't stitch:
/// the outliner's faces, the value boxes' icons (`AllSpecialTextures`, `AllIcons`) and milk's
/// textures (the jar's atlas lists only those of its own fluids),
/// and the cardboard of the chain packages' rigging (`PACKAGE_RIGGING`, item models drawn as a
/// conveyor's terrain models; the item atlas is not the block atlas), the controller a
/// lectern in use draws the same way, and the armour the wearer is drawn in (`BaseArmorItem`).
const BLOCK_ATLAS_SPRITES: &[&str] = &[
    "create:special/checkerboard",
    "create:special/thin_checkerboard",
    "create:special/highlighted_checkerboard",
    "create:special/glue",
    "create:special/selection",
    "create:gui/icons",
    "create:fluid/milk_still",
    "create:fluid/milk_flow",
    "create:item/package/cardboard",
    "create:item/linked_controller",
    "create:item/linked_controller_powered",
    "create:models/armor/cardboard_layer_1",
    "create:models/armor/cardboard_layer_2",
    "create:models/armor/copper_diving_layer_1",
    "create:models/armor/netherite_diving_layer_1",
    "create:models/armor/netherite_diving_layer_2",
    "create:models/armor/netherite_diving_arm",
];

pub(crate) const SPINNING_TOOLS: [(&str, &[&str]); 4] = [
    ("wrench", &["item", "gear"]),
    ("potato_cannon", &["item", "cog"]),
    (
        "handheld_worldshaper",
        &["item", "core", "core_glow", "accelerator"],
    ),
    ("wand_of_symmetry", &["item", "core", "core_glow", "bits"]),
];

/// The shell supplies the display transform; the special renderer names the original parts. The
/// two that shoot are told the selected hotbar slot, as their icon there shows the shot too.
pub(crate) fn spinner_definition(item: &str) -> Value {
    let base = format!("create:item/{item}/item");
    let model = format!("create:{item}");
    json!({ "model": if matches!(item, "potato_cannon" | "handheld_worldshaper") {
        super::items::in_selected_slot(&base, &model)
    } else {
        json!({ "type": "minecraft:special", "base": base, "model": { "type": model } })
    } })
}

/// The layers of Create's own worn looks: cardboard, and the netherite backtank's two
/// (`LayeredArmorItem`; the glue tells them apart by name). The game looks for their textures where
/// Create doesn't keep them, so these name the game's and the glue picks Create's (`worn.rs`).
pub(crate) fn worn_looks() -> [(&'static str, Value); 2] {
    let one = |t: &str| json!([{ "texture": t }]);
    let (leather, netherite) = ("minecraft:leather", "minecraft:netherite");
    [
        (
            "cardboard",
            json!({ "layers": {
                "humanoid": one(leather),
                "humanoid_leggings": one(leather),
                "humanoid_baby": one(leather)
            } }),
        ),
        (
            "netherite_diving",
            json!({ "layers": { "humanoid": [{ "texture": "minecraft:iron" }, { "texture": netherite }], "humanoid_baby": one(netherite) } }),
        ),
    ]
}

/// The backtanks as their wearers carry them (`BacktankArmorLayer`), whose parts the glue names.
pub(crate) const WORN_TANKS: [&str; 2] = ["copper_backtank", "netherite_backtank"];

pub(crate) fn worn_tank_definition(tank: &str) -> Value {
    json!({ "model": {
        "type": "minecraft:special",
        "base": format!("create:block/{tank}/block"),
        "model": { "type": "create:worn_backtank", "tank": tank },
    } })
}

/// The asset paths this generator owns, including obsolete generated frames.
pub(super) fn owns(path: &str) -> bool {
    matches!(path, BLOCK_ATLAS | SHADER | SOLID)
        || (path.ends_with(".json")
            && [
                COUPLING,
                CHAIN,
                CONNECTED,
                CONNECTED_TABLES,
                EQUIPMENT,
                WORN_TANK,
            ]
            .iter()
            .any(|dir| path.starts_with(dir)))
}

/// The jar supplies the coupling and spinning tools' models and the block atlas's sprites.
/// Check the references by entry name only; this generator never reads their bytes.
pub(super) fn assets(contains: impl Fn(&str) -> bool) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut out = BTreeMap::new();
    for name in ["attachment", "connector", "ring"] {
        let model = format!("entity/minecart_coupling/{name}");
        let target = format!("assets/create/models/{model}.json");
        if !contains(&target) {
            return Err(format!(
                "{target}: missing coupling model in the pinned jar"
            ));
        }
        out.insert(
            format!("{COUPLING}{name}.json"),
            crate::pretty(&json!({ "parent": format!("create:{model}") })),
        );
    }
    for (item, parts) in SPINNING_TOOLS {
        for part in parts {
            let target = format!("assets/create/models/item/{item}/{part}.json");
            if !contains(&target) {
                return Err(format!(
                    "{target}: missing spinning tool part in the pinned jar"
                ));
            }
        }
        out.insert(
            format!("assets/create/items/{item}.json"),
            crate::pretty(&spinner_definition(item)),
        );
    }
    let mut sprites: Vec<String> = (0..23)
        .map(|frame| format!("create:particle/steam_jet_{frame}"))
        .collect();
    sprites.extend(BLOCK_ATLAS_SPRITES.iter().map(|s| (*s).to_owned()));
    let (connected, sheets) = crate::ct::native_assets();
    sprites.extend(sheets);
    let mut sources = Vec::new();
    for sprite in sprites {
        let path = format!(
            "assets/create/textures/{}.png",
            sprite.trim_start_matches("create:")
        );
        if !contains(&path) {
            return Err(format!("{path}: missing sprite in the pinned jar"));
        }
        sources.push(json!({ "type": "minecraft:single", "resource": sprite }));
    }
    out.extend(connected);
    out.insert(
        BLOCK_ATLAS.into(),
        crate::pretty(&json!({ "sources": sources })),
    );
    for (look, layers) in worn_looks() {
        out.insert(format!("{EQUIPMENT}{look}.json"), crate::pretty(&layers));
    }
    for tank in WORN_TANKS {
        for part in ["block", "block_cogs", "block_shaft_input"] {
            let target = format!("assets/create/models/block/{tank}/{part}.json");
            if !contains(&target) {
                return Err(format!("{target}: missing backtank part in the pinned jar"));
            }
        }
        out.insert(
            format!("{WORN_TANK}{tank}.json"),
            crate::pretty(&worn_tank_definition(tank)),
        );
    }
    out.insert(SHADER.into(), TEXTURED_SHADER.as_bytes().to_vec());
    out.insert(SOLID.into(), SOLID_SHADER.as_bytes().to_vec());
    for k in 1..16 {
        out.insert(
            format!("{CHAIN}{k}.json"),
            crate::pretty(&scrolled_chain(k)),
        );
    }
    Ok(out)
}

/// The fragment stage of the glue's textured world pipelines; the vertex stage is vanilla's
/// `position_tex_color`.
const TEXTURED_SHADER: &str = "#version 330

#include <minecraft:dynamictransforms.glsl>
#include <sunrise:pipeline_sprite.glsl>

in vec2 texCoord0;
in vec4 vertexColor;

out vec4 fragColor;

void main() {
    fragColor = sampleSprite(texCoord0) * vertexColor * ColorModulator;
}
";

/// The same for quads of one colour, which sample nothing.
const SOLID_SHADER: &str = "#version 330

#include <minecraft:dynamictransforms.glsl>

in vec2 texCoord0;
in vec4 vertexColor;

out vec4 fragColor;

void main() {
    fragColor = vertexColor * ColorModulator;
}
";

/// Vanilla's `template_chain` with `minecraft:block/iron_chain`, its texture scrolled `k` pixels
/// down: the plane's top part shows the texture from `k` on, the bottom part its first `k` rows.
fn scrolled_chain(k: u32) -> Value {
    let k = f64::from(k);
    let rotation = json!({ "origin": [8, 8, 8], "axis": "y", "angle": 45 });
    let mut elements = Vec::new();
    // (from, to, the face names, each face's u range)
    let planes = [
        (
            [6.5, 8.0],
            [9.5, 8.0],
            ["north", "south"],
            [[3.0, 0.0], [0.0, 3.0]],
        ),
        (
            [8.0, 6.5],
            [8.0, 9.5],
            ["west", "east"],
            [[6.0, 3.0], [3.0, 6.0]],
        ),
    ];
    for (from, to, faces, us) in planes {
        // (y from, y to, v from, v to), v running down from the face's top: the top part shows
        // rows `k` to 16, the bottom part the wrapped rows 0 to `k`.
        for (y0, y1, v0, v1) in [(k, 16.0, k, 16.0), (0.0, k, 0.0, k)] {
            let mut f = Map::new();
            for (name, u) in faces.iter().zip(us) {
                f.insert(
                    (*name).into(),
                    json!({ "uv": [u[0], v0, u[1], v1], "texture": "#all" }),
                );
            }
            elements.push(json!({
                "from": [from[0], y0, from[1]],
                "to": [to[0], y1, to[1]],
                "rotation": rotation,
                "shade_direction_override": "up",
                "faces": f,
            }));
        }
    }
    json!({
        "parent": "minecraft:block/block",
        "textures": { "particle": "minecraft:block/iron_chain", "all": "minecraft:block/iron_chain" },
        "elements": elements,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_names_every_atlas_sprite_by_its_jar_id_without_packing_pixels() {
        let generated = assets(|_| true).unwrap();
        let atlas: Value = serde_json::from_slice(&generated[BLOCK_ATLAS]).unwrap();
        let sources = atlas["sources"].as_array().unwrap();
        for (frame, source) in sources[..23].iter().enumerate() {
            assert_eq!(
                source,
                &json!({
                    "type": "minecraft:single",
                    "resource": format!("create:particle/steam_jet_{frame}"),
                })
            );
        }
        for (source, sprite) in sources[23..].iter().zip(BLOCK_ATLAS_SPRITES) {
            assert_eq!(
                source,
                &json!({ "type": "minecraft:single", "resource": sprite })
            );
        }
        assert!(!generated.keys().any(|path| path.ends_with(".png")));
        for missing in [
            "/steam_jet_12.png",
            "/gui/icons.png",
            "/fluid/milk_still.png",
            "/fluid/milk_flow.png",
        ] {
            assert!(
                assets(|path| !path.ends_with(missing))
                    .unwrap_err()
                    .contains(missing)
            );
        }
    }

    /// The fluids' sprites the jar's own block atlas file lists.
    const JAR_ATLAS_SPRITES: [&str; 8] = [
        "create:fluid/chocolate_flow",
        "create:fluid/chocolate_still",
        "create:fluid/honey_flow",
        "create:fluid/honey_still",
        "create:fluid/potion_flow",
        "create:fluid/potion_still",
        "create:fluid/tea_flow",
        "create:fluid/tea_still",
    ];

    fn files(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files(&path, found);
            } else {
                found.push(path);
            }
        }
    }

    /// The atlas takes the `block` folder and what the atlas files list, not what models name. The
    /// fluids' sprites need a model as well: without one a terrain model draws them black.
    #[test]
    fn every_sprite_the_mod_names_outside_the_block_folder_is_stitched() {
        let create = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../create");
        let atlas: Value =
            serde_json::from_slice(&std::fs::read(create.join(BLOCK_ATLAS)).unwrap()).unwrap();
        let mut listed: Vec<&str> = atlas["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["resource"].as_str().unwrap())
            .collect();
        listed.extend(JAR_ATLAS_SPRITES);
        let mut named = std::collections::BTreeSet::new();
        let mut paths = Vec::new();
        files(&create.join("src"), &mut paths);
        files(&create.join("assets/create/models"), &mut paths);
        let mut modelled = String::new();
        for path in paths {
            let text = std::fs::read_to_string(&path).unwrap();
            if path.extension().is_some_and(|e| e == "json") {
                modelled.push_str(&text);
            }
            // These folders hold textures alone, never models.
            for folder in ["fluid", "special", "particle"] {
                for (at, _) in text.match_indices(&format!("\"create:{folder}/")) {
                    let name = text[at + 1..].split('"').next().unwrap();
                    if !name.contains('{') {
                        named.insert(name.to_owned());
                    }
                }
            }
        }
        assert!(named.contains("create:fluid/milk_flow"));
        let missing: Vec<_> = named
            .iter()
            .filter(|n| !listed.contains(&n.as_str()))
            .collect();
        assert!(missing.is_empty(), "in no atlas: {missing:?}");
        let missing: Vec<_> = named
            .iter()
            .filter(|n| n.starts_with("create:fluid/") && !modelled.contains(&format!("\"{n}\"")))
            .collect();
        assert!(missing.is_empty(), "in no model: {missing:?}");
    }

    #[test]
    fn the_registry_stitches_each_referenced_connected_sheet_once() {
        let generated = assets(|_| true).unwrap();
        let atlas: Value = serde_json::from_slice(&generated[BLOCK_ATLAS]).unwrap();
        let sources = atlas["sources"].as_array().unwrap();
        let (rules, sheets) = crate::ct::native_assets();
        assert_eq!(sources.len(), 23 + BLOCK_ATLAS_SPRITES.len() + sheets.len());
        for sheet in sheets {
            let expected = json!({ "type": "minecraft:single", "resource": sheet });
            assert_eq!(sources.iter().filter(|s| **s == expected).count(), 1);
        }
        for (path, bytes) in rules {
            assert!(owns(&path));
            assert_eq!(generated[&path], bytes);
        }
        assert!(
            assets(|path| !path.ends_with("/framed_glass_connected.png"))
                .unwrap_err()
                .contains("framed_glass_connected.png")
        );
    }

    #[test]
    fn model_aliases_and_special_items_do_not_contain_geometry() {
        let generated = assets(|_| true).unwrap();
        let coupling: Value =
            serde_json::from_slice(&generated[&format!("{COUPLING}ring.json")]).unwrap();
        assert_eq!(
            coupling,
            json!({ "parent": "create:entity/minecart_coupling/ring" })
        );
        let wrench: Value =
            serde_json::from_slice(&generated["assets/create/items/wrench.json"]).unwrap();
        assert_eq!(
            wrench,
            json!({ "model": {
            "type": "minecraft:special",
            "base": "create:item/wrench/item",
            "model": { "type": "create:wrench" },
        } })
        );
        assert!(
            assets(|path| !path.ends_with("/wrench/gear.json"))
                .unwrap_err()
                .contains("/wrench/gear.json")
        );
        assert!(
            assets(|path| !path.ends_with("/minecart_coupling/connector.json"))
                .unwrap_err()
                .contains("/minecart_coupling/connector.json")
        );
    }
}
