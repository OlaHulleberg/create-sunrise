//! Ponder's screen (`PonderUI`) and the way in, a key held over an item (`PonderTooltipHandler`). What plays, and
//! when, is `create_engine::ponder`'s; `machines` has a scene's blocks, `draw` draws it and `ui` all around it.
//!
//! The screen hooks get a read-only client, so what a press leaves to do waits for `input_handled`, in the same input.

mod draw;
mod machines;
mod ui;

use super::lang::translated;
use super::names::Named as _;
use super::subsystem::Subsystem;
use super::{config, contraptions, keys, schematics::body};
use crate::platform::text::TextStyle;
use crate::platform::{
    BlockState, ClientHost, Flow, Identifier, ItemStack, ItemTooltipEvent, KeyRegistration,
    Registrar, RegistrationContext, ScreenCharTypedPreEvent, ScreenKeyPressedPreEvent,
    ScreenMouseButtonPressedPreEvent, ScreenMouseScrolledPreEvent, ScreenRenderPostEvent,
    ScreenView, Text,
};
use create_engine::ponder::hold::{Hold, strokes};
use create_engine::ponder::program::Book;
use create_engine::ponder::screen::{Button, Screen, is_over_bar};
use create_engine::ponder::stage::Stage;
use create_engine::ponder::view::{Pick, View, pick};
use create_engine::ponder::{Chase, Lerp};
pub(crate) use draw::stands_for_scene;
use machines::Machines;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::LazyLock;

const MOD: &str = "create";
const KEY: &str = "ponder";
/// `ScreenOpener` goes back no further.
const MOST_PAGES: usize = 15;
const CONFIG_FILE: &str = "ponder-client.toml";
const SLOW: &str = "comfyReading";

/// Made by `create-data ponder`.
static BOOK: LazyLock<Book> = LazyLock::new(|| {
    let book = include_str!("scenes.txt").parse();
    book.expect("the scenes are made by create-data")
});
/// Ponder's own texts, which are in its jar inside of Create's, by language.
const TEXTS: &str = include_str!("lang.txt");

/// What waits for a client that may be changed.
enum Later {
    Open(String),
    Back,
    /// Out to the game.
    Out,
}

/// The screen about one item.
struct Page {
    item: String,
    stack: ItemStack,
    screen: Screen,
    /// For each scene: its machines, its still blocks and its title.
    machines: Vec<Machines>,
    stills: Vec<draw::Still>,
    titles: Vec<String>,
    /// A block with a block entity and a model of nothing.
    empty: BlockState,
    size: [f32; 2],
    mouse: [f32; 2],
    partial: f32,
    /// What the mouse is on in identify mode, and its item.
    pick: Option<(Pick, Option<ItemStack>)>,
    /// It grows in from the page before, or shrinks back from the next.
    transition: Chase,
    back_arrow: Lerp<f32>,
    complained: Cell<bool>,
}

thread_local! {
    /// The pages gone through; the last one shows.
    static PAGES: RefCell<Vec<Page>> = const { RefCell::new(Vec::new()) };
    static LATER: RefCell<Vec<Later>> = const { RefCell::new(Vec::new()) };
    static HOLD: RefCell<Hold> = RefCell::new(Hold::default());
    static PARTIAL: Cell<f32> = const { Cell::new(0.0) };
    /// Opened from the player's own inventory, which is no menu to lie over.
    static FROM_INVENTORY: Cell<bool> = const { Cell::new(false) };
}

fn later(what: Later) {
    LATER.with_borrow_mut(|l| l.push(what));
}

/// The page that shows.
fn shown<R>(f: impl FnOnce(&Page) -> R) -> Option<R> {
    PAGES.with_borrow(|pages| pages.last().map(f))
}

fn change<R>(f: impl FnOnce(&mut Page) -> R) -> Option<R> {
    PAGES.with_borrow_mut(|pages| pages.last_mut().map(f))
}

pub struct Ponder;

