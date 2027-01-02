//! Create's blocks, from its generated blockstates and `.wiki/block_info` files plus the Java facts,
//! and the vanilla template each one is declared from in Horizon's content-mod layer.
//!
//! Horizon gives a mod block its template's state properties, behaviour class and shapes. A Create
//! block whose properties no vanilla block has stays out until Horizon can declare its own states;
//! `Decision::Pending` says why.

use crate::java::JavaFacts;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub type Props = BTreeMap<String, BTreeSet<String>>;

#[derive(Clone, Debug)]
pub struct CreateBlock {
    pub name: String,
    pub props: Props,
    pub hardness: f64,
    pub blast_resistance: f64,
    pub stack: u32,
    pub java: JavaFacts,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    Declared {
        template: &'static str,
        sounds: Option<&'static str>,
        requires_tool: Option<bool>,
        shapes: Option<Value>,
        /// Own state properties (Horizon's `state_properties`), when no template has them.
        own: Option<Value>,
        /// Drawn as turning parts by the native mod, not in the chunk mesh
        /// (Create's `RenderShape.ENTITYBLOCK_ANIMATED`).
        animated: bool,
        /// Whether it has an item of its own (a belt has none: the belt connector places it).
        item: bool,
    },
    Pending(String),
}

/// The properties a blockstate file names, from its variant keys or multipart conditions.
pub fn blockstate_props(doc: &Value) -> Props {
    let mut props = Props::new();
    let mut add = |k: &str, v: &str| {
        for v in v.split('|') {
            props
                .entry(k.to_string())
                .or_default()
                .insert(v.to_string());
        }
    };
    if let Some(Value::Object(variants)) = doc.get("variants") {
        for key in variants.keys().filter(|k| !k.is_empty()) {
            for kv in key.split(',') {
                if let Some((k, v)) = kv.split_once('=') {
                    add(k, v);
                }
            }
        }
    }
    if let Some(Value::Array(parts)) = doc.get("multipart") {
        for part in parts {
            let Some(Value::Object(when)) = part.get("when") else {
                continue;
            };
            let conds: Vec<&Map<String, Value>> = match (when.get("OR"), when.get("AND")) {
                (Some(Value::Array(a)), _) | (_, Some(Value::Array(a))) => {
                    a.iter().filter_map(Value::as_object).collect()
                }
                _ => vec![when],
            };
            for c in conds {
                for (k, v) in c {
                    let v = match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    add(k, &v);
                }
            }
        }
    }
    props
}

pub fn read_blocks(generated: &Path, java: &BTreeMap<String, JavaFacts>) -> Vec<CreateBlock> {
    let states = generated.join("assets/create/blockstates");
    let info = generated.join("data/create/.wiki/block_info");
    let mut names: Vec<String> = fs::read_dir(&states)
        .expect("blockstates")
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_suffix(".json")
                .map(str::to_string)
        })
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let doc: Value =
                serde_json::from_slice(&fs::read(states.join(format!("{name}.json"))).unwrap())
                    .unwrap();
            let mut props = blockstate_props(&doc);
            let info: Value = fs::read(info.join(format!("{name}.json")))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or(Value::Null);
            if info["waterloggable"].as_bool() == Some(true) {
                props
                    .entry("waterlogged".into())
                    .or_default()
                    .extend(["false".to_string(), "true".to_string()]);
            }
            CreateBlock {
                hardness: info["hardness"].as_f64().unwrap_or(1.5),
                blast_resistance: info["blast_resistance"].as_f64().unwrap_or(6.0),
                stack: info["stackable"].as_u64().unwrap_or(64) as u32,
                java: java.get(&name).cloned().unwrap_or_default(),
                name,
                props,
            }
        })
        .collect()
}

/// The vanilla block whose sounds a Create sound type, base block or `BuilderTransformers`
/// helper gives a block.
fn sound_block(b: &CreateBlock) -> Option<&'static str> {
    let by_sound = |s: &str| -> Option<&'static str> {
        Some(match s {
            "metal" => "minecraft:iron_block",
            "wood" => "minecraft:oak_planks",
            "netherite_block" => "minecraft:netherite_block",
            "copper" => "minecraft:copper_block",
            "wool" => "minecraft:white_wool",
            "deepslate" => "minecraft:deepslate",
            "glass" => "minecraft:glass",
            "stone" => "minecraft:stone",
            "scaffolding" => "minecraft:scaffolding",
            "anvil" => "minecraft:anvil",
            "chiseled_bookshelf" => "minecraft:chiseled_bookshelf",
            _ => return None,
        })
    };
    if let Some(s) = b.java.sound.as_deref().and_then(by_sound) {
        return Some(s);
    }
    // `SharedProperties::x` and a `BuilderTransformers` helper's `initialProperties`, else a
    // vanilla block's properties (`initialProperties(() -> Blocks.X)`), whose sounds it copies.
    let shared = |base: &str| -> Option<&'static str> {
        Some(match base {
            "stone" => "minecraft:andesite",
            "softMetal" => "minecraft:gold_block",
            "wooden" => "minecraft:stripped_spruce_wood",
            "copperMetal" => "minecraft:copper_block",
            "netheriteMetal" => "minecraft:netherite_block",
            "iron_door" => "minecraft:iron_door",
            _ => return None,
        })
    };
    let vanilla = |block: &str| -> Option<&'static str> {
        Some(match block {
            "dispenser" => "minecraft:dispenser",
            "lectern" => "minecraft:lectern",
            "piston_head" => "minecraft:piston_head",
            "powered_rail" => "minecraft:powered_rail",
            "redstone_lamp" => "minecraft:redstone_lamp",
            "lever" => "minecraft:lever",
            "repeater" => "minecraft:repeater",
            "gold_ore" => "minecraft:gold_ore",
            "deepslate_gold_ore" => "minecraft:deepslate_gold_ore",
            "raw_gold_block" => "minecraft:raw_gold_block",
            "iron_block" => "minecraft:iron_block",
            "andesite" => "minecraft:andesite",
            "mushroom_stem" => "minecraft:mushroom_stem",
            "amethyst_block" => "minecraft:amethyst_block",
            "deepslate" => "minecraft:deepslate",
            "glass" => "minecraft:glass",
            _ => return None,
        })
    };
    let from_base = |base: &str| shared(base).or_else(|| vanilla(base));
    if let Some(s) = b.java.base.as_deref().and_then(from_base) {
        return Some(s);
    }
    b.java.transformer_base.as_deref().and_then(from_base)
}

/// Whether the block needs the right tool for drops: set in its chain, or by the base
/// properties Create's `initialProperties` names, in the chain or the `BuilderTransformers`
/// helper it starts from (copied from a vanilla block: its template's);
/// a block with no base properties has Registrate's `Properties.of()`, which does not (a belt,
/// a funnel on an iron template drop by hand as in Create).
fn requires_tool(b: &CreateBlock) -> Option<bool> {
    if b.java.requires_tool {
        return Some(true);
    }
    match b
        .java
        .base
        .as_deref()
        .or(b.java.transformer_base.as_deref())
    {
        // Only a chain read from the registration Java (it named the block's class) with no
        // `BuilderTransformers` helper is known to set no base properties.
        None if b.java.class.is_some() && !b.java.transformed => Some(false),
        None => None,
        Some("wooden") => Some(false),
        Some("stone" | "softMetal" | "copperMetal" | "netheriteMetal") => Some(true),
        Some(_) => None,
    }
}

fn names(p: &Props) -> Vec<&str> {
    p.keys().map(String::as_str).collect()
}

fn has(name: &str, parts: &[&str]) -> bool {
    parts.iter().any(|p| name.contains(p))
}

/// Vanilla's cut copper blocks, every age, waxed or not, and shape.
const CUT_COPPER: [&str; 24] = [
    "minecraft:cut_copper",
    "minecraft:cut_copper_slab",
    "minecraft:cut_copper_stairs",
    "minecraft:exposed_cut_copper",
    "minecraft:exposed_cut_copper_slab",
    "minecraft:exposed_cut_copper_stairs",
    "minecraft:weathered_cut_copper",
    "minecraft:weathered_cut_copper_slab",
    "minecraft:weathered_cut_copper_stairs",
    "minecraft:oxidized_cut_copper",
    "minecraft:oxidized_cut_copper_slab",
    "minecraft:oxidized_cut_copper_stairs",
    "minecraft:waxed_cut_copper",
    "minecraft:waxed_cut_copper_slab",
    "minecraft:waxed_cut_copper_stairs",
    "minecraft:waxed_exposed_cut_copper",
    "minecraft:waxed_exposed_cut_copper_slab",
    "minecraft:waxed_exposed_cut_copper_stairs",
    "minecraft:waxed_weathered_cut_copper",
    "minecraft:waxed_weathered_cut_copper_slab",
    "minecraft:waxed_weathered_cut_copper_stairs",
    "minecraft:waxed_oxidized_cut_copper",
    "minecraft:waxed_oxidized_cut_copper_slab",
    "minecraft:waxed_oxidized_cut_copper_stairs",
];

/// `CopperBlockSet`'s blocks (copper shingles and tiles) are vanilla's weathering copper classes
/// (`WeatheringCopperFullBlock`, `WeatheringCopperSlabBlock`, `CreateWeatheringCopperStairBlock`,
/// and their waxed `Block`s) with copper's properties for their age: the cut copper block of the
/// same age, waxing and shape, so they tick randomly as vanilla's do (the glue gives the next age).
fn copper_template(name: &str) -> Option<&'static str> {
    let (waxed, rest) = match name.strip_prefix("waxed_") {
        Some(rest) => ("waxed_", rest),
        None => ("", name),
    };
    let age = ["exposed_", "weathered_", "oxidized_"]
        .into_iter()
        .find(|a| rest.starts_with(a))
        .unwrap_or("");
    let shape = match &rest[age.len()..] {
        "copper_shingles" | "copper_tiles" => "",
        "copper_shingle_slab" | "copper_tile_slab" => "_slab",
        "copper_shingle_stairs" | "copper_tile_stairs" => "_stairs",
        _ => return None,
    };
    let template = format!("minecraft:{waxed}{age}cut_copper{shape}");
    CUT_COPPER.into_iter().find(|t| *t == template)
}

/// The template for one block, by its properties, then its name and Java class.
/// Sounds set where the registration reader does not see them: `BuilderTransformers.ladder`,
/// `scaffold` and `MetalBarsGen` (`SoundType.COPPER`), seats (`SharedProperties::wooden`, in a
/// loop over the dyes), and the palette stones, copied from their base block
/// (`AllPaletteStoneTypes`, `PalettesVariantEntry.initialProperties(baseBlock)`).
fn sound_override(n: &str) -> Option<&'static str> {
    if (n.ends_with("_ladder") || n.ends_with("_scaffolding") || n.ends_with("_bars"))
        && n != "copycat_bars"
    {
        return Some("minecraft:copper_block");
    }
    if n.ends_with("_seat") {
        return Some("minecraft:stripped_spruce_wood");
    }
    if n.ends_with("_sail") {
        return Some("minecraft:scaffolding");
    }
    let stone = |t: &str| {
        n == t
            || n.starts_with(&format!("cut_{t}"))
            || n.starts_with(&format!("polished_cut_{t}"))
            || n.starts_with(&format!("small_{t}_brick"))
            || n == format!("layered_{t}")
            || n == format!("{t}_pillar")
    };
    [
        ("asurine", "minecraft:deepslate"),
        ("crimsite", "minecraft:deepslate"),
        ("deepslate", "minecraft:deepslate"),
        ("limestone", "minecraft:sandstone"),
        ("ochrum", "minecraft:calcite"),
        ("calcite", "minecraft:calcite"),
        ("scoria", "minecraft:blackstone"),
        ("scorchia", "minecraft:blackstone"),
        ("veridium", "minecraft:tuff"),
        ("tuff", "minecraft:tuff"),
        ("dripstone", "minecraft:dripstone_block"),
    ]
    .into_iter()
    .find(|(t, _)| stone(t))
    .map(|(_, s)| s)
}

pub fn decide(b: &CreateBlock, shapes: &BTreeMap<&'static str, Value>) -> Decision {
    let n = b.name.as_str();
    let keys = names(&b.props);
    let sounds = sound_override(n).or_else(|| sound_block(b));
    let declared = |template: &'static str| Decision::Declared {
        template,
        sounds,
        requires_tool: requires_tool(b),
        shapes: shapes.get(n).cloned(),
        own: None,
        animated: false,
        item: true,
    };
    if let Some(d) = kinetic(b, sounds) {
        return d;
    }
    if let Some(template) = copper_template(n) {
        return declared(template);
    }
    if let Some(d) = own_states(b) {
        return d;
    }
    if let Some(d) = fluid_blocks(b) {
        return d;
    }
    if let Some(d) = copycats(b) {
        return d;
    }
    // AllFluids' `standardFluid` blocks (`LiquidBlock`s) come with their fluid declaration's
    // `world` (`fluid_declarations`), as their buckets do.
    if matches!(n, "honey" | "chocolate") {
        return Decision::Pending("declared by its fluid".into());
    }
    // Blocks with behaviour of their own wait for the phase that ports it.
    if let Some(reason) = later_phase(b) {
        return Decision::Pending(reason);
    }
    // SeatBlock (waterlogged): AllShapes.SEAT, the cushion's half block; its collision
    // below. Mobs landing on it sit
    // (`entity_inside`).
    if dyed(n, "seat").is_some() {
        return Decision::Declared {
            template: "minecraft:heavy_core",
            sounds,
            requires_tool: requires_tool(b),
            shapes: Some(crate::shapes::by_property(
                "waterlogged",
                &["false", "true"],
                &[[0., 0., 0., 16., 8., 16.]],
            )),
            own: None,
            animated: false,
            item: true,
        };
    }
    match keys.as_slice() {
        [] => {
            if has(n, &["window", "framed_glass", "tiled_glass"]) {
                declared("minecraft:glass")
            } else if n == "zinc_ore" {
                declared("minecraft:iron_ore")
            } else if n == "deepslate_zinc_ore" {
                declared("minecraft:deepslate_iron_ore")
            } else if has(n, &["table_cloth"]) {
                declared("minecraft:white_carpet")
            } else {
                declared("minecraft:andesite")
            }
        }
        ["waterlogged"] => declared("minecraft:heavy_core"),
        ["type", "waterlogged"] => declared("minecraft:stone_slab"),
        ["facing", "half", "shape", "waterlogged"] => declared("minecraft:stone_stairs"),
        ["east", "north", "south", "up", "waterlogged", "west"] => {
            declared("minecraft:stone_brick_wall")
        }
        ["east", "north", "south", "waterlogged", "west"] => {
            // WindowGen: windows' and framed and tiled glass panes on `GLASS_PANE`.
            if has(n, &["window", "glass"]) {
                declared("minecraft:glass_pane")
            } else {
                declared("minecraft:iron_bars")
            }
        }
        ["axis"] => declared("minecraft:quartz_pillar"),
        ["facing", "waterlogged"]
            if has(n, &["ladder"])
                && b.props["facing"]
                    .iter()
                    .all(|f| !matches!(f.as_str(), "up" | "down")) =>
        {
            declared("minecraft:ladder")
        }
        ["bottom", "waterlogged"] if has(n, &["scaffolding"]) => declared("minecraft:scaffolding"),
        _ => Decision::Pending(format!(
            "properties {} have no vanilla template (gap 2)",
            keys.join(",")
        )),
    }
}

