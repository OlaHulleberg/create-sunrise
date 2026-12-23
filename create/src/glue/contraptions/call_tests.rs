//! What assembling and landing ask of the rules, at the places that ask.

use super::actors;
use super::{anchor_turn, draw, num, put_back_blocks, put_back_removed, ropes};
use crate::glue::server::update_all;
use crate::glue::trains::assembly::{Failure, assemble, failure};
use crate::glue::trains::test_server::{
    AIR, MAGNET, MOTOR_UP, PISTON_EAST, POLE_EAST, ROPE, ROPE_PULLEY_X, STONE, TestServer,
    isolated_assembly,
};
use crate::glue::world::{note_level, with_test_world, with_world};
use crate::platform::Compound;
use create_engine::bearing::Turn;
use create_engine::contraption::rotate;
use create_engine::glue::Glue;
use create_engine::kinetics::Axis;
use create_engine::network::Place;
use create_engine::track::TrackShape;
use create_engine::world::{BearingKind, Windmill};

const WATER: &str = "minecraft:water";
const OBSIDIAN: &str = "minecraft:obsidian";
const WET_ROPE: &str = "create:rope[waterlogged=true]";
const BEARING_EAST: &str = "create:mechanical_bearing[facing=east]";
const BOGEY: &str = "create:small_bogey[axis=x,waterlogged=false]";
const DRIVE: &str = "create:controls[facing=east,open=false,virtual=false,waterlogged=false]";
const PISTON_UP: &str = "create:mechanical_piston[axis_along_first=true,facing=up,state=retracted]";
const PISTON_UP_ACROSS: &str =
    "create:mechanical_piston[axis_along_first=false,facing=up,state=retracted]";
const PISTON_EAST_ACROSS: &str =
    "create:mechanical_piston[axis_along_first=false,facing=east,state=retracted]";
const PISTON_SOUTH: &str =
    "create:mechanical_piston[axis_along_first=true,facing=south,state=retracted]";
const COG_X: &str = "create:andesite_encased_cogwheel[axis=x,bottom_shaft=false,top_shaft=true]";
const COG_Z: &str = "create:andesite_encased_cogwheel[axis=z,bottom_shaft=false,top_shaft=true]";
const COG_Z_BACK: &str =
    "create:andesite_encased_cogwheel[axis=z,bottom_shaft=true,top_shaft=false]";
const COG_Y_BACK: &str =
    "create:andesite_encased_cogwheel[axis=y,bottom_shaft=true,top_shaft=false]";
const DRIVE_Y: &str = "create:encased_chain_drive[axis=y,axis_along_first=false,part=start]";
const DRIVE_Y_BACK: &str = "create:encased_chain_drive[axis=y,axis_along_first=true,part=end]";
const DRIVE_X: &str = "create:encased_chain_drive[axis=x,axis_along_first=false,part=start]";
const DRIVE_X_BACK: &str = "create:encased_chain_drive[axis=x,axis_along_first=false,part=end]";
const GAUGE_X: &str = "create:speedometer[axis=y,axis_along_first=true,facing=east]";
const GAUGE_X_ACROSS: &str = "create:speedometer[axis=y,axis_along_first=false,facing=east]";
const TRACK_ND: &str = "create:track[shape=nd,turn=true,waterlogged=false]";
const TRACK_PD: &str = "create:track[shape=pd,turn=true,waterlogged=false]";
const VAULT_X: &str = "create:item_vault[axis=x,facing=north,large=false,open=false]";
const VAULT_Z: &str = "create:item_vault[axis=z,facing=north,large=false,open=false]";
const LINK_FLOOR: &str =
    "create:stock_link[face=floor,facing=north,powered=false,waterlogged=false]";
const LINK_FLOOR_EAST: &str =
    "create:stock_link[face=floor,facing=east,powered=false,waterlogged=false]";
const LINK_SOUTH: &str =
    "create:stock_link[face=wall,facing=south,powered=false,waterlogged=false]";
