//! Sequenced assembly (`SequencedAssemblyRecipe`, `SequencedRecipe`): an item goes through a
//! list of processing steps (pressing, deploying, filling, cutting) a number of loops; between
//! steps it is the recipe's transitional item, carrying the recipe and the step it is at
//! (`SequencedAssembly`), and after the last it becomes one of the results, by weight. Each
//! machine asks for the step an item is at before its own recipes (`getRecipe`).

use crate::processing::Stack;

/// One step: the machine's recipe type, and what else it takes (a deployer's held item, a
/// spout's fluid), with whether a deployer keeps its item.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub kind: String,
    /// The items the step's second ingredient accepts (a deployer's), if it has one.
    pub with: Option<Vec<String>>,
    /// The fluid and amount a filling step takes.
    pub fluid: Option<(String, u32)>,
    pub keep_held: bool,
    /// Its `processing_time` (a saw's).
    pub time: i32,
    /// The first item its own `results` name (`getResultItem`), which a saw's filter is asked
    /// about. The step makes what [`Assembly::advance`] says, whatever this is.
    pub made: Option<String>,
}

/// A result of the pool, its count and weight (`chance`).
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub item: String,
    pub count: u8,
    pub weight: f32,
}

/// A `create:sequenced_assembly` recipe.
#[derive(Clone, Debug, PartialEq)]
pub struct Assembly {
    pub id: String,
    /// The items its first step takes besides the transitional item (`ingredient`).
    pub ingredient: Vec<String>,
    /// The transitional item as a step makes it, with any components the recipe gives it.
    pub transitional: String,
    pub steps: Vec<Step>,
    pub loops: u32,
    pub results: Vec<Outcome>,
}

/// What an item says of the assembly it is in (`SequencedAssembly`: the recipe, its step).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub id: String,
    pub step: u32,
}

/// What a step turns its item into.
#[derive(Clone, Debug, PartialEq)]
pub enum Advanced {
    /// The transitional item, a step further (`progress` is the step over all steps).
    Next {
        item: String,
        progress: Progress,
        fraction: f32,
    },
    /// The last step done: a result of the pool.
    Done { item: String, count: u8 },
    /// The pool rolled nothing.
    Nothing,
}

impl Assembly {
    /// `appliesTo`: an item in the middle of this assembly (its transitional item with its
    /// progress, whatever other components either has), or one its first step takes.
    pub fn applies_to(&self, item: &str, progress: Option<&Progress>) -> bool {
        match progress {
            Some(p) => crate::arm::item_id(&self.transitional) == item && p.id == self.id,
            None => self.ingredient.iter().any(|i| i == item),
        }
    }

    /// The steps of the whole assembly: its sequence, each loop.
    pub fn total_steps(&self) -> u32 {
        (self.steps.len() as u32).saturating_mul(self.loops)
    }

    /// `getNextRecipe`: the step the item is at.
    pub fn next_step(&self, progress: Option<&Progress>) -> Option<&Step> {
        if self.steps.is_empty() {
            return None;
        }
        let step = progress.map_or(0, |p| p.step) as usize;
        self.steps.get(step % self.steps.len())
    }

    /// The step the item is at, when the assembly applies to it and that step is of type `kind`.
    fn step_of_kind(&self, item: &str, progress: Option<&Progress>, kind: &str) -> Option<&Step> {
        if !self.applies_to(item, progress) {
            return None;
        }
        self.next_step(progress).filter(|s| s.kind == kind)
    }

