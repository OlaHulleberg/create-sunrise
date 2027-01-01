use super::*;
use crate::api::belt_input::{accepts, export_to_belt_funnel, insert, register_belt_input};
use crate::glue::processing::stacks;
use crate::glue::trains::test_server::{TestServer, game_kinds, isolated_assembly};
use crate::glue::world::{note_level, with_test_world, with_world};
use crate::platform::{Compound, HostTransaction as _, ModEntry, RegistrationContext, Tag};
use create_engine::belt::{Inventory, Item, Part, Segment, Slope};
use std::sync::Mutex;
use std::sync::atomic::AtomicU32;

const COAL: &str = "minecraft:coal";
/// Takes items its own way, as [`DOES`] says.
const TABLE: &str = "mymod:table";
/// Java's defaults: the `ITEMS` capability, and no belt funnels.
const SHELF: &str = "mymod:shelf";
const BELT: &str = "create:belt[casing=false,facing=east,part=start,slope=horizontal]";
const CHEST: &str = "create:item_vault[axis=x,large=false]";
const FUNNEL: &str =
    "create:andesite_funnel[extracting=true,facing=east,powered=false,waterlogged=false]";
const PUSHING: &str =
    "create:andesite_belt_funnel[facing=east,powered=false,shape=pushing,waterlogged=false]";
const PULLING: &str =
    "create:andesite_belt_funnel[facing=west,powered=false,shape=pulling,waterlogged=false]";
const TUNNEL: &str = "create:brass_tunnel[axis=x,shape=cross]";
const WHEELS: &str = "create:crushing_wheel_controller[facing=down,valid=true]";
const SAW: &str = "create:mechanical_saw[axis_along_first=false,facing=up,flipped=false]";
const DEPOT: &str = "create:depot[waterlogged=false]";
const CRAFTER: &str = "create:mechanical_crafter[facing=south,pointing=right]";
const CHUTE: &str = "create:chute[facing=down,shape=normal,waterlogged=false]";
const WHEELS_NORTH: &str = "create:crushing_wheel_controller[facing=north,valid=true]";
const DRAIN: &str = "create:item_drain";
const FAN: &str = "create:encased_fan[facing=up]";
const BLOCKS: [(&str, u16); 16] = [
    (DRAIN, 0),
    (FAN, 0),
    (TABLE, 0),
    (SHELF, 0),
    (BELT, 0),
    (CHEST, 0),
    (FUNNEL, 0),
    (PUSHING, 0),
    (PULLING, 1),
    (TUNNEL, 0),
    (WHEELS, 0),
    (SAW, 0),
    (DEPOT, 0),
    (CRAFTER, 0),
    (CHUTE, 0),
    (WHEELS_NORTH, 1),
];
/// Where the addon's block stands.
const AT: [i32; 3] = [2, 64, 0];
const OVER: [i32; 3] = [2, 65, 0];

/// Each insertion the table was asked for: simulated, toward, and how many.
static ASKED: Mutex<Vec<(bool, Direction, u32)>> = Mutex::new(Vec::new());
/// How many the table takes at once.
static TAKES: AtomicU32 = AtomicU32::new(64);
const PANICS: u32 = 1000;
/// Where the table hands what it is given before anything else.
static HANDS_ON: Mutex<Option<[i32; 3]>> = Mutex::new(None);
/// What the table refuses: 0 nothing, 1 items from every side, 2 a funnel's while occupied, 3 belt
/// funnels.
static REFUSES: AtomicU32 = AtomicU32::new(0);

fn refuses(what: u32) -> bool {
    REFUSES.load(Ordering::Relaxed) == what
}

