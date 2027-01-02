//! Key mappings by name: vanilla's (`key.jump`) and the mod's own, resolved when asked.

use crate::platform::{ClientHost, Flow, KeyRegistration, MappingError, Registrar, Text};
use std::cell::Cell;

thread_local! {
    static CLOSE: Cell<bool> = const { Cell::new(false) };
}

const SHIFT: &str = "shift_modifier";
const CTRL: &str = "ctrl_modifier";

/// `AllKeys.SHIFT_MODIFIER`, `CTRL_MODIFIER` and `ALT_MODIFIER`, which nothing of Create's reads.
pub fn register(r: &mut dyn Registrar) {
    for (id, key) in [
        (SHIFT, "key.keyboard.left.shift"),
        (CTRL, "key.keyboard.left.control"),
        ("alt_modifier", "key.keyboard.left.alt"),
    ] {
        let label = format!("create.keyinfo.{id}");
        r.register_key_mapping(KeyRegistration::new(id, key).label(&label));
    }
}

/// `AllKeys.shiftDown`: the key it is bound to is held.
pub fn shift(host: &dyn ClientHost) -> bool {
    mod_binding(host, "create", SHIFT).is_some_and(|key| host.is_key_down(&key))
}

/// `AllKeys.ctrlDown`.
pub fn ctrl(host: &dyn ClientHost) -> bool {
    mod_binding(host, "create", CTRL).is_some_and(|key| host.is_key_down(&key))
}

/// `KeyMapping.isDown` of vanilla's mapping `name`.
pub fn down(host: &dyn ClientHost, name: &str) -> bool {
    host.vanilla_key_mapping(name)
        .and_then(|m| m.is_down(host))
        .unwrap_or(false)
}

/// Whether `key` is the one bound to vanilla's mapping `name` (`KeyMapping.matches`).
pub fn is(host: &dyn ClientHost, name: &str, key: &str) -> bool {
    host.vanilla_key_mapping(name)
        .and_then(|m| m.binding(host))
        .is_ok_and(|bound| bound == key)
}

/// Whether the key bound to vanilla's mapping `name` is held (`InputConstants.isKeyDown`).
pub fn physical_down(host: &dyn ClientHost, name: &str) -> bool {
    host.vanilla_key_mapping(name)
        .and_then(|m| m.physical_down(host))
        .unwrap_or(false)
}

/// `KeyMapping.setDown` of vanilla's mapping `name`.
pub fn set_down(host: &mut dyn ClientHost, name: &str, down: bool) -> Result<(), MappingError> {
    let mapping = host.vanilla_key_mapping(name)?;
    mapping.set_down(host, down)
}

/// `KeyMapping.getTranslatedKeyMessage` of vanilla's mapping `name`.
pub fn label(host: &dyn ClientHost, name: &str) -> Option<Text> {
    host.vanilla_key_mapping(name)
        .and_then(|m| m.translated_key_message(host))
        .ok()
}

/// The key the mod's mapping `id` is bound to.
pub fn mod_binding(host: &dyn ClientHost, owner: &str, id: &str) -> Option<String> {
    let mapping = host.mod_key_mapping(owner, id).ok()?;
    mapping.binding(host).ok().map(|(key, _)| key.to_owned())
}

/// `KeyMapping.getTranslatedKeyMessage` of the mod's mapping `id`.
pub fn mod_label(host: &dyn ClientHost, owner: &str, id: &str) -> Option<Text> {
    let mapping = host.mod_key_mapping(owner, id).ok()?;
    mapping.translated_key_message(host).ok()
}

/// Whether the mod's mapping `id` is held.
pub fn mod_down(host: &dyn ClientHost, owner: &str, id: &str) -> bool {
    host.mod_key_mapping(owner, id)
        .and_then(|m| m.is_down(host))
        .unwrap_or(false)
}

/// `KeyMapping.consumeClick` of the mod's mapping `id`.
pub fn mod_consume_click(host: &mut dyn ClientHost, owner: &str, id: &str) -> bool {
    host.mod_key_mapping(owner, id)
        .and_then(|m| m.consume_click(host))
        .unwrap_or(false)
}

/// `AbstractSimiScreen.keyPressed`: the inventory key closes the mod's screen that left the key
/// alone, at the next client tick.
pub fn inventory_closes(host: &dyn ClientHost, key: &str) -> Flow {
    if host.mod_screen() != Some("create") || !is(host, "key.inventory", key) {
        return Flow::Continue;
    }
    CLOSE.set(true);
    Flow::Cancel
}

pub fn client_tick(host: &mut dyn ClientHost) {
    if CLOSE.take() && host.mod_screen() == Some("create") {
        host.mod_screen_close("create");
    }
}
