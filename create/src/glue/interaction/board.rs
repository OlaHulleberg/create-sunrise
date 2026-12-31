//! The client's side of value boxes: the use press held on one (`ValueSettingsClient`), the
//! board it opens (`ValueSettingsScreen`), the mouse wheel over a board, and the
//! values the server told.

use super::super::items;
use super::super::kept::Kept;
use super::super::kinetics;
use super::super::net;
use super::super::states;
use super::addon_filters;
use super::addon_settings::{self, DATA_KEY};
use super::values::{self, VALUE_SETTINGS, may_use_value_box, value_box_hit};
use crate::glue::config;
use crate::glue::lang::Shown;
use crate::glue::names::Named as _;
use crate::glue::stock::gauge_client as gauge;
use crate::platform::{
    ClientHost, CrosshairTarget, DrawContext, Flow, Hand, InteractionResult, PlayerRef,
    RightClickBlockEvent,
};
use create_engine::Block as B;
use create_engine::board::{self, Board, Hold, Label, Layout, Settings, Step};
use create_engine::kinetics::Dir;
use std::cell::RefCell;
use std::sync::Arc;

/// A value board open on this client (`ValueSettingsScreen`).
struct OpenBoard {
    pos: [i32; 3],
    board: Board,
    /// An icons board's option names, and their icons' cells in `create:gui/icons`.
    names: &'static [Label],
    icons: &'static [[f32; 2]],
    /// An addon block's scroll value setting, whose board title and formatting are dynamic.
    addon: Option<Arc<addon_settings::Registered>>,
    /// The pick under the cursor: the wheel moves it, as there is no free cursor while playing.
    pick: Settings,
    ticks: u32,
    /// Whether the server told the block's setting (the pick starts on it), and whether the
    /// wheel or the mouse moved the pick: a board that knows neither sends nothing.
    known: bool,
    moved: bool,
    /// A factory gauge's panel (`FactoryPanelBehaviour`, one of four in its block).
    slot: Option<u8>,
    /// The view when the board opened: it stays there while the board is open, as Create's
    /// screen takes the mouse (`compute_camera_angles`), and the mouse moves `cursor` instead.
    frozen: Option<[f32; 2]>,
    /// The board's cursor (`ValueSettingsScreen`'s mouse), in GUI pixels: placed on the pick
    /// when drawn first (None), moved by the mouse's turn, picking the nearest row and column.
    cursor: Option<[f32; 2]>,
    cursor_moved: bool,
    /// The pick last told to what it would set (`newSettingHovered`).
    hovered: Option<Settings>,
}

impl OpenBoard {
    /// The key its setting is kept under.
    fn key(&self) -> &'static str {
        self.addon.as_ref().map_or(DATA_KEY, |entry| entry.key)
    }
}

/// GUI pixels the board's cursor moves for a degree the mouse would turn the view (vanilla's
/// turn at the default sensitivity, `0.15°` a pixel, at a GUI scale of three).
const CURSOR_PER_DEGREE: f32 = 2.2;

/// The use press held on a value box (`ValueSettingsClient.interactHeldPos`,
/// `interactHeldTicks`), and whether the server told its setting yet.
struct Held {
    pos: [i32; 3],
    hold: Hold,
    known: bool,
    /// The key an addon's setting is kept under (`interactHeldBehaviour`), when the box is one's.
    addon: Option<&'static str>,
    /// A factory gauge's panel.
    slot: Option<u8>,
}

thread_local! {
    static HOLD: RefCell<Option<Held>> = const { RefCell::new(None) };
    static BOARD: RefCell<Option<OpenBoard>> = const { RefCell::new(None) };
    /// Values of the value boxes this client has seen set, by block.
    static VALUES: RefCell<Kept<Seen>> = RefCell::new(Kept::default());
}

/// The settings the server told, and of what: another block or another level at its place has its
/// own.
struct Seen {
    /// The one of a block of Create's, or an addon's under `DATA_KEY`.
    value: Option<i32>,
    /// An addon's others, by the keys they are kept under.
    keyed: Vec<(String, i32)>,
    of: Option<Place>,
}

type Place = (crate::platform::DimensionKey, crate::platform::BlockKey);

fn place(host: &dyn ClientHost, pos: [i32; 3]) -> Option<Place> {
    let level = host.level(host.dimension())?;
    Some((level.dimension(), level.block_state(host, pos)?.block()))
}

/// The client left its world.
pub(super) fn reset() {
    HOLD.with_borrow_mut(|h| *h = None);
    BOARD.with_borrow_mut(|b| *b = None);
    VALUES.with_borrow_mut(Kept::clear);
}

/// The value the server last told for the value box at `pos`.
pub(crate) fn seen(host: &dyn ClientHost, pos: [i32; 3]) -> Option<i32> {
    seen_of(host, pos, DATA_KEY)
}

/// [`seen`] for the setting an addon's block keeps under `key`.
pub(crate) fn seen_of(host: &dyn ClientHost, pos: [i32; 3], key: &str) -> Option<i32> {
    VALUES.with_borrow(|m| {
        let seen = m.get(&pos).filter(|seen| seen.of == place(host, pos))?;
        if key == DATA_KEY {
            return seen.value;
        }
        let (_, value) = seen.keyed.iter().find(|(k, _)| k == key)?;
        Some(*value)
    })
}

/// Keeps what the server told of the setting under `key` at `pos`, with the others of the same block.
fn keep_seen(host: &dyn ClientHost, pos: [i32; 3], key: &str, value: i32) {
    let of = place(host, pos);
    VALUES.with_borrow_mut(|m| {
        let known = m.remove(&pos).filter(|seen| seen.of == of);
        let mut seen = known.unwrap_or(Seen {
            value: None,
            keyed: Vec::new(),
            of,
        });
        if key == DATA_KEY {
            seen.value = Some(value);
        } else if let Some((_, v)) = seen.keyed.iter_mut().find(|(k, _)| k == key) {
            *v = value;
        } else {
            seen.keyed.push((key.to_owned(), value));
        }
        let bytes = seen.keyed.iter().map(|(k, _)| k.len() + 32).sum();
        m.insert(pos, seen, bytes);
    });
}

/// Another block entity came at `pos`.
pub(crate) fn forget(pos: [i32; 3]) {
    VALUES.with_borrow_mut(|m| m.remove(&pos));
}

/// Keeps the values of the places `there` says still have a block entity.
pub(crate) fn retain(there: &dyn Fn([i32; 3]) -> bool) {
    VALUES.with_borrow_mut(|m| {
        let gone: Vec<_> = m.keys().copied().filter(|pos| !there(*pos)).collect();
        for pos in gone {
            m.remove(&pos);
        }
    });
}

/// The engine id of the block at `pos` of the level this client shows (0 for any other).
pub(super) fn block_at(host: &dyn ClientHost, pos: [i32; 3]) -> u32 {
    host.level(host.dimension())
        .and_then(|l| l.block_state(host, pos))
        .map_or(0, states::id_or_none)
}

/// A setting the server sent: the value box and an open board or held press show it.
pub(super) fn values_from_server(host: &dyn ClientHost, data: &[u8]) {
    value_from_server(host, DATA_KEY, data);
}

