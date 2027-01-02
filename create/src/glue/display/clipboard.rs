//! The clipboard's pages (`ClipboardBlockItem`, `ClipboardEditPacket`, `ClipboardScreen`): the
//! server opens the screen for the clipboard in hand (`create:clipboard` messages) and writes
//! back what the client sends when it closes; the client draws it as the mod's own screen, the
//! engine's `clipboard::Editor` editing it. The pages are kept in `minecraft:custom_data` under
//! Create's component name.
//!
//! The screen hooks are given a read-only client: what they leave (closing the screen from its
//! close button, the pages to send when it closes) is done right after the key or click that
//! asked for it (`Subsystem::input_handled`), or at the next client tick.
//!
//! A placed clipboard (`ClipboardBlock`) is the decor port's block: it opens the screen with
//! [`open`] and writes back the pages a client sends for its position.

use crate::glue::names::Named as _;
use crate::glue::net;
use crate::glue::owned::OwnedInventory as _;
use crate::glue::trains::gui::toggle_button;
use crate::platform::{
    ClientHost, Compound, DrawContext, Flow, HostSide, InteractionResult, ItemPart, ItemStack,
    PlayerRef, Registrar, RegistrationContext, ScreenCharTypedPreEvent, ScreenKeyPressedPreEvent,
    ScreenMouseButtonPressedPreEvent, ScreenMouseButtonReleasedPreEvent,
    ScreenMouseScrolledPreEvent, ScreenRenderPostEvent, ScreenView, ServerHost, SoundPlay, Tag,
    Text, UseItemEvent, UseOnEvent,
};
use create_engine::clipboard::{self as cb, Content, Editor, Entry, Key, Kind};
use std::cell::RefCell;

const CUSTOM_DATA: &str = "minecraft:custom_data";
pub(crate) const CONTENT_KEY: &str = "create:clipboard_content";
/// The mod whose own screen the clipboard is.
const MOD: &str = "create";

pub(super) fn register(r: &mut dyn Registrar, _cx: &RegistrationContext) {
    let key = r.item_key("create:clipboard");
    r.item_part(key, ClipboardItem);
}

// ---------------------------------------------------------------------------------------------
// The pages on a stack

fn custom(stack: &ItemStack) -> Option<&Compound> {
    match stack.components()?.as_nbt().get(&CUSTOM_DATA.into()) {
        Some(Tag::Compound(c)) => Some(c),
        _ => None,
    }
}

/// `ClipboardContent.CODEC` out of the stack's custom data (`EMPTY` without one).
pub fn content(stack: &ItemStack) -> Content {
    let Some(Tag::Compound(c)) = custom(stack).and_then(|c| c.get(&CONTENT_KEY.into())) else {
        return Content::default();
    };
    let text = |t: Option<&Tag>| match t {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => String::new(),
    };
    let int = |t: Option<&Tag>| match t {
        Some(Tag::Int(i)) => *i,
        _ => 0,
    };
    let flag = |t: Option<&Tag>| matches!(t, Some(Tag::Byte(b)) if *b != 0);
    let pages = page_entries(c)
        .map(|page| {
            page.map(|e| Entry {
                checked: flag(e.get(&"checked".into())),
                text: text(e.get(&"text".into())),
                icon: match e.get(&"icon".into()) {
                    Some(Tag::String(item)) => {
                        Some((item.to_string_lossy(), int(e.get(&"item_amount".into()))))
                    }
                    _ => None,
                },
                came: None,
            })
            .collect()
        })
        .collect();
    Content {
        kind: Kind::from_name(&text(c.get(&"type".into()))),
        pages,
        read_only: flag(c.get(&"read_only".into())),
        previously_opened_page: int(c.get(&"previously_opened_page".into())),
    }
}

fn page_entries(content: &Compound) -> impl Iterator<Item = impl Iterator<Item = &Compound>> {
    let list = match content.get(&"pages".into()) {
        Some(Tag::List(list)) => list.as_slice(),
        _ => &[],
    };
    list.iter().filter_map(|page| match page {
        Tag::List(entries) => Some(entries.iter().filter_map(|entry| match entry {
            Tag::Compound(entry) => Some(entry),
            _ => None,
        })),
        _ => None,
    })
}

/// Java stores the clipboard content directly among the block entity's components. The port's
/// `ClipboardItem` only displays literal strings through `content`, which have no click style.
pub(crate) fn schematic_text_has(data: &Compound, predicate: impl Fn(&Tag) -> bool) -> bool {
    let Some(Tag::Compound(components)) = data.get(&"components".into()) else {
        return false;
    };
    let Some(Tag::Compound(content)) = components.get(&CONTENT_KEY.into()) else {
        return false;
    };
    page_entries(content)
        .flatten()
        .filter_map(|entry| entry.get(&"text".into()))
        .any(predicate)
}

