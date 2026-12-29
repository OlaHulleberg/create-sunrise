//! Andesite and brass tunnels on the server: casing their belt when placed (`TunnelItem`), their shape from
//! what lies beside their segment, and brass tunnels sharing a stack out among their sides
//! (`BrassTunnelBlockEntity.tick`).

use super::super::server::{ServerLevel, update_all};
use super::super::world::with_world;
use super::belt::{belt_segment, handle_insertion};
use super::info_at;
use crate::glue::config;
use crate::platform::HostBlockStates;
use create_engine::Block;
use create_engine::belt::Slope;
use create_engine::board::{self, FilterClick};
use create_engine::kinetics::{Axis, Dir};
use create_engine::tunnel;

/// A tunnel's axis and shape at `pos`; None for any other block.
pub fn tunnel_state(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<(Axis, tunnel::Shape)> {
    let (block, info) = info_at(lv, pos)?;
    matches!(block, Block::AndesiteTunnel | Block::BrassTunnel)
        .then_some((info.axis?, info.tunnel?))
}

/// The brass tunnel's axis at `pos`, if a brass tunnel is there.
fn brass_axis(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Axis> {
    let (block, info) = info_at(lv, pos)?;
    (block == Block::BrassTunnel).then_some(info.axis?)
}

/// `BeltTunnelBlockEntity.flaps` (`updateTunnelConnections`): the open sides of the tunnel at
/// `pos` (axis `axis`, shape `shape`) that no tunnel continues and no extended belt funnel
/// facing back into it closes.
fn flaps(lv: &ServerLevel<'_>, pos: [i32; 3], axis: Axis, shape: tunnel::Shape) -> Vec<Dir> {
    tunnel::sides(axis, shape)
        .into_iter()
        .filter(|d| {
            let o = d.offset();
            let next = [pos[0] + o[0], pos[1], pos[2] + o[2]];
            if tunnel_state(lv, next).is_some() {
                return false;
            }
            !super::funnel::funnel_at(lv, next).is_some_and(|f| {
                f.belt == Some(create_engine::funnel::BeltShape::Extended)
                    && f.facing == d.opposite()
            })
        })
        .collect()
}

/// `flaps` not empty.
fn has_flaps(lv: &ServerLevel<'_>, pos: [i32; 3], axis: Axis, shape: tunnel::Shape) -> bool {
    !flaps(lv, pos, axis, shape).is_empty()
}

/// `BrassTunnelBlockEntity.hasDistributionBehaviour` of the brass tunnel at `pos`: it has flaps,
/// and is connected with a brass tunnel beside it or has a flap across its axis.
pub fn has_distribution(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    let Some(axis) = brass_axis(lv, pos) else {
        return false;
    };
    let Some((_, shape)) = tunnel_state(lv, pos) else {
        return false;
    };
    let f = flaps(lv, pos, axis, shape);
    let dim = lv.dim;
    let connected = with_world(|w| {
        w.dims[dim]
            .brass
            .get(&pos)
            .is_some_and(|b| b.connected_left || b.connected_right)
    })
    .unwrap_or(false);
    !f.is_empty() && (connected || f.iter().any(|d| d.axis() != axis))
}

/// `BrassTunnelBlockEntity.canInsert`: whether an item entering from `side` is accepted by the
/// tunnel's own filter and (when distributing) its held slot.
pub fn can_insert(lv: &ServerLevel<'_>, pos: [i32; 3], side: Dir, item: &str) -> bool {
    let distributing = has_distribution(lv, pos);
    if distributing && holds_unknown(lv, pos) {
        return false;
    }
    let filter_passes = own_filter_passes(lv, pos, side, item);
    let dim = lv.dim;
    with_world(|w| {
        w.dims[dim]
            .brass
            .get(&pos)
            .is_some_and(|b| b.can_insert(distributing, filter_passes))
    })
    .unwrap_or(false)
}

/// Whether the slot of the brass tunnel at `pos` holds an item the game doesn't know (its mod is
/// gone): the tunnel holds it, and hands out nothing until it is known again.
fn holds_unknown(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    lv.unknown_in(pos, 0..1)
}

/// `canTakeItems`: the brass tunnel at `pos` holds no stack and does not hand out with its
/// synchronized group.
pub fn can_take(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    let dim = lv.dim;
    with_world(|w| {
        w.dims[dim]
            .brass
            .get(&pos)
            .is_some_and(create_engine::tunnel::Brass::can_take)
    })
    .unwrap_or(false)
        && !holds_unknown(lv, pos)
}

/// `getStackToDistribute().isEmpty()` of the brass tunnel at `pos`.
pub fn holds_nothing(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    let dim = lv.dim;
    with_world(|w| {
        w.dims[dim]
            .brass
            .get(&pos)
            .is_some_and(create_engine::tunnel::Brass::holds_nothing)
    })
    .unwrap_or(false)
        && !holds_unknown(lv, pos)
}

/// `BrassTunnelItemHandler.insertItem`: whether the brass tunnel at `pos` passes inserts to its
/// belt below, accepts them to distribute, or holds them back.
pub fn handler_target(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<tunnel::HandlerTarget> {
    let distributing = has_distribution(lv, pos);
    let dim = lv.dim;
    with_world(|w| {
        w.dims[dim]
            .brass
            .get(&pos)
            .map(|b| b.handler_target(distributing))
    })
    .flatten()
}

/// `setStackToDistribute`: the brass tunnel at `pos` holds `item` (come in by side `from`) to
/// hand out, in its block entity's slot (for hoppers and funnels) and its state. False, and
/// neither changed, when the slot refused it.
#[must_use]
pub fn set_stack(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    item: &create_engine::belt::Item,
    from: Option<Dir>,
) -> bool {
    let dim = lv.dim;
    let stack = super::belt::belt_stack(lv, item);
    if !super::items::set_slot(lv, pos, 0, stack) {
        return false;
    }
    with_world(|w| {
        let d = &mut w.dims[dim];
        let Some(b) = d.brass.get_mut(&pos) else {
            return;
        };
        b.stack = (item.count > 0).then(|| (item.item.to_string(), item.count));
        b.stack_progress = item.progress.clone();
        b.entered_from = from;
        b.progress = -1;
        b.new_item = item.count > 0;
        w.mark_unsaved(dim, pos);
    });
    true
}

/// The brass tunnel at `pos` takes `item`, come in by side `from`, of more than a full stack as
/// much as its slot holds. The count left.
#[must_use]
pub fn take_stack(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    item: &create_engine::belt::Item,
    from: Dir,
) -> u8 {
    let part = super::belt::slot_part(&*lv.host, item);
    if set_stack(lv, pos, &part, Some(from)) {
        item.count - part.count
    } else {
        item.count
    }
}

/// The stack a brass tunnel's slot holds changed by a hopper, a funnel or another mod (its
/// `BrassTunnelItemHandler`): its state takes it as `setStackToDistribute(stack, null)`; a
/// write of the tunnel's own is no change, nor is a slot that can't be read ([`holds_unknown`]).
pub fn slot_changed(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    if holds_unknown(lv, pos) {
        return;
    }
    let dim = lv.dim;
    let now = super::items::slot(lv, pos, 0).map(|s| {
        let (name, progress) = super::belt::belt_name(&*lv.host, &s);
        (name, s.count().min(255) as u8, progress)
    });
    with_world(|w| {
        let d = &mut w.dims[dim];
        let Some(b) = d.brass.get_mut(&pos) else {
            return;
        };
        let held = now.as_ref().map(|(n, c, _)| (n.clone(), *c));
        if held == b.stack {
            return;
        }
        b.stack = held;
        b.stack_progress = now.and_then(|n| n.2);
        b.entered_from = None;
        b.progress = -1;
        b.new_item = b.stack.is_some();
        w.mark_unsaved(dim, pos);
    });
}

/// The stack the brass tunnel at `t` holds.
fn held_stack(lv: &ServerLevel<'_>, t: [i32; 3]) -> Option<crate::platform::ItemStack> {
    let dim = lv.dim;
    let ((item, n), progress) = with_world(|w| {
        let b = w.dims[dim].brass.get(&t)?;
        Some((b.stack.clone()?, b.stack_progress.clone()))
    })??;
    super::items::slot(lv, t, 0).or_else(|| {
        let mut one = create_engine::belt::Item::new(&item, n, 0, false);
        one.progress = progress;
        super::belt::belt_stack(lv, &one)
    })
}

/// `grabAllStacksOfGroup(true)`: what the brass tunnel at `pos` and those joined to it hold.
pub(crate) fn group_stacks(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Vec<crate::platform::ItemStack> {
    let Some(axis) = brass_axis(lv, pos) else {
        return Vec::new();
    };
    brass_group(lv, pos, axis)
        .into_iter()
        .filter_map(|t| held_stack(lv, t))
        .collect()
}

/// `BrassTunnelBlock.useWithoutItem` (`grabAllStacksOfGroup`). True when there were any.
pub fn grab_stacks(lv: &mut ServerLevel<'_>, pos: [i32; 3], player: u128) -> bool {
    let Some(axis) = brass_axis(lv, pos) else {
        return false;
    };
    let dim = lv.dim;
    let mut taken = Vec::new();
    for t in brass_group(lv, pos, axis) {
        let held = with_world(|w| w.dims[dim].brass.get(&t).is_some_and(|b| b.stack.is_some()));
        if held != Some(true) || holds_unknown(lv, t) {
            continue;
        }
        let held = with_world(|w| {
            let b = w.dims[dim].brass.get(&t)?;
            Some((b.stack.clone()?, b.stack_progress.clone()))
        });
        let kept = held.flatten().and_then(|((item, n), progress)| {
            let mut one = create_engine::belt::Item::new(&item, n, 0, false);
            one.progress = progress;
            super::belt::belt_stack(lv, &one)
        });
        let Some(stack) = super::items::slot(lv, t, 0).or(kept) else {
            continue;
        };
        let empty = create_engine::belt::Item::new("minecraft:air", 0, 0, false);
        if set_stack(lv, t, &empty, None) {
            taken.push(stack);
        }
    }
    if taken.is_empty() {
        return false;
    }
    for stack in taken {
        super::items::give(&mut *lv.host, player, stack);
    }
    let seed = super::items::random_angle(lv, pos) as f32 / 360.0;
    lv.level.play_sound(
        &mut *lv.host,
        "minecraft:entity.item.pickup",
        pos.map(|v| f64::from(v) + 0.5),
        crate::platform::SoundSource::Players,
        0.2,
        1.0 + seed,
        None,
    );
    true
}

/// `BeltTunnelItem.updateCustomBlockEntityTag`: the belt segment under a tunnel placed from its
/// item takes the tunnel's casing while it has none, as the block is placed; the tunnel takes
/// its shape (`getStateForPlacement`) and looks at its connections (`onPlace`) at once.
pub struct TunnelItem;

#[crate::platform::sunrise_part]
impl crate::platform::ItemPart for TunnelItem {
    fn on_block_placed_by(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        event: &mut crate::platform::OnBlockPlacedByEvent<'_>,
    ) {
        let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        let dimension = dimension.to_string();
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        let pos = event.pos;
        let kind = match info_at(&lv, pos) {
            Some((Block::BrassTunnel, _)) => create_engine::belt::BRASS_CASING,
            Some((Block::AndesiteTunnel, _)) => create_engine::belt::ANDESITE_CASING,
            _ => return,
        };
        let below = [pos[0], pos[1] - 1, pos[2]];
        if info_at(&lv, below).and_then(|(_, i)| i.belt).is_none() {
            return;
        }
        let cased = lv.block_state(below).is_some_and(|s| {
            s.property(&lv.host.block_states(), "casing").ok().flatten() == Some("true")
        });
        if !cased {
            super::belt::set_casing(&mut lv, below, Some(kind));
        }
        shape_tunnel(&mut lv, pos, true, false);
        // `onPlace`: its connections, before the save that can follow the placement at once.
        update_brass_connections(&mut lv, vec![pos]);
        super::super::persist::publish(&mut lv);
    }
}

/// `BrassTunnelBlockEntity.getAdjacent`: the brass tunnel of the same axis beside the one at
/// `pos` across its axis (`left`: counterclockwise from the axis' positive way).
fn brass_adjacent(lv: &ServerLevel<'_>, pos: [i32; 3], axis: Axis, left: bool) -> Option<[i32; 3]> {
    let next = tunnel::adjacent_pos(pos, axis, left);
    (brass_axis(lv, next) == Some(axis)).then_some(next)
}

/// `BrassTunnelBlockEntity.updateTunnelConnections` → `updateFilterPresence`: the tunnel at
/// `pos` keeps the side filters of the open sides of `open` (its axis and shape).
fn keep_side_filters(lv: &mut ServerLevel<'_>, pos: [i32; 3], open: (Axis, tunnel::Shape)) {
    let dim = lv.dim;
    let sides = tunnel::sides(open.0, open.1);
    if with_world(|w| w.keep_side_filters(dim, pos, &sides)).unwrap_or(false) {
        show_tunnel_filters(lv, pos);
    }
}

/// `BeltTunnelBlock.getTunnelState` for the tunnel at `pos`: it takes the shape its segment's
/// outputs give (`at_once`: as placed or `updateTunnel`; otherwise `updateShape`, keeping a state
/// whose window still fits). With `check_survive` (`neighborChanged` from the block below, the
/// one place `canSurvive` is asked) it breaks without a cased, flat belt below; `onPlace`,
/// `getStateForPlacement` and `updateShape` never break it, and without a belt below it defaults
/// to `Axis::X` (`getTunnelState` starts from `defaultBlockState()`).
fn shape_tunnel(lv: &mut ServerLevel<'_>, pos: [i32; 3], at_once: bool, check_survive: bool) {
    let belt_below = |lv: &ServerLevel<'_>, p: [i32; 3]| {
        let below = [p[0], p[1] - 1, p[2]];
        if lv.block_state(below)?.block() != crate::glue::states::key(Block::Belt) {
            return None;
        }
        info_at(lv, below).and_then(|(_, i)| i.belt)
    };
    let cased = |lv: &ServerLevel<'_>, p: [i32; 3]| {
        let Some(state) = lv.block_state([p[0], p[1] - 1, p[2]]) else {
            return false;
        };
        let facts = lv.host.block_states();
        state.property(&facts, "casing").ok().flatten() == Some("true")
    };
    let Some(now) = tunnel_state(lv, pos) else {
        return;
    };
    let belt = belt_below(lv, pos);
    let horizontal = belt.is_some_and(|s| s.slope == Slope::Horizontal);
    if check_survive && (!horizontal || !cased(lv, pos)) {
        lv.destroy_block(pos, true);
        return;
    }
    let axis = belt.map_or(Axis::X, |s| s.facing.axis());
    // `hasValidOutput` beside the belt segment: a belt across it, or anything taking items
    // from that side (`DirectBeltInputBehaviour.canInsertFromSide`: a depot, an ejector, a
    // floor funnel, a chute, an item drain, a processing machine).
    let output = |lv: &ServerLevel<'_>, side: Dir| {
        let o = side.offset();
        let p = [pos[0] + o[0], pos[1] - 1, pos[2] + o[2]];
        if let Some((Block::Belt, i)) = info_at(lv, p) {
            return i.belt.is_some_and(|b| b.facing.axis() == side.axis());
        }
        super::belt::direct_input_at(lv, p) && super::belt::direct_input_accepts(lv, p, side)
    };
    let left = tunnel::left(axis);
    let (on_left, on_right) = (output(lv, left), output(lv, left.opposite()));
    // `canHaveWindow`: tunnels on both ends.
    let fw = if axis == Axis::X {
        Dir::East
    } else {
        Dir::South
    };
    // Or an extended belt funnel facing back into it, but not on both.
    let ends = [fw, fw.opposite()].map(|d| {
        let o = d.offset();
        let next = [pos[0] + o[0], pos[1], pos[2] + o[2]];
        let funnel = super::funnel::funnel_at(lv, next).is_some_and(|f| {
            f.belt == Some(create_engine::funnel::BeltShape::Extended) && f.facing == d.opposite()
        });
        (tunnel_state(lv, next).is_some() || funnel, funnel)
    });
    let window = ends[0].0 && ends[1].0 && !(ends[0].1 && ends[1].1);
    let fresh = (axis, tunnel::shape_for(on_left, on_right, window));
    let (axis2, shape2) = if at_once {
        fresh
    } else {
        tunnel::updated(now, fresh)
    };
    // `updateShape` runs `updateTunnelConnections` before its state is set, `updateTunnel` after.
    keep_side_filters(lv, pos, if at_once { (axis2, shape2) } else { now });
    if (axis2, shape2) == now {
        return;
    }
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let next = {
        let facts = lv.host.block_states();
        let axis_name = if axis2 == Axis::X { "x" } else { "z" };
        state
            .with(&facts, "axis", axis_name)
            .and_then(|s| s.with(&facts, "shape", shape2.name()))
    };
    if let Ok(next) = next {
        lv.set_state(pos, next, update_all());
    }
}

/// Andesite tunnels: those whose block below changed break without a cased, flat belt below
/// (`neighborChanged`, `canSurvive`); those whose surroundings changed take the shape the belts
/// and depots beside their segment give (`updateShape`, `getTunnelState`).
pub fn tick_tunnels(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let Some((new, kept, fresh, survive, initialized)) = with_world(|w| {
        let d = &mut w.dims[dim];
        (
            std::mem::take(&mut d.tunnels_new),
            std::mem::take(&mut d.tunnel_checks),
            std::mem::take(&mut d.tunnel_fresh),
            std::mem::take(&mut d.tunnel_survive),
            std::mem::take(&mut d.brass_initialize),
        )
    }) else {
        return;
    };
    if new.is_empty()
        && kept.is_empty()
        && fresh.is_empty()
        && survive.is_empty()
        && initialized.is_empty()
    {
        return;
    }
    let mut checks: Vec<([i32; 3], bool, bool)> = fresh
        .into_iter()
        .map(|p| (p, true, false))
        .chain(kept.into_iter().map(|p| (p, false, false)))
        .chain(survive.into_iter().map(|p| (p, false, true)))
        .collect();
    // One look per tunnel: a fresh look wins over a kept one, and any survival ask stays.
    checks.sort_by_key(|c| c.0);
    checks.dedup_by(|cur, prev| {
        if cur.0 != prev.0 {
            return false;
        }
        prev.1 |= cur.1;
        prev.2 |= cur.2;
        true
    });
    let check_positions: Vec<[i32; 3]> = checks.iter().map(|c| c.0).collect();
    for (pos, at_once, check_survive) in checks {
        shape_tunnel(lv, pos, at_once, check_survive);
    }
    // `BrassTunnelBlockEntity.updateTunnelConnections`: newly placed tunnels run before neighbour
    // shape updates (matching `onPlace` before `updateShape`), so a joining tunnel takes the
    // group's mode; a loaded one looks at its connections again (`initialize`).
    for &p in &initialized {
        if let Some(open) = tunnel_state(lv, p) {
            keep_side_filters(lv, p, open);
        }
    }
    let mut conn_checks = new;
    for p in initialized.into_iter().chain(check_positions) {
        if !conn_checks.contains(&p) {
            conn_checks.push(p);
        }
    }
    update_brass_connections(lv, conn_checks);
}

/// `BrassTunnelBlockEntity.updateTunnelConnections` for the brass tunnels at `roots`, in order:
/// their connections across their axis, and the mode handed on to a tunnel newly joined. Each
/// tunnel reached publishes its row's connection group (`tunnel::chain_group`), which its top's
/// connected texture joins by.
fn update_brass_connections(lv: &mut ServerLevel<'_>, roots: Vec<[i32; 3]>) {
    let dim = lv.dim;
    let brass_info = collect_brass_info(lv, &roots);
    if brass_info.is_empty() {
        return;
    }
    with_world(|w| {
        let d = &mut w.dims[dim];
        let mut changed = Vec::new();
        for p in roots {
            tunnel::update_connections(
                p,
                &mut d.brass,
                &|q| brass_info.get(&q).copied(),
                &mut changed,
            );
        }
        for p in changed {
            w.mark_unsaved(dim, p);
        }
    });
    let groups: Vec<([i32; 3], Option<[i32; 3]>)> = with_world(|w| {
        let d = &w.dims[dim];
        brass_info
            .iter()
            .map(|(&p, &(axis, _))| {
                (
                    p,
                    tunnel::chain_group(p, axis, |p| Some(d.brass.get(&p)?.connected())),
                )
            })
            .collect()
    })
    .unwrap_or_default();
    for (p, group) in groups {
        super::super::connection_group(lv, p, group);
    }
}

/// Collects `(axis, has_flaps)` for every brass tunnel reachable from `roots` across its axis.
fn collect_brass_info(
    lv: &ServerLevel<'_>,
    roots: &[[i32; 3]],
) -> std::collections::HashMap<[i32; 3], (Axis, bool)> {
    let mut brass_info = std::collections::HashMap::new();
    let mut stack = roots.to_vec();
    while let Some(p) = stack.pop() {
        if brass_info.contains_key(&p) {
            continue;
        }
        let Some(axis) = brass_axis(lv, p) else {
            continue;
        };
        let Some((_, shape)) = tunnel_state(lv, p) else {
            continue;
        };
        brass_info.insert(p, (axis, has_flaps(lv, p, axis, shape)));
        for left in [true, false] {
            stack.push(tunnel::adjacent_pos(p, axis, left));
        }
    }
    brass_info
}

/// A player's click on a brass tunnel's side filter slot (`SidedFilteringBehaviour` through
/// `ValueSettingsInputHandler`, at `BrassTunnelFilterSlot`): the held item becomes that side's
/// filter (a filter item taken from the hand, the one it held given back), an empty hand clears
/// it. True when the click was a slot's.
pub fn use_tunnel_filter(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    click: &crate::platform::BlockClick<'_>,
) -> bool {
    let Some((axis, shape)) = tunnel_state(lv, pos) else {
        return false;
    };
    let Some(p) = crate::glue::clicker(&*lv.host, click) else {
        return false;
    };
    if !crate::glue::interaction::values::may_use_value_box(&*lv.host, p) {
        return false;
    }
    let held = click.stack.map(|s| super::items::id_of(&*lv.host, s));
    let Some(side) = Dir::from_offset(click.hit.face) else {
        return false;
    };
    let local = crate::glue::aim(&*lv.host, p, click);
    let slot = tunnel::filter_slot(axis, shape, side);
    match board::filter_click(
        slot,
        local,
        crate::glue::items::wrench::engine_held(held.as_deref()),
    ) {
        FilterClick::Miss => return false,
        FilterClick::Keep => return true,
        FilterClick::Set => {}
    }
    crate::glue::items::filters::swap_filter(lv, p, click.hand, pos, |lv, filter| {
        let dim = lv.dim;
        let old = with_world(|w| {
            let d = &mut w.dims[dim];
            d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
            match filter {
                Some(f) => d.tunnel_filters.insert((pos, side), f),
                None => d.tunnel_filters.remove(&(pos, side)),
            }
        })
        .flatten();
        show_tunnel_filters(lv, pos);
        old
    });
    true
}

/// The block entity key listing the items a brass tunnel's side filter slots show, by side
/// (`Dir` order; an empty string: none), synced for its clients to draw.
pub const SIDE_FILTERS: &str = "SideFilters";

/// Shows the brass tunnel at `pos`'s side filters (`SIDE_FILTERS`).
pub fn show_tunnel_filters(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    use crate::glue::items::filters;
    let dim = lv.dim;
    let ids: Vec<crate::platform::Tag> = Dir::ALL
        .iter()
        .map(|side| {
            let f =
                with_world(|w| w.dims[dim].tunnel_filters.get(&(pos, *side)).cloned()).flatten();
            let id = f
                .and_then(|f| filters::filter_stack(&*lv.host, &f))
                .map(|s| super::items::id_of(&*lv.host, &s))
                .unwrap_or_default();
            crate::platform::Tag::String(id.as_str().into())
        })
        .collect();
    if let Some(e) = lv.host.block_entity(lv.level, pos) {
        let ids = crate::platform::Tag::List(ids);
        let shown = e.data(&*lv.host);
        if shown.and_then(|d| d.get(&SIDE_FILTERS.into()).cloned()) == Some(ids.clone()) {
            return;
        }
        let data = crate::platform::Compound::from([(SIDE_FILTERS.into(), ids)]);
        let _ = e.merge_data(&mut *lv.host, data);
    }
}

/// `selectionMode.withCallback`: the brass tunnel at `pos` and those connected with it take
/// mode `mode`.
pub fn set_brass_mode(lv: &ServerLevel<'_>, pos: [i32; 3], mode: tunnel::Mode) {
    let brass_info = collect_brass_info(lv, &[pos]);
    let dim = lv.dim;
    with_world(|w| {
        let mut changed = Vec::new();
        tunnel::set_group_mode(
            pos,
            mode,
            &mut w.dims[dim].brass,
            &|q| brass_info.get(&q).copied(),
            &mut changed,
        );
        for p in changed {
            w.mark_unsaved(dim, p);
        }
    });
}

/// `BrassTunnelBlockEntity.testFlapFilter`: whether `stack` (item `item`) may pass side `side` of
/// the brass tunnel at `pos`: its filter there, else the filter of the block beside it there (a
/// brass funnel's or smart chute's), else anything.
pub fn flap_filter_passes(lv: &ServerLevel<'_>, pos: [i32; 3], side: Dir, item: &str) -> bool {
    let dim = lv.dim;
    let o = side.offset();
    let beside = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
    with_world(|w| {
        let d = &w.dims[dim];
        let f = d
            .tunnel_filters
            .get(&(pos, side))
            .or_else(|| d.chute_filters.get(&beside));
        crate::glue::items::filters::passes_item(&*lv.host, f, item)
    })
    .unwrap_or(true)
}

/// `SidedFilteringBehaviour.test(side, stack)`: the brass tunnel at `pos`'s own filter on side
/// `side` passes item `item` (none passes anything).
pub fn own_filter_passes(lv: &ServerLevel<'_>, pos: [i32; 3], side: Dir, item: &str) -> bool {
    let dim = lv.dim;
    with_world(|w| {
        let f = w.dims[dim].tunnel_filters.get(&(pos, side));
        crate::glue::items::filters::passes_item(&*lv.host, f, item)
    })
    .unwrap_or(true)
}

/// `flapFilterEmpty`: no filter on side `side` of the brass tunnel at `pos`, nor beside it.
fn flap_filter_empty(lv: &ServerLevel<'_>, pos: [i32; 3], side: Dir) -> bool {
    let dim = lv.dim;
    let o = side.offset();
    let beside = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
    with_world(|w| {
        let d = &w.dims[dim];
        !d.tunnel_filters.contains_key(&(pos, side)) && !d.chute_filters.contains_key(&beside)
    })
    .unwrap_or(true)
}

/// The brass tunnels connected with the one at `pos` across its axis, itself first
/// (`gatherValidOutputs`' walk with `getAdjacent`).
fn brass_group(lv: &ServerLevel<'_>, pos: [i32; 3], axis: Axis) -> Vec<[i32; 3]> {
    let mut group = vec![pos];
    for left in [true, false] {
        let mut at = pos;
        while let Some(next) = brass_adjacent(lv, at, axis, left) {
            at = next;
            group.push(at);
        }
    }
    group
}

/// `addValidOutputsOf`: the sides of the brass tunnel at `t` its stack may go out by, as
/// (tunnel, side): for the distributing tunnel itself (`own`) the sides across the belt first,
/// then ahead; never back, never ahead of a still belt, not into a belt funnel pulling from that
/// side; a side with something taking items there (`DirectBeltInputBehaviour`), or the way ahead
/// when nothing solid stops it (the stack is thrown off the belt there).
fn valid_outputs_of(lv: &ServerLevel<'_>, t: [i32; 3], own: bool) -> Vec<([i32; 3], Dir)> {
    let dim = lv.dim;
    let below = [t[0], t[1] - 1, t[2]];
    let Some((c, _, seg)) = belt_segment(lv, below) else {
        return Vec::new();
    };
    let Some((axis, shape)) = tunnel_state(lv, t) else {
        return Vec::new();
    };
    let speed = with_world(|w| w.speed(dim, c)).flatten().unwrap_or(0.0);
    let movement = create_engine::belt::movement_facing(speed, seg.facing);
    let open = tunnel::sides(axis, shape);
    let order = [Dir::South, Dir::West, Dir::North, Dir::East];
    let mut out = Vec::new();
    for side_pass in [true, false] {
        if !own && side_pass {
            continue;
        }
        for d in order {
            if d == movement && speed == 0.0 {
                continue;
            }
            if own && side_pass == (d.axis() == movement.axis()) {
                continue;
            }
            if d == movement.opposite() || !open.contains(&d) {
                continue;
            }
            let o = d.offset();
            let offset = [below[0] + o[0], below[1], below[2] + o[2]];
            let funnel = super::funnel::funnel_at(lv, [offset[0], offset[1] + 1, offset[2]]);
            if funnel.is_some_and(|f| {
                f.belt == Some(create_engine::funnel::BeltShape::Pulling) && f.facing == d
            }) {
                continue;
            }
            if super::belt::direct_input_at(lv, offset) {
                if super::belt::direct_input_accepts(lv, offset, d) {
                    out.push((t, d));
                }
                continue;
            }
            if d == movement && !solid_toward(lv, offset, d.opposite()) {
                out.push((t, d));
            }
        }
    }
    out
}

/// `BlockHelper.hasBlockSolidSide` of the block at `pos` on side `face`.
fn solid_toward(lv: &ServerLevel<'_>, pos: [i32; 3], face: Dir) -> bool {
    let face = match face {
        Dir::Down => crate::platform::BlockFace::Down,
        Dir::Up => crate::platform::BlockFace::Up,
        Dir::North => crate::platform::BlockFace::North,
        Dir::South => crate::platform::BlockFace::South,
        Dir::West => crate::platform::BlockFace::West,
        Dir::East => crate::platform::BlockFace::East,
    };
    lv.level
        .block_face_sturdy(&*lv.host, pos, face, crate::platform::SupportType::Full)
        == Some(true)
}

/// `insertIntoTunnel`: `n` of the stack out of side `d` of the brass tunnel `t` (None: that side
/// takes none of it, else what is left). Its filter must pass it; something taking items there
/// takes what it does (and the flap swings out); else, ahead, the stack is thrown off the belt.
pub(super) fn insert_into_tunnel(
    lv: &mut ServerLevel<'_>,
    t: [i32; 3],
    d: Dir,
    item: &create_engine::belt::Item,
    simulate: bool,
) -> Option<u8> {
    crate::glue::items::filters::ask_about_item(lv.host, &item.item);
    if !flap_filter_passes(lv, t, d, &item.item) {
        return None;
    }
    let dim = lv.dim;
    let below = [t[0], t[1] - 1, t[2]];
    let (c, index, seg) = belt_segment(lv, below)?;
    let o = d.offset();
    let p = [below[0] + o[0], below[1], below[2] + o[2]];
    if super::belt::direct_input_at(lv, p) {
        if !super::belt::direct_input_accepts(lv, p, d) {
            return None;
        }
        // `sideOutput.handleInsertion(stack, side, simulate)`: what it takes, or would.
        let left = handle_insertion(lv, p, d, item, false, simulate).unwrap_or(item.count);
        if left == 0 && !simulate {
            super::flaps::tunnel(lv, below, d, false);
        }
        return Some(left);
    }
    let speed = with_world(|w| w.speed(dim, c)).flatten().unwrap_or(0.0);
    let movement = create_engine::belt::movement_facing(speed, seg.facing);
    if d != movement || solid_toward(lv, p, d.opposite()) {
        return None;
    }
    if !simulate {
        super::flaps::tunnel(lv, below, d, true);
        // Thrown off ahead of the segment, forward and a little up.
        let length = with_world(|w| {
            let dd = &w.dims[dim];
            dd.belts.get(&c).map(|b| b.chain.len() as i32)
        })
        .flatten()
        .unwrap_or(1);
        let aware = create_engine::belt::direction_aware_speed(speed, seg.facing);
        let extra = if aware > 0.0 { 1 } else { 0 };
        let at = create_engine::belt::vector_for_offset(c, &seg, length, (index + extra) as f32);
        let v = create_engine::belt::movement_speed(speed)
            .abs()
            .max(1.0 / 8.0);
        let dv = d.offset();
        let motion = [
            f64::from(dv[0]) * f64::from(v),
            1.0 / 8.0,
            f64::from(dv[2]) * f64::from(v),
        ];
        if let Some(stack) = super::belt::belt_stack(lv, item) {
            super::items::drop_stack(lv, [at[0], at[1] + 6.0 / 16.0, at[2]], motion, stack, 10);
        }
    }
    Some(0)
}

/// The turn of a brass tunnel in the shared transport walk (`BrassTunnelBlockEntity.tick`, in
/// the level's block-entity order: a belt or depot ticked before it holds what it hands out
/// until its next turn): two ticks after a stack arrives (then every `brassTunnelTimer` while
/// some is left), the stack is split among the outputs of the tunnel and those connected with
/// it, filtered sides first, as its mode says; synchronizing tunnels hand out only while every
/// one of their group holds a stack.
pub(super) fn tick_brass(lv: &mut ServerLevel<'_>, t: [i32; 3]) {
    let dim = lv.dim;
    let Some(mut b) = with_world(|w| w.dims[dim].brass.get(&t).cloned()).flatten() else {
        return;
    };
    if b.stack.is_some() && holds_unknown(lv, t) {
        return;
    }
    let below = [t[0], t[1] - 1, t[2]];
    let rpm = belt_segment(lv, below)
        .and_then(|(c, ..)| with_world(|w| w.speed(dim, c)).flatten())
        .unwrap_or(0.0);
    let save = |b: &tunnel::Brass| {
        with_world(|w| {
            let d = &mut w.dims[dim];
            let changed = d
                .brass
                .get(&t)
                .is_some_and(|x| x.to_saved() != b.to_saved());
            if let Some(x) = d.brass.get_mut(&t) {
                *x = b.clone();
            }
            if changed {
                w.mark_unsaved(dim, t);
            }
        });
    };
    let phase = b.begin_tick(rpm != 0.0);
    if matches!(phase, tunnel::BrassPhase::Idle | tunnel::BrassPhase::Wait) {
        save(&b);
        return;
    }
    let Some((axis, _)) = tunnel_state(lv, t) else {
        return;
    };
    if phase == tunnel::BrassPhase::Gather {
        let group = brass_group(lv, t, axis);
        let held: Vec<bool> = group
            .iter()
            .map(|p| {
                with_world(|w| w.dims[dim].brass.get(p).is_some_and(|x| x.stack.is_some()))
                    .unwrap_or(false)
            })
            .collect();
        let (sync_update, can_gather) = b.gather_sync(&held);
        if let Some(synced) = sync_update {
            with_world(|w| {
                let mut changed = Vec::new();
                let d = &mut w.dims[dim];
                for p in &group {
                    if let Some(x) = d.brass.get_mut(p)
                        && x.synced != synced
                    {
                        x.synced = synced;
                        changed.push(*p);
                    }
                }
                for p in changed {
                    w.mark_unsaved(dim, p);
                }
            });
        }
        if !can_gather {
            save(&b);
            return;
        }
        let Some((item, count)) = b.stack.clone() else {
            save(&b);
            return;
        };
        let mut one = create_engine::belt::Item::new(&item, count, 180, false);
        one.progress = b.stack_progress.clone();
        let mut targets = tunnel::Targets::default();
        for (i, g) in group.iter().enumerate() {
            for (g2, d) in valid_outputs_of(lv, *g, i == 0) {
                if insert_into_tunnel(lv, g2, d, &one, true).is_none() {
                    continue;
                }
                if flap_filter_empty(lv, g2, d) {
                    targets.plain.push((g2, d));
                } else {
                    targets.filtered.push((g2, d));
                }
            }
        }
        b.gathered(targets, config::rules().brass_tunnel_timer);
        save(&b);
        return;
    }
    let Some((item, count)) = b.stack.clone() else {
        b.progress = -1;
        save(&b);
        return;
    };
    let mut one = create_engine::belt::Item::new(&item, count, 180, false);
    one.progress = b.stack_progress.clone();
    let lists = b.targets.to_hand_out(t, b.entered_from, |p| {
        with_world(|w| w.dims[dim].brass.contains_key(&p)).unwrap_or(false)
    });
    let mut left = count;
    for outputs in lists {
        if left == 0 || outputs.is_empty() {
            continue;
        }
        let random = super::items::random_angle(lv, t) as usize;
        let dealt = tunnel::distribute(
            left,
            outputs.len(),
            b.previous_output,
            b.mode,
            random,
            |i, n, simulate| {
                let (g, d) = outputs[i];
                let mut part = one.clone();
                part.count = n;
                insert_into_tunnel(lv, g, d, &part, simulate)
            },
        );
        // A forced mode with an output refusing hands out nothing and stays on the same
        // output (`distribute` returns early).
        if let Some(l) = dealt {
            left = l;
            b.previous_output = (b.previous_output + 1) % outputs.len().max(1);
        }
    }
    let changed = left != count;
    b.stack = (left > 0).then(|| (item.clone(), left));
    if b.stack.is_none() {
        b.entered_from = None;
        b.stack_progress = None;
    }
    b.progress = -1;
    save(&b);
    if changed {
        let rest = if left == 0 {
            None
        } else {
            let mut part = one.clone();
            part.count = left;
            super::items::slot(lv, t, 0)
                .and_then(|s| super::items::with_count(&s, u32::from(left)))
                .or_else(|| super::belt::belt_stack(lv, &part))
        };
        // What was handed out is out, and the tunnel's own state says so: the slot mirrors it.
        let _ = super::items::set_slot(lv, t, 0, rest);
    }
}
