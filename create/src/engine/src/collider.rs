//! What a moving structure is to the entities around it (`ContraptionCollider.collideEntities`):
//! its blocks' collision boxes joined into few (`Contraption.getSimplifiedEntityColliders`), and
//! where they stand each tick.
//!
//! Every structure is posed the same way, as its actors work and its clients draw it: the centre
//! of its block `[0, 0, 0]` at a point of the world, its blocks turned about that centre by up to
//! three turns (`actors::Turns`).

use crate::actors::{NO_TURNS, Turns, one_turn, turn_all, unturn};
use crate::kinetics::Axis;

/// An axis-aligned box: `[min x, min y, min z, max x, max y, max z]`.
pub type Aabb = [f64; 6];

/// `AABB.intersects`: whether two boxes overlap, touching faces apart.
pub fn overlaps(a: &Aabb, b: &Aabb) -> bool {
    (0..3).all(|i| a[i] < b[i + 3] && a[i + 3] > b[i])
}

/// Whether the box `centre`, `half` along the three unit `axes`, overlaps one of `boxes`: a body
/// in the world as a turned structure's own frame has it. Touching faces are apart.
pub fn meets(boxes: &[Aabb], centre: [f64; 3], half: [f64; 3], axes: [[f64; 3]; 3]) -> bool {
    const OWN: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let mut split: Vec<[f64; 3]> = OWN.into_iter().chain(axes).collect();
    split.extend(OWN.iter().flat_map(|a| axes.map(|b| cross(*a, b))));
    // Edges that run the same way give no axis.
    split.retain(|n| dot(*n, *n) > 1e-9);
    boxes.iter().any(|b| {
        let off = [0, 1, 2].map(|i| centre[i] - (b[i] + b[i + 3]) / 2.0);
        split.iter().all(|&n| {
            let own: f64 = (0..3).map(|i| (b[i + 3] - b[i]) / 2.0 * n[i].abs()).sum();
            let body: f64 = (0..3).map(|i| half[i] * dot(axes[i], n).abs()).sum();
            dot(off, n).abs() < own + body - 1e-9
        })
    })
}

/// Where a structure stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// The centre of its block `[0, 0, 0]` in the world.
    pub centre: [f64; 3],
    pub turns: Turns,
}

impl Pose {
    /// A structure moved without turning, its block `[0, 0, 0]` with its lower corner at `corner`.
    pub fn translated(corner: [f64; 3]) -> Pose {
        Pose {
            centre: corner.map(|v| v + 0.5),
            turns: NO_TURNS,
        }
    }

    /// A structure whose block offsets are from `anchor`, turned `deg` about `axis` through the
    /// anchor's centre (a bearing's).
    pub fn turned(anchor: [i32; 3], axis: Axis, deg: f64) -> Pose {
        Pose {
            centre: anchor.map(|v| f64::from(v) + 0.5),
            turns: one_turn(axis, deg),
        }
    }

    /// `toGlobalVector`: a point of the structure, in its blocks' space, in the world.
    pub fn to_world(&self, local: [f64; 3]) -> [f64; 3] {
        let turned = turn_all(local.map(|v| v - 0.5), &self.turns);
        [0, 1, 2].map(|i| self.centre[i] + turned[i])
    }

    /// Its turns as one unit quaternion `[x, y, z, w]`.
    pub fn rotation(&self) -> [f64; 4] {
        self.turns
            .iter()
            .fold([0.0, 0.0, 0.0, 1.0], |q, &(axis, deg)| {
                multiply(about(axis, deg), q)
            })
    }

    /// Where the boxes of [`simplified`] stand for an entity at `at` carrying them turned by
    /// [`Pose::rotation`]: how far their frame is shifted from the entity, in the frame before it
    /// turns.
    pub fn shift_from(&self, at: [f64; 3]) -> [f64; 3] {
        unturn([0, 1, 2].map(|i| self.centre[i] - at[i]), &self.turns)
    }
}

