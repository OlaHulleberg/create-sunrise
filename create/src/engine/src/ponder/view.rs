//! How a scene lies on the screen (`PonderScene.SceneTransform`), and what the mouse points at.

use super::stage::{Section, Stage};
use super::{Point, Pos, add};
use crate::blueprint::clip;

/// The tilt of a scene, and a block's size in it.
pub const TILT: f64 = 35.0;
pub const SCALE: f64 = 30.0;
/// The way a scene slides in for another, in degrees about y.
const SLIDE: f64 = 55.0;
const DEPTH: f64 = 200.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub screen: [f64; 2],
    /// Degrees about y.
    pub turn: f64,
    /// What stands in the middle of the screen when the scene doesn't slide.
    middle: Point,
    /// How far the scene has slid, in pixels.
    slide: f64,
}

pub(crate) fn rotate(v: Point, axis: usize, degrees: f64) -> Point {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
    let mut out = v;
    out[a] = v[a] * cos - v[b] * sin;
    out[b] = v[a] * sin + v[b] * cos;
    out
}

impl View {
    pub fn new(stage: &Stage, screen: [f64; 2], slide: f64, partial: f32) -> View {
        let program = stage.program();
        let [x, z, size] = program.plate.map(f64::from);
        View {
            screen,
            turn: f64::from(stage.camera.at(partial)),
            middle: [
                size / 2.0 + x,
                1.0 - f64::from(program.lift),
                size / 2.0 + z,
            ],
            slide,
        }
    }

    fn slid(&self) -> Point {
        rotate(rotate([self.slide, 0.0, 0.0], 1, SLIDE), 0, -TILT)
    }

    /// Where a point of the scene is on the screen.
    pub fn screen(&self, at: Point) -> [f64; 2] {
        let v: Point = std::array::from_fn(|i| (at[i] - self.middle[i]) * SCALE);
        let v = rotate(rotate([v[0], -v[1], v[2]], 1, self.turn), 0, -TILT);
        let slid = self.slid();
        std::array::from_fn(|i| self.screen[i] / 2.0 + slid[i] + v[i])
    }

    /// The point of the scene at a place on the screen, so far toward who looks.
    pub fn scene(&self, at: [f64; 2], depth: f64) -> Point {
        let slid = self.slid();
        let v = [
            at[0] - self.screen[0] / 2.0 - slid[0],
            at[1] - self.screen[1] / 2.0 - slid[1],
            depth - DEPTH - slid[2],
        ];
        let v = rotate(rotate(v, 0, TILT), 1, -self.turn);
        add(self.middle, [v[0], -v[1], v[2]].map(|v| v / SCALE))
    }

    /// The point of the scene the middle of the screen shows.
    pub fn center(&self) -> Point {
        self.scene(self.screen.map(|v| v / 2.0), DEPTH)
    }

    /// The line behind a place on the screen, from the front.
    pub fn line(&self, at: [f64; 2]) -> [Point; 2] {
        [self.scene(at, 1000.0), self.scene(at, -100.0)]
    }
}

impl Section {
    /// Where a point of the scene is in the section, which has moved and turned.
    fn undone(&self, at: Point, partial: f32) -> Point {
        let moved = add(self.moved(partial), self.center);
        let turn = self.turn.at(partial);
        let v = std::array::from_fn(|i| at[i] - moved[i]);
        let v = (0..3).fold(v, |v, axis| rotate(v, axis, -turn[axis]));
        add(v, self.center)
    }

    /// Where a point of the section is in the scene.
    pub fn placed(&self, at: Point, partial: f32) -> Point {
        let turn = self.turn.at(partial);
        let v = std::array::from_fn(|i| at[i] - self.center[i]);
        let v = (0..3).rev().fold(v, |v, axis| rotate(v, axis, turn[axis]));
        add(v, add(self.moved(partial), self.center))
    }
}

/// The block the mouse points at, and the section it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pick {
    pub section: usize,
    pub at: Pos,
    /// It is the floor, which has nothing to say.
    pub floor: bool,
}

/// `PonderScene.rayTraceScene`, a block's shape from `shape`.
pub fn pick(stage: &Stage, line: [Point; 2], shape: impl Fn(Pos) -> Vec<[f64; 6]>) -> Option<Pick> {
    let mut best: Option<(f64, Pick)> = None;
    for (section, s) in stage.sections.iter().enumerate().filter(|(_, s)| s.shown()) {
        let [from, to] = line.map(|p| s.undone(p, 0.0));
        for at in &s.cells {
            for b in shape(*at) {
                let b = std::array::from_fn(|i| b[i] + f64::from(at[i % 3]));
                let Some(hit) = clip(&b, from, to) else {
                    continue;
                };
                let far: f64 = (0..3).map(|i| (hit[i] - from[i]).powi(2)).sum();
                if best.is_none_or(|(b, _)| far < b) {
                    let [x, z, size] = stage.program().plate;
                    let floor = at[1] == 0
                        && (x..x + size).contains(&at[0])
                        && (z..z + size).contains(&at[2]);
                    let at = *at;
                    best = Some((far, Pick { section, at, floor }));
                }
            }
        }
    }
    best.map(|(_, pick)| pick)
}

