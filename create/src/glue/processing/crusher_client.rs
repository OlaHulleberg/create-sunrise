//! A client's part of the crushing wheels. The game moves a player, and the vehicle they steer, on
//! their own client, which so has to draw them in and slow them as the server does everything else
//! (`CrushingWheelControllerBlock.entityInside` and `CrushingWheelControllerBlockEntity.tick` run
//! on both sides). Whom a controller takes is the server's to say.

use super::crusher::{HEARD_KEY, valid_facing};
use crate::glue::states;
use crate::platform::{
    ClientHost, Compound, CrosshairTarget, EntityMoveEvent, EntityRef, InteractionKey, LevelRef,
    MoveCause, PlayerRef, Tag,
};
use create_engine::kinetics::Dir;
use create_engine::{Block, crusher};
use std::cell::Cell;

/// What the local player's client holds in a controller: the player or the vehicle they steer.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Held {
    pos: [i32; 3],
    facing: Dir,
    entity: u32,
    /// Its box is in the controller, so its next move is slowed (`makeStuckInBlock`).
    stuck: bool,
}

thread_local! {
    static HELD: Cell<Option<Held>> = const { Cell::new(None) };
}

pub(super) fn reset() {
    HELD.set(None);
}

/// Whether this client holds `entity` in the controller at `pos`, which so lets it through.
pub(super) fn holds(pos: [i32; 3], entity: u32) -> bool {
    HELD.get()
        .is_some_and(|h| h.pos == pos && h.entity == entity)
}

/// The crushing speed of a controller and whom it holds, as its server told (`tell_heard`).
fn told(data: &Compound) -> Option<(f32, u32)> {
    let Some(Tag::Compound(told)) = data.get(&HEARD_KEY.into()) else {
        return None;
    };
    let (Some(Tag::Float(speed)), Some(Tag::Int(entity))) =
        (told.get(&"S".into()), told.get(&"E".into()))
    else {
        return None;
    };
    Some((f32::from_bits(*speed), *entity as u32))
}

