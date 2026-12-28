//! Create's fluid stores as pipes and other blocks reach them (`Capabilities.FluidHandler.BLOCK`):
//! a fluid tank's and creative tank's tank, a boiler's `BoilerFluidHandler`, a basin's four tanks
//! (`CombinedTankWrapper` of its outputs then inputs), a spout's and an item drain's tank. A hose
//! pulley's handler works on the world and is the glue's (`hose::Hose::fill_action`, `drain`).
//!
//! A fill or drain here writes the store at once and tells no one: a host transaction's commit
//! ([`crate::journal`]) or a pump's write ([`CreateWorld::fluid_store_changed`]) does.

use crate::Block;
use crate::basin::Tanks;
use crate::journal::Store;
use crate::kinetics::Dir;
use crate::tank::Fluid;
use crate::world::CreateWorld;

/// `BoilerFluidHandler.getTankCapacity`.
pub const BOILER_CAPACITY: u32 = 10000;

/// `BoilerFluidHandler.isFluidValid`: `FluidHelper.isWater` of the stack's fluid, water still
/// or flowing (`convertToStill`) whatever its components.
pub fn boiler_takes(fluid: Fluid) -> bool {
    fluid.is_water()
}

/// Whether the `FLUIDS` handler `block` registers answers through `side` (None: asked without
/// one): a basin's and a tank's through any, a spout's through all but its bottom
/// (`SpoutBlockEntity.registerCapabilities`), an item drain's through all but its top, a hose
/// pulley's only through its pipe side (`hasPipeTowards`, `pipe` the side its pipe joins).
pub fn answers(block: Block, side: Option<Dir>, pipe: Option<Dir>) -> bool {
    match block {
        Block::FluidTank
        | Block::CreativeFluidTank
        | Block::Basin
        | Block::PortableFluidInterface => true,
        Block::Spout => side != Some(Dir::Down),
        Block::ItemDrain => side != Some(Dir::Up),
        Block::HosePulley => side.is_none() || side == pipe,
        _ => false,
    }
}

/// `FluidTank.fill` of one tank of `capacity`: none of another fluid.
pub(crate) fn fill_tank(
    tank: &mut Option<(Fluid, u32)>,
    capacity: u32,
    fluid: Fluid,
    amount: u32,
) -> u32 {
    if tank.is_some_and(|(f, _)| f != fluid) {
        return 0;
    }
    let have = tank.map_or(0, |t| t.1);
    let took = amount.min(capacity.saturating_sub(have));
    if took > 0 {
        *tank = Some((fluid, have + took));
    }
    took
}

/// `FluidTank.drain`: up to `amount` of `only` (any when None) from one tank.
pub(crate) fn drain_tank(
    tank: &mut Option<(Fluid, u32)>,
    only: Option<Fluid>,
    amount: u32,
) -> Option<(Fluid, u32)> {
    let (fluid, have) = (*tank)?;
    if only.is_some_and(|f| f != fluid) {
        return None;
    }
    let out = amount.min(have);
    *tank = (have > out).then_some((fluid, have - out));
    (out > 0).then_some((fluid, out))
}

impl Tanks {
    /// The basin's `fluidCapability.fill`: `CombinedTankWrapper(outputTank, inputTank)`, whose
    /// outputs forbid insertion (`forbidInsertion`), over the inputs' own `CombinedTankWrapper`
    /// with `enforceVariety`. A first pass goes only to a handler, then a tank, already holding
    /// the fluid; the second to any. Each wrapper stops at the first fitting handler that takes
    /// some (the inputs' at a fitting tank whatever it took).
    pub fn fill_handler(&mut self, fluid: Fluid, amount: u32) -> u32 {
        let holds =
            |tanks: &[Option<(Fluid, u32)>; 2]| tanks.iter().flatten().any(|t| t.0 == fluid);
        let mut filled = 0;
        let mut fitting = false;
        for search in [true, false] {
            // The outputs may be the fitting handler, but take nothing.
            if search && (holds(&self.output) || holds(&self.input)) {
                fitting = true;
            }
            if search && !fitting {
                continue;
            }
            let took = fill_variety(&mut self.input, fluid, amount - filled);
            filled += took;
            if filled == amount || (fitting && took != 0) {
                return filled;
            }
        }
        filled
    }
}

