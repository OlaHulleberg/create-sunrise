use crate::api::spouting::{Behaviour, Fill, ItemFillFn};
use crate::glue::addon_calls::Role;
use crate::glue::redstone::analog_touched;
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use create_engine::tank::Fluid;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static GENERATION: AtomicU64 = AtomicU64::new(0);
static REGISTRY: RwLock<Vec<Entry>> = RwLock::new(Vec::new());
static BASIN_REGISTRY: RwLock<Vec<Entry>> = RwLock::new(Vec::new());
static ITEM_FILLERS: RwLock<Vec<ItemFillerEntry>> = RwLock::new(Vec::new());
static ITEM_GENERATION: AtomicU64 = AtomicU64::new(0);
static ANY_ITEM_FILLER: AtomicBool = AtomicBool::new(false);

struct Entry {
    id: String,
    entity: bool,
    generation: u64,
    behaviour: Behaviour,
}

struct ItemFillerEntry {
    id: String,
    generation: u64,
    callback: ItemFillFn,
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
    role(entity).registered(id);
}

fn role(entity: bool) -> Role {
    if entity {
        Role::SpoutEntity
    } else {
        Role::SpoutBlock
    }
}

/// Registers basin behaviour `id`, asked after those registered before it. Registering `id`
/// again replaces its behaviour where it stands, with a new generation, so a cycle the earlier
/// registration started never commits and the order of the other addons is kept.
pub(crate) fn register_basin(id: &str, behaviour: Behaviour) {
    Role::SpoutBasin.registered(id);
    let mut entries = BASIN_REGISTRY
        .write()
        .unwrap_or_else(|err| err.into_inner());
    let generation = GENERATION.fetch_add(1, Ordering::Release) + 1;
    if let Some(entry) = entries.iter_mut().find(|entry| entry.id == id) {
        entry.generation = generation;
        entry.behaviour = behaviour;
        return;
    }
    entries.push(Entry {
        id: id.into(),
        entity: false,
        generation,
        behaviour,
    });
}

fn basin_entries() -> Vec<(u64, String, Behaviour)> {
    BASIN_REGISTRY
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .iter()
        .map(|entry| (entry.generation, entry.id.clone(), entry.behaviour))
        .collect()
}

fn lookup(id: &str, entity: bool) -> Option<(u64, Behaviour)> {
    if role(entity).dropped(id) {
        return None;
    }
    REGISTRY
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .iter()
        .find(|entry| entry.entity == entity && entry.id == id)
        .map(|entry| (entry.generation, entry.behaviour))
}

/// Registers dynamic item-filling callback `id`, asked in registration order after Create's
/// filling recipes. Registering `id` again replaces its callback where it stands, with a new
/// generation, so a cycle the earlier registration started never commits; the order of the
/// other addons is kept.
pub(crate) fn register_item_filler(id: &str, callback: ItemFillFn) {
    let mut entries = ITEM_FILLERS.write().unwrap_or_else(|err| err.into_inner());
    let generation = ITEM_GENERATION.fetch_add(1, Ordering::Release) + 1;
    if let Some(entry) = entries.iter_mut().find(|entry| entry.id == id) {
        entry.generation = generation;
        entry.callback = callback;
    } else {
        entries.push(ItemFillerEntry {
            id: id.into(),
            generation,
            callback,
        });
    }
    ANY_ITEM_FILLER.store(true, Ordering::Release);
}

/// Whether any dynamic item-filling callback is registered.
pub(crate) fn has_item_fillers() -> bool {
    ANY_ITEM_FILLER.load(Ordering::Acquire)
}

/// Every dynamic item-filling callback in registration order, with its generation.
pub(crate) fn item_fillers() -> Vec<(u64, ItemFillFn)> {
    ITEM_FILLERS
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .iter()
        .map(|entry| (entry.generation, entry.callback))
        .collect()
}

/// The dynamic item-filling callback registered under `generation`.
pub(crate) fn item_filler(generation: u64) -> Option<ItemFillFn> {
    ITEM_FILLERS
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .iter()
        .find(|entry| entry.generation == generation)
        .map(|entry| entry.callback)
}

