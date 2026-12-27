//! Create's processing recipes (`ProcessingRecipe`, `ProcessingOutput`) as typed tables, and the
//! machines that run them. Recipes are read once per world load or `/reload` into a `Book`
//! indexed by input item; nothing reads recipe JSON during a tick.

use crate::name::Name;
use std::collections::HashMap;

/// `ProcessingOutput`: an item, a count, and the chance each of the count is made.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub item: String,
    pub count: u8,
    pub chance: f32,
}

impl Output {
    /// One of `item`, always made.
    pub fn one(item: impl Into<String>) -> Output {
        Output {
            item: item.into(),
            count: 1,
            chance: 1.0,
        }
    }

    /// `ProcessingOutput.rollOutput`: the item and how many of it are made ([`rolled_count`]),
    /// None when every roll misses.
    pub fn rolled(&self, next: impl FnMut() -> f32) -> Option<(String, u8)> {
        let count = rolled_count(self.count.into(), self.chance, next) as u8;
        (count > 0).then(|| (self.item.clone(), count))
    }
}

/// One processing recipe: its ingredients (each a list of items any of which fits), results
/// and `processing_time` (0 when the recipe has none, as Create reads it).
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub id: String,
    pub ingredients: Vec<Vec<String>>,
    pub results: Vec<Output>,
    pub time: i32,
}

/// What the files of a recipe type may hold (`ProcessingRecipe.getMaxInputCount` and its likes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    pub inputs: usize,
    pub outputs: usize,
    pub fluid_inputs: usize,
    pub fluid_outputs: usize,
    /// `canSpecifyDuration`.
    pub duration: bool,
    /// `canRequireHeat`.
    pub heat: bool,
}

impl Limits {
    /// `BasinRecipe`'s, for `create:basin`, `create:mixing` and `create:compacting`.
    const BASIN: Limits = Limits {
        inputs: 64,
        outputs: 4,
        fluid_inputs: 2,
        fluid_outputs: 2,
        duration: true,
        heat: true,
    };

    /// Those of Create's own processing types; None for a type that isn't one.
    pub fn of_create(kind: &str) -> Option<Limits> {
        let (inputs, outputs, duration) = match kind.strip_prefix("create:")? {
            "crushing" => (1, 7, true),
            "milling" | "cutting" => (1, 4, true),
            "pressing" => (1, 2, false),
            "splashing" | "haunting" => (1, 12, false),
            "sandpaper_polishing" => (1, 1, false),
            "deploying" | "item_application" => (2, 4, false),
            "basin" | "mixing" | "compacting" => return Some(Self::BASIN),
            "filling" => {
                return Some(Limits {
                    inputs: 1,
                    outputs: 1,
                    fluid_inputs: 1,
                    ..Limits::default()
                });
            }
            "emptying" => {
                return Some(Limits {
                    inputs: 1,
                    outputs: 1,
                    fluid_outputs: 1,
                    ..Limits::default()
                });
            }
            _ => return None,
        };
        Some(Limits {
            inputs,
            outputs,
            duration,
            ..Limits::default()
        })
    }

    /// `ProcessingRecipe.validate`: what keeps a file that holds `used` from loading. A file
    /// with a duration or a heat has it `true`.
    pub fn errors(&self, used: &Limits) -> Vec<String> {
        let mut errors = Vec::new();
        for (what, used, most) in [
            ("item inputs", used.inputs, self.inputs),
            ("item outputs", used.outputs, self.outputs),
            ("fluid inputs", used.fluid_inputs, self.fluid_inputs),
            ("fluid outputs", used.fluid_outputs, self.fluid_outputs),
        ] {
            if used > most {
                errors.push(format!("more {what} ({used}) than supported ({most})"));
            }
        }
        if used.duration && !self.duration {
            errors.push("a duration, which has no impact on this type of recipe".into());
        }
        if used.heat && !self.heat {
            errors.push("a heat condition, which has no impact on this type of recipe".into());
        }
        errors
    }
}

/// The recipes of one type, indexed by the items their first ingredient takes.
#[derive(Clone, Debug, Default)]
pub struct Book {
    pub recipes: Vec<Recipe>,
    by_item: HashMap<String, Vec<u32>>,
}

