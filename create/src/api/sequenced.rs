//! Sequenced assembly for addon machines (`SequencedAssemblyRecipe`, `SequencedAssemblyItem`).
//!
//! A `create:sequenced_assembly` recipe takes an item through a list of steps, each of one
//! machine's recipe type (`create:pressing`, or an addon's own such as `mymod:charging`), a
//! number of loops. Between steps the item is the recipe's transitional item and carries the
//! recipe and the step it is at.
//!
//! An addon machine asks [`next_step`] for its recipe type before its own recipes, as Create's
//! machines do (`SequencedAssemblyRecipe.getRecipe`), and turns one item of the stack into what
//! [`advance`] gives once it has run the step. [`progress`] reads what a stack carries.
//!
//! An addon's own type is one a step may have once [`register_step_type`] has said how such a step
//! is described (`IAssemblyRecipe`); its own fields are in [`Step::json`]. An addon's transitional
//! item gets Create's progress bar from [`register_transitional_item`].

use crate::platform::{ClientHost, ItemStack, LevelRef, Registrar, ServerHost, Text};

/// What a stack carries of the assembly it is in (`SequencedAssemblyRecipe.SequencedAssembly`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Progress {
    /// The `create:sequenced_assembly` recipe's id.
    pub recipe: String,
    /// The number of steps done, over all loops (`step`).
    pub step: u32,
    /// The part of all steps done, `0.0..=1.0`, as the item's bar shows it (`progress`).
    pub fraction: f32,
}

/// The step of a sequenced assembly an item is at (`SequencedAssemblyRecipe.getNextRecipe`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Step {
    /// The `create:sequenced_assembly` recipe's id.
    pub recipe: String,
    /// The step's recipe type (`create:pressing`, `mymod:charging`).
    pub recipe_type: String,
    /// The number of steps done before this one, over all loops; `0` for an item that isn't in an
    /// assembly yet.
    pub step: u32,
    /// The steps of the whole assembly: those of its sequence times its loops.
    pub total: u32,
    /// The step's `processing_time` in ticks (`0` when omitted).
    pub processing_time: i32,
    /// The items the step's second ingredient takes (what a deployer holds), when it has one;
    /// empty when the game has none of them.
    pub with_items: Option<Vec<String>>,
    /// The fluid the step takes, as [`Fill::fluid_key`] names it or `#` and the name of a fluid
    /// tag, and how much in mB, when one of its ingredients is a fluid.
    ///
    /// [`Fill::fluid_key`]: crate::api::spouting::Fill::fluid_key
    pub with_fluid: Option<(String, u32)>,
    /// Whether the step leaves the second ingredient as it is (`keep_held_item`).
    pub keep_held_item: bool,
    /// The step as the recipe's `sequence` holds it, as JSON text, for an addon's own fields.
    pub json: String,
}

/// What a step turned one item into (`SequencedAssemblyRecipe.advance`).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Advanced {
    /// The assembly goes on: one transitional item, a step further.
    Next(ItemStack),
    /// The last step is done: a result, rolled from the recipe's `results` by weight.
    Done(ItemStack),
    /// The last step is done and the recipe has no result to give (`ItemStack.EMPTY`).
    Nothing,
}

/// Why [`register_transitional_item`] refused an item id.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TransitionalItemError {
    /// The id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:incomplete_coil`.
    InvalidId { item: String },
    /// The item id is in a namespace another mod can't register (`create:`, `minecraft:`).
    ReservedNamespace { item: String },
}

impl std::fmt::Display for TransitionalItemError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { item } => write!(f, "`{item}` is not a namespaced item id"),
            Self::ReservedNamespace { item } => write!(
                f,
                "`{item}` is in a namespace another mod can't register transitional items in"
            ),
        }
    }
}

impl std::error::Error for TransitionalItemError {}

/// Why [`register_step_type`] refused a recipe type.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StepTypeError {
    /// The id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:charging`.
    InvalidId { id: String },
    /// The type is in a namespace another mod can't register (`create:`, `minecraft:`).
    ReservedNamespace { id: String },
}

impl std::fmt::Display for StepTypeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced recipe type id"),
            Self::ReservedNamespace { id } => write!(
                f,
                "`{id}` is in a namespace another mod can't register step types in"
            ),
        }
    }
}

impl std::error::Error for StepTypeError {}

/// What a step does, in a few words, for the tooltip of the item it is next for
/// (`IAssemblyRecipe.getDescriptionForAssembly`): "Process in Press" for `create:pressing`. Asked
/// on a client.
pub type DescribeStepFn = fn(&dyn ClientHost, &Step) -> Text;

