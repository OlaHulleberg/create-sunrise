//! Columns on disk from different moments around a structure's assembly or landing (#1309).

use super::removed_tests::gantry;
use super::{actors, kept, log};
use crate::glue::persist::{self, column_key, test_disk};
use crate::glue::server::update_all;
use crate::glue::trains::test_server::{
    AIR, BEARING_UP, BlockUse, MOTOR_UP, SLIME, STONE, TestServer, isolated_assembly,
};
use crate::glue::world::{note_level, with_test_world, with_world};
use crate::platform::prelude::BlockStatesHost as _;
use crate::platform::{
    BlockEntityTypeKey, BlockPos, BlockState, Compound, Holder, Hooks, LevelDimension, ModEntry,
    Registrar, RegistrationContext, Tag, dispatch_block_changed, dispatch_chunk_load,
};
use create_engine::glue::Glue;
use create_engine::kinetics::Dir;
use create_engine::parts::Settings;
use create_engine::world::{BearingKind, Structure, Windmill};
use std::collections::BTreeMap;
use std::sync::OnceLock;

const WINDMILL: &str = "create:windmill_bearing[facing=up]";
const CLOCK: &str = "create:clockwork_bearing[facing=up]";
const SIGN: &str = "minecraft:oak_sign";
static SIGN_KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
pub(super) static OWN_KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
/// An addon's hinge ([`crate::api::contraptions::hinge`]).
const HINGE: &str = "mymod:hinge";
static HINGE_KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();

pub(super) struct Kinds;

#[crate::platform::__subscriptions]
impl Hooks for Kinds {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        r.block_key(SIGN);
        let _ = SIGN_KIND.set(r.block_entity_type_key("minecraft:sign"));
        let _ = OWN_KIND.set(r.block_entity_type_key(crate::glue::kinetics::TYPE));
        r.block_key(HINGE);
        let hinge = r.block_entity_type(HINGE).blocks(&[HINGE]).build();
        crate::api::contraptions::hinge::register(r, HINGE, &hinge).unwrap();
        let _ = HINGE_KIND.set(hinge);
    }
}

pub(super) type Columns = [[i32; 2]; 2];
/// The bearing's column and the one its structure reaches into.
const COLUMNS: Columns = [[0, 0], [0, 1]];
/// Where a gantry started and where it lands.
const GANTRY: Columns = [[0, 0], [1, 0]];
const MOTOR: [i32; 3] = [4, 63, 15];
const BEARING: [i32; 3] = [4, 64, 15];
const HUB: [i32; 3] = [4, 65, 15];
const OUT: [i32; 3] = [4, 65, 16];
const SIGN_AT: [i32; 3] = [4, 65, 17];
const TICKED: &[&str] = &["minecraft:overworld"];

fn run(test: &str, body: fn(&mut TestServer)) {
    isolated_assembly(&format!("glue::contraptions::log_tests::{test}"), || {
        let addon = ModEntry::new("mymod", Box::new(Kinds));
        let (mut s, world) = TestServer::with_create_and_addon(
            &[(SIGN, 0), (WINDMILL, 0), (CLOCK, 0), (HINGE, 0)],
            &[],
            Some(addon),
        );
        with_test_world(world, || {
            note_level(s.level().level, 0);
            s.saves_apart = true;
            for name in [BEARING_UP, MOTOR_UP] {
                s.entity_block(name, *OWN_KIND.get().unwrap());
            }
            log::world_opened(&s);
            for chunk in [[0, 0], [0, 1], [1, 0]] {
                dispatch_chunk_load(&mut s, "minecraft:overworld", chunk, false);
            }
            with_world(|w| w.dims[0].glue.push(glue()));
            persist::mark_unsaved(0, COLUMNS[1]);
            persist::publish(&mut s.level());
            set(&mut s, HUB, SLIME);
            set(&mut s, OUT, SLIME);
            s.with_entity(SIGN_AT, SIGN, *SIGN_KIND.get().unwrap(), text());
            set(&mut s, BEARING, BEARING_UP);
            body(&mut s);
        });
    });
}

/// Between the slime and the sign, all in the second column.
fn glue() -> Glue {
    Glue::span(OUT, SIGN_AT)
}

fn text() -> Compound {
    Compound::from([("front_text".into(), Tag::String("torn".into()))])
}

