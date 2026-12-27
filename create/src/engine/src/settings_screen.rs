//! Create's settings screens as Catnip has them (`config.ui`: `BaseConfigScreen`, `SubMenuConfigScreen`, `ConfigScreenList`,
//! `ConfirmationScreen`; MIT), and the menu they open from (`CreateMainMenuScreen`): the pages, what stands where, what a
//! press does, and the changes not saved yet. The glue draws it and carries out what it answers.

use crate::config::toml::Datum;
use crate::config::{Change, Client, Entry, Range, Server, Settings};

/// A file of settings. Create's third, `common`, has one value (`disableWorldGen`), here the server's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Client,
    Server,
}

impl Part {
    pub fn name(self) -> &'static str {
        match self {
            Part::Client => "client",
            Part::Server => "server",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    /// `CreateMainMenuScreen`.
    Menu,
    /// `BaseConfigScreen`.
    Parts,
    /// `SubMenuConfigScreen` with what stands in this table; "" is the file itself.
    Table(Part, String),
}

/// A setting by its place in its file's table.
pub type Index = usize;

/// What can be pressed or typed into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Return,
    Configure,
    CurseForge,
    Modrinth,
    ReportBugs,
    Support,
    Open(Part),
    Back,
    Save,
    Discard,
    ResetAll,
    /// Shows whether the server's values may be changed; does nothing.
    Lock,
    Enter(String),
    Toggle(Index),
    Cycle(Index, i8),
    Number(Index),
    Reset(Index),
    Search,
    Answer(Answer),
}

/// `ConfirmationScreen.Response`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Confirm,
    DontSave,
    Cancel,
}

/// A question over the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    Save,
    Discard,
    ResetAll,
    /// Leaving with changes: to a page, or out of the screen.
    Leave(Option<Page>),
}

/// What is left to the glue.
#[derive(Clone, Debug, PartialEq)]
pub enum Does {
    Nothing,
    /// The screen closes: `out` also closes the game's menu it was opened from.
    Close {
        out: bool,
    },
    /// Writes the changes; `close` as [`Does::Close`] with `out` after it.
    Save {
        part: Part,
        changes: Vec<Change>,
        close: bool,
    },
    Link(&'static str),
}

const CURSEFORGE: &str = "https://www.curseforge.com/minecraft/mc-mods/create";
const MODRINTH: &str = "https://modrinth.com/mod/create";
/// The port's own: what fails here is the port's, not Create's.
const ISSUES: &str = "https://github.com/OlaHulleberg/create-sunrise/issues";
const SUPPORT: &str = "https://github.com/Creators-of-Create/Create/wiki/Supporting-the-Project";

/// Who looks at the server's values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Access {
    pub in_world: bool,
    pub may_change: bool,
    /// Plays on another's world or server, so the lock shows.
    pub guest: bool,
}

/// `[x, y, width, height]` in GUI pixels.
pub type Rect = [f32; 4];

#[derive(Clone, Debug, PartialEq)]
pub struct Widget {
    pub act: Act,
    pub rect: Rect,
    pub on: bool,
    /// In the list, so cut off at its edges.
    pub listed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Table(String),
    Setting(Index),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub row: Row,
    pub rect: Rect,
    /// How far its label may go, from the row's left.
    pub label: f32,
}

/// Where everything stands on a screen of one size.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub widgets: Vec<Widget>,
    pub list: Rect,
    pub lines: Vec<Line>,
    /// How far the list can be scrolled.
    pub most: f32,
}

const ROW: f32 = 40.0;
/// `ValueEntry.resetWidth`.
const RESET: f32 = 28.0;

pub struct Screen {
    pub page: Page,
    /// The page the screen opened with: back from it closes it.
    first: Page,
    pub ask: Option<Ask>,
    pub access: Access,
    values: [Vec<Entry>; 2],
    defaults: [Vec<Entry>; 2],
    changes: [Vec<(Index, Datum)>; 2],
    /// Saved changes the values don't have yet: the server's answer is on its way.
    sent: [Vec<(Index, Datum)>; 2],
    pub search: String,
    /// Numbers as they are typed.
    typed: Vec<(Index, String)>,
    pub scroll: f32,
    pub focus: Option<Act>,
}

