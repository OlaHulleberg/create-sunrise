//! The display link's screen (`DisplayLinkScreen`): the source read (from those of the block it
//! is attached to), its settings (a label, and the speed's direction, the stress's or power's
//! display, the time's format) and the line written. The server opens it with what the link
//! holds; the client sends the settings back when it closes (`DisplayLinkConfigurationPacket`),
//! right after the key or click (`Subsystem::input_handled`: the screen hooks are given a
//! read-only client).

use crate::glue::addon_calls::Role;
use crate::glue::items::gadget_gui::{scroll_sound, scroll_tooltip, selection_tooltip};
use crate::glue::net;
use crate::glue::text_box::{Look, TextBox};
use crate::glue::trains::gui::{block_beside, data_area, toggle_button};
use crate::platform::{
    ClientHost, DrawContext, Flow, SceneBlock, ScreenCharTypedPreEvent, ScreenKeyPressedPreEvent,
    ScreenMouseButtonPressedPreEvent, ScreenMouseScrolledPreEvent, ScreenRenderPostEvent,
    ScreenView, SoundPlay,
};
use create_engine::display::{Config, Source};
use create_engine::scroll_input::ScrollInput;
use std::cell::RefCell;

/// Server to client: open the screen; client to server: the settings chosen.
pub(super) const CHANNEL: &str = "create:display_link_screen";
/// The mod whose own screen it is.
const MOD: &str = "create";

/// A source the screen offers.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Offered {
    pub source: Source,
    /// An addon source's id and label (Create's own sources translate by key).
    pub addon: Option<(String, String)>,
    /// Whether its label shows on this target (`allowsLabeling`).
    pub labels: bool,
    /// An addon source's modes, if it has any.
    pub modes: Option<Modes>,
}

impl Offered {
    fn addon_id(&self) -> Option<&str> {
        self.addon.as_ref().map(|(id, _)| id.as_str())
    }

    /// This source among those the block has now.
    pub(super) fn among(&self, now: &[super::AvailableSource]) -> Option<super::AvailableSource> {
        (now.iter().copied()).find(|a| a.matches(self.source, self.addon_id()))
    }
}

/// An addon source's modes (`create::api::display::SourceModes`) as the screen shows them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Modes {
    pub(super) title: String,
    pub(super) options: Vec<String>,
    pub(super) width: u8,
}

impl From<crate::api::display::SourceModes> for Modes {
    fn from(modes: crate::api::display::SourceModes) -> Self {
        Self {
            title: modes.title.to_owned(),
            options: modes.options.iter().map(|&o| o.to_owned()).collect(),
            width: modes.width,
        }
    }
}

/// What the screen shows and sends back.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Settings {
    pub pos: [i32; 3],
    /// The sources of the block the link is attached to, and the one chosen.
    pub sources: Vec<Offered>,
    pub source: usize,
    pub config: Config,
    /// The settings and source the link has saved, on the screen alone.
    pub saved: (Config, usize),
    /// The target: none (0), one line (1, a nixie tube's) or lines (2); its rows; the line.
    pub target: u8,
    pub rows: i32,
    pub line: i32,
    /// The blocks read and written, for their icons.
    pub source_pos: [i32; 3],
    pub target_pos: [i32; 3],
    /// The name of the station read, for the station summary's filter (`populateData`).
    pub station: String,
}

fn put_i32(out: &mut Vec<u8>, v: i32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    let mut end = s.len().min(255);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    let b = &s.as_bytes()[..end];
    out.push(b.len() as u8);
    out.extend_from_slice(b);
}

