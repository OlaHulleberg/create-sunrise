# Addon Redstone Links (`create::api::links`)

`create::api::links` lets another mod's block or controller participate in Create's Redstone Link networks (`LinkBehaviour`, `IRedstoneLinkable`, `RedstoneLinkNetworkHandler`, `RedstoneLinkFrequencySlot`, `LinkHandler`, `LinkRenderer`).

Participants join the same per-level networks as Create's own `create:redstone_link` blocks and Linked Controllers: transmitters and receivers interoperate across mods within 256 blocks (`RANGE`), tune their frequency slots by right-clicking, render frequency items, copy/paste via Create's clipboard, bind to Linked Controllers, drop from networks on chunk unload, and persist across saves.

## Registering a block

Call `register_link` from `Hooks::register` **on both sides**, after declaring the block and its block entity type:

```rust
use create::api::links::{
    LinkParticipant, LinkQuery, LinkSlots, SignalChange, SignalQuery, register_link,
};
use mod_api::{Direction, Registrar};

fn facing_of(q: &LinkQuery<'_>) -> Direction {
    match q.property("facing") {
        Some("south") => Direction::South,
        Some("east") => Direction::East,
        Some("west") => Direction::West,
        Some("up") => Direction::Up,
        Some("down") => Direction::Down,
        _ => Direction::North,
    }
}

fn read_signal(q: &SignalQuery<'_>) -> i32 {
    q.property("power")
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(0)
}

fn linked_transmitter(q: &LinkQuery<'_>) -> Option<LinkParticipant> {
    let slots = LinkSlots::redstone_link(facing_of(q));
    Some(LinkParticipant::transmitter(slots, read_signal))
}

fn on_signal(ctx: &mut SignalChange<'_>) {
    // Update the receiver's block state, block entity, or neighbours using ctx.host_mut(),
    // ctx.level(), ctx.pos(), and ctx.signal() (0..=15).
}

// Inside Hooks::register:
let tx_kind = r.block_entity_type("example:linked_tx").blocks(&["example:linked_tx"]).build();
register_link(r, "example:linked_tx", &tx_kind, linked_transmitter)?;

let rx_kind = r.block_entity_type("example:linked_rx").blocks(&["example:linked_rx"]).build();
register_link(r, "example:linked_rx", &rx_kind, |_| {
    Some(LinkParticipant::receiver(LinkSlots::redstone_link(Direction::Up), on_signal))
})?;
```

- **State changes** are picked up automatically when the block is placed, changes state, or is removed.
- **Mode switching (`tx/rx`):** returning `LinkParticipant::transmitter` or `LinkParticipant::receiver` from `LinkFn` based on block state or block entity data switches the block's role in the network. Returning `None` removes the block from its network.
- **Frequency slots:**
  - `LinkSlots::redstone_link(facing)` uses Create's standard `RedstoneLinkFrequencySlot` positions on `facing`.
  - `LinkSlots::new(first, last)` with `FrequencySlot::new(offset, facing)` places custom slots in block-local `[0.0, 1.0]` coordinates (with optional `.with_scale(scale)` and `.with_rotation(y_deg, x_deg)`).
  - `LinkSlots::none()` omits on-block interactive/rendered slots (use `set_frequency` or saved data instead).
- **Signal suppliers and updates:**
  - `SignalQuery` provides `host()`, `level()`, `pos()`, `state`, `properties`, `property(name)`, and `data`. Returned values are clamped to `0..=15`.
  - Neighbour updates automatically schedule a re-evaluation of the transmitter's signal supplier on the next level tick.
  - When a transmitter's signal changes from its own interaction or block entity tick (without a block-state or neighbour-block change), call `notify_signal_change(host, level, pos)`.
  - When block entity data changes the block's mode or slot positions without a block-state change, call `refresh(host, level, pos)`.
- **Persistence:** Create saves `FrequencyFirst`, `FrequencyLast`, `Transmit`, `Receive`, and `LastKnownPosition` in the block entity's saved NBT and restores them on chunk load. When `LastKnownPosition` differs from the loaded position (for example after `/clone`), frequencies stay and `Transmit`/`Receive` reset so the signal supplier re-evaluates at the new position. A saved frequency stack is decoded without the item registry: its item id and its components' network bytes are kept (a stack whose only component is its potion contents is named by its potion).
- **Refresh:** `refresh(host, level, pos)` asks the registered `LinkFn` again after block entity data changed. If it returns `None` the link leaves its network and is removed; a block that is not registered as a link (Create's own, say) is never removed by it.
- **Signals:** a transmitter's supplier is clamped to `0..=15`; a receiver's callback runs when its network's strongest in-range signal changes, with that strength. `has_loaded_power` looks at every open dimension, as Create's handler does; `is_listened` only at the given level.
- **Re-entrancy:** every query that needs the world answers `false`/`None` (never panics) when called from inside one of Create's own world writes.
- **Slot fields:** `FrequencySlot`'s fields are public; a non-finite offset or angle, or a zero/negative scale, is ignored when the slot is hit-tested or drawn (the block's centre and Create's `0.4975` scale).
- **Virtual transmitters:** `add_virtual_transmitter` returns an id the caller owns. It has no block or chunk, survives chunk unloads, and stays until `remove_virtual_transmitter` or the world closes; remove it when its controller is gone.
- **Conflicts:** `create:` and `minecraft:` ids, malformed ids, blocks registered with `create::api::blocks::acts_as`, Create's own `create:kinetic` block entity type, and blocks or types registered for another addon role are refused. `acts_as`, `register_part` and belt processing refuse a block registered here in turn.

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