impl Default for Screen {
    fn default() -> Self {
        let defaults = [Client::default().entries(), Server::default().entries()];
        Screen {
            page: Page::Menu,
            first: Page::Menu,
            ask: None,
            access: Access::default(),
            values: defaults.clone(),
            defaults,
            changes: Default::default(),
            sent: Default::default(),
            search: String::new(),
            typed: Vec::new(),
            scroll: 0.0,
            focus: None,
        }
    }
}

impl Screen {
    /// Opens with `page`. Changes neither saved nor given up are still there, as in Create (`ConfigHelper.changes`): the
    /// screen may have been closed by a death.
    pub fn open(&mut self, page: Page) {
        self.first = page.clone();
        self.ask = None;
        self.go(page);
    }

    /// The page it opened with.
    pub fn first(&self) -> &Page {
        &self.first
    }

    fn go(&mut self, page: Page) {
        self.page = page;
        self.search.clear();
        self.typed.clear();
        self.scroll = 0.0;
        self.focus = None;
    }

    /// The values in force now.
    pub fn set_values(&mut self, part: Part, values: Vec<Entry>) {
        let i = part as usize;
        if self.values[i] != values {
            self.values[i] = values;
            self.sent[i].clear();
            let now = &self.values[i];
            self.changes[i].retain(|(at, v)| now[*at].value != *v);
            if self.part() == Some(part) {
                self.keep_typed();
            }
        }
    }

    /// The server answered: what it didn't take is as it was.
    pub fn answered(&mut self, part: Part) {
        self.sent[part as usize].clear();
        if self.part() == Some(part) {
            self.keep_typed();
        }
    }

    /// The world is left: its server's changes go with it.
    pub fn left_world(&mut self) {
        self.changes[Part::Server as usize].clear();
        self.sent[Part::Server as usize].clear();
    }

    pub fn part(&self) -> Option<Part> {
        match self.page {
            Page::Table(part, _) => Some(part),
            _ => None,
        }
    }

    /// Setting `i` of the open page's file, and its default.
    pub fn setting(&self, i: Index) -> (&Entry, &Datum) {
        let part = self.part().unwrap_or(Part::Client) as usize;
        (&self.values[part][i], &self.defaults[part][i].value)
    }

    /// `ConfigHelper.getValue`.
    pub fn value(&self, i: Index) -> &Datum {
        let part = self.part().unwrap_or(Part::Client) as usize;
        let of = |list: &'_ [(Index, Datum)]| list.iter().position(|(at, _)| *at == i);
        if let Some(n) = of(&self.changes[part]) {
            return &self.changes[part][n].1;
        }
        match of(&self.sent[part]) {
            Some(n) => &self.sent[part][n].1,
            None => &self.values[part][i].value,
        }
    }

    pub fn is_changed(&self, i: Index) -> bool {
        let changes = self.part().map(|p| &self.changes[p as usize]);
        changes.is_some_and(|c| c.iter().any(|(at, _)| *at == i))
    }

    /// How many changes of the open file aren't saved.
    pub fn unsaved(&self) -> usize {
        self.part().map_or(0, |p| self.changes[p as usize].len())
    }

    pub fn may_change(&self) -> bool {
        match self.part() {
            Some(Part::Server) => self.access.may_change,
            _ => true,
        }
    }

    /// `ConfigHelper.setValue`.
    fn set(&mut self, i: Index, value: Datum) {
        let Some(part) = self.part() else { return };
        self.changes[part as usize].retain(|(at, _)| *at != i);
        if *self.value(i) != value {
            self.changes[part as usize].push((i, value));
        }
    }

    // -----------------------------------------------------------------------------------------
    // Tables and rows

    /// The tables right under `table` of the open file, and its own settings.
    fn inside(&self, part: Part, table: &str) -> (Vec<String>, Vec<Index>) {
        let mut tables: Vec<String> = Vec::new();
        let mut settings = Vec::new();
        for (i, e) in self.values[part as usize].iter().enumerate() {
            if e.section == table {
                settings.push(i);
            } else if let Some(below) = under(e.section, table) {
                let next = below.split('.').next().unwrap_or(below);
                let full = &e.section[..e.section.len() - below.len() + next.len()];
                if !tables.iter().any(|t| t == full) {
                    tables.push(full.to_owned());
                }
            }
        }
        (tables, settings)
    }

