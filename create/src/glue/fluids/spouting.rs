use crate::api::spouting::{Behaviour, Fill};
use crate::glue::redstone::analog_touched;
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use create_engine::tank::Fluid;
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

static GENERATION: AtomicU64 = AtomicU64::new(0);
static REGISTRY: RwLock<Vec<Entry>> = RwLock::new(Vec::new());

struct Entry {
    id: String,
    entity: bool,
    generation: u64,
    behaviour: Behaviour,
}

pub(crate) fn register(id: &str, entity: bool, behaviour: Behaviour) {
    let mut entries = REGISTRY.write().unwrap_or_else(|err| err.into_inner());
    entries.retain(|entry| entry.id != id || entry.entity != entity);
    entries.push(Entry {
        id: id.into(),
        entity,
        generation: GENERATION.fetch_add(1, Ordering::Release) + 1,
        behaviour,
    });
}

fn lookup(id: &str, entity: bool) -> Option<(u64, Behaviour)> {
    REGISTRY
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .iter()
        .find(|entry| entry.entity == entity && entry.id == id)
        .map(|entry| (entry.generation, entry.behaviour))
}

/// Whether `id` is registered as a spouting target (block or block entity).
pub(crate) fn is_registered_id(id: &str) -> bool {
    REGISTRY
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .iter()
        .any(|entry| entry.id == id)
}

fn lookup_target(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    fluid: Fluid,
    available: u32,
    pending: Option<u64>,
) -> Option<(Fill, u64, Behaviour)> {
    let target = [pos[0], pos[1].checked_sub(2)?, pos[2]];
    if !lv.is_loaded(target) {
        return None;
    }
    let state = lv.block_state(target)?;
    let host = &*lv.host;
    let (generation, behaviour) = state
        .block()
        .id(host)
        .and_then(|id| lookup(id, false))
        .or_else(|| {
            let kind = host.block_entity(lv.level, target)?.kind(host)?;
            lookup(kind.id(host)?, true)
        })?;
    if pending.is_some_and(|id| id != generation) {
        return None;
    }
    let fill = Fill {
        level: lv.level,
        spout: pos,
        target,
        state,
        fluid: fluid.id(),
        fluid_key: fluid.key(),
        available,
    };
    Some((fill, generation, behaviour))
}

