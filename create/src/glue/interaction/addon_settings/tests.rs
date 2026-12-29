use super::*;
use crate::glue::trains::test_server::{TestServer, isolated_assembly};
use crate::glue::world::with_test_world;
use crate::platform::{BlockEntityTypeKey, BlockHit, Compound, Hand, ItemStack, Registrar, Tag};
use create_engine::board::Label;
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
                    r,
                    "setprobe:gauge",
                    &kind,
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
                    r,
                    "setprobe:panel",
                    &kind,
                    ScrollValueSpec::new("Panel", 0, 20, 4, 2)
                        .with_requires_wrench(true)
                        .with_placement(placement)
                        .with_active(lit_only)
                        .with_on_short_interact(short),
                )
                .unwrap();
            }

            let (mut s, world) = TestServer::with_extra_states_and_items(
                &[(ON, 0), (OFF, 1)],
                &["create:wrench"],
                setup,
            );
            let pos = [4, 64, 4];
            let kind = *KIND.get().unwrap();
            with_test_world(world, || {
                let data = Compound::from([("ScrollValue".into(), Tag::Int(6))]);
                s.with_entity(pos, ON, kind, data);
                s.join(PLAYER);
                s.standing.push((PLAYER, [4.5, 64.0, 6.5]));
                s.set_game_mode(PLAYER, crate::platform::GameMode::Survival);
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
                // Inactive state: no question, pick, short click or paste is taken, nothing is
                // written and no callback or sound runs.
                s.place(pos, OFF);
                s.sounds.clear();
                {
                    let lv = TestServer::level(&mut s);
                    let host: &dyn Host = &*lv.host;
                    assert!(!server_box_hit(host, lv.level, pos, Dir::South, true, None));
                    let mut lv = TestServer::level(&mut s);
                    let player = lv.host.player(PLAYER).unwrap();
                    assert_eq!(settings_at(&mut lv, player, pos, None, false), None);
                    let pick = Some(Settings { row: 0, value: 9 });
                    assert_eq!(settings_at(&mut lv, player, pos, pick, false), None);
                    assert_eq!(settings_at(&mut lv, player, pos, None, true), None);
                    let copied = Compound::from([(
                        "Settings".into(),
                        Tag::Compound(Compound::from([
                            ("Value".into(), Tag::Int(12)),
                            ("Row".into(), Tag::Int(0)),
                        ])),
                    )]);
                    assert!(!clipboard_read(&mut lv, player, pos, &copied));
                    assert_eq!(get_value(&*lv.host, lv.level, pos), Some(6));
                }
                assert!(SHORT.lock().unwrap().is_empty());
                assert!(s.sounds.is_empty());
                // A client's question about the inactive box still gets its value back, so a
                // client's predicate on the value can turn the box on.
                s.sent.clear();
                {
                    let player = TestServer::level(&mut s).host.player(PLAYER).unwrap();
                    super::super::values::value_settings_from_client(
                        &mut s,
                        player,
                        &super::super::values::encode(&pos),
                    );
                }
                let value = super::super::values::encode(&[pos[0], pos[1], pos[2], 6]);
                assert_eq!(
                    s.sent,
                    [(PLAYER, super::super::values::VALUE.to_owned(), value)]
                );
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
                            false
                        ),
                        Some(10)
                    );
                    assert_eq!(settings_at(&mut lv, player, pos, None, false), Some(10));
                }
                assert!(s.sounds.is_empty());

                // A real short click runs the callback, which updates the value. Whether a
                // wrench is held is the player's main hand on the server.
                let wrench = s.stack("create:wrench", 1);
                {
                    let mut lv = TestServer::level(&mut s);
                    let player = lv.host.player(PLAYER).unwrap();
                    assert!(items::set_held(
                        &mut *lv.host,
                        player,
                        Hand::Main,
                        Some(wrench)
                    ));
                    assert_eq!(settings_at(&mut lv, player, pos, None, true), Some(8));
                    assert!(items::set_held(&mut *lv.host, player, Hand::Main, None));
                    assert_eq!(settings_at(&mut lv, player, pos, None, true), Some(8));
                }
                assert_eq!(SHORT.lock().unwrap().as_slice(), &[(10, true), (8, false)]);
                SHORT.lock().unwrap().clear();

                // A fake player's short click runs the callback too.
                {
                    let mut lv = TestServer::level(&mut s);
                    let player = lv.host.player(PLAYER).unwrap();
                    let state = lv.block_state(pos).unwrap();
                    let click = block_click(pos, [0, 0, 1], [4.5, 64.5, 4.75], PLAYER, None);
                    fake_short_interact(&mut lv, player, pos, state, false, &click);
                }
                assert_eq!(SHORT.lock().unwrap().as_slice(), &[(8, false)]);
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
                register_scroll_value(r, PLAIN, &kind, ScrollValueSpec::new("Plain", 0, 4, 2, 1))
                    .unwrap();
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
                    "setprobe:passing",
                    "setprobe:linked",
                    "setprobe:shared_kind",
                    "setprobe:create_kind",
                ] {
                    r.block_key(id);
                }
                let kind =
                    |r: &mut dyn Registrar, id: &str| r.block_entity_type(id).blocks(&[id]).build();
                let alias_first = kind(r, "setprobe:alias_first");
                let settings_first = kind(r, "setprobe:settings_first");
                let kinetic = kind(r, "setprobe:kinetic");
                let passing = kind(r, "setprobe:passing");
                let linked = kind(r, "setprobe:linked");

                // An acts_as block refuses settings, both before and after routing.
                assert_eq!(
                    acts_as(r, "setprobe:alias_first", &alias_first, "create:shaft"),
                    Ok(())
                );
                assert_eq!(
                    register_scroll_value(
                        r,
                        "setprobe:alias_first",
                        &alias_first,
                        ScrollValueSpec::new("A", 0, 4, 0, 1)
                    ),
                    Err(SettingsError::ActsAsCreate {
                        id: "setprobe:alias_first".into()
                    })
                );
                assert_eq!(
                    register_scroll_value(
                        r,
                        "setprobe:settings_first",
                        &settings_first,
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
                    crate::api::kinetics::register_forwarder(r, "setprobe:passing", |_| [true; 3]),
                    Ok(())
                );
                assert_eq!(
                    register_scroll_value(
                        r,
                        "setprobe:passing",
                        &passing,
                        ScrollValueSpec::new("A", 0, 4, 0, 1)
                    ),
                    Err(SettingsError::ConflictingRole {
                        id: "setprobe:passing".into()
                    })
                );
                assert_eq!(
                    crate::api::kinetics::register_forwarder(r, "setprobe:settings_first", |_| {
                        [true; 3]
                    }),
                    Err(RegisterPartError::ConflictingRole {
                        block: "setprobe:settings_first".into()
                    })
                );
                assert_eq!(
                    crate::api::links::register_link(r, "setprobe:linked", &linked, |_| None),
                    Ok(())
                );
                assert_eq!(
                    register_scroll_value(
                        r,
                        "setprobe:linked",
                        &linked,
                        ScrollValueSpec::new("A", 0, 4, 0, 1)
                    ),
                    Err(SettingsError::ConflictingRole {
                        id: "setprobe:linked".into()
                    })
                );
                assert_eq!(
                    register_scroll_value(
                        r,
                        "setprobe:alias_first",
                        &alias_first,
                        ScrollValueSpec::new("A", 0, 4, 0, 1)
                    ),
                    Err(SettingsError::ActsAsCreate {
                        id: "setprobe:alias_first".into()
                    })
                );
                assert_eq!(
                    register_scroll_value(
                        r,
                        "setprobe:settings_first",
                        &settings_first,
                        ScrollValueSpec::new("A", 0, 4, 0, 1)
                    ),
                    Ok(())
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

                // Block entity types conflict too: a setting on a type with another role (or
                // Create's kinetic type) is refused, and a role on a setting's type is refused.
                assert_eq!(
                    register_scroll_value(
                        r,
                        "setprobe:shared_kind",
                        &linked,
                        ScrollValueSpec::new("A", 0, 4, 0, 1)
                    ),
                    Err(SettingsError::ConflictingRole {
                        id: "setprobe:shared_kind".into()
                    })
                );
                let create_kind = crate::glue::kinetics::kind().unwrap();
                assert_eq!(
                    register_scroll_value(
                        r,
                        "setprobe:create_kind",
                        &create_kind,
                        ScrollValueSpec::new("A", 0, 4, 0, 1)
                    ),
                    Err(SettingsError::ActsAsCreate {
                        id: "setprobe:create_kind".into()
                    })
                );
                assert_eq!(
                    crate::api::links::register_link(
                        r,
                        "setprobe:shared_kind",
                        &settings_first,
                        |_| None
                    ),
                    Err(RegisterLinkError::ConflictingRole {
                        block: "setprobe:shared_kind".into()
                    })
                );
                assert!(has_type(&settings_first));
                assert!(!has_type(&linked));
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
                    r,
                    STATE,
                    &kind,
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

#[test]
fn client_predicates_see_the_value_the_server_sent() {
    use crate::glue::interaction::hud::tests::TestClient;

    isolated_assembly(
        "glue::interaction::addon_settings::tests::client_predicates_see_the_value_the_server_sent",
        || {
            const STATE: &str = "setprobe:threshold";
            const OTHER: &str = "setprobe:other_threshold";
            static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
            static STRANGE: OnceLock<BlockEntityTypeKey> = OnceLock::new();
            fn high(query: &ValueQuery<'_>) -> bool {
                query.value >= 10
            }
            fn setup(r: &mut dyn Registrar) {
                r.block_key(STATE);
                r.block_key(OTHER);
                let kind = r.block_entity_type(STATE).blocks(&[STATE, OTHER]).build();
                let _ = KIND.set(kind);
                let strange = r.block_entity_type(OTHER).blocks(&[STATE]).build();
                let _ = STRANGE.set(strange);
                for (block, start) in [(STATE, 4), (OTHER, 6)] {
                    let spec = ScrollValueSpec::new("Threshold", 0, 20, start, 2);
                    register_scroll_value(r, block, &kind, spec.with_active(high)).unwrap();
                }
            }
            let (mut s, world) =
                TestServer::with_extra_states(&[], &[(STATE, 0), (OTHER, 0)], setup);
            let pos = [2, 64, 2];
            let kind = *KIND.get().unwrap();
            with_test_world(world, || {
                super::super::board::reset();
                // The client's copy of the block entity, as a dedicated server's update tag
                // leaves it: no `ScrollValue`, though the server stores 12.
                s.with_entity(pos, STATE, kind, Compound::new());
                s.fake.join(3, 3);
                let player = {
                    let lv = TestServer::level(&mut s);
                    lv.host.player(3).unwrap()
                };
                let client = TestClient {
                    server: s,
                    player,
                    head: None,
                    main_hand: None,
                    target: None,
                };
                let point = [2.5, 64.5, 3.0];
                let entry = board_entry(&client, pos).unwrap();
                assert_eq!(entry.title(&client), "Threshold");
                // Knowing only the default 4, the client's predicate keeps the box off.
                assert_eq!(client_value(&client, pos, &entry), 4);
                assert!(
                    client_box_under(&client, pos, Dir::South.offset(), point, false).is_none()
                );
                // The value packet carries the stored 12: the predicate sees it and the board
                // opens on its column.
                let packet = |v: i32| super::super::values::encode(&[pos[0], pos[1], pos[2], v]);
                // `clipboard_read` refuses an inactive box: the tip offers no paste there.
                let copied = [("Value".into(), Tag::Int(6)), ("Row".into(), Tag::Int(0))];
                let copied = Tag::Compound(Compound::from(copied));
                let copied = Compound::from([(entry.spec.clipboard_key.as_str().into(), copied)]);
                let pastes = |client: &TestClient| {
                    let host: &dyn Host = client;
                    let level = host.level(host.dimension()).unwrap();
                    let told = super::super::board::seen(client, pos);
                    clipboard_pastes_at(client, level, pos, told, &copied)
                };
                assert!(!pastes(&client));
                super::super::board::values_from_server(&client, &packet(12));
                assert_eq!(client_value(&client, pos, &entry), 12);
                assert!(pastes(&client));
                assert_eq!(
                    entry.pick(client_value(&client, pos, &entry)),
                    Settings { row: 0, value: 6 }
                );
                assert!(
                    client_box_under(&client, pos, Dir::South.offset(), point, false).is_some()
                );
                // A value off the spec's grid is clamped and snapped as the server would.
                super::super::board::values_from_server(&client, &packet(13));
                assert_eq!(client_value(&client, pos, &entry), 12);
                super::super::board::values_from_server(&client, &packet(8));
                assert!(
                    client_box_under(&client, pos, Dir::South.offset(), point, false).is_none()
                );
                // Another block at its place has its own value, and one whose block entity is of
                // another type has none.
                let mut client = client;
                super::super::board::values_from_server(&client, &packet(12));
                client.server.with_entity(pos, OTHER, kind, Compound::new());
                let entry = board_entry(&client, pos).unwrap();
                assert_eq!(client_value(&client, pos, &entry), 6);
                client.server.with_entity(pos, STATE, kind, Compound::new());
                super::super::board::forget(pos);
                let entry = board_entry(&client, pos).unwrap();
                assert_eq!(client_value(&client, pos, &entry), 4);
                super::super::board::values_from_server(&client, &packet(12));
                super::super::board::retain(&|_| true);
                assert_eq!(client_value(&client, pos, &entry), 12);
                client.server.set_entity_kind(pos, *STRANGE.get().unwrap());
                assert!(board_entry(&client, pos).is_none());
                assert!(
                    client_box_under(&client, pos, Dir::South.offset(), point, false).is_none()
                );
                assert!(!pastes(&client));
                super::super::board::retain(&|_| false);
                assert_eq!(super::super::board::seen(&client, pos), None);
                super::super::board::reset();
            });
        },
    );
}

#[test]
fn registration_checks_ids_and_spec_and_replaces_spec_type_and_label() {
    isolated_assembly(
        "glue::interaction::addon_settings::tests::registration_checks_ids_and_spec_and_replaces_spec_type_and_label",
        || {
            fn setup(r: &mut dyn Registrar) {
                const VENDOR: &str = "settings_test:vendor";
                r.block_key(VENDOR);
                let first = r.block_entity_type(VENDOR).blocks(&[VENDOR]).build();
                let second = r
                    .block_entity_type("settings_test:vendor_two")
                    .blocks(&[VENDOR])
                    .build();
                let spec = || ScrollValueSpec::new("Price", 0, 100, 10, 5);
                assert_eq!(
                    register_scroll_value(r, "bad", &first, spec()),
                    Err(SettingsError::InvalidId { id: "bad".into() })
                );
                assert_eq!(
                    register_scroll_value(r, "create:brass_funnel", &first, spec()),
                    Err(SettingsError::ReservedNamespace {
                        id: "create:brass_funnel".into()
                    })
                );
                assert_eq!(
                    register_scroll_value(r, "minecraft:stone", &first, spec()),
                    Err(SettingsError::ReservedNamespace {
                        id: "minecraft:stone".into()
                    })
                );
                assert_eq!(
                    register_scroll_value(
                        r,
                        VENDOR,
                        &first,
                        ScrollValueSpec::new("A", 0, MAX_BOARD_COLUMNS + 1, 0, 1)
                    ),
                    Err(SettingsError::BoardTooLarge)
                );
                assert!(spec_of(VENDOR).is_none());
                assert!(!has_type(&first));

                assert_eq!(register_scroll_value(r, VENDOR, &first, spec()), Ok(()));
                assert_eq!(spec_of(VENDOR), Some(spec()));
                assert!(has_type(&first));
                assert_eq!(entry_of(VENDOR).unwrap().spec.label, "Price");

                // Re-registering replaces the spec, the label and the type, keeping one entry.
                let replacement = ScrollValueSpec::new("Cost", 1, 9, 5, 2)
                    .with_milestone(2)
                    .with_requires_wrench(true)
                    .with_clipboard_key("CostKey");
                assert_eq!(
                    register_scroll_value(r, VENDOR, &second, replacement.clone()),
                    Ok(())
                );
                assert_eq!(spec_of(VENDOR), Some(replacement));
                let entry = entry_of(VENDOR).unwrap();
                assert_eq!(entry.spec.label, "Cost");
                assert_eq!(entry.kind, second);
                assert_eq!(entry.board().title, Label::Literal(""));
                assert_eq!((entry.board().max, entry.board().milestone), (4, 2));
                assert!(has_type(&second));
                assert!(!has_type(&first));
                assert_eq!(
                    SETTINGS
                        .read()
                        .unwrap()
                        .iter()
                        .filter(|(id, _)| id == VENDOR)
                        .count(),
                    1
                );
            }
            let (_s, _world) = TestServer::with_extra_states(&[], &[], setup);
        },
    );
}

#[test]
fn a_panicking_setting_keeps_its_value_and_is_gone() {
    isolated_assembly(
        "glue::interaction::addon_settings::tests::a_panicking_setting_keeps_its_value_and_is_gone",
        || {
            const BLOCKS: [&str; 5] = [
                "setprobe:change",
                "setprobe:active",
                "setprobe:side",
                "setprobe:short",
                "setprobe:good",
            ];
            static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
            fn setup(r: &mut dyn Registrar) {
                for block in BLOCKS {
                    r.block_key(block);
                }
                let kind = r
                    .block_entity_type("setprobe:gauge")
                    .blocks(&BLOCKS)
                    .build();
                let _ = KIND.set(kind);
                let spec = || ScrollValueSpec::new("Price", 0, 100, 10, 5);
                let sides =
                    ValueBoxPlacement::centred().with_side_active(|_, _| panic!("side boom"));
                for (block, spec) in BLOCKS.into_iter().zip([
                    spec().with_on_change(|_| panic!("change boom")),
                    spec().with_active(|_| panic!("active boom")),
                    spec().with_placement(sides),
                    spec().with_on_short_interact(|_| panic!("short boom")),
                    spec(),
                ]) {
                    register_scroll_value(r, block, &kind, spec).unwrap();
                }
            }
            let states = BLOCKS.map(|block| (block, 0));
            let (mut s, world) = TestServer::with_extra_states(&[], &states, setup);
            let kind = *KIND.get().unwrap();
            with_test_world(world, || {
                s.join(PLAYER);
                for (x, block) in (0..).zip(BLOCKS) {
                    s.with_entity([x, 65, 2], block, kind, Compound::new());
                }
                let mut lv = TestServer::level(&mut s);
                let level = lv.level;
                let player = lv.host.player(PLAYER).unwrap();
                let stored = |lv: &ServerLevel<'_>, x: i32| {
                    lv.host
                        .block_entity(level, [x, 65, 2])
                        .and_then(|e| e.data(&*lv.host))
                        .and_then(|data| data.get(&DATA_KEY.into()).cloned())
                };
                // The value a pick wrote stays; the setting is then as if it were not registered.
                let pick = Some(Settings { row: 0, value: 4 });
                let picked = settings_at(&mut lv, player, [0, 65, 2], pick, false);
                assert_eq!(picked, Some(20));
                assert_eq!(stored(&lv, 0), Some(Tag::Int(20)));
                assert_eq!(settings_at(&mut lv, player, [1, 65, 2], pick, false), None);
                assert_eq!(stored(&lv, 1), None);
                let hit = |lv: &ServerLevel<'_>, x| {
                    server_box_hit(&*lv.host, level, [x, 65, 2], Dir::Up, false, None)
                };
                assert!(!hit(&lv, 2));
                let short = settings_at(&mut lv, player, [3, 65, 2], None, true);
                assert_eq!(short, Some(10));
                for x in 0..4 {
                    let pos = [x, 65, 2];
                    assert_eq!(get_value(&*lv.host, level, pos), None, "{x}");
                    assert_eq!(
                        set_value(&mut *lv.host, level, pos, 50),
                        Err(SettingsError::NotRegistered),
                        "{x}"
                    );
                }
                assert!(hit(&lv, 4));
                assert_eq!(set_value(&mut *lv.host, level, [4, 65, 2], 50), Ok(50));
            });
        },
    );
}

