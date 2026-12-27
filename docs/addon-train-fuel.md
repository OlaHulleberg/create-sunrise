# Fuel for trains (`create::api::trains::fuel`)

From the release after `6.0.11-0.2.11`. A train burns the furnace fuel its carriages carry as it runs (`Train.burnFuel`): one item
at a time, from any shared storage but an item vault. Meanwhile it has the speeds and acceleration of `trains.poweredTrainStats`.
`register_fuel` adds a fuel of an addon's own, such as fluid from tanks it carries:

```rust
use create::api::trains::fuel::{FuelSearch, register_fuel};
use mod_api::FluidStack;

/// 100 mB of anything in the addon's fuel tanks lasts 10 seconds.
fn burn(search: &mut FuelSearch<'_>) -> Option<i32> {
    for carriage in search.carriages() {
        for held in search.fluids(carriage, Some("mymod:fuel")) {
            let some = FluidStack { amount: 100, ..held };
            if held.amount >= 100 && search.drain(carriage, Some("mymod:fuel"), &some) == 100 {
                return Some(200);
            }
        }
    }
    None
}

// In Hooks::register:
register_fuel("mymod:liquid_fuel", burn)?;
```

- **When it is asked:** on the server, in a tick a train may burn fuel, has none left and carries no item that burns. A train looks
  for fuel on its way to a station, also while it waits at a red signal or an actor holds it up, and while its driver holds
  forward or back. It doesn't at a station or as it coasts. The registered fuels
  are asked in the order they were registered, until one gives some.
- **What it gives:** the ticks its fuel lasts. The train is faster from that same tick on. The ticks count down only while the train
  burns, and are saved with it. How fast it runs is Create's setting, whatever the fuel, as `fuelTicks` has it in Java.
- **What it takes:** what it drained is gone only if the train burns it. Nothing is taken when the callback returns `None` or no
  ticks, panics, or the train turns out not to burn in that tick; it is asked again then. So look and drain, and keep no count of
  your own in the callback.
- **`carriages`** goes from the front, or from the back while the train runs backwards, as Create looks for items.
- **`fluids(carriage, kind)`** and **`drain(carriage, kind, fluid)`** reach Create's tanks and an addon's
  [mounted tanks](addon-mounted-fluids.md) without a kind for `None`, or those of one storage kind. Taking fluid starts the train's
  idle time again (`IdleCargoCondition`), as any cargo moved does.
- **How much is left:** `Train::fuel_ticks` of `trains()`.

An item needs no registration: anything with a burn time in a furnace is burnt.