/// [`values_from_server`] for a setting an addon's block keeps under a key of its own.
pub(super) fn values_of_from_server(host: &dyn ClientHost, data: &[u8]) {
    if let Some((key, words)) = values::split_keyed(data) {
        value_from_server(host, key, words);
    }
}

fn value_from_server(host: &dyn ClientHost, key: &str, data: &[u8]) {
    let w: Vec<i32> = data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| i32::from_le_bytes(*b))
        .collect();
    let [x, y, z, v] = w[..] else {
        return;
    };
    if data.len() != 16 {
        return;
    }
    let pos = [x, y, z];
    keep_seen(host, pos, key, v);
    // The setting a held press or an open board waits for (`getValueSettings`).
    HOLD.with_borrow_mut(|h| {
        if let Some(h) = h
            .as_mut()
            .filter(|h| h.pos == pos && h.addon.unwrap_or(DATA_KEY) == key)
        {
            h.known = true;
        }
    });
    BOARD.with_borrow_mut(|b| {
        if let Some(open) = b.as_mut().filter(|o| o.pos == pos && o.key() == key) {
            if !open.moved {
                open.pick = match &open.addon {
                    Some(entry) => entry.pick(v),
                    None => board_pick(open.board, v),
                };
            }
            open.known = true;
        }
    });
}

/// The value box under the crosshair, when the player may use it: its block and its hover tip
/// (its board's title and "Click and hold to edit"; a filter or frequency slot's own lines).
pub(super) fn hovered_box(host: &dyn ClientHost) -> Option<([i32; 3], Vec<String>)> {
    let Some(CrosshairTarget::Block { pos, hit, .. }) = host.crosshair_target() else {
        return None;
    };
    let pos = [pos.x, pos.y, pos.z];
    let player = host.local_player()?;
    if !may_use_value_box(host, player) {
        return None;
    }
    let lang = &Shown(host);
    let hint = || board::HOLD_TO_EDIT.text(lang);
    if let Some(box_) =
        addon_settings::client_box_under(host, pos, hit.face, hit.point, holds_wrench(host, player))
    {
        return Some((pos, vec![box_.entry.title(host), hint()]));
    }
    if let Some(slot) = super::filter_slots::looked_at(host) {
        return Some((slot.pos, slot.tip));
    }
    if let Some(slot) = crate::glue::redstone::client::looked_at(host) {
        return Some((pos, slot.tip(host)));
    }
    if !hits_value_box(host, pos, hit.face, hit.point) {
        return None;
    }
    Some((
        pos,
        vec![
            board_of(host, pos, None, false)?.board.title.text(lang),
            hint(),
        ],
    ))
}

/// The amount board's top value when the hit lands on a filter slot that shows one (a brass
/// funnel's or smart chute's, `acceptsValueSettings`) and the main hand holds no wrench or arm
/// (their use is the block's).
fn filter_board_hit(
    host: &dyn ClientHost,
    pos: [i32; 3],
    face: [i32; 3],
    point: [f64; 3],
) -> Option<i32> {
    use crate::glue::logistics::amount;
    use crate::glue::stock::shop;
    // An addon's slot opens its board whatever the hand holds, as Create's do on Java
    // (`bypassesInput`).
    if addon_filters::is_client_slot(host, pos) {
        return addon_filters::client_hit(host, pos, face, point)
            .filter(|hit| *hit)
            .and_then(|_| addon_filters::client_shown(host, pos));
    }
    let player = host.local_player()?;
    let bypass = items::held(host, player, Hand::Main).is_some_and(|s| {
        let name = s.item().name(host);
        name == "create:mechanical_arm" || items::is_wrench_id(&name)
    });
    if bypass {
        return None;
    }
    // A shop's price tag (`TableClothFilteringBehaviour`), once it has a price.
    let local = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]));
    if shop::client_price_hit(host, pos, local) {
        let (_, priced) = shop::client_price_tag(host, pos)?;
        return priced.then_some(board::TABLE_CLOTH.max);
    }
    if !amount::client_filter_slot_hit(host, pos, face, point) {
        return None;
    }
    amount::client_shown(host, pos)
}

/// A value box to outline: its block, the side it is on, its centre in the block, its scale and how
/// many degrees it is turned about the vertical axis.
pub(super) struct Slot {
    pub(super) pos: [i32; 3],
    pub(super) side: Dir,
    pub(super) at: [f64; 3],
    pub(super) scale: f32,
    pub(super) turn: f32,
}

/// The value box under the crosshair, for its outline (`ScrollValueRenderer.tick`'s highlighted
/// box).
pub(super) fn hovered_slot(host: &dyn ClientHost) -> Option<Slot> {
    let Some(CrosshairTarget::Block { pos, hit, .. }) = host.crosshair_target() else {
        return None;
    };
    let pos = [pos.x, pos.y, pos.z];
    let side = Dir::from_offset(hit.face)?;
    let player = host.local_player()?;
    if !may_use_value_box(host, player) {
        return None;
    }
    let wrench = holds_wrench(host, player);
    if let Some(box_) = addon_settings::client_box_under(host, pos, hit.face, hit.point, wrench) {
        return Some(Slot {
            pos,
            side: box_.side,
            at: box_.slot,
            scale: box_.scale,
            turn: box_.turn,
        });
    }
    if !hits_value_box(host, pos, hit.face, hit.point) {
        return None;
    }
    // Read before borrowing the table: `client_active` borrows it itself.
    let active = values::client_active(host, pos);
    let slot = super::super::client_table(host, |t| {
        super::values::value_box_slot(
            t,
            |p| block_at(host, p),
            crate::glue::logistics::client::ejector_charged,
            pos,
            side,
            active,
        )
    })
    .flatten()?;
    Some(Slot {
        pos,
        side,
        at: slot,
        scale: 0.5,
        turn: 0.0,
    })
}

/// Whether the hit `hit` on the block at `pos` lands on its active value box.
fn hits_value_box(host: &dyn ClientHost, pos: [i32; 3], face: [i32; 3], point: [f64; 3]) -> bool {
    let Some(side) = Dir::from_offset(face) else {
        return false;
    };
    let local = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]));
    let wrench = host.local_player().is_some_and(|p| holds_wrench(host, p));
    // Read before borrowing the table: `client_active` borrows it itself.
    let active = values::client_active(host, pos);
    super::super::client_table(host, |t| {
        super::values::wrench_fits(t, block_at(host, pos), wrench)
            && value_box_hit(
                t,
                |p| block_at(host, p),
                crate::glue::logistics::client::ejector_charged,
                pos,
                side,
                active,
                local,
            )
    }) == Some(true)
}

/// A press on the value box of the block at `pos` begins (`startInteractionWith`), and the server is
/// asked for the setting its board starts on. `addon`: the key of the addon's setting it is on.
fn hold_box(host: &mut dyn ClientHost, pos: [i32; 3], addon: Option<&'static str>) {
    let idle = HOLD.with_borrow(Option::is_none) && BOARD.with_borrow(Option::is_none);
    if idle {
        HOLD.with_borrow_mut(|h| {
            *h = Some(Held {
                pos,
                hold: Hold::default(),
                known: false,
                addon,
                slot: None,
            })
        });
        net::send_to_server(host, VALUE_SETTINGS, &values::encode(&pos));
    }
}

