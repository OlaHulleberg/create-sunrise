//! Draws Create's menu (`CreateMainMenuScreen`) and Catnip's settings' screens with Create's own textures and models.

use super::{Models, State};
use crate::glue::lang::{translated, translated_with};
use crate::platform::client::widgets::TextEdit;
use crate::platform::text::TextStyle;
use crate::platform::{
    ClientHost, DrawContext, Gui3dSubject, Gui3dView, GuiBlitRegion, GuiVertex, Identifier, Text,
};
use create_engine::config::toml::Datum;
use create_engine::settings_screen::{
    Act, Answer, Ask, Index, Layout, Line, Page, Part, Rect, Row, Screen, Widget, bounds, comment,
    label, table_label,
};
use std::sync::RwLock;

/// `AbstractSimiWidget`'s and `UIRenderHelper`'s colours, from the top (or the left) to the bottom.
type Colours = [u32; 2];
const IDLE: Colours = [0xDD8A_B6D6, 0x908A_B6D6];
const HOVER: Colours = [0xFF9A_BBD3, 0xD09A_BBD3];
const DISABLED: Colours = [0x8090_9090, 0x6090_9090];
const SUCCESS: Colours = [0xCC88_F788, 0xCC20_CC20];
const FAIL: Colours = [0xCCF7_8888, 0xCCCC_2020];
const TEXT: Colours = [0xFFEE_EEEE, 0xFFA3_A3A3];
const DARKER: Colours = [0xFFA3_A3A3, 0xFF80_8080];
const STRONG: Colours = [0xFF8A_B6D6, 0xFF6E_92AB];
const TITLE: [u32; 3] = [0xFFC6_9FBC, 0xFFF6_B8BB, 0xFFFB_F994];

/// `BoxElement`'s backgrounds.
const SEE_THROUGH: u32 = 0xDD00_0000;
const FLAT: u32 = 0xFF00_0000;

/// `PonderGuiTextures`, whose icons Create's `icons.png` has too: columns of its eleventh row, and `ICON_CONFIRM`.
const ICONS: &str = "create:gui/icons";
const UNLOCKED: [f32; 2] = [0.0, 160.0];
const LOCKED: [f32; 2] = [16.0, 160.0];
const DISCARD: [f32; 2] = [32.0, 160.0];
const SAVE: [f32; 2] = [48.0, 160.0];
const RESET: [f32; 2] = [64.0, 160.0];
const BACK: [f32; 2] = [80.0, 160.0];
const PREVIOUS: [f32; 2] = [96.0, 160.0];
const NEXT: [f32; 2] = [112.0, 160.0];
const DISABLE: [f32; 2] = [128.0, 160.0];
const OPEN: [f32; 2] = [144.0, 160.0];
const CONFIRM: [f32; 2] = [0.0, 16.0];

const COGWHEELS: [&str; 2] = ["create:block/large_cogwheel", "create:block/cogwheel"];
static BAKED: RwLock<Models> = RwLock::new([None; 2]);

pub(super) fn standalone_models(models: &mut Vec<String>) {
    models.extend(COGWHEELS.map(str::to_owned));
}

pub(super) fn models_baked(host: &dyn ClientHost) {
    let model = |id| {
        let id = Identifier::parse(id).ok()?;
        host.render_assets().model(&id).ok()
    };
    *BAKED.write().unwrap_or_else(|e| e.into_inner()) = COGWHEELS.map(model);
}

/// The cogwheel behind the settings (`ConfigScreen.cogSpin`), which a change or the wheel pushes.
#[derive(Default)]
pub(super) struct Spin {
    angle: f32,
    before: f32,
    speed: f32,
    push: f32,
    ticks: u8,
}

impl Spin {
    /// `PhysicalFloat.bump(3, force)`.
    pub(super) fn bump(&mut self, force: f32) {
        if force != 0.0 {
            (self.push, self.ticks) = (force, 3);
        }
    }

    pub(super) fn tick(&mut self) {
        if self.ticks > 0 {
            self.speed += self.push;
            self.ticks -= 1;
        }
        self.speed = ((self.speed + 0.2) * 0.7).clamp(-10.0, 10.0);
        self.before = self.angle;
        self.angle += self.speed;
        if self.angle.abs() > 360.0 {
            let turn = self.angle.trunc() - self.angle.trunc() % 360.0;
            self.angle -= turn;
            self.before -= turn;
        }
    }

    fn at(&self, partial: f32) -> f32 {
        self.before + (self.angle - self.before) * partial
    }
}

/// The list's bar.
pub(super) struct Bar {
    pub track: Rect,
    pub top: f32,
    pub height: f32,
}

/// `AbstractSelectionList`'s bar, where `ConfigScreenList.getScrollbarPosition` puts it.
pub(super) fn bar(layout: &Layout, scroll: f32) -> Option<Bar> {
    let [x, y, w, h] = layout.list;
    (layout.most > 0.0).then(|| {
        let height = (h * h / (h + layout.most)).floor().clamp(32.0, h - 8.0);
        let at = scroll.clamp(0.0, layout.most) / layout.most;
        Bar {
            track: [x + w - 6.0, y, 6.0, h],
            top: y + (at * (h - height)).floor(),
            height,
        }
    })
}

