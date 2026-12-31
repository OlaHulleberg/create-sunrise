//! A value box's value on the face of the block looked at (`ScrollValueRenderer` with
//! `ValueBox.TextValueBox.renderContents`): the number a creative motor, a rotation speed
//! controller, a valve handle or a brass diode is set to, drawn by the block's own block entity (the kinetic
//! one) on the box of the face looked at, whether the box itself is hovered or not. The client
//! asks the server for the setting while it looks at such a block (the question a board asks,
//! `create:value_settings` with the position alone), every half second; the server sends the
//! block entity again with a count of the looks (`values::LOOKS`), as a kept block entity is drawn
//! anew only when its data changes, and once more when the client looks away.
//!
//! The icon boxes (`IconValueBox`: bearings', pistons', arms', tunnels' modes) are drawn as world
//! quads with the icon atlas (`hud::value_box_outline`). Logistics, processing and factory gauge
//! renderers draw filter items with `BlockEntityDrawContext::item`. A chassis' range is world text
//! ([`chassis_ranges`]): Ctrl shows its whole group's, and no block entity but the one looked at
//! is drawn anew. This module does not draw
//! filter counts or the ejector's number.

use super::super::net;
use super::board::block_at;
use super::values::{self, VALUE_SETTINGS};
use crate::platform::text::TextStyle;
use crate::platform::{BlockEntityDrawContext, ClientHost, CrosshairTarget, Text};
use create_engine::Block as B;
use create_engine::kinetics::Dir;
use std::cell::Cell;

thread_local! {
    /// The block looked at last tick, and when its setting was last asked for.
    static LOOKED: Cell<Option<[i32; 3]>> = const { Cell::new(None) };
    static ASKED: Cell<Option<([i32; 3], u32)>> = const { Cell::new(None) };
    /// The block whose value was drawn last: drawn again once more when it is no longer looked
    /// at, without it.
    static DRAWN: Cell<Option<[i32; 3]>> = const { Cell::new(None) };
}

/// The blocks whose value box shows a number, and how it reads (`withFormatter`).
fn text_of(block: B, value: i32, degrees: &str) -> Option<String> {
    match block {
        // `KineticScrollValueBehaviour`: the speed without its sign.
        B::CreativeMotor | B::RotationSpeedController => Some(value.abs().to_string()),
        // `ValveHandleScrollValueBehaviour`: the angle in degrees.
        b if create_engine::dye::is_valve_handle(b) => Some(format!("{}{degrees}", value.abs())),
        // `BrassDiodeBlockEntity.format`: ticks, seconds or minutes.
        B::PulseRepeater | B::PulseExtender | B::PulseTimer => Some(if value < 60 {
            format!("{value}t")
        } else if value < 20 * 60 {
            format!("{}s", value / 20)
        } else {
            format!("{}m", value / 20 / 60)
        }),
        _ => None,
    }
}

/// The block and face the crosshair is on.
fn looked(host: &dyn ClientHost) -> Option<([i32; 3], Dir)> {
    let Some(CrosshairTarget::Block { pos, hit, .. }) = host.crosshair_target() else {
        return None;
    };
    Some(([pos.x, pos.y, pos.z], Dir::from_offset(hit.face)?))
}

fn shown_block(host: &dyn ClientHost, pos: [i32; 3]) -> Option<B> {
    let block = super::super::redstone::client_block_of(host, pos)?;
    text_of(block, 0, "").map(|_| block)
}

/// Each client tick: asks for the setting of the block looked at, when it shows one.
pub(super) fn tick(host: &mut dyn ClientHost) {
    let target = looked(host).map(|(p, _)| p);
    let before = LOOKED.replace(target);
    // A block whose value was drawn and is no longer looked at is sent again too, to be drawn
    // without it.
    if let Some(old) = before.filter(|b| Some(*b) != target && DRAWN.get() == Some(*b)) {
        net::send_to_server(host, VALUE_SETTINGS, &values::encode(&old));
    }
    // An option box's icon is drawn from its setting too (`hud::value_box_outline`).
    let icons = |p: [i32; 3]| {
        super::super::redstone::client_block_of(host, p)
            .is_some_and(|b| !super::values::option_icons(b).is_empty())
    };
    let Some(pos) = target.filter(|p| {
        shown_block(host, *p).is_some()
            || icons(*p)
            || super::addon_settings::is_client_value_block(host, *p)
    }) else {
        return;
    };
    let due = match ASKED.get() {
        Some((at, ticks)) if at == pos => {
            ASKED.set(Some((at, ticks + 1)));
            (ticks + 1) % 10 == 0
        }
        _ => {
            ASKED.set(Some((pos, 0)));
            true
        }
    };
    if due {
        net::send_to_server(host, VALUE_SETTINGS, &values::encode(&pos));
    }
}

