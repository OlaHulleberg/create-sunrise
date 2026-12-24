//! How Create's recipe files write an ingredient, and which files are left out and why. The game
//! reads an item, a `#tag` and a list of them; the object forms are read here.

use crate::platform::prelude::{BlockStatesHost, KeysHost, RecipesHost, TagsHost};
use crate::platform::serde_json::Value;
use crate::platform::{Compound, Host, Identifier, ItemKey, ItemStack, ReloadContext, Tag};
use create_engine::processing::tested;
use std::cell::RefCell;
use std::collections::BTreeMap;

/// Why a recipe file isn't loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LeftOut {
    /// It names something this game doesn't have, as a file made for another mod does.
    Missing(String),
    /// It is written in a way that isn't read.
    Refused(String),
}

#[cfg(test)]
impl LeftOut {
    pub(super) fn why(&self) -> &str {
        match self {
            LeftOut::Missing(why) | LeftOut::Refused(why) => why,
        }
    }
}

pub(super) type Read<T> = Result<T, LeftOut>;

fn refused<T>(why: impl Into<String>) -> Read<T> {
    Err(LeftOut::Refused(why.into()))
}

fn missing<T>(why: impl Into<String>) -> Read<T> {
    Err(LeftOut::Missing(why.into()))
}

thread_local! {
    /// The files left out of the read under way, each once however many books ask for it.
    static LEFT: RefCell<BTreeMap<String, LeftOut>> = const { RefCell::new(BTreeMap::new()) };
    /// What the `neoforge:components` ingredients in force ask of a stack, by number.
    static TESTS: RefCell<Vec<ItemTest>> = const { RefCell::new(Vec::new()) };
}

/// A read of every recipe file starts.
pub(super) fn begin() {
    LEFT.with_borrow_mut(BTreeMap::clear);
    TESTS.with_borrow_mut(Vec::clear);
}

/// File `id` isn't loaded.
pub(super) fn leave(id: &str, why: LeftOut) {
    LEFT.with_borrow_mut(|l| {
        l.entry(id.to_owned()).or_insert(why);
    });
}

/// What was read of file `id`, or None with the reason kept.
pub(super) fn kept<T>(id: &str, read: Read<T>) -> Option<T> {
    read.map_err(|why| leave(id, why)).ok()
}

pub(super) fn take_left() -> BTreeMap<String, LeftOut> {
    LEFT.with_borrow_mut(std::mem::take)
}

/// Names every file left out: one line for each written wrong, one for all of those that only
/// name what isn't installed, which packs are full of.
pub(super) fn log_left() {
    let mut lacking = Vec::new();
    for (id, why) in take_left() {
        match why {
            LeftOut::Refused(why) => log::warn!("create: recipe `{id}` isn't loaded: {why}"),
            LeftOut::Missing(why) => lacking.push(format!("{id} ({why})")),
        }
    }
    if !lacking.is_empty() {
        log::info!(
            "create: {} recipes aren't loaded, as this game lacks what they name: {}",
            lacking.len(),
            lacking.join(", ")
        );
    }
}

/// Whether an ingredient is a fluid's. Create tries a fluid first and an item after
/// (`ProcessingRecipeParams`), so its members tell, not whether it says an `amount`: the typed
/// form may leave that out.
pub(super) fn is_fluid(json: &Value) -> bool {
    let has = |key: &str| json.get(key).is_some();
    if has("fluid") || has("fluids") || has("fluid_tag") {
        return true;
    }
    if has("item") || has("items") {
        return false;
    }
    match json["type"].as_str() {
        Some("neoforge:tag" | "fluid_stack" | "fluid_tag") => return true,
        Some("neoforge:block_tag") => return false,
        _ => {}
    }
    if let Some(first) = json["children"].get(0).or_else(|| json.get("base")) {
        return is_fluid(first);
    }
    has("amount")
}

/// Whether a result is a fluid's (`FluidStack.CODEC`, which asks for the amount).
pub(super) fn is_fluid_result(json: &Value) -> bool {
    json.get("amount").is_some()
}