/// A printed clipboard's `ClipboardItem`: one clipboard with the components of `saved`. The
/// settings it copied stay behind: any clipboard pays for its content, and a file's filter,
/// pasted, would give its components for a plain one.
pub(crate) fn printed(saved: Option<&Tag>) -> Tag {
    let mut components = match saved {
        Some(Tag::Compound(c)) => match c.get(&"components".into()) {
            Some(Tag::Compound(c)) => c.clone(),
            _ => Compound::new(),
        },
        _ => Compound::new(),
    };
    if let Some(Tag::Compound(custom)) = components.get_mut(&CUSTOM_DATA.into())
        && let Some(Tag::Compound(content)) = custom.get_mut(&CONTENT_KEY.into())
    {
        content.remove(&"copied_values".into());
    }
    let mut item = vec![
        ("id", Tag::String("create:clipboard".into())),
        ("count", Tag::Int(1)),
    ];
    if !components.is_empty() {
        item.push(("components", Tag::Compound(components)));
    }
    Tag::compound(item)
}

/// `ClipboardContent.copiedValues`: the block settings the clipboard copied.
pub(crate) fn copied_values(stack: &ItemStack) -> Option<Compound> {
    let Some(Tag::Compound(c)) = custom(stack).and_then(|c| c.get(&CONTENT_KEY.into())) else {
        return None;
    };
    match c.get(&"copied_values".into()) {
        Some(Tag::Compound(v)) => Some(v.clone()),
        _ => None,
    }
}

/// The clipboard with `values` copied (`setCopiedValues`), written on (`ClipboardType.WRITTEN`).
pub(crate) fn with_copied_values(
    _host: &dyn crate::platform::Host,
    stack: &ItemStack,
    values: Compound,
) -> ItemStack {
    let mut content = content(stack);
    content.kind = Kind::Written;
    let mut out = with_content(stack, Some(&content));
    let mut patch = out
        .components()
        .map(|c| c.as_nbt().clone())
        .unwrap_or_default();
    let mut c = custom(&out).cloned().unwrap_or_default();
    if let Some(Tag::Compound(mut inner)) = c.remove(&CONTENT_KEY.into()) {
        inner.insert("copied_values".into(), Tag::Compound(values));
        c.insert(CONTENT_KEY.into(), Tag::Compound(inner));
    }
    patch.insert(CUSTOM_DATA.into(), Tag::Compound(c));
    let _ = out.set_components(patch);
    out
}

/// The stack with `content` (none takes the component off).
pub fn with_content(stack: &ItemStack, content: Option<&Content>) -> ItemStack {
    let mut stack = stack.clone();
    let mut patch = stack
        .components()
        .map(|c| c.as_nbt().clone())
        .unwrap_or_default();
    let mut c = custom(&stack).cloned().unwrap_or_default();
    // The settings it copied stay with its pages.
    let copied = copied_values(&stack);
    match content {
        Some(content) => {
            let mut out = Compound::new();
            if let Some(v) = copied {
                out.insert("copied_values".into(), Tag::Compound(v));
            }
            out.insert("type".into(), Tag::String(content.kind.name().into()));
            let pages = content
                .pages
                .iter()
                .map(|page| {
                    Tag::List(
                        page.iter()
                            .map(|e| {
                                let mut t = Compound::new();
                                t.insert("checked".into(), Tag::Byte(i8::from(e.checked)));
                                t.insert("text".into(), Tag::String(e.text.as_str().into()));
                                if let Some((item, n)) = &e.icon {
                                    t.insert("icon".into(), Tag::String(item.as_str().into()));
                                    t.insert("item_amount".into(), Tag::Int(*n));
                                }
                                Tag::Compound(t)
                            })
                            .collect(),
                    )
                })
                .collect();
            out.insert("pages".into(), Tag::List(pages));
            out.insert("read_only".into(), Tag::Byte(i8::from(content.read_only)));
            out.insert(
                "previously_opened_page".into(),
                Tag::Int(content.previously_opened_page),
            );
            c.insert(CONTENT_KEY.into(), Tag::Compound(out));
        }
        None => {
            c.remove(&CONTENT_KEY.into());
        }
    }
    if c.is_empty() {
        patch.remove(&CUSTOM_DATA.into());
    } else {
        patch.insert(CUSTOM_DATA.into(), Tag::Compound(c));
    }
    if let Err(e) = stack.set_components(patch) {
        crate::create_log!("[create] the clipboard's pages could not be written: {e:?}");
    }
    stack
}

// ---------------------------------------------------------------------------------------------
// Server

/// Opens the screen on `player`'s client for `stack`: the clipboard in their hand (`pos` none)
/// or the one placed at `pos`.
pub fn open(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    pos: Option<[i32; 3]>,
    stack: &ItemStack,
) {
    let slot = player.selected_slot(&*host).unwrap_or(0) as u8;
    let message = cb::Open {
        slot,
        pos,
        content: content(stack),
    };
    net::send_to_player(host, player, cb::CHANNEL, &message.encode());
}

