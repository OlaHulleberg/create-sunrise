//! Create's seats (`SeatBlock`, `SeatEntity`): a click seats the player on an invisible seat
//! entity at the block, a mob that lands on one sits down (`updateEntityAfterFallOn`), and the
//! seat goes, letting its rider off, once it has none or its block is gone (`SeatEntity.tick`).
//! The seat's passenger point is above its anchor; the dyes are `dye::SEATS`.

use crate::contact::{Seat, Spot};

/// `SeatEntity.build`: `sized(0.25f, 0.35f)`; riders sit on its top (`getPassengerRidingPosition`:
/// its height above its position).
pub const HEIGHT: f32 = 0.35;
/// `SeatEntity.positionRider`: an extra sixteenth of a block above the ride point.
pub const PASSENGER_HEIGHT: f64 = HEIGHT as f64 + 1.0 / 16.0;

/// `SeatEntity.getCustomEntitySeatOffset`: how much higher some mobs sit, by their type
/// (`instanceof`: a cave spider is a spider, a magma cube a slime's sibling but no slime, a
/// stray or a wither skeleton no skeleton).
pub fn custom_offset(kind: &str) -> f64 {
    let k = kind.strip_prefix("minecraft:").unwrap_or(kind);
    match k {
        "slime" | "magma_cube" => 0.0,
        "parrot" | "cat" => f64::from(1.0f32 / 12.0),
        "skeleton" => f64::from(1.0f32 / 8.0),
        "wolf" => f64::from(1.0f32 / 16.0),
        "frog" => f64::from(1.5f32 / 16.0),
        "spider" | "cave_spider" => 1.0 / 8.0,
        "cod" => f64::from(1.0f32 / 8.0),
        "tropical_fish" | "pufferfish" => f64::from(1.0f32 / 16.0),
        "salmon" => f64::from(1.0f32 / 24.0),
        "create:package" => crate::package_entity::SEAT_OFFSET,
        _ => 0.0,
    }
}

/// The bottom centre of the seat block, plus the rider-specific `positionRider` offset.
/// The general entity contributes the constant part via its passenger attachment.
pub fn seat_anchor(pos: [i32; 3], kind: &str) -> [f64; 3] {
    [
        f64::from(pos[0]) + 0.5,
        f64::from(pos[1]) + custom_offset(kind),
        f64::from(pos[2]) + 0.5,
    ]
}

/// Where a rider gets off (`getDismountLocationForPassenger`): the top of the seat's box, which
/// `setPos` centres on its position, plus half a block.
pub fn dismount_at(pos: [i32; 3]) -> [f64; 3] {
    [
        f64::from(pos[0]) + 0.5,
        f64::from(pos[1]) + f64::from(HEIGHT) / 2.0 + f64::from(0.5f32),
        f64::from(pos[2]) + 0.5,
    ]
}

/// `SeatBlock.fallOn`: `super.fallOn(.., fallDistance * 0.5F)`, the damage of a fall of half
/// `distance` blocks, from `damage`, the game's for the whole of it
/// (`LivingEntity.calculateFallDamage`: `ceil((distance - safeFallDistance) * multiplier)`).
/// The safe distance is vanilla's 3 when `damage` is what that gives, else the one `damage`
/// implies at a multiplier of 1 (jump boost raises it). No damage stays none (immune, creative).
pub fn fall_damage(distance: f64, damage: f32) -> f32 {
    if damage <= 0.0 {
        return 0.0;
    }
    let safe = if (distance - 3.0).ceil() as f32 == damage {
        3.0
    } else {
        distance - f64::from(damage)
    };
    (distance * 0.5 - safe).ceil().max(0.0) as f32
}

/// Whether the seat `local` of a structure turning about `axis` looks at the block it is in at game
/// time `now`: exactly on the axis it reaches no new one, and `ControlledContraptionEntity`'s
/// `StationaryTimer` has it look every 21st tick.
pub fn looks_again(local: [i32; 3], axis: crate::kinetics::Axis, now: i64) -> bool {
    use crate::kinetics::Axis;
    let off = [Axis::X, Axis::Y, Axis::Z]
        .into_iter()
        .zip(local)
        .any(|(a, at)| a != axis && at != 0);
    !off && now.rem_euclid(21) == 0
}

/// `SeatMovementBehaviour.visitNewPosition`: where a moving seat that reached `cell` puts its rider
/// off, one of the world's blocks being there: over the middle of a `solid` one
/// (`BlockState.canOcclude`), or of a lower `slab`. None: they ride on.
pub fn bumped(cell: [i32; 3], solid: bool, slab: bool) -> Option<[f64; 3]> {
    let up = if slab { 0.5 } else { 1.0 };
    (solid || slab).then(|| {
        let [x, y, z] = cell.map(|v| f64::from(v) + 0.5);
        [x, y + up, z]
    })
}

