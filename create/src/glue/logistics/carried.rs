//! What logistics keeps for a block that rides a moving structure (`Subsystem::carry_out`,
//! Create's block entity NBT): the filter slot (`FilteringBehaviour`: `Filter`, `FilterAmount`,
//! `UpTo`) of a smart chute, a brass funnel, a basin, a saw or a deployer; a brass tunnel's side
//! filters (`SidedFilteringBehaviour`, by side: no `transform` turns them in Create either),
//! its selection mode and the stack it distributes; a belt's items (`BeltBlockEntity.write`'s
//! `Inventory`: the whole belt moves with any of its segments, `Contraption.moveBelt`), kept by
//! the first of its segments taken, with where its controller was from there, and landed again
//! from that (`land_belts`).

use super::{brass_from_tag, brass_to_nbt, tunnel_filters_from_nbt, tunnel_filters_to_nbt};
use crate::glue::items::filters;
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use create_engine::Block;
use create_engine::pos::checked_add;
use mod_api::{Compound, ItemStack, Tag};
use std::collections::{HashMap, HashSet};

pub(crate) const FILTER: &str = "Filter";
const AMOUNT: &str = "FilterAmount";
const SIDES: &str = "SideFilters";
const BRASS: &str = "BrassTunnel";
/// The angle a depot's held stack lies at (`HeldItem`'s `Angle`), for drawing it moving.
pub(crate) const DEPOT_ANGLE: &str = "DepotAngle";
/// A belt segment riding (so its renderer draws it: `BeltRenderer` in `renderBlockEntities`).
pub(super) const BELT_SEGMENT: &str = "BeltSegment";
/// The belt's items (`belts_to_nbt`), its controller at `pos` from the segment.
const BELT_ITEMS: &str = "BeltItems";
/// The belt as its clients draw it (`belt::encode`), its controller as an offset from the
/// segment, for drawing its items moving.
pub(super) const BELT_SHOWN: &str = "BeltShown";

pub(super) fn carry_out(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block, out: &mut Compound) {
    let dim = lv.dim;
    let host = &*lv.host;
    if block == Block::Belt {
        carry_belt(dim, pos, out);
    }
    let Some((filter, amount, sides, brass)) = with_world(|w| {
        let d = &mut w.dims[dim];
        if let Some(Some(h)) = d.depots.get(&pos) {
            out.insert(DEPOT_ANGLE.into(), Tag::Int(h.angle));
        }
        let filter = d.chute_filters.remove(&pos);
        let amount = d.filter_amounts.remove(&pos);
        let sides: Vec<_> = create_engine::kinetics::Dir::ALL
            .into_iter()
            .filter_map(|s| Some(((pos, s), d.tunnel_filters.remove(&(pos, s))?)))
            .collect();
        let brass = (block == Block::BrassTunnel)
            .then(|| d.brass.remove(&pos))
            .flatten();
        (filter, amount, sides, brass)
    }) else {
        return;
    };
    if let Some(t) = filter
        .as_ref()
        .and_then(|f| filters::filter_to_nbt(host, f))
    {
        out.insert(FILTER.into(), t);
    }
    if let Some(a) = amount {
        out.insert(
            AMOUNT.into(),
            Tag::IntArray(vec![i32::from(a.count), i32::from(a.up_to)]),
        );
    }
    if !sides.is_empty() {
        let mut c = Compound::new();
        tunnel_filters_to_nbt(host, &mut c, &sides);
        out.insert(SIDES.into(), Tag::Compound(c));
    }
    if let Some(b) = brass {
        out.insert(BRASS.into(), brass_to_nbt(&[([0; 3], b.to_saved())]));
    }
}

pub(super) fn carry_in(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block, data: &Compound) {
    let dim = lv.dim;
    let host = &*lv.host;
    let filter = data
        .get(&FILTER.into())
        .and_then(|t| filters::filter_from_nbt(host, t));
    let amount = match data.get(&AMOUNT.into()) {
        Some(Tag::IntArray(v)) if v.len() == 2 => Some(super::filter_amount(v[0], v[1] != 0)),
        _ => None,
    };
    let sides = match data.get(&SIDES.into()) {
        Some(Tag::Compound(c)) => tunnel_filters_from_nbt(host, c),
        _ => Vec::new(),
    };
    let brass = match data.get(&BRASS.into()) {
        Some(t) if block == Block::BrassTunnel => {
            brass_from_tag(t).into_iter().next().map(|(_, b)| b)
        }
        _ => None,
    };
    with_world(|w| {
        let d = &mut w.dims[dim];
        if let Some(f) = filter {
            d.chute_filters.insert(pos, f);
        }
        if let Some(a) = amount {
            d.filter_amounts.insert(pos, a);
        }
        for ((_, side), f) in sides {
            d.tunnel_filters.insert((pos, side), f);
        }
        if let Some(b) = brass {
            w.read_brass(dim, pos, b);
        }
    });
}

/// A belt segment a moving structure carried, landing (`Contraption.addBlocksToWorld`): where
/// the structure put it, and what the engine kept for it.
pub(crate) struct CarriedBelt<'a> {
    pub at: [i32; 3],
    pub engine: &'a Compound,
}

