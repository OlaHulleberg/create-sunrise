//! Create RotationPropagator and GeneratingKineticBlockEntity lifecycle.
use super::*;
impl Kinetics {
    /// RotationPropagator.getConnectedNeighbours, including non-ratio couplings.
    pub(super) fn get_connected_neighbours(&self, id: u32) -> Vec<u32> {
        let mut out = self.java_order(id);
        out.retain(|&(m, _)| self.nodes[m as usize].live);
        let (mut cs, mut pull) = (Vec::new(), Vec::new());
        self.couplings(id, &mut cs, &mut pull);
        pull.extend(cs.iter().flat_map(|c| {
            let _ = c.kind;
            [c.from, c.to]
        }));
        for m in pull {
            if m == id || !self.nodes[m as usize].live {
                continue;
            }
            if !out.iter().any(|&(n, _)| n == m) {
                out.push((m, 0.0));
            }
        }
        let pos = self.nodes[id as usize].pos;
        out.sort_by_key(|&(m, _)| {
            let o = sub(self.nodes[m as usize].pos, pos);
            if let Some(d) = Dir::from_offset(o) {
                d as i32
            } else if o.iter().all(|c| c.abs() <= 1) {
                6 + (o[2] + 1) * 9 + (o[1] + 1) * 3 + o[0] + 1
            } else {
                100
            }
        });
        out.into_iter().map(|(id, _)| id).collect()
    }

    /// RotationPropagator.getConveyedSpeed; controller connections depend on source.
    pub(super) fn get_conveyed_speed(&self, from: u32, to: u32) -> f32 {
        let a = &self.nodes[from as usize];
        let b = &self.nodes[to as usize];
        let controller = if controls(&a.part, &b.part) && b.pos == add(a.pos, [0, 1, 0]) {
            Some((a, b, false))
        } else if controls(&b.part, &a.part) && a.pos == add(b.pos, [0, 1, 0]) {
            Some((b, a, true))
        } else {
            None
        };
        if let Some((c, w, targeting)) = controller {
            let Some(Couple::Controller(target)) = c.part.couple else {
                unreachable!()
            };
            let desired = if target == 0.0 || (targeting && w.state.theoretical == 0.0) {
                0.0
            } else if c.state.source.is_none() {
                if targeting { target } else { 0.0 }
            } else if c.state.source == Some(w.pos) {
                if targeting {
                    target
                } else {
                    w.state.theoretical
                }
            } else if targeting {
                c.state.theoretical
            } else {
                target
            };
            let compare = if targeting {
                c.state.theoretical
            } else {
                w.state.theoretical
            };
            return if desired >= 0.0 && compare >= 0.0 {
                desired.max(compare)
            } else if desired < 0.0 && compare < 0.0 {
                desired.min(compare)
            } else {
                desired
            };
        }
        let offset = sub(b.pos, a.pos);
        if let Some(ratio) = self.extra_ratio(a.pos, b.pos) {
            return a.state.theoretical * ratio;
        }
        // RotationPropagator.getRotationSpeedModifier's axis connection.
        if let Some(d) = Dir::from_offset(offset).or_else(|| self.forwarded_face(a.pos, offset))
            && a.part.shafts & d.bit() != 0
            && b.part.shafts & d.opposite().bit() != 0
        {
            let output = a.part.rotation.modifier(self.source_facing(a.pos), d);
            let input = b
                .part
                .rotation
                .modifier(self.source_facing(b.pos), d.opposite());
            return if input == 0.0 {
                0.0
            } else {
                a.state.theoretical * output / input
            };
        }
        // RotationPropagator.getConveyedSpeed evaluates the directed modifier
        // from the live entities; a reverse edge is not its rounded reciprocal.
        let modifier = if self.far.get(&a.pos).is_some_and(|ps| ps.contains(&b.pos)) {
            1.0
        } else {
            super::ratio(&a.part, &b.part, sub(b.pos, a.pos))
        };
        a.state.theoretical * modifier
    }

    /// `setSpeed` followed by `onSpeedChanged` for a part whose `getSpeed()` was `before`.
    pub(super) fn change_speed_from(&mut self, id: u32, before: f32, speed: f32) {
        let changed = self.set_speed(id, speed);
        self.speed_changed(id, before, changed);
    }

