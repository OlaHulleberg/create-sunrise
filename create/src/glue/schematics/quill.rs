//! The schematic and quill in a player's hands (`SchematicAndQuillHandler`,
//! `SchematicPromptScreen`): on the client, right clicks pick the two corners (the block looked
//! at within 75 blocks, or, holding Ctrl, a point `range` blocks ahead), Ctrl and the wheel
//! move the face looked at (or the reach before the second corner), sneaking discards; the
//! selection is outlined in Create's blue with the face looked at shaded; a right click with both
//! corners opens the prompt for the file's name, whose confirm saves it to the local schematics
//! folder with what this client holds (`SchematicAndQuillHandler.saveSchematic`), and whose
//! convert button then asks the server to convert the area into the held quill's schematic.

use super::super::net;
use crate::glue::config;
use crate::glue::names::Named as _;
use crate::glue::owned::OwnedEquipment as _;
use crate::platform::text::TextStyle;
use crate::platform::{
    ClientHost, DrawContext, Flow, Hand, Identifier, InteractionKey,
    InteractionKeyMappingTriggeredEvent, MouseScrollingEvent, PlayerRef, PrepareRenderBuffersEvent,
    ScreenCharTypedPreEvent, ScreenKeyPressedPreEvent, ScreenMouseButtonPressedPreEvent,
    ScreenRenderPostEvent, ScreenView, ServerHost, Tag, Text, WorldDepth, WorldLine, WorldQuad,
};
use create_engine::kinetics::Dir;
use create_engine::schematic::{Nbt, Structure};
use std::cell::RefCell;

/// Client to server: `G` and the blocks a save needs the settings of (answered on the same
/// channel), `S` and a selection to convert (`InstantSchematicPacket`), `Y` a held
/// schematic's place (`SchematicSyncPacket`) and `P` its print (`SchematicPlacePacket`).
pub(super) const CHANNEL: &str = "create:schematic_quill";
const MOD: &str = "create";
/// `AllGuiTextures.SCHEMATIC_PROMPT`: `schematics_2`, 213 × 79.
const PROMPT: &str = "create:gui/schematics_2";
const WIDGETS: &str = "create:gui/widgets";
const ICONS: &str = "create:gui/icons";
const WIDTH: f32 = 213.0;
const HEIGHT: f32 = 79.0;

/// `SchematicAndQuillHandler`'s state on this client.
struct Selection {
    first: Option<[i32; 3]>,
    second: Option<[i32; 3]>,
    selected: Option<[i32; 3]>,
    face: Option<Dir>,
    range: i32,
}

/// The prompt's name field, and when it opened (for the cursor's blink).
struct Prompt {
    name: String,
    opened: std::time::Instant,
}

/// What waits for the client's next tick, the screen hooks having a read-only client.
#[derive(Default)]
struct Later {
    close: bool,
    save: Option<bool>,
}

/// A save waiting for the server's settings: the captured area, the blocks still to complete
/// (their place in it and in the level), and when the last answer came.
struct Saving {
    name: String,
    convert: bool,
    area: ([i32; 3], [i32; 3]),
    structure: Structure,
    wanted: Vec<(usize, [i32; 3])>,
    serial: u32,
    since: std::time::Instant,
    /// The bytes of settings taken so far.
    taken: usize,
}

/// The most bytes of settings a save takes from a server: 64 blocks of the largest, or a hundred
/// thousand filters. What comes over it is left out of the file.
const MOST_SETTINGS: usize = 32 << 20;

/// How long a save waits for an answer before it is written without.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(5);

thread_local! {
    static SAVING: RefCell<Option<Saving>> = const { RefCell::new(None) };
    static SERIAL: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static SELECTION: RefCell<Selection> = const { RefCell::new(Selection {
        first: None,
        second: None,
        selected: None,
        face: None,
        range: 10,
    }) };
    static OPEN: RefCell<Option<Prompt>> = const { RefCell::new(None) };
    static LATER: RefCell<Later> = RefCell::new(Later::default());
    /// The screen's size in GUI pixels when last drawn, for clicks.
    static SIZE: std::cell::Cell<[f32; 2]> = const { std::cell::Cell::new([0.0, 0.0]) };
}

pub(super) fn reset() {
    SELECTION.with_borrow_mut(|s| {
        s.first = None;
        s.second = None;
        s.selected = None;
        s.face = None;
    });
    OPEN.with_borrow_mut(|o| *o = None);
    LATER.with_borrow_mut(|l| *l = Later::default());
}

/// The level goes: a save still waiting is written as it is. The server would convert its
/// area in the next level.
pub(crate) fn leave(host: &mut dyn ClientHost) {
    if let Some(mut saving) = SAVING.take() {
        saving.convert = false;
        write(host, saving);
    }
}

// ---------------------------------------------------------------------------------------------
// Client: the selection

/// `isActive`: the quill in the main hand and no screen open.
fn active(host: &dyn ClientHost) -> bool {
    host.playing() && holding(host)
}

fn holding(host: &dyn ClientHost) -> bool {
    let Some(player) = host.local_player() else {
        return false;
    };
    host.living(player.entity())
        .and_then(|l| l.hand_item(host, Hand::Main))
        .is_some_and(|s| s.item().name(host) == super::QUILL)
}

/// The eye and the unit vector of the view.
fn view(host: &dyn ClientHost) -> Option<([f64; 3], [f64; 3])> {
    let camera = host.camera()?;
    let (yaw, pitch) = (
        f64::from(camera.yaw).to_radians(),
        f64::from(camera.pitch).to_radians(),
    );
    let look = [
        -yaw.sin() * pitch.cos(),
        -pitch.sin(),
        yaw.cos() * pitch.cos(),
    ];
    Some((camera.position, look))
}