/// `CombinedTankWrapper.fill` with `enforceVariety` over a basin's two input tanks.
pub fn fill_variety(tanks: &mut [Option<(Fluid, u32)>; 2], fluid: Fluid, amount: u32) -> u32 {
    let mut filled = 0;
    let mut fitting = false;
    for search in [true, false] {
        for tank in tanks.iter_mut() {
            if search && tank.is_some_and(|(f, _)| f == fluid) {
                fitting = true;
            }
            if search && !fitting {
                continue;
            }
            let took = fill_tank(tank, crate::basin::TANK, fluid, amount - filled);
            filled += took;
            if filled == amount || fitting {
                return filled;
            }
        }
    }
    filled
}

/// What reaching the store at `pos` finds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reached {
    /// A fluid tank's (by its controller), with its capacity.
    Tank([i32; 3], crate::tank::Tank, u32),
    /// A boiler's `BoilerFluidHandler` (its controller).
    Boiler([i32; 3]),
    /// A creative tank's fluid and capacity (`CreativeSmartFluidTank`).
    Creative(Option<Fluid>, u32),
    Basin(Tanks),
    Spout(Option<(Fluid, u32)>),
    Drain(Option<(Fluid, u32)>),
}

impl Reached {
    /// The journal store a write to it joins, and the block it is kept by; none for a creative
    /// tank, which no write changes.
    pub fn store(self, pos: [i32; 3]) -> Option<(Store, [i32; 3])> {
        Some(match self {
            Reached::Tank(c, ..) | Reached::Boiler(c) => (Store::Tank, c),
            Reached::Basin(_) => (Store::Basin, pos),
            Reached::Spout(_) => (Store::Spout, pos),
            Reached::Drain(_) => (Store::Drain, pos),
            Reached::Creative(..) => return None,
        })
    }

    /// Its tanks as `getTanks`, `getFluidInTank` and `getTankCapacity` give them: a creative tank
    /// is always full, a boiler one empty tank.
    pub fn tanks(self) -> Vec<(Option<(Fluid, u32)>, u32)> {
        match self {
            Reached::Tank(_, t, capacity) => {
                vec![(t.fluid.map(|f| (f, t.amount)).filter(|h| h.1 > 0), capacity)]
            }
            Reached::Boiler(_) => vec![(None, BOILER_CAPACITY)],
            Reached::Creative(f, capacity) => vec![(f.map(|f| (f, capacity)), capacity)],
            Reached::Basin(t) => {
                let cap = crate::basin::TANK;
                t.output.iter().chain(&t.input).map(|f| (*f, cap)).collect()
            }
            Reached::Spout(f) => vec![(f, crate::spout::CAPACITY)],
            Reached::Drain(f) => vec![(f, crate::drain::CAPACITY)],
        }
    }

    /// `isFluidValid` of tank `index`: a boiler takes water, the others any fluid.
    pub fn valid(self, index: usize, fluid: Fluid) -> bool {
        index < self.tanks().len()
            && match self {
                Reached::Boiler(_) => boiler_takes(fluid),
                _ => true,
            }
    }

    /// The handler's `fill`, on this copy: how much it takes.
    pub fn fill(&mut self, fluid: Fluid, amount: u32) -> u32 {
        match self {
            // `CreativeSmartFluidTank.fill`: all of anything, kept nowhere.
            Reached::Creative(..) => amount,
            // `BoilerFluidHandler.fill`: all the water, as supply.
            Reached::Boiler(_) => {
                if boiler_takes(fluid) {
                    amount
                } else {
                    0
                }
            }
            Reached::Tank(_, t, capacity) => t.fill_amount(fluid, amount, *capacity),
            Reached::Basin(t) => t.fill_handler(fluid, amount),
            Reached::Spout(t) => fill_tank(t, crate::spout::CAPACITY, fluid, amount),
            // An item drain's tank `forbidInsertion`.
            Reached::Drain(_) => 0,
        }
    }

    /// [`Reached::fill`] through tank `index` alone: a basin's outputs (0, 1) take nothing, its
    /// inputs (2, 3) fill as their own `CombinedTankWrapper`; another store has only tank 0.
    pub fn fill_at(&mut self, index: usize, fluid: Fluid, amount: u32) -> u32 {
        match self {
            Reached::Basin(t) if (2..4).contains(&index) => {
                fill_variety(&mut t.input, fluid, amount)
            }
            Reached::Basin(_) => 0,
            _ if index == 0 => self.fill(fluid, amount),
            _ => 0,
        }
    }

