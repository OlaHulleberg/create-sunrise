//! Facts read as text from Create's MIT Java registration chains (`REGISTRATE.block("name", ...)`
//! up to `.register()`): the block's class, its base properties and its sound. Nothing is run; a
//! chain built in a loop (palettes, colours) has no literal name and gets no facts, except the
//! windows and glass of `WindowGen`, whose helpers are read at their calls (`window_gen_blocks`).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct JavaFacts {
    /// `ShaftBlock`, from `ShaftBlock::new`, `ShaftBlock::small` or `new ShaftBlock(`.
    pub class: Option<String>,
    /// `stone`, `softMetal`, `wooden`, `copperMetal`, `netheriteMetal` (`SharedProperties::x`),
    /// or a vanilla block (`Blocks.GLASS` gives `glass`).
    pub base: Option<String>,
    /// The `SoundType` the chain ends with, lowercased (`metal`, `wood`, `netherite_block`...):
    /// its own `.sound(...)`, else a `BuilderTransformers` helper's, the last one written.
    pub sound: Option<String>,
    pub no_occlusion: bool,
    /// `.requiresCorrectToolForDrops()` set in the chain itself.
    pub requires_tool: bool,
    /// A `BuilderTransformers` helper in the chain, which may set base properties of its own.
    pub transformed: bool,
    /// The base properties a `BuilderTransformers` helper in the chain starts from.
    pub transformer_base: Option<String>,
    /// An item chain that sets `.food(...)`.
    pub food: bool,
    /// `CStress.setImpact(x)` (`setNoImpact` is 0), directly or through a `BuilderTransformers`
    /// helper that sets it: stress units per RPM.
    pub impact: Option<f64>,
    /// `CStress.setCapacity(x)`: stress units per RPM of generated speed.
    pub capacity: Option<f64>,
    /// The `PushReaction` the block answers `getPistonPushReaction` with where it is not
    /// vanilla's default (`BLOCK`, `PUSH_ONLY`; `NORMAL`, `DESTROY` are the template's): the
    /// chain's `.pushReaction(..)` or its class's, through the classes it extends, as the
    /// content declaration names it (`IMMOVEABLE`, `PUSH`).
    pub push_reaction: Option<&'static str>,
}

/// `BuilderTransformers` helpers that set a stress impact (BuilderTransformers.java).
const TRANSFORMER_IMPACTS: [(&str, f64); 5] = [
    ("BuilderTransformers.encasedCogwheel(", 0.0),
    ("BuilderTransformers.encasedLargeCogwheel(", 0.0),
    ("BuilderTransformers.cuckooClock(", 1.0),
    ("BuilderTransformers.mechanicalPiston(", 4.0),
    ("BuilderTransformers.backtank(", 4.0),
];

/// `BuilderTransformers` helpers that start the chain from base properties
/// (`initialProperties(SharedProperties::..)`, BuilderTransformers.java).
const TRANSFORMER_BASES: [(&str, &str); 19] = [
    ("BuilderTransformers.encasedShaft(", "stone"),
    ("BuilderTransformers.encasedCogwheel(", "stone"),
    ("BuilderTransformers.encasedLargeCogwheel(", "stone"),
    ("BuilderTransformers.casing(", "stone"),
    ("BuilderTransformers.layeredCasing(", "stone"),
    ("BuilderTransformers.beltTunnel(", "stone"),
    ("BuilderTransformers.mechanicalPiston(", "stone"),
    ("BuilderTransformers.bearing(", "stone"),
    ("BuilderTransformers.crate(", "stone"),
    ("BuilderTransformers.valveHandle(", "copperMetal"),
    ("BuilderTransformers.bogey(", "softMetal"),
    ("BuilderTransformers.copycat(", "softMetal"),
    ("BuilderTransformers.bell(", "softMetal"),
    ("BuilderTransformers.packager(", "softMetal"),
    ("BuilderTransformers.palettesIronBlock(", "softMetal"),
    ("BuilderTransformers.cuckooClock(", "wooden"),
    ("BuilderTransformers.slidingDoor(", "iron_door"),
    ("BuilderTransformers.ladder(", "ladder"),
    ("BuilderTransformers.scaffold(", "scaffolding"),
];

fn number_after(s: &str, prefix: &str) -> Option<f64> {
    let i = s.find(prefix)? + prefix.len();
    let t = &s[i..];
    let n = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(t.len());
    t[..n].parse().ok()
}

/// Item registrations: `REGISTRATE.item("name", X::new)` chains, and Create's `ingredient("name")`
/// and `taggedIngredient("name", ...)` helpers, which register plain `Item`s.
pub fn read_items(java_root: &Path) -> BTreeMap<String, JavaFacts> {
    let mut out = BTreeMap::new();
    let mut files = Vec::new();
    collect(java_root, &mut files);
    files.sort();
    for file in files {
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        for (name, mut facts) in chains(&text, ".item(\"") {
            facts.food = facts.food || text_has_food(&text, &name);
            out.entry(name).or_insert(facts);
        }
        for (marker, class) in [
            ("= ingredient(\"", "Item"),
            (" ingredient(\"", "Item"),
            ("taggedIngredient(\"", "Item"),
            ("sequencedIngredient(\"", "SequencedAssemblyItem"),
        ] {
            let mut rest = text.as_str();
            while let Some(at) = rest.find(marker) {
                let after = &rest[at + marker.len()..];
                let Some(end) = after.find('"') else { break };
                out.entry(after[..end].to_string()).or_insert(JavaFacts {
                    class: Some(class.into()),
                    ..JavaFacts::default()
                });
                rest = &after[end..];
            }
        }
    }
    out
}

