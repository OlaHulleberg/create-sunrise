//! Create's voxel shapes (`AllShapes.java`), as the content mod's `shapes` lists: boxes in block
//! units, rotated from the orientation Create writes them in, as its `VoxelShaper` does.

use create_engine::belt::{Part, Segment, Slope};
use create_engine::kinetics::Dir;
use create_engine::shapes::{belt_shape, track_collision, track_outline};
use create_engine::track::TrackShape;
use serde_json::{Value, json};

/// A box `[x0, y0, z0, x1, y1, z1]`: in Create's pixels in this file's `AllShapes` tables
/// (`units` turns them to block units), in block units in the belt's, which `belt_shape` gives.
pub type Px = [f64; 6];

/// `AllShapes.SIX_VOXEL_POLE`, for the Y axis.
pub const SIX_VOXEL_POLE: Px = [5., 0., 5., 11., 16., 11.];
/// `AllShapes.SMALL_GEAR_SHAPE` (with the pole).
pub const SMALL_GEAR: Px = [2., 6., 2., 14., 10., 14.];
/// `AllShapes.LARGE_GEAR_SHAPE` (with the pole).
pub const LARGE_GEAR: Px = [0., 6., 0., 16., 10., 16.];
/// `AllShapes.MOTOR_BLOCK`, facing up.
pub const MOTOR_BLOCK: Px = [3., 0., 3., 13., 14., 13.];
/// `AllShapes.GAUGE_SHAPE_UP`: the plate and the dial box on it.
pub const GAUGE: [Px; 2] = [[1., 0., 0., 15., 2., 16.], [2., 2., 1., 14., 14., 15.]];
/// `AllShapes.CRANK`, facing up.
pub const CRANK: [Px; 2] = [[5., 0., 5., 11., 6., 11.], [1., 3., 1., 15., 8., 15.]];

/// A Y-axis box turned to `axis` (`VoxelShaper.forAxis`).
fn to_axis(b: Px, axis: &str) -> Px {
    match axis {
        "x" => [b[1], b[0], b[2], b[4], b[3], b[5]],
        "z" => [b[0], b[2], b[1], b[3], b[5], b[4]],
        _ => b,
    }
}

/// An up-facing box turned to `facing` (`VoxelShaper.forDirectional`), about the block's centre.
fn to_facing(b: Px, facing: &str) -> Px {
    let turn = |p: [f64; 3]| -> [f64; 3] {
        let [x, y, z] = [p[0] - 8., p[1] - 8., p[2] - 8.];
        let r = match facing {
            "down" => [x, -y, -z],
            "north" => [x, z, -y],
            "south" => [x, -z, y],
            "east" => [y, -x, z],
            "west" => [-y, x, z],
            _ => [x, y, z],
        };
        [r[0] + 8., r[1] + 8., r[2] + 8.]
    };
    let (a, c) = (turn([b[0], b[1], b[2]]), turn([b[3], b[4], b[5]]));
    [
        a[0].min(c[0]),
        a[1].min(c[1]),
        a[2].min(c[2]),
        a[0].max(c[0]),
        a[1].max(c[1]),
        a[2].max(c[2]),
    ]
}

fn units(b: Px) -> Value {
    json!(b.map(|v| v / 16.0))
}

/// A constant shape for a block whose geometry has no state selector.
pub fn fixed(boxes: &[Px]) -> Value {
    json!({ "default": boxes.iter().map(|b| units(*b)).collect::<Vec<_>>() })
}

/// A `shapes` object selecting by `axis`.
pub fn by_axis(boxes: &[Px]) -> Value {
    let values: serde_json::Map<String, Value> = ["x", "y", "z"]
        .iter()
        .map(|a| {
            (
                a.to_string(),
                json!(
                    boxes
                        .iter()
                        .map(|b| units(to_axis(*b, a)))
                        .collect::<Vec<_>>()
                ),
            )
        })
        .collect();
    json!({ "property": "axis", "values": values })
}

