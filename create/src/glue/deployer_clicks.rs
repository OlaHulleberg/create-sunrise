//! Clicks on Create's blocks, a deployer's beside a player's.

use crate::glue::trains::test_server::{BlockUse, TestServer, isolated_assembly};
use crate::glue::world::{with_test_world, with_world};
use create_engine::kinetics::Dir;

pub(super) const PLAYER: u128 = 0xA11CE;
pub(super) const FAKE: u128 = create_engine::deployer::FAKE_UUID;
pub(super) const POS: [i32; 3] = [0, 64, 0];
const COAL: &str = "minecraft:coal";
const WRENCH: &str = "create:wrench";
const ARM: &str = "create:mechanical_arm";

/// Runs `f` as the test `test` (its path) with the whole mod, a player and a deployer.
pub(super) fn run(
    test: &str,
    states: &'static [(&'static str, u16)],
    items: &'static [&'static str],
    f: impl FnOnce(&mut TestServer),
) {
    isolated_assembly(test, || {
        let (mut s, world) = TestServer::with_create(states, &[items, &[ARM]].concat());
        with_test_world(world, || {
            s.join(PLAYER);
            let lv = s.level();
            lv.host.fake_player(lv.level, FAKE, "Deployer").unwrap();
            f(&mut s);
        });
    });
}

/// Refuses every break and placement.
struct Refuser;

#[crate::platform::__subscriptions]
impl crate::platform::Hooks for Refuser {
    fn break_block(
        &self,
        _: &mut dyn crate::platform::ServerHost,
        _: &mut crate::platform::BreakBlockEvent<'_>,
    ) -> crate::platform::Flow {
        crate::platform::Flow::Cancel
    }

    fn entity_place(
        &self,
        _: &mut dyn crate::platform::ServerHost,
        _: &mut crate::platform::EntityPlaceEvent,
    ) -> crate::platform::Flow {
        crate::platform::Flow::Cancel
    }
}

/// [`run`] beside another mod that refuses every break and placement.
pub(super) fn run_refused(
    test: &str,
    states: &'static [(&'static str, u16)],
    items: &'static [&'static str],
    f: impl FnOnce(&mut TestServer),
) {
    isolated_assembly(test, || {
        let refuser = crate::platform::ModEntry::new("refuser", Box::new(Refuser));
        let (mut s, world) = TestServer::with_create_and_addon(states, items, Some(refuser));
        with_test_world(world, || {
            s.join(PLAYER);
            f(&mut s);
        });
    });
}

/// Player `uuid` uses a wrench, sneaking, on [`POS`] from the north.
pub(super) fn sneak_wrench(s: &mut TestServer, uuid: u128) {
    s.sneaking = true;
    let result = wrench_on(s, uuid, Dir::North);
    assert_eq!(result, Some(crate::platform::InteractionResult::Success));
}

/// What player `uuid`'s use of a wrench on `face` of [`POS`] answers.
pub(super) fn wrench_on(
    s: &mut TestServer,
    uuid: u128,
    face: Dir,
) -> Option<crate::platform::InteractionResult> {
    let wrench = s.stack(WRENCH, 1);
    s.act(uuid, Some(&wrench));
    let (pos, face, point) = middle(face);
    let mut result = None;
    crate::platform::dispatch_use_on(
        crate::platform::HostSide::Server(s),
        crate::platform::__private::UseOnCall {
            stack: &wrench,
            pos,
            face: face.offset(),
            hand: crate::platform::Hand::Main,
            hit: crate::platform::BlockHit::new(point, face.offset(), false),
            player: uuid,
            player_entity_id: 0,
            result: &mut result,
        },
    );
    result
}

pub(super) fn place(s: &mut TestServer, pos: [i32; 3], name: &str) {
    let state = s.state(name);
    let flags = crate::glue::server::update_all();
    assert!(s.level().set_state(pos, state, flags));
}

pub(super) fn clear(s: &mut TestServer, pos: [i32; 3]) {
    let air = s.state("minecraft:air");
    s.level()
        .set_state(pos, air, crate::glue::server::update_all());
}

/// The middle of `face` of [`POS`], where a deployer clicks.
pub(super) fn middle(face: Dir) -> ([i32; 3], Dir, [f64; 3]) {
    let n = face.offset();
    let at = [0, 1, 2].map(|i| f64::from(POS[i]) + 0.5 + f64::from(n[i]) / 2.0);
    (POS, face, at)
}

/// `at` in [`POS`], on `face`.
fn at(face: Dir, at: [f64; 3]) -> ([i32; 3], Dir, [f64; 3]) {
    (POS, face, [0, 1, 2].map(|i| f64::from(POS[i]) + at[i]))
}

pub(super) fn coal(n: u32) -> Vec<(String, u32)> {
    vec![(COAL.to_owned(), n)]
}