fn table(
    host: &mut dyn ServerHost,
    at: &BeltInputBlock,
    items: &Transported<'_>,
    side: Direction,
    simulate: bool,
) -> u32 {
    assert_eq!(at.pos, AT);
    assert_eq!(at.state.block().id(&*host), Some(TABLE));
    let count = items.stack.count();
    ASKED.lock().unwrap().push((simulate, side, count));
    let takes = TAKES.load(Ordering::Relaxed);
    let onto = *HANDS_ON.lock().unwrap();
    if let Some(onto) = onto.filter(|_| !simulate) {
        let left = insert(host, at.level, onto, side, items.stack, false);
        assert!(left < Some(count), "{onto:?} took nothing");
    }
    if !simulate {
        let entity = host.block_entity(at.level, at.pos).unwrap();
        let taken = takes.min(count);
        if entity.item_slot(&*host, 0).is_ok() {
            let stack = items::with_count(items.stack, taken);
            host.transaction(|host, tx| entity.set_item_slot(host, tx, 0, stack.clone()))
                .unwrap();
        } else {
            let held = Compound::from([("Held".into(), Tag::Int(taken as i32))]);
            entity.merge_data(host, held).unwrap();
        }
        assert_ne!(takes, PANICS, "the table is full");
    }
    count.saturating_sub(takes)
}

#[derive(Default)]
struct Addon;

#[crate::platform::sunrise_mod]
impl crate::platform::Hooks for Addon {
    fn register(&self, r: &mut dyn crate::platform::Registrar, _: &RegistrationContext) {
        r.block_key(TABLE);
        r.block_key(SHELF);
        game_kinds(r, &[TABLE, SHELF]);
        let input = BeltInput::new()
            .only_insert_when(|_, _, side| side == Direction::East && !refuses(1))
            .considered_occupied_when(|_, _, _| refuses(2))
            .allowing_belt_funnels_when(|_, _| !refuses(3))
            .with_insertion(table);
        register_belt_input(TABLE, input).unwrap();
        register_belt_input(SHELF, BeltInput::new()).unwrap();
    }
}

fn with(test: &str, f: impl FnOnce(&mut TestServer)) {
    isolated_assembly(
        &format!("glue::logistics::belt_inputs::tests::{test}"),
        || {
            let addon = ModEntry::new("mymod", Box::new(Addon));
            let (mut s, world) = TestServer::with_create_and_addon(&BLOCKS, &[COAL], Some(addon));
            with_test_world(world, || {
                note_level(s.level().level, 0);
                stacks::publish_test_items(&s, &[COAL]);
                s.whole_transactions = true;
                f(&mut s);
            });
        },
    );
}

fn asked() -> Vec<(bool, Direction, u32)> {
    std::mem::take(&mut *ASKED.lock().unwrap())
}

fn held(s: &TestServer) -> Option<i32> {
    match s.entity_data.get(&AT)?.get(&"Held".into()) {
        Some(Tag::Int(n)) => Some(*n),
        _ => None,
    }
}

fn block(s: &mut TestServer, pos: [i32; 3], name: &str, slots: usize) {
    s.place(pos, name);
    // The addon's own blocks are nothing to the engine.
    if let Some(state) = crate::glue::states::id(s.state(name)) {
        with_world(|w| w.apply_block_change(0, pos, 0, state, false));
    }
    if slots > 0 {
        s.container(pos, name, slots);
        if name != SHELF {
            s.set_entity_kind(pos, crate::glue::kinetics::kind().unwrap());
        }
    }
}

fn coal(s: &mut TestServer, pos: [i32; 3], slots: usize) -> u32 {
    let lv = s.level();
    let held = (0..slots).filter_map(|i| lv.slot(pos, i));
    held.map(|s| s.count()).sum()
}

/// A running belt of two segments into [`AT`], with `count` coal near its end.
fn belt_into(s: &mut TestServer, count: u8) {
    let mut item = Item::new(COAL, count, 0, false);
    item.position = 1.9;
    belt_at(s, [0, 64, 0], vec![item]);
}

