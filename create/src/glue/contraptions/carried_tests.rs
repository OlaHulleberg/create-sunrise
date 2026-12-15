//! Blocks whose state the engine keeps apart from their block entity, taken, saved, landed,
//! refused and left behind by a structure.

use super::actors;
use super::controller::Controller;
use crate::glue::SUBSYSTEMS;
use crate::glue::items::filters;
use crate::glue::kinetics;
use crate::glue::states;
use crate::glue::subsystem::Subsystem as _;
use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
use crate::glue::world::{note_level, with_test_world, with_world};
use crate::platform::{BlockUpdateFlags, Compound, Tag};
use create_engine::controller::Lectern;
use create_engine::elevator::column_of;
use create_engine::kinetics::Dir;
use create_engine::lifts::ContactNames;
use create_engine::network::Place;
use create_engine::observe::Observer;
use create_engine::pos::saturating_add as add;
use std::collections::HashSet;

const A: [i32; 3] = [4, 64, 4];
const B: [i32; 3] = [9, 64, 4];
const KEY: [i32; 3] = [1, 70, 1];
const PLAYER: u128 = 7;

struct Case {
    name: &'static str,
    fill: fn(&mut TestServer, [i32; 3]),
    /// What the engine holds for the block; none for a block it doesn't know.
    held: fn(&mut TestServer, [i32; 3]) -> Option<String>,
    /// What falls where the block could not go back.
    drops: &'static [&'static str],
}

const CASES: &[Case] = &[
    Case {
        name: "create:lectern_controller[facing=north,has_book=true,powered=false]",
        fill: |_, pos| {
            with_world(|w| {
                let l = w.dims[0].lecterns.entry(pos).or_default();
                l.items = vec!["minecraft:stone".into(), "minecraft:dirt".into()];
            });
        },
        held: |_, pos| {
            with_world(|w| Some(format!("{:?}", w.dims[0].lecterns.get(&pos)?.items))).flatten()
        },
        drops: &["create:linked_controller"],
    },
    Case {
        name: "create:elevator_contact[calling=false,facing=north,powered=false,powering=false]",
        fill: |_, pos| {
            with_world(|w| {
                // A floor below, so a name made up again would be another.
                let below = [pos[0], pos[1] - 4, pos[2]];
                let column = column_of(pos, Dir::North);
                let lifts = &mut w.dims[0].lifts;
                lifts.columns.entry(column).or_default().add(below[1]);
                lifts.contacts.entry(below).or_default().short = "0".into();
                lifts.contacts.insert(
                    pos,
                    ContactNames {
                        short: "5".into(),
                        long: "Attic".into(),
                        door: 1,
                        floor: "0".into(),
                    },
                );
            });
        },
        held: |_, pos| {
            with_world(|w| Some(format!("{:?}", w.dims[0].lifts.contacts.get(&pos)?))).flatten()
        },
        drops: &[],
    },
    Case {
        name: "create:schematicannon",
        fill: |_, pos| crate::glue::schematics::fill_cannon(pos),
        held: |s, pos| crate::glue::schematics::cannon_text(s, pos),
        drops: &[],
    },
    Case {
        name: "create:track_observer[powered=false]",
        fill: |s, pos| {
            let filter = filters::filter_of(s, &s.stack_of("create:filter", 1));
            with_world(|w| {
                w.railway.set_observer_filtered(Place { dim: 0, pos }, true);
                w.dims[0].observer_filters.insert(pos, filter);
            });
        },
        held: |_, pos| {
            with_world(|w| {
                assert!(w.dims[0].dropped_filters.is_empty());
                let filter = w.dims[0].observer_filters.get(&pos)?.describe();
                let observer = w.railway.observers.get(&Place { dim: 0, pos })?;
                assert!(observer.filtered);
                Some(filter)
            })
            .flatten()
        },
        drops: &["create:filter"],
    },
    Case {
        name: "create:content_observer[facing=north,powered=true,target=wall]",
        fill: |s, pos| {
            // Lit by what it looks at, which stays behind.
            let now = s.level().game_time();
            with_world(|w| w.dims[0].detectors.observer_look(pos, Some(4), now, true));
        },
        held: |s, pos| {
            let now = s.level().game_time();
            let left = |o: &Observer| {
                o.sustained
                    .map_or(o.off_at.map(|t| t - now), |n| Some(n.into()))
            };
            with_world(|w| {
                Some(format!(
                    "{:?}",
                    left(w.dims[0].detectors.observers.get(&pos)?)
                ))
            })
            .flatten()
        },
        drops: &[],
    },
];

fn in_world(test: &str, run: impl Fn(&mut TestServer, &Case)) {
    isolated_assembly(
        &format!("glue::contraptions::carried_tests::{test}"),
        || {
            let extra: Vec<_> = CASES.iter().map(|c| (c.name, 0)).collect();
            let items = ["create:linked_controller", "create:filter"];
            let (mut s, world) = TestServer::with_extra_states_and_items(
                &extra,
                &items,
                kinetics::register_kinetics,
            );
            with_test_world(world, || {
                note_level(s.level().level, 0);
                for case in CASES {
                    run(&mut s, case);
                }
            });
        },
    );
}