/// The face of block `pos` that `point` lies on.
pub(crate) fn face_of(pos: [i32; 3], point: [f64; 3]) -> Dir {
    let local = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]));
    let mut best = (Dir::Up, f64::MAX);
    for d in Dir::ALL {
        let o = d.offset();
        let axis = (0..3).find(|&i| o[i] != 0).unwrap_or(1);
        let plane = if o[axis] > 0 { 1.0 } else { 0.0 };
        let dist = (local[axis] - plane).abs();
        if dist < best.1 {
            best = (d, dist);
        }
    }
    best.0
}

/// `tick`: the block a click would pick, and the face of the selection looked at.
pub(super) fn tick(host: &mut dyn ClientHost) {
    let later = LATER.with_borrow_mut(std::mem::take);
    if let Some(convert) = later.save {
        save(host, convert);
    }
    if let Some(late) = SAVING.with_borrow_mut(|s| s.take_if(|s| s.since.elapsed() > PATIENCE)) {
        write(host, late);
    }
    if later.close {
        host.mod_screen_close(MOD);
    }
    if host.mod_screen() != Some(MOD) && OPEN.with_borrow(Option::is_some) {
        OPEN.with_borrow_mut(|o| *o = None);
    }
    if !active(&*host) {
        return;
    }
    let Some((eye, look)) = view(&*host) else {
        return;
    };
    let ctrl = crate::glue::keys::ctrl(&*host);
    let range = SELECTION.with_borrow(|s| s.range);
    let selected = if ctrl {
        Some([0, 1, 2].map(|i| (eye[i] + look[i] * f64::from(range)).floor() as i32))
    } else {
        host.raycast(75.0).map(|hit| {
            let pos = [hit.block_x, hit.block_y, hit.block_z];
            let face = face_of(pos, [hit.x, hit.y, hit.z]);
            let replaceable = host
                .level(host.dimension())
                .and_then(|l| l.block_state(&*host, pos))
                .and_then(|s| crate::platform::HostBlockStates::block_states(&*host).replaceable(s))
                .unwrap_or(false);
            if matches!(face, Dir::Up | Dir::Down) && !replaceable {
                let o = face.offset();
                [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]]
            } else {
                pos
            }
        })
    };
    SELECTION.with_borrow_mut(|s| {
        s.selected = selected;
        s.face = match (s.first, s.second) {
            (Some(a), Some(b)) => crossed_face(bounds(a, b), eye, look),
            _ => None,
        };
    });
}

/// The box of the blocks from `a` to `b`, both included.
fn bounds(a: [i32; 3], b: [i32; 3]) -> ([f64; 3], [f64; 3]) {
    (
        [0, 1, 2].map(|i| f64::from(a[i].min(b[i]))),
        [0, 1, 2].map(|i| f64::from(a[i].max(b[i]) + 1)),
    )
}

/// The face of `bb` the view crosses (entering it from outside, leaving it from inside), as
/// its outward direction (`rayTraceUntil` with `inside ^ bb.contains`).
fn crossed_face(bb: ([f64; 3], [f64; 3]), eye: [f64; 3], look: [f64; 3]) -> Option<Dir> {
    let (min, max) = bb;
    let inside = (0..3).all(|i| eye[i] > min[i] && eye[i] < max[i]);
    let (mut near, mut far) = (f64::MIN, f64::MAX);
    let (mut near_face, mut far_face) = (None, None);
    for i in 0..3 {
        let neg = Dir::ALL.into_iter().find(|d| d.offset()[i] < 0)?;
        let pos = Dir::ALL.into_iter().find(|d| d.offset()[i] > 0)?;
        if look[i].abs() < 1e-9 {
            if eye[i] < min[i] || eye[i] > max[i] {
                return None;
            }
            continue;
        }
        let (t1, t2) = ((min[i] - eye[i]) / look[i], (max[i] - eye[i]) / look[i]);
        let (enter, exit, enter_face, exit_face) = if t1 < t2 {
            (t1, t2, neg, pos)
        } else {
            (t2, t1, pos, neg)
        };
        if enter > near {
            near = enter;
            near_face = Some(enter_face);
        }
        if exit < far {
            far = exit;
            far_face = Some(exit_face);
        }
    }
    if near > far || far < 0.0 || far > 70.0 {
        return None;
    }
    if inside { far_face } else { near_face }
}

/// `sendStatus`: a message over the player's hotbar.
fn status(host: &mut dyn ClientHost, line: Text) {
    let _ = host.set_overlay_message(line, false);
}

fn status_key(host: &mut dyn ClientHost, key: &str, args: &[String]) {
    let args = args.iter().cloned().map(Text::literal).collect();
    status(host, Text::translate(key, args));
}