/// `BlockState.canOcclude` of a block that fills no cube, by its name and `in_tag`, whether it is in
/// a block tag: the game's and Create's own that do, which the mod API doesn't tell (`API_GAPS.md`).
pub fn occludes(name: &str, in_tag: impl Fn(&str) -> bool) -> bool {
    let known = match name.split_once(':') {
        Some(("minecraft", name)) => OCCLUDING.contains(&name),
        Some(("create", name)) => {
            CREATE_OCCLUDING.contains(&name) || CREATE_DYED.iter().any(|kind| name.ends_with(kind))
        }
        _ => false,
    };
    known || OCCLUDING_TAGS.into_iter().any(in_tag)
}

/// The game's slabs.
pub const SLABS: &str = "minecraft:slabs";
const OCCLUDING_TAGS: [&str; 10] = [
    SLABS,
    "minecraft:stairs",
    "minecraft:walls",
    "minecraft:fences",
    "minecraft:fence_gates",
    "minecraft:wool_carpets",
    "minecraft:anvil",
    "minecraft:wooden_shelves",
    "minecraft:candle_cakes",
    "minecraft:copper_chests",
];
/// The game's others without `noOcclusion` (26.3).
const OCCLUDING: [&str; 34] = [
    "bell",
    "big_dripleaf",
    "cactus",
    "cake",
    "calibrated_sculk_sensor",
    "chest",
    "comparator",
    "composter",
    "creeper_wall_head",
    "daylight_detector",
    "dirt_path",
    "dragon_wall_head",
    "enchanting_table",
    "end_portal_frame",
    "ender_chest",
    "farmland",
    "grindstone",
    "heavy_core",
    "lectern",
    "moss_carpet",
    "piglin_wall_head",
    "piston",
    "piston_head",
    "player_wall_head",
    "repeater",
    "sculk_sensor",
    "sculk_shrieker",
    "skeleton_wall_skull",
    "snow",
    "sticky_piston",
    "stonecutter",
    "trapped_chest",
    "wither_skeleton_wall_skull",
    "zombie_wall_head",
];
/// Create's without `noOcclusion` (`AllBlocks`).
const CREATE_OCCLUDING: [&str; 79] = [
    "andesite_belt_funnel",
    "andesite_funnel",
    "andesite_table_cloth",
    "basin",
    "belt",
    "blaze_burner",
    "brass_belt_funnel",
    "brass_funnel",
    "brass_table_cloth",
    "clipboard",
    "cogwheel",
    "contraption_controls",
    "controls",
    "copper_backtank",
    "copper_table_cloth",
    "creative_crate",
    "creative_motor",
    "cuckoo_clock",
    "deployer",
    "depot",
    "desk_bell",
    "display_board",
    "display_link",
    "elevator_pulley",
    "fluid_pipe",
    "fluid_valve",
    "gantry_shaft",
    "hand_crank",
    "item_drain",
    "item_hatch",
    "large_cogwheel",
    "lectern_controller",
    "lit_blaze_burner",
    "mechanical_arm",
    "mechanical_drill",
    "mechanical_harvester",
    "mechanical_piston_head",
    "mechanical_plough",
    "mechanical_pump",
    "mechanical_saw",
    "metal_bracket",
    "metal_girder",
    "metal_girder_encased_shaft",
    "millstone",
    "minecart_anchor",
    "mysterious_cuckoo_clock",
    "netherite_backtank",
    "nixie_tube",
    "nozzle",
    "piston_extension_pole",
    "placard",
    "portable_fluid_interface",
    "portable_storage_interface",
    "powered_latch",
    "powered_shaft",
    "powered_toggle_latch",
    "pulley_magnet",
    "pulse_extender",
    "pulse_repeater",
    "pulse_timer",
    "redstone_link",
    "rope",
    "rotation_speed_controller",
    "schematic_table",
    "schematicannon",
    "shaft",
    "smart_fluid_pipe",
    "speedometer",
    "spout",
    "steam_engine",
    "steam_whistle",
    "steam_whistle_extension",
    "stock_link",
    "stock_ticker",
    "stressometer",
    "track_station",
    "train_trapdoor",
    "turntable",
    "wooden_bracket",
];
const CREATE_DYED: [&str; 6] = [
    "_nixie_tube",
    "_postbox",
    "_seat",
    "_table_cloth",
    "_toolbox",
    "_valve_handle",
];

