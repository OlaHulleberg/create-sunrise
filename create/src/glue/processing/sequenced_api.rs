//! `create::api::sequenced`: sequenced assembly as an addon's machine asks for it
//! (`SequencedAssemblyRecipe.getRecipes` and `advance`), over the recipes in force.

use super::{recipes, stacks};
use crate::api::sequenced::{Advanced, Progress, Step};
use crate::platform::{ItemStack, LevelRef, ServerHost};
use create_engine::sequenced;

pub(crate) fn progress(stack: &ItemStack) -> Option<Progress> {
    let at = stacks::sequenced_progress(stack)?;
    Some(Progress {
        recipe: at.id,
        step: at.step,
        fraction: stacks::sequenced_fraction(stack),
    })
}

fn step_of(
    books: &recipes::Recipes,
    a: &sequenced::Assembly,
    s: &sequenced::Step,
    at: Option<&sequenced::Progress>,
) -> Step {
    let done = at.map_or(0, |p| p.step);
    let json = books
        .sequenced_json
        .get(&a.id)
        .and_then(|steps| steps.get(done as usize % steps.len().max(1)))
        .cloned()
        .unwrap_or_default();
    api_step(&a.id, s, done, a.total_steps(), json)
}

/// Step `s` of assembly `recipe`, `done` of its `total` steps before it, written as `json`.
pub(super) fn api_step(
    recipe: &str,
    s: &sequenced::Step,
    done: u32,
    total: u32,
    json: String,
) -> Step {
    Step {
        recipe: recipe.to_owned(),
        recipe_type: s.kind.clone(),
        step: done,
        total,
        processing_time: s.time,
        with_items: s.with.clone(),
        with_fluid: s.fluid.clone(),
        keep_held_item: s.keep_held,
        json,
    }
}

pub(crate) fn next_steps(host: &dyn ServerHost, stack: &ItemStack, kind: &str) -> Vec<Step> {
    let item = stacks::id(host, stack);
    let at = stacks::sequenced_progress(stack);
    recipes::with(|r| {
        sequenced::steps_for(&r.sequenced, &item, at.as_ref(), kind)
            .into_iter()
            .map(|(a, s)| step_of(r, a, s, at.as_ref()))
            .collect()
    })
    .unwrap_or_default()
}

pub(crate) fn advance(
    host: &mut dyn ServerHost,
    level: LevelRef,
    stack: &ItemStack,
    step: &Step,
) -> Option<Advanced> {
    let item = stacks::id(&*host, stack);
    let at = stacks::sequenced_progress(stack);
    // Still at that step, of the recipe as it is loaded now.
    let assembly = recipes::with(|r| {
        sequenced::steps_for(&r.sequenced, &item, at.as_ref(), &step.recipe_type)
            .into_iter()
            .find(|(a, s)| a.id == step.recipe && step_of(r, a, s, at.as_ref()) == *step)
            .map(|(a, _)| a.clone())
    })
    .flatten()?;
    // `level.random`, asked for the last step's roll alone.
    let mut gone = false;
    let made = assembly.advance(at.as_ref(), || {
        let roll = level.with_random(&mut *host, |r| r.next_float());
        gone = roll.is_none();
        roll.unwrap_or_default()
    });
    if gone {
        return None;
    }
    match made {
        sequenced::Advanced::Next {
            item,
            progress,
            fraction,
        } => {
            let mut next = stacks::stack(&*host, &item, 1)?;
            stacks::set_sequenced_progress(&mut next, &progress.id, progress.step, fraction);
            Some(Advanced::Next(next))
        }
        sequenced::Advanced::Done { item, count } => {
            stacks::stack(&*host, &item, u32::from(count)).map(Advanced::Done)
        }
        sequenced::Advanced::Nothing => Some(Advanced::Nothing),
    }
}

#[cfg(test)]
mod tests {
    use crate::api::sequenced::{
        Advanced, Step, StepTypeError, TransitionalItemError, advance, next_step, next_steps,
        progress, register_step_type, register_transitional_item,
    };
    use crate::glue::processing::{assembly_steps, recipes, stacks};
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::serde_json::{Value, from_str, json};
    use crate::platform::text::TextContent;
    use crate::platform::{ClientHost, ModEntry, RegistrationContext, Text};

