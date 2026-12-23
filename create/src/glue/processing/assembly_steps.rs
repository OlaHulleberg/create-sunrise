//! The recipe types a sequenced assembly's steps may be of (`IAssemblyRecipe`): Create's four, and
//! those addons register (`create::api::sequenced`). A client describes a step by its type, in the
//! lines of an item part way through an assembly (`SequencedAssemblyRecipe.addToTooltip`).

use super::{recipes, sequenced_api, stacks};
use crate::api::sequenced::{DescribeStepFn, Step};
use crate::glue::addon_calls::Role;
use crate::platform::text::TextStyle;
use crate::platform::{ClientHost, Identifier, ItemStack, Text};
use create_engine::tank;
use std::sync::RwLock;

/// Create's recipes that are `IAssemblyRecipe`s.
const CREATES: [&str; 4] = [
    "create:pressing",
    "create:cutting",
    "create:deploying",
    "create:filling",
];

/// The addon types of this registration, each with what describes its steps.
static ADDON: RwLock<Vec<(String, DescribeStepFn)>> = RwLock::new(Vec::new());

/// A new registration starts: no addon has a step type yet.
pub(super) fn reset() {
    ADDON.write().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Lets steps be of recipe type `id`; a second call replaces what describes them.
pub(crate) fn register(id: &str, describe: DescribeStepFn) {
    let mut types = ADDON.write().unwrap_or_else(|e| e.into_inner());
    types.retain(|(known, _)| known != id);
    types.push((id.to_owned(), describe));
    drop(types);
    Role::AssemblyStep.registered(id);
}

/// Whether a step may be of recipe type `id`: an assembly with another isn't loaded
/// (`SequencedRecipe.CODEC`).
pub(super) fn known(id: &str) -> bool {
    CREATES.contains(&id) || describer(id).is_some()
}

fn describer(id: &str) -> Option<DescribeStepFn> {
    let types = ADDON.read().unwrap_or_else(|e| e.into_inner());
    types.iter().find(|(t, _)| t == id).map(|(_, f)| *f)
}

/// `getDescriptionForAssembly` of `step`'s recipe type.
fn describe(host: &dyn ClientHost, step: &Step) -> Text {
    let of = |key: &str, arguments: Vec<Text>| {
        Text::translate(format!("create.recipe.assembly.{key}"), arguments)
    };
    let described = match step.recipe_type.as_str() {
        "create:pressing" => Some(of("pressing", Vec::new())),
        "create:cutting" => Some(of("cutting", Vec::new())),
        "create:deploying" => step
            .with_items
            .as_ref()
            .and_then(|items| items.first())
            .and_then(|item| host.item_key(&Identifier::parse(item).ok()?))
            .and_then(|item| host.hover_name(&ItemStack::of(item)).ok())
            .map(|name| {
                of(
                    "deploying_item",
                    vec![Text::literal(host.text_string(&name))],
                )
            }),
        "create:filling" => step
            .with_fluid
            .as_ref()
            .and_then(|(fluid, _)| tank::Ingredient::of_key(fluid)?.fluids().first().copied())
            .map(|fluid| match fluid {
                tank::Fluid::Potion(potion) => potion.name(),
                fluid => host.fluid_name(fluid.id()),
            })
            .map(|name| of("spout_filling_fluid", vec![Text::literal(name)])),
        id => describer(id)
            .and_then(|describe| Role::AssemblyStep.call(id, "describe", || describe(host, step))),
    };
    described.unwrap_or_else(|| Text::literal("Invalid"))
}

/// `SequencedAssemblyRecipe.addToTooltip`: the lines under the name of `stack`, part way through an
/// assembly: how far it is, and the steps before it from the next one on, a sequence's length at
/// most. None for a stack in no assembly, or in one the server's recipes don't have (any more).
pub(crate) fn tooltip(host: &dyn ClientHost, stack: &ItemStack) -> Vec<Text> {
    let Some(at) = stacks::sequenced_progress(stack) else {
        return Vec::new();
    };
    let files = host.recipes_of_type("create:sequenced_assembly");
    let Some(file) = files.iter().find(|r| r.id == at.id) else {
        return Vec::new();
    };
    let Some((loops, sequence)) = recipes::steps_on_client(host, &file.json) else {
        return Vec::new();
    };
    let length = sequence.len() as u32;
    let total = length.saturating_mul(loops);
    let colored = |text: Text, color: &str| {
        let mut style = TextStyle::default();
        style.color = Some(color.to_owned());
        text.with_style(style)
    };
    let number = |n: u32| Text::literal(n.to_string());
    let mut lines = vec![
        Text::literal(""),
        colored(
            Text::translate("create.recipe.sequenced_assembly", Vec::new()),
            "gray",
        ),
        colored(
            Text::translate(
                "create.recipe.assembly.progress",
                vec![number(at.step), number(total)],
            ),
            "dark_gray",
        ),
    ];
    for i in 0..length.min(total.saturating_sub(at.step)) {
        let step = at.step + i;
        let (read, json) = &sequence[(step % length) as usize];
        let step = sequenced_api::api_step(&at.id, read, step, total, json.to_string());
        let text = describe(host, &step);
        lines.push(if i == 0 {
            let next = Text::translate("create.recipe.assembly.next", vec![text]);
            colored(next, "aqua")
        } else {
            colored(Text::literal("-> ").append(text), "dark_aqua")
        });
    }
    lines
}