impl Subsystem for Ponder {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        let key = KeyRegistration::new(KEY, "key.keyboard.w");
        let key = key
            .label("key.ponder.ponder")
            .category("key.categories.ponder");
        r.register_key_mapping(key);
        machines::register(r);
        draw::register(r);
    }

    fn models_baked(&self, _host: &mut dyn ClientHost) {
        draw::reloaded();
        PAGES.with_borrow_mut(|pages| {
            for page in pages {
                page.stills.iter_mut().for_each(draw::Still::forget);
            }
        });
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        carry_out(host);
        HOLD.with_borrow_mut(Hold::tick);
        if shown(|_| ()).is_none() {
            return;
        }
        if host.mod_screen() != Some(MOD) {
            close();
            return;
        }
        change(|page| page.tick(&*host));
    }

    fn input_handled(&self, host: &mut dyn ClientHost) {
        carry_out(host);
    }

    fn render_frame(&self, host: &mut dyn ClientHost, partial: f32) {
        PARTIAL.set(partial);
        carry_out(host);
    }

    fn client_logging_out(&self) {
        close();
    }

    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        if !ours(host, event.screen) {
            return;
        }
        let sparks = change(|page| {
            page.size = event.draw.size();
            page.mouse = event.screen.mouse;
            page.partial = event.screen.partial_tick;
            page.point();
            let all = page.machines.iter_mut();
            all.map(|m| m.sparks(host)).collect::<Vec<_>>()
        });
        // What is drawn asks for the page again: a scene's blocks, and a tooltip.
        if let Some(sparks) = sparks {
            shown(|page| ui::draw(host, event.draw, page, sparks));
        }
    }

    fn screen_mouse_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        if !ours(host, event.screen) {
            return Flow::Continue;
        }
        let mouse = event.screen.mouse;
        change(|page| {
            page.mouse = mouse;
            if let Some(button) = page.button_under() {
                if button == Button::Back || page.screen.button_fade(button, 1.0) >= 0.1 {
                    super::trains::gui::click_sound(host);
                    page.press(button);
                }
            } else if let Some(mark) = page.mark() {
                page.screen.seek(mark, &mut page.machines);
            }
        });
        Flow::Cancel
    }

    fn screen_mouse_scrolled(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        if !ours(host, event.screen) {
            return Flow::Continue;
        }
        let forward = event.scroll[1] > 0.0;
        change(|page| page.screen.scroll(forward, &mut page.machines));
        Flow::Cancel
    }

    fn screen_key_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        if !ours(host, event.screen) {
            return Flow::Continue;
        }
        let bound = |name: &str| {
            let mapping = host.vanilla_key_mapping(name);
            mapping.is_ok_and(|m| m.binding(host) == Ok(event.key))
        };
        let button = Button::ALL
            .into_iter()
            .find(|b| shortcut(*b).is_some_and(bound));
        match (button, event.key) {
            (Some(button), _) => _ = change(|page| page.press(button)),
            (None, "key.keyboard.escape") => later(Later::Out),
            (None, "key.keyboard.backspace") => later(Later::Back),
            _ => {}
        }
        Flow::Cancel
    }

    fn screen_char_typed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenCharTypedPreEvent<'_>,
    ) -> Flow {
        match ours(host, event.screen) {
            true => Flow::Cancel,
            false => Flow::Continue,
        }
    }
}

fn ours(host: &dyn ClientHost, screen: &ScreenView<'_>) -> bool {
    let own = screen.mod_screen == Some(MOD) && host.mod_screen() == Some(MOD);
    own && shown(|_| ()).is_some()
}

/// The game's key that presses a button.
fn shortcut(button: Button) -> Option<&'static str> {
    Some(match button {
        Button::Identify => "key.drop",
        Button::Left => "key.left",
        Button::Close => "key.inventory",
        Button::Right => "key.right",
        Button::Replay => "key.back",
        Button::Slow | Button::Back => return None,
    })
}

fn close() {
    PAGES.with_borrow_mut(Vec::clear);
}

