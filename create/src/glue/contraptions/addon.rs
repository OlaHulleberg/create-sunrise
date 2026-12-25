use crate::api::contraptions::{
    ActiveAreaFn, AttachmentFn, ContraptionRef, ContraptionUse, InteractionFn, MovementContext,
    MovementEvent, MovementFn, MovingInteraction, RegisterError,
};
use crate::glue::addon_calls::Role;
use crate::glue::names::Named as _;
use crate::glue::server::ServerLevel;
use crate::platform::{BlockState, Compound, Direction, Hand, Host, PlayerRef};
use create_engine::actors::{Actor, Kind};
use create_engine::kinetics::Dir;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::RwLock;

#[derive(Clone, Copy, Default)]
pub(crate) struct Entry {
    pub movement: Option<MovementFn>,
    pub area: Option<ActiveAreaFn>,
    pub interaction: Option<InteractionFn>,
    pub attached: Option<AttachmentFn>,
    pub seat: bool,
    pub storage: bool,
}

static BLOCKS: RwLock<BTreeMap<String, Entry>> = RwLock::new(BTreeMap::new());

pub(crate) fn register(block: &str, update: impl FnOnce(&mut Entry)) -> Result<(), RegisterError> {
    if !crate::api::is_id(block) {
        return Err(RegisterError::InvalidId {
            block: block.to_owned(),
        });
    }
    if block.starts_with("create:") || block.starts_with("minecraft:") {
        return Err(RegisterError::ReservedNamespace {
            block: block.to_owned(),
        });
    }
    let mut blocks = BLOCKS.write().unwrap_or_else(|error| error.into_inner());
    update(blocks.entry(block.to_owned()).or_default());
    Ok(())
}

pub(super) fn reset() {
    BLOCKS
        .write()
        .unwrap_or_else(|error| error.into_inner())
        .clear();
}

/// What is registered for block `name`, without what was dropped for a panic.
pub(super) fn entry(name: &str) -> Entry {
    let mut entry = BLOCKS
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .get(name)
        .copied()
        .unwrap_or_default();
    entry.movement = entry.movement.filter(|_| !Role::Movement.dropped(name));
    entry.area = entry.area.filter(|_| !Role::ActiveArea.dropped(name));
    entry.interaction = entry
        .interaction
        .filter(|_| !Role::MovingInteraction.dropped(name));
    entry.attached = entry.attached.filter(|_| !Role::Attachment.dropped(name));
    entry
}

pub(super) fn of(host: &dyn Host, state: BlockState) -> Entry {
    state.block().id(host).map(entry).unwrap_or_default()
}

/// `getActiveAreaOffset` of the actor whose block is of state `state`; none for a block with no
/// offset of its own, or one that is no number.
pub(super) fn active_area(host: &dyn Host, state: BlockState) -> [f64; 3] {
    let Some(area) = of(host, state).area else {
        return [0.0; 3];
    };
    let text = host.block_state_string(state).unwrap_or_default();
    let (name, props) = crate::glue::states::split(&text);
    let props: Vec<(String, String)> = props
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    Role::ActiveArea
        .call(name, "active area", || area(&props))
        .filter(|offset| offset.iter().all(|v| v.is_finite()))
        .unwrap_or_default()
}

pub(super) fn attached(name: &str, props: &[(String, String)]) -> u8 {
    let Some(check) = entry(name).attached else {
        return 0;
    };
    let towards = |dir: Dir| {
        Role::Attachment.call(name, "attached", || {
            check(props, Direction::ALL[dir as usize])
        })
    };
    Dir::ALL
        .into_iter()
        .try_fold(0, |mask, dir| {
            Some(if towards(dir)? {
                mask | dir.bit()
            } else {
                mask
            })
        })
        .unwrap_or(0)
}

pub(crate) fn interact(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    hand: Hand,
    state: BlockState,
    local: [i32; 3],
) -> bool {
    let Some(callback) = of(&*lv.host, state).interaction else {
        return false;
    };
    let query = MovingInteraction {
        level: lv.level,
        player,
        hand,
        state,
        local,
    };
    let block = state.block().name(&*lv.host);
    let used = Role::MovingInteraction.call(&*block, "interaction", || callback(lv.host, &query));
    if used != Some(true) {
        return false;
    }
    if let Some(living) = lv.host.living(player.entity()) {
        let _ = living.swing(lv.host, hand, true);
    }
    true
}

