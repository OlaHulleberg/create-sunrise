//! Create's menu, its settings' screens (Catnip's `config.ui`) and the screen that moves the goggles' overlay
//! (`GoggleConfigScreen`), all the mod's own screen. What is on them and what a press does is
//! `create_engine::settings_screen`'s; `draw` draws them, `menu_button` is the way in from the game's menus.
//!
//! The screen hooks get a read-only client, so what a press leaves to do waits for `input_handled`, in the same input.

mod draw;
mod menu_button;
mod overlay;

use super::config;
use super::subsystem::Subsystem;
use crate::platform::client::widgets::{EditKey, TextEdit};
use crate::platform::{
    ClientHost, ClientPauseChangePreEvent, Flow, ModelRef, Registrar, RegistrationContext,
    ScreenCharTypedPreEvent, ScreenInitPostEvent, ScreenKeyPressedPreEvent,
    ScreenMouseButtonPressedPreEvent, ScreenMouseButtonReleasedPreEvent,
    ScreenMouseScrolledPreEvent, ScreenRenderPostEvent, ScreenView, Text,
};
use create_engine::config::{Client, Server, Settings as _};
use create_engine::settings_screen::{Access, Act, Does, Layout, Page, Part, Screen};
use std::cell::RefCell;
use std::sync::Arc;
use std::time::Instant;

pub(in crate::glue) use draw::{streak, streak_shape};
pub(in crate::glue) use overlay::{CHANNEL as OVERLAY, Order};

const MOD: &str = "create";
/// `HintableTextFieldWidget`'s length.
const MOST_TYPED: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Settings,
    Overlay,
}

/// What waits for a client that may be changed.
enum Later {
    Does(Does),
    /// Closes the mod's own screen.
    Close,
}

struct State {
    shown: Option<Shown>,
    screen: Screen,
    /// The values the screen has.
    from: Option<(Arc<Client>, Arc<Server>)>,
    size: [f32; 2],
    partial: f32,
    /// The text field with the focus.
    edit: TextEdit,
    /// The list's bar is held, this far below its top.
    held: Option<f32>,
    later: Vec<Later>,
    /// A file that can't be written.
    notice: Option<Text>,
    /// A link's question lies over the screen, which is still there under it.
    asked_link: bool,
    opened: Instant,
    spin: draw::Spin,
    mover: overlay::Mover,
    /// The ticks until the overlay's screen opens, 0 for none asked for.
    overlay_in: u8,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        shown: None,
        screen: Screen::default(),
        from: None,
        size: [0.0; 2],
        partial: 0.0,
        edit: TextEdit::new(MOST_TYPED),
        held: None,
        later: Vec::new(),
        notice: None,
        asked_link: false,
        opened: Instant::now(),
        spin: draw::Spin::default(),
        mover: overlay::Mover::default(),
        overlay_in: 0,
    });
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

pub struct SettingsScreen;

