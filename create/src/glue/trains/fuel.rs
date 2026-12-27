//! Trains burn what their carriages carry (`Train.burnFuel`): any furnace fuel in a storage block
//! but an item vault (`fuel_blacklist`), one at a time, and run at the powered speeds meanwhile.
//!
//! The engine looks for fuel in the middle of its tick, where the carriages' items can't be
//! reached: [`offer`] tells it before the tick what each train would burn, and [`burn`] takes that
//! item once it did.

use super::cargo;
use crate::glue::contraptions::{actors, mounted_items};
use crate::glue::packages::body::with_count;
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{Host, HostTransaction as _, ItemStack, ServerHost};
use create_engine::trains::Refuelled;

/// The next item a train burns.
pub(super) struct Offer {
    train: u32,
    key: [i32; 3],
    ticks: i32,
    from: From,
}

/// Where in a carriage it is.
enum From {
    /// A slot of the storage block at an offset.
    Slot([i32; 3], usize),
    /// A storage an addon keeps itself.
    Addon,
}

/// Tells each train that may look for fuel in its next tick how long its next item burns.
pub(super) fn offer(lv: &mut ServerLevel<'_>) -> Vec<Offer> {
    let hungry: Vec<(u32, usize, bool)> = with_world(|w| {
        (w.railway.trains.iter())
            .filter(|t| t.train.looks_for_fuel())
            // `iterateFromBack`.
            .map(|t| (t.id, t.cars.len(), t.train.speed < 0.0))
            .collect()
    })
    .unwrap_or_default();
    let offers: Vec<Offer> = hungry
        .into_iter()
        .filter_map(|(train, cars, back)| {
            (0..cars)
                .map(|i| if back { cars - 1 - i } else { i })
                .find_map(|car| in_carriage(lv, train, car))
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
                (!no_fuel.contains(at)).then_some((ticks, From::Slot(*at, slot)))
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
        Some((ticks?, From::Addon))
    })?;
    Some(Offer {
        train,
        key,
        ticks,
        from,
    })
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
        let took = match offer.from {
            From::Slot(at, slot) => take_one(lv.dim, offer.key, at, slot),
            From::Addon => {
                let handlers = mounted_items::carried(lv.dim, offer.key);
                take_from_addon(&mut *lv.host, &handlers)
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
            put_back(lv, offer.key, left);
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
                            });
                        });
                        let offers = offer(&mut s.level());
                        assert_eq!(offers.len(), 1);
                        offers[0].key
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