/// The setting whose label `mouse` is on.
pub(super) fn labelled(layout: &Layout, mouse: [f32; 2]) -> Option<Index> {
    match line_at(layout, mouse)?.row {
        Row::Setting(i) => Some(i),
        Row::Table(_) => None,
    }
}

fn line_at(layout: &Layout, [mx, my]: [f32; 2]) -> Option<&Line> {
    let [_, top, _, height] = layout.list;
    let shown = my >= top && my < top + height;
    let mut lines = layout.lines.iter().filter(|_| shown);
    lines.find(|l| {
        let [x, y, _, h] = l.rect;
        mx > x && mx < x + l.label + 10.0 && my > y + 5.0 && my < y + h - 5.0
    })
}

pub(super) fn full_name(screen: &Screen, i: Index) -> String {
    let e = screen.setting(i).0;
    let part = screen.part().map_or("", Part::name);
    format!("create:{part}.{}.{}", e.section, e.name)
}

/// The characters of `edit` a field `room` wide shows, the cursor among them.
fn shown_part(width: &dyn Fn(&str) -> f32, edit: &TextEdit, room: f32) -> std::ops::Range<usize> {
    let chars: Vec<char> = edit.value.chars().collect();
    let wide = |a: usize, b: usize| width(&chars[a..b].iter().collect::<String>());
    let cursor = edit.cursor.min(chars.len());
    let start = (0..cursor)
        .find(|&a| wide(a, cursor) <= room)
        .unwrap_or(cursor);
    let end = (cursor..=chars.len())
        .rev()
        .find(|&b| wide(start, b) <= room);
    start..end.unwrap_or(cursor)
}

/// The place in the text of the field at `rect` that a click at `x` puts the cursor.
pub(super) fn character(host: &dyn ClientHost, edit: &TextEdit, rect: Rect, x: f32) -> usize {
    let width = |s: &str| host.text_width(&Text::literal(s)) as f32;
    let shown = shown_part(&width, edit, rect[2] - 8.0);
    let text: Vec<char> = edit.value.chars().collect();
    let upto = |n: usize| width(&text[shown.start..n].iter().collect::<String>());
    let at = shown
        .clone()
        .find(|&n| (upto(n) + upto(n + 1)) / 2.0 > x - rect[0] - 4.0);
    at.unwrap_or(shown.end)
}

pub(super) fn button(draw: &mut dyn DrawContext, rect: Rect, lit: bool) {
    let sprite = match lit {
        true => "widget/button_highlighted",
        false => "widget/button",
    };
    draw.sprite_whole(sprite, rect, None);
}

// ---------------------------------------------------------------------------------------------
// Catnip's shapes

fn mixed([a, b]: Colours, t: f32) -> u32 {
    let channel = |shift: u32| {
        let [a, b] = [a, b].map(|c| (c >> shift & 0xFF) as f32);
        ((a + (b - a) * t.clamp(0.0, 1.0)).round() as u32) << shift
    };
    [0, 8, 16, 24].map(channel).into_iter().sum()
}

fn faded(argb: u32, by: f32) -> u32 {
    let alpha = ((argb >> 24) as f32 * by) as u32;
    alpha << 24 | (argb & 0xFF_FFFF)
}

/// `rect` from the first colour on its left to the second on its right.
fn across([x, y, w, h]: Rect, [left, right]: Colours) -> [[GuiVertex; 3]; 2] {
    let at = |x: f32, y: f32, argb: u32| GuiVertex { pos: [x, y], argb };
    let (a, b) = (at(x, y, left), at(x, y + h, left));
    let (c, d) = (at(x + w, y, right), at(x + w, y + h, right));
    [[a, b, c], [c, b, d]]
}

/// `BoxElement`: its background and border lie around `rect`.
fn framed(draw: &mut dyn DrawContext, rect: Rect, background: u32, [top, bottom]: Colours) {
    let [x, y, w, h] = [rect[0] - 3.0, rect[1] - 3.0, rect[2] + 6.0, rect[3] + 6.0];
    draw.fill([x, y - 1.0, w, 1.0], background);
    draw.fill([x, y + h, w, 1.0], background);
    draw.fill([x - 1.0, y, 1.0, h], background);
    draw.fill([x + w, y, 1.0, h], background);
    draw.fill([x, y, w, h], background);
    draw.fill([x, y, w, 1.0], top);
    draw.fill([x, y + h - 1.0, w, 1.0], bottom);
    draw.fill_gradient([x, y + 1.0, 1.0, h - 2.0], top, bottom);
    draw.fill_gradient([x + w - 1.0, y + 1.0, 1.0, h - 2.0], top, bottom);
}

