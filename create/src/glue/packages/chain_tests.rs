use super::*;
use crate::glue::kinetics::register_kinetics;
use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
use crate::glue::world::{note_level, with_test_world};
use crate::platform::prelude::PlayersHost as _;
use crate::platform::{BlockUpdateFlags, GameMode};

const CREATE: &str = "create:chain_conveyor[waterlogged=false]";
const ADDON: &str = "addon:chain_conveyor[waterlogged=false,finish=bare]";
const PLAYER: u128 = 7;
const A: [i32; 3] = [4, 64, 4];
/// 20 and 10 blocks away, in other columns: 8 and 4 chains.
const B: [i32; 3] = [24, 64, 4];
const C: [i32; 3] = [4, 64, 14];
const BROKEN: BlockUpdateFlags = BlockUpdateFlags::NEIGHBORS;
const CLEARED: BlockUpdateFlags = BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;

fn register(r: &mut dyn Registrar) {
    register_kinetics(r);
    states::add_alias(r, "addon:chain_conveyor", Block::ChainConveyor).unwrap();
}

/// `run` with Create's conveyors, then with another mod's.
fn each_kind(test: &str, run: impl Fn(&mut TestServer, &'static str)) {
    isolated_assembly(&format!("glue::packages::chain_tests::{test}"), || {
        let (mut s, world) = TestServer::with_extra_states_and_items(
            &[(CREATE, 0), (ADDON, 0)],
            &["minecraft:iron_chain"],
            register,
        );
        with_test_world(world, || {
            note_level(s.level().level, 0);
            s.join(PLAYER);
            for name in [CREATE, ADDON] {
                run(&mut s, name);
            }
        });
    });
}

fn write(s: &mut TestServer, pos: [i32; 3], is: &str, flags: BlockUpdateFlags) {
    let old = s.level().block(pos);
    s.place(pos, is);
    let new = s.level().block(pos);
    Packages.block_changed(0, pos, old, new, flags);
}

fn tick(s: &mut TestServer) {
    level_tick(&mut s.level());
}

/// A joined to B and to C, a package going round A, one from A to B and one from B to A.
fn joined(s: &mut TestServer, name: &str) {
    s.empty(PLAYER);
    for pos in [A, B, C] {
        write(s, pos, AIR, CLEARED);
    }
    tick(s);
    for pos in [A, B, C] {
        write(s, pos, name, BROKEN);
    }
    tick(s);
    let p = || parcel(s.package());
    with(0, |pk| {
        assert!(pk.chains.connect(A, B) && pk.chains.connect(A, C));
        let on = |k| vec![(k, vec![(2.0, p())])];
        pk.chains
            .load_packages(A, vec![(10.0, p())], on([20, 0, 0]));
        pk.chains.load_packages(B, Vec::new(), on([-20, 0, 0]));
    });
    s.dropped.clear();
    s.dropped_items.clear();
}

/// The chains and packages dropped since the last look.
fn dropped(s: &mut TestServer) -> (usize, usize) {
    let chains = s.dropped_items.iter().filter(|x| x.1.ends_with("_chain"));
    let chains = chains.count();
    let all = s.dropped.len();
    s.dropped.clear();
    s.dropped_items.clear();
    (chains, all - chains)
}

fn chains_held(s: &TestServer) -> u32 {
    let held = s.carried(PLAYER);
    let chains = held.iter().filter(|x| x.0 == "minecraft:iron_chain");
    chains.map(|x| x.1).sum()
}

/// Broken by the player through the mod's own hook.
fn break_as(s: &mut TestServer, pos: [i32; 3], mode: GameMode, refused: bool) {
    s.set_game_mode(PLAYER, mode);
    s.act(PLAYER, None);
    let state = s.state(CREATE);
    let (mut exp, mut cancelled) = (None, false);
    crate::platform::dispatch_break_block(s, pos, state, &mut exp, &mut cancelled);
    if !refused {
        write(s, pos, AIR, BROKEN);
    }
}

fn sneak_wrench(s: &mut TestServer, pos: [i32; 3], mode: GameMode) {
    s.set_game_mode(PLAYER, mode);
    s.act(PLAYER, None);
    let mut lv = s.level();
    let player = lv.host.players().acting_player().unwrap();
    let block = Block::ChainConveyor;
    assert!(!Packages.wrench_used(&mut lv, player, pos, block, Dir::Up, [0.0; 3], true));
}

#[test]
fn a_broken_conveyor_drops_each_chain_once() {
    each_kind("a_broken_conveyor_drops_each_chain_once", |s, name| {
        joined(s, name);
        write(s, A, AIR, BROKEN);
        tick(s);
        let spread = s.dropped_items.iter().filter(|x| x.1.ends_with("_chain"));
        let spread: Vec<_> = spread.map(|x| x.0).collect();
        assert!(spread.iter().any(|p| p[0] > 20.0) && spread.iter().any(|p| p[2] > 10.0));
        assert_eq!(dropped(s), (12, 3), "{name}");
        for pos in [B, C] {
            write(s, pos, AIR, BROKEN);
        }
        tick(s);
        assert_eq!(dropped(s), (0, 0), "{name}: the other ends");
        // Both ends in one explosion.
        joined(s, name);
        write(s, B, AIR, BROKEN);
        write(s, A, AIR, BROKEN);
        tick(s);
        assert_eq!(dropped(s), (12, 3), "{name}: both ends at once");
        // `cancelDrops`.
        joined(s, name);
        CHAINS_KEPT.with_borrow_mut(|k| k.push((0, A)));
        write(s, A, AIR, BROKEN);
        tick(s);
        assert_eq!(dropped(s), (0, 3), "{name}: packages only");
    });
}

/// [`joined`] without packages, whose entities the whole mod would spawn.
fn chained(s: &mut TestServer) {
    joined(s, CREATE);
    with(0, |pk| [A, B].map(|p| pk.chains.clear_packages(p)));
}

#[test]
fn a_creative_player_s_conveyor_drops_no_chains() {
    isolated_assembly(
        "glue::packages::chain_tests::a_creative_player_s_conveyor_drops_no_chains",
        || {
            let items = ["minecraft:iron_chain"];
            let (mut s, world) = TestServer::with_create(&[(CREATE, 0)], &items);
            with_test_world(world, || {
                let s = &mut s;
                note_level(s.level().level, 0);
                s.join(PLAYER);
                chained(s);
                break_as(s, A, GameMode::Creative, false);
                tick(s);
                assert_eq!(dropped(s), (0, 0));
                chained(s);
                break_as(s, A, GameMode::Survival, false);
                tick(s);
                assert_eq!(dropped(s), (12, 0));
                // A creative break that came to nothing leaves nothing behind.
                chained(s);
                break_as(s, A, GameMode::Creative, true);
                break_as(s, A, GameMode::Survival, false);
                tick(s);
                assert_eq!(dropped(s), (12, 0));
                chained(s);
                break_as(s, A, GameMode::Creative, true);
                tick(s);
                write(s, A, AIR, BROKEN);
                tick(s);
                assert_eq!(dropped(s), (12, 0));
            });
        },
    );
}

#[test]
fn a_sneaking_wrench_hands_the_chains_over() {
    each_kind("a_sneaking_wrench_hands_the_chains_over", |s, name| {
        for (mode, chains) in [(GameMode::Survival, 12), (GameMode::Creative, 0)] {
            joined(s, name);
            sneak_wrench(s, A, mode);
            write(s, A, AIR, BROKEN);
            tick(s);
            assert_eq!(chains_held(s), chains, "{name} {mode:?}");
            assert_eq!(dropped(s), (0, 3), "{name} {mode:?}");
        }
    });
}

#[test]
fn a_sneaking_wrench_shows_the_chains_break_once() {
    isolated_assembly(
        "glue::packages::chain_tests::a_sneaking_wrench_shows_the_chains_break_once",
        || {
            let chain = "minecraft:iron_chain[axis=y,waterlogged=false]";
            let (mut s, world) =
                TestServer::with_create(&[(CREATE, 0), (chain, 0)], &["minecraft:iron_chain"]);
            with_test_world(world, || {
                let s = &mut s;
                note_level(s.level().level, 0);
                s.join(PLAYER);
                chained(s);
                s.particles.clear();
                sneak_wrench(s, A, GameMode::Survival);
                let want: usize = [[20, 0, 0], [0, 0, 10]]
                    .into_iter()
                    .map(chain::destroy_particles)
                    .sum();
                assert_eq!(s.particles.len(), want);
                write(s, A, AIR, BROKEN);
                tick(s);
                assert_eq!(s.particles.len(), want);
            });
        },
    );
}

#[test]
fn a_command_clears_a_conveyor_with_what_it_holds() {
    each_kind(
        "a_command_clears_a_conveyor_with_what_it_holds",
        |s, name| {
            joined(s, name);
            write(s, A, AIR, CLEARED);
            tick(s);
            // The one on its way from B was B's.
            assert_eq!(dropped(s), (0, 1), "{name}");
            assert!(connections(0, B).is_empty());
        },
    );
}

#[test]
fn conveyors_a_command_clears_together_drop_nothing_of_each_other() {
    each_kind(
        "conveyors_a_command_clears_together_drop_nothing_of_each_other",
        |s, name| {
            joined(s, name);
            for pos in [A, B] {
                write(s, pos, AIR, CLEARED);
            }
            tick(s);
            assert_eq!(dropped(s), (0, 0), "{name}");
            assert!(connections(0, C).is_empty());
        },
    );
}

#[test]
fn conveyors_moved_in_one_tick_have_everything_once() {
    each_kind(
        "conveyors_moved_in_one_tick_have_everything_once",
        |s, name| {
            let up = |pos: [i32; 3]| [pos[0], pos[1] + 9, pos[2]];
            for (back, broken, want) in [
                (false, false, (0, 0)),
                (true, false, (0, 0)),
                (false, true, (8, 3)),
            ] {
                joined(s, name);
                write(s, C, AIR, BROKEN);
                tick(s);
                dropped(s);
                let data = [A, B].map(|pos| {
                    let mut fields = crate::glue::entity_data::Entities::new();
                    let own = own_data(&s.level(), &|p| *p == pos).unwrap();
                    crate::glue::entity_data::split(&own, "Pos", &SAVED, &mut fields);
                    fields.remove(&pos).unwrap()
                });
                for pos in [A, B] {
                    write(s, pos, AIR, CLEARED);
                    write(s, up(pos), name, BROKEN);
                }
                let mut copies = [A, B].map(up);
                if back {
                    for pos in [A, B] {
                        write(s, up(pos), AIR, CLEARED);
                        write(s, pos, name, BROKEN);
                    }
                    copies = [A, B];
                }
                if broken {
                    for pos in copies {
                        write(s, pos, AIR, BROKEN);
                    }
                }
                for (pos, data) in copies.into_iter().zip(&data) {
                    Packages.load_entity(&mut s.level(), pos, Block::ChainConveyor, data);
                }
                tick(s);
                assert_eq!(dropped(s), want, "{name} {back} {broken}");
                for pos in copies {
                    write(s, pos, AIR, BROKEN);
                }
                tick(s);
                let left = (8 - want.0, 3 - want.1);
                assert_eq!(dropped(s), left, "{name} {back} {broken}: left");
            }
        },
    );
}

#[test]
fn another_mod_s_conveyor_put_in_place_of_create_s_is_a_new_one() {
    each_kind(
        "another_mod_s_conveyor_put_in_place_of_create_s_is_a_new_one",
        |s, name| {
            joined(s, name);
            let other = if name == CREATE { ADDON } else { CREATE };
            write(s, A, other, BROKEN);
            tick(s);
            assert_eq!(dropped(s), (12, 3), "{name}");
            assert!(with(0, |pk| pk.chains.conveyors.contains_key(&A)));
            assert!(connections(0, A).is_empty() && connections(0, B).is_empty());
        },
    );
}

#[test]
fn a_far_end_not_loaded_is_loaded_to_let_go() {
    each_kind("a_far_end_not_loaded_is_loaded_to_let_go", |s, name| {
        for wrench in [false, true] {
            joined(s, name);
            let saved = own_data(&s.level(), &|p| *p == B).unwrap();
            chunk_unload(0, [B[0] >> 4, B[2] >> 4]);
            s.unloaded.insert([B[0] >> 4, B[2] >> 4]);
            if wrench {
                sneak_wrench(s, A, GameMode::Survival);
                assert_eq!(chains_held(s), 12);
            }
            write(s, A, AIR, BROKEN);
            tick(s);
            assert!(s.unloaded.is_empty(), "{name}: loaded");
            let _ = dropped(s);
            // The column's data, which the load brings.
            chunk_load(&mut s.level(), &saved);
            tick(s);
            assert!(connections(0, B).is_empty(), "{name}");
            assert_eq!(dropped(s), (0, 1), "{name}: what hung on it");
            write(s, B, AIR, BROKEN);
            tick(s);
            assert_eq!(dropped(s), (0, 0), "{name}");
        }
    });
}

#[test]
fn a_loaded_conveyor_keeps_the_chains_whose_other_end_is_still_to_come() {
    each_kind(
        "a_loaded_conveyor_keeps_the_chains_whose_other_end_is_still_to_come",
        |s, name| {
            joined(s, name);
            let data = [A, B].map(|at| own_data(&s.level(), &|p| *p == at).unwrap());
            for at in [A, B] {
                chunk_unload(0, [at[0] >> 4, at[2] >> 4]);
            }
            for data in &data {
                chunk_load(&mut s.level(), data);
                tick(s);
            }
            assert_eq!(connections(0, A).len(), 2, "{name}");
            assert_eq!(connections(0, B).len(), 1, "{name}");
            assert_eq!(dropped(s), (0, 0), "{name}");
            write(s, A, AIR, BROKEN);
            tick(s);
            assert_eq!(dropped(s).0, 12, "{name}");
        },
    );
}

/// `playerWillDestroy` runs for a player's own break, not for the wrench's question: a conveyor that
/// stays drops its chains when it is broken later.
#[test]
fn a_wrench_s_question_keeps_no_chains() {
    use crate::glue::deployer_clicks::{PLAYER, place, run};
    run(
        "glue::packages::chain_tests::a_wrench_s_question_keeps_no_chains",
        &[(CREATE, 0)],
        &[],
        |s| {
            place(s, A, CREATE);
            s.act(PLAYER, None);
            s.set_game_mode(PLAYER, GameMode::Creative);
            let host: &mut dyn ServerHost = s;
            let player = host.players().acting_player().unwrap();
            let kept = || CHAINS_KEPT.with_borrow(|k| k.contains(&(0, A)));
            let mut lv = ServerLevel::new(host, "minecraft:overworld").unwrap();
            assert!(!crate::glue::items::wrench::refused(&mut lv, player, A));
            assert!(!kept());
            assert_eq!(player.break_canceled(host, A), Some(false));
            assert!(kept(), "broken by hand");
        },
    );
}

#[test]
fn a_player_joins_two_conveyors_for_their_chains() {
    each_kind(
        "a_player_joins_two_conveyors_for_their_chains",
        |s, name| {
            s.standing.push((PLAYER, [6.5, 64.0, 6.5]));
            let asks = |s: &mut TestServer, held: u32, mode, k: [i32; 3]| {
                s.empty(PLAYER);
                s.set_game_mode(PLAYER, mode);
                let stack = s.stack_of("minecraft:iron_chain", held);
                s.act(PLAYER, Some(&stack));
                let player = s.player(PLAYER).unwrap();
                let m: Vec<u8> = A.into_iter().chain(k).flat_map(i32::to_le_bytes).collect();
                assert!(Packages.client_message(s, player, chain_preview::CONNECT, &m));
                let joined = connections(0, A).contains(&k);
                (joined, chains_held(s))
            };
            joined(s, name);
            with(0, |pk| {
                pk.chains.disconnect(A, B, &mut Vec::new());
                pk.chains.disconnect(A, C, &mut Vec::new());
            });
            let (to_b, to_c) = ([20, 0, 0], [0, 0, 10]);
            let survival = GameMode::Survival;
            assert_eq!(asks(s, 7, survival, to_b), (false, 7), "{name}: too few");
            assert_eq!(
                asks(s, 9, GameMode::Adventure, to_b),
                (false, 9),
                "{name}: may not build"
            );
            assert_eq!(asks(s, 9, survival, [20, 1, 0]), (false, 9), "{name}: air");
            assert_eq!(asks(s, 9, survival, [0; 3]), (false, 9), "{name}: itself");
            assert_eq!(asks(s, 9, survival, to_b), (true, 1), "{name}");
            assert_eq!(asks(s, 9, survival, to_b), (true, 9), "{name}: again");
            assert_eq!(asks(s, 1, GameMode::Creative, to_c), (true, 1), "{name}");
            assert_eq!(connections(0, C), [[0, 0, -10]], "{name}");
        },
    );
}
