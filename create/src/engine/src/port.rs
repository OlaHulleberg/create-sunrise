//! Create's package ports (`PackagePortBlockEntity`, `FrogportBlockEntity`, `PostboxBlockEntity`,
//! `PackagePortAutomationInventoryWrapper`, `PackagePortTarget.ChainConveyorFrogportTarget`) and
//! a dimension's package logistics: packagers, ports and chain conveyors together.
//!
//! A port keeps 18 packages and an address filter. A frogport sends packages that are not for
//! it (its own, or from the inventory below) onto its chain conveyor, and catches those that
//! match its filter, handing them down to the inventory below. A postbox joined to a train
//! station (`station`) hands packages to the trains there and takes theirs (the glue's
//! `station_ports`). Nothing here
//! ticks for an idle port: a frogport looks at its inventories when something changes (a
//! package caught or put in, the inventory below or the packager below, its chain's speed) and
//! again on its lazy tick (`SmartBlockEntity`, every 11 ticks) only while something it could send is held back.

use crate::chain_conveyor::{Chains, Event as ChainEvent, Parcel};
use crate::package::match_address;
use crate::packager::Packager;
use std::collections::HashMap;

/// `PackagePortBlockEntity.inventory`: 18 slots.
pub const SLOTS: usize = 18;

/// A frogport's chain conveyor (`ChainConveyorFrogportTarget`): the conveyor, where on it
/// (degrees round the wheel, or blocks along the chain toward `connection`), and whether it was
/// chosen while the chain ran backwards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub conveyor: [i32; 3],
    pub chain_pos: f32,
    pub connection: Option<[i32; 3]>,
    pub flipped: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Port<P> {
    pub frog: bool,
    /// `addressFilter`.
    pub filter: String,
    /// `acceptsPackages`.
    pub accepts: bool,
    pub target: Option<Target>,
    pub items: Vec<Option<Parcel<P>>>,
    /// `animationProgress` (linear, chasing 1 at 0.1 a tick while animating).
    progress: f32,
    animating: bool,
    /// `currentlyDepositing`.
    pub deposit: bool,
    pub animated: Option<Parcel<P>>,
    /// `failedLastExport`.
    pub failed_export: bool,
    /// `passiveYaw`.
    pub yaw: f32,
    /// `FrogportBlockEntity.goggles`: a frogport wearing goggles.
    pub goggles: bool,
    /// How often it was told a package for it is coming (`sendAnticipate`), for its clients'
    /// `anticipationProgress`.
    pub anticipations: u32,
    /// A postbox's train station (`TrainStationFrogportTarget`): where the station is.
    pub station: Option<[i32; 3]>,
    /// How many times a postbox took what its station got for it while it was away.
    pub news: i32,
    /// `SmartBlockEntity`'s lazy tick (the default rate, 10), ticked while it waits.
    pub lazy: crate::block_entity::SmartBlockEntity,
}

impl<P> Port<P> {
    pub fn new(frog: bool) -> Self {
        Port {
            frog,
            filter: String::new(),
            accepts: true,
            target: None,
            items: (0..SLOTS).map(|_| None).collect(),
            progress: 0.0,
            animating: false,
            deposit: false,
            animated: None,
            failed_export: false,
            yaw: 0.0,
            goggles: false,
            anticipations: 0,
            station: None,
            news: 0,
            lazy: crate::block_entity::SmartBlockEntity::default(),
        }
    }

    /// `sendAnticipate`: a package it will catch is a few ticks away; one not animating with a
    /// free slot tells its clients.
    pub fn send_anticipate(&mut self) {
        if !self.animating && self.items.iter().any(Option::is_none) {
            self.anticipations = self.anticipations.wrapping_add(1);
        }
    }

    /// `getFilterString`.
    pub fn filter_string(&self) -> Option<&str> {
        self.accepts.then_some(self.filter.as_str())
    }

    /// `isAnimationInProgress`.
    pub fn is_animating(&self) -> bool {
        self.animating
    }

    /// Whether it holds a package not for it (one `tryPullingFrom(inventory)` would send).
    pub fn has_outgoing(&self) -> bool {
        let filter = self.filter_string();
        self.items
            .iter()
            .flatten()
            .any(|b| filter.is_none_or(|f| !match_address(&b.address, f)))
    }