/// A `shapes` object giving every value of `property` the same boxes.
pub fn by_property(property: &str, values: &[&str], boxes: &[Px]) -> Value {
    let list: Vec<Value> = boxes.iter().map(|b| units(*b)).collect();
    let values: serde_json::Map<String, Value> = values
        .iter()
        .map(|v| (v.to_string(), json!(list)))
        .collect();
    json!({ "property": property, "values": values })
}

/// A `shapes` object giving each value of `property` its own boxes.
pub fn by_property_values(property: &str, values: &[(&str, &[Px])]) -> Value {
    let values: serde_json::Map<String, Value> = values
        .iter()
        .map(|(v, boxes)| {
            let list: Vec<Value> = boxes.iter().map(|b| units(*b)).collect();
            (v.to_string(), json!(list))
        })
        .collect();
    json!({ "property": property, "values": values })
}

/// A `shapes` object selecting by `facing`, from the up-facing boxes.
pub fn by_facing(boxes: &[Px]) -> Value {
    let values: serde_json::Map<String, Value> = ["down", "up", "north", "south", "west", "east"]
        .iter()
        .map(|f| {
            (
                f.to_string(),
                json!(
                    boxes
                        .iter()
                        .map(|b| units(to_facing(*b, f)))
                        .collect::<Vec<_>>()
                ),
            )
        })
        .collect();
    json!({ "property": "facing", "values": values })
}

/// A `shapes` object selecting by a horizontal `facing`, from boxes written facing north
/// (`VoxelShaper.forHorizontal(NORTH)`), turned about the block's centre.
pub fn by_horizontal(boxes: &[Px]) -> Value {
    let turn = |b: &Px, f: &str| -> Px {
        let (x0, z0, x1, z1) = (b[0], b[2], b[3], b[5]);
        let (a, c) = match f {
            "east" => ([16. - z0, x0], [16. - z1, x1]),
            "south" => ([16. - x0, 16. - z0], [16. - x1, 16. - z1]),
            "west" => ([z0, 16. - x0], [z1, 16. - x1]),
            _ => ([x0, z0], [x1, z1]),
        };
        [
            a[0].min(c[0]),
            b[1],
            a[1].min(c[1]),
            a[0].max(c[0]),
            b[4],
            a[1].max(c[1]),
        ]
    };
    let values: serde_json::Map<String, Value> = ["north", "south", "west", "east"]
        .iter()
        .map(|f| {
            (
                f.to_string(),
                json!(boxes.iter().map(|b| units(turn(b, f))).collect::<Vec<_>>()),
            )
        })
        .collect();
    json!({ "property": "facing", "values": values })
}

/// `FunnelBlock.getShape`: AllShapes.FUNNEL_FLOOR, FUNNEL_CEILING or FUNNEL_WALL by facing.
pub fn funnel() -> Value {
    let mut shapes = by_horizontal(&[
        [2., 2., 14., 14., 14., 18.],
        [1., 8., 12., 15., 15., 14.],
        [0.1, 13., 7., 15.9, 15., 11.],
        [0.1, 9., 8., 15.9, 13., 12.],
        [0.1, 5., 9., 15.9, 9., 13.],
        [0.1, 1., 10., 15.9, 5., 14.],
        [0.1, -1., 11., 15.9, 1., 15.],
    ]);
    let vertical = [
        (
            "up",
            [
                [2., -2., 2., 14., 8., 14.],
                [1., 1., 1., 15., 8., 15.],
                [0., 4., 0., 16., 10., 16.],
            ],
        ),
        (
            "down",
            [
                [2., 8., 2., 14., 18., 14.],
                [1., 8., 1., 15., 15., 15.],
                [0., 6., 0., 16., 12., 16.],
            ],
        ),
    ];
    for (facing, boxes) in vertical {
        shapes["values"][facing] = json!(boxes.map(units));
    }
    shapes
}

/// AllShapes.FUNNEL_COLLISION for a dropped item (`FunnelBlock.getCollisionShape`) on a horizontal
/// funnel, `outline` on the others.
pub fn funnel_for_items(outline: &Value) -> Value {
    let mut shapes = by_facing(&[FUNNEL_COLLISION]);
    for facing in ["up", "down"] {
        shapes["values"][facing] = outline["values"][facing].clone();
    }
    shapes
}

