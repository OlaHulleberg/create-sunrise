//! After a level's tick: blocks of ours that changed, the large water wheels' frames, timers that
//! ran out, girders and bells to look at, then what clients draw. Nothing runs with nothing to
//! do.

use super::super::persist;
use super::super::server::{ServerLevel, update_all};
use super::super::states;
use super::super::world::with_world;
use super::{
    DECOR, Timer, add, block_of, bracketed, brackets, clicks, flag, girders, placard, stack_of,
    with,
};
use crate::glue::names::Named as _;
use crate::platform::{Compound, HostBlockStates, ItemStack, Tag};
use create_engine::Block;
use create_engine::decor::{self, Bracket};
use create_engine::filter::Filter;
use create_engine::kinetics::Dir;

/// The blocks placed, changed and removed since.
pub(in crate::glue) fn settle(lv: &mut ServerLevel<'_>) -> bool {
    let changes = with(lv.dim, |d| std::mem::take(&mut d.changes));
    let any = !changes.is_empty();
    for (pos, old, new, held) in changes {
        changed(lv, pos, old, new, held);
    }
    any
}

pub(super) fn tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    settle(lv);
    columns_came(lv);
    large_wheels(lv);
    let now = lv.game_time();
    let due: Vec<([i32; 3], Timer)> = DECOR.with_borrow_mut(|d| {
        let Some(d) = d.get_mut(&dim) else {
            return Vec::new();
        };
        if d.timers.is_empty() {
            return Vec::new();
        }
        let due = d
            .timers
            .iter()
            .filter(|t| t.1 <= now)
            .map(|t| (t.0, t.2))
            .collect();
        d.timers.retain(|t| t.1 > now);
        due
    });
    for (pos, timer) in due {
        let want = match timer {
            Timer::Placard => Block::Placard,
            Timer::Bell => Block::DeskBell,
            Timer::Hatch => Block::ItemHatch,
        };
        if block_of(lv.block(pos)).map(|(b, _)| b) != Some(want) {
            continue;
        }
        if timer == Timer::Hatch {
            lv.set_property(pos, "open", "false", update_all());
        } else {
            clicks::power(lv, pos, false);
        }
    }
    let (mut girders_due, bells) = with(dim, |d| {
        (
            std::mem::take(&mut d.girder_checks),
            std::mem::take(&mut d.bell_checks),
        )
    });
    girders_due.sort_unstable();
    girders_due.dedup();
    for pos in girders_due {
        girders::reshape(lv, pos);
    }
    for pos in bells {
        haunt_bell(lv, pos);
    }
    let mut scaffolds = with(dim, |d| std::mem::take(&mut d.scaffold_checks));
    scaffolds.sort_unstable();
    scaffolds.dedup();
    for pos in scaffolds {
        super::scaffolding::check(lv, pos);
    }
    let mut ladders = with(dim, |d| std::mem::take(&mut d.ladder_checks));
    ladders.sort_unstable();
    ladders.dedup();
    for pos in ladders {
        super::ladders::check(lv, pos);
    }
    let mut cloths = with(dim, |d| std::mem::take(&mut d.cloth_checks));
    cloths.sort_unstable();
    cloths.dedup();
    for pos in cloths {
        super::cloth::check(lv, pos);
    }
    let mut shown = with(dim, |d| std::mem::take(&mut d.shown));
    shown.sort_unstable();
    shown.dedup();
    for pos in shown {
        show(lv, pos);
    }
}