/// `ClipboardBlockItem.use` (in the air, or on a block when not sneaking, `useOn`): the screen
/// opens for the main hand's clipboard, which is marked as being edited.
fn use_clipboard(
    host: HostSide,
    uuid: u128,
    hand: crate::platform::Hand,
    stack: &ItemStack,
) -> Option<InteractionResult> {
    if hand != crate::platform::Hand::Main {
        return None;
    }
    let HostSide::Server(host) = host else {
        return Some(InteractionResult::Success);
    };
    let player = crate::glue::player_of(&*host, uuid)?;
    open(host, player, None, stack);
    let mut c = content(stack);
    c.kind = Kind::Editing;
    let edited = with_content(stack, Some(&c));
    if let Some(slot) = player.selected_slot(&*host)
        && let Err(e) = player.set_inventory_slot(host, slot as u32, Some(edited))
    {
        crate::create_log!("[create] the clipboard could not be marked as edited: {e:?}");
    }
    Some(InteractionResult::SuccessServer)
}

struct ClipboardItem;

#[crate::platform::sunrise_part]
impl ItemPart for ClipboardItem {
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        use_clipboard(host, event.player, event.hand, event.stack)
    }

    /// `ClipboardBlockItem.useOn`: not sneaking, as `use`; sneaking places the clipboard.
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let sneaking = match &host {
            HostSide::Server(h) => crate::glue::player_of(&**h, event.player)
                .and_then(|p| p.is_secondary_use_active(&**h)),
            HostSide::Client(h) => h
                .local_player()
                .and_then(|p| p.is_secondary_use_active(&**h)),
        };
        if sneaking != Some(false) {
            return None;
        }
        use_clipboard(host, event.player, event.hand, event.stack)
    }
}

/// `ClipboardEditPacket.handle`: the pages a client sent onto the clipboard in that hotbar slot
/// (a placed one's are the decor port's).
pub(super) fn client_message(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    channel: &str,
    data: &[u8],
) -> bool {
    if channel != cb::CHANNEL {
        return false;
    }
    let Some(edit) = cb::Edit::decode(data) else {
        return true;
    };
    // A placed clipboard's (`targetedBlock`): written onto the block, from within reach.
    if let Some(pos) = edit.pos {
        let Some(dimension) = crate::glue::net::reaches(&*host, player, pos, 20.0) else {
            return true;
        };
        let Some(mut lv) = crate::glue::server::ServerLevel::new(host, &dimension) else {
            return true;
        };
        let Some(stack) = crate::glue::decor::placed_clipboard(lv.dim, pos)
            .or_else(|| crate::glue::decor::clipboard_stack(&*lv.host))
        else {
            return true;
        };
        let name = lv.block_state(pos).and_then(|s| lv.state_name(s));
        if name.as_deref() != Some("create:clipboard") {
            return true;
        }
        let edited = with_content(&stack, edit.content.as_ref());
        if !crate::glue::decor::set_placed_clipboard(&mut lv, pos, edited, edit.content.is_some()) {
            return true;
        }
        // `onEditedBy`: who else has its screen open sees it.
        let mut others = lv.watchers(pos);
        others.retain(|p| *p != player);
        if !others.is_empty() {
            let message = cb::Open {
                slot: 0,
                pos: Some(pos),
                content: edit.content.unwrap_or_default(),
            };
            net::send_to_players(lv.host, &others, cb::CHANNEL, &message.encode_written());
        }
        return true;
    }
    let slot = u32::from(edit.slot);
    if slot >= 9 {
        return true;
    }
    let stack = player
        .inventory_slots(&*host)
        .unwrap_or_default()
        .into_iter()
        .find(|(i, _)| *i == slot)
        .map(|(_, s)| s);
    if let Some(stack) = stack
        && stack.item().name(&*host) == "create:clipboard"
    {
        let edited = with_content(&stack, edit.content.as_ref());
        if let Err(e) = player.set_inventory_slot(host, slot, Some(edited)) {
            crate::create_log!("[create] the clipboard's pages could not be kept: {e:?}");
        }
    }
    true
}

// ---------------------------------------------------------------------------------------------
// Client

/// The screen open on this client: the editor, the clipboard it edits (hotbar slot, or block),
/// whether the left button is held over the text, and when it opened (for the cursor's blink).
struct Open {
    editor: Editor,
    slot: u8,
    pos: Option<[i32; 3]>,
    dragging: bool,
    opened: std::time::Instant,
    /// A placed clipboard's pages as the server was last told.
    told: Vec<Vec<Entry>>,
    /// The screen's size in GUI pixels when last drawn, for clicks.
    size: [f32; 2],
}

impl Open {
    fn of(host: &dyn ClientHost, mut open: cb::Open) -> Open {
        read_names(host, &mut open.content);
        let editor = Editor::open(open.content);
        Open {
            told: editor.pages.clone(),
            editor,
            slot: open.slot,
            pos: open.pos,
            dragging: false,
            opened: std::time::Instant::now(),
            size: [0.0, 0.0],
        }
    }

    /// `sendIfEditingBlock`: a placed clipboard's pages, when they changed since.
    fn changed(&mut self) -> Option<cb::Edit> {
        if self.pos.is_none() || self.editor.pages == self.told {
            return None;
        }
        self.told = self.editor.pages.clone();
        Some(cb::Edit {
            slot: self.slot,
            pos: self.pos,
            content: with_names(Some(self.editor.current())),
        })
    }

