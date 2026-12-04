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

## Entities and movement

- **An entity type's custom-data permission** (`EntityType.onlyOpCanSetNbt`): schematics apply vanilla's built-in
  policy to each entity and passenger. Unprivileged printing omits modded entity data until the SDK
  exposes its type's permission. Game-master actions may use registered modded types. sunrise-org/sunrise#6234

- **`entity_inside` for the local player's own block sweep**: the local belt carry finds the player's belt from its
  feet cell, an exact support clip or, on a slope, its box's footprint; a flat belt only under the box's edge, or one
  entered during the tick's move, doesn't carry the local player.
  Create uses: overrides vanilla `Block.entityInside` ([`BeltBlock.java:184`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/belt/BeltBlock.java#L184)). sunrise-org/sunrise#5076
- **Editing a body's motion at each downward block contact before restitution** (`restituteMovementAfterCollisions`):
  seats bounce by vanilla's formula, and ejectors launch at the end of the tick, not on contact. Create uses: overrides
  vanilla `Block.updateEntityAfterFallOn` ([`SeatBlock.java:89`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/actors/seat/SeatBlock.java#L89), [`EjectorBlock.java:101`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/depot/EjectorBlock.java#L101)), with Create mixin `EntityMixin` on `Entity.move` at
  `getOnPosLegacy` ([`EntityMixin.java:33`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/mixin/EntityMixin.java#L33)). sunrise-org/sunrise#5076
- **Each passenger at its own point on its vehicle** (`positionRider`): a `rider_position` part must return the
  passenger's absolute position, so it cannot leave the subtraction of the passenger's own vehicle attachment point
  (`Entity.getVehicleAttachmentPoint`) to vanilla. The API gives a vehicle's passenger point at registration
  (`passenger_attachment`, which the seat uses), but nothing reads the point on the rider, so a part for a vehicle with
  more than one seat cannot place each rider as Create does. The port's train seats use a stand-in, whose vanilla
  placement subtracts it; a moving structure's seats have no rideable entity (`Contraption.seats`). Create uses: overrides
  vanilla `Entity.positionRider` ([`SeatEntity.java:60`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/actors/seat/SeatEntity.java#L60), [`AbstractContraptionEntity.java:208`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/AbstractContraptionEntity.java#L208)). Related: sunrise-org/sunrise#5276. Not filed.
- **`entity_size` for a general entity row** (a Sunrise bug against its documented hook): `Hooks::entity_size`
  (version 3) says every entity asks, of every kind, on both sides, the first time from its constructor and on the
  server before and after its tick. On Dev `814d486` a listener hears mobs from world load, but never a
  `create:package` row: no call carried the id of a package loaded from disk, placed, dropped or thrown, on the server
  or the client thread, and none came with the package's kind or an unresolved one (checked in game with a DEBUG log
  keyed on the ids `spawn` returned). So the level holds every package at the type's declared 1×1 box, whatever its
  style. `move_by` collides that box: a 10-wide package placed against the upper block of a two-high wall overlaps the
  wall by 3/16, lands on the lower block's top and hangs there a block up, where Create's falls to the floor (with
  the blocks under that overlap removed, it falls). The passenger point is the type's too, a block and 2/16 up whatever the style. The port's own checks
  (in-wall, standing on and pushing packages, the blocks it is in, placing) use the style's box.
  Create uses: overrides vanilla `Entity.getDefaultDimensions` ([`PackageEntity.java:200`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/box/PackageEntity.java#L200)). Not filed.
- **A general entity's pick result** (`Entity.getPickedResult`): `pickable` gives no middle-click item and
  `entity_pick_result` only reads, so picking a package doesn't give its box. Create uses: overrides NeoForge's
  `IEntityExtension.getPickedResult` ([`PackageEntity.java:112`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/box/PackageEntity.java#L112)). Not filed.
- **A spawn egg's own entity data and name, applied to its mob** (`EntityType.spawn(level, stack, ...)`'s
  `updateCustomEntityTag` and custom name): an egg opened or broken out of a package hatches through
  `LevelRef::spawn_mob` with `SpawnReason::SpawnItemUse`, its kind read from the item's default `minecraft:entity_data`
  (`ItemsHost::item_default_component`). An egg whose stack carries its own `minecraft:entity_data` or
  `minecraft:custom_name` comes out as the egg instead, since nothing applies those to a spawned mob.
  Create uses: `EntityType.spawn` with the egg stack ([`PackageEntity.java:377`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/box/PackageEntity.java#L377),
  [`PackageItem.java:302`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/box/PackageItem.java#L302)). Not filed.
- **Block contacts for a general entity's move**: a package moved by `EntityRef::move_by` doesn't reach the blocks'
  `step_on`, `fall_on` or `entity_inside` (Dev `814d486`, checked in game: Create's own depot and seat hooks hear a pig
  but not a package). The package calls Create's belts, depots, chutes, funnels and seats from its own tick, but other
  blocks don't act on it: a fire block doesn't set it burning, a magma block doesn't hurt it, a cobweb doesn't slow
  it (a pig stays stuck in the same webs). It also stands on top of a lava source instead of sinking into it. Create
  uses: extends vanilla `LivingEntity` and moves by its `travel` ([`PackageEntity.java:58`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/box/PackageEntity.java#L58)). Not filed.
- **What another entity's `isPushable` says** (`Entity.isPushable`): a package pushes and is pushed by living
  entities and other packages only, not by boats or minecarts. Create uses: vanilla `LivingEntity.pushEntities`
  ([`PackageEntity.java:236`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/box/PackageEntity.java#L236)). Not filed.
- **A general entity position update that isn't a teleport, and the shared projectile impact path**: potato cannon
  shots fly by `EntityRef::teleport_to`. `EntityRef::set_pos` and `EntityRef::move_by` move a general entity but leave
  it in the entity section it was in, so once it has left that section `LevelRef::visit_entities_in` around it no
  longer finds it (`LevelRef::visit_all_entities` still lists it), and other shots can't hit it; with `teleport_to` it
  stays findable (Dev `814d486`). A package moves by `move_by` and `set_pos`, so at the end of a tick that leaves
  it in another section it is set back where the tick found it and teleported to where it is (a teleport to the same
  spot doesn't file it). The shots' hits aren't
  vanilla's `hitTargetOrDeflectSelf`: nothing deflects them, other mods' projectile-impact listeners don't hear them, and a block's own `onProjectileHit` (a target block's
  signal, a bell's ring) doesn't run. Create uses: extends vanilla `AbstractHurtingProjectile` and runs its `tick` ([`PotatoProjectileEntity.java:153`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/equipment/potatoCannon/PotatoProjectileEntity.java#L153)). sunrise-org/sunrise#5072, sunrise-org/sunrise#5083.
  Not filed.
- **A general entity's render distance** (`Entity.shouldRenderAtSqrDistance`): `declare_general_entity` takes no
  render distance, so clients draw a shot only within vanilla's plain-entity cutoff (box size times 64 times the view scale, about
  20 blocks for the 0.25 shot) and it disappears from a watcher further away. Create uses: extends vanilla
  `AbstractHurtingProjectile`, whose override draws it four times further, so the 4-chunk tracking range ends it first
  ([`PotatoProjectileEntity.java:47`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/equipment/potatoCannon/PotatoProjectileEntity.java#L47)). Not filed.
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

- **Contact effects of collider boxes** (friction, bounce, climbing): no slime bounce, ice slide or ladder climb on a
  moving structure. Create uses: Create's own code in `collideEntities` ([`ContraptionCollider.java:207`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/ContraptionCollider.java#L207), [`ContraptionCollider.java:223`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/ContraptionCollider.java#L223)). sunrise-org/sunrise#1909
- **`Block.UPDATE_IMMEDIATE` on a block write** (`BlockUpdateFlags` has no `8`): a structure's blocks leave the world
  with every other flag of Create's write but this one. Create uses: vanilla `Level.setBlock` with
  `UPDATE_MOVE_BY_PISTON | UPDATE_SUPPRESS_DROPS | UPDATE_KNOWN_SHAPE | UPDATE_CLIENTS | UPDATE_IMMEDIATE` in
  `removeBlocksFromWorld` ([`Contraption.java:1053`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/Contraption.java#L1053)). Not filed.
- **A neighbour shape update for a cell already written** (`markAndNotifyBlock`'s `updateNeighbourShapes`, which asks each
  neighbour's `updateShape` from the one side that changed and then `updateOrDestroy`s it, and
  `BlockState.updateIndirectNeighbourShapes`): after a structure's blocks leave the world their neighbours only hear of
  it (`update_neighbors`), so a fence, wall or pane beside a block that left keeps its arm. The only fit the API has,
  `update_from_neighbour_shapes`, asks all six sides and queues the ticks they ask for: tried, an observer beside a
  cleared cell facing away from it pulsed on every assembly. Create uses: vanilla `markAndNotifyBlock` with
  `UPDATE_MOVE_BY_PISTON | UPDATE_ALL` (no `UPDATE_KNOWN_SHAPE`), then `BlockState.updateIndirectNeighbourShapes`, in
  `removeBlocksFromWorld` ([`Contraption.java:1098`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/Contraption.java#L1098), [`Contraption.java:1100`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/Contraption.java#L1100)). Not filed.

## Rendering

- **An entity renderer's shadow** (`EntityRenderer.shadowRadius`): `EntityRenderer::submit` draws the entity but
  sets no shadow, so a package casts none. Create uses: sets vanilla's `shadowRadius` to 0.5
  ([`PackageRenderer.java:27`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/box/PackageRenderer.java#L27)). Not filed.
- **A block's face-skip rule that reads a block entity or `blocksMotion`** (Dev 2's data rules, `skip_rendering` and
  `hides_neighbor_face`, are static per block state, and their facts are `is_air`, `can_occlude`, `is_solid_render` and
  `liquid`): copycats aren't culled by their material, and the metal ladder keeps its sides drawn beside a block that
  isn't air and doesn't block motion (a torch, a flower); beside air they are skipped. Create uses:
  `hidesNeighborFace` reading the copycat's material through its block entity ([`CopycatPanelBlock.java:176`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/decoration/copycat/CopycatPanelBlock.java#L176), `CopycatStepBlock`) and `skipRendering` testing `BlockState.blocksMotion`
  ([`MetalLadderBlock.java:54`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/decoration/MetalLadderBlock.java#L54); the rules' facts have no such flag). The connected glass, panes, encased cogwheels, metal ladders and metal scaffolding are declared with the rules (sunrise-org/sunrise#5080)
- **A connected-texture table tile that keeps the face's own sprite, and a join that tests a neighbour's property
  against a fixed value** (a table's `tiles` are sheet indices only: `-1`, `null` and a name are refused by the rule
  loader as not a `u16`; a `connect` entry's `same` compares a neighbour's property with the block's own, so none
  asks for a value): a straight brass tunnel's top keeps its plain sprite, as a straight tunnel with distribution
  (one connected to its row) would take the sheet where a lone one keeps its plain top, and a rule can't tell them
  apart by position (the T and cross tunnels, whose open sides' flaps give them distribution, join their row); casings join only
  their own block, as `CasingConnectivity` joins an encased neighbour only on the faces its state makes valid (a
  plain casing testing its neighbour's `axis`). Create uses: Create's own `ConnectedTextureBehaviour`, calling
  `BlockState.getAppearance`
  ([`ConnectedTextureBehaviour.java:79`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/block/connected/ConnectedTextureBehaviour.java#L79)),
  `BrassTunnelCTBehaviour.getDataType`.
  sunrise-org/sunrise#1106
- **An appearance presented only to the face being drawn** (`Appearance::faces` names the sides of the block that
  face the drawn block, not which of its faces is drawn, nor what the drawn block is): a copycat presents no material
  to its neighbours' connected textures. Create's panel presents its material only to a face flush with its back
  (`facing.getOpposite()`), and to another panel by their facings and offset; a step only to another step. Any side
  a mask can name also joins the drawn block's other faces there, such as the front of a wall the panel sits 13 px
  behind. Create uses: `CopycatBlock.getAppearance` asking `isIgnoredConnectivitySide`
  ([`CopycatPanelBlock.java:92`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/decoration/copycat/CopycatPanelBlock.java#L92),
  [`CopycatStepBlock.java:68`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/decoration/copycat/CopycatStepBlock.java#L68)),
  read with the drawn face by `ConnectedTextureBehaviour.getCTBlockState`. Not filed.
- **Whether a block's face is culled (`Block.shouldRenderFace`: a neighbour's face occlusion shape, `skipRendering`
  and `hidesNeighborFace`)**: a table cloth's corners can't be culled by their neighbours as Create culls them. Each
  corner is drawn unless its side or the next one clockwise is culled, so it needs that answer for two faces. At Dev
  `814d486` no read gives it: section geometry's `BlockAndTintGetter` gives only states, fluids, light, shade and
  tints; `BlockStates` has no face occlusion shape; `ClientHost::set_block_extra_models` culls a quad only by its own
  cull side. So the server estimates the culled sides when a cloth is placed or a neighbour changes (beside another
  cloth or a carpet, or a full sturdy face by `block_face_sturdy`), keeps them as `Cull` in the cloth's block entity
  data and update tag, and the block entity draws the corners (`create:part_table_cloth_<kind>`, `decor/cloth.rs`).
  Create uses: `TableClothModel` adding the corner partials' quads, with their UVs moved onto the cloth's own sprite,
  to each side's quads of the baked model, culled by `Block.shouldRenderFace` in `gatherModelData` against the
  cloth's one-pixel occlusion shape (`AllShapes.TABLE_CLOTH_OCCLUSION`)
  ([`TableClothModel.java:92`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/tableCloth/TableClothModel.java#L92), [`TableClothModel.java:104`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/tableCloth/TableClothModel.java#L104)). Not filed.
- **Editing a humanoid's final pose after vanilla's animation** (`HumanoidModel.setupAnim`): a skyhook rider can't hold
  its riding pose. Create uses: Create mixin `HumanoidModelMixin` at the return of `HumanoidModel.setupAnim`
  ([`HumanoidModelMixin.java:23`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/mixin/client/HumanoidModelMixin.java#L23)). sunrise-org/sunrise#5078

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
- **A tank-only fluid's flowing form** (`declare_fluid` gives no flowing id, and `declare_world_fluid` always adds a
  liquid block): the ids `create:flowing_tea` and `create:flowing_potion` don't exist, so content naming them finds
  nothing. Create uses: Registrate `virtualFluid`, a source and a flowing `VirtualFluid` with no block or bucket
  ([`AllFluids.java:66`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/AllFluids.java#L66)).
  The port's `c:tea` tag uses `replace: true` and names `create:flowing_tea` optional so the source binds; the
  replace goes when the flowing id can be declared. Not filed.
- **The level of a block entity's update tag** (`BlockEntityUpdateTagEvent` has the position and the entity, no level or
  dimension, and `ModBlockEntity` cannot name its level without a host): the `/tick freeze` flag a turning block's
  update tag carries is the freeze of any level, not of the block's own, so a frozen level draws the parts of a
  running one at rest while another level is frozen. Create uses: `KineticBlockEntity.getSpeed` reading the block's own
  `level.tickRateManager().isFrozen()`. sunrise#7478.

## Client

- **The client's attack miss time** (`Minecraft.missTime`): after the local player punches a package, Create waits
  10 ticks before the next swing, so a creative player's held click doesn't go on to break the block behind it;
  nothing in the API writes it. Create uses: a mixin accessor on vanilla `Minecraft`
  ([`PackageClientInteractionHandler.java:32`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/box/PackageClientInteractionHandler.java#L32)). Not filed.
- **A machine's own facts for a diagnostic report**: nothing in the API reads the operating system, Java or JVM
  version, memory, CPU, graphics card or OpenGL renderer and version. `/create debuginfo` leaves out Create's
  Graphics and System Information lines. Create uses: `SystemReport` and its entries, `Runtime`'s memory,
  `GlUtil.getRenderer` / `getOpenGLVersion` and the graphics mode option
  ([`DebugInformation.java:71-109`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/infrastructure/debugInfo/DebugInformation.java#L71-L109)). Not filed.

## Testing

- **Constructing a `TagKey` outside the game**: tests can't fake tags. Create uses: vanilla `TagKey.create`
  ([`AllTags.java:44`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/AllTags.java#L44)); its tests are in-game GameTests on vanilla `GameTestHelper` ([`CreateGameTestHelper.java:64`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/infrastructure/gametest/CreateGameTestHelper.java#L64)). Not filed.

More general mod-API gaps from a parity audit are tracked in sunrise-org/sunrise#3938.