#[cfg(test)]
mod tests {
    use super::super::program::tests::program;
    use super::super::select::Bounds;
    use super::super::stage::{Blocks, Cell, World};
    use super::*;

    struct Plain;
    impl Blocks for Plain {
        fn entity(&self, _: &str) -> Option<String> {
            None
        }
    }

    fn stage(steps: &str) -> Stage {
        let world: World = (0..25)
            .map(|i| [i % 5, 0, i / 5])
            .chain([[2, 1, 2]])
            .map(|p| (p, Cell::default()))
            .collect();
        let bounds = Bounds::of(world.keys().copied());
        let mut s = Stage::new(program(&format!("plate 0,0,5\n{steps}")), world, bounds);
        for _ in 0..40 {
            s.tick(&mut Plain);
        }
        s
    }

    fn near(a: &[f64], b: &[f64]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
    }

    #[test]
    fn the_middle_of_the_plates_top_is_the_middle_of_the_screen() {
        let view = View::new(&stage("idle 90"), [400.0, 300.0], 0.0, 1.0);
        assert!(near(&view.screen([2.5, 1.0, 2.5]), &[200.0, 150.0]));
        assert!(near(&view.center(), &[2.5, 1.0, 2.5]));
        let up = view.screen([2.5, 2.0, 2.5]);
        assert!(near(
            &up,
            &[200.0, 150.0 - 30.0 * 35.0f64.to_radians().cos()]
        ));
        let x = view.screen([3.5, 1.0, 2.5]);
        assert!(x[0] < 200.0 && x[1] < 150.0, "{x:?}");
        let z = view.screen([2.5, 1.0, 3.5]);
        assert!(z[0] > 200.0 && z[1] < 150.0, "{z:?}");
    }

    #[test]
    fn a_place_on_the_screen_leads_back_to_the_scene() {
        for slide in [0.0, 120.0] {
            let view = View::new(&stage("idle 90"), [400.0, 300.0], slide, 1.0);
            let [front, back] = view.line([170.0, 90.0]);
            assert!(near(&view.screen(front), &[170.0, 90.0]));
            assert!(near(&view.screen(back), &[170.0, 90.0]));
            assert!(front[1] > back[1]);
            assert!(near(&view.screen(view.center()), &[200.0, 150.0]));
        }
    }

    #[test]
    fn a_scene_slides_to_the_right() {
        let s = stage("idle 90");
        let at = |slide| View::new(&s, [400.0, 300.0], slide, 1.0).screen([2.5, 1.0, 2.5]);
        let (x, y) = (55.0f64.to_radians(), 35.0f64.to_radians());
        let want = [200.0 + 100.0 * x.cos(), 150.0 - 100.0 * x.sin() * y.sin()];
        assert!(near(&at(100.0), &want));
    }

    fn whole(_: Pos) -> Vec<[f64; 6]> {
        vec![[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]]
    }

    fn pointed(s: &Stage, at: Point) -> Option<Pick> {
        let view = View::new(s, [400.0, 300.0], 0.0, 1.0);
        pick(s, view.line(view.screen(at)), whole)
    }

    #[test]
    fn the_mouse_picks_the_block_in_front() {
        let s = stage("show *,0,*..*,0,* up\nshow 2,1,2 down 3\nidle 90");
        let block = Pick {
            section: 2,
            at: [2, 1, 2],
            floor: false,
        };
        assert_eq!(pointed(&s, [2.5, 2.0, 2.5]), Some(block));
        let floor = pointed(&s, [4.5, 1.0, 0.5]).unwrap();
        assert_eq!((floor.at, floor.floor), ([4, 0, 0], true));
        assert_eq!(pointed(&s, [9.5, 1.0, 9.5]), None);
    }

    #[test]
    fn a_moved_and_turned_section_is_picked_where_it_is() {
        let s = stage("show 0,0,0..4,0,0 down 3\nturn 3 0,90,0 1\nmove 3 0,2,1 1\nidle 90");
        let to = s.sections[1].placed([0.5, 1.0, 0.5], 1.0);
        assert!(near(&to, &[2.5, 3.0, 3.5]), "{to:?}");
        assert!(near(&s.sections[1].undone(to, 1.0), &[0.5, 1.0, 0.5]));
        assert_eq!(pointed(&s, to).map(|p| p.at), Some([0, 0, 0]));
    }
}
