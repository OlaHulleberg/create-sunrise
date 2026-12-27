//! The curved track joined to track blocks (`TrackBlockEntity.connections`, `BezierConnection`
//! as `TrackPlacement.placeTracks` adds it): each curve is kept at both of its track blocks, the
//! first one's copy primary (it draws the curve), the other's the same curve reversed.

use crate::bezier::{Curve, Vec3, dot, normalize};
use crate::block_entity::SmartBlockEntity;
use crate::schematic::{Mirror, Rotation};
use crate::track::{STOCK_MATERIAL, TrackShape, curve_material};
use std::collections::{HashMap, HashSet};

/// What the curve `c` adds to its track block `item` (`TrackBlock.getRequiredItems`): one of the
/// block's own item for every two sleeper segments of a curve of its own material, or one of the
/// other material's item for a curve of another (as Create charges a single stack of the other
/// material, whatever its curve's length), and twice the track cost in metal girders for a curve
/// laid with them. `item_for_material` maps a curve's material id to the item that pays for it.
/// The caller decides what an unknown material pays with (Create's andesite track, as
/// `TrackMaterial.deserialize` falls back to it).
pub fn curve_items(
    item: &str,
    c: &Saved,
    item_for_material: impl Fn(&str) -> String,
) -> Vec<(String, u32)> {
    let cost = (c.curve().segments as u32).div_ceil(2);
    let paid = item_for_material(&c.material);
    let tracks = if paid == item { cost } else { 1 };
    let mut out = vec![(paid, tracks)];
    if c.girder {
        out.push(("create:metal_girder".to_owned(), cost.saturating_mul(2)));
    }
    out
}

/// One end's view of a curve: the track block at its other end and the curve from here.
#[derive(Clone, Debug, PartialEq)]
pub struct Connection {
    pub to: [i32; 3],
    pub curve: Curve,
    /// `isPrimary`: the copy that draws it.
    pub primary: bool,
    /// `hasGirder`: laid with metal girders under it.
    pub girder: bool,
    /// The curve's material id (`BezierConnection.getMaterial`), the same at both ends.
    pub material: String,
}

/// What a curve is made of, as saved and sent: its ends' blocks, starts, axes and normals,
/// whether it has a girder, and its material id (stock `create:andesite` for legacy curves).
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub from: [i32; 3],
    pub to: [i32; 3],
    pub starts: [Vec3; 2],
    pub axes: [Vec3; 2],
    pub normals: [Vec3; 2],
    /// `hasGirder`.
    pub girder: bool,
    /// `TrackMaterial` id. Unset legacy NBT reads as [`STOCK_MATERIAL`]; unknown ids are kept.
    pub material: String,
}

impl Saved {
    pub fn curve(&self) -> Curve {
        Curve::new(self.starts, self.axes, self.normals)
    }

    /// Whether tracks can be laid along it: a schematic's file may hold any numbers. It joins two
    /// tracks and starts at them, and neither they nor its handles are further apart than a curve
    /// can be laid.
    pub fn can_be_laid(&self) -> bool {
        let longest = f64::from(crate::track::LONGEST_PLACEMENT);
        let at = |p: [i32; 3], v: Vec3| (0..3).all(|i| (v[i] - f64::from(p[i])).abs() <= 2.0);
        let apart = (0..3).map(|i| f64::from(self.to[i]) - f64::from(self.from[i]));
        self.from != self.to
            && at(self.from, self.starts[0])
            && at(self.to, self.starts[1])
            && apart.map(|d| d * d).sum::<f64>() <= longest * longest
            && Curve::handle_between(self.starts, self.axes) <= longest
            && self.normals.iter().flatten().all(|n| n.is_finite())
    }

    /// The curve as a track at `pos` reads it: `TrackBlockEntity` saves it from its own place.
    pub fn read_at(mut self, pos: [i32; 3]) -> Self {
        let by: [i32; 3] = std::array::from_fn(|i| pos[i].wrapping_sub(self.from[i]));
        self.from = pos;
        for (v, d) in self.to.iter_mut().zip(by) {
            *v = v.wrapping_add(d);
        }
        for start in &mut self.starts {
            for (v, d) in start.iter_mut().zip(by) {
                *v += f64::from(d);
            }
        }
        self
    }

    /// `BezierConnection.secondary`: the curve as the track at its other end holds it.
    pub fn secondary(self) -> Self {
        let swap = |[a, b]: [Vec3; 2]| [b, a];
        Saved {
            from: self.to,
            to: self.from,
            starts: swap(self.starts),
            axes: swap(self.axes),
            normals: swap(self.normals),
            girder: self.girder,
            material: self.material,
        }
    }

    /// `TrackBlockEntity.transform` for a schematic's print (`StructureTransform` about Y,
    /// mirrored first): the curve turned about its first track, each start then on the graph's
    /// grid (`TrackNodeLocation`).
    pub fn transformed(self, mirror: Mirror, rotation: Rotation) -> Self {
        let turn = |v: Vec3| {
            let to = |x: f64, z: f64| [x, v[1], z];
            let [x, z] = match mirror {
                Mirror::LeftRight => [v[0], -v[2]],
                Mirror::FrontBack => [-v[0], v[2]],
                Mirror::None => [v[0], v[2]],
            };
            match rotation {
                Rotation::Clockwise90 => to(-z, x),
                Rotation::Clockwise180 => to(-x, -z),
                Rotation::Counterclockwise90 => to(z, -x),
                Rotation::None => to(x, z),
            }
        };
        let half = |v: f64| (v * 2.0 + 0.5).floor() / 2.0;
        let node = |v: Vec3| [half(v[0]), v[1].floor(), half(v[2])];
        let centre = self.from.map(|v| f64::from(v) + 0.5);
        let start = turn(std::array::from_fn(|i| self.starts[0][i] - centre[i]));
        let start: Vec3 = std::array::from_fn(|i| start[i] + centre[i]);
        let along = turn(std::array::from_fn(|i| {
            self.starts[1][i] - self.starts[0][i]
        }));
        let to = turn(std::array::from_fn(|i| {
            f64::from(self.to[i].wrapping_sub(self.from[i]))
        }));
        Saved {
            from: self.from,
            to: std::array::from_fn(|i| self.from[i].wrapping_add(to[i].round() as i32)),
            starts: [
                node(start),
                node(std::array::from_fn(|i| start[i] + along[i])),
            ],
            axes: self.axes.map(turn),
            normals: self.normals.map(turn),
            girder: self.girder,
            material: self.material,
        }
    }