/// What the block entity at `pos` shows of ours: a shaft's, cog's or pipe's bracket, a placard's
/// item, a hatch's filter. Its clients see it with the block entity's data.
fn show(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some((block, _)) = block_of(lv.block(pos)) else {
        return;
    };
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    if bracketed(block) {
        if states::any_alias() && !super::super::kinetics::alias_entity_kept(lv, pos, Some(entity))
        {
            return;
        }
        let b = with(lv.dim, |d| d.brackets.get(&pos).copied());
        let text = brackets::shown_text(b);
        let data = Compound::from([(super::BRACKET.into(), Tag::String(text.as_str().into()))]);
        let _ = entity.merge_data(&mut *lv.host, data);
        return;
    }
    // A stack is written whole: a merge would keep the components of the stack it replaces.
    let (key, nbt) = if block == Block::ItemHatch {
        let filter = with(lv.dim, |d| d.hatch_filters.get(&pos).cloned());
        let nbt = filter
            .and_then(|f| crate::glue::items::filters::filter_stack(&*lv.host, &f))
            .and_then(|s| s.to_nbt(&*lv.host))
            .unwrap_or_default();
        (super::hatch::FILTER, nbt)
    } else if block == Block::Placard {
        let item = with(lv.dim, |d| d.placards.get(&pos).cloned());
        let nbt = item.and_then(|s| s.to_nbt(&*lv.host)).unwrap_or_default();
        (placard::ITEM, nbt)
    } else {
        return;
    };
    let mut data = entity.data(&*lv.host).unwrap_or_default();
    if data.get(&key.into()) == Some(&Tag::Compound(nbt.clone())) {
        return;
    }
    data.insert(key.into(), Tag::Compound(nbt));
    let _ = entity.replace_data(&mut *lv.host, data);
}

/// Whether two states are the same block with the same Create properties but `waterlogged`
/// (an alias's own extra properties, such as oxidation, may change without dropping a bracket).
fn only_water(lv: &ServerLevel<'_>, old: u32, new: u32) -> bool {
    let (Some(a), Some(b)) = (states::state(old), states::state(new)) else {
        return false;
    };
    if a.block() != b.block() {
        return false;
    }
    let (a, b) = if states::any_alias() {
        (
            states::as_create(a).unwrap_or(a),
            states::as_create(b).unwrap_or(b),
        )
    } else {
        (a, b)
    };
    let (ta, tb) = (
        super::state_text(&*lv.host, a),
        super::state_text(&*lv.host, b),
    );
    let (_, pa) = states::split(&ta);
    let (_, pb) = states::split(&tb);
    pa.iter()
        .all(|(k, v)| *k == "waterlogged" || pb.iter().any(|(k2, v2)| k2 == k && v2 == v))
}

/// What the block entity of a block gone held.
#[derive(Default)]
pub(super) struct Held {
    bracket: Option<Bracket>,
    /// A placard's item.
    stack: Option<ItemStack>,
    /// A clipboard, which its block's drops have (`glue::drops`).
    pub(super) clipboard: Option<ItemStack>,
    /// A hatch's or a creative crate's.
    filter: Option<Filter>,
}

/// Takes what the block entity of the `was` at `pos` holds.
pub(super) fn take(dim: usize, pos: [i32; 3], was: Block) -> Held {
    let mut held = Held::default();
    with(dim, |d| match was {
        Block::Placard => {
            held.stack = d.placards.remove(&pos);
            d.timers.retain(|t| t.0 != pos);
        }
        Block::Clipboard => held.clipboard = d.clipboards.remove(&pos),
        Block::CreativeCrate => held.filter = d.supplies.remove(&pos),
        Block::ItemHatch => held.filter = d.hatch_filters.remove(&pos),
        b if bracketed(b) => {
            held.bracket = d.brackets.remove(&pos);
            if held.bracket.is_some() {
                d.shown.push(pos);
            }
        }
        _ => {}
    });
    if held.bracket.is_some() {
        girders::around(dim, pos);
    }
    if held.bracket.is_some()
        || held.stack.is_some()
        || held.clipboard.is_some()
        || held.filter.is_some()
    {
        persist::mark_pos_unsaved(dim, pos);
    }
    held
}

