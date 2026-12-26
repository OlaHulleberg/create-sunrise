//! Create's super glue (`SuperGlueEntity`, `SuperGlueSelectionHelper`, `SuperGlueSelectionPacket`)
//! as plain data: a glue area is a box of whole blocks; two blocks are glued along a face when
//! one area holds both, and a contraption's structure search then takes the other block too.
//! Also the sticker (`StickerBlock`): extended, it holds on to the block it faces.

use crate::kinetics::Dir;
use crate::pos::saturating_add as add;
use std::collections::{HashSet, VecDeque};

/// A glue area (`SuperGlueEntity`'s bounding box): the blocks `min..=max` on every axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Glue {
    pub min: [i32; 3],
    pub max: [i32; 3],
}

impl Glue {
    /// `SuperGlueEntity.span`: the box from one block to another, both included.
    pub fn span(a: [i32; 3], b: [i32; 3]) -> Glue {
        Glue {
            min: [0, 1, 2].map(|i| a[i].min(b[i])),
            max: [0, 1, 2].map(|i| a[i].max(b[i])),
        }
    }

    /// `contains`: the block's centre is inside the box.
    pub fn contains(&self, p: [i32; 3]) -> bool {
        (0..3).all(|i| self.min[i] <= p[i] && p[i] <= self.max[i])
    }

    /// Whether the area reaches within `reach` of the point in every axis (an inflated bounding
    /// box scan, `SuperGlueSelectionHandler.tick`'s `inflate(32, 16, 32)`).
    pub fn near(&self, at: [f64; 3], reach: [f64; 3]) -> bool {
        (0..3).all(|i| {
            f64::from(self.max[i]) + 1.0 >= at[i] - reach[i]
                && f64::from(self.min[i]) <= at[i] + reach[i]
        })
    }

    /// `AABB.getSize()` (the mean edge) above 1.01: more than one block.
    pub fn more_than_one(&self) -> bool {
        let edges: i64 = (0..3)
            .map(|i| i64::from(self.max[i]) - i64::from(self.min[i]) + 1)
            .sum();
        edges as f64 / 3.0 > 1.01
    }

    /// `SuperGlueEntity.collectCropped`: the part of the area inside the blocks `min..=max`,
    /// none when it has no volume there or is a single block.
    pub fn cropped(&self, min: [i32; 3], max: [i32; 3]) -> Option<Glue> {
        let part = Glue {
            min: [0, 1, 2].map(|i| self.min[i].max(min[i])),
            max: [0, 1, 2].map(|i| self.max[i].min(max[i])),
        };
        ((0..3).all(|i| part.min[i] <= part.max[i]) && part.more_than_one()).then_some(part)
    }

    /// The column whose chunk holds the entity (`resetPositionToBB`: the box's centre in x and
    /// z, its floor in y), which saves and loads it.
    pub fn column(&self) -> (i32, i32) {
        let centre = |i: usize| (f64::from(self.min[i]) + f64::from(self.max[i]) + 1.0) / 2.0;
        (
            (centre(0).floor() as i32) >> 4,
            (centre(2).floor() as i32) >> 4,
        )
    }

    /// The box moved by whole blocks.
    pub fn moved(&self, by: [i32; 3]) -> Glue {
        Glue {
            min: add(self.min, by),
            max: add(self.max, by),
        }
    }
}

/// `SuperGlueEntity.isGlued`: an area holds both the block and its neighbour toward `d`.
pub fn is_glued(areas: &[Glue], pos: [i32; 3], d: Dir) -> bool {
    let next = add(pos, d.offset());
    areas.iter().any(|g| g.contains(pos) && g.contains(next))
}

/// The faces of `pos` some area glues (`Dir::bit` each), for the structure search.
pub fn glued_faces(areas: &[Glue], pos: [i32; 3]) -> u8 {
    let mut faces = 0;
    for g in areas.iter().filter(|g| g.contains(pos)) {
        for d in Dir::ALL {
            if g.contains(add(pos, d.offset())) {
                faces |= d.bit();
            }
        }
    }
    faces
}

/// Why glue could not be put down (`SuperGlueSelectionPacket.handle` returns early).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// `to.closerThan(from, 25)` fails.
    TooFar,
    /// `searchGlueGroup` found nothing that holds together, or not the second corner.
    NotConnected,
}