    /// The numbers in a row: 6 ints, then 18 floats.
    pub fn numbers(&self) -> ([i32; 6], [f64; 18]) {
        let mut f = [0.0; 18];
        let mut k = 0;
        for set in [self.starts, self.axes, self.normals] {
            for v in set {
                f[k..k + 3].copy_from_slice(&v);
                k += 3;
            }
        }
        let (a, b) = (self.from, self.to);
        ([a[0], a[1], a[2], b[0], b[1], b[2]], f)
    }

    pub fn from_numbers(i: [i32; 6], f: [f64; 18]) -> Saved {
        let v = |k: usize| [f[k], f[k + 1], f[k + 2]];
        Saved {
            from: [i[0], i[1], i[2]],
            to: [i[3], i[4], i[5]],
            starts: [v(0), v(3)],
            axes: [v(6), v(9)],
            normals: [v(12), v(15)],
            girder: false,
            material: STOCK_MATERIAL.to_owned(),
        }
    }
}

/// What stands at an end of a curve that a save, a print or `/data` gives a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveEnd {
    /// A track that holds curves (`HAS_BE`, or a portal's).
    Holds,
    /// A plain track along the curve's axis there.
    Plain,
    /// Its column isn't in yet.
    Away,
    /// Anything else.
    Gone,
}

/// What becomes of such a curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveFate {
    /// It stays, for now where an end or the data is still to come.
    Stays,
    /// It stays, and its plain ends, the first, the second or both, are made to hold it.
    Turns([bool; 2]),
    /// It goes without dropping.
    Goes,
}

/// `TrackBlockEntity.validateConnections` for a curve between `ends`, asked again as each end's
/// column comes in. `listed`: whether the data of the track that draws it lists it, None while
/// that is still to be read. A curve only the railway's file has was broken in a version that
/// didn't save the railway after it: Create's repair of a plain end is for a listed one alone.
/// Older versions also kept a listed curve between two plain tracks (`/setblock` with its data).
pub fn curve_fate(ends: [CurveEnd; 2], listed: Option<bool>) -> CurveFate {
    use CurveEnd::{Away, Gone, Plain};
    if ends.contains(&Gone) {
        return CurveFate::Goes;
    }
    let plain = ends.map(|e| e == Plain);
    match listed {
        _ if plain == [false; 2] => CurveFate::Stays,
        Some(false) => CurveFate::Goes,
        Some(true) if !ends.contains(&Away) => CurveFate::Turns(plain),
        _ => CurveFate::Stays,
    }
}

/// A dimension's curves by track block, and the blocks whose curves changed since clients were
/// told.
#[derive(Debug, Default)]
pub struct Curves {
    pub at: HashMap<[i32; 3], Vec<Connection>>,
    pub changed: Vec<[i32; 3]>,
    /// Counts every change, for the track graph to know it must be built again.
    pub revision: u64,
    /// Fake track to lay (true) or take up (false) along curves added or gone
    /// (`manageFakeTracksAlong`), for the glue.
    pub fake: Vec<([i32; 3], bool)>,
    /// Curves taken up with a track (`removeInboundConnections(dropAndDiscard)`), for the glue
    /// to drop their items (`spawnItems`).
    pub dropped: Vec<Saved>,
    /// Curves taken up without drops (`cancelDrops`), for the glue to take out of the data of the
    /// tracks at their ends.
    pub taken: Vec<Saved>,
    /// Each loaded track block holding a primary curve's `SmartBlockEntity` lazy tick (rate 100,
    /// `TrackBlockEntity`'s `setLazyTickRate`), for `lazyTick`'s fake track.
    pub lazy: HashMap<[i32; 3], SmartBlockEntity>,
    /// Curves (from, to) the track at `from` drew when it was saved but didn't list, until both
    /// ends are seen to hold them: not saved with it before.
    pub unsure: HashSet<([i32; 3], [i32; 3])>,
    /// The chunk sections in which a block's light changed since the last [`Curves::relit`].
    pub lit: HashSet<[i32; 3]>,
    /// The tracks whose curves such a change can reach: in how many ticks their light is read anew,
    /// and whether it changed again since.
    relit: HashMap<[i32; 3], (u8, bool)>,
    /// The tracks of `at` by column, kept with it.
    columns: HashMap<[i32; 2], HashSet<[i32; 3]>>,
}

/// How long the light may take to spread and reach the players, in ticks.
const RELIT_AFTER: u8 = 10;

/// Whether light in the chunk section `section` can reach `curve`, which lies between its ends and
/// its handles' far points.
fn lights(section: [i32; 3], curve: &Curve) -> bool {
    let points = [curve.starts, curve.finishes].concat();
    (0..3).all(|i| {
        let low = f64::from(section[i] << 4);
        let along = || points.iter().map(|p| p[i]);
        along().any(|v| v <= low + 31.0) && along().any(|v| v >= low - 15.0)
    })
}

fn column_of(pos: [i32; 3]) -> [i32; 2] {
    [pos[0] >> 4, pos[2] >> 4]
}

