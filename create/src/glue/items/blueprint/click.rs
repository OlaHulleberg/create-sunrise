//! Crafting from a section (`BlueprintEntity.interactAt`), and the section's menu on the server
//! (`BlueprintMenu`): what its cells make, a known recipe put in (`BlueprintItem.
//! assignCompleteRecipe`) and its save. The menu's clicks and session are `filters`'.

use super::Section;
use crate::glue::items::filters;
use crate::glue::names::Named as _;
use crate::glue::owned::OwnedInventory as _;
use crate::platform::{
    EntityRef, HostTransaction as _, Identifier, Ingredient, ItemPlace, ItemResource, ItemStack,
    PlayerRef, Recipe, RecipeInput, RecipeMatch, RecipeTransferResult, ServerHost, SoundSource,
    StatType, serde_json::Value,
};
use create_engine::blueprint::{self as bp, Made, Pass, RESULT, SLOTS, Shown};
use std::sync::Arc;

/// The section an open menu is of.
pub(in crate::glue::items) struct Open {
    pub entity: EntityRef,
    pub index: usize,
    pub inferred: bool,
}

/// `RecipeManager.getRecipeFor(CRAFTING, ..)` of three by three cells.
pub(in crate::glue::items) fn matches(
    host: &dyn ServerHost,
    player: PlayerRef,
    grid: Vec<Option<ItemStack>>,
) -> Option<RecipeMatch> {
    if grid.iter().all(Option::is_none) {
        return None;
    }
    let input = RecipeInput::Crafting {
        width: 3,
        height: 3,
        slots: grid,
    };
    let kind = Identifier::parse("minecraft:crafting").ok()?;
    let level = player.level(host)?;
    level.recipe_for(host, &kind, &input).ok()?
}

/// `BlueprintMenu.saveData`.
pub(in crate::glue::items) fn save(
    host: &mut dyn ServerHost,
    open: &Open,
    items: Vec<Option<ItemStack>>,
) {
    let mut section = Section {
        inferred: open.inferred,
        ..Section::default()
    };
    for (place, item) in section.items.iter_mut().zip(items) {
        *place = item;
    }
    super::save_section(host, open.entity, open.index, section);
}

/// The last slot `Inventory.getItem` knows, the off hand; the body and saddle slots come after it.
const LAST_SLOT: u32 = 40;

/// What a player carries, and which of it each of a section's nine cells takes.
struct Bag {
    stacks: Vec<(u32, ItemStack)>,
    counts: Vec<u32>,
    asks: [bool; 9],
    fits: Vec<[bool; 9]>,
}

impl Bag {
    fn of(host: &dyn ServerHost, player: PlayerRef, section: &Section) -> Bag {
        let mut stacks = player.inventory_slots(host).unwrap_or_default();
        stacks.retain(|(slot, _)| *slot <= LAST_SLOT);
        stacks.sort_by_key(|(slot, _)| *slot);
        let cells: [Option<create_engine::filter::Filter>; 9] = std::array::from_fn(|i| {
            let asked = section.items[i].as_ref()?;
            Some(filters::filter_of(host, asked))
        });
        let fits = stacks
            .iter()
            .map(|(_, s)| {
                std::array::from_fn(|i| {
                    let filter = cells[i].as_ref();
                    filter.is_some() && filters::passes(host, filter, s)
                })
            })
            .collect();
        Bag {
            counts: stacks.iter().map(|(_, s)| s.count()).collect(),
            asks: std::array::from_fn(|i| section.items[i].is_some()),
            stacks,
            fits,
        }
    }

    fn one(&self, slot: usize) -> Option<ItemStack> {
        crate::glue::packages::body::with_count(&self.stacks[slot].1, 1)
    }

    /// What one item from each of the slots `from` makes.
    fn makes(
        &self,
        host: &dyn ServerHost,
        player: PlayerRef,
        from: &[Option<usize>; 9],
    ) -> Option<Made<RecipeMatch>> {
        let grid = from.iter().map(|s| self.one((*s)?)).collect();
        let m = matches(host, player, grid)?;
        Some(Made {
            recipe: m.recipe.to_string(),
            count: m.output.count(),
            what: m,
        })
    }
}

