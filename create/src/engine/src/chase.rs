//! Catnip's `LerpedFloat` chasing with `Chaser.EXP`, as a client keeps one for a tank's fluid level
//! (`FluidTankBlockEntity.fluidLevel`, 0.5), a boiler's gauge (`BoilerData.gauge`, 0.125) and the
//! tanks of a basin, a spout and a drain (`TankSegment.fluidLevel`, 0.25).

/// Below this far from its target a chase counts as arrived.
const ARRIVED: f32 = 1.0 / 512.0;

/// A value chasing a target: each tick it covers `speed` of what is left (`Chaser.EXP`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExpChase {
    from: f32,
    since: f64,
    target: f32,
    speed: f32,
    settled: bool,
}

impl ExpChase {
    /// `LerpedFloat.linear().startWithValue(start)` at tick time `now`, chasing nothing yet.
    pub fn starting_at(start: f32, now: f64) -> Self {
        ExpChase {
            from: start,
            since: now,
            target: start,
            speed: 0.0,
            settled: false,
        }
    }

    /// `chase(target, speed, EXP)`: a new target is chased from where the value is at `now`.
    pub fn chase(&mut self, target: f32, speed: f32, now: f64) {
        if self.target != target {
            *self = ExpChase {
                from: self.value(now),
                since: now,
                target,
                speed,
                settled: false,
            };
        }
    }

    fn value(&self, now: f64) -> f32 {
        let ticks = (now - self.since).max(0.0);
        self.target + (self.from - self.target) * f64::from(1.0 - self.speed).powf(ticks) as f32
    }

    /// The value at tick time `now`: the target once it is near enough.
    pub fn shown(&mut self, now: f64) -> f32 {
        let value = self.value(now);
        self.settled = (value - self.target).abs() < ARRIVED;
        if self.settled { self.target } else { value }
    }

    /// Whether it has yet to arrive at `target`, which it may not chase yet.
    pub fn moves_to(&self, target: f32) -> bool {
        !self.settled || self.target != target
    }

    /// Whether the last [`shown`](Self::shown) had arrived.
    pub fn settled(&self) -> bool {
        self.settled
    }
}

/// A value going to a target at a steady `speed` a tick (`Chaser.LINEAR`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinearChase {
    from: f32,
    since: f64,
    target: f32,
    speed: f32,
}

impl LinearChase {
    /// Standing at `start`.
    pub fn starting_at(start: f32, speed: f32) -> Self {
        LinearChase {
            from: start,
            since: 0.0,
            target: start,
            speed,
        }
    }

    /// The value at tick time `now`, on its way to `target` from where it was.
    pub fn at(&mut self, target: f32, now: f64) -> f32 {
        if self.target != target {
            self.from = self.value(now);
            self.since = now;
            self.target = target;
        }
        self.value(now)
    }

    fn value(&self, now: f64) -> f32 {
        let gone = self.speed * (now - self.since).max(0.0) as f32;
        let left = self.target - self.from;
        self.from + left.clamp(-gone, gone)
    }

    /// Whether it has yet to arrive at `now`.
    pub fn moves(&self, now: f64) -> bool {
        self.value(now) != self.target
    }
}

/// A tank's drawn level on a client (`FluidTankBlockEntity.fluidLevel`, chasing its fill at 0.5):
/// it starts at the fill when first seen, when the tank's size changes, and when the server says
/// the level is forced again (`ForceFluidLevel`: `forced` is a number it has not drawn).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TankLevel {
    size: (u8, u8),
    forced: i32,
    chase: ExpChase,
}

impl TankLevel {
    /// A tank first seen at tick time `now`, at its fill.
    pub fn new(size: (u8, u8), forced: i32, fill: f32, now: f64) -> Self {
        TankLevel {
            size,
            forced,
            chase: ExpChase::starting_at(fill, now),
        }
    }

    /// The level at `now` for a tank of `size` and `forced` whose fill is `fill`, and whether it
    /// has arrived.
    pub fn at(&mut self, size: (u8, u8), forced: i32, fill: f32, now: f64) -> (f32, bool) {
        if (self.size, self.forced) != (size, forced) {
            *self = TankLevel::new(size, forced, fill, now);
        }
        self.chase.chase(fill, 0.5, now);
        let shown = self.chase.shown(now);
        (shown, self.chase.settled())
    }

    /// Whether the last [`at`](Self::at) had arrived.
    pub fn settled(&self) -> bool {
        self.chase.settled()
    }