/// `manageFakeTracksAlong`: the blocks a curve's fake track takes, a block above each column it
/// rasterises to.
pub fn fake_track_along(curve: &Curve) -> Vec<[i32; 3]> {
    curve
        .rasterise()
        .into_iter()
        .map(|(k, y)| [k[0], y.floor() as i32 + 1, k[1]])
        .collect()
}

impl Curves {
    /// `addConnection` on both ends: `from`'s copy primary, `to`'s the reverse. An end that
    /// already holds the same curve to the same block is left as it is
    /// (`BezierConnection.equalsSansMaterial`), keeping its material even when the new curve
    /// has another.
    pub fn add(&mut self, s: Saved) {
        self.insert(s, true);
    }

    /// A curve saved with the railway, put back: its fake track is already in the world and
    /// no block is told of it.
    pub fn restore(&mut self, s: Saved) {
        self.insert(s, false);
    }

    fn insert(&mut self, s: Saved, placing: bool) {
        let curve = s.curve();
        let back = Curve::new(
            [s.starts[1], s.starts[0]],
            [s.axes[1], s.axes[0]],
            [s.normals[1], s.normals[0]],
        );
        for (here, there, curve, primary) in
            [(s.from, s.to, curve, true), (s.to, s.from, back, false)]
        {
            self.columns
                .entry(column_of(here))
                .or_default()
                .insert(here);
            let list = self.at.entry(here).or_default();
            if list
                .iter()
                .any(|c| c.to == there && c.curve == curve && c.girder == s.girder)
            {
                continue;
            }
            list.retain(|c| c.to != there);
            if primary && placing {
                self.fake
                    .extend(fake_track_along(&curve).into_iter().map(|p| (p, true)));
            }
            list.push(Connection {
                to: there,
                curve,
                primary,
                girder: s.girder,
                material: s.material.clone(),
            });
            if placing {
                self.changed.push(here);
            }
            self.revision += 1;
        }
    }

    /// Takes the track at `pos` out of `at` and its column.
    fn take(&mut self, pos: [i32; 3]) -> Option<Vec<Connection>> {
        let list = self.at.remove(&pos)?;
        let column = column_of(pos);
        if let Some(held) = self.columns.get_mut(&column) {
            held.remove(&pos);
            if held.is_empty() {
                self.columns.remove(&column);
            }
        }
        Some(list)
    }