/// What the glue selection reads of a block; the default is what air says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sides {
    /// `BlockMovementChecks.isMovementNecessary`.
    pub necessary: bool,
    /// The faces glue holds on to (`contraption::glueable_faces`), a `Dir::bit` each.
    pub glueable: u8,
    /// The faces sticky by themselves (`SuperGlueEntity.isSideSticky`), a `Dir::bit` each.
    pub sticky: u8,
}

/// `SuperGlueSelectionHelper.searchGlueGroup`: the blocks glue spanning `from` to `to` holds
/// together, spreading past the box only over faces that are sticky already. With `other`
/// (`includeOther`, the outline a client shows) also over what those areas glue.
pub fn search_group(
    from: [i32; 3],
    to: [i32; 3],
    other: Option<&[Glue]>,
    sides: impl Fn([i32; 3]) -> Sides,
) -> Option<HashSet<[i32; 3]>> {
    let area = Glue::span(from, to);
    let mut frontier = VecDeque::from([from]);
    let mut visited = HashSet::from([from]);
    let mut attached = HashSet::new();
    while let Some(current) = frontier.pop_front() {
        attached.insert(current);
        let here = sides(current);
        let glued = other.map_or(0, |areas| glued_faces(areas, current));
        for d in Dir::ALL {
            let next = add(current, d.offset());
            if here.glueable & d.bit() == 0 || visited.contains(&next) {
                continue;
            }
            let there = sides(next);
            let held = other.is_some() && (glued | here.sticky) & d.bit() != 0
                || there.sticky & d.opposite().bit() != 0;
            if !held && !area.contains(next)
                || !there.necessary
                || there.glueable & d.opposite().bit() == 0
            {
                continue;
            }
            visited.insert(next);
            frontier.push_back(next);
        }
    }
    if attached.len() < 2 && attached.contains(&to) {
        return None;
    }
    Some(attached)
}

/// `Vec3i.closerThan`.
pub fn closer_than(a: [i32; 3], b: [i32; 3], blocks: i64) -> bool {
    let d2: i64 = (0..3)
        .map(|i| (i64::from(b[i]) - i64::from(a[i])).pow(2))
        .sum();
    d2 < blocks * blocks
}

/// `SuperGlueSelectionPacket.handle` (the player's reach and the item's charges aside): the area
/// from `from` to `to`, if they are under 25 blocks apart and the group holds the second corner.
pub fn place(
    from: [i32; 3],
    to: [i32; 3],
    sides: impl Fn([i32; 3]) -> Sides,
) -> Result<Glue, Refused> {
    if !closer_than(from, to, 25) {
        return Err(Refused::TooFar);
    }
    match search_group(from, to, None, sides) {
        Some(group) if group.contains(&to) => Ok(Glue::span(from, to)),
        _ => Err(Refused::NotConnected),
    }
}

/// What glue in the off hand does with a block put down (`glueInOffHandAppliesOnBlockPlace`,
/// which refuses a block that doesn't stand on the face looked at, as one put into grass or onto a
/// slab may not. Refused, a block is still gone from the client's count, so here it isn't glued).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OffHand {
    /// The player looks at nothing, or at a face the block doesn't stand on.
    Nothing,
    /// It is glued to this face of this block.
    Join([i32; 3], Dir),
}

/// [`OffHand`] for the block put down at `pos` by a player looking from `eye` to `end`. `outline`
/// gives the blocks' outline boxes; the one at `pos` counts as air.
pub fn off_hand(
    eye: [f64; 3],
    end: [f64; 3],
    pos: [i32; 3],
    mut outline: impl FnMut([i32; 3]) -> Vec<[f64; 6]>,
) -> OffHand {
    let hit =
        crate::worldshaper::clip(eye, end, |p| if p == pos { Vec::new() } else { outline(p) });
    match hit {
        Some((on, face, _)) if add(on, face.offset()) == pos => OffHand::Join(on, face),
        _ => OffHand::Nothing,
    }
}

