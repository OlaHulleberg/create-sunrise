//! Create's `BlockMovementChecks` (`BlockMovementChecksImpl`): whether a block needs to move
//! with a structure, may move, is brittle, hangs on to a neighbour, or pushes nothing in front
//! of a face. Each rule reads a state's name and properties; what the game says of the state
//! where it stands ([`Facts`]) the glue supplies.

use crate::Block;
use crate::config::{Movement, Server};
use crate::contraption::{Part, PistonState};
use crate::copycat::dir_named;
use crate::dye::is_sliding_door;
use crate::kinetics::{Axis, Dir};
use crate::parts::directional_axis;
use crate::place::clockwise;
use std::collections::BTreeMap;

/// A block state's properties by name.
pub trait Properties {
    fn property(&self, key: &str) -> Option<&str>;
    fn has(&self, key: &str) -> bool {
        self.property(key).is_some()
    }
}

impl Properties for [(String, String)] {
    fn property(&self, key: &str) -> Option<&str> {
        self.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}

impl Properties for Vec<(String, String)> {
    fn property(&self, key: &str) -> Option<&str> {
        self.as_slice().property(key)
    }
}

impl Properties for BTreeMap<String, String> {
    fn property(&self, key: &str) -> Option<&str> {
        self.get(key).map(String::as_str)
    }
}

/// Vanilla's `PushReaction`, as `BlockState.getPistonPushReaction()` gives it (`IGNORE` for
/// entities).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushReaction {
    Normal,
    PushOnly,
    Destroy,
    Block,
    Ignore,
}

/// The block tags `BlockMovementChecks` asks a state for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tags {
    /// `AllBlockTags.BRITTLE` (`create:brittle`).
    pub brittle: bool,
    /// `AllBlockTags.MOVABLE_EMPTY_COLLIDER` (`create:movable_empty_collider`).
    pub movable_empty_collider: bool,
    /// `AllBlockTags.NON_MOVABLE` (`create:non_movable`).
    pub non_movable: bool,
    /// `Blocks.RELOCATION_NOT_SUPPORTED` (`c:relocation_not_supported`).
    pub relocation_not_supported: bool,
}

/// What the game says of a block state where it stands.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Facts {
    /// `state.getDestroySpeed(world, pos)`: -1 for a block that can't be broken.
    pub destroy_speed: Option<f32>,
    /// `state.getPistonPushReaction()`.
    pub push_reaction: Option<PushReaction>,
    /// `state.getCollisionShape(world, pos).isEmpty()`.
    pub collision_empty: bool,
    /// `state.canBeReplaced()`.
    pub replaceable: bool,
    pub tags: Tags,
    /// `isRunning()` of a mechanical or clockwork bearing's block entity, `running` of a
    /// rope pulley's; None for any other block, which Create's rule then asks on.
    pub running: Option<bool>,
    /// An addon's hinge that holds a structure, which stays as a running bearing does.
    pub holding_hinge: bool,
}

fn path(name: &str) -> &str {
    name.split_once(':').map_or(name, |(_, p)| p)
}

fn bits(dirs: &[Dir]) -> u8 {
    dirs.iter().fold(0, |acc, d| acc | d.bit())
}

/// `BaseTorchBlock`: torches, soul torches and redstone torches, on the ground and on walls.
fn torch(name: &str) -> bool {
    path(name).ends_with("torch")
}

/// `BaseRailBlock`: vanilla's rails, the controller rail and the cart assembler.
pub fn rail(name: &str) -> bool {
    path(name).ends_with("rail") || name == "create:cart_assembler"
}

/// `DiodeBlock`: repeaters, comparators and Create's brass diodes and latches.
fn diode(name: &str) -> bool {
    matches!(
        name,
        "minecraft:repeater"
            | "minecraft:comparator"
            | "create:pulse_repeater"
            | "create:pulse_extender"
            | "create:pulse_timer"
            | "create:powered_latch"
            | "create:powered_toggle_latch"
    )
}

/// `WoolCarpetBlock`: the sixteen wool carpets (not moss).
pub fn wool_carpet(name: &str) -> bool {
    name.starts_with("minecraft:") && name.ends_with("_carpet") && !name.ends_with("moss_carpet")
}

/// `AttachedActorBlock`: harvesters, ploughs and rollers.
fn attached_actor(name: &str) -> bool {
    matches!(
        name,
        "create:mechanical_harvester" | "create:mechanical_plough" | "create:mechanical_roller"
    )
}

