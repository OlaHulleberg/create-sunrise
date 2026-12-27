//! Wrenches on Create's blocks: its own use, and another mod's known by its tag alone.

use crate::glue::deployer_clicks::{PLAYER, POS, clear, middle, place, run, wrench_on};
use crate::glue::subsystem::Subsystem as _;
use crate::glue::trains::test_server::TestServer;
use crate::platform::{GameMode, InteractionResult};
use create_engine::kinetics::Dir;

const TAGGED: &str = "mymod:spanner";
const LYING: &str = "create:shaft[axis=x,waterlogged=false]";
const STANDING: &str = "create:shaft[axis=y,waterlogged=false]";

fn stands(s: &mut TestServer, state: &str) -> bool {
    let want = s.state(state);
    s.level().block_state(POS) == Some(want)
}

#[test]
fn a_wrench_known_by_its_tag_turns_and_takes_creates_blocks_once() {
    run(
        "glue::items::wrench_tests::a_wrench_known_by_its_tag_turns_and_takes_creates_blocks_once",
        &[(LYING, 0), (STANDING, 1)],
        &[TAGGED, "create:wrench", "minecraft:stick"],
        |s| {
            s.tag_item("c:tools/wrench", TAGGED);
            let click = |s: &mut TestServer, held: &str| {
                let stack = s.stack(held, 1);
                s.click(PLAYER, Some(&stack), middle(Dir::North), &[])
            };
            place(s, POS, LYING);
            assert_eq!(click(s, TAGGED), InteractionResult::Success);
            assert!(stands(s, STANDING));
            // Create's own turns it in its use, which follows; a stick is no wrench.
            for held in ["create:wrench", "minecraft:stick"] {
                assert_eq!(click(s, held), InteractionResult::Pass, "{held}");
                assert!(stands(s, STANDING), "{held}");
            }
            // Not Create's: the click goes on.
            place(s, POS, "minecraft:stone");
            assert_eq!(click(s, TAGGED), InteractionResult::Pass);

            // A player who may not build turns nothing.
            place(s, POS, STANDING);
            s.set_game_mode(PLAYER, GameMode::Adventure);
            assert_eq!(click(s, TAGGED), InteractionResult::Pass);
            assert!(stands(s, STANDING));
            s.set_game_mode(PLAYER, GameMode::Survival);

            // Sneaking takes it.
            s.sneaking = true;
            assert_eq!(click(s, TAGGED), InteractionResult::Success);
            assert!(stands(s, "minecraft:air"));
        },
    );
}

#[test]
fn a_wrench_switches_a_lamp_and_turns_a_vault_and_an_observer() {
    const OFF: &str = "create:rose_quartz_lamp[activate=false,powered=false,powering=false]";
    const ON: &str = "create:rose_quartz_lamp[activate=false,powered=false,powering=true]";
    const VAULT_X: &str = "create:item_vault[axis=x,large=false]";
    const VAULT_Z: &str = "create:item_vault[axis=z,large=false]";
    const LOOKS_NORTH: &str = "create:content_observer[facing=north,powered=false,target=wall]";
    const LOOKS_DOWN: &str = "create:content_observer[facing=north,powered=false,target=floor]";
    run(
        "glue::items::wrench_tests::a_wrench_switches_a_lamp_and_turns_a_vault_and_an_observer",
        &[
            (OFF, 0),
            (ON, 1),
            (VAULT_X, 0),
            (VAULT_Z, 1),
            (LOOKS_NORTH, 0),
            (LOOKS_DOWN, 1),
        ],
        &["create:wrench"],
        |s| {
            for (from, face, to) in [
                (OFF, Dir::Up, ON),
                (ON, Dir::North, OFF),
                (VAULT_X, Dir::Up, VAULT_Z),
                (VAULT_X, Dir::South, VAULT_X),
                (LOOKS_NORTH, Dir::East, LOOKS_DOWN),
            ] {
                place(s, POS, from);
                let result = wrench_on(s, PLAYER, face);
                assert_eq!(result, Some(InteractionResult::Success), "{from} {face:?}");
                assert!(stands(s, to), "{from} {face:?}");
                clear(s, POS);
            }
        },
    );
}

