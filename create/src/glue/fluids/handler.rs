//! Create's tanks through `FLUIDS`, for other mods' pipes, dispensers and buckets
//! (`FluidTankBlockEntity.registerCapabilities`): each block of a tank answers with its
//! controller's one tank (`handlerForCapability`). A boiler's is `BoilerFluidHandler`: it holds
//! nothing, takes any amount of water as supply and gives nothing. A creative tank's
//! (`CreativeSmartFluidTank`) takes anything and loses it, and gives its fluid without running
//! out. A tank's contents are the engine's, written at once under the controller's
//! [`StoreJournal`]: an abort puts them back, and clients, comparators and saves hear of them at
//! the commit.

use super::super::world::{level_of, with_world};
use crate::glue::journal::StoreJournal;
use crate::platform::{
    BlockCapabilityOffer, BlockEntityRef, BlockSide, BlockState, Components, Compound,
    FluidResource, FluidStack, Host, LevelHost, Overanswered, ResourceHandler, ServerHost, Tag,
    TransactionContext, TransactionError,
};
use create_engine::Block;
use create_engine::journal::Store;
use create_engine::tank::{Bottle, Fluid, Potion};

const POTION_CONTENTS: &str = "minecraft:potion_contents";
/// `AllDataComponents.POTION_FLUID_BOTTLE_TYPE`.
const BOTTLE_TYPE: &str = "create:potion_fluid_bottle_type";
/// `BoilerFluidHandler.getTankCapacity`.
const BOILER_CAPACITY: u32 = 10000;

/// Offers the handler of a fluid tank or creative fluid tank; none for other blocks.
pub(crate) fn offer(
    _level: &dyn LevelHost,
    side: BlockSide,
    state: BlockState,
    _entity: BlockEntityRef,
    offer: &mut BlockCapabilityOffer<'_, dyn ResourceHandler<FluidResource>>,
) {
    let Some(id) = super::super::states::id(state) else {
        return;
    };
    let creative = match with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten() {
        Some(Block::FluidTank) => false,
        Some(Block::CreativeFluidTank) => true,
        _ => return,
    };
    let Some(dim) = level_of(side.level) else {
        return;
    };
    let pos = side.pos;
    offer.offer(move || Box::new(TankFluids { dim, pos, creative }));
}

/// The engine's fluid for `resource`; none for a fluid no Create tank holds.
pub(crate) fn fluid_of(host: &dyn Host, resource: &FluidResource) -> Option<Fluid> {
    let stack = resource.to_stack(1);
    let key = stack.key()?;
    let components = stack.components.as_deref().map(Components::as_nbt);
    if host.fluid_key(Fluid::POTION_ID) == Some(key) {
        let c = components?;
        let contents = c
            .get(&POTION_CONTENTS.into())
            .map(crate::glue::logistics::items::contents_of_tag)
            .unwrap_or_default();
        let bottle = match c.get(&BOTTLE_TYPE.into()) {
            Some(Tag::String(s)) => match s.to_string_lossy().as_str() {
                "splash" => Bottle::Splash,
                "lingering" => Bottle::Lingering,
                _ => Bottle::Regular,
            },
            _ => Bottle::Regular,
        };
        return Some(Fluid::Potion(Potion::new(contents, bottle)));
    }
    if components.is_some_and(|c| !c.is_empty()) {
        return None;
    }
    Fluid::ALL
        .into_iter()
        .find(|f| host.fluid_key(f.id()) == Some(key))
}

/// `amount` of the engine's `fluid` as the game's stack (`PotionFluid.of` for a potion).
pub(crate) fn stack_of(host: &dyn Host, fluid: Fluid, amount: u32) -> Option<FluidStack> {
    let mut stack = FluidStack::new(host.fluid_key(fluid.id())?, amount);
    if let Fluid::Potion(p) = fluid {
        let mut c = Compound::new();
        if let Some(contents) = crate::glue::logistics::items::contents_tag(p.contents) {
            c.insert(POTION_CONTENTS.into(), contents);
        }
        let bottle = match p.bottle {
            Bottle::Regular => "regular",
            Bottle::Splash => "splash",
            Bottle::Lingering => "lingering",
        };
        c.insert(BOTTLE_TYPE.into(), Tag::String(bottle.into()));
        stack.components = Some(Box::new(Components::from(c)));
    }
    Some(stack)
}

/// What a tank block's handler is now.
enum Tank {
    /// Its controller and its tank's contents and capacity.
    Fluid([i32; 3], create_engine::tank::Tank, u32),
    Boiler([i32; 3]),
    /// A creative tank's fluid and capacity.
    Creative(Option<Fluid>, u32),
    /// A block of no tank (`new FluidTank(0)`).
    None,
}

struct TankFluids {
    dim: usize,
    pos: [i32; 3],
    creative: bool,
}

