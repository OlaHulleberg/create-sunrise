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

/// Whether [`server_box_hit`] lands on the box of the setting under [`DATA_KEY`].
fn box_hit(
    host: &dyn Host,
    level: LevelRef,
    pos: [i32; 3],
    side: Dir,
    wrench: bool,
    local: Option<[f64; 3]>,
) -> bool {
    server_box_hit(host, level, pos, side, wrench, local) == Some(DATA_KEY)
}

/// The setting `block` was registered with under [`DATA_KEY`].
fn entry_of(block: &str) -> Arc<Registered> {
    let on = on_block(block).unwrap();
    Arc::clone(on.of_key(DATA_KEY).unwrap())
}

/// The value the client has for the setting under [`DATA_KEY`] at `pos`.
fn client_value(client: &dyn ClientHost, pos: [i32; 3]) -> i32 {
    board_entry(client, pos, DATA_KEY).unwrap().1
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
                    assert!(box_hit(
                        host,
                        level,
                        pos,
                        Dir::South,
                        true,
                        Some([0.6, 0.5, 1.0])
                    ));
                    assert!(!box_hit(
                        host,
                        level,
                        pos,
                        Dir::South,
                        true,
                        Some([0.8, 0.5, 1.0])
                    ));
                    assert!(box_hit(host, level, pos, Dir::South, true, None));
                    // East is horizontal and active: its slot is turned.
                    let east =
                        create_engine::board::sided_offset([0.5, 0.5, 15.5 / 16.0], Dir::East);
                    assert!(box_hit(host, level, pos, Dir::East, true, Some(east)));
                    // No wrench.
                    assert!(!box_hit(host, level, pos, Dir::South, false, Some(hit)));
                    // Up is not an active side.
                    assert!(!box_hit(host, level, pos, Dir::Up, true, None));
                }
                // Inactive state: no question, pick, short click or paste is taken, nothing is
                // written and no callback or sound runs.
                s.place(pos, OFF);
                s.sounds.clear();
                {
                    let lv = TestServer::level(&mut s);
                    let host: &dyn Host = &*lv.host;
                    assert!(!box_hit(host, lv.level, pos, Dir::South, true, None));
                    let mut lv = TestServer::level(&mut s);
                    let player = lv.host.player(PLAYER).unwrap();
                    assert_eq!(
                        settings_at(&mut lv, player, pos, DATA_KEY, None, false),
                        None
                    );
                    let pick = Some(Settings { row: 0, value: 9 });
                    assert_eq!(
                        settings_at(&mut lv, player, pos, DATA_KEY, pick, false),
                        None
                    );
                    assert_eq!(
                        settings_at(&mut lv, player, pos, DATA_KEY, None, true),
                        None
                    );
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
                            DATA_KEY,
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
                            DATA_KEY,
                            Some(Settings { row: 0, value: 5 }),
                            false
                        ),
                        Some(10)
                    );
                    assert_eq!(
                        settings_at(&mut lv, player, pos, DATA_KEY, None, false),
                        Some(10)
                    );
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
                    assert_eq!(
                        settings_at(&mut lv, player, pos, DATA_KEY, None, true),
                        Some(8)
                    );
                    assert!(items::set_held(&mut *lv.host, player, Hand::Main, None));
                    assert_eq!(
                        settings_at(&mut lv, player, pos, DATA_KEY, None, true),
                        Some(8)
                    );
                }
                assert_eq!(SHORT.lock().unwrap().as_slice(), &[(10, true), (8, false)]);
                SHORT.lock().unwrap().clear();

                // A fake player's short click runs the callback too.
                {
                    let mut lv = TestServer::level(&mut s);
                    let player = lv.host.player(PLAYER).unwrap();
                    let state = lv.block_state(pos).unwrap();
                    let click = block_click(pos, [0, 0, 1], [4.5, 64.5, 4.75], PLAYER, None);
                    fake_short_interact(&mut lv, player, pos, (state, DATA_KEY), false, &click);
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
                        (state, DATA_KEY),
                        false,
                        &mut |_host, used| {
                            called = used == state;
                        },
                    );
                    // The public path reaches the same dispatch without a callback.
                    fake_short_interact(&mut lv, player, pos, (state, DATA_KEY), false, &click);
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
                assert!(client_boxes_on_side(&client, pos, Dir::North, true).is_empty());
                // Scale 0.4: hit within 0.2, not at 0.25.
                let boxes = client_boxes_on_side(&client, pos, Dir::South, true);
                let [box_] = &boxes[..] else { panic!() };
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
                let mut client = TestClient {
                    server: s,
                    player,
                    head: None,
                    main_hand: None,
                    target: None,
                };
                let point = [2.5, 64.5, 3.0];
                let (entry, _) = board_entry(&client, pos, DATA_KEY).unwrap();
                assert_eq!(entry.title(&client), "Threshold");
                // Knowing only the default 4, the client's predicate keeps the box off.
                assert_eq!(client_value(&client, pos), 4);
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
                let clipboard = client.server.stack("create:clipboard", 1);
                client.main_hand = Some(crate::glue::display::clipboard::with_copied_values(
                    &client, &clipboard, copied,
                ));
                client.target = Some(crate::platform::CrosshairTarget::Block {
                    pos: crate::platform::BlockPos::new(pos[0], pos[1], pos[2]),
                    state: client.server.state(STATE),
                    hit: crate::platform::BlockHit::new(point, Dir::South.offset(), false),
                });
                // What a click does: copies, and pastes too where it can.
                let pastes = |client: &TestClient| {
                    let tip = crate::glue::redstone::clipboard_values::hover_tip(client);
                    tip.is_some_and(|(_, lines)| lines.len() == 3)
                };
                assert!(!pastes(&client));
                super::super::board::values_from_server(&client, &packet(12));
                assert_eq!(client_value(&client, pos), 12);
                assert!(pastes(&client));
                assert_eq!(
                    entry.pick(client_value(&client, pos)),
                    Settings { row: 0, value: 6 }
                );
                assert!(
                    client_box_under(&client, pos, Dir::South.offset(), point, false).is_some()
                );
                // A value off the spec's grid is clamped and snapped as the server would.
                super::super::board::values_from_server(&client, &packet(13));
                assert_eq!(client_value(&client, pos), 12);
                super::super::board::values_from_server(&client, &packet(8));
                assert!(
                    client_box_under(&client, pos, Dir::South.offset(), point, false).is_none()
                );
                // Another block at its place has its own value, and one whose block entity is of
                // another type has none.
                let mut client = client;
                super::super::board::values_from_server(&client, &packet(12));
                client.server.with_entity(pos, OTHER, kind, Compound::new());
                assert_eq!(client_value(&client, pos), 6);
                client.server.with_entity(pos, STATE, kind, Compound::new());
                crate::glue::forget_drawn(pos);
                assert_eq!(client_value(&client, pos), 4);
                super::super::board::values_from_server(&client, &packet(12));
                crate::glue::retain_drawn(&|_| true);
                assert_eq!(client_value(&client, pos), 12);
                crate::glue::retain_drawn(&|at| at != pos);
                assert_eq!(client_value(&client, pos), 4);
                super::super::board::values_from_server(&client, &packet(12));
                client.server.set_entity_kind(pos, *STRANGE.get().unwrap());
                assert!(board_entry(&client, pos, DATA_KEY).is_none());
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
                assert_eq!(entry_of(VENDOR).spec.label, "Price");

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
                let entry = entry_of(VENDOR);
                assert_eq!(entry.spec.label, "Cost");
                assert_eq!(on_block(VENDOR).unwrap().kind, second);
                assert_eq!(entry.board().title, Label::Literal(""));
                assert_eq!((entry.board().max, entry.board().milestone), (4, 2));
                assert!(has_type(&second));
                assert!(!has_type(&first));
                assert_eq!(
                    SETTINGS
                        .read()
                        .unwrap()
                        .iter()
                        .filter(|on| on.block == VENDOR)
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
                let picked = settings_at(&mut lv, player, [0, 65, 2], DATA_KEY, pick, false);
                assert_eq!(picked, Some(20));
                assert_eq!(stored(&lv, 0), Some(Tag::Int(20)));
                assert_eq!(
                    settings_at(&mut lv, player, [1, 65, 2], DATA_KEY, pick, false),
                    None
                );
                assert_eq!(stored(&lv, 1), None);
                let hit = |lv: &ServerLevel<'_>, x| {
                    box_hit(&*lv.host, level, [x, 65, 2], Dir::Up, false, None)
                };
                assert!(!hit(&lv, 2));
                let short = settings_at(&mut lv, player, [3, 65, 2], DATA_KEY, None, true);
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
            let entry = entry_of("setprobe:format");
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
                        let set = settings_at(&mut lv, player, pos, DATA_KEY, pick, false);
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
                        assert_eq!(
                            settings_at(&mut lv, player, pos, DATA_KEY, pick, false),
                            Some(128)
                        );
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
            let entry = entry_of("setprobe:motor");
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
                        assert_eq!(
                            settings_at(&mut lv, player, pos, DATA_KEY, pick, false),
                            Some(next)
                        );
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