fn set(s: &mut TestServer, pos: [i32; 3], name: &str) {
    let state = s.state(name);
    assert!(s.level().set_state(pos, state, update_all()), "{name}");
    came(s, pos);
}

/// The game tells of the block entity at `pos`, if one is there, as it joins the level.
pub(super) fn came(s: &mut TestServer, pos: [i32; 3]) {
    let lv = s.level();
    if let Some(entity) = lv.host.block_entity(lv.level, pos) {
        crate::glue::kinetics::entity_came(&mut *lv.host, entity);
        super::hinge::entity_came(&mut *lv.host, entity);
    }
}

fn tick(s: &mut TestServer) {
    s.server_tick(true, TICKED);
}

/// A column on disk: its blocks, their block entities' data and the mod's own.
#[derive(Clone)]
pub(super) struct Column {
    blocks: BTreeMap<[i32; 3], BlockState>,
    data: BTreeMap<[i32; 3], Compound>,
    own: Compound,
}

/// The game writes column `chunk` now.
pub(super) fn write(s: &mut TestServer, chunk: [i32; 2]) -> Column {
    let inside = |p: &[i32; 3]| [p[0] >> 4, p[2] >> 4] == chunk;
    let all = s.blocks.iter().filter(|(p, _)| inside(p));
    let blocks: BTreeMap<_, _> = all.map(|(p, state)| (*p, *state)).collect();
    let mut data = BTreeMap::new();
    for p in blocks.keys() {
        let lv = s.level();
        let entity = lv.host.block_entity(lv.level, *p);
        if let Some(d) = entity.and_then(|e| crate::glue::entity_data::saved(&lv, *p, e)) {
            data.insert(*p, d);
        }
    }
    let now = s.level().game_time();
    log::world_save_start(now);
    let live = persist::read(&mut s.level(), chunk);
    let own = test_disk::written(s, chunk, &live);
    Column { blocks, data, own }
}

/// The game dies, and the world is opened again with each column as it was on disk.
pub(super) fn dies(s: &mut TestServer, columns: Columns, disk: &[&Column; 2]) {
    with_world(|w| w.dims[0] = Default::default());
    actors::retain_storage(0, |_| false);
    kept::forget();
    log::forget();
    super::hinge::forget();
    persist::clear();
    crate::glue::entity_data::clear();
    crate::glue::forget_columns();
    s.dropped_items.clear();
    s.destroyed.clear();
    for p in s.blocks.keys().copied().collect::<Vec<_>>() {
        s.remove_entity(p);
    }
    s.blocks.clear();
    log::world_opened(s);
    let key = column_key().unwrap();
    for (chunk, column) in columns.into_iter().zip(disk) {
        s.blocks.extend(column.blocks.iter().map(|(p, b)| (*p, *b)));
        let own = column.own.clone();
        key.set(s, Holder::Chunk(chunk), own).unwrap();
        for (p, data) in &column.data {
            let name = s.block_state_string(column.blocks[p]).unwrap();
            let kind = match name.as_str() {
                SIGN => &SIGN_KIND,
                HINGE => &HINGE_KIND,
                _ => &OWN_KIND,
            };
            s.set_entity_kind(*p, *kind.get().unwrap());
            s.set_entity_data(*p, data.clone());
            let lv = s.level();
            if let Some(block) = lv.create_block(*p) {
                crate::glue::entity_data::read_fields(lv.level, *p, block, data);
            }
        }
    }
    for (chunk, column) in columns.into_iter().zip(disk) {
        dispatch_chunk_load(s, "minecraft:overworld", chunk, false);
        for p in column.data.keys() {
            came(s, *p);
        }
    }
}

/// The file and the world's time as they are on disk.
pub(super) type Left = (i64, Option<Vec<u8>>);

pub(super) fn left(s: &TestServer) -> Left {
    (s.game_time, std::fs::read(file(s)).ok())
}

pub(super) fn put_back(s: &mut TestServer, (time, bytes): &Left) {
    s.game_time = *time;
    let _ = std::fs::remove_file(file(s));
    if let Some(bytes) = bytes {
        std::fs::write(file(s), bytes).unwrap();
    }
}

/// What stands, and what moves or waits to land.
#[derive(Debug, Default, PartialEq)]
struct Count {
    slime: usize,
    signs: usize,
    stone: usize,
    glue: usize,
}