const LINK_EAST: &str = "create:stock_link[face=wall,facing=east,powered=false,waterlogged=false]";
const LINK_CEILING: &str =
    "create:stock_link[face=ceiling,facing=north,powered=false,waterlogged=false]";
const WET_STAIRS: &str = "test:stairs[waterlogged=true]";

fn run(test: &str, body: fn(&mut TestServer)) {
    isolated_assembly(&format!("glue::contraptions::call_tests::{test}"), || {
        let extra = [
            (WATER, 0),
            (OBSIDIAN, 0),
            (WET_ROPE, 1),
            (BEARING_EAST, 1),
            (BOGEY, 0),
            (DRIVE, 0),
            (WET_STAIRS, 0),
            (PISTON_UP, 3),
            (PISTON_UP_ACROSS, 4),
            (PISTON_EAST_ACROSS, 5),
            (PISTON_SOUTH, 6),
            (COG_X, 0),
            (COG_Z, 1),
            (COG_Z_BACK, 2),
            (COG_Y_BACK, 3),
            (DRIVE_Y, 0),
            (DRIVE_Y_BACK, 1),
            (DRIVE_X, 2),
            (DRIVE_X_BACK, 3),
            (GAUGE_X, 0),
            (GAUGE_X_ACROSS, 1),
            (TRACK_ND, 60),
            (TRACK_PD, 61),
            (VAULT_X, 0),
            (VAULT_Z, 1),
            (LINK_FLOOR, 0),
            (LINK_FLOOR_EAST, 1),
            (LINK_SOUTH, 2),
            (LINK_EAST, 3),
            (LINK_CEILING, 4),
        ];
        let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
            r.block_key(WATER);
            r.block_key(OBSIDIAN);
            r.block_key("test:stairs");
            crate::glue::templates::register(r);
        });
        with_test_world(world, || {
            note_level(s.level().level, 0);
            ropes::world_opened(&s);
            body(&mut s);
        });
    });
}

fn set(s: &mut TestServer, pos: [i32; 3], name: &str) {
    let state = s.state(name);
    assert!(s.level().set_state(pos, state, update_all()));
}

fn block(s: &mut TestServer, pos: [i32; 3]) -> String {
    let state = s.level().block_state(pos).unwrap();
    <dyn crate::platform::Host>::block_state_string(s, state).unwrap()
}

const STATION: [i32; 3] = [14, 64, 1];

/// A bogey at x 15 on a track along x, with a deck glued on it up to x 17.
fn train(s: &mut TestServer) {
    let at = |pos| Place { dim: 0, pos };
    set(s, [15, 65, 0], BOGEY);
    set(s, [15, 66, 0], DRIVE);
    set(s, [16, 66, 0], STONE);
    set(s, [17, 66, 0], STONE);
    with_world(|w| {
        for x in 10..=26 {
            w.railway.set_track(at([x, 64, 0]), TrackShape::Xo);
        }
        w.railway.add_station(at(STATION));
        w.railway.assembling.insert(at(STATION), [1, 0, 0]);
        w.dims[0].glue.extend([
            Glue::span([15, 65, 0], [15, 66, 0]),
            Glue::span([15, 66, 0], [17, 66, 0]),
        ]);
    });
}

#[test]
fn a_train_leaves_what_lies_loose_under_it() {
    run("a_train_leaves_what_lies_loose_under_it", |s| {
        train(s);
        set(s, [17, 65, 0], STONE);
        assert!(assemble(&mut s.level(), STATION));
        assert_eq!(block(s, [17, 66, 0]), AIR);
        assert_eq!(block(s, [17, 65, 0]), STONE);
    });
}