fn text_has_food(text: &str, name: &str) -> bool {
    let Some(at) = text.find(&format!(".item(\"{name}\"")) else {
        return false;
    };
    let chain = &text[at..];
    let end = chain.find(".register()").unwrap_or(chain.len());
    chain[..end].contains(".food(")
}

pub fn read_all(java_root: &Path) -> BTreeMap<String, JavaFacts> {
    let mut files = Vec::new();
    collect(java_root, &mut files);
    files.sort();
    let texts: Vec<String> = files
        .iter()
        .filter_map(|f| fs::read_to_string(f).ok())
        .collect();
    let classes = Classes::read(&texts);
    let helpers = builder_transformer_sounds(&texts);
    let mut out = BTreeMap::new();
    for text in &texts {
        for (head, name, body) in split_chains(text, ".block(\"") {
            let facts = with_push_reaction(facts_with(body, &helpers), entry_class(head), &classes);
            out.entry(name.to_owned()).or_insert(facts);
        }
    }
    for (name, facts) in window_gen_blocks(&texts, &classes, &helpers) {
        out.entry(name).or_insert(facts);
    }
    out
}

/// `facts` with the piston reaction of the block's class (the `BlockEntry<Class>` that holds it,
/// else the chain's own) where the chain sets none.
fn with_push_reaction(mut facts: JavaFacts, entry: Option<String>, classes: &Classes) -> JavaFacts {
    if facts.push_reaction.is_none() {
        facts.push_reaction = entry
            .or_else(|| facts.class.clone())
            .and_then(|class| classes.push_reaction(&class))
            .and_then(declared);
    }
    facts
}

/// The `WindowGen` helpers `AllPaletteBlocks` registers its glass through, as (call, the helper
/// whose `REGISTRATE.block(name, ..)` chain it runs, what its name gets appended): a wooden
/// window's name is its `WoodType` constant lowercased (`woodType.name()`), the others' the
/// literal first argument; `glassPane` appends `_pane` to its name.
const WINDOW_GEN_CALLS: [(&str, &str, &str); 8] = [
    ("framedGlass(\"", "framedGlass", ""),
    ("customWindowBlock(\"", "windowBlock", ""),
    ("randomisedWindowBlock(\"", "windowBlock", ""),
    ("woodenWindowBlock(WoodType.", "windowBlock", "_window"),
    ("framedGlassPane(\"", "glassPane", "_pane"),
    ("customWindowPane(\"", "glassPane", "_pane"),
    ("standardGlassPane(\"", "glassPane", "_pane"),
    ("woodenWindowPane(WoodType.", "glassPane", "_window_pane"),
];

/// The windows, framed glass and glass panes: their chains are `WindowGen`'s, built from a name
/// the caller gives, so no `.block("literal"` names them. Each takes the facts of its helper's
/// chain and, as its class, the `BlockEntry<Class>` its `AllPaletteBlocks` declaration states
/// (`WindowGen.glassPane`'s factory is a parameter).
fn window_gen_blocks(
    texts: &[String],
    classes: &Classes,
    helpers: &BTreeMap<String, String>,
) -> Vec<(String, JavaFacts)> {
    let Some(window_gen) = texts.iter().find(|t| t.contains("public class WindowGen")) else {
        return Vec::new();
    };
    // Each helper method of the file (they close on a line of one tab) by name, from its chain's
    // `REGISTRATE.block(name` on.
    const CHAIN: &str = "REGISTRATE.block(name";
    let chains: BTreeMap<&str, &str> = window_gen
        .split("\n\t}\n")
        .filter_map(|method| {
            let chain = method.find(CHAIN)?;
            let helper = method[..method.find('(')?].rsplit(' ').next()?;
            Some((helper, &method[chain + CHAIN.len()..]))
        })
        .collect();
    let mut out = Vec::new();
    for text in texts {
        for (call, helper, suffix) in WINDOW_GEN_CALLS {
            let Some(chain) = chains.get(helper) else {
                continue;
            };
            for (at, _) in text.match_indices(call) {
                let args = &text[at + call.len()..];
                let stem = if call.ends_with('.') {
                    ident_start(args).to_ascii_lowercase()
                } else {
                    args[..args.find('"').unwrap_or(0)].to_owned()
                };
                let Some(class) = entry_class(&text[..at]) else {
                    continue;
                };
                let block = JavaFacts {
                    class: Some(class.clone()),
                    ..facts_with(chain, helpers)
                };
                out.push((
                    format!("{stem}{suffix}"),
                    with_push_reaction(block, Some(class), classes),
                ));
            }
        }
    }
    out
}

