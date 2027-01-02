use super::*;
use crate::glue::contraptions::actors;
use crate::glue::kinetics::register_kinetics;
use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
use crate::glue::world::{note_level, with_test_world};
use crate::platform::BlockUpdateFlags;
use create_engine::contraption::{Transform, rotate};
use create_engine::kinetics::Axis;

const PACKAGER: &str = "create:packager[facing=north,linked=false,powered=false]";
const REPACKAGER: &str = "create:repackager[facing=north,linked=false,powered=false]";
const POSTBOX: &str = "create:white_postbox[facing=north,open=false]";
const FROGPORT: &str = "create:package_frogport";
const CONVEYOR: &str = "create:chain_conveyor";
const BLOCKS: [(&str, Block); 5] = [
    (POSTBOX, Block::WhitePostbox),
    (FROGPORT, Block::PackageFrogport),
    (PACKAGER, Block::Packager),
    (REPACKAGER, Block::Repackager),
    (CONVEYOR, Block::ChainConveyor),
];
const A: [i32; 3] = [4, 64, 4];
const B: [i32; 3] = [9, 64, 4];
const KEY: [i32; 3] = [1, 70, 1];
const FLAGS: BlockUpdateFlags = BlockUpdateFlags::NEIGHBORS;

fn in_world(test: &str, run: impl FnOnce(&mut TestServer)) {
    fn register(r: &mut dyn crate::platform::Registrar) {
        register_kinetics(r);
        station_ports::register(r);
    }
    isolated_assembly(&format!("glue::packages::carried_tests::{test}"), || {
        let extra = BLOCKS.map(|(name, _)| (name, 0));
        let (mut s, world) =
            TestServer::with_extra_states_and_items(&extra, &["minecraft:iron_chain"], register);
        with_test_world(world, || {
            note_level(s.level().level, 0);
            run(&mut s);
        });
    });
}

fn notice(s: &TestServer, pos: [i32; 3], was: &str, is: &str) {
    let [was, is] = [was, is].map(|n| states::id_or_none(s.state(n)));
    Packages.block_changed(0, pos, was, is, FLAGS);
}

fn write(s: &mut TestServer, pos: [i32; 3], was: &str, is: &str) {
    s.place(pos, is);
    notice(s, pos, was, is);
}

fn tick(s: &mut TestServer) {
    level_tick(&mut s.level());
}

fn boxed(s: &TestServer, address: &str) -> Parcel<ItemStack> {
    let mut stack = s.package();
    body::set_address(&mut stack, Some(address));
    parcel(stack)
}

/// Every package the block at `pos` can hold, in it; how many those are.
fn fill(s: &TestServer, pos: [i32; 3], block: Block) -> usize {
    let p = boxed(s, "far");
    with(0, |pk| {
        if is_packager(block) {
            let k = pk.packager(pos);
            k.address = "sign".into();
            k.held = Some(p.clone());
            k.sliding = Some(p.clone());
            k.queue.push_back((p, 2));
            4
        } else if is_port(block) {
            let port = pk.port(pos, block == Block::PackageFrogport);
            port.filter = "home".into();
            port.accepts = false;
            port.items[3] = Some(p.clone());
            port.items[17] = Some(p.clone());
            if block != Block::PackageFrogport {
                return 2;
            }
            pk.start(pos, p, false);
            3
        } else {
            pk.chains.load_packages(pos, vec![(10.0, p)], Vec::new());
            1
        }
    })
}

fn held(pos: [i32; 3]) -> usize {
    with(0, |pk| {
        let packager = pk.packagers.get(&pos).map_or(0, |k| {
            let queued: u32 = k.queue.iter().map(|q| q.1).sum();
            usize::from(k.held.is_some()) + usize::from(k.sliding.is_some()) + queued as usize
        });
        let port = pk.ports.get(&pos).map_or(0, |p| {
            p.items.iter().flatten().count() + usize::from(p.animated.is_some())
        });
        let conveyor = pk.chains.conveyors.get(&pos).map_or(0, |c| {
            c.looping.len() + c.travelling.iter().map(|t| t.1.len()).sum::<usize>()
        });
        packager + port + conveyor
    })
}

fn settings(pos: [i32; 3]) -> (String, bool) {
    with(0, |pk| {
        let packager = pk.packagers.get(&pos);
        let port = pk.ports.get(&pos);
        let named = packager
            .map(|k| k.address.clone())
            .or_else(|| port.map(|p| p.filter.clone()));
        (named.unwrap_or_default(), port.is_none_or(|p| p.accepts))
    })
}