/// `UIRenderHelper.streak` from `x`, to the left where `length` is below 0, about the height `y`.
pub(in crate::glue) fn streak(
    draw: &mut dyn DrawContext,
    x: f32,
    y: f32,
    breadth: f32,
    length: f32,
    argb: u32,
) {
    let streak = streak_shape([x, y], breadth, length, argb);
    let _ = draw.draw_gui(&mut |canvas| canvas.triangles(&streak));
}

/// The triangles of a [`streak`].
pub(in crate::glue) fn streak_shape(
    [x, y]: [f32; 2],
    breadth: f32,
    length: f32,
    argb: u32,
) -> Vec<[GuiVertex; 3]> {
    let half = (breadth / 2.0).floor();
    let ends = [(0.0, 0.625), (0.5, 0.5), (0.75, 0.0625), (1.0, 0.0)];
    let parts = ends.windows(2).flat_map(|pair| {
        let [from, to] = [pair[0], pair[1]].map(|(at, by)| (x + length * at, faded(argb, by)));
        let (left, right) = if length < 0.0 { (to, from) } else { (from, to) };
        let rect = [left.0, y - half, right.0 - left.0, half * 2.0];
        across(rect, [left.1, right.1])
    });
    parts.collect()
}

/// An icon, its white taking the colours from the top down.
fn icon(draw: &mut dyn DrawContext, [u, v]: [f32; 2], [x, y]: [f32; 2], colours: Colours) {
    for i in 0..4 {
        let down = i as f32 * 4.0;
        let tint = mixed(colours, (i as f32 + 0.5) / 4.0);
        draw.sprite(
            ICONS,
            [u, v + down, 16.0, 4.0],
            [x, y + down, 16.0, 4.0],
            Some(tint),
        );
    }
}

/// Text whose letters take the colours from the left on, over `width`.
fn gradient(
    draw: &mut dyn DrawContext,
    text: &str,
    [x, y]: [f32; 2],
    width: f32,
    colours: Colours,
) {
    let mut before = String::new();
    for c in text.chars() {
        let at = draw.text_width(&before);
        let mut letter = [0; 4];
        let colour = mixed(colours, at / width.max(1.0));
        draw.text(c.encode_utf8(&mut letter), [x + at, y], colour, false);
        before.push(c);
    }
}

fn centred(draw: &mut dyn DrawContext, text: &str, x: f32, y: f32, argb: u32, shadow: bool) {
    let half = (draw.text_width(text) / 2.0).floor();
    draw.text(text, [x - half, y], argb, shadow);
}

/// `text`, cut off with dots where it is wider than `room`.
fn cut(draw: &dyn DrawContext, text: &str, room: f32) -> String {
    if draw.text_width(text) <= room {
        return text.to_owned();
    }
    let mut short = text.to_owned();
    while !short.is_empty() && draw.text_width(&short) + draw.text_width("...") > room {
        short.pop();
    }
    short + "..."
}

/// `EditBox` with Catnip's hint.
fn field(
    draw: &mut dyn DrawContext,
    rect: Rect,
    edit: Option<&TextEdit>,
    text: &str,
    colour: u32,
    hint: &str,
) {
    let sprite = match edit {
        Some(_) => "widget/text_field_highlighted",
        None => "widget/text_field",
    };
    draw.sprite_whole(sprite, rect, None);
    let (x, y) = (rect[0] + 4.0, rect[1] + ((rect[3] - 8.0) / 2.0).floor());
    if text.is_empty() {
        draw.text(hint, [x + 1.0, y], faded(TEXT[0], 0.6), true);
    }
    let still = TextEdit::new(super::MOST_TYPED);
    let room = rect[2] - 8.0;
    let Some(edit) = edit else {
        let mut first = still;
        first.set_value(text);
        first.set_cursor(0, false);
        let shown = shown_part(&|s| draw.text_width(s), &first, room);
        let shown: String = text.chars().take(shown.end).collect();
        return draw.text(&shown, [x, y], colour, true);
    };
    let shown = shown_part(&|s| draw.text_width(s), edit, room);
    let chars: Vec<char> = edit.value.chars().collect();
    let part = |a: usize, b: usize| chars[a..b].iter().collect::<String>();
    draw.text(&part(shown.start, shown.end), [x, y], colour, true);
    let (from, to) = edit.selected();
    let (from, to) = (from.max(shown.start), to.min(shown.end));
    let cursor = x + draw.text_width(&part(
        shown.start,
        edit.cursor.clamp(shown.start, shown.end),
    ));
    if from < to {
        let start = x + draw.text_width(&part(shown.start, from));
        let wide = draw.text_width(&part(from, to));
        draw.fill([start, y - 1.0, wide, 10.0], 0x8000_00FF);
    }
    if (crate::glue::trains::gui::millis() / 300).is_multiple_of(2) {
        draw.fill([cursor, y - 1.0, 1.0, 10.0], 0xFFD0_D0D0);
    }
}