/// An id, whole: its length in two bytes.
fn put_id(out: &mut Vec<u8>, id: &str) {
    let n = u16::try_from(id.len()).unwrap_or(0);
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(&id.as_bytes()[..usize::from(n)]);
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes(&mut self, n: usize) -> Option<&[u8]> {
        let (a, b) = (self.0.get(..n)?, self.0.get(n..)?);
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }
    fn i32(&mut self) -> Option<i32> {
        self.bytes(4)
            .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u16(&mut self) -> Option<usize> {
        self.bytes(2)
            .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
    }
    fn text(&mut self, n: usize) -> Option<String> {
        String::from_utf8(self.bytes(n)?.to_vec()).ok()
    }
    fn str(&mut self) -> Option<String> {
        let n = usize::from(self.u8()?);
        self.text(n)
    }
    fn id(&mut self) -> Option<String> {
        let n = self.u16()?;
        self.text(n)
    }
}

impl Settings {
    pub(super) fn chosen(&self) -> Option<&Offered> {
        self.sources.get(self.source)
    }

    fn chosen_source(&self) -> Option<Source> {
        self.chosen().map(|o| o.source)
    }

    /// The settings as the client sends them back: of the sources only the one chosen
    /// (`DisplayLinkConfigurationPacket`'s `Id`), without the modes the server knows.
    fn answer(mut self) -> Settings {
        let mut chosen: Vec<Offered> = self.chosen().cloned().into_iter().collect();
        for o in &mut chosen {
            o.modes = None;
        }
        self.sources = chosen;
        self.source = 0;
        self
    }

    pub(super) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for v in self.pos {
            put_i32(&mut out, v);
        }
        let n = self.sources.len().min(usize::from(u16::MAX));
        out.extend_from_slice(&(n as u16).to_le_bytes());
        for o in &self.sources[..n] {
            if let Some((id, label)) = &o.addon {
                out.push(255);
                put_id(&mut out, id);
                put_str(&mut out, label);
                // No options: no modes.
                let none = Modes::default();
                let modes = o.modes.as_ref().unwrap_or(&none);
                out.push(modes.options.len() as u8);
                if !modes.options.is_empty() {
                    put_str(&mut out, &modes.title);
                    out.push(modes.width);
                    for option in &modes.options {
                        put_str(&mut out, option);
                    }
                }
            } else {
                out.push(Source::ALL.iter().position(|a| *a == o.source).unwrap_or(0) as u8);
            }
            out.push(u8::from(o.labels));
        }
        out.extend_from_slice(&(self.source as u16).to_le_bytes());
        put_str(&mut out, &self.config.label);
        put_i32(&mut out, self.config.directional);
        put_i32(&mut out, self.config.mode);
        put_i32(&mut out, self.config.cycle);
        put_i32(&mut out, self.config.format);
        put_i32(&mut out, self.config.interval);
        out.push(self.target);
        put_i32(&mut out, self.rows);
        put_i32(&mut out, self.line);
        for v in self.source_pos.into_iter().chain(self.target_pos) {
            put_i32(&mut out, v);
        }
        put_str(&mut out, &self.station);
        out.push(u8::from(self.config.filter.is_some()));
        put_str(&mut out, self.config.filter.as_deref().unwrap_or(""));
        out.push(u8::from(self.config.objective.is_some()));
        put_str(&mut out, self.config.objective.as_deref().unwrap_or(""));
        put_i32(&mut out, self.config.name_column.unwrap_or(-1));
        put_i32(&mut out, self.config.platform_column.unwrap_or(-1));
        out
    }

    pub(super) fn decode(data: &[u8]) -> Option<Settings> {
        let mut r = Reader(data);
        let pos = [r.i32()?, r.i32()?, r.i32()?];
        let n = r.u16()?;
        let mut sources = Vec::new();
        for _ in 0..n {
            let (source, addon) = match r.u8()? {
                255 => (Source::Addon, Some((r.id()?, r.str()?))),
                tag => (*Source::ALL.get(usize::from(tag))?, None),
            };
            let modes = if addon.is_some() {
                match r.u8()? {
                    0 => None,
                    n => Some(Modes {
                        title: r.str()?,
                        width: r.u8()?,
                        options: (0..n).map(|_| r.str()).collect::<Option<_>>()?,
                    }),
                }
            } else {
                None
            };
            sources.push(Offered {
                source,
                addon,
                labels: r.u8()? != 0,
                modes,
            });
        }
        let source = r.u16()?;
        let mut config = Config {
            // Without the marks of Create's own coloured text.
            label: r.str()?.replace(['\u{e000}', '\u{e001}'], ""),
            directional: r.i32()?,
            mode: r.i32()?,
            cycle: r.i32()?,
            start_time: None,
            format: r.i32()?,
            interval: r.i32()?,
            ..Config::default()
        };
        let (target, rows, line) = (r.u8()?, r.i32()?, r.i32()?);
        let source_pos = [r.i32()?, r.i32()?, r.i32()?];
        let target_pos = [r.i32()?, r.i32()?, r.i32()?];
        let station = r.str()?;
        let has_filter = r.u8()? != 0;
        let filter = r.str()?;
        config.filter = has_filter.then_some(filter);
        let has_objective = r.u8()? != 0;
        let objective = r.str()?;
        config.objective = has_objective.then_some(objective);
        config.name_column = Some(r.i32()?).filter(|v| *v >= 0);
        config.platform_column = Some(r.i32()?).filter(|v| *v >= 0);
        Some(Settings {
            pos,
            sources,
            source,
            saved: (config.clone(), source),
            config,
            target,
            rows,
            line,
            source_pos,
            target_pos,
            station,
        })
    }
}

/// The second row's choice of a source (`initConfigurationWidgets`): its setting's key, the
/// lang keys of its options, and the input's width.
pub(super) fn choice(source: Source) -> Option<(&'static str, &'static [&'static str], f32)> {
    Some(match source {
        Source::KineticSpeed => (
            "Directional",
            &[
                "create.display_source.kinetic_speed.absolute",
                "create.display_source.kinetic_speed.directional",
            ],
            95.0,
        ),
        Source::KineticStress => (
            "Mode",
            &[
                "create.display_source.kinetic_stress.progress_bar",
                "create.display_source.kinetic_stress.percent",
                "create.display_source.kinetic_stress.current",
                "create.display_source.kinetic_stress.max",
                "create.display_source.kinetic_stress.remaining",
            ],
            120.0,
        ),
        Source::RedstonePower => (
            "Mode",
            &[
                "create.display_source.redstone_power.number",
                "create.display_source.redstone_power.progress_bar",
            ],
            120.0,
        ),
        Source::TimeOfDay => (
            "Cycle",
            &[
                "create.display_source.time.12_hour",
                "create.display_source.time.24_hour",
            ],
            60.0,
        ),
        Source::FillLevel => (
            "Mode",
            &[
                "create.display_source.fill_level.percent",
                "create.display_source.fill_level.progress_bar",
            ],
            120.0,
        ),
        Source::ItemThroughput => (
            "Interval",
            &[
                "create.display_source.item_throughput.interval.second",
                "create.display_source.item_throughput.interval.minute",
                "create.display_source.item_throughput.interval.hour",
            ],
            80.0,
        ),
        // ValueListDisplaySource.addFullNumberConfig, on the first row.
        Source::ListItems | Source::ListFluids | Source::Scoreboard => (
            "Format",
            &[
                "create.display_source.value_list.shortened",
                "create.display_source.value_list.full_number",
            ],
            75.0,
        ),
        _ => return None,
    })
}

/// What the source's choice is titled (`titled`).
fn choice_title(source: Source) -> &'static str {
    match source {
        Source::KineticStress => "create.display_source.kinetic_stress.display",
        Source::RedstonePower => "create.display_source.redstone_power.display",
        Source::TimeOfDay => "create.display_source.time.format",
        Source::FillLevel => "create.display_source.fill_level.display",
        Source::ItemThroughput => "create.display_source.item_throughput.interval",
        Source::ListItems | Source::ListFluids | Source::Scoreboard => {
            "create.display_source.value_list.display"
        }
        _ => "create.gui.scrollInput.defaultTitle",
    }
}

/// Whether the source's choice sits on the first row (`isFirstLine`), where a label would.
/// A scoreboard's Objective text box takes the first line and its Format the second.
fn choice_on_first_row(source: Source) -> bool {
    !source.single_line() && source != Source::Scoreboard
}