fn placed_full(s: &mut TestServer, pos: [i32; 3], name: &str, block: Block) -> usize {
    write(s, pos, AIR, name);
    tick(s);
    let n = fill(s, pos, block);
    assert_eq!(held(pos), n, "{name}");
    s.dropped.clear();
    n
}

/// The structure of the block at `from` alone takes it; the mod is told after.
fn take(s: &mut TestServer, from: [i32; 3]) {
    actors::carry_storage(&mut s.level(), KEY, from, &[([0; 3], 0)]);
    s.place(from, AIR);
}

fn land(s: &mut TestServer, to: [i32; 3], placed: bool) {
    actors::release_storage(&mut s.level(), KEY, |o| add(to, o), |_| placed);
}

#[test]
fn every_block_rides_with_its_packages() {
    in_world("every_block_rides_with_its_packages", |s| {
        for (name, block) in BLOCKS {
            let n = placed_full(s, A, name, block);
            let set_up = settings(A);
            take(s, A);
            notice(s, A, name, AIR);
            assert_eq!(held(A), 0, "{name}");
            tick(s);
            assert!(s.dropped.is_empty(), "{name}: nothing drops as it leaves");
            // Saved with the structure and read back.
            let saved = actors::storage_to_nbt(&s.level(), KEY);
            actors::storage_from_nbt(&s.level(), KEY, saved.as_ref());
            s.place(B, name);
            land(s, B, true);
            tick(s);
            notice(s, B, AIR, name);
            tick(s);
            assert_eq!((held(B), settings(B)), (n, set_up), "{name}");
            assert!(s.dropped.is_empty(), "{name}");
            write(s, B, name, AIR);
            tick(s);
            assert_eq!((held(B), s.dropped.len()), (0, n), "{name} broken");
            s.dropped.clear();
        }
    });
}

#[test]
fn a_removal_heard_of_late_empties_no_block_put_back() {
    in_world("a_removal_heard_of_late_empties_no_block_put_back", |s| {
        for (name, block) in BLOCKS {
            let n = placed_full(s, A, name, block);
            // Heard of before the next tick, in which it lands first.
            take(s, A);
            notice(s, A, name, AIR);
            s.place(A, name);
            land(s, A, true);
            tick(s);
            notice(s, A, AIR, name);
            tick(s);
            assert_eq!((held(A), s.dropped.len()), (n, 0), "{name}");
            // Taken and put back in one tick, all of it heard of after.
            take(s, A);
            s.place(A, name);
            land(s, A, true);
            tick(s);
            notice(s, A, name, AIR);
            notice(s, A, AIR, name);
            tick(s);
            assert_eq!((held(A), s.dropped.len()), (n, 0), "{name}");
            // One that refused to leave stands unwritten: breaking it is heard of at once.
            take(s, A);
            s.place(A, name);
            land(s, A, true);
            tick(s);
            write(s, A, name, AIR);
            tick(s);
            assert_eq!((held(A), s.dropped.len()), (0, n), "{name}");
        }
    });
}

#[test]
fn landing_on_a_full_block_drops_that_one_s_packages_once() {
    in_world(
        "landing_on_a_full_block_drops_that_one_s_packages_once",
        |s| {
            for (name, block) in BLOCKS {
                let n = placed_full(s, A, name, block);
                let other = placed_full(s, B, name, block);
                take(s, A);
                notice(s, A, name, AIR);
                tick(s);
                s.place(B, name);
                land(s, B, true);
                tick(s);
                notice(s, B, name, AIR);
                notice(s, B, AIR, name);
                tick(s);
                assert_eq!((held(B), s.dropped.len()), (n, other), "{name}");
                write(s, B, name, AIR);
                tick(s);
            }
        },
    );
}

#[test]
fn a_block_without_a_landing_place_drops_its_packages() {
    in_world("a_block_without_a_landing_place_drops_its_packages", |s| {
        for (name, block) in BLOCKS {
            let n = placed_full(s, A, name, block);
            take(s, A);
            notice(s, A, name, AIR);
            tick(s);
            land(s, B, false);
            assert_eq!((held(B), s.dropped.len()), (0, n), "{name}");
        }
    });
}

