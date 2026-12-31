//! `create::api::contraptions::hinge` with an addon's blocks in a test game: registration,
//! assembly and its refusals, turns and what clients are told of them, actor stalls, saving and
//! loading, landing, and a hinge that is a kinetic part too.

use super::colliders::{self, Colliders};
use super::hinge::{self as glue_hinge, HINGE_CONTRAPTION, SYNCED_KEYS};
use super::{Contraptions, actors, bearings, draw};
use crate::api::contraptions::hinge::{
    self, AssembleError, AssemblyRefused, HingeState, RegisterError, TurnError,
};
use crate::api::kinetics::{Axis as PartAxis, KineticPart, RegisterPartError};
use crate::glue::entity_data;
use crate::glue::subsystem::Subsystem as _;
use crate::glue::trains::test_server::{AIR, SLIME, STONE, TestServer, isolated_assembly};
use crate::glue::world::{with_test_world, with_world};
use crate::platform::prelude::PlayersHost as _;
use crate::platform::{
    BlockEntityTypeKey, BlockUpdateFlags, Compound, Direction, ModEntry, RegistrationContext, Tag,
};
use create_engine::contraption;
use create_engine::kinetics::{Axis, Dir};
use create_engine::world::{BearingKind, Windmill};
use std::cell::Cell;

const HINGE: &str = "hgtest:hinge";
const HINGE_UP: &str = "hgtest:hinge[facing=up]";
const HINGE_EAST: &str = "hgtest:hinge[facing=east]";
/// A second hinge block of the same block entity type.
const TWIN: &str = "hgtest:twin";
/// A block of the same block entity type that is no hinge.
const PLAIN: &str = "hgtest:plain";
/// An addon storage block (`register_simple_storage`).
const BIN: &str = "hgtest:bin";
const OBSIDIAN: &str = "minecraft:obsidian";
const DRILL_EAST: &str = "create:mechanical_drill[facing=east]";
const DIAMOND: &str = "minecraft:diamond";

thread_local! {
    static KIND: Cell<Option<BlockEntityTypeKey>> = const { Cell::new(None) };
    /// 0: a hinge alone; 1: the kinetic part registered first; 2: the hinge first; 3: with a
    /// setting.
    static KINETIC: Cell<u8> = const { Cell::new(0) };
}

fn kind() -> BlockEntityTypeKey {
    KIND.get()
        .expect("the addon declared its block entity type")
}

/// A shaft about y generating 16 rpm.
fn spin(_: &crate::api::kinetics::PartQuery<'_>) -> Option<KineticPart> {
    Some(KineticPart::shaft(PartAxis::Y).generating(16.0, 8.0))
}

/// The block entity at `pos` comes with its column.
fn load(s: &mut TestServer, pos: [i32; 3]) -> bool {
    entity_data::coming("minecraft:overworld", [pos[0] >> 4, pos[2] >> 4]);
    let hinge = glue_hinge::restore_loaded(&mut s.level(), pos);
    entity_data::clear();
    hinge
}

struct TestAddon;

#[crate::platform::__subscriptions]
impl crate::platform::Hooks for TestAddon {
    fn register(&self, r: &mut dyn crate::platform::Registrar, _: &RegistrationContext) {
        for id in [HINGE, TWIN, PLAIN, BIN, OBSIDIAN] {
            r.block_key(id);
        }
        let kind = r
            .block_entity_type("hgtest:hinge")
            .blocks(&[HINGE, TWIN, PLAIN])
            .build();
        KIND.set(Some(kind));
        let part = |r: &mut dyn crate::platform::Registrar| {
            crate::api::kinetics::register_part(r, HINGE, &kind, spin).unwrap();
        };
        match KINETIC.get() {
            1 => {
                part(r);
                hinge::register(r, HINGE, &kind).unwrap();
            }
            2 => {
                hinge::register(r, HINGE, &kind).unwrap();
                part(r);
            }
            3 => {
                use crate::api::settings::{ScrollValueSpec, register_scroll_value};
                hinge::register(r, HINGE, &kind).unwrap();
                let max = ScrollValueSpec::new("Max", 0, 180, 90, 1).with_data_key("MaxAngle");
                register_scroll_value(r, HINGE, &kind, max).unwrap();
            }
            _ => hinge::register(r, HINGE, &kind).unwrap(),
        }
        hinge::register(r, TWIN, &kind).unwrap();
        crate::api::contraptions::register_simple_storage(r, BIN).unwrap();
    }
}

fn run(test: &str, kinetic: u8, f: impl FnOnce(&mut TestServer)) {
    isolated_assembly(&format!("glue::contraptions::hinge_tests::{test}"), || {
        KINETIC.set(kinetic);
        let states = [
            (HINGE_UP, 0),
            (HINGE_EAST, 1),
            (TWIN, 0),
            (PLAIN, 0),
            (BIN, 0),
            (OBSIDIAN, 0),
            (DRILL_EAST, 0),
        ];
        let (mut s, world) = TestServer::with_create_and_addon(
            &states,
            &[DIAMOND],
            Some(ModEntry::new("hgtest", Box::new(TestAddon))),
        );
        with_test_world(world, || {
            crate::glue::world::note_level(s.level().level, 0);
            f(&mut s);
        });
    });
}

fn place_hinge(s: &mut TestServer, pos: [i32; 3], state: &str, data: Compound) {
    s.with_entity(pos, state, kind(), data);
}

/// The game's tick as far as structures go: Create's level tick, the walk and the solve.
fn tick(s: &mut TestServer) {
    s.game_time += 1;
    s.held_notices = Some(Vec::new());
    Contraptions.level_tick(&mut s.level());
    crate::glue::logistics::Logistics.level_tick(&mut s.level());
    crate::glue::kinetics::Solve.level_tick(&mut s.level());
    s.release_notices();
}

fn assemble(s: &mut TestServer, pos: [i32; 3], facing: Direction) -> Result<(), AssembleError> {
    let level = s.level().level;
    hinge::assemble(s, level, pos, facing)
}

fn turn(s: &mut TestServer, pos: [i32; 3], angle: f32, rpm: f32) -> Result<(), TurnError> {
    let level = s.level().level;
    hinge::turn_to(s, level, pos, angle, rpm)
}

fn disassemble(s: &mut TestServer, pos: [i32; 3]) -> bool {
    let level = s.level().level;
    hinge::disassemble(s, level, pos)
}

fn state(s: &mut TestServer, pos: [i32; 3]) -> Option<HingeState> {
    let level = s.level().level;
    hinge::state(s, level, pos)
}

fn angle(s: &mut TestServer, pos: [i32; 3]) -> f32 {
    state(s, pos).expect("a hinge").angle
}

fn windmill(pos: [i32; 3]) -> Option<Windmill> {
    with_world(|w| w.dims[0].windmills.get(&pos).cloned()).flatten()
}

/// What the hinge's block entity tells its clients of its structure (`Contraption`).
fn drawn(s: &TestServer, pos: [i32; 3]) -> Option<Compound> {
    match s.entity_data.get(&pos)?.get(&draw::KEY.into())? {
        Tag::Compound(c) => Some(c.clone()),
        _ => None,
    }
}

