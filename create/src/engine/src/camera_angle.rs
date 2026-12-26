//! `/create util angle` (`CameraAngleCommand`, `CameraAngleAnimationService`): the player's view
//! turned step by step to an angle.

use crate::arm::shortest_angle_diff;

/// `Mth.wrapDegrees`.
fn wrap_degrees(angle: f32) -> f32 {
    (angle + 180.0).rem_euclid(360.0) - 180.0
}

/// `CameraAngleAnimationService.Mode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Linear,
    Exponential,
}

impl Mode {
    pub const NAMES: [&str; 2] = ["LINEAR", "EXPONENTIAL"];

    pub fn named(name: &str) -> Option<Mode> {
        match name {
            "LINEAR" => Some(Mode::Linear),
            "EXPONENTIAL" => Some(Mode::Exponential),
            _ => None,
        }
    }
}

/// What the command tells a client.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    Yaw(f32),
    Pitch(f32),
    /// The mode, and the speed if one was given.
    Mode(Mode, Option<f32>),
}

/// Catnip's angular `LerpedFloat`, chased from where the view was.
#[derive(Clone, Copy, Debug)]
struct Turn {
    before: f32,
    now: f32,
    target: f32,
    mode: Mode,
    speed: f32,
}

impl Turn {
    fn tick(&mut self) {
        self.before = self.now;
        let left = self.target - self.now;
        let next = match self.mode {
            Mode::Linear => self.now + left.clamp(-self.speed, self.speed),
            Mode::Exponential => self.now + left * self.speed,
        };
        // Too small a step to change the number would hold the view for good, as it can in Create.
        self.now = if left.abs() < 1.0e-5 || next == self.now {
            self.target
        } else {
            next
        };
    }

    fn settled(&self) -> bool {
        (self.before - self.target).abs() < 1.0e-5
    }
}

/// `CameraAngleAnimationService`: yaw and pitch.
#[derive(Clone, Copy, Debug, Default)]
pub struct CameraAngles {
    turns: [Option<Turn>; 2],
    mode: Mode,
    speed: f32,
}

impl CameraAngles {
    /// `view` is the player's yaw and pitch.
    pub fn order(&mut self, order: Order, view: [f32; 2]) {
        match order {
            Order::Yaw(to) => self.turn(0, to, view),
            Order::Pitch(to) => self.turn(1, to, view),
            Order::Mode(mode, speed) => {
                self.mode = mode;
                self.speed = speed.unwrap_or(self.speed);
            }
        }
    }

    /// `setYawTarget`, `setPitchTarget`: the shorter way round. A speed of 0 is the mode's own.
    fn turn(&mut self, axis: usize, to: f32, view: [f32; 2]) {
        let from = wrap_degrees(view[axis]);
        let own = match self.mode {
            Mode::Linear => 2.0,
            Mode::Exponential => 0.25,
        };
        self.turns[axis] = Some(Turn {
            before: from,
            now: from,
            target: from + shortest_angle_diff(from, wrap_degrees(to)),
            mode: self.mode,
            speed: if self.speed > 0.0 { self.speed } else { own },
        });
    }

    /// The view is let go where it is.
    pub fn stop(&mut self) {
        self.turns = [None; 2];
    }

    pub fn tick(&mut self) {
        for turn in self.turns.iter_mut().flatten() {
            turn.tick();
        }
    }

    /// The view `partial` of the way into the frames after the last tick; none while nothing turns.
    /// A turn is let go once it was shown where it ends.
    pub fn view(&mut self, partial: f32, view: [f32; 2]) -> Option<[f32; 2]> {
        if self.turns.iter().all(Option::is_none) {
            return None;
        }
        let shown = std::array::from_fn(|axis| {
            self.turns[axis].map_or(view[axis], |t| t.before + (t.now - t.before) * partial)
        });
        for turn in &mut self.turns {
            turn.take_if(|t| t.settled());
        }
        Some(shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(c: &mut CameraAngles, view: &mut [f32; 2]) -> usize {
        for ticks in 0..2000 {
            c.tick();
            match c.view(1.0, *view) {
                Some(v) => *view = v,
                None => return ticks,
            }
        }
        panic!("it still turns at {view:?}");
    }

    #[test]
    fn a_view_turns_the_shorter_way_at_two_degrees_a_tick_and_is_let_go() {
        let mut c = CameraAngles::default();
        let mut view = [530.0, 10.0];
        c.order(Order::Yaw(-170.0), view);
        c.tick();
        assert_eq!(c.view(1.0, view), Some([172.0, 10.0]));
        assert_eq!(c.view(0.5, view), Some([171.0, 10.0]));
        run(&mut c, &mut view);
        assert_eq!(view, [190.0, 10.0]);
    }

    #[test]
    fn the_last_step_is_shown_to_its_end_by_frames_that_never_fall_on_a_tick() {
        for frames in [1, 3] {
            let mut c = CameraAngles::default();
            let mut view = [0.0, 0.0];
            c.order(Order::Yaw(90.0), view);
            for _ in 0..60 {
                c.tick();
                for f in 0..frames {
                    let partial = (f as f32 + 0.5) / frames as f32;
                    view = c.view(partial, view).unwrap_or(view);
                }
            }
            assert_eq!(view, [90.0, 0.0]);
            assert_eq!(c.view(0.5, view), None);
        }
    }

    #[test]
    fn an_exponential_turn_ends_whatever_its_angle_and_speed() {
        for speed in [None, Some(0.1), Some(0.01), Some(0.0)] {
            for to in [-179.9, -90.0, 0.3, 123.456, 179.99] {
                let mut c = CameraAngles::default();
                let mut view = [-3.7, 0.0];
                c.order(Order::Mode(Mode::Exponential, speed), view);
                c.order(Order::Yaw(to), view);
                c.order(Order::Pitch(45.0), view);
                run(&mut c, &mut view);
                assert!((wrap_degrees(view[0] - to)).abs() < 1.0e-3, "{view:?} {to}");
                assert!((view[1] - 45.0).abs() < 1.0e-3);
            }
        }
    }
}