/// Kinetic blocks: templates where vanilla has their properties (a shaft is an iron
/// chain's axis and waterlogging), own states where it doesn't, and Create's shapes.
fn kinetic(b: &CreateBlock, sounds: Option<&'static str>) -> Option<Decision> {
    use crate::shapes::*;
    let own = |props: &[(&str, &[&str])]| -> Option<Value> {
        let mut m = Map::new();
        for (k, v) in props {
            m.insert((*k).into(), json!(v));
        }
        Some(Value::Object(m))
    };
    let axis: &[&str] = &["x", "y", "z"];
    let bools: &[&str] = &["false", "true"];
    let facing: &[&str] = &["up", "down", "north", "south", "west", "east"];
    let (template, shapes, own) = match b.name.as_str() {
        "shaft" => (
            "minecraft:iron_chain",
            Some(by_axis(&[SIX_VOXEL_POLE])),
            None,
        ),
        // PoweredShaftBlock: AllShapes.EIGHT_VOXEL_POLE, stone's properties; put in place of a
        // shaft by the steam engine two blocks behind it (the glue), no item of its own.
        "powered_shaft" => (
            "minecraft:iron_chain",
            Some(by_axis(&[[4., 0., 4., 12., 16., 12.]])),
            None,
        ),
        // SteamEngineBlock (FaceAttachedHorizontalDirectionalBlock): on the floor, a wall or the
        // ceiling of a tank, copper's properties; its placement on a tank is the glue's. Content
        // shapes select by `face` and `facing`: AllShapes.STEAM_ENGINE / STEAM_ENGINE_CEILING's
        // base and column (their cross-piece left out), and STEAM_ENGINE_WALL turned to `facing`,
        // so light reaches the piston it draws. Defaults first: FLOOR, NORTH.
        "steam_engine" => {
            let px = |b: &[Px]| -> Value {
                json!(b.iter().map(|b| b.map(|v| v / 16.0)).collect::<Vec<_>>())
            };
            // STEAM_ENGINE_WALL written facing north (`forHorizontal(SOUTH)` turned about).
            let wall: [Px; 3] = [
                [1., 1., 13., 15., 15., 16.],
                [3., 3., 1., 13., 13., 16.],
                [1., 4., 3., 15., 12., 11.],
            ];
            let walls = by_horizontal(&wall);
            let mut values = Map::new();
            for facing in ["north", "south", "west", "east"] {
                values.insert(
                    format!("floor,{facing}"),
                    px(&[[1., 0., 1., 15., 3., 15.], [3., 0., 3., 13., 15., 13.]]),
                );
                values.insert(
                    format!("ceiling,{facing}"),
                    px(&[[1., 13., 1., 15., 16., 15.], [3., 1., 3., 13., 16., 13.]]),
                );
                values.insert(format!("wall,{facing}"), walls["values"][facing].clone());
            }
            (
                "minecraft:copper_block",
                Some(json!({ "properties": ["face", "facing"], "values": values })),
                own(&[
                    ("face", &["floor", "wall", "ceiling"]),
                    ("facing", &["north", "south", "west", "east"]),
                    ("waterlogged", bools),
                ]),
            )
        }
        "cogwheel" => (
            "minecraft:iron_chain",
            Some(by_axis(&[SMALL_GEAR, SIX_VOXEL_POLE])),
            None,
        ),
        "large_cogwheel" => (
            "minecraft:iron_chain",
            Some(by_axis(&[LARGE_GEAR, SIX_VOXEL_POLE])),
            None,
        ),
        "gearbox" | "andesite_encased_shaft" | "brass_encased_shaft" => {
            ("minecraft:quartz_pillar", None, None)
        }
        "clutch" | "gearshift" => (
            "minecraft:quartz_pillar",
            None,
            own(&[("axis", axis), ("powered", bools)]),
        ),
        // ChainDriveBlock (RotatedPillarKineticBlock, stone's properties): its axis, the axis
        // its chain runs along and its place in the chain (`none` the default), set by the glue
        // (`updateShape`); ChainGearshiftBlock adds `powered`.
        "encased_chain_drive" => (
            "minecraft:quartz_pillar",
            None,
            own(&[
                ("axis", axis),
                ("axis_along_first", bools),
                ("part", &["none", "start", "middle", "end"]),
            ]),
        ),
        "adjustable_chain_gearshift" => (
            "minecraft:quartz_pillar",
            None,
            own(&[
                ("axis", axis),
                ("axis_along_first", bools),
                ("part", &["none", "start", "middle", "end"]),
                ("powered", bools),
            ]),
        ),
        // SequencedGearshiftBlock (HorizontalAxisKineticBlock, stone's properties): its
        // horizontal axis or `vertical`, and `state` (0 idle, else the instruction running + 1).
        "sequenced_gearshift" => (
            "minecraft:andesite",
            None,
            own(&[
                ("axis", &["x", "z"]),
                ("state", &["0", "1", "2", "3", "4", "5"]),
                ("vertical", bools),
            ]),
        ),
        // SpeedControllerBlock (HorizontalAxisKineticBlock, `SharedProperties::softMetal`):
        // AllShapes.SPEED_CONTROLLER.
        "rotation_speed_controller" => (
            "minecraft:gold_block",
            Some(by_property(
                "axis",
                &["x", "z"],
                &[
                    [0., 0., 0., 16., 4., 16.],
                    [1., 1., 1., 15., 13., 15.],
                    [0., 8., 0., 16., 14., 16.],
                ],
            )),
            own(&[("axis", &["x", "z"])]),
        ),
        "andesite_encased_cogwheel"
        | "brass_encased_cogwheel"
        | "andesite_encased_large_cogwheel"
        | "brass_encased_large_cogwheel" => (
            "minecraft:quartz_pillar",
            None,
            own(&[
                ("axis", axis),
                ("bottom_shaft", bools),
                ("top_shaft", bools),
            ]),
        ),
        "creative_motor" => (
            "minecraft:iron_block",
            Some(by_facing(&[MOTOR_BLOCK])),
            own(&[("facing", facing)]),
        ),
        "water_wheel" => ("minecraft:iron_block", None, own(&[("facing", facing)])),
        // BacktankBlock (HorizontalKineticBlock, waterloggable): copper's or netherite's
        // properties (waxed copper's template: it never weathers), AllShapes.BACKTANK (the tank
        // and the six-voxel pole through it); the glue fills it and keeps its air.
        "copper_backtank" | "netherite_backtank" => (
            if b.name == "copper_backtank" {
                "minecraft:waxed_copper_block"
            } else {
                "minecraft:netherite_block"
            },
            Some(by_property(
                "facing",
                &["north", "south", "west", "east"],
                &[[3., 0., 3., 13., 12., 13.], SIX_VOXEL_POLE],
            )),
            own(&[
                ("facing", &["north", "south", "west", "east"]),
                ("waterlogged", bools),
            ]),
        ),
        // MechanicalPressBlock: a horizontal facing; AllShapes.MECHANICAL_PROCESSOR_SHAPE (a
        // block with a 8x8 hole down its middle, where the head goes).
        "mechanical_press" => (
            "minecraft:iron_block",
            Some(by_property(
                "facing",
                &["north", "south", "west", "east"],
                &[
                    [0., 0., 0., 16., 16., 4.],
                    [0., 0., 12., 16., 16., 16.],
                    [0., 0., 4., 4., 16., 12.],
                    [12., 0., 4., 16., 16., 12.],
                ],
            )),
            own(&[("facing", &["north", "south", "west", "east"])]),
        ),
        // A block entity with item slots needs a template that has one (Horizon's API 15): the
        // barrel's, whose menu the mod keeps closed. AllShapes.MILLSTONE.
        "millstone" => (
            "minecraft:barrel",
            Some(by_property(
                "open",
                &["false", "true"],
                &[[0., 0., 0., 16., 6., 16.], [2., 6., 2., 14., 16., 14.]],
            )),
            None,
        ),
        // ArmBlock (KineticBlock, ICogWheel; `SharedProperties::softMetal`): `ceiling` when
        // placed against a block's underside; AllShapes.MECHANICAL_ARM / MECHANICAL_ARM_CEILING.
        // Its arm and cog are parts.
        "mechanical_arm" => {
            let px = |b: &[Px]| -> Value {
                json!(b.iter().map(|b| b.map(|v| v / 16.0)).collect::<Vec<_>>())
            };
            (
                "minecraft:gold_block",
                Some(json!({ "property": "ceiling", "values": {
                    "false": px(&[
                        [2., 0., 2., 14., 10., 14.],
                        [3., 0., 3., 13., 14., 13.],
                        [0., 0., 0., 16., 6., 16.],
                    ]),
                    "true": px(&[
                        [2., 6., 2., 14., 16., 14.],
                        [3., 2., 3., 13., 16., 13.],
                        [0., 10., 0., 16., 16., 16.],
                    ]) } })),
                own(&[("ceiling", bools)]),
            )
        }
        // EjectorBlock (HorizontalKineticBlock, stone's properties): a depot on a plate, so the
        // barrel's template for its slots; its horizontal facing and waterlogging;
        // AllShapes.CASING_13PX. Its plate and shaft are parts.
        "weighted_ejector" => (
            "minecraft:barrel",
            Some(by_property(
                "facing",
                &["north", "south", "west", "east"],
                &[[0., 0., 0., 16., 13., 16.]],
            )),
            own(&[
                ("facing", &["north", "south", "west", "east"]),
                ("waterlogged", bools),
            ]),
        ),
        // BeltFunnelBlock: a funnel over a belt (placed by the glue in place of a horizontal
        // funnel above one), its facing, `powered`, `shape` and waterlogging, iron's properties
        // as the funnels'; no item of its own (it drops its funnel). AllShapes' BELT_FUNNEL_ shapes;
        // items' collision below.
        "andesite_belt_funnel" | "brass_belt_funnel" => (
            "minecraft:iron_block",
            Some(crate::shapes::belt_funnel().0),
            own(&[
                ("facing", &["north", "south", "west", "east"]),
                ("powered", bools),
                ("shape", &["retracted", "extended", "pushing", "pulling"]),
                ("waterlogged", bools),
            ]),
        ),
        // DepotBlock: its stacks are a block entity's slots, so the barrel's template too.
        // AllShapes.CASING_13PX.
        "depot" => (
            "minecraft:barrel",
            Some(by_property(
                "open",
                &["false", "true"],
                &[[0., 0., 0., 16., 13., 16.]],
            )),
            None,
        ),
        // BeltBlock: drawn by its renderer only (the block model is a particle). Shapes:
        // BeltShapes' by facing, slope, part and casing (`getShape`); its collision below.
        "belt" => (
            "minecraft:iron_block",
            Some(belt_shapes().0),
            own(&[
                ("facing", &["north", "south", "west", "east"]),
                (
                    "slope",
                    &["horizontal", "upward", "downward", "vertical", "sideways"],
                ),
                ("part", &["start", "middle", "end", "pulley"]),
                ("casing", bools),
                ("waterlogged", bools),
            ]),
        ),
        // Create's diodes are vanilla diodes (`AbstractDiodeBlock`, REPEATER's properties): the
        // repeater gives shape, placement and survival; the glue gives the latch's rules.
        "powered_toggle_latch" => (
            "minecraft:repeater",
            None,
            own(&[
                ("facing", &["north", "south", "west", "east"]),
                ("powered", bools),
                ("powering", bools),
            ]),
        ),
        "powered_latch" => (
            "minecraft:repeater",
            None,
            own(&[
                ("facing", &["north", "south", "west", "east"]),
                ("powered", bools),
                ("powered_side", bools),
                ("powering", bools),
            ]),
        ),
        // BrassDiodeBlock (`AbstractDiodeBlock`, REPEATER's properties): the repeater gives
        // shape, placement and survival; the glue gives the diode's rules and its block entity.
        "pulse_repeater" | "pulse_extender" | "pulse_timer" => (
            "minecraft:repeater",
            None,
            own(&[
                ("facing", &["north", "south", "west", "east"]),
                ("inverted", bools),
                ("powered", bools),
                ("powering", bools),
            ]),
        ),
        // RoseQuartzLampBlock: REDSTONE_LAMP's properties (glass sounds, strength 0.3) but no
        // redstone conductor (`shouldCheckWeakPower` false): glowstone's template, without its
        // light (`declaration`); the glue gives its signal and its cluster.
        "rose_quartz_lamp" => (
            "minecraft:glowstone",
            None,
            own(&[("activate", bools), ("powered", bools), ("powering", bools)]),
        ),
        // AnalogLeverBlock (FaceAttachedHorizontalDirectionalBlock, `initialProperties(LEVER)`):
        // the lever's shape, placement and survival; its own states without `powered` (its
        // block entity's state is the signal, the glue's), the state definition's first state
        // its default (FLOOR, NORTH).
        "analog_lever" => (
            "minecraft:lever",
            None,
            own(&[
                ("face", &["floor", "wall", "ceiling"]),
                ("facing", &["north", "south", "west", "east"]),
            ]),
        ),
        // SmartObserverBlock and ThresholdSwitchBlock (DirectedDirectionalBlock,
        // `SharedProperties::stone`, no redstone conductor): full blocks facing their target,
        // TARGET WALL by default; glowstone's template without its light, as the contacts.
        "content_observer" => (
            "minecraft:glowstone",
            None,
            own(&[
                ("facing", &["north", "south", "west", "east"]),
                ("powered", bools),
                ("target", &["wall", "floor", "ceiling"]),
            ]),
        ),
        "stockpile_switch" => (
            "minecraft:glowstone",
            None,
            own(&[
                ("facing", &["north", "south", "west", "east"]),
                ("level", &["0", "1", "2", "3", "4", "5"]),
                ("target", &["wall", "floor", "ceiling"]),
            ]),
        ),
        // CuckooClockBlock (HorizontalKineticBlock, `SharedProperties::wooden`): AllShapes
        // .CUCKOO_CLOCK, a shaft out of its back; the hands are parts.
        "cuckoo_clock" | "mysterious_cuckoo_clock" => (
            "minecraft:stripped_spruce_wood",
            Some(by_horizontal(&[[1., 0., 1., 15., 19., 15.]])),
            own(&[("facing", &["north", "south", "west", "east"])]),
        ),
        // DisplayLinkBlock (WrenchableDirectionalBlock, `SharedProperties::softMetal`): on the
        // clicked face, `powered` by its neighbours; AllShapes.DATA_GATHERER to its facing. Not
        // a full block, so no redstone conductor: glowstone's template without its light.
        "display_link" => (
            "minecraft:glowstone",
            Some(by_facing(&[
                [1., 0., 1., 15., 6., 15.],
                [3., 5., 3., 13., 9., 13.],
            ])),
            own(&[("facing", facing), ("powered", bools)]),
        ),
        // FlapDisplayBlock (HorizontalKineticBlock, `SharedProperties::softMetal`): its facing,
        // joined to the boards above and below it, waterlogged; AllShapes.FLAP_DISPLAY. Its
        // cog turns on its facing's axis.
        "display_board" => (
            "minecraft:gold_block",
            Some(by_horizontal(&[[0., 0., 3., 16., 16., 13.]])),
            own(&[
                ("down", bools),
                ("facing", &["north", "south", "west", "east"]),
                ("up", bools),
                ("waterlogged", bools),
            ]),
        ),
        // FluidTankBlock: `noOcclusion`, see-through windows: glass's template (no random
        // ticks, nothing hidden behind it), copper's sounds. Defaults first: TOP, BOTTOM, WINDOW.
        "fluid_tank" => (
            "minecraft:glass",
            None,
            own(&[
                ("bottom", &["true", "false"]),
                (
                    "shape",
                    &[
                        "window",
                        "plain",
                        "window_nw",
                        "window_sw",
                        "window_ne",
                        "window_se",
                    ],
                ),
                ("top", &["true", "false"]),
            ]),
        ),
        // EncasedFanBlock: any facing, a full block of andesite's properties
        // (SharedProperties.stone).
        "encased_fan" => ("minecraft:andesite", None, own(&[("facing", facing)])),
        // WindmillBearingBlock (BearingBlock): any facing, a full block.
        "windmill_bearing" => ("minecraft:iron_block", None, own(&[("facing", facing)])),
        // GantryShaftBlock (DirectionalKineticBlock): AllShapes.EIGHT_VOXEL_POLE on its facing's
        // axis, stone's properties; its place in the line and redstone power.
        "gantry_shaft" => (
            "minecraft:stone",
            Some(by_facing(&[[4., 0., 4., 12., 16., 12.]])),
            own(&[
                ("facing", facing),
                ("part", &["start", "middle", "end", "single"]),
                ("powered", bools),
            ]),
        ),
        // GaugeBlock (DirectionalAxisKineticBlock, `SharedProperties::wooden`): facing and its
        // shaft's axis; AllShapes.GAUGE_SHAPE_UP to its facing (GaugeShaper's quarter turn for
        // `axis_along_first` is not kept: content shapes select by one property). The base is
        // its model; shaft, heads and dials are parts.
        "speedometer" | "stressometer" => (
            "minecraft:stripped_spruce_wood",
            Some(by_facing(&GAUGE)),
            own(&[("axis_along_first", bools), ("facing", facing)]),
        ),
        // GantryCarriageBlock (DirectionalAxisKineticBlock): a full block of stone's properties.
        "gantry_carriage" => (
            "minecraft:stone",
            None,
            own(&[("axis_along_first", bools), ("facing", facing)]),
        ),
        // MechanicalCrafterBlock (HorizontalKineticBlock, `SharedProperties::softMetal`): a full
        // block, its facing and where it points.
        "mechanical_crafter" => (
            "minecraft:gold_block",
            None,
            own(&[
                ("facing", &["north", "south", "west", "east"]),
                ("pointing", &["up", "left", "down", "right"]),
            ]),
        ),
        // LinearChassisBlock (`SharedProperties::wooden`): a pillar on its axis, glued ends.
        "linear_chassis" | "secondary_linear_chassis" => (
            "minecraft:stripped_spruce_wood",
            None,
            own(&[
                ("axis", axis),
                ("sticky_bottom", bools),
                ("sticky_top", bools),
            ]),
        ),
        // MechanicalBearingBlock (BearingBlock): as the windmill bearing.
        "mechanical_bearing" => ("minecraft:iron_block", None, own(&[("facing", facing)])),
        // ClockworkBearingBlock (BearingBlock): as the mechanical bearing.
        "clockwork_bearing" => ("minecraft:iron_block", None, own(&[("facing", facing)])),
        // PulleyBlock (HorizontalAxisKineticBlock, stone's properties, `noOcclusion`): a full
        // block on a horizontal axis; glass's template hides nothing behind it.
        "rope_pulley" => ("minecraft:glass", None, own(&[("axis", &["x", "z"])])),
        // PulleyBlock.RopeBlock: AllShapes.FOUR_VOXEL_POLE upright, waterlogged as it is placed
        // (in water); no item (`dropOther` none: only a pulley places it).
        "rope" => (
            "minecraft:heavy_core",
            Some(by_property(
                "waterlogged",
                bools,
                &[[6., 0., 6., 10., 16., 10.]],
            )),
            None,
        ),
        // PulleyBlock.MagnetBlock: AllShapes.PULLEY_MAGNET (its plate reaching 3 px into the
        // block below, and the pole), stone's properties.
        "pulley_magnet" => (
            "minecraft:heavy_core",
            Some(by_property(
                "waterlogged",
                bools,
                &[[3., -3., 3., 13., 2., 13.], [6., 0., 6., 10., 16., 10.]],
            )),
            None,
        ),
        // ElevatorPulleyBlock (HorizontalKineticBlock, `SharedProperties::softMetal`):
        // AllShapes.ELEVATOR_PULLEY (two walls across its shaft and the box between them).
        "elevator_pulley" => {
            let px = |b: &[Px]| -> Value {
                json!(b.iter().map(|b| b.map(|v| v / 16.0)).collect::<Vec<_>>())
            };
            let along_x = px(&[
                [0., 0., 0., 16., 16., 2.],
                [0., 0., 14., 16., 16., 16.],
                [2., 0., 2., 14., 14., 14.],
            ]);
            let along_z = px(&[
                [0., 0., 0., 2., 16., 16.],
                [14., 0., 0., 16., 16., 16.],
                [2., 0., 2., 14., 14., 14.],
            ]);
            (
                "minecraft:gold_block",
                Some(json!({ "property": "facing", "values": {
                    "east": along_x, "west": along_x, "north": along_z, "south": along_z } })),
                own(&[("facing", &["north", "south", "west", "east"])]),
            )
        }
        // RedstoneContactBlock (WrenchableDirectionalBlock, stone's properties): its facing and
        // `powered`; not a redstone conductor (`shouldCheckWeakPower` false), so glowstone's
        // template without its light, as the rose quartz lamp; the glue gives its signal.
        "redstone_contact" => (
            "minecraft:glowstone",
            None,
            own(&[("facing", facing), ("powered", bools)]),
        ),
        // ElevatorContactBlock (`SharedProperties::softMetal`): facing (south by default),
        // `calling`, `powered`, `powering`; the redstone contact's template.
        "elevator_contact" => (
            "minecraft:glowstone",
            None,
            own(&[
                ("calling", bools),
                ("facing", &["south", "up", "down", "north", "west", "east"]),
                ("powered", bools),
                ("powering", bools),
            ]),
        ),
        // SailBlock: a thin plane on any facing (AllShapes.SAIL / SAIL_FRAME, forDirectional
        // from up), wood's template with scaffolding's sounds.
        "sail_frame" => (
            "minecraft:oak_planks",
            Some(by_facing(&[[0., 5., 0., 16., 9., 16.]])),
            own(&[("facing", facing)]),
        ),
        n if n.ends_with("_sail") => (
            "minecraft:oak_planks",
            Some(by_facing(&[[0., 5., 0., 16., 10., 16.]])),
            own(&[("facing", facing)]),
        ),
        // TrackBlock: its own shapes (TrackShape), drawn by its blockstate's models;
        // `getFullShape` for the outline, its collision below.
        "track" => (
            "minecraft:iron_block",
            Some(track_shapes(&TRACK_SHAPES).0),
            own(&[
                ("shape", &TRACK_SHAPES),
                ("turn", bools),
                ("waterlogged", bools),
            ]),
        ),
        // FunnelBlock: facing (away from the inventory it is on), `extracting`, `powered`;
        // AllShapes' FUNNEL_ shapes; items' collision below.
        "andesite_funnel" | "brass_funnel" => (
            "minecraft:iron_block",
            Some(crate::shapes::funnel()),
            own(&[
                ("extracting", bools),
                ("facing", facing),
                ("powered", bools),
                ("waterlogged", bools),
            ]),
        ),
        // ItemDrainBlock: AllShapes.CASING_13PX, so items land on its grate and light reaches
        // the fluid and the stack drawn in it.
        "item_drain" => (
            "minecraft:iron_block",
            Some(json!({ "default": [[0.0, 0.0, 0.0, 1.0, 0.8125, 1.0]] })),
            None,
        ),
        // SpoutBlock: a copper-propertied block, AllShapes.SPOUT approximated by its body.
        "spout" => (
            "minecraft:copper_block",
            Some(fixed(&[[1., 2., 1., 15., 14., 15.]])),
            None,
        ),
        // SawBlock (DirectionalAxisKineticBlock): facing, its shaft's axis, `flipped`;
        // AllShapes.CASING_12PX to its facing, so items land on its top at 12 px, under the
        // blade, and its filter slot is in reach.
        "mechanical_saw" => (
            "minecraft:iron_block",
            Some(by_facing(&[[0., 0., 0., 16., 12., 16.]])),
            own(&[
                ("axis_along_first", bools),
                ("facing", facing),
                ("flipped", bools),
            ]),
        ),
        // DeployerBlock (DirectionalAxisKineticBlock): AllShapes.DEPLOYER_INTERACTION (the 12 px
        // casing and its pole through the block) to its facing, stone's properties.
        "deployer" => (
            "minecraft:stone",
            Some(by_facing(&[
                [0., 0., 0., 16., 12., 16.],
                [5., 0., 5., 11., 16., 11.],
            ])),
            own(&[("axis_along_first", bools), ("facing", facing)]),
        ),
        // DrillBlock (DirectionalKineticBlock): any facing, iron's properties;
        // AllShapes.CASING_12PX to its facing (`getShape`), the head drawn out front.
        "mechanical_drill" => (
            "minecraft:iron_block",
            Some(by_facing(&[[0., 0., 0., 16., 12., 16.]])),
            own(&[("facing", facing), ("waterlogged", bools)]),
        ),
        // ChuteBlock: a barrel's template for its one slot; gold's properties; its facing
        // (down, or a diagonal's), `shape` and waterlogging; ChuteShapes (its collision below).
        "chute" => (
            "minecraft:barrel",
            Some(crate::shapes::chute_shapes().0),
            own(&[
                ("facing", &["down", "north", "south", "west", "east"]),
                ("shape", &["normal", "window", "encased", "intersection"]),
                ("waterlogged", bools),
            ]),
        ),
        // SmartChuteBlock: the chute's barrel template for its one slot, a full block; only
        // `powered`, true by default (`registerDefaultState`), the glue sets it from redstone.
        "smart_chute" => (
            "minecraft:barrel",
            None,
            own(&[("powered", &["true", "false"])]),
        ),
        // ItemVaultBlock: a barrel's template for its 20 slots (`vaultCapacity`), a full block;
        // its horizontal axis (x by default) and `large`, set by the glue as vaults form.
        "item_vault" => (
            "minecraft:barrel",
            None,
            own(&[("axis", &["x", "z"]), ("large", bools)]),
        ),
        // SchematicannonBlock: its five slots are a block entity's, so the barrel's template
        // (dispenser's properties); AllShapes.SCHEMATICANNON_SHAPE. Its barrel is drawn by the
        // glue (`part_schematicannon_*`).
        "schematicannon" => (
            "minecraft:barrel",
            Some(by_property(
                "open",
                &["false", "true"],
                &[[1., 0., 1., 15., 8., 15.], [0.5, 8., 0.5, 15.5, 11., 15.5]],
            )),
            None,
        ),
        // SchematicTableBlock (HorizontalDirectionalBlock): its two slots a block entity's (the
        // barrel's template), `facing` north first; AllShapes.SCHEMATICS_TABLE (symmetric, so
        // as written for north).
        "schematic_table" => (
            "minecraft:barrel",
            Some(by_horizontal(&[
                [4., 0., 4., 12., 12., 12.],
                [0., 11., 2., 16., 14., 14.],
            ])),
            own(&[("facing", &["north", "south", "west", "east"])]),
        ),
        // StationBlock: AllShapes.STATION, gold's properties (its track target is the glue's).
        "track_station" => (
            "minecraft:gold_block",
            Some(crate::shapes::fixed(&crate::shapes::STATION)),
            None,
        ),
        // SignalBlock: beside a track it splits it into sections; its type and redstone power.
        "track_signal" => (
            "minecraft:iron_block",
            None,
            own(&[
                ("powered", bools),
                ("type", &["entry_signal", "cross_signal"]),
            ]),
        ),
        // StandardBogeyBlock: on the track, along an axis; its wheels drawn by the train.
        "small_bogey" | "large_bogey" => (
            "minecraft:iron_block",
            None,
            own(&[("axis", &["z", "x"]), ("waterlogged", bools)]),
        ),
        // MechanicalPistonBlock (DirectionalAxisKineticBlock): facing, its shaft's axis
        // (`axis_along_first`) and `state`; a full block here (Create's casing is 12px).
        "mechanical_piston" | "sticky_mechanical_piston" => (
            "minecraft:andesite",
            None,
            own(&[
                ("axis_along_first", bools),
                ("facing", facing),
                ("state", &["retracted", "moving", "extended"]),
            ]),
        ),
        // PistonExtensionPoleBlock: AllShapes.FOUR_VOXEL_POLE along its facing.
        "piston_extension_pole" => (
            "minecraft:andesite",
            Some(by_facing(&[[6., 0., 6., 10., 16., 10.]])),
            own(&[("facing", facing)]),
        ),
        // MechanicalPistonHeadBlock: its plate and the pole into it (vanilla's piston head).
        "mechanical_piston_head" => (
            "minecraft:andesite",
            Some(by_facing(&[
                [0., 12., 0., 16., 16., 16.],
                [6., 0., 6., 10., 12., 10.],
            ])),
            own(&[("facing", facing), ("type", &["normal", "sticky"])]),
        ),
        // FluidPipeBlock: a side open where it connects (the glue sets them,
        // `updateBlockState`); copper's properties; the core as its shape.
        "fluid_pipe" => (
            "minecraft:copper_block",
            Some(by_property("north", bools, &[[4., 4., 4., 12., 12., 12.]])),
            own(&[
                ("down", bools),
                ("east", bools),
                ("north", bools),
                ("south", bools),
                ("up", bools),
                ("waterlogged", bools),
                ("west", bools),
            ]),
        ),
        // PumpBlock: any facing, AllShapes.PUMP; copper's properties.
        "mechanical_pump" => (
            "minecraft:copper_block",
            Some(by_facing(&[[2., 0., 2., 14., 16., 14.]])),
            own(&[("facing", facing), ("waterlogged", bools)]),
        ),
        // BasinBlock: a barrel's template for its 18 slots (inputs 0–8, outputs 9–17), stone's
        // properties, netherite's sounds; AllShapes.BASIN_COLLISION_SHAPE (a floor at 5/16
        // inside a rim).
        "basin" => (
            "minecraft:barrel",
            Some(by_property(
                "facing",
                &["down", "north", "south", "west", "east"],
                &BASIN,
            )),
            own(&[("facing", &["down", "north", "south", "west", "east"])]),
        ),
        // MechanicalMixerBlock: a casing of stone's properties; its cog and head are parts.
        "mechanical_mixer" => ("minecraft:andesite", None, None),
        // BlazeBurnerBlock: its heat level and horizontal facing, gold's properties
        // (SharedProperties.softMetal), AllShapes.HEATER_BLOCK_SHAPE; the cage its model
        // (`blaze_burner_states`), the blaze its block entity's. LitBlazeBurnerBlock: its flame
        // instead.
        "blaze_burner" => (
            "minecraft:gold_block",
            Some(by_property("blaze", HEATS, &[[1., 0., 1., 15., 14., 15.]])),
            own(&[
                ("blaze", HEATS),
                ("facing", &["north", "south", "west", "east"]),
            ]),
        ),
        "lit_blaze_burner" => (
            "minecraft:gold_block",
            Some(by_property(
                "flame_type",
                &["regular", "soul"],
                &[[1., 0., 1., 15., 14., 15.]],
            )),
            own(&[("flame_type", &["regular", "soul"])]),
        ),
        // CrushingWheelBlock (RotatedPillarKineticBlock): a full block on an axis, stone's
        // properties, not hiding its neighbours; an iron chain's template places it on the
        // clicked face's axis.
        "crushing_wheel" => (
            "minecraft:iron_chain",
            Some(by_axis(&[[0., 0., 0., 16., 16., 16.]])),
            None,
        ),
        // CrushingWheelControllerBlock: it has no `getShape`, so a full cube stops the crosshair,
        // undrawn; it is air to a click, which the glue swallows. Placed and removed by the wheels,
        // no drops.
        "crushing_wheel_controller" => (
            "minecraft:structure_void",
            Some(json!({ "default": [[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]] })),
            own(&[("facing", facing), ("valid", bools)]),
        ),
        // CartAssemblerBlock.MinecartAnchorBlock: a plain block with HORIZONTAL_AXIS, stone's
        // properties and an empty shape (`Shapes.empty()`: no outline, collision or occlusion;
        // so not a solid render, letting light and sky through, as glass's template does). No
        // item: only contraptions hold it.
        "minecart_anchor" => (
            "minecraft:glass",
            Some(json!({ "property": "axis", "values": { "x": [], "z": [] } })),
            own(&[("axis", &["x", "z"])]),
        ),
        "hand_crank" => (
            "minecraft:heavy_core",
            Some(by_facing(&CRANK)),
            own(&[("facing", facing), ("waterlogged", bools)]),
        ),
        // BeltTunnelBlock (andesite): its own `axis` (HORIZONTAL_AXIS) and shape, which its walls
        // follow (`BeltTunnelShapes.getShape`).
        "andesite_tunnel" | "brass_tunnel" => {
            (
                // BrassTunnelBlock: brass's properties (gold), andesite's for the other.
                if b.name == "brass_tunnel" {
                    "minecraft:gold_block"
                } else {
                    "minecraft:polished_andesite"
                },
                Some(crate::shapes::belt_tunnel()),
                own(&[
                    ("axis", &["x", "z"]),
                    (
                        "shape",
                        &["straight", "window", "closed", "t_left", "t_right", "cross"],
                    ),
                ]),
            )
        }
        // RedstoneLinkBlock (`SharedProperties::wooden`): a tablet on the block behind it,
        // AllShapes.REDSTONE_BRIDGE (VERTICAL_TABLET_SHAPE facing south, the square tablet up or
        // down); the glue gives its signal, network and survival.
        "redstone_link" => {
            let side = |b: Px| json!([b.map(|v| v / 16.0)]);
            (
                "minecraft:stripped_spruce_wood",
                Some(json!({ "property": "facing", "values": {
                    "south": side([3., 1., -1., 13., 15., 3.]),
                    "north": side([3., 1., 13., 13., 15., 17.]),
                    "east": side([-1., 1., 3., 3., 15., 13.]),
                    "west": side([13., 1., 3., 17., 15., 13.]),
                    "up": side([2., -1., 2., 14., 3., 14.]),
                    "down": side([2., 13., 2., 14., 17., 14.]) } })),
                own(&[("facing", facing), ("powered", bools), ("receiver", bools)]),
            )
        }
        // FlywheelBlock (RotatedPillarKineticBlock, `SharedProperties::softMetal`, `noOcclusion`):
        // AllShapes.LARGE_GEAR on its axis; the wheel and its shaft are drawn turning.
        "flywheel" => (
            "minecraft:iron_chain",
            Some(by_axis(&[LARGE_GEAR, SIX_VOXEL_POLE])),
            own(&[("axis", &["y", "x", "z"])]),
        ),
        // TurntableBlock.getShape returns AllShapes.TURNTABLE_SHAPE independently of
        // state. Its rotation axis is Y, without an axis state property.
        "turntable" => (
            "minecraft:oak_planks",
            Some(fixed(&[
                [1., 4., 1., 15., 8., 15.],
                [5., 0., 5., 11., 4., 11.],
            ])),
            own(&[]),
        ),
        // LargeWaterWheelBlock (RotatedPillarKineticBlock, `SharedProperties::wooden`,
        // `noOcclusion`): its axis (y first) and `extension`; glass's template hides nothing
        // beside it (the wheel is drawn as a part, not in the chunk mesh).
        "large_water_wheel" => (
            "minecraft:glass",
            None,
            own(&[("axis", &["y", "x", "z"]), ("extension", bools)]),
        ),
        // WaterWheelStructuralBlock (DirectionalBlock, `noOcclusion`, RenderShape.INVISIBLE):
        // placed around a large wheel by the glue, pointing at it; no item.
        "water_wheel_structure" => (
            "minecraft:glass",
            None,
            own(&[("facing", &["down", "up", "north", "south", "west", "east"])]),
        ),
        // GirderEncasedShaftBlock (HorizontalAxisKineticBlock, `SharedProperties::softMetal`,
        // netherite's sounds): AllShapes.GIRDER_BEAM_SHAFT (the beam across its axis and the
        // shaft along it); `top`/`bottom` as the girder's; no item (a shaft on a girder).
        "metal_girder_encased_shaft" => {
            let along = |a: &str| -> Vec<Value> {
                let (beam, shaft): (Px, Px) = if a == "x" {
                    ([4., 2., 0., 12., 14., 16.], [0., 5., 5., 16., 11., 11.])
                } else {
                    ([0., 2., 4., 16., 14., 12.], [5., 5., 0., 11., 11., 16.])
                };
                [beam, shaft]
                    .iter()
                    .map(|b| json!(b.map(|v| v / 16.0)))
                    .collect()
            };
            (
                "minecraft:iron_chain",
                Some(json!({ "property": "axis", "values": { "x": along("x"), "z": along("z") } })),
                own(&[
                    ("axis", &["x", "z"]),
                    ("bottom", bools),
                    ("top", bools),
                    ("waterlogged", bools),
                ]),
            )
        }
        _ => return None,
    };
    // KineticBlock.getRenderShape: shafts and cogs are all moving parts (valve handles, hand
    // cranks too, are declared with their own states: `own_states`); casings, gearboxes and
    // motors keep their model and show their shafts as parts.
    let animated = matches!(
        b.name.as_str(),
        "shaft"
            | "powered_shaft"
            | "cogwheel"
            | "large_cogwheel"
            | "hand_crank"
            | "belt"
            | "crushing_wheel"
            | "gantry_shaft"
            | "flywheel"
            | "turntable"
            | "large_water_wheel"
    );
    Some(Decision::Declared {
        template,
        sounds,
        requires_tool: requires_tool(b),
        shapes,
        own,
        animated,
        // Create's registrations without `.item()`: no player holds these. `DYED_SAILS` has none
        // either, but 0.2.3 gave them one, and a stack of an item that is gone, in a shulker box,
        // throws its owner out of the world.
        item: !matches!(
            b.name.as_str(),
            "belt"
                | "crushing_wheel_controller"
                | "minecart_anchor"
                | "powered_shaft"
                | "rope"
                | "pulley_magnet"
                | "andesite_belt_funnel"
                | "brass_belt_funnel"
                | "water_wheel_structure"
                | "metal_girder_encased_shaft"
                | "large_bogey"
                | "small_bogey"
                | "lit_blaze_burner"
                | "mechanical_piston_head"
        ),
    })
}