#[test]
fn a_wrench_known_by_its_tag_toggles_a_link() {
    const SENDS: &str = "create:redstone_link[facing=up,powered=false,receiver=false]";
    const HEARS: &str = "create:redstone_link[facing=up,powered=false,receiver=true]";
    run(
        "glue::items::wrench_tests::a_wrench_known_by_its_tag_toggles_a_link",
        &[(SENDS, 0), (HEARS, 1)],
        &[TAGGED],
        |s| {
            s.tag_item("c:tools/wrench", TAGGED);
            place(s, POS, SENDS);
            for to in [HEARS, SENDS] {
                let stack = s.stack(TAGGED, 1);
                let result = s.click(PLAYER, Some(&stack), middle(Dir::North), &[]);
                assert_eq!(result, InteractionResult::Success);
                assert!(stands(s, to), "{to}");
            }
        },
    );
}

/// `RadialWrenchMenuSubmitPacket`, and what Create takes from it that a wheel doesn't offer.
#[test]
fn the_rotation_wheel_turns_only_what_it_offers() {
    const OUT: &str = "create:mechanical_piston[axis_along_first=true,facing=up,state=extended]";
    const DRY: &str = LYING;
    const WRENCH: &str = "create:wrench";
    /// In reach of the player, who stands at the origin.
    const NEAR: [i32; 3] = [1, 1, 1];
    let stands = |s: &mut TestServer, pos: [i32; 3], state: &str| {
        let want = s.state(state);
        s.level().block_state(pos) == Some(want)
    };
    let mut states = vec![
        (DRY, 0),
        (STANDING, 1),
        ("create:shaft[axis=z,waterlogged=false]", 2),
        ("create:shaft[axis=x,waterlogged=true]", 3),
        ("create:shaft[axis=y,waterlogged=true]", 4),
        ("create:shaft[axis=z,waterlogged=true]", 5),
    ];
    const PISTON: &str = "create:mechanical_piston[axis_along_first=true,facing=";
    let pistons = ["up", "down", "north", "east", "south", "west"]
        .map(|f| &*format!("{PISTON}{f},state=extended]").leak());
    states.extend(pistons.into_iter().zip(0..));
    run(
        "glue::items::wrench_tests::the_rotation_wheel_turns_only_what_it_offers",
        states.leak(),
        &[WRENCH, "minecraft:stick"],
        move |s| {
            let ask = |s: &mut TestServer, held: &str, pos: [i32; 3], picked: &str| {
                let stack = s.stack(held, 1);
                s.act(PLAYER, Some(&stack));
                let mut data: Vec<u8> = pos.iter().flat_map(|v| v.to_le_bytes()).collect();
                data.extend(picked.bytes());
                let player = crate::glue::player_of(&*s, PLAYER).unwrap();
                let channel = super::wrench_wheel::CHANNEL;
                assert!(super::Items.client_message(s, player, channel, &data));
            };
            place(s, NEAR, DRY);
            let far = [NEAR[0], NEAR[1] + 20, NEAR[2]];
            place(s, far, DRY);
            for (held, pos, picked) in [
                ("minecraft:stick", NEAR, "create:shaft axis y"),
                (WRENCH, far, "create:shaft axis y"),
                (WRENCH, NEAR, "create:cogwheel axis y"),
                (WRENCH, NEAR, "create:shaft axis w"),
                (WRENCH, NEAR, "create:shaft waterlogged true"),
                (WRENCH, NEAR, "create:shaft axis"),
            ] {
                ask(s, held, pos, picked);
                assert!(stands(s, pos, DRY), "{held} {pos:?} {picked}");
            }
            s.set_game_mode(PLAYER, GameMode::Adventure);
            ask(s, WRENCH, NEAR, "create:shaft axis y");
            assert!(stands(s, NEAR, DRY));
            s.set_game_mode(PLAYER, GameMode::Survival);
            ask(s, WRENCH, NEAR, "create:shaft axis y");
            assert!(stands(s, NEAR, STANDING));

            clear(s, NEAR);
            place(s, NEAR, OUT);
            ask(s, WRENCH, NEAR, "create:mechanical_piston facing north");
            assert!(stands(s, NEAR, OUT));
        },
    );
}