/// `onMouseInput` for the use key: Create's clicks of the quill.
pub(super) fn interaction_key(
    host: &mut dyn ClientHost,
    event: &mut InteractionKeyMappingTriggeredEvent,
) -> Flow {
    if event.key != InteractionKey::Use || event.hand != Hand::Main || !active(&*host) {
        return Flow::Continue;
    }
    event.swing_hand = false;
    let sneaking = host
        .local_player()
        .is_some_and(|p| p.entity().is_shift_key_down(&*host) == Some(true));
    if sneaking {
        SELECTION.with_borrow_mut(|s| {
            s.first = None;
            s.second = None;
        });
        status_key(host, "create.schematicAndQuill.abort", &[]);
        return Flow::Cancel;
    }
    let (first, second, selected) = SELECTION.with_borrow(|s| (s.first, s.second, s.selected));
    if second.is_some() {
        OPEN.with_borrow_mut(|o| {
            *o = Some(Prompt {
                name: String::new(),
                opened: std::time::Instant::now(),
            })
        });
        if !host.mod_screen_open(MOD) {
            OPEN.with_borrow_mut(|o| *o = None);
        }
        return Flow::Cancel;
    }
    let Some(selected) = selected else {
        status_key(host, "create.schematicAndQuill.noTarget", &[]);
        return Flow::Cancel;
    };
    if first.is_some() {
        SELECTION.with_borrow_mut(|s| s.second = Some(selected));
        status_key(host, "create.schematicAndQuill.secondPos", &[]);
    } else {
        SELECTION.with_borrow_mut(|s| s.first = Some(selected));
        status_key(host, "create.schematicAndQuill.firstPos", &[]);
    }
    Flow::Cancel
}

/// `mouseScrolled` with Ctrl held: the reach before the second corner, then the face looked at
/// pushed out or pulled in.
pub(super) fn mouse_scrolling(host: &mut dyn ClientHost, event: &mut MouseScrollingEvent) -> Flow {
    if !active(&*host) || !crate::glue::keys::ctrl(&*host) || event.scroll[1] == 0.0 {
        return Flow::Continue;
    }
    let mut delta = event.scroll[1];
    let eye = view(&*host).map(|(e, _)| e);
    let resized = SELECTION.with_borrow_mut(|s| {
        if s.second.is_none() {
            s.range = (f64::from(s.range) + delta).clamp(1.0, 100.0) as i32;
        }
        let (Some(face), Some(a), Some(b)) = (s.face, s.first, s.second) else {
            return None;
        };
        let (mut min, mut max) = bounds(a, b);
        if let Some(eye) = eye
            && (0..3).all(|i| eye[i] > min[i] && eye[i] < max[i])
        {
            delta = -delta;
        }
        let step = if delta > 0.0 {
            delta.ceil()
        } else {
            delta.floor()
        };
        let o = face.offset().map(f64::from);
        // `bb.move` toward a negative face, then the far corner pulled back: the face moves out
        // with the wheel up.
        let negative = o.iter().any(|v| *v < 0.0);
        if negative {
            for i in 0..3 {
                min[i] -= o[i] * step;
                max[i] -= o[i] * step;
            }
        }
        let sign = if negative { -1.0 } else { 1.0 };
        for i in 0..3 {
            max[i] = (max[i] - o[i] * step * sign).max(min[i] + 1.0);
        }
        let lo = min.map(|v| v as i32);
        let hi = max.map(|v| v as i32 - 1);
        s.first = Some(lo);
        s.second = Some(hi);
        Some([0, 1, 2].map(|i| hi[i] - lo[i] + 1))
    });
    if let Some(size) = resized {
        let args = size.map(|v| v.to_string());
        status_key(host, "create.schematicAndQuill.dimensions", &args);
    }
    Flow::Cancel
}

/// The outline: Create's `0x6886c5` box round the selection (or the corner and the block
/// looked at), and the face looked at shaded, prepared for `render_level_stage`.
pub(super) fn prepare_render_buffers(
    host: &dyn ClientHost,
    event: &mut PrepareRenderBuffersEvent<'_>,
) {
    if !holding(host) {
        return;
    }
    let (first, second, selected, face) =
        SELECTION.with_borrow(|s| (s.first, s.second, s.selected, s.face));
    let (a, b) = match (first, second, selected) {
        (Some(a), Some(b), _) => (a, b),
        (Some(a), None, Some(c)) => (a, c),
        (Some(a), None, None) => (a, a),
        (None, _, Some(c)) => (c, c),
        _ => return,
    };
    // A hair outside the blocks, so their faces do not hide it.
    let (min, max) = bounds(a, b);
    let (min, max) = (min.map(|v| v - 0.005), max.map(|v| v + 0.005));
    let color = 0xFF68_86C5;
    let c = |x: usize, y: usize, z: usize| {
        [
            if x == 0 { min[0] } else { max[0] },
            if y == 0 { min[1] } else { max[1] },
            if z == 0 { min[2] } else { max[2] },
        ]
    };
    let mut lines = Vec::with_capacity(12);
    for i in 0..2 {
        for j in 0..2 {
            lines.push(WorldLine::new(
                c(0, i, j),
                c(1, i, j),
                color,
                3.0,
                WorldDepth::Tested,
            ));
            lines.push(WorldLine::new(
                c(i, 0, j),
                c(i, 1, j),
                color,
                3.0,
                WorldDepth::Tested,
            ));
            lines.push(WorldLine::new(
                c(i, j, 0),
                c(i, j, 1),
                color,
                3.0,
                WorldDepth::Tested,
            ));
        }
    }
    crate::glue::subsystem::prepare_lines(event, &lines);
    if let Some(face) = face {
        let o = face.offset();
        let axis = (0..3).find(|&i| o[i] != 0).unwrap_or(1);
        let side = usize::from(o[axis] > 0);
        let corner = |u: usize, v: usize| {
            let mut idx = [0usize; 3];
            idx[axis] = side;
            let (p, q) = match axis {
                0 => (1, 2),
                1 => (0, 2),
                _ => (0, 1),
            };
            idx[p] = u;
            idx[q] = v;
            c(idx[0], idx[1], idx[2])
        };
        // Pushed a hair out of the box so it does not fight the blocks' faces.
        let nudge = |p: [f64; 3]| [0, 1, 2].map(|i| p[i] + f64::from(o[i]) * 0.01);
        let quad = WorldQuad::new(
            [
                nudge(corner(0, 0)),
                nudge(corner(1, 0)),
                nudge(corner(1, 1)),
                nudge(corner(0, 1)),
            ],
            0x4068_86C5,
            WorldDepth::Tested,
        );
        crate::glue::subsystem::prepare_quads(event, &[quad]);
    }
}