/// Whether a press on a value box is held.
#[cfg(test)]
pub(super) fn holds() -> bool {
    HOLD.with_borrow(Option::is_some)
}

/// A right click on a block, on the client: `ValueSettingsInputHandler.onBlockActivated`
/// (`startInteractionWith`, and the server asked for the setting the board starts on).
pub(super) fn right_click(host: &mut dyn ClientHost, event: &mut RightClickBlockEvent<'_>) -> Flow {
    let click = event.click;
    let Some(player) = host.player(click.player) else {
        return Flow::Continue;
    };
    if may_use_value_box(&*host, player)
        && let Some(box_) = addon_settings::client_box_under(
            &*host,
            click.pos,
            click.hit.face,
            click.hit.point,
            holds_wrench(&*host, player),
        )
    {
        hold_box(host, click.pos, Some(box_.entry.key));
        *event.cancellation_result = InteractionResult::Success;
        return Flow::Cancel;
    }
    // An addon's filter slot: held for its amount board while that shows, else the server sets the
    // filter at once.
    if may_use_value_box(&*host, player)
        && addon_filters::client_hit(&*host, click.pos, click.hit.face, click.hit.point)
            == Some(true)
    {
        if addon_filters::client_shown(&*host, click.pos).is_some() {
            hold_box(host, click.pos, None);
        }
        *event.cancellation_result = InteractionResult::Success;
        return Flow::Cancel;
    }
    let Some(block) = crate::glue::redstone::client_block_of(&*host, click.pos) else {
        return Flow::Continue;
    };
    // A factory gauge's panel: one with an item holds for its board (the server takes the
    // click of one without, `onShortInteract`).
    if block == B::FactoryGauge
        && may_use_value_box(&*host, player)
        && let Some((slot, set)) = gauge::hit(&*host, click.pos, click.hit.point)
    {
        let idle = HOLD.with_borrow(Option::is_none) && BOARD.with_borrow(Option::is_none);
        if set && idle && click.hand == Hand::Main {
            HOLD.with_borrow_mut(|h| {
                *h = Some(Held {
                    pos: click.pos,
                    hold: Hold::default(),
                    known: true,
                    addon: None,
                    slot: Some(slot),
                })
            });
        }
        *event.cancellation_result = InteractionResult::Success;
        return Flow::Cancel;
    }
    if may_use_value_box(&*host, player)
        && (hits_value_box(&*host, click.pos, click.hit.face, click.hit.point)
            || filter_board_hit(&*host, click.pos, click.hit.face, click.hit.point).is_some())
    {
        hold_box(host, click.pos, None);
        *event.cancellation_result = InteractionResult::Success;
        return Flow::Cancel;
    }
    Flow::Continue
}

/// The use key while a press on a value box is held or its board is open: taken, with no
/// swing, so the held item is not used and nothing else is clicked (Create's board is a screen,
/// which takes the input while open, and `onBlockActivated` cancels the clicks on the box before
/// it opens).
pub(super) fn interaction_key(
    event: &mut crate::platform::InteractionKeyMappingTriggeredEvent,
) -> Flow {
    let busy = HOLD.with_borrow(Option::is_some) || BOARD.with_borrow(Option::is_some);
    if event.key != crate::platform::InteractionKey::Use || !busy {
        return Flow::Continue;
    }
    event.swing_hand = false;
    Flow::Cancel
}

/// The titles of the linear chassis' range board and of the radial chassis' radius board.
const CHASSIS: Label = Label::Key("contraptions.chassis.range");
const RADIAL_CHASSIS: Label = Label::Key("contraptions.chassis.radius");

fn is_chassis(b: Board) -> bool {
    b.title == CHASSIS || b.title == RADIAL_CHASSIS
}

/// A board's pick for the block's setting `v` (`getValueSettings`): a motor's speed, an option.
fn board_pick(b: Board, v: i32) -> Settings {
    if is_chassis(b) {
        board::chassis_settings(v)
    } else if b.icons || b == board::EJECTOR || b == board::TABLE_CLOTH {
        Settings { row: 0, value: v }
    } else if b.title == board::FILTER_TITLE {
        board::filter_settings(v)
    } else if b == board::DIODE {
        board::diode_settings(v)
    } else {
        board::kinetic_settings(v)
    }
}

/// The board of the value box at `pos` (`createBoard`), starting on the block's setting when the
/// server told it (`known`), else on what this client sees: the creative motor's speed and a
/// brass tunnel's mode (a chassis' range board opens with the wrench only).
/// `addon`: the key of the addon's setting the box is of, if it is one's.
fn board_of(
    host: &dyn ClientHost,
    pos: [i32; 3],
    addon: Option<&str>,
    known: bool,
) -> Option<OpenBoard> {
    if let Some(key) = addon {
        // On what the server last sent, ahead of the client's copy of the block entity's data.
        let (entry, value) = addon_settings::board_entry(host, pos, key)?;
        let b = entry.board();
        let pick = entry.pick(value);
        return Some(OpenBoard {
            pos,
            board: b,
            names: &[],
            icons: &[],
            addon: Some(entry),
            pick,
            ticks: 0,
            known,
            moved: false,
            slot: None,
            frozen: None,
            cursor: None,
            cursor_moved: false,
            hovered: None,
        });
    }
    if addon_filters::is_client_slot(host, pos) {
        // Its amount comes with the block entity's data, which every change sends.
        let (pick, max) = addon_filters::client_board(host, pos)?;
        return Some(OpenBoard {
            pos,
            board: board::filter(max),
            names: &[],
            icons: &[],
            addon: None,
            pick,
            ticks: 0,
            known,
            moved: false,
            slot: None,
            frozen: None,
            cursor: None,
            cursor_moved: false,
            hovered: None,
        });
    }
    let state = block_at(host, pos);
    let (block, facing) =
        super::super::client_table(host, |t| t.get(state).map(|(b, i)| (b, i.facing))).flatten()?;
    let seen = seen(host, pos);
    let chassis = |title| board::chassis(title, config::told().max_chassis_range);
    let (b, names) = match block {
        B::CreativeMotor => (board::MOTOR, &[][..]),
        B::RotationSpeedController => (board::CONTROLLER, &[][..]),
        B::PulseRepeater | B::PulseExtender | B::PulseTimer => (board::DIODE, &[][..]),
        b if create_engine::dye::is_valve_handle(b) => (board::VALVE_HANDLE, &[][..]),
        B::WeightedEjector => (board::EJECTOR, &[][..]),
        // `ChassisScrollValueBehaviour.createBoard` (`contraptions.chassis.range`, a radial
        // chassis' `radius`), ranges 1 to `maxChassisRange`.
        B::LinearChassis | B::SecondaryLinearChassis => (chassis(CHASSIS), &[][..]),
        B::RadialChassis => (chassis(RADIAL_CHASSIS), &[][..]),
        b if crate::glue::stock::shop::is_cloth(b) => (board::TABLE_CLOTH, &[][..]),
        // `FilteringBehaviour.createBoard`, up to the filter's stack size.
        B::BrassFunnel | B::BrassBeltFunnel | B::SmartChute => {
            let max = crate::glue::logistics::amount::client_shown(host, pos)?;
            (board::filter(max), &[][..])
        }
        // `ScrollOptionBehaviour`s: a brass tunnel's `selectionMode`
        // (`logistics.when_multiple_outputs_available`), an arm's, the contraption blocks' modes.
        _ => {
            let (title, names) = values::option_names(block)?;
            (board::options(title, names.len() as i32), names)
        }
    };
    let setting = match (block, seen.filter(|_| known)) {
        (_, Some(v)) => v,
        (B::CreativeMotor, None) => {
            // The speed the network turns it at (`getTheoreticalSpeed`, an overstressed
            // network's too).
            let speed = host
                .level(host.dimension())
                .map_or(0.0, |l| kinetics::shown_theory(host, l, pos).0);
            facing.map_or(speed, |f| {
                create_engine::kinetics::convert_to_direction(speed, f)
            }) as i32
        }
        // `SpeedControllerBlockEntity.DEFAULT_SPEED` until the server tells its target.
        (B::RotationSpeedController, None) => seen.unwrap_or(16),
        // The angle its block entity's data brought (`angleInput`).
        (b, None) if create_engine::dye::is_valve_handle(b) => seen.unwrap_or_else(|| {
            host.level(host.dimension())
                .and_then(|l| host.block_entity(l, pos))
                .and_then(|e| e.data(host))
                .map_or(create_engine::valve::DEFAULT_ANGLE, |d| {
                    super::super::sources::handles::valve_angle(&d)
                })
        }),
        // Round robin and any stack size, until the server says.
        (B::MechanicalArm | B::WeightedEjector, None) => 0,
        // Up to a stack until the server says.
        (b, None) if crate::glue::stock::shop::is_cloth(b) => {
            crate::glue::stock::shop::client_price_count(host, pos).unwrap_or(1)
        }
        (B::BrassFunnel | B::BrassBeltFunnel | B::SmartChute, None) => {
            board::FilterAmount::default().word(b.max)
        }
        (_, None) => seen.unwrap_or_else(|| {
            create_engine::world::diode_kind(block).map_or(0, |k| k.default_delay())
        }),
    };
    Some(OpenBoard {
        pos,
        board: b,
        names,
        icons: values::option_icons(block),
        addon: None,
        pick: board_pick(b, setting),
        ticks: 0,
        known,
        moved: false,
        slot: None,
        frozen: None,
        cursor: None,
        cursor_moved: false,
        hovered: None,
    })
}

