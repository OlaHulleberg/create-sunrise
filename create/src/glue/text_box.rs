//! The text boxes of Create's screens: the game's `EditBox` over the mod API's [`TextEdit`], with its cursor,
//! selection, clipboard and the part of a long text that shows, and on top of it the box that offers names to
//! take (`DestinationSuggestions`).

use super::trains::gui::{inside, millis};
use crate::platform::client::widgets::{EditKey, utf16_len, utf16_prefix};
use crate::platform::{ClientHost, DrawContext, Flow, Text, TextEdit};
use create_engine::schedule::suggested_stations;
use std::cell::Cell;
use std::ops::Range;

/// How a box's text is drawn: its colour, and whether it has a shadow.
#[derive(Clone, Copy)]
pub(crate) struct Look(pub u32, pub bool);

const SELECTION: u32 = 0xFF00_00FF;
const SELECTED: u32 = 0xFFFF_FFFF;

/// `text` within a box's `setMaxLength`, as the server takes it.
pub(crate) fn cut(text: &str, max: usize) -> String {
    utf16_prefix(text, max)
}

/// What a box leaves of the text `was`: a box that still shows its beginning changed nothing, so an older,
/// longer text stays whole.
pub(crate) fn left(was: &str, now: &str, max: usize) -> String {
    let now = cut(now, max);
    if now == cut(was, max) {
        was.to_owned()
    } else {
        now
    }
}

/// `EditBox.setFilter` of a box for whole numbers.
pub(crate) fn whole_number(text: &str) -> bool {
    text.is_empty() || text.parse::<i32>().is_ok()
}

/// The width of `s` in the client's font.
fn width(host: &dyn ClientHost) -> impl Fn(&str) -> f32 + '_ {
    |s| host.text_width(&Text::literal(s)) as f32
}

/// Whether the key the game's shortcuts go by (`hasControlDown`) is among `modifiers`.
fn control(modifiers: u32) -> bool {
    modifiers & if cfg!(target_os = "macos") { 8 } else { 2 } != 0
}

/// `EditBox`.
#[derive(Clone, Debug)]
pub(crate) struct TextBox {
    text: TextEdit,
    allows: fn(&str) -> bool,
    focused: bool,
    /// The button went down in it and is held: the mouse selects.
    held: bool,
    /// The first character shown (`displayPos`).
    first: usize,
    /// Where its text was last drawn and how wide it may be: x, y, width.
    place: [f32; 3],
    /// When the cursor last moved: it blinks from then on.
    moved: u128,
}

impl TextBox {
    pub fn new(max: usize, value: &str) -> Self {
        Self::filtered(max, value, |_| true)
    }

    /// A box that refuses every change after which `allows` says no.
    pub fn filtered(max: usize, value: &str, allows: fn(&str) -> bool) -> Self {
        let mut new = Self {
            text: TextEdit::new(max),
            allows,
            focused: false,
            held: false,
            first: 0,
            place: [0.0; 3],
            moved: 0,
        };
        new.set(value);
        new
    }

    pub fn value(&self) -> &str {
        &self.text.value
    }

    pub fn is_blank(&self) -> bool {
        self.text.value.trim().is_empty()
    }

    /// `setValue`: the cursor after the text.
    pub fn set(&mut self, value: &str) {
        self.change(|t| t.set_value(value));
    }

    pub fn focused(&self) -> bool {
        self.focused
    }

    pub fn focus(&mut self) {
        self.focused = true;
        self.held = false;
        self.moved = millis();
    }

    /// The focus, and the whole text selected: typing replaces it.
    pub fn focus_all(&mut self) {
        self.focus();
        self.text.select_all();
    }

    /// Nothing is typed any more; the cursor waits after the text.
    pub fn blur(&mut self) {
        self.focused = false;
        self.held = false;
        self.text.move_cursor_to_end(false);
    }

    /// `change` made to the text, unless the box's filter refuses it. Whether the text is another.
    pub fn change(&mut self, change: impl FnOnce(&mut TextEdit)) -> bool {
        let mut text = self.text.clone();
        change(&mut text);
        let other = text.value != self.text.value;
        if other && !(self.allows)(&text.value) {
            return false;
        }
        self.text = text;
        self.moved = millis();
        other
    }