/// `TrackShape`'s names, the default state's (ZO) first.
const TRACK_SHAPES: [&str; 19] = [
    "zo", "none", "xo", "pd", "nd", "an", "as", "ae", "aw", "tn", "ts", "te", "tw", "cr_o", "cr_d",
    "cr_pdx", "cr_pdz", "cr_ndx", "cr_ndz",
];

/// `DyeColor`'s names, in its order.
pub const DYES: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// The colour a dyed block's name starts with (`black_toolbox` is black).
fn dyed<'a>(name: &'a str, family: &str) -> Option<&'a str> {
    let colour = name.strip_suffix(family)?.strip_suffix('_')?;
    DYES.contains(&colour).then_some(colour)
}

/// Blocks with state properties no vanilla block has (gap 2) whose behaviour is a template's plus
/// the glue's: valve handles, sliding doors, toolboxes, postboxes and nixie tubes. Each is declared
/// with its own `state_properties`, Create's default state first, and Create's shape selected by
/// its state properties.
fn own_states(b: &CreateBlock) -> Option<Decision> {
    use crate::shapes::*;
    let n = b.name.as_str();
    let own = |props: &[(&str, &[&str])]| -> Value {
        let mut m = Map::new();
        for (k, v) in props {
            m.insert((*k).into(), json!(v));
        }
        Value::Object(m)
    };
    let bools: &[&str] = &["false", "true"];
    // HORIZONTAL_FACING's values; `any()` is north.
    let horizontal: &[&str] = &["north", "south", "west", "east"];
    let px = |boxes: &[Px]| -> Value {
        json!(
            boxes
                .iter()
                .map(|b| b.map(|v| v / 16.0))
                .collect::<Vec<_>>()
        )
    };
    let declared = |template: &'static str,
                    sounds: &'static str,
                    requires_tool: bool,
                    shapes: Option<Value>,
                    own: Value,
                    item: bool| Decision::Declared {
        template,
        sounds: Some(sounds),
        requires_tool: Some(requires_tool),
        shapes,
        own: Some(own),
        animated: false,
        item,
    };
    // ValveHandleBlock (HandCrankBlock: DirectionalKineticBlock, waterlogged), copper's
    // properties (`BuilderTransformers.valveHandle`): the hand crank's heavy core template,
    // AllShapes.VALVE_HANDLE to its facing. `FACING` has no default of its own: `any()` is down.
    // Its model is a moving part, as a hand crank's (`HandCrankBlock.getRenderShape`): the
    // block entity draws it turned.
    if n == "copper_valve_handle" || dyed(n, "valve_handle").is_some() {
        let mut valve = declared(
            "minecraft:heavy_core",
            "minecraft:copper_block",
            true,
            Some(by_facing(&[
                [5., 0., 5., 11., 4., 11.],
                [1., 3., 1., 15., 8., 15.],
            ])),
            own(&[
                ("facing", &["down", "up", "north", "south", "west", "east"]),
                ("waterlogged", bools),
            ]),
            true,
        );
        if let Decision::Declared { animated, .. } = &mut valve {
            *animated = true;
        }
        return Some(valve);
    }
    // SlidingDoorBlock (DoorBlock, `initialProperties(IRON_DOOR)`, strength 3/6, the sound of
    // its BlockSetType): the iron door's template (both halves, hinges, redstone, no opening by
    // hand: the glue opens it as Create does) with DoorBlock's `powered` and Create's `visible`
    // (true in `any()`). Closed and visible it keeps the door's shape; open, or closed and
    // hidden in the wall, its panel slides beside the frame (SlidingDoorShapes.get).
    if let Some(sounds) = match n {
        "andesite_door" | "brass_door" | "copper_door" => Some("minecraft:stone"),
        "train_door" => Some("minecraft:netherite_block"),
        "framed_glass_door" => Some("minecraft:glass"),
        _ => None,
    } {
        let fold = matches!(n, "andesite_door" | "copper_door");
        let sliding = |facing: &str, right: bool| -> Px {
            match (facing, right, fold) {
                ("south", true, false) => [-13., 0., 0., 3., 16., 3.],
                ("south", false, false) => [13., 0., 0., 29., 16., 3.],
                ("west", true, false) => [13., 0., -13., 16., 16., 3.],
                ("west", false, false) => [13., 0., 13., 16., 16., 29.],
                ("north", true, false) => [13., 0., 13., 29., 16., 16.],
                ("north", false, false) => [-13., 0., 13., 3., 16., 16.],
                ("east", true, false) => [0., 0., 13., 3., 16., 29.],
                ("east", false, false) => [0., 0., -13., 3., 16., 3.],
                ("south", true, true) => [-3., 0., 0., 3., 16., 9.],
                ("south", false, true) => [13., 0., 0., 19., 16., 9.],
                ("west", true, true) => [7., 0., -3., 16., 16., 3.],
                ("west", false, true) => [7., 0., 13., 16., 16., 19.],
                ("north", true, true) => [13., 0., 7., 19., 16., 16.],
                ("north", false, true) => [-3., 0., 7., 3., 16., 16.],
                ("east", true, true) => [0., 0., 13., 9., 16., 19.],
                _ => [0., 0., -3., 9., 16., 3.],
            }
        };
        let mut values = Map::new();
        for facing in horizontal {
            let closed: Px = match *facing {
                "north" => [0., 0., 13., 16., 16., 16.],
                "south" => [0., 0., 0., 16., 16., 3.],
                "west" => [13., 0., 0., 16., 16., 16.],
                _ => [0., 0., 0., 3., 16., 16.],
            };
            for (hinge, right) in [("left", false), ("right", true)] {
                for open in bools {
                    for visible in bools {
                        let shape = if *open == "false" && *visible == "true" {
                            closed
                        } else {
                            sliding(facing, right)
                        };
                        values.insert(format!("{open},{visible},{facing},{hinge}"), px(&[shape]));
                    }
                }
            }
        }
        return Some(declared(
            "minecraft:iron_door",
            sounds,
            true,
            Some(json!({
                "properties": ["open", "visible", "facing", "hinge"],
                "values": values
            })),
            own(&[
                ("facing", horizontal),
                ("half", &["lower", "upper"]),
                ("hinge", &["left", "right"]),
                ("open", bools),
                ("powered", bools),
                ("visible", &["true", "false"]),
            ]),
            true,
        ));
    }
    // StickerBlock (WrenchableDirectionalBlock, `SharedProperties::stone`): its facing (`any()`
    // is down), `powered` and `extended`, a full block; the glue flips `extended` on each
    // rising signal and contraptions take the block an extended one faces.
    if n == "sticker" {
        return Some(declared(
            "minecraft:andesite",
            "minecraft:stone",
            true,
            None,
            own(&[
                ("extended", bools),
                ("facing", &["down", "up", "north", "south", "west", "east"]),
                ("powered", bools),
            ]),
            true,
        ));
    }
    // HarvesterBlock and PloughBlock (AttachedActorBlock, `SharedProperties::stone`): a
    // horizontal facing and waterlogging, AllShapes.HARVESTER_BASE (written facing south, the
    // plate against the block behind) turned to it; their behaviour is on contraptions.
    if n == "mechanical_harvester" || n == "mechanical_plough" {
        return Some(declared(
            "minecraft:andesite",
            "minecraft:stone",
            true,
            Some(by_horizontal(&[[0., 2., 13., 16., 14., 16.]])),
            own(&[("facing", horizontal), ("waterlogged", bools)]),
            true,
        ));
    }
    // ToolboxBlock (`SharedProperties::wooden`, wood sounds): a container whose menu opens on use,
    // so the barrel's template; AllShapes.TOOLBOX turned to its facing.
    if dyed(n, "toolbox").is_some() {
        return Some(declared(
            "minecraft:barrel",
            "minecraft:oak_planks",
            false,
            Some(by_horizontal(&[[1., 0., 4., 15., 9., 12.]])),
            own(&[("facing", horizontal), ("waterlogged", bools)]),
            true,
        ));
    }
    // PackagerBlock (BuilderTransformers.packager: `SharedProperties::softMetal`, netherite's
    // sounds, not a redstone conductor): facing (DirectionalBlock's, down first), `powered`,
    // `linked`; a full block. Its box and address are the native mod's. On iron's template
    // (a solid block: a declared shape leaves the template's `isSolid`), so a sign on its side
    // stays (`WallSignBlock.canSurvive`) and gives the packager its address.
    if n == "packager" {
        let full = [[0., 0., 0., 16., 16., 16.]];
        return Some(declared(
            "minecraft:iron_block",
            "minecraft:netherite_block",
            true,
            Some(by_property("powered", bools, &full)),
            own(&[
                ("facing", &["down", "up", "north", "south", "west", "east"]),
                ("powered", bools),
                ("linked", bools),
            ]),
            true,
        ));
    }
    // RepackagerBlock (PackagerBlock without `linked`): facing and `powered`, a full block.
    if n == "repackager" {
        let full = [[0., 0., 0., 16., 16., 16.]];
        return Some(declared(
            "minecraft:iron_block",
            "minecraft:netherite_block",
            true,
            Some(by_property("powered", bools, &full)),
            own(&[
                ("facing", &["down", "up", "north", "south", "west", "east"]),
                ("powered", bools),
            ]),
            true,
        ));
    }
    // PackagerLinkBlock and FactoryPanelBlock (FaceAttachedHorizontalDirectionalBlock: FLOOR,
    // NORTH by default; `powered`, `waterlogged`): the grindstone's template places them on the
    // clicked face and keeps them there whatever is behind (Create's link survives anywhere, the
    // gauge on any face with a collision shape), and gives no signal (the link's `powered` is
    // its input; the gauge's is never set). Their shapes follow `face` and `facing`: AllShapes.
    // STOCK_LINK, and the gauge's AllShapes.FACTORY_PANEL_FALLBACK (two pixels over the face it
    // hangs on, `forDirectional(UP)`). Create's per-panel shape follows the gauge's block entity,
    // which a declaration can't; the fallback is the shape it publishes without one. Entities
    // pass through them (`getCollisionShape`).
    if n == "stock_link" || n == "factory_gauge" {
        let gauge = n == "factory_gauge";
        let mut values = Map::new();
        for facing in ["north", "south", "west", "east"] {
            let (floor, ceiling, wall) = if gauge {
                // AllShapes.FACTORY_PANEL_FALLBACK.
                let wall = match facing {
                    "north" => [0., 0., 14. / 16., 1., 1., 1.],
                    "south" => [0., 0., 0., 1., 1., 2. / 16.],
                    "west" => [14. / 16., 0., 0., 1., 1., 1.],
                    _ => [0., 0., 0., 2. / 16., 1., 1.],
                };
                (
                    [0., 0., 0., 1., 2. / 16., 1.],
                    [0., 14. / 16., 0., 1., 1., 1.],
                    wall,
                )
            } else {
                // AllShapes.STOCK_LINK: a 5-pixel-deep cap on the face it hangs on.
                let wall = match facing {
                    "north" => [1. / 16., 1. / 16., 11. / 16., 15. / 16., 15. / 16., 1.],
                    "south" => [1. / 16., 1. / 16., 0., 15. / 16., 15. / 16., 5. / 16.],
                    "west" => [11. / 16., 1. / 16., 1. / 16., 1., 15. / 16., 15. / 16.],
                    _ => [0., 1. / 16., 1. / 16., 5. / 16., 15. / 16., 15. / 16.],
                };
                (
                    [1. / 16., 0., 1. / 16., 15. / 16., 5. / 16., 15. / 16.],
                    [1. / 16., 11. / 16., 1. / 16., 15. / 16., 1., 15. / 16.],
                    wall,
                )
            };
            values.insert(format!("floor,{facing}"), json!([floor]));
            values.insert(format!("ceiling,{facing}"), json!([ceiling]));
            values.insert(format!("wall,{facing}"), json!([wall]));
        }
        let shapes = Some(json!({ "properties": ["face", "facing"], "values": values }));
        return Some(declared(
            "minecraft:grindstone",
            if n == "stock_link" {
                "minecraft:netherite_block"
            } else {
                "minecraft:copper_block"
            },
            true,
            shapes,
            own(&[
                ("face", &["floor", "wall", "ceiling"]),
                ("facing", horizontal),
                ("powered", bools),
                ("waterlogged", bools),
            ]),
            true,
        ));
    }
    // StockTickerBlock (HorizontalDirectionalBlock, `softMetal`, glass sounds):
    // AllShapes.STOCK_TICKER whatever its facing.
    if n == "stock_ticker" {
        return Some(declared(
            "minecraft:heavy_core",
            "minecraft:glass",
            true,
            Some(by_property(
                "facing",
                horizontal,
                &[[1., 0., 1., 15., 4., 15.], [2., 0., 2., 14., 16., 14.]],
            )),
            own(&[("facing", horizontal)]),
            true,
        ));
    }
    // LecternControllerBlock (LecternBlock, `initialProperties(LECTERN)`, no item: a lectern
    // holding a linked controller): the lectern's states (`has_book` true by default), its base
    // and post (`LecternBlock.SHAPE_COMMON`) and a block for its sloped top; the glue answers its
    // clicks and comparators.
    if n == "lectern_controller" {
        return Some(declared(
            "minecraft:heavy_core",
            "minecraft:lectern",
            false,
            Some(by_property(
                "facing",
                horizontal,
                &[
                    [0., 0., 0., 16., 2., 16.],
                    [4., 2., 4., 12., 14., 12.],
                    [0., 12., 0., 16., 15., 16.],
                ],
            )),
            own(&[
                ("facing", horizontal),
                ("has_book", &["true", "false"]),
                ("powered", bools),
            ]),
            false,
        ));
    }
    // RedstoneRequesterBlock (`SharedProperties::stone`, netherite's sounds): `powered` and its
    // horizontal `axis`, a full block.
    if n == "redstone_requester" {
        return Some(declared(
            "minecraft:iron_block",
            "minecraft:netherite_block",
            true,
            Some(by_property(
                "axis",
                &["x", "z"],
                &[[0., 0., 0., 16., 16., 16.]],
            )),
            own(&[("axis", &["x", "z"]), ("powered", bools)]),
            true,
        ));
    }
    // FrogportBlock (`SharedProperties::softMetal`, netherite's sounds): no properties of its
    // own (it is not waterloggable). The barrel's template, as the postbox's: its menu is a
    // `ModContainer` the game opens itself, as the toolbox's and the schematic cannon's; the
    // barrel's `facing` and `open` are never read. AllShapes.PACKAGE_PORT, as a fixed shape. Its
    // packages, filter and chain are the native mod's.
    if n == "package_frogport" {
        return Some(declared(
            "minecraft:barrel",
            "minecraft:netherite_block",
            true,
            Some(fixed(&[
                [0., 0., 0., 16., 4., 16.],
                [2., 2., 2., 14., 14., 14.],
            ])),
            own(&[]),
            true,
        ));
    }
    // ChainConveyorBlock (KineticBlock, `SharedProperties::stone`): no properties of its own;
    // its collision is a full block (the wider CHAIN_CONVEYOR_INTERACTION reaches past the
    // block, which a declared shape cannot). Its kinetic part and chains are the native mod's.
    if n == "chain_conveyor" {
        return Some(declared(
            "minecraft:heavy_core",
            "minecraft:stone",
            true,
            Some(by_property(
                "waterlogged",
                bools,
                &[[0., 0., 0., 16., 16., 16.]],
            )),
            own(&[("waterlogged", bools)]),
            true,
        ));
    }
    // PostboxBlock (`SharedProperties::wooden`): facing, `open` (its menu is open), waterlogged;
    // AllShapes.POSTBOX (the same box turned any way). The barrel's template, as the frogport's:
    // its menu is opened by the game, which sets the barrel's `open` as players open and close it,
    // and its `facing` and `open` are the template's own, with only waterlogging declared here.
    if dyed(n, "postbox").is_some() {
        return Some(declared(
            "minecraft:barrel",
            "minecraft:stripped_spruce_wood",
            false,
            Some(by_horizontal(&[[2., 0., 0., 14., 14., 16.]])),
            own(&[
                ("facing", horizontal),
                ("open", bools),
                ("waterlogged", bools),
            ]),
            true,
        ));
    }
    // ControlsBlock (`SharedProperties::softMetal`, netherite sounds, pickaxe): facing (toward
    // whoever placed it), `open` (on a moving contraption), `virtual`, waterlogged; AllShapes
    // .CONTROLS. A train assembled with it is driven by `/create_debug drive` (riding is gap 3).
    if n == "controls" {
        return Some(declared(
            "minecraft:heavy_core",
            "minecraft:netherite_block",
            true,
            Some(by_horizontal(&[
                [0., 0., 6., 16., 16., 16.],
                [0., 0., 4., 16., 2., 16.],
            ])),
            own(&[
                ("facing", horizontal),
                ("open", bools),
                ("virtual", bools),
                ("waterlogged", bools),
            ]),
            true,
        ));
    }
    // ContraptionControlsBlock (a ControlsBlock, `SharedProperties::stone`): the controls'
    // states; AllShapes.CONTRAPTION_CONTROLS. Its filter, `Disabled` and `Powered` are the
    // glue's; on a moving contraption it drives `ContraptionControlsMovingInteraction`.
    if n == "contraption_controls" {
        return Some(declared(
            "minecraft:heavy_core",
            "minecraft:stone",
            true,
            Some(by_horizontal(&[
                [0., 0., 6., 2., 16., 16.],
                [14., 0., 6., 16., 16., 16.],
                [0., 0., 14., 16., 16., 16.],
                [0., 0., 6., 16., 12., 16.],
                [0., 0., 4., 16., 2., 16.],
            ])),
            own(&[
                ("facing", horizontal),
                ("open", bools),
                ("virtual", bools),
                ("waterlogged", bools),
            ]),
            true,
        ));
    }
    // PortableStorageInterfaceBlock (WrenchableDirectionalBlock, `any()` facing down): the item
    // one `SharedProperties::stone`, the fluid one `copperMetal`; AllShapes
    // .PORTABLE_STORAGE_INTERFACE to its facing. Its transfer timer is the glue's.
    if n == "portable_storage_interface" || n == "portable_fluid_interface" {
        let fluid = n == "portable_fluid_interface";
        return Some(declared(
            if fluid {
                "minecraft:copper_block"
            } else {
                "minecraft:andesite"
            },
            if fluid {
                "minecraft:copper_block"
            } else {
                "minecraft:stone"
            },
            true,
            Some(by_facing(&[[0., 0., 0., 16., 14., 16.]])),
            own(&[("facing", &["down", "up", "north", "south", "west", "east"])]),
            true,
        ));
    }
    // RollerBlock (AttachedActorBlock, `SharedProperties::stone`, a full block's shape):
    // horizontal facing and waterlogging; its paving is a contraption actor's.
    if n == "mechanical_roller" {
        return Some(declared(
            "minecraft:andesite",
            "minecraft:stone",
            true,
            None,
            own(&[("facing", horizontal), ("waterlogged", bools)]),
            true,
        ));
    }
    // TrackObserverBlock (`SharedProperties::softMetal`, netherite sounds, a full block): only
    // `powered`, set by the glue while a train passes its track point; its signal is the glue's.
    if n == "track_observer" {
        return Some(declared(
            "minecraft:gold_block",
            "minecraft:netherite_block",
            true,
            None,
            own(&[("powered", bools)]),
            true,
        ));
    }
    // TrainTrapdoorBlock (TrapDoorBlock, `SharedProperties::softMetal`, Create's train and glass
    // `BlockSetType`s: iron trapdoor sounds): vanilla's trapdoor states and redstone from the
    // iron trapdoor's template; a click opens it as Create's `useWithoutItem` does (the glue).
    if n == "train_trapdoor" || n == "framed_glass_trapdoor" {
        return Some(Decision::Declared {
            template: "minecraft:iron_trapdoor",
            sounds: Some(if n == "train_trapdoor" {
                "minecraft:netherite_block"
            } else {
                "minecraft:glass"
            }),
            requires_tool: Some(true),
            shapes: None,
            own: None,
            animated: false,
            item: true,
        });
    }
    // FakeTrackBlock (no initial properties: stone's sounds, strength 0): air to players (no
    // shape, invisible, replaceable) with waterlogging; no item. The glue lays it along curves.
    if n == "fake_track" {
        return Some(Decision::Declared {
            template: "minecraft:structure_void",
            sounds: Some("minecraft:stone"),
            requires_tool: None,
            shapes: Some(
                json!({ "property": "waterlogged", "values": { "false": [], "true": [] } }),
            ),
            own: Some(own(&[("waterlogged", bools)])),
            animated: false,
            item: false,
        });
    }
    // CartAssemblerBlock (BaseRailBlock, `isStraight`, `SharedProperties::stone` (andesite),
    // `noOcclusion`): its `shape` (EAST_WEST or NORTH_SOUTH), `powered`, `rail_type`
    // (CartAssembleRailType, POWERED_RAIL by default: listed first), `backwards` and
    // waterlogging. The powered rail's template: a rail to minecarts (`properties.rail`), with
    // its survival, no collision and a rail's outline (AllShapes.CART_ASSEMBLER's outline and
    // player collision would block carts too: a content shape is every entity's); its item
    // replaces a rail (`CartAssemblerBlockItem`), its power and carts are the glue's.
    if n == "cart_assembler" {
        return Some(declared(
            "minecraft:powered_rail",
            "minecraft:andesite",
            true,
            None,
            own(&[
                ("backwards", bools),
                ("powered", bools),
                (
                    "rail_type",
                    &[
                        "powered_rail",
                        "regular",
                        "detector_rail",
                        "activator_rail",
                        "controller_rail",
                    ],
                ),
                ("shape", &["east_west", "north_south"]),
                ("waterlogged", bools),
            ]),
            true,
        ));
    }
    // ControllerRailBlock (BaseRailBlock, `initialProperties(POWERED_RAIL)`): straight rail
    // shapes, `power`, `backwards`, waterlogging. The powered rail's template: a rail to
    // minecarts (`properties.rail`, along `shape`), its shapes (2 px flat, half a block on a
    // slope, no collision) and survival; its placement and power are the glue's.
    if n == "controller_rail" {
        let shapes: &[&str] = &[
            "north_south",
            "east_west",
            "ascending_east",
            "ascending_west",
            "ascending_north",
            "ascending_south",
        ];
        let powers: Vec<String> = (0..16).map(|i| i.to_string()).collect();
        let powers: Vec<&str> = powers.iter().map(String::as_str).collect();
        return Some(declared(
            "minecraft:powered_rail",
            "minecraft:iron_block",
            false,
            None,
            own(&[
                ("backwards", bools),
                ("power", &powers),
                ("shape", shapes),
                ("waterlogged", bools),
            ]),
            true,
        ));
    }
    // NixieTubeBlock (DoubleFaceAttachedBlock, `SharedProperties::softMetal`, light 5): its face
    // (`double_face`, floor by default), facing and waterlogging. Only the orange one
    // (`nixie_tube`) has an item. Its shape is NIXIE_TUBE / NIXIE_TUBE_CEILING along the axis
    // clockwise of its facing on the floor and ceiling, and NIXIE_TUBE_WALL turned to its facing.
    if n == "nixie_tube" || dyed(n, "nixie_tube").is_some() {
        let floor_x = &[[5., 0., 9., 11., 12., 15.], [5., 0., 1., 11., 12., 7.]][..];
        let floor_z = &[[9., 0., 5., 15., 12., 11.], [1., 0., 5., 7., 12., 11.]][..];
        let ceiling_x = &[[5., 4., 9., 11., 16., 15.], [5., 4., 1., 11., 16., 7.]][..];
        let ceiling_z = &[[9., 4., 5., 15., 16., 11.], [1., 4., 5., 7., 16., 11.]][..];
        let wall_north = &[[5., 9., 4., 11., 15., 16.], [5., 1., 4., 11., 7., 16.]][..];
        let wall_south = &[[5., 9., 0., 11., 15., 12.], [5., 1., 0., 11., 7., 12.]][..];
        let wall_east = &[[0., 9., 5., 12., 15., 11.], [0., 1., 5., 12., 7., 11.]][..];
        let wall_west = &[[4., 9., 5., 16., 15., 11.], [4., 1., 5., 16., 7., 11.]][..];
        let mut values = Vec::new();
        for (facing, floor, ceiling) in [
            ("north", floor_x, ceiling_x),
            ("south", floor_x, ceiling_x),
            ("east", floor_z, ceiling_z),
            ("west", floor_z, ceiling_z),
        ] {
            values.push((format!("floor,{facing}"), floor));
            values.push((format!("ceiling,{facing}"), ceiling));
        }
        for (facing, wall) in [
            ("north", wall_north),
            ("south", wall_south),
            ("east", wall_east),
            ("west", wall_west),
        ] {
            values.push((format!("wall,{facing}"), wall));
            values.push((format!("wall_reversed,{facing}"), wall));
        }
        let values: Map<_, _> = values
            .into_iter()
            .map(|(key, boxes): (String, &[Px])| (key, px(boxes)))
            .collect();
        return Some(declared(
            "minecraft:heavy_core",
            "minecraft:gold_block",
            true,
            Some(json!({
                "properties": ["double_face", "facing"],
                "values": values
            })),
            own(&[
                (
                    "double_face",
                    &["floor", "wall", "wall_reversed", "ceiling"],
                ),
                ("facing", horizontal),
                ("waterlogged", bools),
            ]),
            n == "nixie_tube",
        ));
    }
    let facing: &[&str] = &["down", "up", "north", "south", "west", "east"];
    // GirderBlock (`SharedProperties::softMetal`, netherite's sounds): `axis` (y by default),
    // `bottom`, `top`, `x`, `z` set by the glue as Create's `updateState`. GirderBlock.getShape:
    // AllShapes.GIRDER_CROSS, GIRDER_BEAM along x or z, or EIGHT_VOXEL_POLE.
    if n == "metal_girder" {
        let beam_x = [0., 2., 4., 16., 14., 12.];
        let beam_z = [4., 2., 0., 12., 14., 16.];
        return Some(declared(
            "minecraft:iron_chain",
            "minecraft:netherite_block",
            true,
            Some(json!({ "properties": ["x", "z"], "values": {
                "true,true": px(&[beam_x, beam_z, [3., 0., 3., 13., 16., 13.]]),
                "true,false": px(&[beam_x]),
                "false,true": px(&[beam_z]),
                "false,false": px(&[[4., 0., 4., 12., 16., 12.]]) } })),
            own(&[
                ("axis", &["y", "x", "z"]),
                ("bottom", bools),
                ("top", bools),
                ("waterlogged", bools),
                ("x", bools),
                ("z", bools),
            ]),
            true,
        ));
    }
    // BracketBlock (WrenchableDirectionalBlock): never placed on its own (`BracketBlockItem`
    // puts it on a shaft, cog or pipe); its states are the bracket models the glue draws.
    if n == "metal_bracket" || n == "wooden_bracket" {
        let metal = n == "metal_bracket";
        return Some(declared(
            "minecraft:heavy_core",
            if metal {
                "minecraft:netherite_block"
            } else {
                "minecraft:scaffolding"
            },
            metal,
            None,
            own(&[
                ("axis_along_first", bools),
                ("facing", facing),
                ("type", &["pipe", "cog", "shaft"]),
            ]),
            true,
        ));
    }
    // RadialChassisBlock (AbstractChassisBlock: a pillar, `SharedProperties::wooden`): its axis
    // (y by default) and four glued sides.
    if n == "radial_chassis" {
        return Some(declared(
            "minecraft:stripped_spruce_wood",
            "minecraft:stripped_spruce_wood",
            false,
            None,
            own(&[
                ("axis", &["y", "x", "z"]),
                ("sticky_east", bools),
                ("sticky_north", bools),
                ("sticky_south", bools),
                ("sticky_west", bools),
            ]),
            true,
        ));
    }
    // CreativeCrateBlock (CrateBlock: WrenchableDirectionalBlock, `SharedProperties::stone`):
    // AllShapes.CRATE_BLOCK_SHAPE whatever its facing; its supply is the glue's.
    if n == "creative_crate" {
        return Some(declared(
            "minecraft:andesite",
            "minecraft:stone",
            true,
            Some(by_property(
                "facing",
                facing,
                &[[1., 0., 1., 15., 14., 15.]],
            )),
            own(&[("facing", facing)]),
            true,
        ));
    }
    // PlacardBlock (FaceAttachedHorizontalDirectionalBlock, `SharedProperties::copperMetal`):
    // the lever's template gives its placement, survival and signal (15 while `powered`, strong
    // into the block it hangs on: Create's `getSignal` / `getDirectSignal`); AllShapes.PLACARD,
    // which is solid. FLOOR, NORTH by default.
    if n == "placard" {
        return Some(declared(
            "minecraft:lever",
            "minecraft:copper_block",
            true,
            Some(by_face(
                [2., 0., 2., 14., 3., 14.],
                [2., 13., 2., 14., 16., 14.],
                [2., 2., 13., 14., 14., 16.],
            )),
            own(&[
                ("face", &["floor", "wall", "ceiling"]),
                ("facing", horizontal),
                ("powered", bools),
                ("waterlogged", bools),
            ]),
            true,
        ));
    }
    // ClipboardBlock (FaceAttachedHorizontalDirectionalBlock, `SharedProperties::wooden`): the
    // lever's placement and survival; `written` from the item's pages. AllShapes.CLIPBOARD_FLOOR,
    // CLIPBOARD_CEILING and CLIPBOARD_WALL, which are solid.
    if n == "clipboard" {
        return Some(declared(
            "minecraft:lever",
            "minecraft:stripped_spruce_wood",
            false,
            Some(by_face(
                [3., 0., 1., 13., 1., 15.],
                [3., 15., 1., 13., 16., 15.],
                [3., 1., 15., 13., 15., 16.],
            )),
            own(&[
                ("face", &["floor", "wall", "ceiling"]),
                ("facing", horizontal),
                ("waterlogged", bools),
                ("written", bools),
            ]),
            true,
        ));
    }
    // NozzleBlock (WrenchableDirectionalBlock: FACING alone, no default of its own, so `down`
    // first), stone's properties: on the clicked face of an encased fan's front (the glue's
    // placement and survival); AllShapes.NOZZLE to its facing (its base, and the rim at the top
    // with `erase(3, 13, 3, 13, 15, 13)` as four boxes).
    if n == "nozzle" {
        return Some(declared(
            "minecraft:heavy_core",
            "minecraft:stone",
            true,
            Some(by_facing(&[
                [2., 0., 2., 14., 13., 14.],
                [1., 13., 1., 15., 15., 3.],
                [1., 13., 13., 15., 15., 15.],
                [1., 13., 3., 3., 15., 13.],
                [13., 13., 3., 15., 15., 13.],
            ])),
            own(&[("facing", &["down", "up", "north", "south", "west", "east"])]),
            true,
        ));
    }
    // DeskBellBlock (WrenchableDirectionalBlock, UP by default): AllShapes.DESK_BELL to its
    // facing; its signal is the glue's.
    if n == "desk_bell" {
        return Some(declared(
            "minecraft:heavy_core",
            "minecraft:stone",
            false,
            Some(by_facing(&[
                [3., 0., 3., 13., 3., 13.],
                [4., 0., 4., 12., 9., 12.],
            ])),
            own(&[
                ("facing", &["up", "down", "north", "south", "west", "east"]),
                ("powered", bools),
                ("waterlogged", bools),
            ]),
            true,
        ));
    }
    // HauntedBellBlock and PeculiarBellBlock (AbstractBellBlock extends vanilla's BellBlock,
    // `BuilderTransformers.bell`: soft metal, anvil sounds): the bell's template (ringing on a
    // hit or a rising signal, its block entity), with the bell's own properties.
    if n == "haunted_bell" || n == "peculiar_bell" {
        return Some(declared(
            "minecraft:bell",
            "minecraft:anvil",
            true,
            None,
            own(&[
                (
                    "attachment",
                    &["floor", "ceiling", "single_wall", "double_wall"],
                ),
                ("facing", horizontal),
                ("powered", bools),
            ]),
            true,
        ));
    }
    // TableClothBlock (`BuilderTransformers.tableCloth`): `entity` (a shop's block entity, false
    // by default); the carpet's template is its collision (TABLE_CLOTH_OCCLUSION). Dyed ones are
    // wool, the andesite one stone, brass and copper metal.
    if n.ends_with("_table_cloth") {
        let (sounds, tool) = match n {
            "andesite_table_cloth" => ("minecraft:andesite", true),
            "brass_table_cloth" => ("minecraft:gold_block", true),
            "copper_table_cloth" => ("minecraft:copper_block", true),
            _ => ("minecraft:white_wool", false),
        };
        return Some(declared(
            "minecraft:white_carpet",
            sounds,
            tool,
            None,
            own(&[("entity", bools)]),
            true,
        ));
    }
    // CardboardBlock (`initialProperties(MUSHROOM_STEM)`, chiseled bookshelf sounds): its
    // horizontal axis, from the player's facing (the glue).
    if n == "cardboard_block" || n == "bound_cardboard_block" {
        return Some(declared(
            "minecraft:oak_planks",
            "minecraft:chiseled_bookshelf",
            false,
            None,
            own(&[("axis", &["x", "z"])]),
            true,
        ));
    }
    // ItemHatchBlock (HorizontalDirectionalBlock, `SharedProperties::softMetal`, netherite's
    // sounds): `facing` toward the inventory, `open` for 10 ticks after a deposit;
    // AllShapes.ITEM_HATCH against that inventory.
    if n == "item_hatch" {
        return Some(declared(
            "minecraft:heavy_core",
            "minecraft:netherite_block",
            true,
            Some(by_horizontal(&[
                [1., 0., 0., 15., 16., 2.],
                [2., 2., 0., 14., 13., 3.8],
                [2., 4., 0., 14., 11., 5.8],
                [2., 6., 0., 14., 9., 7.8],
            ])),
            own(&[("facing", horizontal), ("open", bools)]),
            true,
        ));
    }
    None
}