fn belt_at(s: &mut TestServer, start: [i32; 3], items: Vec<Item>) {
    let end = [start[0] + 1, start[1], start[2]];
    block(s, start, BELT, 0);
    block(s, end, BELT, 0);
    let belt = create_engine::world::Belt {
        chain: vec![start, end],
        segment: Segment {
            facing: Dir::East,
            slope: Slope::Horizontal,
            part: Part::Start,
        },
        items: Inventory::fresh(items),
        passengers: Default::default(),
    };
    with_world(|w| {
        w.dims[0].belt_of.insert(start, start);
        w.dims[0].belt_of.insert(end, start);
        w.dims[0].belts.insert(start, belt);
    });
}

fn spin(pos: [i32; 3], speed: f32) {
    let saved = create_engine::kinetics::SavedKineticState {
        speed,
        sequence: None,
        source: None,
        network: None,
        needs_speed_update: false,
        through: None,
    };
    assert_eq!(
        with_world(|w| w.restore_kinetic_state(0, pos, saved)),
        Some(true)
    );
}

fn on_belt() -> u32 {
    let items = with_world(|w| w.dims[0].belts[&[0, 64, 0]].items.to_save().items).unwrap();
    items.iter().map(|i| u32::from(i.count)).sum()
}

fn ticks(s: &mut TestServer, n: usize) {
    for _ in 0..n {
        s.game_time += 1;
        if with_world(|w| w.dims[0].belts.contains_key(&[0, 64, 0])) == Some(true) {
            belt::turn_for_test(&mut s.level(), [0, 64, 0], -64.0);
        } else {
            belt::tick_transport(&mut s.level());
        }
    }
}

#[test]
fn a_belt_puts_its_items_into_a_registered_block() {
    with("a_belt_puts_its_items_into_a_registered_block", |s| {
        s.game_entity(AT, TABLE, TABLE, Compound::new());
        belt_into(s, 9);
        // It takes nothing from this side: the belt waits and doesn't ask it to.
        REFUSES.store(1, Ordering::Relaxed);
        ticks(s, 10);
        assert_eq!((on_belt(), asked()), (9, vec![]));
        // Part of the stack, the rest a tick later.
        REFUSES.store(0, Ordering::Relaxed);
        TAKES.store(5, Ordering::Relaxed);
        ticks(s, 1);
        assert_eq!((on_belt(), held(s)), (4, Some(5)));
        ticks(s, 3);
        assert_eq!((on_belt(), held(s)), (0, Some(4)));
        let toward = Direction::East;
        assert_eq!(asked(), [(false, toward, 9), (false, toward, 4)]);
        assert!(s.dropped_stacks.is_empty());
    });
}

#[test]
fn by_default_items_go_through_the_items_capability() {
    let test = "by_default_items_go_through_the_items_capability";
    with(test, |s| {
        block(s, AT, SHELF, 1);
        belt_into(s, 9);
        ticks(s, 10);
        assert_eq!((on_belt(), coal(s, AT, 1)), (0, 9));
        // Full, it leaves them on the belt.
        s.put_slot(AT, 0, Some(s.stack(COAL, 60)));
        belt_into(s, 9);
        ticks(s, 10);
        assert_eq!((on_belt(), coal(s, AT, 1)), (5, 64));
        assert!(s.dropped_stacks.is_empty());
    });
}

/// `ItemDrainBlockEntity.tick`: `canInsertFromSide` first, then `handleInsertion`.
#[test]
fn an_item_drain_hands_on_only_where_it_may() {
    with("an_item_drain_hands_on_only_where_it_may", |s| {
        s.game_entity(AT, TABLE, TABLE, Compound::new());
        let drain = [1, 64, 0];
        let mut held = create_engine::drain::Drain::default();
        assert_eq!(
            create_engine::drain::insert(&mut held, COAL, 9, Dir::East, &[]),
            9
        );
        with_world(|w| w.dims[0].drains.insert(drain, held));
        let across = |s: &mut TestServer| {
            for _ in 0..20 {
                crate::glue::fluids::tick_drain(&mut s.level(), drain);
            }
            let left = with_world(|w| w.dims[0].drains[&drain].held.as_ref().map(|h| h.count));
            left.flatten()
        };
        REFUSES.store(1, Ordering::Relaxed);
        assert_eq!((across(s), asked()), (Some(9), vec![]));
        REFUSES.store(0, Ordering::Relaxed);
        assert_eq!(
            (across(s), asked()),
            (None, vec![(false, Direction::East, 9)])
        );
        assert!(s.dropped_stacks.is_empty());
    });
}

