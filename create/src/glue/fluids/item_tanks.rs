//! Items with a fluid handler of their own (`Capabilities.FluidHandler.ITEM`) that are no bucket:
//! another mod's canister. Asking one takes the server, so which items have a handler is learned
//! once the data is loaded, and only those are asked.

use crate::glue::addon_calls::Role;
use crate::glue::logistics::items;
use crate::glue::names::Named as _;
use crate::platform::{
    FluidResource, Host, HostTransaction as _, ITEM_FLUIDS, ItemPlace, ItemStack, ResourceHandler,
    ScratchError, ServerHost, TransactionContext,
};
use create_engine::drain::Emptying;
use create_engine::processing::Output;
use create_engine::tank::{BUCKET, Fluid};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{PoisonError, RwLock};

/// The items whose stacks have a fluid handler.
static HOLDERS: RwLock<BTreeSet<String>> = RwLock::new(BTreeSet::new());

static RELEARN: AtomicBool = AtomicBool::new(false);

/// Asks the items again with the next level tick: the server's data loaded again.
pub(super) fn relearn() {
    RELEARN.store(true, Ordering::Relaxed);
}

/// Learns which items have a fluid handler, once after [`relearn`].
pub(crate) fn learn_again(host: &mut dyn ServerHost) {
    if !RELEARN.swap(false, Ordering::Relaxed) {
        return;
    }
    let mut found = BTreeSet::new();
    for item in host.item_keys() {
        let id = item.name(&*host);
        let has = ask(host, &id, ItemStack::of(item), |_, _, handler| {
            handler.is_some()
        });
        if has == Some(true) {
            found.insert(id);
        }
    }
    *HOLDERS.write().unwrap_or_else(PoisonError::into_inner) = found;
    super::clicks::forget_told();
}

/// Whether stacks of item `id` have a fluid handler.
pub(crate) fn has_handler(id: &str) -> bool {
    HOLDERS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(id)
}

/// The items [`has_handler`] knows.
pub(super) fn holders() -> Vec<String> {
    let held = HOLDERS.read().unwrap_or_else(PoisonError::into_inner);
    held.iter().cloned().collect()
}

