//! The schedule (`ScheduleItem`, `ScheduleScreen`, `ScheduleEditPacket`, `ScheduleMenu`): using it
//! opens its menu (`create:schedule`, a blockless mod menu over the held schedule), where entries
//! (a station to travel to, a title, a top speed) and the conditions to wait on at a station are
//! added, edited, moved and removed; closing it writes the schedule back onto the item in the hand
//! it was opened from, under Create's component name in its custom data. The menu's slots are the
//! game's: the two ghost slots (an item threshold's item, a fluid threshold's bucket, a redstone
//! link's two frequencies) and the player's inventory, clicked on the server as
//! `create_engine::ghost_menu` rules (`items::filters`). As `ScheduleMenu.InactiveSlot.isActive`
//! does, the screen hides every slot while no part is edited and shows the player's inventory, and
//! as many ghost slots as the part offers, while one is (`set_screen_slot`).
//!
//! The ghost slots start empty on the server: the screen sends the edited part's stacks when it
//! starts editing it (`startEditing`). Java's screen has the slots itself and reads them when the
//! editor closes (`stopEditing`); here they are the server's, so a part confirmed before they show
//! what it was opened with, or after a click, stays open until the server has said what they hold
//! (`create_engine::ghost_menu::Edited`). A screen closed before that still sends its schedule at
//! once, ahead of whatever the player does next, and the server puts in the stacks it answered.

use super::gui::{Reader, click_sound, icon_button, inside, millis, put_i32, put_str, tooltip, tr};
use crate::api::trains::schedule::{self as addon, Editor, InputKind, KNOWN, PartKind};
use crate::glue::addon_calls::{Id, Role};
use crate::glue::items::filter_screen::{stack_bytes, stack_of};
use crate::glue::items::gadget_gui::{scroll_sound, scroll_tooltip, selection_tooltip};
use crate::glue::logistics::names;
use crate::glue::names::Named as _;
use crate::glue::net;
use crate::glue::owned::OwnedInventory as _;
use crate::glue::world::with_world;
use crate::platform::client::widgets::EditKey;
use crate::platform::{
    ClientHost, Compound, DrawContext, Flow, Host, HostSide, InteractionResult, ItemPart,
    ItemStack, MenuPart, PlayerRef, Registrar, ScreenCharTypedPreEvent, ScreenKeyPressedPreEvent,
    ScreenMouseButtonPressedPreEvent, ScreenMouseScrolledPreEvent, ScreenRenderPostEvent,
    ScreenView, ServerHost, Tag, Text, TextEdit, UseItemEvent,
};
use create_engine::ghost_menu::{Confirm, Edited};
use create_engine::schedule::{
    self, Condition, Entry, Instruction, KnownStation, Op, Part, RawKind, Schedule, Stack,
    TimeUnit, suggested_stations, viable_stations,
};
use create_engine::scroll_input::ScrollInput;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

/// Client to server: the schedule written, the edited part's ghost stacks, and the question what
/// they are now; server to client: the answer.
pub const CHANNEL: &str = "create:schedule_screen";
/// `AllMenuTypes.SCHEDULE`.
pub(crate) const MENU: &str = "create:schedule";
const CUSTOM_DATA: &str = "minecraft:custom_data";
/// `AllDataComponents.TRAIN_SCHEDULE`.
const SCHEDULE_KEY: &str = "create:train_schedule";

pub fn register(r: &mut dyn Registrar) {
    let key = r.item_key("create:schedule");
    r.item_part(key, ScheduleItem);
    r.menu_part(MENU, ScheduleMenu);
    if let Err(e) = r.register_menu_screen(MENU, std::sync::Arc::new(open_screen)) {
        crate::create_log!("[create] the {MENU} screen was refused: {e}");
    }
}

// ---------------------------------------------------------------------------------------------
// The schedule on a stack

fn custom(stack: &ItemStack) -> Option<&Compound> {
    match stack.components()?.as_nbt().get(&CUSTOM_DATA.into()) {
        Some(Tag::Compound(c)) => Some(c),
        _ => None,
    }
}

/// The stack's schedule (`ScheduleItem.getSchedule`), None without one.
pub fn schedule_of(stack: &ItemStack) -> Option<Schedule> {
    match custom(stack)?.get(&SCHEDULE_KEY.into()) {
        Some(Tag::Compound(c)) => Some(super::saved::schedule_from_nbt(c)),
        _ => None,
    }
}

pub fn with_schedule(stack: &ItemStack, schedule: &Schedule) -> ItemStack {
    write_schedule(stack, Some(schedule))
}

fn write_schedule(stack: &ItemStack, schedule: Option<&Schedule>) -> ItemStack {
    let mut stack = stack.clone();
    let mut patch = stack
        .components()
        .map(|c| c.as_nbt().clone())
        .unwrap_or_default();
    let mut c = custom(&stack).cloned().unwrap_or_default();
    match schedule {
        Some(schedule) => {
            let saved = super::saved::schedule_to_nbt(schedule);
            c.insert(SCHEDULE_KEY.into(), Tag::Compound(saved));
        }
        None => {
            c.remove(&SCHEDULE_KEY.into());
        }
    }
    if c.is_empty() {
        patch.remove(&CUSTOM_DATA.into());
    } else {
        patch.insert(CUSTOM_DATA.into(), Tag::Compound(c));
    }
    if let Err(e) = stack.set_components(patch) {
        crate::create_log!("[create] the schedule could not be written: {e:?}");
    }
    stack
}

// ---------------------------------------------------------------------------------------------
// The wire

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    put_i32(out, b.len() as i32);
    out.extend_from_slice(b);
}

fn read_bytes(r: &mut Reader<'_>) -> Option<Vec<u8>> {
    let n = usize::try_from(r.i32()?).ok()?;
    if r.0.len() < n {
        return None;
    }
    let (b, rest) = r.0.split_at(n);
    r.0 = rest;
    Some(b.to_vec())
}

/// A schedule on the wire: its NBT as Create saves it (`Schedule.write`), ghost stacks and all.
fn put_schedule(out: &mut Vec<u8>, schedule: Tag) {
    put_bytes(out, &schedule.to_network_bytes().unwrap_or_default());
}

/// What the screen opens with: the hotbar slot, the schedule, its big items cut (`names::sent`),
/// and the stations its editor offers.
fn encode_opening(slot: u8, s: &Schedule, stations: &[KnownStation]) -> Vec<u8> {
    let mut out = vec![slot];
    let mut tag = Tag::Compound(super::saved::schedule_to_nbt(s));
    names::send_items(&mut tag);
    put_schedule(&mut out, tag);
    put_i32(&mut out, stations.len() as i32);
    for k in stations {
        put_str(&mut out, &k.name);
        put_i32(&mut out, k.distance);
        put_i32(&mut out, k.network as i32);
    }
    out
}

fn decode_opening(data: &[u8]) -> Option<(u8, Schedule, Vec<KnownStation>)> {
    let mut r = Reader(data);
    let slot = r.u8()?;
    let schedule = read_schedule(&mut r, &mut Sender::Server)?;
    let mut stations = Vec::new();
    for _ in 0..r.i32()? {
        stations.push(KnownStation {
            name: r.str()?,
            distance: r.i32()?,
            network: r.i32()? as u32,
        });
    }
    Some((slot, schedule, stations))
}

/// Whose message is read: the server's, its cut items shown as they are, or a client's, whose cut
/// items are the whole ones the server knows, of so many bytes at most (`names::whole`).
enum Sender {
    Server,
    Client(usize),
}

impl Sender {
    /// The tag `b` holds.
    fn tag(&mut self, b: &[u8]) -> Option<Tag> {
        let (mut tag, _) = Tag::from_network_bytes(b, None).ok()?;
        if let Sender::Client(left) = self {
            names::whole_items(&mut tag, left)?;
        }
        Some(tag)
    }

    /// An opaque part's bytes, which may be none.
    fn part(&mut self, b: Vec<u8>) -> Option<Vec<u8>> {
        if b.is_empty() {
            return Some(b);
        }
        self.tag(&b)?.to_network_bytes().ok()
    }
}

fn read_schedule(r: &mut Reader<'_>, from: &mut Sender) -> Option<Schedule> {
    match from.tag(&read_bytes(r)?)? {
        Tag::Compound(c) => Some(super::saved::schedule_from_nbt(&c)),
        _ => None,
    }
}

fn put_part(out: &mut Vec<u8>, p: &Part) {
    put_bytes(out, p.id.as_bytes());
    put_bytes(out, &p.data);
    put_bytes(out, &p.raw);
    out.push(match p.raw_kind {
        RawKind::Part => 0,
        RawKind::Column => 1,
        RawKind::Entry => 2,
    });
}

fn read_part(r: &mut Reader<'_>, from: &mut Sender) -> Option<Part> {
    let id = String::from_utf8(read_bytes(r)?).ok()?;
    let data = from.part(read_bytes(r)?)?;
    let raw = from.part(read_bytes(r)?)?;
    let raw_kind = match r.u8()? {
        0 => RawKind::Part,
        1 => RawKind::Column,
        2 => RawKind::Entry,
        _ => return None,
    };
    Some(Part {
        id,
        data,
        raw,
        raw_kind,
    })
}

/// The condition confirmed last, where the screen closed before the server's answer came: the
/// question's number and the condition's entry, column and row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Unanswered {
    number: i32,
    place: [usize; 3],
}

/// What the client sends: the hotbar slot, the schedule with its items as the client holds them,
/// the opaque parts the player deliberately removed, and the condition still without its answer.
fn encode(slot: u8, s: &Schedule, removed: &[Part], unanswered: Option<Unanswered>) -> Vec<u8> {
    let mut out = vec![slot];
    put_schedule(&mut out, Tag::Compound(super::saved::schedule_to_nbt(s)));
    out.extend_from_slice(&(removed.len() as u32).to_le_bytes());
    for p in removed {
        put_part(&mut out, p);
    }
    if let Some(u) = unanswered {
        put_i32(&mut out, u.number);
        u.place.iter().for_each(|i| put_i32(&mut out, *i as i32));
    }
    out
}

type Edit = (u8, Schedule, Vec<Part>, Option<Unanswered>);

fn decode(data: &[u8], mut from: Sender) -> Option<Edit> {
    let mut r = Reader(data);
    let slot = r.u8()?;
    let schedule = read_schedule(&mut r, &mut from)?;
    let (mut removed, mut unanswered) = (Vec::new(), None);
    if !r.0.is_empty() {
        let count = usize::try_from(r.i32()?).ok()?;
        if count > r.0.len() / 13 {
            return None;
        }
        for _ in 0..count {
            removed.push(read_part(&mut r, &mut from)?);
        }
        if !r.0.is_empty() {
            let number = r.i32()?;
            let place = r.pos()?.map(|i| usize::try_from(i).unwrap_or(usize::MAX));
            unanswered = Some(Unanswered { number, place });
        }
        if !r.0.is_empty() {
            return None;
        }
    }
    Some((slot, schedule, removed, unanswered))
}

/// The first byte of a message that carries the edited part's ghost stacks, where a schedule's
/// message has its hotbar slot (0..9).
const GHOSTS: u8 = 0xFF;

/// The first byte of the question what the ghost slots hold, before its number.
const CONFIRM: u8 = 0xFE;

/// The answer to question `number`: the stacks the slots hold, none when the menu is closed.
fn encode_held(host: &dyn Host, number: i32, held: Option<&[Option<ItemStack>]>) -> Vec<u8> {
    let mut out = Vec::new();
    put_i32(&mut out, number);
    out.push(u8::from(held.is_some()));
    for stack in held.unwrap_or_default() {
        put_bytes(&mut out, &held_bytes(host, stack.as_ref()));
    }
    out
}

fn decode_held(data: &[u8]) -> Option<(i32, Option<Vec<Stack>>)> {
    let mut r = Reader(data);
    let number = r.i32()?;
    if r.u8()? == 0 {
        return Some((number, None));
    }
    let held: Option<Vec<Stack>> = (0..GHOST_SLOTS).map(|_| read_bytes(&mut r)).collect();
    Some((number, Some(held?)))
}

/// A ghost slot's stack as a condition keeps it.
fn held_bytes(host: &dyn Host, stack: Option<&ItemStack>) -> Stack {
    stack.and_then(|s| stack_bytes(host, s)).unwrap_or_default()
}

/// The edited part's ghost stacks (`ScheduleScreen.startEditing`), each present or not, as the
/// client holds them.
fn encode_ghosts(host: &dyn ClientHost, ghosts: &[Option<ItemStack>; 2]) -> Vec<u8> {
    let mut out = vec![GHOSTS];
    for g in ghosts {
        match g.as_ref().and_then(|s| stack_bytes(host, s)) {
            Some(b) => {
                out.push(1);
                put_bytes(&mut out, &b);
            }
            None => out.push(0),
        }
    }
    out
}

/// The whole ghost stacks, and whether the server knew them all: one it doesn't know is the cut
/// one it was named by, whose mark no schedule is saved with. None where a stack can't be read.
fn decode_ghosts(host: &dyn Host, data: &[u8]) -> Option<(Vec<Option<ItemStack>>, bool)> {
    let mut r = Reader(data);
    (r.u8()? == GHOSTS).then_some(())?;
    let mut left = names::WHOLE_BYTES;
    let (mut out, mut known) = (Vec::new(), true);
    for _ in 0..2 {
        if r.u8()? == 0 {
            out.push(None);
            continue;
        }
        let Tag::Compound(named) = Sender::Server.tag(&read_bytes(&mut r)?)? else {
            return None;
        };
        let whole = names::whole(named.clone(), &mut left);
        known &= whole.is_some();
        out.push(Some(ItemStack::from_nbt(host, &whole.unwrap_or(named))?));
    }
    Some((out, known))
}

// ---------------------------------------------------------------------------------------------
// Server

/// The nearest stations sent to the screen, at most.
const STATIONS_SENT: usize = 2000;

struct ScheduleItem;

#[crate::platform::sunrise_part]
impl ItemPart for ScheduleItem {
    /// `ScheduleItem.use`: not sneaking, the main hand's schedule opens its menu.
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        if event.hand != crate::platform::Hand::Main {
            return None;
        }
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let player = crate::glue::player_of(&*host, event.player)?;
        if crate::glue::items::sneaking(&*host, player) {
            return None;
        }
        let slot = player.selected_slot(&*host).unwrap_or(0) as u8;
        let schedule = schedule_of(event.stack).unwrap_or_default();
        let from = player.entity().position(&*host).unwrap_or_default();
        let mut stations = with_world(|w| {
            if w.ensure_railway() {
                super::railway_data::mark_unsaved();
            }
            w.railway.known_stations(from)
        })
        .unwrap_or_default();
        stations.sort_by_key(|k| k.distance);
        stations.truncate(STATIONS_SENT);
        crate::glue::items::filters::open_schedule(
            host,
            player,
            MENU,
            encode_opening(slot, &schedule, &stations),
        );
        Some(InteractionResult::SuccessServer)
    }

    /// `ScheduleItem.appendHoverText`: each destination's filter, the one at the saved
    /// progress marked when there are several entries.
    fn tooltip(&self, _host: &dyn ClientHost, event: &mut crate::platform::TooltipEvent<'_, '_>) {
        let Some(s) = schedule_of(event.stack) else {
            return;
        };
        let styled = |text: &str, colour: &str| {
            let mut style = crate::platform::text::TextStyle::default();
            style.color = Some(colour.to_owned());
            crate::platform::Text::literal(text.to_owned()).with_style(style)
        };
        for (i, e) in s.entries.iter().enumerate() {
            let Instruction::Destination(filter) = &e.instruction else {
                continue;
            };
            let current = i == s.saved_progress && s.entries.len() > 1;
            let (prefix, colour) = if current {
                ("-> ", "yellow")
            } else {
                ("> ", "gold")
            };
            let line = styled(prefix, "gray").append(styled(filter, colour));
            if event.lines.push((line, u32::MAX)).is_err() {
                break;
            }
        }
    }
}

thread_local! {
    /// The last question each player asked and the stacks it was answered with, whole, until their
    /// schedule comes.
    static ANSWERED: RefCell<HashMap<u128, (i32, Vec<Stack>)>> = RefCell::new(HashMap::new());
}

pub(super) fn player_logged_out(player: u128) {
    ANSWERED.with_borrow_mut(|a| a.remove(&player));
}

/// The world closed.
pub(super) fn forget() {
    ANSWERED.with_borrow_mut(HashMap::clear);
}

/// `ScheduleEditPacket`: validates lossless unknown-part preservation (with explicit deliberate
/// removals) before writing the schedule onto the held schedule item.
pub fn client_message(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    if data.first() == Some(&GHOSTS) {
        if !crate::glue::items::filters::schedule_open(player) {
            return;
        }
        let ghosts = decode_ghosts(&*host, data);
        if !matches!(ghosts, Some((_, true))) {
            names::tell_unknown(host, player);
        }
        match ghosts {
            Some((stacks, _)) => {
                crate::glue::items::filters::set_schedule_ghosts(host, player, stacks);
            }
            // The slots still hold another part's stacks, which the editor would take.
            None => crate::glue::close_menu(host, player.uuid()),
        }
        return;
    }
    if data.first() == Some(&CONFIRM) {
        let Some(number) = Reader(&data[1..]).i32() else {
            return;
        };
        let ghosts = crate::glue::items::filters::schedule_ghosts(&*host, player);
        let (held, shown) = ghosts.map(|[held, shown]| (held, shown)).unzip();
        let held = held.map(|held: Vec<_>| {
            let bytes = held.iter().map(|s| held_bytes(&*host, s.as_ref()));
            (number, bytes.collect())
        });
        ANSWERED.with_borrow_mut(|a| match held {
            Some(answered) => a.insert(player.uuid(), answered),
            None => a.remove(&player.uuid()),
        });
        let answer = encode_held(&*host, number, shown.as_deref());
        net::send_to_player(host, player, CHANNEL, &answer);
        return;
    }
    let Some(slot_u32) = data.first().map(|s| u32::from(*s)).filter(|s| *s < 9) else {
        return;
    };
    let answered = ANSWERED.with_borrow_mut(|a| a.remove(&player.uuid()));
    let stack = player
        .inventory_slots(&*host)
        .unwrap_or_default()
        .into_iter()
        .find(|(i, _)| *i == slot_u32)
        .map(|(_, s)| s);
    let Some(stack) = stack.filter(|s| s.item().name(&*host) == "create:schedule") else {
        return;
    };
    let edit = decode(data, Sender::Client(names::WHOLE_BYTES));
    let Some((_, mut schedule, removed, unanswered)) = edit else {
        names::tell_unknown(host, player);
        return;
    };
    if let (Some(u), Some((number, stacks))) = (unanswered, answered)
        && u.number == number
    {
        schedule.set_items(u.place, &stacks);
    }
    let current = schedule_of(&stack).unwrap_or_default();
    let edits = Edits::of(&current);
    if !current.may_become(&schedule, &removed, super::saved::part_read, |kind, p| {
        let kind = match kind {
            schedule::PartKind::Instruction => PartKind::Instruction,
            schedule::PartKind::Condition => PartKind::Condition,
        };
        edits.may_leave(kind, p)
    }) {
        let line = Text::translate(crate::glue::lang::SCHEDULE_NOT_CHANGED, Vec::new());
        let _ = player.tell(host, line);
        return;
    }
    schedule.saved_progress = if schedule.entries.is_empty() {
        0
    } else {
        schedule.saved_progress.min(schedule.entries.len() - 1)
    };
    let written = write_schedule(&stack, Some(&schedule).filter(|s| !s.entries.is_empty()));
    if let Err(e) = player.set_inventory_slot(host, slot_u32, Some(written)) {
        crate::create_log!("[create] the schedule could not be kept: {e:?}");
    }
}

// ---------------------------------------------------------------------------------------------
// Client

/// The longest text a part takes.
const TEXT_MAX: usize = addon::MAX_TEXT;

/// What the editor edits (`IScheduleInput`).
#[derive(Clone, Debug, PartialEq)]
enum Field {
    Instruction(Instruction),
    Condition(Condition),
}

/// Where the edited part goes back when confirmed (`onEditorClose`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// A new entry (`add_entry`), or entry `i`'s instruction.
    NewEntry,
    Instruction(usize),
    /// Condition `row` of group `col` of entry `entry`; a new one at the end of the group, or
    /// a new group.
    Condition {
        entry: usize,
        col: usize,
        row: usize,
    },
    AppendCondition {
        entry: usize,
        col: usize,
    },
    NewGroup {
        entry: usize,
    },
}

struct Editing {
    field: Field,
    target: Target,
    allow_delete: bool,
    /// The text box has the focus.
    typing: bool,
    text: TextEdit,
    /// The stations a stop can go to (`getViableStations`), and what of them is offered.
    viable: Vec<String>,
    offer: Offer,
    ghosts: Edited<Stack>,
}

/// `CommandSuggestions.SuggestionsList`: the row picked, the first one shown, and whether Escape
/// put it away, for the text it is offered for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Offer {
    typed: String,
    picked: usize,
    first: usize,
    hidden: bool,
}

/// The rows shown at once.
const OFFERED: usize = 7;

impl Offer {
    /// `SuggestionsList.cycle`: the pick, round the ends, and into sight.
    fn cycle(&mut self, count: usize, up: bool) {
        self.picked = (self.picked + if up { count - 1 } else { 1 }) % count;
        self.first = self
            .first
            .clamp((self.picked + 1).saturating_sub(OFFERED), self.picked);
    }
}

/// Another mod's part whose editor is known, and that editor.
fn edited(kind: PartKind, p: &Part) -> Option<(&'static Editor, &Part)> {
    let known = p.raw_kind == RawKind::Part;
    (known.then(|| addon::editor(kind, &p.id)).flatten()).map(|e| (e, p))
}

/// What a client's editors can make of the parts of one schedule: its instructions and its
/// conditions, by id.
#[derive(Default)]
struct Edits {
    instructions: HashMap<String, Held>,
    conditions: HashMap<String, Held>,
}

/// A schedule's parts of one kind and id: what each reads, and their data without what an input can
/// write anyway, each once, so that a check of many parts looks at few.
#[derive(Default)]
struct Held {
    read: HashSet<Vec<u8>>,
    bases: HashMap<Vec<u8>, Compound>,
}

impl Edits {
    fn of(current: &Schedule) -> Self {
        let mut edits = Self::default();
        let parts = current.entries.iter().flat_map(|e| {
            let instruction = e.instruction.addon().map(|p| (PartKind::Instruction, p));
            let conditions = e.conditions.iter().flatten().filter_map(Condition::addon);
            (instruction.into_iter()).chain(conditions.map(|p| (PartKind::Condition, p)))
        });
        for (kind, h) in parts {
            let Some((editor, _)) = edited(kind, h) else {
                continue;
            };
            let of = match kind {
                PartKind::Instruction => &mut edits.instructions,
                PartKind::Condition => &mut edits.conditions,
            };
            let held = of.entry(h.id.clone()).or_default();
            held.read.insert(super::saved::part_read(h));
            let mut base = data_of(h);
            for input in &editor.inputs {
                let key = input.key.into();
                if base.get(&key).is_some_and(|v| input.writes(v)) {
                    base.remove(&key);
                }
            }
            let bytes = super::saved::compound_to_bytes(&base);
            let read = super::saved::part_read(&Part::new("", bytes));
            held.bases.entry(read).or_insert(base);
        }
        edits
    }

