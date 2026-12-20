use super::*;
use crate::glue::trains::test_server::{TestServer, isolated_assembly};
use crate::glue::world::with_test_world;
use crate::platform::{BlockEntityTypeKey, BlockHit, Compound, Hand, ItemStack, Registrar, Tag};
use std::sync::{Mutex, OnceLock};

const PLAYER: u128 = 0x5E77;

fn block_click<'a>(
    pos: [i32; 3],
    face: [i32; 3],
    point: [f64; 3],
    player: u128,
    stack: Option<&'a ItemStack>,
) -> crate::platform::BlockClick<'a> {
    crate::platform::__private::parts_installation::block_click(
        crate::platform::LogicalSide::Server,
        crate::platform::LevelDimension::Overworld,
        pos,
        BlockHit::new(point, face, false),
        Hand::Main,
        stack,
        (player, 0),
    )
}

#[test]
fn scroll_value_round_trip_callbacks_and_clamping() {
    isolated_assembly(
        "glue::interaction::addon_settings::tests::scroll_value_round_trip_callbacks_and_clamping",
        || {
            const STATE: &str = "setprobe:gauge";
            static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
            static CHANGES: Mutex<Vec<(i32, i32)>> = Mutex::new(Vec::new());

            fn changed(ctx: &mut ValueChange<'_>) {
                let value = ctx.new_value();
                let old = ctx.old_value();
                let level = ctx.level();
                let pos = ctx.pos();
                assert_eq!(get_value(ctx.host(), level, pos), Some(value));
                CHANGES.lock().unwrap().push((old, value));
                if let Some(entity) = ctx.host_mut().block_entity(level, pos) {
                    let mut data = Compound::new();
                    data.insert("CallbackSaw".into(), Tag::Int(value));
                    let _ = entity.merge_data_quiet(ctx.host_mut(), data);
                }
            }

            fn setup(r: &mut dyn Registrar) {
                r.block_key("setprobe:gauge");
                let kind = r
                    .block_entity_type("setprobe:gauge")
                    .blocks(&["setprobe:gauge"])
                    .build();
                let _ = KIND.set(kind);
                register_scroll_value(
                    "setprobe:gauge",
                    ScrollValueSpec::new("Price", 0, 100, 10, 5).with_on_change(changed),
                )
                .unwrap();
            }

            let (mut s, world) = TestServer::with_extra_states(&[], &[(STATE, 0)], setup);
            let pos = [2, 65, 2];
            let kind = *KIND.get().unwrap();
            with_test_world(world, || {
                s.with_entity(pos, STATE, kind, Compound::new());
                s.join(PLAYER);
                CHANGES.lock().unwrap().clear();
                {
                    let lv = TestServer::level(&mut s);
                    let level = lv.level;
                    assert_eq!(get_value(&*lv.host, level, pos), Some(10));
                    assert_eq!(set_value(&mut *lv.host, level, pos, 17), Ok(15));
                    assert_eq!(CHANGES.lock().unwrap().as_slice(), &[(10, 15)]);
                    let data = lv
                        .host
                        .block_entity(level, pos)
                        .and_then(|e| e.data(&*lv.host))
                        .unwrap();
                    assert_eq!(data.get(&"ScrollValue".into()), Some(&Tag::Int(15)));
                    assert_eq!(data.get(&"CallbackSaw".into()), Some(&Tag::Int(15)));

                    // Already at the clamped step: no write and no callback.
                    CHANGES.lock().unwrap().clear();
                    assert_eq!(set_value(&mut *lv.host, level, pos, 16), Ok(15));
                    assert!(CHANGES.lock().unwrap().is_empty());
                    assert_eq!(set_value(&mut *lv.host, level, pos, 250), Ok(100));
                    assert_eq!(set_value(&mut *lv.host, level, pos, -20), Ok(0));
                    assert_eq!(CHANGES.lock().unwrap().as_slice(), &[(15, 100), (100, 0)]);
                }
                // A non-numeric stored tag reads as clamped 0, as Java's getInt does.
                s.remove_entity(pos);
                s.with_entity(
                    pos,
                    STATE,
                    kind,
                    Compound::from([("ScrollValue".into(), Tag::String("oops".into()))]),
                );
                {
                    let lv = TestServer::level(&mut s);
                    assert_eq!(get_value(&*lv.host, lv.level, pos), Some(0));
                }
                // No block entity: no value and writes refuse.
                s.remove_entity(pos);
                let level = s.fake.level.level();
                assert_eq!(get_value(&s, level, pos), None);
                assert_eq!(
                    set_value(&mut s, level, pos, 5),
                    Err(SettingsError::Unavailable)
                );
            });
        },
    );
}

