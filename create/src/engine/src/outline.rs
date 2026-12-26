//! Catnip's outliner (`Outliner`): what is outlined in the world, under a key each, for as long
//! as it is shown again and eight ticks more while it fades; and the geometry of its outlines
//! (`BlockClusterOutline`, `AABBOutline`).

use crate::kinetics::{Axis, Dir};
use crate::pos::saturating_add as add;
use std::collections::{HashMap, HashSet};

type Pos = [i32; 3];
/// A box's two corners.
pub type Corners = ([f64; 3], [f64; 3]);

/// `OutlineEntry.FADE_TICKS`.
const FADE_TICKS: i32 = 8;
/// How far an outline lies outside what it outlines.
const INFLATE: f64 = 1.0 / 128.0;

#[derive(Clone, Debug)]
struct Entry<S> {
    shape: S,
    /// `ticksTillRemoval`: fading below 0.
    left: i32,
}

#[derive(Clone, Debug)]
pub struct Outliner<K, S> {
    entries: HashMap<K, Entry<S>>,
}

impl<K, S> Default for Outliner<K, S> {
    fn default() -> Self {
        Outliner {
            entries: HashMap::new(),
        }
    }
}

impl<K: std::hash::Hash + Eq, S> Outliner<K, S> {
    /// `showAABB(slot, bb, ttl)`, `showCluster` (`ttl` 1): shown for `ttl` ticks.
    pub fn show(&mut self, key: K, shape: S, ttl: i32) {
        self.entries.insert(key, Entry { shape, left: ttl });
    }

    pub fn keep(&mut self, key: &K) {
        if let Some(e) = self.entries.get_mut(key) {
            e.left = 1;
        }
    }

    pub fn remove(&mut self, key: &K) {
        self.entries.remove(key);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `tickOutlines`.
    pub fn tick(&mut self) {
        self.entries.retain(|_, e| {
            e.left -= 1;
            e.left >= -FADE_TICKS
        });
    }

    /// `renderOutlines`: each outline drawn `partial` into the tick and its alpha.
    pub fn drawn(&self, partial: f32) -> impl Iterator<Item = (&S, f32)> {
        self.entries.values().filter_map(move |e| {
            let alpha = alpha(e.left, partial);
            (alpha >= 1.0 / 8.0).then_some((&e.shape, alpha))
        })
    }
}

fn alpha(left: i32, partial: f32) -> f32 {
    if left >= 0 {
        return 1.0;
    }
    let at = |t: i32| 1.0 + t.min(0) as f32 / FADE_TICKS as f32;
    let (last, now) = (at(left + 1), at(left));
    (last + (now - last) * partial).powi(3)
}

/// `BlockClusterOutline.Cluster`: the outer faces of the blocks `cells`, and the block edges an
/// odd number of them share, each by its lower end and axis.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cluster {
    pub faces: Vec<(Pos, Dir)>,
    pub edges: Vec<(Pos, Axis)>,
}

pub fn cluster(cells: impl IntoIterator<Item = Pos>) -> Cluster {
    let mut cells: Vec<Pos> = cells.into_iter().collect();
    cells.sort_unstable();
    cells.dedup();
    let set: HashSet<Pos> = cells.iter().copied().collect();
    let mut out = Cluster::default();
    let mut edges = HashMap::<(Pos, usize), bool>::new();
    for &p in &cells {
        for d in Dir::ALL {
            if !set.contains(&add(p, d.offset())) {
                out.faces.push((p, d));
            }
        }
        for axis in 0..3 {
            for (a, b) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                let mut o = [0; 3];
                o[(axis + 1) % 3] = a;
                o[(axis + 2) % 3] = b;
                let odd = edges.entry((add(p, o), axis)).or_default();
                *odd = !*odd;
            }
        }
    }
    let axes = [Axis::X, Axis::Y, Axis::Z];
    out.edges = edges
        .into_iter()
        .filter(|(_, odd)| *odd)
        .map(|((p, axis), _)| (p, axes[axis]))
        .collect();
    out
}

/// The texture coordinates of [`face`]'s corners (`bufferQuad`).
pub const FACE_UV: [[f32; 2]; 4] = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];

