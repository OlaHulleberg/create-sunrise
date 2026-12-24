# Addon basin recipe types and basin processing

Use `create::api::basin` to register addon `BasinRecipe` types (such as Diesel Generators'
compression molding), let Create's mechanical press accept them over a basin, and query or run
basin recipes on a Create basin from an addon's own machine.

## Registering addon basin recipe types

Call `register_recipe_type` or `register_press_recipe_type` from `Hooks::register` on **both
sides**. Create registers the recipe type and a raw JSON recipe serializer under `recipe_type` (do
not register a second recipe type or serializer for the same id), and loads its recipes on every
data reload (`tags_updated`).

```rust
use create::api::basin;

// Inside Hooks::register:
basin::register_press_recipe_type(r, "mymod:compression_molding").expect("valid addon recipe id");
basin::register_recipe_type(r, "mymod:fermenting").expect("valid addon recipe id");
```

- **`register_press_recipe_type`:** Create's mechanical press (`MechanicalPressBlockEntity`) over
  a basin accepts recipes of this type alongside `create:compacting` and 2×2 / 3×3 square
  crafting (`canCompress`). This extends Java Create: its built-in press only accepts
  `create:compacting` and square crafting, and other types need a subclass or mixin.
- **`register_recipe_type`:** loads the recipe type without adding it to Create's press or mixer,
  for use by an addon's own machine via `matching_recipes`, `recipe_matches`, and `apply_recipe`.
- **Ids and re-registration:** `recipe_type` must be a valid `namespace:path` outside `create:`
  and `minecraft:`. If more than one addon registers an id, the press accepts the type if any
  registration asked for it. Each registrar (a client's and a server's in one process) is given
  the recipe type and serializer once.

### Recipe JSON format

Recipes follow Create's `BasinRecipe` / `StandardProcessingRecipe` JSON format:

- `ingredients`: array of item ingredients (item, `#tag`, list, or `neoforge:block_tag`) and sized
  fluid ingredients (`fluid`/`id` or `tag` with `amount`; 1000 mB for one with a `type` and none).
- `results`: array of item results (with optional `count` and `chance`) and fluid results
  (`fluid`/`id` and `amount`).
- `processing_time`: optional integer ticks (defaults to `0`).
- `heat_requirement`: optional `"none"`, `"heated"`, or `"superheated"` (defaults to `"none"`).

A recipe of a registered type may have any number of ingredients and results. That goes beyond Java, where a type made
from `BasinRecipe` has its limits unless its class raises them. Create's own `create:basin`, `create:mixing` and
`create:compacting` files keep to `BasinRecipe`'s limits (64 item and 2 fluid ingredients, 4 item and 2 fluid results):
one over them isn't loaded, and the log says why.

## How Create's press selects and runs them

When a turning mechanical press sits two blocks above a `create:basin`, it indexes `create:compacting`
together with every registered press addon recipe type in Create's `RecipeTrie`
(`BasinOperatingBlockEntity.getMatchingRecipes`), filters by `BasinRecipe.match` (the basin's
recipe filter, heat under the basin, item and fluid ingredients, and whether outputs can be
routed). Among all matching recipes — processing ones and 2×2 / 3×3 square crafting — the one
with the most item ingredients comes first. A tie keeps the processing recipe, as Java's stable
sort leaves ties to the recipe trie's walk.

At the bottom of the 240-tick cycle (`Mode::Basin`), the press applies the recipe (`BasinRecipe.apply`),
routes outputs to the basin's output slots/tanks or sideways spout buffer, awards Create's
`compacting` advancement, and notifies the basin. A sideways spout needs an item target for item
results, but they can wait in its buffer when the target is full; fluid-only recipes do not need
an item target. The press can restart as soon as the recipe fits and the buffer empties.

A recipe of a press type with a predicate (`register_recipe_predicate`, below) is asked about at
each of these steps: when the press looks for a recipe, when it applies the recipe at the bottom
of the cycle, and when it checks whether to run again. Refused at any of them, the press does
not start, presses nothing, or stops.