/// `StationBlockEntity.assemble`'s `exception(e, contraptions.size() + 1)`.
#[test]
fn a_station_names_the_block_that_stops_a_carriage() {
    run("a_station_names_the_block_that_stops_a_carriage", |s| {
        train(s);
        set(s, [20, 65, 0], BOGEY);
        set(s, [20, 66, 0], STONE);
        // At the end of the bogey's axle, which always joins.
        set(s, [21, 65, 0], OBSIDIAN);
        let glue = Glue::span([20, 65, 0], [20, 66, 0]);
        with_world(|w| w.dims[0].glue.push(glue));
        assert!(!assemble(&mut s.level(), STATION));
        assert_eq!(
            failure(0, STATION),
            Some(Failure {
                key: "create.gui.assembly.exception.unmovableBlock".into(),
                args: ["21", "65", "0"].map(str::to_owned).to_vec(),
                block: Some(OBSIDIAN.into()),
                carriage: 2,
            })
        );
        assert_eq!(block(s, [16, 66, 0]), STONE);
        set(s, [21, 65, 0], STONE);
        assert!(assemble(&mut s.level(), STATION));
        assert_eq!(failure(0, STATION), None);
    });
}

#[test]
fn a_train_leaves_the_water_its_blocks_stood_in() {
    run("a_train_leaves_the_water_its_blocks_stood_in", |s| {
        train(s);
        set(s, [17, 66, 0], WET_STAIRS);
        assert!(assemble(&mut s.level(), STATION));
        assert_eq!(block(s, [16, 66, 0]), AIR);
        assert_eq!(block(s, [17, 66, 0]), WATER);
    });
}

#[test]
fn a_piston_leaves_the_water_its_blocks_stood_in() {
    run("a_piston_leaves_the_water_its_blocks_stood_in", |s| {
        set(s, [0, 64, 0], POLE_EAST);
        set(s, [1, 64, 0], PISTON_EAST);
        set(s, [1, 63, 0], MOTOR_UP);
        set(s, [2, 64, 0], WET_STAIRS);
        with_world(|w| {
            w.read_motor_setting(0, [1, 63, 0], -16);
            w.tick(0, &mut Vec::new());
        });
        anchor_turn(&mut s.level(), [1, 64, 0]);
        let runs = with_world(|w| w.dims[0].pistons.contains_key(&[1, 64, 0]));
        assert_eq!(runs, Some(true));
        assert_eq!(block(s, [0, 64, 0]), AIR);
        assert_eq!(block(s, [2, 64, 0]), WATER);
    });
}

#[test]
fn ropes_a_bearing_lands_turned_over_break() {
    run("ropes_a_bearing_lands_turned_over_break", |s| {
        let blocks = vec![
            ([1, 0, 0], num(s.state(STONE))),
            ([1, 0, 1], num(s.state(ROPE))),
        ];
        // The rope is south of the stone, and above or under it after a quarter turn.
        for (z, angle) in [(4, 0.0), (12, 88.0)] {
            let bearing = [4, 64, z];
            set(s, bearing, BEARING_EAST);
            let w = Windmill {
                blocks: blocks.clone(),
                sails: 0,
                clockwise: true,
                kind: BearingKind::Mechanical,
                turn: Turn {
                    angle,
                    ..Turn::default()
                },
                stalled: false,
                extras: Default::default(),
                hinge: None,
            };
            with_world(|world| world.dims[0].windmills.insert(bearing, w));
            set(s, bearing, AIR);
            put_back_removed(&mut s.level());
            assert_eq!(block(s, [5, 64, z]), STONE);
        }
        assert_eq!(block(s, [5, 64, 5]), ROPE);
        let [x, y, z] = rotate([1, 0, 1], 90, Axis::X);
        assert_eq!(s.destroyed, [([4 + x, 64 + y, 12 + z], true)]);
    });
}

/// `DirectionalAxisKineticBlock.transform`.
#[test]
fn a_piston_s_shaft_turns_with_it() {
    run("a_piston_s_shaft_turns_with_it", |s| {
        for (from, quarter, axis, to) in [
            (PISTON_UP, 90, Axis::Y, PISTON_UP_ACROSS),
            (PISTON_UP, 180, Axis::Y, PISTON_UP),
            (PISTON_EAST, 90, Axis::X, PISTON_EAST_ACROSS),
            (PISTON_UP, 90, Axis::X, PISTON_SOUTH),
        ] {
            let turned = super::turned_state(&*s, num(s.state(from)), quarter, axis);
            assert_eq!(turned, num(s.state(to)), "{from} {quarter} {axis:?}");
        }
    });
}

