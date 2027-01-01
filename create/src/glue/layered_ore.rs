//! `create:layered_ore`, the feature of Create's striated stones (`LayeredOreFeature`): reads a
//! feature's layers and places them by `create_engine::layered_ore`, on the threads that make
//! chunks.

use super::subsystem::Subsystem;
use crate::platform::serde_json::Value;
use crate::platform::{
    BlockMetadata, BlockState, BlockUpdateFlags, DatapackEntry, DatapackField, DatapackFieldKind,
    DatapackValue, FeatureContext, FeatureError, FeatureType, HeightmapType, Registrar,
    RegistrationContext, StateConstraint, TagKey,
};
use create_engine::kinetics::Dir;
use create_engine::layered_ore::{Config, Ground, Layer, Random, place};
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex, PoisonError};

/// What Create's stones may replace (`LayerPattern.Layer.Builder`).
const REPLACED: [&str; 3] = [
    "minecraft:stone_ore_replaceables",
    "minecraft:deepslate_ore_replaceables",
    "minecraft:base_stone_nether",
];

/// A feature's settings are numbers and texts, so its list of patterns is JSON in a text.
const PATTERNS: &str = "layer_patterns";

pub struct LayeredOres;

impl Subsystem for LayeredOres {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        let chance = DatapackFieldKind::Float { min: 0.0, max: 1.0 };
        let config = vec![
            DatapackField::required(PATTERNS, DatapackFieldKind::Text { max_len: 1 << 16 }),
            DatapackField::required("size", DatapackFieldKind::Int { min: 0, max: 64 }),
            DatapackField::required("discard_chance_on_air_exposure", chance),
        ];
        let feature = LayeredOre {
            replaced: REPLACED.map(|tag| (tag, r.tag_key(tag))),
            read: Mutex::default(),
        };
        r.register_feature_type("layered_ore", config, feature);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Target {
    replaces: TagKey,
    state: BlockState,
}

struct LayeredOre {
    replaced: [(&'static str, TagKey); 3],
    /// Each feature's settings as last read, by the text of its patterns.
    read: Mutex<Vec<(String, Arc<Config<Target>>)>>,
}

impl LayeredOre {
    fn config(
        &self,
        entry: &DatapackEntry,
        blocks: &dyn BlockMetadata,
    ) -> Result<Arc<Config<Target>>, String> {
        let text = entry.get(PATTERNS).and_then(DatapackValue::as_text);
        let text = text.ok_or("no layer_patterns")?;
        let size = entry.get("size").and_then(DatapackValue::as_int);
        let size = size.and_then(|s| i32::try_from(s).ok()).ok_or("no size")?;
        let chance = entry.get("discard_chance_on_air_exposure");
        let chance = chance.and_then(DatapackValue::as_float).unwrap_or(0.0) as f32;
        let fits =
            |c: &Config<Target>| c.size == size && c.discard_chance_on_air_exposure == chance;
        let mut read = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, config)) = read.iter().find(|(t, c)| t == text && fits(c)) {
            return Ok(config.clone());
        }
        let config = Config {
            patterns: patterns(text, &|v| self.target(v, blocks))?,
            size,
            discard_chance_on_air_exposure: chance,
        };
        if !config.is_sound() {
            return Err("a pattern needs two layers or more, each with a size and a target".into());
        }
        let config = Arc::new(config);
        read.push((text.to_owned(), config.clone()));
        Ok(config)
    }

    fn target(&self, v: &Value, blocks: &dyn BlockMetadata) -> Result<Target, String> {
        let rule = &v["target"];
        let tag = rule["tag"].as_str().unwrap_or_default();
        let replaced = self.replaced.iter().find(|(name, _)| *name == tag);
        let Some(&(_, replaces)) =
            replaced.filter(|_| rule["predicate_type"] == "minecraft:tag_match")
        else {
            return Err(format!("can't replace by {rule}"));
        };
        let state = &v["state"];
        let id = state.as_str().or_else(|| state["id"].as_str());
        let block = id.and_then(|id| blocks.key(id));
        let block = block.ok_or_else(|| format!("no block {state}"))?;
        let properties = state["properties"].as_object();
        let properties: Vec<StateConstraint> = properties
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some(StateConstraint::new(k.as_str(), v.as_str()?)))
            .collect();
        let state = blocks.of(block, &properties);
        let state = state.map_err(|e| format!("{id:?}: {e:?}"))?;
        Ok(Target { replaces, state })
    }
}

type Reads<'a, T> = &'a dyn Fn(&Value) -> Result<T, String>;

