use crate::api::contraptions::{
    ActiveAreaFn, AttachmentFn, ContraptionRef, ContraptionUse, InteractionFn, MountedItemsFn,
    MovementContext, MovementEvent, MovementFn, MovingInteraction, RegisterError,
};
use crate::glue::addon_calls::Role;
use crate::glue::names::Named as _;
use crate::glue::server::ServerLevel;
use crate::platform::{BlockState, Direction, Hand, Host, PlayerRef};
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
    pub render: Option<Renderer>,
    pub unsupportive: Option<AttachmentFn>,
    pub seat: bool,
    pub storage: Option<create_engine::mounted_menu::Storage>,
    pub door: bool,
    pub always_on: bool,
    /// Its items stay the addon's own while it rides ([`super::mounted_items`]).
    pub items: Option<MountedItemsFn>,
    pub no_fallback: bool,
}

/// How a block draws itself on a moving structure, and whether its block entity's renderer does too.
#[derive(Clone, Copy)]
pub(crate) struct Renderer {
    pub render: crate::api::contraptions::render::MovementRenderFn,
    pub block_entity: bool,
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
    entry.unsupportive = entry
        .unsupportive
        .filter(|_| !Role::Unsupportive.dropped(name));
    entry.items = entry.items.filter(|_| !Role::MountedItems.dropped(name));
    entry.render = entry
        .render
        .filter(|_| !Role::MovementRenderer.dropped(name));
    entry
}

/// Whether block `name` is an addon's sliding door (`SlidingDoorMovementBehaviour`).
pub(crate) fn is_door(name: &str) -> bool {
    let blocks = BLOCKS.read().unwrap_or_else(|error| error.into_inner());
    blocks.get(name).is_some_and(|entry| entry.door)
}

/// Whether any addon has a sliding door.
pub(super) fn any_door() -> bool {
    let blocks = BLOCKS.read().unwrap_or_else(|error| error.into_inner());
    blocks.values().any(|entry| entry.door)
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
    let role = Role::Attachment;
    faces(entry(name).attached, role, "attached", name, props)
}

/// The faces block `name` pushes nothing with (`register_unsupportive`), a `Dir::bit` each.
pub(super) fn unsupportive(name: &str, props: &[(String, String)]) -> u8 {
    let role = Role::Unsupportive;
    faces(entry(name).unsupportive, role, "unsupportive", name, props)
}

/// The faces `check` says yes to; none once it panicked.
fn faces(
    check: Option<AttachmentFn>,
    role: Role,
    what: &str,
    name: &str,
    props: &[(String, String)],
) -> u8 {
    let Some(check) = check else {
        return 0;
    };
    let towards = |dir: Dir| role.call(name, what, || check(props, Direction::ALL[dir as usize]));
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
    clicked: super::actors::Clicked,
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
        dim: lv.dim,
        clicked,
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
    let query = context_in(lv, key, actor, super::unnum(state)?)?;
    let block = query.state.block().name(&*lv.host);
    Some(Movement {
        callback: entry(&block).movement?,
        block,
        query,
    })
}

/// `actor`'s context as it is now, for an addon's callback about one of Create's own actors.
pub(super) fn context_of(
    lv: &ServerLevel<'_>,
    key: [i32; 3],
    actor: &Actor,
) -> Option<MovementContext> {
    let state = super::actors::riding_block(lv.dim, key, actor.local)?;
    context_in(lv, key, actor, state)
}

fn context_in(
    lv: &ServerLevel<'_>,
    key: [i32; 3],
    actor: &Actor,
    state: BlockState,
) -> Option<MovementContext> {
    Some(MovementContext {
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
        data: RefCell::new(super::actors::actor_data(lv.dim, key, actor.local)),
        turns: actor.turns,
        dispensing: RefCell::default(),
    })
}

