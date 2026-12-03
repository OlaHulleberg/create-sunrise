# API gaps

What the port still needs from Sunrise's mod API: when this list is empty, the port runs fully on the mod API with no
mixins and can be published to the mod registry. Keep it current: add an item when something is left out for want of
API, and remove it once the API has it and the port uses it.

## Levels

- **A portal exit lookup, and a write to another level, in a level's tick**: `find_or_create_portal_exit` answers
  `InTransaction` inside a level tick, and a level other than the ticking one is written only while it ticks (a write
  from the server tick's end answers `Unavailable`). `AllPortalTracks.fromPortal` finds the exit and lays the far track in
  one call. The port finds the exit at the server tick's end and lets the far level's own tick lay its end (the exit's chunk is
  forced meanwhile, as vanilla's portal ticket keeps it ticking), so a link takes a few ticks more than Create's.
- **A moment before a level's data is saved**: `level_save` fires after the level was saved, and `chunk_data_save`
  covers chunks but nothing covers level attachments. Create's railway is `SavedData` encoded at save
  (`RailwaySavedData.java:103`, `GlobalRailwayManager.java:110-113` `markTracksDirty`). The port writes the railway at
  the end of a tick that changed what a player sees, and every 100 ticks while trains only move, so a crash loses at
  most that much motion. Not filed.

## Entities and movement

- **An entity type's custom-data permission** (`EntityType.onlyOpCanSetNbt`): schematics apply vanilla's built-in
  policy to each entity and passenger. Unprivileged printing and capture omit modded entity data until the SDK
  exposes its type's permission. Game-master actions may use registered modded types. sunrise-org/sunrise#6234

- **A raw position write for the local player** (`Entity.setPos` on the client): no raw lift past the top of an upward
  belt slope. Create uses: calls vanilla `Entity.setPos` ([`BeltMovementHandler.java:196`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/belt/transport/BeltMovementHandler.java#L196)). sunrise-org/sunrise#5072
- **`entity_inside` for the local player's own block sweep**: the local belt carry can't see a predicted swept entry.
  Create uses: overrides vanilla `Block.entityInside` ([`BeltBlock.java:184`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/belt/BeltBlock.java#L184)). sunrise-org/sunrise#5076
- **Moving a server player by a SELF move without a relative teleport**: the server's copy of a belt rider isn't moved
  in Create's order. Create uses: calls vanilla `Entity.move(MoverType.SELF, …)` ([`BeltMovementHandler.java:176`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/belt/transport/BeltMovementHandler.java#L176)). sunrise-org/sunrise#5073
- **Editing a body's motion at each downward block contact before restitution** (`restituteMovementAfterCollisions`):
  seats bounce by vanilla's formula, and ejectors launch at the end of the tick, not on contact. Create uses: overrides
  vanilla `Block.updateEntityAfterFallOn` ([`SeatBlock.java:89`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/actors/seat/SeatBlock.java#L89), [`EjectorBlock.java:101`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/depot/EjectorBlock.java#L101)), with Create mixin `EntityMixin` on `Entity.move` at
  `getOnPosLegacy` ([`EntityMixin.java:33`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/mixin/EntityMixin.java#L33)). sunrise-org/sunrise#5076
- **A velocity edit after the lava move and before lava drag** (the lava branch of `LivingEntity.travel`): netherite diving boots
  don't speed walking or jumping in lava. Create uses: Create mixin `LavaSwimmingMixin` on `LivingEntity.travel`, after
  its first `move` in the `isInLava` slice ([`LavaSwimmingMixin.java:26`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/mixin/LavaSwimmingMixin.java#L26)). sunrise-org/sunrise#5074
- **Placing each passenger at its own point on its vehicle** (`positionRider`): riders can't sit on a moving
  structure's seats. Create uses: overrides vanilla `Entity.positionRider` ([`AbstractContraptionEntity.java:208`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/AbstractContraptionEntity.java#L208)). sunrise-org/sunrise#5276
- **Physics and damage for a mod-declared body**: a thrown package is an item, not Create's package
  entity. Create uses: extends vanilla `LivingEntity` ([`PackageEntity.java:58`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/box/PackageEntity.java#L58)). sunrise-org/sunrise#1340
- **A general entity position update that isn't a teleport, and the shared projectile impact path**: potato cannon
  shots fly by `EntityRef::teleport_to`. `EntityRef::set_pos` and `EntityRef::move_by` move a general entity but leave
  it in the entity section it was in, so once it has left that section `LevelRef::visit_entities_in` around it no
  longer finds it (`LevelRef::visit_all_entities` still lists it), and other shots can't hit it; with `teleport_to` it
  stays findable (Dev `814d486`). The shots' hits aren't vanilla's `hitTargetOrDeflectSelf`: nothing deflects them,
  other mods' projectile-impact listeners don't hear them, and a block's own `onProjectileHit` (a target block's
  signal, a bell's ring) doesn't run. Create uses: extends vanilla `AbstractHurtingProjectile` and runs its `tick` ([`PotatoProjectileEntity.java:153`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/equipment/potatoCannon/PotatoProjectileEntity.java#L153)). sunrise-org/sunrise#5072, sunrise-org/sunrise#5083.
  Not filed.
- **A general entity's render distance** (`Entity.shouldRenderAtSqrDistance`): `declare_general_entity` takes no
  render distance, so clients draw a shot only within vanilla's plain-entity cutoff (box size times 64 times the view scale, about
  20 blocks for the 0.25 shot) and it disappears from a watcher further away. Create uses: extends vanilla
  `AbstractHurtingProjectile`, whose override draws it four times further, so the 4-chunk tracking range ends it first
  ([`PotatoProjectileEntity.java:47`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/equipment/potatoCannon/PotatoProjectileEntity.java#L47)). Not filed.
- **Fire immunity of entities that aren't living** (`Entity.fireImmune` on boats and projectiles): an open lava pipe
  can't ignite boats or projectiles as Create does. Create uses: calls vanilla `Entity.fireImmune` and
  `Entity.igniteForSeconds` ([`LavaEffectHandler.java:19`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/impl/effect/LavaEffectHandler.java#L19)). sunrise-org/sunrise#5082
- **A stack past its item's stack limit written back to an item entity** (`ItemEntity.setItem` takes any count; a mod's
  stack write past the limit is refused, `StackWriteError::CountExceeded`): an item summoned holding more than one
  stack keeps one stack once a machine took from it, and the rest lies beside it as further items, where Create keeps
  it as the one entity. Create uses: calls vanilla `ItemEntity.setItem`
  ([`BasinBlock.java:149`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/processing/basin/BasinBlock.java#L149), `updateEntityAfterFallOn`). Not filed.
- **A player's portal cooldown** (`entity_set_portal_cooldown` is refused by name for a player): a player a train
  takes into the other level across a portal track is not given the cooldown, so one who arrives standing in a portal
  block can be sent through it. Create uses: calls vanilla `Entity.setPortalCooldown` on the `ServerPlayer` in
  `Carriage.DimensionalCarriageEntity.dismountPlayer` ([`Carriage.java:802`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/trains/entity/Carriage.java#L802)). Not filed.

## Contraptions

- **A turning collider pushing the bodies it moves into**: bearings, windmills and other turning structures pass
  through entities in their way. Create uses: Create's own `ContraptionCollider.collideEntities` ([`ContraptionCollider.java:283`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/ContraptionCollider.java#L283)), run from
  NeoForge `LevelTickEvent.Post` ([`CommonEvents.java:133`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/events/CommonEvents.java#L133)). sunrise-org/sunrise#4185
- **Contact effects of collider boxes** (friction, bounce, climbing): no slime bounce, ice slide or ladder climb on a
  moving structure. Create uses: Create's own code in `collideEntities` ([`ContraptionCollider.java:207`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/ContraptionCollider.java#L207), [`ContraptionCollider.java:223`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/ContraptionCollider.java#L223)). sunrise-org/sunrise#1909
- **Attachment codecs with Host access, run when the holder is saved**: a cart's contraption isn't encoded when its
  holder is saved, as Create does. Create uses: overrides vanilla `Entity.addAdditionalSaveData` ([`AbstractContraptionEntity.java:612`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/AbstractContraptionEntity.java#L612)).
  sunrise-org/sunrise#5085
- **`Block.UPDATE_IMMEDIATE` on a block write** (`BlockUpdateFlags` has no `8`): a structure's blocks leave the world
  with every other flag of Create's write but this one. Create uses: vanilla `Level.setBlock` with
  `UPDATE_MOVE_BY_PISTON | UPDATE_SUPPRESS_DROPS | UPDATE_KNOWN_SHAPE | UPDATE_CLIENTS | UPDATE_IMMEDIATE` in
  `removeBlocksFromWorld` ([`Contraption.java:1053`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/Contraption.java#L1053)). Not filed.
- **A block's indirect neighbour shape update** (`BlockState.updateIndirectNeighbourShapes`): after a structure's blocks
  leave the world their neighbours only hear of it (`update_neighbors`), with no indirect shape update. Create uses:
  calls vanilla `BlockState.updateIndirectNeighbourShapes` after `markAndNotifyBlock` in `removeBlocksFromWorld`
  ([`Contraption.java:1098`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/Contraption.java#L1098), [`Contraption.java:1100`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/Contraption.java#L1100)). Not filed.

## Rendering

- **A block's face-skip rule that reads a block entity or `blocksMotion`** (Dev 2's data rules, `skip_rendering` and
  `hides_neighbor_face`, are static per block state): copycats aren't culled by their material, and the metal ladder
  keeps its sides drawn beside blocks that don't block motion. Create uses: `hidesNeighborFace` reading the copycat's
  material through its block entity ([`CopycatPanelBlock.java:176`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/decoration/copycat/CopycatPanelBlock.java#L176), `CopycatStepBlock`) and `skipRendering` testing `BlockState.blocksMotion`
  ([`MetalLadderBlock.java:54`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/decoration/MetalLadderBlock.java#L54); the rules' facts have no such flag). The connected glass, panes, encased cogwheels and metal scaffolding are declared with the rules (sunrise-org/sunrise#5080)
- **Connected-texture rules that read a neighbour's state per face, a neighbour's appearance (`getAppearance`), a rule
  that block-entity data turns off, and position-seeded random sheets**: casings join only their own block, a brass
  tunnel without distribution still connects, and the weathered iron window keeps its plain texture, as no rule
  picks its sheet per position.
  Create uses: Create's own `ConnectedTextureBehaviour`, calling `BlockState.getAppearance` ([`ConnectedTextureBehaviour.java:79`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/block/connected/ConnectedTextureBehaviour.java#L79)).
  sunrise-org/sunrise#5081, sunrise-org/sunrise#1106
- **A model's baked quads, shaded like a block's own, in section geometry**: `add_section_geometry` takes raw quads (corners,
  UVs, one colour, one light) with a block atlas sprite and runs on the meshing workers with no `Host`; there is no way
  there to ask for a model's quads by id, nor for a block's directional face shading. So a table cloth's corners
  can't be culled by their neighbours as the chunk is built: the server works out the culled sides when a cloth is
  placed or a neighbour changes (`Cull` in the cloth's block entity data, its update tag) and the block entity draws the
  corners (`create:part_table_cloth_<kind>`, `decor/cloth.rs`). Drawing them from the section would mean baking Create's
  corner models by hand from their elements and repeating vanilla's face shading. Create uses: `TableClothModel`
  adding the corner partials' quads, with their UVs moved onto the cloth's own sprite, to each side's quads of the baked model, culled by
  `Block.shouldRenderFace` in `gatherModelData` ([`TableClothModel.java:92`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/tableCloth/TableClothModel.java#L92), [`TableClothModel.java:104`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/tableCloth/TableClothModel.java#L104)). Not filed.
- **A crack drawn on a block the port draws**: `set_client_break_progress` has no radius cap, so a belt's whole
  chain, the large wheel a mined frame cell holds and the tracks a curve joins are given the crack of the part
  mined (`LevelRendererMixin`), and a track's is seen. A belt's or the wheel's is not: the game draws a crack
  from the models of a block whose render shape is `Model`, or for its own block entities, and on Dev `ba1f24e`
  a block entity's draw has no way to ask for it (`BlockEntityDrawContext::crumbling` comes with
  sunrise-org/sunrise#5079, merged after that build).
  Create uses: Create mixin `LevelRendererMixin` on `LevelRenderer.destroyBlockProgress`, reading NeoForge
  `IClientBlockExtensions` ([`LevelRendererMixin.java:37`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/mixin/client/LevelRendererMixin.java#L37)). sunrise-org/sunrise#5079
- **Editing a humanoid's final pose after vanilla's animation** (`HumanoidModel.setupAnim`): a skyhook rider can't hold
  its riding pose. Create uses: Create mixin `HumanoidModelMixin` at the return of `HumanoidModel.setupAnim`
  ([`HumanoidModelMixin.java:23`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/mixin/client/HumanoidModelMixin.java#L23)). sunrise-org/sunrise#5078
- **A `BlockEntityDataView` built from a `Compound`**: a carried block entity's data can't be lent to a draw as a view.
  Create uses: builds a block entity with vanilla `EntityBlock.newBlockEntity` and fills it with
  `BlockEntity.handleUpdateTag` ([`ClientContraption.java:151`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/render/ClientContraption.java#L151)). Not filed.
- **A client re-asking a block's light emission once the data it reads arrives**: a copycat shows a new material's
  light only after its chunk is sent again. Create uses: NeoForge `AuxiliaryLightManager.setLightAt` ([`CopycatBlockEntity.java:124`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/decoration/copycat/CopycatBlockEntity.java#L124)). Not
  filed.
- **A fluid look's sprite stitched without a block model**: a tank-only fluid (`declare_fluid`) with a look
  (`data/create/sunrise/fluid/tea.json`, `"sprite": "create:fluid/tea_still"`) gets a key, but `fluid_box` draws
  `minecraft:missingno` unless some block model names that sprite. Tried in game on Dev `814d486`: an atlas source line
  for `create:fluid/tea_still` and `potion_still` in the mod's `assets/minecraft/atlases/blocks.json` (the file held
  both lines while the game ran, regenerated by `create-data` through `BLOCK_ATLAS_SPRITES`) changed nothing, and the
  tanks still drew missingno; two models naming the sprites fixed it at once. The port stitches them through two
  never-drawn part models, `part_fluid_tea` and `part_fluid_potion`. Create uses: its jar's atlas lists
  `create:fluid/tea_still`, `potion_still` and the flowing sprites (`assets/minecraft/atlases/blocks.json`), and
  `AllFluids.TEA` ([`AllFluids.java:66`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/AllFluids.java#L66)) and `PotionFluid`
  ([`PotionFluid.java:27`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/fluids/potion/PotionFluid.java#L27)) are `VirtualFluid`s drawn from those
  sprites. Not filed.

## Blocks and world

- **A rail block's velocity edit inside the minecart rail step, with the cart's speed cap**: a controller rail sets the
  cart's speed outside the rail step. Create uses: overrides `onMinecartPass`, reading
  `AbstractMinecart.getMaxSpeedWithRail` ([`ControllerRailBlock.java:144`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/redstone/rail/ControllerRailBlock.java#L144)). sunrise-org/sunrise#5075
- **Map decorations and a map's saved data** (nothing in the SDK reads or writes a filled map's saved data, adds a
  decoration to it, or runs when a map re-checks its banners): a station clicked with a filled map adds or removes
  no marker, and no station is drawn on any map. Create toggles a marker and answers `SUCCESS`; the port answers
  `Fail` because it has no map markers. Create uses: Create mixin `MapItemSavedDataMixin` on `MapItemSavedData` (`create:stations` saved
  with the map, `addStationMarker`, `toggleStation`, `checkBanners`) and its `MapDecoration` type
  ([`StationBlock.java:112`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/trains/station/StationBlock.java#L112),
  [`MapItemSavedDataMixin.java:33`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/mixin/MapItemSavedDataMixin.java#L33),
  [`StationMarker.java:96`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/trains/station/StationMarker.java#L96)). Not filed.
- **Throwing a stack from a block entity's removal** (`BlockRemovalEffects` can only spawn a still stack): a broken
  deployer's stacks drop from where its fake player stands but are not thrown about, with the default pickup delay.
  Create uses: calls vanilla `Player.drop(stack, true, false)` on its fake player ([`DeployerBlockEntity.java:466`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/deployer/DeployerBlockEntity.java#L466)). Not filed.
- **Popping a stack from a block entity's removal** (`BlockRemovalEffects` scatters as `Containers.dropItemStack`
  does, over a wider box, or places a still stack): a broken basin's items waiting at its spout appear at the
  block's middle, where Create scatters them a quarter block each way. Create uses: calls vanilla
  `Block.popResource` ([`BasinBlockEntity.java:228`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/processing/basin/BasinBlockEntity.java#L228)). Not filed.

- **A tank-only fluid's flowing form** (`declare_fluid` gives no flowing id, and `declare_world_fluid` always adds a
  liquid block): Create's `c:tea` fluid tag requires `create:flowing_tea`, so it can't bind. Create uses: Registrate
  `virtualFluid`, a source and a flowing `VirtualFluid` with no block or bucket
  ([`AllFluids.java:66`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/AllFluids.java#L66)). Not filed.
- **The level of a block entity's update tag** (`BlockEntityUpdateTagEvent` has the position and the entity, no level or
  dimension, and `ModBlockEntity` cannot name its level without a host): the `/tick freeze` flag a turning block's
  update tag carries is the freeze of any level, not of the block's own, so a frozen level draws the parts of a
  running one at rest while another level is frozen. Create uses: `KineticBlockEntity.getSpeed` reading the block's own
  `level.tickRateManager().isFrozen()`. sunrise#7478.

- **Mod-owned stores joining a host transaction** (`SnapshotJournal` / `RootCommitJournal`,
  `updateSnapshots(tx)` and a root-commit callback): [`BeltItems`](create/src/glue/logistics/handlers.rs#L327)
  `insert_at` and `extract_at` ignore `TransactionContext` and write directly to the engine's belt inventory.
  `TunnelItems` has the same gap when it delegates to the belt below (some inserts and all extracts).
  An aborted or simulated host transaction cannot roll back those writes. Missing: a callback when the outermost
  transaction commits or a nested one aborts (`TransactionContext` only has `depth()`; `transaction_lifecycle` is a
  pull-only observation), so staged
  inserts and extracts in journaled slots cannot be applied to the engine's belt after the commit, and the engine's
  other belt readers (funnels, arms, processing) would not see them meanwhile. Create uses: `ItemHandlerBeltSegment`
  `insertItem` / `extractItem` ([`ItemHandlerBeltSegment.java:34`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/belt/transport/ItemHandlerBeltSegment.java#L34)),
  with `BrassTunnelItemHandler` passing to the belt below. Create #562 / sunrise-org/sunrise#985

## Client

- **Setting the clipboard when a server reply to the player's own command arrives**: `/create debuginfo` can't copy
  its report. Create uses: a Catnip clientbound payload whose handler calls vanilla `KeyboardHandler.setClipboard`
  ([`ServerDebugInfoPacket.java:41`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/infrastructure/debugInfo/ServerDebugInfoPacket.java#L41)). sunrise-org/sunrise#5088

## Testing

- **Constructing a `TagKey` outside the game**: tests can't fake tags. Create uses: vanilla `TagKey.create`
  ([`AllTags.java:44`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/AllTags.java#L44)); its tests are in-game GameTests on vanilla `GameTestHelper` ([`CreateGameTestHelper.java:64`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/infrastructure/gametest/CreateGameTestHelper.java#L64)). Not filed.

More general mod-API gaps from a parity audit are tracked in sunrise-org/sunrise#3938.
