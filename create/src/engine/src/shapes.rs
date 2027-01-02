//! Create's block shapes as colliders (`Level.clip` with `ClipContext.Block.COLLIDER`): the
//! boxes a ray flies through, ported from `AllShapes` and the blocks' own `getShape` (a belt's
//! collision shape for an empty `CollisionContext` is its shape too; a track has its own,
//! [`track_collision`]). Boxes are in block units; they may reach past the block
//! they belong to, as Create's shapes do.
//!
//! The game reads the same boxes from its own level (`Level.getBlockCollisions`, the host's
//! `collision_boxes`); this model is for the worlds the engine runs without one, the fuzz
//! driver's, and covers the blocks its scenarios place around an ejector. States it does not
//! model fall back to a whole block at the caller.

use crate::Block;
use crate::kinetics::{Axis, Dir};
use crate::parts::StateInfo;
use crate::track::TrackShape;

/// A box in block units.
type Aabb = [f64; 6];

const fn px(x0: f64, y0: f64, z0: f64, x1: f64, y1: f64, z1: f64) -> Aabb {
    [
        x0 / 16.0,
        y0 / 16.0,
        z0 / 16.0,
        x1 / 16.0,
        y1 / 16.0,
        z1 / 16.0,
    ]
}

/// `VecHelper.rotate(vec, deg, Axis.Y)` about the block's centre, by quarter turns
/// clockwise seen from above (one turn takes +z, south, to +x, east). Ranges stay sorted.
fn turned_y(b: Aabb, quarter: u8) -> Aabb {
    match quarter % 4 {
        0 => b,
        // (x, z) → (z, −x).
        1 => [b[2], b[1], 1.0 - b[3], b[5], b[4], 1.0 - b[0]],
        // (x, z) → (−x, −z).
        2 => [1.0 - b[3], b[1], 1.0 - b[5], 1.0 - b[0], b[4], 1.0 - b[2]],
        // (x, z) → (−z, x).
        _ => [1.0 - b[5], b[1], b[0], 1.0 - b[2], b[4], b[3]],
    }
}

/// `VecHelper.rotate(vec, ±90, Axis.X)` about the block's centre, as `DefaultRotationValues`
/// turns a shape from up to south (+z) or north. Ranges stay sorted.
fn turned_x(b: Aabb, up_to_south: bool) -> Aabb {
    if up_to_south {
        // (y, z) → (−z, y).
        [b[0], 1.0 - b[5], b[1], b[3], 1.0 - b[2], b[4]]
    } else {
        // (y, z) → (z, −y).
        [b[0], b[2], 1.0 - b[4], b[3], b[5], 1.0 - b[1]]
    }
}

fn min_max(b: &mut Aabb) {
    for a in 0..3 {
        if b[a] > b[a + 3] {
            (b[a], b[a + 3]) = (b[a + 3], b[a]);
        }
    }
}

/// The collider boxes of a Create block state, or None when this does not know them (the
/// caller falls back to what its own world knows about the block).
pub fn colliders(block: Block, info: &StateInfo) -> Option<Vec<Aabb>> {
    match block {
        // `DepotBlock.getShape` and `EjectorBlock.getShape`: `AllShapes.CASING_13PX` up.
        Block::Depot | Block::WeightedEjector => Some(vec![px(0.0, 0.0, 0.0, 16.0, 13.0, 16.0)]),
        // `ShaftBlock.getShape`: `AllShapes.SIX_VOXEL_POLE` on its axis.
        Block::Shaft => Some(vec![match info.axis? {
            Axis::X => px(0.0, 5.0, 5.0, 16.0, 11.0, 11.0),
            Axis::Y => px(5.0, 0.0, 5.0, 11.0, 16.0, 11.0),
            Axis::Z => px(5.0, 5.0, 0.0, 11.0, 11.0, 16.0),
        }]),
        // `CogWheelBlock.getShape`: `AllShapes.SMALL_GEAR` / `LARGE_GEAR` — the gear plate
        // (`SMALL_GEAR_SHAPE` cuboid(2, 6, 2, 14, 10, 14), `LARGE_GEAR_SHAPE` cuboid(0, 6, 0,
        // 16, 10, 16)) added to `SIX_VOXEL_POLE` on the axis (`VoxelShaper.forAxis`).
        Block::Cogwheel | Block::LargeCogwheel => {
            let axis = info.axis?;
            let (x0, x1) = if block == Block::LargeCogwheel {
                (0.0, 16.0)
            } else {
                (2.0, 14.0)
            };
            // On the y axis: the plate across x/z, the pole up the middle.
            let plate = px(x0, 6.0, x0, x1, 10.0, x1);
            let pole = px(5.0, 0.0, 5.0, 11.0, 16.0, 11.0);
            let turn = |mut b: Aabb| {
                b = match axis {
                    Axis::Y => b,
                    // Up to south (DefaultRotationValues), then south to east for the x axis.
                    Axis::Z => turned_x(b, true),
                    Axis::X => turned_y(turned_x(b, true), 1),
                };
                min_max(&mut b);
                b
            };
            Some(vec![turn(pole), turn(plate)])
        }
        // `CreativeMotorBlock.getShape`: `AllShapes.MOTOR_BLOCK` on its facing.
        Block::CreativeMotor => {
            let facing = info.facing?;
            let b = px(3.0, 0.0, 3.0, 13.0, 14.0, 13.0);
            let mut b = match facing {
                Dir::Up => b,
                Dir::Down => turned_x(turned_x(b, true), true),
                // forDirectional turns up to south (+90 about x), then about y.
                d => turned_y(turned_x(b, true), quarter_to(d)),
            };
            min_max(&mut b);
            Some(vec![b])
        }
        // `HandCrankBlock.getShape`: `AllShapes.CRANK` on its facing.
        Block::HandCrank => {
            let facing = info.facing?;
            let b = [
                px(5.0, 0.0, 5.0, 11.0, 6.0, 11.0),
                px(1.0, 3.0, 1.0, 15.0, 8.0, 15.0),
            ];
            let b: Vec<Aabb> = b
                .into_iter()
                .map(|mut b| {
                    b = match facing {
                        Dir::Up => b,
                        Dir::Down => turned_x(turned_x(b, true), true),
                        d => turned_y(turned_x(b, true), quarter_to(d)),
                    };
                    min_max(&mut b);
                    b
                })
                .collect();
            Some(b)
        }
        // `BeltBlock.getCollisionShape` with an empty `CollisionContext` is `BeltShapes.getShape`.
        Block::Belt => Some(belt_shape(&info.belt?, info.cased)),
        _ => None,
    }
}