fn chassis(name: &str) -> bool {
    matches!(
        name,
        "create:linear_chassis" | "create:secondary_linear_chassis" | "create:radial_chassis"
    )
}

/// `ContraptionMovementSetting.get` (`AllContraptionMovementSettings`).
fn setting(name: &str, rules: &Server) -> Option<Movement> {
    Some(match name {
        "minecraft:spawner" => rules.movable_spawners,
        "minecraft:budding_amethyst" => rules.amethyst_movement,
        "minecraft:obsidian" | "minecraft:crying_obsidian" | "minecraft:respawn_anchor" => {
            rules.movable_obsidian
        }
        "minecraft:reinforced_deepslate" => rules.movable_reinforced_deepslate,
        _ => return None,
    })
}

/// A cart's structure holding `name` can't be picked up (`isNoPickup`).
pub fn no_pickup(name: &str, rules: &Server) -> bool {
    setting(name, rules) == Some(Movement::NoPickup)
}

/// `BlockMovementChecksImpl.isMovementAllowedFallback`.
pub fn allowed(name: &str, props: &impl Properties, facts: &Facts, rules: &Server) -> bool {
    if chassis(name) {
        return true;
    }
    if facts.destroy_speed == Some(-1.0) {
        return false;
    }
    if facts.tags.relocation_not_supported || facts.tags.non_movable {
        return false;
    }
    if setting(name, rules) == Some(Movement::Unmovable) {
        return false;
    }
    // Move controllers only when they aren't moving.
    if matches!(
        name,
        "create:mechanical_piston" | "create:sticky_mechanical_piston"
    ) && props.property("state") != Some("moving")
    {
        return true;
    }
    if facts.holding_hinge {
        return false;
    }
    if matches!(
        name,
        "create:mechanical_bearing" | "create:clockwork_bearing" | "create:rope_pulley"
    ) && let Some(running) = facts.running
    {
        return !running;
    }
    if matches!(name, "create:belt" | "minecraft:grindstone") {
        return true;
    }
    // `ITrackBlock`, `StationBlock`.
    if matches!(name, "create:track" | "create:track_station") {
        return false;
    }
    // Pistons don't push obsidian and reinforced deepslate. In Create's Minecraft that is a rule of
    // the piston's, not of the block's `PushReaction`, so there the setting alone decides.
    setting(name, rules).is_some() || facts.push_reaction != Some(PushReaction::Block)
}

/// `BlockMovementChecksImpl.isMovementNecessaryFallback`.
pub fn necessary(name: &str, props: &impl Properties, facts: &Facts) -> bool {
    if brittle(name, props, || facts.tags.brittle) {
        return true;
    }
    // `CartAssemblerBlock.getCollisionShape`: a full block to all but minecarts and players, where
    // the state it is made from is as open as a rail.
    if facts.tags.movable_empty_collider || name == "create:cart_assembler" {
        return true;
    }
    if facts.collision_empty {
        return false;
    }
    !facts.replaceable
}

/// `BlockMovementChecksImpl.isBrittleFallback`: blocks that hang on to another and break
/// without it. `tagged` is `create:brittle`, asked only where no class rule decides.
pub fn brittle(
    name: &str,
    props: &(impl Properties + ?Sized),
    tagged: impl FnOnce() -> bool,
) -> bool {
    let id = path(name);
    if props.has("hanging")
        || id.ends_with("ladder")
        || torch(name)
        || id.ends_with("_sign")
        || id.ends_with("_pressure_plate")
        || (props.has("face") && !matches!(name, "minecraft:grindstone" | "create:stock_link"))
    {
        return true;
    }
    if name == "create:cart_assembler" {
        return false;
    }
    rail(name)
        || diode(name)
        || id == "redstone_wire"
        || wool_carpet(name)
        || matches!(
            name,
            "create:steam_whistle"
                | "create:steam_whistle_extension"
                | "create:andesite_belt_funnel"
                | "create:brass_belt_funnel"
        )
        || tagged()
}