// ---------------------------------------------------------------------------------------------
// Client: the prompt

fn ours(host: &dyn ClientHost) -> bool {
    host.mod_screen() == Some(MOD) && OPEN.with_borrow(Option::is_some)
}

fn corner(size: [f32; 2]) -> (f32, f32) {
    (
        ((size[0] - WIDTH) / 2.0).floor(),
        ((size[1] - HEIGHT) / 2.0).floor(),
    )
}

/// The buttons, as `[x, y, w, h]`: abort, confirm, convert (`IconButton`s, `guiTop + 2` down).
fn buttons(left: f32, top: f32) -> [[f32; 4]; 3] {
    let y = top + 2.0 + 53.0;
    [
        [left + 7.0, y, 18.0, 18.0],
        [left + 158.0, y, 18.0, 18.0],
        [left + 180.0, y, 18.0, 18.0],
    ]
}

fn inside(r: [f32; 4], at: [f32; 2]) -> bool {
    at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]
}

fn item_key(host: &dyn ClientHost, id: &str) -> Option<crate::platform::ItemKey> {
    Identifier::parse(id).ok().and_then(|i| host.item_key(&i))
}

pub(super) fn screen_render_post(host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
    if !ours(host) {
        return;
    }
    let draw: &mut dyn DrawContext = event.draw;
    let cursor = event.screen.mouse;
    SIZE.set(draw.size());
    let (x, y) = corner(draw.size());
    draw.sprite(
        PROMPT,
        [0.0, 0.0, WIDTH, HEIGHT],
        [x, y, WIDTH, HEIGHT],
        None,
    );
    let title = host
        .translate("create.schematicAndQuill.title")
        .unwrap_or_else(|| "Schematic Name:".into());
    let tw = draw.text_width(&title);
    draw.text(
        &title,
        [x + ((WIDTH - 8.0 - tw) / 2.0).floor(), y + 4.0],
        0xFF50_5050,
        false,
    );
    if let Some(k) = item_key(host, super::SCHEMATIC) {
        draw.item(k, [x + 22.0, y + 24.0], 16.0);
    }
    if let Some(k) = item_key(host, super::QUILL) {
        draw.item(k, [x + WIDTH + 6.0, y + HEIGHT - 38.0], 48.0);
    }
    let (name, blink) = OPEN.with_borrow(|o| {
        o.as_ref().map_or((String::new(), false), |p| {
            (
                p.name.clone(),
                (p.opened.elapsed().as_millis() / 300) % 2 == 0,
            )
        })
    });
    let at = [x + 49.0, y + 2.0 + 26.0];
    draw.text(&name, at, 0xFFFF_FFFF, true);
    if blink {
        let w = draw.text_width(&name);
        draw.text("_", [at[0] + w, at[1]], 0xFFFF_FFFF, true);
    }
    for (r, icon) in buttons(x, y)
        .into_iter()
        .zip([[16.0, 0.0], [0.0, 16.0], [0.0, 128.0]])
    {
        let bg = if inside(r, cursor) { 18.0 } else { 0.0 };
        draw.sprite(WIDGETS, [bg, 0.0, 18.0, 18.0], r, None);
        draw.sprite(
            ICONS,
            [icon[0], icon[1], 16.0, 16.0],
            [r[0] + 1.0, r[1] + 1.0, 16.0, 16.0],
            None,
        );
    }
    // The buttons' tooltips.
    let tips = [
        "create.action.discard",
        "create.action.saveToFile",
        "create.schematicAndQuill.convert",
    ];
    for (r, key) in buttons(x, y).into_iter().zip(tips) {
        if inside(r, cursor) {
            let tip = host.translate(key).unwrap_or_else(|| key.to_owned());
            let _ = draw.gui_tooltip(&[Text::literal(tip)], cursor);
        }
    }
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
    let size = SIZE.get();
    let (x, y) = corner(size);
    let [abort, confirm, convert] = buttons(x, y);
    let at = event.screen.mouse;
    let click = || {
        host.play_local_sound(
            &crate::glue::items::gadget_gui::ui_sound("minecraft:ui.button.click", 1.0, 1.0),
            0,
        );
    };
    if inside(abort, at) {
        click();
        SELECTION.with_borrow_mut(|s| {
            s.first = None;
            s.second = None;
        });
        LATER.with_borrow_mut(|l| l.close = true);
        OPEN.with_borrow_mut(|o| *o = None);
    } else if inside(confirm, at) {
        click();
        LATER.with_borrow_mut(|l| {
            l.save = Some(false);
            l.close = true;
        });
    } else if inside(convert, at) {
        click();
        LATER.with_borrow_mut(|l| {
            l.save = Some(true);
            l.close = true;
        });
    }
    Flow::Cancel
}