/// The area a player looking from `eye` to `end` picks out (`SuperGlueSelectionHandler.tick`'s
/// `selected`): the nearest one entered, and where. One the eye is in isn't.
pub fn looked_at(areas: &[Glue], eye: [f64; 3], end: [f64; 3]) -> Option<(usize, [f64; 3])> {
    let d: [f64; 3] = std::array::from_fn(|i| end[i] - eye[i]);
    areas
        .iter()
        .enumerate()
        .filter_map(|(n, g)| {
            let lo = g.min.map(f64::from);
            let hi = g.max.map(|v| f64::from(v) + 1.0);
            let inside = (0..3).all(|i| lo[i] < eye[i] && eye[i] < hi[i]);
            let (t, _) = crate::worldshaper::ray_box(eye, d, lo, hi).filter(|_| !inside)?;
            Some((n, t))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(n, t)| (n, std::array::from_fn(|i| eye[i] + d[i] * t)))
}

/// `SuperGlueItem.spawnParticles` for a whole face: where each of the 40 slime balls starts on
/// the face `d` of `pos`, and its motion. `random` gives numbers in 0..1.
pub fn face_particles(
    pos: [i32; 3],
    d: Dir,
    mut random: impl FnMut() -> f32,
) -> Vec<([f64; 3], [f64; 3])> {
    let axis = d.axis() as usize;
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let normal = d.offset().map(f64::from);
    (0..40)
        .map(|_| {
            let (sin, cos) = (f64::from(random()) * std::f64::consts::TAU).sin_cos();
            let mut offset = [0.0; 3];
            offset[u] = cos - sin;
            offset[v] = cos + sin;
            let motion = offset.map(|o| o / std::f64::consts::SQRT_2 / 16.0);
            let at = std::array::from_fn(|i| {
                f64::from(pos[i]) + 0.5 + normal[i] / 2.0 + offset[i].clamp(-0.5, 0.5)
            });
            (at, motion)
        })
        .collect()
}

/// `SuperGlueEntity.spawnParticles`: a slime particle every half block along the area's edges.
pub fn edge_particles(g: &Glue) -> Vec<[f64; 3]> {
    let size = |i: usize| g.max[i] - g.min[i] + 1;
    let mut out = Vec::new();
    for axis in 0..3 {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        for half in 0..=size(axis) * 2 {
            for (a, b) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                let mut at = g.min.map(f64::from);
                at[axis] += f64::from(half) / 2.0;
                at[u] += f64::from(size(u) * a);
                at[v] += f64::from(size(v) * b);
                out.push(at);
            }
        }
    }
    out
}

/// What a contraption takes of the glue (`glueToRemove`, `removeBlocksFromWorld`): the areas
/// that glued one of its blocks to a neighbour the search could take (`skip` names the
/// anchoring blocks), and each shrunk to the blocks it holds of the contraption, kept when it
/// still holds more than one (offsets as `blocks`). The others stay in the world.
pub fn carried(
    areas: &[Glue],
    blocks: &[[i32; 3]],
    skip: impl Fn([i32; 3]) -> bool,
) -> (Vec<usize>, Vec<Glue>) {
    let mut used = Vec::new();
    let mut shrunk = Vec::new();
    for (i, g) in areas.iter().enumerate() {
        let glues = blocks.iter().any(|&p| {
            g.contains(p)
                && Dir::ALL.into_iter().any(|d| {
                    let n = add(p, d.offset());
                    !skip(n) && g.contains(n)
                })
        });
        if !glues {
            continue;
        }
        used.push(i);
        let mut bounds: Option<Glue> = None;
        for &p in blocks.iter().filter(|&&p| g.contains(p)) {
            bounds = Some(match bounds {
                None => Glue { min: p, max: p },
                Some(b) => Glue {
                    min: [0, 1, 2].map(|a| b.min[a].min(p[a])),
                    max: [0, 1, 2].map(|a| b.max[a].max(p[a])),
                },
            });
        }
        if let Some(b) = bounds.filter(Glue::more_than_one) {
            shrunk.push(b);
        }
    }
    (used, shrunk)
}

