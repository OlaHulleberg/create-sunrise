//! Addon basin recipe types and basin processing (`BasinRecipe`, `BasinBlockEntity`,
//! `BasinOperatingBlockEntity`, `MechanicalPressBlockEntity`).
//!
//! Register an addon's basin recipe type from `Hooks::register` on both sides with
//! [`register_recipe_type`] or [`register_press_recipe_type`]. Recipes use Create's `BasinRecipe`
//! JSON format (`ingredients`, `results`, optional `processing_time`, optional
//! `heat_requirement`).
//!
//! Addon machines operating on a Create basin can check [`is_basin`], [`can_continue`], and
//! [`heat_level`], read what is in it with [`contents`], find matching recipes with
//! [`matching_recipes`], re-check a chosen recipe with [`recipe_matches`], and run it with
//! [`apply_recipe`]. An addon reads its recipes' own JSON fields with [`recipe_json`] and adds a
//! condition of its own to its recipe type with [`register_recipe_predicate`].
//!
//! An addon basin-like block under Create's mechanical press can read the press's cycle with
//! [`press_state`], start one in basin mode with [`start_press_basin`], and stop it by clearing
//! its basin link with [`clear_press_basin`].

use crate::glue::addon_calls::Role;
use crate::platform::{FluidStack, ItemStack, LevelRef, Registrar, ServerHost};
use create_engine::basin::HeatReq;
use create_engine::fan::Heat;
use std::sync::RwLock;

/// Why [`register_recipe_type`] or [`register_press_recipe_type`] refused a recipe type id.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterRecipeTypeError {
    /// The recipe type id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/`
    /// in its path), as `mymod:compression_molding`.
    InvalidId { recipe_type: String },
    /// The recipe type id is in a namespace whose recipe types Create or the game already decide
    /// (`create:`, `minecraft:`).
    ReservedNamespace { recipe_type: String },
}

impl std::fmt::Display for RegisterRecipeTypeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { recipe_type } => {
                write!(f, "`{recipe_type}` is not a namespaced recipe type id")
            }
            Self::ReservedNamespace { recipe_type } => {
                write!(
                    f,
                    "`{recipe_type}` is in a namespace another mod can't register basin recipe types in"
                )
            }
        }
    }
}

impl std::error::Error for RegisterRecipeTypeError {}

fn validate_recipe_type(recipe_type: &str) -> Result<(), RegisterRecipeTypeError> {
    if !super::is_id(recipe_type) {
        return Err(RegisterRecipeTypeError::InvalidId {
            recipe_type: recipe_type.to_owned(),
        });
    }
    if matches!(
        recipe_type.split_once(':'),
        Some(("create" | "minecraft", _))
    ) {
        return Err(RegisterRecipeTypeError::ReservedNamespace {
            recipe_type: recipe_type.to_owned(),
        });
    }
    Ok(())
}

/// Registers an addon basin recipe type (`BasinRecipe`) with the game and Create, without adding
/// it to Create's own mechanical press or mixer.
///
/// Call from `Hooks::register` on both sides. Create registers the recipe type and a raw JSON
/// serializer under `recipe_type` (do not register a second recipe type or serializer for the same
/// id), and reads its recipes on each data reload (`tags_updated`). This call does not turn off
/// press acceptance if another registration of the same id enabled it.
pub fn register_recipe_type(
    r: &mut dyn Registrar,
    recipe_type: &str,
) -> Result<(), RegisterRecipeTypeError> {
    validate_recipe_type(recipe_type)?;
    crate::glue::processing::recipes::register_addon_basin_type(r, recipe_type, false);
    Ok(())
}

/// Registers an addon basin recipe type (`BasinRecipe`) and lets Create's mechanical press
/// (`MechanicalPressBlockEntity`) accept it over a basin alongside `create:compacting` and square
/// crafting recipes (`canCompress`).
///
/// Call from `Hooks::register` on both sides. Create registers the recipe type and a raw JSON
/// serializer under `recipe_type` (do not register a second recipe type or serializer for the same
/// id). The press uses Create's `RecipeTrie` and basin filters. Any registration asking for the
/// press enables it for that type. Java Create only accepts `create:compacting` and square
/// crafting recipes in its built-in press.
pub fn register_press_recipe_type(
    r: &mut dyn Registrar,
    recipe_type: &str,
) -> Result<(), RegisterRecipeTypeError> {
    validate_recipe_type(recipe_type)?;
    crate::glue::processing::recipes::register_addon_basin_type(r, recipe_type, true);
    Ok(())
}