const SERVO: &str = "setprobe:servo";
const SERVO_LOCKED: &str = "setprobe:servo[locked=true]";
const SERVO_FREE: &str = "setprobe:servo[locked=false]";
static SERVO_KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
static SERVO_CHANGES: Mutex<Vec<(&str, i32, i32)>> = Mutex::new(Vec::new());

/// A block with four settings, as a servo's: its speed on the south side, its mode on the east and
/// west ones, and the ends of its swing on the top and bottom ones, both under one clipboard key.
/// The bottom end is shown with the mode at 1 only, and the top one not on a locked servo.
fn register_servo(r: &mut dyn Registrar) {
    fn on(sides: &[Direction], side: Direction) -> bool {
        sides.contains(&side)
    }
    fn changed(key: &'static str, change: &ValueChange<'_>) {
        let new = change.new_value();
        let (host, level, pos) = (change.host(), change.level(), change.pos());
        assert_eq!(get_value_of(host, level, pos, key), Some(new));
        SERVO_CHANGES
            .lock()
            .unwrap()
            .push((key, change.old_value(), new));
    }
    let centred = ValueBoxPlacement::centred();
    let icons = ["Place", "Back", "Never"].map(|name| SettingOption::new(name, 6, 1));
    let mode = ScrollValueSpec::options("Mode", "RotationMode", icons.to_vec())
        .with_data_key("RotationMode")
        .with_on_change(|c| changed("RotationMode", c))
        .with_placement(
            centred.with_side_active(|s, _| on(&[Direction::East, Direction::West], s)),
        );
    let speed = ScrollValueSpec::kinetic("Speed", -64, 64, 32)
        .with_on_change(|c| changed(DATA_KEY, c))
        .with_placement(centred.with_side_active(|s, _| s == Direction::South));
    let end = |label: &str, key: &str| {
        ScrollValueSpec::new(label, 0, 180, 90, 1)
            .with_milestone(5)
            .with_row("\u{b0}")
            .with_data_key(key)
    };
    let max = end("Max Angle", "MaxAngle")
        .with_board_formatter(|v| format!("{v}\u{b0}"))
        .with_active(|q| q.property("locked") != Some("true"))
        .with_on_change(|c| changed("MaxAngle", c))
        .with_placement(
            centred
                .with_side_active(|s, _| s == Direction::Up)
                .with_turn(|_, _| 90.0),
        );
    let min = end("Min Angle", "MinAngle")
        .with_board_formatter(|v| format!("{}\u{b0}", -v))
        .with_active(|q| {
            let mode = spec_of_key(SERVO, "RotationMode").unwrap();
            mode.value_in(q.data) == 1
        })
        .with_on_change(|c| changed("MinAngle", c))
        .with_placement(centred.with_side_active(|s, _| s == Direction::Down));
    r.block_key(SERVO);
    let kind = r.block_entity_type(SERVO).blocks(&[SERVO]).build();
    let _ = SERVO_KIND.set(kind);
    for spec in [mode, speed, max, min] {
        register_scroll_value(r, SERVO, &kind, spec).unwrap();
    }
}