/// A filter slot of the block at [`POS`], on `face` at `slot`: a player's click sets it there
/// only, a deployer's from anywhere on the face, a wrench and a mechanical arm leave it, and no
/// coal is spent.
fn filter_slot(
    s: &mut TestServer,
    face: Dir,
    slot: [f64; 3],
    uses: &[BlockUse],
    filled: fn() -> bool,
) {
    let held = s.stack(COAL, 2);
    let wrench = s.stack(WRENCH, 1);
    let corner = {
        let n = face.offset();
        at(face, [0, 1, 2].map(|i| if n[i] > 0 { 1.0 } else { 0.02 }))
    };
    s.click(PLAYER, Some(&held), corner, uses);
    assert!(!filled(), "a player's click off the slot");
    let on = s.click(PLAYER, Some(&held), at(face, slot), uses);
    assert!(on.consumes_action() && filled(), "a player's click on it");
    assert_eq!(s.carried(PLAYER), coal(2));
    keeps(s, at(face, slot));
    assert!(filled(), "a player's wrench and arm");
    s.click(PLAYER, None, at(face, slot), uses);
    assert!(!filled(), "a player's empty hand");
    assert!(
        s.click(FAKE, Some(&wrench), middle(face), uses)
            .consumes_action()
    );
    assert!(!filled(), "a deployer's wrench");
    for to in [corner, middle(face)] {
        assert!(s.click(FAKE, Some(&held), to, uses).consumes_action());
        assert!(filled(), "a deployer's click");
        assert_eq!(s.carried(FAKE), coal(2));
        assert!(s.click(FAKE, None, to, uses).consumes_action());
        assert!(!filled(), "a deployer's empty hand");
    }
}

/// A player's click with a wrench or a mechanical arm at `slot` ends there: neither the block nor
/// the item is used.
fn keeps(s: &mut TestServer, slot: ([i32; 3], Dir, [f64; 3])) {
    for id in [WRENCH, ARM] {
        let held = s.stack(id, 3);
        assert!(
            s.click(PLAYER, Some(&held), slot, &[]).consumes_action(),
            "{id}"
        );
        assert_eq!(s.carried(PLAYER), [(id.to_owned(), 3)]);
    }
}

/// `ValueSettingsInputHandler.onBlockActivated` cancels a click on a filter slot before
/// `FilteringBehaviour.canShortInteract` refuses what is held, on every block with one.
#[test]
fn a_wrench_and_an_arm_do_nothing_on_a_filter_slot() {
    const SAW: &str = "create:mechanical_saw[axis_along_first=true,facing=up,flipped=false]";
    const FLIPPED: &str = "create:mechanical_saw[axis_along_first=true,facing=up,flipped=true]";
    const PIPE: &str = "create:smart_fluid_pipe[face=floor,facing=north,waterlogged=false]";
    const CRATE: &str = "create:creative_crate";
    const HATCH: &str = "create:item_hatch[facing=north,open=false,waterlogged=false]";
    const CONTROLS: &str =
        "create:contraption_controls[facing=south,open=false,virtual=false,waterlogged=false]";
    const ROLLER: &str = "create:mechanical_roller[facing=south,waterlogged=false]";
    const BASIN: &str = "create:basin[facing=down,open=false]";
    const DEPLOYER: &str = "create:deployer[axis_along_first=false,facing=west]";
    run(
        "glue::deployer_clicks::a_wrench_and_an_arm_do_nothing_on_a_filter_slot",
        &[
            (SAW, 0),
            (FLIPPED, 1),
            (PIPE, 0),
            (CRATE, 0),
            (HATCH, 0),
            (CONTROLS, 0),
            (ROLLER, 0),
            (BASIN, 0),
            (DEPLOYER, 0),
        ],
        &[],
        |s| {
            let pipe = create_engine::fluids::smart_pipe_filter_slot(
                create_engine::steam::Face::Floor,
                Dir::North,
            );
            for (block, face, slot) in [
                (SAW, Dir::Up, [11.0 / 16.0, 0.75, 0.5]),
                (FLIPPED, Dir::Up, [5.0 / 16.0, 0.75, 0.5]),
                (PIPE, Dir::Up, pipe.0),
                (CRATE, Dir::Up, create_engine::decor::CRATE_SLOT),
                (HATCH, Dir::South, [0.5, 0.197, 0.406]),
                (
                    CONTROLS,
                    Dir::Up,
                    create_engine::actors::controls_slot(Dir::South).0,
                ),
                (
                    ROLLER,
                    Dir::Up,
                    create_engine::actors::roller_slot(Dir::South, true).0,
                ),
                (BASIN, Dir::South, [0.5, 0.75, 1.0]),
                (DEPLOYER, Dir::Up, [10.0 / 16.0, 1.0, 0.5]),
            ] {
                place(s, POS, block);
                keeps(s, at(face, slot));
                // An arm in hand picks a basin and a deployer as its targets anywhere else.
                if ![BASIN, DEPLOYER].contains(&block) {
                    let held = s.stack(ARM, 3);
                    let off = at(face, [0.03, 0.03, 0.97]);
                    let used = s.click(PLAYER, Some(&held), off, &[]);
                    assert!(!used.consumes_action(), "{block}");
                }
            }
        },
    );
}