## Processing on a basin from an addon machine

Addon machines two blocks above a `create:basin` (or anywhere else) can inspect the basin and
run loaded recipes (including `"create:basin"`, `"create:compacting"`, `"create:mixing"`, or any
registered addon type) with the same rules:

| Function / Type | Create anchor |
|---|---|
| `is_basin(host, level, pos)` | `BasinBlock.isBasin` — whether `pos` holds a loaded Create basin |
| `can_continue(host, level, pos)` | `BasinBlockEntity.canContinueProcessing` — nothing waits in the spout buffers |
| `heat_level(host, level, pos)` | `BasinBlockEntity.getHeatLevelOf` — `HeatLevel` from the block under the basin |
| `recipes(recipe_type)` | Loaded `BasinRecipe` summaries (`id`, `recipe_type`, `processing_time`, `heat`, ingredient/result counts) |
| `matching_recipes(host, level, pos, recipe_types)` | `BasinOperatingBlockEntity.getMatchingRecipes` + `BasinRecipe.match` |
| `recipe_matches(host, level, pos, recipe_type, recipe_id)` | `BasinOperatingBlockEntity.matchBasinRecipe` / `BasinRecipe.match` |
| `apply_recipe(host, level, pos, recipe_type, recipe_id)` | `BasinRecipe.apply` + `BasinBlockEntity.notifyChangeOfContents` |

```rust
use create::api::basin;

let below = [pos[0], pos[1] - 2, pos[2]];
if basin::is_basin(host, level, below) && basin::can_continue(host, level, below) == Some(true) {
    if let Some(matches) = basin::matching_recipes(host, level, below, &["mymod:fermenting"]) {
        if let Some(first) = matches.first() {
            // Start cycle using first.id and first.processing_time; when done:
            let _ = basin::apply_recipe(host, level, below, &first.recipe_type, &first.id);
        }
    }
}
```

Every server query checks `try_with_world`: calls made re-entrantly from inside Create's own
world writes return `false` or `None` instead of panicking.

- `is_basin` answers for a loaded block state; `can_continue` needs the basin's block entity (none: `None`).
- `matching_recipes` returns `None` when one of the requested types is unknown. A recipe in more
  than one requested book appears once, under the first type asked for. The same set of types
  in another order, or with one repeated, reuses the same index.
- `recipes("create:mixing")` and `recipes("create:compacting")` read the books Create's machines
  run: shapeless and potion mixing, and addon press types, besides the raw JSON type.