    /// Whether an editor can have left `p`: one of the schedule's own as it was, or `{Id, Data}`
    /// alone, where each input's value is one it writes, and all else is as in the editor's
    /// defaults or in one of the schedule's parts of that kind and id.
    fn may_leave(&self, kind: PartKind, p: &Part) -> bool {
        use super::saved::part_read;
        let Some((editor, _)) = edited(kind, p) else {
            return false;
        };
        let held = match kind {
            PartKind::Instruction => self.instructions.get(&p.id),
            PartKind::Condition => self.conditions.get(&p.id),
        };
        let read = part_read(p);
        if held.is_some_and(|h| h.read.contains(&read)) {
            return true;
        }
        if read != part_read(&Part::new(p.id.as_str(), p.data.clone())) {
            return false;
        }
        let data = data_of(p);
        let kept = |c: &Compound| {
            let mut c = c.clone();
            for input in &editor.inputs {
                c.remove(&input.key.into());
            }
            c
        };
        let rest = kept(&data);
        let from = |base: &Compound| {
            let written = |input: &addon::Input| {
                let value = data.get(&input.key.into());
                value.is_none_or(|v| base.get(&input.key.into()) == Some(v) || input.writes(v))
            };
            rest == kept(base) && editor.inputs.iter().all(written)
        };
        let mut bases = held.into_iter().flat_map(|h| h.bases.values());
        from(&editor.defaults) || bases.any(from)
    }
}

/// Whether the player can't change any of `e`'s parts but only take them off.
fn opaque(e: &Entry) -> bool {
    let instruction = e.instruction.addon();
    let mut conditions = e.conditions.iter().flatten().filter_map(Condition::addon);
    instruction.is_some_and(|p| edited(PartKind::Instruction, p).is_none())
        || conditions.any(|p| edited(PartKind::Condition, p).is_none())
}

fn data_of(p: &Part) -> Compound {
    super::saved::compound_from_bytes(&p.data)
}

impl Field {
    fn kind(&self) -> PartKind {
        match self {
            Field::Instruction(_) => PartKind::Instruction,
            Field::Condition(_) => PartKind::Condition,
        }
    }

    /// Its part and editor, when it is another mod's.
    fn addon(&self) -> Option<(&'static Editor, &Part)> {
        match self {
            Field::Instruction(i) => edited(PartKind::Instruction, i.addon()?),
            Field::Condition(c) => edited(PartKind::Condition, c.addon()?),
        }
    }

    /// Input `k` of another mod's editor.
    fn addon_input(&self, k: usize) -> Option<&'static addon::Input> {
        self.addon()?.0.inputs.get(k)
    }

    /// The title over scroll input `k` of another mod's editor.
    fn addon_title(&self, k: usize) -> Option<&'static str> {
        Some(self.addon_input(k)?.title.unwrap_or(UNTITLED))
    }

    /// Another mod's text box.
    fn addon_box(&self) -> Option<&'static addon::Input> {
        let inputs = &self.addon()?.0.inputs;
        let typed = |i: &&addon::Input| matches!(i.kind, InputKind::Text | InputKind::Integer);
        inputs.iter().find(typed)
    }

    /// Writes `value` under `key` in another mod's part (`ModularGuiLine.saveValues`).
    fn write(&mut self, key: &str, value: Tag) {
        let (Field::Instruction(Instruction::Addon(p)) | Field::Condition(Condition::Addon(p))) =
            self
        else {
            return;
        };
        let mut data = data_of(p);
        data.insert(key.into(), value);
        let id = std::mem::take(&mut p.id);
        *p = Part::new(id, super::saved::compound_to_bytes(&data));
    }

    /// `ModularGuiLine.saveValues`: every input of another mod's editor writes what it shows,
    /// touched or not.
    fn save_inputs(&mut self) {
        let Some((editor, _)) = self.addon() else {
            return;
        };
        for (k, input) in editor.inputs.iter().enumerate() {
            let shown = match input.kind {
                InputKind::Number { .. } | InputKind::Select(_) => Tag::Int(value(self, k)),
                InputKind::Text | InputKind::Integer => {
                    let mut text = TextEdit::new(TEXT_MAX);
                    text.set_value(&box_text(self));
                    Tag::String(text.value.as_str().into())
                }
            };
            self.write(input.key, shown);
        }
    }
}

/// What the text box holds: a text, or a number typed in.
fn box_text(f: &Field) -> String {
    if let (Some((_, p)), Some(input)) = (f.addon(), f.addon_box()) {
        let text = match data_of(p).get(&input.key.into()) {
            Some(Tag::String(s)) => s.to_string_lossy(),
            _ => String::new(),
        };
        // `EditBox.setValue` leaves out what its filter refuses.
        return if text_allowed(f, &text) {
            text
        } else {
            String::new()
        };
    }
    let mut f = f.clone();
    match text_mut(&mut f) {
        Some(t) => t.clone(),
        None => digits_mut(&mut f).map_or_else(String::new, |n| n.to_string()),
    }
}

/// `EditBox.setFilter`: three `*` at most in a station's or an address's filter, and a whole number
/// in a threshold.
fn text_allowed(f: &Field, text: &str) -> bool {
    let whole = text.is_empty() || text.parse::<i32>().is_ok();
    if let Some(input) = f.addon_box() {
        return input.kind == InputKind::Text || whole;
    }
    match f {
        Field::Instruction(Instruction::Destination(_) | Instruction::FetchPackages(_)) => {
            text.matches('*').count() <= 3
        }
        Field::Condition(_) => whole,
        Field::Instruction(_) => true,
    }
}

impl Editing {
    /// The text box of the part's kind, filled in (`initEditorSubWidgets`).
    fn fill_box(&mut self, schedule: &Schedule, stations: &[KnownStation]) {
        self.typing = false;
        self.text = TextEdit::new(TEXT_MAX);
        self.text.set_value(&box_text(&self.field));
        self.offer = Offer::default();
        self.viable = match (&self.field, self.target) {
            (Field::Instruction(Instruction::Destination(_)), Target::Instruction(i)) => {
                viable_stations(schedule, Some(i), stations)
            }
            (Field::Instruction(Instruction::Destination(_)), _) => {
                viable_stations(schedule, None, stations)
            }
            _ => Vec::new(),
        };
    }

    /// `change` made to the text box, unless its filter refuses what it leaves.
    fn edit(&mut self, change: impl FnOnce(&mut TextEdit)) {
        let mut text = self.text.clone();
        change(&mut text);
        if text.value != self.text.value && !text_allowed(&self.field, &text.value) {
            return;
        }
        let changed = text.value != self.text.value;
        self.text = text;
        if changed {
            self.offer_again();
        }
        if let Some(input) = self.field.addon_box() {
            let text = Tag::String(self.text.value.as_str().into());
            self.field.write(input.key, text);
        } else if let Some(t) = text_mut(&mut self.field) {
            t.clone_from(&self.text.value);
        } else if let Some(n) = digits_mut(&mut self.field) {
            *n = self.text.value.parse().unwrap_or(0);
        }
    }

    /// `updateCommandInfo`.
    fn offer_again(&mut self) {
        let typed = self.typed();
        if typed != self.offer.typed {
            self.offer = Offer {
                typed,
                ..Default::default()
            };
        }
    }

    /// The text before the cursor without what is selected (`updateCommandInfo`).
    fn typed(&self) -> String {
        let before: String = self.text.value.chars().take(self.text.cursor).collect();
        let selected = self.text.selected_text();
        if selected.trim().is_empty() {
            before
        } else {
            before.replace(&selected, "")
        }
    }

    /// The stations offered under the text box now.
    fn offered(&self) -> Vec<&str> {
        if !self.typing || self.offer.hidden {
            return Vec::new();
        }
        suggested_stations(&self.viable, &self.offer.typed)
    }

    /// `useSuggestion`: station `row` becomes the text.
    fn take_offered(&mut self, row: usize) {
        if let Some(name) = self.offered().get(row).map(|s| (*s).to_owned()) {
            self.edit(|t| t.set_value(&name));
        }
    }

    /// `EditBox.keyPressed` and the suggestions' keys before it.
    fn key(&mut self, host: &dyn ClientHost, key: &str, modifiers: u32) -> bool {
        let count = self.offered().len();
        if count > 0 {
            match key {
                "key.keyboard.up" => self.offer.cycle(count, true),
                "key.keyboard.down" => self.offer.cycle(count, false),
                "key.keyboard.tab" => self.take_offered(self.offer.picked),
                "key.keyboard.escape" => self.offer.hidden = true,
                _ => return self.edit_key(host, key, modifiers),
            }
            return true;
        }
        if key == "key.keyboard.tab" {
            self.offer.hidden = false;
        }
        self.edit_key(host, key, modifiers)
    }

    fn edit_key(&mut self, host: &dyn ClientHost, key: &str, modifiers: u32) -> bool {
        let [shift, ctrl] = [1, 2].map(|bit| modifiers & bit != 0);
        let key = match key {
            "key.keyboard.backspace" => EditKey::Backspace,
            "key.keyboard.delete" => EditKey::Delete,
            "key.keyboard.left" => EditKey::Left,
            "key.keyboard.right" => EditKey::Right,
            "key.keyboard.home" => EditKey::Home,
            "key.keyboard.end" => EditKey::End,
            "key.keyboard.a" if ctrl && !shift => EditKey::SelectAll,
            "key.keyboard.c" | "key.keyboard.x" if ctrl && !shift => {
                host.set_clipboard_text(&self.text.selected_text());
                if key == "key.keyboard.x" {
                    self.edit(|t| t.insert_text(""));
                }
                return true;
            }
            "key.keyboard.v" if ctrl && !shift => {
                let text = host.clipboard_text().unwrap_or_default();
                self.edit(|t| t.insert_text(&text));
                return true;
            }
            _ => return false,
        };
        self.edit(|t| {
            t.key(key, ctrl, shift);
        });
        true
    }
}

/// The characters of `text` a box `room` wide shows, its cursor among them.
fn shown_part(width: &dyn Fn(&str) -> f32, text: &TextEdit, room: f32) -> std::ops::Range<usize> {
    let chars: Vec<char> = text.value.chars().collect();
    let wide = |a: usize, b: usize| width(&chars[a..b].iter().collect::<String>());
    let cursor = text.cursor.min(chars.len());
    let start = (0..cursor).find(|&a| wide(a, cursor) <= room);
    let start = start.unwrap_or(cursor);
    let end = (cursor..=chars.len())
        .rev()
        .find(|&b| wide(start, b) <= room);
    start..end.unwrap_or(cursor)
}

/// The title of an input that names none (`ScrollInput.title`).
const UNTITLED: &str = "create.gui.scrollInput.defaultTitle";

/// The editor's tooltip, and where it is shown unless that's at the pointer.
#[derive(Default)]
struct EditorTip {
    lines: Vec<Text>,
    at: Option<[f32; 2]>,
}

struct Open {
    schedule: Schedule,
    stations: Vec<KnownStation>,
    slot: u8,
    removed: Vec<Part>,
    scroll: f32,
    /// Each entry's condition columns scrolled across (`horizontalScrolls`): the column index
    /// shown first, chased, as (previous tick, now, target).
    columns: Vec<[f32; 3]>,
    editing: Option<Editing>,
    size: [f32; 2],
    /// The tooltips the background pass found, drawn after the slots.
    tips: Vec<String>,
    editor_tips: EditorTip,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
    static LATER: RefCell<(Vec<Vec<u8>>, bool)> = const { RefCell::new((Vec::new(), false)) };
    /// The number of the last editor opened.
    static EDITS: Cell<i32> = const { Cell::new(0) };
}

pub fn reset() {
    OPEN.with_borrow_mut(|o| *o = None);
    LATER.with_borrow_mut(|l| *l = (Vec::new(), false));
}

/// `ScheduleScreen.init`: the window and its slots. The ghost slots are declared hidden, shown
/// by `place_slots` while a part is edited; the player's inventory is where `addPlayerSlots(46,
/// 140)` puts it.
pub(crate) fn open_screen(
    _host: &dyn ClientHost,
    open: crate::platform::MenuScreenOpen<'_>,
) -> Option<crate::platform::MenuScreen> {
    if open.menu != MENU {
        return None;
    }
    let (slot, schedule, stations) = decode_opening(open.extra)?;
    OPEN.with_borrow_mut(|o| {
        *o = Some(Open {
            schedule,
            stations,
            slot,
            removed: Vec::new(),
            scroll: 0.0,
            columns: Vec::new(),
            editing: None,
            size: [0.0, 0.0],
            tips: Vec::new(),
            editor_tips: EditorTip::default(),
        })
    });
    let layout = crate::platform::MenuScreenLayout {
        width: W,
        height: H,
        slots: (0..GHOST_SLOTS).map(|_| None).collect(),
        inventory_x: 46.0,
        inventory_y: 140.0,
        own_labels: true,
        own_background: true,
        ..Default::default()
    };
    Some(
        crate::platform::MenuScreen::new(layout)
            .with_draw(screen_draw)
            .with_tooltip(screen_tooltip),
    )
}

/// The schedule menu's server rules: the ghost slots' clicks and the held schedule.
struct ScheduleMenu;

#[crate::platform::sunrise_part]
impl MenuPart for ScheduleMenu {
    /// `HeldItemGhostItemMenu.stillValid`: the schedule it opened from is still in that hand
    /// (the selected slot is checked each tick, `filters::player_tick`).
    fn menu_still_valid(
        &self,
        _context: &dyn crate::platform::LoopContext,
        event: &mut crate::platform::MenuStillValidEvent<'_>,
    ) {
        if let Some(opened) = &event.opening_item {
            event.valid &= opened.stack_matches;
        }
    }

    fn menu_clicked(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        event: &mut crate::platform::MenuClickedEvent<'_>,
    ) -> Flow {
        crate::glue::items::filters::menu_clicked(host, event)
    }

    fn menu_removed(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        event: &mut crate::platform::MenuRemovedEvent<'_>,
    ) {
        crate::glue::items::filters::menu_removed(host, event);
    }

    /// The ghost slots take nothing from the cursor and give nothing up: the server's clicks
    /// copy into them, and the client's own prediction leaves them alone.
    fn menu_slot_rules(
        &self,
        _host: &dyn Host,
        event: &mut crate::platform::MenuSlotRulesEvent<'_>,
    ) {
        if event.menu == MENU && event.container == crate::platform::MenuContainer::Main {
            event.may_place = false;
            event.may_pickup = false;
        }
    }

    /// `HeldItemGhostItemMenu.canTakeItemForPickAll`: the double click's gather leaves the
    /// held schedule where it is.
    fn menu_pick_all(&self, host: &dyn Host, event: &mut crate::platform::MenuPickAllEvent<'_>) {
        crate::glue::items::filters::pick_all_keeps_the_held(host, event);
    }
}

pub fn tick_client(host: &mut dyn ClientHost) {
    OPEN.with_borrow_mut(|o| {
        if let Some(o) = o.as_mut() {
            // `LerpedFloat.tickChaser` with `Chaser.EXP` at 0.5.
            for c in &mut o.columns {
                c[0] = c[1];
                let d = c[2] - c[1];
                c[1] = if d.abs() < 1.0 / 128.0 {
                    c[2]
                } else {
                    c[1] + d * 0.5
                };
            }
        }
    });
    flush(host);
}

/// What the hooks left: the packets to send, then the close they asked for.
pub fn flush(host: &mut dyn ClientHost) {
    let (send, close) = LATER.with_borrow_mut(std::mem::take);
    for d in send {
        net::send_to_server(host, CHANNEL, &d);
    }
    if close && let Some(menu) = host.local_player().and_then(|p| p.container_menu(&*host)) {
        menu.close(host);
    }
}

/// Whether the schedule menu's screen is the one showing.
fn ours(menu: Option<&str>) -> bool {
    menu == Some(MENU) && OPEN.with_borrow(Option::is_some)
}

/// A menu slot of the open menu, as the client has it.
fn menu_slot(host: &dyn ClientHost, slot: usize) -> Option<ItemStack> {
    let menu = host.local_player()?.container_menu(host)?;
    menu.slot(host, slot).flatten()
}

/// The ghost slots, the menu's own before the player's.
const GHOST_SLOTS: usize = 2;

/// `ScheduleMenu.InactiveSlot.isActive` and `InactiveItemHandlerSlot.isActive`: the player's
/// inventory and as many ghost slots as the edited part offers are shown while a part is
/// edited, none otherwise.
fn place_slots(host: &dyn ClientHost, editing: Option<usize>) {
    for i in 0..GHOST_SLOTS {
        let at = editing.filter(|n| i < *n).map(|_| ghost_slot(0.0, 0.0, i));
        let _ = host.set_screen_slot(MENU, i, at);
    }
    // The player's slots follow the menu's own, the three rows and then the hotbar.
    for k in 0..create_engine::ghost_menu::PLAYER_SLOTS {
        let at = editing.map(|_| {
            inventory_slot(
                0.0,
                0.0,
                create_engine::ghost_menu::inventory_index(k) as u8,
            )
        });
        let _ = host.set_screen_slot(MENU, GHOST_SLOTS + k, at);
    }
}

const W: f32 = 256.0;
const H: f32 = 226.0;
const CARD_HEADER: f32 = 22.0;
const CARD_WIDTH: f32 = 195.0;
const SHEET: &str = "create:gui/schedule";
const SHEET_2: &str = "create:gui/schedule_2";

/// `AllGuiTextures.SCHEDULE_*` in `schedule.png`.
const CARD_DARK: [f32; 4] = [5.0, 233.0, 1.0, 1.0];
const CARD_MEDIUM: [f32; 4] = [6.0, 233.0, 1.0, 1.0];
const CARD_LIGHT: [f32; 4] = [7.0, 233.0, 1.0, 1.0];
const CARD_MOVE_UP: [f32; 4] = [51.0, 230.0, 12.0, 12.0];
const CARD_MOVE_DOWN: [f32; 4] = [65.0, 230.0, 12.0, 12.0];
const CARD_REMOVE: [f32; 4] = [51.0, 243.0, 12.0, 12.0];
const CARD_DUPLICATE: [f32; 4] = [65.0, 243.0, 12.0, 12.0];
const CARD_NEW: [f32; 4] = [79.0, 239.0, 16.0, 16.0];
const CONDITION_NEW: [f32; 4] = [96.0, 239.0, 19.0, 16.0];
const CONDITION_LEFT: [f32; 4] = [116.0, 239.0, 6.0, 16.0];
const CONDITION_LEFT_CLEAN: [f32; 4] = [147.0, 239.0, 2.0, 16.0];
const CONDITION_MIDDLE: [f32; 4] = [123.0, 239.0, 1.0, 16.0];
const CONDITION_ITEM: [f32; 4] = [125.0, 239.0, 18.0, 16.0];
const CONDITION_RIGHT: [f32; 4] = [144.0, 239.0, 2.0, 16.0];
const CONDITION_APPEND: [f32; 4] = [150.0, 245.0, 10.0, 10.0];
const STRIP_DARK: [f32; 4] = [5.0, 235.0, 3.0, 1.0];
const STRIP_LIGHT: [f32; 4] = [5.0, 237.0, 3.0, 1.0];
const STRIP_WAIT: [f32; 4] = [1.0, 239.0, 11.0, 16.0];
const STRIP_TRAVEL: [f32; 4] = [12.0, 239.0, 11.0, 16.0];
const STRIP_DOTTED: [f32; 4] = [23.0, 239.0, 11.0, 16.0];
const STRIP_END: [f32; 4] = [34.0, 239.0, 11.0, 16.0];
const STRIP_ACTION: [f32; 4] = [209.0, 239.0, 11.0, 16.0];
const POINTER: [f32; 4] = [185.0, 239.0, 21.0, 16.0];
const POINTER_OFFSCREEN: [f32; 4] = [171.0, 239.0, 13.0, 16.0];
const SCROLL_LEFT: [f32; 4] = [161.0, 247.0, 4.0, 8.0];
const SCROLL_RIGHT: [f32; 4] = [166.0, 247.0, 4.0, 8.0];
/// `SCHEDULE_EDITOR` in `schedule_2.png`, the data boxes in `display_link.png`.
const EDITOR: [f32; 4] = [0.0, 0.0, 256.0, 89.0];
const INACTIVE_SLOT: [f32; 4] = [0.0, 91.0, 18.0, 18.0];
const DATA_AREA_SPEECH: [f32; 4] = [8.0, 163.0, 5.0, 18.0];
const DATA_AREA_START: [f32; 4] = [0.0, 163.0, 2.0, 18.0];
const DATA_AREA: [f32; 4] = [3.0, 163.0, 1.0, 18.0];
const DATA_AREA_END: [f32; 4] = [5.0, 163.0, 2.0, 18.0];
/// `AllIcons`.
const I_CONFIRM: [f32; 2] = [0.0, 16.0];
const I_TRASH: [f32; 2] = [16.0, 0.0];
const I_REFRESH: [f32; 2] = [48.0, 16.0];
const I_PRIORITY_VERY_HIGH: [f32; 2] = [112.0, 0.0];
const I_PRIORITY_LOW: [f32; 2] = [80.0, 0.0];

fn corner(size: [f32; 2]) -> (f32, f32) {
    (((size[0] - W) / 2.0).floor(), ((size[1] - H) / 2.0).floor())
}

fn sprite(draw: &mut dyn DrawContext, sheet: &str, src: [f32; 4], at: [f32; 2]) {
    draw.sprite(sheet, src, [at[0], at[1], src[2], src[3]], None);
}

/// `UIRenderHelper.drawStretched`.
fn stretched(draw: &mut dyn DrawContext, src: [f32; 4], rect: [f32; 4]) {
    draw.sprite(SHEET, src, rect, None);
}

fn item(host: &dyn ClientHost, id: &str) -> Option<crate::platform::ItemKey> {
    crate::platform::Identifier::parse(id)
        .ok()
        .and_then(|i| host.item_key(&i))
}

/// A stack of the item `id`.
fn stack_named(host: &dyn ClientHost, id: &str) -> Option<ItemStack> {
    item(host, id).map(ItemStack::of)
}

/// A ghost slot's stack from the bytes a condition keeps.
fn ghost(host: &dyn ClientHost, s: &Stack) -> Option<ItemStack> {
    if s.is_empty() {
        None
    } else {
        stack_of(host, s)
    }
}

fn two(v: i32) -> String {
    format!("{v:02}")
}

/// `TimeOfDayCondition.getDigitalDisplay`.
fn digital(host: &dyn ClientHost, hour: i32, minute: i32) -> String {
    let h12 = if hour % 12 == 0 { 12 } else { hour % 12 };
    let ampm = tr(
        host,
        if hour > 11 {
            "create.generic.daytime.pm"
        } else {
            "create.generic.daytime.am"
        },
        &[],
    );
    tr(
        host,
        "create.schedule.condition.time_of_day.digital_format",
        &[h12.to_string(), hour.to_string(), two(minute), ampm],
    )
}

fn unknown_label(host: &dyn ClientHost, p: &Part) -> String {
    if p.id.is_empty() {
        tr(host, crate::glue::lang::SCHEDULE_UNKNOWN_PART, &[])
    } else {
        p.id.clone()
    }
}

fn unknown_reason(host: &dyn ClientHost, p: &Part) -> Vec<String> {
    vec![
        unknown_label(host, p),
        tr(host, crate::glue::lang::SCHEDULE_UNKNOWN_PART_REASON, &[]),
    ]
}