impl Book {
    pub fn new(recipes: Vec<Recipe>) -> Book {
        let mut by_item: HashMap<String, Vec<u32>> = HashMap::new();
        for (i, r) in recipes.iter().enumerate() {
            if let Some(first) = r.ingredients.first() {
                for item in first {
                    by_item.entry(item.clone()).or_default().push(i as u32);
                }
            }
        }
        Book { recipes, by_item }
    }

    /// The first recipe (in data order) a single input item fits: one hash lookup.
    pub fn find_single(&self, item: &str) -> Option<u32> {
        self.by_item
            .get(item)?
            .iter()
            .copied()
            .find(|&i| self.recipes[i as usize].ingredients.len() == 1)
    }

    /// Every single-ingredient recipe the item fits, in data order (`firstIngredientMatches`).
    pub fn matching(&self, item: &str) -> Vec<u32> {
        self.by_item.get(item).map_or_else(Vec::new, |v| {
            v.iter()
                .copied()
                .filter(|&i| self.recipes[i as usize].ingredients.len() == 1)
                .collect()
        })
    }

    pub fn get(&self, id: u32) -> &Recipe {
        &self.recipes[id as usize]
    }

    pub fn is_empty(&self) -> bool {
        self.recipes.is_empty()
    }
}

/// A small random source for result rolls (xorshift64*). Create rolls with the level's random;
/// the odds are the same, the sequence is not.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed | 1)
    }
    pub fn next_float(&mut self) -> f32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let v = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D);
        (v >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// `ProcessingOutput.rollOutput`: how many of `count` are made, each by `chance`, `next` a random
/// number in 0..1.
pub fn rolled_count(count: u32, chance: f32, mut next: impl FnMut() -> f32) -> u32 {
    if chance >= 1.0 {
        return count;
    }
    (0..count).filter(|_| next() <= chance).count() as u32
}

/// `ProcessingRecipe.rollResults`: each output's count, less one for each roll above its chance.
pub fn roll(recipe: &Recipe, rng: &mut Rng) -> Vec<(String, u8)> {
    recipe
        .results
        .iter()
        .filter_map(|o| o.rolled(|| rng.next_float()))
        .collect()
}

/// [`roll`] as stacks.
pub fn roll_stacks(recipe: &Recipe, rng: &mut Rng) -> Vec<Stack> {
    let made = roll(recipe, rng).into_iter();
    made.map(|(item, n)| Stack::new(item, n)).collect()
}

/// `AllRecipeTypes.CAN_BE_AUTOMATED`: a recipe whose id ends in `_manual_only` is crafted by
/// hand only.
pub fn can_be_automated(id: &str) -> bool {
    !id.ends_with("_manual_only")
}

/// `AllRecipeTypes.shouldIgnoreInAutomation`: a recipe crafters, presses, mixers, saws and
/// factory gauges leave alone: one for hands only, or one whose file's `type` is a serializer
/// in the tag `create:automation_ignore` (`ignored`).
pub fn ignored_in_automation(id: &str, serializer: &str, ignored: &[String]) -> bool {
    !can_be_automated(id)
        || ignored.iter().any(|i| {
            i == serializer
                || i.strip_prefix("minecraft:")
                    .is_some_and(|bare| bare == serializer)
        })
}

/// The name of a stack of item `id` that answers the component ingredients numbered `answered`,
/// or of what such an ingredient (one number) takes.
pub fn tested(id: &str, answered: &[usize]) -> String {
    let mut name = id.to_owned();
    for n in answered {
        name.push('~');
        name.push_str(&n.to_string());
    }
    name
}

/// Whether an ingredient's entry `wants` (an item's id, or a [`tested`] one) takes a stack named
/// `has` (its item's id, [`tested`] where recipes ask).
pub fn takes(wants: &str, has: &str) -> bool {
    let mut has = has.split('~');
    let id = has.next();
    match wants.split_once('~') {
        None => id == Some(wants),
        Some((item, n)) => id == Some(item) && has.any(|answered| answered == n),
    }
}

/// A slot: an item and its count, with the item's stack limit.
pub type Slot = Option<(String, u8)>;

/// `ProcessingInventory`'s slots (`super(32)`).
pub const INVENTORY_SLOTS: usize = 32;

/// A whole stack: its name, its count, and the sequenced assembly progress it carries when the
/// name doesn't hold it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stack {
    pub item: Name,
    pub count: u8,
    pub progress: Option<crate::sequenced::Progress>,
}