#[test]
fn what_a_port_points_at_is_as_far_from_it_where_it_lands() {
    in_world(
        "what_a_port_points_at_is_as_far_from_it_where_it_lands",
        |s| {
            placed_full(s, A, FROGPORT, Block::PackageFrogport);
            let target = |conveyor| Target {
                conveyor,
                chain_pos: 1.5,
                connection: Some([0, 2, 8]),
                flipped: false,
            };
            with(0, |pk| {
                let port = pk.ports.get_mut(&A).unwrap();
                port.target = Some(target(add(A, [1, 3, 0])));
                port.station = Some(add(A, [0, 0, 4]));
            });
            let mut data = Compound::new();
            let block = Block::PackageFrogport;
            Packages.carry_out(&mut s.level(), A, block, &mut data);
            let quarter = Transform::from_place(|o| add(B, rotate(o, 90, Axis::Y)));
            Packages.carry_in(&mut s.level(), B, block, &data, quarter);
            with(0, |pk| {
                let port = &pk.ports[&B];
                assert_eq!(port.target, Some(target(add(B, [1, 3, 0]))));
                assert_eq!(port.station, Some(add(B, [0, 0, 4])));
            });
        },
    );
}

#[test]
fn conveyors_riding_together_keep_their_chain() {
    in_world("conveyors_riding_together_keep_their_chain", |s| {
        let (near, far) = ([6, 0, 0], [0, 0, 7]);
        let (other, stays) = (add(A, near), add(A, far));
        for pos in [A, other, stays] {
            write(s, pos, AIR, CONVEYOR);
        }
        tick(s);
        let p = boxed(s, "far");
        with(0, |pk| {
            assert!(pk.chains.connect(A, other) && pk.chains.connect(A, stays));
            let on = |k| (k, vec![(2.0, p.clone())]);
            pk.chains
                .load_packages(A, Vec::new(), vec![on(near), on(far)]);
            pk.chains
                .load_packages(stays, Vec::new(), vec![on([0, 0, -7])]);
        });
        s.dropped.clear();
        let blocks = [([0; 3], 0), (near, 0)];
        actors::carry_storage(&mut s.level(), KEY, A, &blocks);
        for pos in [A, other] {
            s.place(pos, AIR);
            notice(s, pos, CONVEYOR, AIR);
        }
        tick(s);
        // What was on its way to the one that left.
        assert_eq!(s.dropped.len(), 1);
        assert!(with(0, |pk| pk.chains.conveyors[&stays]
            .connections
            .is_empty()));
        let place = |o| add(B, rotate(o, 90, Axis::Y));
        let turned = rotate(near, 90, Axis::Y);
        for o in [[0; 3], near] {
            s.place(place(o), CONVEYOR);
        }
        actors::release_storage(&mut s.level(), KEY, place, |_| true);
        tick(s);
        // What was on its way to the one that stayed.
        assert_eq!(s.dropped.len(), 2);
        // `removeInvalidConnections` gives no chains back.
        assert!(s.dropped_items.iter().all(|x| !x.1.ends_with("_chain")));
        with(0, |pk| {
            let c = &pk.chains.conveyors[&B];
            assert_eq!(c.connections, [turned]);
            assert_eq!(
                c.travelling.iter().map(|t| t.0).collect::<Vec<_>>(),
                [turned]
            );
            let c = &pk.chains.conveyors[&place(near)];
            assert_eq!(c.connections, [turned.map(|v| -v)]);
        });
        assert_eq!(held(B), 1);
    });
}

/// `/clone`, and a structure an older version saved with a port's packages in its slots.
#[test]
fn a_new_port_keeps_what_its_slots_came_with() {
    in_world("a_new_port_keeps_what_its_slots_came_with", |s| {
        let p = boxed(s, "far").stack;
        for name in [POSTBOX, FROGPORT] {
            s.container(A, name, 18);
            s.put_slot(A, 5, Some(p.clone()));
            notice(s, A, AIR, name);
            carried::settle(&mut s.level(), None);
            assert_eq!(held(A), 1, "{name}");
            notice(s, A, name, AIR);
            carried::settle(&mut s.level(), None);
        }
    });
}

