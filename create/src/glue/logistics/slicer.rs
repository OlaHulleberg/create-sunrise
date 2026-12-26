//! `BeltSlicer`: a wrench shortens a belt from an end or splits it in two, a belt connector
//! lengthens it at an end or joins it to another belt there. The belt is taken apart first
//! (`World::take_belt`), its segments' states are changed, and its items go to the belts its
//! segments form again at their own ticks (`World::reform_belt`). The controller that stays keeps
//! its passengers, as its block entity keeps `BeltBlockEntity.passengers`; a controller made anew
//! has none.

use super::super::server::{ServerLevel, is_water_source, update_all};
use super::super::states;
use super::super::world::with_world;
use super::belt::{belt_color, belt_segment, eject_item, segment_at};
use super::items;
use crate::glue::config;
use crate::glue::items::{Slot, debit};
use crate::glue::owned::OwnedInventory as _;
use crate::platform::{
    ClientHost, Host, HostBlockStates, ItemStack, LevelRef, PlayerRef, SoundSource, StateConstraint,
};
use create_engine::Block;
use create_engine::belt::{Inventory, Item, Part, Segment};
use create_engine::belt_slicer::{self, Clicked, Connector, Past, Wrench};
use create_engine::block_use::Answer;
use create_engine::kinetics::Dir;
use create_engine::pos::{saturating_add as add, saturating_sub as sub};

/// A boolean property of the block at `pos`.
fn flag(lv: &ServerLevel<'_>, pos: [i32; 3], key: &str) -> bool {
    lv.block_state(pos)
        .is_some_and(|s| s.property(&lv.host.block_states(), key).ok().flatten() == Some("true"))
}

/// The belt segment `seg` for the cell at `pos`, cased or not, with the water of the fluid there
/// (`ProperWaterloggedBlock.withWater`).
fn segment_state(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    seg: Segment,
    casing: bool,
) -> Option<crate::platform::BlockState> {
    let b = |v: bool| if v { "true" } else { "false" };
    let water = lv
        .block_state(pos)
        .is_some_and(|s| is_water_source(&*lv.host, s));
    let facing = super::super::kinetics::dir_name(seg.facing);
    let props = [
        ("facing", facing),
        ("slope", seg.slope.name()),
        ("part", seg.part.name()),
        ("casing", b(casing)),
        ("waterlogged", b(water)),
    ];
    let constraints: Vec<StateConstraint> = props
        .iter()
        .map(|(k, v)| StateConstraint::new(*k, *v))
        .collect();
    let state = {
        let facts = lv.host.block_states();
        crate::platform::BlockState::of(&facts, states::key(Block::Belt), &constraints)
    };
    state.ok()
}

/// `BeltSlicer` changes existing segments through `switchToBlockState`.
fn set_segment(lv: &mut ServerLevel<'_>, pos: [i32; 3], seg: Segment, casing: bool) {
    if let Some(state) = segment_state(lv, pos, seg, casing) {
        let _ = crate::glue::items::wrench::switch_state(lv, pos, state);
    }
}

/// Empties the cell at `pos` (a belt segment the slicer takes away): air, or water where the
/// cell holds water (`ProperWaterloggedBlock.withWater(world, AIR, pos)`, `BeltSlicer.java:97`).
fn set_air(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let water = lv
        .block_state(pos)
        .is_some_and(|s| is_water_source(&*lv.host, s));
    let state = lv.host.block_state_id(if water {
        "minecraft:water"
    } else {
        "minecraft:air"
    });
    if let Some(state) = state {
        lv.set_state(pos, state, update_all());
    }
}

fn sound(lv: &mut ServerLevel<'_>, pos: [i32; 3], sound: &str, volume: f32, pitch: f32) {
    let at = pos.map(|v| f64::from(v) + 0.5);
    lv.level.play_sound(
        &mut *lv.host,
        sound,
        at,
        SoundSource::Players,
        volume,
        pitch,
        None,
    );
}