/// `FilteringBehaviour.onShortInteract` gives the slot's filter item back before the hand is
/// emptied: a deployer ends with an empty hand, not with the old filter to set again.
#[test]
fn a_filter_item_set_does_not_leave_the_old_one_in_the_hand() {
    const OBSERVER: &str = "create:content_observer[facing=north,powered=false,target=wall]";
    const FILTER: &str = "create:filter";
    const ATTRIBUTES: &str = "create:attribute_filter";
    run(
        "glue::deployer_clicks::a_filter_item_set_does_not_leave_the_old_one_in_the_hand",
        &[(OBSERVER, 0)],
        &[],
        |s| {
            let old = s.stack(ATTRIBUTES, 1);
            let new = s.stack(FILTER, 1);
            let two = s.stack(FILTER, 2);
            for uuid in [FAKE, PLAYER] {
                place(s, POS, OBSERVER);
                let slot = at(Dir::Up, create_engine::observe::filter_slot(Dir::Up));
                s.click(uuid, Some(&old), slot, REDSTONE);
                assert_eq!(s.carried(uuid), []);
                s.click(uuid, Some(&new), slot, REDSTONE);
                assert_eq!(s.carried(uuid), [(ATTRIBUTES.to_owned(), 1)]);
                let player = crate::glue::player_of(s, uuid).unwrap();
                let hand = crate::platform::Hand::Main;
                assert_eq!(crate::glue::items::held(s, player, hand), None);
                // One like it goes on the hand's stack.
                s.empty(uuid);
                s.click(uuid, Some(&two), slot, REDSTONE);
                assert_eq!(s.carried(uuid), [(FILTER.to_owned(), 2)]);
                clear(s, POS);
                s.empty(uuid);
            }
        },
    );
}

/// `SailBlock.useItemOn` answers a deployer as a player: a dye, shears and another sail.
#[test]
fn a_sail_s_dye_shears_and_neighbour() {
    const SAIL: &str = "create:white_sail[facing=north]";
    const RED: &str = "create:red_sail[facing=north]";
    const FRAME: &str = "create:sail_frame[facing=north]";
    run(
        "glue::deployer_clicks::a_sail_s_dye_shears_and_neighbour",
        &[(SAIL, 0), (RED, 0), (FRAME, 0)],
        &["minecraft:red_dye", "minecraft:shears", "create:white_sail"],
        |s| {
            let sail = s.stack("create:white_sail", 1).item();
            s.block_items.push((s.state(SAIL).block(), sail));
            let uses: &[BlockUse] =
                &[|h, state, c| crate::glue::decor::clicks::use_sail(h, state, c)];
            for uuid in [PLAYER, FAKE] {
                for (item, left, becomes) in [
                    ("minecraft:red_dye", 2, RED),
                    ("minecraft:shears", 2, FRAME),
                ] {
                    place(s, POS, SAIL);
                    let held = s.stack(item, 2);
                    let used = s.click(uuid, Some(&held), middle(Dir::North), uses);
                    assert!(used.consumes_action(), "{uuid:x} {item}");
                    assert_eq!(s.level().block_state(POS), Some(s.state(becomes)));
                    assert_eq!(s.carried(uuid), [(item.to_owned(), left)]);
                }
                place(s, POS, SAIL);
                let held = s.stack("create:white_sail", 2);
                let to = at(Dir::North, [0.5, 0.95, 0.0]);
                assert!(s.click(uuid, Some(&held), to, uses).consumes_action());
                let above = [POS[0], POS[1] + 1, POS[2]];
                assert_eq!(s.level().block_state(above), Some(s.state(SAIL)));
                assert_eq!(s.carried(uuid), [("create:white_sail".to_owned(), 1)]);
                clear(s, above);
                clear(s, POS);
            }
        },
    );
}

const LOGISTICS: &[BlockUse] = &[crate::glue::logistics::use_block];
const REDSTONE: &[BlockUse] = &[
    crate::glue::redstone::parts::use_item_on,
    |host, state, click| crate::glue::redstone::parts::use_block(host, state, click, None, false),
];

#[test]
fn a_brass_funnel_s_filter() {
    const FUNNEL: &str =
        "create:brass_funnel[extracting=false,facing=north,powered=false,waterlogged=false]";
    run(
        "glue::deployer_clicks::a_brass_funnel_s_filter",
        &[(FUNNEL, 0)],
        &[],
        |s| {
            place(s, POS, FUNNEL);
            let slot = create_engine::funnel::filter_slot(Dir::North, None, Dir::North).unwrap();
            filter_slot(s, Dir::North, slot, LOGISTICS, || {
                with_world(|w| w.dims[0].chute_filters.contains_key(&POS)).unwrap()
            });
            // Its back has no slot, for a deployer either.
            let held = s.stack(COAL, 2);
            s.click(FAKE, Some(&held), middle(Dir::East), LOGISTICS);
            assert!(with_world(|w| w.dims[0].chute_filters.is_empty()).unwrap());
        },
    );
}

#[test]
fn a_smart_chute_s_filter() {
    const CHUTE: &str = "create:smart_chute[powered=false]";
    run(
        "glue::deployer_clicks::a_smart_chute_s_filter",
        &[(CHUTE, 0)],
        &[],
        |s| {
            place(s, POS, CHUTE);
            let slot = create_engine::chute::filter_slot(Dir::North).unwrap();
            filter_slot(s, Dir::North, slot, LOGISTICS, || {
                with_world(|w| w.dims[0].chute_filters.contains_key(&POS)).unwrap()
            });
        },
    );
}