fn count(s: &TestServer) -> [Count; 2] {
    let states = [SLIME, SIGN, STONE].map(|n| s.state(n));
    let [slime, signs, stone] = states.map(|n| s.blocks.values().filter(|b| **b == n).count());
    let (glue, moving) = with_world(|w| {
        let d = &w.dims[0];
        let mut moving: Vec<_> = d.windmills.values().cloned().collect();
        for r in &d.removed_anchors {
            if let Structure::Bearing(_, w) = &r.structure {
                moving.push(w.clone());
            }
        }
        let gantries = d.gantries.iter().flat_map(|g| g.blocks.clone());
        let cabins = d.cabins.iter().map(|c| c.carried.glue.len());
        let glue = moving.iter().map(|w| w.extras.glue.len());
        let glue = glue.chain(cabins).sum();
        let blocks: Vec<u32> = moving
            .into_iter()
            .flat_map(|w| w.blocks)
            .chain(gantries)
            .chain(d.cabins.iter().flat_map(|c| c.blocks.clone()))
            .map(|b| b.1)
            .collect();
        (d.glue.len(), (blocks, glue))
    })
    .unwrap();
    let stand = Count {
        slime,
        signs,
        stone,
        glue,
    };
    let ids = states.map(super::num);
    let [slime, signs, stone] = ids.map(|n| moving.0.iter().filter(|b| **b == n).count());
    let glue = moving.1;
    let moves = Count {
        slime,
        signs,
        stone,
        glue,
    };
    [stand, moves]
}

const ALL: Count = Count {
    slime: 2,
    signs: 1,
    stone: 0,
    glue: 1,
};

fn assemble(s: &mut TestServer) {
    set(s, MOTOR, MOTOR_UP);
    for _ in 0..3 {
        tick(s);
    }
    assert_eq!(count(s), [Count::default(), ALL], "it moves");
}

fn land(s: &mut TestServer) {
    if s.blocks.get(&MOTOR) == Some(&s.state(MOTOR_UP)) {
        set(s, MOTOR, AIR);
    }
    for _ in 0..3 {
        tick(s);
    }
    assert_eq!(count(s), [ALL, Count::default()], "it stands");
}

const PLAYER: u128 = 7;

/// On the windmill bearing.
fn click(s: &mut TestServer) {
    let uses: &[BlockUse] = &[|h, _, c| super::bearings::use_windmill(h, c)];
    let hit = (BEARING, Dir::East, [5.0, 64.05, 15.05]);
    let result = s.click(PLAYER, None, hit, uses);
    assert_eq!(result, crate::platform::InteractionResult::Success);
}

/// The sign's text, wherever it stands.
fn texts(s: &TestServer) -> usize {
    let sign = s.state(SIGN);
    let all = s.blocks.iter().filter(|(_, b)| **b == sign);
    let torn = text();
    let front = |d: &Compound| d.get(&"front_text".into()) == torn.get(&"front_text".into());
    all.filter(|(p, _)| s.entity_data.get(*p).is_some_and(front))
        .count()
}

/// The columns before a change and after it on disk in every mix: the world opens whole, and so
/// it is once what moves there has landed.
fn every_mix(
    s: &mut TestServer,
    columns: Columns,
    change: impl Fn(&mut TestServer),
    lands: fn(&mut TestServer),
) {
    let before = columns.map(|c| write(s, c));
    let all = total(s);
    change(s);
    let after = columns.map(|c| write(s, c));
    let killed = left(s);
    for (a, b) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
        let of = [&before, &after];
        put_back(s, &killed);
        dies(s, columns, &[&of[a][0], &of[b][1]]);
        for what in ["opened", "landed"] {
            tick(s);
            assert_eq!(total(s), all, "{what}, {a} and {b}: {:?}", count(s));
            assert!(s.dropped_items.is_empty(), "{:?}", s.dropped_items);
            assert_eq!(s.destroyed, []);
            lands(s);
        }
        assert_eq!(texts(s), 1, "{a} and {b}");
    }
}

fn total(s: &TestServer) -> Count {
    let [a, b] = count(s);
    Count {
        slime: a.slime + b.slime,
        signs: a.signs + b.signs,
        stone: a.stone + b.stone,
        glue: a.glue + b.glue,
    }
}

#[test]
fn a_landing_torn_between_two_columns_loses_and_doubles_nothing() {
    run(
        "a_landing_torn_between_two_columns_loses_and_doubles_nothing",
        |s| {
            assemble(s);
            every_mix(s, COLUMNS, land, land);
        },
    );
}

