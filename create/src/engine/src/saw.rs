//! Create's mechanical saw facing up (`SawBlockEntity` processing): an item dropped on it is
//! cut by its cutting recipes (taking turns when several fit), then thrown off the way it turns.

use crate::name::Name;
use crate::processing::{Recipe, Rng, Stack, add_to_list, roll};
use crate::sequenced::{Advanced, Assembly};
use crate::sound::Played;

/// `AllSoundEvents.SAW_ACTIVATE_WOOD`'s event, at the play's volume 3 and pitch 1.
pub const ACTIVATE_WOOD: (&str, f32, f32) = ("minecraft:entity.boat.paddle_land", 0.75 * 3.0, 1.5);
/// `AllSoundEvents.SAW_ACTIVATE_STONE`'s event.
pub const ACTIVATE_STONE: (&str, f32, f32) =
    ("minecraft:ui.stonecutter.take_result", 0.125 * 3.0, 1.25);

/// `SawBlockEntity.tickAudio`: the item it cut, once (`playEvent`), at volume 3; wood when its
/// block's sound type is `SoundType.WOOD`, stone otherwise.
pub fn cut_sound(wood: bool) -> Vec<Played> {
    vec![if wood { ACTIVATE_WOOD } else { ACTIVATE_STONE }]
}

/// Whether a client plays a saw's cut now: the saw applied its recipe since the client last
/// looked (`playEvent` set), and it is not standing still.
pub fn cut_started(applied: bool, seen_applied: bool, speed: f32) -> bool {
    applied && !seen_applied && speed != 0.0
}

/// The saw's inventory (`ProcessingInventory`): the input, then up to 9 results.
#[derive(Clone, Debug, PartialEq)]
pub struct Saw {
    pub slots: Vec<Stack>,
    pub remaining: f32,
    pub applied: bool,
    pub index: usize,
    /// `playEvent`: the item of the cut made this tick, for its sound.
    pub cut: Option<Name>,
}

impl Default for Saw {
    fn default() -> Saw {
        Saw {
            slots: Vec::new(),
            remaining: -1.0,
            applied: false,
            index: 0,
            cut: None,
        }
    }
}

/// What a tick asks of the glue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Wait,
    /// Start on the input with this many recipes fitting it (`start`).
    Start,
    /// Apply the current recipe now (`applyRecipe`).
    Apply,
    /// Let the results out (eject).
    Out,
}

impl Saw {
    /// `start`: with recipes, the next of them in turn, its time (`processing_time`) per 5 items;
    /// without, 10 ticks before the input goes on unchanged.
    pub fn start(&mut self, recipes: &[&Recipe]) {
        let count = self.slots.first().map_or(1, |s| i32::from(s.count));
        self.applied = false;
        if recipes.is_empty() {
            self.remaining = 10.0;
            return;
        }
        self.index += 1;
        if self.index >= recipes.len() {
            self.index = 0;
        }
        let time = recipes[self.index].time;
        self.remaining = (time * (count / 5).max(1)) as f32;
    }

    /// `ProcessingInventory.insertItem` into slot 0 of a saw holding nothing (`isItemValid`; a
    /// slot limit of one without `bulkCutting`), then its callback `start` on the `recipes` that
    /// fit, when the saw faces up (`canProcess`). How many of `stack` it took.
    pub fn insert(&mut self, slot: usize, stack: Stack, recipes: &[&Recipe], up: bool) -> u8 {
        if slot != 0 || !self.slots.is_empty() {
            return 0;
        }
        self.slots = vec![Stack { count: 1, ..stack }];
        self.applied = false;
        if up {
            self.start(recipes);
        }
        1
    }

    /// `tick` at `speed` rpm.
    pub fn tick(&mut self, speed: f32) -> Step {
        self.cut = None;
        if speed == 0.0 {
            return Step::Wait;
        }
        if self.remaining == -1.0 {
            return if !self.slots.is_empty() && !self.applied {
                Step::Start
            } else {
                Step::Wait
            };
        }
        self.remaining -= (speed.abs() / 24.0).clamp(1.0, 128.0);
        if self.remaining < 5.0 && !self.applied {
            self.applied = true;
            self.remaining = 20.0;
            self.cut = self.slots.first().map(|s| s.item.clone());
            return Step::Apply;
        }
        if self.remaining > 0.0 {
            return Step::Wait;
        }
        self.remaining = 0.0;
        Step::Out
    }