const FUNNEL_COLLISION: Px = [0., 0., 0., 16., 4., 16.];

/// `BeltFunnelBlock.getShape` by facing and shape, and what a dropped item collides with
/// (`getCollisionShape`: AllShapes.FUNNEL_COLLISION on one across its belt).
pub fn belt_funnel() -> (Value, Value) {
    let retracted: &[Px] = &[[2., -2., 14., 14., 14., 18.], [0., -5., 8., 16., 16., 14.]];
    let extended: &[Px] = &[
        [2., -2., 14., 14., 14., 18.],
        [3., -4., 10., 13., 13., 14.],
        [2., -4., 6., 14., 14., 10.],
        [0., -5., 0., 16., 16., 6.],
    ];
    let perpendicular: &[Px] = &[
        [2., -2., 14., 14., 14., 18.],
        [1., 8., 12., 15., 15., 14.],
        [0.1, 13., 7., 15.9, 15., 11.],
        [0.1, 9., 8., 15.9, 13., 12.],
        [0.1, 5., 9., 15.9, 9., 13.],
        [0.1, 1., 10., 15.9, 5., 14.],
        [0.1, -3., 11., 15.9, 1., 15.],
    ];
    let flat = by_facing(&[FUNNEL_COLLISION]);
    let (mut outline, mut items) = (serde_json::Map::new(), serde_json::Map::new());
    for (shape, boxes) in [
        ("retracted", retracted),
        ("extended", extended),
        ("pushing", perpendicular),
        ("pulling", perpendicular),
    ] {
        let turned = by_horizontal(boxes);
        for facing in ["north", "south", "west", "east"] {
            let key = format!("{facing},{shape}");
            let own = turned["values"][facing].clone();
            let across = matches!(shape, "pushing" | "pulling");
            let item = if across {
                &flat["values"][facing]
            } else {
                &own
            };
            items.insert(key.clone(), item.clone());
            outline.insert(key, own);
        }
    }
    let table = |values| json!({ "properties": ["facing", "shape"], "values": values });
    (table(outline), table(items))
}

/// `BeltTunnelBlock.getShape` by axis and shape.
pub fn belt_tunnel() -> Value {
    use create_engine::{kinetics::Axis, tunnel};
    let mut values = serde_json::Map::new();
    for (name, axis) in [("x", Axis::X), ("z", Axis::Z)] {
        for shape in tunnel::Shape::ALL {
            let boxes = tunnel::boxes(axis, shape);
            let boxes: Vec<Value> = boxes.into_iter().map(units).collect();
            values.insert(format!("{name},{}", shape.name()), json!(boxes));
        }
    }
    json!({ "properties": ["axis", "shape"], "values": values })
}

/// A `shapes` object selecting by `face` and `facing`, from each face's box written facing north.
pub fn by_face(floor: Px, ceiling: Px, wall: Px) -> Value {
    let mut values = serde_json::Map::new();
    for (face, b) in [("floor", floor), ("ceiling", ceiling), ("wall", wall)] {
        let turned = by_horizontal(&[b]);
        for (facing, boxes) in turned["values"].as_object().expect("by facing") {
            values.insert(format!("{face},{facing}"), boxes.clone());
        }
    }
    json!({ "properties": ["face", "facing"], "values": values })
}

/// The intersection of two boxes (in one unit), if they overlap in a volume.
fn and(a: Px, b: Px) -> Option<Px> {
    let r = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].max(b[2]),
        a[3].min(b[3]),
        a[4].min(b[4]),
        a[5].min(b[5]),
    ];
    (r[0] < r[3] && r[1] < r[4] && r[2] < r[5]).then_some(r)
}