fn float(c: &Compound, key: &str) -> Option<f32> {
    match c.get(&key.into())? {
        Tag::Float(bits) => Some(f32::from_bits(*bits)),
        _ => None,
    }
}

fn rev(s: &TestServer, pos: [i32; 3]) -> Option<i32> {
    match drawn(s, pos)?.get(&"Rev".into())? {
        Tag::Int(r) => Some(*r),
        _ => None,
    }
}

/// The `LastException` key of the block entity at `pos`.
fn exception(s: &TestServer, pos: [i32; 3]) -> Option<String> {
    let Tag::Compound(c) = s
        .entity_data
        .get(&pos)?
        .get(&bearings::LAST_EXCEPTION.into())?
    else {
        return None;
    };
    match c.get(&"Key".into())? {
        Tag::String(k) => Some(k.to_string_lossy()),
        _ => None,
    }
}

/// Where a block at `at`, in front of a hinge at `anchor` facing `facing`, lands turned by
/// `quarter`.
fn landed(anchor: [i32; 3], facing: Dir, at: [i32; 3], quarter: i32) -> [i32; 3] {
    let f = facing.offset();
    let front = [anchor[0] + f[0], anchor[1] + f[1], anchor[2] + f[2]];
    let o = [at[0] - front[0], at[1] - front[1], at[2] - front[2]];
    let t = contraption::rotate(o, quarter, facing.axis());
    [front[0] + t[0], front[1] + t[1], front[2] + t[2]]
}

#[test]
fn registration_checks_ids_and_roles_and_takes_a_kinetic_part_either_way() {
    isolated_assembly(
        "glue::contraptions::hinge_tests::registration_checks_ids_and_roles_and_takes_a_kinetic_part_either_way",
        || {
            let (_s, _world) = TestServer::with_extra_states(&[], &[(HINGE_UP, 0)], |r| {
                use crate::api::blocks::acts_as;
                use crate::api::kinetics::{register_forwarder, register_part};
                use hinge::register;

                crate::glue::kinetics::register_kinetics(r);
                let ty = |r: &mut dyn crate::platform::Registrar, id: &str, blocks: &[&str]| {
                    for b in blocks {
                        r.block_key(b);
                    }
                    r.block_entity_type(id).blocks(blocks).build()
                };
                let kind = ty(r, "hgtest:hinge", &[HINGE]);
                for bad in ["hinge", ":h", "hgtest:", "Hg:h", ""] {
                    assert_eq!(
                        register(r, bad, &kind),
                        Err(RegisterError::InvalidId { block: bad.into() }),
                        "{bad}"
                    );
                }
                for id in ["create:h", "minecraft:h"] {
                    assert_eq!(
                        register(r, id, &kind),
                        Err(RegisterError::ReservedNamespace { block: id.into() }),
                        "{id}"
                    );
                }

                // A kinetic part first, then the hinge, on one block and type; and the other
                // way round. Each attaches its part to the type once.
                let part_first = ty(r, "hgtest:part_first_be", &["hgtest:part_first"]);
                assert_eq!(
                    register_part(r, "hgtest:part_first", &part_first, spin),
                    Ok(())
                );
                assert_eq!(register(r, "hgtest:part_first", &part_first), Ok(()));
                let hinge_first = ty(r, "hgtest:hinge_first_be", &["hgtest:hinge_first"]);
                assert_eq!(register(r, "hgtest:hinge_first", &hinge_first), Ok(()));
                assert_eq!(
                    register_part(r, "hgtest:hinge_first", &hinge_first, spin),
                    Ok(())
                );
                for (block, kind) in [
                    ("hgtest:part_first", part_first),
                    ("hgtest:hinge_first", hinge_first),
                ] {
                    assert!(glue_hinge::is_registered_id(block));
                    assert!(glue_hinge::has_type(&kind));
                    assert!(crate::glue::addon_parts::is_registered_id(block));
                    assert!(crate::glue::addon_parts::has_type(&kind));
                    // Whichever part's update tag the game sends tells both parts' keys.
                    let mut hinge_keys: Vec<_> = glue_hinge::update_keys(Some(kind)).collect();
                    let mut part_keys: Vec<_> =
                        crate::glue::addon_parts::update_keys(Some(kind)).collect();
                    hinge_keys.sort();
                    part_keys.sort();
                    assert_eq!(hinge_keys, part_keys, "{block}");
                    assert!(hinge_keys.contains(&draw::KEY) && hinge_keys.contains(&"Speeds"));
                }
                // A plain part's type tells no hinge keys, a plain hinge's no speeds.
                let plain_part = ty(r, "hgtest:plain_part_be", &["hgtest:plain_part"]);
                assert_eq!(
                    register_part(r, "hgtest:plain_part", &plain_part, spin),
                    Ok(())
                );
                assert!(
                    !crate::glue::addon_parts::update_keys(Some(plain_part))
                        .any(|k| k == draw::KEY)
                );
                assert!(!glue_hinge::update_keys(Some(kind)).any(|k| k == "Speeds"));

                // Settings share the block, either way round, and both parts tell their values.
                use crate::api::settings::{ScrollValueSpec, register_scroll_value};
                let angle = || ScrollValueSpec::new("Max", 0, 180, 90, 1).with_data_key("MaxAngle");
                let speed = || ScrollValueSpec::kinetic("Speed", -64, 64, 32);
                let set_first = ty(r, "hgtest:set_first_be", &["hgtest:set_first"]);
                for spec in [angle(), speed()] {
                    let set = register_scroll_value(r, "hgtest:set_first", &set_first, spec);
                    assert_eq!(set, Ok(()));
                }
                assert_eq!(register(r, "hgtest:set_first", &set_first), Ok(()));
                for spec in [angle(), speed()] {
                    let set = register_scroll_value(r, "hgtest:hinge_first", &hinge_first, spec);
                    assert_eq!(set, Ok(()));
                }
                let told = |keys: Vec<&'static str>| {
                    ["MaxAngle", "ScrollValue", draw::KEY, "Speeds"].map(|k| keys.contains(&k))
                };
                assert_eq!(
                    told(glue_hinge::update_keys(Some(set_first)).collect()),
                    [true, true, true, false]
                );
                assert_eq!(
                    told(glue_hinge::update_keys(Some(hinge_first)).collect()),
                    [true; 4]
                );
                let part_keys = crate::glue::addon_parts::update_keys(Some(hinge_first));
                assert_eq!(told(part_keys.collect()), [true; 4]);
                // A filter slot keeps a part of its own: not on a hinge, nor on a hinge's type.
                use crate::api::filter_slot::{
                    FilterSlotError, FilterSlotSpec, register_filter_slot,
                };
                use crate::api::settings::ValueBoxPlacement;
                assert_eq!(register(r, HINGE, &kind), Ok(()));
                let slot_kind = ty(r, "hgtest:slot_be", &["hgtest:slot"]);
                for (block, kind) in [(HINGE, &slot_kind), ("hgtest:slot", &kind)] {
                    let slot = FilterSlotSpec::new(ValueBoxPlacement::centred());
                    assert_eq!(
                        register_filter_slot(r, block, kind, slot),
                        Err(FilterSlotError::ConflictingRole { id: block.into() })
                    );
                }

                // A forwarder has no block entity: it is no hinge, either way round.
                let forward = ty(r, "hgtest:forward_be", &["hgtest:forward"]);
                assert_eq!(
                    register_forwarder(r, "hgtest:forward", |_| [true; 3]),
                    Ok(())
                );
                assert_eq!(
                    register(r, "hgtest:forward", &forward),
                    Err(RegisterError::ConflictingRole {
                        block: "hgtest:forward".into()
                    })
                );
                assert_eq!(
                    register_forwarder(r, "hgtest:part_first", |_| [true; 3]),
                    Err(RegisterPartError::ConflictingRole {
                        block: "hgtest:part_first".into()
                    })
                );

                // A block acting as Create's is no hinge, either way round.
                let alias = ty(r, "hgtest:alias_be", &["hgtest:alias"]);
                assert_eq!(acts_as(r, "hgtest:alias", &alias, "create:shaft"), Ok(()));
                assert_eq!(
                    register(r, "hgtest:alias", &alias),
                    Err(RegisterError::ActsAsCreate {
                        block: "hgtest:alias".into()
                    })
                );
                assert!(acts_as(r, "hgtest:hinge_first", &hinge_first, "create:shaft").is_err());

                // Two blocks of one type share the part; a second call changes nothing.
                let shared = ty(r, "hgtest:shared_be", &["hgtest:a", "hgtest:b"]);
                assert_eq!(register(r, "hgtest:a", &shared), Ok(()));
                assert_eq!(register(r, "hgtest:b", &shared), Ok(()));
                assert_eq!(register(r, HINGE, &kind), Ok(()));
                assert_eq!(register(r, HINGE, &kind), Ok(()));
                assert!(!glue_hinge::is_registered_id("hgtest:c"));
            });
        },
    );
}

