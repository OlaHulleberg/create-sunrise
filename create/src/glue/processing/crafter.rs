//! The mechanical crafter (`MechanicalCrafterBlockEntity`, `RecipeGridHandler`,
//! `ConnectedInputHandler`): crafters pointing at each other pass their items along as one
//! grid, the last crafts it and puts the result out.

use super::{grid_stacks, stacks};
use crate::glue::config;
use crate::glue::logistics::{insert_into_from, random_angle, upright};
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{
    BlockClick, BlockEntityItemError, BlockFace, BlockSide, ClientHost, CrosshairTarget, Direction,
    Host, HostTransaction, ITEMS, ItemResource, ItemStack, LevelRef, Overanswered, PlayerRef,
    ResourceHandler, ServerHost, SoundSource, SupportType, TransactionContext, TransactionError,
};
use create_engine::crafter::{self, Cell, Found, Phase, Pointing, Stack};
use create_engine::kinetics::Dir;
use create_engine::{Block, belt, crafter_input};

/// A mechanical crafter's facing and pointing; None for any other block.
pub fn crafter_at(lv: &ServerLevel<'_>, p: [i32; 3]) -> Option<(Dir, Pointing)> {
    let facing = lv.facing_of(p, Block::MechanicalCrafter)?;
    Some((facing, Pointing::read(&lv.property(p, "pointing")?)?))
}

/// `RecipeGridHandler.getTargetingCrafter`: the crafter it points at, facing the same way.
fn crafter_target(lv: &ServerLevel<'_>, p: [i32; 3]) -> Option<[i32; 3]> {
    crafter::target_of(p, |q| crafter_at(lv, q))
}

/// `getPrecedingCrafters`: crafters beside it in its plane, facing the same way, pointing at it.
fn crafters_preceding(lv: &ServerLevel<'_>, p: [i32; 3]) -> Vec<[i32; 3]> {
    crafter::preceding(p, |q| crafter_at(lv, q))
}

