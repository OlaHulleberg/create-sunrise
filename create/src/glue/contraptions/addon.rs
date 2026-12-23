use crate::api::contraptions::{
    AttachmentFn, ContraptionRef, ContraptionUse, InteractionFn, MovementContext, MovementEvent,
    MovementFn, MovingInteraction, RegisterError,
};
use crate::glue::addon_calls::Role;
use crate::glue::names::Named as _;
use crate::glue::server::ServerLevel;
use crate::platform::{BlockState, Direction, Hand, Host, PlayerRef};
use create_engine::actors::{Actor, Kind};
use create_engine::kinetics::Dir;
use std::collections::BTreeMap;
use std::sync::RwLock;

#[derive(Clone, Copy, Default)]
pub(crate) struct Entry {
    pub movement: Option<MovementFn>,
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
    entry.interaction = entry
        .interaction
        .filter(|_| !Role::MovingInteraction.dropped(name));
    entry.attached = entry.attached.filter(|_| !Role::Attachment.dropped(name));
    entry
}

pub(super) fn of(host: &dyn Host, state: BlockState) -> Entry {
    state.block().id(host).map(entry).unwrap_or_default()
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

fn context(lv: &ServerLevel<'_>, actor: &Actor) -> Option<Movement> {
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
        },
    })
}

pub(super) fn tick(lv: &mut ServerLevel<'_>, actor: &mut Actor, position: [f64; 3]) {
    let Some((start, visit)) = actor.tick_addon(position) else {
        return;
    };
    let Some(movement) = context(lv, actor) else {
        return;
    };
    if start {
        movement.call(lv, MovementEvent::StartMoving);
    }
    if let Some(cell) = visit {
        movement.call(lv, MovementEvent::VisitNewPosition(cell));
    }
    movement.call(lv, MovementEvent::Tick);
}

pub(super) fn stop(lv: &mut ServerLevel<'_>, actor: &mut Actor) {
    if let Some(movement) = context(lv, actor) {
        actor.stop(&mut Vec::new());
        movement.call(lv, MovementEvent::StopMoving);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::contraptions as api;
    use crate::glue::contraptions::{actors, found, moving_seats, num, unnum};
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::Registrar;
    use std::cell::RefCell;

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
                    actors::cancel_actors(&mut level, origin, &mut carried);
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
                    actors::cancel_actors(&mut level, origin, &mut carried);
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
}