#[test]
fn an_assembly_torn_between_two_columns_loses_and_doubles_nothing() {
    run(
        "an_assembly_torn_between_two_columns_loses_and_doubles_nothing",
        |s| every_mix(s, COLUMNS, assemble, land),
    );
}

/// A bearing on the structure holds two stones up, glued together, one in each column.
fn cabin_stands(s: &mut TestServer) {
    let stones = [[5, 66, 15], [5, 66, 16]];
    set(s, [5, 65, 15], BEARING_UP);
    for at in stones {
        set(s, at, STONE);
    }
    with_world(|w| w.dims[0].glue.push(Glue::span(stones[0], stones[1])));
    persist::mark_unsaved(0, COLUMNS[1]);
    persist::publish(&mut s.level());
}

fn cabins() -> usize {
    with_world(|w| w.dims[0].cabins.len()).unwrap()
}

fn cabin_assembles(s: &mut TestServer) {
    set(s, MOTOR, MOTOR_UP);
    for _ in 0..3 {
        tick(s);
    }
    assert_eq!((count(s)[0].stone, cabins()), (0, 1));
}

fn cabin_lands(s: &mut TestServer) {
    if s.blocks.get(&MOTOR) == Some(&s.state(MOTOR_UP)) {
        set(s, MOTOR, AIR);
    }
    for _ in 0..3 {
        tick(s);
    }
    assert_eq!((count(s)[0].stone, cabins()), (2, 0));
}

#[test]
fn a_cabin_s_assembly_torn_between_two_columns_loses_and_doubles_nothing() {
    run(
        "a_cabin_s_assembly_torn_between_two_columns_loses_and_doubles_nothing",
        |s| {
            cabin_stands(s);
            every_mix(s, COLUMNS, cabin_assembles, cabin_lands);
        },
    );
}

#[test]
fn a_cabin_s_landing_torn_between_two_columns_loses_and_doubles_nothing() {
    run(
        "a_cabin_s_landing_torn_between_two_columns_loses_and_doubles_nothing",
        |s| {
            cabin_stands(s);
            cabin_assembles(s);
            every_mix(s, COLUMNS, cabin_lands, cabin_lands);
        },
    );
}

fn hinge_stands(s: &mut TestServer) {
    s.entity_block(HINGE, *HINGE_KIND.get().unwrap());
    set(s, BEARING, HINGE);
}

/// As an addon calls it, not in Create's part of the tick: the columns may be written next.
fn hinge_assembles(s: &mut TestServer) {
    let level = s.level().level;
    let up = crate::platform::Direction::Up;
    let done = crate::api::contraptions::hinge::assemble(s, level, BEARING, up);
    assert_eq!(done, Ok(()));
    assert_eq!(count(s), [Count::default(), ALL], "it moves");
}

fn hinge_lands(s: &mut TestServer) {
    let level = s.level().level;
    crate::api::contraptions::hinge::disassemble(s, level, BEARING);
    assert_eq!(count(s), [ALL, Count::default()], "it stands");
}

#[test]
fn an_addon_hinge_s_assembly_torn_between_two_columns_loses_and_doubles_nothing() {
    run(
        "an_addon_hinge_s_assembly_torn_between_two_columns_loses_and_doubles_nothing",
        |s| {
            hinge_stands(s);
            every_mix(s, COLUMNS, hinge_assembles, hinge_lands);
        },
    );
}

#[test]
fn an_addon_hinge_s_landing_torn_between_two_columns_loses_and_doubles_nothing() {
    run(
        "an_addon_hinge_s_landing_torn_between_two_columns_loses_and_doubles_nothing",
        |s| {
            hinge_stands(s);
            hinge_assembles(s);
            every_mix(s, COLUMNS, hinge_lands, hinge_lands);
        },
    );
}