/// `PlacardBlock.onRemove`, `BracketedBlockEntityBehaviour.removeBracket` and
/// `FilteringBehaviour.destroy` (a filter item drops).
pub(super) fn drop_held(lv: &mut ServerLevel<'_>, pos: [i32; 3], held: Held) {
    if let Some(b) = held.bracket {
        brackets::removed_effect(lv, pos, b);
        // `new ItemStack(bracket.getBlock())`: another mod's bracket drops as its own item.
        if let Some(stack) =
            super::brackets::bracket_id(b.block).and_then(|id| stack_of(&*lv.host, &id, 1))
        {
            lv.drop_at(pos, stack);
        }
    }
    if let Some(stack) = held.stack {
        lv.drop_at(pos, stack);
    }
    if let Some(f) = held.filter.filter(Filter::is_filter_item)
        && let Some(stack) = crate::glue::items::filters::filter_stack(&*lv.host, &f)
    {
        lv.drop_at(pos, stack);
    }
}

/// A block of ours placed, changed or removed, which `held` this.
pub(super) fn changed(lv: &mut ServerLevel<'_>, pos: [i32; 3], old: u32, new: u32, held: Held) {
    let dim = lv.dim;
    let (was, is) = (block_of(old).map(|x| x.0), block_of(new).map(|x| x.0));
    drop_held(lv, pos, held);
    if was == is {
        // `AbstractSimpleShaftBlock.onRemove`: any other state but a waterlogging change drops its
        // bracket.
        if let Some(b) = was.filter(|b| bracketed(*b))
            && !only_water(lv, old, new)
        {
            let held = take(dim, pos, b);
            drop_held(lv, pos, held);
        }
        return;
    }
    // A girder joins what is beside it when it is placed by other means than an item.
    if matches!(
        is,
        Some(Block::MetalGirder | Block::MetalGirderEncasedShaft)
    ) {
        with(dim, |d| d.girder_checks.push(pos));
    }
    if let Some(is) = is {
        run_out(lv, pos, is);
    }
}

/// The pulses that were on as the columns loaded since the last tick were saved.
fn columns_came(lv: &mut ServerLevel<'_>) {
    for chunk in with(lv.dim, |d| std::mem::take(&mut d.pulse_chunks)) {
        for (pos, block) in lv.standing(chunk, &[Block::Placard, Block::DeskBell, Block::ItemHatch])
        {
            run_out(lv, pos, block);
        }
    }
}

/// A placard or desk bell that comes in powered, or a hatch open (its chunk was saved so, or a
/// structure landed with it), ends its pulse here from the start: Create saves what is left of it
/// (`PoweredTicks`, `Timer`, the hatch's scheduled tick).
fn run_out(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block) {
    let (timer, ticks) = match block {
        Block::Placard => (Timer::Placard, i64::from(decor::PLACARD_PULSE)),
        Block::DeskBell => (Timer::Bell, i64::from(decor::DESK_BELL_TICKS)),
        Block::ItemHatch => (Timer::Hatch, decor::HATCH_OPEN_TICKS),
        _ => return,
    };
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let key = if timer == Timer::Hatch {
        "open"
    } else {
        "powered"
    };
    if super::prop(&*lv.host, state, key).as_deref() != Some("true") {
        return;
    }
    let due = lv.game_time() + ticks;
    with(lv.dim, |d| {
        if !d.timers.iter().any(|t| t.0 == pos) {
            d.timers.push((pos, due, timer));
        }
    });
}

/// `PeculiarBellBlock.tryConvert`: soul fire or a soul campfire below haunts it, with
/// `AllSoundEvents.HAUNTED_BELL_CONVERT`.
fn haunt_bell(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    if block_of(lv.block(pos)).map(|(b, _)| b) != Some(Block::PeculiarBell) {
        return;
    }
    let below = lv
        .block_state([pos[0], pos[1] - 1, pos[2]])
        .map(|s| s.block().name(&*lv.host))
        .unwrap_or_default();
    if !decor::haunts(&below) {
        return;
    }
    let text = super::state_text(&*lv.host, state);
    let (_, props) = states::split(&text);
    let Some(haunted) = super::state_with(&*lv.host, Block::HauntedBell, &props) else {
        return;
    };
    lv.put(pos, haunted);
    lv.block_sound("create:haunted_bell_convert", pos, 1.0, 1.0);
    super::souls::placed(lv.dim, pos);
    if let Some(flame) = super::effects::soul_fire_flame() {
        lv.throw(&flame, |r| {
            create_engine::machine_fx::bell_conversion(pos, r)
        });
    }
}

