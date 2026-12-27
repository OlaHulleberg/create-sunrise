//! `OpenCreateMenuButton`: the way to Create's menu from the title's and the pause menu.

use super::{config, open_menu};
use crate::glue::items::{self, Item};
use crate::platform::client::widgets::{ScreenWidget, WidgetNarration};
use crate::platform::{ClientHost, DrawContext, ScreenInitPostEvent, Text};
use create_engine::settings_screen::{PAUSE_ROWS, TITLE_ROWS, menu_button};

/// `OpenConfigButtonHandler.onGuiInit`.
pub(super) fn add(host: &dyn ClientHost, event: &mut ScreenInitPostEvent<'_>) {
    let choices = config::client();
    let (rows, row, offset): (&[[&str; 2]], _, _) = match event.screen.id {
        "title" => (
            &TITLE_ROWS,
            choices.main_menu_config_button_row,
            choices.main_menu_config_button_offset_x,
        ),
        "paused" => (
            &PAUSE_ROWS,
            choices.ingame_menu_config_button_row,
            choices.ingame_menu_config_button_offset_x,
        ),
        _ => return,
    };
    let Some(row) = usize::try_from(row - 1).ok().and_then(|r| rows.get(r)) else {
        return;
    };
    let shown: Vec<_> = event
        .widgets
        .children()
        .iter()
        .filter(|c| c.visible)
        .collect();
    let named = |key: &str| {
        let text = host.translate(key)?;
        shown.iter().find(|c| {
            let message = c.message.as_ref().map(|m| host.text_string(m));
            message.as_ref() == Some(&text)
        })
    };
    // The game's own rows have other buttons than Create's Minecraft had: where the one on that side is missing, the
    // row is still the other one's.
    let side = usize::from(offset >= 0);
    let Some(beside) = named(row[side]).or_else(|| named(row[1 - side])) else {
        return;
    };
    let others: Vec<_> = shown.iter().map(|c| c.rect).collect();
    let width = event.screen.rect[2];
    if let Some(rect) = menu_button(beside.rect, offset, &others, width) {
        event.widgets.add_widget(Box::new(Goggles(rect)));
    }
}

/// A button with Create's goggles on it.
struct Goggles([f32; 4]);

impl ScreenWidget for Goggles {
    fn bounds(&self) -> [f32; 4] {
        self.0
    }

    fn render(
        &mut self,
        _host: &dyn ClientHost,
        draw: &mut dyn DrawContext,
        _mouse: [f32; 2],
        hovered: bool,
        focused: bool,
        _partial_tick: f32,
    ) {
        super::draw::button(draw, self.0, hovered || focused);
        if let Some(goggles) = items::key(Item::Goggles) {
            draw.item(goggles, [self.0[0] + 2.0, self.0[1] + 2.0], 16.0);
        }
    }

    fn mouse_clicked(
        &mut self,
        host: &mut dyn ClientHost,
        _mouse: [f32; 2],
        button: i32,
        _modifiers: u32,
        _double_click: bool,
    ) -> bool {
        if button == 0 {
            self.press(host);
        }
        button == 0
    }

    fn key_pressed(
        &mut self,
        host: &mut dyn ClientHost,
        key: &str,
        _repeat: bool,
        _modifiers: u32,
    ) -> bool {
        let press = matches!(
            key,
            "key.keyboard.enter" | "key.keyboard.keypad.enter" | "key.keyboard.space"
        );
        if press {
            self.press(host);
        }
        press
    }

    fn narration(&self, _mouse: [f32; 2]) -> Option<WidgetNarration> {
        Some(WidgetNarration::Button {
            message: Text::literal("Create"),
            active: true,
        })
    }
}

impl Goggles {
    fn press(&self, host: &mut dyn ClientHost) {
        crate::glue::trains::gui::click_sound(&*host);
        open_menu(host);
    }
}
