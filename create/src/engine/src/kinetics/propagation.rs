//! Create RotationPropagator and GeneratingKineticBlockEntity lifecycle.
use super::*;
use std::collections::HashSet;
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
            let net = n.state.net;
            self.networks.touch(net);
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
        self.leave_unread(id);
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
            if self.turns_by_gone(id, &HashSet::new()) {
                self.let_go_of_claim(id);
                continue;
            }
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

    /// Generator `id` drives nothing any more: what is left in its network turned by it through a
    /// column that isn't loaded.
    pub(super) fn leave_network_of(&mut self, id: u32) {
        let state = &self.nodes[id as usize].state;
        let net = network_id(self.nodes[id as usize].pos);
        if state.source.is_some() || state.net != Some(net) {
            return;
        }
        let gone = |m: &u32| {
            let source = self.nodes[*m as usize].state.source;
            source.is_some_and(|at| !self.is_column_loaded(at[0] >> 4, at[2] >> 4))
        };
        let left: Vec<u32> = self
            .networks
            .members(Some(net), &self.nodes)
            .filter(gone)
            .collect();
        for m in left {
            self.let_go(m);
        }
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

    /// Before anything attaches to the parts read since: what turns by a part of another column
    /// was written at another moment than that one may be in now. Create takes both as they are, and
    /// a part at rest then takes its speed back from the one it once turned, or breaks where the
    /// two meet. Here a part keeps its speed only as long as what it turns by gives it one: it
    /// stops where that stands, went or is cut off, and takes the speed that it gives otherwise.
    /// What stopped attaches again on its next tick, as a part just placed.
    pub(super) fn join_moments(&mut self, ticking: bool) {
        let mut came = std::mem::take(&mut self.came);
        came.append(&mut self.look_again);
        came.retain(|&(id, stamp)| self.is_part(id, stamp));
        self.note_returning(&came);
        let mut held: Vec<u32> = came.iter().map(|&(id, _)| id).collect();
        held.retain(|&id| self.nodes[id as usize].state.source.is_some());
        for &id in &held {
            if !self.source_turns(id, ticking) {
                self.let_go(id);
            }
        }
        // What turned it through a column that isn't loaded may be a part here that stands now.
        let none = HashSet::new();
        for &id in &held {
            let source = self.nodes[id as usize].state.source;
            let away = source.is_some_and(|at| !self.at.contains_key(&at));
            if away && self.turns_by_gone(id, &none) {
                self.let_go(id);
            }
        }
        self.let_go_of_rings(&held);
        for &id in &held {
            let source = self.nodes[id as usize].state.source;
            if let Some(source) = self.resolve_source(source)
                && self.of_other_moments(source, id)
            {
                self.follow_source(source, id);
            }
        }
    }

    fn is_part(&self, id: u32, stamp: u64) -> bool {
        let n = &self.nodes[id as usize];
        n.live && n.stamp == stamp && n.load_origin != LoadOrigin::Legacy
    }

    /// Whether what `id` turns may be in another column.
    fn reaches_other_columns(&self, id: u32) -> bool {
        let pos = self.nodes[id as usize].pos;
        [pos[0], pos[2]].iter().any(|c| [0, 15].contains(&(c & 15)))
            || self.far.contains_key(&pos)
            || self.extra.links.contains_key(&pos)
            || !self.extra.axes.is_empty()
    }

    /// The networks `came` were read in, and which of them run here: those have their totals due.
    fn note_returning(&mut self, came: &[(u32, u64)]) {
        for &at in came {
            if let Some(net) = self.nodes[at.0 as usize].state.net
                && !self.returned.contains_key(&net)
            {
                let runs = self.networks.runs(net, &self.nodes);
                self.returned
                    .insert(net, (at, runs, self.networks.knows(net)));
            }
        }
        self.returning.extend(came);
    }

    /// After the walk: the totals of the networks that parts came back to. Their columns may have
    /// been written at other moments than the figures that count them.
    pub(super) fn settle_returning(&mut self) {
        // The member that was to do it may have left since.
        for net in std::mem::take(&mut self.telling) {
            if self.networks.is_untold(net, &self.nodes) {
                self.recount(net);
            }
        }
        for at in std::mem::take(&mut self.returning) {
            let n = &self.nodes[at.0 as usize];
            if self.is_part(at.0, at.1)
                && let Some(net) = n.state.net
            {
                let shown = (n.state.stress, n.state.capacity, n.state.network_size);
                let off = shown != self.networks.figures(Some(net));
                self.returned.entry(net).or_insert((at, false, false)).2 |= off;
            }
        }
        for (net, (at, due, off)) in std::mem::take(&mut self.returned) {
            if due {
                self.recount(net);
            }
            self.open.entry(net).or_insert((at, false)).1 |= off;
            self.columns_came = true;
        }
        self.settle_unloaded();
        if !std::mem::take(&mut self.columns_came) {
            return;
        }
        let mut open = std::mem::take(&mut self.open);
        open.retain(|&net, (at, off)| {
            if !*off && !self.networks.has_unloaded(net) {
                return false;
            }
            if self.is_part(at.0, at.1)
                && self.nodes[at.0 as usize].state.net == Some(net)
                && self.goes_on_unloaded(at.0)
            {
                return true;
            }
            let mut members = self.networks.members(Some(net), &self.nodes);
            if let Some(id) = members.find(|&id| self.goes_on_unloaded(id)) {
                *at = (id, self.nodes[id as usize].stamp);
                return true;
            }
            drop(members);
            self.networks.all_loaded(net);
            self.recount(net);
            false
        });
        self.open = open;
    }

    /// The unloaded share of the networks that changed since the last walk: none once nothing here
    /// joins them to what isn't loaded, and for the speed they turn at now.
    pub(super) fn settle_unloaded(&mut self) {
        for net in self.networks.take_touched() {
            if !self.networks.runs(net, &self.nodes) {
                continue;
            }
            let border = self.networks.border(net, &self.nodes);
            if border.is_some_and(|id| self.goes_on_unloaded(id)) {
                if self.networks.follow_border(net, &self.nodes) {
                    self.recount(net);
                }
                continue;
            }
            let mut members = self.networks.members(Some(net), &self.nodes);
            let found = members.find(|&id| self.goes_on_unloaded(id));
            drop(members);
            if let Some(id) = found {
                self.networks.set_border(net, id, &self.nodes);
            } else {
                self.networks.all_loaded(net);
                self.recount(net);
            }
        }
    }

    /// Network `net` adds up its totals again and tells all its members, at one's next tick.
    fn recount(&mut self, net: i64) {
        self.networks.recount(net, &mut self.nodes);
        self.telling.push(net);
    }

    /// Whether what `id` joins may be in a column that isn't loaded.
    fn goes_on_unloaded(&self, id: u32) -> bool {
        let n = &self.nodes[id as usize];
        let away = |p: [i32; 3]| !self.is_column_loaded(p[0] >> 4, p[2] >> 4);
        let joins =
            |o: &[i32; 3]| Dir::from_offset(*o).is_none_or(|d| self.can_connect_along(id, d));
        let mut next = neighbour_offsets(&n.part).filter(joins);
        self.reaches_other_columns(id)
            && (next.any(|o| away(add(n.pos, o)))
                || self.far.get(&n.pos).into_iter().flatten().any(|p| away(*p))
                || self.extra_goes_on(n.pos, away))
    }

    /// Whether what `id` turns by still gives it a speed, as far as that is loaded.
    fn source_turns(&mut self, id: u32, ticking: bool) -> bool {
        let n = &self.nodes[id as usize];
        let (pos, stamp) = (n.pos, n.stamp);
        let Some(at) = n.state.source else {
            return true;
        };
        let Some(source) = self.resolve_source(n.state.source) else {
            if !self.is_column_loaded(at[0] >> 4, at[2] >> 4) {
                self.awaiting.entry(column(at)).or_default().insert(pos);
            } else if ticking {
                return false;
            } else {
                // The rest of its column may not have been read yet.
                self.look_again.push((id, stamp));
            }
            return true;
        };
        let s = &self.nodes[source as usize];
        if s.load_origin == LoadOrigin::Legacy {
            return true;
        }
        if s.state.theoretical == 0.0 {
            let waits = s.state.lifecycle.is_new() && s.state.saved_waiting;
            if waits {
                self.look_again.push((id, stamp));
            }
            return waits;
        }
        // What joins two parts further apart may not be known yet (`check_restored_connections`).
        self.extra.tracked(id, stamp) || self.get_conveyed_speed(source, id) != 0.0
    }

    /// What `id` turns by, up to the part that turns by one that isn't loaded, stands.
    fn let_go_of_claim(&mut self, mut id: u32) {
        while let Some(source) = self.resolve_source(self.nodes[id as usize].state.source) {
            id = source;
        }
        self.let_go(id);
    }

    /// `id` and all that turns by it stand, until each attaches again on its next tick.
    pub(super) fn let_go(&mut self, id: u32) {
        let mut queue = std::collections::VecDeque::from([id]);
        while let Some(id) = queue.pop_front() {
            let pos = self.nodes[id as usize].pos;
            if self.nodes[id as usize].state.source.is_none() {
                continue;
            }
            queue.extend(self.potential_neighbours(id).into_iter().filter(|&m| {
                let n = &self.nodes[m as usize];
                n.live && n.state.source == Some(pos) && n.load_origin != LoadOrigin::Legacy
            }));
            self.remove_source(id);
            // One that was no member yet still has them as it was saved.
            let state = &mut self.nodes[id as usize].state;
            (state.stress, state.capacity, state.network_size) = (0.0, 0.0, 0);
            state.overstressed = false;
            state.update_speed = true;
            self.dirty.push(id);
        }
    }

    /// Parts that turn each other in a ring, with nothing that drives them: a loop's columns may
    /// have been written before and after it was driven the other way round.
    fn let_go_of_rings(&mut self, held: &[u32]) {
        let (mut last, mut seen) = std::mem::take(&mut self.walks);
        if last > u32::MAX - held.len() as u32 {
            (last, seen) = (0, Vec::new());
        }
        seen.resize(self.nodes.len(), 0);
        let before = last;
        for &start in held {
            last += 1;
            let mut id = start;
            loop {
                match std::mem::replace(&mut seen[id as usize], last) {
                    earlier if earlier <= before => {}
                    earlier if earlier == last => {
                        let net = self.nodes[id as usize].state.net.map(network_pos);
                        if net.is_none_or(|at| self.is_column_loaded(at[0] >> 4, at[2] >> 4)) {
                            self.let_go(id);
                        } else {
                            self.rings.push((id, self.nodes[id as usize].stamp));
                        }
                        break;
                    }
                    _ => break,
                }
                match self.resolve_source(self.nodes[id as usize].state.source) {
                    Some(source) => id = source,
                    None => break,
                }
            }
        }
        self.walks = (last, seen);
    }

    /// Whether `id` turns by `source`, in another column, and not as that one turns it.
    fn of_other_moments(&self, source: u32, id: u32) -> bool {
        let (s, n) = (&self.nodes[source as usize], &self.nodes[id as usize]);
        if n.state.source != Some(s.pos) || column(s.pos) == column(n.pos) {
            return false;
        }
        let read = n.load_origin != LoadOrigin::Legacy && s.load_origin != LoadOrigin::Legacy;
        let turning = s.state.theoretical != 0.0 && n.state.theoretical != 0.0;
        read && turning && (s.state.net != n.state.net || self.gives_another_speed(source, id))
    }

    fn gives_another_speed(&self, source: u32, id: u32) -> bool {
        let speed = self.nodes[id as usize].state.theoretical;
        let given = self.get_conveyed_speed(source, id);
        given != 0.0 && (given - speed).abs() > speed.abs() / 65536.0 + 1e-4
    }

    /// `id` and all that turns by it take the speeds that `source` gives them.
    fn follow_source(&mut self, source: u32, id: u32) {
        let mut seen = HashSet::from([source]);
        let mut queue = std::collections::VecDeque::from([(source, id)]);
        while let Some((source, id)) = queue.pop_front() {
            if !seen.insert(id) {
                continue;
            }
            let state = &self.nodes[source as usize].state;
            let (net, seq) = (state.net, state.seq);
            let figures = (state.stress, state.capacity, state.network_size);
            let overstressed = state.overstressed;
            let given = self.get_conveyed_speed(source, id);
            if given.abs() > self.rules.max_speed {
                // `source` breaks as it attaches again, and what it turned stands.
                self.let_go(id);
                self.nodes[source as usize].state.update_speed = true;
                self.dirty.push(source);
                continue;
            }
            self.leave_unread(id);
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
    }

    /// Which of two parts that disagree has its speed from a column that isn't loaded, though what
    /// drives it is: that turns the other, or is gone. Create breaks one of them, or lets it drive
    /// the rest.
    fn out_of_date(&self, a: u32, b: u32) -> Option<u32> {
        let net = |id: u32| self.nodes[id as usize].state.net;
        let late = |id: u32, other: u32| {
            if self.turns_by_gone(id, &self.turned_by(other)) {
                return true;
            }
            let known = net(id) == net(other) && !self.waits_for_column(other)
                || self.generator_gone(net(id));
            known && self.waits_for_column(id)
        };
        if late(a, b) {
            Some(a)
        } else {
            late(b, a).then_some(b)
        }
    }

    /// Whether what `id` turns by goes through a column that isn't loaded and back to a part here
    /// that stands or went, in a circle, or to one of `known`.
    fn turns_by_gone(&self, id: u32, known: &HashSet<[i32; 3]>) -> bool {
        let mut at = self.nodes[id as usize].pos;
        let mut left = false;
        let mut seen = HashSet::new();
        while seen.insert(at) {
            let source = if let Some(&id) = self.at.get(&at) {
                let state = &self.nodes[id as usize].state;
                if state.theoretical == 0.0 || left && known.contains(&at) {
                    return left;
                }
                state.source
            } else if let Some(source) = self.away.get(&at) {
                left = true;
                if source.is_none() {
                    return true;
                }
                *source
            } else {
                return left && self.is_column_loaded(at[0] >> 4, at[2] >> 4);
            };
            let Some(source) = source else {
                return false;
            };
            at = source;
        }
        left
    }

    /// What `id` turns by, as far as it is loaded.
    fn turned_by(&self, id: u32) -> HashSet<[i32; 3]> {
        let mut by = HashSet::new();
        let mut next = Some(id);
        while let Some(id) = next {
            let n = &self.nodes[id as usize];
            next = if by.insert(n.pos) {
                self.resolve_source(n.state.source)
            } else {
                None
            };
        }
        by
    }

    /// Whether what `id` turns by goes back to a column that isn't loaded.
    fn waits_for_column(&self, mut id: u32) -> bool {
        let mut seen = HashSet::new();
        while seen.insert(id) {
            let Some(at) = self.nodes[id as usize].state.source else {
                return false;
            };
            match self.resolve_source(Some(at)) {
                Some(source) => id = source,
                None => return !self.is_column_loaded(at[0] >> 4, at[2] >> 4),
            }
        }
        false
    }

    /// Whether nothing generates where network `net` started, in a loaded column.
    fn generator_gone(&self, net: Option<i64>) -> bool {
        let Some(at) = net.map(network_pos) else {
            return false;
        };
        match self.resolve_source(Some(at)) {
            Some(g) => self.nodes[g as usize].part.generated == 0.0,
            None => self.is_column_loaded(at[0] >> 4, at[2] >> 4),
        }
    }

    /// RotationPropagator.propagateNewSource. Explicit frames preserve Java's recursive order.
    pub(super) fn propagate_new_source(&mut self, start: u32, events: &mut Vec<Event>) {
        self.join_came(false);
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
            // `m` was read while `cur` waited to attach.
            if self.of_other_moments(cur, m) {
                self.follow_source(cur, m);
                continue;
            }
            if current != 0.0
                && other != 0.0
                && (new - other).abs() > 1e-4
                && let Some(late) = self.out_of_date(cur, m)
            {
                self.let_go_of_claim(late);
                *next -= 1;
                continue;
            }
            if new.abs() > self.rules.max_speed
                || opposite.abs() > self.rules.max_speed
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

    pub(super) fn join_came(&mut self, ticking: bool) {
        if !self.came.is_empty() {
            self.join_moments(ticking);
        }
    }

    /// The part `id` leaves with its column: what turns by it in others is held against it when
    /// that comes back.
    pub(super) fn await_return(&mut self, id: u32) {
        let state = &self.nodes[id as usize].state;
        if state.source.is_some() || state.theoretical == 0.0 {
            self.away.insert(self.nodes[id as usize].pos, state.source);
        }
        if !self.reaches_other_columns(id) {
            return;
        }
        let pos = self.nodes[id as usize].pos;
        for m in self.potential_neighbours(id) {
            let n = &self.nodes[m as usize];
            if n.live && n.state.source == Some(pos) && column(n.pos) != column(pos) {
                let awaiting = self.awaiting.entry(column(pos)).or_default();
                awaiting.insert(n.pos);
            }
        }
    }

    /// The part `id` went. What turns by it in a column that isn't loaded finds it gone, also when
    /// its own column has left by then.
    pub(super) fn gone_for_away(&mut self, id: u32) {
        if self.away.is_empty() {
            return;
        }
        let n = &self.nodes[id as usize];
        let claims = |p: &[i32; 3]| self.away.get(p) == Some(&Some(n.pos));
        let far = self.far.get(&n.pos).into_iter().flatten();
        if neighbour_offsets(&n.part).any(|o| claims(&add(n.pos, o)))
            || far.copied().any(|p| claims(&p))
        {
            self.away.insert(n.pos, None);
            self.left = true;
        }
    }

    /// What turns the parts that aren't loaded and turn `id` ([`SavedKineticState::through`]).
    pub(super) fn through(&self, id: u32) -> Option<Option<[i32; 3]>> {
        let mut at = self.nodes[id as usize].state.source?;
        if self.at.contains_key(&at) {
            return None;
        }
        let mut seen = HashSet::new();
        while let Some(source) = self.away.get(&at) {
            let Some(source) = *source else {
                return Some(None);
            };
            if !seen.insert(at) {
                return None;
            }
            at = source;
        }
        (!seen.is_empty()).then_some(Some(at))
    }

    /// Parts that a column which left turns are saved with what turns that, if it is new.
    pub(super) fn save_through(&mut self) {
        if !std::mem::take(&mut self.left) {
            return;
        }
        let mut now = HashMap::default();
        for pos in self.awaiting.values().flatten() {
            if let Some(&id) = self.at.get(pos)
                && let Some(through) = self.through(id)
            {
                now.insert(*pos, through);
            }
        }
        let new = now.iter().filter(|(p, t)| self.through.get(*p) != Some(*t));
        self.saved_dirty.extend(new.map(|(p, _)| *p));
        self.through = now;
    }

    /// Column `at` has come, or a part of it: what waited for it is held against it.
    pub(super) fn came_back(&mut self, at: (i32, i32)) {
        if !self.awaiting.is_empty()
            && let Some(waited) = self.awaiting.remove(&at)
        {
            let waited = waited.iter().filter_map(|pos| self.at.get(pos));
            let waited = waited.map(|&id| (id, self.nodes[id as usize].stamp));
            self.came.extend(waited);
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
            self.leave_network_of(id);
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

pub(super) fn column(pos: [i32; 3]) -> (i32, i32) {
    (pos[0] >> 4, pos[2] >> 4)
}
