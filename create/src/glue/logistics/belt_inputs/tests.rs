use super::*;
use crate::api::belt_input::{accepts, export_to_belt_funnel, register_belt_input};
use crate::glue::processing::stacks;
use crate::glue::trains::test_server::{TestServer, game_kinds, isolated_assembly};
use crate::glue::world::{note_level, with_test_world, with_world};
use crate::platform::{Compound, ModEntry, RegistrationContext, Tag};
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
const BLOCKS: [(&str, u16); 7] = [
    (TABLE, 0),
    (SHELF, 0),
    (BELT, 0),
    (CHEST, 0),
    (FUNNEL, 0),
    (PUSHING, 0),
    (PULLING, 1),
];
/// Where the addon's block stands.
const AT: [i32; 3] = [2, 64, 0];
const OVER: [i32; 3] = [2, 65, 0];

/// Each insertion the table was asked for: simulated, toward, and how many.
static ASKED: Mutex<Vec<(bool, Direction, u32)>> = Mutex::new(Vec::new());
/// How many the table takes at once.
static TAKES: AtomicU32 = AtomicU32::new(64);
const PANICS: u32 = 1000;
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
    if !simulate {
        let entity = host.block_entity(at.level, at.pos).unwrap();
        let held = Compound::from([("Held".into(), Tag::Int(takes.min(count) as i32))]);
        entity.merge_data(host, held).unwrap();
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
    let (start, end) = ([0, 64, 0], [1, 64, 0]);
    block(s, start, BELT, 0);
    let mut item = Item::new(COAL, count, 0, false);
    item.position = 1.9;
    let belt = create_engine::world::Belt {
        chain: vec![start, end],
        segment: Segment {
            facing: Dir::East,
            slope: Slope::Horizontal,
            part: Part::Start,
        },
        items: Inventory::fresh(vec![item]),
        passengers: Default::default(),
    };
    with_world(|w| {
        w.dims[0].belt_of.insert(start, start);
        w.dims[0].belt_of.insert(end, start);
        w.dims[0].belts.insert(start, belt);
    });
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
        use crate::api::belt_input::insert;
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