#[test]
fn a_panicking_formatter_leaves_creates_number() {
    isolated_assembly(
        "glue::interaction::addon_settings::tests::a_panicking_formatter_leaves_creates_number",
        || {
            let _ = TestServer::with_extra_states(&[], &[("setprobe:format", 0)], |r| {
                r.block_key("setprobe:format");
                let kind = r
                    .block_entity_type("setprobe:format")
                    .blocks(&["setprobe:format"])
                    .build();
                let spec = ScrollValueSpec::new("Price", 0, 5000, 0, 1000);
                register_scroll_value(
                    r,
                    "setprobe:format",
                    &kind,
                    spec.with_formatter(|_| panic!("boom")),
                )
                .unwrap();
            });
            let entry = entry_of("setprobe:format").unwrap();
            for _ in 0..2 {
                assert_eq!(entry.text(Settings { row: 0, value: 3 }), "3,000");
            }
        },
    );
}

/// `KineticScrollValueBehaviour` on a `GeneratingKineticBlockEntity`, as the creative motor's.
#[test]
fn a_kinetic_part_turns_at_the_speed_its_setting_gives() {
    use crate::api::kinetics::{Axis, KineticPart, PartQuery, refresh, register_part};
    use crate::glue::world::with_world;

    isolated_assembly(
        "glue::interaction::addon_settings::tests::a_kinetic_part_turns_at_the_speed_its_setting_gives",
        || {
            const PART_FIRST: &str = "setprobe:part_first";
            const SETTING_FIRST: &str = "setprobe:setting_first";
            static KINDS: Mutex<Vec<BlockEntityTypeKey>> = Mutex::new(Vec::new());
            fn spec() -> ScrollValueSpec {
                ScrollValueSpec::kinetic("Speed", -128, 128, 16).with_on_change(|change| {
                    let (level, pos) = (change.level(), change.pos());
                    assert!(refresh(change.host(), level, pos));
                })
            }
            fn part(q: &PartQuery<'_>) -> Option<KineticPart> {
                let speed = spec().value_in(q.data) as f32;
                Some(KineticPart::shaft(Axis::X).generating(speed, 8.0))
            }
            fn setup(r: &mut dyn Registrar) {
                crate::glue::kinetics::register_kinetics(r);
                let kinds = [PART_FIRST, SETTING_FIRST].map(|id| {
                    r.block_key(id);
                    r.block_entity_type(id).blocks(&[id]).build()
                });
                register_part(r, PART_FIRST, &kinds[0], part).unwrap();
                register_scroll_value(r, PART_FIRST, &kinds[0], spec()).unwrap();
                register_scroll_value(r, SETTING_FIRST, &kinds[1], spec()).unwrap();
                register_part(r, SETTING_FIRST, &kinds[1], part).unwrap();
                for kind in kinds {
                    // Clients are told the value a part's figures go by.
                    let keys: Vec<_> = crate::glue::addon_parts::update_keys(Some(kind)).collect();
                    assert!(keys.contains(&DATA_KEY) && keys.contains(&"Speeds"));
                    KINDS.lock().unwrap().push(kind);
                }
            }
            let states = [(PART_FIRST, 0), (SETTING_FIRST, 0)];
            let (mut s, world) = TestServer::with_extra_states(&[], &states, setup);
            let kinds = KINDS.lock().unwrap().clone();
            with_test_world(world, || {
                s.join(PLAYER);
                for (i, (name, _)) in states.into_iter().enumerate() {
                    let pos = [0, 64, 4 * i as i32];
                    s.with_entity(pos, name, kinds[i], Compound::new());
                    let speed = || {
                        with_world(|w| {
                            w.dims[0].kinetics.solve(&mut Vec::new());
                            w.dims[0].kinetics.speed(pos)
                        })
                        .flatten()
                    };
                    let mut lv = TestServer::level(&mut s);
                    let player = lv.host.player(PLAYER).unwrap();
                    crate::glue::world::note_level(lv.level, 0);
                    assert!(refresh(&*lv.host, lv.level, pos));
                    assert_eq!(speed(), Some(16.0), "its default");
                    let mut pick = |row, value| {
                        let pick = Some(Settings { row, value });
                        let set = settings_at(&mut lv, player, pos, pick, false);
                        (set, speed())
                    };
                    assert_eq!(pick(0, 64), (Some(-64), Some(-64.0)));
                    assert_eq!(pick(1, 64), (Some(64), Some(64.0)));
                    // Never stopped, and no faster than its range though the board is wider.
                    assert_eq!(pick(0, 0), (Some(-1), Some(-1.0)));
                    assert_eq!(pick(1, 256), (Some(128), Some(128.0)));
                    assert_eq!(pick(0, 32), (Some(-32), Some(-32.0)));

                    // Copied as the creative motor's: a magnitude and a direction.
                    let copied = |row, value| {
                        Compound::from([(
                            "Speed".into(),
                            Tag::Compound(Compound::from([
                                ("Value".into(), Tag::Int(value)),
                                ("Row".into(), Tag::Int(row)),
                            ])),
                        )])
                    };
                    assert_eq!(clipboard_write(&mut lv, pos), Some(copied(0, 32)));
                    assert!(clipboard_read(&mut lv, player, pos, &copied(1, 48)));
                    assert_eq!(speed(), Some(48.0));
                    assert!(clipboard_read(&mut lv, player, pos, &copied(0, i32::MIN)));
                    assert_eq!(speed(), Some(-1.0));

                    // Any other pick than the one shown is heard, though it sets the same speed.
                    s.sounds.clear();
                    let heard = [256, 200, 128].map(|value| {
                        let mut lv = TestServer::level(&mut s);
                        let pick = Some(Settings { row: 1, value });
                        assert_eq!(settings_at(&mut lv, player, pos, pick, false), Some(128));
                        !std::mem::take(&mut s.sounds).is_empty()
                    });
                    assert_eq!(heard, [true, true, false]);
                }
            });
        },
    );
}