    /// `tick`: whether its clipboard is still placed where it was, within 10 blocks more than the
    /// player's reach.
    fn still_there(&self, host: &dyn ClientHost) -> bool {
        let Some(pos) = self.pos else {
            return true;
        };
        let Some(player) = host.local_player() else {
            return false;
        };
        let state = (player.level(host)).and_then(|l| l.block_state(host, pos));
        let block = state.and_then(|s| crate::glue::client_state(host, s));
        block.is_some_and(|(b, _)| b == create_engine::Block::Clipboard)
            && net::within_reach(host, player, pos, 10.0)
    }

    /// `ClipboardEditPacket`: the pages as they are now.
    fn edit(self) -> cb::Edit {
        cb::Edit {
            slot: self.slot,
            pos: self.pos,
            content: with_names(self.editor.close()),
        }
    }
}

/// What the client does at its next tick, the screen hooks having only a read-only client.
#[derive(Default)]
struct Later {
    close: bool,
    send: Vec<cb::Edit>,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
    static LATER: RefCell<Later> = RefCell::new(Later::default());
}

pub(super) fn reset() {
    OPEN.with_borrow_mut(|o| *o = None);
    LATER.with_borrow_mut(|l| *l = Later::default());
}

/// The server opened the screen: the editor on the pages it sent.
pub(super) fn server_message(host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    if channel != cb::CHANNEL {
        return false;
    }
    if let Some(mut written) = cb::Open::decode_written(data) {
        read_names(host, &mut written.content);
        written_by_another(written);
        return true;
    }
    let Some(open) = cb::Open::decode(data) else {
        return true;
    };
    let open = Open::of(host, open);
    // `ScreenOpener.open`: the screen before closes first (and sends its pages).
    if let Some(old) = OPEN.with_borrow_mut(Option::take) {
        send_edit(host, old);
        host.mod_screen_close(MOD);
    }
    OPEN.set(Some(open));
    if !host.mod_screen_open(MOD) {
        OPEN.with_borrow_mut(|o| *o = None);
    }
    true
}

/// `ClipboardBlockEntity.readClientSide`: the screen open on that clipboard shows the pages.
fn written_by_another(written: cb::Open) {
    OPEN.with_borrow_mut(|o| {
        if let Some(open) = o.as_mut().filter(|o| o.pos == written.pos) {
            open.editor.reopen(written.content);
            open.told = open.editor.pages.clone();
        }
    });
}

/// Whether somebody else plays here.
fn others_play(host: &dyn ClientHost) -> bool {
    let Ok(Some(list)) = host.client_session().client_tab_list() else {
        return false;
    };
    let mut players = 0;
    let _ = list.visit_entries(&mut |_| {
        players += 1;
        std::ops::ControlFlow::Continue(())
    });
    players > 1
}

/// Puts the names in the entries in this client's language. An entry that had any keeps both.
fn read_names(host: &dyn ClientHost, content: &mut Content) {
    for entry in content.pages.iter_mut().flatten() {
        let read = super::client::read_names(host, &entry.text);
        if read != entry.text {
            entry.came = Some((read.clone(), std::mem::replace(&mut entry.text, read)));
        }
    }
}

/// The entries left as they were have their names again, for the next reader.
fn with_names(content: Option<Content>) -> Option<Content> {
    let mut content = content?;
    for entry in content.pages.iter_mut().flatten() {
        if let Some((read, came)) = entry.came.take()
            && read == entry.text
        {
            entry.text = came;
        }
    }
    Some(content)
}

/// `removed`: the pages sent to the server (`ClipboardEditPacket`).
fn send_edit(host: &mut dyn ClientHost, open: Open) {
    net::send_to_server(host, cb::CHANNEL, &open.edit().encode());
}

/// The waiting close and pages, at the client's tick.
pub(super) fn tick(host: &mut dyn ClientHost) {
    let later = LATER.with_borrow_mut(std::mem::take);
    if later.close {
        host.mod_screen_close(MOD);
    }
    for edit in later.send {
        net::send_to_server(host, cb::CHANNEL, &edit.encode());
    }
    if OPEN.with_borrow(|o| o.as_ref().is_some_and(|o| !o.still_there(host))) {
        host.mod_screen_close(MOD);
    } else if let Some(edit) = OPEN.with_borrow_mut(|o| o.as_mut()?.changed())
        && others_play(host)
    {
        net::send_to_server(host, cb::CHANNEL, &edit.encode());
    }
    // The screen went without a closing (another mod's replaced it): its pages go too.
    if host.mod_screen() != Some(MOD)
        && let Some(open) = OPEN.with_borrow_mut(Option::take)
    {
        send_edit(host, open);
    }
}

/// Whether the clipboard's screen is the one open.
fn ours(host: &dyn ClientHost) -> bool {
    host.mod_screen() == Some(MOD) && OPEN.with_borrow(Option::is_some)
}

/// The width of character `c` in GUI pixels.
fn advance(host: &dyn ClientHost) -> impl Fn(char) -> f32 + '_ {
    move |c: char| {
        let mut b = [0u8; 4];
        host.text_width(&Text::literal(c.encode_utf8(&mut b) as &str)) as f32
    }
}