/// `BlockClusterOutline.bufferBlockFace`: the corners of block `cell`'s face `side`, a 128th of
/// a block outside it (`loadFaceData`).
pub fn face(cell: Pos, side: Dir) -> [[f64; 3]; 4] {
    let corners: [Pos; 4] = match side {
        Dir::Down => [[0, 0, 1], [0, 0, 0], [1, 0, 0], [1, 0, 1]],
        Dir::Up => [[0, 1, 0], [0, 1, 1], [1, 1, 1], [1, 1, 0]],
        Dir::North => [[1, 1, 0], [1, 0, 0], [0, 0, 0], [0, 1, 0]],
        Dir::South => [[0, 1, 1], [0, 0, 1], [1, 0, 1], [1, 1, 1]],
        Dir::West => [[0, 1, 0], [0, 0, 0], [0, 0, 1], [0, 1, 1]],
        Dir::East => [[1, 1, 1], [1, 0, 1], [1, 0, 0], [1, 1, 0]],
    };
    let out = side.offset();
    corners.map(|c| {
        std::array::from_fn(|i| f64::from(cell[i]) + f64::from(c[i]) + f64::from(out[i]) * INFLATE)
    })
}

/// `bufferCuboidLine`: the line from `from` for `length` along `axis`, `width` thick.
pub fn line(from: [f64; 3], axis: Axis, length: f64, width: f64) -> Corners {
    let half = width / 2.0;
    let mut max = from.map(|v| v + half);
    max[axis as usize] += length;
    (from.map(|v| v - half), max)
}

/// `AABBOutline.renderBox` without faces: the twelve edges of the box `min` to `max`, drawn a
/// little outside it, or inside it when `camera` is.
pub fn box_edges((min, max): Corners, camera: [f64; 3], width: f64) -> [Corners; 12] {
    let inside = (0..3).all(|i| min[i] <= camera[i] && camera[i] < max[i]);
    let by = if inside { -INFLATE } else { INFLATE };
    let (min, max) = (min.map(|v| v - by), max.map(|v| v + by));
    let axes = [Axis::X, Axis::Y, Axis::Z];
    std::array::from_fn(|n| {
        let (axis, a, b) = (n / 4, n & 1, n >> 1 & 1);
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let mut from = min;
        from[u] = [min[u], max[u]][a];
        from[v] = [min[v], max[v]][b];
        line(from, axes[axis], max[axis] - min[axis], width)
    })
}

/// `VoxelShape.forAllEdges`: the edges of the shape that `boxes` (each `min` then `max`) make
/// together.
pub fn shape_edges(boxes: &[[f64; 6]]) -> Vec<[[f64; 3]; 2]> {
    let cuts: [Vec<f64>; 3] = std::array::from_fn(|i| {
        let mut at: Vec<f64> = boxes.iter().flat_map(|b| [b[i], b[i + 3]]).collect();
        at.sort_unstable_by(f64::total_cmp);
        at.dedup();
        at
    });
    // Whether the cell above cut `c` of each axis is filled.
    let filled = |c: [Option<usize>; 3]| {
        let mid = |i: usize| Some((cuts[i].get(c[i]?)? + cuts[i].get(c[i]? + 1)?) / 2.0);
        let (Some(x), Some(y), Some(z)) = (mid(0), mid(1), mid(2)) else {
            return false;
        };
        let at = [x, y, z];
        boxes
            .iter()
            .any(|b| (0..3).all(|i| b[i] < at[i] && at[i] < b[i + 3]))
    };
    let mut edges = Vec::new();
    for axis in 0..3 {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        for a in 0..cuts[u].len() {
            for b in 0..cuts[v].len() {
                let mut open: Option<usize> = None;
                for c in 0..cuts[axis].len() {
                    let around = [(0, 0), (0, 1), (1, 1), (1, 0)].map(|(da, db)| {
                        let mut cell = [None; 3];
                        cell[axis] = Some(c);
                        cell[u] = (a + da).checked_sub(1);
                        cell[v] = (b + db).checked_sub(1);
                        filled(cell)
                    });
                    let n = around.iter().filter(|f| **f).count();
                    let edge = n % 2 == 1 || n == 2 && around[0] == around[2];
                    if edge {
                        open.get_or_insert(c);
                    } else if let Some(from) = open.take() {
                        let end = |c: usize| {
                            let mut p = [0.0; 3];
                            p[axis] = cuts[axis][c];
                            p[u] = cuts[u][a];
                            p[v] = cuts[v][b];
                            p
                        };
                        edges.push([end(from), end(c)]);
                    }
                }
            }
        }
    }
    edges
}

