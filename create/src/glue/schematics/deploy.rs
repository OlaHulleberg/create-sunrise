//! The schematic's edit screen (`SchematicEditScreen`), opened by a right click with the
//! written schematic while sneaking (`SchematicItem.use`): its anchor typed, its rotation and
//! mirror chosen; closing it with valid coordinates deploys it there (`super::tools::edited`).

use crate::glue::items::gadget_gui::{scroll, selection_tooltip};
use crate::glue::text_box::{Look, TextBox, whole_number};
use crate::glue::trains::gui::toggle_button;
use crate::platform::{
    ClientHost, DrawContext, Flow, Hand, Identifier, InteractionAttempt, InteractionKey,
    InteractionKeyMappingTriggeredEvent, ScreenCharTypedPreEvent, ScreenKeyPressedPreEvent,
    ScreenMouseButtonPressedPreEvent, ScreenMouseScrolledPreEvent, ScreenRenderPostEvent,
    ScreenView,
};
use create_engine::schematic::{Mirror, Rotation};
use create_engine::scroll_input::ScrollInput;
use std::cell::{Cell, RefCell};

const MOD: &str = "create";
/// `AllGuiTextures.SCHEMATIC`: `schematics` from (10, 8), 192 × 123.
const TEX: &str = "create:gui/schematics";
const WIDTH: f32 = 192.0;
const HEIGHT: f32 = 123.0;

/// `SchematicEditScreen`'s fields: the anchor's text, rotation, mirror.
struct Edit {
    fields: [TextBox; 3],
    rotation: usize,
    mirror: usize,
}

/// An edit to send: the anchor, rotation and mirror.
type Edited = ([i32; 3], usize, usize);

thread_local! {
    static OPEN: RefCell<Option<Edit>> = const { RefCell::new(None) };
    static SIZE: Cell<[f32; 2]> = const { Cell::new([0.0, 0.0]) };
    /// The edit to send and the close, at the next client tick.
    static LATER: RefCell<(Option<Edited>, bool)> = const { RefCell::new((None, false)) };
}

pub(super) fn reset() {
    OPEN.with_borrow_mut(|o| *o = None);
    LATER.with_borrow_mut(|l| *l = (None, false));
}

/// A right click with the schematic while sneaking: its screen (`SchematicItem.use`).
pub(super) fn interaction_key(
    host: &mut dyn ClientHost,
    event: &mut InteractionKeyMappingTriggeredEvent,
) -> Flow {
    if event.key != InteractionKey::Use || event.hand != Hand::Main || !host.playing() {
        return Flow::Continue;
    }
    let sneaking = host
        .local_player()
        .is_some_and(|p| p.entity().is_shift_key_down(&*host) == Some(true));
    if !sneaking {
        return Flow::Continue;
    }
    let Some((_, anchor, rotation, mirror)) = super::tools::edit_start() else {
        return Flow::Continue;
    };
    event.swing_hand = false;
    if event.attempt == InteractionAttempt::Held {
        return Flow::Cancel;
    }
    // `SchematicEditScreen.init`: the anchor, else the player's own block.
    let anchor = match anchor {
        Some(a) => Some(a),
        None => host
            .local_player()
            .and_then(|p| p.entity().position(&*host))
            .map(|p| p.map(|v| v.floor() as i32)),
    };
    let Some(anchor) = anchor else {
        return Flow::Cancel;
    };
    OPEN.with_borrow_mut(|o| {
        *o = Some(Edit {
            fields: anchor.map(field),
            rotation: rotation as usize,
            mirror: mirror as usize,
        })
    });
    if !host.mod_screen_open(MOD) {
        OPEN.with_borrow_mut(|o| *o = None);
    }
    Flow::Cancel
}

/// Room for the world's whole width. Create's 6 letters move a schematic further out when its screen closes.
const FIELD_MAX: usize = 9;

fn field(at: i32) -> TextBox {
    TextBox::filtered(FIELD_MAX, &at.to_string(), coordinate)
}

/// The fields' `setFilter`: a whole number or a lone minus.
fn coordinate(text: &str) -> bool {
    text == "-" || whole_number(text)
}

pub(super) fn tick(host: &mut dyn ClientHost) {
    let (edit, close) = LATER.with_borrow_mut(std::mem::take);
    if let Some((anchor, r, m)) = edit {
        super::tools::edited(&*host, anchor, Rotation::ALL[r % 4], Mirror::ALL[m % 3]);
    }
    if close {
        host.mod_screen_close(MOD);
    }
    if host.mod_screen() != Some(MOD) && OPEN.with_borrow(Option::is_some) {
        OPEN.with_borrow_mut(|o| *o = None);
    }
}

fn ours(host: &dyn ClientHost) -> bool {
    host.mod_screen() == Some(MOD) && OPEN.with_borrow(Option::is_some)
}

fn corner(size: [f32; 2]) -> (f32, f32) {
    (
        ((size[0] - WIDTH) / 2.0).floor(),
        ((size[1] - HEIGHT) / 2.0).floor(),
    )
}