fn servo(test: &str, run: impl FnOnce(&mut TestServer, [i32; 3])) {
    isolated_assembly(
        &format!("glue::interaction::addon_settings::tests::{test}"),
        || {
            let states = [(SERVO_FREE, 0), (SERVO_LOCKED, 1)];
            let (mut s, world) = TestServer::with_extra_states(&[], &states, register_servo);
            let pos = [2, 65, 2];
            with_test_world(world, || {
                let kind = *SERVO_KIND.get().unwrap();
                s.with_entity(pos, SERVO_FREE, kind, Compound::new());
                s.join(PLAYER);
                s.standing.push((PLAYER, [2.5, 65.0, 4.5]));
                s.set_game_mode(PLAYER, crate::platform::GameMode::Survival);
                run(&mut s, pos);
            });
        },
    );
}

/// What the four settings at `pos` are: mode, speed, max and min.
fn servo_values(s: &mut TestServer, pos: [i32; 3]) -> [Option<i32>; 4] {
    let lv = TestServer::level(s);
    ["RotationMode", DATA_KEY, "MaxAngle", "MinAngle"]
        .map(|key| get_value_of(&*lv.host, lv.level, pos, key))
}

/// `SmartBlockEntity`'s behaviours each keep, change and check their own value.
#[test]
fn several_settings_keep_their_own_values() {
    servo("several_settings_keep_their_own_values", |s, pos| {
        assert_eq!(
            servo_values(s, pos),
            [Some(0), Some(32), Some(90), Some(90)]
        );
        SERVO_CHANGES.lock().unwrap().clear();
        {
            let lv = TestServer::level(s);
            let (host, level) = (&mut *lv.host, lv.level);
            assert_eq!(set_value_of(host, level, pos, "MaxAngle", 400), Ok(180));
            assert_eq!(set_value_of(host, level, pos, "MinAngle", 45), Ok(45));
            assert_eq!(set_value(host, level, pos, -16), Ok(-16));
            assert_eq!(set_value_of(host, level, pos, "RotationMode", 2), Ok(2));
            assert_eq!(set_value_of(host, level, pos, "RotationMode", 2), Ok(2));
            assert_eq!(get_value(host, level, pos), Some(-16));
            assert_eq!(get_value_of(host, level, pos, "Speed"), None);
            assert_eq!(
                set_value_of(host, level, pos, "Speed", 1),
                Err(SettingsError::NotRegistered)
            );
        }
        assert_eq!(
            servo_values(s, pos),
            [Some(2), Some(-16), Some(180), Some(45)]
        );
        assert_eq!(
            *SERVO_CHANGES.lock().unwrap(),
            [
                ("MaxAngle", 90, 180),
                ("MinAngle", 90, 45),
                (DATA_KEY, 32, -16),
                ("RotationMode", 0, 2),
            ]
        );
        let data = &s.entity_data[&pos];
        for (key, value) in [("MaxAngle", 180), ("MinAngle", 45), ("RotationMode", 2)] {
            assert_eq!(data.get(&key.into()), Some(&Tag::Int(value)));
        }
        s.remove_entity(pos);
        let level = s.fake.level.level();
        assert_eq!(
            set_value_of(s, level, pos, "MaxAngle", 5),
            Err(SettingsError::Unavailable)
        );
    });
}