/// Its block gone by a command before Create was told of its column: what it held lands once.
#[test]
fn an_addon_hinge_gone_before_it_was_read_lands_what_it_held() {
    run(
        "an_addon_hinge_gone_before_it_was_read_lands_what_it_held",
        |s| {
            hinge_stands(s);
            hinge_assembles(s);
            let level = s.level().level;
            let turned = crate::api::contraptions::hinge::turn_to(s, level, BEARING, 90.0, 10.0);
            assert_eq!(turned, Ok(()));
            s.game_time += 60;
            tick(s);
            let lv = s.level();
            let entity = lv.host.block_entity(lv.level, BEARING).unwrap();
            let saved = crate::glue::entity_data::saved(&lv, BEARING, entity).unwrap();
            with_world(|w| w.column_unloaded(0, 0, 0));
            super::hinge::chunk_unload(0, [0, 0]);
            s.set_entity_data(BEARING, saved);
            let lv = s.level();
            let state = lv.block_state(BEARING);
            super::hinge::arrived(&*lv.host, 0, BEARING, state, Some(entity));
            let level = s.level().level;
            assert_eq!(
                crate::api::contraptions::hinge::state(s, level, BEARING),
                None,
                "not known yet"
            );
            let air = s.state(AIR);
            s.player_sets(BEARING, air);
            assert_eq!(total(s).slime, 0, "it waits unread");
            s.game_time += 60;
            tick(s);
            tick(s);
            assert_eq!(count(s), [ALL, Count::default()]);
            assert_ne!(s.blocks.get(&OUT), Some(&s.state(SLIME)), "a quarter on");
        },
    );
}

/// Its motor turns the other way since: the bearing on disk still turns with the one on disk, or
/// the two would break.
#[test]
fn a_bearing_from_the_log_turns_as_its_motor_on_disk_does() {
    run(
        "a_bearing_from_the_log_turns_as_its_motor_on_disk_does",
        |s| {
            assemble(s);
            let reversed = |s: &mut TestServer| {
                land(s);
                set(s, MOTOR, MOTOR_UP);
                let state = super::num(s.state(MOTOR_UP));
                let settings = Settings {
                    motor_rpm: -16.0,
                    ..Settings::default()
                };
                with_world(|w| w.set_settings(0, MOTOR, state, settings));
                for _ in 0..3 {
                    tick(s);
                }
                assert_eq!(count(s), [Count::default(), ALL], "it moves again");
            };
            every_mix(s, COLUMNS, reversed, land);
        },
    );
}

/// At rest on disk, assembled in the log: it turns, as one just assembled does.
#[test]
fn a_windmill_from_the_log_turns() {
    run("a_windmill_from_the_log_turns", |s| {
        s.join(PLAYER);
        s.entity_block(WINDMILL, *OWN_KIND.get().unwrap());
        s.tag_block("create:windmill_sails", SLIME);
        set(s, BEARING, WINDMILL);
        for y in 66..72 {
            set(s, [HUB[0], y, HUB[2]], SLIME);
        }
        let assemble = |s: &mut TestServer| {
            click(s);
            for _ in 0..3 {
                tick(s);
            }
            assert_eq!(count(s)[0], Count::default(), "it moves");
        };
        every_mix(s, COLUMNS, assemble, |s| {
            tick(s);
            if count(s)[0] == Count::default() {
                let speed = with_world(|w| w.dims[0].kinetics.speed(BEARING));
                assert!(speed.flatten().is_some_and(|v| v != 0.0), "{speed:?}");
                click(s);
            }
            assert_eq!(count(s)[1], Count::default(), "it stands");
        });
    });
}

/// Its bearing gone, the structure waits in the bearing's column until it lands.
#[test]
fn a_removed_anchor_s_landing_torn_between_two_columns_loses_and_doubles_nothing() {
    run(
        "a_removed_anchor_s_landing_torn_between_two_columns_loses_and_doubles_nothing",
        |s| {
            assemble(s);
            let [was, air] = [BEARING_UP, AIR].map(|n| s.state(n));
            set(s, BEARING, AIR);
            let [x, y, z] = BEARING;
            let at = BlockPos::new(x, y, z);
            let told = &s.level_view();
            dispatch_block_changed(told, LevelDimension::Overworld, at, was, air, update_all());
            every_mix(s, COLUMNS, tick, tick);
        },
    );
}

#[test]
fn a_gantry_s_landing_torn_between_two_columns_loses_and_doubles_nothing() {
    run(
        "a_gantry_s_landing_torn_between_two_columns_loses_and_doubles_nothing",
        |s| {
            // The second column of the others isn't written here.
            for p in [OUT, SIGN_AT, HUB] {
                set(s, p, AIR);
            }
            with_world(|w| w.dims[0].glue.clear());
            s.with_entity([1, 64, 1], SIGN, *SIGN_KIND.get().unwrap(), text());
            let start = [15, 64, 4];
            gantry(s, start, 2.0);
            persist::mark_unsaved(0, [0, 0]);
            persist::publish(&mut s.level());
            every_mix(s, GANTRY, tick, tick);
            assert_eq!(s.blocks[&[17, 65, 4]], s.state(STONE));
        },
    );
}