/// While a board is open the camera keeps the view it opened on (`compute_camera_angles`).
pub(super) fn camera_angles(event: &mut crate::platform::ComputeCameraAnglesEvent) {
    if let Some([yaw, pitch]) = BOARD.with_borrow(|b| b.as_ref().and_then(|o| o.frozen)) {
        event.yaw = yaw;
        event.pitch = pitch;
    }
}

/// The mouse on an open board (`ValueSettingsScreen`'s cursor): the player's turn since the
/// last tick moves the board's cursor, and the view goes back to where it was.
fn track_mouse(host: &mut dyn ClientHost) {
    let Some(player) = host.local_player() else {
        return;
    };
    let Some([yaw, pitch]) = player.entity().rotation(&*host) else {
        return;
    };
    let frozen = BOARD.with_borrow_mut(|b| {
        let open = b.as_mut()?;
        let [fy, fp] = *open.frozen.get_or_insert([yaw, pitch]);
        let (dx, dy) = (yaw - fy, pitch - fp);
        if (dx != 0.0 || dy != 0.0)
            && let Some(c) = open.cursor.as_mut()
        {
            c[0] += dx * CURSOR_PER_DEGREE;
            c[1] += dy * CURSOR_PER_DEGREE;
            open.cursor_moved = true;
        }
        Some([fy, fp])
    });
    if let Some([fy, fp]) = frozen
        && (fy != yaw || fp != pitch)
    {
        let _ = host.set_local_rotation(fy, fp);
    }
}

/// The block under the crosshair when the hit lands on its active value box: of an addon's settings,
/// on the box of the one kept under `addon`.
fn aimed_value_box(host: &dyn ClientHost, addon: Option<&str>) -> Option<[i32; 3]> {
    let Some(CrosshairTarget::Block { pos, hit, .. }) = host.crosshair_target() else {
        return None;
    };
    let pos = [pos.x, pos.y, pos.z];
    let wrench = host.local_player().is_some_and(|p| holds_wrench(host, p));
    let hit = match addon {
        Some(key) => addon_settings::client_hits_key(host, pos, hit.face, hit.point, wrench, key),
        None => {
            hits_value_box(host, pos, hit.face, hit.point)
                || filter_board_hit(host, pos, hit.face, hit.point).is_some()
        }
    };
    hit.then_some(pos)
}

/// Whether the vanilla mapping `name` is held.
fn mapping_down(host: &dyn ClientHost, name: &str) -> bool {
    crate::glue::keys::down(host, name)
}

/// Whether the client's player holds the wrench in the main hand.
pub(super) fn holds_wrench(host: &dyn ClientHost, player: PlayerRef) -> bool {
    items::is_wrench_stack(host, items::held(host, player, Hand::Main).as_ref())
}