/// The corners of the box `min` to `max` grown by `by` (`AABB.inflate`: a box shrunk past
/// itself has its corners put back in order).
pub fn inflated((min, max): Corners, by: f64) -> Corners {
    let (a, b) = (min.map(|v| v - by), max.map(|v| v + by));
    (
        std::array::from_fn(|i| a[i].min(b[i])),
        std::array::from_fn(|i| a[i].max(b[i])),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shape_s_edges_run_only_where_its_outside_turns() {
        let cube = [0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        assert_eq!(shape_edges(&[cube]).len(), 12);
        // Two halves are one box, a box inside another adds none.
        let halves = [
            [0.0, 0.0, 0.0, 0.5, 1.0, 1.0],
            [0.5, 0.0, 0.0, 1.0, 1.0, 1.0],
        ];
        assert_eq!(shape_edges(&halves), shape_edges(&[cube]));
        assert_eq!(
            shape_edges(&[cube, [0.2, 0.2, 0.2, 0.8, 0.8, 0.8]]),
            shape_edges(&[cube])
        );
        // An upright cross: twelve corners, above, below and between.
        let cross = [
            [-1.0, 0.0, 0.0, 2.0, 1.0, 1.0],
            [0.0, 0.0, -1.0, 1.0, 1.0, 2.0],
        ];
        assert_eq!(shape_edges(&cross).len(), 36);
        assert!(shape_edges(&[]).is_empty());
    }

    #[test]
    fn an_outline_stays_while_kept_then_fades() {
        let mut o = Outliner::<u8, ()>::default();
        o.show(1, (), 1);
        for _ in 0..20 {
            o.keep(&1);
            o.tick();
            assert_eq!(o.drawn(1.0).map(|(_, a)| a).collect::<Vec<_>>(), [1.0]);
        }
        let mut seen = Vec::new();
        while !o.is_empty() {
            o.tick();
            seen.push(o.drawn(1.0).next().map(|(_, a)| a));
        }
        assert_eq!(seen.len(), 9);
        assert_eq!(seen[0], Some((7.0f32 / 8.0).powi(3)));
        assert_eq!(seen[3], Some(1.0 / 8.0));
        // Too faint to draw, then gone.
        assert_eq!(seen[4], None);
        // Shown again while fading, it is whole at once; removed, it goes at once.
        o.show(1, (), 1);
        o.tick();
        o.tick();
        o.show(1, (), 1);
        assert_eq!(o.drawn(0.5).map(|(_, a)| a).collect::<Vec<_>>(), [1.0]);
        o.remove(&1);
        assert!(o.drawn(0.0).next().is_none());
    }

    #[test]
    fn a_cluster_outlines_the_union() {
        let one = cluster([[0, 0, 0]]);
        assert_eq!((one.faces.len(), one.edges.len()), (6, 12));
        // Two side by side: the shared face and its four edges go.
        let two = cluster([[0, 0, 0], [1, 0, 0], [1, 0, 0]]);
        assert_eq!((two.faces.len(), two.edges.len()), (10, 16));
        // An L keeps the edge in its corner, three of its blocks meeting there.
        let l = cluster([[0, 0, 0], [1, 0, 0], [0, 1, 0]]);
        assert!(l.edges.contains(&([1, 1, 0], Axis::Z)));
        // Two blocks that meet in an edge alone don't draw it.
        let diagonal = cluster([[0, 0, 0], [1, 1, 0]]);
        assert!(!diagonal.edges.contains(&([1, 1, 0], Axis::Z)));
        assert_eq!(diagonal.faces.len(), 12);
    }

    #[test]
    fn faces_and_edges_lie_just_outside_the_block() {
        assert!(
            face([2, 3, 4], Dir::Up)
                .iter()
                .all(|c| c[1] == 4.0 + INFLATE)
        );
        assert!(
            face([2, 3, 4], Dir::West)
                .iter()
                .all(|c| c[0] == 2.0 - INFLATE)
        );
        let (min, max) = line([1.0, 2.0, 3.0], Axis::Y, 1.0, 0.5);
        assert_eq!((min, max), ([0.75, 1.75, 2.75], [1.25, 3.25, 3.25]));
        let unit = ([0.0; 3], [1.0; 3]);
        let lowest = |camera| {
            box_edges(unit, camera, 0.0)
                .iter()
                .map(|e| e.0[0])
                .fold(f64::MAX, f64::min)
        };
        assert_eq!(lowest([5.0; 3]), -INFLATE);
        assert_eq!(lowest([0.5; 3]), INFLATE);
        // A flat box shrunk has a thickness again.
        let (min, max) = inflated(([0.0; 3], [1.0, 0.0, 1.0]), -0.25);
        assert_eq!((min, max), ([0.25, -0.25, 0.25], [0.75, 0.25, 0.75]));
    }
}