/// Quarter turns about y that take south (the canonical facing of `VoxelShaper.forHorizontal`)
/// to `d`.
fn quarter_to(d: Dir) -> u8 {
    match d {
        Dir::South => 0,
        Dir::East => 1,
        Dir::North => 2,
        _ => 3,
    }
}

/// `BeltShapes.getShape`: the boxes of `getBeltShape` and of `getCasingShape` (`cased`: the
/// state's `casing`), whose union is the belt segment's outline. `BeltBlock.getCollisionShape`
/// answers it to what the belt carries.
pub fn belt_shape(seg: &crate::belt::Segment, cased: bool) -> Vec<Aabb> {
    // The building parts, as `makeFlatFull` and friends define them (south-facing).
    let flat_full = || px(1.0, 3.0, 0.0, 15.0, 13.0, 16.0);
    let flat_end = || {
        vec![
            px(1.0, 4.0, 0.0, 15.0, 12.0, 16.0),
            px(1.0, 3.0, 1.0, 15.0, 13.0, 15.0),
        ]
    };
    let side_full = || px(3.0, 1.0, 0.0, 13.0, 15.0, 16.0);
    let side_end = || {
        vec![
            px(4.0, 1.0, 0.0, 12.0, 15.0, 16.0),
            px(3.0, 1.0, 1.0, 13.0, 15.0, 15.0),
        ]
    };
    // `makeSlopePart`: sixteen one-pixel-deep slices, each a pixel lower (descending).
    let slope = |ascending: bool| {
        (0..16)
            .map(|i| {
                let y = if ascending {
                    10.0 - i as f64
                } else {
                    i as f64 - 5.0
                };
                px(1.0, y, 15.0 - i as f64, 15.0, y + 11.0, 16.0 - i as f64)
            })
            .collect::<Vec<Aabb>>()
    };
    // `compose(south, north)`: each part clipped to its half of the block (the masks span it).
    let composed = |south: Vec<Aabb>, north: Vec<Aabb>| -> Vec<Aabb> {
        south
            .into_iter()
            .map(|mut b| {
                b[2] = b[2].max(8.0 / 16.0);
                b
            })
            .chain(north.into_iter().map(|mut b| {
                b[5] = b[5].min(8.0 / 16.0);
                b
            }))
            .filter(|b| b[2] < b[5])
            .collect()
    };
    use crate::belt::{Part, Slope};
    let (slope_v, part_v) = (seg.slope, seg.part);
    let full = part_v == Part::Middle || part_v == Part::Pulley;
    let boxes: Vec<Aabb> = match (slope_v, full) {
        (Slope::Horizontal, true) => vec![flat_full()],
        (Slope::Horizontal, false) => {
            // START keeps the north (pulley) end, END the south one.
            if part_v == Part::Start {
                composed(vec![flat_full()], flat_end())
            } else {
                composed(flat_end(), vec![flat_full()])
            }
        }
        (Slope::Sideways, true) => vec![side_full()],
        (Slope::Sideways, false) => {
            if part_v == Part::Start {
                composed(vec![side_full()], side_end())
            } else {
                composed(side_end(), vec![side_full()])
            }
        }
        (Slope::Downward, true) => slope(false),
        (Slope::Downward, false) => {
            if part_v == Part::Start {
                composed(slope(false), flat_end())
            } else {
                composed(flat_end(), slope(false))
            }
        }
        (Slope::Upward, true) => slope(true),
        (Slope::Upward, false) => {
            if part_v == Part::Start {
                composed(slope(true), flat_end())
            } else {
                composed(flat_end(), slope(true))
            }
        }
        // `VerticalBeltShaper`: the flat parts stood up (X by -90), the ones facing north or
        // west turned over (X by 180).
        (Slope::Vertical, _) => {
            let parts = if full {
                vec![flat_full()]
            } else if part_v == Part::Start {
                composed(vec![flat_full()], flat_end())
            } else {
                composed(flat_end(), vec![flat_full()])
            };
            let over = matches!(seg.facing, Dir::North | Dir::West);
            parts
                .into_iter()
                .map(|b| {
                    let up = turned_x(b, false);
                    if over {
                        turned_x(turned_x(up, true), true)
                    } else {
                        up
                    }
                })
                .collect()
        }
    };
    boxes
        .into_iter()
        .map(|b| turned_y(b, quarter_to(seg.facing)))
        .chain(if cased { casing(seg) } else { Vec::new() })
        .collect()
}

