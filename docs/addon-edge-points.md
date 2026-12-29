# Railway edge points (`create::api::trains::points`)

Use `create::api::trains::points::register_point` to make an addon block a railway edge point: it stands on Create's
track as a track observer does (`TrackEdgePoint`, `TrackObserver`, `TrackTargetingBehaviour`), and every route search
that crosses it pays the cost its callback gives, as Create's searches pay for stations, red signals and other trains
(`Navigation.search`, `Train.Penalties`). Create's own searches charge only for stations, signals and other
trains; addon edge points add their own costs. The rest (binding, overlap, saving, structures) follows Create's edge
points.

| Item | What it is | Create anchor |
|---|---|---|
| `register_point(r, block, kind, callback)` | Registers `block` (block entity type `kind`); `Result<(), RegisterError>` | `EdgePointType`, `TrackObserver` |
| `PointFn` | `fn(&PointQuery<'_>) -> Option<PointSpec>` | |
| `PointQuery` | `state`, `properties`, `data`; `property(name) -> Option<&str>` | |
| `PointSpec::new(penalty, directional)` | The cost (`u32`) and whether only one way pays | `Train.Penalties` |
| `refresh(host, level, pos)` | Asks the callback again; `Result<(), RefreshError>` | |
| `bound(level, pos)` | Whether the point stands on the track; `Option<bool>` | `TrackTargetingBehaviour.getEdgePoint` |
| `train_over(level, pos)` | The train over the point; `Option<TrainKey>` | `TrackObserver.getCurrentTrain` |
| `RegisterError` | `InvalidId`, `ReservedNamespace`, `Duplicate`, `InvalidBlock` | |
| `RefreshError` | `Unavailable`, `NotRegistered`, `InvalidTarget` | |

## Registration

Call `register_point` at registration, on both sides, after declaring the block and its block entity type:

```rust
use create::api::trains::points::{PointQuery, PointSpec, register_point};
use mod_api::Tag;

/// 400 both ways; a `Toll` in the block entity's data charges that instead, one way.
fn anchor(q: &PointQuery<'_>) -> Option<PointSpec> {
    match q.data.get(&"Toll".into()) {
        Some(Tag::Int(n)) => Some(PointSpec::new((*n).max(0) as u32, true)),
        // Switched off: free, but kept on the track (see "What it costs").
        _ if q.property("enabled") == Some("false") => Some(PointSpec::new(0, false)),
        _ => Some(PointSpec::new(400, false)),
    }
}

// Inside Hooks::register, after declaring the block and `kind`:
register_point(r, "mymod:penalty_anchor", &kind, anchor)?;
```

Ids in `create:` or `minecraft:` and malformed ids are refused. A block registered twice is refused (`Duplicate`): the
first callback stays. Blocks sharing one block entity type may each register with their own callback; Create's part is
attached to the type once. `InvalidBlock` refuses a block (or type) that acts as one of Create's blocks, is Create's
kinetic type, has another addon role (kinetic part or forwarder, Redstone Link, rope pulley, pole), or whose type takes
no part (one the game declares). From the release after `6.0.11-0.2.13` a machine over a belt (`processing`) or a spout
target can be an edge point too, registered in any order. Kinetic parts and forwarders, Redstone Links, `acts_as`
and the block families refuse edge point blocks in turn.

## The callback