/// `KineticScrollValueBehaviour.createBoard` and `formatSettings`, and the creative motor's box
/// (`MotorValueBox.getLocalOffset`).
#[test]
fn a_kinetic_board_and_box_are_the_creative_motors() {
    let refused = |spec: ScrollValueSpec| spec.validate().unwrap_err();
    assert_eq!(
        refused(ScrollValueSpec::kinetic("Speed", -300, 64, 16)),
        SettingsError::BoardTooLarge
    );
    let mut stepped = ScrollValueSpec::kinetic("Speed", -64, 64, 16);
    stepped.step = 2;
    assert_eq!(refused(stepped), SettingsError::InvalidStep);

    isolated_assembly(
        "glue::interaction::addon_settings::tests::a_kinetic_board_and_box_are_the_creative_motors",
        || {
            const NORTH: &str = "setprobe:motor[facing=north]";
            fn back(side: Direction, query: &ValueQuery<'_>) -> [f64; 3] {
                assert_eq!(query.property("facing"), Some("north"));
                if side == Direction::Up {
                    return [f64::NAN; 3];
                }
                [0.0, 0.0, 1.0 / 16.0]
            }
            let (s, _world) = TestServer::with_extra_states(&[], &[(NORTH, 0)], |r| {
                r.block_key("setprobe:motor");
                let kind = r
                    .block_entity_type("setprobe:motor")
                    .blocks(&["setprobe:motor"])
                    .build();
                let placement = ValueBoxPlacement::centred()
                    .with_south_offset([0.5, 0.5, 12.5 / 16.0])
                    .with_shift(back);
                let spec = ScrollValueSpec::kinetic("Speed", -64, 64, 16).with_placement(placement);
                register_scroll_value(r, "setprobe:motor", &kind, spec).unwrap();
            });
            let entry = entry_of("setprobe:motor").unwrap();
            let motor = create_engine::board::MOTOR;
            assert_eq!(
                entry.board(),
                Board {
                    title: Label::Literal(""),
                    ..motor
                }
            );
            for (value, row, column, board, shown) in [
                (-32, 0, 32, "32\u{27f3}", "32"),
                (16, 1, 16, "16\u{27f2}", "16"),
                (900, 1, 64, "64\u{27f2}", "900"),
            ] {
                let pick = entry.pick(value);
                assert_eq!(pick, Settings { row, value: column });
                assert_eq!(entry.text(pick), board);
                assert_eq!(entry.format(value), shown);
            }
            assert_eq!(entry.text(Settings { row: 0, value: 0 }), "1\u{27f3}");

            let data = Compound::new();
            let properties = [("facing", "north")];
            let query = ValueQuery::new(s.state(NORTH), &properties, &data, 0);
            for side in [Dir::East, Dir::West] {
                let expected = create_engine::board::motor_slot(Dir::North, side);
                assert_eq!(entry.slot(side, &query), expected);
            }
            // A block placed where clients were told another's value starts on its default.
            let gone = Compound::from([(DATA_KEY.into(), crate::glue::kinetics::absent())]);
            assert_eq!(entry.spec.value_in(&gone), 16);
            // A shift that isn't a number is none.
            let up = create_engine::board::sided_offset([0.5, 0.5, 12.5 / 16.0], Dir::Up);
            assert_eq!(entry.slot(Dir::Up, &query), Some(up));
        },
    );
}