fn inside(r: [f32; 4], at: [f32; 2]) -> bool {
    at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]
}

/// The three fields, the rotation and mirror areas and the confirm button, from `guiTop + 2`.
fn areas(x: f32, y: f32) -> ([[f32; 4]; 3], [f32; 4], [f32; 4], [f32; 4]) {
    let y = y + 2.0;
    (
        [
            [x + 50.0, y + 26.0, 34.0, 10.0],
            [x + 90.0, y + 26.0, 34.0, 10.0],
            [x + 130.0, y + 26.0, 34.0, 10.0],
        ],
        [x + 45.0, y + 43.0, 118.0, 18.0],
        [x + 45.0, y + 65.0, 118.0, 18.0],
        [x + WIDTH - 33.0, y + HEIGHT - 26.0, 18.0, 18.0],
    )
}

fn tr(host: &dyn ClientHost, key: &str, fallback: &str) -> String {
    host.translate(key).unwrap_or_else(|| fallback.to_owned())
}

/// The options as Create names them (`schematic.rotation.*`, `schematic.mirror.*`), in
/// `Rotation.values()` and `Mirror.values()` order.
const ROTATIONS: [(&str, &str); 4] = [
    ("create.schematic.rotation.none", "None"),
    ("create.schematic.rotation.cw90", "Clockwise 90"),
    ("create.schematic.rotation.cw180", "Clockwise 180"),
    ("create.schematic.rotation.cw270", "Clockwise 270"),
];
const MIRRORS: [(&str, &str); 3] = [
    ("create.schematic.mirror.none", "None"),
    ("create.schematic.mirror.leftRight", "Left-Right"),
    ("create.schematic.mirror.frontBack", "Front-Back"),
];

pub(super) fn screen_render_post(host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
    if !ours(host) {
        return;
    }
    let draw: &mut dyn DrawContext = event.draw;
    crate::glue::items::gadget_gui::dim(host, draw);
    SIZE.set(draw.size());
    let cursor = event.screen.mouse;
    let (x, y) = corner(draw.size());
    draw.sprite(TEX, [10.0, 8.0, WIDTH, HEIGHT], [x, y, WIDTH, HEIGHT], None);
    // `getCurrentSchematicName`: the file.
    let title = super::tools::current_name();
    let tw = draw.text_width(&title);
    draw.text(
        &title,
        [x + ((WIDTH - 8.0 - tw) / 2.0).floor(), y + 4.0],
        0xFF50_5050,
        false,
    );
    let (fields, rot, mir, confirm) = areas(x, y);
    let Some((r, m)) = OPEN.with_borrow_mut(|o| {
        let e = o.as_mut()?;
        for (field, f) in e.fields.iter_mut().zip(fields) {
            field.draw(draw, [f[0], f[1], f[2]], Look(0xFFFF_FFFF, true));
        }
        Some((e.rotation, e.mirror))
    }) else {
        return;
    };
    let (rk, rf) = ROTATIONS[r % 4];
    draw.text(
        &tr(host, rk, rf),
        [rot[0] + 5.0, rot[1] + 5.0],
        0xFFFF_FFFF,
        true,
    );
    let (mk, mf) = MIRRORS[m % 3];
    draw.text(
        &tr(host, mk, mf),
        [mir[0] + 5.0, mir[1] + 5.0],
        0xFFFF_FFFF,
        true,
    );
    toggle_button(draw, confirm, [0.0, 16.0], false, inside(confirm, cursor));
    if let Some(k) = Identifier::parse(super::SCHEMATIC)
        .ok()
        .and_then(|i| host.item_key(&i))
    {
        draw.item(k, [x + WIDTH + 6.0, y + HEIGHT - 40.0], 48.0);
    }
    for (area, title, options, state) in [
        (
            rot,
            ("create.schematic.rotation", "Rotation"),
            &ROTATIONS[..],
            r % 4,
        ),
        (
            mir,
            ("create.schematic.mirror", "Mirror"),
            &MIRRORS[..],
            m % 3,
        ),
    ] {
        if inside(area, cursor) {
            let names: Vec<String> = options.iter().map(|(k, f)| tr(host, k, f)).collect();
            let tip = selection_tooltip(host, tr(host, title.0, title.1), &names, state);
            let _ = draw.gui_tooltip(&tip, cursor);
        }
    }
}

/// `removed`: with valid coordinates, the schematic deployed there, turned and mirrored as
/// chosen; the screen closed.
fn confirm() {
    let edit = OPEN.with_borrow_mut(Option::take);
    let Some(e) = edit else {
        return;
    };
    let parse = |s: &str| s.parse::<i32>().ok();
    let anchor = match (
        parse(e.fields[0].value()),
        parse(e.fields[1].value()),
        parse(e.fields[2].value()),
    ) {
        (Some(x), Some(y), Some(z)) => Some([x, y, z]),
        _ => None,
    };
    LATER.with_borrow_mut(|l| *l = (anchor.map(|a| (a, e.rotation, e.mirror)), true));
}

