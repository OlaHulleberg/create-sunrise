//! Chutes, smart chutes and item vaults on the server: stacks falling through chutes into what
//! lies below (`ChuteBlockEntity.tick`), or blown up them by an encased fan, empty chutes taking
//! from what is above (`handleInputFromAbove`) or below while blown up, a smart chute's filter
//! slot, and vaults' shapes.

use super::super::server::{ServerLevel, UPDATE_CLIENTS};
use super::super::world::with_world;
use super::items;
use super::{info_at, mark_touched};
use crate::glue::faces::{self, Support};
use crate::glue::items::filters;
use crate::glue::owned::OwnedStack as _;
use crate::platform::{BlockClick, BlockPos, Direction, HostBlockStates, ItemStack, Tag};
use create_engine::Block;
use create_engine::board::{self, FilterClick};
use create_engine::kinetics::Dir;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// The container above the chute at `pos` tells it when its contents change
/// (`watch_contents`); true when the watch holds. Repeating it is harmless, and a chute whose
/// block entity was replaced watches again at its next look.
fn watch_above(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> bool {
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return false;
    };
    entity
        .watch_contents(
            &mut *lv.host,
            BlockPos::new(pos[0], pos[1] + 1, pos[2]),
            true,
        )
        .is_ok()
}

/// The chute or smart chute at `pos`, with whether it is powered.
pub fn chute_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<(Block, bool)> {
    let (b, i) = info_at(lv, pos)?;
    matches!(b, Block::Chute | Block::SmartChute).then_some((b, i.powered))
}

/// `ChuteBlockEntity.canAcceptItem` for the chute or smart chute `block` at `pos` (its state
/// `powered`): a smart chute also not while powered and only what its filter passes
/// (`SmartChuteBlockEntity.canAcceptItem`). Emptiness is the caller's.
pub fn chute_accepts(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    block: Block,
    powered: bool,
    stack: &ItemStack,
) -> bool {
    let dim = lv.dim;
    match block {
        Block::Chute => true,
        Block::SmartChute => {
            !powered
                && with_world(|w| {
                    filters::passes(&*lv.host, w.dims[dim].chute_filters.get(&pos), stack)
                })
                .unwrap_or(false)
        }
        _ => false,
    }
}

