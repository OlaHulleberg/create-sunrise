# Addon Redstone Links (`create::api::links`)

`create::api::links` lets another mod's block or controller participate in Create's Redstone Link networks
(`LinkBehaviour`, `IRedstoneLinkable`, `RedstoneLinkNetworkHandler`).

Participants join the same per-level networks as Create's `create:redstone_link` blocks and Linked Controllers.
Transmitters and receivers interoperate across mods within the range the settings give (`linkRange`, 256 blocks unless changed). Their frequency slots can be
tuned by right-clicking, rendered on the block and copied via Create's clipboard. Links leave the network when
their chunk unloads and keep their settings across saves. Linked Controllers can bind to addon links here;
Java's `LinkedControllerItem` binds only to Create's own Redstone Link.

## Registering a block

Call `register_link` from `Hooks::register` **on both sides**, after declaring the block and its block entity type:

```rust
use create::api::links::{
    FrequencySlot, LinkParticipant, LinkSlots, SignalChange, SignalQuery, register_link,
};
use mod_api::Direction;

fn slots() -> LinkSlots {
    LinkSlots::new(
        FrequencySlot::new([0.25, 0.75, 1.0], Direction::South),
        FrequencySlot::new([0.75, 0.25, 1.0], Direction::South),
    )
}

fn read_signal(q: &SignalQuery<'_>) -> i32 {
    q.property("power")
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(0)
}

fn on_signal(ctx: &mut SignalChange<'_>) {
    // Update the receiver's block state, block entity, or neighbours using ctx.host_mut(),
    // ctx.level(), ctx.pos(), and ctx.signal() (0..=15).
}

// Inside Hooks::register:
let tx_kind = r.block_entity_type("example:linked_tx").blocks(&["example:linked_tx"]).build();
register_link(r, "example:linked_tx", &tx_kind, |_| {
    Some(LinkParticipant::transmitter(slots(), read_signal))
})?;

let rx_kind = r.block_entity_type("example:linked_rx").blocks(&["example:linked_rx"]).build();
register_link(r, "example:linked_rx", &rx_kind, |_| {
    Some(LinkParticipant::receiver(slots(), on_signal))
})?;
```

- **State changes** are picked up automatically when the block is placed, changes state, or is removed.
- **Mode switching:** `LinkFn` chooses transmitter or receiver from block state and block entity data.
  Returning `None` takes the block off the network but keeps its current frequencies for when it rejoins.
- **Frequency slots:**
  - `LinkSlots::redstone_link(facing)` uses Create's `RedstoneLinkFrequencySlot` positions for a thin plate.
    On a full cube the slots sit inside the block and cannot be clicked; use `LinkSlots::new` instead.
  - `LinkSlots::new(first, last)` with `FrequencySlot::new(offset, facing)` puts custom slots in block-local
    `[0.0, 1.0]` coordinates (with optional `.with_scale(scale)` and `.with_rotation(y_deg, x_deg)`).
  - `LinkSlots::none()` omits on-block interactive/rendered slots (use `set_frequency` or saved data instead).
- **Signal suppliers and updates:**
  - `SignalQuery` provides `host()`, `level()`, `pos()`, `state`, `properties`, `property(name)`, and `data`.
    Returned values are clamped to `0..=15`.
  - Neighbour updates automatically schedule a re-evaluation of the transmitter's signal supplier on the next
    level tick.
  - When a transmitter's signal changes from its own interaction or block entity tick (without a block-state or
    neighbour-block change), call `notify_signal_change(host, level, pos)`.
  - When block entity data changes the block's mode or slot positions without a block-state change, call
    `refresh(host, level, pos)`.
  - Java's network handler calls a receiver on joining and on each applicable network update. Here the callback
    runs on the level tick and only when the received strength changes. A callback that keeps retuning its own
    link and changing that strength will be called again every tick.
- **Persistence:** The block entity saves `FrequencyFirst`, `FrequencyLast` and `LastKnownPosition` (from Java's
  `LinkBehaviour`), and `Transmit` and `Receive` (from `RedstoneLinkBlockEntity`). Data that arrives after the
  block entity is applied on the level tick. At a different position (for example after `/clone`), the frequencies
  stay but the transmit and receive strengths are recomputed.
- **Re-entrancy:** every query that needs the world answers `false`/`None` (never panics) when called from inside
  one of Create's own world writes.
- **Virtual transmitters:** `add_virtual_transmitter` returns an id the caller owns. It has no block or chunk,
  survives chunk unloads, and stays until `remove_virtual_transmitter` or the world closes; remove it when its
  controller is gone.
- **Conflicts:** `create:` and `minecraft:` ids, malformed ids, blocks registered with
  `create::api::blocks::acts_as`, Create's own `create:kinetic` block entity type, and blocks or types registered
  for another addon role are refused. `acts_as`, `register_part` and belt processing refuse a block registered
  here in turn.

## Controllers, reads, and virtual transmitters

Controllers and other blocks can also inspect/tune placed links or transmit without a block (`IRedstoneLinkable`):

| Function | Purpose |
|---|---|
| `frequencies(host, level, pos)` | Read a link's `Frequencies { first, last }` (`LinkBehaviour.getNetworkKey`) |
| `set_frequency(host, level, pos, first, stack)` | Tune the first (`true`) or second (`false`) slot (`LinkBehaviour.setFrequency`) |
| `received_signal(level, pos)` | Read a receiver's current signal `0..=15` |
| `transmitted_signal(level, pos)` | Read a transmitter's current signal `0..=15` |
| `has_loaded_power(host, first, last)` | Whether any loaded transmitter (placed or virtual) powers this frequency (`RedstoneLinkNetworkHandler.hasAnyLoadedPower`) |
| `is_listened(host, level, first, last)` | Whether any receiver in `level` listens on this frequency |
| `add_virtual_transmitter(host, level, pos, first, last, strength)` | Register a virtual transmitter (`0..=15`) returning `Option<VirtualLinkId>` |
| `update_virtual_transmitter(level, id, pos, strength)` | Move and/or update strength (`0..=15`) of a virtual transmitter |
| `remove_virtual_transmitter(level, id)` | Remove a virtual transmitter and update affected receivers |