/// The reaction as a content declaration names it (`PushReaction`): `BLOCK` is `IMMOVEABLE`,
/// `PUSH_ONLY` is `PUSH`; vanilla's default and the others are the template's.
fn declared(reaction: &str) -> Option<&'static str> {
    match reaction {
        "BLOCK" => Some("IMMOVEABLE"),
        "PUSH_ONLY" => Some("PUSH"),
        _ => None,
    }
}

/// The block classes of Create's Java: which class extends which, and the constant each answers
/// `getPistonPushReaction` with.
#[derive(Default)]
struct Classes {
    extends: BTreeMap<String, String>,
    reactions: BTreeMap<String, String>,
}

impl Classes {
    fn read(texts: &[String]) -> Self {
        let mut classes = Classes::default();
        for text in texts {
            // Each class declaration's name and, in its header, the class it extends.
            let decls: Vec<(usize, String, Option<String>)> = text
                .match_indices(" class ")
                .map(|(at, _)| {
                    let name = ident_start(&text[at + 7..]).to_owned();
                    let header = &text[at..text[at..].find('{').map_or(text.len(), |i| at + i)];
                    let extends = header
                        .find(" extends ")
                        .map(|i| ident_start(&header[i + 9..]).to_owned());
                    (at, name, extends)
                })
                .collect();
            for (at, _) in text.match_indices("PushReaction getPistonPushReaction(") {
                let body = &text[at..];
                let Some(ret) = body.find("return PushReaction.") else {
                    continue;
                };
                let reaction = ident_after(&body[ret..], "return PushReaction.");
                let Some((_, class, _)) = decls.iter().rev().find(|(i, _, _)| *i < at) else {
                    continue;
                };
                if let Some(reaction) = reaction {
                    classes.reactions.insert(class.clone(), reaction.to_owned());
                }
            }
            for (_, name, extends) in decls {
                if let Some(super_) = extends {
                    classes.extends.insert(name, super_);
                }
            }
        }
        classes
    }

    /// The reaction `class` answers, its own or the nearest ancestor's. Classes are known by
    /// their simple names, a nested one too (`PulleyBlock.RopeBlock` is `RopeBlock`).
    fn push_reaction(&self, class: &str) -> Option<&str> {
        let mut class = class.rsplit('.').next().unwrap_or(class);
        loop {
            if let Some(r) = self.reactions.get(class) {
                return Some(r);
            }
            class = self.extends.get(class)?;
        }
    }
}

/// The class the declaration holding a chain names (`BlockEntry<Class>`), the surest name of
/// the block's class: looked for since the declaration began at the last `;`.
fn entry_class(head: &str) -> Option<String> {
    let decl = &head[head.rfind(';').map_or(0, |i| i + 1)..];
    let at = decl.rfind("BlockEntry<")?;
    let after = &decl[at + 11..];
    let end = after.find('>')?;
    let class = ident_start(after);
    (class.len() == end).then(|| class.to_owned())
}