/// `ConfigScreen.shadowElement`: the shadow of a cogwheel as Create's block is seen there, tilted and leaning. The
/// game's API draws a model in its own colours only, so this wheel's shape is the port's, not Create's model.
fn shadow(draw: &mut dyn DrawContext, angle: f32) {
    const TEETH: usize = 16;
    const COLUMNS: usize = 220;
    const BLOCK: f32 = 200.0;
    let tilt = 22.5_f32.to_radians();
    let (flat, up) = (tilt.sin(), tilt.cos());
    let mut rim = Vec::new();
    for tooth in 0..TEETH {
        for (at, radius) in [(0.0, 0.9), (0.45, 0.9), (0.55, 1.06), (0.9, 1.06)] {
            let turn = (tooth as f32 + at) / TEETH as f32 * std::f32::consts::TAU;
            let (sin, cos) = (turn + angle.to_radians()).sin_cos();
            rim.push([cos * radius * BLOCK, sin * radius * BLOCK * flat]);
        }
    }
    let thick = 0.14 * BLOCK * up;
    let shaft = [0.125 * BLOCK, 0.5 * BLOCK * up];
    // The wheel from its highest to its lowest in each column.
    let column = |x: f32| {
        let ends = rim.iter().zip(rim.iter().cycle().skip(1));
        let mut range: Option<[f32; 2]> = None;
        for (a, b) in ends.filter(|(a, b)| (a[0] <= x) != (b[0] <= x)) {
            let y = a[1] + (b[1] - a[1]) * (x - a[0]) / (b[0] - a[0]);
            let [low, high] = range.unwrap_or([y, y]);
            range = Some([low.min(y), high.max(y)]);
        }
        let [mut low, mut high] = range.map(|[l, h]| [l - thick, h + thick])?;
        if x.abs() <= shaft[0] {
            (low, high) = (low.min(-shaft[1]), high.max(shaft[1]));
        }
        Some([low, high])
    };
    let middle = draw.size().map(|v| v / 2.0);
    let (sin, cos) = tilt.sin_cos();
    let at = |x: f32, y: f32| GuiVertex {
        pos: [middle[0] + x * cos - y * sin, middle[1] + x * sin + y * cos],
        argb: 0x6000_0000,
    };
    let reach = 1.1 * BLOCK;
    let step = 2.0 * reach / COLUMNS as f32;
    let mut triangles = Vec::with_capacity(2 * COLUMNS);
    let mut before: Option<(f32, [f32; 2])> = None;
    for i in 0..=COLUMNS {
        let x = i as f32 * step - reach;
        let now = column(x).map(|range| (x, range));
        if let (Some((x0, [a, b])), Some((x1, [c, d]))) = (before, now) {
            triangles.push([at(x0, a), at(x0, b), at(x1, c)]);
            triangles.push([at(x1, c), at(x0, b), at(x1, d)]);
        }
        before = now;
    }
    let _ = draw.draw_gui(&mut |canvas| canvas.triangles(&triangles));
}

// ---------------------------------------------------------------------------------------------
// The screens

fn styled(text: impl Into<String>, colour: &str) -> Text {
    let mut style = TextStyle::default();
    style.color = Some(colour.to_owned());
    Text::literal(text).with_style(style)
}

/// `FontHelper.cutTextComponent`: gray lines 200 wide.
fn explained(draw: &dyn DrawContext, text: &str) -> Vec<Text> {
    let lines = draw.wrap_text(&styled(text, "gray"), 200.0);
    lines.unwrap_or_default()
}

pub(super) fn settings(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    s: &State,
    mouse: [f32; 2],
) {
    let size = draw.size();
    let layout = s.layout(host);
    let screen = &s.screen;
    // `ConfirmationScreen` draws the page under it as if the pointer were elsewhere.
    let page_mouse = match screen.ask {
        Some(_) => [-1.0; 2],
        None => mouse,
    };
    let tips = match &screen.page {
        Page::Menu => {
            menu(host, draw, s, &layout, page_mouse);
            Vec::new()
        }
        _ => {
            let colour = if screen.access.in_world {
                0xB028_2C34
            } else {
                0x9028_2C34
            };
            draw.fill([0.0, 0.0, size[0], size[1]], colour);
            shadow(draw, s.spin.at(s.partial));
            match screen.page {
                Page::Parts => parts(host, draw, screen, &layout, page_mouse),
                _ => table(host, draw, s, &layout, page_mouse),
            }
        }
    };
    if let Some(why) = &s.notice {
        let why = host.text_string(why);
        let why = cut(draw, &why, size[0] - 20.0);
        centred(draw, &why, size[0] / 2.0, 3.0, FAIL[0] | 0xFF00_0000, true);
    }
    if let Some(ask) = &screen.ask {
        question(host, draw, screen, ask, &layout, mouse);
    } else if !tips.is_empty() {
        let _ = draw.gui_tooltip(&tips, mouse);
    }
}

fn over([x, y, w, h]: Rect, pad: f32, at: [f32; 2]) -> bool {
    x - pad <= at[0] && y - pad <= at[1] && at[0] < x + w + pad && at[1] < y + h + pad
}

