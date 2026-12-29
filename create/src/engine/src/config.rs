//! Create's settings (`AllConfigs`): one table with the name, default, range and comment of each value the port has a rule
//! for, the plain structs that hold them ([`Server`], [`Client`]), and their files as Create writes them.

use crate::Block;

pub mod toml;

use toml::Datum;

/// What a number may be, both ends in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub min: f64,
    pub max: f64,
}

/// `Integer.MIN_VALUE` to `Integer.MAX_VALUE`, and what a switch or a choice has.
const ANY: Range = Range {
    min: i32::MIN as f64,
    max: i32::MAX as f64,
};

/// `ConfigBase.i(current, min, name)`.
const fn from(min: i32) -> Range {
    between(min, i32::MAX)
}

/// `ConfigBase.i(current, min, max, name)`.
const fn between(min: i32, max: i32) -> Range {
    Range {
        min: min as f64,
        max: max as f64,
    }
}

/// `ConfigBase.f(current, min, name)`.
const fn from_f(min: f32) -> Range {
    between_f(min, f32::MAX)
}

/// `ConfigBase.f(current, min, max, name)`.
const fn between_f(min: f32, max: f32) -> Range {
    Range {
        min: min as f64,
        max: max as f64,
    }
}

/// What became of a value of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Put {
    Taken,
    /// Outside its range: the nearest value in it was taken.
    Clamped,
    /// Not a value of its kind: the default stays.
    Refused,
    /// No setting of that name.
    Unknown,
}

/// A kind of value a setting may have.
trait Value: Copy {
    /// The names a choice may have.
    const NAMES: &'static [&'static str] = &[];
    fn datum(self) -> Datum;
    fn take(&mut self, datum: &Datum, range: Range) -> Put;
}

impl Value for bool {
    fn datum(self) -> Datum {
        Datum::Bool(self)
    }

    fn take(&mut self, datum: &Datum, _: Range) -> Put {
        match datum {
            Datum::Bool(v) => *self = *v,
            _ => return Put::Refused,
        }
        Put::Taken
    }
}

/// `v` in `range`, and whether it was already.
fn fit(v: f64, range: Range) -> (f64, Put) {
    let fitting = v.clamp(range.min, range.max);
    let put = if fitting == v {
        Put::Taken
    } else {
        Put::Clamped
    };
    (fitting, put)
}

impl Value for i32 {
    fn datum(self) -> Datum {
        Datum::Int(i64::from(self))
    }

    fn take(&mut self, datum: &Datum, range: Range) -> Put {
        let Datum::Int(v) = *datum else {
            return Put::Refused;
        };
        let (v, put) = fit(v as f64, range);
        *self = v as i32;
        put
    }
}

impl Value for f32 {
    fn datum(self) -> Datum {
        Datum::Float(f64::from(self))
    }

    fn take(&mut self, datum: &Datum, range: Range) -> Put {
        let v = match *datum {
            Datum::Int(v) => v as f64,
            Datum::Float(v) if !v.is_nan() => v,
            _ => return Put::Refused,
        };
        let (v, put) = fit(v, range);
        *self = v as f32;
        put
    }
}

macro_rules! choice {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($(#[$vmeta])* $variant),+ }

        impl Value for $name {
            const NAMES: &'static [&'static str] = &[$($text),+];

            fn datum(self) -> Datum {
                Datum::Text(match self { $(Self::$variant => $text),+ }.into())
            }

            fn take(&mut self, datum: &Datum, _: Range) -> Put {
                match datum {
                    $(Datum::Text(t) if t.eq_ignore_ascii_case($text) => *self = Self::$variant,)+
                    _ => return Put::Refused,
                }
                Put::Taken
            }
        }
    };
}

choice! {
    /// `ContraptionMovementSetting`.
    Movement {
        Movable = "MOVABLE",
        /// Moves, but a cart's structure with it can't be picked up.
        NoPickup = "NO_PICKUP",
        Unmovable = "UNMOVABLE",
    }
}

choice! {
    /// `FluidManipulationBehaviour.BottomlessFluidMode`.
    BottomlessFluids {
        AllowAll = "ALLOW_ALL",
        DenyAll = "DENY_ALL",
        AllowByTag = "ALLOW_BY_TAG",
        DenyByTag = "DENY_BY_TAG",
    }
}

/// A setting as a file has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// The table it stands in (`kinetics.encasedFan`).
    pub section: &'static str,
    pub name: &'static str,
    pub comment: &'static [&'static str],
    pub range: Range,
    /// A choice's names.
    pub names: &'static [&'static str],
    pub value: Datum,
}