    /// Whether the next [`at`](Self::at) of the same leaves it on its way.
    pub fn moves(&self, size: (u8, u8), forced: i32, fill: f32) -> bool {
        (self.size, self.forced) == (size, forced) && self.chase.moves_to(fill)
    }
}

/// The levels a client draws of a block's inner tanks (`SmartFluidTankBehaviour.TankSegment`):
/// each fluid chases its fill at 0.25, one no longer held (`renderedFluid`) until it is gone. The
/// block starts at its fills when first seen.
#[derive(Clone, Debug, PartialEq)]
pub struct Segments<F> {
    tanks: usize,
    levels: Vec<(F, ExpChase)>,
}

impl<F: Copy + PartialEq> Segments<F> {
    /// A block of `tanks` tanks first seen at tick time `now`, holding `held` (each fluid's part of
    /// its tank).
    pub fn new(tanks: usize, held: &[(F, f32)], now: f64) -> Self {
        let levels = held
            .iter()
            .map(|(f, fill)| (*f, ExpChase::starting_at(*fill, now)))
            .collect();
        Segments { tanks, levels }
    }

    /// The fluids to draw at `now` and their levels, as the block holds `held`.
    pub fn at(&mut self, held: &[(F, f32)], now: f64) -> Vec<(F, f32)> {
        let is_held = |f: F| held.iter().any(|h| h.0 == f);
        for (fluid, fill) in held {
            let known = self.levels.iter().position(|l| l.0 == *fluid);
            // With every tank taken, a new fluid goes on from the level of the one it replaces.
            let at = known.or_else(|| {
                (self.levels.len() >= self.tanks)
                    .then(|| self.levels.iter().position(|l| !is_held(l.0)))
                    .flatten()
            });
            let i = at.unwrap_or_else(|| {
                let empty = ExpChase::starting_at(0.0, now);
                self.levels.push((*fluid, empty));
                self.levels.len() - 1
            });
            self.levels[i].0 = *fluid;
            self.levels[i].1.chase(*fill, 0.25, now);
        }
        let mut shown = Vec::with_capacity(self.levels.len());
        self.levels.retain_mut(|(fluid, level)| {
            let held = is_held(*fluid);
            if !held {
                level.chase(0.0, 0.25, now);
            }
            let value = level.shown(now);
            if value > 0.0 {
                shown.push((*fluid, value));
            }
            held || !level.settled()
        });
        shown
    }