/// The window's corner (`setWindowSize(256, 256)`: `guiLeft`, `guiTop`).
fn corner(size: [f32; 2]) -> (f32, f32) {
    (
        ((size[0] as i32 - 256) / 2) as f32,
        ((size[1] as i32 - 256) / 2) as f32,
    )
}

/// The buttons: erase checked, close, forward, back, as `[x, y, w, h]` from the window.
fn buttons(left: f32, top: f32) -> [[f32; 4]; 4] {
    let (x, y) = (left, top - 8.0);
    [
        [x + 234.0, y + 153.0, 18.0, 18.0],
        [x + 234.0, y + 175.0, 18.0, 18.0],
        [x + 176.0, y + 229.0, 23.0, 13.0],
        [x + 53.0, y + 229.0, 23.0, 13.0],
    ]
}

fn inside(r: [f32; 4], at: [f32; 2]) -> bool {
    at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]
}

/// A UI sound (`SimpleSoundInstance.forUI`).
fn ui_sound(host: &dyn ClientHost, id: &str, volume: f32, pitch: f32) {
    host.play_local_sound(&SoundPlay::ui(id).with_volume(volume).with_pitch(pitch), 0);
}

/// `book.pageIndicator` in the client's language: `Page %1$s of %2$s`.
fn page_indicator(host: &dyn ClientHost, page: usize, pages: usize) -> String {
    host.translate("book.pageIndicator")
        .unwrap_or_else(|| "Page %1$s of %2$s".to_owned())
        .replace("%1$s", &page.to_string())
        .replace("%2$s", &pages.to_string())
}

pub(super) fn screen_render_post(host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
    if ours(host) {
        crate::glue::items::gadget_gui::dim(host, event.draw);
        draw(host, event.draw, event.screen.mouse);
    }
}

pub(super) fn screen_mouse_pressed(
    host: &dyn ClientHost,
    event: &mut ScreenMouseButtonPressedPreEvent<'_>,
) -> Flow {
    if !ours(host) || event.button != 0 {
        return Flow::Continue;
    }
    mouse(host, event.screen.mouse, true, event.modifiers & 1 != 0);
    Flow::Cancel
}

pub(super) fn screen_mouse_released(
    host: &dyn ClientHost,
    event: &mut ScreenMouseButtonReleasedPreEvent<'_>,
) -> Flow {
    if !ours(host) || event.button != 0 {
        return Flow::Continue;
    }
    mouse(host, event.screen.mouse, false, false);
    Flow::Cancel
}

