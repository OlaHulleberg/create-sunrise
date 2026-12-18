//! The block breakers and the saw: the mechanical drill and saw breaking the block in front
//! (`BlockBreakingKineticBlockEntity`), the saw facing up cutting what lands on it
//! (`SawBlockEntity`), and both hurting what walks into them (`entityInside`), with vanilla's
//! Create's `mechanical_saw` and `mechanical_drill` damage types.

use super::{recipes, stacks};
use crate::glue::finite_f32;
use crate::glue::logistics::{insert_into_from, random_angle, upright};
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{Compound, HostBlockStates, ItemStack, Tag};
use create_engine::kinetics::{Axis, Dir};
use create_engine::processing::{Recipe, Rng};
use create_engine::saw::{self, Step};
use create_engine::{Block, belt, drill, sequenced, tree};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    /// Entities inside a saw or drill this tick (dimension, block, entity), for the level's tick.
    static BLADES: RefCell<Vec<(usize, [i32; 3], u32)>> = const { RefCell::new(Vec::new()) };
    /// Each saw's `recipeIndex` while it holds nothing (an empty saw keeps no other state).
    static SAW_INDEX: RefCell<HashMap<(usize, [i32; 3]), usize>> = RefCell::new(HashMap::new());
    /// Each cutting saw's `recipeDuration`, which its clients are told.
    static SAW_DURATION: RefCell<HashMap<(usize, [i32; 3]), f32>> = RefCell::new(HashMap::new());
    /// The speed each saw holding items had when its clients were last told of them.
    static SAW_SPEED: RefCell<HashMap<(usize, [i32; 3]), f32>> = RefCell::new(HashMap::new());
}

/// Forgets what was kept for the world.
pub fn clear() {
    BLADES.with_borrow_mut(Vec::clear);
    SAW_INDEX.with_borrow_mut(HashMap::clear);
    SAW_DURATION.with_borrow_mut(HashMap::clear);
    SAW_SPEED.with_borrow_mut(HashMap::clear);
}

/// The cracks of the breakers that went since the last tick (`invalidate`).
pub fn clear_cracks(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let cracks =
        with_world(|w| std::mem::take(&mut w.dims[dim].breaker_cracks)).unwrap_or_default();
    for (breaker, at) in cracks {
        lv.level
            .set_break_progress(&mut *lv.host, breaker_id(breaker), at, -1);
    }
}

/// `DrillBlockEntity.tick` at the drill's turn in the level's block-entity order.
pub(crate) fn drill_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    breaker_turn(lv, pos);
}

/// `BlockBreakingKineticBlockEntity.tick`, after the walk's `KineticBlockEntity.tick`: it looks
/// at the block in front in steps (`isBreakable`: not air, a fluid, unbreakable or
/// `create:non_breakable`; for a saw also `isSawable`), its cracks showing
/// (`destroyBlockProgress`), its drops left in its middle; a saw fells what stood on it
/// (`TreeCutter`) and breaks only facing sideways (`shouldRun`).
fn breaker_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some((block, facing)) = lv.info(pos).and_then(|(b, i)| Some((b, i.facing?))) else {
        return;
    };
    let saw = block == Block::MechanicalSaw;
    let should_run = !saw || facing.axis() != Axis::Y;
    let speed = lv.speed(pos);
    let at = super::step(pos, facing, 1);
    let looks = with_world(|w| {
        w.dims[dim].drills.get_mut(&pos).map(|d| {
            // `SawBlockEntity.tick` re-arms before its `super.tick()`, which cannot see it.
            if saw {
                d.rearm(should_run);
            }
            d.tick(speed, should_run, at)
        })
    })
    .flatten();
    if looks != Some(true) {
        return;
    }
    let hardness = target(lv, at, saw);
    let step = with_world(|w| {
        w.dims[dim]
            .drills
            .get_mut(&pos)
            .map(|d| d.look(speed, hardness))
    })
    .flatten();
    let breaker = breaker_id(pos);
    match step {
        None | Some(drill::Step::Wait) => {}
        Some(drill::Step::Progress(stage)) => {
            lv.level
                .set_break_progress(&mut *lv.host, breaker, at, stage);
        }
        Some(drill::Step::Reset) => {
            lv.level.set_break_progress(&mut *lv.host, breaker, at, -1);
        }
        Some(drill::Step::Broken) => {
            let broken = cell(lv, at);
            // `onBlockBroken`: the drops left at the block's middle, standing still.
            let centre = at.map(|v| f64::from(v) + 0.5);
            for s in destroy_collect(lv, at) {
                lv.spawn_stack(centre, s, [0.0; 3]);
            }
            if saw {
                fell(lv, pos, at, broken);
            }
            // The blocks that went arm this drill too (`DrillBlock.neighborChanged`): its
            // rest comes after them.
            with_world(|w| {
                if let Some(d) = w.dims[dim].drills.get_mut(&pos) {
                    d.rest();
                }
            });
            lv.level.set_break_progress(&mut *lv.host, breaker, at, -1);
        }
    }
}

/// `canBreak` for the block at `at`: None for what `isBreakable` refuses (air, a fluid,
/// unbreakable or `create:non_breakable`) and a saw for what `isSawable` refuses; else its
/// `getDestroySpeed`.
fn target(lv: &ServerLevel<'_>, at: [i32; 3], saw: bool) -> Option<f32> {
    let fluid = lv
        .level
        .fluid_state(&*lv.host, at)
        .is_some_and(|f| f.amount > 0)
        && lv.replaceable(at);
    if lv.is_air(at)
        || fluid
        || lv.block_tagged(at, "create:non_breakable")
        || (saw && !sawable(lv, at))
    {
        return None;
    }
    lv.block_state(at)
        .and_then(|s| lv.host.block_states().destroy_speed(s))
        .and_then(drill::breakable)
}

/// A machine's stable negative breaker id for its cracks (`NEXT_BREAKER_ID` in Create).
fn breaker_id(pos: [i32; 3]) -> i32 {
    let h = (pos[0].wrapping_mul(73_856_093) ^ pos[1].wrapping_mul(19_349_663))
        ^ pos[2].wrapping_mul(83_492_791);
    -((h & 0x3fff_ffff) + 1)
}