/// `BeltShapes.getCasingShape` of a cased belt segment.
fn casing(seg: &crate::belt::Segment) -> Vec<Aabb> {
    use crate::belt::{Part, Slope};
    // `AllShapes.CASING_11PX` up, and `PARTIAL_CASING` (`forHorizontal`, south) turned to `side`.
    let whole = || vec![px(0.0, 0.0, 0.0, 16.0, 11.0, 16.0)];
    let partial = |side: Dir| {
        vec![turned_y(
            px(0.0, 0.0, 5.0, 16.0, 11.0, 16.0),
            quarter_to(side),
        )]
    };
    let upward = seg.slope == Slope::Upward;
    match (seg.slope, seg.part) {
        (Slope::Vertical | Slope::Sideways, _) => Vec::new(),
        (Slope::Horizontal, _) => whole(),
        (_, Part::Middle | Part::Pulley) => partial(if upward {
            seg.facing
        } else {
            seg.facing.opposite()
        }),
        (_, Part::Start) if upward => whole(),
        (_, Part::Start) => partial(seg.facing.opposite()),
        (Slope::Downward, Part::End) => whole(),
        (_, Part::End) => partial(seg.facing),
    }
}

/// `VoxelShaper.forHorizontal(SOUTH)`'s shape for `facing`.
fn from_south(boxes: &[Aabb], facing: Dir) -> Vec<Aabb> {
    let quarter = match facing {
        Dir::East => 1,
        Dir::North => 2,
        Dir::West => 3,
        _ => 0,
    };
    boxes.iter().map(|b| turned_y(*b, quarter)).collect()
}

/// `TrackVoxelShapes.orthogonal`.
pub const TRACK_ORTHO: Aabb = px(-14.0, 0.0, 0.0, 30.0, 4.0, 16.0);

/// `TrackVoxelShapes.diagonal`: Create's union of shifted squares, cut at both ends, as the
/// boxes left of it.
fn track_diagonal() -> Vec<Aabb> {
    let square = |off: f64| px(off, 0.0, off, 16.0 + off, 4.0, 16.0 + off);
    let mut boxes: Vec<Aabb> = (-4..=4).map(|i| square(f64::from(i) * 2.0)).collect();
    for off in [10.0, 12.0] {
        boxes.extend([
            px(off, 0.0, off, 20.0, 4.0, 16.0 + off),
            px(off, 0.0, off, 16.0 + off, 4.0, 20.0),
            px(-4.0, 0.0, -off, 16.0 - off, 4.0, 16.0 - off),
            px(-off, 0.0, -4.0, 16.0 - off, 4.0, 16.0 - off),
        ]);
    }
    boxes
}

/// `TrackBlock.getFullShape`: a track's outline, also its `getInteractionShape`.
pub fn track_outline(shape: TrackShape) -> Vec<Aabb> {
    use TrackShape as T;
    let ortho = |facing| from_south(&[TRACK_ORTHO], facing);
    let long = |facing| from_south(&[px(-14.0, 0.0, 0.0, 30.0, 4.0, 24.0)], facing);
    let diagonal = |facing| from_south(&track_diagonal(), facing);
    // `TrackVoxelShapes.ascending`.
    let ascending = |facing| {
        let steps: Vec<Aabb> = (0..7)
            .map(|i| f64::from(i) * 2.0)
            .map(|off| px(-14.0, off, off, 30.0, 4.0 + off, 4.0 + off))
            .collect();
        from_south(&steps, facing)
    };
    match shape {
        T::Ae => ascending(Dir::East),
        T::Aw => ascending(Dir::West),
        T::An => ascending(Dir::North),
        T::As => ascending(Dir::South),
        T::CrD => [diagonal(Dir::South), diagonal(Dir::East)].concat(),
        T::CrNdx => [diagonal(Dir::South), ortho(Dir::East)].concat(),
        T::CrNdz => [diagonal(Dir::South), ortho(Dir::South)].concat(),
        T::CrO => [ortho(Dir::South), ortho(Dir::East)].concat(),
        T::CrPdx => [diagonal(Dir::East), ortho(Dir::East)].concat(),
        T::CrPdz => [diagonal(Dir::East), ortho(Dir::South)].concat(),
        T::Nd => diagonal(Dir::South),
        T::Pd => diagonal(Dir::East),
        T::Xo => ortho(Dir::East),
        T::Zo => ortho(Dir::South),
        T::Te => long(Dir::East),
        T::Tw => long(Dir::West),
        T::Ts => long(Dir::South),
        T::Tn => long(Dir::North),
        T::None => vec![px(0.0, 0.0, 0.0, 16.0, 4.0, 16.0)],
    }
}

