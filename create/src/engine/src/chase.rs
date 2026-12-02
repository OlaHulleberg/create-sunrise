//! Catnip's `LerpedFloat` chasing with `Chaser.EXP`, as a client keeps one for a tank's fluid level
//! (`FluidTankBlockEntity.fluidLevel`, 0.5) and a boiler's gauge (`BoilerData.gauge`, 0.125).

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

    /// Whether the last [`shown`](Self::shown) had arrived.
    pub fn settled(&self) -> bool {
        self.settled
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
}
