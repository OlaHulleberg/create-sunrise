use crate::api::contraptions::{
    AttachmentFn, InteractionFn, MovementContext, MovementEvent, MovementFn, MovingInteraction,
    RegisterError,
};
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

pub(super) fn entry(name: &str) -> Entry {
    BLOCKS
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .get(name)
        .copied()
        .unwrap_or_default()
}

pub(super) fn of(host: &dyn Host, state: BlockState) -> Entry {
    state.block().id(host).map(entry).unwrap_or_default()
}

pub(super) fn attached(name: &str, props: &[(String, String)]) -> u8 {
    let Some(check) = entry(name).attached else {
        return 0;
    };
    Dir::ALL
        .into_iter()
        .filter(|dir| check(props, Direction::ALL[*dir as usize]))
        .fold(0, |mask, dir| mask | dir.bit())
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
    if !callback(lv.host, &query) {
        return false;
    }
    if let Some(living) = lv.host.living(player.entity()) {
        let _ = living.swing(lv.host, hand, true);
    }
    true
}

fn context(lv: &ServerLevel<'_>, actor: &Actor) -> Option<(MovementFn, MovementContext)> {
    let Kind::Addon { state } = actor.kind else {
        return None;
    };
    let state = super::unnum(state)?;
    Some((
        of(&*lv.host, state).movement?,
        MovementContext {
            level: lv.level,
            state,
            local: actor.local,
            position: actor.position?,
            motion: actor.motion,
            relative_motion: actor.relative_motion,
        },
    ))
}

pub(super) fn tick(lv: &mut ServerLevel<'_>, actor: &mut Actor, position: [f64; 3]) {
    let Some((start, visit)) = actor.tick_addon(position) else {
        return;
    };
    let Some((callback, query)) = context(lv, actor) else {
        return;
    };
    if start {
        callback(lv.host, &query, MovementEvent::StartMoving);
    }
    if let Some(cell) = visit {
        callback(lv.host, &query, MovementEvent::VisitNewPosition(cell));
    }
    callback(lv.host, &query, MovementEvent::Tick);
}

pub(super) fn stop(lv: &mut ServerLevel<'_>, actor: &mut Actor) {
    if let Some((callback, query)) = context(lv, actor) {
        actor.stop(&mut Vec::new());
        callback(lv.host, &query, MovementEvent::StopMoving);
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
}