/// Where something that stood at `before` (a point and a unit quaternion) a tick ago and stands
/// at `now` will be a tick on, going on as it went.
pub fn ahead(before: ([f64; 3], [f64; 4]), now: ([f64; 3], [f64; 4])) -> ([f64; 3], [f64; 4]) {
    let at = [0, 1, 2].map(|i| 2.0 * now.0[i] - before.0[i]);
    let [x, y, z, w] = before.1;
    let step = multiply(now.1, [-x, -y, -z, w]);
    (at, multiply(step, now.1))
}

/// `deg` degrees about `axis`, counterclockwise looking down the positive axis (`turn_vec`'s
/// sense), as a unit quaternion.
fn about(axis: Axis, deg: f64) -> [f64; 4] {
    let (s, c) = (deg.to_radians() * 0.5).sin_cos();
    match axis {
        Axis::X => [s, 0.0, 0.0, c],
        Axis::Y => [0.0, s, 0.0, c],
        Axis::Z => [0.0, 0.0, s, c],
    }
}

/// `a × b`: `b`'s turn, then `a`'s.
fn multiply(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

/// A carrier's frame: where it stands, its unit quaternion `[x, y, z, w]`, and how far its boxes
/// are shifted from the structure's own frame ([`Pose::shift_from`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub at: [f64; 3],
    pub rotation: [f64; 4],
    pub shift: [f64; 3],
}

/// How far below a box's top the feet of a body standing on it may be seen: the carrier and the
/// body it carries are a tick apart at most, one tick of a structure's fastest move.
const SUNK: f64 = 0.5;
/// How far above a box's top they may be: a body that left the surface within a tick or two
/// still counts (`collidingEntities` keeps a body for 3 ticks after its last contact).
const LIFTED: f64 = 0.25;

/// `AbstractContraptionEntity.moveCollidedEntitiesOnDisassembly`: where a body whose box is
/// `body` (world) goes as the structure carried at `frame`, its boxes `boxes` in the carrier's
/// frame, is placed at `placed`: the point under its feet, in the structure, is put where the
/// placed blocks have it, 1/16 above (`transform.apply(localVec)`, `+ 1 / 16f`). Only a body on
/// a box's top is moved (`registerColliding` on a surface collision), and one seen sunk into it
/// stands on its surface first, as the collision that tick resolves it. None for a body not on
/// the structure.
pub fn placed_rider(boxes: &[Aabb], frame: Frame, body: Aabb, placed: &Pose) -> Option<[f64; 3]> {
    let feet = [
        (body[0] + body[3]) / 2.0,
        body[1],
        (body[2] + body[5]) / 2.0,
    ];
    let half = [(body[3] - body[0]) / 2.0, (body[5] - body[2]) / 2.0];
    let inverse = [
        -frame.rotation[0],
        -frame.rotation[1],
        -frame.rotation[2],
        frame.rotation[3],
    ];
    let mut local = rotate(inverse, [0, 1, 2].map(|i| feet[i] - frame.at[i]));
    let top = boxes
        .iter()
        .filter(|b| {
            local[0] > b[0] - half[0]
                && local[0] < b[3] + half[0]
                && local[2] > b[2] - half[1]
                && local[2] < b[5] + half[1]
                && local[1] >= b[4] - SUNK
                && local[1] <= b[4] + LIFTED
        })
        .map(|b| b[4])
        .reduce(f64::max)?;
    local[1] = local[1].max(top);
    let structure = [0, 1, 2].map(|i| local[i] - frame.shift[i] + 0.5);
    Some(on_placed(structure, placed))
}

/// Where the box `b` of a structure, in its carrier's frame shifted by `shift`, is as its blocks are
/// placed.
pub fn placed_box(b: &Aabb, shift: [f64; 3], placed: &Pose) -> Aabb {
    let corner = |n: usize| placed.to_world([0, 1, 2].map(|i| b[n + i] - shift[i] + 0.5));
    let (from, to) = (corner(0), corner(3));
    let [lo, hi] =
        [f64::min, f64::max].map(|f: fn(f64, f64) -> f64| [0, 1, 2].map(|i| f(from[i], to[i])));
    [lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]]
}