impl Subsystem for SettingsScreen {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        // `BaseConfigScreen` over the list of mods.
        let screen = |host: &dyn ClientHost| {
            show(host, Page::Parts);
            true
        };
        if let Err(e) = r.register_config_screen(Arc::new(screen)) {
            log::error!("[create] {e}");
        }
    }

    fn standalone_models(&self, models: &mut Vec<String>) {
        draw::standalone_models(models);
    }

    fn models_baked(&self, host: &mut dyn ClientHost) {
        draw::models_baked(host);
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        channel == OVERLAY && {
            overlay::received(host, data);
            true
        }
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        carry_out(host);
        let open = host.mod_screen() == Some(MOD);
        let shown = with(|s| {
            if open {
                s.asked_link = false;
            } else if !s.asked_link {
                s.close();
            }
            s.spin.tick();
            s.shown
        });
        if shown == Some(Shown::Settings) {
            refresh(&*host);
        }
        overlay::tick(host);
    }

    fn input_handled(&self, host: &mut dyn ClientHost) {
        carry_out(host);
    }

    fn client_logging_out(&self) {
        with(|s| {
            s.screen.left_world();
            s.close();
            s.overlay_in = 0;
        });
    }

    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        let Some(shown) = ours(host, event.screen) else {
            return;
        };
        let mouse = event.screen.mouse;
        with(|s| {
            s.size = event.draw.size();
            s.partial = event.screen.partial_tick;
            match shown {
                Shown::Settings => {
                    s.hold(host, mouse);
                    draw::settings(host, event.draw, s, mouse);
                }
                Shown::Overlay => overlay::draw(host, event.draw, &mut s.mover, mouse),
            }
        });
    }

    fn screen_mouse_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        let Some(shown) = ours(host, event.screen) else {
            return Flow::Continue;
        };
        let mouse = event.screen.mouse;
        with(|s| match shown {
            Shown::Settings => s.click(host, mouse, event.button, event.modifiers & 2 != 0),
            Shown::Overlay => {
                s.mover.follow(s.size, mouse);
                s.mover.held = true;
            }
        });
        Flow::Cancel
    }

    fn screen_mouse_released(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonReleasedPreEvent<'_>,
    ) -> Flow {
        if ours(host, event.screen).is_none() {
            return Flow::Continue;
        }
        let mouse = event.screen.mouse;
        with(|s| {
            // A quick drag can be over between two frames.
            s.hold(host, mouse);
            s.held = None;
            if std::mem::take(&mut s.mover.held) {
                s.mover.follow(s.size, mouse);
            }
        });
        Flow::Cancel
    }

    fn screen_mouse_scrolled(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        if ours(host, event.screen) != Some(Shown::Settings) {
            return Flow::Continue;
        }
        with(|s| {
            s.spin.bump(-event.scroll[1] as f32 * 5.0);
            let layout = s.layout(host);
            if s.screen.ask.is_none() {
                s.screen.scroll_by(&layout, event.scroll[1] as f32);
            }
        });
        Flow::Cancel
    }

    /// Every key is the screen's: another mod's, and the inventory's in a text field, would close it.
    fn screen_key_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        let Some(shown) = ours(host, event.screen) else {
            return Flow::Continue;
        };
        with(|s| match shown {
            Shown::Settings => s.key(host, event.key, event.modifiers),
            Shown::Overlay if event.key == "key.keyboard.escape" => s.later.push(Later::Close),
            Shown::Overlay => {}
        });
        Flow::Cancel
    }

    fn screen_char_typed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenCharTypedPreEvent<'_>,
    ) -> Flow {
        if ours(host, event.screen) != Some(Shown::Settings) {
            return Flow::Continue;
        }
        // Control and a letter is a key of its own.
        if event.modifiers & 2 == 0 {
            let c = event.c;
            with(|s| s.typed(|t| t.insert_text(c.encode_utf8(&mut [0; 4]))));
        }
        Flow::Cancel
    }
}

/// `ScreenEvent.Init.Post`: the button in the game's menus.
pub(crate) fn screen_init(host: &dyn ClientHost, event: &mut ScreenInitPostEvent<'_>) {
    menu_button::add(host, event);
}

/// `Screen.isPauseScreen`: a game paused as one of ours opens over its menu stays paused.
pub(crate) fn pause_change(host: &dyn ClientHost, event: &ClientPauseChangePreEvent) -> Flow {
    match host.mod_screen() == Some(MOD) && with(|s| s.shown).is_some() && !event.paused {
        true => Flow::Cancel,
        false => Flow::Continue,
    }
}

/// What of ours `screen` shows.
fn ours(host: &dyn ClientHost, screen: &ScreenView<'_>) -> Option<Shown> {
    let own = screen.mod_screen == Some(MOD) && host.mod_screen() == Some(MOD);
    own.then(|| with(|s| s.shown)).flatten()
}

/// The server said what its rules are, maybe an answer to changes asked for.
pub(in crate::glue) fn server_answered(host: &dyn ClientHost) {
    answered(host, Part::Server);
}

fn answered(host: &dyn ClientHost, part: Part) {
    if with(|s| s.shown) == Some(Shown::Settings) {
        refresh(host);
    }
    with(|s| {
        s.screen.answered(part);
        s.show_typed();
    });
}

/// `page` is what the mod's screen shows once it is open.
fn show(host: &dyn ClientHost, page: Page) {
    with(|s| {
        s.close();
        s.shown = Some(Shown::Settings);
        s.screen.open(page);
        s.notice = None;
        s.opened = Instant::now();
    });
    refresh(host);
}

/// `OpenCreateMenuButton.click`.
fn open_menu(host: &mut dyn ClientHost) {
    show(&*host, Page::Menu);
    if !host.mod_screen_open_child(MOD) {
        with(State::close);
    }
}