/// Large water wheels: a placed one (`onPlace`'s tick) builds its frame of structure blocks,
/// breaking without drops when one can't go, and looks at its flow; a broken frame block breaks
/// its wheel with drops (`WaterWheelStructuralBlock.onRemove`), a frame cell that no longer holds
/// its wheel goes on its own tick (`updateShape` schedules it, `tick` takes it away).
/// `extension` follows a wheel on its negative side (`LargeWaterWheelBlock.updateShape`).
fn large_wheels(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let Some((checks, gone, ticks)) = with_world(|w| {
        let checks = std::mem::take(&mut w.dims[dim].large_wheel_checks);
        let gone = w.take_broken_wheels(dim);
        let ticks = w.take_frame_ticks(dim);
        (!checks.is_empty() || !gone.is_empty() || !ticks.is_empty())
            .then_some((checks, gone, ticks))
    })
    .flatten() else {
        return;
    };
    let air = lv.host.block_state_id("minecraft:air");
    for master in gone {
        // `WaterWheelStructuralBlock.onRemove`: `level.destroyBlock(master, true)`.
        lv.destroy_block(master, true);
    }
    // `WaterWheelStructuralBlock.tick`: a cell whose frame no longer holds it goes, which tells
    // the cells beside it to look at theirs in turn (the engine keeps the ones a frame holds
    // again).
    for pos in ticks {
        if let Some(air) = air {
            lv.put(pos, air);
        }
    }
    for pos in checks {
        let Some((Block::LargeWaterWheel, info)) = block_of(lv.block(pos)) else {
            continue;
        };
        let Some(axis) = info.axis else { continue };
        let mut broke = false;
        for (o, f) in create_engine::waterwheel::structure(axis) {
            let p = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
            let Some(want) = super::state_with(
                &*lv.host,
                Block::WaterWheelStructure,
                &[("facing", super::super::kinetics::dir_name(f))],
            ) else {
                continue;
            };
            let Some(here) = lv.block_state(p) else {
                continue;
            };
            if here == want {
                continue;
            }
            if lv.host.block_states().replaceable(here) != Some(true) {
                // `level.destroyBlock(pos, false)`.
                lv.destroy_block(pos, false);
                broke = true;
                break;
            }
            lv.put(p, want);
        }
        if broke {
            continue;
        }
        // `updateShape` toward its negative side: an extension of the wheel there.
        let behind = add(pos, Dir::from_axis(axis, false));
        let extension =
            block_of(lv.block(behind)).is_some_and(|(b, _)| b == Block::LargeWaterWheel);
        lv.set_property(pos, "extension", flag(extension), update_all());
        // `withBlockEntityDo(pLevel, pPos, WaterWheelBlockEntity::determineAndApplyFlowScore)`.
        super::super::sources::waterwheels::determine_flow(lv, pos, axis, true);
    }
}

#[cfg(test)]
mod tests {
    use super::super::Decor;
    use super::only_water;
    use crate::glue::states::{self, add_alias};
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use create_engine::Block;

    fn register_copper_shaft(r: &mut dyn crate::platform::Registrar) {
        assert_eq!(add_alias(r, "mymod:copper_shaft", Block::Shaft), Ok(()));
    }

    const AT: [i32; 3] = [0, 64, 0];

