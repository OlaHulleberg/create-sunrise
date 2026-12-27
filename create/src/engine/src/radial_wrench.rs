//! The wrench's rotation wheel (`RadialWrenchMenu`): which of a block's properties it turns, the
//! sector the mouse is on, and what a wheel may ask the server for.

/// `innerRadius` and `outerRadius`.
pub const INNER: f32 = 50.0;
pub const OUTER: f32 = 110.0;

/// A property the wheel offers (`VALID_PROPERTIES`): its name, its label and its values in the
/// order they go round.
#[derive(Debug, PartialEq, Eq)]
pub struct Turn {
    pub property: &'static str,
    pub label: &'static str,
    pub values: &'static [&'static str],
}

const fn turn(
    property: &'static str,
    label: &'static str,
    values: &'static [&'static str],
) -> Turn {
    Turn {
        property,
        label,
        values,
    }
}

/// Create's own table goes round in no set order; here it is always the same.
const TURNS: [Turn; 7] = [
    turn("axis", "Axis", &["x", "y", "z"]),
    turn("axis", "Axis", &["x", "z"]),
    turn(
        "facing",
        "Facing",
        &["north", "east", "south", "west", "up", "down"],
    ),
    turn("facing", "Facing", &["north", "east", "south", "west"]),
    turn(
        "facing",
        "Facing",
        &["down", "north", "south", "west", "east"],
    ),
    turn("target", "Target", &["floor", "wall", "ceiling"]),
    turn("vertical", "Vertical", &["true", "false"]),
];

/// `BLOCK_BLACKLIST`.
const REFUSED: [&str; 2] = ["create:large_water_wheel", "create:water_wheel_structure"];

/// The properties of `block` the wheel turns, where `takes` says whether the block has a property
/// with a value.
pub fn turns(block: &str, takes: impl Fn(&str, &str) -> bool) -> Vec<&'static Turn> {
    const VALUES: [&str; 14] = [
        "x", "y", "z", "north", "east", "south", "west", "up", "down", "floor", "wall", "ceiling",
        "true", "false",
    ];
    if REFUSED.contains(&block) {
        return Vec::new();
    }
    let same = |t: &&Turn| {
        VALUES
            .iter()
            .all(|v| takes(t.property, v) == t.values.contains(v))
    };
    TURNS.iter().filter(same).collect()
}

/// The sector of `count` the mouse is on, `d` from the middle; None keeps the last one.
pub fn sector(d: [f32; 2], count: usize) -> Option<usize> {
    if count == 0 || (d[0] * d[0] + d[1] * d[1]).sqrt() <= INNER - 5.0 {
        return None;
    }
    let size = 360.0 / count as f32;
    let at = (-d[0].atan2(d[1]).to_degrees() + 180.0 + size / 2.0) % 360.0;
    Some(((at / size) as usize).min(count - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(block: &str, has: &[(&str, &[&str])]) -> Vec<&'static str> {
        let takes = |p: &str, v: &str| has.iter().any(|(n, vs)| *n == p && vs.contains(&v));
        turns(block, takes).iter().map(|t| t.label).collect()
    }

    #[test]
    fn the_wheel_turns_create_s_properties_and_no_others() {
        let all: &[&str] = &["north", "east", "south", "west", "up", "down"];
        assert_eq!(
            labels("create:shaft", &[("axis", &["x", "y", "z"])]),
            ["Axis"]
        );
        assert_eq!(labels("create:deployer", &[("facing", all)]), ["Facing"]);
        assert_eq!(
            labels("minecraft:hopper", &[("facing", &all[..1])]),
            [""; 0]
        );
        let hopper: Vec<&str> = all.iter().copied().filter(|v| *v != "up").collect();
        assert_eq!(
            labels("minecraft:hopper", &[("facing", &hopper)]),
            ["Facing"]
        );
        let gearshift: [(&str, &[&str]); 2] =
            [("axis", &["x", "z"]), ("vertical", &["true", "false"])];
        assert_eq!(
            labels("create:sequenced_gearshift", &gearshift),
            ["Axis", "Vertical"]
        );
        assert_eq!(
            labels("minecraft:lever", &[("powered", &["true", "false"])]),
            [""; 0]
        );
        assert_eq!(
            labels("create:large_water_wheel", &[("axis", &["x", "y", "z"])]),
            [""; 0]
        );
    }

    #[test]
    fn the_sectors_go_round_from_the_top_by_the_clock() {
        for (d, at) in [
            ([0.0, -80.0], 0),
            ([80.0, 0.0], 1),
            ([0.0, 80.0], 2),
            ([-80.0, 0.0], 3),
            ([-50.0, -60.0], 0),
        ] {
            assert_eq!(sector(d, 4), Some(at), "{d:?}");
        }
        assert_eq!(sector([0.0, -45.0], 4), None);
        assert_eq!(sector([0.0, -46.0], 4), Some(0));
    }
}