#[test]
fn a_smart_observer_s_filter() {
    const OBSERVER: &str = "create:content_observer[facing=north,powered=false,target=wall]";
    run(
        "glue::deployer_clicks::a_smart_observer_s_filter",
        &[(OBSERVER, 0)],
        &[],
        |s| {
            place(s, POS, OBSERVER);
            let slot = create_engine::observe::filter_slot(Dir::Up);
            filter_slot(s, Dir::Up, slot, REDSTONE, || {
                with_world(|w| {
                    let d = &w.dims[0].detectors;
                    d.observers.get(&POS).is_some_and(|o| o.filter.is_some())
                })
                .unwrap()
            });
        },
    );
}

#[test]
fn a_track_observer_s_filter() {
    const OBSERVER: &str = "create:track_observer[powered=false,waterlogged=false]";
    run(
        "glue::deployer_clicks::a_track_observer_s_filter",
        &[(OBSERVER, 0)],
        &[],
        |s| {
            place(s, POS, OBSERVER);
            let uses: &[BlockUse] = &[|h, _, c| crate::glue::trains::railway::use_observer(h, c)];
            filter_slot(s, Dir::Up, [0.5, 15.5 / 16.0, 0.5], uses, || {
                with_world(|w| w.dims[0].observer_filters.contains_key(&POS)).unwrap()
            });
            // `ValueBoxTransform` (not sided): a deployer at its side sets it too.
            let held = s.stack(COAL, 2);
            s.click(FAKE, Some(&held), middle(Dir::North), uses);
            assert!(with_world(|w| w.dims[0].observer_filters.contains_key(&POS)).unwrap());
        },
    );
}

#[test]
fn a_threshold_switch_s_filter() {
    const SWITCH: &str = "create:stockpile_switch[facing=north,target=wall]";
    run(
        "glue::deployer_clicks::a_threshold_switch_s_filter",
        &[(SWITCH, 0)],
        &[],
        |s| {
            place(s, POS, SWITCH);
            let held = s.stack(COAL, 2);
            let filled = || {
                with_world(|w| {
                    let d = &w.dims[0].detectors;
                    d.switches.get(&POS).is_some_and(|o| o.filter.is_some())
                })
                .unwrap()
            };
            assert!(
                s.click(FAKE, Some(&held), middle(Dir::Up), REDSTONE)
                    .consumes_action()
            );
            assert!(filled());
            assert_eq!(s.carried(FAKE), coal(2));
            // Off its slots `ThresholdSwitchBlock.useItemOn` takes the click, and only a real
            // player gets the screen.
            assert!(
                s.click(FAKE, Some(&held), middle(Dir::North), REDSTONE)
                    .consumes_action()
            );
        },
    );
}

#[test]
fn a_brass_tunnel_s_filter_and_its_stacks() {
    const TUNNEL: &str = "create:brass_tunnel[axis=z,shape=straight]";
    run(
        "glue::deployer_clicks::a_brass_tunnel_s_filter_and_its_stacks",
        &[(TUNNEL, 0)],
        &[],
        |s| {
            place(s, POS, TUNNEL);
            s.container(POS, TUNNEL, 1);
            s.whole_transactions = true;
            let (axis, shape) = (
                create_engine::kinetics::Axis::Z,
                create_engine::tunnel::Shape::Straight,
            );
            let slot = create_engine::tunnel::filter_slot(axis, shape, Dir::North).unwrap();
            filter_slot(s, Dir::North, slot, LOGISTICS, || {
                with_world(|w| w.dims[0].tunnel_filters.contains_key(&(POS, Dir::North))).unwrap()
            });
            // `BrassTunnelBlock.useWithoutItem`: the stacks it holds go to who clicks a side
            // without a slot.
            for uuid in [PLAYER, FAKE] {
                with_world(|w| {
                    w.dims[0].brass.entry(POS).or_default().stack = Some((COAL.to_owned(), 5));
                });
                assert!(
                    s.click(uuid, None, middle(Dir::East), LOGISTICS)
                        .consumes_action()
                );
                assert_eq!(s.carried(uuid), coal(5));
                assert!(with_world(|w| w.dims[0].brass[&POS].stack.is_none()).unwrap());
            }
        },
    );
}

#[test]
fn a_redstone_link_s_frequency() {
    const LINK: &str = "create:redstone_link[facing=up,powered=false,receiver=false]";
    run(
        "glue::deployer_clicks::a_redstone_link_s_frequency",
        &[(LINK, 0)],
        &[],
        |s| {
            place(s, POS, LINK);
            s.clip = Some(crate::platform::ClipOutcome::Miss);
            let key = || with_world(|w| w.dims[0].links.links[&POS].key.clone()).unwrap();
            let held = s.stack(COAL, 2);
            s.click(PLAYER, Some(&held), middle(Dir::Up), REDSTONE);
            assert_eq!(key(), Default::default());
            let first = create_engine::link::slot_offset(Dir::Up, true);
            let on = at(Dir::Up, first);
            assert!(s.click(PLAYER, Some(&held), on, REDSTONE).consumes_action());
            assert_eq!(key(), (COAL.to_owned(), String::new()));
            s.click(PLAYER, None, on, REDSTONE);
            assert_eq!(key(), Default::default());
            // `LinkHandler.onBlockActivated` picks the slot for a fake player.
            assert!(
                s.click(FAKE, Some(&held), middle(Dir::Up), REDSTONE)
                    .consumes_action()
            );
            assert_eq!(key(), (String::new(), COAL.to_owned()));
            assert_eq!(s.carried(FAKE), coal(2));
        },
    );
}