fn facing_at(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<Dir> {
    valid_facing(host, level.block_state(host, pos)?)
}

/// The end of the local player's tick, before the block entities' as in Create.
pub(super) fn player_ticked(host: &mut dyn ClientHost, player: PlayerRef) {
    if host.local_player() != Some(player) {
        return;
    }
    let held = held_now(&*host, player);
    HELD.set(held.map(|(h, _)| h));
    if let Some((h, Some(motion))) = held
        && let Some(entity) = host.entity(h.entity)
    {
        let _ = entity.set_delta_movement(host, motion);
    }
}

/// The player, or the vehicle they steer; none when they only ride.
fn steered(host: &dyn ClientHost, player: PlayerRef) -> Option<EntityRef> {
    let me = player.entity();
    match me.root_vehicle(host).filter(|v| *v != me) {
        Some(v) => v
            .controlling_passenger(host)
            .filter(|p| p.entity() == me)
            .map(|_| v),
        None => Some(me),
    }
}

/// What the client holds from now on, with its motion.
fn held_now(host: &dyn ClientHost, player: PlayerRef) -> Option<(Held, Option<[f64; 3]>)> {
    let entity = steered(host, player)?;
    let level = player.level(host)?;
    let body = Body {
        entity: entity.id(),
        bounds: entity.bounding_box(host)?,
        at: entity.position(host)?,
        sneaking: entity.is_shift_key_down(host) == Some(true),
    };
    hold(HELD.get(), &body, |pos| {
        let facing = facing_at(host, level, pos)?;
        let (speed, held) = told(&host.block_entity(level, pos)?.data(host)?)?;
        Some((facing, speed, held))
    })
}

struct Body {
    entity: u32,
    bounds: [[f64; 3]; 2],
    at: [f64; 3],
    sneaking: bool,
}

/// `body` in the controller that says it holds it, its box being there on this client too:
/// `working` gives a controller's facing, speed and whom it holds.
fn hold(
    before: Option<Held>,
    body: &Body,
    working: impl Fn([i32; 3]) -> Option<(Dir, f32, u32)>,
) -> Option<(Held, Option<[f64; 3]>)> {
    let holding = |pos| {
        working(pos)
            .filter(|w| w.2 == body.entity)
            .map(|(facing, speed, _)| (pos, facing, speed))
    };
    let (pos, facing, speed) = before
        .filter(|h| h.entity == body.entity && crusher::overlaps(h.pos, 0.5, body.bounds))
        .and_then(|h| holding(h.pos))
        .or_else(|| cells(body.bounds).find_map(holding))?;
    let held = Held {
        pos,
        facing,
        entity: body.entity,
        stuck: crusher::overlaps(pos, 0.0, body.bounds),
    };
    let motion =
        (speed != 0.0).then(|| crusher::hold(pos, facing, speed, body.at, body.sneaking).0);
    Some((held, motion))
}

/// The blocks a box is in.
fn cells([min, max]: [[f64; 3]; 2]) -> impl Iterator<Item = [i32; 3]> {
    let low = min.map(|v| (v + 1e-7).floor() as i32);
    let high = max.map(|v| (v - 1e-7).floor() as i32);
    (low[1]..=high[1]).flat_map(move |y| {
        (low[2]..=high[2]).flat_map(move |z| (low[0]..=high[0]).map(move |x| [x, y, z]))
    })
}

/// The slowed move of what this client holds (`Entity.move` with `stuckSpeedMultiplier`).
pub(super) fn moving(event: &mut EntityMoveEvent<'_>) {
    if event.cause == MoveCause::SelfMovement
        && let Some(h) = HELD.get()
        && h.stuck
        && h.entity == event.entity
    {
        crusher::slow(event.delta, h.facing);
        HELD.set(Some(Held { stuck: false, ..h }));
    }
}

/// Whether the attack or pick key is the controller's under the crosshair: Create's is air, which
/// stops a click and does nothing with it.
pub(super) fn swallows(host: &dyn ClientHost, key: InteractionKey) -> bool {
    key != InteractionKey::Use
        && matches!(host.crosshair_target(), Some(CrosshairTarget::Block { state, .. })
            if is_controller(state))
}

pub(crate) fn is_controller(state: crate::platform::BlockState) -> bool {
    state.block() == states::key(Block::CrushingWheelController)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: [i32; 3] = [10, 64, 21];

    fn body(y: f64) -> Body {
        Body {
            entity: 7,
            bounds: [[10.2, y, 21.2], [10.8, y + 1.8, 21.8]],
            at: [10.5, y, 21.5],
            sneaking: false,
        }
    }

    fn controller(held: u32) -> impl Fn([i32; 3]) -> Option<(Dir, f32, u32)> {
        move |pos| (pos == AT).then_some((Dir::Down, 0.32, held))
    }

    #[test]
    fn a_client_holds_itself_where_the_server_says_so() {
        let (held, motion) = hold(None, &body(64.8125), controller(7)).unwrap();
        assert_eq!((held.pos, held.entity, held.stuck), (AT, 7, true));
        let motion = motion.unwrap();
        assert!((motion[1] + 0.32).abs() < 1e-6, "{motion:?}");
        assert_eq!([motion[0], motion[2]], [0.0, 0.0]);
        assert_eq!(hold(None, &body(64.8125), controller(8)), None);
        assert_eq!(hold(None, &body(65.2), controller(7)), None);
    }

    #[test]
    fn it_lets_go_half_a_block_below() {
        let before = hold(None, &body(64.5), controller(7)).map(|h| h.0);
        let (held, _) = hold(before, &body(61.8), controller(7)).unwrap();
        assert!(!held.stuck);
        assert_eq!(hold(before, &body(61.6), controller(7)), None);
    }

    #[test]
    fn a_controller_that_holds_nobody_tells_none() {
        let mut told_of = Compound::from([("S".into(), Tag::Float(1.28f32.to_bits()))]);
        let of = |c: &Compound| {
            told(&Compound::from([(
                HEARD_KEY.into(),
                Tag::Compound(c.clone()),
            )]))
        };
        assert_eq!(of(&told_of), None);
        told_of.insert("E".into(), Tag::Int(7));
        assert_eq!(of(&told_of), Some((1.28, 7)));
    }
}