/// Breaks the block at `at` with its drops, which come back rather than falling as items.
fn destroy_collect(lv: &mut ServerLevel<'_>, at: [i32; 3]) -> Vec<ItemStack> {
    lv.level
        .destroy_block(&mut *lv.host, at, true, None, None, true)
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// `SawBlockEntity.isSawable`: logs, leaves, roots, bamboo, cactus, sugar cane, kelp, chorus
/// plants and `create:solid_crops` (pumpkins, melons); not saplings.
fn sawable(lv: &ServerLevel<'_>, at: [i32; 3]) -> bool {
    if lv.block_tagged(at, "minecraft:saplings") {
        return false;
    }
    let c = cell(lv, at);
    c.log
        || c.root
        || c.vertical
        || lv.block_tagged(at, "minecraft:leaves")
        || lv.block_tagged(at, "create:solid_crops")
        || lv.block_name(at).as_deref() == Some("minecraft:chorus_plant")
}

/// What `TreeCutter` reads of the block at `p`.
fn cell(lv: &ServerLevel<'_>, p: [i32; 3]) -> tree::Cell {
    let name = lv.block_name(p).unwrap_or_default();
    let leaf = if name == "minecraft:scaffolding" {
        None
    } else {
        lv.property(p, "distance").and_then(|d| d.parse().ok())
    };
    tree::Cell {
        log: lv.block_tagged(p, "minecraft:logs")
            || lv.block_tagged(p, "create:slimy_logs")
            || name == "minecraft:mushroom_stem",
        root: lv.block_tagged(p, "create:roots"),
        leaf,
        vertical: matches!(
            name.as_str(),
            "minecraft:bamboo"
                | "minecraft:cactus"
                | "minecraft:sugar_cane"
                | "minecraft:kelp_plant"
                | "minecraft:kelp"
        ),
        chorus: matches!(
            name.as_str(),
            "minecraft:chorus_plant" | "minecraft:chorus_flower"
        ),
        attachment: lv.block_tagged(p, "create:tree_attachments"),
        non_decaying: match name.as_str() {
            "minecraft:red_mushroom_block" => 2,
            "minecraft:brown_mushroom_block"
            | "minecraft:weeping_vines"
            | "minecraft:weeping_vines_plant" => 3,
            _ if lv.block_tagged(p, "minecraft:wart_blocks") => 3,
            _ => -1,
        },
    }
}

/// `TreeCutter.findTree(..).destroyBlocks(.., dropItemFromCutTree)`: what stood on the block the
/// saw at `saw` cut at `at` falls, each block's drops flying on from its middle the way the saw
/// faces, the faster the farther it was.
fn fell(lv: &mut ServerLevel<'_>, saw: [i32; 3], at: [i32; 3], broken: tree::Cell) {
    let (min_y, height) = lv.level.height(&*lv.host).unwrap_or((-64, 384));
    let top = min_y + height;
    let found = tree::find(at, broken, height, |p| {
        if p[1] < min_y || p[1] >= top || !lv.is_loaded(p) {
            return tree::Cell {
                non_decaying: -1,
                ..tree::Cell::default()
            };
        }
        cell(lv, p)
    });
    let push = [at[0] - saw[0], at[1] - saw[1], at[2] - saw[2]].map(f64::from);
    for (p, _) in found.blocks() {
        if lv.is_air(p) {
            continue;
        }
        let distance = (0..3)
            .map(|i| f64::from(p[i] - at[i]).powi(2))
            .sum::<f64>()
            .sqrt();
        let centre = p.map(|v| f64::from(v) + 0.5);
        let v = push.map(|c| c * distance / 20.0);
        for s in destroy_collect(lv, p) {
            lv.spawn_stack(centre, s, v);
        }
    }
}

/// `SawBlock.updateEntityAfterFallOn` and `SawBlockEntity.insertItem` for an item landing on a
/// turning saw facing up, while it holds nothing: it takes one (`ProcessingInventory`'s slot
/// limit without `bulkCutting`, which is off by default); `stack` keeps what is left.
pub fn saw_take(lv: &mut ServerLevel<'_>, pos: [i32; 3], stack: &mut Option<ItemStack>) {
    if lv.info(pos).and_then(|(_, i)| i.facing) != Some(Dir::Up) || lv.speed(pos) == 0.0 {
        return;
    }
    let Some(s) = stack.as_ref() else {
        return;
    };
    let item = stacks::id(&*lv.host, s);
    let progress = stacks::sequenced_progress(s);
    if saw_put(lv, pos, &item, progress) {
        *stack = stack.take().and_then(|s| s.shrink(1));
    }
}

/// One `item` (a sequenced assembly's `progress` with it) into the saw at `pos` while it holds
/// nothing (`ProcessingInventory.insertItem` into slot 0), its cut started at once (`start`, the
/// inventory's callback). Whether it took it.
pub fn saw_put(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    item: &str,
    progress: Option<create_engine::sequenced::Progress>,
) -> bool {
    if !take_in(lv, pos, item, progress) {
        return false;
    }
    let dim = lv.dim;
    with_world(|w| w.mark_unsaved(dim, pos));
    show_saw(lv, pos);
    true
}

/// [`saw_put`] told to no one: in a host transaction clients and saves hear of it at the
/// commit ([`committed`]).
fn take_in(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    item: &str,
    progress: Option<create_engine::sequenced::Progress>,
) -> bool {
    let dim = lv.dim;
    let mut s = with_world(|w| w.dims[dim].saws.get(&pos).cloned())
        .flatten()
        .unwrap_or_default();
    if !s.slots.is_empty() {
        return false;
    }
    // `recipeIndex` stays with the saw between items.
    s.index = SAW_INDEX.with_borrow(|m| m.get(&(dim, pos)).copied().unwrap_or(0));
    s.progress = progress;
    let up = lv.info(pos).and_then(|(_, i)| i.facing) == Some(Dir::Up);
    let list = if up {
        cuts(lv, pos, &s, item)
    } else {
        Vec::new()
    };
    s.insert(0, item, &list.iter().collect::<Vec<_>>(), up);
    if up {
        SAW_DURATION.with_borrow_mut(|m| m.insert((dim, pos), s.remaining));
    }
    with_world(|w| w.tx_set_saw(dim, pos, s));
    true
}

/// The saw at `pos`'s `recipeDuration` as the glue keeps it.
pub(crate) fn duration(dim: usize, pos: [i32; 3]) -> Option<f32> {
    SAW_DURATION.with_borrow(|m| m.get(&(dim, pos)).copied())
}

/// The saw at `pos`'s `recipeDuration` put back as a transaction found it.
pub(crate) fn set_duration(dim: usize, pos: [i32; 3], duration: Option<f32>) {
    SAW_DURATION.with_borrow_mut(|m| match duration {
        Some(d) => m.insert((dim, pos), d),
        None => m.remove(&(dim, pos)),
    });
}

/// The outermost transaction changed the saw at `pos`: its clients see it (`sendData`).
pub(crate) fn committed(host: &mut dyn crate::platform::ServerHost, dim: usize, pos: [i32; 3]) {
    let Some(dimension) = crate::glue::world::level_id(dim) else {
        return;
    };
    if let Some(mut lv) = ServerLevel::new(host, &dimension) {
        show_saw(&mut lv, pos);
    }
}

/// The saw's `ITEMS` handler (`SawBlockEntity.registerCapabilities`: its `ProcessingInventory`
/// on every side but its bottom): one item into slot 0 while it holds nothing (`saw_put`),
/// nothing out (`extractItem` gives nothing). The insert goes straight to the engine's saw under
/// its [`StoreJournal`](crate::glue::journal::StoreJournal).
pub struct SawItems {
    pub dimension: String,
    pub dim: usize,
    pub pos: [i32; 3],
}

impl SawItems {
    fn slot(&self, index: usize) -> Option<(String, u8)> {
        with_world(|w| {
            let s = w.dims[self.dim].saws.get(&self.pos)?;
            // Results sit after the input's slot 0 in Create's inventory.
            let i = if s.applied {
                index.checked_sub(1)?
            } else {
                index
            };
            s.slots.get(i).cloned()
        })
        .flatten()
    }

    fn empty(&self) -> bool {
        with_world(|w| {
            w.dims[self.dim]
                .saws
                .get(&self.pos)
                .is_none_or(|s| s.slots.is_empty())
        })
        .unwrap_or(false)
    }
}

impl crate::platform::ResourceHandler<crate::platform::ItemResource> for SawItems {
    fn size(&self, _host: &mut dyn crate::platform::ServerHost) -> usize {
        32
    }
    fn resource(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        index: usize,
    ) -> Option<crate::platform::ItemResource> {
        let (item, n) = self.slot(index)?;
        stacks::stack(&*host, &item, u32::from(n)).map(|s| crate::platform::ItemResource::of(&s))
    }
    fn amount(&self, _host: &mut dyn crate::platform::ServerHost, index: usize) -> u32 {
        self.slot(index).map_or(0, |(_, n)| u32::from(n))
    }
    /// `withSlotLimit(!bulkCutting)`: one item a slot.
    fn capacity(
        &self,
        _host: &mut dyn crate::platform::ServerHost,
        _index: usize,
        _resource: Option<&crate::platform::ItemResource>,
    ) -> u32 {
        1
    }
    fn is_valid(
        &self,
        _host: &mut dyn crate::platform::ServerHost,
        index: usize,
        _resource: &crate::platform::ItemResource,
    ) -> bool {
        index == 0 && self.empty()
    }
    fn insert_at(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        tx: &crate::platform::TransactionContext,
        index: usize,
        resource: &crate::platform::ItemResource,
        amount: u32,
    ) -> Result<u32, crate::platform::TransactionError<crate::platform::Overanswered>> {
        let stack = resource.as_stack();
        if index != 0 || amount == 0 || stack.damage() != 0 || !self.empty() {
            return Ok(0);
        }
        let progress = stacks::sequenced_progress(stack);
        // The engine keeps items by id, but for a sequenced assembly's progress.
        if stack.components().is_some() && progress.is_none() {
            return Ok(0);
        }
        let item = stacks::id(&*host, stack);
        crate::glue::journal::StoreJournal::enlist(
            host,
            tx,
            self.dim,
            create_engine::journal::Store::Saw,
            self.pos,
        )?;
        let Some(mut lv) = ServerLevel::new(host, &self.dimension) else {
            return Ok(0);
        };
        Ok(u32::from(take_in(&mut lv, self.pos, &item, progress)))
    }
    fn extract_at(
        &self,
        _host: &mut dyn crate::platform::ServerHost,
        _tx: &crate::platform::TransactionContext,
        _index: usize,
        _resource: &crate::platform::ItemResource,
        _amount: u32,
    ) -> Result<u32, crate::platform::TransactionError<crate::platform::Overanswered>> {
        Ok(0)
    }
}

/// `SawBlockEntity.tick` at the saw's turn in the level's block-entity order: its breaking
/// (`BlockBreakingKineticBlockEntity.tick`), then the items it holds.
pub fn saw_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    breaker_turn(lv, pos);
    if !recipes::ready() || with_world(|w| w.dims[lv.dim].saws.contains_key(&pos)) != Some(true) {
        return;
    }
    let Some(step) = tick_saw(lv, pos) else {
        return;
    };
    let dim = lv.dim;
    // Its clients run its time on at its speed, so they are told again when that changes; an
    // empty one has nothing to tell.
    let told = SAW_SPEED.with_borrow(|m| m.get(&(dim, pos)).copied());
    let holds = || {
        with_world(|w| {
            w.dims[dim]
                .saws
                .get(&pos)
                .is_some_and(|s| !s.slots.is_empty())
        })
    };
    if step != Step::Wait {
        with_world(|w| w.mark_unsaved(dim, pos));
    } else if told == Some(lv.speed(pos)) || (told.is_none() && holds() != Some(true)) {
        return;
    }
    show_saw(lv, pos);
}