/// The heat level under a basin (`BlazeBurnerBlock.HeatLevel`, `BasinBlockEntity.getHeatLevelOf`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HeatLevel {
    None,
    Smouldering,
    Fading,
    Kindled,
    Seething,
}

fn heat_level_of(heat: Heat) -> HeatLevel {
    match heat {
        Heat::None => HeatLevel::None,
        Heat::Smouldering => HeatLevel::Smouldering,
        Heat::Fading => HeatLevel::Fading,
        Heat::Kindled => HeatLevel::Kindled,
        Heat::Seething => HeatLevel::Seething,
    }
}

/// A basin recipe's heat requirement (`HeatCondition`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum HeatCondition {
    #[default]
    None,
    Heated,
    Superheated,
}

impl HeatCondition {
    /// Whether `heat` satisfies this requirement (`HeatCondition.testBlazeBurner`).
    pub fn met_by(self, heat: HeatLevel) -> bool {
        match self {
            Self::None => true,
            Self::Heated => !matches!(heat, HeatLevel::None | HeatLevel::Smouldering),
            Self::Superheated => heat == HeatLevel::Seething,
        }
    }
}

pub(crate) fn heat_condition_of(req: HeatReq) -> HeatCondition {
    match req {
        HeatReq::None => HeatCondition::None,
        HeatReq::Heated => HeatCondition::Heated,
        HeatReq::Superheated => HeatCondition::Superheated,
    }
}

/// Summary of a loaded basin recipe (`BasinRecipe`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BasinRecipe {
    /// The recipe's resource id (`mymod:compression_molding/plate`).
    pub id: String,
    /// The recipe type id (`mymod:compression_molding`, `create:compacting`, ...).
    pub recipe_type: String,
    /// Processing duration in ticks (`processing_time`, `0` when omitted).
    pub processing_time: i32,
    /// Required heat below the basin (`heat_requirement`).
    pub heat: HeatCondition,
    /// Number of item ingredients (`Recipe.getIngredients().size()`).
    pub item_ingredients: usize,
    /// Number of fluid ingredients (`BasinRecipe.getFluidIngredients().size()`).
    pub fluid_ingredients: usize,
    /// Number of item outputs (`BasinRecipe.getRollableResults().size()`).
    pub item_results: usize,
    /// Number of fluid outputs (`BasinRecipe.getFluidResults().size()`).
    pub fluid_results: usize,
}

pub(crate) fn summary(recipe_type: &str, r: &create_engine::basin::Recipe) -> BasinRecipe {
    BasinRecipe {
        id: r.id.clone(),
        recipe_type: recipe_type.to_owned(),
        processing_time: r.time,
        heat: heat_condition_of(r.heat),
        item_ingredients: r.ingredients.len(),
        fluid_ingredients: r.fluids.len(),
        item_results: r.results.len(),
        fluid_results: r.fluid_results.len(),
    }
}

/// Snapshot of a basin's item slots and fluid tanks (`BasinBlockEntity`), as [`contents`] reads
/// them. Empty slots and empty tanks are left out, so the lists hold only what is there.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct BasinContents {
    /// Non-empty item stacks in the basin's input slots (`0..9`), in slot order.
    pub inputs: Vec<ItemStack>,
    /// Non-empty item stacks in the basin's output slots (`9..18`), in slot order.
    pub outputs: Vec<ItemStack>,
    /// Non-empty fluids in the basin's input tanks, in tank order, components included (a
    /// potion's contents and bottle), as [`CompiledFilter::test_fluid`] takes them.
    ///
    /// [`CompiledFilter::test_fluid`]: crate::api::filter::CompiledFilter::test_fluid
    pub input_fluids: Vec<FluidStack>,
    /// Non-empty fluids in the basin's output tanks, in tank order, components included.
    pub output_fluids: Vec<FluidStack>,
}