/// `getSummary`: the item drawn in a field and its text.
fn summary(host: &dyn ClientHost, f: &Field) -> (Option<ItemStack>, String) {
    let named = |id: &str| stack_named(host, id);
    if let Some((editor, p)) = f.addon() {
        let text = match editor.summary {
            Some(write) => {
                let data = data_of(p);
                let text =
                    Role::ScheduleSummary
                        .call(Id::on(&p.id, f.kind().name()), "summary", || write(&data));
                text.map(|t| host.text_string(&t))
            }
            None => None,
        };
        let text = text.unwrap_or_else(|| type_name(host, f));
        return (editor.icon.and_then(named), text);
    }
    match f {
        Field::Instruction(Instruction::Destination(t)) => {
            (named("create:track_station"), t.clone())
        }
        Field::Instruction(Instruction::DeliverPackages) => (
            named("create:white_postbox"),
            tr(host, "create.schedule.instruction.package_delivery", &[]),
        ),
        Field::Instruction(Instruction::FetchPackages(_)) => (
            named("create:cardboard_package_12x12"),
            tr(host, "create.schedule.instruction.package_retrieval", &[]),
        ),
        Field::Instruction(Instruction::Rename(t)) => (named("minecraft:name_tag"), t.clone()),
        Field::Instruction(Instruction::Throttle(v)) => (named("create:controls"), format!("{v}%")),
        Field::Instruction(Instruction::Addon(p)) => (None, unknown_label(host, p)),
        Field::Condition(c) => match *c {
            // `CargoThresholdCondition.getSummary`: the item, the operator and the threshold
            // with its unit.
            Condition::ItemThreshold {
                op,
                threshold,
                stacks,
                ref item,
            } => (
                ghost(host, item),
                format!(
                    "{} {threshold}{}",
                    op.symbol(),
                    if stacks { "\u{25A4}" } else { "" }
                ),
            ),
            Condition::FluidThreshold {
                op,
                threshold,
                ref item,
            } => (ghost(host, item), format!("{} {threshold}b", op.symbol())),
            Condition::RedstoneLink { inverted, .. } => (
                named("create:redstone_link"),
                tr(
                    host,
                    if inverted {
                        "create.schedule.condition.redstone_link_off"
                    } else {
                        "create.schedule.condition.redstone_link_on"
                    },
                    &[],
                ),
            ),
            Condition::Unloaded => (None, tr(host, "create.schedule.condition.unloaded", &[])),
            Condition::Delay { value, unit } => (
                None,
                tr(
                    host,
                    "create.schedule.condition.delay_short",
                    &[format!("{value}{}", unit.suffix())],
                ),
            ),
            Condition::Idle { value, unit } => (
                None,
                tr(
                    host,
                    "create.schedule.condition.idle_short",
                    &[format!("{value}{}", unit.suffix())],
                ),
            ),
            Condition::TimeOfDay { hour, minute, .. } => {
                (named("minecraft:clock"), digital(host, hour, minute))
            }
            Condition::PlayerCount { count, .. } => (
                named("create:yellow_seat"),
                tr(
                    host,
                    if count == 1 {
                        "create.schedule.condition.player_count.summary"
                    } else {
                        "create.schedule.condition.player_count.summary_plural"
                    },
                    &[count.to_string()],
                ),
            ),
            Condition::Powered => (None, tr(host, "create.schedule.condition.powered", &[])),
            Condition::Addon(ref p) => (None, unknown_label(host, p)),
        },
    }
}

/// `getFieldSize`.
fn field_size(draw: &dyn DrawContext, min: f32, s: &(Option<ItemStack>, String)) -> f32 {
    (draw.text_width(&s.1) + if s.0.is_some() { 20.0 } else { 0.0 } + 16.0).max(min)
}

/// `renderInput`: a field with its item and text; its width.
fn render_input(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    s: &(Option<ItemStack>, String),
    at: [f32; 2],
    clean: bool,
    min: f32,
) -> f32 {
    let size = field_size(&*draw, min, s).min(150.0);
    stretched(draw, CONDITION_MIDDLE, [at[0], at[1], size, 16.0]);
    if clean {
        sprite(draw, SHEET, CONDITION_LEFT_CLEAN, at);
    } else {
        sprite(draw, SHEET, CONDITION_LEFT, [at[0] - 3.0, at[1]]);
    }
    sprite(draw, SHEET, CONDITION_RIGHT, [at[0] + size - 2.0, at[1]]);
    if let Some(stack) = &s.0 {
        sprite(draw, SHEET, CONDITION_ITEM, [at[0] + 3.0, at[1]]);
        draw.item_stack(stack, [at[0] + 4.0, at[1]], 16.0);
    }
    let _ = host;
    let x = if s.0.is_some() { 28.0 } else { 8.0 };
    let mut text = s.1.clone();
    while draw.text_width(&text) > 120.0 {
        text.pop();
    }
    draw.text(&text, [at[0] + x, at[1] + 4.0], 0xFFF2_F2EE, true);
    size
}

fn card_height(e: &Entry) -> f32 {
    let rows = e.conditions.iter().map(Vec::len).max().unwrap_or(0) as f32;
    CARD_HEADER
        + if e.shows_conditions(KNOWN) {
            24.0 + rows * 18.0
        } else {
            4.0
        }
}

fn column_width(host: &dyn ClientHost, draw: &dyn DrawContext, g: &[Condition]) -> f32 {
    g.iter()
        .map(|c| field_size(draw, 32.0, &summary(host, &Field::Condition(c.clone()))))
        .fold(0.0, f32::max)
}

/// `getConditionColumnWidth` for each of `e`'s columns, measured as the client's font does.
fn column_widths(host: &dyn ClientHost, e: &Entry) -> Vec<f32> {
    e.conditions
        .iter()
        .map(|g| {
            g.iter()
                .map(|c| {
                    let s = summary(host, &Field::Condition(c.clone()));
                    let tw = host.text_width(&crate::platform::Text::literal(s.1.as_str())) as f32;
                    (tw + if s.0.is_some() { 20.0 } else { 0.0 } + 16.0).max(32.0)
                })
                .fold(0.0, f32::max)
        })
        .collect()
}

/// `isConditionAreaScrollable`.
fn scrollable(widths: &[f32]) -> bool {
    26.0 + widths.iter().map(|w| w + 10.0).sum::<f32>() + 16.0 > CARD_WIDTH - 26.0
}

/// `getConditionScroll`: how far `widths`' columns are scrolled at column index `index`.
fn column_scroll(widths: &[f32], mut index: f32) -> f32 {
    let mut out = 0.0;
    for w in widths {
        let part = index.min(1.0);
        out += (w + 10.0) * part;
        index -= part;
    }
    out
}

impl Open {
    /// Entry `i`'s column chaser (`horizontalScrolls.get(i)`), at rest at 0 until scrolled.
    fn column(&self, i: usize) -> [f32; 3] {
        self.columns.get(i).copied().unwrap_or([0.0; 3])
    }

    fn chase_column(&mut self, i: usize, target: f32) {
        if self.columns.len() <= i {
            self.columns.resize(i + 1, [0.0; 3]);
        }
        self.columns[i][2] = target;
    }
}

/// `renderBg`, `renderSchedule` and the editor over it, under the menu's slots; the slots follow
/// where `place_slots` puts them.
fn screen_draw(
    host: &dyn ClientHost,
    frame: crate::platform::MenuScreenFrame<'_>,
    draw: &mut dyn DrawContext,
) {
    let mouse = frame.pointer.map(|p| p as f32);
    let size = draw.size();
    OPEN.with_borrow_mut(|o| {
        let Some(o) = o.as_mut() else {
            return;
        };
        o.size = size;
        place_slots(host, o.editing.as_ref().map(|e| slots_of(&e.field)));
        let mut tips = Vec::new();
        draw_schedule(host, draw, o, mouse, &mut tips);
        let mut editor_tips = EditorTip::default();
        if o.editing.is_some() {
            draw_editor(host, draw, o, mouse, &mut editor_tips);
        }
        o.tips = tips;
        o.editor_tips = editor_tips;
    });
}

/// The tooltips of the background pass, over the slots, and the stations offered over them. The
/// editor's tooltips replace the schedule's.
pub fn screen_render_post(_host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
    if !ours(event.screen.menu) {
        return;
    }
    let mouse = event.screen.mouse;
    let draw = &mut *event.draw;
    OPEN.with_borrow_mut(|o| {
        let Some(o) = o.as_mut() else {
            return;
        };
        let editor_tips = std::mem::take(&mut o.editor_tips);
        let tips = std::mem::take(&mut o.tips);
        if let Some(ed) = &o.editing {
            if !editor_tips.lines.is_empty() {
                let _ = draw.gui_tooltip(&editor_tips.lines, editor_tips.at.unwrap_or(mouse));
            }
            draw_offered(draw, ed, corner(o.size));
        } else if !tips.is_empty() {
            tooltip(draw, &tips, mouse);
        }
    });
}

/// An empty ghost slot's hint (`ScheduleScreen.renderForeground`): what the part wants there.
fn screen_tooltip(
    host: &dyn ClientHost,
    _frame: crate::platform::MenuScreenFrame<'_>,
    slot: Option<u32>,
    out: &mut Vec<(Text, u32)>,
) {
    let Some(i) = slot.map(|s| s as usize).filter(|i| *i < GHOST_SLOTS) else {
        return;
    };
    if !out.is_empty() || menu_slot(host, i).is_some() {
        return;
    }
    OPEN.with_borrow(|o| {
        let Some(Editing {
            field: Field::Condition(c),
            ..
        }) = o.as_ref().and_then(|o| o.editing.as_ref())
        else {
            return;
        };
        out.extend(
            slot_tip(host, c, i)
                .into_iter()
                .map(|l| (Text::literal(l), 0xFFFF_FFFF)),
        );
    });
}

/// `renderBg` and `renderSchedule`.
fn draw_schedule(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    o: &Open,
    mouse: [f32; 2],
    tips: &mut Vec<String>,
) {
    let (left, top) = corner(o.size);
    sprite(draw, SHEET, [0.0, 0.0, W, H], [left, top]);
    let title = tr(host, "item.create.schedule", &[]);
    let center = left + ((W - 8.0) / 2.0).floor();
    let tw = draw.text_width(&title);
    draw.text(
        &title,
        [center - (tw / 2.0).floor(), top + 4.0],
        0xFF50_5050,
        false,
    );
    stretched(draw, STRIP_DARK, [left + 33.0, top + 16.0, 3.0, 173.0]);
    let s = &o.schedule;
    let mut y_offset = 25.0;
    let scroll = -o.scroll;
    let partial = crate::glue::stock::keeper::partial_tick();
    // The cards are cut to the list (`enableScissor(leftPos + 16, topPos + 16, leftPos + 236,
    // topPos + 189)`).
    let _ = draw.with_scissor([left + 16.0, top + 16.0, 220.0, 173.0], &mut |draw| {
        for i in 0..=s.entries.len() {
            if s.saved_progress == i && !s.entries.is_empty() {
                let expected = scroll + y_offset + 4.0;
                let actual = expected.clamp(18.0, 170.0);
                let pointer = if expected == actual {
                    POINTER
                } else {
                    POINTER_OFFSCREEN
                };
                sprite(draw, SHEET, pointer, [left, top + actual]);
            }
            if i == 0 || s.entries.is_empty() {
                stretched(
                    draw,
                    STRIP_LIGHT,
                    [left + 33.0, top + 16.0 + scroll, 3.0, 10.0],
                );
            }
            if i == s.entries.len() {
                if i > 0 {
                    y_offset += 9.0;
                }
                sprite(
                    draw,
                    SHEET,
                    STRIP_END,
                    [left + 29.0, top + y_offset + scroll],
                );
                sprite(
                    draw,
                    SHEET,
                    CARD_NEW,
                    [left + 43.0, top + y_offset + scroll],
                );
                break;
            }
            let e = &s.entries[i];
            let h = card_height(e);
            let card_y = y_offset;
            draw_entry(host, draw, s, i, [left + 25.0, top + card_y + scroll]);
            y_offset += h;
            if i + 1 < s.entries.len() {
                sprite(
                    draw,
                    SHEET,
                    STRIP_DOTTED,
                    [left + 29.0, top + y_offset - 3.0 + scroll],
                );
                y_offset += 10.0;
            }
            if !e.shows_conditions(KNOWN) {
                continue;
            }
            // The conditions, scrolled across and cut to the card (`enableScissor(leftPos + 43,
            // 0, leftPos + 204, 400)` inside the list's).
            let widths = column_widths(host, e);
            let c = o.column(i);
            let index = c[0] + (c[1] - c[0]) * partial;
            let _ = draw.with_scissor([left + 43.0, 0.0, 161.0, 400.0], &mut |draw| {
                draw_conditions(
                    host,
                    draw,
                    e,
                    [left + 25.0, top + card_y + scroll],
                    column_scroll(&widths, index),
                    h,
                );
            });
            if scrollable(&widths) {
                let center = ((h - 8.0 + CARD_HEADER) / 2.0).floor();
                if c[2] != 0.0 {
                    sprite(
                        draw,
                        SHEET,
                        SCROLL_LEFT,
                        [left + 40.0, top + card_y + scroll + center],
                    );
                }
                if c[2] != (e.conditions.len() as f32 - 1.0) {
                    sprite(
                        draw,
                        SHEET,
                        SCROLL_RIGHT,
                        [left + 203.0, top + card_y + scroll + center],
                    );
                }
            }
        }
    });
    draw.fill_gradient([left + 16.0, top + 16.0, 220.0, 10.0], 0x7700_0000, 0);
    draw.fill_gradient([left + 16.0, top + 179.0, 220.0, 10.0], 0, 0x7700_0000);
    // The buttons (hidden while editing).
    if o.editing.is_none() {
        let c = [left + W - 42.0, top + H - 30.0];
        icon_button(
            draw,
            c,
            I_CONFIRM,
            true,
            inside([c[0], c[1], 18.0, 18.0], mouse),
        );
        let b = [left + 21.0, top + 196.0];
        let hovered = inside([b[0], b[1], 18.0, 18.0], mouse);
        if s.cyclic && !hovered {
            // `IconButton.green`: `BUTTON_GREEN`.
            draw.sprite(
                "create:gui/widgets",
                [72.0, 0.0, 18.0, 18.0],
                [b[0], b[1], 18.0, 18.0],
                None,
            );
            draw.sprite(
                "create:gui/icons",
                [I_REFRESH[0], I_REFRESH[1], 16.0, 16.0],
                [b[0] + 1.0, b[1] + 1.0, 16.0, 16.0],
                None,
            );
        } else {
            icon_button(draw, b, I_REFRESH, true, hovered);
        }
        if hovered {
            tips.push(tr(host, "create.schedule.loop", &[]));
            tips.push(tr(
                host,
                if s.cyclic {
                    "create.gui.schematicannon.optionEnabled"
                } else {
                    "create.gui.schematicannon.optionDisabled"
                },
                &[],
            ));
            tips.push(tr(host, "create.schedule.loop1", &[]));
            tips.push(tr(host, "create.schedule.loop2", &[]));
        }
        let r = [left + 45.0, top + 196.0];
        let hovered = inside([r[0], r[1], 18.0, 18.0], mouse);
        icon_button(draw, r, I_PRIORITY_VERY_HIGH, s.saved_progress > 0, hovered);
        if hovered {
            tips.push(tr(host, "create.schedule.reset", &[]));
        }
        let k = [left + 63.0, top + 196.0];
        let hovered = inside([k[0], k[1], 18.0, 18.0], mouse);
        icon_button(draw, k, I_PRIORITY_LOW, s.entries.len() > 1, hovered);
        if hovered {
            tips.push(tr(host, "create.schedule.skip", &[]));
        }
        if tips.is_empty()
            && let Some(t) = action(host, o, mouse, None)
        {
            tips.extend(t);
        }
    }
    // The schedule itself, three times as large, beside the window.
    if let Some(k) = item(host, "create:schedule") {
        draw.item(k, [left + W, top + H - 56.0], 48.0);
    }
}

/// `renderScheduleEntry` and `renderScheduleConditions` for entry `i` at `at`.
fn draw_entry(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    s: &Schedule,
    i: usize,
    at: [f32; 2],
) {
    let e = &s.entries[i];
    let h = card_height(e);
    let (x, y) = (at[0], at[1]);
    let conditions = e.shows_conditions(KNOWN);
    stretched(draw, CARD_LIGHT, [x, y + 1.0, CARD_WIDTH, h - 2.0]);
    stretched(draw, CARD_LIGHT, [x + 1.0, y, CARD_WIDTH - 2.0, h]);
    stretched(
        draw,
        CARD_DARK,
        [x + 1.0, y + 1.0, CARD_WIDTH - 2.0, h - 2.0],
    );
    stretched(
        draw,
        CARD_MEDIUM,
        [x + 2.0, y + 2.0, CARD_WIDTH - 4.0, h - 4.0],
    );
    stretched(
        draw,
        if conditions { CARD_LIGHT } else { CARD_MEDIUM },
        [x + 2.0, y + 2.0, CARD_WIDTH - 4.0, CARD_HEADER],
    );
    sprite(draw, SHEET, CARD_REMOVE, [x + CARD_WIDTH - 14.0, y + 2.0]);
    sprite(
        draw,
        SHEET,
        CARD_DUPLICATE,
        [x + CARD_WIDTH - 14.0, y + h - 14.0],
    );
    if i > 0 {
        sprite(
            draw,
            SHEET,
            CARD_MOVE_UP,
            [x + CARD_WIDTH, y + CARD_HEADER - 14.0],
        );
    }
    if i + 1 < s.entries.len() {
        sprite(
            draw,
            SHEET,
            CARD_MOVE_DOWN,
            [x + CARD_WIDTH, y + CARD_HEADER],
        );
    }
    stretched(draw, STRIP_LIGHT, [x + 8.0, y, 3.0, h + 10.0]);
    sprite(
        draw,
        SHEET,
        if conditions {
            STRIP_TRAVEL
        } else {
            STRIP_ACTION
        },
        [x + 4.0, y + 6.0],
    );
    if conditions {
        sprite(draw, SHEET, STRIP_WAIT, [x + 4.0, y + 28.0]);
    }
    let sum = summary(host, &Field::Instruction(e.instruction.clone()));
    render_input(host, draw, &sum, [x + 26.0, y + 5.0], false, 100.0);
}

/// `renderScheduleConditions` for entry `e`'s card at `at`, its columns scrolled `shift` across.
fn draw_conditions(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    e: &Entry,
    at: [f32; 2],
    shift: f32,
    h: f32,
) {
    let (x, y) = (at[0] - shift, at[1]);
    let mut x_offset = 26.0;
    for g in &e.conditions {
        let w = column_width(host, &*draw, g);
        for (r, c) in g.iter().enumerate() {
            let sum = summary(host, &Field::Condition(c.clone()));
            render_input(
                host,
                draw,
                &sum,
                [x + x_offset, y + 29.0 + r as f32 * 18.0],
                r != 0,
                w,
            );
        }
        if e.instruction.supports_conditions_with(KNOWN) {
            sprite(
                draw,
                SHEET,
                CONDITION_APPEND,
                [
                    x + x_offset + ((w - 10.0) / 2.0).floor(),
                    y + 29.0 + g.len() as f32 * 18.0,
                ],
            );
        }
        x_offset += w + 10.0;
    }
    if e.instruction.supports_conditions_with(KNOWN) {
        sprite(draw, SHEET, CONDITION_NEW, [x + x_offset - 3.0, y + 29.0]);
    }
    // Shadows at the card's edges when the columns don't fit across it (the gradients turned
    // a quarter: dark at the left edge and at the right).
    if x_offset + 16.0 > CARD_WIDTH - 26.0 {
        let (cx, band) = (at[0], [y + 2.0 + CARD_HEADER, h - 4.0 - CARD_HEADER]);
        for (gx, from, to) in [
            (cx + 18.0, 0x4400_0000u32, 0u32),
            (cx + CARD_WIDTH - 26.0, 0, 0x4400_0000),
        ] {
            for k in 0..10 {
                let t = (k as f32 + 0.5) / 10.0;
                let a = ((from >> 24) as f32 * (1.0 - t) + (to >> 24) as f32 * t) as u32;
                draw.fill([gx + k as f32, band[0], 1.0, band[1]], a << 24);
            }
        }
    }
}