/// The file goes once the columns are on disk, and nothing is changed from it then.
#[test]
fn a_save_of_both_columns_lets_go_of_the_file() {
    run("a_save_of_both_columns_lets_go_of_the_file", |s| {
        let file = file(s);
        assemble(s);
        assert!(!file.exists(), "no column is written yet");
        write(s, COLUMNS[0]);
        assert!(file.exists());
        log::world_saved(true);
        assert!(file.exists(), "one column is as it was before");
        write(s, COLUMNS[1]);
        log::world_saved(true);
        assert!(!file.exists());
        for c in COLUMNS {
            write(s, c);
        }
        assert!(!file.exists(), "nothing changed since");
    });
}

/// #1325: the game may write the columns before the tick that follows a click ends.
#[test]
fn what_a_click_lands_is_whole_in_the_saved_data_at_once() {
    run(
        "what_a_click_lands_is_whole_in_the_saved_data_at_once",
        |s| {
            s.join(PLAYER);
            s.entity_block(WINDMILL, *OWN_KIND.get().unwrap());
            // The mechanical bearing's structure is the windmill's from here on.
            assemble(s);
            let moved = with_world(|w| w.dims[0].windmills.remove(&BEARING)).flatten();
            let moved = Windmill {
                kind: BearingKind::Windmill,
                sails: 8,
                ..moved.unwrap()
            };
            set(s, MOTOR, AIR);
            set(s, BEARING, WINDMILL);
            let id = super::num(s.state(WINDMILL));
            with_world(|w| w.windmill_assembled(0, BEARING, id, moved));
            tick(s);
            let [moves, lands] = ["Bearing", "create_glue"].map(|k| k.into());
            let columns = COLUMNS.map(|c| write(s, c));
            assert!(columns[0].data[&BEARING].contains_key(&moves));
            assert!(!columns[1].own.contains_key(&lands));

            click(s);
            assert_eq!(count(s), [ALL, Count::default()], "it landed");
            let columns = COLUMNS.map(|c| write(s, c));
            assert!(!columns[0].data[&BEARING].contains_key(&moves));
            assert!(columns[1].own.contains_key(&lands));
        },
    );
}

/// Landed in the log, turning by its motor on disk, or the other way round: it runs, and lands
/// once the motor is gone.
#[test]
fn a_bearing_or_clock_from_the_log_sets_off_and_lands() {
    run("a_bearing_or_clock_from_the_log_sets_off_and_lands", |s| {
        s.entity_block(CLOCK, *OWN_KIND.get().unwrap());
        let runs = |s: &mut TestServer, motor: &str| {
            let has = s.blocks.get(&MOTOR).copied().unwrap_or(s.state(AIR));
            if has != s.state(motor) {
                set(s, MOTOR, motor);
            }
            (0..70).for_each(|_| tick(s));
            with_world(|w| w.dims[0].lifts.clocks.len() + w.dims[0].windmills.len()) == Some(1)
        };
        for name in [CLOCK, BEARING_UP] {
            set(s, BEARING, AIR);
            set(s, BEARING, name);
            assert!(!runs(s, AIR));
            let rests = COLUMNS.map(|c| write(s, c));
            assert!(runs(s, MOTOR_UP));
            let moves = COLUMNS.map(|c| write(s, c));
            let moved = left(s);
            assert!(!runs(s, AIR));
            let landed = COLUMNS.map(|c| write(s, c));
            let lands = left(s);
            for (killed, a, b) in [
                (&moved, &rests, &moves),
                (&moved, &moves, &rests),
                (&lands, &moves, &landed),
                (&lands, &landed, &moves),
            ] {
                put_back(s, killed);
                dies(s, COLUMNS, &[&a[0], &b[1]]);
                let turns = s.blocks.get(&MOTOR) == Some(&s.state(MOTOR_UP));
                let motor = if turns { MOTOR_UP } else { AIR };
                assert_eq!(runs(s, motor), turns, "{name}");
                assert!(!runs(s, AIR), "{name} lands");
                assert_eq!(total(s), ALL, "{name}");
            }
        }
    });
}