/// Lets the steps of a sequenced assembly be of `recipe_type` (`mymod:charging`), an addon
/// machine's, as a Java recipe class does by implementing `IAssemblyRecipe`.
///
/// Call from `Hooks::register` on both sides. The server doesn't load an assembly with a step of a
/// type that isn't Create's (`create:pressing`, `create:cutting`, `create:deploying`,
/// `create:filling`) or registered here, and says so in its log. `describe` gives the text a
/// client shows for such a step in "Next: ..." and the lines after it.
///
/// A second call for the same type replaces `describe`. When `describe` panics the step reads
/// "Invalid" from then on; the recipes stay loaded.
pub fn register_step_type(
    recipe_type: &str,
    describe: DescribeStepFn,
) -> Result<(), StepTypeError> {
    if !super::is_id(recipe_type) {
        return Err(StepTypeError::InvalidId {
            id: recipe_type.to_owned(),
        });
    }
    if matches!(
        recipe_type.split_once(':'),
        Some(("create" | "minecraft", _))
    ) {
        return Err(StepTypeError::ReservedNamespace {
            id: recipe_type.to_owned(),
        });
    }
    crate::glue::processing::assembly_steps::register(recipe_type, describe);
    Ok(())
}

/// The assembly `stack` is part way through, or `None` when it isn't in one.
///
/// Reads the stack alone, on either side: the recipe it names may be gone since.
pub fn progress(stack: &ItemStack) -> Option<Progress> {
    crate::glue::processing::sequenced_api::progress(stack)
}

/// The step `stack` is at when it is of `recipe_type` (`SequencedAssemblyRecipe.getRecipe`): the
/// first assembly that takes the stack and whose next step is of that type.
///
/// An assembly takes its transitional item carrying its own progress, and at its first step the
/// items of its `ingredient`. The step's second ingredient or fluid isn't checked: compare
/// [`Step::with_items`], [`Step::with_fluid`] or [`Step::json`] with what the machine holds. When
/// one item can start several assemblies, [`next_steps`] gives them all to choose from.
///
/// Server thread only; `None` elsewhere, and before recipes load.
pub fn next_step(host: &dyn ServerHost, stack: &ItemStack, recipe_type: &str) -> Option<Step> {
    next_steps(host, stack, recipe_type).into_iter().next()
}

/// Every step of `recipe_type` that `stack` is at (`SequencedAssemblyRecipe.getRecipes`), in the
/// order the recipes are loaded. An item in an assembly is at one step at most; one that starts
/// several assemblies is at the first step of each.
///
/// Server thread only; empty elsewhere, and before recipes load.
pub fn next_steps(host: &dyn ServerHost, stack: &ItemStack, recipe_type: &str) -> Vec<Step> {
    crate::glue::processing::sequenced_api::next_steps(host, stack, recipe_type)
}

/// What one item of `stack` becomes once a machine has run `step` on it
/// (`SequencedAssemblyRecipe.advance`), a result rolled with the level's random.
///
/// Changes nothing: take one item of the stack and what the step used, then put the answer in its
/// place. As in Create, the answer is a new item: what `stack` carried besides its progress is not
/// copied. Ask when the machine finishes, not when it starts, for each call rolls again.
///
/// `None` when `stack` is no longer at `step` (another item, another step, or a reload that
/// changed the recipe) or the level is gone: nothing was made, so leave the item as it is. Server
/// thread only.
pub fn advance(
    host: &mut dyn ServerHost,
    level: LevelRef,
    stack: &ItemStack,
    step: &Step,
) -> Option<Advanced> {
    crate::glue::processing::sequenced_api::advance(host, level, stack, step)
}

/// Gives the addon item `item` Create's progress bar (`SequencedAssemblyItem`): always shown, from
/// amber to cyan as the assembly goes on.
///
/// Call from `Hooks::register` on both sides, after declaring the item. Declare it with a stack
/// size of 1, as Create's transitional items are. A recipe may name any item as its
/// `transitional_item`; this only adds the bar. A second call for the same item does nothing.
pub fn register_transitional_item(
    r: &mut dyn Registrar,
    item: &str,
) -> Result<(), TransitionalItemError> {
    if !super::is_id(item) {
        return Err(TransitionalItemError::InvalidId {
            item: item.to_owned(),
        });
    }
    if matches!(item.split_once(':'), Some(("create" | "minecraft", _))) {
        return Err(TransitionalItemError::ReservedNamespace {
            item: item.to_owned(),
        });
    }
    crate::glue::items::sequenced::register_addon(r, item);
    Ok(())
}