/// What a look at `section` finds, with the stacks its slots are of.
pub(super) fn look(
    host: &dyn ServerHost,
    player: PlayerRef,
    section: &Section,
    sneaking: bool,
) -> (Shown<RecipeMatch>, Vec<ItemStack>) {
    let bag = Bag::of(host, player, section);
    let mut counts = bag.counts.clone();
    let shown = bp::rebuild(
        bag.asks,
        &mut counts,
        sneaking,
        |cell, slot| bag.fits[slot][cell],
        |from| bag.makes(host, player, from),
    );
    (shown, bag.stacks.into_iter().map(|(_, s)| s).collect())
}

/// `interactAt` with a result in the section: crafts once, or as long as it goes while sneaking.
pub(super) fn craft(host: &mut dyn ServerHost, player: PlayerRef, section: &Section) {
    let mut before: Option<(String, u32)> = None;
    loop {
        let bag = Bag::of(&*host, player, section);
        let mut counts = bag.counts.clone();
        let pass: Pass<RecipeMatch> = bp::pass(
            bag.asks,
            &mut counts,
            before.as_ref().map(|(r, n)| (r.as_str(), *n)),
            |cell, slot| bag.fits[slot][cell],
            |from| bag.makes(&*host, player, from),
        );
        let Ok(made) = pass.made else {
            return;
        };
        if !make(host, player, &bag, &counts, &made.what) {
            return;
        }
        if before.is_none() {
            pickup_sound(host, player);
        }
        before = Some((made.recipe, before.map_or(0, |b| b.1) + made.count));
        if !super::super::sneaking(&*host, player) {
            return;
        }
    }
}

/// Takes from the inventory down to `counts` and gives what `made` makes and leaves, all or
/// nothing.
fn make(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    bag: &Bag,
    counts: &[u32],
    made: &RecipeMatch,
) -> bool {
    host.transaction(|host, tx| {
        for (i, (slot, stack)) in bag.stacks.iter().enumerate() {
            let used = bag.counts[i] - counts[i];
            if used > 0 {
                player
                    .set_inventory_slot(host, *slot, stack.clone().shrink(used))
                    .map_err(|_| ())?;
            }
        }
        let result = crafted(host, tx, player, made.output.clone())?;
        super::super::give_back(host, player, result);
        for left in made.remainders.iter().flatten() {
            super::super::give_back(host, player, left.clone());
        }
        Ok::<(), ()>(())
    })
    .is_ok()
}

/// `ItemStack.onCraftedBy`: the statistic, and what the item does as it is made (a map grows or
/// locks). The game does it to a stack on the cursor, which is empty while no menu is open.
fn crafted(
    host: &mut dyn ServerHost,
    tx: &crate::platform::TransactionContext,
    player: PlayerRef,
    stack: ItemStack,
) -> Result<ItemStack, ()> {
    let count = stack.count();
    let cursor = player
        .container_menu(&*host)
        .filter(|m| m.carried(&*host) == Some(None))
        .map(crate::platform::MenuRef::cursor);
    let Some(cursor) = cursor else {
        let id = stack.item().name(&*host);
        player.award_stat(host, StatType::Crafted, &id, count as i32);
        return Ok(stack);
    };
    on_cursor(host, tx, player, &cursor, &stack, count)
}

fn on_cursor(
    host: &mut dyn ServerHost,
    tx: &crate::platform::TransactionContext,
    player: PlayerRef,
    cursor: &ItemPlace,
    stack: &ItemStack,
    count: u32,
) -> Result<ItemStack, ()> {
    use crate::glue::owned::OwnedPlace as _;
    if cursor.insert(host, tx, &ItemResource::of(stack), count) != Ok(count) {
        return Err(());
    }
    if cursor.on_crafted_by(host, tx, count as i32).is_err() {
        let id = stack.item().name(&*host);
        player.award_stat(host, StatType::Crafted, &id, count as i32);
    }
    let made = cursor.stack(host).ok_or(())?;
    let n = made.count();
    if cursor.extract(host, tx, &ItemResource::of(&made), n) != Ok(n) {
        return Err(());
    }
    Ok(made)
}