/// The values in force now, and who the player is to the server.
fn refresh(host: &dyn ClientHost) {
    let (client, server) = (config::client(), config::told());
    let own = host
        .client_session()
        .client_server()
        .is_some_and(|s| s.integrated_local);
    let player = host.local_player();
    let level = player.and_then(|p| p.permission_level(host)).unwrap_or(0);
    with(|s| {
        s.screen.access = Access {
            in_world: player.is_some(),
            may_change: own || level >= 2,
            guest: !own,
        };
        let same = s
            .from
            .as_ref()
            .is_some_and(|(c, r)| Arc::ptr_eq(c, &client) && Arc::ptr_eq(r, &server));
        if !same {
            s.screen.set_values(Part::Client, client.entries());
            s.screen.set_values(Part::Server, server.entries());
            s.from = Some((client, server));
            s.show_typed();
        }
    });
}

fn carry_out(host: &mut dyn ClientHost) {
    for later in with(|s| std::mem::take(&mut s.later)) {
        match later {
            Later::Close => close(host, false),
            Later::Does(Does::Nothing) => {}
            Later::Does(Does::Close { out }) => close(host, out),
            Later::Does(Does::Link(link)) => {
                with(|s| s.asked_link = true);
                if let Err(e) = host.confirm_link(link, true) {
                    log::warn!("[create] {link}: {e:?}");
                    with(|s| s.asked_link = false);
                }
            }
            Later::Does(Does::Save {
                part,
                changes,
                close: leave,
            }) => {
                let saved = match part {
                    Part::Server => {
                        config::ask(host, &changes);
                        Ok(())
                    }
                    Part::Client => config::save_client(&changes),
                };
                match part {
                    Part::Server => refresh(&*host),
                    Part::Client => answered(&*host, part),
                }
                match saved {
                    Ok(()) if leave => close(host, true),
                    Ok(()) => {}
                    Err(why) => with(|s| s.notice = Some(*why)),
                }
            }
        }
    }
}

/// Closes the screen; `out` closes the game's menu under it too, as Create's Escape goes back to the game.
fn close(host: &mut dyn ClientHost, out: bool) {
    let from_menu = with(|s| {
        s.close();
        s.screen.first() == &Page::Menu
    });
    host.mod_screen_close(MOD);
    if out && from_menu && host.local_player().is_some() {
        host.close_screen();
    }
}

impl State {
    fn close(&mut self) {
        if self.shown == Some(Shown::Overlay) {
            self.mover.save();
        }
        self.shown = None;
        self.held = None;
        self.asked_link = false;
        self.later.clear();
    }

    fn layout(&self, host: &dyn ClientHost) -> Layout {
        let width = |s: &str| host.text_width(&Text::literal(s)) as f32;
        self.screen.layout(self.size, &width)
    }

    fn press(&mut self, act: Act, right: bool) {
        let force = match act {
            Act::Toggle(_) => 15.0,
            Act::Cycle(_, by) => f32::from(by) * 15.0,
            _ => 0.0,
        };
        self.spin.bump(force);
        self.notice = None;
        let does = self.screen.press(act, right);
        self.show_typed();
        self.edit.move_cursor_to_end(false);
        self.later.push(Later::Does(does));
    }

    fn click(&mut self, host: &dyn ClientHost, mouse: [f32; 2], button: i32, ctrl: bool) {
        let layout = self.layout(host);
        if self.screen.ask.is_none()
            && button == 0
            && let Some(bar) = draw::bar(&layout, self.screen.scroll)
            && (0..2)
                .all(|i| bar.track[i] <= mouse[i] && mouse[i] < bar.track[i] + bar.track[i + 2])
        {
            let on = mouse[1] - bar.top;
            let inside = (0.0..bar.height).contains(&on);
            self.held = Some(if inside { on } else { bar.height / 2.0 });
            return;
        }
        if let Some(act) = self.screen.hit(&layout, mouse) {
            let field = matches!(act, Act::Search | Act::Number(_));
            if button == 0 || (button == 1 && field) {
                if !field {
                    super::trains::gui::click_sound(host);
                }
                let rect = layout.rect(&act);
                self.press(act, button == 1);
                if let (true, Some(rect)) = (field, rect) {
                    let at = draw::character(host, &self.edit, rect, mouse[0]);
                    self.edit.set_cursor(at, false);
                }
            }
            return;
        }
        self.screen.focus = None;
        // `ValueEntry.mouseClicked`: control and a click copy a setting's full name.
        if ctrl
            && button == 0
            && self.screen.ask.is_none()
            && let Some(i) = draw::labelled(&layout, mouse)
        {
            host.set_clipboard_text(&draw::full_name(&self.screen, i));
        }
    }