impl TankFluids {
    fn tank(&self) -> Tank {
        let (dim, pos) = (self.dim, self.pos);
        with_world(|w| {
            if self.creative {
                return match w.creative_tank(dim, pos) {
                    Some((_, m)) => {
                        let fluid = w.dims[dim].plumbing.creative_fluid(pos).flatten();
                        Tank::Creative(fluid, m.capacity())
                    }
                    None => Tank::None,
                };
            }
            match w.dims[dim].tanks.get(pos) {
                Some((c, _)) if w.is_boiler(dim, pos) => Tank::Boiler(c),
                Some((c, m)) => Tank::Fluid(c, m.tank, m.capacity()),
                None => Tank::None,
            }
        })
        .unwrap_or(Tank::None)
    }

    /// `getFluidInTank`: none for a fluid the game has no key for, so its amount reads none too.
    fn held(&self, host: &dyn Host) -> Option<FluidStack> {
        let (fluid, amount) = match self.tank() {
            Tank::Fluid(_, t, _) => t.fluid.map(|f| (f, t.amount)).filter(|h| h.1 > 0),
            Tank::Creative(f, capacity) => f.map(|f| (f, capacity)),
            Tank::Boiler(_) | Tank::None => None,
        }?;
        stack_of(host, fluid, amount)
    }
}