fn notice(s: &TestServer, pos: [i32; 3], was: &str, is: &str) {
    let [was, is] = [was, is].map(|n| states::id_or_none(s.state(n)));
    for sub in SUBSYSTEMS {
        sub.block_changed(0, pos, was, is, BlockUpdateFlags::NEIGHBORS);
    }
}

fn tick(s: &mut TestServer) {
    Controller.level_tick(&mut s.level());
    super::lifts::contact_names(&mut s.level());
    crate::glue::schematics::handle_events(&mut s.level(), 0);
}

/// The block placed at `pos` and filled; what it holds.
fn stand(s: &mut TestServer, case: &Case, pos: [i32; 3]) -> Option<String> {
    s.place(pos, case.name);
    notice(s, pos, AIR, case.name);
    tick(s);
    (case.fill)(s, pos);
    let held = (case.held)(s, pos);
    assert!(held.is_some(), "{}", case.name);
    held
}

fn clear(s: &mut TestServer, case: &Case, pos: [i32; 3]) {
    actors::carry_storage(&mut s.level(), KEY, pos, &[([0; 3], 0)]);
    actors::retain_storage(0, |_| false);
    s.place(pos, AIR);
    notice(s, pos, case.name, AIR);
    tick(s);
    s.dropped_items.clear();
}

fn items(s: &TestServer) -> Vec<&str> {
    s.dropped_items.iter().map(|(_, i)| i.as_str()).collect()
}

#[test]
fn a_structure_brings_back_what_its_blocks_held() {
    in_world("a_structure_brings_back_what_its_blocks_held", |s, case| {
        let name = case.name;
        for (to, gone_told_late, placed_told_first) in [
            (B, false, false),
            (B, false, true),
            (B, true, false),
            (A, false, false),
        ] {
            let held = stand(s, case, A);
            actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
            s.place(A, AIR);
            if !gone_told_late {
                notice(s, A, name, AIR);
                tick(s);
                assert_eq!((case.held)(s, A), None, "{name}");
            }
            assert_eq!(items(s), [""; 0], "{name}");
            let saved = actors::storage_to_nbt(&s.level(), KEY);
            actors::storage_from_nbt(&s.level(), KEY, saved.as_ref());

            s.place(to, name);
            if placed_told_first {
                notice(s, to, AIR, name);
            }
            actors::release_storage(&mut s.level(), KEY, |o| add(to, o), |_| true);
            if gone_told_late {
                notice(s, A, name, AIR);
            }
            if !placed_told_first {
                notice(s, to, AIR, name);
            }
            tick(s);
            let order = (to, gone_told_late, placed_told_first);
            assert_eq!((case.held)(s, to), held, "{name} {order:?}");
            assert_eq!(items(s), [""; 0], "{name} {order:?}");
            clear(s, case, to);
        }
    });
}

#[test]
fn a_block_that_refuses_to_leave_keeps_what_it_held() {
    in_world(
        "a_block_that_refuses_to_leave_keeps_what_it_held",
        |s, case| {
            let held = stand(s, case, A);
            let (parts, _) = actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
            let refused = HashSet::from([A]);
            actors::return_refused_cargo(&mut s.level(), KEY, A, &[], &parts, &refused);
            tick(s);
            assert_eq!((case.held)(s, A), held, "{}", case.name);
            assert_eq!(items(s), [""; 0], "{}", case.name);
            assert!(!actors::has_test_held(0, KEY));
            clear(s, case, A);
        },
    );
}

#[test]
fn a_block_that_cannot_go_back_drops_its_item_once() {
    in_world(
        "a_block_that_cannot_go_back_drops_its_item_once",
        |s, case| {
            stand(s, case, A);
            actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
            s.place(A, AIR);
            notice(s, A, case.name, AIR);
            tick(s);
            actors::release_storage(&mut s.level(), KEY, |o| add(B, o), |_| false);
            tick(s);
            assert_eq!(items(s), case.drops, "{}", case.name);
            assert_eq!((case.held)(s, B), None, "{}", case.name);
            s.dropped_items.clear();
        },
    );
}