impl Stack {
    pub fn new(item: impl Into<Name>, count: u8) -> Stack {
        Stack {
            item: item.into(),
            count,
            progress: None,
        }
    }
}

impl From<(String, u8)> for Stack {
    fn from((item, count): (String, u8)) -> Stack {
        Stack::new(item, count)
    }
}

/// A crushing wheel controller's or saw's `ProcessingInventory` slot by slot, as
/// `ItemHelper.dropContents` walks it: the input in slot 0, the results from slot 1 once applied.
pub fn inventory_slots(
    stacks: impl IntoIterator<Item = impl Into<Stack>>,
    applied: bool,
) -> Vec<Option<Stack>> {
    let mut out = vec![None; INVENTORY_SLOTS];
    for (slot, stack) in out.iter_mut().skip(usize::from(applied)).zip(stacks) {
        *slot = Some(stack.into());
    }
    out
}

/// Whether `slots` may take some of `item`, by the item alone: one is empty, or holds the item with
/// less than `max` of it. A no is sure, whatever the stacks' components, and needs none of them.
pub fn may_take<K: PartialEq>(
    slots: impl IntoIterator<Item = Option<(K, u32)>>,
    item: &K,
    max: u32,
) -> bool {
    slots
        .into_iter()
        .any(|s| s.is_none_or(|(held, n)| held == *item && n < max))
}

/// `ItemHandlerHelper.insertItemStacked`: onto stacks of the same item first, then into empty
/// slots. Returns what did not fit (Create's machines throw it away).
pub fn insert_stacked(slots: &mut [Slot], item: &str, mut count: u8, max: u8) -> u8 {
    for (it, n) in slots.iter_mut().flatten() {
        if count == 0 {
            break;
        }
        if it == item && *n < max {
            let moved = count.min(max - *n);
            *n += moved;
            count -= moved;
        }
    }
    for slot in slots.iter_mut() {
        if count == 0 {
            break;
        }
        if slot.is_none() {
            let moved = count.min(max);
            *slot = Some((item.to_owned(), moved));
            count -= moved;
        }
    }
    count
}

/// `MillstoneBlockEntity`'s state: its timer and the recipe it last found.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Millstone {
    pub timer: i32,
    pub recipe: Option<u32>,
}

/// `MillstoneBlockEntity.getProcessingSpeed`.
pub fn processing_speed(speed: f32) -> i32 {
    ((speed / 16.0).abs() as i32).clamp(1, 512)
}

/// `SoundScapes.milling`: each sound (its event and the entry's first event's relative volume
/// and pitch) and how often it plays.
pub const MILLING_SCAPE: [(&str, f32, f32, i32); 2] = [
    ("minecraft:block.netherrack.hit", 1.545, 0.75, 1),
    ("minecraft:block.gravel.place", 0.425, 0.75, 2),
];

/// One tick of `MillstoneBlockEntity.tick` on the server: returns the recipe to process now
/// (`process()`), with its input taken and its results rolled by the caller. `input` is the
/// input slot's item; `outputs_full` whether any output slot is at its limit.
pub fn tick_millstone(
    m: &mut Millstone,
    speed: f32,
    input: Option<&str>,
    outputs_full: bool,
    book: &Book,
) -> Option<u32> {
    if speed == 0.0 || outputs_full {
        return None;
    }
    if m.timer > 0 {
        m.timer -= processing_speed(speed);
        if m.timer <= 0 {
            // process(): the last recipe, or the one the input fits now.
            let item = input?;
            let fits = |r: u32| book.get(r).ingredients[0].iter().any(|i| i == item);
            return match m.recipe.filter(|&r| fits(r)) {
                Some(r) => Some(r),
                None => {
                    m.recipe = book.find_single(item);
                    m.recipe
                }
            };
        }
        return None;
    }
    let item = input?;
    let fits = m
        .recipe
        .is_some_and(|r| book.get(r).ingredients[0].iter().any(|i| i == item));
    if !fits {
        match book.find_single(item) {
            None => m.timer = 100,
            Some(r) => {
                m.recipe = Some(r);
                m.timer = book.get(r).time;
            }
        }
        return None;
    }
    m.timer = book.get(m.recipe.unwrap()).time;
    None
}