    /// `advance`: after its step the item is the transitional item a step on, or, past its last
    /// loop, a result rolled from the pool by weight (`rollResult`; `roll`, in 0..1, is asked for
    /// then alone).
    pub fn advance(&self, progress: Option<&Progress>, roll: impl FnOnce() -> f32) -> Advanced {
        let step = progress.map_or(0, |p| p.step);
        let len = self.steps.len().max(1) as u32;
        if (step + 1) / len >= self.loops {
            let total: f32 = self.results.iter().map(|r| r.weight).sum();
            let mut number = roll() * total;
            for r in &self.results {
                number -= r.weight;
                if number < 0.0 {
                    return Advanced::Done {
                        item: r.item.clone(),
                        count: r.count,
                    };
                }
            }
            return Advanced::Nothing;
        }
        Advanced::Next {
            item: self.transitional.clone(),
            progress: Progress {
                id: self.id.clone(),
                step: step + 1,
            },
            fraction: (step + 1) as f32 / (len * self.loops) as f32,
        }
    }
}

impl Advanced {
    /// The one stack the step leaves, a half-made item's progress with it.
    pub fn stack(self) -> Option<Stack> {
        match self {
            Advanced::Next { item, progress, .. } => Some(Stack {
                progress: Some(progress),
                ..Stack::new(item, 1)
            }),
            Advanced::Done { item, count } => Some(Stack::new(item, count)),
            Advanced::Nothing => None,
        }
    }
}

/// `SequencedAssemblyRecipe.getRecipes`: every assembly the item applies to whose step it is at
/// is of machine type `kind`, with that step.
pub fn steps_for<'a>(
    all: &'a [Assembly],
    item: &str,
    progress: Option<&Progress>,
    kind: &str,
) -> Vec<(&'a Assembly, &'a Step)> {
    all.iter()
        .filter_map(|a| Some((a, a.step_of_kind(item, progress, kind)?)))
        .collect()
}