/// What the callbacks left in `query` is `actor`'s now (`MovementContext.stall`, `data`).
fn keep(lv: &ServerLevel<'_>, key: [i32; 3], actor: &mut Actor, query: MovementContext) {
    actor.stall = query.stall.get();
    super::actors::set_actor_data(lv.dim, key, actor.local, query.data.into_inner());
}

/// `tickActors` for an addon's actor at `position`. Returns whether it stalls the contraption.
pub(super) fn tick(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    actor: &mut Actor,
    position: [f64; 3],
) -> bool {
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

/// `stopMoving` of an addon's actor of contraption `key`.
pub(super) fn stop(lv: &mut ServerLevel<'_>, key: [i32; 3], actor: &mut Actor) {
    if let Some(movement) = context(lv, key, actor) {
        actor.stop(&mut Vec::new());
        movement.call(lv, MovementEvent::StopMoving);
        keep(lv, key, actor, movement.query);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::contraptions as api;
    use crate::glue::contraptions::{actors, found, moving_seats, num, unnum};
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::{Compound, ItemStack, Registrar, Tag};

    const BLOCK: &str = "example:bench";
    const STATE: &str = "example:bench[facing=east]";
    const KEY: [i32; 3] = [5, 64, 5];
    const CLICKED: actors::Clicked = actors::Clicked::Anchored {
        anchor: KEY,
        key: KEY,
    };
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
                    assert!(!interact(
                        &mut level,
                        player,
                        Hand::Main,
                        CLICKED,
                        state,
                        [0; 3]
                    ));
                    assert!(interact(
                        &mut level,
                        player,
                        Hand::Main,
                        CLICKED,
                        state,
                        [1; 3]
                    ));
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

    /// An addon's block does what a funnel and a dropper do on a structure.
    #[test]
    fn an_addon_s_actor_reaches_the_storage_and_dispenses() {
        const NAME: &str =
            "glue::contraptions::addon::tests::an_addon_s_actor_reaches_the_storage_and_dispenses";
        isolated_assembly(NAME, || {
            const THROWER: &str = "example:thrower[facing=east]";
            const ID: &str = "example:thrower";
            let (mut s, world) = TestServer::with_extra_states(&[], &[(THROWER, 0)], |r| {
                r.block_key(ID);
                api::register_dispenser_storage(r, ID).unwrap();
                api::register_always_active(r, ID).unwrap();
                api::register_movement_behaviour(r, ID, |host, actor, event| {
                    let MovementEvent::VisitNewPosition(cell) = event else {
                        return;
                    };
                    assert_eq!(actor.items(host).len(), 1, "its own slots are not shared");
                    let none = actor.extract_item(host, 9, true, &mut |_| true);
                    assert_eq!(none, None, "there are 5 only");
                    let taken = actor.extract_item(host, 2, true, &mut |_| true).unwrap();
                    assert_eq!(taken.count(), 2);
                    assert_eq!(actor.insert_item(host, taken), None);
                    let mine = actor.own_items().unwrap()[1].clone().unwrap();
                    let left = actor.dispense(host, mine, cell);
                    assert!(actor.set_own_item(1, left));
                    assert!(!actor.set_own_item(9, None), "no such slot");
                })
                .unwrap();
            });
            let state = s.state(THROWER);
            let diamonds = |s: &TestServer, n| Some(s.stack("minecraft:diamond", n));
            let mut own = vec![None; 9];
            own[1] = diamonds(&s, 3);
            let own = actors::Stored {
                slots: own,
                internal: true,
                ..Default::default()
            };
            let chest = vec![diamonds(&s, 5), None].into();
            with_test_world(world, || {
                actors::set_carried_storage(0, KEY, vec![([0; 3], own), ([0, 1, 0], chest)]);
                let blocks = [([0; 3], num(state))];
                let mut carried = actors::structure_actors(&*s.level().host, &blocks, unnum);
                assert!(!carried.actors[0].controllable());
                for x in [5.0, 6.0] {
                    actors::tick_actors(&mut s.level(), KEY, &mut carried, [x, 64.0, 5.0]);
                }
                let now = actors::carried_storage(0, KEY).unwrap();
                assert_eq!(now[0].1[1], diamonds(&s, 2));
                assert_eq!(now[1].1[0], diamonds(&s, 5));
                assert_eq!(s.dropped_stacks, [s.stack("minecraft:diamond", 1)]);
                assert!(s.dropped_motions[0][0] > 0.0, "thrown the way it points");
            });
        });
    }

    /// The behaviours registered for two items call each other through the actor: each runs once,
    /// and the item is thrown out as any other then.
    #[test]
    fn a_registered_dispense_behaviour_is_not_called_from_within_itself() {
        const NAME: &str = "glue::contraptions::addon::tests::a_registered_dispense_behaviour_is_not_called_from_within_itself";
        isolated_assembly(NAME, || {
            const THROWER: &str = "example:thrower[facing=east]";
            const ID: &str = "example:thrower";
            let (mut s, world) = TestServer::with_extra_states_and_items(
                &[(THROWER, 0)],
                &["example:one", "example:two"],
                |r| {
                    r.block_key(ID);
                    api::register_dispenser_storage(r, ID).unwrap();
                    api::register_mounted_dispense(r, "example:one", |host, actor, stack, cell| {
                        EVENTS.with_borrow_mut(|e| e.push(MovementEvent::StartMoving));
                        let two = host
                            .item_key(&crate::platform::Identifier::parse("example:two").ok()?)?;
                        actor.dispense(host, ItemStack::new(two, 1)?, cell);
                        actor.dispense(host, stack, cell)
                    })
                    .unwrap();
                    api::register_mounted_dispense(r, "example:two", |host, actor, stack, cell| {
                        EVENTS.with_borrow_mut(|e| e.push(MovementEvent::StopMoving));
                        let one = host
                            .item_key(&crate::platform::Identifier::parse("example:one").ok()?)?;
                        actor.dispense(host, ItemStack::new(one, 1)?, cell);
                        actor.dispense(host, stack, cell)
                    })
                    .unwrap();
                    api::register_movement_behaviour(r, ID, |host, actor, event| {
                        if let MovementEvent::VisitNewPosition(cell) = event {
                            let mine = actor.own_items().unwrap()[0].clone().unwrap();
                            let left = actor.dispense(host, mine, cell);
                            assert!(actor.set_own_item(0, left));
                        }
                    })
                    .unwrap();
                },
            );
            let mut own = vec![None; 9];
            own[0] = Some(s.stack("example:one", 3));
            let own = actors::Stored {
                slots: own,
                internal: true,
                ..Default::default()
            };
            let state = s.state(THROWER);
            with_test_world(world, || {
                actors::set_carried_storage(0, KEY, vec![([0; 3], own)]);
                let blocks = [([0; 3], num(state))];
                let mut carried = actors::structure_actors(&*s.level().host, &blocks, unnum);
                for x in [5.0, 6.0] {
                    actors::tick_actors(&mut s.level(), KEY, &mut carried, [x, 64.0, 5.0]);
                }
                let now = actors::carried_storage(0, KEY).unwrap();
                assert_eq!(now[0].1[0], Some(s.stack("example:one", 2)));
                EVENTS.with_borrow(|e| {
                    assert_eq!(*e, [MovementEvent::StartMoving, MovementEvent::StopMoving]);
                });
                let thrown: Vec<_> = ["one", "two", "one"]
                    .map(|n| s.stack(&format!("example:{n}"), 1))
                    .into();
                assert_eq!(s.dropped_stacks, thrown);
            });
        });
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
                    assert!(interact(
                        &mut level,
                        player,
                        Hand::Main,
                        CLICKED,
                        bad,
                        [0; 3]
                    ));
                    assert!(!interact(
                        &mut level,
                        player,
                        Hand::Main,
                        CLICKED,
                        good,
                        [0; 3]
                    ));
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
                    let mut extras = Compound::new();
                    actors::extras_to_nbt(&mut extras, &carried);
                    actors::storage_from_nbt(&lv, loaded, saved.as_ref());
                    let extras = actors::extras_from_nbt(&*lv.host, &extras);
                    let mut carried = actors::with_extras(found(&lv), &extras);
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
                            (Tick, true, 1),
                            (Tick, true, 2),
                        ]
                    );
                    // 64 fit into the storage's one slot, the rest dropped where it is.
                    let stored = actors::carried_storage(0, loaded).unwrap();
                    assert_eq!(stored[0].1[0].as_ref().map(|s| s.count()), Some(64));

                    // Turned off, it lets go and keeps its data, which goes as its blocks go back.
                    assert!(actors::tick_actors(&mut lv, loaded, &mut carried, at(7)));
                    let _ = actors::set_actors_active(&mut lv, loaded, &mut carried, &None, false);
                    assert!(!carried.actors[0].stall);
                    assert!(!actors::actor_data(0, loaded, [0, 1, 0]).is_empty());
                    assert!(!actors::tick_actors(&mut lv, loaded, &mut carried, at(7)));
                    let _ = actors::set_actors_active(&mut lv, loaded, &mut carried, &None, true);
                    actors::tick_actors(&mut lv, loaded, &mut carried, at(7));
                    actors::stop(&mut lv, loaded, &mut carried);
                    actors::release(&mut lv, loaded, loaded, &mut carried, |_| true);
                    assert!(actors::actor_data(0, loaded, [0, 1, 0]).is_empty());
                });
                // What didn't fit, and as it landed on no storage block, what did.
                let dropped: Vec<u32> = server.dropped.iter().map(|d| d.1).collect();
                assert_eq!(dropped, [6, 64]);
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
                    assert!(!carried.actors[0].stall);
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
    const CLOSED: &str = "example:gate[open=false]";
    const OPEN: &str = "example:gate[open=true]";

    /// The other of a gate's two states.
    fn flipped(host: &dyn Host, state: BlockState) -> BlockState {
        use crate::platform::HostBlockStates as _;
        let facts = host.block_states();
        let open = host.block_state_string(state).unwrap().contains("true");
        let to = if open { "false" } else { "true" };
        state.with(&facts, "open", to).unwrap()
    }

    /// Flips itself on every cell it reaches, and has no block a cell above it.
    fn flip_on_visit(
        host: &mut dyn crate::platform::ServerHost,
        c: &MovementContext,
        event: MovementEvent,
    ) {
        if let MovementEvent::VisitNewPosition(_) = event {
            let now = c.block(c.local).expect("it is on the structure");
            let to = flipped(host, now);
            assert!(c.set_block(host, c.local, to));
            assert_eq!(c.block(c.local), Some(to), "read back at once");
            let above = [c.local[0], c.local[1] + 1, c.local[2]];
            assert_eq!(c.block(above), None);
            assert!(!c.set_block(host, above, to));
        }
    }

    fn gates(r: &mut dyn Registrar) {
        r.block_key("example:gate");
        api::register_movement_behaviour(r, "example:gate", flip_on_visit).unwrap();
        api::register_moving_interaction(r, "example:gate", |host, q| {
            // Both halves, as a door's.
            for local in [q.local, [0, 1, 0]] {
                let now = q.block(host, local).unwrap();
                let to = flipped(host, now);
                assert!(q.set_block(host, local, to));
            }
            assert!(q.block(host, [0, 9, 0]).is_none());
            !q.set_block(host, [0, 9, 0], q.state)
        })
        .unwrap();
    }

    #[test]
    fn an_addon_actor_and_a_click_change_the_blocks_of_a_moving_structure() {
        use create_engine::world::Moving;
        isolated_assembly(
            "glue::contraptions::addon::tests::an_addon_actor_and_a_click_change_the_blocks_of_a_moving_structure",
            || {
                let states = [(CLOSED, 0), (OPEN, 1)];
                let (mut server, world) = TestServer::with_extra_states(&[], &states, gates);
                server.join(42);
                let [closed, open] = [CLOSED, OPEN].map(|name| server.state(name));
                with_test_world(world, || {
                    let blocks = vec![([0; 3], num(closed)), ([0, 1, 0], num(open))];
                    let mut level = server.level();
                    let mut carried = actors::structure_actors(&*level.host, &blocks, unnum);
                    let moving = Moving {
                        anchor: KEY,
                        blocks,
                        facing: Some(Dir::East),
                        ..Moving::default()
                    };
                    crate::glue::world::with_world(|w| w.dims[0].pistons.insert(KEY, moving));
                    let blocks = || {
                        actors::structure_blocks(0, KEY)
                            .unwrap()
                            .into_iter()
                            .map(|(_, s)| unnum(s).unwrap())
                            .collect::<Vec<_>>()
                    };
                    // Only the lower one has nothing above it when the upper one is no actor.
                    carried.actors.remove(0);
                    for x in [5.0, 6.0] {
                        actors::tick_actors(&mut level, KEY, &mut carried, [x, 64.0, 5.0]);
                    }
                    assert_eq!(blocks(), [closed, closed], "kept by the piston");

                    let player = level.host.player(42).unwrap();
                    assert!(interact(
                        &mut level,
                        player,
                        Hand::Main,
                        CLICKED,
                        closed,
                        [0; 3]
                    ));
                    assert_eq!(blocks(), [open, open]);
                });
            },
        );
    }

    #[test]
    fn a_gantrys_blocks_are_lent_to_its_addons_actors_alone() {
        isolated_assembly(
            "glue::contraptions::addon::tests::a_gantrys_blocks_are_lent_to_its_addons_actors_alone",
            || {
                let states = [(CLOSED, 0), (OPEN, 1)];
                let (mut server, world) = TestServer::with_extra_states(&[], &states, gates);
                let [closed, open] = [CLOSED, OPEN].map(|name| num(server.state(name)));
                with_test_world(world, || {
                    let mut level = server.level();
                    let mut blocks = vec![([0; 3], closed), ([1, 0, 0], closed)];
                    let mut carried = actors::structure_actors(&*level.host, &blocks, unnum);
                    carried.actors.truncate(1);
                    let mut tick = |x| {
                        actors::with_blocks_lent(0, KEY, &mut blocks, &mut carried, |carried| {
                            actors::tick_actors(&mut level, KEY, carried, [x, 64.0, 5.0])
                        })
                        .1
                    };
                    assert_eq!(tick(5.0), []);
                    assert_eq!(tick(6.0), [([0; 3], open)]);
                    assert_eq!(blocks, [([0; 3], open), ([1, 0, 0], closed)]);
                    assert_eq!(actors::structure_blocks(0, KEY), None);
                });
            },
        );
    }

    /// `AbstractContraptionEntity.disassemble` stops the actors before `addBlocksToWorld`: what
    /// one changes in `StopMoving` lands.
    #[test]
    fn what_an_addons_actor_changes_as_it_stops_lands() {
        use crate::glue::contraptions::{bearings, lifts};
        use crate::glue::world::with_world;
        use create_engine::world as engine;
        isolated_assembly(
            "glue::contraptions::addon::tests::what_an_addons_actor_changes_as_it_stops_lands",
            || {
                let states = [(CLOSED, 0), (OPEN, 1)];
                let (mut server, world) = TestServer::with_extra_states(&[], &states, |r| {
                    r.block_key("example:gate");
                    api::register_movement_behaviour(r, "example:gate", |host, c, event| {
                        if event == MovementEvent::StopMoving {
                            let now = c.block(c.local).expect("it is on the structure");
                            let to = flipped(host, now);
                            assert!(c.set_block(host, c.local, to));
                        }
                    })
                    .unwrap();
                });
                let [closed, open] = [CLOSED, OPEN].map(|name| server.state(name));
                with_test_world(world, || {
                    let mut lv = server.level();
                    let written = std::collections::HashSet::new();
                    let ticked = |lv: &mut ServerLevel<'_>, key: [i32; 3], blocks: &[_]| {
                        let mut carried = actors::structure_actors(&*lv.host, blocks, unnum);
                        actors::tick_actors(lv, key, &mut carried, key.map(f64::from));
                        carried
                    };

                    let blocks = vec![([0, 1, 0], num(closed))];
                    let key = [0, 64, 0];
                    let moving = engine::Moving {
                        anchor: key,
                        carried: ticked(&mut lv, key, &blocks),
                        blocks: blocks.clone(),
                        facing: Some(Dir::Up),
                        ..Default::default()
                    };
                    bearings::land_removed_piston(&mut lv, key, moving, &written);
                    let landed = |lv: &ServerLevel<'_>, x: i32| {
                        (60..75).find_map(|y| lv.block_state([x, y, 0]).filter(|s| *s == open))
                    };
                    assert_eq!(landed(&lv, 0), Some(open), "piston");

                    let key = [4, 64, 0];
                    let carried = ticked(&mut lv, key, &blocks);
                    bearings::BEARING_CARRIED.with_borrow_mut(|c| c.insert((0, key), carried));
                    let bearing = engine::Windmill {
                        blocks: blocks.clone(),
                        sails: 0,
                        clockwise: true,
                        kind: engine::BearingKind::Mechanical,
                        turn: Default::default(),
                        stalled: false,
                        extras: Default::default(),
                        hinge: None,
                    };
                    bearings::land_removed(&mut lv, key, Some(Dir::Up), bearing, &written);
                    assert_eq!(landed(&lv, 4), Some(open), "bearing");

                    let key = [8, 64, 0];
                    let carried = ticked(&mut lv, key, &blocks);
                    lifts::put_lift(&mut lv, key, lifts::Hand::First, carried);
                    let column = create_engine::elevator::column_of([9, 64, 0], Dir::West);
                    let elevator = create_engine::elevator::Elevator::new(
                        64,
                        key,
                        3,
                        20,
                        column,
                        0,
                        blocks.clone(),
                        384,
                    );
                    let held = create_engine::lifts::Held::Elevator(elevator);
                    lifts::land_removed(&mut lv, key, held, &written);
                    assert_eq!(landed(&lv, 8), Some(open), "elevator");

                    let key = crate::glue::trains::cargo_key(7, 0);
                    let carried = ticked(&mut lv, key, &blocks);
                    crate::glue::trains::put_carriage_carried(&mut lv, key, carried);
                    let [was, now] = [closed, open].map(crate::glue::trains::car_id);
                    let mut cars = [vec![([0, 1, 0], was)]];
                    crate::glue::trains::actors::disassembled(&mut lv, 7, &mut cars);
                    assert_eq!(cars, [vec![([0, 1, 0], now)]], "train");

                    // A gantry's clients are told through its shaft.
                    let gantry = create_engine::gantry::Moving {
                        start: [12, 64, 0],
                        nth: 1,
                        carriage_facing: Dir::Up,
                        shaft_facing: Dir::East,
                        offset: 0.0,
                        per_tick: None,
                        axis_motion: 0.0,
                        blocks,
                        carried: Default::default(),
                        limit: None,
                    };
                    let key = gantry.key();
                    with_world(|w| w.dims[0].gantries.push(gantry));
                    assert_eq!(actors::gantry_shaft(0, key), Some([12, 63, 0]));
                    assert_eq!(actors::gantry_shaft(0, KEY), None);
                });
            },
        );
    }
}
