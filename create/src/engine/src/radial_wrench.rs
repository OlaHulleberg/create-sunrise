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
    LEVEL_AXIS,
    turn(
        "facing",
        "Facing",
        &["north", "east", "south", "west", "up", "down"],
    ),
    LEVEL_FACING,
    HOPPER_FACING,
    turn("target", "Target", &["floor", "wall", "ceiling"]),
    turn("vertical", "Vertical", &["true", "false"]),
];
const LEVEL_AXIS: Turn = turn("axis", "Axis", &["x", "z"]);
const LEVEL_FACING: Turn = turn("facing", "Facing", &["north", "east", "south", "west"]);
const HOPPER_FACING: Turn = turn(
    "facing",
    "Facing",
    &["down", "north", "south", "west", "east"],
);

/// What a turn would lose or break, whatever its state. `BLOCK_BLACKLIST` first.
const REFUSED: [&str; 26] = [
    "create:large_water_wheel",
    "create:water_wheel_structure",
    // A part of something longer, which a turn takes it out of.
    "create:belt",
    "create:item_vault",
    "create:display_board",
    "create:mechanical_crafter",
    "create:mechanical_piston_head",
    "minecraft:piston_head",
    "minecraft:moving_piston",
    // Fitted to the block beside them.
    "create:andesite_tunnel",
    "create:brass_tunnel",
    "create:crushing_wheel",
    "create:crushing_wheel_controller",
    "create:nozzle",
    "create:powered_shaft",
    "create:steam_engine",
    "create:redstone_link",
    // Lying on a track.
    "create:small_bogey",
    "create:large_bogey",
    // Its column knows it by the side it faces, and a turned link forgets what it was set to read.
    "create:elevator_contact",
    "create:display_link",
    // No side of their own in Create: only the game's block they stand on has one.
    "create:depot",
    "create:millstone",
    "create:package_frogport",
    "create:schematicannon",
    "create:smart_chute",
];

/// Whether `block` in the state `now` loses or breaks something by a turn.
fn refused(block: &str, now: &[(&str, &str)]) -> bool {
    REFUSED.contains(&block)
        || now.iter().any(|(property, value)| match *property {
            // A piston or a sticker that is out, a tripwire's hook, a whistle on a tank's side.
            "extended" | "attached" | "wall" => *value == "true",
            // `MechanicalPistonBlock.STATE`.
            "state" => matches!(*value, "extended" | "moving"),
            // Half a chest, a shelf joined to others, a bed.
            "type" => matches!(*value, "left" | "right"),
            "side_chain" => *value != "unconnected",
            "occupied" => true,
            "part" => block == "create:gantry_shaft" && *value != "single",
            _ => false,
        })
}

/// `turn` as `block` has it in Create: here some stand on a block of the game with more.
fn own(block: &str, turn: &'static Turn) -> Option<&'static Turn> {
    let name = block.strip_prefix("create:").unwrap_or_default();
    Some(match (name, turn.property) {
        ("cuckoo_clock" | "mysterious_cuckoo_clock" | "speedometer" | "stressometer", "axis") => {
            return None;
        }
        ("metal_girder_encased_shaft", "axis") => &LEVEL_AXIS,
        ("basin" | "chute", "facing") => &HOPPER_FACING,
        ("schematic_table" | "weighted_ejector", "facing") => &LEVEL_FACING,
        (_, "facing") if name.ends_with("_toolbox") || name.ends_with("_postbox") => &LEVEL_FACING,
        _ => turn,
    })
}

/// The properties the wheel turns of `block`, whose state is `now`, where `takes` says whether the
/// block has a property with a value.
pub fn turns(
    block: &str,
    now: &[(&str, &str)],
    takes: impl Fn(&str, &str) -> bool,
) -> Vec<&'static Turn> {
    const VALUES: [&str; 14] = [
        "x", "y", "z", "north", "east", "south", "west", "up", "down", "floor", "wall", "ceiling",
        "true", "false",
    ];
    if refused(block, now) {
        return Vec::new();
    }
    let same = |t: &&Turn| {
        VALUES
            .iter()
            .all(|v| takes(t.property, v) == t.values.contains(v))
    };
    TURNS
        .iter()
        .filter(same)
        .filter_map(|t| own(block, t))
        .collect()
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
        turns(block, &[], takes).iter().map(|t| t.label).collect()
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
        let level = &all[..4];
        assert_eq!(
            labels("create:track_station", &[("facing", level)]),
            ["Facing"]
        );
        assert_eq!(labels("create:belt", &[("facing", level)]), [""; 0]);
    }

    #[test]
    fn the_wheel_turns_nothing_that_would_lose_or_break_something() {
        let level: &[&str] = &["north", "east", "south", "west"];
        let offers = |block: &str, now: &[(&str, &str)]| {
            !turns(block, now, |p, v| p == "facing" && level.contains(&v)).is_empty()
        };
        for block in REFUSED {
            assert!(!offers(block, &[]), "{block}");
        }
        for (block, held, free) in [
            (
                "minecraft:piston",
                ("extended", "true"),
                ("extended", "false"),
            ),
            (
                "create:sticker",
                ("extended", "true"),
                ("extended", "false"),
            ),
            (
                "create:mechanical_piston",
                ("state", "extended"),
                ("state", "retracted"),
            ),
            (
                "create:mechanical_piston",
                ("state", "moving"),
                ("state", "retracted"),
            ),
            ("minecraft:chest", ("type", "left"), ("type", "single")),
            ("minecraft:chest", ("type", "right"), ("type", "single")),
            (
                "minecraft:oak_shelf",
                ("side_chain", "left"),
                ("side_chain", "unconnected"),
            ),
            (
                "minecraft:tripwire_hook",
                ("attached", "true"),
                ("attached", "false"),
            ),
            (
                "create:gantry_shaft",
                ("part", "middle"),
                ("part", "single"),
            ),
            ("create:steam_whistle", ("wall", "true"), ("wall", "false")),
        ] {
            assert!(!offers(block, &[held]), "{block} {held:?}");
            assert!(offers(block, &[free]), "{block} {free:?}");
        }
        assert!(!offers(
            "minecraft:red_bed",
            &[("occupied", "false"), ("part", "foot")]
        ));
    }

    /// Some of Create's blocks stand here on a block of the game with more sides than theirs.
    #[test]
    fn the_wheel_offers_the_values_create_s_blocks_have() {
        let all = ["north", "east", "south", "west", "up", "down"];
        let axes = ["x", "y", "z"];
        let values = |block: &str| -> Vec<(&str, usize)> {
            let takes = |p: &str, v: &str| match p {
                "facing" => all.contains(&v),
                "axis" => axes.contains(&v),
                _ => false,
            };
            (turns(block, &[], takes).iter())
                .map(|t| (t.property, t.values.len()))
                .collect()
        };
        assert_eq!(values("create:speedometer"), [("facing", 6)]);
        assert_eq!(values("create:basin"), [("axis", 3), ("facing", 5)]);
        assert_eq!(values("create:red_toolbox"), [("axis", 3), ("facing", 4)]);
        assert_eq!(values("create:metal_girder_encased_shaft")[0], ("axis", 2));
        assert_eq!(values("mymod:red_toolbox")[1], ("facing", 6));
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