/// Whether the block entity at `pos` must be drawn again this frame: it is looked at, or its
/// value was drawn and it no longer is.
pub(crate) fn animated(pos: [i32; 3]) -> bool {
    LOOKED.get() == Some(pos) || DRAWN.get() == Some(pos)
}

/// Where `TextValueBox.renderContents` puts a number `width` wide, in its box scaled by 3 across,
/// and its scale there.
struct NumberLayout {
    at: [f32; 3],
    scale: f32,
}

fn number_layout(width: f32) -> NumberLayout {
    let line = 9.0;
    let single = width < 10.0;
    let mut scale = line / width.max(1.0);
    if single {
        scale /= 2.0;
    }
    let margin = (width - line) / 2.0;
    let (x, y) = if single {
        ((width / 2.0).floor(), -margin)
    } else {
        (0.0, margin)
    };
    NumberLayout {
        at: [-4.0 + x * scale, -3.75 + y * scale, 5.0],
        scale,
    }
}

fn styled(text: String) -> Text {
    Text::literal(text).with_style(TextStyle::default())
}

/// `ValueBox.render` for the value of the block at `pos`, if it is looked at: on the box of the
/// face looked at, the number (`TextValueBox.renderContents`, `drawInBatch8xOutline` in 0xEDEDED
/// ringed with 0x333333, full bright).
pub(crate) fn draw(host: &dyn ClientHost, pos: [i32; 3], draw: &mut dyn BlockEntityDrawContext) {
    let Some((at, side)) = looked(host).filter(|(p, _)| *p == pos) else {
        if DRAWN.get() == Some(pos) {
            DRAWN.set(None);
        }
        return;
    };
    let Some(block) = shown_block(host, at) else {
        return;
    };
    let facing = host
        .level(host.dimension())
        .and_then(|l| l.block_state(host, pos))
        .and_then(|state| super::super::client_state(host, state))
        .and_then(|(_, info)| info.facing);
    let diode = matches!(block, B::PulseRepeater | B::PulseExtender | B::PulseTimer);
    let Some(value) = super::board::seen(host, pos) else {
        return;
    };
    let degrees = host
        .translate("create.generic.unit.degrees")
        .unwrap_or_else(|| "°".to_owned());
    let Some(text) = text_of(block, value, &degrees) else {
        return;
    };
    // Read before borrowing the table: `client_active` borrows it itself.
    let active = values::client_active(host, pos);
    let Some(slot) = super::super::client_table(host, |t| {
        values::value_box_slot(
            t,
            |p| block_at(host, p),
            crate::glue::logistics::client::ejector_charged,
            pos,
            side,
            active,
        )
    })
    .flatten() else {
        return;
    };
    DRAWN.set(Some(pos));
    let text = styled(text);
    let width = draw.text_width(&text);
    // `AngleHelper.horizontalAngle(side) + 180` about y, then 90 (up) or 270 (down) about x; a
    // diode's box (`BrassDiodeScrollSlot`) lies on it, turned by its facing.
    let horizontal = |d: Dir| -> f32 {
        match d {
            Dir::South => 0.0,
            Dir::East => 90.0,
            Dir::North => 180.0,
            Dir::West => 270.0,
            Dir::Up | Dir::Down => 0.0,
        }
    };
    let (horizontal, pitch) = if diode {
        (horizontal(facing.unwrap_or(Dir::North)), 90.0)
    } else {
        let pitch: f32 = match side {
            Dir::Up => 90.0,
            Dir::Down => 270.0,
            _ => 0.0,
        };
        (horizontal(side), pitch)
    };
    draw.push();
    draw.translate([slot[0] as f32, slot[1] as f32, slot[2] as f32]);
    draw.rotate_about([0.0, 1.0, 0.0], horizontal + 180.0, [0.0; 3]);
    draw.rotate_about([1.0, 0.0, 0.0], pitch, [0.0; 3]);
    // `ValueBoxTransform.getScale` (0.5), then `-getFontScale` (1/64).
    let s = 0.5 / 64.0;
    draw.scale([-s, -s, -s]);
    draw.scale([3.0, 3.0, 1.0]);
    let layout = number_layout(width);
    draw.translate(layout.at);
    draw.scale([layout.scale; 3]);
    // A diode's box draws plain text in its own colour (`getOverrideColor`).
    if diode {
        let _ = draw.text(&text, [0.0, 0.0], 0x592424, true, None);
    } else {
        let _ = draw.text(&text, [0.0, 0.0], 0xEDEDED, true, Some(0x333333));
    }
    draw.pop();
}