/// `BlockMovementChecksImpl.isBlockAttachedTowardsFallback`: the sides a block hangs on to its
/// neighbour by, a `Dir::bit` each (all but fluid tanks and vaults and the extended sticker,
/// which the search reads where they stand).
pub fn attached(name: &str, props: &impl Properties) -> u8 {
    use Dir::{Down, East, North, South, Up, West};
    let id = path(name);
    let facing = props.property("facing").and_then(dir_named);
    let back = facing.map_or(0, |f| f.opposite().bit());
    let wall = id.ends_with("wall_torch") || id.ends_with("_wall_sign");
    if id.ends_with("ladder") || wall {
        return back;
    }
    // `StandingSignBlock`: a hanging sign hangs on to nothing.
    if id.ends_with("_sign") && !id.ends_with("hanging_sign") {
        return Down.bit();
    }
    // `DoorBlock` (a trapdoor is none).
    if id.ends_with("_door") && !id.ends_with("_trapdoor") && props.has("half") {
        return if props.property("half") == Some("lower") {
            bits(&[Up, Down])
        } else {
            Down.bit()
        };
    }
    if id.ends_with("_bed") {
        let toward = if props.property("part") == Some("head") {
            facing.map(Dir::opposite)
        } else {
            facing
        };
        return toward.map_or(0, Dir::bit);
    }
    if name == "create:redstone_link"
        || attached_actor(name)
        || id == "hand_crank"
        || id.ends_with("valve_handle")
        || name == "create:nozzle"
    {
        return back;
    }
    if id.ends_with("_pressure_plate")
        || id == "flower_pot"
        || id.starts_with("potted_")
        || diode(name)
        || id == "redstone_wire"
        || wool_carpet(name)
        || torch(name)
        || rail(name)
        || name == "create:steam_whistle_extension"
    {
        return Down.bit();
    }
    if let Some(face) = props.property("face") {
        return match face {
            "ceiling" => Up.bit(),
            "floor" => Down.bit(),
            _ => back,
        };
    }
    if let Some(hanging) = props.property("hanging") {
        return if hanging == "true" {
            Up.bit()
        } else {
            Down.bit()
        };
    }
    if matches!(
        name,
        "minecraft:bell" | "create:peculiar_bell" | "create:haunted_bell"
    ) {
        return match props.property("attachment") {
            Some("floor") => Down.bit(),
            Some("ceiling") => Up.bit(),
            _ => facing.map_or(0, Dir::bit),
        };
    }
    if name == "create:steam_whistle" {
        return if props.property("wall") == Some("true") {
            facing.map_or(0, Dir::bit)
        } else {
            Down.bit()
        };
    }
    // `AbstractBogeyBlock.getStickySurfaces`: the ends of the bogey's axis.
    if matches!(name, "create:small_bogey" | "create:large_bogey") {
        return if props.property("axis") == Some("x") {
            bits(&[West, East])
        } else {
            bits(&[North, South])
        };
    }
    0
}

/// `BlockMovementChecksImpl.isNotSupportiveFallback`: the faces of a block that push nothing in
/// front of them, a `Dir::bit` each (but a sail's, which the search reads from its facing).
/// `tagged` is `create:brittle`, asked only of a block no rule of its own covers.
pub fn unsupportive(
    name: &str,
    props: &(impl Properties + ?Sized),
    tagged: impl FnOnce() -> bool,
) -> u8 {
    use Dir::Down;
    let facing = props.property("facing").and_then(dir_named);
    let front = facing.map_or(0, Dir::bit);
    let across = |f: Dir| bits(&Dir::ALL) & !bits(&[f, f.opposite()]);
    match name {
        "create:mechanical_drill"
        | "create:mechanical_bearing"
        | "create:mechanical_saw"
        | "create:portable_storage_interface" => front,
        "create:cart_assembler" | "create:rope_pulley" => Down.bit(),
        "create:mechanical_harvester" | "create:mechanical_plough" => front,
        "create:piston_extension_pole" | "create:mechanical_piston_head" => {
            facing.map_or(0, across)
        }
        "create:sticker" if props.property("extended") != Some("true") => front,
        _ if wool_carpet(name) => Dir::Up.bit(),
        _ if name
            .strip_prefix("create:")
            .and_then(Block::from_name)
            .is_some_and(is_sliding_door) =>
        {
            0
        }
        _ if brittle(name, props, tagged) => bits(&Dir::ALL),
        _ => 0,
    }
}

