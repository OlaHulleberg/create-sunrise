//! The frogport's and postbox's menu (`PackagePortMenu`, `PackagePortScreen`): the 18 slots of
//! packages of the port's block entity beside the player's inventory, as the game's own menu
//! slots (the port's slots are a `ModContainer`, `automation`), so the game counts the players
//! with it open (`mod_container_viewers`, Create's `AnimatedContainerBehaviour.openCount`). Its
//! screen shows the address it catches packages for (`addressFilter`, written in its header),
//! and whether it sends and receives or only sends (shown while it has a target). Closing sends
//! the address and the mode (`PackagePortConfigurationPacket`).

use super::super::net;
use super::super::server::ServerLevel;
use super::super::stock::keeper::{Reader, put_i32, put_str};
use super::{body, mark_unsaved, with};
use crate::glue::text_box::{self, Look, TextBox};
use crate::glue::trains::gui::toggle_button;
use crate::platform::{
    ClientHost, DrawContext, Flow, Host, MenuContainer, MenuPart, MenuScreen, MenuScreenFrame,
    MenuScreenLayout, MenuScreenOpen, MenuSlotRulesEvent, PlayerRef, Registrar,
    ScreenCharTypedPreEvent, ScreenKeyPressedPreEvent, ScreenMouseButtonPressedPreEvent,
    ScreenSlot, ScreenView, ServerHost, SoundPlay, Text,
};
use create_engine::package;
use create_engine::port::SLOTS;
use std::cell::RefCell;

/// `AllMenuTypes.PACKAGE_PORT`.
pub(crate) const MENU: &str = "create:package_port";
/// Server to client: the port's address, mode and target as its menu opens; client to server:
/// the address and mode when it closes.
pub(super) const CHANNEL: &str = "create:package_port";
/// The address box's `setMaxLength`.
const ADDRESS_MAX: usize = 25;

pub(super) fn register(r: &mut dyn Registrar) {
    r.menu_part(MENU, PortMenu);
    if let Err(e) = r.register_menu_screen(MENU, std::sync::Arc::new(open_screen)) {
        crate::create_log!("[create] the {MENU} screen was refused: {e}");
    }
}

// ---------------------------------------------------------------------------------------------
// Server

/// The port's slots take packages only (`SmartInventory(18, this, (slot, stack) ->
/// PackageItem.isPackage(stack))`).
struct PortMenu;

#[crate::platform::sunrise_part]
impl MenuPart for PortMenu {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.menu == MENU
            && event.container == MenuContainer::Main
            && !package::is_package(&body::item_id(host, event.stack))
        {
            event.may_place = false;
        }
    }
}

/// `PackagePortBlockEntity.use` (`openMenu`): the slots show what the engine holds and the client is
/// told what its screen shows beside them; the game opens the menu itself (the port's block is a
/// barrel's template with a `ModContainer` menu), so false (not handled) is returned to let it.
pub(crate) fn open(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3]) -> bool {
    let dim = lv.dim;
    let Some((frog, filter, accepts, target)) = with(dim, |pk| {
        pk.ports
            .get(&pos)
            .map(|p| (p.frog, p.filter.clone(), p.accepts, p.target.is_some()))
    }) else {
        return true;
    };
    // The slots show what the engine holds.
    super::automation::sync(lv);
    let mut m = Vec::new();
    for v in pos {
        put_i32(&mut m, v);
    }
    m.push(u8::from(frog));
    put_str(&mut m, &filter);
    m.push(u8::from(accepts));
    m.push(u8::from(target));
    net::send_to_player(lv.host, player, CHANNEL, &m);
    false
}

/// The settings a closed screen sends: where the port is, its address and whether it receives.
fn read_settings(data: &[u8]) -> Option<([i32; 3], String, bool)> {
    let mut r = Reader(data);
    Some((r.pos()?, r.str()?, r.u8()? != 0))
}