#[test]
fn a_panic_gives_the_stack_back_once() {
    with("a_panic_gives_the_stack_back_once", |s| {
        s.game_entity(AT, TABLE, TABLE, Compound::new());
        TAKES.store(PANICS, Ordering::Relaxed);
        let item = Item::new(COAL, 9, 0, false);
        let lv = &mut s.level();
        let left = belt::handle_insertion(lv, AT, Dir::East, &item, true, false);
        assert_eq!((left, held(s)), (Some(9), None), "what it wrote is undone");
        assert!(Role::BeltInput.dropped(TABLE));
        // Gone: no block that takes items is there.
        assert!(!belt::direct_input_at(&s.level(), AT));
    });
}

#[test]
fn a_funnel_on_top_pushes_into_a_block_that_carries_belt_funnels() {
    let test = "a_funnel_on_top_pushes_into_a_block_that_carries_belt_funnels";
    with(test, |s| {
        let behind = [1, 65, 0];
        s.game_entity(AT, TABLE, TABLE, Compound::new());
        block(s, behind, CHEST, 1);
        s.put_slot(behind, 0, Some(s.stack(COAL, 40)));
        // What allows no belt funnels leaves it a funnel.
        REFUSES.store(3, Ordering::Relaxed);
        block(s, OVER, FUNNEL, 0);
        funnel::tick_funnel_shapes(&mut s.level());
        let on = |s: &mut TestServer| funnel::funnel_at(&s.level(), OVER).unwrap().belt;
        assert_eq!(on(s), None);
        REFUSES.store(0, Ordering::Relaxed);
        with_world(|w| w.dims[0].funnel_shapes.push(OVER));
        funnel::tick_funnel_shapes(&mut s.level());
        assert_eq!(on(s), Some(create_engine::funnel::BeltShape::Pushing));

        block(s, OVER, PUSHING, 0);
        for refuse in [1, 2] {
            REFUSES.store(refuse, Ordering::Relaxed);
            ticks(s, 12);
            assert_eq!((coal(s, behind, 1), asked()), (40, vec![]), "{refuse}");
        }
        REFUSES.store(0, Ordering::Relaxed);
        TAKES.store(0, Ordering::Relaxed);
        ticks(s, 2);
        assert_eq!((coal(s, behind, 1), held(s)), (40, None));
        assert!(asked().iter().all(|(simulate, ..)| *simulate));
        // An andesite funnel moves one at a time, and rests after it.
        TAKES.store(64, Ordering::Relaxed);
        ticks(s, 2);
        assert_eq!((coal(s, behind, 1), held(s)), (39, Some(1)));
        let given = asked().into_iter().filter(|(simulate, ..)| !simulate);
        assert_eq!(given.collect::<Vec<_>>(), [(false, Direction::East, 1)]);
    });
}

