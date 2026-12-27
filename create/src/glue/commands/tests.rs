//! `/create` commands on the fake server.

use super::*;
use crate::glue::contraptions::superglue;
use crate::glue::trains::riding::{self, tests::one_car_train};
use crate::glue::trains::test_server::{TestServer, isolated_assembly};
use crate::glue::world::{with_test_world, with_world};
use crate::platform::prelude::PlayersHost as _;
use crate::platform::{CommandArgument, Compound, DimensionKey};
use create_engine::glue::Glue;
use create_engine::train_controls::Target;

fn call(words: &str, arguments: Vec<(&str, CommandArgumentValue)>) -> CommandInvocation {
    CommandInvocation::new(
        words.split(' ').map(str::to_owned).collect(),
        arguments
            .into_iter()
            .map(|(name, value)| CommandArgument::new(name.to_owned(), value))
            .collect(),
        DimensionKey::OVERWORLD,
        [0.5, 64.0, 0.5],
        [0.0; 2],
    )
}

#[test]
fn every_command_there_is_to_type_does_something() {
    let (mut s, world) = TestServer::with_carts(&[], |_| {});
    with_test_world(world, || {
        let utilities = UTILITIES.iter().map(|u| format!("util {u}"));
        for usage in USAGES.iter().map(|(u, _)| (*u).to_owned()).chain(utilities) {
            let words: Vec<&str> = usage
                .split(' ')
                .filter(|w| w.chars().all(|c| c.is_ascii_lowercase()))
                .collect();
            for root in ["create", "c"] {
                let call = call(&format!("{root} {}", words.join(" ")), Vec::new());
                assert!(run(&mut s, &call).is_some(), "{usage}");
            }
        }
        assert!(run(&mut s, &call("create debuginfo", Vec::new())).is_none());
    });
}

/// `requires(cs -> cs.hasPermission(..))` of `AllCommands` and its commands.
#[test]
fn only_highlight_and_overlay_are_for_everyone() {
    let (mut s, _world) = TestServer::with_carts(&[], |_| {});
    let mut commands = Vec::new();
    Commands.register_commands(&mut s, &mut commands);
    assert_eq!(commands.len(), 2 * (USAGES.len() + 2 * UTILITIES.len()));
    for c in commands {
        let everyone = matches!(c.usage.split(' ').nth(1), Some("highlight" | "overlay"));
        assert_eq!(c.level, if everyone { 0 } else { 2 }, "{}", c.usage);
    }
}

#[test]
fn a_removed_train_lets_its_riders_off_and_is_gone_for_good() {
    use crate::api::contraptions as api;
    const BENCH: &str = "example:bench";
    isolated_assembly(
        "glue::commands::tests::a_removed_train_lets_its_riders_off_and_is_gone_for_good",
        || {
            let (mut s, mut world) = TestServer::with_extra_states(&[], &[(BENCH, 0)], |r| {
                r.block_key(BENCH);
                api::register_seat(r, BENCH).unwrap();
            });
            let id = one_car_train(&mut world);
            let other = one_car_train(&mut world);
            let key = |id: u32| {
                let train = |w: &mut create_engine::world::CreateWorld| {
                    let t = w.railway.trains.iter().find(|t| t.id == id);
                    t.map(|t| t.key)
                };
                with_world(train).flatten()
            };
            s.fake.join(7, 107);
            s.standing.push((7, [2.5, 65.0, 0.5]));
            with_test_world(world, || {
                with_world(|w| {
                    for (t, key) in w.railway.trains.iter_mut().zip([0xA1, 0xB2]) {
                        t.key = key;
                    }
                });
                let player = s.player(7).unwrap().entity();
                let at = Target {
                    train: id,
                    car: 0,
                    local: [0, 1, 0],
                };
                assert!(riding::sit_entity(&mut s, 0, player, at));
                assert!(player.vehicle(&s).is_some());
                let uuid = report::uuid_text(0xA1);
                let remove = call(
                    "create train remove",
                    vec![("train", CommandArgumentValue::String(uuid))],
                );
                crate::glue::trains::take_railway_unsaved();
                assert_eq!(run(&mut s, &remove), Some(Ok(1)));
                assert!(crate::glue::trains::take_railway_unsaved(), "it is saved");
                assert_eq!(player.vehicle(&s), None);
                assert!(riding::riders_of(id).is_empty());
                assert_eq!((key(id), key(other)), (None, Some(0xB2)));
                assert_eq!(run(&mut s, &remove), Some(Ok(0)), "it is gone");
            });
        },
    );
}

#[test]
fn cloned_glue_is_the_part_in_the_area() {
    isolated_assembly(
        "glue::commands::tests::cloned_glue_is_the_part_in_the_area",
        || {
            let (mut s, world) = TestServer::with_carts(&[], |_| {});
            with_test_world(world, || {
                superglue::command_glue(&mut s.level(), Glue::span([1, 64, 1], [6, 64, 1]));
                superglue::command_glue(&mut s.level(), Glue::span([1, 64, 9], [2, 64, 9]));
                let area = Glue::span([3, 64, 0], [8, 65, 2]);
                assert_eq!(superglue::clone_glue(&mut s.level(), &area, [0, 3, 0]), 1);
                let last = with_world(|w| w.dims[0].glue.last().copied()).flatten();
                assert_eq!(last, Some(Glue::span([3, 67, 1], [6, 67, 1])));
            });
        },
    );
}

#[test]
fn an_entity_never_comes_to_sit_on_itself() {
    let (mut s, world) = TestServer::with_carts(&[], |_| {});
    with_test_world(world, || {
        let [a, b] = [98, 99].map(|u| s.mob("minecraft:villager", u, Compound::new()));
        let mut mount = |rider, vehicle| {
            let places = vec![
                ("rider", CommandArgumentValue::Entity(rider)),
                ("vehicle", CommandArgumentValue::Entity(vehicle)),
            ];
            assert_eq!(run(&mut s, &call("c passenger", places)), Some(Ok(1)));
            [a, b].map(|e| e.vehicle(&s))
        };
        assert_eq!(mount(a, b), [Some(b), None]);
        assert_eq!(mount(b, a), [Some(b), None]);
        assert_eq!(mount(a, a), [Some(b), None]);
    });
}

#[test]
fn only_minecarts_are_coupled() {
    let positions = [[1.5, 64.0, 0.5], [4.5, 64.0, 0.5]];
    let (mut s, world) = TestServer::with_carts(&positions, |_| {});
    with_test_world(world, || {
        let mob = s.mob("minecraft:villager", 99, Compound::new());
        let cart = crate::platform::prelude::EntitiesHost::entity(&s, 1).unwrap();
        for carts in [vec![cart], vec![cart, mob], vec![cart, cart, cart]] {
            let list = vec![("carts", CommandArgumentValue::Entities(carts))];
            assert!(matches!(
                run(&mut s, &call("c coupling add", list)),
                Some(Err(_))
            ));
        }
    });
}