/// What a click at `mouse` does on the schedule (`action`): with `click` None only its
/// tooltip; else the change. The tooltip's lines.
fn action(
    host: &dyn ClientHost,
    o: &Open,
    mouse: [f32; 2],
    click: Option<(u8, &mut Vec<Change>)>,
) -> Option<Vec<String>> {
    let (left, top) = corner(o.size);
    let mut x = mouse[0] - left - 25.0;
    let mut y = mouse[1] - top - 25.0;
    if !(0.0..205.0).contains(&x) || !(0.0..173.0).contains(&y) {
        return None;
    }
    y += o.scroll;
    let entries = &o.schedule.entries;
    let lmb = tr(host, "create.gui.schedule.lmb_edit", &[]);
    let rmb = tr(host, "create.gui.schedule.rmb_remove", &[]);
    let mut out = click;
    let right_click = out.as_ref().is_some_and(|(b, _)| *b == 1);
    let mut push = |c: Change, button: u8| {
        if let Some((b, list)) = out.as_mut()
            && *b == button
        {
            list.push(c);
        }
    };
    for (i, e) in entries.iter().enumerate() {
        let h = card_height(e);
        if y >= h + 5.0 {
            y -= h + 10.0;
            if y < 0.0 {
                return None;
            }
            continue;
        }
        let sum = summary(host, &Field::Instruction(e.instruction.clone()));
        // `getFieldSize(100, ...)` with a font: the draw context isn't here, so the width is
        // measured as the client's font does.
        let text_w = host.text_width(&crate::platform::Text::literal(sum.1.as_str())) as f32;
        let field = (text_w + 20.0 + 16.0).max(100.0);
        if x > 25.0 && x <= 25.0 + field && y > 4.0 && y <= 20.0 {
            if let Some(p) = e.instruction.addon()
                && edited(PartKind::Instruction, p).is_none()
            {
                return Some(unknown_reason(host, p));
            }
            push(Change::Edit(Target::Instruction(i)), 0);
            return Some(vec![
                tr(host, &type_key("instruction", e.instruction.id()), &[]),
                String::new(),
                lmb,
            ]);
        }
        if x > 180.0 && x <= 192.0 {
            if y > 0.0 && y <= 14.0 {
                if opaque(e) {
                    push(Change::Remove(i), 0);
                    return Some(vec![tr(
                        host,
                        crate::glue::lang::SCHEDULE_REMOVE_UNKNOWN_ENTRY,
                        &[],
                    )]);
                }
                push(Change::Remove(i), 0);
                return Some(vec![tr(host, "create.gui.schedule.remove_entry", &[])]);
            }
            if y > h - 14.0 {
                if opaque(e) {
                    return Some(vec![tr(
                        host,
                        crate::glue::lang::SCHEDULE_DUPLICATE_UNKNOWN,
                        &[],
                    )]);
                }
                push(Change::Duplicate(i), 0);
                return Some(vec![tr(host, "create.gui.schedule.duplicate", &[])]);
            }
        }
        if x > 194.0 {
            if y > 7.0 && y <= 20.0 && i > 0 {
                push(Change::Move(i, i - 1), 0);
                return Some(vec![tr(host, "create.gui.schedule.move_up", &[])]);
            }
            if y > 20.0 && y <= 33.0 && i + 1 < entries.len() {
                push(Change::Move(i, i + 1), 0);
                return Some(vec![tr(host, "create.gui.schedule.move_down", &[])]);
            }
        }
        let widths = column_widths(host, e);
        let center = ((h - 8.0 + CARD_HEADER) / 2.0).floor();
        if y > center - 1.0 && y <= center + 7.0 && scrollable(&widths) {
            let target = o.column(i)[2];
            if x > 12.0 && x <= 19.0 && target != 0.0 {
                push(Change::Column(i, target - 1.0), 0);
                return Some(Vec::new());
            }
            if x > 177.0 && x <= 184.0 && target != e.conditions.len() as f32 - 1.0 {
                push(Change::Column(i, target + 1.0), 0);
                return Some(Vec::new());
            }
        }
        if !e.shows_conditions(KNOWN) {
            return None;
        }
        x -= 18.0;
        y -= 28.0;
        if x < 0.0 || y < 0.0 || x > 160.0 {
            return None;
        }
        x += column_scroll(&widths, o.column(i)[1]) - 8.0;
        for (j, g) in e.conditions.iter().enumerate() {
            if x < 0.0 {
                return None;
            }
            let w = widths[j];
            if x >= w {
                x -= w + 10.0;
                continue;
            }
            let row = (y / 18.0).floor() as i32;
            if row >= 0 && (row as usize) < g.len() {
                let row = row as usize;
                let c = &g[row];
                let can_remove = e.can_remove_condition(j, KNOWN);
                if let Some(p) = c.addon()
                    && edited(PartKind::Condition, p).is_none()
                {
                    let mut lines = unknown_reason(host, p);
                    if can_remove {
                        lines.push(String::new());
                        lines.push(tr(
                            host,
                            crate::glue::lang::SCHEDULE_REMOVE_UNKNOWN_CONDITION,
                            &[],
                        ));
                        lines.push(rmb);
                        if right_click {
                            push(Change::RemoveCondition(i, j, row), 1);
                        }
                    }
                    return Some(lines);
                }
                let mut lines = vec![tr(host, "create.schedule.condition_type", &[])];
                lines.extend(title_lines(host, c));
                lines.push(String::new());
                lines.push(lmb);
                if can_remove {
                    lines.push(rmb);
                    push(Change::RemoveCondition(i, j, row), 1);
                }
                push(
                    Change::Edit(Target::Condition {
                        entry: i,
                        col: j,
                        row,
                    }),
                    0,
                );
                return Some(lines);
            }
            let n = g.len() as f32;
            if e.instruction.supports_conditions_with(KNOWN)
                && y > 18.0 * n
                && y <= 18.0 * n + 10.0
                && x >= w / 2.0 - 5.0
                && x < w / 2.0 + 5.0
            {
                push(
                    Change::Edit(Target::AppendCondition { entry: i, col: j }),
                    0,
                );
                return Some(vec![tr(host, "create.gui.schedule.add_condition", &[])]);
            }
            return None;
        }
        if !e.instruction.supports_conditions_with(KNOWN) || x < 0.0 || x > 15.0 || y > 20.0 {
            return None;
        }
        push(Change::Edit(Target::NewGroup { entry: i }), 0);
        return Some(vec![tr(
            host,
            "create.gui.schedule.alternative_condition",
            &[],
        )]);
    }
    if x < 18.0 || x > 33.0 || y > 14.0 {
        return None;
    }
    push(Change::Edit(Target::NewEntry), 0);
    Some(vec![tr(host, "create.gui.schedule.add_entry", &[])])
}

/// The name of a part's type (`IScheduleInput.getTitleAs`, `Schedule.getTypeOptions`).
fn type_name(host: &dyn ClientHost, f: &Field) -> String {
    let (kind, id) = match f {
        Field::Instruction(i) => ("instruction", i.id()),
        Field::Condition(c) => ("condition", c.id()),
    };
    tr(host, &type_key(kind, id), &[])
}

fn type_key(kind: &str, id: &str) -> String {
    let (namespace, path) = id.split_once(':').unwrap_or(("create", id));
    format!("{namespace}.schedule.{kind}.{path}")
}

/// `getTitleAs`: a condition's lines in its tooltip.
fn title_lines(host: &dyn ClientHost, c: &Condition) -> Vec<String> {
    let name = |s: &Stack| {
        ghost(host, s).map_or_else(
            || tr(host, "create.schedule.condition.threshold.anything", &[]),
            |st| {
                let id = st.item().name(host);
                if matches!(
                    id.as_str(),
                    "create:filter" | "create:attribute_filter" | "create:package_filter"
                ) {
                    tr(
                        host,
                        "create.schedule.condition.threshold.matching_content",
                        &[],
                    )
                } else {
                    crate::glue::item_name(host, &st)
                }
            },
        )
    };
    let holds = |op: Op| {
        tr(
            host,
            "create.schedule.condition.threshold.train_holds",
            &[tr(
                host,
                &format!("create.schedule.condition.threshold.{}", op.key()),
                &[],
            )],
        )
    };
    match c {
        Condition::ItemThreshold {
            op,
            threshold,
            stacks,
            item,
        } => vec![
            holds(*op),
            tr(
                host,
                "create.schedule.condition.threshold.x_units_of_item",
                &[
                    threshold.to_string(),
                    tr(
                        host,
                        if *stacks {
                            "create.schedule.condition.threshold.stacks"
                        } else {
                            "create.schedule.condition.threshold.items"
                        },
                        &[],
                    ),
                    name(item),
                ],
            ),
        ],
        Condition::FluidThreshold {
            op,
            threshold,
            item,
        } => vec![
            holds(*op),
            tr(
                host,
                "create.schedule.condition.threshold.x_units_of_item",
                &[
                    threshold.to_string(),
                    tr(host, "create.schedule.condition.threshold.buckets", &[]),
                    name(item),
                ],
            ),
        ],
        Condition::RedstoneLink { freq, inverted } => {
            let freq_name = |s: &Stack| {
                ghost(host, s).map_or_else(
                    || tr(host, "block.minecraft.air", &[]),
                    |st| crate::glue::item_name(host, &st),
                )
            };
            vec![
                tr(
                    host,
                    if *inverted {
                        "create.schedule.condition.redstone_link.frequency_unpowered"
                    } else {
                        "create.schedule.condition.redstone_link.frequency_powered"
                    },
                    &[],
                ),
                format!(" #1 {}", freq_name(&freq[0])),
                format!(" #2 {}", freq_name(&freq[1])),
            ]
        }
        Condition::Addon(p) if edited(PartKind::Condition, p).is_none() => unknown_reason(host, p),
        _ => vec![tr(host, &type_key("condition", c.id()), &[])],
    }
}

/// `getSecondLineTooltip`: what an empty ghost slot says.
fn slot_tip(host: &dyn ClientHost, c: &Condition, slot: usize) -> Vec<String> {
    match c {
        Condition::RedstoneLink { .. } => vec![tr(
            host,
            if slot == 0 {
                "create.logistics.firstFrequency"
            } else {
                "create.logistics.secondFrequency"
            },
            &[],
        )],
        _ => (1..=3)
            .map(|n| {
                let suffix = if n == 1 {
                    String::new()
                } else {
                    format!("_{n}")
                };
                tr(
                    host,
                    &format!("create.schedule.condition.threshold.place_item{suffix}"),
                    &[],
                )
            })
            .collect(),
    }
}

/// A change a click asks for.
enum Change {
    Edit(Target),
    Remove(usize),
    Duplicate(usize),
    Move(usize, usize),
    RemoveCondition(usize, usize, usize),
    /// Entry `i`'s columns chased to a column index.
    Column(usize, f32),
}

fn apply(host: &dyn ClientHost, o: &mut Open, change: Change) {
    match change {
        Change::Column(i, target) => {
            o.chase_column(i, target);
            return;
        }
        // These `init()` the screen again, which starts every column scroll at 0.
        Change::Remove(i) => {
            let parts: Vec<Part> = o.schedule.entries[i].addon_parts().cloned().collect();
            o.removed.extend(parts);
            o.schedule.entries.remove(i);
            o.columns.clear();
        }
        Change::Duplicate(i) => {
            let e = o.schedule.entries[i].clone();
            o.schedule.entries.insert(i, e);
            o.columns.clear();
        }
        Change::Move(a, b) => {
            let e = o.schedule.entries.remove(a);
            o.schedule.entries.insert(b, e);
            o.columns.clear();
        }
        Change::RemoveCondition(i, j, row) => {
            if let Some(p) = o.schedule.entries[i].conditions[j][row].addon().cloned() {
                o.removed.push(p);
            }
            let groups = &mut o.schedule.entries[i].conditions;
            groups[j].remove(row);
            if groups[j].is_empty() {
                groups.remove(j);
            }
        }
        Change::Edit(target) => {
            let s = &mut o.schedule;
            // `startEditing`: a copy of what is clicked, or a new part of Create's defaults.
            let (field, allow_delete) = match target {
                Target::NewEntry => (Field::Instruction(Instruction::default()), true),
                Target::Instruction(i) => {
                    (Field::Instruction(s.entries[i].instruction.clone()), false)
                }
                Target::Condition { entry, col, row } => {
                    let e = &s.entries[entry];
                    let can_remove = e.can_remove_condition(col, KNOWN);
                    (Field::Condition(e.conditions[col][row].clone()), can_remove)
                }
                Target::AppendCondition { .. } | Target::NewGroup { .. } => (
                    Field::Condition(Condition::of("delay").unwrap_or(Condition::Powered)),
                    true,
                ),
            };
            // `startEditing`: the ghost slots take the part's stacks.
            let ghosts = match &field {
                Field::Condition(c) => [0, 1].map(|i| c.item(i).and_then(|b| ghost(host, b))),
                Field::Instruction(_) => [None, None],
            };
            LATER.with_borrow_mut(|l| l.0.push(encode_ghosts(host, &ghosts)));
            let number = EDITS.get().wrapping_add(1);
            EDITS.set(number);
            let stacks = ghosts.map(|g| held_bytes(host, g.as_ref()));
            // At once: a click may come before the next frame.
            place_slots(host, Some(slots_of(&field)));
            let mut editing = Editing {
                field,
                target,
                allow_delete,
                typing: false,
                text: TextEdit::default(),
                viable: Vec::new(),
                offer: Offer::default(),
                ghosts: Edited::new(number, stacks.to_vec()),
            };
            editing.fill_box(&o.schedule, &o.stations);
            o.editing = Some(editing);
        }
    }
    let n = o.schedule.entries.len();
    o.schedule.saved_progress = if n == 0 {
        0
    } else {
        o.schedule.saved_progress.min(n - 1)
    };
}

/// The editor's confirm button, or Enter: the part is kept with the ghost slots' stacks, at once
/// or when the server has said what they are.
fn confirm_editor(host: &dyn ClientHost, o: &mut Open) {
    let Some(ed) = o.editing.as_mut() else {
        return;
    };
    if slots_of(&ed.field) == 0 {
        close_editor(o, Some(&[]));
        return;
    }
    let shown: Vec<Stack> = (0..GHOST_SLOTS)
        .map(|i| held_bytes(host, menu_slot(host, i).as_ref()))
        .collect();
    match ed.ghosts.confirm(&shown) {
        Confirm::Take(stacks) => {
            close_editor(o, Some(&stacks));
        }
        Confirm::Ask(number) => {
            let mut ask = vec![CONFIRM];
            put_i32(&mut ask, number);
            LATER.with_borrow_mut(|l| l.0.push(ask));
        }
        Confirm::Wait => {}
    }
}

/// The server said what the ghost slots held when the part was confirmed.
pub fn server_message(data: &[u8]) {
    let Some((number, held)) = decode_held(data) else {
        return;
    };
    OPEN.with_borrow_mut(|o| {
        let Some(o) = o.as_mut() else {
            return;
        };
        let ghosts = o.editing.as_ref().map(|e| &e.ghosts);
        if let Some(stacks) = ghosts.and_then(|g| g.answered(number, held)) {
            close_editor(o, Some(&stacks));
        }
    });
}

/// `ScheduleEditPacket`, with the next messages sent.
fn send_schedule(open: &Open, unanswered: Option<Unanswered>) {
    LATER.with_borrow_mut(|l| {
        let edit = encode(open.slot, &open.schedule, &open.removed, unanswered);
        l.0.push(edit);
    });
}

/// `onEditorClose`: confirmed, the part goes where it was edited with the ghost slots' `stacks`
/// (`stopEditing`); deleted (none), it goes away. The entry, column and row of a condition kept.
fn close_editor(o: &mut Open, stacks: Option<&[Stack]>) -> Option<[usize; 3]> {
    let mut ed = o.editing.take()?;
    let confirmed = stacks.is_some();
    ed.field.save_inputs();
    if let Field::Condition(c) = &mut ed.field {
        for i in 0..c.slots() {
            let stack = stacks.and_then(|s| s.get(i)).cloned().unwrap_or_default();
            c.set_item(i, stack);
        }
    }
    let s = &mut o.schedule;
    match (ed.target, ed.field) {
        (Target::NewEntry, Field::Instruction(i)) if confirmed => {
            let delay = Condition::of("delay").unwrap_or(Condition::Powered);
            s.entries.push(Entry {
                instruction: i,
                conditions: vec![vec![delay]],
            });
        }
        (Target::Instruction(n), Field::Instruction(i)) if confirmed => {
            if let Some(e) = s.entries.get_mut(n) {
                // As a condition below: made another's, it is taken off.
                if let Some(was) = e.instruction.addon()
                    && i.addon().is_none_or(|p| p.id != was.id)
                {
                    o.removed.push(was.clone());
                }
                e.instruction = i;
                // A station without conditions would be waited at for ever.
                if e.instruction.supports_conditions_with(KNOWN) && e.conditions.is_empty() {
                    let delay = Condition::of("delay").unwrap_or(Condition::Powered);
                    e.conditions.push(vec![delay]);
                }
            }
        }
        (Target::Condition { entry, col, row }, Field::Condition(c)) => {
            let groups = &mut s.entries[entry].conditions;
            // Changed it stays the same condition; put away or made another's it is taken off.
            if let Some(was) = groups[col][row].addon()
                && !(confirmed && c.addon().is_some_and(|p| p.id == was.id))
            {
                o.removed.push(was.clone());
            }
            if confirmed {
                groups[col][row] = c;
                return Some([entry, col, row]);
            } else {
                groups[col].remove(row);
                if groups[col].is_empty() {
                    groups.remove(col);
                }
            }
        }
        (Target::AppendCondition { entry, col }, Field::Condition(c)) if confirmed => {
            let column = &mut s.entries[entry].conditions[col];
            column.push(c);
            return Some([entry, col, column.len() - 1]);
        }
        (Target::NewGroup { entry }, Field::Condition(c)) if confirmed => {
            let groups = &mut s.entries[entry].conditions;
            groups.push(vec![c]);
            return Some([entry, groups.len() - 1, 0]);
        }
        _ => {}
    }
    None
}

/// A value of the editor's line (`ModularGuiLineBuilder`): its x from the line's start, width,
/// and what it holds.
#[derive(Clone, Copy)]
enum Input {
    Text,
    Number(ScrollInput),
    /// One of the options (lang keys).
    Select(&'static [&'static str]),
    /// A number typed in (`addIntegerTextInput`).
    Digits,
}

impl Input {
    fn of(input: &addon::Input) -> Input {
        match input.kind {
            InputKind::Number {
                min,
                max,
                step,
                shift_step,
                ..
            } => Input::Number(
                ScrollInput::new(min, max.saturating_add(1))
                    .with_shift_step(shift_step)
                    .with_steps(step, shift_step),
            ),
            InputKind::Select(options) => Input::Select(options),
            InputKind::Text => Input::Text,
            InputKind::Integer => Input::Digits,
        }
    }
}

const UNITS: [&str; 3] = [
    "create.generic.unit.ticks",
    "create.generic.unit.seconds",
    "create.generic.unit.minutes",
];
const ROTATION_KEYS: [&str; 10] = [
    "create.schedule.condition.time_of_day.rotation.every_24",
    "create.schedule.condition.time_of_day.rotation.every_12",
    "create.schedule.condition.time_of_day.rotation.every_6",
    "create.schedule.condition.time_of_day.rotation.every_4",
    "create.schedule.condition.time_of_day.rotation.every_3",
    "create.schedule.condition.time_of_day.rotation.every_2",
    "create.schedule.condition.time_of_day.rotation.every_1",
    "create.schedule.condition.time_of_day.rotation.every_0_45",
    "create.schedule.condition.time_of_day.rotation.every_0_30",
    "create.schedule.condition.time_of_day.rotation.every_0_15",
];
const PLAYER_COUNT: [&str; 2] = [
    "create.schedule.condition.player_count.exactly",
    "create.schedule.condition.player_count.or_above",
];
const OPERATORS: [&str; 3] = [
    "create.schedule.condition.threshold.greater",
    "create.schedule.condition.threshold.less",
    "create.schedule.condition.threshold.equal",
];
const ITEM_MEASURES: [&str; 2] = [
    "create.schedule.condition.threshold.items",
    "create.schedule.condition.threshold.stacks",
];
const FLUID_MEASURES: [&str; 1] = ["create.schedule.condition.threshold.buckets"];
const LINK_STATES: [&str; 2] = [
    "create.schedule.condition.redstone_link.powered",
    "create.schedule.condition.redstone_link.unpowered",
];

/// `initConfigurationWidgets` of each part: `(x, width, input)`.
fn inputs(f: &Field) -> Vec<(f32, f32, Input)> {
    if let Some((editor, _)) = f.addon() {
        let at = |i: &addon::Input| (f32::from(i.x), f32::from(i.width), Input::of(i));
        return editor.inputs.iter().map(at).collect();
    }
    match f {
        Field::Instruction(
            Instruction::Destination(_) | Instruction::Rename(_) | Instruction::FetchPackages(_),
        ) => {
            vec![(0.0, 121.0, Input::Text)]
        }
        Field::Instruction(Instruction::DeliverPackages) => Vec::new(),
        // `CargoThresholdCondition.initConfigurationWidgets` and the measure of each.
        Field::Condition(Condition::ItemThreshold { .. }) => vec![
            (0.0, 24.0, Input::Select(&OPERATORS)),
            (29.0, 41.0, Input::Digits),
            (71.0, 50.0, Input::Select(&ITEM_MEASURES)),
        ],
        Field::Condition(Condition::FluidThreshold { .. }) => vec![
            (0.0, 24.0, Input::Select(&OPERATORS)),
            (29.0, 41.0, Input::Digits),
            (71.0, 50.0, Input::Select(&FLUID_MEASURES)),
        ],
        Field::Condition(Condition::RedstoneLink { .. }) => {
            vec![(20.0, 101.0, Input::Select(&LINK_STATES))]
        }
        Field::Condition(Condition::Unloaded) => Vec::new(),
        Field::Instruction(Instruction::Throttle(_)) => vec![(
            0.0,
            50.0,
            Input::Number(ScrollInput::new(5, 101).with_steps(5, 25)),
        )],
        Field::Condition(Condition::Delay { .. } | Condition::Idle { .. }) => vec![
            (
                0.0,
                31.0,
                Input::Number(ScrollInput::new(0, 121).with_shift_step(15)),
            ),
            (36.0, 85.0, Input::Select(&UNITS)),
        ],
        Field::Condition(Condition::TimeOfDay { .. }) => vec![
            (
                0.0,
                16.0,
                Input::Number(ScrollInput::new(0, 24).with_shift_step(6)),
            ),
            (
                18.0,
                16.0,
                Input::Number(ScrollInput::new(0, 60).with_shift_step(15)),
            ),
            (52.0, 62.0, Input::Select(&ROTATION_KEYS)),
        ],
        Field::Condition(Condition::PlayerCount { .. }) => vec![
            (0.0, 31.0, Input::Number(ScrollInput::new(0, 21))),
            (36.0, 85.0, Input::Select(&PLAYER_COUNT)),
        ],
        Field::Condition(Condition::Powered)
        | Field::Instruction(Instruction::Addon(_))
        | Field::Condition(Condition::Addon(_)) => Vec::new(),
    }
}

/// The value of input `k` of `f`.
fn value(f: &Field, k: usize) -> i32 {
    if let (Some((_, p)), Some(input)) = (f.addon(), f.addon_input(k)) {
        // `ModularGuiLine.loadValues`: `getInt`, then `setState`.
        let v = data_of(p).get(&input.key.into()).map_or(0, get_int);
        return match input.kind {
            InputKind::Number { min, max, .. } => v.clamp(min, max),
            InputKind::Select(options) => v.clamp(0, options.len() as i32 - 1),
            InputKind::Text | InputKind::Integer => v,
        };
    }
    match (f, k) {
        (Field::Instruction(Instruction::Throttle(v)), 0) => *v,
        (Field::Condition(Condition::Delay { value, .. } | Condition::Idle { value, .. }), 0) => {
            *value
        }
        (Field::Condition(Condition::Delay { unit, .. } | Condition::Idle { unit, .. }), 1) => {
            unit.ordinal()
        }
        (Field::Condition(Condition::TimeOfDay { hour, .. }), 0) => *hour,
        (Field::Condition(Condition::TimeOfDay { minute, .. }), 1) => *minute,
        (Field::Condition(Condition::TimeOfDay { rotation, .. }), 2) => *rotation,
        (Field::Condition(Condition::PlayerCount { count, .. }), 0) => *count,
        (Field::Condition(Condition::PlayerCount { exact, .. }), 1) => i32::from(!*exact),
        (
            Field::Condition(
                Condition::ItemThreshold { op, .. } | Condition::FluidThreshold { op, .. },
            ),
            0,
        ) => op.ordinal(),
        (
            Field::Condition(
                Condition::ItemThreshold { threshold, .. }
                | Condition::FluidThreshold { threshold, .. },
            ),
            1,
        ) => *threshold,
        (Field::Condition(Condition::ItemThreshold { stacks, .. }), 2) => i32::from(*stacks),
        (Field::Condition(Condition::RedstoneLink { inverted, .. }), 0) => i32::from(*inverted),
        _ => 0,
    }
}

/// `CompoundTag.getInt` of any tag: the whole number of a numeric one.
fn get_int(tag: &Tag) -> i32 {
    match tag {
        Tag::Byte(v) => i32::from(*v),
        Tag::Short(v) => i32::from(*v),
        Tag::Int(v) => *v,
        Tag::Long(v) => *v as i32,
        Tag::Float(v) => f32::from_bits(*v).floor() as i32,
        Tag::Double(v) => f64::from_bits(*v).floor() as i32,
        _ => 0,
    }
}

