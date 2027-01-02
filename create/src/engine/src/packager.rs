//! Create's packager (`PackagerBlock`, `PackagerBlockEntity`, `PackagerItemHandler`): a redstone
//! pulse packs the inventory behind it into one package (`package::pack`), which slides out over
//! `CYCLE` ticks and then waits in the packager for a funnel, chute, arm or frogport to take it;
//! a package put in is unpacked into the inventory behind (`package::unpack_fits`) while its
//! tray slides in. Only packagers animating, cooling down or still powered tick. The box `P`
//! is the glue's stack.

/// `PackagerBlockEntity.CYCLE`.
pub const CYCLE: u32 = 20;

/// `AllSoundEvents.PACKAGER`.
pub const OPEN: [(&str, f32, f32); 1] = [("create:packager", 0.5, 0.75)];
/// `SoundEvents.IRON_TRAPDOOR_CLOSE`, played locally as the hatch shuts.
pub const CLOSE: (&str, f32, f32) = ("minecraft:block.iron_trapdoor.close", 0.25, 0.75);

/// `PackagerBlockEntity.tick`'s client audio at `ticks` of an animation, before it decrements:
/// the packager's sound once as the tray starts out (or in), the hatch closing once as it ends.
pub fn audio(ticks: u32, inward: bool) -> Vec<crate::sound::Played> {
    if ticks == 0 {
        return Vec::new();
    }
    if ticks == CYCLE - if inward { 5 } else { 1 } {
        crate::sound::entry(&OPEN, 1.0, 1.0)
    } else if ticks == if inward { 1 } else { 5 } {
        vec![CLOSE]
    } else {
        Vec::new()
    }
}

/// The tick of its animation a client starts a packager at, told `since` game ticks after the
/// server started it: from the beginning when the server tells it of a new one, where the server
/// is when it comes with the chunk; none once it is over.
pub fn told_ticks(since: i64, with_chunk: bool) -> Option<u32> {
    let left = i64::from(CYCLE) - since;
    if left <= 0 {
        return None;
    }
    Some(if with_chunk {
        left.min(i64::from(CYCLE)) as u32
    } else {
        CYCLE
    })
}

/// `activate`: no second package while a button's signal lasts.
pub const BUTTON_COOLDOWN: u32 = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct Packager<P> {
    /// `redstonePowered`: set by a pulse, read back from `powered` at each lazy tick.
    pub powered: bool,
    pub button_cooldown: u32,
    pub animation_ticks: u32,
    /// `animationInward`: unpacking.
    pub inward: bool,
    /// `heldBox` while it is still sliding out; `held` once it is out.
    pub sliding: Option<P>,
    /// `heldBox` at rest: what automation takes (`PackagerItemHandler.extractItem`).
    pub held: Option<P>,
    /// `signBasedAddress` (set by `/create_debug address`, standing in for an adjacent sign).
    pub address: String,
    /// `queuedExitingPackages`: boxes made for an order (or by a re-packager) waiting their
    /// turn, each with how many of it.
    pub queue: std::collections::VecDeque<(P, u32)>,
    /// A re-packager (`RepackagerBlockEntity`).
    pub repackager: bool,
    /// `SmartBlockEntity`'s lazy tick (the default rate, 10).
    lazy: crate::block_entity::SmartBlockEntity,
}

impl<P> Default for Packager<P> {
    fn default() -> Self {
        Packager {
            powered: false,
            button_cooldown: 0,
            animation_ticks: 0,
            inward: true,
            sliding: None,
            held: None,
            address: String::new(),
            queue: std::collections::VecDeque::new(),
            repackager: false,
            lazy: crate::block_entity::SmartBlockEntity::default(),
        }
    }
}

/// What a packager's tick asks of the glue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Step {
    /// The lazy tick of a powered packager: read `powered` again (`lazyTick`), and pack if it
    /// still is and nothing holds it back (`attemptToSend`).
    pub recheck: bool,
    /// The animation ended: an unpacked tray is back in; a package is out (now in `held`), and
    /// a frogport above may take it (`wakeTheFrogs`).
    pub done: bool,
}

impl<P: Clone> Packager<P> {
    /// Whether it needs ticks (a queue waits without ticking while a box is held).
    pub fn active(&self) -> bool {
        self.animation_ticks > 0
            || self.button_cooldown > 0
            || self.powered
            || (!self.queue.is_empty() && self.held.is_none() && self.sliding.is_none())
    }

