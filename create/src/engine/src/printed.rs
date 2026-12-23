//! What a schematic's print makes of the settings in its blocks' data: each `transform` of a
//! block entity's, by the print's mirror and rotation, and what the blocks of one print say of
//! each other. A file is written by a player, so what no player could set is left out.

use crate::bezier::Vec3;
use crate::crafter_input::Input;
use crate::decor::Bracket;
use crate::kinetics::Dir;
use crate::schematic::{Mirror, PaletteState, Rotation, transform};
use std::collections::{BTreeMap, HashSet};

/// How a print turns what it places (`StructureTransform`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Turn {
    pub mirror: Mirror,
    pub rotation: Rotation,
}

impl Turn {
    /// `applyWithoutOffset(BlockPos)`.
    pub fn offset(self, v: [i32; 3]) -> [i32; 3] {
        transform(v, self.mirror, self.rotation, [0; 3])
    }

    pub fn dir(self, d: Dir) -> Dir {
        Dir::from_offset(self.offset(d.offset())).unwrap_or(d)
    }

    /// `applyWithoutOffsetUncentered(Vec3)` of a way.
    pub fn way(self, v: Vec3) -> Vec3 {
        let mut out = [0.0; 3];
        for (i, v) in v.into_iter().enumerate() {
            let mut unit = [0; 3];
            unit[i] = 1;
            for (out, u) in out.iter_mut().zip(self.offset(unit)) {
                *out += v * f64::from(u);
            }
        }
        out
    }

    /// `BracketedBlockEntityBehaviour.transformBracket`.
    pub fn bracket(self, b: Bracket) -> Bracket {
        let props = BTreeMap::from([
            (
                "facing".to_owned(),
                crate::copycat::dir_name(b.facing).to_owned(),
            ),
            ("axis_along_first".to_owned(), b.along_first.to_string()),
        ]);
        let turned = PaletteState::new("create:wooden_bracket".into(), props)
            .map(|s| s.transformed(self.mirror, self.rotation).into_parts().1);
        let along = turned.and_then(|p| Some(p.get("axis_along_first")? == "true"));
        Bracket {
            facing: self.dir(b.facing),
            along_first: along.unwrap_or(b.along_first),
            ..b
        }
    }
}

/// Leaves in the `inputs` of a print's mechanical crafters, by where each comes, the groups
/// whose crafters are all in the print and say the same: a crafter's inventory is reached through
/// its group, so one can't name crafters that aren't its own.
pub fn crafter_groups(inputs: &mut BTreeMap<[i32; 3], Input>) {
    let at = |p: [i32; 3], o: [i32; 3]| crate::pos::checked_add(p, o);
    let all = inputs.clone();
    let leads = |c: [i32; 3], p: [i32; 3]| {
        let member = |i: &Input| !i.controller && i.data.first().and_then(|o| at(p, *o)) == Some(c);
        c == p || all.get(&p).is_some_and(member)
    };
    for (p, i) in inputs.iter_mut() {
        if i.controller {
            let mut seen = HashSet::from([[0; 3]]);
            i.data.retain(|o| {
                *o != [0; 3] && seen.insert(*o) && at(*p, *o).is_some_and(|q| leads(*p, q))
            });
            i.data.insert(0, [0; 3]);
        } else {
            let led = i.data.first().and_then(|o| at(*p, *o)).filter(|c| {
                let lists = |c: &[i32; 3], i: &Input| {
                    i.controller && i.data.iter().any(|o| at(*c, *o) == Some(*p))
                };
                c != p && all.get(c).is_some_and(|i| lists(c, i))
            });
            if led.is_none() {
                *i = Input::default();
            }
        }
    }
}