/// Whether the widget is lit: the pointer or the keyboard's focus is on it.
fn lit(screen: &Screen, layout: &Layout, w: &Widget, mouse: [f32; 2]) -> bool {
    w.on && (screen.focus.as_ref() == Some(&w.act)
        || screen.hit(layout, mouse).as_ref() == Some(&w.act))
}

fn colours(w: &Widget, lit: bool) -> Colours {
    match (w.on, lit) {
        (false, _) => DISABLED,
        (true, true) => HOVER,
        (true, false) => IDLE,
    }
}

/// `CreateMainMenuScreen.renderWindow`.
fn menu(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    s: &State,
    layout: &Layout,
    mouse: [f32; 2],
) {
    let [w, h] = draw.size();
    let x = (w / 2.0).floor();
    draw.fill_gradient([0.0, 0.0, w, h], 0x6010_1010, 0x7010_1010);
    let since = s.opened.elapsed().as_secs_f32().min(1.0);
    let out = since * since / 2.0 + 0.5;
    let turn = (crate::glue::trains::gui::millis() % 23_040) as f32;
    let baked = *BAKED.read().unwrap_or_else(|e| e.into_inner());
    for side in [1.0, -1.0] {
        let wheels = [
            ([0.5 - 1.75 * out, -0.457], turn / 32.0 * side),
            ([-0.5 - 1.75 * out, 0.25], turn / -16.0 * side + 22.5),
        ];
        for (model, (at, angle)) in baked.iter().zip(wheels) {
            let Some(model) = *model else { continue };
            let at = [x + at[0] * 24.0 * side, 60.0 + at[1] * 24.0 * side];
            let view = Gui3dView::new(at, 24.0, wheel(angle, side));
            let _ = draw.model_3d(Gui3dSubject::Model(model), view);
        }
    }
    picture(
        draw,
        "create:textures/gui/logo.png",
        [x - 32.0, 32.0, 64.0, 64.0],
    );
    let bold = |text: String, colour: u32| {
        let mut style = TextStyle::default();
        style.bold = Some(true);
        style.color = Some(format!("#{:06X}", colour & 0xFF_FFFF));
        Text::literal(text).with_style(style)
    };
    let name = bold("Create".into(), 0xE4_BB67);
    let version = bold(format!(" v{}", env!("CARGO_PKG_VERSION")), 0xFF_FFFF);
    let wide = draw.text_width_styled(&name);
    let long = wide + draw.text_width_styled(&version);
    let from = x - (long / 2.0).floor();
    let half = (long / 2.0 + 4.0).ceil().max(64.0);
    let sign = [x - half, 88.0, half * 2.0, 11.0];
    framed(draw, sign, 0x8800_0000, [0x0100_0000; 2]);
    let _ = draw.draw_gui(&mut |canvas| {
        canvas.text(&name, [from, 89.0], u32::MAX, true)?;
        canvas.text(&version, [from + wide, 89.0], u32::MAX, true)
    });
    for w in &layout.widgets {
        button(draw, w.rect, lit(&s.screen, layout, w, mouse));
        let [bx, by, bw, bh] = w.rect;
        let key = match w.act {
            Act::Return => "create.menu.return",
            Act::Configure => "create.menu.configure",
            Act::ReportBugs => "create.menu.report_bugs",
            Act::Support => "create.menu.support",
            Act::CurseForge | Act::Modrinth => {
                let (name, side) = match w.act {
                    Act::CurseForge => ("curseforge", 256.0 * 0.085),
                    _ => ("modrinth", 256.0 * 0.0575),
                };
                let at = [bx + (bw - side) / 2.0, by + (bh - side) / 2.0, side, side];
                picture(
                    draw,
                    &format!("create:textures/gui/platform_icons/{name}.png"),
                    at,
                );
                continue;
            }
            _ => continue,
        };
        let text = translated(host, key);
        let text = Text::literal(text);
        let _ = draw.scrolling_text(&text, [bx + 2.0, by, bw - 4.0, bh], u32::MAX);
    }
    let over = s.screen.hit(layout, mouse);
    let tip = match over {
        Some(Act::CurseForge) => bold("CurseForge".into(), 0xFC_785C),
        Some(Act::Modrinth) => bold("Modrinth".into(), 0x3F_D32B),
        _ => return,
    };
    let _ = draw.gui_tooltip(&[tip], mouse);
}

/// A cogwheel turned by `angle` about its axis and tilted by 45 degrees; upside down on the left side.
fn wheel(angle: f32, side: f32) -> [f32; 12] {
    let (sin, cos) = angle.to_radians().sin_cos();
    let half = std::f32::consts::FRAC_1_SQRT_2;
    [
        side * cos,
        0.0,
        side * sin,
        0.0,
        side * -half * sin,
        side * half,
        side * half * cos,
        0.0,
        -half * sin,
        -half,
        half * cos,
        0.0,
    ]
}