    /// [`Self::change_speed_from`] by the source that takes the part over: its subclass hears of
    /// it (`onSpeedChanged`) at an unchanged speed too.
    fn give_speed(&mut self, id: u32, before: f32, speed: f32) {
        self.set_speed(id, speed);
        self.speed_changed(id, before, true);
    }

    /// KineticBlockEntity.setSpeed: the field alone, with no flicker and no callbacks.
    /// Returns whether the speed it holds or shows changed.
    pub(super) fn set_speed(&mut self, id: u32, speed: f32) -> bool {
        let n = &mut self.nodes[id as usize];
        let shown = if n.state.overstressed { 0.0 } else { speed };
        let changed = n.state.theoretical != speed || n.state.speed != shown;
        n.state.theoretical = speed;
        n.state.speed = shown;
        // KineticBlockEntity.setSpeed/onSpeedChanged do not enroll members.
        // switchToBlockState detaches while the old network id is still present.
        // Membership belongs to setNetwork/add and generator stress updates.
        if changed {
            self.mark_changed(id);
        }
        changed
    }

    /// KineticBlockEntity.onSpeedChanged: the flicker tally gains 5 when the speed started,
    /// stopped or turned round since `before`, and the subclass callbacks run.
    pub(super) fn speed_changed(&mut self, id: u32, before: f32, changed: bool) {
        let n = &self.nodes[id as usize];
        let shown = n.state.speed;
        self.add_flicker(id, flicker_gain(before, shown));
        let n = &self.nodes[id as usize];
        if changed {
            self.speed_notifications.push((n.pos, before, shown));
        }
        self.on_speed_changed(id, before);
    }

    /// The subclass's `onSpeedChanged(previousSpeed)` override, after the base callback: it runs
    /// at once, inside the propagation that changed the speed.
    pub(super) fn on_speed_changed(&mut self, id: u32, previous: f32) {
        let n = &self.nodes[id as usize];
        match n.part.speed_changed {
            SpeedChanged::Base => {}
            // StressGaugeBlockEntity.onSpeedChanged calls updateFromNetwork with its cached
            // totals and the live network size. This also clears networkDirty.
            SpeedChanged::StressGauge => {
                if n.state.speed != 0.0 && n.state.net.is_some() {
                    let (_, _, size) = self.networks.figures(n.state.net);
                    self.update_from_network(id, n.state.capacity, n.state.stress, size);
                }
            }
            SpeedChanged::Sequencer => self.sequencer_speed_changed(id, previous),
        }
    }

    /// KineticBlockEntity.removeSource; GeneratingKineticBlockEntity.removeSource.
    pub(super) fn remove_source(&mut self, id: u32) {
        let n = &mut self.nodes[id as usize];
        if n.state.source.is_some() && n.part.generated != 0.0 {
            n.state.reactivate_source = true;
            self.scheduler.reactivate_later(self.now, id, n.stamp);
        }
        let changed = n.state.seq.is_some() || n.state.overstressed;
        let before = n.state.speed;
        let moved = self.set_speed(id, 0.0);
        self.nodes[id as usize].state.source = None;
        self.set_network(id, None);
        self.nodes[id as usize].state.seq = None;
        self.speed_changed(id, before, moved);
        if changed {
            self.mark_changed(id);
        }
    }

    /// KineticBlockEntity.setSource copies the network and sequence context.
    pub(super) fn set_source(&mut self, id: u32, source: u32) {
        if !self.nodes[source as usize].live {
            self.remove_source(id);
            return;
        }
        let net = self.nodes[source as usize].state.net;
        let seq = self.nodes[source as usize].state.seq;
        let speed = self.nodes[source as usize].state.speed;
        let location = self.nodes[source as usize].pos;
        let n = &mut self.nodes[id as usize];
        if n.state.source != Some(location) {
            self.saved_dirty.insert(n.pos);
        }
        n.state.source = Some(location);
        let old_seq = n.state.seq;
        if matches!(n.part.context, super::SequenceContextSource::Inherited) {
            n.state.seq = seq;
        }
        if speed.abs() >= n.part.generated.abs() {
            n.state.reactivate_source = false;
        }
        if old_seq != n.state.seq {
            self.mark_changed(id);
        }
        self.set_network(id, net);
    }