    /// `charTyped`, while it has the focus.
    pub fn typed(&mut self, c: char) -> bool {
        self.focused && self.change(|t| t.insert_text(c.encode_utf8(&mut [0; 4])))
    }

    /// `keyPressed`, while it has the focus: whether the key edits or moves.
    pub fn key(&mut self, host: &dyn ClientHost, key: &str, modifiers: u32) -> bool {
        if !self.focused {
            return false;
        }
        let (shift, ctrl) = (modifiers & 1 != 0, control(modifiers));
        let shortcut = ctrl && !shift && modifiers & 4 == 0;
        let key = match key {
            "key.keyboard.backspace" => EditKey::Backspace,
            "key.keyboard.delete" => EditKey::Delete,
            "key.keyboard.left" => EditKey::Left,
            "key.keyboard.right" => EditKey::Right,
            "key.keyboard.home" => EditKey::Home,
            "key.keyboard.end" => EditKey::End,
            "key.keyboard.a" if shortcut => EditKey::SelectAll,
            "key.keyboard.c" if shortcut => {
                host.set_clipboard_text(&self.text.selected_text());
                return true;
            }
            "key.keyboard.x" if shortcut => {
                host.set_clipboard_text(&self.text.selected_text());
                self.change(|t| t.insert_text(""));
                return true;
            }
            "key.keyboard.v" if shortcut => {
                let text = host.clipboard_text().unwrap_or_default();
                self.change(|t| t.insert_text(&text));
                return true;
            }
            _ => return false,
        };
        self.change(|t| {
            t.key(key, ctrl, shift);
        });
        true
    }

    /// Where its text is from now on, for a click before it is drawn there: x, y, width.
    pub fn put(&mut self, place: [f32; 3]) {
        self.place = place;
    }

    /// Whether `at` is in the box as last drawn, 10 high.
    pub fn holds(&self, at: [f32; 2]) -> bool {
        let [x, y, w] = self.place;
        inside([x, y, w, 10.0], at)
    }

    /// A click at `x`: the focus, and the cursor there; with shift the selection reaches there, a double click
    /// selects the word.
    pub fn click(&mut self, host: &dyn ClientHost, x: f32, shift: bool, double: bool) {
        let at = self.character(&width(host), x);
        self.focus();
        self.held = true;
        if double {
            let (from, to) = self.text.word_at(at);
            self.text.set_cursor(from, false);
            self.text.set_cursor(to, true);
        } else {
            self.text.set_cursor(at, shift);
        }
    }

    /// The mouse moved to `x` with the button held since a click in the box: the selection reaches there.
    fn drag(&mut self, host: &dyn ClientHost, x: f32) -> bool {
        if self.held {
            let at = self.character(&width(host), x);
            self.text.set_cursor(at, true);
            self.moved = millis();
        }
        self.held
    }

    /// The place in the text under `x` (`font.plainSubstrByWidth`).
    fn character(&mut self, width: &dyn Fn(&str) -> f32, x: f32) -> usize {
        let shown = self.shown(width);
        let chars: Vec<char> = self.text.value.chars().collect();
        let upto = |i: usize| width(&chars[shown.start..i].iter().collect::<String>());
        let mut places = (shown.start + 1..=shown.end).rev();
        places
            .find(|&i| upto(i) <= x - self.place[0])
            .unwrap_or(shown.start)
    }

    /// The characters shown (`scrollTo`): those shown before, unless the cursor left them.
    fn shown(&mut self, width: &dyn Fn(&str) -> f32) -> Range<usize> {
        let room = self.place[2];
        let chars: Vec<char> = self.text.value.chars().collect();
        let fits =
            |from: usize, to: usize| width(&chars[from..to].iter().collect::<String>()) <= room;
        let (len, cursor) = (chars.len(), self.text.cursor.min(chars.len()));
        if cursor <= self.first {
            self.first = 0;
        }
        while self.first < cursor && !fits(self.first, cursor) {
            self.first += 1;
        }
        while self.first > 0 && fits(self.first - 1, len) {
            self.first -= 1;
        }
        let end = (cursor..=len).rev().find(|&to| fits(self.first, to));
        self.first..end.unwrap_or(cursor)
    }