/// A hinge's settings are changed while it holds its structure, as a servo's: neither loses what the
/// block entity keeps of the other.
#[test]
fn a_hinge_s_settings_change_while_it_turns() {
    use crate::api::settings::{get_value_of, set_value_of};
    run("a_hinge_s_settings_change_while_it_turns", 3, |s| {
        let (anchor, front) = ([0, 64, 0], [0, 65, 0]);
        place_hinge(s, anchor, HINGE_UP, Compound::new());
        s.place(front, STONE);
        assert_eq!(assemble(s, anchor, Direction::Up), Ok(()));
        assert_eq!(turn(s, anchor, 90.0, 30.0), Ok(()));
        tick(s);
        let before = drawn(s, anchor).expect("told of its structure");
        let level = s.level().level;
        assert_eq!(set_value_of(s, level, anchor, "MaxAngle", 120), Ok(120));
        assert_eq!(drawn(s, anchor), Some(before));
        assert!((angle(s, anchor) - 9.0).abs() < 1e-3);
        tick(s);
        assert!((angle(s, anchor) - 18.0).abs() < 1e-3);
        assert_eq!(
            get_value_of(s, level, anchor, "MaxAngle"),
            Some(120),
            "turning keeps it"
        );
        let told = crate::glue::told::update_tag(
            anchor,
            &s.entity_data[&anchor],
            glue_hinge::update_keys(Some(kind())),
        )
        .expect("an update tag");
        assert_eq!(told.get(&"MaxAngle".into()), Some(&Tag::Int(120)));
        assert!(told.contains_key(&draw::KEY.into()));
        assert!(disassemble(s, anchor));
        assert_eq!(s.level().block_state(front), Some(s.state(STONE)));
        assert_eq!(get_value_of(s, level, anchor, "MaxAngle"), Some(120));
    });
}

#[test]
fn a_hinge_assembles_its_storage_turns_smoothly_and_lands_quarter_turned() {
    run(
        "a_hinge_assembles_its_storage_turns_smoothly_and_lands_quarter_turned",
        0,
        |s| {
            let anchor = [0, 64, 0];
            let front = [0, 65, 0];
            let (bin, side) = ([0, 65, 1], [1, 65, 0]);
            place_hinge(s, anchor, HINGE_UP, Compound::new());
            assert_eq!(
                state(s, anchor),
                Some(HingeState {
                    assembled: false,
                    angle: 0.0,
                    stalled: false
                })
            );
            s.place(front, SLIME);
            s.place(side, STONE);
            let diamonds = s.stack(DIAMOND, 3);
            let bin_block = s.state(BIN).block();
            s.block_items.push((bin_block, diamonds.item()));
            s.container(bin, BIN, 9);
            s.put_slot(bin, 0, Some(diamonds.clone()));

            assert_eq!(assemble(s, anchor, Direction::Up), Ok(()));
            for at in [front, bin, side] {
                assert!(s.level().is_air(at), "{at:?} rides");
            }
            let w = windmill(anchor).expect("held");
            assert_eq!(w.kind, BearingKind::Hinge);
            assert_eq!(w.hinge.map(|h| h.facing), Some(Dir::Up));
            assert_eq!((w.turn.angle, w.turn.rpm), (0.0, 0.0));
            assert_eq!(
                actors::carried_storage(0, anchor).expect("storage rides")[0].1[0],
                Some(diamonds.clone())
            );
            assert_eq!(exception(s, anchor), None);
            assert_eq!(
                state(s, anchor),
                Some(HingeState {
                    assembled: true,
                    angle: 0.0,
                    stalled: false
                })
            );
            assert_eq!(
                assemble(s, anchor, Direction::Up),
                Err(AssembleError::AlreadyAssembled)
            );
            // Clients were told the structure, standing.
            let c = drawn(s, anchor).expect("drawn");
            assert_eq!(float(&c, "Rpm"), Some(0.0));
            assert!(draw::holds_structure(&s.entity_data[&anchor]));
            let told = crate::glue::told::update_tag(
                anchor,
                &s.entity_data[&anchor],
                glue_hinge::update_keys(Some(kind())),
            )
            .expect("an update tag");
            assert!(told.contains_key(&draw::KEY.into()));
            assert!(!told.contains_key(&"Speeds".into()), "no kinetic part here");

            // A quarter turn at 10 rpm: 3 degrees a tick, told once.
            assert_eq!(turn(s, anchor, 90.0, 10.0), Ok(()));
            let c = drawn(s, anchor).expect("drawn");
            assert_eq!(float(&c, "Rpm"), Some(10.0));
            assert_eq!(float(&c, "Limit"), Some(90.0));
            assert_eq!(float(&c, "Angle"), Some(0.0));
            let told = rev(s, anchor);
            for _ in 0..10 {
                tick(s);
            }
            assert_eq!(rev(s, anchor), told, "nothing more is sent while it turns");
            assert!((angle(s, anchor) - 30.0).abs() < 1e-3);
            for _ in 0..30 {
                tick(s);
            }
            assert_eq!(angle(s, anchor), 90.0, "there, and held");
            assert_eq!(rev(s, anchor), told);

            // Back to 0 and put back where it was taken from, its storage with it.
            assert_eq!(turn(s, anchor, 0.0, 30.0), Ok(()));
            for _ in 0..10 {
                tick(s);
            }
            assert_eq!(angle(s, anchor), 0.0);
            assert!(disassemble(s, anchor));
            assert!(windmill(anchor).is_none());
            assert_eq!(actors::carried_storage(0, anchor), None);
            for (at, block) in [(front, SLIME), (side, STONE), (bin, BIN)] {
                assert_eq!(s.level().block_state(at), Some(s.state(block)), "{at:?}");
            }
            // Its items were handed back with it (the fake level gives a block written again
            // fresh slots, so they are not read back here; the bearings' tests cover the write).
            assert_eq!(drawn(s, anchor), None, "clients draw nothing");
            assert!(!draw::holds_structure(&s.entity_data[&anchor]));
            assert_eq!(
                state(s, anchor),
                Some(HingeState {
                    assembled: false,
                    angle: 0.0,
                    stalled: false
                })
            );
            assert!(!disassemble(s, anchor), "nothing left to put back");

            // Put back from 90: a quarter turn about y, each block's state turned with it.
            s.place(bin, AIR);
            assert_eq!(assemble(s, anchor, Direction::Up), Ok(()));
            assert_eq!(turn(s, anchor, 90.0, 30.0), Ok(()));
            for _ in 0..10 {
                tick(s);
            }
            assert!(disassemble(s, anchor));
            assert_eq!(s.level().block_state(front), Some(s.state(SLIME)));
            let side_at = landed(anchor, Dir::Up, side, 90);
            assert_ne!(side_at, side);
            assert_eq!(s.level().block_state(side_at), Some(s.state(STONE)));
            assert!(s.level().is_air(side));
        },
    );
}

