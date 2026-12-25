use super::*;

type Pos = [i32; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Propagation {
    pub channel: &'static str,
    pub offset: Pos,
    pub ratio: f32,
}

/// Why [`Kinetics::set_propagation`] ignores a declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ignored {
    /// Past a part's first eight declarations.
    PastEighth,
    /// An empty channel, a zero offset, a component outside `-64..=64`, or a ratio that isn't
    /// finite or whose magnitude is outside `0.000001..=1_000_000`.
    Invalid,
    /// An earlier declaration of the part counts at the same offset.
    SameOffset,
}

impl Propagation {
    /// One part's declarations that count, in order, and the others with why they don't.
    pub fn sort(
        links: impl IntoIterator<Item = Propagation>,
    ) -> (Vec<Propagation>, Vec<(Propagation, Ignored)>) {
        let mut valid: Vec<Propagation> = Vec::new();
        let mut ignored = Vec::new();
        for (i, link) in links.into_iter().enumerate() {
            let why = if i >= 8 {
                Some(Ignored::PastEighth)
            } else if link.offset == [0; 3]
                || link.channel.is_empty()
                || link.offset.iter().any(|value| value.unsigned_abs() > 64)
                || !(0.000001..=1_000_000.0).contains(&link.ratio.abs())
            {
                Some(Ignored::Invalid)
            } else if valid.iter().any(|other| other.offset == link.offset) {
                Some(Ignored::SameOffset)
            } else {
                None
            };
            match why {
                Some(why) => ignored.push((link, why)),
                None => valid.push(link),
            }
        }
        (valid, ignored)
    }
}

#[derive(Default)]
pub(super) struct Connections {
    pub links: HashMap<Pos, Vec<Propagation>>,
    pub forwarding: bool,
    /// Middles to ask about, in the order found; `probed` holds the same for lookups.
    probes: Vec<Pos>,
    probed: HashSet<Pos>,
    pub axes: HashMap<Pos, [bool; 3]>,
    /// Loaded nodes whose saved source is checked once both have ticked, in the order noted.
    /// `tracked` holds the live ones for lookups; an entry of a node that went stays here until
    /// the next check passes over it.
    restored: Vec<(u32, u64)>,
    tracked: HashSet<(u32, u64)>,
}

impl Connections {
    /// Notes the node `id` of incarnation `stamp` for [`Kinetics::check_restored_connections`].
    pub(super) fn track(&mut self, id: u32, stamp: u64) {
        if self.tracked.insert((id, stamp)) {
            self.restored.push((id, stamp));
        }
    }

    pub(super) fn tracked(&self, id: u32, stamp: u64) -> bool {
        self.tracked.contains(&(id, stamp))
    }

    /// The node `id` of incarnation `stamp` went: it needs no check.
    pub(super) fn untrack(&mut self, id: u32, stamp: u64) {
        self.tracked.remove(&(id, stamp));
    }
}

impl Kinetics {
    pub(super) fn check_restored_connections(&mut self, events: &mut Vec<Event>) {
        for (id, stamp) in std::mem::take(&mut self.extra.restored) {
            let node = &self.nodes[id as usize];
            if !node.live || node.stamp != stamp || node.state.source.is_none() {
                self.extra.tracked.remove(&(id, stamp));
                continue;
            }
            if node.state.lifecycle.is_new() {
                self.extra.restored.push((id, stamp));
                continue;
            }
            let Some(source) = self.resolve_source(node.state.source) else {
                self.extra.restored.push((id, stamp));
                continue;
            };
            if self.nodes[source as usize].state.lifecycle.is_new() {
                self.extra.restored.push((id, stamp));
                continue;
            }
            self.extra.tracked.remove(&(id, stamp));
            if !self.far.contains_key(&node.pos)
                && !self.get_connected_neighbours(id).contains(&source)
            {
                self.propagate_missing_source(id, events);
            }
        }
    }

    pub fn set_propagation(&mut self, pos: Pos, links: impl IntoIterator<Item = Propagation>) {
        let Some(&id) = self.at.get(&pos) else {
            return;
        };
        let (mut valid, _) = Propagation::sort(links);
        // Past the edge of the world, an offset reaches no block.
        valid.retain(|link| sub(add(pos, link.offset), pos) == link.offset);
        if self.nodes[id as usize].waiting.is_some() {
            self.nodes[id as usize].waiting_links = Some(valid);
            return;
        }
        self.apply_propagation(pos, valid);
    }