/// Snapshot of the item stacks and fluids currently in the basin at `pos`: its input and output
/// slots and tanks.
///
/// Empty slots and tanks are left out. Results waiting in the spout buffers of a basin facing
/// sideways (see [`can_continue`]) are not in the basin and are not in the snapshot. Takes
/// `&dyn ServerHost`, so a predicate registered with [`register_recipe_predicate`] can call it
/// from [`RecipeCheck::host`].
///
/// Server thread only; returns `None` when `pos` is not a loaded basin, no world is open, or
/// called re-entrantly from inside one of Create's own writes.
pub fn contents(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<BasinContents> {
    crate::glue::processing::basin::api_contents(host, level, pos)
}

/// Raw JSON text of a loaded addon basin recipe (`recipe_type`, `recipe_id`), allowing addons to
/// read custom fields outside Create's standard `BasinRecipe` schema.
///
/// Returns `None` before recipes load or when the recipe is not a loaded recipe of the addon
/// basin recipe type `recipe_type` (asking by `create:compacting` for a recipe of an addon press
/// type gives `None`: ask by its own type).
pub fn recipe_json(recipe_type: &str, recipe_id: &str) -> Option<String> {
    crate::glue::processing::recipes::with(|r| {
        r.addon_basin
            .get(recipe_id)
            .filter(|addon| addon.recipe_type == recipe_type)
            .map(|addon| addon.json.clone())
    })
    .flatten()
}

/// Context passed to a per-recipe predicate registered with [`register_recipe_predicate`].
#[non_exhaustive]
pub struct RecipeCheck<'a> {
    /// The server, for reading the world: [`contents`], [`heat_level`] and [`can_continue`]
    /// take it.
    pub host: &'a dyn ServerHost,
    /// The level the basin is in.
    pub level: LevelRef,
    /// The basin's position.
    pub pos: [i32; 3],
    /// The recipe asked about, under its own addon recipe type (the one the predicate was
    /// registered for), even when Create's press found it among `create:compacting`.
    pub recipe: &'a BasinRecipe,
    /// Raw JSON text of the recipe, as [`recipe_json`] gives it.
    pub raw_json: Option<&'a str>,
}

/// Additional per-recipe condition for an addon basin recipe type. Return `false` to reject the
/// recipe for this basin even though its ingredients, heat and outputs fit.
pub type RecipePredicateFn = fn(&RecipeCheck<'_>) -> bool;

static PREDICATES: RwLock<Vec<(String, RecipePredicateFn)>> = RwLock::new(Vec::new());

/// Registers a per-recipe predicate for an addon basin `recipe_type`.
///
/// The predicate belongs to the recipes of `recipe_type` wherever they are found: Create's
/// mechanical press asks it when it looks for a recipe over a basin, when it re-checks the
/// recipe to run again and when it applies the recipe at the bottom of its stroke (for a type
/// registered with [`register_press_recipe_type`]), and [`matching_recipes`], [`recipe_matches`]
/// and [`apply_recipe`] ask it whichever recipe type the recipe is asked for by (its own or
/// `create:compacting`).
///
/// It is asked last, only for a recipe that could otherwise run: once the basin's ingredients,
/// heat and room for the outputs fit (and the basin's filter, where the caller checks it). It is
/// never asked for a recipe whose ingredients are missing. If it panics it is dropped
/// ([`crate::api`]) and the type's recipes no longer run.
///
/// A recipe type has one predicate: a second call for the same `recipe_type` replaces the
/// first. Refuses malformed ids and `create:`/`minecraft:` namespaces.
pub fn register_recipe_predicate(
    recipe_type: &str,
    predicate: RecipePredicateFn,
) -> Result<(), RegisterRecipeTypeError> {
    validate_recipe_type(recipe_type)?;
    let mut list = PREDICATES.write().unwrap_or_else(|e| e.into_inner());
    list.retain(|(id, _)| id != recipe_type);
    list.push((recipe_type.to_owned(), predicate));
    Role::BasinPredicate.registered(recipe_type);
    Ok(())
}

pub(crate) fn predicate_of(recipe_type: &str) -> Option<RecipePredicateFn> {
    PREDICATES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(id, _)| id == recipe_type)
        .map(|(_, f)| *f)
}

/// All loaded recipes of `recipe_type` (`create:basin`, `create:compacting`, `create:mixing`, or
/// a registered addon basin recipe type). Returns `None` before recipes load or for an unknown
/// recipe type.
pub fn recipes(recipe_type: &str) -> Option<Vec<BasinRecipe>> {
    crate::glue::processing::recipes::with_basin_book(recipe_type, |book| {
        book.iter().map(|r| summary(recipe_type, r)).collect()
    })
}

/// Whether `pos` holds a loaded Create basin (`BasinBlock.isBasin`).
///
/// Server thread only; returns `false` when unloaded, no world is open, or called re-entrantly
/// from inside one of Create's callbacks.
pub fn is_basin(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    crate::glue::processing::basin::api_is_basin(host, level, pos)
}