/// One saw's `tick` (what it did; None when it is gone).
fn tick_saw(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> Option<Step> {
    let dim = lv.dim;
    {
        let (along_first, facing) = lv.info(pos).map(|(_, i)| (i.along_first, i.facing))?;
        // `canProcess`: a saw not facing up keeps what it was given.
        if facing != Some(Dir::Up) {
            return Some(Step::Wait);
        }
        let speed = lv.speed(pos);
        let mut saw = with_world(|w| w.dims[dim].saws.get(&pos).cloned()).flatten()?;
        let item = saw.slots.first().map(|s| s.0.clone()).unwrap_or_default();
        let step = saw.tick(speed);
        match step {
            Step::Wait => {}
            Step::Start => {
                let list = cuts(lv, pos, &saw, &item);
                saw.start(&list.iter().collect::<Vec<_>>());
            }
            Step::Apply => {
                let mut rng = Rng::new(lv.seed_at(pos));
                let filter = super::filtering::filter_at(dim, pos);
                let host = &*lv.host;
                let applied = recipes::with(|r| {
                    if let Some((a, _)) = sequenced::step_for(
                        &r.sequenced,
                        &item,
                        saw.progress.as_ref(),
                        "create:cutting",
                    ) {
                        saw.apply_assembly(a, &mut rng);
                        return true;
                    }
                    let list: Vec<&Recipe> = r
                        .cutting
                        .matching(&item)
                        .into_iter()
                        .map(|i| r.cutting.get(i))
                        .filter(|x| passes(host, filter.as_ref(), x))
                        .collect();
                    let recipe = list.get(saw.index).copied();
                    // The input's crafting remainder comes out with each roll.
                    let left = stacks::remainder(host, &item);
                    saw.apply(
                        recipe,
                        |i: &str| stacks::limit(host, i),
                        &mut rng,
                        left.as_deref(),
                    );
                    !list.is_empty()
                });
                if applied == Some(true) {
                    crate::glue::advancements::award_placer(lv, pos, "saw_processing");
                }
            }
            Step::Out => {
                let m = saw::movement(along_first, speed);
                // `tryExportingToBeltFunnel`: a pulling belt funnel on top facing against the
                // items' way takes them first, a slot a tick; one that takes none of a slot
                // holds the saw.
                let moving = Dir::ALL.into_iter().find(|d| d.offset() == m);
                if let Some(moving) = moving {
                    for i in 0..saw.slots.len() {
                        let (item, count) = saw.slots[i].clone();
                        let Some(stack) = stacks::stack(&*lv.host, &item, u32::from(count)) else {
                            continue;
                        };
                        let Some(left) =
                            crate::glue::logistics::export_up(lv, pos, moving.opposite(), &stack)
                        else {
                            break;
                        };
                        if left == u32::from(count) {
                            return Some(Step::Wait);
                        }
                        if left == 0 {
                            saw.slots.remove(i);
                        } else {
                            saw.slots[i].1 = left.min(255) as u8;
                        }
                        if saw.slots.is_empty() {
                            saw.clear();
                            SAW_INDEX.with_borrow_mut(|m| m.insert((dim, pos), saw.index));
                        }
                        with_world(|w| {
                            if saw.slots.is_empty() {
                                w.dims[dim].saws.remove(&pos);
                            } else {
                                w.dims[dim].saws.insert(pos, saw);
                            }
                        });
                        return Some(Step::Out);
                    }
                }
                // A belt, depot or machine it turns toward takes the results
                // (`DirectBeltInputBehaviour` from that side); what it doesn't take, or all of
                // them while it takes nothing from that side, waits in the saw.
                let next = [pos[0] + m[0], pos[1], pos[2] + m[2]];
                let facing = Dir::ALL.into_iter().find(|d| d.offset() == m);
                let facing = facing.filter(|_| crate::glue::logistics::direct_input_at(lv, next));
                if let Some(facing) = facing {
                    if !crate::glue::logistics::direct_input_accepts(lv, next, facing) {
                        return Some(Step::Wait);
                    }
                    let progress = saw.progress.clone();
                    let transitional = progress
                        .as_ref()
                        .and_then(super::transitional_of)
                        .map(|t| t.0);
                    let mut left = Vec::new();
                    for (item, count) in std::mem::take(&mut saw.slots) {
                        let up = upright(&*lv.host, &item);
                        let mut one = belt::Item::new(&item, count, random_angle(lv, pos), up);
                        if transitional.as_deref() == Some(item.as_str()) {
                            one.progress = progress.clone();
                        }
                        let n = insert_into_from(lv, next, facing, &one, false).unwrap_or(count);
                        if n > 0 {
                            left.push((item, n));
                        }
                    }
                    if left.is_empty() {
                        saw.clear();
                        SAW_INDEX.with_borrow_mut(|m| m.insert((dim, pos), saw.index));
                    } else {
                        saw.slots = left;
                    }
                    with_world(|w| {
                        if saw.slots.is_empty() {
                            w.dims[dim].saws.remove(&pos);
                        } else {
                            w.dims[dim].saws.insert(pos, saw);
                        }
                    });
                    return Some(Step::Out);
                }
                let at = [
                    f64::from(pos[0]) + 0.5 + f64::from(m[0]) * 0.5,
                    f64::from(pos[1]) + 1.0,
                    f64::from(pos[2]) + 0.5 + f64::from(m[2]) * 0.5,
                ];
                let v = [f64::from(m[0]) * 0.0625, 0.125, f64::from(m[2]) * 0.0625];
                let transitional = saw.progress.as_ref().and_then(super::transitional_of);
                for (item, count) in &saw.slots {
                    let Some(mut stack) = stacks::stack(&*lv.host, item, u32::from(*count)) else {
                        continue;
                    };
                    // A transitional item keeps its progress.
                    if let Some((t, p, fraction)) = &transitional
                        && t == item
                    {
                        stacks::set_sequenced_progress(&mut stack, &p.id, p.step, *fraction);
                    }
                    lv.spawn_stack(at, stack, v);
                }
                saw.clear();
            }
        }
        if saw.slots.is_empty() {
            SAW_INDEX.with_borrow_mut(|m| m.insert((dim, pos), saw.index));
        }
        if step == Step::Start {
            // `recipeDuration`: what it starts with.
            SAW_DURATION.with_borrow_mut(|m| m.insert((dim, pos), saw.remaining));
        }
        with_world(|w| {
            if saw.slots.is_empty() {
                w.dims[dim].saws.remove(&pos);
            } else {
                w.dims[dim].saws.insert(pos, saw);
            }
        });
        Some(step)
    }
}

/// `getRecipes` for `item` in the saw at `pos`: a sequenced assembly's cutting step alone, when
/// the item is at one, for its processing time; else its cutting recipes whose first result
/// passes the saw's filter (`outputMatchesFilter`).
fn cuts(lv: &ServerLevel<'_>, pos: [i32; 3], saw: &saw::Saw, item: &str) -> Vec<Recipe> {
    let filter = super::filtering::filter_at(lv.dim, pos);
    let host = &*lv.host;
    recipes::with(|r| {
        if let Some((_, step)) =
            sequenced::step_for(&r.sequenced, item, saw.progress.as_ref(), "create:cutting")
        {
            return vec![Recipe {
                id: String::new(),
                ingredients: Vec::new(),
                results: Vec::new(),
                time: step.time,
            }];
        }
        r.cutting
            .matching(item)
            .into_iter()
            .map(|i| r.cutting.get(i))
            .filter(|x| passes(host, filter.as_ref(), x))
            .cloned()
            .collect()
    })
    .unwrap_or_default()
}

/// `RecipeConditions.outputMatchesFilter`: the saw's filter on a recipe's first result.
fn passes(
    host: &dyn crate::platform::Host,
    f: Option<&create_engine::filter::Filter>,
    r: &Recipe,
) -> bool {
    super::filtering::result_passes(host, f, r.results.first().map(|o| o.item.as_str()), None)
}

/// The key of an upward saw's block entity data its clients draw its items from
/// (`SawRenderer.renderItems`): `Items` (`id`, `count`), `R` its remaining time and `D` its
/// duration when told, `A` whether it has cut them, `S` the game time it was told at.
pub const SAW_KEY: &str = "SawItems";
/// In it, the item of the cut just made (`PlayEvent`), told once for its sound.
pub const CUT: &str = "Cut";
/// With it, the saw that made it: data copied to another tells of no cut there.
pub const CUT_AT: &str = "CutAt";

/// The item the saw at `pos` just cut, of what its [`SAW_KEY`] tells.
pub fn cut_at(shown: &Compound, pos: [i32; 3]) -> Option<String> {
    match (shown.get(&CUT.into()), shown.get(&CUT_AT.into())) {
        (Some(Tag::String(id)), Some(Tag::IntArray(at))) if *at == pos => {
            Some(id.to_string_lossy())
        }
        _ => None,
    }
}

/// Tells the clients of the saw at `pos` what it holds and how far it is (`sendData`).
fn show_saw(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let saw = with_world(|w| w.dims[dim].saws.get(&pos).cloned()).flatten();
    let value = saw.filter(|s| !s.slots.is_empty()).map(|s| {
        let duration = if s.applied {
            20.0
        } else if s.remaining < 0.0 {
            0.0
        } else {
            SAW_DURATION.with_borrow(|m| m.get(&(dim, pos)).copied().unwrap_or(0.0))
        };
        let items = s
            .slots
            .iter()
            .map(|(id, n)| {
                Tag::Compound(Compound::from([
                    ("id".into(), Tag::String(id.as_str().into())),
                    ("count".into(), Tag::Int(i32::from(*n))),
                ]))
            })
            .collect();
        let mut shown = Compound::from([
            ("Items".into(), Tag::List(items)),
            ("R".into(), Tag::Float(s.remaining.to_bits())),
            ("D".into(), Tag::Float(duration.to_bits())),
            ("A".into(), Tag::Byte(i8::from(s.applied))),
            ("S".into(), Tag::Long(lv.game_time())),
        ]);
        if let Some(cut) = &s.cut {
            shown.insert(CUT.into(), Tag::String(cut.as_str().into()));
            shown.insert(CUT_AT.into(), Tag::IntArray(pos.to_vec()));
        }
        Tag::Compound(shown)
    });
    let speed = lv.speed(pos);
    SAW_SPEED.with_borrow_mut(|m| match value {
        Some(_) => m.insert((dim, pos), speed),
        None => m.remove(&(dim, pos)),
    });
    // An empty saw's is taken away (its clients see it absent: `kinetics::synced`).
    super::basin::set_shown(lv, pos, &[(SAW_KEY, value)]);
}

/// `SawBlockEntity.write`'s keys: its `ProcessingInventory` and `recipeIndex`.
pub(super) const INVENTORY: &str = "Inventory";
pub(super) const RECIPE_INDEX: &str = "RecipeIndex";
/// `BlockBreakingKineticBlockEntity.write`'s keys: `destroyProgress`, `ticksUntilNextProgress`
/// and, once the breaker looked, `breakingPos`.
pub(super) const PROGRESS: &str = "Progress";
pub(super) const NEXT_TICK: &str = "NextTick";
pub(super) const BREAKING: &str = "Breaking";

/// The breaker's fields into `out`, as `BlockBreakingKineticBlockEntity.write` saves them.
fn breaker_tag(b: &drill::Breaker, out: &mut Compound) {
    out.insert(PROGRESS.into(), Tag::Int(b.progress));
    out.insert(NEXT_TICK.into(), Tag::Int(b.ticks_until));
    match b.breaking_pos {
        Some(at) => {
            out.insert(BREAKING.into(), Tag::IntArray(at.to_vec()));
        }
        None => {
            out.remove(&BREAKING.into());
        }
    }
}

/// `BlockBreakingKineticBlockEntity.write` of the breakers of column `chunk`.
pub(super) fn save_breakers(
    dim: usize,
    chunk: [i32; 2],
    out: &mut crate::glue::entity_data::Entities,
) {
    let mine = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) == (chunk[0], chunk[1]);
    with_world(|w| {
        for (p, b) in w.dims[dim].drills.iter().filter(|(p, _)| mine(p)) {
            breaker_tag(b, out.entry(*p).or_default());
        }
    });
}