fn carry_out(host: &mut dyn ClientHost) {
    for later in LATER.take() {
        match later {
            Later::Open(item) => open(host, item),
            Later::Back => back(host),
            Later::Out => {
                close();
                host.mod_screen_close(MOD);
                host.close_screen();
            }
        }
    }
}

/// `ScreenOpener.transitionTo`.
fn open(host: &mut dyn ClientHost, item: String) {
    let [over, same] = PAGES.with_borrow(|pages| {
        let before = pages.len().checked_sub(2).map(|i| &pages[i].item);
        [!pages.is_empty(), before == Some(&item)]
    });
    if same {
        return back(host);
    }
    let ticks = shown(|page| page.screen.ticks).unwrap_or(0);
    let Some(page) = Page::new(&*host, item, ticks) else {
        return;
    };
    PAGES.with_borrow_mut(|pages| {
        if pages.len() == MOST_PAGES {
            pages.remove(0);
        }
        pages.push(page);
    });
    if over {
        return;
    }
    FROM_INVENTORY.set(!host.mod_screen_open_over_menu(MOD));
    if FROM_INVENTORY.get() && !host.mod_screen_open_child(MOD) {
        close();
    }
}

/// `ScreenOpener.openPreviousScreen`.
fn back(host: &mut dyn ClientHost) {
    let left = PAGES.with_borrow_mut(|pages| {
        pages.pop();
        let page = pages.last_mut();
        page.map(|page| page.transition = Chase::new(-0.001, -1.0, 0.3))
    });
    if left.is_none() {
        host.mod_screen_close(MOD);
        if FROM_INVENTORY.get() {
            host.open_inventory();
        }
    }
}

impl Page {
    fn new(host: &dyn ClientHost, item: String, ticks: u32) -> Option<Page> {
        let id = Identifier::parse(&item).ok()?;
        let mut page = Page {
            stack: ItemStack::of(host.item_key(&id)?),
            screen: Screen::new(Vec::new(), slow(), ticks),
            item,
            machines: Vec::new(),
            stills: Vec::new(),
            titles: Vec::new(),
            empty: host.block_state_id("create:belt")?,
            size: [0.0; 2],
            mouse: [-1.0; 2],
            partial: 0.0,
            pick: None,
            transition: Chase::new(0.001, 1.0, 0.3),
            back_arrow: Lerp::still(0.0),
            complained: Cell::new(false),
        };
        for program in BOOK.of(&page.item) {
            let Some((world, bounds, machines)) = machines::load(host, program) else {
                log::warn!("[create] no structure for the scene {}", program.id);
                continue;
            };
            let title = format!("create.ponder.{}.header", program.id);
            page.titles.push(translated(host, &title));
            let stage = Stage::new(program.clone(), world, bounds);
            page.screen.scenes.push(stage);
            page.machines.push(machines);
            page.stills.push(draw::Still::default());
        }
        (!page.titles.is_empty()).then_some(page)
    }

    fn screen_size(&self) -> [i32; 2] {
        self.size.map(|v| v as i32)
    }

    fn view(&self, scene: usize) -> View {
        let size = self.screen_size().map(f64::from);
        let partial = self.screen.scene_partial(self.partial);
        let slide = self.screen.slide(scene, self.partial);
        View::new(&self.screen.scenes[scene], size, slide, partial)
    }

    fn tick(&mut self, host: &dyn ClientHost) {
        self.transition.tick();
        let arrow = self.back_arrow.now;
        self.back_arrow.set((arrow - 0.075).max(0.0));
        self.screen.tick(&mut self.machines);
        self.pick = self
            .screen
            .identify
            .then(|| self.identified(host))
            .flatten();
    }

