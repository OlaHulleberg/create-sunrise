//! A deployer on a moving structure prints from the schematic in its filter slot, for what each
//! block costs (`DeployerMovementBehaviour.activateAsSchematicPrinter`).

use super::actors;
use super::cart_log;
use super::log;
use super::log_tests::{Columns, Kinds, OWN_KIND, came, dies, left, put_back, write};
use crate::glue::schematics::riding::{piece, uploaded};
use crate::glue::server::update_all;
use crate::glue::trains::test_server::{
    BARREL, MOTOR_UP, PISTON_EAST, POLE_EAST, STONE, TestServer, isolated_assembly,
};
use crate::glue::world::{note_level, with_test_world, with_world};
use crate::glue::{packages, persist};
use crate::platform::{Compound, ItemStack, ModEntry, Tag, dispatch_chunk_load};
use create_engine::actors::Actor;
use create_engine::glue::Glue;
use create_engine::kinetics::Dir;
use create_engine::schematic::{BlockInfo, PaletteState, Structure};

const DEPLOYER: &str = "create:deployer[facing=down,axis_along_first=false]";
const SCHEMATIC: &str = "create:schematic";
const CASING: &str = "create:andesite_casing";
const SNOW: &str = "minecraft:snow[layers=1]";
const DOOR: [&str; 2] = [
    "create:andesite_door[facing=east,half=lower,hinge=left,open=false,powered=false,visible=true]",
    "create:andesite_door[facing=east,half=upper,hinge=left,open=false,powered=false,visible=true]",
];
/// All stands over the border of two columns.
const COLUMNS: Columns = [[0, 0], [1, 0]];
const PISTON: [i32; 3] = [14, 64, 0];
const MOTOR_AT: [i32; 3] = [14, 63, 0];
const PLATFORM: [i32; 3] = [15, 64, 0];
const STORE: [i32; 3] = [15, 65, 0];
const HAND: [i32; 3] = [15, 63, 0];
/// The row the deployer comes along.
const ROW: [[i32; 3]; 2] = [[15, 61, 0], [16, 61, 0]];

/// A platform with a barrel of `stones` pushed one block on, its deployer over `ROW`, for which the
/// schematic has stone. What stands in the row, and what the barrel had left as it was put back (the
/// fake game's new barrel has no slots, so that drops).
fn pushed(s: &mut TestServer, stones: u32, before: fn(&mut TestServer)) -> ([bool; 2], u32) {
    starts(s, stones, before);
    ticks(s, 60);
    let barrel = s.state(BARREL);
    let at = [16, 65, 0];
    assert_eq!(s.blocks.get(&at), Some(&barrel), "it is a block further on");
    let left = s.dropped_stacks.iter().map(|i| i.count()).sum();
    (printed(s), left)
}

fn printed(s: &TestServer) -> [bool; 2] {
    let stone = s.state(STONE);
    ROW.map(|p| s.blocks.get(&p) == Some(&stone))
}

fn ticks(s: &mut TestServer, n: usize) {
    for _ in 0..n {
        s.server_tick(true, &["minecraft:overworld"]);
    }
}

fn starts(s: &mut TestServer, stones: u32, before: fn(&mut TestServer)) {
    s.container(STORE, BARREL, 27);
    let stack = (stones > 0).then(|| packages::body::new_stack(s, STONE, stones).unwrap());
    s.put_slot(STORE, 0, stack);
    set(s, PLATFORM, CASING);
    set(s, HAND, DEPLOYER);
    crate::glue::load_entities(&mut s.level());
    let filter = Tag::Compound(schematic(s).to_nbt(s).unwrap());
    let fields = Compound::from([("Filter".into(), filter)]);
    let block = create_engine::Block::Deployer;
    crate::glue::entity_data::note_loaded(s.level().level, HAND, block, fields);
    crate::glue::load_entities(&mut s.level());
    before(s);
    with_world(|w| w.dims[0].glue.push(Glue::span(HAND, STORE)));
    set(s, [13, 64, 0], POLE_EAST);
    set(s, MOTOR_AT, MOTOR_UP);
    with_world(|w| w.read_motor_setting(0, MOTOR_AT, -16));
    set(s, PISTON, PISTON_EAST);
}

