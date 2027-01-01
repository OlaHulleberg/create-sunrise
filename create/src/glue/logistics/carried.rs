//! What logistics keeps for a block that rides a moving structure (`Subsystem::carry_out`,
//! Create's block entity NBT): the filter slot (`FilteringBehaviour`: `Filter`, `FilterAmount`,
//! `UpTo`) of a smart chute, a brass funnel, a basin, a saw, a deployer or a track observer; a brass tunnel's side
//! filters (`SidedFilteringBehaviour`, by side: no `transform` turns them in Create either),
//! its selection mode and the stack it distributes; a belt's items (`BeltBlockEntity.write`'s
//! `Inventory`: the whole belt moves with any of its segments, `Contraption.moveBelt`), kept by
//! the first of its segments taken, with where its controller was from there, and landed again
//! from that (`land_belts`).

use super::{brass_from_tag, brass_to_nbt, tunnel_filters_from_nbt, tunnel_filters_to_nbt};
use crate::glue::items::filters;
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{Compound, Host, ItemStack, Tag};
use create_engine::Block;
use create_engine::pos::checked_add;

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

/// Whether a riding brass tunnel is connected on its left and its right, as a client is told it.
pub(in crate::glue) fn brass_sides_shown(carried: &Compound) -> Option<[bool; 2]> {
    let saved = brass_from_tag(carried.get(&BRASS.into())?);
    let (_, b) = saved.into_iter().next()?;
    Some([b.connected_left, b.connected_right])
}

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
        let filter = match block {
            Block::TrackObserver => d.observer_filters.remove(&pos),
            _ => d.chute_filters.remove(&pos),
        };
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
    put_amount(amount, out);
    put_sides(host, &sides, out);
    if let Some(b) = brass {
        out.insert(BRASS.into(), brass_to_nbt(&[([0; 3], b.to_saved())]));
    }
}

fn put_amount(amount: Option<create_engine::board::FilterAmount>, out: &mut Compound) {
    if let Some(a) = amount {
        let set = vec![i32::from(a.count), i32::from(a.up_to)];
        out.insert(AMOUNT.into(), Tag::IntArray(set));
    }
}

type Sides = [(
    ([i32; 3], create_engine::kinetics::Dir),
    create_engine::filter::Filter,
)];

fn put_sides(host: &dyn Host, sides: &Sides, out: &mut Compound) {
    if !sides.is_empty() {
        let mut c = Compound::new();
        tunnel_filters_to_nbt(host, &mut c, sides);
        out.insert(SIDES.into(), Tag::Compound(c));
    }
}

/// [`carry_out`] of a block with the saved fields `own`. A belt's items are those of a controller
/// whose chain is yet to form.
pub(super) fn carry_saved(host: &dyn Host, block: Block, own: &Compound, out: &mut Compound) {
    if super::filter_slot(block) || block == Block::TrackObserver {
        let (filter, amount) = super::saved_filter_slot(host, own);
        let filter = filter.and_then(|f| filters::filter_to_nbt(host, &f));
        out.extend(filter.map(|f| (FILTER.into(), f)));
        put_amount(amount, out);
    }
    match block {
        Block::Belt => {
            out.insert(BELT_SEGMENT.into(), Tag::Byte(1));
            if let Some(items) = super::saved_belt(own) {
                write_staged_belt(out, &items);
            }
        }
        Block::BrassTunnel => {
            let sides = super::saved_sides(host, own).into_iter();
            let sides: Vec<_> = sides.map(|(s, f)| (([0; 3], s), f)).collect();
            put_sides(host, &sides, out);
            if let Some(b) = super::saved_brass(own) {
                out.insert(BRASS.into(), brass_to_nbt(&[([0; 3], b)]));
            }
        }
        _ => {
            if let Some(Tag::Compound(depot)) = own.get(&"DepotState".into())
                && let Some(h) = super::depot::saved_from_nbt(depot).held
            {
                out.insert(DEPOT_ANGLE.into(), Tag::Int(h.angle));
            }
        }
    }
}