/// An item of a mod that is gone in a port's slot: nothing is written over it, and a package the
/// port has in that place stays the port's.
#[test]
fn a_port_writes_over_no_item_it_cannot_read() {
    in_world("a_port_writes_over_no_item_it_cannot_read", |s| {
        s.whole_transactions = true;
        let p = boxed(s, "far").stack;
        for name in [POSTBOX, FROGPORT] {
            s.container(A, name, 18);
            s.unknown_slots.insert((A, 5));
            notice(s, A, AIR, name);
            carried::settle(&mut s.level(), None);
            for slot in [3, 5] {
                with(0, |pk| {
                    pk.ports.get_mut(&A).unwrap().items[slot] = Some(parcel(p.clone()))
                });
            }
            automation::sync(&mut s.level());
            assert!(s.unknown_slots.contains(&(A, 5)), "{name}");
            assert_eq!(s.level().slot(A, 3).as_ref(), Some(&p), "{name}");
            automation::port_contents_changed(&mut s.level(), A);
            assert_eq!(held(A), 2, "{name}");
            // Broken, it drops the one its slots don't.
            let both = vec![p.clone(); 2];
            let left = automation::port_unmirrored(0, A, both);
            assert_eq!(left, std::slice::from_ref(&p), "{name}");
            automation::port_taken(&mut s.level(), A);
            assert!(s.unknown_slots.contains(&(A, 5)), "{name}");
            assert_eq!(s.level().slot(A, 3), None, "{name}");
            notice(s, A, name, AIR);
            carried::settle(&mut s.level(), None);
        }
    });
}

/// A packager an older version saved a package put in for, beside such an item.
#[test]
fn an_older_packager_s_slots_are_emptied_around_an_unknown_item() {
    in_world(
        "an_older_packager_s_slots_are_emptied_around_an_unknown_item",
        |s| {
            s.whole_transactions = true;
            s.container(A, PACKAGER, 2);
            s.unknown_slots.insert((A, 0));
            s.put_slot(A, 1, Some(boxed(s, "far").stack));
            automation::loaded(0, A);
            automation::reconcile(&mut s.level());
            assert!(s.unknown_slots.contains(&(A, 0)));
            assert_eq!(s.level().slot(A, 1), None);
        },
    );
}

/// `/data modify`: a block reads its saved data in place of what it has.
#[test]
fn saved_data_read_into_a_block_replaces_what_it_has() {
    in_world("saved_data_read_into_a_block_replaces_what_it_has", |s| {
        let (near, far) = ([7, 0, 0], [0, 0, 7]);
        for k in [near, far] {
            write(s, add(A, k), AIR, CONVEYOR);
        }
        for (name, block) in BLOCKS {
            let data = |s: &mut TestServer| own_data(&s.level(), &|p| *p == A).unwrap();
            let read = |s: &mut TestServer, data: &Compound| {
                let mut split = crate::glue::entity_data::Entities::default();
                crate::glue::entity_data::split(data, "Pos", &SAVED, &mut split);
                Packages.load_entity(&mut s.level(), A, block, &split[&A]);
            };
            write(s, A, AIR, name);
            tick(s);
            let at = |conveyor| Target {
                conveyor: add(A, conveyor),
                chain_pos: 10.0,
                connection: None,
                flipped: false,
            };
            let p = boxed(s, "far");
            let chained = |to| {
                with(0, |pk| {
                    if block == Block::ChainConveyor {
                        assert!(pk.chains.connect(A, add(A, to)));
                        let on = vec![(to, vec![(2.0, p.clone())])];
                        pk.chains.load_packages(A, Vec::new(), on);
                    } else if block == Block::PackageFrogport {
                        let port = pk.ports.get_mut(&A).unwrap();
                        (port.target, port.accepts) = (Some(at(to)), true);
                        pk.register(A);
                    }
                });
            };
            chained(near);
            let before = data(s);
            let n = held(A) + fill(s, A, block);
            let full = data(s);
            assert_ne!(full, before, "{name}");
            for _ in 0..2 {
                read(s, &full);
                assert_eq!(data(s), full, "{name}");
                assert_eq!(held(A), n, "{name}");
            }
            if block == Block::ChainConveyor {
                with(0, |pk| {
                    pk.chains.disconnect(A, add(A, near), &mut Vec::new())
                });
            }
            chained(far);
            read(s, &before);
            assert_eq!(data(s), before, "{name}");
            with(0, |pk| {
                let ports = |k| pk.chains.conveyors[&add(A, k)].loop_ports.len();
                assert_eq!(ports(far), 0, "{name}");
                let on_near = block == Block::PackageFrogport;
                assert_eq!(ports(near), usize::from(on_near), "{name}");
            });
            write(s, A, name, AIR);
            tick(s);
        }
    });
}