    const WIRE: &str = "mymod:wire";
    const HALF: &str = "mymod:incomplete_coil";
    const COIL: &str = "mymod:coil";
    const SCRAP: &str = "mymod:scrap";
    const CHARGING: &str = "mymod:charging";
    const COILS: &str = "mymod:sequenced_assembly/coil";
    const OTHER: &str = "mymod:sequenced_assembly/other";

    fn charging(_: &dyn ClientHost, step: &Step) -> Text {
        let json: Value = from_str(&step.json).unwrap();
        // One with no energy is the addon's own mistake.
        let energy = json["energy"].as_u64().unwrap();
        Text::literal(format!("Charge with {energy}"))
    }

    fn replaced(_: &dyn ClientHost, _: &Step) -> Text {
        unreachable!("replaced by a second registration")
    }

    /// An addon with its own step type, that gives its transitional item the bar, asking twice.
    #[derive(Default)]
    struct Addon;

    #[crate::platform::sunrise_mod]
    impl crate::platform::Hooks for Addon {
        fn register(&self, r: &mut dyn crate::platform::Registrar, _: &RegistrationContext) {
            assert_eq!(register_step_type(CHARGING, replaced), Ok(()));
            assert_eq!(register_step_type(CHARGING, charging), Ok(()));
            for bad in ["charging", "mymod:", "MyMod:charging"] {
                assert_eq!(
                    register_step_type(bad, charging),
                    Err(StepTypeError::InvalidId { id: bad.into() })
                );
            }
            for reserved in ["create:mixing", "minecraft:smelting"] {
                assert_eq!(
                    register_step_type(reserved, charging),
                    Err(StepTypeError::ReservedNamespace {
                        id: reserved.into()
                    })
                );
            }
            assert_eq!(register_transitional_item(r, HALF), Ok(()));
            assert_eq!(register_transitional_item(r, HALF), Ok(()));
            for bad in ["coil", "mymod:", "MyMod:coil"] {
                assert_eq!(
                    register_transitional_item(r, bad),
                    Err(TransitionalItemError::InvalidId { item: bad.into() })
                );
            }
            for reserved in ["create:incomplete_track", "minecraft:stick"] {
                assert_eq!(
                    register_transitional_item(r, reserved),
                    Err(TransitionalItemError::ReservedNamespace {
                        item: reserved.into()
                    })
                );
            }
        }
    }

    /// Wire is charged (the addon's own type) and pressed, twice over, into a coil.
    fn coil() -> Value {
        json!({
            "ingredient": {"item": WIRE},
            "transitional_item": {"id": HALF},
            "sequence": [
                {"type": CHARGING, "energy": 4000, "processing_time": 30},
                {"type": "create:pressing"},
            ],
            "loops": 2,
            "results": [{"id": COIL, "count": 3}],
        })
    }

    fn load(s: &mut TestServer, recipes: &[(&str, Value)]) {
        // The books are read only with Create's data there.
        let pressing = json!({"ingredients": [{"item": COIL}], "results": [{"id": SCRAP}]});
        s.set_recipes("create:pressing", &[("create:pressing/scrap", pressing)]);
        s.set_recipes("create:sequenced_assembly", recipes);
        crate::glue::processing::Processing.tags_updated(&*s);
    }

    fn with_coils(test: &str, f: impl FnOnce(&mut TestServer)) {
        isolated_assembly(
            &format!("glue::processing::sequenced_api::tests::{test}"),
            || {
                let (mut s, world) = TestServer::with_create_and_addon(
                    &[],
                    &[WIRE, HALF, COIL, SCRAP],
                    Some(ModEntry::new("mymod", Box::new(Addon))),
                );
                s.random = Some(crate::platform::LegacyRandomSource::new(26));
                with_test_world(world, || {
                    load(&mut s, &[(COILS, coil())]);
                    f(&mut s);
                    recipes::clear();
                });
            },
        );
    }

    fn made(s: &mut TestServer, stack: &crate::platform::ItemStack, step: &Step) -> Advanced {
        let level = s.level().level;
        advance(s, level, stack, step).expect("still at that step")
    }