    /// Its slots' stacks.
    pub fn stacks(&self) -> Vec<Option<P>>
    where
        P: Clone,
    {
        let slot = |s: &Option<Parcel<P>>| s.as_ref().map(|b| b.stack.clone());
        self.items.iter().map(slot).collect()
    }

    /// `isBackedUp`.
    pub fn backed_up(&self) -> bool {
        self.items.iter().all(Option::is_some)
    }

    /// `PackagePortAutomationInventoryWrapper.insertItem`: only packages, and not those for
    /// this port (a frogport sends them on).
    pub fn automation_takes(&self, address: &str) -> bool {
        !self
            .filter_string()
            .is_some_and(|f| match_address(address, f))
    }

    /// `PackagePortAutomationInventoryWrapper.extractItem`: only packages for this port.
    pub fn automation_gives(&self, address: &str) -> bool {
        self.filter_string()
            .is_some_and(|f| match_address(address, f))
    }

    /// `ItemHandlerHelper.insertItem` into the first empty slot; the package back when full.
    pub fn insert(&mut self, p: Parcel<P>) -> Option<Parcel<P>> {
        match self.items.iter_mut().find(|s| s.is_none()) {
            Some(s) => {
                *s = Some(p);
                None
            }
            None => Some(p),
        }
    }

    /// `startAnimation`: the frog catches (`deposit` false) or sends a package.
    pub fn start(&mut self, p: Parcel<P>, deposit: bool) {
        self.progress = 0.0;
        self.animating = true;
        self.animated = Some(p);
        self.deposit = deposit;
    }

    /// The animation's progress, 0 to 1 (for clients).
    pub fn progress(&self) -> f32 {
        self.progress
    }

    /// Whether the tongue reaches the chain with its package this tick (`FrogportBlockEntity.tick`
    /// on a client: a deposit's progress passes 0.2): the chain is heard.
    pub fn rattles(&self) -> bool {
        self.animating && self.deposit && (self.progress - 0.2).abs() < 0.05
    }

    /// One tick of the animation (`FrogportBlockEntity.tick`, the server's part).
    pub fn tick(&mut self) -> PortStep<P> {
        if !self.animating {
            return PortStep::Idle;
        }
        // LerpedFloat.tickChaser with Chaser.LINEAR at 0.1 toward 1.
        if (f64::from(self.progress) - 1.0).abs() < 1.0e-5 {
            self.progress = 1.0;
        } else {
            let c = f64::from(self.progress);
            self.progress = (c + (1.0 - c).clamp(-0.1f32 as f64, 0.1f32 as f64)) as f32;
        }
        let mut step = PortStep::Moving;
        if self.deposit && self.progress > 0.5 && self.animated.is_some() {
            step = PortStep::Send(self.animated.take().unwrap());
        }
        if self.progress < 1.0 {
            return step;
        }
        self.progress = 0.0;
        self.animating = false;
        match self.animated.take() {
            Some(p) if !self.deposit => PortStep::Caught(p),
            _ => PortStep::Done,
        }
    }
}

/// What a port's tick did.
#[derive(Clone, Debug, PartialEq)]
pub enum PortStep<P> {
    Idle,
    Moving,
    /// Halfway through sending: the package goes to the target (`export`).
    Send(Parcel<P>),
    /// A catch ended: the package goes into the port.
    Caught(Parcel<P>),
    /// The animation ended.
    Done,
}

/// A dimension's packagers, ports and chain conveyors.
#[derive(Clone, Debug)]
pub struct Packaging<P> {
    pub packagers: HashMap<[i32; 3], Packager<Parcel<P>>>,
    pub ports: HashMap<[i32; 3], Port<P>>,
    pub chains: Chains<P>,
    /// Packagers that tick (animating, cooling down, powered).
    pub active: Vec<[i32; 3]>,
    /// Ports animating.
    animating: Vec<[i32; 3]>,
    /// Frogports to look at their inventories now.
    pub wake: Vec<[i32; 3]>,
    /// Frogports that wait (held back by their target, or an inventory below): their
    /// `SmartBlockEntity` ticks each tick and they look again at each lazy tick.
    retry: Vec<[i32; 3]>,
    /// Packagers a neighbour changed beside (their power).
    pub redstone: Vec<[i32; 3]>,
    /// Columns whose saved state changed.
    pub unsaved: Vec<(i32, i32)>,
    /// Packagers and ports whose contents or animation changed (what comparators read).
    pub changed: Vec<[i32; 3]>,
    /// The package automation put into each packager in a transaction not yet committed.
    pending: HashMap<[i32; 3], P>,
    /// The held box of each packager a transaction holds, as last committed: what saves write.
    committed: HashMap<[i32; 3], Option<Parcel<P>>>,
    /// Boxes an aborted transaction gave back to a packager broken meanwhile, to drop.
    spilled: Vec<([i32; 3], Parcel<P>)>,
}

