# Addon recipe types and recipes for Create's saw and deployer (`create::api::recipes`)

Three things, each registered from `Hooks::register`:

| You have | Use |
|---|---|
| A machine of your own running Create-style recipes of its own type | `register_recipe_type`, `find`, `roll` |
| Recipes of another type (a cutting board's) Create's saw or deployer should run too | `register_conversion` |
| A recipe that is no file, or depends on the item's or the tool's data | `register_deployer_search` |

For a type run in a basin, use [`create::api::basin`](addon-basin.md) instead.

## Your machine's own recipe type

```rust
use create::api::recipes::{RecipeLimits, find, register_recipe_type, roll};

// Inside Hooks::register, on both sides: one item in, up to four out, a time of each recipe's own.
register_recipe_type(r, "mymod:magnetizing", RecipeLimits::new(1, 4).with_duration())?;

// In the machine, on the server thread:
if let Some(recipe) = find(host, "mymod:magnetizing", &stack) {
    // `recipe.processing_time` ticks later:
    let made = roll(host, level, &recipe);
}
```

Create registers the recipe type and its serializer, so don't register either yourself. Files are written as Create's
own `ProcessingRecipe`s: item ingredients are ingredient JSON (`"minecraft:iron_ingot"`, `"#c:ingots"`, or a list of
them), result objects have `id` and optional `count`, `components` and `chance`, and a fluid ingredient or result has
`amount`:

```json
{
  "type": "mymod:magnetizing",
  "ingredients": ["minecraft:iron_ingot"],
  "results": [{ "id": "mymod:magnet" }, { "id": "mymod:dust", "count": 2, "chance": 0.25 }],
  "processing_time": 100,
  "field_strength": 3
}
```

- **`RecipeLimits`** is what a Java recipe class says with `getMaxInputCount`, `getMaxOutputCount` and the methods
  beside them. Fluids, a `processing_time` and a `heat_requirement` are refused unless allowed (`with_fluids`, `with_duration`,
  `with_heat`), as in Java. A file over the limits isn't loaded, and the log says why.
- **`find`** (`IRecipeTypeInfo.find`) is the first recipe, in data order, whose one item ingredient takes the item. A
  recipe of several is never found by it; go through `recipes(recipe_type)`.
- **`roll`** (`rollResults`) gives this time's results: each item of a stack is made by its `chance`. Results keep the
  components their JSON gives them. Each call rolls again.
- **Your own fields** are in `ProcessingRecipe::json`, the file as the game holds it.
- **Fluids and heat:** an ingredient that names a `fluid`, `fluids`, `fluid_tag` or `neoforge:tag`, or has an `amount`,
  is a fluid, 1000 mB when a typed one has no `amount`; a result with an `amount` is one: `fluid_ingredients`, each with
  a `test` for what a tank holds, and `fluid_results`. `heat` is the recipe's `heat_requirement`; `HeatCondition::met_by` tests it.
  `find` and `roll` look at items only, so the machine checks and pours these itself.
- **Left out:** a recipe with an item or fluid that isn't in the game, a `chance` that isn't above 0, or a
  `heat_requirement` Create doesn't know. Java loads a recipe with a missing *result* item and makes nothing of it.
- **Reloads:** recipes are read again on `/reload`. Keep a recipe's id, not the recipe, over many ticks.

## Making recipes for the saw and the deployer from others

```rust
use create::api::recipes::{Converted, SourceRecipe, register_conversion};

fn from_board(recipe: &SourceRecipe<'_>) -> Vec<Converted> {
    // Read `recipe.json`; `read_board` gives the item and tool ids and a results JSON array.
    let Some((item, tool, results)) = read_board(recipe.json) else {
        return Vec::new();
    };
    vec![Converted::Deploying(format!(
        r#"{{"ingredients":["{item}","{tool}"],"results":{results},"keep_held_item":false}}"#
    ))]
}

// Inside Hooks::register:
register_conversion("mymod:cutting_board", "farmersdelight:cutting", from_board)?;
```

Each time data loads, the callback is asked about every recipe of the source type. What it answers joins Create's own
recipes of the machine, after them: a deployer still prefers `create:deploying`, and prefers a made recipe to
`create:item_application`; a saw takes made recipes in turn with its cutting ones, before stonecutting.

- **The source type** is any the game lists: another mod's, a vanilla one, or your own. While no mod registers it
  nothing is asked, so the other mod can stay optional.
- **Ids:** a made recipe has the id of the one it is made from. One ending in `_manual_only` is left out of both
  machines (`CAN_BE_AUTOMATED`).
- **Results keep their components**, as those of Create's own files do.
- **What can't be read** (broken JSON, an unknown item, a saw recipe of two ingredients) is logged and left out.
- **A panic** drops the registration and everything it made in that load.

In Java, addons add such recipes to the recipe manager, where everything that lists recipes of the type sees them. Here
only the machine does, as with the recipes Create itself makes at load (`RuntimeDataGenerator`).

## Answering a deployer's search

`register_deployer_search(id, callback)` is Create's `DeployerRecipeSearchEvent`. The callback is asked after Create
looked for its own recipe, with the stack under the deployer, what it holds, and the priority found so far:

| Found | Priority |
|---|---|
| A sequenced assembly's step | `SEQUENCED_ASSEMBLY_PRIORITY`, 100 |
| A `create:deploying` or `create:item_application` recipe | `DEPLOYING_PRIORITY`, 50 |
| Nothing | 0 |

```rust
use create::api::recipes::{DeployerAnswer, DeployerRecipe, DeployerSearch, register_deployer_search};

fn slice(search: &DeployerSearch<'_>) -> Option<DeployerAnswer> {
    if search.priority >= 70 || !is_knife(search.host, search.held) {
        return None;
    }
    let slices = sliced(search.host, search.stack)?;
    Some(DeployerAnswer::Recipe(DeployerRecipe::new(70, vec![slices])))
}
```

- **A recipe is taken only with a priority above the one so far.** An equal one isn't.
- **`DeployerAnswer::Cancel`** leaves the deployer without a recipe, whatever was found, and ends the search.
- **What the deployer holds** wears by one if it is a tool and is used up by one otherwise, unless `keep_held()`.
- **Asked as often as every tick** while the deployer holds something over the stack, and again at the bottom of its
  stroke: answer cheaply, change nothing, and answer the same each time.
- **Not asked** when the deployer is empty-handed, or holds sand paper over an item it polishes: in Create, polishing
  comes before the event.
- **All its results come out.** The limit of four is on Create's recipe files only, as in Java. A single result is cut to
  255 items: give more as several results.
- **A panic** drops the registration, and Create's own recipe stands.