/// The fluid tag an ingredient names (`neoforge:tag`, or Create's old `fluid_tag`).
pub(super) fn fluid_tag(json: &Value) -> Option<&str> {
    json["fluid_tag"].as_str().or_else(|| json["tag"].as_str())
}

/// A fluid ingredient's amount: 1000 when the typed form has none
/// (`CreateCodecs.SIZED_FLUID_INGREDIENT`); the old forms must say it (`FluidIngredientOld`).
pub(super) fn fluid_amount(json: &Value) -> Read<u32> {
    let typed = json["type"]
        .as_str()
        .is_some_and(|t| !matches!(t, "fluid_stack" | "fluid_tag"));
    match &json["amount"] {
        Value::Null if typed => Ok(1000),
        Value::Null => refused(format!("the fluid {json} has no `amount`")),
        amount => amount
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map_or_else(
                || refused(format!("the `amount` {amount} isn't a whole number")),
                Ok,
            ),
    }
}

/// Whether the recipe's machine looks a stack up by its components too ([`asked`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Components {
    Read,
    Refused,
}

/// An item ingredient's items in its order, named by `name`; for one that asks for components
/// each is a [`tested`] name.
pub(super) fn items<H>(
    host: &H,
    json: &Value,
    name: &impl Fn(ItemKey) -> String,
    asks: Components,
) -> Read<Vec<String>>
where
    H: RecipesHost + KeysHost + BlockStatesHost + TagsHost + ?Sized,
{
    match json {
        Value::String(_) => named(host, json),
        Value::Array(all) if all.iter().all(Value::is_string) => named(host, json),
        Value::Array(all) => union(host, all, name, asks),
        Value::Object(_) => match json["type"].as_str() {
            None => match (&json["item"], &json["tag"]) {
                (item @ Value::String(_), _) => named(host, item),
                (_, Value::String(tag)) => named(host, &Value::String(format!("#{tag}"))),
                _ => refused(format!("{json} isn't an ingredient")),
            },
            Some("neoforge:block_tag") => block_tag(host, json, name),
            Some("neoforge:components") => match asks {
                Components::Read => components(host, json, name),
                Components::Refused => {
                    refused("a `neoforge:components` ingredient is only read in a filling recipe")
                }
            },
            Some("neoforge:compound") => match json["children"].as_array() {
                Some(all) => union(host, all, name, asks),
                None => refused("a `neoforge:compound` ingredient has no `children`"),
            },
            Some(kind) if !kind.starts_with("neoforge:") => {
                missing(format!("no ingredient type \"{kind}\""))
            }
            Some(kind) => refused(format!("the ingredient type `{kind}` isn't read")),
        },
        _ => refused(format!("{json} isn't an ingredient")),
    }
}

/// An item, a `#tag` or a list of them, as the game reads it.
fn named<H: RecipesHost + ?Sized>(host: &H, json: &Value) -> Read<Vec<String>> {
    match host.recipe_ingredient(&json.to_string()) {
        Ok(Some(ingredient)) => Ok(ingredient.order.clone()),
        _ => missing(format!("no item {json}")),
    }
}

fn union<H>(
    host: &H,
    all: &[Value],
    name: &impl Fn(ItemKey) -> String,
    asks: Components,
) -> Read<Vec<String>>
where
    H: RecipesHost + KeysHost + BlockStatesHost + TagsHost + ?Sized,
{
    let mut out: Vec<String> = Vec::new();
    for json in all {
        for item in items(host, json, name, asks)? {
            if !out.contains(&item) {
                out.push(item);
            }
        }
    }
    Ok(out)
}

/// The items of a block tag's blocks, in the host's block order.
fn block_tag<H>(host: &H, json: &Value, name: &impl Fn(ItemKey) -> String) -> Read<Vec<String>>
where
    H: KeysHost + BlockStatesHost + TagsHost + ?Sized,
{
    let Some(tag) = json["tag"].as_str() else {
        return refused("a `neoforge:block_tag` ingredient has no `tag`");
    };
    let items: Vec<String> = host
        .block_keys()
        .into_iter()
        .filter(|&b| crate::glue::block_in_tag(host.tags(), b, tag) == Some(true))
        .filter_map(|b| host.block_item(b))
        .map(name)
        .filter(|i| i != "minecraft:air")
        .collect();
    if items.is_empty() {
        return missing(format!("no block with an item in the tag `{tag}`"));
    }
    Ok(items)
}

