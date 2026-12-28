//! `BlueprintOverlayRenderer.renderOverlay`: what something takes and gives, in slots over the
//! hotbar. A blueprint's section, a track join, a chain, a shop and a shopping list all draw
//! theirs here; a blueprint under the crosshair goes before the others (`if (active) return`).

use crate::platform::{ClientHost, DrawContext, GameMode, HudMode, ItemStack};
use std::cell::Cell;

const SHEET: &str = "create:gui/widgets";

thread_local! {
    static BLUEPRINT: Cell<bool> = const { Cell::new(false) };
}

/// A blueprint is looked at, or no longer.
pub(crate) fn set_blueprint(looked_at: bool) {
    BLUEPRINT.set(looked_at);
}

/// Whether a blueprint's own overlay keeps the others from being drawn, or nothing shows any.
pub(crate) fn hidden(host: &dyn ClientHost) -> bool {
    BLUEPRINT.get() || covered(host)
}

/// `mc.options.hideGui || mc.screen != null`: no overlay is drawn.
pub(crate) fn covered(host: &dyn ClientHost) -> bool {
    hud_hidden(host) || host.mod_screen().is_some() || host.screen_title().is_some()
}

/// `mc.options.hideGui` (F1).
pub(crate) fn hud_hidden(host: &dyn ClientHost) -> bool {
    host.hud_mode() != HudMode::AllVisible
}

/// `mc.options.hideGui || mc.gameMode.getPlayerMode() == GameType.SPECTATOR`, as the goggles, the
/// train's HUD and the toolbox ask.
pub(crate) fn hud_hidden_or_spectating(host: &dyn ClientHost) -> bool {
    hud_hidden(host)
        || host
            .local_player()
            .is_some_and(|p| p.game_mode(host) == Some(GameMode::Spectator))
}

/// How the slot of what comes out is lit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lit {
    /// `HOTSLOT`.
    Dark,
    /// `HOTSLOT_ACTIVE`.
    Active,
    /// `HOTSLOT_SUPER_ACTIVE`.
    Craftable,
}

/// What comes out, after an arrow.
pub(crate) struct Output<'a> {
    /// None shows a barrier: nothing comes of it.
    pub results: &'a [Option<ItemStack>],
    pub lit: Lit,
    /// `HOTSLOT_ARROW_BAD`.
    pub bad: bool,
}

/// A slot of what it takes: the stack, whether it is there, and the count shown in place of the
/// stack's own.
pub(crate) struct Slot {
    pub stack: Option<ItemStack>,
    pub has: bool,
    pub count: Option<String>,
}

impl Slot {
    /// One whose count is told in gold while it is missing.
    pub(crate) fn wanted(stack: ItemStack, has: bool) -> Slot {
        Slot {
            count: (!has).then(|| format!("\u{a7}6{}", stack.count())),
            stack: Some(stack),
            has,
        }
    }
}

/// Where the overlay starts, how wide it is and how high it lies.
pub(crate) struct Place {
    pub x: f32,
    pub y: f32,
    pub width: f32,
}

fn width(slots: usize, results: Option<usize>) -> f32 {
    21.0 * (slots + results.unwrap_or(0)) as f32 + if results.is_some() { 30.0 } else { 0.0 }
}

pub(crate) fn place(size: [f32; 2], slots: usize, results: Option<usize>) -> Place {
    let width = width(slots, results);
    Place {
        x: ((size[0] - width) / 2.0).floor(),
        y: size[1] - 100.0,
        width,
    }
}

fn slot(
    draw: &mut dyn DrawContext,
    [x, y]: [f32; 2],
    lit: Lit,
    stack: Option<&ItemStack>,
    count: Option<&str>,
) {
    let (v, by) = match lit {
        Lit::Dark => ([0.0, 68.0, 22.0, 22.0], 0.0),
        Lit::Active => ([0.0, 46.0, 22.0, 22.0], 0.0),
        Lit::Craftable => ([27.0, 67.0, 24.0, 24.0], 1.0),
    };
    draw.sprite(SHEET, v, [x - by, y - by, v[2], v[3]], None);
    if let Some(s) = stack {
        draw.gui_draw_item_with(s, [x + 3.0, y + 3.0], count);
    }
}

/// `count` of `stack` in the stacks an overlay shows, each with whether the player `has` them.
pub(crate) fn required(stack: &ItemStack, count: i32, has: bool) -> Vec<(ItemStack, bool)> {
    let count = u32::try_from(count).unwrap_or(0);
    (0..count.div_ceil(64))
        .filter_map(|i| {
            let n = (count - i * 64).min(64);
            Some((crate::glue::packages::body::with_count(stack, n)?, has))
        })
        .collect()
}

/// The overlay of what something takes and makes nothing (`noOutput`).
pub(crate) fn requirements(draw: &mut dyn DrawContext, items: &[(ItemStack, bool)]) {
    if BLUEPRINT.get() {
        return;
    }
    let slots: Vec<Slot> = items
        .iter()
        .map(|(s, has)| Slot::wanted(s.clone(), *has))
        .collect();
    render(draw, &slots, None);
}

/// The slots, the arrow and what comes out.
pub(crate) fn render(draw: &mut dyn DrawContext, slots: &[Slot], output: Option<&Output<'_>>) {
    let results = output.map(|o| o.results.len());
    let Place { mut x, y, .. } = place(draw.size(), slots.len(), results);
    for s in slots {
        let lit = if s.has { Lit::Active } else { Lit::Dark };
        slot(draw, [x, y], lit, s.stack.as_ref(), s.count.as_deref());
        x += 21.0;
    }
    let Some(o) = output else {
        return;
    };
    x += 5.0;
    let arrow = if o.bad {
        [52.0, 51.0, 20.0, 15.0]
    } else {
        [24.0, 51.0, 20.0, 12.0]
    };
    draw.sprite(SHEET, arrow, [x, y + 4.0, arrow[2], arrow[3]], None);
    x += 25.0;
    for r in o.results {
        slot(draw, [x, y], o.lit, r.as_ref(), None);
        x += 21.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_overlay_is_centred_with_its_arrow() {
        let p = place([427.0, 240.0], 3, Some(1));
        assert_eq!((p.x, p.y, p.width), (156.0, 140.0, 114.0));
        let p = place([427.0, 240.0], 2, None);
        assert_eq!((p.x, p.width), (192.0, 42.0));
    }
}