/// `StructureTransform.apply` for a `FaceAttachedHorizontalDirectionalBlock`.
#[test]
fn a_link_hangs_on_the_block_that_turned_with_it() {
    run("a_link_hangs_on_the_block_that_turned_with_it", |s| {
        for (from, quarter, axis, to) in [
            (LINK_FLOOR_EAST, 180, Axis::X, LINK_CEILING),
            (LINK_FLOOR_EAST, 90, Axis::X, LINK_SOUTH),
            (LINK_EAST, 90, Axis::X, LINK_EAST),
            (LINK_EAST, 90, Axis::Z, LINK_FLOOR_EAST),
            (LINK_FLOOR_EAST, 90, Axis::Y, LINK_FLOOR),
        ] {
            let turned = super::turned_state(&*s, num(s.state(from)), quarter, axis);
            assert_eq!(turned, num(s.state(to)), "{from} {quarter} {axis:?}");
        }
    });
}

/// As their own `transform` turns them. A gauge's `axis` is the template's and says nothing.
#[test]
fn cogwheel_shafts_chains_and_tracks_turn_with_a_structure() {
    run(
        "cogwheel_shafts_chains_and_tracks_turn_with_a_structure",
        |s| {
            for (from, quarter, axis, to) in [
                (COG_X, 270, Axis::Y, COG_Z),
                (COG_X, 90, Axis::Y, COG_Z_BACK),
                (COG_Z, 180, Axis::Y, COG_Z_BACK),
                (COG_X, 270, Axis::Z, COG_Y_BACK),
                (DRIVE_Y, 270, Axis::Y, DRIVE_Y_BACK),
                (DRIVE_Y, 90, Axis::Z, DRIVE_X),
                (DRIVE_Y, 270, Axis::Z, DRIVE_X),
                (DRIVE_X, 180, Axis::Y, DRIVE_X_BACK),
                (GAUGE_X, 90, Axis::X, GAUGE_X_ACROSS),
                (GAUGE_X, 180, Axis::X, GAUGE_X),
                (TRACK_ND, 90, Axis::Y, TRACK_PD),
                (TRACK_ND, 180, Axis::Y, TRACK_ND),
            ] {
                let turned = super::turned_state(&*s, num(s.state(from)), quarter, axis);
                assert_eq!(turned, num(s.state(to)), "{from} {quarter} {axis:?}");
            }
        },
    );
}

/// By the game's own placement of a structure (`BlockPart::rotate` and `mirror`), which has no
/// `Host`.
#[test]
fn the_games_structures_turn_creates_blocks() {
    use crate::glue::{states, templates::Turned};
    use crate::platform::__private::WorldgenReader;
    use crate::platform::prelude::*;
    use crate::platform::{BlockState, HookId, OwningWorldgen};
    use create_engine::Block;
    use create_engine::schematic::{Mirror, Rotation, mirror_state, rotate_state};
    struct Nothing;
    impl WorldgenReader for Nothing {
        fn registry(&self, _: &str) -> Option<&[String]> {
            None
        }
        fn setting(&self, _: &str, _: &str) -> Option<&str> {
            None
        }
    }
    run("the_games_structures_turn_creates_blocks", |s| {
        let s = &*s;
        let get = |state: BlockState, key: &str| {
            let text = s.block_state_string(state)?;
            let (_, props) = states::split(&text);
            props.iter().find(|p| p.0 == key).map(|p| p.1.to_owned())
        };
        let set = |state: BlockState, key: &str, value: &str| {
            let (text, was) = (s.block_state_string(state)?, get(state, key)?);
            s.block_state_id(&text.replace(&format!("{key}={was}"), &format!("{key}={value}")))
        };
        let context = OwningWorldgen::new(&Nothing, &set, &get);
        for (block, from, r, to) in [
            (Block::Track, TRACK_ND, Rotation::Clockwise90, TRACK_PD),
            (
                Block::EncasedChainDrive,
                DRIVE_X,
                Rotation::Clockwise180,
                DRIVE_X_BACK,
            ),
            (
                Block::AndesiteEncasedCogwheel,
                COG_X,
                Rotation::Clockwise90,
                COG_Z,
            ),
        ] {
            let turned = Turned(block).by(&context, s.state(from), |n, p| rotate_state(n, p, r));
            assert_eq!(turned, Some(s.state(to)), "{from} {r:?}");
            let parts = states::recorded::<Turned>(block);
            let hooks: Vec<_> = parts
                .iter()
                .flat_map(|p| p.block_subscribed())
                .flatten()
                .collect();
            let turns = |h: &&&HookId| matches!(h, HookId::Rotate | HookId::Mirror);
            assert_eq!(hooks.iter().filter(turns).count(), 2, "{block:?}");
        }
        let mirrored = Turned(Block::Track).by(&context, s.state(TRACK_ND), |n, p| {
            mirror_state(n, p, Mirror::FrontBack);
        });
        assert_eq!(mirrored, Some(s.state(TRACK_PD)));
    });
}