    /// The tracks holding curves in column (cx, cz).
    pub fn tracks_in(&self, cx: i32, cz: i32) -> impl Iterator<Item = [i32; 3]> + '_ {
        self.columns.get(&[cx, cz]).into_iter().flatten().copied()
    }

    /// `TrackBlockEntity.getConnections().containsKey`: whether the track at `from` holds a
    /// curve to the track at `to`.
    pub fn connected(&self, from: [i32; 3], to: [i32; 3]) -> bool {
        self.at
            .get(&from)
            .is_some_and(|l| l.iter().any(|c| c.to == to))
    }

    /// `TrackBlockEntity.isTilted` of the track of `shape` at `pos`: a flat straight one that a
    /// slope comes up to from one side and another goes on up from on the other
    /// (`TrackBlockEntityTilt.tryApplySmoothing`). Nothing else joins onto it.
    pub fn tilted(&self, pos: [i32; 3], shape: TrackShape) -> bool {
        let ([along], Some(list)) = (shape.axes(), self.at.get(&pos)) else {
            return false;
        };
        let mut slopes = (list.iter()).filter(|c| c.curve.starts[0][1] != c.curve.starts[1][1]);
        let (Some(a), Some(b), None) = (slopes.next(), slopes.next(), slopes.next()) else {
            return false;
        };
        let [way_a, way_b] = [a, b].map(|c| normalize(c.curve.axes[0]));
        let climb = |c: &Connection| c.curve.starts[1][1] - c.curve.starts[0][1];
        along[1] == 0.0
            && dot(way_a, way_b) <= -1.0 + 1.0 / 64.0
            && (climb(a) > 0.0) != (climb(b) > 0.0)
    }

    /// The track at `pos` is gone (`TrackBlockEntity.removeInboundConnections`): its curves
    /// and their other ends' copies go too; the other ends, for the caller to update. Each gone
    /// curve is recorded once in `dropped` from its primary end, with its material.
    pub fn remove_at(&mut self, pos: [i32; 3]) -> Vec<[i32; 3]> {
        let Some(list) = self.take(pos) else {
            return Vec::new();
        };
        let others: Vec<[i32; 3]> = list.iter().map(|c| c.to).collect();
        // Each curve's fake track goes with it (drawn from its primary copy either end).
        for c in &list {
            let primary = if c.primary {
                Some((pos, c.to, c.curve.clone(), c.girder, c.material.clone()))
            } else {
                self.at
                    .get(&c.to)
                    .and_then(|l| l.iter().find(|o| o.to == pos && o.primary))
                    .map(|o| (c.to, pos, o.curve.clone(), o.girder, o.material.clone()))
            };
            if let Some((from, to, curve, girder, material)) = primary {
                self.unsure.remove(&(from, to));
                self.fake
                    .extend(fake_track_along(&curve).into_iter().map(|p| (p, false)));
                self.dropped.push(Saved {
                    from,
                    to,
                    starts: curve.starts,
                    axes: curve.axes,
                    normals: curve.normals,
                    girder,
                    material,
                });
            }
        }
        for o in &others {
            if let Some(l) = self.at.get_mut(o) {
                l.retain(|c| c.to != pos);
                if l.is_empty() {
                    self.take(*o);
                }
            }
        }
        self.changed.push(pos);
        self.revision += 1;
        self.changed.extend(&others);
        self.lazy
            .retain(|p, _| self.at.get(p).is_some_and(|l| l.iter().any(|c| c.primary)));
        others
    }

    /// [`Self::remove_at`] for a plain track put over the one at `pos`: nothing drops.
    pub fn take_at(&mut self, pos: [i32; 3]) -> Vec<[i32; 3]> {
        let before = self.dropped.len();
        let others = self.remove_at(pos);
        self.taken.extend(self.dropped.drain(before..));
        others
    }

    /// `TrackBlockEntity.read`: the track at `pos` draws the curves its saved data lists and no
    /// others (`connections.clear()` first). One it no longer lists goes without dropping, its
    /// fake track taken up. The far ends of those that went.
    pub fn load(&mut self, pos: [i32; 3], listed: Vec<Saved>) -> Vec<[i32; 3]> {
        let gone: Vec<[i32; 3]> = self
            .at
            .get(&pos)
            .into_iter()
            .flatten()
            .filter(|c| c.primary && !listed.iter().any(|s| s.from == pos && s.to == c.to))
            .map(|c| c.to)
            .collect();
        for to in &gone {
            self.remove_curve(pos, *to);
        }
        self.unsure.retain(|(from, _)| *from != pos);
        for s in listed {
            self.add(s);
        }
        gone
    }

    /// The curves that start at `pos` go and drop nothing: what its data says of them is newer.
    pub fn forget_at(&mut self, pos: [i32; 3]) {
        let list = self.at.get(&pos).into_iter().flatten();
        let others: Vec<[i32; 3]> = list.filter(|c| c.primary).map(|c| c.to).collect();
        for to in others {
            self.remove_curve(pos, to);
        }
    }

    /// `CurvedTrackDestroyPacket`: `removeConnection` at the track at `from` and at the one at
    /// `to`, its fake track taken up with it. The curve as drawn from its primary end, for the
    /// caller's drops; None (and nothing changed) if `from` holds no curve to `to`.
    pub fn remove_curve(&mut self, from: [i32; 3], to: [i32; 3]) -> Option<Saved> {
        let list = self.at.get(&from)?;
        let i = list.iter().position(|c| c.to == to)?;
        let c = &list[i];
        let primary = if c.primary {
            Some((from, to, c.curve.clone(), c.girder, c.material.clone()))
        } else {
            self.at
                .get(&to)
                .and_then(|l| l.iter().find(|o| o.to == from && o.primary))
                .map(|o| (to, from, o.curve.clone(), o.girder, o.material.clone()))
        }?;
        let (pfrom, pto, curve, girder, material) = primary;
        self.fake
            .extend(fake_track_along(&curve).into_iter().map(|p| (p, false)));
        for (here, there) in [(from, to), (to, from)] {
            if let Some(l) = self.at.get_mut(&here) {
                l.retain(|c| c.to != there);
                if l.is_empty() {
                    self.take(here);
                }
            }
            self.changed.push(here);
        }
        self.revision += 1;
        self.unsure.remove(&(pfrom, pto));
        self.lazy
            .retain(|p, _| self.at.get(p).is_some_and(|l| l.iter().any(|c| c.primary)));
        Some(Saved {
            from: pfrom,
            to: pto,
            starts: curve.starts,
            axes: curve.axes,
            normals: curve.normals,
            girder,
            material,
        })
    }

    /// `TrackBlockEntity.lazyTick` at rate 100: each loaded track holding a primary curve ticks
    /// (first at its `initialize`, then every 101 ticks), and one that is due lays its primary
    /// curves' fake track again (`manageFakeTracksAlong(connection, false)`) for the glue. A
    /// track that is unloaded or has no primary curve left loses its state, as its block entity
    /// does.
    pub fn lazy_tick(&mut self, loaded: impl Fn([i32; 3]) -> bool) {
        self.lazy.retain(|p, _| {
            loaded(*p) && self.at.get(p).is_some_and(|l| l.iter().any(|c| c.primary))
        });
        for (pos, list) in &self.at {
            if !loaded(*pos) || !list.iter().any(|c| c.primary) {
                continue;
            }
            let due = self
                .lazy
                .entry(*pos)
                .or_insert_with(|| SmartBlockEntity::new(100))
                .tick();
            if due {
                for c in list.iter().filter(|c| c.primary) {
                    self.fake
                        .extend(fake_track_along(&c.curve).into_iter().map(|p| (p, true)));
                }
            }
        }
    }

    /// The curves whose primary end is in column (cx, cz), to save with it.
    pub fn column(&self, cx: i32, cz: i32) -> Vec<Saved> {
        let mut out: Vec<Saved> = self
            .tracks_in(cx, cz)
            .flat_map(|p| self.drawn_from(p))
            .filter(|s| !self.unsure.contains(&(s.from, s.to)))
            .collect();
        out.sort_by_key(|s| (s.from, s.to));
        out
    }

    /// The tracks to draw anew this tick, as a block near a curve of theirs gives or stops another
    /// light than it did (`TrackVisual.collectLightSections`).
    pub fn relit(&mut self) -> Vec<[i32; 3]> {
        let lit = std::mem::take(&mut self.lit);
        if !lit.is_empty() {
            for (pos, list) in &self.at {
                let reached = |c: &Connection| lit.iter().any(|s| lights(*s, &c.curve));
                if list.iter().any(|c| c.primary && reached(c)) {
                    let wait = self.relit.entry(*pos).or_insert((RELIT_AFTER + 1, false));
                    wait.1 = wait.0 <= RELIT_AFTER;
                }
            }
        }
        let mut due = Vec::new();
        self.relit.retain(|pos, (ticks, again)| {
            *ticks -= 1;
            if *ticks > 0 {
                return true;
            }
            due.push(*pos);
            *ticks = RELIT_AFTER;
            std::mem::take(again)
        });
        due
    }

    /// Every primary curve, to save with the railway.
    pub fn primaries(&self) -> Vec<Saved> {
        let mut out: Vec<Saved> = self.at.keys().flat_map(|p| self.drawn_from(*p)).collect();
        out.sort_by_key(|s| (s.from, s.to));
        out
    }

    /// The primary curves drawn from `pos`.
    pub fn drawn_from(&self, pos: [i32; 3]) -> Vec<Saved> {
        self.at.get(&pos).map_or_else(Vec::new, |list| {
            list.iter()
                .filter(|c| c.primary)
                .map(|c| Saved {
                    from: pos,
                    to: c.to,
                    starts: c.curve.starts,
                    axes: c.curve.axes,
                    normals: c.curve.normals,
                    girder: c.girder,
                    material: c.material.clone(),
                })
                .collect()
        })
    }

    /// The curves another track draws to the one at `pos`.
    pub fn drawn_to(&self, pos: [i32; 3]) -> Vec<Saved> {
        let from = self.at.get(&pos).into_iter().flatten();
        from.filter(|c| !c.primary)
            .flat_map(|c| self.drawn_from(c.to))
            .filter(|c| c.to == pos)
            .collect()
    }
}