/// The amount setting carried in `data` ([`carry_out`]).
pub(crate) fn amount(data: &Compound) -> Option<create_engine::board::FilterAmount> {
    match data.get(&AMOUNT.into()) {
        Some(Tag::IntArray(v)) if v.len() == 2 => Some(super::filter_amount(v[0], v[1] != 0)),
        _ => None,
    }
}

pub(super) fn carry_in(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block, data: &Compound) {
    let dim = lv.dim;
    let host = &*lv.host;
    let filter = data
        .get(&FILTER.into())
        .and_then(|t| filters::filter_from_nbt(host, t));
    let amount = amount(data);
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
            if block == Block::TrackObserver {
                d.observer_filters.insert(pos, f);
                let at = create_engine::network::Place { dim, pos };
                w.railway.set_observer_filtered(at, true);
            } else {
                d.chute_filters.insert(pos, f);
            }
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

/// The filter items a block that could not go back leaves, a brass tunnel's from each side, as a
/// broken one does (`FilteringBehaviour.destroy`); Create loses them there. What a tunnel was
/// distributing drops with its block entity's slots.
pub(super) fn carry_drops(lv: &ServerLevel<'_>, data: &Compound) -> Vec<ItemStack> {
    let host = &*lv.host;
    let slot = data
        .get(&FILTER.into())
        .and_then(|t| filters::filter_from_nbt(host, t));
    let sides = match data.get(&SIDES.into()) {
        Some(Tag::Compound(c)) => tunnel_filters_from_nbt(host, c),
        _ => Vec::new(),
    };
    slot.into_iter()
        .chain(sides.into_iter().map(|(_, f)| f))
        .filter(create_engine::filter::Filter::is_filter_item)
        .filter_map(|f| filters::filter_stack(host, &f))
        .collect()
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

/// The belts a moving structure carried, landed (`Contraption.addBlocksToWorld`). Each segment
/// written lands as a moved block entity: `BeltBlockEntity.read` skips its `Controller`, `Index`
/// and `Length` (`BeltBlockEntity.java:233-239`, `wasMoved`), so it runs `BeltBlock.initBelt` at
/// its first turn ([`create_engine::world::CreateWorld::land_belt_segments`]), and a controller
/// keeps its `Inventory` (`:241-242`) for the belt that forms. A segment the host refused to
/// write is the block `addBlocksToWorld` skips (`Contraption.java:1130-1141`), which in Create
/// is never a belt. Returns the belt items that drop, each with where: those of a controller
/// not written as a belt (Create loses them, the port drops them).
pub(crate) fn land_belts(
    lv: &mut ServerLevel<'_>,
    belts: &[CarriedBelt<'_>],
    turn: create_engine::contraption::Transform,
    placed: impl Fn([i32; 3]) -> bool,
) -> Vec<([i32; 3], ItemStack)> {
    if belts.is_empty() {
        return Vec::new();
    }
    let dim = lv.dim;
    let (landed, refused): (Vec<[i32; 3]>, Vec<[i32; 3]>) = belts
        .iter()
        .map(|b| b.at)
        .partition(|&p| placed(p) && super::belt::segment_at(lv, p).is_some());
    with_world(|w| w.land_belt_segments(dim, &landed, &refused));
    let mut drops = Vec::new();
    for b in belts {
        for (controller, items) in b.inventories(turn) {
            match controller {
                Some(c) if landed.contains(&c) => {
                    with_world(|w| w.read_belt_items(dim, c, items));
                }
                c => drops.extend(
                    items
                        .items
                        .into_iter()
                        .map(|item| (c.unwrap_or(b.at), item)),
                ),
            }
        }
    }
    drops
        .into_iter()
        .filter_map(|(p, item)| Some((p, super::belt::belt_stack(lv, &item)?)))
        .collect()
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
        items: super::names::shown_belt(belt.items.clone()),
    };
    if let Some(bytes) = create_engine::belt::encode(&[shown]).into_iter().next() {
        out.insert(BELT_SHOWN.into(), Tag::ByteArray(bytes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::belt::{Inventory, Item};
    use create_engine::contraption::Transform;
    use create_engine::world::{CreateWorld, StateTable};

    const CONTROLLER: [i32; 3] = [0, 8, 0];

    fn iron() -> Item {
        Item::new("minecraft:iron_ingot", 3, 0, false)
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
}