/// `SeatBlock.canBePickedUp` for an entity of `kind` that is living: not a shulker nor a player.
/// Create's `IGNORE_SEAT` tag (`#c:capturing_not_supported`) has no reader here.
pub fn can_sit(kind: &str) -> bool {
    !matches!(kind, "minecraft:shulker" | "minecraft:player")
}

/// `SeatBlock.updateEntityAfterFallOn` for a living entity of `kind` landing (`on_ground`) on
/// the seat at `pos`, its feet at `feet`, not riding anything: it sits when it may, the block it
/// stands in is that seat and no seat is there yet.
pub fn sits_down(
    pos: [i32; 3],
    kind: &str,
    feet: [f64; 3],
    on_ground: bool,
    riding: bool,
    occupied: bool,
) -> bool {
    on_ground && !riding && !occupied && can_sit(kind) && feet.map(|v| v.floor() as i32) == pos
}

/// SeatBlock.fallOn passes half the fall distance to the ordinary fall calculation.
pub fn fall_distance(distance: f64) -> f64 {
    distance * 0.5
}

/// A rider's body on a moving structure's seat (`AbstractContraptionEntity.getPassengerPosition`
/// and `positionRider`): `y_size` tall (its box), its own vehicle attachment `attach` high,
/// sitting `custom` higher ([`custom_offset`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    pub y_size: f64,
    pub attach: f64,
    pub custom: f64,
}

/// `getPassengerPosition`: a point `y_size - attach + 1/8 - custom` over the seat block's
/// bottom centre, turned with the structure, then the body's height under
/// it, straight down in the world, and half a block up.
pub fn passenger_spot(seat: [i32; 3], body: Body) -> Spot {
    let up = body.y_size - body.attach + 0.125 - body.custom;
    Spot {
        at: [
            f64::from(seat[0]) + 0.5,
            f64::from(seat[1]) + up,
            f64::from(seat[2]) + 0.5,
        ],
        up: 0.5 - body.y_size,
    }
}

/// The seat at `seat` of a structure, ridden by `body` on `stand`: the game puts the rider's feet
/// their vehicle attachment under it.
pub fn moving_seat(stand: u32, seat: [i32; 3], body: Body) -> Seat {
    let off = passenger_spot(seat, body);
    let up = off.up + body.custom - 0.125 + body.attach;
    let sits = Spot { up, ..off };
    Seat { stand, sits, off }
}

/// [`passenger_spot`] of the structure standing at `pose`.
pub fn moving_passenger(pose: &crate::collider::Pose, seat: [i32; 3], body: Body) -> [f64; 3] {
    let spot = passenger_spot(seat, body);
    let [x, y, z] = pose.to_world(spot.at);
    [x, y + spot.up, z]
}

/// `positionRider`: the rider's feet, `custom` over the passenger position less an eighth.
pub fn moving_feet(pose: &crate::collider::Pose, seat: [i32; 3], body: Body) -> [f64; 3] {
    let p = moving_passenger(pose, seat, body);
    [p[0], p[1] + body.custom - 0.125, p[2]]
}

