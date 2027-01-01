//! Connected textures away from the terrain (`ConnectedTextureBehaviour.buildContext`): which
//! tile of a sheet a face takes, by the neighbours of its block in its own structure.

use crate::kinetics::{Axis, Dir};
use crate::math::cross;
use crate::vault;

/// A way along the axes.
pub type Dir3 = [i32; 3];

/// A neighbour a table tests, by where it is as the face's texture reads (right, up).
pub type Test = [i32; 2];

/// The test a table names.
pub fn test(name: &str) -> Option<Test> {
    Some(match name {
        "up" => [0, 1],
        "up_right" => [1, 1],
        "right" => [1, 0],
        "down_right" => [1, -1],
        "down" => [0, -1],
        "down_left" => [-1, -1],
        "left" => [-1, 0],
        "up_left" => [-1, 1],
        _ => return None,
    })
}

/// `getUpDirection` and `getRightDirection` of the face looking `out`, as `buildContext` turns
/// them: a side's up is up, the top's north, the bottom's south. Right, then up.
pub fn axes(out: Dir3) -> [Dir3; 2] {
    let up = match out {
        [0, 1, 0] => [0, 0, -1],
        [0, -1, 0] => [0, 0, 1],
        _ => [0, 1, 0],
    };
    [cross(up, out), up]
}

/// [`axes`] of a glass pane, whose faces towards the negative read mirrored
/// (`GlassPaneCTBehaviour.reverseUVsHorizontally`).
pub fn pane_axes(out: Dir3) -> [Dir3; 2] {
    let [right, up] = axes(out);
    let mirrored = out.iter().sum::<i32>() < 0;
    [if mirrored { right.map(|v| -v) } else { right }, up]
}

/// The directions a face's own texture runs in: along its u, and against its v. None when it
/// lies askew.
pub fn texture_axes(corners: &[[f32; 3]; 4], uvs: &[[f32; 2]; 4]) -> Option<[Dir3; 2]> {
    let along = |k: usize| {
        let (lo, hi) = (0..4).fold((0, 0), |(lo, hi), i| {
            (
                if uvs[i][k] < uvs[lo][k] - 1e-5 { i } else { lo },
                if uvs[i][k] > uvs[hi][k] + 1e-5 { i } else { hi },
            )
        });
        // The corner level with `lo` on the other axis.
        let hi = (0..4).find(|&i| {
            (uvs[i][k] - uvs[hi][k]).abs() < 1e-4 && (uvs[i][1 - k] - uvs[lo][1 - k]).abs() < 1e-4
        })?;
        let by: [f32; 3] = std::array::from_fn(|i| corners[hi][i] - corners[lo][i]);
        let axis = (0..3).find(|&i| by[i].abs() > 1e-4)?;
        if (0..3).any(|i| i != axis && by[i].abs() > 1e-4) {
            return None;
        }
        let mut d = [0; 3];
        d[axis] = if by[axis] > 0.0 { 1 } else { -1 };
        Some(d)
    };
    Some([along(0)?, along(1)?.map(|v| -v)])
}

/// A tested neighbour: its offset, and the horizontal directions it lies in (`primaryOffset`,
/// `secondaryOffset`).
pub struct Neighbour {
    pub by: Dir3,
    pub ways: [Option<Dir3>; 2],
}

/// Which of `tests` the neighbours pass, a bit each: `joins` says whether one joins, `covers`
/// whether a block at an offset hides the neighbour behind it (`isBeingBlocked`).
pub fn outcome(
    tests: &[Test],
    out: Dir3,
    [right, up]: [Dir3; 2],
    joins: impl Fn(&Neighbour) -> bool,
    covers: impl Fn(Dir3) -> bool,
) -> usize {
    let mut bits = 0;
    for (bit, [h, v]) in tests.iter().enumerate() {
        let by: Dir3 = std::array::from_fn(|i| right[i] * h + up[i] * v);
        let way = |d: Dir3, s: i32| (s != 0).then(|| d.map(|c| c * s));
        let neighbour = Neighbour {
            by,
            ways: [way(right, *h), way(up, *v)],
        };
        let front = std::array::from_fn(|i| by[i] + out[i]);
        if joins(&neighbour) && !covers(front) {
            bits |= 1 << bit;
        }
    }
    bits
}

/// The part of a sheet of `grid` columns and rows that `uv` (texels of 16 of a plain sprite) is
/// on its `tile`th.
pub fn on_tile(uv: [f32; 4], grid: [u32; 2], tile: u32) -> [f32; 4] {
    let at = [tile % grid[0], tile / grid[0]].map(|v| v as f32 * 16.0);
    std::array::from_fn(|i| (uv[i] + at[i % 2]) / grid[i % 2] as f32)
}

/// What a copper roof reads of a cell (`RoofBlockCTBehaviour`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Roof {
    /// How high it stands, 0 for nothing.
    pub top: f32,
    pub copper: bool,
    /// A slab, and whether it is a bottom one.
    pub slab: Option<bool>,
}

