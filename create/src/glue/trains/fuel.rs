//! Trains burn what their carriages carry (`Train.burnFuel`): any furnace fuel in a storage block
//! but an item vault (`fuel_blacklist`), one at a time, and run at the powered speeds meanwhile.
//!
//! The engine looks for fuel in the middle of its tick, where the carriages' items can't be
//! reached: [`offer`] tells it before the tick what each train would burn, and [`burn`] takes that
//! item once it did. A train without one is offered what the addons' fuels give
//! ([`crate::api::trains::fuel`]), out of a copy of its tanks that is kept only if it burnt.

use super::cargo;
use crate::api::trains::fuel::{self as api, FuelSearch};
use crate::glue::addon_calls::Role;
use crate::glue::contraptions::{actors, mounted_fluids, mounted_items};
use crate::glue::packages::body::with_count;
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{FluidStack, Host, HostTransaction as _, ItemStack, ServerHost};
use create_engine::trains::Refuelled;

/// What a train burns next.
pub(super) struct Offer {
    train: u32,
    ticks: i32,
    from: From,
}

/// Where it is.
enum From {
    /// A slot of the storage block at an offset of a carriage.
    Slot([i32; 3], [i32; 3], usize),
    /// A storage of a carriage that an addon keeps itself.
    Addon([i32; 3]),
    /// An addon's fuel, with the tanks as it left them.
    Registered(Tanks),
}

/// The tanks of a train's carriages, for an addon's fuel to look into and drain: a copy, which
/// [`Tanks::keep`] writes back.
#[derive(Clone)]
pub(crate) struct Tanks {
    dim: usize,
    train: u32,
    /// Each carriage's once it was looked into, and whether something was taken.
    cars: Vec<Option<(Carried, bool)>>,
}

type Carried = Vec<([i32; 3], actors::CarriedTank)>;

impl Tanks {
    fn of(dim: usize, train: u32, cars: usize) -> Tanks {
        Tanks {
            dim,
            train,
            cars: vec![None; cars],
        }
    }

    pub(crate) fn carriages(&self) -> usize {
        self.cars.len()
    }

    fn car(&mut self, car: usize) -> Option<&mut (Carried, bool)> {
        let key = cargo::key(self.train, car);
        let tanks = self.cars.get_mut(car)?;
        Some(tanks.get_or_insert_with(|| (actors::carried_tanks_at(self.dim, key), false)))
    }

    /// `FuelSearch::fluids`.
    pub(crate) fn fluids(
        &mut self,
        host: &dyn Host,
        car: usize,
        kind: Option<&str>,
    ) -> Vec<FluidStack> {
        let kind = mounted_fluids::known_kind(kind);
        let Some((kind, (tanks, _))) = kind.zip(self.car(car)) else {
            return Vec::new();
        };
        actors::fluids_in(host, tanks, |_, t| t.reached(kind))
    }

    /// `FuelSearch::drain`.
    pub(crate) fn drain(
        &mut self,
        host: &dyn Host,
        car: usize,
        kind: Option<&str>,
        fluid: &FluidStack,
    ) -> u32 {
        let kind = mounted_fluids::known_kind(kind);
        let Some((kind, (tanks, taken))) = kind.zip(self.car(car)) else {
            return 0;
        };
        let drained = actors::drain_from(host, tanks, fluid, |_, t| t.reached(kind));
        *taken |= drained > 0;
        drained
    }

    fn keep(self) {
        for (car, tanks) in self.cars.into_iter().enumerate() {
            if let Some((tanks, true)) = tanks {
                actors::write_tanks(self.dim, cargo::key(self.train, car), tanks);
            }
        }
    }
}