    /// `renderWidget` of a box without a border: the text from `x`, `y`, at most `room` wide, with its selection
    /// and cursor while it has the focus.
    pub fn draw(&mut self, draw: &mut dyn DrawContext, place: [f32; 3], look: Look) {
        self.draw_offering(draw, place, look, "");
    }

    /// `rest` stands grey after the text (`setSuggestion`).
    fn draw_offering(
        &mut self,
        draw: &mut dyn DrawContext,
        place: [f32; 3],
        Look(color, shadow): Look,
        rest: &str,
    ) {
        self.place = place;
        let [x, y, _] = place;
        let shown = self.shown(&|s| draw.text_width(s));
        let chars: Vec<char> = self.text.value.chars().collect();
        let part = |a: usize, b: usize| -> String {
            let (a, b) = (a.max(shown.start), b.min(shown.end));
            chars[a..b.max(a)].iter().collect()
        };
        draw.text(&part(0, usize::MAX), [x, y], color, shadow);
        if !self.focused {
            return;
        }
        let (from, to) = self.text.selected();
        let selected = part(from, to);
        if !selected.is_empty() {
            let left = x + draw.text_width(&part(0, from));
            let wide = draw.text_width(&selected);
            draw.fill([left, y - 1.0, wide, 10.0], SELECTION);
            draw.text(&selected, [left, y], SELECTED, false);
        }
        let cursor = x + draw.text_width(&part(0, self.text.cursor));
        let after =
            self.text.cursor >= chars.len() && utf16_len(&self.text.value) < self.text.max_length;
        if after && !rest.is_empty() {
            draw.text(rest, [cursor, y], 0xFF80_8080, shadow);
        }
        if (millis().saturating_sub(self.moved) / 300).is_multiple_of(2) {
            if after {
                draw.text("_", [cursor, y], color, shadow);
            } else {
                draw.fill([cursor, y - 1.0, 1.0, 10.0], 0xFFD0_D0D0);
            }
        }
    }
}

thread_local! {
    /// The last press one of Create's screens took: its button and when.
    static PRESSED: Cell<(i32, u128)> = const { Cell::new((-1, 0)) };
}

/// Whether a press of `button` is the second of a double click. The game counts only presses no mod took.
pub(crate) fn double_click(button: i32) -> bool {
    let (last, at) = PRESSED.get();
    last == button && millis().saturating_sub(at) < 250
}

/// Whether one of Create's screens took the press of `button`.
pub(crate) fn pressed(button: i32, taken: bool) {
    PRESSED.set(if taken { (button, millis()) } else { (-1, 0) });
}

/// `Hooks::screen_mouse_dragged_pre`: the box clicked last selects up to the mouse.
pub(crate) fn dragged(host: &dyn ClientHost, button: i32, mouse: [f32; 2]) -> Flow {
    let mut taken = false;
    if button == 0 {
        for s in super::SUBSYSTEMS {
            s.text_boxes(&mut |b| taken |= b.drag(host, mouse[0]));
        }
    }
    if taken { Flow::Cancel } else { Flow::Continue }
}

/// `CommandSuggestions.SuggestionsList`: the row picked, the first one shown, and whether Escape put it away, for
/// the text it is offered for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Offer {
    typed: String,
    picked: usize,
    first: usize,
    hidden: bool,
}

/// The rows shown at once.
const OFFERED: usize = 7;
const ROW: f32 = 12.0;

impl Offer {
    /// `SuggestionsList.cycle`: the pick, round the ends, and into sight.
    fn cycle(&mut self, count: usize, up: bool) {
        self.picked = (self.picked + if up { count - 1 } else { 1 }) % count;
        self.first = self
            .first
            .clamp((self.picked + 1).saturating_sub(OFFERED), self.picked);
    }
}

/// A text box that offers the `names` starting with what is typed in a list under or above it
/// (`DestinationSuggestions`).
#[derive(Clone, Debug)]
pub(crate) struct NameBox {
    pub text: TextBox,
    pub names: Vec<String>,
    offer: Offer,
    /// The list's top, or its bottom when it opens upwards (`anchorToBottom`).
    list: f32,
    up: bool,
    /// Where the mouse last was: moved, it picks the row it is on.
    mouse: [f32; 2],
}