#[test]
fn a_cart_brings_back_what_its_blocks_held() {
    in_world("a_cart_brings_back_what_its_blocks_held", |s, case| {
        let o = [1, 0, 0];
        for placed in [true, false] {
            let held = stand(s, case, add(A, o));
            actors::carry_held(&mut s.level(), KEY, A, &[(o, 0)]);
            s.place(add(A, o), AIR);
            notice(s, add(A, o), case.name, AIR);
            tick(s);
            let saved = actors::held_to_nbt(&s.level(), KEY);
            assert!(saved.is_some(), "{}", case.name);

            let at = |o| add(B, o);
            actors::expect_cart_held(&mut s.level(), KEY, saved.as_ref(), at, |_| placed);
            if placed {
                s.place(at(o), case.name);
            }
            let drops = actors::release_cart_held(&mut s.level(), KEY, at, |_| placed);
            if placed {
                notice(s, at(o), AIR, case.name);
            }
            tick(s);
            assert_eq!(items(s), [""; 0], "{}", case.name);
            assert_eq!((case.held)(s, at(o)), held.filter(|_| placed));
            let want = if placed { 0 } else { case.drops.len() };
            assert_eq!(drops.len(), want, "{}", case.name);
            if placed {
                clear(s, case, at(o));
            }
        }
    });
}

/// `TrackTargetingBehaviour.transform`: a pick is from the block, so it turns with it.
#[test]
fn a_turned_track_observer_finds_the_track_it_was_turned_to() {
    use crate::glue::trains::tracks;
    use create_engine::network::Target;
    use create_engine::track::TrackShape;
    in_world(
        "a_turned_track_observer_finds_the_track_it_was_turned_to",
        |s, case| {
            if !case.name.starts_with("create:track_observer") {
                return;
            }
            let here = |pos| Place { dim: 0, pos };
            let ensure = || with_world(|w| w.railway.ensure(std::iter::empty()));
            let turned = |o: [i32; 3]| [B[0] - o[0], B[1] + o[1], B[2] - o[2]];
            let ints = |p: [i32; 3]| Tag::IntArray(p.to_vec());
            with_world(|w| {
                for x in 0..20 {
                    w.railway.set_track(here([x, 63, 6]), TrackShape::Xo);
                    w.railway.set_track(here([x, 63, 2]), TrackShape::Xo);
                }
            });
            stand(s, case, A);
            s.set_entity_kind(A, kinetics::kind().unwrap());
            let own = [
                ("TargetTrack".into(), ints([1, -1, 2])),
                ("TargetDirection".into(), Tag::Byte(1)),
            ];
            s.entity_data.insert(A, Compound::from(own));
            tracks::note_loaded(0, A);
            tracks::sync(&mut s.level());
            ensure();
            actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
            s.place(A, AIR);
            notice(s, A, case.name, AIR);
            let saved = actors::storage_to_nbt(&s.level(), KEY);
            actors::storage_from_nbt(&s.level(), KEY, saved.as_ref());
            s.place(B, case.name);
            s.set_entity_kind(B, kinetics::kind().unwrap());
            s.entity_data.insert(B, Compound::new());
            actors::release_storage(&mut s.level(), KEY, turned, |_| true);
            notice(s, B, AIR, case.name);
            // Twice: the world saved and loaded before its block entity was written.
            for _ in 0..2 {
                tracks::note_loaded(0, B);
                tracks::sync(&mut s.level());
                ensure();
                let target = Target {
                    track: [B[0] - 1, 63, 2],
                    front: false,
                    bezier: None,
                };
                with_world(|w| {
                    assert_eq!(w.railway.targets[&here(B)], target);
                    w.railway.turned_settled.clear();
                });
            }
            tracks::note_loaded(0, B);
            tracks::sync(&mut s.level());
            ensure();
            tracks::sync(&mut s.level());
            let data = &s.entity_data[&B];
            assert_eq!(data.get(&"TargetTrack".into()), Some(&ints([-1, -1, -2])));
            assert_eq!(data.get(&"TargetDirection".into()), Some(&Tag::Byte(0)));
            assert_eq!(
                data.get(&"RotatedAxis".into()),
                Some(&Tag::List(Vec::new()))
            );
        },
    );
}

/// A lectern taken while a player uses it: they stop, and it doesn't land looking used.
#[test]
fn a_lectern_in_use_rides_without_its_user() {
    in_world("a_lectern_in_use_rides_without_its_user", |s, case| {
        if !case.name.starts_with("create:lectern_controller") {
            return;
        }
        s.join(PLAYER);
        stand(s, case, A);
        s.set_entity_kind(A, kinetics::kind().unwrap());
        s.entity_data
            .insert(A, Compound::from([("LecternUser".into(), Tag::Byte(1))]));
        with_world(|w| {
            w.dims[0].lecterns.insert(
                A,
                Lectern {
                    user: Some(PLAYER),
                    ..Lectern::default()
                },
            )
        });
        actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
        assert_eq!(s.sent.len(), 1, "the player is told they stopped");
        let shown = actors::shown_entities(&s.level(), KEY);
        let used = shown[&[0; 3]].get(&"LecternUser".into()).cloned();
        assert_eq!(used, Some(Tag::Byte(0)));
        actors::release_storage(&mut s.level(), KEY, |o| add(A, o), |_| true);
        let user = with_world(|w| w.dims[0].lecterns[&A].user).unwrap();
        assert_eq!(user, None);
    });
}
