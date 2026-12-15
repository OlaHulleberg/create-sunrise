//! What clients are shown of a block goes with its block entity: one put back on the same place is
//! shown again, and one that lands shows nothing that has left it.

use super::fluids::pipes::finish_ticks;
use super::fluids::{Fluids, TANK, Tanks};
use super::packages::Packages;
use super::subsystem::Subsystem as _;
use super::trains::railway::Trains;
use super::trains::test_server::{AIR, TestServer, isolated_assembly};
use super::world::{note_level, with_test_world, with_world};
use super::{contraptions, kinetics, states};
use crate::platform::{BlockUpdateFlags, Compound, Tag};
use create_engine::kinetics::Dir;

const AT: [i32; 3] = [4, 64, 4];
const DRAIN: &str = "create:item_drain";
const DRAIN_ITEM: &str = "DrainItem";
const GOLD: &str = "minecraft:gold_ingot";

/// A block and the key its clients are shown it by.
const SHOWN: [(&str, &str); 7] = [
    ("create:track_observer[powered=false]", "TrackMark"),
    (
        "create:track_signal[powered=false,type=entry_signal]",
        "TrackMark",
    ),
    ("create:package_frogport", "Frog"),
    ("create:white_postbox[facing=north,open=false]", "Flag"),
    (
        "create:packager[facing=up,linked=false,powered=false]",
        "Tray",
    ),
    ("create:spout", TANK),
    (DRAIN, TANK),
];

fn in_world(test: &str, run: impl Fn(&mut TestServer)) {
    isolated_assembly(&format!("glue::shown_tests::{test}"), || {
        let extra = SHOWN.map(|(name, _)| (name, 0));
        let (mut s, world) = TestServer::with_create(&extra, &[GOLD]);
        with_test_world(world, || {
            note_level(s.level().level, 0);
            s.whole_transactions = true;
            run(&mut s);
        });
    });
}

fn notice(s: &TestServer, was: &str, is: &str) {
    let [was, is] = [was, is].map(|n| states::id_or_none(s.state(n)));
    super::block_changed(0, AT, was, is, BlockUpdateFlags::NEIGHBORS);
}

/// `name` stands at [`AT`] with a new block entity holding `data`.
fn stand(s: &mut TestServer, name: &str, data: Compound) {
    s.container(AT, name, 18);
    s.with_entity(AT, name, kinetics::kind().unwrap(), data);
}

fn tick(s: &mut TestServer) {
    s.game_time += 10;
    Packages.level_tick(&mut s.level());
    Trains.level_tick(&mut s.level());
    Tanks.level_tick(&mut s.level());
    finish_ticks(&mut s.level());
}

fn shown(s: &TestServer, key: &str) -> Option<Tag> {
    s.entity_data.get(&AT)?.get(&key.into()).cloned()
}

#[test]
fn a_block_put_back_is_shown_again() {
    in_world("a_block_put_back_is_shown_again", |s| {
        for (name, key) in SHOWN {
            for _ in 0..2 {
                stand(s, name, Compound::new());
                notice(s, AIR, name);
                tick(s);
                assert!(shown(s, key).is_some(), "{name}");
                s.place(AT, AIR);
                s.entity_data.remove(&AT);
                notice(s, name, AIR);
                tick(s);
            }
        }
    });
}

fn hold(stack: bool) {
    with_world(|w| {
        let d = w.dims[0].drains.get_mut(&AT).unwrap();
        d.held = None;
        if stack {
            create_engine::drain::insert(d, GOLD, 9, Dir::North, &[]);
        }
    });
}

fn stack_shown(s: &TestServer) -> bool {
    matches!(shown(s, DRAIN_ITEM), Some(Tag::List(l)) if !l.is_empty())
}

/// A stack that leaves as its drain lands is shown no more, whatever the drain landed on.
#[test]
fn a_drain_that_lands_shows_no_stack_that_left() {
    in_world("a_drain_that_lands_shows_no_stack_that_left", |s| {
        let other = "create:spout";
        for (stood, left_at_once) in [AIR, other, DRAIN]
            .into_iter()
            .flat_map(|n| [(n, false), (n, true)])
        {
            let what = format!("on {stood}, at once {left_at_once}");
            if stood != AIR {
                stand(s, stood, Compound::new());
                notice(s, AIR, stood);
                tick(s);
            }
            s.held_notices = Some(Vec::new());
            let state = contraptions::num(s.state(DRAIN));
            let landed = contraptions::put_back_blocks(&mut s.level(), &[(AT, state)]);
            assert!(landed.contains(&AT), "{what}");
            // What it showed as it was taken comes with it.
            let gold = Tag::List(vec![Tag::String(GOLD.into())]);
            stand(s, DRAIN, Compound::from([(DRAIN_ITEM.into(), gold)]));
            hold(!left_at_once);
            finish_ticks(&mut s.level());
            assert_eq!(stack_shown(s), !left_at_once, "{what}");
            hold(false);
            s.release_notices();
            finish_ticks(&mut s.level());
            assert!(!stack_shown(s), "{what}");

            s.place(AT, AIR);
            s.entity_data.remove(&AT);
            notice(s, DRAIN, AIR);
            tick(s);
        }
    });
}

/// A world saved with a stack still shown on an empty drain heals as it loads. A drain at rest is
/// looked at once.
#[test]
fn an_empty_drain_is_looked_at_once() {
    in_world("an_empty_drain_is_looked_at_once", |s| {
        stand(s, DRAIN, Compound::new());
        notice(s, AIR, DRAIN);
        finish_ticks(&mut s.level());
        assert_eq!(shown(s, DRAIN_ITEM), None, "nothing to say");

        let gold = || {
            let gold = Tag::List(vec![Tag::String(GOLD.into())]);
            Compound::from([(DRAIN_ITEM.into(), gold)])
        };
        s.entity_data.insert(AT, gold());
        finish_ticks(&mut s.level());
        assert!(stack_shown(s), "not looked at again");

        Fluids.world_closed();
        finish_ticks(&mut s.level());
        assert!(!stack_shown(s));
    });
}