/// Create's copycats (`content/decoration/copycat`, `BuilderTransformers.copycat`:
/// `SharedProperties::softMetal`, gold's sounds and tool): the panel (`CopycatPanelBlock`: facing,
/// up by default, waterlogged; AllShapes.CASING_3PX) and the step (`CopycatStepBlock`: half,
/// facing, south by default, waterlogged; AllShapes.STEP_BOTTOM / STEP_TOP) on the heavy core's
/// template, drawn by their block entity as their material cut to their shape (`render_shape`
/// `entityblock_animated`: no model of their own in the chunk mesh); the
/// copycat base (the material shown without one) and the copycat bars (`WrenchableDirectionalBlock`,
/// the model a panel of bars shows), neither with an item.
fn copycats(b: &CreateBlock) -> Option<Decision> {
    use crate::shapes::*;
    let bools = ["false", "true"];
    let own = |props: &[(&str, &[&str])]| -> Value {
        let mut m = Map::new();
        for (k, v) in props {
            m.insert((*k).into(), json!(v));
        }
        Value::Object(m)
    };
    let declared = |template, shapes, own, item| Decision::Declared {
        template,
        sounds: Some("minecraft:gold_block"),
        requires_tool: Some(true),
        shapes,
        own,
        animated: false,
        item,
    };
    Some(match b.name.as_str() {
        "copycat_panel" => declared(
            "minecraft:heavy_core",
            Some(by_facing(&[[0., 0., 0., 16., 3., 16.]])),
            Some(own(&[
                ("facing", &["up", "down", "north", "south", "west", "east"]),
                ("waterlogged", &bools),
            ])),
            true,
        ),
        // CopycatStepBlock.getShape: AllShapes.STEP_BOTTOM / STEP_TOP (the half of the block
        // toward `facing`, south's at z 8..16), by its facing and its half.
        "copycat_step" => declared(
            "minecraft:heavy_core",
            Some({
                let mut values = serde_json::Map::new();
                for (facing, [x0, z0, x1, z1]) in [
                    ("south", [0., 8., 16., 16.]),
                    ("north", [0., 0., 16., 8.]),
                    ("east", [8., 0., 16., 16.]),
                    ("west", [0., 0., 8., 16.]),
                ] {
                    for (half, [y0, y1]) in [("bottom", [0., 8.]), ("top", [8., 16.])] {
                        values.insert(
                            format!("{facing},{half}"),
                            json!([[x0 / 16., y0 / 16., z0 / 16., x1 / 16., y1 / 16., z1 / 16.]]),
                        );
                    }
                }
                json!({ "properties": ["facing", "half"], "values": values })
            }),
            Some(own(&[
                ("facing", &["south", "north", "west", "east"]),
                ("half", &["bottom", "top"]),
                ("waterlogged", &bools),
            ])),
            true,
        ),
        "copycat_base" => declared("minecraft:gold_block", None, None, false),
        // No `initialProperties`: a plain block's (stone's sounds, no tool).
        "copycat_bars" => Decision::Declared {
            template: "minecraft:stone",
            sounds: Some("minecraft:stone"),
            requires_tool: Some(false),
            shapes: None,
            own: Some(own(&[(
                "facing",
                &["down", "up", "north", "south", "west", "east"],
            )])),
            animated: false,
            item: false,
        },
        _ => return None,
    })
}

/// Fluid blocks with state of their own (`AllBlocks`: all `SharedProperties
/// ::copperMetal`, copper's sounds, pickaxe): valves, smart, glass and encased pipes, the hose
/// pulley, the creative fluid tank, steam whistles and their extensions. Their behaviour is the
/// glue's; Create's shapes selected by their state properties.
fn fluid_blocks(b: &CreateBlock) -> Option<Decision> {
    use crate::shapes::*;
    let own = |props: &[(&str, &[&str])]| -> Value {
        let mut m = Map::new();
        for (k, v) in props {
            m.insert((*k).into(), json!(v));
        }
        Value::Object(m)
    };
    let bools: &[&str] = &["false", "true"];
    let facing: &[&str] = &["down", "up", "north", "south", "west", "east"];
    let horizontal: &[&str] = &["north", "south", "west", "east"];
    let sizes: &[&str] = &["medium", "small", "large"];
    let declared = |template: &'static str, shapes: Option<Value>, own: Value, item: bool| {
        Decision::Declared {
            template,
            sounds: Some("minecraft:copper_block"),
            requires_tool: Some(true),
            shapes,
            own: Some(own),
            animated: false,
            item,
        }
    };
    Some(match b.name.as_str() {
        // FluidValveBlock (DirectionalAxisKineticBlock, waterlogged): AllShapes.FLUID_VALVE's
        // middle (its pole runs along the pipe axis, which `facing` and `axis_along_first` set
        // together, FluidValveBlock.getPipeAxis). Not a full block: heavy core's template.
        "fluid_valve" => declared(
            "minecraft:heavy_core",
            Some({
                let axis = by_axis(&[[3., 0., 3., 13., 16., 13.], [2., 2., 2., 14., 14., 14.]]);
                let mut values = Map::new();
                for direction in facing {
                    for along_first in bools {
                        let pipe = match (*direction, *along_first) {
                            ("east" | "west", "false") | ("north" | "south", "true") => "y",
                            ("up" | "down", "false") | ("north" | "south", "false") => "x",
                            _ => "z",
                        };
                        values.insert(
                            format!("{direction},{along_first}"),
                            axis["values"][pipe].clone(),
                        );
                    }
                }
                json!({ "properties": ["facing", "axis_along_first"], "values": values })
            }),
            own(&[
                ("axis_along_first", bools),
                ("enabled", bools),
                ("facing", facing),
                ("waterlogged", bools),
            ]),
            true,
        ),
        // SmartFluidPipeBlock (FaceAttachedHorizontalDirectionalBlock, waterlogged): the middle
        // of AllShapes.SMART_FLUID_PIPE_* (floor first, north).
        "smart_fluid_pipe" => declared(
            "minecraft:heavy_core",
            Some(by_property(
                "face",
                &["floor", "wall", "ceiling"],
                &[[3., 3., 3., 13., 13., 13.]],
            )),
            own(&[
                ("face", &["floor", "wall", "ceiling"]),
                ("facing", horizontal),
                ("waterlogged", bools),
            ]),
            true,
        ),
        // GlassFluidPipeBlock (AxisPipeBlock: a RotatedPillarBlock, y by default; `alt`,
        // waterlogged; `noOcclusion`): AllShapes.EIGHT_VOXEL_POLE. No item: a wrench makes it
        // from a pipe.
        "glass_fluid_pipe" => declared(
            "minecraft:heavy_core",
            Some(by_axis(&[[4., 0., 4., 12., 16., 12.]])),
            own(&[
                ("alt", bools),
                ("axis", &["y", "x", "z"]),
                ("waterlogged", bools),
            ]),
            false,
        ),
        // EncasedPipeBlock: a copper casing (a full block) open on the sides its pipe had. No
        // item: copper casing on a pipe makes it.
        "encased_fluid_pipe" => declared(
            "minecraft:copper_block",
            None,
            own(&[
                ("down", bools),
                ("east", bools),
                ("north", bools),
                ("south", bools),
                ("up", bools),
                ("west", bools),
            ]),
            false,
        ),
        // HosePulleyBlock (HorizontalKineticBlock, `noOcclusion`): a full block of glass's
        // template (nothing hidden behind it).
        "hose_pulley" => declared(
            "minecraft:glass",
            None,
            own(&[("facing", horizontal)]),
            true,
        ),
        // FluidTankBlock.creative: the fluid tank's states and template.
        "creative_fluid_tank" => declared(
            "minecraft:glass",
            None,
            own(&[
                ("bottom", &["true", "false"]),
                (
                    "shape",
                    &[
                        "window",
                        "plain",
                        "window_nw",
                        "window_sw",
                        "window_ne",
                        "window_se",
                    ],
                ),
                ("top", &["true", "false"]),
            ]),
            true,
        ),
        // WhistleBlock: HORIZONTAL_FACING, `powered`, `size` (medium by default), `wall`;
        // AllShapes.WHISTLE_*_FLOOR by size (a wall whistle's base turns with its facing too).
        "steam_whistle" => {
            let floor =
                |pole: Px| vec![pole, [1., 0., 1., 15., 3., 15.], [5., 0., 5., 11., 8., 11.]];
            let px = |boxes: Vec<Px>| -> Value {
                json!(
                    boxes
                        .iter()
                        .map(|b| b.map(|v| v / 16.0))
                        .collect::<Vec<_>>()
                )
            };
            declared(
                "minecraft:heavy_core",
                Some(json!({ "property": "size", "values": {
                    "small": px(floor([4., 3., 4., 12., 16., 12.])),
                    "medium": px(floor([3., 3., 3., 13., 16., 13.])),
                    "large": px(floor([2., 3., 2., 14., 16., 14.])) } })),
                own(&[
                    ("facing", horizontal),
                    ("powered", bools),
                    ("size", sizes),
                    ("wall", bools),
                ]),
                true,
            )
        }
        // WhistleExtenderBlock: `shape` (single by default) and `size`; AllShapes
        // .WHISTLE_EXTENDER_MEDIUM_* by shape. No item: a whistle used on its whistle adds it.
        "steam_whistle_extension" => declared(
            "minecraft:heavy_core",
            Some(json!({ "property": "shape", "values": {
                "single": [[3. / 16., 0., 3. / 16., 13. / 16., 10. / 16., 13. / 16.]],
                "double": [[3. / 16., 0., 3. / 16., 13. / 16., 18. / 16., 13. / 16.]],
                "double_connected": [[3. / 16., 0., 3. / 16., 13. / 16., 1., 13. / 16.]] } })),
            own(&[
                ("shape", &["single", "double", "double_connected"]),
                ("size", sizes),
            ]),
            false,
        ),
        _ => return None,
    })
}

/// AllShapes.BASIN_COLLISION_SHAPE: shape(0, 2, 0, 16, 13, 16) less (2, 5, 2, 14, 16, 14), and
/// the foot (2, 0, 2, 14, 2, 14).
const BASIN: [[f64; 6]; 6] = [
    [0., 2., 0., 16., 5., 16.],
    [0., 5., 0., 2., 13., 16.],
    [14., 5., 0., 16., 13., 16.],
    [2., 5., 0., 14., 13., 2.],
    [2., 5., 14., 14., 13., 16.],
    [2., 0., 2., 14., 2., 14.],
];

/// `BlazeBurnerBlock.HEAT_LEVEL` (`blaze`), in order.
pub const HEATS: &[&str] = &["none", "smouldering", "fading", "kindled", "seething"];