    pub(super) fn apply_propagation(&mut self, pos: Pos, valid: Vec<Propagation>) {
        if let Some(&id) = self.at.get(&pos) {
            let n = &self.nodes[id as usize];
            if n.load_origin == LoadOrigin::Saved
                && n.state.lifecycle.is_new()
                && n.state.source.is_some()
                && !valid.is_empty()
            {
                self.extra.track(id, n.stamp);
            }
        }
        let old = self
            .extra
            .links
            .get(&pos)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if old == valid {
            return;
        }
        let mut targets = Vec::new();
        for link in old.iter().chain(&valid) {
            let target = add(pos, link.offset);
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
        let before: Vec<_> = targets
            .iter()
            .map(|&target| self.extra_ratio(pos, target))
            .collect();
        if valid.is_empty() {
            self.extra.links.remove(&pos);
        } else {
            self.extra.links.insert(pos, valid);
        }
        for (target, was) in targets.into_iter().zip(before) {
            if was != self.extra_ratio(pos, target) {
                let disconnect = was.is_some() || self.extra_speed_differs(pos, target);
                self.connection_changed(pos, target, disconnect);
            }
        }
    }

    fn extra_speed_differs(&self, first: Pos, second: Pos) -> bool {
        [(first, second), (second, first)]
            .into_iter()
            .any(|(pos, other)| {
                let (Some(&pid), Some(&oid)) = (self.at.get(&pos), self.at.get(&other)) else {
                    return false;
                };
                let node = &self.nodes[pid as usize];
                node.state.source == Some(other)
                    && self.extra_ratio(other, pos).is_some_and(|ratio| {
                        (node.state.theoretical
                            - self.nodes[oid as usize].state.theoretical * ratio)
                            .abs()
                            > 1e-4
                    })
            })
    }

    pub(super) fn extra_ratio(&self, pos: Pos, target: Pos) -> Option<f32> {
        let links = self.extra.links.get(&pos)?;
        let link = links.iter().find(|link| add(pos, link.offset) == target)?;
        let back = self
            .extra
            .links
            .get(&target)?
            .iter()
            .find(|other| other.channel == link.channel && add(target, other.offset) == pos)?;
        ((link.ratio * back.ratio - 1.0).abs() <= f32::EPSILON).then_some(link.ratio)
    }

    fn connection_changed(&mut self, first: Pos, second: Pos, disconnect: bool) {
        for (pos, other) in [(first, second), (second, first)] {
            let Some(&id) = self.at.get(&pos) else {
                continue;
            };
            let node = &self.nodes[id as usize];
            if node.state.lifecycle.is_new() && node.load_origin == LoadOrigin::Saved {
                continue;
            }
            if disconnect && node.state.source == Some(other) {
                let mut events = Vec::new();
                self.propagate_missing_source(id, &mut events);
                self.pending_events.extend(events);
            }
            if self.nodes[id as usize].live {
                self.nodes[id as usize].state.update_speed = true;
                self.dirty.push(id);
            }
        }
    }

    pub fn enable_forwarding(&mut self) {
        if !self.extra.forwarding {
            self.extra.forwarding = true;
            for pos in self.at.keys().copied().collect::<Vec<_>>() {
                self.probe_forwarders(pos);
            }
        }
    }

    pub(super) fn probe_forwarders(&mut self, pos: Pos) {
        if self.extra.forwarding {
            for face in Dir::ALL {
                let middle = add(pos, face.offset());
                if !self.has_part(middle)
                    && !self.extra.axes.contains_key(&middle)
                    && self.has_part(add(middle, face.offset()))
                    && self.extra.probed.insert(middle)
                {
                    self.extra.probes.push(middle);
                }
            }
        }
    }

    pub fn forwarding_probes(&mut self) -> Vec<Pos> {
        self.extra.probed.clear();
        std::mem::take(&mut self.extra.probes)
    }

    pub fn set_forwarding(&mut self, middle: Pos, axes: [bool; 3]) {
        let old = self.extra.axes.remove(&middle).unwrap_or_default();
        if axes != [false; 3] {
            self.extra.axes.insert(middle, axes);
        }
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            if axes[axis as usize] != old[axis as usize] {
                let step = Dir::from_axis(axis, true).offset();
                self.connection_changed(sub(middle, step), add(middle, step), old[axis as usize]);
            }
        }
    }

