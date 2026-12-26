//! Super glue in the off hand, and the area a hit takes off, on the server.

use super::superglue::{self, CHANNEL, EFFECT, ITEM, bytes};
use crate::glue::deployer_clicks::{PLAYER, place, run, run_refused};
use crate::glue::items::set_held;
use crate::glue::trains::test_server::TestServer;
use crate::glue::world::with_world;
use crate::platform::prelude::{ItemsHost as _, PlayersHost as _};
use crate::platform::{BlockPos, GameMode, Hand, ItemStack, Placement, PlayerRef};
use create_engine::glue::Glue;

const STONE: &str = "minecraft:stone";
const OTHER: u128 = 0xB0B;
/// The block looked at from [0.5, 64, 0.5], and the one put down against it.
const ON: [i32; 3] = [0, 65, 3];
const PUT: [i32; 3] = [0, 65, 2];
const ITEMS: &[&str] = &[ITEM, "create:wrench", STONE];

fn stands(s: &mut TestServer, uuid: u128, at: [f64; 3]) {
    s.act(uuid, None);
    s.standing.iter_mut().find(|p| p.0 == uuid).unwrap().1 = at;
    s.online.push(uuid);
}

fn who(s: &TestServer, uuid: u128) -> PlayerRef {
    s.player(uuid).unwrap()
}

/// `uuid` holds glue worn down by `worn` in the off hand.
fn glue(s: &mut TestServer, uuid: u128, worn: u32) {
    let mut stack = s.stack(ITEM, 1);
    stack.set_damage(worn);
    let player = who(s, uuid);
    assert!(set_held(s, player, Hand::Off, Some(stack)));
}

fn off_hand(s: &mut TestServer, uuid: u128) -> Option<ItemStack> {
    let player = who(s, uuid);
    crate::glue::items::held(s, player, Hand::Off)
}

/// `uuid` puts a stone down at `pos`, as `BlockItem.place` does: whether it was let.
fn puts(s: &mut TestServer, uuid: u128, pos: [i32; 3]) -> bool {
    let (state, entity) = (s.state(STONE), who(s, uuid).entity());
    let mut cancelled = false;
    crate::platform::dispatch_entity_place(
        s,
        Some(entity),
        BlockPos::new(pos[0], pos[1], pos[2]),
        state,
        state,
        Placement::Single,
        &mut cancelled,
    );
    if !cancelled {
        place(s, pos, STONE);
    }
    !cancelled
}

fn areas() -> Vec<Glue> {
    with_world(|w| w.dims[0].glue.clone()).unwrap()
}

fn sent(s: &mut TestServer, channel: &str) -> usize {
    let n = s.sent.iter().filter(|(_, c, _)| c == channel).count();
    s.sent.clear();
    n
}

#[test]
fn off_hand_glue_holds_what_is_put_down() {
    run(
        "glue::contraptions::glue_tests::off_hand_glue_holds_what_is_put_down",
        &[],
        ITEMS,
        |s| {
            stands(s, PLAYER, [0.5, 64.0, 0.5]);
            place(s, ON, STONE);
            place(s, [1, 65, 2], STONE);
            // No glue in the off hand: nothing is joined.
            assert!(puts(s, PLAYER, PUT));
            superglue::tick(&mut s.level());
            assert_eq!(areas(), []);

            // The two blocks alone, not the one beside; one charge.
            crate::glue::deployer_clicks::clear(s, PUT);
            glue(s, PLAYER, 0);
            assert!(puts(s, PLAYER, PUT));
            assert_eq!(areas(), []);
            superglue::tick(&mut s.level());
            let joined = [Glue::span(ON, PUT)];
            assert_eq!(areas(), joined);
            assert_eq!(off_hand(s, PLAYER).unwrap().damage(), 1);
            assert_eq!(sent(s, EFFECT), 1);

            // Broken and put down again it is held still: slime, but no charge.
            crate::glue::deployer_clicks::clear(s, PUT);
            assert!(puts(s, PLAYER, PUT));
            superglue::tick(&mut s.level());
            assert_eq!(areas(), joined);
            assert_eq!(off_hand(s, PLAYER).unwrap().damage(), 1);
            assert_eq!(sent(s, EFFECT), 1);
        },
    );
}

