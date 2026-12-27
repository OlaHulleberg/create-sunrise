//! What the potato cannon and the worldshaper do in the hands that fire them
//! (`ShootableGadgetRenderHandler`, `PotatoCannonRenderHandler`, `ZapperRenderHandler`): the
//! recoil, where the arm and the tool are held, and the worldshaper's beam.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gadget {
    PotatoCannon,
    Worldshaper,
}

/// One gadget's animation in each physical hand: the left, then the right.
#[derive(Clone, Copy, Debug, Default)]
pub struct Recoil {
    now: [f32; 2],
    last: [f32; 2],
    /// `dontReequip`: the use was predicted, so the tool isn't lowered for the stack it changes.
    held_up: [bool; 2],
}

impl Recoil {
    pub fn tick(&mut self) {
        self.last = self.now;
        self.now = self.now.map(|v| v * 0.8);
    }

    pub fn shoot(&mut self, right: bool) {
        self.now[usize::from(right)] = 0.2;
        self.held_up[usize::from(right)] = false;
    }

    /// `dontAnimateItem`.
    pub fn hold_up(&mut self, right: bool) {
        self.held_up[usize::from(right)] = true;
    }

    /// `getAnimation`.
    pub fn at(&self, right: bool, partial: f32) -> f32 {
        let i = usize::from(right);
        self.last[i] + (self.now[i] - self.last[i]) * partial
    }

    /// `getAnimationProgress`: how far the shot has the tool's moving part turned, 0 to 1.
    pub fn progress(&self, right: bool, partial: f32) -> f32 {
        (self.at(right, partial) * 5.0).clamp(0.0, 1.0)
    }

    /// How far the hand is lowered, of the game's `equip`.
    pub fn lowered(&self, right: bool, equip: f32) -> f32 {
        let i = usize::from(right);
        if self.now[i] > 0.01 || self.held_up[i] {
            0.0
        } else {
            equip
        }
    }
}

/// One step of a pose, in blocks and degrees; the axis is x, y or z.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Move([f32; 3]),
    Turn(usize, f32),
    Scale(f32),
}

/// What a hand's frame says: the physical hand, the swing, how far it is lowered and the recoil.
#[derive(Clone, Copy, Debug)]
pub struct Held {
    pub right: bool,
    pub swing: f32,
    pub lowered: f32,
    pub recoil: f32,
}

impl Held {
    fn flip(&self) -> f32 {
        if self.right { 1.0 } else { -1.0 }
    }

    /// Where the swing has the hand, before `forward`, and its two turns.
    fn reach(&self, forward: f32) -> (Step, f32, f32) {
        use std::f32::consts::PI;
        let root = self.swing.sqrt();
        let at = [
            self.flip() * (-0.3 * (root * PI).sin() + 0.64 - 0.1),
            0.4 * (root * PI * 2.0).sin() - 0.4 - 0.6 * self.lowered,
            -0.4 * (self.swing * PI).sin() - 0.72 + forward + self.recoil,
        ];
        let turned = (root * PI).sin();
        let rolled = (self.swing * self.swing * PI).sin();
        (Step::Move(at), turned, rolled)
    }

    /// The arm that holds the gadget (`onRenderPlayerHand`, then `transformHand`).
    pub fn arm(&self, gadget: Gadget) -> Vec<Step> {
        let flip = self.flip();
        let (at, turned, rolled) = self.reach(0.3);
        let mut steps = vec![
            at,
            Step::Turn(1, flip * 75.0),
            Step::Turn(1, flip * turned * 70.0),
            Step::Turn(2, flip * rolled * -20.0),
            Step::Move([-flip, 3.6, 3.5]),
            Step::Turn(2, flip * 120.0),
            Step::Turn(0, 200.0),
            Step::Turn(1, flip * -135.0),
            Step::Move([flip * 5.6, 0.0, 0.0]),
            Step::Turn(1, flip * 40.0),
        ];
        if gadget == Gadget::PotatoCannon {
            steps.extend([
                Step::Move([flip * -0.09, -0.275, -0.25]),
                Step::Turn(2, flip * -10.0),
            ]);
        }
        steps
    }

