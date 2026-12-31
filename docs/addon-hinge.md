# Addon hinges (`create::api::contraptions::hinge`)

Lets an addon block hold the structure in front of it as Create's mechanical bearing does, and
turn it to whatever angle, at whatever speed, the addon asks. Create gathers the structure
exactly as a bearing's (`BearingContraption.assemble`): its storage, actors, seats and glue ride
along. Create also saves it, draws it on clients, runs its actors and lands it, and players stand,
sit and click on it as on a bearing's. The addon decides
when to assemble, which angle to head for and when to let go: a turret, a crane, a drawbridge or a
motor set to an angle are all rules of the addon's own on top of these four calls.

```rust
use create::api::contraptions::hinge::{self, AssembleError, TurnError};
use mod_api::{Direction, LevelRef, ServerHost};

// In Hooks::register, on both sides:
let kind = r
    .block_entity_type("example:turret")
    .blocks(&["example:turret"])
    .build();
hinge::register(r, "example:turret", &kind)?;

// On the server, from the level's own tick (the block entity's ticker, Hooks::level_tick_post):
fn aim(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], yaw: f32) {
    match hinge::turn_to(host, level, pos, yaw, 8.0) {
        Ok(()) => {}
        Err(TurnError::NotAssembled) => match hinge::assemble(host, level, pos, Direction::Up) {
            Ok(()) => {
                let _ = hinge::turn_to(host, level, pos, yaw, 8.0);
            }
            Err(AssembleError::Refused(why)) => log::debug!("turret at {pos:?}: {why}"),
            Err(_) => {}
        },
        Err(_) => {}
    }
}

fn stand_down(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    hinge::disassemble(host, level, pos);
}
```

## Where to call from

Call `assemble` and `disassemble` while the server ticks the hinge's own level: from the
block entity's ticker, a click on a block or `Hooks::level_tick_post`. `Hooks::server_tick` runs
while another level may be in place, and the game then writes no block in the hinge's: `assemble`
can return `LevelParked` there and `disassemble` `false`, and both change nothing. `turn_to` works
there too: clients are told in the level's own next tick.

## Registering

`hinge::register(r, block, &kind)` is called in `Hooks::register` on both sides, after the block
entity type is declared: clients draw the structure by it. Create attaches its hinge part to the
type once. Blocks that share the type share the part, but only the registered ones are hinges. A
second call for a block changes nothing. It refuses:

- an id that is not namespaced lowercase (`InvalidId`), or one in `create:` or `minecraft:`
  (`ReservedNamespace`);
- a block, or a block entity type, that acts as one of Create's blocks (`ActsAsCreate`);
- a block with another addon role its block entity can't share (`ConflictingRole`): a kinetic
  forwarder, rope or magnet, pole, Redstone Link, railway edge point, bogey or track material, or
  a filter slot, or a type attached to one. Those registrations refuse a hinge too;
- a type the game would not attach Create's part to (`BlockEntityPart`).

