//! Other mods' kinetic parts carried by a mechanical bearing (#814): a copycat shaft whose
//! material is in its block entity, a block acting as Create's shaft (`acts_as`) and a part of
//! its own (`register_part`), each taken, turned, saved, landed and joined to a network again.
//!
//! As Create's `Contraption.capture` and `addBlocksToWorld` with `KineticBlockEntity.wasMoved`:
//! a block entity's own data rides and comes back, its speed, source and network don't.

use super::bearings::{chunk_load, chunk_save, tick_windmills};
use super::{actors, num};
use crate::api::kinetics::{Axis, KineticPart, PartQuery};
use crate::glue::kinetics;
use crate::glue::trains::test_server::{
    AIR, BEARING_UP, MOTOR as MOTOR_EAST, MOTOR_UP, SLIME, TestServer, isolated_assembly,
};
use crate::glue::world::{with_test_world, with_world};
use crate::platform::{BlockEntityTypeKey, Compound, Registrar, Tag};
use create_engine::bearing::Turn;
use std::sync::OnceLock;

const MOTOR: [i32; 3] = [10, 64, 20];
const BEARING: [i32; 3] = [10, 65, 20];
const GLUED: [i32; 3] = [10, 66, 20];
const CHUNK: [i32; 2] = [BEARING[0] >> 4, BEARING[2] >> 4];

const MOTOR_WEST: &str = "create:creative_motor[facing=west]";
const COPYCAT: &str = "copycats:copycat_shaft";
const ALIAS: &str = "createcasing:oak_shaft";
const OWN: &str = "createcasing:oak_encased_shaft";

