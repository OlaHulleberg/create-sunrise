//! Blocks whose state the engine keeps apart from their block entity, taken, saved, landed,
//! refused and left behind by a structure.

use super::actors;
use super::controller::Controller;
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
use create_engine::tank::{CAPACITY, Fluid, Tank};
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
        name: "create:item_drain",
        fill: |_, pos| {
            with_world(|w| {
                let d = w.dims[0].drains.get_mut(&pos).unwrap();
                create_engine::drain::insert(d, "create:filter", 3, Dir::North, &[]);
            });
        },
        held: |_, pos| {
            with_world(|w| Some(format!("{:?}", w.dims[0].drains.get(&pos)?.held.as_ref()?)))
                .flatten()
        },
        drops: &["create:filter"],
    },
    Case {
        name: "create:mechanical_arm[ceiling=false]",
        fill: |_, pos| {
            with_world(|w| {
                let mut arm = create_engine::arm::Arm::new(false);
                arm.held = Some(("create:filter".into(), 3));
                w.dims[0].arms.read(pos, arm);
            });
        },
        held: |_, pos| {
            with_world(|w| {
                Some(format!(
                    "{:?}",
                    w.dims[0].arms.arms.get(&pos)?.held.as_ref()?
                ))
            })
            .flatten()
        },
        drops: &["create:filter"],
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
    // `MechanicalMixerBlockEntity.write`'s `Running` and `Ticks`.
    Case {
        name: "create:mechanical_mixer",
        fill: |_, pos| {
            with_world(|w| {
                let m = w.dims[0].mixers.get_mut(&pos).unwrap();
                m.start(0);
                m.running_ticks = 15;
            });
        },
        held: |_, pos| {
            with_world(|w| {
                let m = w.dims[0].mixers.get(&pos).filter(|m| m.running)?;
                Some(m.running_ticks.to_string())
            })
            .flatten()
        },
        drops: &[],
    },
    // `SawBlockEntity.write`'s `Inventory`.
    Case {
        name: "create:mechanical_saw[axis_along_first=false,facing=up,flipped=false]",
        fill: |_, pos| {
            with_world(|w| {
                let s = w.dims[0].saws.entry(pos).or_default();
                s.slots = vec![create_engine::processing::Stack::new("minecraft:stone", 9)];
                s.remaining = 20.0;
            });
        },
        held: |_, pos| {
            with_world(|w| {
                let s = w.dims[0].saws.get(&pos)?;
                Some(format!("{:?} {}", s.slots, s.remaining))
            })
            .flatten()
        },
        drops: &[],
    },
    Case {
        name: "create:brass_tunnel[axis=x,shape=straight]",
        fill: |s, pos| {
            // Only a filter item was the player's to give back; the diamond never left them.
            let sides = [
                (Dir::East, "create:filter"),
                (Dir::West, "create:package_filter"),
                (Dir::North, "minecraft:diamond"),
            ];
            for (side, item) in sides {
                let filter = filters::filter_of(s, &s.stack_of(item, 1));
                with_world(|w| w.dims[0].tunnel_filters.insert((pos, side), filter));
            }
        },
        held: |_, pos| {
            with_world(|w| {
                let filters = &w.dims[0].tunnel_filters;
                let sides: Vec<_> = Dir::ALL
                    .into_iter()
                    .filter_map(|side| Some((side, filters.get(&(pos, side))?.describe())))
                    .collect();
                (!sides.is_empty()).then(|| format!("{sides:?}"))
            })
            .flatten()
        },
        drops: &["create:package_filter", "create:filter"],
    },
    Case {
        name: "create:creative_crate[facing=north]",
        fill: |s, pos| {
            let filter = filters::filter_of(s, &s.stack_of("create:filter", 1));
            crate::glue::decor::set_crate_supply(0, pos, Some(filter));
        },
        held: |_, pos| Some(crate::glue::decor::crate_supply_of(0, pos)?.describe()),
        drops: &["create:filter"],
    },
    Case {
        name: "create:item_hatch[facing=north,open=false,waterlogged=false]",
        fill: |s, pos| {
            let filter = filters::filter_of(s, &s.stack_of("create:filter", 1));
            crate::glue::decor::set_hatch_filter(0, pos, Some(filter));
        },
        held: |_, pos| Some(crate::glue::decor::hatch_filter(0, pos)?.describe()),
        drops: &["create:filter"],
    },
    Case {
        name: "create:smart_fluid_pipe[face=floor,facing=north,waterlogged=false]",
        fill: |s, pos| {
            let filter = filters::filter_of(s, &s.stack_of("create:filter", 1));
            with_world(|w| w.dims[0].plumbing.filters.insert(pos, filter));
        },
        held: |_, pos| {
            with_world(|w| {
                assert!(w.dims[0].dropped_filters.is_empty());
                Some(w.dims[0].plumbing.filters.get(&pos)?.describe())
            })
            .flatten()
        },
        drops: &["create:filter"],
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
    crate::glue::block_changed(0, pos, was, is, BlockUpdateFlags::NEIGHBORS);
}

fn tick(s: &mut TestServer) {
    Controller.level_tick(&mut s.level());
    crate::glue::copycat::Copycats.level_tick(&mut s.level());
    super::lifts::contact_names(&mut s.level());
    crate::glue::schematics::handle_events(&mut s.level(), 0);
    crate::glue::fluids::drop_drained(&mut s.level());
    crate::glue::logistics::Arms.level_tick(&mut s.level());
    crate::glue::decor::Decor.level_tick(&mut s.level());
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
    clear_at(s, case.name, pos);
}

fn clear_at(s: &mut TestServer, name: &str, pos: [i32; 3]) {
    actors::carry_storage(&mut s.level(), KEY, pos, &[([0; 3], 0)]);
    actors::retain_storage(0, |_| false);
    s.place(pos, AIR);
    notice(s, pos, name, AIR);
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

/// A block a structure carries and those that may stand where it lands.
struct Over {
    name: &'static str,
    /// Another mod's block acting as it, else another of Create's keeping its state with it.
    other: &'static str,
    /// Fills it with the `n`th thing it can hold.
    fill: fn(&mut TestServer, [i32; 3], u32),
    held: fn(&mut TestServer, [i32; 3]) -> Option<String>,
    /// What falls of the block that stood there.
    drops: &'static [&'static str],
}

const LANDING: &[Over] = &[
    Over {
        name: "create:hose_pulley[facing=north]",
        other: "mymod:pulley[facing=north]",
        fill: |_, pos, n| {
            let tank = Tank {
                fluid: Some(Fluid::Lava),
                amount: n * 100,
            };
            with_world(|w| w.read_hose(0, pos, n as f32, tank));
        },
        held: |_, pos| {
            with_world(|w| {
                let h = w.dims[0].plumbing.hoses.get(&pos)?;
                Some(format!("{} {:?}", h.offset, h.tank))
            })
            .flatten()
        },
        drops: &[],
    },
    Over {
        name: "create:spout",
        other: "mymod:spout",
        fill: |_, pos, n| {
            with_world(|w| {
                w.dims[0].spouts.get_mut(&pos).unwrap().fluid = Some((Fluid::Lava, n * 100))
            });
        },
        held: |_, pos| {
            with_world(|w| Some(format!("{:?}", w.dims[0].spouts.get(&pos)?.fluid))).flatten()
        },
        drops: &[],
    },
    Over {
        name: "create:item_drain",
        other: "mymod:drain",
        fill: |_, pos, n| {
            with_world(|w| {
                w.dims[0].drains.get_mut(&pos).unwrap().fluid = Some((Fluid::Lava, n * 100))
            });
        },
        held: |_, pos| {
            with_world(|w| Some(format!("{:?}", w.dims[0].drains.get(&pos)?.fluid))).flatten()
        },
        drops: &[],
    },
    Over {
        name: "create:fluid_tank[bottom=true,shape=window,top=true]",
        other: "mymod:tank[bottom=true,shape=window,top=true]",
        fill: |_, pos, n| {
            with_world(|w| {
                let (_, m) = w.dims[0].tanks.get_mut(pos).unwrap();
                m.tank.fill_amount(Fluid::Lava, n * 100, CAPACITY);
            });
        },
        held: |_, pos| {
            with_world(|w| Some(format!("{:?}", w.dims[0].tanks.get(pos)?.1.tank))).flatten()
        },
        drops: &[],
    },
    Over {
        name: "create:deployer[axis_along_first=true,facing=north]",
        other: "mymod:deployer[axis_along_first=true,facing=north]",
        fill: |_, pos, n| {
            with_world(|w| {
                let d = w.dims[0].deployers.get_mut(&pos).unwrap();
                d.held = Some(("create:filter".into(), n as u8));
            });
        },
        held: |_, pos| {
            with_world(|w| Some(format!("{:?}", w.dims[0].deployers.get(&pos)?.held))).flatten()
        },
        drops: &["create:filter"],
    },
    Over {
        name: "create:copycat_panel[facing=up,waterlogged=false]",
        other: "create:copycat_step[facing=north,half=bottom,waterlogged=false]",
        fill: |s, pos, n| {
            let item = ["create:filter", "create:linked_controller"][n as usize - 1];
            crate::glue::copycat::fill_copycat(pos, s.stack_of(item, 1));
        },
        held: |s, pos| {
            use crate::glue::names::Named as _;
            Some(crate::glue::copycat::copycat_item(pos)?.item().name(s))
        },
        drops: &["create:filter"],
    },
    Over {
        name: "create:lectern_controller[facing=north,has_book=true,powered=false]",
        other: "create:lectern_controller[facing=south,has_book=true,powered=false]",
        fill: |_, pos, n| {
            with_world(|w| {
                w.dims[0].lecterns.entry(pos).or_default().items = vec!["a".repeat(n as usize)]
            });
        },
        held: |_, pos| {
            with_world(|w| Some(format!("{:?}", w.dims[0].lecterns.get(&pos)?.items))).flatten()
        },
        drops: &["create:linked_controller"],
    },
];

/// `Contraption.addBlocksToWorld` breaks what stands there and only then loads what the block
/// carried, though the host tells of both in one notice after the tick, or in none where the
/// same state stood there.
#[test]
fn what_lands_where_a_block_stood_keeps_what_it_brings() {
    use crate::glue::states::add_alias;
    use create_engine::Block;
    isolated_assembly(
        "glue::contraptions::carried_tests::what_lands_where_a_block_stood_keeps_what_it_brings",
        || {
            let extra: Vec<_> = (LANDING.iter())
                .flat_map(|c| [(c.name, 0), (c.other, 0)])
                .collect();
            let known = ["create:linked_controller", "create:filter"];
            let (mut s, world) = TestServer::with_extra_states_and_items(&extra, &known, |r| {
                kinetics::register_kinetics(r);
                for (id, block) in [
                    ("mymod:pulley", Block::HosePulley),
                    ("mymod:spout", Block::Spout),
                    ("mymod:drain", Block::ItemDrain),
                    ("mymod:tank", Block::FluidTank),
                    ("mymod:deployer", Block::Deployer),
                ] {
                    add_alias(r, id, block).unwrap();
                }
            });
            with_test_world(world, || {
                note_level(s.level().level, 0);
                for case in LANDING {
                    let both = [case.name, case.other];
                    for (name, stood) in both.iter().flat_map(|a| both.map(|b| (*a, b))) {
                        let what = format!("{name} on {stood}");
                        for (pos, name, n) in [(A, name, 2), (B, stood, 1)] {
                            s.place(pos, name);
                            notice(&s, pos, AIR, name);
                            tick(&mut s);
                            (case.fill)(&mut s, pos, n);
                        }
                        let held = (case.held)(&mut s, A);
                        assert!(held.is_some() && held != (case.held)(&mut s, B), "{what}");

                        actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
                        s.place(A, AIR);
                        notice(&s, A, name, AIR);
                        tick(&mut s);
                        s.dropped_items.clear();

                        s.held_notices = Some(Vec::new());
                        let at = |o| add(B, o);
                        actors::expect_back(&mut s.level(), KEY, at, |_| true);
                        let land = [(B, super::num(s.state(name)))];
                        let written = super::put_back_blocks(&mut s.level(), &land);
                        assert!(written.contains(&B), "{what}");
                        actors::release_storage(&mut s.level(), KEY, at, |_| true);
                        // The other subsystems tick between a landing and the notices.
                        crate::glue::processing::Processing.level_tick(&mut s.level());
                        crate::glue::logistics::Logistics.level_tick(&mut s.level());
                        s.release_notices();
                        tick(&mut s);
                        assert_eq!((case.held)(&mut s, B), held, "{what}");
                        let mut fell = items(&s);
                        fell.retain(|i| known.contains(i));
                        assert_eq!(fell, case.drops, "{what}");
                        clear_at(&mut s, name, B);
                        crate::glue::settle_unheard(&mut s.level());
                    }
                }
            });
        },
    );
}

/// The settings of a block landed on air are its column's to save at once, and still after the
/// host tells of it.
#[test]
fn settings_landed_on_air_are_saved_before_and_after_the_notice() {
    /// A block, the key its setting is saved under, and the setting.
    type Setting = (&'static str, &'static str, fn(&TestServer) -> Tag);
    const SETTINGS: &[Setting] = &[
        (
            "create:content_observer[facing=north,powered=false,target=wall]",
            "Filter",
            |s| filter_tag(s),
        ),
        (
            "create:redstone_link[facing=up,powered=false,receiver=false]",
            "FrequencyFirst",
            |s| filter_tag(s),
        ),
        (
            "create:analog_lever[face=floor,facing=north,powered=false]",
            "State",
            |_| Tag::Int(7),
        ),
        (
            "create:stockpile_switch[facing=north,level=0,target=wall]",
            "OnAboveAmount",
            |_| Tag::Int(77),
        ),
        (
            "create:rotation_speed_controller[axis=x]",
            "ScrollValue",
            |_| Tag::Int(77),
        ),
        (
            "create:copper_backtank[facing=north,waterlogged=false]",
            "Air",
            |_| Tag::Int(500),
        ),
    ];
    fn filter_tag(s: &TestServer) -> Tag {
        let filter = filters::filter_of(s, &s.stack_of("create:filter", 1));
        filters::filter_to_nbt(s, &filter).unwrap()
    }
    isolated_assembly(
        "glue::contraptions::carried_tests::settings_landed_on_air_are_saved_before_and_after_the_notice",
        || {
            let extra: Vec<_> = SETTINGS.iter().map(|c| (c.0, 0)).collect();
            let (mut s, world) = TestServer::with_extra_states_and_items(
                &extra,
                &["create:filter"],
                kinetics::register_kinetics,
            );
            with_test_world(world, || {
                note_level(s.level().level, 0);
                let saved = |s: &mut TestServer, pos: [i32; 3], key: &str| {
                    let mut out = crate::glue::entity_data::Entities::default();
                    for system in crate::glue::SUBSYSTEMS {
                        system.save_entities(&s.level(), [pos[0] >> 4, pos[2] >> 4], &mut out);
                    }
                    out.remove(&pos)?.remove(&key.into())
                };
                for &(name, key, value) in SETTINGS {
                    s.place(A, name);
                    notice(&s, A, AIR, name);
                    let block = s.level().create_block(A).unwrap();
                    let data = Compound::from([(key.into(), value(&s))]);
                    for system in crate::glue::SUBSYSTEMS {
                        system.load_entity(&mut s.level(), A, block, &data);
                    }
                    let was = saved(&mut s, A, key);
                    assert!(was.is_some(), "{name}");
                    actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
                    s.place(A, AIR);
                    notice(&s, A, name, AIR);

                    s.held_notices = Some(Vec::new());
                    let at = |o| add(B, o);
                    actors::expect_back(&mut s.level(), KEY, at, |_| true);
                    let land = [(B, super::num(s.state(name)))];
                    super::put_back_blocks(&mut s.level(), &land);
                    actors::release_storage(&mut s.level(), KEY, at, |_| true);
                    assert_eq!(saved(&mut s, B, key), was, "{name}");
                    s.release_notices();
                    assert_eq!(saved(&mut s, B, key), was, "{name}, told");
                    clear_at(&mut s, name, B);
                }
            });
        },
    );
}

/// Data loaded into a block (`/setblock`, a placement) that a structure breaks before it is read
/// goes with that block.
#[test]
fn data_loaded_into_a_broken_block_stays_out_of_what_lands() {
    const NAME: &str = "create:item_drain";
    isolated_assembly(
        "glue::contraptions::carried_tests::data_loaded_into_a_broken_block_stays_out_of_what_lands",
        || {
            let (mut s, world) = TestServer::with_extra_states_and_items(
                &[(NAME, 0)],
                &[],
                kinetics::register_kinetics,
            );
            with_test_world(world, || {
                note_level(s.level().level, 0);
                crate::glue::load_entities(&mut s.level());
                let fluid = |pos| with_world(|w| w.dims[0].drains.get(&pos)?.fluid).flatten();
                for pos in [A, B] {
                    s.place(pos, NAME);
                    notice(&s, pos, AIR, NAME);
                }
                let fill = |n| {
                    with_world(|w| {
                        w.dims[0].drains.get_mut(&A).unwrap().fluid = Some((Fluid::Lava, n));
                    });
                };
                let drain = create_engine::Block::ItemDrain;
                fill(300);
                let mut saved = crate::glue::entity_data::Entities::default();
                for system in crate::glue::SUBSYSTEMS {
                    system.save_entities(&s.level(), [A[0] >> 4, A[2] >> 4], &mut saved);
                }
                let data = saved.remove(&A).unwrap();
                fill(900);
                let brought = fluid(A);
                let level = s.level().level;
                crate::glue::entity_data::note_loaded(level, B, drain, data);

                actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
                s.place(A, AIR);
                notice(&s, A, NAME, AIR);
                let at = |o| add(B, o);
                actors::expect_back(&mut s.level(), KEY, at, |_| true);
                let land = [(B, super::num(s.state(NAME)))];
                assert!(super::put_back_blocks(&mut s.level(), &land).contains(&B));
                actors::release_storage(&mut s.level(), KEY, at, |_| true);
                crate::glue::load_entities(&mut s.level());
                assert_eq!(fluid(B), brought);
            });
        },
    );
}

/// What landed is told of as gone, whether the host tells of it (what stood there was something
/// else) or not (the same stood there, or nothing did and nothing does again).
#[test]
fn what_lands_and_goes_before_the_next_pass_leaves_nothing() {
    in_world(
        "what_lands_and_goes_before_the_next_pass_leaves_nothing",
        |s, case| {
            let name = case.name;
            for (stood, gone_before_the_notice) in
                [(name, false), (name, true), (AIR, false), (AIR, true)]
            {
                // A face-attached block is brittle: it drops where another one stands.
                if stood != AIR && name.starts_with("create:smart_fluid_pipe") {
                    continue;
                }
                let what = format!("{name} on {stood}, {gone_before_the_notice}");
                stand(s, case, A);
                actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
                s.place(A, AIR);
                notice(s, A, name, AIR);
                if stood != AIR {
                    s.place(B, stood);
                    notice(s, B, AIR, stood);
                }
                tick(s);

                s.held_notices = Some(Vec::new());
                let at = |o| add(B, o);
                actors::expect_back(&mut s.level(), KEY, at, |_| true);
                let land = [(B, super::num(s.state(name)))];
                assert!(super::put_back_blocks(&mut s.level(), &land).contains(&B));
                actors::release_storage(&mut s.level(), KEY, at, |_| true);
                if !gone_before_the_notice {
                    s.release_notices();
                    s.held_notices = Some(Vec::new());
                }
                assert!((case.held)(s, B).is_some(), "{what}");
                // What stood there has dropped its own.
                tick(s);
                s.dropped_items.clear();
                let air = s.state(AIR);
                assert!(
                    s.level()
                        .set_state(B, air, crate::glue::server::update_all())
                );
                s.release_notices();
                crate::glue::settle_unheard(&mut s.level());
                tick(s);
                crate::glue::items::Items.level_tick(&mut s.level());
                assert_eq!((case.held)(s, B), None, "{what}");
                let engine = with_world(|w| w.block_at(0, B));
                assert_eq!(engine, Some(None), "{what}");
                assert_eq!(items(s), case.drops, "{what}");
                s.dropped_items.clear();
            }
        },
    );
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

/// Another mod's edge point has no hook of its own to turn its pick: Create turns the pick in its
/// block entity's data as a track observer's (`TrackTargetingBehaviour.transform`), and it binds
/// to the track it was turned to.
#[test]
fn a_turned_addon_edge_point_finds_the_track_it_was_turned_to() {
    use crate::api::trains::points::{PointQuery, PointSpec, register_point};
    use crate::glue::trains::{points, tracks};
    use create_engine::network::Target;
    use create_engine::track::TrackShape;
    use std::sync::OnceLock;
    const POINT: &str = "mymod:penalty_anchor";
    static KIND: OnceLock<crate::platform::BlockEntityTypeKey> = OnceLock::new();
    fn anchor(_: &PointQuery<'_>) -> Option<PointSpec> {
        Some(PointSpec::new(100, true))
    }
    fn setup(r: &mut dyn crate::platform::Registrar) {
        r.block_key(POINT);
        let kind = r.block_entity_type(POINT).blocks(&[POINT]).build();
        let _ = KIND.set(kind);
        register_point(r, POINT, &kind, anchor).unwrap();
    }
    isolated_assembly(
        "glue::contraptions::carried_tests::a_turned_addon_edge_point_finds_the_track_it_was_turned_to",
        || {
            let (mut s, world) = TestServer::with_extra_states(&[], &[(POINT, 0)], setup);
            let kind = *KIND.get().unwrap();
            with_test_world(world, || {
                note_level(s.level().level, 0);
                let level = s.fake.level.level();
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
                // Picked on the track at z 6, looking west.
                let own = Compound::from([
                    ("TargetTrack".into(), ints([1, -1, 2])),
                    ("TargetDirection".into(), Tag::Byte(1)),
                ]);
                s.with_entity(A, POINT, kind, own.clone());
                points::loaded(&s, level, A, &own);
                ensure();
                let picked = Target {
                    track: [5, 63, 6],
                    front: true,
                    bezier: None,
                };
                with_world(|w| {
                    assert!(w.railway.point_bound(here(A)));
                    assert_eq!(w.railway.net.bound[&here(A)], picked);
                });
                // Taken by a structure turning half way round, saved and read back with it.
                actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
                let (point, air) = (s.state(POINT), s.state(AIR));
                s.place(A, AIR);
                let flags = crate::glue::server::update_all();
                points::removed(&s.level_view(), 0, A, point, air, flags);
                assert!(with_world(|w| !w.railway.points.contains_key(&here(A))).unwrap());
                let saved = actors::storage_to_nbt(&s.level(), KEY);
                actors::storage_from_nbt(&s.level(), KEY, saved.as_ref());
                // Placed at B, its block entity first loading with no data, then given its own.
                s.with_entity(B, POINT, kind, Compound::new());
                points::loaded(&s, level, B, &Compound::new());
                actors::release_storage(&mut s.level(), KEY, turned, |_| true);
                let data = &s.entity_data[&B];
                assert_eq!(data.get(&"TargetTrack".into()), Some(&ints([-1, -1, -2])));
                assert!(data.get(&"RotatedAxis".into()).is_some());
                // On the track at z 2 now, looking east: the way it was turned to.
                ensure();
                let target = Target {
                    track: [B[0] - 1, 63, 2],
                    front: false,
                    bezier: None,
                };
                with_world(|w| {
                    assert_eq!(w.railway.targets[&here(B)], target);
                    assert!(w.railway.point_bound(here(B)));
                    assert_eq!(w.railway.net.bound[&here(B)], target);
                });
                // And so its block entity's data says, once the level ticks.
                tracks::sync(&mut s.level());
                let data = &s.entity_data[&B];
                assert_eq!(data.get(&"TargetDirection".into()), Some(&Tag::Byte(0)));
                assert_eq!(
                    data.get(&"RotatedAxis".into()),
                    Some(&Tag::List(Vec::new()))
                );
            });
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