#[test]
fn an_addon_machine_hands_its_items_on() {
    with("an_addon_machine_hands_its_items_on", |s| {
        s.game_entity(AT, TABLE, TABLE, Compound::new());
        TAKES.store(5, Ordering::Relaxed);
        let level = s.level().level;
        let nine = s.stack(COAL, 9);
        assert_eq!(accepts(s, level, AT, Direction::East), Some(true));
        assert_eq!(accepts(s, level, AT, Direction::North), Some(false));
        assert_eq!(accepts(s, level, OVER, Direction::East), None);
        let east = Direction::East;
        assert_eq!(insert(s, level, AT, east, &nine, true), Some(4));
        assert_eq!(held(s), None);
        assert_eq!(insert(s, level, AT, east, &nine, false), Some(4));
        assert_eq!(held(s), Some(5));
        assert_eq!(insert(s, level, OVER, east, &nine, false), None);

        // Up to a pulling belt funnel on top, into the inventory behind it.
        let behind = [3, 65, 0];
        assert_eq!(
            export_to_belt_funnel(s, level, AT, None, &nine, false),
            None
        );
        block(s, behind, CHEST, 1);
        block(s, OVER, PULLING, 0);
        ticks(s, 1);
        let (east, west) = (Some(Direction::East), Some(Direction::West));
        assert_eq!(
            export_to_belt_funnel(s, level, AT, east, &nine, false),
            None
        );
        for (side, simulate, there) in [(west, true, 0), (west, false, 9), (None, false, 18)] {
            let left = export_to_belt_funnel(s, level, AT, side, &nine, simulate);
            assert_eq!((left, coal(s, behind, 1)), (Some(0), there), "{side:?}");
        }
        let undone = s.transaction(|host, _| {
            let left = export_to_belt_funnel(host, level, AT, None, &nine, false);
            Err::<(), _>(left)
        });
        assert!(undone.is_err());
        assert_eq!(coal(s, behind, 1), 18, "an abort takes back what went up");
    });
}

/// What the engine holds itself goes back with the rest, in one transaction inside another too.
#[test]
fn an_insert_in_a_transaction_that_aborts_is_undone() {
    with("an_insert_in_a_transaction_that_aborts_is_undone", |s| {
        const START: [i32; 3] = [0, 64, 0];
        const TUNNELED: [i32; 3] = [0, 64, 4];
        let [drain, crusher, saw, depot] = [6, 8, 10, 12].map(|x| [x, 64, 0]);
        with_world(|w| w.dims[0].drains.insert(drain, Default::default()));
        block(s, crusher, WHEELS, 0);
        block(s, saw, SAW, 0);
        block(s, depot, DEPOT, create_engine::depot::SLOTS);
        belt_into(s, 9);
        with_world(|w| {
            w.dims[0].belts.get_mut(&START).unwrap().items = Inventory::fresh(vec![]);
            w.dims[0].depots.insert(depot, None);
        });
        belt_at(s, TUNNELED, vec![]);
        let tunnel = [0, 65, 4];
        block(s, tunnel, TUNNEL, 1);
        spin(START, -64.0);
        spin(TUNNELED, -64.0);
        let level = s.level().level;
        let nine = s.stack(COAL, 9);
        // What is there as the engine has it.
        let held = |pos: [i32; 3]| {
            with_world(|w| {
                let d = &w.dims[0];
                match pos {
                    START => d.belts[&pos]
                        .items
                        .to_save()
                        .items
                        .iter()
                        .map(|i| i.count)
                        .sum(),
                    TUNNELED => d.brass[&tunnel].stack.as_ref().map_or(0, |s| s.1),
                    p if p == drain => d.drains[&p].held.as_ref().map_or(0, |h| h.count),
                    p if p == crusher => d.crushers[&p].0.slots.iter().map(|s| s.1).sum(),
                    p if p == saw => d.saws.get(&p).map_or(0, |s| s.slots.len() as u8),
                    p => u8::from(d.depots[&p].is_some()),
                }
            })
            .unwrap()
        };
        let to = Direction::East;
        for (at, pos, left, some) in [
            // On a segment of a belt whose controller is another.
            ([1, 64, 0], START, 0, 9),
            (TUNNELED, TUNNELED, 0, 9),
            (drain, drain, 0, 9),
            (crusher, crusher, 0, 9),
            (saw, saw, 8, 1),
            (depot, depot, 0, 1),
        ] {
            for (inner, outer) in [(true, false), (false, true), (true, true)] {
                let _ = s.transaction(|host, _| {
                    let _ = host.transaction(|host, _| {
                        let answer = insert(host, level, at, to, &nine, false);
                        assert_eq!((answer, held(pos)), (Some(left), some), "{pos:?}");
                        if inner { Ok(()) } else { Err(()) }
                    });
                    assert_eq!(held(pos), if inner { some } else { 0 }, "{pos:?}");
                    if outer { Ok(()) } else { Err(()) }
                });
                let kept = if inner && outer { some } else { 0 };
                assert_eq!(held(pos), kept, "{pos:?} {inner} {outer}");
                // And as the game's slots have it.
                if let Some(slots) = [(tunnel, TUNNELED), (depot, depot)]
                    .iter()
                    .find(|s| s.1 == pos)
                {
                    let there = if kept > 0 { 9 } else { 0 };
                    assert_eq!(coal(s, slots.0, 1), there, "{pos:?} {inner} {outer}");
                }
            }
        }
    });
}