impl NameBox {
    pub fn new(text: TextBox) -> Self {
        Self {
            text,
            names: Vec::new(),
            offer: Offer::default(),
            list: 0.0,
            up: false,
            mouse: [0.0; 2],
        }
    }

    pub fn value(&self) -> &str {
        self.text.value()
    }

    pub fn focused(&self) -> bool {
        self.text.focused()
    }

    /// `change` made to the text, and the list made for what it leaves.
    fn change(&mut self, change: impl FnOnce(&mut TextBox)) {
        let before = self.text.value().to_owned();
        change(&mut self.text);
        if self.text.value() != before {
            self.offer_again();
        }
    }

    /// `updateCommandInfo`.
    fn offer_again(&mut self) {
        let typed = self.before_cursor();
        if typed != self.offer.typed {
            self.offer = Offer {
                typed,
                ..Default::default()
            };
        }
    }

    /// The text before the cursor without what is selected (`updateCommandInfo`).
    fn before_cursor(&self) -> String {
        let text = &self.text.text;
        let before: String = text.value.chars().take(text.cursor).collect();
        let selected = text.selected_text();
        if selected.trim().is_empty() {
            before
        } else {
            before.replace(&selected, "")
        }
    }

    /// The names offered now.
    pub fn offered(&self) -> Vec<&str> {
        if !self.focused() || self.offer.hidden {
            return Vec::new();
        }
        suggested_stations(&self.names, &self.offer.typed)
    }

    /// `useSuggestion`: the name in `row` becomes the text.
    fn take(&mut self, row: usize) {
        if let Some(name) = self.offered().get(row).map(|s| (*s).to_owned()) {
            self.change(|t| t.set(&name));
            self.text.held = false;
        }
    }

    pub fn typed(&mut self, c: char) {
        self.change(|t| {
            t.typed(c);
        });
    }

    /// `keyPressed`, the list's keys before the box's. Tab never leaves the box.
    pub fn key(&mut self, host: &dyn ClientHost, key: &str, modifiers: u32) -> bool {
        let count = self.offered().len();
        match key {
            _ if !self.focused() => return false,
            "key.keyboard.up" if count > 0 => self.offer.cycle(count, true),
            "key.keyboard.down" if count > 0 => self.offer.cycle(count, false),
            "key.keyboard.escape" if count > 0 => self.offer.hidden = true,
            "key.keyboard.tab" if count > 0 => self.take(self.offer.picked),
            "key.keyboard.tab" => self.offer.hidden = false,
            _ => {
                let mut used = false;
                self.change(|t| used = t.key(host, key, modifiers));
                return used;
            }
        }
        true
    }

    /// A click at `x` in the box; one that gives it the focus selects the whole text when `all`.
    pub fn click(&mut self, host: &dyn ClientHost, x: f32, shift: bool, double: bool, all: bool) {
        let was = self.focused();
        if all && !was {
            self.text.focus_all();
        } else {
            self.text.click(host, x, shift, double);
        }
        if !was {
            self.offer_again();
        }
    }

    /// `SuggestionsList.mouseClicked`: whether the list was clicked, and its row taken.
    pub fn click_list(&mut self, host: &dyn ClientHost, mouse: [f32; 2]) -> bool {
        let Some(row) = self.row(&width(host), mouse) else {
            return false;
        };
        self.take(row);
        true
    }

    /// `SuggestionsList.mouseScrolled`: whether the list is under the mouse, which scrolls it.
    pub fn wheel(&mut self, host: &dyn ClientHost, mouse: [f32; 2], up: bool) -> bool {
        if self.row(&width(host), mouse).is_none() {
            return false;
        }
        let last = self.offered().len().saturating_sub(OFFERED);
        self.offer.first = match up {
            true => self.offer.first.saturating_sub(1),
            false => (self.offer.first + 1).min(last),
        };
        true
    }

    /// The box's text (`list`: where its list starts, `up` from there or down).
    pub fn draw(
        &mut self,
        draw: &mut dyn DrawContext,
        place: [f32; 3],
        look: Look,
        list: f32,
        up: bool,
    ) {
        (self.list, self.up) = (list, up);
        let offered = self.offered();
        let picked = offered.get(self.offer.picked);
        let rest = picked.and_then(|name| name.strip_prefix(self.value()));
        let rest = rest.unwrap_or_default().to_owned();
        self.text.draw_offering(draw, place, look, &rest);
    }