#[test]
fn value_box_hit_active_wrench_side_placement_and_short_interact() {
    isolated_assembly(
        "glue::interaction::addon_settings::tests::value_box_hit_active_wrench_side_placement_and_short_interact",
        || {
            const ON: &str = "setprobe:panel[lit=true]";
            const OFF: &str = "setprobe:panel[lit=false]";
            static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
            static SHORT: Mutex<Vec<(i32, bool)>> = Mutex::new(Vec::new());

            fn lit_only(query: &ValueQuery<'_>) -> bool {
                query.property("lit") == Some("true")
            }
            fn horizontal_only(side: Direction, query: &ValueQuery<'_>) -> bool {
                query.property("lit") == Some("true")
                    && !matches!(side, Direction::Up | Direction::Down)
            }
            fn short(ctx: &mut ShortInteract<'_>) {
                let value = ctx.value();
                let wrench = ctx.holding_wrench();
                SHORT.lock().unwrap().push((value, wrench));
                let level = ctx.level();
                let pos = ctx.pos();
                assert_eq!(set_value(ctx.host_mut(), level, pos, 8), Ok(8));
            }

            fn setup(r: &mut dyn Registrar) {
                r.block_key("setprobe:panel");
                let kind = r
                    .block_entity_type("setprobe:panel")
                    .blocks(&["setprobe:panel"])
                    .build();
                let _ = KIND.set(kind);
                let placement = ValueBoxPlacement::centred()
                    .with_south_offset([0.5, 0.5, 15.5 / 16.0])
                    .with_scale(0.4)
                    .with_side_active(horizontal_only);
                register_scroll_value(
                    "setprobe:panel",
                    ScrollValueSpec::new("Panel", 0, 20, 4, 2)
                        .with_requires_wrench(true)
                        .with_placement(placement)
                        .with_active(lit_only)
                        .with_on_short_interact(short),
                )
                .unwrap();
            }

            let (mut s, world) = TestServer::with_extra_states(&[], &[(ON, 0), (OFF, 1)], setup);
            let pos = [4, 64, 4];
            let kind = *KIND.get().unwrap();
            with_test_world(world, || {
                let data = Compound::from([("ScrollValue".into(), Tag::Int(6))]);
                s.with_entity(pos, ON, kind, data);
                s.join(PLAYER);
                SHORT.lock().unwrap().clear();
                {
                    let lv = TestServer::level(&mut s);
                    let host: &dyn Host = &*lv.host;
                    let level = lv.level;
                    let hit = [0.5, 0.5, 1.0];
                    assert!(server_box_hit(
                        host,
                        level,
                        pos,
                        Dir::South,
                        true,
                        Some([0.6, 0.5, 1.0])
                    ));
                    assert!(!server_box_hit(
                        host,
                        level,
                        pos,
                        Dir::South,
                        true,
                        Some([0.8, 0.5, 1.0])
                    ));
                    assert!(server_box_hit(host, level, pos, Dir::South, true, None));
                    // East is horizontal and active: its slot is turned.
                    let east =
                        create_engine::board::sided_offset([0.5, 0.5, 15.5 / 16.0], Dir::East);
                    assert!(server_box_hit(
                        host,
                        level,
                        pos,
                        Dir::East,
                        true,
                        Some(east)
                    ));
                    // No wrench.
                    assert!(!server_box_hit(
                        host,
                        level,
                        pos,
                        Dir::South,
                        false,
                        Some(hit)
                    ));
                    // Up is not an active side.
                    assert!(!server_box_hit(host, level, pos, Dir::Up, true, None));
                }
                // Inactive state.
                s.place(pos, OFF);
                {
                    let lv = TestServer::level(&mut s);
                    let host: &dyn Host = &*lv.host;
                    assert!(!server_box_hit(host, lv.level, pos, Dir::South, true, None));
                    let mut lv = TestServer::level(&mut s);
                    let player = lv.host.player(PLAYER).unwrap();
                    assert_eq!(settings_at(&mut lv, player, pos, None, None, false), None);
                }
                s.place(pos, ON);

                // Pick column 5 (value 10) from 6; feedback sounds play once.
                s.sounds.clear();
                {
                    let mut lv = TestServer::level(&mut s);
                    let player = lv.host.player(PLAYER).unwrap();
                    assert_eq!(
                        settings_at(
                            &mut lv,
                            player,
                            pos,
                            Some(Settings { row: 0, value: 5 }),
                            None,
                            false
                        ),
                        Some(10)
                    );
                }
                assert_eq!(
                    s.sounds,
                    [
                        "minecraft:entity.item_frame.add_item",
                        "minecraft:block.note_block.iron_xylophone"
                    ]
                );
                s.sounds.clear();
                {
                    let mut lv = TestServer::level(&mut s);
                    let player = lv.host.player(PLAYER).unwrap();
                    // Same column: no change and no sound.
                    assert_eq!(
                        settings_at(
                            &mut lv,
                            player,
                            pos,
                            Some(Settings { row: 0, value: 5 }),
                            None,
                            false
                        ),
                        Some(10)
                    );
                    assert_eq!(
                        settings_at(&mut lv, player, pos, None, None, false),
                        Some(10)
                    );
                }
                assert!(s.sounds.is_empty());

                // Real short click runs the callback, which updates the value.
                {
                    let mut lv = TestServer::level(&mut s);
                    let player = lv.host.player(PLAYER).unwrap();
                    assert_eq!(
                        settings_at(&mut lv, player, pos, None, Some(true), false),
                        Some(8)
                    );
                }
                assert_eq!(SHORT.lock().unwrap().as_slice(), &[(10, true)]);

                // A fake player's short click runs the callback too.
                {
                    let mut lv = TestServer::level(&mut s);
                    let player = lv.host.player(PLAYER).unwrap();
                    let state = lv.block_state(pos).unwrap();
                    let click = block_click(pos, [0, 0, 1], [4.5, 64.5, 4.75], PLAYER, None);
                    fake_short_interact(&mut lv, player, pos, state, false, &click);
                }
                assert_eq!(SHORT.lock().unwrap().as_slice(), &[(10, true), (8, false)]);
            });
        },
    );
}