/// `TrackBlock.getCollisionShape`: nothing on a ramp, else `TRACK_COLLISION`.
pub fn track_collision(shape: TrackShape) -> Vec<Aabb> {
    match shape {
        TrackShape::Ae | TrackShape::Aw | TrackShape::An | TrackShape::As => Vec::new(),
        _ => vec![px(0.0, 0.0, 0.0, 16.0, 2.0, 16.0)],
    }
}

/// The parts of `boxes` on the block's `face` (`VoxelShape.getFaceShape`), along its other axes.
fn on_face(boxes: &[Aabb], face: Dir) -> Vec<[f64; 4]> {
    let (axis, positive) = match face {
        Dir::West => (0, false),
        Dir::East => (0, true),
        Dir::Down => (1, false),
        Dir::Up => (1, true),
        Dir::North => (2, false),
        Dir::South => (2, true),
    };
    let plane = if positive { 1.0 - 1.0e-7 } else { 1.0e-7 };
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    boxes
        .iter()
        .filter(|b| b[axis] <= plane && plane < b[axis + 3])
        .map(|b| [b[u], b[v], b[u + 3], b[v + 3]])
        .collect()
}

/// Whether `rects` leave nothing of `area` uncovered.
fn covers(rects: &[[f64; 4]], area: [f64; 4]) -> bool {
    let middles = |lo: usize| {
        let mut c: Vec<f64> = rects
            .iter()
            .flat_map(|r| [r[lo], r[lo + 2]])
            .map(|x| x.clamp(area[lo], area[lo + 2]))
            .collect();
        c.extend([area[lo], area[lo + 2]]);
        c.sort_by(f64::total_cmp);
        c.dedup_by(|a, b| *a - *b <= 1.0e-7);
        c.windows(2)
            .map(|w| (w[0] + w[1]) / 2.0)
            .collect::<Vec<_>>()
    };
    let ys = middles(1);
    middles(0).iter().all(|x| {
        ys.iter().all(|y| {
            rects
                .iter()
                .any(|r| r[0] < *x && *x < r[2] && r[1] < *y && *y < r[3])
        })
    })
}

/// `Block.isFaceFull`: whether the part of `boxes` on the block's `face` is exactly the face.
pub fn face_full(boxes: &[Aabb], face: Dir) -> bool {
    let on_face = on_face(boxes, face);
    let past = |r: &[f64; 4]| {
        r[0] < -1.0e-7 || r[1] < -1.0e-7 || r[2] > 1.0 + 1.0e-7 || r[3] > 1.0 + 1.0e-7
    };
    !on_face.iter().any(past) && covers(&on_face, [0.0, 0.0, 1.0, 1.0])
}

/// Whether the lowest pixel of the upright `face` is all there, which hides the edge of a table
/// cloth against it (`AllShapes.TABLE_CLOTH_OCCLUSION`).
pub fn covers_cloth(boxes: &[Aabb], face: Dir) -> bool {
    let on_face = on_face(boxes, face);
    let low = 1.0 / 16.0;
    match face.axis() {
        Axis::X => covers(&on_face, [0.0, 0.0, low, 1.0]),
        Axis::Z => covers(&on_face, [0.0, 0.0, 1.0, low]),
        Axis::Y => false,
    }
}

/// How much of a face has to be there (`SupportType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    Full,
    Center,
    Rigid,
}

/// `SupportType.isSupporting` for a block whose support shape is `boxes`.
pub fn supports(boxes: &[Aabb], face: Dir, support: Support) -> bool {
    let upright = face.axis() != Axis::Y;
    match support {
        Support::Full => face_full(boxes, face),
        // `CENTER_SUPPORT_SHAPE`, two wide and ten high whatever the face.
        Support::Center => {
            let (lo, hi) = (7.0 / 16.0, 9.0 / 16.0);
            let high = |middle: [f64; 4], up: usize| {
                let mut area = middle;
                if upright {
                    (area[up], area[up + 2]) = (0.0, 10.0 / 16.0);
                }
                area
            };
            // The y axis comes first on the x faces and second on the z faces.
            let up = usize::from(face.axis() == Axis::Z);
            covers(&on_face(boxes, face), high([lo, lo, hi, hi], up))
        }
        // `RIGID_SUPPORT_SHAPE`: all but a hole from the bottom to the top, which only shows on
        // those two faces.
        Support::Rigid if upright => covers(&on_face(boxes, face), [0.0, 0.0, 1.0, 1.0]),
        Support::Rigid => {
            let (lo, hi) = (2.0 / 16.0, 14.0 / 16.0);
            let rects = on_face(boxes, face);
            [
                [0.0, 0.0, 1.0, lo],
                [0.0, hi, 1.0, 1.0],
                [0.0, lo, lo, hi],
                [hi, lo, 1.0, hi],
            ]
            .into_iter()
            .all(|edge| covers(&rects, edge))
        }
    }
}