/// `ItemHelper.addToList`: `stack` onto those like it in `list` (up to `max` each), the rest as a
/// new stack.
pub fn add_to_list(list: &mut Vec<Stack>, mut stack: Stack, max: &impl Fn(&str) -> u8) {
    for have in list.iter_mut() {
        if stack.count > 0 && have.item == stack.item && have.progress == stack.progress {
            let moved = stack.count.min(max(&have.item).saturating_sub(have.count));
            have.count += moved;
            stack.count -= moved;
        }
    }
    if stack.count > 0 {
        list.push(stack);
    }
}

/// `RecipeApplier.applyRecipeOn`: each of `count` items makes what `one` rolls and gives its
/// crafting `remainder` back, all of it in stacks of at most `max`.
pub fn apply_to_all(
    count: u8,
    remainder: Option<&str>,
    max: impl Fn(&str) -> u8,
    mut one: impl FnMut() -> Vec<Stack>,
) -> Vec<Stack> {
    let mut list = Vec::new();
    for _ in 0..count {
        let back = remainder.map(|r| Stack::new(r, 1));
        for stack in one().into_iter().chain(back) {
            add_to_list(&mut list, stack, &max);
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machines_leave_hand_only_and_tagged_recipes_alone() {
        let tag = ["minecraft:crafting_shaped".to_owned(), "x:odd".to_owned()];
        let shaped = "minecraft:crafting_shaped";
        assert!(!ignored_in_automation("x:stick", shaped, &[]));
        assert!(ignored_in_automation("x:stick_manual_only", shaped, &[]));
        assert!(ignored_in_automation("x:stick", shaped, &tag));
        assert!(ignored_in_automation("x:stick", "crafting_shaped", &tag));
        assert!(ignored_in_automation("x:stick", "x:odd", &tag));
        assert!(!ignored_in_automation("x:stick", "odd", &tag));
    }

    #[test]
    fn a_file_over_its_types_limits_says_each_reason() {
        let pressing = Limits::of_create("create:pressing").unwrap();
        let used = Limits {
            inputs: 1,
            outputs: 2,
            ..Limits::default()
        };
        assert!(pressing.errors(&used).is_empty());
        let over = Limits {
            inputs: 2,
            outputs: 3,
            fluid_inputs: 1,
            fluid_outputs: 1,
            duration: true,
            heat: true,
        };
        assert_eq!(pressing.errors(&over).len(), 6);
        assert_eq!(over.errors(&over), Vec::<String>::new());
        assert!(
            !Limits::of_create("create:cutting")
                .unwrap()
                .errors(&over)
                .iter()
                .any(|e| e.contains("duration"))
        );
        let mixing = Limits::of_create("create:mixing").unwrap();
        assert!(mixing.errors(&Limits { outputs: 4, ..over }).is_empty());
        for (kind, fluids) in [("create:filling", (1, 0)), ("create:emptying", (0, 1))] {
            let limits = Limits::of_create(kind).unwrap();
            assert_eq!((limits.fluid_inputs, limits.fluid_outputs), fluids);
            assert_eq!(limits.errors(&over).len(), 5, "{kind}");
        }
        assert_eq!(Limits::of_create("create:sequenced_assembly"), None);
        assert_eq!(Limits::of_create("mymod:pressing"), None);
    }

    #[test]
    fn an_applied_inventory_keeps_its_results_after_the_input_slot() {
        let gravel = ("minecraft:gravel".to_owned(), 6);
        let before = inventory_slots(vec![gravel.clone()], false);
        assert_eq!(before.len(), INVENTORY_SLOTS);
        assert_eq!(before[0], Some(gravel.clone().into()));
        let after = inventory_slots(vec![gravel.clone()], true);
        assert_eq!((&after[0], &after[1]), (&None, &Some(gravel.into())));
        assert!(after[2..].iter().all(Option::is_none));
    }

    fn wheat_book() -> Book {
        // data/create/recipe/milling/wheat.json
        Book::new(vec![Recipe {
            id: "create:milling/wheat".into(),
            ingredients: vec![vec!["minecraft:wheat".into()]],
            results: vec![
                Output {
                    item: "create:wheat_flour".into(),
                    count: 1,
                    chance: 1.0,
                },
                Output {
                    item: "create:wheat_flour".into(),
                    count: 2,
                    chance: 0.25,
                },
                Output {
                    item: "minecraft:wheat_seeds".into(),
                    count: 1,
                    chance: 0.25,
                },
            ],
            time: 150,
        }])
    }

    /// `SoundScapes.milling`: two of the crushing sounds, every tick and every other one.
    #[test]
    fn a_millstone_grinds_with_two_scape_sounds() {
        assert_eq!(
            MILLING_SCAPE,
            [
                ("minecraft:block.netherrack.hit", 1.545, 0.75, 1),
                ("minecraft:block.gravel.place", 0.425, 0.75, 2),
            ]
        );
    }

    #[test]
    fn a_millstone_mills_wheat_in_150_ticks_of_work() {
        let book = wheat_book();
        let mut m = Millstone::default();
        // First tick with input: it finds the recipe and sets its timer.
        assert_eq!(
            tick_millstone(&mut m, 32.0, Some("minecraft:wheat"), false, &book),
            None
        );
        assert_eq!(m.timer, 150);
        // 32 RPM works 2 a tick: 75 more ticks.
        let mut ticks = 0;
        let done = loop {
            ticks += 1;
            if let Some(r) = tick_millstone(&mut m, 32.0, Some("minecraft:wheat"), false, &book) {
                break r;
            }
        };
        assert_eq!((ticks, done), (75, 0));
        // Stopped, or with a full output, nothing happens.
        let before = m;
        assert_eq!(
            tick_millstone(&mut m, 0.0, Some("minecraft:wheat"), false, &book),
            None
        );
        assert_eq!(
            tick_millstone(&mut m, 16.0, Some("minecraft:wheat"), true, &book),
            None
        );
        assert_eq!(m, before);
        // An item no recipe takes waits 100.
        let mut n = Millstone::default();
        tick_millstone(&mut n, 16.0, Some("minecraft:dirt"), false, &book);
        assert_eq!(n.timer, 100);
    }

    #[test]
    fn rolls_keep_create_s_odds() {
        let book = wheat_book();
        let mut rng = Rng::new(7);
        let mut flour = 0u32;
        let mut seeds = 0u32;
        for _ in 0..4000 {
            for (item, n) in roll(book.get(0), &mut rng) {
                match item.as_str() {
                    "create:wheat_flour" => flour += u32::from(n),
                    _ => seeds += u32::from(n),
                }
            }
        }
        // Expected: 1 + 2 * 0.25 = 1.5 flour, 0.25 seeds a wheat.
        assert!((5700..6300).contains(&flour), "{flour}");
        assert!((850..1150).contains(&seeds), "{seeds}");
    }

    #[test]
    fn stacked_insertion_fills_matching_stacks_first() {
        let mut slots: Vec<Slot> = vec![None, Some(("a".into(), 60)), None];
        assert_eq!(insert_stacked(&mut slots, "a", 10, 64), 0);
        assert_eq!(
            slots,
            vec![Some(("a".into(), 6)), Some(("a".into(), 64)), None]
        );
        assert_eq!(insert_stacked(&mut slots, "b", 200, 64), 200 - 64);
    }

    #[test]
    fn slots_may_take_an_item_onto_its_like_or_into_a_free_one() {
        let full = |held: &str, n| vec![Some((held.to_owned(), n)); 3];
        let coal = "coal".to_owned();
        assert!(!may_take(full("stone", 1), &coal, 64));
        assert!(!may_take(full("coal", 64), &coal, 64));
        assert!(may_take(full("coal", 63), &coal, 64));
        let mut free = full("stone", 1);
        free[2] = None;
        assert!(may_take(free, &coal, 64));
    }
}