pub fn chute_stack(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<ItemStack> {
    items::slot(lv, pos, 0)
}

/// Whether the chute at `pos` holds nothing (an item the game doesn't know is something).
pub fn chute_is_empty(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    lv.slot_free(pos, 0)
}

/// Sets the chute's stack; false when the block entity refused the write.
#[must_use]
pub fn set_chute_stack(lv: &mut ServerLevel<'_>, pos: [i32; 3], stack: Option<ItemStack>) -> bool {
    let set = items::set_slot(lv, pos, 0, stack);
    if set {
        chute_changed(lv, pos);
    }
    set
}

fn chute_changed(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    // Arms using the chute look again.
    mark_touched(lv.dim, pos);
    crate::glue::advancements::award_placer(lv, pos, "chute");
}

/// The stack of the chute at `pos` into the chute at `to`; false when either refused.
#[must_use]
fn hand_on(lv: &mut ServerLevel<'_>, pos: [i32; 3], to: [i32; 3], stack: ItemStack) -> bool {
    let moved = lv.set_slots_at(&[(to, 0, Some(stack)), (pos, 0, None)]);
    if moved {
        chute_changed(lv, to);
        chute_changed(lv, pos);
    }
    moved
}

/// What the container at `to` takes through `side` of the stack of the chute at `pos`, and what
/// is left stays in the chute. Whether that emptied it; None when nothing went.
#[must_use]
fn hand_into(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    to: [i32; 3],
    side: Direction,
    stack: ItemStack,
) -> Option<bool> {
    let count = stack.count();
    let emptied = lv.atomically(|lv| {
        let left = items::insert_item(lv, to, side, stack);
        let went = left.as_ref().is_none_or(|l| l.count() < count);
        let emptied = left.is_none();
        (went && items::set_slot(lv, pos, 0, left)).then_some(emptied)
    })?;
    chute_changed(lv, pos);
    Some(emptied)
}

/// `ChuteBlockEntity` taking an item that landed on it (`canAcceptItem`: only while empty; a
/// smart chute's filter and power): the whole stack, at the top. True when it took it.
pub fn chute_take(lv: &mut ServerLevel<'_>, pos: [i32; 3], stack: &ItemStack) -> bool {
    let Some((block, powered)) = chute_at(lv, pos) else {
        return false;
    };
    if !chute_accepts(lv, pos, block, powered, stack) || !chute_is_empty(lv, pos) {
        return false;
    }
    if !items::set_slot(lv, pos, 0, Some(stack.clone())) {
        return false;
    }
    let dim = lv.dim;
    with_world(|w| w.set_chute_position(dim, pos, 1.0));
    crate::glue::advancements::award_placer(lv, pos, "chute");
    true
}

/// The way the chute at `pos` leads (`getChuteFacing`): down, or a diagonal chute's facing; None
/// when no chute is there.
pub fn chute_facing(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Dir> {
    let (b, i) = info_at(lv, pos)?;
    match b {
        Block::Chute => Some(i.facing.unwrap_or(Dir::Down)),
        Block::SmartChute => Some(Dir::Down),
        _ => None,
    }
}

/// A player's click on a chute (`AbstractChuteBlock.useItemOn`, `ChuteBlock.useItemOn`,
/// `ChuteItem.place`): an empty hand takes what it holds; an industrial iron block encases a
/// chute (not used up); a chute item on a chute's side places a diagonal chute leading into it,
/// a block up (or turns the down-facing chute there toward it). True when the click was the
/// chute's.
pub fn use_chute(lv: &mut ServerLevel<'_>, pos: [i32; 3], click: &BlockClick<'_>) -> bool {
    let Some(p) = crate::glue::clicker(&*lv.host, click) else {
        return false;
    };
    let held = click.stack.map(|s| items::id_of(&*lv.host, s));
    let Some((block, _)) = info_at(lv, pos) else {
        return false;
    };
    match held.as_deref() {
        None => {
            if click.hand != crate::platform::Hand::Main {
                return false;
            }
            let Some(stack) = chute_stack(lv, pos) else {
                return false;
            };
            if !set_chute_stack(lv, pos, None) {
                return true;
            }
            let dim = lv.dim;
            with_world(|w| w.dims[dim].chutes.remove(&pos));
            crate::glue::items::give_back(&mut *lv.host, p, stack);
            true
        }
        Some("create:industrial_iron_block") if block == Block::Chute => {
            use create_engine::chute::Shape;
            if matches!(
                chute_shape(lv, pos),
                Some(Shape::Intersection | Shape::Encased) | None
            ) {
                return false;
            }
            lv.set_property(pos, "shape", "encased", super::super::server::update_all());
            let at = pos.map(|v| f64::from(v) + 0.5);
            lv.level.play_sound(
                &mut *lv.host,
                "minecraft:block.netherite_block.hit",
                at,
                crate::platform::SoundSource::Blocks,
                0.5,
                1.05,
                None,
            );
            true
        }
        Some("create:chute") => {
            let sneaking = p.is_secondary_use_active(&*lv.host).unwrap_or(false);
            let Some(face) = Dir::from_offset(click.hit.face) else {
                return false;
            };
            if sneaking || face.axis() == create_engine::kinetics::Axis::Y {
                return false;
            }
            let o = face.offset();
            let correct = [pos[0] + o[0], pos[1] + 1, pos[2] + o[2]];
            place_diagonal(lv, correct, face, p, click)
        }
        _ => false,
    }
}

/// `ChuteItem.place` at `at`, facing `face`: a new chute where the block can be replaced, else a
/// down-facing chute there turned toward `face`.
fn place_diagonal(
    lv: &mut ServerLevel<'_>,
    at: [i32; 3],
    face: Dir,
    player: crate::platform::PlayerRef,
    click: &BlockClick<'_>,
) -> bool {
    use create_engine::chute::{Shape, update_state};
    let existing = info_at(lv, at);
    let free = lv
        .block_state(at)
        .is_none_or(|s| lv.host.block_states().replaceable(s) != Some(false));
    let shape = match existing {
        Some((Block::Chute, i)) if i.facing.unwrap_or(Dir::Down) == Dir::Down => {
            chute_shape(lv, at).unwrap_or(Shape::Normal)
        }
        _ if free => Shape::Normal,
        _ => return true,
    };
    let above = [at[0], at[1] + 1, at[2]];
    let funnel_down = super::funnel::funnel_at(lv, above)
        .is_some_and(|f| f.belt.is_none() && f.facing == Dir::Down);
    let (f, s) = update_state(at, face, shape, |p| chute_facing(lv, p), funnel_down);
    let state = {
        let facts = lv.host.block_states();
        crate::platform::BlockState::of(
            &facts,
            super::super::states::key(Block::Chute),
            &[
                crate::platform::StateConstraint::new(
                    "facing",
                    super::super::kinetics::dir_name(f),
                ),
                crate::platform::StateConstraint::new("shape", s.name()),
            ],
        )
    };
    let Ok(state) = state else {
        return false;
    };
    if !lv.set_state(at, state, super::super::server::update_all()) {
        return false;
    }
    if free && crate::glue::items::use_one(&mut *lv.host, player, click.hand) {
        lv.place_sound(at);
    }
    true
}

/// Chutes whose shape is due a look (`AbstractChuteBlock.tick` and `updateShape` from above,
/// `updateChuteState`): a diagonal chute with nothing to lead into turns down; intersections
/// come and go with the diagonal chutes leading in.
pub fn tick_chute_shapes(lv: &mut ServerLevel<'_>) {
    use create_engine::chute::{Shape, update_state};
    let dim = lv.dim;
    let mut checks =
        with_world(|w| std::mem::take(&mut w.dims[dim].chute_shapes)).unwrap_or_default();
    if checks.is_empty() {
        return;
    }
    checks.sort();
    checks.dedup();
    for pos in checks {
        let Some((Block::Chute, info)) = info_at(lv, pos) else {
            continue;
        };
        let Some(state) = lv.block_state(pos) else {
            continue;
        };
        let shape = chute_shape(lv, pos).unwrap_or(Shape::Normal);
        let facing = info.facing.unwrap_or(Dir::Down);
        let above = [pos[0], pos[1] + 1, pos[2]];
        let funnel_down = super::funnel::funnel_at(lv, above)
            .is_some_and(|f| f.belt.is_none() && f.facing == Dir::Down);
        let (f2, s2) = update_state(pos, facing, shape, |p| chute_facing(lv, p), funnel_down);
        if (f2, s2) == (facing, shape) {
            continue;
        }
        let next = {
            let facts = lv.host.block_states();
            state
                .with(&facts, "facing", super::super::kinetics::dir_name(f2))
                .and_then(|s| s.with(&facts, "shape", s2.name()))
        };
        if let Ok(next) = next {
            lv.set_state(pos, next, super::super::server::update_all());
        }
    }
}

/// Whether the block at `pos` lets a chute's stack out toward it: below, unless it can hold
/// a rigid block up on its top (`Block.canSupportRigidBlock`); above, unless its bottom is a
/// full solid side (`BlockHelper.hasBlockSolidSide(.., DOWN)`).
fn falls_through(lv: &ServerLevel<'_>, pos: [i32; 3], up: bool) -> bool {
    if up {
        !faces::solid_side(lv.level, &*lv.host, pos, Dir::Down)
    } else {
        !faces::sturdy(lv.level, &*lv.host, pos, Dir::Up, Support::Rigid)
    }
}

/// The speed of an encased fan at `pos` blowing `way` (`fan.getSpeed()`), if one is there.
fn fan_blowing(lv: &ServerLevel<'_>, pos: [i32; 3], way: Dir) -> Option<f32> {
    let (block, info) = info_at(lv, pos)?;
    if block != Block::EncasedFan
        || info.facing != Some(way)
        || crate::glue::states::aliased(lv.block_state(pos)?).is_some()
    {
        return None;
    }
    let dim = lv.dim;
    with_world(|w| w.speed(dim, pos)).flatten()
}

/// `getItemMotion` of the chute at `pos`: its column's `push` (`calculatePush`: a fan under the
/// lowest chute blowing up) and `pull` (`calculatePull`: a fan over the highest one blowing
/// down), in chutes a tick.
pub fn chute_motion(lv: &ServerLevel<'_>, pos: [i32; 3]) -> f32 {
    create_engine::chute::item_motion(chute_push(lv, pos, 0), chute_pull(lv, pos, 0))
}

/// The `pull` and `push` of the chute at `pos`.
pub(crate) fn fans(lv: &ServerLevel<'_>, pos: [i32; 3]) -> (f32, f32) {
    (chute_pull(lv, pos, 0), chute_push(lv, pos, 0))
}

/// `ChuteBlockEntity.canDirectlyInsert` of the chute at `pos`: whether it takes a stack straight
/// from a belt's end (`create_engine::chute::can_directly_insert`).
pub fn can_directly_insert(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    create_engine::chute::can_directly_insert(
        chute_facing(lv, [pos[0], pos[1] + 1, pos[2]]),
        chute_motion(lv, pos),
        || !input_chutes(lv, pos).is_empty(),
        chute_open(lv, pos),
    )
}

/// `AbstractChuteBlock.isOpenChute` at `pos` (`create_engine::chute::is_open`).
fn chute_open(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    match info_at(lv, pos) {
        Some((Block::Chute, i)) => {
            create_engine::chute::is_open(i.facing.unwrap_or(Dir::Down), chute_shape(lv, pos))
        }
        Some((Block::SmartChute, _)) => create_engine::chute::is_open(Dir::Down, None),
        _ => false,
    }
}

/// `ChuteBlock.SHAPE` of the chute at `pos`; None when no chute (or a smart chute) is there.
fn chute_shape(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<create_engine::chute::Shape> {
    let state = lv.block_state(pos)?;
    state
        .property(&lv.host.block_states(), "shape")
        .ok()
        .flatten()
        .and_then(create_engine::chute::Shape::read)
}

/// `getInputChutes`: the chutes leading into the one at `pos`, the one above facing down and
/// the diagonal ones above beside it facing toward it.
fn input_chutes(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Vec<[i32; 3]> {
    [Dir::Down, Dir::North, Dir::South, Dir::West, Dir::East]
        .into_iter()
        .filter_map(|f| {
            let o = if f == Dir::Down { [0; 3] } else { f.offset() };
            let p = [pos[0] + o[0], pos[1] + 1, pos[2] + o[2]];
            (chute_facing(lv, p) == Some(f)).then_some(p)
        })
        .collect()
}

/// `calculatePull`: a fan over the chute at `pos` blowing down, else what the chutes leading
/// into it pull, added up (`depth`: how far up it looked).
fn chute_pull(lv: &ServerLevel<'_>, pos: [i32; 3], depth: u32) -> f32 {
    if let Some(speed) = fan_blowing(lv, [pos[0], pos[1] + 1, pos[2]], Dir::Down) {
        return speed;
    }
    if depth > 256 {
        return 0.0;
    }
    input_chutes(lv, pos)
        .into_iter()
        .map(|p| chute_pull(lv, p, depth + 1))
        .sum()
}

/// `calculatePush`: a fan under the chute at `pos` blowing up, else the push of the chute it
/// leads into (diagonals too), shared among that chute's inputs.
fn chute_push(lv: &ServerLevel<'_>, pos: [i32; 3], depth: u32) -> f32 {
    if let Some(speed) = fan_blowing(lv, [pos[0], pos[1] - 1, pos[2]], Dir::Up) {
        return speed;
    }
    let Some(facing) = chute_facing(lv, pos) else {
        return 0.0;
    };
    let target = create_engine::chute::target(pos, facing);
    if depth > 256 || chute_at(lv, target).is_none() {
        return 0.0;
    }
    let branches = input_chutes(lv, target).len().max(1) as f32;
    chute_push(lv, target, depth + 1) / branches
}

/// A stack the fans carry up the chute at `pos` (`tick` with a positive motion,
/// `handleUpwardOutput`): into the container above, else the chute above if it is empty and
/// does not fall (`getInputChutes`, `canAcceptItem`), else out of the top when nothing solid is
/// over it; it waits in the middle while the way is shut. The chute's next position, None when
/// the stack left.
fn rise(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    position: f32,
    motion: f32,
    stack: ItemStack,
    active: bool,
) -> Option<f32> {
    use create_engine::chute::{Fall, step};
    let dim = lv.dim;
    let above = [pos[0], pos[1] + 1, pos[2]];
    let above_chute = chute_at(lv, above);
    let container =
        above_chute.is_none() && items::items_at(lv, above, Some(Direction::Down)).is_some();
    let can = if !active {
        false
    } else if let Some((b, powered)) = above_chute {
        chute_is_empty(lv, above)
            && chute_accepts(lv, above, b, powered, &stack)
            && chute_motion(lv, above) >= 0.0
    } else if container {
        true
    } else {
        let funnel_up = super::funnel::funnel_at(lv, above).is_some_and(|f| f.facing == Dir::Up);
        !funnel_up && falls_through(lv, above, true)
    };
    match step(position, motion, can) {
        Fall::At(p) => Some(p),
        Fall::Out if above_chute.is_some() => {
            if !hand_on(lv, pos, above, stack) {
                return Some(0.5);
            }
            with_world(|w| w.set_chute_position(dim, above, 0.0));
            None
        }
        Fall::Out if container => {
            let emptied = hand_into(lv, pos, above, Direction::Down, stack);
            (emptied != Some(true)).then_some(0.5)
        }
        Fall::Out => {
            // Out of the top, half a block over the centre, at twice the chute's speed.
            let at = [
                f64::from(pos[0]) + 0.5,
                f64::from(pos[1]) + 1.0,
                f64::from(pos[2]) + 0.5,
            ];
            if !set_chute_stack(lv, pos, None) {
                return Some(0.5);
            }
            items::drop_stack(lv, at, [0.0, f64::from(motion) * 2.0, 0.0], stack, 10);
            None
        }
    }
}

/// The stack of the chute at `pos`, up to its largest size, onto the belt segment `belt` as one
/// belt item at the segment's middle, if it has room. Answers as [`hand_into`].
fn onto_belt(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    belt: [i32; 3],
    stack: &ItemStack,
) -> Option<bool> {
    let (id, progress) = super::belt::belt_name(&*lv.host, stack);
    let n = stack.count().min(u32::from(u8::MAX)) as u8;
    let put = |lv: &mut ServerLevel<'_>, simulate| {
        super::belt::put_on_from_above(lv, belt, &id, n, progress.clone(), simulate)
            .map(|left| n - left)
            .filter(|&went| went > 0)
    };
    // The belt is the engine's: asked first, it takes the same once the chute let go.
    let left = stack.clone().shrink(u32::from(put(lv, true)?));
    let emptied = left.is_none();
    if !set_chute_stack(lv, pos, left) {
        return None;
    }
    put(lv, false).map(|_| emptied)
}

/// Chutes holding a stack (`ChuteBlockEntity.tick` falling, `handleDownwardOutput`): into the
/// container below (`insertItemStacked`; a vault's whole inventory), else the chute below if it
/// is empty (and a smart chute's filter passes it), else out of the bottom when nothing solid is
/// under it; it waits in the middle while the way is shut, or while a smart chute is powered
/// (`canActivate`). Then the empty chutes that may take from the inventory above them do.
pub fn tick_chutes(lv: &mut ServerLevel<'_>) {
    use create_engine::chute::{Fall, step};
    let dim = lv.dim;
    let Some(mut phase) = with_world(|w| w.chute_ticks(dim)) else {
        return;
    };
    // The chutes whose stack moved, and those next to them it may have moved into: their
    // windows show it again (`show_chute_item`).
    let mut shown: Vec<[i32; 3]> = Vec::new();
    // How fast each chute that ticked with a stack moves it (up: positive).
    let mut motions: HashMap<[i32; 3], f32> = HashMap::new();
    // `Level.blockEntityTickers`: each chute ticks at its own turn, so a stack a chute hands
    // down during its turn moves on in the same level tick when the chute below is registered
    // after it, and waits a tick when it is registered before it.
    while let Some(pos) = with_world(|w| phase.next(w)).flatten() {
        let Some(position) = with_world(|w| w.dims[dim].chutes.get(&pos).copied()).flatten() else {
            continue;
        };
        shown.push(pos);
        shown.push([pos[0], pos[1] - 1, pos[2]]);
        shown.push([pos[0], pos[1] + 1, pos[2]]);
        let Some(stack) = chute_stack(lv, pos) else {
            with_world(|w| {
                w.dims[dim].chutes.remove(&pos);
                // Emptied (a hopper below took it): it may take from above again.
                w.dims[dim].chute_pulls.wake(pos);
            });
            continue;
        };
        let active = !matches!(chute_at(lv, pos), Some((_, true)));
        if !active && position <= 0.5 {
            // A powered smart chute holds its stack in the middle; it ticks again once its
            // `powered` changes.
            with_world(|w| w.dims[dim].chutes.remove(&pos));
            continue;
        }
        let motion = chute_motion(lv, pos);
        motions.insert(pos, motion);
        if motion > 0.0 {
            let next = rise(lv, pos, position, motion, stack, active);
            with_world(|w| match next {
                Some(p) => {
                    w.set_chute_position(dim, pos, p);
                }
                None => {
                    w.dims[dim].chutes.remove(&pos);
                    w.dims[dim].chute_pulls.wake(pos);
                }
            });
            continue;
        }
        // `handleDownwardOutput`: the inventory below first; then the chute it leads into (a
        // diagonal chute's beside that); a diagonal chute never drops what it holds.
        let facing = chute_facing(lv, pos).unwrap_or(Dir::Down);
        let diagonal = facing != Dir::Down;
        let below = [pos[0], pos[1] - 1, pos[2]];
        let target = create_engine::chute::target(pos, facing);
        let target_chute = chute_at(lv, target);
        // A belt below takes it through its segment's handler (`ItemHandlerBeltSegment`).
        let belt_below = chute_at(lv, below).is_none()
            && super::belt::belt_segment(lv, below).is_some_and(|(_, _, s)| s.transports());
        let container = chute_at(lv, below).is_none()
            && (belt_below || items::items_at(lv, below, Some(Direction::Up)).is_some());
        let target_takes = |lv: &ServerLevel<'_>| {
            target_chute.is_some_and(|(b, powered)| {
                chute_is_empty(lv, target) && chute_accepts(lv, target, b, powered, &stack)
            })
        };
        // `handleDownwardOutput(true)`: past the middle the chute asks, by a simulated
        // `insertItemStacked` into the inventory below, whether it takes any of the stack;
        // while it may not go on, the stack waits at 0.5 (`ChuteBlockEntity.tick`).
        let inventory = container.then(|| {
            if belt_below {
                let (id, progress) = super::belt::belt_name(&*lv.host, &stack);
                let n = stack.count().min(u32::from(u8::MAX)) as u8;
                super::belt::put_on_from_above(lv, below, &id, n, progress, true)
                    .is_some_and(|left| left != n)
            } else {
                items::insert_room(lv, below, Direction::Up, &stack).unwrap_or(0) > 0
            }
        });
        let can = active
            && create_engine::chute::can_output_down(
                diagonal,
                inventory,
                target_chute.map(|_| target_takes(lv)),
                || {
                    let funnel_down = super::funnel::funnel_at(lv, below)
                        .is_some_and(|f| f.belt.is_none() && f.facing == Dir::Down);
                    !funnel_down && falls_through(lv, below, false)
                },
            );
        // Into the chute it leads into: at the top, or past the middle from a diagonal one.
        let into_target = |lv: &mut ServerLevel<'_>, stack: ItemStack| {
            if !hand_on(lv, pos, target, stack) {
                return Some(0.5);
            }
            let at = if diagonal { 0.51 } else { 1.0 };
            with_world(|w| w.set_chute_position(dim, target, at));
            None
        };
        let next = match step(position, motion, can) {
            Fall::At(p) => Some(p),
            Fall::Out if container => {
                let emptied = if belt_below {
                    onto_belt(lv, pos, below, &stack)
                } else {
                    hand_into(lv, pos, below, Direction::Up, stack.clone())
                };
                match emptied {
                    Some(true) => None,
                    None if diagonal && target_takes(lv) => into_target(lv, stack),
                    _ => Some(0.5),
                }
            }
            Fall::Out if target_chute.is_some() => into_target(lv, stack),
            Fall::Out => {
                // An item 12/16 below the centre, falling at a quarter block a tick.
                let at = [
                    f64::from(pos[0]) + 0.5,
                    f64::from(pos[1]) + 0.5 - 0.75,
                    f64::from(pos[2]) + 0.5,
                ];
                if set_chute_stack(lv, pos, None) {
                    items::drop_stack(lv, at, [0.0, -0.25, 0.0], stack, 10);
                    None
                } else {
                    Some(0.5)
                }
            }
        };
        with_world(|w| match next {
            Some(p) => {
                w.set_chute_position(dim, pos, p);
            }
            None => {
                w.dims[dim].chutes.remove(&pos);
                w.dims[dim].chute_pulls.wake(pos);
            }
        });
    }
    // Entries whose chute block is gone (removed while it held a stack) leave with their pass.
    let stale: Vec<[i32; 3]> =
        with_world(|w| w.dims[dim].chutes.keys().copied().collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .filter(|p| chute_at(lv, *p).is_none())
            .collect();
    for pos in stale {
        with_world(|w| {
            w.dims[dim].chutes.remove(&pos);
            w.dims[dim].chute_pulls.wake(pos);
        });
    }
    tick_chute_pulls(lv);
    shown.sort();
    shown.dedup();
    for pos in shown {
        show_chute_item(lv, pos, motions.get(&pos).copied());
    }
}

/// Block entity keys of a windowed chute's stack, for its clients to draw it moving
/// (`ChuteRenderer`): the item (an empty string: none), where it is (1 the top, 0 the bottom)
/// and how far it moves a tick.
pub const CHUTE_ITEM: &str = "ChuteItem";
pub const CHUTE_POSITION: &str = "ChutePosition";
pub const CHUTE_MOTION: &str = "ChuteMotion";

thread_local! {
    /// The vertical chutes without a window, by level and position, known to tell their clients
    /// no item: a stack that waits or falls in one is not read again each tick. A chute leaves
    /// when its block changes, its column leaves or its block entity loads data.
    static QUIET: RefCell<HashSet<(usize, [i32; 3])>> = RefCell::new(HashSet::new());
}

/// The world closed.
pub(super) fn forget() {
    QUIET.with_borrow_mut(HashSet::clear);
}

/// The block at `pos` of level `dim` changed, or its block entity loaded data.
pub(crate) fn forget_at(dim: usize, pos: [i32; 3]) {
    QUIET.with_borrow_mut(|q| q.remove(&(dim, pos)));
}

/// Column `chunk` of level `dim` left.
pub(super) fn forget_column(dim: usize, chunk: [i32; 2]) {
    QUIET.with_borrow_mut(|q| q.retain(|(d, p)| *d != dim || [p[0] >> 4, p[2] >> 4] != chunk));
}

/// Tells the clients of the vertical chute at `pos` what it shows of what it holds
/// (`create_engine::chute::shows_item`) and where (`CHUTE_ITEM`), when that changed. `motion`: how
/// fast it moved its stack this tick, when it ticked with one.
fn show_chute_item(lv: &mut ServerLevel<'_>, pos: [i32; 3], motion: Option<f32>) {
    let smart = match info_at(lv, pos) {
        Some((Block::SmartChute, _)) => true,
        Some((Block::Chute, i)) if i.facing.unwrap_or(Dir::Down) == Dir::Down => false,
        _ => return,
    };
    let dim = lv.dim;
    let moving = with_world(|w| w.dims[dim].chutes.get(&pos).copied()).flatten();
    let position = moving.unwrap_or(0.5);
    // A quiet chute has no window: its shape changing would have changed its block.
    let quiet = QUIET.with_borrow(|q| q.contains(&(dim, pos)));
    let window =
        !smart && !quiet && chute_shape(lv, pos) == Some(create_engine::chute::Shape::Window);
    // Below a plain chute's middle a stack shows while fans pull it up from below, which only
    // happens with no fan under the chute: nothing pushes it down then, so it rises.
    let may_show = window
        || if smart {
            position <= 0.0
        } else {
            position <= 0.5 && motion.is_none_or(|m| m > 0.0)
        };
    if quiet && !may_show {
        return;
    }
    let stack = if may_show { chute_stack(lv, pos) } else { None };
    let pull = if smart || window || stack.is_none() {
        0.0
    } else {
        bottom_pull(lv, pos)
    };
    let stack = stack.filter(|_| create_engine::chute::shows_item(smart, window, pull, position));
    if quiet && stack.is_none() {
        return;
    }
    let Some(e) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let id = stack
        .as_ref()
        .map(|s| items::key_of(&*lv.host, s))
        .unwrap_or_default();
    let id = super::names::shown(&id, super::names::SHOWN_MAX);
    let motion = if moving.is_some() && stack.is_some() {
        motion.unwrap_or_else(|| chute_motion(lv, pos))
    } else {
        0.0
    };
    let data = e.data(&*lv.host).unwrap_or_default();
    let told = matches!(data.get(&CHUTE_ITEM.into()), Some(Tag::String(s)) if !s.to_string_lossy().is_empty());
    if !window {
        QUIET.with_borrow_mut(|q| {
            if id.is_empty() {
                q.insert((dim, pos));
            } else {
                q.remove(&(dim, pos));
            }
        });
        if id.is_empty() && !told {
            // Nothing to show, and a chute that never shows anything is told nothing.
            return;
        }
    }
    let same = matches!(data.get(&CHUTE_ITEM.into()), Some(Tag::String(s)) if s.to_string_lossy() == id)
        && matches!(data.get(&CHUTE_POSITION.into()), Some(Tag::Float(b)) if f32::from_bits(*b) == position)
        && matches!(data.get(&CHUTE_MOTION.into()), Some(Tag::Float(b)) if f32::from_bits(*b) == motion);
    if same {
        return;
    }
    let _ = e.merge_data(
        &mut *lv.host,
        crate::platform::Compound::from([
            (CHUTE_ITEM.into(), Tag::String(id.as_ref().into())),
            (CHUTE_POSITION.into(), Tag::Float(position.to_bits())),
            (CHUTE_MOTION.into(), Tag::Float(motion.to_bits())),
        ]),
    );
}

/// `ChuteBlockEntity.handleInputFromAbove` for the empty chutes due to look: up to 16 of the
/// first item of the inventory above (a smart chute: up to 64 of what its filter passes, and
/// nothing while powered) start falling from the top. One that finds nothing sleeps until a
/// container of Create's says it changed (`invVersionTracker`), or looks again `RETRY` ticks
/// later under another container; with no container above it waits for a neighbour change.
fn tick_chute_pulls(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let time = lv.game_time();
    let due = with_world(|w| w.dims[dim].chute_pulls.take_due(time)).unwrap_or_default();
    for pos in due {
        let Some((block, powered)) = chute_at(lv, pos) else {
            continue;
        };
        if powered || !chute_is_empty(lv, pos) {
            // Powered: it looks again when that changes; holding a stack: when it is empty.
            continue;
        }
        // `handleInputFromAbove`, or `handleInputFromBelow` while the fans blow up.
        let rising = chute_motion(lv, pos) > 0.0;
        let (above, from_side, start) = if rising {
            ([pos[0], pos[1] - 1, pos[2]], Direction::Up, 0.0)
        } else {
            ([pos[0], pos[1] + 1, pos[2]], Direction::Down, 1.0)
        };
        // `findEntities` and `extractFromBelt`: a chute the fans lift picks up what lies in
        // the air current under it.
        if rising && lift_from_below(lv, pos, block, powered) {
            continue;
        }
        // `grabCapability`: a chute there hands its items on itself.
        if chute_at(lv, above).is_some() {
            continue;
        }
        let Some(from) = items::items_at(lv, above, Some(from_side)) else {
            // A chute in a fan's column looks again later: something may drift into the
            // current, or the fan may start pulling it up.
            if rising || fan_on_column(lv, pos) {
                with_world(|w| w.dims[dim].chute_pulls.retry(pos, time));
            }
            continue;
        };
        // Create's own containers say when they change; any other is watched
        // (`VersionedInventoryTrackerBehaviour` looks, a version at a time).
        let tells = matches!(
            info_at(lv, above),
            Some((
                Block::Depot
                    | Block::TrackStation
                    | Block::WeightedEjector
                    | Block::ItemVault
                    | Block::Chute,
                _
            )) | Some((Block::SmartChute, _))
        );
        let watched = !tells && watch_above(lv, pos);
        let smart = block == Block::SmartChute;
        let filter = smart
            .then(|| with_world(|w| w.dims[dim].chute_filters.get(&pos).cloned()).flatten())
            .flatten();
        // `getExtractionAmount`, `getExtractionMode`: a smart chute's amount board while it
        // shows (extracting, a filter that stacks).
        let (amount, exact) = if smart {
            super::amount::chute_extraction(lv, pos)
        } else {
            (create_engine::chute::CHUTE_AMOUNT, false)
        };
        let taken = lv.atomically(|lv| {
            let stack = items::extract_matching(
                lv,
                &*from,
                |host, r| filters::passes_on(host, filter.as_ref(), r.as_stack()),
                amount,
                exact,
            )?;
            items::set_slot(lv, pos, 0, Some(stack)).then_some(())
        });
        match taken {
            Some(()) => {
                chute_changed(lv, pos);
                with_world(|w| w.set_chute_position(dim, pos, start));
            }
            None => {
                with_world(|w| {
                    let p = &mut w.dims[dim].chute_pulls;
                    if tells {
                        p.sleep(pos);
                    } else if watched {
                        // Its notice wakes it at once; the retry still covers storage the API's
                        // writes give no notice for (a mod's own).
                        p.sleep(pos);
                        p.retry(pos, time);
                    } else {
                        p.retry(pos, time);
                    }
                });
            }
        }
    }
}

/// Whether an encased fan sits at either end of the column of chutes through `pos`.
fn fan_on_column(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    [1, -1].into_iter().any(|step| {
        let mut p = [pos[0], pos[1] + step, pos[2]];
        while chute_at(lv, p).is_some() {
            p[1] += step;
        }
        lv.block_state(p)
            .is_some_and(|state| state.block() == crate::glue::states::key(Block::EncasedFan))
    })
}

/// `updateAirFlow`'s `bottomPullDistance` for the chute at `pos`: how far below it the current
/// of fans pulling it up (`pull - push`) reaches, up to 3 blocks by speed, none over a chute.
fn bottom_pull(lv: &ServerLevel<'_>, pos: [i32; 3]) -> f32 {
    let speed = chute_pull(lv, pos, 0) - chute_push(lv, pos, 0);
    let max = if speed >= 128.0 {
        3.0
    } else if speed >= 64.0 {
        2.0
    } else if speed >= 32.0 {
        1.0
    } else {
        (speed / 32.0).clamp(0.0, 1.0) * 1.0
    };
    if max <= 0.0 || chute_at(lv, [pos[0], pos[1] - 1, pos[2]]).is_some() {
        return 0.0;
    }
    crate::glue::processing::flow_limit_from(lv, pos, Dir::Down, max).max(0.0)
}

/// `findEntities` then `extractFromBelt` for the empty, rising chute at `pos`: the first item
/// entity it may take in the current under it, else the first item at the middle of a belt
/// segment within reach below. True when it took one.
fn lift_from_below(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, powered: bool) -> bool {
    let dim = lv.dim;
    let reach = bottom_pull(lv, pos);
    if reach > 0.0 {
        let c = pos.map(|v| f64::from(v) + 0.5);
        let d = f64::from(reach);
        let lo = [c[0] - 0.45, c[1] - d - 0.5 - 0.45, c[2] - 0.45];
        let hi = [c[0] + 0.45, c[1] - 0.5 + 0.45, c[2] + 0.45];
        for e in items::items_in(lv, lo, hi) {
            let Some(item) = lv.host.item_entity(e) else {
                continue;
            };
            let Some(stack) = item.stack(&*lv.host) else {
                continue;
            };
            if !chute_accepts(lv, pos, block, powered, &stack) {
                continue;
            }
            // Where the entity is, in the chute's own blocks (below it: negative).
            let y = e
                .position(&*lv.host)
                .map_or(-1.0, |p| (p[1] - f64::from(pos[1])) as f32);
            if !set_chute_stack(lv, pos, Some(stack)) {
                return false;
            }
            with_world(|w| w.set_chute_position(dim, pos, y));
            let _ = e.discard(&mut *lv.host);
            return true;
        }
    }
    // The belt (or depot) up to one block past the current's reach.
    let flow = if reach > 0.0 { reach } else { 0.0 };
    let mut i = 1;
    while i as f32 <= flow + 1.0 {
        let below = [pos[0], pos[1] - i, pos[2]];
        if let Some((c, index, _)) = super::belt::belt_segment(lv, below) {
            let middle = index as f32 + 0.5;
            let found = with_world(|w| {
                let b = w.dims[dim].belts.get(&c)?;
                Some(
                    b.items
                        .items
                        .iter()
                        .enumerate()
                        .filter(|(_, it)| (it.position - middle).abs() < 0.5)
                        .map(|(n, it)| (n, it.clone()))
                        .collect::<Vec<_>>(),
                )
            })
            .flatten()
            .unwrap_or_default();
            for (n, it) in found {
                let part = super::belt::slot_part(&*lv.host, &it);
                let Some(stack) = super::belt::belt_stack(lv, &part) else {
                    continue;
                };
                if !chute_accepts(lv, pos, block, powered, &stack) {
                    continue;
                }
                let lifted = lv.atomically(|lv| {
                    let set = items::set_slot(lv, pos, 0, Some(stack));
                    let take = || with_world(|w| w.take_belt_item_at(dim, c, n, &it, part.count));
                    (set && take() == Some(true)).then_some(())
                });
                if lifted.is_none() {
                    continue;
                }
                chute_changed(lv, pos);
                let start = -((i - 1) as f32);
                with_world(|w| w.set_chute_position(dim, pos, start));
                return true;
            }
            return false;
        }
        i += 1;
    }
    false
}

/// A player's click on a smart chute's filter slot (`FilteringBehaviour.onShortInteract` through
/// `ValueSettingsInputHandler`): on a side, not sneaking, at the slot 11 px up; the held item
/// becomes its filter (a filter item taken from the hand, the one it held given back), an empty
/// hand clears it. True when the click was the slot's.
pub fn use_smart_chute(lv: &mut ServerLevel<'_>, pos: [i32; 3], click: &BlockClick<'_>) -> bool {
    let Some(p) = crate::glue::clicker(&*lv.host, click) else {
        return false;
    };
    // `ValueSettingsInputHandler.canInteract`: may build, not sneaking, no clipboard in hand.
    let sneaking = p.is_secondary_use_active(&*lv.host).unwrap_or(false);
    let held_id = click.stack.map(|s| items::id_of(&*lv.host, s));
    if !p.may_build(&*lv.host).unwrap_or(false)
        || sneaking
        || held_id.as_deref() == Some("create:clipboard")
    {
        return false;
    }
    let Some(side) = Dir::from_offset(click.hit.face) else {
        return false;
    };
    let local = crate::glue::aim(&*lv.host, p, click);
    let slot = create_engine::chute::filter_slot(side);
    match board::filter_click(
        slot,
        local,
        crate::glue::items::wrench::engine_held(held_id.as_deref()),
    ) {
        FilterClick::Miss => return false,
        FilterClick::Keep => return true,
        FilterClick::Set => {}
    }
    // With its amount board (`acceptsValueSettings`), the client holds the press: its release
    // (a short click) or the board comes on `create:value_settings` (`amount`). A fake player's
    // click is a short one at once.
    if local.is_some() && super::amount::shown(lv, pos).is_some() {
        return true;
    }
    set_smart_chute_filter(lv, pos, p, click.hand);
    true
}

/// `FilteringBehaviour.onShortInteract` on the smart chute at `pos`: the stack in `hand` becomes
/// the filter (a filter item taken from it outside creative); the one it held goes back, with
/// the frame sound; an exact amount fits the new filter's stack size.
pub(crate) fn set_smart_chute_filter(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    p: crate::platform::PlayerRef,
    hand: crate::platform::Hand,
) {
    filters::swap_filter(lv, p, hand, pos, |lv, filter| {
        let max = super::amount::filter_max(&*lv.host, filter.as_ref());
        let dim = lv.dim;
        let shown = filter.clone();
        let old = with_world(|w| {
            if let Some(a) = w.dims[dim].filter_amounts.get_mut(&pos) {
                *a = a.fitted(max);
            }
            w.set_chute_filter(dim, pos, filter)
        })
        .flatten();
        super::show_filter(lv, pos, shown.as_ref());
        old
    });
}

/// Item vaults whose blocks changed form or split (`updateConnectivity`), and their blocks
/// show it (`large`). Nothing when no vault block changed.
pub fn tick_vaults(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let large = with_world(|w| w.tick_vaults(dim)).unwrap_or_default();
    for (pos, l) in large {
        if matches!(info_at(lv, pos), Some((Block::ItemVault, _))) {
            lv.set_property(
                pos,
                "large",
                if l { "true" } else { "false" },
                UPDATE_CLIENTS,
            );
        }
    }
    // `ItemVaultCTBehaviour.connectsTo`: a vault's blocks join only each other.
    for (pos, controller) in with_world(|w| w.vault_groups(dim)).unwrap_or_default() {
        if matches!(info_at(lv, pos), Some((Block::ItemVault, _))) {
            super::super::connection_group(lv, pos, controller);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::deployer_clicks::{POS, run};
    use crate::glue::trains::test_server::TestServer;

    const PLAIN: &str = "create:chute[facing=down,shape=normal,waterlogged=false]";
    const WINDOW: &str = "create:chute[facing=down,shape=window,waterlogged=false]";
    const SMART: &str = "create:smart_chute[powered=false]";

    #[test]
    fn only_creates_fan_blows_and_counts_above_a_column() {
        use crate::glue::states;
        use crate::glue::trains::test_server::isolated_assembly;
        use create_engine::kinetics::SavedKineticState;

        isolated_assembly(
            "glue::logistics::chute::tests::only_creates_fan_blows_and_counts_above_a_column",
            || {
                let fans = ["create:encased_fan[facing=down]", "addon:fan[facing=down]"];
                let extra = [(PLAIN, 0), (fans[0], 0), (fans[1], 0)];
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |registrar| {
                    states::add_alias(registrar, "addon:fan", Block::EncasedFan).unwrap();
                });
                crate::glue::world::with_test_world(world, || {
                    for (index, name) in fans.into_iter().enumerate() {
                        let base = at(index as i32 * 3);
                        let top = [base[0], base[1] + 1, base[2]];
                        let fan = [base[0], base[1] + 2, base[2]];
                        for (pos, block) in [(base, PLAIN), (top, PLAIN), (fan, name)] {
                            crate::glue::deployer_clicks::place(&mut server, pos, block);
                        }
                        let saved = SavedKineticState {
                            speed: 32.0,
                            sequence: None,
                            source: None,
                            network: None,
                            needs_speed_update: false,
                            through: None,
                        };
                        assert_eq!(
                            with_world(|world| world.restore_kinetic_state(0, fan, saved)),
                            Some(true)
                        );
                        let level = server.level();
                        let own = index == 0;
                        assert_eq!(fan_blowing(&level, fan, Dir::Down), own.then_some(32.0));
                        assert_eq!(fan_on_column(&level, base), own);
                    }
                });
            },
        );
    }

    fn at(dx: i32) -> [i32; 3] {
        [POS[0] + dx, POS[1], POS[2]]
    }

    fn shown(s: &TestServer, pos: [i32; 3]) -> Option<String> {
        match s.entity_data.get(&pos)?.get(&CHUTE_ITEM.into())? {
            Tag::String(id) => Some(id.to_string_lossy().to_string()),
            _ => None,
        }
    }

    fn put(s: &mut TestServer, dx: i32, position: f32) {
        with_world(|w| w.set_chute_position(0, at(dx), position));
        show_chute_item(&mut s.level(), at(dx), None);
    }

    /// `ChuteRenderer` and `SmartChuteRenderer`: a stack is shown through a window, under a smart
    /// chute, and below the middle of a plain one only while fans pull it up from below.
    #[test]
    fn a_chute_tells_its_clients_the_stack_create_draws() {
        run(
            "glue::logistics::chute::tests::a_chute_tells_its_clients_the_stack_create_draws",
            &[(PLAIN, 0), (WINDOW, 1), (SMART, 0)],
            &["minecraft:dirt"],
            |s| {
                for (dx, name) in [(0, PLAIN), (2, WINDOW), (4, SMART)] {
                    s.container(at(dx), name, 1);
                    s.entity_data.insert(at(dx), Default::default());
                    let dirt = s.stack("minecraft:dirt", 16);
                    s.put_slot(at(dx), 0, Some(dirt));
                }
                for dx in [0, 2, 4] {
                    put(s, dx, 0.5);
                }
                assert_eq!(shown(s, at(0)), None);
                assert_eq!(shown(s, at(2)).as_deref(), Some("minecraft:dirt"));
                assert_eq!(shown(s, at(4)), None);
                put(s, 4, -0.5);
                assert_eq!(shown(s, at(4)).as_deref(), Some("minecraft:dirt"));
                put(s, 4, 0.3);
                assert_eq!(shown(s, at(4)).as_deref(), Some(""));
                put(s, 4, -0.2);
                assert_eq!(shown(s, at(4)).as_deref(), Some("minecraft:dirt"));
                // No fan under the plain chute: nothing below its middle either.
                put(s, 0, -0.5);
                assert_eq!(shown(s, at(0)), None);
                // Data a quiet chute loads (`/data`, `/clone`) is read again.
                put(s, 0, 0.5);
                let copied = Tag::String("minecraft:dirt".into());
                s.entity_data
                    .get_mut(&at(0))
                    .unwrap()
                    .insert(CHUTE_ITEM.into(), copied);
                forget_at(0, at(0));
                put(s, 0, 0.5);
                assert_eq!(shown(s, at(0)).as_deref(), Some(""));
            },
        );
    }

    #[test]
    fn a_long_item_in_a_chute_is_shown_short() {
        use crate::glue::logistics::names::testing::{assert_drawn_the_same, chestplate, written};
        run(
            "glue::logistics::chute::tests::a_long_item_in_a_chute_is_shown_short",
            &[(PLAIN, 0), (WINDOW, 1)],
            &["minecraft:leather_chestplate"],
            |s| {
                s.container(at(0), WINDOW, 1);
                s.entity_data.insert(at(0), Default::default());
                let stack = items::stack_of(&s.fake, &chestplate(), 1);
                assert!(stack.is_some());
                s.put_slot(at(0), 0, stack);
                put(s, 0, 0.5);
                written(&s.entity_data[&at(0)]);
                assert_drawn_the_same(
                    &shown(s, at(0)).unwrap(),
                    crate::glue::logistics::names::SHOWN_MAX,
                );
            },
        );
    }

    #[test]
    fn a_chute_throws_at_a_block_without_a_full_side() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::logistics::chute::tests::a_chute_throws_at_a_block_without_a_full_side",
            || {
                const PIPE: &str = "create:fluid_pipe";
                const CASING: &str = "create:brass_casing";
                let (mut s, world) =
                    crate::glue::trains::test_server::TestServer::with_extra_states(
                        &[],
                        &[(PIPE, 0), (CASING, 0)],
                        |_| (),
                    );
                let pipe = s.state(PIPE);
                s.outlines.insert(pipe, [0.25, 0.25, 0.0, 0.75, 0.75, 1.0]);
                crate::glue::world::with_test_world(world, || {
                    let at = [0, 64, 0];
                    for (block, falls) in [(PIPE, true), (CASING, false)] {
                        s.place(at, block);
                        for up in [false, true] {
                            assert_eq!(falls_through(&s.level(), at, up), falls, "{block} {up}");
                        }
                    }
                });
            },
        );
    }
}
