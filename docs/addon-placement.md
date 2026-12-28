# Placement helpers (`create::api::placement`)

Create's shafts, cogs, girders and sails show a ghost of the held block and an arrow toward it, and a click puts the
block there. These are Catnip's placement helpers (`IPlacementHelper`), which an addon registers for its own blocks.
They are in the release after `6.0.11-0.2.12`.

## Registering

```rust
use create::api::placement::{PlacementHelper, PlacementOffset, register_placement_helper};

// Inside Hooks::register. A rod on a rod goes on top of it, the same way round.
register_placement_helper(
    "mymod:rod",
    PlacementHelper::new(
        |host, stack| stack.item().id(host) == Some("mymod:rod"),
        |host, state| state.block().id(host) == Some("mymod:rod"),
        |_host, look| {
            let [x, y, z] = look.pos;
            Some(PlacementOffset::new([x, y + 1, z]).with_state(look.state))
        },
    ),
)?;
```

| Here | Java |
|---|---|
| the first callback | `getItemPredicate` |
| the second | `getStatePredicate` |
| the third, `None` for no place | `getOffset`, `PlacementOffset.fail()` |
| `PlacementOffset::new(pos)` | `PlacementOffset.success(pos)`, the held block's default state |
| `with_state(state)` | `withTransform` |
| `use_helper(host, id, click)` | `PlacementHelpers.get(id).getOffset(..).placeInWorld(..)` |
| `assist_range(host, player)` | the range of `PoleHelper` |

- **Where:** from `Hooks::register`, on the server or on both sides. Clients never ask.
- **The id** is a name of the addon's own, not a block. Registering it again replaces the helper.
- **The offset callback is asked each tick** while a player looks at such a block with such an item. It should only
  read, and answer places that can be replaced (`BlockState.canBeReplaced`): as in Java, the ghost shows wherever it
  says.
- **Order:** the main hand, then the off hand; for each, Create's own helpers, then addons' as they registered.

## Placing

Registering only shows the ghost, as in Java. The block's own click places it:

```rust
// Attached in Hooks::register: `let rod = r.block_key("mymod:rod"); r.block_part(rod, Rod);`
#[mod_api::sunrise_part]
impl BlockPart for Rod {
    fn use_item_on(&self, host: HostSide<'_>, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Server(host) => create::api::placement::use_helper(host, "mymod:rod", event.click),
            HostSide::Client(_) => None, // Create answers here while the ghost shows.
        }
    }
}
```

`use_helper` answers `None`, and the click goes on, when no helper has that id, the hand is empty, the player sneaks or
may not build, the helper doesn't take the item or the block, or it finds no place that is free and inside the world
border. Otherwise the block is placed as by the player: water there is kept by a state with `waterlogged`, its sound
plays, and one item is used up outside creative. When another mod refuses it the answer is `Fail`, and nothing is used
up for it. As in Java the game then goes on to the item's own use, which may put the block on the face clicked; answer
`Success` in its place to keep the click. A deployer's click places too, but as in Java a deployer never uses a block's
item on that same block.

A helper that follows a line, as Create's shafts do (`PoleHelper`), counts the blocks from the one looked at and stops
at `assist_range(host, look.player)`: the server's `placementAssistRange`, and 4 more with an extendo grip in a hand.

## Limits

- While the ghost shows over a free place, the client leaves the click to the server. A block that doesn't hand it to
  `use_helper` is still placed as usual, but the player who clicked doesn't hear its sound.
- The ghost is the state that will be placed. A ghost or a hint of the addon's own (`displayGhost`, `renderAt`) isn't
  offered.
- The placed block's `set_placed_by` gets neither the player nor the stack (in Java it gets both), and a helper used
  just outside spawn protection can place inside it, as Create's own do.
- A callback that panics drops the helper until the game restarts, and clicks go on as without it
  ([A callback that panics](addon-api.md#a-callback-that-panics)).