/// Where who stands at the point `at` of a structure goes as its blocks are placed.
pub fn on_placed(at: [f64; 3], placed: &Pose) -> [f64; 3] {
    let mut to = placed.to_world(at);
    to[1] += 1.0 / 16.0;
    to
}

/// Out of the `blocks` a body `[half its width, height]` with its feet at `at` would be in the side
/// of, by the shortest ways: a rider goes over their platform's edge, which may stop at a wall. What
/// they could step on is a floor. They stay over the `platform`, their structure's own boxes: the
/// shortest way out of a closed door may be through it. Where they were if there is no way out nearby.
pub fn beside(
    platform: &[Aabb],
    blocks: &[Aabb],
    at: [f64; 3],
    [half, height]: [f64; 2],
) -> [f64; 3] {
    const CLEAR: f64 = 1.0e-4;
    /// How far over it they may be, as in a jump.
    const OVER: f64 = 1.5;
    let on_it = |to: [f64; 3]| {
        platform.iter().any(|b| {
            [0, 2]
                .iter()
                .all(|&i| to[i] + half > b[i] && to[i] - half < b[i + 3])
                && b[4] < to[1] + CLEAR
                && b[4] > to[1] - OVER
        })
    };
    let mut to = at;
    for _ in 0..4 {
        let hit = blocks.iter().find(|b| {
            [0, 2]
                .iter()
                .all(|&i| to[i] + half > b[i] && to[i] - half < b[i + 3])
                && to[1] + height > b[1]
                && to[1] + 0.5 < b[4]
        });
        let Some(b) = hit else {
            return to;
        };
        let ways = [0, 2]
            .into_iter()
            .flat_map(|i| [b[i] - half - CLEAR, b[i + 3] + half + CLEAR].map(|v| (i, v)))
            .filter(|&(i, v)| {
                let mut there = to;
                there[i] = v;
                on_it(there)
            });
        let short = ways.min_by(|a, b| (a.1 - to[a.0]).abs().total_cmp(&(b.1 - to[b.0]).abs()));
        let Some((i, v)) = short.filter(|(i, v)| (v - at[*i]).abs() < 2.0 * half) else {
            return at;
        };
        to[i] = v;
    }
    at
}

/// `v` turned by the unit quaternion `q`.
fn rotate(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    let p = [v[0], v[1], v[2], 0.0];
    let inv = [-q[0], -q[1], -q[2], q[3]];
    let r = multiply(multiply(q, p), inv);
    [r[0], r[1], r[2]]
}

/// `Contraption.getSimplifiedEntityColliders` (`gatherBBsOffThread`: the union of the blocks'
/// collision shapes, `optimize().toAabbs()`): each block's boxes (block-local) moved by its
/// offset, relative to the centre of block `[0, 0, 0]`, then boxes that meet face to face with
/// the same cross-section joined along x, then z, then y. The union stays exactly the same.
pub fn simplified<'a>(blocks: impl IntoIterator<Item = ([i32; 3], &'a [Aabb])>) -> Vec<Aabb> {
    let mut boxes: Vec<Aabb> = blocks
        .into_iter()
        .flat_map(|(o, shape)| {
            let o = o.map(|v| f64::from(v) - 0.5);
            shape.iter().map(move |b| {
                [
                    b[0] + o[0],
                    b[1] + o[1],
                    b[2] + o[2],
                    b[3] + o[0],
                    b[4] + o[1],
                    b[5] + o[2],
                ]
            })
        })
        .filter(|b| b[0] < b[3] && b[1] < b[4] && b[2] < b[5])
        .collect();
    for axis in [0, 2, 1] {
        boxes = join_along(boxes, axis);
    }
    boxes
}

