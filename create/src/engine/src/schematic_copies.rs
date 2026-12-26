//! A schematic printed several times over side by side, for another mod's schematic item. Create
//! has nothing like it: this is a step beyond Java, for addons whose schematics repeat.

use crate::pos::{checked_add, saturating_add};
use crate::schematic::{
    BlockInfo, EntityInfo, Mirror, Nbt, Packed, Rotation, Structure, transform,
};
use crate::schematic_file::Limits;
use std::collections::{HashMap, HashSet};
use std::fmt;

/// How many copies lie on each side of the schematic along each of its own axes, and the free
/// blocks between two copies; below zero, as many blocks as they overlap. The axes are the file's,
/// so the copies turn and mirror with it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Repeat {
    pub before: [u32; 3],
    pub after: [u32; 3],
    pub gap: [i32; 3],
}

/// Why a schematic's copies don't print. Nothing of it prints then: one copy, or some of them,
/// would be a build nobody asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Together they hold more than one uploaded file may.
    TooMany,
    /// They reach further than coordinates go.
    TooFar,
    /// They overlap whole: no copy lies beyond the one before it.
    Stacked,
    /// The mod that registered the item gave no answer.
    NoAnswer,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Refused::TooMany => "Its copies hold more than one schematic may",
            Refused::TooFar => "Its copies reach too far",
            Refused::Stacked => "Its copies lie on top of each other",
            Refused::NoAnswer => "The mod it belongs to doesn't say how it repeats",
        })
    }
}

/// The data of single blocks, by where each is placed from the anchor.
pub type CellData = HashMap<[i32; 3], Box<[u8]>>;

/// Where the copies of a schematic lie.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Laid {
    /// Where the structure with all copies is anchored.
    pub anchor: [i32; 3],
    /// Each copy's own anchor from there, in the order they are laid.
    pub at: Vec<[i32; 3]>,
    /// How many of the structure's blocks are each copy's: they follow each other.
    pub blocks: Vec<usize>,
}

impl Laid {
    /// The schematic printed as it is.
    pub fn once(structure: &Structure, anchor: [i32; 3]) -> Laid {
        Laid {
            anchor,
            at: vec![[0; 3]],
            blocks: vec![structure.blocks.len()],
        }
    }
}

/// Along one axis: how many copies, how far apart, and where the first lies.
#[derive(Clone, Copy)]
struct Row {
    copies: i32,
    stride: i32,
    first: i32,
}

impl Repeat {
    fn row(&self, i: usize, size: i32) -> Result<Row, Refused> {
        let row = || {
            let before = i32::try_from(self.before[i]).ok()?;
            let more = before.checked_add_unsigned(self.after[i])?;
            let copies = more.checked_add(1)?;
            if more == 0 {
                // One copy needs no room for a second.
                let stride = 0;
                return Some((copies, stride, 0));
            }
            let stride = size.checked_add(self.gap[i])?;
            stride.checked_mul(more)?.checked_add(size)?;
            Some((copies, stride, stride.checked_mul(before)?.checked_neg()?))
        };
        let (copies, stride, first) = row().ok_or(Refused::TooFar)?;
        if copies > 1 && stride < 1 {
            return Err(Refused::Stacked);
        }
        Ok(Row {
            copies,
            stride,
            first,
        })
    }

    fn rows(&self, size: [i32; 3]) -> Result<[Row; 3], Refused> {
        let [x, y, z] = [0, 1, 2].map(|i| self.row(i, size[i]));
        Ok([x?, y?, z?])
    }

    /// The box around all copies of a schematic of `size`, from its own origin and turned with it:
    /// what the placement preview outlines.
    pub fn bounds(&self, size: [i32; 3]) -> Result<([i32; 3], [i32; 3]), Refused> {
        let rows = self.rows(size)?;
        let min = rows.map(|r| r.first);
        let reach = [0, 1, 2].map(|i| rows[i].stride * (rows[i].copies - 1) + size[i]);
        let max = checked_add(min, reach).ok_or(Refused::TooFar)?;
        Ok((min, max))
    }
}

/// The tags and bytes `tag` takes as a tree and packed.
fn weight(tag: &Nbt) -> [usize; 2] {
    fn tags(tag: &Nbt) -> usize {
        1 + match tag {
            Nbt::List(v) => v.iter().map(tags).sum(),
            Nbt::Compound(c) => c.values().map(tags).sum(),
            _ => 0,
        }
    }
    [tags(tag), Packed::new(tag).len()]
}