/// The belt connector and `shafts` shafts in `player`'s inventory that splitting a belt takes
/// in survival (`useWrench`'s search); None without all of them.
fn split_cost(
    host: &dyn Host,
    player: PlayerRef,
    shafts: u32,
) -> Option<Vec<(Slot, ItemStack, u32)>> {
    let slots: Vec<(u32, ItemStack, String)> = player
        .inventory_slots(host)
        .unwrap_or_default()
        .into_iter()
        .map(|(i, s)| {
            let id = items::id_of(host, &s);
            (i, s, id)
        })
        .collect();
    let connector = slots
        .iter()
        .find(|(_, _, id)| id == "create:belt_connector")
        .map(|(i, s, _)| (*i, s.clone()));
    let have: u32 = slots
        .iter()
        .filter(|(_, _, id)| id == "create:shaft")
        .map(|(_, s, _)| s.count())
        .sum();
    let (ci, cs) = connector?;
    if have < shafts {
        return None;
    }
    let mut plan = vec![(Slot::Inventory(ci), cs, 1)];
    let mut left = shafts;
    for (i, s, id) in slots {
        if left == 0 {
            break;
        }
        if id != "create:shaft" {
            continue;
        }
        let n = left.min(s.count());
        left -= n;
        plan.push((Slot::Inventory(i), s, n));
    }
    Some(plan)
}

/// The cell past the clicked end of a belt, whose segment `seg` at `pos` is.
fn past_end(pos: [i32; 3], seg: &Segment) -> [i32; 3] {
    if seg.part == Part::Start {
        sub(pos, seg.vector())
    } else {
        add(pos, seg.vector())
    }
}

/// How long the belt of the segment at `pos` is.
fn belt_length(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<i32> {
    with_world(|w| {
        let d = &w.dims[lv.dim];
        Some(d.belts.get(d.belt_of.get(&pos)?)?.chain.len() as i32)
    })
    .flatten()
}

fn clicked_belt(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Clicked> {
    let (_, index, segment) = belt_segment(lv, pos)?;
    Some(Clicked {
        segment,
        cased: flag(lv, pos, "casing"),
        index,
        length: belt_length(lv, pos)?,
    })
}

/// A belt as a client's level shows it: its blocks, whose chain is the belt.
pub(super) struct ShownBelt<'a> {
    pub host: &'a dyn ClientHost,
    pub level: LevelRef,
    pub pos: [i32; 3],
    pub segment: Segment,
}

impl ShownBelt<'_> {
    fn segment_at(&self, pos: [i32; 3]) -> Option<Segment> {
        crate::glue::cracks::block_at(self.host, self.level, pos).and_then(|(_, i)| i.belt)
    }

    /// `BeltHelper.getControllerBE` and the belt's chain from it; empty without one.
    pub fn chain(&self, pos: [i32; 3]) -> Vec<[i32; 3]> {
        create_engine::cracks::belt_chain(pos, &|p| self.segment_at(p))
    }

    fn clicked(&self) -> Option<Clicked> {
        let chain = self.chain(self.pos);
        let state = self.level.block_state(self.host, self.pos)?;
        Some(Clicked {
            segment: self.segment,
            cased: state
                .property(&self.host.block_states(), "casing")
                .ok()
                .flatten()
                == Some("true"),
            index: chain.iter().position(|p| *p == self.pos)? as i32,
            length: chain.len() as i32,
        })
    }

    /// [`use_wrench`]'s answer on the client.
    pub fn wrench(&self, player: PlayerRef, face: Dir, hit: [f64; 3]) -> Option<Answer> {
        let v = self.segment.vector();
        let used = belt_slicer::wrench(&self.clicked()?, face, hit, |after| {
            self.segment_at(if after {
                add(self.pos, v)
            } else {
                sub(self.pos, v)
            })
        });
        match used {
            Wrench::Pass => None,
            Wrench::Fail => Some(Answer::Fail),
            Wrench::Shorten => Some(Answer::Success),
            Wrench::Split { shafts, .. } => {
                let pays = crate::glue::items::creative(self.host, player)
                    || split_cost(self.host, player, shafts).is_some();
                Some(if pays { Answer::Success } else { Answer::Fail })
            }
        }
    }

    /// [`use_connector`]'s answer on the client.
    pub fn connector(&self, hit: [f64; 3]) -> Option<Answer> {
        let used = belt_slicer::connector(
            &self.clicked()?,
            config::told().max_belt_length,
            hit,
            || {
                let next = past_end(self.pos, &self.segment);
                let state = self.level.block_state(self.host, next);
                if state.is_none_or(|s| self.host.block_states().replaceable(s) != Some(false)) {
                    return Past::Free;
                }
                match self.segment_at(next) {
                    Some(other) if !self.chain(next).is_empty() => {
                        Past::Belt(other, self.chain(next).len() as i32)
                    }
                    _ => Past::Other,
                }
            },
        );
        match used {
            Connector::Pass => None,
            Connector::Fail => Some(Answer::Fail),
            Connector::Extend | Connector::Merge => Some(Answer::Success),
        }
    }
}

