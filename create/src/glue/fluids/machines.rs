//! Spouts and item drains, and the `create:filling` / `create:emptying` recipes they run (read
//! with processing's recipes, from the same store). A sequenced assembly's filling
//! step comes first (`SequencedAssemblyRecipe.getRecipe`): the assemblies and the progress on a
//! stack are processing's.

use super::super::processing::{self, recipe_forms, recipes, stacks};
use super::super::redstone::analog_touched;
use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::{item_tanks, saved};
use crate::api::spouting::{ItemFill, ItemFillResult};
use crate::glue::faces;
use crate::glue::logistics::names;
use crate::glue::names::Named as _;
use crate::platform::{Compound, HostTransaction, ItemStack, ServerHost, Tag};
use create_engine::spout::{self, Filling};
use create_engine::{belt, sequenced};

/// `count` of `item`; a potion named with its contents (`tank::potion_item`, as a filled water
/// bottle, `spout::WATER_BOTTLE`) holds them (`PotionContents` of its potion), and a stack a
/// belt named with its components (a package carried across a drain) keeps them.
pub(super) fn stack_of(host: &dyn ServerHost, item: &str, count: u32) -> Option<ItemStack> {
    crate::glue::logistics::items::stack_of(host, item, count)
}

/// The item a stack is to spouts, drains and tanks: its id, and a potion with its whole
/// contents (`tank::potion_item`; its other components, a name or enchantments, aside, as
/// `PotionFluidHandler.getFluidFromPotionItem` reads only the contents).
pub(super) fn item_name(host: &dyn crate::platform::Host, stack: &ItemStack) -> String {
    crate::glue::logistics::items::potion_name(host, stack)
        .unwrap_or_else(|| stack.item().name(host))
}

/// A sequenced assembly's filling step for `item` at `progress`: the assembly, the step's
/// fluid and amount.
///
/// It is the first whose fluid the spout's `tank` holds enough of (`FillingBySpout`'s
/// `matchItemAndFluid`): with none the spout's own filling recipes are asked, as for an item in no
/// assembly. An empty spout holds the item for any (`canItemBeFilled`), so the first stands there.
///
/// An item none of those fills waits for the rest of a step's fluid, as it does for a filling
/// recipe's: Create asks for the amount here alone, and lets the item run past unfilled.
///
/// `asked` is the item as the filling recipes look it up (`recipe_forms::asked`).
fn sequenced_filling(
    item: &str,
    asked: &str,
    progress: Option<&sequenced::Progress>,
    tank: Option<(create_engine::tank::Fluid, u32)>,
) -> Option<(sequenced::Assembly, create_engine::tank::Ingredient, u32)> {
    use create_engine::tank::Ingredient;
    let takes = |step: &sequenced::Step, waits: bool| {
        let fluid = step
            .fluid
            .as_ref()
            .and_then(|(f, amount)| Some((Ingredient::of_key(f)?, *amount)));
        fluid.is_some_and(|(fluid, amount)| {
            tank.is_none_or(|(held, available)| fluid.test(held) && (waits || amount <= available))
        })
    };
    recipes::with(|r| {
        let find = |waits| {
            sequenced::step_for(&r.sequenced, item, progress, "create:filling", |s| {
                takes(s, waits)
            })
        };
        let own = || tank.is_some_and(|(f, _)| spout::filling(asked, f, &r.filling).is_some());
        let (a, step) = find(false).or_else(|| if own() { None } else { find(true) })?;
        let (fluid, amount) = step.fluid.as_ref()?;
        Some((a.clone(), Ingredient::of_key(fluid)?, *amount))
    })
    .flatten()
}

/// The step as the one filling recipe the spout may run: `item` with the step's fluid becomes
/// the assembly's transitional item.
fn step_filling(
    item: &str,
    a: &sequenced::Assembly,
    fluid: create_engine::tank::Ingredient,
    amount: u32,
) -> [Filling; 1] {
    [Filling {
        item: item.to_string(),
        fluid,
        amount,
        result: Some(create_engine::processing::Output::one(&*a.transitional)),
    }]
}

/// Spouts holding fluid (`SpoutBlockEntity.whenItemHeld` on the depot two below, `tick`): the
/// held item is filled after the 20-tick cycle (at its 5th-last tick); a sequenced assembly's
/// filling step first, when the spout holds what that step takes, the step done as processing does
/// it on a depot.
pub(crate) fn spout_on_depot(lv: &mut ServerLevel<'_>, depot: [i32; 3]) {
    let dim = lv.dim;
    let pos = [depot[0], depot[1] + 2, depot[2]];
    let Some(mut s) = with_world(|w| w.dims[dim].spouts.get(&pos).copied()).flatten() else {
        return;
    };
    let Some(mut held_state) =
        with_world(|w| w.dims[dim].depots.get(&depot).copied().flatten()).flatten()
    else {
        return;
    };
    // The depot asked `isBlocked` before (`depot::process_held`).
    if !recipes::ready() {
        return;
    }
    let before = s;
    let was_locked = held_state.locked;
    let entity = lv.host.block_entity(lv.level, depot);
    // The depot's held stack (slot 0).
    let held_stack = entity.and_then(|e| e.item_slot(&*lv.host, 0).ok().flatten());
    let asked = held_stack
        .as_ref()
        .map(|stack| recipe_forms::asked_of(&*lv.host, stack));
    let sequenced = held_stack.as_ref().and_then(|stack| {
        let progress = stacks::sequenced_progress(stack);
        let item = stacks::id(&*lv.host, stack);
        let (a, fluid, amount) =
            sequenced_filling(&item, asked.as_deref()?, progress.as_ref(), s.fluid)?;
        Some((a, progress, fluid, amount))
    });
    let mut filled = recipes::with(|r| {
        let item = held_stack
            .as_ref()
            .map(|stack| stack.item().name(&*lv.host));
        match &sequenced {
            Some((a, _, fluid, amount)) => {
                let step = step_filling(item.as_deref()?, a, *fluid, *amount);
                item.map(|item| {
                    spout::on_depot(&mut s, &mut held_state, &item, &step, || lv.random_float())
                })
            }
            None => asked.as_deref().map(|item| {
                spout::on_depot(&mut s, &mut held_state, item, &r.filling, || {
                    lv.random_float()
                })
            }),
        }
    })
    .flatten();
    if matches!(filled, Some(spout::OnBelt::Pass))
        && (held_empty(lv, pos, &s, || held_stack.clone())
            || (s.fluid.is_none()
                && held_stack
                    .as_ref()
                    .is_some_and(|h| item_tanks::has_room(lv.host, h))))
    {
        let held = spout::OnBelt::Hold;
        spout::apply_to_depot(&mut held_state, &held);
        filled = Some(held);
    }
    let mut dynamic_output: Option<ItemStack> = None;
    if matches!(filled, Some(spout::OnBelt::Pass))
        && let Some(stack) = held_stack.as_ref()
        && let Some(next) = addon_item_fill(lv, pos, &mut s, stack, was_locked)
            .or_else(|| own_tank_fill(lv, &mut s, stack, was_locked))
    {
        let result = next.on_belt();
        if let AddonFill::Fill(made) = next {
            dynamic_output = made.map(|(_, output)| output);
        }
        spout::apply_to_depot(&mut held_state, &result);
        filled = Some(result);
    }
    let locked = held_state.locked;
    let made = match &filled {
        Some(spout::OnBelt::Fill(out)) => Some(out.clone()),
        _ => None,
    };
    let spouted = made.clone().filter(|_| held_stack.is_some());
    let done = match (made, &sequenced, held_stack, entity) {
        (Some(_), Some((a, progress, _, _)), Some(held), _) => {
            let state = with_world(|w| w.dims[dim].depots.get(&depot).copied().flatten()).flatten();
            let next = state.and_then(|mut state| {
                state.fan.clear();
                let count = held.count().min(255) as u8;
                processing::sequenced_step_on_depot(lv, depot, count, state, a, progress.as_ref())
            });
            if let Some(next) = next {
                with_world(|w| {
                    if let Some(h) = w.dims[dim].depots.get_mut(&depot) {
                        *h = Some(next);
                    }
                });
            }
            next.is_some()
        }
        (Some(out), None, Some(held), Some(entity)) => {
            // A result this game can't make is refused: only one that isn't there uses one up.
            let out_stack = match (dynamic_output, &out) {
                (None, Some((item, n))) => stack_of(&*lv.host, item, 1).map(|s| Some((s, *n))),
                (dynamic, _) => Some(dynamic.map(|s| {
                    let n = s.count().min(255) as u8;
                    (s, n)
                })),
            };
            let emptied = out.is_none() && held.count() == 1;
            let filled = out_stack.and_then(|out| fill_held(lv.host, entity, &held, out));
            // `applyToAllItems`: what the outputs can't take is dropped on the depot.
            for over in filled.iter().flatten() {
                let c = depot.map(f64::from);
                let _ = lv.level.spawn_item(
                    &mut *lv.host,
                    c[0] + 0.5,
                    c[1] + 1.0,
                    c[2] + 0.5,
                    over.clone(),
                    10,
                );
            }
            // `applyToAllItems`: the held output back at the centre (`spout::on_depot`).
            if filled.is_some() {
                with_world(|w| {
                    if emptied {
                        w.depot_put(dim, depot, None);
                    } else if let Some(h) = w.dims[dim].depots.get_mut(&depot) {
                        *h = Some(held_state);
                    }
                    w.depot_changed(dim, depot);
                });
            }
            filled.is_some()
        }
        _ => false,
    };
    if let Some(out) = spouted {
        if done {
            crate::glue::advancements::spouted(lv, pos, made_item(&out));
            tell_splash(lv, pos, before.fluid.map(|f| f.0));
        } else {
            // The depot refused what the fill makes: the fluid stays in the spout.
            s.fluid = before.fluid;
        }
    }
    with_world(|w| {
        if let Some(Some(h)) = w.dims[dim].depots.get_mut(&depot) {
            h.locked = locked;
        }
        if locked != was_locked {
            w.depot_changed(dim, depot);
        }
    });
    // `SpoutBlockEntity.whenItemHeld`: `SPOUTING` as a fill starts.
    if before.processing == -1 && s.processing != -1 {
        let roll = lv.random_float();
        super::super::processing::play_sounds(
            lv,
            pos,
            crate::platform::SoundSource::Blocks,
            spout::sound(roll),
        );
    }
    put_spout(dim, pos, s, before);
}

/// The item a fill made, for the spout's advancements: nothing when it made none.
fn made_item(made: &Option<(String, u8)>) -> &str {
    made.as_ref().map_or("", |(item, _)| item)
}

/// `SpoutBlockEntity`'s `sendSplash`: the clients of the spout at `pos` see it splash `fluid`
/// over what it filled.
pub(super) fn tell_splash(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    fluid: Option<create_engine::tank::Fluid>,
) {
    use create_engine::machine_fx::{CHANNEL, Told, encode};
    let Some(fluid) = fluid else {
        return;
    };
    let players = lv.watchers(pos);
    let m = encode(&Told::Splash {
        pos,
        fluid: names::shown_fluid(&fluid.key()).into_owned(),
    });
    crate::glue::net::send_to_players(lv.host, &players, CHANNEL, &m);
}

/// The spout at `pos` is `s` again after its belt or depot callback (it was `before`): a fill
/// started or done is saved (`notifyUpdate`), a tank that changed is read by comparators.
fn put_spout(dim: usize, pos: [i32; 3], s: spout::Spout, before: spout::Spout) {
    with_world(|w| {
        w.dims[dim].spouts.insert(pos, s);
        if s != before {
            w.mark_unsaved(dim, pos);
        }
    });
    if s.fluid != before.fluid {
        analog_touched(dim, pos);
    }
}

/// The spout's belt callbacks (`SpoutBlockEntity`'s `BeltProcessingBehaviour`) for a stack on
/// the belt segment two under the spout `above`: None without a spout there; held while it can
/// be filled, one of it filled at the cycle's end (a sequenced assembly's filling step first,
/// when the spout holds what it takes).
pub(super) fn spout_on_belt(
    lv: &mut ServerLevel<'_>,
    above: [i32; 3],
    item: &mut belt::Item,
    locked: bool,
) -> Option<belt::Process> {
    use belt::Process;
    use spout::OnBelt;
    let dim = lv.dim;
    let mut s = with_world(|w| w.dims[dim].spouts.get(&above).copied()).flatten()?;
    if !recipes::ready() {
        return Some(Process::Pass);
    }
    let id = crate::glue::logistics::items::base(&item.item).to_owned();
    let asked = recipe_forms::asked(&*lv.host, &id, || stacks::stack(&*lv.host, &item.item, 1));
    let sequenced = sequenced_filling(&id, &asked, item.progress.as_ref(), s.fluid);
    let before = s;
    let mut result = recipes::with(|r| match &sequenced {
        Some((a, fluid, amount)) => {
            let step = step_filling(&id, a, *fluid, *amount);
            spout::on_belt(&mut s, &id, &step, locked, || lv.random_float())
        }
        None => spout::on_belt(&mut s, &asked, &r.filling, locked, || lv.random_float()),
    })?;
    if result == OnBelt::Pass
        && held_empty(lv, above, &s, || {
            crate::glue::logistics::belt_stack(lv, item)
        })
    {
        result = OnBelt::Hold;
    }
    // The stack is built only when an addon or the item itself can be asked about it.
    if result == OnBelt::Pass
        && (super::spouting::has_item_fillers() || item_tanks::has_handler(&id))
        && let Some(stack) = crate::glue::logistics::belt_stack(lv, item)
    {
        if s.fluid.is_none() {
            if item_tanks::has_room(lv.host, &stack) {
                result = OnBelt::Hold;
            }
        } else if let Some(next) = addon_item_fill(lv, above, &mut s, &stack, locked)
            .or_else(|| own_tank_fill(lv, &mut s, &stack, locked))
        {
            result = next.on_belt();
        }
    }
    // `SpoutBlockEntity.whenItemHeld`: `SPOUTING` as a fill starts.
    if before.processing == -1 && s.processing != -1 {
        let roll = lv.random_float();
        processing::play_sounds(
            lv,
            above,
            crate::platform::SoundSource::Blocks,
            spout::sound(roll),
        );
    }
    put_spout(dim, above, s, before);
    Some(match result {
        OnBelt::Pass => Process::Pass,
        OnBelt::Hold => Process::Hold,
        OnBelt::Fill(out) => {
            crate::glue::advancements::spouted(lv, above, made_item(&out));
            tell_splash(lv, above, before.fluid.map(|f| f.0));
            if out.is_none() && sequenced.is_none() {
                // `whenItemHeld` hands on nothing: one is used up, the rest held where it is.
                if item.count <= 1 {
                    return Some(Process::Remove);
                }
                item.count -= 1;
                return Some(Process::Hold);
            }
            item.fan.clear();
            let outputs = match &sequenced {
                Some((a, _, _)) => {
                    let at = [above[0], above[1] - 2, above[2]];
                    processing::sequenced_on_belt(lv, at, item, a)
                }
                None => out
                    .map(|(made, count)| {
                        let mut o = item.processing_copy();
                        o.item = made.into();
                        o.count = count;
                        o.progress = None;
                        o
                    })
                    .into_iter()
                    .collect(),
            };
            let held = item.left_after_one();
            Process::Convert {
                held: held.into_iter().collect(),
                outputs,
            }
        }
    })
}