A **kinetic part** is allowed, as Create's own bearing is one:
[`kinetics::register_part`](addon-api.md#2-custom-blocks-as-kinetic-parts-createapikinetics) on the same block and
type, before or after `hinge::register`. Both parts work side by side, and Create's update tag
carries both parts' keys. A Create speed through the block does not turn the structure: only
`turn_to` does.

From the release after `6.0.11-0.2.13`, [settings](addon-settings.md#settings-on-a-hinge) are allowed too, as many as the
hinge needs: a speed, a mode, the ends of its swing.

## Assembling

`hinge::assemble(host, level, pos, facing)` is `MechanicalBearingBlockEntity.assemble` for the
hinge at `pos`. The structure in front of it on `facing` leaves the world, with Create's sound and
advancement. It stands at angle `0`, still, until `turn_to`. `facing` stays with the structure: it
turns about that axis and lands by it, whatever the block's own state says.

It returns `AssembleError`:

| Error | When |
| --- | --- |
| `WorldClosed` | No world is open. |
| `Busy` | Called from inside one of Create's callbacks, while Create is changing the world. |
| `NotLoaded` | `level` is not one of the world's, or `pos` is not loaded, or Create has not read its chunk yet (the first ticks after it loads). |
| `NotRegistered` | The block at `pos` is not a registered hinge. |
| `AlreadyAssembled` | The block already holds a structure. |
| `LevelParked` | The server is not ticking `level` now: see [Where to call from](#where-to-call-from). |
| `Refused(AssemblyRefused)` | Create refused the structure: see below. |

`AssemblyRefused` is Create's `AssemblyException`, which a refused bearing gets too:

| Reason | Create's | `LastException` |
| --- | --- | --- |
| `Empty` | `assemble` returning false: nothing in front that Create could take | not written |
| `TooLarge` | `structureTooLarge` (`kinetics.maxBlocksMoved`) | written |
| `Unmovable { pos, block }` | `unmovableBlock`: the block's position and id | written |
| `Unloaded { pos }` | `chunkNotLoaded` | written |
| `PistonMoving` | a mechanical piston on the structure is moving | not written |

A refused structure leaves the world as it was. As for a bearing, blocks Create could not take
drop. The exception goes into the block entity's `LastException`, for an overlay to show, and an
assembly that works clears it.

## Turning

`hinge::turn_to(host, level, pos, angle, rpm)` turns the structure toward `angle` degrees at `rpm`
and holds it there:

- It starts from where the structure stands now, also when it is on its way to an earlier
  target, and goes the short way round: the signed difference falls in `(-180, 180]`, and half a
  turn goes the positive way. `angle` may be any finite number, so `-90` and `270` are the same
  target.
  To go the long way round (a motor with limits, from `170` back to `-170` through `0`), aim less than half a
  turn ahead on that side, and further on before it gets there.
- `rpm` is revolutions per minute, as Create's speeds are: `0.3 * rpm` degrees a tick
  (`convertToAngular`). `0` holds the structure where it stands.
- It stops at `angle`, as a sequenced gearshift's turn stops (`Turn`'s limit).
- Clients are told once, with the speed and the degrees left to turn. They turn the structure
  smoothly by themselves and stop where it stops, so the server sends nothing per tick. A call
  that changes nothing (the target it already heads for at the same speed, the angle it stands
  at, or `0` rpm while it stands still) tells clients nothing, so an addon may call it every tick.
- A call that does change something sends the whole structure again to each player near it, since
  the game sends a block entity's data whole. Aiming at a new angle every tick costs about 36 kB/s
  for each player with 512 blocks of one kind, and more with mixed blocks. Aim a large structure
  again every few ticks, or only once the target has moved a degree or so.
- While an actor stalls the structure (`isStalled`, as a drill on a stone does), it stands still.
  When the actor lets go, it goes on toward its target from where it stood, without a jump.

It returns `TurnError`: `WorldClosed`, `Busy`, `NotLoaded` and `NotRegistered` as for `assemble`,
`NotAssembled` when the hinge holds nothing, `InvalidAngle` for an angle that is not finite and
`InvalidSpeed` for a speed that is not finite or is below zero.

## Disassembling and reading

`hinge::disassemble(host, level, pos)` is `MechanicalBearingBlockEntity.disassemble`. The
structure goes back into the world from where it stands now, turned to the nearest quarter turn
about its facing, and each block's state turns with it. A block whose place is taken drops. Its
actors stop, and its storage and glue go back with it. It returns `true` when the hinge held a
structure. It returns `false` otherwise, and also when no world is open, Create is changing it, the
server is not ticking the level, or `pos` is not a loaded registered hinge.

`hinge::state(host, level, pos)` returns a `HingeState`:

- `assembled`;
- `angle`, the angle now in `(-180, 180]`, also between ticks and turns, measured about the
  facing's axis as Create's bearing measures it;
- `stalled`, whether an actor stalls it.

It is `None` when no world is open, Create is changing it, or `pos` is not a loaded registered
hinge. Every call but `hinge::client`'s is server-thread only.

## Drawing what turns with the structure

Create draws the structure, not the block that holds it. From the release after `6.0.11-0.2.13`,
`hinge::client::angle(data, draw)` gives a block entity's own `block_entity_submit` the angle the
structure is drawn at in that frame (`IBearingBlockEntity.getInterpolatedAngle`), for a top like a
bearing's that turns with it:

```rust
use create::api::contraptions::hinge;

fn block_entity_submit(&self, _: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
    let angle = hinge::client::angle(event.entity.nbt(), &*event.draw);
    event.draw.push();
    // About the axis of the facing it was assembled with, here up.
    event.draw.rotate_about([0.0, 1.0, 0.0], angle.unwrap_or(0.0), [0.5; 3]);
    draw_top(event.draw);
    event.draw.pop();
}
```

It is in `(-180, 180]` and measured as `HingeState::angle` is, so about the positive way of the
axis whichever way the block faces. It is `None` when the data tells of no structure: nothing is
assembled, or the block entity sends an update tag of its own without `hinge::synced_keys`. The
angle is of that one frame, so don't keep what is drawn by it (`kinetics::client::keep`) while
there is one.

## Saving, syncing and removal

Create saves the structure in one place, with the block entity under `HingeContraption`. A crash
while the game is saving, with the structure over a chunk border, loses and doubles nothing: Create
logs what assembled and landed since the chunks were written, as for a bearing. The block entity's
own data is kept, apart from Create's keys:

- `HingeContraption`: the saved structure and its turn. It is there only in the saved data. While
  the chunk is loaded Create holds the structure itself, and it reads a saved one only as the chunk
  loads. So `/clone`, `/setblock`, a structure block, a schematic or another contraption copies or
  carries the block without it, also back to its own place;
- `Contraption`: its drawing, with the angle, speed, limit and start of the turn clients
  interpolate;
- `Actors`: its actors' drawing;
- `LastException`: a refused assembly.

On load a structure is taken back only from a well-formed entry, that is one with its hinge facing
and speed. An entry that can't be read is dropped, not turned into a bearing.

Clients read `Contraption`, `Actors` and `LastException` from the update tag. The game sends only
the first update tag a block entity type's parts give, in the order they were attached. A block
entity that sends an update tag of its own attaches its part before calling `register`, and puts
`hinge::synced_keys(data)` in its tag, along with `kinetics::synced_keys(data)` when it is a
kinetic part too and the data key of each of its settings. A key that is gone is in the tag as gone, so clients drop it.

When the hinge block goes in any way (broken, replaced, blown up, or turned into another block),
Create lands its structure from the angle it stands at then, as a broken
bearing's structure lands. That happens once, and the blocks go back into the world turned to the
nearest quarter turn. A structure whose block is no longer a registered hinge when the level ticks
lands the same way.

A hinge that holds a structure can't be moved by another one, like a running bearing
(`BlockMovementChecks`): the other structure assembles without it. One that holds nothing can.

## Limits

- One structure per block, anchored in front of it, and one turn at a time. There is no clockwork
  pair of hands, no sail or windmill speed and no gantry or piston motion.
- The structure carries no kinetic network of its own: like a bearing's, its blocks are cargo
  until they land.
