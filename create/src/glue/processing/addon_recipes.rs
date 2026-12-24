//! `create::api::recipes`: recipe types of an addon's own machines, recipes made from other
//! types' for the saw and the deployer, and addons' answers to a deployer's search.

use super::recipe_forms::{self as forms, Read};
use super::{recipes, stacks};
use crate::api::recipes::{
    ConvertFn, Converted, DEPLOYING_PRIORITY, DeployerAnswer, DeployerRecipe, DeployerSearch,
    DeployerSearchFn, FluidIngredient, ProcessingOutput, ProcessingRecipe, RecipeLimits,
    SEQUENCED_ASSEMBLY_PRIORITY, SourceRecipe,
};
use crate::glue::addon_calls::Role;
use crate::glue::logistics::items;
use crate::platform::serde_json::{Value, from_str};
use crate::platform::{
    FluidResource, FluidStack, Host, ItemStack, LevelRef, Recipe, Registrar, ReloadContext,
    ServerHost,
};
use create_engine::{basin, deployer, processing, tank};
use std::sync::RwLock;

static TYPES: RwLock<Vec<(String, processing::Limits)>> = RwLock::new(Vec::new());
static CONVERSIONS: RwLock<Vec<Conversion>> = RwLock::new(Vec::new());
static SEARCHES: RwLock<Vec<(String, DeployerSearchFn)>> = RwLock::new(Vec::new());

#[derive(Clone)]
struct Conversion {
    id: String,
    source: String,
    convert: ConvertFn,
}