/// The chosen source's choice, an addon's modes among them, on the row it sits on.
struct Choice<'a> {
    /// [`choice`]'s.
    key: &'static str,
    options: Vec<&'a str>,
    rect: [f32; 4],
    title: &'a str,
}

fn choice_of(s: &Settings) -> Option<Choice<'_>> {
    choice_in(s.chosen()?)
}

fn choice_in(offered: &Offered) -> Option<Choice<'_>> {
    if offered.source == Source::Addon {
        let modes = offered.modes.as_ref()?;
        return Some(Choice {
            key: "Mode",
            options: modes.options.iter().map(String::as_str).collect(),
            rect: choice_input(f32::from(modes.width), false),
            title: &modes.title,
        });
    }
    let (key, options, width) = choice(offered.source)?;
    Some(Choice {
        key,
        options: options.to_vec(),
        rect: choice_input(width, choice_on_first_row(offered.source)),
        title: choice_title(offered.source),
    })
}

/// `ModularGuiLine.saveValues`: the settings `from` that the source has inputs for, written over
/// `into`'s; the others stay as they are there. So does a longer text of an older link until it is changed.
pub(super) fn save_values(offered: &Offered, from: &Config, into: &mut Config) {
    let left = |was: Option<&String>, now: &String| {
        crate::glue::text_box::left(was.map_or("", String::as_str), now, TEXT_MAX)
    };
    match offered.source {
        Source::StationSummary => {
            into.filter = from.filter.as_ref().map(|f| left(into.filter.as_ref(), f));
            into.name_column = from.name_column;
            into.platform_column = from.platform_column;
        }
        Source::Scoreboard => {
            into.objective = from
                .objective
                .as_ref()
                .map(|o| left(into.objective.as_ref(), o));
        }
        _ if offered.labels => into.label = left(Some(&into.label), &from.label),
        _ => {}
    }
    if let Some(choice) = choice_in(offered) {
        *choice_value(into, choice.key) = *choice_value(&mut from.clone(), choice.key);
    }
}

fn choice_value<'a>(config: &'a mut Config, key: &str) -> &'a mut i32 {
    match key {
        "Directional" => &mut config.directional,
        "Mode" => &mut config.mode,
        "Format" => &mut config.format,
        "Interval" => &mut config.interval,
        _ => &mut config.cycle,
    }
}

// ---------------------------------------------------------------------------------------------
// Client

struct Open {
    settings: Settings,
    /// The box of the first row ([`text_of`]).
    text: TextBox,
    /// The screen's size when last drawn.
    size: [f32; 2],
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
    /// Settings to send and whether to close, at the next client tick.
    static LATER: RefCell<(Vec<Settings>, bool)> = const { RefCell::new((Vec::new(), false)) };
}

pub(super) fn reset() {
    OPEN.with_borrow_mut(|o| *o = None);
    LATER.with_borrow_mut(|l| *l = (Vec::new(), false));
}

/// The server opened the screen.
pub(super) fn server_message(host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    if channel != CHANNEL {
        return false;
    }
    let Some(settings) = Settings::decode(data) else {
        return true;
    };
    OPEN.with_borrow_mut(|o| {
        *o = Some(Open {
            text: text_box(&settings),
            settings,
            size: [0.0, 0.0],
        })
    });
    if !host.mod_screen_open(MOD) {
        OPEN.with_borrow_mut(|o| *o = None);
    }
    true
}

pub(super) fn tick(host: &mut dyn ClientHost) {
    let (send, close) = LATER.with_borrow_mut(std::mem::take);
    if close {
        host.mod_screen_close(MOD);
    }
    for s in send {
        net::send_to_server(host, CHANNEL, &s.answer().encode());
    }
    if host.mod_screen() != Some(MOD)
        && let Some(open) = OPEN.with_borrow_mut(Option::take)
    {
        net::send_to_server(host, CHANNEL, &open.settings.answer().encode());
    }
}

fn ours(host: &dyn ClientHost) -> bool {
    host.mod_screen() == Some(MOD) && OPEN.with_borrow(Option::is_some)
}

fn tr(host: &dyn ClientHost, key: &str) -> String {
    host.translate(key).unwrap_or_else(|| key.to_owned())
}

/// `AllGuiTextures.DATA_GATHERER`: the window's size.
const SIZE: [f32; 2] = [235.0, 162.0];

fn corner(size: [f32; 2]) -> (f32, f32) {
    (
        ((size[0] - SIZE[0]) / 2.0).floor(),
        ((size[1] - SIZE[1]) / 2.0).floor(),
    )
}

/// The screen's parts, as `[x, y, w, h]` from the window's corner.
/// `EditBox`'s own max length, which no source's box changes.
pub(super) const TEXT_MAX: usize = 32;
const SOURCE_INPUT: [f32; 4] = [61.0, 26.0, 135.0, 16.0];
const LABEL_INPUT: [f32; 4] = [60.0, 47.0, 137.0, 18.0];
const LINE_INPUT: [f32; 4] = [61.0, 105.0, 135.0, 16.0];
const CONFIRM: [f32; 4] = [SIZE[0] - 33.0, SIZE[1] - 24.0, 18.0, 18.0];
/// The station summary's columns (`addScrollInput(0, 32, ..)` and `(36, 22, ..)` on the second
/// row).
const NAME_COLUMN: [f32; 4] = [60.0, 68.0, 32.0, 18.0];
const PLATFORM_COLUMN: [f32; 4] = [96.0, 68.0, 22.0, 18.0];

/// The text a source's first-row text box edits: the station summary's filter, the scoreboard's
/// objective, else the label.
fn text_of(s: &mut Settings) -> &mut String {
    match s.chosen_source() {
        Some(Source::StationSummary) => s.config.filter.get_or_insert_with(String::new),
        Some(Source::Scoreboard) => s.config.objective.get_or_insert_with(String::new),
        _ => &mut s.config.label,
    }
}

/// The chosen source's text box, its text as saved.
fn text_box(s: &Settings) -> TextBox {
    TextBox::new(TEXT_MAX, text_of(&mut s.clone()))
}