    /// The table a table with nothing but another in it opens instead (`SubMenuConfigScreen.init`).
    fn only_table(&self, part: Part, table: &str) -> Option<String> {
        match self.inside(part, table) {
            (mut tables, settings) if tables.len() == 1 && settings.is_empty() => tables.pop(),
            _ => None,
        }
    }

    fn table_page(&self, part: Part, table: &str) -> Page {
        let mut table = table.to_owned();
        while let Some(only) = self.only_table(part, &table) {
            table = only;
        }
        Page::Table(part, table)
    }

    /// Where back leads from a page; None out of the screen.
    fn parent(&self) -> Option<Page> {
        if self.page == self.first {
            return None;
        }
        let (part, mut table) = match &self.page {
            Page::Menu => return None,
            Page::Parts => return Some(Page::Menu),
            Page::Table(part, table) => (*part, table.as_str()),
        };
        while !table.is_empty() {
            table = table.rsplit_once('.').map_or("", |(above, _)| above);
            if self.only_table(part, table).is_none() {
                return Some(Page::Table(part, table.to_owned()));
            }
        }
        Some(Page::Parts)
    }

    /// The rows of the open table: tables first, each kind by its label; or what the search finds in it and below.
    pub fn rows(&self) -> Vec<Row> {
        let Page::Table(part, table) = &self.page else {
            return Vec::new();
        };
        let values = &self.values[*part as usize];
        let query: String = self.search.to_lowercase().split_whitespace().collect();
        if query.is_empty() {
            let (mut tables, mut settings) = self.inside(*part, table);
            tables.sort_by_key(|t| table_label(t));
            settings.sort_by_key(|i| label(values[*i].name));
            let tables = tables.into_iter().map(Row::Table);
            return tables
                .chain(settings.into_iter().map(Row::Setting))
                .collect();
        }
        let mut found: Vec<(f32, Index)> = Vec::new();
        for (i, e) in values.iter().enumerate() {
            let within =
                table.is_empty() || e.section == table || under(e.section, table).is_some();
            let score = relevance(&query, &e.name.to_lowercase());
            if within && score <= 0.8 {
                found.push((score, i));
            }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found.into_iter().map(|(_, i)| Row::Setting(i)).collect()
    }

    // -----------------------------------------------------------------------------------------
    // Where it stands

    /// The screen at `size`; `width` measures a text.
    pub fn layout(&self, size: [f32; 2], width: &dyn Fn(&str) -> f32) -> Layout {
        let mut out = Layout::default();
        let [w, h] = size.map(f32::floor);
        let mid = [(w / 2.0).floor(), (h / 2.0).floor()];
        match self.page {
            Page::Menu => menu(&mut out, mid[0], h),
            Page::Parts => self.parts(&mut out, mid),
            Page::Table(part, _) => self.table(&mut out, part, [w, h], mid, width),
        }
        if let Some(ask) = &self.ask {
            for widget in &mut out.widgets {
                widget.on = false;
            }
            self.question(&mut out, ask, mid);
        }
        out
    }

    fn parts(&self, out: &mut Layout, [x, y]: [f32; 2]) {
        out.put(
            Act::Open(Part::Client),
            [x - 100.0, y - 45.0, 200.0, 16.0],
            true,
        );
        let rect = [x - 100.0, y + 15.0, 200.0, 16.0];
        out.put(Act::Open(Part::Server), rect, self.access.in_world);
        out.put(Act::Back, [x - 134.0, y, 20.0, 20.0], true);
    }

    fn table(
        &self,
        out: &mut Layout,
        part: Part,
        [w, h]: [f32; 2],
        [x, y]: [f32; 2],
        width: &dyn Fn(&str) -> f32,
    ) {
        let wide = (w - 80.0).min(300.0);
        let half = (wide / 2.0).floor();
        let (left, right) = (x - half - 30.0, x + half + 10.0);
        let may = self.may_change();
        let button = |x, y| [x, y, 20.0, 20.0];
        out.list = [x - half, 35.0, wide, h - 80.0];

        let rows = self.rows();
        let [lx, ly, lw, lh] = out.list;
        out.most = (rows.len() as f32 * ROW + 3.0 - (lh - 4.0)).max(0.0);
        let scroll = self.scroll.clamp(0.0, out.most);
        for (n, row) in rows.into_iter().enumerate() {
            let y = ly + 7.0 + n as f32 * ROW - scroll;
            let rect = [lx + 10.0, y, lw - 16.0, ROW - 4.0];
            let label = self.row(out, &row, rect, may, width);
            out.lines.push(Line { row, rect, label });
        }

        out.put(Act::Search, [x - half, h - 35.0, wide, 20.0], true);
        out.put(Act::Save, button(left, y - 25.0), may && self.unsaved() > 0);
        out.put(Act::Discard, button(left, y + 5.0), self.unsaved() > 0);
        out.put(Act::Back, button(left, y + 65.0), true);
        out.put(Act::ResetAll, button(right, y - 25.0), may);
        if part == Part::Server && self.access.guest {
            out.put(Act::Lock, button(right, y + 5.0), false);
        }
    }

    /// The widgets of a row; how far its label may go.
    fn row(
        &self,
        out: &mut Layout,
        row: &Row,
        [x, y, w, h]: Rect,
        may: bool,
        width: &dyn Fn(&str) -> f32,
    ) -> f32 {
        let label = (w * 0.4).floor() + 30.0;
        let right = x + w;
        let mut put = |act, rect, on| {
            out.widgets.push(Widget {
                act,
                rect,
                on,
                listed: true,
            })
        };
        let i = match row {
            Row::Table(table) => {
                let rect = [right - 108.0, y + 10.0, 35.0, h - 20.0];
                put(Act::Enter(table.clone()), rect, true);
                return label.min(w - 113.0) - 10.0;
            }
            Row::Setting(i) => *i,
        };
        let (e, default) = self.setting(i);
        let end = match &e.value {
            Datum::Bool(_) => {
                let rect = [right - 80.0 - RESET, y + 10.0, 35.0, h - 20.0];
                put(Act::Toggle(i), rect, may);
                rect[0]
            }
            Datum::Text(_) => {
                let from = x + (label + 4.0).min(w - RESET - 109.0);
                put(Act::Cycle(i, -1), [from, y + 10.0, 42.0, 16.0], may);
                let next = [right - 58.0 - RESET, y + 10.0, 42.0, 16.0];
                put(Act::Cycle(i, 1), next, may);
                from
            }
            _ => {
                let (min, max) = bounds(e);
                let max = max.as_deref().map_or(0.0, width);
                // Create's own box lets a long upper bound run under the reset button.
                let from = right - 82.0 - RESET - (max - 42.0).max(0.0).ceil();
                let room = 78.0 - max;
                let wide = (width(&self.number(i)) + 14.0)
                    .max(40.0)
                    .min(room.max(40.0));
                put(Act::Number(i), [from, y + 8.0, wide.ceil(), 20.0], may);
                from - min.as_deref().map_or(0.0, width)
            }
        };
        let reset = [right - RESET + 6.0, y + 10.0, RESET - 12.0, 16.0];
        put(Act::Reset(i), reset, may && self.value(i) != default);
        label.min(end - x - 5.0) - 10.0
    }

    /// `ConfirmationScreen.init`.
    fn question(&self, out: &mut Layout, ask: &Ask, [x, y]: [f32; 2]) {
        let leaving = matches!(ask, Ask::Leave(_));
        let mut answers = vec![(Answer::Confirm, !leaving || self.may_change())];
        if leaving {
            answers.push((Answer::DontSave, true));
        }
        answers.push((Answer::Cancel, true));
        let from = x - 8.0 - if leaving { 105.0 } else { 70.0 };
        for (n, (answer, on)) in answers.into_iter().enumerate() {
            let rect = [from + 82.0 * n as f32, y - 3.0, 70.0, 16.0];
            out.put(Act::Answer(answer), rect, on);
        }
    }

    // -----------------------------------------------------------------------------------------
    // What is done to it

    /// What stands at `at`.
    pub fn hit(&self, layout: &Layout, at: [f32; 2]) -> Option<Act> {
        let inside = |[x, y, w, h]: Rect, pad: f32| {
            x - pad <= at[0] && y - pad <= at[1] && at[0] < x + w + pad && at[1] < y + h + pad
        };
        let hit = layout.widgets.iter().rev().find(|w| {
            // `BoxWidget.isMouseOver` counts its border; vanilla's buttons and text fields have none.
            let pad = match (&self.page, &w.act) {
                (Page::Menu, _) | (_, Act::Search | Act::Number(_)) => 0.0,
                (_, Act::Reset(_) | Act::Toggle(_) | Act::Cycle(..) | Act::Enter(_)) => 2.0,
                _ => 4.0,
            };
            inside(w.rect, pad) && (!w.listed || inside(layout.list, 0.0))
        })?;
        hit.on.then(|| hit.act.clone())
    }

    /// `act` was pressed; with the right button a text field empties.
    pub fn press(&mut self, act: Act, right: bool) -> Does {
        self.focus = matches!(act, Act::Search | Act::Number(_)).then(|| act.clone());
        match act {
            Act::Return => return Does::Close { out: false },
            Act::Configure => self.go(Page::Parts),
            Act::CurseForge => return Does::Link(CURSEFORGE),
            Act::Modrinth => return Does::Link(MODRINTH),
            Act::ReportBugs => return Does::Link(ISSUES),
            Act::Support => return Does::Link(SUPPORT),
            Act::Open(part) => {
                let page = self.table_page(part, "");
                self.go(page);
            }
            Act::Back => return self.back(),
            Act::Save if self.unsaved() > 0 => self.ask = Some(Ask::Save),
            Act::Discard if self.unsaved() > 0 => self.ask = Some(Ask::Discard),
            Act::ResetAll => self.ask = Some(Ask::ResetAll),
            Act::Save | Act::Discard | Act::Lock => {}
            Act::Enter(table) => {
                if let Some(part) = self.part() {
                    let page = self.table_page(part, &table);
                    self.go(page);
                }
            }
            Act::Toggle(i) => {
                if let Datum::Bool(on) = *self.value(i) {
                    self.set(i, Datum::Bool(!on));
                }
            }
            Act::Cycle(i, by) => {
                let names = self.setting(i).0.names;
                if let Datum::Text(now) = self.value(i)
                    && let Some(at) = names.iter().position(|n| n == now)
                {
                    let next = (at as i64 + i64::from(by)).rem_euclid(names.len() as i64);
                    self.set(i, Datum::Text(names[next as usize].into()));
                }
            }
            Act::Search if right => self.type_search(String::new()),
            Act::Number(i) if right => self.type_number(i, String::new()),
            Act::Search | Act::Number(_) => {}
            Act::Reset(i) => {
                let default = self.setting(i).1.clone();
                self.set(i, default);
                self.typed.retain(|(at, _)| *at != i);
            }
            Act::Answer(answer) => return self.answer(answer),
        }
        Does::Nothing
    }

    fn answer(&mut self, answer: Answer) -> Does {
        let Some(ask) = self.ask.take() else {
            return Does::Nothing;
        };
        let confirmed = answer == Answer::Confirm;
        match ask {
            Ask::Save if confirmed => return self.save(false),
            Ask::Discard if confirmed => self.discard(),
            Ask::ResetAll if confirmed => {
                let part = self.part().unwrap_or(Part::Client) as usize;
                for i in 0..self.defaults[part].len() {
                    self.set(i, self.defaults[part][i].value.clone());
                }
                self.typed.clear();
            }
            Ask::Leave(to) if answer != Answer::Cancel => {
                let does = if confirmed {
                    self.save(to.is_none())
                } else {
                    self.discard();
                    match to {
                        None => Does::Close { out: true },
                        Some(_) => Does::Nothing,
                    }
                };
                if let Some(page) = to {
                    self.go(page);
                }
                return does;
            }
            _ => {}
        }
        Does::Nothing
    }

    fn discard(&mut self) {
        if let Some(part) = self.part() {
            self.changes[part as usize].clear();
            self.typed.clear();
        }
    }

    fn save(&mut self, close: bool) -> Does {
        let Some(part) = self.part() else {
            return Does::Nothing;
        };
        let changes = std::mem::take(&mut self.changes[part as usize]);
        let values = &self.values[part as usize];
        let asked = changes.iter().map(|(i, value)| Change {
            section: values[*i].section.into(),
            name: values[*i].name.into(),
            value: value.clone(),
        });
        let asked = asked.collect();
        self.sent[part as usize] = changes;
        Does::Save {
            part,
            changes: asked,
            close,
        }
    }

    /// `SubMenuConfigScreen.attemptBackstep`: one page up. Leaving the file with changes asks first.
    pub fn back(&mut self) -> Does {
        let to = self.parent();
        if self.unsaved() > 0 && !matches!(to, Some(Page::Table(..))) {
            self.ask = Some(Ask::Leave(to));
            return Does::Nothing;
        }
        match to {
            Some(page) => self.go(page),
            None => return Does::Close { out: false },
        }
        Does::Nothing
    }

    /// `onClose`: Escape leaves the screen altogether, a question first.
    pub fn escape(&mut self) -> Does {
        if self.ask.take().is_some() {
            return Does::Nothing;
        }
        if self.unsaved() > 0 {
            self.ask = Some(Ask::Leave(None));
            return Does::Nothing;
        }
        Does::Close { out: true }
    }

    pub fn type_search(&mut self, text: String) {
        if self.search != text {
            self.search = text;
            self.scroll = 0.0;
        }
    }

    /// What the number's field shows.
    pub fn number(&self, i: Index) -> String {
        match self.typed.iter().find(|(at, _)| *at == i) {
            Some((_, text)) => text.clone(),
            None => shown(self.setting(i).0, self.value(i)),
        }
    }

    /// Whether what is typed for a number isn't one in its range; the value is then as before.
    pub fn is_wrong(&self, i: Index) -> bool {
        let typed = self.typed.iter().find(|(at, _)| *at == i);
        typed.is_some_and(|(_, text)| parse(self.setting(i).0, text).is_none())
    }

    pub fn type_number(&mut self, i: Index, text: String) {
        self.typed.retain(|(at, _)| *at != i);
        if let Some(value) = parse(self.setting(i).0, &text) {
            self.set(i, value);
        }
        self.typed.push((i, text));
    }

    /// Drops what was typed for a number that has another value now.
    fn keep_typed(&mut self) {
        let typed = std::mem::take(&mut self.typed);
        let keep = |(i, text): &(Index, String)| {
            parse(self.setting(*i).0, text).is_none_or(|v| v == *self.value(*i))
        };
        self.typed = typed.into_iter().filter(keep).collect();
    }

    /// A wheel's notches over the list.
    pub fn scroll_by(&mut self, layout: &Layout, notches: f32) {
        self.scroll = (self.scroll - notches * ROW / 2.0).clamp(0.0, layout.most);
    }

    /// Tab, or with `back` Shift and Tab: the next thing that can be pressed, brought into view.
    pub fn step(&mut self, layout: &Layout, back: bool) {
        let on: Vec<&Widget> = layout.widgets.iter().filter(|w| w.on).collect();
        let now = on.iter().position(|w| Some(&w.act) == self.focus.as_ref());
        let next = match (now, back) {
            (Some(n), false) => (n + 1) % on.len(),
            (Some(n), true) => (n + on.len() - 1) % on.len(),
            (None, false) => 0,
            (None, true) => on.len().saturating_sub(1),
        };
        let Some(widget) = on.get(next) else { return };
        self.focus = Some(widget.act.clone());
        if widget.listed {
            let ([_, top, _, height], [_, y, _, h]) = (layout.list, widget.rect);
            let above = top + 12.0 - y;
            let below = y + h + 12.0 - (top + height);
            self.scroll = (self.scroll + below.max(0.0) - above.max(0.0)).clamp(0.0, layout.most);
        }
    }

    /// The page's title (`SubMenuConfigScreen.renderWindow`).
    pub fn title(&self) -> String {
        match &self.page {
            Page::Table(part, table) if table.is_empty() => {
                format!("create > {} > root", part.name())
            }
            Page::Table(part, table) => {
                format!("create > {} > {}", part.name(), table_label(table))
            }
            _ => String::new(),
        }
    }
}

impl Layout {
    fn put(&mut self, act: Act, rect: Rect, on: bool) {
        self.widgets.push(Widget {
            act,
            rect,
            on,
            listed: false,
        });
    }