/// The windows of a print's fluid tanks, `tanks` by where the file has each block: its window, and
/// the size (width and height) of the tank it is the first corner of. Every block of a tank gets
/// its corner's, as another one leads it once the print is turned.
pub fn tank_windows(tanks: &mut BTreeMap<[i32; 3], (bool, Option<[i32; 2]>)>) {
    let corners: Vec<_> = (tanks.iter())
        .filter_map(|(p, (window, size))| Some((*p, *window, (*size)?)))
        .collect();
    for (p, window, [width, height]) in corners {
        for x in 0..width.clamp(0, crate::tank::MAX_WIDTH) {
            for z in 0..width.clamp(0, crate::tank::MAX_WIDTH) {
                for y in 0..height.clamp(0, crate::tank::MAX_HEIGHT) {
                    let at = crate::pos::checked_add(p, [x, y, z]);
                    if let Some((own, None)) = at.and_then(|p| tanks.get_mut(&p)) {
                        *own = window;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decor::{BracketBlock, BracketKind, suitable_bracket};
    use crate::kinetics::Axis;

    fn turns() -> impl Iterator<Item = Turn> {
        Mirror::ALL.into_iter().flat_map(|mirror| {
            Rotation::ALL
                .into_iter()
                .map(move |rotation| Turn { mirror, rotation })
        })
    }

    /// A bracket turned with its shaft is one that shaft takes from the side it now faces.
    #[test]
    fn a_bracket_turns_with_what_it_is_on() {
        for turn in turns() {
            for axis in [Axis::X, Axis::Y, Axis::Z] {
                let along = Dir::ALL.into_iter().find(|d| d.axis() == axis).unwrap();
                for d in Dir::ALL {
                    let of = |axis, d| {
                        suitable_bracket(BracketBlock::Metal, Some(axis), d, BracketKind::Cog)
                    };
                    let want = of(turn.dir(along).axis(), turn.dir(d));
                    assert_eq!(of(axis, d).map(|b| turn.bracket(b)), want, "{turn:?}");
                }
            }
        }
    }

    #[test]
    fn a_way_turns_as_an_offset_does() {
        for turn in turns() {
            for d in Dir::ALL {
                let want = turn.offset(d.offset()).map(f64::from);
                assert_eq!(turn.way(d.offset().map(f64::from)), want, "{turn:?}");
            }
        }
        let turn = Turn {
            mirror: Mirror::LeftRight,
            rotation: Rotation::Clockwise90,
        };
        assert_eq!(turn.way([0.5, 1.0, 0.25]), [0.25, 1.0, 0.5]);
    }

    #[test]
    fn a_printed_crafter_names_only_crafters_that_name_it() {
        let led = |o| Input {
            controller: false,
            data: vec![o],
        };
        let leads = |data: &[[i32; 3]]| Input {
            controller: true,
            data: data.to_vec(),
        };
        let mut inputs = BTreeMap::from([
            // Two joined, and named with them: itself again, one twice, a crafter of another
            // group, one alone and a place the file has none at.
            (
                [0; 3],
                leads(&[
                    [0; 3],
                    [1, 0, 0],
                    [1, 0, 0],
                    [0; 3],
                    [2, 0, 0],
                    [4, 0, 0],
                    [0, 9, 0],
                ]),
            ),
            ([1, 0, 0], led([-1, 0, 0])),
            ([2, 0, 0], led([1, 0, 0])),
            ([3, 0, 0], leads(&[[0; 3], [-1, 0, 0]])),
            ([4, 0, 0], Input::default()),
            // Names one that leads others, itself, none there, and nothing.
            ([5, 0, 0], led([-5, 0, 0])),
            ([6, 0, 0], led([0; 3])),
            ([7, 0, 0], led([i32::MAX; 3])),
            ([8, 0, 0], leads(&[])),
        ]);
        crafter_groups(&mut inputs);
        let alone = Input::default();
        assert_eq!(inputs[&[0; 3]], leads(&[[0; 3], [1, 0, 0]]));
        assert_eq!(inputs[&[1, 0, 0]], led([-1, 0, 0]));
        assert_eq!(inputs[&[2, 0, 0]], led([1, 0, 0]));
        assert_eq!(inputs[&[3, 0, 0]], leads(&[[0; 3], [-1, 0, 0]]));
        for x in 4..=8 {
            assert_eq!(inputs[&[x, 0, 0]], alone, "{x}");
        }
    }

    #[test]
    fn a_printed_tank_has_its_first_corners_window_throughout() {
        let mut tanks = BTreeMap::from([([9, 0, 0], (true, None))]);
        for x in 0..2 {
            for z in 0..2 {
                for y in 0..3 {
                    tanks.insert([x, y, z], (true, None));
                }
            }
        }
        tanks.insert([0; 3], (false, Some([2, 3])));
        tanks.insert([2, 0, 0], (true, Some([1, i32::MAX])));
        tank_windows(&mut tanks);
        for (p, (window, _)) in tanks {
            assert_eq!(window, p[0] > 1, "{p:?}");
        }
    }
}