    pub(super) fn forwarded_face(&self, pos: Pos, offset: Pos) -> Option<Dir> {
        if self.extra.axes.is_empty() {
            return None;
        }
        let face = Dir::ALL
            .into_iter()
            .find(|face| face.offset().map(|value| value * 2) == offset)?;
        self.extra.axes.get(&add(pos, face.offset()))?[face.axis() as usize].then_some(face)
    }

    pub(super) fn extra_dependents(&self, pos: Pos, out: &mut Vec<u32>) {
        for link in self.extra.links.get(&pos).into_iter().flatten() {
            out.extend(self.at.get(&add(pos, link.offset)));
        }
        if !self.extra.axes.is_empty() {
            for face in Dir::ALL {
                let middle = add(pos, face.offset());
                if self
                    .extra
                    .axes
                    .get(&middle)
                    .is_some_and(|axes| axes[face.axis() as usize])
                {
                    out.extend(self.at.get(&add(middle, face.offset())));
                }
            }
        }
    }

    pub(super) fn extra_goes_on(&self, pos: Pos, away: impl Fn(Pos) -> bool) -> bool {
        let links = self.extra.links.get(&pos).into_iter().flatten();
        let mut across = Dir::ALL.into_iter().filter(|face| {
            let axes = self.extra.axes.get(&add(pos, face.offset()));
            axes.is_some_and(|axes| axes[face.axis() as usize])
        });
        links.map(|link| add(pos, link.offset)).any(&away)
            || across.any(|face| away(add(pos, face.offset().map(|v| 2 * v))))
    }

    pub(super) fn extra_edges(&self, pos: Pos, out: &mut Vec<(u32, f32)>) {
        if self.extra.axes.is_empty() && self.extra.links.is_empty() {
            return;
        }
        let mut candidates = Vec::new();
        self.extra_dependents(pos, &mut candidates);
        for id in candidates {
            let target = self.nodes[id as usize].pos;
            let ratio = if let Some(ratio) = self.extra_ratio(pos, target) {
                ratio
            } else if let Some(face) = self.forwarded_face(pos, sub(target, pos))
                && self
                    .part(pos)
                    .is_some_and(|part| part.shafts & face.bit() != 0)
                && self.nodes[id as usize].part.shafts & face.opposite().bit() != 0
            {
                1.0
            } else {
                continue;
            };
            if let Some(edge) = out.iter_mut().find(|edge| edge.0 == id) {
                edge.1 = ratio;
            } else {
                out.push((id, ratio));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn driver(axis: Axis, speed: f32) -> Part {
        Part {
            generated: speed,
            capacity: 16.0,
            ..Part::shaft(axis)
        }
    }

    fn link(offset: Pos, ratio: f32) -> Propagation {
        Propagation {
            channel: "test:gears",
            offset,
            ratio,
        }
    }

    fn settle(graph: &mut Kinetics) {
        let mut events = Vec::new();
        for _ in 0..3 {
            graph.advance();
            graph.solve(&mut events);
        }
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Event::Break { .. })),
            "{events:?}"
        );
    }

    #[test]
    fn crossing_has_two_independent_shafts_and_no_member_in_the_middle() {
        let mut graph = Kinetics::new();
        let west = [-1, 0, 0];
        let east = [1, 0, 0];
        let south = [0, 0, 1];
        graph.enable_forwarding();
        graph.set(west, driver(Axis::X, 16.0));
        graph.set(east, Part::gearbox(Axis::Y));
        graph.set([2, 0, 0], Part::shaft(Axis::X));
        graph.set([0, 0, -1], driver(Axis::Z, -24.0));
        graph.set(south, Part::shaft(Axis::Z));
        assert!(graph.forwarding_probes().contains(&[0; 3]));
        graph.set_forwarding([0; 3], [true, false, true]);
        settle(&mut graph);
        assert_eq!(graph.speed([0; 3]), None);
        assert_eq!(graph.speed(east), Some(16.0));
        assert_eq!(graph.source_facing(east), Some(Dir::West));
        assert_eq!(graph.speed([2, 0, 0]), Some(-16.0));
        assert_eq!(graph.speed(south), Some(-24.0));
        assert_eq!(graph.network_membership(west), Some((network_id(west), 3)));
        graph.set_forwarding([0; 3], [false, false, true]);
        settle(&mut graph);
        assert_eq!(graph.speed([2, 0, 0]), Some(0.0));
        assert_eq!(graph.speed(south), Some(-24.0));
        graph.set_forwarding([0; 3], [true, false, true]);
        settle(&mut graph);
        graph.remove(west);
        settle(&mut graph);
        assert_eq!(graph.speed(east), Some(0.0));
        graph.set(west, driver(Axis::Y, 8.0));
        settle(&mut graph);
        assert_eq!(graph.speed(east), Some(0.0));
    }