/// `AbstractContraptionEntity.handlePlayerInteraction`: an item's use on a block of a moving
/// structure, before seats and before the block's own `MovingInteractionBehaviour`; true when
/// the item's callback consumed the click.
pub(crate) fn use_item(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    hand: Hand,
    clicked: super::actors::Clicked,
    state: BlockState,
    local: [i32; 3],
) -> bool {
    let Some(stack) = crate::glue::items::held(&*lv.host, player, hand) else {
        return false;
    };
    let item = crate::glue::processing::stacks::id(&*lv.host, &stack);
    let Some(callback) = crate::api::contraptions::use_callback(&item) else {
        return false;
    };
    let call = super::actors::UseCall::begin();
    let query = ContraptionUse {
        level: lv.level,
        player,
        hand,
        stack: &stack,
        state,
        local,
        contraption: ContraptionRef {
            level: lv.level,
            dim: lv.dim,
            clicked,
            call: call.id(),
        },
    };
    let used = Role::ContraptionUse.call(&*item, "use", || callback(lv.host, &query));
    if used != Some(true) {
        return false;
    }
    if let Some(living) = lv.host.living(player.entity()) {
        let _ = living.swing(lv.host, hand, true);
    }
    true
}

/// An addon actor's movement callback, with its block's id for [`Role::Movement`].
struct Movement {
    block: String,
    callback: MovementFn,
    query: MovementContext,
}

impl Movement {
    fn call(&self, lv: &mut ServerLevel<'_>, event: MovementEvent) {
        Role::Movement.call(&*self.block, "movement", || {
            (self.callback)(lv.host, &self.query, event);
        });
    }
}

/// The callback of `actor`, an addon's on contraption `key`, with its context as it is now.
fn context(lv: &ServerLevel<'_>, key: [i32; 3], actor: &Actor) -> Option<Movement> {
    let Kind::Addon { state } = actor.kind else {
        return None;
    };
    let state = super::unnum(state)?;
    let block = state.block().name(&*lv.host);
    Some(Movement {
        callback: entry(&block).movement?,
        block,
        query: MovementContext {
            level: lv.level,
            state,
            local: actor.local,
            position: actor.position?,
            motion: actor.motion,
            relative_motion: actor.relative_motion,
            contraption: super::actors::contraption_id(lv.dim, key),
            dim: lv.dim,
            key,
            stall: Cell::new(actor.stall),
            data: RefCell::new(super::actors::actor_memory(lv.dim, key, actor.local).data),
        },
    })
}

/// What the callbacks left in `query` is `actor`'s now (`MovementContext.stall`, `data`).
fn keep(lv: &ServerLevel<'_>, key: [i32; 3], actor: &mut Actor, query: MovementContext) {
    actor.stall = query.stall.get();
    let memory = super::actors::Memory {
        stall: actor.stall,
        data: query.data.into_inner(),
    };
    super::actors::set_actor_memory(lv.dim, key, actor.local, memory);
}

/// `tickActors` for an addon's actor at `position`. Returns whether it stalls the contraption.
pub(super) fn tick(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    actor: &mut Actor,
    position: [f64; 3],
) -> bool {
    if actor.position.is_none() {
        // Found again after a load, it stalls as it was saved.
        actor.stall = super::actors::actor_memory(lv.dim, key, actor.local).stall;
    }
    let Some((start, visit)) = actor.tick_addon(position) else {
        return false;
    };
    let Some(movement) = context(lv, key, actor) else {
        // Its callback was dropped: nothing would ever let the contraption go again.
        actor.stall = false;
        return false;
    };
    if start {
        movement.call(lv, MovementEvent::StartMoving);
    }
    if let Some(cell) = visit {
        movement.call(lv, MovementEvent::VisitNewPosition(cell));
    }
    movement.call(lv, MovementEvent::Tick);
    let dropped = Role::Movement.dropped(&*movement.block);
    if dropped {
        movement.query.stall.set(false);
    }
    keep(lv, key, actor, movement.query);
    actor.stall
}

/// Why an actor stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    /// The contraption stopped (`Contraption.stop`), and may go on.
    Halt,
    /// Contraption controls turned it off (`onDisabledByControls`: `cancelStall`).
    Off,
    /// The contraption is no more: neither is what the actor kept.
    Landing,
}