/// The one that has stone in `ROW`.
fn schematic(s: &mut TestServer) -> ItemStack {
    let row = [[0, 0, 0], [1, 0, 0]].map(|pos| BlockInfo {
        pos,
        state: 0,
        nbt: None,
    });
    let written = Structure {
        data_version: None,
        size: [2, 1, 1],
        palette: vec![PaletteState::new(STONE.to_owned(), Default::default()).unwrap()],
        blocks: row.to_vec(),
        entities: Vec::new(),
    };
    uploaded(s, &written, ROW[0])
}

fn set(s: &mut TestServer, pos: [i32; 3], name: &str) {
    let state = s.state(name);
    assert!(s.level().set_state(pos, state, update_all()), "{name}");
    came(s, pos);
}

fn run(test: &str, body: fn(&mut TestServer)) {
    let test = format!("glue::contraptions::printing_tests::{test}");
    isolated_assembly(&test, || {
        let addon = ModEntry::new("mymod", Box::new(Kinds));
        let mut states = vec![(DEPLOYER, 0), (BARREL, 0), (CASING, 0), (SNOW, 0)];
        states.extend(DOOR.map(|d| (d, 0)));
        let items = [SCHEMATIC, STONE, "minecraft:snow", "create:andesite_door"];
        let (mut s, world) = TestServer::with_create_and_addon(&states, &items, Some(addon));
        for name in [STONE, SNOW, DOOR[0]] {
            let item = crate::glue::states::split(name).0;
            let item = packages::body::item_key(&s, item).unwrap();
            s.block_items.push((s.state(name).block(), item));
        }
        with_test_world(world, || {
            note_level(s.level().level, 0);
            s.saves_apart = true;
            for name in [PISTON_EAST, MOTOR_UP] {
                s.entity_block(name, *OWN_KIND.get().unwrap());
            }
            log::world_opened(&s);
            for chunk in COLUMNS {
                dispatch_chunk_load(&mut s, "minecraft:overworld", chunk, false);
            }
            persist::publish(&mut s.level());
            body(&mut s);
        });
    });
}

#[test]
fn a_riding_deployer_prints_its_schematic_for_what_it_costs() {
    run(
        "a_riding_deployer_prints_its_schematic_for_what_it_costs",
        |s| assert_eq!(pushed(s, 9, |_| ()), ([true, true], 7)),
    );
}

#[test]
fn a_riding_deployer_prints_nothing_from_nothing() {
    run("a_riding_deployer_prints_nothing_from_nothing", |s| {
        assert_eq!(pushed(s, 0, |_| ()), ([false, false], 0));
    });
}

/// What stands in the row after a deployer with nothing but a creative crate that supplies `item`.
fn beside_a_crate(s: &mut TestServer, item: Option<&str>) -> [bool; 2] {
    starts(s, 0, |_| ());
    ticks(s, 2);
    let mut supply = actors::Stored::from(vec![item.map(|i| s.stack_of(i, 1))]);
    supply.source = actors::RidesAs::Crate;
    let put = actors::with_carried_storage(0, PISTON, |all| all.push(([0, 2, 0], supply)));
    assert!(put.is_some());
    ticks(s, 60);
    printed(s)
}

#[test]
fn a_riding_deployer_prints_for_nothing_beside_a_creative_crate() {
    run(
        "a_riding_deployer_prints_for_nothing_beside_a_creative_crate",
        |s| assert_eq!(beside_a_crate(s, None), [true, true]),
    );
}

/// `hasUniversalCreativeCrate`.
#[test]
fn a_creative_crate_that_names_an_item_pays_for_that_alone() {
    run(
        "a_creative_crate_that_names_an_item_pays_for_that_alone",
        |s| {
            let snow = Some("minecraft:snow");
            assert_eq!(beside_a_crate(s, snow), [false, false]);
        },
    );
}

#[test]
fn a_riding_deployer_prints_over_no_block_and_keeps_what_a_refused_one_costs() {
    run(
        "a_riding_deployer_prints_over_no_block_and_keeps_what_a_refused_one_costs",
        |s| {
            let before = |s: &mut TestServer| {
                set(s, ROW[0], CASING);
                s.refuse.insert(ROW[1]);
            };
            assert_eq!(pushed(s, 9, before), ([false, false], 9));
            assert_eq!(s.blocks.get(&ROW[0]), Some(&s.state(CASING)));
        },
    );
}