/// Whether the chosen source has a text box (`addTextInput`): a label, the summary's filter or
/// the scoreboard's objective.
fn has_text_box(s: &Settings) -> bool {
    s.chosen().is_some_and(|o| {
        o.labels || matches!(o.source, Source::StationSummary | Source::Scoreboard)
    })
}

/// A scroll input: its rect, value, suffix and title key.
type SummaryInput = ([f32; 4], i32, ScrollInput, &'static str, &'static str);

/// The station summary's scroll inputs.
fn summary_inputs(c: &Config) -> [SummaryInput; 2] {
    [
        (
            NAME_COLUMN,
            c.name_column.unwrap_or(50),
            ScrollInput::new(0, 73).with_shift_step(12),
            "%",
            "create.display_source.station_summary.train_name_column",
        ),
        (
            PLATFORM_COLUMN,
            c.platform_column.unwrap_or(3),
            ScrollInput::new(0, 16).with_shift_step(4),
            "",
            "create.display_source.station_summary.platform_column",
        ),
    ]
}

fn styled(text: String, color: &str, italic: bool) -> crate::platform::Text {
    let mut style = crate::platform::text::TextStyle::default();
    style.color = Some(color.to_owned());
    style.italic = italic.then_some(true);
    crate::platform::Text::literal(text).with_style(style)
}

fn choice_input(width: f32, first_row: bool) -> [f32; 4] {
    [60.0, if first_row { 47.0 } else { 68.0 }, width, 18.0]
}

fn at(rect: [f32; 4], left: f32, top: f32) -> [f32; 4] {
    [left + rect[0], top + rect[1], rect[2], rect[3]]
}

fn inside(r: [f32; 4], p: [f32; 2]) -> bool {
    p[0] >= r[0] && p[0] < r[0] + r[2] && p[1] >= r[1] && p[1] < r[1] + r[3]
}

fn click_sound(host: &dyn ClientHost) {
    host.play_local_sound(
        &SoundPlay::ui("minecraft:ui.button.click").with_volume(0.25),
        0,
    );
}

pub(super) fn screen_render_post(host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
    if !ours(host) {
        return;
    }
    let size = event.draw.size();
    OPEN.with_borrow_mut(|o| {
        if let Some(o) = o {
            o.size = size;
            crate::glue::items::gadget_gui::dim(host, event.draw);
            draw(
                host,
                event.draw,
                &o.settings,
                &mut o.text,
                event.screen.mouse,
            );
        }
    });
}

/// `DisplaySource.getName`: an addon source without that key in the client's language shows its
/// label.
fn source_name(o: &Offered, translate: impl Fn(&str) -> Option<String>) -> String {
    match &o.addon {
        Some((id, label)) => id
            .split_once(':')
            .and_then(|(namespace, path)| translate(&format!("{namespace}.display_source.{path}")))
            .unwrap_or_else(|| label.clone()),
        None => {
            let key = o.source.name_key();
            translate(key).unwrap_or_else(|| key.to_owned())
        }
    }
}

/// `DisplayTarget.getLineOptionText` of the addon target at `pos`, None for one without names.
pub(super) fn addon_line_name(host: &dyn ClientHost, pos: [i32; 3], line: i32) -> Option<String> {
    let state = host.level(host.dimension())?.block_state(host, pos)?;
    let block = state.block().id(host)?;
    let name = crate::api::display::target_of(block)?.line_name?;
    let text = Role::DisplayTarget.call(block, "line_name", || name(line))?;
    Some(host.text_string(&text))
}

/// `Label.setTextAndTrim`: `text`, or as much of it as fits in `room` with three dots after.
fn trimmed(text: &str, room: f32, width: impl Fn(&str) -> f32) -> String {
    if width(text) <= room {
        return text.to_owned();
    }
    let mut out = String::new();
    for c in text.chars() {
        out.push(c);
        if width(&format!("{out}...")) > room {
            out.pop();
            break;
        }
    }
    out + "..."
}