    /// The gadget itself (`onRenderPlayerHand`, then `transformTool`).
    pub fn tool(&self, gadget: Gadget) -> Vec<Step> {
        let flip = self.flip();
        let (at, turned, rolled) = self.reach(-0.1);
        let mut steps = vec![
            at,
            Step::Turn(1, flip * turned * 70.0),
            Step::Turn(2, flip * rolled * -20.0),
        ];
        match gadget {
            Gadget::PotatoCannon => steps.extend([
                Step::Move([flip * -0.1, 0.0, 0.14]),
                Step::Scale(0.75),
                Step::Turn(0, self.recoil * 80.0),
            ]),
            Gadget::Worldshaper => steps.extend([
                Step::Move([flip * -0.1, 0.1, -0.4]),
                Step::Turn(1, flip * 5.0),
            ]),
        }
        steps
    }
}

/// `ZapperRenderHandler.LaserBeam` and its line (`EndChasingLineOutline`), which runs after its
/// far end and thins out.
#[derive(Clone, Copy, Debug)]
pub struct Beam {
    from: [f64; 3],
    to: [f64; 3],
    intensity: f32,
    progress: [f32; 2],
    width: f32,
}

impl Beam {
    pub fn new(from: [f64; 3], to: [f64; 3]) -> Self {
        Beam {
            from,
            to,
            intensity: 1.0,
            progress: [0.0; 2],
            width: 0.0,
        }
    }

    /// Whether it is still seen.
    pub fn tick(&mut self) -> bool {
        if self.intensity < 0.1 {
            return false;
        }
        self.progress = [self.progress[1], 1.0 - self.intensity];
        self.width = self.intensity / 8.0;
        self.intensity *= 0.6;
        true
    }

    /// The line's two ends and its width.
    pub fn line(&self, partial: f32) -> ([f64; 3], [f64; 3], f32) {
        let [was, is] = self.progress;
        let along = f64::from(was + (is - was) * partial);
        let start = [0, 1, 2].map(|i| self.from[i] + (self.to[i] - self.from[i]) * along);
        (start, self.to, self.width)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shot_kicks_its_own_hand_and_dies_down() {
        let mut r = Recoil::default();
        r.shoot(true);
        assert_eq!((r.at(true, 1.0), r.at(false, 1.0)), (0.2, 0.0));
        assert_eq!(r.progress(true, 1.0), 1.0);
        r.tick();
        assert!((r.at(true, 0.5) - 0.18).abs() < 1e-6);
        assert!((r.at(true, 1.0) - 0.16).abs() < 1e-6);
        for _ in 0..20 {
            r.tick();
        }
        assert!(r.at(true, 1.0) < 0.01);
    }

    #[test]
    fn a_used_gadget_is_not_lowered_for_its_changed_stack() {
        let mut r = Recoil::default();
        assert_eq!(r.lowered(true, 0.7), 0.7);
        r.hold_up(true);
        assert_eq!((r.lowered(true, 0.7), r.lowered(false, 0.7)), (0.0, 0.7));
        r.shoot(true);
        assert_eq!(r.lowered(true, 0.7), 0.0);
        for _ in 0..20 {
            r.tick();
        }
        assert_eq!(r.lowered(true, 0.7), 0.7);
    }

    #[test]
    fn the_recoil_pushes_arm_and_tool_back_and_tips_the_cannon() {
        let held = |right, recoil| Held {
            right,
            swing: 0.0,
            lowered: 0.0,
            recoil,
        };
        let z = |steps: &[Step]| match steps[0] {
            Step::Move(v) => v[2],
            _ => unreachable!(),
        };
        for gadget in [Gadget::PotatoCannon, Gadget::Worldshaper] {
            for part in [Held::arm, Held::tool] {
                let back = z(&part(&held(true, 0.2), gadget)) - z(&part(&held(true, 0.0), gadget));
                assert!((back - 0.2).abs() < 1e-6);
            }
        }
        let tool = held(true, 0.2).tool(Gadget::PotatoCannon);
        assert_eq!(tool.last(), Some(&Step::Turn(0, 16.0)));
        let left = held(false, 0.0).tool(Gadget::Worldshaper);
        assert_eq!(left[3], Step::Move([0.1, 0.1, -0.4]));
    }

    #[test]
    fn a_beam_runs_after_its_end_and_goes_out() {
        let mut b = Beam::new([0.0; 3], [10.0, 0.0, 0.0]);
        assert!(b.tick());
        assert_eq!(b.line(1.0), ([0.0; 3], [10.0, 0.0, 0.0], 0.125));
        assert!(b.tick());
        let (from, to, width) = b.line(0.5);
        assert!((from[0] - 2.0).abs() < 1e-5 && to[0] == 10.0);
        assert!((width - 0.075).abs() < 1e-6);
        let ticks = 2 + std::iter::from_fn(|| b.tick().then_some(())).count();
        assert_eq!(ticks, 5);
    }
}