    /// `applyRecipe` with the recipe in turn: each item rolls its results, merged into stacks of
    /// at most `max`. No recipe: the input stays as it is.
    /// `remainder`: the input's crafting remainder (a bucket's), given back with each roll.
    pub fn apply(
        &mut self,
        recipe: Option<&Recipe>,
        max: impl Fn(&str) -> u8,
        rng: &mut Rng,
        remainder: Option<&str>,
    ) {
        let (Some(recipe), Some(count)) = (recipe, self.slots.first().map(|s| s.count)) else {
            return;
        };
        let mut list = Vec::new();
        for _ in 0..count {
            for (item, n) in roll(recipe, rng) {
                add_to_list(&mut list, Stack::new(item, n), &max);
            }
            if let Some(r) = remainder {
                add_to_list(&mut list, Stack::new(r, 1), &max);
            }
        }
        list.truncate(9);
        self.slots = list;
    }

    /// `applyRecipe` with a package: cut open, what was in it are the results.
    pub fn unpack(&mut self, contents: Vec<Stack>, max: impl Fn(&str) -> u8) {
        self.slots.clear();
        for stack in contents {
            add_to_list(&mut self.slots, stack, &max);
        }
    }

    /// After ejecting: empty, waiting (`remainingTime = -1`).
    pub fn clear(&mut self) {
        self.slots.clear();
        self.remaining = -1.0;
    }

    /// `applyRecipe` with a sequenced assembly's cutting step (`enforceNextResult`): each of the
    /// input `advance`s, to the transitional item a step on or a result of the pool.
    pub fn apply_assembly(&mut self, a: &Assembly, rng: &mut Rng) {
        let Some(input) = self.slots.first().cloned() else {
            return;
        };
        let mut list: Vec<Stack> = Vec::new();
        for _ in 0..input.count {
            let stack = match a.advance(input.progress.as_ref(), || rng.next_float()) {
                Advanced::Next { item, progress, .. } => Stack {
                    item: item.into(),
                    count: 1,
                    progress: Some(progress),
                },
                Advanced::Done { item, count } => Stack::new(item, count),
                Advanced::Nothing => continue,
            };
            let like = |s: &&mut Stack| s.item == stack.item && s.progress == stack.progress;
            match list.iter_mut().find(like) {
                Some(s) => s.count = s.count.saturating_add(stack.count),
                None => list.push(stack),
            }
        }
        self.slots = list;
        self.slots.truncate(9);
    }
}