/// `PackagePortConfigurationPacket.applySettings`.
pub(super) fn client_message(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some((pos, filter, accepts)) = read_settings(data) else {
        return;
    };
    let Some(dimension) = crate::glue::net::configurable(&*host, player, pos, 20.0) else {
        return;
    };
    let Some(lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let dim = lv.dim;
    if with(dim, |pk| !pk.ports.contains_key(&pos)) {
        return;
    }
    let filter = text_box::cut(&filter, ADDRESS_MAX);
    // `PackagePortConfigurationPacket.applySettings`: nothing changed, nothing to do.
    if with(dim, |pk| {
        pk.ports
            .get(&pos)
            .is_some_and(|p| p.filter == filter && p.accepts == accepts)
    }) {
        return;
    }
    with(dim, |pk| {
        if let Some(p) = pk.ports.get_mut(&pos) {
            p.filter = filter;
            p.accepts = accepts;
        }
        pk.register(pos);
        pk.wake(pos);
        pk.touch(pos);
    });
    mark_unsaved(dim, &[pos]);
    super::station_ports::filter_changed(dim, pos);
}

// ---------------------------------------------------------------------------------------------
// Client

struct Open {
    pos: [i32; 3],
    frog: bool,
    filter: TextBox,
    /// Where the address was last drawn.
    at: [f32; 4],
    accepts: bool,
    target: bool,
    /// The window's top left corner, as last drawn.
    origin: [f32; 2],
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
    static LATER: RefCell<(Vec<Vec<u8>>, bool)> = const { RefCell::new((Vec::new(), false)) };
}

pub(super) fn reset() {
    OPEN.with_borrow_mut(|o| *o = None);
    LATER.with_borrow_mut(|l| *l = (Vec::new(), false));
}

/// Whether the port menu's screen is the one showing, with its settings known.
fn ours(menu: Option<&str>) -> bool {
    menu == Some(MENU) && OPEN.with_borrow(Option::is_some)
}

pub(super) fn server_message(_host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    if channel != CHANNEL {
        return false;
    }
    let mut r = Reader(data);
    if let (Some(pos), Some(frog), Some(filter), Some(accepts), Some(target)) =
        (r.pos(), r.u8(), r.str(), r.u8(), r.u8())
    {
        OPEN.with_borrow_mut(|o| {
            *o = Some(Open {
                pos,
                frog: frog != 0,
                filter: TextBox::new(ADDRESS_MAX, &filter),
                at: [0.0; 4],
                accepts: accepts != 0,
                target: target != 0,
                origin: [0.0, 0.0],
            })
        });
    }
    true
}

fn settings(o: &Open) -> Vec<u8> {
    let mut m = Vec::new();
    for v in o.pos {
        put_i32(&mut m, v);
    }
    put_str(&mut m, o.filter.value());
    m.push(u8::from(o.accepts));
    m
}

/// What the hooks left: the settings to send, then the close the confirm button asked for.
pub(super) fn tick(host: &mut dyn ClientHost) {
    let (send, close) = LATER.with_borrow_mut(std::mem::take);
    for m in send {
        net::send_to_server(host, CHANNEL, &m);
    }
    if close && let Some(menu) = host.local_player().and_then(|p| p.container_menu(&*host)) {
        menu.close(host);
    }
}

fn tr(host: &dyn ClientHost, key: &str, fallback: &str) -> String {
    host.translate(key).unwrap_or_else(|| fallback.to_owned())
}

const TEX: &str = "create:gui/frogport_and_mailbox";
/// `FROGPORT_BG` over `PLAYER_INVENTORY`.
const W: f32 = 220.0;
const H: f32 = 82.0 + 108.0;
/// `addPlayerSlots(38, 108)`.
const INVENTORY: [f32; 2] = [38.0, 108.0];

fn inside(r: [f32; 4], p: [f32; 2]) -> bool {
    p[0] >= r[0] && p[0] < r[0] + r[2] && p[1] >= r[1] && p[1] < r[1] + r[3]
}

/// `PackagePortMenu.addSlots`: the port's 18 at (27, 9), two rows of nine.
fn slot_at(i: usize) -> [f32; 2] {
    [27.0 + (i % 9) as f32 * 18.0, 9.0 + (i / 9) as f32 * 18.0]
}

fn confirm_rect(x: f32, y: f32) -> [f32; 4] {
    [x + W - 33.0, y + 82.0 - 24.0, 18.0, 18.0]
}

fn mode_rect(x: f32, y: f32, send_only: bool) -> [f32; 4] {
    [
        x + 37.0 + if send_only { 18.0 } else { 0.0 },
        y + 82.0 - 24.0,
        18.0,
        18.0,
    ]
}

/// `addressBox`, its text centred (`nameBoxX`).
fn address_rect(x: f32, y: f32, text_width: f32) -> [f32; 4] {
    let wide = W - 20.0;
    let left = x + W / 2.0 - ((text_width.min(wide) + 10.0) / 2.0).floor();
    [left, y - 11.0, wide, 10.0]
}

fn item_key(host: &dyn ClientHost, id: &str) -> Option<crate::platform::ItemKey> {
    crate::platform::Identifier::parse(id)
        .ok()
        .and_then(|i| host.item_key(&i))
}

fn block_item(host: &dyn ClientHost, pos: [i32; 3]) -> Option<crate::platform::ItemKey> {
    let state = host.level(host.dimension())?.block_state(host, pos)?;
    let text = host.block_state_string(state)?;
    item_key(host, text.split('[').next()?)
}

/// `PackagePortScreen.init`: the window and the menu's slots, the port's 18 and the player's
/// inventory where `PackagePortMenu.addSlots` puts them.
fn open_screen(_host: &dyn ClientHost, _open: MenuScreenOpen<'_>) -> Option<MenuScreen> {
    let layout = MenuScreenLayout {
        width: W,
        height: H,
        slots: (0..SLOTS)
            .map(|i| {
                Some(ScreenSlot {
                    position: slot_at(i),
                    no_item_icon: None,
                })
            })
            .collect(),
        inventory_x: INVENTORY[0],
        inventory_y: INVENTORY[1],
        own_labels: true,
        own_background: true,
        ..Default::default()
    };
    Some(
        MenuScreen::new(layout)
            .with_draw(screen_draw)
            .with_tooltip(screen_tooltip),
    )
}

/// `PackagePortScreen.renderBg` and its buttons, under the slots.
fn screen_draw(host: &dyn ClientHost, frame: MenuScreenFrame<'_>, draw: &mut dyn DrawContext) {
    let mouse = frame.pointer.map(|p| p as f32);
    OPEN.with_borrow_mut(|o| {
        let Some(o) = o.as_mut() else {
            return;
        };
        o.origin = frame.origin;
        let [x, y] = frame.origin;
        // The header (the frog's, or the postbox's flag) above the window, then the window.
        let (hy, hh) = if o.frog { (0.0, 17.0) } else { (23.0, 24.0) };
        draw.sprite(TEX, [0.0, hy, 214.0, hh], [x, y - hh, 214.0, hh], None);
        draw.sprite(TEX, [0.0, 47.0, 220.0, 82.0], [x, y, 220.0, 82.0], None);
        // The address, or the block's name while empty, centred, with the pencil.
        let block = block_item(host, o.pos);
        let color = 0xFF3D_3C48;
        o.at = address_rect(x, y, draw.text_width(o.filter.value()));
        let [left, top, wide, _] = o.at;
        o.filter.draw(draw, [left, top, wide], Look(color, false));
        if !o.filter.focused() {
            let mut text = o.filter.value().to_owned();
            if text.is_empty() {
                let stack = block.and_then(|k| crate::platform::ItemStack::new(k, 1));
                text = stack.map_or_else(String::new, |s| crate::glue::item_name(host, &s));
                let at = address_rect(x, y, draw.text_width(&text));
                draw.text(&text, [at[0], top], color, false);
            }
            let w = draw.text_width(&text);
            draw.sprite(
                TEX,
                [230.0, 3.0, 13.0, 13.0],
                [address_rect(x, y, w)[0] + w + 5.0, y - 14.0, 13.0, 13.0],
                None,
            );
        }
        if let Some(k) = block {
            draw.item(k, [x + W + 6.0, y + 82.0 - 56.0], 64.0);
        }
        // The player's inventory below.
        let ix = x + 30.0;
        let iy = y + 8.0 + H - 108.0;
        draw.sprite(
            "create:gui/player_inventory",
            [0.0, 0.0, 176.0, 108.0],
            [ix, iy, 176.0, 108.0],
            None,
        );
        let inv = tr(host, "container.inventory", "Inventory");
        draw.text(&inv, [ix + 8.0, iy + 6.0], 0xFF40_4040, false);
        // Its target, and whether it receives (only with a target).
        let accept = mode_rect(x, y, false);
        let send_only = mode_rect(x, y, true);
        if o.target {
            draw.sprite(
                TEX,
                [26.0, 55.0, 18.0, 18.0],
                [x + 13.0, y + 58.0, 18.0, 18.0],
                None,
            );
            let icon = if o.frog {
                "create:chain_conveyor"
            } else {
                "create:track_station"
            };
            if let Some(k) = item_key(host, icon) {
                draw.item(k, [x + 14.0, y + 59.0], 16.0);
            }
            toggle_button(
                draw,
                accept,
                [16.0, 192.0],
                o.accepts,
                inside(accept, mouse),
            );
            toggle_button(
                draw,
                send_only,
                [0.0, 192.0],
                !o.accepts,
                inside(send_only, mouse),
            );
        }
        let cr = confirm_rect(x, y);
        toggle_button(draw, cr, [0.0, 16.0], false, inside(cr, mouse));
    });
}

/// The buttons' and the address's tooltips. A package's own tooltip is `items::tooltip`'s.
fn screen_tooltip(
    host: &dyn ClientHost,
    frame: MenuScreenFrame<'_>,
    slot: Option<u32>,
    out: &mut Vec<(Text, u32)>,
) {
    if slot.is_some() {
        return;
    }
    let Some((target, named)) = OPEN.with_borrow(|o| {
        let o = o.as_ref()?;
        let at = [frame.at[0] + o.origin[0], frame.at[1] + o.origin[1]];
        Some((o.target, inside(o.at, at)))
    }) else {
        return;
    };
    let colored = |k: &str, f: &str, color| (Text::literal(tr(host, k, f)), color);
    let line = |k: &str, f: &str| colored(k, f, 0xFFFF_FFFF);
    if target && named {
        out.extend([
            colored(
                "create.gui.package_port.catch_packages",
                "Catch packages addressed to...",
                0xFF53_91E1,
            ),
            colored(
                "create.gui.package_port.catch_packages_empty",
                "Leave empty to match non-addressed",
                0xFFAA_AAAA,
            ),
            colored(
                "create.gui.package_port.catch_packages_wildcard",
                "Use * as a text wildcard",
                0xFFAA_AAAA,
            ),
        ]);
    } else if target && inside(mode_rect(0.0, 0.0, false), frame.at) {
        out.push(line(
            "create.gui.package_port.send_and_receive",
            "Send and receive packages",
        ));
    } else if target && inside(mode_rect(0.0, 0.0, true), frame.at) {
        out.push(line(
            "create.gui.package_port.send_only",
            "Only send packages",
        ));
    }
}

fn click(host: &dyn ClientHost) {
    host.play_local_sound(
        &SoundPlay::ui("minecraft:ui.button.click").with_volume(0.25),
        0,
    );
}

/// A press on the address, the mode buttons or confirm is taken here; the slots' are the
/// menu's.
pub(super) fn screen_mouse_pressed(
    host: &dyn ClientHost,
    event: &mut ScreenMouseButtonPressedPreEvent<'_>,
) -> Flow {
    if !ours(event.screen.menu) {
        return Flow::Continue;
    }
    let mouse = event.screen.mouse;
    OPEN.with_borrow_mut(|o| {
        let Some(o) = o.as_mut() else {
            return Flow::Continue;
        };
        let [x, y] = o.origin;
        if inside(o.at, mouse) {
            let shift = event.modifiers & 1 != 0;
            (o.filter).click(host, mouse[0], shift, event.double_click);
            return Flow::Cancel;
        }
        o.filter.blur();
        if inside(confirm_rect(x, y), mouse) {
            click(host);
            LATER.with_borrow_mut(|l| l.1 = true);
            return Flow::Cancel;
        }
        if o.target && inside(mode_rect(x, y, false), mouse) {
            click(host);
            o.accepts = true;
            return Flow::Cancel;
        }
        if o.target && inside(mode_rect(x, y, true), mouse) {
            click(host);
            o.accepts = false;
            return Flow::Cancel;
        }
        Flow::Continue
    })
}

pub(super) fn screen_key_pressed(
    host: &dyn ClientHost,
    event: &mut ScreenKeyPressedPreEvent<'_>,
) -> Flow {
    if !ours(event.screen.menu) || event.key == "key.keyboard.escape" {
        return Flow::Continue;
    }
    let enter = matches!(
        event.key,
        "key.keyboard.enter" | "key.keyboard.keypad.enter"
    );
    let mut flow = Flow::Continue;
    text_boxes(&mut |address| {
        if !address.focused() {
            return;
        }
        flow = Flow::Cancel;
        if enter {
            address.blur();
        } else {
            address.key(host, event.key, event.modifiers);
        }
    });
    flow
}

pub(super) fn screen_char_typed(
    _host: &dyn ClientHost,
    event: &mut ScreenCharTypedPreEvent<'_>,
) -> Flow {
    if !ours(event.screen.menu) {
        return Flow::Continue;
    }
    let c = event.c;
    text_boxes(&mut |address| {
        address.typed(c);
    });
    Flow::Cancel
}

pub(super) fn text_boxes(each: &mut dyn FnMut(&mut TextBox)) {
    OPEN.with_borrow_mut(|o| {
        if let Some(o) = o {
            each(&mut o.filter);
        }
    });
}

/// `removed`: the address and mode go to the server at the next tick.
pub(super) fn screen_closing(_host: &dyn ClientHost, screen: &ScreenView<'_>) {
    if screen.menu != Some(MENU) {
        return;
    }
    if let Some(o) = OPEN.with_borrow_mut(Option::take) {
        LATER.with_borrow_mut(|l| l.0.push(settings(&o)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_a_closed_screen_sends_read_back() {
        let open = Open {
            pos: [1, -2, 3],
            frog: false,
            filter: TextBox::new(ADDRESS_MAX, "ab"),
            at: [0.0; 4],
            accepts: true,
            target: true,
            origin: [0.0, 0.0],
        };
        let wire = settings(&open);
        // Three little-endian ints, a length-prefixed string, the mode.
        assert_eq!(
            wire,
            [
                1, 0, 0, 0, 0xFE, 0xFF, 0xFF, 0xFF, 3, 0, 0, 0, 2, b'a', b'b', 1
            ]
        );
        assert_eq!(
            read_settings(&wire),
            Some(([1, -2, 3], "ab".to_owned(), true))
        );
        assert_eq!(read_settings(&wire[..wire.len() - 1]), None);
    }

    #[test]
    fn a_closed_screen_sends_its_settings_once() {
        use crate::glue::closing::tests::close;
        reset();
        OPEN.set(Some(Open {
            pos: [1, 64, -3],
            frog: true,
            filter: TextBox::new(ADDRESS_MAX, "base"),
            at: [0.0; 4],
            accepts: false,
            target: true,
            origin: [0.0, 0.0],
        }));
        close("minecraft:generic_9x3");
        assert!(LATER.take().0.is_empty());
        close(MENU);
        let (sent, _) = LATER.take();
        let sent: Vec<_> = sent.iter().map(|m| read_settings(m)).collect();
        assert_eq!(sent, [Some(([1, 64, -3], "base".to_owned(), false))]);
        close(MENU);
        assert!(LATER.take().0.is_empty());
    }

    #[test]
    fn the_ports_slots_sit_in_two_rows_of_nine() {
        // `PackagePortMenu.addSlots`: x 27, y 9, 18 apart.
        assert_eq!(slot_at(0), [27.0, 9.0]);
        assert_eq!(slot_at(8), [171.0, 9.0]);
        assert_eq!(slot_at(9), [27.0, 27.0]);
        assert_eq!(slot_at(17), [171.0, 27.0]);
    }
}