/// Whether the basin at `pos` has nothing waiting in its spout buffers
/// (`BasinBlockEntity.canContinueProcessing`).
///
/// Server thread only; returns `None` when `pos` is not a loaded basin, no world is open, or
/// called re-entrantly from inside one of Create's callbacks.
pub fn can_continue(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<bool> {
    crate::glue::processing::basin::api_can_continue(host, level, pos)
}

/// The heat level supplied by the block under the basin at `pos`
/// (`BasinBlockEntity.getHeatLevelOf`).
///
/// Server thread only; returns `None` when `pos` is not a loaded basin, no world is open, or
/// called re-entrantly from inside one of Create's callbacks.
pub fn heat_level(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<HeatLevel> {
    crate::glue::processing::basin::api_heat_level(host, level, pos).map(heat_level_of)
}

/// Recipes from `recipe_types` that currently match the basin at `pos`
/// (`BasinOperatingBlockEntity.getMatchingRecipes` + `BasinRecipe.match`), sorted stably by
/// descending item-ingredient count.
///
/// Checks the basin's recipe filter, heat, ingredients, and whether outputs can be routed, then
/// asks the recipe's predicate ([`register_recipe_predicate`]) of a recipe that passes. A recipe in more than one requested book appears once, under the first type that lists it.
/// Returns `Some(vec![])` when the basin is empty or no recipe matches; returns `None` when a
/// type is unknown, recipes aren't loaded, `pos` isn't a loaded basin, or called re-entrantly.
pub fn matching_recipes(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    recipe_types: &[&str],
) -> Option<Vec<BasinRecipe>> {
    crate::glue::processing::basin::api_matching_recipes(host, level, pos, recipe_types)
}

/// Whether `recipe_id` of `recipe_type` matches the basin at `pos` (`BasinRecipe.match`): the
/// basin's recipe filter, heat, ingredients and room for the outputs, then the recipe's predicate
/// ([`register_recipe_predicate`]), asked only when the rest fits.
///
/// Server thread only; returns `None` when recipes aren't loaded, the recipe type/id is unknown,
/// `pos` isn't a loaded basin, or called re-entrantly.
pub fn recipe_matches(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    recipe_type: &str,
    recipe_id: &str,
) -> Option<bool> {
    crate::glue::processing::basin::api_recipe_matches(host, level, pos, recipe_type, recipe_id)
}

/// Applies `recipe_id` of `recipe_type` to the basin at `pos` (`BasinRecipe.apply` and
/// `BasinBlockEntity.notifyChangeOfContents`).
///
/// Consumes ingredients, produces and routes item/fluid outputs (into output slots/tanks or the
/// spout buffers when facing sideways), syncs basin updates to clients, and notifies operators on
/// success. Check [`recipe_matches`] first when honoring the basin's recipe filter. The recipe's
/// predicate ([`register_recipe_predicate`]) is asked once its ingredients, heat and outputs fit
/// (not the filter); when it refuses, nothing changes and this returns `Some(false)`.
///
/// Server thread only; returns `Some(true)` on success, `Some(false)` if the recipe failed to
/// apply, or `None` when recipes aren't loaded, the recipe type/id is unknown, `pos` isn't a
/// loaded basin, or called re-entrantly.
pub fn apply_recipe(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    recipe_type: &str,
    recipe_id: &str,
) -> Option<bool> {
    crate::glue::processing::basin::api_apply_recipe(host, level, pos, recipe_type, recipe_id)
}

/// `PressingBehaviour.CYCLE`: game ticks in one mechanical press cycle. The press processes at
/// the head's lowest point, half way through (`PRESS_CYCLE / 2`, `120`).
pub const PRESS_CYCLE: i32 = create_engine::press::CYCLE;

/// What a mechanical press cycle works on (`PressingBehaviour.Mode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum PressMode {
    /// The ground under the press (`Mode.WORLD`, one block deep).
    #[default]
    World,
    /// A belt or depot under the press (`Mode.BELT`, 19/16 blocks deep).
    Belt,
    /// A basin under the press (`Mode.BASIN`, 22/16 blocks deep).
    Basin,
}

/// A mechanical press's cycle as [`press_state`] reads it (`MechanicalPressBlockEntity` and its
/// `PressingBehaviour`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct PressState {
    /// `PressingBehaviour.running`: a cycle is under way.
    pub running: bool,
    /// `PressingBehaviour.runningTicks`: progress through the cycle in ticks, `0` at the top. At
    /// [`PRESS_CYCLE`]` / 2` (`120`) the head is at its lowest. A cycle that has ended rests a
    /// little above [`PRESS_CYCLE`], by up to one step of `tick_speed`.
    pub ticks: i32,
    /// `PressingBehaviour.mode`: what the cycle works on.
    pub mode: PressMode,
    /// `PressingBehaviour.finished`: the last cycle reached its end. Here a new cycle clears it;
    /// in Java it stays set.
    pub finished: bool,
    /// `MechanicalPressBlockEntity.getKineticSpeed()`: signed RPM, `0.0` when stopped,
    /// overstressed or the game's tick rate is frozen.
    pub speed: f32,
    /// `PressingBehaviour.getRunningTickSpeed()`: cycle ticks per game tick at `speed`, `0`
    /// when stopped.
    pub tick_speed: i32,
}