/// AllFluids' fluids as Horizon fluid declarations (`data/<id>/sunrise/fluid/`). Honey and
/// chocolate are in the world (`levelDecreasePerBlock(2)`, `tickRate(25)`, `slopeFindDistance(3)`,
/// with their buckets), drawn with Create's still texture, untinted
/// (`SolidRenderedPlaceableFluidType.getTintColor`). Builder's tea and the potion are
/// `virtualFluid`s (`VirtualFluid`: no bucket, no block, amount 0) and so tank-only, with no
/// `world`; a potion's tint is its contents' (`PotionFluidType.getTintColor`), drawn by the glue.
/// Create's flowing texture is the client's fluid model (`register_fluid_models`); its lava
/// interactions (`registerFluidInteractions`: obsidian from a source, limestone or scoria from
/// flowing lava) have no declaration here.
pub fn fluid_declarations() -> [(&'static str, Value); 4] {
    let look = |name: &str| {
        json!({
            "sprite": format!("create:fluid/{name}_still"),
            "tint": 0xFFFF_FFFF_u32,
        })
    };
    let world = |name: &str| {
        let mut fluid = look(name);
        fluid["world"] = json!({
            "tick_delay": 25,
            "drop_off": 2,
            "slope_find_distance": 3,
            "bucket": true
        });
        fluid
    };
    [
        ("honey", world("honey")),
        ("chocolate", world("chocolate")),
        ("tea", look("tea")),
        ("potion", look("potion")),
    ]
}

/// A model of our own that only names the sprites the blaze burner's flame scrolls over it
/// (`AllSpriteShifts.BURNER_FLAME`, `SUPER_BURNER_FLAME`): Horizon stitches only the textures a
/// model uses, so the glue asks for it as a standalone model and never draws it.
pub fn flame_scroll_model() -> Value {
    let element = |texture: &str| json!({ "from": [0, 0, 0], "to": [1, 1, 1], "faces": { "up": { "uv": [0, 0, 16, 16], "texture": texture } } });
    json!({
        "textures": {
            "normal": "create:block/blaze_burner_flame_scroll",
            "superheated": "create:block/blaze_burner_flame_superheated_scroll",
            "particle": "create:block/blaze_burner_flame_scroll"
        },
        "elements": [element("#normal"), element("#superheated")]
    })
}

/// The sliding doors whose block entity draws them while they are not `visible`.
const SLIDING_DOORS: [&str; 5] = [
    "andesite_door",
    "brass_door",
    "copper_door",
    "train_door",
    "framed_glass_door",
];

/// The sliding doors' blockstates, as `BuilderTransformers.slidingDoor` declares them (`doorBlock`
/// with the door's `block_bottom` model for every lower half and `block_top` for every upper one,
/// turned as vanilla turns a door: by its facing, and a quarter more when open, toward its hinge),
/// without the states `SlidingDoorBlock.getRenderShape` hides (`visible=false`: its block entity
/// draws it sliding).
pub fn sliding_door_states() -> Vec<(&'static str, Value)> {
    SLIDING_DOORS
        .iter()
        .map(|name| (*name, door_cases(name)))
        .collect()
}

fn door_cases(name: &str) -> Value {
    let mut cases = Vec::new();
    for (facing, turn) in [("east", 0), ("south", 90), ("west", 180), ("north", 270)] {
        for (half, part) in [("lower", "bottom"), ("upper", "top")] {
            for (hinge, opening) in [("left", 90), ("right", 270)] {
                for open in [false, true] {
                    let y = (turn + if open { opening } else { 0 }) % 360;
                    let mut model = json!({ "model": format!("create:block/{name}/block_{part}") });
                    if y != 0 {
                        model["y"] = json!(y);
                    }
                    cases.push(json!({
                        "when": {
                            "facing": facing,
                            "half": half,
                            "hinge": hinge,
                            "open": open.to_string(),
                            "visible": "true",
                        },
                        "apply": model,
                    }));
                }
            }
        }
    }
    json!({ "multipart": cases })
}

/// The blaze burner's blockstate: Create's, the cage alone in every state. The blaze, its rods
/// and flame are drawn by the block entity (`BlazeBurnerRenderer`, the processing glue's client).
pub fn blaze_burner_states() -> Value {
    json!({ "multipart": [{ "apply": { "model": "create:block/blaze_burner/block" } }] })
}

/// Create's partial models (`AllPartialModels`) that turn as parts, as hidden blocks of the
/// content mod so Horizon bakes them like any block model: `(block, model, facing variants)`.
/// Nobody can hold or place them (no item, invisible).
/// The third value is the face the model points to as written (`shaft_half` points south, the
/// crank handle north).
pub const PARTIALS: [(&str, &str, &str); 214] = [
    // BlazeBurnerRenderer: the blaze's head by heat, its rods (`AllPartialModels.BLAZE_*`,
    // `BLAZE_BURNER_*RODS*`), unturned; the glue turns and lifts them.
    (
        "part_blaze_inert",
        "create:block/blaze_burner/blaze/inert",
        "up",
    ),
    (
        "part_blaze_idle",
        "create:block/blaze_burner/blaze/idle",
        "up",
    ),
    (
        "part_blaze_active",
        "create:block/blaze_burner/blaze/active",
        "up",
    ),
    (
        "part_blaze_super",
        "create:block/blaze_burner/blaze/super",
        "up",
    ),
    (
        "part_blaze_super_active",
        "create:block/blaze_burner/blaze/super_active",
        "up",
    ),
    (
        "part_blaze_rods_small",
        "create:block/blaze_burner/rods_small",
        "up",
    ),
    (
        "part_blaze_rods_large",
        "create:block/blaze_burner/rods_large",
        "up",
    ),
    (
        "part_blaze_super_rods_small",
        "create:block/blaze_burner/superheated_rods_small",
        "up",
    ),
    (
        "part_blaze_super_rods_large",
        "create:block/blaze_burner/superheated_rods_large",
        "up",
    ),
    (
        "part_blaze_goggles",
        "create:block/blaze_burner/goggles",
        "up",
    ),
    (
        "part_blaze_goggles_small",
        "create:block/blaze_burner/goggles_small",
        "up",
    ),
    // AllPartialModels.LOGISTICS_HAT: a stock keeper's hat, on a blaze burner beside a stock
    // ticker (`BlazeBurnerRenderer.renderShared`'s `drawHat`).
    ("part_logistics_hat", "create:entity/logistics_hat", "up"),
    // AllPartialModels.TRAIN_HAT: a conductor's, on a blaze burner that runs a moving train.
    ("part_train_hat", "create:entity/train_hat", "up"),
    ("part_shaft_half", "create:block/shaft_half", "south"),
    // AllPartialModels.FOLDING_DOORS: the folding doors' two leaves, drawn unturned (`north`)
    // and posed by the glue as SlidingDoorRenderer poses them.
    (
        "part_andesite_door_fold_left",
        "create:block/andesite_door/fold_left",
        "north",
    ),
    (
        "part_andesite_door_fold_right",
        "create:block/andesite_door/fold_right",
        "north",
    ),
    (
        "part_copper_door_fold_left",
        "create:block/copper_door/fold_left",
        "north",
    ),
    (
        "part_copper_door_fold_right",
        "create:block/copper_door/fold_right",
        "north",
    ),
    (
        "part_hand_crank_handle",
        "create:block/hand_crank/handle",
        "north",
    ),
    ("part_water_wheel", "create:block/water_wheel/wheel", "up"),
    ("part_millstone_cog", "create:block/millstone/inner", "up"),
    // CachedBuffers.partialFacing turns it by AngleHelper.horizontalAngle: 0° for south.
    (
        "part_press_head",
        "create:block/mechanical_press/head",
        "south",
    ),
    // BeltRenderer's segments and pulley, posed by the glue: only
    // their unturned `up` state is drawn.
    ("part_belt_start", "create:block/belt/start", "up"),
    ("part_belt_middle", "create:block/belt/middle", "up"),
    ("part_belt_end", "create:block/belt/end", "up"),
    (
        "part_belt_start_bottom",
        "create:block/belt/start_bottom",
        "up",
    ),
    (
        "part_belt_middle_bottom",
        "create:block/belt/middle_bottom",
        "up",
    ),
    ("part_belt_end_bottom", "create:block/belt/end_bottom", "up"),
    (
        "part_belt_diagonal_start",
        "create:block/belt/diagonal_start",
        "up",
    ),
    (
        "part_belt_diagonal_middle",
        "create:block/belt/diagonal_middle",
        "up",
    ),
    (
        "part_belt_diagonal_end",
        "create:block/belt/diagonal_end",
        "up",
    ),
    ("part_belt_pulley", "create:block/belt_pulley", "up"),
    // A fluid's still texture on a unit cube (our own models, `fluid_models`), posed and
    // tinted to a tank's level (`FluidTankRenderer`'s fluid box).
    (
        "part_bearing_top_wooden",
        "create:block/bearing/top_wooden",
        "up",
    ),
    ("part_bearing_top", "create:block/bearing/top", "up"),
    // CachedBuffers.partialFacing, as the shaft half.
    (
        "part_fan_propeller",
        "create:block/encased_fan/propeller",
        "south",
    ),
    // MechanicalMixerRenderer: a shaftless cog, the pole and the head, posed by the glue.
    (
        "part_cogwheel_shaftless",
        "create:block/cogwheel_shaftless",
        "up",
    ),
    // BracketedKineticBlockEntityVisual.LargeCogVisual and EncasedCogVisual: the large cog without
    // its shaft, and the shaft drawn apart at the shaft's angle (`getShaftAngleOffset`).
    (
        "part_large_cogwheel_shaftless",
        "create:block/large_cogwheel_shaftless",
        "up",
    ),
    ("part_cogwheel_shaft", "create:block/cogwheel_shaft", "up"),
    // HandCrankVisual: the crank's base (`HAND_CRANK_BASE`), turned to its facing.
    (
        "part_hand_crank_base",
        "create:block/hand_crank/block",
        "up",
    ),
    // SpeedControllerRenderer: the bracket over the controller under a large cog.
    (
        "part_speed_controller_bracket",
        "create:block/rotation_speed_controller/bracket",
        "up",
    ),
    (
        "part_mixer_pole",
        "create:block/mechanical_mixer/pole",
        "up",
    ),
    (
        "part_mixer_head",
        "create:block/mechanical_mixer/head",
        "up",
    ),
    // PumpRenderer: the cog, turned to the pump's facing (`partialFacing`, as the shaft half).
    ("part_pump_cog", "create:block/mechanical_pump/cog", "south"),
    // DrillRenderer: the head, `partialFacing` as the shaft half.
    (
        "part_drill_head",
        "create:block/mechanical_drill/head",
        "south",
    ),
    // SawRenderer's blade (turning, reversed or still), `partialFacing` as the shaft half.
    (
        "part_saw_blade_horizontal_active",
        "create:block/mechanical_saw/blade_horizontal_active",
        "south",
    ),
    (
        "part_saw_blade_horizontal_inactive",
        "create:block/mechanical_saw/blade_horizontal_inactive",
        "south",
    ),
    (
        "part_saw_blade_horizontal_reversed",
        "create:block/mechanical_saw/blade_horizontal_reversed",
        "south",
    ),
    (
        "part_saw_blade_vertical_active",
        "create:block/mechanical_saw/blade_vertical_active",
        "south",
    ),
    (
        "part_saw_blade_vertical_inactive",
        "create:block/mechanical_saw/blade_vertical_inactive",
        "south",
    ),
    (
        "part_saw_blade_vertical_reversed",
        "create:block/mechanical_saw/blade_vertical_reversed",
        "south",
    ),
    // MechanicalCrafterRenderer's lid, arrow and belt (`renderAndTransform`), posed by the glue
    // from their `up` state.
    (
        "part_crafter_lid",
        "create:block/mechanical_crafter/lid",
        "up",
    ),
    (
        "part_crafter_arrow",
        "create:block/mechanical_crafter/arrow",
        "up",
    ),
    (
        "part_crafter_belt",
        "create:block/mechanical_crafter/belt_animated",
        "up",
    ),
    (
        "part_crafter_belt_frame",
        "create:block/mechanical_crafter/belt",
        "up",
    ),
    // DeployerRenderer: the pole and the hand (pointing empty, holding an item, punching in
    // punch mode), turned by
    // `horizontalAngle` and 270/90° up and down, as the shaft half.
    ("part_deployer_pole", "create:block/deployer/pole", "south"),
    (
        "part_deployer_hand_pointing",
        "create:block/deployer/hand_pointing",
        "south",
    ),
    (
        "part_deployer_hand_holding",
        "create:block/deployer/hand_holding",
        "south",
    ),
    (
        "part_deployer_hand_punching",
        "create:block/deployer/hand_punching",
        "south",
    ),
    // GaugeRenderer: a head and a dial per shown face, `rotateBufferTowards` (0° for east);
    // the dial's needle turned about its pivot by the glue.
    (
        "part_gauge_head_speed",
        "create:block/gauge/speedometer/head",
        "east",
    ),
    (
        "part_gauge_head_stress",
        "create:block/gauge/stressometer/head",
        "east",
    ),
    ("part_gauge_dial", "create:block/gauge/dial", "east"),
    ("part_fluid_water", "create:block/part_fluid_water", "up"),
    ("part_fluid_lava", "create:block/part_fluid_lava", "up"),
    ("part_fluid_honey", "create:block/part_fluid_honey", "up"),
    (
        "part_fluid_chocolate",
        "create:block/part_fluid_chocolate",
        "up",
    ),
    ("part_fluid_milk", "create:block/part_fluid_milk", "up"),
    // A curved track's pieces (`TrackMaterial.TrackModelHolder`), placed by their own transforms
    // (`BezierConnection.SegmentAngles`): drawn as they are, from their south-facing state.
    ("part_track_tie", "create:block/track/tie", "south"),
    // StandardBogeyVisual's frames and wheels (OBJ models centred on the bogey's anchor, along
    // z), and SignalRenderer's indicator lights: posed by the glue from their `up` state.
    (
        "part_bogey_frame",
        "create:block/track/bogey/bogey_frame",
        "up",
    ),
    (
        "part_bogey_wheel",
        "create:block/track/bogey/bogey_wheel",
        "up",
    ),
    (
        "part_bogey_drive",
        "create:block/track/bogey/bogey_drive",
        "up",
    ),
    (
        "part_bogey_drive_wheel",
        "create:block/track/bogey/bogey_drive_wheel",
        "up",
    ),
    (
        "part_signal_indicator_on",
        "create:block/track_signal/indicator_on",
        "up",
    ),
    (
        "part_signal_indicator_off",
        "create:block/track_signal/indicator_off",
        "up",
    ),
    // TableClothRenderer: a shop's price tag on top or down its side, turned by the glue.
    (
        "part_table_cloth_price_side",
        "create:block/table_cloth/price_tag_side",
        "up",
    ),
    (
        "part_table_cloth_price_top",
        "create:block/table_cloth/price_tag_top",
        "up",
    ),
    // NixieTubeRenderer.renderAsSignal: a nixie tube on a signal shows its panel and lit tubes.
    ("part_signal_panel", "create:block/track_signal/panel", "up"),
    (
        "part_signal_red_tube",
        "create:block/track_signal/red_tube",
        "up",
    ),
    (
        "part_signal_yellow_tube",
        "create:block/track_signal/yellow_tube",
        "up",
    ),
    (
        "part_signal_white_tube",
        "create:block/track_signal/white_tube",
        "up",
    ),
    (
        "part_track_segment_left",
        "create:block/track/segment_left",
        "south",
    ),
    (
        "part_track_segment_right",
        "create:block/track/segment_right",
        "south",
    ),
    // ArmRenderer's pieces (centred on the block's middle as Create draws them), posed by the
    // glue from their `up` state; the cog turns as a kinetic part.
    ("part_arm_cog", "create:block/mechanical_arm/cog", "up"),
    ("part_arm_base", "create:block/mechanical_arm/base", "up"),
    (
        "part_arm_lower_body",
        "create:block/mechanical_arm/lower_body",
        "up",
    ),
    (
        "part_arm_upper_body",
        "create:block/mechanical_arm/upper_body",
        "up",
    ),
    (
        "part_arm_claw_base",
        "create:block/mechanical_arm/claw_base",
        "up",
    ),
    // `ARM_CLAW_BASE_GOGGLES`: the claw of an arm that wears goggles.
    (
        "part_arm_claw_base_goggles",
        "create:block/mechanical_arm/claw_base_goggles",
        "up",
    ),
    (
        "part_arm_upper_claw_grip",
        "create:block/mechanical_arm/upper_claw_grip",
        "up",
    ),
    (
        "part_arm_lower_claw_grip",
        "create:block/mechanical_arm/lower_claw_grip",
        "up",
    ),
    // AnalogLeverRenderer's handle and CuckooClockRenderer's hands, posed by the glue from
    // their `up` state (the model as written).
    (
        "part_analog_lever_handle",
        "create:block/analog_lever/handle",
        "up",
    ),
    (
        "part_cuckoo_hour_hand",
        "create:block/cuckoo_clock/hour_hand",
        "up",
    ),
    (
        "part_cuckoo_minute_hand",
        "create:block/cuckoo_clock/minute_hand",
        "up",
    ),
    // CuckooClockRenderer's doors and figures, posed by the glue while it strikes.
    (
        "part_cuckoo_left_door",
        "create:block/cuckoo_clock/left_door",
        "up",
    ),
    (
        "part_cuckoo_right_door",
        "create:block/cuckoo_clock/right_door",
        "up",
    ),
    ("part_cuckoo_pig", "create:block/cuckoo_clock/pig", "up"),
    (
        "part_cuckoo_creeper",
        "create:block/cuckoo_clock/creeper",
        "up",
    ),
    // EjectorRenderer's plate (`EJECTOR_TOP`), posed by the glue about its hinge.
    (
        "part_ejector_top",
        "create:block/weighted_ejector/top",
        "up",
    ),
    // SchematicannonRenderer's connector and pipe, turned by the glue to the barrel's aim.
    (
        "part_schematicannon_connector",
        "create:block/schematicannon/connector",
        "up",
    ),
    (
        "part_schematicannon_pipe",
        "create:block/schematicannon/pipe",
        "up",
    ),
    // FluidValveRenderer's pointer, posed by the glue from its `up` state and turned about the
    // valve's facing.
    (
        "part_fluid_valve_pointer",
        "create:block/fluid_valve/pointer",
        "up",
    ),
    // HosePulleyRenderer's coil (`partialFacing`, as the shaft half), and the hose's pieces
    // drawn down to its end from their `up` state (`AbstractPulleyRenderer.renderAt`).
    (
        "part_hose_coil",
        "create:block/hose_pulley/hose_coil",
        "south",
    ),
    (
        "part_hose_magnet",
        "create:block/hose_pulley/pulley_magnet",
        "up",
    ),
    ("part_hose_rope", "create:block/hose_pulley/rope", "up"),
    ("part_hose_half", "create:block/hose_pulley/rope_half", "up"),
    (
        "part_hose_half_magnet",
        "create:block/hose_pulley/rope_half_magnet",
        "up",
    ),
    // CouplingRenderer's pieces (`AllPartialModels.COUPLING_*`: entity models the registry names
    // under `block/` by parent, their texture on the block atlas), posed by the glue.
    (
        "part_coupling_attachment",
        "create:block/minecart_coupling/attachment",
        "up",
    ),
    (
        "part_coupling_ring",
        "create:block/minecart_coupling/ring",
        "up",
    ),
    (
        "part_coupling_connector",
        "create:block/minecart_coupling/connector",
        "up",
    ),
    // PipeAttachmentModel's pieces (`AllPartialModels.PIPE_ATTACHMENTS`, one model per side)
    // and the casing of a pipe junction (`FLUID_PIPE_CASING`), drawn as they are.
    // SteamEngineRenderer's piston, linkage and shaft connector, posed by the glue from their
    // `up` state.
    (
        "part_engine_piston",
        "create:block/steam_engine/piston",
        "up",
    ),
    (
        "part_engine_linkage",
        "create:block/steam_engine/linkage",
        "up",
    ),
    (
        "part_engine_connector",
        "create:block/steam_engine/shaft_connector",
        "up",
    ),
    // WhistleRenderer's mouth by size (`WHISTLE_MOUTH_*`), turned to the whistle's facing and
    // lifted by the glue while it blows.
    (
        "part_whistle_mouth_small",
        "create:block/steam_whistle/small_mouth",
        "south",
    ),
    (
        "part_whistle_mouth_medium",
        "create:block/steam_whistle/medium_mouth",
        "south",
    ),
    (
        "part_whistle_mouth_large",
        "create:block/steam_whistle/large_mouth",
        "south",
    ),
    // FluidTankRenderer.renderAsBoiler's gauge and dial (`BOILER_GAUGE`, `BOILER_GAUGE_DIAL`),
    // posed by the glue on each free side of a boiler.
    (
        "part_boiler_gauge",
        "create:block/steam_engine/gauge",
        "south",
    ),
    (
        "part_boiler_gauge_dial",
        "create:block/steam_engine/gauge_dial",
        "south",
    ),
    // BacktankRenderer's cogs (`*_BACKTANK_COGS`), turned to the backtank's facing (as written,
    // north) and spun by the glue.
    (
        "part_copper_backtank_cogs",
        "create:block/copper_backtank/block_cogs",
        "north",
    ),
    (
        "part_netherite_backtank_cogs",
        "create:block/netherite_backtank/block_cogs",
        "north",
    ),
    // SpoutRenderer's nozzle (`SPOUT_TOP`, `SPOUT_MIDDLE`, `SPOUT_BOTTOM`), squeezed by the glue.
    ("part_spout_top", "create:block/spout/top", "up"),
    ("part_spout_middle", "create:block/spout/middle", "up"),
    ("part_spout_bottom", "create:block/spout/bottom", "up"),
    ("part_pipe_casing", "create:block/fluid_pipe/casing", "up"),
    (
        "part_pipe_connection_down",
        "create:block/fluid_pipe/connection/down",
        "up",
    ),
    (
        "part_pipe_connection_up",
        "create:block/fluid_pipe/connection/up",
        "up",
    ),
    (
        "part_pipe_connection_north",
        "create:block/fluid_pipe/connection/north",
        "up",
    ),
    (
        "part_pipe_connection_south",
        "create:block/fluid_pipe/connection/south",
        "up",
    ),
    (
        "part_pipe_connection_west",
        "create:block/fluid_pipe/connection/west",
        "up",
    ),
    (
        "part_pipe_connection_east",
        "create:block/fluid_pipe/connection/east",
        "up",
    ),
    (
        "part_pipe_rim_connector_down",
        "create:block/fluid_pipe/rim_connector/down",
        "up",
    ),
    (
        "part_pipe_rim_connector_up",
        "create:block/fluid_pipe/rim_connector/up",
        "up",
    ),
    (
        "part_pipe_rim_connector_north",
        "create:block/fluid_pipe/rim_connector/north",
        "up",
    ),
    (
        "part_pipe_rim_connector_south",
        "create:block/fluid_pipe/rim_connector/south",
        "up",
    ),
    (
        "part_pipe_rim_connector_west",
        "create:block/fluid_pipe/rim_connector/west",
        "up",
    ),
    (
        "part_pipe_rim_connector_east",
        "create:block/fluid_pipe/rim_connector/east",
        "up",
    ),
    (
        "part_pipe_rim_down",
        "create:block/fluid_pipe/rim/down",
        "up",
    ),
    ("part_pipe_rim_up", "create:block/fluid_pipe/rim/up", "up"),
    (
        "part_pipe_rim_north",
        "create:block/fluid_pipe/rim/north",
        "up",
    ),
    (
        "part_pipe_rim_south",
        "create:block/fluid_pipe/rim/south",
        "up",
    ),
    (
        "part_pipe_rim_west",
        "create:block/fluid_pipe/rim/west",
        "up",
    ),
    (
        "part_pipe_rim_east",
        "create:block/fluid_pipe/rim/east",
        "up",
    ),
    (
        "part_pipe_drain_down",
        "create:block/fluid_pipe/drain/down",
        "up",
    ),
    (
        "part_pipe_drain_up",
        "create:block/fluid_pipe/drain/up",
        "up",
    ),
    (
        "part_pipe_drain_north",
        "create:block/fluid_pipe/drain/north",
        "up",
    ),
    (
        "part_pipe_drain_south",
        "create:block/fluid_pipe/drain/south",
        "up",
    ),
    (
        "part_pipe_drain_west",
        "create:block/fluid_pipe/drain/west",
        "up",
    ),
    (
        "part_pipe_drain_east",
        "create:block/fluid_pipe/drain/east",
        "up",
    ),
    // AllPartialModels.SYMMETRY_*: the wand of symmetry's mirrors, as its screen's preview
    // draws them (a scene of one block); the world's are standalone models.
    (
        "part_symmetry_plane",
        "create:block/symmetry_effect/plane",
        "up",
    ),
    (
        "part_symmetry_crossplane",
        "create:block/symmetry_effect/crossplane",
        "up",
    ),
    (
        "part_symmetry_tripleplane",
        "create:block/symmetry_effect/tripleplane",
        "up",
    ),
    // HarvesterRenderer's blade, RollerRenderer's wheel and frame, and
    // PortableStorageInterfaceRenderer's middle (lit while connected) and top, for both
    // interfaces: drawn from their `up` state (the model as written) and posed by the glue
    // (`contraptions::actor_draw`), placed and on moving structures.
    (
        "part_harvester_blade",
        "create:block/mechanical_harvester/blade",
        "up",
    ),
    (
        "part_roller_wheel",
        "create:block/mechanical_roller/wheel",
        "up",
    ),
    (
        "part_roller_frame",
        "create:block/mechanical_roller/frame",
        "up",
    ),
    (
        "part_psi_middle",
        "create:block/portable_storage_interface/block_middle",
        "up",
    ),
    (
        "part_psi_middle_powered",
        "create:block/portable_storage_interface/block_middle_powered",
        "up",
    ),
    (
        "part_psi_top",
        "create:block/portable_storage_interface/block_top",
        "up",
    ),
    (
        "part_pfi_middle",
        "create:block/portable_fluid_interface/block_middle",
        "up",
    ),
    (
        "part_pfi_middle_powered",
        "create:block/portable_fluid_interface/block_middle_powered",
        "up",
    ),
    (
        "part_pfi_top",
        "create:block/portable_fluid_interface/block_top",
        "up",
    ),
    // The rope and elevator pulleys' coils (`ROPE_COIL`, `ELEVATOR_COIL`), as the hose pulley's
    // (`partialFacing`); the backtanks' shaft inputs (`*_BACKTANK_SHAFT`), turning about up as
    // written; the sticker's head (`STICKER_HEAD`), the gantry carriage's cogs (`GANTRY_COGS`),
    // the toolboxes' lids by colour (`TOOLBOX_LIDS`) and drawer (`TOOLBOX_DRAWER`), posed by the
    // glue from their `up` state.
    (
        "part_rope_coil",
        "create:block/rope_pulley/rope_coil",
        "south",
    ),
    (
        "part_elevator_coil",
        "create:block/elevator_pulley/rope_coil",
        "south",
    ),
    (
        "part_copper_backtank_shaft",
        "create:block/copper_backtank/block_shaft_input",
        "up",
    ),
    (
        "part_netherite_backtank_shaft",
        "create:block/netherite_backtank/block_shaft_input",
        "up",
    ),
    ("part_sticker_head", "create:block/sticker/head", "up"),
    (
        "part_gantry_cogs",
        "create:block/gantry_carriage/wheels",
        "up",
    ),
    (
        "part_toolbox_lid_white",
        "create:block/toolbox/lid/white",
        "up",
    ),
    (
        "part_toolbox_lid_orange",
        "create:block/toolbox/lid/orange",
        "up",
    ),
    (
        "part_toolbox_lid_magenta",
        "create:block/toolbox/lid/magenta",
        "up",
    ),
    (
        "part_toolbox_lid_light_blue",
        "create:block/toolbox/lid/light_blue",
        "up",
    ),
    (
        "part_toolbox_lid_yellow",
        "create:block/toolbox/lid/yellow",
        "up",
    ),
    (
        "part_toolbox_lid_lime",
        "create:block/toolbox/lid/lime",
        "up",
    ),
    (
        "part_toolbox_lid_pink",
        "create:block/toolbox/lid/pink",
        "up",
    ),
    (
        "part_toolbox_lid_gray",
        "create:block/toolbox/lid/gray",
        "up",
    ),
    (
        "part_toolbox_lid_light_gray",
        "create:block/toolbox/lid/light_gray",
        "up",
    ),
    (
        "part_toolbox_lid_cyan",
        "create:block/toolbox/lid/cyan",
        "up",
    ),
    (
        "part_toolbox_lid_purple",
        "create:block/toolbox/lid/purple",
        "up",
    ),
    (
        "part_toolbox_lid_blue",
        "create:block/toolbox/lid/blue",
        "up",
    ),
    (
        "part_toolbox_lid_brown",
        "create:block/toolbox/lid/brown",
        "up",
    ),
    (
        "part_toolbox_lid_green",
        "create:block/toolbox/lid/green",
        "up",
    ),
    ("part_toolbox_lid_red", "create:block/toolbox/lid/red", "up"),
    (
        "part_toolbox_lid_black",
        "create:block/toolbox/lid/black",
        "up",
    ),
    ("part_toolbox_drawer", "create:block/toolbox/drawer", "up"),
    // ContraptionControlsRenderer's button and its indicator at each eighth of a turn
    // (`CONTRAPTION_CONTROLS_BUTTON`, `CONTRAPTION_CONTROLS_INDICATOR`), `partialFacing`.
    (
        "part_contraption_controls_button",
        "create:block/contraption_controls/button",
        "south",
    ),
    (
        "part_contraption_controls_indicator_0",
        "create:block/contraption_controls/indicator_0",
        "south",
    ),
    (
        "part_contraption_controls_indicator_1",
        "create:block/contraption_controls/indicator_1",
        "south",
    ),
    (
        "part_contraption_controls_indicator_2",
        "create:block/contraption_controls/indicator_2",
        "south",
    ),
    (
        "part_contraption_controls_indicator_3",
        "create:block/contraption_controls/indicator_3",
        "south",
    ),
    (
        "part_contraption_controls_indicator_4",
        "create:block/contraption_controls/indicator_4",
        "south",
    ),
    (
        "part_contraption_controls_indicator_5",
        "create:block/contraption_controls/indicator_5",
        "south",
    ),
    (
        "part_contraption_controls_indicator_6",
        "create:block/contraption_controls/indicator_6",
        "south",
    ),
    (
        "part_contraption_controls_indicator_7",
        "create:block/contraption_controls/indicator_7",
        "south",
    ),
    // DeskBellRenderer's plunger and bell (`DESK_BELL_PLUNGER`, `DESK_BELL_BELL`), as written
    // for a bell facing up.
    (
        "part_desk_bell_plunger",
        "create:block/desk_bell/plunger",
        "up",
    ),
    ("part_desk_bell_bell", "create:block/desk_bell/bell", "up"),
    // PostboxRenderer's flag (`POSTBOX_FLAG`), as written for a postbox facing south.
    (
        "part_postbox_flag",
        "create:block/package_postbox/flag",
        "up",
    ),
    // PackagerRenderer's trays and hatches (`PACKAGER_TRAY_*`, `PACKAGER_HATCH_*`).
    ("part_packager_tray", "create:block/packager/tray", "up"),
    ("part_repackager_tray", "create:block/repackager/tray", "up"),
    (
        "part_packager_hatch_open",
        "create:block/packager/hatch_open",
        "up",
    ),
    (
        "part_packager_hatch_closed",
        "create:block/packager/hatch_closed",
        "up",
    ),
    // PulleyRenderer's rope and magnet halves (`ROPE_HALF`, `ROPE_HALF_MAGNET`) and
    // ElevatorPulleyRenderer's magnet and belt (`ELEVATOR_MAGNET`, `ELEVATOR_BELT*`).
    ("part_rope_half", "create:block/rope_pulley/rope_half", "up"),
    (
        "part_rope_half_magnet",
        "create:block/rope_pulley/rope_half_magnet",
        "up",
    ),
    (
        "part_elevator_magnet",
        "create:block/elevator_pulley/pulley_magnet",
        "up",
    ),
    (
        "part_elevator_belt",
        "create:block/elevator_pulley/rope",
        "up",
    ),
    (
        "part_elevator_belt_half",
        "create:block/elevator_pulley/rope_half",
        "up",
    ),
    // LinkBulbRenderer's tube (`DISPLAY_LINK_TUBE`), as written for a link facing up.
    (
        "part_display_link_tube",
        "create:block/display_link/tube",
        "up",
    ),
    // ControlsRenderer's cover and levers (`TRAIN_CONTROLS_*`), as written facing north.
    (
        "part_train_controls_cover",
        "create:block/controls/train/cover",
        "up",
    ),
    (
        "part_train_controls_lever",
        "create:block/controls/train/lever",
        "up",
    ),
    // BellRenderer's bodies (`PECULIAR_BELL`, `HAUNTED_BELL`), as written for a bell facing
    // south on the floor.
    ("part_peculiar_bell", "create:block/peculiar_bell", "up"),
    ("part_haunted_bell", "create:block/haunted_bell", "up"),
    // StandardBogeyRenderer's shafts (`AllBlocks.SHAFT`, as written along y), drawn on
    // displays, which take no shaft's `axis`.
    ("part_shaft", "create:block/shaft", "up"),
    // StandardBogeyVisual's large bogey: its belt, pistons and wheel pins.
    (
        "part_bogey_drive_belt",
        "create:block/track/bogey/bogey_drive_belt",
        "up",
    ),
    (
        "part_bogey_piston",
        "create:block/track/bogey/bogey_drive_piston",
        "up",
    ),
    (
        "part_bogey_pin",
        "create:block/track/bogey/bogey_drive_wheel_pin",
        "up",
    ),
    // TrackRenderer.renderGirder's beams and caps (`GIRDER_SEGMENT_*`), as the rails'.
    (
        "part_girder_segment_top",
        "create:block/metal_girder/segment_top",
        "south",
    ),
    (
        "part_girder_segment_middle",
        "create:block/metal_girder/segment_middle",
        "south",
    ),
    (
        "part_girder_segment_bottom",
        "create:block/metal_girder/segment_bottom",
        "south",
    ),
];

/// The sprites Create's renderers draw in place of a model's own (`AllSpriteShifts`'s targets:
/// belts' scrolling textures, undyed and in each dye's colour, the andesite belt casing's, and the
/// pulleys' scrolling coils),
/// in one model the native mod registers as a standalone model (`standalone_models`): a sprite no
/// model names is drawn black. A model puts none in the atlas; one outside the `block` folder is
/// listed there too (`registry::visuals`).
/// Models that only name sprites a part is drawn with: the belts' scrolling sprites, the factory
/// gauge's arrows (`FactoryPanelRenderer`: lines, dots and the scrolling
/// `FACTORY_PANEL_CONNECTIONS` shift's target), and the fluids' sprites: those running in pipes,
/// and the still ones no other model names.
pub fn sprite_models() -> [(&'static str, Value); 3] {
    const DYES: [&str; 16] = [
        "white",
        "orange",
        "magenta",
        "light_blue",
        "yellow",
        "lime",
        "pink",
        "gray",
        "light_gray",
        "cyan",
        "purple",
        "blue",
        "brown",
        "green",
        "red",
        "black",
    ];
    let mut sprites = vec![
        "create:block/belt_scroll".to_owned(),
        "create:block/belt_diagonal_scroll".to_owned(),
    ];
    for d in DYES {
        sprites.push(format!("create:block/belt/{d}_scroll"));
        sprites.push(format!("create:block/belt/{d}_diagonal_scroll"));
    }
    sprites.push("create:block/belt/andesite_belt_casing".to_owned());
    for pulley in [
        "rope_pulley_coil",
        "elevator_pulley_coil",
        "hose_pulley_coil",
    ] {
        sprites.push(format!("create:block/{pulley}_scroll"));
    }
    sprites.push("create:block/bogey/belt_scroll".to_owned());
    let gauge: Vec<String> = [
        "create:block/factory_panel_connections",
        "create:block/factory_panel_connections_animated",
        "create:block/factory_panel_dotted_connections",
    ]
    .map(str::to_owned)
    .to_vec();
    let fluid: Vec<String> = [
        "create:fluid/tea_still",
        "create:fluid/tea_flow",
        "create:fluid/potion_still",
        "create:fluid/potion_flow",
        "create:fluid/honey_flow",
        "create:fluid/chocolate_flow",
        "create:fluid/milk_flow",
    ]
    .map(str::to_owned)
    .to_vec();
    [
        ("belt_scroll_sprites", sprite_model(&sprites)),
        ("factory_panel_sprites", sprite_model(&gauge)),
        ("fluid_sprites", sprite_model(&fluid)),
    ]
}

/// A model with one face per sprite of `sprites`, never drawn.
fn sprite_model(sprites: &[String]) -> Value {
    let textures: Map<String, Value> = sprites
        .iter()
        .enumerate()
        .map(|(i, s)| (format!("s{i}"), json!(s)))
        .chain([("particle".to_owned(), json!(sprites[0]))])
        .collect();
    let elements: Vec<Value> = (0..sprites.len())
        .map(|i| {
            json!({
                "from": [0, 0, 0],
                "to": [16, 16, 0],
                "faces": { "north": { "uv": [0, 0, 16, 16], "texture": format!("#s{i}") } }
            })
        })
        .collect();
    json!({ "textures": textures, "elements": elements })
}

/// The unit-cube models of `part_fluid_*`: every face the fluid's still texture, water's
/// tinted (tint index 0); and the stream in glass pipes.
pub fn fluid_models() -> [(&'static str, Value); 7] {
    let cube = |texture: &str, tint: bool| {
        let face = |_: &str| {
            let mut f = json!({ "uv": [0, 0, 16, 16], "texture": "#fluid" });
            if tint {
                f["tintindex"] = json!(0);
            }
            f
        };
        let faces: Map<String, Value> = ["north", "south", "east", "west", "up", "down"]
            .iter()
            .map(|d| (d.to_string(), face(d)))
            .collect();
        json!({
            "textures": { "fluid": texture, "particle": texture },
            "elements": [{ "from": [0, 0, 0], "to": [16, 16, 16], "faces": faces }]
        })
    };
    [
        (
            "part_fluid_water",
            cube("minecraft:block/water_still", true),
        ),
        ("part_fluid_lava", cube("minecraft:block/lava_still", false)),
        // Create's own still textures (`AllFluids`), not tinted, on the block atlas (where
        // Create's `FluidRenderer` reads them).
        ("part_fluid_honey", cube("create:fluid/honey_still", false)),
        (
            "part_fluid_chocolate",
            cube("create:fluid/chocolate_still", false),
        ),
        ("part_fluid_milk", cube("create:fluid/milk_still", false)),
        ("fluid_stream", stream_model()),
        ("fluid_surface", surface_model()),
    ]
}

/// The two strips of `FluidMesh`'s faces 3/16 of a block (`PIPE_RADIUS`) either way of the pipe's
/// middle, where the texture starts again: from, to and its u, in pixels at the sprite's size.
const STRIPS: [([u32; 2], [u32; 2]); 2] = [([5, 8], [13, 16]), ([8, 11], [0, 3])];

/// `FluidMesh.FluidStreamMesh`, a block long along y: half the sprite a block across; the glue
/// gives it its length, its place in the texture and its fluid's sprite.
fn stream_model() -> Value {
    let face = |u: [u32; 2]| {
        let u = u.map(|u| f64::from(u) / 2.0);
        json!({ "uv": [u[0], 16, u[1], 0], "texture": "#fluid", "tintindex": 0 })
    };
    let mut elements = Vec::new();
    for ([a, b], u) in STRIPS {
        for (side, z) in [("north", 5), ("south", 11)] {
            elements.push(json!({
                "from": [a, 0, z], "to": [b, 16, z], "faces": { side: face(u) }
            }));
        }
        for (side, x) in [("west", 5), ("east", 11)] {
            elements.push(json!({
                "from": [x, 0, a], "to": [x, 16, b], "faces": { side: face(u) }
            }));
        }
    }
    flowing_model("minecraft:block/water_flow", &elements)
}

/// `FluidMesh.FluidSurfaceMesh` at the block's floor.
fn surface_model() -> Value {
    let mut elements = Vec::new();
    for ([x0, x1], u) in STRIPS {
        for ([z0, z1], v) in STRIPS {
            elements.push(json!({
                "from": [x0, 0, z0], "to": [x1, 0, z1],
                "faces": { "up": {
                    "uv": [u[0], v[0], u[1], v[1]], "texture": "#fluid", "tintindex": 0
                } }
            }));
        }
    }
    flowing_model("minecraft:block/water_still", &elements)
}

fn flowing_model(sprite: &str, elements: &[Value]) -> Value {
    json!({
        "render_type": "minecraft:translucent",
        "textures": { "fluid": sprite, "particle": sprite },
        "elements": elements,
    })
}

/// The rarity of Create's block items (`AllBlocks`: `.properties(p -> p.rarity(..))`).
fn create_rarity(name: &str) -> &'static str {
    match name {
        "creative_motor" | "creative_fluid_tank" => "epic",
        "experience_block" => "uncommon",
        _ => "common",
    }
}

/// The rarity of the item of a template block the declarations use (`Items`): the heavy core's
/// is epic, the others' common.
fn template_rarity(template: &str) -> &'static str {
    match template {
        "minecraft:heavy_core" => "epic",
        _ => "common",
    }
}

/// The woods a water wheel takes (`#minecraft:planks`, `create:water_wheel_planks`): each one's
/// name and its log's side and top textures (`WaterWheelRenderer.getLogBlockState`: `<wood>_log`,
/// `<wood>_stem` or `<wood>_block`).
pub const WHEEL_WOODS: [(&str, &str, &str); 13] = [
    ("acacia", "acacia_log", "acacia_log_top"),
    ("bamboo", "bamboo_block", "bamboo_block_top"),
    ("birch", "birch_log", "birch_log_top"),
    ("cherry", "cherry_log", "cherry_log_top"),
    ("crimson", "crimson_stem", "crimson_stem_top"),
    ("dark_oak", "dark_oak_log", "dark_oak_log_top"),
    ("jungle", "jungle_log", "jungle_log_top"),
    ("mangrove", "mangrove_log", "mangrove_log_top"),
    ("oak", "oak_log", "oak_log_top"),
    ("pale_oak", "pale_oak_log", "pale_oak_log_top"),
    ("poplar", "poplar_log", "poplar_log_top"),
    ("spruce", "spruce_log", "spruce_log_top"),
    ("warped", "warped_stem", "warped_stem_top"),
];

/// `WaterWheelRenderer`'s models in each wood (`generateModel`: the oak planks, log and log top
/// sprites swapped for the wood's): partials named `part_<wheel>_<wood>`, each a model that takes
/// Create's wheel and gives it the wood's textures. Each points up, as Create's wheel models do.
/// The table cloths' kinds (`AllBlocks.TABLE_CLOTHS` and the three metal ones).
pub const TABLE_CLOTHS: [&str; 19] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
    "andesite",
    "brass",
    "copper",
];