#[test]
fn fake_short_click_without_callback_runs_the_blocks_own_use() {
    isolated_assembly(
        "glue::interaction::addon_settings::tests::fake_short_click_without_callback_runs_the_blocks_own_use",
        || {
            const PLAIN: &str = "setprobe:plain";
            static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
            fn setup(r: &mut dyn Registrar) {
                r.block_key(PLAIN);
                let kind = r
                    .block_entity_type("setprobe:plain")
                    .blocks(&["setprobe:plain"])
                    .build();
                let _ = KIND.set(kind);
                register_scroll_value(PLAIN, ScrollValueSpec::new("Plain", 0, 4, 2, 1)).unwrap();
            }
            let (mut s, world) = TestServer::with_extra_states(&[], &[(PLAIN, 0)], setup);
            let pos = [1, 65, 1];
            let kind = *KIND.get().unwrap();
            with_test_world(world, || {
                s.with_entity(pos, PLAIN, kind, Compound::new());
                s.join(PLAYER);
                let mut called = false;
                {
                    let mut lv = TestServer::level(&mut s);
                    let player = lv.host.player(PLAYER).unwrap();
                    let state = lv.block_state(pos).unwrap();
                    let click = block_click(pos, [0, 0, 1], [1.5, 65.5, 1.75], PLAYER, None);
                    fake_short_interact_with(
                        &mut lv,
                        player,
                        pos,
                        state,
                        false,
                        &mut |_host, used| {
                            called = used == state;
                        },
                    );
                    // The public path reaches the same dispatch without a callback.
                    fake_short_interact(&mut lv, player, pos, state, false, &click);
                }
                assert!(called);
            });
        },
    );
}

