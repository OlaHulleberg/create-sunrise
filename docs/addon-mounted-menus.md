# Mounted menus for addon containers (`create::api::mounted_menus`)

Lets an addon container block registered with
[`create::api::contraptions::register_simple_storage`](addon-contraptions.md) open its own menu
when clicked on a moving structure instead of Create's generic chest or dispenser menu.

```rust
use create::api::contraptions as moving;
use create::api::mounted_menus::{self, MenuSound, MenuSpec};
use mod_api::{Registrar, Text};

moving::register_simple_storage(r, "mymod:crate")?;
let mut menu = MenuSpec::new("mymod:crate_menu").with_title(Text::translate(
    "block.mymod.crate",
    Vec::new(),
));
menu.opening_sound = Some(MenuSound::new("minecraft:block.barrel.open", 0.75, 1.0));
menu.closing_sound = Some(MenuSound::new("minecraft:block.wooden_trapdoor.close", 0.5, 1.0));
mounted_menus::register_mounted_menu(r, "mymod:crate", menu)?;
```

The menu type `mymod:crate_menu` is the addon's own content menu type: declare it in
`data/<namespace>/sunrise/menu/<name>.json` with its slots, add a client screen with
`Registrar::register_menu_screen`, and attach any `MenuPart` hooks it needs. The menu type's
first container slots are backed by the clicked block's carried storage; slots past the
storage stay the addon's own (`menu_clicked`, `menu_button`, and the other mod menu hooks).

## Registration

`register_mounted_menu(r, block, MenuSpec)` registers the menu for `block`, replacing any earlier
registration for it. Call it from `Hooks::register` on both sides beside
`register_simple_storage` for the same block. `r` is asked nothing; it marks the call as
registration's.

`MenuSpec::new(menu)` creates a spec with:

| Field | Meaning | Default |
|---|---|---|
| `menu` | Content menu type id (`mymod:crate_menu`) | from `new` |
| `title` | Title sent to the client, set with `with_title(title)` or by assigning `Some(text)` | `None`: Create's `create.contraptions.moving_container` translation with the block's name, as `MountedItemStorage.getMenuName` |
| `extra` | Opening bytes available only while the client screen factory builds (`MenuScreenOpen::extra`) | empty |
| `data` | Initial values for the menu type's declared live data slots (`ModMenuOpen::data`) | empty; must match the menu's `data_slots` |
| `opening_sound` | Sound played when the menu opens; `None` is silent | `Some(MenuSound::new("minecraft:block.barrel.open", 0.75, 1.0))`, `MountedItemStorage.playOpeningSound` |
| `closing_sound` | Sound played when the menu closes; `None` is silent | `None`, `MountedItemStorage.playClosingSound` |

The block id must be a namespaced id outside `create:` and `minecraft:`, the menu type must be a
namespaced id, and any sound id must be a namespaced id; otherwise registration returns
`MountedMenuError` (`InvalidId`, `ReservedNamespace`, `InvalidMenu`, or `InvalidSound`).

## Opening and backing

On the server a click on the moving block first checks the block's own moving interaction, then
its mounted storage path; a registered mounted menu is tried before the generic Create menus and
opens whatever the block's slot count, including 27 or 54 slots. The block must also be a simple
mounted storage (`register_simple_storage`). Create opens the content
menu type with `PlayerRef::open_mod_menu` and `ModMenuOpen::new(key, title)`, applies `spec.extra`
and `spec.data`, plays `opening_sound` at the block's current world centre, and backs the menu's
first slots with `MenuSlotPlace::EntityItems` on the structure's carrier entity. The addon does
not need to call `open_mod_menu` or `back_slots` itself.

The menu type must declare at least as many container slots as the clicked block carries. If it
declares fewer, `MenuRef::back_slots` refuses and the menu closes without staying open. Slots
from the storage count on are the mod's own: they are not backed by carried items, and clicks on
them reach the menu type's `MenuPart` hooks. The menu's slots are in the order of the clicked
block's carried slots, as the structure exposes them through `ENTITY_ITEMS`.

The menu opens only for the clicked block's carried slots. Combining several blocks' slots into
one handler (as Create's `ChestMountedStorage.getHandlerForMenu` does for a double chest, or a
multiblock container) is not exposed; double chests, barrels, shulker boxes, dispensers and
droppers keep Create's built-in menus (`create:moving_container_3`, `create:moving_container_6`,
`create:moving_container_3x3`).

## Reach, changes and closing

The menu is `MountedItemStorage.isMenuValid`: it stays open while the structure exists and the
player is less than 8 blocks from the clicked block's centre (the block's offset on the
structure, transformed to the world). On each server tick Create checks this and closes the menu
when the structure is gone or the player is further away, and checks the carried stacks against
what the menu last showed; when actors or another player change them it calls `back_slots` again
with the same places so the menu resyncs. `closing_sound` plays once when the menu closes,
whether by the player, reach, a replaced menu, or the structure going away.

The title, opening/closing sounds and reach are per registration; a custom `isMenuValid`
predicate, custom `getHandlerForMenu` composition and mounted fluid storage are not exposed.
Create's toolbox, vault and depot still refuse the click as they do in Java. Addon containers
only need the simple mounted storage path: their block entity exposes an unsided `ITEMS` handler
that allows exact extraction and reinsertion, and their stacks join the structure's shared
inventory and may be used while moving.