/// The ranges on the value boxes of the chassis looked at, or of its whole group with Ctrl held
/// (`ScrollValueRenderer.tick`), on the side looked at.
pub(super) fn chassis_ranges(
    host: &dyn ClientHost,
    event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
) {
    let Some((at, side)) = looked(host) else {
        return;
    };
    crate::glue::contraptions::chassis::with_boxes(at, side, |(pos, range)| {
        let slot = create_engine::board::centred_slot(side);
        if let Some(frame) = super::hud::BoxFrame::of(host, pos, side, slot, 0.5) {
            world_number(event, &frame, &styled(range.to_string()));
        }
    });
}

/// Draws a number on a value box's frame as world text (`TextValueBox.renderContents` in
/// `ScrollValueRenderer`): `drawInBatch8xOutline` in 0xEDEDED ringed with 0x333333, full bright.
fn world_number(
    event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
    frame: &super::hud::BoxFrame,
    text: &Text,
) {
    let width = event.draw.text_width(text);
    let origin = frame.world([0.0; 3]);
    let layout = number_layout(width);
    // The frame's axes under `-getFontScale` (1/64) and the number's own scale and place.
    let font = |p: [f32; 3]| {
        let local = [0, 1, 2].map(|i| {
            let scale = if i == 2 { 1.0 } else { 3.0 };
            -f64::from(p[i] * layout.scale + layout.at[i]) * scale / 64.0
        });
        frame.world(local)
    };
    let zero = font([0.0; 3]);
    let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|a| {
        let p = font(a);
        [0, 1, 2].map(|i| (p[i] - zero[i]) as f32)
    });
    let pose = std::array::from_fn(|i| {
        let (row, column) = (i / 4, i % 4);
        match axes.get(column) {
            Some(a) => a[row],
            None => (zero[row] - origin[row]) as f32,
        }
    });
    let options = crate::platform::WorldTextOptions::default()
        .with_color(0xFFED_EDED)
        .with_outline(0xFF33_3333)
        .with_glowing();
    let _ = event.draw.text(origin, pose, text, options);
}

/// Draws the value text of the addon block looked at, on each active value box on the face looked
/// at (`ScrollValueRenderer` with `ValueBox.TextValueBox`), or the icon of the option picked
/// (`IconValueBox`).
pub(super) fn addon_values(
    host: &dyn ClientHost,
    event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
) {
    let Some((pos, side)) = looked(host) else {
        return;
    };
    let wrench = crate::glue::interaction::wrench_in_hand(host);
    for box_ in super::addon_settings::client_boxes_on_side(host, pos, side, wrench) {
        let entry = &box_.entry;
        let Some(value) = super::board::seen_of(host, pos, entry.key) else {
            continue;
        };
        let Some(frame) = super::hud::BoxFrame::of(host, pos, side, box_.slot, box_.scale) else {
            return;
        };
        let frame = frame.turned(box_.turn);
        if let Some(cell) = entry.icon(value) {
            super::hud::option_icon(host, event, &frame, cell);
            continue;
        }
        let text = entry.format(entry.spec.clamp(value));
        world_number(event, &frame, &styled(text));
    }
}
