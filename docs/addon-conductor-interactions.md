# Train conductors (`create::api::trains::conductors`)

Lets an addon's block act as a train conductor beside train controls and take Create's conductor
clicks (`ConductorBlockInteractionBehavior`), as a lit blaze burner does. Declare the block's
states as usual; the callback decides which ones conduct.

```rust
use create::api::trains::conductors::{self, ScheduleUpdate};
use mod_api::{BlockState, Host, HostBlockStates, Registrar};

fn conducting(host: &dyn Host, state: BlockState) -> bool {
    state
        .property(&host.block_states(), "active")
        .ok()
        .flatten()
        == Some("true")
}

// `onScheduleUpdate`: show on the carriage that the block holds the schedule.
fn on_schedule(update: &ScheduleUpdate<'_>) -> Option<BlockState> {
    update.with_property("occupied", if update.has_schedule { "true" } else { "false" })
}

// Inside Hooks::register:
conductors::register_conductor(r, "mymod:cap", conducting, Some(on_schedule))?;
```

## Registration

`register_conductor(r, block, is_valid, on_schedule_update)` registers the behavior for `block`.
Call it from `Hooks::register`; registering on both sides is fine, since only the server asks the
callbacks. Registering the same block again replaces both callbacks. A malformed id is refused
(`RegisterError::InvalidId`) as is one in `create:` or `minecraft:`
(`RegisterError::ReservedNamespace`). Nothing else on the block's registration is changed.

## Conducting

`is_valid` is `ConductorBlockInteractionBehavior.isValidConductor`: it is asked when a carriage
is assembled, to count the block beside train controls on the carriage
(`CarriageContraption.blockConductors`), and on each main-hand click on the block on a carriage.
The count is saved with the train, as in Java: if the block later takes a state `is_valid` refuses,
it goes on conducting, also after a reopen, but takes no clicks, so nobody can take the schedule off
there. Trains saved before 0.2.8 are counted once as they load. When it returns `true` beside controls, the block drives the train as a lit blaze burner
does, on the side it stands: the conductor flags, schedule driving and save/load are the same as
Create's own block conductors. A state for which it returns `false` does not conduct; the block
is not counted, and a click takes the ordinary carriage path (for example a moving interaction
registered with `create::api::contraptions::register_moving_interaction`, or carried storage).

`is_valid` is asked while Create assembles or reads a train, when the railway may not be there yet, so it must be pure and quick: do not
change the world or call `create::api` writes. If it panics, the whole conductor registration is
dropped until the game restarts, as for other API callbacks ([the callback contract](addon-api.md#a-callback-that-panics)), and the block
conducts none.

## Clicks

A valid conductor's main-hand click on a carriage is Create's conductor click
(`ConductorBlockInteractionBehavior.handlePlayerInteraction`), exactly as for a lit blaze
burner:

- A held `create:schedule` hands it to the train, with the conductor advancement, confirm sound
  and green "applied to train" action bar message; a schedule with no stops is refused with the
  deny sound and message.
- An empty hand takes the train's schedule back (including an auto-schedule, with no item), with
  the pickup sound and the removed message.
- A train its driver paused with a schedule runs on, with the confirm sound and "continued"
  message; on an entry that cannot run, the schedule is handed back with the "cannot run" message
  and pickup sound.
- A click on a valid conductor not beside controls gets the deny sound and
  "non-controlling seat" message.
- Any held item with a schedule on the train, another schedule too, is refused with the deny sound and "remove
  with empty hand" message.

These clicks are on carriages only; a conductor block standing in the world or on a non-train
contraption has no conductor click.

## Schedule updates

The optional `on_schedule_update` is `ConductorBlockInteractionBehavior.onScheduleUpdate`, with
its `blockStateSetter` consumer represented by the returned state:

- On a click that hands a schedule to the train, it is called with `has_schedule = true` and the
  block's current state on the carriage before the schedule is set.
- On a click that takes the schedule back (empty hand, an auto-schedule, or a paused entry that
  cannot run), it is called with `has_schedule = false` and the current state after the schedule
  is gone.
- It is not called for schedules changed elsewhere (a station's auto-schedule, the schedule
  screen, commands) or for a click that continues a paused train, refuses a click, or fails to
  take the schedule.

Return `Some(state)` to set that state on the block at the clicked carriage position, or `None`
to leave it. Only a state of the same block is applied; any other state is ignored. The change
goes into the carriage's carried blocks, is saved with the train, and reaches clients in the
train's next tick. `ScheduleUpdate::state` is the block's state before the change,
`ScheduleUpdate::has_schedule` says which way it changed, `ScheduleUpdate::with_property(name,
value)` builds a state with one property changed, and `ScheduleUpdate::host()` reads the host.
The callback runs on the server and must change nothing else; if it panics, the whole conductor
registration is dropped and the schedule change still happens.

## Limits

A conductor's click behavior is Create's standard one and is not overridable, as
`handlePlayerInteraction` is final in Java. There is no client-side callback and no separate
`onScheduleUpdate` for schedules changed outside a conductor click. A block has at most one
conductor registration; registering again replaces it.