/// `DisplayLinkScreen.renderWindow` and its widgets.
fn draw(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    s: &Settings,
    text: &mut TextBox,
    mouse: [f32; 2],
) {
    let (x, y) = corner(draw.size());
    draw.sprite(
        "create:gui/display_link",
        [0.0, 0.0, SIZE[0], SIZE[1]],
        [x, y, SIZE[0], SIZE[1]],
        None,
    );
    let title = tr(host, "create.display_link.title");
    let w = draw.text_width(&title);
    draw.text(
        &title,
        [x + SIZE[0] / 2.0 - w / 2.0, y + 4.0],
        0xFF59_2424,
        false,
    );
    // Drawn last, over the rows below.
    let mut tip = Vec::new();
    match s.chosen() {
        None => draw.text(
            &tr(host, "create.display_link.no_source"),
            [x + 65.0, y + 30.0],
            0xFFD3_D3D3,
            true,
        ),
        Some(chosen) => {
            let source = chosen.source;
            let mut name = source_name(chosen, |key| host.translate(key));
            if chosen.addon.is_some() {
                let room = SOURCE_INPUT[0] + SOURCE_INPUT[2] - 65.0;
                name = trimmed(&name, room, |t| draw.text_width(t));
            }
            draw.text(&name, [x + 65.0, y + 30.0], 0xFFFF_FFFF, true);
            if s.sources.len() > 1 && inside(at(SOURCE_INPUT, x, y), mouse) {
                let title = tr(host, "create.display_link.information_type");
                let name = |o| source_name(o, |key| host.translate(key));
                let names: Vec<String> = s.sources.iter().map(name).collect();
                tip = selection_tooltip(host, title, &names, s.source);
            }
            // The first row's text box (`addTextInput`).
            if has_text_box(s) {
                let r = at(LABEL_INPUT, x, y);
                data_area(draw, [r[0], r[1] - 1.0], r[2], false);
                let place = [r[0] + 5.0, r[1] + 4.0, r[2] - 9.0];
                text.draw(draw, place, Look(0xFFFF_FFFF, true));
                if inside(r, mouse) {
                    let title = match source {
                        Source::Scoreboard => "create.display_source.scoreboard.objective",
                        Source::StationSummary => "create.display_source.station_summary.filter",
                        _ => "create.display_source.label",
                    };
                    tip = vec![
                        styled(tr(host, title), "#5391E1", false),
                        styled(tr(host, "create.gui.schedule.lmb_edit"), "dark_gray", true),
                    ];
                }
            }
            // The station summary's columns.
            if source == Source::StationSummary {
                for (rect, value, _, suffix, title) in summary_inputs(&s.config) {
                    let r = at(rect, x, y);
                    data_area(draw, [r[0], r[1] - 1.0], r[2], false);
                    draw.text(
                        &format!("{value}{suffix}"),
                        [r[0] + 5.0, r[1] + 4.0],
                        0xFFFF_FFFF,
                        true,
                    );
                    if inside(r, mouse) {
                        tip = scroll_tooltip(host, tr(host, title));
                    }
                }
            }
            // The second row: the source's choice, an addon's modes among them.
            if let Some(choice) = choice_of(s) {
                let options = &choice.options;
                let r = at(choice.rect, x, y);
                data_area(draw, [r[0], r[1] - 1.0], r[2], false);
                let mut c = s.config.clone();
                let v = *choice_value(&mut c, choice.key);
                let i = (v.max(0) as usize).min(options.len() - 1);
                let mut option = tr(host, options[i]);
                if chosen.addon.is_some() {
                    option = trimmed(&option, r[2] - 8.0, |t| draw.text_width(t));
                }
                draw.text(&option, [r[0] + 5.0, r[1] + 4.0], 0xFFFF_FFFF, true);
                if inside(r, mouse) {
                    let options: Vec<String> = options.iter().map(|o| tr(host, o)).collect();
                    tip = selection_tooltip(host, tr(host, choice.title), &options, i);
                }
            }
        }
    }
    // The line written (`getLineOptionText`).
    match s.target {
        0 => draw.text(
            &tr(host, "create.display_link.no_target"),
            [x + 65.0, y + 109.0],
            0xFFD3_D3D3,
            true,
        ),
        1 => draw.text(
            &tr(host, "create.display_target.single_line"),
            [x + 65.0, y + 109.0],
            0xFFFF_FFFF,
            true,
        ),
        // LecternDisplayTarget.getLineOptionText.
        3 => {
            let page = tr(host, "create.display_target.page")
                .replace("%s", &(s.line + 1).to_string())
                .replace("%1$s", &(s.line + 1).to_string());
            draw.text(&page, [x + 65.0, y + 109.0], 0xFFFF_FFFF, true);
        }
        _ => {
            let line = addon_line_name(host, s.target_pos, s.line).unwrap_or_else(|| {
                tr(host, "create.display_target.line")
                    .replace("%s", &(s.line + 1).to_string())
                    .replace("%1$s", &(s.line + 1).to_string())
            });
            draw.text(&line, [x + 65.0, y + 109.0], 0xFFFF_FFFF, true);
        }
    }
    if s.target >= 2 && s.rows > 1 && inside(at(LINE_INPUT, x, y), mouse) {
        let title = if s
            .chosen()
            .is_none_or(|c| c.source.single_line() || c.addon.is_some() && c.labels)
        {
            "create.display_link.display_on"
        } else {
            "create.display_link.display_on_multiline"
        };
        tip = scroll_tooltip(host, tr(host, title));
    }
    // The blocks read and written (`ElementWidget`s of their items, a barrier for none).
    let (none, some) = ("#F68989", "#F2C16D");
    let widgets = [
        (
            s.source_pos,
            26.0,
            s.sources.is_empty(),
            ["reading_from", "attached_side"],
        ),
        (
            s.target_pos,
            105.0,
            s.target == 0,
            ["writing_to", "targeted_location"],
        ),
    ];
    for (p, row, missing, [does, place]) in widgets {
        let item = block_item(host, p).or_else(|| item_key(host, "minecraft:barrier"));
        if let Some(item) = item {
            draw.item(item, [x + 37.0, y + row], 16.0);
        }
        if inside([x + 37.0, y + row, 16.0, 16.0], mouse) {
            let line = |key: &str| tr(host, &format!("create.display_link.{key}"));
            let color = if missing { none } else { some };
            tip = vec![
                styled(line(does), "white", false),
                styled(block_named(host, p), color, false),
                styled(line(place), "white", false),
                styled(line("view_compatible"), "gray", false),
            ];
        }
    }
    let link = "create:display_link[facing=up,powered=false,waterlogged=false]";
    if let Some(state) = host.block_state_id(link) {
        let block = SceneBlock::new([0, 0, 0], state, None);
        block_beside(draw, block, [x + SIZE[0] + 4.0, y + SIZE[1] + 4.0]);
    }
    // The confirm button (`IconButton`, `AllIcons.I_CONFIRM`).
    let b = at(CONFIRM, x, y);
    let hovered = inside(b, mouse);
    toggle_button(draw, b, [0.0, 16.0], false, hovered);
    if !tip.is_empty() {
        let _ = draw.gui_tooltip(&tip, mouse);
    }
}

fn item_key(host: &dyn ClientHost, id: &str) -> Option<crate::platform::ItemKey> {
    crate::platform::Identifier::parse(id)
        .ok()
        .and_then(|i| host.item_key(&i))
}

/// The name of the block at `pos`.
fn block_named(host: &dyn ClientHost, pos: [i32; 3]) -> String {
    let level = host.level(host.dimension());
    let state = level.and_then(|l| l.block_state(host, pos));
    let id = state.and_then(|s| host.block_state_string(s));
    id.and_then(|id| {
        Some(crate::glue::interaction::block_name(
            host,
            id.split('[').next()?,
        ))
    })
    .unwrap_or_default()
}

