# Schedule instructions and wait conditions (`create::api::trains::schedule`)

From the release after `6.0.11-0.2.4`. Use `create::api::trains::schedule::register_condition` to
make an addon's train schedule wait condition run (`Schedule.CONDITION_TYPES`,
`ScheduleWaitCondition.tickCompletion`). A train that waits at a station on a registered condition
asks the callback each tick, as Create asks its own conditions, and leaves when its column is met.
From the release after `6.0.11-0.2.11`, `register_instruction` does the same for an instruction
(`Schedule.INSTRUCTION_TYPES`, `ScheduleInstruction.start`), and `register_editor` lets players put
either in a schedule and change it on the schedule's screen.

| Item | What it is | Create anchor |
|---|---|---|
| `register_condition(id, callback)` | Registers `callback` for saved conditions whose `Id` is `id`; `Result<(), RegisterError>` | `Schedule.CONDITION_TYPES` |
| `ConditionFn` | `fn(&ConditionContext<'_>, &Compound) -> Wait` | `ScheduleWaitCondition.tickCompletion` |
| `Wait` | `Pending` or `Complete` | `tickCompletion`'s `boolean` |
| `ConditionContext` | `train_id`, `key`, `entry`, `station`, `day_time`, `elapsed_ticks`, `station_entity_ticking` | The `Level` and `Train` given to `tickCompletion` |
| `register_instruction(id, takes_conditions, callback)` | Registers `callback` for saved instructions whose `Id` is `id` | `Schedule.INSTRUCTION_TYPES`, `ScheduleInstruction.supportsConditions` |
| `InstructionFn` | `fn(&StartContext<'_>, &Compound) -> Start` | `ScheduleInstruction.start` |
| `Start` | `Next`, `Retry`, `Travel(filter)` or `TravelTo(stations)` | What `start` does to the `ScheduleRuntime`, and the `DiscoveredPath` it returns |
| `StartContext` | `train_id`, `key`, `entry`, `station`, `stations`, `day_time`, `on_the_way` | The `ScheduleRuntime` and `Level` given to `start` |
| `ConditionContext` and `StartContext`: `blocks(id)`, `items()`, `fluids()` | What the train's carriages carry: `CarriedBlock { carriage, local, state, data }`, stacks and fluids | `Train.carriages`, `Contraption.getBlocks`, `Carriage.storage` |
| `register_editor(kind, id, editor)` | Lets the schedule's screen add and change the part | `IScheduleInput` |
| `Editor`, `Input` | The part's inputs, first `Data`, icon and summary | `initConfigurationWidgets`, `getSummary` |
| `RegisterError` | `InvalidId`, `ReservedNamespace` or, for an editor, `InvalidInputs` | |
| `entries(train_id)` | `PartView.available` is `true` for a registered instruction or condition | `Schedule.entries` |

## Registration

Call `register_condition` from `Hooks::register`. Only the server asks the callback, so calling it
on both sides does no harm. The callback gets the condition's saved `Data` compound and decides
from it:

```rust
use create::api::trains::schedule::{ConditionContext, Wait, register_condition};
use mod_api::{Compound, Tag};

/// Waits at least `Ticks` ticks, then until the station's chunk ticks entities.
fn loaded_after(ctx: &ConditionContext<'_>, data: &Compound) -> Wait {
    let wanted = match data.get(&"Ticks".into()) {
        Some(Tag::Int(n)) => (*n).max(0) as u32,
        _ => 0,
    };
    // `None` only away from a station; `Some(false)` while the chunk is unloaded or not ticking.
    match ctx.station_entity_ticking {
        Some(true) if ctx.elapsed_ticks >= wanted => Wait::Complete,
        _ => Wait::Pending,
    }
}

// Inside Hooks::register:
register_condition("example:loaded_after", loaded_after)?;
```

