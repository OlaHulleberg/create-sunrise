//! The curved track joined to track blocks (`TrackBlockEntity.connections`, `BezierConnection`
//! as `TrackPlacement.placeTracks` adds it): each curve is kept at both of its track blocks, the
//! first one's copy primary (it draws the curve), the other's the same curve reversed.

use crate::bezier::{Curve, Vec3};
use crate::block_entity::SmartBlockEntity;
use std::collections::HashMap;

/// One end's view of a curve: the track block at its other end and the curve from here.
#[derive(Clone, Debug, PartialEq)]
pub struct Connection {
    pub to: [i32; 3],
    pub curve: Curve,
    /// `isPrimary`: the copy that draws it.
    pub primary: bool,
    /// `hasGirder`: laid with metal girders under it.
    pub girder: bool,
}

/// What a curve is made of, as saved and sent: its ends' blocks, starts, axes and normals.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Saved {
    pub from: [i32; 3],
    pub to: [i32; 3],
    pub starts: [Vec3; 2],
    pub axes: [Vec3; 2],
    pub normals: [Vec3; 2],
    /// `hasGirder`.
    pub girder: bool,
}

impl Saved {
    pub fn curve(&self) -> Curve {
        Curve::new(self.starts, self.axes, self.normals)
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
        }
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
    /// Each loaded track block holding a primary curve's `SmartBlockEntity` lazy tick (rate 100,
    /// `TrackBlockEntity`'s `setLazyTickRate`), for `lazyTick`'s fake track.
    pub lazy: HashMap<[i32; 3], SmartBlockEntity>,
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
    /// (`BezierConnection.equalsSansMaterial`).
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
            });
            if placing {
                self.changed.push(here);
            }
            self.revision += 1;
        }
    }

    /// `TrackBlockEntity.getConnections().containsKey`: whether the track at `from` holds a
    /// curve to the track at `to`.
    pub fn connected(&self, from: [i32; 3], to: [i32; 3]) -> bool {
        self.at
            .get(&from)
            .is_some_and(|l| l.iter().any(|c| c.to == to))
    }

    /// The track at `pos` is gone (`TrackBlockEntity.removeInboundConnections`): its curves
    /// and their other ends' copies go too; the other ends, for the caller to update.
    pub fn remove_at(&mut self, pos: [i32; 3]) -> Vec<[i32; 3]> {
        let Some(list) = self.at.remove(&pos) else {
            return Vec::new();
        };
        let others: Vec<[i32; 3]> = list.iter().map(|c| c.to).collect();
        // Each curve's fake track goes with it (drawn from its primary copy either end).
        for c in &list {
            let primary = if c.primary {
                Some((pos, c.to, c.curve.clone(), c.girder))
            } else {
                self.at
                    .get(&c.to)
                    .and_then(|l| l.iter().find(|o| o.to == pos && o.primary))
                    .map(|o| (c.to, pos, o.curve.clone(), o.girder))
            };
            if let Some((from, to, curve, girder)) = primary {
                self.fake
                    .extend(fake_track_along(&curve).into_iter().map(|p| (p, false)));
                self.dropped.push(Saved {
                    from,
                    to,
                    starts: curve.starts,
                    axes: curve.axes,
                    normals: curve.normals,
                    girder,
                });
            }
        }
        for o in &others {
            if let Some(l) = self.at.get_mut(o) {
                l.retain(|c| c.to != pos);
                if l.is_empty() {
                    self.at.remove(o);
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

    /// `CurvedTrackDestroyPacket`: `removeConnection` at the track at `from` and at the one at
    /// `to`, its fake track taken up with it. The curve as drawn from its primary end, for the
    /// caller's drops; None (and nothing changed) if `from` holds no curve to `to`.
    pub fn remove_curve(&mut self, from: [i32; 3], to: [i32; 3]) -> Option<Saved> {
        let list = self.at.get(&from)?;
        let i = list.iter().position(|c| c.to == to)?;
        let c = &list[i];
        let primary = if c.primary {
            Some((from, to, c.curve.clone(), c.girder))
        } else {
            self.at
                .get(&to)
                .and_then(|l| l.iter().find(|o| o.to == from && o.primary))
                .map(|o| (to, from, o.curve.clone(), o.girder))
        }?;
        let (pfrom, pto, curve, girder) = primary;
        self.fake
            .extend(fake_track_along(&curve).into_iter().map(|p| (p, false)));
        for (here, there) in [(from, to), (to, from)] {
            if let Some(l) = self.at.get_mut(&here) {
                l.retain(|c| c.to != there);
                if l.is_empty() {
                    self.at.remove(&here);
                }
            }
            self.changed.push(here);
        }
        self.revision += 1;
        self.lazy
            .retain(|p, _| self.at.get(p).is_some_and(|l| l.iter().any(|c| c.primary)));
        Some(Saved {
            from: pfrom,
            to: pto,
            starts: curve.starts,
            axes: curve.axes,
            normals: curve.normals,
            girder,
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
            .at
            .iter()
            .filter(|(p, _)| (p[0] >> 4, p[2] >> 4) == (cx, cz))
            .flat_map(|(p, list)| {
                list.iter().filter(|c| c.primary).map(move |c| Saved {
                    from: *p,
                    to: c.to,
                    starts: c.curve.starts,
                    axes: c.curve.axes,
                    normals: c.curve.normals,
                    girder: c.girder,
                })
            })
            .collect();
        out.sort_by_key(|s| (s.from, s.to));
        out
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
                })
                .collect()
        })
    }
}

/// The mod message channel for curves, server to client.
pub const CHANNEL: &str = "create:track_curves";

/// A block's primary curves as clients get them: the block, then each curve's numbers; a block
/// with none clears what it drew.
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
            if data.len() < 24 + 144 + 1 {
                return out;
            }
            let i: [i32; 6] = std::array::from_fn(|k| int(data, 4 * k));
            let f: [f64; 18] = std::array::from_fn(|k| {
                let b = &data[24 + 8 * k..32 + 8 * k];
                f64::from_le_bytes(b.try_into().unwrap_or([0; 8]))
            });
            let mut s = Saved::from_numbers(i, f);
            s.girder = data[24 + 144] != 0;
            curves.push(s);
            data = &data[24 + 144 + 1..];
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
