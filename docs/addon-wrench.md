# Addon wrench items (`create::api::wrench`)

Use `create::api::wrench` to make an addon item behave as Create's wrench (`WrenchItem`).

## Registration

Call `register_wrench` on both sides during mod registration (`Hooks::register`), after declaring
your item:

```rust
use create::api::wrench::register_wrench;
use mod_api::Registrar;

fn register(r: &mut dyn Registrar) {
    register_wrench(r, "example:brass_wrench").unwrap();
}
```

- Attaches Create's wrench `ItemPart` to the item so right-clicking turns `IWrenchable` blocks,
  sneak-right-clicking dismantles Create blocks and picks up `create:wrench_pickup` blocks, and
  subsystem wrench hooks (pipes, copycats, belt casings, funnels, whistles, cart assemblers,
  brackets, crafters, etc.) respond to it.
- Makes Create's held-wrench checks (value boxes, minecart instant pickup, train relocation,
  deployers, contraptions, logistics and stock gauges) recognize the item alongside `create:wrench`.
- Calling `register_wrench` twice for the same id in one registration pass is a no-op.
- Items in `create:` or `minecraft:` and malformed ids are refused.

## Queries

- `is_wrench(item: &str) -> bool`: returns `true` for `"create:wrench"` and any item registered
  with `register_wrench`.
- `is_wrench_stack(host: &dyn Host, stack: &ItemStack) -> bool`: same check on an `ItemStack`.

## Not in this port yet

Create's rotation wheel (`RadialWrenchHandler`/`RadialWrenchMenu`) is missing from the port
altogether, including for `create:wrench` (issue #893); until it lands, a registered wrench
cannot open it either. `WrenchEventHandler`'s fallback for vanilla/NeoForge `c:tools/wrench`
tagged items is also not ported: register an addon item with `register_wrench` instead.