/// A hidden block made here: `(block, blockstate, [(model file under models/block, model)])`.
pub type HiddenBlock = (String, Value, Vec<(String, Value)>);

/// `TableClothModel`'s corners (`AllPartialModels.TABLE_CLOTH_*`, drawn in the cloth's own
/// sprite) as one hidden block per cloth, `part_table_cloth_<kind>`: the corner a side's
/// quads carry by facing (south: south west, west: north west, north: north east, east: south
/// east; up and down unused). Each corner model is Create's, by id, with the cloth's texture.
pub fn cloth_partials() -> Vec<HiddenBlock> {
    let corners = [
        ("south", "south_west"),
        ("west", "north_west"),
        ("north", "north_east"),
        ("east", "south_east"),
        ("up", "south_west"),
        ("down", "south_west"),
    ];
    TABLE_CLOTHS
        .iter()
        .map(|kind| {
            let texture = format!("create:block/table_cloth/{kind}");
            let mut variants = Map::new();
            let mut models = Vec::new();
            for (facing, corner) in corners {
                let file = format!("horizon_table_cloth_{kind}_{corner}");
                variants.insert(
                    format!("facing={facing}"),
                    json!({ "model": format!("create:block/{file}") }),
                );
                if !models.iter().any(|(f, _)| *f == file) {
                    models.push((
                        file,
                        json!({
                            "parent": format!("create:block/table_cloth/{corner}"),
                            "textures": { "0": texture, "particle": texture }
                        }),
                    ));
                }
            }
            (
                format!("part_table_cloth_{kind}"),
                json!({ "variants": variants }),
                models,
            )
        })
        .collect()
}

pub fn wheel_partials() -> Vec<(String, String, Value)> {
    let wheels = [
        ("water_wheel", "create:block/water_wheel/wheel"),
        ("large_water_wheel", "create:block/large_water_wheel/block"),
        (
            "large_water_wheel_extension",
            "create:block/large_water_wheel/block_extension",
        ),
    ];
    let mut out = Vec::new();
    for (wheel, parent) in wheels {
        for (wood, log, top) in WHEEL_WOODS {
            let planks = format!("minecraft:block/{wood}_planks");
            let model = json!({
                "parent": parent,
                "textures": {
                    "planks": planks,
                    "log": format!("minecraft:block/{log}"),
                    "log_top": format!("minecraft:block/{top}"),
                    "particle": planks,
                }
            });
            out.push((
                format!("part_{wheel}_{wood}"),
                format!("create:block/horizon_{wheel}_{wood}"),
                model,
            ));
        }
    }
    out
}

/// The blockstate rotation (x, y) that turns a model pointing `from` to point `to`: y turns
/// clockwise seen from above (north, east, south, west), x turns about the x axis.
fn rotation(from: &str, to: &str) -> (i32, i32) {
    let h = ["north", "east", "south", "west"];
    let at = |d: &str| h.iter().position(|x| *x == d);
    // A model pointing up: x 90 turns it north, then y turns it around; x 180 turns it down.
    if from == "up" {
        return match to {
            "up" => (0, 0),
            "down" => (180, 0),
            t => (90, at(t).unwrap_or(0) as i32 * 90),
        };
    }
    match (at(from), to) {
        (Some(f), "up") => (
            if f == 0 { 270 } else { 90 },
            if f % 2 == 0 { 0 } else { 90 * f as i32 + 180 } % 360,
        ),
        (Some(f), "down") => (
            if f == 0 { 90 } else { 270 },
            if f % 2 == 0 { 0 } else { 90 * f as i32 } % 360,
        ),
        (Some(f), t) => (
            0,
            ((at(t).unwrap_or(0) as i32 - f as i32).rem_euclid(4)) * 90,
        ),
        _ => (0, 0),
    }
}

/// Partials drawn in the translucent layer.
const TRANSLUCENT_PARTIALS: [&str; 1] = ["create:block/display_link/tube"];

/// A partial's declaration and blockstate: one state per facing, the model turned to it as a
/// blockstate variant turns a model.
pub fn partial_files(model: &str, points: &str) -> (Value, Value) {
    // A partial Create draws translucent (`LinkBulbRenderer`'s tube) takes a translucent
    // template: a block entity draws a block's model in its block's layer.
    let template = if TRANSLUCENT_PARTIALS.contains(&model) {
        "minecraft:white_stained_glass"
    } else {
        "minecraft:stone"
    };
    let decl = json!({
        "template": template,
        "item": false,
        "properties": { "render_shape": "INVISIBLE" },
        "state_properties": {
            "facing": { "type": "enum", "values": ["north", "east", "south", "west", "up", "down"] }
        },
        "default_state": { "facing": "north" }
    });
    let turn = |x: i32, y: i32| {
        let mut v = Map::new();
        v.insert("model".into(), json!(model));
        if x != 0 {
            v.insert("x".into(), json!(x));
        }
        if y != 0 {
            v.insert("y".into(), json!(y));
        }
        Value::Object(v)
    };
    let mut variants = Map::new();
    for to in ["north", "east", "south", "west", "up", "down"] {
        let (x, y) = rotation(points, to);
        variants.insert(format!("facing={to}"), turn(x, y));
    }
    (decl, json!({ "variants": variants }))
}

/// Blocks whose behaviour belongs to a later phase: kinetic, processing, logistics, fluids...
/// They are declared when that phase ports them.
fn later_phase(b: &CreateBlock) -> Option<String> {
    let class = b.java.class.as_deref().unwrap_or("");
    let decorative = [
        "",
        "Block",
        "CasingBlock",
        "WindowBlock",
        "ConnectedGlassBlock",
        "ConnectedGlassPaneBlock",
        "GlassPaneBlock",
        "ConnectedPillarBlock",
        "LayeredBlock",
        "MetalLadderBlock",
        "MetalScaffoldingBlock",
        "IronBarsBlock",
        "ExperienceBlock",
        "WeatheringCopperFullBlock",
        "CopycatBlock",
        "TransparentBlock",
        "RotatedPillarBlock",
    ];
    (!decorative.contains(&class)).then(|| format!("{class}: ported with its subsystem"))
}

/// The `PushReaction` of vanilla block `name`, among those Create's blocks take their properties
/// or their template from (`Blocks.java`).
fn vanilla_push_reaction(name: &str) -> &'static str {
    match name {
        "grindstone" => "IMMOVEABLE",
        "bell" | "iron_door" | "ladder" | "lever" | "repeater" | "scaffolding"
        | "structure_void" => "POPPED",
        _ => "PUSH_PULL",
    }
}