    /// `attemptToSend(requests)`'s end: a box made for an order slides out now, or waits in the
    /// queue while one is held or animating.
    pub fn send_or_queue(&mut self, box_: P) {
        if !self.sends_now() {
            self.queue.push_back((box_, 1));
        } else {
            self.send(box_);
        }
    }

    /// Whether a box sent now goes out at once, not into the queue (nothing held, not
    /// animating).
    pub fn sends_now(&self) -> bool {
        self.held.is_none() && self.sliding.is_none() && self.animation_ticks == 0
    }

    /// `isTooBusyFor`, with as many orders still to pack as are `coming`.
    pub fn too_busy(&self, coming: usize, kind: crate::stock::RequestType) -> bool {
        let next = usize::from(coming > 0 && self.sends_now());
        self.queue.len() + coming - next >= kind.busy_at()
    }

    /// `attemptToSend(null)`'s guard: nothing held, not animating, not cooling down.
    pub fn can_send(&self) -> bool {
        self.held.is_none()
            && self.sliding.is_none()
            && self.animation_ticks == 0
            && self.button_cooldown == 0
    }

    /// A pulse (`PackagerBlock.neighborChanged` → `activate`): the caller packs if `can_send`,
    /// then calls `after_pulse`.
    pub fn pulse(&mut self) {
        self.powered = true;
    }

    /// The end of `activate`: the button cooldown starts if none runs.
    pub fn after_pulse(&mut self) {
        if self.button_cooldown == 0 {
            self.button_cooldown = BUTTON_COOLDOWN;
        }
    }

    /// A package was made (`attemptToSend`): it slides out.
    pub fn send(&mut self, box_: P) {
        self.sliding = Some(box_);
        self.inward = false;
        self.animation_ticks = CYCLE;
    }

    /// `unwrapBox`'s guard: not while animating; and `PackagerItemHandler.insertItem`'s: nothing
    /// held.
    pub fn can_unwrap(&self) -> bool {
        self.animation_ticks == 0 && self.held.is_none() && self.sliding.is_none()
    }

    /// A package was unpacked: its tray slides in.
    pub fn unwrapped(&mut self) {
        self.inward = true;
        self.animation_ticks = CYCLE;
    }

    /// `extractItem`: the held box, only while not animating.
    pub fn take(&mut self) -> Option<P> {
        if self.animation_ticks != 0 {
            return None;
        }
        self.held.take()
    }

    /// `getAnalogOutputSignal`: 15 while holding or animating.
    pub fn comparator(&self) -> u8 {
        if self.held.is_some() || self.animation_ticks != 0 {
            15
        } else {
            0
        }
    }

    /// One tick (`SmartBlockEntity.tick`: the lazy tick first, then `PackagerBlockEntity.tick`).
    pub fn tick(&mut self) -> Step {
        let mut step = Step::default();
        // `lazyTick` does nothing while `redstonePowered` is unset.
        if self.lazy.tick() && self.powered {
            step.recheck = true;
        }
        if self.button_cooldown > 0 {
            self.button_cooldown -= 1;
        }
        if self.animation_ticks == 0 {
            // The next queued box slides out once nothing is held.
            if self.held.is_none()
                && self.sliding.is_none()
                && let Some((b, n)) = self.queue.front_mut()
            {
                let next = b.clone();
                // `entry.count--`, gone at 0 or below (a count of 0 still sends one, as Create).
                if *n <= 1 {
                    self.queue.pop_front();
                } else {
                    *n -= 1;
                }
                self.send(next);
            }
            return step;
        }
        self.animation_ticks -= 1;
        if self.animation_ticks == 0 {
            if let Some(b) = self.sliding.take() {
                self.held = Some(b);
            }
            step.done = true;
        }
        step
    }