/// A belt while its turn runs (its stacks out of the world), and two inserts one in the other.
#[test]
fn inserts_on_a_belt_in_its_turn_are_undone_one_by_one() {
    with("inserts_on_a_belt_in_its_turn_are_undone_one_by_one", |s| {
        const START: [i32; 3] = [0, 64, 0];
        let to = Direction::East;
        for turning in [false, true] {
            belt_at(s, START, vec![]);
            spin(START, -64.0);
            if turning {
                let mut rides = Item::new(COAL, 1, 0, false);
                rides.position = 0.1;
                let live = Inventory::fresh(vec![rides]);
                with_world(|w| w.set_belt_turn(0, Some((START, live))));
            }
            let level = s.level().level;
            let (nine, two) = (s.stack(COAL, 9), s.stack(COAL, 2));
            let undone = s.transaction(|host, _| {
                assert_eq!(insert(host, level, [1, 64, 0], to, &nine, false), Some(0));
                let inner = host.transaction(|host, _| {
                    let answer = insert(host, level, START, to, &two, false);
                    assert_eq!((answer, on_belt()), (Some(0), 11));
                    Err::<(), ()>(())
                });
                assert!(inner.is_err());
                assert_eq!(on_belt(), 9);
                Err::<(), ()>(())
            });
            assert!(undone.is_err());
            assert_eq!(on_belt(), 0);
            with_world(|w| w.set_belt_turn(0, None));
        }
    });
}

/// An insertion callback that hands all on and then panics: the stack stays where it was.
#[test]
fn what_a_panicking_callback_handed_on_is_undone() {
    with("what_a_panicking_callback_handed_on_is_undone", |s| {
        s.game_entity(AT, TABLE, TABLE, Compound::new());
        let (drain, saw) = ([6, 64, 0], [10, 64, 0]);
        belt_at(s, [0, 64, 0], vec![]);
        spin([0, 64, 0], -64.0);
        with_world(|w| w.dims[0].drains.insert(drain, Default::default()));
        block(s, saw, SAW, 0);
        TAKES.store(PANICS, Ordering::Relaxed);
        let item = Item::new(COAL, 9, 0, false);
        let input = at(&s.level(), AT).unwrap();
        for onto in [[0, 64, 0], drain, saw] {
            *HANDS_ON.lock().unwrap() = Some(onto);
            assert_eq!(input.insert(&mut s.level(), Dir::East, &item, false), 9);
            let there = with_world(|w| {
                let d = &w.dims[0];
                (d.drains[&drain].held.is_some(), d.saws.contains_key(&saw))
            });
            assert_eq!((on_belt(), there), (0, Some((false, false))), "{onto:?}");
        }
    });
}

