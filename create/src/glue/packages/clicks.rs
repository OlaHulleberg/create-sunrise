//! A package under the local player's clicks. A punch makes the client wait before its next
//! swing (`PackageClientInteractionHandler`), so a held click doesn't mine the block behind
//! it. A pick gives the package's box (`PackageEntity.getPickedResult`): the client sends the
//! package and the server picks its box as vanilla picks an entity's item (`create_engine::pick`).

use super::entity;
use crate::glue::keys;
use crate::glue::net;
use crate::platform::{
    ClientHost, CrosshairTarget, EntityReach, EntityRef, Flow, InteractionKey,
    InteractionKeyMappingTriggeredEvent, ItemStack, PlayerRef, ServerHost,
};
use create_engine::package_entity::MissTime;
use create_engine::pick::{self, Pick, Slot};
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
    if crate::glue::processing::toolbelt::pick_from_toolboxes(host, player, &stack) {
        return;
    }
    try_pick(host, player, stack);
}

/// `ServerGamePacketListenerImpl.tryPickItem`.
fn try_pick(host: &mut dyn ServerHost, player: PlayerRef, stack: ItemStack) {
    let Some(stacks) = player.with_inventory(&*host, |inv| {
        (0..pick::MAIN as u32)
            .map(|i| inv.get(i).and_then(|v| v.project()))
            .collect::<Vec<_>>()
    }) else {
        return;
    };
    let slots: Vec<Slot> = stacks
        .iter()
        .map(|s| Slot {
            empty: s.is_none(),
            matches: s.as_ref().is_some_and(|s| s.is_stackable_with(&stack)),
            kept: s
                .as_ref()
                .is_some_and(|s| crate::glue::items::filters::enchanted(&*host, s)),
        })
        .collect();
    let selected = player.selected_slot(&*host).unwrap_or(0);
    let infinite = player.has_infinite_materials(&*host) == Some(true);
    match pick::pick(&slots, selected, infinite) {
        Pick::Select(i) => {
            player.set_selected_slot(host, i);
        }
        Pick::Swap { from, into } => {
            let _ = player.set_inventory_slot(host, into as u32, stacks[from].clone());
            let _ = player.set_inventory_slot(host, from as u32, stacks[into].clone());
            player.set_selected_slot(host, into);
        }
        Pick::Add { into, displaced } => {
            if let Some(free) = displaced {
                let _ = player.set_inventory_slot(host, free as u32, stacks[into].clone());
            }
            let _ = player.set_inventory_slot(host, into as u32, Some(stack));
            player.set_selected_slot(host, into);
        }
        Pick::Nothing => {}
    }
}