/// `stopMoving` of an addon's actor of contraption `key`, for `why`.
pub(super) fn stop(lv: &mut ServerLevel<'_>, key: [i32; 3], actor: &mut Actor, why: Stop) {
    if let Some(movement) = context(lv, key, actor) {
        actor.stop(&mut Vec::new());
        movement.call(lv, MovementEvent::StopMoving);
        if why != Stop::Halt || Role::Movement.dropped(&*movement.block) {
            movement.query.stall.set(false);
        }
        if why == Stop::Landing {
            movement.query.data.take();
        }
        keep(lv, key, actor, movement.query);
        return;
    }
    // No callback now (already stopped, or its registration was dropped): forget what it kept
    // when it lands or is turned off.
    if why != Stop::Halt {
        let mut memory = super::actors::actor_memory(lv.dim, key, actor.local);
        let before = memory.clone();
        memory.stall = false;
        if why == Stop::Landing {
            memory.data = Compound::default();
        }
        if memory != before {
            super::actors::set_actor_memory(lv.dim, key, actor.local, memory);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::contraptions as api;
    use crate::glue::contraptions::{actors, found, moving_seats, num, unnum};
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::{Compound, Registrar, Tag};

    const BLOCK: &str = "example:bench";
    const STATE: &str = "example:bench[facing=east]";
    thread_local! {
        static EVENTS: RefCell<Vec<MovementEvent>> = const { RefCell::new(Vec::new()) };
    }

    fn setup(registrar: &mut dyn Registrar) {
        registrar.block_key(BLOCK);
        api::register_movement_behaviour(registrar, BLOCK, |_, context, event| {
            assert_eq!(context.local, [0; 3]);
            EVENTS.with_borrow_mut(|events| events.push(event));
        })
        .unwrap();
        api::register_attachment(registrar, BLOCK, |properties, face| {
            face == Direction::West
                && properties
                    .iter()
                    .any(|(key, value)| key == "facing" && value == "east")
        })
        .unwrap();
        api::register_seat(registrar, BLOCK).unwrap();
        api::register_simple_storage(registrar, BLOCK).unwrap();
        api::register_moving_interaction(registrar, BLOCK, |_, query| query.local == [1; 3])
            .unwrap();
        api::controlled(registrar, "minecraft:diamond").unwrap();
        assert!(matches!(
            api::register_seat(registrar, "create:stone"),
            Err(RegisterError::ReservedNamespace { .. })
        ));
        assert!(matches!(
            api::register_seat(registrar, "bad id"),
            Err(RegisterError::InvalidId { .. })
        ));
    }

    #[test]
    fn addon_actor_moves_and_its_storage_lands() {
        use MovementEvent::*;
        isolated_assembly(
            "glue::contraptions::addon::tests::addon_actor_moves_and_its_storage_lands",
            || {
                let (mut server, world) = TestServer::with_extra_states(&[], &[(STATE, 0)], setup);
                let state = server.state(STATE);
                let origin = [5, 64, 5];
                let destination = [6, 64, 5];
                let stack = server.stack("minecraft:diamond", 3);
                server.block_items.push((state.block(), stack.item()));
                server.container(origin, STATE, 9);
                server.put_slot(origin, 0, Some(stack.clone()));
                server.container(destination, STATE, 9);
                server.join(42);
                with_test_world(world, || {
                    assert!(moving_seats::is_seat(&server, state));
                    let mut level = server.level();
                    assert_eq!(found(&level, origin).unwrap().attached, Dir::West.bit());
                    let player = level.host.player(42).unwrap();
                    assert!(!interact(&mut level, player, Hand::Main, state, [0; 3]));
                    assert!(interact(&mut level, player, Hand::Main, state, [1; 3]));
                    let blocks = [([0; 3], num(state))];
                    let mut carried = actors::structure_actors(&*level.host, &blocks, unnum);
                    assert_eq!(carried.actors.len(), 1);
                    assert_eq!(carried.actors[0].disabled_via(), "minecraft:diamond");
                    carried.disabled.push(Some("minecraft:diamond".into()));
                    actors::apply_disabled(&mut carried);
                    actors::tick_actors(&mut level, origin, &mut carried, origin.map(f64::from));
                    EVENTS.with_borrow(|events| assert!(events.is_empty()));
                    carried.disabled.clear();
                    create_engine::actors::set_active(
                        &mut carried.actors,
                        &None,
                        true,
                        &mut Vec::new(),
                    );
                    let (_, failed) = actors::carry_storage(&mut level, origin, origin, &blocks);
                    assert!(failed.is_empty());
                    assert_eq!(
                        actors::carried_storage(0, origin).unwrap()[0].1[0],
                        Some(stack.clone())
                    );
                    for pos in [origin, destination, destination] {
                        actors::tick_actors(&mut level, origin, &mut carried, pos.map(f64::from));
                    }
                    actors::stop(&mut level, origin, &mut carried);
                    EVENTS.with_borrow(|events| {
                        assert_eq!(
                            *events,
                            [
                                StartMoving,
                                Tick,
                                VisitNewPosition(destination),
                                Tick,
                                Tick,
                                StopMoving
                            ]
                        )
                    });
                    actors::release_storage(&mut level, origin, |_| destination, |_| true);
                    assert_eq!(server.barrel_slot(origin), None);
                    assert_eq!(server.barrel_slot(destination), Some(&stack));
                });
            },
        );
    }

    #[test]
    fn a_panicking_callback_leaves_the_contraption_and_the_blocks_other_registrations() {
        isolated_assembly(
            "glue::contraptions::addon::tests::a_panicking_callback_leaves_the_contraption_and_the_blocks_other_registrations",
            || {
                const GOOD: &str = "example:good";
                let states = [(STATE, 0), (GOOD, 0)];
                let (mut server, world) = TestServer::with_extra_states(&[], &states, |r| {
                    r.block_key(BLOCK);
                    r.block_key(GOOD);
                    api::register_movement_behaviour(r, BLOCK, |_, _, event| {
                        EVENTS.with_borrow_mut(|events| events.push(event));
                        assert_eq!(event, MovementEvent::StartMoving, "boom");
                    })
                    .unwrap();
                    api::register_movement_behaviour(r, GOOD, |_, _, event| {
                        EVENTS.with_borrow_mut(|events| events.push(event));
                    })
                    .unwrap();
                    api::register_seat(r, BLOCK).unwrap();
                    api::register_moving_interaction(r, BLOCK, |_, _| true).unwrap();
                    api::register_moving_interaction(r, GOOD, |_, _| panic!("boom")).unwrap();
                    api::register_attachment(r, BLOCK, |_, face| {
                        assert_ne!(face, Direction::West, "boom");
                        true
                    })
                    .unwrap();
                });
                server.join(42);
                let [bad, good] = [STATE, GOOD].map(|state| server.state(state));
                with_test_world(world, || {
                    let mut level = server.level();
                    let player = level.host.player(42).unwrap();
                    let blocks = [([0; 3], num(bad)), ([1, 0, 0], num(good))];
                    let mut carried = actors::structure_actors(&*level.host, &blocks, unnum);
                    assert_eq!(carried.actors.len(), 2);
                    let origin = [5, 64, 5];
                    for _ in 0..2 {
                        let at = origin.map(f64::from);
                        actors::tick_actors(&mut level, origin, &mut carried, at);
                    }
                    actors::stop(&mut level, origin, &mut carried);
                    use MovementEvent::{StartMoving, StopMoving, Tick};
                    EVENTS.with_borrow(|events| {
                        assert_eq!(
                            *events,
                            [StartMoving, Tick, StartMoving, Tick, Tick, StopMoving]
                        )
                    });
                    let assembled = actors::structure_actors(&*level.host, &blocks, unnum);
                    assert_eq!(assembled.actors.len(), 1, "no actor on a new contraption");
                    // Each registration of a block is its own.
                    assert_eq!(attached(BLOCK, &[]), 0);
                    assert!(Role::Attachment.dropped(BLOCK));
                    assert!(moving_seats::is_seat(&*level.host, bad));
                    assert!(interact(&mut level, player, Hand::Main, bad, [0; 3]));
                    assert!(!interact(&mut level, player, Hand::Main, good, [0; 3]));
                    assert!(of(&*level.host, good).interaction.is_none());
                });
            },
        );
    }

    /// What an actor's callback saw: the event, whether it stalled and the count it kept.
    type Seen = (MovementEvent, bool, i32);
    thread_local! {
        static SEEN: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
    }

    fn count(context: &MovementContext) -> i32 {
        match context.data().get(&"n".into()) {
            Some(Tag::Int(n)) => *n,
            _ => 0,
        }
    }

    /// Digs as a drill does: stalls at the cell it reaches for two more ticks, then collects.
    fn dig(host: &mut dyn crate::platform::ServerHost, c: &MovementContext, event: MovementEvent) {
        let n = count(c);
        SEEN.with_borrow_mut(|seen| seen.push((event, c.stalled(), n)));
        match event {
            MovementEvent::VisitNewPosition(_) => c.set_stalled(true),
            MovementEvent::Tick if c.stalled() => {
                c.set_data(Compound::from([("n".into(), Tag::Int(n + 1))]));
                if n == 2 {
                    c.set_stalled(false);
                    let diamond = host
                        .item_key(&crate::platform::Identifier::parse("minecraft:diamond").unwrap())
                        .unwrap();
                    let stack = crate::platform::ItemStack::new(diamond, 70).unwrap();
                    c.collect_or_drop(host, stack);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn an_addon_actor_stalls_keeps_its_data_through_a_save_and_collects() {
        use MovementEvent::*;
        isolated_assembly(
            "glue::contraptions::addon::tests::an_addon_actor_stalls_keeps_its_data_through_a_save_and_collects",
            || {
                let (mut server, world) = TestServer::with_extra_states(&[], &[(STATE, 0)], |r| {
                    r.block_key(BLOCK);
                    api::register_movement_behaviour(r, BLOCK, dig).unwrap();
                    api::register_simple_storage(r, BLOCK).unwrap();
                });
                let state = server.state(STATE);
                let (key, loaded) = ([5, 64, 5], [9, 64, 9]);
                server.container(key, STATE, 1);
                with_test_world(world, || {
                    let mut lv = server.level();
                    // The storage is one block, the actor another: its data has no other entry.
                    let blocks = [([0; 3], num(state)), ([0, 1, 0], num(state))];
                    let found = |lv: &ServerLevel<'_>| {
                        let mut c = actors::structure_actors(&*lv.host, &blocks, unnum);
                        c.actors.remove(0);
                        c
                    };
                    let mut carried = found(&lv);
                    actors::carry_storage(&mut lv, key, key, &blocks[..1]);
                    let at = |x: i32| [x, 64, 5].map(f64::from);
                    assert!(!actors::tick_actors(&mut lv, key, &mut carried, at(5)));
                    assert!(actors::tick_actors(&mut lv, key, &mut carried, at(6)));

                    // Saved and loaded there: it stalls on, with what it had counted.
                    let saved = actors::storage_to_nbt(&lv, key);
                    actors::storage_from_nbt(&lv, loaded, saved.as_ref());
                    let mut carried = found(&lv);
                    assert!(actors::tick_actors(&mut lv, loaded, &mut carried, at(6)));
                    assert!(!actors::tick_actors(&mut lv, loaded, &mut carried, at(6)));
                    let cell = VisitNewPosition([6, 65, 5]);
                    assert_eq!(
                        SEEN.take(),
                        [
                            (StartMoving, false, 0),
                            (Tick, false, 0),
                            (cell, false, 0),
                            (Tick, true, 0),
                            (StartMoving, true, 1),
                            (Tick, true, 1),
                            (Tick, true, 2),
                        ]
                    );
                    // 64 fit into the storage's one slot, the rest dropped where it is.
                    let stored = actors::carried_storage(0, loaded).unwrap();
                    assert_eq!(stored[0].1[0].as_ref().map(|s| s.count()), Some(64));

                    // Turned off, it lets go and keeps its data; landed, nothing is left of it.
                    assert!(actors::tick_actors(&mut lv, loaded, &mut carried, at(7)));
                    let _ = actors::set_actors_active(&mut lv, loaded, &mut carried, &None, false);
                    let kept = actors::actor_memory(0, loaded, [0, 1, 0]);
                    assert!(!kept.stall && !kept.data.is_empty(), "{kept:?}");
                    assert!(!actors::tick_actors(&mut lv, loaded, &mut carried, at(7)));
                    let _ = actors::set_actors_active(&mut lv, loaded, &mut carried, &None, true);
                    actors::tick_actors(&mut lv, loaded, &mut carried, at(7));
                    actors::land(&mut lv, loaded, &mut carried);
                    assert_eq!(
                        actors::actor_memory(0, loaded, [0, 1, 0]),
                        actors::Memory::default()
                    );
                });
                assert_eq!(server.dropped.len(), 1, "{:?}", server.dropped);
            },
        );
    }

    #[test]
    fn a_callback_that_panics_while_it_stalls_lets_the_contraption_go() {
        isolated_assembly(
            "glue::contraptions::addon::tests::a_callback_that_panics_while_it_stalls_lets_the_contraption_go",
            || {
                let (mut server, world) = TestServer::with_extra_states(&[], &[(STATE, 0)], |r| {
                    r.block_key(BLOCK);
                    api::register_movement_behaviour(r, BLOCK, |_, c, event| {
                        assert!(!c.stalled() || event != MovementEvent::Tick, "boom");
                        c.set_stalled(event == MovementEvent::Tick);
                    })
                    .unwrap();
                });
                let state = server.state(STATE);
                with_test_world(world, || {
                    let mut lv = server.level();
                    let mut carried =
                        actors::structure_actors(&*lv.host, &[([0; 3], num(state))], unnum);
                    let key = [5, 64, 5];
                    let at = key.map(f64::from);
                    let ticks =
                        [(); 3].map(|()| actors::tick_actors(&mut lv, key, &mut carried, at));
                    assert_eq!(ticks, [true, false, false]);
                    assert_eq!(
                        actors::actor_memory(0, key, [0; 3]),
                        actors::Memory::default()
                    );
                });
            },
        );
    }

    /// The amounts in the tanks, what was drained of a fluid none holds and of the first one's,
    /// and where the actor was.
    type Read = (Vec<u32>, u32, u32, [f64; 3]);

    #[test]
    fn an_addon_actor_reads_and_drains_its_structures_fluids_and_works_at_its_active_area() {
        use create_engine::tank::{Fluid, Multi, Tank};
        isolated_assembly(
            "glue::contraptions::addon::tests::an_addon_actor_reads_and_drains_its_structures_fluids_and_works_at_its_active_area",
            || {
                thread_local! {
                    static READ: RefCell<Vec<Read>> =
                        const { RefCell::new(Vec::new()) };
                }
                let (mut server, world) = TestServer::with_extra_states(&[], &[(STATE, 0)], |r| {
                    r.block_key(BLOCK);
                    api::register_active_area(r, BLOCK, |props| {
                        let east = props.iter().any(|(k, v)| k == "facing" && v == "east");
                        [if east { 2.0 } else { f64::NAN }, 0.0, 0.0]
                    })
                    .unwrap();
                    api::register_movement_behaviour(r, BLOCK, |host, c, event| {
                        if event != MovementEvent::Tick {
                            return;
                        }
                        let fluids = c.fluids(host);
                        let lava = crate::platform::Identifier::parse("minecraft:lava").unwrap();
                        let lava = host.fluid_key(&lava.to_string()).unwrap();
                        let wrong = c.drain_fluid(host, &crate::platform::FluidStack::new(lava, 5));
                        let some = fluids.first().map(|f| f.with_amount(1_500));
                        let drained = some.map_or(0, |f| c.drain_fluid(host, &f));
                        assert!(c.block_data(host).is_none());
                        READ.with_borrow_mut(|read| {
                            let amounts = fluids.iter().map(|f| f.amount).collect();
                            read.push((amounts, wrong, drained, c.position));
                        });
                    })
                    .unwrap();
                });
                server.resolve_fluids(&["minecraft:water", "minecraft:lava"]);
                let state = server.state(STATE);
                with_test_world(world, || {
                    let mut lv = server.level();
                    let key = [5, 64, 5];
                    let tank = actors::saved_test_tank(Multi {
                        width: 1,
                        height: 1,
                        window: false,
                        tank: Tank {
                            fluid: Some(Fluid::Water),
                            amount: 2_000,
                        },
                    });
                    actors::storage_from_nbt(&lv, key, Some(&tank));
                    // Not where the tank is, whose entry is another block's.
                    let blocks = [([0, 7, 0], num(state))];
                    let mut carried = actors::structure_actors(&*lv.host, &blocks, unnum);
                    for _ in 0..3 {
                        actors::tick_actors(&mut lv, key, &mut carried, key.map(f64::from));
                    }
                    let at = [7.5, 71.5, 5.5];
                    assert_eq!(
                        READ.take(),
                        [
                            (vec![2_000], 0, 1_500, at),
                            (vec![500], 0, 500, at),
                            (vec![], 0, 0, at)
                        ]
                    );
                });
            },
        );
    }
}