fn patterns<T>(text: &str, target: Reads<'_, T>) -> Result<Vec<Vec<Layer<T>>>, String> {
    let json: Value = crate::platform::serde_json::from_str(text).map_err(|e| e.to_string())?;
    list(&json, |pattern| list(pattern, |v| layer(v, target)))
}

fn layer<T>(v: &Value, target: Reads<'_, T>) -> Result<Layer<T>, String> {
    let number = |key: &str| {
        let n = v[key].as_i64().and_then(|n| i32::try_from(n).ok());
        n.ok_or_else(|| format!("no {key}"))
    };
    Ok(Layer {
        targets: list(&v["targets"], |t| list(t, target))?,
        min_size: number("min_size")?,
        max_size: number("max_size")?,
        weight: number("weight")?,
    })
}

fn list<T>(v: &Value, each: impl Fn(&Value) -> Result<T, String>) -> Result<Vec<T>, String> {
    let list = v.as_array().ok_or_else(|| format!("not a list: {v}"))?;
    list.iter().map(each).collect()
}

impl FeatureType for LayeredOre {
    fn place(
        &self,
        context: &mut dyn FeatureContext,
        origin: [i32; 3],
    ) -> Result<bool, FeatureError> {
        let config = self.config(context.config(), context.metadata());
        let config = config.map_err(|e| FeatureError::new(std::io::Error::other(e)))?;
        let (Some(min), Some(max)) = (context.min_y(), context.max_y()) else {
            return Ok(false);
        };
        let mut ground = Level {
            context,
            heights: min..=max,
        };
        Ok(place(&config, origin, &mut ground))
    }
}

struct Level<'a> {
    context: &'a mut dyn FeatureContext,
    heights: RangeInclusive<i32>,
}

impl Random for Level<'_> {
    fn next_int(&mut self, bound: i32) -> i32 {
        self.context.random().next_int_bound(bound)
    }
    fn next_float(&mut self) -> f32 {
        self.context.random().next_float()
    }
    fn next_double(&mut self) -> f64 {
        self.context.random().next_double()
    }
}

impl Ground<Target> for Level<'_> {
    fn floor(&mut self, x: i32, z: i32) -> i32 {
        let height = self.context.height(HeightmapType::OceanFloorWg, x, z);
        height.unwrap_or(i32::MIN)
    }
    fn writable(&mut self, pos: [i32; 3]) -> bool {
        self.heights.contains(&pos[1]) && self.context.ensure_can_write(pos)
    }
    fn replaceable(&mut self, pos: [i32; 3], target: &Target) -> bool {
        self.context.block_in_tag(pos, target.replaces) == Some(true)
    }
    fn beside_air(&mut self, pos: [i32; 3]) -> bool {
        Dir::ALL.into_iter().any(|d| {
            let at = create_engine::pos::saturating_add(pos, d.offset());
            let state = self.context.block(at);
            state.is_some_and(|s| self.context.is_air(s))
        })
    }
    fn set(&mut self, pos: [i32; 3], target: &Target) -> bool {
        (self.context).set_block(pos, target.state, BlockUpdateFlags::CLIENTS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn blocks(name: &str) -> BTreeSet<String> {
        let data = concat!(env!("CARGO_MANIFEST_DIR"), "/data/create/worldgen/feature/");
        let file = std::fs::read_to_string(format!("{data}{name}.json")).unwrap();
        let file: Value = crate::platform::serde_json::from_str(&file).unwrap();
        assert_eq!(file["type"], "create:layered_ore");
        let target = |v: &Value| {
            let tag = v["target"]["tag"].as_str().unwrap();
            assert!(REPLACED.contains(&tag), "{tag}");
            let state = &v["state"];
            Ok(state
                .as_str()
                .or_else(|| state["id"].as_str())
                .unwrap()
                .to_owned())
        };
        let config = Config {
            patterns: patterns(file[PATTERNS].as_str().unwrap(), &target).unwrap(),
            size: file["size"].as_i64().unwrap() as i32,
            discard_chance_on_air_exposure: 0.0,
        };
        assert!(config.is_sound());
        let layers = config.patterns.into_iter().flatten();
        layers.flat_map(|l| l.targets).flatten().collect()
    }

    #[test]
    fn the_striated_stones_are_read_from_the_shipped_features() {
        let over = blocks("striated_ores_overworld");
        for stone in [
            "scoria",
            "crimsite",
            "asurine",
            "veridium",
            "ochrum",
            "limestone",
        ] {
            assert!(over.contains(&format!("create:{stone}")), "{stone}");
        }
        let nether = blocks("striated_ores_nether");
        assert!(nether.contains("create:scoria") && nether.contains("create:scorchia"));
    }
}