    /// The handler's `drain`, of `only` (any when None), on this copy: what comes out.
    pub fn drain(&mut self, only: Option<Fluid>, amount: u32) -> Option<(Fluid, u32)> {
        match self {
            // `CreativeSmartFluidTank.drain`: simulated, so it never runs out.
            Reached::Creative(f, capacity) => {
                let f = (*f)?;
                let out = amount.min(*capacity);
                (only.is_none_or(|o| o == f) && out > 0).then_some((f, out))
            }
            Reached::Boiler(_) => None,
            Reached::Tank(_, t, _) => {
                if only.is_some_and(|o| t.fluid != Some(o)) {
                    return None;
                }
                t.drain_amount(amount)
            }
            Reached::Basin(t) => t.drain_combined(amount, only),
            Reached::Spout(t) | Reached::Drain(t) => drain_tank(t, only, amount),
        }
    }

    /// The handler's `drain` of tank `index` alone (a basin's outputs, then inputs), of `only`
    /// (any when None).
    pub fn drain_at(
        &mut self,
        index: usize,
        only: Option<Fluid>,
        amount: u32,
    ) -> Option<(Fluid, u32)> {
        match self {
            Reached::Basin(t) => {
                let tank = match index {
                    0 | 1 => &mut t.output[index],
                    _ => t.input.get_mut(index - 2)?,
                };
                drain_tank(tank, only, amount)
            }
            _ if index == 0 => self.drain(only, amount),
            _ => None,
        }
    }
}

impl CreateWorld {
    /// The fluid store of Create's block at `pos`, as its `FLUIDS` handler reaches it; none for
    /// another block (a hose pulley's is the glue's).
    pub fn reach_fluids(&self, dim: usize, pos: [i32; 3]) -> Option<Reached> {
        let d = &self.dims[dim];
        let block = self.block_at(dim, pos)?;
        // `FluidTankBlockEntity.handlerForCapability`, a creative tank's too.
        if matches!(block, Block::FluidTank | Block::CreativeFluidTank)
            && let Some(c) = d.tank_controller(pos)
            && d.boilers.contains_key(&c)
        {
            return Some(Reached::Boiler(c));
        }
        Some(match block {
            Block::FluidTank => {
                let (c, m) = d.tanks.get(pos)?;
                Reached::Tank(c, m.tank, m.capacity(d.tanks.a_block))
            }
            Block::CreativeFluidTank => {
                let capacity = d
                    .creative_tanks
                    .get(pos)
                    .map_or(d.tanks.a_block, |(_, m)| m.capacity(d.tanks.a_block));
                Reached::Creative(d.plumbing.creative_fluid(pos).flatten(), capacity)
            }
            Block::Basin => Reached::Basin(d.basin_fluids.get(&pos).copied().unwrap_or_default()),
            Block::Spout => Reached::Spout(d.spouts.get(&pos)?.fluid),
            Block::ItemDrain => Reached::Drain(d.drains.get(&pos)?.fluid),
            _ => return None,
        })
    }

    /// Writes `now`, a copy of what [`CreateWorld::reach_fluids`] found at `pos` filled or
    /// drained, back to its store, telling no one.
    pub fn put_fluids(&mut self, dim: usize, pos: [i32; 3], now: Reached) {
        let d = &mut self.dims[dim];
        match now {
            Reached::Tank(_, tank, _) => {
                if let Some((_, m)) = d.tanks.get_mut(pos) {
                    m.tank = tank;
                }
            }
            Reached::Basin(t) => {
                if d.basin_fluids.contains_key(&pos) || t != Tanks::default() {
                    d.basin_fluids.insert(pos, t);
                }
            }
            Reached::Spout(t) => {
                if let Some(s) = d.spouts.get_mut(&pos) {
                    s.fluid = t;
                }
            }
            Reached::Drain(t) => {
                if let Some(s) = d.drains.get_mut(&pos) {
                    s.fluid = t;
                }
            }
            Reached::Boiler(_) | Reached::Creative(..) => {}
        }
    }