    pub fn rect(&self, act: &Act) -> Option<Rect> {
        let widget = self.widgets.iter().find(|w| w.act == *act);
        widget.map(|w| w.rect)
    }
}

/// `CreateMainMenuScreen.addButtons`. The port has no Ponder, whose index has the place right of the two sites.
fn menu(out: &mut Layout, x: f32, h: f32) {
    let y = (h / 4.0).floor() + 40.0;
    out.put(Act::Configure, [x - 100.0, y + 8.0, 200.0, 20.0], true);
    out.put(Act::CurseForge, [x - 100.0, y + 32.0, 98.0, 20.0], true);
    out.put(Act::Modrinth, [x + 2.0, y + 32.0, 98.0, 20.0], true);
    out.put(Act::Support, [x - 100.0, y + 68.0, 98.0, 20.0], true);
    out.put(Act::ReportBugs, [x + 2.0, y + 68.0, 98.0, 20.0], true);
    out.put(Act::Return, [x - 100.0, y + 92.0, 200.0, 20.0], true);
}

/// The rows of the title's and the pause menu's buttons (`OpenCreateMenuButton.MenuRows`): the texts of the left and
/// the right button of each.
pub const TITLE_ROWS: [[&str; 2]; 4] = [
    ["menu.singleplayer", "menu.singleplayer"],
    ["menu.multiplayer", "menu.multiplayer"],
    ["fml.menu.mods", "menu.online"],
    ["narrator.button.language", "narrator.button.accessibility"],
];
pub const PAUSE_ROWS: [[&str; 2]; 5] = [
    ["menu.returnToGame", "menu.returnToGame"],
    ["gui.advancements", "gui.stats"],
    ["menu.sendFeedback", "menu.reportBugs"],
    ["menu.options", "menu.shareToLan"],
    ["menu.returnToMenu", "menu.returnToMenu"],
];

const BUTTON: f32 = 20.0;

/// Where the button to Create's menu goes, `offset` beside the button `row` of a menu `width` wide
/// (`OpenConfigButtonHandler.onGuiInit`). Where one of `others` is already it moves on outwards, then to the other side.
pub fn menu_button(row: Rect, offset: i32, others: &[Rect], width: f32) -> Option<Rect> {
    let beside = |left: bool, gap: f32| {
        let mut x = match left {
            true => row[0] - gap - BUTTON,
            false => row[0] + row[2] + gap,
        };
        while x >= 0.0 && x + BUTTON <= width {
            let over = others.iter().find(|o| {
                x < o[0] + o[2]
                    && o[0] < x + BUTTON
                    && row[1] < o[1] + o[3]
                    && o[1] < row[1] + BUTTON
            });
            let Some(over) = over else {
                return Some([x, row[1], BUTTON, BUTTON]);
            };
            x = match left {
                true => over[0] - gap.max(1.0) - BUTTON,
                false => over[0] + over[2] + gap.max(1.0),
            };
        }
        None
    };
    let (left, gap) = (offset < 0, offset.unsigned_abs() as f32);
    beside(left, gap).or_else(|| beside(!left, gap))
}

/// What `section` has after `table` and its dot.
fn under<'a>(section: &'a str, table: &str) -> Option<&'a str> {
    if table.is_empty() {
        return Some(section);
    }
    section.strip_prefix(table)?.strip_prefix('.')
}