/// What `look` reads of the fluid handler of one of `stack`, item `id`: whatever it changes is
/// undone. None when its mod panicked, now or before.
fn ask<R>(
    host: &mut dyn ServerHost,
    id: &str,
    stack: ItemStack,
    look: impl FnOnce(&mut dyn ServerHost, &TransactionContext, Handler<'_>) -> R,
) -> Option<R> {
    let stack = items::with_count(&stack, 1)?;
    let looked = host.scratch_slots(stack, |host, tx, place| {
        Err::<(), _>(with_handler(host, tx, place, id, look))
    });
    match looked {
        Err(ScratchError::Aborted(answer)) => answer,
        _ => None,
    }
}

type Handler<'a> = Option<&'a dyn ResourceHandler<FluidResource>>;

fn with_handler<R>(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    place: &ItemPlace,
    id: &str,
    look: impl FnOnce(&mut dyn ServerHost, &TransactionContext, Handler<'_>) -> R,
) -> Option<R> {
    Role::FluidItem.call(id, "fluid handler", || {
        let handler = place.capability(host, &ITEM_FLUIDS);
        look(host, tx, handler.as_deref())
    })
}

/// `drain(1000)`: the first fluid that comes out, and how much of it.
fn drain(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    handler: Handler<'_>,
) -> Option<(FluidResource, u32)> {
    let handler = handler?;
    (0..handler.size(host)).find_map(|i| {
        let resource = handler.resource(host, i)?;
        let out = handler.extract(host, tx, &resource, BUCKET).ok()?;
        (out > 0).then_some((resource, out))
    })
}

/// What an item with a fluid handler holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Contents {
    /// What `GenericItemEmptying.emptyItem`, simulated, gives.
    pub(crate) drained: Option<Fluid>,
    /// The fluid of each of its tanks (`FluidContentsAttribute.extractFluids`).
    pub(crate) tanks: Vec<Fluid>,
}

/// What one of `stack` holds, itself unchanged.
pub(crate) fn contents(host: &mut dyn ServerHost, stack: &ItemStack) -> Contents {
    let id = items::id_of(&*host, stack);
    ask(host, &id, stack.clone(), |host, tx, handler| {
        let mut tanks = Vec::new();
        for i in 0..handler.map_or(0, |h| h.size(host)) {
            let held = handler.and_then(|h| Some((h.resource(host, i)?, h.amount(host, i))));
            if let Some((resource, 1..)) = held {
                tanks.extend(super::handler::fluid_of(&*host, &resource));
            }
        }
        let drained = drain(host, tx, handler);
        Contents {
            drained: drained.and_then(|(f, _)| super::handler::fluid_of(&*host, &f)),
            tanks,
        }
    })
    .unwrap_or_default()
}

/// `GenericItemEmptying.emptyItem` of one of `stack`, which itself stays as it is: `execute` says
/// whether this is the emptying itself, which alone tells what is left. None when nothing comes
/// out.
pub(crate) fn empty(
    host: &mut dyn ServerHost,
    stack: &ItemStack,
    execute: bool,
) -> Option<Emptying> {
    let id = items::id_of(&*host, stack);
    if !has_handler(&id) {
        return None;
    }
    let named = |host: &dyn Host, (f, amount): (FluidResource, u32)| {
        Some((super::handler::fluid_of(host, &f)?, amount))
    };
    if !execute {
        let (fluid, amount) = ask(host, &id, stack.clone(), |host, tx, handler| {
            drain(host, tx, handler).and_then(|out| named(&*host, out))
        })??;
        return Some(Emptying {
            fluid,
            amount,
            leftover: None,
        });
    }
    let one = items::with_count(stack, 1)?;
    let emptied = host.scratch_slots(one, |host, tx, place| {
        let out = with_handler(host, tx, place, &id, drain).flatten();
        out.and_then(|out| named(&*host, out)).ok_or(())
    });
    let ((fluid, amount), (first, second)) = emptied.ok()?;
    let leftover = first.or(second).map(|left| Output {
        count: left.count().min(u32::from(u8::MAX)) as u8,
        ..Output::one(items::key_of(&*host, &left))
    });
    Some(Emptying {
        fluid,
        amount,
        leftover,
    })
}

/// `GenericItemFilling.canItemBeFilled` of one of `stack`: a tank of it has room.
pub(crate) fn has_room(host: &mut dyn ServerHost, stack: &ItemStack) -> bool {
    let id = items::id_of(&*host, stack);
    fillable(&id)
        && ask(host, &id, stack.clone(), |host, _, handler| {
            handler.is_some_and(|h| {
                (0..h.size(host)).any(|i| h.amount(host, i) < h.capacity(host, i, None))
            })
        }) == Some(true)
}

/// Whether item `id` is one a handler fills: Create fills buckets itself, and never a milk bucket.
fn fillable(id: &str) -> bool {
    !matches!(id, "minecraft:bucket" | "minecraft:milk_bucket") && has_handler(id)
}

/// `GenericItemFilling.getRequiredAmountForItem` of one of `stack`, which stays as it is: how much
/// of the `available` `fluid` it takes. None when it takes none.
pub(crate) fn takes(
    host: &mut dyn ServerHost,
    stack: &ItemStack,
    fluid: Fluid,
    available: u32,
) -> Option<u32> {
    let id = items::id_of(&*host, stack);
    if !fillable(&id) {
        return None;
    }
    ask(host, &id, stack.clone(), |host, tx, handler| {
        put(host, tx, handler, fluid, available.min(i32::MAX as u32))
    })?
}

/// `GenericItemFilling.fillItem` of one of `stack`, which itself stays as it is: what it is with
/// `amount` of `fluid` in it (nothing, if filling uses it up). None when it doesn't take just that.
pub(crate) fn fill(
    host: &mut dyn ServerHost,
    stack: &ItemStack,
    fluid: Fluid,
    amount: u32,
) -> Option<Option<ItemStack>> {
    let id = items::id_of(&*host, stack);
    let one = items::with_count(stack, 1)?;
    let filled = host.scratch_slots(one, |host, tx, place| {
        let took = with_handler(host, tx, place, &id, |host, tx, handler| {
            put(host, tx, handler, fluid, amount)
        });
        if took.flatten() == Some(amount) {
            Ok(())
        } else {
            Err(())
        }
    });
    let ((), (first, second)) = filled.ok()?;
    Some(first.or(second))
}

fn put(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    handler: Handler<'_>,
    fluid: Fluid,
    amount: u32,
) -> Option<u32> {
    let resource = FluidResource::of(&super::handler::stack_of(&*host, fluid, amount)?);
    let took = handler?.insert(host, tx, &resource, amount).ok()?;
    (took > 0).then_some(took)
}

#[cfg(test)]
pub(in crate::glue) mod tests {
    use super::*;
    use crate::glue::fluids::{clicks, machines};
    use crate::glue::trains::test_server::{BlockUse, TestServer, isolated_assembly};
    use crate::glue::world::{with_test_world, with_world};
    use crate::platform::{
        ComponentId, FluidStack, Identifier, ItemComponentFluidTank, ItemResource, Overanswered,
        Registrar, Tag, TransactionError,
    };
    use create_engine::drain::Drain;
    use create_engine::kinetics::Dir;

    pub(in crate::glue) const CANISTER: &str = "tankprobe:canister";
    const FLASK: &str = "tankprobe:flask";
    const FULL_FLASK: &str = "tankprobe:full_flask";
    const POUCH: &str = "tankprobe:pouch";
    pub(in crate::glue) const BOMB: &str = "tankprobe:bomb";
    /// A block's item with a tank.
    const CASK: &str = "minecraft:stone";
    const DRAIN: &str = "create:item_drain";
    const POS: [i32; 3] = [0, 64, 0];
    const PLAYER: u128 = 0xA11CE;

    /// A bucket of water in an item that is used up, turns into another or panics.
    struct Once(ItemPlace);

    impl ResourceHandler<FluidResource> for Once {
        fn size(&self, _: &mut dyn ServerHost) -> usize {
            1
        }
        fn resource(&self, host: &mut dyn ServerHost, _: usize) -> Option<FluidResource> {
            let is = self.0.resource(host)?;
            if is.as_stack().item().name(&*host) == FLASK {
                return None;
            }
            let water = host.fluid_key("minecraft:water")?;
            Some(FluidResource::of(&FluidStack::new(water, 1)))
        }
        fn amount(&self, host: &mut dyn ServerHost, i: usize) -> u32 {
            self.resource(host, i).map_or(0, |_| 1000)
        }
        fn capacity(&self, _: &mut dyn ServerHost, _: usize, _: Option<&FluidResource>) -> u32 {
            1000
        }
        fn insert_at(
            &self,
            host: &mut dyn ServerHost,
            _: &TransactionContext,
            _: usize,
            _: &FluidResource,
            _: u32,
        ) -> Result<u32, TransactionError<Overanswered>> {
            let is = self.0.resource(host).unwrap();
            let bomb = is.as_stack().item().name(&*host) == BOMB;
            assert!(!bomb, "the bomb went off");
            Ok(0)
        }
        fn extract_at(
            &self,
            host: &mut dyn ServerHost,
            tx: &TransactionContext,
            _: usize,
            _: &FluidResource,
            _: u32,
        ) -> Result<u32, TransactionError<Overanswered>> {
            let is = self.0.resource(host).unwrap();
            let went = match is.as_stack().item().name(&*host).as_str() {
                POUCH => self.0.extract(host, tx, &is, 1)?,
                FULL_FLASK => {
                    let flask = Identifier::parse(FLASK).unwrap();
                    let flask = ItemStack::of(host.item_key(&flask).unwrap());
                    self.0.exchange(host, tx, &ItemResource::of(&flask), 1)?
                }
                _ => panic!("the bomb went off"),
            };
            Ok(went * 1000)
        }
    }

    pub(in crate::glue) fn register(r: &mut dyn Registrar) {
        for id in [CANISTER, CASK] {
            r.item_capability(&ITEM_FLUIDS, id, |_, place| {
                let tank = ComponentId::new("minecraft:custom_data")?;
                Some(Box::new(ItemComponentFluidTank::new(
                    place.clone(),
                    tank,
                    4000,
                )))
            });
        }
        for id in [FLASK, FULL_FLASK, POUCH, BOMB] {
            r.item_capability(&ITEM_FLUIDS, id, |_, place| {
                Some(Box::new(Once(place.clone())))
            });
        }
    }

    /// `n` of `id` with `amount` of `fluid` each.
    pub(in crate::glue) fn filled(
        s: &TestServer,
        id: &str,
        n: u32,
        fluid: &str,
        amount: i32,
    ) -> ItemStack {
        let mut stack = s.stack(id, n);
        crate::glue::items::set_custom(
            &mut stack,
            &[
                ("id", Some(Tag::String(fluid.into()))),
                ("amount", Some(Tag::Int(amount))),
            ],
        );
        stack
    }

    pub(in crate::glue) fn know(s: &mut TestServer) {
        s.resolve_fluids(&["minecraft:water", "minecraft:lava"]);
        relearn();
        learn_again(s);
    }

    fn drains(test: &str, run: fn(&mut TestServer)) {
        isolated_assembly(&format!("glue::fluids::item_tanks::tests::{test}"), || {
            let items = [CANISTER, FLASK, FULL_FLASK, POUCH, BOMB, CASK];
            let (mut s, world) =
                TestServer::with_extra_states_and_items(&[(DRAIN, 0)], &items, |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    register(r);
                });
            with_test_world(world, || {
                know(&mut s);
                s.place(POS, DRAIN);
                run(&mut s);
            });
        });
    }

    fn drain_now() -> Drain {
        with_world(|w| w.dims[0].drains[&POS].clone()).unwrap()
    }

    /// How many of `stack`, thrown on a drain, still lie there after `ticks`, and the drain.
    fn thrown(s: &mut TestServer, stack: &ItemStack, ticks: u32) -> (u32, Drain) {
        with_world(|w| w.dims[0].drains.insert(POS, Drain::default()));
        let mut lying = Some(stack.clone());
        machines::drain_landed(&mut s.level(), POS, &mut lying);
        for _ in 0..ticks {
            machines::tick_drain(&mut s.level(), POS);
        }
        (lying.map_or(0, |s| s.count()), drain_now())
    }

    /// #1604: an item drain empties whatever tells it holds a fluid (`GenericItemEmptying`).
    #[test]
    fn a_drain_empties_another_mods_fluid_items() {
        drains("a_drain_empties_another_mods_fluid_items", |s| {
            let key = |s: &TestServer, stack: &ItemStack| items::key_of(s, stack);
            let lava = |n| Some((Fluid::Lava, n));
            let water = Some((Fluid::Water, 1000));
            let part = filled(s, CANISTER, 1, "minecraft:lava", 300);
            let much = filled(s, CANISTER, 3, "minecraft:lava", 3000);
            let less = filled(s, CANISTER, 1, "minecraft:lava", 2000);
            let empty = s.stack(CANISTER, 1);
            let full = s.stack(FULL_FLASK, 2);
            let pouch = s.stack(POUCH, 1);
            let flask = s.stack(FLASK, 5);
            for (stack, lies, fluid, left) in [
                (&part, 0, lava(300), Some(key(s, &empty))),
                (&much, 2, lava(1000), Some(key(s, &less))),
                (&full, 1, water, Some(FLASK.to_owned())),
                (&pouch, 0, water, None),
                (&flask, 0, None, Some(FLASK.to_owned())),
            ] {
                // One not emptied leaves with the ninth.
                let (lying, d) = thrown(s, stack, if fluid.is_some() { 20 } else { 8 });
                let held = d.held.map(|h| h.item);
                assert_eq!((lying, d.fluid, held), (lies, fluid, left), "{stack:?}");
            }
        });
    }

    /// One that panics stays as it is, and is not asked again.
    #[test]
    fn a_fluid_item_that_panics_is_let_through() {
        drains("a_fluid_item_that_panics_is_let_through", |s| {
            let bomb = s.stack(BOMB, 1);
            let (lying, d) = thrown(s, &bomb, 8);
            assert_eq!((lying, d.fluid), (0, None));
            let held = d.held.unwrap();
            assert_eq!((held.item.as_str(), held.count), (BOMB, 1));
            assert_eq!(held.position, 1.0, "it went on");
            assert!(Role::FluidItem.dropped(BOMB));
        });
    }

    /// The same by hand (`FluidHelper.tryEmptyItemIntoBE`), a block's item with a tank too.
    #[test]
    fn a_click_empties_another_mods_fluid_item_into_a_drain() {
        drains(
            "a_click_empties_another_mods_fluid_item_into_a_drain",
            |s| {
                s.join(PLAYER);
                let uses: &[BlockUse] = &[|host, _, click| clicks::use_item_on(host, click)];
                let lava =
                    |s: &TestServer, id, n, amount| filled(s, id, n, "minecraft:lava", amount);
                let one = |id: &str| vec![(id.to_owned(), 1)];
                for (stack, was, fluid, carried) in [
                    (lava(s, CANISTER, 1, 300), 0, 300, one(CANISTER)),
                    // No room for all of it: nothing happens.
                    (lava(s, CANISTER, 1, 900), 700, 700, one(CANISTER)),
                    (lava(s, CASK, 1, 800), 700, 1500, one(CASK)),
                    (
                        lava(s, CANISTER, 3, 1000),
                        0,
                        1000,
                        vec![(CANISTER.to_owned(), 2), (CANISTER.to_owned(), 1)],
                    ),
                ] {
                    with_world(|w| {
                        let d = w.dims[0].drains.entry(POS).or_default();
                        d.fluid = (was > 0).then_some((Fluid::Lava, was));
                    });
                    let at = (POS, Dir::Up, [0.5, 64.8, 0.5]);
                    let used = s.click(PLAYER, Some(&stack), at, uses);
                    assert!(used.consumes_action(), "{stack:?}");
                    assert_eq!(drain_now().fluid, Some((Fluid::Lava, fluid)), "{stack:?}");
                    assert_eq!(s.carried(PLAYER), carried, "{stack:?}");
                    s.empty(PLAYER);
                }
                // A plain block passes.
                assert!(!has_handler("minecraft:dirt"));
            },
        );
    }
}