    /// `updateIdentifiedItem`.
    fn identified(&self, host: &dyn ClientHost) -> Option<(Pick, Option<ItemStack>)> {
        let stage = self.screen.scene();
        let state = |at| host.block_state_id(&stage.world.get(&at)?.state);
        let line = self.view(self.screen.index).line(self.mouse.map(f64::from));
        let shape = |at| state(at).map_or_else(Vec::new, |s| machines::shape(host, s));
        let pick = pick(stage, line, shape).filter(|p| !p.floor)?;
        let cell = stage.world.get(&pick.at)?;
        let name = cell.state.split('[').next().unwrap_or_default();
        let item = body::item_for_block(host, name);
        let item = match item.and_then(|id| Identifier::parse(&id).ok()) {
            Some(id) => host.item_key(&id),
            None => contraptions::own_item(host, state(pick.at)?),
        };
        Some((pick, item.map(ItemStack::of)))
    }

    fn button_under(&self) -> Option<Button> {
        let (size, mouse) = (self.screen_size(), self.mouse.map(f64::from));
        Button::ALL.into_iter().find(|b| b.is_over(size, mouse))
    }

    /// The mark of the progress bar under the mouse.
    fn mark(&self) -> Option<create_engine::ponder::screen::Mark> {
        let (size, mouse) = (self.screen_size(), self.mouse.map(f64::from));
        let over = is_over_bar(size, mouse);
        over.then(|| self.screen.mark_at(size, mouse[0])).flatten()
    }

    /// The buttons light up under the mouse.
    fn point(&mut self) {
        let under = self.button_under();
        let partial = self.screen.partial(self.partial);
        for button in Button::ALL {
            self.screen.hover(button, under == Some(button), partial);
        }
        if under == Some(Button::Back) && self.back_arrow.now == 0.0 {
            self.back_arrow = Lerp::still(1.0);
        }
    }

    fn press(&mut self, button: Button) {
        self.screen.click(button);
        match button {
            Button::Identify => self.screen.toggle_identify(self.partial),
            Button::Left | Button::Right => {
                let forward = button == Button::Right;
                self.screen.scroll(forward, &mut self.machines);
            }
            Button::Close => later(Later::Out),
            Button::Replay => self.screen.replay(&mut self.machines),
            Button::Slow => {
                self.screen.slow = !self.screen.slow;
                keep_slow(self.screen.slow);
            }
            Button::Back => later(Later::Back),
        }
    }