    #[test]
    fn an_addon_machine_takes_an_item_through_its_assembly() {
        with_coils("an_addon_machine_takes_an_item_through_its_assembly", |s| {
            let mut stack = s.stack(WIRE, 5);
            assert_eq!(progress(&stack), None);
            for done in 0..4 {
                let (kind, other) = match done % 2 {
                    0 => (CHARGING, "create:pressing"),
                    _ => ("create:pressing", CHARGING),
                };
                assert_eq!(next_step(&*s, &stack, other), None, "step {done}");
                let step = next_step(&*s, &stack, kind).expect("its step");
                assert_eq!((&*step.recipe, step.step, step.total), (COILS, done, 4));
                assert_eq!(step.recipe_type, kind);
                let written: Value = from_str(&step.json).unwrap();
                assert_eq!(written, coil()["sequence"][done as usize % 2]);
                let time = if kind == CHARGING { 30 } else { 0 };
                assert_eq!(step.processing_time, time);
                match made(s, &stack, &step) {
                    Advanced::Next(next) => {
                        assert!(done < 3);
                        assert_eq!((&*stacks::id(&*s, &next), next.count()), (HALF, 1));
                        let at = progress(&next).expect("marked");
                        assert_eq!((&*at.recipe, at.step), (COILS, done + 1));
                        assert_eq!(at.fraction, (done + 1) as f32 / 4.0);
                        stack = next;
                    }
                    Advanced::Done(coils) => {
                        assert_eq!(done, 3);
                        assert_eq!((&*stacks::id(&*s, &coils), coils.count()), (COIL, 3));
                        assert_eq!(progress(&coils), None);
                    }
                    Advanced::Nothing => panic!("it has a result"),
                }
            }
        });
    }

    #[test]
    fn a_step_no_longer_there_makes_nothing() {
        with_coils("a_step_no_longer_there_makes_nothing", |s| {
            let level = s.level().level;
            let wire = s.stack(WIRE, 1);
            let first = next_step(&*s, &wire, CHARGING).unwrap();
            let Advanced::Next(half) = made(s, &wire, &first) else {
                panic!("a step on");
            };
            // The item went on, or is another one.
            assert!(advance(s, level, &half, &first).is_none());
            let scrap = s.stack(SCRAP, 1);
            assert!(advance(s, level, &scrap, &first).is_none());
            // The transitional item without its progress is nobody's.
            let bare = s.stack(HALF, 1);
            assert!(next_step(&*s, &bare, "create:pressing").is_none());

            // A reload changed what the step takes: asked for before, it isn't run after.
            let second = next_step(&*s, &half, "create:pressing").unwrap();
            let mut changed = coil();
            changed["sequence"][0]["energy"] = json!(9000);
            load(s, &[(COILS, changed)]);
            assert!(advance(s, level, &wire, &first).is_none());
            // The other step is as it was.
            assert!(advance(s, level, &half, &second).is_some());

            // The recipe gone, the stack still says what it was in.
            load(s, &[]);
            assert!(next_step(&*s, &half, "create:pressing").is_none());
            assert!(advance(s, level, &half, &second).is_none());
            assert_eq!(progress(&half).unwrap().recipe, COILS);
        });
    }

    #[test]
    fn an_item_that_starts_several_assemblies_is_at_the_first_step_of_each() {
        with_coils(
            "an_item_that_starts_several_assemblies_is_at_the_first_step_of_each",
            |s| {
                let mut other = coil();
                other["sequence"][0]["energy"] = json!(100);
                other["results"] = json!([]);
                other["loops"] = json!(1);
                let mut pressed_first = coil();
                pressed_first["sequence"] = json!([{"type": "create:pressing"}]);
                load(
                    s,
                    &[
                        (COILS, coil()),
                        ("mymod:sequenced_assembly/pressed", pressed_first),
                        (OTHER, other),
                    ],
                );
                let wire = s.stack(WIRE, 1);
                let steps = next_steps(&*s, &wire, CHARGING);
                let ids: Vec<&str> = steps.iter().map(|s| &*s.recipe).collect();
                assert_eq!(ids, [COILS, OTHER]);
                // The one chosen goes on, and only that one.
                let Advanced::Next(half) = made(s, &wire, &steps[1]) else {
                    panic!("a step on");
                };
                let next = next_steps(&*s, &half, "create:pressing");
                assert_eq!(next.len(), 1);
                assert_eq!((&*next[0].recipe, next[0].total), (OTHER, 2));
                assert!(matches!(made(s, &half, &next[0]), Advanced::Nothing));
            },
        );
    }