/// What a registered dynamic item-filling callback (`create::api::spouting::register_item_filling`)
/// answered for an item after Create's own filling passed, or the item's own fluid handler.
enum AddonFill {
    Hold,
    /// One is filled: its key and stack. None when that uses it up.
    Fill(Option<(String, ItemStack)>),
}

impl AddonFill {
    fn on_belt(&self) -> spout::OnBelt {
        match self {
            AddonFill::Hold => spout::OnBelt::Hold,
            AddonFill::Fill(made) => spout::OnBelt::Fill(
                (made.as_ref()).map(|(key, output)| (key.clone(), output.count().min(255) as u8)),
            ),
        }
    }
}

/// `GenericItemFilling` of an item with a fluid handler of its own, asked last: how much of the
/// spout's fluid one takes, and at the commit tick one filled with it.
fn own_tank_fill(
    lv: &mut ServerLevel<'_>,
    s: &mut spout::Spout,
    stack: &ItemStack,
    locked: bool,
) -> Option<AddonFill> {
    let (fluid, available) = s.fluid?;
    let need = item_tanks::takes(lv.host, stack, fluid, available)?;
    if spout::addon_step(s, need, locked) == spout::AddonStep::Hold {
        return Some(AddonFill::Hold);
    }
    let made = item_tanks::fill(lv.host, stack, fluid, need)?;
    if !spout::drain_addon_fill(s, need) {
        return Some(AddonFill::Hold);
    }
    Some(AddonFill::Fill(made.map(|made| {
        (
            crate::glue::logistics::items::key_of(&*lv.host, &made),
            made,
        )
    })))
}

/// A dynamic item-filling callback's answer as Create takes it: it drains something and makes
/// one item, not air. Whether the tank holds `drain` is the spout's to weigh: it holds the item
/// until it does ([`spout::addon_step`], [`spout::drain_addon_fill`]).
fn well_formed(host: &dyn crate::platform::Host, result: &ItemFillResult) -> bool {
    result.drain > 0
        && result.output.count() == 1
        && crate::glue::logistics::items::id_of(host, &result.output) != "minecraft:air"
}

/// `SpoutBlockEntity` with an empty tank: it holds an item that can be filled
/// (`FillingBySpout.canItemBeFilled`) until it has fluid. For an item Create's own filling
/// passed, asks the addons' `create::api::spouting::register_fillable_item`.
fn held_empty(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    s: &spout::Spout,
    stack: impl FnOnce() -> Option<ItemStack>,
) -> bool {
    s.fluid.is_none_or(|(_, available)| available == 0)
        && super::spouting::has_fillable()
        && stack().is_some_and(|stack| super::spouting::fillable(lv, pos, &stack))
}

/// Asks the registered dynamic item-filling callbacks about `stack` under the spout `s` when
/// Create's own filling passed it (`OnBelt::Pass`), as `SpoutBlockEntity` asks
/// `GenericItemFilling`: the first callback in registration order with a well-formed
/// `simulate = true` answer decides. The item is held as it arrives, while a cycle runs and
/// while the tank holds less than that answer drains; locked under an idle spout it starts the
/// cycle; at the commit tick that callback is asked again with `simulate = false`, and its answer
/// drains the spout and gives the replacement stack. None (the item passes) when no callback
/// answers, the spout is empty, or the commit answers None or an ill-formed result: a depot's item
/// is then asked about again and starts the next cycle.
///
/// Every call goes through [`Role::SpoutItem`]: a callback that panics counts as None, and its
/// registration is dropped.
fn addon_item_fill(
    lv: &ServerLevel<'_>,
    spout_pos: [i32; 3],
    s: &mut spout::Spout,
    stack: &ItemStack,
    locked: bool,
) -> Option<AddonFill> {
    use crate::glue::addon_calls::Role;
    if !super::spouting::has_item_fillers() {
        return None;
    }
    // The callbacks are asked with the spout's fluid: an empty spout has none to ask about.
    let (fluid, available) = s.fluid.filter(|&(_, available)| available > 0)?;
    let query = ItemFill {
        host: lv.host,
        level: lv.level,
        spout: spout_pos,
        stack,
        fluid: fluid.id(),
        fluid_key: fluid.key(),
        available,
    };
    let ask = |id: &str, callback: crate::api::spouting::ItemFillFn, simulate: bool| {
        Role::SpoutItem
            .call(id, "fill_item", || callback(&query, simulate))
            .flatten()
            .filter(|result| well_formed(&*lv.host, result))
    };
    let (id, callback, need) =
        super::spouting::item_fillers()
            .into_iter()
            .find_map(|(id, callback)| {
                let need = ask(&id, callback, true)?.drain;
                Some((id, callback, need))
            })?;
    match spout::addon_step(s, need, locked) {
        spout::AddonStep::Hold => Some(AddonFill::Hold),
        spout::AddonStep::Commit => {
            let result = ask(&id, callback, false)?;
            if !spout::drain_addon_fill(s, result.drain) {
                // More than the tank holds: held until there is enough.
                return Some(AddonFill::Hold);
            }
            let key = crate::glue::logistics::items::key_of(&*lv.host, &result.output);
            Some(AddonFill::Fill(Some((key, result.output))))
        }
    }
}

/// `convertToAndLeaveHeld`: one of the `held` stack becomes `filled` (a stack and how many of it;
/// None: it is used up); the rest stays held, the filled ones go to the outputs as the depot
/// stacks them (`insertItemStacked`). What the outputs had no room for, for the caller to drop.
/// None, and nothing done, when the depot refused it.
fn fill_held(
    host: &mut dyn ServerHost,
    entity: crate::platform::BlockEntityRef,
    held: &ItemStack,
    filled: Option<(ItemStack, u8)>,
) -> Option<Vec<ItemStack>> {
    use crate::glue::logistics::items;
    let max = filled
        .as_ref()
        .map_or(64, |(stack, _)| items::max_stack(&*host, stack));
    let filling = host.transaction(|host, tx| {
        let mut over = Vec::new();
        if held.count() <= 1 {
            let mut made = filled.map_or(Vec::new(), |(stack, n)| pieces(&stack, n.into(), max));
            let first = (!made.is_empty()).then(|| made.remove(0));
            stacks::write_slot(host, tx, entity, 0, first)?;
            return Ok(made);
        }
        stacks::write_slot(
            host,
            tx,
            entity,
            0,
            items::with_count(held, held.count() - 1),
        )?;
        let Some((stack, n)) = filled else {
            return Ok(over);
        };
        let outputs: Vec<u32> = create_engine::depot::OUTPUTS.map(|i| i as u32).collect();
        // An item this game doesn't know takes its slot up.
        let view: Vec<Option<(bool, u32)>> = outputs
            .iter()
            .map(|&i| match entity.item_slot(&*host, i) {
                Ok(there) => there.map(|s| (s.is_stackable_with(&stack), s.count())),
                Err(_) => Some((false, 0)),
            })
            .collect();
        let mut left = u32::from(n);
        for (i, put) in create_engine::vault::insert_stacked(&view, left, max) {
            let already = view[i].map_or(0, |(_, count)| count);
            let grown = items::with_count(&stack, already + put).ok_or(())?;
            stacks::write_slot(host, tx, entity, outputs[i], Some(grown))?;
            left -= put;
        }
        over.extend(pieces(&stack, left, max));
        Ok::<_, ()>(over)
    });
    filling.ok()
}

/// `count` of `stack` in stacks of at most `max`.
fn pieces(stack: &ItemStack, count: u32, max: u32) -> Vec<ItemStack> {
    let mut left = count;
    let mut out = Vec::new();
    while left > 0 {
        let n = left.min(max.max(1));
        left -= n;
        out.extend(crate::glue::logistics::items::with_count(stack, n));
    }
    out
}

/// What emptying one of `item`, as a drain names its stack, gives, for the engine to look up;
/// `execute` when it is emptied now.
fn held_emptying(
    lv: &mut ServerLevel<'_>,
    item: &str,
    execute: bool,
) -> Vec<(String, create_engine::drain::Emptying)> {
    let known = super::clicks::emptying(item).or_else(|| {
        if !item_tanks::has_handler(create_engine::arm::item_id(item)) {
            return None;
        }
        let stack = stack_of(&*lv.host, item, 1)?;
        item_tanks::empty(lv.host, &stack, execute)
    });
    known.map(|e| (item.to_owned(), e)).into_iter().collect()
}

/// Item drains holding a stack (`ItemDrainBlockEntity.tick`): it moves across, is emptied in
/// the middle, and at the far side is handed on to a belt, depot or drain there
/// (`DirectBeltInputBehaviour`), or thrown off when nothing solid is in its way; else it waits.
pub(crate) fn tick_drain(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    use create_engine::drain::Tick;
    let dim = lv.dim;
    let asks = with_world(|w| {
        let (item, empties) = w.dims[dim].drains.get(&pos)?.asks()?;
        Some((item.to_owned(), empties))
    });
    let emptying = asks.flatten().map_or_else(Vec::new, |(item, empties)| {
        held_emptying(lv, &item, empties)
    });
    let Some(t) = with_world(|w| {
        let d = w.dims[dim].drains.get_mut(&pos)?;
        let t = create_engine::drain::tick(d, &emptying, || lv.random_float());
        if t == Tick::Emptied {
            w.dims[dim].analog_checks.push(pos);
            w.mark_unsaved(dim, pos);
        }
        Some(t)
    })
    .flatten() else {
        return;
    };
    if t == Tick::Emptied {
        crate::glue::advancements::award_placer(lv, pos, "drain");
    }
    let Tick::Out(side) = t else {
        return;
    };
    let Some(held) =
        with_world(|w| w.dims[dim].drains.get(&pos).and_then(|d| d.held.clone())).flatten()
    else {
        return;
    };
    // `tryExportingToBeltFunnel`: a pulling belt funnel on top facing against the item's way
    // takes it first; one that takes none of it holds it.
    if let Some(stack) = stack_of(&*lv.host, &held.item, u32::from(held.count))
        && let Some(left) = crate::glue::logistics::export_up(lv, pos, side.opposite(), &stack)
    {
        let left = left.min(u32::from(held.count)) as u8;
        if left != held.count {
            with_world(|w| {
                if let Some(d) = w.dims[dim].drains.get_mut(&pos) {
                    match d.held.as_mut() {
                        Some(h) if left > 0 => h.count = left,
                        _ => d.held = None,
                    }
                }
                w.mark_unsaved(dim, pos);
            });
        }
        return;
    }
    let next = super::offset(pos, side);
    let left = match insert_into_drain(lv, next, side, &held.item, held.count) {
        Some(left) => {
            if left == 0 {
                crate::glue::advancements::award_placer(lv, pos, "chained_drain");
            }
            Some(left)
        }
        None => {
            // `canInsertFromSide`: where it takes none, the stack waits.
            if !crate::glue::logistics::direct_input_accepts(lv, next, side) {
                return;
            }
            let item = create_engine::belt::Item::new(&held.item, held.count, 0, false);
            crate::glue::logistics::insert_into_from(lv, next, side, &item, false)
        }
    };
    let left = match left {
        Some(left) => left,
        // No input there: thrown off over an open side, else it waits.
        None if !faces::solid_side(lv.level, &*lv.host, next, side.opposite()) => {
            if let Some(stack) = stack_of(&*lv.host, &held.item, u32::from(held.count)) {
                let o = side.offset().map(f64::from);
                let at = [
                    f64::from(pos[0]) + 0.5 + o[0] * 0.75,
                    f64::from(pos[1]) + 0.5 + o[1] * 0.75 + 6.0 / 16.0,
                    f64::from(pos[2]) + 0.5 + o[2] * 0.75,
                ];
                let motion = [o[0] / 8.0, o[1] / 8.0 + 1.0 / 8.0, o[2] / 8.0];
                lv.drop_stack(at, motion, stack, 10);
            }
            0
        }
        None => return,
    };
    if left != held.count {
        with_world(|w| {
            if let Some(d) = w.dims[dim].drains.get_mut(&pos) {
                match d.held.as_mut() {
                    Some(h) if left > 0 => h.count = left,
                    _ => d.held = None,
                }
            }
            w.mark_unsaved(dim, pos);
        });
    }
}

/// What lay on drains that went drops where they were (`ItemDrainBlock.onRemove`).
pub(crate) fn drop_drained(lv: &mut ServerLevel<'_>) -> bool {
    let dim = lv.dim;
    let drops = with_world(|w| std::mem::take(&mut w.dims[dim].drain_drops)).unwrap_or_default();
    let any = !drops.is_empty();
    for (pos, item, count) in drops {
        let at = pos.map(|v| f64::from(v) + 0.5);
        crate::glue::logistics::items::drop_item(lv, at, [0.0; 3], &item, u32::from(count), 10);
    }
    any
}

/// What emptying one of a stack of `count` coming in gives: a drain takes such a stack one by one.
pub(crate) fn taken_singly(
    lv: &mut ServerLevel<'_>,
    item: &str,
    count: u8,
) -> Vec<(String, create_engine::drain::Emptying)> {
    if count > 1 {
        held_emptying(lv, item, false)
    } else {
        Vec::new()
    }
}