/// The declaration file for a declared block.
pub fn declaration(b: &CreateBlock, d: &Decision) -> Option<Value> {
    let Decision::Declared {
        template,
        sounds,
        requires_tool,
        shapes,
        own,
        animated,
        item,
    } = d
    else {
        return None;
    };
    let mut props = Map::new();
    props.insert("hardness".into(), json!(b.hardness));
    props.insert("explosion_resistance".into(), json!(b.blast_resistance));
    if let Some(r) = requires_tool {
        props.insert("requires_tool".into(), json!(r));
    }
    // `getPistonPushReaction` (`PushReaction.BLOCK`, `PUSH_ONLY`) where the block's class or its
    // chain overrides vanilla's default, as a piston and Create's movement checks read it; else
    // that of its base properties, where the template's is another.
    let base = b.java.base.as_ref().or(b.java.transformer_base.as_ref());
    let base = vanilla_push_reaction(base.map_or("", |b| b));
    let differs =
        (base != vanilla_push_reaction(template.trim_start_matches("minecraft:"))).then_some(base);
    if let Some(r) = b.java.push_reaction.or(differs) {
        props.insert("push_reaction".into(), json!(r));
    }
    if let Some(s) = sounds {
        props.insert("sounds".into(), json!(s));
    }
    if *animated {
        props.insert("render_shape".into(), json!("ENTITYBLOCK_ANIMATED"));
    }
    if matches!(
        b.name.as_str(),
        "crushing_wheel_controller" | "water_wheel_structure" | "fake_track"
    ) {
        props.insert("render_shape".into(), json!("INVISIBLE"));
    }
    // CrushingWheelControllerBlock.canBeReplaced.
    if b.name == "crushing_wheel_controller" {
        props.insert("replaceable".into(), json!(false));
    }
    // AllBlocks.ROSE_QUARTZ_LAMP: `mapColor(TERRACOTTA_PINK)` (MapColor id 42), and
    // `lightLevel` 15 while `powering` (the state its cluster's activation sets).
    if b.name == "rose_quartz_lamp" {
        props.insert("light".into(), json!(0));
        props.insert("map_color".into(), json!(42));
    }
    // AllBlocks.EXPERIENCE_BLOCK: `lightLevel(s -> 15)`.
    if b.name == "experience_block" {
        props.insert("light".into(), json!(15));
    }
    // AllBlocks.REFINED_RADIANCE_CASING: `lightLevel($ -> 12)`.
    if b.name == "refined_radiance_casing" {
        props.insert("light".into(), json!(12));
    }
    // Contacts on glowstone's template: no light of their own (an elevator contact's 10 while
    // powering is per state).
    if matches!(
        b.name.as_str(),
        "redstone_contact"
            | "elevator_contact"
            | "display_link"
            | "content_observer"
            | "stockpile_switch"
    ) {
        props.insert("light".into(), json!(0));
    }
    // AllBlocks' nixie tubes: `lightLevel($ -> 5)`.
    if b.name == "nixie_tube" || dyed(&b.name, "nixie_tube").is_some() {
        props.insert("light".into(), json!(5));
    }
    // Copycats draw their material through their block entity (`CopycatModel`'s `ModelData`),
    // with no model of their own in the chunk mesh, and glow as it (`hasDynamicLightEmission`).
    if matches!(b.name.as_str(), "copycat_panel" | "copycat_step") {
        props.insert("render_shape".into(), json!("ENTITYBLOCK_ANIMATED"));
        props.insert("dynamic_light".into(), json!(true));
    }
    // `FluidTankBlock.getLightEmission`: what the tank holds, through its windows.
    if matches!(b.name.as_str(), "fluid_tank" | "creative_fluid_tank") {
        props.insert("dynamic_light".into(), json!(true));
    }
    // `noOcclusion()`, whatever shape the block has: the faces beside it are drawn and light
    // reaches inside, where its block entity draws its parts (a gearbox's shafts, an encased
    // cog, a bearing's top and the structure it turns). A shaped block that occluded would
    // hide the face of the block under it (`AllBlocks.TRACK`).
    // A dyed sail's chain is `DYED_SAILS`' lambda, which no literal block name marks, so its
    // family's `noOcclusion` is read by name (as its shapes are in `block_shape`).
    if b.java.no_occlusion || b.name.ends_with("_sail") {
        props.insert("occludes".into(), json!(false));
    }
    insert_face_rules(b, &mut props);
    let mut doc = Map::new();
    doc.insert("template".into(), json!(template));
    doc.insert("properties".into(), Value::Object(props));
    doc.insert("item".into(), json!(item));
    if b.name == "rose_quartz_lamp" {
        doc.insert(
            "state_light".into(),
            json!({
                "properties": ["powering"],
                "values": { "false": 0, "true": 15 }
            }),
        );
    }
    if b.name == "blaze_burner" {
        // BlazeBurnerBlock.getLight: 8 smouldering, 15 fading, kindled and seething, else 0.
        doc.insert(
            "state_light".into(),
            json!({
                "properties": ["blaze"],
                "values": {
                    "none": 0,
                    "smouldering": 8,
                    "fading": 15,
                    "kindled": 15,
                    "seething": 15
                }
            }),
        );
    }
    if b.name == "lit_blaze_burner" {
        // LitBlazeBurnerBlock.getLight: 12 regular, 9 soul.
        doc.insert(
            "state_light".into(),
            json!({
                "properties": ["flame_type"],
                "values": { "regular": 12, "soul": 9 }
            }),
        );
    }
    if b.name == "elevator_contact" {
        // ElevatorContactBlock.getLight: 10 while powering.
        doc.insert(
            "state_light".into(),
            json!({
                "properties": ["powering"],
                "values": { "false": 0, "true": 10 }
            }),
        );
    }
    if let Some(components) = crate::equipment::backtank_item(&b.name) {
        // The backtank's block item is Create's BacktankItem too: worn on the chest.
        doc.insert("components".into(), components);
    } else if b.stack != 64 && *item {
        doc.insert(
            "components".into(),
            json!({ "minecraft:max_stack_size": b.stack }),
        );
    }
    // A block item takes its template's rarity (the heavy core's is epic): Create's own, where
    // they differ (`Item.Properties.rarity`).
    let rarity = create_rarity(&b.name);
    if *item && template_rarity(template) != rarity {
        let components = doc
            .entry("components")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .expect("components are an object");
        components.insert("minecraft:rarity".into(), json!(rarity));
    }
    if *template == "minecraft:scaffolding" && b.name.ends_with("_scaffolding") {
        scaffolding_shapes(&mut doc);
    }
    let defaults = &runtime_defaults()[&b.name];
    let own = own.as_ref().and_then(Value::as_object).map(|o| {
        o.iter()
            .filter(|(key, _)| defaults.contains_key(*key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<Map<_, _>>()
    });
    let empty = Map::new();
    let (declared, default) = fork_states(template, own.as_ref().unwrap_or(&empty), defaults);
    if let Some(s) = shapes {
        doc.insert("shapes".into(), fork_shapes(template, &default, s));
    }
    if b.name == "belt" {
        // BeltBlock.getCollisionShape: BeltShapes.getCollisionShape (cut at 19 px) for what is
        // not riding the belt; the glue answers the whole outline to no entity and passengers.
        doc.insert("collision_shapes".into(), crate::shapes::belt_shapes().1);
    }
    if b.name == "track" {
        // TrackBlock.getCollisionShape: TRACK_COLLISION, nothing on a ramp.
        let collision = crate::shapes::track_shapes(&TRACK_SHAPES).1;
        doc.insert(
            "collision_shapes".into(),
            fork_shapes(template, &default, &collision),
        );
    }
    if b.name == "chute" {
        doc.insert("collision_shapes".into(), crate::shapes::chute_shapes().1);
    }
    if b.name == "factory_gauge" {
        // FactoryPanelBlockEntity.getShape publishes the active panels.
        doc.insert("shapes_from_block_entity".into(), json!(true));
        // FactoryPanelBlock.getCollisionShape: empty for entities.
        doc.insert("collision_shapes".into(), json!({ "default": [] }));
    }
    if let Some(collision) = own_collision(&b.name) {
        doc.insert(
            "collision_shapes".into(),
            fork_shapes(template, &default, &collision),
        );
    }
    if let Some((kind, collision)) = context_collision(&b.name) {
        let shapes = fork_shapes(template, &default, &collision);
        doc.insert("collision_context_shapes".into(), json!({ kind: shapes }));
    }
    if b.name == "crushing_wheel_controller" {
        // CrushingWheelControllerBlock.getCollisionShape:
        // CRUSHING_WHEEL_CONTROLLER_COLLISION (13 px from the facing side) to all but what the
        // controller holds or let out, which the glue lets through.
        doc.insert(
            "collision_shapes".into(),
            fork_shapes(
                template,
                &default,
                &crate::shapes::by_facing(&[[0., 3., 0., 16., 16., 16.]]),
            ),
        );
    }
    if b.name == "cart_assembler" {
        // CartAssemblerBlock.getShape (AllShapes.CART_ASSEMBLER: the top and the clamps across
        // the rail) to players, who also collide with CART_ASSEMBLER_PLAYER_COLLISION; dropped
        // items and mobs with a full block (`getCollisionShape`); minecarts keep the rail's.
        let by_rail = |ns: &[crate::shapes::Px], ew: &[crate::shapes::Px]| {
            let s = crate::shapes::by_property_values(
                "shape",
                &[("north_south", ns), ("east_west", ew)],
            );
            fork_shapes(template, &default, &s)
        };
        let outline = by_rail(
            &[[0., 12., 0., 16., 16., 16.], [-2., 0., 1., 18., 14., 15.]],
            &[[0., 12., 0., 16., 16., 16.], [1., 0., -2., 15., 14., 18.]],
        );
        let player = by_rail(
            &[[0., 0., 1., 16., 16., 15.]],
            &[[1., 0., 0., 15., 16., 16.]],
        );
        let full = by_rail(
            &[[0., 0., 0., 16., 16., 16.]],
            &[[0., 0., 0., 16., 16., 16.]],
        );
        doc.insert(
            "outline_context_shapes".into(),
            json!({ "player": outline }),
        );
        doc.insert(
            "collision_context_shapes".into(),
            json!({ "player": player, "item": full, "living": full }),
        );
    }
    if !declared.is_empty() {
        doc.insert("state_properties".into(), Value::Object(declared));
    }
    if !default.is_empty() {
        doc.insert("default_state".into(), Value::Object(default));
    }
    // `BlockStateBase.isValidSpawn` asks for a full top, which the game takes from the template.
    if !has_full_top(&b.name, &doc) {
        doc["properties"]["spawn_rule"] = json!("never");
    }
    Some(Value::Object(doc))
}

/// Whether a state of the block `doc` declares has a full top (`isFaceSturdy`). One that gives
/// no shape has its template's.
fn has_full_top(name: &str, doc: &Map<String, Value>) -> bool {
    fn any(shape: &Value) -> bool {
        if let Some(values) = shape.as_object() {
            return values.iter().any(|(key, v)| key != "properties" && any(v));
        }
        let boxes: Vec<[f64; 6]> =
            serde_json::from_value(shape.clone()).expect("a shape is a list of boxes");
        create_engine::shapes::face_full(&boxes, create_engine::kinetics::Dir::Up)
    }
    // `FluidTankBlock.getBlockSupportShape` is a full block.
    let tank = matches!(name, "fluid_tank" | "creative_fluid_tank");
    let shapes = doc.get("collision_shapes").or_else(|| doc.get("shapes"));
    tank || shapes.is_none_or(any)
}

/// The `getCollisionShape` of a block that has one beside its `getShape`.
fn own_collision(name: &str) -> Option<Value> {
    use crate::shapes::{by_facing, by_horizontal, fixed};
    Some(match name {
        // SeatBlock: AllShapes.SEAT_COLLISION to all but players.
        n if dyed(n, "seat").is_some() => fixed(&[[0., 0., 0., 16., 6., 16.]]),
        // SailBlock: AllShapes.SAIL_FRAME_COLLISION, open in the middle.
        "sail_frame" => by_facing(&[
            [0., 5., 0., 2., 9., 16.],
            [14., 5., 0., 16., 9., 16.],
            [2., 5., 0., 14., 9., 2.],
            [2., 5., 14., 14., 9., 16.],
        ]),
        // DeployerBlock: AllShapes.CASING_12PX, without the pole.
        "deployer" => by_facing(&[[0., 0., 0., 16., 12., 16.]]),
        // ControlsBlock: AllShapes.CONTROLS_COLLISION.
        "controls" => by_horizontal(&[[0., 0., 6., 16., 16., 16.]]),
        // ContraptionControlsBlock: AllShapes.CONTRAPTION_CONTROLS_COLLISION.
        "contraption_controls" => by_horizontal(&[
            [0., 0., 6., 2., 16., 16.],
            [14., 0., 6., 16., 16., 16.],
            [0., 0., 14., 16., 16., 16.],
            [0., 0., 7., 16., 12., 16.],
        ]),
        _ => return None,
    })
}

/// The kind of entity a block's `getCollisionShape` answers with a shape of its own, and the shape.
fn context_collision(name: &str) -> Option<(&'static str, Value)> {
    Some(match name {
        // SeatBlock: AllShapes.SEAT_COLLISION_PLAYERS.
        n if dyed(n, "seat").is_some() => (
            "player",
            crate::shapes::fixed(&[[0., 0., 0., 16., 3., 16.]]),
        ),
        // SchematicTableBlock: AllShapes.TABLE_POLE_SHAPE. To players only: Create's block is
        // `forceSolidOn`, which a declaration can't say (API_GAPS.md), and by so narrow a shape it
        // isn't solid, so item frames would fall off it.
        "schematic_table" => (
            "player",
            crate::shapes::fixed(&[[4., 0., 4., 12., 2., 12.], [5., 2., 5., 11., 14., 11.]]),
        ),
        "andesite_funnel" | "brass_funnel" => {
            let outline = crate::shapes::funnel();
            ("item", crate::shapes::funnel_for_items(&outline))
        }
        "andesite_belt_funnel" | "brass_belt_funnel" => ("item", crate::shapes::belt_funnel().1),
        _ => return None,
    })
}

/// The block tags `compile` writes (`data/create/tags/block/<name>.json`): the blocks of the Java
/// classes a face rule names by `instanceof` (`ConnectedGlassBlock`, `MetalScaffoldingBlock`).
pub const CLASS_TAGS: [(&str, &[&str]); 2] = [
    ("connected_glass", &["ConnectedGlassBlock", "WindowBlock"]),
    ("metal_scaffolding", &["MetalScaffoldingBlock"]),
];

/// Block tags of the pinned source that the pinned jar, which is older, doesn't have.
pub const SOURCE_TAGS: [&str; 2] = ["solid_crops", "water_wheel_planks"];

/// The members of a [`CLASS_TAGS`] tag among `all`: the declared blocks of its classes.
pub fn class_tag_members(all: &[CreateBlock], classes: &[&str]) -> Vec<String> {
    let mut members: Vec<String> = all
        .iter()
        .filter(|b| {
            b.java
                .class
                .as_deref()
                .is_some_and(|c| classes.contains(&c))
        })
        .map(|b| format!("create:{}", b.name))
        .collect();
    members.sort();
    members
}

/// Create's neighbour face rules as the declaration's data rules (`skip_rendering`,
/// `hides_neighbor_face`): `skipRendering` of the connected glass family, the framed and window
/// panes, the encased cogwheels and the metal ladders, and `hidesNeighborFace` of the metal
/// scaffolding. What reads a block entity (the copycats' material) isn't expressible and is left
/// out (API_GAPS.md); the metal ladder's sides beside a block that isn't solid are taken away at
/// mesh time by the mod (`decor::ladders::section_visibility`).
fn insert_face_rules(b: &CreateBlock, props: &mut Map<String, Value>) {
    let connected_glass = "#create:connected_glass";
    match b.java.class.as_deref() {
        // ConnectedGlassBlock.skipRendering: any connected glass beside it (which includes its own
        // block, the template's rule).
        Some("ConnectedGlassBlock") => {
            props.insert(
                "skip_rendering".into(),
                json!([{ "neighbor": connected_glass }]),
            );
        }
        // WindowBlock.skipRendering: its own block on every side; other connected glass on the
        // horizontal sides unless the window is translucent (`translucent` in AllPaletteBlocks:
        // the birch and weathered iron windows).
        Some("WindowBlock") => {
            let mut rules = vec![json!({ "neighbor": "self" })];
            if !matches!(b.name.as_str(), "birch_window" | "weathered_iron_window") {
                rules.push(json!({ "neighbor": connected_glass, "faces": "horizontal" }));
            }
            props.insert("skip_rendering".into(), Value::Array(rules));
        }
        // ConnectedGlassPaneBlock.skipRendering: above and below only against the identical
        // state; sideways IronBarsBlock's rule, which replaces the template's: both panes
        // connect toward each other.
        Some("ConnectedGlassPaneBlock") => {
            let mut rules = Vec::new();
            for (side, opposite) in [
                ("north", "south"),
                ("south", "north"),
                ("west", "east"),
                ("east", "west"),
            ] {
                rules.push(json!({
                    "neighbor": { "block": "self", "state": { (opposite): "true" } },
                    "state": { (side): "true" },
                    "faces": [side],
                }));
            }
            rules.push(json!({
                "neighbor": "self",
                "same": ["east", "north", "south", "waterlogged", "west"],
                "faces": "vertical",
            }));
            props.insert("skip_rendering".into(), Value::Array(rules));
        }
        // EncasedCogwheelBlock.skipRendering: its own block on the same axis.
        Some("EncasedCogwheelBlock") => {
            props.insert(
                "skip_rendering".into(),
                json!([{ "neighbor": "self", "same": ["axis"] }]),
            );
        }
        // MetalLadderBlock: no neighbour hides its faces (`supportsExternalFaceHiding`); its sides
        // are skipped beside air (the rest of `isAir() || !blocksMotion()` is the mod's), its top
        // below a `LadderBlock`.
        Some("MetalLadderBlock") => {
            let mut rules = vec![json!({ "faces": "horizontal", "facts": { "is_air": true } })];
            for ladder in [
                "minecraft:ladder",
                "create:andesite_ladder",
                "create:brass_ladder",
                "create:copper_ladder",
            ] {
                rules.push(json!({ "neighbor": ladder, "faces": ["up"] }));
            }
            props.insert("skip_rendering".into(), Value::Array(rules));
            props.insert("supports_external_face_hiding".into(), json!(false));
        }
        // MetalScaffoldingBlock.hidesNeighborFace: metal scaffolding beside it, horizontally,
        // except a bottomless one beside a bottom one.
        Some("MetalScaffoldingBlock") => {
            props.insert(
                "hides_neighbor_face".into(),
                json!([
                    {
                        "neighbor": { "tag": "create:metal_scaffolding", "state": { "bottom": "true" } },
                        "faces": "horizontal",
                    },
                    {
                        "neighbor": { "tag": "create:metal_scaffolding", "state": { "bottom": "false" } },
                        "state": { "bottom": "false" },
                        "faces": "horizontal",
                    },
                ]),
            );
        }
        _ => {}
    }
}

/// MetalScaffoldingBlock's shapes, declared: its outline is ScaffoldingBlock's `STABLE_SHAPE`
/// (with the bottom slab when `bottom`), and its collision is scaffolding's context-dependent
/// one (`ScaffoldingBlock.getCollisionShape`: solid only from above, unless descending), which
/// a declared block takes by `context_collision`.
fn scaffolding_shapes(doc: &mut Map<String, Value>) {
    let stable = json!([
        [0.0, 0.875, 0.0, 1.0, 1.0, 1.0],
        [0.0, 0.0, 0.0, 0.125, 1.0, 0.125],
        [0.875, 0.0, 0.0, 1.0, 1.0, 0.125],
        [0.0, 0.0, 0.875, 0.125, 1.0, 1.0],
        [0.875, 0.0, 0.875, 1.0, 1.0, 1.0]
    ]);
    let mut unstable = stable.clone();
    if let Value::Array(boxes) = &mut unstable {
        boxes.push(json!([0.0, 0.0, 0.0, 1.0, 0.125, 1.0]));
    }
    doc.insert(
        "shapes".into(),
        json!({ "properties": ["bottom"], "values": { "true": unstable }, "default": stable }),
    );
    doc.insert("context_collision".into(), json!("scaffolding"));
}

/// Vanilla 26.3's state properties of the templates blocks with properties of their own are
/// declared on: each with its default value (`registerDefaultState`) and all its values
/// (`StateDefinition`). The templates not listed have none (stone, glass, metal blocks, planks,
/// carpet).
/// A template property: its name, vanilla default and values.
type TemplateProperty = (&'static str, &'static str, &'static [&'static str]);

const TEMPLATE_PROPERTIES: &[(&str, &[TemplateProperty])] = &[
    (
        "minecraft:barrel",
        &[
            ("facing", "north", &DIRECTIONS),
            ("open", "false", &BOOLEANS),
        ],
    ),
    (
        "minecraft:bell",
        &[
            (
                "attachment",
                "floor",
                &["floor", "ceiling", "single_wall", "double_wall"],
            ),
            ("facing", "north", &HORIZONTAL),
            ("powered", "false", &BOOLEANS),
        ],
    ),
    (
        "minecraft:grindstone",
        &[
            ("face", "wall", &["floor", "wall", "ceiling"]),
            ("facing", "north", &HORIZONTAL),
        ],
    ),
    (
        "minecraft:heavy_core",
        &[("waterlogged", "false", &BOOLEANS)],
    ),
    (
        "minecraft:iron_chain",
        &[
            ("axis", "y", &["x", "y", "z"]),
            ("waterlogged", "false", &BOOLEANS),
        ],
    ),
    (
        "minecraft:iron_door",
        &[
            ("facing", "north", &HORIZONTAL),
            ("half", "lower", &["upper", "lower"]),
            ("hinge", "left", &["left", "right"]),
            ("open", "false", &BOOLEANS),
            ("powered", "false", &BOOLEANS),
        ],
    ),
    (
        "minecraft:lever",
        &[
            ("face", "wall", &["floor", "wall", "ceiling"]),
            ("facing", "north", &HORIZONTAL),
            ("powered", "false", &BOOLEANS),
        ],
    ),
    (
        "minecraft:powered_rail",
        &[
            ("powered", "false", &BOOLEANS),
            (
                "shape",
                "north_south",
                &[
                    "north_south",
                    "east_west",
                    "ascending_east",
                    "ascending_west",
                    "ascending_north",
                    "ascending_south",
                ],
            ),
            ("waterlogged", "false", &BOOLEANS),
        ],
    ),
    (
        "minecraft:quartz_pillar",
        &[("axis", "y", &["x", "y", "z"])],
    ),
    (
        "minecraft:repeater",
        &[
            ("delay", "1", &["1", "2", "3", "4"]),
            ("facing", "north", &HORIZONTAL),
            ("locked", "false", &BOOLEANS),
            ("powered", "false", &BOOLEANS),
        ],
    ),
    (
        "minecraft:stripped_spruce_wood",
        &[("axis", "y", &["x", "y", "z"])],
    ),
];

const BOOLEANS: [&str; 2] = ["true", "false"];
const HORIZONTAL: [&str; 4] = ["north", "south", "west", "east"];
const DIRECTIONS: [&str; 6] = ["north", "east", "south", "west", "up", "down"];

/// `template`'s own properties: name, vanilla default, values.
fn template_properties(
    template: &str,
) -> &'static [(&'static str, &'static str, &'static [&'static str])] {
    TEMPLATE_PROPERTIES
        .iter()
        .find(|(t, _)| *t == template)
        .map_or(&[][..], |(_, p)| *p)
}

/// A shape table selected by one property (`{"property": p, "values": {..}}`) in the content schema's form
/// (`{"properties": [p], "values": {..}}`). Where `p` is the template's and Create never sets
/// some of its values (a barrel template's `up` and `down` for a horizontal block), those
/// states still exist: they take the shape of the block's default value of `p`, as `default`,
/// since the loader wants every state covered.
pub fn fork_shapes(template: &str, default_state: &Map<String, Value>, shapes: &Value) -> Value {
    let Some(property) = shapes["property"].as_str() else {
        return shapes.clone();
    };
    let values = &shapes["values"];
    let mut out = json!({ "properties": [property], "values": values });
    if let Some(&(_, vanilla, all)) = template_properties(template)
        .iter()
        .find(|(k, _, _)| *k == property)
        && all.iter().any(|v| values.get(*v).is_none())
    {
        let default = default_state
            .get(property)
            .and_then(Value::as_str)
            .unwrap_or(vanilla);
        if let Some(shape) = values.get(default) {
            out["default"] = shape.clone();
        }
    }
    out
}

/// Defaults observed by enumerating `BuiltInRegistries.BLOCK` and calling
/// `defaultBlockState().getValues()` on Create 6.0.11, Minecraft 1.21.1,
/// NeoForge 21.1.219. No implementation sources or assets are inputs.
pub fn runtime_defaults() -> &'static BTreeMap<String, Map<String, Value>> {
    static DEFAULTS: std::sync::OnceLock<BTreeMap<String, Map<String, Value>>> =
        std::sync::OnceLock::new();
    DEFAULTS.get_or_init(|| serde_json::from_str(include_str!("default_states.json")).unwrap())
}

