//! What a player chose for the block they place next, on both sides: an arm's points, an
//! ejector's target, a frogport's chain or a postbox's station, the first of two chain conveyors.

use super::clients::tests::kept;
use super::kinetics;
use super::logistics::arms::{Arms, EJECTOR_TARGET_CHANNEL, POINTS};
use super::packages::Packages;
use super::subsystem::Subsystem as _;
use super::trains::test_server::{AIR, STONE, TestServer, isolated_assembly};
use super::world::{note_level, with_test_world};
use crate::platform::prelude::PlayersHost as _;
use crate::platform::{BlockUpdateFlags, Compound, DimensionKey, LevelRef};
use create_engine::kinetics::Dir;

const FROG_TARGET: &str = "create:frogport_target";
const CONVEYOR: &str = "create:chain_conveyor[waterlogged=false]";
const STATION: &str = "create:track_station[assembling=false]";
const DEPOT: &str = "create:depot[waterlogged=false]";
const ARM: &str = "create:mechanical_arm";
const EJECTOR: &str = "create:weighted_ejector";
const CHAIN: &str = "minecraft:iron_chain";
const AT: [i32; 3] = [4, 64, 4];
const ANNA: u128 = 1;
const BEN: u128 = 2;

/// A choice: the block, what is in hand, how it is made, and what a client is sent once it is
/// gone.
struct Choice {
    block: &'static str,
    held: &'static str,
    choose: fn(&mut TestServer, u128, &Choice),
    channel: &'static str,
    none: &'static [u8],
    /// Whether it ends when the item is put away.
    in_hand: bool,
    /// Whether it ends when the block is gone.
    stands: bool,
}

fn click(s: &mut TestServer, player: u128, c: &Choice) {
    let stack = s.stack_of(c.held, 5);
    let at = [4.5, 65.0, 4.5];
    let _ = s.click(player, Some(&stack), (AT, Dir::Up, at), &[]);
}

fn message(s: &mut TestServer, player: u128, bytes: &[u8]) {
    let stack = s.stack_of(CHAIN, 5);
    s.act(player, Some(&stack));
    let player = s.player(player).unwrap();
    assert!(Packages.client_message(s, player, FROG_TARGET, bytes));
}

fn station(s: &mut TestServer, player: u128, _: &Choice) {
    let mut m = vec![b'P'];
    m.extend(AT.iter().flat_map(|v| v.to_le_bytes()));
    message(s, player, &m);
}

fn chain(s: &mut TestServer, player: u128, _: &Choice) {
    let mut m: Vec<u8> = AT.iter().flat_map(|v| v.to_le_bytes()).collect();
    m.extend(0f32.to_le_bytes());
    m.push(0);
    m.extend([4.5f64, 64.5, 4.5].iter().flat_map(|v| v.to_le_bytes()));
    message(s, player, &m);
}

const CHOICES: [Choice; 5] = [
    Choice {
        block: DEPOT,
        held: ARM,
        choose: click,
        channel: POINTS,
        none: &[0],
        in_hand: true,
        stands: true,
    },
    Choice {
        block: STONE,
        held: EJECTOR,
        choose: click,
        channel: EJECTOR_TARGET_CHANNEL,
        none: &[],
        in_hand: true,
        stands: false,
    },
    Choice {
        block: STATION,
        held: CHAIN,
        choose: station,
        channel: FROG_TARGET,
        none: &[],
        in_hand: false,
        stands: true,
    },
    Choice {
        block: CONVEYOR,
        held: CHAIN,
        choose: chain,
        channel: FROG_TARGET,
        none: &[],
        in_hand: false,
        stands: true,
    },
    Choice {
        block: CONVEYOR,
        held: CHAIN,
        choose: click,
        channel: "",
        none: &[],
        in_hand: false,
        stands: true,
    },
];

fn put(s: &mut TestServer, name: &str) {
    let was = s.blocks.get(&AT).copied();
    let was = was.map_or(0, super::states::id_or_none);
    s.place(AT, name);
    let is = super::states::id_or_none(s.state(name));
    super::block_changed(0, AT, was, is, BlockUpdateFlags::NEIGHBORS);
    if name != AIR && name != STONE {
        s.set_entity_kind(AT, kinetics::kind().unwrap());
        s.set_entity_data(AT, Compound::new());
    }
    tick(s);
}

fn tick(s: &mut TestServer) {
    s.game_time += 1;
    Arms.level_tick(&mut s.level());
    Packages.level_tick(&mut s.level());
}

/// Each choice made by both players, then `then` done to Anna alone.
fn chosen(test: &str, then: impl Fn(&mut TestServer, &Choice, &str)) {
    isolated_assembly(&format!("glue::choices_tests::{test}"), || {
        let extra = [(DEPOT, 0), (STATION, 0), (CONVEYOR, 0)];
        let items = [ARM, EJECTOR, CHAIN];
        let (mut s, world) = TestServer::with_create(&extra, &items);
        with_test_world(world, || {
            note_level(s.level().level, 0);
            s.online = vec![ANNA, BEN];
            for c in &CHOICES {
                let what = format!("{} on {} ({})", c.held, c.block, c.channel);
                put(&mut s, AIR);
                put(&mut s, c.block);
                s.sneaking = c.held == EJECTOR;
                for (uuid, id) in [(ANNA, 100), (BEN, 101)] {
                    s.fake.join(uuid, id);
                    crate::joined(&mut s, uuid);
                    let stack = s.stack_of(c.held, 5);
                    s.act(uuid, Some(&stack));
                    tick(&mut s);
                    let before = kept(uuid).unwrap();
                    s.sent.clear();
                    (c.choose)(&mut s, uuid, c);
                    assert_eq!(kept(uuid), Some(before + 1), "{what}: chosen");
                }
                tick(&mut s);
                assert!(!told_none(&s, ANNA, c), "{what}: kept while it is good");
                s.sent.clear();
                then(&mut s, c, &what);
            }
        });
    });
}