/// Whatever is saved, sent or pasted, an option of the list is picked (`ScrollValueBehaviour`'s
/// `Mth.clamp`), and the callback hears of no other.
#[test]
fn an_option_out_of_the_list_is_its_nearest() {
    isolated_assembly(
        "glue::interaction::addon_settings::tests::an_option_out_of_the_list_is_its_nearest",
        || {
            const STATE: &str = "setprobe:mode";
            static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
            static CHANGES: Mutex<Vec<(i32, i32)>> = Mutex::new(Vec::new());
            fn changed(ctx: &mut ValueChange<'_>) {
                CHANGES
                    .lock()
                    .unwrap()
                    .push((ctx.old_value(), ctx.new_value()));
            }
            let (mut s, world) = TestServer::with_extra_states(&[], &[(STATE, 0)], |r| {
                r.block_key(STATE);
                let kind = r.block_entity_type(STATE).blocks(&[STATE]).build();
                let _ = KIND.set(kind);
                let options = ["A", "B", "C"].map(|n| SettingOption::new(n, 3, 1)).into();
                let spec = ScrollValueSpec::options("Mode", "SomeMode", options);
                register_scroll_value(r, STATE, &kind, spec.with_on_change(changed)).unwrap();
            });
            let pos = [2, 65, 2];
            with_test_world(world, || {
                s.join(PLAYER);
                for (saved, read) in [
                    (Tag::Int(99), 2),
                    (Tag::Int(-7), 0),
                    (Tag::String("x".into()), 0),
                ] {
                    s.with_entity(
                        pos,
                        STATE,
                        *KIND.get().unwrap(),
                        Compound::from([(DATA_KEY.into(), saved)]),
                    );
                    let mut lv = TestServer::level(&mut s);
                    let player = lv.host.player(PLAYER).unwrap();
                    assert_eq!(get_value(&*lv.host, lv.level, pos), Some(read));
                    CHANGES.lock().unwrap().clear();
                    let mut now = read;
                    for (row, value) in [(0, i32::MAX), (9, i32::MIN), (-1, 1), (0, 3)] {
                        let pick = Some(Settings { row, value });
                        let next = value.clamp(0, 2);
                        assert_eq!(settings_at(&mut lv, player, pos, pick, false), Some(next));
                        let heard = CHANGES.lock().unwrap().pop();
                        assert_eq!(heard, (now != next).then_some((now, next)));
                        now = next;
                    }
                    let copied = |value| {
                        let of = Compound::from([
                            ("Value".into(), Tag::Int(value)),
                            ("Row".into(), Tag::Int(0)),
                        ]);
                        Compound::from([("SomeMode".into(), Tag::Compound(of))])
                    };
                    for (value, next) in [(-4, 0), (6, 2)] {
                        assert!(clipboard_read(&mut lv, player, pos, &copied(value)));
                        assert_eq!(clipboard_write(&mut lv, pos), Some(copied(next)));
                    }
                    s.remove_entity(pos);
                }
            });
        },
    );
}