/// `StickerBlock.neighborChanged`: a change of power flips `powered`; turned on, it also flips
/// `extended`. The new (powered, extended), or None when nothing changes.
pub fn sticker_neighbor(powered: bool, extended: bool, signal: bool) -> Option<(bool, bool)> {
    if powered == signal {
        return None;
    }
    Some((signal, if signal { !extended } else { extended }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glue_holds_faces_inside_its_area() {
        let g = Glue::span([2, 0, 0], [0, 1, 0]);
        assert_eq!((g.min, g.max), ([0, 0, 0], [2, 1, 0]));
        assert!(g.contains([1, 1, 0]) && !g.contains([3, 0, 0]));
        assert!(is_glued(&[g], [0, 0, 0], Dir::East));
        assert!(!is_glued(&[g], [2, 0, 0], Dir::East));
        assert_eq!(
            glued_faces(&[g], [0, 0, 0]),
            Dir::East.bit() | Dir::Up.bit()
        );
        assert!(!Glue::span([0, 0, 0], [0, 0, 0]).more_than_one());
        assert!(Glue::span([0, 0, 0], [1, 0, 0]).more_than_one());
        assert_eq!(Glue::span([-3, 0, 0], [-1, 0, 0]).column(), (-1, 0));
    }

    #[test]
    fn glue_is_near_a_point_by_the_inflated_scan() {
        let g = Glue::span([10, 0, 0], [11, 0, 0]);
        let scan = [32.0, 16.0, 32.0];
        assert!(g.near([-21.0, 0.0, 0.0], scan));
        assert!(!g.near([-22.5, 0.0, 0.0], scan));
        assert!(!g.near([0.0, 17.5, 0.0], scan));
        assert!(g.near([0.0, 1000.0, 0.0], [32.0, f64::INFINITY, 32.0]));
    }

    #[test]
    fn glue_is_cropped_to_the_area_and_dropped_when_one_block_or_outside() {
        let g = Glue::span([-2, 0, 0], [3, 1, 0]);
        assert_eq!(
            g.cropped([0, 0, 0], [5, 5, 5]),
            Some(Glue::span([0, 0, 0], [3, 1, 0]))
        );
        assert_eq!(g.cropped([3, 1, 0], [9, 9, 9]), None);
        assert_eq!(g.cropped([4, 0, 0], [9, 9, 9]), None);
        assert_eq!(g.cropped([0, 2, 0], [9, 9, 9]), None);
        assert_eq!(g.cropped([-9, -9, -9], [9, 9, 9]), Some(g));
    }

    /// Stone at the cells `at` says, glueable on every side.
    fn stone(at: impl Fn([i32; 3]) -> bool) -> impl Fn([i32; 3]) -> Sides {
        move |p| Sides {
            necessary: at(p),
            glueable: if at(p) { 0x3f } else { 0 },
            sticky: 0,
        }
    }

    #[test]
    fn the_glue_group_needs_both_corners_held_together() {
        // Stone at x 0..=2 except a gap at 1: from 0 to 2 the group is just the first block.
        let gap = stone(|p| p[1] == 0 && p[2] == 0 && (p[0] == 0 || p[0] == 2));
        assert_eq!(place([0, 0, 0], [2, 0, 0], gap), Err(Refused::NotConnected));
        let row = stone(|p| p[1] == 0 && p[2] == 0 && (0..=2).contains(&p[0]));
        assert_eq!(
            place([0, 0, 0], [2, 0, 0], &row),
            Ok(Glue::span([0, 0, 0], [2, 0, 0]))
        );
        assert_eq!(place([0, 0, 0], [30, 0, 0], &row), Err(Refused::TooFar));
        // A slime block beside the box joins the group by its sticky side.
        let slime = |p: [i32; 3]| {
            if p == [0, 1, 0] {
                Sides {
                    necessary: true,
                    glueable: 0x3f,
                    sticky: 0x3f,
                }
            } else {
                row(p)
            }
        };
        let group = search_group([0, 0, 0], [2, 0, 0], None, slime).unwrap();
        assert!(group.contains(&[0, 1, 0]) && group.len() == 4);
    }

    #[test]
    fn glue_does_not_reach_over_a_face_it_does_not_hold() {
        // The middle block of three holds on to nothing toward the east, as a drill's head.
        let sides = |p: [i32; 3]| {
            let mut s = stone(|p| p[1] == 0 && p[2] == 0 && (0..=2).contains(&p[0]))(p);
            if p == [1, 0, 0] {
                s.glueable &= !Dir::East.bit();
            }
            s
        };
        assert_eq!(
            place([0, 0, 0], [2, 0, 0], sides),
            Err(Refused::NotConnected)
        );
        // From the other end it is the face reached that is asked.
        assert_eq!(
            place([2, 0, 0], [0, 0, 0], sides),
            Err(Refused::NotConnected)
        );
        assert!(place([0, 0, 0], [1, 0, 0], sides).is_ok());
    }

    #[test]
    fn a_client_shows_what_other_glue_holds_too() {
        let row = stone(|p| p[1] == 0 && p[2] == 0 && (0..=4).contains(&p[0]));
        let other = [Glue::span([1, 0, 0], [3, 0, 0])];
        let to = |other: Option<&[Glue]>| {
            let mut cells: Vec<_> = search_group([0, 0, 0], [1, 0, 0], other, &row)
                .unwrap()
                .into_iter()
                .collect();
            cells.sort_unstable();
            cells
        };
        assert_eq!(to(None), [[0, 0, 0], [1, 0, 0]]);
        assert_eq!(
            to(Some(&other)),
            [[0, 0, 0], [1, 0, 0], [2, 0, 0], [3, 0, 0]]
        );
    }

    #[test]
    fn off_hand_glue_holds_the_face_looked_at_alone() {
        let full = vec![[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]];
        let floor = |p: [i32; 3]| {
            if p[1] == 0 || p == [0, 1, 0] {
                full.clone()
            } else {
                Vec::new()
            }
        };
        let eye = [0.5, 3.0, 0.5];
        // Down at the block at 0 1 0: the new one stands on it.
        assert_eq!(
            off_hand(eye, [0.5, -2.0, 0.5], [0, 2, 0], floor),
            OffHand::Join([0, 1, 0], Dir::Up)
        );
        // The block written already is looked through.
        assert_eq!(
            off_hand(eye, [0.5, -2.0, 0.5], [0, 1, 0], floor),
            OffHand::Join([0, 0, 0], Dir::Up)
        );
        // One that went somewhere else, and one put down while looking at the sky.
        assert_eq!(
            off_hand(eye, [0.5, -2.0, 0.5], [1, 1, 0], floor),
            OffHand::Nothing
        );
        assert_eq!(
            off_hand(eye, [0.5, 9.0, 0.5], [0, 2, 0], floor),
            OffHand::Nothing
        );
    }

    #[test]
    fn the_nearest_area_on_the_ray_is_picked() {
        let areas = [
            Glue::span([5, 0, 0], [6, 0, 0]),
            Glue::span([2, 0, 0], [3, 0, 0]),
            Glue::span([-1, 0, 0], [0, 0, 0]),
        ];
        let eye = [0.5; 3];
        assert_eq!(
            looked_at(&areas, eye, [5.5, 0.5, 0.5]),
            Some((1, [2.0, 0.5, 0.5]))
        );
        assert_eq!(looked_at(&areas, eye, [1.5, 0.5, 0.5]), None);
        assert_eq!(looked_at(&areas, eye, [0.5, 0.5, 5.5]), None);
    }

    #[test]
    fn slime_flies_from_the_face_and_the_edges() {
        let mut n = 0;
        let balls = face_particles([1, 2, 3], Dir::Up, || {
            n += 1;
            (n % 40) as f32 / 40.0
        });
        assert_eq!(balls.len(), 40);
        for (at, motion) in balls {
            assert_eq!((at[1], motion[1]), (3.0, 0.0));
            assert!((1.0..=2.0).contains(&at[0]) && (3.0..=4.0).contains(&at[2]));
            let speed = (motion[0].powi(2) + motion[2].powi(2)).sqrt();
            assert!((speed - 1.0 / 16.0).abs() < 1e-9);
        }
        // Two blocks by one by one: 5, 3 and 3 points on each of four edges.
        let edges = edge_particles(&Glue::span([0, 0, 0], [1, 0, 0]));
        assert_eq!(edges.len(), 4 * (5 + 3 + 3));
        assert!(edges.contains(&[1.5, 1.0, 1.0]) && edges.contains(&[2.0, 0.5, 0.0]));
    }

    #[test]
    fn a_contraption_takes_the_glue_it_used_shrunk_to_its_blocks() {
        let areas = [
            Glue::span([0, 0, 0], [5, 0, 0]),
            Glue::span([10, 0, 0], [11, 0, 0]),
        ];
        let (used, shrunk) = carried(&areas, &[[0, 0, 0], [1, 0, 0]], |_| false);
        assert_eq!(used, vec![0]);
        assert_eq!(shrunk, vec![Glue::span([0, 0, 0], [1, 0, 0])]);
        // One block of it only: used, but nothing left to carry.
        let (used, shrunk) = carried(&areas, &[[5, 0, 0]], |_| false);
        assert_eq!((used, shrunk), (vec![0], vec![]));
    }

    #[test]
    fn a_sticker_extends_on_each_rising_signal() {
        assert_eq!(sticker_neighbor(false, false, true), Some((true, true)));
        assert_eq!(sticker_neighbor(true, true, false), Some((false, true)));
        assert_eq!(sticker_neighbor(false, true, true), Some((true, false)));
        assert_eq!(sticker_neighbor(true, true, true), None);
    }
}