/// What the hinge's part draws at its client `partial` of a tick on (its rotations), and the
/// angle an addon is told for the same frame.
fn drawn_turn(s: &TestServer, pos: [i32; 3], partial: f32) -> (Vec<String>, Option<f32>) {
    let nbt = s.entity_data[&pos].clone();
    let data = crate::platform::DetachedBlockEntityData::new("hgtest:hinge", &nbt);
    let now = s.game_time as f64 + f64::from(partial);
    let mut r = super::recorded::Recorder::new(s, 0, s.game_time, now).past(partial);
    let told = hinge::client::angle(data.view().nbt(), &r);
    let mut event = crate::glue::Submit {
        pos,
        block: HINGE,
        state: s.state(HINGE_UP),
        entity: data.view(),
        draw: &mut r,
        riding: None,
    };
    draw::submit_hinge(s, &mut event);
    let lines = r.finish().lines();
    let turns = lines.into_iter().filter(|l| l.starts_with("rotate"));
    (turns.collect(), told)
}

/// `getInterpolatedAngle`: a hinge's own top turns with its structure, on its way, held at its
/// target, stalled and landed.
#[test]
fn clients_are_told_the_angle_the_structure_is_drawn_at() {
    run(
        "clients_are_told_the_angle_the_structure_is_drawn_at",
        0,
        |s| {
            let anchor = [8, 64, 8];
            place_hinge(s, anchor, HINGE_UP, Compound::new());
            s.place([8, 65, 8], STONE);
            assert_eq!(drawn_turn(s, anchor, 0.0), (Vec::new(), None));
            assert_eq!(assemble(s, anchor, Direction::Up), Ok(()));
            assert_eq!(drawn_turn(s, anchor, 0.5).1, Some(0.0));
            // 3 degrees a tick, then 6 the other way through half a turn.
            for (target, rpm, ticks, there) in [(90.0, 10.0, 7, 21.0), (-170.0, 20.0, 40, -170.0)] {
                assert_eq!(turn(s, anchor, target, rpm), Ok(()));
                for _ in 0..ticks {
                    tick(s);
                    for partial in [0.0, 0.25, 0.75] {
                        let (turns, told) = drawn_turn(s, anchor, partial);
                        let told = told.expect("assembled");
                        let [turned] = &turns[..] else {
                            panic!("one turn: {turns:?}");
                        };
                        let at: f32 = turned.split(' ').nth(4).unwrap().parse().unwrap();
                        let off = (at - told).rem_euclid(360.0);
                        assert!(off.min(360.0 - off) < 1e-3, "{turned}: {told}");
                        assert!(told > -180.0 && told <= 180.0, "{told}");
                    }
                    let now = drawn_turn(s, anchor, 0.0).1.unwrap();
                    assert!((now - angle(s, anchor)).abs() < 1e-3);
                }
                assert!((angle(s, anchor) - there).abs() < 1e-3);
            }
            // Between two ticks it is between their angles.
            assert_eq!(turn(s, anchor, 100.0, 10.0), Ok(()));
            tick(s);
            let at = |partial| drawn_turn(s, anchor, partial).1.unwrap();
            assert!((at(0.5) - at(0.0) + 1.5).abs() < 1e-3);
            // A key taken away, as clients read it, and a structure of no turning kind.
            let mut data = s.entity_data[&anchor].clone();
            let r = super::recorded::Recorder::new(s, 0, 0, 0.0);
            assert!(hinge::client::angle(&data, &r).is_some());
            if let Some(Tag::Compound(c)) = data.get_mut(&draw::KEY.into()) {
                c.insert("Kind".into(), Tag::Int(1));
            }
            assert_eq!(hinge::client::angle(&data, &r), None);
            data.insert(draw::KEY.into(), crate::glue::kinetics::absent());
            assert_eq!(hinge::client::angle(&data, &r), None);
            assert!(disassemble(s, anchor));
            assert_eq!(drawn_turn(s, anchor, 0.0), (Vec::new(), None));
        },
    );
}