#[test]
fn a_pulse_repeater_and_a_latch() {
    const REPEATER: &str =
        "create:pulse_repeater[facing=north,inverted=false,powered=false,powering=false]";
    const INVERTED: &str =
        "create:pulse_repeater[facing=north,inverted=true,powered=false,powering=false]";
    const LATCH: &str = "create:powered_toggle_latch[facing=north,powered=false,powering=false]";
    const ON: &str = "create:powered_toggle_latch[facing=north,powered=false,powering=true]";
    run(
        "glue::deployer_clicks::a_pulse_repeater_and_a_latch",
        &[(REPEATER, 0), (INVERTED, 1), (LATCH, 0), (ON, 1)],
        &[],
        |s| {
            let held = s.stack(COAL, 2);
            for (off, on, point) in [
                (REPEATER, INVERTED, middle(Dir::Up)),
                // On its value box a player's press is held for the board.
                (REPEATER, INVERTED, at(Dir::Up, create_engine::diode::SLOT)),
                (LATCH, ON, middle(Dir::Up)),
            ] {
                for uuid in [FAKE, PLAYER] {
                    place(s, POS, off);
                    assert!(
                        s.click(uuid, Some(&held), point, REDSTONE)
                            .consumes_action()
                    );
                    let turned = uuid == FAKE || point == middle(Dir::Up);
                    let want = s.state(if turned { on } else { off });
                    assert_eq!(s.level().block_state(POS), Some(want), "{off} {uuid:x}");
                    assert_eq!(s.carried(uuid), coal(2));
                }
            }
        },
    );
}

#[test]
fn an_assembler_s_rail() {
    const POWERED: &str = "create:cart_assembler[backwards=false,powered=false,rail_type=powered_rail,shape=north_south]";
    const PLAIN: &str = crate::glue::trains::test_server::ASSEMBLER_NORTH_SOUTH;
    run(
        "glue::deployer_clicks::an_assembler_s_rail",
        &[(POWERED, 4)],
        &["minecraft:rail", "minecraft:powered_rail"],
        |s| {
            let uses: &[BlockUse] = &[crate::glue::trains::carts::swap_rail];
            let rails = s.stack("minecraft:rail", 2);
            for (uuid, point) in [
                (PLAYER, at(Dir::North, [0.02, 0.02, 0.0])),
                (FAKE, at(Dir::North, [0.02, 0.02, 0.0])),
                // On its value box too (`ScrollValueBehaviour.onShortInteract`).
                (FAKE, middle(Dir::North)),
                (FAKE, middle(Dir::Up)),
            ] {
                place(s, POS, POWERED);
                let r = s.click(uuid, Some(&rails), point, uses);
                assert!(r.consumes_action(), "{r:?} {uuid:x} {point:?}");
                assert_eq!(s.level().block_state(POS), Some(s.state(PLAIN)));
                assert_eq!(
                    s.carried(uuid),
                    [
                        ("minecraft:rail".to_owned(), 1),
                        ("minecraft:powered_rail".to_owned(), 1)
                    ]
                );
                s.empty(uuid);
            }
        },
    );
}

#[test]
fn value_boxes_take_a_deployer_s_click() {
    const MOTOR: &str = crate::glue::trains::test_server::MOTOR;
    const BEARING: &str = crate::glue::trains::test_server::BEARING_UP;
    run(
        "glue::deployer_clicks::value_boxes_take_a_deployer_s_click",
        &[],
        &[],
        |s| {
            let held = s.stack(COAL, 2);
            place(s, POS, MOTOR);
            // Nothing follows on the motor's box; its other sides have none.
            assert!(
                s.click(FAKE, Some(&held), middle(Dir::Up), &[])
                    .consumes_action()
            );
            assert!(
                !s.click(FAKE, Some(&held), middle(Dir::West), &[])
                    .consumes_action()
            );
            assert_eq!(s.carried(FAKE), coal(2));
            // A bearing's box runs its `useItemOn`: an empty hand assembles it.
            place(s, POS, BEARING);
            for (uuid, checked) in [(FAKE, true), (PLAYER, false)] {
                with_world(|w| w.dims[0].bearing_checks.clear());
                s.click(uuid, None, middle(Dir::North), &[]);
                let now = with_world(|w| w.dims[0].bearing_checks.contains(&POS)).unwrap();
                assert_eq!(now, checked);
            }
        },
    );
}

