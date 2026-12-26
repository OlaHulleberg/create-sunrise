//! Weighted ejectors, mirroring glue/logistics/arms.rs: their redstone (`ejector_signals`,
//! before the walk), their tick at their turn in the shared transport walk (`tick_ejector`
//! with `EjectorSide`: `EjectorBlockEntity.tick`, its depot behaviour first), what lands on
//! their target (`land`), their depot merging onto what they hold (glue/logistics/depot.rs
//! `merge_insert`, its incoming stacks landing in `land_incoming`), and their stack size on a
//! value board (interaction/values.rs).
use super::*;
use crate::transport::Stack;
use create_engine::{Block, belt, depot, ejector, kinetics::Dir};

impl Run {
    pub(super) fn is_ejector(&self, p: Pos) -> bool {
        self.w.dims[0].ejectors.contains_key(&p)
    }
    /// glue/logistics/depot.rs `merge_insert` for the ejector at `p`, the stack arriving with
    /// `motion`: only while charged, as much as `getRemainingSpace` leaves (its incoming stacks
    /// counted); onto an empty one as the held stack, else into `incoming`. The count left.
    pub(super) fn ejector_insert(
        &mut self,
        p: Pos,
        s: &Stack,
        motion: depot::Held,
        simulate: bool,
    ) -> u8 {
        let Some(e) = self.w.dims[0].ejectors.get(&p) else {
            return s.count;
        };
        if e.state != ejector::State::Charged {
            return s.count;
        }
        let held = self.depot_stacks.get(&p).cloned();
        let used: u32 = held.as_ref().map_or(0, |h| u32::from(h.count))
            + self
                .depot_outputs
                .get(&p)
                .map_or(0, |o| o.iter().map(|x| u32::from(x.count)).sum())
            + self
                .w
                .depot_incoming(0, p)
                .iter()
                .map(|i| u32::from(i.count))
                .sum::<u32>();
        let held_stack = held.as_ref().map(|h| depot::HeldStack {
            same: h.item == s.item,
            count: h.count,
            max: h.limit(),
        });
        let n = depot::merge_take(e.max_stack, held_stack, used, s.count);
        if n == 0 || simulate {
            return s.count - n;
        }
        if held.is_some() {
            let i = depot::Incoming {
                item: s.item.clone(),
                count: n,
                motion,
            };
            self.w.depot_add_incoming(0, p, i);
        } else {
            self.depot_stacks.insert(
                p,
                Stack {
                    item: s.item.clone(),
                    count: n,
                },
            );
            self.w.depot_put(0, p, Some(motion));
        }
        s.count - n
    }
    /// `handlers::DepotItems.insert` into an ejector (`DepotItemHandler.insertItem`): the
    /// merging insert of a stack from above at the edge of nothing (`handler_motion`). The
    /// count left.
    pub(super) fn ejector_handler_insert(&mut self, p: Pos, s: &Stack, simulate: bool) -> u8 {
        let motion = depot::Held {
            position: 0.,
            ..depot::Held::new(180, false)
        };
        self.ejector_insert(p, s, motion, simulate)
    }
    /// glue/logistics/depot.rs `land_incoming`: the depot's incoming stacks slide, and one at
    /// the centre becomes the held stack or joins it. One that cannot stack with it drops half
    /// a block over the centre (`Containers.dropItemStack`).
    pub(super) fn land_incoming(&mut self, p: Pos) {
        for a in self.w.tick_incoming(0, p, |_| false) {
            match a {
                depot::Arrival::Held { item, count } => {
                    self.depot_stacks.insert(p, Stack { item, count });
                }
                depot::Arrival::Onto { item, count } => {
                    let held = self.depot_stacks.get_mut(&p);
                    match held {
                        Some(h)
                            if depot::joins(
                                depot::HeldStack {
                                    same: h.item == item,
                                    count: h.count,
                                    max: h.limit(),
                                },
                                count,
                            ) =>
                        {
                            h.count += count;
                        }
                        _ => {
                            let at = [p[0], p[1], p[2]].map(|v| f64::from(v) + 0.5);
                            self.drop_item_stack([at[0], at[1] + 0.5, at[2]], &item, count);
                        }
                    }
                }
            }
        }
    }
    /// `land`: a stack thrown at `target` into what takes items there from above: an ejector
    /// merges it, a depot takes it while empty, the others by their `handleInsertion(UP)`, a
    /// belt on its segment (`put_on_from_above`). None when nothing there takes items.
    fn ejector_land(&mut self, target: Pos, s: &Stack, simulate: bool) -> Option<u8> {
        if self.is_ejector(target) {
            let motion = depot::Held::new(180, false);
            return Some(self.ejector_insert(target, s, motion, simulate));
        }
        if self.w.dims[0].depots.contains_key(&target) {
            let empty = !self.depot_stacks.contains_key(&target)
                && self.depot_outputs.get(&target).is_none_or(|o| o.is_empty());
            if !empty {
                return Some(s.count);
            }
            let n = s.count.min(s.limit());
            if !simulate {
                self.depot_stacks.insert(
                    target,
                    Stack {
                        item: s.item.clone(),
                        count: n,
                    },
                );
                self.w
                    .depot_put(0, target, Some(depot::Held::new(180, false)));
            }
            return Some(s.count - n);
        }
        let item = belt::Item::new(&s.item, s.count, 180, false);
        if self.belt_location(target).is_none() && self.direct_input_at(target) {
            return self.handle_insertion(target, Dir::Up, &item, false, simulate);
        }
        if simulate {
            return self.put_on_from_above_room(target, s);
        }
        self.put_on_from_above(target, s)
    }
    /// What `put_on_from_above` would leave, without putting it.
    fn put_on_from_above_room(&self, p: Pos, s: &Stack) -> Option<u8> {
        let (c, index, seg) = self.belt_location(p)?;
        if !seg.transports() {
            return None;
        }
        let rpm = self.w.speed(0, c).unwrap_or(0.);
        let b = self.w.dims[0].belts.get(&c)?;
        let room = b.items.can_insert_at_from_side(
            index,
            Dir::Up,
            belt::movement_facing(rpm, b.segment.facing),
        );
        Some(if room { 0 } else { s.count })
    }
    /// The collider boxes of the block at `p` (`Level.clip(Block.COLLIDER)`): the engine's
    /// shapes for the Create blocks it knows (block units, moved to the cell), a full cube for
    /// any other block but air and the replaceable ones.
    fn collider_boxes(&self, p: Pos) -> Vec<[f64; 6]> {
        if self.at(p) == AIR || self.replaceable(p) {
            return Vec::new();
        }
        let known = self
            .w
            .table
            .get(self.at(p))
            .and_then(|(b, i)| create_engine::shapes::colliders(b, i));
        match known {
            Some(boxes) => boxes
                .into_iter()
                .map(|mut b| {
                    for a in 0..3 {
                        b[a] += f64::from(p[a]);
                        b[a + 3] += f64::from(p[a]);
                    }
                    b
                })
                .collect(),
            None => vec![full_cube(p)],
        }
    }
    /// `tick_arm_signals` for ejectors, before the walk ticks them (`updateSignal` runs at
    /// the block change in Java). Arms keep their own phase.
    pub(super) fn ejector_signals(&mut self) {
        let checks = std::mem::take(&mut self.w.dims[0].arm_signals);
        for p in checks {
            let powered = self.signal(p) > 0;
            if self.w.dims[0].arms.arms.contains_key(&p) {
                self.w.dims[0].arm_signals.push(p);
                continue;
            }
            let d = &mut self.w.dims[0];
            if let Some(e) = d.ejectors.get_mut(&p)
                && e.powered != powered
            {
                e.powered = powered;
            }
        }
    }
    /// One weighted ejector's turn in the shared walk (`EjectorBlockEntity.tick`, the
    /// `DepotBehaviour` it extends ticked first through `super.tick()`).
    pub(super) fn tick_ejector(&mut self, pos: Pos) {
        let Some(facing) = self.w.table.get(self.at(pos)).and_then(|(_, i)| i.facing) else {
            return;
        };
        let Some(mut e) = self.w.dims[0].ejectors.remove(&pos) else {
            return;
        };
        // `DepotBehaviour.tick` inside `super.tick()`, after the walk's base tick: the slide,
        // then what its arrival asks.
        self.land_incoming(pos);
        if self.w.tick_depot(0, pos, false) {
            // The glue's `process_held` (via `depot::tick_depot`).
            self.depot_process_held(pos);
        }
        let speed = self.w.speed(0, pos).unwrap_or(0.);
        let before = e.state;
        let changed = e.tick(pos, facing, speed, &mut EjectorSide { run: self, pos });
        if std::mem::take(&mut e.nudge) {
            self.nudge_items(pos);
        }
        if before == ejector::State::Charged && e.state == ejector::State::Launching {
            // `launch_entities`: the driver's worlds hold no entities on a plate.
        }
        let flying = e.flying.len();
        let d = &mut self.w.dims[0];
        d.ejectors.insert(pos, e);
        if changed || flying > 0 {
            d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        }
    }
    /// Ejectors after the walk (`flush_ejectors`): the change journal settles and removed
    /// ejectors' stacks in flight drop (`dropFlyingItems`), as do removed depots' merging
    /// stacks (`send_changed_depots`, `DepotBehaviour.destroy`).
    pub(super) fn ejectors_ticked(&mut self) {
        self.w.dims[0].ejector_changes.clear();
        self.flush_block_drops();
    }
    /// interaction/values.rs `B::WeightedEjector`: row 0's value is `maxStackSize`.
    pub(super) fn ejector_stack_size(&mut self, p: Pos, pick: create_engine::board::Settings) {
        let d = &mut self.w.dims[0];
        let Some(e) = d.ejectors.get_mut(&p) else {
            return;
        };
        e.max_stack = pick.value.clamp(0, 64) as u8;
        self.w.mark_unsaved(0, p);
    }
    pub(super) fn ejector_observation(&self, p: Pos) -> Option<crate::logistics::Ejector> {
        if self.w.block_at(0, p) != Some(Block::WeightedEjector) {
            return None;
        }
        let e = self.w.dims[0].ejectors.get(&p)?;
        Some(crate::logistics::Ejector {
            state: match e.state {
                ejector::State::Charged => "charged",
                ejector::State::Launching => "launching",
                ejector::State::Retracting => "retracting",
            }
            .into(),
            powered: e.powered,
            lid: e.lid.value,
            h: e.launcher.h,
            v: e.launcher.v,
            max_stack: i32::from(e.max_stack),
            flying: e
                .flying
                .iter()
                .map(|f| crate::logistics::Flying {
                    time: f.time,
                    stack: Some(Stack {
                        item: f.item.clone(),
                        count: f.count,
                    }),
                })
                .collect(),
            early_time: e.early.map(|x| x.time),
        })
    }
}