/// The same union in fewer boxes: boxes inside another dropped, and pairs that make one box
/// together joined.
fn simplify(mut boxes: Vec<Px>) -> Vec<Px> {
    let inside = |a: &Px, b: &Px| (0..3).all(|i| a[i] >= b[i] && a[i + 3] <= b[i + 3]);
    loop {
        let mut changed = false;
        'outer: for i in 0..boxes.len() {
            for j in 0..boxes.len() {
                if i == j {
                    continue;
                }
                let (a, b) = (boxes[i], boxes[j]);
                if inside(&a, &b) {
                    boxes.remove(i);
                    changed = true;
                    break 'outer;
                }
                // Equal on two axes and touching or overlapping on the third.
                for axis in 0..3 {
                    let same = (0..3)
                        .filter(|k| *k != axis)
                        .all(|k| a[k] == b[k] && a[k + 3] == b[k + 3]);
                    if same && a[axis] <= b[axis + 3] && b[axis] <= a[axis + 3] {
                        let mut m = a;
                        m[axis] = a[axis].min(b[axis]);
                        m[axis + 3] = a[axis + 3].max(b[axis + 3]);
                        boxes[i] = m;
                        boxes.remove(j);
                        changed = true;
                        break 'outer;
                    }
                }
            }
        }
        if !changed {
            return boxes;
        }
    }
}

/// `TrackBlock.getShape` and `getCollisionShape`, by `shape` in `order`: the engine's
/// `track_outline` and `track_collision`.
pub fn track_shapes(order: &[&str]) -> (Value, Value) {
    let table = |boxes: fn(TrackShape) -> Vec<Px>| {
        let values: serde_json::Map<String, Value> = order
            .iter()
            .map(|name| {
                let shape = TrackShape::read(name).expect("a track shape");
                ((*name).to_string(), json!(simplify(boxes(shape))))
            })
            .collect();
        json!({ "property": "shape", "values": values })
    };
    (table(track_outline), table(track_collision))
}

/// Create's `BeltShapes`: a belt's outline (`getShape`: the belt's part and its casing) and its
/// collision (`getCollisionShape`: the outline cut at 19 px, `AllShapes.BELT_COLLISION_MASK`), as
/// `shapes` tables over `facing`, `slope`, `part` and `casing`. The boxes are the engine's
/// `belt_shape`, the one port of `BeltShapes`, in block units and joined into fewer boxes.
pub fn belt_shapes() -> (Value, Value) {
    let mut outline = serde_json::Map::new();
    let mut collision = serde_json::Map::new();
    let facings = [
        ("north", Dir::North),
        ("south", Dir::South),
        ("west", Dir::West),
        ("east", Dir::East),
    ];
    let slopes = [
        Slope::Horizontal,
        Slope::Upward,
        Slope::Downward,
        Slope::Vertical,
        Slope::Sideways,
    ];
    let parts = [Part::Start, Part::Middle, Part::End, Part::Pulley];
    for (facing_name, facing) in facings {
        for slope in slopes {
            for part in parts {
                for casing in [false, true] {
                    let boxes = simplify(belt_shape(
                        &Segment {
                            facing,
                            slope,
                            part,
                        },
                        casing,
                    ));
                    let cut = simplify(
                        boxes
                            .iter()
                            .filter_map(|b| and(*b, [0., 0., 0., 1., 19. / 16., 1.]))
                            .collect(),
                    );
                    let key = format!("{facing_name},{},{},{casing}", slope.name(), part.name());
                    assert!(boxes.len() <= 16, "belt {key}: {} boxes", boxes.len());
                    outline.insert(key.clone(), json!(boxes));
                    collision.insert(key, json!(cut));
                }
            }
        }
    }
    let table =
        |values| json!({ "properties": ["facing", "slope", "part", "casing"], "values": values });
    (table(outline), table(collision))
}

/// `AllShapes.STATION`: a plate and the smaller box on it.
pub const STATION: [Px; 2] = [[0., 0., 0., 16., 2., 16.], [1., 0., 1., 15., 13., 15.]];

/// `AllShapes.CHUTE`: a chute straight down, without its casing.
const CHUTE: [Px; 2] = [[1., 8., 1., 15., 16., 15.], [2., 0., 2., 14., 8., 14.]];