#[test]
fn turns_go_the_short_way_retarget_from_where_they_stand_and_tell_clients_once() {
    run(
        "turns_go_the_short_way_retarget_from_where_they_stand_and_tell_clients_once",
        0,
        |s| {
            let anchor = [8, 64, 8];
            place_hinge(s, anchor, HINGE_UP, Compound::new());
            s.place([8, 65, 8], STONE);
            assert_eq!(
                turn(s, anchor, 10.0, 1.0),
                Err(TurnError::NotAssembled),
                "nothing to turn yet"
            );
            assert_eq!(assemble(s, anchor, Direction::Up), Ok(()));
            assert_eq!(turn(s, anchor, f32::NAN, 1.0), Err(TurnError::InvalidAngle));
            assert_eq!(
                turn(s, anchor, f32::INFINITY, 1.0),
                Err(TurnError::InvalidAngle)
            );
            for rpm in [-1.0, f32::NAN, f32::INFINITY] {
                assert_eq!(turn(s, anchor, 10.0, rpm), Err(TurnError::InvalidSpeed));
            }
            let before = rev(s, anchor);
            assert_eq!(turn(s, anchor, 0.0, 16.0), Ok(()), "where it stands");
            assert_eq!(rev(s, anchor), before, "changes nothing, tells nothing");

            // 90 at 10 rpm, then -30 at 20 from where it stands after 5 ticks (15).
            assert_eq!(turn(s, anchor, 90.0, 10.0), Ok(()));
            let first = rev(s, anchor);
            assert_ne!(first, before);
            assert!(with_world(|w| w.dims[0].windmill_changes.is_empty()).unwrap());
            for _ in 0..5 {
                tick(s);
                assert!(with_world(|w| w.dims[0].windmill_changes.is_empty()).unwrap());
            }
            assert_eq!(rev(s, anchor), first);
            assert!((angle(s, anchor) - 15.0).abs() < 1e-3);
            assert_eq!(turn(s, anchor, -30.0, 20.0), Ok(()));
            let second = rev(s, anchor);
            assert_ne!(second, first, "one update for the new target");
            let c = drawn(s, anchor).unwrap();
            assert!((float(&c, "Angle").unwrap() - 15.0).abs() < 1e-3);
            assert_eq!(float(&c, "Rpm"), Some(-20.0));
            assert!((float(&c, "Limit").unwrap() - 45.0).abs() < 1e-3);
            // The same target and speed again on the way: nothing new.
            assert_eq!(turn(s, anchor, 330.0, 20.0), Ok(()));
            assert_eq!(rev(s, anchor), second);
            for _ in 0..2 {
                tick(s);
            }
            assert!(
                (angle(s, anchor) - 3.0).abs() < 1e-3,
                "6 a tick the other way"
            );
            for _ in 0..10 {
                tick(s);
            }
            assert!((angle(s, anchor) + 30.0).abs() < 1e-3);
            assert_eq!(rev(s, anchor), second);
            // There: the same target at another speed changes nothing either.
            assert_eq!(turn(s, anchor, -30.0, 5.0), Ok(()));
            assert_eq!(rev(s, anchor), second);

            // From -30 to 170 is -160, the short way round, through -180.
            assert_eq!(turn(s, anchor, 170.0, 10.0), Ok(()));
            let c = drawn(s, anchor).unwrap();
            assert_eq!(float(&c, "Rpm"), Some(-10.0));
            assert!((float(&c, "Limit").unwrap() - 160.0).abs() < 1e-3);
            for _ in 0..60 {
                tick(s);
            }
            assert!(
                (angle(s, anchor) - 170.0).abs() < 1e-3,
                "{}",
                angle(s, anchor)
            );
            // Half a turn goes the positive way.
            assert_eq!(turn(s, anchor, -10.0, 10.0), Ok(()));
            let c = drawn(s, anchor).unwrap();
            assert_eq!(float(&c, "Rpm"), Some(10.0));
            assert!((float(&c, "Limit").unwrap() - 180.0).abs() < 1e-3);
            tick(s);
            assert!((angle(s, anchor) - 173.0).abs() < 1e-3);
            // At 0 rpm it holds where it stands, told once however often it is asked.
            assert_eq!(turn(s, anchor, 90.0, 0.0), Ok(()));
            assert_eq!(float(&drawn(s, anchor).unwrap(), "Rpm"), Some(0.0));
            let held = rev(s, anchor);
            for target in 0..10 {
                assert_eq!(turn(s, anchor, target as f32, 0.0), Ok(()));
                tick(s);
            }
            assert_eq!(rev(s, anchor), held);
            assert!((angle(s, anchor) - 173.0).abs() < 1e-3);
            // A Create speed through the block does not turn it.
            assert_eq!(windmill(anchor).unwrap().angular_speed(64.0, 8), 0.0);
        },
    );
}

#[test]
fn each_refusal_says_why_and_leaves_create_s_last_exception() {
    run(
        "each_refusal_says_why_and_leaves_create_s_last_exception",
        0,
        |s| {
            // Nothing in front: nothing to say.
            let empty = [0, 64, 0];
            place_hinge(s, empty, HINGE_UP, Compound::new());
            assert_eq!(
                assemble(s, empty, Direction::Up),
                Err(AssembleError::Refused(AssemblyRefused::Empty))
            );
            assert_eq!(exception(s, empty), None);

            // An unmovable block.
            let stuck = [4, 64, 0];
            place_hinge(s, stuck, HINGE_UP, Compound::new());
            s.place([4, 65, 0], OBSIDIAN);
            assert_eq!(
                assemble(s, stuck, Direction::Up),
                Err(AssembleError::Refused(AssemblyRefused::Unmovable {
                    pos: [4, 65, 0],
                    block: Some(OBSIDIAN.into()),
                }))
            );
            assert_eq!(exception(s, stuck).as_deref(), Some("unmovableBlock"));
            assert!(windmill(stuck).is_none());
            assert_eq!(s.level().block_state([4, 65, 0]), Some(s.state(OBSIDIAN)));
            // Once it assembles, the exception goes.
            s.place([4, 65, 0], STONE);
            assert_eq!(assemble(s, stuck, Direction::Up), Ok(()));
            assert_eq!(exception(s, stuck), None);

            // A structure reaching into an unloaded chunk.
            let edge = [14, 64, 0];
            place_hinge(s, edge, HINGE_EAST, Compound::new());
            s.place([15, 64, 0], SLIME);
            s.place([16, 64, 0], SLIME);
            s.unloaded.insert([1, 0]);
            assert_eq!(
                assemble(s, edge, Direction::East),
                Err(AssembleError::Refused(AssemblyRefused::Unloaded {
                    pos: [16, 64, 0]
                }))
            );
            assert_eq!(exception(s, edge).as_deref(), Some("chunkNotLoaded"));
            s.unloaded.clear();

            // More blocks than Create moves.
            let big = [40, 64, 40];
            place_hinge(s, big, HINGE_UP, Compound::new());
            for x in 0..13 {
                for y in 0..13 {
                    for z in 0..13 {
                        s.place([34 + x, 65 + y, 34 + z], SLIME);
                    }
                }
            }
            assert_eq!(
                assemble(s, big, Direction::Up),
                Err(AssembleError::Refused(AssemblyRefused::TooLarge))
            );
            assert_eq!(exception(s, big).as_deref(), Some("structureTooLarge"));
            assert!(!s.level().is_air([40, 65, 40]), "nothing left the world");

            // Errors say why.
            assert!(
                AssembleError::Refused(AssemblyRefused::TooLarge)
                    .to_string()
                    .contains("too large")
            );
            let source = std::error::Error::source(&AssembleError::Refused(AssemblyRefused::Empty));
            assert!(source.is_some());
        },
    );
}