/// Its motor goes on, and so it did in the log: no speed changed that would set it off again.
#[test]
fn a_bearing_a_click_landed_stays_as_its_motor_runs() {
    run("a_bearing_a_click_landed_stays_as_its_motor_runs", |s| {
        s.join(PLAYER);
        assemble(s);
        let moves = COLUMNS.map(|c| write(s, c));
        let uses: &[BlockUse] = &[|h, _, c| super::bearings::use_bearing(h, c)];
        let hit = (BEARING, Dir::East, [5.0, 64.05, 15.05]);
        s.click(PLAYER, None, hit, uses);
        (0..3).for_each(|_| tick(s));
        assert_eq!(count(s), [ALL, Count::default()], "it stands");
        let landed = COLUMNS.map(|c| write(s, c));
        let killed = left(s);
        for (a, b) in [(&moves, &landed), (&landed, &moves), (&landed, &landed)] {
            put_back(s, &killed);
            dies(s, COLUMNS, &[&a[0], &b[1]]);
            (0..70).for_each(|_| tick(s));
            assert_eq!(count(s), [ALL, Count::default()]);
        }
    });
}

fn file(s: &TestServer) -> std::path::PathBuf {
    let world = s.world.as_ref().unwrap().path();
    world.join("sunrise-mod-data/create/structures.nbt")
}

/// The world was played without this file since: nothing of it is brought back, and its columns
/// are read all the same.
#[test]
fn a_file_of_another_time_is_left_out() {
    run("a_file_of_another_time_is_left_out", |s| {
        let before = COLUMNS.map(|c| write(s, c));
        assemble(s);
        let after = write(s, COLUMNS[0]);
        assert!(file(s).exists());
        s.game_time += 20;
        dies(s, COLUMNS, &[&after, &before[1]]);
        assert!(!file(s).exists());
        tick(s);
        let [stands, moves] = count(s);
        assert_eq!((stands.slime, moves), (1, ALL), "torn, as on disk");
        set(s, MOTOR, AIR);
        (0..70).for_each(|_| tick(s));
        assert_eq!(count(s)[1], Count::default(), "the bearing works");
    });
}

/// Neither column has the landing, which knocked blocks off: they are as they were, blocks and all.
#[test]
fn a_change_that_reached_no_column_is_left_out() {
    run("a_change_that_reached_no_column_is_left_out", |s| {
        assemble(s);
        let moving = COLUMNS.map(|c| write(s, c));
        log::world_saved(true);
        for p in [HUB, OUT] {
            set(s, p, STONE);
        }
        set(s, MOTOR, AIR);
        (0..3).for_each(|_| tick(s));
        write(s, COLUMNS[0]);
        assert!(file(s).exists());
        dies(s, COLUMNS, &[&moving[0], &moving[1]]);
        tick(s);
        assert_eq!(count(s), [Count::default(), ALL]);
        assert!(!file(s).exists(), "or a later change would look like it");
        // Landed again, the first column alone on disk: the next has it from the new log.
        land(s);
        let again = write(s, COLUMNS[0]);
        dies(s, COLUMNS, &[&again, &moving[1]]);
        tick(s);
        assert_eq!(count(s), [ALL, Count::default()]);
    });
}

#[test]
fn a_damaged_file_is_put_aside_and_the_log_goes_on() {
    run("a_damaged_file_is_put_aside_and_the_log_goes_on", |s| {
        assemble(s);
        let disk = COLUMNS.map(|c| write(s, c));
        std::fs::write(file(s), b"damaged").unwrap();
        dies(s, COLUMNS, &[&disk[0], &disk[1]]);
        let aside = file(s).with_extension("nbt.damaged");
        assert_eq!(std::fs::read(aside).unwrap(), b"damaged");
        assert!(!file(s).exists());
        tick(s);
        every_mix(s, COLUMNS, land, land);
    });
}

/// The columns name changes from a time the clock hasn't reached again.
#[test]
fn a_clock_set_back_makes_no_change_older_than_those_on_disk() {
    run(
        "a_clock_set_back_makes_no_change_older_than_those_on_disk",
        |s| {
            assemble(s);
            let mut disk = COLUMNS.map(|c| write(s, c));
            log::world_saved(true);
            let ahead = kept::new_id() + (1 << 50);
            for column in &mut disk {
                column.own.insert("changed".into(), Tag::Long(ahead));
            }
            dies(s, COLUMNS, &[&disk[0], &disk[1]]);
            tick(s);
            assert!(kept::new_id() > ahead);
            every_mix(s, COLUMNS, land, land);
        },
    );
}