/// What becomes of a package a transaction put into a packager, once it commits.
#[derive(Clone, Debug, PartialEq)]
pub enum Committed<P> {
    Unpack(P),
    Drop([f64; 3], P),
}

/// What a transaction may change of a packager through automation (`PackagerItemHandler`): its
/// held box and the package put in.
#[derive(Clone, Debug, PartialEq)]
pub struct PackagerImage<P> {
    held: Option<Parcel<P>>,
    pending: Option<P>,
    /// Whether this is the outermost transaction's first image of the packager.
    first: bool,
}

impl<P> Default for Packaging<P> {
    fn default() -> Self {
        Packaging {
            packagers: HashMap::new(),
            ports: HashMap::new(),
            chains: Chains::default(),
            active: Vec::new(),
            animating: Vec::new(),
            wake: Vec::new(),
            retry: Vec::new(),
            redstone: Vec::new(),
            unsaved: Vec::new(),
            changed: Vec::new(),
            pending: HashMap::new(),
            committed: HashMap::new(),
            spilled: Vec::new(),
        }
    }
}

/// What a dimension's tick leaves to the game.
#[derive(Clone, Debug, PartialEq)]
pub enum Out<P> {
    /// A packager's lazy tick while powered: read its power, pack if still powered.
    Recheck([i32; 3]),
    /// A packager's animation ended (its box is out, or its tray back in).
    PackagerDone([i32; 3]),
    /// A port lets a package go (`Block.popResource` at its centre).
    Drop([f64; 3], Parcel<P>),
    /// A package falls off a chain where it is (`ChainConveyorBlockEntity.drop`).
    Fell([f64; 3], Parcel<P>),
    /// A frogport caught a package off its chain (`startAnimation(box, false)`).
    Caught([i32; 3]),
}

impl<P: Clone> Packaging<P> {
    pub fn touch(&mut self, pos: [i32; 3]) {
        self.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        self.changed.push(pos);
    }

    /// The packager at `pos`, made when missing.
    pub fn packager(&mut self, pos: [i32; 3]) -> &mut Packager<Parcel<P>> {
        self.packagers.entry(pos).or_default()
    }

    /// The packager at `pos` needs ticks now.
    pub fn activate(&mut self, pos: [i32; 3]) {
        if !self.active.contains(&pos) {
            self.active.push(pos);
        }
        self.touch(pos);
    }

    /// `PackagerItemHandler.insertItem`'s guard: nothing held or queued, not animating, and no
    /// package put in yet.
    pub fn takes_package(&self, pos: [i32; 3]) -> bool {
        self.packagers
            .get(&pos)
            .is_none_or(|k| k.can_unwrap() && k.queue.is_empty())
            && !self.pending.contains_key(&pos)
    }

    /// A package automation put in: unpacked when the outermost transaction commits.
    pub fn tx_put(&mut self, pos: [i32; 3], package: P) {
        self.pending.insert(pos, package);
    }

    /// `PackagerItemHandler.extractItem`: the held box, not while the tray moves; told at the
    /// commit.
    pub fn tx_take(&mut self, pos: [i32; 3]) -> Option<Parcel<P>> {
        self.packagers.get_mut(&pos)?.take()
    }

    /// Before a transaction's first write to the packager at `pos`: what to put back should it
    /// abort. The outermost transaction's first also keeps the committed box for saves.
    pub fn tx_image(&mut self, pos: [i32; 3]) -> PackagerImage<P> {
        let held = self.packagers.get(&pos).and_then(|k| k.held.clone());
        let first = !self.committed.contains_key(&pos);
        if first {
            self.committed.insert(pos, held.clone());
        }
        PackagerImage {
            held,
            pending: self.pending.get(&pos).cloned(),
            first,
        }
    }