pub fn table_label(table: &str) -> String {
    label(table.rsplit('.').next().unwrap_or(table))
}

/// `ConfigScreen.toHumanReadable`: `maxBeltLength` and `belt` as `Max Belt Length` and `Belt`.
pub fn label(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    let kind = |c: char| (c.is_lowercase(), c.is_uppercase(), c.is_ascii_digit());
    let mut words: Vec<String> = vec![String::new()];
    for (i, &c) in chars.iter().enumerate() {
        let before = i.checked_sub(1).map(|b| chars[b]);
        let after = chars.get(i + 1);
        let begins = before.is_some_and(|b| {
            let capital = b.is_uppercase() && c.is_lowercase();
            let last = c.is_uppercase() && after.is_some_and(|a| a.is_lowercase());
            (kind(b) != kind(c) && !capital) || (b.is_uppercase() && last)
        });
        if c == '_' || begins {
            words.push(String::new());
        }
        if c != '_'
            && let Some(word) = words.last_mut()
        {
            match word.is_empty() {
                true => word.extend(c.to_uppercase()),
                false => word.push(c),
            }
        }
    }
    words.retain(|w| !w.is_empty());
    words.join(" ")
}

/// `ConfigScreenList.relevanceScore`: 0 for a name with the query in it, up to 1 for one that is nothing like it.
fn relevance(query: &str, name: &str) -> f32 {
    let (query_chars, name_chars): (Vec<char>, Vec<char>) =
        (query.chars().collect(), name.chars().collect());
    // Edits to make the query of a part of the name that ends at each letter.
    let mut row = vec![0; name_chars.len() + 1];
    for (i, q) in query_chars.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, n) in name_chars.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if q == n {
                diagonal
            } else {
                diagonal.min(above).min(row[j]) + 1
            };
            diagonal = above;
        }
    }
    let edits = row.into_iter().min().unwrap_or(0);
    if edits > query_chars.len() / 3 {
        return 1.0;
    }
    let score = edits as f32 / query_chars.len() as f32;
    if name.contains(query) {
        score * 0.5
    } else {
        score
    }
}