/// The item of the block at `pos` this client shows (`getCloneItemStack`, by name): a nixie
/// tube of any colour is the orange one's.
fn block_item(host: &dyn ClientHost, pos: [i32; 3]) -> Option<crate::platform::ItemKey> {
    let state = host.level(host.dimension())?.block_state(host, pos)?;
    let text = host.block_state_string(state)?;
    let name = text.split('[').next()?;
    if name == "minecraft:air" || create_engine::block_item::item_is_ours(name) {
        return None;
    }
    let name = if name.ends_with("nixie_tube") {
        "create:nixie_tube"
    } else {
        name
    };
    item_key(host, name)
}

/// A step of the input under `mouse` (`ScrollInput`): the source, the source's choice or the
/// line. The pitch of its sound when one moved.
fn step(s: &mut Settings, mouse: [f32; 2], size: [f32; 2], up: bool, shift: bool) -> Option<f32> {
    let (x, y) = corner(size);
    if s.chosen_source() == Some(Source::StationSummary) {
        for (i, (rect, value, input, _, _)) in summary_inputs(&s.config).into_iter().enumerate() {
            if !inside(at(rect, x, y), mouse) {
                continue;
            }
            let v = input.scrolled(value, up, shift)?;
            if i == 0 {
                s.config.name_column = Some(v);
            } else {
                s.config.platform_column = Some(v);
            }
            return Some(input.pitch(v));
        }
    }
    if s.sources.len() > 1 && inside(at(SOURCE_INPUT, x, y), mouse) {
        let input = ScrollInput::options(s.sources.len());
        let next = input.scrolled(s.source as i32, up, shift)?;
        s.source = next as usize;
        // `initGathererSourceSubOptions`: each source's inputs show the settings the link has
        // saved (`loadValues`; `populateData` fills the station summary's), so what was set on
        // the screen before is gone and coming back to the link's source shows its own again.
        let (saved, of) = &s.saved;
        s.config = saved.clone();
        // Every addon's modes are kept as one setting here, where each has a key of its own.
        let addon = |i: usize| s.sources.get(i).is_some_and(|o| o.addon.is_some());
        if s.source != *of && (addon(s.source) || addon(*of)) {
            s.config.mode = 0;
        }
        if s.chosen_source() == Some(Source::StationSummary) {
            let station = (!s.station.is_empty()).then_some(s.station.as_str());
            super::summary::populate(&mut s.config, station);
        }
        return Some(input.pitch(next));
    }
    if let Some(choice) = choice_of(s)
        && inside(at(choice.rect, x, y), mouse)
    {
        let (key, n) = (choice.key, choice.options.len());
        let input = ScrollInput::options(n);
        let v = choice_value(&mut s.config, key);
        // An addon's modes may be fewer than when the link was set.
        *v = input.scrolled((*v).clamp(0, n as i32 - 1), up, shift)?;
        return Some(input.pitch(*v));
    }
    if s.target >= 2 && s.rows > 1 && inside(at(LINE_INPUT, x, y), mouse) {
        let input = ScrollInput::new(0, s.rows).inverted();
        s.line = input.scrolled(s.line, up, shift)?;
        return Some(input.pitch(s.line));
    }
    None
}

pub(super) fn screen_mouse_scrolled(
    host: &dyn ClientHost,
    event: &mut ScreenMouseScrolledPreEvent<'_>,
) -> Flow {
    if !ours(host) || event.scroll[1] == 0.0 {
        return Flow::Continue;
    }
    let up = event.scroll[1] > 0.0;
    let mouse = event.screen.mouse;
    let shift = crate::glue::keys::shift(host);
    let stepped = OPEN.with_borrow_mut(|o| {
        let o = o.as_mut()?;
        let source = o.settings.source;
        let pitch = step(&mut o.settings, mouse, o.size, up, shift);
        if o.settings.source != source {
            o.text = text_box(&o.settings);
        }
        pitch
    });
    if let Some(pitch) = stepped {
        scroll_sound(host, pitch);
    }
    Flow::Cancel
}