/// `insert_into_drain`, or (`simulate`) what it would leave without taking any.
pub(crate) fn insert_into_drain_sim(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    side: create_engine::kinetics::Dir,
    item: &str,
    count: u8,
    simulate: bool,
) -> Option<u8> {
    if !simulate {
        return insert_into_drain(lv, pos, side, item, count);
    }
    let dim = lv.dim;
    let emptying = taken_singly(lv, item, count);
    let mut d = with_world(|w| w.dims[dim].drains.get(&pos).cloned()).flatten()?;
    let took = create_engine::drain::insert(&mut d, item, count, side, &emptying);
    Some(count - took)
}

/// `count` of `item` coming into the drain at `pos` travelling toward `side`
/// (`tryInsertingFromSide`): how many are left over. None when no drain is there.
pub(crate) fn insert_into_drain(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    side: create_engine::kinetics::Dir,
    item: &str,
    count: u8,
) -> Option<u8> {
    let dim = lv.dim;
    let emptying = taken_singly(lv, item, count);
    with_world(|w| {
        let d = w.dims[dim].drains.get_mut(&pos)?;
        let took = create_engine::drain::insert(d, item, count, side, &emptying);
        if took > 0 {
            w.mark_unsaved(dim, pos);
        }
        Some(count - took)
    })
    .flatten()
}

/// `ItemDrainBlock.updateEntityAfterFallOn`: a stack landing on a drain goes in travelling the
/// way the item moved, north for one that fell straight (`Direction.getNearest` of no motion,
/// which is what the landing event gives); what it can't take stays an item.
pub(super) fn drain_landed(lv: &mut ServerLevel<'_>, pos: [i32; 3], stack: &mut Option<ItemStack>) {
    let Some(s) = stack.as_ref() else {
        return;
    };
    // Any stack, named with its components as the belts name it (a potion with its contents).
    let id = crate::glue::logistics::items::key_of(&*lv.host, s);
    let side = create_engine::kinetics::Dir::North;
    let count = s.count().min(64) as u8;
    let Some(left) = insert_into_drain(lv, pos, side, &id, count) else {
        return;
    };
    if left != count {
        *stack = s.clone().shrink(u32::from(count - left));
    }
}

/// `ItemDrainBlock.useItemOn` with nothing to empty: the drain's held stack goes back to the
/// player (`placeItemBackInInventory`).
pub(super) fn give_back_drained(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: crate::platform::PlayerRef,
) {
    let dim = lv.dim;
    let Some(held) =
        with_world(|w| w.dims[dim].drains.get_mut(&pos).and_then(|d| d.held.take())).flatten()
    else {
        return;
    };
    with_world(|w| w.mark_unsaved(dim, pos));
    if let Some(stack) = stack_of(&*lv.host, &held.item, u32::from(held.count)) {
        super::super::items::give_back(lv.host, player, stack);
    }
}

/// Spouts' and drains' tanks and drains' stacks an older version saved with a column, under
/// `create_machines`
/// (`SmartFluidTankBehaviour`'s and `ItemDrainBlockEntity`'s `HeldItem`, `ProcessingTicks`):
/// `spout_records` holds a [`spout::record`] each (`spouts`, a column saved before them, a
/// [`spout::LEGACY_RECORD`]); `drains` x, y, z, fluid (255: none), amount each; `drain_items` a
/// compound per held stack.
const KEY: &str = "create_machines";

/// One `drain_items` entry of an older column: the drain's position, then its held stack and
/// `ProcessingTicks` read by the decoder the save loader and a carried drain share
/// (`saved::held_of`, `saved::processing_ticks`); none without a three-number `Pos`.
fn legacy_drain_item(c: &Compound) -> Option<([i32; 3], create_engine::drain::Drain)> {
    let Some(Tag::IntArray(p)) = c.get(&"Pos".into()) else {
        return None;
    };
    let &[x, y, z] = p.as_slice() else {
        return None;
    };
    let drain = create_engine::drain::Drain {
        held: saved::held_of(c),
        processing: saved::processing_ticks(c),
        fluid: None,
        pouring: None,
    };
    Some(([x, y, z], drain))
}