/// Tells each train that may look for fuel in its next tick how long what it burns next lasts.
pub(super) fn offer(lv: &mut ServerLevel<'_>) -> Vec<Offer> {
    let hungry: Vec<(u32, u128, usize, bool)> = with_world(|w| {
        (w.railway.trains.iter())
            .filter(|t| t.train.looks_for_fuel())
            // `iterateFromBack`.
            .map(|t| (t.id, t.key, t.cars.len(), t.train.speed < 0.0))
            .collect()
    })
    .unwrap_or_default();
    if hungry.is_empty() {
        return Vec::new();
    }
    let fuels = api::registered();
    let offers: Vec<Offer> = hungry
        .into_iter()
        .filter_map(|(train, key, cars, back)| {
            (0..cars)
                .map(|i| if back { cars - 1 - i } else { i })
                .find_map(|car| in_carriage(lv, train, car))
                .or_else(|| {
                    let tanks = Tanks::of(lv.dim, train, cars);
                    fuels
                        .iter()
                        .find_map(|fuel| registered(lv, fuel, tanks.clone(), key, back))
                })
        })
        .collect();
    if !offers.is_empty() {
        with_world(|w| {
            for t in &mut w.railway.trains {
                let offer = offers.iter().find(|o| o.train == t.id);
                t.train.fuel.offered = offer.map_or(0, |o| o.ticks);
            }
        });
    }
    offers
}

/// What addon fuel `fuel` gives train `key`.
fn registered(
    lv: &ServerLevel<'_>,
    (id, callback): &(String, api::FuelFn),
    tanks: Tanks,
    key: u128,
    back: bool,
) -> Option<Offer> {
    let train = tanks.train;
    let mut search = FuelSearch::new(&*lv.host, tanks, key, back);
    let ticks = Role::TrainFuel.call(&**id, "burn", || callback(&mut search))??;
    (ticks > 0).then(|| Offer {
        train,
        ticks,
        from: From::Registered(search.into_tanks()),
    })
}

/// `ItemStack.getBurnTime`, None for what doesn't burn.
fn burn_time(host: &dyn Host, stack: &ItemStack) -> Option<i32> {
    host.item_burn_time(stack.item()).filter(|t| *t > 0)
}

/// The first item of carriage `car` that burns (`MountedStorageManager.getFuelItems`).
fn in_carriage(lv: &mut ServerLevel<'_>, train: u32, car: usize) -> Option<Offer> {
    let key = cargo::key(train, car);
    let host = &*lv.host;
    let mut no_fuel = None;
    let own = actors::with_carried_storage(lv.dim, key, |storage| {
        storage
            .iter()
            .filter(|(_, s)| s.exposed())
            .find_map(|(at, slots)| {
                let (slot, ticks) = (slots.iter().enumerate())
                    .find_map(|(i, stack)| Some((i, burn_time(host, stack.as_ref()?)?)))?;
                let no_fuel = no_fuel.get_or_insert_with(|| vaults(train, car));
                (!no_fuel.contains(at)).then_some((ticks, From::Slot(key, *at, slot)))
            })
    })
    .flatten();
    let (ticks, from) = own.or_else(|| {
        let handlers = mounted_items::carried(lv.dim, key);
        // Taken out and put back, to know that its addon gives it.
        let mut ticks = None;
        let _ = lv.host.transaction(|host, _| {
            ticks = take_from_addon(host, &handlers).and_then(|s| burn_time(&*host, &s));
            Err::<(), ()>(())
        });
        Some((ticks?, From::Addon(key)))
    })?;
    Some(Offer { train, ticks, from })
}

/// The offsets of the carriage's item vaults, which give no fuel.
fn vaults(train: u32, car: usize) -> Vec<[i32; 3]> {
    super::carriage_blocks(train, car)
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, s)| {
            super::car_state(*s).is_some_and(|state| {
                crate::glue::states::acts_as(state, create_engine::Block::ItemVault)
            })
        })
        .map(|(at, _)| at)
        .collect()
}

fn take_from_addon(
    host: &mut dyn ServerHost,
    handlers: &[mounted_items::Carried],
) -> Option<ItemStack> {
    mounted_items::extract_one(host, handlers, |host, stack| {
        burn_time(&*host, stack).is_some()
    })
}