fn told_none(s: &TestServer, player: u128, c: &Choice) -> bool {
    let last = s.sent.iter().rfind(|m| m.0 == player && m.1 == c.channel);
    last.is_some_and(|m| m.2 == c.none)
}

/// Whether Anna's choice, and it alone, ended.
#[track_caller]
fn ended(s: &TestServer, c: &Choice, before: [Option<usize>; 2], ends: bool, what: &str) {
    let now = [ANNA, BEN].map(kept);
    let left = before[0].map(|n| n - usize::from(ends));
    assert_eq!(now, [left, before[1]], "{what}: the server's");
    if !c.channel.is_empty() {
        assert_eq!(told_none(s, ANNA, c), ends, "{what}: the client's");
        assert!(!told_none(s, BEN, c), "{what}: another player's client");
    }
}

#[test]
fn a_choice_ends_when_its_item_is_put_away() {
    chosen("a_choice_ends_when_its_item_is_put_away", |s, c, what| {
        let before = [ANNA, BEN].map(kept);
        s.empty(ANNA);
        tick(s);
        ended(s, c, before, c.in_hand, what);
    });
}

#[test]
fn a_choice_ends_when_its_item_goes_to_another_slot() {
    chosen(
        "a_choice_ends_when_its_item_goes_to_another_slot",
        |s, c, what| {
            let before = [ANNA, BEN].map(kept);
            let stack = s.stack_of(c.held, 5);
            let player = s.player(ANNA).unwrap();
            player.set_inventory_slot(s, 3, Some(stack)).unwrap();
            s.fake.players.get_mut(ANNA).unwrap().selected_slot = 3;
            tick(s);
            ended(s, c, before, c.in_hand, what);
            s.fake.players.get_mut(ANNA).unwrap().selected_slot = 0;
        },
    );
}

#[test]
fn a_dead_players_choice_ends_with_the_hand_that_made_it() {
    chosen(
        "a_dead_players_choice_ends_with_the_hand_that_made_it",
        |s, c, what| {
            let before = [ANNA, BEN].map(kept);
            s.dead = vec![s.player(ANNA).unwrap().entity()];
            tick(s);
            ended(s, c, before, c.in_hand, what);
            s.dead.clear();
        },
    );
}

#[test]
fn a_choice_ends_with_the_block_chosen() {
    chosen("a_choice_ends_with_the_block_chosen", |s, c, what| {
        s.unloaded.insert([0, 0]);
        let before = [ANNA, BEN].map(kept);
        if c.channel == FROG_TARGET || c.channel.is_empty() {
            tick(s);
            ended(s, c, before, false, &format!("{what}, not loaded"));
        }
        s.unloaded.clear();
        put(s, AIR);
        let now = [ANNA, BEN].map(kept);
        assert_eq!(now, before.map(|n| n.map(|n| n - usize::from(c.stands))));
        for player in [ANNA, BEN] {
            assert_eq!(
                told_none(s, player, c),
                c.stands && !c.channel.is_empty(),
                "{what}"
            );
        }
    });
}

#[test]
fn a_choice_ends_as_its_player_changes_dimension() {
    chosen(
        "a_choice_ends_as_its_player_changes_dimension",
        |s, _, what| {
            let ben = kept(BEN);
            let overworld = s.fake.level.level();
            s.nether = true;
            let nether = LevelRef::new(overworld.epoch(), DimensionKey::NETHER);
            s.fake.players.get_mut(ANNA).unwrap().level = nether;
            super::clients::entered_level(s, ANNA);
            assert_eq!([kept(ANNA), kept(BEN)], [Some(0), ben], "{what}");
            s.fake.players.get_mut(ANNA).unwrap().level = overworld;
            s.nether = false;
        },
    );
}

#[test]
fn nothing_is_kept_for_a_player_who_left() {
    chosen("nothing_is_kept_for_a_player_who_left", |s, _, what| {
        let ben = kept(BEN);
        crate::platform::dispatch_player_logged_out(s, ANNA, "Anna");
        assert_eq!([kept(ANNA), kept(BEN)], [None, ben], "{what}");
    });
}

/// The later of a chain's point and a station is what the next port joins, and one that isn't
/// there is refused.
#[test]
fn a_port_has_one_target() {
    chosen("a_port_has_one_target", |s, c, what| {
        if c.channel != FROG_TARGET {
            return;
        }
        let before = [ANNA, BEN].map(kept);
        (c.choose)(s, ANNA, c);
        ended(s, c, before, false, what);
        let other = if c.block == STATION { chain } else { station };
        other(s, ANNA, c);
        ended(s, c, before, true, what);
    });
}