/// `SoundEvents.ITEM_PICKUP` where the player stands.
fn pickup_sound(host: &mut dyn ServerHost, player: PlayerRef) {
    let (Some(level), Some(at)) = (player.level(&*host), player.entity().position(&*host)) else {
        return;
    };
    let pitch = 1.0 + level.with_random(host, |r| r.next_float()).unwrap_or(0.5);
    let at = at.map(|v| v.floor() + 0.5);
    let sound = "minecraft:entity.item.pickup";
    let _ = level.play_sound(host, sound, at, SoundSource::Players, 0.2, pitch, None);
}

// ---------------------------------------------------------------------------------------------
// A known recipe

/// `BlueprintTransferHandler` and `BlueprintAssignCompleteRecipePacket`: the open section gets the
/// crafting recipe `id`, or with `dry` only whether it would.
pub(super) fn assign(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    id: &str,
    dry: bool,
) -> RecipeTransferResult {
    let recipes: Arc<[Recipe]> = host.recipes_of_type("minecraft:crafting");
    let Some(items) = (recipes.iter().find(|r| r.id == id)).and_then(|r| complete(&*host, r))
    else {
        return RecipeTransferResult::NotIntoMenu;
    };
    if !dry && !filters::change_blueprint(host, player, items) {
        return RecipeTransferResult::NotIntoMenu;
    }
    RecipeTransferResult::Moves
}

/// `BlueprintItem.assignCompleteRecipe`: the recipe's ingredients in their cells and its result.
/// None for a recipe without a list of ingredients, or one that doesn't fit.
fn complete(host: &dyn ServerHost, recipe: &Recipe) -> Option<Vec<Option<ItemStack>>> {
    let mut items = vec![None; SLOTS];
    items[RESULT] = Some(recipe.results.first()?.clone());
    let json = &recipe.json;
    let rows: Option<Vec<&str>> = json
        .get("pattern")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(Value::as_str).collect());
    let asked: Vec<(usize, Option<&Value>)> = match rows {
        Some(rows) => bp::pattern_cells(&rows)?
            .into_iter()
            .map(|(cell, c)| (cell, json.get("key").and_then(|k| k.get(c.to_string()))))
            .collect(),
        None => {
            let list = json.get("ingredients").and_then(Value::as_array)?;
            list.iter().map(Some).enumerate().collect()
        }
    };
    if asked.is_empty() || asked.len() != recipe.ingredients.len() || asked.len() > 9 {
        return None;
    }
    for ((cell, written), ingredient) in asked.into_iter().zip(&recipe.ingredients) {
        items[cell] = to_filter(host, written, ingredient);
    }
    Some(items)
}

/// `convertIngredientToFilter`: an item is itself, a tag an attribute filter of it, several items
/// a list filter; one of more than a list holds is left empty.
fn to_filter(
    host: &dyn ServerHost,
    written: Option<&Value>,
    ingredient: &Ingredient,
) -> Option<ItemStack> {
    if let Some(tag) = written
        .and_then(Value::as_str)
        .and_then(|s| s.strip_prefix('#'))
    {
        return filters::tag_filter(host, tag);
    }
    let stacks: Vec<ItemStack> = ingredient
        .order
        .iter()
        .filter_map(|id| crate::glue::packages::body::new_stack(host, id, 1))
        .collect();
    match stacks.len() {
        0 => None,
        1 => stacks.into_iter().next(),
        n if n <= create_engine::filter::LIST_SLOTS => {
            filters::list_filter(host, stacks, ingredient.children.is_some())
        }
        _ => None,
    }
}