#[test]
fn a_riding_deployer_prints_nothing_where_a_mod_refuses_the_block() {
    run(
        "a_riding_deployer_prints_nothing_where_a_mod_refuses_the_block",
        |s| {
            let before = |s: &mut TestServer| {
                s.protected.insert(ROW[0]);
            };
            assert_eq!(pushed(s, 9, before), ([false, true], 8));
            let stone = s.state(STONE);
            assert_eq!(s.asked_to_place, ROW.map(|p| (p, stone)));
        },
    );
}

/// The stone in the row, in the storage on the way and in what dropped as that landed.
fn stones(s: &mut TestServer) -> u32 {
    let row = printed(s).into_iter().filter(|p| *p).count() as u32;
    let rides = actors::reached_stacks(s, 0, PISTON);
    let all = rides.iter().chain(&s.dropped_stacks);
    row + all.map(|i| i.count()).sum::<u32>()
}

/// The column the deployer's structure is saved with and the one it prints in on disk from before
/// a print or after it, in every mix.
#[test]
fn a_print_torn_from_its_price_loses_and_doubles_nothing() {
    run(
        "a_print_torn_from_its_price_loses_and_doubles_nothing",
        |s| {
            starts(s, 9, |_| ());
            let until = |s: &mut TestServer, row| {
                (0..60)
                    .find(|_| {
                        ticks(s, 1);
                        printed(s) == row
                    })
                    .expect("it prints");
            };
            until(s, [true, false]);
            let before = COLUMNS.map(|c| write(s, c));
            until(s, [true, true]);
            let after = COLUMNS.map(|c| write(s, c));
            let killed = left(s);
            for (a, b) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                let of = [&before, &after];
                put_back(s, &killed);
                super::bearings::forget();
                super::lifts::forget();
                s.dropped_stacks.clear();
                dies(s, COLUMNS, &[&of[a][0], &of[b][1]]);
                for n in [1, 60] {
                    ticks(s, n);
                    assert_eq!(stones(s), 9, "{a} and {b}, after {n}");
                }
            }
        },
    );
}

/// On a cart the price goes to the game's file for entities, so the log is told of it.
#[test]
fn what_a_deployer_on_a_cart_prints_is_told_to_the_log() {
    run("what_a_deployer_on_a_cart_prints_is_told_to_the_log", |s| {
        let key = [i32::MIN + 2, 0, 1];
        assert!(crate::glue::trains::is_cart_key(key));
        let stone = packages::body::new_stack(s, STONE, 5).unwrap();
        let storage = vec![([0, 1, 0], vec![Some(stone)].into())];
        actors::set_carried_storage(0, key, storage);
        let kind = create_engine::actors::Kind::Deployer;
        let deployer = Actor::new([0; 3], kind, Dir::Down, 0);
        let schematic = schematic(s);
        let level = &mut s.level();
        actors::print(level, key, &deployer, &schematic, ROW[0]);
        assert_eq!(cart_log::take_moved(0), [(key, [].into())]);
        assert_eq!(printed(s), [true, false]);
        assert_eq!(actors::reached_stacks(s, 0, key)[0].count(), 4);
    });
}

/// Create pays again and again for snow that is there, and a door's upper half takes any block's
/// place.
#[test]
fn a_riding_deployer_prints_neither_what_is_there_nor_into_a_block() {
    run(
        "a_riding_deployer_prints_neither_what_is_there_nor_into_a_block",
        |s| {
            let [foot, top] = [[15, 61, 0], [15, 62, 0]];
            let written = |palette: &[&str]| Structure {
                data_version: None,
                size: [1, palette.len() as i32, 1],
                palette: palette
                    .iter()
                    .map(|name| {
                        let (name, state) = crate::glue::states::split(name);
                        let state = state.iter().map(|(k, v)| (k.to_string(), v.to_string()));
                        PaletteState::new(name.to_owned(), state.collect()).unwrap()
                    })
                    .collect(),
                blocks: (0..palette.len())
                    .map(|i| BlockInfo {
                        pos: [0, i as i32, 0],
                        state: i as _,
                        nbt: None,
                    })
                    .collect(),
                entities: Vec::new(),
            };
            let snow = uploaded(s, &written(&[SNOW]), foot);
            assert!(piece(&s.level(), &snow, foot).is_some());
            set(s, foot, SNOW);
            assert!(piece(&s.level(), &snow, foot).is_none(), "it is there");
            let door = uploaded(s, &written(&DOOR), foot);
            assert!(piece(&s.level(), &door, foot).is_some(), "over the snow");
            set(s, top, CASING);
            assert!(piece(&s.level(), &door, foot).is_none(), "no place for it");
        },
    );
}
