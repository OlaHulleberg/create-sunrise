//! Numbers and options a screen changes with the wheel (`ScrollInput`, `SelectionScrollInput`).

/// `withShiftStep`'s default.
pub const SHIFT_STEP: i32 = 5;

/// A `ScrollInput`: a state from `min` up to but not including `max`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollInput {
    min: i32,
    max: i32,
    /// What a step with shift ends on a multiple of (`shiftStep`).
    shift_step: i32,
    /// How far a step goes without and with shift (`withStepFunction`).
    steps: [i32; 2],
    inverted: bool,
}

impl ScrollInput {
    pub const fn new(min: i32, max: i32) -> ScrollInput {
        ScrollInput {
            min,
            max,
            shift_step: SHIFT_STEP,
            steps: [1, SHIFT_STEP],
            inverted: false,
        }
    }

    /// A `SelectionScrollInput` of `options`: the wheel down moves on.
    pub const fn options(options: usize) -> ScrollInput {
        ScrollInput::new(0, options as i32).inverted()
    }

    pub const fn inverted(mut self) -> ScrollInput {
        self.inverted = true;
        self
    }

    /// `withShiftStep`, with the standard step.
    pub const fn with_shift_step(mut self, by: i32) -> ScrollInput {
        self.shift_step = by;
        self.steps[1] = by;
        self
    }

    /// `withStepFunction`: a step without and with shift, which still ends on a multiple of the
    /// shift step.
    pub const fn with_steps(mut self, plain: i32, shifted: i32) -> ScrollInput {
        self.steps = [plain, shifted];
        self
    }

    /// `mouseScrolled`: the state after a notch of the wheel, if it moves.
    pub fn scrolled(&self, state: i32, up: bool, shift: bool) -> Option<i32> {
        let step = self.steps[usize::from(shift)];
        let mut next = if up == self.inverted {
            state.saturating_sub(step)
        } else {
            state.saturating_add(step)
        };
        if shift {
            next -= next % self.shift_step.max(1);
        }
        let next = next.min(self.max - 1).max(self.min);
        (next != state).then_some(next)
    }

    /// The pitch `AllSoundEvents.SCROLL_VALUE` is played at for a new state.
    pub fn pitch(&self, state: i32) -> f32 {
        let span = self.max.saturating_sub(self.min).max(1);
        1.5 + 0.1 * state.saturating_sub(self.min) as f32 / span as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notch_goes_as_far_as_scroll_input_s() {
        let plain = ScrollInput::new(0, 121);
        let delay = plain.with_shift_step(15);
        let throttle = ScrollInput::new(5, 101).with_steps(5, 25);
        let expiry = ScrollInput::new(-1, 31);
        let options = ScrollInput::options(3);
        for (input, state, up, shift, next) in [
            (plain, 7, true, false, Some(8)),
            (plain, 7, true, true, Some(10)),
            (plain, 7, false, true, Some(0)),
            (plain, 120, true, false, None),
            (delay, 7, true, true, Some(15)),
            (delay, 15, true, true, Some(30)),
            (delay, 118, true, true, Some(120)),
            (throttle, 50, true, false, Some(55)),
            (throttle, 50, true, true, Some(75)),
            (throttle, 90, true, true, Some(100)),
            (throttle, 20, false, true, Some(5)),
            (expiry, -1, true, true, Some(0)),
            (expiry, 3, false, true, Some(0)),
            (expiry, 0, false, true, Some(-1)),
            (options, 0, true, false, None),
            (options, 0, false, false, Some(1)),
            (options, 0, false, true, Some(2)),
            (options, 2, true, true, Some(0)),
        ] {
            assert_eq!(
                input.scrolled(state, up, shift),
                next,
                "{input:?} from {state}, up {up}, shift {shift}"
            );
        }
    }

    #[test]
    fn the_ends_of_int_hold() {
        let all = ScrollInput::new(i32::MAX - 1, i32::MAX).with_steps(i32::MAX, i32::MAX);
        assert_eq!(all.scrolled(i32::MAX - 1, true, false), None);
        assert_eq!(all.scrolled(i32::MAX - 1, false, true), None);
        assert_eq!(all.pitch(i32::MAX - 1), 1.5);
    }
}