/// What an older version saved with a column of its spouts and drains, put back (the blocks
/// found later keep it).
pub(super) fn chunk_load(dim: usize, data: &Compound) {
    let Some(Tag::Compound(own)) = data.get(&KEY.into()) else {
        return;
    };
    let ints = |k: &str| match own.get(&k.into()) {
        Some(Tag::IntArray(v)) => v.clone(),
        _ => Vec::new(),
    };
    let keys = super::fluid_keys(own, KEY);
    let fluid = |c: &[i32]| {
        create_engine::tank::Codes::fluid(&keys, c[3]).map(|f| (f, saved::tank_amount(c[4])))
    };
    let (legacy, spouts, drains) = (ints("spouts"), ints("spout_records"), ints("drains"));
    let items = match own.get(&"drain_items".into()) {
        Some(Tag::List(l)) => l.clone(),
        _ => Vec::new(),
    };
    with_world(|w| {
        let d = &mut w.dims[dim];
        let legacy = legacy.as_chunks::<{ spout::LEGACY_RECORD }>().0.iter();
        let records = spouts.as_chunks::<{ spout::RECORD }>().0.iter();
        for r in legacy
            .map(|r| r.as_slice())
            .chain(records.map(|r| r.as_slice()))
        {
            let (pos, s) = spout::read(r, &keys);
            d.spouts.insert(pos, s);
        }
        for c in drains.as_chunks::<5>().0 {
            d.drains.entry([c[0], c[1], c[2]]).or_default().fluid = fluid(c);
        }
        for t in items {
            let Tag::Compound(c) = t else {
                continue;
            };
            let Some((pos, drain)) = legacy_drain_item(&c) else {
                continue;
            };
            let dr = d.drains.entry(pos).or_default();
            dr.processing = drain.processing;
            dr.held = drain.held;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(pos: Tag, item: Tag, count: i32, belt: Tag, ticks: i32) -> Compound {
        Compound::from([
            ("Pos".into(), pos),
            ("Item".into(), item),
            ("Count".into(), Tag::Int(count)),
            ("BeltPosition".into(), belt),
            ("From".into(), Tag::Int(2)),
            ("ProcessingTicks".into(), Tag::Int(ticks)),
        ])
    }

    fn at(x: i32, y: i32, z: i32) -> Tag {
        Tag::IntArray(vec![x, y, z])
    }

    fn cogwheel() -> Tag {
        Tag::String("create:cogwheel".into())
    }

    #[test]
    fn legacy_drain_items_read_through_the_shared_drain_decoder() {
        let belt = |p: f32| Tag::Float(p.to_bits());
        let read = |c: &Compound| legacy_drain_item(c).unwrap();

        let (pos, drain) = read(&entry(at(1, -2, 3), cogwheel(), 5, belt(0.25), 17));
        assert_eq!(pos, [1, -2, 3]);
        assert_eq!(drain.processing, 17);
        let held = drain.held.unwrap();
        assert_eq!((held.count, held.position, held.prev), (5, 0.25, 0.25));

        // A count up to the item stack's 99, a belt position within the belt, ticks not below 0.
        let (_, drain) = read(&entry(at(0, 0, 0), cogwheel(), 99, belt(7.0), -4));
        assert_eq!(drain.processing, 0);
        let held = drain.held.unwrap();
        assert_eq!((held.count, held.position), (99, 1.0));
        let (_, drain) = read(&entry(at(0, 0, 0), cogwheel(), 0, belt(f32::NAN), 0));
        let held = drain.held.unwrap();
        assert_eq!((held.count, held.position), (1, 0.0));

        // No item: no held stack, as for a carried or saved drain.
        let empty = Tag::String("".into());
        assert!(
            read(&entry(at(0, 0, 0), empty, 1, belt(0.5), 3))
                .1
                .held
                .is_none()
        );
    }

    #[test]
    fn legacy_drain_items_need_a_three_number_position() {
        let belt = Tag::Float(0);
        assert!(legacy_drain_item(&entry(at(1, 2, 3), cogwheel(), 1, belt.clone(), 0)).is_some());
        assert!(
            legacy_drain_item(&entry(
                Tag::IntArray(vec![1, 2]),
                cogwheel(),
                1,
                belt.clone(),
                0
            ))
            .is_none()
        );
        assert!(legacy_drain_item(&entry(Tag::Int(1), cogwheel(), 1, belt, 0)).is_none());
    }

    /// `ItemDrainBlock.onRemove`, for Create's drain and another mod's, whatever takes its place.
    #[test]
    fn what_lies_on_a_drain_drops_once_when_it_goes() {
        use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
        use crate::glue::{SUBSYSTEMS, kinetics, states};
        use crate::platform::BlockUpdateFlags as Flags;
        use create_engine::{Block, kinetics::Dir};

        const POS: [i32; 3] = [4, 64, 4];
        const NAMES: [&str; 2] = ["create:item_drain", "addon:item_drain"];
        const DEPOT: &str = "create:depot";

        fn write(s: &mut TestServer, is: &str, flags: Flags) {
            let old = s.level().block(POS);
            s.place(POS, is);
            let new = s.level().block(POS);
            for sub in SUBSYSTEMS {
                sub.block_changed(0, POS, old, new, flags);
            }
        }

        isolated_assembly(
            "glue::fluids::machines::tests::what_lies_on_a_drain_drops_once_when_it_goes",
            || {
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[(NAMES[0], 0), (NAMES[1], 0), (DEPOT, 0)],
                    &["create:filter"],
                    |r| {
                        kinetics::register_kinetics(r);
                        states::add_alias(r, NAMES[1], Block::ItemDrain).unwrap();
                    },
                );
                crate::glue::world::with_test_world(world, || {
                    let mut named = s.stack_of("create:filter", 1);
                    let name = ("minecraft:custom_name".into(), Tag::String("Bo".into()));
                    named.set_components(Compound::from([name])).unwrap();
                    let named = crate::glue::logistics::items::key_of(&s, &named);
                    assert!(named.contains('#'), "{named}");
                    let cleared = Flags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
                    for [name, other] in [NAMES, [NAMES[1], NAMES[0]]] {
                        for (item, n) in [("create:filter", 3), (&named, 1)] {
                            for new in [AIR, DEPOT, other] {
                                for flags in [Flags::NEIGHBORS, cleared] {
                                    write(&mut s, name, Flags::NEIGHBORS);
                                    let lv = &mut s.level();
                                    let left = insert_into_drain(lv, POS, Dir::North, item, n);
                                    assert_eq!(left, Some(0));
                                    write(&mut s, new, flags);
                                    write(&mut s, AIR, Flags::NEIGHBORS);
                                    drop_drained(&mut s.level());
                                    drop_drained(&mut s.level());
                                    let fell: Vec<u32> = s.dropped.drain(..).map(|d| d.1).collect();
                                    let want = (flags != cleared).then_some(u32::from(n));
                                    assert_eq!(fell, Vec::from_iter(want), "{name} {new} {n}");
                                }
                            }
                        }
                    }
                });
            },
        );
    }
}

#[cfg(test)]
mod sound_tests {
    use super::*;
    use crate::glue::trains::test_server::TestServer;
    use crate::glue::world::with_test_world;
    use create_engine::tank::Fluid;

    /// `SpoutBlockEntity.whenItemHeld`: `SPOUTING` once, as the cycle starts (the second tick of
    /// a held bottle), at .75 volume and a pitch between .9 and 1.1.
    #[test]
    fn a_spout_spurts_once_as_a_fill_starts() {
        use crate::glue::trains::test_server::isolated_assembly;
        isolated_assembly(
            "glue::fluids::machines::sound_tests::a_spout_spurts_once_as_a_fill_starts",
            || {
                let extra = [("create:spout", 0), ("create:depot", 0)];
                let (mut s, world) = TestServer::with_create(&extra, &["minecraft:glass_bottle"]);
                with_test_world(world, || {
                    recipes::install_empty();
                    let spout = [0, 66, 0];
                    let depot = [0, 64, 0];
                    s.place(spout, "create:spout");
                    s.container(depot, "create:depot", create_engine::depot::SLOTS);
                    let bottle = s.stack_of("minecraft:glass_bottle", 1);
                    s.put_slot(depot, 0, Some(bottle));
                    with_world(|w| {
                        w.dims[0].spouts.insert(
                            spout,
                            spout::Spout {
                                fluid: Some((Fluid::Water, 1000)),
                                processing: -1,
                                ..Default::default()
                            },
                        );
                        w.dims[0]
                            .depots
                            .insert(depot, Some(create_engine::depot::Held::new(0, false)));
                    });
                    // The first call locks the bottle; the second starts the cycle and sounds.
                    spout_on_depot(&mut s.level(), depot);
                    assert!(s.sounds.is_empty(), "{:?}", s.sounds);
                    spout_on_depot(&mut s.level(), depot);
                    assert_eq!(s.sounds, ["create:spout"]);
                    let (volume, pitch) = s.sounds_volume[0];
                    assert_eq!(volume, 0.75);
                    assert!((0.9..1.1).contains(&pitch), "{pitch}");
                    assert_eq!(s.sounds_at[0], [0.5, 66.5, 0.5]);
                    assert_eq!(
                        with_world(|w| w.dims[0].spouts[&spout].processing),
                        Some(20)
                    );
                    // Once started, the rest of the cycle is silent.
                    s.sounds.clear();
                    for _ in 0..20 {
                        spout_on_depot(&mut s.level(), depot);
                    }
                    assert!(s.sounds.is_empty(), "{:?}", s.sounds);
                });
            },
        );
    }
}

#[cfg(test)]
mod addon_fill_tests {
    use super::*;
    use crate::api::spouting::{ItemFill, ItemFillResult, register_item_filling};
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use create_engine::fan::{Kind, Progress};
    use create_engine::tank::{Bottle, Fluid, Potion};
    use std::sync::atomic::{AtomicU32, Ordering};

    const SPOUT: [i32; 3] = [0, 66, 0];
    const DEPOT: [i32; 3] = [0, 64, 0];

    fn named(stack: &ItemStack) -> Option<String> {
        let tag = stack
            .components()?
            .as_nbt()
            .get(&"minecraft:custom_name".into())?;
        match tag {
            Tag::String(s) => Some(s.to_string_lossy()),
            _ => None,
        }
    }

    fn named_stack(server: &TestServer, id: &str, name: &str) -> ItemStack {
        let mut stack = server.stack_of(id, 1);
        stack
            .set_components(Compound::from([(
                "minecraft:custom_name".into(),
                Tag::String(name.into()),
            )]))
            .unwrap();
        stack
    }

    /// `stack` as one named `name`.
    fn named_like(stack: &ItemStack, name: &str) -> ItemStack {
        let mut out = stack.clone();
        out.set_count(1).unwrap();
        out.set_components(Compound::from([(
            "minecraft:custom_name".into(),
            Tag::String(name.into()),
        )]))
        .unwrap();
        out
    }

    #[test]
    fn a_dynamic_fill_holds_and_commits_on_a_depot() {
        isolated_assembly(
            "glue::fluids::machines::addon_fill_tests::a_dynamic_fill_holds_and_commits_on_a_depot",
            || {
                static SIMULATE: AtomicU32 = AtomicU32::new(0);
                static COMMIT: AtomicU32 = AtomicU32::new(0);
                fn fill(q: &ItemFill<'_>, simulate: bool) -> Option<ItemFillResult> {
                    assert_eq!(q.spout, SPOUT);
                    assert_eq!(q.fluid, "minecraft:water");
                    assert_eq!(q.fluid_key, "minecraft:water");
                    assert_eq!(q.level.dimension_id(), "minecraft:overworld");
                    if named(q.stack).as_deref() != Some("Bread") || q.available < 200 {
                        return None;
                    }
                    if simulate {
                        SIMULATE.fetch_add(1, Ordering::Relaxed);
                    } else {
                        COMMIT.fetch_add(1, Ordering::Relaxed);
                    }
                    Some(ItemFillResult::new(200, named_like(q.stack, "Sandwich")))
                }

                register_item_filling("mymod:sandwich", fill).unwrap();
                let (mut s, world) = TestServer::with_create(
                    &[("create:spout", 0), ("create:depot", 0)],
                    &["minecraft:diamond"],
                );
                with_test_world(world, || {
                    s.whole_transactions = true;
                    recipes::install_empty();
                    s.place(SPOUT, "create:spout");
                    s.container(DEPOT, "create:depot", create_engine::depot::SLOTS);
                    let input = named_stack(&s, "minecraft:diamond", "Bread");
                    let mut stack = input.clone();
                    stack.set_count(3).unwrap();
                    s.put_slot(DEPOT, 0, Some(stack));
                    with_world(|w| {
                        w.dims[0].spouts.insert(
                            SPOUT,
                            spout::Spout {
                                fluid: Some((Fluid::Water, 1000)),
                                ..Default::default()
                            },
                        );
                        let mut held = create_engine::depot::Held::new(0, false);
                        held.position = 0.25;
                        held.fan = Progress {
                            by: Some(Kind::Haunting),
                            time: 120,
                        };
                        w.dims[0].depots.insert(DEPOT, Some(held));
                    });
                    // First arrival holds the stack without starting the cycle.
                    spout_on_depot(&mut s.level(), DEPOT);
                    assert_eq!(
                        with_world(|w| w.dims[0].spouts[&SPOUT].processing),
                        Some(-1)
                    );
                    assert!(with_world(|w| w.dims[0].depots[&DEPOT].unwrap().locked).unwrap());
                    assert!(s.sounds.is_empty());
                    // Locked starts the 20-tick cycle and sounds once.
                    spout_on_depot(&mut s.level(), DEPOT);
                    assert_eq!(
                        with_world(|w| w.dims[0].spouts[&SPOUT].processing),
                        Some(20)
                    );
                    assert_eq!(s.sounds, ["create:spout"]);
                    assert_eq!(SIMULATE.load(Ordering::Relaxed), 2);
                    for i in 0..15 {
                        with_world(|w| w.tick_spout(0, SPOUT));
                        spout_on_depot(&mut s.level(), DEPOT);
                        if i < 14 {
                            assert_eq!(
                                with_world(|w| w.dims[0].spouts[&SPOUT].processing),
                                Some(20 - (i + 1))
                            );
                            let held = with_world(|w| w.dims[0].depots[&DEPOT].unwrap()).unwrap();
                            assert_eq!(held.position, 0.25);
                            assert_eq!(held.fan.time, 120);
                        }
                    }
                    assert_eq!(
                        with_world(|w| w.dims[0].spouts[&SPOUT].fluid).unwrap(),
                        Some((Fluid::Water, 800))
                    );
                    assert_eq!(with_world(|w| w.dims[0].spouts[&SPOUT].processing), Some(5));
                    assert_eq!(COMMIT.load(Ordering::Relaxed), 1);
                    // The commit tick asks the callbacks in order again before committing.
                    assert_eq!(SIMULATE.load(Ordering::Relaxed), 3);
                    let held = with_world(|w| w.dims[0].depots[&DEPOT].unwrap()).unwrap();
                    assert!(held.locked);
                    assert_eq!(held.position, 0.5);
                    assert_eq!(held.fan, Progress::default());
                    let slots = crate::glue::logistics::items::slots(
                        &s.level(),
                        DEPOT,
                        create_engine::depot::SLOTS as u32,
                    )
                    .unwrap();
                    let rest = slots[0].as_ref().unwrap();
                    assert_eq!(rest.count(), 2);
                    assert_eq!(named(rest).as_deref(), Some("Bread"));
                    let out = slots
                        .iter()
                        .skip(1)
                        .flatten()
                        .find(|s| named(s).as_deref() == Some("Sandwich"))
                        .expect("filled stack in an output slot");
                    assert_eq!(out.count(), 1);
                    assert!(
                        slots[1..]
                            .iter()
                            .flatten()
                            .all(|s| named(s).as_deref() == Some("Sandwich"))
                    );
                    assert_eq!(s.sounds, ["create:spout"]);
                });
            },
        );
    }

    #[test]
    fn a_dynamic_fill_on_a_depot_replaces_one_item_and_reads_a_potion_key() {
        isolated_assembly(
            "glue::fluids::machines::addon_fill_tests::a_dynamic_fill_on_a_depot_replaces_one_item_and_reads_a_potion_key",
            || {
                fn fill(q: &ItemFill<'_>, simulate: bool) -> Option<ItemFillResult> {
                    assert_eq!(q.fluid, "create:potion");
                    assert!(
                        q.fluid_key.starts_with("minecraft:potion|"),
                        "{}",
                        q.fluid_key
                    );
                    assert_eq!(named(q.stack).as_deref(), Some("Bread"));
                    if simulate && q.available < 250 {
                        return None;
                    }
                    Some(ItemFillResult::new(250, named_like(q.stack, "Sandwich")))
                }

                register_item_filling("mymod:potion_sandwich", fill).unwrap();
                let (mut s, world) = TestServer::with_create(
                    &[("create:spout", 0), ("create:depot", 0)],
                    &["minecraft:diamond"],
                );
                with_test_world(world, || {
                    s.whole_transactions = true;
                    recipes::install_empty();
                    s.place(SPOUT, "create:spout");
                    s.container(DEPOT, "create:depot", create_engine::depot::SLOTS);
                    let input = named_stack(&s, "minecraft:diamond", "Bread");
                    s.put_slot(DEPOT, 0, Some(input));
                    let potion =
                        Fluid::Potion(Potion::of("minecraft:water", Bottle::Regular).unwrap());
                    with_world(|w| {
                        w.dims[0].spouts.insert(
                            SPOUT,
                            spout::Spout {
                                fluid: Some((potion, 1000)),
                                ..Default::default()
                            },
                        );
                        w.dims[0]
                            .depots
                            .insert(DEPOT, Some(create_engine::depot::Held::new(0, false)));
                    });
                    spout_on_depot(&mut s.level(), DEPOT);
                    spout_on_depot(&mut s.level(), DEPOT);
                    for _ in 0..15 {
                        with_world(|w| w.tick_spout(0, SPOUT));
                        spout_on_depot(&mut s.level(), DEPOT);
                    }
                    assert_eq!(
                        with_world(|w| w.dims[0].spouts[&SPOUT].fluid).unwrap(),
                        Some((potion, 750))
                    );
                    let slots = crate::glue::logistics::items::slots(
                        &s.level(),
                        DEPOT,
                        create_engine::depot::SLOTS as u32,
                    )
                    .unwrap();
                    let out = slots[0].as_ref().unwrap();
                    assert_eq!(out.count(), 1);
                    assert_eq!(named(out).as_deref(), Some("Sandwich"));
                    assert!(slots[1..].iter().all(Option::is_none));
                });
            },
        );
    }

    #[test]
    fn a_dynamic_fill_holds_and_commits_on_a_belt() {
        isolated_assembly(
            "glue::fluids::machines::addon_fill_tests::a_dynamic_fill_holds_and_commits_on_a_belt",
            || {
                static COMMIT: AtomicU32 = AtomicU32::new(0);
                fn fill(q: &ItemFill<'_>, simulate: bool) -> Option<ItemFillResult> {
                    if named(q.stack).as_deref() != Some("Bread")
                        || q.fluid != "minecraft:water"
                        || q.available < 250
                    {
                        return None;
                    }
                    if !simulate {
                        COMMIT.fetch_add(1, Ordering::Relaxed);
                    }
                    Some(ItemFillResult::new(250, named_like(q.stack, "Sandwich")))
                }

                register_item_filling("mymod:belt_sandwich", fill).unwrap();
                let (mut s, world) =
                    TestServer::with_create(&[("create:spout", 0)], &["minecraft:diamond"]);
                with_test_world(world, || {
                    recipes::install_empty();
                    s.place(SPOUT, "create:spout");
                    with_world(|w| {
                        w.dims[0].spouts.insert(
                            SPOUT,
                            spout::Spout {
                                fluid: Some((Fluid::Water, 1000)),
                                ..Default::default()
                            },
                        );
                    });
                    let input = named_stack(&s, "minecraft:diamond", "Bread");
                    let input_key = crate::glue::logistics::items::key_of(&s, &input);
                    let out_key =
                        crate::glue::logistics::items::key_of(&s, &named_like(&input, "Sandwich"));
                    let mut item = belt::Item::new(input_key.clone(), 3, 90, false);
                    item.fan = Progress {
                        by: Some(Kind::Haunting),
                        time: 120,
                    };
                    let held = spout_on_belt(&mut s.level(), SPOUT, &mut item, false).unwrap();
                    assert_eq!(held, belt::Process::Hold);
                    assert_eq!(
                        with_world(|w| w.dims[0].spouts[&SPOUT].processing),
                        Some(-1)
                    );
                    let held = spout_on_belt(&mut s.level(), SPOUT, &mut item, true).unwrap();
                    assert_eq!(held, belt::Process::Hold);
                    assert_eq!(
                        with_world(|w| w.dims[0].spouts[&SPOUT].processing),
                        Some(20)
                    );
                    assert_eq!(s.sounds, ["create:spout"]);
                    for _ in 0..14 {
                        with_world(|w| w.tick_spout(0, SPOUT));
                        let held = spout_on_belt(&mut s.level(), SPOUT, &mut item, true).unwrap();
                        assert_eq!(held, belt::Process::Hold);
                    }
                    with_world(|w| w.tick_spout(0, SPOUT));
                    let result = spout_on_belt(&mut s.level(), SPOUT, &mut item, true).unwrap();
                    let belt::Process::Convert { held, outputs } = result else {
                        panic!("expected a conversion, got {result:?}");
                    };
                    assert_eq!(held.len(), 1);
                    assert_eq!(held[0].item, input_key);
                    assert_eq!(held[0].count, 2);
                    assert!(held[0].fan.by.is_none());
                    assert_eq!(outputs.len(), 1);
                    assert_eq!(outputs[0].item, out_key);
                    assert_eq!(outputs[0].count, 1);
                    assert!(outputs[0].progress.is_none());
                    assert!(outputs[0].fan.by.is_none());
                    let stack =
                        crate::glue::logistics::belt_stack(&s.level(), &outputs[0]).unwrap();
                    assert_eq!(named(&stack).as_deref(), Some("Sandwich"));
                    assert_eq!(
                        with_world(|w| w.dims[0].spouts[&SPOUT].fluid).unwrap(),
                        Some((Fluid::Water, 750))
                    );
                    assert_eq!(COMMIT.load(Ordering::Relaxed), 1);
                    assert_eq!(s.sounds, ["create:spout"]);
                });
            },
        );
    }

    /// As docs/addon-spout-items.md says of a commit answered with None.
    #[test]
    fn a_commit_that_makes_nothing_is_tried_again_on_a_depot_and_passes_on_a_belt() {
        isolated_assembly(
            "glue::fluids::machines::addon_fill_tests::a_commit_that_makes_nothing_is_tried_again_on_a_depot_and_passes_on_a_belt",
            || {
                fn fill(q: &ItemFill<'_>, simulate: bool) -> Option<ItemFillResult> {
                    simulate.then(|| ItemFillResult::new(250, named_like(q.stack, "Sandwich")))
                }
                register_item_filling("mymod:never", fill).unwrap();
                let (mut s, world) = TestServer::with_create(
                    &[("create:spout", 0), ("create:depot", 0)],
                    &["minecraft:diamond"],
                );
                with_test_world(world, || {
                    recipes::install_empty();
                    s.place(SPOUT, "create:spout");
                    s.container(DEPOT, "create:depot", create_engine::depot::SLOTS);
                    let bread = named_stack(&s, "minecraft:diamond", "Bread");
                    s.put_slot(DEPOT, 0, Some(bread));
                    put_spout_at(Some((Fluid::Water, 1000)), -1);
                    with_world(|w| {
                        let held = create_engine::depot::Held::new(0, false);
                        w.dims[0].depots.insert(DEPOT, Some(held));
                    });
                    for _ in 0..60 {
                        spout_on_depot(&mut s.level(), DEPOT);
                        tick_spout();
                    }
                    assert_eq!(s.sounds, ["create:spout"; 3]);
                    assert_eq!(spout_fluid(), Some((Fluid::Water, 1000)));
                    let lv = s.level();
                    let slots = create_engine::depot::SLOTS as u32;
                    let slots = crate::glue::logistics::items::slots(&lv, DEPOT, slots).unwrap();
                    assert_eq!(named(slots[0].as_ref().unwrap()).as_deref(), Some("Bread"));
                    assert!(slots[1..].iter().all(Option::is_none));

                    put_spout_at(Some((Fluid::Water, 1000)), 5);
                    let mut item = belt_item(&s, "Bread");
                    assert_eq!(on_belt(&mut s, &mut item, true), belt::Process::Pass);
                    assert_eq!(spout_fluid(), Some((Fluid::Water, 1000)));
                });
            },
        );
    }

    /// `SpoutBlockEntity.onItemReceived`, `whenItemHeld`: an empty spout holds what an addon says
    /// can be filled, on a belt and on a depot, and lets the rest pass; with fluid only the
    /// filling callbacks are asked. A callback that panics counts as no.
    #[test]
    fn an_empty_spout_holds_an_addons_fillable_item() {
        isolated_assembly(
            "glue::fluids::machines::addon_fill_tests::an_empty_spout_holds_an_addons_fillable_item",
            || {
                use crate::api::spouting::{Fillable, register_fillable_item};
                static ASKED: AtomicU32 = AtomicU32::new(0);
                fn bread(ask: &Fillable<'_>) -> bool {
                    assert_eq!(ask.level.dimension_id(), "minecraft:overworld");
                    assert_eq!(ask.spout, SPOUT);
                    ASKED.fetch_add(1, Ordering::Relaxed);
                    named(ask.stack).as_deref() == Some("Bread")
                }
                fn boom(_: &Fillable<'_>) -> bool {
                    panic!("boom");
                }
                fn stone(ask: &Fillable<'_>) -> bool {
                    named(ask.stack).as_deref() == Some("Stone")
                }
                register_fillable_item("mymod:boom", boom).unwrap();
                register_fillable_item("mymod:bread", bread).unwrap();
                assert!(register_fillable_item("create:bread", bread).is_err());
                assert!(register_fillable_item("bread", bread).is_err());
                let (mut s, world) = TestServer::with_create(
                    &[("create:spout", 0), ("create:depot", 0)],
                    &["minecraft:diamond"],
                );
                with_test_world(world, || {
                    recipes::install_empty();
                    s.place(SPOUT, "create:spout");
                    let fluid = |fluid| {
                        let spout = spout::Spout {
                            fluid,
                            ..Default::default()
                        };
                        with_world(|w| w.dims[0].spouts.insert(SPOUT, spout));
                    };
                    let on_belt = |s: &mut TestServer, name: &str| {
                        let input = named_stack(s, "minecraft:diamond", name);
                        let key = crate::glue::logistics::items::key_of(&*s, &input);
                        let mut item = belt::Item::new(key, 3, 90, false);
                        [false, true].map(|locked| {
                            spout_on_belt(&mut s.level(), SPOUT, &mut item, locked)
                                .unwrap_or(belt::Process::Pass)
                        })
                    };
                    fluid(None);
                    let hold = [belt::Process::Hold, belt::Process::Hold];
                    let pass = [belt::Process::Pass, belt::Process::Pass];
                    assert_eq!(on_belt(&mut s, "Bread"), hold);
                    assert_eq!(on_belt(&mut s, "Stone"), pass);
                    // With fluid no filling callback answers: it passes, unasked.
                    fluid(Some((Fluid::Water, 1000)));
                    let asked = ASKED.load(Ordering::Relaxed);
                    assert_eq!(on_belt(&mut s, "Bread"), pass);
                    assert_eq!(ASKED.load(Ordering::Relaxed), asked);

                    fluid(None);
                    s.place(DEPOT, "create:depot");
                    s.container(DEPOT, "create:depot", create_engine::depot::SLOTS);
                    for (name, locked) in [("Bread", true), ("Stone", false)] {
                        let bread = named_stack(&s, "minecraft:diamond", name);
                        s.put_slot(DEPOT, 0, Some(bread));
                        with_world(|w| {
                            let held = create_engine::depot::Held::new(0, false);
                            w.dims[0].depots.insert(DEPOT, Some(held));
                        });
                        spout_on_depot(&mut s.level(), DEPOT);
                        let held = with_world(|w| w.dims[0].depots[&DEPOT]).flatten();
                        assert_eq!(held.unwrap().locked, locked, "{name}");
                    }
                    // The one that panicked, registered again.
                    register_fillable_item("mymod:boom", stone).unwrap();
                    assert_eq!(on_belt(&mut s, "Stone"), hold);
                });
            },
        );
    }

    #[test]
    fn ill_formed_answers_are_skipped_and_builtin_filling_comes_first() {
        isolated_assembly(
            "glue::fluids::machines::addon_fill_tests::ill_formed_answers_are_skipped_and_builtin_filling_comes_first",
            || {
                static GOOD: AtomicU32 = AtomicU32::new(0);
                static ASKED: AtomicU32 = AtomicU32::new(0);

                fn bad_zero(q: &ItemFill<'_>, _: bool) -> Option<ItemFillResult> {
                    ASKED.fetch_add(1, Ordering::Relaxed);
                    if named(q.stack).as_deref() != Some("Bread") {
                        return None;
                    }
                    Some(ItemFillResult::new(0, named_like(q.stack, "Zero")))
                }
                fn bad_count(q: &ItemFill<'_>, _: bool) -> Option<ItemFillResult> {
                    if named(q.stack).as_deref() != Some("Bread") {
                        return None;
                    }
                    let mut out = named_like(q.stack, "Two");
                    out.set_count(2).unwrap();
                    Some(ItemFillResult::new(100, out))
                }
                fn bad_air(q: &ItemFill<'_>, _: bool) -> Option<ItemFillResult> {
                    if named(q.stack).as_deref() != Some("Bread") {
                        return None;
                    }
                    let air = crate::glue::logistics::items::stack_of(q.host, "minecraft:air", 1)?;
                    Some(ItemFillResult::new(100, air))
                }
                fn good(q: &ItemFill<'_>, simulate: bool) -> Option<ItemFillResult> {
                    if named(q.stack).as_deref() != Some("Bread") {
                        return None;
                    }
                    if !simulate {
                        GOOD.fetch_add(1, Ordering::Relaxed);
                    }
                    Some(ItemFillResult::new(100, named_like(q.stack, "Good")))
                }
                fn builtin(q: &ItemFill<'_>, _: bool) -> Option<ItemFillResult> {
                    if named(q.stack).is_none() && q.stack.count() > 0 {
                        ASKED.fetch_add(1, Ordering::Relaxed);
                    }
                    Some(ItemFillResult::new(100, named_like(q.stack, "Builtin")))
                }

                for (id, cb) in [
                    (
                        "mymod:bad_zero",
                        bad_zero as crate::api::spouting::ItemFillFn,
                    ),
                    ("mymod:bad_count", bad_count),
                    ("mymod:bad_air", bad_air),
                    ("mymod:good", good),
                    ("mymod:builtin", builtin),
                ] {
                    register_item_filling(id, cb).unwrap();
                }
                let (mut s, world) =
                    TestServer::with_create(&[("create:spout", 0)], &["minecraft:diamond"]);
                with_test_world(world, || {
                    recipes::install_empty();
                    s.place(SPOUT, "create:spout");
                    with_world(|w| {
                        w.dims[0].spouts.insert(
                            SPOUT,
                            spout::Spout {
                                fluid: Some((Fluid::Water, 1000)),
                                ..Default::default()
                            },
                        );
                    });
                    let input = named_stack(&s, "minecraft:diamond", "Bread");
                    let input_key = crate::glue::logistics::items::key_of(&s, &input);
                    let out_key =
                        crate::glue::logistics::items::key_of(&s, &named_like(&input, "Good"));
                    let mut item = belt::Item::new(input_key, 1, 0, false);
                    let held = spout_on_belt(&mut s.level(), SPOUT, &mut item, false).unwrap();
                    assert_eq!(held, belt::Process::Hold);
                    let held = spout_on_belt(&mut s.level(), SPOUT, &mut item, true).unwrap();
                    assert_eq!(held, belt::Process::Hold);
                    for _ in 0..15 {
                        with_world(|w| w.tick_spout(0, SPOUT));
                        let result = spout_on_belt(&mut s.level(), SPOUT, &mut item, true).unwrap();
                        if let belt::Process::Convert { outputs, .. } = result {
                            assert_eq!(outputs[0].item, out_key);
                            assert_eq!(outputs[0].count, 1);
                            assert_eq!(
                                with_world(|w| w.dims[0].spouts[&SPOUT].fluid).unwrap(),
                                Some((Fluid::Water, 900))
                            );
                            assert_eq!(GOOD.load(Ordering::Relaxed), 1);
                            assert!(
                                ASKED.load(Ordering::Relaxed) >= 2,
                                "invalid callbacks were asked"
                            );
                            break;
                        }
                        assert!(matches!(result, belt::Process::Hold));
                    }
                    assert_eq!(GOOD.load(Ordering::Relaxed), 1);

                    // A bucket Create fills itself never reaches the addon callbacks.
                    with_world(|w| {
                        w.dims[0].spouts.insert(
                            SPOUT,
                            spout::Spout {
                                fluid: Some((Fluid::Water, 1000)),
                                ..Default::default()
                            },
                        );
                    });
                    let asked_before = ASKED.load(Ordering::Relaxed);
                    let mut bucket = belt::Item::new("minecraft:bucket", 1, 0, false);
                    assert_eq!(
                        spout_on_belt(&mut s.level(), SPOUT, &mut bucket, false).unwrap(),
                        belt::Process::Hold
                    );
                    assert_eq!(
                        spout_on_belt(&mut s.level(), SPOUT, &mut bucket, true).unwrap(),
                        belt::Process::Hold
                    );
                    let mut filled = None;
                    for _ in 0..15 {
                        with_world(|w| w.tick_spout(0, SPOUT));
                        let result =
                            spout_on_belt(&mut s.level(), SPOUT, &mut bucket, true).unwrap();
                        if let belt::Process::Convert { outputs, .. } = result {
                            filled = Some(outputs[0].item.clone());
                            break;
                        }
                    }
                    assert_eq!(filled.as_deref(), Some("minecraft:water_bucket"));
                    assert_eq!(ASKED.load(Ordering::Relaxed), asked_before);
                    assert_eq!(
                        with_world(|w| w.dims[0].spouts[&SPOUT].fluid).unwrap(),
                        None
                    );
                });
            },
        );
    }

    /// The spout over the belt or depot holds `fluid`, `processing` into its cycle (`-1` idle),
    /// as a spout loaded from a save does: nothing says which callback started the cycle.
    fn put_spout_at(fluid: Option<(Fluid, u32)>, processing: i32) {
        with_world(|w| {
            w.dims[0].spouts.insert(
                SPOUT,
                spout::Spout {
                    fluid,
                    processing,
                    ..Default::default()
                },
            );
        });
    }

    fn processing() -> i32 {
        with_world(|w| w.dims[0].spouts[&SPOUT].processing).unwrap()
    }

    fn spout_fluid() -> Option<(Fluid, u32)> {
        with_world(|w| w.dims[0].spouts[&SPOUT].fluid).unwrap()
    }

    fn on_belt(s: &mut TestServer, item: &mut belt::Item, locked: bool) -> belt::Process {
        spout_on_belt(&mut s.level(), SPOUT, item, locked).unwrap()
    }

    fn tick_spout() {
        with_world(|w| w.tick_spout(0, SPOUT));
    }

    /// One `name`d diamond on the belt under the spout.
    fn belt_item(s: &TestServer, name: &str) -> belt::Item {
        let stack = named_stack(s, "minecraft:diamond", name);
        belt::Item::new(
            crate::glue::logistics::items::key_of(s, &stack),
            1,
            0,
            false,
        )
    }

    fn key_named(s: &TestServer, name: &str) -> String {
        let stack = named_stack(s, "minecraft:diamond", name);
        crate::glue::logistics::items::key_of(s, &stack)
    }

    /// What the belt makes of `item` at the commit tick: the filled item's key.
    fn converted(result: belt::Process) -> String {
        let belt::Process::Convert { outputs, .. } = result else {
            panic!("expected a conversion, got {result:?}");
        };
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].count, 1);
        outputs[0].item.to_string()
    }

    #[test]
    fn items_arriving_mid_cycle_are_held_and_start_the_next_cycle() {
        isolated_assembly(
            "glue::fluids::machines::addon_fill_tests::items_arriving_mid_cycle_are_held_and_start_the_next_cycle",
            || {
                static ASKED: AtomicU32 = AtomicU32::new(0);
                fn fill(q: &ItemFill<'_>, _: bool) -> Option<ItemFillResult> {
                    if named(q.stack).as_deref() != Some("Bread") {
                        return None;
                    }
                    ASKED.fetch_add(1, Ordering::Relaxed);
                    Some(ItemFillResult::new(250, named_like(q.stack, "Sandwich")))
                }

                register_item_filling("mymod:mid_cycle", fill).unwrap();
                let (mut s, world) = TestServer::with_create(
                    &[("create:spout", 0), ("create:depot", 0)],
                    &["minecraft:diamond"],
                );
                with_test_world(world, || {
                    s.whole_transactions = true;
                    recipes::install_empty();
                    s.place(SPOUT, "create:spout");
                    let mut item = belt_item(&s, "Bread");
                    // An empty spout has no fluid to ask the callbacks about: the item passes.
                    put_spout_at(None, -1);
                    assert_eq!(on_belt(&mut s, &mut item, false), belt::Process::Pass);
                    assert_eq!(ASKED.load(Ordering::Relaxed), 0);
                    // Arriving while another item's cycle runs, at any tick of it, it is held.
                    for at in [12, 5, 1] {
                        put_spout_at(Some((Fluid::Water, 1000)), at);
                        assert_eq!(
                            on_belt(&mut s, &mut item, false),
                            belt::Process::Hold,
                            "arriving at {at}"
                        );
                        assert_eq!(processing(), at, "arriving starts nothing");
                    }
                    // Locked, it waits for that cycle to run out, then starts its own.
                    put_spout_at(Some((Fluid::Water, 1000)), 3);
                    let asked = ASKED.load(Ordering::Relaxed);
                    for _ in 0..4 {
                        assert_eq!(on_belt(&mut s, &mut item, true), belt::Process::Hold);
                        tick_spout();
                    }
                    assert_eq!(processing(), -1);
                    assert_eq!(
                        ASKED.load(Ordering::Relaxed),
                        asked,
                        "not asked while the cycle runs"
                    );
                    assert_eq!(on_belt(&mut s, &mut item, true), belt::Process::Hold);
                    assert_eq!(processing(), spout::FILLING_TIME);
                    assert_eq!(spout_fluid(), Some((Fluid::Water, 1000)));
                    // On a depot too: an item put there mid-cycle is locked, not let go.
                    put_spout_at(Some((Fluid::Water, 1000)), 12);
                    s.container(DEPOT, "create:depot", create_engine::depot::SLOTS);
                    s.put_slot(
                        DEPOT,
                        0,
                        Some(named_stack(&s, "minecraft:diamond", "Bread")),
                    );
                    with_world(|w| {
                        w.dims[0]
                            .depots
                            .insert(DEPOT, Some(create_engine::depot::Held::new(0, false)));
                    });
                    spout_on_depot(&mut s.level(), DEPOT);
                    assert!(with_world(|w| w.dims[0].depots[&DEPOT].unwrap().locked).unwrap());
                    assert_eq!(processing(), 12);
                });
            },
        );
    }

    #[test]
    fn a_callback_needing_more_than_the_spout_holds_keeps_the_item() {
        isolated_assembly(
            "glue::fluids::machines::addon_fill_tests::a_callback_needing_more_than_the_spout_holds_keeps_the_item",
            || {
                static COMMIT_DRAIN: AtomicU32 = AtomicU32::new(600);
                static LATER: AtomicU32 = AtomicU32::new(0);
                fn needs(q: &ItemFill<'_>, simulate: bool) -> Option<ItemFillResult> {
                    if named(q.stack).as_deref() != Some("Bread") {
                        return None;
                    }
                    let drain = if simulate {
                        400
                    } else {
                        COMMIT_DRAIN.load(Ordering::Relaxed)
                    };
                    Some(ItemFillResult::new(drain, named_like(q.stack, "Big")))
                }
                fn later(q: &ItemFill<'_>, _: bool) -> Option<ItemFillResult> {
                    if named(q.stack).as_deref() != Some("Bread") {
                        return None;
                    }
                    LATER.fetch_add(1, Ordering::Relaxed);
                    Some(ItemFillResult::new(100, named_like(q.stack, "Small")))
                }

                register_item_filling("mymod:needs", needs).unwrap();
                register_item_filling("mymod:later", later).unwrap();
                let (mut s, world) =
                    TestServer::with_create(&[("create:spout", 0)], &["minecraft:diamond"]);
                with_test_world(world, || {
                    recipes::install_empty();
                    s.place(SPOUT, "create:spout");
                    let mut item = belt_item(&s, "Bread");
                    // 300 mB for a callback that needs 400: held, and no cycle starts.
                    put_spout_at(Some((Fluid::Water, 300)), -1);
                    assert_eq!(on_belt(&mut s, &mut item, false), belt::Process::Hold);
                    for _ in 0..5 {
                        assert_eq!(on_belt(&mut s, &mut item, true), belt::Process::Hold);
                        tick_spout();
                        assert_eq!(processing(), -1);
                    }
                    assert_eq!(spout_fluid(), Some((Fluid::Water, 300)));
                    // With enough the cycle starts; at the commit it asks for more than the
                    // 500 mB there and is held again.
                    put_spout_at(Some((Fluid::Water, 500)), -1);
                    assert_eq!(on_belt(&mut s, &mut item, true), belt::Process::Hold);
                    assert_eq!(processing(), spout::FILLING_TIME);
                    for _ in 0..15 {
                        tick_spout();
                        assert_eq!(on_belt(&mut s, &mut item, true), belt::Process::Hold);
                    }
                    assert_eq!(processing(), 5);
                    assert_eq!(spout_fluid(), Some((Fluid::Water, 500)));
                    // Held as the cycle runs out; idle, the next cycle starts.
                    for _ in 0..6 {
                        tick_spout();
                        assert_eq!(on_belt(&mut s, &mut item, true), belt::Process::Hold);
                    }
                    assert_eq!(processing(), spout::FILLING_TIME);
                    COMMIT_DRAIN.store(400, Ordering::Relaxed);
                    for _ in 0..14 {
                        tick_spout();
                        assert_eq!(on_belt(&mut s, &mut item, true), belt::Process::Hold);
                    }
                    tick_spout();
                    let out = converted(on_belt(&mut s, &mut item, true));
                    assert_eq!(out, key_named(&s, "Big"));
                    assert_eq!(spout_fluid(), Some((Fluid::Water, 100)));
                    assert_eq!(
                        LATER.load(Ordering::Relaxed),
                        0,
                        "a later callback is not asked in its place"
                    );
                });
            },
        );
    }

    #[test]
    fn a_cycle_loaded_mid_way_commits_through_the_callbacks() {
        isolated_assembly(
            "glue::fluids::machines::addon_fill_tests::a_cycle_loaded_mid_way_commits_through_the_callbacks",
            || {
                static NOT_MINE: AtomicU32 = AtomicU32::new(0);
                static COMMITS: AtomicU32 = AtomicU32::new(0);
                fn not_mine(_: &ItemFill<'_>, _: bool) -> Option<ItemFillResult> {
                    NOT_MINE.fetch_add(1, Ordering::Relaxed);
                    None
                }
                fn fill(q: &ItemFill<'_>, simulate: bool) -> Option<ItemFillResult> {
                    if named(q.stack).as_deref() != Some("Bread") {
                        return None;
                    }
                    if !simulate {
                        COMMITS.fetch_add(1, Ordering::Relaxed);
                    }
                    Some(ItemFillResult::new(250, named_like(q.stack, "Sandwich")))
                }

                register_item_filling("mymod:not_mine", not_mine).unwrap();
                register_item_filling("mymod:loaded", fill).unwrap();
                let (mut s, world) =
                    TestServer::with_create(&[("create:spout", 0)], &["minecraft:diamond"]);
                with_test_world(world, || {
                    recipes::install_empty();
                    s.place(SPOUT, "create:spout");
                    // Stopped at ProcessingTicks 19 with the item locked under the spout.
                    put_spout_at(Some((Fluid::Water, 1000)), 19);
                    let mut item = belt_item(&s, "Bread");
                    for _ in 0..13 {
                        tick_spout();
                        assert_eq!(on_belt(&mut s, &mut item, true), belt::Process::Hold);
                    }
                    assert_eq!(NOT_MINE.load(Ordering::Relaxed), 0);
                    tick_spout();
                    assert_eq!(processing(), 5);
                    let out = converted(on_belt(&mut s, &mut item, true));
                    assert_eq!(out, key_named(&s, "Sandwich"));
                    assert_eq!(spout_fluid(), Some((Fluid::Water, 750)));
                    assert_eq!(COMMITS.load(Ordering::Relaxed), 1);
                    assert_eq!(
                        NOT_MINE.load(Ordering::Relaxed),
                        1,
                        "asked in order at the commit"
                    );
                });
            },
        );
    }

    #[test]
    fn replacing_a_filler_mid_cycle_lets_the_replacement_commit_and_keeps_order() {
        isolated_assembly(
            "glue::fluids::machines::addon_fill_tests::replacing_a_filler_mid_cycle_lets_the_replacement_commit_and_keeps_order",
            || {
                static FIRST: AtomicU32 = AtomicU32::new(0);
                static FIRST_OLD_COMMIT: AtomicU32 = AtomicU32::new(0);
                static FIRST_NEW_CALLS: AtomicU32 = AtomicU32::new(0);
                static SECOND: AtomicU32 = AtomicU32::new(0);

                fn first(q: &ItemFill<'_>, simulate: bool) -> Option<ItemFillResult> {
                    if named(q.stack).as_deref() != Some("Bread") {
                        return None;
                    }
                    if simulate {
                        FIRST.fetch_add(1, Ordering::Relaxed);
                    } else {
                        FIRST_OLD_COMMIT.fetch_add(1, Ordering::Relaxed);
                    }
                    Some(ItemFillResult::new(100, named_like(q.stack, "First")))
                }
                fn first_new(q: &ItemFill<'_>, _: bool) -> Option<ItemFillResult> {
                    if named(q.stack).as_deref() != Some("Bread") {
                        return None;
                    }
                    FIRST_NEW_CALLS.fetch_add(1, Ordering::Relaxed);
                    Some(ItemFillResult::new(100, named_like(q.stack, "New")))
                }
                fn second(q: &ItemFill<'_>, _: bool) -> Option<ItemFillResult> {
                    if named(q.stack).as_deref() != Some("Bread") {
                        return None;
                    }
                    SECOND.fetch_add(1, Ordering::Relaxed);
                    Some(ItemFillResult::new(150, named_like(q.stack, "Second")))
                }

                register_item_filling("mymod:first", first).unwrap();
                register_item_filling("mymod:second", second).unwrap();
                let (mut s, world) =
                    TestServer::with_create(&[("create:spout", 0)], &["minecraft:diamond"]);
                with_test_world(world, || {
                    recipes::install_empty();
                    s.place(SPOUT, "create:spout");
                    put_spout_at(Some((Fluid::Water, 1000)), -1);
                    let mut item = belt_item(&s, "Bread");
                    assert_eq!(on_belt(&mut s, &mut item, false), belt::Process::Hold);
                    assert_eq!(on_belt(&mut s, &mut item, true), belt::Process::Hold);
                    assert_eq!(FIRST.load(Ordering::Relaxed), 2);
                    for _ in 0..14 {
                        tick_spout();
                        assert_eq!(on_belt(&mut s, &mut item, true), belt::Process::Hold);
                    }
                    assert_eq!(processing(), 6);
                    // Replaced mid-cycle, it stays first and its replacement fills the item.
                    register_item_filling("mymod:first", first_new).unwrap();
                    let ids: Vec<String> = super::super::spouting::item_fillers()
                        .into_iter()
                        .map(|(id, _)| id.to_string())
                        .collect();
                    assert_eq!(ids, ["mymod:first", "mymod:second"]);
                    tick_spout();
                    let out = converted(on_belt(&mut s, &mut item, true));
                    assert_eq!(out, key_named(&s, "New"));
                    assert_eq!(spout_fluid(), Some((Fluid::Water, 900)));
                    assert_eq!(FIRST_OLD_COMMIT.load(Ordering::Relaxed), 0);
                    assert_eq!(
                        FIRST_NEW_CALLS.load(Ordering::Relaxed),
                        2,
                        "asked to simulate, then to commit"
                    );
                    assert_eq!(SECOND.load(Ordering::Relaxed), 0);
                });
            },
        );
    }

    #[test]
    fn a_panicking_callback_is_dropped_and_counts_as_none() {
        isolated_assembly(
            "glue::fluids::machines::addon_fill_tests::a_panicking_callback_is_dropped_and_counts_as_none",
            || {
                use crate::glue::addon_calls::Role;
                fn boom_simulate(q: &ItemFill<'_>, _: bool) -> Option<ItemFillResult> {
                    assert_ne!(named(q.stack).as_deref(), Some("Bread"), "boom");
                    None
                }
                fn boom_commit(q: &ItemFill<'_>, simulate: bool) -> Option<ItemFillResult> {
                    if named(q.stack).as_deref() != Some("Toast") {
                        return None;
                    }
                    assert!(simulate, "boom");
                    Some(ItemFillResult::new(100, named_like(q.stack, "Burnt")))
                }
                fn good(q: &ItemFill<'_>, _: bool) -> Option<ItemFillResult> {
                    if named(q.stack).as_deref() != Some("Bread") {
                        return None;
                    }
                    Some(ItemFillResult::new(100, named_like(q.stack, "Sandwich")))
                }

                register_item_filling("mymod:boom_simulate", boom_simulate).unwrap();
                register_item_filling("mymod:boom_commit", boom_commit).unwrap();
                register_item_filling("mymod:good", good).unwrap();
                let (mut s, world) =
                    TestServer::with_create(&[("create:spout", 0)], &["minecraft:diamond"]);
                with_test_world(world, || {
                    recipes::install_empty();
                    s.place(SPOUT, "create:spout");
                    // Panicking at the simulation, a callback is dropped and the next answers.
                    put_spout_at(Some((Fluid::Water, 1000)), -1);
                    let mut bread = belt_item(&s, "Bread");
                    assert_eq!(on_belt(&mut s, &mut bread, false), belt::Process::Hold);
                    assert!(Role::SpoutItem.dropped("mymod:boom_simulate"));
                    assert_eq!(on_belt(&mut s, &mut bread, true), belt::Process::Hold);
                    for _ in 0..14 {
                        tick_spout();
                        assert_eq!(on_belt(&mut s, &mut bread, true), belt::Process::Hold);
                    }
                    tick_spout();
                    let out = converted(on_belt(&mut s, &mut bread, true));
                    assert_eq!(out, key_named(&s, "Sandwich"));
                    assert_eq!(spout_fluid(), Some((Fluid::Water, 900)));
                    // Panicking at the commit, nothing is made or drained and the item goes on.
                    put_spout_at(Some((Fluid::Water, 1000)), -1);
                    let mut toast = belt_item(&s, "Toast");
                    assert_eq!(on_belt(&mut s, &mut toast, false), belt::Process::Hold);
                    assert_eq!(on_belt(&mut s, &mut toast, true), belt::Process::Hold);
                    for _ in 0..14 {
                        tick_spout();
                        assert_eq!(on_belt(&mut s, &mut toast, true), belt::Process::Hold);
                    }
                    tick_spout();
                    assert_eq!(on_belt(&mut s, &mut toast, true), belt::Process::Pass);
                    assert!(Role::SpoutItem.dropped("mymod:boom_commit"));
                    assert_eq!(spout_fluid(), Some((Fluid::Water, 1000)));
                    // Dropped, it is not asked again: nothing else fills toast.
                    put_spout_at(Some((Fluid::Water, 1000)), -1);
                    assert_eq!(on_belt(&mut s, &mut toast, false), belt::Process::Pass);
                    assert!(!Role::SpoutItem.dropped("mymod:good"));
                });
            },
        );
    }

    #[test]
    fn a_commit_that_returns_none_leaves_the_item_and_fluid() {
        isolated_assembly(
            "glue::fluids::machines::addon_fill_tests::a_commit_that_returns_none_leaves_the_item_and_fluid",
            || {
                static COMMITS: AtomicU32 = AtomicU32::new(0);
                fn fill(q: &ItemFill<'_>, simulate: bool) -> Option<ItemFillResult> {
                    if named(q.stack).as_deref() != Some("Bread") {
                        return None;
                    }
                    if !simulate {
                        COMMITS.fetch_add(1, Ordering::Relaxed);
                        return None;
                    }
                    Some(ItemFillResult::new(100, named_like(q.stack, "Never")))
                }

                register_item_filling("mymod:commit_none", fill).unwrap();
                let (mut s, world) =
                    TestServer::with_create(&[("create:spout", 0)], &["minecraft:diamond"]);
                with_test_world(world, || {
                    recipes::install_empty();
                    s.place(SPOUT, "create:spout");
                    with_world(|w| {
                        w.dims[0].spouts.insert(
                            SPOUT,
                            spout::Spout {
                                fluid: Some((Fluid::Water, 1000)),
                                ..Default::default()
                            },
                        );
                    });
                    let input = named_stack(&s, "minecraft:diamond", "Bread");
                    let key = crate::glue::logistics::items::key_of(&s, &input);
                    let mut item = belt::Item::new(key, 1, 0, false);
                    assert_eq!(
                        spout_on_belt(&mut s.level(), SPOUT, &mut item, false).unwrap(),
                        belt::Process::Hold
                    );
                    assert_eq!(
                        spout_on_belt(&mut s.level(), SPOUT, &mut item, true).unwrap(),
                        belt::Process::Hold
                    );
                    for _ in 0..14 {
                        with_world(|w| w.tick_spout(0, SPOUT));
                        assert_eq!(
                            spout_on_belt(&mut s.level(), SPOUT, &mut item, true).unwrap(),
                            belt::Process::Hold
                        );
                    }
                    with_world(|w| w.tick_spout(0, SPOUT));
                    assert_eq!(
                        spout_on_belt(&mut s.level(), SPOUT, &mut item, true).unwrap(),
                        belt::Process::Pass
                    );
                    assert_eq!(COMMITS.load(Ordering::Relaxed), 1);
                    assert_eq!(
                        with_world(|w| w.dims[0].spouts[&SPOUT].fluid).unwrap(),
                        Some((Fluid::Water, 1000))
                    );
                });
            },
        );
    }
}