It gets a `PointQuery`: the block's state, its properties by name (`q.property("enabled")` is `Some("true")` or
`Some("false")`, `None` for a property the state lacks) and its block entity's data. It is asked on the server thread
when the block entity loads (its chunk, a placement, a structure, a reload), when the block is placed or its state
changes, when a structure puts its data back, and on `refresh`; never during a route search, which reads only the cost
kept on the railway's graph. The first ask after a placement may come with empty data, before the block entity holds
its own. It must be pure and quick, and must not change the world or call Create's API. `None` means no edge point
now: no mark, no cost, `bound` answers `Some(false)`. If it panics it is [dropped](addon-api.md#a-callback-that-panics):
`refresh` answers `NotRegistered`, and each block's last answer stands until the block is next asked.

## Where it stands

Like a track observer, on the track picked in its block entity data (Create's `TargetTrack`, `TargetDirection` and,
on a curve, `Bezier`, relative to the block as a targeting item writes them), or with none, on the straight track
beside it. With no pick it faces the way a track observer with none does: the trains passing it on their right. It
binds only where a track observer could be picked: never on a junction (unless picked on a curve), nor within 0.75 of
a station, signal, track observer or other edge point. A point bound keeps its place, as in Create the first point
there stays: one placed later is refused, over a restart too; of points new to the graph the first in order of
position binds. Create's stations, signals and observers picked there later are refused as occupied; two signals
still merge as before. A point refused, or with no track, keeps its cost and binds once the graph lets it.

A structure (a bearing, a train) turns the pick with the block, as Create's `TrackTargetingBehaviour.transform` does
for its own blocks: the addon needs no hook, and the point binds to the track it was turned to, facing the way it was
turned. From the release after `6.0.11-0.2.13` one answering `None` as it is turned does so once it answers `Some`
again. Until then the turn waits in its data as `RotatedAxis` and is applied to the pick found there: take that key off
when writing a new pick.

A behaviour fix that came with this: the port's `Network::bind` now makes Create's own track observers with no pick
face the trains passing them on their right, as signals do (it bound them facing the other way). Their light and look
are unchanged.

## What it costs

`penalty` is added once each time a route search runs over the point; `directional` points charge only searches
running the way their pick faces (the way the player looked), others both ways. Penalties add up saturating at
`i32::MAX`, so `i32::MAX` and up costs the most a route can. A cost steers the choice between routes; it is no hard stop,
switch or signal: a train still takes a dear route when it is the only one. A new cost is paid by the next route
search: trains already on their way keep their path (re-checking routes as they run is not done yet, #935). A new
point, a new pick or a point taken off builds the graph again, and trains look for their path again as for any track
change.

A new cost alone takes microseconds and builds nothing. A point coming or going (`None` to `Some` or back) builds the
whole graph again: some 12 to 17 ms with about 8000 tracks on one machine. A point that switches often should answer
`PointSpec::new(0, ..)` when off rather than `None`.

## Refresh and bound

`refresh` reads the block's state and data, asks the callback, and puts the answer in place: a new cost in place, a new
point or pick bound before it returns. A data-only change (a `/data merge`, an addon writing the block entity) is no
block change: call `refresh` after it. `Ok` when the answer is in place; `NotRegistered` for another block;
`InvalidTarget` when the point stands on no track or where it may not bind (see above); `Unavailable` while the railway can't be read (no world,
before the overworld's first tick, from inside Create's callbacks) or the block can't be. `bound` asks no callback and
reports the graph as last built (Create builds it at the railway's next tick after a change, with or without trains,
and in `refresh`); `None` while the railway can't be read.

## The train over it

From the release after `6.0.11-0.2.12`, `train_over` gives the key of the train over a bound point
(`create::api::trains::TrainKey`), as Create's track observer knows it: from when its first wheels reach the point until
3 ticks after its last left it, and for as long as it stands there. A train that crashes over it, or is taken apart
there, is known for those 3 ticks too, though `trains()` no longer lists the latter. The railway runs on in unloaded
chunks, and a train standing there as the world is saved is known at once when it opens again. Nothing calls the addon
when a train comes: ask on the server each tick, as `TrackObserverBlockEntity.tick` asks its observer, and set the
block's state when the answer changes:

```rust
let powered = points::train_over(level, pos).is_some();
```

It is `None` with no train there, for a block that is no bound point, on a client, and while the railway can't be read
or Create is in the middle of a change, as in some of its callbacks (`bound` answers `None` then). To follow only some trains, look the key up in `create::api::trains::trains()`. Create's
observer filters by cargo; that isn't offered here.

## Save, reload and unload

As Create's edge points, a point stays on the graph, with its pick and cost, while its chunk is unloaded. The railway
saves a row for each (its place, its block's id, its cost, and whether it was bound) beside the observers, and its pick
with the other picks. Read back, a row whose block is not registered as an edge point now (the addon removed) is left
out, so it binds and charges nothing, and the next save is without it: with the addon back, the point is there again
once its block entity loads. When the block entity loads, its callback's answer corrects the saved cost and
pick. Breaking or replacing the block, or the callback answering `None`, takes the point, its pick and its cost off at
once.

## Limits compared with Create

- No targeting item for addon blocks: the addon writes the pick keys itself (curve picks included); nothing hands it
  the curve segment a player pointed at.
- Only a route cost: Create's other edge point behaviours (switches routing trains, buffers stopping them, coupling,
  signals) are not exposed.
- No travelling-train re-check of costs (#935): a new cost waits for the next route search.