    #[test]
    fn gears_three_apart_run_both_ways_and_count_the_load_at_its_own_speed() {
        for (offset, ratio) in [([3, 0, 0], -5.0_f32), ([-3, 0, 0], -0.2), ([1, 1, 0], 1.0)] {
            let mut graph = Kinetics::new();
            let back = offset.map(|value| -value);
            graph.set(
                offset,
                Part {
                    impact: 2.0,
                    ..Part::shaft(Axis::Z)
                },
            );
            graph.set_propagation(offset, [link(back, ratio.recip())]);
            graph.set([0; 3], driver(Axis::Z, 20.0));
            graph.set_propagation([0; 3], [link(offset, ratio)]);
            settle(&mut graph);
            assert_eq!(graph.speed(offset), Some(20.0 * ratio));
            assert_eq!(
                graph.network_totals(offset),
                Some((40.0 * ratio.abs(), 320.0))
            );
            graph.set_propagation([0; 3], []);
            settle(&mut graph);
            assert_eq!(graph.speed(offset), Some(0.0));
            graph.set_propagation([0; 3], [link(offset, ratio)]);
            settle(&mut graph);
            assert_eq!(graph.speed(offset), Some(20.0 * ratio));
            graph.remove([0; 3]);
            graph.set([0; 3], driver(Axis::Z, 20.0));
            settle(&mut graph);
            assert_eq!(graph.speed(offset), Some(0.0));
        }
    }

    #[test]
    fn a_reopened_crossing_requires_the_forwarder_and_restores_the_load_only_once() {
        let mut original = Kinetics::new();
        let motor = [0; 3];
        let load = [2, 0, 0];
        let middle = [1, 0, 0];
        let parts = [
            (motor, driver(Axis::X, 16.0)),
            (
                load,
                Part {
                    impact: 2.0,
                    ..Part::shaft(Axis::X)
                },
            ),
        ];
        for (pos, part) in parts {
            original.set(pos, part);
        }
        original.set_forwarding(middle, [true; 3]);
        settle(&mut original);
        for connected in [true, false] {
            let mut graph = Kinetics::new();
            for (pos, part) in parts.into_iter().rev() {
                graph.set(pos, part);
                assert!(graph.restore_state(pos, original.saved_state(pos).unwrap()));
            }
            graph.set_forwarding(middle, [connected; 3]);
            settle(&mut graph);
            let speed = if connected { 16.0 } else { 0.0 };
            assert_eq!(graph.speed(load), Some(speed));
            assert_eq!(graph.network_totals(motor), Some((speed * 2.0, 256.0)));
        }
    }

    #[test]
    fn both_ends_must_agree_and_invalid_declarations_do_not_join() {
        let mut graph = Kinetics::new();
        let target = [3, 0, 0];
        graph.set([0; 3], driver(Axis::Z, 16.0));
        graph.set(target, Part::shaft(Axis::Z));
        graph.set_propagation(target, [link([-3, 0, 0], 0.2)]);
        for bad in [
            link(target, -5.0),
            link(target, f32::NAN),
            link(target, f32::INFINITY),
            link(target, 0.0),
            link([0; 3], 1.0),
            link([i32::MIN; 3], 1.0),
            Propagation {
                channel: "other:gears",
                ..link(target, 5.0)
            },
        ] {
            graph.set_propagation([0; 3], [bad]);
            settle(&mut graph);
            assert_eq!(graph.speed(target), Some(0.0));
        }
        graph.set_propagation([0; 3], [link(target, 5.0), link(target, -5.0)]);
        settle(&mut graph);
        assert_eq!(graph.speed(target), Some(80.0));
    }