- `apply_recipe` returns `Some(true)` only when the recipe applied **and** its slots were written.
  A real pass that fails part way keeps what it took (Java's `BasinRecipe.apply`), and there is no
  rollback of a partial apply; a refused slot write leaves the basin as it was and answers
  `Some(false)`. Unlike Java Create, simulation accounts for earlier draws from the same fluid
  tank, so a tank that can't supply both ingredients won't cause items to be lost. Check
  `recipe_matches` first.
- A data reload replaces the recipe books and query indexes, cancels in-progress basin press
  and mixer cycles, and asks the operators to look again. Belt and world press cycles keep
  running. An index into the old book is never applied to a new one.

## Basin contents, recipe JSON and recipe predicates

From the release after `6.0.11-0.2.4`:

| Function / Type | What it gives |
|---|---|
| `contents(host, level, pos)` | `BasinContents`: the item stacks in the input and output slots, and the fluids in the input and output tanks as `FluidStack`s |
| `recipe_json(recipe_type, recipe_id)` | The raw JSON text of a loaded recipe of an addon basin recipe type |
| `register_recipe_predicate(recipe_type, predicate)` | One more condition for the recipes of an addon basin recipe type, given a `RecipeCheck` |

- `contents` takes `&dyn ServerHost` like `is_basin`, `can_continue` and `heat_level`, so a
  predicate can call it with `RecipeCheck::host`. Empty slots and empty tanks are left out:
  `inputs` holds only the non-empty input slots, in slot order, and so on. Results waiting in
  the spout buffers of a basin facing sideways are not in the basin and are not in `contents`;
  `can_continue` tells whether any are waiting. The fluids carry their components (a potion's
  contents and bottle), so they fit `CompiledFilter::test_fluid` and the other fluid APIs as
  they are.
- `recipe_json` answers for a recipe the last data reload read as a basin recipe of
  `recipe_type`; `None` for a file it couldn't read, another type's recipe, or before recipes
  load. A press type's recipe is answered under its own type, not `create:compacting`. Create
  itself reads only the standard fields; the rest of the file is the addon's to read.
- A predicate belongs to the recipes of its recipe type wherever they are found: Create's press
  asks it for a press type's recipe (see above), and `matching_recipes`, `recipe_matches` and
  `apply_recipe` ask it whether the recipe is asked for by its own type or by
  `create:compacting`. `RecipeCheck` gives the basin's `host`, `level` and `pos`, the recipe as
  a `BasinRecipe` under its own type, and its `raw_json`.
- A predicate is asked last, only about a recipe that could otherwise run: once the basin's
  ingredients and heat fit and its outputs have somewhere to go (and the basin's recipe filter
  passes, where the caller checks it: `apply_recipe` does not). It is never asked about a
  recipe whose ingredients are missing. `apply_recipe` refused by the predicate changes nothing
  and answers `Some(false)`.
- A predicate that panics is [dropped](addon-api.md#a-callback-that-panics), and its type's recipes no longer run.
- A recipe type has one predicate: registering another for the same type replaces the first.
  Malformed ids and the `create:` and `minecraft:` namespaces are refused, as for the recipe
  types.

```rust
use create::api::basin::{self, RecipeCheck};

// `mold_of` (the recipe's `mold` field) and `is_item` are the addon's own helpers.
fn right_mold(check: &RecipeCheck<'_>) -> bool {
    let Some(json) = check.raw_json else { return false };
    let Some(mold) = mold_of(json) else { return true };
    basin::contents(check.host, check.level, check.pos)
        .is_some_and(|c| c.inputs.iter().any(|stack| is_item(check.host, stack, &mold)))
}

// Inside Hooks::register, beside register_press_recipe_type:
basin::register_recipe_predicate("mymod:compression_molding", right_mold).expect("valid id");
```

Addon basin machines can also drive Create's mechanical press over their own basin-like block
with `press_state`, `start_press_basin` and `clear_press_basin`; see
[Press cycles over addon basin-like blocks](addon-basin-press.md).

## Limits compared with Create (`b62e837`)

- **Standard `BasinRecipe` JSON only:** Create's `read_basin` parses `ingredients`, `results`,
  `processing_time`, and `heat_requirement` through `host.recipe_ingredient` and
  `host.recipe_result`. Extra JSON fields of custom Java recipe subclasses are left to the addon
  (`recipe_json` and a predicate, above); component-matching
  ingredients (`neoforge:components`), or custom `Recipe.getRemainingItems` overrides beyond the
  item's `item_crafting_remainder` are not parsed; basin slots store `(id, count)`, so item
  components on modified slots are not preserved (same as `create:mixing` and `create:compacting`).
- **Press only, no mixer/world/belt registration:** `register_press_recipe_type` adds the type
  only to the mechanical press over a basin (`MechanicalPressBlockEntity`), not to the mechanical
  mixer (`create:mixing`), belt/world pressing, or recipe-viewer displays.
- **Polling from addon machines:** Create does not register arbitrary addon blocks as
  `BasinOperatingBlockEntity` wake-up targets on `notifyChangeOfContents`, and `create:basin` is
  not an `acts_as` target. In your own block entity tick, check `can_continue` first and only
  look for matches after a relevant change or every few ticks rather than every tick.