/// The state of the mechanical press at `pos` (`MechanicalPressBlockEntity`).
///
/// Server thread only; returns `None` when `pos` is not a loaded mechanical press, the world
/// isn't open, or called re-entrantly from inside one of Create's callbacks.
pub fn press_state(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<PressState> {
    crate::glue::processing::basin::api_press_state(host, level, pos)
}

/// Starts a 240-tick basin cycle on the mechanical press at `pos` (`PressingBehaviour.start`
/// with `Mode.BASIN`), as a basin-like block such as Ratatouille's Squeeze Basin does over its
/// own block: the head goes down over the block two blocks below the press, which need not be a
/// Create basin, and the press's own turns move it. Starting a press already running restarts
/// its cycle from `0` and leaves its basin recipe (`currentRecipe`) as it was; over a block
/// that is not a `create:basin` the press applies no Create basin recipe, and it stops by itself
/// at the end of the cycle.
///
/// Call it from the addon block's own tick, with the press's position (two blocks above the
/// block), after [`press_state`] reports a speed above zero and while it is not running. At the
/// bottom (`ticks == PRESS_CYCLE / 2`) do the block's processing, and call
/// [`clear_press_basin`] when the block empties or is removed.
///
/// As in Java this does not mark the chunk as changed: the cycle is saved with whatever else
/// changes there, such as the addon block's own contents.
///
/// Server thread only; returns `false` when `pos` is not a loaded mechanical press, the world
/// isn't open, or called re-entrantly from inside one of Create's callbacks.
pub fn start_press_basin(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    crate::glue::processing::basin::api_start_press_basin(host, level, pos)
}

/// Clears the basin link of the mechanical press at `pos`
/// (`BasinOperatingBlockEntity.basinRemoved = true`, as `SqueezeBasinBlockEntity.onEmptied`
/// sets it): at the press's next turn it stops its cycle, resets its ticks to `0`, tells its
/// clients and ends that turn.
///
/// Call it with the press's position (two blocks above the block) when an addon basin-like
/// block under the press empties or is removed. As in Java, the press changes at its next turn,
/// not during this call, and a cycle started in between is stopped with it.
///
/// `block_changed` has no [`ServerHost`]: remember the position there and call this from
/// `level_tick_post`, as `docs/addon-basin-press.md` shows.
///
/// Server thread only; returns `false` when `pos` is not a loaded mechanical press, the world
/// isn't open, or called re-entrantly from inside one of Create's callbacks.
pub fn clear_press_basin(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    crate::glue::processing::basin::api_clear_press_basin(host, level, pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_type_validation_rejects_bad_and_reserved_ids() {
        for bad in ["molding", ":molding", "mymod:", "MyMod:molding", "a b:c"] {
            assert_eq!(
                validate_recipe_type(bad),
                Err(RegisterRecipeTypeError::InvalidId {
                    recipe_type: bad.into(),
                }),
                "{bad}"
            );
        }
        for reserved in ["create:compacting", "minecraft:crafting"] {
            assert_eq!(
                validate_recipe_type(reserved),
                Err(RegisterRecipeTypeError::ReservedNamespace {
                    recipe_type: reserved.into(),
                }),
                "{reserved}"
            );
        }
        assert_eq!(validate_recipe_type("apitest:fermenting"), Ok(()));
    }

    #[test]
    fn heat_condition_matches_expected_heat_levels() {
        for heat in [
            HeatLevel::None,
            HeatLevel::Smouldering,
            HeatLevel::Fading,
            HeatLevel::Kindled,
            HeatLevel::Seething,
        ] {
            assert!(HeatCondition::None.met_by(heat));
        }
        assert!(!HeatCondition::Heated.met_by(HeatLevel::None));
        assert!(!HeatCondition::Heated.met_by(HeatLevel::Smouldering));
        assert!(HeatCondition::Heated.met_by(HeatLevel::Fading));
        assert!(HeatCondition::Heated.met_by(HeatLevel::Kindled));
        assert!(HeatCondition::Heated.met_by(HeatLevel::Seething));

        assert!(!HeatCondition::Superheated.met_by(HeatLevel::Kindled));
        assert!(HeatCondition::Superheated.met_by(HeatLevel::Seething));
    }
}