#[test]
fn settings_registration_refuses_aliases_and_other_addon_roles_both_ways() {
    isolated_assembly(
        "glue::interaction::addon_settings::tests::settings_registration_refuses_aliases_and_other_addon_roles_both_ways",
        || {
            fn setup(r: &mut dyn Registrar) {
                use crate::api::blocks::{ActsAsError, acts_as};
                use crate::api::kinetics::{RegisterPartError, register_part};
                use crate::api::links::RegisterLinkError;
                crate::glue::kinetics::register_kinetics(r);
                for id in [
                    "setprobe:alias_first",
                    "setprobe:settings_first",
                    "setprobe:kinetic",
                    "setprobe:linked",
                ] {
                    r.block_key(id);
                }
                let kind =
                    |r: &mut dyn Registrar, id: &str| r.block_entity_type(id).blocks(&[id]).build();
                let alias_first = kind(r, "setprobe:alias_first");
                let settings_first = kind(r, "setprobe:settings_first");
                let kinetic = kind(r, "setprobe:kinetic");
                let linked = kind(r, "setprobe:linked");

                // An acts_as block refuses settings, both before and after routing.
                assert_eq!(
                    acts_as(r, "setprobe:alias_first", &alias_first, "create:shaft"),
                    Ok(())
                );
                assert_eq!(
                    register_scroll_value(
                        "setprobe:alias_first",
                        ScrollValueSpec::new("A", 0, 4, 0, 1)
                    ),
                    Err(SettingsError::ActsAsCreate {
                        id: "setprobe:alias_first".into()
                    })
                );
                assert_eq!(
                    register_scroll_value(
                        "setprobe:settings_first",
                        ScrollValueSpec::new("A", 0, 4, 0, 1)
                    ),
                    Ok(())
                );
                assert_eq!(
                    acts_as(
                        r,
                        "setprobe:settings_first",
                        &settings_first,
                        "create:shaft"
                    ),
                    Err(ActsAsError::AlreadyRegistered {
                        block: "setprobe:settings_first".into()
                    })
                );

                // Another role refuses settings; settings refuse another role.
                assert_eq!(
                    register_part(r, "setprobe:kinetic", &kinetic, |_| None),
                    Ok(())
                );
                assert_eq!(
                    register_scroll_value(
                        "setprobe:kinetic",
                        ScrollValueSpec::new("A", 0, 4, 0, 1)
                    ),
                    Err(SettingsError::ConflictingRole {
                        id: "setprobe:kinetic".into()
                    })
                );
                assert_eq!(
                    crate::api::links::register_link(r, "setprobe:linked", &linked, |_| None),
                    Ok(())
                );
                assert_eq!(
                    register_scroll_value("setprobe:linked", ScrollValueSpec::new("A", 0, 4, 0, 1)),
                    Err(SettingsError::ConflictingRole {
                        id: "setprobe:linked".into()
                    })
                );
                assert_eq!(
                    register_scroll_value(
                        "setprobe:alias_first",
                        ScrollValueSpec::new("A", 0, 4, 0, 1)
                    ),
                    Err(SettingsError::ActsAsCreate {
                        id: "setprobe:alias_first".into()
                    })
                );
                assert_eq!(
                    register_scroll_value(
                        "setprobe:settings_first",
                        ScrollValueSpec::new("A", 0, 4, 0, 1)
                    ),
                    Ok(())
                );
                assert_eq!(
                    register_part(r, "setprobe:settings_first", &settings_first, |_| None),
                    Err(RegisterPartError::ConflictingRole {
                        block: "setprobe:settings_first".into()
                    })
                );
                assert_eq!(
                    crate::api::links::register_link(
                        r,
                        "setprobe:settings_first",
                        &settings_first,
                        |_| None
                    ),
                    Err(RegisterLinkError::ConflictingRole {
                        block: "setprobe:settings_first".into()
                    })
                );
            }
            let (_s, _world) = TestServer::with_extra_states(&[], &[], setup);
        },
    );
}