/// A block's collision shape as `getCollisionShape` gives it when asked without an entity:
/// `boxes`, the declared one, but for fluid tanks (`CAMPFIRE_SMOKE_CLIP`), blaze burners
/// (`HEATER_BLOCK_SPECIAL_COLLISION_SHAPE`) and basins, declared as items meet them, whose rim
/// reaches the top (`BASIN_BLOCK_SHAPE`).
pub fn bare_collision(block: Option<Block>, mut boxes: Vec<Aabb>) -> Vec<Aabb> {
    match block {
        Some(Block::Basin) => {
            boxes.extend([
                px(0.0, 2.0, 0.0, 16.0, 16.0, 2.0),
                px(0.0, 2.0, 14.0, 16.0, 16.0, 16.0),
                px(0.0, 2.0, 0.0, 2.0, 16.0, 16.0),
                px(14.0, 2.0, 0.0, 16.0, 16.0, 16.0),
            ]);
            boxes
        }
        Some(Block::FluidTank | Block::CreativeFluidTank) => {
            vec![px(0.0, 4.0, 0.0, 16.0, 16.0, 16.0)]
        }
        Some(Block::BlazeBurner | Block::LitBlazeBurner) => {
            vec![px(0.0, 0.0, 0.0, 16.0, 4.0, 16.0)]
        }
        _ => boxes,
    }
}