#[test]
fn a_block_acting_as_creates_takes_no_belt_input_of_its_own() {
    let test = "a_block_acting_as_creates_takes_no_belt_input_of_its_own";
    let path = format!("glue::logistics::belt_inputs::tests::{test}");
    isolated_assembly(&path, || {
        TestServer::with_extra_states(&[], &[], |r| {
            use crate::api::belt_input::RegisterBeltInputError;
            use crate::api::blocks::{ActsAsError, acts_as};
            crate::glue::kinetics::register_kinetics(r);
            let [shaft, table] = ["mymod:shaft", "mymod:other_table"];
            for id in [shaft, table] {
                r.block_key(id);
            }
            let [shaft_kind, table_kind] =
                [shaft, table].map(|id| r.block_entity_type(id).blocks(&[id]).build());
            assert_eq!(acts_as(r, shaft, &shaft_kind, "create:shaft"), Ok(()));
            assert_eq!(
                register_belt_input(shaft, BeltInput::new()),
                Err(RegisterBeltInputError::ActsAsCreate {
                    block: shaft.into()
                })
            );
            assert_eq!(register_belt_input(table, BeltInput::new()), Ok(()));
            assert_eq!(
                acts_as(r, table, &table_kind, "create:shaft"),
                Err(ActsAsError::AlreadyRegistered {
                    block: table.into()
                })
            );
        });
    });
}

/// `MechanicalCrafterBlockEntity.tryInsert`: with an inventory or a side that is taken, what is
/// there is handed the result (`handleInsertion`), on a side it refuses too; else it is thrown out.
#[test]
fn a_crafter_hands_its_result_to_what_refuses_the_side_as_create_s_does() {
    let test = "a_crafter_hands_its_result_to_what_refuses_the_side_as_create_s_does";
    with(test, |s| {
        use crate::glue::processing::crafter::crafter_turn;
        use create_engine::crafter::{Phase, Stack};
        let crafter = [1, 64, 0];
        block(s, crafter, CRAFTER, 1);
        // What is left of 5 coal in the grid after a try.
        let hand = |s: &mut TestServer| {
            with_world(|w| {
                let d = &mut w.dims[0];
                let c = d.crafters.entry(crafter).or_default();
                c.phase = Phase::Inserting;
                c.grid = vec![((0, 0), Stack::plain(COAL, 5))];
                // Its next tick is a lazy one, which tries again.
                c.lazy = create_engine::block_entity::SmartBlockEntity::new(0);
                d.crafting.push(crafter);
            });
            crafter_turn(&mut s.level(), crafter);
            let grid = with_world(|w| w.dims[0].crafters[&crafter].grid.clone()).unwrap();
            let left: u32 = grid.iter().map(|(_, s)| u32::from(s.count)).sum();
            let thrown = std::mem::take(&mut s.dropped_stacks).len();
            (left, thrown)
        };
        REFUSES.store(1, Ordering::Relaxed);
        TAKES.store(2, Ordering::Relaxed);
        // Refused, with an inventory: the callback still has the word.
        s.container(AT, TABLE, 1);
        assert_eq!(hand(s), (3, 0));
        assert_eq!(asked(), [(false, Direction::East, 5)]);
        assert_eq!(coal(s, AT, 1), 2);
        // With none: thrown out, and nothing is asked.
        s.game_entity(AT, TABLE, TABLE, Compound::new());
        assert_eq!((hand(s), asked()), ((0, 1), vec![]));

        // A belt that stands still or comes toward it: the result waits.
        block(s, AT, BELT, 1);
        belt_at(s, AT, vec![]);
        for (speed, left) in [(0.0, 5), (64.0, 5), (-64.0, 0)] {
            spin(AT, speed);
            assert_eq!(hand(s), (left, 0), "{speed}");
        }
        let belt = crate::glue::states::id(s.state(BELT)).unwrap();
        with_world(|w| w.apply_block_change(0, AT, belt, 0, false));

        // Create's own that only refuse belts take it through their handlers.
        block(s, OVER, CHUTE, 1);
        block(s, AT, CHUTE, 1);
        assert!(!belt::direct_input_accepts(&s.level(), AT, Dir::East));
        // (An ejector asks no side either: `handleInsertion(stack, UP, simulate)`.)
        let five = Item::new(COAL, 5, 0, false);
        let lands = |s: &mut TestServer| {
            belt::handle_insertion(&mut s.level(), AT, Dir::Up, &five, false, true)
        };
        assert_eq!(lands(s), Some(0));
        assert_eq!((hand(s), coal(s, AT, 1)), ((0, 0), 5));
        assert_eq!(lands(s), Some(5));
        // `setItem`: from the top on its way down, from the bottom while a fan blows it up.
        let start = || with_world(|w| w.dims[0].chutes.get(&AT).copied()).unwrap();
        assert_eq!(start(), Some(1.0));
        let below = [AT[0], AT[1] - 1, AT[2]];
        block(s, below, FAN, 1);
        spin(below, 64.0);
        block(s, AT, CHUTE, 1);
        assert_eq!((hand(s), coal(s, AT, 1), start()), ((0, 0), 5, Some(0.0)));
        block(s, AT, WHEELS_NORTH, 1);
        assert!(!belt::direct_input_accepts(&s.level(), AT, Dir::East));
        assert_eq!((lands(s), hand(s)), (Some(0), (0, 0)));
        let slots = with_world(|w| w.dims[0].crushers[&AT].0.slots.clone()).unwrap();
        assert_eq!(slots, [(COAL.to_owned(), 5)]);
        // Full: it waits.
        assert_eq!(hand(s), (5, 0));
    });
}