/// A whole square texture of Create's.
fn picture(draw: &mut dyn DrawContext, id: &str, rect: Rect) {
    let Ok(id) = Identifier::parse(id) else {
        return;
    };
    let whole = GuiBlitRegion::new([0.0; 2], [256; 2], [256; 2]);
    let _ = draw.draw_gui(&mut |canvas| canvas.texture(&id, rect, whole, u32::MAX));
}

fn boxed_text(draw: &mut dyn DrawContext, w: &Widget, text: &str, lit: bool) {
    let c = colours(w, lit);
    framed(draw, w.rect, SEE_THROUGH, c);
    let [x, y, wide, h] = w.rect;
    let text = cut(draw, text, wide - 4.0);
    let y = y + (h / 2.0).floor() - 4.0;
    centred(
        draw,
        &text,
        x + (wide / 2.0).floor(),
        y,
        mixed(c, 0.5),
        false,
    );
}

fn boxed_icon(draw: &mut dyn DrawContext, w: &Widget, sprite: [f32; 2], c: Colours) {
    framed(draw, w.rect, SEE_THROUGH, c);
    icon(draw, sprite, [w.rect[0] + 2.0, w.rect[1] + 2.0], c);
}

/// `BaseConfigScreen`.
fn parts(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    screen: &Screen,
    layout: &Layout,
    mouse: [f32; 2],
) -> Vec<Text> {
    let size = draw.size();
    let [x, y] = size.map(|v| (v / 2.0).floor());
    framed(
        draw,
        [-5.0, y - 110.0, size[0] + 10.0, 39.0],
        SEE_THROUGH,
        IDLE,
    );
    let title = translated(host, "catnip.ui.other_mods_config_title");
    centred(draw, &title, x, y - 105.0, STRONG[0], true);
    let name = "Create";
    let wide = draw.text_width(name) * 2.0;
    let mut before = String::new();
    for c in name.chars() {
        let at = x - wide / 2.0 + draw.text_width(&before) * 2.0;
        let part = (at - x + size[0] / 2.0) / size[0] * 2.0;
        let colour = match part < 1.0 {
            true => mixed([TITLE[0], TITLE[1]], part),
            false => mixed([TITLE[1], TITLE[2]], part - 1.0),
        };
        draw.text_scaled(&c.to_string(), [at, y - 91.0], 2.0, colour, false);
        before.push(c);
    }
    let mut tips = Vec::new();
    for w in &layout.widgets {
        let lit = lit(screen, layout, w, mouse);
        match w.act {
            Act::Open(part) => {
                let key = format!("catnip.ui.{}_config_button_label", part.name());
                boxed_text(draw, w, &translated(host, &key), lit);
                if !w.on && over(w.rect, 4.0, mouse) {
                    let why = "catnip.ui.server_config_unavailable";
                    tips.push(Text::literal(translated(host, why)));
                    let more = translated(host, &format!("{why}_tooltip"));
                    tips.extend(explained(draw, &more));
                }
            }
            Act::Back => {
                boxed_icon(draw, w, BACK, colours(w, lit));
                if over(w.rect, 4.0, mouse) {
                    let back = translated(host, "catnip.ui.go_back_button");
                    tips.push(Text::literal(back));
                }
            }
            _ => {}
        }
    }
    tips
}