fn set_value(f: &mut Field, k: usize, v: i32) {
    if let Some(input) = f.addon_input(k) {
        f.write(input.key, Tag::Int(v));
        return;
    }
    match (f, k) {
        (Field::Instruction(Instruction::Throttle(x)), 0) => *x = v,
        (Field::Condition(Condition::Delay { value, .. } | Condition::Idle { value, .. }), 0) => {
            *value = v;
        }
        (Field::Condition(Condition::Delay { unit, .. } | Condition::Idle { unit, .. }), 1) => {
            *unit = TimeUnit::from_ordinal(v);
        }
        (Field::Condition(Condition::TimeOfDay { hour, .. }), 0) => *hour = v,
        (Field::Condition(Condition::TimeOfDay { minute, .. }), 1) => *minute = v,
        (Field::Condition(Condition::TimeOfDay { rotation, .. }), 2) => *rotation = v,
        (Field::Condition(Condition::PlayerCount { count, .. }), 0) => *count = v,
        (Field::Condition(Condition::PlayerCount { exact, .. }), 1) => *exact = v == 0,
        (
            Field::Condition(
                Condition::ItemThreshold { op, .. } | Condition::FluidThreshold { op, .. },
            ),
            0,
        ) => *op = Op::from_ordinal(v),
        (
            Field::Condition(
                Condition::ItemThreshold { threshold, .. }
                | Condition::FluidThreshold { threshold, .. },
            ),
            1,
        ) => *threshold = v,
        (Field::Condition(Condition::ItemThreshold { stacks, .. }), 2) => *stacks = v == 1,
        (Field::Condition(Condition::RedstoneLink { inverted, .. }), 0) => *inverted = v == 1,
        _ => {}
    }
}

/// The number a `Digits` input of `f` holds, if any (`Threshold`).
fn digits_mut(f: &mut Field) -> Option<&mut i32> {
    match f {
        Field::Condition(
            Condition::ItemThreshold { threshold, .. }
            | Condition::FluidThreshold { threshold, .. },
        ) => Some(threshold),
        _ => None,
    }
}

fn text_mut(f: &mut Field) -> Option<&mut String> {
    match f {
        Field::Instruction(
            Instruction::Destination(t) | Instruction::Rename(t) | Instruction::FetchPackages(t),
        ) => Some(t),
        _ => None,
    }
}

/// The editor's type options (`Schedule.INSTRUCTION_TYPES` / `CONDITION_TYPES`): Create's, then
/// other mods' as they were registered.
fn types(f: &Field) -> (&'static str, Vec<String>) {
    let (name, own, kind) = match f {
        Field::Instruction(_) => ("instruction", &Instruction::IDS[..], PartKind::Instruction),
        Field::Condition(_) => ("condition", &Condition::IDS[..], PartKind::Condition),
    };
    let own = own.iter().map(|id| (*id).to_owned());
    (name, own.chain(addon::edited_ids(kind)).collect())
}

fn type_index(f: &Field) -> usize {
    let id = match f {
        Field::Instruction(i) => i.id(),
        Field::Condition(c) => c.id(),
    };
    types(f).1.iter().position(|t| *t == id).unwrap_or(0)
}

fn with_type(f: &Field, i: usize) -> Field {
    let (_, ids) = types(f);
    let id = ids[i.min(ids.len() - 1)].as_str();
    let addon = |kind| {
        let defaults = &addon::editor(kind, id)?.defaults;
        Some(Part::new(id, super::saved::compound_to_bytes(defaults)))
    };
    match f {
        Field::Instruction(_) => Field::Instruction(
            (addon(PartKind::Instruction).map(Instruction::Addon))
                .or_else(|| Instruction::of(id))
                .unwrap_or_default(),
        ),
        Field::Condition(_) => Field::Condition(
            (addon(PartKind::Condition).map(Condition::Addon))
                .or_else(|| Condition::of(id))
                .unwrap_or(Condition::Powered),
        ),
    }
}

/// The editor's rectangles from the window's corner: the type selector, confirm, delete, and
/// each input (`[x, y, w, h]`).
const TYPE_INPUT: [f32; 4] = [56.0, 65.0, 143.0, 16.0];
const EDITOR_CONFIRM: [f32; 4] = [224.0, 87.0, 18.0, 18.0];
const EDITOR_DELETE: [f32; 4] = [11.0, 87.0, 18.0, 18.0];

fn input_rect(x: f32, w: f32) -> [f32; 4] {
    [77.0 + x, 88.0, w, 18.0]
}

fn at(r: [f32; 4], left: f32, top: f32) -> [f32; 4] {
    [left + r[0], top + r[1], r[2], r[3]]
}

/// `SCHEDULE_EDITOR_ADDITIONAL_SLOT` in `schedule_2.png`.
const ADDITIONAL_SLOT: [f32; 4] = [55.0, 47.0, 32.0, 18.0];
/// `PLAYER_INVENTORY`, drawn at (38, 122) under the editor.
const INVENTORY_PANEL: [f32; 4] = [0.0, 0.0, 176.0, 108.0];

/// Ghost slot `i`'s item corner (`ScheduleMenu.addSlots`: 54 + 20i, 88).
fn ghost_slot(left: f32, top: f32, i: usize) -> [f32; 2] {
    [left + 54.0 + 20.0 * i as f32, top + 88.0]
}

/// An inventory slot's item corner (`addPlayerSlots(46, 140)`).
fn inventory_slot(left: f32, top: f32, slot: u8) -> [f32; 2] {
    let s = f32::from(slot);
    if slot < 9 {
        [left + 46.0 + s * 18.0, top + 198.0]
    } else {
        let i = s - 9.0;
        [
            left + 46.0 + (i % 9.0) * 18.0,
            top + 140.0 + (i / 9.0).floor() * 18.0,
        ]
    }
}

fn over_slot(at: [f32; 2], p: [f32; 2]) -> bool {
    p[0] >= at[0] - 1.0 && p[0] < at[0] + 17.0 && p[1] >= at[1] - 1.0 && p[1] < at[1] + 17.0
}

/// The ghost slots the part offers (`targetSlotsActive`).
fn slots_of(f: &Field) -> usize {
    match f {
        Field::Condition(c) => c.slots(),
        Field::Instruction(_) => 0,
    }
}

/// The inventory's panel and title under the editor (`renderPlayerInventory`); the slots
/// themselves, their items, highlights and names are the menu's.
fn draw_slots(host: &dyn ClientHost, draw: &mut dyn DrawContext, o: &Open) {
    let (left, top) = corner(o.size);
    sprite(
        draw,
        "create:gui/player_inventory",
        INVENTORY_PANEL,
        [left + 38.0, top + 122.0],
    );
    draw.text(
        &tr(host, "container.inventory", &[]),
        [left + 46.0, top + 128.0],
        0xFF50_5050,
        false,
    );
}

/// Whether `p` is over a slot the menu shows now.
fn over_menu_slot(host: &dyn ClientHost, size: [f32; 2], p: [f32; 2]) -> bool {
    let (left, top) = corner(size);
    (0..GHOST_SLOTS + create_engine::ghost_menu::PLAYER_SLOTS).any(|i| {
        host.screen_slot(MENU, i)
            .is_some_and(|at| over_slot([left + at[0], top + at[1]], p))
    })
}

/// The editor over the schedule (`renderBg` while editing, its widgets).
fn draw_editor(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    o: &Open,
    mouse: [f32; 2],
    tips: &mut EditorTip,
) {
    let Some(ed) = &o.editing else {
        return;
    };
    let (left, top) = corner(o.size);
    let size = draw.size();
    draw.fill([0.0, 0.0, size[0], size[1]], 0xC010_1010);
    sprite(draw, SHEET_2, EDITOR, [left - 2.0, top + 40.0]);
    let (kind, ids) = types(&ed.field);
    let title = tr(host, &format!("create.schedule.{kind}.editor"), &[]);
    let center = left + ((W - 8.0) / 2.0).floor();
    let tw = draw.text_width(&title);
    draw.text(
        &title,
        [center - (tw / 2.0).floor(), top + 44.0],
        0xFF50_5050,
        false,
    );
    // The type (`scrollInputLabel`).
    let name = tr(host, &type_key(kind, &ids[type_index(&ed.field)]), &[]);
    draw.text(&name, [left + 59.0, top + 69.0], 0xFFFF_FFFF, true);
    if inside(at(TYPE_INPUT, left, top), mouse) {
        let names: Vec<String> = ids
            .iter()
            .map(|id| tr(host, &type_key(kind, id), &[]))
            .collect();
        let title = tr(host, &format!("create.schedule.{kind}_type"), &[]);
        tips.lines = selection_tooltip(host, title, &names, type_index(&ed.field));
    }
    // Its ghost slots, or its icon (`getSummary`, else `getSecondLineIcon`).
    let n = slots_of(&ed.field);
    for i in 0..n {
        sprite(
            draw,
            SHEET_2,
            ADDITIONAL_SLOT,
            [left + 53.0 + 20.0 * i as f32, top + 87.0],
        );
    }
    if n == 0 {
        let (icon, _) = summary(host, &ed.field);
        let icon = icon.or(match ed.field {
            Field::Condition(Condition::Delay { .. } | Condition::Idle { .. }) => {
                stack_named(host, "minecraft:repeater")
            }
            _ => None,
        });
        match icon {
            Some(s) => {
                draw.item_stack(&s, [left + 54.0, top + 88.0], 16.0);
            }
            None => sprite(draw, SHEET_2, INACTIVE_SLOT, [left + 53.0, top + 87.0]),
        }
        // `getSecondLineTooltip` of a package retrieval: its address filter.
        if matches!(ed.field, Field::Instruction(Instruction::FetchPackages(_)))
            && over_slot([left + 54.0, top + 88.0], mouse)
        {
            let base = "create.schedule.instruction.address_filter_edit_box";
            tips.lines.push(Text::translate(base, Vec::new()));
            for k in 1..=3 {
                tips.lines
                    .push(Text::translate(format!("{base}_{k}"), Vec::new()));
            }
        }
    }
    // The line's boxes (`ModularGuiLine.renderWidgetBG`, a speech bubble first) and values.
    for (k, (x, w, input)) in inputs(&ed.field).into_iter().enumerate() {
        let r = at(input_rect(x, w), left, top);
        let (bx, bw) = match input {
            Input::Text => (r[0] - 5.0 + 5.0, w + 9.0 - 9.0),
            _ => (r[0], w),
        };
        let by = top + 87.0;
        draw.sprite(
            "create:gui/display_link",
            DATA_AREA,
            [bx, by, bw, 18.0],
            None,
        );
        if k == 0 {
            draw.sprite(
                "create:gui/display_link",
                DATA_AREA_SPEECH,
                [bx - 3.0, by, 5.0, 18.0],
                None,
            );
        } else {
            draw.sprite(
                "create:gui/display_link",
                DATA_AREA_START,
                [bx, by, 2.0, 18.0],
                None,
            );
        }
        draw.sprite(
            "create:gui/display_link",
            DATA_AREA_END,
            [bx + bw - 2.0, by, 2.0, 18.0],
            None,
        );
        let label_at = [r[0] + 5.0, top + 92.0];
        match input {
            Input::Text => {
                draw_box(draw, ed, label_at, w - 9.0);
                // Over the icon (`getSecondLineTooltip`).
                if ed.field.addon().is_some() {
                    addon_tip(host, &ed.field, k, r, mouse, &mut tips.lines);
                } else if inside([left + 54.0, top + 88.0, 18.0, 18.0], mouse) {
                    let base = match ed.field {
                        Field::Instruction(Instruction::Rename(_)) => {
                            "create.schedule.instruction.name_edit_box"
                        }
                        Field::Instruction(Instruction::FetchPackages(_)) => {
                            "create.schedule.instruction.address_filter_edit_box"
                        }
                        _ => "create.schedule.instruction.filter_edit_box",
                    };
                    tips.lines.push(Text::translate(base, Vec::new()));
                    for n in 1..=3 {
                        let line = tr(host, &format!("{base}_{n}"), &[]);
                        if !line.starts_with("create.") {
                            tips.lines.push(Text::literal(line));
                        }
                    }
                }
            }
            Input::Number(_) => {
                let v = value(&ed.field, k);
                let addon = ed.field.addon_input(k);
                let text = match ed.field {
                    _ if let Some(InputKind::Number { suffix, .. }) = addon.map(|i| i.kind) => {
                        format!("{v}{suffix}")
                    }
                    Field::Instruction(Instruction::Throttle(_)) => format!("{v}%"),
                    Field::Condition(Condition::TimeOfDay { .. }) => two(v),
                    _ => v.to_string(),
                };
                draw.text(&text, label_at, 0xFFFF_FFFF, true);
                if inside(r, mouse) {
                    let key = match ed.field {
                        _ if let Some(title) = ed.field.addon_title(k) => Some(title),
                        Field::Instruction(Instruction::Throttle(_)) => {
                            Some("create.schedule.instruction.throttle_edit_box")
                        }
                        Field::Condition(Condition::TimeOfDay { .. }) if k == 0 => {
                            Some("create.generic.daytime.hour")
                        }
                        Field::Condition(Condition::TimeOfDay { .. }) => {
                            Some("create.generic.daytime.minute")
                        }
                        Field::Condition(Condition::PlayerCount { .. }) => {
                            Some("create.schedule.condition.player_count.players")
                        }
                        _ => Some("create.generic.duration"),
                    };
                    if let Some(key) = key {
                        tips.lines = scroll_tooltip(host, tr(host, key, &[]));
                    }
                    // `lockedTooltipX`, `lockedTooltipY`.
                    if matches!(
                        ed.field,
                        Field::Condition(
                            Condition::Delay { .. }
                                | Condition::Idle { .. }
                                | Condition::TimeOfDay { .. }
                        )
                    ) {
                        tips.at = Some([r[0] - 15.0, r[1] + 35.0]);
                    }
                }
            }
            Input::Digits => {
                draw_box(draw, ed, label_at, w - 9.0);
                addon_tip(host, &ed.field, k, r, mouse, &mut tips.lines);
            }
            Input::Select(options) => {
                let v = value(&ed.field, k).clamp(0, options.len() as i32 - 1) as usize;
                // The operator shows its sign (`format`: " >").
                let label = if std::ptr::eq(options, &OPERATORS[..]) {
                    format!(" {}", Op::from_ordinal(v as i32).symbol())
                } else {
                    tr(host, options[v], &[])
                };
                draw.text(&label, label_at, 0xFFFF_FFFF, true);
                if inside(r, mouse) {
                    let key = match ed.field {
                        _ if let Some(title) = ed.field.addon_title(k) => Some(title),
                        Field::Condition(Condition::TimeOfDay { .. }) => {
                            Some("create.schedule.condition.time_of_day.rotation")
                        }
                        Field::Condition(Condition::PlayerCount { .. }) => {
                            Some("create.schedule.condition.player_count.condition")
                        }
                        Field::Condition(
                            Condition::ItemThreshold { .. } | Condition::FluidThreshold { .. },
                        ) if k == 0 => Some("create.schedule.condition.threshold.train_holds"),
                        Field::Condition(Condition::ItemThreshold { .. }) => {
                            Some("create.schedule.condition.threshold.item_measure")
                        }
                        Field::Condition(Condition::FluidThreshold { .. }) => None,
                        Field::Condition(Condition::RedstoneLink { .. }) => {
                            Some("create.schedule.condition.redstone_link.frequency_state")
                        }
                        _ => Some("create.generic.timeUnit"),
                    };
                    if let Some(key) = key {
                        let title = tr(host, key, &[String::new()]);
                        let names: Vec<String> = options.iter().map(|o| tr(host, o, &[])).collect();
                        tips.lines = selection_tooltip(host, title.trim_end().into(), &names, v);
                    }
                }
            }
        }
    }
    let c = at(EDITOR_CONFIRM, left, top);
    icon_button(draw, [c[0], c[1]], I_CONFIRM, true, inside(c, mouse));
    if ed.allow_delete {
        let d = at(EDITOR_DELETE, left, top);
        icon_button(draw, [d[0], d[1]], I_TRASH, true, inside(d, mouse));
    }
    draw_slots(host, draw, o);
}

/// The title of input `k` of another mod's editor, over it.
fn addon_tip(
    host: &dyn ClientHost,
    f: &Field,
    k: usize,
    at: [f32; 4],
    mouse: [f32; 2],
    tips: &mut Vec<Text>,
) {
    if inside(at, mouse)
        && let Some(title) = f.addon_input(k).and_then(|i| i.title)
    {
        tips.push(Text::literal(tr(host, title, &[])));
    }
}

/// The text box's text at `at`, `room` wide, with its cursor, its selection and the rest of the
/// station offered (`EditBox.renderWidget`).
fn draw_box(draw: &mut dyn DrawContext, ed: &Editing, at: [f32; 2], room: f32) {
    let shown = shown_part(&|s| draw.text_width(s), &ed.text, room);
    let part = |a: usize, b: usize| -> String {
        let (a, b) = (a.max(shown.start), b.min(shown.end));
        let text = ed.text.value.chars();
        text.skip(a).take(b.saturating_sub(a)).collect()
    };
    let (from, to) = ed.text.selected();
    let x = |draw: &dyn DrawContext, i: usize| at[0] + draw.text_width(&part(0, i));
    let (left, right) = (x(draw, from), x(draw, to));
    if ed.typing && right > left {
        draw.fill([left, at[1] - 1.0, right - left, 10.0], 0xFF00_00FF);
    }
    draw.text(&part(0, usize::MAX), at, 0xFFFF_FFFF, true);
    let cursor = x(draw, ed.text.cursor);
    let at_end = ed.text.cursor >= ed.text.value.chars().count();
    if at_end
        && let Some(name) = ed.offered().get(ed.offer.picked)
        && let Some(rest) = name.strip_prefix(ed.text.value.as_str())
    {
        draw.text(rest, [cursor, at[1]], 0xFF80_8080, true);
    }
    if ed.typing && (millis() / 300).is_multiple_of(2) {
        if at_end {
            draw.text("_", [cursor, at[1]], 0xFFFF_FFFF, true);
        } else {
            draw.fill([cursor, at[1] - 1.0, 1.0, 10.0], 0xFFD0_D0D0);
        }
    }
}

/// Where the stations offered are listed (`DestinationSuggestions.showSuggestions`): the list's
/// corner and size.
fn offered_rect(names: &[&str], width: &dyn Fn(&str) -> f32, [left, top]: [f32; 2]) -> [f32; 4] {
    let w = names.iter().map(|s| width(s)).fold(0.0, f32::max);
    let start = left + 82.0;
    let x = (start + 112.0 - w).min(start).max(0.0);
    let rows = names.len().min(OFFERED) as f32;
    [x - 1.0, top + 105.0, w + 1.0, rows * 12.0]
}