A schedule holds the condition as Create saves any condition, `{Id: "example:loaded_after",
Data: {Ticks: 200}}`. With an [editor](#the-schedules-screen) players add and change it on the
schedule's screen. Without one the screen keeps such a condition but can't add it, so schedules
holding it are made outside the screen (a schedule item given with its data by a command, for
example).

## Instructions

```rust
use create::api::trains::schedule::{Start, StartContext, register_instruction};
use mod_api::{Compound, Tag};

/// To the station named in `Text` by day, and on to the next entry by night.
fn by_day(ctx: &StartContext<'_>, data: &Compound) -> Start {
    match data.get(&"Text".into()) {
        Some(Tag::String(name)) if ctx.day_time.rem_euclid(24000) < 12000 => {
            Start::Travel(name.to_string_lossy())
        }
        _ => Start::Next,
    }
}

// Inside Hooks::register:
register_instruction("example:by_day", true, by_day)?;
```

The server asks the callback when a train comes to the entry, and does what it answers in that tick:

| Answer | What the train does | Told to its owner, once |
|---|---|---|
| `Start::Next` | The instruction is done: on to the next entry with no wait, as after `ChangeTitleInstruction` | Nothing |
| `Start::Retry` | It waits: asked again after 40 ticks (`startCooldown`) | Nothing |
| `Start::Travel(filter)` | To the best station whose name matches, `*` standing for any text, as `DestinationInstruction` | No path, or no station of that name |
| `Start::TravelTo(stations)` | To the best of these stations, as `StartContext::stations` lists them (`Navigation.findPathTo`) | No path |

- The best station is the one Create's route search finds cheapest. With `TravelTo`, a station that is gone,
  in assembly mode or on another graph is skipped. With none left the departure fails.
- A failed departure is asked again after 40 ticks, like `Retry`. The owner reads Create's own messages, as from
  `DestinationInstruction`, and is told when it works again.
- `Retry` says nothing, as `startCooldown` alone. An instruction that wants its owner told answers `TravelTo` with
  an empty list (no path), or a `Travel` that no station matches (no station of that name).
- `Travel` and `TravelTo` need a conductor. Without one the owner is told so, and the callback is asked again after
  40 ticks. `Next` and `Retry` go nowhere and need none.
- With `takes_conditions` (`supportsConditions`) the train waits on the entry's conditions once it is there.
  Without it they are not looked at, and it goes on at once.

`on_the_way` is true when a travelling train may look for its way again, as Create's
does every 100 blocks and at cross signals: answer as for a departure. The train may turn out not to
be due yet, and the answer is then left unused. When it is due, `Retry` lets it travel on, and so does
`Next`, but then the entry is done, as in Create, and its conditions are not waited for; the entry after it
may be asked on the same trip. After a `Retry` or a failed search the 40 ticks count from the arrival, as in
Create: the conditions are looked at after them.

### By what the train carries

From the release after `6.0.11-0.2.15`, `ctx.blocks(id)`, `ctx.items()` and `ctx.fluids()` read what the train's
carriages carry, as they do for a [condition](#the-context): to the charger by the energy left in a mod's own
accumulators, for example, where a Java instruction reads `runtime.train.carriages`.

```rust
/// To the charger while the train's cells hold less than `Need`, else on to the next entry.
fn charge(ctx: &StartContext<'_>, data: &Compound) -> Start {
    let int = |c: &Compound, key: &str| match c.get(&key.into()) {
        Some(Tag::Int(n)) => i64::from(*n),
        _ => 0,
    };
    let cells = ctx.blocks("example:cell");
    let energy: i64 = cells.iter().filter_map(|b| b.data.as_ref()).map(|d| int(d, "Energy")).sum();
    if energy < int(data, "Need") {
        Start::Travel("Charger*".into())
    } else {
        Start::Next
    }
}
```

### Arrival times

Create predicts the arrivals of its `DestinationInstruction` only. Which answer an addon's instruction will
give isn't known before the train comes to it, so:

- **On its way** for an addon's entry, or waiting at the station it was sent to (`Travel` and `TravelTo`),
  the train is shown on display boards at that station, as with any other entry.
- **Ahead in the schedule**, an addon's entry is never predicted, whatever it answers, and the entries after
  it are predicted as if it took no time.

### Effects in the world

The callback can't change the world, as the railway is held. An instruction that should, such as one that
powers a redstone link, notes what to do in the addon's own state and answers `Start::Next`; the addon does it in
its own server tick. While `on_the_way` is false each answer is carried out, so it is noted once each time a
train comes to the entry.

## The schedule's screen

```rust
use create::api::trains::schedule::{Editor, Input, PartKind, register_editor};
use mod_api::{Compound, Tag, Text};

fn summary(data: &Compound) -> Text {
    let ticks = match data.get(&"Ticks".into()) {
        Some(Tag::Int(t)) => *t,
        _ => 0,
    };
    Text::literal(format!("Loaded, {ticks} ticks"))
}

let editor = Editor::new()
    .with_defaults(Compound::from([("Ticks".into(), Tag::Int(200))]))
    .with_icon("minecraft:clock")
    .with_summary(summary)
    .with_input(
        Input::number("Ticks", 0, 121, 0, 1200)
            .with_step(20)
            .with_title("example.schedule.ticks"),
    );
register_editor(PartKind::Condition, "example:loaded_after", editor)?;
```

An instruction's editor is registered the same way, with `PartKind::Instruction`. An editor counts for its own
kind only: a condition and an instruction of the same id each need one.

Register both on both sides. `register_instruction`'s `takes_conditions` tells the client whether to show the
entry's conditions, and to give a new one its first. As for the editor: the client shows it, and the server takes a part that a client added or
changed only when it has the editor too. The screen lists it after Create's own, in the order they
were registered, under the name `<namespace>.schedule.condition.<path>` or
`<namespace>.schedule.instruction.<path>`, as in Create.

- `Input::number(key, x, width, min, max)` scrolls through whole numbers, both ends included, and
  keeps an int. `with_step` and `with_suffix` set how far it goes at once and the text after it. With Shift it
  goes five times as far, or as `with_shift_step` says, to a multiple of that.
- `Input::select(key, x, width, options)` scrolls through options and keeps the index, an int.
- `Input::text(key, x, width)` and `Input::integer(key, x, width)` are a text box, one to an editor,
  and keep a string of up to `MAX_TEXT` (256) UTF-16 units; `integer` takes a whole number only and
  may be left empty.
- An input lies `x` pixels into a line of `MAX_INPUT` (121) pixels. One that doesn't fit there, has
  no key, another's key or nothing to choose, or a second text box, is refused with `InvalidInputs`.
- When the editor closes, every input writes what it shows, touched or not, as in Create. A saved
  number out of its range is shown, and then written, as the nearest in it.
- `with_summary` gives the text shown in the schedule, from the part's `Data`; otherwise its name is.
  If it panics it is [dropped](addon-api.md#a-callback-that-panics), and the name is shown.
- Keys in `Data` that no input writes are kept as they were.

The server checks what the screen sends. It takes a part with an editor when it is as the schedule
held it, or when each input's value is one that input can write and all other keys are those of the
editor's defaults or of a part of that kind and id already in the schedule. Otherwise nothing is
changed and the player is told so. Commands and other mods can still put anything in a schedule, so
the callback should not trust `Data`.

## When it is asked

- On the server, during the railway's tick (from the overworld), for each train standing at an
  entry whose instruction takes conditions and that is waiting on it (`POST_TRANSIT`). Within a
  column, conditions are met in order, so only the condition at the head of each column is asked.
  Create's `tickConditions` moves on at the first column already met, so columns after it are not
  asked that tick.
- Never while the train is paused, travelling, before it leaves, cooling down after a failed
  departure, or on an entry that holds an unregistered part.
- Once a tick for each such column, before the railway ticks, and its answer is used that tick.

## What the answers do

- `Wait::Pending`: not met yet. The train stays where it is, the column's timer grows by one tick
  (saturating), and the next tick's `elapsed_ticks` is one more. As with Create's own conditions,
  an empty-handed click on the train's conductor still takes its schedule back.
- `Wait::Complete`: met. The column moves on to its next condition, whose timer starts at zero; the
  train leaves once one column has met all its conditions, as Create's do. A column that completes
  keeps its progress whatever the other columns answer that tick.

## The context

- `train_id` is the live `Train::id`, reassigned on reload; `key` is the train's durable
  `TrainKey`, as `Train::key`. Key saved addon state (departure history, for example) by `key`.
- `entry` is the index of the schedule entry being waited at.
- `station` is the station the train stands at (dimension, position and name), or `None`.
- `day_time` is the overworld's day time, as Create passes the overworld to `tickCompletion`.
- `elapsed_ticks` is how many ticks this condition has answered `Pending` since its column reached
  it, before this evaluation. It is saved with the train, so it survives a pause and a reload.
- `station_entity_ticking` says whether the station's position ticks entities in its own
  dimension (`isPositionEntityTicking`), read as Create's `Unloaded` condition reads it and without
  loading the chunk. It is `Some(false)` when the chunk is unloaded or doesn't tick entities, in
  any dimension, and `None` only when the train stands at no station.

- From the release after `6.0.11-0.2.11`, `blocks(id)`, `items()` and `fluids()` look into the
  train's carriages, for a condition on what they hold: the energy in a mod's own accumulators, for
  example.
  - `blocks` gives each block of that id with its carriage's index, its offset there, its state and
    its block entity's `data` as it rides, `id` included. The stacks of a chest, or of another block
    that rides as storage, are in `items()`, not in its `data`. A block without a block entity has
    `None`, and so has each of Create's own blocks, which this port keeps in a form of its own:
    read their state, `items()` and `fluids()`.
  - `items` has every stack in the carriages' shared storage and `fluids` the fluid of each tank that
    isn't empty, as Create's own cargo conditions count them, with what an addon
    [keeps itself](addon-contraptions.md) for its moving blocks. A dispenser's or dropper's stacks
    aren't in it, nor is a [mounted fluid storage](addon-mounted-fluids.md) of a mod's own kind.
  - All are read when asked, each tick the train waits. Ask only for what the condition needs.

## Unregistered conditions

A saved instruction or condition whose id is not registered stays in the schedule as it was saved, `Data` and all
(on schedule items, station auto-schedules, the railway save and in the schedule screen). Its
`PartView.available` is `false`. A train pauses before it starts or waits at an entry holding one,
keeps every column's progress and never resumes by itself. The driver's click hands such a
schedule back and says it can't run. Install the addon that registers the id, then set the train
going again: the wait goes on with the progress it had. A registered condition reads `available:
true` in `schedule::entries`, and the train's `dwell`, `waited` and arrival predictions are worked
out as for an entry of Create's own conditions (from its columns made only of delays).

## Contracts

- A callback is a plain function pointer that must be pure: it reads only its context and
  `Data`. It is asked while the railway is held, so `create::api::trains` reads made from it answer
  `None`. It must not change the world.
- If the callback panics it is [dropped](addon-api.md#a-callback-that-panics): trains whose
  schedule holds its id pause as for an unregistered condition, their progress kept, and go on
  when they are started again after the game restarts. Other trains run on.
- Nothing is loaded for it: no chunk is loaded to answer `station_entity_ticking`, and no
  callback is asked for a train that isn't waiting.
- Re-registering an id replaces its callback, for trains already waiting too. Ids in `create:`
  or `minecraft:` and malformed ids are refused.

## Limits compared with Create

- `ScheduleWaitCondition.tickCompletion` keeps a mutable context tag per column. Here the timer
  `elapsed_ticks` is all a condition keeps between ticks, besides what the addon keys by `key`.
- A condition has no status line of its own (`getWaitingStatus`): the train shows Create's general
  one.
- An editor has no item slots (`slotsTargeted`), one text box and one line of inputs, and its
  summary is one line.
- `ScheduleInstruction.start` has the whole `ScheduleRuntime` in hand. Here an instruction doesn't
  set the schedule's title or the train's throttle, nor hand over a path of its own: Create finds the
  way to the station.
- Metadata entries and timed effects (a redstone pulse, for example) are not exposed; see
  [Effects in the world](#effects-in-the-world).