pub(super) fn screen_key_pressed(
    host: &dyn ClientHost,
    event: &mut ScreenKeyPressedPreEvent<'_>,
) -> Flow {
    if !ours(host) {
        return Flow::Continue;
    }
    match event.key {
        "key.keyboard.enter" | "key.keyboard.keypad.enter" => {
            LATER.with_borrow_mut(|l| {
                l.save = Some(false);
                l.close = true;
            });
            Flow::Cancel
        }
        "key.keyboard.backspace" => {
            OPEN.with_borrow_mut(|o| {
                if let Some(p) = o.as_mut() {
                    p.name.pop();
                }
            });
            Flow::Cancel
        }
        "key.keyboard.escape" => Flow::Continue,
        // Typing goes to the field, not to the game's keys (the inventory key closing it).
        _ => Flow::Cancel,
    }
}

/// `EditBox.charTyped`, at most 35 characters.
pub(super) fn screen_char_typed(
    host: &dyn ClientHost,
    event: &mut ScreenCharTypedPreEvent<'_>,
) -> Flow {
    if !ours(host) {
        return Flow::Continue;
    }
    let c = event.c;
    if c != '\u{a7}' && c >= ' ' && c != '\u{7f}' {
        OPEN.with_borrow_mut(|o| {
            if let Some(p) = o.as_mut()
                && p.name.chars().count() < 35
            {
                p.name.push(c);
            }
        });
    }
    Flow::Cancel
}

/// The prompt closed (Escape, or a button): forgotten unless a save waits.
pub(super) fn screen_closing(host: &dyn ClientHost, screen: &ScreenView<'_>) {
    if screen.id != "mod" || !ours(host) {
        return;
    }
    if LATER.with_borrow(|l| l.save.is_none()) {
        OPEN.with_borrow_mut(|o| *o = None);
    }
}

/// `SchematicAndQuillHandler.saveSchematic`: the area as this client has it, completed with the
/// settings the server sends for it ([`super::settings`]) and then written. One still waiting
/// is written first, as it is.
fn save(host: &mut dyn ClientHost, convert: bool) {
    let name = OPEN
        .with_borrow_mut(Option::take)
        .map(|p| p.name)
        .unwrap_or_default();
    if let Some(waiting) = SAVING.take() {
        write(host, waiting);
    }
    let Some(area) = SELECTION.with_borrow(|s| Some((s.first?, s.second?))) else {
        return;
    };
    let Some(structure) = super::export_client(&*host, area.0, area.1) else {
        return failed(host);
    };
    SELECTION.with_borrow_mut(|s| {
        s.first = None;
        s.second = None;
    });
    let corner = super::span(area.0, area.1).0;
    let wanted = structure
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            let name = structure.palette[b.state].name();
            let block = name.strip_prefix("create:");
            let block = block.and_then(create_engine::Block::from_name).or_else(|| {
                let state = host.block_state_id(name)?;
                crate::glue::states::aliased_key(state.block())
            });
            block.is_some_and(super::saved_data::has_settings)
                || !super::saved_data::addon_keys(name).is_empty()
        })
        .map(|(i, b)| (i, [0, 1, 2].map(|k| b.pos[k] + corner[k])))
        .collect();
    let serial = SERIAL.get().wrapping_add(1);
    SERIAL.set(serial);
    let saving = Saving {
        name,
        convert,
        area,
        structure,
        wanted,
        serial,
        since: std::time::Instant::now(),
        taken: 0,
    };
    next(host, saving);
}

/// Asks for the settings still missing, or writes the file once none are.
fn next(host: &mut dyn ClientHost, saving: Saving) {
    if saving.wanted.is_empty() {
        return write(host, saving);
    }
    let mut data = vec![b'G'];
    data.extend(saving.serial.to_le_bytes());
    for (_, pos) in saving.wanted.iter().take(super::settings::ASKED) {
        data.extend(pos.iter().flat_map(|v| v.to_le_bytes()));
    }
    if net::send_to_server(host, CHANNEL, &data) {
        SAVING.with_borrow_mut(|s| *s = Some(saving));
    } else {
        write(host, saving);
    }
}

/// The server's answer: the settings of the first blocks asked for, as many as it sent.
pub(super) fn settings(host: &mut dyn ClientHost, data: &[u8]) {
    let Some((serial, list)) = data.split_first_chunk::<4>() else {
        return;
    };
    let serial = u32::from_le_bytes(*serial);
    let Some(mut saving) = SAVING.with_borrow_mut(|s| s.take_if(|s| s.serial == serial)) else {
        return;
    };
    if !saving.takes(list.len()) {
        log::warn!(
            "create: the settings of {:?} are over {MOST_SETTINGS} bytes: the rest is left out",
            saving.name
        );
        return write(host, saving);
    }
    let answered = match Tag::from_network_bytes(list, None) {
        Ok((Tag::List(l), _)) if !l.is_empty() => l,
        _ => return write(host, saving),
    };
    saving.complete(answered);
    saving.since = std::time::Instant::now();
    next(host, saving);
}

impl Saving {
    /// Whether `bytes` more of settings are taken.
    fn takes(&mut self, bytes: usize) -> bool {
        self.taken = self.taken.saturating_add(bytes);
        self.taken <= MOST_SETTINGS
    }

    fn complete(&mut self, answered: Vec<Tag>) {
        let n = answered.len().min(self.wanted.len());
        for ((i, _), tag) in self.wanted.drain(..n).zip(answered) {
            let Nbt::Compound(fields) = super::body::to_engine(&tag) else {
                continue;
            };
            let nbt = &mut self.structure.blocks[i].nbt;
            match nbt {
                Some(Nbt::Compound(c)) => c.extend(fields),
                _ if fields.is_empty() => {}
                _ => *nbt = Some(Nbt::Compound(fields)),
            }
        }
    }
}