    #[test]
    fn opening_a_forwarder_after_base_ticks_preserves_restored_network_without_flicker() {
        let mut original = Kinetics::new();
        let motor = [0, 0, 0];
        let middle = [1, 0, 0];
        let load = [2, 0, 0];
        let parts = [
            (motor, driver(Axis::X, 16.0)),
            (
                load,
                Part {
                    impact: 2.0,
                    ..Part::shaft(Axis::X)
                },
            ),
        ];
        for (pos, part) in parts {
            original.set(pos, part);
        }
        original.set_forwarding(middle, [true, false, true]);
        settle(&mut original);

        let mut reloaded = Kinetics::new();
        for (pos, part) in parts {
            reloaded.set(pos, part);
            assert!(reloaded.restore_state(pos, original.saved_state(pos).unwrap()));
        }
        reloaded.advance();
        reloaded.tick_registered_base(motor);
        reloaded.tick_registered_base(load);
        assert_eq!(reloaded.speed(load), Some(16.0));
        assert_eq!(reloaded.flicker_score(load), 0);

        reloaded.enable_forwarding();
        reloaded.set_forwarding(middle, [true, false, true]);
        assert_eq!(reloaded.speed(load), Some(16.0));
        assert_eq!(reloaded.flicker_score(load), 0);
        let mut events = Vec::new();
        reloaded.solve(&mut events);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::Speed { speed, .. } if *speed == 0.0)),
            "{events:?}"
        );
        assert_eq!(reloaded.speed(load), Some(16.0));
        assert_eq!(reloaded.flicker_score(load), 0);
        assert_eq!(reloaded.network_totals(motor), Some((32.0, 256.0)));
    }

    #[test]
    fn cross_chunk_reload_stops_driven_node_when_source_chunk_loads_without_forwarder_or_link() {
        // Case 1: Forwarder removed before the source chunk loads.
        let mut orig_fwd = Kinetics::new();
        let motor = [0, 0, 0];
        let middle = [1, 0, 0];
        let load = [2, 0, 0];
        let motor_part = driver(Axis::X, 16.0);
        let load_part = Part {
            impact: 2.0,
            ..Part::shaft(Axis::X)
        };
        orig_fwd.set(motor, motor_part);
        orig_fwd.set(load, load_part);
        orig_fwd.set_forwarding(middle, [true, false, false]);
        settle(&mut orig_fwd);

        let mut reloaded = Kinetics::new();
        reloaded.set(load, load_part);
        assert!(reloaded.restore_state(load, orig_fwd.saved_state(load).unwrap()));
        settle(&mut reloaded);
        assert_eq!(reloaded.speed(load), Some(16.0));
        assert!(
            !reloaded.has_dirty(),
            "a node awaiting its unloaded source re-solves nothing until the source loads"
        );

        // Source chunk loads later without the forwarder open.
        reloaded.set(motor, motor_part);
        assert!(reloaded.restore_state(motor, orig_fwd.saved_state(motor).unwrap()));
        settle(&mut reloaded);
        assert_eq!(reloaded.speed(load), Some(0.0));
        assert!(!reloaded.has_dirty());

        // Unloading a node waiting for its source stops tracking it.
        let mut unloaded = Kinetics::new();
        unloaded.set(load, load_part);
        assert!(unloaded.restore_state(load, orig_fwd.saved_state(load).unwrap()));
        settle(&mut unloaded);
        let id = unloaded.at[&load];
        let entry = (id, unloaded.nodes[id as usize].stamp);
        assert!(unloaded.extra.tracked.contains(&entry));
        unloaded.unload(load);
        assert!(!unloaded.extra.tracked.contains(&entry));
        // A part placed in its slot is a new incarnation; the old entry is passed over.
        unloaded.set(load, load_part);
        assert_eq!(unloaded.at[&load], id);
        settle(&mut unloaded);
        assert!(unloaded.extra.restored.is_empty() && unloaded.extra.tracked.is_empty());

        // Case 2: with_propagation link removed on the source before its chunk loads.
        let mut orig_link = Kinetics::new();
        let far_load = [20, 0, 0];
        orig_link.set(motor, driver(Axis::Z, 16.0));
        orig_link.set(far_load, Part::shaft(Axis::Z));
        orig_link.set_propagation(motor, [link([20, 0, 0], 2.0)]);
        orig_link.set_propagation(far_load, [link([-20, 0, 0], 0.5)]);
        settle(&mut orig_link);

        let mut reloaded_link = Kinetics::new();
        reloaded_link.set(far_load, Part::shaft(Axis::Z));
        assert!(reloaded_link.restore_state(far_load, orig_link.saved_state(far_load).unwrap()));
        reloaded_link.set_propagation(far_load, [link([-20, 0, 0], 0.5)]);
        settle(&mut reloaded_link);
        assert_eq!(reloaded_link.speed(far_load), Some(32.0));
        assert!(!reloaded_link.has_dirty());

        // Source chunk loads without its link.
        reloaded_link.set(motor, driver(Axis::Z, 16.0));
        assert!(reloaded_link.restore_state(motor, orig_link.saved_state(motor).unwrap()));
        settle(&mut reloaded_link);
        assert_eq!(reloaded_link.speed(far_load), Some(0.0));
        assert!(!reloaded_link.has_dirty());
    }

    #[test]
    fn probe_forwarders_skips_occupied_or_known_middles_and_deduplicates() {
        let mut graph = Kinetics::new();
        graph.enable_forwarding();
        graph.set([0, 0, 0], driver(Axis::X, 16.0));
        // Middle already has a part -> skipped.
        graph.set([1, 0, 0], Part::shaft(Axis::X));
        graph.set([2, 0, 0], Part::shaft(Axis::X));
        assert!(!graph.forwarding_probes().contains(&[1, 0, 0]));

        // Known forwarder middle -> skipped; new empty middle -> deduplicated.
        graph.set_forwarding([10, 0, 0], [true, false, false]);
        graph.set([9, 0, 0], driver(Axis::X, 16.0));
        graph.set([11, 0, 0], Part::shaft(Axis::X));
        assert!(!graph.forwarding_probes().contains(&[10, 0, 0]));

        graph.set([19, 0, 0], driver(Axis::X, 16.0));
        graph.set([21, 0, 0], Part::shaft(Axis::X));
        // Re-enabling / placing adjacent only yields [20, 0, 0] once.
        let probes = graph.forwarding_probes();
        assert_eq!(probes.iter().filter(|&&p| p == [20, 0, 0]).count(), 1);
    }

    /// A Y-axis gearbox at `[2, 0, 0]` driven from `[0, 0, 0]` through a forwarder at
    /// `[1, 0, 0]`, with shafts on its other three faces.
    fn gearbox_behind_a_forwarder() -> [(Pos, Part); 5] {
        [
            ([0, 0, 0], driver(Axis::X, 16.0)),
            ([2, 0, 0], Part::gearbox(Axis::Y)),
            ([3, 0, 0], Part::shaft(Axis::X)),
            ([2, 0, -1], Part::shaft(Axis::Z)),
            ([2, 0, 1], Part::shaft(Axis::Z)),
        ]
    }

    fn assert_gearbox_outputs(graph: &Kinetics, gearbox: Pos, speed: f32) {
        assert_eq!(graph.speed(gearbox), Some(speed));
        for (face, sign) in [
            (Dir::West, 1.0),
            (Dir::South, 1.0),
            (Dir::East, -1.0),
            (Dir::North, -1.0),
        ] {
            assert_eq!(
                graph.face_speed(gearbox, face),
                Some(sign * speed),
                "{face:?}"
            );
            let output = add(gearbox, face.offset());
            if graph.has_part(output) {
                assert_eq!(graph.speed(output), Some(sign * speed), "{face:?}");
            }
        }
    }

    #[test]
    fn sort_keeps_the_first_eight_and_says_why_the_others_are_ignored() {
        let declared = [
            link([3, 0, 0], 5.0),
            link([3, 0, 0], 0.2),
            link([0; 3], 1.0),
            link([65, 0, 0], 1.0),
            link([1, 0, 0], f32::INFINITY),
            link([1, 0, 0], 2e6),
            Propagation {
                channel: "",
                ..link([1, 0, 0], 1.0)
            },
            link([1, 0, 0], 1.0),
            link([2, 0, 0], 1.0),
        ];
        let (valid, ignored) = Propagation::sort(declared);
        assert_eq!(valid, [declared[0], declared[7]]);
        assert_eq!(
            Propagation::sort([link([1, 0, 0], f32::NAN)]).1[0].1,
            Ignored::Invalid
        );
        assert_eq!(
            ignored,
            [
                (declared[1], Ignored::SameOffset),
                (declared[2], Ignored::Invalid),
                (declared[3], Ignored::Invalid),
                (declared[4], Ignored::Invalid),
                (declared[5], Ignored::Invalid),
                (declared[6], Ignored::Invalid),
                (declared[8], Ignored::PastEighth),
            ]
        );
    }

    #[test]
    fn nearest_is_the_greatest_dot_product_first_of_equals() {
        assert_eq!(Dir::nearest([-3, 0, 0]), Dir::West);
        assert_eq!(Dir::nearest([0, 0, 64]), Dir::South);
        assert_eq!(Dir::nearest([2, -5, 1]), Dir::Down);
        // Ties go to the first in `Dir::ALL` (Down, Up, North, South, West, East).
        assert_eq!(Dir::nearest([1, 1, 0]), Dir::Up);
        assert_eq!(Dir::nearest([1, 0, -1]), Dir::North);
        assert_eq!(Dir::nearest([-1, -1, -1]), Dir::Down);
        assert_eq!(Dir::nearest([0; 3]), Dir::North);
        assert_eq!(Dir::nearest([i32::MIN, 0, i32::MAX]), Dir::West);
    }

    #[test]
    fn a_gearbox_driven_through_a_link_reverses_its_outputs_by_the_nearest_face() {
        // DirectionalShaftHalvesBlockEntity.getSourceFacing is Direction.getNearest of the
        // source's offset, whatever the distance: three blocks west is west.
        let mut graph = Kinetics::new();
        let motor = [-3, 0, 0];
        let gearbox = [0; 3];
        graph.set(motor, driver(Axis::Y, 16.0));
        graph.set(gearbox, Part::gearbox(Axis::Y));
        for face in [Dir::West, Dir::East, Dir::North, Dir::South] {
            graph.set(face.offset(), Part::shaft(face.axis()));
        }
        graph.set_propagation(motor, [link([3, 0, 0], 1.0)]);
        graph.set_propagation(gearbox, [link([-3, 0, 0], 1.0)]);
        settle(&mut graph);
        assert_eq!(graph.source_facing(gearbox), Some(Dir::West));
        assert_gearbox_outputs(&graph, gearbox, 16.0);
    }

    #[test]
    fn a_gearbox_behind_a_forwarder_survives_its_source_chunk_loading_late() {
        let parts = gearbox_behind_a_forwarder();
        let (motor, gearbox) = ([0, 0, 0], [2, 0, 0]);
        let middle = [1, 0, 0];
        let mut original = Kinetics::new();
        for (pos, part) in parts {
            original.set(pos, part);
        }
        original.set_forwarding(middle, [true, false, false]);
        settle(&mut original);
        assert_eq!(original.source_facing(gearbox), Some(Dir::West));
        assert_gearbox_outputs(&original, gearbox, 16.0);

        for forwarder in [true, false] {
            // The gearbox's chunk loads first: its source is two blocks away and not loaded, so
            // no forwarder is known yet. It keeps reversing its outputs by the nearest face.
            let mut reloaded = Kinetics::new();
            for &(pos, part) in &parts[1..] {
                reloaded.set(pos, part);
                assert!(reloaded.restore_state(pos, original.saved_state(pos).unwrap()));
            }
            settle(&mut reloaded);
            assert_eq!(reloaded.source_facing(gearbox), Some(Dir::West));
            assert_gearbox_outputs(&reloaded, gearbox, 16.0);

            // The source's chunk loads, with the forwarder still there or gone.
            reloaded.set(motor, parts[0].1);
            assert!(reloaded.restore_state(motor, original.saved_state(motor).unwrap()));
            reloaded.set_forwarding(middle, [forwarder, false, false]);
            settle(&mut reloaded);
            let speed = if forwarder { 16.0 } else { 0.0 };
            assert_gearbox_outputs(&reloaded, gearbox, speed);
            assert_eq!(reloaded.speed(motor), Some(16.0));
        }
    }

    #[test]
    fn source_facing_is_the_nearest_face_when_a_propagation_link_overrides_a_forwarder() {
        let mut graph = Kinetics::new();
        let motor = [0, 0, 0];
        let middle = [1, 0, 0];
        let load = [2, 0, 0];
        graph.set(motor, driver(Axis::X, 16.0));
        graph.set(load, Part::gearbox(Axis::Y));
        graph.set_forwarding(middle, [true, false, false]);
        graph.set_propagation(motor, [link([2, 0, 0], 2.0)]);
        graph.set_propagation(load, [link([-2, 0, 0], 0.5)]);
        settle(&mut graph);
        assert_eq!(graph.speed(load), Some(32.0));
        assert_eq!(graph.source_facing(load), Some(Dir::West));

        // Removing the link falls back to the forwarder: the same face.
        graph.set_propagation(motor, []);
        settle(&mut graph);
        assert_eq!(graph.speed(load), Some(16.0));
        assert_eq!(graph.source_facing(load), Some(Dir::West));
    }

    #[test]
    fn cycles_and_adjacent_propagation_links_behave_consistently() {
        // Consistent 3-node loop: A -> B (2.0) -> C (0.5) -> A (1.0).
        let a = [0, 0, 0];
        let b = [3, 0, 0];
        let c = [3, 3, 0];
        let mut ok = Kinetics::new();
        ok.set(a, driver(Axis::Z, 16.0));
        ok.set(b, Part::shaft(Axis::Z));
        ok.set(c, Part::shaft(Axis::Z));
        ok.set_propagation(a, [link([3, 0, 0], 2.0), link([3, 3, 0], 1.0)]);
        ok.set_propagation(b, [link([-3, 0, 0], 0.5), link([0, 3, 0], 0.5)]);
        ok.set_propagation(c, [link([0, -3, 0], 2.0), link([-3, -3, 0], 1.0)]);
        settle(&mut ok);
        assert_eq!(ok.speed(b), Some(32.0));
        assert_eq!(ok.speed(c), Some(16.0));

        // Conflicting loop: C -> A has ratio 2.0 instead of 1.0 -> Break.
        let mut conflict = Kinetics::new();
        conflict.set(a, driver(Axis::Z, 16.0));
        conflict.set(b, Part::shaft(Axis::Z));
        conflict.set(c, Part::shaft(Axis::Z));
        conflict.set_propagation(a, [link([3, 0, 0], 2.0), link([3, 3, 0], 0.5)]);
        conflict.set_propagation(b, [link([-3, 0, 0], 0.5), link([0, 3, 0], 0.5)]);
        conflict.set_propagation(c, [link([0, -3, 0], 2.0), link([-3, -3, 0], 2.0)]);
        let mut events = Vec::new();
        for _ in 0..3 {
            conflict.advance();
            conflict.solve(&mut events);
        }
        assert!(
            events.iter().any(|e| matches!(e, Event::Break { .. })),
            "{events:?}"
        );

        // Adjacent (distance == 1) link overrides ordinary meshing and checks on cross-chunk reload.
        let adj = [1, 0, 0];
        let mut adjacent = Kinetics::new();
        adjacent.set(a, driver(Axis::X, 16.0));
        adjacent.set(adj, Part::shaft(Axis::X));
        adjacent.set_propagation(a, [link([1, 0, 0], -3.0)]);
        adjacent.set_propagation(adj, [link([-1, 0, 0], -1.0 / 3.0)]);
        settle(&mut adjacent);
        assert_eq!(adjacent.speed(adj), Some(-48.0));

        // Adjacent non-shaft pair (parallel Z shafts at distance == 1) stops on cross-chunk reload if link is gone.
        let mut non_shaft = Kinetics::new();
        non_shaft.set(a, driver(Axis::Z, 16.0));
        non_shaft.set(adj, Part::shaft(Axis::Z));
        non_shaft.set_propagation(a, [link([1, 0, 0], 2.0)]);
        non_shaft.set_propagation(adj, [link([-1, 0, 0], 0.5)]);
        settle(&mut non_shaft);
        assert_eq!(non_shaft.speed(adj), Some(32.0));

        let mut reloaded = Kinetics::new();
        reloaded.set(adj, Part::shaft(Axis::Z));
        assert!(reloaded.restore_state(adj, non_shaft.saved_state(adj).unwrap()));
        reloaded.set_propagation(adj, [link([-1, 0, 0], 0.5)]);
        settle(&mut reloaded);
        assert_eq!(reloaded.speed(adj), Some(32.0));
        // Source loads without its link -> driven adjacent node stops.
        reloaded.set(a, driver(Axis::Z, 16.0));
        assert!(reloaded.restore_state(a, non_shaft.saved_state(a).unwrap()));
        settle(&mut reloaded);
        assert_eq!(reloaded.speed(adj), Some(0.0));
    }
}
