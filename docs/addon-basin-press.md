# Press cycles over addon basin-like blocks (`create::api::basin`)

Use `create::api::basin` to let an addon basin-like block under Create's mechanical press
(`MechanicalPressBlockEntity`) read and run the press's cycle. In Java a block such as
Ratatouille's Squeeze Basin reads `pressingBehaviour.running`, `runningTicks` and
`getRunningTickSpeed()`, starts a cycle with `pressingBehaviour.start(Mode.BASIN)`, processes its
own recipe at half the cycle, and sets `basinRemoved = true` when it empties or is removed. These
calls expose the same operations without access to Create's classes.

## Functions and types

| Function / Type | Create anchor | What it does |
|---|---|---|
| `press_state(host, level, pos)` | `MechanicalPressBlockEntity` / `PressingBehaviour` | The `PressState` of the loaded press at `pos`, or `None` when that block is not a mechanical press |
| `start_press_basin(host, level, pos)` | `PressingBehaviour.start(PressingBehaviour.Mode.BASIN)` | Starts (or restarts from the top) a Basin cycle on the press at `pos`, telling its clients; `false` when there is no loaded press |
| `clear_press_basin(host, level, pos)` | `BasinOperatingBlockEntity.basinRemoved = true` | Marks the press's basin link removed; at its next turn the press stops its cycle, resets its ticks to `0` and tells clients; `false` when there is no loaded press |
| `PRESS_CYCLE` | `PressingBehaviour.CYCLE` | `240`: one cycle's ticks. The head is lowest and Create's press processes at `PRESS_CYCLE / 2` (`120`) |
| `PressMode` | `PressingBehaviour.Mode` | `World`, `Belt` or `Basin` |
| `PressState` | `PressingBehaviour.running`, `runningTicks`, `mode`, `finished`; `MechanicalPressBlockEntity.getKineticSpeed`; `PressingBehaviour.getRunningTickSpeed` | `running`, `ticks`, `mode`, `finished`, `speed` (signed RPM, `0.0` stopped/overstressed/frozen) and `tick_speed` (cycle ticks a game tick, `0` stopped) |

`pos` is always the mechanical press's position, two blocks above the addon block. `press_state`
takes `&dyn ServerHost`, the two actions `&mut dyn ServerHost`. They are server-thread only: `press_state` returns
`None` and the two actions return `false` when `pos` is not a loaded mechanical press, the world
isn't open, or they are called re-entrantly from inside one of Create's callbacks.

## Driving a press from an addon block

```rust
use create::api::basin::{self, PressMode, PRESS_CYCLE};

fn tick(host: &mut dyn mod_api::ServerHost, level: mod_api::LevelRef, pos: [i32; 3]) {
    let press = [pos[0], pos[1] + 2, pos[2]];
    let Some(state) = basin::press_state(&*host, level, press) else { return };
    if state.speed == 0.0 {
        return;
    }
    if state.running && state.mode == PressMode::Basin && state.ticks == PRESS_CYCLE / 2 {
        // Apply this block's recipe at `pos` and write its outputs back.
    }
    if state.running {
        return;
    }
    if has_matching_recipe(host, level, pos) {
        let _ = basin::start_press_basin(host, level, press);
    }
}

// When the addon block is emptied or removed:
fn emptied(host: &mut dyn mod_api::ServerHost, level: mod_api::LevelRef, pos: [i32; 3]) {
    let press = [pos[0], pos[1] + 2, pos[2]];
    let _ = basin::clear_press_basin(host, level, press);
}
```

`block_changed` sees every way a block can go, but has no `ServerHost`. Remember the position there
and clear at the end of the level's tick:

```rust
static GONE: Mutex<Vec<[i32; 3]>> = Mutex::new(Vec::new());

fn block_changed(&self, level: &dyn LevelHost, event: &mut BlockChangedEvent) {
    let vat = |state| level.state_block(state) == Some("mymod:vat");
    if vat(event.old) && !vat(event.new) {
        GONE.lock().unwrap().push([event.pos.x, event.pos.y, event.pos.z]);
    }
}

fn level_tick_post(&self, host: HostSide, event: &mut LevelTickPostEvent) {
    let HostSide::Server(host) = host else { return };
    // Only the level the block is in: keep the level's id beside the position if there are several.
    if event.level.dimension().id(&*host) != Some("minecraft:overworld") {
        return;
    }
    for pos in std::mem::take(&mut *GONE.lock().unwrap()) {
        emptied(host, event.level, pos);
    }
}
```

A press that isn't told only runs its cycle to the end over nothing, and stops.

- **Starting:** `start_press_basin` sets `running = true`, `mode = Basin` and `ticks = 0`, like
  `PressingBehaviour.start(Mode.BASIN)`, and also `finished = false`, which Java leaves as it was.
  Create's press turn then moves
  the head down and up at the press's speed (22/16 blocks deep in Basin mode), plays the
  activation sound at the bottom, and saves the cycle as its own. It does not check the press's
  speed or whether a cycle is already running: check `state.speed` first, as Java's Squeeze Basin
  does, and call it while `state.running` is false. Calling it while a cycle runs restarts the
  cycle from `0`.
- **Processing point:** the addon's own block-entity tick processes when `state.running` is true
  and `state.ticks == PRESS_CYCLE / 2`, as `SqueezeBasinBlockEntity.tick` checks
  `PressingBehaviour.CYCLE / 2`. Create's press knows only `create:basin` inventories, so over
  another block its own `Mode::Basin` application does nothing.
- **Stopping:** `clear_press_basin` sets the press's `basinRemoved` flag. As in Java, the flag is
  taken at the press's next turn (`BasinOperatingBlockEntity.tick`): the press clears its cycle
  (`running = false`, `ticks = 0`) and tells clients, spending that turn. Until then `press_state`
  still shows the running cycle, and a cycle started before that turn is stopped with it. Clearing an
  idle press is harmless.
- **Cycles end on their own:** with no Create basin below and no `currentRecipe` to match, a
  finished addon-basin cycle stops once past 240 ticks (`finished = true`) and the press
  looks for its own basin; the addon starts the next cycle when its own check calls
  `start_press_basin`. The addon controls restarts and reads the state it needs, as Squeeze Basin
  repeats its recipe each cycle.

## Limits compared with Create

- **Not offered:** the crumbs of the addon's own items at the bottom (`particleItems`), asking the
  press to look for its basin (`basinChecker.scheduleUpdate`), and the same three calls for a mixer.

- **Server state only:** `press_state` reads the server's press. Clients still receive the press's
  existing cycle sync from Create (`create:press`), so Create renders the head; an addon
  client-side block-entity renderer has no `create::api` read for the press's client angle.
- **No automatic basin link for other blocks:** Create's `BasinOperatingBlockEntity` and
  `MechanicalPressBlockEntity` still look only for `create:basin`, and the press's own
  `updateBasin`/`applyBasinRecipe` never process an addon block. The addon calls
  `press_state`, `start_press_basin` and `clear_press_basin` from its own tick, as Java's Squeeze
  Basin does. Its recipe type is its own (registered through [`register_recipe_type`](addon-basin.md)
  if it wants Create's `matching_recipes`/`apply_recipe` helpers for a `create:basin`).
- **Basin mode only:** there is no API to start a world or belt cycle, or to set Create's press
  `currentRecipe`. `start_press_basin` leaves `currentRecipe` as it was (`PressingBehaviour.start`
  does not touch it); the press applies Create basin recipes only over a real `create:basin`.
- **Running state is the press's:** a started cycle is saved as Create's own `Running`, `Mode`,
  `Finished` and `Ticks`, and continues when the press ticks again. As in Java, starting or clearing
  doesn't mark the chunk as changed: mark the addon's own block as changed when its contents are, or
  a kill after a save can bring the press back idle. `/reload` stops a running Basin cycle, which
  Java doesn't; the addon starts it again. The
  `basinRemoved` flag is not saved, as in Java. A stopped, unloaded or frozen level does not turn
  the press.