    /// RotationPropagator.propagateMissingSource, breadth first, then first surviving source.
    pub(super) fn propagate_missing_source(&mut self, start: u32, events: &mut Vec<Event>) {
        let missing = self.nodes[start as usize].state.source;
        let mut frontier = std::collections::VecDeque::from([start]);
        let mut candidates = Vec::new();
        while let Some(id) = frontier.pop_front() {
            if !self.nodes[id as usize].live {
                continue;
            }
            self.remove_source(id);
            for m in self.get_connected_neighbours(id) {
                let n = &self.nodes[m as usize];
                if Some(self.nodes[m as usize].pos) == missing || n.state.source.is_none() {
                    continue;
                }
                if n.state.source != Some(self.nodes[id as usize].pos) {
                    candidates.push(m);
                    continue;
                }
                if n.part.generated != 0.0 {
                    candidates.push(m);
                }
                frontier.push_back(m);
            }
        }
        for id in candidates {
            let n = &self.nodes[id as usize];
            if n.state.source.is_some() || n.part.generated != 0.0 {
                self.propagate_new_source(id, events);
                break;
            }
        }
    }

    /// RotationPropagator.handleRemoved checks source references even across disconnected faces.
    pub(super) fn handle_removed(&mut self, id: u32, events: &mut Vec<Event>) {
        if self.nodes[id as usize].state.theoretical == 0.0 {
            return;
        }
        self.drop_dependents(id, events);
    }

    /// The parts that turn by `id` lose their source.
    fn drop_dependents(&mut self, id: u32, events: &mut Vec<Event>) {
        let removed = self.nodes[id as usize].pos;
        // Java collects the positions once and reads each entity's source at its own turn,
        // after the earlier dependents' propagateMissingSource calls.
        for m in self.potential_neighbours(id) {
            if self.nodes[m as usize].live && self.nodes[m as usize].state.source == Some(removed) {
                self.propagate_missing_source(m, events);
            }
        }
    }

    /// The parts at RotationPropagator.getPotentialNeighbourLocations.
    fn potential_neighbours(&self, id: u32) -> Vec<u32> {
        let n = &self.nodes[id as usize];
        let mut potential = Vec::new();
        for o in neighbour_offsets(&n.part) {
            potential.extend(self.at.get(&add(n.pos, o)));
        }
        for pos in self.far.get(&n.pos).into_iter().flatten() {
            potential.extend(self.at.get(pos));
        }
        self.extra_dependents(n.pos, &mut potential);
        potential
    }

    /// Before anything attaches to the parts read since: a column written before a line turned round
    /// or changed its speed, beside one written after. Create would break a part where the two meet.
    /// What turns by a part of another column takes the speed that one gives it, with the figures of
    /// its network, as if both had been written at once. In one save the two always agree.
    pub(super) fn join_moments(&mut self, events: &mut Vec<Event>) {
        let mut rebased = Vec::new();
        for (id, stamp) in std::mem::take(&mut self.came) {
            let n = &self.nodes[id as usize];
            if !n.live || n.stamp != stamp || n.state.theoretical == 0.0 {
                continue;
            }
            let mut pairs: Vec<(u32, u32)> = Vec::new();
            pairs.extend(self.resolve_source(n.state.source).map(|s| (s, id)));
            if [0, 15].contains(&(n.pos[0] & 15)) || [0, 15].contains(&(n.pos[2] & 15)) {
                let turned = self.potential_neighbours(id).into_iter();
                pairs.extend(turned.filter(|m| *m != id).map(|m| (id, m)));
            }
            for (source, id) in pairs {
                if !self.of_other_moments(source, id) {
                    continue;
                }
                if self.nodes[source as usize].state.source == Some(self.nodes[id as usize].pos) {
                    // Each says the other turns it: neither does.
                    self.propagate_missing_source(id, events);
                    self.propagate_missing_source(source, events);
                } else if self.follow_source(source, id)
                    && self.nodes[source as usize].state.lifecycle.is_new()
                {
                    rebased.push(source);
                }
            }
        }
        for source in rebased {
            let state = &self.nodes[source as usize].state;
            let (stress, capacity) = (state.stress, state.capacity);
            let (net, size) = (state.net, state.network_size);
            self.networks
                .rebase(net, stress, capacity, size, &self.nodes);
        }
    }