/// The breaker at `pos`'s fields over `fields`, as its block entity saves them.
pub(super) fn live_breaker(dim: usize, pos: [i32; 3], fields: &mut Compound) {
    with_world(|w| {
        if let Some(b) = w.dims[dim].drills.get(&pos) {
            breaker_tag(b, fields);
        }
    });
}

/// `BlockBreakingKineticBlockEntity.read` of `tag`: `Progress`, `NextTick` and `Breaking`.
fn breaker_of(tag: &Compound) -> (i32, i32, Option<[i32; 3]>) {
    let int = |k: &str| match tag.get(&k.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    };
    let breaking = match tag.get(&BREAKING.into()) {
        Some(Tag::IntArray(p)) if p.len() == 3 => Some([p[0], p[1], p[2]]),
        _ => None,
    };
    (int(PROGRESS), int(NEXT_TICK), breaking)
}

/// `BlockBreakingKineticBlockEntity.read`: the breaker at `pos` takes what `tag` saves.
pub(super) fn load_breaker(dim: usize, pos: [i32; 3], tag: &Compound) {
    let (progress, next_tick, breaking) = breaker_of(tag);
    with_world(|w| {
        w.dims[dim]
            .drills
            .entry(pos)
            .or_default()
            .read(progress, next_tick, breaking);
    });
}

