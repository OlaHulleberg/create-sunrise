//! How Create's own item renderers move a tool's parts: the sand paper in use
//! (`SandPaperItemRenderer`), the worldshaper's lights and the block on its icon
//! (`WorldshaperItemRenderer`, `ZapperItemRenderer`), the wand's bits (`SymmetryWandItemRenderer`)
//! and the wrench's gear as a value is scrolled (`ScrollValueHandler.wrenchCog`). Poses are about
//! the item's centre, in blocks.

use crate::gadget::Step;

/// `SandPaperItem.getUseDuration`.
pub const POLISH_TICKS: i32 = 32;

/// Where the item being polished lies: on the icon, or before a hand's paper (`left`: the left
/// hand's in first person), `remaining` ticks before the polish is done.
pub fn polished_item(icon: bool, left: bool, remaining: i32, partial: f32) -> Vec<Step> {
    let mut steps = if icon {
        vec![Step::Move([0.0, 0.2, 1.0]), Step::Scale(0.75)]
    } else {
        vec![Step::Turn(1, if left { -40.0 } else { 40.0 })]
    };
    let time = remaining as f32 - partial + 1.0;
    if time / (POLISH_TICKS as f32) < 0.8 {
        let bob = -((time / 4.0 * std::f32::consts::PI).cos() * 0.1).abs();
        steps.push(Step::Move([if icon { bob } else { 0.0 }, bob, 0.0]));
    }
    steps
}

/// How the paper is turned in the first-person hand that polishes with it.
pub fn polishing_paper(left: bool) -> [Step; 4] {
    let side = if left { -1.0 } else { 1.0 };
    [
        Step::Move([side * 0.5, 0.0, -0.25]),
        Step::Turn(2, side * 40.0),
        Step::Turn(0, side * 10.0),
        Step::Turn(1, side * 90.0),
    ]
}

/// The packed light of a part that always glows (`LightTexture.FULL_BRIGHT`).
pub const FULL_BRIGHT: u32 = 15 << 4 | 15 << 20;

/// The packed light of the worldshaper's core: as far as its shot has gone while the player holds
/// it, else pulsing with the time in seconds.
pub fn core_light(shot: Option<f32>, seconds: f64) -> u32 {
    let lit = shot.unwrap_or_else(|| (seconds * 5.0).sin() as f32);
    let light = (15.0 * lit.clamp(0.0, 1.0)) as u32;
    light << 4 | light.max(4) << 20
}

/// Where the block the worldshaper uses is drawn on its icon.
pub const BLOCK_ON_ICON: [Step; 2] = [Step::Move([-0.3, -0.45, 0.0]), Step::Scale(0.25)];

/// The wand's bits: floating up and down as they turn.
pub fn wand_bits(seconds: f64) -> [Step; 2] {
    [
        Step::Move([0.0, seconds.sin() as f32 * 0.05, 0.0]),
        Step::Turn(1, ((seconds * -10.0) % 360.0) as f32),
    ]
}

/// The wrench's gear as values are scrolled on a board: Catnip's `PhysicalFloat` with a drag of
/// 0.3 and pushes spread over three ticks.
#[derive(Clone, Debug, Default)]
pub struct WrenchCog {
    last: f32,
    angle: f32,
    speed: f32,
    pushes: Vec<(u8, f32)>,
}

impl WrenchCog {
    /// The cursor moved from a value to another (`bump(3, -(to - from) * 10)`).
    pub fn scrolled(&mut self, from: i32, to: i32) {
        if from != to {
            let force = (from as f32 - to as f32) * 10.0;
            self.pushes.push((3, force / 3.0));
        }
    }

    pub fn tick(&mut self) {
        self.last = self.angle;
        let pushed: f32 = self.pushes.iter().map(|p| p.1).sum();
        self.speed += pushed - self.speed * 0.3;
        self.pushes.retain_mut(|p| {
            p.0 -= 1;
            p.0 > 0
        });
        self.angle += self.speed;
    }