/// Joins the boxes that touch or overlap along `axis` and match on the other two axes.
fn join_along(mut boxes: Vec<Aabb>, axis: usize) -> Vec<Aabb> {
    let across: Vec<usize> = (0..3).filter(|&a| a != axis).collect();
    let key = |b: &Aabb| {
        across
            .iter()
            .flat_map(|&a| [b[a].to_bits(), b[a + 3].to_bits()])
            .collect::<Vec<u64>>()
    };
    boxes.sort_by(|a, b| key(a).cmp(&key(b)).then(a[axis].total_cmp(&b[axis])));
    let mut out: Vec<Aabb> = Vec::with_capacity(boxes.len());
    for b in boxes {
        if let Some(last) = out.last_mut()
            && key(last) == key(&b)
            && b[axis] <= last[axis + 3]
        {
            last[axis + 3] = last[axis + 3].max(b[axis + 3]);
            continue;
        }
        out.push(b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CUBE: [Aabb; 1] = [[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]];
    const SLAB: [Aabb; 1] = [[0.0, 0.0, 0.0, 1.0, 0.5, 1.0]];

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-9)
    }

    #[test]
    fn who_is_put_down_in_the_side_of_a_wall_goes_beside_it() {
        let block = |x: f64, y: f64, z: f64| [x, y, z, x + 1.0, y + 1.0, z + 1.0];
        let body = [0.3, 1.8];
        let floor = block(0.0, 0.0, 0.0);
        let at = [0.9, 1.0625, 0.5];
        assert_eq!(beside(&[floor], &[floor], at, body), at, "on the floor");
        let slab = [1.0, 1.0, 0.0, 2.0, 1.5, 1.0];
        assert_eq!(
            beside(&[floor], &[floor, slab], at, body),
            at,
            "beside a step"
        );
        // The wall may only be at their head.
        for y in [1.0, 2.0] {
            let [x, up, z] = beside(&[floor], &[floor, block(1.0, y, 0.0)], at, body);
            assert!((x - 0.7).abs() < 1.0e-3 && [up, z] == [at[1], at[2]], "{x}");
        }
        let corner = [block(1.0, 1.0, 0.0), block(0.0, 1.0, 1.0)];
        let [x, _, z] = beside(&[floor], &corner, [0.9, 1.0625, 0.8], body);
        assert!(
            (x - 0.7).abs() < 1.0e-3 && (z - 0.7).abs() < 1.0e-3,
            "{x} {z}"
        );
        let walled = [
            block(0.0, 1.0, 0.0),
            block(1.0, 1.0, 0.0),
            block(-1.0, 1.0, 0.0),
        ];
        let walled = [&walled[..], &[block(0.0, 1.0, 1.0), block(0.0, 1.0, -1.0)]].concat();
        let inside = [0.5, 1.0625, 0.5];
        assert_eq!(
            beside(&[floor], &walled, inside, body),
            inside,
            "no way out"
        );
    }

    /// Its thin side is towards the platform: out of it behind is shorter, over nothing or not.
    #[test]
    fn who_is_put_down_in_a_closed_door_stays_on_their_side_of_it() {
        let platform = [0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        let door = [1.0, 1.0, 0.0, 1.1875, 3.0, 1.0];
        let behind = [1.0, 0.0, 0.0, 3.0, 1.0, 1.0];
        for over in [0.05, 0.15, 0.29] {
            for blocks in [&[platform, door][..], &[platform, door, behind]] {
                for up in [1.0625, 2.2] {
                    let at = [1.0 + over, up, 0.5];
                    let [x, y, z] = beside(&[platform], blocks, at, [0.3, 1.8]);
                    assert!(
                        (x - 0.7).abs() < 1.0e-3 && [y, z] == [up, 0.5],
                        "{over}: {x}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_plane_of_cubes_joins_into_one_box() {
        let blocks: Vec<([i32; 3], &[Aabb])> = (0..4)
            .flat_map(|x| (0..3).map(move |z| ([x, 0, z], &CUBE[..])))
            .collect();
        assert_eq!(simplified(blocks), vec![[-0.5, -0.5, -0.5, 3.5, 0.5, 2.5]]);
    }

    #[test]
    fn boxes_of_other_sections_stay_apart() {
        let blocks: Vec<([i32; 3], &[Aabb])> = vec![
            ([0, 0, 0], &CUBE[..]),
            ([1, 0, 0], &SLAB[..]),
            ([2, 0, 0], &SLAB[..]),
            ([0, 2, 0], &CUBE[..]),
        ];
        let mut got = simplified(blocks);
        got.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(
            got,
            vec![
                [-0.5, -0.5, -0.5, 0.5, 0.5, 0.5],
                [-0.5, 1.5, -0.5, 0.5, 2.5, 0.5],
                [0.5, -0.5, -0.5, 2.5, 0.0, 0.5],
            ]
        );
    }

    #[test]
    fn a_block_without_collision_adds_nothing() {
        assert!(simplified([([3, 1, 2], &[][..])]).is_empty());
        assert!(simplified([([0, 0, 0], &[[0.0, 0.0, 0.0, 1.0, 0.0, 1.0]][..])]).is_empty());
    }

    #[test]
    fn the_rotation_turns_as_the_actors_and_clients_turn() {
        let turns = [(Axis::Y, 30.0), (Axis::X, -12.0), (Axis::Y, 75.0)];
        let pose = Pose {
            centre: [10.5, 64.5, -3.5],
            turns,
        };
        let q = pose.rotation();
        assert!((q.iter().map(|v| v * v).sum::<f64>() - 1.0).abs() < 1e-12);
        for v in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.3, -2.0, 5.0]] {
            assert!(close(rotate(q, v), turn_all(v, &turns)));
        }
    }

    #[test]
    fn a_bearing_turns_its_blocks_about_its_centre() {
        let pose = Pose::turned([0, 64, 0], Axis::Y, 90.0);
        // The block east of the bearing has gone north.
        assert!(close(pose.to_world([1.5, 0.5, 0.5]), [0.5, 64.5, -0.5]));
        assert!(close(pose.shift_from(pose.centre), [0.0; 3]));
    }

    #[test]
    fn a_frame_carried_by_another_entity_is_shifted_back_into_its_own_turn() {
        let pose = Pose {
            centre: [0.0, 1.5, 0.0],
            turns: one_turn(Axis::X, 90.0),
        };
        let shift = pose.shift_from([0.0, 1.0, 0.0]);
        let back = rotate(pose.rotation(), shift);
        assert!(close(back, [0.0, 0.5, 0.0]));
    }

    #[test]
    fn a_structure_goes_on_as_it_went() {
        let pose = |deg, y| Pose {
            centre: [0.5, y, 0.5],
            turns: one_turn(Axis::Y, deg),
        };
        let (a, b, c) = (pose(10.0, 64.0), pose(14.8, 64.25), pose(19.6, 64.5));
        let (at, q) = ahead((a.centre, a.rotation()), (b.centre, b.rotation()));
        assert!(close(at, c.centre));
        let expected = c.rotation();
        assert!((0..4).all(|i| (q[i] - expected[i]).abs() < 1e-9));
    }

    #[test]
    fn a_translated_structure_stands_at_its_corner() {
        let pose = Pose::translated([3.0, 70.25, -8.0]);
        assert_eq!(pose.rotation(), [0.0, 0.0, 0.0, 1.0]);
        assert!(close(pose.to_world([0.0; 3]), [3.0, 70.25, -8.0]));
    }

    #[test]
    fn a_rider_on_a_stopped_lift_stands_on_its_placed_blocks() {
        // A plank lifted along y, its carrier lagging an eighth: placed at whole offset 3.
        let pose = Pose::translated([6.0, 151.875, 6.0]);
        let at = pose.centre;
        let frame = Frame {
            at,
            rotation: [0.0, 0.0, 0.0, 1.0],
            shift: pose.shift_from(at),
        };
        let boxes = simplified([([0, 0, 0], &CUBE[..])])
            .into_iter()
            .map(|b| [b[0], b[1], b[2], b[3], b[4], b[5]])
            .collect::<Vec<_>>();
        let placed = Pose::translated([6.0, 153.0, 6.0]);
        let body = |y: f64| [6.2, y, 6.2, 6.8, y + 1.8, 6.8];
        let to = placed_rider(&boxes, frame, body(152.875), &placed).unwrap();
        assert!(close(to, [6.5, 154.0 + 1.0 / 16.0, 6.5]));
        // Seen half a tick behind, sunk into the plank, it still stands on top.
        let to = placed_rider(&boxes, frame, body(152.6), &placed).unwrap();
        assert!(close(to, [6.5, 154.0 + 1.0 / 16.0, 6.5]));
        // Turned round just short of a block (`whole_offset`), the plank is back 15/16 at once: the
        // body stands where the plank was a tick before.
        let before = Frame {
            at: [at[0], at[1] - 15.0 / 16.0, at[2]],
            ..frame
        };
        let left = body(152.875 - 15.0 / 16.0);
        assert_eq!(placed_rider(&boxes, frame, left, &placed), None);
        let to = placed_rider(&boxes, before, left, &placed).unwrap();
        assert!(close(to, [6.5, 154.0 + 1.0 / 16.0, 6.5]));
        // Beside the plank, or well above it, it is left where it is.
        let beside = [7.5, 152.875, 6.2, 8.1, 154.675, 6.8];
        assert_eq!(placed_rider(&boxes, frame, beside, &placed), None);
        assert_eq!(placed_rider(&boxes, frame, body(153.5), &placed), None);
    }

    #[test]
    fn a_body_meets_a_turned_structure_s_boxes_and_not_the_corners_beside_them() {
        // A slab's lower half, the structure turned an eighth about up.
        let slab = [[0.0, 0.0, 0.0, 1.0, 0.5, 1.0]];
        let (s, c) = 45f64.to_radians().sin_cos();
        let axes = [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]];
        let half = [0.3, 0.9, 0.3];
        assert!(meets(&slab, [0.5, 0.6, 0.5], half, axes));
        assert!(!meets(&slab, [0.5, 1.4, 0.5], half, axes), "stands on it");
        // The body's corner reaches 0.42 along the slab's sides, not its box's 0.6 at the corner.
        assert!(meets(&slab, [1.4, 0.6, 0.5], half, axes));
        assert!(!meets(&slab, [1.43, 0.6, 0.5], half, axes));
        assert!(!meets(&slab, [1.25, 0.6, 1.25], half, axes));
        let straight = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        assert!(meets(&slab, [1.25, 0.6, 1.25], half, straight));
        assert!(!meets(&slab, [1.3, 0.6, 0.5], half, straight), "touching");
    }

    #[test]
    fn a_rider_on_a_turned_structure_goes_where_its_block_is_placed() {
        // A bearing's arm a block east, turned 85° and placed turned 90°: the arm goes north.
        let turned = Pose::turned([0, 64, 0], Axis::Y, 85.0);
        let at = turned.centre;
        let q = turned.rotation();
        let frame = Frame {
            at,
            rotation: q,
            shift: turned.shift_from(at),
        };
        let boxes = vec![[0.5, -0.5, -0.5, 1.5, 0.5, 0.5]];
        let feet = turned.to_world([1.5, 1.0, 0.5]);
        let body = [
            feet[0] - 0.3,
            feet[1],
            feet[2] - 0.3,
            feet[0] + 0.3,
            feet[1] + 1.8,
            feet[2] + 0.3,
        ];
        let placed = Pose::turned([0, 64, 0], Axis::Y, 90.0);
        let to = placed_rider(&boxes, frame, body, &placed).unwrap();
        assert!(close(to, [0.5, 65.0 + 1.0 / 16.0, -0.5]));
    }
}