#[test]
fn a_block_that_does_not_stand_is_not_glued() {
    run(
        "glue::contraptions::glue_tests::a_block_that_does_not_stand_is_not_glued",
        &[],
        ITEMS,
        |s| {
            stands(s, PLAYER, [0.5, 64.0, 0.5]);
            place(s, ON, STONE);
            glue(s, PLAYER, 0);
            // Not on the face looked at: put down, and not glued.
            assert!(puts(s, PLAYER, [1, 65, 3]));
            superglue::tick(&mut s.level());
            assert_eq!(areas(), []);
            // Gone again before the tick.
            assert!(puts(s, PLAYER, PUT));
            crate::glue::deployer_clicks::clear(s, PUT);
            superglue::tick(&mut s.level());
            assert_eq!(areas(), []);
            assert_eq!(off_hand(s, PLAYER).unwrap().damage(), 0);
            // The glue put away in the meantime.
            assert!(puts(s, PLAYER, PUT));
            let player = who(s, PLAYER);
            assert!(set_held(s, player, Hand::Off, None));
            superglue::tick(&mut s.level());
            assert_eq!(areas(), []);
            // Create's wrench in the main hand.
            crate::glue::deployer_clicks::clear(s, PUT);
            glue(s, PLAYER, 0);
            let wrench = s.stack("create:wrench", 1);
            assert!(set_held(s, player, Hand::Main, Some(wrench)));
            assert!(puts(s, PLAYER, PUT));
            superglue::tick(&mut s.level());
            assert_eq!(areas(), []);
        },
    );
}

#[test]
fn glue_runs_out_and_creative_spends_none() {
    run(
        "glue::contraptions::glue_tests::glue_runs_out_and_creative_spends_none",
        &[],
        ITEMS,
        |s| {
            stands(s, PLAYER, [0.5, 64.0, 0.5]);
            s.fake.join(OTHER, 101);
            stands(s, OTHER, [5.5, 64.0, 0.5]);
            place(s, ON, STONE);
            place(s, [5, 65, 3], STONE);
            // The last charge holds one block of two put down in the same tick.
            let most = {
                let stack = s.stack(ITEM, 1);
                s.max_damage(stack.item()).unwrap()
            };
            glue(s, PLAYER, most - 1);
            assert!(puts(s, PLAYER, PUT));
            assert!(puts(s, PLAYER, [0, 65, 1]));
            // Another player's glue holds their own.
            glue(s, OTHER, 7);
            s.set_game_mode(OTHER, GameMode::Creative);
            assert!(puts(s, OTHER, [5, 65, 2]));
            superglue::tick(&mut s.level());
            assert_eq!(
                areas(),
                [Glue::span(ON, PUT), Glue::span([5, 65, 3], [5, 65, 2])]
            );
            assert_eq!(off_hand(s, PLAYER), None);
            assert_eq!(off_hand(s, OTHER).unwrap().damage(), 7);
        },
    );
}

#[test]
fn a_hit_takes_off_the_area_the_client_names() {
    run(
        "glue::contraptions::glue_tests::a_hit_takes_off_the_area_the_client_names",
        &[],
        ITEMS,
        |s| {
            stands(s, PLAYER, [0.5, 64.0, 0.5]);
            let (near, far) = (
                Glue::span([0, 64, 3], [2, 65, 3]),
                Glue::span([60, 64, 0], [61, 64, 0]),
            );
            with_world(|w| w.dims[0].glue.extend([near, far]));
            let hit = |s: &mut TestServer, g: Glue| {
                let player = who(s, PLAYER);
                let words = [g.min, g.max, [0, 64, 3]].concat();
                superglue::removed(s, player, &bytes(&words)).is_some()
            };
            // Without the glue in hand, one too far, and one that isn't there.
            assert!(!hit(s, near));
            let stack = s.stack(ITEM, 1);
            s.act(PLAYER, Some(&stack));
            assert!(!hit(s, far));
            assert!(!hit(s, Glue::span([0, 64, 3], [1, 65, 3])));
            assert_eq!(areas(), [near, far]);
            assert!(hit(s, near));
            assert_eq!(areas(), [far]);
            assert_eq!(s.sounds, ["create:slime_added"]);
            assert_eq!(sent(s, CHANNEL), 1);
            assert!(!hit(s, near));
        },
    );
}

/// Another mod that refuses the placement leaves nothing glued: its veto is heard by the game
/// whichever mod is asked first.
#[test]
fn a_placement_another_mod_refuses_is_not_glued() {
    run_refused(
        "glue::contraptions::glue_tests::a_placement_another_mod_refuses_is_not_glued",
        &[],
        ITEMS,
        |s| {
            stands(s, PLAYER, [0.5, 64.0, 0.5]);
            place(s, ON, STONE);
            glue(s, PLAYER, 0);
            assert!(!puts(s, PLAYER, PUT));
            superglue::tick(&mut s.level());
            assert_eq!(areas(), []);
            assert_eq!(off_hand(s, PLAYER).unwrap().damage(), 0);
        },
    );
}