    /// The transaction `image` was taken in aborted. A packager broken meanwhile dropped what it
    /// held then (`PackagerBlockEntity.destroy`); a box taken from it before is dropped now, as
    /// it would have been, rather than lost.
    pub fn tx_revert(&mut self, pos: [i32; 3], image: PackagerImage<P>) {
        if image.first {
            self.committed.remove(&pos);
        }
        match self.packagers.get_mut(&pos) {
            Some(k) => k.held = image.held,
            None => {
                if let Some(b) = image.held {
                    self.spilled.push((pos, b));
                }
            }
        }
        match image.pending {
            Some(p) => self.pending.insert(pos, p),
            None => self.pending.remove(&pos),
        };
    }

    /// The outermost commit from `original`: a box taken is told as `setStackInSlot` does
    /// (`notifyUpdate`) and lets the queue go on; the package put in is given back, to unpack
    /// (`unwrapBox`, `triggerStockCheck`) when the packager is still `here`, else to drop where
    /// `destroy` drops what it holds.
    pub fn tx_commit(
        &mut self,
        pos: [i32; 3],
        original: PackagerImage<P>,
        here: bool,
    ) -> Option<Committed<P>> {
        let put = self.tx_committed(pos, original)?;
        Some(if here {
            Committed::Unpack(put)
        } else {
            Committed::Drop(drop_at(pos), put)
        })
    }

    fn tx_committed(&mut self, pos: [i32; 3], original: PackagerImage<P>) -> Option<P> {
        self.committed.remove(&pos);
        let taken =
            original.held.is_some() && self.packagers.get(&pos).is_some_and(|k| k.held.is_none());
        if taken {
            self.touch(pos);
            if self
                .packagers
                .get(&pos)
                .is_some_and(|k| !k.queue.is_empty())
            {
                self.activate(pos);
            }
        }
        self.pending.remove(&pos)
    }

    /// The box the packager at `pos` holds as a save writes it: as last committed.
    pub fn saved_held(&self, pos: [i32; 3]) -> Option<&Parcel<P>> {
        match self.committed.get(&pos) {
            Some(held) => held.as_ref(),
            None => self.packagers.get(&pos).and_then(|k| k.held.as_ref()),
        }
    }

    /// The port at `pos`, made when missing.
    pub fn port(&mut self, pos: [i32; 3], frog: bool) -> &mut Port<P> {
        self.ports.entry(pos).or_insert_with(|| Port::new(frog))
    }

    /// `PackagePortBlockEntity.read`: the port at `pos`, made when missing, off its conveyor and
    /// without the packages, target and station its saved data replaces.
    pub fn read_port(&mut self, pos: [i32; 3], frog: bool) -> &mut Port<P> {
        let port = self.ports.entry(pos).or_insert_with(|| Port::new(frog));
        if let Some(t) = port.target.take() {
            self.chains.deregister_port(pos, t.conveyor);
        }
        port.items.fill_with(|| None);
        port.station = None;
        port.animated = None;
        port
    }

    /// A package goes to the port's animation (catching or sending).
    pub fn start(&mut self, pos: [i32; 3], p: Parcel<P>, deposit: bool) {
        let Some(port) = self.ports.get_mut(&pos) else {
            return;
        };
        port.start(p, deposit);
        if !self.animating.contains(&pos) {
            self.animating.push(pos);
        }
        self.touch(pos);
    }

    pub fn wake(&mut self, pos: [i32; 3]) {
        if self.ports.get(&pos).is_some_and(|p| p.frog) && !self.wake.contains(&pos) {
            self.wake.push(pos);
        }
    }

    /// The frogport at `pos` waits: it looks again at its next lazy tick.
    pub fn retry(&mut self, pos: [i32; 3]) {
        if !self.retry.contains(&pos) {
            self.retry.push(pos);
        }
    }

    /// Whether the frogport may send now (`tryPullingFromOwnAndAdjacentInventories`' guards):
    /// not animating, its target turning and with room.
    pub fn can_send(&self, pos: [i32; 3]) -> bool {
        let Some(p) = self.ports.get(&pos) else {
            return false;
        };
        let Some(t) = p.target else { return false };
        p.frog && !p.animating && self.chains.can_accept(t.conveyor, t.connection)
    }

    /// `tryPullingFrom(inventory)`: the first of its own packages not for it starts on its way.
    pub fn send_own(&mut self, pos: [i32; 3]) -> bool {
        let Some(port) = self.ports.get_mut(&pos) else {
            return false;
        };
        let filter = port.filter_string().map(str::to_owned);
        let Some(slot) = port.items.iter().position(|s| {
            s.as_ref().is_some_and(|p| {
                filter
                    .as_deref()
                    .is_none_or(|f| !match_address(&p.address, f))
            })
        }) else {
            return false;
        };
        let p = port.items[slot].take().unwrap();
        self.start(pos, p, true);
        true
    }