pub(super) fn screen_mouse_pressed(
    host: &dyn ClientHost,
    event: &mut ScreenMouseButtonPressedPreEvent<'_>,
) -> Flow {
    if !ours(host) {
        return Flow::Continue;
    }
    let mouse = event.screen.mouse;
    let size = OPEN.with_borrow(|o| o.as_ref().map_or([0.0, 0.0], |o| o.size));
    let (x, y) = corner(size);
    if event.button == 0 && inside(at(CONFIRM, x, y), mouse) {
        click_sound(host);
        if let Some(open) = OPEN.with_borrow_mut(Option::take) {
            LATER.with_borrow_mut(|l| {
                l.0.push(open.settings);
                l.1 = true;
            });
        }
        return Flow::Cancel;
    }
    OPEN.with_borrow_mut(|o| {
        let Some(o) = o.as_mut() else {
            return;
        };
        if has_text_box(&o.settings) && inside(at(LABEL_INPUT, x, y), mouse) {
            let shift = event.modifiers & 1 != 0;
            o.text.click(host, mouse[0], shift, event.double_click);
        } else {
            o.text.blur();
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
    if event.key == "key.keyboard.escape" {
        return Flow::Continue;
    }
    OPEN.with_borrow_mut(|o| match o {
        Some(o) if o.text.focused() => {
            if matches!(
                event.key,
                "key.keyboard.enter" | "key.keyboard.keypad.enter"
            ) {
                o.text.blur();
            } else {
                o.text.key(host, event.key, event.modifiers);
                keep_text(o);
            }
            Flow::Cancel
        }
        _ => Flow::Continue,
    })
}

/// The text typed goes to its setting.
fn keep_text(o: &mut Open) {
    o.text.value().clone_into(text_of(&mut o.settings));
}

pub(super) fn screen_char_typed(
    host: &dyn ClientHost,
    event: &mut ScreenCharTypedPreEvent<'_>,
) -> Flow {
    if !ours(host) {
        return Flow::Continue;
    }
    let c = event.c;
    OPEN.with_borrow_mut(|o| {
        if let Some(o) = o.as_mut()
            && o.text.typed(c)
        {
            keep_text(o);
        }
    });
    Flow::Cancel
}

pub(super) fn text_boxes(each: &mut dyn FnMut(&mut TextBox)) {
    OPEN.with_borrow_mut(|o| {
        if let Some(o) = o {
            each(&mut o.text);
        }
    });
}

/// `onClose`: the settings go to the server at the next tick.
pub(super) fn screen_closing(host: &dyn ClientHost, screen: &ScreenView<'_>) {
    if screen.id != "mod" || host.mod_screen().is_some_and(|m| m != MOD) {
        return;
    }
    if let Some(open) = OPEN.with_borrow_mut(Option::take) {
        LATER.with_borrow_mut(|l| l.0.push(open.settings));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(source: Source, labels: bool) -> Offered {
        Offered {
            source,
            addon: None,
            labels,
            modes: None,
        }
    }

    fn addon(id: &str, label: &str) -> Offered {
        Offered {
            source: Source::Addon,
            addon: Some((id.into(), label.into())),
            labels: false,
            modes: None,
        }
    }

    #[test]
    fn settings_cross_the_wire() {
        let s = Settings {
            pos: [1, -2, 3],
            sources: vec![own(Source::TimeOfDay, true), own(Source::StopWatch, false)],
            source: 1,
            config: Config {
                label: "Clock".into(),
                cycle: 1,
                ..Config::default()
            },
            // The screen's alone, off the wire.
            saved: Default::default(),
            target: 2,
            rows: 4,
            line: 2,
            source_pos: [1, -2, 2],
            target_pos: [9, 9, 9],
            station: "Main".into(),
        };
        let saved = (s.config.clone(), s.source);
        assert_eq!(Settings::decode(&s.encode()), Some(Settings { saved, ..s }));
    }

    /// `DisplayLinkScreen.initGathererSourceSubOptions`: each source shows what the link has
    /// saved under its inputs' keys, not what was set on the screen, so coming back to the
    /// link's own source shows its own settings again; an addon's modes are its own.
    #[test]
    fn another_source_shows_the_links_saved_settings() {
        let modes = Modes {
            title: "Display".into(),
            options: vec!["Bar".into(), "Percent".into()],
            width: 95,
        };
        let battery = Offered {
            labels: true,
            modes: Some(modes),
            ..addon("mymod:battery", "Battery")
        };
        let sources = vec![
            own(Source::KineticSpeed, true),
            own(Source::FillLevel, true),
            own(Source::StationSummary, false),
            battery.clone(),
            Offered {
                addon: addon("mymod:other", "Other").addon,
                ..battery
            },
        ];
        let turn = |s: &mut Settings, up| step(s, [100.0, 30.0], SIZE, up, false).is_some();
        let open = |source, config| {
            let s = Settings {
                sources: sources.clone(),
                source,
                config,
                station: "Main".into(),
                ..Default::default()
            };
            Settings::decode(&s.encode()).unwrap()
        };
        let config = Config {
            label: "Speed".into(),
            directional: 1,
            mode: 1,
            ..Config::default()
        };
        let mut s = open(1, config.clone());
        s.config.label = "Typed".into();
        s.config.mode = 2;
        assert!(turn(&mut s, true));
        assert_eq!((s.source, &s.config), (0, &config));
        assert!(turn(&mut s, false));
        assert_eq!((s.source, &s.config), (1, &config));
        assert!(turn(&mut s, false));
        let summary = Config {
            filter: Some("Main".into()),
            name_column: Some(50),
            platform_column: Some(3),
            ..config.clone()
        };
        assert_eq!((s.source, &s.config), (2, &summary));
        assert!(turn(&mut s, false));
        assert_eq!((s.source, s.config.mode, &*s.config.label), (3, 0, "Speed"));

        let mut s = open(3, config.clone());
        s.config.mode = 0;
        assert!(turn(&mut s, false));
        assert_eq!((s.source, s.config.mode), (4, 0));
        assert!(turn(&mut s, true));
        assert_eq!((s.source, &s.config), (3, &config));
        for _ in 0..2 {
            assert!(turn(&mut s, true));
        }
        assert_eq!((s.source, s.config.mode), (1, 0));
    }

    /// `ModularGuiLine.saveValues`: only the settings the source has inputs for are written.
    #[test]
    fn a_source_saves_only_its_own_settings() {
        let sent = Config {
            label: "new".into(),
            directional: 1,
            mode: 1,
            cycle: 1,
            format: 1,
            interval: 1,
            filter: Some("new".into()),
            objective: Some("new".into()),
            name_column: Some(9),
            platform_column: Some(9),
            ..Config::default()
        };
        let before = Config {
            label: "old".into(),
            collected: 7,
            ..Config::default()
        };
        let saved = |offered: &Offered| {
            let mut into = before.clone();
            save_values(offered, &sent, &mut into);
            into
        };
        let speed = Config {
            directional: 1,
            ..before.clone()
        };
        assert_eq!(saved(&own(Source::KineticSpeed, false)), speed);
        let labelled = Config {
            label: "new".into(),
            ..speed
        };
        assert_eq!(saved(&own(Source::KineticSpeed, true)), labelled);
        let summary = Config {
            filter: Some("new".into()),
            name_column: Some(9),
            platform_column: Some(9),
            ..before.clone()
        };
        assert_eq!(saved(&own(Source::StationSummary, false)), summary);
        let scores = Config {
            objective: Some("new".into()),
            format: 1,
            ..before.clone()
        };
        assert_eq!(saved(&own(Source::Scoreboard, false)), scores);
        assert_eq!(saved(&addon("mymod:plain", "Plain")), before);
    }

    /// `ModularGuiLineBuilder.addTextInput`: 32 letters, whatever a client sends.
    #[test]
    fn a_link_s_texts_have_32_letters() {
        let long = "x".repeat(40);
        let sent = Config {
            label: long.clone(),
            filter: Some(long.clone()),
            objective: Some(long.clone()),
            ..Config::default()
        };
        let saved = |source, labels| {
            let mut into = Config::default();
            save_values(&own(source, labels), &sent, &mut into);
            into
        };
        assert_eq!(saved(Source::KineticSpeed, true).label, long[..32]);
        let filter = saved(Source::StationSummary, false).filter;
        assert_eq!(filter.as_deref(), Some(&long[..32]));
        let objective = saved(Source::Scoreboard, false).objective;
        assert_eq!(objective.as_deref(), Some(&long[..32]));
    }

    /// The screen shows and sends 32 letters of an older link's longer label.
    #[test]
    fn a_longer_label_stays_until_it_is_changed() {
        let saved = |sent: &str| {
            let mut into = Config {
                label: "x".repeat(40),
                ..Config::default()
            };
            let sent = Config {
                label: sent.into(),
                ..Config::default()
            };
            save_values(&own(Source::KineticSpeed, true), &sent, &mut into);
            into.label
        };
        assert_eq!(saved(&"x".repeat(32)), "x".repeat(40));
        assert_eq!(saved("short"), "short");
    }

    #[test]
    fn any_number_of_addon_sources_crosses_the_wire_and_the_chosen_ones_id_comes_back() {
        let long = format!("mymod:{}", "a".repeat(300));
        let mut sources: Vec<Offered> = (0..300)
            .map(|i| addon(&format!("mymod:s{i}"), &format!("Source {i}")))
            .collect();
        sources.push(addon(&long, "Long"));
        let s = Settings {
            sources,
            source: 300,
            target: 2,
            ..Default::default()
        };
        let mut opened = Settings::decode(&s.encode()).unwrap();
        opened.saved = Default::default();
        assert_eq!(opened, s);
        let answer = |s: &Settings| Settings::decode(&s.clone().answer().encode()).unwrap();
        assert_eq!(answer(&opened).chosen().unwrap().addon_id(), Some(&*long));
        opened.source = 299;
        let back = answer(&opened);
        assert_eq!(back.chosen().unwrap().addon_id(), Some("mymod:s299"));
        assert_eq!(back.sources.len(), 1);
    }

    #[test]
    fn an_addon_s_modes_cross_the_wire_and_the_answer_leaves_them_out() {
        let modes = Modes {
            title: "Display".into(),
            options: vec!["Bar".into(), "Percent".into(), "Stored".into()],
            width: 95,
        };
        let s = Settings {
            sources: vec![
                own(Source::TimeOfDay, true),
                Offered {
                    source: Source::Addon,
                    addon: Some(("mymod:battery".into(), "Battery".into())),
                    labels: true,
                    modes: Some(modes),
                },
                addon("mymod:plain", "Plain"),
            ],
            source: 1,
            target: 2,
            ..Default::default()
        };
        let decoded = Settings::decode(&s.encode()).unwrap();
        let saved = (s.config.clone(), s.source);
        let s = Settings { saved, ..s };
        assert_eq!(decoded, s);
        let answer = Settings::decode(&s.answer().encode()).unwrap();
        assert_eq!(answer.sources.len(), 1);
        assert_eq!(answer.source, 0);
        assert_eq!(
            answer.sources[0]
                .addon
                .as_ref()
                .map(|(id, label)| (id.as_str(), label.as_str())),
            Some(("mymod:battery", "Battery"))
        );
        assert_eq!(answer.sources[0].modes, None);
    }

    /// An addon's modes sit on the second row, scroll like Create's own choices and start over
    /// with another source.
    #[test]
    fn an_addon_s_modes_step() {
        let modes = Modes {
            title: "Display".into(),
            options: vec!["Bar".into(), "Percent".into(), "Stored".into()],
            width: 60,
        };
        let mut s = Settings {
            sources: vec![
                Offered {
                    source: Source::Addon,
                    addon: Some(("mymod:battery".into(), "Battery".into())),
                    labels: true,
                    modes: Some(modes),
                },
                Offered {
                    source: Source::Addon,
                    addon: Some(("mymod:state".into(), "State".into())),
                    labels: false,
                    modes: None,
                },
            ],
            target: 2,
            rows: 1,
            ..Default::default()
        };
        let size = SIZE;
        let on = [100.0, 75.0];
        assert!(has_text_box(&s));
        for (up, shift, mode, moved) in [
            (false, false, 1, true),
            (false, false, 2, true),
            (false, false, 2, false),
            (true, false, 1, true),
            (true, true, 0, true),
            (false, true, 2, true),
        ] {
            assert_eq!(step(&mut s, on, size, up, shift).is_some(), moved);
            assert_eq!(s.config.mode, mode);
        }
        // Past the input's width, and on the label's row.
        for off in [[121.0, 75.0], [100.0, 55.0]] {
            assert_eq!(step(&mut s, off, size, false, false), None);
        }
        // Set when the source had more modes: the first step leaves the last one.
        s.config.mode = 9;
        assert!(step(&mut s, on, size, true, false).is_some());
        assert_eq!(s.config.mode, 1);
        s.config.label = "\u{e000}FF0000red\u{e001}".into();
        let read = Settings::decode(&s.encode()).unwrap();
        assert_eq!(read.config.label, "FF0000red");
        assert!(step(&mut s, [100.0, 30.0], size, false, false).is_some());
        assert_eq!((s.source, s.config.mode), (1, 0));
        assert!(!has_text_box(&s));
        assert_eq!(step(&mut s, on, size, false, false), None);
    }

    #[test]
    fn an_addon_source_is_named_by_its_key_else_by_its_label() {
        let o = addon("mymod:meter/out", "Energy Output");
        let german = |key: &str| {
            (key == "mymod.display_source.meter/out").then(|| "Energieausgabe".to_owned())
        };
        assert_eq!(source_name(&o, german), "Energieausgabe");
        assert_eq!(source_name(&o, |_| None), "Energy Output");
    }

    #[test]
    fn a_long_source_name_stays_in_its_field() {
        let width = |t: &str| t.chars().count() as f32 * 6.0;
        assert_eq!(trimmed("Energy", 60.0, width), "Energy");
        assert_eq!(trimmed("Energy Output", 60.0, width), "Energy ...");
        assert_eq!(trimmed("ÆØÅÆØÅÆØÅÆØÅ", 60.0, width), "ÆØÅÆØÅÆ...");
    }
}