    /// `getTransitionalItem().copyWithCount(1)` and `ProcessingOutput.getStack`: what the recipe
    /// says of its items beyond their ids is on them.
    #[test]
    fn what_a_step_makes_has_the_components_the_recipe_gives_it() {
        with_coils(
            "what_a_step_makes_has_the_components_the_recipe_gives_it",
            |s| {
                let named = |name: &str| json!({"minecraft:custom_name": name});
                let mut named_coil = coil();
                named_coil["loops"] = json!(1);
                named_coil["transitional_item"]["components"] = named("Half");
                named_coil["results"][0]["components"] = named("Whole");
                load(s, &[(COILS, named_coil)]);
                let name = |stack: &crate::platform::ItemStack| {
                    let components = stack.components().expect("its components").as_nbt();
                    match components.get(&"minecraft:custom_name".into()) {
                        Some(crate::platform::Tag::String(name)) => name.to_string_lossy(),
                        other => panic!("{other:?}"),
                    }
                };
                let wire = s.stack(WIRE, 1);
                let first = next_step(&*s, &wire, CHARGING).unwrap();
                let Advanced::Next(half) = made(s, &wire, &first) else {
                    panic!("a step on");
                };
                assert_eq!((&*stacks::id(&*s, &half), &*name(&half)), (HALF, "Half"));
                assert_eq!(progress(&half).unwrap().step, 1);
                let second = next_step(&*s, &half, "create:pressing").expect("still known");
                let Advanced::Done(whole) = made(s, &half, &second) else {
                    panic!("done");
                };
                assert_eq!((&*stacks::id(&*s, &whole), whole.count()), (COIL, 3));
                assert_eq!((&*name(&whole), progress(&whole)), ("Whole", None));
            },
        );
    }

    /// `SequencedRecipe.CODEC`, `ExtraCodecs.NON_NEGATIVE_INT` and `POSITIVE_FLOAT`.
    #[test]
    fn an_assembly_create_refuses_is_not_loaded() {
        with_coils("an_assembly_create_refuses_is_not_loaded", |s| {
            let wire = s.stack(WIRE, 1);
            let known = |s: &TestServer| next_step(s, &wire, CHARGING).is_some();
            assert!(known(s));
            for (key, bad, why) in [
                ("loops", json!(-1), "the `loops` -1"),
                ("loops", json!("two"), "the `loops` \"two\""),
                (
                    "results",
                    json!([{"id": COIL, "chance": 0}]),
                    "the `chance` 0",
                ),
                (
                    "results",
                    json!([{"id": COIL, "chance": -2.5}]),
                    "the `chance` -2.5",
                ),
                (
                    "transitional_item",
                    json!({"id": "mymod:gone"}),
                    "no item for the `transitional_item`",
                ),
                ("sequence", json!({}), "it has no `sequence`"),
            ] {
                let mut refused = coil();
                refused[key] = bad.clone();
                if key == "transitional_item" {
                    s.missing_items.insert("mymod:gone".into());
                }
                let said = recipes::read_assembly(&*s, COILS, &refused).err();
                assert!(
                    said.is_some_and(|said| said.starts_with(why)),
                    "{key}: {bad}"
                );
                load(s, &[(COILS, refused)]);
                assert!(!known(s), "{key}: {bad}");
            }
            for other in ["create:mixing", "mymod:unregistered", "minecraft:smelting"] {
                let mut refused = coil();
                refused["sequence"][1]["type"] = json!(other);
                load(s, &[(COILS, refused)]);
                assert!(!known(s), "{other}");
            }
            for good in [
                "create:cutting",
                "create:deploying",
                "create:filling",
                CHARGING,
            ] {
                let mut kept = coil();
                kept["sequence"][1]["type"] = json!(good);
                load(s, &[(COILS, kept)]);
                assert!(known(s), "{good}");
            }
        });
    }