    /// Whether `id` turns by `source`, in another column, and not as that one turns it.
    fn of_other_moments(&self, source: u32, id: u32) -> bool {
        let (s, n) = (&self.nodes[source as usize], &self.nodes[id as usize]);
        let column = |p: [i32; 3]| (p[0] >> 4, p[2] >> 4);
        if n.state.source != Some(s.pos) || column(s.pos) == column(n.pos) {
            return false;
        }
        let from_disk = n.load_origin == LoadOrigin::Saved && s.load_origin != LoadOrigin::Legacy;
        let turning = s.state.theoretical != 0.0 && n.state.theoretical != 0.0;
        from_disk && s.live && n.live && turning && self.gives_another_speed(source, id)
    }

    fn gives_another_speed(&self, source: u32, id: u32) -> bool {
        let speed = self.nodes[id as usize].state.theoretical;
        let given = self.get_conveyed_speed(source, id);
        given != 0.0 && (given - speed).abs() > speed.abs() / 65536.0 + 1e-4
    }

    /// `id` and all that turns by it take the speeds that `source` gives them. Whether any had had
    /// its first tick.
    fn follow_source(&mut self, source: u32, id: u32) -> bool {
        let mut seen = HashSet::from([source]);
        let mut queue = std::collections::VecDeque::from([(source, id)]);
        let mut ticked = false;
        while let Some((source, id)) = queue.pop_front() {
            if !seen.insert(id) {
                continue;
            }
            let state = &self.nodes[source as usize].state;
            let (net, seq) = (state.net, state.seq);
            let figures = (state.stress, state.capacity, state.network_size);
            let overstressed = state.overstressed;
            let given = self.get_conveyed_speed(source, id);
            let n = &mut self.nodes[id as usize];
            let before = n.state.speed;
            if matches!(n.part.context, super::SequenceContextSource::Inherited) {
                n.state.seq = seq;
            }
            if n.state.lifecycle.is_new() {
                n.state.net = net;
                (n.state.stress, n.state.capacity, n.state.network_size) = figures;
                n.state.overstressed = overstressed;
                self.set_speed(id, given);
            } else {
                ticked = true;
                self.set_network(id, net);
                self.change_speed_from(id, before, given);
                // It attaches again, for the speed limit.
                self.nodes[id as usize].state.update_speed = true;
                self.dirty.push(id);
            }
            // The totals have it at its new speed, and what generates looks whether it is faster
            // or driven against its direction, as after any other change.
            self.networks.mark_entity_dirty(id, &self.nodes);
            let n = &mut self.nodes[id as usize];
            if n.part.generated != 0.0 {
                n.state.reactivate_source = true;
                self.scheduler.reactivate_later(self.now, id, n.stamp);
            }
            self.mark_changed(id);
            let pos = self.nodes[id as usize].pos;
            for m in self.potential_neighbours(id) {
                let n = &self.nodes[m as usize];
                let follows = n.live && n.state.source == Some(pos);
                if follows
                    && n.load_origin != LoadOrigin::Legacy
                    && n.state.theoretical != 0.0
                    && self.get_conveyed_speed(id, m) != 0.0
                {
                    queue.push_back((id, m));
                }
            }
        }
        ticked
    }