/// `onBlockActivated` on the server: each side's box is its own setting's, active or not by the
/// block's state and by the other settings.
#[test]
fn a_click_lands_on_the_setting_of_its_side() {
    servo("a_click_lands_on_the_setting_of_its_side", |s, pos| {
        let hits = |s: &mut TestServer| {
            let lv = TestServer::level(s);
            [Dir::South, Dir::East, Dir::Up, Dir::Down, Dir::North]
                .map(|side| server_box_hit(&*lv.host, lv.level, pos, side, false, None))
        };
        let (speed, mode, max) = (Some(DATA_KEY), Some("RotationMode"), Some("MaxAngle"));
        assert_eq!(hits(s), [speed, mode, max, None, None]);
        let level = s.fake.level.level();
        set_value_of(s, level, pos, "RotationMode", 1).unwrap();
        assert_eq!(hits(s), [speed, mode, max, Some("MinAngle"), None]);
        s.place(pos, SERVO_LOCKED);
        assert_eq!(hits(s), [speed, mode, None, Some("MinAngle"), None]);
    });
}

/// `ValueSettingsPacket`: a pick goes to the behaviour it names, and a client looking at the block
/// is told every value.
#[test]
fn a_pick_goes_to_the_setting_it_names() {
    use super::super::values::{
        self, VALUE, VALUE_OF, VALUE_SETTINGS_OF, encode, keyed, split_keyed,
    };
    servo("a_pick_goes_to_the_setting_it_names", |s, pos| {
        let [x, y, z] = pos;
        let told = |mode, speed, max, min| {
            let of = |key, value| (VALUE_OF.to_owned(), keyed(key, &[x, y, z, value]));
            vec![
                of("RotationMode", mode),
                (VALUE.to_owned(), encode(&[x, y, z, speed])),
                of("MaxAngle", max),
                of("MinAngle", min),
            ]
        };
        let sends = |s: &mut TestServer, key: Option<&str>, words: &[i32]| {
            let player = TestServer::level(s).host.player(PLAYER).unwrap();
            s.sent.clear();
            match key {
                Some(key) => {
                    values::value_settings_of_from_client(s, player, &keyed(key, words));
                }
                None => values::value_settings_from_client(s, player, &encode(words)),
            }
            let sent = std::mem::take(&mut s.sent);
            sent.into_iter()
                .map(|(_, channel, data)| (channel, data))
                .collect::<Vec<_>>()
        };
        // Looking at it.
        assert_eq!(sends(s, None, &pos), told(0, 32, 90, 90));
        // `row`, `value` and Ctrl.
        let pick = |row, value| [x, y, z, row, value, 0];
        assert_eq!(
            sends(s, Some("MaxAngle"), &pick(0, 120)),
            told(0, 32, 120, 90)
        );
        assert_eq!(sends(s, None, &pick(0, 48)), told(0, -48, 120, 90));
        // The bottom one's box is not active, there is no such key, or the message is cut short.
        assert_eq!(sends(s, Some("MinAngle"), &pick(0, 10)), []);
        assert_eq!(sends(s, Some("Speed"), &pick(0, 10)), []);
        assert_eq!(sends(s, Some("MaxAngle"), &[x, y, z, 0, 10]), []);
        assert_eq!(
            sends(s, Some("RotationMode"), &pick(0, 1)),
            told(1, -48, 120, 90)
        );
        assert_eq!(
            sends(s, Some("MinAngle"), &pick(0, 10)),
            told(1, -48, 120, 10)
        );
        // A short click changes nothing without a callback.
        assert_eq!(
            sends(s, Some("MinAngle"), &[x, y, z, 1]),
            told(1, -48, 120, 10)
        );

        assert_eq!(VALUE_SETTINGS_OF, "create:value_settings_of");
        let data = keyed("MaxAngle", &[7]);
        assert_eq!(split_keyed(&data), Some(("MaxAngle", &encode(&[7])[..])));
        for cut in [0, 3, 4, 11] {
            assert_eq!(split_keyed(&data[..cut]), None, "{cut}");
        }
        for bad in [
            encode(&[-1, 0]),
            encode(&[i32::MAX]),
            vec![1, 0, 0, 0, 0xff],
        ] {
            assert_eq!(split_keyed(&bad), None, "{bad:?}");
        }
    });
}