    /// A structure taken up while a placard, desk bell or hatch was on lands with it on.
    #[test]
    fn a_pulse_cut_short_by_a_move_ends_where_it_lands() {
        isolated_assembly(
            "glue::decor::tick::tests::a_pulse_cut_short_by_a_move_ends_where_it_lands",
            || {
                const BLOCKS: [(&str, &str, i64); 3] = [
                    (
                        "create:placard[face=wall,facing=north,powered=true,waterlogged=false]",
                        "create:placard[face=wall,facing=north,powered=false,waterlogged=false]",
                        19,
                    ),
                    (
                        "create:desk_bell[facing=up,powered=true,waterlogged=false]",
                        "create:desk_bell[facing=up,powered=false,waterlogged=false]",
                        20,
                    ),
                    (
                        "create:item_hatch[facing=north,open=true,waterlogged=false]",
                        "create:item_hatch[facing=north,open=false,waterlogged=false]",
                        10,
                    ),
                ];
                let extra: Vec<_> = (BLOCKS.iter())
                    .flat_map(|(on, off, _)| [(*on, 0), (*off, 1)])
                    .collect();
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
                with_test_world(world, || {
                    for (on, off, ticks) in BLOCKS {
                        s.place(AT, on);
                        let id = states::id(s.state(on)).unwrap();
                        Decor.block_changed(0, AT, 0, id, crate::glue::server::update_all());
                        let start = s.game_time;
                        Decor.level_tick(&mut s.level());
                        for passed in 1..=ticks {
                            s.game_time = start + passed;
                            let now = s.level().block_state(AT);
                            assert_eq!(now, Some(s.state(on)), "{on} {passed}");
                            Decor.level_tick(&mut s.level());
                        }
                        assert_eq!(s.level().block_state(AT), Some(s.state(off)), "{on}");
                        s.place(AT, crate::glue::trains::test_server::AIR);
                    }
                });
            },
        );
    }

    #[test]
    fn only_water_keeps_brackets_when_an_alias_extra_property_changes() {
        isolated_assembly(
            "glue::decor::tick::tests::only_water_keeps_brackets_when_an_alias_extra_property_changes",
            || {
                let extra = [
                    ("create:shaft[axis=x,waterlogged=true]", 1),
                    ("create:shaft[axis=y,waterlogged=false]", 2),
                    ("create:shaft[axis=y,waterlogged=true]", 3),
                    (
                        "mymod:copper_shaft[axis=x,oxidation=bare,waterlogged=false]",
                        0,
                    ),
                    (
                        "mymod:copper_shaft[axis=x,oxidation=bare,waterlogged=true]",
                        1,
                    ),
                    (
                        "mymod:copper_shaft[axis=x,oxidation=weathered,waterlogged=false]",
                        2,
                    ),
                    (
                        "mymod:copper_shaft[axis=x,oxidation=weathered,waterlogged=true]",
                        3,
                    ),
                    (
                        "mymod:copper_shaft[axis=y,oxidation=bare,waterlogged=false]",
                        4,
                    ),
                    (
                        "mymod:copper_shaft[axis=y,oxidation=bare,waterlogged=true]",
                        5,
                    ),
                    (
                        "mymod:copper_shaft[axis=y,oxidation=weathered,waterlogged=false]",
                        6,
                    ),
                    (
                        "mymod:copper_shaft[axis=y,oxidation=weathered,waterlogged=true]",
                        7,
                    ),
                ];
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &extra, register_copper_shaft);
                with_test_world(world, || {
                    let id = |name| states::id(s.state(name)).unwrap();
                    let bare_x = id("mymod:copper_shaft[axis=x,oxidation=bare,waterlogged=false]");
                    let weathered_x =
                        id("mymod:copper_shaft[axis=x,oxidation=weathered,waterlogged=false]");
                    let weathered_x_wet =
                        id("mymod:copper_shaft[axis=x,oxidation=weathered,waterlogged=true]");
                    let bare_y = id("mymod:copper_shaft[axis=y,oxidation=bare,waterlogged=false]");
                    let create_x = id(crate::glue::trains::test_server::SHAFT_X);
                    let lv = s.level();
                    assert!(only_water(&lv, bare_x, weathered_x));
                    assert!(only_water(&lv, bare_x, weathered_x_wet));
                    assert!(!only_water(&lv, bare_x, bare_y));
                    assert!(!only_water(&lv, bare_x, create_x));
                });
            },
        );
    }
}