/// `SequencedAssemblyRecipe.getRecipe`: the first assembly the item applies to whose step it is
/// at is of machine type `kind` and one the machine `takes` (its `recipeFilter`: what a deployer
/// holds, the fluid in a spout), with that step.
pub fn step_for<'a>(
    all: &'a [Assembly],
    item: &str,
    progress: Option<&Progress>,
    kind: &str,
    takes: impl Fn(&Step) -> bool,
) -> Option<(&'a Assembly, &'a Step)> {
    all.iter().find_map(|a| {
        let step = a.step_of_kind(item, progress, kind)?;
        takes(step).then_some((a, step))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine that takes any step of its type.
    fn any(_: &Step) -> bool {
        true
    }

    fn mechanism() -> Assembly {
        // Create's precision mechanism, shortened: deploy a cog, press, five loops.
        Assembly {
            id: "create:sequenced_assembly/precision_mechanism".into(),
            ingredient: vec!["create:golden_sheet".into()],
            transitional: "create:incomplete_precision_mechanism".into(),
            steps: vec![
                Step {
                    kind: "create:deploying".into(),
                    with: Some(vec!["create:cogwheel".into()]),
                    fluid: None,
                    keep_held: false,
                    time: 0,
                    made: None,
                },
                Step {
                    kind: "create:pressing".into(),
                    with: None,
                    fluid: None,
                    keep_held: false,
                    time: 0,
                    made: None,
                },
            ],
            loops: 5,
            results: vec![
                Outcome {
                    item: "create:precision_mechanism".into(),
                    count: 1,
                    weight: 120.0,
                },
                Outcome {
                    item: "create:golden_sheet".into(),
                    count: 1,
                    weight: 8.0,
                },
            ],
        }
    }

    #[test]
    fn an_item_steps_through_its_sequence_and_loops() {
        let all = vec![mechanism()];
        // A golden sheet: the first step, a deployer's; a press asks in vain.
        assert!(step_for(&all, "create:golden_sheet", None, "create:pressing", any).is_none());
        let (a, s) = step_for(&all, "create:golden_sheet", None, "create:deploying", any).unwrap();
        assert_eq!(
            s.with.as_deref(),
            Some(&["create:cogwheel".to_string()][..])
        );
        let Advanced::Next {
            item,
            progress,
            fraction,
        } = a.advance(None, || unreachable!())
        else {
            panic!("a step on");
        };
        assert_eq!(
            (item.as_str(), progress.step, fraction),
            ("create:incomplete_precision_mechanism", 1, 0.1)
        );
        // Now the press's; the deployer's again after it.
        let p = Some(&progress);
        assert!(step_for(&all, &item, p, "create:pressing", any).is_some());
        assert!(step_for(&all, &item, p, "create:deploying", any).is_none());
        // A transitional item of another assembly, or without progress, is nobody's.
        let other = Progress {
            id: "x".into(),
            step: 1,
        };
        assert!(step_for(&all, &item, Some(&other), "create:pressing", any).is_none());
        assert!(step_for(&all, &item, None, "create:pressing", any).is_none());
    }

    #[test]
    fn the_last_step_rolls_the_pool() {
        let a = mechanism();
        let last = Progress {
            id: a.id.clone(),
            step: 9,
        };
        // 2 steps × 5 loops: step 9's advance finishes; 120 to 8 by weight.
        assert_eq!(
            a.advance(Some(&last), || 0.5),
            Advanced::Done {
                item: "create:precision_mechanism".into(),
                count: 1
            }
        );
        assert_eq!(
            a.advance(Some(&last), || 0.99),
            Advanced::Done {
                item: "create:golden_sheet".into(),
                count: 1
            }
        );
        let eighth = Progress {
            id: a.id.clone(),
            step: 8,
        };
        assert!(matches!(
            a.advance(Some(&eighth), || unreachable!()),
            Advanced::Next { .. }
        ));
    }

    #[test]
    fn an_item_starting_two_assemblies_is_at_a_step_of_each() {
        let first = mechanism();
        let mut second = mechanism();
        second.id = "mymod:other".into();
        let mut pressed = mechanism();
        pressed.id = "mymod:pressed".into();
        pressed.steps.remove(0);
        assert_eq!(first.total_steps(), first.steps.len() as u32 * first.loops);
        let all = [pressed, first.clone(), second];
        let ids = |progress: Option<&Progress>, item: &str| -> Vec<String> {
            steps_for(&all, item, progress, "create:deploying")
                .iter()
                .map(|(a, _)| a.id.clone())
                .collect()
        };
        assert_eq!(
            ids(None, "create:golden_sheet"),
            [first.id.as_str(), "mymod:other"]
        );
        // Under way it is in one of them alone.
        let at = Progress {
            id: "mymod:other".into(),
            step: 2,
        };
        assert_eq!(ids(Some(&at), &first.transitional), ["mymod:other"]);
        assert!(ids(None, "minecraft:dirt").is_empty());
        let (a, _) = step_for(&all, "create:golden_sheet", None, "create:deploying", any).unwrap();
        assert_eq!(a.id, first.id);
    }

    #[test]
    fn a_machine_gets_the_first_assembly_whose_step_it_can_do() {
        let first = mechanism();
        let mut second = mechanism();
        second.id = "mymod:other".into();
        second.steps[0].with = Some(vec!["minecraft:stick".into()]);
        let all = [first, second];
        let with = |tool: &str| {
            step_for(&all, "create:golden_sheet", None, "create:deploying", |s| {
                let with = s.with.as_ref().unwrap();
                with.iter().any(|w| w == tool)
            })
            .map(|(a, _)| a.id.as_str())
        };
        assert_eq!(with("create:cogwheel"), Some(all[0].id.as_str()));
        assert_eq!(with("minecraft:stick"), Some("mymod:other"));
        assert_eq!(with("minecraft:dirt"), None);
    }

    /// `getTransitionalItem().getItem() == input.getItem()`: the item alone is compared.
    #[test]
    fn a_transitional_item_with_components_is_still_known() {
        let mut a = mechanism();
        a.transitional.push_str("#0a00");
        let Advanced::Next { item, progress, .. } = a.advance(None, || unreachable!()) else {
            panic!("a step on");
        };
        assert_eq!(item, a.transitional);
        assert!(a.applies_to("create:incomplete_precision_mechanism", Some(&progress)));
        assert!(!a.applies_to("create:golden_sheet", Some(&progress)));
    }
}