    /// `ChainConveyorFrogportTarget.register` of the frogport at `pos` (and `deregister` from
    /// where it was): a chain that runs the other way now has it jump to the conveyor at the
    /// chain's other end.
    pub fn register(&mut self, pos: [i32; 3]) {
        let Some(port) = self.ports.get(&pos) else {
            return;
        };
        let Some(mut t) = port.target else { return };
        let filter = port.filter_string().map(str::to_owned);
        self.chains.deregister_port(pos, t.conveyor);
        let Some(c) = self.chains.conveyors.get(&t.conveyor) else {
            return;
        };
        if let Some(k) = t.connection
            && (c.speed < 0.0) != t.flipped
        {
            let other = [
                t.conveyor[0] + k[0],
                t.conveyor[1] + k[1],
                t.conveyor[2] + k[2],
            ];
            if !self.chains.conveyors.contains_key(&other) {
                return;
            }
            let length = crate::chain_conveyor::connection_stats(t.conveyor, k, c.reversed).length;
            t = Target {
                conveyor: other,
                chain_pos: length - t.chain_pos,
                connection: Some([-k[0], -k[1], -k[2]]),
                flipped: !t.flipped,
            };
            self.ports.get_mut(&pos).unwrap().target = Some(t);
            self.touch(pos);
        }
        if let Some(f) = filter {
            self.chains
                .register_port(pos, t.conveyor, t.chain_pos, t.connection, f);
        }
    }

    /// The packager at `pos` is gone, with what it held.
    pub fn remove_packager(&mut self, pos: [i32; 3]) -> Option<Packager<Parcel<P>>> {
        self.active.retain(|x| *x != pos);
        self.packagers.remove(&pos)
    }

    /// The port at `pos` is gone or unloaded: off its conveyor. Its packages, when it was
    /// broken.
    pub fn remove_port(&mut self, pos: [i32; 3]) -> Vec<Parcel<P>> {
        let Some(p) = self.ports.remove(&pos) else {
            return Vec::new();
        };
        if let Some(t) = p.target {
            self.chains.deregister_port(pos, t.conveyor);
        }
        self.animating.retain(|x| *x != pos);
        self.wake.retain(|x| *x != pos);
        self.retry.retain(|x| *x != pos);
        p.items.into_iter().flatten().chain(p.animated).collect()
    }

    /// The ports whose target is the conveyor at `conveyor` register again (its speed or
    /// chains changed) and look at their inventories.
    pub fn conveyor_changed(&mut self, conveyor: [i32; 3]) {
        let ports: Vec<[i32; 3]> = self
            .ports
            .iter()
            .filter(|(_, p)| {
                p.target.is_some_and(|t| {
                    t.conveyor == conveyor
                        || t.connection.is_some_and(|k| {
                            [
                                t.conveyor[0] + k[0],
                                t.conveyor[1] + k[1],
                                t.conveyor[2] + k[2],
                            ] == conveyor
                        })
                })
            })
            .map(|(p, _)| *p)
            .collect();
        for p in ports {
            self.register(p);
            self.wake(p);
        }
    }

    /// The frogports due to look at their inventories this tick: the woken, and the waiting
    /// ones whose lazy tick (`SmartBlockEntity.tick`, rate 10: the first tick, then every 11)
    /// runs. One that looks and still waits calls `retry` again.
    pub fn due(&mut self) -> Vec<[i32; 3]> {
        let mut out = std::mem::take(&mut self.wake);
        let ports = &mut self.ports;
        self.retry.retain(|pos| {
            let Some(port) = ports.get_mut(pos) else {
                return false;
            };
            if !port.lazy.tick() {
                return true;
            }
            if !out.contains(pos) {
                out.push(*pos);
            }
            false
        });
        out
    }

    /// Whether this dimension has nothing to tick.
    pub fn is_idle(&self) -> bool {
        self.active.is_empty()
            && self.animating.is_empty()
            && self.wake.is_empty()
            && self.retry.is_empty()
            && self.redstone.is_empty()
            && self.chains.is_idle()
    }