    /// The `fill` of the `FLUIDS` handler of Create's block at `pos`, executed when `execute`:
    /// how much it took. It tells no one. None for a block with no such store.
    pub fn fill_fluids(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        fluid: Fluid,
        amount: u32,
        execute: bool,
    ) -> Option<u32> {
        self.fill_fluids_at(dim, pos, None, fluid, amount, execute)
    }

    /// [`CreateWorld::fill_fluids`] through tank `index` alone when given.
    pub fn fill_fluids_at(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        index: Option<usize>,
        fluid: Fluid,
        amount: u32,
        execute: bool,
    ) -> Option<u32> {
        let mut store = self.reach_fluids(dim, pos)?;
        if let (Reached::Boiler(_), true, None | Some(0)) = (store, execute, index) {
            return self.fill_boiler(dim, pos, fluid, amount);
        }
        let took = match index {
            Some(i) => store.fill_at(i, fluid, amount),
            None => store.fill(fluid, amount),
        };
        if execute && took > 0 {
            self.put_fluids(dim, pos, store);
        }
        Some(took)
    }

    /// The `drain` of the `FLUIDS` handler of Create's block at `pos`, of `only` (any when
    /// None), executed when `execute`: what came out. It tells no one. None for a block with
    /// no such store.
    pub fn drain_fluids(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        only: Option<Fluid>,
        amount: u32,
        execute: bool,
    ) -> Option<Option<(Fluid, u32)>> {
        self.drain_fluids_at(dim, pos, None, only, amount, execute)
    }

    /// [`CreateWorld::drain_fluids`] from tank `index` alone when given.
    pub fn drain_fluids_at(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        index: Option<usize>,
        only: Option<Fluid>,
        amount: u32,
        execute: bool,
    ) -> Option<Option<(Fluid, u32)>> {
        let mut store = self.reach_fluids(dim, pos)?;
        let out = match index {
            Some(i) => store.drain_at(i, only, amount),
            None => store.drain(only, amount),
        };
        if execute && out.is_some() {
            self.put_fluids(dim, pos, store);
        }
        Some(out)
    }

    /// The store at `pos` a write outside a host transaction (a pump's) changed: its clients,
    /// comparators and save hear of it, as its `onFluidStackChanged` makes them.
    pub fn fluid_store_changed(&mut self, dim: usize, pos: [i32; 3]) {
        // A boiler keeps its supply unsaved and unshown, as `BoilerFluidHandler` does.
        let reached = self
            .reach_fluids(dim, pos)
            .filter(|r| !matches!(r, Reached::Boiler(_)));
        if let Some((store, at)) = reached.and_then(|r| r.store(pos)) {
            self.store_told(dim, store, at);
        }
    }