/// `BeltSlicer.useWrench` on the belt segment at `pos`, clicked on `face` at `hit` (from the
/// block's centre). None passes the click on to the wrench (`onWrenched`: a casing or pulley
/// comes off).
pub fn use_wrench(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: PlayerRef,
    face: Dir,
    hit: [f64; 3],
) -> Option<Answer> {
    let belt = clicked_belt(lv, pos)?;
    let Clicked {
        segment: seg,
        index,
        length,
        ..
    } = belt;
    let dim = lv.dim;
    let creative = crate::glue::items::creative(&*lv.host, player);
    let v = seg.vector();
    let beside = |after: bool| if after { add(pos, v) } else { sub(pos, v) };
    let used = belt_slicer::wrench(&belt, face, hit, |after| segment_at(lv, beside(after)));

    // Shorten from an end.
    if used == Wrench::Shorten {
        let clicked = lv.block_state(pos);
        // `BeltSlicer.java:86-93`: `detachKinetics`, `invalidateItemHandler` and
        // `beltLength = 0` on every segment of the belt; the belt is gone until its segments
        // form a new chain at their own tick.
        // `BeltInventory.eject` below throws items with the controller's speed, which
        // `detachKinetics` leaves as it was.
        let rpm = with_world(|w| {
            let c = *w.dims[dim].belt_of.get(&pos)?;
            w.speed(dim, c)
        })
        .flatten()
        .unwrap_or(0.0);
        let (_, mut taken) = with_world(|w| w.take_belt(dim, pos)).flatten()?;
        let next = if seg.part == Part::End {
            sub(pos, v)
        } else {
            add(pos, v)
        };
        let replaced = segment_at(lv, next);
        let next_cased = flag(lv, next, "casing");
        set_segment(lv, next, seg, next_cased);
        with_world(|w| w.remove_belt_quietly(dim, pos));
        // `BeltSlicer.java:97` sets the clicked segment to air with `UPDATE_MOVE_BY_PISTON`,
        // which still runs `BeltBlockEntity.destroy`. Shortening from the START clicks the
        // controller, so `getInventory().ejectAll()` takes every item off the belt before the
        // transfer below, which then finds nothing to hand on.
        if seg.part == Part::Start {
            with_world(|w| w.destroy_belt(dim, &mut taken));
        }
        set_air(lv, pos);
        // `levelEvent(PARTICLES_DESTROY_BLOCK, pos, Block.getId(state))`.
        if let Some(state) = clicked {
            lv.destroy_effect(pos, state);
        }
        if !creative
            && replaced.is_some_and(|r| r.part == Part::Pulley)
            && let Some(shaft) = items::stack_of(&*lv.host, "create:shaft", 1)
        {
            crate::glue::items::give_back(&mut *lv.host, player, shaft);
        }
        let chain: Vec<[i32; 3]> = taken.chain.iter().copied().filter(|p| *p != pos).collect();
        let controller = chain[0];
        if seg.part == Part::End {
            // `BeltSlicer.java:106-113`: eject the items past the new end. The inventory keeps
            // the controller that stays, and its direction flag with it.
            let (gone, kept): (Vec<Item>, Vec<Item>) = std::mem::take(&mut taken.items.items)
                .into_iter()
                .partition(|i| i.position > (length - 1) as f32);
            taken.items.items = kept;
            for i in gone {
                // `BeltInventory.eject` reads the zeroed `beltLength` at this point.
                eject_item(lv, controller, &taken.segment, 0, rpm, &i);
            }
            with_world(|w| w.reform_belt(dim, controller, taken.items, taken.passengers));
        } else {
            // `BeltSlicer.java:116-132`: `controllerBE.inventory = null; segmentBE.inventory =
            // null; segmentBE.setController(next)`. The next segment is the controller now and
            // gets a fresh `BeltInventory` (`beltMovementPositive` false); the emptied one has
            // no item left to move, and its block entity has no passengers map.
            with_world(|w| {
                w.reform_belt(
                    dim,
                    controller,
                    Inventory::fresh(Vec::new()),
                    Default::default(),
                )
            });
        }
        return Some(Answer::Success);
    }

    // Split in two.
    let (toward_positive, shafts) = match used {
        Wrench::Split {
            toward_positive,
            shafts,
        } => (toward_positive, shafts),
        Wrench::Pass => return None,
        Wrench::Fail | Wrench::Shorten => return Some(Answer::Fail),
    };
    let next = beside(toward_positive);
    let next_seg = segment_at(lv, next)?;
    if !creative {
        let paid = split_cost(&*lv.host, player, shafts)
            .and_then(|plan| debit(&mut *lv.host, player, plan));
        if paid.is_none() {
            return Some(Answer::Fail);
        }
    }
    let (controller, taken) = with_world(|w| w.take_belt(dim, pos)).flatten()?;
    let (here, there) = if toward_positive {
        (Part::End, Part::Start)
    } else {
        (Part::Start, Part::End)
    };
    let here_cased = flag(lv, pos, "casing");
    let there_cased = flag(lv, next, "casing");
    set_segment(lv, pos, Segment { part: here, ..seg }, here_cased);
    set_segment(
        lv,
        next,
        Segment {
            part: there,
            ..next_seg
        },
        there_cased,
    );
    sound(lv, pos, "minecraft:block.wool.hit", 0.5, 2.3);
    let new_controller = if toward_positive { next } else { pos };
    // `BeltSlicer.java:222-236`: the items past the cut leave the old controller's inventory
    // for `newController`, whose inventory the slicer nulls — a fresh `BeltInventory`
    // (`beltMovementPositive` false) that the items are added to. The first half keeps the old
    // inventory, and its direction flag.
    let mut kept = taken.items;
    let shift = index as f32 + if toward_positive { 1.0 } else { 0.0 };
    let (moved, rest): (Vec<Item>, Vec<Item>) = std::mem::take(&mut kept.items)
        .into_iter()
        .partition(|i| i.position - shift > 0.0);
    kept.items = rest;
    let moved = moved.into_iter().map(|mut i| {
        i.position -= shift;
        // `toRemove` belongs to the inventory that marked it: the new controller's
        // `addItem` takes the stack unmarked, so it survives there while the belt is
        // stopped (BeltSlicer.java:222-238 walks `getTransportedItems()`).
        i.removing = false;
        i
    });
    let mut fresh = Inventory::fresh(Vec::new());
    fresh.add_all(moved);
    with_world(|w| {
        w.reform_belt(dim, controller, kept, taken.passengers);
        w.reform_belt(dim, new_controller, fresh, Default::default());
    });
    Some(Answer::Success)
}