/// `RoofBlockCTBehaviour.connectsTo` of the roof `own`: `at` reads the cell at an offset.
pub fn roof_joins(own: Roof, n: &Neighbour, at: impl Fn(Dir3) -> Roof) -> bool {
    let level = |a: f32, b: f32| (a - b).abs() < 1e-5;
    let high = |by: Dir3| {
        let other = at(by);
        if own.slab == Some(true) {
            return other.slab == Some(false)
                || (other.top > own.top && !level(own.top, other.top));
        }
        at([by[0], by[1] + 1, by[2]]).top > 0.0
    };
    let other = at(n.by);
    if level(own.top, if other.copper { other.top } else { 0.0 }) || high(n.by) {
        return true;
    }
    let ([Some(way), None] | [None, Some(way)]) = n.ways else {
        return false;
    };
    way[1] == 0
        && [[-way[2], 0, way[0]], [way[2], 0, -way[0]]]
            .map(high)
            .contains(&true)
}

/// The least corner of the vault the block at `at` is of, along `axis`, where nothing says which:
/// the touching blocks `same` holds for, when they make one whole vault
/// (`ConnectivityHandler.formMulti`), none when two or more meet.
pub fn vault_at(at: Dir3, axis: Axis, same: impl Fn(Dir3) -> bool) -> Option<Dir3> {
    let most = (vault::MAX_WIDTH * vault::MAX_WIDTH * vault::max_length(vault::MAX_WIDTH)) as usize;
    let mut found = vec![at];
    let mut next = 0;
    while let Some(p) = found.get(next).copied() {
        next += 1;
        for d in Dir::ALL {
            let o = d.offset();
            let q = std::array::from_fn(|i| p[i].saturating_add(o[i]));
            if same(q) && !found.contains(&q) {
                found.push(q);
            }
        }
        if found.len() > most {
            return None;
        }
    }
    let least: Dir3 = std::array::from_fn(|i| found.iter().map(|p| p[i]).min().unwrap_or(0));
    let size: Dir3 =
        std::array::from_fn(|i| found.iter().map(|p| p[i] - least[i] + 1).max().unwrap_or(1));
    let a = axis as usize;
    let [w, h] = [size[(a + 1) % 3], size[(a + 2) % 3]];
    (w == h
        && w <= vault::MAX_WIDTH
        && size[a] <= vault::max_length(w)
        && size.iter().product::<i32>() == found.len() as i32)
        .then_some(least)
}

/// The part of an image that one frame of an animated texture is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    scale: [f32; 2],
    offset: [f32; 2],
}

impl Frame {
    /// Width and height as the first 24 bytes of a PNG file say them.
    pub fn png_size(head: &[u8; 24]) -> Option<[u32; 2]> {
        let number = |at: usize| u32::from_be_bytes(std::array::from_fn(|i| head[at + i]));
        (head.starts_with(b"\x89PNG\r\n\x1a\n") && &head[12..16] == b"IHDR")
            .then(|| [number(16), number(20)])
    }

    /// Frame `index` of an `image` cut into frames of `size` row by row
    /// (`AnimationMetadataSection.calculateFrameSize`: what isn't given is the image's, and squares
    /// if neither is). None if the image has no such frame.
    pub fn of(image: [u32; 2], size: [Option<u32>; 2], index: u32) -> Option<Self> {
        let size = match size {
            [None, None] => [image[0].min(image[1]); 2],
            [w, h] => [w.unwrap_or(image[0]), h.unwrap_or(image[1])],
        };
        let [across, down] = [0, 1].map(|i| image[i].checked_div(size[i]).unwrap_or(0));
        let at = [index.checked_rem(across)?, index / across];
        (at[1] < down).then(|| {
            let part = |n: u32, i: usize| (f64::from(n) / f64::from(image[i])) as f32;
            Frame {
                scale: [0, 1].map(|i| part(size[i], i)),
                offset: [0, 1].map(|i| part(at[i] * size[i], i)),
            }
        })
    }