/// Takes from the trains' cargo what their tick burnt. What an item leaves behind goes back
/// among it (a lava bucket's bucket), or is lost without room.
pub(super) fn burn(lv: &mut ServerLevel<'_>, offers: Vec<Offer>) {
    if offers.is_empty() {
        return;
    }
    let burnt: Vec<u32> = with_world(|w| {
        let trains = w.railway.trains.iter_mut();
        trains
            .filter_map(|t| {
                t.train.fuel.offered = 0;
                (t.train.fuel.look == Refuelled::Burnt).then_some(t.id)
            })
            .collect()
    })
    .unwrap_or_default();
    for offer in offers.into_iter().filter(|o| burnt.contains(&o.train)) {
        let (key, took) = match offer.from {
            From::Slot(key, at, slot) => (key, take_one(lv.dim, key, at, slot)),
            From::Addon(key) => {
                let handlers = mounted_items::carried(lv.dim, key);
                (key, take_from_addon(&mut *lv.host, &handlers))
            }
            From::Registered(tanks) => {
                tanks.keep();
                cargo::moved(offer.train);
                continue;
            }
        };
        let Some(took) = took else {
            // Its addon kept it after all: nothing burns.
            with_world(|w| {
                if let Some(t) = w.railway.trains.iter_mut().find(|t| t.id == offer.train) {
                    t.train.fuel.left = 0;
                }
            });
            continue;
        };
        if let Some(left) = lv.host.item_crafting_remainder(&took) {
            put_back(lv, key, left);
        }
        cargo::moved(offer.train);
    }
}

/// One item of slot `slot` of the storage block at offset `at`; a creative crate keeps its own.
fn take_one(dim: usize, key: [i32; 3], at: [i32; 3], slot: usize) -> Option<ItemStack> {
    let held = actors::own_items(dim, key, at)?.into_iter().nth(slot)??;
    let one = with_count(&held, 1);
    actors::set_own_slot(dim, key, at, slot, held.shrink(1));
    one
}