/// `SuggestionsList.render`, dots where the list goes on.
fn draw_offered(draw: &mut dyn DrawContext, ed: &Editing, (left, top): (f32, f32)) {
    let names = ed.offered();
    if names.is_empty() {
        return;
    }
    let r = offered_rect(&names, &|s| draw.text_width(s), [left, top]);
    draw.fill(r, 0xEE30_3030);
    let shown = names.iter().enumerate().skip(ed.offer.first).take(OFFERED);
    for (row, (i, name)) in shown.enumerate() {
        let color = if i == ed.offer.picked {
            0xFFFF_FF00
        } else {
            0xFFAA_AAAA
        };
        let at = [r[0] + 1.0, r[1] + 2.0 + 12.0 * row as f32];
        draw.text(name, at, color, true);
    }
    let (above, below) = (ed.offer.first > 0, names.len() > ed.offer.first + OFFERED);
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

/// The row of the stations offered under `mouse`.
fn offered_row(host: &dyn ClientHost, o: &Open, mouse: [f32; 2]) -> Option<usize> {
    let ed = o.editing.as_ref()?;
    let names = ed.offered();
    let (left, top) = corner(o.size);
    let r = offered_rect(&names, &|s| text_width(host, s), [left, top]);
    let row = ((mouse[1] - r[1]) / 12.0) as usize;
    (!names.is_empty() && inside(r, mouse)).then_some(ed.offer.first + row)
}

fn text_width(host: &dyn ClientHost, s: &str) -> f32 {
    host.text_width(&Text::literal(s)) as f32
}

/// A step of the editor's input under `mouse`; the pitch of its sound when one moved.
fn step_editor(
    host: &dyn ClientHost,
    o: &mut Open,
    mouse: [f32; 2],
    up: bool,
    shift: bool,
) -> Option<f32> {
    let (left, top) = corner(o.size);
    let ed = o.editing.as_mut()?;
    if inside(at(TYPE_INPUT, left, top), mouse) {
        let input = ScrollInput::options(types(&ed.field).1.len());
        let next = input.scrolled(type_index(&ed.field) as i32, up, shift)?;
        ed.field = with_type(&ed.field, next as usize);
        ed.fill_box(&o.schedule, &o.stations);
        place_slots(host, Some(slots_of(&ed.field)));
        return Some(input.pitch(next));
    }
    for (k, (x, w, input)) in inputs(&ed.field).into_iter().enumerate() {
        if !inside(at(input_rect(x, w), left, top), mouse) {
            continue;
        }
        let input = match input {
            Input::Text | Input::Digits => return None,
            Input::Number(input) => input,
            Input::Select(options) => ScrollInput::options(options.len()),
        };
        let next = input.scrolled(value(&ed.field, k), up, shift)?;
        set_value(&mut ed.field, k, next);
        return Some(input.pitch(next));
    }
    None
}

pub fn screen_mouse_scrolled(
    host: &dyn ClientHost,
    event: &mut ScreenMouseScrolledPreEvent<'_>,
) -> Flow {
    if !ours(event.screen.menu) || event.scroll[1] == 0.0 {
        return Flow::Continue;
    }
    let up = event.scroll[1] > 0.0;
    let mouse = event.screen.mouse;
    if waiting() {
        return Flow::Cancel;
    }
    let stepped = OPEN.with_borrow_mut(|o| {
        let o = o.as_mut()?;
        if offered_row(host, o, mouse).is_some()
            && let Some(ed) = o.editing.as_mut()
        {
            let last = ed.offered().len().saturating_sub(OFFERED);
            ed.offer.first = if up {
                ed.offer.first.saturating_sub(1)
            } else {
                (ed.offer.first + 1).min(last)
            };
            return None;
        }
        if o.editing.is_some() {
            return step_editor(host, o, mouse, up, crate::glue::keys::shift(host));
        }
        // Shift scrolls the columns of the card under the cursor.
        if host.modifiers().shift() {
            let (left, top) = corner(o.size);
            let mut y = (mouse[1] - top - 25.0 + o.scroll).floor();
            let mut over = None;
            for (i, e) in o.schedule.entries.iter().enumerate() {
                let rows = e.conditions.iter().map(Vec::len).max().unwrap_or(0) as f32;
                let h = CARD_HEADER + 24.0 + rows * 18.0;
                if y >= h {
                    y -= h + 9.0;
                    if y < 0.0 {
                        break;
                    }
                    continue;
                }
                if scrollable(&column_widths(host, e))
                    && y >= 24.0
                    && mouse[0] >= left + 25.0
                    && mouse[0] <= left + 205.0
                {
                    over = Some((i, e.conditions.len() as f32 - 1.0));
                }
                break;
            }
            if let Some((i, last)) = over {
                let target = o.column(i)[2];
                if up && target != 0.0 {
                    o.chase_column(i, target - 1.0);
                } else if !up && target != last {
                    o.chase_column(i, target + 1.0);
                }
                return None;
            }
        }
        // `mouseScrolled`: the list scrolls 12 a notch, within its length.
        let mut max = 40.0 - 173.0;
        for e in &o.schedule.entries {
            let rows = e.conditions.iter().map(Vec::len).max().unwrap_or(0) as f32;
            max += CARD_HEADER + 24.0 + rows * 18.0 + 10.0;
        }
        o.scroll = if max > 0.0 {
            (o.scroll - event.scroll[1] as f32 * 12.0).clamp(0.0, max)
        } else {
            0.0
        };
        None
    });
    if let Some(pitch) = stepped {
        scroll_sound(host, pitch);
    }
    Flow::Cancel
}

pub fn screen_mouse_pressed(
    host: &dyn ClientHost,
    event: &mut ScreenMouseButtonPressedPreEvent<'_>,
) -> Flow {
    if !ours(event.screen.menu) {
        return Flow::Continue;
    }
    let mouse = event.screen.mouse;
    let button = event.button as u8;
    // The menu's own slots take their clicks: the player's inventory and the ghost slots.
    let on_slot = OPEN.with_borrow(|o| {
        o.as_ref()
            .is_some_and(|o| o.editing.is_some() && over_menu_slot(host, o.size, mouse))
    });
    if waiting() {
        return Flow::Cancel;
    }
    let offered = OPEN.with_borrow_mut(|o| {
        let row = offered_row(host, o.as_ref()?, mouse)?;
        o.as_mut()?.editing.as_mut()?.take_offered(row);
        Some(())
    });
    if offered.is_some() {
        return Flow::Cancel;
    }
    if on_slot && button <= 1 {
        menu_clicked();
        return Flow::Continue;
    }
    let mut close = false;
    OPEN.with_borrow_mut(|o| {
        let Some(o) = o.as_mut() else {
            return;
        };
        let (left, top) = corner(o.size);
        if o.editing.is_some() {
            let Some(ed) = o.editing.as_mut() else {
                return;
            };
            if button != 0 {
                return;
            }
            if inside(at(EDITOR_CONFIRM, left, top), mouse) {
                click_sound(host);
                confirm_editor(host, o);
                return;
            }
            if ed.allow_delete && inside(at(EDITOR_DELETE, left, top), mouse) {
                click_sound(host);
                close_editor(o, None);
                return;
            }
            let text_at = inputs(&ed.field)
                .into_iter()
                .find(|(_, _, i)| matches!(i, Input::Text | Input::Digits))
                .map(|(x, w, _)| at(input_rect(x, w), left, top));
            let clicked = text_at.filter(|r| inside(*r, mouse));
            let typed_before = std::mem::replace(&mut ed.typing, clicked.is_some());
            if let Some(r) = clicked {
                let wide = |s: &str| text_width(host, s);
                let shown = shown_part(&wide, &ed.text, r[2] - 9.0);
                let chars: Vec<char> = ed.text.value.chars().collect();
                let to = |i: &usize| {
                    let text: String = chars[shown.start..*i].iter().collect();
                    wide(&text) <= mouse[0] - r[0] - 5.0
                };
                let cursor = shown.clone().skip(1).chain([shown.end]).rfind(to);
                let cursor = cursor.unwrap_or(shown.start);
                ed.edit(|t| t.set_cursor(cursor, event.modifiers & 1 != 0));
                if !typed_before {
                    ed.offer_again();
                }
            }
            return;
        }
        let s = &mut o.schedule;
        let b = |x: f32, y: f32| inside([left + x, top + y, 18.0, 18.0], mouse);
        if button == 0 {
            if b(W - 42.0, H - 30.0) {
                click_sound(host);
                close = true;
                return;
            }
            if b(21.0, 196.0) {
                click_sound(host);
                s.cyclic = !s.cyclic;
                return;
            }
            if b(45.0, 196.0) && s.saved_progress > 0 {
                click_sound(host);
                s.saved_progress = 0;
                return;
            }
            if b(63.0, 196.0) && s.entries.len() > 1 {
                click_sound(host);
                s.saved_progress = (s.saved_progress + 1) % s.entries.len();
                return;
            }
        }
        let mut changes = Vec::new();
        action(host, o, mouse, Some((button, &mut changes)));
        for c in changes {
            click_sound(host);
            apply(host, o, c);
        }
    });
    if close && let Some(open) = OPEN.with_borrow_mut(Option::take) {
        send_schedule(&open, None);
        LATER.with_borrow_mut(|l| l.1 = true);
    }
    Flow::Cancel
}

/// A part is confirmed and its stacks are still to come: nothing changes it any more.
fn waiting() -> bool {
    OPEN.with_borrow(|o| {
        let editing = o.as_ref().and_then(|o| o.editing.as_ref());
        editing.is_some_and(|e| e.ghosts.waiting())
    })
}

/// The menu takes a click or a key while a part is edited.
fn menu_clicked() {
    OPEN.with_borrow_mut(|o| {
        if let Some(e) = o.as_mut().and_then(|o| o.editing.as_mut()) {
            e.ghosts.clicked();
        }
    });
}

pub fn screen_key_pressed(host: &dyn ClientHost, event: &mut ScreenKeyPressedPreEvent<'_>) -> Flow {
    if !ours(event.screen.menu) {
        return Flow::Continue;
    }
    if waiting() {
        return match event.key {
            "key.keyboard.escape" => Flow::Continue,
            _ => Flow::Cancel,
        };
    }
    let editing = OPEN.with_borrow(|o| o.as_ref().map(|o| o.editing.as_ref().map(|e| e.typing)));
    let Some(Some(typing)) = editing else {
        return Flow::Continue;
    };
    let used = OPEN.with_borrow_mut(|o| {
        let ed = o.as_mut().and_then(|o| o.editing.as_mut());
        ed.is_some_and(|e| typing && e.key(host, event.key, event.modifiers))
    });
    if used {
        return Flow::Cancel;
    }
    match event.key {
        "key.keyboard.enter" | "key.keyboard.keypad.enter" if typing => {
            // `hitEnter`: the editor closes, confirmed.
            OPEN.with_borrow_mut(|o| {
                if let Some(o) = o.as_mut() {
                    confirm_editor(host, o);
                }
            });
            Flow::Cancel
        }
        "key.keyboard.escape" => Flow::Continue,
        _ if typing => Flow::Cancel,
        _ => {
            menu_clicked();
            Flow::Continue
        }
    }
}

pub fn screen_char_typed(_host: &dyn ClientHost, event: &mut ScreenCharTypedPreEvent<'_>) -> Flow {
    if !ours(event.screen.menu) {
        return Flow::Continue;
    }
    let c = event.c;
    OPEN.with_borrow_mut(|o| {
        let Some(e) = o.as_mut().and_then(|o| o.editing.as_mut()) else {
            return;
        };
        if !e.typing || e.ghosts.waiting() {
            return;
        }
        if super::gui::allowed(c) {
            e.edit(|t| t.insert_text(c.encode_utf8(&mut [0; 4])));
        }
    });
    Flow::Cancel
}

/// `removed`: the schedule goes to the server (`ScheduleEditPacket`), after the same input or at
/// the next tick. A condition whose stacks are still to come goes with those it was opened with,
/// and the number of the question by which the server knows the right ones.
pub fn screen_closing(_host: &dyn ClientHost, screen: &ScreenView<'_>) {
    if screen.menu != Some(MENU) {
        return;
    }
    if let Some(mut open) = OPEN.with_borrow_mut(Option::take) {
        let editing = open.editing.as_ref();
        let asked = editing.and_then(|e| e.ghosts.unanswered());
        let asked = asked.map(|(number, stacks)| (number, stacks.to_vec()));
        let unanswered = asked.and_then(|(number, stacks)| {
            let place = close_editor(&mut open, Some(&stacks))?;
            Some(Unanswered { number, place })
        });
        send_schedule(&open, unanswered);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_cross_the_wire() {
        let s = Schedule {
            entries: vec![
                Entry::station(
                    "Mine*",
                    vec![
                        vec![Condition::Delay {
                            value: 5,
                            unit: TimeUnit::Minutes,
                        }],
                        vec![
                            Condition::Powered,
                            Condition::PlayerCount {
                                count: 2,
                                exact: false,
                            },
                            Condition::TimeOfDay {
                                hour: 6,
                                minute: 15,
                                rotation: 3,
                            },
                        ],
                    ],
                ),
                Entry {
                    instruction: Instruction::Throttle(55),
                    conditions: Vec::new(),
                },
            ],
            cyclic: true,
            saved_progress: 1,
        };
        assert_eq!(
            decode(&encode(3, &s, &[], None), Sender::Server),
            Some((3, s, Vec::new(), None))
        );
    }

    /// A schedule with filters of any size: kept on its item, small on the wire, and whole again
    /// when the client sends it back.
    #[test]
    fn a_big_filter_survives_the_screen() {
        use crate::glue::logistics::names::testing::shulker;
        let filter = Tag::Compound(names::to_nbt(&shulker()))
            .to_network_bytes()
            .unwrap();
        let condition = Condition::ItemThreshold {
            op: create_engine::schedule::Op::Greater,
            threshold: 99,
            stacks: false,
            item: filter,
        };
        let s = Schedule {
            entries: vec![Entry::station("B", vec![vec![condition]])],
            cyclic: true,
            saved_progress: 0,
        };
        let nbt = crate::glue::trains::saved::schedule_to_nbt(&s);
        assert_eq!(crate::glue::trains::saved::schedule_from_nbt(&nbt), s);

        let opening = encode_opening(3, &s, &[]);
        assert!(opening.len() < 1 << 16, "{}", opening.len());
        let (slot, shown, _) = decode_opening(&opening).unwrap();
        let sent = encode(slot, &shown, &[], None);
        let client = || Sender::Client(names::WHOLE_BYTES);
        assert_eq!(decode(&sent, client()), Some((3, s, Vec::new(), None)));
        assert_eq!(decode(&sent, Sender::Client(1000)), None);
    }

    #[test]
    fn a_closed_schedule_is_sent_as_edited() {
        use crate::glue::closing::tests::{close, opening};
        reset();
        let s = Schedule {
            entries: vec![Entry::station("Mine", Vec::new())],
            cyclic: true,
            saved_progress: 0,
        };
        let extra = encode(3, &s, &[], None);
        let host = crate::platform::testing::FakeHost::new();
        assert!(open_screen(&host, opening(MENU, &extra)).is_some());
        OPEN.with_borrow_mut(|o| o.as_mut().unwrap().schedule.cyclic = false);
        close(MENU);
        let (sent, _) = LATER.take();
        let edited = Schedule { cyclic: false, ..s };
        assert_eq!(sent.len(), 1);
        assert_eq!(
            decode(&sent[0], Sender::Server),
            Some((3, edited, Vec::new(), None))
        );
    }

    #[test]
    fn unknown_parts_round_trip_on_items_wire_and_validate_lossless_edits() {
        use crate::glue::trains::saved::{compound_to_bytes, part_read};
        let validate_edit = |current: &Schedule, edited: &Schedule, removed: &[Part]| {
            current.may_become(edited, removed, part_read, |_, _| false)
        };
        let inst_data = compound_to_bytes(&Compound::from([(
            "route".into(),
            Tag::String("north".into()),
        )]));
        let cond_data = compound_to_bytes(&Compound::from([("radius".into(), Tag::Int(3))]));
        let addon_inst = Part::new("railways:waypoint", inst_data);
        let addon_cond = Part::new("railways:loaded", cond_data);
        let original = Schedule {
            entries: vec![
                Entry::station(
                    "Alpha",
                    vec![
                        vec![Condition::Delay {
                            value: 5,
                            unit: TimeUnit::Seconds,
                        }],
                        vec![Condition::Addon(addon_cond.clone())],
                    ],
                ),
                Entry {
                    instruction: Instruction::Addon(addon_inst.clone()),
                    conditions: Vec::new(),
                },
            ],
            cyclic: true,
            saved_progress: 0,
        };

        // Wire round-trip preserves unknown parts and rejects malformed/trailing bytes.
        let bytes = encode(2, &original, &[], None);
        assert_eq!(
            decode(&bytes, Sender::Server),
            Some((2, original.clone(), Vec::new(), None))
        );
        assert_eq!(decode(&bytes[..bytes.len() - 1], Sender::Server), None);
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert_eq!(decode(&trailing, Sender::Server), None);

        // Editing a built-in field while keeping unknown parts intact is allowed.
        let mut safe_edit = original.clone();
        safe_edit.entries[0].instruction = Instruction::Destination("Beta".into());
        assert!(validate_edit(&original, &safe_edit, &[]));

        // Dropping an unknown entry or condition is a lossy edit -> refused silently, allowed
        // only when explicitly listed as deliberately removed.
        let mut dropped_entry = original.clone();
        dropped_entry.entries.pop();
        assert!(!validate_edit(&original, &dropped_entry, &[]));
        assert!(validate_edit(
            &original,
            &dropped_entry,
            std::slice::from_ref(&addon_inst)
        ));

        let mut dropped_cond = original.clone();
        dropped_cond.entries[0].conditions.pop();
        assert!(!validate_edit(&original, &dropped_cond, &[]));
        assert!(validate_edit(
            &original,
            &dropped_cond,
            std::slice::from_ref(&addon_cond)
        ));
        assert!(!validate_edit(
            &original,
            &dropped_cond,
            &[addon_cond.clone(), addon_inst.clone()]
        ));

        // Mutating an unknown part -> refused.
        let mut mutated = original.clone();
        mutated.entries[1].instruction = Instruction::Addon(Part::new(
            "railways:waypoint",
            compound_to_bytes(&Compound::from([(
                "route".into(),
                Tag::String("south".into()),
            )])),
        ));
        assert!(!validate_edit(&original, &mutated, &[]));

        // Duplicating an unknown part -> refused.
        let mut duplicated = original.clone();
        duplicated.entries[0]
            .conditions
            .push(vec![Condition::Addon(addon_cond.clone())]);
        assert!(!validate_edit(&original, &duplicated, &[]));

        // Forging an unknown part not in the current schedule -> refused.
        let mut forged = original.clone();
        forged.entries.push(Entry {
            instruction: Instruction::Addon(Part::new("other:custom", Vec::new())),
            conditions: Vec::new(),
        });
        assert!(!validate_edit(&original, &forged, &[]));

        // An unknown condition does not turn into an instruction, nor one into the other's place.
        let mut swapped = original.clone();
        swapped.entries[1].instruction = Instruction::Addon(addon_cond.clone());
        swapped.entries[0].conditions[1] = vec![Condition::Addon(addon_inst.clone())];
        assert!(!validate_edit(&original, &swapped, &[]));

        // Comparing unknown parts uses the compound, so map key order doesn't matter.
        let a = Part::new(
            "railways:loaded",
            compound_to_bytes(&Compound::from([
                ("a".into(), Tag::Int(1)),
                ("b".into(), Tag::Int(2)),
            ])),
        );
        let b = Part::new(
            "railways:loaded",
            compound_to_bytes(&Compound::from([
                ("b".into(), Tag::Int(2)),
                ("a".into(), Tag::Int(1)),
            ])),
        );
        assert_eq!(part_read(&a), part_read(&b));
        let sa = Schedule {
            entries: vec![Entry {
                instruction: Instruction::Addon(a),
                conditions: Vec::new(),
            }],
            cyclic: true,
            saved_progress: 0,
        };
        let sb = Schedule {
            entries: vec![Entry {
                instruction: Instruction::Addon(b),
                conditions: Vec::new(),
            }],
            cyclic: true,
            saved_progress: 0,
        };
        assert!(validate_edit(&sa, &sb, &[]));

        // Existing oversized payloads are not capped; they can be kept and edited.
        let huge = Part::new("other:huge", vec![0u8; 5 * 1024]);
        let large = Schedule {
            entries: vec![Entry {
                instruction: Instruction::Addon(huge),
                conditions: Vec::new(),
            }],
            cyclic: true,
            saved_progress: 0,
        };
        assert!(validate_edit(&large, &large, &[]));
    }

    #[test]
    fn server_keeps_edits_after_menu_removed_and_allows_deliberate_removal() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::ItemStack;

        isolated_assembly(
            "glue::trains::schedule_screen::tests::server_keeps_edits_after_menu_removed_and_allows_deliberate_removal",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register);
                with_test_world(world, || {
                    s.fake.join(1, 1);
                    let player = (&s as &dyn ServerHost).player(1).unwrap();
                    let sched_item = (&s as &dyn ServerHost)
                        .item_key(&crate::platform::Identifier::parse("create:schedule").unwrap())
                        .unwrap();
                    let addon_part = Part::new(
                        "railways:loaded",
                        crate::glue::trains::saved::compound_to_bytes(&Compound::from([(
                            "radius".into(),
                            Tag::Int(4),
                        )])),
                    );
                    let original = Schedule {
                        entries: vec![
                            Entry::station(
                                "Alpha",
                                vec![vec![Condition::Addon(addon_part.clone())]],
                            ),
                            Entry::station("Beta", Vec::new()),
                        ],
                        cyclic: true,
                        saved_progress: 0,
                    };
                    let stack = with_schedule(&ItemStack::of(sched_item), &original);
                    // Item round-trip preserves unknown parts.
                    assert_eq!(schedule_of(&stack), Some(original.clone()));
                    player.set_inventory_slot(&mut s, 0, Some(stack)).unwrap();

                    // The menu closes before the edit packet arrives (Esc/E or a second use):
                    // no server edit session is needed.
                    crate::platform::dispatch_menu_removed(
                        &mut s,
                        crate::platform::calls::MenuRemovedCall {
                            menu: MENU,
                            block: None,
                            player: Some(player),
                            uuid: player.uuid(),
                            window: 0,
                            opening_hand: Some(crate::platform::Hand::Main),
                            owned_slots: &[],
                        },
                    );

                    // Safe edit accepted, and a saved progress past the end clamps to the last.
                    let mut safe = original.clone();
                    safe.entries[0].instruction = Instruction::Destination("Beta".into());
                    safe.saved_progress = 99;
                    client_message(&mut s, player, &encode(0, &safe, &[], None));
                    let mut expected = safe.clone();
                    expected.saved_progress = 1;
                    let held = player.inventory_slots(&s).unwrap()[0].1.clone();
                    assert_eq!(schedule_of(&held), Some(expected.clone()));

                    // Lossy edit without listing the removal -> rejected.
                    let lossy = Schedule {
                        entries: vec![Entry::station("Beta", Vec::new())],
                        cyclic: true,
                        saved_progress: 0,
                    };
                    assert!(s.told.is_empty());
                    client_message(&mut s, player, &encode(0, &lossy, &[], None));
                    let told = std::mem::take(&mut s.told);
                    assert_eq!(told.len(), 1);
                    let says = format!("{:?}", told[0]);
                    assert!(
                        says.contains(crate::glue::lang::SCHEDULE_NOT_CHANGED),
                        "{says}"
                    );
                    let held = player.inventory_slots(&s).unwrap()[0].1.clone();
                    assert_eq!(schedule_of(&held), Some(expected.clone()));

                    // Malformed bytes -> rejected.
                    client_message(&mut s, player, &[0, 1, 2, 3]);
                    let held = player.inventory_slots(&s).unwrap()[0].1.clone();
                    assert_eq!(schedule_of(&held), Some(expected.clone()));

                    // Deliberate removal of the unknown condition -> accepted.
                    let removed = Schedule {
                        entries: vec![Entry::station("Gamma", Vec::new())],
                        cyclic: true,
                        saved_progress: 0,
                    };
                    client_message(&mut s, player, &encode(0, &removed, &[addon_part], None));
                    let held = player.inventory_slots(&s).unwrap()[0].1.clone();
                    assert_eq!(schedule_of(&held), Some(removed.clone()));

                    // Every entry taken out: an item like one never written.
                    let mut emptied = removed;
                    emptied.entries.clear();
                    client_message(&mut s, player, &encode(0, &emptied, &[], None));
                    let held = player.inventory_slots(&s).unwrap()[0].1.clone();
                    assert_eq!(held, ItemStack::of(sched_item));
                });
            },
        );
    }

    fn cargo(item: Stack) -> Schedule {
        let condition = Condition::ItemThreshold {
            op: create_engine::schedule::Op::Greater,
            threshold: 5,
            stacks: false,
            item,
        };
        Schedule {
            entries: vec![Entry::station("B", vec![vec![condition]])],
            cyclic: true,
            saved_progress: 0,
        }
    }

    fn filter_in(s: &Schedule) -> &Stack {
        s.entries[0].conditions[0][0].item(0).unwrap()
    }

    /// A player with a schedule filtered by `first` in the hand and its menu open, in a game with
    /// the items the tests name.
    fn editing(
        test: &str,
        first: &str,
        run: impl FnOnce(&mut crate::glue::trains::test_server::TestServer, PlayerRef),
    ) {
        use crate::glue::items::filters::testing::open_schedule;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(test, || {
            let items = [
                "create:schedule",
                "minecraft:shulker_box",
                "minecraft:written_book",
            ];
            let (mut s, world) = TestServer::with_extra_states_and_items(&[], &items, register);
            crate::glue::world::with_test_world(world, || {
                s.join(1);
                let player = (&s as &dyn ServerHost).player(1).unwrap();
                let filter = stack_bytes(&s, &names::testing::stack(&s, first)).unwrap();
                let held = with_schedule(&s.stack("create:schedule", 1), &cargo(filter));
                player
                    .set_inventory_slot(&mut s, 0, Some(held.clone()))
                    .unwrap();
                open_schedule(player, held);
                run(&mut s, player);
            });
        });
    }

    fn held_schedule(s: &crate::glue::trains::test_server::TestServer, p: PlayerRef) -> Schedule {
        schedule_of(&p.inventory_slots(s).unwrap()[0].1).unwrap()
    }

    /// A part's stack put in the slot, as the client names it.
    fn ghosts(item: &Stack) -> Vec<u8> {
        let mut out = vec![GHOSTS, 1];
        put_bytes(&mut out, item);
        out.push(0);
        out
    }

    /// A box clicked into the filter slot, bigger than a packet may hold: the client only ever
    /// has the cut one, names it as it got it, and the schedule gets the whole one.
    #[test]
    fn a_big_filter_put_in_the_slot_is_saved_whole() {
        use crate::glue::items::filters::testing::{ghost, put};
        editing(
            "glue::trains::schedule_screen::tests::a_big_filter_put_in_the_slot_is_saved_whole",
            "minecraft:diamond",
            |s, player| {
                let big = names::testing::stack(s, &names::testing::shulker());
                put(s, player, big.clone());
                let [held, shown] = ghost(s, player);
                assert!(held.unwrap().is_stackable_with(&big));
                let message = names::testing::on_a_client(|| {
                    let mine = stack_bytes(s, &shown.unwrap()).unwrap();
                    assert!(mine.len() <= names::SENT_BYTES + 100, "{}", mine.len());
                    encode(0, &cargo(mine), &[], None)
                });
                client_message(s, player, &message);
                assert_eq!(
                    held_schedule(s, player),
                    cargo(stack_bytes(s, &big).unwrap())
                );
                // Opened again and confirmed: the slot has the whole one.
                let opening = encode_opening(0, &held_schedule(s, player), &[]);
                let (_, shown, _) = decode_opening(&opening).unwrap();
                put(s, player, s.stack("minecraft:diamond", 1));
                client_message(s, player, &ghosts(filter_in(&shown)));
                assert!(
                    ghost(s, player)[0]
                        .as_ref()
                        .unwrap()
                        .is_stackable_with(&big)
                );
                assert!(s.told.is_empty());
            },
        );
    }

    /// What the client holds whole goes whole: its copy may have gained what the server's hasn't.
    #[test]
    fn an_item_the_client_holds_whole_is_not_marked() {
        editing(
            "glue::trains::schedule_screen::tests::an_item_the_client_holds_whole_is_not_marked",
            "minecraft:diamond",
            |s, player| {
                let mut nbt = names::to_nbt(&names::testing::book());
                if let Some(Tag::Compound(c)) = nbt.get_mut(&"components".into())
                    && let Some(Tag::Compound(book)) =
                        c.get_mut(&"minecraft:written_book_content".into())
                {
                    book.insert("resolved".into(), Tag::Byte(1));
                }
                let mine = Tag::Compound(nbt).to_network_bytes().unwrap();
                let message =
                    names::testing::on_a_client(|| encode(0, &cargo(mine.clone()), &[], None));
                client_message(s, player, &message);
                assert_eq!(held_schedule(s, player), cargo(mine));
                assert!(s.told.is_empty());
            },
        );
    }

    /// A mark the server no longer knows: the slot doesn't keep another part's item, the schedule
    /// stays as it was, and the player is told.
    #[test]
    fn an_item_the_server_does_not_know_changes_no_schedule() {
        use crate::glue::items::filters::testing::{ghost, put};
        editing(
            "glue::trains::schedule_screen::tests::an_item_the_server_does_not_know_changes_no_schedule",
            &names::testing::shulker(),
            |s, player| {
                let before = held_schedule(s, player);
                let opening = encode_opening(0, &before, &[]);
                let (_, shown, _) = decode_opening(&opening).unwrap();
                names::testing::forget();
                put(s, player, s.stack("minecraft:diamond", 1));
                client_message(s, player, &ghosts(filter_in(&shown)));
                let in_slot = ghost(s, player)[1].clone().unwrap();
                assert_eq!(in_slot.item().name(s), "minecraft:shulker_box");
                assert_eq!(s.told.len(), 1);
                // Confirmed and closed, it is still not one the server can save.
                let confirmed = cargo(stack_bytes(s, &in_slot).unwrap());
                client_message(s, player, &encode(0, &confirmed, &[], None));
                assert_eq!(held_schedule(s, player), before);
                assert_eq!(s.told.len(), 2);
                let said = format!("{:?}", s.told);
                assert!(said.contains(crate::glue::lang::UNKNOWN_ITEM), "{said}");
                // Nor is one the hand no longer holds a schedule for looked up.
                player.set_inventory_slot(s, 0, None).unwrap();
                client_message(s, player, &encode(0, &confirmed, &[], None));
                assert_eq!(s.told.len(), 2);
            },
        );
    }

    use crate::glue::items::filters::testing::close_schedule;
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::{Trains, test_server::TestServer};

    /// The client's messages left to send, given to the server.
    fn send(s: &mut TestServer, player: PlayerRef) {
        for m in LATER.with_borrow_mut(std::mem::take).0 {
            assert!(Trains.client_message(s, player, CHANNEL, &m));
        }
    }

    /// The server's answers given to the client.
    fn answer(s: &mut TestServer) {
        for (_, channel, answer) in std::mem::take(&mut s.sent) {
            assert!(Trains.server_message(s, &channel, &answer));
        }
    }

    /// The game closes the menu on both sides, the client first.
    fn close_screen(s: &mut TestServer, player: PlayerRef) {
        crate::glue::closing::tests::close(MENU);
        // The question went out as the part was confirmed, the schedule goes after the close.
        let edit = LATER.with_borrow_mut(|l| l.0.pop());
        send(s, player);
        close_schedule(player);
        LATER.with_borrow_mut(|l| l.0.extend(edit));
        send(s, player);
    }

    fn opened(schedule: Schedule) -> Open {
        Open {
            schedule,
            stations: Vec::new(),
            slot: 0,
            removed: Vec::new(),
            scroll: 0.0,
            columns: Vec::new(),
            editing: None,
            size: [0.0; 2],
            tips: Vec::new(),
            editor_tips: EditorTip::default(),
        }
    }

    fn with_open(f: impl FnOnce(&mut Open)) {
        OPEN.with_borrow_mut(|o| f(o.as_mut().unwrap()));
    }

    /// The editor opened on `target`, as [`apply`] opens it.
    fn open_editor(o: &mut Open, target: Target) {
        let Target::Condition { entry, col, row } = target else {
            unreachable!()
        };
        let condition = o.schedule.entries[entry].conditions[col][row].clone();
        let stack = condition.item(0).unwrap().clone();
        LATER.with_borrow_mut(|l| l.0.push(ghosts(&stack)));
        EDITS.set(EDITS.get() + 1);
        o.editing = Some(Editing {
            field: Field::Condition(condition),
            target,
            allow_delete: true,
            typing: false,
            text: TextEdit::default(),
            viable: Vec::new(),
            offer: Offer::default(),
            ghosts: Edited::new(EDITS.get(), vec![stack, Stack::new()]),
        });
        let (schedule, stations) = (&o.schedule, &o.stations);
        o.editing.as_mut().unwrap().fill_box(schedule, stations);
    }

    const FIRST: Target = Target::Condition {
        entry: 0,
        col: 0,
        row: 0,
    };
    const SECOND: Target = Target::Condition {
        entry: 0,
        col: 0,
        row: 1,
    };

    /// Two conditions opened and confirmed in turn. The fake client's menu never shows a slot, as
    /// one that is asked before the server's slots arrive: each keeps its own filter.
    #[test]
    fn a_condition_confirmed_at_once_keeps_its_own_filter() {
        editing(
            "glue::trains::schedule_screen::tests::a_condition_confirmed_at_once_keeps_its_own_filter",
            "minecraft:shulker_box",
            |s, player| {
                let [a, b] = ["minecraft:shulker_box", "minecraft:written_book"]
                    .map(|i| stack_bytes(s, &s.stack(i, 1)).unwrap());
                let mut schedule = cargo(a.clone());
                let mut second = cargo(b.clone()).entries.remove(0).conditions.remove(0);
                schedule.entries[0].conditions[0].append(&mut second);
                OPEN.with_borrow_mut(|o| *o = Some(opened(schedule.clone())));
                for target in [FIRST, SECOND, FIRST] {
                    with_open(|o| {
                        open_editor(o, target);
                        confirm_editor(&*s, o);
                        // Waiting, and confirmed again: asked once.
                        assert!(o.editing.is_some());
                        confirm_editor(&*s, o);
                    });
                    send(s, player);
                    answer(s);
                    with_open(|o| assert!(o.editing.is_none() && o.schedule == schedule));
                }
                // Closed before the answer: the schedule in the hand has what the server's click
                // left, for whatever the player does with it next.
                put(s, player, "minecraft:written_book");
                with_open(|o| {
                    open_editor(o, FIRST);
                    // Sent before the click.
                    LATER.take();
                    o.editing.as_mut().unwrap().ghosts.clicked();
                    confirm_editor(&*s, o);
                });
                close_screen(s, player);
                assert_eq!(filter_in(&held_schedule(s, player)), &b);
                // The answer finds no screen, or the next one.
                OPEN.with_borrow_mut(|o| *o = Some(opened(schedule.clone())));
                with_open(|o| open_editor(o, SECOND));
                LATER.take();
                answer(s);
                with_open(|o| assert!(o.editing.is_some() && o.schedule == schedule));
                assert!(LATER.take().0.is_empty());
            },
        );
    }

    fn put(s: &TestServer, player: PlayerRef, item: &str) {
        crate::glue::items::filters::testing::put(s, player, s.stack(item, 1));
    }

    /// An editor on `target` of `schedule`, clicked, confirmed and closed with its screen, the
    /// server's slot holding a book.
    fn closed_unanswered(
        s: &mut TestServer,
        player: PlayerRef,
        schedule: Schedule,
        target: Target,
    ) -> Schedule {
        OPEN.with_borrow_mut(|o| *o = Some(opened(schedule)));
        with_open(|o| {
            open_editor(o, FIRST);
            o.editing.as_mut().unwrap().target = target;
            LATER.take();
            o.editing.as_mut().unwrap().ghosts.clicked();
            confirm_editor(&*s, o);
        });
        close_screen(s, player);
        s.sent.clear();
        held_schedule(s, player)
    }

    /// The place named is the one the part gets, for a new condition too.
    #[test]
    fn a_new_condition_closed_before_the_answer_gets_its_filter() {
        editing(
            "glue::trains::schedule_screen::tests::a_new_condition_closed_before_the_answer_gets_its_filter",
            "minecraft:shulker_box",
            |s, player| {
                let [a, b] = ["minecraft:shulker_box", "minecraft:written_book"]
                    .map(|i| stack_bytes(s, &s.stack(i, 1)).unwrap());
                for (target, [col, row]) in [
                    (Target::AppendCondition { entry: 0, col: 0 }, [0, 1]),
                    (Target::NewGroup { entry: 0 }, [1, 0]),
                ] {
                    crate::glue::items::filters::testing::open_schedule(
                        player,
                        s.stack("create:schedule", 1),
                    );
                    put(s, player, "minecraft:written_book");
                    let held = closed_unanswered(s, player, cargo(a.clone()), target);
                    assert_eq!(filter_in(&held), &a);
                    assert_eq!(held.entries[0].conditions[col][row].item(0), Some(&b));
                }
            },
        );
    }

    /// What the server puts in is its own whole stack, not the cut one it showed.
    #[test]
    fn a_big_filter_closed_before_the_answer_is_saved_whole() {
        editing(
            "glue::trains::schedule_screen::tests::a_big_filter_closed_before_the_answer_is_saved_whole",
            "minecraft:shulker_box",
            |s, player| {
                let big = names::testing::stack(s, &names::testing::shulker());
                crate::glue::items::filters::testing::put(s, player, big.clone());
                let first = held_schedule(s, player);
                let held = closed_unanswered(s, player, first, FIRST);
                assert_eq!(held, cargo(stack_bytes(s, &big).unwrap()));
            },
        );
    }

    /// The answer kept for a player goes into the condition its question was for, or nowhere.
    #[test]
    fn a_close_message_that_does_not_fit_keeps_its_stacks() {
        editing(
            "glue::trains::schedule_screen::tests::a_close_message_that_does_not_fit_keeps_its_stacks",
            "minecraft:shulker_box",
            |s, player| {
                let a = stack_bytes(s, &s.stack("minecraft:shulker_box", 1)).unwrap();
                let mut schedule = cargo(a);
                schedule.entries[0].conditions[0].push(Condition::of("delay").unwrap());
                put(s, player, "minecraft:written_book");
                let ask = |s: &mut TestServer, n: i32| {
                    let mut ask = vec![CONFIRM];
                    put_i32(&mut ask, n);
                    client_message(s, player, &ask);
                };
                let close = |s: &mut TestServer, number: i32, place: [usize; 3]| {
                    let unanswered = Some(Unanswered { number, place });
                    let edit = encode(0, &schedule, &[], unanswered);
                    client_message(s, player, &edit);
                    let held = held_schedule(s, player);
                    // As it was, for the next.
                    client_message(s, player, &encode(0, &schedule, &[], None));
                    held
                };
                ask(s, 7);
                assert_ne!(close(s, 7, [0; 3]), schedule);
                // The answer is used once, and only by its own number.
                assert_eq!(close(s, 7, [0; 3]), schedule);
                ask(s, 7);
                assert_eq!(close(s, 8, [0; 3]), schedule);
                for place in [[0, 0, 1], [0, 0, 2], [0, 1, 0], [1, 0, 0], [usize::MAX; 3]] {
                    ask(s, 7);
                    assert_eq!(close(s, 7, place), schedule, "{place:?}");
                }
                // Cut short anywhere, a message changes nothing, and a question gets no answer.
                let edited = Schedule {
                    cyclic: false,
                    ..schedule.clone()
                };
                let place = [0; 3];
                let full = encode(0, &edited, &[], Some(Unanswered { number: 7, place }));
                let bare = encode(0, &edited, &[], None).len();
                for n in bare + 1..full.len() {
                    ask(s, 7);
                    client_message(s, player, &full[..n]);
                    assert_eq!(held_schedule(s, player), schedule, "{n} bytes");
                }
                client_message(s, player, &[full.as_slice(), &[0]].concat());
                assert_eq!(held_schedule(s, player), schedule);
                s.sent.clear();
                for n in 1..5 {
                    client_message(s, player, &[CONFIRM, 7, 0, 0, 0][..n]);
                }
                assert!(s.sent.is_empty());
                // A player who left, a closed world and a closed menu have no answer.
                ask(s, 7);
                crate::glue::trains::player_logged_out(s, player.uuid());
                assert_eq!(close(s, 7, [0; 3]), schedule);
                ask(s, 7);
                forget();
                assert_eq!(close(s, 7, [0; 3]), schedule);
                ask(s, 7);
                close_schedule(player);
                ask(s, 7);
                assert_eq!(close(s, 7, [0; 3]), schedule);
            },
        );
    }

    /// An answer cut short, or with a length that isn't one, leaves the editor waiting.
    #[test]
    fn a_malformed_answer_is_not_taken() {
        editing(
            "glue::trains::schedule_screen::tests::a_malformed_answer_is_not_taken",
            "minecraft:shulker_box",
            |s, player| {
                let schedule = held_schedule(s, player);
                OPEN.with_borrow_mut(|o| *o = Some(opened(schedule)));
                with_open(|o| {
                    open_editor(o, FIRST);
                    confirm_editor(&*s, o);
                });
                send(s, player);
                let (_, _, whole) = s.sent.pop().unwrap();
                for n in 0..whole.len() {
                    server_message(&whole[..n]);
                }
                let mut negative = whole[..5].to_vec();
                put_i32(&mut negative, -1);
                server_message(&negative);
                assert!(waiting());
                server_message(&whole);
                with_open(|o| assert!(o.editing.is_none()));
            },
        );
    }

    fn view(mouse: [f32; 2]) -> ScreenView<'static> {
        crate::platform::__private::built::ScreenView {
            id: "menu",
            mod_screen: None,
            menu: Some(MENU),
            title: None,
            rect: [0.0; 4],
            slots: 38,
            mouse,
            partial_tick: 0.0,
            regions: &[],
        }
        .into()
    }

    /// A key and a letter pressed, the wheel turned and the button clicked on the open screen:
    /// whether the game's own handling is held back.
    fn key(s: &mut TestServer, key: &str) -> bool {
        key_with(s, key, 0)
    }
    fn key_with(s: &mut TestServer, key: &str, mods: u32) -> bool {
        let mut cancelled = false;
        let view = view([0.0; 2]);
        crate::platform::dispatch_screen_key_pressed_pre(
            s,
            &view,
            key,
            false,
            mods,
            &mut cancelled,
        );
        cancelled
    }
    fn typed(s: &mut TestServer, c: char) {
        let view = view([0.0; 2]);
        crate::platform::dispatch_screen_char_typed_pre(s, &view, c, 0, &mut None, &mut false);
    }
    fn wheel(s: &mut TestServer, mouse: [f32; 2]) {
        wheel_with(s, mouse, -1.0, 0);
    }
    fn wheel_with(s: &mut TestServer, mouse: [f32; 2], by: f64, mods: u32) {
        let view = view(mouse);
        s.shift = mods & 1 != 0;
        crate::platform::dispatch_screen_mouse_scrolled_pre(s, &view, [0.0, by], mods, &mut false);
    }
    fn click(s: &mut TestServer, mouse: [f32; 2]) -> bool {
        let mut cancelled = false;
        let view = view(mouse);
        crate::platform::dispatch_screen_mouse_button_pressed_pre(
            s,
            &view,
            0,
            0,
            false,
            &mut cancelled,
        );
        cancelled
    }

    /// The place on the screen of the middle of `r`, a part of the window.
    fn middle(r: [f32; 4]) -> [f32; 2] {
        let (left, top) = corner([0.0; 2]);
        [left + r[0] + r[2] / 2.0, top + r[1] + r[3] / 2.0]
    }

    #[test]
    fn a_confirmed_part_changes_no_more_while_it_waits() {
        use crate::glue::trains::test_server::isolated_assembly;
        isolated_assembly(
            "glue::trains::schedule_screen::tests::a_confirmed_part_changes_no_more_while_it_waits",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                crate::glue::world::with_test_world(world, || {
                    let s = &mut s;
                    let threshold = middle(input_rect(29.0, 41.0));
                    let operator = middle(input_rect(0.0, 24.0));
                    let [x, y] = ghost_slot(0.0, 0.0, 0);
                    let slot = middle([x, y, 16.0, 16.0]);
                    s.screen_slots.get_mut().insert(0, [x, y]);
                    let start = || {
                        OPEN.with_borrow_mut(|o| *o = Some(opened(cargo(Stack::new()))));
                        with_open(|o| open_editor(o, FIRST));
                        LATER.take();
                    };
                    let field = || {
                        OPEN.with_borrow(|o| {
                            let o = o.as_ref().unwrap();
                            o.editing.as_ref().map(|e| (e.field.clone(), e.typing))
                        })
                    };
                    // Nothing clicked, and the slots show what the part has: kept at once.
                    start();
                    assert!(click(s, middle(EDITOR_CONFIRM)));
                    assert_eq!(field(), None);
                    assert!(LATER.take().0.is_empty());
                    for by_key in [true, false] {
                        start();
                        // A key or a click of the menu's own may change its slots.
                        let held_back = match by_key {
                            true => key(s, "key.keyboard.1"),
                            false => click(s, slot),
                        };
                        assert!(!held_back);
                        click(s, threshold);
                        typed(s, '1');
                        let unturned = field();
                        wheel(s, operator);
                        let before = field();
                        assert_ne!(before, unturned);
                        assert!(key(s, "key.keyboard.enter"));
                        assert!(waiting());
                        assert_eq!(LATER.take().0.len(), 1);
                        for k in ["enter", "backspace", "1", "e"] {
                            assert!(key(s, &format!("key.keyboard.{k}")), "{k}");
                        }
                        typed(s, '2');
                        wheel(s, operator);
                        for at in [
                            operator,
                            slot,
                            middle(EDITOR_CONFIRM),
                            middle(EDITOR_DELETE),
                        ] {
                            assert!(click(s, at));
                        }
                        assert_eq!(field(), before);
                        assert!(LATER.take().0.is_empty());
                        assert!(!key(s, "key.keyboard.escape"));
                    }
                });
            },
        );
    }

    /// A frame can take long while a big filter comes: the slots are there from the click that
    /// opens the editor, or turns its part to one with slots, and not from the next frame.
    #[test]
    fn an_opened_editor_s_slots_take_the_next_click() {
        use crate::glue::trains::test_server::isolated_assembly;
        isolated_assembly(
            "glue::trains::schedule_screen::tests::an_opened_editor_s_slots_take_the_next_click",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                crate::glue::world::with_test_world(world, || {
                    let s = &mut s;
                    let shown = |s: &TestServer| s.screen_slots.borrow().len();
                    let edit = |s: &TestServer, schedule, target| {
                        OPEN.with_borrow_mut(|o| *o = Some(opened(schedule)));
                        with_open(|o| apply(s, o, Change::Edit(target)));
                    };
                    let player = create_engine::ghost_menu::PLAYER_SLOTS;
                    edit(s, cargo(Stack::new()), FIRST);
                    let c = cargo(Stack::new()).entries[0].conditions[0][0].slots();
                    assert!(c > 0);
                    assert_eq!(shown(s), player + c);
                    let [x, y] = inventory_slot(0.0, 0.0, 0);
                    assert!(!click(s, middle([x, y, 16.0, 16.0])));

                    // A new condition is a delay, without slots, until the wheel turns it.
                    let new = Target::NewGroup { entry: 0 };
                    edit(s, cargo(Stack::new()), new);
                    assert_eq!(shown(s), player);
                    let slots = || {
                        OPEN.with_borrow(|o| {
                            let editing = o.as_ref().unwrap().editing.as_ref();
                            slots_of(&editing.unwrap().field)
                        })
                    };
                    let turns = (0..20).find(|_| {
                        wheel(s, middle(TYPE_INPUT));
                        slots() > 0
                    });
                    assert!(turns.is_some());
                    assert_eq!(shown(s), player + slots());
                });
            },
        );
    }

    #[test]
    fn a_stop_is_typed_picked_from_the_stations_and_edited_anywhere() {
        use crate::glue::trains::test_server::isolated_assembly;
        isolated_assembly(
            "glue::trains::schedule_screen::tests::a_stop_is_typed_picked_from_the_stations_and_edited_anywhere",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                crate::glue::world::with_test_world(world, || {
                    let s = &mut s;
                    let known = |name: &str, distance| KnownStation {
                        name: name.into(),
                        distance,
                        network: 0,
                    };
                    let schedule = Schedule {
                        entries: vec![Entry::station("Old", Vec::new())],
                        ..Default::default()
                    };
                    let stations = [known("Mill", 40), known("Mine", 10), known("Yard", 5)];
                    let sent = encode_opening(0, &schedule, &stations);
                    let (_, schedule, stations) = decode_opening(&sent).unwrap();
                    OPEN.with_borrow_mut(|o| {
                        *o = Some(Open {
                            stations,
                            ..opened(schedule)
                        })
                    });
                    with_open(|o| apply(&*s, o, Change::Edit(Target::Instruction(0))));
                    let stop = || {
                        OPEN.with_borrow(|o| {
                            let ed = o.as_ref().unwrap().editing.as_ref().unwrap();
                            let names: Vec<_> =
                                ed.offered().into_iter().map(str::to_owned).collect();
                            (box_text(&ed.field), names)
                        })
                    };
                    let (ctrl, all) = (2, "key.keyboard.a");
                    assert_eq!(stop(), ("Old".into(), vec![]));
                    click(s, middle(input_rect(0.0, 121.0)));
                    // Everything selected is typed over.
                    assert!(key_with(s, all, ctrl));
                    typed(s, 'm');
                    assert_eq!(stop(), ("m".into(), vec!["Mine".into(), "Mill".into()]));
                    key(s, "key.keyboard.down");
                    assert!(key(s, "key.keyboard.tab"));
                    assert_eq!(stop(), ("Mill".into(), vec![]));
                    // In the middle of the text, and no fourth `*`.
                    key(s, "key.keyboard.home");
                    key(s, "key.keyboard.right");
                    for c in "a****".chars() {
                        typed(s, c);
                    }
                    assert_eq!(stop().0, "Ma***ill");
                    key(s, "key.keyboard.delete");
                    key(s, "key.keyboard.backspace");
                    assert_eq!(stop().0, "Ma**ll");
                    // Escape puts the list away, then is the screen's.
                    key_with(s, all, ctrl);
                    key(s, "key.keyboard.delete");
                    assert_eq!(stop().1, ["Yard", "Mine", "Mill"]);
                    assert!(key(s, "key.keyboard.escape"));
                    assert_eq!(stop(), (String::new(), vec![]));
                    assert!(!key(s, "key.keyboard.escape"));
                    typed(s, 'Y');
                    assert_eq!(stop().1, ["Yard"]);
                    key(s, "key.keyboard.enter");
                    with_open(|o| {
                        let stop = Instruction::Destination("Y".into());
                        assert_eq!(o.schedule.entries[0].instruction, stop);
                    });
                });
            },
        );
    }

    #[test]
    fn a_long_text_shows_the_part_with_the_cursor() {
        let width = |s: &str| 6.0 * s.len() as f32;
        let mut text = TextEdit::new(TEXT_MAX);
        text.set_value("abcdefghij");
        assert_eq!(shown_part(&width, &text, 30.0), 5..10);
        text.set_cursor(0, false);
        assert_eq!(shown_part(&width, &text, 30.0), 0..5);
        assert_eq!(shown_part(&width, &text, 300.0), 0..10);
    }

    #[test]
    fn the_offered_list_turns_round_and_keeps_the_pick_in_sight() {
        let mut o = Offer::default();
        o.cycle(9, true);
        assert_eq!((o.picked, o.first), (8, 2));
        o.cycle(9, false);
        assert_eq!((o.picked, o.first), (0, 0));
        (0..7).for_each(|_| o.cycle(9, false));
        assert_eq!((o.picked, o.first), (7, 1));
    }

    /// A condition whose mod registered an editor: offered after Create's own types with its
    /// defaults, its inputs scrolled and typed into its `Data`, the keys it has no input for kept.
    #[test]
    fn another_mod_s_condition_is_added_and_edited_with_its_editor() {
        use crate::api::trains::schedule::{Editor, Input as In, PartKind as Of, register_editor};
        use crate::glue::trains::test_server::isolated_assembly;
        const MODES: &[&str] = &["test.mode.a", "test.mode.b"];
        isolated_assembly(
            "glue::trains::schedule_screen::tests::another_mod_s_condition_is_added_and_edited_with_its_editor",
            || {
                let int = |v| Tag::Int(v);
                let text = |v: &str| Tag::String(v.into());
                let defaults =
                    || Compound::from([("Speed".into(), int(40)), ("Kept".into(), Tag::Long(5))]);
                let editor = Editor::new()
                    .with_input(
                        In::number("Speed", 0, 40, 5, 100)
                            .with_step(5)
                            .with_title("Limit"),
                    )
                    .with_input(In::select("Mode", 40, 40, MODES))
                    .with_input(In::integer("Count", 80, 41))
                    .with_defaults(defaults());
                register_editor(Of::Condition, "test:limit", editor).unwrap();
                let name = Editor::new().with_input(In::text("Name", 0, 121));
                register_editor(Of::Condition, "test:named", name).unwrap();

                let first = Field::Condition(Condition::Powered);
                let own = Condition::IDS.len();
                let (kind, ids) = types(&first);
                assert_eq!(kind, "condition");
                assert_eq!(ids[..own], Condition::IDS[..]);
                assert_eq!(ids[own..], ["test:limit", "test:named"]);
                let instructions = types(&Field::Instruction(Instruction::default())).1;
                assert_eq!(instructions, Instruction::IDS);
                for (id, key) in [
                    ("test:limit", "test.schedule.condition.limit"),
                    ("powered", "create.schedule.condition.powered"),
                ] {
                    assert_eq!(type_key(kind, id), key);
                }

                let mut f = with_type(&first, own);
                assert_eq!(type_index(&f), own);
                let data = |f: &Field| data_of(f.addon().unwrap().1);
                assert_eq!(data(&f), defaults());
                let limit = ScrollInput::new(5, 101)
                    .with_shift_step(25)
                    .with_steps(5, 25);
                let line: Vec<_> = inputs(&f)
                    .iter()
                    .map(|(x, w, i)| (*x, *w, matches!(i, Input::Number(n) if *n == limit)))
                    .collect();
                assert_eq!(
                    line,
                    [(0.0, 40.0, true), (40.0, 40.0, false), (80.0, 41.0, false)]
                );
                assert_eq!(
                    [0, 1].map(|k| f.addon_title(k)),
                    [Some("Limit"), Some(UNTITLED)]
                );
                assert_eq!((value(&f, 0), value(&f, 1)), (40, 0));
                assert_eq!(box_text(&f), "");
                set_value(&mut f, 0, 65);
                assert!(text_allowed(&f, "-12") && text_allowed(&f, ""));
                assert!(!text_allowed(&f, "1x"));
                f.write("Count", text("12"));
                assert_eq!(box_text(&f), "12");
                // The untouched ones are saved as shown too.
                f.save_inputs();
                let saved = |speed, count| {
                    Compound::from([
                        ("Speed".into(), int(speed)),
                        ("Kept".into(), Tag::Long(5)),
                        ("Mode".into(), int(0)),
                        ("Count".into(), text(count)),
                    ])
                };
                assert_eq!(data(&f), saved(65, "12"));
                // Values out of an input's range show, and are saved, as its nearest.
                f.write("Speed", int(900));
                f.write("Mode", int(-3));
                f.write("Count", text("many"));
                assert_eq!((value(&f, 0), value(&f, 1)), (100, 0));
                f.save_inputs();
                assert_eq!(data(&f), saved(100, ""));

                // Closed as it opened, the editor saves what it showed.
                let mut o = opened(cargo(Stack::new()));
                open_editor(&mut o, FIRST);
                o.editing.as_mut().unwrap().field = with_type(&first, own);
                close_editor(&mut o, Some(&[]));
                let closed = Field::Condition(o.schedule.entries[0].conditions[0][0].clone());
                assert_eq!(data(&closed), saved(40, ""));

                let c = with_type(&first, own + 1);
                assert!(text_allowed(&c, "a * b * c * d * e"), "any text");

                // Only an entry whose every part has an editor may be copied.
                let entry = |i: Instruction, c: &str| Entry {
                    instruction: i,
                    conditions: vec![vec![Condition::Addon(Part::new(c, Vec::new()))]],
                };
                let stop = || Instruction::Destination("A".into());
                assert!(!opaque(&entry(stop(), "test:named")));
                assert!(opaque(&entry(stop(), "test:other")));
                let unknown = Instruction::Addon(Part::new("test:limit", Vec::new()));
                assert!(opaque(&entry(unknown, "test:named")), "no condition");
            },
        );
    }

    /// The server takes a condition the client made or changed only where it has its editor too,
    /// each input wrote what it can and the rest is as it was.
    #[test]
    fn the_server_checks_the_conditions_an_editor_made() {
        use crate::api::trains::schedule::{Editor, Input as In, PartKind as Of, register_editor};
        use crate::glue::trains::saved::compound_to_bytes;
        let test =
            "glue::trains::schedule_screen::tests::the_server_checks_the_conditions_an_editor_made";
        editing(test, "minecraft:shulker_box", |s, player| {
            let int = |v| Tag::Int(v);
            let text = |v: &str| Tag::String(v.into());
            let editor = Editor::new()
                .with_input(In::number("Speed", 0, 40, 5, 100))
                .with_input(In::select("Mode", 40, 40, &["a", "b"]))
                .with_input(In::text("Name", 80, 41))
                .with_defaults(Compound::from([("Kept".into(), Tag::Long(5))]));
            register_editor(Of::Condition, "test:limit", editor).unwrap();
            let digits = Editor::new().with_input(In::integer("Count", 0, 41));
            register_editor(Of::Condition, "test:count", digits).unwrap();
            let with = |parts: &[Part]| Schedule {
                entries: vec![Entry {
                    instruction: Instruction::Destination("A".into()),
                    conditions: vec![parts.iter().cloned().map(Condition::Addon).collect()],
                }],
                ..Schedule::default()
            };
            let part = |id: &str, data: &[(&str, Tag)]| {
                let data: Vec<_> = data.iter().map(|(k, v)| ((*k).into(), v.clone())).collect();
                Part::new(id, compound_to_bytes(&data.into_iter().collect()))
            };
            let limit = |more: &[(&str, Tag)]| {
                part("test:limit", &[&[("Kept", Tag::Long(5))], more].concat())
            };
            let mut send = |parts: &[Part]| {
                let edited = with(parts);
                s.told.clear();
                client_message(s, player, &encode(0, &edited, &[], None));
                let taken = held_schedule(s, player) == edited;
                assert_eq!(s.told.is_empty(), taken, "a refusal is told");
                taken
            };
            let long = |n: usize| text(&"é".repeat(n));
            assert!(send(&[limit(&[])]), "as its defaults");
            assert!(send(&[limit(&[
                ("Speed", int(5)),
                ("Mode", int(1)),
                ("Name", long(256))
            ])]));
            assert!(send(&[
                limit(&[("Speed", int(100))]),
                limit(&[("Speed", int(6))])
            ]));
            for bad in [
                ("Speed", int(4)),
                ("Speed", int(101)),
                ("Speed", Tag::Long(50)),
                ("Mode", int(2)),
                ("Mode", int(-1)),
                ("Name", long(257)),
                ("Name", int(1)),
                ("Other", int(1)),
            ] {
                assert!(!send(&[limit(std::slice::from_ref(&bad))]), "{bad:?}");
            }
            assert!(!send(&[part("test:limit", &[])]), "a key left out");
            assert!(!send(&[part("test:limit", &[("Kept", Tag::Long(6))])]));
            assert!(!send(&[part("test:other", &[])]), "no editor");
            for (count, taken) in [("12", true), ("", true), ("-3", true), ("1x", false)] {
                assert_eq!(
                    send(&[part("test:count", &[("Count", text(count))])]),
                    taken
                );
            }
            let mut more = limit(&[]);
            more.raw = Tag::Compound(Compound::from([
                ("Id".into(), text("test:limit")),
                ("Data".into(), Tag::Compound(data_of(&more))),
                ("Extra".into(), int(1)),
            ]))
            .to_network_bytes()
            .unwrap();
            assert!(!send(&[more.clone()]), "a key beside `Data`");

            // What the schedule already held stays, and goes on as a base for changes.
            let odd = part("test:limit", &[("Speed", int(900)), ("Own", int(7))]);
            let held = with(&[odd.clone(), more.clone()]);
            let stack = with_schedule(&s.stack("create:schedule", 1), &held);
            player.set_inventory_slot(s, 0, Some(stack)).unwrap();
            let mut send = |parts: &[Part]| {
                let edited = with(parts);
                client_message(s, player, &encode(0, &edited, &[], None));
                held_schedule(s, player) == edited
            };
            assert!(
                send(&[more.clone(), odd.clone(), odd.clone()]),
                "moved, copied"
            );
            let changed = |own| {
                part(
                    "test:limit",
                    &[("Speed", int(900)), ("Mode", int(1)), ("Own", int(own))],
                )
            };
            assert!(!send(&[changed(8)]));
            assert!(send(&[changed(7)]));
            assert!(send(&[]), "taken off");

            // One made and taken off again on the client was never here, whatever it held.
            let gone = part("test:limit", &[("Speed", int(5000))]);
            let kept = with(&[limit(&[])]);
            client_message(s, player, &encode(0, &kept, &[gone], None));
            assert_eq!(held_schedule(s, player), kept);

            // The editor is a condition's: an instruction of that id is not the client's to make.
            let mut other = kept.clone();
            other.entries[0].instruction = Instruction::Addon(limit(&[]));
            client_message(s, player, &encode(0, &other, &[], None));
            assert_eq!(held_schedule(s, player), kept);
        });
    }

    /// A condition put away or made another's in its editor is one the player took off, for a
    /// server without the editor too; a number of any type shows as Java's `getInt` reads it, and
    /// an input scrolls no further than it goes.
    #[test]
    fn an_edited_condition_is_taken_off_read_and_scrolled_as_in_java() {
        use crate::api::trains::schedule::{Editor, Input as In, PartKind as Of, register_editor};
        use crate::glue::trains::saved::{compound_to_bytes, part_read};
        use crate::glue::trains::test_server::isolated_assembly;
        let test = "glue::trains::schedule_screen::tests::an_edited_condition_is_taken_off_read_and_scrolled_as_in_java";
        isolated_assembly(test, || {
            let max = i32::MAX;
            let editor = Editor::new()
                .with_input(In::number("Speed", 0, 40, 0, 100))
                .with_input(In::number("Most", 40, 40, max, max).with_step(max));
            register_editor(Of::Condition, "test:speed", editor).unwrap();
            let part = |v: Tag| {
                let data = Compound::from([("Speed".into(), v)]);
                Part::new("test:speed", compound_to_bytes(&data))
            };
            let was = part(Tag::Int(40));
            let ends = [
                (Some(Condition::Powered), true),
                (None, true),
                (Some(Condition::Addon(part(Tag::Int(50)))), false),
                (Some(Condition::Addon(was.clone())), false),
            ];
            for (to, off) in ends {
                let mut o = opened(cargo(Stack::new()));
                open_editor(&mut o, FIRST);
                o.schedule.entries[0].conditions[0][0] = Condition::Addon(was.clone());
                let before = o.schedule.clone();
                let stacks: Option<&[Stack]> = to.is_some().then_some(&[]);
                let field = to.clone().unwrap_or(Condition::Addon(was.clone()));
                o.editing.as_mut().unwrap().field = Field::Condition(field);
                close_editor(&mut o, stacks);
                assert_eq!(o.removed.len(), usize::from(off), "{to:?}");
                let taken = before.may_become(&o.schedule, &o.removed, part_read, |_, _| false);
                assert_eq!(taken, off, "without an editor: {to:?}");
            }

            for (v, shown) in [
                (Tag::Byte(7), 7),
                (Tag::Long(50), 50),
                (Tag::Double(12.9f64.to_bits()), 12),
                (Tag::String("9".into()), 0),
            ] {
                let f = Field::Condition(Condition::Addon(part(v)));
                assert_eq!(value(&f, 0), shown);
            }

            let host = crate::platform::testing::FakeHost::new();
            let mut o = opened(cargo(Stack::new()));
            open_editor(&mut o, FIRST);
            o.editing.as_mut().unwrap().field = Field::Condition(Condition::Addon(was));
            let r = input_rect(40.0, 40.0);
            let (left, top) = corner(o.size);
            for up in [true, false] {
                let at = [left + r[0] + 1.0, top + r[1] + 1.0];
                assert_eq!(step_editor(&host, &mut o, at, up, false), None);
                assert_eq!(value(&o.editing.as_ref().unwrap().field, 1), max);
            }
        });
    }

    /// `ScrollInput.mouseScrolled` with Shift: to the next multiple of the input's shift step.
    #[test]
    fn shift_steps_an_input_to_the_next_multiple() {
        use crate::api::trains::schedule::{Editor, Input as In, PartKind as Of, register_editor};
        use crate::glue::trains::saved::compound_to_bytes;
        use crate::glue::trains::test_server::isolated_assembly;
        let test =
            "glue::trains::schedule_screen::tests::shift_steps_an_input_to_the_next_multiple";
        isolated_assembly(test, || {
            let editor = Editor::new()
                .with_input(In::number("By", 0, 40, 0, 100).with_shift_step(20))
                .with_input(In::number("Even", 40, 40, 0, 100).with_step(2));
            register_editor(Of::Condition, "test:speed", editor).unwrap();
            let data = Compound::from([("By".into(), Tag::Int(7)), ("Even".into(), Tag::Int(6))]);
            let addon = Condition::Addon(Part::new("test:speed", compound_to_bytes(&data)));
            let (delay, hour, minute, players) = (
                Condition::Delay {
                    value: 7,
                    unit: TimeUnit::Seconds,
                },
                [0, 0],
                [1, 1],
                Condition::PlayerCount {
                    count: 3,
                    exact: false,
                },
            );
            let time = Condition::TimeOfDay {
                hour: 8,
                minute: 7,
                rotation: 0,
            };
            let (mut s, world) = TestServer::with_create(&[], &[]);
            crate::glue::world::with_test_world(world, || {
                for (condition, [k, input], up, shown) in [
                    (delay.clone(), [0, 0], true, 15),
                    (delay, [0, 0], false, 0),
                    (time.clone(), hour, true, 12),
                    (time, minute, true, 15),
                    (players, [0, 0], true, 5),
                    (addon.clone(), [0, 0], true, 20),
                    (addon, [1, 1], true, 10),
                ] {
                    let mut o = opened(cargo(Stack::new()));
                    o.size = [0.0; 2];
                    open_editor(&mut o, FIRST);
                    let field = Field::Condition(condition.clone());
                    let (x, w, _) = inputs(&field).swap_remove(input);
                    o.editing.as_mut().unwrap().field = field;
                    OPEN.with_borrow_mut(|open| *open = Some(o));
                    let mouse = middle(input_rect(x, w));
                    wheel_with(&mut s, mouse, if up { 1.0 } else { -1.0 }, 1);
                    let now = OPEN.with_borrow(|o| {
                        value(&o.as_ref().unwrap().editing.as_ref().unwrap().field, k)
                    });
                    assert_eq!(now, shown, "{condition:?} {input}");
                }
            });
        });
    }

    /// An instruction whose mod registered an editor: offered after Create's own, saved as it shows,
    /// checked by the server, and taken off as another type is chosen. A condition's editor and
    /// summary of the same id are not its.
    #[test]
    fn another_mod_s_instruction_is_edited_and_checked_by_its_own_kind() {
        use crate::api::trains::schedule::{Editor, Input as In, PartKind as Of};
        use crate::api::trains::schedule::{Start, register_editor, register_instruction};
        use crate::glue::trains::saved::{compound_to_bytes, part_read};
        let test = "glue::trains::schedule_screen::tests::another_mod_s_instruction_is_edited_and_checked_by_its_own_kind";
        editing(test, "minecraft:shulker_box", |s, player| {
            let part = |id: &str, k: &str, v: i32| {
                let data = Compound::from([(k.into(), Tag::Int(v))]);
                Part::new(id, compound_to_bytes(&data))
            };
            let wide = Editor::new().with_input(In::number("Speed", 0, 40, 5, 1000));
            register_editor(Of::Condition, "test:limit", wide).unwrap();
            let own = Instruction::IDS.len();
            let first = Field::Instruction(Instruction::Rename("Old".into()));
            assert_eq!(types(&first).1.len(), own, "a condition's editor");
            let written = |_: &Compound| Text::literal("limited");
            let editor = Editor::new()
                .with_input(In::number("Speed", 0, 40, 5, 100))
                .with_summary(written);
            register_editor(Of::Instruction, "test:limit", editor).unwrap();
            let (kind, ids) = types(&first);
            assert_eq!(
                (kind, &ids[own..]),
                ("instruction", &["test:limit".to_owned()][..])
            );
            assert_eq!(type_key(kind, &ids[own]), "test.schedule.instruction.limit");
            let f = with_type(&first, own);
            assert_eq!(type_index(&f), own);

            // The one's summary fails and is dropped, the other's is not.
            let of = |kind: Of| Id::on("test:limit", kind.name());
            let failed = Role::ScheduleSummary.call(of(Of::Condition), "summary", || {
                panic!("the summary's own mistake")
            });
            assert_eq!(failed, None::<()>);
            assert!(Role::ScheduleSummary.dropped(of(Of::Condition)));
            let kept = Role::ScheduleSummary.call(of(f.kind()), "summary", || ());
            assert_eq!(kept, Some(()));
            assert_eq!(summary(&*s, &f).1, "limited");

            // Closed as it opened it writes what it showed. One that takes conditions gets one.
            register_instruction("test:limit", true, |_, _| Start::Next).unwrap();
            let edit = |schedule: &Schedule, field: &Field| {
                let mut o = opened(cargo(Stack::new()));
                open_editor(&mut o, FIRST);
                o.schedule = schedule.clone();
                let ed = o.editing.as_mut().unwrap();
                (ed.target, ed.field) = (Target::Instruction(0), field.clone());
                close_editor(&mut o, Some(&[]));
                o
            };
            let bare = Schedule {
                entries: vec![Entry {
                    instruction: Instruction::Rename("Old".into()),
                    conditions: Vec::new(),
                }],
                ..Schedule::default()
            };
            let made = edit(&bare, &f);
            let limit = |v| Instruction::Addon(part("test:limit", "Speed", v));
            assert_eq!(made.schedule.entries[0].instruction, limit(5));
            assert_eq!(made.schedule.entries[0].conditions.len(), 1);
            assert!(made.schedule.entries[0].shows_conditions(KNOWN));
            assert!(made.removed.is_empty() && !opaque(&made.schedule.entries[0]));

            // Another type takes it off, which a server without the editor takes too.
            let gone = edit(&made.schedule, &first);
            assert_eq!(gone.removed.len(), 1);
            let without = |to: &Open| {
                made.schedule
                    .may_become(&to.schedule, &to.removed, part_read, |_, _| false)
            };
            assert!(without(&gone));
            let same = edit(&made.schedule, &Field::Instruction(limit(9)));
            assert!(same.removed.is_empty() && !without(&same));

            // The server goes by the instruction's editor, its range, and what it held.
            let mut send = |i: Instruction, taken: bool| {
                let mut edited = made.schedule.clone();
                edited.entries[0].instruction = i;
                s.told.clear();
                client_message(s, player, &encode(0, &edited, &[], None));
                assert_eq!(held_schedule(s, player) == edited, taken);
                assert_eq!(s.told.is_empty(), taken, "a refusal is told");
            };
            for v in [5, 100, 60] {
                send(limit(v), true);
            }
            send(limit(101), false);
            send(Instruction::Addon(part("test:limit", "Own", 1)), false);
            send(Instruction::Addon(part("test:other", "Speed", 5)), false);
            // What a condition of that id holds is no base for an instruction.
            let mut held = made.schedule.clone();
            held.entries[0].conditions = vec![vec![Condition::Addon(part("test:limit", "Own", 1))]];
            let stack = with_schedule(&s.stack("create:schedule", 1), &held);
            player.set_inventory_slot(s, 0, Some(stack)).unwrap();
            let mut edited = held.clone();
            edited.entries[0].instruction = Instruction::Addon(part("test:limit", "Own", 1));
            client_message(s, player, &encode(0, &edited, &[], None));
            assert_eq!(held_schedule(s, player), held);
        });
    }

    /// The check of a schedule looks at each of its conditions once: what an editor made of them is
    /// one base, however many there are. A value no input writes stays one of its own.
    #[test]
    fn many_conditions_are_checked_against_few() {
        use crate::api::trains::schedule::{Editor, Input as In, PartKind as Of, register_editor};
        use crate::glue::trains::saved::compound_to_bytes;
        use crate::glue::trains::test_server::isolated_assembly;
        let test = "glue::trains::schedule_screen::tests::many_conditions_are_checked_against_few";
        isolated_assembly(test, || {
            let editor = Editor::new().with_input(In::number("Speed", 0, 40, 0, 1000));
            register_editor(Of::Condition, "test:speed", editor).unwrap();
            let part = |v: i32, own: i32| {
                let data = [("Speed".into(), Tag::Int(v)), ("Own".into(), Tag::Int(own))];
                Part::new("test:speed", compound_to_bytes(&Compound::from(data)))
            };
            let parts = (0..500)
                .map(|v| part(v, 7))
                .chain([part(-5, 7), part(3, 8)]);
            let current = Schedule {
                entries: vec![Entry::station(
                    "A",
                    vec![parts.map(Condition::Addon).collect()],
                )],
                ..Schedule::default()
            };
            let edits = Edits::of(&current);
            assert_eq!(edits.conditions["test:speed"].bases.len(), 3);
            for own in [7, 8] {
                assert!(edits.may_leave(Of::Condition, &part(700, own)));
            }
            assert!(edits.may_leave(Of::Condition, &part(-5, 7)));
            assert!(
                !edits.may_leave(Of::Condition, &part(-5, 8))
                    && !edits.may_leave(Of::Condition, &part(-6, 7))
            );
            assert!(!edits.may_leave(Of::Condition, &part(700, 9)));
        });
    }

    #[test]
    fn unknown_part_is_read_only_with_reason_in_screen() {
        let p = Part::new("railways:loaded", Vec::new());
        let host = crate::platform::testing::FakeHost::new();
        assert_eq!(unknown_label(&host, &p), "railways:loaded");
        assert!(crate::glue::lang::SCHEDULE_UNKNOWN_PART.starts_with("create."));
        assert!(crate::glue::lang::SCHEDULE_UNKNOWN_PART_REASON.starts_with("create."));
    }
}
