# Schematics (`create::api::schematics`)

From the release after `6.0.11-0.2.4`. Use `create::api::schematics` to declare what items an
addon block costs when printed by Create's schematicannon (`ISpecialBlockItemRequirement`,
`ItemRequirement`).

## Registration

Call `register_item_requirement` during mod registration (`Hooks::register`), on the server or
both sides:

```rust
use create::api::schematics::{ItemRequirement, RequirementQuery, register_item_requirement};

fn lectern_controller_cost(_: &RequirementQuery<'_>) -> Option<ItemRequirement> {
    Some(ItemRequirement::Items(vec![
        ("minecraft:lectern".into(), 1),
        ("example:tweaked_controller".into(), 1),
    ]))
}

register_item_requirement("example:tweaked_lectern", lectern_controller_cost)?;
```

- Return `Some(ItemRequirement::None)` for free blocks, `Some(ItemRequirement::Invalid)` for
  unprintable blocks, `Some(ItemRequirement::Items(...))` for consumed items, or
  `Some(ItemRequirement::Damage(item_id))` for one durability point on a tool.
- Empty item ids and zero counts in `Items` are ignored; an empty `Items` list and an empty
  `Damage` id cost nothing, as `ItemRequirement::None`.
- Every line of `Items` is looked for on its own: list an item once with its whole count. Of the
  same item listed twice the cannon checks one line at a time, so two lines of one coal print with a
  single coal in the chest, as in Create.
- Return `None` to leave the cell to Create's own price: the block's item, or for a block in
  `minecraft:banners` a banner with its block entity's components.
- `query.block` is the block id; `query.state` and `query.properties` are the resolved state
  and its properties when the block is loaded in the game.
- The callback is asked once for each cell of the block in a schematic, with that cell's block
  entity NBT as `query.data` when the schematic carries it (`None` when it doesn't). The schematic
  keeps the NBT of a registered block for this, and the one answer is what the material checklist
  counts, what the cannon charges and what decides whether the cell is left to another block
  (Create's `shouldIgnoreBlockState`): an upper half that costs something is placed with its lower
  half and not paid for; one that costs nothing (`ItemRequirement::None`) or answers `Invalid` is
  not left to it, so a free upper half is placed on its own, as in Create.
- Whether the NBT is written to the printed block still follows Create's `create:safe_nbt` tag
  (or a block's partial safe writer); registering a requirement does not add the block to the
  tag. An addon can't add its block to `create:safe_nbt` itself, as the mod tool refuses files
  under `data/create/`; a datapack can.
- A track material's block is asked without its curves (`Connections`): the callback prices the
  track alone. The port charges each curve on top of that, with whichever of its two tracks is
  shot last, so an earlier version's callback that priced the curves itself should stop doing so.
- Answers are asked when a schematic is loaded into a cannon (and when a creative schematic is
  placed) and kept for that load: the cannon doesn't ask again while it prints or waits for an
  item, whatever the answer was. Reload the schematic to recompute a cost that depends on changing
  world state.
- A registered block's NBT doesn't count towards how many blocks with NBT a schematic may have: it
  counts towards the file's size only (an upload holds 32 MiB unpacked and 131,072 blocks). NBT of
  one block over 128 KiB is left out, so the callback sees `None`. A block that is also in
  `create:safe_nbt` is printed with its NBT, so it still counts towards the 16,384 blocks whose NBT
  a schematic keeps.
- A price that names an item that doesn't exist leaves the cannon waiting with "Missing Item" and
  no item shown. Create warns once in the game's log, naming the block and the id.
- Re-registering the same block id replaces the previous callback. Blocks in `create:` or
  `minecraft:` and malformed ids are refused.

## Schematic items that repeat

**A deliberate step beyond Create.** On Java there is no registration for this: addons that repeat a
schematic change Create's printer, cannon and table from inside. A native addon can't, so
`register_schematic_item` does it for them. Create's own schematic is not changed by it.

From the release after `6.0.11-0.2.11`, it makes an item of the addon's a schematic beside
`create:schematic`, which may print its schematic several times over:

```rust
use create::api::schematics::{Repeat, register_schematic_item};
use mod_api::{Host, ItemStack};

/// The schematic and three more behind it along its own x axis, two blocks apart.
fn row(_: &dyn Host, _: &ItemStack) -> Repeat {
    Repeat::new([0, 0, 0], [3, 0, 0], [2, 0, 0])
}

register_schematic_item("example:row_schematic", Some("example:empty_row_schematic"), row)?;
```

- Register it on both sides. Ids in `create:` or `minecraft:` and malformed ids are refused, and a
  second call for an item replaces the first.
- The item holds what Create's schematic holds, under the same keys. Players place it with Create's
  tools, print it in creative and put it in a schematicannon.
- `empty` is its blank. Create's schematic table takes it and writes the addon's item, also over an
  `example:row_schematic` put in again. A cannon leaves it when it is done, or when the file is gone.
  With `None` the cannon leaves Create's empty schematic and the table writes only over the item.
- The item and its blank may stack: the table uses one blank, and the cannon prints one item after
  the other and adds a blank to those in its output slot. One that finds another kind or a full
  stack there drops beside the cannon.
- `repeat` answers from the stack alone: keep the addon's settings in the stack's own data. It is
  asked on the server once each time a print loads the schematic, and on the client each tick a player
  holds the item, so keep it quick and give both sides the same answer.
- `before` and `after` count the copies on the negative and positive side of each axis. `gap` is the
  free blocks between two copies. Below zero they overlap by as many blocks, and where they do the
  later copy's block stands, air too if the file holds it (Create's own files don't): copies are laid
  x first, then z, then y. Entities are printed with every copy, also those in the same place.
- The cannon's "replace with empty" mode clears everything in the box around all copies, the gaps
  between them too.
- The axes are the schematic file's, so the copies turn and mirror with the placed schematic.
- The checklist, the prices and the print are all of the copies the load was told of. A cannon
  loaded from a save asks again: the same answer goes on where the print stood, another one starts
  over, as for a file that changed.
- The outline goes round all copies, also before the schematic is placed. The blocks are drawn once,
  where the schematic itself is.

A print that can't have all its copies is refused whole; one copy, or some of them, would be a build
the player didn't ask for. The cannon stops at `schematicErrored` ("Incompatible Blocks / Check Server
Logs"), keeps the schematic so the player can take it out and set it to fewer, and logs why. The
creative print tells the player why in chat. It is refused when:

- all copies together hold more than one uploaded file may: 131,072 blocks, 16,384 of them with data,
  4,096 entities, or 4 MB of data;
- they reach further than coordinates go;
- they lie on top of each other: a `gap` that overlaps by the schematic's whole size or more;
- the callback panicked and was [dropped](addon-api.md#a-callback-that-panics).

The outline is then drawn round the schematic alone, except for too many copies, which the client
can't count.

## Limits compared with Create

Only Create's block-item requirement hook is exposed for schematic pricing. Block-entity
requirement registries (`SpecialBlockEntityItemRequirement` and
`SchematicRequirementRegistries.BLOCK_ENTITIES`), entity requirements and schematic state
filters are not exposed. A tool that lets players set the copies, a slot of its own in the table and
a schematic and quill of its own are not exposed; the item use hook, actor list and deployer filter write of
[`create::api::contraptions`](addon-contraptions.md#item-use-actors-and-deployer-filters) let a port
bulk-apply an item to connected deployers on a moving structure. The callbacks are plain function
pointers and run on the server thread; `repeat` also runs on the client's.
