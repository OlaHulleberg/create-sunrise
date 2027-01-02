//! The blocks a scene picks out (`SelectionImpl`): boxes added to and taken from each other.

use super::{Point, Pos};
use std::collections::BTreeSet;
use std::fmt;

/// The box of a scene's blocks, both corners in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub min: Pos,
    pub max: Pos,
}

impl Bounds {
    /// The box from the structure's corner around all of `blocks`.
    pub fn of(blocks: impl IntoIterator<Item = Pos>) -> Bounds {
        let start = Bounds {
            min: [0; 3],
            max: [0; 3],
        };
        blocks.into_iter().fold(start, |b, p| Bounds {
            min: std::array::from_fn(|i| b.min[i].min(p[i])),
            max: std::array::from_fn(|i| b.max[i].max(p[i])),
        })
    }

    pub fn has(&self, p: Pos) -> bool {
        (0..3).all(|i| (self.min[i]..=self.max[i]).contains(&p[i]))
    }
}

/// A box of a selection; a side that is None is the scene's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub taken: bool,
    pub min: [Option<i32>; 3],
    pub max: [Option<i32>; 3],
}

impl Part {
    pub fn between(a: Pos, b: Pos) -> Part {
        Part {
            taken: false,
            min: std::array::from_fn(|i| Some(a[i].min(b[i]))),
            max: std::array::from_fn(|i| Some(a[i].max(b[i]))),
        }
    }

    fn corners(&self, bounds: &Bounds) -> [Pos; 2] {
        [
            std::array::from_fn(|i| self.min[i].unwrap_or(bounds.min[i])),
            std::array::from_fn(|i| self.max[i].unwrap_or(bounds.max[i])),
        ]
    }
}

/// The first box, and those added or taken after it, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection(pub Vec<Part>);

impl Selection {
    pub fn cells(&self, bounds: &Bounds) -> BTreeSet<Pos> {
        let mut out = BTreeSet::new();
        for part in &self.0 {
            let [a, b] = part.corners(bounds);
            for x in a[0]..=b[0] {
                for y in a[1]..=b[1] {
                    for z in a[2]..=b[2] {
                        if part.taken {
                            out.remove(&[x, y, z]);
                        } else {
                            out.insert([x, y, z]);
                        }
                    }
                }
            }
        }
        out
    }

    /// `Selection.getCenter`: the middle of a box, or of all the blocks of several.
    pub fn center(&self, bounds: &Bounds) -> Point {
        if let [one] = self.0.as_slice() {
            let [a, b] = one.corners(bounds);
            return std::array::from_fn(|i| f64::from(a[i] + b[i] + 1) / 2.0);
        }
        let cells = self.cells(bounds);
        if cells.is_empty() {
            return [0.0; 3];
        }
        let sum = cells.iter().fold([0.0; 3], |s: Point, p| {
            std::array::from_fn(|i| s[i] + f64::from(p[i]))
        });
        sum.map(|s| s / cells.len() as f64 + 0.5)
    }
}

/// `3,1,0..3,1,2`, `*` for the scene's own side, `+` before a box that is added and `~` before one taken.
impl fmt::Display for Selection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let corner = |c: &[Option<i32>; 3]| {
            c.map(|v| v.map_or_else(|| "*".to_owned(), |v| v.to_string()))
                .join(",")
        };
        for (i, part) in self.0.iter().enumerate() {
            match (i, part.taken) {
                (0, _) => {}
                (_, false) => f.write_str("+")?,
                (_, true) => f.write_str("~")?,
            }
            f.write_str(&corner(&part.min))?;
            if part.min != part.max || part.min.contains(&None) {
                write!(f, "..{}", corner(&part.max))?;
            }
        }
        Ok(())
    }
}

impl std::str::FromStr for Selection {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, ()> {
        let corner = |s: &str| -> Result<[Option<i32>; 3], ()> {
            let all: Vec<Option<i32>> = s
                .split(',')
                .map(|v| match v {
                    "*" => Ok(None),
                    v => v.parse().map(Some).map_err(|_| ()),
                })
                .collect::<Result<_, ()>>()?;
            all.try_into().map_err(|_| ())
        };
        let mut parts = Vec::new();
        let mut rest = Some((false, s));
        while let Some((taken, text)) = rest {
            let end = text.find(['+', '~']);
            let (one, after) = text.split_at(end.unwrap_or(text.len()));
            rest = end.map(|_| (after.starts_with('~'), &after[1..]));
            let (min, max) = one.split_once("..").unwrap_or((one, one));
            parts.push(Part {
                taken,
                min: corner(min)?,
                max: corner(max)?,
            });
        }
        Ok(Selection(parts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: Bounds = Bounds {
        min: [0; 3],
        max: [5, 2, 4],
    };

    fn read(s: &str) -> Selection {
        let read: Selection = s.parse().unwrap();
        assert_eq!(read.to_string(), s);
        read
    }

    #[test]
    fn a_box_has_its_corners_and_its_middle() {
        let s = read("3,1,0..3,1,2");
        assert_eq!(
            Vec::from_iter(s.cells(&BOUNDS)),
            [[3, 1, 0], [3, 1, 1], [3, 1, 2]]
        );
        assert_eq!(s.center(&BOUNDS), [3.5, 1.5, 1.5]);
    }

    #[test]
    fn an_open_side_is_the_scenes() {
        assert_eq!(read("*,0,*..*,0,*").cells(&BOUNDS).len(), 30);
        assert_eq!(read("1,1,3..1,*,3").cells(&BOUNDS).len(), 2);
        assert_eq!(read("*,*,*..*,*,*").center(&BOUNDS), [3.0, 1.5, 2.5]);
    }

    #[test]
    fn boxes_are_added_and_taken_in_order() {
        let s = read("2,2,2..4,2,4~3,2,3");
        assert_eq!(s.cells(&BOUNDS).len(), 8);
        assert_eq!(s.center(&BOUNDS), [3.5, 2.5, 3.5]);
        let s = read("0,0,0+4,0,0");
        assert_eq!(s.center(&BOUNDS), [2.5, 0.5, 0.5]);
        assert_eq!(read("1,1,1~1,1,1+1,1,1").cells(&BOUNDS).len(), 1);
    }

    #[test]
    fn what_is_no_selection_is_refused() {
        for s in ["", "1,2", "a,b,c", "1,1,1+", "1,1,1..2"] {
            assert!(s.parse::<Selection>().is_err(), "{s}");
        }
    }

    #[test]
    fn a_scene_reaches_from_its_corner() {
        let b = Bounds::of([[2, 1, 3], [4, 0, 1]]);
        assert_eq!((b.min, b.max), ([0; 3], [4, 1, 3]));
        assert!(b.has([0, 0, 0]) && !b.has([0, 2, 0]));
    }
}
