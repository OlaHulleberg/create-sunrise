//! The screen hooks' word that a screen closes, with the menu it showed.
//!
//! `ScreenClosingEvent` comes once the menu is gone, so its screen names none. The menu the
//! screen was last drawn with is its own.

use super::SUBSYSTEMS;
use crate::platform::{ClientHost, ScreenView};
use std::cell::RefCell;

thread_local! {
    static DRAWN: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// A frame of the open screen, showing `menu`.
pub(crate) fn drawn(menu: Option<&str>) {
    DRAWN.with_borrow_mut(|d| {
        if d.as_deref() != menu {
            *d = menu.map(str::to_owned);
        }
    });
}

/// `Screen.removed`, told to each subsystem.
pub(crate) fn closing(host: &dyn ClientHost, screen: &ScreenView<'_>) {
    let drawn = DRAWN.with_borrow_mut(Option::take);
    let mut screen = *screen;
    screen.menu = drawn.as_deref().or(screen.menu);
    for s in SUBSYSTEMS {
        s.screen_closing(host, &screen);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::platform::__private::built;
    use crate::platform::testing::FakeHost;

    /// A menu opening with the server's payload `extra`.
    pub(crate) fn opening<'a>(
        menu: &'a str,
        extra: &'a [u8],
    ) -> crate::platform::MenuScreenOpen<'a> {
        crate::platform::MenuScreenOpen {
            window: 1,
            menu,
            block: None,
            pos: None,
            title: None,
            backing_slots: 0,
            player_slots: 36,
            data_slots: 0,
            extra,
        }
    }

    /// The screen of `menu` closes as the game tells it: drawn with its menu, gone without.
    pub(crate) fn close(menu: &str) {
        drawn(Some(menu));
        let gone = built::ScreenView {
            id: "inventory",
            mod_screen: None,
            menu: None,
            title: None,
            rect: [0.0; 4],
            slots: 46,
            mouse: [0.0; 2],
            partial_tick: 0.0,
            regions: &[],
        };
        closing(&FakeHost::new(), &gone.into());
    }

    #[test]
    fn a_closed_menu_is_not_remembered_for_the_next_screen() {
        close("create:package_port");
        assert_eq!(DRAWN.with_borrow(Clone::clone), None);
        drawn(Some("create:package_port"));
        drawn(None);
        assert_eq!(DRAWN.with_borrow(Clone::clone), None);
    }
}