fn read<T: Clone>(list: &RwLock<Vec<T>>) -> Vec<T> {
    list.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// A new registration starts: no addon has registered anything yet.
pub(super) fn reset() {
    TYPES.write().unwrap_or_else(|e| e.into_inner()).clear();
    CONVERSIONS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    SEARCHES.write().unwrap_or_else(|e| e.into_inner()).clear();
}

pub(crate) fn register_type(r: &mut dyn Registrar, id: &str, limits: RecipeLimits) {
    let limits = processing::Limits {
        inputs: limits.inputs,
        outputs: limits.outputs,
        fluid_inputs: limits.fluid_inputs,
        fluid_outputs: limits.fluid_outputs,
        duration: limits.duration,
        heat: limits.heat,
    };
    {
        let mut types = TYPES.write().unwrap_or_else(|e| e.into_inner());
        match types.iter_mut().find(|(known, _)| known == id) {
            Some((_, known)) => *known = limits,
            None => types.push((id.to_owned(), limits)),
        }
    }
    recipes::declare_type(r, id);
}

pub(crate) fn register_conversion(id: &str, source: &str, convert: ConvertFn) {
    Role::RecipeConversion.registered(id);
    let next = Conversion {
        id: id.to_owned(),
        source: source.to_owned(),
        convert,
    };
    let mut list = CONVERSIONS.write().unwrap_or_else(|e| e.into_inner());
    match list.iter_mut().find(|known| known.id == id) {
        Some(known) => *known = next,
        None => list.push(next),
    }
}

pub(crate) fn register_search(id: &str, search: DeployerSearchFn) {
    Role::DeployerSearch.registered(id);
    let mut list = SEARCHES.write().unwrap_or_else(|e| e.into_inner());
    match list.iter_mut().find(|(known, _)| known == id) {
        Some((_, known)) => *known = search,
        None => list.push((id.to_owned(), search)),
    }
}

/// Every registered type's recipes, by type.
pub(super) fn read_types(
    host: &dyn ReloadContext,
) -> std::collections::HashMap<String, Vec<ProcessingRecipe>> {
    read(&TYPES)
        .into_iter()
        .map(|(kind, limits)| {
            let files = host.recipes_of_type(&kind);
            let read = files
                .iter()
                .filter(|r| recipes::within(&limits, r))
                .filter_map(|r| forms::kept(&r.id, read_one(host, &kind, r)))
                .collect();
            (kind, read)
        })
        .collect()
}

/// A `ProcessingRecipe` file of type `kind`.
fn read_one(host: &dyn ReloadContext, kind: &str, r: &Recipe) -> Read<ProcessingRecipe> {
    let json = &*r.json;
    let (wet, dry): (Vec<_>, Vec<_>) = recipes::list(json, "ingredients")?
        .iter()
        .partition(|v| forms::is_fluid(v));
    let (poured, made): (Vec<_>, Vec<_>) = recipes::list(json, "results")?
        .iter()
        .partition(|v| forms::is_fluid_result(v));
    let heat = match &json["heat_requirement"] {
        Value::Null => basin::HeatReq::None,
        heat => heat.as_str().and_then(heat_of).ok_or_else(|| {
            forms::LeftOut::Refused(format!("the `heat_requirement` {heat} isn't known"))
        })?,
    };
    Ok(ProcessingRecipe {
        id: r.id.clone(),
        recipe_type: kind.to_owned(),
        ingredients: dry
            .into_iter()
            .map(|i| recipes::ingredient(host, i))
            .collect::<Read<_>>()?,
        fluid_ingredients: wet
            .into_iter()
            .map(|i| {
                let (fluid, amount) = recipes::recipe_ingredient(host, i)?;
                Ok(FluidIngredient {
                    fluid: fluid.key(),
                    amount,
                })
            })
            .collect::<Read<_>>()?,
        results: made
            .into_iter()
            .map(|o| {
                Ok(ProcessingOutput {
                    stack: recipes::result(host, o)?,
                    chance: recipes::chance(o)?,
                })
            })
            .collect::<Read<_>>()?,
        fluid_results: poured
            .into_iter()
            .map(|o| {
                let (fluid, amount) = recipes::recipe_fluid(o)?;
                crate::glue::fluids::handler::stack_of(host, fluid, amount)
                    .ok_or_else(|| forms::LeftOut::Missing(format!("no fluid for {o}")))
            })
            .collect::<Read<_>>()?,
        heat: crate::api::basin::heat_condition_of(heat),
        processing_time: recipes::processing_time(json),
        json: json.to_string(),
    })
}

/// `HeatCondition.CODEC`: a name it doesn't know refuses the file.
fn heat_of(name: &str) -> Option<basin::HeatReq> {
    let read = basin::HeatReq::read(Some(name));
    (name == "none" || read != basin::HeatReq::None).then_some(read)
}

/// `SizedFluidIngredient.test`.
pub(crate) fn takes_fluid(host: &dyn Host, wants: &FluidIngredient, fluid: &FluidStack) -> bool {
    let has = crate::glue::fluids::handler::fluid_of(host, &FluidResource::of(fluid));
    fluid.amount >= wants.amount
        && tank::Ingredient::of_key(&wants.fluid)
            .zip(has)
            .is_some_and(|(wants, has)| wants.test(has))
}

/// What addons made of other types' recipes: for the saw, and for the deployer.
#[derive(Default)]
pub(super) struct Made {
    pub cutting: Vec<processing::Recipe>,
    pub deploying: Vec<deployer::Recipe>,
}

pub(super) fn convert(host: &dyn ReloadContext) -> Made {
    let mut all = Made::default();
    for Conversion {
        id,
        source,
        convert,
    } in read(&CONVERSIONS)
    {
        let mut made = Made::default();
        for file in host.recipes_of_type(&source).iter() {
            let json = file.json.to_string();
            let recipe = SourceRecipe {
                id: &file.id,
                json: &json,
            };
            let converted =
                Role::RecipeConversion.call(id.as_str(), "convert", || convert(&recipe));
            let Some(converted) = converted else {
                // It panicked: none of what it made is kept.
                made = Made::default();
                break;
            };
            if !processing::can_be_automated(&file.id) {
                continue;
            }
            for one in converted {
                if read_made(host, &file.id, &one, &mut made).is_none() {
                    log::warn!(
                        "create: `{id}` made a recipe of `{}` that can't be read: {one:?}",
                        file.id
                    );
                }
            }
        }
        all.cutting.extend(made.cutting);
        all.deploying.extend(made.deploying);
    }
    all
}

/// Reads one made recipe into its machine's list.
fn read_made(host: &dyn ReloadContext, id: &str, one: &Converted, made: &mut Made) -> Option<()> {
    let file = |kind: &str, json: &str| {
        let json: Value = from_str(json).ok()?;
        Some(Recipe::new(id, kind, json.into()))
    };
    match one {
        Converted::Cutting(json) => {
            let recipe = recipes::processing_of(host, &file("create:cutting", json)?).ok()?;
            (recipe.ingredients.len() == 1).then(|| made.cutting.push(recipe))
        }
        Converted::Deploying(json) => {
            let recipe = recipes::application_of(host, &file("create:deploying", json)?).ok()?;
            made.deploying.push(recipe);
            Some(())
        }
    }
}

pub(crate) fn recipes(kind: &str) -> Option<Vec<ProcessingRecipe>> {
    recipes::with(|r| r.addon_processing.get(kind).cloned()).flatten()
}

pub(crate) fn find(
    host: &dyn ServerHost,
    kind: &str,
    stack: &ItemStack,
) -> Option<ProcessingRecipe> {
    let item = stacks::id(host, stack);
    recipes::with(|r| {
        r.addon_processing
            .get(kind)?
            .iter()
            .find(|r| match r.ingredients.as_slice() {
                [only] => only.contains(&item),
                _ => false,
            })
            .cloned()
    })
    .flatten()
}

pub(crate) fn roll(
    host: &mut dyn ServerHost,
    level: LevelRef,
    recipe: &ProcessingRecipe,
) -> Vec<ItemStack> {
    recipe
        .results
        .iter()
        .filter_map(|out| {
            let count = processing::rolled_count(out.stack.count(), out.chance, || {
                level
                    .with_random(&mut *host, |r| r.next_float())
                    .unwrap_or_default()
            });
            (count > 0).then(|| items::with_count(&out.stack, count))?
        })
        .collect()
}

/// Whether any addon answers deployers' searches.
pub(super) fn searched() -> bool {
    !SEARCHES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .is_empty()
}

/// What addons made of a deployer's search.
pub(super) enum Searched {
    /// Create's own recipe, or none, stands.
    Kept,
    Instead(deployer::Recipe),
    Cancelled,
}

/// Asks the addons about the deployer at `at`, holding `held` over `stack`, after Create found a
/// sequenced assembly's step, a recipe of its own, or none (`found`).
pub(super) fn search(
    host: &dyn ServerHost,
    level: LevelRef,
    at: [i32; 3],
    stack: &ItemStack,
    held: &ItemStack,
    found: Found,
) -> Searched {
    let mut priority = match found {
        Found::Sequenced => SEQUENCED_ASSEMBLY_PRIORITY,
        Found::Deploying => DEPLOYING_PRIORITY,
        Found::Nothing => 0,
    };
    let mut instead = None;
    for (id, search) in read(&SEARCHES) {
        let asked = DeployerSearch {
            host,
            level,
            deployer: at,
            stack,
            held,
            priority,
        };
        match Role::DeployerSearch.call(id.as_str(), "search", || search(&asked)) {
            Some(Some(DeployerAnswer::Cancel)) => return Searched::Cancelled,
            Some(Some(DeployerAnswer::Recipe(recipe))) if recipe.priority > priority => {
                priority = recipe.priority;
                instead = Some((id, recipe));
            }
            _ => {}
        }
    }
    instead.map_or(Searched::Kept, |(id, recipe)| {
        Searched::Instead(as_engine(host, id, recipe))
    })
}

/// What Create's own search found.
#[derive(Clone, Copy)]
pub(super) enum Found {
    Sequenced,
    Deploying,
    Nothing,
}

fn as_engine(host: &dyn ServerHost, id: String, recipe: DeployerRecipe) -> deployer::Recipe {
    deployer::Recipe {
        id,
        target: Vec::new(),
        tool: Vec::new(),
        results: recipe
            .results
            .iter()
            .filter(|(stack, _)| stack.count() > 0)
            .map(|(stack, chance)| processing::Output {
                item: items::key_of(host, stack),
                count: stack.count().min(255) as u8,
                chance: *chance,
            })
            .collect(),
        keep_held: recipe.keep_held,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::basin::HeatCondition;
    use crate::api::recipes::{
        RecipeLimits, find, recipes as loaded, register_conversion, register_deployer_search,
        register_recipe_type, roll,
    };
    use crate::glue::processing::deployer::{deployer_on_belt, deployer_on_depot};
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::{with_test_world, with_world};
    use crate::platform::prelude::BlockStatesHost as _;
    use crate::platform::serde_json::json;
    use crate::platform::{Compound, Hooks, LegacyRandomSource, ModEntry, RegistrationContext};
    use create_engine::belt;
    use create_engine::deployer::{Deployer, State};
    use std::sync::atomic::{AtomicU8, Ordering};

    const DEPLOYER: &str = "create:deployer[axis_along_first=false,facing=down]";
    const DEPOT: [i32; 3] = [2, 64, 6];
    const OVER: [i32; 3] = [2, 66, 6];
    const KNIFE: &str = "mymod:knife";
    const MELON: &str = "mymod:melon";
    const SLICE: &str = "mymod:slice";
    const RIND: &str = "mymod:rind";
    const MAGNET: &str = "mymod:magnet";
    const ITEMS: [&str; 5] = [KNIFE, MELON, SLICE, RIND, MAGNET];
    const MAGNETIZING: &str = "mymod:magnetizing";
    const SOAKING: &str = "mymod:soaking";
    const BOARD: &str = "farm:cutting";

    /// What the addon answers a deployer: 0 nothing, 1 a recipe under Create's, 2 one above, 3 no
    /// recipe, 4 a panic, 5 one of six results.
    static ANSWER: AtomicU8 = AtomicU8::new(0);

    #[derive(Default)]
    struct Addon;

    #[crate::platform::sunrise_mod]
    impl Hooks for Addon {
        fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
            register_recipe_type(r, MAGNETIZING, RecipeLimits::new(1, 1)).unwrap();
            // Again, and as a basin type too: the game is told of the type once.
            let limits = RecipeLimits::new(2, 3).with_duration();
            register_recipe_type(r, MAGNETIZING, limits).unwrap();
            let limits = RecipeLimits::new(1, 5).with_fluids(2, 1).with_heat();
            register_recipe_type(r, SOAKING, limits).unwrap();
            crate::api::basin::register_recipe_type(r, MAGNETIZING).unwrap();
            assert!(register_recipe_type(r, "create:magnetizing", limits).is_err());
            assert!(register_recipe_type(r, "magnetizing", limits).is_err());
            register_conversion("mymod:board", BOARD, from_board).unwrap();
            register_conversion("mymod:broken", BOARD, |recipe| {
                assert!(!recipe.id.ends_with("_last"), "at the last one");
                from_board(recipe)
            })
            .unwrap();
            register_deployer_search("mymod:search", answer).unwrap();
        }
    }

    /// A cutting board's recipe for the deployer with its tool, and the saw with any.
    fn from_board(recipe: &SourceRecipe<'_>) -> Vec<Converted> {
        let json: Value = from_str(recipe.json).unwrap();
        let (item, made) = (&json["ingredients"][0], &json["result"]);
        vec![
            Converted::Deploying(
                json!({
                    "ingredients": [item, json["tool"]], "results": made, "keep_held_item": true,
                })
                .to_string(),
            ),
            Converted::Cutting(
                json!({"ingredients": [item], "results": made, "processing_time": 20}).to_string(),
            ),
            Converted::Cutting("{}".into()),
        ]
    }

    fn answer(search: &DeployerSearch<'_>) -> Option<DeployerAnswer> {
        assert_eq!(search.deployer, OVER);
        assert_eq!(search.held.item().id(search.host), Some(KNIFE));
        if search.stack.item().id(search.host) != Some(MELON) {
            return None;
        }
        let rind = |count| {
            let mut rind = stacks::stack(search.host, RIND, count).unwrap();
            rind.set_damage(3);
            rind
        };
        let recipe = |priority| DeployerRecipe::new(priority, vec![rind(1)]).keep_held();
        match ANSWER.load(Ordering::Relaxed) {
            1 => Some(DeployerAnswer::Recipe(recipe(search.priority))),
            2 => Some(DeployerAnswer::Recipe(
                recipe(search.priority + 1).with_chance(rind(2), 0.0),
            )),
            5 => Some(DeployerAnswer::Recipe(DeployerRecipe::new(
                search.priority + 1,
                (1..=6).map(rind).collect(),
            ))),
            3 => Some(DeployerAnswer::Cancel),
            4 => panic!("no answer"),
            _ => None,
        }
    }

    fn with_addon(test: &str, f: fn(&mut TestServer)) {
        isolated_assembly(
            &format!("glue::processing::addon_recipes::tests::{test}"),
            || {
                let (mut s, mut world) = TestServer::with_create_and_addon(
                    &[(DEPLOYER, 0)],
                    &ITEMS,
                    Some(ModEntry::new("mymod", Box::new(Addon))),
                );
                let state = crate::glue::states::id(s.state(DEPLOYER)).unwrap();
                world.block_loaded(0, OVER, state);
                s.random = Some(LegacyRandomSource::new(24));
                // The books are read only with Create's data there.
                let pressing = json!({"ingredients": [RIND], "results": [{"id": SLICE}]});
                s.set_recipes("create:pressing", &[("create:pressing/rind", pressing)]);
                with_test_world(world, || {
                    let kind = crate::glue::kinetics::kind().unwrap();
                    s.with_entity(OVER, DEPLOYER, kind, Compound::new());
                    s.whole_transactions = true;
                    with_world(|w| {
                        let mut saved = w.dims[0].kinetics.saved_state(OVER).unwrap();
                        saved.speed = 128.0;
                        assert!(w.dims[0].kinetics.restore_state(OVER, saved));
                    });
                    f(&mut s);
                    recipes::clear();
                });
            },
        );
    }

    fn load(s: &TestServer) {
        crate::glue::processing::Processing.tags_updated(s);
    }

    #[test]
    fn an_addon_machine_runs_recipes_of_its_own_type() {
        with_addon("an_addon_machine_runs_recipes_of_its_own_type", |s| {
            assert_eq!(loaded(MAGNETIZING), None, "before they load");
            let magnet = json!({
                "type": MAGNETIZING, "ingredients": [MELON], "field": 2.5,
                "processing_time": 40,
                "results": [
                    {"id": MAGNET, "count": 3}, {"id": RIND, "count": 40, "chance": 0.5},
                    {"id": SLICE, "chance": 1e-9},
                ],
            });
            let two = json!({
                "ingredients": [RIND, SLICE], "results": [{"id": MAGNET}],
            });
            let gone = json!({"ingredients": [MELON], "results": [{"id": "mymod:gone"}]});
            let wet = json!({
                "ingredients": [{"fluid": "minecraft:water", "amount": 10}],
                "results": [{"id": MAGNET}],
            });
            // Create refuses a chance that isn't above 0, and what is over the type's limits.
            let never = json!({
                "ingredients": [MELON], "results": [{"id": MAGNET, "chance": 0.0}],
            });
            let hot = json!({
                "ingredients": [MELON], "results": [{"id": MAGNET}],
                "heat_requirement": "heated",
            });
            let files = [
                ("mymod:a_never", never),
                ("mymod:a_hot", hot),
                ("mymod:a_gone", gone),
                ("mymod:b_wet", wet),
                ("mymod:c_magnet", magnet.clone()),
                ("mymod:d_two", two),
            ];
            s.set_recipes(MAGNETIZING, &files);
            load(s);
            let ids: Vec<String> = loaded(MAGNETIZING)
                .unwrap()
                .into_iter()
                .map(|r| r.id)
                .collect();
            assert_eq!(ids, ["mymod:c_magnet", "mymod:d_two"]);
            assert_eq!(loaded("mymod:other"), None);

            let melon = s.stack(MELON, 5);
            let found = find(s, MAGNETIZING, &melon).unwrap();
            assert_eq!((&*found.id, found.processing_time), ("mymod:c_magnet", 40));
            assert_eq!(found.recipe_type, MAGNETIZING);
            assert_eq!(from_str::<Value>(&found.json).unwrap(), magnet);
            assert_eq!(find(s, "create:pressing", &s.stack(RIND, 1)), None);
            // One of two ingredients isn't the item's own recipe.
            assert_eq!(find(s, MAGNETIZING, &s.stack(RIND, 1)), None);

            let level = s.level().level;
            let mut rinds = Vec::new();
            for _ in 0..8 {
                let made = roll(s, level, &found);
                let [magnets, some] = made.as_slice() else {
                    panic!("{made:?}");
                };
                assert_eq!((&*stacks::id(s, magnets), magnets.count()), (MAGNET, 3));
                assert_eq!(stacks::id(s, some), RIND);
                rinds.push(some.count());
            }
            assert!(rinds.iter().all(|n| (5..36).contains(n)), "{rinds:?}");
            assert!(
                rinds.iter().any(|n| *n != rinds[0]),
                "each call rolls again"
            );
        });
    }

    /// A type that takes fluids and heat has them read with each recipe.
    #[test]
    fn an_addon_type_s_fluids_and_heat_are_read() {
        with_addon("an_addon_type_s_fluids_and_heat_are_read", |s| {
            s.resolve_fluids(&["minecraft:water", "minecraft:lava", "create:honey"]);
            let soak = json!({
                "ingredients": [
                    {"type": "neoforge:single", "fluid": "minecraft:water", "amount": 250},
                    MELON,
                    {"type": "neoforge:tag", "tag": "c:honey", "amount": 10},
                ],
                "results": [{"id": "minecraft:lava", "amount": 20}, {"id": RIND}],
                "heat_requirement": "superheated",
            });
            let timed = json!({
                "ingredients": [RIND], "results": [{"id": MAGNET}], "processing_time": 9,
            });
            let warm = json!({
                "ingredients": [RIND], "results": [{"id": MAGNET}],
                "heat_requirement": "warm",
            });
            let files = [
                ("mymod:soak", soak),
                ("mymod:timed", timed),
                ("mymod:warm", warm),
            ];
            s.set_recipes(SOAKING, &files);
            load(s);
            let all = loaded(SOAKING).unwrap();
            let [soak] = all.as_slice() else {
                panic!("{all:?}");
            };
            assert_eq!(find(s, SOAKING, &s.stack(MELON, 1)).as_ref(), Some(soak));
            assert_eq!(soak.ingredients, [[MELON]]);
            assert_eq!(soak.heat, HeatCondition::Superheated);
            let [water, honey] = soak.fluid_ingredients.as_slice() else {
                panic!("{soak:?}");
            };
            assert_eq!((&*water.fluid, water.amount), ("minecraft:water", 250));
            assert_eq!((&*honey.fluid, honey.amount), ("#c:honey", 10));
            let of = |id: &str, n| FluidStack::new(s.fluid_key(id).unwrap(), n);
            assert_eq!(soak.fluid_results, [of("minecraft:lava", 20)]);
            assert!(water.test(s, &of("minecraft:water", 250)));
            assert!(!water.test(s, &of("minecraft:water", 249)), "too little");
            assert!(!water.test(s, &of("minecraft:lava", 250)));
            assert!(honey.test(s, &of("create:honey", 10)));
            assert!(!honey.test(s, &of("minecraft:water", 10)));
        });
    }

    #[test]
    fn another_types_recipes_join_the_saws_and_the_deployers() {
        with_addon(
            "another_types_recipes_join_the_saws_and_the_deployers",
            |s| {
                let board = |item: &str| {
                    json!({
                        "ingredients": [item], "tool": KNIFE,
                        "result": [{"id": SLICE, "count": 7}],
                    })
                };
                let own = |held: &str| {
                    json!({
                        "ingredients": [MELON, held], "results": [{"id": RIND}],
                    })
                };
                let applied = own(MAGNET);
                let cut =
                    |item: &str, made: Value| json!({"ingredients": [item], "results": [made]});
                let mut worn = json!({"id": KNIFE});
                worn["components"] = json!({"minecraft:damage": 7, "minecraft:rarity": "epic"});
                let five = vec![json!({"id": SLICE}); 5];
                s.set_recipes(
                    "create:cutting",
                    &[
                        (
                            "create:cutting/hand_manual_only",
                            cut(MAGNET, json!({"id": RIND})),
                        ),
                        ("create:cutting/slice", cut(SLICE, worn)),
                        (
                            "create:cutting/five",
                            json!({
                                "ingredients": [SLICE], "results": five,
                            }),
                        ),
                    ],
                );
                s.set_recipes("create:deploying", &[("create:deploying/own", own(RIND))]);
                s.set_recipes("create:item_application", &[("create:applied", applied)]);
                s.set_recipes(
                    BOARD,
                    &[
                        ("farm:cutting/melon", board(MELON)),
                        ("farm:cutting/magnet_manual_only", board(MAGNET)),
                        ("farm:cutting/rind_last", board(RIND)),
                    ],
                );
                load(s);
                // The second conversion panicked at the last recipe: nothing it made is there.
                assert!(Role::RecipeConversion.dropped("mymod:broken"));
                assert!(!Role::RecipeConversion.dropped("mymod:board"));
                recipes::with(|r| {
                    let ids: Vec<&str> = r.deploying.iter().map(|r| &*r.id).collect();
                    assert_eq!(
                        ids,
                        [
                            "create:deploying/own",
                            "farm:cutting/melon",
                            "farm:cutting/rind_last",
                            "create:applied"
                        ]
                    );
                    let cut = deployer::find(&r.deploying, MELON, KNIFE).unwrap();
                    assert!(cut.keep_held);
                    assert_eq!((&*cut.results[0].item, cut.results[0].count), (SLICE, 7));
                    let sawn = |item: &str| -> Vec<(String, i32)> {
                        let found = r.cutting.matching(item).into_iter();
                        found
                            .map(|i| (r.cutting.get(i).id.clone(), r.cutting.get(i).time))
                            .collect()
                    };
                    assert_eq!(sawn(MELON), [("farm:cutting/melon".to_owned(), 20)]);
                    assert!(sawn(MAGNET).is_empty(), "by hand only");
                    // One of five results is over the saw's four; what is made keeps its data.
                    let [slice] = r.cutting.matching(SLICE)[..] else {
                        panic!("{:?}", sawn(SLICE));
                    };
                    let made = &r.cutting.get(slice).results[0].item;
                    let made = stacks::stack(&*s, made, 1).unwrap();
                    assert_eq!((&*stacks::id(&*s, &made), made.damage()), (KNIFE, 7));
                    assert_eq!(
                        items::key_of(&*s, &made),
                        r.cutting.get(slice).results[0].item
                    );
                })
                .unwrap();
                // Gone from the data, gone from the machines.
                s.set_recipes(BOARD, &[]);
                load(s);
                recipes::with(|r| {
                    assert!(r.cutting.matching(MELON).is_empty());
                    assert_eq!(r.deploying.len(), 2);
                })
                .unwrap();
            },
        );
    }

    #[test]
    fn sand_paper_by_hand_and_an_assembly_keep_their_results_data() {
        with_addon(
            "sand_paper_by_hand_and_an_assembly_keep_their_results_data",
            |s| {
                let worn = json!({"id": KNIFE, "components": {"minecraft:damage": 7}});
                let polishing = json!({"ingredients": [RIND], "results": [worn]});
                s.set_recipes("create:sandpaper_polishing", &[("mymod:polish", polishing)]);
                let assembly = json!({
                    "ingredient": MELON, "transitional_item": {"id": SLICE}, "loops": 1,
                    "sequence": [{"type": "create:pressing", "ingredients": [SLICE]}],
                    "results": [worn],
                });
                s.set_recipes("create:sequenced_assembly", &[("mymod:assembly", assembly)]);
                load(s);
                let made = crate::glue::items::sandpaper::polished(s, &s.stack(RIND, 1)).unwrap();
                assert_eq!((&*stacks::id(s, &made), made.damage()), (KNIFE, 7));
                let result = recipes::with(|r| r.sequenced[0].results[0].item.clone()).unwrap();
                let made = stacks::stack(&*s, &result, 1).unwrap();
                assert_eq!((&*stacks::id(s, &made), made.damage()), (KNIFE, 7));
            },
        );
    }

    /// The deployer back at the top of its stroke, holding five knives.
    fn at_top() -> Deployer {
        Deployer {
            state: State::Retracting,
            timer: 1000,
            held: Some((KNIFE.into(), 5)),
            initialized: true,
            ..Default::default()
        }
    }

    /// A deployer's stroke on five melons on a depot: the knives left, the melons left, and what
    /// came out of one.
    fn on_depot(s: &mut TestServer) -> (u8, u32, Option<ItemStack>) {
        s.container(DEPOT, "minecraft:barrel", create_engine::depot::SLOTS);
        s.put_slot(DEPOT, 0, Some(s.stack(MELON, 5)));
        let mut held = create_engine::depot::Held::new(0, false);
        held.locked = true;
        with_world(|w| {
            w.dims[0].deployers.insert(OVER, at_top());
            w.dims[0].depots.insert(DEPOT, Some(held));
        });
        deployer_on_depot(&mut s.level(), DEPOT);
        let knives = with_world(|w| w.dims[0].deployers[&OVER].held.clone().map_or(0, |h| h.1));
        let melons = s.level().slot(DEPOT, 0).map_or(0, |i| i.count());
        let outputs = create_engine::depot::OUTPUTS;
        let made: Vec<ItemStack> = outputs.filter_map(|i| s.level().slot(DEPOT, i)).collect();
        assert!(made.len() < 2, "{made:?}");
        (knives.unwrap(), melons, made.into_iter().next())
    }

    #[test]
    fn an_addon_answers_a_deployers_search_by_priority() {
        with_addon("an_addon_answers_a_deployers_search_by_priority", |s| {
            let slicing = json!({
                "ingredients": [MELON, KNIFE], "results": [{"id": SLICE}],
            });
            s.set_recipes("create:deploying", &[("create:deploying/slice", slicing)]);
            load(s);
            let slice = Some(s.stack(SLICE, 1));
            let mut rind = s.stack(RIND, 1);
            rind.set_damage(3);
            let rind = Some(rind);
            let mut ask = |answer: u8| {
                ANSWER.store(answer, Ordering::Relaxed);
                on_depot(s)
            };
            assert_eq!(ask(0), (4, 4, slice.clone()));
            assert_eq!(ask(1), (4, 4, slice.clone()), "not above Create's own");
            // Above it: its result, wear and all, and the knives are kept.
            assert_eq!(ask(2), (5, 4, rind));
            assert_eq!(ask(3), (5, 5, None), "called off");

            // A belt asks the same way.
            let mut on_belt = |answer: u8| {
                ANSWER.store(answer, Ordering::Relaxed);
                let mut item = belt::Item::new(MELON.to_owned(), 5, 0, false);
                let mut lv = s.level();
                deployer_on_belt(&mut lv, DEPOT, &mut item, true, at_top(), 128.0)
            };
            let belt::Process::Convert { held, outputs } = on_belt(2) else {
                panic!("it was worked on");
            };
            assert_eq!(held[0].count, 4);
            assert_eq!(items::base(&outputs[0].item), RIND);
            assert!(matches!(on_belt(3), belt::Process::Pass));
            // An offered recipe is no file: all its results come out.
            let belt::Process::Convert { outputs, .. } = on_belt(5) else {
                panic!("it was worked on");
            };
            assert_eq!(outputs.len(), 6);

            // A panic leaves the recipe Create found.
            ANSWER.store(4, Ordering::Relaxed);
            assert_eq!(on_depot(s), (4, 4, slice.clone()));
            assert!(Role::DeployerSearch.dropped("mymod:search"));
            ANSWER.store(3, Ordering::Relaxed);
            assert_eq!(on_depot(s), (4, 4, slice), "not asked again");
        });
    }
}