/// `ItemVaultBlock.rotate`: its `facing` is the template's and stays.
#[test]
fn a_vault_s_axis_turns_with_it() {
    run("a_vault_s_axis_turns_with_it", |s| {
        for (from, quarter, axis, to) in [
            (VAULT_X, 90, Axis::Y, VAULT_Z),
            (VAULT_Z, 270, Axis::Y, VAULT_X),
            (VAULT_X, 180, Axis::Y, VAULT_X),
            (VAULT_X, 90, Axis::X, VAULT_X),
        ] {
            let turned = super::turned_state(&*s, num(s.state(from)), quarter, axis);
            assert_eq!(turned, num(s.state(to)), "{from} {quarter} {axis:?}");
        }
    });
}

/// Whatever its data said when it was taken, or with none saved.
#[test]
fn a_pulley_that_lands_rests_on_the_rope_under_it() {
    run("a_pulley_that_lands_rests_on_the_rope_under_it", |s| {
        const KEY: [i32; 3] = [1, 70, 1];
        let at = |x| [x, 70, 4];
        for (i, rest) in (0..).zip([None, Some(5)]) {
            let (from, to) = (at(4 + 8 * i), at(8 + 8 * i));
            set(s, from, ROPE_PULLEY_X);
            s.stand_entity(from);
            s.entity_data.insert(from, Compound::new());
            if let Some(rest) = rest {
                draw::set_pulley_rest(&mut s.level(), from, rest);
            }
            let pulley = num(s.state(ROPE_PULLEY_X));
            actors::carry_storage(&mut s.level(), KEY, from, &[([0; 3], pulley)]);
            set(s, from, AIR);
            set(s, to, ROPE_PULLEY_X);
            set(s, [to[0], 69, 4], ROPE);
            set(s, [to[0], 68, 4], MAGNET);
            s.stand_entity(to);
            s.entity_data.insert(to, Compound::new());
            actors::release_storage(&mut s.level(), KEY, |_| to, |_| true);
            assert_eq!(draw::resting(&s.entity_data[&to]), 2, "{rest:?}");
        }
    });
}

#[test]
fn a_rope_gives_way_to_a_block_that_stands_where_it_lands() {
    run(
        "a_rope_gives_way_to_a_block_that_stands_where_it_lands",
        |s| {
            let (rope, stone) = (s.state(ROPE), s.state(STONE));
            s.hollow.insert(rope);
            set(s, [4, 64, 4], STONE);
            put_back_blocks(&mut s.level(), &[([4, 64, 4], num(rope))]);
            assert_eq!(block(s, [4, 64, 4]), STONE);
            assert_eq!(s.destroyed, []);
            // One with a shape takes the place of either.
            set(s, [4, 64, 4], ROPE);
            put_back_blocks(&mut s.level(), &[([4, 64, 4], num(stone))]);
            assert_eq!(block(s, [4, 64, 4]), STONE);
        },
    );
}