impl ResourceHandler<FluidResource> for TankFluids {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<FluidResource> {
        Some(FluidResource::of(
            &self.held(&*host).filter(|_| index == 0)?,
        ))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        self.held(&*host)
            .filter(|_| index == 0)
            .map_or(0, |s| s.amount)
    }
    /// `getTankCapacity`, whatever the fluid.
    fn capacity(
        &self,
        _host: &mut dyn ServerHost,
        index: usize,
        _resource: Option<&FluidResource>,
    ) -> u32 {
        if index != 0 {
            return 0;
        }
        match self.tank() {
            Tank::Fluid(_, _, capacity) | Tank::Creative(_, capacity) => capacity,
            Tank::Boiler(_) => BOILER_CAPACITY,
            Tank::None => 0,
        }
    }
    /// `isFluidValid`: a boiler takes only water; a tank, any fluid Create's tanks hold.
    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, resource: &FluidResource) -> bool {
        let fluid = fluid_of(&*host, resource);
        index == 0
            && match self.tank() {
                Tank::Boiler(_) => fluid == Some(Fluid::Water),
                Tank::Fluid(..) | Tank::Creative(..) => fluid.is_some(),
                Tank::None => false,
            }
    }
    /// `fill`.
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &FluidResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        if amount == 0 || index != 0 {
            return Ok(0);
        }
        let tank = self.tank();
        let fluid = match tank {
            // `CreativeSmartFluidTank.fill`: all of anything, kept nowhere.
            Tank::Creative(..) => return Ok(amount),
            Tank::None => return Ok(0),
            Tank::Boiler(_) | Tank::Fluid(..) => fluid_of(&*host, resource),
        };
        let Some(fluid) = fluid else {
            return Ok(0);
        };
        let (dim, pos) = (self.dim, self.pos);
        let controller = match tank {
            Tank::Boiler(_) if fluid != Fluid::Water => return Ok(0),
            Tank::Boiler(c) => c,
            Tank::Fluid(c, mut t, capacity) => {
                if t.fill_amount(fluid, amount, capacity) == 0 {
                    return Ok(0);
                }
                c
            }
            Tank::Creative(..) | Tank::None => return Ok(0),
        };
        StoreJournal::enlist(host, tx, dim, Store::Tank, controller)?;
        Ok(with_world(|w| w.tx_fill_tank(dim, pos, fluid, amount)).unwrap_or(0))
    }
    /// `drain(resource)`: none of a fluid it does not hold.
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &FluidResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        if amount == 0 || index != 0 {
            return Ok(0);
        }
        let Some(fluid) = fluid_of(&*host, resource) else {
            return Ok(0);
        };
        let (dim, pos) = (self.dim, self.pos);
        match self.tank() {
            // `CreativeSmartFluidTank.drain`: simulated, so it never runs out.
            Tank::Creative(Some(f), capacity) if f == fluid => Ok(amount.min(capacity)),
            Tank::Fluid(c, t, _) if t.fluid == Some(fluid) && t.amount > 0 => {
                StoreJournal::enlist(host, tx, dim, Store::Tank, c)?;
                Ok(with_world(|w| w.tx_drain_tank(dim, pos, amount))
                    .flatten()
                    .map_or(0, |d| d.1))
            }
            _ => Ok(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::world::with_test_world;
    use crate::platform::HostTransaction as _;
    use crate::platform::testing::FakeHost;
    use create_engine::world::{CreateWorld, StateTable};

    const TANK: [i32; 3] = [0, 20, 0];

    /// One fluid tank block holding 3000 of water, nothing told.
    fn world() -> CreateWorld {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![("create:fluid_tank", vec![])];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.apply_block_change(0, TANK, 0, 10, false);
        w.fill_tank(0, TANK, Fluid::Water, 3000);
        w.dims[0].tank_changes.clear();
        w.take_unsaved(0);
        w
    }

    fn host() -> FakeHost {
        let mut host = FakeHost::new();
        host.registries
            .resolve_fluids(["minecraft:water", "minecraft:lava", Fluid::POTION_ID])
            .unwrap();
        host
    }

    fn of(host: &FakeHost, fluid: Fluid) -> FluidResource {
        FluidResource::of(&stack_of(host, fluid, 1).unwrap())
    }

    fn tank() -> TankFluids {
        TankFluids {
            dim: 0,
            pos: TANK,
            creative: false,
        }
    }

    fn held() -> (Option<Fluid>, u32) {
        with_world(|w| {
            let t = w.dims[0].tanks.get(TANK).unwrap().1.tank;
            (t.fluid, t.amount)
        })
        .unwrap()
    }

    /// (tank changes, columns marked unsaved) since last asked.
    fn told() -> (usize, usize) {
        with_world(|w| {
            let changes = std::mem::take(&mut w.dims[0].tank_changes).len();
            (changes, w.take_unsaved(0).len())
        })
        .unwrap()
    }

    #[test]
    fn a_root_abort_takes_back_what_a_committed_nested_fill_and_drain_wrote() {
        with_test_world(world(), || {
            let mut host = host();
            let water = of(&host, Fluid::Water);
            let r = host.transaction(|host, _| {
                let inner = host.transaction(|host, tx| {
                    let out = tank().extract_at(host, tx, 0, &water, 1000).unwrap();
                    let back = tank().insert_at(host, tx, 0, &water, 500).unwrap();
                    Ok::<_, ()>((out, back))
                });
                assert_eq!(inner, Ok((1000, 500)));
                assert_eq!(held(), (Some(Fluid::Water), 2500));
                Err::<(), _>(())
            });
            assert_eq!(r, Err(TransactionError::Aborted(())));
            assert_eq!(held(), (Some(Fluid::Water), 3000));
            assert_eq!(told(), (0, 0));
        });
    }

    #[test]
    fn a_committed_fill_is_told_once_and_another_fluid_is_refused() {
        with_test_world(world(), || {
            let mut host = host();
            let (water, lava) = (of(&host, Fluid::Water), of(&host, Fluid::Lava));
            let r = host.transaction(|host, tx| {
                Ok::<_, ()>((
                    tank().insert_at(host, tx, 0, &water, 500).unwrap(),
                    tank().insert_at(host, tx, 0, &lava, 500).unwrap(),
                    tank().extract_at(host, tx, 0, &lava, 500).unwrap(),
                ))
            });
            assert_eq!(r, Ok((500, 0, 0)));
            assert_eq!(held(), (Some(Fluid::Water), 3500));
            assert_eq!(told(), (1, 1));
            assert_eq!(tank().amount(&mut host, 0), 3500);
            assert_eq!(tank().resource(&mut host, 0), Some(water));
        });
    }

    #[test]
    fn a_potion_keeps_its_contents_and_bottle_through_the_game_s_stack() {
        let host = host();
        let potion = Fluid::Potion(Potion::new(
            create_engine::potion::Contents::of("minecraft:swiftness"),
            Bottle::Splash,
        ));
        for fluid in [Fluid::Water, potion] {
            assert_eq!(fluid_of(&host, &of(&host, fluid)), Some(fluid));
        }
        let mut honeyed = stack_of(&host, Fluid::Water, 1).unwrap();
        honeyed.components = stack_of(&host, potion, 1).unwrap().components;
        assert_eq!(fluid_of(&host, &FluidResource::of(&honeyed)), None);
    }

    #[test]
    fn a_creative_tank_takes_anything_and_gives_its_fluid_without_running_out() {
        const CREATIVE: [i32; 3] = [4, 20, 0];
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![("create:creative_fluid_tank", vec![])];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.apply_block_change(0, CREATIVE, 0, 10, false);
        assert!(w.set_creative_fluid(0, CREATIVE, Some(Fluid::Water)));
        with_test_world(w, || {
            let mut host = host();
            let (water, lava) = (of(&host, Fluid::Water), of(&host, Fluid::Lava));
            let creative = TankFluids {
                dim: 0,
                pos: CREATIVE,
                creative: true,
            };
            let capacity = creative.capacity(&mut host, 0, None);
            let r = host.transaction(|host, tx| {
                Ok::<_, ()>((
                    creative.insert_at(host, tx, 0, &lava, 700).unwrap(),
                    creative.extract_at(host, tx, 0, &water, 500).unwrap(),
                    creative.extract_at(host, tx, 0, &water, 500).unwrap(),
                    creative.extract_at(host, tx, 0, &lava, 500).unwrap(),
                ))
            });
            assert_eq!(r, Ok((700, 500, 500, 0)));
            assert_eq!(creative.amount(&mut host, 0), capacity);
            assert_eq!(creative.resource(&mut host, 0), Some(water));
        });
    }

    #[test]
    fn a_fluid_the_game_has_no_key_for_reads_as_nothing_held() {
        let mut w = world();
        w.drain_tank(0, TANK, 3000);
        w.fill_tank(0, TANK, Fluid::Milk, 1000);
        with_test_world(w, || {
            let mut host = host();
            assert_eq!(tank().resource(&mut host, 0), None);
            assert_eq!(tank().amount(&mut host, 0), 0);
        });
    }
}