/// What a save writes of a drain and a brass tunnel while a transaction is open, and after.
#[test]
fn a_save_in_an_open_transaction_writes_what_was_committed() {
    with(
        "a_save_in_an_open_transaction_writes_what_was_committed",
        |s| {
            const TUNNELED: [i32; 3] = [0, 64, 4];
            let (drain, tunnel) = ([6, 64, 0], [0, 65, 4]);
            with_world(|w| w.dims[0].drains.insert(drain, Default::default()));
            belt_at(s, TUNNELED, vec![]);
            block(s, tunnel, TUNNEL, 1);
            spin(TUNNELED, -64.0);
            let level = s.level().level;
            let nine = s.stack(COAL, 9);
            let live = |p| with_world(|w| w.dims[0].drains[&p].held.clone()).unwrap();
            let saved = || {
                let l = live(drain);
                with_world(|w| {
                    (
                        w.committed_drained(0, drain, l.as_ref()).map(|h| h.count),
                        format!("{:?}", w.column_brass(0, 0, 0)),
                    )
                })
                .unwrap()
            };
            let before = saved();
            for keep in [false, true] {
                let _ = s.transaction(|host, _| {
                    assert_eq!(
                        insert(host, level, drain, Direction::East, &nine, false),
                        Some(0)
                    );
                    assert_eq!(
                        insert(host, level, TUNNELED, Direction::East, &nine, false),
                        Some(0)
                    );
                    assert_eq!(live(drain).map(|h| h.count), Some(9));
                    assert_eq!(saved(), before, "open");
                    if keep { Ok(()) } else { Err(()) }
                });
                assert_eq!(saved().0, keep.then_some(9));
                assert_eq!(saved() != before, keep);
            }
        },
    );
}

#[test]
fn a_drain_broken_in_an_aborted_transaction_spills_only_what_it_held_before() {
    with(
        "a_drain_broken_in_an_aborted_transaction_spills_only_what_it_held_before",
        |s| {
            let drain = [6, 64, 0];
            block(s, drain, DRAIN, 0);
            with_world(|w| w.dims[0].drains.insert(drain, Default::default()));
            let level = s.level().level;
            let nine = s.stack(COAL, 9);
            let id = with_world(|w| w.block_at(0, drain)).unwrap();
            assert_eq!(id, Some(create_engine::Block::ItemDrain));
            let st = crate::glue::states::id(s.state(DRAIN)).unwrap();
            let _ = s.transaction(|host, _| {
                assert_eq!(
                    insert(host, level, drain, Direction::East, &nine, false),
                    Some(0)
                );
                with_world(|w| w.apply_block_change(0, drain, st, 0, false));
                Err::<(), ()>(())
            });
            let d = with_world(|w| std::mem::take(&mut w.dims[0].drain_drops)).unwrap();
            assert_eq!(d, vec![], "the caller still has them");
        },
    );
}