    /// One tick: packagers, the chains (catching into frogports), then the frogports'
    /// animations (sending onto the chains, catching into their slots).
    /// The boxes an aborted transaction gave back to packagers broken meanwhile, each with where
    /// it drops; the glue drops them before the tick ends, so no save comes between.
    pub fn take_spilled(&mut self) -> Vec<([f64; 3], Parcel<P>)> {
        std::mem::take(&mut self.spilled)
            .into_iter()
            .map(|(pos, parcel)| (drop_at(pos), parcel))
            .collect()
    }

    pub fn has_spilled(&self) -> bool {
        !self.spilled.is_empty()
    }

    pub fn tick(&mut self, out: &mut Vec<Out<P>>) {
        for (at, parcel) in self.take_spilled() {
            out.push(Out::Drop(at, parcel));
        }
        let mut i = 0;
        while i < self.active.len() {
            let pos = self.active[i];
            let Some(p) = self.packagers.get_mut(&pos) else {
                self.active.swap_remove(i);
                continue;
            };
            let step = p.tick();
            if step.recheck {
                out.push(Out::Recheck(pos));
            }
            if step.done {
                out.push(Out::PackagerDone(pos));
                // `wakeTheFrogs`: a frogport on top may take the box.
                self.wake.push([pos[0], pos[1] + 1, pos[2]]);
                self.unsaved.push((pos[0] >> 4, pos[2] >> 4));
                self.changed.push(pos);
            }
            if p.active() {
                i += 1;
            } else {
                self.active.swap_remove(i);
            }
        }
        self.wake.retain(|w| self.ports.contains_key(w));
        let mut events = Vec::new();
        let ports = &self.ports;
        self.chains.tick(
            |at| {
                ports
                    .get(&at)
                    .is_some_and(|p| p.frog && !p.animating && !p.backed_up())
            },
            &mut events,
        );
        for e in events {
            match e {
                ChainEvent::Catch(at, parcel) => {
                    self.start(at, parcel, false);
                    out.push(Out::Caught(at));
                }
                ChainEvent::Anticipate(at) => {
                    if let Some(p) = self.ports.get_mut(&at) {
                        p.send_anticipate();
                    }
                }
                ChainEvent::Drop(v, parcel) => out.push(Out::Fell(v, parcel)),
            }
        }
        let mut i = 0;
        while i < self.animating.len() {
            let pos = self.animating[i];
            let Some(port) = self.ports.get_mut(&pos) else {
                self.animating.swap_remove(i);
                continue;
            };
            let target = port.target;
            let step = port.tick();
            let finished = !port.animating;
            match step {
                PortStep::Send(parcel) => {
                    let sent = match target {
                        Some(t) => {
                            self.chains
                                .insert(t.conveyor, t.chain_pos, t.connection, parcel)
                        }
                        None => Err(parcel),
                    };
                    if let Err(parcel) = sent {
                        out.push(Out::Drop(drop_at(pos), parcel));
                    }
                }
                PortStep::Caught(parcel) => {
                    if let Some(parcel) = self.ports.get_mut(&pos).unwrap().insert(parcel) {
                        out.push(Out::Drop(drop_at(pos), parcel));
                    }
                }
                _ => {}
            }
            if finished {
                self.animating.swap_remove(i);
                self.touch(pos);
                self.wake(pos);
            } else {
                i += 1;
            }
        }
    }
}