/// Lays the copies `repeat` asks for into `structure`, each with the schematic's blocks and
/// entities in their order, and the data `cells` keeps of its placed blocks. Where copies overlap
/// the later one's block stands, as it would had each been printed after the other. Refused,
/// nothing is changed.
pub fn lay(
    structure: &mut Structure,
    cells: &mut CellData,
    repeat: &Repeat,
    anchor: [i32; 3],
    (mirror, rotation): (Mirror, Rotation),
    limits: &Limits,
) -> Result<Laid, Refused> {
    let rows = repeat.rows(structure.size)?;
    let (min, max) = repeat.bounds(structure.size)?;
    let sides = rows.map(|r| r.copies as usize);
    let count = sides.iter().try_fold(1usize, |n, s| n.checked_mul(*s));
    if structure.size.contains(&0) || count == Some(1) {
        return Ok(Laid::once(structure, anchor));
    }
    let turned = |v| transform(v, mirror, rotation, [0; 3]);
    let first = checked_add(anchor, turned(min)).ok_or(Refused::TooFar)?;
    checked_add(anchor, turned(max)).ok_or(Refused::TooFar)?;
    let count = count.ok_or(Refused::TooMany)?;

    let data = (structure.blocks.iter()).filter_map(|b| b.nbt.as_ref());
    let kept = data
        .clone()
        .chain(structure.entities.iter().map(|e| &e.nbt));
    let [tags, bytes] = kept
        .map(weight)
        .fold([0; 2], |a, b| [a[0] + b[0], a[1] + b[1]]);
    let held = [
        // A schematic of no blocks has no more copies than one of a block has.
        (structure.blocks.len().max(1), limits.blocks),
        (data.count(), limits.with_data),
        (structure.entities.len(), limits.entities),
        (tags, limits.tags),
        (bytes, limits.bytes),
        (cells.values().map(|c| c.len()).sum(), limits.unpacked),
    ];
    let fits = |(n, most): (usize, usize)| n.checked_mul(count).is_some_and(|n| n <= most);
    if !held.into_iter().all(fits) {
        return Err(Refused::TooMany);
    }

    // As a print goes: x fastest, then z and y.
    let copies: Vec<[i32; 3]> = (0..count)
        .map(|n| {
            let nth = [
                n % sides[0],
                n / (sides[0] * sides[2]),
                n / sides[0] % sides[2],
            ];
            [0, 1, 2].map(|i| nth[i] as i32 * rows[i].stride)
        })
        .collect();
    let blocks = std::mem::take(&mut structure.blocks);
    let entities = std::mem::take(&mut structure.entities);
    let overlap = (0..3).any(|i| rows[i].copies > 1 && rows[i].stride < structure.size[i]);
    let mut stands = HashSet::new();
    let mut counts = Vec::with_capacity(count);
    for at in copies.iter().rev() {
        let had = structure.blocks.len();
        let copy = blocks.iter().rev().map(|b| BlockInfo {
            pos: [0, 1, 2].map(|i| b.pos[i] + at[i]),
            ..b.clone()
        });
        let stand = copy.filter(|b| !overlap || stands.insert(b.pos));
        structure.blocks.extend(stand);
        counts.push(structure.blocks.len() - had);
    }
    structure.blocks.reverse();
    counts.reverse();
    for at in &copies {
        structure
            .entities
            .extend(entities.iter().map(|e| EntityInfo {
                pos: [0, 1, 2].map(|i| e.pos[i] + f64::from(at[i])),
                block_pos: saturating_add(e.block_pos, *at),
                nbt: e.nbt.clone(),
            }));
    }
    let at: Vec<_> = copies.into_iter().map(turned).collect();
    let one = std::mem::take(cells);
    if !one.is_empty() {
        for at in &at {
            // An earlier copy's data goes with its block.
            if overlap {
                for b in &blocks {
                    cells.remove(&saturating_add(turned(b.pos), *at));
                }
            }
            let copy = one.iter();
            cells.extend(copy.map(|(rel, data)| (saturating_add(*rel, *at), data.clone())));
        }
    }
    structure.size = [0, 1, 2].map(|i| max[i] - min[i]);
    Ok(Laid {
        anchor: first,
        at,
        blocks: counts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::PaletteState;

    const NO_TURN: (Mirror, Rotation) = (Mirror::None, Rotation::None);

    fn block(pos: [i32; 3], state: usize, nbt: Option<Nbt>) -> BlockInfo {
        BlockInfo { pos, state, nbt }
    }

    fn by(before: [u32; 3], after: [u32; 3], gap: [i32; 3]) -> Repeat {
        Repeat { before, after, gap }
    }

    /// Two blocks, one with data, and an entity.
    fn one() -> Structure {
        Structure {
            size: [2, 1, 3],
            palette: vec![PaletteState::air()],
            blocks: vec![
                block([0, 0, 0], 0, None),
                block([1, 0, 2], 0, Some(Nbt::Byte(7))),
            ],
            entities: vec![EntityInfo {
                pos: [0.5, 0.0, 2.25],
                block_pos: [0, 0, 2],
                nbt: Nbt::Byte(9),
            }],
            data_version: None,
        }
    }

    fn laid(s: &mut Structure, repeat: &Repeat, limits: &Limits) -> Result<Laid, Refused> {
        lay(s, &mut CellData::new(), repeat, [0; 3], NO_TURN, limits)
    }

    #[test]
    fn copies_lie_side_by_side() {
        let mut s = one();
        let repeat = by([1, 0, 0], [0, 1, 2], [1, 0, 4]);
        let all = laid(&mut s, &repeat, &Limits::UPLOAD).unwrap();
        // One before along x at 2 + 1, one above with no gap, two behind at 3 + 4.
        assert_eq!(all.anchor, [-3, 0, 0]);
        assert_eq!(s.size, [5, 2, 17]);
        assert_eq!(repeat.bounds([2, 1, 3]), Ok(([-3, 0, 0], [2, 2, 17])));
        let order = [0, 1].into_iter().flat_map(|y| {
            [0, 7, 14]
                .into_iter()
                .flat_map(move |z| [0, 3].map(|x| [x, y, z]))
        });
        assert_eq!(all.at, order.collect::<Vec<_>>());
        assert_eq!(all.blocks, [2; 12]);
        for (n, at) in all.at.iter().enumerate() {
            let [a, b] = [&s.blocks[2 * n], &s.blocks[2 * n + 1]];
            assert_eq!(a.pos, *at);
            assert_eq!(b.pos, [at[0] + 1, at[1], at[2] + 2]);
            assert_eq!((&a.nbt, &b.nbt), (&None, &Some(Nbt::Byte(7))));
            let e = &s.entities[n];
            assert_eq!(e.block_pos, [at[0], at[1], at[2] + 2]);
            assert_eq!(e.pos[2], f64::from(at[2]) + 2.25);
        }
    }

    #[test]
    fn a_schematic_with_no_copies_stays_as_it_is() {
        // Its gap says nothing then, whatever it is.
        for gap in [0, i32::MAX, i32::MIN] {
            let mut s = one();
            let all = laid(&mut s, &by([0; 3], [0; 3], [gap; 3]), &Limits::UPLOAD);
            assert_eq!(all, Ok(Laid::once(&s, [0; 3])));
            assert_eq!(s, one());
        }
    }

    /// Each copy printed after the other, block by block.
    #[test]
    fn where_copies_overlap_the_later_one_stands() {
        let start = Structure {
            size: [3, 1, 2],
            palette: vec![PaletteState::air(); 4],
            blocks: vec![
                block([0, 0, 0], 0, None),
                block([1, 0, 0], 1, Some(Nbt::Byte(1))),
                block([2, 0, 0], 2, Some(Nbt::Byte(2))),
                block([2, 0, 1], 3, None),
            ],
            ..Default::default()
        };
        for m in Mirror::ALL {
            for r in Rotation::ALL {
                for gap in [[-1, 0, 0], [-2, 0, -1]] {
                    let repeat = by([1, 0, 1], [1, 0, 0], gap);
                    let mut s = start.clone();
                    let turned = |v| transform(v, m, r, [0; 3]);
                    // The data of states 1 and 2 is also kept by where they are placed.
                    let cell = |b: &BlockInfo| Box::<[u8]>::from([b.state as u8]);
                    let has = |b: &&BlockInfo| b.nbt.is_some();
                    let kept = start.blocks.iter().filter(has);
                    let mut cells: CellData = kept.map(|b| (turned(b.pos), cell(b))).collect();
                    let anchor = [50, 60, 70];
                    let all = lay(&mut s, &mut cells, &repeat, anchor, (m, r), &Limits::UPLOAD);
                    let all = all.unwrap();
                    let mut world = HashMap::new();
                    for z in [-1, 0] {
                        for x in [-1, 0, 1] {
                            let at = [x * (3 + gap[0]), 0, z * (2 + gap[2])];
                            for b in &start.blocks {
                                let pos = turned(saturating_add(b.pos, at));
                                world.insert(saturating_add(anchor, pos), b.clone());
                            }
                        }
                    }
                    let place = |rel| saturating_add(all.anchor, rel);
                    assert_eq!(s.blocks.len(), world.len(), "one block to a place");
                    for b in &s.blocks {
                        let was = &world[&place(turned(b.pos))];
                        assert_eq!((b.state, &b.nbt), (was.state, &was.nbt), "{m:?} {r:?}");
                    }
                    let data = world.iter().filter(|(_, b)| has(b));
                    let data: CellData = data.map(|(at, b)| (*at, cell(b))).collect();
                    let cells = cells.into_iter().map(|(rel, d)| (place(rel), d));
                    assert_eq!(cells.collect::<CellData>(), data, "{m:?} {r:?} {gap:?}");
                    // Each copy's blocks lie in its own box, one after the other's.
                    let mut blocks = s.blocks.iter();
                    for (at, n) in all.at.iter().zip(&all.blocks) {
                        for b in blocks.by_ref().take(*n) {
                            let rel = turned(b.pos);
                            let own = [0, 1, 2].map(|i| rel[i] - at[i]);
                            assert!(start.blocks.iter().any(|b| turned(b.pos) == own));
                        }
                    }
                    assert!(blocks.next().is_none());
                }
            }
        }
    }

    #[test]
    fn copies_over_a_file_s_limits_are_refused_whole() {
        let row = |n| by([0; 3], [n, 0, 0], [0; 3]);
        let most = Limits::FILE;
        // Two blocks, one with data, an entity, two tags and four packed bytes.
        for (limits, copies) in [
            (Limits { blocks: 10, ..most }, 5),
            (
                Limits {
                    with_data: 4,
                    ..most
                },
                4,
            ),
            (
                Limits {
                    entities: 3,
                    ..most
                },
                3,
            ),
            (Limits { tags: 13, ..most }, 6),
            (Limits { bytes: 11, ..most }, 2),
        ] {
            assert!(
                laid(&mut one(), &row(copies - 1), &limits).is_ok(),
                "{limits:?}"
            );
            let mut s = one();
            assert_eq!(laid(&mut s, &row(copies), &limits), Err(Refused::TooMany));
            assert_eq!(s, one());
        }
        // The data kept by place too.
        let kept = || CellData::from([([1, 0, 2], Box::from([0; 8]))]);
        let limits = Limits {
            unpacked: 23,
            ..most
        };
        for (more, ok) in [(1, true), (2, false)] {
            let (mut s, mut cells) = (one(), kept());
            let all = lay(&mut s, &mut cells, &row(more), [0; 3], NO_TURN, &limits);
            assert_eq!(all.is_ok(), ok);
            assert_eq!(cells.len(), if ok { 2 } else { 1 });
        }
        // What a schematic alone holds is the file's matter.
        assert!(laid(&mut one(), &row(0), &Limits { blocks: 1, ..most }).is_ok());
    }

    #[test]
    fn copies_out_of_reach_or_on_top_of_each_other_are_refused() {
        for far in [
            by([u32::MAX; 3], [u32::MAX; 3], [0; 3]),
            by([1, 0, 0], [0; 3], [i32::MAX, 0, 0]),
            by([0, 1 << 30, 0], [0, 1 << 30, 0], [0; 3]),
        ] {
            assert_eq!(
                laid(&mut one(), &far, &Limits::FILE),
                Err(Refused::TooFar),
                "{far:?}"
            );
            assert_eq!(far.bounds([2, 1, 3]), Err(Refused::TooFar));
        }
        for gap in [-2, -3, i32::MIN + 1] {
            let stacked = by([0; 3], [1, 0, 0], [gap, 0, 0]);
            let all = laid(&mut one(), &stacked, &Limits::FILE);
            assert_eq!(all, Err(Refused::Stacked), "{gap}");
        }
        // The schematic fits at its anchor, a copy doesn't, on whichever side the turn puts it.
        let row = by([0; 3], [1, 0, 0], [0; 3]);
        for (r, x, ok) in [
            (Rotation::None, i32::MAX - 4, true),
            (Rotation::None, i32::MAX - 2, false),
            (Rotation::Clockwise180, i32::MAX - 2, true),
            (Rotation::Clockwise180, i32::MIN + 2, false),
        ] {
            let mut cells = CellData::new();
            let turn = (Mirror::None, r);
            let all = lay(&mut one(), &mut cells, &row, [x, 0, 0], turn, &Limits::FILE);
            assert_eq!(all.err(), (!ok).then_some(Refused::TooFar), "{r:?} {x}");
        }
    }
}
