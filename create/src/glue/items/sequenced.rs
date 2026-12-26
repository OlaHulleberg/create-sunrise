//! `SequencedAssemblyItem`: a sequenced assembly's transitional item (an incomplete precision
//! mechanism, track or reinforced sheet) always shows a bar of its progress, from amber to
//! cyan (`getBarWidth`, `getBarColor`).

use super::custom;
use crate::platform::{ClientHost, ItemBarEvent, ItemPart, Registrar, Tag};
use std::sync::RwLock;

/// The transitional items, as `AllItems.sequencedIngredient` registers them.
pub(super) const IDS: [&str; 3] = [
    "create:incomplete_precision_mechanism",
    "create:unprocessed_obsidian_sheet",
    "create:incomplete_track",
];

/// The addon items given the bar in this registration (`create::api::sequenced`).
static ADDON: RwLock<Vec<String>> = RwLock::new(Vec::new());

pub(super) struct Transitional;

/// A new registration starts: no addon item has its bar yet.
pub(super) fn reset_addon() {
    ADDON.write().unwrap_or_else(|e| e.into_inner()).clear();
}

/// The bar for the addon item `item`, once a registration.
pub(crate) fn register_addon(r: &mut dyn Registrar, item: &str) {
    let mut done = ADDON.write().unwrap_or_else(|e| e.into_inner());
    if done.iter().any(|known| known == item) {
        return;
    }
    done.push(item.to_owned());
    drop(done);
    let key = r.item_key(item);
    r.item_part(key, Transitional);
}

#[crate::platform::sunrise_part]
impl ItemPart for Transitional {
    fn item_bar(&self, _host: &dyn ClientHost, event: &mut ItemBarEvent<'_>) {
        let progress = progress(&custom(event.stack));
        *event.bar = Some((
            (progress * 13.0).round() as i32,
            mix(0xFFC074, 0x46FFE0, progress),
        ));
    }
}

/// `getProgress`: the `progress` of the stack's `create:sequenced_assembly` (0 without one).
pub(crate) fn progress(custom: &crate::platform::Compound) -> f32 {
    let Some(Tag::Compound(c)) = custom.get(&"create:sequenced_assembly".into()) else {
        return 0.0;
    };
    match c.get(&"progress".into()) {
        Some(Tag::Float(bits)) => crate::glue::unit_f32(f32::from_bits(*bits)),
        _ => 0.0,
    }
}

/// `Color.mixColors`: each channel of `a` moved `w` of the way to `b`'s.
pub(super) fn mix(a: u32, b: u32, w: f32) -> u32 {
    let channel = |shift: u32| {
        let (x, y) = (((a >> shift) & 0xFF) as f32, ((b >> shift) & 0xFF) as f32);
        ((x + (y - x) * w).round() as u32 & 0xFF) << shift
    };
    channel(16) | channel(8) | channel(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_goes_from_amber_to_cyan() {
        assert_eq!(mix(0xFFC074, 0x46FFE0, 0.0), 0xFFC074);
        assert_eq!(mix(0xFFC074, 0x46FFE0, 1.0), 0x46FFE0);
        let mut c = crate::platform::Compound::new();
        assert_eq!(progress(&c), 0.0);
        let mut s = crate::platform::Compound::new();
        s.insert("progress".into(), Tag::Float(0.5f32.to_bits()));
        c.insert("create:sequenced_assembly".into(), Tag::Compound(s));
        assert_eq!(progress(&c), 0.5);
    }
}