/// The mod message channel for curves, server to client.
pub const CHANNEL: &str = "create:track_curves";

/// A block's primary curves as clients get them: the block, then each curve's numbers,
/// girder flag and material id; a block with none clears what it drew.
pub fn encode(list: &[([i32; 3], Vec<Saved>)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (pos, curves) in list {
        for v in pos {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.push(curves.len().min(255) as u8);
        for s in curves.iter().take(255) {
            let (i, f) = s.numbers();
            for v in i {
                out.extend_from_slice(&v.to_le_bytes());
            }
            for v in f {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out.push(u8::from(s.girder));
            let bytes = s.material.as_bytes();
            let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&bytes[..bytes.len().min(len as usize)]);
        }
    }
    out
}

pub fn decode(mut data: &[u8]) -> Vec<([i32; 3], Vec<Saved>)> {
    let mut out = Vec::new();
    let int = |d: &[u8], k: usize| i32::from_le_bytes([d[k], d[k + 1], d[k + 2], d[k + 3]]);
    while data.len() >= 13 {
        let pos = [int(data, 0), int(data, 4), int(data, 8)];
        let n = usize::from(data[12]);
        data = &data[13..];
        let mut curves = Vec::with_capacity(n);
        for _ in 0..n {
            if data.len() < 24 + 144 + 1 + 4 {
                return out;
            }
            let i: [i32; 6] = std::array::from_fn(|k| int(data, 4 * k));
            let f: [f64; 18] = std::array::from_fn(|k| {
                let b = &data[24 + 8 * k..32 + 8 * k];
                f64::from_le_bytes(b.try_into().unwrap_or([0; 8]))
            });
            let mut s = Saved::from_numbers(i, f);
            s.girder = data[24 + 144] != 0;
            let len = int(data, 24 + 144 + 1) as u32 as usize;
            let start: usize = 24 + 144 + 1 + 4;
            if data.len() < start.saturating_add(len) {
                return out;
            }
            s.material =
                curve_material(std::str::from_utf8(&data[start..start + len]).ok()).to_owned();
            curves.push(s);
            data = &data[start + len..];
        }
        out.push((pos, curves));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: Vec3 = [0.0, 1.0, 0.0];

    fn turn() -> Saved {
        Saved {
            from: [0, 0, 0],
            to: [8, 0, 8],
            starts: [[0.5, 0.0, 0.5], [8.5, 0.0, 8.5]],
            axes: [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
            normals: [UP, UP],
            girder: false,
            material: STOCK_MATERIAL.to_owned(),
        }
    }

    /// The curve of a quarter turn laid by hand, as the game saved it.
    fn laid() -> Saved {
        Saved {
            from: [0, 120, 0],
            to: [8, 120, 8],
            starts: [[1.0, 120.0, 0.5], [8.5, 120.0, 8.0]],
            axes: [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
            normals: [UP, UP],
            girder: false,
            material: STOCK_MATERIAL.to_owned(),
        }
    }

    #[test]
    fn a_curve_is_drawn_anew_once_light_near_it_had_time_to_spread() {
        let mut c = Curves::default();
        c.add(turn());
        let run = |c: &mut Curves, ticks: u8| (0..ticks).flat_map(|_| c.relit()).count();
        c.lit.extend([[2, 0, 0], [0, -2, 0]]);
        assert_eq!(run(&mut c, 50), 0, "too far to reach it");
        c.lit.insert([1, -1, 0]);
        assert_eq!(run(&mut c, RELIT_AFTER), 0);
        assert_eq!(c.relit(), [[0; 3]], "the track that draws it");
        assert_eq!(run(&mut c, 50), 0);
        // One that flickers: at most so often, and once more after its last change.
        for _ in 0..RELIT_AFTER * 4 {
            c.lit.insert([0; 3]);
            c.relit();
        }
        assert_eq!(run(&mut c, 50), 2);
    }

    #[test]
    fn a_flat_track_between_a_slope_up_to_it_and_one_on_up_is_tilted() {
        let slope = |x: i32, [y0, y1]: [i32; 2]| Saved {
            from: [x, y0, 0],
            to: [x + 10, y1, 0],
            starts: [
                [f64::from(x) + 1.0, f64::from(y0), 0.5],
                [f64::from(x) + 10.0, f64::from(y1), 0.5],
            ],
            axes: [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]],
            ..turn()
        };
        let tilted = |curves: &[Saved], shape| {
            let mut c = Curves::default();
            curves.iter().for_each(|s| c.add(s.clone()));
            c.tilted([10, 68, 0], shape)
        };
        let (up, on) = (slope(0, [64, 68]), slope(10, [68, 72]));
        assert!(tilted(&[up.clone(), on.clone()], TrackShape::Xo));
        assert!(!tilted(std::slice::from_ref(&up), TrackShape::Xo));
        // Over a top, on along the flat, and at a crossing.
        assert!(!tilted(&[up.clone(), slope(10, [68, 64])], TrackShape::Xo));
        assert!(!tilted(&[up.clone(), slope(10, [68, 68])], TrackShape::Xo));
        assert!(!tilted(&[up, on], TrackShape::CrO));
    }

    #[test]
    fn a_plain_end_holds_a_curve_only_its_track_s_data_lists() {
        use CurveEnd::{Away, Gone, Holds, Plain};
        use CurveFate::{Goes, Stays, Turns};
        let all = [Some(true), Some(false), None];
        let fates = |ends: [CurveEnd; 2]| {
            let back = [ends[1], ends[0]];
            all.map(|l| (curve_fate(ends, l), curve_fate(back, l)))
        };
        let same = |f| [(f, f); 3];
        for other in [Holds, Plain, Away, Gone] {
            assert_eq!(fates([Gone, other]), same(Goes));
        }
        let both = Turns([true; 2]);
        assert_eq!(
            fates([Plain, Plain]),
            [(both, both), (Goes, Goes), (Stays, Stays)]
        );
        for [a, b] in [[Holds, Holds], [Holds, Away], [Away, Away]] {
            assert_eq!(fates([a, b]), same(Stays));
        }
        assert_eq!(
            fates([Holds, Plain]),
            [
                (Turns([false, true]), Turns([true, false])),
                (Goes, Goes),
                (Stays, Stays)
            ]
        );
        assert_eq!(
            fates([Away, Plain]),
            [(Stays, Stays), (Goes, Goes), (Stays, Stays)]
        );
    }

    #[test]
    fn a_printed_curve_turns_and_mirrors_with_its_tracks() {
        use crate::schematic::{transform, transform_vec};
        let c = laid().read_at([3, 64, -5]);
        let rel = |v: Vec3| std::array::from_fn(|i| v[i] - f64::from(c.from[i]));
        let close = |a: Vec3, b: Vec3| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-9);
        for mirror in Mirror::ALL {
            for rotation in Rotation::ALL {
                let t = c.clone().transformed(mirror, rotation);
                let at = format!("{mirror:?} {rotation:?}");
                let to = std::array::from_fn(|i| c.to[i] - c.from[i]);
                let to = transform(to, mirror, rotation, [0; 3]);
                assert_eq!(
                    (t.from, t.to),
                    (c.from, std::array::from_fn(|i| c.from[i] + to[i])),
                    "{at}"
                );
                // Each start stays where it was on its block, the block turned as the template's.
                let place = |v: Vec3| {
                    let p = transform_vec(rel(v), mirror, rotation, [0; 3]);
                    std::array::from_fn(|i| p[i] + f64::from(c.from[i]))
                };
                for i in 0..2 {
                    assert!(close(t.starts[i], place(c.starts[i])), "{at} start {i}");
                    let ahead = std::array::from_fn(|k| c.starts[i][k] + c.axes[i][k]);
                    let axis = std::array::from_fn(|k| place(ahead)[k] - place(c.starts[i])[k]);
                    assert!(close(t.axes[i], axis), "{at} axis {i}");
                    assert!(close(t.normals[i], UP), "{at} normal {i}");
                }
                assert!((t.curve().length - c.curve().length).abs() < 1e-9, "{at}");
            }
        }
        assert_eq!(c.clone().transformed(Mirror::None, Rotation::None), c);
    }

    #[test]
    fn a_curve_no_player_could_lay_is_told_from_the_others() {
        let up = [0.0, 1.0, 0.0];
        let quarter = |n: i32| Saved {
            from: [0, 64, 0],
            to: [n, 64, n],
            starts: [[1.0, 64.0, 0.5], [f64::from(n) + 0.5, 64.0, f64::from(n)]],
            axes: [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
            normals: [up; 2],
            girder: false,
            material: STOCK_MATERIAL.to_owned(),
        };
        assert!(quarter(4).can_be_laid() && quarter(90).can_be_laid());
        assert!(quarter(90).secondary().can_be_laid());
        assert!(!quarter(2000).can_be_laid() && !quarter(i32::MAX).can_be_laid());
        let mut away = quarter(8);
        away.starts[1][0] += 2000.0;
        assert!(!away.can_be_laid());
        let mut odd = quarter(4);
        odd.normals[1][0] = f64::NAN;
        assert!(!odd.can_be_laid());
        for (axis, laid) in [
            ([-1.0, 0.0, 0.0], true),
            // The two ends' lines meet a very long way off.
            ([1.0, 0.0, 1.0e-4], false),
            ([f64::NAN, 0.0, 0.0], false),
        ] {
            let mut c = quarter(8);
            c.axes[1] = axis;
            assert_eq!(c.can_be_laid(), laid, "{axis:?}");
        }
    }

    #[test]
    fn a_curve_s_other_end_holds_it_reversed() {
        let s = laid().secondary();
        assert_eq!((s.from, s.to), ([8, 120, 8], [0, 120, 0]));
        assert_eq!(s.starts, [[8.5, 120.0, 8.0], [1.0, 120.0, 0.5]]);
        assert_eq!(s.axes, [[0.0, 0.0, -1.0], [1.0, 0.0, 0.0]]);
        assert_eq!(s.secondary(), laid());
    }

    #[test]
    fn a_printed_track_costs_the_tracks_of_its_curves_and_their_girders() {
        let track = |n| ("create:track".to_owned(), n);
        let girder = |n| ("create:metal_girder".to_owned(), n);
        let segments = laid().curve().segments as u32;
        let cost = segments.div_ceil(2);
        assert!(cost > 1, "{segments} segments");
        // As the port's glue maps them: an unknown material pays with Create's track.
        let item_for = |id: &str| match id {
            "mymod:oak" => "mymod:oak_track".to_owned(),
            _ => "create:track".to_owned(),
        };
        assert_eq!(
            curve_items("create:track", &laid(), item_for),
            vec![track(cost)]
        );
        let girders = Saved {
            girder: true,
            ..laid()
        };
        assert_eq!(
            curve_items("create:track", &girders, item_for),
            vec![track(cost), girder(2 * cost)]
        );
        // Another material's curve costs one of its item; one its item maps to Create's track
        // is the stock track's own.
        let of = |material: &str| Saved {
            material: material.to_owned(),
            ..laid()
        };
        let oak = |n| vec![("mymod:oak_track".to_owned(), n)];
        for (item, material, want) in [
            ("create:track", "mymod:oak", oak(1)),
            ("mymod:oak_track", "mymod:oak", oak(cost)),
            ("create:track", "mymod:missing", vec![track(cost)]),
            ("mymod:oak_track", "mymod:missing", vec![track(1)]),
        ] {
            assert_eq!(curve_items(item, &of(material), item_for), want, "{item}");
        }
    }

    #[test]
    fn a_curve_read_at_another_track_goes_as_far_from_there() {
        assert_eq!(turn().read_at([0, 0, 0]), turn());
        let there = turn().read_at([100, 5, -7]);
        assert_eq!((there.from, there.to), ([100, 5, -7], [108, 5, 1]));
        assert_eq!(there.starts, [[100.5, 5.0, -6.5], [108.5, 5.0, 1.5]]);
        assert_eq!((there.axes, there.normals), (turn().axes, turn().normals));
    }

    #[test]
    fn a_curve_sits_at_both_ends_and_goes_with_either() {
        let mut c = Curves::default();
        c.add(turn());
        assert_eq!(c.at[&[0, 0, 0]].len(), 1);
        assert!(c.at[&[0, 0, 0]][0].primary && !c.at[&[8, 0, 8]][0].primary);
        // The reverse runs the same path the other way.
        let back = &c.at[&[8, 0, 8]][0].curve;
        let fwd = &c.at[&[0, 0, 0]][0].curve;
        let (a, b) = (fwd.position(0.25), back.position(0.75));
        assert!((0..3).all(|k| (a[k] - b[k]).abs() < 1e-6), "{a:?} {b:?}");
        // Saved with the first end's column only, and read back the same.
        assert_eq!(c.column(0, 0), vec![turn()]);
        let (i, f) = turn().numbers();
        assert_eq!(Saved::from_numbers(i, f), turn());
        let sent = encode(&[([0, 0, 0], c.drawn_from([0, 0, 0]))]);
        assert_eq!(decode(&sent), vec![([0, 0, 0], vec![turn()])]);
        // Breaking the far end takes it from both.
        assert_eq!(c.remove_at([8, 0, 8]), vec![[0, 0, 0]]);
        assert!(c.at.is_empty());
        // Its fake track was laid as it was added and is taken up with it, block for block.
        let laid: Vec<[i32; 3]> = c.fake.iter().filter(|f| f.1).map(|f| f.0).collect();
        let gone: Vec<[i32; 3]> = c.fake.iter().filter(|f| !f.1).map(|f| f.0).collect();
        assert!(!laid.is_empty());
        assert_eq!(laid, gone);
    }

    #[test]
    fn a_curve_taken_up_from_its_far_end_goes_from_both_and_keeps_its_primary_shape() {
        let mut c = Curves::default();
        c.add(turn());
        let revision = c.revision;
        assert_eq!(c.remove_curve([8, 0, 8], [1, 0, 0]), None);
        assert_eq!(c.revision, revision);
        c.fake.clear();
        assert_eq!(c.remove_curve([8, 0, 8], [0, 0, 0]), Some(turn()));
        assert!(c.at.is_empty() && c.lazy.is_empty());
        assert!(c.dropped.is_empty());
        assert!(!c.fake.is_empty() && c.fake.iter().all(|f| !f.1));
        assert_eq!(c.revision, revision + 1);
        assert!(c.changed.contains(&[0, 0, 0]) && c.changed.contains(&[8, 0, 8]));
    }

    /// #1305: a track read from its save draws what its data lists, whatever the railway's
    /// older copy put there; the curves it doesn't list go without drops.
    #[test]
    fn a_track_read_from_its_save_draws_only_the_curves_it_lists() {
        let mut c = Curves::default();
        let other = Saved {
            to: [-8, 0, 8],
            starts: [[0.5, 0.0, 0.5], [-7.5, 0.0, 8.5]],
            ..turn()
        };
        c.restore(turn());
        c.restore(other.clone());
        let revision = c.revision;
        c.load([0, 0, 0], vec![other.clone()]);
        assert_eq!(c.column(0, 0), vec![other.clone()]);
        assert!(!c.at.contains_key(&[8, 0, 8]));
        assert!(c.dropped.is_empty());
        assert!(!c.fake.is_empty() && c.fake.iter().all(|f| !f.1));
        assert!(c.revision > revision);
        // Read again as it is, nothing changes.
        let revision = c.revision;
        c.load([0, 0, 0], vec![other]);
        assert_eq!(c.revision, revision);
        // A curve drawn from its far end isn't the track's to forget.
        c.restore(turn().secondary());
        c.load([0, 0, 0], Vec::new());
        assert_eq!(c.drawn_from([8, 0, 8]), vec![turn().secondary()]);
        assert!(c.drawn_from([0, 0, 0]).is_empty());
    }

    /// The tracks by column follow every way a curve comes and goes.
    #[test]
    fn the_tracks_by_column_follow_the_curves() {
        let mut c = Curves::default();
        let by_scan = |c: &Curves, cx: i32, cz: i32| {
            let mut v: Vec<[i32; 3]> = (c.at.keys().copied())
                .filter(|p| column_of(*p) == [cx, cz])
                .collect();
            v.sort_unstable();
            v
        };
        let by_index = |c: &Curves, cx: i32, cz: i32| {
            let mut v: Vec<[i32; 3]> = c.tracks_in(cx, cz).collect();
            v.sort_unstable();
            v
        };
        let far = Saved {
            to: [-8, 0, 8],
            starts: [[0.5, 0.0, 0.5], [-7.5, 0.0, 8.5]],
            ..turn()
        };
        c.add(turn());
        c.restore(far.clone());
        let check = |c: &Curves| {
            for (cx, cz) in [(0, 0), (-1, 0), (0, -1), (-1, -1)] {
                assert_eq!(by_index(c, cx, cz), by_scan(c, cx, cz), "{cx} {cz}");
            }
        };
        check(&c);
        assert_eq!(by_index(&c, -1, 0), vec![[-8, 0, 8]]);
        assert_eq!(c.column(0, 0), vec![far.clone(), turn()]);
        assert_eq!(c.load([0, 0, 0], vec![far.clone()]), vec![[8, 0, 8]]);
        check(&c);
        c.remove_curve([-8, 0, 8], [0, 0, 0]);
        check(&c);
        assert!(c.columns.is_empty());
        c.add(turn());
        c.add(far);
        c.remove_at([0, 0, 0]);
        check(&c);
        assert!(c.columns.is_empty() && c.at.is_empty());
    }

    #[test]
    fn a_curve_laid_again_after_an_unsure_one_went_is_saved() {
        let (a, b) = (turn().from, turn().to);
        let goes: [fn(&mut Curves); 3] = [
            |c| drop(c.remove_curve(turn().to, turn().from)),
            |c| drop(c.remove_at(turn().from)),
            |c| drop(c.remove_at(turn().to)),
        ];
        for go in goes {
            let mut c = Curves::default();
            c.add(turn());
            c.unsure.insert((a, b));
            assert_eq!(c.column(0, 0), vec![]);
            go(&mut c);
            c.add(turn());
            assert_eq!(c.column(0, 0), vec![turn()]);
        }
    }

    #[test]
    fn adding_the_same_curve_again_changes_nothing() {
        let mut c = Curves::default();
        c.add(turn());
        assert!(c.connected([0, 0, 0], [8, 0, 8]) && c.connected([8, 0, 8], [0, 0, 0]));
        assert!(!c.connected([0, 0, 0], [1, 0, 0]));
        let (changed, fake, revision) = (c.changed.len(), c.fake.len(), c.revision);
        c.add(turn());
        assert_eq!(
            (c.changed.len(), c.fake.len(), c.revision),
            (changed, fake, revision)
        );
        assert_eq!(c.at[&[0, 0, 0]].len(), 1);
        // A different curve between the same ends replaces it.
        let mut other = turn();
        other.girder = true;
        c.add(other);
        assert_eq!(c.at[&[0, 0, 0]].len(), 1);
        assert!(c.at[&[0, 0, 0]][0].girder);
        assert_eq!(c.revision, revision + 2);
    }

    #[test]
    fn a_curve_keeps_its_material_at_both_ends_and_on_removal_from_either() {
        let mut c = Curves::default();
        let mut oak = turn();
        oak.material = "mymod:oak".to_owned();
        c.add(oak.clone());
        assert_eq!(c.at[&[0, 0, 0]][0].material, "mymod:oak");
        assert_eq!(c.at[&[8, 0, 8]][0].material, "mymod:oak");
        assert_eq!(c.column(0, 0), vec![oak.clone()]);
        // Same geometry with another material keeps the existing connection, material and all
        // (`equalsSansMaterial`).
        let revision = c.revision;
        c.add(turn());
        assert_eq!(c.revision, revision);
        assert_eq!(c.at[&[0, 0, 0]][0].material, "mymod:oak");
        // Taken up from the far end, its primary copy's material is kept for the drop and refund.
        assert_eq!(c.remove_curve([8, 0, 8], [0, 0, 0]), Some(oak.clone()));
        assert_eq!(c.drawn_from([0, 0, 0]), Vec::<Saved>::new());
        // Removing the block drops the primary material once even when broken at the far end.
        c.add(oak.clone());
        c.remove_at([8, 0, 8]);
        assert_eq!(c.dropped, vec![oak.clone()]);
        // Wire and numbers carry it too.
        let sent = encode(&[([0, 0, 0], vec![oak.clone()])]);
        assert_eq!(decode(&sent), vec![([0, 0, 0], vec![oak])]);
    }

    #[test]
    fn lazy_tick_lays_primary_fake_track_at_rate_100_cadence() {
        let mut c = Curves::default();
        c.add(turn());
        c.fake.clear();
        let mut fired = Vec::new();
        for tick in 1..=202 {
            c.lazy_tick(|_| true);
            if !c.fake.is_empty() {
                fired.push(tick);
                // Only the primary end lays it: one curve's worth, all to lay.
                assert!(c.fake.iter().all(|f| f.1));
                c.fake.clear();
            }
        }
        assert_eq!(fired, [1, 101, 202]);
        // Unloaded, or with its curve gone, a track's state goes.
        c.lazy_tick(|_| false);
        assert!(c.lazy.is_empty());
        c.lazy_tick(|_| true);
        assert_eq!(c.lazy.len(), 1);
        c.remove_at([8, 0, 8]);
        assert!(c.lazy.is_empty());
    }
}