/// Each block: its state on the structure (axis z), where it stands, the state it lands as
/// after a quarter turn (axis x), where, and the motor that turns it there with the motor's
/// position.
struct Carried {
    block: &'static str,
    taken: &'static str,
    at: [i32; 3],
    landed: &'static str,
    to: [i32; 3],
    motor: (&'static str, [i32; 3]),
}

/// North goes west, south east and west south in the quarter turn (`ARM` east goes north in
/// the bearing tests).
const CARRIED: [Carried; 3] = [
    Carried {
        block: COPYCAT,
        taken: "copycats:copycat_shaft[axis=z]",
        at: [10, 66, 19],
        landed: "copycats:copycat_shaft[axis=x]",
        to: [9, 66, 20],
        motor: (MOTOR_EAST, [8, 66, 20]),
    },
    Carried {
        block: ALIAS,
        taken: "createcasing:oak_shaft[axis=z,waterlogged=false]",
        at: [9, 66, 20],
        landed: "createcasing:oak_shaft[axis=x,waterlogged=false]",
        to: [10, 66, 21],
        motor: (MOTOR_EAST, [9, 66, 21]),
    },
    Carried {
        block: OWN,
        taken: "createcasing:oak_encased_shaft[axis=z]",
        at: [10, 66, 21],
        landed: "createcasing:oak_encased_shaft[axis=x]",
        to: [11, 66, 20],
        motor: (MOTOR_WEST, [12, 66, 20]),
    },
];

static COPYCAT_KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
static ALIAS_KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
static OWN_KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();

/// A shaft along the state's `axis`, as Copycats+ and Create Encased give their parts.
fn shaft(q: &PartQuery<'_>) -> Option<KineticPart> {
    let axis = match q.property("axis")? {
        "x" => Axis::X,
        "y" => Axis::Y,
        "z" => Axis::Z,
        _ => return None,
    };
    Some(KineticPart::shaft(axis))
}

fn register(r: &mut dyn Registrar) {
    kinetics::register_kinetics(r);
    for block in [COPYCAT, ALIAS, OWN] {
        r.block_key(block);
    }
    let copycat = r
        .block_entity_type("copycats:copycat")
        .blocks(&[COPYCAT])
        .build();
    let alias = r
        .block_entity_type("createcasing:encased_create_kinetic")
        .blocks(&[ALIAS])
        .build();
    let own = r
        .block_entity_type("createcasing:encased_kinetic")
        .blocks(&[OWN])
        .build();
    crate::api::kinetics::register_part(r, COPYCAT, &copycat, shaft).unwrap();
    crate::api::kinetics::register_part(r, OWN, &own, shaft).unwrap();
    crate::api::blocks::acts_as(r, ALIAS, &alias, "create:shaft").unwrap();
    let _ = COPYCAT_KIND.set(copycat);
    let _ = ALIAS_KIND.set(alias);
    let _ = OWN_KIND.set(own);
}

fn kind(block: &str) -> BlockEntityTypeKey {
    *match block {
        COPYCAT => &COPYCAT_KIND,
        ALIAS => &ALIAS_KIND,
        _ => &OWN_KIND,
    }
    .get()
    .unwrap()
}

/// What each block entity keeps of its own: the copycat's material, as Copycats+ syncs it, and
/// a setting of the casing's.
fn own_data(block: &str) -> Compound {
    match block {
        COPYCAT => Compound::from([(
            "Material".into(),
            Tag::Compound(Compound::from([(
                "Name".into(),
                Tag::String("minecraft:oak_planks".into()),
            )])),
        )]),
        _ => Compound::from([("Casing".into(), Tag::String("oak".into()))]),
    }
}

/// The keys a network wrote into a block entity's data while it turned elsewhere.
fn network_data() -> Compound {
    Compound::from([
        (kinetics::SPEEDS.into(), Tag::IntArray(vec![16, 0])),
        (kinetics::SAVED_KINETICS.into(), Tag::Int(1)),
        (kinetics::SOURCE_FACE.into(), Tag::Int(2)),
    ])
}

/// A server with the three blocks, their items and a west-facing motor.
fn server() -> (TestServer, create_engine::world::CreateWorld) {
    let mut extra = vec![
        (MOTOR_WEST, 2),
        ("create:shaft[axis=y,waterlogged=false]", 1),
        ("create:shaft[axis=z,waterlogged=false]", 2),
    ];
    for (block, props) in [(COPYCAT, ""), (ALIAS, ",waterlogged=false"), (OWN, "")] {
        for (i, axis) in ["x", "y", "z"].into_iter().enumerate() {
            let text: &'static str = format!("{block}[axis={axis}{props}]").leak();
            extra.push((text, i as u16));
        }
    }
    let (mut s, world) =
        TestServer::with_extra_states_and_items(&extra, &[COPYCAT, ALIAS, OWN], register);
    for block in [COPYCAT, ALIAS, OWN] {
        let state = s.state(&format!(
            "{block}[axis=x{}]",
            if block == ALIAS {
                ",waterlogged=false"
            } else {
                ""
            }
        ));
        let item = s.stack_of(block, 1).item();
        s.block_items.push((state.block(), item));
    }
    (s, world)
}

/// The bearings' tick, then the bearing's own turn in the block-entity walk.
fn tick_bearings(s: &mut TestServer) {
    let mut lv = s.level();
    let now = lv.game_time();
    let flagged = with_world(|w| {
        let block = create_engine::Block::MechanicalBearing;
        let flagged = w.dims[0].assembles_next_tick(block, BEARING);
        if !flagged {
            w.bearing_ticked(0, BEARING, now);
        }
        flagged
    });
    if flagged == Some(true) {
        super::anchor_turn(&mut lv, BEARING);
    }
}

/// Places `name` at `pos` as the game does, then its block entity's data.
fn put(
    s: &mut TestServer,
    pos: [i32; 3],
    name: &str,
    data: Option<(BlockEntityTypeKey, Compound)>,
) {
    if let Some((kind, _)) = &data {
        s.entity_block(name, *kind);
    }
    let state = s.state(name);
    assert!(
        s.level()
            .set_state(pos, state, crate::glue::server::update_all()),
        "{name}"
    );
    if let Some((_, data)) = data {
        s.entity_data.insert(pos, data);
    }
}

/// The motor under the bearing, the slime block above it and the three blocks glued to that,
/// each holding its own data and a network's; then the bearing takes them.
fn assembled(s: &mut TestServer) {
    for c in &CARRIED {
        let mut data = own_data(c.block);
        data.extend(network_data());
        put(s, c.at, c.taken, Some((kind(c.block), data)));
        assert!(
            with_world(|w| w.dims[0].kinetics.part(c.at).is_some()) == Some(true),
            "{} stands as a part",
            c.block
        );
    }
    for (pos, name) in [(GLUED, SLIME), (BEARING, BEARING_UP), (MOTOR, MOTOR_UP)] {
        put(s, pos, name, None);
    }
    with_world(|w| w.tick(0, &mut Vec::new()));
    tick_bearings(s);
    for c in &CARRIED {
        assert!(s.level().is_air(c.at), "{} was taken", c.block);
    }
}

/// The structure's turn.
fn turn() -> Turn {
    with_world(|w| w.dims[0].windmills[&BEARING].turn).unwrap()
}

/// The structure turned to 90° and its motor broken: it lands a quarter turn round.
fn landed(s: &mut TestServer) {
    with_world(|w| w.dims[0].windmills.get_mut(&BEARING).unwrap().turn.angle = 90.0);
    let state = s.state(AIR);
    assert!(
        s.level()
            .set_state(MOTOR, state, crate::glue::server::update_all())
    );
    with_world(|w| w.flush_kinetic_callbacks(0));
    tick_bearings(s);
    tick_windmills(&mut s.level());
    assert!(
        with_world(|w| w.dims[0].windmills.contains_key(&BEARING)) == Some(false),
        "the structure came apart"
    );
}

/// The data of the block entity at `pos`, without the keys the test server adds.
fn data_at(s: &TestServer, pos: [i32; 3]) -> Compound {
    s.entity_data.get(&pos).cloned().unwrap_or_default()
}

fn has_network_keys(data: &Compound) -> Vec<String> {
    data.keys()
        .map(|k| k.to_string_lossy())
        .filter(|k| kinetics::network_key(k))
        .collect()
}

fn run(test: &str, body: fn(&mut TestServer)) {
    isolated_assembly(
        &format!("glue::contraptions::carried_parts_tests::{test}"),
        || {
            let (mut s, world) = server();
            with_test_world(world, || body(&mut s));
        },
    );
}

/// While it turns: the blocks are the structure's, drawn as they were taken with their own data;
/// none stays a part where it stood.
fn check_moving(s: &mut TestServer) {
    let blocks = with_world(|w| w.dims[0].windmills[&BEARING].blocks.clone()).unwrap();
    let shown = actors::shown_entities(&s.level(), BEARING);
    for c in &CARRIED {
        let local = std::array::from_fn(|i| c.at[i] - BEARING[i]);
        let state = num(s.state(c.taken));
        assert!(
            blocks.contains(&(local, state)),
            "{} rides as it was taken: {blocks:?}",
            c.block
        );
        assert_eq!(
            with_world(|w| w.dims[0].kinetics.part(c.at)),
            Some(None),
            "{} is no part where it stood",
            c.block
        );
        let data = shown.get(&local).cloned().unwrap_or_default();
        for (k, v) in own_data(c.block).iter() {
            assert_eq!(data.get(k), Some(v), "{} shows its {k:?}", c.block);
        }
    }
}

/// Landed: each a quarter turn round with its own data, no network's, no item dropped, the
/// cells it left empty, and a part turning only once a motor turns it.
fn check_landed(s: &mut TestServer) {
    assert_eq!(s.dropped_items, [], "nothing dropped");
    for c in &CARRIED {
        assert_eq!(
            s.level().block_state(c.to),
            Some(s.state(c.landed)),
            "{} landed turned",
            c.block
        );
        if !CARRIED.iter().any(|o| o.to == c.at) {
            assert!(s.level().is_air(c.at), "{} left nothing behind", c.block);
        }
        let data = data_at(s, c.to);
        for (k, v) in own_data(c.block).iter() {
            assert_eq!(data.get(k), Some(v), "{} kept its {k:?}", c.block);
        }
        assert_eq!(
            has_network_keys(&data),
            Vec::<String>::new(),
            "{} reads no speed, source or network",
            c.block
        );
        let (part, speed) = with_world(|w| {
            let k = &w.dims[0].kinetics;
            (k.part(c.to), k.speed(c.to))
        })
        .unwrap();
        let part = part.unwrap_or_else(|| panic!("{} is a part again", c.block));
        assert_eq!(part.axis, create_engine::kinetics::Axis::X, "{}", c.block);
        assert!(
            speed.is_none_or(|v| v == 0.0),
            "{} turns before anything turns it: {speed:?}",
            c.block
        );
    }
    // Joined again: a motor beside each turns it.
    for c in &CARRIED {
        let (motor, pos) = c.motor;
        put(s, pos, motor, None);
    }
    for _ in 0..3 {
        with_world(|w| w.tick(0, &mut Vec::new()));
    }
    for c in &CARRIED {
        let speed = with_world(|w| w.dims[0].kinetics.speed(c.to)).flatten();
        assert_eq!(
            speed.map(f32::abs),
            Some(16.0),
            "{} turns with its motor",
            c.block
        );
    }
    assert_eq!(s.dropped_items, [], "nothing dropped");
}

#[test]
fn carried_addon_parts_ride_turn_and_land_with_their_own_data() {
    run(
        "carried_addon_parts_ride_turn_and_land_with_their_own_data",
        |s| {
            assembled(s);
            check_moving(s);
            for _ in 0..4 {
                with_world(|w| w.tick(0, &mut Vec::new()));
                tick_bearings(s);
            }
            assert_eq!(turn().rpm, 16.0, "the structure turns");
            check_moving(s);
            landed(s);
            check_landed(s);
        },
    );
}

#[test]
fn carried_addon_parts_land_the_same_after_their_column_is_saved_and_loaded() {
    run(
        "carried_addon_parts_land_the_same_after_their_column_is_saved_and_loaded",
        |s| {
            assembled(s);
            let [bearing, motor] = [BEARING_UP, MOTOR_UP].map(|n| num(s.state(n)));
            let mut data = Compound::new();
            chunk_save(&s.level(), CHUNK, &mut data);
            with_world(|w| w.column_unloaded(0, CHUNK[0], CHUNK[1]));
            // What the structure carried is only in the save now.
            actors::retain_storage(0, |_| false);
            with_world(|w| w.column_loaded(0, CHUNK[0], CHUNK[1]));
            chunk_load(&mut s.level(), &data);
            with_world(|w| {
                w.block_loaded(0, BEARING, bearing);
                w.block_loaded(0, MOTOR, motor);
                w.tick(0, &mut Vec::new());
            });
            tick_bearings(s);
            check_moving(s);
            landed(s);
            check_landed(s);
        },
    );
}

#[test]
fn a_carried_addon_part_that_cannot_land_drops_its_own_item_once() {
    run(
        "a_carried_addon_part_that_cannot_land_drops_its_own_item_once",
        |s| {
            assembled(s);
            for c in &CARRIED {
                s.refuse.insert(c.to);
            }
            landed(s);
            let mut dropped: Vec<&str> = s.dropped_items.iter().map(|(_, i)| i.as_str()).collect();
            dropped.sort_unstable();
            assert_eq!(dropped, [COPYCAT, OWN, ALIAS], "one item each");
            for c in &CARRIED {
                assert_eq!(
                    with_world(|w| w.dims[0].kinetics.part(c.to)),
                    Some(None),
                    "{} left no part",
                    c.block
                );
                assert!(!s.entity_data.contains_key(&c.to), "{}", c.block);
            }
            assert!(!actors::has_test_held(0, BEARING), "nothing waits to land");
        },
    );
}