#[cfg(test)]
mod data_tests {
    //! Items with data of their own under a spout and on an item drain.

    use super::*;
    use crate::glue::fluids::item_tanks::tests::{BOMB, CANISTER, filled, know, register};
    use crate::glue::logistics::belt_stack;
    use crate::glue::logistics::items::{key_of, with_count};
    use crate::glue::logistics::names::testing;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::ModEntry;
    use crate::platform::prelude::*;
    use crate::platform::{Hooks, Registrar, RegistrationContext};
    use create_engine::kinetics::Dir;
    use create_engine::processing::Output;
    use create_engine::tank::{Bottle, Fluid, Ingredient, Potion};

    const SPOUT: [i32; 3] = [0, 66, 0];
    const DEPOT: [i32; 3] = [0, 64, 0];
    const DRAIN: [i32; 3] = [4, 64, 0];
    const CHESTPLATE: &str = "minecraft:leather_chestplate";
    const BOTTLE: &str = "minecraft:glass_bottle";
    const BUCKET: &str = "minecraft:bucket";
    const POTION: &str = "minecraft:potion";
    const DIRT: &str = "minecraft:dirt";
    const GRASS: &str = "minecraft:grass_block";
    const HONEY: &str = "minecraft:honey_bottle";

    struct Canisters;