#[test]
fn calls_on_what_is_no_loaded_hinge_are_refused() {
    run("calls_on_what_is_no_loaded_hinge_are_refused", 0, |s| {
        let stone = [0, 64, 0];
        s.place(stone, STONE);
        assert_eq!(
            assemble(s, stone, Direction::Up),
            Err(AssembleError::NotRegistered)
        );
        assert_eq!(turn(s, stone, 0.0, 1.0), Err(TurnError::NotRegistered));
        assert!(!disassemble(s, stone));
        assert_eq!(state(s, stone), None);
        // A block of the same type that is no hinge.
        let plain = [2, 64, 0];
        place_hinge(s, plain, PLAIN, Compound::new());
        assert_eq!(
            assemble(s, plain, Direction::Up),
            Err(AssembleError::NotRegistered)
        );
        assert_eq!(state(s, plain), None);
        // Its twin is one.
        let twin = [4, 64, 0];
        place_hinge(s, twin, TWIN, Compound::new());
        s.place([4, 65, 0], STONE);
        assert_eq!(assemble(s, twin, Direction::Up), Ok(()));
        assert!(state(s, twin).unwrap().assembled);
        // An unloaded hinge.
        let far = [40, 64, 0];
        place_hinge(s, far, HINGE_UP, Compound::new());
        s.unloaded.insert([2, 0]);
        assert_eq!(
            assemble(s, far, Direction::Up),
            Err(AssembleError::NotLoaded)
        );
        assert_eq!(turn(s, far, 0.0, 1.0), Err(TurnError::NotLoaded));
        assert!(!disassemble(s, far));
        assert_eq!(state(s, far), None);
        s.unloaded.clear();
        // From inside one of Create's changes to the world.
        let level = s.level().level;
        let busy = with_world(|_| {
            (
                hinge::assemble(s, level, twin, Direction::Up),
                hinge::turn_to(s, level, twin, 0.0, 1.0),
                hinge::disassemble(s, level, twin),
                hinge::state(s, level, twin),
            )
        })
        .unwrap();
        assert_eq!(
            busy,
            (Err(AssembleError::Busy), Err(TurnError::Busy), false, None)
        );
        assert!(state(s, twin).unwrap().assembled, "still held");
    });
}

#[test]
fn no_world_no_hinge() {
    isolated_assembly("glue::contraptions::hinge_tests::no_world_no_hinge", || {
        KINETIC.set(0);
        let (mut s, _world) = TestServer::with_create_and_addon(
            &[(HINGE_UP, 0)],
            &[],
            Some(ModEntry::new("hgtest", Box::new(TestAddon))),
        );
        let pos = [0, 64, 0];
        s.with_entity(pos, HINGE_UP, kind(), Compound::new());
        let level = s.level().level;
        assert_eq!(
            hinge::assemble(&mut s, level, pos, Direction::Up),
            Err(AssembleError::WorldClosed)
        );
        assert_eq!(
            hinge::turn_to(&mut s, level, pos, 0.0, 1.0),
            Err(TurnError::WorldClosed)
        );
        assert!(!hinge::disassemble(&mut s, level, pos));
        assert_eq!(hinge::state(&s, level, pos), None);
    });
}

#[test]
fn an_actor_stall_holds_the_turn_and_it_goes_on_without_a_jump() {
    run(
        "an_actor_stall_holds_the_turn_and_it_goes_on_without_a_jump",
        0,
        |s| {
            let anchor = [10, 64, 20];
            let drill = [10, 65, 20];
            let stones = [[10, 65, 19], [10, 65, 21]];
            place_hinge(s, anchor, HINGE_UP, Compound::new());
            s.place(drill, DRILL_EAST);
            for at in stones {
                s.place(at, STONE);
            }
            assert_eq!(assemble(s, anchor, Direction::Up), Ok(()));
            assert_eq!(turn(s, anchor, 180.0, 8.0), Ok(()));
            let mut ticks = 0;
            while !state(s, anchor).unwrap().stalled {
                tick(s);
                ticks += 1;
                assert!(ticks < 200, "the drill meets a stone");
            }
            let held = angle(s, anchor);
            assert!(held > 0.0 && held < 180.0, "{held}");
            assert_eq!(float(&drawn(s, anchor).unwrap(), "Rpm"), Some(0.0));
            let told = rev(s, anchor);
            for _ in 0..5 {
                tick(s);
                assert!(state(s, anchor).unwrap().stalled);
                assert_eq!(angle(s, anchor), held, "stands still");
            }
            assert_eq!(rev(s, anchor), told);
            // A player's click finds its actors where it stands.
            assert!(bearings::take_turning(&s.level(), anchor).is_some());
            // A new target while stalled waits for the actor.
            assert_eq!(turn(s, anchor, 180.0, 16.0), Ok(()));
            tick(s);
            assert_eq!(angle(s, anchor), held);
            assert_eq!(float(&drawn(s, anchor).unwrap(), "Rpm"), Some(0.0));

            for at in stones {
                s.place(at, AIR);
            }
            let mut ticks = 0;
            while state(s, anchor).unwrap().stalled {
                tick(s);
                ticks += 1;
                assert!(ticks < 50, "the drill lets go");
            }
            let on = angle(s, anchor);
            assert!(
                on >= held && on - held <= 4.8 + 1e-3,
                "on from where it stood: {held} -> {on}"
            );
            assert_eq!(float(&drawn(s, anchor).unwrap(), "Rpm"), Some(16.0));
            for _ in 0..60 {
                tick(s);
            }
            assert!(
                (angle(s, anchor) - 180.0).abs() < 1e-3,
                "{}",
                angle(s, anchor)
            );
            assert!(!state(s, anchor).unwrap().stalled);
        },
    );
}