#[test]
fn a_nixie_tube_s_text() {
    const NIXIE: &str = "create:nixie_tube[face=floor,facing=north,waterlogged=false]";
    run(
        "glue::deployer_clicks::a_nixie_tube_s_text",
        &[(NIXIE, 0)],
        &[],
        |s| {
            place(s, POS, NIXIE);
            let uses: &[BlockUse] = &[|h, _, c| crate::glue::display::use_nixie(h, c, c.stack)];
            for uuid in [PLAYER, FAKE] {
                with_world(|w| {
                    let tubes = &mut w.dims[0].displays.nixies;
                    tubes.entry(POS).or_default().display_custom_text("7", 0);
                });
                assert!(s.click(uuid, None, middle(Dir::Up), uses).consumes_action());
                let text = with_world(|w| w.dims[0].displays.nixies[&POS].custom.clone());
                assert_eq!(text, Some(None));
            }
        },
    );
}

/// `BasinBlock.useItemOn`: a sponge drains every tank of a basin with one click and stays dry; on
/// an empty basin the click goes on to the item.
#[test]
fn a_sponge_drains_a_basin() {
    const BASIN: &str = "create:basin[facing=down]";
    const SPONGE: &str = "minecraft:sponge";
    run(
        "glue::deployer_clicks::a_sponge_drains_a_basin",
        &[(BASIN, 0)],
        &[SPONGE],
        |s| {
            use create_engine::{basin::Tanks, tank::Fluid};
            place(s, POS, BASIN);
            let sponge = s.stack(SPONGE, 2);
            let full = Tanks {
                input: [Some((Fluid::Water, 1000)), Some((Fluid::Lava, 250))],
                output: [None, Some((Fluid::Water, 10))],
            };
            let tanks = || with_world(|w| w.dims[0].basin_fluids.get(&POS).copied()).flatten();
            for uuid in [PLAYER, FAKE] {
                with_world(|w| w.set_basin_fluids(0, POS, full));
                let top = middle(Dir::Up);
                assert!(s.click(uuid, Some(&sponge), top, &[]).consumes_action());
                assert_eq!(tanks(), None);
                assert_eq!(s.carried(uuid), [(SPONGE.to_owned(), 2)]);
                assert!(!s.click(uuid, Some(&sponge), top, &[]).consumes_action());
            }
        },
    );
}

/// `ControlsSlot` has no inactive side: a deployer's click sets what the controls switch, and
/// never turns them.
#[test]
fn contraption_controls_take_a_deployer_s_item() {
    const STATE: &str =
        "create:contraption_controls[facing=north,open=false,virtual=false,waterlogged=false]";
    run(
        "glue::deployer_clicks::contraption_controls_take_a_deployer_s_item",
        &[(STATE, 1)],
        &[],
        |s| {
            place(s, POS, STATE);
            let uses: &[BlockUse] = &[crate::glue::contraptions::actors::click_mounted];
            let controls = || {
                with_world(|w| {
                    let c = w.dims[0].controls.get(&POS).cloned().unwrap_or_default();
                    (c.filter, c.disabled)
                })
                .unwrap()
            };
            let wrench = s.stack(WRENCH, 1);
            let off = at(Dir::Up, [0.05, 1.0, 0.95]);
            let before = controls();
            for held in [None, Some(&wrench)] {
                assert!(s.click(FAKE, held, off, uses).consumes_action());
                assert_eq!(controls(), before);
            }
            s.click(PLAYER, None, off, uses);
            assert_ne!(controls(), before);
        },
    );
}

/// `SeatBlock.useItemOn` passes a fake player's click; `ElevatorContactBlock.useItemOn` takes
/// it, and only a client opens the screen.
#[test]
fn a_seat_and_an_elevator_contact() {
    const SEAT: &str = "create:white_seat[waterlogged=false]";
    const RED: &str = "create:red_seat[waterlogged=false]";
    const CONTACT: &str =
        "create:elevator_contact[calling=false,facing=north,powered=false,powering=false]";
    run(
        "glue::deployer_clicks::a_seat_and_an_elevator_contact",
        &[(SEAT, 0), (RED, 0), (CONTACT, 0)],
        &["minecraft:red_dye"],
        |s| {
            let seat: &[BlockUse] = &[|h, _, c| crate::glue::contraptions::seats::use_seat(h, c)];
            let dye = s.stack("minecraft:red_dye", 2);
            place(s, POS, SEAT);
            for held in [None, Some(&dye)] {
                assert!(!s.click(FAKE, held, middle(Dir::Up), seat).consumes_action());
                assert_eq!(s.level().block_state(POS), Some(s.state(SEAT)));
            }
            assert!(
                s.click(PLAYER, Some(&dye), middle(Dir::Up), seat)
                    .consumes_action()
            );
            assert_eq!(s.level().block_state(POS), Some(s.state(RED)));
            place(s, POS, CONTACT);
            let contact: &[BlockUse] = &[crate::glue::contraptions::lifts::use_contact];
            let coal = s.stack(COAL, 2);
            assert!(
                s.click(FAKE, Some(&coal), middle(Dir::North), contact)
                    .consumes_action()
            );
        },
    );
}