    /// Says once why a scene isn't drawn.
    fn complain(&self, why: &str) {
        if !self.complained.replace(true) {
            log::warn!("[create] a scene about {} isn't drawn: {why}", self.item);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The tooltips

fn colored(text: Text, color: &str) -> Text {
    let mut style = TextStyle::default();
    style.color = Some(color.to_owned());
    text.with_style(style)
}

/// `PonderTooltipHandler.addToTooltip`.
pub(crate) fn item_tooltip(host: &dyn ClientHost, event: &mut ItemTooltipEvent<'_>) {
    let item = event.stack.item().name(host);
    let has_scenes = BOOK.items.iter().any(|(id, _)| *id == item);
    let page = shown(|page| page.item == item);
    // A screen of the port's own can't lie over another one of them.
    if page.is_none() && host.mod_screen() == Some(MOD) {
        return;
    }
    let subject = page == Some(true);
    let held = || {
        let key = keys::mod_binding(host, MOD, KEY);
        !subject && key.is_some_and(|key| host.is_key_down(&key))
    };
    let opens = HOLD.with_borrow_mut(|hold| hold.over(&item, has_scenes, held));
    if opens {
        later(Later::Open(item));
    }
    if !has_scenes {
        return;
    }
    let line = match subject {
        true => colored(Text::translate("ponder.ui.subject", Vec::new()), "green"),
        false => tip(host, HOLD.with_borrow(|hold| hold.shown(PARTIAL.get()))),
    };
    let at = event.lines.len().min(1);
    let _ = event.lines.insert(at, line, u32::MAX);
}

/// `PonderTooltipHandler.handleTooltipColor`.
pub(crate) fn tooltip_texture(
    host: &dyn ClientHost,
    event: &mut crate::platform::RenderTooltipTextureEvent<'_>,
) {
    let color = HOLD.with_borrow(|hold| {
        let item = event.stack.filter(|_| hold.begun())?.item();
        hold.border(&item.name(host), PARTIAL.get())
    });
    if let Some(color) = color {
        (event.border_top, event.border_bottom) = (color, color);
    }
}

/// `makeProgressBar`.
fn tip(host: &dyn ClientHost, progress: f32) -> Text {
    let key = keys::mod_label(host, MOD, KEY).unwrap_or_else(|| Text::literal("?"));
    let tip = Text::translate("ponder.ui.hold_to_ponder", vec![colored(key, "gray")]);
    let tip = colored(tip, "dark_gray");
    if progress <= 0.0 {
        return tip;
    }
    let [full, empty] = strokes(
        progress,
        host.text_width(&tip),
        host.text_width(&Text::literal("|")),
    );
    let strokes = |n: usize, color| colored(Text::literal("|".repeat(n)), color);
    let mut bar = Text::literal("");
    bar.children = vec![strokes(full, "gray"), strokes(empty, "dark_gray")];
    bar
}

pub(crate) fn texts(host: &dyn ClientHost) {
    for (lang, texts) in languages(TEXTS) {
        let _ = host.set_translations(lang, texts);
    }
}

fn languages(all: &str) -> Vec<(&str, Vec<(String, String)>)> {
    let mut out: Vec<(&str, Vec<_>)> = Vec::new();
    for (key, text) in all.lines().filter_map(|l| l.split_once(' ')) {
        match (key, out.last_mut()) {
            ("lang", _) => out.push((text, Vec::new())),
            (_, Some((_, texts))) => texts.push((key.to_owned(), text.replace("\\n", "\n"))),
            (_, None) => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// The file of Ponder's settings, as Ponder for Java has it

fn settings() -> Option<PathBuf> {
    Some(config::client_file()?.with_file_name(CONFIG_FILE))
}

fn slow() -> bool {
    let text = settings().and_then(|f| std::fs::read_to_string(f).ok());
    text.is_some_and(|t| is_slow(&t))
}

fn keep_slow(slow: bool) {
    let Some(file) = settings() else { return };
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    if let Err(e) = std::fs::write(&file, with_slow(&text, slow)) {
        log::warn!("[create] {}: {e}", file.display());
    }
}

fn setting(line: &str) -> Option<&str> {
    let (key, value) = line.split_once('=')?;
    (key.trim() == SLOW).then(|| value.trim())
}

fn is_slow(text: &str) -> bool {
    text.lines().find_map(setting) == Some("true")
}

fn with_slow(text: &str, slow: bool) -> String {
    let said = format!("{SLOW} = {slow}");
    if !text.lines().any(|l| setting(l).is_some()) {
        let why = "#Slow down a ponder scene whenever there is text on screen.";
        return format!("{why}\n{said}\n{text}");
    }
    let line = |l: &str| match setting(l) {
        Some(_) => format!("{said}\n"),
        None => format!("{l}\n"),
    };
    text.lines().map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scenes_and_texts_read() {
        assert_eq!(BOOK.scenes.len(), 20);
        let all = BOOK.items.iter().flat_map(|(_, scenes)| scenes);
        assert!(all.into_iter().all(|id| BOOK.scene(id).is_some()));
        let all = languages(TEXTS);
        let (_, english) = all.iter().find(|(lang, _)| *lang == "en_us").unwrap();
        let text = |key| english.iter().find(|(k, _)| k == key).map(|(_, t)| &**t);
        assert_eq!(text("ponder.ui.exit"), Some("Exit"));
        assert!(text("ponder.ui.identify_mode").unwrap().contains('\n'));
    }

    #[test]
    fn slow_text_is_kept_where_ponder_keeps_it() {
        assert!(!is_slow("") && is_slow(&with_slow("", true)));
        let java = "\n#Slow down.\ncomfyReading = false\n\n[other]\n\ta = 1\n";
        let kept = with_slow(java, true);
        assert_eq!(kept, java.replace("false", "true"));
        assert!(is_slow(&kept) && !is_slow(&with_slow(&kept, false)));
    }
}