    /// `getTrayOffset(partialTicks)`: the tray's slide, 0 in to 1 out.
    pub fn tray_offset(&self, partial: f32) -> f32 {
        let ticks = self.animation_ticks as f32;
        let cycle = if self.inward {
            ticks - partial
        } else {
            ticks - 5.0 - partial
        };
        let progress = (cycle / (CYCLE - 5) as f32 * 2.0 - 1.0).clamp(-1.0, 1.0);
        let progress = 1.0 - progress * progress;
        progress * progress
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `animationTicks` of a client: a new animation from its start however late it is told,
    /// one under way from where it is, none once it is over.
    #[test]
    fn a_client_starts_a_packager_where_it_is_told() {
        assert_eq!(told_ticks(0, false), Some(CYCLE));
        assert_eq!(told_ticks(7, false), Some(CYCLE));
        assert_eq!(told_ticks(7, true), Some(CYCLE - 7));
        for with_chunk in [false, true] {
            assert_eq!(told_ticks(i64::from(CYCLE), with_chunk), None);
        }
    }

    #[test]
    fn a_pulse_sends_one_package_and_holds_it_after_the_cycle() {
        let mut p = Packager::<&str>::default();
        assert!(!p.active());
        p.pulse();
        assert!(p.can_send());
        p.send("box");
        p.after_pulse();
        assert_eq!(p.button_cooldown, BUTTON_COOLDOWN);
        assert_eq!(p.take(), None, "not while sliding out");
        for t in 1..CYCLE {
            assert!(!p.tick().done, "tick {t}");
        }
        assert!(p.tick().done);
        assert_eq!(p.held, Some("box"));
        assert!(!p.can_send(), "holding a box");
        assert_eq!(p.comparator(), 15);
        assert_eq!(p.take(), Some("box"));
        // Still powered and cooling down: the lazy tick rechecks, but the cooldown holds it back
        // until 40 ticks after the pulse.
        assert!(p.button_cooldown > 0 && !p.can_send());
        let mut rechecks = 0;
        while p.button_cooldown > 0 {
            if p.tick().recheck {
                rechecks += 1;
            }
        }
        assert_eq!(rechecks, 2, "lazy ticks at 22 and 33");
        assert!(p.can_send());
        p.powered = false;
        assert!(!p.active(), "idle once unpowered");
    }

    #[test]
    fn a_powered_packager_rechecks_on_the_first_tick_then_every_eleven() {
        let mut p = Packager::<&str> {
            powered: true,
            ..Default::default()
        };
        let at: Vec<u32> = (1..=44).filter(|_| p.tick().recheck).collect();
        // `SmartBlockEntity` rate 10: `initialize` on the first tick, then every 11.
        assert_eq!(at, [1, 11, 22, 33, 44]);
    }

    #[test]
    fn an_unpowered_packager_never_rechecks() {
        let mut p = Packager::<&str>::default();
        assert!((1..=44).all(|_| !p.tick().recheck));
    }

    #[test]
    fn queued_boxes_leave_one_after_another() {
        let mut p = Packager::<&str>::default();
        p.send_or_queue("a");
        p.send_or_queue("b");
        p.queue.push_back(("c", 2));
        assert_eq!(p.queue.len(), 2);
        assert!(!p.too_busy(0, crate::stock::RequestType::Player));
        let mut out = Vec::new();
        for _ in 0..200 {
            if p.tick().done {
                out.push(p.take().unwrap());
            }
        }
        assert_eq!(out, ["a", "b", "c", "c"]);
        assert!(!p.active());
        // A held box keeps the queue waiting, without ticks.
        p.send_or_queue("d");
        for _ in 0..CYCLE {
            p.tick();
        }
        p.send_or_queue("e");
        assert!(!p.active(), "held, nothing to tick");
        assert_eq!(p.take(), Some("d"));
        assert!(p.active());
        p.queue.extend((0..10).map(|_| ("x", 1)));
        assert!(p.too_busy(0, crate::stock::RequestType::Restock));
    }

    #[test]
    fn unwrapping_slides_the_tray_in_and_blocks_meanwhile() {
        let mut p = Packager::<&str>::default();
        assert!(p.can_unwrap());
        p.unwrapped();
        assert!(!p.can_unwrap());
        assert!(!p.can_send());
        for _ in 0..CYCLE - 1 {
            p.tick();
        }
        assert!(p.tick().done);
        assert_eq!(p.held, None);
        assert!(p.can_unwrap());
        // The tray: out in the middle of the cycle, in at its ends.
        p.unwrapped();
        assert_eq!(p.tray_offset(0.0), 0.0);
        p.animation_ticks = 10;
        assert!(p.tray_offset(0.0) > 0.75, "{}", p.tray_offset(0.0));
    }

    /// A tray sliding out sounds at 19 and the hatch shuts at 5; sliding in, at 15 and 1.
    #[test]
    fn a_packager_sounds_as_its_tray_slides_each_way() {
        let played = |inward: bool| {
            (0..=CYCLE)
                .filter_map(|t| {
                    let a = audio(t, inward);
                    (!a.is_empty()).then_some((t, a))
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            played(false),
            vec![
                (5, vec![("minecraft:block.iron_trapdoor.close", 0.25, 0.75)]),
                (19, vec![("create:packager", 0.5, 0.75)]),
            ]
        );
        assert_eq!(
            played(true),
            vec![
                (1, vec![("minecraft:block.iron_trapdoor.close", 0.25, 0.75)]),
                (15, vec![("create:packager", 0.5, 0.75)]),
            ]
        );
    }
}