/// `BeltSlicer.useConnector` on the belt segment at `pos` clicked at `hit` (from the block's
/// centre): None when it is no click on the belt's end (the connector is used as an item).
pub fn use_connector(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: PlayerRef,
    hit: [f64; 3],
) -> Option<Answer> {
    let belt = clicked_belt(lv, pos)?;
    let Clicked {
        segment: seg,
        length,
        ..
    } = belt;
    let dim = lv.dim;
    let clicked_controller = with_world(|w| w.dims[dim].belt_of.get(&pos).copied()).flatten()?;
    let creative = crate::glue::items::creative(&*lv.host, player);
    let next = past_end(pos, &seg);
    let color = belt_color(lv, pos);
    let other = segment_at(lv, next).zip(belt_length(lv, next));
    let used = belt_slicer::connector(&belt, config::rules().max_belt_length, hit, || {
        let state = lv.block_state(next);
        if state.is_none_or(|s| lv.host.block_states().replaceable(s) != Some(false)) {
            return Past::Free;
        }
        other.map_or(Past::Other, |(other, length)| Past::Belt(other, length))
    });
    match used {
        Connector::Pass => return None,
        Connector::Fail => return Some(Answer::Fail),
        Connector::Extend | Connector::Merge => {}
    }
    if used == Connector::Merge {
        let (other, other_length) = other?;
        // `BeltSlicer.java:290-306`: each of the other belt's segments, in chain order,
        // `detachKinetics`, `invalidateItemHandler`, `beltLength = 0`, takes the clicked belt's
        // colour, and turns to face the same way when it faced the other (`world.setBlock`,
        // whose `updateIndirectNeighbourShapes` clears the segment's kinetics). The clicked
        // belt's segments keep their length: `BeltSlicer.java:308` reads the merged chain back
        // before the loop (`:315-321`) that zeroes a chain, so only the other belt is zeroed.
        let mut their_chain = with_world(|w| w.belt_chain(dim, next)).flatten()?;
        let their_controller = with_world(|w| w.dims[dim].belt_of.get(&next).copied()).flatten()?;
        // Their belt turns to face the same way when it faced the other (`BeltSlicer`'s
        // "Reverse items": every item on it moves to the mirrored position).
        let flip = seg.facing != other.facing;
        if flip {
            with_world(|w| {
                if let Some(items) = w.belt_items_mut(dim, their_controller) {
                    for i in items {
                        i.position = other_length as f32 - i.position;
                    }
                }
            });
        }
        for p in &their_chain {
            with_world(|w| w.detach_belt_segment(dim, *p));
            if flip && let Some(s) = segment_at(lv, *p) {
                let cased = flag(lv, *p, "casing");
                set_segment_direct(lv, *p, s.flipped(), cased);
            }
        }
        if flip {
            their_chain.reverse();
        }
        let cased = flag(lv, pos, "casing");
        set_segment(
            lv,
            pos,
            Segment {
                part: Part::Middle,
                ..seg
            },
            cased,
        );
        let next_cased = flag(lv, next, "casing");
        set_segment(
            lv,
            next,
            Segment {
                part: Part::Middle,
                ..seg
            },
            next_cased,
        );
        sound(lv, pos, "minecraft:block.wool.hit", 0.5, 1.3);
        if !creative {
            for (id, n) in [("create:shaft", 2), ("create:belt_connector", 1)] {
                if let Some(s) = items::stack_of(&*lv.host, id, n) {
                    crate::glue::items::give_back(&mut *lv.host, player, s);
                }
            }
        }
        for p in &their_chain {
            set_color(lv, *p, color.as_deref());
        }
        if seg.part == Part::End {
            // `BeltSlicer.java:322-333`: the clicked belt starts the merged belt, so its
            // inventory stays the merged one (and its direction flag) and the other belt's
            // (`mergedController.inventory = null`) moves into it, by the clicked belt's length.
            let their_items = with_world(|w| w.replace_belt_inventory(dim, their_controller))
                .unwrap_or_default()
                .into_iter()
                .map(|mut i| {
                    i.position += length as f32;
                    i
                });
            with_world(|w| w.belt_add_items(dim, clicked_controller, their_items));
        } else {
            // The other belt starts the merged belt: its controller keeps its inventory and
            // direction flag, our items move on by its length, and `controllerBE.inventory =
            // null` empties ours (a fresh `BeltInventory` on it).
            let mut mine = with_world(|w| w.replace_belt_inventory(dim, clicked_controller))
                .unwrap_or_default();
            for i in &mut mine {
                i.position += other_length as f32;
            }
            with_world(|w| w.belt_add_items(dim, their_controller, mine));
        }
        return Some(Answer::Success);
    }
    // Lengthen it at this end.
    let (_, mut taken) = with_world(|w| w.take_belt(dim, pos)).flatten()?;
    let cased = flag(lv, pos, "casing");
    set_segment(
        lv,
        pos,
        Segment {
            part: Part::Middle,
            ..seg
        },
        cased,
    );
    set_segment_new(lv, next, seg);
    set_color(lv, next, color.as_deref());
    sound(lv, pos, "minecraft:block.wool.place", 0.5, 1.0);
    if seg.part == Part::Start {
        // `BeltSlicer.java:352-361`: the placed segment is the controller now; its `getInventory`
        // is a fresh `BeltInventory` (`beltMovementPositive` false) and the items move on by one
        // segment.
        let mut fresh = Inventory::fresh(Vec::new());
        fresh.add_all(
            std::mem::take(&mut taken.items.items)
                .into_iter()
                .map(|mut i| {
                    i.position += 1.0;
                    i
                }),
        );
        with_world(|w| w.reform_belt(dim, next, fresh, Default::default()));
    } else {
        // The controller stays, and so does its inventory and direction flag.
        let controller = taken.chain[0];
        with_world(|w| w.reform_belt(dim, controller, taken.items, taken.passengers));
    }
    Some(Answer::Success)
}

/// A new segment `seg` at `pos`, uncased (`state.setValue(CASING, false)` placed there).
fn set_segment_new(lv: &mut ServerLevel<'_>, pos: [i32; 3], seg: Segment) {
    set_segment_direct(lv, pos, seg, false);
}

/// `BeltSlicer` uses ordinary `setBlock` for flipped or newly placed segments.
fn set_segment_direct(lv: &mut ServerLevel<'_>, pos: [i32; 3], seg: Segment, casing: bool) {
    if let Some(state) = segment_state(lv, pos, seg, casing) {
        lv.set_state(pos, state, update_all());
    }
}

/// The segment at `pos` takes dye `color`.
fn set_color(lv: &mut ServerLevel<'_>, pos: [i32; 3], color: Option<&str>) {
    if let Some(e) = lv.host.block_entity(lv.level, pos) {
        let tag = crate::platform::Tag::String(color.unwrap_or("").into());
        let _ = e.merge_data(
            &mut *lv.host,
            crate::platform::Compound::from([(super::BELT_COLOR.into(), tag)]),
        );
    }
}