/// `ProcessingInventory.serializeNBT` of `s`: its stacks by slot (the input in 0, the results
/// from 1 once cut), the time left and its duration, and whether it has cut them.
fn inventory_tag(s: &saw::Saw, duration: f32) -> Compound {
    let first = usize::from(s.applied);
    let transitional = s.progress.as_ref().and_then(super::transitional_of);
    let items = s
        .slots
        .iter()
        .enumerate()
        .map(|(i, (id, n))| {
            let mut c = Compound::from([
                ("Slot".into(), Tag::Int((first + i) as i32)),
                ("id".into(), Tag::String(id.as_str().into())),
                ("count".into(), Tag::Int(i32::from(*n))),
            ]);
            // The stack in assembly carries its progress: the input before its step, the
            // transitional item after.
            let carries = match &transitional {
                Some((t, _, _)) if s.applied => t == id,
                _ => i == 0 && !s.applied,
            };
            if let Some(p) = s.progress.as_ref().filter(|_| carries) {
                let fraction = transitional.as_ref().map_or(0.0, |t| t.2);
                let components = stacks::sequenced_components(&p.id, p.step, fraction);
                c.insert("components".into(), Tag::Compound(components));
            }
            Tag::Compound(c)
        })
        .collect();
    Compound::from([
        ("Items".into(), Tag::List(items)),
        ("Size".into(), Tag::Int(32)),
        ("ProcessingTime".into(), Tag::Float(s.remaining.to_bits())),
        ("RecipeTime".into(), Tag::Float(duration.to_bits())),
        ("AppliedRecipe".into(), Tag::Byte(i8::from(s.applied))),
    ])
}