/// `getAllCraftersOfChainIf`: the chain through `root`, following targets and preceding
/// crafters; None for a loop, or (unless `all`) when one of them fails `test`, or when all do.
fn crafter_chain(
    lv: &ServerLevel<'_>,
    root: [i32; 3],
    test: impl Fn(&ServerLevel<'_>, [i32; 3]) -> bool,
    all: bool,
) -> Option<Vec<[i32; 3]>> {
    crafter::chain(root, |q| crafter_at(lv, q), |q| test(lv, q), all)
}

/// The item in a crafter's slot (`inventory`), if any.
pub fn crafter_slot(lv: &ServerLevel<'_>, p: [i32; 3]) -> Option<String> {
    lv.slot(p, 0).map(|s| stacks::id(&*lv.host, &s))
}

/// Whether a crafter has its slot cover on (`covered`).
pub fn crafter_covered(dim: usize, p: [i32; 3]) -> bool {
    with_world(|w| w.dims[dim].crafter_covers.contains(&p)) == Some(true)
}

/// The crafters whose slots make the inventory of the crafter at `pos`
/// (`ConnectedInput.getInventories`): its group's, in order, or itself alone.
pub fn crafter_group(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Vec<[i32; 3]> {
    let dim = lv.dim;
    let Some((facing, _)) = crafter_at(lv, pos) else {
        return Vec::new();
    };
    let list = with_world(|w| crafter_input::inventories(&w.dims[dim].crafter_inputs, pos, facing))
        .unwrap_or_default();
    list.into_iter()
        .filter(|p| crafter_at(lv, *p).is_some())
        .collect()
}

/// The crafter's item handler (`CombinedInvWrapper` over its group's `Inventory`s): one item
/// into each crafter of the group in turn that is idle with an empty slot; what is left of
/// `stack`. Nothing changes when `simulate`.
#[must_use]
pub fn crafter_handler_insert(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    stack: ItemStack,
    simulate: bool,
) -> Option<ItemStack> {
    let dim = lv.dim;
    // The grid keeps each stack whole; one it can't keep whole stays out.
    let mut one = stack.clone();
    if one.set_count(1).is_err() || grid_stacks::cell_of(&*lv.host, &one).is_none() {
        return Some(stack);
    }
    let mut left = stack.count();
    for p in crafter_group(lv, pos) {
        if left == 0 {
            break;
        }
        if !has_room(lv, p) {
            continue;
        }
        if !simulate {
            if !lv.set_slots(p, &[(0, Some(one.clone()))]) {
                continue;
            }
            with_world(|w| w.dims[dim].crafter_checks.push(p));
            // `Inventory.insertItem`.
            super::play_sounds(
                lv,
                p,
                crate::platform::SoundSource::Blocks,
                vec![crafter::INSERT],
            );
        }
        left -= 1;
    }
    if left == 0 {
        return None;
    }
    let mut rest = stack;
    let _ = rest.set_count(left);
    Some(rest)
}

/// Whether the crafter at `p` takes an item (`Inventory.insertItem`): idle, uncovered and empty.
fn has_room(lv: &ServerLevel<'_>, p: [i32; 3]) -> bool {
    let idle = with_world(|w| w.dims[lv.dim].crafters.get(&p).map(|c| c.phase))
        .flatten()
        .is_none_or(|phase| phase == Phase::Idle);
    idle && !crafter_covered(lv.dim, p) && lv.slot_free(p, 0)
}

/// `CrafterUnpackingHandler.unpack` for a package packed for one recipe: `items` go into the
/// group of the crafter at `pos` as the recipe's `pattern` lays them out, one a crafter, and the
/// crafters start, full or not. Whether all of them go in; nothing changes when `simulate`, or
/// when one doesn't.
pub(crate) fn unpack_order(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    items: &[ItemStack],
    pattern: &[Option<ItemStack>],
    simulate: bool,
) -> bool {
    let group = crafter_group(lv, pos);
    if group.is_empty() {
        return false;
    }
    let room: Vec<bool> = group.iter().map(|&p| has_room(lv, p)).collect();
    // The grid keeps each stack whole; one it can't keep whole stays out.
    let ones: Vec<Option<ItemStack>> = items
        .iter()
        .map(|s| {
            crate::glue::logistics::items::with_count(s, 1)
                .filter(|one| grid_stacks::cell_of(&*lv.host, one).is_some())
        })
        .collect();
    let counts: Vec<u32> = items.iter().map(ItemStack::count).collect();
    let placed = crafter::unpack_order(group.len().min(pattern.len()), &counts, |slot, i| {
        let (Some(one), Some(named)) = (&ones[i], &pattern[slot]) else {
            return false;
        };
        room[slot] && one.is_stackable_with(named)
    });
    let Some(placed) = placed else {
        return false;
    };
    if simulate {
        return true;
    }
    let put: Vec<_> = placed
        .iter()
        .map(|&(slot, i)| (group[slot], 0, ones[i].clone()))
        .collect();
    if !lv.set_slots_at(&put) {
        return false;
    }
    for (p, ..) in put {
        with_world(|w| w.dims[lv.dim].crafter_checks.push(p));
        let source = crate::platform::SoundSource::Blocks;
        super::play_sounds(lv, p, source, vec![crafter::INSERT]);
    }
    crafter_check(lv, pos, true);
    true
}

/// A crafter's `ITEMS` handler (`MechanicalCrafterBlockEntity`'s capability: a
/// `CombinedInvWrapper` over its group's `Inventory`s, which
/// funnels, arms, chutes and hoppers put through): one item into each crafter of the group that
/// is idle, uncovered and empty (`Inventory.insertItem`); nothing comes out. None for any other
/// block of the kinetic type.
pub fn provide_items(side: BlockSide, dim: usize) -> Box<dyn ResourceHandler<ItemResource>> {
    Box::new(CrafterItems {
        level: side.level,
        dim,
        pos: side.pos,
    })
}

struct CrafterItems {
    level: LevelRef,
    dim: usize,
    pos: [i32; 3],
}

impl CrafterItems {
    /// The crafter's group as it stands now (`ConnectedInputHandler`).
    fn group(&self, host: &mut dyn ServerHost) -> Vec<[i32; 3]> {
        let Some(dimension) = super::super::world::level_id(self.dim) else {
            return Vec::new();
        };
        let Some(lv) = ServerLevel::new(host, &dimension) else {
            return Vec::new();
        };
        if crafter_at(&lv, self.pos).is_none() {
            return Vec::new();
        }
        crafter_group(&lv, self.pos)
    }

    fn held(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemStack> {
        let p = *self.group(host).get(index)?;
        host.block_entity(self.level, p)?
            .item_slot(host, 0)
            .ok()
            .flatten()
    }
}

impl ResourceHandler<ItemResource> for CrafterItems {
    fn size(&self, host: &mut dyn ServerHost) -> usize {
        self.group(host).len()
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        self.held(host, index).map(|s| ItemResource::of(&s))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        self.held(host, index).map_or(0, |s| s.count())
    }
    /// `Inventory`'s slot limit: one item.
    fn capacity(&self, _host: &mut dyn ServerHost, _index: usize, _: Option<&ItemResource>) -> u32 {
        1
    }
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        let Some(&p) = self.group(host).get(index) else {
            return Ok(0);
        };
        // `if (phase != Phase.IDLE) return stack; if (covered) return stack;`
        let idle = with_world(|w| w.dims[self.dim].crafters.get(&p).map(|c| c.phase))
            .flatten()
            .is_none_or(|ph| ph == Phase::Idle);
        if amount == 0 || !idle || crafter_covered(self.dim, p) {
            return Ok(0);
        }
        // The grid keeps each stack whole; one it can't keep whole stays out.
        let Some(one) = resource.to_stack(1) else {
            return Ok(0);
        };
        if grid_stacks::cell_of(&*host, &one).is_none() {
            return Ok(0);
        }
        let Some(e) = host
            .block_entity(self.level, p)
            .filter(|e| super::stacks::is_free(&*host, *e, 0))
        else {
            return Ok(0);
        };
        match e.set_item_slot(host, tx, 0, Some(one)) {
            Ok(_) => {
                super::play_when_kept(host, tx, self.level, p, vec![crafter::INSERT])?;
                Ok(1)
            }
            Err(BlockEntityItemError::InvalidContext) => Err(TransactionError::InvalidContext),
            Err(_) => Ok(0),
        }
    }
    fn extract_at(
        &self,
        _host: &mut dyn ServerHost,
        _tx: &TransactionContext,
        _index: usize,
        _resource: &ItemResource,
        _amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        Ok(0)
    }
}

/// `getConnectiveSides`: the sides on whose edge of `face` a wrench joins the crafter at `pos` to
/// the one there or parts them; none when the face or the neighbour's is covered.
fn connective_sides(
    host: &dyn Host,
    level: LevelRef,
    pos: [i32; 3],
    face: Dir,
    facing: impl Fn([i32; 3]) -> Option<Dir>,
) -> Vec<Dir> {
    let covered = |p: [i32; 3]| {
        let front = super::step(p, face, 1);
        level.block_face_sturdy(host, front, block_face(face.opposite()), SupportType::Full)
            == Some(true)
    };
    let Some(own) = facing(pos).filter(|_| !covered(pos)) else {
        return Vec::new();
    };
    Dir::ALL
        .into_iter()
        .filter(|d| {
            let neighbour = super::step(pos, *d, 1);
            d.axis() != face.axis()
                && crafter_input::should_connect(own, face, *d, facing(neighbour))
                && !covered(neighbour)
        })
        .collect()
}

/// Whether `point` is on the strip along the edge toward `d` (`getBB`).
fn on_edge(pos: [i32; 3], d: Dir, point: [f64; 3]) -> bool {
    let (min, max) = crafter_input::edge_box(pos, d);
    (0..3).all(|k| point[k] >= min[k] && point[k] <= max[k])
}

/// `EdgeInteractionHandler` with the wrench on a crafter (not sneaking): a click at `point` on
/// the strip along an edge of its `face` toward a crafter beside it, facing the same way, joins
/// their inputs or parts them (`toggleConnection`); true when it did.
pub fn crafter_edge(lv: &mut ServerLevel<'_>, pos: [i32; 3], face: Dir, point: [f64; 3]) -> bool {
    let dim = lv.dim;
    let facing = |p| crafter_at(lv, p).map(|c| c.0);
    let edge = connective_sides(&*lv.host, lv.level, pos, face, facing)
        .into_iter()
        .find(|d| on_edge(pos, *d, point));
    let Some(d) = edge else {
        return false;
    };
    with_world(|w| {
        w.dims[dim].toggle_crafters(pos, super::step(pos, d, 1));
        w.mark_unsaved(dim, pos);
    });
    let _ = lv.level.play_sound(
        &mut *lv.host,
        "minecraft:entity.item_frame.add_item",
        pos.map(|v| f64::from(v) + 0.5),
        SoundSource::Blocks,
        0.25,
        0.1,
        None,
    );
    true
}

/// The crafters whose groups changed get their casings joined to the rest of theirs.
pub fn join_casings(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut changed =
        with_world(|w| std::mem::take(&mut w.dims[dim].crafter_regroup)).unwrap_or_default();
    changed.sort_unstable();
    changed.dedup();
    for pos in changed {
        let Some((facing, _)) = crafter_at(lv, pos) else {
            continue;
        };
        let group =
            with_world(|w| crafter_input::casing_group(&w.dims[dim].crafter_inputs, pos, facing));
        let _ = lv
            .level
            .set_connection_group(&mut *lv.host, pos, group.flatten());
    }
}

/// The edge of a crafter under the crosshair that a click with the wrench in hand joins to the
/// next crafter or parts from it (`EdgeInteractionRenderer.tick`).
pub(crate) struct Edge {
    pub pos: [i32; 3],
    pub face: Dir,
    /// The middle of the edge from the block's corner.
    pub slot: [f64; 3],
    pub joined: bool,
}

pub(crate) fn edge_looked_at(host: &dyn ClientHost) -> Option<Edge> {
    let player = host.local_player()?;
    if !crate::glue::interaction::wrench_in_hand(host) || crate::glue::items::sneaking(host, player)
    {
        return None;
    }
    let Some(CrosshairTarget::Block { pos, hit, .. }) = host.crosshair_target() else {
        return None;
    };
    let pos = [pos.x, pos.y, pos.z];
    let level = host.level(host.dimension())?;
    let facing = |p| {
        let (block, info) = crate::glue::client_state(host, level.block_state(host, p)?)?;
        info.facing.filter(|_| block == Block::MechanicalCrafter)
    };
    facing(pos)?;
    let face = Dir::from_offset(hit.face)?;
    let distance = |d: &Dir| {
        let n = d.offset();
        (0..3)
            .map(|i| (f64::from(pos[i]) + 0.5 + f64::from(n[i]) - hit.point[i]).powi(2))
            .sum::<f64>()
    };
    let edge = connective_sides(host, level, pos, face, facing)
        .into_iter()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
        .filter(|d| on_edge(pos, *d, hit.point))?;
    let group = |p| level.connection_group(host, p).ok().flatten();
    let own = group(pos);
    let (along, out) = (edge.offset(), face.offset());
    Some(Edge {
        pos,
        face,
        slot: [0, 1, 2].map(|i| 0.5 + f64::from(along[i]) * 0.5 + f64::from(out[i]) * 0.469),
        joined: own.is_some() && group(super::step(pos, edge, 1)) == own,
    })
}

fn block_face(d: Dir) -> BlockFace {
    match d {
        Dir::Down => BlockFace::Down,
        Dir::Up => BlockFace::Up,
        Dir::North => BlockFace::North,
        Dir::South => BlockFace::South,
        Dir::West => BlockFace::West,
        Dir::East => BlockFace::East,
    }
}

fn direction(d: Dir) -> Direction {
    Direction::ALL[d as usize]
}

/// `MechanicalCrafterBlock.useItemOn` on its front: at work, it throws its grid out; idle, a
/// slot cover goes on an empty uncovered slot, anything else into its inventory (its group's,
/// as much as it takes); an empty hand takes the slot's item back, or the cover off an empty
/// one. True when the click was the crafter's.
pub fn use_crafter(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    click: &BlockClick<'_>,
    player: PlayerRef,
    main: bool,
) -> bool {
    let dim = lv.dim;
    let Some((facing, _)) = crafter_at(lv, pos) else {
        return false;
    };
    if click.hit.face != facing.offset() {
        return false;
    }
    // Its slot or cover may change: its clients are told.
    SHOW.with_borrow_mut(|s| s.push((dim, pos)));
    let held = click.stack.cloned();
    let held_id = held.as_ref().map(|h| stacks::id(&*lv.host, h));
    if held_id.as_deref() == Some("create:mechanical_arm") {
        return false;
    }
    let wrenched = crate::glue::items::is_wrench_opt(held_id.as_deref());
    let is_hand = held.is_none() && main;
    let idle = with_world(|w| w.dims[dim].crafters.get(&pos).map(|c| c.phase))
        .flatten()
        .is_none_or(|ph| ph == Phase::Idle);
    if !idle && !wrenched {
        crafters_eject(lv, pos);
        return true;
    }
    let covered = crafter_covered(dim, pos);
    let slot = crafter_slot(lv, pos);
    if idle && !is_hand && !wrenched {
        let Some(h) = held else {
            return true;
        };
        if held_id.as_deref() == Some("create:crafter_slot_cover") {
            if covered || !lv.slot_free(pos, 0) {
                return false;
            }
            if !lv.creative(player)
                && !crate::glue::items::shrink_held(lv.host, player, click.hand, 1)
            {
                return false;
            }
            with_world(|w| {
                w.dims[dim].crafter_covers.insert(pos);
                w.mark_unsaved(dim, pos);
            });
            return true;
        }
        let count = h.count();
        let left = crafter_handler_insert(lv, pos, h.clone(), true).map_or(0, |l| l.count());
        if count != left {
            if !crate::glue::items::shrink_held(lv.host, player, click.hand, count - left) {
                return false;
            }
            // What a crafter refused after all goes back to the player.
            let refused = crafter_handler_insert(lv, pos, h, false);
            if let Some(back) = refused.and_then(|r| r.shrink(left)) {
                lv.give(player, back);
            }
        }
        return true;
    }
    let Some(_) = slot else {
        if covered && !wrenched {
            with_world(|w| {
                w.dims[dim].crafter_covers.remove(&pos);
                w.mark_unsaved(dim, pos);
            });
            if !lv.creative(player)
                && let Some(cover) = stacks::stack(&*lv.host, "create:crafter_slot_cover", 1)
            {
                lv.give(player, cover);
            }
            return true;
        }
        return false;
    };
    // `MechanicalCrafterBlock.useItemOn`: a full hand takes the slot's item back only when it
    // holds the same item with the same components (`ItemStack.isSameItemSameComponents`).
    if let Some(h) = held.as_ref().filter(|_| !is_hand)
        && !lv
            .slot(pos, 0)
            .is_some_and(|s| s.same_item(h) && s.same_components(h))
    {
        return false;
    }
    if let Some(mut one) = lv.slot(pos, 0) {
        let _ = one.set_count(1);
        lv.give_slots(pos, player, [(0, one)]);
    }
    true
}

/// `RecipeGridHandler.tryToApplyRecipe` on the grid's own stacks (`stacks`, one for each cell
/// in order): a crafting recipe a crafter may use (`isRecipeAllowed`), the grid of any size
/// (`MechanicalCraftingInput`), else a `create:mechanical_crafting` one; the stack it assembles,
/// whole. A mechanical crafting recipe with `copy_from` lays its source's components over its
/// result; a grid that reads two ways with two sources, or whose result the game would refuse,
/// makes nothing.
fn crafter_recipe(
    lv: &mut ServerLevel<'_>,
    grid: &[Cell],
    stacks: &[ItemStack],
) -> Option<ItemStack> {
    let (w, h, places) = crafter::layout(grid);
    let cells: Vec<Option<ItemStack>> = places
        .iter()
        .map(|p| p.map(|i| stacks[i].clone()))
        .collect();
    let items = cells.iter().flatten().count();
    let rules = config::rules();
    if rules.allow_regular_crafting_in_crafter
        && let Some(m) = super::recipes::craft_match(lv, cells, (w, h))
    {
        let id = m.recipe.as_str();
        let (firework, ignored) = super::recipes::with(|r| {
            let firework = r.firework_rockets.iter().any(|f| f == id);
            (firework, r.ignored_crafting.contains(id))
        })
        .unwrap_or_default();
        let automatable = !ignored && create_engine::processing::can_be_automated(id);
        let max = rules.max_firework_ingredients_in_crafter as usize;
        if crafter::crafting_allowed(automatable, firework, items, max) {
            return Some(m.output);
        }
    }
    let (result, source) = super::recipes::with(|r| {
        let found = crafter::find(r.mechanical_crafting.iter().map(|m| &m.shape), grid);
        match found {
            Found::Recipe { index, source } => {
                Some((r.mechanical_crafting[index].result.clone(), source))
            }
            Found::None | Found::Ambiguous(_) => None,
        }
    })
    .flatten()?;
    let Some(source) = source else {
        return Some(result);
    };
    let made = grid_stacks::overlay(&result, &stacks[source]).ok()?;
    // The game's own check of a stack it is given (a durable item stacking past one, a bad
    // maximum...), before anything is used up.
    let writable = lv
        .host
        .scratch_stack(made.clone(), |_, _, _| Ok::<(), ()>(()))
        .is_ok();
    writable.then_some(made)
}

/// `ejectWholeGrid`: every crafter of the chain throws out its grid in front of it and goes
/// idle; it looks at its slot again at its next `lazyTick`. Its slot is left: Create's refuses
/// items while it works, so an item a hopper put in meanwhile is the next round's. Each cell
/// drops as the stack it is.
fn crafters_eject(lv: &mut ServerLevel<'_>, root: [i32; 3]) {
    let dim = lv.dim;
    let chain = crafter_chain(lv, root, |_, _| true, true).unwrap_or_else(|| vec![root]);
    with_world(|w| w.cut_chain(dim, &chain, None, false));
    for p in chain {
        let grid = with_world(|w| {
            let d = &mut w.dims[dim];
            d.crafting.retain(|q| *q != p);
            // Its work is saved with its block (`persist`): a save never keeps a grid it lost.
            d.unsaved.push(column(p));
            d.crafters.get_mut(&p).map(|c| {
                c.phase = Phase::Idle;
                std::mem::take(&mut c.grid)
            })
        })
        .flatten()
        .unwrap_or_default();
        let at = eject_at(lv, p);
        for (_, cell) in grid {
            drop_cell(lv, at, &cell);
        }
    }
}

/// `eject`: in front of the crafter at `p`, or in the middle of where it was.
fn eject_at(lv: &ServerLevel<'_>, p: [i32; 3]) -> [f64; 3] {
    let f = crafter_at(lv, p).map_or([0, 0, 0], |(f, _)| f.offset());
    std::array::from_fn(|i| f64::from(p[i]) + 0.5 + f64::from(f[i]) * 0.75)
}

/// `dropItem`: `cell` as an item entity at `at`; one of an item this game doesn't know is
/// logged, as nothing can stand for it.
fn drop_cell(lv: &mut ServerLevel<'_>, at: [f64; 3], cell: &Stack) {
    match grid_stacks::stack_of(&*lv.host, cell) {
        Some(s) => lv.spawn_stack(at, s, [0.0; 3]),
        None => crate::create_log!(
            "[create] a crafter's {} x{} can't be dropped: the game has no such stack",
            cell.id,
            cell.count
        ),
    }
}

/// `tryInsert`: each cell of the grid in turn, whole, to what takes items there
/// (`DirectBeltInputBehaviour.handleInsertion`, on a side it refuses too when it has an inventory)
/// or into the container there (as a hopper puts it in); what a cell can't put out stays as it is,
/// less what went. Without an inventory or a side that is taken, everything is thrown out.
fn crafter_insert(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some((facing, pointing)) = crafter_at(lv, pos) else {
        return;
    };
    let dir = crafter::target(facing, pointing);
    let t = super::step(pos, dir, 1);
    let face = direction(dir.opposite());
    // `!isTargetingBelt() && !inserting.hasInventory()`.
    if !super::direct_input(lv, t, dir)
        && lv
            .level
            .capability(&mut *lv.host, &ITEMS, t, Some(face))
            .is_none()
    {
        crafters_eject(lv, pos);
        return;
    }
    let belt_input = crate::glue::logistics::direct_input_at(lv, t);
    let grid = with_world(|w| w.dims[dim].crafters.get(&pos).map(|c| c.grid.clone()))
        .flatten()
        .unwrap_or_default();
    let mut left = Vec::new();
    for (at, cell) in grid {
        let n = cell.count;
        let went = match grid_stacks::stack_of(&*lv.host, &cell) {
            // A stack the game can't make goes nowhere: it waits as it is.
            None => 0,
            Some(stack) if belt_input => belt_insert(lv, pos, t, dir, &cell, &stack),
            Some(stack) => insert_item(lv, t, face, &stack).min(u32::from(n)) as u8,
        };
        if went < n {
            left.push((
                at,
                Stack {
                    count: n - went,
                    ..cell
                },
            ));
        }
    }
    let done = left.is_empty();
    with_world(|w| {
        // Saved again only when its phase or grid changed: one blocked waits as it was saved.
        let changed = w.dims[dim].crafters.get_mut(&pos).is_some_and(|c| {
            let changed = c.phase != Phase::Inserting || c.grid != left;
            c.phase = Phase::Inserting;
            c.grid = left;
            changed
        });
        if changed {
            w.mark_unsaved(dim, pos);
        }
    });
    // All of it out: the whole chain goes idle (`ejectWholeGrid` of empty grids).
    if done {
        crafters_eject(lv, pos);
    }
}

/// `DirectBeltInputBehaviour.handleInsertion` of `stack` (the cell `cell`) on to the belt or
/// depot at `t` from the side `dir` faces: how many went. A belt names a stack by its key
/// (`items::key_of`). As a guard, a stack whose key wouldn't give back the same stack is not
/// put on as another: it stays in the grid.
fn belt_insert(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    t: [i32; 3],
    dir: Dir,
    cell: &Stack,
    stack: &ItemStack,
) -> u8 {
    let host = &*lv.host;
    let key = crate::glue::logistics::items::key_of(host, stack);
    let whole = crate::glue::logistics::items::stack_of(host, &key, stack.count())
        .is_some_and(|s| s.same_item(stack) && s.same_components(stack));
    if !whole {
        return 0;
    }
    let angle = random_angle(lv, pos);
    let one = belt::Item::new(&key, cell.count, angle, upright(&*lv.host, &cell.id));
    let kept = insert_into_from(lv, t, dir, &one, false).unwrap_or(cell.count);
    cell.count - kept.min(cell.count)
}

/// `stack` put into the container at `t` through `face`, as a hopper would: how many went.
fn insert_item(lv: &mut ServerLevel<'_>, t: [i32; 3], face: Direction, stack: &ItemStack) -> u32 {
    let resource = ItemResource::of(stack);
    let n = stack.count();
    let level = lv.level;
    lv.host
        .transaction(|host, tx| {
            let Some(cap) = level.capability(host, &ITEMS, t, Some(face)) else {
                return Err(());
            };
            Ok::<u32, ()>(cap.insert(host, tx, &resource, n).unwrap_or(0))
        })
        .unwrap_or(0)
}

/// The column of `p`, as `Dimension::unsaved` lists it.
fn column(p: [i32; 3]) -> (i32, i32) {
    (p[0] >> 4, p[2] >> 4)
}

/// A crafter's grid: each cell's place and stack.
type Grid = Vec<Cell>;
/// A crafter's phase as told: the game time it was told at, its `countDown` then and what a tick
/// takes off it (`getCountDownSpeed`).
#[derive(Clone, Copy, PartialEq)]
struct Told {
    phase: Phase,
    at: i64,
    count_down: i32,
    step: i32,
}

/// The key of a crafter's block entity data its clients draw it from: `P`, its phase; `C`,
/// whether it is covered; `I`, the item in its slot, and `N`, its item NBT when it has
/// components; `G`, its grid (`grid_stacks::shown_grid_tag`); `S`, `D` and `V`, the game time it
/// was told at, its `countDown` then and what a tick takes off it. As in Create, a client keeps
/// the grid it was last shown when the phase turns to crafting (`groupedItemsBeforeCraft`); one
/// that wasn't shown the grid that was crafted is sent it once as `B`, with that update.
pub const CRAFTER_KEY: &str = "Crafter";

/// A crafter's countdown as its clients were told it (`CRAFTER_KEY`'s `S`, `D` and `V`).
#[derive(Clone, Copy)]
pub(super) struct Clock {
    at: Option<i64>,
    count_down: i32,
    step: i32,
}

impl Clock {
    pub(super) fn of(c: &crate::platform::Compound) -> Self {
        use crate::platform::Tag;
        let int = |k: &str| match c.get(&k.into()) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        };
        Self {
            at: match c.get(&"S".into()) {
                Some(Tag::Long(t)) => Some(*t),
                _ => None,
            },
            count_down: int("D"),
            step: int("V"),
        }
    }

    /// The `countDown` a client shows at `now`, and what a tick takes off it.
    pub(super) fn shown(self, now: i64) -> (i32, i32) {
        let ticks = self.at.map_or(0, |at| now - at);
        let count_down = crafter::shown_count_down(self.count_down, self.step, ticks);
        (count_down, self.step)
    }
}

thread_local! {
    /// Each crafter's phase as its clients were told, from which they run its countdown on: told
    /// again when the phase or the speed changes.
    static TOLD: std::cell::RefCell<std::collections::HashMap<(usize, [i32; 3]), Told>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    /// The grid each crafter held as it began to craft, until its clients are told it crafts.
    static CRAFTED: std::cell::RefCell<std::collections::HashMap<(usize, [i32; 3]), Grid>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    /// What each crafter's clients were last shown.
    static SHOWN: std::cell::RefCell<std::collections::HashMap<(usize, [i32; 3]), Shown>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    /// Crafters a player clicked, or looked at or at work in their turn, by dimension: what
    /// they show may have changed.
    static SHOW: std::cell::RefCell<Vec<(usize, [i32; 3])>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Forgets what was kept for the world.
pub fn clear() {
    TOLD.with_borrow_mut(std::collections::HashMap::clear);
    SHOWN.with_borrow_mut(std::collections::HashMap::clear);
    CRAFTED.with_borrow_mut(std::collections::HashMap::clear);
}

/// Forgets what was kept of the crafter that was at `pos`.
fn forget(dim: usize, pos: [i32; 3]) {
    TOLD.with_borrow_mut(|t| t.remove(&(dim, pos)));
    SHOWN.with_borrow_mut(|s| s.remove(&(dim, pos)));
    CRAFTED.with_borrow_mut(|c| c.remove(&(dim, pos)));
}

/// What a crafter's clients were last shown (`CRAFTER_KEY`), and by which block entity: one
/// replaced or reloaded is another and is shown anew. A crafter shown again as it was is
/// neither encoded nor compared with its block entity's data.
#[derive(PartialEq)]
struct Shown {
    entity: crate::platform::BlockEntityRef,
    told: Told,
    covered: bool,
    grid: Grid,
    slot: Option<ItemStack>,
    /// The grid it crafted, when its clients weren't shown it.
    before: Option<Grid>,
}

impl Shown {
    /// `CRAFTER_KEY`'s value.
    fn tag(&self, host: &dyn crate::platform::Host) -> crate::platform::Compound {
        use crate::platform::Tag;
        let mut c = crate::platform::Compound::from([
            ("G".into(), grid_stacks::shown_grid_tag(&self.grid)),
            ("S".into(), Tag::Long(self.told.at)),
            ("D".into(), Tag::Int(self.told.count_down)),
            ("V".into(), Tag::Int(self.told.step)),
            ("P".into(), Tag::Int(self.told.phase as i32)),
            ("C".into(), Tag::Byte(i8::from(self.covered))),
        ]);
        if let Some(before) = &self.before {
            c.insert("B".into(), grid_stacks::shown_grid_tag(before));
        }
        if let Some(stack) = &self.slot {
            c.insert(
                "I".into(),
                Tag::String(stacks::id(host, stack).as_str().into()),
            );
            if let Some(item) = grid_stacks::shown_item(host, stack) {
                c.insert("N".into(), Tag::Compound(item));
            }
        }
        c
    }
}

/// After the level's block entities ticked: the crafters looked at or at work tell their
/// clients what they show (`CRAFTER_KEY`), when it changed ([`Shown`]).
pub fn show_crafters(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut touched = with_world(|w| w.dims[dim].crafting.clone()).unwrap_or_default();
    SHOW.with_borrow_mut(|s| {
        s.retain(|&(d, p)| {
            if d == dim {
                touched.push(p);
            }
            d != dim
        })
    });
    touched.sort();
    touched.dedup();
    for pos in touched {
        if crafter_at(lv, pos).is_none() {
            forget(dim, pos);
            continue;
        }
        let crafter = with_world(|w| w.dims[dim].crafters.get(&pos).cloned())
            .flatten()
            .unwrap_or_default();
        let phase = crafter.phase;
        let now = lv.game_time();
        let new = Told {
            phase,
            at: now,
            count_down: crafter.count_down,
            step: crafter::count_down_speed(lv.speed(pos)),
        };
        let told = TOLD.with_borrow_mut(|t| {
            let e = t.entry((dim, pos)).or_insert(new);
            if (e.phase, e.step) != (new.phase, new.step) {
                *e = new;
            }
            *e
        });
        let Some(entity) = crate::glue::fluids::shown_entity(lv, pos) else {
            continue;
        };
        let last = SHOWN.with_borrow_mut(|s| s.remove(&(dim, pos)));
        let before = CRAFTED.with_borrow(|c| c.get(&(dim, pos)).cloned());
        let before = before.filter(|grid| {
            phase == Phase::Crafting
                && last.as_ref().is_none_or(|l| {
                    l.entity != entity || l.told.phase == Phase::Crafting || l.grid != *grid
                })
        });
        let shown = Shown {
            entity,
            told,
            covered: crafter_covered(dim, pos),
            grid: crafter.grid,
            slot: lv.slot(pos, 0),
            before,
        };
        if last.as_ref() == Some(&shown) {
            SHOWN.with_borrow_mut(|s| s.insert((dim, pos), shown));
            continue;
        }
        // Only the grid it crafted, sent by now, leaves its data: nothing to send.
        let quiet = last.is_some_and(|mut l| l.before.take().is_some() && l == shown);
        let tag = crate::platform::Tag::Compound(shown.tag(&*lv.host));
        let Some(mut data) = entity.data(&*lv.host) else {
            continue;
        };
        if data.get(&CRAFTER_KEY.into()) != Some(&tag) {
            data.insert(CRAFTER_KEY.into(), tag);
            let replaced = if quiet {
                entity.replace_data_quiet(&mut *lv.host, data)
            } else {
                entity.replace_data(&mut *lv.host, data)
            };
            if replaced.is_err() {
                continue;
            }
        }
        CRAFTED.with_borrow_mut(|c| c.remove(&(dim, pos)));
        SHOWN.with_borrow_mut(|s| s.insert((dim, pos), shown));
    }
}

/// `MechanicalCrafterBlockEntity.tick` at the crafter's turn in the level's block-entity order,
/// after its `KineticBlockEntity.tick`: its lazy tick (rate 20) or a change of its slot looks at
/// it again (`checkCompletedRecipe(false)`); then, unless it is `ACCEPTING`, a crafter newly
/// powered starts its chain with what it has (`wasPoweredBefore`, `checkCompletedRecipe(true)`:
/// gaps are empty cells; covers don't count), and one at work runs its phases: the grid
/// assembles, is passed on to the crafter pointed at (`EXPORTING`, 1000), the last one crafts
/// (2000) and puts the result out, trying again at each lazy tick, or each tick on to a belt.
pub(crate) fn crafter_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some((check, accepting, power, working, retry)) = with_world(|w| {
        let d = &mut w.dims[dim];
        let lazy = d.crafters.get_mut(&pos).is_some_and(|c| c.lazy.tick());
        let phase = d.crafters.get(&pos).map(|c| c.phase);
        let retry = lazy || phase != Some(Phase::Inserting);
        let lazy = lazy && phase == Some(Phase::Idle);
        let changed = d.crafter_checks.contains(&pos);
        d.crafter_checks.retain(|p| *p != pos);
        let accepting = phase == Some(Phase::Accepting);
        let power = !accepting && d.crafter_power_checks.contains(&pos);
        if power {
            d.crafter_power_checks.retain(|p| *p != pos);
        }
        (
            lazy || changed,
            accepting,
            power,
            d.crafting.contains(&pos),
            retry,
        )
    }) else {
        return;
    };
    if check {
        crafter_check(lv, pos, false);
    }
    if check || working {
        SHOW.with_borrow_mut(|s| s.push((dim, pos)));
    }
    if accepting {
        return;
    }
    if power && crafter_at(lv, pos).is_some() {
        let powered = lv.has_neighbor_signal(pos);
        let rose = with_world(|w| {
            let d = &mut w.dims[dim];
            if powered {
                d.crafter_unpowered.remove(&pos)
            } else {
                d.crafter_unpowered.insert(pos);
                false
            }
        }) == Some(true);
        if rose {
            crafter_check(lv, pos, true);
        }
    }
    if with_world(|w| w.dims[dim].crafting.contains(&pos)) == Some(true)
        && (retry || targets_belt(lv, pos))
    {
        crafter_work(lv, pos);
    }
}

/// The ingredients of crafters that went, dropped where they stood, and what the crafters of their
/// chains held and what waited in their slots (`ejectWholeGrid`), thrown out in front of them
/// (`eject`); those tell their clients they are idle again. What was kept of those that went is
/// forgotten.
pub fn drop_removed(lv: &mut ServerLevel<'_>) -> bool {
    let dim = lv.dim;
    let (drops, ejected, shown, removed) = with_world(|w| {
        w.settle_chains(dim);
        w.cut_chains_came(dim, |p| {
            (crate::glue::column_told(dim, [p[0] >> 4, p[2] >> 4]) && lv.is_loaded(p))
                .then(|| (lv.block(p), !crate::glue::entity_data::unread(dim, p)))
        });
        let d = &mut w.dims[dim];
        (
            std::mem::take(&mut d.crafter_drops),
            std::mem::take(&mut d.crafter_ejected),
            std::mem::take(&mut d.crafter_shown),
            std::mem::take(&mut d.crafter_removed),
        )
    })
    .unwrap_or_default();
    let mut any = !drops.is_empty() || !shown.is_empty();
    for p in removed {
        forget(dim, p);
    }
    SHOW.with_borrow_mut(|s| s.extend(shown.into_iter().map(|p| (dim, p))));
    for (p, cell) in drops {
        let at = eject_at(lv, p);
        drop_cell(lv, at, &cell);
    }
    for p in ejected {
        if crafter_at(lv, p).is_some()
            && let Some(waiting) = lv.slot(p, 0)
            && lv.set_slots_at(&[(p, 0, None)])
        {
            let at = eject_at(lv, p);
            lv.spawn_stack(at, waiting, [0.0; 3]);
            any = true;
        }
    }
    any
}

/// `isTargetingBelt`.
fn targets_belt(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    crafter_at(lv, pos).is_some_and(|(facing, pointing)| {
        let dir = crafter::target(facing, pointing);
        super::direct_input(lv, super::step(pos, dir, 1), dir)
    })
}

/// `checkCompletedRecipe`: an idle, turning crafter holding an item (or newly powered) starts
/// its chain when every one holds an item (`begin`).
fn crafter_check(lv: &mut ServerLevel<'_>, pos: [i32; 3], powered_start: bool) {
    let dim = lv.dim;
    // One of its chain went earlier in this tick: what waits is thrown out, and starts nothing.
    if with_world(|w| w.dims[dim].crafter_ejected.contains(&pos)) == Some(true) {
        drop_removed(lv);
    }
    let idle = with_world(|w| w.dims[dim].crafters.get(&pos).map(|c| c.phase)).flatten()
        == Some(Phase::Idle);
    let rpm = lv.speed(pos);
    // `hasItemOrCover`.
    let filled = |lv: &ServerLevel<'_>, p: [i32; 3]| {
        crafter_slot(lv, p).is_some() || !powered_start && crafter_covered(dim, p)
    };
    if !idle || rpm == 0.0 || !powered_start && !filled(lv, pos) {
        return;
    }
    let Some(chain) = crafter_chain(lv, pos, filled, powered_start) else {
        return;
    };
    // Each slot's stack as a cell, before any is taken: a chain with one the grid can't keep
    // whole doesn't start.
    let mut cells: Vec<([i32; 3], Option<ItemStack>, Option<Stack>)> = Vec::new();
    for &p in &chain {
        let stack = lv.slot(p, 0);
        let cell = match &stack {
            Some(s) => match grid_stacks::cell_of(&*lv.host, s) {
                Some(c) => Some(c),
                None => return,
            },
            None => None,
        };
        cells.push((p, stack, cell));
    }
    let holding = cells.iter().filter(|(_, stack, _)| stack.is_some());
    let clear: Vec<_> = holding.map(|(p, ..)| (*p, 0, None)).collect();
    if !lv.set_slots_at(&clear) {
        return;
    }
    for (p, _, cell) in cells {
        let first = crafters_preceding(lv, p).is_empty();
        with_world(|w| {
            let d = &mut w.dims[dim];
            let c = d.crafters.entry(p).or_default();
            c.grid = cell.into_iter().map(|i| ((0, 0), i)).collect();
            c.phase = if first {
                Phase::Assembling
            } else {
                Phase::Accepting
            };
            c.count_down = 1;
            d.unsaved.push(column(p));
            if !d.crafting.contains(&p) {
                d.crafting.push(p);
            }
        });
    }
}

