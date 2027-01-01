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
use crate::platform::{BlockUpdateFlags, Compound, ItemStack, Tag};
use create_engine::controller::Lectern;
use create_engine::elevator::column_of;
use create_engine::kinetics::Dir;
use create_engine::lifts::ContactNames;
use create_engine::network::Place;
use create_engine::observe::Observer;
use create_engine::pos::saturating_add as add;
use create_engine::tank::{Fluid, Tank};
use std::collections::HashSet;

const CAPACITY: u32 = 8000;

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
    // `PressingBehaviour.write`'s `Running`, `Mode` and `Ticks`.
    Case {
        name: "create:mechanical_press[facing=north]",
        fill: |_, pos| {
            with_world(|w| {
                let p = w.dims[0].presses.get_mut(&pos).unwrap();
                p.start(create_engine::press::Mode::Belt);
                p.ticks = 90;
            });
        },
        held: |_, pos| {
            with_world(|w| {
                let p = w.dims[0].presses.get(&pos).filter(|p| p.running)?;
                Some(format!("{:?} {}", p.mode, p.ticks))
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
        drops: &["minecraft:stone"],
    },
    Case {
        name: SHAFT,
        fill: |s, pos| {
            let bracket = Tag::compound([
                ("Wooden", Tag::Byte(1)),
                ("Facing", Tag::Int(1)),
                ("AlongFirst", Tag::Byte(1)),
                ("Kind", Tag::Int(2)),
            ]);
            load(s, pos, "BracketState", bracket);
        },
        held: |s, pos| saved(s, pos, "BracketState").map(|t| format!("{t:?}")),
        drops: &["create:wooden_bracket"],
    },
    Case {
        name: "create:mechanical_crafter[facing=north,pointing=up]",
        fill: |_, pos| {
            with_world(|w| {
                let stack = create_engine::crafter::Stack::plain("minecraft:stone", 1);
                let crafter = create_engine::crafter::Crafter {
                    grid: vec![((0, 0), stack)],
                    ..Default::default()
                };
                w.dims[0].crafters.insert(pos, crafter);
                w.dims[0].crafter_covers.insert(pos);
            });
        },
        held: |_, pos| {
            with_world(|w| {
                let c = w.dims[0]
                    .crafters
                    .get(&pos)
                    .filter(|c| !c.grid.is_empty())?;
                let covered = w.dims[0].crafter_covers.contains(&pos);
                Some(format!("{:?} {covered}", c.grid))
            })
            .flatten()
        },
        drops: &["create:crafter_slot_cover", "minecraft:stone"],
    },
    Case {
        name: "create:content_observer[facing=south,powered=false,target=wall]",
        fill: fill_detector,
        held: detector_filter,
        drops: &["create:filter"],
    },
    Case {
        name: "create:stockpile_switch[facing=north,level=0,target=wall]",
        fill: fill_detector,
        held: detector_filter,
        drops: &["create:filter"],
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
    Case {
        name: GOODS_CLOTH,
        fill: |s, pos| {
            let goods = [
                named(s, "create:filter"),
                full_shulker(s),
                s.stack_of("create:linked_controller", 1),
            ];
            let goods = goods.iter().map(|g| nbt(s, g)).collect();
            let cloth = [
                ("Items".into(), Tag::List(goods)),
                ("Facing".into(), Tag::Int(1)),
            ];
            load(s, pos, "ClothState", one(Tag::Compound(cloth.into())));
        },
        held: |s, pos| cloth(s, pos).map(|c| format!("{c:?}")),
        drops: &["create:filter", SHULKER, "create:linked_controller"],
    },
    Case {
        name: SHOP_CLOTH,
        fill: |s, pos| {
            let shop = shop(s, add(pos, TICKER_FROM));
            load(s, pos, "ClothState", one(shop));
        },
        held: |s, pos| cloth(s, pos).map(|c| format!("{c:?}")),
        drops: &[],
    },
    Case {
        name: "create:stock_ticker[facing=north]",
        fill: |s, pos| {
            let list = |item: &str| Tag::List(vec![nbt(s, &named(s, item))]);
            let ticker = [
                ("Freq".into(), Tag::IntArray(vec![1, 2, 3, 4])),
                ("PreviousAddress".into(), Tag::String("Depot".into())),
                ("ReceivedPayments".into(), list("create:linked_controller")),
                ("Categories".into(), list("create:filter")),
            ];
            load(s, pos, "StockTicker", one(Tag::Compound(ticker.into())));
        },
        held: |s, pos| saved(s, pos, "StockTicker").map(|t| format!("{t:?}")),
        drops: &["create:linked_controller", "create:filter"],
    },
    Case {
        name: "create:placard[face=wall,facing=north,powered=false,waterlogged=false]",
        fill: |s, pos| {
            let item = nbt(s, &named(s, "create:filter"));
            load(s, pos, "PlacardItem", item);
        },
        held: |s, pos| saved(s, pos, "PlacardItem").map(|t| format!("{t:?}")),
        drops: &["create:filter"],
    },
    Case {
        name: "create:copycat_step[facing=north,half=bottom,waterlogged=false]",
        fill: |s, pos| crate::glue::copycat::fill_copycat(pos, named(s, "create:filter")),
        held: |s, pos| saved(s, pos, "CopycatItem").map(|t| format!("{t:?}")),
        drops: &["create:filter"],
    },
];

const SHAFT: &str = "create:shaft[axis=x,waterlogged=false]";
const GOODS_CLOTH: &str = "create:white_table_cloth[entity=true]";
const SHOP_CLOTH: &str = "create:red_table_cloth[entity=true]";
const SHULKER: &str = "minecraft:shulker_box";
/// Where a shop's ticker is from its cloth.
const TICKER_FROM: [i32; 3] = [5, 0, -2];

fn fill_detector(s: &mut TestServer, pos: [i32; 3]) {
    let filter = filters::filter_of(s, &s.stack_of("create:filter", 1));
    with_world(|w| w.dims[0].detectors.set_filter(pos, Some(filter)).unwrap());
}

fn detector_filter(_: &mut TestServer, pos: [i32; 3]) -> Option<String> {
    with_world(|w| Some(w.dims[0].detectors.filter(pos)?.describe())).flatten()
}

fn nbt(s: &TestServer, stack: &ItemStack) -> Tag {
    Tag::Compound(stack.to_nbt(s).unwrap())
}

fn named(s: &TestServer, item: &str) -> ItemStack {
    let mut stack = s.stack_of(item, 1);
    let name = ("minecraft:custom_name".into(), Tag::String("Mine".into()));
    stack.set_components(Compound::from([name])).unwrap();
    stack
}

fn full_shulker(s: &TestServer) -> ItemStack {
    let mut stack = s.stack_of(SHULKER, 1);
    let slot = [
        ("slot".into(), Tag::Int(4)),
        ("item".into(), nbt(s, &named(s, "create:filter"))),
    ];
    let slots = Tag::List(vec![Tag::Compound(slot.into())]);
    stack
        .set_components(Compound::from([("minecraft:container".into(), slots)]))
        .unwrap();
    stack
}

/// A shop looking west that sells for the ticker at `ticker`, as its block entity saves it.
fn shop(s: &TestServer, ticker: [i32; 3]) -> Tag {
    let sold = Tag::compound([
        ("item_stack", nbt(s, &named(s, "create:filter"))),
        ("count", Tag::Int(3)),
    ]);
    let stacks = Tag::compound([("entries", Tag::List(vec![sold]))]);
    let order = Tag::compound([
        ("ordered_stacks", stacks),
        ("ordered_crafts", Tag::List(Vec::new())),
    ]);
    let shop = [
        ("Order", order),
        ("Address", Tag::String("Depot".into())),
        ("Ticker", Tag::IntArray(ticker.to_vec())),
        ("Dim", Tag::String("minecraft:overworld".into())),
        ("Owner", Tag::IntArray(vec![0, 0, 0, PLAYER as i32])),
    ];
    Tag::compound([
        ("Facing", Tag::Int(1)),
        ("Shop", Tag::compound(shop)),
        ("Price", nbt(s, &named(s, "create:linked_controller"))),
        ("PriceCount", Tag::Int(12)),
    ])
}

/// A subsystem's column list of the one block, as its block entity keeps it.
fn one(entry: Tag) -> Tag {
    Tag::List(vec![entry])
}

/// The entry of [`one`].
fn only(list: Tag) -> Compound {
    let Tag::List(l) = list else {
        panic!("{list:?}");
    };
    let [Tag::Compound(c)] = l.as_slice() else {
        panic!("{l:?}");
    };
    c.clone()
}

/// What is saved of the cloth at `pos`, its ticker as far as it is from it.
fn cloth(s: &mut TestServer, pos: [i32; 3]) -> Option<Compound> {
    let mut c = only(saved(s, pos, "ClothState")?);
    // `lazyTick` looks these up again.
    c.remove(&"Occluded".into());
    c.remove(&"Stock".into());
    if let Some(Tag::Compound(shop)) = c.get_mut(&"Shop".into())
        && let Some(Tag::IntArray(t)) = shop.get_mut(&"Ticker".into())
    {
        t.iter_mut().zip(pos).for_each(|(t, p)| *t -= p);
    }
    Some(c)
}

/// `value` under `key` read into the block at `pos`, as its column loads.
fn load(s: &mut TestServer, pos: [i32; 3], key: &str, value: Tag) {
    let block = s.level().create_block(pos).unwrap();
    let data = Compound::from([(key.into(), value)]);
    for system in crate::glue::SUBSYSTEMS {
        system.load_entity(&mut s.level(), pos, block, &data);
    }
}

/// What the column of `pos` saves under `key` for its block.
fn saved(s: &mut TestServer, pos: [i32; 3], key: &str) -> Option<Tag> {
    let mut out = crate::glue::entity_data::Entities::default();
    for system in crate::glue::SUBSYSTEMS {
        system.save_entities(&s.level(), [pos[0] >> 4, pos[2] >> 4], &mut out);
    }
    out.remove(&pos)?.remove(&key.into())
}

fn in_world(test: &str, run: impl Fn(&mut TestServer, &Case)) {
    isolated_assembly(
        &format!("glue::contraptions::carried_tests::{test}"),
        || {
            let extra: Vec<_> = CASES.iter().map(|c| (c.name, 0)).collect();
            let items = [
                "create:linked_controller",
                "create:filter",
                SHULKER,
                "create:wooden_bracket",
                "create:crafter_slot_cover",
            ];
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
    crate::glue::processing::Processing.drop_gone(&mut s.level());
    crate::glue::logistics::Arms.level_tick(&mut s.level());
    crate::glue::decor::Decor.level_tick(&mut s.level());
    crate::glue::stock::Stock.drop_gone(&mut s.level());
    crate::glue::stock::Stock.level_tick(&mut s.level());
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

/// The host tells of the last block alone: nothing of the first is left to drop later or to go on
/// without its block.
#[test]
fn a_block_another_lands_on_in_the_same_tick_drops_what_it_brought() {
    in_world(
        "a_block_another_lands_on_in_the_same_tick_drops_what_it_brought",
        |s, case| {
            for next in ["minecraft:stone", case.name] {
                stand(s, case, A);
                actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
                s.place(A, AIR);
                notice(s, A, case.name, AIR);
                tick(s);
                s.dropped_items.clear();

                s.held_notices = Some(Vec::new());
                let first = [(B, super::num(s.state(case.name)))];
                let written = super::put_back_blocks(&mut s.level(), &first);
                assert!(written.contains(&B), "{}", case.name);
                actors::release_storage(&mut s.level(), KEY, |o| add(B, o), |_| true);
                let brought = (case.held)(s, B);
                assert!(brought.is_some(), "{}", case.name);
                let then = [(B, super::num(s.state(next)))];
                let written = super::put_back_blocks(&mut s.level(), &then);
                assert!(written.contains(&B), "{next} on {}", case.name);
                s.release_notices();
                tick(s);
                filters::drop_gone(&mut s.level());
                let known = |i: &&str| case.drops.contains(i);
                let mut fell: Vec<_> = items(s).into_iter().filter(known).collect();
                fell.sort_unstable();
                let mut want = case.drops.to_vec();
                want.sort_unstable();
                assert_eq!(fell, want, "{next} on {}", case.name);
                let left = (case.held)(s, B);
                assert_ne!(left, brought, "{next} on {}", case.name);
                assert!(
                    left.is_none() || next == case.name,
                    "{}: {left:?}",
                    case.name
                );
                clear_at(s, next, B);
                crate::glue::settle_unheard(&mut s.level());
            }
        },
    );
}

#[test]
fn a_cart_brings_back_what_its_blocks_held() {
    in_world("a_cart_brings_back_what_its_blocks_held", |s, case| {
        let o = [1, 0, 0];
        for placed in [true, false] {
            let held = stand(s, case, add(A, o));
            actors::carry_held(&mut s.level(), KEY, A, &[(o, 0)], &HashSet::new());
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
            with_world(|w| {
                w.read_hose(
                    0,
                    pos,
                    create_engine::plumbing::SavedHose::new(n as f32, tank),
                )
            });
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
    Over {
        name: GOODS_CLOTH,
        other: SHOP_CLOTH,
        fill: |s, pos, n| {
            let item = ["create:filter", "create:linked_controller"][n as usize - 1];
            let goods = Tag::List(vec![nbt(s, &s.stack_of(item, 1))]);
            load(s, pos, "ClothState", one(Tag::compound([("Items", goods)])));
        },
        held: |s, pos| cloth(s, pos).map(|c| format!("{c:?}")),
        drops: &["create:filter"],
    },
    Over {
        name: "create:schematicannon",
        other: "mymod:cannon",
        fill: |_, pos, n| crate::glue::schematics::load_cannon(pos, n as i32),
        held: |s, pos| crate::glue::schematics::cannon_text(s, pos),
        drops: &[],
    },
];

/// `Contraption.addBlocksToWorld` breaks what stands there and only then loads what the block
/// carried, though the host tells of both in one notice after the tick, or in none where the
/// same state stood there. In a player's action, as a station's screen takes a train apart, it
/// tells of each write as it is made.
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
                    ("mymod:cannon", Block::Schematicannon),
                ] {
                    add_alias(r, id, block).unwrap();
                }
            });
            with_test_world(world, || {
                note_level(s.level().level, 0);
                for case in LANDING {
                    let both = [case.name, case.other];
                    let pairs = both.iter().flat_map(|a| both.map(|b| (*a, b)));
                    for ((name, stood), at_once) in
                        pairs.flat_map(|pair| [(pair, false), (pair, true)])
                    {
                        let what = format!("{name} on {stood}, told at once: {at_once}");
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

                        s.tells_all = at_once;
                        s.held_notices = (!at_once).then(Vec::new);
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
                        s.tells_all = false;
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

/// A block and what a player set or put in it, by the keys its block entity saves it under.
type Setting = (&'static str, fn(&TestServer) -> Compound);

const SETTINGS: &[Setting] = &[
    (
        "create:content_observer[facing=north,powered=false,target=wall]",
        filter,
    ),
    (
        "create:redstone_link[facing=up,powered=false,receiver=false]",
        |s| {
            let other = nbt(s, &s.stack_of("create:linked_controller", 1));
            Compound::from([
                ("FrequencyFirst".into(), filter_tag(s)),
                ("FrequencyLast".into(), other),
            ])
        },
    ),
    (
        "create:analog_lever[face=floor,facing=north,powered=false]",
        |_| int("State", 7),
    ),
    (
        "create:stockpile_switch[facing=north,level=0,target=wall]",
        |s| {
            let mut c = filter(s);
            c.extend(int("OnAboveAmount", 77));
            c.extend(int("OffBelowAmount", -33));
            c
        },
    ),
    ("create:rotation_speed_controller[axis=x]", |_| {
        int("ScrollValue", 77)
    }),
    (
        "create:copper_backtank[facing=north,waterlogged=false]",
        |_| {
            let mut c = int("Air", 500);
            c.extend(int("CapacityEnchantment", 2));
            c
        },
    ),
    (
        "create:mechanical_saw[axis_along_first=false,facing=up,flipped=false]",
        filter,
    ),
    (
        "create:brass_funnel[extracting=true,facing=north,powered=false,waterlogged=false]",
        |s| {
            let mut c = filter(s);
            c.extend(int("FilterAmount", 5));
            c
        },
    ),
    ("create:smart_chute[powered=false]", filter),
    ("create:basin[facing=down]", |s| {
        let lava = Tag::compound([
            ("FluidName", Tag::String("minecraft:lava".into())),
            ("Amount", Tag::Int(300)),
        ]);
        let mut c = filter(s);
        let tanks = Tag::compound([("Input", Tag::List(vec![lava]))]);
        c.insert("BasinTanks".into(), tanks);
        c
    }),
    ("create:deployer[axis_along_first=true,facing=north]", |s| {
        let mut c = filter(s);
        let hand = [
            ("Values", Tag::IntArray(vec![0, 0, 0, 3, 0, 0, 0])),
            ("HeldItem", Tag::String("create:linked_controller".into())),
        ];
        c.insert("DeployerState".into(), Tag::compound(hand));
        c
    }),
    (
        "create:pulse_repeater[facing=north,inverted=false,powered=false,powering=false]",
        |_| int("ScrollValue", 77),
    ),
    ("create:blaze_burner[blaze=kindled,facing=north]", |_| {
        let mut c = int("fuelLevel", 1);
        c.extend(int("burnTimeRemaining", 500));
        c
    }),
    (
        "create:mechanical_crafter[facing=north,pointing=up]",
        |_| {
            let input = [
                ("Controller", Tag::Byte(1)),
                ("Data", Tag::IntArray(vec![0, 0, 0])),
            ];
            Compound::from([
                ("Cover".into(), Tag::Byte(1)),
                ("ConnectedInput".into(), Tag::compound(input)),
            ])
        },
    ),
    (
        "create:creative_fluid_tank[bottom=true,shape=window,top=true]",
        |_| {
            let lava = [("FluidName", Tag::String("minecraft:lava".into()))];
            Compound::from([("CreativeTank".into(), Tag::compound(lava))])
        },
    ),
    ("create:brass_tunnel[axis=x,shape=straight]", |_| {
        let brass = [
            ("SelectionMode", Tag::Int(3)),
            ("Item", Tag::String("create:filter".into())),
            ("Count", Tag::Int(3)),
        ];
        Compound::from([("BrassTunnel".into(), Tag::compound(brass))])
    }),
    (
        "create:weighted_ejector[facing=north,powered=false]",
        |_| {
            // Its lid down on the way, as it lands.
            let v = vec![0, 0, 0, 5, 2, 2, 1f32.to_bits() as i32, 0, 12];
            Compound::from([(
                "EjectorState".into(),
                Tag::compound([("v", Tag::IntArray(v))]),
            )])
        },
    ),
    ("create:display_link[facing=up,powered=false]", |_| {
        let link = [
            ("TargetOffset", Tag::IntArray(vec![2, 1, 0])),
            ("TargetLine", Tag::Int(2)),
            ("Source", Tag::String("create:item_list".into())),
            ("Label", Tag::String("Stock".into())),
        ];
        Compound::from([("DisplayLink".into(), Tag::compound(link))])
    }),
    (
        "create:nixie_tube[face=floor,facing=north,waterlogged=false]",
        |_| {
            let text = [
                ("Text", Tag::String("Depot".into())),
                ("Index", Tag::Int(1)),
            ];
            Compound::from([("NixieText".into(), Tag::compound(text))])
        },
    ),
    (
        "create:clipboard[face=wall,facing=north,waterlogged=false,written=true]",
        |s| {
            let written = nbt(s, &named(s, "create:clipboard"));
            Compound::from([("ClipboardItem".into(), written)])
        },
    ),
    ("create:shaft[axis=x,waterlogged=false]", |_| {
        let bracket = [
            ("Wooden", Tag::Byte(1)),
            ("Facing", Tag::Int(1)),
            ("Kind", Tag::Int(2)),
        ];
        let owner = Tag::IntArray(vec![0, 0, 0, PLAYER as i32]);
        Compound::from([
            ("BracketState".into(), Tag::compound(bracket)),
            ("Owner".into(), owner),
        ])
    }),
    ("create:mechanical_bearing[facing=up]", |_| {
        int("ScrollOption", 1)
    }),
    (
        "create:radial_chassis[axis=y,sticky_east=false,sticky_north=false,sticky_south=false,sticky_west=false]",
        |_| int("ChassisRange", 3),
    ),
    (
        "create:stock_link[face=floor,facing=north,powered=false,waterlogged=false]",
        |_| {
            let link = [("Freq", Tag::IntArray(vec![1, 2, 3, 4]))];
            Compound::from([("StockLink".into(), one(Tag::compound(link)))])
        },
    ),
    ("create:redstone_requester[axis=x,powered=false]", |_| {
        let requester = [
            ("State", Tag::IntArray(vec![0, 0, 1])),
            ("EncodedAddress", Tag::String("Depot".into())),
        ];
        Compound::from([("Requester".into(), one(Tag::compound(requester)))])
    }),
    (
        "create:factory_gauge[face=wall,facing=north,powered=false,waterlogged=false]",
        |s| {
            let panel = |slot| {
                Tag::compound([
                    ("Slot", Tag::Byte(slot)),
                    ("Settings", Tag::IntArray(vec![64, 1, 1, 5])),
                    ("RecipeAddress", Tag::String("Depot".into())),
                    ("Filter", filter_tag(s)),
                ])
            };
            let panels = Tag::List(vec![panel(0), panel(3)]);
            Compound::from([("GaugePanels".into(), panels)])
        },
    ),
    (
        "create:display_board[down=false,facing=north,up=false,waterlogged=false]",
        |_| {
            let line = |colour| [colour, 1, 1, 1, 7f32.to_bits() as i32, 0, 32];
            let nums = [&[1, 1, 2][..], &line(3), &line(-1)].concat();
            let texts = ["a", "Depot", "b", "Stock"].map(|t| Tag::String(t.into()));
            let board = [
                ("nums", Tag::IntArray(nums)),
                ("texts", Tag::List(texts.into())),
            ];
            Compound::from([("FlapDisplay".into(), Tag::compound(board))])
        },
    ),
];

fn int(key: &str, value: i32) -> Compound {
    Compound::from([(key.into(), Tag::Int(value))])
}

fn filter_tag(s: &TestServer) -> Tag {
    filters::filter_to_nbt(s, &filters::filter_of(s, &named(s, "create:filter"))).unwrap()
}

fn filter(s: &TestServer) -> Compound {
    Compound::from([("Filter".into(), filter_tag(s))])
}

/// What an ejector saves, its own place taken off.
fn from_itself(saved: Option<Tag>, pos: [i32; 3]) -> Option<Tag> {
    let mut saved = saved;
    if let Some(Tag::Compound(c)) = &mut saved
        && let Some(Tag::IntArray(v)) = c.get_mut(&"v".into())
    {
        v.iter_mut().zip(pos).for_each(|(v, p)| *v -= p);
    }
    saved
}

/// What a block saves that no row of [`SETTINGS`] has: the blocks (none: all), its keys, and the
/// test that has it or why nothing of a player's is lost with it.
const ELSEWHERE: &[(&[&str], &[&str], &str)] = &[
    (
        &[],
        &[
            "StockTicker",
            "ClothState",
            "PlacardItem",
            "CopycatItem",
            "ControllerData",
        ],
        "CASES",
    ),
    (
        &[],
        &[
            "ArmState",
            "Schematicannon",
            "ElevatorContact",
            "SmartPipe",
            "DrainTank",
        ],
        "CASES",
    ),
    (&[], &["Supply", "HatchFilter", "Inventory"], "CASES"),
    (&["brass_tunnel"], &["Filters"], "CASES"),
    (&["track_observer"], &["Filter"], "CASES"),
    (&[], &["FluidTank", "SpoutTank", "HosePulley"], "LANDING"),
    (
        &[],
        &["CopycatMaterial"],
        "a_train_keeps_what_its_signs_placards_hatches_and_copycats_hold",
    ),
    (
        &[],
        &["Packager", "PackagePort", "ChainConveyor"],
        "packages::carried_tests",
    ),
    (&[], &["GroupedItems"], "processing::carried"),
    (
        &["contraption_controls"],
        &["Filter", "Disabled"],
        "refused_controls_go_back_to_the_world",
    ),
    (
        &["mechanical_roller"],
        &["Filter", "ScrollValue"],
        "a_configured_roller_keeps_its_settings_through_assembly_saving_and_put_back",
    ),
    // A cart assembler and a track can't be moved (`BlockMovementChecks`), and a crushing wheel
    // controller goes with its wheels.
    (&["cart_assembler"], &["ScrollOption"], "unmovable"),
    (
        &["track"],
        &["Connections", "BoundLocation", "BoundDimension"],
        "unmovable",
    ),
    (
        &["crushing_wheel_controller"],
        &["CrusherState"],
        "unmovable",
    ),
    // Create's own, which the port reads and saves as "ElevatorContact".
    (
        &["elevator_contact"],
        &[
            "ShortName",
            "LongName",
            "LastReportedCurrentFloor",
            "DoorControl",
        ],
        "lifts::tests::a_contact_takes_what_its_data_gives",
    ),
    // How far work is, and what is worked out anew.
    (
        &[],
        &[
            "Running",
            "Mode",
            "Finished",
            "Ticks",
            "NeedsUpdate",
            "TracksCreated",
        ],
        "progress",
    ),
    (
        &[],
        &[
            "RecipeIndex",
            "Progress",
            "NextTick",
            "Breaking",
            "Timer",
            "TurnOff",
        ],
        "progress",
    ),
    (
        &[],
        &[
            "Phase",
            "CountDown",
            "TransferCooldown",
            "ItemPosition",
            "ChangeTimer",
        ],
        "progress",
    ),
    (
        &[],
        &["ChocolateBerries", "HoneyApple", "SweetRoll"],
        "progress",
    ),
    (
        &[],
        &["AssembleNextTick", "Bearing", "Piston", "Lift"],
        "a running anchor stays",
    ),
    (
        &[],
        &[
            "Connections",
            "ConnectionFluids",
            "BoilerState",
            "Powered",
            "Transmit",
        ],
        "live",
    ),
    (&["pulse_repeater"], &["State"], "progress"),
    (
        &[],
        &["CurrentAmount", "CurrentMinAmount", "CurrentMaxAmount"],
        "live",
    ),
    (&[], &["PoweredAfterDelay"], "live"),
    (
        &["item_vault"],
        &["Controller", "Size", "Length", "Uninitialized"],
        "its multiblock's",
    ),
    (
        &[],
        &["isCreative", "BurnerState"],
        "the burner's, of a creative or an older one",
    ),
    (
        &["stockpile_switch"],
        &["Inverted", "InStacks"],
        "beside its amounts",
    ),
    (&[], &["UpTo", "FilterAmount"], "beside the funnel's"),
];

/// The block whose row speaks for `block`: another color, wood or half of the same.
fn family(block: create_engine::Block) -> &'static str {
    match block.name() {
        n if n.ends_with("_nixie_tube") => "nixie_tube",
        "creative_motor" => "rotation_speed_controller",
        "netherite_backtank" => "copper_backtank",
        "brass_belt_funnel" => "brass_funnel",
        "chute" => "smart_chute",
        "pulse_extender" | "pulse_timer" => "pulse_repeater",
        n => n,
    }
}

/// The settings of a block landed on air are its column's to save at once, and still after the
/// host tells of it. Every key a block of Create saves is among them or [`ELSEWHERE`].
#[test]
fn settings_landed_on_air_are_saved_before_and_after_the_notice() {
    isolated_assembly(
        "glue::contraptions::carried_tests::settings_landed_on_air_are_saved_before_and_after_the_notice",
        || {
            let extra: Vec<_> = SETTINGS.iter().map(|c| (c.0, 0)).collect();
            let (mut s, world) = TestServer::with_extra_states_and_items(
                &extra,
                &["create:filter", "create:linked_controller"],
                kinetics::register_kinetics,
            );
            with_test_world(world, || {
                note_level(s.level().level, 0);
                let mut kept_keys: HashSet<(String, String)> = HashSet::new();
                for &(name, settings) in SETTINGS {
                    s.place(A, name);
                    notice(&s, A, AIR, name);
                    let settings = settings(&s);
                    let block = s.level().create_block(A).unwrap();
                    let keys = settings.iter().map(|(k, _)| k.to_string_lossy());
                    kept_keys.extend(keys.map(|k| (family(block).to_owned(), k)));
                    for system in crate::glue::SUBSYSTEMS {
                        system.load_entity(&mut s.level(), A, block, &settings);
                    }
                    let kept = |s: &mut TestServer, pos| -> Vec<(String, Option<Tag>)> {
                        let kept = settings.iter().map(|(k, _)| k.to_string_lossy());
                        kept.map(|k| (k.clone(), from_itself(saved(s, pos, &k), pos)))
                            .collect()
                    };
                    let was = kept(&mut s, A);
                    assert!(was.iter().all(|(_, v)| v.is_some()), "{name} {was:?}");
                    actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
                    s.place(A, AIR);
                    notice(&s, A, name, AIR);

                    s.held_notices = Some(Vec::new());
                    let at = |o| add(B, o);
                    actors::expect_back(&mut s.level(), KEY, at, |_| true);
                    let land = [(B, super::num(s.state(name)))];
                    super::put_back_blocks(&mut s.level(), &land);
                    actors::release_storage(&mut s.level(), KEY, at, |_| true);
                    assert_eq!(kept(&mut s, B), was, "{name}");
                    s.release_notices();
                    assert_eq!(kept(&mut s, B), was, "{name}, told");
                    assert_eq!(items(&s), [""; 0], "{name}");
                    clear_at(&mut s, name, B);
                }
                // Every key a block saves is in a row, or `ELSEWHERE` says where it is. Those
                // every block may save are looked for once.
                let every = ["Owner", "BracketState", "ScrollOption", "ChassisRange"];
                let every = [&every[..], &["StockLink", "Requester", "GaugePanels"]].concat();
                for block in create_engine::Block::ALL {
                    let name = family(block);
                    let keys = crate::glue::SUBSYSTEMS
                        .iter()
                        .flat_map(|s| s.saved_keys(block));
                    for key in keys {
                        // Create's own, which the port reads and saves as "FlapDisplay".
                        if name == "display_board" && *key != "FlapDisplay" {
                            continue;
                        }
                        let elsewhere = ELSEWHERE.iter().any(|(blocks, keys, _)| {
                            (blocks.is_empty() || blocks.contains(&name)) && keys.contains(key)
                        });
                        let row = kept_keys
                            .iter()
                            .any(|(b, k)| k == key && (b == name || every.contains(key)));
                        assert!(row || elsewhere, "{name} {key}");
                    }
                }
            });
        },
    );
}

/// All the column of `pos` saves of its block, and what a structure takes along of it.
fn saved_and_carried(s: &mut TestServer, pos: [i32; 3]) -> (Compound, Compound) {
    let mut out = crate::glue::entity_data::Entities::default();
    for system in crate::glue::SUBSYSTEMS {
        system.save_entities(&s.level(), [pos[0] >> 4, pos[2] >> 4], &mut out);
    }
    actors::carry_storage(&mut s.level(), KEY, pos, &[([0; 3], 0)]);
    let engine = match actors::storage_to_nbt(&s.level(), KEY) {
        Some(Tag::List(l)) => l.iter().find_map(|b| {
            let Tag::Compound(b) = b else { return None };
            let Some(Tag::Compound(held)) = b.get(&"held".into()) else {
                return None;
            };
            match held.get(&"engine".into()) {
                Some(Tag::Compound(engine)) => Some(engine.clone()),
                _ => None,
            }
        }),
        _ => None,
    };
    (
        out.remove(&pos).unwrap_or_default(),
        engine.unwrap_or_default(),
    )
}

/// `tag` without where the block at [`A`] stood.
fn placeless(tag: &Tag) -> Tag {
    match tag {
        Tag::IntArray(v) => {
            let mut v = v.clone();
            for i in 0..v.len() {
                if v[i..].starts_with(&A) {
                    v[i..i + 3].fill(0);
                }
            }
            Tag::IntArray(v)
        }
        Tag::List(l) => Tag::List(l.iter().map(placeless).collect()),
        Tag::Compound(c) => {
            Tag::Compound(c.iter().map(|(k, v)| (k.clone(), placeless(v))).collect())
        }
        tag => tag.clone(),
    }
}

/// `carry_saved` of what a block saves is what `carry_out` takes of the block itself.
#[test]
fn what_is_saved_of_a_block_rides_as_the_block_does() {
    const TEST: &str =
        "glue::contraptions::carried_tests::what_is_saved_of_a_block_rides_as_the_block_does";
    isolated_assembly(TEST, || {
        type Fill<'a> = Box<dyn Fn(&mut TestServer) + 'a>;
        let mut all: Vec<(&str, Fill)> = Vec::new();
        for case in CASES {
            all.push((
                case.name,
                Box::new(|s| {
                    tick(s);
                    (case.fill)(s, A)
                }),
            ));
        }
        for over in LANDING {
            all.push((over.name, Box::new(|s| (over.fill)(s, A, 1))));
        }
        for (name, settings) in SETTINGS {
            all.push((
                name,
                Box::new(|s| {
                    let settings = settings(s);
                    let block = s.level().create_block(A).unwrap();
                    for system in crate::glue::SUBSYSTEMS {
                        system.load_entity(&mut s.level(), A, block, &settings);
                    }
                }),
            ));
        }
        let extra: Vec<_> = (all.iter().map(|(name, _)| (*name, 0)))
            .collect::<std::collections::BTreeMap<_, _>>()
            .into_iter()
            .collect();
        let items = [
            "create:linked_controller",
            "create:filter",
            SHULKER,
            "create:wooden_bracket",
            "create:crafter_slot_cover",
        ];
        let (mut s, world) =
            TestServer::with_extra_states_and_items(&extra, &items, kinetics::register_kinetics);
        with_test_world(world, || {
            note_level(s.level().level, 0);
            let mut wrong = Vec::new();
            for (name, fill) in &all {
                s.place(A, name);
                notice(&s, A, AIR, name);
                fill(&mut s);
                let state = s.state(name);
                let Some(block) = s.level().create_block(A) else {
                    continue;
                };
                let (own, rides) = saved_and_carried(&mut s, A);
                let Tag::Compound(mut rides) = placeless(&Tag::Compound(rides)) else {
                    unreachable!();
                };
                // The link's own network takes note of the ride; the state of a tunnel at rest.
                rides.remove(&"StockLinkFrom".into());
                if !own.contains_key(&"BrassTunnel".into()) {
                    rides.remove(&"BrassTunnel".into());
                }
                let mut read = Compound::new();
                for system in crate::glue::SUBSYSTEMS {
                    system.carry_saved(&*s.level().host, state, block, &own, &mut read);
                }
                if placeless(&Tag::Compound(read.clone())) != Tag::Compound(rides.clone()) {
                    wrong.push(format!(
                        "{name}\n own {own:?}\n rides {rides:?}\n read {read:?}"
                    ));
                }
                actors::retain_storage(0, |_| false);
                s.place(A, AIR);
                notice(&s, A, name, AIR);
                tick(&mut s);
                s.dropped_items.clear();
            }
            assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
        });
    });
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
                // A standing saw's fall by the game's own removal effects, which don't run here.
                let saw = name.starts_with("create:mechanical_saw");
                let want = if saw { &[] } else { case.drops };
                assert_eq!(items(s), want, "{what}");
                s.dropped_items.clear();
            }
        },
    );
}

/// A train taken apart from its station's screen lands in a player's action, where the game tells
/// of each write as it is made.
#[test]
fn what_lands_on_its_own_kind_in_a_players_action_keeps_what_it_brings() {
    in_world(
        "what_lands_on_its_own_kind_in_a_players_action_keeps_what_it_brings",
        |s, case| {
            let name = case.name;
            // A face-attached block is brittle: it drops where another one stands.
            if name.starts_with("create:smart_fluid_pipe") {
                return;
            }
            let held = stand(s, case, A);
            actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
            s.place(A, AIR);
            notice(s, A, name, AIR);
            s.place(B, name);
            notice(s, B, AIR, name);
            tick(s);

            s.tells_all = true;
            let at = |o| add(B, o);
            actors::expect_back(&mut s.level(), KEY, at, |_| true);
            let land = [(B, super::num(s.state(name)))];
            assert!(super::put_back_blocks(&mut s.level(), &land).contains(&B));
            actors::release_storage(&mut s.level(), KEY, at, |_| true);
            s.tells_all = false;
            tick(s);
            assert_eq!((case.held)(s, B), held, "{name}");
            clear(s, case, B);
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
    turn_addon_point(
        "a_turned_addon_edge_point_finds_the_track_it_was_turned_to",
        false,
    );
}

/// One that is no point now (`None`) isn't on the railway to tell which way it points; turned,
/// it faces its way all the same once it is one again.
#[test]
fn a_turned_edge_point_that_is_off_faces_its_way_once_it_is_on() {
    turn_addon_point(
        "a_turned_edge_point_that_is_off_faces_its_way_once_it_is_on",
        true,
    );
}

fn turn_addon_point(name: &str, off: bool) {
    use crate::api::trains::points::{PointQuery, PointSpec, register_point};
    use crate::glue::trains::{points, tracks};
    use create_engine::network::Target;
    use create_engine::track::TrackShape;
    use std::sync::OnceLock;
    const POINT: &str = "mymod:penalty_anchor";
    static KIND: OnceLock<crate::platform::BlockEntityTypeKey> = OnceLock::new();
    fn anchor(q: &PointQuery<'_>) -> Option<PointSpec> {
        let on = !q.data.contains_key(&"Off".into());
        on.then(|| PointSpec::new(100, true))
    }
    fn setup(r: &mut dyn crate::platform::Registrar) {
        r.block_key(POINT);
        let kind = r.block_entity_type(POINT).blocks(&[POINT]).build();
        let _ = KIND.set(kind);
        register_point(r, POINT, &kind, anchor).unwrap();
    }
    isolated_assembly(
        &format!("glue::contraptions::carried_tests::{name}"),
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
                let mut own = Compound::from([
                    ("TargetTrack".into(), ints([1, -1, 2])),
                    ("TargetDirection".into(), Tag::Byte(1)),
                ]);
                if off {
                    own.insert("Off".into(), Tag::Byte(1));
                }
                s.with_entity(A, POINT, kind, own.clone());
                points::loaded(&s, level, A, &own);
                if !off {
                    ensure();
                }
                let picked = Target {
                    track: [5, 63, 6],
                    front: true,
                    bezier: None,
                };
                with_world(|w| {
                    assert_eq!(w.railway.point_bound(here(A)), !off);
                    assert_eq!(w.railway.net.bound.get(&here(A)), (!off).then_some(&picked));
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
                if off {
                    // A whole turn more before it is a point again.
                    for _ in 0..2 {
                        actors::carry_storage(&mut s.level(), KEY, B, &[([0; 3], 0)]);
                        actors::release_storage(&mut s.level(), KEY, turned, |_| true);
                    }
                    let mut data = s.entity_data[&B].clone();
                    assert_eq!(data.get(&"TargetTrack".into()), Some(&ints([-1, -1, -2])));
                    data.remove(&"Off".into());
                    s.entity_data.insert(B, data.clone());
                    points::loaded(&s, level, B, &data);
                }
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

/// `TableClothBlockEntity.transform` and `AutoRequestData`'s offset: a shop faces another way where
/// its structure turned about the upright axis, its ticker as far from it as it was, for its
/// column and for its clients.
#[test]
fn a_shop_lands_turned_and_as_far_from_its_ticker() {
    use create_engine::contraption::rotate;
    use create_engine::kinetics::Axis;
    in_world(
        "a_shop_lands_turned_and_as_far_from_its_ticker",
        |s, case| {
            if case.name != SHOP_CLOTH {
                return;
            }
            // West, and what a quarter turn about y makes of it (`get2DDataValue`).
            for (axis, quarter, facing) in [(Axis::Y, 90, 0), (Axis::Y, 180, 3), (Axis::X, 90, 1)] {
                stand(s, case, A);
                s.set_entity_kind(A, kinetics::kind().unwrap());
                tick(s);
                let old = Tag::Compound(cloth(s, A).unwrap());
                s.set_entity_data(A, Compound::from([("TableCloth".into(), old)]));
                actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
                s.remove_entity(A);
                s.place(A, AIR);
                notice(s, A, case.name, AIR);
                tick(s);
                s.place(B, case.name);
                s.set_entity_kind(B, kinetics::kind().unwrap());
                s.set_entity_data(B, Compound::new());
                let at = |o| add(B, rotate(o, quarter, axis));
                actors::release_storage(&mut s.level(), KEY, at, |_| true);
                notice(s, B, AIR, case.name);
                tick(s);
                let saved = saved(s, B, "ClothState").unwrap();
                let c = only(saved);
                let what = format!("{axis:?} {quarter}");
                assert_eq!(c.get(&"Facing".into()), Some(&Tag::Int(facing)), "{what}");
                let Some(Tag::Compound(shop)) = c.get(&"Shop".into()) else {
                    panic!("{c:?}");
                };
                let ticker = Tag::IntArray(add(B, TICKER_FROM).to_vec());
                assert_eq!(shop.get(&"Ticker".into()), Some(&ticker), "{what}");
                let shown = s.entity_data[&B].get(&"TableCloth".into()).cloned();
                assert_eq!(shown, Some(Tag::Compound(c)), "{what}");
                s.remove_entity(B);
                clear(s, case, B);
            }
        },
    );
}

/// `Contraption.addBlocksToWorld` breaks a cloth with goods for a plain one.
#[test]
fn a_plain_cloth_landing_on_goods_drops_them() {
    const PLAIN: &str = "create:white_table_cloth[entity=false]";
    isolated_assembly(
        "glue::contraptions::carried_tests::a_plain_cloth_landing_on_goods_drops_them",
        || {
            let (mut s, world) = TestServer::with_extra_states_and_items(
                &[(GOODS_CLOTH, 0), (PLAIN, 1)],
                &["create:linked_controller", SHULKER],
                kinetics::register_kinetics,
            );
            with_test_world(world, || {
                note_level(s.level().level, 0);
                let case = CASES.iter().find(|c| c.name == GOODS_CLOTH).unwrap();
                stand(&mut s, case, B);
                s.place(B, PLAIN);
                notice(&s, B, GOODS_CLOTH, PLAIN);
                tick(&mut s);
                assert_eq!(items(&s), case.drops);
                assert_eq!((case.held)(&mut s, B), None);
            });
        },
    );
}

/// `ToolboxBlockEntity.write`: a toolbox keeps its id, by which its player's slots find it, its
/// name and what each compartment is for, on every carrier.
#[test]
fn a_toolbox_keeps_its_id_name_and_compartments() {
    const TOOLBOX: &str = "create:brown_toolbox[facing=north,waterlogged=false]";
    isolated_assembly(
        "glue::contraptions::carried_tests::a_toolbox_keeps_its_id_name_and_compartments",
        || {
            let (mut s, world) = TestServer::with_extra_states_and_items(
                &[(TOOLBOX, 0)],
                &[],
                kinetics::register_kinetics,
            );
            with_test_world(world, || {
                note_level(s.level().level, 0);
                let kind = kinetics::kind().unwrap();
                let name = ("minecraft:custom_name".into(), Tag::String("Mine".into()));
                let kinds = Tag::List(vec![nbt(&s, &s.stack_of("create:filter", 1))]);
                let own = Compound::from([
                    ("UniqueId".into(), Tag::IntArray(vec![1, 2, 3, 4])),
                    ("Compartments".into(), kinds),
                    ("components".into(), Tag::Compound(Compound::from([name]))),
                ]);
                let o = [1, 0, 0];
                let (from, to) = (add(A, o), add(B, o));
                for cart in [false, true] {
                    s.container(from, TOOLBOX, create_engine::toolbox::SLOTS);
                    s.set_entity_kind(from, kind);
                    s.set_entity_data(from, own.clone());
                    if cart {
                        actors::carry_held(&mut s.level(), KEY, A, &[(o, 0)], &HashSet::new());
                    } else {
                        actors::carry_storage(&mut s.level(), KEY, A, &[(o, 0)]);
                    }
                    s.remove_entity(from);
                    s.place(from, AIR);
                    let at = |o| add(B, o);
                    if cart {
                        let held = actors::held_to_nbt(&s.level(), KEY);
                        actors::expect_cart_held(&mut s.level(), KEY, held.as_ref(), at, |_| true);
                    } else {
                        let saved = actors::storage_to_nbt(&s.level(), KEY);
                        actors::storage_from_nbt(&s.level(), KEY, saved.as_ref());
                    }
                    s.container(to, TOOLBOX, create_engine::toolbox::SLOTS);
                    s.set_entity_kind(to, kind);
                    s.set_entity_data(to, Compound::new());
                    if cart {
                        actors::release_cart_held(&mut s.level(), KEY, at, |_| true);
                    } else {
                        actors::release_storage(&mut s.level(), KEY, at, |_| true);
                    }
                    for (key, value) in &own {
                        assert_eq!(s.entity_data[&to].get(key), Some(value), "cart: {cart}");
                    }
                    s.remove_entity(to);
                    s.place(to, AIR);
                }
            });
        },
    );
}

/// Create's loses its pages there, as it drops without its block entity. One that comes off as it
/// lands has them already (`stage_held`).
#[test]
fn a_clipboard_that_cannot_land_drops_with_its_pages() {
    const CLIPBOARD: &str =
        "create:clipboard[face=wall,facing=north,waterlogged=false,written=true]";
    isolated_assembly(
        "glue::contraptions::carried_tests::a_clipboard_that_cannot_land_drops_with_its_pages",
        || {
            let (mut s, world) = TestServer::with_extra_states_and_items(
                &[(CLIPBOARD, 0)],
                &["create:clipboard"],
                kinetics::register_kinetics,
            );
            with_test_world(world, || {
                note_level(s.level().level, 0);
                crate::glue::decor::register_clipboard(s.stack_of("create:clipboard", 1).item());
                for (written, comes_off) in [(true, false), (true, true), (false, false)] {
                    s.place(A, CLIPBOARD);
                    notice(&s, A, AIR, CLIPBOARD);
                    tick(&mut s);
                    let mine = if written {
                        named(&s, "create:clipboard")
                    } else {
                        s.stack_of("create:clipboard", 1)
                    };
                    if written {
                        assert!(crate::glue::decor::set_placed_clipboard(
                            &mut s.level(),
                            A,
                            mine.clone(),
                            true
                        ));
                    }
                    actors::carry_storage(&mut s.level(), KEY, A, &[([0; 3], 0)]);
                    s.place(A, AIR);
                    notice(&s, A, CLIPBOARD, AIR);
                    tick(&mut s);
                    let saved = actors::storage_to_nbt(&s.level(), KEY);
                    actors::storage_from_nbt(&s.level(), KEY, saved.as_ref());
                    s.dropped_stacks.clear();

                    let to = |o| add(B, o);
                    if comes_off {
                        actors::expect_back(&mut s.level(), KEY, to, |_| true);
                        let there = crate::glue::decor::dropped_clipboard(0, B);
                        assert_eq!(there.as_ref(), Some(&mine));
                        s.place(B, CLIPBOARD);
                        notice(&s, B, AIR, CLIPBOARD);
                        s.place(B, AIR);
                        notice(&s, B, CLIPBOARD, AIR);
                    } else {
                        let state = s.state(CLIPBOARD);
                        s.level().drop_block(B, state);
                    }
                    actors::release_storage(&mut s.level(), KEY, to, |_| false);
                    tick(&mut s);
                    let want = if comes_off { vec![] } else { vec![mine] };
                    assert_eq!(s.dropped_stacks, want, "{written} {comes_off}");
                }
            });
        },
    );
}
