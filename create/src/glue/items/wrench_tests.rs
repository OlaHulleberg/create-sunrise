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

/// `AttachedActorBlock.onWrenched` is FAIL, an ejector's facing is a horizontal one and a
/// millstone has none: neither takes its template's for its own.
#[test]
fn a_wrench_turns_no_block_by_its_templates_facing() {
    const PLOUGH: &str = "create:mechanical_plough[facing=north,waterlogged=false]";
    const PLOUGH_EAST: &str = "create:mechanical_plough[facing=east,waterlogged=false]";
    const EJECTOR: &str = "create:weighted_ejector[facing=north,open=false,waterlogged=false]";
    const EJECTOR_EAST: &str = "create:weighted_ejector[facing=east,open=false,waterlogged=false]";
    const EJECTOR_DOWN: &str = "create:weighted_ejector[facing=down,open=false,waterlogged=false]";
    const EJECTOR_UP: &str = "create:weighted_ejector[facing=up,open=false,waterlogged=false]";
    const MILLSTONE: &str = "create:millstone[facing=north,open=false]";
    const MILLSTONE_EAST: &str = "create:millstone[facing=east,open=false]";
    const MILLSTONE_UP: &str = "create:millstone[facing=up,open=false]";
    run(
        "glue::items::wrench_tests::a_wrench_turns_no_block_by_its_templates_facing",
        &[
            (PLOUGH, 0),
            (PLOUGH_EAST, 1),
            (EJECTOR, 0),
            (EJECTOR_EAST, 1),
            (EJECTOR_DOWN, 2),
            (EJECTOR_UP, 3),
            (MILLSTONE, 0),
            (MILLSTONE_EAST, 1),
            (MILLSTONE_UP, 2),
        ],
        &["create:wrench"],
        |s| {
            for face in Dir::ALL {
                let upright = matches!(face, Dir::Up | Dir::Down);
                let ejector = if upright { EJECTOR_EAST } else { EJECTOR };
                for (from, to, answer) in [
                    (PLOUGH, PLOUGH, InteractionResult::Fail),
                    (EJECTOR, ejector, InteractionResult::Success),
                    (MILLSTONE, MILLSTONE, InteractionResult::Success),
                ] {
                    place(s, POS, from);
                    assert_eq!(wrench_on(s, PLAYER, face), Some(answer), "{from} {face:?}");
                    assert!(stands(s, to), "{from} {face:?}");
                    clear(s, POS);
                }
            }
        },
    );
}