/// A block's proposed property domains (`{name: [values]}`) in the content schema's form
/// (`docs/modding/src/how-to/content-mods.md`): the properties its template lacks, typed
/// (`{"type": "boolean"}`, `{"type": "enum", "values": [..]}`), and its `default_state`: each
/// declared property's measured Create default. Inherited properties retain main's
/// existing value-list handling and partial template table. A template's own property is never declared again (the loader refuses it):
/// the block takes the template's values for it.
pub fn fork_states(
    template: &str,
    own: &Map<String, Value>,
    defaults: &Map<String, Value>,
) -> (Map<String, Value>, Map<String, Value>) {
    let on_template = template_properties(template);
    let (mut declared, mut default) = (Map::new(), Map::new());
    for (name, values) in own {
        let values: Vec<&str> = values
            .as_array()
            .map(|v| v.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if values.is_empty() {
            continue;
        }
        // A template property: overridden only where Create's runtime default isn't the template's.
        if let Some((_, vanilla, _)) = on_template.iter().find(|(k, _, _)| k == name) {
            if let Some(value) = defaults.get(name).and_then(Value::as_str)
                && value != *vanilla
            {
                assert!(
                    values.contains(&value),
                    "Create runtime default outside its domain: {name}={value}"
                );
                default.insert(name.clone(), json!(value));
            }
            continue;
        }
        let mut sorted = values.clone();
        sorted.sort_unstable();
        let kind = if sorted == ["false", "true"] {
            json!({ "type": "boolean" })
        } else {
            json!({ "type": "enum", "values": values })
        };
        declared.insert(name.clone(), kind);
        let value = defaults
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("missing Create runtime default: {name}"));
        assert!(
            values.contains(&value),
            "Create runtime default outside declared domain: {name}={value}"
        );
        default.insert(name.clone(), json!(value));
    }
    (declared, default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliding_doors_turn_as_doors_and_hide_when_not_visible() {
        let door = door_cases("brass_door");
        let cases = door["multipart"].as_array().unwrap();
        assert_eq!(cases.len(), 32);
        assert!(cases.iter().all(|c| c["when"]["visible"] == "true"));
        let find = |facing: &str, hinge: &str, open: &str| {
            cases
                .iter()
                .find(|c| {
                    c["when"]["facing"] == facing
                        && c["when"]["half"] == "upper"
                        && c["when"]["hinge"] == hinge
                        && c["when"]["open"] == open
                })
                .unwrap()["apply"]
                .clone()
        };
        assert_eq!(
            find("east", "left", "false"),
            json!({ "model": "create:block/brass_door/block_top" })
        );
        assert_eq!(find("north", "right", "true")["y"], json!(180));
        assert_eq!(find("south", "right", "true").get("y"), None);
    }

    #[test]
    fn sounds_follow_the_base_block_and_transformer() {
        let sound = |base: Option<&str>, transformer: Option<&str>, sound: Option<&str>| {
            let block = CreateBlock {
                name: "test".into(),
                props: Props::new(),
                hardness: 1.5,
                blast_resistance: 6.0,
                stack: 64,
                java: JavaFacts {
                    base: base.map(str::to_string),
                    transformer_base: transformer.map(str::to_string),
                    sound: sound.map(str::to_string),
                    ..JavaFacts::default()
                },
            };
            sound_block(&block)
        };
        // A chain's own sound, or the one a `BuilderTransformers` helper sets.
        assert_eq!(
            sound(None, None, Some("wood")),
            Some("minecraft:oak_planks")
        );
        assert_eq!(
            sound(None, Some("softMetal"), Some("netherite_block")),
            Some("minecraft:netherite_block")
        );
        // The base a helper starts from where it sets no sound of its own.
        assert_eq!(sound(None, Some("stone"), None), Some("minecraft:andesite"));
        assert_eq!(
            sound(None, Some("softMetal"), None),
            Some("minecraft:gold_block")
        );
        // A vanilla block's properties (`initialProperties(() -> Blocks.X)`) keep its sounds.
        assert_eq!(
            sound(Some("iron_block"), None, None),
            Some("minecraft:iron_block")
        );
        assert_eq!(
            sound(Some("deepslate"), None, None),
            Some("minecraft:deepslate")
        );
        assert_eq!(
            sound(Some("dispenser"), None, None),
            Some("minecraft:dispenser")
        );
        assert_eq!(sound(None, None, None), None);
    }

    fn pending_properties(doc: &Value, defaults: &Map<String, Value>) -> Vec<String> {
        let template = template_properties(doc["template"].as_str().unwrap());
        defaults
            .keys()
            .filter(|key| {
                doc["state_properties"].get(*key).is_none()
                    && !template.iter().any(|(name, _, _)| *name == key.as_str())
            })
            .cloned()
            .collect()
    }

    #[test]
    fn template_decisions_have_exact_pending_lists() {
        let expected: Value =
            serde_json::from_str(include_str!("pending_template_decisions.json")).unwrap();
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../create/data/create/sunrise/block");
        let mut unlisted = BTreeSet::new();
        for (name, defaults) in runtime_defaults() {
            if matches!(name.as_str(), "chocolate" | "honey") {
                continue;
            }
            let doc: Value =
                serde_json::from_slice(&fs::read(root.join(format!("{name}.json"))).unwrap())
                    .unwrap();
            if let Some(properties) = doc["state_properties"].as_object() {
                for property in properties.keys() {
                    assert_eq!(
                        doc["default_state"][property], defaults[property],
                        "{name}.{property}: declared default must come from Create runtime"
                    );
                }
            }
            unlisted.extend(
                pending_properties(&doc, defaults)
                    .into_iter()
                    .map(|property| format!("{name}.{property}")),
            );
            // Every template property the table knows defaults as Create's runtime has it.
            for (property, vanilla, _) in template_properties(doc["template"].as_str().unwrap()) {
                if let Some(runtime) = defaults.get(*property).and_then(Value::as_str) {
                    let actual = doc["default_state"][*property].as_str().unwrap_or(vanilla);
                    assert_eq!(actual, runtime, "{name}.{property}");
                }
            }
        }
        {
            let list = expected["unlisted_properties"].as_object().unwrap();
            assert_eq!(unlisted, list.keys().cloned().collect());
            assert_eq!(list.len(), 959);
            assert!(list.values().all(|reason| {
                reason
                    .as_str()
                    .unwrap()
                    .contains("owner's template-data decision")
            }));
        }
    }

    #[test]
    fn only_blocks_create_gives_no_shape_have_no_outline() {
        fn empty(shape: &Value) -> bool {
            shape["default"].as_array().is_some_and(Vec::is_empty)
                || shape["values"].as_object().is_some_and(|values| {
                    values
                        .values()
                        .any(|boxes| boxes.as_array().is_some_and(Vec::is_empty))
                })
        }
        let dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../create/data/create/sunrise/block");
        let mut without: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                let doc: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
                empty(&doc["shapes"])
            })
            .map(|path| path.file_stem().unwrap().to_str().unwrap().to_string())
            .collect();
        without.sort();
        // `FakeTrackBlock.getShape` and `MinecartAnchorBlock.getShape` are `Shapes.empty()`.
        assert_eq!(without, ["fake_track", "minecart_anchor"]);
    }

    #[test]
    fn glowing_blocks_emit_create_s_light() {
        let light = |name: &str| declare(name, (3.0, 6.0, 64))["properties"]["light"].clone();
        assert_eq!(light("experience_block"), json!(15));
        assert_eq!(light("refined_radiance_casing"), json!(12));

        let state_light = |name: &str| declare(name, (3.0, 6.0, 64))["state_light"].clone();
        assert_eq!(
            state_light("blaze_burner"),
            json!({
                "properties": ["blaze"],
                "values": {
                    "none": 0, "smouldering": 8, "fading": 15, "kindled": 15, "seething": 15
                }
            })
        );
        assert_eq!(
            state_light("lit_blaze_burner"),
            json!({
                "properties": ["flame_type"],
                "values": { "regular": 12, "soul": 9 }
            })
        );
        assert_eq!(
            state_light("elevator_contact"),
            json!({
                "properties": ["powering"],
                "values": { "false": 0, "true": 10 }
            })
        );
    }

    #[test]
    fn create_s_saw_and_drill_occlude_their_neighbours() {
        for name in ["mechanical_saw", "mechanical_drill"] {
            let doc = declare(name, (1.5, 6.0, 64));
            assert_eq!(doc["properties"].get("occludes"), None, "{name}");
        }
    }

    #[test]
    fn blocks_create_registers_without_an_item_have_none() {
        for name in [
            "large_bogey",
            "small_bogey",
            "lit_blaze_burner",
            "mechanical_piston_head",
        ] {
            assert_eq!(
                declare(name, (3.0, 6.0, 64))["item"],
                json!(false),
                "{name}"
            );
        }
    }

    /// `AllShapes.PLACARD` and `CLIPBOARD_*`: their blocks are solid, unlike the lever they are
    /// placed as, so a structure can set them down where a block stands.
    #[test]
    fn placards_and_clipboards_are_solid_on_every_face() {
        let dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../create/data/create/sunrise/block");
        for (name, floor, east_wall) in [
            (
                "placard",
                [0.125, 0.0, 0.125, 0.875, 0.1875, 0.875],
                [0.0, 0.125, 0.125, 0.1875, 0.875, 0.875],
            ),
            (
                "clipboard",
                [0.1875, 0.0, 0.0625, 0.8125, 0.0625, 0.9375],
                [0.0, 0.0625, 0.1875, 0.0625, 0.9375, 0.8125],
            ),
        ] {
            let path = dir.join(format!("{name}.json"));
            let doc: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert!(doc.get("collision_shapes").is_none(), "{name}");
            let shapes = doc["shapes"]["values"].as_object().unwrap();
            assert_eq!(shapes.len(), 12, "{name}");
            assert_eq!(shapes["floor,north"], json!([floor]), "{name}");
            assert_eq!(shapes["wall,east"], json!([east_wall]), "{name}");
        }
    }

    /// Each `getCollisionShape` that differs from its block's `getShape`.
    #[test]
    fn blocks_collide_as_create_s_do_beside_their_outline() {
        let read = |name: &str| -> Value {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                "../../create/data/create/sunrise/block/{name}.json"
            ));
            serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
        };
        // How high the boxes over the middle of the floor reach, none for a hole.
        let top = |boxes: &Value| {
            let boxes = boxes.as_array().unwrap().iter();
            let at = |b: &Value, i: usize| b[i].as_f64().unwrap();
            boxes
                .filter(|b| at(b, 0) < 0.5 && at(b, 3) > 0.5 && at(b, 2) < 0.5 && at(b, 5) > 0.5)
                .map(|b| at(b, 4) * 16.0)
                .reduce(f64::max)
        };
        for color in ["white", "black"] {
            let seat = read(&format!("{color}_seat"));
            assert_eq!(top(&seat["shapes"]["values"]["false"]), Some(8.0));
            assert_eq!(top(&seat["collision_shapes"]["default"]), Some(6.0));
            let player = &seat["collision_context_shapes"]["player"];
            assert_eq!(top(&player["default"]), Some(3.0));
        }
        for (name, key, outline, collision) in [
            ("sail_frame", "up", Some(9.0), None),
            ("deployer", "up", Some(16.0), Some(12.0)),
            ("controls", "north", Some(16.0), Some(16.0)),
            ("contraption_controls", "north", Some(12.0), Some(12.0)),
            ("crushing_wheel_controller", "down", Some(16.0), Some(13.0)),
        ] {
            let doc = read(name);
            let of = |shapes: &Value| {
                let turned = &shapes["values"][key];
                top(if turned.is_null() {
                    &shapes["default"]
                } else {
                    turned
                })
            };
            assert_eq!(of(&doc["shapes"]), outline, "{name}");
            assert_eq!(of(&doc["collision_shapes"]), collision, "{name}");
        }
        let table = read("schematic_table");
        assert!(table.get("collision_shapes").is_none());
        let pole = &table["collision_context_shapes"]["player"]["default"];
        assert_eq!(top(pole), Some(14.0));
        assert_eq!(pole[1][0], json!(0.3125));
        for name in ["andesite_funnel", "brass_funnel"] {
            let item = &read(name)["collision_context_shapes"]["item"]["values"];
            assert_eq!(item["north"], json!([[0.0, 0.0, 0.75, 1.0, 1.0, 1.0]]));
        }
        let controller = read("crushing_wheel_controller");
        assert_eq!(controller["properties"]["replaceable"], json!(false));
        assert!(controller.get("collision_context_shapes").is_none());
        for name in ["fluid_tank", "creative_fluid_tank"] {
            assert_eq!(read(name)["properties"]["dynamic_light"], json!(true));
        }
    }

    #[test]
    fn a_ramp_of_track_has_an_outline_and_no_collision() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../create/data/create/sunrise/block/track.json");
        let doc: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        for shape in TRACK_SHAPES {
            let outline = doc["shapes"]["values"][shape].as_array().unwrap();
            let collision = &doc["collision_shapes"]["values"][shape];
            assert!(!outline.is_empty(), "{shape}");
            if ["an", "as", "ae", "aw"].contains(&shape) {
                assert_eq!(*collision, json!([]), "{shape}");
            } else {
                assert_eq!(
                    *collision,
                    json!([[0.0, 0.0, 0.0, 1.0, 0.125, 1.0]]),
                    "{shape}"
                );
            }
        }
    }

    #[test]
    fn no_mob_spawns_on_a_block_without_a_full_top() {
        let rule = |name: &str| {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                "../../create/data/create/sunrise/block/{name}.json"
            ));
            let doc: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            doc["properties"].get("spawn_rule").cloned()
        };
        for name in ["track", "belt", "depot", "fluid_pipe", "shaft", "red_sail"] {
            assert_eq!(rule(name), Some(json!("never")), "{name}");
        }
        // A casing's top is full, a chute's in some states, and a tank's support shape.
        for name in [
            "brass_casing",
            "chute",
            "fluid_tank",
            "andesite_scaffolding",
        ] {
            assert_eq!(rule(name), None, "{name}");
        }
    }

    #[test]
    fn a_girder_has_the_shape_it_runs_in() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../create/data/create/sunrise/block/metal_girder.json");
        let doc: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let values = &doc["shapes"]["values"];
        assert_eq!(doc["shapes"]["properties"], json!(["x", "z"]));
        assert_eq!(
            values["false,false"],
            json!([[0.25, 0.0, 0.25, 0.75, 1.0, 0.75]])
        );
        assert_eq!(
            values["true,false"],
            json!([[0.0, 0.125, 0.25, 1.0, 0.875, 0.75]])
        );
        assert_eq!(
            values["false,true"],
            json!([[0.25, 0.125, 0.0, 0.75, 0.875, 1.0]])
        );
        assert_eq!(values["true,true"].as_array().map(Vec::len), Some(3));
    }

    #[test]
    fn a_no_occlusion_block_hides_no_face_of_the_block_under_it() {
        // `AllBlocks.TRACK`'s `noOcclusion`, with shapes of its own: the block under it shows
        // between the ties.
        let block = |no_occlusion| CreateBlock {
            name: "track".into(),
            props: Props::new(),
            hardness: 0.8,
            blast_resistance: 0.8,
            stack: 64,
            java: JavaFacts {
                no_occlusion,
                ..JavaFacts::default()
            },
        };
        let declared = |b: &CreateBlock| declaration(b, &decide(b, &BTreeMap::new())).unwrap();
        assert_eq!(
            declared(&block(true))["properties"]["occludes"],
            json!(false)
        );
        assert!(
            declared(&block(false))["properties"]
                .get("occludes")
                .is_none()
        );
        // A dyed sail: `DYED_SAILS`' lambda sets `noOcclusion` for every colour, and no
        // literal block name marks it.
        let sail = CreateBlock {
            name: "red_sail".into(),
            ..block(false)
        };
        assert_eq!(declared(&sail)["properties"]["occludes"], json!(false));
        assert_eq!(declared(&sail)["item"], true);

        // The committed declarations, one for each way Create sets `noOcclusion`: in the chain
        // (the track, a chute), a sail's family, a `BuilderTransformers` method (a bogey, a
        // copycat, a belt tunnel, a bell, a packager), and `noCollission` with it (fake track).
        for name in [
            "track",
            "chute",
            "red_sail",
            "small_bogey",
            "copycat_panel",
            "andesite_tunnel",
            "peculiar_bell",
            "packager",
            "fake_track",
        ] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                "../../create/data/create/sunrise/block/{name}.json"
            ));
            let doc: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(doc["properties"]["occludes"], json!(false), "{name}");
        }
    }

    #[test]
    fn declared_defaults_do_not_depend_on_domain_order() {
        let defaults = &runtime_defaults()["encased_chain_drive"];
        let own = json!({"axis": ["x", "y", "z"], "axis_along_first": ["false", "true"], "part": ["none", "start", "middle", "end"]});
        let mut reordered = own.clone();
        reordered["axis_along_first"]
            .as_array_mut()
            .unwrap()
            .reverse();
        reordered["part"].as_array_mut().unwrap().reverse();
        let (_, a) = fork_states(
            "minecraft:quartz_pillar",
            own.as_object().unwrap(),
            defaults,
        );
        let (_, b) = fork_states(
            "minecraft:quartz_pillar",
            reordered.as_object().unwrap(),
            defaults,
        );
        assert_eq!(a, b);
        assert_eq!(a["axis_along_first"], "true");
        // Create's runtime axis is y, the pillar template's: no override.
        assert!(a.get("axis").is_none());
    }

    #[test]
    fn every_default_state_key_exists_on_declared_block() {
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../create/data/create/sunrise/block");
        let pending: Value =
            serde_json::from_str(include_str!("pending_template_decisions.json")).unwrap();
        for entry in fs::read_dir(root).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_stem().unwrap().to_str().unwrap();
            let doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            fn check_shape(value: &Value, exists: &impl Fn(&str) -> bool, name: &str) {
                match value {
                    Value::Object(object) => {
                        if let Some(properties) = object.get("properties").and_then(Value::as_array)
                        {
                            for property in properties {
                                let property = property.as_str().unwrap();
                                assert!(
                                    exists(property),
                                    "{name}: shape refers to absent property {property}"
                                );
                            }
                        }
                        for child in object.values() {
                            check_shape(child, exists, name);
                        }
                    }
                    Value::Array(array) => {
                        for child in array {
                            check_shape(child, exists, name);
                        }
                    }
                    _ => {}
                }
            }
            let inherited = template_properties(doc["template"].as_str().unwrap());
            for shape in [
                "shapes",
                "collision_shapes",
                "outline_context_shapes",
                "collision_context_shapes",
            ] {
                check_shape(
                    &doc[shape],
                    &|key| {
                        doc["state_properties"].get(key).is_some()
                            || inherited.iter().any(|(property, _, _)| *property == key)
                            // Main's partial table cannot validate these existing shape
                            // selectors. Track the Create runtime property explicitly
                            // pending the owner's decision; never allow it as a default.
                            || runtime_defaults().get(name).is_some_and(|defaults| defaults.contains_key(key))
                                && pending["unlisted_properties"].get(format!("{name}.{key}")).is_some()
                    },
                    name,
                );
            }
            if let Some(values) = doc["default_state"].as_object() {
                for (key, value) in values {
                    assert!(
                        doc["state_properties"].get(key).is_some()
                            || inherited.iter().any(|(property, _, _)| *property == key),
                        "create:{name}: default_state key {key} does not exist on {}",
                        doc["template"]
                    );
                    if let Some((_, _, domain)) =
                        inherited.iter().find(|(property, _, _)| *property == key)
                    {
                        assert!(
                            domain.contains(&value.as_str().unwrap()),
                            "{name}.{key}: invalid inherited default"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn shape_tables_cover_the_template_s_values_create_never_sets() {
        let shapes = json!({ "property": "facing", "values": {
            "north": [[0.0, 0.0, 0.0, 1.0, 1.0, 0.5]], "south": [[0.0, 0.0, 0.5, 1.0, 1.0, 1.0]],
            "west": [[0.0, 0.0, 0.0, 0.5, 1.0, 1.0]], "east": [[0.5, 0.0, 0.0, 1.0, 1.0, 1.0]] } });
        let default = json!({ "facing": "south" });
        let out = fork_shapes("minecraft:barrel", default.as_object().unwrap(), &shapes);
        assert_eq!(out["properties"], json!(["facing"]));
        assert_eq!(out["default"], shapes["values"]["south"]);
        // A template without the property: the table already covers every state.
        let out = fork_shapes("minecraft:stone", &Map::new(), &shapes);
        assert!(out.get("default").is_none());
    }

    #[test]
    fn own_states_take_the_fork_s_form_without_the_template_s() {
        let own = json!({
            "axis": ["x", "y", "z"],
            "powered": ["false", "true"],
            "part": ["none", "start", "middle", "end"],
            "top_shaft": ["true", "false"],
        });
        let (declared, default) = fork_states(
            "minecraft:quartz_pillar",
            own.as_object().unwrap(),
            json!({"powered":"false", "part":"none", "top_shaft":"true"})
                .as_object()
                .unwrap(),
        );
        assert_eq!(
            Value::Object(declared),
            json!({
                "powered": { "type": "boolean" },
                "part": { "type": "enum", "values": ["none", "start", "middle", "end"] },
                "top_shaft": { "type": "boolean" },
            })
        );
        // `axis` is the pillar's: overridden only by a Create runtime default that differs.
        assert_eq!(
            Value::Object(default),
            json!({ "powered": "false", "part": "none", "top_shaft": "true" })
        );
    }

    #[test]
    fn copper_shingles_and_tiles_take_the_cut_copper_of_their_age_and_shape() {
        assert_eq!(
            copper_template("copper_shingles"),
            Some("minecraft:cut_copper")
        );
        assert_eq!(
            copper_template("exposed_copper_tile_slab"),
            Some("minecraft:exposed_cut_copper_slab")
        );
        assert_eq!(
            copper_template("waxed_weathered_copper_shingle_stairs"),
            Some("minecraft:waxed_weathered_cut_copper_stairs")
        );
        assert_eq!(
            copper_template("oxidized_copper_tiles"),
            Some("minecraft:oxidized_cut_copper")
        );
        assert_eq!(copper_template("copper_backtank"), None);
    }

    #[test]
    fn partials_turn_to_every_face() {
        // shaft_half points south: west is y 90, north y 180, up x 90.
        assert_eq!(rotation("south", "south"), (0, 0));
        assert_eq!(rotation("south", "west"), (0, 90));
        assert_eq!(rotation("south", "north"), (0, 180));
        assert_eq!(rotation("south", "up"), (90, 0));
        assert_eq!(rotation("south", "down"), (270, 0));
        // A model pointing north: east is y 90, up is x 270 (as the observer's model).
        assert_eq!(rotation("north", "east"), (0, 90));
        assert_eq!(rotation("north", "up"), (270, 0));
        assert_eq!(rotation("north", "down"), (90, 0));
        // A model pointing up (the water wheel's axle).
        assert_eq!(rotation("up", "north"), (90, 0));
        assert_eq!(rotation("up", "east"), (90, 90));
        assert_eq!(rotation("up", "down"), (180, 0));
    }

    /// A block's state count from its own properties as Create defines them (before
    /// `fork_states` leaves out its template's) and its default (each property's first value).
    fn states_and_default(doc: &Value) -> (usize, Vec<(String, String)>) {
        let props = doc[OWN].as_object().expect("own properties");
        let count = props
            .values()
            .map(|v| v.as_array().unwrap().len())
            .product();
        let default = props
            .iter()
            .map(|(k, v)| (k.clone(), v[0].as_str().unwrap().to_owned()))
            .collect();
        (count, default)
    }

    /// Where `declare` keeps the block's own properties as Create defines them.
    const OWN: &str = "test:own";

    fn declare(name: &str, info: (f64, f64, u32)) -> Value {
        let b = CreateBlock {
            name: name.into(),
            props: Props::new(),
            hardness: info.0,
            blast_resistance: info.1,
            stack: info.2,
            java: JavaFacts::default(),
        };
        let d = decide(&b, &BTreeMap::new());
        let mut doc = declaration(&b, &d).unwrap_or_else(|| panic!("{name}: {d:?}"));
        if let Decision::Declared { own: Some(own), .. } = &d {
            doc[OWN] = own.clone();
        }
        doc
    }

    fn pairs(p: &[(&str, &str)]) -> Vec<(String, String)> {
        p.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn fluid_blocks_have_create_states_and_defaults() {
        type Expect<'a> = (&'a str, usize, &'a [(&'a str, &'a str)], bool);
        let expect: [Expect; 8] = [
            (
                "fluid_valve",
                48,
                &[
                    ("axis_along_first", "false"),
                    ("enabled", "false"),
                    ("facing", "down"),
                    ("waterlogged", "false"),
                ],
                true,
            ),
            (
                "smart_fluid_pipe",
                24,
                &[
                    ("face", "floor"),
                    ("facing", "north"),
                    ("waterlogged", "false"),
                ],
                true,
            ),
            (
                "glass_fluid_pipe",
                12,
                &[("alt", "false"), ("axis", "y"), ("waterlogged", "false")],
                false,
            ),
            (
                "encased_fluid_pipe",
                64,
                &[
                    ("down", "false"),
                    ("east", "false"),
                    ("north", "false"),
                    ("south", "false"),
                    ("up", "false"),
                    ("west", "false"),
                ],
                false,
            ),
            ("hose_pulley", 4, &[("facing", "north")], true),
            (
                "creative_fluid_tank",
                24,
                &[("bottom", "true"), ("shape", "window"), ("top", "true")],
                true,
            ),
            (
                "steam_whistle",
                48,
                &[
                    ("facing", "north"),
                    ("powered", "false"),
                    ("size", "medium"),
                    ("wall", "false"),
                ],
                true,
            ),
            (
                "steam_whistle_extension",
                9,
                &[("shape", "single"), ("size", "medium")],
                false,
            ),
        ];
        for (name, count, default, item) in expect {
            let doc = declare(name, (3.0, 6.0, 64));
            assert_eq!(
                doc["properties"]["sounds"], "minecraft:copper_block",
                "{name}"
            );
            assert_eq!(states_and_default(&doc), (count, pairs(default)), "{name}");
            assert_eq!(doc["item"], item, "{name}");
        }
    }

    #[test]
    fn gap_two_blocks_have_their_own_states_and_create_defaults() {
        // ValveHandleBlock: facing (any() is down) and waterlogged; copper's properties.
        for name in ["copper_valve_handle", "black_valve_handle"] {
            let doc = declare(name, (3.0, 6.0, 64));
            assert_eq!(doc["template"], "minecraft:heavy_core");
            assert_eq!(doc["properties"]["sounds"], "minecraft:copper_block");
            assert_eq!(doc["properties"]["requires_tool"], true);
            assert_eq!(doc["item"], true);
            assert_eq!(doc["shapes"]["properties"][0], "facing");
            assert_eq!(
                states_and_default(&doc),
                (12, pairs(&[("facing", "down"), ("waterlogged", "false")]))
            );
        }
        // SlidingDoorBlock: DoorBlock's five properties and `visible`, 128 states.
        let doc = declare("train_door", (3.0, 6.0, 64));
        assert_eq!(doc["template"], "minecraft:iron_door");
        assert_eq!(doc["properties"]["sounds"], "minecraft:netherite_block");
        assert_eq!(doc["properties"]["hardness"], 3.0);
        assert_eq!(doc["properties"]["explosion_resistance"], 6.0);
        assert_eq!(
            states_and_default(&doc),
            (
                128,
                pairs(&[
                    ("facing", "north"),
                    ("half", "lower"),
                    ("hinge", "left"),
                    ("open", "false"),
                    ("powered", "false"),
                    ("visible", "true"),
                ])
            )
        );
        assert_eq!(
            declare("framed_glass_door", (3.0, 6.0, 64))["properties"]["sounds"],
            "minecraft:glass"
        );
        // ToolboxBlock: a barrel's container, horizontal facing and waterlogged.
        let doc = declare("red_toolbox", (2.0, 2.0, 64));
        assert_eq!(doc["template"], "minecraft:barrel");
        assert_eq!(doc["properties"]["sounds"], "minecraft:oak_planks");
        assert_eq!(doc["properties"]["requires_tool"], false);
        assert_eq!(
            states_and_default(&doc),
            (8, pairs(&[("facing", "north"), ("waterlogged", "false")]))
        );
        // PostboxBlock: facing and open are the barrel template's; waterlogged is its own.
        let doc = declare("lime_postbox", (2.0, 2.0, 64));
        assert_eq!(doc["template"], "minecraft:barrel");
        assert_eq!(
            states_and_default(&doc),
            (
                16,
                pairs(&[
                    ("facing", "north"),
                    ("open", "false"),
                    ("waterlogged", "false")
                ])
            )
        );
        // NixieTubeBlock: floor by default, light 5; only the orange one has an item.
        let doc = declare("nixie_tube", (3.0, 6.0, 64));
        assert_eq!(doc["properties"]["light"], 5);
        assert_eq!(doc["item"], true);
        assert_eq!(
            states_and_default(&doc),
            (
                32,
                pairs(&[
                    ("double_face", "floor"),
                    ("facing", "north"),
                    ("waterlogged", "false")
                ])
            )
        );
        let doc = declare("blue_nixie_tube", (3.0, 6.0, 1));
        assert_eq!(doc["item"], false);
        assert!(doc.get("components").is_none());
        // Copycats: drawn by their block entity, Create's states and defaults.
        let doc = declare("copycat_step", (3.0, 6.0, 64));
        assert_eq!(doc["properties"]["render_shape"], "ENTITYBLOCK_ANIMATED");
        assert_eq!(
            states_and_default(&doc),
            (
                16,
                vec![
                    ("facing".into(), "south".into()),
                    ("half".into(), "bottom".into()),
                    ("waterlogged".into(), "false".into())
                ]
            )
        );
        // STEP_TOP facing south: z 8..16, y 8..16.
        assert_eq!(
            doc["shapes"]["values"]["south,top"][0],
            json!([0.0, 0.5, 0.5, 1.0, 1.0, 1.0])
        );
        let doc = declare("copycat_panel", (3.0, 6.0, 64));
        assert_eq!(doc["properties"]["render_shape"], "ENTITYBLOCK_ANIMATED");
        assert_eq!(doc["properties"]["dynamic_light"], true);
        assert_eq!(states_and_default(&doc).0, 12);
        assert_eq!(
            doc["shapes"]["values"]["north"][0],
            json!([0.0, 0.0, 0.8125, 1.0, 1.0, 1.0])
        );
        let doc = declare("copycat_bars", (0.0, 0.0, 1));
        assert_eq!(doc["item"], false);
        assert!(doc["properties"].get("render_shape").is_none());
    }

    /// With Create's generated data beside the port: every valve handle, sliding door, toolbox,
    /// postbox and nixie tube is declared, with their state counts.
    #[test]
    fn create_data_declares_the_gap_two_families() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let generated = root.join("src/generated/resources");
        if !generated.is_dir() {
            return;
        }
        let java = crate::java::read_all(&root.join("src/main/java"));
        let all = read_blocks(&generated, &java);
        let mut states = BTreeMap::<&str, (usize, usize)>::new();
        for b in &all {
            let family = ["valve_handle", "_door", "toolbox", "postbox", "nixie_tube"]
                .into_iter()
                .find(|f| b.name.ends_with(f) && !b.name.contains("trapdoor"));
            let Some(family) = family else { continue };
            let d = decide(b, &BTreeMap::new());
            let doc = declaration(b, &d).unwrap_or_else(|| panic!("{}: {d:?}", b.name));
            let e = states.entry(family).or_default();
            e.0 += 1;
            e.1 += states_and_default(&doc).0;
        }
        assert_eq!(states["valve_handle"], (17, 204));
        assert_eq!(states["_door"], (5, 640));
        assert_eq!(states["toolbox"], (16, 128));
        assert_eq!(states["postbox"], (16, 256));
        assert_eq!(states["nixie_tube"], (16, 512));
    }

    /// Create's face rules reach the declaration by Java class, and the tags they name hold the
    /// blocks of those classes.
    #[test]
    fn face_rules_follow_the_java_class() {
        let block = |name: &str, class: &str| CreateBlock {
            name: name.into(),
            props: Props::new(),
            hardness: 0.3,
            blast_resistance: 0.3,
            stack: 64,
            java: JavaFacts {
                class: Some(class.into()),
                ..JavaFacts::default()
            },
        };
        let rules = |name: &str, class: &str, key: &str| {
            let mut props = Map::new();
            insert_face_rules(&block(name, class), &mut props);
            props.get(key).cloned()
        };
        assert_eq!(
            rules("framed_glass", "ConnectedGlassBlock", "skip_rendering"),
            Some(json!([{ "neighbor": "#create:connected_glass" }]))
        );
        // Windows hide other connected glass sideways, unless translucent.
        assert_eq!(
            rules("oak_window", "WindowBlock", "skip_rendering")
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            rules("birch_window", "WindowBlock", "skip_rendering"),
            Some(json!([{ "neighbor": "self" }]))
        );
        assert_eq!(
            rules(
                "framed_glass_pane",
                "ConnectedGlassPaneBlock",
                "skip_rendering"
            )
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
            5
        );
        assert_eq!(
            rules("tiled_glass_pane", "GlassPaneBlock", "skip_rendering"),
            None
        );
        assert_eq!(
            rules(
                "andesite_scaffolding",
                "MetalScaffoldingBlock",
                "hides_neighbor_face"
            )
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
            2
        );
        let ladder = rules("brass_ladder", "MetalLadderBlock", "skip_rendering").unwrap();
        assert_eq!(
            ladder[0],
            json!({ "faces": "horizontal", "facts": { "is_air": true } })
        );
        assert_eq!(
            ladder[1],
            json!({ "neighbor": "minecraft:ladder", "faces": ["up"] })
        );
        assert_eq!(ladder.as_array().unwrap().len(), 5);
        assert_eq!(
            rules(
                "brass_ladder",
                "MetalLadderBlock",
                "supports_external_face_hiding"
            ),
            Some(json!(false))
        );
        let all = [
            block("oak_window", "WindowBlock"),
            block("framed_glass", "ConnectedGlassBlock"),
            block("tiled_glass", "TransparentBlock"),
        ];
        assert_eq!(
            class_tag_members(&all, CLASS_TAGS[0].1),
            ["create:framed_glass", "create:oak_window"]
        );
    }

    /// The decorative and kinetic blocks ported with their glue: Create's states and defaults.
    #[test]
    fn decorative_and_kinetic_blocks_take_create_s_states() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let generated = root.join("src/generated/resources");
        if !generated.is_dir() {
            return;
        }
        let java = crate::java::read_all(&root.join("src/main/java"));
        let all = read_blocks(&generated, &java);
        let doc = |n: &str| {
            let b = all.iter().find(|b| b.name == n).unwrap();
            let d = decide(b, &BTreeMap::new());
            declaration(b, &d).unwrap_or_else(|| panic!("{n}: {d:?}"))
        };
        let expect = [
            // GirderBlock: X, Z, TOP, BOTTOM, AXIS (y), WATERLOGGED.
            ("metal_girder", 96, vec![("axis", "y"), ("x", "false")]),
            ("metal_girder_encased_shaft", 16, vec![("axis", "x")]),
            ("metal_bracket", 36, vec![("type", "pipe")]),
            ("radial_chassis", 48, vec![("axis", "y")]),
            (
                "large_water_wheel",
                6,
                vec![("axis", "y"), ("extension", "false")],
            ),
            ("water_wheel_structure", 6, vec![("facing", "down")]),
            ("flywheel", 3, vec![("axis", "y")]),
            ("placard", 48, vec![("face", "floor"), ("facing", "north")]),
            (
                "desk_bell",
                24,
                vec![("facing", "up"), ("powered", "false")],
            ),
            ("peculiar_bell", 32, vec![("attachment", "floor")]),
            ("clipboard", 48, vec![("written", "false")]),
            ("item_hatch", 16, vec![("open", "false")]),
            ("white_table_cloth", 2, vec![("entity", "false")]),
            ("cardboard_block", 2, vec![("axis", "x")]),
            ("creative_crate", 6, vec![("facing", "down")]),
        ];
        for (n, count, defaults) in expect {
            let d = doc(n);
            let (c, def) = states_and_default(&d);
            assert_eq!(c, count, "{n}");
            for (k, v) in defaults {
                assert!(def.contains(&(k.to_owned(), v.to_owned())), "{n}: {k}");
            }
        }
        assert_eq!(
            doc("turntable")["properties"]["render_shape"],
            "ENTITYBLOCK_ANIMATED"
        );
        assert_eq!(states_and_default(&doc("turntable")).0, 1);
        assert_eq!(doc("lime_seat")["shapes"]["values"]["false"][0][4], 0.5);
        // Carts run on controller rails: a rail template.
        assert_eq!(doc("controller_rail")["template"], "minecraft:powered_rail");
        assert_eq!(doc("water_wheel_structure")["item"], false);
        assert_eq!(doc("metal_girder_encased_shaft")["item"], false);
        assert_eq!(doc("haunted_bell")["template"], "minecraft:bell");
    }

    #[test]
    fn reads_variant_and_multipart_properties() {
        let v = json!({"variants": {"axis=x": {}, "axis=y": {}}});
        assert_eq!(
            blockstate_props(&v)["axis"].iter().collect::<Vec<_>>(),
            ["x", "y"]
        );
        let m = json!({"multipart": [{"when": {"OR": [{"north": "true"}, {"up": "low|tall"}]}}]});
        let p = blockstate_props(&m);
        assert_eq!(p["up"].len(), 2);
        assert!(p.contains_key("north"));
    }

    /// A block's declaration carries the piston push reaction Create's Java gives it, from its
    /// chain or through its class; with Create's checkout beside the port, the blocks that
    /// answer anything but `NORMAL` are those.
    #[test]
    fn declarations_carry_create_s_piston_push_reactions() {
        let block = |name: &str, push_reaction| CreateBlock {
            name: name.into(),
            props: Props::new(),
            hardness: 1.5,
            blast_resistance: 6.0,
            stack: 64,
            java: JavaFacts {
                push_reaction,
                ..JavaFacts::default()
            },
        };
        let declared = |b: &CreateBlock| declaration(b, &decide(b, &BTreeMap::new())).unwrap();
        assert_eq!(
            declared(&block("rope", Some("IMMOVEABLE")))["properties"]["push_reaction"],
            "IMMOVEABLE"
        );
        assert_eq!(
            declared(&block("gearbox", Some("PUSH")))["properties"]["push_reaction"],
            "PUSH"
        );
        assert!(
            declared(&block("andesite_casing", None))["properties"]
                .get("push_reaction")
                .is_none()
        );
        // On a template vanilla lets no piston move or has break, Create's own base answers.
        let on = |name: &str, base: &str| {
            let mut b = block(name, None);
            b.java.base = Some(base.into());
            let props = &declared(&b)["properties"];
            props.get("push_reaction").cloned().unwrap_or_default()
        };
        assert_eq!(on("stock_link", "softMetal"), "PUSH_PULL");
        assert_eq!(on("factory_gauge", "copperMetal"), "PUSH_PULL");
        assert_eq!(on("clipboard", "wooden"), "PUSH_PULL");
        assert_eq!(on("analog_lever", "lever"), Value::Null);

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        if !root.join("src/generated/resources").is_dir() {
            return;
        }
        let java = crate::java::read_all(&root.join("src/main/java"));
        let reactions: BTreeMap<String, &str> = java
            .iter()
            .filter_map(|(name, facts)| facts.push_reaction.map(|r| (name.clone(), r)))
            .collect();
        let expected: BTreeMap<String, &str> = [
            ("crushing_wheel_controller", "IMMOVEABLE"),
            ("rope", "IMMOVEABLE"),
            ("pulley_magnet", "IMMOVEABLE"),
            ("cart_assembler", "IMMOVEABLE"),
            ("track", "IMMOVEABLE"),
            ("schematic_table", "IMMOVEABLE"),
            ("water_wheel_structure", "IMMOVEABLE"),
            ("gearbox", "PUSH"),
        ]
        .into_iter()
        .map(|(n, r)| (n.to_string(), r))
        .collect();
        assert_eq!(reactions, expected);
    }
}