#[test]
fn a_postbox_read_without_its_station_leaves_it() {
    in_world("a_postbox_read_without_its_station_leaves_it", |s| {
        placed_full(s, A, POSTBOX, Block::WhitePostbox);
        let apart = own_data(&s.level(), &|p| *p == A).unwrap();
        with(0, |pk| pk.ports.get_mut(&A).unwrap().station = Some(B));
        station_ports::attach(0, A);
        let joined = own_data(&s.level(), &|p| *p == A).unwrap();
        chunk_load(&mut s.level(), &joined);
        assert!(station_ports::joined(0, B).contains(&A));
        chunk_load(&mut s.level(), &apart);
        assert!(!station_ports::joined(0, B).contains(&A));
        assert_eq!(with(0, |pk| pk.ports[&A].station), None);
    });
}

/// `/clone` gives a port's data to another place: what it aims at goes along, and data without
/// the place (an older version's) stays as it is.
#[test]
fn a_copied_port_aims_as_far_from_itself() {
    let port = || {
        Compound::from([(
            "ports".into(),
            Tag::List(vec![Tag::Compound(Compound::from([
                ("Pos".into(), Tag::IntArray(A.to_vec())),
                ("Target".into(), Tag::IntArray(vec![8, 66, 5, 7])),
            ]))]),
        )])
    };
    let target = |own: &mut Compound| {
        let mut got = None;
        carried::each(own, "ports", |c| got = c.get(&"Target".into()).cloned());
        got
    };
    let mut own = port();
    carried::note_places(&mut own);
    carried::from_places(&mut own, B);
    let moved = [8 + B[0] - A[0], 66, 5, 7];
    assert_eq!(target(&mut own), Some(Tag::IntArray(moved.to_vec())));
    let mut old = port();
    carried::from_places(&mut old, B);
    assert_eq!(target(&mut old), Some(Tag::IntArray(vec![8, 66, 5, 7])));
}

/// Create for Java saves how far a port's target is from it.
#[test]
fn a_port_of_java_s_aims_as_far_from_itself() {
    use create_engine::java_contents;
    use create_engine::schematic::Nbt;
    let ints = |v: &[i32]| Nbt::IntArray(v.to_vec());
    let read = |target| {
        let mut data = Nbt::compound([
            ("AddressFilter", Nbt::String("A".into())),
            ("Target", target),
        ]);
        java_contents::read(Block::WhitePostbox, &mut data, &|item, _| Some(item));
        let Tag::Compound(data) = crate::glue::schematics::body::to_game(&data) else {
            panic!()
        };
        let mut own = crate::glue::entity_data::join(&data, A, "Pos", &SAVED);
        carried::from_places(&mut own, A);
        let mut got = None;
        carried::each(&mut own, "ports", |c| got = Some(c.clone()));
        got.unwrap()
    };
    let station = read(Nbt::compound([
        ("type", Nbt::String("create:train_station".into())),
        ("relative_pos", ints(&[1, 0, -2])),
    ]));
    let there = Tag::IntArray(vec![A[0] + 1, A[1], A[2] - 2]);
    assert_eq!(station.get(&"Station".into()), Some(&there));
    let chain = read(Nbt::compound([
        ("type", Nbt::String("create:chain_conveyor".into())),
        ("relative_pos", ints(&[1, 5, 0])),
        ("connection", ints(&[0, 0, 9])),
        ("flipped", Nbt::Byte(1)),
        ("chain_pos", Nbt::Float(2f32.to_bits())),
    ]));
    let there = Tag::IntArray(vec![A[0] + 1, A[1] + 5, A[2], 1, 0, 0, 9, 1]);
    assert_eq!(chain.get(&"Target".into()), Some(&there));
}