/// `RoseQuartzLampBlock.onWrenched`: every lamp joined to the clicked one tells its neighbours.
#[test]
fn a_wrenched_lamp_has_the_lamps_beside_it_tell_their_neighbours() {
    const OFF: &str = "create:rose_quartz_lamp[activate=false,powered=false,powering=false]";
    const ON: &str = "create:rose_quartz_lamp[activate=false,powered=false,powering=true]";
    run(
        "glue::items::wrench_tests::a_wrenched_lamp_has_the_lamps_beside_it_tell_their_neighbours",
        &[(OFF, 0), (ON, 1)],
        &["create:wrench"],
        |s| {
            let row = [0, 1, 2].map(|i| [POS[0] + i, POS[1], POS[2]]);
            let apart = [POS[0] + 4, POS[1], POS[2]];
            for pos in row.into_iter().chain([apart]) {
                place(s, pos, OFF);
            }
            s.neighbors_told.clear();
            wrench_on(s, PLAYER, Dir::Up);
            // The clicked one's own change tells its neighbours.
            for pos in &row[1..] {
                assert!(s.neighbors_told.contains(pos), "{pos:?}");
            }
            assert!(!s.neighbors_told.contains(&apart));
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

const WRENCH: &str = "create:wrench";
/// In reach of the player, who stands at the origin.
const NEAR: [i32; 3] = [1, 1, 1];

/// The player, with `held` in hand, picks `picked` for the block at `pos`.
fn ask(s: &mut TestServer, held: &str, pos: [i32; 3], picked: &str) {
    let stack = s.stack(held, 1);
    s.act(PLAYER, Some(&stack));
    let mut data: Vec<u8> = pos.iter().flat_map(|v| v.to_le_bytes()).collect();
    data.extend(picked.bytes());
    let player = crate::glue::player_of(&*s, PLAYER).unwrap();
    let channel = super::wrench_wheel::CHANNEL;
    assert!(super::Items.client_message(s, player, channel, &data));
}

fn has(s: &mut TestServer, pos: [i32; 3], state: &str) -> bool {
    let want = s.state(state);
    s.level().block_state(pos) == Some(want)
}

/// `RadialWrenchMenuSubmitPacket`, and what Create takes from it that a wheel doesn't offer.
#[test]
fn the_rotation_wheel_turns_only_what_it_offers() {
    const OUT: &str = "create:mechanical_piston[axis_along_first=true,facing=up,state=extended]";
    /// As the game's own piston stands while it is out.
    const EXTENDED: &str = "create:shaft[axis=y,extended=true,waterlogged=false]";
    const DRY: &str = LYING;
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
    let extended = ["x", "z"]
        .map(|a| &*format!("create:shaft[axis={a},extended=true,waterlogged=false]").leak());
    states.extend([EXTENDED].into_iter().chain(extended).zip(6..));
    run(
        "glue::items::wrench_tests::the_rotation_wheel_turns_only_what_it_offers",
        states.leak(),
        &[WRENCH, "minecraft:stick"],
        move |s| {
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
                assert!(has(s, pos, DRY), "{held} {pos:?} {picked}");
            }
            s.set_game_mode(PLAYER, GameMode::Adventure);
            ask(s, WRENCH, NEAR, "create:shaft axis y");
            assert!(has(s, NEAR, DRY));
            s.set_game_mode(PLAYER, GameMode::Survival);
            ask(s, WRENCH, NEAR, "create:shaft axis y");
            assert!(has(s, NEAR, STANDING));

            // Where another mod keeps the player from it, or what it hangs on is not there.
            let writes = s.writes.len();
            s.refuse.insert(NEAR);
            ask(s, WRENCH, NEAR, "create:shaft axis z");
            assert_eq!(s.writes.len(), writes);
            assert!(has(s, NEAR, STANDING));
            s.refuse.clear();
            let falls = s.state("create:shaft[axis=z,waterlogged=false]");
            let air = s.state("minecraft:air");
            s.fitted.push((falls, air));
            ask(s, WRENCH, NEAR, "create:shaft axis z");
            assert!(has(s, NEAR, STANDING));

            // A piston that is out: Create's, and one that says so as the game's does.
            for (out, picked) in [
                (OUT, "create:mechanical_piston facing north"),
                (EXTENDED, "create:shaft axis z"),
            ] {
                clear(s, NEAR);
                place(s, NEAR, out);
                ask(s, WRENCH, NEAR, picked);
                assert!(has(s, NEAR, out), "{out}");
            }
        },
    );
}

/// What Create's wheel tears apart: a structure from what holds it, a cog too near a large one,
/// a block from what it hangs on.
#[test]
fn the_rotation_wheel_turns_nothing_in_use() {
    use crate::glue::world::with_world;
    use create_engine::bearing::Turn;
    use create_engine::world::{BearingKind, Windmill};
    const SIDES: [&str; 6] = ["up", "down", "north", "east", "south", "west"];
    let facing = |block: &str, more: &str| {
        SIDES.map(|f| &*format!("create:{block}[facing={f}{more}]").leak())
    };
    let bearings = facing("mechanical_bearing", "");
    let poles = facing("piston_extension_pole", "");
    let heads = facing("mechanical_piston_head", ",type=normal");
    let cogs = ["x", "y", "z"].map(|a| &*format!("create:cogwheel[axis={a}]").leak());
    let large = ["x", "y", "z"].map(|a| &*format!("create:large_cogwheel[axis={a}]").leak());
    let pumps = facing("mechanical_pump", "");
    let encased = ["x", "y", "z"].map(|a| {
        &*format!("create:andesite_encased_cogwheel[axis={a},bottom_shaft=false,top_shaft=false]")
            .leak()
    });
    let mut states: Vec<(&str, u16)> = Vec::new();
    states.extend(encased.into_iter().zip(0..));
    for sides in [bearings, poles, heads, pumps] {
        states.extend(sides.into_iter().zip(0..));
    }
    for axes in [cogs, large] {
        states.extend(axes.into_iter().zip(0..));
    }
    run(
        "glue::items::wrench_tests::the_rotation_wheel_turns_nothing_in_use",
        states.leak(),
        &[WRENCH],
        move |s| {
            let beside = [NEAR[0] + 1, NEAR[1], NEAR[2]];
            let above = [NEAR[0], NEAR[1] + 1, NEAR[2]];
            let asks = |s: &mut TestServer, from: &str, picked: &str, to: &str, why: &str| {
                ask(s, WRENCH, NEAR, picked);
                assert!(has(s, NEAR, from), "{why}");
                match why {
                    "it holds a structure" => {
                        with_world(|w| w.dims[0].windmills.remove(&NEAR));
                    }
                    "it is on a rod" => clear(s, above),
                    "a large cog is beside it" => clear(s, beside),
                    _ => s.falls.clear(),
                }
                ask(s, WRENCH, NEAR, picked);
                assert!(has(s, NEAR, to), "not once: {why}");
                clear(s, NEAR);
            };

            place(s, NEAR, bearings[0]);
            let running = Windmill {
                blocks: Vec::new(),
                sails: 0,
                clockwise: true,
                kind: BearingKind::Mechanical,
                turn: Turn::default(),
                stalled: false,
                extras: Default::default(),
                hinge: None,
            };
            with_world(|w| w.dims[0].windmills.insert(NEAR, running));
            let picked = "create:mechanical_bearing facing north";
            asks(s, bearings[0], picked, bearings[2], "it holds a structure");

            place(s, NEAR, poles[0]);
            place(s, above, heads[0]);
            let picked = "create:piston_extension_pole facing north";
            asks(s, poles[0], picked, poles[2], "it is on a rod");

            place(s, NEAR, cogs[0]);
            place(s, beside, large[2]);
            let picked = "create:cogwheel axis y";
            asks(s, cogs[0], picked, cogs[1], "a large cog is beside it");

            // Only a cogwheel asks for room (`CogWheelBlock.canSurvive`).
            for ([from, to], picked, turns) in [
                (
                    [pumps[0], pumps[2]],
                    "create:mechanical_pump facing north",
                    true,
                ),
                (
                    [encased[0], encased[1]],
                    "create:andesite_encased_cogwheel axis y",
                    false,
                ),
            ] {
                place(s, NEAR, from);
                place(s, beside, large[2]);
                ask(s, WRENCH, NEAR, picked);
                assert_eq!(has(s, NEAR, to), turns, "{picked}");
                clear(s, beside);
                clear(s, NEAR);
            }

            place(s, NEAR, cogs[0]);
            s.falls.push(s.state(cogs[1]));
            asks(s, cogs[0], picked, cogs[1], "it would fall");
        },
    );
}

/// `canAttackBlock` of `PotatoCannonItem`, `WorldshaperItem`, `SuperGlueItem`, `EjectorItem` and
/// `ArmItem`.
#[test]
fn the_cannon_and_the_worldshaper_mine_nothing() {
    use crate::glue::deployer_clicks::FAKE;
    const DEPOT: &str = "create:depot";
    const PLACARD: &str = "create:placard[face=floor,facing=north,powered=false]";
    use crate::platform::{
        ClientMiningPrediction, HostSide, prelude::PlayerInteractionBackendMut as _,
    };
    run(
        "glue::items::wrench_tests::the_cannon_and_the_worldshaper_mine_nothing",
        &[(LYING, 0), (STANDING, 1), (PLACARD, 0), (DEPOT, 0)],
        &[
            "create:potato_cannon",
            "create:handheld_worldshaper",
            "create:super_glue",
            "create:weighted_ejector",
            "create:mechanical_arm",
            "minecraft:stick",
        ],
        |s| {
            place(s, POS, LYING);
            let mined = crate::glue::states::id(s.state(LYING)).unwrap();
            for (who, held, sneaking, mines) in [
                (PLAYER, "create:potato_cannon", false, false),
                (PLAYER, "create:handheld_worldshaper", false, false),
                (PLAYER, "create:super_glue", false, false),
                (PLAYER, "create:weighted_ejector", false, true),
                (PLAYER, "create:weighted_ejector", true, false),
                // No arm takes from or puts on a shaft.
                (PLAYER, "create:mechanical_arm", false, true),
                (PLAYER, "minecraft:stick", true, true),
                // `DeployerHandler.tryHarvestBlock` doesn't ask.
                (FAKE, "create:potato_cannon", false, true),
            ] {
                let stack = s.stack(held, 1);
                s.sneaking = sneaking;
                s.act(who, Some(&stack));
                let player = crate::glue::player_of(&*s, who).unwrap();
                assert_eq!(s.player_break_canceled(player, POS), Some(!mines), "{held}");
                for (mode, client) in [
                    (GameMode::Survival, false),
                    (GameMode::Survival, true),
                    (GameMode::Creative, true),
                ] {
                    s.set_game_mode(who, mode);
                    s.me = client.then_some(who);
                    let (mut speed, mut cancelled) = (1.0, false);
                    let side = match client {
                        true => HostSide::Client(s),
                        false => HostSide::Server(s),
                    };
                    let (id, speed) = (player.entity().id(), &mut speed);
                    crate::platform::dispatch_player_break_speed(
                        side,
                        id,
                        POS,
                        mined,
                        1.0,
                        speed,
                        &mut cancelled,
                    );
                    assert_eq!(cancelled, !mines, "{held} {mode:?} client: {client}");
                }
                // What would break at once isn't shown gone; the worldshaper still picks it.
                for progress in [0.2, 1.0] {
                    let dig = ClientMiningPrediction {
                        pos: POS,
                        face: [0, 1, 0],
                        starting: true,
                        progress,
                    };
                    let mut cancelled = false;
                    crate::platform::dispatch_client_mining_predict(s, dig, &mut cancelled);
                    let refused = !mines && progress == 1.0;
                    assert_eq!(cancelled, refused, "{held} {progress}");
                    let before = s.asked_to_send.len();
                    super::gadgets::tick(s);
                    let told = refused
                        && ["create:handheld_worldshaper", "create:weighted_ejector"]
                            .contains(&held);
                    assert_eq!(s.asked_to_send.len() - before, usize::from(told), "{held}");
                }
                s.me = None;
            }

            s.sneaking = false;

            // An arm's item chooses the depot it points at.
            place(s, NEAR, DEPOT);
            s.act(PLAYER, Some(&s.stack("create:mechanical_arm", 1)));
            let player = crate::glue::player_of(&*s, PLAYER).unwrap();
            assert_eq!(s.player_break_canceled(player, NEAR), Some(true));
            assert!(super::gadgets::client_mines_nothing(s, player, NEAR));

            // A placard gives its item to a survival player's click, which it must hear.
            clear(s, POS);
            place(s, POS, PLACARD);
            s.act(PLAYER, Some(&s.stack("create:potato_cannon", 1)));
            s.me = Some(PLAYER);
            for (mode, refused) in [(GameMode::Survival, false), (GameMode::Creative, true)] {
                s.set_game_mode(PLAYER, mode);
                let dig = ClientMiningPrediction {
                    pos: POS,
                    face: [0, 1, 0],
                    starting: true,
                    progress: 1.0,
                };
                let mut cancelled = false;
                crate::platform::dispatch_client_mining_predict(s, dig, &mut cancelled);
                assert_eq!(cancelled, refused, "{mode:?}");
            }
        },
    );
}
