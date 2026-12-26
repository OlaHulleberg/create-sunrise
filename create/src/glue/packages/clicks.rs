//! A package under the local player's clicks. A punch makes the client wait before its next
//! swing (`PackageClientInteractionHandler`), so a held click doesn't mine the block behind
//! it. A pick gives the package's box (`PackageEntity.getPickedResult`): the client sends the
//! package and the server picks its box as vanilla picks an entity's item (`create_engine::pick`).

use super::entity;
use crate::glue::keys;
use crate::glue::net;
use crate::platform::{
    ClientHost, CrosshairTarget, EntityReach, EntityRef, Flow, HostTransaction as _,
    InteractionKey, InteractionKeyMappingTriggeredEvent, ItemStack, MenuSlotBacking, PlayerRef,
    ServerHost,
};
use create_engine::package_entity::MissTime;
use create_engine::pick::{self as picked, Pick, Slot};
use std::cell::Cell;

pub(super) const PICK: &str = "create:package_pick";

thread_local! {
    static MISS: Cell<MissTime> = Cell::new(MissTime::default());
}

/// `onPlayerPunchPackage`: the local player attacks a package.
pub(super) fn attack_target(host: &dyn ClientHost, targets: &[EntityRef]) {
    if targets.iter().any(|e| entity::is_package(host, *e)) {
        MISS.with(|m| {
            let mut t = m.get();
            t.punched();
            m.set(t);
        });
    }
}

/// `Minecraft.tick`'s count down of `missTime`, and `continueAttack(false)`'s reset.
pub(super) fn client_tick(host: &dyn ClientHost) {
    let down = keys::down(host, "key.attack");
    MISS.with(|m| {
        let mut t = m.get();
        t.tick(down);
        m.set(t);
    });
}

pub(super) fn client_reset() {
    MISS.with(|m| m.set(MissTime::default()));
}

pub(super) fn interaction_key(
    host: &mut dyn ClientHost,
    event: &mut InteractionKeyMappingTriggeredEvent,
) -> Flow {
    match event.key {
        InteractionKey::Attack if MISS.with(Cell::get).waiting() => {
            event.swing_hand = false;
            Flow::Cancel
        }
        InteractionKey::PickBlock => {
            let Some(CrosshairTarget::Entity { entity: e, .. }) = host.crosshair_target() else {
                return Flow::Continue;
            };
            if !entity::is_package(&*host, e) {
                return Flow::Continue;
            }
            net::send_to_server(host, PICK, &e.id().to_le_bytes());
            Flow::Cancel
        }
        _ => Flow::Continue,
    }
}

/// `handlePickItemFromEntity` for a package: in reach, its box goes to the hotbar.
pub(super) fn client_message(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Ok(id) = <[u8; 4]>::try_from(data).map(u32::from_le_bytes) else {
        return;
    };
    let Some(level) = player.level(&*host) else {
        return;
    };
    let e = EntityRef::new(level.epoch(), id);
    if !entity::is_package(&*host, e)
        || player.within_entity_reach(&*host, e, EntityReach::Interact) != Some(true)
    {
        return;
    }
    let Some(stack) = entity::box_of(host, e) else {
        return;
    };
    if entity::too_big(&*host, &stack) {
        entity::tell_too_big(host, player);
        return;
    }
    pick(host, player, stack);
}

/// A picked `stack` goes to `player`'s hand: out of a toolbox near by, else as vanilla does it.
pub(crate) fn pick(host: &mut dyn ServerHost, player: PlayerRef, stack: ItemStack) {
    if !crate::glue::processing::toolbelt::pick_from_toolboxes(host, player, &stack) {
        try_pick(host, player, stack);
    }
}

/// `ServerGamePacketListenerImpl.tryPickItem`. The main inventory is read through the player's
/// inventory menu, which tells an empty slot from one it can't read; an unread slot is never
/// written, and the writes of a swap or an add stand together or not at all.
fn try_pick(host: &mut dyn ServerHost, player: PlayerRef, stack: ItemStack) {
    let Some(stacks) = main_inventory(&*host, player) else {
        return;
    };
    let slots: Vec<Slot> = stacks
        .iter()
        .map(|s| match s {
            None => Slot::OPAQUE,
            Some(None) => Slot {
                empty: true,
                ..Slot::default()
            },
            Some(Some(s)) => Slot {
                empty: false,
                matches: s.is_stackable_with(&stack),
                kept: crate::glue::items::filters::enchanted(&*host, s),
                opaque: false,
            },
        })
        .collect();
    let owned = |i: usize| stacks[i].clone().flatten();
    let selected = player.selected_slot(&*host).unwrap_or(0);
    let infinite = player.has_infinite_materials(&*host) == Some(true);
    let (into, writes) = match picked::pick(&slots, selected, infinite) {
        Pick::Select(i) => {
            player.set_selected_slot(host, i);
            return;
        }
        Pick::Swap { from, into } => (into, vec![(into, owned(from)), (from, owned(into))]),
        Pick::Add { into, displaced } => (
            into,
            displaced
                .map(|free| (free, owned(into)))
                .into_iter()
                .chain([(into, Some(stack))])
                .collect::<Vec<_>>(),
        ),
        Pick::Nothing => return,
    };
    let written = host.transaction(|host, _| {
        for (slot, s) in writes {
            player.set_inventory_slot(host, slot as u32, s)?;
        }
        Ok::<_, crate::platform::PlayerDataRefusal>(())
    });
    if written.is_ok() {
        player.set_selected_slot(host, into);
    }
}

/// The main inventory by `Inventory` index from the player's menu slots that show it: `None` for
/// a slot the menu can't read or doesn't show, `Some(None)` for an empty one.
fn main_inventory(
    host: &dyn ServerHost,
    player: PlayerRef,
) -> Option<Vec<Option<Option<ItemStack>>>> {
    let menu = player.container_menu(host)?;
    let mut main = vec![None; picked::MAIN];
    for i in 0..menu.slot_count(host)? {
        if let Some(MenuSlotBacking::Player(at)) = menu.slot_backing(host, i)
            && let Some(slot) = main.get_mut(at)
        {
            *slot = menu.slot(host, i);
        }
    }
    Some(main)
}