/// `ValueSettingsClient.tick` and the board's release (`ValueSettingsScreen.saveAndClose`): a
/// hold goes on while the player may interact and aims at its box; on its sixth tick the board
/// opens. Letting go of use sends the pick.
pub(super) fn tick(host: &mut dyn ClientHost) {
    // Hot: nothing runs while no press is held and no board is open.
    if HOLD.with_borrow(Option::is_none) && BOARD.with_borrow(Option::is_none) {
        return;
    }
    let down = mapping_down(&*host, "key.use");
    if down && BOARD.with_borrow(Option::is_some) {
        track_mouse(host);
    }
    let released = BOARD.with_borrow_mut(|b| {
        let open = b.as_mut()?;
        open.ticks += 1;
        if down { None } else { b.take() }
    });
    if let Some(open) = released {
        // Never a guess: unmoved and with no answer from the server, nothing changes.
        if !open.known && !open.moved {
            return;
        }
        if let Some(slot) = open.slot {
            gauge::send_amount(host, open.pos, slot, open.pick.row, open.pick.value);
            return;
        }
        let [x, y, z] = open.pos;
        let ctrl = i32::from(crate::glue::keys::ctrl(&*host));
        let words = [x, y, z, open.pick.row, open.pick.value, ctrl];
        values::send_settings(host, open.key(), &words);
        return;
    }
    if BOARD.with_borrow(Option::is_some) {
        tell_hovered(host);
        return;
    }
    let player = host.local_player();
    let (gauge_slot, addon) =
        HOLD.with_borrow(|h| h.as_ref().map_or((None, None), |h| (h.slot, h.addon)));
    let aimed = match player {
        Some(p) if may_use_value_box(&*host, p) => match gauge_slot {
            // The same panel still under the crosshair.
            Some(slot) => match host.crosshair_target() {
                Some(CrosshairTarget::Block { pos, hit, .. }) => {
                    let pos = [pos.x, pos.y, pos.z];
                    (gauge::hit(&*host, pos, hit.point).map(|h| h.0) == Some(slot)).then_some(pos)
                }
                _ => None,
            },
            None => aimed_value_box(&*host, addon),
        },
        _ => None,
    };
    // `cancelInteraction` when the player may no longer interact or looks off the box.
    let step = HOLD.with_borrow_mut(|h| {
        let held = h.as_mut().filter(|held| Some(held.pos) == aimed)?;
        Some((held.pos, held.known, held.hold.tick(down)))
    });
    match step {
        Some((_, _, Step::Wait)) => {}
        Some((pos, known, Step::Open)) => {
            HOLD.with_borrow_mut(|h| *h = None);
            if let Some(slot) = gauge_slot {
                // `FactoryPanelBehaviour.createBoard`, on its `getValueSettings`.
                let (row, value) = gauge::board_pick(&*host, pos, slot);
                let open = OpenBoard {
                    pos,
                    board: board::FACTORY,
                    names: &[],
                    icons: &[],
                    addon: None,
                    pick: Settings { row, value },
                    ticks: 0,
                    known: true,
                    moved: false,
                    slot: Some(slot),
                    frozen: None,
                    cursor: None,
                    cursor_moved: false,
                    hovered: None,
                };
                BOARD.with_borrow_mut(|b| *b = Some(open));
            } else if let Some(open) = board_of(&*host, pos, addon, known) {
                BOARD.with_borrow_mut(|b| *b = Some(open));
            }
        }
        // A short click: `onShortInteract` on the server (`ValueSettingsPacket` with its hand:
        // whether it holds a wrench).
        Some((pos, _, Step::Short)) => {
            HOLD.with_borrow_mut(|h| *h = None);
            let wrench = player.is_some_and(|p| holds_wrench(&*host, p));
            if let Some(slot) = gauge_slot {
                gauge::short_click(host, pos, slot, wrench);
                return;
            }
            let words = [pos[0], pos[1], pos[2], i32::from(wrench)];
            values::send_settings(host, addon.unwrap_or(DATA_KEY), &words);
        }
        // The press is off the box.
        None => HOLD.with_borrow_mut(|h| *h = None),
    }
}

/// Whether a value board is open.
pub(crate) fn is_open() -> bool {
    BOARD.with_borrow(Option::is_some)
}

/// The cursor moved on the board (`ValueSettingsScreen.renderWindow`): its tick is heard and the
/// wrench's gear turns, and a chassis is told (`onHover`), for each pick once its setting is known.
fn tell_hovered(host: &dyn ClientHost) {
    let hovered = BOARD.with_borrow_mut(|b| {
        let open = b.as_mut()?;
        if !(open.known || open.moved) || open.hovered == Some(open.pick) {
            return None;
        }
        let last = open.hovered.replace(open.pick).map_or(-1, |s| s.value);
        Some((open.pos, open.board, last, open.pick.value))
    });
    let Some((pos, board, last, value)) = hovered else {
        return;
    };
    crate::glue::items::gadget_gui::scroll_sound(host, board.pitch(value));
    crate::glue::items::spinning::scrolled(last, value);
    if is_chassis(board) {
        crate::glue::contraptions::chassis::setting_hovered(host, pos, value);
    }
}

/// The mouse wheel on the client: an open board takes it (`ValueSettingsScreen.mouseScrolled`:
/// a column a step, a milestone with sneak held); over a block it scrolls the hotbar.
pub(super) fn wheel(host: &mut dyn ClientHost, steps: i32) -> Flow {
    if BOARD.with_borrow(Option::is_some) {
        if steps != 0 {
            let shift = mapping_down(&*host, "key.sneak");
            BOARD.with_borrow_mut(|b| {
                if let Some(open) = b.as_mut()
                    && let Some(column) = open.board.scrolled(open.pick, steps > 0, shift)
                {
                    open.pick.value = column;
                    open.moved = true;
                    // `setCursor(getCoordinateOfValue(..))`: the cursor follows.
                    open.cursor = None;
                }
            });
        }
        return Flow::Cancel;
    }
    // Create 6 edits values on the board only: the wheel over a block scrolls the hotbar.
    Flow::Continue
}

/// An opaque colour of `rgb`.
fn opaque(rgb: u32) -> u32 {
    0xFF00_0000 | rgb
}

/// `AllGuiTextures.VALUE_SETTINGS_*` and `BRASS_FRAME_*`.
const TEX: &str = "create:gui/value_settings";

/// `UIRenderHelper.drawStretched`: texture part `src` stretched over `rect`.
fn stretched(draw: &mut dyn DrawContext, src: [f32; 4], rect: [f32; 4]) {
    draw.sprite(TEX, src, rect, None);
}

/// `UIRenderHelper.drawCropped` (and `AllGuiTextures.render`): the top left `w`x`h` of the
/// texture part at `src` drawn at `at`.
fn cropped(draw: &mut dyn DrawContext, src: [f32; 2], at: [f32; 2], w: f32, h: f32) {
    draw.sprite(TEX, [src[0], src[1], w, h], [at[0], at[1], w, h], None);
}

/// `ValueSettingsScreen.renderBrassFrame`.
fn brass_frame(draw: &mut dyn DrawContext, x: f32, y: f32, w: f32, h: f32) {
    cropped(draw, [65.0, 9.0], [x, y], 4.0, 4.0);
    cropped(draw, [70.0, 9.0], [x + w - 4.0, y], 4.0, 4.0);
    cropped(draw, [65.0, 19.0], [x, y + h - 4.0], 4.0, 4.0);
    cropped(draw, [70.0, 19.0], [x + w - 4.0, y + h - 4.0], 4.0, 4.0);
    if h > 8.0 {
        stretched(draw, [65.0, 14.0, 3.0, 4.0], [x, y + 4.0, 3.0, h - 8.0]);
        stretched(
            draw,
            [71.0, 14.0, 3.0, 4.0],
            [x + w - 3.0, y + 4.0, 3.0, h - 8.0],
        );
    }
    if w > 8.0 {
        // The sheet is 256 wide; Java's texture starts again past its edge.
        let mut from = 0.0;
        while from < w - 8.0 {
            let part = (w - 8.0 - from).min(256.0);
            cropped(draw, [0.0, 24.0], [x + 4.0 + from, y], part, 3.0);
            cropped(draw, [0.0, 27.0], [x + 4.0 + from, y + h - 3.0], part, 3.0);
            from += part;
        }
    }
}

