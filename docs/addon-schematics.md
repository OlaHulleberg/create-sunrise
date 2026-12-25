# Schematic item requirements (`create::api::schematics`)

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

## Limits compared with Create

Only Create's block-item requirement hook is exposed for schematic pricing. Block-entity
requirement registries (`SpecialBlockEntityItemRequirement` and
`SchematicRequirementRegistries.BLOCK_ENTITIES`), entity requirements and schematic state
filters are not exposed. Pattern schematics and connected deployers still have no schematic
printer API: [`create::api::contraptions`](addon-contraptions.md#item-use-actors-and-deployer-filters)
adds the moving-item use hook, actor list and deployer filter write a port uses to bulk-apply
an item to connected deployers on a moving structure. Repeating prints from a moving deployer,
the schematicannon or the schematic table, the table's pattern slot, the clone tool and quill
handler remain unexposed. The callback is a plain function pointer and runs on the server
thread.
