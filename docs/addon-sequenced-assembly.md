# Sequenced assembly for addon machines (`create::api::sequenced`)

A `create:sequenced_assembly` recipe takes an item through a list of steps a number of times. Each step is one
machine's recipe type: `create:pressing`, `create:deploying`, or an addon's own. `create::api::sequenced` lets an
addon's machine run its steps, as `SequencedAssemblyRecipe.getRecipe` and `advance` do for a Java addon.

## A step of your own type

Register your machine's recipe type as one a step may have, from `Hooks::register` on both sides, with the few words
the item's tooltip says of such a step. It is what a Java recipe class does by implementing `IAssemblyRecipe`:

```rust
use create::api::sequenced::{Step, register_step_type};

fn describe(host: &dyn ClientHost, step: &Step) -> Text {
    Text::translate("mymod.recipe.assembly.charging", Vec::new())
}

register_step_type("mymod:charging", describe)?;
```

Then write the step in a recipe's `sequence` with that `type`:

```json
{
  "type": "create:sequenced_assembly",
  "ingredient": "mymod:wire",
  "transitional_item": { "id": "mymod:incomplete_coil" },
  "sequence": [
    {
      "type": "mymod:charging",
      "ingredients": ["mymod:incomplete_coil"],
      "results": [{ "id": "mymod:incomplete_coil" }],
      "energy": 4000,
      "processing_time": 30
    },
    {
      "type": "create:pressing",
      "ingredients": ["mymod:incomplete_coil"],
      "results": [{ "id": "mymod:incomplete_coil" }]
    }
  ],
  "loops": 3,
  "results": [{ "id": "mymod:coil" }]
}
```

- **A step may be of Create's `create:pressing`, `create:cutting`, `create:deploying` and `create:filling`, or of a type
  registered here.** A recipe with any other isn't loaded, nor is one with a mistake in it, such as an item that
  doesn't exist. The server's log names it and says why.
- **Ids in `create:` and `minecraft:` are refused.** A second call for the same type replaces `describe`.
- **`describe` runs on a client.** An item part way through an assembly lists the steps before it: "Next: Process in
  Press", then the rest of the sequence. `step.json` has your own fields there too.
- **Recipes of the type outside assemblies** are registered where those are; this only lets a step have it.

A machine doing a step of Create's type (a press of your own doing `create:pressing`) asks for that type.

## Running a step

Ask for a sequenced assembly's step first and your machine's own recipes after, as Create's machines do. Take the
item and what the step uses only once `advance` has answered:

```rust
use create::api::sequenced::{Advanced, advance, next_step};

// The machine starts: is this item at a charging step?
let Some(step) = next_step(host, &stack, "mymod:charging") else {
    return own_recipe(host, &stack);
};
let json: serde_json::Value = serde_json::from_str(&step.json)?;
let energy = json["energy"].as_u64().unwrap_or(0);

// `step.processing_time` ticks later, with the energy there:
match advance(host, level, &stack, &step) {
    Some(Advanced::Next(item)) | Some(Advanced::Done(item)) => { /* one of the stack becomes `item` */ }
    Some(Advanced::Nothing) => { /* one of the stack is used up: the recipe had no result to roll */ }
    None => { /* the stack is no longer at that step: leave it */ }
}
```

- **`next_step(host, stack, recipe_type)`** (`getRecipe`) is the first assembly that takes the stack and whose next
  step is of that type. An assembly takes its transitional item carrying its own progress, or its `ingredient` when
  the item is in no assembly yet.
- **`next_steps`** (`getRecipes`) gives every such assembly, for a machine that chooses between those one item can
  start. An item already in an assembly is at one step at most.
- **What the step needs besides the item isn't checked.** Compare `Step::with_items` (a deployer's second
  ingredient), `with_fluid` (a spout's fluid and mB) and your own fields in `json` with what the machine holds.
- **`advance(host, level, stack, &step)`** changes nothing: it gives one transitional item a step further, with its
  progress on it, or, after the last step of the last loop, a result rolled from `results` by weight. Each call rolls
  again, so call it once, when the machine finishes.
- **`None` from `advance`** means the stack isn't at that step any more: it is another item, has moved on, or a data
  reload changed the step. A step kept across a reload that left it as it was still works.
- **`progress(stack)`** reads the assembly a stack is in, its steps done and the fraction the bar shows, on either
  side. The recipe it names may be gone.

`Step` gives the recipe's id, the step's type, how many steps are done (`step`) and there are in all (`total`),
`processing_time`, `keep_held_item`, and the step's JSON as written.

`next_step`, `next_steps` and `advance` answer on the server thread only, once recipes have loaded.

## The transitional item

Register the item as any other, with a stack size of 1, and give it Create's progress bar from `Hooks::register` on
both sides:

```rust
create::api::sequenced::register_transitional_item(r, "mymod:incomplete_coil")?;
```

This adds the bar alone (`SequencedAssemblyItem`): any item can be a recipe's `transitional_item`. Ids in `create:`
and `minecraft:` are refused. A second call for the same item does nothing. An item that isn't registered stops the game
as it starts, as any unknown item a mod asks for does.

## Create's own machines

Create's press, deployer, spout and saw choose between assemblies as in Java when one item can start several:

- **A press** takes the first with a pressing step.
- **A deployer** takes the first whose step takes the item it holds.
- **A spout** takes the first whose fluid it holds enough of, and else its own filling recipes. With neither, an empty
  spout, or one with too little of a step's fluid, holds the item until it has enough (Create lets it pass in the
  second case).
- **A saw** takes the first with a cutting step if the step's own `results` pass the saw's filter, and else its own
  cutting recipes.

Components a recipe gives its `results` or its `transitional_item` are on the items made.