pub(crate) fn tick(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    if GENERATION.load(Ordering::Acquire) == 0 {
        with_world(|world| world.tick_spout(dim, pos));
        return;
    }
    let request = with_world(|world| {
        let spout = world.dims[dim].spouts.get(&pos)?;
        if spout.processing >= 0 {
            world.tick_spout(dim, pos);
            let spout = world.dims[dim].spouts.get(&pos)?;
            (spout.processing == 5)
                .then(|| spout.block_request())
                .flatten()
        } else {
            spout.block_request()
        }
    })
    .flatten();
    let Some((fluid, available, pending)) = request else {
        return;
    };
    let Some((fill, generation, behaviour)) = lookup_target(lv, pos, fluid, available, pending)
    else {
        return;
    };
    let amount = (behaviour.fill)(lv.host, &fill, pending.is_none());
    let drained = with_world(|world| {
        let spout = world.dims[dim].spouts.get_mut(&pos)?;
        let before = spout.processing;
        let drained = spout.offer_block(generation, amount);
        if spout.processing != before || drained.is_some() {
            world.mark_unsaved(dim, pos);
        }
        drained
    })
    .flatten();
    if drained.is_some() {
        analog_touched(dim, pos);
        super::machines::tell_splash(lv, pos, Some(fluid));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::spouting::{register_block, register_block_entity};
    use crate::glue::trains::test_server::{TestServer, game_kinds, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::Compound;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn block_before_entity_zero_retry_and_stale_registration_guard() {
        isolated_assembly(
            "glue::fluids::spouting::tests::block_before_entity_zero_retry_and_stale_registration_guard",
            || {
                static ZERO_TRIES: AtomicUsize = AtomicUsize::new(0);
                static STALE_COMMITS: AtomicUsize = AtomicUsize::new(0);

                let states = [("create:spout", 0), ("test:mould", 0), ("test:other", 0)];
                let (mut server, mut world) =
                    TestServer::with_extra_states(&[], &states, |registrar| {
                        for id in ["test:mould", "test:other"] {
                            registrar.block_key(id);
                        }
                        game_kinds(registrar, &["test:casting"]);
                    });
                let pos = [0, 66, 0];
                let target = [0, 64, 0];
                server.place(pos, "create:spout");
                server.game_entity(target, "test:mould", "test:casting", Compound::new());
                world.dims[0].spouts.entry(pos).or_default().fluid = Some((Fluid::Water, 500));

                let casting = Behaviour::new(|_, _, _| 250);
                assert!(register_block("bad", casting).is_err());
                assert!(register_block_entity("create:spout", casting).is_err());
                register_block_entity("test:casting", casting).unwrap();
                register_block(
                    "test:mould",
                    Behaviour::new(|_, fill, simulate| {
                        assert_eq!(fill.fluid, "minecraft:water");
                        assert_eq!(fill.target, [0, 64, 0]);
                        if simulate {
                            // Answer 0 twice, then 100 on the third tick.
                            if ZERO_TRIES.fetch_add(1, Ordering::Relaxed) < 2 {
                                return 0;
                            }
                            100
                        } else {
                            assert_eq!(
                                with_world(|world| world.dims[0].spouts[&fill.spout].processing),
                                Some(5)
                            );
                            100
                        }
                    }),
                )
                .unwrap();

                with_test_world(world, || {
                    let advance = |server: &mut TestServer, turns| {
                        for _ in 0..turns {
                            tick(&mut server.level(), pos);
                        }
                        with_world(|world| world.dims[0].spouts[&pos].fluid)
                            .flatten()
                            .unwrap()
                            .1
                    };
                    // Two ticks returning 0 keep the spout idle and retry every tick.
                    assert_eq!(advance(&mut server, 2), 500);
                    assert_eq!(ZERO_TRIES.load(Ordering::Relaxed), 2);
                    assert_eq!(
                        with_world(|world| world.dims[0].spouts[&pos].processing),
                        Some(-1)
                    );
                    // Third tick answers 100 -> starts cycle (processing == 20).
                    assert_eq!(advance(&mut server, 1), 500);
                    assert_eq!(
                        with_world(|world| world.dims[0].spouts[&pos].processing),
                        Some(20)
                    );
                    // 14 ticks later: still not committed (processing == 6).
                    assert_eq!(advance(&mut server, 14), 500);
                    // 15th tick after start: commits 100 mB (500 -> 400) and updates comparator.
                    assert_eq!(advance(&mut server, 1), 400);
                    assert!(
                        with_world(|world| world.dims[0].analog_checks.contains(&pos)).unwrap(),
                        "a successful drain updates the comparator"
                    );
                    // Finish remaining 6 ticks (5 -> 4 -> 3 -> 2 -> 1 -> 0 -> -1).
                    assert_eq!(advance(&mut server, 6), 400);
                    assert_eq!(
                        with_world(|world| world.dims[0].spouts[&pos].processing),
                        Some(-1)
                    );
                    // `SpoutBlockEntity.tick`: only an item's fill plays `SPOUTING`.
                    assert!(server.sounds.is_empty(), "{:?}", server.sounds);

                    // Target replaced mid-cycle: old casting behaviour never runs.
                    server.place(target, "test:other");
                    server.remove_entity(target);
                    register_block(
                        "test:other",
                        Behaviour::new(|_, _, simulate| {
                            if !simulate {
                                STALE_COMMITS.fetch_add(1, Ordering::Relaxed);
                            }
                            150
                        }),
                    )
                    .unwrap();
                    // Start a cycle for test:other, then replace its registration mid-cycle.
                    assert_eq!(advance(&mut server, 1), 400);
                    assert_eq!(
                        with_world(|world| world.dims[0].spouts[&pos].processing),
                        Some(20)
                    );
                    register_block(
                        "test:other",
                        Behaviour::new(|_, _, simulate| {
                            if !simulate {
                                STALE_COMMITS.fetch_add(1, Ordering::Relaxed);
                            }
                            0
                        }),
                    )
                    .unwrap();
                    // Run out the entire cycle: neither old nor new commit runs.
                    assert_eq!(advance(&mut server, 21), 400);
                    assert_eq!(STALE_COMMITS.load(Ordering::Relaxed), 0);

                    // Commit answering 0 drains nothing and does not update the comparator.
                    with_world(|world| world.dims[0].analog_checks.clear());
                    register_block(
                        "test:other",
                        Behaviour::new(|_, _, simulate| if simulate { 150 } else { 0 }),
                    )
                    .unwrap();
                    assert_eq!(advance(&mut server, 1 + 15), 400);
                    assert!(
                        !with_world(|world| world.dims[0].analog_checks.contains(&pos)).unwrap(),
                        "a zero-drain commit does not update the comparator"
                    );
                    // Finish cycle, then commit a partial 150 mB fill (400 -> 250).
                    assert_eq!(advance(&mut server, 6), 400);
                    register_block("test:other", Behaviour::new(|_, _, _| 150)).unwrap();
                    assert_eq!(advance(&mut server, 1 + 15), 250);
                });
            },
        );
    }

    #[test]
    fn a_block_entity_target_fills_when_no_block_is_registered() {
        isolated_assembly(
            "glue::fluids::spouting::tests::a_block_entity_target_fills_when_no_block_is_registered",
            || {
                let states = [("create:spout", 0), ("test:plain", 0)];
                let (mut server, mut world) =
                    TestServer::with_extra_states(&[], &states, |registrar| {
                        registrar.block_key("test:plain");
                        game_kinds(registrar, &["test:casting"]);
                    });
                let pos = [0, 66, 0];
                let target = [0, 64, 0];
                server.place(pos, "create:spout");
                server.game_entity(target, "test:plain", "test:casting", Compound::new());
                world.dims[0].spouts.entry(pos).or_default().fluid = Some((Fluid::Water, 500));
                register_block_entity("test:casting", Behaviour::new(|_, _, _| 250)).unwrap();
                with_test_world(world, || {
                    for _ in 0..16 {
                        tick(&mut server.level(), pos);
                    }
                    assert_eq!(
                        with_world(|world| world.dims[0].spouts[&pos].fluid)
                            .flatten()
                            .unwrap()
                            .1,
                        250
                    );
                });
            },
        );
    }

    /// `SpoutBlockEntity.tick` on a client sees the fill done and splashes; the server tells
    /// the players who see it once per fill.
    #[test]
    fn a_fill_tells_who_sees_it_to_splash() {
        isolated_assembly(
            "glue::fluids::spouting::tests::a_fill_tells_who_sees_it_to_splash",
            || {
                use create_engine::machine_fx::{CHANNEL, Told, decode};
                let states = [("create:spout", 0), ("test:plain", 0)];
                let (mut server, mut world) =
                    TestServer::with_extra_states(&[], &states, |registrar| {
                        registrar.block_key("test:plain");
                        game_kinds(registrar, &["test:casting"]);
                    });
                let pos = [0, 66, 0];
                let target = [0, 64, 0];
                server.place(pos, "create:spout");
                server.game_entity(target, "test:plain", "test:casting", Compound::new());
                server.join(1);
                server.online.push(1);
                // Another in the level, the spout out of their view.
                server.join(2);
                server.online.push(2);
                server.views.insert(2, vec![[9, 9]]);
                world.dims[0].spouts.entry(pos).or_default().fluid = Some((Fluid::Water, 500));
                register_block_entity("test:casting", Behaviour::new(|_, _, _| 250)).unwrap();
                with_test_world(world, || {
                    for _ in 0..16 {
                        tick(&mut server.level(), pos);
                    }
                    let told: Vec<_> = server
                        .sent
                        .iter()
                        .filter(|(_, ch, _)| ch == CHANNEL)
                        .map(|(to, _, data)| (*to, decode(data)))
                        .collect();
                    let splash = Told::Splash {
                        pos,
                        fluid: "minecraft:water".into(),
                    };
                    assert_eq!(told, [(1, Some(splash))]);
                });
            },
        );
    }

    #[test]
    fn commit_caps_drain_to_what_is_in_the_tank() {
        isolated_assembly(
            "glue::fluids::spouting::tests::commit_caps_drain_to_what_is_in_the_tank",
            || {
                let states = [("create:spout", 0), ("test:mould", 0), ("test:partial", 0)];
                let (mut server, mut world) =
                    TestServer::with_extra_states(&[], &states, |registrar| {
                        registrar.block_key("test:mould");
                        registrar.block_key("test:partial");
                    });
                let capped_spout = [0, 66, 0];
                let partial_spout = [4, 66, 0];
                server.place(capped_spout, "create:spout");
                server.place([0, 64, 0], "test:mould");
                server.place(partial_spout, "create:spout");
                server.place([4, 64, 0], "test:partial");
                world.dims[0].spouts.entry(capped_spout).or_default().fluid =
                    Some((Fluid::Water, 360));
                world.dims[0].spouts.entry(partial_spout).or_default().fluid =
                    Some((Fluid::Water, 500));

                // Answers 600 even though the spout only holds 360: must cap drain to 360.
                register_block(
                    "test:mould",
                    Behaviour::new(|_, fill, _| {
                        assert_eq!(fill.available, 360);
                        600
                    }),
                )
                .unwrap();
                // Partial fill: spout holds 500, target takes 200.
                register_block(
                    "test:partial",
                    Behaviour::new(|_, fill, _| {
                        assert_eq!(fill.available, 500);
                        200
                    }),
                )
                .unwrap();

                with_test_world(world, || {
                    for _ in 0..16 {
                        tick(&mut server.level(), capped_spout);
                        tick(&mut server.level(), partial_spout);
                    }
                    assert_eq!(
                        with_world(|world| world.dims[0].spouts[&capped_spout].fluid).flatten(),
                        None,
                        "spout drains only the 360 mB it held without underflowing"
                    );
                    assert!(
                        with_world(|world| world.dims[0].analog_checks.contains(&capped_spout))
                            .unwrap(),
                        "draining the capped amount updates the comparator"
                    );
                    assert_eq!(
                        with_world(|world| world.dims[0].spouts[&partial_spout].fluid).flatten(),
                        Some((Fluid::Water, 300)),
                        "partial fill leaves the remaining 300 mB in the tank"
                    );
                });
            },
        );
    }

    #[test]
    fn belt_tick_transport_drives_addon_spouting() {
        isolated_assembly(
            "glue::fluids::spouting::tests::belt_tick_transport_drives_addon_spouting",
            || {
                let states = [("create:spout", 0), ("test:mould", 0)];
                let (mut server, mut world) =
                    TestServer::with_extra_states(&[], &states, |registrar| {
                        crate::glue::states::register(registrar);
                        registrar.block_key("test:mould");
                    });
                let pos = [0, 66, 0];
                let target = [0, 64, 0];
                server.place(pos, "create:spout");
                server.place(target, "test:mould");
                let spout_id = crate::glue::states::id(server.state("create:spout")).unwrap();
                world.block_loaded(0, pos, spout_id);
                world.dims[0].spouts.entry(pos).or_default().fluid = Some((Fluid::Water, 500));

                register_block("test:mould", Behaviour::new(|_, _, _| 200)).unwrap();

                with_test_world(world, || {
                    for _ in 0..16 {
                        crate::glue::subsystem::Subsystem::level_tick(
                            &crate::glue::logistics::Logistics,
                            &mut server.level(),
                        );
                    }
                    assert_eq!(
                        with_world(|world| world.dims[0].spouts[&pos].fluid).flatten(),
                        Some((Fluid::Water, 300)),
                        "EntityTurn::Spout in tick_transport must run addon spouting"
                    );
                });
            },
        );
    }

    #[test]
    fn registration_allows_minecraft_and_other_roles_but_refuses_aliases() {
        use crate::api::spouting::RegisterSpoutingError;
        isolated_assembly(
            "glue::fluids::spouting::tests::registration_allows_minecraft_and_other_roles_but_refuses_aliases",
            || {
                let _ = TestServer::with_extra_states(&[], &[], |r| {
                    let behaviour = Behaviour::new(|_, _, _| 1);
                    crate::glue::states::register(r);
                    crate::glue::states::add_alias(r, "mymod:alias", create_engine::Block::Shaft)
                        .unwrap();

                    // Vanilla minecraft: ids are accepted; create: ids are refused.
                    assert_eq!(register_block("minecraft:cauldron", behaviour), Ok(()));
                    assert_eq!(register_block_entity("minecraft:chest", behaviour), Ok(()));
                    assert_eq!(
                        register_block("create:spout", behaviour),
                        Err(RegisterSpoutingError::ReservedNamespace {
                            target: "create:spout".into()
                        })
                    );

                    // Aliases acting as Create's blocks are refused, in both directions.
                    assert_eq!(
                        register_block("mymod:alias", behaviour),
                        Err(RegisterSpoutingError::ActsAsCreate {
                            target: "mymod:alias".into()
                        })
                    );
                    register_block("mymod:spout_alias", behaviour).unwrap();
                    let spout_alias_kind = r
                        .block_entity_type("mymod:spout_alias_be")
                        .blocks(&["mymod:spout_alias"])
                        .build();
                    assert_eq!(
                        crate::api::blocks::acts_as(
                            r,
                            "mymod:spout_alias",
                            &spout_alias_kind,
                            "create:shaft"
                        ),
                        Err(crate::api::blocks::ActsAsError::AlreadyRegistered {
                            block: "mymod:spout_alias".into()
                        })
                    );

                    // Other addon roles are allowed in either order.
                    let linked_kind = r
                        .block_entity_type("mymod:linked_be")
                        .blocks(&["mymod:linked"])
                        .build();
                    crate::api::links::register_link(r, "mymod:linked", &linked_kind, |_| None)
                        .unwrap();
                    assert_eq!(register_block("mymod:linked", behaviour), Ok(()));

                    register_block("mymod:spout_link", behaviour).unwrap();
                    let spout_link_kind = r
                        .block_entity_type("mymod:spout_link_be")
                        .blocks(&["mymod:spout_link"])
                        .build();
                    assert_eq!(
                        crate::api::links::register_link(
                            r,
                            "mymod:spout_link",
                            &spout_link_kind,
                            |_| None,
                        ),
                        Ok(())
                    );

                    register_block("mymod:spout_belt", behaviour).unwrap();
                    assert_eq!(
                        crate::api::processing::register_belt_processing(
                            "mymod:spout_belt",
                            |_| crate::api::processing::Process::Pass,
                        ),
                        Ok(())
                    );

                    register_block("mymod:spout_kinetic", behaviour).unwrap();
                    assert_eq!(
                        crate::api::kinetics::register_forwarder(r, "mymod:spout_kinetic", |_| {
                            [false; 3]
                        }),
                        Ok(())
                    );
                });
            },
        );
    }
}