/// `SawBlockEntity.write` of the saws of column `chunk` holding items or keeping a recipe
/// index: `Inventory` and `RecipeIndex`.
pub(super) fn save_saws(dim: usize, chunk: [i32; 2], out: &mut crate::glue::entity_data::Entities) {
    let mine = |p: &[i32; 3]| [p[0] >> 4, p[2] >> 4] == chunk;
    let saws: Vec<([i32; 3], saw::Saw)> = with_world(|w| {
        w.dims[dim]
            .saws
            .keys()
            .filter(|p| mine(p))
            .filter_map(|p| Some((*p, w.committed_saw(dim, *p)?.clone())))
            .collect()
    })
    .unwrap_or_default();
    SAW_INDEX.with_borrow(|m| {
        for ((d, p), i) in m {
            if *d == dim && mine(p) && *i != 0 {
                out.entry(*p)
                    .or_default()
                    .insert(RECIPE_INDEX.into(), Tag::Int(*i as i32));
            }
        }
    });
    for (p, s) in saws {
        let duration = recipe_duration(dim, p, &s);
        let e = out.entry(p).or_default();
        e.insert(INVENTORY.into(), Tag::Compound(inventory_tag(&s, duration)));
        e.insert(RECIPE_INDEX.into(), Tag::Int(s.index as i32));
    }
}

/// The saw's `recipeDuration`: 20 once cut, nothing while it waits to start.
fn recipe_duration(dim: usize, pos: [i32; 3], s: &saw::Saw) -> f32 {
    if s.applied {
        20.0
    } else if s.remaining < 0.0 {
        0.0
    } else {
        SAW_DURATION.with_borrow(|m| m.get(&(dim, pos)).copied().unwrap_or(0.0))
    }
}

/// The saw at `pos`'s time left (`remainingTime`), which counts down without a change of its
/// own, over its record's `Inventory`.
pub(super) fn live_saw(dim: usize, pos: [i32; 3], fields: &mut Compound) {
    let remaining = with_world(|w| w.dims[dim].saws.get(&pos).map(|s| s.remaining)).flatten();
    if let Some(r) = remaining {
        crate::glue::entity_data::patch(
            fields,
            INVENTORY,
            "ProcessingTime",
            Tag::Float(r.to_bits()),
        );
    }
}

/// A saw's `recipeIndex` as saved or carried: never negative.
fn recipe_index(i: i32) -> usize {
    i.max(0) as usize
}

/// The saw every path reads (the save loader and the carry path): its `slots`, the time it has
/// `remaining` (negative only as `-1`, waiting; never NaN or infinite, which is `0`, as a
/// missing one), whether it has cut them, its recipe `index` and the assembly it is `progress`
/// of.
pub(super) fn saw_from(
    slots: Vec<(String, u8)>,
    remaining: f32,
    applied: bool,
    index: i32,
    progress: Option<sequenced::Progress>,
) -> saw::Saw {
    saw::Saw {
        slots,
        remaining: finite_f32(remaining),
        applied,
        index: recipe_index(index),
        progress,
        cut: None,
    }
}