/// `getItemMovementVec`: along x unless `axis_along_first`, the sign of the speed.
pub fn movement(along_first: bool, speed: f32) -> [i32; 3] {
    let s = if speed < 0.0 { -1 } else { 1 };
    if !along_first { [s, 0, 0] } else { [0, 0, -s] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::processing::Output;

    #[test]
    fn a_log_is_cut_into_planks_and_thrown_off() {
        let log = Recipe {
            id: "create:cutting/oak_log".into(),
            ingredients: vec![vec!["minecraft:oak_log".into()]],
            results: vec![Output {
                item: "minecraft:stripped_oak_log".into(),
                count: 1,
                chance: 1.0,
            }],
            time: 50,
        };
        let mut s = Saw {
            slots: vec![Stack::new("minecraft:oak_log", 2)],
            ..Saw::default()
        };
        assert_eq!(s.tick(32.0), Step::Start);
        s.start(&[&log]);
        assert_eq!(s.remaining, 50.0);
        let mut ticks = 0;
        while s.tick(32.0) != Step::Apply {
            ticks += 1;
        }
        // 32 rpm: 1.33 a tick, 50 → under 5 after 34 ticks.
        assert_eq!(ticks, 33);
        // `playEvent`: the input, once, whatever it is cut into.
        assert_eq!(s.cut.as_deref(), Some("minecraft:oak_log"));
        s.apply(Some(&log), |_| 64, &mut Rng::new(1), None);
        assert_eq!(s.slots, [Stack::new("minecraft:stripped_oak_log", 2)]);
        let mut out = 0;
        while s.tick(32.0) != Step::Out {
            out += 1;
            assert_eq!(s.cut, None);
        }
        assert_eq!(out, 15);
        assert_eq!(movement(false, -8.0), [-1, 0, 0]);
        // An input with a crafting remainder gives it back with each roll.
        let mut s = Saw {
            slots: vec![Stack::new("minecraft:oak_log", 2)],
            ..Saw::default()
        };
        s.apply(
            Some(&log),
            |_| 64,
            &mut Rng::new(1),
            Some("minecraft:bucket"),
        );
        assert_eq!(
            s.slots,
            [
                Stack::new("minecraft:stripped_oak_log", 2),
                Stack::new("minecraft:bucket", 2)
            ]
        );
    }

    #[test]
    fn an_item_put_in_starts_its_cut_at_once() {
        // Create: a stripped oak log dropped on an upward saw at 48 rpm has 50 left at once and
        // 48 after the next tick; it is cut on the 23rd tick and thrown off on the 33rd.
        let planks = Recipe {
            id: "create:cutting/runtime_generated/compat/minecraft/stripped_oak_log_to_oak_planks"
                .into(),
            ingredients: vec![vec!["minecraft:stripped_oak_log".into()]],
            results: vec![Output {
                item: "minecraft:oak_planks".into(),
                count: 6,
                chance: 1.0,
            }],
            time: 50,
        };
        let mut s = Saw::default();
        assert_eq!(
            s.insert(
                0,
                Stack::new("minecraft:stripped_oak_log", 1),
                &[&planks],
                true
            ),
            1
        );
        assert_eq!((s.remaining, s.index), (50.0, 0));
        assert_eq!(s.insert(0, Stack::new("minecraft:dirt", 1), &[], true), 0);
        let mut ticks = 1;
        while s.tick(48.0) != Step::Apply {
            ticks += 1;
        }
        assert_eq!(ticks, 23);
        s.apply(Some(&planks), |_| 64, &mut Rng::new(1), None);
        while s.tick(48.0) != Step::Out {
            ticks += 1;
        }
        assert_eq!(ticks + 1, 33);
        // Not facing up, it holds the item without a cut; no recipe, 10 ticks.
        let mut side = Saw::default();
        assert_eq!(
            side.insert(0, Stack::new("minecraft:oak_log", 1), &[&planks], false),
            1
        );
        assert_eq!(side.remaining, -1.0);
        let mut none = Saw::default();
        assert_eq!(
            none.insert(2, Stack::new("minecraft:dirt", 1), &[], true),
            0
        );
        none.insert(0, Stack::new("minecraft:dirt", 1), &[], true);
        assert_eq!(none.remaining, 10.0);
    }

    #[test]
    fn a_cutting_step_advances_the_assembly() {
        use crate::sequenced::{Outcome, Step as S};
        let step = |kind: &str| S {
            kind: kind.into(),
            with: None,
            fluid: None,
            keep_held: false,
            time: 50,
            made: None,
        };
        let a = Assembly {
            id: "x:cut".into(),
            ingredient: vec!["minecraft:oak_planks".into()],
            transitional: "x:incomplete".into(),
            steps: vec![step("create:cutting"), step("create:cutting")],
            loops: 1,
            results: vec![Outcome {
                item: "x:done".into(),
                count: 2,
                weight: 1.0,
            }],
        };
        let mut rng = Rng::new(1);
        let mut saw = Saw {
            slots: vec![Stack::new("minecraft:oak_planks", 1)],
            ..Saw::default()
        };
        saw.apply_assembly(&a, &mut rng);
        let partway = Stack {
            progress: Some(crate::sequenced::Progress {
                id: "x:cut".into(),
                step: 1,
            }),
            ..Stack::new("x:incomplete", 1)
        };
        assert_eq!(saw.slots, [partway]);
        saw.apply_assembly(&a, &mut rng);
        assert_eq!(saw.slots, [Stack::new("x:done", 2)]);
    }

    /// A cut sounds once, as the saw applies its recipe, at volume 3: the wood event or the
    /// stone one.
    #[test]
    fn a_saw_sounds_once_as_it_cuts_wood_or_stone() {
        assert_eq!(
            cut_sound(true),
            vec![("minecraft:entity.boat.paddle_land", 2.25, 1.5)]
        );
        assert_eq!(
            cut_sound(false),
            vec![("minecraft:ui.stonecutter.take_result", 0.375, 1.25)]
        );
        assert!(cut_started(true, false, 32.0));
        assert!(!cut_started(true, true, 32.0), "the same cut again");
        assert!(!cut_started(true, false, 0.0), "a saw that stands still");
        assert!(!cut_started(false, false, 32.0));
    }
}