/// Whether `id` is registered as a spouting target (block or block entity).
pub(crate) fn is_registered_id(id: &str) -> bool {
    REGISTRY
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .iter()
        .any(|entry| entry.id == id)
}

fn run_target(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    fluid: Fluid,
    available: u32,
    pending: Option<u64>,
) -> Option<(u64, u32)> {
    let target = pos[1].checked_sub(2).map(|y| [pos[0], y, pos[2]])?;
    if !lv.is_loaded(target) {
        return None;
    }
    let state = lv.block_state(target)?;
    let block_id = state.block().id(&*lv.host).map(str::to_owned);
    let fill = Fill {
        level: lv.level,
        spout: pos,
        target,
        state,
        fluid: fluid.id(),
        fluid_key: fluid.key(),
        available,
    };
    if block_id.as_deref() == Some("create:basin") {
        let entries = basin_entries();
        if let Some(expected) = pending {
            let (generation, id, behaviour) = entries
                .into_iter()
                .find(|(generation, ..)| *generation == expected)?;
            let amount = Role::SpoutBasin.commit(lv.host, id.as_str(), "fill", |host| {
                (behaviour.fill)(host, &fill, false)
            })?;
            return Some((generation, amount));
        }
        for (generation, id, behaviour) in entries {
            let amount = Role::SpoutBasin.call(id.as_str(), "fill", || {
                (behaviour.fill)(lv.host, &fill, true)
            });
            if let Some(amount) = amount
                && amount > 0
            {
                return Some((generation, amount));
            }
        }
        return None;
    }
    let (entity, id, (generation, behaviour)) = block_id
        .and_then(|id| lookup(&id, false).map(|found| (false, id, found)))
        .or_else(|| {
            let kind = lv.host.block_entity(lv.level, target)?.kind(&*lv.host)?;
            let id = kind.id(&*lv.host)?.to_owned();
            lookup(&id, true).map(|found| (true, id, found))
        })?;
    if pending.is_some_and(|id| id != generation) {
        return None;
    }
    let amount = if pending.is_none() {
        role(entity).call(id.as_str(), "fill", || {
            (behaviour.fill)(lv.host, &fill, true)
        })
    } else {
        role(entity).commit(lv.host, id.as_str(), "fill", |host| {
            (behaviour.fill)(host, &fill, false)
        })
    }?;
    Some((generation, amount))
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
    let Some((generation, amount)) = run_target(lv, pos, fluid, available, pending) else {
        return;
    };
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

    #[test]
    fn item_fillers_keep_order_and_replacing_one_changes_its_generation() {
        isolated_assembly(
            "glue::fluids::spouting::tests::item_fillers_keep_order_and_replacing_one_changes_its_generation",
            || {
                fn first(
                    _: &crate::api::spouting::ItemFill<'_>,
                    _: bool,
                ) -> Option<crate::api::spouting::ItemFillResult> {
                    None
                }
                fn second(
                    _: &crate::api::spouting::ItemFill<'_>,
                    _: bool,
                ) -> Option<crate::api::spouting::ItemFillResult> {
                    None
                }
                fn replacement(
                    _: &crate::api::spouting::ItemFill<'_>,
                    _: bool,
                ) -> Option<crate::api::spouting::ItemFillResult> {
                    None
                }
                register_item_filler("mymod:first", first);
                register_item_filler("mymod:second", second);
                let entries = item_fillers();
                assert_eq!(entries.len(), 2);
                assert!(std::ptr::fn_addr_eq(
                    entries[0].1,
                    first as crate::api::spouting::ItemFillFn
                ));
                assert!(std::ptr::fn_addr_eq(
                    entries[1].1,
                    second as crate::api::spouting::ItemFillFn
                ));
                let old = entries[0].0;
                assert!(std::ptr::fn_addr_eq(
                    item_filler(old).unwrap(),
                    first as crate::api::spouting::ItemFillFn
                ));
                register_item_filler("mymod:first", replacement);
                let entries = item_fillers();
                assert_eq!(entries.len(), 2);
                assert!(std::ptr::fn_addr_eq(
                    entries[0].1,
                    replacement as crate::api::spouting::ItemFillFn
                ));
                assert!(std::ptr::fn_addr_eq(
                    entries[1].1,
                    second as crate::api::spouting::ItemFillFn
                ));
                assert!(item_filler(old).is_none(), "old generation is gone");
                assert!(std::ptr::fn_addr_eq(
                    item_filler(entries[0].0).unwrap(),
                    replacement as crate::api::spouting::ItemFillFn
                ));
                assert!(has_item_fillers());
            },
        );
    }

    #[test]
    fn basin_behaviours_coexist_and_commit_only_matching_generation() {
        use crate::api::spouting::register_basin_behaviour;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use std::sync::atomic::{AtomicU32, Ordering};

        isolated_assembly(
            "glue::fluids::spouting::tests::basin_behaviours_coexist_and_commit_only_matching_generation",
            || {
                static FIRST_COMMITS: AtomicU32 = AtomicU32::new(0);
                static SECOND_COMMITS: AtomicU32 = AtomicU32::new(0);
                static REPLACED_COMMITS: AtomicU32 = AtomicU32::new(0);

                fn water_only(_: &mut dyn crate::platform::ServerHost, f: &Fill, sim: bool) -> u32 {
                    if f.fluid != "minecraft:water" {
                        return 0;
                    }
                    let take = f.available.min(250);
                    if !sim && take > 0 {
                        FIRST_COMMITS.fetch_add(take, Ordering::Relaxed);
                    }
                    take
                }

                fn lava_only(_: &mut dyn crate::platform::ServerHost, f: &Fill, sim: bool) -> u32 {
                    if f.fluid != "minecraft:lava" {
                        return 0;
                    }
                    let take = f.available.min(500);
                    if !sim && take > 0 {
                        SECOND_COMMITS.fetch_add(take, Ordering::Relaxed);
                    }
                    take
                }

                fn lava_replaced(
                    _: &mut dyn crate::platform::ServerHost,
                    f: &Fill,
                    sim: bool,
                ) -> u32 {
                    if f.fluid != "minecraft:lava" {
                        return 0;
                    }
                    let take = f.available.min(500);
                    if !sim && take > 0 {
                        REPLACED_COMMITS.fetch_add(take, Ordering::Relaxed);
                    }
                    take
                }

                register_basin_behaviour("mymod:water_basin", Behaviour::new(water_only)).unwrap();
                register_basin_behaviour("mymod:lava_basin", Behaviour::new(lava_only)).unwrap();

                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[("create:spout", 0), ("create:basin[facing=down]", 1)],
                    |_| {},
                );
                let spout = [0, 66, 0];
                let basin = [0, 64, 0];
                s.place(spout, "create:spout");
                s.place(basin, "create:basin[facing=down]");
                with_test_world(world, || {
                    with_world(|w| {
                        let st = create_engine::spout::Spout {
                            fluid: Some((Fluid::Lava, 1000)),
                            ..Default::default()
                        };
                        w.dims[0].spouts.insert(spout, st);
                    });
                    // Tick 1: simulates water_only (0), then lava_only (500), starting a cycle.
                    tick(&mut s.level(), spout);
                    // Tick 15 more times to reach commit at processing == 5.
                    for _ in 0..15 {
                        tick(&mut s.level(), spout);
                    }
                    assert_eq!(FIRST_COMMITS.load(Ordering::Relaxed), 0);
                    assert_eq!(SECOND_COMMITS.load(Ordering::Relaxed), 500);
                    let remaining = with_world(|w| w.dims[0].spouts[&spout].fluid).unwrap();
                    assert_eq!(remaining, Some((Fluid::Lava, 500)));

                    // A cycle already in flight belongs to the old registration; replacing the
                    // id invalidates it, and the new callback commits only its own later cycle.
                    tick(&mut s.level(), spout);
                    register_basin_behaviour("mymod:lava_basin", Behaviour::new(lava_replaced))
                        .unwrap();
                    for _ in 0..15 {
                        tick(&mut s.level(), spout);
                    }
                    assert_eq!(SECOND_COMMITS.load(Ordering::Relaxed), 500);
                    assert_eq!(REPLACED_COMMITS.load(Ordering::Relaxed), 0);
                    let remaining = with_world(|w| w.dims[0].spouts[&spout].fluid).unwrap();
                    assert_eq!(remaining, Some((Fluid::Lava, 500)));

                    tick(&mut s.level(), spout);
                    for _ in 0..15 {
                        tick(&mut s.level(), spout);
                    }
                    assert_eq!(REPLACED_COMMITS.load(Ordering::Relaxed), 500);
                    let remaining = with_world(|w| w.dims[0].spouts[&spout].fluid).unwrap();
                    assert_eq!(remaining, None);
                });
            },
        );
    }

    /// Two addons answering the same fluid: the one registered first gets every cycle, also after
    /// it registers again (in place, not moved behind the other), and the other is kept, getting
    /// the cycle once the first declines.
    #[test]
    fn basin_behaviours_are_asked_in_registration_order_and_keep_their_place() {
        use crate::api::spouting::register_basin_behaviour;
        use std::sync::atomic::AtomicU32;

        isolated_assembly(
            "glue::fluids::spouting::tests::basin_behaviours_are_asked_in_registration_order_and_keep_their_place",
            || {
                static FIRST: AtomicU32 = AtomicU32::new(0);
                static FIRST_AGAIN: AtomicU32 = AtomicU32::new(0);
                static SECOND: AtomicU32 = AtomicU32::new(0);

                fn take(counter: &AtomicU32, fill: &Fill, simulate: bool) -> u32 {
                    if fill.fluid != "minecraft:water" {
                        return 0;
                    }
                    let take = fill.available.min(250);
                    if !simulate {
                        counter.fetch_add(take, Ordering::Relaxed);
                    }
                    take
                }
                let ids = || {
                    BASIN_REGISTRY
                        .read()
                        .unwrap()
                        .iter()
                        .map(|entry| entry.id.clone())
                        .collect::<Vec<_>>()
                };

                register_basin_behaviour(
                    "mymod:first",
                    Behaviour::new(|_, fill, simulate| take(&FIRST, fill, simulate)),
                )
                .unwrap();
                register_basin_behaviour(
                    "mymod:second",
                    Behaviour::new(|_, fill, simulate| take(&SECOND, fill, simulate)),
                )
                .unwrap();

                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[("create:spout", 0), ("create:basin[facing=down]", 1)],
                    |_| {},
                );
                let spout = [0, 66, 0];
                s.place(spout, "create:spout");
                s.place([0, 64, 0], "create:basin[facing=down]");
                with_test_world(world, || {
                    with_world(|w| {
                        w.dims[0].spouts.entry(spout).or_default().fluid =
                            Some((Fluid::Water, 1000));
                    });
                    // One whole cycle: the start, 15 ticks to the commit and 6 to idle again.
                    let cycle = |s: &mut TestServer| {
                        for _ in 0..22 {
                            tick(&mut s.level(), spout);
                        }
                        assert_eq!(
                            with_world(|w| w.dims[0].spouts[&spout].processing),
                            Some(-1)
                        );
                        with_world(|w| w.dims[0].spouts[&spout].fluid)
                            .flatten()
                            .map(|(_, amount)| amount)
                    };
                    let commits =
                        || [&FIRST, &FIRST_AGAIN, &SECOND].map(|c| c.load(Ordering::Relaxed));

                    // Both answer water: the first registered gets the cycle.
                    assert_eq!(cycle(&mut s), Some(750));
                    assert_eq!(commits(), [250, 0, 0]);

                    // The first registers again: it keeps its place and still gets the cycle,
                    // and the second is still there behind it.
                    register_basin_behaviour(
                        "mymod:first",
                        Behaviour::new(|_, fill, simulate| take(&FIRST_AGAIN, fill, simulate)),
                    )
                    .unwrap();
                    assert_eq!(ids(), ["mymod:first", "mymod:second"]);
                    assert_eq!(cycle(&mut s), Some(500));
                    assert_eq!(commits(), [250, 250, 0]);

                    // The second registering again doesn't move it ahead of the first.
                    register_basin_behaviour(
                        "mymod:second",
                        Behaviour::new(|_, fill, simulate| take(&SECOND, fill, simulate)),
                    )
                    .unwrap();
                    assert_eq!(ids(), ["mymod:first", "mymod:second"]);
                    assert_eq!(cycle(&mut s), Some(250));
                    assert_eq!(commits(), [250, 500, 0]);

                    // The first declines what isn't its own: the second, kept through both
                    // re-registrations, gets the cycle.
                    register_basin_behaviour("mymod:first", Behaviour::new(|_, _, _| 0)).unwrap();
                    assert_eq!(ids(), ["mymod:first", "mymod:second"]);
                    assert_eq!(cycle(&mut s), None);
                    assert_eq!(commits(), [250, 500, 250]);
                });
            },
        );
    }

    #[test]
    fn a_panicking_fill_drains_nothing_and_is_not_asked_again() {
        use crate::api::spouting::register_basin_behaviour;
        isolated_assembly(
            "glue::fluids::spouting::tests::a_panicking_fill_drains_nothing_and_is_not_asked_again",
            || {
                static ASKED: AtomicUsize = AtomicUsize::new(0);
                let states = [
                    ("create:spout", 0),
                    ("test:mould", 0),
                    ("test:other", 0),
                    ("create:basin[facing=down]", 0),
                ];
                let (mut server, mut world) =
                    TestServer::with_extra_states(&[], &states, |registrar| {
                        for id in ["test:mould", "test:other"] {
                            registrar.block_key(id);
                        }
                        game_kinds(registrar, &["test:casting"]);
                    });
                let (pos, target) = ([0, 66, 0], [0, 64, 0]);
                server.place(pos, "create:spout");
                server.game_entity(target, "test:mould", "test:casting", Compound::new());
                world.dims[0].spouts.entry(pos).or_default().fluid = Some((Fluid::Water, 1000));
                let bad = Behaviour::new(|host, fill, simulate| {
                    ASKED.fetch_add(1, Ordering::Relaxed);
                    if !simulate {
                        let entity = host.block_entity(fill.level, fill.target).unwrap();
                        let poured =
                            Compound::from([("MB".into(), crate::platform::Tag::Int(250))]);
                        entity.merge_data(host, poured).unwrap();
                        panic!("no room");
                    }
                    250
                });
                server.whole_transactions = true;
                register_block("test:mould", bad).unwrap();
                register_block("test:other", Behaviour::new(|_, _, _| 100)).unwrap();
                with_test_world(world, || {
                    let left = |server: &mut TestServer| {
                        for _ in 0..22 {
                            tick(&mut server.level(), pos);
                        }
                        let spout = with_world(|w| w.dims[0].spouts[&pos]).unwrap();
                        assert_eq!(spout.processing, -1);
                        spout.fluid.unwrap().1
                    };
                    assert_eq!(left(&mut server), 1000);
                    assert_eq!(left(&mut server), 1000);
                    assert_eq!(
                        ASKED.load(Ordering::Relaxed),
                        2,
                        "simulated, then committed"
                    );
                    let level = server.level();
                    let entity = level.host.block_entity(level.level, target).unwrap();
                    let data = entity.data(&*level.host).unwrap_or_default();
                    assert_eq!(data.get(&"MB".into()), None, "what it poured is undone");
                    // Another registration still fills, by block or by block entity type.
                    server.remove_entity(target);
                    server.place(target, "test:other");
                    assert_eq!(left(&mut server), 900);
                    server.game_entity(target, "test:mould", "test:casting", Compound::new());
                    register_block_entity("test:casting", Behaviour::new(|_, _, _| 100)).unwrap();
                    assert_eq!(
                        left(&mut server),
                        800,
                        "as if the block were not registered"
                    );
                    // A basin behaviour that panics leaves the basin to the next one.
                    register_basin_behaviour("test:bad", Behaviour::new(|_, _, _| panic!("boom")))
                        .unwrap();
                    register_basin_behaviour("test:good", Behaviour::new(|_, _, _| 300)).unwrap();
                    server.remove_entity(target);
                    server.place(target, "create:basin[facing=down]");
                    assert_eq!(left(&mut server), 500);
                });
            },
        );
    }
}