/// `SawBlockEntity.read` of saved fields `tag`: the saw, when it holds stacks, its
/// `recipeIndex` and its `recipeDuration`.
fn saw_of(tag: &Compound) -> (Option<saw::Saw>, usize, f32) {
    let raw_index = match tag.get(&RECIPE_INDEX.into()) {
        Some(Tag::Int(i)) => *i,
        _ => 0,
    };
    let index = recipe_index(raw_index);
    let Some(Tag::Compound(inventory)) = tag.get(&INVENTORY.into()) else {
        return (None, index, 0.0);
    };
    let float = |k: &str| match inventory.get(&k.into()) {
        Some(Tag::Float(b)) => crate::glue::finite_f32(f32::from_bits(*b)),
        _ => 0.0,
    };
    let mut items: Vec<(i32, String, u8, Option<sequenced::Progress>)> =
        match inventory.get(&"Items".into()) {
            Some(Tag::List(l)) => l
                .iter()
                .filter_map(|t| {
                    let Tag::Compound(c) = t else { return None };
                    let (Some(Tag::String(id)), Some(Tag::Int(n))) =
                        (c.get(&"id".into()), c.get(&"count".into()))
                    else {
                        return None;
                    };
                    let slot = match c.get(&"Slot".into()) {
                        Some(Tag::Int(s)) => *s,
                        _ => 0,
                    };
                    let progress = match c.get(&"components".into()) {
                        Some(Tag::Compound(c)) => stacks::sequenced_of_components(c),
                        _ => None,
                    };
                    let n = super::persist::slot_count(*n);
                    Some((slot, id.to_string_lossy(), n, progress))
                })
                .collect(),
            _ => Vec::new(),
        };
    items.sort_by_key(|i| i.0);
    let duration = float("RecipeTime");
    if items.is_empty() {
        return (None, index, duration);
    }
    let progress = items.iter().find_map(|i| i.3.clone());
    let s = saw_from(
        items.into_iter().map(|(_, id, n, _)| (id, n)).collect(),
        float("ProcessingTime"),
        matches!(inventory.get(&"AppliedRecipe".into()), Some(Tag::Byte(b)) if *b != 0),
        raw_index,
        progress,
    );
    (Some(s), index, duration)
}

/// `SawBlockEntity.read`: the saw's stacks, times and recipe index from its saved fields.
pub(super) fn load_saw(dim: usize, pos: [i32; 3], tag: &Compound) {
    let (s, index, duration) = saw_of(tag);
    SAW_INDEX.with_borrow_mut(|m| m.insert((dim, pos), index));
    SAW_DURATION.with_borrow_mut(|m| m.insert((dim, pos), duration));
    with_world(|w| {
        let saws = &mut w.dims[dim].saws;
        match s {
            Some(s) => saws.insert(pos, s),
            None => saws.remove(&pos),
        }
    });
}

/// The saw and the drill as blocks: what walks into their blades.
pub struct Blades;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for Blades {
    /// `SawBlock.entityInside` and `DrillBlock.entityInside`: the entity (not an item), for the
    /// level's tick (its box can't be read inside its move).
    fn entity_inside(
        &self,
        _level: &mut dyn crate::platform::LevelRandomHost,
        event: &mut crate::platform::EntityInsideEvent<'_>,
    ) {
        if event.kind == "minecraft:item" {
            return;
        }
        let Some(dim) = crate::glue::world::level_index(event.dimension) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        BLADES.with_borrow_mut(|b| b.push((dim, pos, event.entity as u32)));
    }
}