    /// The gear's extra turn in degrees.
    pub fn at(&self, partial: f32) -> f32 {
        self.last + (self.angle - self.last) * partial
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_polished_item_bobs_in_the_last_four_fifths() {
        let bob = |icon, left, remaining| polished_item(icon, left, remaining, 0.0);
        // 32 ticks to go: still. 7 to go: `cos(2 pi)`, the deepest.
        assert_eq!(bob(false, false, 32), [Step::Turn(1, 40.0)]);
        assert_eq!(
            bob(false, true, 7),
            [Step::Turn(1, -40.0), Step::Move([0.0, -0.1, 0.0])]
        );
        assert_eq!(
            bob(true, false, 7),
            [
                Step::Move([0.0, 0.2, 1.0]),
                Step::Scale(0.75),
                Step::Move([-0.1, -0.1, 0.0])
            ]
        );
        // Half a tick on, it has moved.
        assert_ne!(
            polished_item(false, false, 7, 0.5),
            polished_item(false, false, 7, 0.0)
        );
        // Up again two ticks later.
        let Step::Move([_, y, _]) = bob(false, false, 5)[1] else {
            panic!()
        };
        assert!(y.abs() < 1e-6);
    }

    #[test]
    fn the_paper_turns_the_other_way_in_the_left_hand() {
        let side = |s: Step| match s {
            Step::Move([x, _, _]) => x,
            Step::Turn(_, d) => d,
            Step::Scale(_) => 0.0,
        };
        let sides = |left| polishing_paper(left).map(side);
        assert_eq!(sides(false), [0.5, 40.0, 10.0, 90.0]);
        assert_eq!(sides(true), [-0.5, -40.0, -10.0, -90.0]);
    }

    #[test]
    fn the_core_is_lit_by_the_shot_or_pulses() {
        assert_eq!(core_light(Some(1.0), 0.0), FULL_BRIGHT);
        // At rest in the player's hand: dark but for a little sky light.
        assert_eq!(core_light(Some(0.0), 0.3), 4 << 20);
        assert_eq!(core_light(Some(0.5), 0.3), 7 << 4 | 7 << 20);
        let quarter = std::f64::consts::PI / 10.0;
        assert_eq!(core_light(None, quarter), FULL_BRIGHT);
        assert_eq!(core_light(None, 3.0 * quarter), 4 << 20);
    }

    #[test]
    fn the_wand_s_bits_float_and_turn() {
        let up = std::f64::consts::FRAC_PI_2;
        let [Step::Move([_, y, _]), Step::Turn(axis, degrees)] = wand_bits(up) else {
            panic!()
        };
        assert!((y - 0.05).abs() < 1e-6 && axis == 1);
        assert!((f64::from(degrees) + 10.0 * up).abs() < 1e-4);
    }

    #[test]
    fn the_wrench_s_gear_runs_out_after_a_scroll() {
        let mut cog = WrenchCog::default();
        cog.scrolled(16, 16);
        cog.tick();
        assert_eq!(cog.at(1.0), 0.0);
        // One step up: a third of -10 a tick, for three ticks.
        cog.scrolled(16, 17);
        cog.tick();
        assert!((cog.at(1.0) + 10.0 / 3.0).abs() < 1e-4);
        assert!((cog.at(0.5) + 5.0 / 3.0).abs() < 1e-4);
        cog.tick();
        assert!((cog.at(1.0) + 10.0 / 3.0 * 2.7).abs() < 1e-4);
        (0..60).for_each(|_| cog.tick());
        // `force / drag` in all, and then it stands.
        assert!((cog.at(1.0) + 10.0 / 0.3).abs() < 1e-2, "{}", cog.at(1.0));
        assert!((cog.at(1.0) - cog.at(0.0)).abs() < 1e-3);
    }
}