    /// Tells clients, comparators and saves of a change to a fluid `store` at `pos` (its
    /// controller for a tank).
    pub(crate) fn store_told(&mut self, dim: usize, store: Store, pos: [i32; 3]) {
        let d = &mut self.dims[dim];
        match store {
            Store::Tank => d.tank_changes.push(pos),
            Store::Basin => {
                if d.basin_fluids.get(&pos) == Some(&Tanks::default()) {
                    d.basin_fluids.remove(&pos);
                }
                d.notify_basin_contents(pos);
                d.basin_changes.push(pos);
            }
            Store::Spout | Store::Drain => d.analog_checks.push(pos),
            Store::Hose => d.plumbing.hose_busy(pos),
            _ => return,
        }
        d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Fluid = Fluid::Water;
    const B: Fluid = Fluid::Lava;
    const C: Fluid = Fluid::Honey;

    #[test]
    fn a_basin_fills_its_inputs_never_its_outputs() {
        let mut t = Tanks {
            output: [Some((A, 100)), None],
            ..Tanks::default()
        };
        assert_eq!(t.fill_handler(A, 300), 300);
        assert_eq!(t.input, [Some((A, 300)), None]);
        assert_eq!(t.output, [Some((A, 100)), None]);
    }

    #[test]
    fn a_basin_s_inputs_keep_one_tank_a_fluid() {
        // A fitting tank takes what fits and no other tank takes the rest (`enforceVariety`).
        let mut t = Tanks {
            input: [None, Some((A, 900))],
            ..Tanks::default()
        };
        assert_eq!(t.fill_handler(A, 500), 100);
        assert_eq!(t.input, [None, Some((A, 1000))]);
        // A new fluid goes to the first empty tank, and on to the next with what is left.
        let mut t = Tanks::default();
        assert_eq!(t.fill_handler(B, 1500), 1500);
        assert_eq!(t.input, [Some((B, 1000)), Some((B, 500))]);
        // Two other fluids leave no room for a third.
        let mut t = Tanks {
            input: [Some((A, 10)), Some((B, 10))],
            ..Tanks::default()
        };
        assert_eq!(t.fill_handler(C, 100), 0);
    }

    #[test]
    fn a_drain_takes_nothing_and_a_boiler_only_water_from_a_handler() {
        assert_eq!(Reached::Drain(None).fill(A, 100), 0);
        assert_eq!(Reached::Boiler([0; 3]).fill(A, 100_000), 100_000);
        assert_eq!(Reached::Boiler([0; 3]).fill(B, 100), 0);
        assert!(!Reached::Boiler([0; 3]).valid(0, B));
        assert_eq!(Reached::Boiler([0; 3]).tanks(), [(None, BOILER_CAPACITY)]);
        assert_eq!(Reached::Boiler([0; 3]).drain(None, 100), None);
    }

    #[test]
    fn a_creative_tank_takes_anything_and_gives_its_fluid_without_running_out() {
        let mut c = Reached::Creative(Some(A), 32000);
        assert_eq!(c.fill(B, 700), 700);
        assert_eq!(c.drain(Some(A), 500), Some((A, 500)));
        assert_eq!(c.drain(None, 50_000), Some((A, 32000)));
        assert_eq!(c.drain(Some(B), 500), None);
        assert_eq!(c, Reached::Creative(Some(A), 32000));
        assert_eq!(Reached::Creative(None, 32000).drain(None, 10), None);
    }

    #[test]
    fn a_spout_holds_one_fluid_and_gives_it_back() {
        let mut s = Reached::Spout(None);
        assert_eq!(s.fill(A, 1500), crate::spout::CAPACITY);
        assert_eq!(s.fill(B, 10), 0);
        assert_eq!(s.drain(Some(B), 10), None);
        assert_eq!(s.drain(None, 400), Some((A, 400)));
        assert_eq!(s, Reached::Spout(Some((A, 600))));
    }

    #[test]
    fn a_basin_s_tank_drains_alone_by_its_index() {
        let mut b = Reached::Basin(Tanks {
            output: [Some((A, 100)), None],
            input: [Some((A, 300)), Some((B, 50))],
        });
        assert_eq!(b.drain_at(2, Some(A), 1000), Some((A, 300)));
        assert_eq!(b.drain_at(3, Some(A), 1000), None);
        assert_eq!(b.drain_at(9, None, 1000), None);
        assert_eq!(b.drain(Some(A), 1000), Some((A, 100)));
    }

    #[test]
    fn a_basin_fills_through_an_input_index_and_never_an_output_one() {
        let mut b = Reached::Basin(Tanks {
            output: [Some((A, 100)), None],
            input: [None, Some((B, 50))],
        });
        assert_eq!(b.fill_at(0, A, 500), 0);
        assert_eq!(b.fill_at(1, A, 500), 0);
        assert_eq!(b.fill_at(9, A, 500), 0);
        assert_eq!(b.fill_at(3, A, 500), 500);
        assert_eq!(
            b,
            Reached::Basin(Tanks {
                output: [Some((A, 100)), None],
                input: [Some((A, 500)), Some((B, 50))],
            })
        );
        assert_eq!(Reached::Spout(None).fill_at(1, A, 10), 0);
        assert_eq!(Reached::Spout(None).fill_at(0, A, 10), 10);
    }

    #[test]
    fn a_hose_pulley_answers_only_through_its_pipe_side() {
        assert!(answers(Block::HosePulley, None, Some(Dir::East)));
        assert!(answers(Block::HosePulley, Some(Dir::East), Some(Dir::East)));
        assert!(!answers(
            Block::HosePulley,
            Some(Dir::West),
            Some(Dir::East)
        ));
        assert!(!answers(Block::Spout, Some(Dir::Down), None));
        assert!(!answers(Block::ItemDrain, Some(Dir::Up), None));
        assert!(answers(Block::ItemDrain, Some(Dir::Down), None));
        assert!(answers(Block::PortableFluidInterface, Some(Dir::Up), None));
        assert!(answers(Block::PortableFluidInterface, None, None));
        assert!(!answers(Block::Depot, None, None));
    }
}