/// `mouseScrolled`: a page on, wheeling down.
pub(super) fn screen_mouse_scrolled(
    host: &dyn ClientHost,
    event: &mut ScreenMouseScrolledPreEvent<'_>,
) -> Flow {
    if !ours(host) || event.scroll[1] == 0.0 {
        return Flow::Continue;
    }
    let down = event.scroll[1] < 0.0;
    OPEN.with_borrow_mut(|o| {
        if let Some(open) = o.as_mut() {
            open.editor.change_page(down);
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
    if key(host, event.key, event.modifiers) {
        Flow::Cancel
    } else {
        Flow::Continue
    }
}

/// `charTyped`: what `StringUtil.isAllowedChatCharacter` lets through, into the edited entry.
pub(super) fn screen_char_typed(
    host: &dyn ClientHost,
    event: &mut ScreenCharTypedPreEvent<'_>,
) -> Flow {
    if !ours(host) {
        return Flow::Continue;
    }
    let c = event.c;
    if c == '\u{a7}' || c < ' ' || c == '\u{7f}' {
        return Flow::Cancel;
    }
    let mut b = [0u8; 4];
    let typed: &str = c.encode_utf8(&mut b);
    OPEN.with_borrow_mut(|o| {
        if let Some(open) = o.as_mut() {
            open.editor.insert(typed, &advance(host));
        }
    });
    Flow::Cancel
}

/// `removed`: the pages go to the server at the next tick.
pub(super) fn screen_closing(host: &dyn ClientHost, screen: &ScreenView<'_>) {
    if screen.id != "mod" || host.mod_screen().is_some_and(|m| m != MOD) {
        return;
    }
    if let Some(open) = OPEN.with_borrow_mut(Option::take) {
        LATER.with_borrow_mut(|l| l.send.push(open.edit()));
    }
}

/// What the client reads of `content` on its screen, and what it sends as the screen closes.
#[cfg(test)]
pub(crate) fn read_and_closed(
    host: &dyn ClientHost,
    content: Content,
) -> (Content, Option<Content>) {
    let (slot, pos) = (0, None);
    let open = Open::of(host, cb::Open { slot, pos, content });
    let read = open.editor.clone().close().unwrap();
    OPEN.set(Some(open));
    screen_closing(
        host,
        &crate::platform::__private::built::ScreenView {
            id: "mod",
            mod_screen: Some(MOD),
            menu: None,
            title: None,
            rect: [0.0; 4],
            slots: 0,
            mouse: [0.0; 2],
            partial_tick: 0.0,
            regions: &[],
        }
        .into(),
    );
    let sent = LATER.take().send.pop().unwrap();
    (read, sent.content)
}

fn text_argb(draw: &mut dyn DrawContext, s: &str, at: [f32; 2], argb: u32) {
    draw.text(s, at, argb, false);
}

/// `ClipboardScreen.renderWindow`: the clipboard, the page number, each entry's checkbox (an
/// address's tag) and text, the entry being edited with its selection and blinking cursor, and
/// the buttons.
fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext, cursor: [f32; 2]) {
    let Some(mut open) = OPEN.with_borrow_mut(Option::take) else {
        return;
    };
    let size = draw.size();
    open.size = size;
    let (left, top) = corner(size);
    let (x, mut y) = (left, top - 8.0);
    let adv = advance(host);
    if open.dragging && open.editor.editing.is_some() {
        let (text, _) = open.editor.display_text();
        let lines = cb::split(&text, cb::WRAP, &adv);
        let off = open.editor.editing_offset(&adv) as f32;
        let local = [cursor[0] - (left + 58.0), cursor[1] - (top + 42.0 + off)];
        let i = cb::index_at(&lines, &text, local[0], local[1], &adv);
        open.editor.drag(i);
    }
    draw.sprite(
        cb::TEXTURE,
        [0.0, 0.0, 256.0, 256.0],
        [x, y, 256.0, 256.0],
        None,
    );
    let indicator = page_indicator(host, open.editor.page + 1, open.editor.pages.len());
    text_argb(draw, &indicator, [x + 150.0, y + 9.0], 0x43FF_FFFF);
    let editing = open.editor.editing;
    let entries = open.editor.entries().to_vec();
    for (i, e) in entries.iter().enumerate() {
        let icon_offset = if e.icon.is_some() { 16.0 } else { 0.0 };
        let mut shown = e.text.clone();
        if e.is_address() {
            let sprite = if e.checked {
                cb::ADDRESS_INACTIVE
            } else {
                cb::ADDRESS
            };
            draw.sprite(cb::WIDGETS, sprite, [x + 44.0, y + 50.0, 8.0, 8.0], None);
            shown = shown
                .chars()
                .skip(1)
                .collect::<String>()
                .trim_start()
                .to_owned();
        } else {
            let box_color = if e.checked { 0x668D_7F6B } else { 0xFF8D_7F6B };
            text_argb(draw, "\u{25A1}", [x + 45.0, y + 51.0], box_color);
            if e.checked {
                text_argb(draw, "\u{2714}", [x + 45.0, y + 50.0], 0xFF31_B25D);
            }
        }
        let chars: Vec<char> = shown.chars().collect();
        let lines = cb::split(&chars, cb::WRAP - icon_offset, &adv);
        if lines.is_empty() {
            y += 12.0;
            continue;
        }
        if let Some((item, _)) = &e.icon
            && let Some(key) = crate::platform::Identifier::parse(item)
                .ok()
                .and_then(|id| host.item_key(&id))
        {
            draw.item(key, [x + 54.0, y + 50.0], 16.0);
        }
        let color = match (e.checked, e.is_address()) {
            (true, true) => 0x668D_7F6B,
            (true, false) => 0xFF31_B25D,
            _ => 0xFF31_1A00,
        };
        for &(s, end) in &lines {
            if Some(i) != editing {
                let line: String = cb::stripped(&chars[s..end]).iter().collect();
                text_argb(draw, &line, [x + 58.0 + icon_offset, y + 50.0], color);
            }
            y += 9.0;
        }
        y += 3.0;
    }
    if editing.is_some() {
        draw_editing(host, &open, draw, left, top);
    }
    // IconButtons and the book's page buttons.
    let (forward, back) = open.editor.page_buttons();
    let [clear, close, next, prev] = buttons(left, top);
    for (r, icon) in [(clear, cb::ICON_CLEAR_CHECKED), (close, cb::ICON_CLOSE)] {
        toggle_button(draw, r, [icon[0], icon[1]], false, inside(r, cursor));
    }
    for (show, r, name) in [
        (forward, next, "page_forward"),
        (back, prev, "page_backward"),
    ] {
        if show {
            let sprite = if inside(r, cursor) {
                format!("gui/sprites/widget/{name}_highlighted")
            } else {
                format!("gui/sprites/widget/{name}")
            };
            draw.sprite(&sprite, [0.0, 0.0, r[2], r[3]], r, None);
        }
    }
    OPEN.with_borrow_mut(|o| *o = Some(open));
    for (r, key) in [
        (clear, "create.gui.clipboard.erase_checked"),
        (close, "create.station.close"),
    ] {
        if inside(r, cursor) {
            let _ = draw.gui_tooltip(&[Text::translate(key, Vec::new())], cursor);
        }
    }
}

/// The edited entry as `rebuildDisplayCache` lays it out: its lines, the selection's boxes and
/// the cursor (a bar, or `_` at the end), blinking every 6 ticks.
fn draw_editing(
    host: &dyn ClientHost,
    open: &Open,
    draw: &mut dyn DrawContext,
    left: f32,
    top: f32,
) {
    let advance = advance(host);
    let e = &open.editor;
    let (text, offset) = e.display_text();
    let off = e.editing_offset(&advance) as f32;
    let (x0, y0) = (left + 58.0, top + 42.0 + off);
    let lines = cb::split(&text, cb::WRAP, &advance);
    let width = |s: &[char]| s.iter().map(|&c| advance(c)).sum::<f32>();
    for (k, &(s, end)) in lines.iter().enumerate() {
        let line: String = cb::stripped(&text[s..end]).iter().collect();
        text_argb(draw, &line, [x0, y0 + k as f32 * 9.0], 0xFF31_1A00);
    }
    let cursor = e.cursor.saturating_sub(offset).min(text.len());
    let selection = e.selection.saturating_sub(offset).min(text.len());
    if cursor != selection {
        let (lo, hi) = (cursor.min(selection), cursor.max(selection));
        let (a, b) = (cb::line_of(&lines, lo), cb::line_of(&lines, hi));
        for k in a..=b {
            let Some(&(s, end)) = lines.get(k) else {
                continue;
            };
            let from = if k == a { lo } else { s };
            let to = if k == b { hi } else { end };
            let x = x0 + width(&text[s..from.max(s)]);
            let w = width(&text[from.max(s)..to.min(end).max(from.max(s))]);
            // `renderHighlight`: inverted blue over the text.
            draw.fill([x, y0 + k as f32 * 9.0, w, 9.0], 0x8000_00FF);
        }
    }
    let ticks = (open.opened.elapsed().as_millis() / 50) as u64;
    if !(ticks / 6).is_multiple_of(2) {
        return;
    }
    let at_end = cursor == text.len();
    let (cx, cy) = if lines.is_empty() {
        (0.0, 0.0)
    } else if at_end && text.last() == Some(&'\n') {
        (0.0, lines.len() as f32 * 9.0)
    } else {
        let k = cb::line_of(&lines, cursor);
        (width(&text[lines[k].0..cursor]), k as f32 * 9.0)
    };
    if at_end {
        text_argb(draw, "_", [x0 + cx, y0 + cy], 0xFF00_0000);
    } else {
        draw.fill([x0 + cx, y0 + cy - 1.0, 1.0, 10.0], 0xFF00_0000);
    }
}

/// `keyPressed` while the screen is open: page keys and the edited entry's keys are taken;
/// Escape closes it (the game's, not taken). True when taken.
fn key(host: &dyn ClientHost, key: &str, modifiers: u32) -> bool {
    let ctrl = modifiers & 0x2 != 0;
    let shift = modifiers & 0x1 != 0;
    let alt = modifiers & 0x4 != 0;
    let edit = ctrl && !shift && !alt;
    let k = match key {
        "key.keyboard.page.up" => Key::PageUp,
        "key.keyboard.page.down" => Key::PageDown,
        "key.keyboard.enter" | "key.keyboard.keypad.enter" => Key::Enter,
        "key.keyboard.backspace" => Key::Backspace,
        "key.keyboard.delete" => Key::Delete,
        "key.keyboard.left" => Key::Left,
        "key.keyboard.right" => Key::Right,
        "key.keyboard.up" => Key::Up,
        "key.keyboard.down" => Key::Down,
        "key.keyboard.home" => Key::Home,
        "key.keyboard.end" => Key::End,
        "key.keyboard.a" if edit => Key::SelectAll,
        "key.keyboard.c" if edit => Key::Copy,
        "key.keyboard.v" if edit => Key::Paste,
        "key.keyboard.x" if edit => Key::Cut,
        "key.keyboard.escape" => return false,
        // While an entry is written every key is its own, the inventory's too.
        _ => return OPEN.with_borrow(|o| o.as_ref().is_some_and(|o| o.editor.editing.is_some())),
    };
    let Some(mut open) = OPEN.with_borrow_mut(Option::take) else {
        return false;
    };
    let mut clipboard = if k == Key::Paste {
        host.clipboard_text().unwrap_or_default()
    } else {
        String::new()
    };
    let used = {
        let advance = advance(host);
        let (text, _) = open.editor.display_text();
        let lines = cb::split(&text, cb::WRAP, &advance);
        open.editor
            .key(k, ctrl, shift, &mut clipboard, &lines, &advance)
    };
    if matches!(k, Key::Copy | Key::Cut) && used {
        host.set_clipboard_text(&clipboard);
    }
    let taken = used || open.editor.editing.is_some();
    OPEN.with_borrow_mut(|o| *o = Some(open));
    taken
}

/// `mouseClicked` and the release: the buttons, a checkbox (with its sound), an entry to edit,
/// the cursor in the edited text (a double click selects the word), or editing stopped by a
/// click away from the text.
fn mouse(host: &dyn ClientHost, at: [f32; 2], pressed: bool, shift: bool) {
    let Some(mut open) = OPEN.with_borrow_mut(Option::take) else {
        return;
    };
    if !pressed {
        open.dragging = false;
        OPEN.with_borrow_mut(|o| *o = Some(open));
        return;
    }
    let (left, top) = corner(open.size);
    let [clear, close, next, prev] = buttons(left, top);
    let (forward, back) = open.editor.page_buttons();
    let mut closing = false;
    if inside(clear, at) {
        let e = &mut open.editor;
        e.editing = None;
        let page = e.page;
        e.pages[page].retain(|en| !en.checked);
        if e.pages[page].is_empty() {
            e.pages[page].push(Entry::default());
        }
        ui_sound(host, "minecraft:ui.button.click", 0.25, 1.0);
    } else if inside(close, at) {
        closing = true;
        ui_sound(host, "minecraft:ui.button.click", 0.25, 1.0);
    } else if forward && inside(next, at) {
        open.editor.change_page(true);
        // `PageButton.playDownSound`.
        ui_sound(host, "minecraft:item.book.page_turn", 0.25, 1.0);
    } else if back && inside(prev, at) {
        open.editor.change_page(false);
        // `PageButton.playDownSound`.
        ui_sound(host, "minecraft:item.book.page_turn", 0.25, 1.0);
    } else {
        let adv = advance(host);
        let hovered = open
            .editor
            .hovered([at[0] - (left + 35.0), at[1] - (top + 41.0)], &adv);
        let toggled = open.editor.click_entry(hovered, &adv);
        let on_check = hovered.is_some_and(|(_, check)| check);
        let random = (crate::glue::trains::gui::millis() % 100) as f32 / 100.0;
        match toggled {
            Some(true) => ui_sound(host, "create:clipboard_check", 0.25, 0.95 + random * 0.05),
            Some(false) => ui_sound(host, "create:clipboard_erase", 0.25, 0.9 + random * 0.2),
            None => {}
        }
        if !on_check && open.editor.editing.is_some() {
            let away = at[0] < left + 50.0
                || at[0] > left + 220.0
                || at[1] < top + 30.0
                || at[1] > top + 230.0;
            if away {
                open.editor.editing = None;
            } else {
                let (text, _) = open.editor.display_text();
                let lines = cb::split(&text, cb::WRAP, &adv);
                let off = open.editor.editing_offset(&adv) as f32;
                let i = cb::index_at(
                    &lines,
                    &text,
                    at[0] - (left + 58.0),
                    at[1] - (top + 42.0 + off),
                    &adv,
                );
                let millis = open.opened.elapsed().as_millis() as u64;
                open.editor.click_text(i, millis, shift);
                open.dragging = true;
            }
        }
    }
    OPEN.with_borrow_mut(|o| *o = Some(open));
    if closing {
        LATER.with_borrow_mut(|l| l.close = true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_untouched_entry_takes_its_names_back() {
        let entry = |text: &str| Entry {
            text: text.into(),
            came: Some(("Cat".into(), "{disc.cat}".into())),
            ..Entry::default()
        };
        let content = Content {
            pages: vec![vec![entry("Cat"), entry("Cat, two of them")]],
            ..Content::default()
        };
        let sent = with_names(Some(content)).unwrap();
        let texts: Vec<_> = sent.pages[0].iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["{disc.cat}", "Cat, two of them"]);
    }

    /// `ClipboardBlockEntity.onEditedBy`: another player's screen on the same placed clipboard
    /// shows what was written, the writer's own is left alone.
    #[test]
    fn a_placed_clipboard_s_writing_goes_to_the_others_who_see_it() {
        use crate::glue::deployer_clicks::{PLAYER, place, run};
        const CLIPBOARD: &str =
            "create:clipboard[face=wall,facing=north,waterlogged=false,written=false]";
        const WRITTEN: &str =
            "create:clipboard[face=wall,facing=north,waterlogged=false,written=true]";
        run(
            "glue::display::clipboard::tests::a_placed_clipboard_s_writing_goes_to_the_others_who_see_it",
            &[(CLIPBOARD, 0), (WRITTEN, 1)],
            &["create:clipboard"],
            |s| {
                const OTHER: u128 = 8;
                let pos = [2, 1, 2];
                crate::glue::decor::register_clipboard(s.stack_of("create:clipboard", 1).item());
                place(s, pos, CLIPBOARD);
                s.act(PLAYER, None);
                s.join(OTHER);
                s.online = vec![PLAYER, OTHER];
                let page = vec![Entry {
                    text: "iron".into(),
                    ..Entry::default()
                }];
                let content = Content {
                    kind: Kind::Written,
                    pages: vec![page],
                    ..Content::default()
                };
                let edit = cb::Edit {
                    slot: 0,
                    pos: Some(pos),
                    content: Some(content.clone()),
                };
                let player = crate::glue::player_of(s, PLAYER).unwrap();
                s.sent.clear();
                assert!(client_message(s, player, cb::CHANNEL, &edit.encode()));
                let sent = s.sent.iter().filter(|m| m.1 == cb::CHANNEL);
                let sent: Vec<_> = sent
                    .map(|m| (m.0, cb::Open::decode_written(&m.2)))
                    .collect();
                let open = cb::Open {
                    slot: 0,
                    pos: Some(pos),
                    content,
                };
                assert_eq!(sent, [(OTHER, Some(open))]);
            },
        );
    }
}