#[test]
fn a_hinge_saves_with_its_block_entity_and_loads_strictly() {
    run(
        "a_hinge_saves_with_its_block_entity_and_loads_strictly",
        0,
        |s| {
            let anchor = [25, 64, 25];
            s.place([25, 65, 25], STONE);
            let own = Compound::from([("mymod:keep".into(), Tag::Int(9))]);
            place_hinge(s, anchor, HINGE_UP, own);
            assert_eq!(assemble(s, anchor, Direction::Up), Ok(()));
            assert_eq!(turn(s, anchor, 90.0, 10.0), Ok(()));
            for _ in 0..5 {
                tick(s);
            }

            let mut tag = s.entity_data[&anchor].clone();
            glue_hinge::save_additional(&s.level_view(), 0, anchor, &mut tag);
            assert_eq!(tag.get(&"mymod:keep".into()), Some(&Tag::Int(9)));
            let Some(Tag::Compound(saved)) = tag.get(&HINGE_CONTRAPTION.into()) else {
                panic!("no saved structure");
            };
            let Some(Tag::List(list)) = saved.get(&"windmills".into()) else {
                panic!("no windmills");
            };
            let Tag::Compound(entry) = &list[0] else {
                panic!("no entry");
            };
            let Some(Tag::Compound(h)) = entry.get(&"hinge".into()) else {
                panic!("no hinge");
            };
            assert_eq!(h.get(&"facing".into()), Some(&Tag::Int(Dir::Up.index())));
            assert_eq!(h.get(&"rpm".into()), Some(&Tag::Float(10.0f32.to_bits())));
            let chunk = [anchor[0] >> 4, anchor[2] >> 4];

            // Unloaded and loaded again: it goes on turning as saved.
            let unload = || {
                with_world(|w| w.column_unloaded(0, chunk[0], chunk[1]));
                glue_hinge::chunk_unload(0, chunk);
                assert!(windmill(anchor).is_none(), "gone with its column");
            };
            unload();
            // It stands while it is away (#1403).
            s.game_time += 1000;
            s.set_entity_data(anchor, tag.clone());
            assert!(load(s, anchor));
            assert!(!s.entity_data[&anchor].contains_key(&HINGE_CONTRAPTION.into()));
            assert!(s.entity_data[&anchor].contains_key(&"mymod:keep".into()));
            assert!((angle(s, anchor) - 15.0).abs() < 1e-3);
            let w = windmill(anchor).unwrap();
            assert_eq!(w.kind, BearingKind::Hinge);
            assert_eq!(w.hinge.map(|h| (h.facing, h.rpm)), Some((Dir::Up, 10.0)));
            tick(s);
            assert!((angle(s, anchor) - 18.0).abs() < 1e-3);
            for _ in 0..30 {
                tick(s);
            }
            assert_eq!(angle(s, anchor), 90.0);

            // A damaged entry is skipped whole: no hinge compound, or a facing that is none.
            for damage in [
                |e: &mut Compound| {
                    e.remove(&"hinge".into());
                },
                |e: &mut Compound| {
                    let Some(Tag::Compound(h)) = e.get_mut(&"hinge".into()) else {
                        panic!()
                    };
                    h.insert("facing".into(), Tag::Int(9));
                },
                |e: &mut Compound| {
                    let Some(Tag::Compound(h)) = e.get_mut(&"hinge".into()) else {
                        panic!()
                    };
                    h.insert("rpm".into(), Tag::Float(f32::NAN.to_bits()));
                },
            ] {
                let mut bad = tag.clone();
                let Some(Tag::Compound(saved)) = bad.get_mut(&HINGE_CONTRAPTION.into()) else {
                    panic!()
                };
                let Some(Tag::List(list)) = saved.get_mut(&"windmills".into()) else {
                    panic!()
                };
                let Tag::Compound(entry) = &mut list[0] else {
                    panic!()
                };
                damage(entry);
                unload();
                s.set_entity_data(anchor, bad);
                assert!(load(s, anchor));
                assert!(windmill(anchor).is_none(), "skipped");
                assert!(!state(s, anchor).unwrap().assembled);
            }

            s.set_entity_data(anchor, tag.clone());
            assert!(load(s, anchor));
            assert!(state(s, anchor).unwrap().assembled);

            // Put back, it saves no structure.
            assert!(disassemble(s, anchor));
            let mut after = s.entity_data[&anchor].clone();
            after.insert(HINGE_CONTRAPTION.into(), Tag::Compound(Compound::new()));
            glue_hinge::save_additional(&s.level_view(), 0, anchor, &mut after);
            assert!(!after.contains_key(&HINGE_CONTRAPTION.into()));
            assert_eq!(after.get(&"mymod:keep".into()), Some(&Tag::Int(9)));
        },
    );
}

/// A stand-in with colliders is where the structure is, and a click on it reaches: riding.
#[test]
fn a_hinge_s_structure_is_solid_and_within_reach_by_the_facing_it_kept() {
    run(
        "a_hinge_s_structure_is_solid_and_within_reach_by_the_facing_it_kept",
        0,
        |s| {
            let anchor = [8, 64, 8];
            place_hinge(s, anchor, HINGE_UP, Compound::new());
            s.place([8, 65, 8], STONE);
            assert_eq!(assemble(s, anchor, Direction::Up), Ok(()));
            assert_eq!(turn(s, anchor, 90.0, 10.0), Ok(()));
            tick(s);
            s.structure_stands = true;
            Colliders.level_tick(&mut s.level());
            let owner = colliders::Owner::Anchor(anchor, 0);
            assert_eq!(
                colliders::pose(0, owner),
                Some(create_engine::collider::Pose::turned(anchor, Axis::Y, 3.0))
            );
            s.fake.join(7, 7);
            let mut reaches = |y: f64| {
                s.standing = vec![(7, [9.5, y, 8.5])];
                let player = s.player(7).unwrap();
                let clicked = actors::Clicked::Anchored {
                    anchor,
                    key: anchor,
                };
                actors::in_click_reach(&mut s.level(), player, clicked, [0, 0, 0])
            };
            assert!(reaches(64.0));
            assert!(!reaches(164.0));
        },
    );
}

/// `isMovementAllowed` of a running bearing: the other structure goes without it.
#[test]
fn a_hinge_holding_a_structure_stays_where_another_takes_what_is_beside_it() {
    run(
        "a_hinge_holding_a_structure_stays_where_another_takes_what_is_beside_it",
        0,
        |s| {
            let (anchor, inner) = ([8, 64, 8], [9, 65, 8]);
            place_hinge(s, anchor, TWIN, Compound::new());
            s.place([8, 65, 8], SLIME);
            place_hinge(s, inner, HINGE_UP, Compound::new());
            s.place([9, 66, 8], STONE);
            assert_eq!(assemble(s, inner, Direction::Up), Ok(()));
            let _ = assemble(s, anchor, Direction::Up);
            assert_eq!(s.level().block_state(inner), Some(s.state(HINGE_UP)));
            assert!(state(s, inner).unwrap().assembled);
            disassemble(s, anchor);
            assert!(disassemble(s, inner));
            assert_eq!(assemble(s, anchor, Direction::Up), Ok(()));
            assert!(s.level().is_air(inner), "it goes along holding nothing");
        },
    );
}

/// Loaded, turned and landed since: what copies or carries the block's data has the structure
/// neither as it was saved nor as it is held.
#[test]
fn what_copies_a_hinge_s_data_copies_no_structure() {
    run("what_copies_a_hinge_s_data_copies_no_structure", 0, |s| {
        let (anchor, inner) = ([8, 64, 8], [9, 65, 8]);
        place_hinge(s, inner, HINGE_UP, Compound::new());
        s.place([9, 66, 8], STONE);
        assert_eq!(assemble(s, inner, Direction::Up), Ok(()));
        let mut saved = s.entity_data[&inner].clone();
        glue_hinge::save_additional(&s.level_view(), 0, inner, &mut saved);
        let chunk = [inner[0] >> 4, inner[2] >> 4];
        with_world(|w| w.column_unloaded(0, chunk[0], chunk[1]));
        s.set_entity_data(inner, saved.clone());
        assert!(load(s, inner));
        assert!(state(s, inner).unwrap().assembled);
        assert!(disassemble(s, inner));
        assert_eq!(s.level().block_state([9, 66, 8]), Some(s.state(STONE)));

        // Carried by another structure and landed: it holds nothing.
        place_hinge(s, anchor, TWIN, Compound::new());
        s.place([8, 65, 8], SLIME);
        assert_eq!(assemble(s, anchor, Direction::Up), Ok(()));
        assert!(s.level().is_air(inner));
        assert!(disassemble(s, anchor));
        assert_eq!(s.level().block_state(inner), Some(s.state(HINGE_UP)));
        assert!(glue_hinge::restore_loaded(&mut s.level(), inner));
        assert!(!state(s, inner).unwrap().assembled);

        // Its own data put back in its own place (a structure block, `/setblock`, a print).
        s.set_entity_data(inner, saved);
        assert!(glue_hinge::restore_loaded(&mut s.level(), inner));
        assert!(!state(s, inner).unwrap().assembled);
        let data = &s.entity_data[&inner];
        assert!(!data.contains_key(&HINGE_CONTRAPTION.into()));
    });
}

