//! The view of a client's player on a moving structure's seat (`create_engine::seated_view`): each
//! frame it turns with the structure as that is drawn, and on a train the third-person camera
//! moves away. `/create util camera` sets how far (`CameraDistanceCommand`).
//!
//! Create turns the player by a bearing's or a cart's whole turn each tick and lets the game ease
//! the camera to it. `set_local_rotation` moves the last tick's look along, so here the turn is
//! taken between the ticks instead.

use super::colliders::Source;
use super::contacts;
use crate::glue::config;
use crate::glue::trains;
use crate::platform::text::TextStyle;
use crate::platform::{
    CameraDistanceEvent, ClientCommandRegistration, ClientHost, Command, CommandArgumentValue, Text,
};
use create_engine::seated_view::{CameraZoom, Facing, SeatedView};
use std::cell::{Cell, RefCell};

/// What the player rides: the seat's stand-in, the structure's carrier and what draws it.
type Ride = (u32, u32, Source);

thread_local! {
    static RIDE: Cell<Option<Ride>> = const { Cell::new(None) };
    static VIEW: RefCell<SeatedView> = RefCell::default();
    static ZOOM: RefCell<CameraZoom> = RefCell::default();
}

/// The farthest `Hooks::camera_distance` takes, in blocks.
const FARTHEST: f32 = 1024.0;

fn vehicle(host: &dyn ClientHost) -> Option<u32> {
    Some(host.local_player()?.entity().vehicle(host)?.id())
}

pub(super) fn tick(host: &mut dyn ClientHost) {
    let on = vehicle(&*host);
    let ride = on.and_then(|stand| {
        let found = contacts::seat_of(host, stand).map(|(carrier, s)| (stand, carrier, s));
        found.or_else(|| RIDE.get().filter(|r| r.0 == stand))
    });
    RIDE.set(ride);
    let carriage = matches!(ride, Some((_, _, Source::Carriage(..))));
    let zoom = config::client().mounted_zoom_multiplier;
    ZOOM.with_borrow_mut(|z| z.tick(on.map(|stand| (stand, carriage)), zoom));
}

fn facing(host: &mut dyn ClientHost, ride: Ride, partial: f32) -> Option<Facing> {
    let (_, carrier, source) = ride;
    match source {
        Source::Carriage(train, car) => Some(Facing::carriage(&trains::carriage_frame(
            train, car, partial,
        )?)),
        Source::Anchor(..) => {
            let now = host.level(host.dimension())?.game_time(&*host)?;
            Some(Facing::anchored(&source.pose(now, partial)?))
        }
        Source::Carrier => trains::cart_facing(host, carrier, partial),
    }
}

/// A frame is about to be drawn at `partial` into the frames after the last tick.
pub(super) fn frame(host: &mut dyn ClientHost, partial: f32) {
    let turning = config::client().rotate_when_seated;
    let Some(ride) = RIDE.get().filter(|_| turning) else {
        return VIEW.with_borrow_mut(SeatedView::left);
    };
    if vehicle(&*host) != Some(ride.0) {
        return VIEW.with_borrow_mut(SeatedView::left);
    }
    let look = host
        .local_player()
        .and_then(|p| p.entity().rotation(&*host));
    let (Some(look), Some(now)) = (look, facing(host, ride, partial)) else {
        return;
    };
    if let Some([yaw, pitch]) = VIEW.with_borrow_mut(|v| v.frame(ride.0, now, look)) {
        let _ = host.set_local_rotation(yaw, pitch);
    }
}

/// `CameraMixin`.
pub(super) fn camera_distance(event: &mut CameraDistanceEvent<'_>) {
    let multiplier = ZOOM.with_borrow(|z| z.multiplier(event.partial));
    if multiplier != 1.0 {
        event.distance = (event.distance * multiplier).min(FARTHEST.max(event.distance));
    }
}

pub(super) fn client_commands(commands: &mut Vec<ClientCommandRegistration>) {
    let zoom = |multiplier: f32| ZOOM.with_borrow_mut(|z| z.zoom_out(multiplier));
    for root in ["create util", "create u", "c util", "c u"] {
        commands.push(
            Command::new(&format!("{root} camera reset")).executes_client(move |_, _| {
                zoom(1.0);
                Some(1)
            }),
        );
        let usage = format!("{root} camera <multiplier:number>");
        commands.push(Command::new(&usage).executes_client(move |host, call| {
            let Some(&CommandArgumentValue::Number(multiplier)) = call.argument("multiplier")
            else {
                return None;
            };
            if multiplier < 1.0 {
                let bounds = [1.0, multiplier].map(|v| Text::literal(format!("{v:?}")));
                let mut style = TextStyle::default();
                style.color = Some("red".to_owned());
                let low = Text::translate("argument.float.low", bounds.to_vec());
                let _ = host.chat_line(low.with_style(style));
                return Some(0);
            }
            zoom(multiplier as f32);
            Some(1)
        }));
    }
}

/// The client left its level. The camera's distance goes on into the next, as Create's does.
pub(super) fn client_reset() {
    RIDE.set(None);
    VIEW.take();
}

pub(super) fn logged_out() {
    ZOOM.with_borrow_mut(CameraZoom::logged_out);
}