/// `removePassenger`'s `ContraptionDismountLocation`: where a rider getting off the moving seat
/// is put, its passenger position.
pub fn moving_dismount(pose: &crate::collider::Pose, seat: [i32; 3], body: Body) -> [f64; 3] {
    moving_passenger(pose, seat, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_seat_on_the_axis_looks_at_its_block_again() {
        use crate::kinetics::Axis;
        let ticks = |local, axis| (0..63).filter(move |&t| looks_again(local, axis, t));
        assert_eq!(ticks([0, 3, 0], Axis::Y).collect::<Vec<_>>(), [0, 21, 42]);
        assert_eq!(ticks([-2, 0, 0], Axis::X).count(), 3);
        for (local, axis) in [([1, 3, 0], Axis::Y), ([0, 3, 0], Axis::Z)] {
            assert_eq!(ticks(local, axis).count(), 0);
        }
    }

    #[test]
    fn a_seat_puts_its_rider_off_over_the_block_it_moves_into() {
        assert_eq!(bumped([-1, 4, 2], false, false), None);
        assert_eq!(bumped([-1, 4, 2], true, false), Some([-0.5, 5.5, 2.5]));
        assert_eq!(bumped([-1, 4, 2], false, true), Some([-0.5, 5.0, 2.5]));
        assert_eq!(bumped([-1, 4, 2], true, true), Some([-0.5, 5.0, 2.5]));
    }

    #[test]
    fn the_games_kinds_that_occlude_are_known_by_tag_or_name() {
        for name in ["minecraft:chest", "minecraft:farmland", "minecraft:snow"] {
            assert!(occludes(name, |_| false), "{name}");
        }
        for tag in [SLABS, "minecraft:fence_gates", "minecraft:wool_carpets"] {
            assert!(occludes("example:block", |t| t == tag), "{tag}");
        }
        for name in ["minecraft:lectern", "create:pulse_timer", "create:red_seat"] {
            assert!(occludes(name, |_| false), "{name}");
        }
        for name in ["minecraft:shaft", "create:lectern", "example:chest"] {
            assert!(!occludes(name, |_| false), "{name}");
        }
        assert!(!occludes("minecraft:glass", |t| t == "minecraft:doors"));
    }

    /// Each of Create's named as occluding is a block of the port, not declared `noOcclusion`.
    #[test]
    fn creates_own_that_occlude_are_declared_so() {
        let blocks = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/create/sunrise/block");
        let dyed = CREATE_DYED.map(|kind| format!("red{kind}"));
        for name in CREATE_OCCLUDING
            .into_iter()
            .chain(dyed.iter().map(String::as_str))
        {
            let text = std::fs::read_to_string(blocks.join(format!("{name}.json"))).expect(name);
            assert!(!text.contains("\"occludes\": false"), "{name}");
        }
        let track = std::fs::read_to_string(blocks.join("track.json")).unwrap();
        assert!(track.contains("\"occludes\": false"));
    }

    const PLAYER: Body = Body {
        y_size: 1.8,
        attach: 0.6,
        custom: 0.0,
    };

    #[test]
    fn a_moving_seats_stand_in_and_the_place_to_get_off_are_where_its_rider_goes() {
        use crate::contact::Structure;
        let pose = crate::collider::Pose::turned([4, 64, -2], crate::kinetics::Axis::Z, 40.0);
        let seat = moving_seat(7, [1, 2, -3], PLAYER);
        let at = [3.0, 60.0, 1.0];
        let s = Structure {
            boxes: &[],
            at,
            rotation: pose.rotation(),
            before: (at, pose.rotation()),
            shift: pose.shift_from(at),
            surface: &|_| None,
        };
        let [x, y, z] = moving_feet(&pose, [1, 2, -3], PLAYER);
        assert!(near(s.spot_at(seat.sits), [x, y + PLAYER.attach, z]));
        assert!(near(
            s.spot_at(seat.off),
            moving_dismount(&pose, [1, 2, -3], PLAYER)
        ));
    }

    fn near(a: [f64; 3], b: [f64; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-9)
    }

    #[test]
    fn a_player_on_a_still_moving_seat_sits_a_tenth_under_its_bottom() {
        use crate::collider::Pose;
        let pose = Pose::translated([10.0, 64.0, -3.0]);
        assert!(near(
            moving_feet(&pose, [0, 1, 0], PLAYER),
            [10.5, 64.9, -2.5]
        ));
        assert!(near(
            moving_dismount(&pose, [0, 1, 0], PLAYER),
            [10.5, 65.025, -2.5]
        ));
    }

    #[test]
    fn a_seat_turned_a_quarter_holds_its_rider_out_to_the_side_hanging_straight() {
        use crate::collider::Pose;
        use crate::kinetics::Axis;
        let pose = Pose::turned([0, 0, 0], Axis::Z, 90.0);
        let feet = moving_feet(&pose, [0, 1, 0], PLAYER);
        // The point 1.825 over the anchor's centre turns flat, the body hangs 1.8 - 0.5 under it.
        assert!(((feet[0] - 0.5).abs() - 1.825).abs() < 1e-9, "{feet:?}");
        assert!(
            (feet[1] - (0.5 + 0.5 - 1.8 - 0.125)).abs() < 1e-9,
            "{feet:?}"
        );
        assert!((feet[2] - 0.5).abs() < 1e-9);
    }

    #[test]
    fn a_seat_turned_upside_down_hangs_its_rider_under_the_point() {
        use crate::collider::Pose;
        use crate::kinetics::Axis;
        let pose = Pose::turned([0, 0, 0], Axis::Z, 180.0);
        let feet = moving_feet(&pose, [0, 1, 0], PLAYER);
        assert!(
            near(feet, [0.5, 0.5 - 1.825 + 0.5 - 1.8 - 0.125, 0.5]),
            "{feet:?}"
        );
    }

    #[test]
    fn a_seat_counts_half_the_fall() {
        // 10 blocks: 7 on the ground, 5 blocks' 2 on a seat; 5 blocks: 2, then none.
        assert_eq!(fall_damage(10.0, 7.0), 2.0);
        assert_eq!(fall_damage(5.0, 2.0), 0.0);
        assert_eq!(fall_damage(20.5, 18.0), 8.0);
        // Jump boost II (safe distance 5): 12 blocks give 7, 6 blocks give 1.
        assert_eq!(fall_damage(12.0, 7.0), 1.0);
        assert_eq!(fall_damage(30.0, 0.0), 0.0);
    }

    #[test]
    fn riders_sit_where_create_s_seat_puts_them() {
        // A player (vehicle attachment 0.6) on a seat at y 64: feet at 64 + 1/16 + 0.35 - 0.6.
        let s = seat_anchor([3, 64, -2], "minecraft:player");
        assert_eq!((s[0], s[2]), (3.5, -1.5));
        assert_eq!(s[1], 64.0);
        assert_eq!(
            s[1] + PASSENGER_HEIGHT - 0.6,
            64.0 + 0.0625 + f64::from(0.35_f32) - 0.6
        );
        // A skeleton sits an eighth higher, a cave spider as a spider, a pig as anyone.
        let k = seat_anchor([0, 0, 0], "minecraft:skeleton")[1];
        assert_eq!(k, 0.125);
        assert_eq!(custom_offset("minecraft:cave_spider"), 0.125);
        assert_eq!(custom_offset("minecraft:pig"), 0.0);
        assert!((custom_offset("minecraft:frog") - 0.09375).abs() < 1e-9);
        // Getting off: the seat's half-height box top plus half a block.
        assert!((dismount_at([0, 10, 0])[1] - 10.675).abs() < 1e-6);
    }

    #[test]
    fn every_mob_create_lifts_has_its_offset() {
        // `SeatEntity.getCustomEntitySeatOffset` at b62e837, in its order; the floats are
        // widened as Java widens them (the spider's is a double).
        assert_eq!(custom_offset("minecraft:slime"), 0.0);
        assert_eq!(custom_offset("minecraft:parrot"), f64::from(1.0f32 / 12.0));
        assert_eq!(custom_offset("minecraft:skeleton"), 0.125);
        assert_eq!(custom_offset("minecraft:cat"), f64::from(1.0f32 / 12.0));
        assert_eq!(custom_offset("minecraft:wolf"), 0.0625);
        assert_eq!(custom_offset("minecraft:frog"), f64::from(1.5f32 / 16.0));
        assert_eq!(custom_offset("minecraft:spider"), 0.125);
        assert_eq!(custom_offset("minecraft:cave_spider"), 0.125);
        // A cod an eighth up, a tropical fish and a pufferfish a sixteenth, a salmon a 24th.
        assert_eq!(custom_offset("cod"), 0.125);
        assert_eq!(custom_offset("tropical_fish"), 0.0625);
        assert_eq!(custom_offset("pufferfish"), 0.0625);
        assert_eq!(custom_offset("salmon"), f64::from(1.0f32 / 24.0));
        assert_eq!(custom_offset("minecraft:salmon"), f64::from(1.0f32 / 24.0));
        // Kinds `instanceof` does not take, and the package's 3/32 (no entity here).
        assert_eq!(custom_offset("minecraft:magma_cube"), 0.0);
        assert_eq!(custom_offset("minecraft:stray"), 0.0);
        assert_eq!(custom_offset("minecraft:wither_skeleton"), 0.0);
        assert_eq!(custom_offset("minecraft:package"), 0.0);
        // A cod's seat stands an eighth above its block.
        assert_eq!(seat_anchor([0, 64, 0], "minecraft:cod")[1], 64.125);
    }

    #[test]
    fn mobs_landing_on_a_free_seat_sit_down() {
        let pos = [5, 64, 5];
        let feet = [5.4, 64.5, 5.7];
        assert!(sits_down(pos, "minecraft:pig", feet, true, false, false));
        assert!(sits_down(pos, "minecraft:zombie", feet, true, false, false));
        // Not a shulker or a player; not in the air, riding, on a taken seat or beside it.
        assert!(!sits_down(
            pos,
            "minecraft:shulker",
            feet,
            true,
            false,
            false
        ));
        assert!(!sits_down(
            pos,
            "minecraft:player",
            feet,
            true,
            false,
            false
        ));
        assert!(!sits_down(pos, "minecraft:pig", feet, false, false, false));
        assert!(!sits_down(pos, "minecraft:pig", feet, true, true, false));
        assert!(!sits_down(pos, "minecraft:pig", feet, true, false, true));
        assert!(!sits_down(
            pos,
            "minecraft:pig",
            [6.1, 64.5, 5.7],
            true,
            false,
            false
        ));
    }
}