/// `ChuteShapes.getShape` and `getCollisionShape` (cut to the block and half of the next one up), by
/// `facing` and `shape`: a chute straight down, a full block in its casing; one down a slope
/// (`createSlope`), with a full block at its foot in its casing.
pub fn chute_shapes() -> (Value, Value) {
    const FULL: Px = [0., 0., 0., 16., 16., 16.];
    let slope: Vec<Px> = (0..16)
        .map(f64::from)
        .map(|i| [1., i - 15., i, 15., i + 4., i + 1.])
        .collect();
    let mut outline = serde_json::Map::new();
    let mut collision = serde_json::Map::new();
    for facing in ["down", "north", "south", "west", "east"] {
        for shape in ["normal", "window", "encased", "intersection"] {
            let cased = matches!(shape, "encased" | "intersection");
            let turned = slope.iter().map(|b| down_slope(*b, facing));
            let boxes: Vec<Px> = match (facing, cased) {
                ("down", false) => CHUTE.to_vec(),
                ("down", true) => vec![FULL],
                (_, false) => turned.collect(),
                (_, true) => simplify(
                    (turned.filter_map(|b| and(b, [0., -16., 0., 16., 16., 16.])))
                        .chain([FULL])
                        .collect(),
                ),
            };
            let cut = |b: &Px| and(*b, [0., 0., 0., 16., 24., 16.]);
            let cut = simplify(boxes.iter().filter_map(cut).collect());
            let list = |boxes: &[Px]| json!(boxes.iter().map(|b| units(*b)).collect::<Vec<_>>());
            outline.insert(format!("{facing},{shape}"), list(&boxes));
            collision.insert(format!("{facing},{shape}"), list(&cut));
        }
    }
    let table = |values: serde_json::Map<String, Value>| {
        let default = values["down,normal"].clone();
        json!({ "properties": ["facing", "shape"], "values": values, "default": default })
    };
    (table(outline), table(collision))
}