    #[crate::platform::__subscriptions]
    impl Hooks for Canisters {
        fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
            register(r);
        }
    }

    fn fluids(name: &str, run: fn(&mut TestServer)) {
        isolated_assembly(
            &format!("glue::fluids::machines::data_tests::{name}"),
            || {
                let items = [
                    CHESTPLATE,
                    BOTTLE,
                    BUCKET,
                    POTION,
                    DIRT,
                    GRASS,
                    "minecraft:water_bucket",
                    "minecraft:honey_bottle",
                    CANISTER,
                    BOMB,
                ];
                let blocks = [("create:spout", 0), ("create:depot", 0)];
                let canisters = ModEntry::new("tankprobe", Box::new(Canisters));
                let (mut s, world) =
                    TestServer::with_create_and_addon(&blocks, &items, Some(canisters));
                with_test_world(world, || {
                    s.whole_transactions = true;
                    recipes::install_emptying(&[("minecraft:honey_bottle", Fluid::Honey)]);
                    recipes::add_test_filling([CHESTPLATE, DIRT, POTION].map(|item| Filling {
                        item: item.to_owned(),
                        fluid: Ingredient::Fluid(Fluid::Lava),
                        amount: 100,
                        result: Some(Output::one(GRASS)),
                    }));
                    s.place(SPOUT, "create:spout");
                    s.container(DEPOT, "create:depot", create_engine::depot::SLOTS);
                    run(&mut s);
                });
            },
        );
    }

    fn named(s: &TestServer, id: &str, count: u32) -> ItemStack {
        let mut stack = s.stack(id, count);
        let patch = Compound::from([("minecraft:custom_name".into(), Tag::String("Mine".into()))]);
        stack.set_components(patch).unwrap();
        stack
    }

    fn set_spout(fluid: Fluid) {
        let s = spout::Spout {
            fluid: Some((fluid, 1000)),
            ..Default::default()
        };
        with_world(|w| w.dims[0].spouts.insert(SPOUT, s));
    }

    fn left() -> u32 {
        with_world(|w| w.dims[0].spouts[&SPOUT].fluid.map_or(0, |f| f.1)).unwrap()
    }

    /// `stack` under the spout on a belt: what became of one, and the rest.
    fn over_a_belt(
        s: &mut TestServer,
        stack: &ItemStack,
    ) -> Option<(Vec<ItemStack>, Option<ItemStack>)> {
        let mut item = belt::Item::new(key_of(s, stack), stack.count() as u8, 0, false);
        if spout_on_belt(&mut s.level(), SPOUT, &mut item, false)? == belt::Process::Pass {
            return None;
        }
        for _ in 0..17 {
            match spout_on_belt(&mut s.level(), SPOUT, &mut item, true)? {
                belt::Process::Hold => {}
                belt::Process::Pass | belt::Process::Remove => return None,
                belt::Process::Convert { held, outputs } => {
                    let lv = s.level();
                    let stacks = |l: Vec<belt::Item>| -> Vec<_> {
                        l.iter().filter_map(|i| belt_stack(&lv, i)).collect()
                    };
                    return Some((stacks(outputs), stacks(held).pop()));
                }
            }
            with_world(|w| w.tick_spout(0, SPOUT));
        }
        panic!("held for good");
    }

    /// The same on a depot.
    fn over_a_depot(
        s: &mut TestServer,
        stack: &ItemStack,
    ) -> Option<(Vec<ItemStack>, Option<ItemStack>)> {
        s.container(DEPOT, "create:depot", create_engine::depot::SLOTS);
        s.put_slot(DEPOT, 0, Some(stack.clone()));
        let held = create_engine::depot::Held::new(0, false);
        with_world(|w| w.dims[0].depots.insert(DEPOT, Some(held)));
        for _ in 0..17 {
            spout_on_depot(&mut s.level(), DEPOT);
            let mut slots = s.level().slots(DEPOT, create_engine::depot::SLOTS)?;
            if slots[0].as_ref() != Some(stack) {
                let first = slots.remove(0);
                let rest: Vec<_> = slots.into_iter().flatten().collect();
                return Some(match stack.count() {
                    1 => (first.into_iter().collect(), None),
                    _ => (rest, first),
                });
            }
            with_world(|w| w.tick_spout(0, SPOUT));
        }
        None
    }

    /// What a spout or a drain leaves of one of a held stack lies in stacks of its own size.
    #[test]
    fn what_a_fill_makes_lies_in_stacks_of_its_own_size() {
        fluids("what_a_fill_makes_lies_in_stacks_of_its_own_size", |s| {
            let mut made = s.stack(GRASS, 1);
            let own = [("minecraft:max_stack_size".into(), Tag::Int(4))];
            made.set_components(Compound::from(own)).unwrap();
            let slots = create_engine::depot::SLOTS;
            for (held, lie, dropped) in [
                (1, vec![(0, 4)], vec![4, 2]),
                (
                    2,
                    (0..slots)
                        .map(|i| (i, if i == 0 { 1 } else { 4 }))
                        .take(4)
                        .collect(),
                    vec![],
                ),
            ] {
                s.container(DEPOT, "create:depot", slots);
                let dirt = s.stack(DIRT, held);
                s.put_slot(DEPOT, 0, Some(dirt.clone()));
                let lv = s.level();
                let entity = lv.host.block_entity(lv.level, DEPOT).unwrap();
                let n = if held == 1 { 10 } else { 12 };
                let over = super::fill_held(lv.host, entity, &dirt, Some((made.clone(), n)));
                let over: Vec<u32> = over.unwrap().iter().map(ItemStack::count).collect();
                assert_eq!(over, dropped);
                let now = s.level().slots(DEPOT, slots).unwrap();
                let now: Vec<(usize, u32)> = (now.iter().enumerate())
                    .filter_map(|(i, st)| Some((i, st.as_ref()?.count())))
                    .collect();
                assert_eq!(now, lie);
            }
        });
    }

    fn fills(item: &str, result: Option<Output>) {
        recipes::add_test_filling([Filling {
            item: item.to_owned(),
            fluid: Ingredient::Fluid(Fluid::Tea),
            amount: 100,
            result,
        }]);
    }

    /// `FillingRecipe.rollResults`: the whole count of a result is made, and one that isn't made
    /// uses the item and the fluid up; on a belt as on a depot.
    #[test]
    fn a_spout_makes_a_results_count_or_nothing() {
        fluids("a_spout_makes_a_results_count_or_nothing", |s| {
            let many = Output {
                count: 70,
                ..Output::one(GRASS)
            };
            fills(DIRT, Some(many));
            fills(HONEY, None);
            for n in [1, 3] {
                set_spout(Fluid::Tea);
                let dirt = s.stack(DIRT, n);
                let (made, rest) = over_a_depot(s, &dirt).unwrap();
                // More than one stack: one alone holds the first and drops the rest.
                let counts: Vec<u32> = made.iter().map(ItemStack::count).collect();
                assert_eq!(counts, if n == 1 { vec![64] } else { vec![64, 6] });
                assert_eq!(s.dropped.drain(..).count(), usize::from(n == 1));
                assert_eq!(rest.map_or(0, |r| r.count()), n - 1);
                set_spout(Fluid::Tea);
                let mut item = belt::Item::new(DIRT, n as u8, 0, false);
                let made = commit(s, &mut item);
                let belt::Process::Convert { outputs, .. } = made else {
                    panic!("{made:?}");
                };
                assert_eq!((outputs.len(), outputs[0].count), (1, 70));

                // Nothing made: one is used up, what is left stays held.
                set_spout(Fluid::Tea);
                let honey = s.stack(HONEY, n);
                let (made, rest) = over_a_depot(s, &honey).unwrap();
                assert!(made.is_empty(), "{made:?}");
                assert_eq!(rest.map_or(0, |r| r.count()), n - 1);
                assert_eq!(left(), 900);
                let held = with_world(|w| w.dims[0].depots[&DEPOT]).unwrap();
                assert_eq!(held.is_some_and(|h| h.locked), n > 1);
                set_spout(Fluid::Tea);
                let mut item = belt::Item::new(HONEY, n as u8, 0, false);
                item.position = 0.5;
                let made = commit(s, &mut item);
                if n == 1 {
                    assert_eq!(made, belt::Process::Remove);
                } else {
                    assert_eq!((made, item.count), (belt::Process::Hold, 2));
                }
                assert_eq!((left(), item.position), (900, 0.5));
            }
        });
    }

    /// `GenericItemFilling` knows no `create:filling` recipe: a click on a tank or a basin fills
    /// bottles and buckets alone, and emptying rolls what is left.
    #[test]
    fn filling_recipes_are_the_spouts_alone() {
        use super::super::clicks;
        fluids("filling_recipes_are_the_spouts_alone", |s| {
            fills(BOTTLE, Some(Output::one(HONEY)));
            assert!(clicks::can_be_filled(BOTTLE) && clicks::can_be_filled(BUCKET));
            assert!(!clicks::can_be_filled(DIRT));
            assert_eq!(clicks::filling(DIRT, Fluid::Lava), None);
            assert_eq!(clicks::filling(BOTTLE, Fluid::Honey), None);
            let tea = Some((250, "create:builders_tea".to_owned()));
            assert_eq!(clicks::filling(BOTTLE, Fluid::Tea), tea);
            let left = |s: &mut TestServer, leftover| {
                let e = create_engine::drain::Emptying {
                    fluid: Fluid::Tea,
                    amount: 1,
                    leftover,
                };
                clicks::left_of(&mut s.level(), &e).map(|s| s.count())
            };
            let two = Output {
                count: 2,
                ..Output::one(DIRT)
            };
            assert_eq!(left(s, Some(two)), Some(2));
            assert_eq!(left(s, None), None);
        });
    }

    /// The spout's fill of `item`, at the cycle's commit tick.
    fn commit(s: &mut TestServer, item: &mut belt::Item) -> belt::Process {
        with_world(|w| w.dims[0].spouts.get_mut(&SPOUT).unwrap().processing = 5);
        spout_on_belt(&mut s.level(), SPOUT, item, true).unwrap()
    }

    /// `FillingBySpout.fillItem`: a recipe and a bottle or bucket look at the item alone and make
    /// a new stack, and what stays held keeps its data; on a belt as on a depot.
    #[test]
    fn a_spout_fills_items_with_data_as_plain_ones() {
        fluids("a_spout_fills_items_with_data_as_plain_ones", |s| {
            let mut worn = s.stack(CHESTPLATE, 1);
            worn.set_damage(7);
            let dyed_and_enchanted = testing::stack(s, &testing::chestplate());
            let swiftness = Potion::of("minecraft:swiftness", Bottle::Regular).unwrap();
            let potion = |s: &TestServer, name: &str| {
                let key = create_engine::tank::potion_item(POTION, name);
                crate::glue::logistics::items::stack_of(s, &key, 1).unwrap()
            };
            let (water_bottle, swift_bottle) = (
                potion(s, "minecraft:water"),
                potion(s, "minecraft:swiftness"),
            );
            let grass = s.stack(GRASS, 1);
            let bucket = s.stack("minecraft:water_bucket", 1);
            for (stack, fluid, becomes, used) in [
                (worn, Fluid::Lava, &grass, 100),
                (dyed_and_enchanted, Fluid::Lava, &grass, 100),
                (named(s, DIRT, 1), Fluid::Lava, &grass, 100),
                (named(s, DIRT, 3), Fluid::Lava, &grass, 100),
                (swift_bottle.clone(), Fluid::Lava, &grass, 100),
                (named(s, BOTTLE, 1), Fluid::Water, &water_bottle, 250),
                (named(s, BOTTLE, 3), Fluid::Water, &water_bottle, 250),
                (
                    named(s, BOTTLE, 2),
                    Fluid::Potion(swiftness),
                    &swift_bottle,
                    250,
                ),
                (named(s, BUCKET, 2), Fluid::Water, &bucket, 1000),
            ] {
                let rest = with_count(&stack, stack.count() - 1);
                let want = Some((vec![becomes.clone()], rest));
                set_spout(fluid);
                assert_eq!(over_a_belt(s, &stack), want, "belt {stack:?}");
                assert_eq!(left(), 1000 - used);
                set_spout(fluid);
                assert_eq!(over_a_depot(s, &stack), want, "depot {stack:?}");
                assert_eq!(left(), 1000 - used);
            }
            set_spout(Fluid::Water);
            let named_dirt = named(s, DIRT, 1);
            assert_eq!(over_a_belt(s, &named_dirt), None);
            assert_eq!(left(), 1000);
        });
    }

    /// A fill of a recipe and of a sequenced assembly: past an unknown item in an output, and one
    /// the depot refuses leaves the fluid in the spout.
    #[test]
    fn a_spout_spends_its_fluid_only_for_a_fill_done() {
        fluids("a_spout_spends_its_fluid_only_for_a_fill_done", |s| {
            use create_engine::sequenced::{Assembly, Step};
            let step = Step {
                kind: "create:filling".into(),
                with: None,
                fluid: Some((Fluid::Lava.key().to_string(), 100)),
                keep_held: false,
                time: 0,
                made: None,
            };
            let assembly = Assembly {
                id: "test:assembly".into(),
                ingredient: vec![HONEY.into()],
                transitional: GRASS.into(),
                steps: vec![step.clone(), step],
                loops: 1,
                results: Vec::new(),
            };
            recipes::add_test_sequenced(assembly);
            s.unknown_slots.insert((DEPOT, 1));
            for (id, refused) in [(DIRT, true), (DIRT, false), (HONEY, true), (HONEY, false)] {
                set_spout(Fluid::Lava);
                s.put_slot(DEPOT, 0, Some(s.stack(id, 3)));
                s.put_slot(DEPOT, 2, None);
                s.refuse_slots = refused.then_some(DEPOT).into_iter().collect();
                let held = create_engine::depot::Held::new(0, false);
                with_world(|w| w.dims[0].depots.insert(DEPOT, Some(held)));
                for _ in 0..17 {
                    spout_on_depot(&mut s.level(), DEPOT);
                    with_world(|w| w.tick_spout(0, SPOUT));
                }
                let count = |s: &mut TestServer, i| s.level().slot(DEPOT, i).map(|s| s.count());
                let now = (left(), count(s, 0), count(s, 2));
                let done = if refused {
                    (1000, Some(3), None)
                } else {
                    (900, Some(2), Some(1))
                };
                assert_eq!(now, done, "{id}, refused {refused}");
                assert!(s.unknown_slots.contains(&(DEPOT, 1)), "{id}");
                assert!(s.dropped_stacks.is_empty(), "{id}");
            }
        });
    }

    /// `FillingBySpout`: the first assembly whose step the tank holds enough for, then the spout's
    /// own recipes; an empty spout holds the item for any of them, and one with too little of a
    /// step's fluid holds what it has no recipe of its own for.
    #[test]
    fn a_spout_fills_the_first_assembly_it_has_the_fluid_for() {
        fluids(
            "a_spout_fills_the_first_assembly_it_has_the_fluid_for",
            |s| {
                use create_engine::sequenced::{Assembly, Step};
                // Dirt is grass by the spout's own recipe, with 100 of lava.
                for (id, fluid, amount) in [
                    ("test:water", Fluid::Water, 300),
                    ("test:lava", Fluid::Lava, 500),
                ] {
                    let step = Step {
                        kind: "create:filling".into(),
                        with: None,
                        fluid: Some((fluid.key().to_string(), amount)),
                        keep_held: false,
                        time: 0,
                        made: None,
                    };
                    recipes::add_test_sequenced(Assembly {
                        id: id.into(),
                        ingredient: vec![DIRT.into(), HONEY.into()],
                        transitional: BOTTLE.into(),
                        steps: vec![step.clone(), step],
                        loops: 1,
                        results: Vec::new(),
                    });
                }
                let tank = |fluid| {
                    let spout = spout::Spout {
                        fluid,
                        ..Default::default()
                    };
                    with_world(|w| w.dims[0].spouts.insert(SPOUT, spout));
                };
                let run: [fn(&mut TestServer, &ItemStack) -> _; 2] = [over_a_belt, over_a_depot];
                for over in run {
                    for (item, fluid, amount, assembly, left_over) in [
                        (DIRT, Fluid::Water, 1000, Some("test:water"), Some(700)),
                        (DIRT, Fluid::Lava, 500, Some("test:lava"), Some(0)),
                        // Too little for the step: its own recipe.
                        (DIRT, Fluid::Lava, 499, None, Some(399)),
                        (HONEY, Fluid::Milk, 1000, None, None),
                    ] {
                        tank(Some((fluid, amount)));
                        let dirt = s.stack(item, 2);
                        let made = over(s, &dirt);
                        let case = format!("{item}, {amount} of {fluid:?}");
                        assert_eq!(left(), left_over.unwrap_or(amount), "{case}");
                        let Some((out, _)) = made else {
                            assert_eq!(left_over, None, "{case}");
                            continue;
                        };
                        let at = stacks::sequenced_progress(&out[0]).map(|p| p.id);
                        assert_eq!(at.as_deref(), assembly, "{case}");
                        let id = stacks::id(s, &out[0]);
                        assert_eq!(
                            id,
                            if assembly.is_some() { BOTTLE } else { GRASS },
                            "{case}"
                        );
                    }
                }
                for (fluid, amount) in [(Fluid::Lava, 499), (Fluid::Water, 299)] {
                    tank(Some((fluid, amount)));
                    let honey = s.stack(HONEY, 2);
                    assert!(over_a_depot(s, &honey).is_none(), "{amount} of {fluid:?}");
                    assert_eq!(left(), amount);
                }
                let mut item = belt::Item::new(HONEY, 1, 0, false);
                for (fluid, waits) in [
                    (None, true),
                    (Some((Fluid::Lava, 499)), true),
                    (Some((Fluid::Water, 1)), true),
                    (Some((Fluid::Milk, 1000)), false),
                ] {
                    tank(fluid);
                    let expected = match waits {
                        true => belt::Process::Hold,
                        false => belt::Process::Pass,
                    };
                    for locked in [false, true] {
                        let held = spout_on_belt(&mut s.level(), SPOUT, &mut item, locked);
                        assert_eq!(held, Some(expected.clone()), "{fluid:?}, held {locked}");
                    }
                }
            },
        );
    }

    /// `GenericItemEmptying.emptyItem` looks at the item alone too.
    #[test]
    fn a_drain_empties_items_with_data_as_plain_ones() {
        fluids("a_drain_empties_items_with_data_as_plain_ones", |s| {
            for (id, fluid, amount, becomes) in [
                ("minecraft:water_bucket", Fluid::Water, 1000, Some(BUCKET)),
                ("minecraft:honey_bottle", Fluid::Honey, 250, None),
            ] {
                let name = key_of(s, &named(s, id, 1));
                with_world(|w| w.dims[0].drains.insert(DRAIN, Default::default()));
                let left = insert_into_drain(&mut s.level(), DRAIN, Dir::East, &name, 3);
                assert_eq!(left, Some(2), "one at a time");
                for _ in 0..20 {
                    tick_drain(&mut s.level(), DRAIN);
                }
                let d = with_world(|w| w.dims[0].drains[&DRAIN].clone()).unwrap();
                assert_eq!(d.fluid, Some((fluid, amount)));
                assert_eq!(d.held.map(|h| h.item).as_deref(), becomes);
            }
        });
    }

    /// #1615: `GenericItemFilling` fills whatever tells it takes the fluid, one of a stack at a
    /// time, with as much as it takes.
    #[test]
    fn a_spout_fills_another_mods_fluid_items() {
        fluids("a_spout_fills_another_mods_fluid_items", |s| {
            know(s);
            let empty = |s: &TestServer, n| s.stack(CANISTER, n);
            let lava = |s: &TestServer, n| filled(s, CANISTER, 1, "minecraft:lava", n);
            let water = filled(s, CANISTER, 1, "minecraft:water", 300);
            let part = filled(s, CANISTER, 3, "minecraft:lava", 3700);
            for (stack, made, rest, over) in [
                (empty(s, 1), lava(s, 1000), None, 0),
                (empty(s, 3), lava(s, 1000), Some(empty(s, 2)), 0),
                (part.clone(), lava(s, 4000), with_count(&part, 2), 700),
            ] {
                for over_one in [over_a_belt, over_a_depot] {
                    set_spout(Fluid::Lava);
                    let done = over_one(s, &stack);
                    assert_eq!(done, Some((vec![made.clone()], rest.clone())), "{stack:?}");
                    assert_eq!(left(), over, "{stack:?}");
                }
            }
            for stack in [water, lava(s, 4000)] {
                for over_one in [over_a_belt, over_a_depot] {
                    set_spout(Fluid::Lava);
                    assert_eq!(over_one(s, &stack), None, "{stack:?}");
                    assert_eq!(left(), 1000, "{stack:?}");
                }
            }
        });
    }

    /// `canItemBeFilled` under an empty spout: a tank with room.
    #[test]
    fn an_empty_spout_holds_a_canister_with_room() {
        fluids("an_empty_spout_holds_a_canister_with_room", |s| {
            know(s);
            with_world(|w| w.dims[0].spouts.insert(SPOUT, spout::Spout::default()));
            for (amount, held) in [(0, true), (3999, true), (4000, false)] {
                let stack = match amount {
                    0 => s.stack(CANISTER, 1),
                    n => filled(s, CANISTER, 1, "minecraft:lava", n),
                };
                let mut item = belt::Item::new(key_of(s, &stack), 1, 0, false);
                let does = spout_on_belt(&mut s.level(), SPOUT, &mut item, false).unwrap();
                assert_eq!(does == belt::Process::Hold, held, "{amount}");
                s.put_slot(DEPOT, 0, Some(stack));
                let on = create_engine::depot::Held::new(0, false);
                with_world(|w| w.dims[0].depots.insert(DEPOT, Some(on)));
                spout_on_depot(&mut s.level(), DEPOT);
                let locked = with_world(|w| w.dims[0].depots[&DEPOT].unwrap().locked);
                assert_eq!(locked, Some(held), "{amount}");
            }
        });
    }

    #[test]
    fn a_fluid_item_that_panics_under_a_spout_passes() {
        use crate::glue::addon_calls::Role;
        fluids("a_fluid_item_that_panics_under_a_spout_passes", |s| {
            know(s);
            let bomb = s.stack(BOMB, 2);
            set_spout(Fluid::Lava);
            assert_eq!(over_a_belt(s, &bomb), None);
            assert_eq!(left(), 1000);
            assert!(Role::FluidItem.dropped(BOMB));
            assert_eq!(over_a_depot(s, &bomb), None);
            assert_eq!(s.level().slot(DEPOT, 0), Some(bomb));
        });
    }

    /// `FluidHelper.tryFillItemFromBE`: by hand from a basin and a creative tank.
    #[test]
    fn a_click_fills_another_mods_fluid_item() {
        const PLAYER: u128 = 0xA11CE;
        fluids("a_click_fills_another_mods_fluid_item", |s| {
            use super::super::clicks::filled as by_hand;
            know(s);
            s.join(PLAYER);
            let three = s.stack(CANISTER, 3);
            let lava = |s: &TestServer, n| Some(filled(s, CANISTER, 1, "minecraft:lava", n));
            for (have, need) in [(700, 700), (9000, 4000), (u32::MAX, 4000)] {
                let made = by_hand(&mut s.level(), CANISTER, &three, Fluid::Lava, have);
                assert_eq!(made, Some((need, lava(s, need as i32))));
            }
            let full = lava(s, 4000).unwrap();
            assert_eq!(
                by_hand(&mut s.level(), CANISTER, &full, Fluid::Lava, 9),
                None
            );
            let bucket = s.stack(BUCKET, 1);
            assert_eq!(
                by_hand(&mut s.level(), BUCKET, &bucket, Fluid::Water, 999),
                None
            );
            const BASIN: [i32; 3] = [8, 64, 0];
            s.container(BASIN, "create:basin", create_engine::basin::SLOTS);
            let mut tanks = create_engine::basin::Tanks::default();
            tanks.output[0] = Some((Fluid::Lava, 700));
            tanks.input[0] = Some((Fluid::Water, 500));
            with_world(|w| w.set_basin_fluids(0, BASIN, tanks));
            s.act(PLAYER, Some(&three));
            let player = s.players().acting_player().unwrap();
            let hand = crate::platform::Hand::Main;
            let used = crate::glue::processing::basin::use_basin(
                &mut s.level(),
                BASIN,
                player,
                hand,
                Some(&three),
            );
            assert!(used);
            tanks.output[0] = None;
            assert_eq!(crate::glue::processing::basin::basin_tanks(0, BASIN), tanks);
            let has = [(CANISTER.to_owned(), 2), (CANISTER.to_owned(), 1)];
            assert_eq!(s.carried(PLAYER), has);
        });
    }
}