macro_rules! table {
    ($(#[$meta:meta])* $name:ident {
        $($section:literal {
            $($field:ident: $ty:ty = $default:expr, $range:expr, $key:literal, [$($comment:literal),* $(,)?];)*
        })*
    }
    $($(#[$emeta:meta])* $extra:ident: $ety:ty,)*) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq)]
        pub struct $name {
            $($(#[doc = concat!("`", $key, "`")] pub $field: $ty,)*)*
            $($(#[$emeta])* pub $extra: $ety,)*
        }

        impl Default for $name {
            fn default() -> Self {
                Self {
                    $($($field: $default,)*)*
                    $($extra: <$ety>::default(),)*
                }
            }
        }

        impl $name {
            /// The values of the table, in the order Create's file has them.
            fn table(&self) -> Vec<Entry> {
                vec![$($(Entry {
                    section: $section,
                    name: $key,
                    comment: &[$($comment),*],
                    range: $range,
                    names: <$ty as Value>::NAMES,
                    value: self.$field.datum(),
                },)*)*]
            }

            fn put_in_table(&mut self, section: &str, name: &str, value: &Datum) -> Put {
                match (section, name) {
                    $($(($section, $key) => self.$field.take(value, $range),)*)*
                    _ => Put::Unknown,
                }
            }
        }
    };
}

table! {
    /// `CServer`: the rules of a server's worlds.
    Server {
        "infrastructure" {
            tickrate_sync_timer: i32 = 20, from(5), "tickrateSyncTimer", [
                "[in Ticks]",
                "The amount of time a server waits before sending out tickrate synchronization packets.",
                "These packets help animations to be more accurate when tps is below 20.",
            ];
        }
        "recipes" {
            bulk_pressing: bool = false, ANY, "bulkPressing", [
                "Allow the Mechanical Press to process entire stacks at a time.",
            ];
            bulk_cutting: bool = false, ANY, "bulkCutting", [
                "Allow the Mechanical Saw to process entire stacks at a time.",
            ];
            allow_brewing_in_mixer: bool = true, ANY, "allowBrewingInMixer", [
                "Allow supported potions to be brewed by a Mechanical Mixer + Basin.",
            ];
            allow_shapeless_in_mixer: bool = true, ANY, "allowShapelessInMixer", [
                "Allow any shapeless crafting recipes to be processed by a Mechanical Mixer + Basin.",
            ];
            allow_shaped_square_in_press: bool = true, ANY, "allowShapedSquareInPress", [
                "Allow any single-ingredient 2x2 or 3x3 crafting recipes to be processed by a Mechanical Press + Basin.",
            ];
            allow_regular_crafting_in_crafter: bool = true, ANY, "allowRegularCraftingInCrafter", [
                "Allow any standard crafting recipes to be processed by Mechanical Crafters.",
            ];
            max_firework_ingredients_in_crafter: i32 = 9, from(1), "maxFireworkIngredientsInCrafter", [
                "The Maximum amount of ingredients that can be used to craft Firework Rockets using Mechanical Crafters.",
            ];
            allow_stonecutting_on_saw: bool = true, ANY, "allowStonecuttingOnSaw", [
                "Allow any stonecutting recipes to be processed by a Mechanical Saw.",
            ];
            light_source_count_for_refined_radiance: i32 = 10, from(1), "lightSourceCountForRefinedRadiance", [
                "The amount of Light sources destroyed before Chromatic Compound turns into Refined Radiance.",
            ];
            enable_refined_radiance_recipe: bool = true, ANY, "enableRefinedRadianceRecipe", [
                "Allow the standard in-world Refined Radiance recipes.",
            ];
            enable_shadow_steel_recipe: bool = true, ANY, "enableShadowSteelRecipe", [
                "Allow the standard in-world Shadow Steel recipe.",
            ];
        }
        "kinetics" {
            disable_stress: bool = false, ANY, "disableStress", ["Disable the Stress mechanic altogether."];
            max_belt_length: i32 = 20, from(5), "maxBeltLength", ["Maximum length in blocks of mechanical belts."];
            max_chain_conveyor_length: i32 = 32, from(5), "maxChainConveyorLength", [
                "Maximum length in blocks of chain conveyor connections.",
            ];
            max_chain_conveyor_connections: i32 = 4, from(1), "maxChainConveyorConnections", [
                "Maximum amount of connections each chain conveyor can have.",
            ];
            crushing_damage: i32 = 4, from(0), "crushingDamage", ["Damage dealt by active Crushing Wheels."];
            max_rotation_speed: i32 = 256, from(64), "maxRotationSpeed", [
                "[in Revolutions per Minute]",
                "Maximum allowed rotation speed for any Kinetic Block.",
            ];
            kinetic_validation_frequency: i32 = 60, from(5), "kineticValidationFrequency", [
                "Game ticks between Kinetic Blocks checking whether their source is still valid.",
            ];
            crank_hunger_multiplier: f32 = 0.01, between_f(0.0, 1.0), "crankHungerMultiplier", [
                "multiplier used for calculating exhaustion from speed when a crank is turned.",
            ];
            minimum_windmill_sails: i32 = 8, from(0), "minimumWindmillSails", [
                "Amount of sail-type blocks required for a windmill to assemble successfully.",
            ];
            windmill_sails_per_rpm: i32 = 8, from(1), "windmillSailsPerRPM", [
                "Number of sail-type blocks required to increase windmill speed by 1RPM.",
            ];
            max_ejector_distance: i32 = 32, from(0), "maxEjectorDistance", [
                "Max Distance in blocks a Weighted Ejector can throw",
            ];
            ejector_scan_interval: i32 = 120, from(10), "ejectorScanInterval", [
                "Time in ticks until the next item launched by an ejector scans blocks for potential collisions",
            ];
        }
        "kinetics.encasedFan" {
            fan_push_distance: i32 = 20, from(5), "fanPushDistance", [
                "Maximum distance in blocks Fans can push entities.",
            ];
            fan_pull_distance: i32 = 20, from(5), "fanPullDistance", [
                "Maximum distance in blocks from where Fans can pull entities.",
            ];
            fan_block_check_rate: i32 = 30, from(10), "fanBlockCheckRate", [
                "Game ticks between Fans checking for anything blocking their air flow.",
            ];
            fan_rotation_argmax: i32 = 256, from(64), "fanRotationArgmax", [
                "[in Revolutions per Minute]",
                "Rotation speed at which the maximum stats of fans are reached.",
            ];
            fan_processing_time: i32 = 150, from(0), "fanProcessingTime", [
                "Game ticks required for a Fan-based processing recipe to take effect.",
            ];
        }
        "kinetics.contraptions" {
            max_blocks_moved: i32 = 2048, from(1), "maxBlocksMoved", [
                "Maximum amount of blocks in a structure movable by Pistons, Bearings or other means.",
            ];
            max_chassis_range: i32 = 16, from(1), "maxChassisRange", ["Maximum value of a chassis attachment range."];
            max_piston_poles: i32 = 64, from(1), "maxPistonPoles", [
                "Maximum amount of extension poles behind a Mechanical Piston.",
            ];
            max_rope_length: i32 = 384, from(1), "maxRopeLength", ["Max length of rope available off a Rope Pulley."];
            max_cart_coupling_length: i32 = 32, from(1), "maxCartCouplingLength", [
                "Maximum allowed distance of two coupled minecarts.",
            ];
            roller_fill_depth: i32 = 12, from(1), "rollerFillDepth", [
                "Maximum depth of blocks filled in using a Mechanical Roller.",
            ];
            survival_contraption_pickup: bool = true, ANY, "survivalContraptionPickup", [
                "Whether minecart contraptions can be picked up in survival mode.",
            ];
            movable_spawners: Movement = Movement::NoPickup, ANY, "movableSpawners", [
                "Configure how Spawner blocks can be moved by contraptions.",
            ];
            amethyst_movement: Movement = Movement::NoPickup, ANY, "amethystMovement", [
                "Configure how Budding Amethyst can be moved by contraptions.",
            ];
            movable_obsidian: Movement = Movement::Unmovable, ANY, "movableObsidian", [
                "Configure how Obsidian blocks can be moved by contraptions.",
            ];
            movable_reinforced_deepslate: Movement = Movement::Unmovable, ANY, "movableReinforcedDeepslate", [
                "Configure how Reinforced Deepslate blocks can be moved by contraptions.",
            ];
            move_items_to_storage: bool = true, ANY, "moveItemsToStorage", [
                "Whether items mined or harvested by contraptions should be placed in their mounted storage.",
            ];
            harvest_partially_grown: bool = false, ANY, "harvestPartiallyGrown", [
                "Whether harvesters should break crops that aren't fully grown.",
            ];
            harvester_replants: bool = true, ANY, "harvesterReplants", [
                "Whether harvesters should replant crops after harvesting.",
            ];
            minecart_contraption_in_containers: bool = false, ANY, "minecartContraptionInContainers", [
                "Whether minecart contraptions can be placed into container items.",
            ];
            stabilise_stable_contraptions: bool = false, ANY, "stabiliseStableContraptions", [
                "Whether stabilised bearings create a separated entity even on non-rotating contraptions.",
                "[Technical]",
            ];
            no_drop_when_contraption_replace_blocks: bool = false, ANY, "noDropWhenContraptionReplaceBlocks", [
                "Whether to prevent block dropping when contraption is placed inside in-world blocks.",
            ];
        }
        "kinetics.stats" {
            medium_speed: f32 = 30.0, between_f(0.0, 4096.0), "mediumSpeed", [
                "[in Revolutions per Minute]",
                "Minimum speed of rotation to be considered 'medium'",
            ];
            fast_speed: f32 = 100.0, between_f(0.0, 65535.0), "fastSpeed", [
                "[in Revolutions per Minute]",
                "Minimum speed of rotation to be considered 'fast'",
            ];
            medium_stress_impact: f32 = 4.0, between_f(0.0, 4096.0), "mediumStressImpact", [
                "[in Stress Units]",
                "Minimum stress impact to be considered 'medium'",
            ];
            high_stress_impact: f32 = 8.0, between_f(0.0, 65535.0), "highStressImpact", [
                "[in Stress Units]",
                "Minimum stress impact to be considered 'high'",
            ];
            medium_capacity: f32 = 256.0, between_f(0.0, 4096.0), "mediumCapacity", [
                "[in Stress Units]",
                "Minimum added Capacity by sources to be considered 'medium'",
            ];
            high_capacity: f32 = 1024.0, between_f(0.0, 65535.0), "highCapacity", [
                "[in Stress Units]",
                "Minimum added Capacity by sources to be considered 'high'",
            ];
        }
        "fluids" {
            fluid_tank_capacity: i32 = 8, from(1), "fluidTankCapacity", [
                "[in Buckets]",
                "The amount of liquid a tank can hold per block.",
            ];
            fluid_tank_max_height: i32 = 32, from(1), "fluidTankMaxHeight", [
                "[in Blocks]",
                "The maximum height a fluid tank can reach.",
            ];
            mechanical_pump_range: i32 = 16, from(1), "mechanicalPumpRange", [
                "[in Blocks]",
                "The maximum distance a mechanical pump can push or pull liquids on either side.",
            ];
            hose_pulley_range: i32 = 128, from(1), "hosePulleyRange", [
                "[in Blocks]",
                "The maximum distance a hose pulley can draw fluid blocks from.",
            ];
            hose_pulley_block_threshold: i32 = 10000, from(-1), "hosePulleyBlockThreshold", [
                "[in Blocks]",
                "[-1 to disable this behaviour]",
                "The minimum amount of fluid blocks the hose pulley needs to find before deeming it an infinite source.",
            ];
            fill_infinite: bool = false, ANY, "fillInfinite", [
                "Whether hose pulleys should continue filling up above-threshold sources.",
            ];
            bottomless_fluid_mode: BottomlessFluids = BottomlessFluids::AllowByTag, ANY, "bottomlessFluidMode", [
                "Configure which fluids can be drained infinitely.",
            ];
            fluid_fill_place_fluid_source_blocks: bool = true, ANY, "fluidFillPlaceFluidSourceBlocks", [
                "Whether hose pulleys should be allowed to place fluid sources.",
            ];
            pipes_place_fluid_source_blocks: bool = true, ANY, "pipesPlaceFluidSourceBlocks", [
                "Whether open-ended pipes should be allowed to place fluid sources.",
            ];
        }
        "logistics" {
            default_extraction_timer: i32 = 8, from(1), "defaultExtractionTimer", [
                "The amount of ticks a funnel waits between item transferrals, when it is not re-activated by redstone.",
            ];
            psi_timeout: i32 = 60, from(1), "psiTimeout", [
                "The amount of ticks a portable storage interface waits for transfers until letting contraptions move along.",
            ];
            mechanical_arm_range: i32 = 5, from(1), "mechanicalArmRange", [
                "Maximum distance in blocks a Mechanical Arm can reach across.",
            ];
            package_port_range: i32 = 5, from(1), "packagePortRange", [
                "Maximum distance in blocks a Package Port can be placed at from its target.",
            ];
            link_range: i32 = 256, from(1), "linkRange", [
                "Maximum possible range in blocks of redstone link connections.",
            ];
            display_link_range: i32 = 64, from(1), "displayLinkRange", [
                "Maximum possible distance in blocks between display links and their target.",
            ];
            chain_conveyor_capacity: i32 = 20, from(1), "chainConveyorCapacity", [
                "The amount of packages a chain conveyor can carry at a time.",
            ];
            brass_tunnel_timer: i32 = 10, between(1, 10), "brassTunnelTimer", [
                "The amount of ticks a brass tunnel waits between distributions.",
            ];
            factory_gauge_timer: i32 = 100, from(5), "factoryGaugeTimer", [
                "The amount of ticks a factory gauge waits between requests.",
            ];
            seat_hostile_mobs: bool = true, ANY, "seatHostileMobs", [
                "Whether hostile mobs walking near a seat will start riding it.",
            ];
        }
        "schematics" {
            creative_print_includes_air: bool = false, ANY, "creativePrintIncludesAir", [
                "Whether placing a Schematic directly in Creative Mode should replace world blocks with Air",
            ];
            max_schematics: i32 = 10, from(1), "maxSchematics", [
                "The amount of Schematics a player can upload until previous ones are overwritten.",
            ];
            max_total_schematic_size: i32 = 256, from(16), "maxTotalSchematicSize", [
                "[in KiloBytes]",
                "The maximum allowed file size of uploaded Schematics.",
            ];
            max_schematic_packet_size: i32 = 1024, between(256, 32767), "maxSchematicPacketSize", [
                "[in Bytes]",
                "The maximum packet size uploaded Schematics are split into.",
            ];
            schematic_idle_timeout: i32 = 600, from(100), "schematicIdleTimeout", [
                "Amount of game ticks without new packets arriving until an active schematic upload process is discarded.",
            ];
        }
        "schematics.schematicannon" {
            schematicannon_delay: i32 = 10, from(1), "schematicannonDelay", [
                "Amount of game ticks between shots of the cannon. Higher => Slower",
            ];
            schematicannon_shots_per_gunpowder: i32 = 400, from(1), "schematicannonShotsPerGunpowder", [
                "Amount of blocks a Schematicannon can print per Gunpowder item provided.",
            ];
        }
        "equipment" {
            max_symmetry_wand_range: i32 = 50, from(10), "maxSymmetryWandRange", [
                "The Maximum Distance to an active mirror for the symmetry wand to trigger.",
            ];
            placement_assist_range: i32 = 12, from(3), "placementAssistRange", [
                "The Maximum Distance a Block placed by Create's placement assist will have to its interaction point.",
            ];
            toolbox_range: i32 = 10, from(1), "toolboxRange", [
                "The Maximum Distance at which a Toolbox can interact with Players' Inventories.",
            ];
            air_in_backtank: i32 = 900, from(1), "airInBacktank", [
                "The Maximum volume of Air that can be stored in a backtank = Seconds of underwater breathing",
            ];
            enchanted_backtank_capacity: i32 = 300, from(1), "enchantedBacktankCapacity", [
                "The volume of Air added by each level of the backtanks Capacity Enchantment",
            ];
            max_extendo_grip_actions: i32 = 1000, from(0), "maxExtendoGripActions", [
                "Amount of free Extendo Grip actions provided by one filled Copper Backtank. Set to 0 makes Extendo Grips unbreakable",
            ];
            max_potato_cannon_shots: i32 = 200, from(0), "maxPotatoCannonShots", [
                "Amount of free Potato Cannon shots provided by one filled Copper Backtank. Set to 0 makes Potato Cannons unbreakable",
            ];
        }
        "trains" {
            trains_cause_damage: bool = true, ANY, "trainsCauseDamage", [
                "Whether moving Trains can hurt colliding mobs and players.",
            ];
            max_track_placement_length: i32 = 32, between(16, 128), "maxTrackPlacementLength", [
                "Maximum length of track that can be placed as one batch or turn.",
            ];
            max_assembly_length: i32 = 128, between(5, 512), "maxAssemblyLength", [
                "Maximum length of a Train Stations' assembly track.",
            ];
            max_bogey_count: i32 = 20, between(1, 200), "maxBogeyCount", [
                "Maximum amount of bogeys assembled as a single Train.",
            ];
            manual_train_speed_modifier: f32 = 0.75, from_f(0.0), "manualTrainSpeedModifier", [
                "Relative speed of a manually controlled Train compared to a Scheduled one.",
            ];
        }
        "trains.trainStats" {
            train_top_speed: f32 = 28.0, from_f(0.0), "trainTopSpeed", [
                "[in Blocks/Second]",
                "The top speed of any assembled Train.",
            ];
            train_turning_top_speed: f32 = 14.0, from_f(0.0), "trainTurningTopSpeed", [
                "[in Blocks/Second]",
                "The top speed of Trains during a turn.",
            ];
            train_acceleration: f32 = 3.0, from_f(0.0), "trainAcceleration", [
                "[in Blocks/Second²]",
                "The acceleration of any assembled Train.",
            ];
        }
        "trains.poweredTrainStats" {
            powered_train_top_speed: f32 = 40.0, from_f(0.0), "poweredTrainTopSpeed", [
                "[in Blocks/Second]",
                "The top speed of powered Trains.",
            ];
            powered_train_turning_top_speed: f32 = 20.0, from_f(0.0), "poweredTrainTurningTopSpeed", [
                "[in Blocks/Second]",
                "The top speed of powered Trains during a turn.",
            ];
            powered_train_acceleration: f32 = 3.0, from_f(0.0), "poweredTrainAcceleration", [
                "[in Blocks/Second²]",
                "The acceleration of powered Trains.",
            ];
        }
        "worldgen" {
            disable_world_gen: bool = false, ANY, "disableWorldGen", [
                "Prevents all worldgen added by Create from taking effect",
            ];
        }
    }
    /// `CKinetics.stressValues`.
    stress: Stress,
}

table! {
    /// `CClient`: what a player chooses for their own game.
    Client {
        "client" {
            enable_tooltips: bool = true, ANY, "enableTooltips", [
                "Show item descriptions on Shift and controls on Ctrl.",
            ];
            enable_overstressed_tooltip: bool = true, ANY, "enableOverstressedTooltip", [
                "Display a tooltip when looking at overstressed components.",
            ];
            fan_particle_density: f32 = 0.5, between_f(0.0, 1.0), "fanParticleDensity", [
                "Higher density means more spawned particles.",
            ];
            filter_item_render_distance: f32 = 10.0, from_f(1.0), "filterItemRenderDistance", [
                "[in Blocks]",
                "Maximum Distance to the player at which items in Blocks' filter slots will be displayed",
            ];
            main_menu_config_button_row: i32 = 2, between(0, 4), "mainMenuConfigButtonRow", [
                "Choose the menu row that the Create config button appears on in the main menu",
                "Set to 0 to disable the button altogether",
            ];
            main_menu_config_button_offset_x: i32 = -4, ANY, "mainMenuConfigButtonOffsetX", [
                "Offset the Create config button in the main menu by this many pixels on the X axis",
                "The sign (-/+) of this value determines what side of the row the button appears on (left/right)",
            ];
            ingame_menu_config_button_row: i32 = 3, between(0, 5), "ingameMenuConfigButtonRow", [
                "Choose the menu row that the Create config button appears on in the in-game menu",
                "Set to 0 to disable the button altogether",
            ];
            ingame_menu_config_button_offset_x: i32 = -4, ANY, "ingameMenuConfigButtonOffsetX", [
                "Offset the Create config button in the in-game menu by this many pixels on the X axis",
                "The sign (-/+) of this value determines what side of the row the button appears on (left/right)",
            ];
            rotate_when_seated: bool = true, ANY, "rotateWhenSeated", [
                "Disable to prevent being rotated while seated on a Moving Contraption",
            ];
        }
        "client.goggleOverlay" {
            overlay_offset_x: i32 = 20, ANY, "overlayOffsetX", [
                "Offset the overlay from goggle- and hover- information by this many pixels on the respective axis; Use /create overlay",
            ];
            overlay_offset_y: i32 = 0, ANY, "overlayOffsetY", [
                "Offset the overlay from goggle- and hover- information by this many pixels on the respective axis; Use /create overlay",
            ];
            custom_colors_overlay: bool = false, ANY, "customColorsOverlay", [
                "Enable this to use your custom colors for the Goggle- and Hover- Overlay",
            ];
            custom_background_overlay: i32 = 0xf010_0010_u32 as i32, ANY, "customBackgroundOverlay", [
                "The custom background color to use for the Goggle- and Hover- Overlays, if enabled",
                "[in Hex: #AaRrGgBb]",
                "[@cui:IntDisplay:#]",
            ];
            custom_border_top_overlay: i32 = 0x5050_00ff, ANY, "customBorderTopOverlay", [
                "The custom top color of the border gradient to use for the Goggle- and Hover- Overlays, if enabled",
                "[in Hex: #AaRrGgBb]",
                "[@cui:IntDisplay:#]",
            ];
            custom_border_bot_overlay: i32 = 0x5028_007f, ANY, "customBorderBotOverlay", [
                "The custom bot color of the border gradient to use for the Goggle- and Hover- Overlays, if enabled",
                "[in Hex: #AaRrGgBb]",
                "[@cui:IntDisplay:#]",
            ];
        }
        "client.sound" {
            enable_ambient_sounds: bool = true, ANY, "enableAmbientSounds", ["Make cogs rumble and machines clatter."];
            ambient_volume_cap: f32 = 0.1, between_f(0.0, 1.0), "ambientVolumeCap", [
                "Maximum volume modifier of Ambient noise",
            ];
        }
        "client.trains" {
            mounted_zoom_multiplier: f32 = 3.0, from_f(0.0), "mountedZoomMultiplier", [
                "How far away the Camera should zoom when seated on a train",
            ];
        }
    }
}

/// The comment over each table.
const SECTIONS: &[(&str, &[&str])] = &[
    ("infrastructure", &["The Backbone of Create"]),
    (
        "recipes",
        &["Packmakers' control panel for internal recipe compat"],
    ),
    (
        "kinetics",
        &["Parameters and abilities of Create's kinetic mechanisms"],
    ),
    ("kinetics.encasedFan", &["Encased Fan"]),
    ("kinetics.contraptions", &["Moving Contraptions"]),
    (
        "kinetics.stats",
        &["Configure speed/capacity levels for requirements and indicators."],
    ),
    (
        STRESS_SECTION,
        &["Fine tune the kinetic stats of individual components"],
    ),
    (
        IMPACT_SECTION,
        &[
            "[in Stress Units]",
            "Configure the individual stress impact of mechanical blocks. Note that this cost is doubled for every speed increase it receives.",
        ],
    ),
    (
        CAPACITY_SECTION,
        &[
            "[in Stress Units]",
            "Configure how much stress a source can accommodate for.",
        ],
    ),
    ("fluids", &["Create's liquid manipulation tools"]),
    ("logistics", &["Tweaks for logistical components"]),
    ("schematics", &["Everything related to Schematic tools"]),
    ("schematics.schematicannon", &["Schematicannon"]),
    ("equipment", &["Equipment and gadgets added by Create"]),
    ("trains", &["Create's builtin Railway systems"]),
    ("trains.trainStats", &["Standard Trains"]),
    ("trains.poweredTrainStats", &["Powered Trains"]),
    ("worldgen", &["Modify Create's impact on your terrain"]),
    (
        "client",
        &[
            "Client-only settings - If you're looking for general settings, look inside your worlds serverconfig folder!",
        ],
    ),
    ("client.goggleOverlay", &["Settings for the Goggle Overlay"]),
    ("client.sound", &["Sound settings"]),
    ("client.trains", &["Railway related settings"]),
];

const STRESS_SECTION: &str = "kinetics.stressValues.v2";
const IMPACT_SECTION: &str = "kinetics.stressValues.v2.impact";
const CAPACITY_SECTION: &str = "kinetics.stressValues.v2.capacity";

/// `CStress`: the stress each block costs and each source carries, per RPM.
#[derive(Clone, Debug, PartialEq)]
pub struct Stress {
    impact: Vec<f32>,
    capacity: Vec<f32>,
}

impl Default for Stress {
    fn default() -> Self {
        Stress {
            impact: Block::IMPACT.to_vec(),
            capacity: Block::CAPACITY.to_vec(),
        }
    }
}

impl Stress {
    /// `BlockStressValues.getImpact`.
    pub fn impact(&self, block: Block) -> f32 {
        self.impact[block as usize]
    }

    /// `BlockStressValues.getCapacity`.
    pub fn capacity(&self, block: Block) -> f32 {
        self.capacity[block as usize]
    }

    fn table(&self) -> impl Iterator<Item = Entry> + '_ {
        let entry = |section, block: Block, value: f32| Entry {
            section,
            name: block.name(),
            comment: &[],
            range: STRESS_RANGE,
            names: &[],
            value: value.datum(),
        };
        let impacts = Block::IMPACT_SET.map(|b| entry(IMPACT_SECTION, b, self.impact(b)));
        let capacities = Block::CAPACITY_SET.map(|b| entry(CAPACITY_SECTION, b, self.capacity(b)));
        impacts.into_iter().chain(capacities)
    }

    fn put(&mut self, section: &str, name: &str, value: &Datum) -> Put {
        let (set, values): (&[Block], _) = match section {
            IMPACT_SECTION => (&Block::IMPACT_SET, &mut self.impact),
            CAPACITY_SECTION => (&Block::CAPACITY_SET, &mut self.capacity),
            _ => return Put::Unknown,
        };
        match Block::from_name(name).filter(|b| set.contains(b)) {
            Some(b) => values[b as usize].take(value, STRESS_RANGE),
            None => Put::Unknown,
        }
    }
}

/// Create sets no range. A stress below 0 would give a network more than its sources do.
const STRESS_RANGE: Range = from_f(0.0);

/// What a file said that wasn't taken as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// A line that is no TOML the reader knows, from 1.
    Line(usize),
    /// Outside the range; the nearest value in it is used.
    Clamped(String),
    /// Not of the setting's kind; the default is used.
    Refused(String),
    /// Names no setting of the port's.
    Unknown(String),
}

/// One value to set, by the table it stands in and its name.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub section: String,
    pub name: String,
    pub value: Datum,
}

/// More bytes than all settings together take.
const MOST_ASKED: usize = 32 << 10;

/// The changes a player's client asks its server for, as [`write_changes`] writes them. None if any of it can't be read.
pub fn read_changes(bytes: &[u8]) -> Option<Vec<Change>> {
    if bytes.len() > MOST_ASKED {
        return None;
    }
    let lines = toml::read(std::str::from_utf8(bytes).ok()?).into_iter();
    let change = |(section, name, value)| Change {
        section,
        name,
        value,
    };
    lines.map(|l| l.ok().map(change)).collect()
}

pub fn write_changes(changes: &[Change]) -> String {
    let line = |c: &Change| format!("[{}]\n{} = {}\n", c.section, c.name, c.value);
    changes.iter().map(line).collect()
}

/// A set of settings with a file of its own.
pub trait Settings: Default + Clone {
    /// All of them, in the file's order.
    fn entries(&self) -> Vec<Entry>;

    /// Sets the one named `name` in table `section`.
    fn put(&mut self, section: &str, name: &str, value: &Datum) -> Put;

    /// Reads a file: what it doesn't have, or has wrong, is as in Create's defaults.
    fn read(text: &str) -> (Self, Vec<Trouble>) {
        let mut settings = Self::default();
        let mut trouble = Vec::new();
        for line in toml::read(text) {
            let (section, name, value) = match line {
                Ok(l) => l,
                Err(n) => {
                    trouble.push(Trouble::Line(n));
                    continue;
                }
            };
            let named = || match section.as_str() {
                "" => name.clone(),
                s => format!("{s}.{name}"),
            };
            match settings.put(&section, &name, &value) {
                Put::Taken => {}
                Put::Clamped => trouble.push(Trouble::Clamped(named())),
                Put::Refused => trouble.push(Trouble::Refused(named())),
                Put::Unknown => trouble.push(Trouble::Unknown(named())),
            }
        }
        (settings, trouble)
    }

    /// The whole file with its comments, as Create writes it.
    fn file(&self) -> String {
        let default = Self::default().entries();
        let mut out = String::new();
        let mut section = "";
        for (e, default) in self.entries().iter().zip(default) {
            if e.section != section {
                toml::open_section(&mut out, section, e.section, |s| {
                    let found = SECTIONS.iter().find(|(name, _)| *name == s);
                    found.map_or(&[], |(_, comment)| comment)
                });
                section = e.section;
            }
            toml::write_entry(&mut out, "", e, &default.value);
        }
        out
    }

    /// The settings that aren't at Create's default, for [`Settings::read`]; empty when all are.
    fn changes(&self) -> String {
        let all = self.entries().into_iter().zip(Self::default().entries());
        let changed = all.filter(|(e, default)| e.value != default.value);
        let change = |(e, _): (Entry, Entry)| Change {
            section: e.section.into(),
            name: e.name.into(),
            value: e.value,
        };
        write_changes(&changed.map(change).collect::<Vec<_>>())
    }

    /// `ServerboundConfigPacket.handle`: these settings with `changes`. One that names no setting, is of the wrong kind or
    /// outside the range is refused, not brought into it, and with it all of them; its name is the error.
    fn changed(&self, changes: &[Change]) -> Result<Self, String> {
        let mut new = self.clone();
        for c in changes {
            if new.put(&c.section, &c.name, &c.value) != Put::Taken {
                return Err(format!("{}.{}", c.section, c.name));
            }
        }
        Ok(new)
    }

    /// The text of a file with these settings' values for `changes`; all else in it stays as its owner wrote it.
    fn write_into(&self, text: &str, changes: &[Change]) -> String {
        let mut text = text.to_owned();
        for (e, default) in self.entries().iter().zip(Self::default().entries()) {
            if changes
                .iter()
                .any(|c| c.section == e.section && c.name == e.name)
            {
                text = toml::set(&text, e, &default.value);
            }
        }
        text
    }
}

impl Settings for Server {
    fn entries(&self) -> Vec<Entry> {
        let mut all = self.table();
        let after = all.iter().rposition(|e| e.section == "kinetics.stats");
        let at = after.map_or(all.len(), |i| i + 1);
        all.splice(at..at, self.stress.table());
        all
    }

    fn put(&mut self, section: &str, name: &str, value: &Datum) -> Put {
        match self.put_in_table(section, name, value) {
            Put::Unknown => self.stress.put(section, name, value),
            put => put,
        }
    }
}

impl Settings for Client {
    fn entries(&self) -> Vec<Entry> {
        self.table()
    }

    fn put(&mut self, section: &str, name: &str, value: &Datum) -> Put {
        self.put_in_table(section, name, value)
    }
}

#[cfg(test)]
mod tests;