/// `Block.popResource` at a port: its centre.
fn drop_at(pos: [i32; 3]) -> [f64; 3] {
    pos.map(|v| f64::from(v) + 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parcel(address: &str) -> Parcel<u32> {
        Parcel {
            stack: 1,
            address: address.into(),
        }
    }

    #[test]
    fn the_frog_sends_at_half_and_catches_at_the_end() {
        let mut p = Port::<u32>::new(true);
        p.start(parcel("a"), true);
        let mut sent_at = None;
        let mut heard = Vec::new();
        for t in 1..=10 {
            match p.tick() {
                PortStep::Send(_) => sent_at = Some(t),
                PortStep::Done => assert_eq!(t, 10),
                _ => {}
            }
            if p.rattles() {
                heard.push(t);
            }
        }
        assert_eq!(heard, [2], "the chain is heard once");
        // 0.1 a tick: past 0.5 on the sixth.
        assert_eq!(sent_at, Some(6));
        assert!(!p.is_animating());
        p.start(parcel("a"), false);
        let mut caught = None;
        for t in 1..=10 {
            if let PortStep::Caught(_) = p.tick() {
                caught = Some(t);
            }
        }
        assert_eq!(caught, Some(10));
    }

    #[test]
    fn automation_rules_follow_the_filter() {
        let mut p = Port::<u32>::new(true);
        p.filter = "Home".into();
        assert!(p.automation_takes("Mine"), "outgoing");
        assert!(!p.automation_takes("Home"));
        assert!(p.automation_gives("Home"), "arrived");
        assert!(!p.automation_gives("Mine"));
        p.accepts = false;
        assert!(p.automation_takes("Home"));
        assert!(!p.automation_gives("Home"));
        for _ in 0..SLOTS {
            assert!(p.insert(parcel("x")).is_none());
        }
        assert!(p.backed_up());
        assert!(p.insert(parcel("x")).is_some());
    }

    #[test]
    fn two_frogports_on_a_chain_deliver_by_address() {
        let mut pk = Packaging::<u32>::default();
        for x in [0, 4] {
            pk.chains.add([x, 0, 0], vec![]);
            pk.chains.set_speed([x, 0, 0], 64.0);
        }
        pk.chains.connect([0, 0, 0], [4, 0, 0]);
        // A frogport at each end: "Base" beside the first, "Mine" beside the second.
        for (pos, conveyor, filter) in [
            ([0, 0, 2], [0, 0, 0], "Base"),
            ([4, 0, 2], [4, 0, 0], "Mine"),
        ] {
            let p = pk.port(pos, true);
            p.filter = filter.into();
            p.target = Some(Target {
                conveyor,
                chain_pos: 0.0,
                connection: None,
                flipped: false,
            });
            pk.register(pos);
        }
        // A package for the mine goes into the base's frogport: it is sent.
        assert!(
            pk.ports
                .get_mut(&[0, 0, 2])
                .unwrap()
                .insert(parcel("Mine"))
                .is_none()
        );
        assert!(pk.can_send([0, 0, 2]));
        assert!(pk.send_own([0, 0, 2]));
        let mut out = Vec::new();
        for _ in 0..400 {
            pk.tick(&mut out);
        }
        assert!(out.iter().all(|o| matches!(o, Out::Caught(_))), "{out:?}");
        let mine = &pk.ports[&[4, 0, 2]];
        assert_eq!(mine.items.iter().flatten().count(), 1, "caught at the mine");
        assert!(pk.ports[&[0, 0, 2]].items.iter().all(Option::is_none));
        // A package for the base stays put in the base (its own address).
        pk.ports.get_mut(&[0, 0, 2]).unwrap().insert(parcel("Base"));
        assert!(!pk.send_own([0, 0, 2]));
        // Nothing left to do: idle.
        pk.due();
        assert!(pk.is_idle());
    }

    #[test]
    fn a_waiting_frogport_looks_on_the_first_tick_then_every_eleven() {
        let mut pk = Packaging::<u32>::default();
        let pos = [0, 0, 0];
        pk.port(pos, true);
        let mut looked = Vec::new();
        for t in 1..=44 {
            // The glue's `frogport` still waits, so it asks again after each look.
            pk.retry(pos);
            if !pk.due().is_empty() {
                looked.push(t);
            }
        }
        assert_eq!(looked, [1, 11, 22, 33, 44]);
    }

    #[test]
    fn a_wake_looks_at_once_and_a_removed_port_stops_waiting() {
        let mut pk = Packaging::<u32>::default();
        let pos = [0, 0, 0];
        pk.port(pos, true);
        pk.wake(pos);
        assert_eq!(pk.due(), [pos]);
        assert!(pk.due().is_empty());
        pk.retry(pos);
        pk.remove_port(pos);
        assert!(pk.due().is_empty());
        assert!(pk.is_idle());
    }

    #[test]
    fn a_reversed_chain_moves_the_port_to_the_other_end() {
        let mut pk = Packaging::<u32>::default();
        for x in [0, 4] {
            pk.chains.add([x, 0, 0], vec![]);
            pk.chains.set_speed([x, 0, 0], 32.0);
        }
        pk.chains.connect([0, 0, 0], [4, 0, 0]);
        let p = pk.port([2, 0, 1], true);
        p.target = Some(Target {
            conveyor: [0, 0, 0],
            chain_pos: 1.0,
            connection: Some([4, 0, 0]),
            flipped: false,
        });
        pk.register([2, 0, 1]);
        assert_eq!(pk.chains.conveyors[&[0, 0, 0]].travel_ports.len(), 1);
        pk.chains.set_speed([0, 0, 0], -32.0);
        pk.conveyor_changed([0, 0, 0]);
        let t = pk.ports[&[2, 0, 1]].target.unwrap();
        assert_eq!(t.conveyor, [4, 0, 0]);
        assert_eq!(t.connection, Some([-4, 0, 0]));
        assert!(t.flipped);
        assert!(pk.chains.conveyors[&[0, 0, 0]].travel_ports.is_empty());
        assert_eq!(pk.chains.conveyors[&[4, 0, 0]].travel_ports.len(), 1);
    }

    #[test]
    fn a_reverted_take_and_put_leave_the_packager_as_it_was_and_tell_no_one() {
        const AT: [i32; 3] = [1, 64, 1];
        let mut pk = Packaging::<u32>::default();
        pk.packager(AT).held = Some(parcel("a"));
        let before = pk.tx_image(AT);
        assert!(!pk.takes_package(AT));
        assert_eq!(pk.tx_take(AT), Some(parcel("a")));
        assert!(pk.takes_package(AT));
        pk.tx_put(AT, 7);
        assert!(!pk.takes_package(AT));
        pk.tx_revert(AT, before.clone());
        assert_eq!(pk.tx_image(AT), before);
        assert!(pk.changed.is_empty() && pk.unsaved.is_empty());
    }

    #[test]
    fn a_committed_take_is_told_and_the_package_put_in_is_given_back() {
        const AT: [i32; 3] = [1, 64, 1];
        let mut pk = Packaging::<u32>::default();
        pk.packager(AT).held = Some(parcel("a"));
        pk.packager(AT).queue.push_back((parcel("b"), 1));
        let before = pk.tx_image(AT);
        pk.tx_take(AT);
        pk.tx_put(AT, 7);
        assert_eq!(pk.tx_commit(AT, before, true), Some(Committed::Unpack(7)));
        assert!(pk.changed.contains(&AT) && pk.active.contains(&AT));
        // A queued box goes before another package comes in.
        assert!(!pk.takes_package(AT));

        // The tray moving keeps its box.
        let mut pk = Packaging::<u32>::default();
        pk.packager(AT).held = Some(parcel("a"));
        pk.packager(AT).animation_ticks = 3;
        assert_eq!(pk.tx_take(AT), None);
    }

    #[test]
    fn a_save_mid_transaction_writes_the_committed_box() {
        const AT: [i32; 3] = [1, 64, 1];
        let mut pk = Packaging::<u32>::default();
        pk.packager(AT).held = Some(parcel("a"));
        let outer = pk.tx_image(AT);
        pk.tx_take(AT);
        let inner = pk.tx_image(AT);
        assert_eq!(pk.saved_held(AT), Some(&parcel("a")));
        pk.tx_revert(AT, inner);
        assert_eq!(pk.saved_held(AT), Some(&parcel("a")));
        assert_eq!(pk.tx_commit(AT, outer, true), None);
        assert_eq!(pk.saved_held(AT), None);
    }

    #[test]
    fn a_box_taken_from_a_packager_broken_before_an_abort_drops() {
        const AT: [i32; 3] = [1, 64, 1];
        let mut pk = Packaging::<u32>::default();
        pk.packager(AT).held = Some(parcel("a"));
        let before = pk.tx_image(AT);
        pk.tx_take(AT);
        // `destroy` drops what it holds now: nothing.
        assert_eq!(pk.packagers.remove(&AT).and_then(|k| k.held), None);
        pk.tx_revert(AT, before);
        assert_eq!(pk.take_spilled(), vec![([1.5, 64.5, 1.5], parcel("a"))]);
        let mut out = Vec::new();
        pk.tick(&mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn a_package_put_into_a_packager_broken_before_the_commit_drops() {
        const AT: [i32; 3] = [1, 64, 1];
        let mut pk = Packaging::<u32>::default();
        pk.packager(AT);
        let before = pk.tx_image(AT);
        pk.tx_put(AT, 7);
        pk.packagers.remove(&AT);
        assert_eq!(
            pk.tx_commit(AT, before, false),
            Some(Committed::Drop([1.5, 64.5, 1.5], 7))
        );
        assert_eq!(pk.saved_held(AT), None);
    }
}