/// `ClipboardValueSettingsHandler.rightClickToCopy`.
#[test]
fn a_deployer_s_clipboard_copies_a_block_s_settings() {
    const CHUTE: &str = "create:smart_chute[powered=false]";
    run(
        "glue::deployer_clicks::a_deployer_s_clipboard_copies_a_block_s_settings",
        &[(CHUTE, 0)],
        &[],
        |s| {
            place(s, POS, CHUTE);
            let held = s.stack(COAL, 1);
            s.click(FAKE, Some(&held), middle(Dir::North), LOGISTICS);
            let clipboard = s.stack("create:clipboard", 1);
            let mut copies = Vec::new();
            for uuid in [PLAYER, FAKE] {
                assert!(
                    s.click(uuid, Some(&clipboard), middle(Dir::North), LOGISTICS)
                        .consumes_action()
                );
                let player = crate::glue::player_of(s, uuid).unwrap();
                let now = crate::glue::items::held(s, player, crate::platform::Hand::Main);
                assert_ne!(now.as_ref(), Some(&clipboard));
                copies.push(now);
            }
            assert_eq!(copies[0], copies[1]);
        },
    );
}

#[test]
fn a_display_board_takes_a_dye() {
    const BOARD: &str = "create:display_board[down=false,facing=north,up=false,waterlogged=false]";
    run(
        "glue::deployer_clicks::a_display_board_takes_a_dye",
        &[(BOARD, 0)],
        &["minecraft:red_dye"],
        |s| {
            place(s, POS, BOARD);
            let uses: &[BlockUse] = &[|h, _, c| crate::glue::display::use_board(h, c)];
            let dye = s.stack("minecraft:red_dye", 2);
            for uuid in [PLAYER, FAKE] {
                with_world(|w| {
                    let boards = &mut w.dims[0].displays.boards;
                    let board = create_engine::display::Board {
                        controller: true,
                        ..Default::default()
                    };
                    boards.insert(POS, board);
                });
                s.click(uuid, Some(&dye), middle(Dir::North), uses);
                let colours = with_world(|w| w.dims[0].displays.boards[&POS].colour.clone());
                assert_eq!(colours.unwrap(), [None, Some(14)]);
                assert_eq!(s.carried(uuid), [("minecraft:red_dye".to_owned(), 2)]);
            }
        },
    );
}

#[test]
fn a_station_and_its_assembling_track() {
    use crate::glue::trains::assembly;
    use create_engine::network::Place;
    const STATION: &str = "create:track_station";
    const TRACK: &str = "create:track[shape=xo,turn=false,waterlogged=false]";
    const BOGEY: &str = "create:small_bogey[axis=x,waterlogged=false]";
    run(
        "glue::deployer_clicks::a_station_and_its_assembling_track",
        &[(STATION, 0), (TRACK, 0), (BOGEY, 0)],
        &["create:railway_casing"],
        |s| {
            let station = [0, 64, 3];
            place(s, station, STATION);
            for x in -1..4 {
                place(s, [x, 64, 0], TRACK);
            }
            crate::glue::trains::railway::railway_ready();
            with_world(|w| {
                let at = Place {
                    dim: 0,
                    pos: station,
                };
                let target = create_engine::network::Target {
                    track: [-1, 64, 0],
                    front: true,
                    bezier: None,
                };
                w.railway.net.bound.insert(at, target);
                w.railway.assembling.insert(at, [1, 0, 0]);
            });
            let up = [0, 65, 0];
            let track: &[BlockUse] = &[|h, _, c| assembly::click_track(h, c)];
            let casing = s.stack("create:railway_casing", 2);
            for uuid in [PLAYER, FAKE] {
                clear(s, up);
                let held = s.stack(COAL, 2);
                assert!(
                    !s.click(uuid, Some(&held), middle(Dir::Up), track)
                        .consumes_action()
                );
                assert!(
                    s.click(uuid, Some(&casing), middle(Dir::Up), track)
                        .consumes_action()
                );
                assert_eq!(s.level().block_state(up), Some(s.state(BOGEY)));
                assert_eq!(s.carried(uuid), [("create:railway_casing".to_owned(), 1)]);
            }
            let uses: &[BlockUse] = &[|h, _, c| assembly::click_station(h, c)];
            let held = s.stack(COAL, 2);
            let at = (station, Dir::Up, [0.5, 65.0, 3.5]);
            assert!(s.click(FAKE, Some(&held), at, uses).consumes_action());
            assert_eq!(s.carried(FAKE), coal(2));
        },
    );
}

/// `FilteringBehaviour.write` to the client: the filters the world holds for a track observer and
/// contraption controls are in their block entities' data as they are set and cleared.
#[test]
fn a_held_filter_is_shown() {
    const OBSERVER: &str = "create:track_observer[powered=false,waterlogged=false]";
    const CONTROLS: &str =
        "create:contraption_controls[facing=north,open=false,virtual=false,waterlogged=false]";
    const AT: [i32; 3] = [POS[0] + 2, POS[1], POS[2]];
    run(
        "glue::deployer_clicks::a_held_filter_is_shown",
        &[(OBSERVER, 0), (CONTROLS, 1)],
        &[],
        |s| {
            for (pos, name) in [(POS, OBSERVER), (AT, CONTROLS)] {
                place(s, pos, name);
                s.fake.level.block_entity(pos);
                s.entity_data.insert(pos, Default::default());
            }
            let shown = |s: &TestServer, pos| {
                let key = crate::glue::logistics::FILTER_SHOWN.into();
                match s.entity_data[&pos].get(&key) {
                    Some(crate::platform::Tag::String(id)) => {
                        Some(id.to_string_lossy().to_string())
                    }
                    _ => None,
                }
            };
            let uses: &[BlockUse] = &[|h, _, c| crate::glue::trains::railway::use_observer(h, c)];
            let slot = at(Dir::Up, [0.5, 15.5 / 16.0, 0.5]);
            let held = s.stack(COAL, 2);
            s.click(PLAYER, Some(&held), slot, uses);
            assert_eq!(shown(s, POS).as_deref(), Some(COAL));
            s.click(PLAYER, None, slot, uses);
            assert_eq!(shown(s, POS).as_deref(), Some(""));

            with_world(|w| {
                let drill = Some("create:mechanical_drill".into());
                w.dims[0].controls.entry(AT).or_default().filter = drill;
            });
            crate::glue::logistics::show_held_filter(&mut s.level(), AT);
            assert_eq!(shown(s, AT).as_deref(), Some("create:mechanical_drill"));
        },
    );
}