pub(super) fn screen_mouse_pressed(
    host: &dyn ClientHost,
    event: &mut ScreenMouseButtonPressedPreEvent<'_>,
) -> Flow {
    if !ours(host) {
        return Flow::Continue;
    }
    if event.button != 0 {
        return Flow::Cancel;
    }
    let (x, y) = corner(SIZE.get());
    let (_, _, _, ok) = areas(x, y);
    let at = event.screen.mouse;
    if inside(ok, at) {
        host.play_local_sound(
            &crate::glue::items::gadget_gui::ui_sound("minecraft:ui.button.click", 1.0, 1.0),
            0,
        );
        confirm();
        return Flow::Cancel;
    }
    text_boxes(&mut |field| {
        if field.holds(at) {
            let shift = event.modifiers & 1 != 0;
            field.click(host, at[0], shift, event.double_click);
        } else {
            field.blur();
        }
    });
    Flow::Cancel
}

/// `SelectionScrollInput`: the wheel over the rotation or mirror changes it.
pub(super) fn screen_mouse_scrolled(
    host: &dyn ClientHost,
    event: &mut ScreenMouseScrolledPreEvent<'_>,
) -> Flow {
    if !ours(host) || event.scroll[1] == 0.0 {
        return Flow::Continue;
    }
    let (x, y) = corner(SIZE.get());
    let (_, rot, mir, _) = areas(x, y);
    let at = event.screen.mouse;
    let (wheel, shift) = (event.scroll[1], crate::glue::keys::shift(host));
    OPEN.with_borrow_mut(|o| {
        if let Some(e) = o.as_mut() {
            for (area, state, n) in [(rot, &mut e.rotation, 4), (mir, &mut e.mirror, 3)] {
                if inside(area, at)
                    && let Some(next) =
                        scroll(host, ScrollInput::options(n), *state as i32, wheel, shift)
                {
                    *state = next as usize;
                }
            }
        }
    });
    Flow::Cancel
}

pub(super) fn screen_key_pressed(
    host: &dyn ClientHost,
    event: &mut ScreenKeyPressedPreEvent<'_>,
) -> Flow {
    if !ours(host) {
        return Flow::Continue;
    }
    // `keyPressed`'s paste: "x,y,z" from the clipboard into the three fields.
    if event.key == "key.keyboard.v"
        && crate::platform::ClientModifiers::new(event.modifiers).control()
        && let Some(text) = host.clipboard_text()
    {
        let text = text.replace(' ', "");
        let split: Vec<&str> = text.split(',').collect();
        if split.len() == 3 && split.iter().all(|s| s.parse::<i32>().is_ok()) {
            OPEN.with_borrow_mut(|o| {
                if let Some(e) = o.as_mut() {
                    for (field, v) in e.fields.iter_mut().zip(&split) {
                        field.set(v);
                    }
                }
            });
            return Flow::Cancel;
        }
    }
    match event.key {
        "key.keyboard.enter" | "key.keyboard.keypad.enter" => {
            confirm();
            Flow::Cancel
        }
        "key.keyboard.escape" => Flow::Continue,
        "key.keyboard.tab" => {
            OPEN.with_borrow_mut(|o| {
                let Some(e) = o else { return };
                let (now, back) = (
                    e.fields.iter().position(TextBox::focused),
                    event.modifiers & 1,
                );
                e.fields.iter_mut().for_each(TextBox::blur);
                let next = match (now, back) {
                    (None, 0) => 0,
                    (None, _) => 2,
                    (Some(i), 0) => (i + 1) % 3,
                    (Some(i), _) => (i + 2) % 3,
                };
                e.fields[next].focus_all();
            });
            Flow::Cancel
        }
        key => {
            let mut typing = false;
            text_boxes(&mut |field| {
                typing |= field.focused();
                field.key(host, key, event.modifiers);
            });
            if typing { Flow::Cancel } else { Flow::Continue }
        }
    }
}

pub(super) fn text_boxes(each: &mut dyn FnMut(&mut TextBox)) {
    OPEN.with_borrow_mut(|o| {
        if let Some(e) = o {
            e.fields.iter_mut().for_each(each);
        }
    });
}

pub(super) fn screen_char_typed(
    host: &dyn ClientHost,
    event: &mut ScreenCharTypedPreEvent<'_>,
) -> Flow {
    if !ours(host) {
        return Flow::Continue;
    }
    let c = event.c;
    text_boxes(&mut |field| {
        field.typed(c);
    });
    Flow::Cancel
}

/// Escape closes it as Create's `onClose` does: the edit is kept.
pub(super) fn screen_closing(host: &dyn ClientHost, screen: &ScreenView<'_>) {
    if screen.id != "mod" || !ours(host) {
        return;
    }
    confirm();
    LATER.with_borrow_mut(|l| l.1 = false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_schematic_far_out_keeps_its_place() {
        for at in [-123_456, 1_234_567, -30_000_000] {
            assert_eq!(field(at).value(), at.to_string());
        }
    }
}