fn failed(host: &mut dyn ClientHost) {
    let mut red = TextStyle::default();
    red.color = Some("red".to_owned());
    let failed = Text::translate("create.schematicAndQuill.failed", Vec::new());
    status(host, failed.with_style(red));
}

/// The file written to the local schematics folder, then, to convert, the area sent to the
/// server.
fn write(host: &mut dyn ClientHost, saving: Saving) {
    let Saving {
        name,
        convert,
        area: (a, b),
        structure,
        ..
    } = saving;
    let saved = super::body::encode_structure(&structure).and_then(|bytes| {
        let file = super::body::write_export(&host.instance_dir(), &name, &bytes).ok()?;
        Some((file, bytes.len() as u64))
    });
    let Some((file, size)) = saved else {
        SELECTION.with_borrow_mut(|s| {
            if s.first.is_none() {
                (s.first, s.second) = (Some(a), Some(b));
            }
        });
        return failed(host);
    };
    status_key(
        host,
        "create.schematicAndQuill.saved",
        std::slice::from_ref(&file),
    );
    if !convert {
        return;
    }
    // `ClientSchematicLoader.validateSizeLimitation`: a single-player server takes any size.
    let local = host
        .client_session()
        .client_server()
        .is_some_and(|server| server.integrated_local);
    let most = config::told().max_total_schematic_size;
    if !local && !create_engine::schematic::size_allowed(size, most) {
        for line in too_large_lines(size, most) {
            let _ = host.chat_line(line);
        }
        return;
    }
    let mut data = vec![b'S'];
    for v in a.iter().chain(b.iter()) {
        data.extend_from_slice(&v.to_le_bytes());
    }
    data.extend_from_slice(file.as_bytes());
    net::send_to_server(host, CHANNEL, &data);
}

/// The two lines of `ClientSchematicLoader.validateSizeLimitation` and
/// `ServerSchematicLoader.validateSchematicSizeOnServer`: each one's translation key, its
/// English text (the plain lines of the debug command and the table, which have no language),
/// and what follows it.
fn too_large_parts(size: u64, most: i32) -> [(&'static str, &'static str, String); 2] {
    [
        (
            "create.schematics.uploadTooLarge",
            "Your schematic exceeds limitations specified by the server.",
            format!(" ({} KB).", size / 1000),
        ),
        (
            "create.schematics.maxAllowedSize",
            "The maximum allowed schematic file size is:",
            format!(" {most} KB"),
        ),
    ]
}

/// The two lines as chat text, translated.
pub(super) fn too_large_lines(size: u64, most: i32) -> [Text; 2] {
    too_large_parts(size, most)
        .map(|(key, _, rest)| Text::translate(key, Vec::new()).append(Text::literal(rest)))
}

/// The two lines as plain English, for the debug command and the table's reply.
pub(super) fn too_large_plain(size: u64, most: i32) -> [String; 2] {
    too_large_parts(size, most).map(|(_, english, rest)| format!("{english}{rest}"))
}

// ---------------------------------------------------------------------------------------------
// Server

/// A selection to save, or a status message to show.
pub(super) fn client_message(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    match data.split_first() {
        Some((b'G', rest)) => super::settings::ask(player.uuid(), rest),
        Some((b'Y', rest)) => super::synced(host, player, rest),
        Some((b'P', rest)) => super::printed(host, player, rest),
        Some((b'S', rest)) if rest.len() >= 24 => {
            let int = |i: usize| {
                let at = i * 4;
                i32::from_le_bytes([rest[at], rest[at + 1], rest[at + 2], rest[at + 3]])
            };
            let (a, b) = ([int(0), int(1), int(2)], [int(3), int(4), int(5)]);
            let file = String::from_utf8_lossy(&rest[24..]).into_owned();
            let Some(dimension) = player.dimension(&*host).map(|d| d.to_string()) else {
                return;
            };
            if let Some(lv) = super::ServerLevel::new(host, &dimension) {
                ask(&lv, player, a, b, file);
            }
        }
        _ => {}
    }
}

/// A conversion asked for, which waits for its turn (`sch::Turns`).
struct Conversion {
    player: u128,
    dim: usize,
    a: [i32; 3],
    b: [i32; 3],
    file: String,
}