    /// The list's corner and size (`DestinationSuggestions.showSuggestions`).
    fn rows(&self, width: &dyn Fn(&str) -> f32) -> [f32; 4] {
        let names = self.offered();
        let [left, _, room] = self.text.place;
        let w = names.iter().map(|s| width(s)).fold(0.0, f32::max);
        let x = (left + room - w).min(left).max(0.0);
        let h = names.len().min(OFFERED) as f32 * ROW;
        let y = if self.up {
            self.list - 3.0 - h
        } else {
            self.list
        };
        [x - 1.0, y, w + 1.0, h]
    }

    /// The row under `mouse`.
    fn row(&self, width: &dyn Fn(&str) -> f32, mouse: [f32; 2]) -> Option<usize> {
        let r = self.rows(width);
        let row = ((mouse[1] - r[1]) / ROW) as usize;
        inside(r, mouse).then_some(self.offer.first + row)
    }

    /// `SuggestionsList.render`, dots where the list goes on.
    pub fn draw_list(&mut self, draw: &mut dyn DrawContext, mouse: [f32; 2]) {
        if mouse != self.mouse {
            self.mouse = mouse;
            if let Some(row) = self.row(&|s| draw.text_width(s), mouse) {
                self.offer.picked = row;
            }
        }
        let names = self.offered();
        if names.is_empty() {
            return;
        }
        let r = self.rows(&|s| draw.text_width(s));
        draw.fill(r, 0xEE30_3030);
        let shown = names.iter().enumerate().skip(self.offer.first);
        for (row, (i, name)) in shown.take(OFFERED).enumerate() {
            let color = if i == self.offer.picked {
                0xFFFF_FF00
            } else {
                0xFFAA_AAAA
            };
            let at = [r[0] + 1.0, r[1] + 2.0 + ROW * row as f32];
            draw.text(name, at, color, true);
        }
        let above = self.offer.first > 0;
        let below = names.len() > self.offer.first + OFFERED;
        if !above && !below {
            return;
        }
        for (y, more) in [(r[1] - 1.0, above), (r[1] + r[3], below)] {
            draw.fill([r[0], y, r[2], 1.0], 0xEE30_3030);
            for x in (0..r[2] as i32).step_by(2).filter(|_| more) {
                draw.fill([r[0] + x as f32, y, 1.0, 1.0], 0xFFFF_FFFF);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::platform::prelude::*;
    use crate::platform::text::TextContent;
    use crate::platform::{ItemKey, PlayerRef};
    use std::cell::RefCell;

    /// A client with a clipboard and letters 6 wide.
    #[derive(Default)]
    pub(crate) struct Client(pub RefCell<String>);

    crate::platform::__mod_api_impl_host_areas!(Client, except(text));
    crate::platform::__mod_api_impl_client_host_areas!(
        Client,
        except(client_input, client_text, menus)
    );
    impl crate::platform::Host for Client {}
    impl ClientHost for Client {}
    impl TextHost for Client {}
    impl ClientInputClientHost for Client {
        fn clipboard_text(&self) -> Option<String> {
            Some(self.0.borrow().clone())
        }
        fn set_clipboard_text(&self, text: &str) -> bool {
            // As the game's: nothing selected leaves the clipboard.
            if !text.is_empty() {
                self.0.replace(text.to_owned());
            }
            true
        }
    }
    impl ClientTextClientHost for Client {
        fn text_width(&self, text: &Text) -> i32 {
            let TextContent::Literal(s) = &text.content else {
                return 0;
            };
            6 * s.chars().count() as i32
        }
    }
    impl MenusClientHost for Client {
        fn local_player(&self) -> Option<PlayerRef> {
            None
        }
    }

    /// The texts and boxes drawn: where, in which colour.
    #[derive(Default)]
    pub(crate) struct Drawn {
        pub texts: Vec<(String, [f32; 2], u32)>,
        fills: Vec<([f32; 4], u32)>,
    }

    impl DrawContext for Drawn {
        fn size(&self) -> [f32; 2] {
            [427.0, 240.0]
        }
        fn fill(&mut self, rect: [f32; 4], argb: u32) {
            self.fills.push((rect, argb));
        }
        fn fill_gradient(&mut self, _: [f32; 4], _: u32, _: u32) {}
        fn item(&mut self, _: ItemKey, _: [f32; 2], _: f32) -> bool {
            true
        }
        fn sprite(&mut self, _: &str, _: [f32; 4], _: [f32; 4], _: Option<u32>) -> bool {
            true
        }
        fn text(&mut self, text: &str, at: [f32; 2], argb: u32, _: bool) {
            self.texts.push((text.to_owned(), at, argb));
        }
        fn text_width(&self, text: &str) -> f32 {
            6.0 * text.chars().count() as f32
        }
    }

    const PLACE: [f32; 3] = [10.0, 20.0, 60.0];
    const LOOK: Look = Look(0xFF12_3456, false);
    const SHIFT: u32 = 1;
    const CTRL: u32 = if cfg!(target_os = "macos") { 8 } else { 2 };

    fn drawn(b: &mut TextBox) -> Drawn {
        let mut d = Drawn::default();
        b.draw(&mut d, PLACE, LOOK);
        d
    }

    fn open(max: usize, text: &str) -> TextBox {
        let mut b = TextBox::new(max, text);
        b.focus();
        drawn(&mut b);
        b
    }

    fn key(c: &Client, b: &mut TextBox, name: &str, modifiers: u32) -> bool {
        b.key(c, &format!("key.keyboard.{name}"), modifiers)
    }

    /// A look at an older, longer text leaves it; a change is held to the box's letters.
    #[test]
    fn a_longer_text_stays_until_it_is_changed() {
        assert_eq!(left("Home Depot", "Home", 4), "Home Depot");
        assert_eq!(left("Home Depot", "Homes", 4), "Home Depot");
        assert_eq!(left("Home Depot", "Hom", 4), "Hom");
        assert_eq!(left("Home Depot", "Shop 12", 4), "Shop");
        assert_eq!(left("", "Home Depot", 4), "Home");
    }

    #[test]
    fn keys_move_the_cursor_and_edit_there() {
        let c = Client::default();
        let mut b = open(50, "iron plate");
        for _ in 0..5 {
            key(&c, &mut b, "left", 0);
        }
        b.typed('-');
        assert_eq!(b.value(), "iron -plate");
        key(&c, &mut b, "delete", 0);
        assert_eq!(b.value(), "iron -late");
        key(&c, &mut b, "home", 0);
        b.typed('x');
        key(&c, &mut b, "right", CTRL);
        b.typed('y');
        assert_eq!(b.value(), "xiron y-late");
        key(&c, &mut b, "end", 0);
        key(&c, &mut b, "backspace", CTRL);
        assert_eq!(b.value(), "xiron ");
        assert!(!key(&c, &mut b, "enter", 0));
        b.blur();
        assert!(!b.typed('z') && !key(&c, &mut b, "backspace", 0));
        assert_eq!(b.value(), "xiron ");
    }

    #[test]
    fn what_is_selected_is_copied_cut_and_typed_over() {
        let c = Client::default();
        let mut b = open(50, "iron plate");
        for _ in 0..5 {
            key(&c, &mut b, "left", SHIFT);
        }
        key(&c, &mut b, "c", CTRL);
        assert_eq!((&**c.0.borrow(), b.value()), ("plate", "iron plate"));
        key(&c, &mut b, "x", CTRL);
        assert_eq!(b.value(), "iron ");
        key(&c, &mut b, "a", CTRL);
        key(&c, &mut b, "v", CTRL);
        assert_eq!(b.value(), "plate");
        // With nothing selected the clipboard stays.
        key(&c, &mut b, "c", CTRL);
        assert_eq!(*c.0.borrow(), "plate");
        b.focus_all();
        b.typed('g');
        assert_eq!(b.value(), "g");
    }

    #[test]
    fn a_paste_is_cut_to_the_room_left_and_has_no_line_breaks() {
        let c = Client::default();
        let mut b = open(8, "ab");
        c.0.replace("1\n2\r\n3\u{a7}456789".to_owned());
        key(&c, &mut b, "left", 0);
        key(&c, &mut b, "v", CTRL);
        assert_eq!(b.value(), "a123456b");
        b.typed('c');
        assert_eq!(b.value(), "a123456b");
        // An emoji is two long, and is never cut in two.
        let mut b = open(3, "ab");
        b.typed('\u{1F686}');
        assert_eq!(b.value(), "ab");
        key(&c, &mut b, "backspace", 0);
        b.typed('\u{1F686}');
        assert_eq!(b.value(), "a\u{1F686}");
        assert_eq!(cut("ab\u{1F686}", 3), "ab");
        key(&c, &mut b, "left", 0);
        key(&c, &mut b, "delete", 0);
        assert_eq!(b.value(), "a");
        // A combining letter is one of its own, as in the game.
        let mut b = open(9, "e\u{301}");
        key(&c, &mut b, "backspace", 0);
        assert_eq!(b.value(), "e");
    }

    #[test]
    fn a_refused_change_leaves_the_text_and_the_cursor() {
        let c = Client::default();
        let mut b = TextBox::filtered(6, "12", whole_number);
        b.focus();
        key(&c, &mut b, "left", 0);
        b.typed('-');
        assert_eq!(b.value(), "12");
        b.typed('3');
        assert_eq!(b.value(), "132");
        c.0.replace("x".to_owned());
        key(&c, &mut b, "v", CTRL);
        assert_eq!(b.value(), "132");
        key(&c, &mut b, "a", CTRL);
        key(&c, &mut b, "backspace", 0);
        assert_eq!(b.value(), "");
    }

    #[test]
    fn the_mouse_sets_the_cursor_and_selects() {
        let c = Client::default();
        let mut b = open(50, "iron bolt");
        let at = |letter: usize| PLACE[0] + 6.0 * letter as f32 + 1.0;
        b.click(&c, at(4), false, false);
        b.typed('!');
        assert_eq!(b.value(), "iron! bolt");
        b.click(&c, at(0), false, false);
        assert!(b.drag(&c, at(5)));
        assert_eq!(b.text.selected_text(), "iron!");
        b.click(&c, at(2), true, false);
        assert_eq!(b.text.selected_text(), "ir");
        b.click(&c, at(8), false, true);
        assert!(b.text.selected_text().starts_with("bolt"));
        // Left of the text, and right of it.
        b.click(&c, 0.0, false, false);
        assert_eq!(b.text.cursor, 0);
        b.click(&c, 400.0, false, false);
        assert_eq!(b.text.cursor, 10);
        b.blur();
        assert!(!b.drag(&c, at(0)));
    }

    #[test]
    fn two_quick_presses_of_a_button_are_a_double_click() {
        pressed(0, true);
        assert!(double_click(0) && !double_click(1));
        std::thread::sleep(std::time::Duration::from_millis(260));
        assert!(!double_click(0));
        pressed(0, true);
        pressed(0, false);
        assert!(!double_click(0));
    }

    #[test]
    fn a_long_text_shows_the_part_with_the_cursor() {
        let c = Client::default();
        let mut b = open(50, "0123456789abcdef");
        let shows = |b: &mut TextBox| drawn(b).texts[0].0.clone();
        assert_eq!(shows(&mut b), "6789abcdef");
        key(&c, &mut b, "left", 0);
        assert_eq!(shows(&mut b), "6789abcdef");
        b.click(&c, PLACE[0], false, false);
        b.typed('-');
        assert_eq!(b.value(), "012345-6789abcdef");
        key(&c, &mut b, "home", 0);
        assert_eq!(shows(&mut b), "0123456789"[..6].to_owned() + "-678");
    }

    #[test]
    fn the_selection_is_blue_behind_white_letters() {
        let c = Client::default();
        let mut b = open(50, "iron");
        key(&c, &mut b, "left", SHIFT);
        key(&c, &mut b, "left", SHIFT);
        let d = drawn(&mut b);
        assert_eq!(d.fills[0], ([22.0, 19.0, 12.0, 10.0], SELECTION));
        assert_eq!(d.texts[0], ("iron".to_owned(), [10.0, 20.0], LOOK.0));
        assert_eq!(d.texts[1], ("on".to_owned(), [22.0, 20.0], SELECTED));
        b.blur();
        assert_eq!(
            (drawn(&mut b).fills, drawn(&mut b).texts.len()),
            (vec![], 1)
        );
    }

    fn stations(text: &str, names: &[&str]) -> NameBox {
        let mut n = NameBox::new(TextBox::new(50, text));
        n.names = names.iter().map(|s| (*s).to_owned()).collect();
        n.click(&Client::default(), PLACE[0], false, false, true);
        list(&mut n, [0.0; 2]);
        n
    }

    fn list(n: &mut NameBox, mouse: [f32; 2]) -> Drawn {
        let mut d = Drawn::default();
        n.draw(&mut d, PLACE, LOOK, 40.0, false);
        n.draw_list(&mut d, mouse);
        d
    }

    #[test]
    fn names_are_offered_and_taken_with_the_keys() {
        let c = Client::default();
        let mut n = stations("", &["Mine", "Mill", "Port"]);
        let press = |n: &mut NameBox, k: &str| n.key(&c, &format!("key.keyboard.{k}"), 0);
        assert_eq!(n.offered(), ["Mine", "Mill", "Port"]);
        press(&mut n, "up");
        press(&mut n, "tab");
        assert_eq!(n.value(), "Port");
        n.text.focus_all();
        n.typed('m');
        assert_eq!(n.offered(), ["Mine", "Mill"]);
        press(&mut n, "down");
        press(&mut n, "down");
        press(&mut n, "down");
        // The first Escape puts the list away, the second is the screen's.
        assert!(press(&mut n, "escape"));
        assert!(n.offered().is_empty() && !press(&mut n, "escape"));
        press(&mut n, "tab");
        press(&mut n, "tab");
        assert_eq!(n.value(), "Mill");
        n.text.blur();
        assert!(n.offered().is_empty() && !press(&mut n, "tab"));
    }

    #[test]
    fn the_first_click_selects_the_whole_name_and_the_second_sets_the_cursor() {
        let mut n = stations("Mine", &[]);
        assert_eq!(n.text.text.selected_text(), "Mine");
        // What is selected is about to go, so every name is offered.
        n.names = vec!["Port".to_owned()];
        assert_eq!(n.offered(), ["Port"]);
        n.click(&Client::default(), PLACE[0] + 7.0, false, false, true);
        assert_eq!((n.text.text.cursor, &*n.text.text.selected_text()), (1, ""));
    }

    #[test]
    fn the_mouse_picks_scrolls_and_takes_a_name() {
        let c = Client::default();
        let names: Vec<String> = (0..9).map(|i| format!("Mine {i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut n = stations("", &names);
        let row = |i: usize| [20.0, 41.0 + 12.0 * i as f32];
        let d = list(&mut n, row(2));
        assert_eq!(
            d.texts.iter().filter(|t| t.0.starts_with("Mine")).count(),
            7 + 1
        );
        assert!(
            d.texts
                .contains(&("Mine 2".to_owned(), [10.0, 66.0], 0xFFFF_FF00))
        );
        for _ in 0..5 {
            assert!(n.wheel(&c, row(0), false));
        }
        // Beside the list nothing is taken or scrolled.
        for beside in [[20.0, 39.0], [20.0, 125.0], [8.0, 41.0], [90.0, 41.0]] {
            assert!(!n.click_list(&c, beside) && !n.wheel(&c, beside, true));
        }
        assert_eq!(n.value(), "");
        assert!(n.click_list(&c, row(1)));
        assert_eq!(n.value(), "Mine 3");
        // The list is gone with the name, and can't be clicked again.
        assert!(!n.click_list(&c, row(0)));
    }

    #[test]
    fn a_pick_past_the_last_row_scrolls_the_list() {
        let c = Client::default();
        let mut n = stations("", &["a", "b", "c", "d", "e", "f", "g", "h", "i"]);
        let press = |n: &mut NameBox, k: &str| n.key(&c, &format!("key.keyboard.{k}"), 0);
        for _ in 0..7 {
            press(&mut n, "down");
        }
        assert_eq!((n.offer.picked, n.offer.first), (7, 1));
        press(&mut n, "down");
        press(&mut n, "down");
        assert_eq!((n.offer.picked, n.offer.first), (0, 0));
        press(&mut n, "up");
        assert_eq!((n.offer.picked, n.offer.first), (8, 2));
    }
}