    /// Before the first `attachKinetics` of `id`, loaded with its saved state. Its column and its
    /// source's may have been written before and after the source stopped. Attached first, the one
    /// at rest would take its speed back from the part it once turned, and the two would hold each
    /// other up; `validateKinetics` sees neither, so what it would clear goes here. So does a pair
    /// saved like that.
    pub(super) fn leave_stopped_source(&mut self, id: u32, events: &mut Vec<Event>) {
        let n = &self.nodes[id as usize];
        if n.load_origin != LoadOrigin::Saved {
            return;
        }
        if n.state.theoretical == 0.0 {
            if !n.state.saved_waiting {
                self.drop_dependents(id, events);
            }
            return;
        }
        let Some(at) = n.state.source else {
            return;
        };
        let Some(source) = self.resolve_source(n.state.source) else {
            // Its source went before this was read, or before its column was last written.
            if self.is_column_loaded(at[0] >> 4, at[2] >> 4) {
                self.propagate_missing_source(id, events);
            }
            return;
        };
        let s = &self.nodes[source as usize];
        if !s.live || s.load_origin != LoadOrigin::Saved {
            return;
        }
        let each_other = s.state.source == Some(n.pos) && self.generator_gone(n.state.net);
        if each_other || s.state.theoretical == 0.0 && !s.state.saved_waiting {
            self.propagate_missing_source(id, events);
        }
        if each_other {
            self.propagate_missing_source(source, events);
        }
    }

    /// Whether nothing generates where network `net` started, in a loaded column.
    fn generator_gone(&self, net: Option<i64>) -> bool {
        let Some(at) = net.map(network_pos) else {
            return true;
        };
        match self.resolve_source(Some(at)) {
            Some(g) => self.nodes[g as usize].part.generated == 0.0,
            None => self.is_column_loaded(at[0] >> 4, at[2] >> 4),
        }
    }

    /// RotationPropagator.propagateNewSource. Explicit frames preserve Java's recursive order.
    pub(super) fn propagate_new_source(&mut self, start: u32, events: &mut Vec<Event>) {
        if !self.came.is_empty() {
            self.join_moments(events);
        }
        let mut stack = vec![(start, self.get_connected_neighbours(start), 0usize)];
        while let Some((id, neighbours, next)) = stack.last_mut() {
            if *next == neighbours.len() {
                stack.pop();
                continue;
            }
            let cur = *id;
            let m = neighbours[*next];
            *next += 1;
            let current = self.nodes[cur as usize].state.theoretical;
            let other = self.nodes[m as usize].state.theoretical;
            let new = self.get_conveyed_speed(cur, m);
            let opposite = self.get_conveyed_speed(m, cur);
            if new == 0.0 && opposite == 0.0 {
                continue;
            }
            if new.abs() > MAX_SPEED
                || opposite.abs() > MAX_SPEED
                || self.flicker_score_of(cur) > MAX_FLICKER_SCORE
                || (new != 0.0 && other != 0.0 && new.signum() != other.signum())
            {
                let pos = self.nodes[cur as usize].pos;
                if self.nodes[cur as usize].live {
                    events.push(Event::Break { pos });
                    self.remove(pos);
                }
                stack.pop();
                continue;
            }
            if opposite.abs() > current.abs() {
                // `prevSpeed = getSpeed()` is read before setSource, which may leave an
                // overstressed network and so change the speed it shows.
                let before = self.nodes[cur as usize].state.speed;
                self.set_source(cur, m);
                let conveyed = self.get_conveyed_speed(m, cur);
                self.give_speed(cur, before, conveyed);
                *stack.last_mut().unwrap() = (cur, self.get_connected_neighbours(cur), 0);
                continue;
            }
            if new.abs() >= other.abs() {
                if self.nodes[cur as usize].state.net.is_none()
                    || self.nodes[cur as usize].state.net == self.nodes[m as usize].state.net
                {
                    if new.abs() > other.abs() + other.abs() / 256.0 / 256.0 {
                        let pos = self.nodes[cur as usize].pos;
                        if self.nodes[cur as usize].live {
                            events.push(Event::Break { pos });
                            self.remove(pos);
                        }
                    }
                    continue;
                }
                if self.nodes[cur as usize].state.source == Some(self.nodes[m as usize].pos) {
                    self.remove_source(cur);
                }
            } else if (other - new).abs() <= 1e-4 {
                continue;
            }
            let before = self.nodes[m as usize].state.speed;
            if new.abs() >= other.abs() {
                self.set_source(m, cur);
                let conveyed = self.get_conveyed_speed(cur, m);
                self.give_speed(m, before, conveyed);
            } else {
                self.give_speed(m, before, new);
                self.set_source(m, cur);
            }
            stack.push((m, self.get_connected_neighbours(m), 0));
        }
    }

