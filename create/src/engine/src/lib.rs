//! Create 6.0.11's rules, translated from its MIT Java into plain Rust with no game types,
//! so every rule is unit-tested here and the game glue (`runtime.rs`) stays thin.

pub mod actors;
pub mod arm;
pub mod basin;
pub mod basin_drops;
pub mod basin_operator;
pub mod bearing;
pub mod belt;
pub mod belt_connector;
pub mod belt_slicer;
pub mod bezier;
pub mod big_outline;
pub mod block_entity;
mod block_entity_order;
pub mod block_item;
pub mod block_use;
pub mod blueprint;
pub mod board;
pub mod burner;
pub mod camera_angle;
pub mod cardboard;
pub mod cart;
pub mod chain;
pub mod chain_conveyor;
pub mod chain_preview;
pub mod chain_riding;
pub mod chase;
pub mod chassis_display;
pub mod chute;
pub mod client;
pub mod clipboard;
pub mod clock;
pub mod collider;
pub mod comparator;
pub mod config;
pub mod contact;
pub mod contraption;
pub mod controller;
pub mod copycat;
pub mod coupling;
pub mod cracks;
pub mod crafter;
pub mod crafter_input;
pub mod creative;
pub mod crusher;
pub mod cuckoo;
pub mod dangle;
pub mod debug_info;
pub mod decor;
pub mod deployer;
pub mod depot;
pub mod diode;
pub mod display;
pub mod door;
pub mod drain;
pub mod drill;
pub mod drops;
pub mod dye;
pub mod ejector;
pub mod elevator;
pub mod equipment;
pub mod factory;
pub mod fan;
pub mod filter;
pub mod filter_box;
pub mod fluid_handler;
pub mod fluids;
pub mod funnel;
pub mod gadget;
pub mod gantry;
pub mod gauge;
pub mod generated;
pub mod ghost_menu;
pub mod glue;
pub mod graph;
pub mod gzip;
pub mod hats;
pub mod hose;
pub mod hover;
pub mod item_use_overrides;
pub mod joined;
pub mod journal;
pub mod kept;
pub mod kinetics;
pub mod ladder;
pub mod lamp;
pub mod language;
pub mod latch;
pub mod legacy;
pub mod lever;
pub mod lifts;
pub mod link;
pub mod linked;
pub mod lost_hands;
pub mod machine_fx;
pub mod math;
pub mod mounted;
pub mod mounted_dispense;
pub mod mounted_fluids;
pub mod mounted_menu;
pub mod movement_checks;
pub mod moving_use;
pub mod name;
pub mod nbt_parts;
pub mod network;
pub mod nozzle;
pub mod nugget;
pub mod observe;
pub mod open_end;
pub mod outline;
pub mod package;
pub mod package_entity;
pub mod packager;
pub mod parts;
pub mod pick;
pub mod pillar;
pub mod pipe_stream;
pub mod piston;
pub mod place;
pub mod placement_helpers;
pub mod plumbing;
pub mod port;
pub mod portal;
pub mod pos;
pub mod postbox;
pub mod potato;
pub mod potion;
pub mod press;
pub mod printed;
pub mod processing;
pub mod psi;
pub mod pulley;
pub mod radial_wrench;
pub mod rail;
pub mod rejoin;
pub mod runtime_data;
pub mod sane;
pub mod saw;
pub mod schedule;
pub mod scheduled;
pub mod schematic;
pub mod schematic_capture;
pub mod schematic_copies;
pub mod schematic_file;
pub mod schematic_java;
pub mod schematic_upload;
pub mod schematicannon;
pub mod scroll_input;
pub mod seat;
pub mod seated_view;
pub mod sequenced;
pub mod sequencer;
pub mod server_speed;
pub mod settings_screen;
pub mod shapes;
pub mod soul;
pub mod sound;
pub mod special_crafting;
pub mod spout;
pub mod states;
pub mod station_map;
pub mod steam;
pub mod sticker;
pub mod stock;
pub mod structure_log;
pub mod symmetry;
pub mod tank;
pub mod told;
pub mod toolbox;
pub mod track;
pub mod track_curves;
pub mod track_preview;
pub mod track_render;
pub mod track_target;
pub mod train_changes;
pub mod train_controls;
pub mod train_hud;
pub mod trains;
pub mod tree;
pub mod tunnel;
pub mod turntable;
pub mod valve;
pub mod vault;
pub mod waterwheel;
pub mod weak_power;
pub mod whistle;
pub mod world;
pub mod worldshaper;
pub mod wrench;

pub use generated::Block;

#[cfg(test)]
mod tests {
    use super::Block;

    #[test]
    fn block_names_round_trip_in_registry_order() {
        assert!(
            Block::NAMES.windows(2).all(|w| w[0] < w[1]),
            "sorted as Horizon registers them"
        );
        assert_eq!(Block::from_name("shaft"), Some(Block::Shaft));
        assert_eq!(Block::Shaft.name(), "shaft");
        assert_eq!(Block::from_name("not_a_block"), None);
    }

    #[test]
    fn stress_values_come_from_create_s_registrations() {
        // AllBlocks.java: CREATIVE_MOTOR setCapacity(16384.0), MECHANICAL_PRESS setImpact(8.0),
        // SHAFT setNoImpact(), WATER_WHEEL setCapacity(32).
        assert_eq!(Block::CreativeMotor.capacity(), 16384.0);
        assert_eq!(Block::MechanicalPress.impact(), 8.0);
        assert_eq!(Block::Shaft.impact(), 0.0);
        assert_eq!(Block::WaterWheel.capacity(), 32.0);
    }
}