    /// The list goes with its bar while that is held.
    fn hold(&mut self, host: &dyn ClientHost, mouse: [f32; 2]) {
        let Some(on) = self.held else { return };
        let layout = self.layout(host);
        if let Some(bar) = draw::bar(&layout, self.screen.scroll) {
            let room = bar.track[3] - bar.height;
            let at = (mouse[1] - on - bar.track[1]) / room.max(1.0);
            self.screen.scroll = (at * layout.most).clamp(0.0, layout.most);
        }
    }

    fn key(&mut self, host: &dyn ClientHost, key: &str, modifiers: u32) {
        let [shift, ctrl] = [1, 2].map(|bit| modifiers & bit != 0);
        let field = matches!(self.screen.focus, Some(Act::Search | Act::Number(_)));
        match key {
            "key.keyboard.escape" => {
                let does = self.screen.escape();
                self.later.push(Later::Does(does));
            }
            "key.keyboard.tab" | "key.keyboard.up" | "key.keyboard.down" => {
                let back = key == "key.keyboard.up" || (key == "key.keyboard.tab" && shift);
                let layout = self.layout(host);
                self.screen.step(&layout, back);
                self.show_typed();
                self.edit.move_cursor_to_end(false);
            }
            "key.keyboard.f" if ctrl => {
                if self.screen.part().is_some() && self.screen.ask.is_none() {
                    self.press(Act::Search, false);
                }
            }
            _ if field => self.edit_key(host, key, ctrl, shift),
            "key.keyboard.enter" | "key.keyboard.keypad.enter" | "key.keyboard.space" => {
                let Some(act) = self.screen.focus.clone() else {
                    return;
                };
                let layout = self.layout(host);
                if layout.widgets.iter().any(|w| w.act == act && w.on) {
                    super::trains::gui::click_sound(host);
                    self.press(act.clone(), false);
                    let layout = self.layout(host);
                    if layout.widgets.iter().any(|w| w.act == act && w.on) {
                        self.screen.focus = Some(act);
                    }
                }
            }
            "key.keyboard.backspace" if self.screen.ask.is_none() => {
                let does = self.screen.back();
                self.later.push(Later::Does(does));
            }
            _ => {}
        }
    }

    fn edit_key(&mut self, host: &dyn ClientHost, key: &str, ctrl: bool, shift: bool) {
        let key = match key {
            "key.keyboard.backspace" => EditKey::Backspace,
            "key.keyboard.delete" => EditKey::Delete,
            "key.keyboard.left" => EditKey::Left,
            "key.keyboard.right" => EditKey::Right,
            "key.keyboard.home" => EditKey::Home,
            "key.keyboard.end" => EditKey::End,
            "key.keyboard.a" if ctrl && !shift => EditKey::SelectAll,
            "key.keyboard.c" | "key.keyboard.x" if ctrl && !shift => {
                host.set_clipboard_text(&self.edit.selected_text());
                if key == "key.keyboard.x" {
                    self.typed(|t| t.insert_text(""));
                }
                return;
            }
            "key.keyboard.v" if ctrl && !shift => {
                let text = host.clipboard_text().unwrap_or_default();
                self.typed(|t| t.insert_text(&text));
                return;
            }
            _ => return,
        };
        self.typed(|t| {
            t.key(key, ctrl, shift);
        });
    }

    /// The field with the focus is edited.
    fn typed(&mut self, edit: impl FnOnce(&mut TextEdit)) {
        let before = self.edit.value.clone();
        match self.screen.focus {
            Some(Act::Search | Act::Number(_)) => edit(&mut self.edit),
            _ => return,
        }
        let text = self.edit.value.clone();
        match self.screen.focus {
            _ if text == before => {}
            Some(Act::Number(i)) => self.screen.type_number(i, text),
            _ => self.screen.type_search(text),
        }
    }

    /// The field with the focus holds what its setting shows.
    fn show_typed(&mut self) {
        let text = match self.screen.focus {
            Some(Act::Search) => self.screen.search.clone(),
            Some(Act::Number(i)) => self.screen.number(i),
            _ => return,
        };
        if self.edit.value != text {
            self.edit.set_value(&text);
        }
    }
}

/// Each model the menu draws, once it is baked.
type Models = [Option<ModelRef>; 2];