/// `ClipboardValueSettingsHandler`: every behaviour writes and reads under its clipboard key, the
/// last of two sharing one leaving its value there for both.
#[test]
fn a_clipboard_copies_every_setting() {
    servo("a_clipboard_copies_every_setting", |s, pos| {
        let level = s.fake.level.level();
        let all = |s: &mut TestServer, values: [i32; 4]| {
            let keys = ["RotationMode", DATA_KEY, "MaxAngle", "MinAngle"];
            for (key, value) in keys.into_iter().zip(values) {
                set_value_of(s, level, pos, key, value).unwrap();
            }
        };
        all(s, [1, -16, 120, 30]);
        let mut lv = TestServer::level(s);
        let player = lv.host.player(PLAYER).unwrap();
        let copied = clipboard_write(&mut lv, pos).unwrap();
        let entry = |row, value| {
            Tag::Compound(Compound::from([
                ("Value".into(), Tag::Int(value)),
                ("Row".into(), Tag::Int(row)),
            ]))
        };
        assert_eq!(
            copied,
            Compound::from([
                ("RotationMode".into(), entry(0, 1)),
                ("Speed".into(), entry(0, 16)),
                ("Settings".into(), entry(0, 30)),
            ])
        );
        all(s, [0, 64, 90, 90]);
        let mut lv = TestServer::level(s);
        let pastes =
            |lv: &ServerLevel<'_>, tag| clipboard_pastes_at(&*lv.host, level, pos, &|_| None, tag);
        assert!(pastes(&lv, &copied));
        // The mode is pasted first, which shows the bottom end's box: it takes its value too.
        assert!(clipboard_read(&mut lv, player, pos, &copied));
        assert_eq!(
            servo_values(s, pos),
            [Some(1), Some(-16), Some(30), Some(30)]
        );
        // Only what the clipboard holds, and nothing where no box takes it.
        let ends = Compound::from([("Settings".into(), entry(0, 60))]);
        all(s, [0, 64, 90, 90]);
        assert!(clipboard_read(
            &mut TestServer::level(s),
            player,
            pos,
            &ends
        ));
        assert_eq!(
            servo_values(s, pos),
            [Some(0), Some(64), Some(60), Some(90)]
        );
        s.place(pos, SERVO_LOCKED);
        let mut lv = TestServer::level(s);
        assert!(!pastes(&lv, &ends));
        assert!(!clipboard_read(&mut lv, player, pos, &ends));
        // The client knows the mode the server told it.
        assert!(clipboard_pastes_at(
            &*lv.host,
            level,
            pos,
            &|key| (key == "RotationMode").then_some(1),
            &ends
        ));
    });
}