/// The game writes no block in a level while the server ticks another.
#[test]
fn a_hinge_in_a_parked_level_keeps_what_stands_and_what_it_holds() {
    run(
        "a_hinge_in_a_parked_level_keeps_what_stands_and_what_it_holds",
        0,
        |s| {
            let anchor = [8, 64, 8];
            place_hinge(s, anchor, HINGE_UP, Compound::new());
            s.place([8, 65, 8], STONE);
            s.parked = true;
            assert_eq!(
                assemble(s, anchor, Direction::Up),
                Err(AssembleError::LevelParked)
            );
            s.parked = false;
            assert_eq!(assemble(s, anchor, Direction::Up), Ok(()));
            let before = rev(s, anchor);
            s.parked = true;
            assert_eq!(turn(s, anchor, 90.0, 10.0), Ok(()));
            assert!(!disassemble(s, anchor));
            s.parked = false;
            assert_eq!(rev(s, anchor), before);
            tick(s);
            assert_ne!(rev(s, anchor), before, "told in the level's own tick");
            let told = drawn(s, anchor).unwrap();
            assert_eq!(float(&told, "Rpm"), Some(10.0));
            assert!(state(s, anchor).unwrap().assembled);
            assert!(disassemble(s, anchor));
            assert_eq!(s.level().block_state([8, 65, 8]), Some(s.state(STONE)));
        },
    );
}

#[test]
fn breaking_a_hinge_lands_its_structure_from_its_live_angle_once() {
    run(
        "breaking_a_hinge_lands_its_structure_from_its_live_angle_once",
        0,
        |s| {
            let anchor = [8, 64, 8];
            let (front, side) = ([8, 65, 8], [9, 65, 8]);
            s.place(front, SLIME);
            s.place(side, STONE);
            place_hinge(s, anchor, HINGE_UP, Compound::new());
            assert_eq!(assemble(s, anchor, Direction::Up), Ok(()));
            assert_eq!(turn(s, anchor, 120.0, 10.0), Ok(()));
            for _ in 0..20 {
                tick(s);
            }
            // 60 degrees now: it lands a quarter turned.
            assert!((angle(s, anchor) - 60.0).abs() < 1e-3);
            let air = s.state(AIR);
            s.player_sets(anchor, air);
            assert!(windmill(anchor).is_none());
            crate::glue::contraptions::put_back_removed(&mut s.level());
            assert_eq!(s.level().block_state(front), Some(s.state(SLIME)));
            let side_at = landed(anchor, Dir::Up, side, 90);
            assert_eq!(s.level().block_state(side_at), Some(s.state(STONE)));
            assert!(s.level().is_air(side), "turned, not where it was");
            assert_eq!(state(s, anchor), None, "no hinge there");
            crate::glue::contraptions::put_back_removed(&mut s.level());
            assert_eq!(s.level().block_state(side_at), Some(s.state(STONE)));

            // One that holds nothing leaves nothing to land.
            let idle = [20, 64, 20];
            place_hinge(s, idle, HINGE_UP, Compound::new());
            s.player_sets(idle, air);
            assert!(with_world(|w| w.dims[0].removed_anchors.is_empty()).unwrap());
        },
    );
}

/// A hinge that is a kinetic part too, either part registered first: both work on the block.
fn kinetic_and_hinge(s: &mut TestServer) {
    let anchor = [0, 64, 0];
    let front = [0, 65, 0];
    let air = s.state(AIR);
    place_hinge(s, anchor, HINGE_UP, Compound::new());
    let placed = s.state(HINGE_UP);
    crate::glue::addon_parts::placed(
        &s.level_view(),
        0,
        anchor,
        air,
        placed,
        BlockUpdateFlags::CLIENTS,
    );
    let speed = || {
        with_world(|w| {
            let graph = &mut w.dims[0].kinetics;
            graph.solve(&mut Vec::new());
            graph.speed(anchor)
        })
        .flatten()
    };
    assert_eq!(speed(), Some(16.0), "the kinetic part turns");
    assert!(glue_hinge::has_type(&kind()) && crate::glue::addon_parts::has_type(&kind()));
    s.place(front, STONE);
    assert_eq!(assemble(s, anchor, Direction::Up), Ok(()));
    assert_eq!(turn(s, anchor, 45.0, 30.0), Ok(()));
    for _ in 0..3 {
        tick(s);
    }
    assert!(
        (angle(s, anchor) - 27.0).abs() < 1e-3,
        "its own speed, not the shaft's"
    );
    assert_eq!(speed(), Some(16.0));
    // Both parts' keys are told and saved.
    crate::glue::kinetics::write_addon_fields(0, anchor, s.entity_data.get_mut(&anchor).unwrap());
    let told = crate::glue::told::update_tag(
        anchor,
        &s.entity_data[&anchor],
        crate::glue::addon_parts::update_keys(Some(kind())),
    )
    .expect("an update tag");
    assert!(told.contains_key(&draw::KEY.into()) && told.contains_key(&"Speeds".into()));
    let mut tag = s.entity_data[&anchor].clone();
    glue_hinge::save_additional(&s.level_view(), 0, anchor, &mut tag);
    crate::glue::kinetics::write_addon_fields(0, anchor, &mut tag);
    assert!(tag.contains_key(&HINGE_CONTRAPTION.into()));
    assert!(tag.contains_key(&"Speeds".into()));
    let synced = hinge::synced_keys(&tag);
    assert!(
        SYNCED_KEYS
            .iter()
            .all(|k| synced.contains_key(&(*k).into()))
    );
    assert!(disassemble(s, anchor));
    assert_eq!(s.level().block_state(front), Some(s.state(STONE)));
    assert_eq!(speed(), Some(16.0), "still a part");
}

#[test]
fn a_kinetic_part_registered_first_shares_the_block_with_its_hinge() {
    run(
        "a_kinetic_part_registered_first_shares_the_block_with_its_hinge",
        1,
        kinetic_and_hinge,
    );
}

#[test]
fn a_hinge_registered_first_shares_the_block_with_its_kinetic_part() {
    run(
        "a_hinge_registered_first_shares_the_block_with_its_kinetic_part",
        2,
        kinetic_and_hinge,
    );
}

#[test]
fn the_engine_s_axis_is_the_facing_s() {
    // The facing the API names is the engine's of the same index.
    for (face, dir) in Direction::ALL.into_iter().zip(Dir::ALL) {
        assert_eq!(Dir::ALL[face as usize], dir);
    }
    assert_eq!(Dir::Up.axis(), Axis::Y);
}