/// The phases of a crafter at work.
fn crafter_work(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let speed = crafter::count_down_speed(lv.speed(pos));
    let Some(c) = with_world(|w| w.dims[dim].crafters.get(&pos).cloned()).flatten() else {
        return;
    };
    let mut cd = c.count_down;
    match c.phase {
        Phase::Assembling | Phase::Exporting | Phase::Crafting => {
            let prev = cd;
            cd -= speed;
            // `tick` halfway through a craft: the click at pitch 2 and the craft's own sound.
            if crafter::craft_sound_due(c.phase, prev, cd) {
                super::play_sounds(
                    lv,
                    pos,
                    crate::platform::SoundSource::Blocks,
                    crafter::craft_sound(),
                );
            }
            with_world(|w| {
                if let Some(x) = w.dims[dim].crafters.get_mut(&pos) {
                    x.count_down = cd.max(0);
                }
            });
            if cd >= 0 {
                return;
            }
        }
        Phase::Inserting => {
            crafter_insert(lv, pos);
            return;
        }
        _ => return,
    }
    match c.phase {
        Phase::Assembling => {
            if crafter_target(lv, pos).is_some() {
                let empty = c.grid.is_empty();
                with_world(|w| {
                    if let Some(x) = w.dims[dim].crafters.get_mut(&pos) {
                        x.phase = Phase::Exporting;
                        x.count_down = if empty { 0 } else { 1000 };
                    }
                    w.mark_unsaved(dim, pos);
                });
                return;
            }
            // The grid's own stacks; a cell the game can't make makes nothing.
            let host = &*lv.host;
            let stacks: Option<Vec<ItemStack>> = c
                .grid
                .iter()
                .map(|(_, cell)| grid_stacks::stack_of(host, cell))
                .collect();
            // What the ingredients leave (`getCraftingRemainingItem`), after the result.
            let containers: Option<Vec<Stack>> = stacks.as_ref().map(|stacks| {
                stacks
                    .iter()
                    .filter_map(|s| host.item_crafting_remainder(s))
                    .filter_map(|r| grid_stacks::cell_of(host, &r))
                    .collect()
            });
            let made = stacks
                .as_ref()
                .and_then(|stacks| crafter_recipe(lv, &c.grid, stacks))
                .and_then(|out| grid_stacks::cell_of(&*lv.host, &out));
            match (made, containers) {
                (Some(result), Some(containers)) => {
                    CRAFTED.with_borrow_mut(|b| b.insert((dim, pos), c.grid));
                    with_world(|w| {
                        if let Some(x) = w.dims[dim].crafters.get_mut(&pos) {
                            x.grid = crafter::crafted(result, containers);
                            x.phase = Phase::Crafting;
                            x.count_down = 2000;
                        }
                        w.mark_unsaved(dim, pos);
                    });
                }
                _ => crafters_eject(lv, pos),
            }
        }
        Phase::Exporting => {
            let Some(t) = crafter_target(lv, pos) else {
                crafters_eject(lv, pos);
                return;
            };
            let Some((_, pointing)) = crafter_at(lv, pos) else {
                return;
            };
            let (ox, oy) = pointing.merge_offset();
            // `tick`: `CRAFTER_CLICK` at the size the target holds then, when the grid had an
            // item (`onlyEmptyItems`).
            let empty = c.grid.is_empty();
            let target_size = with_world(|w| {
                let d = &mut w.dims[dim];
                d.unsaved.push(column(pos));
                d.unsaved.push(column(t));
                let grid = d.crafters.get_mut(&pos).map(|x| {
                    x.phase = Phase::Waiting;
                    x.count_down = 0;
                    std::mem::take(&mut x.grid)
                });
                let tc = d.crafters.entry(t).or_default();
                tc.grid.extend(
                    grid.unwrap_or_default()
                        .into_iter()
                        .map(|((x, y), i)| ((x + ox, y + oy), i)),
                );
                tc.grid.len()
            })
            .unwrap_or(0);
            if !empty {
                super::play_sounds(
                    lv,
                    pos,
                    crate::platform::SoundSource::Blocks,
                    crafter::export_sound(target_size),
                );
            }
            // `continueIfAllPrecedingFinished` on the target.
            let preceding = crafters_preceding(lv, t);
            let all = with_world(|w| {
                preceding
                    .iter()
                    .all(|p| w.dims[dim].crafters.get(p).map(|c| c.phase) == Some(Phase::Waiting))
            })
            .unwrap_or(false);
            if all {
                with_world(|w| {
                    let d = &mut w.dims[dim];
                    // They wait (taking nothing in) until the chain is done.
                    for p in &preceding {
                        d.crafting.retain(|q| q != p);
                    }
                    if let Some(x) = d.crafters.get_mut(&t) {
                        x.phase = Phase::Assembling;
                        x.count_down = 1;
                    }
                    // It works from its next turn, whether or not it was at work before (one
                    // idle when the grid came is not on the list yet).
                    if !d.crafting.contains(&t) {
                        d.crafting.push(t);
                    }
                    d.unsaved.push(column(t));
                });
            }
        }
        Phase::Crafting => crafter_insert(lv, pos),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::processing::recipes::{self, MechanicalRecipe};
    use crate::glue::trains::test_server::{BARREL, TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::prelude::PlayersHost as _;
    use crate::platform::{Compound, Tag};

    /// A crafter facing south, pointing up (at what is above it).
    const CRAFTER: &str = "create:mechanical_crafter[facing=south,pointing=up]";
    const CRAFTER_LEFT: &str = "create:mechanical_crafter[facing=south,pointing=left]";
    const POS: [i32; 3] = [0, 64, 0];
    const ABOVE: [i32; 3] = [0, 65, 0];
    const PLAYER: u128 = 7;
    const SWORD: &str = "minecraft:diamond_sword";
    const IRON_SWORD: &str = "minecraft:iron_sword";
    const STICK: &str = "minecraft:stick";
    const WRENCH: &str = "create:wrench";

    /// A creative motor facing south and a cogwheel on z: what turns a crafter beside them.
    const MOTOR_SOUTH: &str = "create:creative_motor[facing=south]";
    const COG_Z: &str = "create:cogwheel[axis=z]";

    fn run(test: &str, f: impl FnOnce(&mut TestServer)) {
        isolated_assembly(&format!("glue::processing::crafter::tests::{test}"), || {
            let (mut s, world) = TestServer::with_create(
                &[
                    (CRAFTER, 0),
                    (CRAFTER_LEFT, 1),
                    (MOTOR_SOUTH, 2),
                    (COG_Z, 1),
                ],
                &[SWORD, IRON_SWORD, STICK, WRENCH],
            );
            s.container(POS, CRAFTER, 1);
            s.whole_transactions = true;
            with_test_world(world, || f(&mut s));
        });
    }

    fn with(mut stack: ItemStack, patch: &[(&str, Tag)]) -> ItemStack {
        let c = Compound::from_iter(patch.iter().map(|(k, v)| ((*k).into(), v.clone())));
        stack.apply_components(&c).unwrap();
        stack
    }

    fn data(pairs: &[(&str, i32)]) -> Tag {
        Tag::Compound(Compound::from_iter(
            pairs.iter().map(|(k, v)| ((*k).into(), Tag::Int(*v))),
        ))
    }

    /// A named, damaged diamond sword with air in its custom data: a stack the grid refused.
    fn tank(s: &TestServer, name: &str, air: i32) -> ItemStack {
        let mut t = with(
            s.stack(SWORD, 1),
            &[
                ("minecraft:custom_name", Tag::String(name.into())),
                ("minecraft:custom_data", data(&[("air", air)])),
            ],
        );
        t.set_damage(5);
        t
    }

    fn same(a: &ItemStack, b: &ItemStack) -> bool {
        a.same_item(b) && a.same_components(b) && a.count() == b.count()
    }

    fn cell(s: &TestServer, stack: &ItemStack) -> Stack {
        grid_stacks::cell_of(s, stack).unwrap()
    }

    /// The crafter at [`POS`] about to assemble `grid` (its countdown run out).
    fn assembling(grid: Vec<Cell>) {
        with_world(|w| {
            let d = &mut w.dims[0];
            let c = d.crafters.entry(POS).or_default();
            c.grid = grid;
            c.phase = Phase::Assembling;
            c.count_down = -1;
            d.crafting.push(POS);
        });
    }

    fn phase() -> Phase {
        with_world(|w| w.dims[0].crafters[&POS].phase).unwrap()
    }

    fn grid() -> Vec<Cell> {
        with_world(|w| w.dims[0].crafters[&POS].grid.clone()).unwrap()
    }

    /// Runs the crafter's next phase now (its countdown run out).
    fn work(s: &mut TestServer) {
        with_world(|w| w.dims[0].crafters.get_mut(&POS).unwrap().count_down = -1);
        crafter_work(&mut s.level(), POS);
    }

    /// "AX" as `copy_from` `X` or not: a stick then a diamond sword make an iron sword whose
    /// file gives it a rarity and custom data of its own.
    fn upgrade(s: &TestServer, copy: Option<&str>, mirrored: bool) -> MechanicalRecipe {
        let key = |c: char| match c {
            'A' => Some(vec![STICK.to_owned()]),
            'X' => Some(vec![SWORD.to_owned()]),
            _ => None,
        };
        let result = with(
            s.stack(IRON_SWORD, 1),
            &[
                ("minecraft:rarity", Tag::String("epic".into())),
                ("minecraft:custom_data", data(&[("kept", 1)])),
            ],
        );
        MechanicalRecipe {
            shape: crafter::Shaped::parse(&["AX"], key, mirrored, (IRON_SWORD.into(), 1), copy)
                .unwrap(),
            result,
        }
    }

    fn recipes_of(m: Vec<MechanicalRecipe>) {
        recipes::set_test_recipes(recipes::Recipes {
            mechanical_crafting: m,
            ..recipes::Recipes::default()
        });
    }

    #[test]
    fn a_stack_with_components_goes_in_whole_by_hand_and_handler() {
        run(
            "a_stack_with_components_goes_in_whole_by_hand_and_handler",
            |s| {
                let t = tank(s, "Tank", 900);
                // Asked first: it would take one, and nothing changes.
                let left = crafter_handler_insert(&mut s.level(), POS, t.clone(), true);
                assert!(left.is_none());
                assert!(s.level().slot(POS, 0).is_none());
                let left = crafter_handler_insert(&mut s.level(), POS, t.clone(), false);
                assert!(left.is_none());
                assert!(same(&s.level().slot(POS, 0).unwrap(), &t));
                // A second has no room: it comes back whole.
                let back = crafter_handler_insert(&mut s.level(), POS, t.clone(), false).unwrap();
                assert!(same(&back, &t));
            },
        );
    }

    fn click(s: &mut TestServer, held: Option<&ItemStack>) -> bool {
        s.join(PLAYER);
        s.act(PLAYER, held);
        click_with(s, crate::platform::Hand::Main, held)
    }

    /// The wrench on the top edge of a crafter's back: their casings join, and part again.
    #[test]
    fn crafters_joined_with_the_wrench_share_a_casing() {
        run("crafters_joined_with_the_wrench_share_a_casing", |s| {
            s.place(ABOVE, CRAFTER_LEFT);
            for p in [POS, ABOVE] {
                s.place([p[0], p[1], p[2] - 1], "minecraft:air");
            }
            let groups = |s: &mut TestServer| {
                join_casings(&mut s.level());
                [POS, ABOVE].map(|p| s.groups.get(&p).copied())
            };
            let edge = |s: &mut TestServer, y| {
                crafter_edge(&mut s.level(), POS, Dir::North, [0.5, y, 0.0])
            };
            assert!(!edge(s, 64.5));
            assert_eq!(groups(s), [None; 2]);
            assert!(edge(s, 64.9));
            assert_eq!(s.sounds, ["minecraft:entity.item_frame.add_item"]);
            let [one, other] = groups(s);
            assert!(one.is_some() && one == other);
            // Read again with their column, which keeps no groups.
            s.groups.clear();
            for p in [POS, ABOVE] {
                let input = with_world(|w| w.dims[0].crafter_inputs[&p].clone()).unwrap();
                let tag = Tag::Compound(super::super::persist::crafter_input_tag(&input));
                let saved = Compound::from_iter([(super::super::persist::INPUT.into(), tag)]);
                super::super::persist::load_entity(0, p, Block::MechanicalCrafter, &saved);
            }
            assert_eq!(groups(s), [one, other]);
            assert!(edge(s, 64.9));
            assert_eq!(groups(s), [None; 2]);
        });
    }

    /// A crafter whose slot holds an item of a mod that is gone, or that refuses the write.
    #[test]
    fn a_hand_keeps_what_a_crafter_refuses() {
        run("a_hand_keeps_what_a_crafter_refuses", |s| {
            let held = s.stack(STICK, 5);
            let kept = [(STICK.to_owned(), 5)];
            s.unknown_slots.insert((POS, 0));
            assert!(click(s, Some(&held)));
            assert_eq!(s.carried(PLAYER), kept);
            assert_eq!(s.unknown_slots.len(), 1);
            s.unknown_slots.clear();
            s.refuse_slots.insert(POS);
            assert!(click(s, Some(&held)));
            assert_eq!(s.carried(PLAYER), kept);
        });
    }

    fn click_with(
        s: &mut TestServer,
        hand: crate::platform::Hand,
        held: Option<&ItemStack>,
    ) -> bool {
        let player = s.player(PLAYER).unwrap();
        let click = crate::platform::__private::parts_installation::block_click(
            crate::platform::LogicalSide::Server,
            crate::platform::LevelDimension::Overworld,
            POS,
            crate::platform::BlockHit::new([0.5, 64.5, 1.0], [0, 0, 1], false),
            hand,
            held,
            (PLAYER, 0),
        );
        let main = hand == crate::platform::Hand::Main;
        use_crafter(&mut s.level(), POS, &click, player, main)
    }

    /// `MechanicalCrafterBlock.useItemOn`: a stack in the off hand goes in, an empty off hand
    /// takes nothing out.
    #[test]
    fn the_off_hand_fills_a_crafter_but_does_not_empty_it() {
        run("the_off_hand_fills_a_crafter_but_does_not_empty_it", |s| {
            use crate::platform::Hand;
            let t = tank(s, "Tank", 900);
            s.join(PLAYER);
            s.act(PLAYER, None);
            let slots = &mut s.fake.players.get_mut(PLAYER).unwrap().slots;
            slots.insert(-106, t.clone());
            assert!(click_with(s, Hand::Off, Some(&t)));
            assert!(same(&s.level().slot(POS, 0).unwrap(), &t));
            assert!(s.carried(PLAYER).is_empty());
            assert!(click_with(s, Hand::Off, None));
            assert!(s.level().slot(POS, 0).is_some());
        });
    }

    #[test]
    fn a_hand_takes_the_slots_stack_back_only_with_the_same_components() {
        run(
            "a_hand_takes_the_slots_stack_back_only_with_the_same_components",
            |s| {
                let t = tank(s, "Tank", 900);
                s.put_slot(POS, 0, Some(t.clone()));
                // Another sword in hand goes in, if anything: the slot is full, it stays.
                let plain = s.stack(SWORD, 1);
                assert!(click(s, Some(&plain)));
                assert!(same(&s.level().slot(POS, 0).unwrap(), &t));
                // An empty hand takes it back whole.
                assert!(click(s, None));
                assert!(s.level().slot(POS, 0).is_none());
                let p = s.fake.players.get_mut(PLAYER).unwrap();
                let has: Vec<ItemStack> = p.given.iter().chain(p.slots.values()).cloned().collect();
                assert!(has.iter().any(|g| same(g, &t)), "{has:?}");
                // A wrench takes back a wrench only of the same components
                // (`isSameItemSameComponents`).
                let named = with(
                    s.stack(WRENCH, 1),
                    &[("minecraft:custom_name", Tag::String("Mine".into()))],
                );
                s.put_slot(POS, 0, Some(named.clone()));
                let wrench = s.stack(WRENCH, 1);
                assert!(!click(s, Some(&wrench)));
                assert!(same(&s.level().slot(POS, 0).unwrap(), &named));
                assert!(click(s, Some(&named)));
                assert!(s.level().slot(POS, 0).is_none());
            },
        );
    }

    /// Its clients are shown the whole stack in its slot and its grid (Create sends its
    /// `Inventory` and `GroupedItems`), not its grid before it crafted; a plain cell by its id
    /// alone.
    #[test]
    fn clients_are_shown_whole_stacks() {
        run("clients_are_shown_whole_stacks", |s| {
            s.entity_data.insert(POS, Compound::new());
            let t = tank(s, "Tank", 900);
            s.put_slot(POS, 0, Some(t.clone()));
            let (whole, stick) = (cell(s, &t), cell(s, &s.stack(STICK, 1)));
            with_world(|w| {
                let d = &mut w.dims[0];
                let c = d.crafters.entry(POS).or_default();
                c.grid = vec![((0, 0), whole.clone()), ((1, 0), stick)];
                c.phase = Phase::Crafting;
                d.crafting.push(POS);
            });
            show_crafters(&mut s.level());
            let Some(Tag::Compound(c)) = s.entity_data[&POS].get(&CRAFTER_KEY.into()).cloned()
            else {
                panic!("not shown: {:?}", s.entity_data[&POS]);
            };
            let slot = grid_stacks::shown_stack(s, c.get(&"N".into()), c.get(&"I".into()));
            assert!(same(&slot.unwrap(), &t));
            let g = grid_stacks::shown_grid(s, c.get(&"G".into()));
            assert_eq!(
                g.iter().map(|(at, _)| *at).collect::<Vec<_>>(),
                [(0, 0), (1, 0)]
            );
            assert!(same(&g[0].1, &t));
            assert!(same(&g[1].1, &s.stack(STICK, 1)));
            assert!(!c.contains_key(&"B".into()));
            let Some(Tag::List(cells)) = c.get(&"G".into()) else {
                panic!()
            };
            assert!(matches!(&cells[1], Tag::Compound(e) if !e.contains_key(&"item".into())));
            // A plain stack in the slot: its id alone.
            s.put_slot(POS, 0, Some(s.stack(STICK, 1)));
            SHOW.with_borrow_mut(|v| v.push((0, POS)));
            show_crafters(&mut s.level());
            let Some(Tag::Compound(c)) = s.entity_data[&POS].get(&CRAFTER_KEY.into()).cloned()
            else {
                panic!()
            };
            assert!(!c.contains_key(&"N".into()));
            assert_eq!(c.get(&"I".into()), Some(&Tag::String(STICK.into())));
        });
    }

    /// A crafter shown again as it was is neither encoded nor written again; another block
    /// entity in its place (replaced, or its chunk reloaded) is shown anew.
    #[test]
    fn a_crafter_is_shown_again_only_when_it_or_its_block_entity_changed() {
        run(
            "a_crafter_is_shown_again_only_when_it_or_its_block_entity_changed",
            |s| {
                fn show(s: &mut TestServer) -> Option<Tag> {
                    SHOW.with_borrow_mut(|v| v.push((0, POS)));
                    show_crafters(&mut s.level());
                    s.entity_data[&POS].get(&CRAFTER_KEY.into()).cloned()
                }
                s.entity_data.insert(POS, Compound::new());
                let t = tank(s, "Tank", 900);
                s.put_slot(POS, 0, Some(t.clone()));
                let first = show(s);
                assert!(first.is_some());
                s.entity_data
                    .get_mut(&POS)
                    .unwrap()
                    .insert(CRAFTER_KEY.into(), Tag::Int(0));
                assert_eq!(show(s), Some(Tag::Int(0)));
                s.remove_entity(POS);
                s.container(POS, CRAFTER, 1);
                s.put_slot(POS, 0, Some(t));
                s.entity_data.insert(POS, Compound::new());
                assert_eq!(show(s), first);
            },
        );
    }

    /// What was kept of a crafter (shown, told) is forgotten when it breaks, when a moving
    /// structure takes it, and when its chunk unloads.
    #[test]
    fn what_was_kept_of_a_crafter_that_went_is_forgotten() {
        run("what_was_kept_of_a_crafter_that_went_is_forgotten", |s| {
            let kept = || {
                [
                    SHOWN.with_borrow(|m| m.contains_key(&(0, POS))),
                    TOLD.with_borrow(|m| m.contains_key(&(0, POS))),
                    CRAFTED.with_borrow(|m| m.contains_key(&(0, POS))),
                ]
            };
            let crafter_state = crate::glue::states::id(s.state(CRAFTER)).unwrap();
            let shown = |s: &mut TestServer| {
                s.entity_data.insert(POS, Compound::new());
                let t = tank(s, "Tank", 900);
                s.put_slot(POS, 0, Some(t));
                with_world(|w| {
                    let d = &mut w.dims[0];
                    d.crafters.entry(POS).or_default().phase = Phase::Crafting;
                    d.crafting.push(POS);
                });
                show_crafters(&mut s.level());
                CRAFTED.with_borrow_mut(|c| c.insert((0, POS), Vec::new()));
                assert_eq!(kept(), [true; 3]);
            };
            shown(s);
            s.place(POS, "minecraft:air");
            with_world(|w| w.apply_block_change(0, POS, crafter_state, 0, false));
            drop_removed(&mut s.level());
            assert_eq!(kept(), [false; 3]);
            s.container(POS, CRAFTER, 1);
            shown(s);
            super::super::carried::carry_out(
                &s.level(),
                POS,
                create_engine::Block::MechanicalCrafter,
                &mut Compound::new(),
            );
            drop_removed(&mut s.level());
            assert_eq!(kept(), [false; 3]);
            shown(s);
            with_world(|w| w.column_unloaded(0, POS[0] >> 4, POS[2] >> 4));
            drop_removed(&mut s.level());
            assert_eq!(kept(), [false; 3]);
        });
    }

    #[test]
    fn a_mechanical_result_from_the_file_keeps_its_components() {
        run(
            "a_mechanical_result_from_the_file_keeps_its_components",
            |s| {
                let recipe = upgrade(s, None, true);
                let file = recipe.result.clone();
                recipes_of(vec![recipe]);
                let t = tank(s, "Tank", 900);
                assembling(vec![
                    ((0, 0), cell(s, &s.stack(STICK, 1))),
                    ((1, 0), cell(s, &t)),
                ]);
                work(s);
                assert_eq!(phase(), Phase::Crafting);
                let made = grid_stacks::stack_of(s, &grid()[0].1).unwrap();
                assert!(same(&made, &file));
                let c = made.components().unwrap().as_nbt();
                assert_eq!(
                    c.get(&"minecraft:rarity".into()),
                    Some(&Tag::String("epic".into()))
                );
                assert_eq!(
                    c.get(&"minecraft:custom_data".into()),
                    Some(&data(&[("kept", 1)]))
                );
            },
        );
    }

    /// `lazyTick`: a crafter facing anything but a belt tries again every 21 ticks.
    #[test]
    fn a_blocked_result_is_tried_again_at_each_lazy_tick() {
        run("a_blocked_result_is_tried_again_at_each_lazy_tick", |s| {
            s.container(ABOVE, BARREL, 1);
            s.put_slot(ABOVE, 0, Some(s.stack(STICK, 64)));
            s.whole_transactions = false;
            assembling(vec![((0, 0), cell(s, &s.stack(IRON_SWORD, 1)))]);
            with_world(|w| {
                w.dims[0].crafters.get_mut(&POS).unwrap().phase = Phase::Inserting;
            });
            crafter_turn(&mut s.level(), POS);
            assert_eq!(phase(), Phase::Inserting);
            s.put_slot(ABOVE, 0, None);
            let waited = (1..50).find(|_| {
                crafter_turn(&mut s.level(), POS);
                s.barrel_slot(ABOVE).is_some()
            });
            assert!(waited.is_some_and(|w| w > 15), "{waited:?}");
        });
    }

    #[test]
    fn a_blocked_result_waits_whole_through_a_save() {
        run("a_blocked_result_waits_whole_through_a_save", |s| {
            recipes_of(vec![upgrade(s, Some("X"), true)]);
            // A barrel above, full of something else.
            s.container(ABOVE, BARREL, 1);
            s.put_slot(ABOVE, 0, Some(s.stack(STICK, 64)));
            let t = tank(s, "Tank", 900);
            assembling(vec![
                ((0, 0), cell(s, &s.stack(STICK, 1))),
                ((1, 0), cell(s, &t)),
            ]);
            work(s);
            let made = grid()[0].1.clone();
            // The barrel's handler is the SDK fake's, reached through its own transactions.
            s.whole_transactions = false;
            work(s);
            assert_eq!(phase(), Phase::Inserting);
            assert_eq!(grid(), vec![((0, 0), made.clone())]);
            // Saved and read back as a loaded block entity would be: the same stack.
            let mut saved = Compound::new();
            let c = with_world(|w| w.dims[0].crafters[&POS].clone()).unwrap();
            crate::glue::processing::persist::write_crafter_for_test(&c, &mut saved);
            with_world(|w| {
                w.dims[0].crafters.remove(&POS);
                w.dims[0].crafting.clear();
            });
            crate::glue::processing::persist::load_entity(
                0,
                POS,
                create_engine::Block::MechanicalCrafter,
                &saved,
            );
            assert_eq!(phase(), Phase::Inserting);
            assert_eq!(grid(), vec![((0, 0), made.clone())]);
            assert_eq!(with_world(|w| w.dims[0].crafting.clone()), Some(vec![POS]));
            // Room again: it goes in, as it is.
            s.put_slot(ABOVE, 0, None);
            work(s);
            let put = s.barrel_slot(ABOVE).cloned().unwrap();
            assert!(same(&put, &grid_stacks::stack_of(s, &made).unwrap()));
        });
    }

    #[test]
    fn a_broken_crafters_cells_drop_whole() {
        run("a_broken_crafters_cells_drop_whole", |s| {
            let t = tank(s, "Tank", 900);
            let c = cell(s, &t);
            with_world(|w| w.dims[0].crafter_drops.push((POS, c)));
            s.dropped_stacks.clear();
            drop_removed(&mut s.level());
            assert_eq!(s.dropped_stacks.len(), 1);
            assert!(same(&s.dropped_stacks[0], &t));
        });
    }

    #[test]
    fn a_grid_no_recipe_takes_throws_out_its_stacks_as_they_were() {
        run(
            "a_grid_no_recipe_takes_throws_out_its_stacks_as_they_were",
            |s| {
                recipes_of(Vec::new());
                let (t, stick) = (tank(s, "Tank", 900), s.stack(STICK, 1));
                assembling(vec![((0, 0), cell(s, &stick)), ((1, 0), cell(s, &t))]);
                s.dropped_stacks.clear();
                work(s);
                assert_eq!(phase(), Phase::Idle);
                assert_eq!(s.dropped_stacks.len(), 2);
                assert!(s.dropped_stacks.iter().any(|d| same(d, &t)));
                assert!(s.dropped_stacks.iter().any(|d| same(d, &stick)));
            },
        );
    }

    #[test]
    fn a_crafting_recipe_for_hands_only_is_not_crafted() {
        run("a_crafting_recipe_for_hands_only_is_not_crafted", |s| {
            recipes_of(Vec::new());
            let (t, stick) = (tank(s, "Tank", 900), s.stack(STICK, 1));
            let grid_of = |s: &TestServer| vec![((0, 0), cell(s, &stick)), ((1, 0), cell(s, &t))];
            s.crafting = Some(("x:iron_sword_manual_only", IRON_SWORD));
            assembling(grid_of(s));
            s.dropped_stacks.clear();
            work(s);
            assert_eq!(phase(), Phase::Idle);
            assert_eq!(s.dropped_stacks.len(), 2);
            s.crafting = Some(("x:iron_sword", IRON_SWORD));
            assembling(grid_of(s));
            work(s);
            assert_eq!(phase(), Phase::Crafting);
            let made = grid_stacks::stack_of(s, &grid()[0].1).unwrap();
            assert!(same(&made, &s.stack(IRON_SWORD, 1)));
        });
    }

    #[test]
    fn a_hand_only_crafting_match_leaves_the_grid_to_mechanical_crafting() {
        run(
            "a_hand_only_crafting_match_leaves_the_grid_to_mechanical_crafting",
            |s| {
                let recipe = upgrade(s, None, true);
                let file = recipe.result.clone();
                recipes_of(vec![recipe]);
                s.crafting = Some(("x:stick_manual_only", STICK));
                let t = tank(s, "Tank", 900);
                assembling(vec![
                    ((0, 0), cell(s, &s.stack(STICK, 1))),
                    ((1, 0), cell(s, &t)),
                ]);
                work(s);
                assert_eq!(phase(), Phase::Crafting);
                let made = grid_stacks::stack_of(s, &grid()[0].1).unwrap();
                assert!(same(&made, &file));
            },
        );
    }

    /// A stack whose components can't be written as bytes stays out of the grid whole, rather
    /// than go in as a plain one.
    #[test]
    fn a_stack_whose_components_cant_be_written_stays_out() {
        run("a_stack_whose_components_cant_be_written_stays_out", |s| {
            let long = with(
                s.stack(SWORD, 1),
                &[(
                    "minecraft:custom_name",
                    Tag::String("x".repeat(70_000).as_str().into()),
                )],
            );
            assert!(grid_stacks::cell_of(s, &long).is_none());
            for simulate in [true, false] {
                let back = crafter_handler_insert(&mut s.level(), POS, long.clone(), simulate);
                assert!(same(&back.unwrap(), &long));
                assert!(s.level().slot(POS, 0).is_none());
            }
            // Put in its slot all the same, it starts nothing and keeps it.
            s.put_slot(POS, 0, Some(long.clone()));
            crafter_check(&mut s.level(), POS, true);
            assert!(with_world(|w| w.dims[0].crafting.is_empty()).unwrap());
            assert!(same(&s.level().slot(POS, 0).unwrap(), &long));
        });
    }

    /// A crafter handed a grid while idle (not at work, so not on the list) assembles at its next
    /// turn, without waiting for a reload.
    #[test]
    fn an_idle_crafter_handed_a_grid_works_on_at_once() {
        run("an_idle_crafter_handed_a_grid_works_on_at_once", |s| {
            recipes_of(Vec::new());
            s.container(ABOVE, CRAFTER, 1);
            let stick = s.stack(STICK, 1);
            with_world(|w| {
                let d = &mut w.dims[0];
                let c = d.crafters.entry(POS).or_default();
                c.grid = vec![((0, 0), grid_stacks::cell_of(s, &stick).unwrap())];
                c.phase = Phase::Exporting;
                d.crafting = vec![POS];
                d.crafters.remove(&ABOVE);
            });
            work(s);
            let (above, working) = with_world(|w| {
                let d = &w.dims[0];
                (d.crafters[&ABOVE].clone(), d.crafting.clone())
            })
            .unwrap();
            assert_eq!(phase(), Phase::Waiting);
            assert_eq!(above.phase, Phase::Assembling);
            assert_eq!(above.grid, [((0, -1), cell(s, &stick))]);
            assert!(working.contains(&ABOVE), "{working:?}");
            // Its next turn: nothing above it, no recipe for a stick; the grid is thrown out.
            with_world(|w| w.dims[0].crafters.get_mut(&ABOVE).unwrap().count_down = -1);
            s.dropped_stacks.clear();
            crafter_turn(&mut s.level(), ABOVE);
            assert_eq!(
                with_world(|w| w.dims[0].crafters[&ABOVE].phase),
                Some(Phase::Idle)
            );
            assert_eq!(s.dropped_stacks.len(), 1);
            assert!(same(&s.dropped_stacks[0], &stick));
        });
    }

    /// A crafter blocked putting its result out tries again each turn; its column is saved again
    /// only when something changed, not at each try.
    #[test]
    fn a_blocked_crafter_is_saved_again_only_when_it_changes() {
        run(
            "a_blocked_crafter_is_saved_again_only_when_it_changes",
            |s| {
                recipes_of(vec![upgrade(s, None, true)]);
                s.container(ABOVE, BARREL, 1);
                s.put_slot(ABOVE, 0, Some(s.stack(STICK, 64)));
                let t = tank(s, "Tank", 900);
                assembling(vec![
                    ((0, 0), cell(s, &s.stack(STICK, 1))),
                    ((1, 0), cell(s, &t)),
                ]);
                work(s);
                s.whole_transactions = false;
                let unsaved = || with_world(|w| w.take_unsaved(0)).unwrap();
                unsaved();
                // Crafting → inserting: saved.
                work(s);
                assert_eq!(phase(), Phase::Inserting);
                assert_eq!(unsaved(), [(0, 0)]);
                // Blocked again and again: nothing to save.
                for _ in 0..3 {
                    work(s);
                    assert_eq!(phase(), Phase::Inserting);
                    assert_eq!(unsaved(), []);
                }
                // Room again: it goes, and that is saved.
                s.put_slot(ABOVE, 0, None);
                work(s);
                assert!(s.barrel_slot(ABOVE).is_some());
                assert_eq!(unsaved(), [(0, 0)]);
            },
        );
    }

    /// Three crafters up the y axis, each pointing at the one above, turned by a motor through a
    /// cogwheel beside the lowest.
    fn turning_chain(s: &mut TestServer) -> [[i32; 3]; 3] {
        let chain = [POS, ABOVE, [0, 66, 0]];
        let (motor, cog) = ([1, 64, -1], [1, 64, 0]);
        for p in &chain[1..] {
            s.container(*p, CRAFTER, 1);
        }
        s.place(cog, COG_Z);
        s.place(motor, MOTOR_SOUTH);
        let id = |s: &TestServer, n| crate::glue::states::id(s.state(n)).unwrap();
        let (crafter_state, cog_state, motor_state) =
            (id(s, CRAFTER), id(s, COG_Z), id(s, MOTOR_SOUTH));
        with_world(|w| {
            for p in chain {
                w.apply_block_change(0, p, 0, crafter_state, false);
            }
            w.apply_block_change(0, cog, 0, cog_state, false);
            w.apply_block_change(0, motor, 0, motor_state, false);
            w.read_motor_setting(0, motor, 16);
            w.tick(0, &mut Vec::new());
        });
        for p in chain {
            assert_ne!(s.level().speed(p), 0.0, "{p:?}");
        }
        chain
    }

    /// A package packed for a recipe starts the crafters with the recipe's empty slot left empty
    /// (`checkCompletedRecipe(true)`), where items put in one by one wait for the last crafter.
    #[test]
    fn an_unpacked_recipe_starts_the_crafters_around_its_empty_slots() {
        run(
            "an_unpacked_recipe_starts_the_crafters_around_its_empty_slots",
            |s| {
                let chain = turning_chain(s);
                with_world(|w| {
                    let inputs = &mut w.dims[0].crafter_inputs;
                    create_engine::crafter_input::toggle(inputs, chain[2], chain[1]);
                    create_engine::crafter_input::toggle(inputs, chain[1], chain[0]);
                });
                let stick = Some(s.stack(STICK, 1));
                let idle = |p| phase_at(p).is_none_or(|phase| phase == Phase::Idle);
                for p in [chain[0], chain[2]] {
                    assert!(s.level().set_slots(p, &[(0, stick.clone())]));
                    crafter_check(&mut s.level(), p, false);
                }
                assert!(chain.iter().all(|&p| idle(p)), "one is empty");
                let clear = chain.map(|p| (p, 0, None));
                assert!(s.level().set_slots_at(&clear));

                let items = [s.stack(STICK, 2)];
                let pattern = [stick.clone(), None, stick];
                let mut unpack =
                    |simulate| unpack_order(&mut s.level(), chain[1], &items, &pattern, simulate);
                assert!(unpack(true));
                assert!(chain.iter().all(|&p| idle(p)), "only looked at");
                assert!(unpack(false));
                assert!(!unpack(true), "at work, they take nothing");
                let grid = |p| with_world(|w| w.dims[0].crafters[&p].grid.len()).unwrap();
                assert_eq!(
                    chain.map(phase_at),
                    [
                        Some(Phase::Assembling),
                        Some(Phase::Accepting),
                        Some(Phase::Accepting),
                    ]
                );
                assert_eq!(chain.map(grid), [1, 0, 1]);
            },
        );
    }

    /// Its clients run a craft's countdown on from what they were told: power cut or put back
    /// midway, they are told again, so a stopped one stands where it is.
    #[test]
    fn a_crafter_s_clients_are_told_its_countdown_when_its_speed_changes() {
        run(
            "a_crafter_s_clients_are_told_its_countdown_when_its_speed_changes",
            |s| {
                turning_chain(s);
                let kind = crate::glue::kinetics::kind().unwrap();
                s.with_entity(POS, CRAFTER, kind, Compound::new());
                with_world(|w| {
                    let d = &mut w.dims[0];
                    let c = d.crafters.entry(POS).or_default();
                    c.phase = Phase::Crafting;
                    c.count_down = 2000;
                    d.crafting = vec![POS];
                });
                let shown = |s: &mut TestServer| {
                    show_crafters(&mut s.level());
                    match &s.entity_data[&POS][&CRAFTER_KEY.into()] {
                        Tag::Compound(c) => Clock::of(c).shown(s.game_time).0,
                        _ => unreachable!(),
                    }
                };
                let turn = |s: &mut TestServer, ticks: i64| {
                    for _ in 0..ticks {
                        s.game_time += 1;
                        crafter_work(&mut s.level(), POS);
                    }
                };
                let kept = || with_world(|w| w.dims[0].crafters[&POS].count_down).unwrap();
                assert_eq!(shown(s), 2000);
                turn(s, 70);
                assert_eq!((kept(), shown(s)), (2000 - 70 * 16, 2000 - 70 * 16));
                for (rpm, ticks) in [(0, 100), (32, 5)] {
                    with_world(|w| {
                        w.read_motor_setting(0, [1, 64, -1], rpm);
                        w.tick(0, &mut Vec::new());
                    });
                    assert_eq!(s.level().speed(POS).abs(), rpm as f32);
                    for _ in 0..ticks {
                        turn(s, 1);
                        assert_eq!(shown(s), kept(), "{rpm} rpm");
                    }
                }
                assert_eq!(kept(), 2000 - 70 * 16 - 5 * 32);
            },
        );
    }

    /// Three sticks up a column make an iron sword.
    fn three_sticks(s: &TestServer) -> MechanicalRecipe {
        let key = |c: char| (c == 'A').then(|| vec![STICK.to_owned()]);
        MechanicalRecipe {
            shape: crafter::Shaped::parse(
                &["A", "A", "A"],
                key,
                false,
                (IRON_SWORD.into(), 1),
                None,
            )
            .unwrap(),
            result: s.stack(IRON_SWORD, 1),
        }
    }

    fn phase_at(p: [i32; 3]) -> Option<Phase> {
        with_world(|w| w.dims[0].crafters.get(&p).map(|c| c.phase)).flatten()
    }

    /// Runs the phase of each crafter at work, in order, its countdown run out.
    fn work_all(s: &mut TestServer, chain: &[[i32; 3]]) {
        for &p in chain {
            let at_work = with_world(|w| {
                let d = &mut w.dims[0];
                let on = d.crafting.contains(&p);
                if on && let Some(c) = d.crafters.get_mut(&p) {
                    c.count_down = -1;
                }
                on
            })
            .unwrap();
            if at_work {
                crafter_work(&mut s.level(), p);
            }
        }
    }

    /// What clients are sent of a crafter in one tick: its phase, how many items its grid holds,
    /// and how many the grid it crafted held, when that is sent.
    type Sent = (i32, usize, Option<usize>);

    /// Works the crafters `order` a tick at a time, in that order, until the last is done
    /// crafting; what clients were sent of `of`, each time.
    fn sent_of(s: &mut TestServer, order: &[[i32; 3]], of: [i32; 3]) -> Vec<Sent> {
        let mut sent = Vec::new();
        for _ in 0..20 {
            s.game_time += 1;
            s.data_sent.clear();
            if phase_at(of) == Some(Phase::Crafting) {
                // Crafting takes many ticks: one of them, then all the rest.
                crafter_work(&mut s.level(), of);
            } else {
                work_all(s, order);
            }
            show_crafters(&mut s.level());
            let Tag::Compound(c) = &s.entity_data[&of][&CRAFTER_KEY.into()] else {
                unreachable!()
            };
            let len = |k: &str| match c.get(&k.into()) {
                Some(Tag::List(l)) => Some(l.len()),
                _ => None,
            };
            let Some(Tag::Int(phase)) = c.get(&"P".into()) else {
                unreachable!()
            };
            if s.data_sent.contains(&of) {
                sent.push((*phase, len("G").unwrap(), len("B")));
            } else {
                assert_eq!(len("B"), None, "kept in its data");
            }
        }
        sent
    }

    /// Whatever order the crafters tick in, the last one's clients learn the whole grid it
    /// crafted: as its grid before it crafts or, when it was handed the grid and crafted it in one
    /// tick, with the update that says it crafts, once, and then no longer in its data.
    #[test]
    fn the_grid_a_crafter_crafts_reaches_its_clients_in_any_tick_order() {
        run(
            "the_grid_a_crafter_crafts_reaches_its_clients_in_any_tick_order",
            |s| {
                let chain = turning_chain(s);
                let last = chain[2];
                recipes_of(vec![three_sticks(s)]);
                let stick = cell(s, &s.stack(STICK, 1));
                let (crafting, assembling) = (Phase::Crafting as i32, Phase::Assembling as i32);
                for reversed in [false, true] {
                    clear();
                    for p in chain {
                        s.entity_data.insert(p, Compound::new());
                    }
                    with_world(|w| {
                        let d = &mut w.dims[0];
                        for p in chain {
                            let c = d.crafters.entry(p).or_default();
                            c.grid = vec![((0, 0), stick.clone())];
                            c.phase = if p == POS {
                                Phase::Assembling
                            } else {
                                Phase::Accepting
                            };
                        }
                        d.crafting = chain.to_vec();
                    });
                    show_crafters(&mut s.level());
                    let mut order = chain;
                    if reversed {
                        order.reverse();
                    }
                    let sent = sent_of(s, &order, last);
                    let expected: &[Sent] = if reversed {
                        &[(assembling, 3, None), (crafting, 1, None)]
                    } else {
                        &[(crafting, 1, Some(3))]
                    };
                    assert_eq!(sent, expected, "reversed: {reversed}");
                }
            },
        );
    }

    /// A crafter alone goes from idle to crafting in one tick: its clients are sent its grid.
    #[test]
    fn a_crafter_alone_sends_the_grid_it_crafts() {
        run("a_crafter_alone_sends_the_grid_it_crafts", |s| {
            s.entity_data.insert(POS, Compound::new());
            SHOW.with_borrow_mut(|v| v.push((0, POS)));
            show_crafters(&mut s.level());
            recipes_of(vec![MechanicalRecipe {
                shape: crafter::Shaped::parse(
                    &["A"],
                    |c| (c == 'A').then(|| vec![STICK.to_owned()]),
                    false,
                    (IRON_SWORD.into(), 1),
                    None,
                )
                .unwrap(),
                result: s.stack(IRON_SWORD, 1),
            }]);
            let stick = cell(s, &s.stack(STICK, 1));
            assembling(vec![((0, 0), stick)]);
            let sent = sent_of(s, &[POS], POS);
            assert_eq!(sent, [(Phase::Crafting as i32, 1, Some(1))]);
        });
    }

    /// Breaking the middle of three crafters as the first hands its grid over throws out the
    /// whole chain (`ejectWholeGrid`): put back, it takes items again and crafts.
    #[test]
    fn a_chain_broken_while_handing_over_crafts_again_once_mended() {
        run(
            "a_chain_broken_while_handing_over_crafts_again_once_mended",
            |s| {
                recipes_of(vec![three_sticks(s)]);
                let chain = turning_chain(s);
                let [a, b, c] = chain;
                let stick = s.stack(STICK, 1);
                for p in chain {
                    assert!(
                        crafter_handler_insert(&mut s.level(), p, stick.clone(), false).is_none()
                    );
                }
                crafter_check(&mut s.level(), a, false);
                assert_eq!(phase_at(a), Some(Phase::Assembling));
                // A passes its grid to B: A waits, B assembles both.
                work_all(s, &[a]);
                assert_eq!(phase_at(a), Some(Phase::Exporting));
                work_all(s, &[a]);
                assert_eq!(phase_at(a), Some(Phase::Waiting));
                assert_eq!(phase_at(b), Some(Phase::Assembling));
                // B breaks.
                let crafter_state = crate::glue::states::id(s.state(CRAFTER)).unwrap();
                s.place(b, "minecraft:air");
                with_world(|w| w.apply_block_change(0, b, crafter_state, 0, false));
                s.dropped_stacks.clear();
                drop_removed(&mut s.level());
                // What B and C held drops: A's stick and B's (in B's grid) and C's.
                assert_eq!(s.dropped_stacks.len(), 3);
                assert!(s.dropped_stacks.iter().all(|d| same(d, &stick)));
                assert_eq!(
                    (phase_at(a), phase_at(c)),
                    (Some(Phase::Idle), Some(Phase::Idle))
                );
                assert!(with_world(|w| w.dims[0].crafting.is_empty()).unwrap());
                // Put back and fed again, as a hopper would.
                s.container(b, CRAFTER, 1);
                with_world(|w| w.apply_block_change(0, b, 0, crafter_state, false));
                for p in chain {
                    assert!(
                        crafter_handler_insert(&mut s.level(), p, stick.clone(), false).is_none(),
                        "{p:?}"
                    );
                }
                crafter_check(&mut s.level(), a, false);
                assert_eq!(phase_at(a), Some(Phase::Assembling));
                // A → B → C, C crafts and, with nothing to put it into, throws the result out.
                s.dropped_stacks.clear();
                for _ in 0..8 {
                    work_all(s, &chain);
                }
                assert_eq!(s.dropped_stacks.len(), 1, "{:?}", s.dropped_stacks);
                assert!(same(&s.dropped_stacks[0], &s.stack(IRON_SWORD, 1)));
                for p in chain {
                    assert_eq!(phase_at(p), Some(Phase::Idle), "{p:?}");
                }
            },
        );
    }

    /// `eject`: a crafter of a chain that breaks throws out what waits in the slots of the others,
    /// and none starts a round with it first.
    #[test]
    fn a_broken_chain_throws_out_what_waits_in_its_slots() {
        run("a_broken_chain_throws_out_what_waits_in_its_slots", |s| {
            let [a, b, c] = turning_chain(s);
            let stick = s.stack(STICK, 1);
            for p in [a, c] {
                let left = crafter_handler_insert(&mut s.level(), p, stick.clone(), false);
                assert!(left.is_none());
            }
            let crafter_state = crate::glue::states::id(s.state(CRAFTER)).unwrap();
            s.place(b, "minecraft:air");
            with_world(|w| w.apply_block_change(0, b, crafter_state, 0, false));
            s.dropped_stacks.clear();
            crafter_check(&mut s.level(), c, false);
            assert_eq!(phase_at(c), Some(Phase::Idle));
            assert_eq!(s.dropped_stacks.len(), 2);
            assert!(s.dropped_stacks.iter().all(|d| same(d, &stick)));
            assert!([a, c].iter().all(|p| s.level().slot(*p, 0).is_none()));
            assert!(!drop_removed(&mut s.level()));
        });
    }

    /// `/clone` of a crafter pointing elsewhere over one of a chain at work: the chain is the one
    /// the old crafter was in.
    #[test]
    fn a_crafter_copied_over_one_pointing_elsewhere_throws_out_its_chain() {
        run(
            "a_crafter_copied_over_one_pointing_elsewhere_throws_out_its_chain",
            |s| {
                let [a, b, c] = turning_chain(s);
                with_world(|w| {
                    for p in [a, b, c] {
                        let x = w.dims[0].crafters.get_mut(&p).unwrap();
                        x.phase = Phase::Accepting;
                    }
                });
                let old = crate::glue::states::id(s.state(CRAFTER)).unwrap();
                let new = crate::glue::states::id(s.state(CRAFTER_LEFT)).unwrap();
                assert_ne!(old, new);
                let flags = crate::glue::server::update_all();
                crate::glue::block_changed(0, b, old, new, flags);
                crate::glue::entity_replaced(0, b, new);
                for p in [a, b, c] {
                    assert_eq!(phase_at(p), Some(Phase::Idle), "{p:?}");
                }
            },
        );
    }

    #[test]
    fn copy_from_lays_the_sources_own_components_over_the_result() {
        run(
            "copy_from_lays_the_sources_own_components_over_the_result",
            |s| {
                recipes_of(vec![upgrade(s, Some("X"), true)]);
                let t = tank(s, "Tank", 900);
                assembling(vec![
                    ((0, 0), cell(s, &s.stack(STICK, 1))),
                    ((1, 0), cell(s, &t)),
                ]);
                work(s);
                assert_eq!(phase(), Phase::Crafting);
                let made = grid_stacks::stack_of(s, &grid()[0].1).unwrap();
                assert!(made.same_item(&s.stack(IRON_SWORD, 1)) && made.count() == 1);
                assert_eq!(made.damage_component(), Some(5));
                let c = made.components().unwrap().as_nbt().clone();
                assert_eq!(
                    c.get(&"minecraft:custom_name".into()),
                    Some(&Tag::String("Tank".into()))
                );
                // The source's custom data replaces the result's whole; its own rarity stays.
                assert_eq!(
                    c.get(&"minecraft:custom_data".into()),
                    Some(&data(&[("air", 900)]))
                );
                assert_eq!(
                    c.get(&"minecraft:rarity".into()),
                    Some(&Tag::String("epic".into()))
                );
                // Nothing to put it in: it drops whole, and nothing else does.
                s.dropped_stacks.clear();
                work(s);
                assert_eq!(s.dropped_stacks.len(), 1);
                assert!(same(&s.dropped_stacks[0], &made));
            },
        );
    }

    #[test]
    fn copy_from_copies_enchantments_whole_and_keeps_the_results_own() {
        run(
            "copy_from_copies_enchantments_whole_and_keeps_the_results_own",
            |s| {
                let recipe = upgrade(s, Some("X"), true);
                let file = recipe.result.clone();
                recipes_of(vec![recipe]);
                let source = with(
                    tank(s, "Capacity", 900),
                    &[(
                        "minecraft:enchantments",
                        Tag::Compound(Compound::from([(
                            "levels".into(),
                            Tag::Compound(Compound::from([
                                ("create:capacity".into(), Tag::Int(3)),
                                ("minecraft:unbreaking".into(), Tag::Int(2)),
                            ])),
                        )])),
                    )],
                );
                assembling(vec![
                    ((0, 0), cell(s, &s.stack(STICK, 1))),
                    ((1, 0), cell(s, &source)),
                ]);
                work(s);
                let made = grid_stacks::stack_of(s, &grid()[0].1).unwrap();
                let c = made.components().unwrap().as_nbt().clone();
                assert_eq!(
                    c.get(&"minecraft:enchantments".into()),
                    Some(&Tag::Compound(Compound::from([(
                        "levels".into(),
                        Tag::Compound(Compound::from([
                            ("create:capacity".into(), Tag::Int(3)),
                            ("minecraft:unbreaking".into(), Tag::Int(2)),
                        ])),
                    )])))
                );
                // The result's own key stays; its files' own components were overridden
                // where they conflict.
                assert_eq!(
                    c.get(&"minecraft:rarity".into()),
                    Some(&Tag::String("epic".into()))
                );
                assert_eq!(
                    c.get(&"minecraft:custom_data".into()),
                    Some(&data(&[("air", 900)]))
                );
                assert_ne!(made.components(), file.components());
            },
        );
    }

    #[test]
    fn a_mirrored_grid_copies_from_its_own_source_cell() {
        run("a_mirrored_grid_copies_from_its_own_source_cell", |s| {
            recipes_of(vec![upgrade(s, Some("X"), true)]);
            let t = tank(s, "Mirror", 3);
            // "XA": the sword first.
            assembling(vec![
                ((0, 0), cell(s, &t)),
                ((1, 0), cell(s, &s.stack(STICK, 1))),
            ]);
            work(s);
            let made = grid_stacks::stack_of(s, &grid()[0].1).unwrap();
            let c = made.components().unwrap().as_nbt().clone();
            assert_eq!(
                c.get(&"minecraft:custom_name".into()),
                Some(&Tag::String("Mirror".into()))
            );
        });
    }

    #[test]
    fn without_copy_from_the_result_is_the_files() {
        run("without_copy_from_the_result_is_the_files", |s| {
            let recipe = upgrade(s, None, true);
            let file = recipe.result.clone();
            recipes_of(vec![recipe]);
            let t = tank(s, "Tank", 900);
            assembling(vec![
                ((0, 0), cell(s, &s.stack(STICK, 1))),
                ((1, 0), cell(s, &t)),
            ]);
            work(s);
            let made = grid_stacks::stack_of(s, &grid()[0].1).unwrap();
            assert!(same(&made, &file));
        });
    }

    #[test]
    fn a_grid_reading_two_ways_with_two_sources_throws_out_its_stacks_as_they_were() {
        run(
            "a_grid_reading_two_ways_with_two_sources_throws_out_its_stacks_as_they_were",
            |s| {
                // "XAX", copying the first X: read either way, it fits.
                let key = |c: char| match c {
                    'A' => Some(vec![STICK.to_owned()]),
                    'X' | 'Y' => Some(vec![SWORD.to_owned()]),
                    _ => None,
                };
                let shape =
                    crafter::Shaped::parse(&["YAX"], key, true, (IRON_SWORD.into(), 1), Some("Y"))
                        .unwrap();
                recipes_of(vec![MechanicalRecipe {
                    shape,
                    result: s.stack(IRON_SWORD, 1),
                }]);
                let (full, empty) = (tank(s, "Full", 900), tank(s, "Empty", 0));
                let stick = s.stack(STICK, 1);
                assembling(vec![
                    ((0, 0), cell(s, &full)),
                    ((1, 0), cell(s, &stick)),
                    ((2, 0), cell(s, &empty)),
                ]);
                s.dropped_stacks.clear();
                work(s);
                assert_eq!(phase(), Phase::Idle);
                let dropped = s.dropped_stacks.clone();
                assert_eq!(dropped.len(), 3);
                for original in [&full, &stick, &empty] {
                    assert!(dropped.iter().any(|d| same(d, original)), "{original:?}");
                }
            },
        );
    }

    #[test]
    fn a_result_the_game_would_refuse_leaves_the_ingredients_as_they_were() {
        run(
            "a_result_the_game_would_refuse_leaves_the_ingredients_as_they_were",
            |s| {
                recipes_of(vec![upgrade(s, Some("X"), true)]);
                // A source whose own stack size laid over the result is no stack size.
                let bad = with(
                    tank(s, "Tank", 900),
                    &[("minecraft:max_stack_size", Tag::Int(0))],
                );
                let stick = s.stack(STICK, 1);
                assembling(vec![((0, 0), cell(s, &stick)), ((1, 0), cell(s, &bad))]);
                s.dropped_stacks.clear();
                work(s);
                assert_eq!(phase(), Phase::Idle);
                assert_eq!(s.dropped_stacks.len(), 2, "{:?}", s.dropped_stacks);
                assert!(s.dropped_stacks.iter().any(|d| same(d, &bad)));
                assert!(s.dropped_stacks.iter().any(|d| same(d, &stick)));
            },
        );
    }
}