/// `ScrollValueRenderer` and `ValueSettingsClient` on a client that has only what it was sent.
#[test]
fn a_client_shows_each_setting_s_box_and_board() {
    use super::super::board::{seen_of, values_from_server, values_of_from_server};
    use super::super::values::{encode, keyed};
    use crate::glue::interaction::hud::tests::TestClient;
    isolated_assembly(
        "glue::interaction::addon_settings::tests::a_client_shows_each_setting_s_box_and_board",
        || {
            let states = [(SERVO_FREE, 0), (SERVO_LOCKED, 1)];
            let (mut s, world) = TestServer::with_extra_states(&[], &states, register_servo);
            let pos = [2, 64, 2];
            with_test_world(world, || {
                super::super::board::reset();
                let kind = *SERVO_KIND.get().unwrap();
                s.with_entity(pos, SERVO_FREE, kind, Compound::new());
                s.fake.join(3, 3);
                let player = TestServer::level(&mut s).host.player(3).unwrap();
                let client = TestClient {
                    server: s,
                    player,
                    head: None,
                    main_hand: None,
                    target: None,
                };
                let [x, y, z] = pos;
                let keys = |side| {
                    client_boxes_on_side(&client, pos, side, false)
                        .iter()
                        .map(|b| (b.entry.key, b.turn))
                        .collect::<Vec<_>>()
                };
                assert_eq!(keys(Dir::South), [(DATA_KEY, 0.0)]);
                assert_eq!(keys(Dir::West), [("RotationMode", 0.0)]);
                assert_eq!(keys(Dir::Up), [("MaxAngle", 90.0)]);
                // The bottom end's box goes by the mode, which the server tells.
                assert_eq!(keys(Dir::Down), []);
                let tell = |key: &str, value| {
                    values_of_from_server(&client, &keyed(key, &[x, y, z, value]));
                };
                tell("RotationMode", 1);
                assert_eq!(keys(Dir::Down), [("MinAngle", 0.0)]);
                tell("MinAngle", 45);
                values_from_server(&client, &encode(&[x, y, z, -8]));
                let known = |key| seen_of(&client, pos, key);
                assert_eq!(
                    ["RotationMode", DATA_KEY, "MaxAngle", "MinAngle"].map(known),
                    [Some(1), Some(-8), None, Some(45)]
                );
                tell("MinAngle", 50);
                assert_eq!(known("MinAngle"), Some(50));
                assert_eq!(known("RotationMode"), Some(1));

                // Each board is its own setting's.
                let board = |key| board_entry(&client, pos, key).unwrap();
                let (min, value) = board("MinAngle");
                assert_eq!((min.title(&client), value), ("Min Angle".into(), 50));
                assert_eq!((min.board().max, min.board().milestone), (180, 5));
                assert_eq!(min.row(&client), Some("\u{b0}".into()));
                // Its board reads -50°, its box 50.
                assert_eq!(min.shown(&client, min.pick(value)), "-50\u{b0}");
                assert_eq!(min.format(value), "50");
                assert_eq!(board("MaxAngle").1, 90);
                assert_eq!(board("RotationMode").1, 1);
                assert_eq!(board("RotationMode").0.row(&client), None);
                assert_eq!(board(DATA_KEY).0.row(&client), None);
                assert!(board_entry(&client, pos, "Speed").is_none());

                // A press goes on while it is on the box it began on.
                let bottom = [2.5, 64.0, 2.5];
                let on = |key| {
                    let face = Dir::Down.offset();
                    client_hits_key(&client, pos, face, bottom, false, key)
                };
                assert!(on("MinAngle") && !on("MaxAngle"));
                let off = [2.1, 64.0, 2.1];
                let face = Dir::Down.offset();
                assert!(!client_hits_key(&client, pos, face, off, false, "MinAngle"));

                // Another block's values are not this one's.
                let mut client = client;
                client.server.place(pos, "minecraft:air");
                assert_eq!(seen_of(&client, pos, "MinAngle"), None);
                super::super::board::reset();
            });
        },
    );
}

