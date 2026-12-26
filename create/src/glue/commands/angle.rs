//! `/create util angle` (`CameraAngleCommand`, `CameraAngleAnimationService`). Create runs it on the
//! client that types it and passes over the players it names; here the server does, and tells each of
//! theirs.

use super::{Answer, gone, text};
use crate::platform::wire::{Reader, Writer};
use crate::platform::{ClientHost, CommandArgumentValue, CommandInvocation, ServerHost, Text};
use create_engine::camera_angle::{CameraAngles, Mode, Order};
use std::cell::RefCell;

pub(super) const CHANNEL: &str = "create:camera_angle";

pub(super) fn run(host: &mut dyn ServerHost, call: &CommandInvocation, what: &str) -> Answer {
    let number = |name| match call.argument(name) {
        Some(&CommandArgumentValue::Number(n)) => Some(n as f32),
        _ => None,
    };
    let order = match (what, number("degrees")) {
        ("yaw", Some(to)) => Order::Yaw(to),
        ("pitch", Some(to)) => Order::Pitch(to),
        ("mode", _) => {
            let speed = number("speed");
            if let Some(low) = speed.filter(|s| *s < 0.0) {
                let bounds = [0.0, low].map(|v| Text::literal(format!("{v:?}")));
                return Err(Box::new(Text::translate(
                    "argument.float.low",
                    bounds.to_vec(),
                )));
            }
            match Mode::named(text(call, "mode")?) {
                Some(mode) => Order::Mode(mode, speed),
                None => return gone(),
            }
        }
        _ => return gone(),
    };
    let Some(CommandArgumentValue::Players(players)) = call.argument("players") else {
        return gone();
    };
    crate::glue::net::send_to_players(host, players, CHANNEL, &encode(order));
    Ok(1)
}

fn encode(order: Order) -> Vec<u8> {
    let (kind, value) = match order {
        Order::Yaw(to) => (0, Some(to)),
        Order::Pitch(to) => (1, Some(to)),
        Order::Mode(Mode::Linear, speed) => (2, speed),
        Order::Mode(Mode::Exponential, speed) => (3, speed),
    };
    let mut w = Writer::new();
    w.put_bytes(&[kind]);
    w.put_bytes(&value.unwrap_or(f32::NAN).to_le_bytes());
    w.into_bytes()
}

fn decode(data: &[u8]) -> Option<Order> {
    let mut r = Reader::new(data);
    let kind = r.take_bytes(1).ok()?[0];
    let value = f32::from_le_bytes(r.take_bytes(4).ok()?.try_into().ok()?);
    let finite = value.is_finite();
    let speed = (finite && value >= 0.0).then_some(value);
    match kind {
        0 if finite => Some(Order::Yaw(value)),
        1 if finite => Some(Order::Pitch(value)),
        2 => Some(Order::Mode(Mode::Linear, speed)),
        3 => Some(Order::Mode(Mode::Exponential, speed)),
        _ => None,
    }
}

thread_local! {
    static ANGLES: RefCell<CameraAngles> = RefCell::default();
}

fn view(host: &dyn ClientHost) -> Option<[f32; 2]> {
    host.local_player()?.entity().rotation(host)
}

pub(super) fn received(host: &dyn ClientHost, data: &[u8]) {
    if let (Some(order), Some(view)) = (decode(data), view(host)) {
        ANGLES.with_borrow_mut(|a| a.order(order, view));
    }
}

pub(super) fn client_tick() {
    ANGLES.with_borrow_mut(CameraAngles::tick);
}

pub(super) fn client_reset() {
    ANGLES.with_borrow_mut(CameraAngles::stop);
}

pub(super) fn frame(host: &mut dyn ClientHost, partial: f32) {
    let Some(now) = view(&*host) else {
        return;
    };
    if let Some([yaw, pitch]) = ANGLES.with_borrow_mut(|a| a.view(partial, now)) {
        let _ = host.set_local_rotation(yaw, pitch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_reaches_the_client_as_it_was_given() {
        for order in [
            Order::Yaw(-90.5),
            Order::Pitch(12.0),
            Order::Mode(Mode::Linear, None),
            Order::Mode(Mode::Exponential, Some(0.0)),
        ] {
            assert_eq!(decode(&encode(order)), Some(order));
        }
        for bad in [f32::NAN, f32::INFINITY] {
            assert_eq!(decode(&encode(Order::Yaw(bad))), None);
        }
        assert_eq!(decode(&[0, 1]), None);
    }
}