/// What a block is to `Contraption.moveBlock`'s rules for what a block brings along, but another
/// mod's encased pole, which the glue knows.
pub fn part(name: &str, props: &impl Properties) -> Option<Part> {
    let facing = || props.property("facing").and_then(dir_named);
    let axis = || {
        Some(match props.property("axis")? {
            "x" => Axis::X,
            "z" => Axis::Z,
            _ => Axis::Y,
        })
    };
    let sticky = || props.property("type") == Some("sticky");
    Some(match name {
        "create:mechanical_piston" | "create:sticky_mechanical_piston" => Part::Piston {
            facing: facing()?,
            state: match props.property("state")? {
                "moving" => PistonState::Moving,
                "extended" => PistonState::Extended,
                _ => PistonState::Retracted,
            },
            sticky: name == "create:sticky_mechanical_piston",
        },
        "create:piston_extension_pole" => Part::Pole(facing()?.axis()),
        "create:mechanical_piston_head" => Part::Head {
            facing: facing()?,
            sticky: sticky(),
        },
        "create:gantry_carriage" => {
            let facing = facing()?;
            let first = props.property("axis_along_first") == Some("true");
            Part::GantryCarriage {
                facing,
                pinion: directional_axis(facing, first),
            }
        }
        "create:gantry_shaft" => Part::GantryShaft(facing()?),
        "create:mechanical_bearing" => Part::MechanicalBearing(facing()?),
        "create:windmill_bearing" => Part::WindmillBearing(facing()?),
        "create:cart_assembler" => Part::CartAssembler,
        "create:small_bogey" | "create:large_bogey" => Part::Bogey(axis()?),
        // `ChestBlock.TYPE`, whichever mod's chest it is.
        _ => match props.property("type")? {
            "left" => Part::Chest(clockwise(facing()?)),
            "right" => Part::Chest(clockwise(facing()?).opposite()),
            _ => return None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Tags = Tags {
        brittle: false,
        movable_empty_collider: false,
        non_movable: false,
        relocation_not_supported: false,
    };

    fn props(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn allowed_with(name: &str, facts: Facts) -> bool {
        allowed(name, &props(&[]), &facts, &Server::default())
    }

    #[test]
    fn a_block_that_cannot_be_broken_does_not_move() {
        let unbreakable = Facts {
            destroy_speed: Some(-1.0),
            ..Facts::default()
        };
        for name in [
            "minecraft:light",
            "minecraft:barrier",
            "minecraft:bedrock",
            "minecraft:end_portal_frame",
            "minecraft:command_block",
            "minecraft:structure_block",
            "minecraft:jigsaw",
        ] {
            assert!(!allowed_with(name, unbreakable), "{name}");
            assert!(allowed_with(name, Facts::default()), "{name}");
        }
        let stone = Facts {
            destroy_speed: Some(1.5),
            ..Facts::default()
        };
        assert!(allowed_with("minecraft:stone", stone));
        // The chassis comes first: it moves whatever its speed.
        assert!(allowed_with("create:linear_chassis", unbreakable));
        assert!(allowed_with("create:radial_chassis", unbreakable));
        assert!(allowed_with("create:secondary_linear_chassis", unbreakable));
    }

    #[test]
    fn a_tagged_or_unmovable_block_does_not_move() {
        for tags in [
            Tags {
                relocation_not_supported: true,
                ..NONE
            },
            Tags {
                non_movable: true,
                ..NONE
            },
        ] {
            let facts = Facts {
                tags,
                ..Facts::default()
            };
            assert!(!allowed_with("minecraft:stone", facts));
            assert!(!allowed_with("create:mechanical_bearing", facts));
            assert!(allowed_with("create:radial_chassis", facts));
        }
        // `movableSpawners`, `movableAmethyst` default to `NO_PICKUP`; `movableObsidian` and
        // `movableReinforcedDeepslate` to `UNMOVABLE`.
        for name in ["minecraft:spawner", "minecraft:budding_amethyst"] {
            assert!(allowed_with(name, Facts::default()), "{name}");
            assert!(no_pickup(name, &Server::default()), "{name}");
        }
        assert!(!no_pickup("minecraft:stone", &Server::default()));
        for name in [
            "minecraft:obsidian",
            "minecraft:crying_obsidian",
            "minecraft:respawn_anchor",
            "minecraft:reinforced_deepslate",
        ] {
            assert!(!allowed_with(name, Facts::default()), "{name}");
        }
    }

    /// The game says of these that a piston can't push them.
    #[test]
    fn a_setting_moves_what_a_piston_cannot() {
        let facts = Facts {
            push_reaction: Some(PushReaction::Block),
            ..Facts::default()
        };
        let movable = Server {
            movable_obsidian: Movement::Movable,
            movable_reinforced_deepslate: Movement::NoPickup,
            ..Server::default()
        };
        for name in [
            "minecraft:obsidian",
            "minecraft:crying_obsidian",
            "minecraft:respawn_anchor",
            "minecraft:reinforced_deepslate",
        ] {
            assert!(!allowed_with(name, facts), "{name}");
            assert!(allowed(name, &props(&[]), &facts, &movable), "{name}");
        }
        assert!(!allowed("minecraft:stone", &props(&[]), &facts, &movable));
    }

    #[test]
    fn create_s_blocks_answer_their_own_rules_before_the_piston() {
        let block = Facts {
            push_reaction: Some(PushReaction::Block),
            ..Facts::default()
        };
        // `PushReaction.BLOCK`.
        assert!(!allowed_with("create:water_wheel_structure", block));
        assert!(!allowed_with("create:schematic_table", block));
        assert!(!allowed_with("create:crushing_wheel_controller", block));
        // `ITrackBlock`, `StationBlock`.
        assert!(!allowed_with("create:track", Facts::default()));
        assert!(!allowed_with("create:track_station", Facts::default()));
        // Belts and grindstones move whatever pushes.
        assert!(allowed_with("create:belt", block));
        assert!(allowed_with("minecraft:grindstone", block));
        // A piston that isn't moving, or that is.
        assert!(allowed_with(
            "create:mechanical_piston",
            Facts {
                push_reaction: Some(PushReaction::Block),
                ..Facts::default()
            }
        ));
        assert!(allowed(
            "create:mechanical_piston",
            &props(&[("state", "moving")]),
            &Facts::default(),
            &crate::config::Server::default()
        ));
        assert!(allowed_with("create:sticky_mechanical_piston", block));
        for reaction in [
            PushReaction::Normal,
            PushReaction::Destroy,
            PushReaction::PushOnly,
        ] {
            assert!(allowed_with(
                "minecraft:stone",
                Facts {
                    push_reaction: Some(reaction),
                    ..Facts::default()
                }
            ));
        }
        assert!(!allowed_with("create:cart_assembler", block));
    }

    #[test]
    fn a_running_bearing_clock_or_pulley_stays() {
        for name in [
            "create:mechanical_bearing",
            "create:clockwork_bearing",
            "create:rope_pulley",
        ] {
            let running = Facts {
                running: Some(true),
                ..Facts::default()
            };
            let idle = Facts {
                running: Some(false),
                push_reaction: Some(PushReaction::Block),
                ..Facts::default()
            };
            assert!(!allowed_with(name, running), "{name}");
            assert!(
                allowed_with(name, idle),
                "{name}: its piston reaction is not asked"
            );
        }
        // No such block entity there (None): Create asks on, to the piston.
        assert!(!allowed_with(
            "create:rope_pulley",
            Facts {
                push_reaction: Some(PushReaction::Block),
                ..Facts::default()
            }
        ));
        // A windmill bearing is no `MechanicalBearingBlock`, an elevator pulley no `PulleyBlock`.
        let running = Facts {
            running: Some(true),
            ..Facts::default()
        };
        assert!(allowed_with("create:windmill_bearing", running));
        assert!(allowed_with("create:elevator_pulley", running));
        let holding = Facts {
            holding_hinge: true,
            ..Facts::default()
        };
        assert!(!allowed_with("mymod:turret", holding));
        assert!(allowed_with("mymod:turret", Facts::default()));
    }

    #[test]
    fn only_what_needs_moving_moves() {
        let solid = Facts::default();
        let grass = Facts {
            collision_empty: true,
            replaceable: true,
            ..Facts::default()
        };
        let cobweb = Facts {
            tags: Tags {
                movable_empty_collider: true,
                ..NONE
            },
            ..Facts::default()
        };
        assert!(necessary("minecraft:stone", &props(&[]), &solid));
        assert!(!necessary("minecraft:short_grass", &props(&[]), &grass));
        assert!(!necessary(
            "minecraft:short_grass",
            &props(&[]),
            &Facts {
                replaceable: true,
                ..Facts::default()
            }
        ));
        assert!(necessary("minecraft:cobweb", &props(&[]), &cobweb));
        let open = Facts {
            collision_empty: true,
            ..Facts::default()
        };
        assert!(necessary("create:cart_assembler", &props(&[]), &open));
        // Brittle blocks go, tagged or by their class.
        let tagged = Facts {
            tags: Tags {
                brittle: true,
                ..NONE
            },
            ..grass
        };
        assert!(necessary("create:rope", &props(&[]), &tagged));
        assert!(!necessary("create:rope", &props(&[]), &grass));
        assert!(necessary("minecraft:redstone_torch", &props(&[]), &grass));
    }

    #[test]
    fn brittle_blocks_follow_their_classes_and_the_tag() {
        let no = || false;
        let class = |name: &str, pairs: &[(&str, &str)]| brittle(name, &props(pairs), no);
        let minecraft = [
            "minecraft:ladder",
            "minecraft:torch",
            "minecraft:redstone_wall_torch",
            "minecraft:soul_torch",
            "minecraft:oak_sign",
            "minecraft:birch_wall_sign",
            "minecraft:bamboo_hanging_sign",
            "minecraft:stone_pressure_plate",
            "minecraft:polished_blackstone_pressure_plate",
            "minecraft:rail",
            "minecraft:activator_rail",
            "minecraft:repeater",
            "minecraft:comparator",
            "minecraft:redstone_wire",
            "minecraft:red_carpet",
        ];
        for name in minecraft {
            assert!(class(name, &[]), "{name}");
        }
        // `BlockStateProperties.HANGING`.
        for name in ["minecraft:lantern", "minecraft:mangrove_propagule"] {
            assert!(brittle(name, &props(&[("hanging", "false")]), no), "{name}");
        }
        for name in [
            "create:andesite_ladder",
            "create:brass_ladder",
            "create:copper_ladder",
            "create:controller_rail",
            "create:pulse_extender",
            "create:powered_toggle_latch",
            "create:steam_whistle",
            "create:steam_whistle_extension",
            "create:andesite_belt_funnel",
            "create:brass_belt_funnel",
        ] {
            assert!(class(name, &[]), "{name}");
        }
        // `FaceAttachedHorizontalDirectionalBlock`, but the grindstone and the packager link.
        for name in [
            "minecraft:oak_button",
            "minecraft:lever",
            "create:smart_fluid_pipe",
            "create:placard",
            "create:steam_engine",
            "create:clipboard",
            "create:factory_panel",
            "create:analog_lever",
        ] {
            assert!(brittle(name, &props(&[("face", "floor")]), no), "{name}");
        }
        assert!(!brittle(
            "minecraft:grindstone",
            &props(&[("face", "floor")]),
            no
        ));
        assert!(!brittle(
            "create:stock_link",
            &props(&[("face", "floor")]),
            no
        ));
        // The cart assembler is never brittle: a rail that is not, and not tagged either.
        assert!(!brittle("create:cart_assembler", &props(&[]), || true));
        // Not by class: only the tag says.
        for name in [
            "minecraft:stone",
            "minecraft:grindstone",
            "minecraft:flower_pot",
            "minecraft:oak_door",
            "minecraft:red_bed",
            "minecraft:white_banner",
            "minecraft:brain_coral_fan",
            "minecraft:cake",
            "minecraft:vine",
            "minecraft:moss_carpet",
            "minecraft:bell",
            "create:rope",
            "create:pulley_magnet",
            "create:nozzle",
            "create:hand_crank",
            "create:copper_valve_handle",
            "create:redstone_link",
            "create:peculiar_bell",
            "create:andesite_funnel",
            "create:brass_funnel",
            "create:track",
        ] {
            assert!(!class(name, &[]), "{name}");
            assert!(brittle(name, &props(&[]), || true), "{name}");
        }
    }

    #[test]
    fn blocks_hang_on_to_their_support() {
        let sides = |name: &str, pairs: &[(&str, &str)]| attached(name, &props(pairs));
        let (up, down, north, south, west, east) = (
            Dir::Up.bit(),
            Dir::Down.bit(),
            Dir::North.bit(),
            Dir::South.bit(),
            Dir::West.bit(),
            Dir::East.bit(),
        );
        // Ladders and wall mounts hang on to the way they face back on.
        for name in [
            "minecraft:ladder",
            "create:andesite_ladder",
            "minecraft:wall_torch",
            "minecraft:redstone_wall_torch",
            "minecraft:oak_wall_sign",
        ] {
            assert_eq!(sides(name, &[("facing", "north")]), south, "{name}");
        }
        assert_eq!(sides("minecraft:oak_sign", &[("rotation", "8")]), down);
        assert_eq!(sides("minecraft:oak_hanging_sign", &[("rotation", "8")]), 0);
        assert_eq!(
            sides("minecraft:oak_wall_hanging_sign", &[("facing", "north")]),
            0
        );
        // A door's lower half on the floor and its upper half, an upper half on the lower.
        assert_eq!(sides("minecraft:oak_door", &[("half", "lower")]), up | down);
        assert_eq!(sides("minecraft:iron_door", &[("half", "upper")]), down);
        assert_eq!(sides("create:train_door", &[("half", "lower")]), up | down);
        assert_eq!(sides("minecraft:oak_trapdoor", &[("half", "bottom")]), 0);
        assert_eq!(sides("create:train_trapdoor", &[("half", "bottom")]), 0);
        // Bed halves on each other.
        assert_eq!(
            sides("minecraft:red_bed", &[("facing", "east"), ("part", "foot")]),
            east
        );
        assert_eq!(
            sides("minecraft:red_bed", &[("facing", "east"), ("part", "head")]),
            west
        );
        // Create's blocks by their vanilla classes.
        assert_eq!(sides("create:redstone_link", &[("facing", "north")]), south);
        assert_eq!(
            sides("create:mechanical_roller", &[("facing", "north")]),
            south
        );
        assert_eq!(sides("create:hand_crank", &[("facing", "up")]), down);
        assert_eq!(sides("create:lime_valve_handle", &[("facing", "up")]), down);
        assert_eq!(sides("create:nozzle", &[("facing", "north")]), south);
        assert_eq!(
            sides("create:haunted_bell", &[("attachment", "floor")]),
            down
        );
        assert_eq!(
            sides(
                "create:peculiar_bell",
                &[("attachment", "single_wall"), ("facing", "north")]
            ),
            north
        );
        assert_eq!(sides("minecraft:bell", &[("attachment", "ceiling")]), up);
        assert_eq!(sides("create:desk_bell", &[("facing", "north")]), 0);
        // A cart assembler is a rail: on the block below it.
        assert_eq!(
            sides("create:cart_assembler", &[("shape", "north_south")]),
            down
        );
        // Floor blocks.
        for name in [
            "minecraft:stone_pressure_plate",
            "minecraft:flower_pot",
            "minecraft:potted_poppy",
            "minecraft:repeater",
            "minecraft:redstone_wire",
            "minecraft:white_carpet",
            "minecraft:torch",
            "minecraft:rail",
            "create:steam_whistle_extension",
        ] {
            assert_eq!(sides(name, &[]), down, "{name}");
        }
        assert_eq!(
            sides(
                "minecraft:oak_button",
                &[("face", "ceiling"), ("facing", "north")]
            ),
            up
        );
        assert_eq!(
            sides(
                "minecraft:oak_button",
                &[("face", "floor"), ("facing", "north")]
            ),
            down
        );
        assert_eq!(
            sides(
                "minecraft:oak_button",
                &[("face", "wall"), ("facing", "north")]
            ),
            south
        );
        assert_eq!(sides("minecraft:lantern", &[("hanging", "true")]), up);
        assert_eq!(sides("minecraft:lantern", &[("hanging", "false")]), down);
        assert_eq!(sides("create:steam_whistle", &[("wall", "false")]), down);
        assert_eq!(
            sides(
                "create:steam_whistle",
                &[("wall", "true"), ("facing", "north")]
            ),
            north
        );
        // Bogeys hold the blocks at the ends of their axis.
        assert_eq!(sides("create:small_bogey", &[("axis", "x")]), west | east);
        assert_eq!(sides("create:large_bogey", &[("axis", "z")]), north | south);
        assert_eq!(sides("minecraft:stone", &[]), 0);
    }

    #[test]
    fn faces_that_push_nothing() {
        let no = || false;
        let faces = |name: &str, pairs: &[(&str, &str)]| unsupportive(name, &props(pairs), no);
        let all = bits(&Dir::ALL);
        assert_eq!(faces("minecraft:stone", &[]), 0);
        assert_eq!(faces("minecraft:stone", &[("facing", "north")]), 0);
        for name in [
            "create:mechanical_drill",
            "create:mechanical_bearing",
            "create:mechanical_saw",
            "create:portable_storage_interface",
            "create:mechanical_harvester",
            "create:mechanical_plough",
        ] {
            assert_eq!(
                faces(name, &[("facing", "north")]),
                Dir::North.bit(),
                "{name}"
            );
        }
        assert_eq!(faces("create:mechanical_roller", &[("facing", "north")]), 0);
        assert_eq!(faces("create:cart_assembler", &[]), Dir::Down.bit());
        assert_eq!(faces("create:rope_pulley", &[]), Dir::Down.bit());
        assert_eq!(faces("minecraft:white_carpet", &[]), Dir::Up.bit());
        assert_eq!(
            faces("create:piston_extension_pole", &[("facing", "up")]),
            all & !(Dir::Up.bit() | Dir::Down.bit())
        );
        assert_eq!(
            faces("create:mechanical_piston_head", &[("facing", "north")]),
            all & !(Dir::North.bit() | Dir::South.bit())
        );
        assert_eq!(
            faces("create:sticker", &[("facing", "north")]),
            Dir::North.bit()
        );
        assert_eq!(
            faces(
                "create:sticker",
                &[("facing", "north"), ("extended", "true")]
            ),
            0
        );
        // Brittle by the tag: every face. A sliding door is none, whatever the tag says.
        let tagged =
            |name: &str, pairs: &[(&str, &str)]| unsupportive(name, &props(pairs), || true);
        assert_eq!(tagged("minecraft:oak_door", &[("half", "lower")]), all);
        assert_eq!(tagged("create:train_door", &[("half", "lower")]), 0);
        assert_eq!(faces("minecraft:torch", &[]), all);
        assert_eq!(tagged("minecraft:stone", &[]), all);
    }
    #[test]
    fn what_a_block_is_to_the_rules_for_what_it_brings_along() {
        let read = |name: &str, pairs: &[(&str, &str)]| part(name, &props(pairs));
        let up = ("facing", "up");
        let piston = |name: &str, state| read(name, &[up, ("state", state)]);
        let is = |state, sticky| {
            Some(Part::Piston {
                facing: Dir::Up,
                state,
                sticky,
            })
        };
        assert_eq!(
            piston("create:mechanical_piston", "retracted"),
            is(PistonState::Retracted, false)
        );
        assert_eq!(
            piston("create:mechanical_piston", "moving"),
            is(PistonState::Moving, false)
        );
        assert_eq!(
            piston("create:sticky_mechanical_piston", "extended"),
            is(PistonState::Extended, true)
        );
        assert_eq!(
            read("create:piston_extension_pole", &[up]),
            Some(Part::Pole(Axis::Y))
        );
        for (kind, sticky) in [("normal", false), ("sticky", true)] {
            assert_eq!(
                read("create:mechanical_piston_head", &[up, ("type", kind)]),
                Some(Part::Head {
                    facing: Dir::Up,
                    sticky
                })
            );
        }
        for (first, pinion) in [("true", Axis::X), ("false", Axis::Z)] {
            assert_eq!(
                read("create:gantry_carriage", &[up, ("axis_along_first", first)]),
                Some(Part::GantryCarriage {
                    facing: Dir::Up,
                    pinion
                })
            );
        }
        assert_eq!(
            read("create:gantry_shaft", &[up, ("part", "start")]),
            Some(Part::GantryShaft(Dir::Up))
        );
        assert_eq!(
            read("create:mechanical_bearing", &[up]),
            Some(Part::MechanicalBearing(Dir::Up))
        );
        assert_eq!(
            read("create:windmill_bearing", &[up]),
            Some(Part::WindmillBearing(Dir::Up))
        );
        assert_eq!(
            read("create:large_bogey", &[("axis", "z")]),
            Some(Part::Bogey(Axis::Z))
        );
        let chest = |kind| read("somemod:chest", &[("facing", "north"), ("type", kind)]);
        assert_eq!(chest("left"), Some(Part::Chest(Dir::East)));
        assert_eq!(chest("right"), Some(Part::Chest(Dir::West)));
        assert_eq!(chest("single"), None);
        assert_eq!(read("minecraft:stone_slab", &[("type", "top")]), None);
    }
}