/// `ItemHandlerHelper.insertItemStacked(fuelItems, stack, false)`.
fn put_back(lv: &mut ServerLevel<'_>, key: [i32; 3], stack: ItemStack) {
    let Some((train, car)) = cargo::carriage_of(key) else {
        return;
    };
    actors::store_except(lv, key, stack, actors::Fill::Stacked, &vaults(train, car));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::contraptions::actors::{RidesAs, Stored};
    use crate::glue::trains::railway_data::tests::straight;
    use crate::glue::trains::test_server::{COAL, TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use create_engine::trains::Manual;

    const OVERWORLD: &str = "minecraft:overworld";
    const VAULT: &str = "create:item_vault[axis=x,large=false]";

    #[test]
    fn a_driven_train_burns_its_cargo_but_not_a_vault_s() {
        isolated_assembly(
            "glue::trains::fuel::tests::a_driven_train_burns_its_cargo_but_not_a_vault_s",
            || {
                let (mut s, world) = TestServer::with_create(&[(VAULT, 0)], &[]);
                with_test_world(world, || {
                    let id = straight(0.0);
                    let key = cargo::key(id, 0);
                    let vault = crate::glue::contraptions::num(s.state(VAULT));
                    let train = |f: &mut dyn FnMut(&mut create_engine::trains::TrainOnTrack)| {
                        with_world(|w| {
                            f(w.railway.trains.iter_mut().find(|t| t.id == id).unwrap());
                        });
                    };
                    train(&mut |t| t.cars[0].push(([0, 3, 0], vault)));
                    let coal = |n| Some(s.stack(COAL, n));
                    let cargo = vec![
                        ([0, 3, 0], vec![coal(5)].into()),
                        ([0, 2, 0], vec![None, coal(2)].into()),
                    ];
                    actors::set_carried_storage(0, key, cargo);
                    let counts = || -> Vec<u32> {
                        let stacks = actors::own_stacks(0, key);
                        stacks.iter().map(ItemStack::count).collect()
                    };
                    let fuel = || {
                        let mut fuel = 0;
                        train(&mut |t| fuel = t.train.fuel.left);
                        fuel
                    };
                    // Standing, it burns nothing.
                    s.server_tick(true, &[OVERWORLD]);
                    assert_eq!((counts(), fuel()), (vec![5, 2], 0));
                    train(&mut |t| {
                        t.idle = 40;
                        t.train.manual = Some(Manual {
                            throttle: 1.0,
                            steer: 0,
                            inverted: false,
                            car: 0,
                        });
                    });
                    s.server_tick(true, &[OVERWORLD]);
                    assert_eq!((counts(), fuel()), (vec![5, 1], 1600));
                    train(&mut |t| assert!(t.idle < 40));
                    s.server_tick(true, &[OVERWORLD]);
                    assert_eq!((counts(), fuel()), (vec![5, 1], 1599));
                    // The last of it, then none: a vault's isn't burnt.
                    train(&mut |t| t.train.fuel.left = 0);
                    s.server_tick(true, &[OVERWORLD]);
                    assert_eq!((counts(), fuel()), (vec![5], 1600));
                    train(&mut |t| t.train.fuel.left = 0);
                    s.server_tick(true, &[OVERWORLD]);
                    assert_eq!((counts(), fuel()), (vec![5], 0));
                });
            },
        );
    }

    #[test]
    fn fuel_comes_from_what_a_carriage_shares() {
        isolated_assembly(
            "glue::trains::fuel::tests::fuel_comes_from_what_a_carriage_shares",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                with_test_world(world, || {
                    let id = straight(0.0);
                    let key = cargo::key(id, 0);
                    let coal = |n| s.stack(COAL, n);
                    let store = |slots, source, internal| Stored {
                        slots,
                        source,
                        internal,
                    };
                    let dispenser = store(vec![Some(coal(3))], RidesAs::Block, true);
                    let depot = store(vec![Some(coal(1))], RidesAs::Depot, false);
                    let crate_ = store(vec![Some(coal(64)), None], RidesAs::Crate, false);
                    let burnt = |s: &mut TestServer, storage: Vec<Stored>| {
                        let offsets = (0..).map(|x| [x, 2, 0]);
                        actors::set_carried_storage(0, key, offsets.zip(storage).collect());
                        with_world(|w| {
                            let t = &mut w.railway.trains[0].train;
                            t.fuel.left = 0;
                            t.manual = Some(Manual {
                                throttle: 1.0,
                                steer: 0,
                                inverted: false,
                                car: 0,
                            });
                        });
                        s.server_tick(true, &[OVERWORLD]);
                        let left = with_world(|w| w.railway.trains[0].train.fuel.left);
                        let count = |s: &Option<ItemStack>| s.as_ref().map_or(0, ItemStack::count);
                        let slots = actors::carried_storage(0, key).unwrap();
                        let counts: Vec<u32> = slots.iter().map(|(_, s)| count(&s[0])).collect();
                        (left.unwrap(), counts)
                    };
                    // A dispenser keeps its own, a depot gives its stack.
                    assert_eq!(burnt(&mut s, vec![dispenser.clone()]), (0, vec![3]));
                    let both = vec![dispenser, depot];
                    assert_eq!(burnt(&mut s, both), (1600, vec![3, 0]));
                    // A creative crate gives without end.
                    assert_eq!(burnt(&mut s, vec![crate_]), (1600, vec![64]));
                });
            },
        );
    }

    fn lava(search: &mut FuelSearch<'_>) -> Option<i32> {
        assert_eq!(
            (
                search.carriages().collect::<Vec<_>>(),
                search.key().as_u128() > 0
            ),
            (vec![0], true)
        );
        assert!(search.fluids(1, None).is_empty());
        assert!(search.fluids(0, Some("nobody:kind")).is_empty());
        let held = search.fluids(0, None).into_iter().next()?;
        let bucket = crate::platform::FluidStack {
            amount: 1000,
            ..held
        };
        (search.drain(0, None, &bucket) == 1000).then_some(200)
    }

    #[test]
    fn a_registered_fuel_is_asked_when_the_cargo_has_nothing_that_burns() {
        isolated_assembly(
            "glue::trains::fuel::tests::a_registered_fuel_is_asked_when_the_cargo_has_nothing_that_burns",
            || {
                use crate::api::trains::fuel::{RegisterError, register_fuel};
                use crate::glue::contraptions::mounted_fluids::fixture;
                let refused = register_fuel("create:lava", lava).unwrap_err();
                let id = "create:lava".into();
                assert_eq!(refused, RegisterError::ReservedNamespace { id });
                assert!(refused.to_string().contains("train fuels"));
                register_fuel("mymod:lava", lava).unwrap();
                let (mut s, world) = fixture::server();
                with_test_world(world, || {
                    let id = straight(0.0);
                    let key = cargo::key(id, 0);
                    with_world(|w| w.railway.trains[0].key = 9);
                    actors::storage_from_nbt(
                        &s.level(),
                        key,
                        Some(&fixture::mixed_carried(1_500, 1_000)),
                    );
                    let coal = s.stack(COAL, 1);
                    actors::set_carried_storage(0, key, vec![([0, 2, 0], vec![Some(coal)].into())]);
                    let mut run = |fuel: i32| {
                        with_world(|w| {
                            let t = &mut w.railway.trains[0].train;
                            t.fuel.left = fuel;
                            t.manual = Some(Manual {
                                throttle: 1.0,
                                steer: 0,
                                inverted: false,
                                car: 0,
                            });
                        });
                        s.server_tick(true, &[OVERWORLD]);
                        let fuel = with_world(|w| w.railway.trains[0].train.fuel.left).unwrap();
                        (fuel, cargo::fluids(0, id, 1).first().map_or(0, |f| f.1))
                    };
                    // Its coal first.
                    assert_eq!(run(0), (1600, 1_500));
                    assert_eq!(run(0), (200, 500));
                    assert_eq!(run(200), (199, 500));
                    // Not enough left for the addon's: what it drained stays.
                    assert_eq!(run(0), (0, 500));
                });
            },
        );
    }

    #[test]
    fn an_addon_s_fuel_is_taken_only_as_it_burns() {
        isolated_assembly(
            "glue::trains::fuel::tests::an_addon_s_fuel_is_taken_only_as_it_burns",
            || {
                use crate::api::trains::fuel::register_fuel;
                use crate::glue::contraptions::mounted_fluids::fixture;
                fn panics(search: &mut FuelSearch<'_>) -> Option<i32> {
                    lava(search);
                    panic!("the addon's mistake");
                }
                fn no_ticks(search: &mut FuelSearch<'_>) -> Option<i32> {
                    lava(search).map(|_| 0)
                }
                fn other(_: &mut FuelSearch<'_>) -> Option<i32> {
                    Some(7)
                }
                // Asked in the order they came, also one replaced.
                register_fuel("mymod:panics", panics).unwrap();
                register_fuel("mymod:none", no_ticks).unwrap();
                register_fuel("mymod:lava", other).unwrap();
                register_fuel("mymod:other", other).unwrap();
                register_fuel("mymod:lava", lava).unwrap();
                let (mut s, world) = fixture::server();
                with_test_world(world, || {
                    let id = straight(0.0);
                    let key = cargo::key(id, 0);
                    with_world(|w| w.railway.trains[0].key = 9);
                    let carried = fixture::mixed_carried(3_000, 1_000);
                    actors::storage_from_nbt(&s.level(), key, Some(&carried));
                    let held = || cargo::fluids(0, id, 1).first().map_or(0, |f| f.1);
                    with_world(|w| {
                        w.railway.trains[0].train.manual = Some(Manual {
                            throttle: 1.0,
                            steer: 0,
                            inverted: false,
                            car: 0,
                        });
                    });
                    // Offered, but the train doesn't burn.
                    let offers = offer(&mut s.level());
                    assert_eq!((offers[0].ticks, held()), (200, 3_000));
                    burn(&mut s.level(), offers);
                    assert_eq!(held(), 3_000);
                    // Clients are told of the tanks, and it is cargo that moved.
                    with_world(|w| w.railway.trains[0].idle = 40);
                    let sent = actors::dirty_serial(0, key);
                    s.server_tick(true, &[OVERWORLD]);
                    assert_eq!(held(), 2_000);
                    assert!(actors::dirty_serial(0, key) > sent);
                    with_world(|w| assert!(w.railway.trains[0].idle < 40));
                    super::super::railway_loaded_for_test();
                    assert_eq!(crate::api::trains::trains().unwrap()[0].fuel_ticks, 200);
                    // Registered again, the one that panicked is asked again, and still first.
                    register_fuel("mymod:panics", other).unwrap();
                    assert_eq!(offer(&mut s.level()).len(), 0);
                    with_world(|w| w.railway.trains[0].train.fuel.left = 0);
                    assert_eq!(offer(&mut s.level())[0].ticks, 7);
                });
            },
        );
    }

    #[test]
    fn an_addon_s_fuel_reaches_the_tanks_of_the_kind_it_asks_for() {
        isolated_assembly(
            "glue::trains::fuel::tests::an_addon_s_fuel_reaches_the_tanks_of_the_kind_it_asks_for",
            || {
                use crate::glue::contraptions::mounted_fluids::fixture;
                let (mut s, world) = fixture::server();
                with_test_world(world, || {
                    let id = straight(0.0);
                    let key = cargo::key(id, 0);
                    let carried = fixture::mixed_carried(3_000, 1_000);
                    actors::storage_from_nbt(&s.level(), key, Some(&carried));
                    let lv = s.level();
                    let mut search = FuelSearch::new(&*lv.host, Tanks::of(0, id, 1), 9, false);
                    let own = Some(fixture::FUEL_KIND);
                    let held = |search: &mut FuelSearch<'_>, kind| {
                        let fluids = search.fluids(0, kind);
                        fluids.iter().map(|f| f.amount).collect::<Vec<_>>()
                    };
                    assert_eq!(held(&mut search, None), [3_000]);
                    assert_eq!(held(&mut search, own), [1_000]);
                    let lots = FluidStack {
                        amount: 9_000,
                        ..search.fluids(0, own).remove(0)
                    };
                    assert_eq!(search.drain(0, Some("nobody:kind"), &lots), 0);
                    assert_eq!(search.drain(1, own, &lots), 0);
                    assert_eq!(search.drain(0, None, &lots), 0);
                    assert_eq!(search.drain(0, own, &lots), 1_000);
                    assert_eq!(search.drain(0, own, &lots), 0);
                    assert!(held(&mut search, own).is_empty());
                    assert_eq!(held(&mut search, None), [3_000]);
                    let order = |back| {
                        let tanks = Tanks::of(0, 1, 3);
                        FuelSearch::new(&*lv.host, tanks, 9, back)
                            .carriages()
                            .collect::<Vec<_>>()
                    };
                    assert_eq!((order(false), order(true)), (vec![0, 1, 2], vec![2, 1, 0]));
                });
            },
        );
    }

    #[test]
    fn the_carriage_in_front_burns_first() {
        isolated_assembly(
            "glue::trains::fuel::tests::the_carriage_in_front_burns_first",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                with_test_world(world, || {
                    let id = straight(0.0);
                    let keys = [0, 1].map(|car| cargo::key(id, car));
                    let fill = |key, slot| {
                        actors::set_carried_storage(0, key, vec![([0, 2, 0], vec![slot].into())]);
                    };
                    for key in keys {
                        fill(key, Some(s.stack(COAL, 2)));
                    }
                    let offered = |s: &mut TestServer, speed| {
                        with_world(|w| {
                            let t = &mut w.railway.trains[0];
                            t.cars.resize(2, Vec::new());
                            t.train.speed = speed;
                            t.train.manual = Some(Manual {
                                throttle: 1.0,
                                steer: 0,
                                inverted: false,
                                car: 0,
                            });
                        });
                        let offers = offer(&mut s.level());
                        assert_eq!(offers.len(), 1);
                        let From::Slot(key, ..) = offers[0].from else {
                            panic!("not a slot's");
                        };
                        key
                    };
                    assert_eq!(offered(&mut s, 0.5), keys[0]);
                    assert_eq!(offered(&mut s, -0.5), keys[1]);
                    // One without fuel leaves it to the other.
                    fill(keys[0], None);
                    assert_eq!(offered(&mut s, 0.5), keys[1]);
                });
            },
        );
    }

    #[test]
    fn an_addon_s_fuel_drains_the_carriage_in_front_first() {
        isolated_assembly(
            "glue::trains::fuel::tests::an_addon_s_fuel_drains_the_carriage_in_front_first",
            || {
                use crate::api::trains::fuel::register_fuel;
                use crate::glue::contraptions::mounted_fluids::fixture;
                fn front(search: &mut FuelSearch<'_>) -> Option<i32> {
                    let car = search.carriages().next()?;
                    let held = search.fluids(car, None).into_iter().next()?;
                    let some = FluidStack {
                        amount: 100,
                        ..held
                    };
                    (search.drain(car, None, &some) == 100).then_some(50)
                }
                register_fuel("mymod:front", front).unwrap();
                let (mut s, world) = fixture::server();
                with_test_world(world, || {
                    let id = straight(0.0);
                    let keys = [0, 1].map(|car| cargo::key(id, car));
                    for key in keys {
                        let carried = fixture::mixed_carried(1_000, 0);
                        actors::storage_from_nbt(&s.level(), key, Some(&carried));
                    }
                    let mut taken = |speed| {
                        with_world(|w| {
                            let t = &mut w.railway.trains[0];
                            t.cars.resize(2, Vec::new());
                            t.train.speed = speed;
                            t.train.manual = Some(Manual {
                                throttle: 1.0,
                                steer: 0,
                                inverted: false,
                                car: 0,
                            });
                        });
                        let offers = offer(&mut s.level());
                        with_world(|w| w.railway.trains[0].train.fuel.look = Refuelled::Burnt);
                        burn(&mut s.level(), offers);
                        keys.map(|key| actors::carried_tanks(0, key)[0].mounted().tank.amount)
                    };
                    assert_eq!(taken(0.5), [900, 1_000]);
                    assert_eq!(taken(-0.5), [900, 900]);
                });
            },
        );
    }

    #[test]
    fn what_an_item_leaves_goes_onto_its_like_or_into_an_empty_slot() {
        isolated_assembly(
            "glue::trains::fuel::tests::what_an_item_leaves_goes_onto_its_like_or_into_an_empty_slot",
            || {
                let (mut s, world) = TestServer::with_create(&[(VAULT, 0)], &[]);
                with_test_world(world, || {
                    let key = cargo::key(straight(0.0), 0);
                    let vault = crate::glue::contraptions::num(s.state(VAULT));
                    with_world(|w| w.railway.trains[0].cars[0].push(([0, 3, 0], vault)));
                    let stack = |n| s.stack(COAL, n);
                    let (one, held) = (stack(1), vec![None, Some(stack(63)), None]);
                    actors::set_carried_storage(
                        0,
                        key,
                        vec![
                            // A vault's room is not the fuel's (`fuelItems`).
                            ([0, 3, 0], vec![None, Some(stack(1))].into()),
                            ([0, 2, 0], held.into()),
                        ],
                    );
                    let slots = || -> Vec<u32> {
                        let storage = actors::carried_storage(0, key).unwrap();
                        let count = |s: &Option<ItemStack>| s.as_ref().map_or(0, ItemStack::count);
                        storage
                            .iter()
                            .flat_map(|(_, s)| s.iter().map(count))
                            .collect()
                    };
                    put_back(&mut s.level(), key, one.clone());
                    assert_eq!(slots(), [0, 1, 0, 64, 0]);
                    put_back(&mut s.level(), key, one);
                    assert_eq!(slots(), [0, 1, 1, 64, 0]);
                });
            },
        );
    }
}