/// `SubMenuConfigScreen`.
fn table(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    s: &State,
    layout: &Layout,
    mouse: [f32; 2],
) -> Vec<Text> {
    let screen = &s.screen;
    let size = draw.size();
    let title = cut(draw, &screen.title(), size[0] - 20.0);
    centred(draw, &title, (size[0] / 2.0).floor(), 15.0, TEXT[0], true);
    let mut tips = Vec::new();

    let [lx, ly, lw, lh] = layout.list;
    let edge = [0x6000_0000, 0];
    draw.fill_gradient([lx, ly, lw, 5.0], edge[0], edge[1]);
    draw.fill_gradient([lx, ly + lh - 5.0, lw, 5.0], edge[1], edge[0]);
    let left = across([lx, ly, 5.0, lh], edge);
    let right = across([lx + lw - 5.0, ly, 5.0, lh], [edge[1], edge[0]]);
    let _ = draw.draw_gui(&mut |canvas| canvas.triangles(&[left, right].concat()));
    let _ = draw.with_scissor(layout.list, &mut |draw| {
        for line in &layout.lines {
            row(draw, s, layout, line);
        }
        for w in layout.widgets.iter().filter(|w| w.listed) {
            listed(draw, s, w, lit(screen, layout, w, mouse));
        }
        for pair in layout.widgets.windows(2) {
            if let [
                Widget {
                    act: Act::Cycle(i, -1),
                    rect: [from, y, ..],
                    ..
                },
                to,
            ] = pair
            {
                chosen(
                    draw,
                    screen.value(*i),
                    [*from, to.rect[0] + to.rect[2]],
                    y + 4.0,
                );
            }
        }
    });
    if let Some(bar) = bar(layout, screen.scroll) {
        draw.sprite_whole("widget/scroller_background", bar.track, None);
        let [x, _, w, _] = bar.track;
        draw.sprite_whole("widget/scroller", [x, bar.top, w, bar.height], None);
    }
    if let Some(line) = line_at(layout, mouse) {
        tips = about(draw, screen, &line.row);
    }

    for w in layout.widgets.iter().filter(|w| !w.listed) {
        let lit = lit(screen, layout, w, mouse);
        let (sprite, name) = match w.act {
            Act::Search => {
                let found = screen.search.trim().is_empty() || !layout.lines.is_empty();
                let colour = if found { TEXT[0] } else { FAIL[0] };
                let edit = (screen.focus == Some(Act::Search)).then_some(&s.edit);
                let hint = translated(host, "catnip.ui.search_hint");
                field(draw, w.rect, edit, &screen.search, colour, &hint);
                continue;
            }
            Act::Save => (SAVE, "save_changes_button"),
            Act::Discard => (DISCARD, "discard_changes_button"),
            Act::ResetAll => (RESET, "reset_all_button"),
            Act::Back => (BACK, "go_back_button"),
            Act::Lock if screen.access.may_change => (UNLOCKED, "server_config_unlocked"),
            Act::Lock => (LOCKED, "server_config_locked"),
            _ => continue,
        };
        let c = match sprite {
            UNLOCKED => SUCCESS,
            LOCKED => FAIL,
            _ => colours(w, lit),
        };
        boxed_icon(draw, w, sprite, c);
        if over(w.rect, 4.0, mouse) {
            let key = format!("catnip.ui.{name}");
            tips = vec![Text::literal(translated(host, &key))];
            if w.act != Act::Back {
                let more = translated(host, &format!("{key}_tooltip"));
                tips.extend(explained(draw, &more));
            }
        }
    }
    tips
}

/// `LabeledEntry.render`.
fn row(draw: &mut dyn DrawContext, s: &State, layout: &Layout, line: &Line) {
    let [x, y, w, h] = line.rect;
    if y > layout.list[1] + layout.list[3] || y + h < layout.list[1] {
        return;
    }
    let middle = y + (h / 2.0).floor();
    let length = (w / 8.0).floor() * 7.0;
    streak(draw, x - 10.0, middle, h - 6.0, length, SEE_THROUGH);
    let end = x + (w * 1.35).floor() + 10.0;
    streak(draw, end, middle, h - 6.0, -length, SEE_THROUGH);
    let (name, unit) = match &line.row {
        Row::Table(table) => (table_label(table), None),
        Row::Setting(i) => {
            if s.screen.is_changed(*i) {
                marker(draw, [x - 10.0, y + 6.0]);
            }
            let e = s.screen.setting(*i).0;
            (label(e.name), comment(e).0)
        }
    };
    let name = cut(draw, &name, line.label);
    let up = if unit.is_some() { 10.0 } else { 4.0 };
    let wide = draw.text_width(&name);
    gradient(draw, &name, [x + 10.0, middle - up], wide, STRONG);
    if let Some(unit) = unit {
        let unit = cut(draw, unit, line.label);
        draw.text(&unit, [x + 10.0, middle + 2.0], DARKER[0], true);
    }
}

/// `breadcrumbArrow` beside a changed value: it points at the row and fades away from it.
fn marker(draw: &mut dyn DrawContext, [x, y]: [f32; 2]) {
    let at = |dx: f32, dy: f32| GuiVertex {
        pos: [x + dx, y + dy],
        argb: faded(0x70FF_FFFF, (dx + 20.0) / 38.0),
    };
    let (tip, top, low) = (at(18.0, 12.0), at(0.0, 0.0), at(0.0, 24.0));
    let (top2, notch, low2) = (at(-2.0, 0.0), at(-2.0, 12.0), at(-2.0, 24.0));
    let shape = [
        [tip, top, low],
        [top, top2, low],
        [low, top2, low2],
        [top2, notch, at(-20.0, 0.0)],
        [low2, notch, at(-20.0, 24.0)],
    ];
    let _ = draw.draw_gui(&mut |canvas| canvas.triangles(&shape));
}