/// `[in Ticks]` of a setting's comment, as `in Ticks`, and the lines to show.
pub fn comment(e: &Entry) -> (Option<&'static str>, Vec<&'static str>) {
    let lines = e.comment.iter().copied();
    let lines: Vec<_> = lines.filter(|l| !l.starts_with("[@cui:")).collect();
    let unit = |l: &&'static str| {
        l.strip_prefix('[')?
            .strip_suffix(']')
            .filter(|u| u.starts_with("in "))
    };
    (lines.iter().find_map(unit), lines)
}

fn is_hex(e: &Entry) -> bool {
    e.comment.contains(&"[@cui:IntDisplay:#]")
}

/// A number as its field has it.
fn shown(e: &Entry, value: &Datum) -> String {
    match value {
        Datum::Int(v) if is_hex(e) => format!("#{:X}", *v as i32),
        Datum::Float(v) => java_float(*v as f32),
        v => v.to_string(),
    }
}

/// `Float.toString`.
fn java_float(v: f32) -> String {
    if v != 0.0 && !(1e-3..1e7).contains(&v.abs()) {
        let text = format!("{v:E}");
        let (number, exponent) = text.split_once('E').unwrap_or((&text, "0"));
        let point = if number.contains('.') { "" } else { ".0" };
        return format!("{number}{point}E{exponent}");
    }
    format!("{v:?}")
}