/// What waited for a postbox Create for Java hadn't loaded is in its railway's file.
#[test]
fn the_postboxes_of_java_s_stations_are_read_once() {
    in_world("the_postboxes_of_java_s_stations_are_read_once", |s| {
        let file = |count: i32| {
            let item = Tag::compound([
                ("Slot", Tag::Int(3)),
                ("id", Tag::String("minecraft:iron_chain".into())),
                ("count", Tag::Int(count)),
            ]);
            let buffer = Tag::compound([("Size", Tag::Int(18)), ("Items", Tag::List(vec![item]))]);
            let port = Tag::compound([
                ("Address", Tag::String("Far".into())),
                ("OfflineBuffer", buffer),
                ("Primed", Tag::Byte(1)),
                ("Pos", Tag::IntArray(A.to_vec())),
            ]);
            let station = Tag::compound([
                ("BlockEntityPos", Tag::IntArray(B.to_vec())),
                ("Ports", Tag::List(vec![port])),
            ]);
            let points = Tag::compound([("create:station", Tag::List(vec![station]))]);
            let graph = Tag::compound([("Points", points)]);
            let data = Tag::compound([("RailGraphs", Tag::List(vec![graph]))]);
            crate::glue::world_data::tests::javas("", Compound::from([("data".into(), data)]))
        };
        let java = s
            .world
            .as_ref()
            .unwrap()
            .path()
            .join("data/create_tracks.dat");
        std::fs::create_dir_all(java.parent().unwrap()).unwrap();
        std::fs::write(&java, file(7)).unwrap();
        station_ports::world_save_start(&mut s.level());
        std::fs::write(&java, file(8)).unwrap();
        station_ports::reset();
        station_ports::world_save_start(&mut s.level());
        assert_eq!(station_ports::joined(0, B), [A]);
        write(s, A, AIR, POSTBOX);
        tick(s);
        with(0, |pk| pk.port(A, false).station = Some(B));
        station_ports::attach(0, A);
        let held = with(0, |pk| {
            pk.ports[&A].items[3].as_ref().map(|p| p.stack.count())
        });
        assert_eq!(held, Some(7));
    });
}

/// A station that lost its track keeps its mail in its block, which is read after the postboxes of
/// its column came. Taking it writes the joins before that column is on disk.
#[test]
fn what_a_broken_station_kept_comes_once_though_the_game_dies() {
    let test = "what_a_broken_station_kept_comes_once_though_the_game_dies";
    in_world(test, |s| {
        let item = Tag::compound([
            ("Slot", Tag::Int(3)),
            ("id", Tag::String("minecraft:iron_chain".into())),
            ("count", Tag::Int(7)),
        ]);
        let port = Tag::compound([
            (
                "OfflineBuffer",
                Tag::compound([("Items", Tag::List(vec![item]))]),
            ),
            ("Primed", Tag::Byte(1)),
            ("Pos", Tag::IntArray(A.to_vec())),
        ]);
        let point = Compound::from([("Ports".into(), Tag::List(vec![port]))]);
        let held = || {
            with(0, |pk| {
                pk.ports[&A].items[3].as_ref().map(|p| p.stack.count())
            })
        };
        let comes = |news: i32| {
            with(0, |pk| {
                let port = pk.port(A, false);
                (port.station, port.news) = (Some(B), news);
                port.items[3] = None;
            });
            station_ports::attach(0, A);
            held()
        };
        station_ports::world_save_start(&mut s.level());
        write(s, A, AIR, POSTBOX);
        tick(s);
        assert_eq!(comes(0), None);
        station_ports::migrated(&mut s.level(), B, &point);
        assert_eq!(held(), Some(7));
        station_ports::migrated(&mut s.level(), B, &point);
        assert_eq!(comes(1), None, "taken twice");

        let dies = |s: &mut TestServer| {
            station_ports::reset();
            station_ports::world_save_start(&mut s.level());
        };
        assert!(station_ports::save_now(&s.level()));
        dies(s);
        assert_eq!(comes(1), None, "its column was saved");
        dies(s);
        assert_eq!(comes(0), Some(7), "its column wasn't");
        assert!(station_ports::save_now(&s.level()));
        station_ports::world_save_start(&mut s.level());
        station_ports::world_saved(true);
        station_ports::world_save_start(&mut s.level());
        dies(s);
        assert_eq!(comes(0), None, "the whole world was saved");
    });
}

fn lands(s: &mut TestServer, pos: [i32; 3], name: &str) {
    let state = crate::glue::contraptions::num(s.state(name));
    let written = crate::glue::contraptions::put_back_blocks(&mut s.level(), &[(pos, state)]);
    assert!(written.contains(&pos), "{name}");
}

const STONE: &str = "minecraft:stone";