    /// Whether the levels are not yet those of `held`.
    pub fn moves(&self, held: &[(F, f32)]) -> bool {
        self.levels.len() != held.len()
            || held.iter().any(|(f, fill)| {
                !self
                    .levels
                    .iter()
                    .any(|(g, l)| g == f && l.settled() && l.target == *fill)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_of_what_is_left_is_covered_each_tick() {
        let mut level = ExpChase::starting_at(0.0, 10.0);
        level.chase(1.0, 0.5, 10.0);
        assert_eq!(level.shown(10.0), 0.0);
        assert_eq!(level.shown(11.0), 0.5);
        assert_eq!(level.shown(12.0), 0.75);
        assert_eq!(level.shown(13.0), 0.875);
        assert!(!level.settled());
    }

    #[test]
    fn an_eighth_is_covered_each_tick_at_the_gauges_speed() {
        let mut gauge = ExpChase::starting_at(0.0, 0.0);
        gauge.chase(1.0, 0.125, 0.0);
        assert_eq!(gauge.shown(1.0), 0.125);
        assert_eq!(gauge.shown(2.0), 0.234375);
    }

    #[test]
    fn a_new_target_is_chased_from_where_the_value_is() {
        let mut level = ExpChase::starting_at(1.0, 0.0);
        level.chase(0.0, 0.5, 0.0);
        assert_eq!(level.shown(2.0), 0.25);
        level.chase(1.0, 0.5, 2.0);
        assert_eq!(level.shown(3.0), 0.625);
    }

    #[test]
    fn it_arrives_once_within_a_512th() {
        let mut level = ExpChase::starting_at(0.0, 0.0);
        level.chase(1.0, 0.5, 0.0);
        // 1 - 0.5^9 is exactly 1/512 short.
        assert_eq!(level.shown(9.0), 1.0 - 0.001953125);
        assert!(!level.settled());
        assert_eq!(level.shown(10.0), 1.0);
        assert!(level.settled());
    }

    #[test]
    fn the_same_target_changes_nothing() {
        let mut level = ExpChase::starting_at(0.0, 0.0);
        level.chase(1.0, 0.5, 0.0);
        level.chase(1.0, 0.5, 3.0);
        assert_eq!(level.shown(3.0), 0.875);
    }

    #[test]
    fn a_tank_first_seen_resized_or_forced_starts_at_its_fill() {
        let mut level = TankLevel::new((1, 1), 0, 0.75, 100.0);
        assert_eq!(level.at((1, 1), 0, 0.75, 100.0), (0.75, true));
        // A new fill is eased to by halves.
        assert_eq!(level.at((1, 1), 0, 0.25, 200.0), (0.75, false));
        assert_eq!(level.at((1, 1), 0, 0.25, 201.0), (0.5, false));
        // A new size, or a new number, starts over at the fill.
        assert_eq!(level.at((2, 3), 0, 0.125, 202.0), (0.125, true));
        assert_eq!(level.at((2, 3), 0, 1.0, 203.0), (0.125, false));
        assert_eq!(level.at((2, 3), 1, 0.5, 204.0), (0.5, true));
        assert!(level.settled());
    }

    /// Issue #1011: a level at rest is on its way as soon as a new fill is told, before it is
    /// next asked where it is.
    #[test]
    fn a_tank_told_of_a_new_fill_moves_before_it_is_shown() {
        let mut level = TankLevel::new((1, 1), 0, 0.0, 100.0);
        level.at((1, 1), 0, 0.0, 100.0);
        assert!(!level.moves((1, 1), 0, 0.0));
        assert!(level.moves((1, 1), 0, 1.0));
        // One resized or forced is at its fill at once.
        assert!(!level.moves((2, 2), 0, 1.0));
        assert!(!level.moves((1, 1), 1, 1.0));
        level.at((1, 1), 0, 1.0, 101.0);
        assert!(level.moves((1, 1), 0, 1.0));
        level.at((1, 1), 0, 1.0, 120.0);
        assert!(!level.moves((1, 1), 0, 1.0));
    }

    #[test]
    fn a_stickers_piston_goes_out_and_back_at_two_fifths_a_tick() {
        let mut p = LinearChase::starting_at(0.0, 0.4);
        assert_eq!(p.at(0.0, 5.0), 0.0);
        assert!(!p.moves(5.0));
        assert_eq!(p.at(1.0, 10.0), 0.0);
        assert_eq!(p.at(1.0, 11.0), 0.4);
        // Called back halfway, it turns round where it is.
        assert_eq!(p.at(0.0, 12.0), 0.8);
        assert_eq!(p.at(0.0, 13.0), 0.4);
        assert!(p.moves(13.0));
        assert_eq!(p.at(0.0, 14.0), 0.0);
        assert!(!p.moves(14.0));
    }

    #[test]
    fn a_basins_fluid_eases_in_and_out_by_quarters() {
        let mut s = Segments::new(4, &[('w', 1.0)], 0.0);
        assert_eq!(s.at(&[('w', 1.0)], 0.0), [('w', 1.0)]);
        assert!(!s.moves(&[('w', 1.0)]));
        // It turns into another: the one drains as the other fills.
        assert!(s.moves(&[('t', 1.0)]));
        s.at(&[('t', 1.0)], 10.0);
        assert_eq!(s.at(&[('t', 1.0)], 11.0), [('w', 0.75), ('t', 0.25)]);
        assert!(s.moves(&[('t', 1.0)]));
        assert_eq!(s.at(&[('t', 1.0)], 100.0), [('t', 1.0)]);
        assert!(!s.moves(&[('t', 1.0)]));
        // Emptied, and filled again from nothing.
        s.at(&[], 100.0);
        assert_eq!(s.at(&[], 101.0), [('t', 0.75)]);
        assert_eq!(s.at(&[], 200.0), []);
        assert!(!s.moves(&[]));
        s.at(&[('t', 0.5)], 200.0);
        assert_eq!(s.at(&[('t', 0.5)], 201.0), [('t', 0.125)]);
    }

    #[test]
    fn a_new_fluid_in_a_spouts_only_tank_goes_on_from_the_old_ones_level() {
        let mut s = Segments::new(1, &[('w', 1.0)], 0.0);
        s.at(&[('w', 1.0)], 0.0);
        s.at(&[('l', 0.0)], 10.0);
        assert_eq!(s.at(&[('l', 0.0)], 11.0), [('l', 0.75)]);
    }
}