/// Data copied from a block with a filter (`/clone`, a structure, pick-block) shows the filter the
/// world holds for the copy, not the one it came with.
#[test]
fn a_copied_filter_shows_the_held_one() {
    use crate::platform::Tag;
    const OBSERVER: &str = "create:track_observer[powered=false,waterlogged=false]";
    const CONTROLS: &str =
        "create:contraption_controls[facing=north,open=false,virtual=false,waterlogged=false]";
    const ROLLER: &str = crate::glue::trains::test_server::ROLLER;
    let at = |dx| [POS[0] + dx, POS[1], POS[2]];
    run(
        "glue::deployer_clicks::a_copied_filter_shows_the_held_one",
        &[(OBSERVER, 0), (CONTROLS, 1), (ROLLER, 2)],
        &[],
        |s| {
            let key = crate::glue::logistics::FILTER_SHOWN;
            let copied = Tag::String("minecraft:cobblestone".into());
            for (dx, name) in [(0, OBSERVER), (2, CONTROLS), (4, ROLLER)] {
                place(s, at(dx), name);
                s.fake.level.block_entity(at(dx));
                let data = [(key.into(), copied.clone())].into();
                s.entity_data.insert(at(dx), data);
            }
            with_world(|w| {
                let drill = Some("create:mechanical_drill".into());
                w.dims[0].controls.entry(at(2)).or_default().filter = drill;
            });
            let level = s.level().level;
            for (dx, block) in [
                (0, create_engine::Block::TrackObserver),
                (2, create_engine::Block::ContraptionControls),
                (4, create_engine::Block::MechanicalRoller),
            ] {
                crate::glue::entity_data::loaded_held(level, at(dx), block);
            }
            crate::glue::entity_data::loaded_held(level, at(6), create_engine::Block::Depot);
            assert_eq!(
                crate::glue::entity_data::pending_columns(&s.level()),
                [[0, 0]]
            );
            crate::glue::entity_data::load(&mut s.level(), [0, 0], false);
            let shown = |s: &TestServer, dx| match s.entity_data[&at(dx)].get(&key.into()) {
                Some(Tag::String(id)) => id.to_string_lossy().to_string(),
                other => panic!("{other:?}"),
            };
            assert_eq!(shown(s, 0), "");
            assert_eq!(shown(s, 2), "create:mechanical_drill");
            assert_eq!(shown(s, 4), "");
            assert!(crate::glue::entity_data::pending_columns(&s.level()).is_empty());
        },
    );
}

/// An older version's save, or data placed with a block, shows the filter a content observer,
/// threshold switch or creative crate keeps in it once the data is read.
#[test]
fn saved_filters_are_shown_once_read() {
    use crate::platform::{Compound, Tag};
    const OBSERVER: &str = "create:content_observer[facing=north,powered=false,target=wall]";
    const CRATE: &str = "create:creative_crate";
    let at = |dx| [POS[0] + dx, POS[1], POS[2]];
    run(
        "glue::deployer_clicks::saved_filters_are_shown_once_read",
        &[(OBSERVER, 0), (CRATE, 0)],
        &["minecraft:diamond"],
        |s| {
            let key = crate::glue::logistics::FILTER_SHOWN;
            let diamond = Tag::String("minecraft:diamond".into());
            let filter = Compound::from([
                ("id".into(), diamond.clone()),
                ("count".into(), Tag::Int(1)),
            ]);
            for (dx, name, block, data) in [
                (
                    0,
                    OBSERVER,
                    create_engine::Block::ContentObserver,
                    ("Filter", Tag::Compound(filter)),
                ),
                (
                    2,
                    CRATE,
                    create_engine::Block::CreativeCrate,
                    ("Supply", diamond.clone()),
                ),
            ] {
                place(s, at(dx), name);
                s.fake.level.block_entity(at(dx));
                s.entity_data.insert(at(dx), Compound::new());
                let data = Compound::from([(data.0.into(), data.1)]);
                crate::glue::entity_data::merged(&s.level(), at(dx), block, &data);
            }
            crate::glue::entity_data::load(&mut s.level(), [0, 0], false);
            for dx in [0, 2] {
                assert_eq!(
                    s.entity_data[&at(dx)].get(&key.into()),
                    Some(&diamond),
                    "{dx}"
                );
            }
        },
    );
}