    /// Where in the image `uv` of the frame is.
    pub fn at(&self, uv: [f32; 2]) -> [f32; 2] {
        [0, 1].map(|i| uv[i] * self.scale[i] + self.offset[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `AnimationMetadataSection.calculateFrameSize` and a texture's frames row by row.
    #[test]
    fn a_frame_is_its_part_of_the_image() {
        let of = |image, size, index| {
            Frame::of(image, size, index).map(|f| [f.at([0.0; 2]), f.at([1.0; 2])])
        };
        let all = Some([[0.0, 0.0], [1.0, 1.0]]);
        assert_eq!(of([128, 128], [None; 2], 0), all);
        assert_eq!(of([128, 256], [None; 2], 1), Some([[0.0, 0.5], [1.0, 1.0]]));
        let wide = [Some(64), Some(64)];
        assert_eq!(of([128, 128], wide, 1), Some([[0.5, 0.0], [1.0, 0.5]]));
        assert_eq!(of([128, 128], wide, 2), Some([[0.0, 0.5], [0.5, 1.0]]));
        assert_eq!(of([128, 128], wide, 4), None);
        for nothing in [[0, 0], [16, 0]] {
            assert_eq!(of(nothing, [None; 2], 0), None);
        }
        assert_eq!(of([16, 16], [Some(0), Some(32)], 0), None);
        let mut head = *b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x80\0\0\x01\0";
        assert_eq!(Frame::png_size(&head), Some([128, 256]));
        head[0] = 0;
        assert_eq!(Frame::png_size(&head), None);
    }

    const ALL: [&str; 4] = ["up", "right", "down", "left"];

    fn tests() -> Vec<Test> {
        ALL.iter().map(|n| test(n).unwrap()).collect()
    }

    /// Both sides of a pane read the same way.
    #[test]
    fn a_pane_s_back_reads_mirrored() {
        assert_eq!(pane_axes([0, 0, 1]), pane_axes([0, 0, -1]));
        assert_eq!(pane_axes([1, 0, 0]), pane_axes([-1, 0, 0]));
        assert_eq!(pane_axes([0, 0, 1]), axes([0, 0, 1]));
    }

    /// `buildContext`: a side reads from outside, the top with north up, the bottom south.
    #[test]
    fn a_face_s_right_is_right_as_seen_from_outside() {
        assert_eq!(axes([0, 0, 1]), [[1, 0, 0], [0, 1, 0]]);
        assert_eq!(axes([0, 0, -1]), [[-1, 0, 0], [0, 1, 0]]);
        assert_eq!(axes([1, 0, 0]), [[0, 0, -1], [0, 1, 0]]);
        assert_eq!(axes([0, 1, 0]), [[1, 0, 0], [0, 0, -1]]);
        assert_eq!(axes([0, -1, 0]), [[1, 0, 0], [0, 0, 1]]);
    }

    /// A pillar lying on its side carries its texture with it.
    #[test]
    fn a_turned_texture_gives_the_directions() {
        let corners = [[0., 1., 1.], [0., 0., 1.], [1., 0., 1.], [1., 1., 1.]];
        let upright = [[0., 0.], [0., 1.], [1., 1.], [1., 0.]];
        assert_eq!(texture_axes(&corners, &upright), Some(axes([0, 0, 1])));
        let turned = [[0., 1.], [1., 1.], [1., 0.], [0., 0.]];
        assert_eq!(
            texture_axes(&corners, &turned),
            Some([[0, -1, 0], [1, 0, 0]])
        );
    }

    #[test]
    fn a_neighbour_joins_unless_the_same_block_covers_it() {
        let east = |n: &Neighbour| n.by == [1, 0, 0];
        let out = [0, 0, 1];
        assert_eq!(outcome(&tests(), out, axes(out), east, |_| false), 0b10);
        let covered = |d| d == [1, 0, 1];
        assert_eq!(outcome(&tests(), out, axes(out), east, covered), 0);
    }

    #[test]
    fn a_tile_is_its_share_of_the_sheet() {
        assert_eq!(on_tile([0., 0., 16., 16.], [8, 8], 17), [2., 4., 4., 6.]);
    }

    /// A roof joins copper as high as itself, and one under a block; not a lower slab.
    #[test]
    fn a_roof_joins_what_is_level_with_it() {
        let full = Roof {
            top: 1.0,
            copper: true,
            slab: None,
        };
        let low = Roof {
            top: 0.5,
            slab: Some(true),
            ..full
        };
        let east = Neighbour {
            by: [1, 0, 0],
            ways: [Some([1, 0, 0]), None],
        };
        let beside = |other: Roof| {
            move |d: Dir3| {
                if d == [1, 0, 0] {
                    other
                } else {
                    Roof::default()
                }
            }
        };
        assert!(roof_joins(full, &east, beside(full)));
        assert!(!roof_joins(full, &east, beside(low)));
        assert!(roof_joins(low, &east, beside(full)));
        let stone = Roof {
            copper: false,
            ..full
        };
        assert!(!roof_joins(full, &east, beside(stone)));
        let under = |d: Dir3| {
            if d == [1, 1, 0] {
                stone
            } else {
                Roof::default()
            }
        };
        assert!(roof_joins(full, &east, under));
        let beside_it = |d: Dir3| {
            if d == [0, 1, 1] {
                stone
            } else {
                Roof::default()
            }
        };
        assert!(roof_joins(full, &east, beside_it));
    }

    /// A vault two wide and three long is one; an L of vaults isn't.
    #[test]
    fn touching_vault_blocks_are_one_vault_when_they_fit() {
        let one = |p: Dir3| (0..3).contains(&p[0]) && p[1..].iter().all(|v| (0..2).contains(v));
        assert_eq!(vault_at([1, 1, 0], Axis::X, one), Some([0; 3]));
        let bent = |p: Dir3| one(p) || p == [3, 0, 0];
        assert_eq!(vault_at([1, 1, 0], Axis::X, bent), None);
        assert_eq!(vault_at([1, 1, 0], Axis::Z, one), None);
    }
}
