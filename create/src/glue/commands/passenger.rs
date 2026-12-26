//! `/create passenger` (`PassengerCommand`): an entity sits on another, or on a seat of a structure.

use super::{Answer, entity, error};
use crate::glue::contraptions::colliders::{self, Owner};
use crate::glue::contraptions::moving_seats;
use crate::glue::server::ServerLevel;
use crate::glue::trains::{car_state, riding};
use crate::glue::world::{level_id, with_world};
use crate::platform::{CommandArgumentValue, CommandInvocation, EntityRef, Host, ServerHost};
use create_engine::train_controls::Target;

pub(super) fn run(host: &mut dyn ServerHost, call: &CommandInvocation) -> Answer {
    let (rider, vehicle) = (entity(call, "rider")?, entity(call, "vehicle")?);
    let index = match call.argument("seat_index") {
        Some(&CommandArgumentValue::Integer(i)) => usize::try_from(i).unwrap_or_default(),
        _ => 0,
    };
    // Create refuses its carriages and anchored contraptions as riders, but not a gantry's, which
    // its next tick would tear off again.
    if rider == vehicle || colliders::stands_in(host, rider) {
        return Ok(1);
    }
    if rider.level(&*host) != vehicle.level(&*host) {
        return error("commands.ride.mount.failure.wrong_dimension");
    }
    match colliders::owner_of(vehicle.id()) {
        Some((dim, owner)) => {
            sit(host, dim, owner, index, rider);
        }
        None if !carries(host, rider, vehicle) => {
            let _ = rider.start_riding(host, vehicle, true);
        }
        None => {}
    }
    Ok(1)
}

/// Whether `vehicle` sits on `rider`, however far up.
fn carries(host: &dyn Host, rider: EntityRef, vehicle: EntityRef) -> bool {
    std::iter::successors(vehicle.vehicle(host), |v| v.vehicle(host)).any(|v| v == rider)
}

/// `addSittingPassenger`, on the structure's seat number `index` if it has that many.
fn sit(
    host: &mut dyn ServerHost,
    dim: usize,
    owner: Owner,
    index: usize,
    rider: EntityRef,
) -> Option<()> {
    if let Owner::Carriage(train, car) = owner {
        let blocks = with_world(|w| {
            let t = w.railway.trains.iter().find(|t| t.id == train)?;
            t.cars.get(car).cloned()
        })??;
        let local = blocks
            .into_iter()
            .filter(|(_, s)| car_state(*s).is_some_and(|s| riding::is_seat(&*host, s)))
            .map(|(o, _)| o)
            .nth(index)?;
        let car = u16::try_from(car).ok()?;
        riding::board(host, dim, rider, Target { train, car, local });
    } else {
        let level = level_id(dim)?;
        let mut lv = ServerLevel::new(host, &level)?;
        let local = colliders::seats(&mut lv, owner).into_iter().nth(index)?;
        moving_seats::board(&mut lv, owner, local, rider);
    }
    Some(())
}
