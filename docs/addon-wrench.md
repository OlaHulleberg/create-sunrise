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
- Add your item to the `c:tools/wrench` item tag as well: riding a chain conveyor and taking a
  chain off it are checked by that tag, not by `register_wrench`.
- **The tag alone** is enough to turn and dismantle Create's blocks, for players who may build
  (`WrenchEventHandler`), and to pass over a frogport's target. Such an item is no wrench elsewhere:
  it goes into filters and deployers and picks up no `create:wrench_pickup` block, as in Create.
- **Goes further than Create Java, on purpose:** most of Java's checks are
  `AllItems.WRENCH.isIn(stack)`, which only Create's own wrench passes, so a `WrenchItem` subclass
  there would still be put into a crate filter or a deployer and would open a station's screen.
  Here a registered wrench behaves as Create's wrench at every one of those checks, so addon
  wrenches work everywhere a player expects Create's wrench to; only the chain-conveyor checks
  stay tag-based (above).

## Queries

- `is_wrench(item: &str) -> bool`: returns `true` for `"create:wrench"` and any item registered
  with `register_wrench`.
- `is_wrench_stack(host: &dyn Host, stack: &ItemStack) -> bool`: same check on an `ItemStack`.

## Not in this port yet

Create's rotation wheel (`RadialWrenchHandler`/`RadialWrenchMenu`) is missing from the port
altogether, including for `create:wrench` (issue #893); until it lands, a registered wrench
cannot open it either. Use both `register_wrench` and the tag for a full addon wrench.