    /// KineticBlockEntity.attachKinetics: `updateSpeed` is cleared, then handleAdded propagates.
    pub(super) fn attach_kinetics(&mut self, id: u32, events: &mut Vec<Event>) {
        self.nodes[id as usize].state.update_speed = false;
        // attachKinetics changes the serialized NeedsSpeedUpdate flag, even at rest.
        self.saved_dirty.insert(self.nodes[id as usize].pos);
        self.propagate_new_source(id, events);
    }

    /// GeneratingKineticBlockEntity.updateGeneratedRotation / applyNewSpeed.
    pub(super) fn update_generated_rotation(&mut self, id: u32, events: &mut Vec<Event>) {
        let n = &self.nodes[id as usize];
        let (prev, generated, source) = (n.state.theoretical, n.part.generated, n.state.source);
        if prev != generated {
            self.apply_new_speed(id, prev, generated, source, events);
        }
        // destroyBlock does not unwind updateGeneratedRotation: the retained
        // generator still updates its network after applyNewSpeed destroys it.
        self.update_network_figures(id);
        // `onSpeedChanged(prevSpeed)` runs once, after the propagation and the stress
        // update: the flicker tally the propagation read did not yet hold its +5.
        let changed = prev != self.nodes[id as usize].state.theoretical;
        self.speed_changed(id, prev, changed);
    }

    /// The tail of GeneratingKineticBlockEntity.updateGeneratedRotation: the part's capacity
    /// (`updateCapacityFor`, none while it generates nothing) and impact (`updateStressFor`)
    /// into its network, each synced at once. Nothing for a part without a network.
    pub(super) fn update_network_figures(&mut self, id: u32) {
        let n = &self.nodes[id as usize];
        let net = n.state.net;
        if net.is_none() {
            return;
        }
        let generated = n.part.generated;
        let capacity = if generated == 0.0 {
            0.0
        } else {
            n.part.capacity
        };
        let impact = n.part.impact;
        // GeneratingKineticBlockEntity.updateGeneratedRotation calculates these
        // contributions before passing them to the network.
        if generated != 0.0 {
            self.nodes[id as usize].calculate_added_stress_capacity();
        }
        self.nodes[id as usize].calculate_stress_applied();
        let network = self.networks.get_or_create_network_for(net);
        network.update_capacity_for(id, capacity, &self.nodes);
        let sync = network.update_capacity(&self.nodes);
        self.sync_network(sync);
        let network = self.networks.get_or_create_network_for(net);
        network.update_stress_for(id, impact, &self.nodes);
        let sync = network.update_stress(&self.nodes);
        self.sync_network(sync);
        // updateGeneratedRotation updates the figures synchronously. It does
        // not set networkDirty: later addSilently calls must not trigger a sync.
    }

    /// GeneratingKineticBlockEntity.applyNewSpeed: stop, start, overpower, or reapply, with
    /// `setSpeed` alone (`updateGeneratedRotation` calls `onSpeedChanged` afterwards).
    fn apply_new_speed(
        &mut self,
        id: u32,
        prev: f32,
        generated: f32,
        source: Option<[i32; 3]>,
        events: &mut Vec<Event>,
    ) {
        if generated == 0.0 {
            if source.is_some() {
                return;
            }
            self.handle_removed(id, events);
            self.set_speed(id, 0.0);
            self.set_network(id, None);
        } else if prev == 0.0 {
            self.set_speed(id, generated);
            self.set_network(id, Some(network_id(self.nodes[id as usize].pos)));
            self.attach_kinetics(id, events);
        } else if source.is_some() && prev.abs() >= generated.abs() {
            if prev.signum() != generated.signum() {
                let pos = self.nodes[id as usize].pos;
                events.push(Event::Break { pos });
                self.remove(pos);
            }
        } else {
            self.handle_removed(id, events);
            self.set_speed(id, generated);
            // applyNewSpeed only creates an identity when overpowering a source.
            // Reapplying an independent generator retains its current network.
            if source.is_some() {
                self.nodes[id as usize].state.source = None;
                self.set_network(id, Some(network_id(self.nodes[id as usize].pos)));
            }
            self.attach_kinetics(id, events);
        }
    }
}
