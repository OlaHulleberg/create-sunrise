//! The box for an address (`AddressEditBox`) of the stock keeper, the redstone requester, the factory gauge and the
//! package filter: 25 letters, with the addresses on held and nearby clipboards to take, and beside it a clipboard
//! that says so while there is none.

use super::keeper::{addresses, style};
use crate::glue::text_box::{Look, NameBox, TextBox};
use crate::glue::trains::gui::{inside, tr};
use crate::platform::{ClientHost, DrawContext, Text};

/// `AddressEditBox`'s `setMaxLength`.
pub(super) const ADDRESS_MAX: usize = 25;

pub(super) struct AddressBox {
    box_: NameBox,
    /// The address of the frogport there, offered first (`localAddress`).
    local: Option<String>,
    look: Look,
    /// The list opens above the box.
    up: bool,
    /// Where it was last drawn.
    rect: [f32; 4],
}

impl AddressBox {
    pub fn new(address: &str, color: u32, shadow: bool) -> Self {
        Self {
            box_: NameBox::new(TextBox::new(ADDRESS_MAX, address)),
            local: None,
            look: Look(color, shadow),
            up: false,
            rect: [0.0; 4],
        }
    }

    pub fn opening_up(self) -> Self {
        Self { up: true, ..self }
    }

    pub fn offering(self, local: Option<String>) -> Self {
        Self { local, ..self }
    }

    pub fn value(&self) -> &str {
        self.box_.value()
    }

    pub fn is_blank(&self) -> bool {
        self.box_.text.is_blank()
    }

    pub fn focused(&self) -> bool {
        self.box_.focused()
    }

    pub fn text(&mut self) -> &mut TextBox {
        &mut self.box_.text
    }

    /// The address at `rect`.
    pub fn draw(&mut self, host: &dyn ClientHost, draw: &mut dyn DrawContext, rect: [f32; 4]) {
        self.rect = rect;
        let mut names: Vec<String> = self.local.clone().into_iter().collect();
        names.extend(
            addresses(host)
                .into_iter()
                .filter(|a| Some(a) != self.local.as_ref()),
        );
        self.box_.names = names;
        let [x, y, w, h] = rect;
        let list = if self.up { y } else { y + h };
        self.box_.draw(draw, [x, y, w], self.look, list, self.up);
    }

    /// The addresses offered, over the rest of the screen, or the clipboard; its tip when the mouse is on it.
    pub fn draw_list(
        &mut self,
        host: &dyn ClientHost,
        draw: &mut dyn DrawContext,
        mouse: [f32; 2],
    ) -> Option<Vec<Text>> {
        self.box_.draw_list(draw, mouse);
        if !self.box_.names.is_empty() {
            return None;
        }
        let at = [self.rect[0] + self.rect[2] + 4.0, self.rect[1] - 4.0];
        let item = crate::platform::Identifier::parse("create:clipboard").ok();
        if let Some(item) = item.and_then(|i| host.item_key(&i)) {
            draw.item(item, at, 16.0);
        }
        inside([at[0], at[1], 16.0, 16.0], mouse).then(|| clipboard_tip(host))
    }

    /// `mouseClicked`: whether the box or its list took the click. Elsewhere it loses the focus.
    pub fn click(
        &mut self,
        host: &dyn ClientHost,
        mouse: [f32; 2],
        button: i32,
        modifiers: u32,
        double: bool,
    ) -> bool {
        if inside(self.rect, mouse) {
            if button == 1 {
                self.text().set("");
            }
            if button <= 1 {
                self.box_
                    .click(host, mouse[0], modifiers & 1 != 0, double, true);
            }
            return true;
        }
        let taken = self.box_.click_list(host, mouse);
        if !taken {
            self.text().blur();
        }
        taken
    }

    /// `keyPressed`: Enter leaves the box.
    pub fn key(&mut self, host: &dyn ClientHost, key: &str, modifiers: u32) -> bool {
        if matches!(key, "key.keyboard.enter" | "key.keyboard.keypad.enter") && self.focused() {
            self.text().blur();
            return true;
        }
        self.box_.key(host, key, modifiers)
    }

    pub fn typed(&mut self, c: char) {
        self.box_.typed(c);
    }

    pub fn wheel(&mut self, host: &dyn ClientHost, mouse: [f32; 2], up: bool) -> bool {
        self.box_.wheel(host, mouse, up)
    }

    #[cfg(test)]
    pub fn offered(&self) -> Vec<&str> {
        self.box_.offered()
    }
}

/// `AddressEditBox.renderWidget`: what the clipboard beside an address box says.
fn clipboard_tip(host: &dyn ClientHost) -> Vec<Text> {
    let line = |key: &str, color: &str| {
        let key = format!("create.gui.address_box.{key}");
        Text::literal(tr(host, &key, &[])).with_style(style(color, false))
    };
    vec![
        line("clipboard_tip", "#5391E1"),
        line("clipboard_tip_1", "gray"),
        line("clipboard_tip_2", "gray"),
        line("clipboard_tip_3", "gray"),
        line("clipboard_tip_4", "dark_gray"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::text_box::tests::{Client, Drawn};

    const RECT: [f32; 4] = [50.0, 100.0, 90.0, 10.0];

    /// `AddressEditBox`: the first click selects the address, the right button empties it, Enter leaves it.
    #[test]
    fn an_address_is_taken_from_the_list_or_typed() {
        let c = Client::default();
        let mut a = AddressBox::new("Home", 0, false).offering(Some("Frog".to_owned()));
        let shown = |a: &mut AddressBox| {
            let mut d = Drawn::default();
            a.draw(&c, &mut d, RECT);
            a.draw_list(&c, &mut d, [0.0; 2]);
            d.texts.into_iter().map(|t| t.0).collect::<Vec<_>>()
        };
        shown(&mut a);
        let click = |a: &mut AddressBox, at: [f32; 2], button| a.click(&c, at, button, 0, false);
        // The list shows with the focus only.
        assert!(!click(&mut a, [60.0, 111.0], 0));
        assert!(click(&mut a, [60.0, 101.0], 0));
        // Selected, the address doesn't hold back the one of the frogport there.
        assert!(shown(&mut a).contains(&"Frog".to_owned()));
        a.typed('F');
        assert_eq!((a.value(), a.offered()), ("F", vec!["Frog"]));
        assert!(click(&mut a, [60.0, 111.0], 0));
        assert_eq!((a.value(), a.focused()), ("Frog", true));
        assert!(a.key(&c, "key.keyboard.enter", 0));
        assert!(!a.focused() && !a.key(&c, "key.keyboard.enter", 0));
        assert!(click(&mut a, [60.0, 101.0], 1));
        assert!(a.is_blank() && a.focused());
        for l in "abcdefghijklmnopqrstuvwxyz".chars() {
            a.typed(l);
        }
        assert_eq!(a.value(), "abcdefghijklmnopqrstuvwxy");
        assert!(!click(&mut a, [10.0, 10.0], 0));
        assert!(!a.focused());
    }

    /// `AddressEditBox`'s list over the keeper's box.
    #[test]
    fn a_list_opening_up_ends_over_its_box() {
        let c = Client::default();
        let mut a = AddressBox::new("", 0, false).offering(Some("Frog".to_owned()));
        a = a.opening_up();
        a.draw(&c, &mut Drawn::default(), RECT);
        a.text().focus();
        let click = |a: &mut AddressBox, y| a.click(&c, [55.0, y], 0, 0, false);
        assert!(click(&mut a, 90.0));
        assert_eq!(a.value(), "Frog");
    }
}