/// `ValueSettingsScreen.renderWindow`. Whether a board is open.
pub(super) fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext) -> bool {
    let Some((b, names, icons, ticks, addon)) = BOARD.with_borrow(|b| {
        b.as_ref()
            .map(|o| (o.board, o.names, o.icons, o.ticks, o.addon.clone()))
    }) else {
        return false;
    };
    let [width, height] = draw.size();
    let tw = |draw: &dyn DrawContext, s: &str| draw.text_width(s) as i32;
    let lang = &Shown(host);
    let row_names: Vec<String> = match addon.as_ref().and_then(|entry| entry.row(host)) {
        Some(row) => vec![row],
        None => b.rows.iter().map(|r| r.text(lang)).collect(),
    };
    let label = row_names.iter().map(|r| tw(draw, r)).max().unwrap_or(0);
    let l = Layout::new(b, label, [width as i32, height as i32]);
    // The cursor starts on the pick; once the mouse moves it, the pick is the nearest row and
    // column to it (`getClosestCoordinate`, milestones only with shift held).
    let shift = mapping_down(host, "key.sneak");
    let pick = BOARD.with_borrow_mut(|o| {
        let open = o.as_mut()?;
        match open.cursor {
            None => open.cursor = Some(l.coordinate(open.pick.row, open.pick.value)),
            Some(c) if open.cursor_moved => {
                let closest = l.closest([c[0] as i32, c[1] as i32], shift);
                // Kept within the board, so moving back comes back at once.
                let last = b.rows.len() as i32 - 1;
                let [x0, y0] = l.coordinate(0, 0);
                let [x1, y1] = l.coordinate(last.max(0), b.max);
                open.cursor = Some([
                    c[0].clamp(x0 - 4.0, x1 + 4.0),
                    c[1].clamp(y0 - 6.0, y1 + 6.0),
                ]);
                if closest != open.pick {
                    open.pick = closest;
                    open.moved = true;
                }
                open.cursor_moved = false;
            }
            Some(_) => {}
        }
        Some(open.pick)
    });
    let Some(pick) = pick else {
        return false;
    };
    let key = crate::glue::keys::label(host, "key.use")
        .map(|label| host.text_string(&label))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Use".to_owned());
    let tip = board::release_to_confirm(&key, lang);
    let text = |s: Settings| {
        if let Some(entry) = &addon {
            entry.shown(host, s)
        } else if b.icons {
            names
                .get(s.value.clamp(0, names.len() as i32 - 1) as usize)
                .map(|name| name.text(lang))
                .unwrap_or_default()
        } else if b == board::EJECTOR {
            board::ejector_text(s)
        } else if is_chassis(b) {
            board::chassis_text(s)
        } else if b == board::FACTORY {
            board::factory_text(s, lang)
        } else if b.title == board::FILTER_TITLE {
            board::filter_text(s, b.max, lang)
        } else if b == board::DIODE {
            board::diode_text(s)
        } else if b == board::VALVE_HANDLE {
            board::valve_text(s)
        } else {
            board::kinetic_text(s)
        }
    };
    // An addon board's title is its setting's label (`Registered::title`).
    let title = match &addon {
        Some(entry) => entry.title(host),
        None => b.title.text(lang),
    };
    let title = title.as_str();
    let mut fattest = tw(draw, &tip).max(tw(draw, title));
    if b.icons {
        for value in 0..=b.max {
            fattest = fattest.max(tw(draw, &text(Settings { row: 0, value })));
        }
    }
    let f = |v: i32| v as f32;
    let centred = |draw: &dyn DrawContext, text: &str, x: i32| f(x - tw(draw, text) / 2);
    let open = ticks as f32;
    draw.fill([0.0, 0.0, width, height], board::shade(open));
    let fr = l.frame(fattest, open);
    // The background, and its top edge a pixel narrower each side. (Create's bottom edge passes
    // its width and height in the wrong places and draws nothing.)
    const OUTER_BG: [f32; 4] = [80.0, 9.0, 1.0, 1.0];
    stretched(
        draw,
        OUTER_BG,
        [f(fr.x), f(fr.y), f(fr.width), f(fr.height)],
    );
    stretched(
        draw,
        OUTER_BG,
        [f(fr.x + 1), f(fr.y - 1), f(fr.width - 2), 1.0],
    );
    if fr.text {
        let at = [centred(draw, title, fr.text_x), f(fr.title_y)];
        draw.text(title, at, opaque(0xDD_DDDD), false);
        let at = [centred(draw, &tip, fr.text_x), f(fr.tip_y)];
        draw.text(&tip, at, opaque(0xDD_DDDD), false);
    }
    let rows = b.rows.len() as i32;
    brass_frame(
        draw,
        f(l.left + l.label + 14),
        f(l.top - 3),
        f(b.bar_width() + 8),
        f(rows * 11 + 5),
    );
    stretched(
        draw,
        [75.0, 9.0, 1.0, 1.0],
        [
            f(l.left + l.label + 17),
            f(l.top),
            f(b.bar_width() + 2),
            f(rows * 11 - 1),
        ],
    );
    for (i, row) in row_names.iter().enumerate() {
        let y = l.top + i as i32 * 11;
        if !b.icons {
            cropped(
                draw,
                [0.0, 31.0],
                [f(l.left - 4), f(y)],
                f(l.label + 8),
                11.0,
            );
            let mut w = 0;
            while w < b.bar_width() {
                let part = 248.min(b.bar_width() - w);
                cropped(draw, [7.0, 0.0], [f(l.bar_x() + w), f(y + 1)], f(part), 8.0);
                w += 248;
            }
            draw.text(row, [f(l.left), f(y + 1)], opaque(0x44_2000), false);
        }
        for x in l.milestones() {
            if b.icons {
                cropped(draw, [75.0, 14.0], [f(x), f(y + 1)], 13.0, 8.0);
            } else {
                cropped(draw, [0.0, 0.0], [f(x), f(y + 1)], 7.0, 8.0);
            }
        }
    }
    if !b.icons {
        brass_frame(
            draw,
            f(l.left - 7),
            f(l.top - 3),
            f(l.label + 14),
            f(rows * 11 + 5),
        );
    }
    if ticks < 1 {
        return true;
    }
    let label = text(pick);
    let icon = b
        .icons
        .then(|| match &addon {
            Some(entry) => entry.icon(pick.value),
            None => icons.get(pick.value.max(0) as usize).copied(),
        })
        .flatten();
    let width = if icon.is_some() { 16 } else { tw(draw, &label) };
    let [x, y, w] = Layout::cursor(l.coordinate(pick.row, pick.value), width);
    if let Some(icon) = icon {
        cropped(draw, [0.0, 44.0], [f(x - 2), f(y - 3)], 22.0, 20.0);
        // The icon in the cursor's brown (`setShaderColor(0.265625, 0.125, 0, 1)`).
        draw.sprite(
            "create:gui/icons",
            [icon[0], icon[1], 16.0, 16.0],
            [f(x + 1), f(y - 1), 16.0, 16.0],
            Some(0xFF44_2000),
        );
        if fr.text {
            let at = [centred(draw, &label, fr.text_x), f(fr.option_y)];
            draw.text(&label, at, opaque(0xFB_DC7D), false);
        }
        return true;
    }
    cropped(draw, [0.0, 9.0], [f(x - 3), f(y)], 3.0, 14.0);
    cropped(draw, [4.0, 9.0], [f(x), f(y)], f(w), 14.0);
    cropped(draw, [61.0, 9.0], [f(x + w), f(y)], 3.0, 14.0);
    draw.text(&label, [f(x + 2), f(y + 3)], opaque(0x44_2000), false);
    true
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::glue::interaction::addon_settings::{self, ScrollValueSpec};
    use crate::glue::interaction::hud::tests::TestClient;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::BlockHit;
    use crate::platform::{BlockEntityTypeKey, BlockPos, BlockState, Compound, Tag};
    use std::sync::OnceLock;

    /// The icons and texts drawn, and the tooltips' boxes.
    #[derive(Default)]
    pub(in crate::glue::interaction) struct Drawn {
        icons: Vec<[f32; 4]>,
        texts: Vec<String>,
        pub(in crate::glue::interaction) boxes: usize,
    }

    impl DrawContext for Drawn {
        fn size(&self) -> [f32; 2] {
            [427.0, 240.0]
        }
        fn fill(&mut self, _: [f32; 4], _: u32) {}
        fn fill_gradient(&mut self, _: [f32; 4], _: u32, _: u32) {
            self.boxes += 1;
        }
        fn item(&mut self, _: crate::platform::ItemKey, _: [f32; 2], _: f32) -> bool {
            true
        }
        fn sprite(&mut self, name: &str, src: [f32; 4], _: [f32; 4], _: Option<u32>) -> bool {
            if name == "create:gui/icons" {
                self.icons.push(src);
            }
            true
        }
        fn text(&mut self, text: &str, _: [f32; 2], _: u32, _: bool) {
            self.texts.push(text.to_owned());
        }
        fn text_width(&self, text: &str) -> f32 {
            6.0 * text.len() as f32
        }
    }

    fn hash(v: i32) -> String {
        format!("#{v}")
    }

    /// `ValueSettingsScreen.renderWindow`: each new value under the cursor ticks and turns the
    /// wrench's gear.
    #[test]
    fn a_board_s_cursor_ticks_and_turns_the_wrench_s_gear() {
        isolated_assembly(
            "glue::interaction::board::tests::a_board_s_cursor_ticks_and_turns_the_wrench_s_gear",
            || {
                use crate::glue::items::spinning::gear_after;
                let (s, _world) = TestServer::with_extra_states(&[], &[], |_| {});
                let at = |value, known| {
                    let pick = Settings { row: 0, value };
                    BOARD.with_borrow_mut(|b| {
                        let hovered = b.as_ref().and_then(|o| o.hovered);
                        *b = Some(OpenBoard {
                            pos: [0; 3],
                            board: board::MOTOR,
                            names: &[],
                            icons: &[],
                            addon: None,
                            pick,
                            ticks: 0,
                            known,
                            moved: false,
                            slot: None,
                            frozen: None,
                            cursor: None,
                            cursor_moved: false,
                            hovered,
                        });
                    });
                    tell_hovered(&s);
                    s.heard.take()
                };
                let tick = |value| ("create:scroll_value".to_owned(), board::MOTOR.pitch(value));
                // Nothing before the server told the setting.
                assert_eq!(at(16, false), []);
                assert_eq!(gear_after(9), 0.0);
                assert_eq!(at(16, true), [tick(16)]);
                assert_eq!(at(16, true), []);
                // From none (-1) to 16, then one more: 10 degrees each, over the drag.
                let opened = gear_after(80);
                assert!((opened + 170.0 / 0.3).abs() < 0.1, "{opened}");
                assert_eq!(at(17, true), [tick(17)]);
                let scrolled = gear_after(80) - opened;
                assert!((scrolled + 10.0 / 0.3).abs() < 0.1, "{scrolled}");
                BOARD.take();
            },
        );
    }

    #[test]
    fn a_board_s_texts_are_create_s_own_keys() {
        isolated_assembly(
            "glue::interaction::board::tests::a_board_s_texts_are_create_s_own_keys",
            || {
                let (s, _world) = TestServer::with_extra_states(&[], &[], |_| {});
                let texts = |board: Board, names| {
                    BOARD.with_borrow_mut(|b| {
                        *b = Some(OpenBoard {
                            pos: [0; 3],
                            board,
                            names,
                            icons: &[[0.0; 2]; 3],
                            addon: None,
                            pick: Settings { row: 0, value: 2 },
                            ticks: 20,
                            known: true,
                            moved: false,
                            slot: None,
                            frozen: None,
                            cursor: None,
                            cursor_moved: false,
                            hovered: None,
                        });
                    });
                    let mut drawn = Drawn::default();
                    assert!(draw(&s, &mut drawn));
                    BOARD.take();
                    drawn.texts
                };
                let confirm = "create.gui.value_settings.release_to_confirm";
                assert_eq!(
                    texts(board::DIODE, &[]),
                    [
                        "create.logistics.redstone_interval",
                        confirm,
                        "create.generic.unit.ticks",
                        "create.generic.unit.seconds",
                        "create.generic.unit.minutes",
                        "2t",
                    ]
                );
                let (title, names) = values::option_names(B::MechanicalBearing).unwrap();
                assert_eq!(
                    texts(board::options(title, names.len() as i32), names),
                    [
                        "create.contraptions.movement_mode",
                        confirm,
                        "create.contraptions.movement_mode.rotate_never_place",
                    ]
                );
            },
        );
    }

    #[test]
    fn addon_board_hover_tip_outline_and_value_sync() {
        isolated_assembly(
            "glue::interaction::board::tests::addon_board_hover_tip_outline_and_value_sync",
            || {
                const STATE: &str = "setprobe:client";
                const OPTIONS: &str = "setprobe:options";
                static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
                fn setup(r: &mut dyn crate::platform::Registrar) {
                    r.block_key(STATE);
                    r.block_key(OPTIONS);
                    let kind = r
                        .block_entity_type("setprobe:client")
                        .blocks(&[STATE, OPTIONS])
                        .build();
                    let _ = KIND.set(kind);
                    let placement = addon_settings::ValueBoxPlacement::centred()
                        .with_south_offset([0.5, 0.5, 15.5 / 16.0])
                        .with_scale(0.4);
                    addon_settings::register_scroll_value(
                        r,
                        STATE,
                        &kind,
                        ScrollValueSpec::new("Gauge", 0, 20, 4, 2)
                            .with_placement(placement)
                            .with_formatter(hash),
                    )
                    .unwrap();
                    let options = vec![
                        addon_settings::SettingOption::new("Load", 3, 1),
                        addon_settings::SettingOption::new("setprobe.lang.hold", 4, 5),
                    ];
                    let mut spec =
                        ScrollValueSpec::options("setprobe.lang.mode", "LoadMode", options);
                    spec.default = 1;
                    addon_settings::register_scroll_value(r, OPTIONS, &kind, spec).unwrap();
                }
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(STATE, 0), (OPTIONS, 0)], setup);
                let pos = [3, 64, 3];
                let kind = *KIND.get().unwrap();
                with_test_world(world, || {
                    s.with_entity(
                        pos,
                        STATE,
                        kind,
                        Compound::from([("ScrollValue".into(), Tag::Int(12))]),
                    );
                    s.fake.join(7, 7);
                    let player = {
                        let lv = TestServer::level(&mut s);
                        lv.host.player(7).unwrap()
                    };
                    let state: BlockState = s.state(STATE);
                    let south = addon_settings::ValueBoxPlacement::centred()
                        .with_south_offset([0.5, 0.5, 15.5 / 16.0])
                        .with_scale(0.4);
                    let slot =
                        create_engine::board::sided_offset([0.5, 0.5, 15.5 / 16.0], Dir::South);
                    assert_eq!(slot, south.south_offset);
                    let point = [
                        f64::from(pos[0]) + slot[0],
                        f64::from(pos[1]) + slot[1],
                        f64::from(pos[2]) + 1.0,
                    ];
                    let target = CrosshairTarget::Block {
                        pos: BlockPos {
                            x: pos[0],
                            y: pos[1],
                            z: pos[2],
                        },
                        state,
                        hit: BlockHit::new(point, Dir::South.offset(), false),
                    };
                    let mut client = TestClient {
                        server: s,
                        player,
                        head: None,
                        main_hand: None,
                        target: Some(target),
                    };
                    // Hover tip shows the label and hold-to-edit hint.
                    let (at, tip) = hovered_box(&client).unwrap();
                    assert_eq!(at, pos);
                    assert_eq!(tip[0], "Gauge");
                    assert_eq!(tip[1], board::HOLD_TO_EDIT.text(&Shown(&client)));
                    // Outline slot and the addon scale.
                    let hit = hovered_slot(&client).unwrap();
                    assert_eq!((hit.pos, hit.side), (pos, Dir::South));
                    assert!((0..3).all(|i| (hit.at[i] - slot[i]).abs() < 1e-9));
                    assert!((hit.scale - 0.4).abs() < 1e-6);
                    // The board opens on the current value's column and formats with the addon
                    // formatter.
                    let open = board_of(&client, pos, Some(DATA_KEY), false).unwrap();
                    assert_eq!(open.addon.as_ref().unwrap().title(&client), "Gauge");
                    assert_eq!((open.board.max, open.board.milestone), (10, 10));
                    assert_eq!(open.pick, Settings { row: 0, value: 6 });
                    let addon = open.addon.as_ref().unwrap();
                    assert_eq!(addon.text(Settings { row: 0, value: 3 }), "#6");
                    // A setting from the server moves the pick and is remembered for the text.
                    BOARD.with_borrow_mut(|b| *b = Some(open));
                    let data = values::encode(&[pos[0], pos[1], pos[2], 16]);
                    values_from_server(&client, &data);
                    BOARD.with_borrow(|b| {
                        assert_eq!(b.as_ref().unwrap().pick, Settings { row: 0, value: 8 });
                    });
                    assert_eq!(seen(&client, pos), Some(16));
                    BOARD.with_borrow_mut(|b| *b = None);
                    // Options: an icons board of them, and the picked one's icon.
                    let mode = [6, 64, 3];
                    client
                        .server
                        .with_entity(mode, OPTIONS, kind, Compound::new());
                    let open = board_of(&client, mode, Some(DATA_KEY), false).unwrap();
                    assert!(open.board.icons);
                    assert_eq!((open.board.max, open.board.milestone), (1, 1));
                    assert_eq!(open.pick, Settings { row: 0, value: 1 });
                    let addon = open.addon.as_ref().unwrap();
                    assert_eq!(addon.text(Settings { row: 0, value: 0 }), "Load");
                    assert_eq!(addon.icon(1), Some([64.0, 80.0]));
                    assert_eq!(addon.icon(9), Some([64.0, 80.0]));
                    // Drawn: the icon under the cursor, the label and the option's name, in the
                    // client's language where they are keys of it.
                    BOARD.with_borrow_mut(|b| *b = Some(OpenBoard { ticks: 9, ..open }));
                    let mut drawn = Drawn::default();
                    assert!(draw(&client, &mut drawn));
                    BOARD.with_borrow_mut(|b| *b = None);
                    assert_eq!(drawn.icons, [[64.0, 80.0, 16.0, 16.0]]);
                    assert!(
                        ["MODE", "HOLD"]
                            .iter()
                            .all(|t| drawn.texts.contains(&(*t).into()))
                    );
                    // Off the box: no hover, no slot, no tip.
                    client.target = Some(CrosshairTarget::Block {
                        pos: BlockPos {
                            x: pos[0],
                            y: pos[1],
                            z: pos[2],
                        },
                        state,
                        hit: BlockHit::new(
                            [
                                f64::from(pos[0]) + 0.5,
                                f64::from(pos[1]) + 0.5,
                                f64::from(pos[2]) + 0.3,
                            ],
                            Dir::South.offset(),
                            false,
                        ),
                    });
                    assert!(hovered_box(&client).is_none());
                    assert!(hovered_slot(&client).is_none());
                    assert!(board_of(&client, pos, Some(DATA_KEY), false).is_some());
                });
            },
        );
    }

    /// `ValueSettingsScreen.saveAndClose`: the pick goes to the setting whose board is open, which
    /// follows only its own value. `startInteractionWith` keeps the box pressed on.
    #[test]
    fn an_open_board_is_one_setting_s() {
        isolated_assembly(
            "glue::interaction::board::tests::an_open_board_is_one_setting_s",
            || {
                const BLOCK: &str = "setprobe:two";
                static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
                let (mut s, world) = TestServer::with_extra_states(&[], &[(BLOCK, 0)], |r| {
                    r.block_key(BLOCK);
                    let kind = r.block_entity_type(BLOCK).blocks(&[BLOCK]).build();
                    let _ = KIND.set(kind);
                    for key in [DATA_KEY, "MaxAngle"] {
                        let spec = ScrollValueSpec::new("A", 0, 180, 90, 1).with_data_key(key);
                        addon_settings::register_scroll_value(r, BLOCK, &kind, spec).unwrap();
                    }
                });
                with_test_world(world, || {
                    let pos = [3, 64, 3];
                    s.with_entity(pos, BLOCK, *KIND.get().unwrap(), Compound::new());
                    let tell = |s: &TestServer, value| {
                        values_from_server(s, &values::encode(&[3, 64, 3, value]));
                    };
                    let tell_max = |s: &TestServer, value| {
                        let data = values::keyed("MaxAngle", &[3, 64, 3, value]);
                        values_of_from_server(s, &data);
                    };
                    for (key, told, channel) in [
                        (DATA_KEY, 20, VALUE_SETTINGS),
                        ("MaxAngle", 120, values::VALUE_SETTINGS_OF),
                    ] {
                        let open = board_of(&s, pos, Some(key), false);
                        BOARD.with_borrow_mut(|b| *b = open);
                        let known = || BOARD.with_borrow(|b| b.as_ref().unwrap().known);
                        if key == DATA_KEY {
                            tell_max(&s, 120);
                        } else {
                            tell(&s, 20);
                        }
                        assert!(!known(), "{key}: another setting's value");
                        tell(&s, 20);
                        tell_max(&s, 120);
                        assert!(known(), "{key}");
                        // The use key is let go.
                        s.asked_to_send.clear();
                        tick(&mut s);
                        let words = [3, 64, 3, 0, told, 0];
                        let data = match key {
                            DATA_KEY => values::encode(&words),
                            key => values::keyed(key, &words),
                        };
                        assert_eq!(s.asked_to_send, [(channel.to_owned(), data)]);
                        assert!(!is_open());
                    }
                    // A press waits for its own setting's value.
                    hold_box(&mut s, pos, Some("MaxAngle"));
                    let known = || HOLD.with_borrow(|h| h.as_ref().unwrap().known);
                    tell(&s, 20);
                    assert!(!known());
                    tell_max(&s, 120);
                    assert!(known());
                    reset();
                });
            },
        );
    }
}