/// `getBlockSupportShape`: the collision shape, but for fluid tanks and girders.
pub fn support_shape(block: Option<Block>, collision: Vec<Aabb>) -> Vec<Aabb> {
    let mut boxes = bare_collision(block, collision);
    match block {
        Some(Block::FluidTank | Block::CreativeFluidTank) => {
            boxes = vec![px(0.0, 0.0, 0.0, 16.0, 16.0, 16.0)];
        }
        Some(Block::MetalGirder | Block::MetalGirderEncasedShaft) => {
            boxes.push(px(4.0, 0.0, 4.0, 12.0, 16.0, 12.0));
        }
        _ => {}
    }
    boxes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_face_supports_by_what_is_there_of_it() {
        use Support::{Center, Full, Rigid};
        let of = |boxes: &[Aabb], face| {
            [Full, Center, Rigid].map(|support| supports(boxes, face, support))
        };
        let cube = [px(0.0, 0.0, 0.0, 16.0, 16.0, 16.0)];
        for face in Dir::ALL {
            assert_eq!(of(&cube, face), [true; 3], "{face:?}");
            assert_eq!(of(&[], face), [false; 3], "{face:?}");
        }
        // A fence's post holds what hangs or stands on its middle, and nothing on a side.
        let post = [px(6.0, 0.0, 6.0, 10.0, 16.0, 10.0)];
        assert_eq!(of(&post, Dir::Up), [false, true, false]);
        assert_eq!(of(&post, Dir::North), [false; 3]);
        // A wall ten pixels high reaches as high as the centre of a side.
        for (top, holds) in [(10.0, true), (9.0, false)] {
            let low = [px(0.0, 0.0, 0.0, 16.0, top, 16.0)];
            for face in [Dir::North, Dir::South, Dir::West, Dir::East] {
                assert_eq!(of(&low, face), [false, holds, false], "{face:?} {top}");
            }
            assert_eq!(of(&low, Dir::Up), [false; 3]);
            assert_eq!(of(&low, Dir::Down), [true; 3]);
        }
        // A hopper's rim, two pixels wide, holds a rail.
        let rim = [
            px(0.0, 0.0, 0.0, 16.0, 16.0, 2.0),
            px(0.0, 0.0, 14.0, 16.0, 16.0, 16.0),
            px(0.0, 0.0, 0.0, 2.0, 16.0, 16.0),
            px(14.0, 0.0, 0.0, 16.0, 16.0, 16.0),
        ];
        assert_eq!(of(&rim, Dir::Up), [false, false, true]);
        assert_eq!(of(&rim[1..], Dir::Up), [false; 3]);
    }

    #[test]
    fn girders_tanks_burners_and_basins_support_by_shapes_of_their_own() {
        let beam = vec![px(0.0, 2.0, 4.0, 16.0, 14.0, 12.0)];
        let girder = support_shape(Some(Block::MetalGirder), beam.clone());
        assert!(supports(&girder, Dir::Up, Support::Center));
        assert!(!supports(&beam, Dir::Up, Support::Center));
        let cube = vec![px(0.0, 0.0, 0.0, 16.0, 16.0, 16.0)];
        let tank = Some(Block::FluidTank);
        assert!(face_full(&support_shape(tank, cube.clone()), Dir::North));
        assert!(!face_full(&bare_collision(tank, cube.clone()), Dir::North));
        let burner = bare_collision(Some(Block::BlazeBurner), cube);
        assert!(face_full(&burner, Dir::Down) && !face_full(&burner, Dir::Up));
        // A latch or a rail stands on a basin's rim, a lever doesn't.
        let low = vec![px(0.0, 2.0, 0.0, 16.0, 13.0, 16.0)];
        assert!(!supports(&low, Dir::Up, Support::Rigid));
        let basin = support_shape(Some(Block::Basin), low);
        assert!(supports(&basin, Dir::Up, Support::Rigid));
        assert!(!supports(&basin, Dir::Up, Support::Full));
    }

    #[test]
    fn a_slab_hides_a_cloth_s_edge_only_in_the_lower_half() {
        let slab = |y: f64| [px(0.0, y, 0.0, 16.0, y + 8.0, 16.0)];
        for face in [Dir::North, Dir::South, Dir::West, Dir::East] {
            assert!(covers_cloth(&slab(0.0), face), "{face:?}");
            assert!(!covers_cloth(&slab(8.0), face), "{face:?}");
        }
    }

    fn info_of(props: &[(&str, &str)]) -> StateInfo {
        StateInfo::read(props.iter().copied())
    }

    #[test]
    fn a_depot_collides_thirteen_pixels_up() {
        // e4-ejector-clip-whole-blocks: `AllShapes.CASING_13PX` — the throw meets the depot's
        // top at 13/16 (y 8.8125 for a depot at y 8), not the block face at y 9.
        let b = colliders(Block::Depot, &info_of(&[])).unwrap();
        assert_eq!(b, vec![[0.0, 0.0, 0.0, 1.0, 13.0 / 16.0, 1.0]]);
        assert_eq!(
            colliders(Block::WeightedEjector, &info_of(&[("facing", "east")])).unwrap(),
            b
        );
    }

    #[test]
    fn shafts_and_cogs_collide_as_poles_with_gear_plates() {
        let shaft = colliders(Block::Shaft, &info_of(&[("axis", "x")])).unwrap();
        assert_eq!(
            shaft,
            vec![[0.0, 5.0 / 16.0, 5.0 / 16.0, 1.0, 11.0 / 16.0, 11.0 / 16.0]]
        );
        // SMALL_GEAR_SHAPE cuboid(2, 6, 2, 14, 10, 14) on the y pole; the large one spans the
        // block (LARGE_GEAR_SHAPE cuboid(0, 6, 0, 16, 10, 16)).
        let cog = colliders(Block::Cogwheel, &info_of(&[("axis", "y")])).unwrap();
        assert!(cog.contains(&[
            2.0 / 16.0,
            6.0 / 16.0,
            2.0 / 16.0,
            14.0 / 16.0,
            10.0 / 16.0,
            14.0 / 16.0
        ]));
        let large = colliders(Block::LargeCogwheel, &info_of(&[("axis", "y")])).unwrap();
        assert!(large.contains(&[0.0, 6.0 / 16.0, 0.0, 1.0, 10.0 / 16.0, 1.0]));
        // An x-axis cog: the plate turned, its four pixels of thickness along x.
        let cog = colliders(Block::Cogwheel, &info_of(&[("axis", "x")])).unwrap();
        assert!(cog.contains(&[
            6.0 / 16.0,
            2.0 / 16.0,
            2.0 / 16.0,
            10.0 / 16.0,
            14.0 / 16.0,
            14.0 / 16.0
        ]));
    }

    #[test]
    fn a_south_facing_motor_is_open_on_its_facing_side() {
        // `AllShapes.MOTOR_BLOCK` cuboid(3, 0, 3, 13, 14, 13), turned from up to south: the
        // closed back sits on the north side.
        let b = colliders(Block::CreativeMotor, &info_of(&[("facing", "south")])).unwrap();
        assert_eq!(
            b,
            vec![[
                3.0 / 16.0,
                3.0 / 16.0,
                0.0,
                13.0 / 16.0,
                13.0 / 16.0,
                14.0 / 16.0
            ]]
        );
        let up = colliders(Block::CreativeMotor, &info_of(&[("facing", "up")])).unwrap();
        assert_eq!(
            up,
            vec![[
                3.0 / 16.0,
                0.0,
                3.0 / 16.0,
                13.0 / 16.0,
                14.0 / 16.0,
                13.0 / 16.0
            ]]
        );
    }

    #[test]
    fn a_flat_belt_carries_its_plate_between_one_and_fifteen() {
        // `makeFlatFull`: cuboid(1, 3, 0, 15, 13, 16), along z as placed; `forHorizontalAxis`
        // turns it for x.
        let along_z = colliders(
            Block::Belt,
            &info_of(&[
                ("facing", "south"),
                ("slope", "horizontal"),
                ("part", "middle"),
            ]),
        )
        .unwrap();
        assert_eq!(
            along_z,
            vec![[1.0 / 16.0, 3.0 / 16.0, 0.0, 15.0 / 16.0, 13.0 / 16.0, 1.0]]
        );
        let along_x = colliders(
            Block::Belt,
            &info_of(&[
                ("facing", "east"),
                ("slope", "horizontal"),
                ("part", "middle"),
            ]),
        )
        .unwrap();
        assert_eq!(
            along_x,
            vec![[0.0, 3.0 / 16.0, 1.0 / 16.0, 1.0, 13.0 / 16.0, 15.0 / 16.0]]
        );
        // A pulley end (`makeFlatEnding`) keeps its rim on one half: facing south, the START's
        // pulley is the north half, thinned to 4..12 with the rim at 3..13 around it.
        let start = colliders(
            Block::Belt,
            &info_of(&[
                ("facing", "south"),
                ("slope", "horizontal"),
                ("part", "start"),
            ]),
        )
        .unwrap();
        assert_eq!(
            start,
            vec![
                // The full south half.
                [
                    1.0 / 16.0,
                    3.0 / 16.0,
                    8.0 / 16.0,
                    15.0 / 16.0,
                    13.0 / 16.0,
                    1.0
                ],
                // The pulley's thin north half with its rim.
                [
                    1.0 / 16.0,
                    4.0 / 16.0,
                    0.0,
                    15.0 / 16.0,
                    12.0 / 16.0,
                    8.0 / 16.0
                ],
                [
                    1.0 / 16.0,
                    3.0 / 16.0,
                    1.0 / 16.0,
                    15.0 / 16.0,
                    13.0 / 16.0,
                    8.0 / 16.0
                ],
            ]
        );
    }

    fn belt_of(facing: Dir, slope: &str, part: &str) -> crate::belt::Segment {
        let facing = match facing {
            Dir::North => "north",
            Dir::South => "south",
            Dir::East => "east",
            _ => "west",
        };
        info_of(&[("facing", facing), ("slope", slope), ("part", part)])
            .belt
            .unwrap()
    }

    fn pixels(b: [f64; 6]) -> [f64; 6] {
        b.map(|v| v * 16.0)
    }

    #[test]
    fn a_cased_flat_belt_is_its_plate_over_the_eleven_pixel_casing() {
        // `getCasingShape`: `AllShapes.CASING_11PX` for a horizontal belt, whatever its part.
        let boxes = belt_shape(&belt_of(Dir::South, "horizontal", "middle"), true);
        assert_eq!(boxes.len(), 2);
        assert_eq!(pixels(boxes[0]), [1.0, 3.0, 0.0, 15.0, 13.0, 16.0]);
        assert_eq!(pixels(boxes[1]), [0.0, 0.0, 0.0, 16.0, 11.0, 16.0]);
        assert_eq!(
            belt_shape(&belt_of(Dir::South, "horizontal", "middle"), false),
            boxes[..1]
        );
    }

    #[test]
    fn the_colliders_of_a_belt_state_include_its_casing() {
        let props = |casing| {
            [
                ("facing", "south"),
                ("slope", "horizontal"),
                ("part", "middle"),
                ("casing", casing),
            ]
        };
        let boxes = |casing| {
            colliders(Block::Belt, &StateInfo::read(props(casing).into_iter()))
                .unwrap()
                .into_iter()
                .map(pixels)
                .collect::<Vec<_>>()
        };
        assert_eq!(boxes("false"), [[1.0, 3.0, 0.0, 15.0, 13.0, 16.0]]);
        assert_eq!(
            boxes("true"),
            [
                [1.0, 3.0, 0.0, 15.0, 13.0, 16.0],
                [0.0, 0.0, 0.0, 16.0, 11.0, 16.0]
            ]
        );
    }

    #[test]
    fn a_slope_is_cased_on_its_low_side_and_its_ends_by_their_part() {
        // `PARTIAL_CASING` is cuboid(0, 0, 5, 16, 11, 16) for a belt facing south; turned to
        // east it fills x from 5 to 16. A middle slope up takes it on its facing, one down on
        // the opposite side.
        let partial = |facing, slope, part| {
            pixels(
                *belt_shape(&belt_of(facing, slope, part), true)
                    .last()
                    .unwrap(),
            )
        };
        assert_eq!(
            partial(Dir::East, "upward", "middle"),
            [5.0, 0.0, 0.0, 16.0, 11.0, 16.0]
        );
        assert_eq!(
            partial(Dir::East, "downward", "middle"),
            [0.0, 0.0, 0.0, 11.0, 11.0, 16.0]
        );
        // The ends: the full casing where the slope meets the ground, else the partial one.
        assert_eq!(
            partial(Dir::South, "upward", "end"),
            [0.0, 0.0, 5.0, 16.0, 11.0, 16.0]
        );
        assert_eq!(
            partial(Dir::South, "downward", "start"),
            [0.0, 0.0, 0.0, 16.0, 11.0, 11.0]
        );
    }

    #[test]
    fn vertical_and_sideways_belts_have_no_casing_shape() {
        for slope in ["vertical", "sideways"] {
            let seg = belt_of(Dir::South, slope, "middle");
            assert_eq!(belt_shape(&seg, true), belt_shape(&seg, false));
        }
    }

    #[test]
    fn a_vertical_belt_end_is_its_two_halves_stood_up() {
        // `VERTICAL_END` facing south: `compose(FLAT_END_PART, FLAT_FULL_PART)` turned by -90
        // about x, so z becomes y and 16 - y becomes z.
        let end = belt_shape(&belt_of(Dir::South, "vertical", "end"), false);
        assert_eq!(
            end.into_iter().map(pixels).collect::<Vec<_>>(),
            vec![
                [1.0, 8.0, 4.0, 15.0, 16.0, 12.0],
                [1.0, 8.0, 3.0, 15.0, 15.0, 13.0],
                [1.0, 0.0, 3.0, 15.0, 8.0, 13.0],
            ]
        );
        // Facing north it is turned over (x by 180) and then about y: the halves swap places.
        let north = belt_shape(&belt_of(Dir::North, "vertical", "end"), false);
        assert_eq!(
            north.into_iter().map(pixels).collect::<Vec<_>>(),
            vec![
                [1.0, 0.0, 4.0, 15.0, 8.0, 12.0],
                [1.0, 1.0, 3.0, 15.0, 8.0, 13.0],
                [1.0, 8.0, 3.0, 15.0, 16.0, 13.0],
            ]
        );
    }

    /// Whether `boxes` hold the point, in pixels.
    fn holds(boxes: &[Aabb], p: [f64; 3]) -> bool {
        boxes
            .iter()
            .any(|b| (0..3).all(|i| b[i] < p[i] / 16.0 && p[i] / 16.0 < b[i + 3]))
    }

    #[test]
    fn tracks_take_create_s_outlines() {
        // `TrackVoxelShapes.diagonal`, operation by operation.
        let diagonal = |x: f64, z: f64| {
            let square = |off: f64| off < x && x < 16.0 + off && off < z && z < 16.0 + off;
            let mut held = (-6..=6).any(|i| square(f64::from(i) * 2.0));
            held &= !square(20.0) && !square(-20.0);
            held || square(8.0) || square(-8.0)
        };
        let z_track = |x: f64, z: f64| -14.0 < x && x < 30.0 && 0.0 < z && z < 16.0;
        let x_track = |x: f64, z: f64| z_track(z, x);
        let nd = |x: f64, z: f64| diagonal(x, z);
        let pd = |x: f64, z: f64| diagonal(16.0 - x, z);
        let flat = |shape: TrackShape, x: f64, z: f64| match shape {
            TrackShape::Zo => z_track(x, z),
            TrackShape::Xo => x_track(x, z),
            TrackShape::Nd => nd(x, z),
            TrackShape::Pd => pd(x, z),
            TrackShape::CrO => z_track(x, z) || x_track(x, z),
            TrackShape::CrD => nd(x, z) || pd(x, z),
            TrackShape::CrNdx => nd(x, z) || x_track(x, z),
            TrackShape::CrNdz => nd(x, z) || z_track(x, z),
            TrackShape::CrPdx => pd(x, z) || x_track(x, z),
            TrackShape::CrPdz => pd(x, z) || z_track(x, z),
            TrackShape::Ts => -14.0 < x && x < 30.0 && 0.0 < z && z < 24.0,
            TrackShape::Tn => -14.0 < x && x < 30.0 && -8.0 < z && z < 16.0,
            TrackShape::Te => -14.0 < z && z < 30.0 && 0.0 < x && x < 24.0,
            TrackShape::Tw => -14.0 < z && z < 30.0 && -8.0 < x && x < 16.0,
            TrackShape::None => 0.0 < x && x < 16.0 && 0.0 < z && z < 16.0,
            TrackShape::Ae | TrackShape::Aw | TrackShape::An | TrackShape::As => false,
        };
        let cells = || (-16..32).map(|i| f64::from(i) + 0.5);
        for shape in TrackShape::ALL {
            let boxes = track_outline(shape);
            let ramp = matches!(
                shape,
                TrackShape::Ae | TrackShape::Aw | TrackShape::An | TrackShape::As
            );
            assert_eq!(track_collision(shape).is_empty(), ramp, "{shape:?}");
            for x in cells() {
                for z in cells() {
                    for y in cells() {
                        // How far up the ramp, for a ramp.
                        let (along, across) = match shape {
                            TrackShape::As => (z, x),
                            TrackShape::An => (16.0 - z, x),
                            TrackShape::Ae => (x, z),
                            _ => (16.0 - x, z),
                        };
                        let expected = if ramp {
                            -14.0 < across
                                && across < 30.0
                                && (0..7).map(|i| f64::from(i) * 2.0).any(|off| {
                                    off < along && along < off + 4.0 && off < y && y < off + 4.0
                                })
                        } else {
                            0.0 < y && y < 4.0 && flat(shape, x, z)
                        };
                        assert_eq!(holds(&boxes, [x, y, z]), expected, "{shape:?} {x} {y} {z}");
                    }
                }
            }
        }
    }

    #[test]
    fn only_a_face_covered_exactly_is_full() {
        let block = px(0.0, 0.0, 0.0, 16.0, 16.0, 16.0);
        let halves = [
            px(0.0, 0.0, 0.0, 8.0, 16.0, 16.0),
            px(8.0, 4.0, 0.0, 16.0, 16.0, 16.0),
        ];
        for face in [
            Dir::Up,
            Dir::Down,
            Dir::North,
            Dir::South,
            Dir::East,
            Dir::West,
        ] {
            assert!(face_full(&[block], face), "{face:?}");
            assert!(!face_full(&[], face), "{face:?}");
        }
        assert!(face_full(&halves, Dir::Up));
        assert!(!face_full(&halves, Dir::Down));
        let slab = [px(0.0, 0.0, 0.0, 16.0, 8.0, 16.0)];
        assert!(face_full(&slab, Dir::Down) && !face_full(&slab, Dir::Up));
        let wide = [px(-1.0, 0.0, 0.0, 16.0, 16.0, 16.0)];
        assert!(!face_full(&wide, Dir::Up), "past the block is not the face");
        for shape in TrackShape::ALL {
            assert!(!face_full(&track_collision(shape), Dir::Up), "{shape:?}");
        }
    }
}