/// What stands in a row beside its label.
fn listed(draw: &mut dyn DrawContext, s: &State, w: &Widget, lit: bool) {
    let screen = &s.screen;
    let [x, y, wide, _] = w.rect;
    let c = colours(w, lit);
    match &w.act {
        Act::Enter(_) => {
            framed(draw, w.rect, SEE_THROUGH, c);
            icon(draw, OPEN, [x + 10.0, y], c);
        }
        Act::Toggle(i) => {
            framed(draw, w.rect, SEE_THROUGH, c);
            let (sprite, colour) = match screen.value(*i) {
                Datum::Bool(true) => (CONFIRM, SUCCESS),
                _ => (DISABLE, FAIL),
            };
            icon(draw, sprite, [x + 10.0, y], colour);
        }
        Act::Cycle(_, -1) => {
            framed(draw, w.rect, FLAT, c);
            icon(draw, PREVIOUS, [x, y], c);
        }
        Act::Cycle(..) => {
            framed(draw, w.rect, FLAT, c);
            icon(draw, NEXT, [x + wide - 16.0, y], c);
        }
        Act::Number(i) => {
            let edit = (screen.focus == Some(Act::Number(*i))).then_some(&s.edit);
            let colour = match (w.on, screen.is_wrong(*i)) {
                (false, _) => DARKER[1],
                (true, true) => FAIL[0] | 0xFF00_0000,
                (true, false) => TEXT[0],
            };
            field(draw, w.rect, edit, &screen.number(*i), colour, "");
            let (min, max) = bounds(screen.setting(*i).0);
            if let Some(min) = min {
                let long = draw.text_width(&min);
                draw.text(&min, [x - long, y + 6.0], DARKER[0], false);
            }
            if let Some(max) = max {
                draw.text(&max, [x + wide, y + 6.0], DARKER[0], false);
            }
        }
        Act::Reset(_) => {
            framed(draw, w.rect, SEE_THROUGH, c);
            icon(draw, RESET, [x, y], c);
        }
        _ => {}
    }
}

/// `EnumEntry`'s value, over its two buttons and between their arrows.
fn chosen(draw: &mut dyn DrawContext, value: &Datum, [from, to]: [f32; 2], y: f32) {
    if let Datum::Text(name) = value {
        let name = cut(draw, &label(&name.to_lowercase()), to - from - 32.0);
        let wide = draw.text_width(&name);
        // Behind it, over the edges of the two buttons: `BoxElement` of 48 by 6 and its border.
        draw.fill([from + 20.0, y - 1.0, 52.0, 10.0], FLAT);
        gradient(
            draw,
            &name,
            [((from + to - wide) / 2.0).floor(), y],
            wide,
            TEXT,
        );
    }
}

/// `LabeledEntry.getLabelTooltip`.
fn about(draw: &dyn DrawContext, screen: &Screen, row: &Row) -> Vec<Text> {
    let Row::Setting(i) = row else {
        return Vec::new();
    };
    let e = screen.setting(*i).0;
    let mut tips = vec![styled(label(e.name), "white")];
    for line in comment(e).1 {
        match line {
            "." => tips.push(Text::literal(" ")),
            line => tips.extend(explained(draw, line)),
        }
    }
    let name = full_name(screen, *i);
    let mut from = 0;
    let mut shown = name.clone();
    while draw.text_width(&shown) > 200.0 && from < name.len() {
        from += 1;
        shown = format!("...{}", &name[from..]);
    }
    tips.push(styled(shown, "dark_gray"));
    tips
}

/// `ConfirmationScreen.renderWindow`.
fn question(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    screen: &Screen,
    ask: &Ask,
    layout: &Layout,
    mouse: [f32; 2],
) {
    let [w, h] = draw.size();
    draw.fill_gradient([0.0, 0.0, w, h], 0x7010_1010, 0x8010_1010);
    let count = screen.unsaved();
    let counted = |key: &str, what: &str| {
        let form = if count == 1 { "singular" } else { "plural" };
        let what = translated(host, &format!("catnip.ui.{what}_{form}"));
        translated_with(
            host,
            &format!("catnip.ui.{key}"),
            &[&count.to_string(), &what],
        )
    };
    let text = match ask {
        Ask::Save => counted("saving_changes_message", "changed_values"),
        Ask::Discard => counted("discarding_changes_message", "value_changes"),
        Ask::Leave(_) => counted("leaving_with_changes_message", "value_changes"),
        Ask::ResetAll => {
            let part = screen.part().map_or("", Part::name).to_uppercase();
            translated_with(host, "catnip.ui.resetting_changes_message", &[&part])
        }
    };
    let lines = draw.wrap_text(&Text::literal(text), 300.0_f32.min(w - 20.0));
    let lines: Vec<String> = lines
        .unwrap_or_default()
        .iter()
        .map(|l| host.text_string(l))
        .collect();
    let y = (h / 2.0).floor();
    let top = y - 13.0 - 10.0 * lines.len() as f32;
    let tall = 10.0 * lines.len() as f32 + 39.0;
    framed(draw, [-5.0, top - 5.0, w + 10.0, tall], FLAT, DISABLED);
    for (i, line) in lines.iter().enumerate() {
        centred(
            draw,
            line,
            w / 2.0,
            top + 10.0 * i as f32,
            0xFFEA_EAEA,
            false,
        );
    }
    for w in &layout.widgets {
        let Act::Answer(answer) = w.act else { continue };
        let key = match (answer, ask) {
            (Answer::Confirm, Ask::Leave(_)) => "save_label",
            (Answer::Confirm, _) => "confirm_label",
            (Answer::DontSave, _) => "dont_save_label",
            (Answer::Cancel, _) => "cancel_label",
        };
        let text = translated(host, &format!("catnip.ui.{key}"));
        boxed_text(draw, w, &text, lit(screen, layout, w, mouse));
    }
}
