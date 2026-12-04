//! Other blocks' fluid handlers as Create's pipes reach them: a block with a block entity whose
//! `FLUIDS` answers through the side a pipe meets (`PumpBlockEntity.hasReachedValidEndpoint`,
//! `FlowSource.FluidHandler`, `FluidPropagator.hasFluidCapability`). A block without one, such
//! as a cauldron, is no handler to them: it is an open end (`VanillaFluidTargets`).
//! Simulated moves run in a transaction that is then dropped; executed ones in one that commits.

use super::super::server::ServerLevel;
use super::handler::{fluid_of, stack_of};
use crate::platform::{
    Capability, FLUIDS, FluidResource, HostTransaction as _, ResourceHandler, TransactionError,
};
use create_engine::kinetics::Dir;
use create_engine::tank::Fluid;

type Handler = Capability<dyn ResourceHandler<FluidResource>>;

/// The `FLUIDS` handler of the block at `pos` that is none of Create's, reached through its
/// `side`; none without a block entity or a handler there.
pub(super) fn handler(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    side: Option<Dir>,
) -> Option<Handler> {
    if super::info_at(lv, pos).is_some() {
        return None;
    }
    lv.host.block_entity(lv.level, pos)?;
    let side = side.map(crate::glue::logistics::items::face);
    lv.level.capability(&mut *lv.host, &FLUIDS, pos, side)
}

/// Runs `f` in a transaction, kept when `execute`, else dropped: what `f` gave.
fn moved(
    lv: &mut ServerLevel<'_>,
    execute: bool,
    f: impl FnOnce(&mut dyn crate::platform::ServerHost, &crate::platform::TransactionContext) -> u32,
) -> u32 {
    let r = lv.host.transaction(|host, tx| {
        let n = f(host, tx);
        if execute { Ok(n) } else { Err(n) }
    });
    match r {
        Ok(n) | Err(TransactionError::Aborted(n)) => n,
        Err(_) => 0,
    }
}

/// The fluids its tanks hold (`getFluidInTank`), those Create knows.
pub(super) fn fluids(lv: &mut ServerLevel<'_>, handler: &Handler) -> Vec<Fluid> {
    let host = &mut *lv.host;
    let mut out = Vec::new();
    for i in 0..handler.size(host) {
        if handler.amount(host, i) == 0 {
            continue;
        }
        if let Some(f) = handler.resource(host, i).and_then(|r| fluid_of(&*host, &r)) {
            out.push(f);
        }
    }
    out
}

/// `drain(amount)` of `only`, or of the first fluid it holds when None (`drain(int)`): what
/// came out, executed when `execute`.
pub(super) fn drain(
    lv: &mut ServerLevel<'_>,
    handler: &Handler,
    only: Option<Fluid>,
    amount: u32,
    execute: bool,
) -> Option<(Fluid, u32)> {
    let fluid = match only {
        Some(f) => f,
        None => *fluids(lv, handler).first()?,
    };
    let resource = FluidResource::of(&stack_of(&*lv.host, fluid, 1)?);
    let n = moved(lv, execute, |host, tx| {
        handler.extract(host, tx, &resource, amount).unwrap_or(0)
    });
    (n > 0).then_some((fluid, n))
}

/// `fill`: how much of `amount` of `fluid` it takes, executed when `execute`.
pub(super) fn fill(
    lv: &mut ServerLevel<'_>,
    handler: &Handler,
    fluid: Fluid,
    amount: u32,
    execute: bool,
) -> u32 {
    let Some(stack) = stack_of(&*lv.host, fluid, 1) else {
        return 0;
    };
    let resource = FluidResource::of(&stack);
    moved(lv, execute, |host, tx| {
        handler.insert(host, tx, &resource, amount).unwrap_or(0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::world::with_test_world;
    use crate::platform::testing::{FakeHost, FakeTank};
    use create_engine::world::{CreateWorld, StateTable};

    const AT: [i32; 3] = [3, 64, 0];

    fn host() -> FakeHost {
        let mut host = FakeHost::new();
        host.registries
            .resolve_fluids(["minecraft:water", "minecraft:lava"])
            .unwrap();
        host.level.set_block(AT, "minecraft:chest");
        host.level.block_entity(AT).tanks = vec![FakeTank::new(4000)];
        host
    }

    fn level(host: &mut FakeHost) -> ServerLevel<'_> {
        let level = host.level.level();
        ServerLevel {
            host,
            level,
            dim: 0,
            dimension: "minecraft:overworld",
        }
    }

    fn world() -> CreateWorld {
        CreateWorld::new(StateTable::new(
            10,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        ))
    }

    #[test]
    fn a_pump_fills_and_drains_another_block_s_tank_through_its_handler() {
        with_test_world(world(), || {
            let mut host = host();
            let mut lv = level(&mut host);
            let h = handler(&mut lv, AT, Some(Dir::West)).expect("the tank's FLUIDS");
            assert_eq!(fill(&mut lv, &h, Fluid::Water, 1500, false), 1500);
            assert_eq!(fluids(&mut lv, &h), []);
            assert_eq!(fill(&mut lv, &h, Fluid::Water, 1500, true), 1500);
            assert_eq!(fill(&mut lv, &h, Fluid::Lava, 100, true), 0);
            assert_eq!(fluids(&mut lv, &h), [Fluid::Water]);
            assert_eq!(
                drain(&mut lv, &h, None, 400, false),
                Some((Fluid::Water, 400))
            );
            assert_eq!(drain(&mut lv, &h, Some(Fluid::Lava), 400, true), None);
            assert_eq!(
                drain(&mut lv, &h, None, 400, true),
                Some((Fluid::Water, 400))
            );
            assert_eq!(host.level.block_entity(AT).tanks[0].amount(), 1100);
        });
    }

    #[test]
    fn a_block_without_a_block_entity_is_no_handler() {
        with_test_world(world(), || {
            let mut host = host();
            host.level.set_block([0, 64, 0], "minecraft:water_cauldron");
            let mut lv = level(&mut host);
            assert!(handler(&mut lv, [0, 64, 0], None).is_none());
        });
    }
}
