use super::*;

type Pos = [i32; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Propagation {
    pub channel: &'static str,
    pub offset: Pos,
    pub ratio: f32,
}

#[derive(Default)]
pub(super) struct Connections {
    pub links: HashMap<Pos, Vec<Propagation>>,
    pub forwarding: bool,
    probes: Vec<Pos>,
    pub axes: HashMap<Pos, [bool; 3]>,
    pub restored: Vec<(u32, u64)>,
}

impl Kinetics {
    pub(super) fn check_restored_connections(&mut self, events: &mut Vec<Event>) {
        for (id, stamp) in std::mem::take(&mut self.extra.restored) {
            let node = &self.nodes[id as usize];
            if !node.live || node.stamp != stamp || node.state.source.is_none() {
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
        let mut valid = Vec::new();
        for link in links.into_iter().take(8) {
            if link.offset == [0; 3]
                || link.channel.is_empty()
                || link.offset.iter().any(|value| value.unsigned_abs() > 64)
                || sub(add(pos, link.offset), pos) != link.offset
                || !(0.000001..=1_000_000.0).contains(&link.ratio.abs())
                || valid
                    .iter()
                    .any(|other: &Propagation| other.offset == link.offset)
            {
                continue;
            }
            valid.push(link);
        }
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
                && !self.extra.restored.contains(&(id, n.stamp))
            {
                self.extra.restored.push((id, n.stamp));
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
                    && !self.extra.probes.contains(&middle)
                {
                    self.extra.probes.push(middle);
                }
            }
        }
    }

    pub fn forwarding_probes(&mut self) -> Vec<Pos> {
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
        assert!(reloaded.has_dirty(), "restored node awaits unloaded source");

        // Source chunk loads later without the forwarder open.
        reloaded.set(motor, motor_part);
        assert!(reloaded.restore_state(motor, orig_fwd.saved_state(motor).unwrap()));
        settle(&mut reloaded);
        assert_eq!(reloaded.speed(load), Some(0.0));
        assert!(!reloaded.has_dirty());

        // Unloading a node waiting for its source also clears extra.restored.
        let mut unloaded = Kinetics::new();
        unloaded.set(load, load_part);
        assert!(unloaded.restore_state(load, orig_fwd.saved_state(load).unwrap()));
        settle(&mut unloaded);
        assert!(unloaded.has_dirty());
        unloaded.unload(load);
        assert!(!unloaded.has_dirty());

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
        assert!(reloaded_link.has_dirty());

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

    #[test]
    fn source_facing_returns_none_when_propagation_link_overrides_a_forwarder() {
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
        assert_eq!(graph.source_facing(load), None);

        // Removing the link falls back to the forwarder, which reports the face.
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