/// Create's block entity types and the blocks of `names` that have each: those its
/// `AllBlockEntityTypes` registration names (`validBlock(s)`, a dyed family's `toArray()`, the
/// tracks of `validBlocksDeferred`), its `AllBlocks` constants resolved to their block names.
pub fn block_entity_types(
    java_root: &Path,
    names: &[String],
) -> BTreeMap<String, std::collections::BTreeSet<String>> {
    let base = java_root.join("com/simibubi/create");
    let blocks = fs::read_to_string(base.join("AllBlocks.java")).unwrap_or_default();
    let types = fs::read_to_string(base.join("AllBlockEntityTypes.java")).unwrap_or_default();
    // Each constant's block names, from its declaration to the next one.
    let mut constants: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let decls: Vec<usize> = blocks
        .match_indices("public static final ")
        .map(|(i, _)| i)
        .collect();
    for (k, &at) in decls.iter().enumerate() {
        let body = &blocks[at..decls.get(k + 1).copied().unwrap_or(blocks.len())];
        let Some(eq) = body.find(" =") else { continue };
        let Some(constant) = body[..eq].rsplit(' ').next() else {
            continue;
        };
        let found = if body.contains("DyedBlockList<") {
            // `colourName + "_toolbox"`: every dyed block of that family, and a block the
            // family returns for a colour (`return ORANGE_NIXIE_TUBE`).
            let mut v: Vec<String> = ident_after(body, "colourName + \"_")
                .map(|family| {
                    names
                        .iter()
                        .filter(|n| {
                            n.strip_suffix(family)
                                .and_then(|c| c.strip_suffix('_'))
                                .is_some_and(|c| crate::blocks::DYES.contains(&c))
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            if let Some(other) = ident_after(body, "return ")
                .filter(|c| c.chars().all(|c| c.is_ascii_uppercase() || c == '_'))
            {
                v.push(format!("={other}"));
            }
            v
        } else {
            body.find(".block(\"")
                .map(|i| {
                    let rest = &body[i + 8..];
                    vec![rest[..rest.find('"').unwrap_or(0)].to_string()]
                })
                .unwrap_or_default()
        };
        constants.insert(constant.to_string(), found);
    }
    let resolve = |c: &str| -> Vec<String> {
        let mut out = Vec::new();
        for n in constants.get(c).into_iter().flatten() {
            match n.strip_prefix('=') {
                Some(other) => out.extend(constants.get(other).into_iter().flatten().cloned()),
                None => out.push(n.clone()),
            }
        }
        out
    };
    let mut all = BTreeMap::new();
    for chain in types.split(".blockEntity(\"").skip(1) {
        let chain = &chain[..chain.find(".register()").unwrap_or(chain.len())];
        let mut out = std::collections::BTreeSet::new();
        let mut rest = chain;
        while let Some(i) = rest.find("AllBlocks.") {
            let c = ident_after(&rest[i..], "AllBlocks.").unwrap_or("");
            out.extend(resolve(c));
            rest = &rest[i + 10..];
        }
        if chain.contains("validBlocksDeferred(TrackMaterial::allBlocks)") {
            out.insert("track".to_string());
        }
        out.retain(|n| names.contains(n));
        let id = &chain[..chain.find('"').expect("a block entity type's name")];
        all.insert(id.to_owned(), out);
    }
    all
}

pub fn collect(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else if p.extension().is_some_and(|x| x == "java") {
            out.push(p);
        }
    }
}

/// Every `.block("literal", ...)` chain in one file.
pub fn chains(text: &str, marker: &str) -> Vec<(String, JavaFacts)> {
    chains_with(text, marker, &BTreeMap::new())
}

fn chains_with(
    text: &str,
    marker: &str,
    helpers: &BTreeMap<String, String>,
) -> Vec<(String, JavaFacts)> {
    split_chains(text, marker)
        .into_iter()
        .filter(|(_, name, _)| {
            name.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
        .map(|(_, name, body)| (name.to_owned(), facts_with(body, helpers)))
        .collect()
}

/// Each `.block("literal", ...)` chain in `text` (any name, a loop's included): the text before
/// the chain, its name and its body up to `.register()`.
fn split_chains<'a>(text: &'a str, marker: &str) -> Vec<(&'a str, &'a str, &'a str)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(marker) {
        let after = &rest[at + marker.len()..];
        let Some(end_name) = after.find('"') else {
            break;
        };
        let name = &after[..end_name];
        let body_end = after.find(".register()").unwrap_or(after.len());
        out.push((&rest[..at], name, &after[end_name..body_end]));
        rest = &after[end_name..];
    }
    out
}

fn ident_start(s: &str) -> &str {
    ident_after(s, "").unwrap_or("")
}

fn ident_after<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let i = s.find(prefix)? + prefix.len();
    let t = &s[i..];
    let n = t
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(t.len());
    (n > 0).then(|| &t[..n])
}

#[cfg(test)]
fn facts(body: &str) -> JavaFacts {
    facts_with(body, &BTreeMap::new())
}

fn facts_with(body: &str, helpers: &BTreeMap<String, String>) -> JavaFacts {
    // The constructor is the second argument of `.block(name, X::new)` or a lambda `new X(`.
    let head = &body[..body
        .find(')')
        .map(|i| i + 1)
        .unwrap_or(body.len())
        .min(body.len())];
    // A lambda `p -> new X(p, ...)` names the class; otherwise the `X::new` reference does.
    let class = ident_after(head, "new ").map(str::to_string).or_else(|| {
        head.split([',', ' ', '(', '>']).find_map(|tok| {
            tok.trim()
                .split_once("::")
                .map(|(c, _)| c.to_string())
                .filter(|c| c.chars().next().is_some_and(char::is_uppercase))
        })
    });
    let base = ident_after(body, "initialProperties(SharedProperties::")
        .map(str::to_string)
        .or_else(|| {
            ident_after(body, "initialProperties(() -> Blocks.").map(|s| s.to_ascii_lowercase())
        });
    let transformer_base = TRANSFORMER_BASES
        .iter()
        .find(|(t, _)| body.contains(t))
        .map(|(_, b)| (*b).to_string());
    let sound = chain_sound(body, helpers);
    JavaFacts {
        class,
        base,
        transformer_base,
        sound,
        // `BuilderTransformers.encasedBase` (under the encased shafts and cogwheels), `bearing`,
        // `mechanicalPiston`, `bogey`, `copycat`, `beltTunnel`, `bell` and `packager` set it in
        // their own chains.
        no_occlusion: body.contains("noOcclusion()")
            || body.contains("Properties::noOcclusion")
            || [
                "BuilderTransformers.encasedShaft(",
                "BuilderTransformers.encasedCogwheel(",
                "BuilderTransformers.encasedLargeCogwheel(",
                "BuilderTransformers.bearing(",
                "BuilderTransformers.mechanicalPiston(",
                "BuilderTransformers.bogey(",
                "BuilderTransformers.copycat(",
                "BuilderTransformers.beltTunnel(",
                "BuilderTransformers.bell(",
                "BuilderTransformers.packager(",
            ]
            .iter()
            .any(|t| body.contains(t)),
        requires_tool: body.contains("requiresCorrectToolForDrops()"),
        push_reaction: ident_after(body, ".pushReaction(PushReaction.").and_then(declared),
        transformed: body.contains("BuilderTransformers."),
        food: body.contains(".food("),
        impact: number_after(body, "CStress.setImpact(")
            .or_else(|| body.contains("CStress.setNoImpact()").then_some(0.0))
            .or_else(|| {
                TRANSFORMER_IMPACTS
                    .iter()
                    .find(|(t, _)| body.contains(t))
                    .map(|(_, v)| *v)
            }),
        capacity: number_after(body, "CStress.setCapacity("),
    }
}

/// The `SoundType` each `BuilderTransformers` method gives its chain (`BuilderTransformers.java`):
/// `casing`'s `SoundType.WOOD`, `bogey`'s `NETHERITE_BLOCK`... A method that sets none has no
/// entry; its chain keeps its base properties' sound.
fn builder_transformer_sounds(texts: &[String]) -> BTreeMap<String, String> {
    let Some(text) = texts
        .iter()
        .find(|t| t.contains("public class BuilderTransformers"))
    else {
        return BTreeMap::new();
    };
    let bodies: BTreeMap<&str, &str> = text
        .split("\n\t}\n")
        .filter(|method| method.contains(" static "))
        .filter_map(|method| {
            let head = &method[..method.find('(')?];
            let name = head
                .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .next()?;
            (!name.is_empty()).then_some((name, method))
        })
        .collect();
    bodies
        .keys()
        .filter_map(|name| {
            helper_sound(name, &bodies, &mut Vec::new()).map(|sound| ((*name).to_owned(), sound))
        })
        .collect()
}

fn helper_sound(
    name: &str,
    bodies: &BTreeMap<&str, &str>,
    seen: &mut Vec<String>,
) -> Option<String> {
    if seen.iter().any(|s| s == name) {
        return None;
    }
    let body = bodies.get(name)?;
    seen.push(name.to_owned());
    let mut last: Option<(usize, String)> = None;
    for (at, sound) in sound_events(body) {
        if last.as_ref().is_none_or(|(p, _)| at >= *p) {
            last = Some((at, sound));
        }
    }
    for (at, call) in helper_calls(body) {
        if let Some(sound) = helper_sound(call, bodies, seen)
            && last.as_ref().is_none_or(|(p, _)| at >= *p)
        {
            last = Some((at, sound));
        }
    }
    seen.pop();
    last.map(|(_, sound)| sound)
}

/// The sound a chain ends with. Its own `.sound(SoundType.X)` and the `BuilderTransformers`
/// helpers it calls set it as the chain is built, each later one over it: `casing` gives
/// `copper_casing` wood after the chain's copper, while `railway_casing`'s netherite comes after
/// `layeredCasing`.
fn chain_sound(body: &str, helpers: &BTreeMap<String, String>) -> Option<String> {
    let mut last: Option<(usize, String)> = None;
    for (at, sound) in sound_events(body) {
        if last.as_ref().is_none_or(|(p, _)| at >= *p) {
            last = Some((at, sound));
        }
    }
    for (at, call) in helper_calls(body) {
        if let Some(sound) = helpers.get(call)
            && last.as_ref().is_none_or(|(p, _)| at >= *p)
        {
            last = Some((at, sound.clone()));
        }
    }
    last.map(|(_, sound)| sound)
}

fn sound_events(body: &str) -> impl Iterator<Item = (usize, String)> + '_ {
    body.match_indices("SoundType.")
        .map(|(at, m)| (at, ident_start(&body[at + m.len()..]).to_ascii_lowercase()))
        .filter(|(_, sound)| !sound.is_empty())
}

fn helper_calls(body: &str) -> impl Iterator<Item = (usize, &str)> + '_ {
    body.match_indices("BuilderTransformers.")
        .filter_map(|(at, m)| ident_after(&body[at + m.len()..], "").map(|name| (at, name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_registration_chain() {
        let java = r#"
	public static final BlockEntry<CogWheelBlock> COGWHEEL = REGISTRATE.block("cogwheel", CogWheelBlock::small)
		.initialProperties(SharedProperties::stone)
		.properties(p -> p.sound(SoundType.WOOD)
			.mapColor(MapColor.DIRT))
		.transform(CStress.setNoImpact())
		.register();
	public static final BlockEntry<CreativeMotorBlock> CREATIVE_MOTOR = REGISTRATE.block("creative_motor", CreativeMotorBlock::new)
		.transform(CStress.setCapacity(16384.0))
		.register();
	public static final BlockEntry<EncasedShaftBlock> X =
		REGISTRATE.block("andesite_encased_shaft", p -> new EncasedShaftBlock(p, AllBlocks.ANDESITE_CASING::get))
			.register();
"#;
        let c = chains(java, ".block(\"");
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].1.impact, Some(0.0));
        assert_eq!(c[1].1.capacity, Some(16384.0));
        assert_eq!(c[0].0, "cogwheel");
        assert_eq!(c[0].1.class.as_deref(), Some("CogWheelBlock"));
        assert_eq!(c[0].1.base.as_deref(), Some("stone"));
        assert_eq!(c[0].1.sound.as_deref(), Some("wood"));
        assert_eq!(c[2].1.class.as_deref(), Some("EncasedShaftBlock"));
    }

    /// A sound a `BuilderTransformers` method sets is read at its call: `casing` gives every
    /// casing wood, after a sound written before it (`copper_casing`); a later `.sound` wins
    /// (`railway_casing`'s netherite after `layeredCasing`), and `bogey`'s own sound is read.
    #[test]
    fn reads_a_sound_from_a_transformer() {
        let helpers_java = "\
public class BuilderTransformers {
\tpublic static <B extends Block, P> NonNullUnaryOperator<BlockBuilder<B, P>> casing(Supplier<X> ct) {
\t\treturn b -> b.initialProperties(SharedProperties::stone)
\t\t\t.properties(p -> p.sound(SoundType.WOOD))
\t\t\t.build();
\t}
\tpublic static <B extends Block, P> NonNullUnaryOperator<BlockBuilder<B, P>> layeredCasing(Supplier<X> ct) {
\t\treturn b -> b.initialProperties(SharedProperties::stone)
\t\t\t.build();
\t}
\tpublic static <B extends Block, P> NonNullUnaryOperator<BlockBuilder<B, P>> bogey() {
\t\treturn b -> b.initialProperties(SharedProperties::softMetal)
\t\t\t.properties(p -> p.sound(SoundType.NETHERITE_BLOCK))
\t\t\t.build();
\t}
}
";
        let helpers = builder_transformer_sounds(&[helpers_java.to_owned()]);
        let java = r#"
	public static final BlockEntry<CasingBlock> BRASS_CASING = REGISTRATE.block("brass_casing", CasingBlock::new)
		.transform(BuilderTransformers.casing(() -> AllSpriteShifts.BRASS_CASING))
		.register();
	public static final BlockEntry<CasingBlock> COPPER_CASING = REGISTRATE.block("copper_casing", CasingBlock::new)
		.properties(p -> p.mapColor(MapColor.TERRACOTTA_LIGHT_GRAY)
			.sound(SoundType.COPPER))
		.transform(BuilderTransformers.casing(() -> AllSpriteShifts.COPPER_CASING))
		.register();
	public static final BlockEntry<CasingBlock> RAILWAY_CASING = REGISTRATE.block("railway_casing", CasingBlock::new)
		.transform(BuilderTransformers.layeredCasing(() -> AllSpriteShifts.RAILWAY_CASING_SIDE))
		.properties(p -> p.sound(SoundType.NETHERITE_BLOCK))
		.register();
	public static final BlockEntry<StandardBogeyBlock> SMALL_BOGEY = REGISTRATE.block("small_bogey", StandardBogeyBlock::new)
		.transform(BuilderTransformers.bogey())
		.register();
"#;
        let c = chains_with(java, ".block(\"", &helpers);
        assert_eq!(c[0].1.sound.as_deref(), Some("wood"));
        assert_eq!(c[1].1.sound.as_deref(), Some("wood"));
        assert_eq!(c[2].1.sound.as_deref(), Some("netherite_block"));
        assert_eq!(c[3].1.sound.as_deref(), Some("netherite_block"));
        assert_eq!(c[0].1.transformer_base.as_deref(), Some("stone"));
        assert_eq!(c[3].1.transformer_base.as_deref(), Some("softMetal"));
    }

    /// `noOcclusion` set by a `BuilderTransformers` method rather than in the chain itself:
    /// `bogey`, `copycat`, `beltTunnel`, `bell` and `packager` (each `.properties(p ->
    /// p.noOcclusion())` in Create's `BuilderTransformers`).
    #[test]
    fn reads_no_occlusion_from_a_transformer() {
        let java = r#"
	public static final BlockEntry<StandardBogeyBlock> SMALL_BOGEY =
		REGISTRATE.block("small_bogey", p -> new StandardBogeyBlock(p, BogeySizes.SMALL))
			.properties(p -> p.mapColor(MapColor.PODZOL))
			.transform(BuilderTransformers.bogey())
			.register();
	public static final BlockEntry<CopycatStepBlock> COPYCAT_STEP =
		REGISTRATE.block("copycat_step", CopycatStepBlock::new)
			.transform(BuilderTransformers.copycat())
			.register();
	public static final BlockEntry<BeltTunnelBlock> ANDESITE_TUNNEL =
		REGISTRATE.block("andesite_tunnel", BeltTunnelBlock::new)
			.transform(BuilderTransformers.beltTunnel("andesite", ResourceLocation.withDefaultNamespace("block/polished_andesite")))
			.register();
	public static final BlockEntry<PeculiarBellBlock> PECULIAR_BELL =
		REGISTRATE.block("peculiar_bell", PeculiarBellBlock::new)
			.transform(BuilderTransformers.bell())
			.register();
	public static final BlockEntry<PackagerBlock> PACKAGER = REGISTRATE.block("packager", PackagerBlock::new)
		.transform(BuilderTransformers.packager())
		.register();
	public static final BlockEntry<ShaftBlock> SHAFT = REGISTRATE.block("shaft", ShaftBlock::new)
		.initialProperties(SharedProperties::stone)
		.properties(p -> p.mapColor(MapColor.METAL).forceSolidOff())
		.register();
"#;
        let c = chains(java, ".block(\"");
        let occluding: Vec<_> = c
            .iter()
            .map(|(name, f)| (name.as_str(), f.no_occlusion))
            .collect();
        assert_eq!(
            occluding,
            [
                ("small_bogey", true),
                ("copycat_step", true),
                ("andesite_tunnel", true),
                ("peculiar_bell", true),
                ("packager", true),
                ("shaft", false),
            ]
        );
    }

    /// The windows and framed glass are registered by `WindowGen`'s helpers from a name their
    /// caller gives: each is found by that name, with its declared class.
    #[test]
    fn reads_the_classes_of_windows_and_framed_glass() {
        let window_gen = r#"
public class WindowGen {
	private static final CreateRegistrate REGISTRATE = Create.registrate();

	public static BlockEntry<WindowBlock> woodenWindowBlock(WoodType woodType, Block planksBlock,
															Supplier<Supplier<RenderType>> renderType, boolean translucent) {
		String woodName = woodType.name();
		return windowBlock(woodName + "_window", () -> planksBlock, null, renderType, translucent).register();
	}

	public static BlockBuilder<WindowBlock, CreateRegistrate> windowBlock(String name,
																						  Supplier<? extends ItemLike> ingredient) {
		return REGISTRATE.block(name, p -> new WindowBlock(p, translucent))
			.initialProperties(() -> Blocks.GLASS)
			.simpleItem();
	}

	public static BlockEntry<ConnectedGlassBlock> framedGlass(String name,
																  Supplier<ConnectedTextureBehaviour> behaviour) {
		return REGISTRATE.block(name, ConnectedGlassBlock::new)
			.initialProperties(() -> Blocks.GLASS)
			.register();
	}

	private static <G extends GlassPaneBlock> BlockBuilder<G, CreateRegistrate> glassPane(String name,
																						  NonNullFunction<Properties, G> factory) {
		name += "_pane";
		ItemBuilder<BlockItem, BlockBuilder<G, CreateRegistrate>> itemBuilder = REGISTRATE.block(name, factory)
			.initialProperties(() -> Blocks.GLASS_PANE)
			.item();
		return itemBuilder.build();
	}
}
"#;
        let palette = r#"
public class AllPaletteBlocks {
	public static final BlockEntry<ConnectedGlassBlock> FRAMED_GLASS =
		framedGlass("framed_glass", () -> new SimpleCTBehaviour(AllSpriteShifts.FRAMED_GLASS)),
		VERTICAL_FRAMED_GLASS = framedGlass("vertical_framed_glass", () -> null);

	public static final BlockEntry<ConnectedGlassPaneBlock> FRAMED_GLASS_PANE =
		framedGlassPane("framed_glass", FRAMED_GLASS, () -> AllSpriteShifts.FRAMED_GLASS);

	public static final BlockEntry<WindowBlock> OAK_WINDOW = woodenWindowBlock(WoodType.OAK, Blocks.OAK_PLANKS),
		DARK_OAK_WINDOW = woodenWindowBlock(WoodType.DARK_OAK, Blocks.DARK_OAK_PLANKS),
		WEATHERED_IRON_WINDOW = WindowGen
			.randomisedWindowBlock("weathered_iron_window", AllBlocks.WEATHERED_IRON_BLOCK)
			.register();

	public static final BlockEntry<ConnectedGlassPaneBlock> OAK_WINDOW_PANE =
		woodenWindowPane(WoodType.OAK, OAK_WINDOW),
		ORNATE_IRON_WINDOW_PANE = customWindowPane("ornate_iron_window", ORNATE_IRON_WINDOW).register();

	public static final BlockEntry<GlassPaneBlock> TILED_GLASS_PANE =
		WindowGen.standardGlassPane("tiled_glass", TILED_GLASS);
}
"#;
        let texts = vec![palette.to_owned(), window_gen.to_owned()];
        let all = window_gen_blocks(
            &texts,
            &Classes::read(&texts),
            &builder_transformer_sounds(&texts),
        );
        let class = |name: &str| {
            all.iter()
                .find(|(n, _)| n == name)
                .unwrap_or_else(|| panic!("{name} not read"))
                .1
                .class
                .as_deref()
        };
        assert_eq!(class("oak_window"), Some("WindowBlock"));
        assert_eq!(class("dark_oak_window"), Some("WindowBlock"));
        assert_eq!(class("weathered_iron_window"), Some("WindowBlock"));
        assert_eq!(class("framed_glass"), Some("ConnectedGlassBlock"));
        assert_eq!(class("vertical_framed_glass"), Some("ConnectedGlassBlock"));
        assert_eq!(class("framed_glass_pane"), Some("ConnectedGlassPaneBlock"));
        assert_eq!(class("oak_window_pane"), Some("ConnectedGlassPaneBlock"));
        assert_eq!(
            class("ornate_iron_window_pane"),
            Some("ConnectedGlassPaneBlock")
        );
        assert_eq!(class("tiled_glass_pane"), Some("GlassPaneBlock"));
        assert_eq!(all.len(), 9);
        // The helper's own chain gives the rest: a window's base properties are glass's.
        let base = |name: &str| all.iter().find(|(n, _)| n == name).unwrap().1.base.clone();
        assert_eq!(base("oak_window").as_deref(), Some("glass"));
        assert_eq!(base("oak_window_pane").as_deref(), Some("glass_pane"));
    }

    #[test]
    fn reads_the_piston_push_reaction_of_a_chain_and_its_class() {
        let blocks = r#"
	public static final BlockEntry<PulleyBlock> ROPE_PULLEY = REGISTRATE.block("rope_pulley", PulleyBlock::new)
		.initialProperties(SharedProperties::stone)
		.register();
	public static final BlockEntry<Block> X = REGISTRATE.block("x", Block::new).register();
	public static final BlockEntry<ElevatorPulleyBlock> ELEVATOR_PULLEY = REGISTRATE.block("elevator_pulley", ElevatorPulleyBlock::new)
		.register();
	public static final BlockEntry<PulleyBlock> ROPE_PULLEY = REGISTRATE.block("rope_pulley", PulleyBlock::new)
		.register();
	public static final BlockEntry<GearboxBlock> GEARBOX = REGISTRATE.block("gearbox", GearboxBlock::new)
		.register();
	public static final BlockEntry<TrackBlock> TRACK = REGISTRATE.block("track", TrackMaterial.ANDESITE::createBlock)
		.register();
	public static final BlockEntry<CrushingWheelControllerBlock> CRUSHING_WHEEL_CONTROLLER =
		REGISTRATE.block("crushing_wheel_controller", CrushingWheelControllerBlock::new)
			.properties(p -> p.pushReaction(PushReaction.BLOCK))
			.register();
	public static final BlockEntry<BlockEntry<Block>> NONE = REGISTRATE.block("none", Block::new).register();
	public static final BlockEntry<PulleyBlock.RopeBlock> ROPE = REGISTRATE.block("rope", PulleyBlock.RopeBlock::new)
		.register();
"#;
        let classes = r#"
	public class ElevatorPulleyBlock extends HorizontalDirectionalBlock {
	}
	public class GearboxBlock extends Block implements IRotate {
		@Override
		public PushReaction getPistonPushReaction(BlockState state) {
			return PushReaction.PUSH_ONLY;
		}
	}
	public class TrackBlock extends Block {
		@Override
		public PushReaction getPistonPushReaction(BlockState pState) {
			return PushReaction.BLOCK;
		}
	}
	public class HorizontalDirectionalBlock extends Block {
	}
	public class PulleyBlock extends HorizontalDirectionalBlock {
	}
	private static class RopeBlockBase extends Block {
		@Override
		public PushReaction getPistonPushReaction(BlockState state) {
			return PushReaction.BLOCK;
		}
	}
	public static class RopeBlock extends RopeBlockBase {
	}
	public class ElevatorPulleyBlock extends HorizontalDirectionalBlock {
	}
	public class SawBlock extends Block {
		@Override
		public PushReaction getPistonPushReaction(BlockState state) {
			return PushReaction.NORMAL;
		}
	}
"#;
        let read = |texts: &[&str]| {
            let texts: Vec<String> = texts.iter().map(|s| s.to_string()).collect();
            let classes = Classes::read(&texts);
            let mut out = BTreeMap::new();
            for text in &texts {
                for (head, name, body) in split_chains(text, ".block(\"") {
                    let facts = with_push_reaction(facts(body), entry_class(head), &classes);
                    out.insert(name.to_owned(), facts.push_reaction);
                }
            }
            out
        };
        let all = read(&[classes, blocks]);
        assert_eq!(
            all["rope"],
            Some("IMMOVEABLE"),
            "a nested class through its base"
        );
        assert_eq!(all["rope_pulley"], None, "no override of its own");
        assert_eq!(all["elevator_pulley"], None);
        assert_eq!(all["gearbox"], Some("PUSH"));
        assert_eq!(
            all["track"],
            Some("IMMOVEABLE"),
            "the entry's class, not the factory's"
        );
        assert_eq!(
            all["crushing_wheel_controller"],
            Some("IMMOVEABLE"),
            "the chain's own"
        );
        assert_eq!(all["x"], None, "vanilla's default");
        assert_eq!(all["none"], None, "a nested generic is no class");
        let only_blocks = read(&[blocks]);
        assert_eq!(only_blocks["rope_pulley"], None, "no class read");
    }
}