/// Where two boxes lie over each other the first registered takes the click, a press stays with the
/// box it began on, registering a key again keeps its place, and the type is every setting's.
#[test]
fn settings_are_replaced_by_key_in_their_order() {
    isolated_assembly(
        "glue::interaction::addon_settings::tests::settings_are_replaced_by_key_in_their_order",
        || {
            fn setup(r: &mut dyn Registrar) {
                r.block_key("setprobe:two");
                let kinds = ["setprobe:two", "setprobe:two_b"]
                    .map(|id| r.block_entity_type(id).blocks(&["setprobe:two"]).build());
                let spec = |label: &str, key: &str| {
                    ScrollValueSpec::new(label, 0, 10, 0, 1).with_data_key(key)
                };
                for (kind, label, key) in [(0, "First", "A"), (0, "Second", "B"), (1, "Again", "A")]
                {
                    let spec = spec(label, key);
                    register_scroll_value(r, "setprobe:two", &kinds[kind], spec).unwrap();
                }
                let label = |key| spec_of_key("setprobe:two", key).map(|s| s.label);
                assert_eq!(label("A"), Some("Again".into()));
                assert_eq!(label("B"), Some("Second".into()));
                assert_eq!(spec_of("setprobe:two"), None);
                assert_eq!(data_keys("setprobe:two"), ["A", "B"]);
                assert_eq!(type_keys(&kinds[1]), ["A", "B"]);
                assert!(type_keys(&kinds[0]).is_empty() && !has_type(&kinds[0]));
                let refused = spec("C", "Speeds");
                assert_eq!(
                    register_scroll_value(r, "setprobe:two", &kinds[1], refused),
                    Err(SettingsError::InvalidDataKey {
                        key: "Speeds".into()
                    })
                );
                let _ = SERVO_KIND.set(kinds[1]);
            }
            let (mut s, world) = TestServer::with_extra_states(&[], &[("setprobe:two", 0)], setup);
            let pos = [2, 65, 2];
            with_test_world(world, || {
                let kind = *SERVO_KIND.get().unwrap();
                s.with_entity(pos, "setprobe:two", kind, Compound::new());
                let lv = TestServer::level(&mut s);
                let hit = server_box_hit(&*lv.host, lv.level, pos, Dir::Up, false, None);
                assert_eq!(hit, Some("A"));
                assert_eq!(get_value(&*lv.host, lv.level, pos), None);
            });
        },
    );
}

/// A panic drops the setting it is in, and leaves the block its others.
#[test]
fn a_panicking_setting_leaves_the_block_its_others() {
    isolated_assembly(
        "glue::interaction::addon_settings::tests::a_panicking_setting_leaves_the_block_its_others",
        || {
            fn setup(r: &mut dyn Registrar) {
                r.block_key("setprobe:two");
                let kind = (r.block_entity_type("setprobe:two"))
                    .blocks(&["setprobe:two"])
                    .build();
                let _ = SERVO_KIND.set(kind);
                let spec = |key: &str| ScrollValueSpec::new("A", 0, 10, 0, 1).with_data_key(key);
                let bad = spec("A").with_active(|_| panic!("boom"));
                for spec in [bad, spec("B"), spec(DATA_KEY)] {
                    register_scroll_value(r, "setprobe:two", &kind, spec).unwrap();
                }
            }
            let (mut s, world) = TestServer::with_extra_states(&[], &[("setprobe:two", 0)], setup);
            let pos = [2, 65, 2];
            with_test_world(world, || {
                let kind = *SERVO_KIND.get().unwrap();
                s.with_entity(pos, "setprobe:two", kind, Compound::new());
                let lv = TestServer::level(&mut s);
                let hit = server_box_hit(&*lv.host, lv.level, pos, Dir::Up, false, None);
                assert_eq!(hit, Some("B"));
                let get = |key| get_value_of(&*lv.host, lv.level, pos, key);
                assert_eq!(["A", "B", DATA_KEY].map(get), [None, Some(0), Some(0)]);
            });
        },
    );
}
