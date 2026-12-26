//! `/create coupling` (`CouplingCommand`).

use super::{Answer, entity, gone, say};
use crate::glue::names::Named as _;
use crate::glue::server::ServerLevel;
use crate::glue::trains::{command_couple, couplings_of, uncouple};
use crate::platform::{CommandArgumentValue, CommandInvocation, EntityRef, ServerHost, Text};

fn refused<T>(line: impl Into<String>) -> Result<T, Box<Text>> {
    Err(Box::new(Text::literal(line.into())))
}

fn check(host: &dyn ServerHost, cart: EntityRef) -> Result<EntityRef, Box<Text>> {
    match cart.kind(host).map(|k| k.name(host)) {
        Some(kind) if kind.ends_with("minecart") => Ok(cart),
        _ => refused("Only Minecarts can be coupled"),
    }
}

/// What `act` does in the level `cart` is in.
fn there<R>(
    host: &mut dyn ServerHost,
    cart: EntityRef,
    act: impl FnOnce(&mut ServerLevel<'_>) -> R,
) -> Result<R, Box<Text>> {
    let level = cart.level(&*host);
    let id = level.and_then(|l| l.dimension().id(&*host).map(str::to_owned));
    match id.and_then(|id| Some(act(&mut ServerLevel::new(host, &id)?))) {
        Some(out) => Ok(out),
        None => gone(),
    }
}

pub(super) fn add(host: &mut dyn ServerHost, call: &CommandInvocation) -> Answer {
    let (a, b) = match call.argument("carts") {
        Some(CommandArgumentValue::Entities(carts)) => match carts[..] {
            [a, b] => (a, b),
            _ => {
                return refused(format!(
                    "Your selector targeted {} entities. You can only couple 2 Minecarts at a time.",
                    carts.len()
                ));
            }
        },
        _ => (entity(call, "cart1")?, entity(call, "cart2")?),
    };
    let (a, b) = (check(host, a)?, check(host, b)?);
    if a.level(&*host) != b.level(&*host) {
        return refused("Minecarts have to be in the same Dimension");
    }
    there(host, a, |lv| command_couple(lv, call.player(), a, b))?;
    Ok(1)
}

const NONE: &str = "Minecart has no Couplings Attached";

/// Of the carts by their UUIDs: Create compares the objects, so it finds a coupling of a cart
/// loaded from a save only by chance.
pub(super) fn remove(host: &mut dyn ServerHost, call: &CommandInvocation) -> Answer {
    let a = check(host, entity(call, "cart1")?)?;
    let b = check(host, entity(call, "cart2")?)?;
    let other = b.uuid(host);
    let coupled = there(host, a, |lv| couplings_of(lv, a))?;
    if coupled.is_empty() {
        say(host, NONE);
        return Ok(0);
    }
    let Some(other) = other.filter(|o| coupled.contains(o)) else {
        say(host, "The specified Carts are not coupled");
        return Ok(0);
    };
    there(host, a, |lv| uncouple(lv, a, &[other]))?;
    Ok(1)
}

pub(super) fn remove_all(host: &mut dyn ServerHost, call: &CommandInvocation) -> Answer {
    let cart = check(host, entity(call, "cart")?)?;
    let coupled = there(host, cart, |lv| couplings_of(lv, cart))?;
    if coupled.is_empty() {
        say(host, NONE);
        return Ok(0);
    }
    there(host, cart, |lv| uncouple(lv, cart, &coupled))?;
    let count = coupled.len();
    say(host, format!("Removed {count} couplings from the Minecart"));
    Ok(count as i32)
}