/// `EjectorWorld`: what an ejector's tick reaches.
struct EjectorSide<'a> {
    run: &'a mut Run,
    pos: Pos,
}

/// A full-cube collider box for the cell `p`, in world units.
fn full_cube(p: Pos) -> [f64; 6] {
    let [x, y, z] = p.map(f64::from);
    [x, y, z, x + 1.0, y + 1.0, z + 1.0]
}

impl ejector::World for EjectorSide<'_> {
    fn scan_interval(&self) -> u32 {
        super::rules().ejector_scan_interval as u32
    }
    /// Only for sounds, which are not compared.
    fn game_time(&self) -> i64 {
        0
    }
    fn play(&mut self, _: &[create_engine::sound::Played]) {}
    fn present(&mut self) -> ejector::Present {
        let held = self.run.depot_stacks.get(&self.pos);
        let outputs: u32 = self
            .run
            .depot_outputs
            .get(&self.pos)
            .map_or(0, |o| o.iter().map(|x| u32::from(x.count)).sum());
        let position = self.run.w.dims[0]
            .depots
            .get(&self.pos)
            .copied()
            .flatten()
            .map_or(0.5, |h| h.position);
        ejector::Present {
            count: held.map_or(0, |h| u32::from(h.count)) + outputs,
            held_position: held.is_some().then_some(position),
        }
    }
    fn target_refuses(&mut self, target: [i32; 3]) -> bool {
        let Some(held) = self.run.depot_stacks.get(&self.pos).cloned() else {
            return false;
        };
        self.run.ejector_land(target, &held, true) == Some(held.count)
    }
    fn funnel_on_top_takes(&mut self) -> Option<bool> {
        let above = add(self.pos, [0, 1, 0]);
        let facing = self.run.w.table.get(self.run.at(self.pos))?.1.facing?;
        let (_, info) = self.run.funnel_at(above)?;
        if info.facing != Some(facing.opposite()) {
            return None;
        }
        self.run.notes.push(format!(
            "adapter gap: belt funnel on the ejector at {:?}",
            self.pos
        ));
        None
    }
    fn take_all(&mut self) -> Vec<(String, u8)> {
        // `launchItems` with a pulling belt funnel on top facing its back exports instead.
        let above = add(self.pos, [0, 1, 0]);
        let facing = self
            .run
            .w
            .table
            .get(self.run.at(self.pos))
            .and_then(|(_, i)| i.facing);
        if let (Some(facing), Some((_, info))) = (facing, self.run.funnel_at(above))
            && info.facing == Some(facing.opposite())
        {
            self.run.notes.push(format!(
                "adapter gap: belt funnel on the ejector at {:?}",
                self.pos
            ));
        }
        // The held stack, every incoming one, then each output.
        let mut taken: Vec<(String, u8)> = self
            .run
            .depot_stacks
            .remove(&self.pos)
            .into_iter()
            .map(|s| (s.item, s.count))
            .collect();
        taken.extend(
            self.run
                .w
                .depot_incoming(0, self.pos)
                .iter()
                .map(|i| (i.item.clone(), i.count)),
        );
        taken.extend(
            self.run
                .depot_outputs
                .remove(&self.pos)
                .unwrap_or_default()
                .into_iter()
                .map(|s| (s.item, s.count)),
        );
        if !taken.is_empty() {
            self.run.w.depot_set_incoming(0, self.pos, Vec::new());
            self.run.w.depot_put(0, self.pos, None);
        }
        taken
    }
    fn insert(&mut self, target: [i32; 3], item: &str, count: u8) -> Option<u8> {
        let s = Stack {
            item: item.into(),
            count,
        };
        self.run.ejector_land(target, &s, false)
    }
    fn drop_item(&mut self, at: [f64; 3], motion: [f64; 3], item: &str, count: u8) {
        self.run.spawn_item(at, motion, item, count);
    }
    fn clip(&mut self, from: [f64; 3], to: [f64; 3]) -> Option<([f64; 3], [i32; 3], Dir)> {
        let run = &*self.run;
        ejector::clip(from, to, |p| run.collider_boxes(p))
    }
    fn extracting_funnel(&mut self, pos: [i32; 3]) -> bool {
        self.run.funnel_at(pos).is_some_and(|(b, i)| {
            matches!(b, Block::AndesiteFunnel | Block::BrassFunnel) && i.extracting
        })
    }
}