/// A structure lands its block at B and another lands `next` there before the host tells of
/// either.
#[test]
fn a_block_another_lands_on_in_the_same_tick_drops_its_packages_once() {
    in_world(
        "a_block_another_lands_on_in_the_same_tick_drops_its_packages_once",
        |s| {
            for ((name, block), next) in BLOCKS.into_iter().flat_map(|b| [(b, STONE), (b, b.0)]) {
                let n = placed_full(s, A, name, block);
                take(s, A);
                notice(s, A, name, AIR);
                tick(s);
                s.held_notices = Some(Vec::new());
                lands(s, B, name);
                land(s, B, true);
                assert_eq!((held(B), s.dropped.len()), (n, 0), "{name}");
                lands(s, B, next);
                assert_eq!((held(B), s.dropped.len()), (0, n), "{next} on {name}");
                s.release_notices();
                tick(s);
                tick(s);
                assert_eq!((held(B), s.dropped.len()), (0, n), "{next} on {name}");
                // Nothing waits for the next block there.
                write(s, B, next, AIR);
                tick(s);
                let n = placed_full(s, B, name, block);
                write(s, B, name, AIR);
                tick(s);
                assert_eq!((held(B), s.dropped.len()), (0, n), "{name} after {next}");
                s.dropped.clear();
            }
        },
    );
}

#[test]
fn a_standing_block_landed_on_drops_its_packages_once() {
    in_world("a_standing_block_landed_on_drops_its_packages_once", |s| {
        s.whole_transactions = true;
        for ((name, block), next) in BLOCKS.into_iter().flat_map(|b| [(b, STONE), (b, b.0)]) {
            for synced in [false, true] {
                s.container(B, name, 18);
                s.set_entity_kind(B, crate::glue::kinetics::kind().unwrap());
                notice(s, B, AIR, name);
                carried::settle(&mut s.level(), None);
                let n = fill(s, B, block);
                if synced {
                    automation::sync(&mut s.level());
                }
                s.dropped.clear();
                s.held_notices = Some(Vec::new());
                lands(s, B, next);
                s.release_notices();
                tick(s);
                let what = format!("{next} on {name}, in its slots: {synced}");
                assert_eq!((held(B), s.dropped.len()), (0, n), "{what}");
                write(s, B, next, AIR);
                tick(s);
                assert_eq!(s.dropped.len(), n, "{what}");
            }
        }
    });
}

/// Its chains drop with it, and the conveyor at their other end lets go.
#[test]
fn a_conveyor_landed_on_drops_its_chains_once() {
    in_world("a_conveyor_landed_on_drops_its_chains_once", |s| {
        let far = [B[0], B[1], B[2] + 8];
        for pos in [B, far] {
            write(s, pos, AIR, CONVEYOR);
        }
        tick(s);
        let joined = chain_command(&mut s.level(), B, far, true);
        assert_eq!(connections(0, far).len(), 1, "{joined}");
        let chains = with(0, |pk| pk.chains.chain_drops(B).len());
        assert!(chains > 0);
        s.dropped.clear();
        s.held_notices = Some(Vec::new());
        lands(s, B, STONE);
        assert_eq!((s.dropped.len(), connections(0, far).len()), (chains, 0));
        s.release_notices();
        tick(s);
        assert_eq!(s.dropped.len(), chains);
    });
}

/// `FrogportBlockEntity.tick`: the mouth closed by hand is heard once it is shut, not before, and
/// not at all where it is opened again in time.
#[test]
fn a_frogport_is_heard_shutting_once_it_is_shut() {
    in_world("a_frogport_is_heard_shutting_once_it_is_shut", |s| {
        write(s, A, AIR, FROGPORT);
        s.container(A, FROGPORT, 1);
        s.entity_data.insert(A, Default::default());
        with(0, |pk| {
            pk.port(A, true);
        });
        let ticks = |s: &mut TestServer, open: bool, n: usize| {
            frog_draw::viewed(0, A, open);
            let mut heard = Vec::new();
            for i in 0..n {
                s.game_time += 1;
                s.sounds.clear();
                frog_draw::sync(&mut s.level());
                if s.sounds.iter().any(|n| n == "create:frogport_close") {
                    heard.push(i);
                }
            }
            heard
        };
        ticks(s, false, 2);
        assert_eq!(ticks(s, true, 20), [0usize; 0]);
        assert_eq!(ticks(s, false, 20), [3]);
        ticks(s, true, 20);
        assert_eq!(ticks(s, false, 2), [0usize; 0]);
        assert_eq!(ticks(s, true, 20), [0usize; 0]);
    });
}