impl CarriedBelt<'_> {
    /// The belt inventories it holds (`write_formed_belt`, `write_staged_belt`), each with the
    /// cell of its controller: its `pos` offset from the segment, turned as the structure was.
    /// None for an offset that overflows: it names no cell, and its items fall at the segment.
    fn inventories(
        &self,
        turn: create_engine::contraption::Transform,
    ) -> Vec<(Option<[i32; 3]>, create_engine::belt::Inventory)> {
        let Some(Tag::List(list)) = self.engine.get(&BELT_ITEMS.into()) else {
            return Vec::new();
        };
        super::belts_from_list(list)
            .into_iter()
            .map(|(offset, items)| {
                (
                    turn.checked_vec(offset)
                        .and_then(|o| checked_add(self.at, o)),
                    items,
                )
            })
            .collect()
    }
}

/// The belt inventories of belt segments that stand as they were, an assembly having refused
/// to take them ([`return_standing_belt_items`] gave a standing controller its own back): the
/// rest, each at its controller's cell, the segment's own when its offset overflows.
fn dropped_belt_inventories(
    belts: &[CarriedBelt<'_>],
    turn: create_engine::contraption::Transform,
) -> Vec<([i32; 3], create_engine::belt::Item)> {
    belts
        .iter()
        .flat_map(|b| {
            b.inventories(turn)
                .into_iter()
                .map(move |(controller, items)| (controller.unwrap_or(b.at), items.items))
        })
        .flat_map(|(at, items)| items.into_iter().map(move |item| (at, item)))
        .collect()
}

/// [`dropped_belt_inventories`] as stacks.
pub(crate) fn dropped_belt_items(
    lv: &ServerLevel<'_>,
    belts: &[CarriedBelt<'_>],
    turn: create_engine::contraption::Transform,
) -> Vec<([i32; 3], ItemStack)> {
    dropped_belt_inventories(belts, turn)
        .into_iter()
        .filter_map(|(p, item)| Some((p, super::belt::belt_stack(lv, &item)?)))
        .collect()
}

/// One carried belt as its landing finds it: its segments from the first, each with the segment
/// the landing wrote there (none where the host refused the write).
struct Chain {
    cells: Vec<[i32; 3]>,
    segments: Vec<Option<create_engine::belt::Segment>>,
}

impl Chain {
    /// A belt `Contraption.moveBelt` took whole, every segment of which landed.
    fn whole(&self) -> bool {
        use create_engine::belt::Part::{End, Start};
        !self.segments.iter().any(Option::is_none)
            && self.cells.len() >= 2
            && self.segments[0].is_some_and(|s| s.part == Start)
            && self
                .segments
                .last()
                .is_some_and(|s| s.is_some_and(|s| s.part == End))
    }
}

/// The belt the landed segment at `at` belongs to (`Contraption.moveBelt`): back to its
/// `Part::Start` or to the first segment carried (whose own write may have been refused), then
/// forward to its `Part::End`, or to the last segment carried before another belt's `Part::Start`.
fn chain_of(
    at: [i32; 3],
    carried: &HashSet<[i32; 3]>,
    written: impl Fn([i32; 3]) -> Option<create_engine::belt::Segment>,
) -> Option<Chain> {
    use create_engine::belt::Part::{End, Start};
    let vector = written(at)?.vector();
    let mut first = at;
    while !written(first).is_some_and(|s| s.part == Start) {
        let back = checked_add(first, vector.map(|c| -c))?;
        if !carried.contains(&back) || written(back).is_some_and(|s| s.part == End) {
            break;
        }
        first = back;
    }
    let mut chain = Chain {
        cells: vec![first],
        segments: vec![written(first)],
    };
    let mut current = first;
    while !written(current).is_some_and(|s| s.part == End) {
        let next = checked_add(current, vector)?;
        // Another belt's controller leads its own.
        if !carried.contains(&next) || written(next).is_some_and(|s| s.part == Start) {
            break;
        }
        chain.cells.push(next);
        chain.segments.push(written(next));
        current = next;
    }
    Some(chain)
}

/// The belts a moving structure carried, landed (`Contraption.addBlocksToWorld`). A whole belt
/// lands as any belt does: it is left to its segments' turns, where `BeltBlockEntity.tick` runs
/// `initBelt`, whose walk ends at the belt's own END, and its controller takes its inventory. Any
/// other is settled by the landing as `initBelt` settles it at each segment's first tick
/// ([`create_engine::belt::init_belt`]) over the belt's own segments, since a turn's walk would go
/// on into whatever stands beside them: what leads from the controller forms a belt when two
/// segments or more do, with the controller's inventory; every other segment is destroyed, the
/// first of a run with its block's item; and the inventory of no formed belt drops. Returns the
/// belt items that drop, each with where.
pub(crate) fn land_belts(
    lv: &mut ServerLevel<'_>,
    belts: &[CarriedBelt<'_>],
    turn: create_engine::contraption::Transform,
    placed: impl Fn([i32; 3]) -> bool,
) -> Vec<([i32; 3], ItemStack)> {
    let carried: HashSet<[i32; 3]> = belts.iter().map(|b| b.at).collect();
    let written = |p: [i32; 3]| placed(p).then(|| super::belt::segment_at(lv, p)).flatten();
    let mut chains: Vec<Chain> = Vec::new();
    let mut seen: HashSet<[i32; 3]> = HashSet::new();
    for b in belts {
        if seen.contains(&b.at) {
            continue;
        }
        if let Some(chain) = chain_of(b.at, &carried, written) {
            seen.extend(chain.cells.iter().copied());
            chains.push(chain);
        }
    }
    let mut drops = Vec::new();
    let mut inventories: HashMap<[i32; 3], create_engine::belt::Inventory> = HashMap::new();
    for b in belts {
        for (controller, items) in b.inventories(turn) {
            match controller {
                // A belt has one inventory: the first named for its chain's first cell.
                Some(c)
                    if !chains.iter().any(|chain| chain.cells[0] == c)
                        || inventories.contains_key(&c) =>
                {
                    drops.extend(items.items.into_iter().map(|item| (c, item)))
                }
                Some(c) => {
                    inventories.insert(c, items);
                }
                None => drops.extend(items.items.into_iter().map(|item| (b.at, item))),
            }
        }
    }
    for chain in &chains {
        let items = inventories.remove(&chain.cells[0]);
        if chain.whole() {
            if let Some(items) = items {
                with_world(|w| w.read_belt_items(lv.dim, chain.cells[0], items));
            }
        } else {
            settle(lv, chain, items.unwrap_or_default(), &mut drops);
        }
    }
    drops
        .into_iter()
        .filter_map(|(p, item)| Some((p, super::belt::belt_stack(lv, &item)?)))
        .collect()
}

/// [`create_engine::belt::init_belt`] over the landed belt `chain`, for the inventory of its
/// controller: the belt that forms takes it, the rest drops at the controller's cell.
fn settle(
    lv: &mut ServerLevel<'_>,
    chain: &Chain,
    items: create_engine::belt::Inventory,
    drops: &mut Vec<([i32; 3], create_engine::belt::Item)>,
) {
    let plan = create_engine::belt::init_belt(&chain.segments);
    let mut left = Some(items);
    if plan.lead >= 2 {
        left = with_world(|w| w.land_belt(lv.dim, &chain.cells[..plan.lead], left.take().unwrap()))
            .flatten();
    }
    drops.extend(
        left.unwrap_or_default()
            .items
            .into_iter()
            .map(|item| (chain.cells[0], item)),
    );
    for (i, block_drops) in plan.destroyed {
        destroy_segment(lv, chain.cells[i], block_drops);
    }
}

/// `BeltBlock.initBelt` destroying the segment at `p` (`world.destroyBlock(p, true)`,
/// `BeltBlock.java:429`, `:444`), or `BeltBlock.onRemove` leaving a shaft or air where it
/// reached the segment beside a destroyed one (`:484-508`). Quiet as `isMoving` is (`:480`):
/// a segment standing beside the run (left by a refused write, or past the carried ones) is no
/// neighbour of this belt's.
fn destroy_segment(lv: &mut ServerLevel<'_>, p: [i32; 3], block_drops: bool) {
    let Some(seg) = super::belt::segment_at(lv, p) else {
        return;
    };
    let Some(state) = lv.block_state(p) else {
        return;
    };
    with_world(|w| w.remove_belt_quietly(lv.dim, p));
    super::belt::replace_belt(
        lv,
        create_engine::world::BeltBreak {
            pos: p,
            shaft: (!block_drops && seg.has_pulley()).then(|| seg.rotation_axis()),
        },
    );
    if block_drops {
        lv.drop_block(p, state);
    }
}

/// A staged controller that never left (its removal was refused)
/// takes its items straight back: it still stands as a belt segment, so they need no whole chain
/// (its member column may be unloaded). Its former length applies only to the controller at `pos`.
/// Items whose controller no longer stands as a belt stay in `data` for `dropped_belt_items` to drop.
pub(crate) fn return_standing_belt_items(
    world: &mut create_engine::world::CreateWorld,
    dim: usize,
    pos: [i32; 3],
    data: &mut Compound,
    staged_length: Option<i32>,
    level_state: impl Fn([i32; 3]) -> u32,
) {
    let Some(Tag::List(list)) = data.get(&BELT_ITEMS.into()) else {
        return;
    };
    let mut kept = Vec::new();
    for (offset, items) in super::belts_from_list(list) {
        match checked_add(pos, offset) {
            Some(controller) if world.table.belt_segment(level_state(controller)).is_some() => {
                let length = (offset == [0, 0, 0]).then_some(staged_length).flatten();
                world.restore_staged_belt(dim, controller, items, length);
            }
            _ => kept.push((offset, items.to_save())),
        }
    }
    if kept.is_empty() {
        data.remove(&BELT_ITEMS.into());
    } else {
        data.insert(BELT_ITEMS.into(), super::belts_to_nbt(&kept));
    }
}

/// A belt segment leaving with a moving structure: the whole belt leaves its tables the first
/// time (`take_belt`), quietly (no segment breaks into a shaft, nothing drops), its items kept by
/// this segment; each segment is marked as a belt for its drawing.
fn carry_belt(dim: usize, pos: [i32; 3], out: &mut Compound) {
    out.insert(BELT_SEGMENT.into(), Tag::Byte(1));
    let taken = with_world(|w| {
        w.remove_belt_quietly(dim, pos);
        let (controller, belt) = w.take_belt(dim, pos)?;
        for p in &belt.chain {
            w.remove_belt_quietly(dim, *p);
        }
        Some((controller, belt))
    })
    .flatten();
    let Some((controller, belt)) = taken else {
        // A controller whose chain was not whole (a member's column unloaded) still holds its items.
        if let Some(items) = with_world(|w| w.take_staged_belt_items(dim, pos)).flatten() {
            write_staged_belt(out, &items);
        }
        return;
    };
    write_formed_belt(out, pos, controller, &belt);
}

/// What a standing belt segment carries, read without changing the belt (`/create_debug carried`):
/// the same record `carry_belt` writes, while the belt keeps its tables, kinetics and
/// membership, so nothing needs putting back.
pub(crate) fn inspect_belt(dim: usize, pos: [i32; 3], out: &mut Compound) {
    out.insert(BELT_SEGMENT.into(), Tag::Byte(1));
    with_world(|w| {
        let d = &w.dims[dim];
        if let Some(&controller) = d.belt_of.get(&pos)
            && let Some(belt) = d.belts.get(&controller)
        {
            write_formed_belt(out, pos, controller, belt);
        } else if let Some(items) = w.staged_belt_items(dim, pos) {
            write_staged_belt(out, items);
        }
    });
}

/// A controller with no whole chain keeps its items, at no offset from itself.
fn write_staged_belt(out: &mut Compound, items: &create_engine::belt::Inventory) {
    out.insert(
        BELT_ITEMS.into(),
        super::belts_to_nbt(&[([0, 0, 0], items.to_save())]),
    );
}

/// A formed belt as seen from its segment at `pos`: its items, and how clients draw it.
fn write_formed_belt(
    out: &mut Compound,
    pos: [i32; 3],
    controller: [i32; 3],
    belt: &create_engine::world::Belt,
) {
    // Positions sit within the world's bounds: saturating only keeps a malformed one from
    // overflowing.
    let offset = [0, 1, 2].map(|i| controller[i].saturating_sub(pos[i]));
    out.insert(
        BELT_ITEMS.into(),
        super::belts_to_nbt(&[(offset, belt.items.to_save())]),
    );
    let shown = create_engine::belt::Contents {
        controller: offset,
        segment: belt.segment,
        length: u16::try_from(belt.chain.len()).unwrap_or(u16::MAX),
        ending: create_engine::belt::Ending::Eject,
        items: belt.items.clone(),
    };
    if let Some(bytes) = create_engine::belt::encode(&[shown]).into_iter().next() {
        out.insert(BELT_SHOWN.into(), Tag::ByteArray(bytes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::belt::{Inventory, Item, Part, Segment, Slope};
    use create_engine::contraption::Transform;
    use create_engine::kinetics::Dir;
    use create_engine::world::{CreateWorld, StateTable};

    use crate::glue::trains::test_server::{
        AIR, BELT, BELT_EAST, BELT_END, BELT_END_EAST, BELT_MIDDLE_EAST, SHAFT, TestServer,
        isolated_assembly,
    };
    use mod_api::{Identifier, prelude::BlockStatesHost, prelude::ItemsHost};

    const CONTROLLER: [i32; 3] = [0, 8, 0];

    fn iron() -> Item {
        Item::new("minecraft:iron_ingot", 3, 0, false)
    }

    fn gold() -> Item {
        Item::new("minecraft:gold_ingot", 9, 0, false)
    }

    /// What a carried belt holds in the fake level, whose only item is the diamond.
    fn diamonds() -> Item {
        Item::new("minecraft:diamond", 3, 0, false)
    }

    /// What a belt holds, as `(id, count)`s.
    fn holding(items: &[Item]) -> Vec<(String, u8)> {
        items.iter().map(|i| (i.item.clone(), i.count)).collect()
    }

    /// The engine data of a carried belt segment: its belt's inventory, its controller `offset`
    /// from the segment.
    fn carried(offset: [i32; 3]) -> Compound {
        Compound::from([(
            BELT_ITEMS.into(),
            super::super::belts_to_nbt(&[(offset, Inventory::fresh(vec![iron()]))]),
        )])
    }

    fn iron_at(drops: &[([i32; 3], Item)]) -> Vec<([i32; 3], &str, u8)> {
        drops
            .iter()
            .map(|(p, i)| (*p, i.item.as_str(), i.count))
            .collect()
    }

    fn center(p: [i32; 3]) -> [f64; 3] {
        p.map(|v| f64::from(v) + 0.5)
    }

    /// The carried amount, the saved one and the older column's go through one decoder.
    #[test]
    fn filter_amount_bounds_are_shared_by_every_path() {
        for (raw, count) in [
            (i32::MIN, 0),
            (-1, 0),
            (0, 0),
            (64, 64),
            (255, 255),
            (256, 255),
        ] {
            let a = super::super::filter_amount(raw, true);
            assert_eq!((a.count, a.up_to), (count, true));
        }
        assert_eq!(super::super::filter_amount(i32::MAX, false).count, 255);
        assert!(!super::super::filter_amount(3, false).up_to);
    }

    #[test]
    fn return_standing_belt_items_restores_staged_controller_without_dropping() {
        let controller = [14, 8, 0];
        let mut world = CreateWorld::new(StateTable::new(
            10,
            ["start", "middle", "end"].into_iter().map(|part| {
                (
                    "create:belt",
                    [("facing", "east"), ("slope", "upward"), ("part", part)].into_iter(),
                )
            }),
        ));
        world.block_loaded(0, controller, 10);
        world.block_loaded(0, [15, 9, 0], 11);
        world.block_loaded(0, [16, 10, 0], 12);
        let mut turns = world.block_entity_ticks(0, 0);
        while turns.next(&mut world).is_some() {}
        assert!(world.column_belts(0, 0, 0)[0].1.items.is_empty());
        let mut item = Item::new("minecraft:iron_ingot", 3, 0, false);
        item.position = 1.5;
        world.read_belt_items(0, controller, Inventory::fresh(vec![item]));

        // The end's column is unloaded, so the controller has no whole chain.
        world.column_unloaded(0, 1, 0);
        let staged_length = world.staged_belt_length(0, controller);
        assert_eq!(staged_length, Some(3));
        let items = world.take_staged_belt_items(0, controller).unwrap();
        let mut data = Compound::from([(
            BELT_ITEMS.into(),
            super::super::belts_to_nbt(&[([0, 0, 0], items)]),
        )]);
        let only_controller = |p: [i32; 3]| if p == controller { 10 } else { 0 };
        return_standing_belt_items(
            &mut world,
            0,
            controller,
            &mut data,
            staged_length,
            only_controller,
        );
        assert!(data.get(&BELT_ITEMS.into()).is_none());
        let belts = world.column_belts(0, 0, 0);
        assert_eq!(belts.len(), 1);
        assert_eq!(belts[0].0, controller);
        assert_eq!(belts[0].1.items.len(), 1);
        assert_eq!(belts[0].1.items[0].item, "minecraft:iron_ingot");
        assert_eq!(belts[0].1.items[0].count, 3);
        assert!(
            dropped_belt_inventories(
                &[CarriedBelt {
                    at: controller,
                    engine: &data,
                }],
                Transform::NONE
            )
            .is_empty()
        );

        world.apply_block_change(0, controller, 10, 0, false);
        let [drop] = world.dims[0].belt_drops.as_slice() else {
            panic!("the restored item should drop when the controller breaks");
        };
        assert_eq!(drop.2, 3);
        let height =
            create_engine::belt::vector_for_offset(drop.0, &drop.1, drop.2, drop.3.position)[1];
        assert_eq!(height, f64::from(controller[1]) + 0.5 + 1.0);
    }

    #[test]
    fn return_standing_belt_items_keeps_items_when_controller_is_not_a_belt() {
        let mut world = CreateWorld::new(StateTable::new(
            10,
            ["start", "end", "middle"].into_iter().map(|part| {
                (
                    "create:belt",
                    [("facing", "south"), ("slope", "horizontal"), ("part", part)].into_iter(),
                )
            }),
        ));
        let mut data = carried([0, 0, 0]);
        return_standing_belt_items(&mut world, 0, CONTROLLER, &mut data, None, |_| 0);
        assert!(data.get(&BELT_ITEMS.into()).is_some());
        assert!(world.column_belts(0, 0, 0).is_empty());
        let belts = [CarriedBelt {
            at: CONTROLLER,
            engine: &data,
        }];
        assert_eq!(
            iron_at(&dropped_belt_inventories(&belts, Transform::NONE)),
            [(CONTROLLER, "minecraft:iron_ingot", 3)]
        );
    }

    #[test]
    fn an_overflowing_offset_drops_its_items_at_the_segment() {
        // The sum with the anchor overflows.
        let at = [i32::MAX, 8, 0];
        let belts = [CarriedBelt {
            at,
            engine: &carried([1, 0, 0]),
        }];
        assert_eq!(
            iron_at(&dropped_belt_inventories(&belts, Transform::NONE)),
            [(at, "minecraft:iron_ingot", 3)]
        );
        // A turned offset that overflows: `i32::MIN` has no negation.
        let belts = [
            CarriedBelt {
                at: CONTROLLER,
                engine: &carried([i32::MIN, 0, 0]),
            },
            CarriedBelt {
                at: [1, 8, 0],
                engine: &carried([0, 0, 0]),
            },
        ];
        let turn = Transform::from_place(|[x, y, z]| [z, y, -x]);
        assert_eq!(
            iron_at(&dropped_belt_inventories(&belts, turn)),
            [
                (CONTROLLER, "minecraft:iron_ingot", 3),
                ([1, 8, 0], "minecraft:iron_ingot", 3)
            ]
        );
    }

    #[test]
    fn a_chain_runs_from_its_start_to_its_end_over_what_was_carried() {
        let seg = |part| Segment {
            facing: Dir::East,
            slope: Slope::Horizontal,
            part,
        };
        let (a, b, c, d) = ([0, 8, 0], [1, 8, 0], [2, 8, 0], [3, 8, 0]);
        // Two belts carried in line, the first one's END refused: the START's chain runs on to
        // the refused cell and stops before the second belt's START.
        let carried = HashSet::from([a, b, c, d]);
        let written = |p| match p {
            p if p == a => Some(seg(Part::Start)),
            p if p == c => Some(seg(Part::Start)),
            p if p == d => Some(seg(Part::End)),
            _ => None,
        };
        let chain = chain_of(a, &carried, written).unwrap();
        assert_eq!(chain.cells, [a, b]);
        assert!(!chain.whole());
        // From its END the second belt is found whole, its START stopping the walk back.
        let chain = chain_of(d, &carried, written).unwrap();
        assert_eq!(chain.cells, [c, d]);
        assert!(chain.whole());
        // A belt whose START was refused is found from what landed after it.
        let written = |p| match p {
            p if p == b => Some(seg(Part::Middle)),
            p if p == c => Some(seg(Part::End)),
            _ => None,
        };
        let chain = chain_of(c, &carried, written).unwrap();
        assert_eq!(chain.cells, [a, b, c]);
        assert_eq!(
            chain.segments,
            [None, Some(seg(Part::Middle)), Some(seg(Part::End))]
        );
        assert!(!chain.whole());
        // A segment the landing wrote but did not carry is no chain to walk from.
        assert!(chain_of([9, 8, 0], &carried, |_| None).is_none());
    }

    /// A server whose belt blocks drop diamonds, with each belt of `belts` (a `(position,
    /// state)` list from its START) standing as its states make it.
    fn with_segments(belts: &[&[([i32; 3], &'static str)]]) -> (TestServer, CreateWorld) {
        use crate::glue::states;

        let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
        let diamond = s
            .item_key(&Identifier::parse("minecraft:diamond").unwrap())
            .unwrap();
        for name in [BELT, BELT_END, BELT_EAST, BELT_MIDDLE_EAST, BELT_END_EAST] {
            s.block_items.push((s.state(name).block(), diamond));
        }
        for cells in belts {
            for &(pos, name) in cells.iter() {
                s.place(pos, name);
                world.block_loaded(0, pos, states::id(s.state(name)).unwrap());
            }
            let mut turns = world.block_entity_ticks(0, 0);
            while turns.next(&mut world).is_some() {}
        }
        (s, world)
    }

    /// [`with_segments`], each belt holding the items of `items` at its index.
    fn with_belts(
        belts: &[&[([i32; 3], &'static str)]],
        items: Vec<Vec<Item>>,
    ) -> (TestServer, CreateWorld) {
        let (s, mut world) = with_segments(belts);
        for (cells, items) in belts.iter().zip(items) {
            world.read_belt_items(0, cells[0].0, Inventory::fresh(items));
        }
        (s, world)
    }

    /// `belt` (`(offset, state)`) standing at `from` plus the offsets.
    fn standing_at<'a>(from: [i32; 3], belt: &[([i32; 3], &'a str)]) -> Vec<([i32; 3], &'a str)> {
        belt.iter()
            .map(|(o, name)| ([from[0] + o[0], from[1] + o[1], from[2] + o[2]], *name))
            .collect()
    }

    /// Structure `key` takes the belt `belt` (`(offset, state)`) from where it stands at `from`
    /// and lands it at `to` plus the same offsets, the host refusing the writes at `refused`.
    /// Returns what the landing wrote.
    fn land(
        s: &mut TestServer,
        key: [i32; 3],
        belt: &[([i32; 3], &'static str)],
        from: [i32; 3],
        to: [i32; 3],
        refused: &[[i32; 3]],
    ) -> HashSet<[i32; 3]> {
        use crate::glue::contraptions::{actors, num, put_back_blocks_with_flags};
        use crate::glue::server::update_all;
        use mod_api::BlockUpdateFlags;

        let carried: Vec<([i32; 3], u32)> = belt
            .iter()
            .map(|(o, name)| (*o, num(s.state(name))))
            .collect();
        actors::carry_storage(&mut s.level(), key, from, &carried);
        s.refuse.extend(refused.iter().copied());
        let place = |o: [i32; 3]| [to[0] + o[0], to[1] + o[1], to[2] + o[2]];
        let landing: Vec<([i32; 3], u32)> =
            carried.iter().map(|(o, id)| (place(*o), *id)).collect();
        let mut lv = s.level();
        let written = put_back_blocks_with_flags(
            &mut lv,
            &landing,
            update_all() | BlockUpdateFlags::MOVE_BY_PISTON,
        );
        actors::release_storage(&mut lv, key, place, |p| written.contains(&p));
        written
    }

    /// A belt as a test reads it: its controller, its chain and what is on it.
    type Shown = ([i32; 3], Vec<[i32; 3]>, Vec<(String, u8)>);

    /// The belts `cells` belong to once the level's block entities have had their turns: each
    /// controller with its chain and what is on it.
    fn belts_after_a_tick(world: &mut CreateWorld, cells: &[[i32; 3]]) -> Vec<Shown> {
        let mut turns = world.block_entity_ticks(0, 0);
        while turns.next(world).is_some() {}
        let mut controllers: Vec<_> = cells
            .iter()
            .filter_map(|p| world.dims[0].belt_of.get(p).copied())
            .collect();
        controllers.sort();
        controllers.dedup();
        controllers
            .into_iter()
            .map(|c| {
                let belt = &world.dims[0].belts[&c];
                (c, belt.chain.clone(), holding(&belt.items.items))
            })
            .collect()
    }

    /// The counts dropped at the middle of each of `cells`, each cell's own sorted.
    fn dropped_counts(s: &TestServer, cells: &[[i32; 3]]) -> Vec<Vec<u32>> {
        cells
            .iter()
            .map(|p| {
                let mut counts: Vec<_> = s
                    .dropped
                    .iter()
                    .filter(|(at, _)| *at == center(*p))
                    .map(|(_, n)| *n)
                    .collect();
                counts.sort_unstable();
                counts
            })
            .collect()
    }

    /// The states at `cells`, as text.
    fn names(s: &TestServer, cells: &[[i32; 3]]) -> Vec<String> {
        cells
            .iter()
            .map(|p| s.block_state_string(s.blocks[p]).unwrap())
            .collect()
    }

    /// #637: an east `START` lands at x = 0 and the write at x = 1 is refused, where a
    /// standing belt's `START` and `END` are, with items.
    #[test]
    fn a_refused_segment_cuts_the_landed_belt_and_the_belt_beside_it_keeps_its_items() {
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::logistics::carried::tests::a_refused_segment_cuts_the_landed_belt_and_the_belt_beside_it_keeps_its_items",
            || {
                let (landed, refused, beyond, mine) =
                    ([0, 64, 0], [1, 64, 0], [2, 64, 0], [10, 64, 0]);
                let carried = [([0, 0, 0], BELT_EAST), ([1, 0, 0], BELT_END_EAST)];
                let standing = [(refused, BELT_EAST), (beyond, BELT_END_EAST)];
                let (mut s, world) = with_belts(
                    &[&standing, &standing_at(mine, &carried)],
                    vec![vec![gold()], vec![diamonds()]],
                );
                with_test_world(world, || {
                    let written = land(&mut s, [20, 64, 20], &carried, mine, landed, &[refused]);
                    assert_eq!(written, HashSet::from([landed]));
                    // The START the cut left is destroyed with its block and the belt's items;
                    // the refused END's block dropped where it was refused.
                    assert_eq!(names(&s, &[landed, refused]), [AIR, BELT_EAST]);
                    assert!(s.destroyed.is_empty());
                    assert_eq!(
                        dropped_counts(&s, &[landed, refused]),
                        [vec![1, 3], vec![1]]
                    );
                    // The standing belt keeps its chain and its items.
                    let belts =
                        with_world(|w| belts_after_a_tick(w, &[landed, refused, beyond])).unwrap();
                    assert_eq!(
                        belts,
                        [(refused, vec![refused, beyond], holding(&[gold()]))]
                    );
                });
            },
        );
    }

    /// A belt whose every segment landed forms at its segments' turns as before, its walk
    /// ending at its own END.
    #[test]
    fn a_whole_belt_lands_beside_a_standing_one_without_joining_it() {
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::logistics::carried::tests::a_whole_belt_lands_beside_a_standing_one_without_joining_it",
            || {
                let (a, b, mine) = ([0, 64, 0], [1, 64, 0], [10, 64, 0]);
                let (c, d) = ([2, 64, 0], [3, 64, 0]);
                let carried = [([0, 0, 0], BELT_EAST), ([1, 0, 0], BELT_END_EAST)];
                let standing = [(c, BELT_EAST), (d, BELT_END_EAST)];
                let (mut s, world) = with_belts(
                    &[&standing, &standing_at(mine, &carried)],
                    vec![vec![gold()], vec![diamonds()]],
                );
                with_test_world(world, || {
                    let written = land(&mut s, [20, 64, 20], &carried, mine, a, &[]);
                    assert_eq!(written, HashSet::from([a, b]));
                    assert!(s.dropped.is_empty());
                    let belts = with_world(|w| belts_after_a_tick(w, &[a, b, c, d])).unwrap();
                    assert_eq!(
                        belts,
                        [
                            (a, vec![a, b], holding(&[diamonds()])),
                            (c, vec![c, d], holding(&[gold()]))
                        ]
                    );
                });
            },
        );
    }

    /// With its END refused, what leads from the controller forms a belt of its own, keeping the
    /// inventory.
    #[test]
    fn a_cut_belt_forms_what_leads_from_its_controller() {
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::logistics::carried::tests::a_cut_belt_forms_what_leads_from_its_controller",
            || {
                let (a, b, mine) = ([0, 64, 0], [1, 64, 0], [10, 64, 0]);
                let (c, d) = ([2, 64, 0], [3, 64, 0]);
                let carried = [
                    ([0, 0, 0], BELT_EAST),
                    ([1, 0, 0], BELT_MIDDLE_EAST),
                    ([2, 0, 0], BELT_END_EAST),
                ];
                let standing = [(c, BELT_EAST), (d, BELT_END_EAST)];
                let (mut s, world) = with_belts(
                    &[&standing, &standing_at(mine, &carried)],
                    vec![vec![gold()], vec![diamonds()]],
                );
                with_test_world(world, || {
                    let written = land(&mut s, [20, 64, 20], &carried, mine, a, &[c]);
                    assert_eq!(written, HashSet::from([a, b]));
                    assert_eq!(
                        names(&s, &[a, b, c]),
                        [BELT_EAST, BELT_MIDDLE_EAST, BELT_EAST]
                    );
                    assert_eq!(dropped_counts(&s, &[a, b, c]), [vec![], vec![], vec![1]]);
                    let belts = with_world(|w| belts_after_a_tick(w, &[a, b, c, d])).unwrap();
                    assert_eq!(
                        belts,
                        [
                            (a, vec![a, b], holding(&[diamonds()])),
                            (c, vec![c, d], holding(&[gold()]))
                        ]
                    );
                });
            },
        );
    }

    /// With its controller refused, the belt is none: the segment that landed is destroyed with
    /// its block, and the inventory drops where the controller would be.
    #[test]
    fn a_belt_whose_controller_was_refused_is_destroyed_and_its_items_drop() {
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::logistics::carried::tests::a_belt_whose_controller_was_refused_is_destroyed_and_its_items_drop",
            || {
                let (a, b, mine) = ([0, 64, 0], [1, 64, 0], [10, 64, 0]);
                let carried = [([0, 0, 0], BELT_EAST), ([1, 0, 0], BELT_END_EAST)];
                // A south-facing belt starts where the east belt's START would land.
                let standing = [(a, BELT), ([0, 64, 1], BELT_END)];
                let (mut s, world) = with_belts(
                    &[&standing, &standing_at(mine, &carried)],
                    vec![vec![gold()], vec![diamonds()]],
                );
                with_test_world(world, || {
                    let written = land(&mut s, [20, 64, 20], &carried, mine, a, &[a]);
                    assert_eq!(written, HashSet::from([b]));
                    assert_eq!(names(&s, &[a, b]), [BELT, AIR]);
                    assert_eq!(dropped_counts(&s, &[a, b]), [vec![1, 3], vec![1]]);
                    let belts = with_world(|w| belts_after_a_tick(w, &[a, b, [0, 64, 1]])).unwrap();
                    assert_eq!(belts, [(a, vec![a, [0, 64, 1]], holding(&[gold()]))]);
                });
            },
        );
    }

    /// #640: a lone START lands where nothing stands beside it: `initBelt` destroys it at its
    /// first tick with its block's item, and its inventory drops.
    #[test]
    fn a_lone_carried_segment_is_destroyed_with_its_block_and_its_inventory() {
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::logistics::carried::tests::a_lone_carried_segment_is_destroyed_with_its_block_and_its_inventory",
            || {
                let (to, mine) = ([0, 64, 0], [10, 64, 0]);
                let carried = [([0, 0, 0], BELT_EAST)];
                // A START with no END keeps its inventory staged.
                let (mut s, world) =
                    with_belts(&[&standing_at(mine, &carried)], vec![vec![diamonds()]]);
                with_test_world(world, || {
                    let written = land(&mut s, [20, 64, 20], &carried, mine, to, &[]);
                    assert_eq!(written, HashSet::from([to]));
                    assert_eq!(names(&s, &[to]), [AIR]);
                    assert!(s.destroyed.is_empty());
                    assert_eq!(dropped_counts(&s, &[to]), [vec![1, 3]]);
                    assert!(
                        with_world(|w| belts_after_a_tick(w, &[to]))
                            .unwrap()
                            .is_empty()
                    );
                });
            },
        );
    }

    /// A lone segment that never was a belt holds no inventory to give up: it is destroyed all
    /// the same, with its block's item.
    #[test]
    fn a_lone_segment_holding_no_inventory_is_destroyed_with_its_block() {
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::logistics::carried::tests::a_lone_segment_holding_no_inventory_is_destroyed_with_its_block",
            || {
                let (to, mine) = ([0, 64, 0], [10, 64, 0]);
                let carried = [([0, 0, 0], BELT_END_EAST)];
                let (mut s, world) = with_segments(&[&standing_at(mine, &carried)]);
                with_test_world(world, || {
                    let written = land(&mut s, [20, 64, 20], &carried, mine, to, &[]);
                    assert_eq!(written, HashSet::from([to]));
                    assert_eq!(names(&s, &[to]), [AIR]);
                    assert!(s.destroyed.is_empty());
                    assert_eq!(dropped_counts(&s, &[to]), [vec![1]]);
                    assert!(
                        with_world(|w| belts_after_a_tick(w, &[to]))
                            .unwrap()
                            .is_empty()
                    );
                });
            },
        );
    }

    /// Segments whose START is not among them lead no belt: `initBelt` destroys the first with
    /// its block's item, and `onRemove` leaves a shaft where the END's pulley stood.
    #[test]
    fn carried_segments_without_a_start_are_destroyed() {
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::logistics::carried::tests::carried_segments_without_a_start_are_destroyed",
            || {
                let (a, b, mine) = ([0, 64, 0], [1, 64, 0], [10, 64, 0]);
                let carried = [([0, 0, 0], BELT_MIDDLE_EAST), ([1, 0, 0], BELT_END_EAST)];
                let (mut s, world) = with_segments(&[&standing_at(mine, &carried)]);
                with_test_world(world, || {
                    let written = land(&mut s, [20, 64, 20], &carried, mine, a, &[]);
                    assert_eq!(written, HashSet::from([a, b]));
                    assert_eq!(names(&s, &[a, b]), [AIR, SHAFT]);
                    assert!(s.destroyed.is_empty());
                    assert_eq!(dropped_counts(&s, &[a, b]), [vec![1], vec![]]);
                    assert!(
                        with_world(|w| belts_after_a_tick(w, &[a, b]))
                            .unwrap()
                            .is_empty()
                    );
                });
            },
        );
    }
}