/// What was typed as a value of the setting; None if it is no number or outside the range.
fn parse(e: &Entry, text: &str) -> Option<Datum> {
    let (value, number) = match &e.value {
        Datum::Int(_) => {
            let bits = |digits: &str, radix| {
                let digits = (!digits.starts_with('+')).then_some(digits)?;
                u32::from_str_radix(digits, radix).ok().map(|v| v as i32)
            };
            let v = if let Some(hex) = text.strip_prefix('#').or(text.strip_prefix("0x")) {
                bits(hex, 16)?
            } else if let Some(binary) = text.strip_prefix("0b") {
                bits(binary, 2)?
            } else {
                text.parse::<i32>().ok()?
            };
            (Datum::Int(i64::from(v)), f64::from(v))
        }
        Datum::Float(_) => {
            let v: f32 = text.trim().parse().ok()?;
            (Datum::Float(f64::from(v)), f64::from(v))
        }
        _ => return None,
    };
    let Range { min, max } = e.range;
    (min <= number && number <= max).then_some(value)
}

/// `NumberEntry`'s "1 < " before and " < 10" after the field, where the range ends before the kind does.
pub fn bounds(e: &Entry) -> (Option<String>, Option<String>) {
    let (least, most) = match e.value {
        Datum::Int(_) => (f64::from(i32::MIN), f64::from(i32::MAX)),
        _ => (f64::from(f32::MIN), f64::from(f32::MAX)),
    };
    let text = |v: f64| match e.value {
        Datum::Int(_) => bound(&format!("{v}"), v),
        _ => bound(&java_float(v as f32), v),
    };
    let Range { min, max } = e.range;
    (
        (min > least).then(|| format!("{} < ", text(min))),
        (max < most).then(|| format!(" < {}", text(max))),
    )
}

/// `NumberEntry.formatBound`: as `%.2E` if that is shorter.
fn bound(plain: &str, v: f64) -> String {
    let text = format!("{v:.2E}");
    let (number, exponent) = text.split_once('E').unwrap_or((&text, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let sign = if exponent < 0 { '-' } else { '+' };
    let short = format!("{number}E{sign}{:02}", exponent.abs());
    match short.len() < plain.len() {
        true => short,
        false => plain.to_owned(),
    }
}

#[cfg(test)]
mod tests;
