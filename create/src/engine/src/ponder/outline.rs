//! The outlines of a scene (Catnip's `Outliner`): boxes that ease to their target and lines, each
//! fading once it isn't asked for.

use super::{Lerp, Point, lerp};
use std::collections::BTreeMap;

const FADE_TICKS: i32 = 8;
const INFLATE: f64 = 1.0 / 128.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Box {
        bounds: Lerp<[f64; 6]>,
        target: [f64; 6],
    },
    Line([Point; 2]),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Outline {
    shape: Shape,
    left: i32,
    width: f32,
    rgb: u32,
}

/// A bar to draw: from, to, how wide, its colour and how much of it is there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub from: Point,
    pub to: Point,
    pub width: f32,
    pub rgb: u32,
    pub alpha: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outliner(BTreeMap<String, Outline>);

impl Outliner {
    /// `chaseAABB`.
    pub fn chase(&mut self, slot: &str, target: [f64; 6], width: f32, rgb: u32) {
        let shape = match self.0.get(slot).map(|o| o.shape) {
            Some(Shape::Box { bounds, .. }) => Shape::Box { bounds, target },
            _ => Shape::Box {
                bounds: Lerp::still(target),
                target,
            },
        };
        self.put(slot, shape, width, rgb);
    }

    pub fn line(&mut self, slot: &str, from: Point, to: Point, width: f32, rgb: u32) {
        self.put(slot, Shape::Line([from, to]), width, rgb);
    }

    fn put(&mut self, slot: &str, shape: Shape, width: f32, rgb: u32) {
        let outline = Outline {
            shape,
            left: 1,
            width,
            rgb,
        };
        self.0.insert(slot.to_owned(), outline);
    }

    pub fn tick(&mut self) {
        self.0.retain(|_, o| {
            o.left -= 1;
            if let Shape::Box { bounds, target } = &mut o.shape {
                let now = bounds.now;
                bounds.set(std::array::from_fn(|i| now[i] + (target[i] - now[i]) * 0.5));
            }
            o.left >= -FADE_TICKS
        });
    }

    pub fn bars(&self, partial: f32) -> Vec<Bar> {
        let mut out = Vec::new();
        for o in self.0.values() {
            let alpha = o.alpha(partial);
            if alpha < 1.0 / 8.0 {
                continue;
            }
            let bar = |[from, to]: [Point; 2]| Bar {
                from,
                to,
                width: o.width,
                rgb: o.rgb,
                alpha,
            };
            match o.shape {
                Shape::Line(ends) => out.push(bar(ends)),
                Shape::Box { bounds, .. } => {
                    let corner = |b: [f64; 6], i: usize| [b[i], b[i + 1], b[i + 2]];
                    let by = f64::from(partial);
                    let at = |i| lerp(corner(bounds.last, i), corner(bounds.now, i), by);
                    out.extend(edges(at(0), at(3)).map(bar));
                }
            }
        }
        out
    }
}

impl Outline {
    fn alpha(&self, partial: f32) -> f32 {
        if self.left >= 0 {
            return 1.0;
        }
        let shown = |left: i32| (1.0 + left as f32 / FADE_TICKS as f32).min(1.0);
        let last = shown(self.left + 1);
        (last + (shown(self.left) - last) * partial).powi(3)
    }
}

/// The twelve edges of a box, a little outside it.
pub fn edges(min: Point, max: Point) -> [[Point; 2]; 12] {
    let side = [min.map(|v| v - INFLATE), max.map(|v| v + INFLATE)];
    std::array::from_fn(|i| {
        let axis = i / 4;
        let end = |far: usize| {
            let mut which = [0; 3];
            which[axis] = far;
            which[(axis + 1) % 3] = i & 1;
            which[(axis + 2) % 3] = i >> 1 & 1;
            std::array::from_fn(|k| side[which[k]][k])
        };
        [end(0), end(1)]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: [f64; 6] = [0.0; 6];
    const LARGE: [f64; 6] = [0.0, 0.0, 0.0, 8.0, 8.0, 8.0];

    fn far(o: &Outliner, partial: f32) -> f64 {
        let bars = o.bars(partial);
        bars.iter().map(|b| b.to[0]).fold(f64::MIN, f64::max) - INFLATE
    }

    #[test]
    fn a_box_goes_half_the_way_each_tick() {
        let mut o = Outliner::default();
        o.chase("a", SMALL, 0.1, 1);
        o.tick();
        o.chase("a", LARGE, 0.1, 2);
        assert_eq!(far(&o, 1.0), 0.0);
        o.tick();
        o.chase("a", LARGE, 0.1, 2);
        assert_eq!((far(&o, 0.0), far(&o, 0.5), far(&o, 1.0)), (0.0, 2.0, 4.0));
        o.tick();
        assert_eq!(far(&o, 1.0), 6.0);
        assert_eq!(o.bars(1.0).len(), 12);
        assert!(o.bars(1.0).iter().all(|b| b.rgb == 2));
    }

    #[test]
    fn a_new_slot_starts_at_its_box() {
        let mut o = Outliner::default();
        o.chase("a", SMALL, 0.1, 1);
        o.chase("b", LARGE, 0.1, 1);
        assert_eq!(far(&o, 0.0), 8.0);
    }

    #[test]
    fn what_isnt_asked_for_fades_and_goes() {
        let mut o = Outliner::default();
        o.line("a", [0.0; 3], [1.0; 3], 0.1, 1);
        let mut seen = Vec::new();
        for _ in 0..10 {
            o.tick();
            seen.push(o.bars(1.0).first().map(|b| b.alpha));
        }
        let cube = |n: f32| Some((n / 8.0).powi(3));
        assert_eq!(
            seen[..5],
            [Some(1.0), cube(7.0), cube(6.0), cube(5.0), cube(4.0)]
        );
        assert_eq!(seen[5..], [None; 5]);
        assert!(o.0.is_empty());
    }

    #[test]
    fn a_box_has_every_edge_once() {
        let all = edges([0.0; 3], [1.0; 3]);
        for (i, a) in all.iter().enumerate() {
            let apart = (0..3).filter(|k| a[0][*k] != a[1][*k]).count();
            assert_eq!(apart, 1);
            assert!(all[i + 1..].iter().all(|b| a != b));
        }
    }
}
