//! Wrenches on Create's blocks: its own use, and another mod's known by its tag alone.

use crate::glue::deployer_clicks::{PLAYER, POS, clear, middle, place, run, wrench_on};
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