    /// `key(arguments)` of translated text, `text` of literal text, and its colour.
    fn shown(text: &Text) -> String {
        let mut out = match &text.content {
            TextContent::Literal(s) => s.clone(),
            TextContent::Translatable { key, arguments, .. } => {
                let arguments: Vec<String> = arguments.iter().map(shown).collect();
                format!("{key}({})", arguments.join(", "))
            }
            other => panic!("{other:?}"),
        };
        out.extend(text.children.iter().map(shown));
        match &text.style.color {
            Some(color) => format!("{color}: {out}"),
            None => out,
        }
    }

    #[test]
    fn an_item_in_an_assembly_lists_the_steps_before_it() {
        with_coils("an_item_in_an_assembly_lists_the_steps_before_it", |s| {
            let mut every = coil();
            let sequence = every["sequence"].as_array_mut().unwrap();
            sequence.extend([
                json!({"type": "create:cutting"}),
                json!({
                    "type": "create:deploying",
                    "ingredients": [{"item": HALF}, {"item": SCRAP}],
                }),
                json!({
                    "type": "create:filling",
                    "ingredients": [{"item": HALF}, {"fluid": "minecraft:lava", "amount": 500}],
                }),
                // A deployer's step with nothing to hold, and an addon's that panics.
                json!({"type": "create:deploying", "ingredients": [{"item": HALF}]}),
                json!({"type": CHARGING}),
            ]);
            load(s, &[(COILS, every)]);
            let at = |s: &TestServer, step: u32| {
                let mut stack = s.stack(HALF, 1);
                stacks::set_sequenced_progress(&mut stack, COILS, step, 0.5);
                let lines = assembly_steps::tooltip(s, &stack);
                lines.iter().map(shown).collect::<Vec<_>>()
            };
            let head = |step: u32| {
                vec![
                    String::new(),
                    "gray: create.recipe.sequenced_assembly()".to_owned(),
                    format!("dark_gray: create.recipe.assembly.progress({step}, 14)"),
                ]
            };
            let mut expected = head(1);
            expected.extend(
                [
                    "aqua: create.recipe.assembly.next(create.recipe.assembly.pressing())",
                    "dark_aqua: -> create.recipe.assembly.cutting()",
                    "dark_aqua: -> create.recipe.assembly.deploying_item(mymod:scrap)",
                    "dark_aqua: -> create.recipe.assembly.spout_filling_fluid(minecraft:lava)",
                    "dark_aqua: -> Invalid",
                    "dark_aqua: -> Invalid",
                    // The callback that panicked is gone, for the step it could describe too.
                    "dark_aqua: -> Invalid",
                ]
                .map(str::to_owned),
            );
            assert_eq!(at(s, 1), expected);
            // The recipe is still one the server runs.
            load(s, &[(COILS, coil())]);
            let wire = s.stack(WIRE, 1);
            assert!(next_step(&*s, &wire, CHARGING).is_some());
        });
    }

    #[test]
    fn the_lines_stop_with_the_last_step_and_the_recipe() {
        with_coils("the_lines_stop_with_the_last_step_and_the_recipe", |s| {
            let lines = |s: &TestServer, stack: &crate::platform::ItemStack| {
                let lines = assembly_steps::tooltip(s, stack);
                lines.iter().map(shown).collect::<Vec<_>>()
            };
            let at = |s: &TestServer, step: u32| {
                let mut stack = s.stack(HALF, 1);
                stacks::set_sequenced_progress(&mut stack, COILS, step, 0.5);
                stack
            };
            let next = |lines: Vec<String>| lines[3..].to_vec();
            assert_eq!(
                next(lines(s, &at(s, 2))),
                [
                    "aqua: create.recipe.assembly.next(Charge with 4000)",
                    "dark_aqua: -> create.recipe.assembly.pressing()",
                ]
            );
            assert_eq!(
                next(lines(s, &at(s, 3))),
                ["aqua: create.recipe.assembly.next(create.recipe.assembly.pressing())"]
            );
            // Past the end: a recipe made shorter since.
            assert!(next(lines(s, &at(s, 9))).is_empty());
            // An item in no assembly, or in one that is gone or isn't loaded.
            assert!(lines(s, &s.stack(HALF, 1)).is_empty());
            let mut refused = coil();
            refused["sequence"][1]["type"] = json!("create:mixing");
            for recipes in [vec![(COILS, refused)], Vec::new()] {
                load(s, &recipes);
                assert!(lines(s, &at(s, 1)).is_empty());
            }
        });
    }
}