thread_local! {
    /// The last one each player asked for.
    static CONVERSIONS: RefCell<Vec<Conversion>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn forget_saves() {
    CONVERSIONS.take();
}

/// Whether the area is near the player (the 75 blocks it can pick in) and their hand has a quill.
fn can_convert(lv: &super::ServerLevel<'_>, player: PlayerRef, a: [i32; 3], b: [i32; 3]) -> bool {
    let Some(pos) = player.entity().position(&*lv.host) else {
        return false;
    };
    let near = |p: [i32; 3]| (0..3).all(|i| (f64::from(p[i]) - pos[i]).abs() <= 128.0);
    near(a)
        && near(b)
        && super::held(lv, player)
            .is_some_and(|(_, stack)| super::item_is(&*lv.host, &stack, super::QUILL))
}

/// Asks for a conversion in place of the player's last one; false for one that can't be.
pub(super) fn ask(
    lv: &super::ServerLevel<'_>,
    player: PlayerRef,
    a: [i32; 3],
    b: [i32; 3],
    file: String,
) -> bool {
    if !can_convert(lv, player, a, b) {
        return false;
    }
    wait(Conversion {
        player: player.uuid(),
        dim: lv.dim,
        a,
        b,
        file,
    });
    true
}

fn wait(new: Conversion) {
    CONVERSIONS.with_borrow_mut(|all| {
        all.retain(|c| c.player != new.player);
        all.push(new);
    });
}

/// The level's conversions that have their turn now; one whose player left or changed hands is
/// dropped, and the others wait.
pub(super) fn run_saves(lv: &mut super::ServerLevel<'_>) {
    if CONVERSIONS.with_borrow(Vec::is_empty) {
        return;
    }
    let now = super::now(lv);
    let players = lv.players();
    let mut waiting = CONVERSIONS.take();
    waiting.retain(|c| {
        if c.dim != lv.dim {
            return true;
        }
        let Some(&player) = players.iter().find(|p| p.uuid() == c.player) else {
            return false;
        };
        let Some(name) = player.name(&*lv.host).map(str::to_owned) else {
            return false;
        };
        if !can_convert(lv, player, c.a, c.b) {
            return false;
        }
        if !super::TURNS.with_borrow_mut(|t| t.take(&name, None, now)) {
            return true;
        }
        let start = std::time::Instant::now();
        let saved = super::save_quill(lv, player, c.a, c.b, &c.file);
        let refused = !matches!(saved, super::QuillSave::Saved);
        super::TURNS.with_borrow_mut(|t| t.done(&name, now, start.elapsed(), refused));
        tell(lv, player, &saved);
        false
    });
    CONVERSIONS.set(waiting);
}

fn tell(lv: &mut super::ServerLevel<'_>, player: PlayerRef, saved: &super::QuillSave) {
    match saved {
        super::QuillSave::TooLarge(size) => {
            for line in too_large_lines(*size, config::rules().max_total_schematic_size) {
                let _ = player.tell(&mut *lv.host, line);
            }
        }
        super::QuillSave::Failed => {
            let mut red = TextStyle::default();
            red.color = Some("red".to_owned());
            let failed = Text::translate("create.schematicAndQuill.instant_failed", Vec::new());
            let _ = player.action_bar(&mut *lv.host, failed.with_style(red));
        }
        super::QuillSave::Saved | super::QuillSave::NotHeld => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::text::TextContent;

    struct Client(crate::glue::temp_dir::TempDir);

    crate::platform::__mod_api_impl_host_areas!(Client, except(config, entities));
    crate::platform::__mod_api_impl_client_host_areas!(Client, except(client_view));
    impl crate::platform::Host for Client {}
    impl ClientHost for Client {}
    impl crate::platform::prelude::ConfigHost for Client {
        fn instance_dir(&self) -> std::path::PathBuf {
            self.0.path().to_owned()
        }
        fn dimension(&self) -> &'static str {
            "minecraft:overworld"
        }
    }

    impl crate::platform::prelude::EntitiesHost for Client {
        fn level(&self, _: &str) -> Option<crate::platform::LevelRef> {
            None
        }
    }
    impl crate::platform::prelude::ClientViewClientHost for Client {
        fn set_overlay_message(
            &mut self,
            _: Text,
            _: bool,
        ) -> Result<(), crate::platform::text::TextFormError> {
            Ok(())
        }
    }

    impl Client {
        fn new() -> Self {
            Self(crate::glue::temp_dir::TempDir::new("create-quill"))
        }

        fn files(&self) -> Vec<String> {
            let dir = std::fs::read_dir(self.0.path().join("sunrise-mod-data/create/schematics"));
            let mut files: Vec<String> = dir
                .into_iter()
                .flatten()
                .map(|f| f.unwrap().file_name().into_string().unwrap())
                .collect();
            files.sort();
            files
        }
    }

    fn select(first: Option<[i32; 3]>, second: Option<[i32; 3]>) {
        SELECTION.with_borrow_mut(|s| (s.first, s.second) = (first, second));
    }

    fn selected() -> (Option<[i32; 3]>, Option<[i32; 3]>) {
        SELECTION.with_borrow(|s| (s.first, s.second))
    }

    fn wait(name: &str, convert: bool) {
        let saving = Saving {
            name: name.into(),
            convert,
            area: ([0; 3], [0; 3]),
            structure: Structure::capture([1, 1, 1], []),
            wanted: vec![(0, [0; 3])],
            serial: 7,
            since: std::time::Instant::now(),
            taken: 0,
        };
        SAVING.set(Some(saving));
    }

    #[test]
    fn a_waiting_save_is_written_when_another_starts_or_the_level_goes() {
        let mut host = Client::new();
        wait("first", false);
        let corners = (Some([1; 3]), Some([2; 3]));
        select(corners.0, corners.1);
        save(&mut host, false);
        assert_eq!(host.files(), ["first.nbt"]);
        assert_eq!(selected(), corners);
        wait("left", true);
        leave(&mut host);
        assert_eq!(host.files(), ["first.nbt", "left.nbt"]);
        assert!(SAVING.with_borrow(Option::is_none));
    }

    #[test]
    fn a_selection_started_during_the_wait_stays() {
        let mut host = Client::new();
        for new in [(Some([5; 3]), None), (Some([0; 3]), Some([0; 3]))] {
            wait("area", false);
            select(new.0, new.1);
            settings(&mut host, &7u32.to_le_bytes());
            assert_eq!(selected(), new);
        }
        assert_eq!(host.files().len(), 2);
    }

    #[test]
    fn a_save_told_more_settings_than_it_takes_is_written_without_them() {
        let mut host = Client::new();
        let all = |s: &mut Saving| s.taken = MOST_SETTINGS - 10;
        wait("much", false);
        SAVING.with_borrow_mut(|s| all(s.as_mut().unwrap()));
        let list = Tag::List(vec![Tag::compound([("ScrollOption", Tag::Int(2))])]);
        let list = list.to_network_bytes().unwrap();
        assert!(list.len() > 10);
        // Of another save: nothing is taken.
        settings(&mut host, &[&8u32.to_le_bytes()[..], &list].concat());
        assert!(host.files().is_empty());
        settings(&mut host, &[&7u32.to_le_bytes()[..], &list].concat());
        assert_eq!(host.files(), ["much.nbt"]);
        assert!(SAVING.with_borrow(Option::is_none));
    }

    #[test]
    fn a_save_takes_the_settings_sent_for_its_blocks_in_order() {
        use create_engine::schematic::{Class, PaletteState};
        let stone = PaletteState::new("minecraft:stone".into(), Default::default()).unwrap();
        let cell = |x| ([x, 0, 0], stone.clone(), Class::WithEntity);
        let mut structure = Structure::capture([3, 1, 1], (0..3).map(cell));
        structure.blocks[0].nbt = Some(Nbt::compound([("id", Nbt::Int(1))]));
        let mut saving = Saving {
            name: String::new(),
            convert: false,
            area: ([0; 3], [2, 0, 0]),
            wanted: (0..3).map(|i| (i, [i as i32, 0, 0])).collect(),
            structure,
            serial: 1,
            since: std::time::Instant::now(),
            taken: 0,
        };
        saving.complete(vec![
            Tag::compound([("ScrollOption", Tag::Int(2))]),
            Tag::Compound(Default::default()),
        ]);
        let both = Nbt::compound([("id", Nbt::Int(1)), ("ScrollOption", Nbt::Int(2))]);
        assert_eq!(saving.structure.blocks[0].nbt, Some(both));
        assert_eq!(saving.structure.blocks[1].nbt, None);
        assert_eq!(saving.wanted, [(2, [2, 0, 0])]);
        saving.complete(vec![Tag::compound([("ChassisRange", Tag::Int(5))]); 9]);
        assert!(saving.wanted.is_empty() && saving.structure.blocks[2].nbt.is_some());
    }

    #[test]
    fn the_face_looked_at_is_the_one_crossed() {
        let bb = ([0.0, 0.0, 0.0], [3.0, 3.0, 3.0]);
        // From the north looking south: the north face.
        assert_eq!(
            crossed_face(bb, [1.5, 1.5, -5.0], [0.0, 0.0, 1.0]),
            Some(Dir::North)
        );
        // From inside looking up: the top.
        assert_eq!(
            crossed_face(bb, [1.5, 1.5, 1.5], [0.0, 1.0, 0.0]),
            Some(Dir::Up)
        );
        // Looking away: none.
        assert_eq!(crossed_face(bb, [1.5, 1.5, -5.0], [0.0, 0.0, -1.0]), None);
    }

    #[test]
    fn the_plain_too_large_lines_say_what_the_chat_lines_do() {
        assert_eq!(
            too_large_plain(300_999, 256),
            [
                "Your schematic exceeds limitations specified by the server. (300 KB).",
                "The maximum allowed schematic file size is: 256 KB",
            ]
        );
        for ((key, _, rest), line) in too_large_parts(300_999, 256)
            .into_iter()
            .zip(too_large_lines(300_999, 256))
        {
            let TextContent::Translatable { key: k, .. } = &line.content else {
                panic!("not a translation");
            };
            assert_eq!(k, key);
            assert_eq!(line.children.len(), 1);
            assert_eq!(line.children[0].content, TextContent::Literal(rest));
        }
    }

    #[test]
    fn the_too_large_lines_name_the_size_and_the_limit() {
        let [size, max] = too_large_lines(300_999, 256);
        let TextContent::Translatable { key, .. } = &size.content else {
            panic!("not a translation");
        };
        assert_eq!(key, "create.schematics.uploadTooLarge");
        assert_eq!(
            size.children[0].content,
            TextContent::Literal(" (300 KB).".into())
        );
        let TextContent::Translatable { key, .. } = &max.content else {
            panic!("not a translation");
        };
        assert_eq!(key, "create.schematics.maxAllowedSize");
        assert_eq!(
            max.children[0].content,
            TextContent::Literal(" 256 KB".into())
        );
    }

    #[test]
    fn a_hit_point_names_its_face() {
        assert_eq!(face_of([0, 64, 0], [0.5, 65.0, 0.5]), Dir::Up);
        assert_eq!(face_of([0, 64, 0], [0.0, 64.5, 0.5]), Dir::West);
        assert_eq!(face_of([0, 64, 0], [0.5, 64.5, 1.0]), Dir::South);
    }

    #[test]
    fn a_player_waits_for_their_last_conversion_until_the_world_closes() {
        use crate::glue::subsystem::Subsystem as _;
        for (player, file) in [(1, "a"), (2, "b"), (1, "c")] {
            super::wait(Conversion {
                player,
                dim: 0,
                a: [0; 3],
                b: [0; 3],
                file: file.into(),
            });
        }
        let files = || {
            CONVERSIONS.with_borrow(|all| all.iter().map(|c| c.file.clone()).collect::<Vec<_>>())
        };
        assert_eq!(files(), ["b", "c"]);
        super::super::Schematics.world_closed();
        assert_eq!(files(), [""; 0]);
    }
}