/// A box written for a chute facing south, turned to `facing` (`forHorizontal(SOUTH)`).
fn down_slope(b: Px, facing: &str) -> Px {
    match facing {
        "north" => [16. - b[3], b[1], 16. - b[5], 16. - b[0], b[4], 16. - b[2]],
        "east" => [b[2], b[1], 16. - b[3], b[5], b[4], 16. - b[0]],
        "west" => [16. - b[5], b[1], b[0], 16. - b[2], b[4], b[3]],
        _ => b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tunnel_s_closed_side_reaches_the_belt() {
        let shapes = belt_tunnel();
        // Along x the left is south: a wall down past the belt, or a lintel over an opening.
        let wall = json!([0.125, -0.3125, 0.875, 0.875, 1.0, 1.0]);
        let lintel = json!([0.125, 0.625, 0.875, 0.875, 1.0, 1.0]);
        for (shape, open) in [
            ("straight", false),
            ("window", false),
            ("closed", false),
            ("t_right", false),
            ("t_left", true),
            ("cross", true),
        ] {
            let boxes = shapes["values"][format!("x,{shape}")].as_array().unwrap();
            assert_eq!(boxes.contains(&lintel), open, "{shape}");
            assert_eq!(boxes.contains(&wall), !open, "{shape}");
        }
        assert_eq!(shapes["values"].as_object().unwrap().len(), 12);
    }

    #[test]
    fn chutes_are_narrower_than_a_block_out_of_their_casing() {
        let (outline, collision) = chute_shapes();
        let px = |t: &Value, key: &str| -> Vec<Px> {
            serde_json::from_value::<Vec<Px>>(t["values"][key].clone())
                .unwrap()
                .into_iter()
                .map(|b| b.map(|v| v * 16.0))
                .collect()
        };
        assert_eq!(px(&outline, "down,window"), CHUTE);
        assert_eq!(px(&collision, "down,normal"), CHUTE);
        let full = [[0., 0., 0., 16., 16., 16.]];
        assert_eq!(px(&collision, "down,encased"), full);
        assert_eq!(outline["default"], outline["values"]["down,normal"]);
        // Rising toward the way it faces, and from the block below.
        let slope = px(&outline, "east,normal");
        assert_eq!(slope.len(), 16);
        assert!(slope.contains(&[0., -15., 1., 1., 4., 15.]));
        assert!(slope.contains(&[15., 0., 1., 16., 19., 15.]));
        let cut = px(&collision, "east,normal");
        assert!(cut.contains(&[0., 0., 1., 1., 4., 15.]));
        assert!(cut.iter().all(|b| b[1] >= 0.));
        let cased = px(&outline, "west,intersection");
        assert!(cased.contains(&full[0]));
        assert!(cased.contains(&[15., -15., 1., 16., 4., 15.]));
        assert!(cased.iter().all(|b| b[4] <= 16.));
    }

    #[test]
    fn poles_turn_to_their_axis_and_motors_to_their_facing() {
        assert_eq!(to_axis(SIX_VOXEL_POLE, "x"), [0., 5., 5., 16., 11., 11.]);
        assert_eq!(to_axis(SIX_VOXEL_POLE, "z"), [5., 5., 0., 11., 11., 16.]);
        // A motor facing north has its body at the south end, open to the north.
        assert_eq!(to_facing(MOTOR_BLOCK, "north"), [3., 3., 2., 13., 13., 16.]);
        assert_eq!(to_facing(MOTOR_BLOCK, "east"), [0., 3., 3., 14., 13., 13.]);
        assert_eq!(to_facing(MOTOR_BLOCK, "down"), [3., 2., 3., 13., 16., 13.]);
        // A belt funnel facing north has its body to the south; facing east, to the west.
        let v = by_horizontal(&[[0., -5., 8., 16., 16., 14.]]);
        let east: Vec<f64> = serde_json::from_value(v["values"]["east"][0].clone()).unwrap();
        assert_eq!(east, [2. / 16., -5. / 16., 0., 8. / 16., 1., 1.]);
    }

    #[test]
    fn belts_take_create_shapes_by_facing_slope_part_and_casing() {
        let (outline, collision) = belt_shapes();
        let px = |t: &Value, key: &str| -> Vec<Px> {
            serde_json::from_value::<Vec<Px>>(t["values"][key].clone())
                .unwrap()
                .into_iter()
                .map(|b| b.map(|v| v * 16.0))
                .collect()
        };
        assert_eq!(
            px(&outline, "north,horizontal,middle,false"),
            [[1., 3., 0., 15., 13., 16.]]
        );
        assert_eq!(
            px(&outline, "east,horizontal,pulley,false"),
            [[0., 3., 1., 16., 13., 15.]]
        );
        // A flat belt in its casing is the casing's 11 px and the belt over it.
        let cased = px(&outline, "south,horizontal,middle,true");
        assert!(cased.contains(&[0., 0., 0., 16., 11., 16.]));
        // Descending south: low at the south end, high at the north, past the block both ways.
        let slope = px(&outline, "south,downward,middle,false");
        assert_eq!(slope.len(), 16);
        assert!(slope.contains(&[1., -5., 15., 15., 6., 16.]));
        assert!(slope.contains(&[1., 10., 0., 15., 21., 1.]));
        // Ascending north rises toward the north, as descending south does.
        let mut up = px(&outline, "north,upward,middle,false");
        up.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut down = slope.clone();
        down.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(up, down);
        // Collision is cut at 19 px.
        assert!(
            px(&collision, "south,downward,middle,false")
                .iter()
                .all(|b| b[4] <= 19.)
        );
        // Vertical: a panel across the facing's axis.
        assert_eq!(
            px(&outline, "south,vertical,middle,false"),
            [[1., 0., 3., 15., 16., 13.]]
        );
        assert_eq!(
            px(&outline, "west,vertical,pulley,false"),
            [[3., 0., 1., 13., 16., 15.]]
        );
        // Every state fits the declaration's 16 boxes.
        for v in outline["values"].as_object().unwrap().values() {
            assert!(!v.as_array().unwrap().is_empty() && v.as_array().unwrap().len() <= 16);
        }
    }
}
