# API gaps

What the port still needs from Sunrise's mod API: when this list is empty, the port runs fully on the mod API with no
mixins and can be published to the mod registry. Keep it current: add an item when something is left out for want of
API, and remove it once the API has it and the port uses it.

## Levels

- **A portal exit lookup, and a write to another level, in a level's tick**: `find_or_create_portal_exit` is refused
  inside a transaction (`InTransaction`), which a level's tick is, and `LevelRef::set_block` gives no route to a level
  other than the ticking one (a write from the server tick's end answered `Unavailable`; `portal_destination` only reads
  and builds nothing). `AllPortalTracks.fromPortal` finds the exit and lays the far track in one call. The port finds
  the exit at the server tick's end and lets the far level's own tick lay its end (the exit's chunk is forced meanwhile,
  as vanilla's portal ticket keeps it ticking), so a link takes a few ticks more than Create's. The
  difference is those few ticks; sunrise#8413 asks for the write.

- **Reading one key of a block entity's data**: `BlockEntityRef::data` copies all of it. The overlay of the block under
  the crosshair reads its speed each frame, so looking at a mechanical crafter that holds a shulker box of 27 long
  books (0.8 MB) costs about 2.5 ms a frame, and 3 to 6 ms as it crafts. A borrowed view, as the draw and data-received
  events lend, or a read by key would do. Asked in [sunrise#8369](https://github.com/sunrise-org/sunrise/issues/8369).

- **Reading an item slot without copying the item**: `BlockEntityRef::item_slot` makes the stack anew at each read, all of
  its components with it: about 3.5 ms for a shulker box of 27 long books (1 MB, measured on a server). The views that
  lend a slot go only to draw, sync and lifecycle callbacks. So a blocked saw or belt whose basin already holds such a
  box costs that every tick: ten saws take about 85 ms, where with a basin full of plain items they take 5. A borrowed slot,
  or stacks that share the slot's components, would do. Asked in [sunrise#1006](https://github.com/sunrise-org/sunrise/issues/1006).

- **Whether a chunk ticks entities, in a level not in place**: `LevelRef::entity_ticking` answers only for the ticking level.
  The trains tick once for all levels, with the overworld in place, and a train waits while the chunk ahead of its rider
  ticks no entities (`CarriageEntityHandler.isActiveChunk`). In the Nether and the End the port waits only for the chunk to
  be loaded. Asked in [sunrise#980](https://github.com/sunrise-org/sunrise/issues/980).

- **Reading and writing an inventory in a level not in place**: `LevelRef::capability` asks no provider outside the
  ticking level. A stock network spans every level, and Create's ticker in the Nether reads and orders what is behind a
  link in the overworld at once. The port lets each level look at its own links and pack what another level ordered
  in its own tick, so what goes across levels takes a tick or two more than Create's. An order that still
  waits for its look as the server stops is lost; its items stay where they are, and nothing was paid for it yet.
  Asked in [sunrise#9079](https://github.com/sunrise-org/sunrise/issues/9079).

- **Running an item's dispenser behaviour without a dispenser**: `dispense_default` and the item's `dispense_method` want a
  dispenser standing in the level. `DispenserBehaviorConverter` runs the vanilla (or another mod's) behaviour from
  a dispenser on a moving structure. The port does the common ones itself (shots, buckets, spawn eggs, boats, minecarts,
  armour, shulker boxes, TNT, bone meal, golems and others); shears and a glass bottle at a full hive stay in the
  dispenser, a chest for a donkey and other mods' items are thrown out. A call that runs an item's dispense method for a
  stack at a position, facing and block state, and gives back the stack, would do; so would shearing an entity and
  letting a hive's bees out. sunrise-org/sunrise#8642.

- **Whether another mod's container is a plain one**: `FallbackMountedStorage` lets any block ride as storage whose item handler is
  an `ItemStackHandler` and no class made from it. The declaration a mod gives with its container (its slots and what they
  accept) can't be read back, so the port looks for a block entity whose own item slots are all of its item handler and
  take a stone each. A container that refuses only some items passes for a plain one and takes them while it rides. The
  declaration's insert rule, or a flag that there is none, would do. sunrise-org/sunrise#8643.

## Entities and movement

- **Reading and removing a mob in a level the game doesn't tick**: in a level nobody is in, `EntityRef::nbt` and
  `visit_passengers` answer nothing, an item display's handle doesn't resolve and `EntityRef::discard` returns false for
  a mob (tried on Dev `814d486`). `Carriage.removeAndSaveEntity` takes a mob off a carriage that leaves such a level, as
  it is. The port sends on the data the seat last read, up to a second old, and the mob left behind stands there until
  its level ticks again and it is removed; neither is ever saved or seen. Asked in sunrise-org/sunrise#8346.
- **The cursor of a dead player**: a mod menu closed on a dead player puts its carried stack in the inventory, which has
  dropped its items already (`MenuRef::close_container`, and the client's own close), where a chest drops it, as
  `AbstractContainerMenu.removed` does. `MenuRef::cursor` and the player's slots give nothing through `ItemPlace` then, and
  `LivingRef::drop` refuses (tried on Dev `814d486`). The port closes its menus as the death ends, takes what the
  inventory gained out with `set_inventory_slot` and spawns it at the end of the tick. Asked in
  sunrise-org/sunrise#8429.
- **When a chunk's entities are on disk**: `entities_unload` says they were queued for saving, and only an idle column's
  sweep waits for the write. As a player left, the hook came before it (seen on Dev `814d486`). The railway's file forgets
  the riders and schedules a train let go once the world has them, so it waits 30 seconds after the unload; a write later than that,
  with the game killed in between, would lose them. A notice once the write is done would do. sunrise-org/sunrise#8476.
- **A mod's data in the file with a chunk's entities** (what `chunk_data_save` and `chunk_data_load` are for the chunk): the
  game writes the two at different moments and a mod can't tell which moment an entity file is from. A game that dies in
  between has an item twice or not at all when it went from a block to the ground or back: out of a funnel, up into a
  hopper, off a landing structure, out of a moving drill. A structure on a minecart is saved with the
  cart too: the port logs it and looks where the cart was written as the world opens. An item of such a cart can be in any
  container, ours or another mod's, and in an entity: the port notes the column a tick after it was written, and looks into it as
  the world opens, so a kill in that tick can have it twice, and one after the next save can lose an item taken out of a chest before its
  player was written. What an interface moves to or from such a cart is logged with a number for each move; two moves
  at different columns, with only the later column written, leave the cart the least of both. What went through the cart from one chest to
  another can be in both, and a cart taken apart before the chest it filled is written loses what it gave since. Such a pair of hooks, or both files in one write, would close it.
  Trains have the same trouble between the railway's file and the files of chunks and players, and a like log. Left open
  there: what came into a train from a player or chest and went on to another chest or player is in both when only the
  second one's file was written; a tank or chest in another chunk than its interface can have more or less than it
  should; and a train taken apart can't give back what it traded since.
  sunrise-org/sunrise#8575.
- **Many entities spawned in one tick**: the game takes about four times as long for twice as many. On a server of Dev
  `814d486`, `summon item` in a function keeps it busy 0.14 s for 3,900 items, 0.35 s for 7,800, 1.1 s for 15,600 and 8.5 s
  for 31,200; 1,000 curves with girders drop 72,000, and the watchdog stopped the server after 60 s. Up to 1,024 items in a
  tick are dropped one by one, as Create does for all; past that the port drops whole stacks (`drop_curves` in `trains/tracks.rs`).
  To ask for: `ServerHost::spawn` to cost the same however many came before it in the tick. sunrise-org/sunrise#9039.
- **Entities that come while a server prepares its levels**: `entities_load` isn't told of the chunks around the spawn and those
  `/forceload` holds when they load before the first tick, and nothing says whether a chunk's entities are there (seen on Dev
  `814d486`: a column loaded and ticking in the first tick, its neighbours told of, it never). The port looks for a cart by loading
  the column it was written in with a ticket. If that was loaded already, it takes its entities as there after 5 seconds
  of ticking. The hook for those chunks too, or a way to ask, would do. sunrise-org/sunrise#8667.
- **A saved entity of the port's type without the port's data**: a structure under way in a world of Create for Java is an entity
  `create:stationary_contraption`, `create:gantry_contraption` or `create:contraption` with its blocks and their contents in
  `Contraption`. The game hands the port such an entity with an empty payload, drops its other fields before any hook and saves it
  without them (tried on Dev `814d486`), and leaves out a `create:super_glue`. So those structures and Java's glue are lost, and the port
  can only say where in the log. The raw record handed over once as it loads, or kept on disk, would do. sunrise-org/sunrise#9021.
- **Slowing a dropped item**: `make_stuck_in_block` answers true for a dropped item, and its next move is not slowed: asked to
  slow one to 0.25, 0.05, 0.25 at y 224.4927, the item stood at 224.1327 a tick later, the full 0.36 it was falling at (seen on
  Dev `814d486`; the same call slows a mob or a player). `CrushingWheelControllerBlock.entityInside` holds items this way, so the
  port scales the next move itself in `entity_move`. The multiplier taking effect on every kind the call accepts, or a
  refusal for the ones it can't slow, would do. sunrise-org/sunrise#8632
- **Two entities through a portal whose other side isn't loaded**: two minecarts that went in half a
  second apart were both held back until the level behind the portal had loaded there, and came out on the same spot in the same
  tick. They push each other apart and the rear one can go back in; it does so without Create too (Dev `814d486`). The
  port starts the cooldown of two carts that were coupled again each tick for three seconds; plain carts still do it. Letting each
  one in as many ticks after the other as they went in would do. sunrise-org/sunrise#8633
- **Discarding a vehicle whose rider travels in the same tick**: a mob got off an item display and went to another level with
  `EntityRef::teleport_to_level`; the display, discarded before or after that call in the same tick, was gone (`discard` true,
  its handle and UUID found nothing) and stood there again from the next tick on, under the same id, until it was discarded
  again (Dev `814d486`, each of three tries; one discarded a tick later stays gone). The port's train seats go a tick after
  their riders. The removal holding would do. sunrise-org/sunrise#8884
- **A removal's reason on `entity_leave_level`**: the hook is told the dimension, entity and kind, not whether the
  entity was removed or its chunk unloaded (NeoForge's event has no reason either). The cart couplings tell the two
  apart by reading the dead cart's chunk: unloaded means it left with its column; a stopping server is flagged from
  `server_stopping`, and one leaving with the player who rides it from `player_logged_out`. A removal in the same tick as its column's
  unload would read as an unload and keep the coupling, where Create drops it (`onEntityDeath` reads `isAlive`).
  `onCartRemoved`'s queued unloads come from NeoForge's `ChunkEvent.Unload`, which the port does receive. sunrise-org/sunrise#8342.
- **Resetting a server player's floating counters** (`ServerGamePacketListenerImpl.aboveGroundTickCount`,
  `aboveGroundVehicleTickCount`), and **reading the server's `allow-flight`**: a player hanging from a chain conveyor
  floats, and a dedicated server kicks a player who can't fly a few seconds into it ("kicked for floating too
  long"). `EntityRef::set_on_ground(true)` each server tick doesn't stop it (tried on Dev `814d486`). Singleplayer and
  LAN games don't kick. Create zeroes both counters with each riding packet
  ([`ServerboundChainConveyorRidingPacket.java:40-41`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/chainConveyor/ServerboundChainConveyorRidingPacket.java#L40-L41)).
  Meanwhile a dedicated server refuses the ride to a player who can't fly, with a message, even where `allow-flight`
  is on, since the port can't read it. At Dev `814d486` nothing else stops the kick: `player_kicked` is told after it,
  `player_toggle_flight` only a client's own flight, and `PlayerRef::may_fly` is the ability, not the server's setting.
  A player on a moving structure floats to the server as well. They are not kicked, because a dedicated server puts a
  small collider in the structure under their feet (`contraptions/footing.rs`), also where their client sees the
  structure up to half a second late and, once they ride it, for 2 seconds in which it hears nothing of them, or 10 if
  they hang in the air where it left them. A lift at 256 rpm takes its rider out of that collider's reach with two
  moves that come in one tick, so part of it stands inside them, and it is a new entity each tick, as one that moves
  would carry them. The server counts on from the last move it took, so a footing that wasn't in
  reach of that one is no help: a connection that is dead for over 4 seconds from just after a slope still gets its
  player kicked, and so does a game that freezes for about 4 seconds on a lift, gantry, pulley or piston at 256 rpm,
  and `/tick freeze` some of those who ride an elevator then, as does `/tick sprint` of 200 ticks. Nor does it reach far ahead where another player stands
  lower in that line, as it would stop them, and it is taken away for up to 2 seconds while another rider is behind
  and has to come through where it lies. Create zeroes `aboveGroundTickCount`
  ([`ContraptionCollider.java:117`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/ContraptionCollider.java#L117)).
  Someone riding a horse that stands on a moving structure is kicked after 4 seconds ("kicked for floating a vehicle
  too long"), as a collider under the vehicle doesn't stop that count, and someone in a boat on a train. A boat on a
  piston's platform, an elevator or a flat bearing isn't, nor is a minecart's rider. Create zeroes
  `aboveGroundVehicleTickCount` with the player's motion packet
  ([`ClientMotionPacket.java:36`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/sync/ClientMotionPacket.java#L36)).
  sunrise-org/sunrise#5073.
- **Taking a player's moves on a structure for what they are** (`ServerGamePacketListenerImpl`'s "moved too quickly"
  check): after a connection stalls for over half a second, a train's passenger on foot has gone further than a server
  takes in one tick. It refuses the moves and puts the player back where it last had them, off the train. Nothing tells
  of the refusal and nothing allows more. So the client notes the places it told the server of, knows by one of them
  that it was put back, and goes to the train again in hops of under 5 blocks a tick (`contact::Trail`). If it isn't there
  after 40 ticks it stays where the server has it, off the train. The server only adds a line to its log. Nor can the
  client tell a put-back from a teleport to one of those places: the server tells it of a `/tp` beforehand
  (`teleport_command`), but another mod's `teleport_to` onto the rider's own way of the last 5 seconds is taken for a
  put-back. The server carrying its copy of the player along, or an event before the check with the allowance to set,
  would close this. sunrise-org/sunrise#5073.
- **Moving a vehicle on the server without its velocity going back to the player who steers it**: the server takes the
  velocity of a ridden boat or mount from its client's moves, measured from where a structure has carried it to by then,
  and sends it to that client, which takes it up. On a moving structure that is the fall the client had just stopped, and
  the structure's own motion. No hook sees the message and nothing turns it off, so near a structure the client puts back
  the speed its own last tick left (`contact::kept_velocity`). What the server really does to the speed of a ridden boat
  there, such as an explosion's push, is lost with it; a mount keeps it but for a push down. In Create's vanilla a server
  has no speed for a boat a player steers (`AbstractBoat.tick` zeroes it). sunrise-org/sunrise#8345.
- **`EntityRef::set_pos` leaves a server body where it was for `visit_entities_in`**: a resting body moved with it, as a
  structure carries one, goes on being looked for in the 16 block section it came from (seen on Dev `814d486`: a pig on
  a train is found only while the box searched reaches its first section; the SDK says crossings are recorded as an
  entity moves). Vanilla's `Entity.setPos` files it anew each time. `teleport_to` does file it, but only
  where it goes from one section into another, so a structure uses that for the one tick a body does
  (`contacts::enter_section`). On a floor on a section's border a body stays filed in the section below, which its own
  fall put it in, until it is 0.1 above that one or leaves the structure. A vehicle with a player on it can't be
  teleported without it slipping under them, and moves its rider's client sends don't file it either: structures keep it
  by its id, and other searches miss it until its rider gets off. sunrise-org/sunrise#8344.
- **A fake player as a mob's target**: a mob that a fake player hits never turns on it, and a mod can't make it: `living_change_target`
  refuses a fake player as replacement and `mob_set_brain_target` too, and `MobRef::set_target` takes only who is in the level (SDK docs of Dev `814d486`). Tried in
  game: creeper, zombie and piglin hit by punching deployers lose health and the hook never names the deployer. In Create they
  turn on it, and `ignoreDeployerAttacks` says which don't (by default creepers), so the port leaves that setting out. To ask for:
  a fake player taken as a target like a player. sunrise-org/sunrise#8668. Create uses: `DeployerFakePlayer.entitiesDontRetaliate`
  ([`DeployerFakePlayer.java`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/deployer/DeployerFakePlayer.java)).
- **A fake player that stands for a real one**: `ServerHost::fake_player` refuses the UUID of a player who is online,
  and one with an offline player's UUID has its empty statistics saved over theirs (Dev `814d486`, checked on a
  dedicated server). So every deployer acts as one fake player under Create's fallback profile, and nothing outside
  the port can tell whose deployer it is: not another mod (claims, protection, a block log), and not the game. Its
  spawn protection, for one, would treat an operator's deployer as anyone's (inferred from the SDK docs' `Protected`
  refusal, not tried). What the port itself keeps is right: the deployer, and the deployer, shop or stock network it
  places, are saved as the owner's.
  Create uses: the owner's UUID and last known name, online or not
  ([`DeployerFakePlayer.java:104`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/deployer/DeployerFakePlayer.java#L104),
  [`:165`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/deployer/DeployerFakePlayer.java#L165)). sunrise-org/sunrise#6122 and sunrise-org/sunrise#8320.
- **A fake player's left click on a block**: `PlayerAction` has `BreakBlock` and `Attack` (an entity), but nothing that
  starts a dig on a block, and a mod can't raise `left_click_block` itself. A punching deployer does what Create's own
  listeners and blocks do with the click (a clipboard pastes, a worldshaper picks its block, a cardboard sword sounds, a
  placard gives its item), but vanilla's `Block.attack` (a note block, a dragon egg, redstone ore) and other mods'
  `left_click_block` are never told of it, so a protection mod can't refuse the click either. Create uses:
  `CommonHooks.onLeftClickBlock` and `BlockState.attack` with its fake player
  ([`DeployerHandler.java:250-256`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/deployer/DeployerHandler.java#L250-L256)).
  sunrise-org/sunrise#8355
- **Whether a player may touch a block** (`ServerLevel.mayInteract`: spawn protection; the world border can be read): only a
  whole scoped action answers it, by refusing (`ActionRefused::Protected`). So a placement helper used on a block just
  outside spawn protection puts a row of blocks inside it, one a click (seen on a dedicated server); Create uses:
  `world.mayInteract(player, newPos)` in Catnip's `PlacementOffset.placeInWorld`. And a deployer's uses are refused under spawn
  protection, but its punches aren't: it digs there, takes a placard's item and pastes a clipboard (seen on a dedicated
  server). Create uses: `level.mayInteract(player, clickedPos)` before a punch does anything to a block
  ([`DeployerHandler.java:243`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/deployer/DeployerHandler.java#L243)).
  sunrise-org/sunrise#8009
- **An entity click handed on to the off hand**: whatever a client answers in `entity_interact` (`Pass` and `Fail` tried on
  Dev `814d486`), the game's own cart interaction still takes a main-hand click, so the off hand's is never sent. The
  server acts for an off-hand wrench or coupling while the main hand is empty or holds an item of the game or of Create
  that does nothing in the air (named by id, so a new one of the game must be added). With another mod's item there, unless
  it is a block, or one of the game's that finds nothing to do (a bow without arrows, food when full, a brush), the off
  hand does nothing, where Create asks it. Asked in sunrise-org/sunrise#1068
- **A click on another player**: neither `entity_interact` nor `entity_interact_specific` is called when the entity clicked is
  a player (Dev `814d486`, dedicated server, two clients; the same clicks on a villager call both). Their docs name no
  exception, and `Player.interactOn` runs for players too. Create uses: a schedule handed to a player in a conductor's seat
  ([`ScheduleItem.java:70`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/trains/schedule/ScheduleItem.java#L70)).
  The hooks called for players as for other entities would do. sunrise-org/sunrise#8885
- **An entity type's custom-data permission** (`EntityType.onlyOpCanSetNbt`): schematics apply vanilla's built-in
  policy to each entity and passenger. Unprivileged printing omits modded entity data until the SDK
  exposes its type's permission. Game-master actions may use registered modded types. sunrise-org/sunrise#6234

- **`entity_inside` for the local player's own block sweep**: the local belt carry finds the player's belt from its
  feet cell, an exact support clip or, on a slope, its box's footprint; a flat belt only under the box's edge, or one
  entered during the tick's move, doesn't carry the local player.
  A crushing wheel controller takes the local player once the server says it holds them, one way of the connection later than
  Create's client does by itself.
  Create uses: overrides vanilla `Block.entityInside` ([`BeltBlock.java:184`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/belt/BeltBlock.java#L184)). sunrise-org/sunrise#5076
- **`entity_inside` for minecarts, boats, armour stands, TNT, falling blocks and experience orbs**: only players, mobs, items
  and projectiles run it (tried on Dev `814d486`: none of the first four was heard in a part's block they fell
  through). Crushing wheel controllers look for these in their own block each tick; Create's hear any entity
  ([`CrushingWheelControllerBlock.java:71`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/crusher/CrushingWheelControllerBlock.java#L71)). Mods' entities of other kinds
  fall through. sunrise-org/sunrise#5076.
- **A block's own landing and running particles** (`IBlockExtension.addLandingEffects`, `addRunningEffects`): no hook has them, so a
  sticker facing up gives its own particles, not slime's ([`StickerBlock.java:130`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/chassis/StickerBlock.java#L130)), and the
  controller between crushing wheels has whatever its template gives. sunrise-org/sunrise#1102, sunrise-org/sunrise#5543.
- **Editing a body's motion at each downward block contact before restitution** (`restituteMovementAfterCollisions`):
  seats bounce by vanilla's formula, and ejectors launch at the end of the tick, not on contact. Create uses: overrides
  vanilla `Block.updateEntityAfterFallOn` ([`SeatBlock.java:89`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/actors/seat/SeatBlock.java#L89), [`EjectorBlock.java:101`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/depot/EjectorBlock.java#L101)), with Create mixin `EntityMixin` on `Entity.move` at
  `getOnPosLegacy` ([`EntityMixin.java:33`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/mixin/EntityMixin.java#L33)). sunrise-org/sunrise#5076
- **Each passenger at its own point on its vehicle** (`positionRider`): a `rider_position` part must return the
  passenger's absolute position, so it cannot leave the subtraction of the passenger's own vehicle attachment point
  (`Entity.getVehicleAttachmentPoint`) to vanilla. The API gives a vehicle's passenger point at registration
  (`passenger_attachment`, which the seat uses), but nothing reads the point on the rider, so a part for a vehicle with
  more than one seat cannot place each rider as Create does. The port's train seats use a stand-in, whose vanilla
  placement subtracts it. Create uses: overrides
  vanilla `Entity.positionRider` ([`SeatEntity.java:60`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/actors/seat/SeatEntity.java#L60), [`AbstractContraptionEntity.java:208`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/AbstractContraptionEntity.java#L208)). Related: sunrise-org/sunrise#5276. sunrise-org/sunrise#8328.
- **`entity_size` for a general entity row** (a Sunrise bug against its documented hook): `Hooks::entity_size`
  (version 3) says every entity asks, of every kind, on both sides, the first time from its constructor and on the
  server before and after its tick. On Dev `814d486` a listener hears mobs from world load, but never a
  `create:package` row: no call carried the id of a package loaded from disk, placed, dropped or thrown, on the
  server or the client thread, and none came with the package's kind or an unresolved one (checked in game with a
  DEBUG log keyed on the ids `spawn` returned). So the level holds every package at the type's declared 1×1 box,
  whatever its style. `move_by` collides that box: a 10-wide package placed against the upper block of a two-high
  wall overlaps the wall by 3/16, lands on the lower block's top and hangs there a block up, where Create's falls to
  the floor (with the blocks under that overlap removed, it falls). The passenger point is the type's too, a block
  and 2/16 up whatever the style. The port's own checks (in-wall, standing on and pushing packages, the blocks it is
  in, placing) use the style's box.
  Create uses: overrides vanilla `Entity.getDefaultDimensions` ([`PackageEntity.java:200`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/box/PackageEntity.java#L200)). A Crafting
  Blueprint has the same need: its box is one to three blocks wide and a sixteenth thick
  ([`BlueprintEntity.java:144`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/equipment/blueprint/BlueprintEntity.java#L144)), so it is declared as a small box and the port
  finds the plate for clicks, projectiles and deployers itself; another mod's pick, or F3+B, meets only the small box.
  sunrise-org/sunrise#4681.
- **Asking for an entity's size again** (`Entity.refreshDimensions`): `entity_size` is asked for a player's current pose
  only when the pose or `minecraft:scale` changes, and nothing a mod can call asks again. A player who puts on or takes
  off a piece of cardboard armour while they crouch keeps the size they had until they stand up (Dev `814d486`, checked
  in game on both sides: the eyes stay 0.6 up). Wanted: `EntityRef::refresh_dimensions`. Create uses:
  sets the vanilla `Entity` pose to another and back
  ([`CardboardArmorHandler.java:62`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/equipment/armor/CardboardArmorHandler.java#L62)). sunrise-org/sunrise#8764.
- **An item that mines nothing** (`Item.canAttackBlock`): no item can say so. The port refuses the dig with three hooks for
  the potato cannon, the worldshaper, the super glue, the mechanical arm's item on a block an arm uses and the weighted
  ejector's while sneaking (`client_mining_predict`, `player_break_speed`, `break_block`). A dig the client
  refuses is never told to the server, so for a block that would break at once, as every block does in creative, other
  mods' `left_click_block` doesn't hear the click (Dev `814d486`, checked in game with the worldshaper's own pick, which
  now goes by a message). Without that refusal the block is gone from the client's view for a moment. The block shows
  crumbs but no cracks; the game's own debug stick, which mines nothing either, shows both. Create uses:
  ([`PotatoCannonItem.java:226`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/equipment/potatoCannon/PotatoCannonItem.java#L226),
  [`ZapperItem.java:195`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/equipment/zapper/ZapperItem.java#L195)).
  sunrise-org/sunrise#8778.
- **Block contacts for a general entity's move**: a package moved by `EntityRef::move_by` doesn't reach the blocks'
  `step_on`, `fall_on` or `entity_inside` (Dev `814d486`, checked in game: Create's own depot and seat hooks hear a pig
  but not a package). The package calls Create's belts, depots, chutes, funnels and seats from its own tick, but other
  blocks don't act on it: a fire block doesn't set it burning, a magma block doesn't hurt it, a cobweb doesn't slow
  it (a pig stays stuck in the same webs). It also stands on top of a lava source instead of sinking into it. Create
  uses: extends vanilla `LivingEntity` and moves by its `travel` ([`PackageEntity.java:58`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/box/PackageEntity.java#L58)). sunrise-org/sunrise#5076.
- **What another entity's `isPushable` says** (`Entity.isPushable`), **what kind of vehicle it is, and a general entity
  type's own pushable flag**: a package pushes and is pushed by living entities and other packages, and plays
  vanilla's minecarts and boats from both sides, boarding them as their own ticks would. It knows a vanilla boat by
  `minecraft:boat` and a vanilla chest boat or the chest raft by type name, and counts one seat for those and two for
  the rest. Carts it knows through `ServerHost::minecart`, but `MinecartRef::kind` names only vanilla's seven, so it
  boards only a vanilla `Minecart`. At Dev `814d486` no `EntityRef` read says whether an entity is an `AbstractBoat`
  or an `AbstractChestBoat` (`#minecraft:boat` lacks the chest boats; a moving structure tells its boats in the same
  way), what its `getMaxPassengers` is, whether a cart `isRideable`, or what its `isPushable` answers. So a modded
  boat or other pushable entity is skipped safely: the package neither pushes it nor boards it,
  and a modded cart is pushed but never takes it in. `declare_general_entity` takes pickable, fire immunity and piston
  reaction but no pushable flag. Create uses: vanilla
  `LivingEntity.pushEntities`
  ([`PackageEntity.java:236`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/box/PackageEntity.java#L236)). sunrise-org/sunrise#8327.
- **A general entity position update that isn't a teleport, and the shared projectile impact path**: potato cannon
  shots fly by `EntityRef::teleport_to`. `EntityRef::set_pos` and `EntityRef::move_by` move a general entity but leave
  it in the entity section it was in, so once it has left that section `LevelRef::visit_entities_in` around it no
  longer finds it (`LevelRef::visit_all_entities` still lists it), and other shots can't hit it; with `teleport_to` it
  stays findable (Dev `814d486`). A package moves by `move_by` and `set_pos`, so at the end of a tick that leaves
  it in another section it is set back where the tick found it and teleported to where it is (a teleport to the same
  spot doesn't file it). The shots' hits aren't
  vanilla's `hitTargetOrDeflectSelf`: nothing deflects them, other mods' projectile-impact listeners don't hear them, and a block's own `onProjectileHit` (a target block's
  signal, a bell's ring) doesn't run. Create uses: extends vanilla `AbstractHurtingProjectile` and runs its `tick` ([`PotatoProjectileEntity.java:153`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/equipment/potatoCannon/PotatoProjectileEntity.java#L153)). sunrise-org/sunrise#5072, sunrise-org/sunrise#5083.
  sunrise-org/sunrise#5072 and sunrise-org/sunrise#5083.
- **A general entity's render distance** (`Entity.shouldRenderAtSqrDistance`): `declare_general_entity` takes no
  render distance, so clients draw a shot only within vanilla's plain-entity cutoff (box size times 64 times the view scale, about
  20 blocks for the 0.25 shot) and it disappears from a watcher further away. Create uses: extends vanilla
  `AbstractHurtingProjectile`, whose override draws it four times further, so the 4-chunk tracking range ends it first
  ([`PotatoProjectileEntity.java:47`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/equipment/potatoCannon/PotatoProjectileEntity.java#L47)). sunrise-org/sunrise#8327.
- **A general entity's culling box** (`EntityRenderer.shouldRender`): the client leaves out a general entity whose
  small box is off screen, so a structure drawn by its stand-in (`structure_told`, when its anchor's chunk isn't there) would
  vanish as the player looks away from its corner. Create's contraption entity has a box as large as its structure
  (`AbstractContraptionEntity.setPos`, `ContraptionEntityRenderer.shouldRender`). As long as that
  chunk is away the port keeps the client's own copy of the stand-in at the camera, where another mod reading its position
  on the client finds it. The server's isn't touched. A Crafting Blueprint's plate would vanish in the same way, so its
  client copy is always kept before the camera (F3+B shows its box there). sunrise-org/sunrise#8627.
- **A client's list of general entities**: `LevelRef::visit_all_entities` answers only on the server and
  `visit_entities_in` leaves general entities out on a client (Dev `814d486`). So the port sends each level's list of
  Crafting Blueprints to its clients, to find the one under the crosshair. sunrise-org/sunrise#8326.
- **`/summon` and `/data` for a mod's general entities**: `/summon create:crafting_blueprint` says "Unable to summon
  entity", as it does for `create:package` and `create:potato_projectile`; `/data get entity` and
  `execute if data entity` say "No entity was found" for one that `/kill`, `/tp`, `/tag`, `/damage` and `execute as`
  do find (Dev `814d486`). What would do: `/data` reading and writing the entity's saved data (its attachments), and
  `/summon` making one from it. Create uses: a registered `EntityType` with `addAdditionalSaveData`
  ([`BlueprintEntity.java:105`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/equipment/blueprint/BlueprintEntity.java#L105)). sunrise-org/sunrise#8646.
- **An entity whose attachment is nested deep isn't loaded, without a word**: what a mod attaches to an entity is written
  whole, and the entity is left out as its chunk is read when the attachment has too many lists and compounds in one another:
  26 came back, 29 didn't (Dev `814d486`; one shulker box in another is 4). A minecart's rider stays away while the cart comes:
  no `entity_join_level` for it, no line in the log. The port keeps what lies deeper as bytes (`glue/nested.rs`), but a rider
  saved before that can't be had back. What would do: the 512 the game reads of any other data, or the limit in the
  documentation, an error as it is written and a line in the log as it is left out. sunrise-org/sunrise#9040.
- **A player's portal cooldown** (`entity_set_portal_cooldown` is refused by name for a player): a player a train
  takes into the other level across a portal track is not given the cooldown, so one who arrives standing in a portal
  block can be sent through it. Canceling `entity_travel_to_dimension` doesn't give the same result: it is asked only
  once the portal's wait is over, so the player still gets the portal's overlay and wait (checked in game on Dev
  `814d486`). Create uses: calls vanilla `Entity.setPortalCooldown` on the `ServerPlayer` in
  `Carriage.DimensionalCarriageEntity.dismountPlayer` ([`Carriage.java:802`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/trains/entity/Carriage.java#L802)). sunrise-org/sunrise#974.
- **The name of an attacker that is neither a player nor a mob in a death message**
  (`DamageSource.getLocalizedDeathMessage`, which names any `Entity`): a player run over by a train reads "%1$s was run over
  by %2$s". The port passes the carriage, named after its train, as direct entity and attacker, as Create does. On Dev
  `814d486` `/damage` by an item display, minecart, arrow, armor stand or TNT leaves the placeholders too, also with
  `minecraft:mob_attack`; a player's or a mob's name is filled in. No hook sets a player's death message
  (`living_death_message` is for tamed pets). Create uses: [`CreateDamageSources.java:49`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/damageTypes/CreateDamageSources.java#L49).
  sunrise-org/sunrise#8601.

## Contraptions

- **A fluid validity filter on a block's own `FLUIDS` handler**: `Registrar::block_fluids` registers
  `ModFluidTanks` with no per-block validity callback, so a standing addon fluid tank accepts every fluid a
  pipe, pump or bucket inserts. An addon cannot refuse a fluid offered by another mod's pipe or
  pump at the standing block; only the block's own use handler can decide bucket clicks. A per-block
  callback when the game validates a `FLUIDS` fill would let it refuse fluids as Create's own handlers do.
  Asked in sunrise-org/sunrise#5956.
- **The step moment of a body walking on collider boxes** (`Entity.move`'s `moveDist` passing `nextStep`): walking on
  a moving structure plays no step sound of its blocks. No read gives a body's walked distance or its next step, and
  no hook fires at the step check: `entity_move` gives a move's delta before collision, and the `Collider` docs say a
  box applies no step sound (sunrise-org/sunrise#1909). Sprint particles are ported: a client kicks up the structure
  block's particles under each body it sees sprinting on one (`contacts::kick_up`). Create uses: a mixin into vanilla
  `Entity.move` at its step check ([`EntityContraptionInteractionMixin.java:98`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/mixin/client/EntityContraptionInteractionMixin.java#L98)). sunrise-org/sunrise#1909
- **`Block.UPDATE_IMMEDIATE` on a block write**: `BlockUpdateFlags` has 1, 2, 4, 16, 32, 64, 128, 256 and 512, no 8,
  and the client's `set_section_dirty` and `set_blocks_dirty` queue a remesh as `LevelExtractor.setSectionDirty` does,
  not an immediate one. A structure's blocks leave the world with every other flag of Create's write but this one.
  Create uses: vanilla `Level.setBlock` with `UPDATE_MOVE_BY_PISTON | UPDATE_SUPPRESS_DROPS | UPDATE_KNOWN_SHAPE |
  UPDATE_CLIENTS | UPDATE_IMMEDIATE` in `removeBlocksFromWorld` ([`Contraption.java:1053`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/Contraption.java#L1053)). sunrise-org/sunrise#8338.
- **A neighbour shape update for a cell already written** (`markAndNotifyBlock`'s `updateNeighbourShapes`, which asks each
  neighbour's `updateShape` from the one side that changed and then `updateOrDestroy`s it, and
  `BlockState.updateIndirectNeighbourShapes`): after a structure's blocks leave the world their neighbours only hear of
  it (`update_neighbors`), so a fence, wall or pane beside a block that left keeps its arm. Two neighbours are told by
  hand: Create's chain drives take their new place in their chain (`chain_drives::cells_taken`), and for each cell taken
  from under a Create tank, the glue calls the engine's `tank_shape_updated` from below (`FluidTankBlock.updateShape`),
  so the boiler reads its heat again as in Create. The block-update area has
  `send_block_updated`, `block_event`, `update_neighbors` and `neighbor_changed`; a write without `KNOWN_SHAPE` updates
  the shapes, but the cell is already air and an unchanged write is refused. The only other fit,
  `update_from_neighbour_shapes`, asks all six sides and queues the ticks they ask for: tried, an observer beside a
  cleared cell facing away from it pulsed on every assembly. Create uses: vanilla `markAndNotifyBlock` with
  `UPDATE_MOVE_BY_PISTON | UPDATE_ALL` (no `UPDATE_KNOWN_SHAPE`), then `BlockState.updateIndirectNeighbourShapes`, in
  `removeBlocksFromWorld` ([`Contraption.java:1098`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/Contraption.java#L1098), [`Contraption.java:1100`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/Contraption.java#L1100)). sunrise-org/sunrise#8323.
- **A block's drops for a state that doesn't stand in the level**: `LevelRef::drop_resources` and `level_block_drops`
  read the block at the position, and `roll_loot` gives the table no BLOCK_STATE. A structure's block that can't land
  stands nowhere, so the port works out Create's drops itself and other blocks drop their own item: stone drops stone,
  an ore its ore block and glass itself. Create uses: vanilla `Block.dropResources(state, world, targetPos, null)`
  ([`Contraption.java:1138`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/Contraption.java#L1138)).
  sunrise-org/sunrise#8348; related: sunrise-org/sunrise#7684, which would collect a standing block's drops.
- **Every kind of click on slots backed with `MenuRef::back_slots`**: only click and shift-click go to the storage behind
  them. Number keys, the offhand key, throwing, dragging and double-click gathering do nothing there: the clicks arrive,
  and nothing moves or is lost (tried on Dev `814d486`, single player and server). So they do nothing in the menu of a
  carried chest, barrel, shulker box or dispenser, or of an addon's container (`create::api::mounted_menus`). Create
  uses: vanilla's `ChestMenu` and `DispenserMenu` over the carried items, which take them all
  ([`MountedStorageMenus.java:41-55`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/api/contraption/storage/item/menu/MountedStorageMenus.java#L41-L55)).
  sunrise-org/sunrise#8500; related: sunrise-org/sunrise#1213.

## Rendering

- **A minecart's damage and hurt time on the client**: `minecart_damage` and `minecart_hurt_time` are marked "Side: server",
  though vanilla syncs both to its clients (`DATA_ID_DAMAGE`, `DATA_ID_HURT`). A cart that was hit rocks, and the end of its
  coupling rocks with it in Create; here the end tilts with the slope alone. Both reads answering on the client would do.
  Create uses: `cart.getDamage()` and `cart.getHurtTime()`
  ([`CouplingRenderer.java:129`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/minecart/CouplingRenderer.java#L129)). sunrise-org/sunrise#8663.
- **Light in a scene**: `set_light` changes nothing on what a block entity draws in `draw_scene`, which is always full bright.
  In Ponder a part of a scene brightens as it slides in; here it slides in bright. To ask for: `set_light`
  respected there. sunrise-org/sunrise#9087.
  Create uses: `WorldSectionElementImpl.renderStructure` in
  [Ponder](https://github.com/Creators-of-Create/Ponder/blob/43a97d70d04de90896d42939a4306aab88c3a185/common/src/main/java/net/createmod/ponder/foundation/element/WorldSectionElementImpl.java).
- **See-through quads in a scene**: a `textured_quad` of a dynamic texture answers true in `draw_scene` and isn't drawn, and `quad` has
  no alpha, so the outlines in Ponder get thinner at their end where Create's also fade. To ask for: dynamic textures drawn there.
  sunrise-org/sunrise#9090.
  Create uses: `Outliner.renderOutlines` in
  [Catnip](https://github.com/Creators-of-Create/Ponder/tree/43a97d70d04de90896d42939a4306aab88c3a185).
- **Particles that live in a scene**: `draw_scene` forgets a scene's living particles after a frame that gives it none, so Ponder gives it
  a tiny one inside a block each frame. To ask for: they live out their time. sunrise-org/sunrise#9091.
- **A child screen over the player's inventory**: `mod_screen_open_child` closes to the world there, not to its parent as over a chest, so
  Ponder opens the inventory again; in the creative one the pointer is then in the middle. sunrise-org/sunrise#9092.
- **A kept draw that ends at a distance**: `keep()` holds a block entity's draw until its state, data or light changes, so what depends
  on how far the player is can't be kept, and a block with an item in a filter slot is drawn anew each frame:
  `filterItemRenderDistance` (10 blocks) hides such items. 400 filtered funnels in view cost about 1.5 to 2.5 ms a frame more
  than kept ones, also from 45 blocks off where no item shows (Dev `814d486`). To ask for: a kept draw that is asked again as the player crosses a given distance.
  sunrise-org/sunrise#8669.
  Create uses: `FilteringBehaviour.getRenderDistance` in
  [`FilteringRenderer.java`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/blockEntity/behaviour/filtering/FilteringRenderer.java).
- **Another mod's block entity drawn inside a draw, without touching that draw**: `BlockEntityDrawContext::block_entity` lends the
  carried block entity's renderer the caller's own draw. Its `spin` takes the place of the caller's and turns about the
  caller's block, whatever the pose; its `still` ends the caller's spin; its `keep` keeps all the caller drew. Create draws a
  moving structure's blocks so (`BlockEntityRenderHelper.renderBlockEntities`), each in a pose of its own. The port turns the
  structure on after each one, and has `client::spin`, `client::still` and `client::keep` for addons, but one that calls
  `draw.spin` has its part beside its block, and one that calls `draw.keep` stops a bearing with a drill, or a pulley, in the picture (the blocks move). Needed: a nested
  draw whose `spin` counts from its own pose and adds to the caller's, whose `still` ends only its own, and whose `keep` does
  nothing or only says that it doesn't mind.
  sunrise-org/sunrise#8839.
  And `BlockEntitySubmitEvent::pos` is the caller's block there, whose data is the whole structure's. Create's own readers
  (`client::speed`) answer for the riding block; a renderer that reads the block entity at `event.pos` itself copies the
  structure for each block it draws (`BlockEntityRef::data`, sunrise#8369): 400 blocks on a piston took 11 ms a frame
  so, and 3 without. Needed: a mark on the event that the block rides, or its own position (asked there too).
- **The items a vanilla block entity shows, drawn by `block_entity`**: `BlockEntityDrawContext::block_entity` draws a shelf
  and a campfire without their items (Dev `814d486`: the `SceneBlockEntity` had them in `fields.nbt` as saved and in `fields.items`),
  so both look empty while a structure carries them and show their items again where it lands. The
  chest, sign, skull, lectern book and pot tried beside them are drawn. Its docs say the renderer reads the data for every type. Create uses:
  the renderer of every carried block entity
  ([`BlockEntityRenderHelper.java:37`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/render/BlockEntityRenderHelper.java#L37)).
  sunrise-org/sunrise#8874.
- **A kept draw whose light changes**: with `level_light`, what `keep()` holds keeps the light it was drawn with until
  the block's own light changes; only what stands under a `spin` is read anew, each frame (30 curves in view: 1 to 2
  ms a frame). Curved tracks are part of the chunk sections and take their light from those. The few curves that can't
  be (partly outside the level's height, or with models of an addon or a resource pack that are half see-through, tinted,
  varied or have texture coordinates past their sprite) are drawn by their track, whose
  block's light says nothing of a lamp by the curve's middle: the port has the server send the track again half a
  second after a block near the curve gives or stops another light. To ask for: a kept draw under `level_light` that
  reads its light again when it changes in a section it lies in, or a call that drops one kept draw. The same call,
  made as a crack starts, would let a curved track rest: it draws nothing but its crack, and a kept draw isn't asked
  for that, so each is asked every frame (about 3.5 µs, 0.9 ms for 256 in view). sunrise-org/sunrise#8694.
  Create uses: `TrackVisual.collectLightSections` in
  [`TrackVisual.java`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/trains/track/TrackVisual.java).
- **Which block entity a drawing distance is asked for**: `BlockEntityViewDistanceEvent` names the block alone, not
  its state, place or data. Create's plain tracks have no block entity, but here they do, so to draw 192 blocks away
  (`TrackRenderer.getViewDistance`) the few curves that aren't part of the chunk sections, every plain track within
  that is looked at each frame as well: about 1.5 ms of CPU a frame for 5,000 of them. The block's state would do.
  Filed: [sunrise#8481](https://github.com/sunrise-org/sunrise/issues/8481).
- **An entity renderer's shadow** (`EntityRenderer.shadowRadius`): `EntityRenderer::submit` draws the entity but
  sets no shadow, so a package casts none. At Dev `814d486` neither `EntityRenderState` nor
  `register_render_state_modifiers` carries one; `DisplayRef::set_shadow_radius` is only a display entity's. Create uses: sets vanilla's `shadowRadius` to 0.5
  ([`PackageRenderer.java:27`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/box/PackageRenderer.java#L27)). sunrise-org/sunrise#8327.
- **Whether a state skips its face against a neighbour** (`skipRendering(state, neighbour, dir)` for an arbitrary
  pair of vanilla or modded states): the 814d486 surface has no read of a state's `skip_rendering` or
  `hides_neighbor_face`, only the data rules a mod declares for its own blocks. So copycats aren't culled by their
  material. Create uses: `hidesNeighborFace` asking the material's `skipRendering`
  ([`CopycatPanelBlock.java:182-187`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/decoration/copycat/CopycatPanelBlock.java#L182-L187), [`CopycatStepBlock.java:169-175`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/decoration/copycat/CopycatStepBlock.java#L169-L175)). sunrise-org/sunrise#8325.
  The connected glass, panes, encased cogwheels, metal ladders and metal scaffolding are declared with the rules (sunrise-org/sunrise#5080)
- **A connected-texture table tile that keeps the face's own sprite, and a join that tests a neighbour's property
  against a fixed value** (a table's `tiles` are sheet indices only: `-1`, `null` and a name are refused by the rule
  loader as not a `u16`; a `connect` entry's `same` compares a neighbour's property with the block's own, so none
  asks for a value): a straight brass tunnel's top keeps its plain sprite, as a straight tunnel with distribution
  (one connected to its row) would take the sheet where a lone one keeps its plain top, and a rule can't tell them
  apart by position (the T and cross tunnels, whose open sides' flaps give them distribution, join their row); casings join only
  their own block, as `CasingConnectivity` joins an encased neighbour only on the faces its state makes valid (a
  plain casing testing its neighbour's `axis`). Redrawing such a face from mod code doesn't fit either:
  `add_section_geometry` quads are shaded only by the colour and light the mod gives them, and
  `set_block_extra_models` adds models beside the block's own. Create uses: Create's own `ConnectedTextureBehaviour`, calling
  `BlockState.getAppearance`
  ([`ConnectedTextureBehaviour.java:79`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/block/connected/ConnectedTextureBehaviour.java#L79)),
  `BrassTunnelCTBehaviour.getDataType`.
  sunrise-org/sunrise#1106
- **A connected-texture join that tests a neighbour's sound type**: a copper roof joins a neighbour level with it
  only when the neighbour sounds as copper, so the rules name the vanilla and Create blocks that do
  (`tools/create-data/src/copper_sounds.json`), and another mod's copper-sound block doesn't join. Checked: `connect`'s
  `height` `of` takes block ids; it takes `#tag` too, but a mod's tag is refused at load (`unknown block tag
  create:metal_scaffolding`), `#minecraft:mineable/pickaxe` likewise, and `#minecraft:stone_bricks` loads yet doesn't
  join a stone-brick neighbour; a connection group is published per position by the glue, which would have to find
  and keep every copper-sound block of every loaded chunk; an appearance is presented by the neighbour's own part,
  which another mod's block hasn't. Create uses: `RoofBlockCTBehaviour.connects` reading `other.getSoundType() !=
  SoundType.COPPER`
  ([`RoofBlockCTBehaviour.java:114`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/decoration/RoofBlockCTBehaviour.java#L114)).
  sunrise-org/sunrise#8334.
- **An appearance presented only to the face being drawn** (`Appearance::faces` names the sides of the block that
  face the drawn block, not which of its faces is drawn, nor what the drawn block is): a copycat presents no material
  to its neighbours' connected textures. Create's panel presents its material only to a face flush with its back
  (`facing.getOpposite()`), and to another panel by their facings and offset; a step only to another step. Any side
  a mask can name also joins the drawn block's other faces there, such as the front of a wall the panel sits 13 px
  behind. Create uses: `CopycatBlock.getAppearance` asking `isIgnoredConnectivitySide`
  ([`CopycatPanelBlock.java:92`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/decoration/copycat/CopycatPanelBlock.java#L92),
  [`CopycatStepBlock.java:68`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/decoration/copycat/CopycatStepBlock.java#L68)),
  read with the drawn face by `ConnectedTextureBehaviour.getCTBlockState`. sunrise-org/sunrise#5081.
- **Whether a block's face is culled (`Block.shouldRenderFace`: a neighbour's face occlusion shape, `skipRendering`
  and `hidesNeighborFace`)**: a table cloth's corners can't be culled by their neighbours as Create culls them. Each
  corner is drawn unless its side or the next one clockwise is culled, so it needs that answer for two faces. At Dev
  `814d486` no read gives it: section geometry's `BlockAndTintGetter` gives only states, fluids, light, shade and
  tints; `BlockStates` has no face occlusion shape; `ClientHost::set_block_extra_models` culls a quad only by its own
  cull side. So the server estimates the culled sides when a cloth is placed or a neighbour changes (beside another
  cloth or a carpet, or a block that occludes, as far as it is told, with a full lowest pixel; `section_visibility` reads states, not shapes), keeps them as `Cull` in the cloth's block entity
  data and update tag, and the block entity draws the corners (`create:part_table_cloth_<kind>`, `decor/cloth.rs`).
  Create uses: `TableClothModel` adding the corner partials' quads, with their UVs moved onto the cloth's own sprite,
  to each side's quads of the baked model, culled by `Block.shouldRenderFace` in `gatherModelData` against the
  cloth's one-pixel occlusion shape (`AllShapes.TABLE_CLOTH_OCCLUSION`)
  ([`TableClothModel.java:92`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/tableCloth/TableClothModel.java#L92), [`TableClothModel.java:104`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/logistics/tableCloth/TableClothModel.java#L104)). sunrise-org/sunrise#8324.
- **A fluid's still sprite and tint, by fluid** (`IClientFluidTypeExtensions.getStillTexture`, `getTintColor`): pipes,
  spouts and mixers pour, drip and splash no particles for a fluid the port doesn't name (another mod's), since an
  `ItemParticleOption` needs the sprite's name. `FluidModel` (`register_fluid_models`) only sets sprites,
  `fluid_box` draws a stack without naming its sprite, `fluid_name` gives only the name, and
  `FluidTypeProperties` has no sprite or tint. Create uses: its fluid particle reads the stack's still texture and
  tint ([`FluidStackParticle.java:43`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/fluids/particle/FluidStackParticle.java#L43),
  [`:49`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/fluids/particle/FluidStackParticle.java#L49)). sunrise-org/sunrise#7565 (closed as done; not in Dev `814d486` yet).

- **An always-visible particle** (`Level.addAlwaysVisibleParticle`): `ClientHost::add_particle` is `ClientLevel.addParticle`,
  which goes through the ordinary camera-distance, setting and population limits, and the API has no always-visible
  variant. So a spout's drips and splash, a pipe's spray and a flint-lit blaze burner's smoke go through the same limits
  as any particle, where Create asks for the always-visible kind. Create uses:
  [`SpoutBlockEntity.java:243`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/fluids/spout/SpoutBlockEntity.java#L243),
  [`:257`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/fluids/spout/SpoutBlockEntity.java#L257),
  [`FluidFX.java:73`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/fluids/FluidFX.java#L73),
  [`LitBlazeBurnerBlock.java:94`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/processing/burner/LitBlazeBurnerBlock.java#L94). sunrise-org/sunrise#8364.

- **`minecraft:selected` by identity, and the off hand's slot in a screen**: while a linked controller is on, Create
  draws it lit in the hotbar slot of the stack in hand, and in the off hand's slot when the main hand holds no
  controller. The port's item definition asks `minecraft:selected` in `gui`, and the selected slot lights. On Dev
  `814d486` that property is true for any stack equal to the selected one: an identical controller elsewhere in the
  hotbar lights too, a different one doesn't (seen in game). Vanilla's `IsSelected` and Create's test
  (`stack == mc.player.getMainHandItem()`) compare identity. Nothing tells a draw in a screen that its stack is the
  off hand's: the special model renderer gets `display` `Gui`, no `holder` (a debug log in game) and the stack's
  item and components, so the off hand's slot stays plain. The worldshaper's light and the potato cannon's cog on their
  icons follow the same two rules. Create uses: an identity test in `ItemDisplayContext.GUI`
  ([`LinkedControllerItemRenderer.java:116-121`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/redstone/link/controller/LinkedControllerItemRenderer.java#L116-L121)). sunrise-org/sunrise#8357 (`selected` by identity), sunrise-org/sunrise#8358 (the off hand's slot).
- **Whether a snow golem wears its pumpkin, on a client** (`SnowGolem.hasPumpkin`): neither `EntityRenderState` nor any
  read of the entity tells it (Dev `814d486`), so a conductor's or keeper's cap sits on every snow golem as on a bare
  head. Create uses:
  [`TrainHatInfoReloadListener.java:52`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/trains/schedule/hat/TrainHatInfoReloadListener.java#L52). sunrise-org/sunrise#8765.
- **A block state's model in a special model layer**: `SpecialModelCollector` draws models baked with the renderer and other
  stacks, not a block state's model (Dev `814d486`). The block on a worldshaper's icon is drawn as its item, so a rail, a
  door or a flower is its flat picture there, and a block without an item (fire, water) isn't shown. Create uses:
  [`ZapperItemRenderer.java:36-49`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/equipment/zapper/ZapperItemRenderer.java#L36-L49). sunrise-org/sunrise#8766.
- **The ticks left of an item's use, on a client**: `LivingRef::item_use_remaining` is the server's. The port counts its own
  player's use from `used_item_hand`; the item on another player's sand paper bobs with the level's time instead.
  Create uses:
  [`SandPaperItemRenderer.java:50`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/equipment/sandPaper/SandPaperItemRenderer.java#L50). sunrise-org/sunrise#8767.
- **Whether a block state's model draws anything** (`BlockState.getRenderShape`, or an empty baked model, for any
  block): an addon track material's curve model block is drawn by its default state's block model, so one whose shape
  is not `MODEL` (a barrier or structure void, a chest drawn by its renderer, water) draws nothing there, and the port
  can only tell the three air blocks, which fall back to Create's own piece. At Dev `814d486` `RenderShape` is only a
  load-time declaration for a mod's own blocks, with no read for another state. Create draws each material's partial
  models (`TrackMaterial`'s `TrackModelHolder`), never a block's, so it has no such case; the docs ask for blocks with an
  ordinary, non-empty block model.

- **Items, block entities and fluids drawn from `submit_custom_geometry`**: `WorldDrawContext` draws models, lines, quads and
  text, but has none of `BlockEntityDrawContext::item`, `block_entity` and `fluid_box`, and no other hook without a block or
  an entity gives one. A schematic's ghost stands in the world with neither, so what lies on its depots and belts, the
  fluid in its tanks, a sign's text and another mod's block entities stay out of it (`BlockEntityRenderHelper` in
  `SchematicRenderer`); belts, shafts, pipes, copycats and joined textures are drawn. To ask for: a way to draw through a
  `BlockEntityDrawContext` at a place and pose in the world from that hook. Asked in sunrise-org/sunrise#8794, items in sunrise-org/sunrise#5609.
- **A block sprite's place in the atlas**: `TextureSource::AtlasSprite` binds the whole block atlas to a mod's own pipeline,
  and nothing tells where in it the sprite lies (`gui_sprite` does for the GUI atlas; a pipeline's own `PipelineTexture`
  sprite is fixed as it is registered). A schematic's ghost copies each sprite its faces show into a texture of its own
  (`atlas_sprite_pixels`, `create_dynamic_texture`), so an animated one stands still on its first frame. To ask for: a
  sprite's rectangle in the atlas, or a binding that covers the sprite alone. Asked in
  sunrise-org/sunrise#8795.
- **Holes in a block state's model drawn as instances**: `WorldDrawContext::draw_model_instances` with a
  `block_state_model` fills the clear pixels of a cut-out sprite (vanilla's ladder, leaves and iron bars, Create's fan and
  water wheel), in the instanced route and the baked one; the same blocks in the world have their holes. A schematic's
  ghost draws such states face by face instead. To ask for: the cut-out layer for those faces, as the chunk mesher picks
  it. Asked in sunrise-org/sunrise#8796.
- **Whether a section being meshed has a block, on a client**: `ChunkRef::sections_with_block` answers None on a client's
  level, and `SectionGeometryContext` and its `BlockAndTintGetter` have no palette to ask. The brackets of girders are section
  geometry, so every meshed section is walked block by block for a girder, about 65 µs each on the mesher's threads, most of
  them without one. Create does it as each girder is meshed
  ([`ConnectedGirderModel.java`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/decoration/girder/ConnectedGirderModel.java)).
  To ask for: whether the section's palette may have one of some blocks, from the geometry hook. sunrise-org/sunrise#9030.

## Blocks and world

- **A list in a feature's settings**: `register_feature_type` takes numbers, texts and flags (`DatapackFieldKind`), and Create's
  `layer_patterns` is a list of lists of blocks and tags. The port's own features carry it as JSON in a text, so its striated stones
  are laid as Create's are, but a data pack's `create:layered_ore` feature written for Create for Java isn't read
  ([`LayeredOreConfiguration.java`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/infrastructure/worldgen/LayeredOreConfiguration.java)).
  sunrise-org/sunrise#7733.
- **A mod's entity in an entity tag**: the game takes no mod's entity type into a tag of entity types, and one that isn't
  optional leaves the whole tag empty. Create puts its moving structures in `c:teleporting_not_supported`; the port's file names
  them as optional so that the tag isn't dropped, but `#c:teleporting_not_supported` doesn't hold a structure
  (`create:stationary_contraption` on Dev `814d486`). Create uses:
  [`teleporting_not_supported.json`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/generated/resources/data/c/tags/entity_type/teleporting_not_supported.json).
  sunrise-org/sunrise#9058.
- **Looking into the source in `inventory_move_item`**: while a hopper asks, `BlockEntityRef::item_slot` of the container it
  takes from answers `Unavailable`, and the event names only the item's id, not its components. So the port reads the stacks
  Create for Java left in the game's containers as their column loads, and holds no hopper back. What comes later into a
  column that is loaded (a structure or a command with Java's stacks) goes through a hopper unread, until its column loads
  again, or a player or one of Create's blocks takes it. The moved stack lent with the event, and a way to replace it, would
  do. sunrise-org/sunrise#9042 (Dev `814d486`).
- **A container's slots by a server's setting**: a block entity's slot count is given as its type is registered, once for
  the game, and a server's config is read as each world opens. Create's `vaultCapacity` (20 stacks a vault block, 1 to
  2048) makes each `ItemVaultBlockEntity`'s `ItemStackHandler` that long. The port's vaults hold 20 and the setting isn't
  offered. A slot count the block entity can set, or a server may set as a world opens, would do. sunrise-org/sunrise#8656.
- **Taking part of a slot that holds more than its stack's size**: `set_item_slot` refuses a stack over its
  `max_stack_size` (`CountExceeded`), also one smaller than what the slot already holds. A slot with 64 of a stack that
  goes to 16 (an older save, a data pack that lowered the size) can't go down to 48, so a chute, a funnel or a hopper
  takes nothing out of it and it stays full until its block is broken, which drops all of it. `ItemStackHandler
  .extractItem` takes a stack's size at a time. A write that lowers the count of the stack in the slot would do.
  sunrise-org/sunrise#8838.
- **`BlockPart::update_shape` inside a mod's own write**: the host asks the neighbours of a block that a player, a command
  or the game writes inside that `setBlock`, but those of a block the mod writes only after the mod's pass, with the
  `block_changed` notices; what the mod does next in that pass, and the block entities' walk, see the neighbours' old
  shape. A chain drive set down beside a running chain looked for its source in between and stood still, so the glue
  shapes Create's chain drives itself after each write of its own (`chain_drives::write`). Other blocks' shapes come late
  but right. Create uses: vanilla `Level.setBlock`, which runs `updateNeighbourShapes` before it returns, into
  `ChainDriveBlock.updateShape` ([`ChainDriveBlock.java:84`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/kinetics/chainDrive/ChainDriveBlock.java#L84)). sunrise#8350.
- **Answering a neighbour's change in place of the template**: `neighbor_changed` tells of it, but a block with a vanilla
  template still does what the template does. One half of a double sliding door whose own signal goes is shut by the iron door's
  template, with its sound, though the other half still has a signal; the port opens it again in the level's next turn. Create
  never shuts it. A `BlockPart` hook that takes the change (as `use_without_item` takes a click) would do. Create uses:
  `SlidingDoorBlock.neighborChanged`, `isDoorPowered`. sunrise-org/sunrise#8631.
- **Breaking other blocks as one is removed**: the hooks of a removal (`BlockPart::affect_neighbors_after_removal`,
  `pre_remove_side_effects`, `block_changed`) read the level and can't write it, so the rest of a broken rope goes
  when the level's turn begins. A function that takes a pulley or a rope away and puts pulley and rope back in the
  same tick loses the ropes it wrote over themselves: such a write changes nothing, so nobody hears of it. In Create
  they went at once and are put back by those writes. Create uses: `Level.destroyBlock` from `onRemove`
  ([`PulleyBlock.java:52`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/pulley/PulleyBlock.java#L52)).
  sunrise#5286.
- **A write to another level as the world is saved**: `world_save_start` runs in one level, and a write to any other is
  refused. A bearing, piston, pulley or elevator that goes while it moves has its structure put back at its level's next
  turn, or in a save before it. In a level the server isn't in, what a gone block held drops after that save, and the structure waits on after it, kept in its
  column's record on disk (`chunk_data_save`), and goes back once that column is loaded again. A gantry moving in any level but the one in
  place at the save or stop is saved as it was when its start's column last went, if that column isn't loaded: its data is
  a chunk attachment, which reaches only the level in place. Create uses: `BlockEntity.remove`, which puts it back inside the
  removing write ([`MechanicalBearingBlockEntity.java:70`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/bearing/MechanicalBearingBlockEntity.java#L70)).
  sunrise#8413.
- **A rail block's velocity edit inside the minecart rail step, with the cart's speed cap**: a controller rail sets the
  cart's speed outside the rail step: `minecart_pass` is delivered after the cart's batch has ticked, and
  `minecart_max_speed` is `getMaxSpeed`, not the rail's cap. Create uses: overrides `onMinecartPass`, reading
  `AbstractMinecart.getMaxSpeedWithRail` ([`ControllerRailBlock.java:144`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/redstone/rail/ControllerRailBlock.java#L144)). sunrise-org/sunrise#5075
- **A map decoration's name label** (`MapDecoration` from `map_decorations` is a sprite, a position, a rotation and
  `shown_on_frame`, with no text; a registered `MapDecorationType` has none either): a station marker
  shows its icon but not the station's name under it. Create passes `Optional.of(marker.getName())` to its
  `MapDecoration` ([`MapItemSavedDataMixin.java:103`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/mixin/MapItemSavedDataMixin.java#L103)). sunrise-org/sunrise#8329.
- **A map's count of tracked decorations** (`MapItemSavedData.isTrackedCountOverLimit`): `MapState` from
  `visit_map_data` says "The markers (players, banners, frames) are not part of it", so only the port's own station
  markers can be counted against the 256 limit, and a mod decoration type never counts toward `trackCount`
  (`map_decoration_types` notes); a map could hold more than 256 tracked decorations in total. Create's
  mixin counts every decoration whose type tracks, banners included
  ([`MapItemSavedDataMixin.java:154`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/foundation/mixin/MapItemSavedDataMixin.java#L154)). sunrise-org/sunrise#8329.

- **A mod adding entries to another namespace's tags**: `cargo sunrise-mod check` refuses a mod's
  `data/<other namespace>/tags/...` ("a mod adds files in its own namespaces ..., to vanilla and convention (c,
  neoforge) tags"), and listing the other namespace in the mod's `namespaces` passes the check but the game won't start
  ("mod apiprobe claims namespace create, which is the primary namespace of mod create"); only a world or server
  datapack can. In Java any mod's data adds to any tag (tags merge across data packs). For Create this mattered for
  `#create:contraption_controlled`, the contraption controls' filter
  ([`ContraptionControlsBlockEntity.java:56`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/actors/contraptionControls/ContraptionControlsBlockEntity.java#L56)),
  which `create::api::contraptions::controlled` now covers without the tag (PR #831). sunrise-org/sunrise#8321.
- **Whether a block is solid whatever its shape** (`Properties.forceSolidOn`, `forceSolidOff`): a block declaration
  can't say it, so a thin block isn't solid and item frames and running water treat it differently than in Create. The
  schematic table keeps its wide shape for all but players, or the frames on it would fall off
  ([`AllBlocks.java:361`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/AllBlocks.java#L361)).
  Shafts, tracks, gantry shafts, nixie tubes, placards and others are declared so too. sunrise-org/sunrise#5285.
- **A block entity in some of a block's states only**: a block entity type's `blocks` are whole blocks
  (`BlockEntityTypeBuilder` has `blocks`, `transform` and `ticker_when`), so an empty blaze burner (`blaze=none`) has
  the `create:kinetic` block entity. The engine keeps no burner for one placed so and reads none of its data, as Create
  does, but `/data get block` shows that block entity's data, and the keys a `/setblock ...[blaze=none]{...}` gave it stay
  there until it is next saved. Create returns no block entity for it
  ([`BlazeBurnerBlock.java:114`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/processing/burner/BlazeBurnerBlock.java#L114)),
  so the command answers that it is not a block entity. sunrise-org/sunrise#8322.
- **Tags of recipe serializers**: `registry_tag("minecraft:recipe_serializer", ..)` answers `Unavailable`, on Dev `814d486`.
  `create:automation_ignore` is such a tag, so the port reads the data packs' tag files itself (`resource_stack`) and
  tells clients (`glue/processing/automation.rs`). To ask for: that registry among those `registry_tag` serves, on both
  sides. sunrise-org/sunrise#8621.
- **Another id for a block entity type**: a block has one type of its own, and the game drops saved data under an id it
  doesn't know. Create has a type for each kind of block (`create:flap_display`), the port one for all. Display boards go
  from one to the other (`own_boards` in `glue/kinetics.rs`: a second type let onto the block, its data handed over); what
  Create saved for its other blocks is still dropped. To ask for: an alias on the type, as
  `.aliases(&["create:flap_display"])`. sunrise-org/sunrise#1209; what is lost meanwhile is #1493.
- **A removal's effects where the same block stands again in the same tick**: a level's tick shows one write per cell,
  and where a block was broken and the same block placed (in any state, with a new block entity) the host runs no
  `pre_remove_side_effects` (Dev `814d486`: a chest broken and set again lost its
  items, and so did one copper chest where another is set). A structure landing on a block of its own kind does that. The port drops what is in the old one's slots or, for the game's own blocks, its saved
  data (`contraptions/landed_on.rs`). It does so for every block of the game's and Create's a structure lands on, as a
  second structure landing in the cell in the same tick hides the first one's block from the host too. Still lost: a
  furnace's stored experience, what another mod's block entity without slots would drop, and what one with slots held
  if two structures landed on it in one tick; and an item whose mod was removed (it can't be read, see "Carrying an item
  whose mod was removed") where a block lands on one of its own kind: the port leaves it in the old block for the host to
  drop, which the host only does where another kind of block stands at the tick's end. A block entity's
  `set_keep_contents(true)` can't be read back either, so another mod's block that keeps its slots from dropping drops them here. Create uses: `world.destroyBlock` before `world.setBlock`
  ([`Contraption.java:1148`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/Contraption.java#L1148)). sunrise-org/sunrise#8349.
- **A decorated pot's block entity**: `block_entity` answers `None` at a standing `minecraft:decorated_pot` (Dev `814d486`; 12
  other vanilla kinds tried in the same cell, chest to banner, answer with theirs, and `/data get block` shows the pot's). The
  pot's item is reached through the `ITEMS` capability, so a structure carries that. Its sherds are not reached, so a pot
  that rode lands plain, and drops as a plain one. Create carries the whole block entity
  ([`Contraption.java:707`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/contraptions/Contraption.java#L707)).
  Asked in sunrise-org/sunrise#8519.
- **What a block entity held when a command sets another block over it**: `/setblock` and `/fill` skip
  `pre_remove_side_effects`, and at `block_changed` the old block entity is gone already (Dev `814d486`: its handle and
  data read as nothing). Create's crafter, ejector and deployer are no `Clearable`, or clear their filter only, so they
  drop the rest as they go. The port drops what its own engine keeps of it (a crafter's grid and cover, a deployer's
  held and leftover items, an ejector's stacks in flight). What lies in the host's slots is lost: a crafter's own item,
  an ejector's resting stack and a deployer's overflow. A station's schedules drop as the port last saw them in its slot
  (`trains/conductor.rs`), which it hears of with every change, also a part taken out. The old block entity lent to `block_changed`, or a removal
  event that tells the side effects are skipped, would close this. Nearest request: sunrise-org/sunrise#8349.
- **What a block holds in the moment its chunk comes in**: a chunk is in its level before `block_entity_load_additional` and
  `chunk_load` tell of it, and what runs in between can change its blocks: commands queued after the last tick's end, and
  the tick's functions (Dev `814d486`, by a log of the order). The port reads the chunk itself: as the tick starts, before a
  player's command and as a block breaks (`entity_data::arrive`). Still lost: what a block held, or the structure it moved, that a command of the
  server's console sets another over in that moment, as no hook comes before it and the old block entity is gone by
  `block_changed`. A chunk told of as it enters its level, or the old block entity lent to `block_changed` (above), would
  close this. Asked for in sunrise-org/sunrise#8427.
- **When a chunk was last written** (`LastUpdate` in its file): nothing says so as it loads. `structures.nbt` is told from an
  outdated one by the world's time. A world opened with a version of the port before 0.2.8, and killed there before its first
  save, has newer chunks with the same time, so a block set down in that session can go back to what it was.
  sunrise-org/sunrise#8576.
- **`/clone` asks no `save_additional`**: it copies the data the game itself holds for a block entity, without what the
  mod's `block_entity_save_additional` adds (Dev `814d486`). So the port also writes every block entity's fields into the
  game's data whenever they change (`entity_data::keep_copy`), at some 2 µs a tick for each working machine. What only
  counts on as a machine works costs no write (`Subsystem::steady`), so a copy can have it as it last was: where items
  are on a belt, a chute or a chain conveyor, a machine's timer, a burner's fuel to 100 ticks. sunrise-org/sunrise#8339.
- **What another mod adds to a block entity as it is saved**: `BlockEntityRef::data` doesn't ask `block_entity_save_additional`
  (Dev `814d486`, tried with a block that counts). An addon's block that keeps something only there loses it whenever a
  structure sets it down, and when `structures.nbt` puts it back after a crash: the field is gone, or as it was when its chunk
  loaded. Until then an addon has to write such fields into the game's data as they change, as the port does for its own.
  sunrise-org/sunrise#8574.
- **Whether a change is `/clone`'s**: it empties what it replaces (`Clearable.tryClear`), but unlike `/setblock` and `/fill`
  it tells `block_changed` plain flags (3: no `SKIP_BLOCK_ENTITY_SIDE_EFFECTS`) and runs no `pre_remove_side_effects`
  (Dev `814d486`, by a log of both). So it looks like a break whose side effects never come. The port drops what its engine
  kept: right for a deployer, crafter or ejector, but an arm's stack, a drain's item, a belt's items and the filters of
  `Clearable` blocks, which Create empties there, drop as well. Nothing is lost or doubled. The flags of the write that
  skips the side effects would close this. Asked for in sunrise-org/sunrise#8426.
- **`/clone` over a block of the same state notifies of no change**: only the new block entity's `load_additional` comes
  (Dev `814d486`). The port sees by its new `BlockEntityRef` that the old one is gone (`entity_data::attached`).
  sunrise-org/sunrise#8354.
- **Whether a mod block's face is sturdy** (`BlockState.isFaceSturdy`): on Dev `814d486` `block_face_sturdy` and everything
  of the game's own take the vanilla block a mod's block is declared from, whatever its `shapes` and `collision_shapes`.
  For a mod's block the port asks its shape instead (`glue::faces`), and no mob spawns on a block whose top is never full
  (`spawn_rule`, set by `create-data`). Still wrong is what vanilla's blocks do there: a torch, lever, button, rail,
  repeater or redstone dust stands on a depot or track as on a full block, and mobs spawn on a block whose top is full in some states only, such as a deployer. sunrise-org/sunrise#8920, merged after this build, answers by
  the declared shape and adds `support_shapes`, for girders (a pole beside the collision) and fluid tanks (a full block);
  with a build that has it `glue::faces` can go.
  Create uses: vanilla's `getBlockSupportShape`, the collision shape unless overridden
  ([`GirderBlock.java:95`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/decoration/girder/GirderBlock.java#L95)). sunrise-org/sunrise#5518.

- **Whether a state occludes** (`BlockState.canOcclude`): only `is_solid_render`, a full cube, is told; `can_occlude` is in
  face rules alone. A moving seat puts its rider off over a block that occludes (`SeatMovementBehaviour.visitNewPosition`), so
  the port names the game's and Create's own that fill no cube (`seat::occludes`). At another mod's such block the rider
  stays on, unless one of the game's tags for them (slabs, stairs, walls, fences) has it. sunrise-org/sunrise#8673.

- **Carrying an item whose mod was removed**: `BlockEntityRef::item_slot` answers `StackRejected` for one, and there is
  no way to move it as it is, while a write erases it. The port leaves it in its slot, so a basin, a millstone, or a chute
  that holds one waits until it is taken out, and a moving structure can't take it along. An opaque stack
  that can only be moved, stored and dropped would do. sunrise-org/sunrise#8473.
- **Another mod's fluid handler while a block is placed**: in `BlockPart::state_for_placement` a level answers
  `has_item_capability` but nothing for fluids. A smart observer or threshold switch set down beside a tank of another
  mod turns to it a moment later (`place_detectors`), once the server may ask; beside items, and all of Create's own, it
  is right at once. A `has_fluid_capability` beside the item one would do (sunrise-org/sunrise#8613). Create uses: `Level.getCapability` in
  `SmartObserverBlock.getStateForPlacement` ([`SmartObserverBlock.java:68`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/redstone/smartObserver/SmartObserverBlock.java#L68)).
- **An item component clients aren't sent whole**: a package's contents are only needed on the server, but every component goes to
  clients as it is. A client told of an item with more than about 2 MB of data is disconnected (`container_set_content` fails to
  decode), and a package of nine shulker boxes of written books has more. `ComponentType` has no say in what is sent: one
  of the port's own with about 3 MB disconnected a player who opened its chest, as the same data in `minecraft:custom_data`
  does (seen on Dev `814d486`). The port keeps such a package out of the hand and says why. A chest or an inventory that has one still
  disconnects. A component clients aren't sent, that
  a creative client can't take off either, would do. sunrise-org/sunrise#1243
- **A mod's tests asking the parts of a block**: `dispatch_use_item_on` and the other calls for a block's parts answer
  nothing until the blocks' definitions are published (`resolve_block_keys`), and the type it takes (`BlockDefinition`)
  is in no crate a mod can name: with the SDK's runtime crate as a dev-dependency, `cargo sunrise-mod run --with` no longer
  builds the mod for another one. The port's tests read from `prepare_parts`' refusal which parts are attached, and call their
  functions themselves. Needed: a call beside `part_tests::install_parts_fixture` that publishes blocks by name and state count.
  sunrise-org/sunrise#9045.

## Commands

- **Capitals in a command's words**: a usage's literal words may only be lowercase letters, digits, `_` and `-` (`Command`'s
  documentation, Dev `814d486`). Create has `removeAll`, `skipBlocks` and `replaceInCommandBlocks`. The port reads each as an argument
  that takes one word, so they work and are suggested, but a wrong word there is refused as an argument and the syntax shown names the
  argument. Capitals in literal words would do. Create uses:
  [`CouplingCommand.java:158`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/infrastructure/command/CouplingCommand.java#L158).
  sunrise-org/sunrise#4585

## Client

- **The recipe viewer's "+" on a mod's own menu**: the builtin JEI shows none there and never asks the menu's
  `menu_transfer` part, though `transfer_recipe_id` reaches it (Dev `814d486`). So a Crafting Blueprint takes a known
  recipe from a viewer that calls that, not from the builtin one. Create uses: a JEI transfer handler
  ([`BlueprintTransferHandler.java:48`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/compat/jei/BlueprintTransferHandler.java#L48)). sunrise-org/sunrise#8647.
- **Matching a crafting grid on a client** (`RecipeManager.getRecipeFor`): only the server can. A blueprint's overlay
  asks it when another section is looked at and every ten ticks, so what it shows comes a round trip late. Create uses:
  `BlueprintOverlayRenderer.rebuild` on the client
  ([`BlueprintOverlayRenderer.java:263`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/equipment/blueprint/BlueprintOverlayRenderer.java#L263)). sunrise-org/sunrise#8648.
- **Keeping an item out of the creative search**: the search lists every mod item that is in no tab's search list, after
  all others, and `build_creative_mode_tab_contents` never sees them: the search tab's own two lists don't hold them,
  and one put only in a tab's `Parent` list, in the hotbar's or in the inventory tab's still comes up (tried on Dev
  `814d486`). So the search shows what Create keeps out of it: `create:schematic`, the encased shafts and cogwheels, the
  half-made items, the crushed ores of metals no mod adds, and the dyed sails that are declared only for old worlds
  (#1190). Neither an item's nor a tab's declaration has a field for it. A flag in the item's, or the search tab's hook given the final list, would do. Create uses:
  `makeExclusionPredicate`
  ([`AllCreativeModeTabs.java`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/AllCreativeModeTabs.java)).
  Asked in sunrise-org/sunrise#1145.

- **A machine's graphics adapter, driver/backend and graphics mode, and its memory and CPU**: nothing in the API
  names the GPU, renderer or backend version, reads vanilla's graphics mode, the process's used and total memory, or
  the CPU model and frequency (`ClientGraphicsOptions` has no graphics mode, `render_capabilities` gives only device
  features and limits), so `/create debuginfo` has no Graphics section and its System Information has no
  `Memory`, `Total Memory` or `CPU` lines. Create uses: `GlUtil.getRenderer` / `getOpenGLVersion`, Flywheel's backend,
  the graphics mode option, `Runtime`'s memory and `SystemReport`'s processor entries
  ([`DebugInformation.java:71-109`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/infrastructure/debugInfo/DebugInformation.java#L71-L109),
  [`DebugInformation.java:96-103`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/infrastructure/debugInfo/DebugInformation.java#L96-L103)). sunrise-org/sunrise#8332.
- **Sending a player's inventory slot again when the server's stack did not change**: a client that used up an item the
  server kept goes on showing the smaller count until that slot changes on the server.
  `PlayerRef::set_inventory_slot` is sent with the tick's sync, which sends a slot only when the server's stack differs
  from the one it last sent: writing the same stack again leaves the client's count as it is, another count corrects it
  (tried with `/item replace` on Dev `814d486`, 14 shown for 16). A click refused by `spawn-protection` leaves it wrong
  for the game's own blocks too (stone on stone: 15 shown, 16 held), and no hook tells the port of that refusal. The
  port's clients answer Create's clicks themselves, so only a block the client places and the server refuses is left,
  and what looks like the same: another player's block was in that cell first (two clients, 8 of 8 times without any mod).
  sunrise-org/sunrise#8356.
- **Whether an entity stands in a block's way, on a client**: `LevelRef::is_unobstructed` answers `Unavailable` on every
  client. The server refuses a track joined onto a cell somebody stands in, but the preview before the click still says
  "Can Connect". Create uses: `BlockItem.getPlacementState` on both sides
  ([`TrackPlacement.java:624`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/trains/track/TrackPlacement.java#L624)).
  sunrise-org/sunrise#8602.
- **Room for a payload's main-thread work on a client**: a client whose queue is full is disconnected (`payload create:net refused:
  Backpressure`), and a receiver can neither ask for room, wait for it nor drop the payload. 32 trains of 40,000 blocks sent to a joining
  player in one tick did it. The port spreads large sends over ticks, at a guessed rate; another server's flood still ends the
  connection. Asked in [sunrise#8558](https://github.com/sunrise-org/sunrise/issues/8558).
- **A double click on a mod's screen**: `ScreenMouseButtonPressedPreEvent::double_click` stays false when a mod took the press before,
  though its docs say such a press counts (seen with two clicks 10 to 150 ms apart; the chat box gets it). The port times the presses
  itself. sunrise-org/sunrise#9100.
- **The title's panorama behind a mod's own screen**: nothing draws it. Create's settings, opened from the main menu, stand on
  it ([`ConfigScreen.java`](https://github.com/Creators-of-Create/Ponder/blob/43a97d70d04de90896d42939a4306aab88c3a185/common/src/main/java/net/createmod/catnip/config/ui/ConfigScreen.java)); the port's stand on a plain
  dark ground. To ask for: a call that draws it, as `screen_transparent_background` has the blur.
  sunrise-org/sunrise#8670.
- **An item or block model in one colour in the GUI**: `item_tinted` multiplies the item's own colours, and `GuiCanvas` draws
  no model otherwise. The settings' screen has cogwheels as shadows behind it (`ConfigScreen.renderCog`), which the port draws
  as gears of its own shapes. To ask for: a model or item drawn in a flat colour.
  sunrise-org/sunrise#8671.
- **An item with a lot of data drawn in the GUI**: `item_stack` costs about 100 ms a frame for a banner of 100 KB (Dev `814d486`), though
  the same stack is drawn each frame. The schematicannon's screen shows the item it waits for, so it falls to 9 frames a second.
  To ask for: a stack made ready once and drawn from that, or a cost that doesn't grow with data the item's model doesn't read.
  sunrise-org/sunrise#8840.
  Create uses: `GuiGameElement.of(be.missingItem)` in
  [`SchematicannonScreen.java`](https://github.com/Creators-of-Create/Create/blob/b62e837acab5e2ceeb7bfd0c9fd551c64b52dd18/src/main/java/com/simibubi/create/content/schematics/cannon/SchematicannonScreen.java).
- **Writing a config file**: `register_config` reads a file and tells of a change, and has no call to write one (the mod settings
  have, for their own store). The settings' screen writes the files itself, beside and then renamed over, and the game finds the
  change on its next look. It works; a call that writes the text and answers once it is in force would keep mods out of the
  file system. sunrise-org/sunrise#5967.
- **A mod screen that pauses the game**: `mod_screen_open` doesn't (its docs say so), where Java's `Screen.isPauseScreen` does. The
  settings opened over the pause menu keep it paused, as a mod can stop the unpausing (`client_pause_change_pre`);
  opened by `/create overlay` they don't pause, nor does Ponder (`PonderUI.isPauseScreen`), so a player can be hurt while
  reading. To ask for: a choice in the call. sunrise-org/sunrise#8672.
- **What a player reads whose version of the mod doesn't fit the server's**: Sunrise refuses them with `incompatible payload create:net
  (Play): Version`, and a mod can neither change the text nor add to it. To ask for: a text of the mod's own, or a plain one that
  names the mod and both versions. sunrise-org/sunrise#8353.

More general mod-API gaps from a parity audit are tracked in sunrise-org/sunrise#3938.