/// The entities that walked into a turning saw or drill this tick: hurt by its speed
/// (`DrillBlock.getDamage`) when their box meets the block shrunk by 0.1, with Create's
/// `mechanical_saw` or `mechanical_drill` damage type.
pub fn hurt_inside(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let inside: Vec<_> = BLADES.with_borrow_mut(|b| {
        let (here, rest): (Vec<_>, Vec<_>) = b.drain(..).partition(|(d, _, _)| *d == dim);
        *b = rest;
        here
    });
    for (_, pos, id) in inside {
        let damage_type = match lv.info(pos).map(|(b, _)| b) {
            Some(Block::MechanicalSaw) => "create:mechanical_saw",
            Some(Block::MechanicalDrill) => "create:mechanical_drill",
            _ => continue,
        };
        let speed = lv.speed(pos);
        if speed == 0.0 {
            continue;
        }
        let Some(entity) = lv.host.entity(id) else {
            continue;
        };
        let Some([min, max]) = entity.bounding_box(&*lv.host) else {
            continue;
        };
        if drill::inside(pos, min, max) {
            let _ = entity.hurt(&mut *lv.host, damage_type, drill::damage(speed), None, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Its clients run a cut on from what they were told: a saw that stops or turns at another
    /// speed midway tells them again.
    #[test]
    fn a_saw_s_clients_are_told_its_time_when_its_speed_changes() {
        use crate::glue::subsystem::Subsystem as _;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        isolated_assembly(
            "glue::processing::saw::tests::a_saw_s_clients_are_told_its_time_when_its_speed_changes",
            || {
                const SAW: &str =
                    "create:mechanical_saw[axis_along_first=false,facing=up,flipped=false]";
                const LOG: &str = "minecraft:oak_log";
                let pos = [2, 64, 1];
                let (mut s, mut world) = TestServer::with_create(&[(SAW, 0)], &[LOG]);
                let state = crate::glue::states::id(s.state(SAW)).unwrap();
                world.block_loaded(0, pos, state);
                with_test_world(world, || {
                    s.set_recipes(
                        "create:milling",
                        &[(
                            "create:milling/oak_log",
                            crate::platform::serde_json::json!({"ingredients": [{"item": LOG}], "results": [{"id": LOG}], "processing_time": 50}),
                        )],
                    );
                    crate::glue::processing::Processing.tags_updated(&s);
                    let kind = crate::glue::kinetics::kind().unwrap();
                    s.with_entity(pos, SAW, kind, Compound::new());
                    with_world(|w| {
                        let saw = saw::Saw {
                            slots: vec![(LOG.into(), 1)],
                            remaining: 200.0,
                            ..Default::default()
                        };
                        w.dims[0].saws.insert(pos, saw);
                    });
                    for speed in [48.0, 0.0, 96.0] {
                        with_world(|w| {
                            let mut saved = w.dims[0].kinetics.saved_state(pos).unwrap();
                            saved.speed = speed;
                            assert!(w.dims[0].kinetics.restore_state(pos, saved));
                        });
                        for _ in 0..20 {
                            s.game_time += 1;
                            saw_turn(&mut s.level(), pos);
                            let Tag::Compound(c) = &s.entity_data[&pos][&SAW_KEY.into()] else {
                                unreachable!()
                            };
                            let (Tag::Float(r), Tag::Long(at)) = (&c[&"R".into()], &c[&"S".into()])
                            else {
                                unreachable!()
                            };
                            let shown = create_engine::machine_fx::saw_remaining(
                                f32::from_bits(*r),
                                speed,
                                s.game_time - at,
                            );
                            let kept = with_world(|w| w.dims[0].saws[&pos].remaining);
                            assert_eq!(Some(shown), kept, "{speed}");
                        }
                    }
                });
            },
        );
    }

    /// A saw is heard cutting what it cut itself: `/clone` copies what the other told of its cut.
    #[test]
    fn a_cut_copied_to_another_saw_is_not_its_own() {
        let shown = Compound::from([
            (CUT.into(), Tag::String("minecraft:oak_log".into())),
            (CUT_AT.into(), Tag::IntArray(vec![3, 64, -5])),
        ]);
        assert_eq!(
            cut_at(&shown, [3, 64, -5]).as_deref(),
            Some("minecraft:oak_log")
        );
        assert_eq!(cut_at(&shown, [7, 64, -5]), None);
        assert_eq!(cut_at(&Compound::new(), [3, 64, -5]), None);
    }

    /// `SawBlockEntity.write` then `read`: a saw part way through cutting, and one that has cut
    /// its input into results (slots from 1), come back as they were.
    #[test]
    fn a_saved_saw_reads_back_as_it_was() {
        let cutting = saw::Saw {
            slots: vec![("minecraft:oak_log".into(), 1)],
            remaining: 37.0,
            applied: false,
            index: 2,
            progress: Some(sequenced::Progress {
                id: "create:precision_mechanism".into(),
                step: 3,
            }),
            cut: None,
        };
        let cut = saw::Saw {
            slots: vec![
                ("minecraft:oak_planks".into(), 6),
                ("minecraft:stick".into(), 2),
            ],
            remaining: 12.0,
            applied: true,
            index: 1,
            progress: None,
            cut: None,
        };
        for (s, duration) in [(cutting, 50.0), (cut, 20.0)] {
            let tag = Compound::from([
                (INVENTORY.into(), Tag::Compound(inventory_tag(&s, duration))),
                (RECIPE_INDEX.into(), Tag::Int(s.index as i32)),
            ]);
            let first = match tag.get(&INVENTORY.into()) {
                Some(Tag::Compound(c)) => match c.get(&"Items".into()) {
                    Some(Tag::List(l)) => match l.first() {
                        Some(Tag::Compound(i)) => i.get(&"Slot".into()).cloned(),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            };
            assert_eq!(first, Some(Tag::Int(i32::from(s.applied))));
            assert_eq!(saw_of(&tag), (Some(s.clone()), s.index, duration));
        }
        // A saw carried, and the same saw saved, read back under the same bounds.
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(saw_from(Vec::new(), bad, false, 0, None).remaining, 0.0);
        }
        assert_eq!(saw_from(Vec::new(), -1.0, false, 0, None).remaining, -1.0);
        assert_eq!(saw_from(Vec::new(), 42.5, true, i32::MIN, None).index, 0);
        let saved = |remaining: f32, index: i32| {
            let tag = Compound::from([
                (
                    INVENTORY.into(),
                    Tag::Compound(Compound::from([
                        (
                            "Items".into(),
                            Tag::List(vec![Tag::Compound(Compound::from([
                                ("id".into(), Tag::String("minecraft:stick".into())),
                                ("count".into(), Tag::Int(i32::MAX)),
                            ]))]),
                        ),
                        ("ProcessingTime".into(), Tag::Float(remaining.to_bits())),
                    ])),
                ),
                (RECIPE_INDEX.into(), Tag::Int(index)),
            ]);
            saw_of(&tag).0.unwrap()
        };
        for bad in [f32::NAN, f32::INFINITY] {
            assert_eq!(saved(bad, -3).remaining, 0.0);
        }
        assert_eq!(saved(-1.0, -3).index, 0);
        assert_eq!(
            saved(5.0, 7).slots,
            vec![("minecraft:stick".to_string(), 255)]
        );
        // An empty saw keeps only its recipe index.
        let index = Compound::from([(RECIPE_INDEX.into(), Tag::Int(4))]);
        assert_eq!(saw_of(&index), (None, 4, 0.0));
    }

    /// `BlockBreakingKineticBlockEntity.write` then `read`: a breaker part way through a block
    /// comes back as it was, and one that never looked saves no `Breaking`.
    #[test]
    fn a_saved_breaker_reads_back_as_it_was() {
        let cracking = drill::Breaker {
            progress: 4,
            ticks_until: 607,
            breaking_pos: Some([2, 8, 0]),
            ..Default::default()
        };
        let mut tag = Compound::new();
        breaker_tag(&cracking, &mut tag);
        assert_eq!(breaker_of(&tag), (4, 607, Some([2, 8, 0])));
        let mut stale = Compound::from([(BREAKING.into(), Tag::IntArray(vec![9, 9, 9]))]);
        breaker_tag(&drill::Breaker::default(), &mut stale);
        assert!(!stale.contains_key(&BREAKING.into()));
        assert_eq!(breaker_of(&Compound::new()), (0, 0, None));
    }
}