#[test]
fn client_box_helpers_respect_side_activity_wrench_and_scale() {
    use crate::glue::interaction::hud::tests::TestClient;
    use crate::platform::BlockPos;
    use crate::platform::CrosshairTarget;

    isolated_assembly(
        "glue::interaction::addon_settings::tests::client_box_helpers_respect_side_activity_wrench_and_scale",
        || {
            const STATE: &str = "setprobe:clientbox";
            static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
            fn south_side(side: Direction, _: &ValueQuery<'_>) -> bool {
                side == Direction::South
            }
            fn active(query: &ValueQuery<'_>) -> bool {
                query.property("lit") != Some("false")
            }
            fn setup(r: &mut dyn Registrar) {
                r.block_key("setprobe:clientbox");
                let kind = r
                    .block_entity_type("setprobe:clientbox")
                    .blocks(&["setprobe:clientbox"])
                    .build();
                let _ = KIND.set(kind);
                let placement = ValueBoxPlacement::centred()
                    .with_south_offset([0.5, 0.5, 15.5 / 16.0])
                    .with_scale(0.4)
                    .with_side_active(south_side);
                register_scroll_value(
                    STATE,
                    ScrollValueSpec::new("Box", 0, 10, 4, 2)
                        .with_requires_wrench(true)
                        .with_active(active)
                        .with_placement(placement),
                )
                .unwrap();
            }
            let (mut s, world) = TestServer::with_extra_states(
                &[],
                &[
                    ("setprobe:clientbox[lit=true]", 0),
                    ("setprobe:clientbox[lit=false]", 1),
                ],
                setup,
            );
            let pos = [2, 64, 2];
            let kind = *KIND.get().unwrap();
            with_test_world(world, || {
                s.with_entity(pos, "setprobe:clientbox[lit=true]", kind, Compound::new());
                s.fake.join(3, 3);
                let player = {
                    let lv = TestServer::level(&mut s);
                    lv.host.player(3).unwrap()
                };
                let state = s.state("setprobe:clientbox[lit=true]");
                let point = [2.5, 64.5, 3.0];
                let client = TestClient {
                    server: s,
                    player,
                    head: None,
                    main_hand: None,
                    target: Some(CrosshairTarget::Block {
                        pos: BlockPos { x: 2, y: 64, z: 2 },
                        state,
                        hit: BlockHit::new(point, Dir::South.offset(), false),
                    }),
                };
                assert!(is_client_value_block(&client, pos));
                // Wrench required.
                assert!(
                    client_box_under(&client, pos, Dir::South.offset(), point, false).is_none()
                );
                assert!(client_box_under(&client, pos, Dir::South.offset(), point, true).is_some());
                // Only the south side shows it.
                assert!(
                    client_box_under(&client, pos, Dir::East.offset(), [3.0, 64.5, 2.5], true)
                        .is_none()
                );
                assert!(client_box_on_side(&client, pos, Dir::North, true).is_none());
                // Scale 0.4: hit within 0.2, not at 0.25.
                let box_ = client_box_on_side(&client, pos, Dir::South, true).unwrap();
                assert_eq!((box_.side, box_.scale), (Dir::South, 0.4));
                assert!(
                    client_box_under(&client, pos, Dir::South.offset(), [2.68, 64.5, 3.0], true)
                        .is_some()
                );
                assert!(
                    client_box_under(&client, pos, Dir::South.offset(), [2.76, 64.5, 3.0], true)
                        .is_none()
                );
                let mut client = client;
                // Inactive state: not a box.
                let inactive = client.server.state("setprobe:clientbox[lit=false]");
                client.server.place(pos, "setprobe:clientbox[lit=false]");
                client.target = Some(CrosshairTarget::Block {
                    pos: BlockPos { x: 2, y: 64, z: 2 },
                    state: inactive,
                    hit: BlockHit::new(point, Dir::South.offset(), false),
                });
                assert!(client_box_under(&client, pos, Dir::South.offset(), point, true).is_none());
            });
        },
    );
}

#[test]
fn get_and_set_refuse_unregistered_blocks() {
    isolated_assembly(
        "glue::interaction::addon_settings::tests::get_and_set_refuse_unregistered_blocks",
        || {
            let (mut s, world) = TestServer::with_extra_states(&[], &[], |_| {});
            let pos = [1, 64, 1];
            with_test_world(world, || {
                let lv = TestServer::level(&mut s);
                let level = lv.level;
                assert_eq!(get_value(&*lv.host, level, pos), None);
                assert_eq!(
                    set_value(&mut *lv.host, level, pos, 1),
                    Err(SettingsError::NotRegistered)
                );
            });
        },
    );
}