/// What a `neoforge:components` ingredient asks of a stack of `item`: these components among its
/// own, or, `strict`, these and no others.
struct ItemTest {
    item: String,
    components: Compound,
    strict: bool,
}

fn components<H>(host: &H, json: &Value, name: &impl Fn(ItemKey) -> String) -> Read<Vec<String>>
where
    H: RecipesHost + KeysHost + BlockStatesHost + TagsHost + ?Sized,
{
    let strict = json["strict"].as_bool().unwrap_or(false);
    if !json["components"].is_object() {
        return refused("a `neoforge:components` ingredient has no `components`");
    }
    items(host, &json["items"], name, Components::Refused)?
        .into_iter()
        .map(|item| {
            let mut stack = Value::Object(Default::default());
            stack["id"] = Value::from(item.as_str());
            stack["count"] = Value::from(1);
            stack["components"] = json["components"].clone();
            // The game's own reading of them, so that they compare with a stack's.
            let Ok(Some(stack)) = host.recipe_result(&stack.to_string()) else {
                return refused(format!("the components {} aren't read", json["components"]));
            };
            let mut components = components_of(&stack);
            // One asked to be undamaged.
            if !strict && let Some(damage) = stack.damage_component() {
                components.insert("minecraft:damage".into(), Tag::Int(damage as i32));
            }
            let test = ItemTest {
                item: item.clone(),
                components,
                strict,
            };
            Ok(TESTS.with_borrow_mut(|tests| {
                tests.push(test);
                tested(&item, &[tests.len() - 1])
            }))
        })
        .collect()
}

/// [`asked`] of a stack at hand.
pub(crate) fn asked_of(host: &dyn Host, stack: &ItemStack) -> String {
    use crate::glue::names::Named as _;
    asked(host, &stack.item().name(host), || Some(stack.clone()))
}

fn components_of(stack: &ItemStack) -> Compound {
    let mut all = stack
        .components()
        .map(|c| c.as_nbt().clone())
        .unwrap_or_default();
    if stack.is_damaged() {
        all.insert("minecraft:damage".into(), Tag::Int(stack.damage() as i32));
    }
    all
}

/// The id of a stack's item with the component ingredients it answers, as a recipe asking for
/// components looks it up ([`create_engine::processing::takes`]); the id alone when no recipe
/// asks any of that item.
pub(crate) fn asked(
    host: &dyn Host,
    id: &str,
    stack: impl FnOnce() -> Option<ItemStack>,
) -> String {
    TESTS.with_borrow(|tests| {
        if !tests.iter().any(|t| t.item == id) {
            return id.to_owned();
        }
        let Some(stack) = stack() else {
            return id.to_owned();
        };
        let has = components_of(&stack);
        let passes = |t: &ItemTest| {
            if t.strict {
                return has == t.components;
            }
            t.components.iter().all(|(key, wants)| match has.get(key) {
                Some(value) => value == wants,
                None => {
                    host.item_default_component(stack.item(), &key.to_string_lossy())
                        .as_ref()
                        == Some(wants)
                }
            })
        };
        let answered: Vec<usize> = (0..tests.len())
            .filter(|&i| tests[i].item == id && passes(&tests[i]))
            .collect();
        tested(id, &answered)
    })
}

/// Why a result isn't read.
pub(super) fn no_result(host: &dyn ReloadContext, json: &Value) -> LeftOut {
    let id = json["id"].as_str().or_else(|| json.as_str());
    let known =
        id.is_some_and(|id| Identifier::parse(id).is_ok_and(|i| host.item_key(&i).is_some()));
    match id {
        Some(id) if !known => LeftOut::Missing(format!("no item \"{id}\"")),
        _ => LeftOut::Refused(format!("the result {json} isn't read")),
    }
}
