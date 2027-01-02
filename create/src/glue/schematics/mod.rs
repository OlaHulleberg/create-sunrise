//! Create's schematics (`content/schematics`): the schematic and quill's save, the schematic
//! table's upload, a schematic deployed, and the schematicannon printing it. Rules are the
//! engine's (`create_engine::schematic`, `create_engine::schematicannon`); files, stacks and items
//! go through `body`.
//!
//! Cannons are typed state here, ticked only when one needs it (`Cannon::next_wake`); a
//! schematic is parsed and its palette resolved to block states once per load; NBT only at a
//! chunk's save. The cannon and the table are block entity types of their own whose five slots
//! are a hopper's menu (Create gives them no item handler, so no face reaches them); the
//! cannon's barrel is drawn from where it aims, kept in its block entity's data (`Aim`).
//!
//! Players work them as in Create: the quill's corners, outline and prompt (`quill`), the held
//! schematic's tools, their selection overlay and its place kept in sync with the server
//! (`tools`, `transform`), its edit screen (`deploy`), and the table's and the cannon's screens
//! (`screens`); the `create_debug` commands remain for scripted tests.
//!
//! The engine numbers block states as `u32`s; the API's `BlockState` is a key and an ordinal, so
//! the states a cannon meets are numbered here as it meets them (`intern`).
//!
//! The cannon prints as Create's does: belts with their connector from the end that lays them
//! (`launchBelt`, each segment cased as the schematic's belt block entity's `Casing`), the
//! second half of doors, tall plants and beds (`setPlacedBy`), and the schematic's entities
//! last (`launchEntity`: item frames and armor stands with what they hold and wear; super glue
//! as a glue area of the world's own, wearing down a super glue item: `ItemUseType.DAMAGE`); a
//! book or a clipboard in its book slot becomes the print's material checklist
//! (`tickPaperPrinter`).
//! A printed block merges the schematic's block entity data into the placed block entity
//! (`prepareBlockEntityData`: blocks tagged `create:safe_nbt`, such as signs, banners, placards
//! and links, and copycats; not a chest's items). Then `setPlacedBy` runs with the launched stack
//! but no player.
//!
//! Table (`upload`) and instant uploads keep the player's latest schematics in the mod's game data folder
//! (`ServerSchematicLoader`, `maxSchematics`).
//!
//! Schematic palette entries use the state's redstone conduction. Where it needs a block entity
//! at the schematic position (e.g. shulker boxes), the SDK cannot answer without a placed cell;
//! those entries still use the full collision cube approximation.

pub mod body;
mod deploy;
mod quill;
pub(crate) use quill::face_of;
mod renderer;
pub(crate) mod riding;
pub(in crate::glue) mod saved_data;
mod screens;
mod settings;
mod sheets;
mod shots;
pub(crate) use quill::leave;
pub(crate) use settings::{chunk_sent, chunk_unwatched, player_logged_in};
mod tools;
mod transform;
pub(crate) use transform::trace_until;
mod upload;

pub(crate) fn player_logged_out(player: u128) {
    settings::player_logged_out(player);
    upload::player_logged_out(player);
}

/// Drop resolved schematic preview `ModelRef`s on client resource reload.
pub(crate) fn forget_models() {
    tools::forget_models();
}

use super::contraptions::log as changes;
use super::decor::has_block_entity;
use super::items::blueprint;
use super::packages::{self, block_of, debug_verb, feedback, ints, text};
use super::persist;
use super::server::ServerLevel;
use super::states;
use super::subsystem::Subsystem;
use super::world::level_index;
use super::{finite_f32, finite_f64};
use crate::glue::addon_calls::Role;
use crate::glue::config;
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::glue::owned::OwnedInventory as _;
use crate::glue::subsystem::CommandCall;
use crate::platform::{
    BlockEntityOnLoadEvent, BlockEntityPart, BlockEntityRef, BlockEntityTypeKey,
    BlockEntityUpdateTagEvent, BlockKey, BlockPart, BlockShapeKind, BlockState, BlockUpdateFlags,
    ClientHost, Command, CommandArgumentValue, Compound, ContentsChangedEvent, Direction,
    EntityRef, Flow, Host, HostBlockStates, HostTransaction, ITEMS, ItemKey, ItemPart,
    ItemResource, ItemStack, LevelRef, MenuPart, MenuScreen, ModContainer, OnBlockPlacedByEvent,
    PlayerRef, Registrar, RegistrationContext, ResourceHandler, ServerHost, SoundSource, Tag,
};
use create_engine::Block;
use create_engine::pos::{checked_add, saturating_add};
use create_engine::printed::Turn;
use create_engine::schematic::{
    self as sch, Class, Mirror, Need, Packed, PaletteState, Rotation, SchematicData, Structure,
};
use create_engine::schematic_capture::{Capture, DataLeft, OverLimit};
use create_engine::schematic_copies::{CellData, Laid, Refused, Repeat, lay};
use create_engine::schematic_file::Limits;
use create_engine::schematicannon::{
    self as cn, Blueprint, Cannon, CannonWorld, Configure, EMPTY_SCHEMATIC, Entry, Like, Loaded,
    Options, Printer, Requirement, Spot,
};
use create_engine::structure_log::Taken;
use saved_data::Access;
pub(in crate::glue) use saved_data::{
    carried, entity_from_java, from_java, holds_carried, holds_javas, java_version, javas_buffer,
    javas_networks, settings_from_java, stack_from_java, state_from_java,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

const KEY: &str = "create_schematics";
/// The column list an older version kept and the block entity key its entries are now.
const SAVED: [(&str, &str); 1] = [("cannons", "Schematicannon")];
const SCHEMATIC: &str = "create:schematic";
pub(crate) const QUILL: &str = "create:schematic_and_quill";
const GUNPOWDER: &str = "minecraft:gunpowder";
/// `SchematicannonInventory`: schematic in, schematic out, book in, book out, gunpowder.
const CANNON_SLOTS: usize = 5;
const CANNON_MENU: &str = "create:schematicannon";
const TABLE_MENU: &str = "create:schematic_table";
/// The key in a cannon's block entity data under which clients find where its barrel aims:
/// `[has a target, x, y, z, resting yaw's bits]`.
const AIM: &str = "Aim";
/// The key beside it for the item it waits for (`missingItem`), an empty text for none.
const MISSING: &str = "MissingItem";
/// The key beside it for what else its screen shows (`screens::cannon_data`).
const SCREEN: &str = "Screen";
/// Under which a cannon's entry keeps where its print stands (`SchematicPrinter.write`).
const PRINTER: &str = "Printer";
/// The custom data under which a cannon's item keeps its options (`SCHEMATICANNON_OPTIONS`).
const OPTIONS_KEY: &str = "create:schematicannon_options";

/// `Block.UPDATE_CLIENTS | Block.UPDATE_KNOWN_SHAPE`, as `placeSchematicBlock` sets a block.
fn place_flags() -> BlockUpdateFlags {
    BlockUpdateFlags::CLIENTS | BlockUpdateFlags::KNOWN_SHAPE
}

/// What a cannon's clients are told of it: its aim, its missing item, the rest of its screen
/// and its last shot.
type Shown = (
    Option<[i32; 3]>,
    Option<cn::Held>,
    Vec<i32>,
    Option<([i32; 3], u64)>,
);

/// A level's cannons and when each wants its next tick.
#[derive(Default)]
struct Dim {
    cannons: HashMap<[i32; 3], Cannon>,
    wakes: BTreeSet<(u64, [i32; 3])>,
    wake_of: HashMap<[i32; 3], u64>,
    /// What was last given to clients.
    sent: HashMap<[i32; 3], Shown>,
}

impl Dim {
    fn wake(&mut self, pos: [i32; 3], at: u64) {
        if let Some(old) = self.wake_of.get(&pos).copied() {
            if old <= at {
                return;
            }
            self.wakes.remove(&(old, pos));
        }
        self.wakes.insert((at, pos));
        self.wake_of.insert(pos, at);
    }
    fn forget(&mut self, pos: [i32; 3]) {
        self.cannons.remove(&pos);
        self.unwake(pos);
        self.sent.remove(&pos);
    }
    fn unwake(&mut self, pos: [i32; 3]) {
        if let Some(old) = self.wake_of.remove(&pos) {
            self.wakes.remove(&(old, pos));
        }
    }
}

/// Something that happened to a cannon outside its tick, handled at its level's tick.
enum Event {
    /// A cannon placed at a position.
    Arrived(usize, [i32; 3]),
    /// Placed by a player looking at this yaw (`setPlacedBy`), from an item with these options.
    Placed(usize, [i32; 3], f32, Options),
    /// Its slots (true) or neighbours changed.
    Wake(usize, [i32; 3], bool),
}

impl Event {
    fn dim(&self) -> usize {
        match self {
            Event::Arrived(d, ..) | Event::Placed(d, ..) | Event::Wake(d, ..) => *d,
        }
    }

    fn at(&self, dim: usize, pos: [i32; 3]) -> bool {
        let (Event::Arrived(d, p) | Event::Placed(d, p, ..) | Event::Wake(d, p, _)) = self;
        (*d, *p) == (dim, pos)
    }
}

/// The states a cannon met, numbered from 1, both ways.
#[derive(Default)]
struct Interned {
    states: Vec<BlockState>,
    ids: HashMap<BlockState, u32>,
}

thread_local! {
    static CANNONS: RefCell<Option<Vec<Dim>>> = const { RefCell::new(None) };
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    static INTERNED: RefCell<Interned> = RefCell::new(Interned::default());
    /// A cannon's own slot writes while it ticks (or the table's upload) are not a change from
    /// outside (`contents_changed` fires inside them).
    static OWN_WRITE: Cell<bool> = const { Cell::new(false) };
}

/// The cannon's and the table's block entity types, and the barrel's two partial models.
static KINDS: OnceLock<(BlockEntityTypeKey, BlockEntityTypeKey)> = OnceLock::new();
static BARREL: OnceLock<(BlockKey, BlockKey)> = OnceLock::new();

fn with<R>(dim: usize, f: impl FnOnce(&mut Dim) -> R) -> R {
    CANNONS.with_borrow_mut(|c| {
        let levels = c.get_or_insert_with(Vec::new);
        if levels.len() <= dim {
            levels.resize_with(dim + 1, Dim::default);
        }
        f(&mut levels[dim])
    })
}

fn present() -> bool {
    CANNONS.with_borrow(Option::is_some)
}

/// The engine's number for `state`.
fn intern(state: BlockState) -> u32 {
    INTERNED.with_borrow_mut(|t| {
        if let Some(&id) = t.ids.get(&state) {
            return id;
        }
        t.states.push(state);
        let id = t.states.len() as u32;
        t.ids.insert(state, id);
        id
    })
}

/// The state the engine's number `id` is.
fn interned(id: u32) -> Option<BlockState> {
    let i = id.checked_sub(1)? as usize;
    INTERNED.with_borrow(|t| t.states.get(i).copied())
}

fn now(lv: &ServerLevel<'_>) -> u64 {
    lv.game_time().max(0) as u64
}

/// Where a cannon's clients find its barrel aimed: `[has a target, x, y, z, resting yaw's bits]`
/// (`AIM`), else no target and a yaw of 0.
fn decode_aim(a: &[i32]) -> (Option<[i32; 3]>, f32) {
    match a {
        [has, x, y, z, yaw] => (
            (*has != 0).then_some([*x, *y, *z]),
            crate::glue::f32_from_int_bits(*yaw),
        ),
        _ => (None, 0.0),
    }
}

/// A cannon from its saved numbers (`Nums`: fuel, replace mode, skip missing, replace block
/// entities, blocks placed, blocks to place, resting yaw's bits). Counts are never negative.
fn cannon_from_nums(pos: [i32; 3], n: &[i32]) -> Cannon {
    let num = |i: usize| n.get(i).copied().unwrap_or(0);
    let mut cannon = Cannon::new(pos, Options::saved(num(1), num(2), num(3)));
    cannon.fuel = num(0).max(0);
    cannon.blocks_placed = num(4).max(0);
    cannon.blocks_to_place = num(5).max(0);
    cannon.default_yaw = crate::glue::f32_from_int_bits(num(6));
    cannon
}

/// The ticks a block in flight has left at `now`, as saved: not past `i32`'s range.
fn ticks_left(land_at: u64, now: u64) -> i32 {
    i32::try_from(land_at.saturating_sub(now.saturating_add(1))).unwrap_or(i32::MAX)
}

/// When a block saved with `left` ticks to go lands, loaded at `now`: never before the next
/// tick, and never past `u64`'s range.
fn lands_at(now: u64, left: i32) -> u64 {
    let left = u64::try_from(left.max(0)).unwrap_or(0);
    now.saturating_add(left).saturating_add(1)
}

thread_local! {
    static TURNS: RefCell<sch::Turns> = RefCell::default();
    /// The blocks and items [`name_unknown_item`] has logged.
    static UNKNOWN: RefCell<HashSet<(String, String)>> = RefCell::default();
    /// Whether the table's screen drew this frame: the wheel then chooses its schematic.
    static TABLE_OPEN: Cell<bool> = const { Cell::new(false) };
}

pub struct Schematics;

impl Subsystem for Schematics {
    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        match channel {
            quill::CHANNEL => quill::client_message(host, player, data),
            upload::CHANNEL => upload::client_message(host, player, data),
            _ => return false,
        }
        true
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        if channel != quill::CHANNEL {
            return false;
        }
        quill::settings(host, data);
        true
    }

    fn client_tick(&self, host: &mut dyn crate::platform::ClientHost) {
        quill::tick(host);
        deploy::tick(host);
        tools::tick(host);
        upload::client_tick(host);
        shots::client_tick(host);
    }

    fn client_logging_out(&self) {
        upload::client_logging_out();
    }

    fn client_reset(&self) {
        quill::reset();
        deploy::reset();
        tools::reset();
        screens::reset();
        shots::reset();
    }

    fn interaction_key(
        &self,
        host: &mut dyn crate::platform::ClientHost,
        event: &mut crate::platform::InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        if quill::interaction_key(host, event) == Flow::Cancel
            || deploy::interaction_key(host, event) == Flow::Cancel
        {
            return Flow::Cancel;
        }
        tools::interaction_key(host, event)
    }

    fn input_key(
        &self,
        host: &mut dyn crate::platform::ClientHost,
        event: &mut crate::platform::InputKeyEvent<'_>,
    ) {
        tools::input_key(host, event);
    }

    fn render_gui_post(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::RenderGuiPostEvent<'_>,
    ) {
        tools::render_gui_post(host, event);
    }

    fn mouse_scrolling(
        &self,
        host: &mut dyn crate::platform::ClientHost,
        event: &mut crate::platform::MouseScrollingEvent,
    ) -> Flow {
        if quill::mouse_scrolling(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        tools::mouse_scrolling(host, event)
    }

    fn submit_custom_geometry(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
    ) {
        tools::submit_custom_geometry(host, event);
    }

    fn prepare_render_buffers(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    ) {
        quill::prepare_render_buffers(host, event);
        tools::prepare_render_buffers(event);
    }

    fn screen_render_post(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::ScreenRenderPostEvent<'_>,
    ) {
        quill::screen_render_post(host, event);
        deploy::screen_render_post(host, event);
    }

    fn screen_mouse_pressed(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        if quill::screen_mouse_pressed(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        deploy::screen_mouse_pressed(host, event)
    }

    fn text_boxes(&self, each: &mut dyn FnMut(&mut super::text_box::TextBox)) {
        quill::text_boxes(each);
        deploy::text_boxes(each);
    }

    fn screen_mouse_scrolled(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        if TABLE_OPEN.get() && event.scroll[1] != 0.0 && host.mod_screen().is_none() {
            let ([x, y, ..], mouse) = (event.screen.rect, event.screen.mouse);
            let at = [mouse[0] - x, mouse[1] - y];
            screens::scroll_table(host, at, event.scroll[1], super::keys::shift(host));
            return Flow::Cancel;
        }
        deploy::screen_mouse_scrolled(host, event)
    }

    fn screen_key_pressed(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        if quill::screen_key_pressed(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        deploy::screen_key_pressed(host, event)
    }

    fn screen_char_typed(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::ScreenCharTypedPreEvent<'_>,
    ) -> Flow {
        if quill::screen_char_typed(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        deploy::screen_char_typed(host, event)
    }

    fn screen_closing(
        &self,
        host: &dyn crate::platform::ClientHost,
        screen: &crate::platform::ScreenView<'_>,
    ) {
        TABLE_OPEN.set(false);
        quill::screen_closing(host, screen);
        deploy::screen_closing(host, screen);
    }

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        tools::register(r);
        shots::register(r);
        let cannon = r
            .block_entity_type("create:schematicannon")
            .blocks(&["create:schematicannon"])
            .build();
        let table = r
            .block_entity_type("create:schematic_table")
            .blocks(&["create:schematic_table"])
            .build();
        super::entity_data::attach(r, &cannon);
        super::entity_data::attach(r, &table);
        let _ = KINDS.set((cannon, table));
        // Their slots: Create gives them no item handler, so no face reaches them; their menus
        // have a hopper's five slots (the table's screen shows its two).
        for (b, menu) in [
            (Block::Schematicannon, CANNON_MENU),
            (Block::SchematicTable, TABLE_MENU),
        ] {
            r.block_container(
                &states::key(b),
                ModContainer {
                    insert_rules: Vec::new(),
                    slots: CANNON_SLOTS,
                    faces: std::array::from_fn(|_| Vec::new()),
                    inputs: Vec::new(),
                    outputs: Vec::new(),
                    menu: Some(menu.into()),
                },
            );
        }
        r.menu_part(CANNON_MENU, CannonMenu);
        for (menu, factory) in [
            (
                CANNON_MENU,
                Arc::new(cannon_screen) as Arc<dyn crate::platform::MenuScreenFactory>,
            ),
            (TABLE_MENU, Arc::new(table_screen)),
        ] {
            if let Err(e) = r.register_menu_screen(menu, factory) {
                crate::create_log!("[create] the {menu} screen was refused: {e}");
            }
        }
        for kind in [cannon, table] {
            if let Err(e) = r.block_entity_part(&kind, SchematicEntity) {
                crate::create_log!(
                    "[create] the schematic block entities' part was refused: {e:?}"
                );
            }
        }
        states::block_part(r, Block::Schematicannon, CannonBlock);
        let key = r.item_key("create:schematicannon");
        r.item_part(key, CannonItem);
        let _ = BARREL.set((
            r.block_key("create:part_schematicannon_connector"),
            r.block_key("create:part_schematicannon_pipe"),
        ));
    }

    fn world_closed(&self) {
        CANNONS.with_borrow_mut(|c| *c = None);
        EVENTS.with_borrow_mut(Vec::clear);
        INTERNED.with_borrow_mut(|t| *t = Interned::default());
        upload::clear();
        TURNS.take();
        quill::forget_saves();
        settings::clear();
        riding::forget();
    }

    fn broken_for_landing(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], old: u32) -> bool {
        if block_of(old) == Some(Block::Schematicannon) {
            cannon_gone(lv.dim, pos);
        }
        true
    }

    /// A cannon placed or gone. One that went is forgotten here and not in the level's tick: a
    /// structure that lands another there loads what it brought before that.
    fn block_changed(
        &self,
        dim: usize,
        pos: [i32; 3],
        old: u32,
        new: u32,
        _: crate::platform::BlockUpdateFlags,
    ) {
        let (was, is) = (
            block_of(old) == Some(Block::Schematicannon),
            block_of(new) == Some(Block::Schematicannon),
        );
        if was && !is {
            cannon_gone(dim, pos);
        } else if is && !was {
            EVENTS.with_borrow_mut(|e| e.push(Event::Arrived(dim, pos)));
        }
    }

    /// A cannon looks round again (`neighbourCheckCooldown`).
    fn neighbor_changed(&self, dim: usize, pos: [i32; 3], state: u32) {
        if block_of(state) == Some(Block::Schematicannon) {
            EVENTS.with_borrow_mut(|e| e.push(Event::Wake(dim, pos, false)));
        }
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        level_tick(lv);
    }

    fn idle_tick(&self, lv: &mut ServerLevel<'_>) {
        settings::answer(lv);
    }

    fn chunk_load(&self, lv: &mut ServerLevel<'_>, _: [i32; 2], data: &Compound) {
        if let Some(Tag::Compound(own)) = data.get(&KEY.into()) {
            chunk_load(lv, own);
        }
    }

    /// `SchematicannonBlockEntity.write` of column `chunk`.
    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut super::entity_data::Entities,
    ) {
        save_cannons(lv, |p| [p[0] >> 4, p[2] >> 4] == chunk, out);
    }

    fn load_entity(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
        if block != Block::Schematicannon {
            return;
        }
        let own = super::entity_data::join(tag, pos, "Pos", &SAVED);
        if own.is_empty() {
            emptied(lv, pos);
        } else {
            chunk_load(lv, &own);
        }
    }

    fn saved_keys(&self, block: Block) -> &'static [&'static str] {
        if block == Block::Schematicannon {
            &[SAVED[0].1]
        } else {
            &[]
        }
    }

    /// A cannon rides with what its block entity saves, the blocks it has in flight too.
    fn carry_out(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, out: &mut Compound) {
        if block != Block::Schematicannon {
            return;
        }
        let mut saved = super::entity_data::Entities::new();
        save_cannons(lv, |p| *p == pos, &mut saved);
        out.extend(saved.into_values().flatten());
        with(lv.dim, |d| d.forget(pos));
    }

    fn carry_saved(
        &self,
        _host: &dyn crate::platform::Host,
        _state: crate::platform::BlockState,
        block: Block,
        own: &Compound,
        out: &mut Compound,
    ) {
        if block == Block::Schematicannon {
            let keep = |k: &&str| Some(((**k).into(), own.get(&(**k).into())?.clone()));
            out.extend(self.saved_keys(block).iter().filter_map(keep));
        }
    }

    fn carry_in(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: Block,
        data: &Compound,
        _turn: create_engine::contraption::Transform,
    ) {
        self.load_entity(lv, pos, block, data);
    }

    /// `SchematicannonRenderer` in `renderBlockEntities`, its barrel at rest.
    fn draw_carried(
        &self,
        _host: &dyn ClientHost,
        block: Block,
        event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        if block == Block::Schematicannon {
            let (_, yaw) = decode_aim(&ints(event.entity.nbt().get(&AIM.into())));
            draw_barrel(&mut *event.draw, cn::aim(event.pos, None, yaw), 0.0);
        }
        false
    }

    /// A column left a level: its cannons are forgotten (kept in its save).
    fn chunk_unload(&self, dim: usize, chunk: [i32; 2]) {
        if !present() {
            return;
        }
        let inside = |p: &[i32; 3]| [p[0] >> 4, p[2] >> 4] == chunk;
        with(dim, |d| {
            let gone: Vec<[i32; 3]> = d.cannons.keys().filter(|p| inside(p)).copied().collect();
            for p in gone {
                d.forget(p);
            }
        });
    }

    fn register_commands(
        &self,
        _host: &mut dyn ServerHost,
        commands: &mut Vec<crate::platform::Command>,
    ) {
        for usage in [
            // The schematic and quill's two corners and its prompt (`instant`: the creative
            // convert button).
            "create_debug schematic save <from:block_pos> <to:block_pos> <name:word> [instant:word]",
            // The schematic table given a file from the server's own `schematics/`.
            "create_debug schematic upload <pos:block_pos> <name:word>",
            // The held schematic deployed (`SchematicHandler` deploy and its tools).
            "create_debug schematic deploy <name:word> <anchor:block_pos> [rotation:word] [mirror:word]",
            // A cannon's state and its screen's options.
            "create_debug schematicannon <pos:block_pos> [option:text]",
        ] {
            commands.push(Command::op(usage, 2));
        }
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
        let Some(verb) = debug_verb(event, &["schematic", "schematicannon"]) else {
            return Flow::Continue;
        };
        let player = packages::command_player(event.source);
        let Some(dimension) = event.command.dimension.id(&*host).map(str::to_owned) else {
            return Flow::Cancel;
        };
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return Flow::Cancel;
        };
        let cmd = event.command;
        let pos = |name: &str| match cmd.argument(name) {
            Some(CommandArgumentValue::BlockPos(p)) => Some(*p),
            _ => None,
        };
        let word = |name: &str| match cmd.argument(name) {
            Some(CommandArgumentValue::String(s)) => Some(s.clone()),
            _ => None,
        };
        let name = player
            .and_then(|p| p.name(&*lv.host).map(str::to_owned))
            .unwrap_or_default();
        let lines = match (verb, cmd.literals.get(2).map(String::as_str)) {
            ("schematicannon", _) => match pos("pos") {
                Some(p) => {
                    let option = word("option").unwrap_or_default();
                    let words: Vec<&str> = option.split_whitespace().collect();
                    vec![cannon_command(&mut lv, p, &words)]
                }
                None => vec!["usage: create_debug schematicannon <x y z> [option]".into()],
            },
            (_, Some("save")) => match (pos("from"), pos("to"), word("name")) {
                (Some(a), Some(b), Some(file)) => debug_save(
                    &mut lv,
                    player,
                    a,
                    b,
                    &file,
                    word("instant").as_deref() == Some("instant"),
                ),
                _ => vec![
                    "usage: create_debug schematic save <x y z> <x y z> <name> [instant]".into(),
                ],
            },
            (_, Some("upload")) => match (pos("pos"), word("name")) {
                (Some(p), Some(file)) => upload::from_server(&mut lv, &name, p, &nbt_file(&file)),
                _ => vec!["usage: create_debug schematic upload <x y z> <name>".into()],
            },
            (_, Some("deploy")) => match (word("name"), pos("anchor")) {
                (Some(file), Some(anchor)) => vec![deploy(
                    &mut lv,
                    player,
                    &nbt_file(&file),
                    anchor,
                    word("rotation").as_deref(),
                    word("mirror").as_deref(),
                )],
                _ => vec![
                    "usage: create_debug schematic deploy <name> <x y z> [rotation] [mirror]"
                        .into(),
                ],
            },
            _ => vec!["usage: create_debug schematic save|upload|deploy ...".into()],
        };
        for l in lines {
            feedback(lv.host, l);
        }
        Flow::Cancel
    }
}

/// An inventory a cannon takes from (`attachedInventories`): any block's `ITEMS` through the
/// face toward the cannon.
type Items = crate::platform::Capability<dyn ResourceHandler<ItemResource>>;

/// What a cannon reaches of the game while it ticks.
struct World<'a, 'l> {
    access: Access,
    lv: &'a mut ServerLevel<'l>,
    pos: [i32; 3],
    found: Option<Found>,
    stock: Stock,
    /// Whose turn (`sch::Turns`) this tick of the cannon is.
    turn: Option<String>,
    /// What the inventories held before it took anything in this tick.
    before: Option<Held>,
    /// Where it placed blocks in this tick.
    placed: Vec<[i32; 3]>,
}

/// The inventories beside a cannon, whether one is a creative crate, and where each stands.
type Found = (Vec<Items>, bool, Vec<[i32; 3]>);

/// How many of each item the inventories have, by the block that keeps them.
type Held = BTreeMap<[i32; 3], Vec<(ItemResource, i64)>>;

/// `findInventories`, once per tick, kept in `slot`.
fn inventories<'f>(
    slot: &'f mut Option<Found>,
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
) -> &'f Found {
    slot.get_or_insert_with(|| {
        let (mut invs, mut places) = (Vec::new(), Vec::new());
        let mut seen_vaults: Vec<[i32; 3]> = Vec::new();
        let mut creative = false;
        for (o, face) in SIDES {
            let at = saturating_add(pos, o);
            if !loaded_at(lv, at) {
                continue;
            }
            let block = block_of(lv.block(at));
            if block == Some(Block::CreativeCrate) {
                creative = true;
            }
            // A vault reached from two sides is one inventory.
            if block == Some(Block::ItemVault) {
                let dim = lv.dim;
                let first = super::world::with_world(|w| w.dims[dim].vaults.inventory(at))
                    .flatten()
                    .and_then(|parts| parts.iter().min().copied())
                    .unwrap_or(at);
                if seen_vaults.contains(&first) {
                    continue;
                }
                seen_vaults.push(first);
            }
            if let Some(items) = lv.level.capability(&mut *lv.host, &ITEMS, at, Some(face)) {
                invs.push(items);
                places.push(at);
            }
        }
        (invs, creative, places)
    })
}

/// Whether `pos` is inside the world and its column is loaded.
fn loaded_at(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> bool {
    lv.level.in_world_bounds(&*lv.host, pos) == Some(true) && lv.is_loaded(pos)
}

/// `Iterate.directions`: down, up, north, south, west, east; each the face toward the cannon.
const SIDES: [([i32; 3], Direction); 6] = [
    ([0, -1, 0], Direction::Up),
    ([0, 1, 0], Direction::Down),
    ([0, 0, -1], Direction::South),
    ([0, 0, 1], Direction::North),
    ([-1, 0, 0], Direction::East),
    ([1, 0, 0], Direction::West),
];

/// The cannon's or table's block entity.
fn entity(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<BlockEntityRef> {
    lv.host.block_entity(lv.level, pos)
}

/// The five slots of the block entity at `pos`.
fn slots(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Vec<Option<ItemStack>> {
    let be = entity(lv, pos);
    (0..CANNON_SLOTS as u32)
        .map(|i| be.and_then(|be| be.item_slot(&*lv.host, i).ok().flatten()))
        .collect()
}

/// `ServerLevel::set_slots` as the cannon's or the table's own write (`OWN_WRITE`).
#[must_use]
fn write_own(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    writes: &[(usize, Option<ItemStack>)],
) -> bool {
    OWN_WRITE.set(true);
    let committed = lv.set_slots(pos, writes);
    OWN_WRITE.set(false);
    committed
}

fn item_is(host: &dyn Host, stack: &ItemStack, id: &str) -> bool {
    packages::body::item_id(host, stack) == id
}

/// Where each item lies in the inventories beside a cannon, by inventory and index: read once a
/// tick, and again after the cannon took something.
#[derive(Default)]
struct Stock(Option<HashMap<ItemKey, Vec<(usize, usize)>>>);

impl Stock {
    fn places(
        &mut self,
        host: &mut dyn ServerHost,
        invs: &[impl ResourceHandler<ItemResource>],
        item: ItemKey,
    ) -> &[(usize, usize)] {
        let all = self.0.get_or_insert_with(|| {
            let mut all = HashMap::<_, Vec<_>>::new();
            for (i, inv) in invs.iter().enumerate() {
                for index in 0..inv.size(host) {
                    if let Some(r) = inv.resource(host, index) {
                        all.entry(r.item()).or_default().push((i, index));
                    }
                }
            }
            all
        });
        all.get(&item).map_or(&[], Vec::as_slice)
    }

    /// [`extract`] from the `i`th inventory.
    fn extract(
        &mut self,
        host: &mut dyn ServerHost,
        (invs, i): (&[impl ResourceHandler<ItemResource>], usize),
        item: ItemKey,
        pays: impl Fn(&ItemStack) -> bool,
        max: u32,
        simulate: bool,
    ) -> u32 {
        let places = self.places(host, invs, item).iter();
        let indices = places.filter(|p| p.0 == i).map(|p| p.1);
        let got = extract(host, &invs[i], indices, item, pays, max, simulate);
        if got > 0 && !simulate {
            self.0 = None;
        }
        got
    }
}

/// Puts up to `max` of `item` into `indices`: how many went in.
fn insert(
    host: &mut dyn ServerHost,
    inv: &impl ResourceHandler<ItemResource>,
    indices: impl Iterator<Item = usize>,
    item: &ItemResource,
    max: u32,
) -> u32 {
    let put = host.transaction(|h, tx| {
        let mut put = 0;
        for index in indices {
            put += inv
                .insert_at(h, tx, index, item, max - put)
                .map_err(|_| ())?;
        }
        Ok::<u32, ()>(put)
    });
    put.unwrap_or(0)
}

/// `ItemHelper.extract(inv, matching item, UPTO, max, simulate)` from those of `indices` that
/// still hold the item: how many it gave.
fn extract(
    host: &mut dyn ServerHost,
    inv: &impl ResourceHandler<ItemResource>,
    indices: impl Iterator<Item = usize>,
    item: ItemKey,
    pays: impl Fn(&ItemStack) -> bool,
    max: u32,
    simulate: bool,
) -> u32 {
    // A simulation is tried, then aborted: the answer comes out in the error.
    match host.transaction(|h, tx| {
        let mut got = 0;
        for index in indices {
            // A toolbox moves its next stack into the emptied slot.
            while got < max
                && let Some(r) = inv.resource(h, index)
                && r.item() == item
                && pays(r.as_stack())
            {
                let n = inv
                    .extract_at(h, tx, index, &r, max - got)
                    .map_err(|_| 0u32)?;
                if n == 0 {
                    break;
                }
                got += n;
            }
            if got >= max {
                break;
            }
        }
        if simulate { Err(got) } else { Ok(got) }
    }) {
        Ok(got) | Err(crate::platform::TransactionError::Aborted(got)) => got,
        Err(_) => 0,
    }
}

fn add(held: &mut Vec<(ItemResource, i64)>, item: ItemResource, n: i64) {
    match held.iter_mut().find(|(r, _)| *r == item) {
        Some((_, there)) => *there += n,
        None => held.push((item, n)),
    }
}

/// The block that keeps each slot of `items`, the inventory at `at`: a double chest and a vault are
/// several.
fn cells_of(lv: &mut ServerLevel<'_>, at: [i32; 3], items: &Items) -> Vec<[i32; 3]> {
    let dim = lv.dim;
    let vault = super::world::with_world(|w| w.dims[dim].vaults.inventory(at)).flatten();
    let slots = 0..items.size(&mut *lv.host);
    let cell = |i| match &vault {
        Some(parts) => parts.get(i / create_engine::vault::SLOTS).copied(),
        None => items.backing(&mut *lv.host, i).map(|b| b.pos),
    };
    slots.map(cell).map(|p| p.unwrap_or(at)).collect()
}

/// What cannons took is on disk again, as the stores are from before that: it goes. What isn't there
/// came into the store later, and is still where it came from. Returns what stores a mod answers
/// for gave nothing of, as they may not before their first tick.
pub(in crate::glue) fn collect(
    lv: &mut ServerLevel<'_>,
    taken: &[Taken<Compound>],
) -> Vec<Taken<Compound>> {
    let mut gone: HashMap<([i32; 3], ItemKey), u32> = HashMap::new();
    for Taken { at, item, count } in taken {
        let item = ItemStack::from_nbt(&*lv.host, item);
        let Some(item) = item.map(|s| ItemResource::of(&s)) else {
            continue;
        };
        let gone = gone.entry((*at, item.item())).or_default();
        let most = u32::try_from(count.unsigned_abs()).unwrap_or(u32::MAX);
        if *count > 0 {
            *gone = gone.saturating_add(collected(lv, *at, &item, most, false));
        } else {
            // A worn tool goes back only where one went.
            *gone -= collected(lv, *at, &item, most.min(*gone), true);
        }
    }
    let gave: HashSet<[i32; 3]> = (gone.into_iter())
        .filter(|(_, n)| *n > 0)
        .map(|((at, _), _)| at)
        .collect();
    let late = taken.iter().filter(|t| !gave.contains(&t.at));
    late.filter(|t| unready(lv, t.at)).cloned().collect()
}

/// Takes up to `most` of `item` from the store at `at`, its own block's first, or puts them back:
/// how many.
fn collected(
    lv: &mut ServerLevel<'_>,
    at: [i32; 3],
    item: &ItemResource,
    most: u32,
    back: bool,
) -> u32 {
    if let Some(n) = collected_unready(lv, at, item, most, back) {
        return n;
    }
    let mut left = most;
    for (_, face) in SIDES {
        let Some(store) = lv.level.capability(&mut *lv.host, &ITEMS, at, Some(face)) else {
            continue;
        };
        let cells = cells_of(lv, at, &store);
        for own in [true, false] {
            let slots = (0..cells.len()).filter(|i| (cells[*i] == at) == own);
            let host = &mut *lv.host;
            left -= if back {
                insert(host, &store, slots, item, left)
            } else {
                let same = |s: &ItemStack| ItemResource::of(s) == *item;
                extract(host, &store, slots, item.item(), same, left, false)
            };
            if left == 0 {
                return most;
            }
        }
    }
    most - left
}

/// Whether the store at `at` has no item slots of its own: a mod answers for it.
fn slotless(lv: &ServerLevel<'_>, at: [i32; 3]) -> bool {
    let entity = lv.host.block_entity(lv.level, at);
    entity.is_some_and(|e| {
        let slot = e.item_slot(&*lv.host, 0);
        matches!(
            slot,
            Err(crate::platform::BlockEntityItemError::Unavailable)
        )
    })
}

/// Whether the store at `at` may give nothing before its first tick. A vault does ([`collected`]).
fn unready(lv: &ServerLevel<'_>, at: [i32; 3]) -> bool {
    lv.create_block(at) != Some(Block::ItemVault) && slotless(lv, at)
}

/// [`collected`] from a vault before its first tick: it has no slots yet, but what it was saved
/// with. None for any other store.
fn collected_unready(
    lv: &mut ServerLevel<'_>,
    at: [i32; 3],
    item: &ItemResource,
    most: u32,
    back: bool,
) -> Option<u32> {
    if lv.create_block(at) != Some(Block::ItemVault) || !slotless(lv, at) {
        return None;
    }
    let host = &mut *lv.host;
    let entity = host.block_entity(lv.level, at)?;
    let mut data = entity.data(host)?;
    let Some(Tag::List(items)) = data.get_mut(&"Items".into()) else {
        return Some(0);
    };
    let mut left = most;
    if back {
        let slot = |t: &Tag| match t {
            Tag::Compound(c) => c.get(&"Slot".into()).cloned(),
            _ => None,
        };
        let taken: Vec<Tag> = items.iter().filter_map(slot).collect();
        let free = (0..create_engine::vault::SLOTS as i8)
            .map(Tag::Byte)
            .find(|s| !taken.contains(s))?;
        let stack = item.to_stack(most)?;
        let mut stack = stack.to_nbt(host)?;
        stack.insert("Slot".into(), free);
        items.push(Tag::Compound(stack));
        left = 0;
    } else {
        items.retain_mut(|t| {
            let Tag::Compound(saved) = t else { return true };
            let Some(stack) = ItemStack::from_nbt(host, saved) else {
                return true;
            };
            if left == 0 || ItemResource::of(&stack) != *item {
                return true;
            }
            let n = stack.count().min(left);
            left -= n;
            saved.insert("count".into(), Tag::Int((stack.count() - n) as i32));
            stack.count() > n
        });
    }
    if left < most {
        entity.replace_data(host, data).ok()?;
    }
    Some(most - left)
}

impl World<'_, '_> {
    /// What is left of the schematic in slot 0: Create's empty schematic, or the blank of another
    /// mod's.
    fn emptied(&self) -> String {
        self.item(0)
            .and_then(|s| {
                crate::api::schematics::empty_of(&packages::body::item_id(&*self.lv.host, &s))
            })
            .unwrap_or_else(|| EMPTY_SCHEMATIC.to_owned())
    }

    /// The schematic out of slot 0, its blank into slot 1 ([`cn::blanks`]) or dropped. Create's
    /// don't stack; of another mod's stack one goes.
    fn leave_blank(&mut self, finished: bool) {
        let empty = self.emptied();
        let host = &*self.lv.host;
        let rest = self
            .item(0)
            .filter(|s| !item_is(host, s, SCHEMATIC))
            .and_then(|s| s.shrink(1));
        let there = self.item(1);
        let there = there.map(|s| (packages::body::item_id(host, &s), s.count()));
        let there = there.as_ref().map(|(id, n)| (id.as_str(), *n));
        let one = packages::body::new_stack(host, &empty, 1);
        let most = (one.as_ref()).map_or(1, |s| crate::glue::logistics::items::max_stack(host, s));
        let blanks = cn::blanks(there, &empty, finished, most);
        let out = packages::body::new_stack(host, &empty, blanks.unwrap_or(1));
        // Refused, the schematic stays where it is.
        if blanks.is_some() {
            let _ = write_own(self.lv, self.pos, &[(0, rest), (1, out)]);
        } else if write_own(self.lv, self.pos, &[(0, rest)])
            && let Some(out) = out
        {
            let at = self.pos.map(|v| f64::from(v) + 0.5);
            self.lv.drop_stack(at, [0.0, 0.2, 0.0], out, 10);
        }
    }

    fn item(&self, slot: usize) -> Option<ItemStack> {
        let be = entity(self.lv, self.pos)?;
        be.item_slot(&*self.lv.host, slot as u32).ok().flatten()
    }

    /// What each inventory beside the cannon holds. What a portable storage interface gives is on
    /// the structure before it.
    fn held(&mut self) -> Held {
        let (invs, _, places) = inventories(&mut self.found, &mut *self.lv, self.pos);
        let mut all = Held::new();
        for (at, items) in places.iter().zip(invs) {
            if block_of(self.lv.block(*at)) == Some(Block::PortableStorageInterface) {
                continue;
            }
            for (i, cell) in cells_of(self.lv, *at, items).into_iter().enumerate() {
                let host = &mut *self.lv.host;
                if let Some(r) = items.resource(host, i) {
                    add(
                        all.entry(cell).or_default(),
                        r,
                        items.amount(host, i).into(),
                    );
                }
            }
        }
        all
    }

    /// The cannon is about to take something.
    fn takes(&mut self) {
        if self.before.is_none() {
            self.before = Some(self.held());
        }
    }

    /// The cannon's tick is over: what it took and what it placed is to reach the disk together, in
    /// whatever columns.
    fn settle(&mut self) {
        let took = self.before.take().map(|before| (before, self.held()));
        if took.is_none() && self.placed.is_empty() {
            return;
        }
        let dim = self.lv.dim;
        changes::touch(dim, self.placed.drain(..).chain([self.pos]));
        let Some((mut held, after)) = took else {
            return;
        };
        for (at, after) in after {
            let held = held.entry(at).or_default();
            after.into_iter().for_each(|(r, n)| add(held, r, -n));
        }
        let host = &*self.lv.host;
        for (at, mut items) in held {
            // A worn tool goes back once it was taken.
            items.sort_by_key(|(_, n)| -n);
            let taken = items.into_iter().filter(|(_, count)| *count != 0);
            let taken = taken.filter_map(|(r, count)| {
                let item = r.to_stack(1)?.to_nbt(host)?;
                Some(Taken { at, item, count })
            });
            changes::touch_taken(dim, taken);
        }
    }

    fn set_slot(&mut self, slot: usize, stack: Option<ItemStack>) -> bool {
        write_own(self.lv, self.pos, &[(slot, stack)])
    }

    /// `findInventories`, once per tick.
    fn found(&mut self) -> &Found {
        inventories(&mut self.found, &mut *self.lv, self.pos)
    }

    /// [`extract`] from the `i`th inventory.
    fn extract(
        &mut self,
        i: usize,
        item: ItemKey,
        pays: impl Fn(&ItemStack) -> bool,
        max: u32,
        simulate: bool,
    ) -> u32 {
        if !simulate {
            self.takes();
        }
        let (invs, ..) = inventories(&mut self.found, &mut *self.lv, self.pos);
        let host = &mut *self.lv.host;
        (self.stock).extract(host, (invs, i), item, pays, max, simulate)
    }

    fn grab_like(&mut self, item: &str, like: &Like, count: u32, simulate: bool) -> bool {
        let host: &dyn Host = &*self.lv.host;
        let Some(item) = packages::body::item_key(host, item) else {
            return false;
        };
        let pays = saved_data::pays(host, like);
        let n = self.found().0.len();
        let mut found = 0;
        let mut success = false;
        for i in 0..n {
            found += self.extract(i, item, &pays, count, true);
            if found >= count {
                success = true;
                break;
            }
        }
        if !simulate && success {
            // As Create, each inventory is asked for the whole count.
            let mut found = 0;
            for i in 0..n {
                found += self.extract(i, item, &pays, count, false);
                if found >= count {
                    break;
                }
            }
            success = found >= count;
        }
        success
    }
}

/// `BlockState.hasBlockEntity`: `TrackBlock` gives a track without curves or a portal none.
fn saves_data(host: &dyn Host, state: BlockState) -> bool {
    let plain_track = || {
        super::decor::create_block(host, state) == Some(Block::Track)
            && host
                .block_state_string(state)
                .is_some_and(|text| states::split(&text).1.contains(&("turn", "false")))
    };
    has_block_entity(host, state) && !plain_track()
}

impl CannonWorld for World<'_, '_> {
    fn blueprint(&mut self) -> Blueprint {
        match self.item(0) {
            None => Blueprint::Empty,
            Some(s) if is_schematic(&*self.lv.host, &s) => {
                let d = body::schematic_data(&s);
                Blueprint::Item((!d.is_empty()).then_some(d))
            }
            Some(_) => Blueprint::Item(None),
        }
    }
    fn output_empty(&mut self) -> bool {
        self.lv.slot_free(self.pos, 1)
    }
    fn finish_blueprint(&mut self) {
        self.leave_blank(true);
    }
    fn wake_water(&mut self, pos: [i32; 3]) {
        let water = (self.lv.level.fluid_state(&*self.lv.host, pos))
            .filter(|f| f.is_source() && f.fluid.name(&*self.lv.host) == "minecraft:water");
        if let Some(f) = water {
            // `Fluids.WATER.getTickDelay`.
            let _ = self.lv.level.schedule_fluid_tick(
                &mut *self.lv.host,
                pos,
                f.fluid,
                5,
                crate::platform::TickPriority::Normal,
            );
        }
    }
    fn expire_blueprint(&mut self) {
        self.leave_blank(false);
    }
    fn own_gunpowder(&mut self) -> bool {
        // Create's slot 4 takes only gunpowder (`isItemValid`); the hopper menu takes anything,
        // so only gunpowder is burnt.
        let Some(s) = self
            .item(4)
            .filter(|s| item_is(&*self.lv.host, s, GUNPOWDER))
        else {
            return false;
        };
        self.takes();
        self.set_slot(4, s.shrink(1))
    }
    fn external_gunpowder(&mut self) -> bool {
        let n = self.found().0.len();
        let Some(item) = packages::body::item_key(&*self.lv.host, GUNPOWDER) else {
            return false;
        };
        (0..n).any(|i| self.extract(i, item, |_| true, 1, false) > 0)
    }
    fn creative_crate(&mut self) -> bool {
        self.found().1
    }
    fn turn(&mut self, owner: &str) -> bool {
        let now = now(self.lv);
        let cannon = Some((self.lv.dim, self.pos));
        if self.turn.is_none() && TURNS.with_borrow_mut(|t| t.take(owner, cannon, now)) {
            self.turn = Some(owner.to_owned());
        }
        self.turn.is_some()
    }
    fn load(&mut self, data: &SchematicData) -> Loaded {
        let repeat = self.item(0).and_then(|s| repeat_of(&*self.lv.host, &s));
        let mut loaded = load(self.lv, data, repeat, Access::Ordinary);
        cut_chains(&mut loaded.printer, &loaded.entries);
        loaded
    }
    fn price(&mut self, printer: &mut Printer, rel: [i32; 3], entry: &Entry) {
        price(&*self.lv.host, printer, rel, entry);
    }
    fn loaded(&mut self, pos: [i32; 3]) -> bool {
        loaded_at(self.lv, pos)
    }
    fn spot(&mut self, pos: [i32; 3]) -> Spot {
        let Some(state) = self.lv.block_state(pos) else {
            return Spot {
                state: 0,
                unbreakable: false,
                conductor: false,
                has_block_entity: false,
            };
        };
        let facts = self.lv.host.block_states();
        Spot {
            state: intern(state),
            unbreakable: facts.destroy_speed(state).is_some_and(|h| h < 0.0),
            conductor: self.lv.level.is_redstone_conductor(&*self.lv.host, pos) == Some(true),
            // The game has one on some of Create's blocks that have none there, as on a lamp.
            has_block_entity: saves_data(&*self.lv.host, state)
                || super::decor::create_block(&*self.lv.host, state).is_none()
                    && self.lv.host.block_entity(self.lv.level, pos).is_some(),
        }
    }
    fn same_block(&mut self, a: u32, b: u32) -> bool {
        interned(a).map(BlockState::block) == interned(b).map(BlockState::block)
    }
    fn takes_curve(&mut self, state: u32, axis: [f64; 3]) -> bool {
        interned(state)
            .is_some_and(|s| crate::glue::trains::tracks::takes_curve(&*self.lv.host, s, axis))
    }
    fn has_curve(&mut self, c: &create_engine::track_curves::Saved) -> bool {
        let curve = c.curve();
        super::world::with_world(|w| {
            let held = w.dims[self.lv.dim].track_curves.at.get(&c.from);
            held.is_some_and(|l| {
                (l.iter()).any(|h| h.to == c.to && h.curve == curve && h.girder == c.girder)
            })
        })
        .unwrap_or(false)
    }
    fn grab(&mut self, item: &str, count: u32, simulate: bool) -> bool {
        self.grab_like(item, &Like::Item, count, simulate)
    }
    fn grab_held(&mut self, held: &cn::Held, simulate: bool) -> bool {
        self.grab_like(&held.item, &held.like, held.count, simulate)
    }
    /// `ForBelt.place`: a shaft where the belt's laying end is, then the belt to its other end
    /// (`createBelts`), and each segment cased as the schematic's was (`setCasingType`).
    fn place_belt(&mut self, pos: [i32; 3], state: u32, to: [i32; 3], casings: &[u8]) {
        let Some(s) = interned(state) else { return };
        let host = &*self.lv.host;
        let facts = host.block_states();
        let props: BTreeMap<String, String> = ["facing", "slope", "part"]
            .iter()
            .filter_map(|k| Some(((*k).to_owned(), s.property(&facts, k).ok()??.to_owned())))
            .collect();
        let Some(piece) = belt_piece(host, &props) else {
            return;
        };
        let Some(shaft) = interned(piece.shaft) else {
            return;
        };
        let before = self.lv.block_state(pos);
        let placed = self
            .lv
            .replace_state(pos, shaft, super::server::update_all());
        if !super::items::create_belts(self.lv, pos, to) {
            if placed && let Some(before) = before {
                self.lv
                    .replace_state(pos, before, super::server::update_all());
            }
            return;
        }
        let n = casings.len().max(1) as i32 - 1;
        let along = |k: usize| i64::from(to[k]) - i64::from(pos[k]);
        let at = |i: usize| {
            [0, 1, 2].map(|k| {
                let along = along(k) / i64::from(n.max(1)) * i as i64;
                i32::try_from(i64::from(pos[k]) + along).unwrap_or(pos[k])
            })
        };
        self.placed.extend((0..casings.len().max(1)).map(at));
        self.placed.push(to);
        for (i, c) in casings.iter().enumerate() {
            let kind = match c {
                1 => create_engine::belt::ANDESITE_CASING,
                2 => create_engine::belt::BRASS_CASING,
                _ => continue,
            };
            // `to` is the belt's other end, `n` steps along it, and the schematic's casings
            // number its segments from `pos`.
            super::logistics::set_casing(self.lv, at(i), Some(kind));
        }
    }

    fn book_input(&mut self) -> bool {
        self.item(2).is_some()
    }

    /// `getSlotLimit` (64), or the stack's own limit where it is less (a written book's 16, a
    /// clipboard's 1), which the game won't let the slot pass.
    fn book_output_full(&mut self) -> bool {
        let host = &*self.lv.host;
        match self.item(3) {
            Some(s) => s.count() >= crate::glue::logistics::items::slot_limit(host, &s),
            None => !self.lv.slot_free(self.pos, 3),
        }
    }

    /// `updateChecklist`'s gathering: every stack an inventory beside the cannon would give.
    fn inventory_items(&mut self) -> Vec<(String, u32)> {
        let (invs, ..) = inventories(&mut self.found, &mut *self.lv, self.pos);
        let host = &mut *self.lv.host;
        let mut out = Vec::new();
        for inv in invs {
            for index in 0..inv.size(host) {
                if let Some(r) = inv.resource(host, index) {
                    let n = inv.amount(host, index);
                    if n > 0 {
                        out.push((r.item().name(&*host), n));
                    }
                }
            }
        }
        out
    }

    /// `tickPaperPrinter`'s finished page: one book (or clipboard) from slot 2 becomes the
    /// checklist (`createWrittenBook`, `createWrittenClipboard`) in slot 3, one more of it there.
    fn write_checklist(&mut self, checklist: &cn::Checklist) {
        let Some(input) = self.item(2) else { return };
        let host: &dyn Host = &*self.lv.host;
        let clipboard = item_is(host, &input, "create:clipboard");
        let Some(mut out) = (if clipboard {
            checklist_clipboard(host, checklist)
        } else {
            checklist_book(host, checklist)
        }) else {
            return;
        };
        let n = self.item(3).map_or(0, |s| s.count()).saturating_add(1);
        if out.set_count(n).is_err() {
            return;
        }
        // Refused, the book stays where it is.
        let _ = write_own(self.lv, self.pos, &[(2, input.shrink(1)), (3, Some(out))]);
    }

    /// `ForEntity.place` (`StructureTemplate.placeEntities`' entity): its data without its
    /// UUID, at its place, turned and mirrored with the template (its yaw; a hanging entity's
    /// facing and block), spawned; a super glue entity becomes a glue area.
    fn place_entity(&mut self, e: &cn::PlacedEntity) {
        if let Some(glue) = e.glue() {
            let dim = self.lv.dim;
            // An area the dimension already holds is not added again.
            let added = super::world::with_world(|w| {
                let areas = &mut w.dims[dim].glue;
                let new = !areas.contains(&glue);
                if new {
                    areas.push(glue);
                }
                new
            })
            .unwrap_or(false);
            if added {
                let (x, z) = glue.column();
                self.placed.push([x << 4, glue.min[1], z << 4]);
                persist::mark_unsaved(dim, [x, z]);
            }
            return;
        }
        let Tag::Compound(mut nbt) = body::to_game(&e.nbt.unpack()) else {
            return;
        };
        // Flights loaded from disk also cross this boundary, always as an ordinary cannon.
        let Some(kind) = self.access.entities(&*self.lv.host, &mut nbt) else {
            return;
        };
        if kind.as_str() == create_engine::blueprint::ENTITY {
            let turn = |d: &str| sch::transform_dir(d, e.mirror, e.rotation);
            blueprint::print(&mut *self.lv.host, self.lv.level, &nbt, e.pos, turn);
            return;
        }
        nbt.remove(&"id".into());
        nbt.remove(&"UUID".into());
        nbt.insert(
            "Pos".into(),
            Tag::List(e.pos.iter().map(|v| Tag::Double(v.to_bits())).collect()),
        );
        if let Some(Tag::List(r)) = nbt.get(&"Rotation".into()).cloned()
            && let Some(Tag::Float(yaw)) = r.first()
        {
            let yaw = sch::transform_yaw(finite_f32(f32::from_bits(*yaw)), e.mirror, e.rotation);
            let mut r = r;
            r[0] = Tag::Float(yaw.to_bits());
            nbt.insert("Rotation".into(), Tag::List(r));
        }
        // An item frame's `Facing` (3D data value) and a painting's `facing` (2D).
        const D3: [&str; 6] = ["down", "up", "north", "south", "west", "east"];
        const D2: [&str; 4] = ["south", "west", "north", "east"];
        for (key, names) in [("Facing", &D3[..]), ("facing", &D2[..])] {
            let Some(Tag::Byte(f)) = nbt.get(&key.into()).cloned() else {
                continue;
            };
            let Some(name) = usize::try_from(f).ok().and_then(|f| names.get(f)) else {
                continue;
            };
            let turned = sch::transform_dir(name, e.mirror, e.rotation);
            if let Some(i) = names.iter().position(|n| *n == turned) {
                nbt.insert(key.into(), Tag::Byte(i as i8));
            }
        }
        if nbt.contains_key(&"block_pos".into()) {
            nbt.insert("block_pos".into(), Tag::IntArray(e.block_pos.to_vec()));
        }
        for (i, key) in ["TileX", "TileY", "TileZ"].iter().enumerate() {
            if nbt.contains_key(&(*key).into()) {
                nbt.insert((*key).into(), Tag::Int(e.block_pos[i]));
            }
        }
        let _ = self
            .lv
            .level
            .summon(&mut *self.lv.host, kind.as_str(), e.pos, nbt);
    }

    /// `grabItemsFromAttachedInventories` for `ItemUseType.DAMAGE`: the first damageable stack of
    /// `item` takes a point of damage and is put back unless that breaks it (`damage > maxDamage`).
    fn grab_damage(&mut self, item: &str, simulate: bool) -> bool {
        if !simulate {
            self.takes();
        }
        let (invs, ..) = inventories(&mut self.found, &mut *self.lv, self.pos);
        let host = &mut *self.lv.host;
        let Some(item) = packages::body::item_key(&*host, item) else {
            return false;
        };
        for &(i, index) in self.stock.places(host, invs, item) {
            let inv = &invs[i];
            let Some(r) = inv.resource(host, index) else {
                continue;
            };
            if r.item() != item || !r.damageable(&*host) || inv.amount(host, index) == 0 {
                continue;
            }
            if simulate {
                return true;
            }
            let max_damage = host.max_damage(r.item()).unwrap_or(0);
            let worn = host.transaction(|h, tx| {
                if inv.extract_at(h, tx, index, &r, 1).map_err(|_| ())? != 1 {
                    return Err(());
                }
                let mut stack = r.to_stack(1).ok_or(())?;
                stack.set_damage(stack.damage() + 1);
                if stack.damage() <= max_damage {
                    let resource = ItemResource::of(&stack);
                    let put = if inv.amount(h, index) == 0 {
                        inv.insert_at(h, tx, index, &resource, 1)
                    } else {
                        inv.insert(h, tx, &resource, 1)
                    };
                    put.map_err(|_| ())?;
                }
                Ok::<(), ()>(())
            });
            self.stock = Stock::default();
            return worn.is_ok();
        }
        false
    }

    fn place(&mut self, pos: [i32; 3], state: u32) {
        self.place_data(pos, state, None, None);
    }
    fn place_data(
        &mut self,
        pos: [i32; 3],
        state: u32,
        stack: Option<(&str, u32)>,
        data: Option<&Packed>,
    ) {
        if interned(state).is_some() {
            self.placed.push(pos);
        }
        place_printed(self.lv, pos, state, stack, data);
    }
    fn fired(&mut self, _now: u64) {
        let at = self.pos.map(|v| f64::from(v) + 0.5);
        let entry = &create_engine::sound::SCHEMATICANNON_LAUNCH_BLOCK;
        let lv = &mut *self.lv;
        crate::glue::processing::play_entry(
            &mut *lv.host,
            lv.level,
            at,
            SoundSource::Blocks,
            entry,
            1.0,
            1.0,
        );
    }
    fn dinged(&mut self) {
        let at = self.pos.map(|v| f64::from(v) + 0.5);
        let entry = &create_engine::sound::SCHEMATICANNON_FINISH;
        let lv = &mut *self.lv;
        crate::glue::processing::play_entry(
            &mut *lv.host,
            lv.level,
            at,
            SoundSource::Blocks,
            entry,
            1.0,
            1.0,
        );
    }
}

/// `BlockHelper.placeSchematicBlock`: the engine's `state` goes to `pos` with the schematic's
/// `data`, placed by `stack`. Whether it stands there.
fn place_printed(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    state: u32,
    stack: Option<(&str, u32)>,
    data: Option<&Packed>,
) -> bool {
    let Some(s) = interned(state) else {
        return false;
    };
    let changed = lv.replace_state(pos, s, place_flags());
    // `setBlock` also returns false for equal states. Never run the placement callback on
    // a different block (a refused write or a synchronous replacement).
    let Some(current) = lv.block_state(pos) else {
        return false;
    };
    if current.block() != s.block() || (!changed && current != s) {
        return false;
    }
    if let Some(data) = data {
        merge_block_data(lv, pos, s, &data.unpack());
    }
    let stack = stack.and_then(|(item, n)| packages::body::new_stack(&*lv.host, item, n));
    if let Err(error) = lv.level.set_placed_by(&mut *lv.host, pos, stack.as_ref()) {
        crate::create_log!("[create] printed placement callback was refused at {pos:?}: {error:?}");
    }
    true
}

/// `ZapperItem.setBlockEntityData`: the block entity of `state` placed at `pos` loads `data`, if it is
/// tagged `create:safe_nbt`.
pub(super) fn set_safe_data(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    state: BlockState,
    data: &Compound,
) {
    if crate::glue::block_in_tag(lv.host.tags(), state.block(), "create:safe_nbt") != Some(true) {
        return;
    }
    let own = data.contains_key(&super::entity_data::MARKER.into());
    let javas = lv.create_block(pos).filter(|_| !own);
    let read = javas.and_then(|block| from_java(&*lv.host, block, data));
    let data = body::to_engine(&Tag::Compound(read.unwrap_or_else(|| data.clone())));
    merge_block_data(lv, pos, state, &data);
}

/// `placeSchematicBlock`'s data: the block entity placed at `pos` (`state`) loads the
/// schematic's data (`loadWithComponents`, its `x`, `y`, `z` set to where it is), after
/// `BlockHelper.prepareBlockEntityData` and `NBTProcessors.process`.
fn merge_block_data(lv: &mut ServerLevel<'_>, pos: [i32; 3], state: BlockState, data: &sch::Nbt) {
    let Tag::Compound(data) = body::to_game(data) else {
        return;
    };
    let Some(be) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let host: &dyn Host = &*lv.host;
    let Some(key) = be.kind(host) else {
        return;
    };
    let Some(kind) = key.id(host) else {
        return;
    };
    let Some(mut data) = saved_data::prepare_block(host, state.block(), kind, data) else {
        return;
    };
    for k in ["id", "x", "y", "z"] {
        data.remove(&k.into());
    }
    if let Some(block) = lv.create_block(pos) {
        // Another mod's block acting as Create's keeps its own keys only when that mod tags it
        // `create:safe_nbt`; one untagged prints only what Create's `writeSafe` does.
        let tagged = crate::glue::block_in_tag(host.tags(), state.block(), "create:safe_nbt");
        let of = (tagged == Some(true), state.block() != states::key(block));
        let fluid = |id: &str| host.fluid_key(id).is_some();
        // `ScrollValueBehaviour.isSafeNBT`: the settings of a pump that turns by itself.
        let settings: Vec<_> = if super::own_speed::is_registered(host, state) {
            super::interaction::addon_settings::data_keys(&state.block().name(host))
                .into_iter()
                .filter_map(|key| Some((key.into(), data.get(&key.into())?.clone())))
                .collect()
        } else {
            Vec::new()
        };
        saved_data::keep_printed(block, of, &mut data, fluid);
        // Its Java keys were read with the file, and are not again.
        data.insert(super::entity_data::MARKER.into(), Tag::Byte(1));
        data.extend(settings);
        super::entity_data::merged(lv, pos, block, &data);
        persist::mark_pos_unsaved(lv.dim, pos);
    } else if super::addon_parts::has_type(&key) {
        // `KineticBlockEntity.warnOfMovement`, whatever the file holds.
        data.retain(|k, _| !super::kinetics::network_key(&k.to_string_lossy()));
    }
    let picks = saved_data::has_pick(&data);
    if let Err(e) = be.merge_data(&mut *lv.host, data) {
        crate::create_log!("[create] a printed block's data was refused at {pos:?}: {e:?}");
        return;
    }
    super::own_speed::refresh(&*lv.host, lv.level, pos);
    if picks {
        super::trains::tracks::printed(lv.dim, pos);
        super::trains::points::data_replaced(&*lv.host, lv.level, pos);
    }
}

/// Whether `state`'s collision shape at `pos` is a whole block (`isCollisionShapeFullBlock`).
fn full_cube(lv: &ServerLevel<'_>, state: BlockState, pos: [i32; 3]) -> bool {
    crate::glue::block_shape(lv.level, &*lv.host, state, pos, BlockShapeKind::Collision)
        .is_some_and(|boxes| boxes.len() == 1 && boxes[0] == [0.0, 0.0, 0.0, 1.0, 1.0, 1.0])
}

/// Whether `state` is air (`isAir`: air, cave air, void air).
fn is_air(host: &dyn Host, state: BlockState) -> bool {
    crate::glue::is_air(state.block().name(host).as_str())
}

/// A block state by name and properties, as `NbtUtils.readBlockState` reads one: its default
/// state with each property it has set where the value exists; air for an unknown block.
fn resolve_state(
    host: &dyn Host,
    name: &str,
    props: &BTreeMap<String, String>,
) -> Option<BlockState> {
    let default = host
        .block_state_id(name)
        .or_else(|| host.block_state_id(sch::AIR))?;
    let facts = host.block_states();
    let mut s = default;
    for (k, v) in props {
        if let Ok(next) = s.with(&facts, k, v) {
            s = next;
        }
    }
    Some(s)
}

/// An addon's block whose price its callback gives (`ISpecialBlockItemRequirement`): the state
/// it prints, by name and properties.
struct Asked {
    callback: crate::api::schematics::ItemRequirementFn,
    state: BlockState,
    name: String,
    props: BTreeMap<String, String>,
}

impl Asked {
    /// The callback registered for `state`'s block, if an addon registered one.
    fn of(host: &dyn Host, state: BlockState) -> Option<Self> {
        let name = state.block().name(host);
        let callback = crate::api::schematics::lookup(&name)?;
        let props = super::contraptions::state_name_props(host, state)
            .map(|(_, p)| p.into_iter().collect())
            .unwrap_or_default();
        Some(Self {
            callback,
            state,
            name,
            props,
        })
    }

    /// `getRequiredItems` of the block with the cell's block entity `data`: none where the
    /// callback leaves it to Create's own price, or panicked.
    fn price(&self, host: &dyn Host, data: Option<&Compound>) -> Option<Requirement> {
        use crate::api::schematics::RequirementQuery;
        let props: Vec<(&str, &str)> = self
            .props
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let query = RequirementQuery {
            host,
            block: &self.name,
            state: Some(self.state),
            properties: &props,
            data,
        };
        Role::ItemRequirement
            .call(&*self.name, "requirement", || (self.callback)(&query))?
            .map(addon_cost)
    }
}

/// What an addon's answer costs: no items asks for nothing, no tool's id wears nothing down.
fn addon_cost(answer: crate::api::schematics::ItemRequirement) -> Requirement {
    use crate::api::schematics::ItemRequirement;
    match answer {
        ItemRequirement::Invalid => Requirement::Invalid,
        ItemRequirement::Items(items) => {
            let items: Vec<(String, u32)> = items
                .into_iter()
                .filter(|(id, count)| !id.is_empty() && *count > 0)
                .collect();
            if items.is_empty() {
                Requirement::Empty
            } else {
                Requirement::Items(items)
            }
        }
        ItemRequirement::Damage(item) if !item.is_empty() => Requirement::Damage(item),
        _ => Requirement::Empty,
    }
}

/// The items an addon's price names.
fn asked_items(cost: &Requirement) -> impl Iterator<Item = &str> {
    let (items, tool) = match cost {
        Requirement::Items(items) => (items.as_slice(), None),
        Requirement::Damage(tool) => (&[][..], Some(tool.as_str())),
        _ => (&[][..], None),
    };
    items.iter().map(|(id, _)| id.as_str()).chain(tool)
}

/// Logs that the price an addon gives `block` names an item there isn't, which a cannon waits for
/// in vain: once for both, and for so many, as the id may come from a schematic's data.
fn name_unknown_item(host: &dyn Host, block: &str, id: &str) {
    const MOST: usize = 64;
    const LONGEST: usize = 128;
    if packages::body::item_key(host, id).is_some() {
        return;
    }
    UNKNOWN.with_borrow_mut(|seen| {
        let short = |s: &str| s.chars().take(LONGEST).collect::<String>();
        let (block, id) = (short(block), short(id));
        if seen.len() < MOST && seen.insert((block.clone(), id.clone())) {
            log::warn!(
                "create: the schematic price of `{block}` names an item that doesn't exist: {id:?}"
            );
        }
    });
}

/// What the block `state`, named `name`, costs (`ItemRequirement.of`): what Create's own block
/// asks for, read from the state the game resolved, as a file may leave properties out or name
/// values there aren't; else `need`.
fn requirement(host: &dyn Host, name: &str, state: Option<BlockState>, need: &Need) -> Requirement {
    let Need::Item { count, item } = need else {
        return Requirement::Empty;
    };
    let (_, props) = state
        .filter(|_| name.starts_with("create:"))
        .and_then(|s| super::contraptions::state_name_props(host, s))
        .unwrap_or_default();
    let prop = |k: &str| props.iter().find(|(p, _)| p == k).map(|(_, v)| v.as_str());
    if let Some(items) = create_engine::block_item::schematic_requirement(name, prop) {
        return match items {
            [] => Requirement::Empty,
            _ => Requirement::Items(items.iter().map(|i| ((*i).to_owned(), 1)).collect()),
        };
    }
    match item.map_or_else(|| body::item_for_block(host, name), |i| Some(i.to_owned())) {
        Some(item) => Requirement::Items(vec![(item, *count)]),
        None => Requirement::Invalid,
    }
}

/// A palette entry turned and resolved once per load: what it prints, places and costs.
fn entry(lv: &ServerLevel<'_>, p: &PaletteState, rotation: Rotation, mirror: Mirror) -> Entry {
    let host: &dyn Host = &*lv.host;
    let p = if host.block_state_id(p.name()).is_some() {
        p.transformed(mirror, rotation)
    } else {
        PaletteState::air()
    };
    let need = p.need();
    let (mut name, mut props) = p.into_parts();
    sch::printed_state(&mut name, &mut props);
    let state = resolve_state(host, &name, &props);
    let is_belt = name == "create:belt";
    let requirement = requirement(host, &name, state, &need);
    let valid = requirement != Requirement::Invalid;
    let ignore = sch::ignored(&name, &props, valid.then_some(&need));
    let defer = sch::deferred(&name, &props, || {
        state.is_some_and(|s| crate::glue::contraptions::in_tag(host, s, "create:brittle"))
    });
    let other = sch::other_half(&props);
    // As the game resolved it, which a file may leave to the block's defaults.
    let belt = state.filter(|_| is_belt).and_then(|s| {
        let (_, props) = super::contraptions::state_name_props(host, s)?;
        belt_piece(host, &props.into_iter().collect())
    });
    let plain_air = name == sch::AIR;
    let (mut placed_name, mut placed_props) = (name, props);
    sch::placed_state(&mut placed_name, &mut placed_props);
    let placed = resolve_state(host, &placed_name, &placed_props);
    Entry {
        state: state.map_or(0, intern),
        placed: placed.map_or(0, intern),
        air: state.is_none_or(|s| is_air(host, s)),
        plain_air,
        conductor: state.is_some_and(|s| {
            host.block_states()
                .is_redstone_conductor(s)
                .unwrap_or_else(|| full_cube(lv, s, [0; 3]))
        }),
        requirement,
        ignore,
        defer,
        other,
        belt,
        safe_nbt: state.is_some_and(|s| safe_nbt(host, s)),
        own_stack: state.is_some_and(|s| own_stack(host, s)),
    }
}

/// A belt state's shape for the printer, and the shaft it leaves where it doesn't lay the belt
/// (`stripBeltIfNotLast`: sideways, upright; else across its facing).
fn belt_piece(host: &dyn Host, props: &BTreeMap<String, String>) -> Option<cn::BeltPiece> {
    let p = |k: &str| props.get(k).map(String::as_str);
    let facing = match p("facing")? {
        "north" => [0, 0, -1],
        "south" => [0, 0, 1],
        "west" => [-1, 0, 0],
        _ => [1, 0, 0],
    };
    let slope = match p("slope")? {
        "upward" => cn::BeltSlope::Upward,
        "downward" => cn::BeltSlope::Downward,
        "vertical" => cn::BeltSlope::Vertical,
        "sideways" => cn::BeltSlope::Sideways,
        _ => cn::BeltSlope::Horizontal,
    };
    let part = match p("part")? {
        "start" => cn::BeltPart::Start,
        "end" => cn::BeltPart::End,
        "pulley" => cn::BeltPart::Pulley,
        _ => cn::BeltPart::Middle,
    };
    let axis = shaft_axis(slope, facing);
    let shaft = host
        .block_state_id(&format!("create:shaft[axis={axis}]"))
        .map_or(0, intern);
    Some(cn::BeltPiece {
        facing,
        slope,
        part,
        shaft,
    })
}

/// `slope == SIDEWAYS ? Y : facing.getClockWise().getAxis()`.
fn shaft_axis(slope: cn::BeltSlope, facing: [i32; 3]) -> &'static str {
    if slope == cn::BeltSlope::Sideways {
        "y"
    } else if facing[0] != 0 {
        "z"
    } else {
        "x"
    }
}

/// `prepareBlockEntityData`'s blocks: `AllBlockTags.SAFE_NBT`, or one with a `writeSafe`.
fn safe_nbt(host: &dyn Host, state: BlockState) -> bool {
    crate::glue::block_in_tag(host.tags(), state.block(), "create:safe_nbt") == Some(true)
        || own_block(state).is_some_and(saved_data::has_settings)
        || !saved_data::addon_keys(&state.block().name(host)).is_empty()
}

/// Create's block `state` is of, or that another mod's block acts as.
fn own_block(state: BlockState) -> Option<Block> {
    let block = states::id(state).and_then(block_of)?;
    (state.block() == states::key(block) || states::aliased(state) == Some(block)).then_some(block)
}

/// A banner or clipboard, which costs one with its block's components
/// (`ItemRequirement.defaultOf`, `ClipboardBlock.getRequiredItems`).
fn own_stack(host: &dyn Host, state: BlockState) -> bool {
    is_clipboard(state) || crate::glue::contraptions::in_tag(host, state, "minecraft:banners")
}

fn is_clipboard(state: BlockState) -> bool {
    states::id(state).and_then(block_of) == Some(Block::Clipboard)
}

/// The states whose block entity data a print reads, beside what an addon's price reads
/// ([`CellData`]): those it prints with their data, and a belt's for its casing.
fn keeps_data(host: &dyn Host, p: &PaletteState) -> bool {
    p.name() == "create:belt"
        || host
            .block_state_id(p.name())
            .is_some_and(|state| safe_nbt(host, state))
}

/// The states whose block entity data a ghost shows ([`saved_data::shown`]), on a client.
fn shows_data(host: &dyn Host, p: &PaletteState) -> bool {
    host.block_state_id(p.name())
        .is_some_and(|state| crate::glue::client_state(host, state).is_some())
}

/// Gathers into `cells` what a file read hands on ([`body::decode_structure_with`]): the block
/// entity data of the addons' blocks whose callbacks read it to price them, as the file has it and
/// only for the load, as a small file may hold 32 MiB.
fn priced_data(
    cells: &mut CellData,
    (mirror, rotation): (Mirror, Rotation),
) -> impl FnMut([i32; 3], &PaletteState, &[u8]) {
    move |pos, state, payload| {
        if crate::api::schematics::is_registered(state.name()) {
            let rel = sch::transform(pos, mirror, rotation, [0; 3]);
            cells.insert(rel, payload.into());
        }
    }
}

/// Whether `stack` is a schematic: Create's, or an item another mod registered as one.
fn is_schematic(host: &dyn Host, stack: &ItemStack) -> bool {
    let id = packages::body::item_id(host, stack);
    id == SCHEMATIC || crate::api::schematics::is_schematic_item(&id)
}

/// How the schematic `stack` repeats, for another mod's schematic item; refused when that mod's
/// callback panicked. None for Create's own.
fn repeat_of(host: &dyn Host, stack: &ItemStack) -> Option<Result<Repeat, Refused>> {
    let id = packages::body::item_id(host, stack);
    if !crate::api::schematics::is_schematic_item(&id) {
        return None;
    }
    let answer = crate::api::schematics::repeat_of(host, &id, stack);
    Some(answer.ok_or(Refused::NoAnswer).map(
        |crate::api::schematics::Repeat {
             before, after, gap, ..
         }| Repeat { before, after, gap },
    ))
}

/// `SchematicPrinter.loadSchematic` from the server's uploaded copy, printed as `repeat` has it.
fn load(
    lv: &ServerLevel<'_>,
    data: &SchematicData,
    repeat: Option<Result<Repeat, Refused>>,
    access: Access,
) -> Loaded {
    let mut cells = CellData::new();
    let mut structure = match (&data.owner, &data.file) {
        (Some(o), Some(f)) => body::Uploaded::existing(o, f)
            .ok()
            .and_then(|target| {
                let keep = |p: &PaletteState| keeps_data(&*lv.host, p);
                let priced = priced_data(&mut cells, (data.mirror, data.rotation));
                body::read_uploaded(&lv.host.instance_dir(), target, keep, priced)
            })
            .unwrap_or_default(),
        _ => Structure::default(),
    };
    let turn = (data.mirror, data.rotation);
    let anchor = data.anchor.unwrap_or_default();
    let air = entry(lv, &PaletteState::air(), Rotation::None, Mirror::None);
    // One schematic's blocks, and its entities, before any copies.
    let own = [[0; 3], structure.size.map(|v| (v - 1).max(0))];
    let each = structure.entities.len();
    // A file that is gone has nothing to repeat: it is expired.
    let repeat = repeat.filter(|_| !structure.blocks.is_empty());
    let laid = match repeat {
        Some(repeat) => repeat.and_then(|repeat| {
            let limits = &Limits::UPLOAD;
            lay(&mut structure, &mut cells, &repeat, anchor, turn, limits)
        }),
        None => Ok(Laid::once(&structure, anchor)),
    };
    let laid = match laid {
        Ok(laid) => laid,
        Err(refused) => {
            let file = data.file.as_deref().unwrap_or_default();
            // The cannon's screen sends the player to the game's log.
            log::warn!("create: the schematic {file} isn't printed. {refused}.");
            return Loaded {
                printer: Printer::load(&Structure::default(), anchor, data.rotation, data.mirror),
                entries: Vec::new(),
                entities: Vec::new(),
                errored: Some(refused),
                air,
            };
        }
    };
    let anchor = laid.anchor;
    let entries: Vec<Entry> = structure
        .palette
        .iter()
        .map(|p| entry(lv, p, data.rotation, data.mirror))
        .collect();
    let mut entities = Vec::new();
    // The blocks each copy covers: the template's corners turned and mirrored, at its anchor.
    let corners = own.map(|c| sch::transform(c, data.mirror, data.rotation, [0; 3]));
    let covers = |copy: usize| -> ([i32; 3], [i32; 3]) {
        let at = saturating_add(anchor, laid.at.get(copy).copied().unwrap_or_default());
        (
            std::array::from_fn(|i| corners[0][i].min(corners[1][i]).saturating_add(at[i])),
            std::array::from_fn(|i| corners[0][i].max(corners[1][i]).saturating_add(at[i])),
        )
    };
    let mut nth = 0..;
    // The printer and placed records have the same entity indexes, even after filtering.
    structure.entities.retain(|e| {
        let covers = covers(nth.next().unwrap_or(0) / each.max(1));
        // Glue is no spawned entity: the print places it whatever the player's access, and
        // `SuperGlueEntity.getRequiredItems` wears down the `create:super_glue` item.
        let glue = e.nbt.get("id").and_then(sch::Nbt::text) == Some(sch::SUPER_GLUE);
        let (nbt, requirement) = if glue {
            (
                e.nbt.clone(),
                Requirement::Damage(sch::SUPER_GLUE.to_owned()),
            )
        } else {
            let Tag::Compound(mut nbt) = body::to_game(&e.nbt) else {
                return false;
            };
            if access.entities(&*lv.host, &mut nbt).is_none() {
                return false;
            }
            let mut nbt = body::to_engine(&Tag::Compound(nbt));
            let requirement =
                cn::entity_requirement(&mut nbt, |s| saved_data::read_stack(&*lv.host, s));
            (nbt, requirement)
        };
        if !e.pos.iter().all(|p| p.is_finite()) {
            return false;
        }
        let pos = sch::transform_vec(e.pos, data.mirror, data.rotation, [0; 3]);
        let block = sch::transform(e.block_pos, data.mirror, data.rotation, [0; 3]);
        let Some(block_pos) = checked_add(block, anchor) else {
            return false;
        };
        let placed = cn::PlacedEntity {
            nbt: Packed::new(&nbt),
            pos: [0, 1, 2].map(|i| pos[i] + f64::from(anchor[i])),
            block_pos,
            rotation: data.rotation,
            mirror: data.mirror,
        };
        // A glue box is cropped to the print (a file may hold a box of any size and place), and
        // one with nothing left costs and places nothing.
        let placed = if glue {
            let Some(cropped) = placed.glue_cropped(covers.0, covers.1) else {
                return false;
            };
            cropped
        } else {
            placed
        };
        entities.push((requirement, placed));
        true
    });
    let printer = printer_with(lv, &mut structure, &entries, &laid, turn, &cells);
    Loaded {
        printer,
        entries,
        entities,
        errored: None,
        air,
    }
}

/// Takes the chains off the conveyors a cannon prints. Create charges none for them, and each
/// conveyor lets go of its own as it lands, as its other end has none yet
/// (`removeInvalidConnections`); one whose other end isn't loaded, or lands in the same tick, would
/// keep a chain nobody paid for, and drop it when broken.
fn cut_chains(printer: &mut Printer, entries: &[Entry]) {
    let conveyor = |state: u32| {
        let entry = entries.get(state as usize)?;
        own_block(interned(entry.state)?).filter(|b| *b == Block::ChainConveyor)
    };
    let at: Vec<[i32; 3]> = printer.data.keys().copied().collect();
    for rel in at {
        if printer.at(rel).and_then(conveyor).is_some()
            && let Some(data) = printer.data.get_mut(&rel)
            && let sch::Nbt::Compound(mut own) = data.unpack()
        {
            own.remove(saved_data::CHAINS);
            *data = Packed::new(&sch::Nbt::Compound(own));
        }
    }
}

/// The printer of `structure` turned and placed at `anchor`, its blocks' data read as the print
/// gives it (`SchematicPrinter.loadSchematic`).
fn printer_with(
    lv: &ServerLevel<'_>,
    structure: &mut Structure,
    entries: &[Entry],
    laid: &Laid,
    turn: (Mirror, Rotation),
    cells: &CellData,
) -> Printer {
    let anchor = laid.anchor;
    let read = Cell::new(0);
    for b in &mut structure.blocks {
        let Some(nbt) = &mut b.nbt else { continue };
        let Some(state) = entries
            .get(b.state)
            .filter(|e| e.safe_nbt)
            .and_then(|e| interned(e.state))
        else {
            continue;
        };
        let at = sch::transform(b.pos, turn.0, turn.1, [0; 3]);
        if let Some(block) = own_block(state) {
            saved_data::adopt(
                lv,
                block,
                state,
                saturating_add(anchor, at),
                turn,
                nbt,
                &read,
            );
        } else if super::trains::points::is_registered_id(&state.block().name(&*lv.host)) {
            let (mirror, rotation) = turn;
            saved_data::turn_pick(Turn { mirror, rotation }, nbt);
        }
    }
    // Each copy for itself: a tank or crafter of one says nothing of another's.
    let kinds = group_kinds(entries);
    if kinds.iter().any(Option::is_some) {
        let mut rest = &mut structure.blocks[..];
        for n in &laid.blocks {
            let (own, more) = rest.split_at_mut((*n).min(rest.len()));
            settle_groups(own, &kinds, turn);
            rest = more;
        }
    }
    let mut printer = Printer::load(structure, anchor, turn.1, turn.0);
    printer.held = held_items(lv, &printer, entries);
    count_panels(&mut printer, entries);
    track_curves(&mut printer, entries);
    price_addons(lv, &mut printer, entries, cells);
    printer
}

/// [`printer_with`] of a structure printed once, for tests.
#[cfg(test)]
fn printer_of(
    lv: &ServerLevel<'_>,
    structure: &mut Structure,
    entries: &[Entry],
    anchor: [i32; 3],
    turn: (Mirror, Rotation),
    cells: &CellData,
) -> Printer {
    let laid = Laid::once(structure, anchor);
    printer_with(lv, structure, entries, &laid, turn, cells)
}

/// The palette's blocks that say something of one another. Read once a load: a file may name
/// thousands of states, and a print hold thousands of copies.
fn group_kinds(entries: &[Entry]) -> Vec<Option<Block>> {
    let kind = |e: &Entry| {
        let state = Some(e).filter(|e| e.safe_nbt)?.state;
        own_block(interned(state)?).filter(|b| {
            matches!(
                b,
                Block::MechanicalCrafter | Block::FluidTank | Block::CreativeFluidTank
            )
        })
    };
    entries.iter().map(kind).collect()
}

/// [`saved_data::settle_groups`] of the `blocks` a print has of one schematic.
fn settle_groups(blocks: &mut [sch::BlockInfo], kinds: &[Option<Block>], turn: (Mirror, Rotation)) {
    let blocks = blocks.iter_mut().filter_map(|b| {
        let block = kinds.get(b.state).copied().flatten()?;
        let at = sch::transform(b.pos, turn.0, turn.1, [0; 3]);
        Some(([b.pos, at], block, b.nbt.as_mut()?))
    });
    saved_data::settle_groups(blocks.collect());
}

/// `ItemRequirement.of` of each block whose price an addon's callback gives, asked once a cell
/// with its block entity data, once the loaded printer has the schematic's data: the checklist,
/// each shot and the creative print then use that price. A callback that leaves it to Create
/// keeps the entry's own price, and a banner or clipboard goes on to be priced with its
/// components ([`price`]). Whether the block is ignored (`shouldIgnoreBlockState`) follows from
/// the cell's final price.
fn price_addons(
    lv: &ServerLevel<'_>,
    printer: &mut Printer,
    entries: &[Entry],
    cell_data: &CellData,
) {
    let host: &dyn Host = &*lv.host;
    let callbacks: Vec<Option<Asked>> = entries
        .iter()
        .map(|e| Asked::of(host, interned(e.state)?))
        .collect();
    if callbacks.iter().all(Option::is_none) {
        return;
    }
    let cells: Vec<([i32; 3], usize)> = printer
        .positions()
        .map(|(rel, i)| (rel, i as usize))
        .filter(|(_, i)| callbacks.get(*i).is_some_and(Option::is_some))
        .collect();
    let mut looked_up = HashSet::new();
    for (rel, i) in cells {
        let (Some(asked), Some(entry)) = (&callbacks[i], entries.get(i)) else {
            continue;
        };
        let data = match printer.schematic_data(rel) {
            Some(data) => match body::to_game(&data.unpack()) {
                Tag::Compound(data) => Some(data),
                _ => None,
            },
            None => cell_data.get(&rel).and_then(|data| body::block_data(data)),
        };
        let cost = asked.price(host, data.as_ref());
        for id in cost.iter().flat_map(asked_items) {
            if !looked_up.contains(id) {
                looked_up.insert(id.to_owned());
                name_unknown_item(host, &asked.name, id);
            }
        }
        if entry.own_stack {
            price(host, printer, rel, entry);
        }
        if let Some(cost) = cost {
            printer.required.insert(rel, cost);
        }
        let ignore = cn::ignored(&asked.name, &asked.props, printer.requirement(rel, entry));
        printer.ignored.insert(rel, ignore);
    }
}

/// The curves of the tracks `printer` prints, out of their data, each at both its ends as the file
/// holds it (`writeTurns`; an older version's has it once), with the tracks it costs
/// (`TrackBlock.getRequiredItems`). It is the curve that the track drawing it has, whatever its
/// other end's copy says, and priced as that track's; where that one isn't printed with it, the
/// copy, priced as the track holding it.
fn track_curves(printer: &mut Printer, entries: &[Entry]) {
    use crate::glue::trains::saved::{curves_of, curves_to_nbt, secondaries_of, secondary_to_nbt};
    use create_engine::track_curves::{Saved, curve_items};
    type Ends = ([i32; 3], [i32; 3]);
    let track = |printer: &Printer, rel: [i32; 3]| {
        let e = entries
            .get(printer.at(rel)? as usize)
            .filter(|e| e.safe_nbt)?;
        (states::id(interned(e.state)?).and_then(block_of) == Some(Block::Track)).then_some(e)
    };
    let anchor = printer.anchor;
    let rel =
        |pos: [i32; 3]| -> [i32; 3] { std::array::from_fn(|i| pos[i].wrapping_sub(anchor[i])) };
    let holding: Vec<_> = printer
        .data
        .iter()
        .filter(|(at, data)| {
            track(printer, **at).is_some() && data.unpack().get("Connections").is_some()
        })
        .map(|(at, _)| *at)
        .collect();
    // Each curve as its first end draws it, and the track that lists it, by its two ends.
    let mut all: BTreeMap<Ends, (bool, [i32; 3], Saved)> = BTreeMap::new();
    for at in holding {
        let Some(sch::Nbt::Compound(mut data)) = printer.data.get(&at).map(Packed::unpack) else {
            continue;
        };
        let list = data.remove("Connections").map(|l| body::to_game(&l));
        printer
            .data
            .insert(at, Packed::new(&sch::Nbt::Compound(data)));
        let drawn = curves_of(list.as_ref()).into_iter().map(|c| (false, c));
        let copies = secondaries_of(list.as_ref()).into_iter();
        for (copy, c) in drawn.chain(copies.map(|c| (true, c.secondary()))) {
            let ends = (c.from.min(c.to), c.from.max(c.to));
            // One drawn from both ends is the one from the first of them.
            let better =
                |(was, _, have): &(bool, [i32; 3], Saved)| (copy, c.from) < (*was, have.from);
            if all.get(&ends).is_none_or(better) {
                all.insert(ends, (copy, at, c));
            }
        }
    }
    for (_, at, c) in all.into_values() {
        let item = track(printer, at).and_then(|e| e.requirement.first_stack());
        let pays = crate::glue::trains::track_materials::item_id_for_material;
        let item = item.map_or_else(|| pays(&c.material), |(item, _)| item.to_owned());
        let cost = curve_items(&item, &c, pays);
        let near = match curves_to_nbt(std::slice::from_ref(&c)) {
            Tag::List(mut l) if !l.is_empty() => l.remove(0),
            _ => continue,
        };
        let near = Packed::new(&body::to_engine(&near));
        let far = Packed::new(&body::to_engine(&secondary_to_nbt(&c)));
        let ends = [
            (rel(c.from), near.clone(), far.clone(), c.clone()),
            (rel(c.to), far, near, c.secondary()),
        ];
        for (at, entry, other, curve) in ends {
            if track(printer, at).is_some() {
                printer
                    .curves
                    .entry(at)
                    .or_default()
                    .push(cn::PrintedCurve {
                        curve,
                        cost: cost.clone(),
                        entry,
                        other,
                    });
            }
        }
    }
}

/// What the factory gauges `printer` prints cost: their panels, and nothing for one without any,
/// which goes as it does in Create (`FactoryPanelBlockEntity.lazyTick`).
fn count_panels(printer: &mut Printer, entries: &[Entry]) {
    let costs: Vec<_> = printer
        .positions()
        .filter_map(|(rel, i)| {
            let e = entries.get(i as usize)?;
            let block = states::id(interned(e.state)?).and_then(block_of);
            let (item, _) = e.requirement.first_stack()?;
            (block == Some(Block::FactoryGauge)).then_some(())?;
            let data = printer
                .block_data(rel, e)
                .map(|d| body::to_game(&d.unpack()));
            let panels = match &data {
                Some(Tag::Compound(data)) => saved_data::panels(data) as u32,
                _ => 0,
            };
            let cost = match panels {
                0 => Requirement::Empty,
                n => Requirement::Items(vec![(item.to_owned(), n)]),
            };
            Some((rel, cost))
        })
        .collect();
    printer.required.extend(costs);
}

/// [`CannonWorld::price`]: what the banner or clipboard `printer` prints at `rel` costs, its data
/// brought up to this game's.
fn price(host: &dyn Host, printer: &mut Printer, rel: [i32; 3], entry: &Entry) {
    let (Some(state), Some((item, _))) = (interned(entry.state), entry.requirement.first_stack())
    else {
        return;
    };
    let clipboard = is_clipboard(state);
    let (data, hidden) = match printer.block_data(rel, entry).map(|data| data.unpack()) {
        Some(data) => saved_data::own_data(host, clipboard, printer.data_version, &data)
            .map_or((Some(data), false), |(own, hidden)| (Some(own), hidden)),
        None => (None, false),
    };
    let stack = saved_data::own_stack(host, item, clipboard, hidden, data.as_ref());
    match data.filter(|_| stack.is_some()) {
        Some(data) => printer.data.insert(rel, Packed::new(&data)),
        None => printer.data.remove(&rel),
    };
    let stack = stack.or_else(|| saved_data::own_stack(host, item, clipboard, false, None));
    let cost = stack.map_or(Requirement::Invalid, |s| Requirement::Stacks(vec![s]));
    printer.required.insert(rel, cost);
}

/// The data of the banner or clipboard `printer` prints at `rel` as [`price`] leaves it.
fn bring_up_to_date(host: &dyn Host, printer: &mut Printer, rel: [i32; 3], entry: &Entry) {
    let Some(state) = interned(entry.state) else {
        return;
    };
    let Some(data) = printer.block_data(rel, entry).map(|data| data.unpack()) else {
        return;
    };
    if let Some((own, _)) =
        saved_data::own_data(host, is_clipboard(state), printer.data_version, &data)
    {
        printer.data.insert(rel, Packed::new(&own));
    }
}

/// What the blocks `printer` prints with their data hold.
fn held_items(
    lv: &ServerLevel<'_>,
    printer: &Printer,
    entries: &[Entry],
) -> HashMap<[i32; 3], Vec<cn::Held>> {
    printer
        .data
        .iter()
        .filter_map(|(rel, data)| {
            let e = entries
                .get(printer.at(*rel)? as usize)
                .filter(|e| e.safe_nbt)?;
            let state = interned(e.state)?;
            let Tag::Compound(data) = body::to_game(&data.unpack()) else {
                return None;
            };
            let held = match states::id(state).and_then(block_of) {
                Some(block) => saved_data::held(&*lv.host, block, &data),
                None => {
                    let name = state.block().name(&*lv.host);
                    saved_data::addon_held(&*lv.host, &name, &data)
                }
            };
            Some((*rel, held))
        })
        .collect()
}

/// A missing item as a stack.
fn missing_tag(h: &cn::Held) -> Tag {
    match h.stack() {
        Some(stack) => body::to_game(&stack.unpack()),
        None => Tag::compound([
            ("id", Tag::String(h.item.as_str().into())),
            ("count", Tag::Int(1)),
        ]),
    }
}

/// [`missing_tag`] read; older versions saved its id alone.
fn missing_of(tag: Option<&Tag>) -> Option<cn::Held> {
    let id = match tag? {
        Tag::Compound(c) => text(c.get(&"id".into())),
        id => text(Some(id)),
    };
    let mut held = (!id.is_empty()).then(|| cn::Held::any(&id, 1))?;
    if let Some(Tag::Compound(c)) = tag
        && c.contains_key(&"components".into())
    {
        held.like = Like::Exact(Packed::new(&body::to_engine(&Tag::Compound(c.clone()))));
    }
    Some(held)
}

/// What the open screen of a cannon shows. Its item is made once and not each frame: a banner can
/// hold 100 KB, and the game draws a stack it has drawn before more cheaply than one like it.
#[derive(Default)]
struct CannonShown {
    pos: [i32; 3],
    /// `screens::cannon_data`.
    data: Vec<i32>,
    told: Option<Compound>,
    missing: Option<ItemStack>,
}

thread_local! {
    static CANNON_SHOWN: RefCell<Option<CannonShown>> = const { RefCell::new(None) };
}

impl CannonShown {
    fn take(&mut self, host: &dyn Host, nbt: &Compound) {
        self.data = ints(nbt.get(&SCREEN.into()));
        let told = match nbt.get(&MISSING.into()) {
            Some(Tag::Compound(stack)) => Some(stack),
            _ => None,
        };
        if self.told.as_ref() != told {
            self.told = told.cloned();
            self.missing = told.and_then(|stack| ItemStack::from_nbt(host, stack));
        }
    }
}

/// The cannon at `pos` came with `nbt`: what its open screen shows.
fn cannon_told(host: &dyn Host, pos: [i32; 3], nbt: &Compound) {
    CANNON_SHOWN.with_borrow_mut(|shown| {
        if let Some(s) = shown.as_mut().filter(|s| s.pos == pos) {
            s.take(host, nbt);
        }
    });
}

/// What the screen of the cannon at `pos` shows, as this client was told: `screens::cannon_data`
/// and the item it waits for.
fn cannon_shown(host: &dyn ClientHost, pos: Option<[i32; 3]>) -> (Vec<i32>, Option<ItemStack>) {
    let Some(pos) = pos else {
        return (Vec::new(), None);
    };
    CANNON_SHOWN.with_borrow_mut(|shown| {
        if shown.as_ref().is_none_or(|s| s.pos != pos) {
            let nbt = host
                .level(host.dimension())
                .and_then(|level| host.block_entity(level, pos)?.data(host));
            let Some(nbt) = nbt else {
                return (Vec::new(), None);
            };
            let s = shown.insert(CannonShown {
                pos,
                ..CannonShown::default()
            });
            s.take(host, &nbt);
        }
        let s = shown.as_ref();
        s.map_or_else(Default::default, |s| (s.data.clone(), s.missing.clone()))
    })
}

/// Where the cannon at `pos` aims and what its screen shows, for its clients: into its block
/// entity's data, as Create's `write` sends them (`sendUpdate`).
fn send_shown(lv: &mut ServerLevel<'_>, c: &Cannon) {
    let Some(be) = entity(lv, c.pos) else {
        return;
    };
    let t = c.target();
    let p = t.unwrap_or_default();
    let aim = vec![
        i32::from(t.is_some()),
        p[0],
        p[1],
        p[2],
        c.default_yaw.to_bits() as i32,
    ];
    let missing = c.missing.as_ref().map(missing_tag);
    let missing = missing.unwrap_or_else(|| Tag::String("".into()));
    // Written whole: a merge would keep the components of the item it replaces.
    let Some(mut data) = be.data(&*lv.host) else {
        return;
    };
    data.insert(AIM.into(), Tag::IntArray(aim));
    data.insert(MISSING.into(), missing);
    data.insert(SCREEN.into(), Tag::IntArray(screens::cannon_data(c)));
    data.insert(shots::FLIGHTS.into(), shots::flights(&*lv.host, c));
    OWN_WRITE.set(true);
    let _ = be.replace_data(&mut *lv.host, data);
    OWN_WRITE.set(false);
}

/// `ConfigureSchematicannonPacket` from the cannon's screen.
fn cannon_button(
    host: &mut dyn ServerHost,
    context: &crate::platform::item::menu::MenuButtonContext,
    option: screens::CannonOption,
) {
    let Some(player) = host.player(context.player) else {
        return;
    };
    let Some(dimension) = player.dimension(&*host).map(|d| d.to_string()) else {
        return;
    };
    let Some(dim) = level_index(&dimension) else {
        return;
    };
    let Some(pos) = context.pos else {
        return;
    };
    let Some(lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let now = now(&lv);
    with(dim, |d| {
        if let Some(c) = d.cannons.get_mut(&pos) {
            c.configure(now, option.configure(c));
            d.wake(pos, now);
        }
    });
}

fn cannon_gone(dim: usize, pos: [i32; 3]) {
    EVENTS.with_borrow_mut(|e| e.retain(|e| !e.at(dim, pos)));
    with(dim, |d| d.forget(pos));
}

/// The cannons placed and woken since the level's last tick.
pub(super) fn handle_events(lv: &mut ServerLevel<'_>, now: u64) {
    let dim = lv.dim;
    let events: Vec<Event> = EVENTS.with_borrow_mut(|e| {
        let (mine, rest): (Vec<Event>, Vec<Event>) = std::mem::take(e)
            .into_iter()
            .partition(|ev| ev.dim() == dim);
        *e = rest;
        mine
    });
    for ev in events {
        match ev {
            Event::Arrived(_, pos) => {
                let added = with(dim, |d| {
                    if d.cannons.contains_key(&pos) {
                        return false;
                    }
                    let mut c = Cannon::new(pos, Options::default());
                    c.last = now;
                    d.cannons.insert(pos, c);
                    d.wake(pos, now);
                    true
                });
                if added {
                    persist::mark_pos_unsaved(dim, pos);
                }
            }
            Event::Placed(_, pos, yaw, options) => with(dim, |d| {
                if let Some(c) = d.cannons.get_mut(&pos) {
                    c.default_yaw = yaw;
                    c.options = options;
                    d.sent.remove(&pos);
                    d.wake(pos, now);
                }
            }),
            Event::Wake(_, pos, slots) => with(dim, |d| {
                if let Some(c) = d.cannons.get_mut(&pos) {
                    if slots {
                        c.slots_changed(now);
                    } else {
                        c.settle(now);
                    }
                    d.wake(pos, now);
                }
            }),
        }
    }
}

/// The level's tick: cannons placed and woken, then those whose tick is due; clients
/// are told where barrels point now. Nothing runs without a cannon.
fn level_tick(lv: &mut ServerLevel<'_>) {
    upload::level_tick(lv);
    quill::run_saves(lv);
    settings::answer(lv);
    let dim = lv.dim;
    let owed = changes::owed(lv);
    collect(lv, &owed);
    let now = now(lv);
    if !present() && EVENTS.with_borrow(Vec::is_empty) {
        return;
    }
    handle_events(lv, now);
    let due: Vec<[i32; 3]> = with(dim, |d| {
        let mut due = Vec::new();
        while let Some(&(t, pos)) = d.wakes.first() {
            if t > now {
                break;
            }
            d.wakes.pop_first();
            d.wake_of.remove(&pos);
            due.push(pos);
        }
        due
    });
    for pos in due {
        let Some(mut c) = with(dim, |d| d.cannons.remove(&pos)) else {
            continue;
        };
        let start = std::time::Instant::now();
        let mut w = World {
            access: Access::Ordinary,
            lv: &mut *lv,
            pos,
            found: None,
            stock: Stock::default(),
            turn: None,
            before: None,
            placed: Vec::new(),
        };
        c.rules = (&*config::rules()).into();
        c.tick(now, &mut w);
        w.settle();
        if let Some(owner) = w.turn {
            let refused = matches!(
                c.status,
                cn::Status::SchematicExpired | cn::Status::SchematicErrored
            );
            TURNS.with_borrow_mut(|t| t.done(&owner, now, start.elapsed(), refused));
        }
        // One removed in its own tick is not put back.
        if block_of(lv.block(pos)) != Some(Block::Schematicannon) {
            cannon_gone(dim, pos);
            continue;
        }
        let next = c.next_wake(now);
        let shown = (
            c.target(),
            c.missing.clone(),
            screens::cannon_data(&c),
            shots::last_fired(&c),
        );
        let changed = with(dim, |d| {
            if let Some(t) = next {
                d.wake(pos, t);
            }
            let changed = d.sent.get(&pos) != Some(&shown);
            if changed {
                d.sent.insert(pos, shown);
            }
            changed
        });
        // A cannon just placed or loaded is ticked here and, never sent, sent at rest.
        if changed {
            send_shown(lv, &c);
        }
        with(dim, |d| d.cannons.insert(pos, c));
        persist::mark_pos_unsaved(dim, pos);
    }
}

/// The barrel of a cannon turned to `yaw` and `pitch`, pushed back by `recoil` hundredths.
fn draw_barrel(
    draw: &mut dyn crate::platform::BlockEntityDrawContext,
    (yaw, pitch): (f32, f32),
    recoil: f32,
) {
    let Some(&(connector, pipe)) = BARREL.get() else {
        return;
    };
    let turn = (yaw + 90.0).rem_euclid(360.0);
    let up = [("facing", "up")];
    draw.push();
    draw.rotate_about([0.0, 1.0, 0.0], turn, [0.5, 0.0, 0.5]);
    crate::glue::states::draw_block(&mut *draw, connector, &up);
    draw.rotate_about([0.0, 0.0, 1.0], pitch, [0.5, 15.0 / 16.0, 0.5]);
    draw.translate([0.0, -recoil / 100.0, 0.0]);
    crate::glue::states::draw_block(&mut *draw, pipe, &up);
    draw.pop();
}

/// The cannon's and the table's block entities: the barrel drawn where it aims
/// (`SchematicannonRenderer`), their server-side menu actions, and column data once they load.
struct SchematicEntity;

#[crate::platform::sunrise_part]
impl BlockPart for SchematicEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for SchematicEntity {
    /// The open screen of a cannon shows what is told of it.
    fn block_entity_data_received(
        &self,
        event: &mut crate::platform::BlockEntityDataReceivedEvent<'_>,
    ) {
        event
            .subject
            .with_view(|v| cannon_told(event.subject.host(), v.position(), v.nbt()));
    }

    fn block_entity_on_load(&self, event: &mut BlockEntityOnLoadEvent<'_>) {
        let Some((entity, host)) = crate::glue::loaded_entity(&mut event.subject) else {
            return;
        };
        let (Some(level), Some(pos)) = (entity.level(&*host), entity.position(&*host)) else {
            return;
        };
        let Some(dimension) = level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        super::ensure_column(host, &dimension, [pos[0] >> 4, pos[2] >> 4]);
    }

    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        crate::glue::told::update_tag(
            event.pos,
            event.entity.nbt(),
            [AIM, MISSING, SCREEN, shots::FLIGHTS].into_iter(),
        )
    }

    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        let Some(event) = &mut crate::glue::Submit::of(event) else {
            return;
        };
        if event.block != "create:schematicannon" {
            return;
        }
        let (target, default_yaw) = decode_aim(&ints(event.entity.nbt().get(&AIM.into())));
        let (recoil, busy) = shots::draw(host, event);
        let aim = cn::aim(event.pos, target, default_yaw);
        draw_barrel(&mut *event.draw, aim, recoil);
        if !busy {
            event.draw.keep();
        }
    }

    /// `shouldRenderOffScreen`: what it shoots is seen where the cannon isn't.
    fn block_entity_render_bounding_box(
        &self,
        _host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        if event.entity.nbt().contains_key(&shots::FLIGHTS.into()) {
            *event.bounds = [
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
                f32::INFINITY,
                f32::INFINITY,
                f32::INFINITY,
            ];
        }
    }

    fn block_entity_view_distance(
        &self,
        _host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntityViewDistanceEvent<'_>,
    ) {
        if event.block == "create:schematicannon" {
            event.distance = event.distance.max(shots::VIEW_DISTANCE);
        }
    }

    /// `SchematicannonMenu.quickMoveStack` and `SchematicTableMenu`'s: from the player's
    /// inventory a schematic goes to the schematic slot, a book or clipboard to the checklist's,
    /// gunpowder to the fuel slot (`SchematicannonInventory.isItemValid`); the table takes blank
    /// schematics, quills and schematics in its input. The game's own routing (the first slot
    /// with room) is replaced by the destination order of Create’s menu, including whole stacks.
    fn menu_quick_move(&self, event: &mut crate::platform::MenuQuickMoveEvent<'_>) -> Flow {
        if event.slot < event.container_slots {
            return Flow::Continue;
        }
        let Some(stack) = event.stack.as_ref().cloned() else {
            return Flow::Continue;
        };
        let Some(kind) = event.subject.with_view(|v| v.id().to_owned()) else {
            return Flow::Continue;
        };
        let host = event.subject.host();
        let id = packages::body::item_id(&*host, &stack);
        let to = match (kind.as_str(), id.as_str()) {
            ("create:schematicannon", SCHEMATIC) => 0,
            ("create:schematicannon", id) if crate::api::schematics::is_schematic_item(id) => 0,
            ("create:schematic_table", id) if crate::api::schematics::written_for(id).is_some() => {
                0
            }
            ("create:schematicannon", "minecraft:book" | "minecraft:written_book")
            | ("create:schematicannon", "create:clipboard") => 2,
            ("create:schematicannon", GUNPOWDER) => 4,
            ("create:schematic_table", EMPTY_SCHEMATIC | QUILL | SCHEMATIC) => 0,
            _ => return Flow::Cancel,
        };
        let max = crate::glue::logistics::items::max_stack(&*host, &stack);
        let room = |s: &Option<ItemStack>| match s {
            None => max,
            Some(t) if t.is_stackable_with(&stack) => max.saturating_sub(t.count()),
            Some(_) => 0,
        };
        let moved = event.subject.with_view(|mut v| {
            if v.item_slots() <= to {
                return None;
            }
            let slot = v.item_slot(to as u32);
            let held = slot.as_ref().and_then(|s| s.to_owned());
            // An item the game doesn't know: a write would erase it.
            if slot.is_some() && held.is_none() {
                return None;
            }
            let there = held.as_ref().map_or(0, ItemStack::count);
            quick_move_slot(
                stack.count(),
                there,
                room(&held),
                |count| packages::body::with_count(&stack, count),
                |dest| v.set_item_slot(to as u32, Some(dest)),
            )
        });
        if let Some(Some(remainder)) = moved {
            *event.stack = remainder;
        }
        Flow::Cancel
    }
}

/// Move `room.min(stack_count)` items (`n`) from a source stack of `stack_count` into a
/// destination holding `there` with space for `room` more. Builds both the destination stack
/// (`there + n`) and any positive remainder (`stack_count - n`) before writing; if either count cannot be built, nothing is written
/// and nothing is debited. `write` receives the built destination stack (never `None`), and
/// accepts both `Ok(true)` and `Ok(false)`, refusing only `Err(_)`. Returns `Some(remainder)`
/// when the move succeeded (`None` only for a computed zero remainder), or `None` when
/// nothing moved.
fn quick_move_slot<T, E>(
    stack_count: u32,
    there: u32,
    room: u32,
    mut make: impl FnMut(u32) -> Option<T>,
    write: impl FnOnce(T) -> Result<bool, E>,
) -> Option<Option<T>> {
    let n = room.min(stack_count);
    if n == 0 {
        return None;
    }
    let dest = make(there.checked_add(n)?)?;
    let left = stack_count - n;
    let remainder = if left == 0 { None } else { Some(make(left)?) };
    write(dest).ok()?;
    Some(remainder)
}

/// The cannon's screen (`SchematicannonScreen`).
fn cannon_screen(
    _host: &dyn ClientHost,
    open: crate::platform::MenuScreenOpen<'_>,
) -> Option<MenuScreen> {
    (open.block == Some("create:schematicannon")).then_some(())?;
    let pos = open.pos;
    CANNON_SHOWN.set(None);
    Some(
        MenuScreen::new(screens::cannon_screen())
            .with_draw(move |host, frame, draw| {
                let (data, missing) = cannon_shown(host, pos);
                screens::draw_cannon(host, draw, &data, missing.as_ref(), frame.origin);
            })
            .with_click(move |host, frame, right| {
                (!right)
                    .then(|| screens::click_cannon(host, &cannon_shown(host, pos).0, frame.at))?
            })
            .with_tooltip(move |host, frame, _slot, lines| {
                let (data, missing) = cannon_shown(host, pos);
                if screens::over_missing(frame.at)
                    && let Some(missing) = missing
                {
                    let name = super::items::tooltip_lines(host, &missing, false);
                    lines.extend(name.into_iter().map(|line| (line, 0xFFFF_FFFF)));
                    return;
                }
                screens::tooltip_cannon(host, &data, frame.at, lines);
            }),
    )
}

/// The table's screen (`SchematicTableScreen`): its input and output slots.
fn table_screen(
    _host: &dyn ClientHost,
    open: crate::platform::MenuScreenOpen<'_>,
) -> Option<MenuScreen> {
    (open.block == Some("create:schematic_table")).then_some(())?;
    let pos = open.pos;
    Some(
        MenuScreen::new(screens::table_screen())
            .with_draw(move |host, frame, draw| {
                TABLE_OPEN.set(true);
                screens::draw_table(host, draw, pos, frame.data, frame.origin);
            })
            .with_click(move |host, frame, right| {
                if !right {
                    screens::click_table(host, pos, frame.data, frame.at);
                }
                None
            })
            .with_tooltip(|host, frame, _slot, lines| {
                screens::tooltip_table(host, frame.at, lines);
            }),
    )
}

fn cannon_action(menu: &str, block: Option<&str>, id: i32) -> Option<screens::CannonAction> {
    ((menu, block) == (CANNON_MENU, Some(CANNON_MENU)))
        .then(|| screens::CannonAction::decode(id))
        .flatten()
}

/// The cannon's menu buttons.
struct CannonMenu;

#[crate::platform::sunrise_part]
impl MenuPart for CannonMenu {
    fn menu_button_valid(
        &self,
        _host: &dyn Host,
        event: &mut crate::platform::MenuButtonValidEvent<'_>,
    ) -> Flow {
        if cannon_action(event.menu, event.block, event.id).is_some() {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    fn menu_button(&self, event: &mut crate::platform::MenuButtonEvent<'_>) {
        let context = event.context;
        let Some(action) = cannon_action(event.menu, event.block, context.id) else {
            return;
        };
        if event.subject.with_view(|v| v.id() == event.menu) != Some(true) {
            return;
        }
        let host = event.subject.host();
        match action {
            screens::CannonAction::Confirm => {
                crate::glue::close_menu(host, context.player);
            }
            screens::CannonAction::Configure(option) => {
                cannon_button(host, context, option);
            }
        }
    }
}

/// A cannon's slots changed (a player's click in its menu): it looks at them again.
struct CannonBlock;

#[crate::platform::sunrise_part]
impl BlockPart for CannonBlock {
    fn contents_changed(&self, host: &mut dyn ServerHost, event: &mut ContentsChangedEvent) {
        if OWN_WRITE.get() {
            return;
        }
        let Some(dim) = event.level.dimension().id(&*host).and_then(level_index) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        if CANNONS.with_borrow(|c| {
            c.as_ref()
                .and_then(|c| c.get(dim))
                .is_none_or(|d| !d.cannons.contains_key(&pos))
        }) {
            return;
        }
        EVENTS.with_borrow_mut(|e| e.push(Event::Wake(dim, pos, true)));
    }
}

/// The cannon placed from its item: it takes the placer's yaw and the item's options (none:
/// `applyImplicitComponents`' default).
struct CannonItem;

#[crate::platform::sunrise_part]
impl ItemPart for CannonItem {
    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut OnBlockPlacedByEvent<'_>) {
        let Some(player) = event.placer else {
            return;
        };
        let Some(dim) = event.level.dimension().id(&*host).and_then(level_index) else {
            return;
        };
        let yaw = player.entity().rotation(&*host).map_or(0.0, |r| r[0]);
        let sneaking = player.is_secondary_use_active(&*host) == Some(true);
        let yaw = cn::placed_yaw(yaw, sneaking);
        let options = item_options(event.stack);
        EVENTS.with_borrow_mut(|e| e.push(Event::Placed(dim, event.pos, yaw, options)));
    }
}

/// The options a mined cannon's item keeps (`SchematicannonBlockEntity.applyImplicitComponents`;
/// its loot table writes them).
fn item_options(stack: &ItemStack) -> Options {
    let custom = super::items::custom(stack);
    let Some(Tag::Compound(kept)) = custom.get(&OPTIONS_KEY.into()) else {
        return Options::placed();
    };
    let num = |key: &str| match kept.get(&key.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    };
    Options::saved(
        num("replace_mode"),
        num("skip_missing"),
        num("replace_block_entities"),
    )
}

fn nbt_file(name: &str) -> String {
    if name.ends_with(".nbt") {
        name.to_owned()
    } else {
        format!("{name}.nbt")
    }
}

/// The box between two corners, both included.
fn span(a: [i32; 3], b: [i32; 3]) -> ([i32; 3], [i32; 3]) {
    (
        [0, 1, 2].map(|i| a[i].min(b[i])),
        [0, 1, 2].map(|i| a[i].max(b[i])),
    )
}

/// Keeps in the saved `data` of the block at `at` what only the railway knows of it: a track's far
/// copies, and which way an edge point's pick points.
fn keep_railway(lv: &ServerLevel<'_>, at: [i32; 3], data: &mut Compound) {
    use crate::glue::trains::{points, saved, tracks};
    saved::list_far_copies(lv.dim, at, data);
    let state = lv.level.block_state(&*lv.host, at);
    if state.is_some_and(|s| points::is_point_state(&*lv.host, s)) {
        tracks::carry_addon_pick(lv.dim, at, &data.clone(), data);
    } else {
        tracks::carry_pick(lv.dim, at, data);
    }
}

/// `SchematicExport.saveSchematic` on the server of the box between two corners: the blocks and
/// the entities in it, saved with all their data (printing filters it), and the glue boxes
/// clamped to the box (`SchematicAndQuillItem.clampGlueBoxes`). None over `limits`.
fn export(
    lv: &mut ServerLevel<'_>,
    a: [i32; 3],
    b: [i32; 3],
    limits: &'static Limits,
) -> Option<Structure> {
    let (min, max) = span(a, b);
    let host: &dyn Host = &*lv.host;
    let keep = |p: &PaletteState| keeps_data(host, p);
    let dim = lv.dim;
    let far = |at, data: &mut Compound| keep_railway(lv, at, data);
    let (mut structure, mut left) =
        export_blocks(host, lv.level, (min, max), limits, keep, far, |add| {
            loaded_blocks(host, lv.level, min, max, add)
        })?;
    for (e, kind, at) in box_entities(host, lv.level, min, max) {
        let own = blueprint::saved(&mut *lv.host, e);
        let Some(nbt) = own.or_else(|| e.nbt(&mut *lv.host)) else {
            continue;
        };
        add_entity(&mut structure, &mut left, min, &kind, at, nbt)?;
    }
    super::world::with_world(|w| structure.clamp_glue_boxes(min, max, &w.dims[dim].glue));
    (structure.entities.len() <= limits.entities).then_some(structure)
}

/// `SchematicExport.saveSchematic` on the client's level (`SchematicAndQuillHandler.saveSchematic`):
/// the blocks, and the block entity data and entities this client holds, saved as they are, and
/// the glue boxes this client sees clamped to the box (`SchematicAndQuillItem.clampGlueBoxes`).
fn export_client(host: &dyn ClientHost, a: [i32; 3], b: [i32; 3]) -> Option<Structure> {
    let level = host.level(host.dimension())?;
    let (min, max) = span(a, b);
    let (mut structure, mut left) = export_blocks(
        host,
        level,
        (min, max),
        &Limits::FILE,
        |_| true,
        |_, _| {},
        |add| {
            for y in min[1]..=max[1] {
                for x in min[0]..=max[0] {
                    for z in min[2]..=max[2] {
                        if let Some(state) = level.block_state(host, [x, y, z]) {
                            add([x, y, z], state)?;
                        }
                    }
                }
            }
            Ok(())
        },
    )?;
    for (e, kind, at) in box_entities(host, level, min, max) {
        let Some(nbt) = e.client_nbt(host) else {
            continue;
        };
        add_entity(&mut structure, &mut left, min, &kind, at, nbt)?;
    }
    for (at, nbt) in blueprint::client_saved(host, min, max) {
        let kind = create_engine::blueprint::ENTITY;
        add_entity(&mut structure, &mut left, min, kind, at, nbt)?;
    }
    structure.clamp_glue_boxes(min, max, &super::contraptions::glue_client::seen());
    Some(structure)
}

/// Takes a block of the box; an error ends the walk.
type AddBlock<'a> = dyn FnMut([i32; 3], BlockState) -> Result<(), OverLimit> + 'a;

/// The blocks of the box in the server's loaded chunks, but air.
fn loaded_blocks(
    host: &dyn Host,
    level: LevelRef,
    min: [i32; 3],
    max: [i32; 3],
    add: &mut AddBlock<'_>,
) -> Result<(), OverLimit> {
    let air = host.block_key(sch::AIR);
    let is_air = |s: BlockState| Some(s.block()) == air;
    // What the box has of the 16 blocks from `from` on.
    let part = |i: usize, from: i32| {
        (0..16u8).filter(move |l| (min[i]..=max[i]).contains(&(from + i32::from(*l))))
    };
    for cx in min[0] >> 4..=max[0] >> 4 {
        for cz in min[2] >> 4..=max[2] >> 4 {
            let Some(chunk) = level
                .chunk_ref(host, [cx, cz])
                .and_then(|c| c.snapshot(host))
            else {
                continue;
            };
            for section in (0..chunk.section_count()).filter_map(|i| chunk.section(i)) {
                if section.uniform_block().is_some_and(is_air) {
                    continue;
                }
                let from = [cx << 4, section.section_y() << 4, cz << 4];
                for y in part(1, from[1]) {
                    for x in part(0, from[0]) {
                        for z in part(2, from[2]) {
                            if let Some(state) = section.block_state(x, y, z)
                                && !is_air(state)
                            {
                                let [x, y, z] = [x, y, z].map(i32::from);
                                add([from[0] + x, from[1] + y, from[2] + z], state)?;
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// `StructureTemplate.fillFromWorld`'s blocks, of those `walk` hands over: each one's state and,
/// for a block entity, its data with its `id` (`saveWithId`) and what `complete` adds. With what `limits` leave the
/// entities.
fn export_blocks(
    host: &dyn Host,
    level: LevelRef,
    (min, max): ([i32; 3], [i32; 3]),
    limits: &'static Limits,
    keep: impl Fn(&PaletteState) -> bool,
    complete: impl Fn([i32; 3], &mut Compound),
    walk: impl FnOnce(&mut AddBlock<'_>) -> Result<(), OverLimit>,
) -> Option<(Structure, DataLeft)> {
    let [Some(x), Some(y), Some(z)] =
        [0, 1, 2].map(|i| max[i].checked_sub(min[i]).and_then(|d| d.checked_add(1)))
    else {
        return None;
    };
    let facts = host.block_states();
    let mut capture = Capture::new(limits);
    let mut invalid = false;
    walk(&mut |at, state| {
        capture.add([0, 1, 2].map(|i| at[i] - min[i]), state, || {
            let text = host.block_state_string(state)?;
            let (name, props) = states::split(&text);
            let class = if saves_data(host, state) {
                Class::WithEntity
            } else if facts.is_solid_render(state) == Some(true) {
                Class::Full
            } else {
                Class::Special
            };
            let props = props
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
            let saved = PaletteState::new(name.to_owned(), props);
            invalid |= saved.is_none();
            Some((saved?, class))
        })
    })
    .ok()?;
    if invalid {
        return None;
    }
    let mut structure = capture.finish([x, y, z]);
    let keeps: Vec<bool> = structure.palette.iter().map(keep).collect();
    let mut left = DataLeft::new(limits);
    for b in &mut structure.blocks {
        let at = [0, 1, 2].map(|i| b.pos[i] + min[i]);
        let Some(be) = host.block_entity(level, at) else {
            continue;
        };
        let (Some(mut data), Some(kind)) = (be.data(host), be.kind(host).and_then(|k| k.id(host)))
        else {
            continue;
        };
        data.insert("id".into(), Tag::String(kind.into()));
        complete(at, &mut data);
        let data = body::to_engine(&Tag::Compound(data));
        left.block(&data, keeps[b.state]).ok()?;
        b.nbt = Some(data);
    }
    Some((structure, left))
}

/// Adds an entity to the capture; none when that passes a limit.
fn add_entity(
    structure: &mut Structure,
    left: &mut DataLeft,
    min: [i32; 3],
    kind: &str,
    at: [f64; 3],
    mut nbt: Compound,
) -> Option<()> {
    nbt.insert("id".into(), Tag::String(kind.into()));
    if let Some(entity) = entity_info(min, kind, at, nbt) {
        left.entity(&entity, structure.entities.len()).ok()?;
        structure.entities.push(entity);
    }
    Some(())
}

/// The entities `StructureTemplate.fillEntityList` takes from the box: all but players and
/// passengers (`Entity.save` writes none for a passenger), with their type and position. Glue is
/// saved by `clamp_glue_boxes`.
fn box_entities(
    host: &dyn Host,
    level: LevelRef,
    min: [i32; 3],
    max: [i32; 3],
) -> Vec<(EntityRef, String, [f64; 3])> {
    let lo = min.map(f64::from);
    let hi = max.map(|v| f64::from(v) + 1.0);
    level
        .entities_in(host, lo, hi)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|e| {
            let kind = e.kind(host).map(|k| k.name(host))?;
            if matches!(&*kind, "minecraft:player" | sch::SUPER_GLUE)
                || e.is_passenger(host) == Some(true)
            {
                return None;
            }
            Some((e, kind, e.position(host)?))
        })
        .collect()
}

/// `StructureTemplate.fillEntityList`'s entry for an entity: at its offset from the box's
/// corner, its block a painting's own (`getPos`) else the one it stands in.
fn entity_info(min: [i32; 3], kind: &str, at: [f64; 3], nbt: Compound) -> Option<sch::EntityInfo> {
    let pos = [0, 1, 2].map(|i| at[i] - f64::from(min[i]));
    let tile = ints(nbt.get(&"block_pos".into()));
    let block_pos = if kind == "minecraft:painting" && tile.len() == 3 {
        let [Some(x), Some(y), Some(z)] = [0, 1, 2].map(|i| tile[i].checked_sub(min[i])) else {
            return None;
        };
        [x, y, z]
    } else {
        pos.map(|v| v.floor() as i32)
    };
    Some(sch::EntityInfo {
        pos,
        block_pos,
        nbt: body::to_engine(&Tag::Compound(nbt)),
    })
}

/// A text component as its NBT is written (`text`, a colour, children).
fn text_tag(text: &str, color: Option<&str>, extra: Vec<Tag>) -> Tag {
    let mut c = Compound::new();
    c.insert("text".into(), Tag::String(text.into()));
    if let Some(color) = color {
        c.insert("color".into(), Tag::String(color.into()));
    }
    if !extra.is_empty() {
        c.insert("extra".into(), Tag::List(extra));
    }
    Tag::Compound(c)
}

/// An item's name key (`getDescriptionId`).
fn description_id(host: &dyn Host, item: &str) -> String {
    let named = packages::body::new_stack(host, item, 1).and_then(|s| host.hover_name(&s).ok());
    match named.map(|name| name.content.clone()) {
        Some(crate::platform::text::TextContent::Translatable { key, .. }) => key.to_string(),
        _ => super::display::item_name(item),
    }
}

const NOT_LOADED: &str = "create.materialChecklist.blocksNotLoaded";

/// `MaterialChecklist.entry` for a book: the item's name (hovering shows it) in blue, or green
/// with a tick when done, then the count and the stacks it makes.
fn checklist_entry(host: &dyn Host, item: &str, amount: u32, unfinished: bool) -> Tag {
    let mut name = Compound::new();
    name.insert(
        "translate".into(),
        Tag::String(description_id(host, item).as_str().into()),
    );
    let mut hover = Compound::new();
    hover.insert("action".into(), Tag::String("show_item".into()));
    hover.insert("id".into(), Tag::String(item.into()));
    name.insert("hover_event".into(), Tag::Compound(hover));
    let mut extra = vec![Tag::Compound(name)];
    if !unfinished {
        extra.push(text_tag(" \u{2714}", None, Vec::new()));
    }
    extra.push(text_tag(
        &format!("\n x{amount}"),
        Some("black"),
        Vec::new(),
    ));
    extra.push(text_tag(
        &format!(" | {}\u{25A4} +{}\n", amount / 64, amount % 64),
        Some("gray"),
        Vec::new(),
    ));
    text_tag(
        "",
        Some(if unfinished { "blue" } else { "dark_green" }),
        extra,
    )
}

/// `new ItemStack(item).getMaxDamage()`.
fn max_damage(host: &dyn Host, item: &str) -> u32 {
    packages::body::item_key(host, item)
        .and_then(|key| host.max_damage(key))
        .unwrap_or(0)
}

/// `MaterialChecklist.createWrittenBook`: five entries a page, the missing ones first, each
/// page ending in a blue (or green) ">>>" when another follows.
fn checklist_book(host: &dyn Host, c: &cn::Checklist) -> Option<ItemStack> {
    const PER_PAGE: usize = 5;
    let mut pages: Vec<Tag> = Vec::new();
    if c.not_loaded {
        let mut t = Compound::new();
        t.insert("translate".into(), Tag::String(NOT_LOADED.into()));
        pages.push(text_tag("\n\u{a7}c", None, vec![Tag::Compound(t)]));
    }
    // Sorted by the English name (the server has no other: `display::item_name`).
    let name = super::display::item_name;
    let (missing, done) = c.entries(name, |item| max_damage(host, item));
    let mut page: Vec<Tag> = Vec::new();
    let mut written = 0;
    for (list, unfinished, more) in [(&missing, true, "blue"), (&done, false, "dark_green")] {
        for (item, n) in list {
            if written == PER_PAGE {
                written = 0;
                page.push(text_tag("\n >>>", Some(more), Vec::new()));
                pages.push(text_tag("", None, std::mem::take(&mut page)));
            }
            written += 1;
            page.push(checklist_entry(host, item, *n, unfinished));
        }
    }
    pages.push(text_tag("", None, page));
    let raw = |t: Tag| {
        let mut c = Compound::new();
        c.insert("raw".into(), t);
        Tag::Compound(c)
    };
    let mut content = Compound::new();
    content.insert(
        "title".into(),
        raw(Tag::String("\u{a7}9Material Checklist".into())),
    );
    content.insert("author".into(), Tag::String("Schematicannon".into()));
    content.insert("generation".into(), Tag::Int(0));
    content.insert(
        "pages".into(),
        Tag::List(pages.into_iter().map(raw).collect()),
    );
    content.insert("resolved".into(), Tag::Byte(1));
    let mut book = packages::body::new_stack(host, "minecraft:written_book", 1)?;
    let mut patch = Compound::new();
    patch.insert(
        "minecraft:written_book_content".into(),
        Tag::Compound(content),
    );
    patch.insert("minecraft:custom_name".into(), checklist_name(Some("blue")));
    book.apply_components(&patch).ok()?;
    Some(book)
}

/// `CreateLang.translateDirect("materialChecklist")`, not italic.
fn checklist_name(color: Option<&str>) -> Tag {
    let mut c = Compound::new();
    c.insert(
        "translate".into(),
        Tag::String("create.materialChecklist".into()),
    );
    if let Some(color) = color {
        c.insert("color".into(), Tag::String(color.into()));
    }
    c.insert("italic".into(), Tag::Byte(0));
    Tag::Compound(c)
}

/// `MaterialChecklist.createWrittenClipboard`: seven entries a page, each beside its item; the
/// done ones ticked.
fn checklist_clipboard(host: &dyn Host, c: &cn::Checklist) -> Option<ItemStack> {
    use create_engine::clipboard::{Content, Entry, Kind};
    const PER_PAGE: usize = 7;
    // Sorted by the English name (the server has no other: `display::item_name`).
    let name = super::display::item_name;
    // Each reader's game names the item (`Component.translatable`).
    let shown = |item: &str| {
        let key = description_id(host, item);
        create_engine::display::name(&key, &name(item))
    };
    let mut pages = Vec::new();
    let mut page = Vec::new();
    if c.not_loaded {
        page.push(Entry {
            checked: false,
            text: super::display::with_names(host, |l| l.get(NOT_LOADED)),
            icon: None,
            came: None,
        });
    }
    let (missing, done) = c.entries(name, |item| max_damage(host, item));
    let mut written = 0;
    for (list, finished) in [(&missing, false), (&done, true)] {
        for (item, n) in list {
            if written == PER_PAGE {
                written = 0;
                page.push(Entry {
                    checked: finished,
                    text: ">>>".into(),
                    icon: None,
                    came: None,
                });
                pages.push(std::mem::take(&mut page));
            }
            written += 1;
            page.push(Entry {
                checked: finished,
                text: format!("{}\n x{n} | {}\u{25A4} +{}", shown(item), n / 64, n % 64),
                icon: Some((item.clone(), if finished { 0 } else { *n as i32 })),
                came: None,
            });
        }
    }
    pages.push(page);
    let clip = packages::body::new_stack(host, "create:clipboard", 1)?;
    let content = Content {
        kind: Kind::Written,
        pages,
        read_only: true,
        previously_opened_page: 0,
    };
    let mut clip = super::display::clipboard::with_content(&clip, Some(&content));
    let mut patch = Compound::new();
    patch.insert("minecraft:custom_name".into(), checklist_name(None));
    clip.apply_components(&patch).ok()?;
    Some(clip)
}

/// The stack in the player's selected slot, and that slot.
fn held(lv: &ServerLevel<'_>, player: PlayerRef) -> Option<(u32, ItemStack)> {
    let slot = u32::try_from(player.selected_slot(&*lv.host)?).ok()?;
    let stack = player
        .inventory_slots(&*lv.host)?
        .into_iter()
        .find(|(s, _)| *s == slot)?
        .1;
    Some((slot, stack))
}

/// `ServerSchematicLoader.handleInstantSchematic`: the instant conversion the client asks for
/// after saving locally. It requires the player's real selected quill and produces the receipt
/// item in that same slot after publication.
fn save_quill(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    a: [i32; 3],
    b: [i32; 3],
    file: &str,
) -> QuillSave {
    let host: &dyn Host = &*lv.host;
    let Some(owner) = player.name(host).map(str::to_owned) else {
        return QuillSave::Failed;
    };
    let selected = held(lv, player)
        .filter(|(_, stack)| item_is(host, stack, QUILL))
        .map(|(slot, _)| slot);
    let Some(mut item) = packages::body::new_stack(host, SCHEMATIC, 1) else {
        return QuillSave::Failed;
    };
    let instance = host.instance_dir();
    let level = RefCell::new(&mut *lv);
    let keep = |p: &PaletteState| keeps_data(&*level.borrow().host, p);
    let capture = || export(&mut level.borrow_mut(), a, b, &Limits::UPLOAD);
    let receipt = match body::capture_to_upload(&instance, &owner, file, selected, keep, capture) {
        Ok(Some(receipt)) => receipt,
        Ok(None) => return QuillSave::NotHeld,
        Err(body::UploadError::TooLarge(size)) => return QuillSave::TooLarge(size),
        Err(body::UploadError::Io(e)) => {
            crate::create_log!("[create] An error occurred while saving schematic [{file}]: {e}");
            return QuillSave::Failed;
        }
    };
    let file = receipt.file;
    body::set_schematic_data(
        &mut item,
        &SchematicData::written(&file, &owner, receipt.size),
    );
    if player
        .set_inventory_slot(&mut *lv.host, receipt.slot, Some(item))
        .is_err()
    {
        crate::create_log!("[create] {file} could not be written to the held schematic");
    }
    QuillSave::Saved
}

enum QuillSave {
    Saved,
    Failed,
    /// The main hand holds no quill: `handleInstantSchematic` returns without a word.
    NotHeld,
    /// The file's size, over Create's limit.
    TooLarge(u64),
}

/// Operator export is independent of the quill packet. Keep the ordinary root export available
/// to the command and to manually supplied files; an instant command asks as the quill's packet does.
fn debug_save(
    lv: &mut ServerLevel<'_>,
    player: Option<PlayerRef>,
    a: [i32; 3],
    b: [i32; 3],
    name: &str,
    instant: bool,
) -> Vec<String> {
    if instant {
        return vec![match player {
            Some(player) if quill::ask(lv, player, a, b, name.to_owned()) => {
                "Converting the held schematic and quill".into()
            }
            _ => "Needs a player near the box with a schematic and quill in the main hand".into(),
        }];
    }
    let Some(bytes) =
        export(lv, a, b, &Limits::FILE).and_then(|structure| body::encode_structure(&structure))
    else {
        return vec!["Failed to encode schematic".into()];
    };
    match body::write_export(&lv.host.instance_dir(), name, &bytes) {
        Ok(file) => vec![format!("Saved as {file}")],
        Err(e) => {
            crate::create_log!("[create] An error occurred while saving schematic [{name}]: {e}");
            vec!["Failed to save schematic, check logs for details".into()]
        }
    }
}

/// The held schematic deployed (`DeployTool.handleRightClick`, then `SchematicSyncPacket`):
/// deployed at `anchor`, turned and mirrored as given.
fn deploy(
    lv: &mut ServerLevel<'_>,
    player: Option<PlayerRef>,
    file: &str,
    anchor: [i32; 3],
    rotation: Option<&str>,
    mirror: Option<&str>,
) -> String {
    let rotation = match rotation.map(Rotation::parse) {
        None => Rotation::None,
        Some(Some(r)) => r,
        Some(None) => {
            return "rotation: none, clockwise_90, clockwise_180 or counterclockwise_90".into();
        }
    };
    let mirror = match mirror.map(Mirror::parse) {
        None => Mirror::None,
        Some(Some(m)) => m,
        Some(None) => return "mirror: none, left_right or front_back".into(),
    };
    let Some(player) = player else {
        return format!("hold the schematic of {file}");
    };
    let Some((slot, mut stack)) = held(lv, player) else {
        return format!("hold the schematic of {file}");
    };
    let mut data = body::schematic_data(&stack);
    if !is_schematic(&*lv.host, &stack) || data.file.as_deref() != Some(file) {
        return format!("hold the schematic of {file}");
    }
    data.deployed = Some(true);
    data.anchor = Some(anchor);
    data.rotation = rotation;
    data.mirror = mirror;
    body::set_schematic_data(&mut stack, &data);
    if player
        .set_inventory_slot(&mut *lv.host, slot, Some(stack))
        .is_err()
    {
        return format!("could not write the deployed schematic of {file} back to the held slot");
    }
    format!(
        "deployed {file} at {} {} {} {} {}",
        anchor[0],
        anchor[1],
        anchor[2],
        rotation.name(),
        mirror.name()
    )
}

/// The player's stack in inventory slot `slot`, if it is a schematic.
fn schematic_in(lv: &ServerLevel<'_>, player: PlayerRef, slot: u32) -> Option<ItemStack> {
    let stack = player
        .inventory_slots(&*lv.host)?
        .into_iter()
        .find(|(s, _)| *s == slot)?
        .1;
    is_schematic(&*lv.host, &stack).then_some(stack)
}

/// `SchematicSyncPacket.handle`: the schematic in the slot deployed (or not), anchored, turned
/// and mirrored as the client has it. `rest`: slot, deployed, rotation, mirror, anchor.
pub(super) fn synced(host: &mut dyn ServerHost, player: PlayerRef, rest: &[u8]) {
    if rest.len() < 16 {
        return;
    }
    let int = |i: usize| {
        let at = 4 + i * 4;
        i32::from_le_bytes([rest[at], rest[at + 1], rest[at + 2], rest[at + 3]])
    };
    let slot = u32::from(rest[0]);
    let Some(dimension) = player.dimension(&*host).map(|d| d.to_string()) else {
        return;
    };
    let Some(lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let Some(mut stack) = schematic_in(&lv, player, slot) else {
        return;
    };
    let mut data = body::schematic_data(&stack);
    data.deployed = Some(rest[1] != 0);
    data.anchor = Some([int(0), int(1), int(2)]);
    data.rotation = Rotation::ALL[usize::from(rest[2]) % 4];
    data.mirror = Mirror::ALL[usize::from(rest[3]) % 3];
    body::set_schematic_data(&mut stack, &data);
    if player
        .set_inventory_slot(&mut *lv.host, slot, Some(stack))
        .is_err()
    {
        crate::create_log!("[create] a synced schematic could not be written to slot {slot}");
    }
}

/// `SchematicPlacePacket.handle`: in creative, the schematic in the slot printed at once, each
/// block the world doesn't have already (and isn't unbreakable there) placed as the cannon
/// places it, air left out unless `creativePrintIncludesAir`, then its entities.
pub(super) fn printed(host: &mut dyn ServerHost, player: PlayerRef, rest: &[u8]) {
    let Some(&slot) = rest.first() else {
        return;
    };
    if player.game_mode(&*host) != Some(crate::platform::GameMode::Creative) {
        return;
    }
    let access = Access::for_player(player.can_use_game_master_blocks(&*host));
    let Some(dimension) = player.dimension(&*host).map(|d| d.to_string()) else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let Some(stack) = schematic_in(&lv, player, u32::from(slot)) else {
        return;
    };
    let data = body::schematic_data(&stack);
    if data.anchor.is_none() || data.deployed.is_none() {
        return;
    }
    let Loaded {
        mut printer,
        entries,
        entities,
        errored,
        air,
    } = load(&lv, &data, repeat_of(&*lv.host, &stack), access);
    if let Some(refused) = errored {
        let mut red = crate::platform::text::TextStyle::default();
        red.color = Some("red".to_owned());
        let why =
            crate::platform::Text::literal(format!("The schematic isn't printed. {refused}."));
        let _ = player.tell(&mut *lv.host, why.with_style(red));
        return;
    }
    let mut w = World {
        access,
        lv: &mut lv,
        pos: [0; 3],
        found: None,
        stock: Stock::default(),
        turn: None,
        before: None,
        placed: Vec::new(),
    };
    let rules = config::rules();
    let (longest, air_too) = (rules.max_belt_length, rules.creative_print_includes_air);
    while printer.advance_placed(|i| entries[i as usize].defer) {
        let target = printer.target();
        if printer.stage == cn::Stage::Entities {
            if let Some((_, e)) = entities.get(printer.entity_index as usize) {
                w.place_entity(e);
            }
            continue;
        }
        // `shouldPlaceBlock` with every placement allowed.
        if !w.loaded(target) {
            continue;
        }
        let rel = printer.current;
        let entry = printer.at(rel).map_or(&air, |i| &entries[i as usize]);
        let here = w.spot(target);
        if here.state == entry.state || here.unbreakable {
            continue;
        }
        if let Some(delta) = entry.other {
            let Some(other) = checked_add(target, delta) else {
                continue;
            };
            if w.spot(other).unbreakable {
                continue;
            }
        }
        if entry.air && !air_too {
            continue;
        }
        // What the port's cannon leaves to a block placed with another: a door's upper half, a
        // bed's head, a piston's head, a belt's middle.
        if printer.ignores(rel, entry) {
            continue;
        }
        // No price is asked, as Create asks none.
        if entry.own_stack && !printer.required.contains_key(&rel) {
            bring_up_to_date(&*w.lv.host, &mut printer, rel, entry);
        }
        let (state, belt_to, casings) = cn::launch(&printer, &entries, rel, target, entry, longest);
        match belt_to {
            Some(to) => w.place_belt(target, state, to, &casings),
            None => w.place_data(
                target,
                state,
                printer.requirement(rel, entry).first_stack(),
                printer.block_data(rel, entry).as_ref(),
            ),
        }
    }
}

/// A cannon's options (`ConfigureSchematicannonPacket`) and state.
fn cannon_command(lv: &mut ServerLevel<'_>, pos: [i32; 3], option: &[&str]) -> String {
    let now = now(lv);
    let configure = if option.is_empty() {
        None
    } else {
        match Configure::parse(option) {
            Some(c) => Some(c),
            None => {
                return "options: play, pause, stop, mode <0-3>, skip_missing <bool>, replace_block_entities <bool>".into();
            }
        }
    };
    with(lv.dim, |d| {
        let Some(c) = d.cannons.get_mut(&pos) else {
            return format!("no schematicannon at {} {} {}", pos[0], pos[1], pos[2]);
        };
        if let Some(o) = configure {
            c.configure(now, o);
        }
        let line = describe(c);
        if configure.is_some() {
            d.wake(pos, now);
        }
        line
    })
}

fn describe(c: &Cannon) -> String {
    format!(
        "schematicannon {} {} {}: {} {} fuel={} placed={}/{} target={:?} mode={} skip_missing={} replace_block_entities={} missing={:?} flying={}",
        c.pos[0],
        c.pos[1],
        c.pos[2],
        c.state.name(),
        c.status.name(),
        c.fuel,
        c.blocks_placed,
        c.blocks_to_place,
        c.target(),
        c.options.replace_mode,
        c.options.skip_missing,
        c.options.replace_block_entities,
        c.missing.as_ref().map(|h| &h.item),
        c.flying.len()
    )
}

/// The cannons at positions `here` holds for (`write`: state, status, fuel, options, progress, the
/// barrel's rest, the blocks in flight and where the printer stands): what their block entities
/// keep.
fn save_cannons(
    lv: &ServerLevel<'_>,
    here: impl Fn(&[i32; 3]) -> bool,
    out: &mut super::entity_data::Entities,
) {
    if !present() {
        return;
    }
    let now = now(lv);
    let host: &dyn Host = &*lv.host;
    let state_text = |id: u32| {
        interned(id)
            .and_then(|s| host.block_state_string(s))
            .unwrap_or_else(|| sch::AIR.to_owned())
    };
    let list: Vec<Tag> = with(lv.dim, |d| {
        let mut cannons: Vec<&Cannon> = d.cannons.values().filter(|c| here(&c.pos)).collect();
        cannons.sort_by_key(|c| c.pos);
        cannons
            .into_iter()
            .map(|c| {
                let flying = c
                    .flying
                    .iter()
                    .map(|f| {
                        let left = ticks_left(f.land_at, now);
                        let mut entity = Vec::new();
                        if let Some(e) = &f.entity {
                            entity.push((
                                "Entity",
                                Tag::compound([
                                    ("Nbt", body::to_game(&e.nbt.unpack())),
                                    (
                                        "Pos",
                                        Tag::List(
                                            e.pos
                                                .iter()
                                                .map(|v| Tag::Double(v.to_bits()))
                                                .collect(),
                                        ),
                                    ),
                                    ("Block", Tag::IntArray(e.block_pos.to_vec())),
                                    ("Rotation", Tag::String(e.rotation.name().into())),
                                    ("Mirror", Tag::String(e.mirror.name().into())),
                                ]),
                            ));
                        }
                        Tag::compound(
                            entity
                                .into_iter()
                                .chain([
                                    (
                                        "Target",
                                        Tag::IntArray(vec![
                                            f.target[0],
                                            f.target[1],
                                            f.target[2],
                                            left,
                                            i32::try_from(f.total).unwrap_or(i32::MAX),
                                        ]),
                                    ),
                                    (
                                        "BlockState",
                                        Tag::String(state_text(f.state).as_str().into()),
                                    ),
                                    (
                                        "BeltTo",
                                        Tag::IntArray(f.belt_to.map_or(Vec::new(), |t| t.to_vec())),
                                    ),
                                    (
                                        "Casing",
                                        Tag::IntArray(
                                            f.casings.iter().map(|c| i32::from(*c)).collect(),
                                        ),
                                    ),
                                ])
                                .chain(f.stack.iter().map(|(id, count)| {
                                    (
                                        "Stack",
                                        Tag::compound([
                                            ("id", Tag::String(id.as_str().into())),
                                            ("count", Tag::Long(i64::from(*count))),
                                        ]),
                                    )
                                }))
                                .chain(f.data.iter().map(|d| ("Data", body::to_game(&d.unpack())))),
                        )
                    })
                    .collect();
                // Fuel, the options, progress and the barrel's resting yaw.
                let nums = vec![
                    c.fuel,
                    i32::from(c.options.replace_mode),
                    i32::from(c.options.skip_missing),
                    i32::from(c.options.replace_block_entities),
                    c.blocks_placed,
                    c.blocks_to_place,
                    c.default_yaw.to_bits() as i32,
                ];
                let mut e = vec![
                    ("Pos", Tag::IntArray(c.pos.to_vec())),
                    ("Nums", Tag::IntArray(nums)),
                    ("State", Tag::String(c.state.name().into())),
                    ("Status", Tag::String(c.status.name().into())),
                    ("FlyingBlocks", Tag::List(flying)),
                ];
                if let Some(m) = &c.missing {
                    e.push((MISSING, missing_tag(m)));
                }
                if let Some(p) = c.place() {
                    e.push((PRINTER, place_tag(&p)));
                }
                Tag::compound(e)
            })
            .collect()
    });
    let lists = Compound::from([("cannons".into(), Tag::List(list))]);
    super::entity_data::split(&lists, "Pos", &SAVED, out);
}

/// `SchematicPrinter.write`, without the deferred blocks: they follow from the rest and the file.
fn place_tag(p: &cn::Place) -> Tag {
    Tag::compound([
        ("Anchor", Tag::IntArray(p.anchor.to_vec())),
        ("CurrentPos", Tag::IntArray(p.current.to_vec())),
        ("PrintStage", Tag::String(p.stage.name().into())),
        ("EntityProgress", Tag::Int(p.entity_index)),
        ("Print", Tag::Long(p.print as i64)),
        ("NotLoaded", Tag::Int(i32::from(p.not_loaded))),
    ])
}

/// [`place_tag`] read; older versions saved none.
fn place_of(tag: Option<&Tag>) -> Option<cn::Place> {
    let Tag::Compound(c) = tag? else { return None };
    let at = |key: &str| <[i32; 3]>::try_from(ints(c.get(&key.into()))).ok();
    let stage = text(c.get(&"PrintStage".into()));
    Some(cn::Place {
        anchor: at("Anchor")?,
        current: at("CurrentPos")?,
        stage: (cn::Stage::ALL.into_iter()).find(|s| s.name() == stage)?,
        entity_index: match c.get(&"EntityProgress".into()) {
            Some(Tag::Int(i)) => *i,
            _ => return None,
        },
        print: match c.get(&"Print".into()) {
            Some(Tag::Long(v)) => *v as u64,
            _ => return None,
        },
        not_loaded: c.get(&"NotLoaded".into()) == Some(&Tag::Int(1)),
    })
}

/// Cannons back, ticked at once (`read`; the schematic in slot 0 loads again, the cannon paused,
/// and ready if it waited for nothing): from an older version's column data, or one block entity's.
fn chunk_load(lv: &ServerLevel<'_>, data: &Compound) {
    let Some(Tag::List(list)) = data.get(&"cannons".into()) else {
        return;
    };
    let now = now(lv);
    let host: &dyn Host = &*lv.host;
    let cannons: Vec<Cannon> = list
        .iter()
        .filter_map(|t| {
            let Tag::Compound(c) = t else { return None };
            let p = ints(c.get(&"Pos".into()));
            let pos = [*p.first()?, *p.get(1)?, *p.get(2)?];
            let mut cannon = cannon_from_nums(pos, &ints(c.get(&"Nums".into())));
            let state = text(c.get(&"State".into()));
            cannon.state = cn::State::ALL
                .into_iter()
                .find(|s| s.name() == state)
                .unwrap_or_default();
            cannon.status = cn::Status::parse(&text(c.get(&"Status".into()))).unwrap_or_default();
            cannon.missing = missing_of(c.get(&MISSING.into()));
            cannon.place = place_of(c.get(&PRINTER.into()));
            cannon.only_play = true;
            if let Some(Tag::List(f)) = c.get(&"FlyingBlocks".into()) {
                for t in f {
                    let Tag::Compound(f) = t else { continue };
                    let t = ints(f.get(&"Target".into()));
                    // A launched entity (`ForEntity`): its data and where it lands.
                    let entity = match f.get(&"Entity".into()) {
                        Some(Tag::Compound(e)) => {
                            let pos = match e.get(&"Pos".into()) {
                                Some(Tag::List(l)) if l.len() == 3 => {
                                    let d = |t: &Tag| match t {
                                        Tag::Double(v) => finite_f64(f64::from_bits(*v)),
                                        _ => 0.0,
                                    };
                                    [d(&l[0]), d(&l[1]), d(&l[2])]
                                }
                                _ => [0.0; 3],
                            };
                            let b = ints(e.get(&"Block".into()));
                            e.get(&"Nbt".into()).map(|n| {
                                Box::new(cn::PlacedEntity {
                                    nbt: Packed::new(&body::to_engine(n)),
                                    pos,
                                    block_pos: [
                                        b.first().copied().unwrap_or(0),
                                        b.get(1).copied().unwrap_or(0),
                                        b.get(2).copied().unwrap_or(0),
                                    ],
                                    rotation: Rotation::parse(&text(e.get(&"Rotation".into())))
                                        .unwrap_or_default(),
                                    mirror: Mirror::parse(&text(e.get(&"Mirror".into())))
                                        .unwrap_or_default(),
                                })
                            })
                        }
                        _ => None,
                    };
                    let state = match host.block_state_id(&text(f.get(&"BlockState".into()))) {
                        Some(s) => intern(s),
                        None if entity.is_some() => 0,
                        None => continue,
                    };
                    if t.len() != 5 {
                        continue;
                    }
                    let to = ints(f.get(&"BeltTo".into()));
                    let stack = f.get(&"Stack".into()).and_then(|tag| {
                        let Tag::Compound(stack) = tag else {
                            return None;
                        };
                        let (Some(Tag::String(id)), Some(Tag::Long(count))) =
                            (stack.get(&"id".into()), stack.get(&"count".into()))
                        else {
                            return None;
                        };
                        let count = u32::try_from(*count).ok()?;
                        (count > 0).then(|| (id.to_string_lossy(), count))
                    });
                    cannon.flying.push(cn::Flying {
                        target: [t[0], t[1], t[2]],
                        state,
                        belt_to: (to.len() == 3).then(|| [to[0], to[1], to[2]]),
                        casings: ints(f.get(&"Casing".into()))
                            .iter()
                            .map(|c| (*c).clamp(0, 2) as u8)
                            .collect(),
                        stack,
                        data: (f.get(&"Data".into())).map(|d| Packed::new(&body::to_engine(d))),
                        entity,
                        total: u32::try_from(t[4].max(0)).unwrap_or(0),
                        land_at: lands_at(now, t[3]),
                    });
                }
            }
            cannon.last = now;
            Some(cannon)
        })
        .collect();
    with(lv.dim, |d| {
        for c in cannons {
            let pos = c.pos;
            d.cannons.insert(pos, c);
            d.sent.remove(&pos);
            d.wake(pos, now);
        }
    });
}

/// The cannon at `pos` read data without what it saves (`read`): it stands as a new one does, but
/// the blocks in flight and the printer stay.
fn emptied(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    let now = now(lv);
    with(lv.dim, |d| {
        let Some(was) = d.cannons.remove(&pos) else {
            return;
        };
        let mut cannon = Cannon::new(pos, Options::default());
        cannon.place = was.place();
        cannon.flying = was.flying;
        cannon.only_play = true;
        cannon.last = now;
        d.cannons.insert(pos, cannon);
        d.sent.remove(&pos);
        d.wake(pos, now);
    });
}

/// A paused cannon with fuel, options of its own and a block in flight, for tests.
#[cfg(test)]
pub(super) fn fill_cannon(pos: [i32; 3]) {
    let mut c = cannon_from_nums(pos, &[77, 1, 1, 1, 12, 30, 0]);
    c.state = cn::State::Paused;
    c.status = cn::Status::Paused;
    c.missing = Some(cn::Held::any("minecraft:dirt", 1));
    c.flying.push(cn::Flying {
        target: [40, 70, 40],
        state: 0,
        belt_to: None,
        casings: Vec::new(),
        stack: Some(("minecraft:stone".into(), 1)),
        data: None,
        entity: None,
        total: 90,
        land_at: 60,
    });
    c.place = Some(cn::Place {
        anchor: [39, 70, 40],
        current: [1, 0, 0],
        stage: cn::Stage::Blocks,
        entity_index: -1,
        print: 5,
        not_loaded: false,
    });
    with(0, |d| d.cannons.insert(pos, c));
}

/// A paused cannon with `n` options of its own, for tests.
#[cfg(test)]
pub(super) fn load_cannon(pos: [i32; 3], n: i32) {
    let mut c = cannon_from_nums(pos, &[70 + n, 1, 1, 1, 0, 0, 0]);
    c.state = cn::State::Paused;
    with(0, |d| d.cannons.insert(pos, c));
}

#[cfg(test)]
pub(super) fn cannon_text(
    s: &mut crate::glue::trains::test_server::TestServer,
    pos: [i32; 3],
) -> Option<String> {
    let mut saved = super::entity_data::Entities::new();
    save_cannons(&s.level(), |p| *p == pos, &mut saved);
    saved.remove(&pos).map(|c| format!("{c:?}"))
}

#[cfg(test)]
mod menu_tests {
    use super::*;

    #[test]
    fn only_the_cannon_s_own_menu_has_buttons() {
        assert!(cannon_action(CANNON_MENU, Some(CANNON_MENU), screens::CONFIRM).is_some());
        for (menu, block) in [
            (TABLE_MENU, Some(TABLE_MENU)),
            (CANNON_MENU, Some(TABLE_MENU)),
            (CANNON_MENU, None),
        ] {
            assert_eq!(cannon_action(menu, block, screens::CONFIRM), None);
        }
    }

    #[test]
    fn quick_move_accepts_changed_and_unchanged_writes_and_refuses_only_errors() {
        for accepted in [Ok::<bool, ()>(true), Ok(false)] {
            let mut written = None;
            let moved = quick_move_slot(10, 3, 4, Some, |dest| {
                written = Some(dest);
                accepted
            });
            assert_eq!(moved, Some(Some(6)));
            assert_eq!(written, Some(7));

            let mut made = Vec::new();
            let moved = quick_move_slot(
                4,
                3,
                10,
                |count| {
                    made.push(count);
                    Some(count)
                },
                |_| accepted,
            );
            assert_eq!(moved, Some(None));
            assert_eq!(made, [7]);
        }
        let mut written = false;
        let moved = quick_move_slot(10, 3, 4, Some, |_| {
            written = true;
            Err::<bool, ()>(())
        });
        assert_eq!(moved, None);
        assert!(written);
    }

    #[test]
    fn quick_move_builds_every_count_before_writing() {
        // The destination count cannot be built: no write, so no clear and no debit.
        let mut written = false;
        let moved = quick_move_slot(
            10,
            3,
            4,
            |count| (count != 7).then_some(count),
            |_| {
                written = true;
                Ok::<bool, ()>(true)
            },
        );
        assert_eq!(moved, None);
        assert!(!written);

        // The positive remainder cannot be built: the destination is not touched either.
        let moved = quick_move_slot(
            10,
            3,
            4,
            |count| (count != 6).then_some(count),
            |_| {
                written = true;
                Ok::<bool, ()>(true)
            },
        );
        assert_eq!(moved, None);
        assert!(!written);
    }
}

#[cfg(test)]
mod hardening_tests {
    use super::*;
    use crate::glue::world::{with_test_world, with_world};
    use crate::platform::testing::FakeHost;

    #[test]
    fn an_exported_entity_sits_at_its_offset_from_the_boxs_corner() {
        let nbt = |tile: Option<[i32; 3]>| {
            let mut c = Compound::new();
            if let Some(t) = tile {
                c.insert("block_pos".into(), Tag::IntArray(t.to_vec()));
            }
            c
        };
        let stand = entity_info(
            [10, 64, -5],
            "minecraft:armor_stand",
            [12.5, 65.0, -3.5],
            nbt(None),
        )
        .unwrap();
        assert_eq!(stand.pos, [2.5, 1.0, 1.5]);
        assert_eq!(stand.block_pos, [2, 1, 1]);
        let painting = entity_info(
            [10, 64, -5],
            "minecraft:painting",
            [12.0, 66.0, -4.5],
            nbt(Some([11, 66, -5])),
        )
        .unwrap();
        assert_eq!(painting.block_pos, [1, 2, 0]);
    }

    #[test]
    fn aim_data_decodes_only_its_five_numbers_and_a_finite_yaw() {
        let yaw = 135.0f32.to_bits() as i32;
        assert_eq!(decode_aim(&[1, 4, -5, 6, yaw]), (Some([4, -5, 6]), 135.0));
        assert_eq!(decode_aim(&[0, 4, -5, 6, yaw]), (None, 135.0));
        let nan = f32::NAN.to_bits() as i32;
        assert_eq!(decode_aim(&[1, 0, 0, 0, nan]), (Some([0, 0, 0]), 0.0));
        let inf = f32::INFINITY.to_bits() as i32;
        assert_eq!(decode_aim(&[0, 0, 0, 0, inf]), (None, 0.0));
        assert_eq!(decode_aim(&[1, 2, 3, 4]), (None, 0.0));
        assert_eq!(decode_aim(&[]), (None, 0.0));
    }

    #[test]
    fn a_saved_cannon_never_has_negative_counts_or_a_non_finite_yaw() {
        let nan = f32::NAN.to_bits() as i32;
        let c = cannon_from_nums([1, 2, 3], &[i32::MIN, 9, 1, 1, -7, i32::MIN + 1, nan]);
        assert_eq!(c.pos, [1, 2, 3]);
        assert_eq!((c.fuel, c.blocks_placed, c.blocks_to_place), (0, 0, 0));
        assert_eq!(c.default_yaw, 0.0);
        assert_eq!(c.options.replace_mode, 3);
        assert!(c.options.skip_missing && c.options.replace_block_entities);

        let yaw = (-45.0f32).to_bits() as i32;
        let c = cannon_from_nums([0; 3], &[400, -1, 0, 0, 12, i32::MAX, yaw]);
        assert_eq!(
            (c.fuel, c.blocks_placed, c.blocks_to_place),
            (400, 12, i32::MAX)
        );
        assert_eq!(c.default_yaw, -45.0);
        assert_eq!(c.options.replace_mode, 0);

        let c = cannon_from_nums([0; 3], &[]);
        assert_eq!((c.fuel, c.blocks_placed, c.blocks_to_place), (0, 0, 0));
        assert_eq!(c.default_yaw, 0.0);
    }

    /// `applyImplicitComponents`: the options a mined cannon's drop keeps (its loot table), else
    /// the ones of a fresh item.
    #[test]
    fn a_cannon_s_item_keeps_its_options() {
        use crate::glue::trains::test_server::TestServer;
        let (s, _) = TestServer::with_carts(&[], |_| {});
        let mut stack = s.stack("minecraft:stone", 1);
        assert_eq!(item_options(&stack), Options::placed());
        let kept = Compound::from([
            ("replace_mode".into(), Tag::Int(3)),
            ("skip_missing".into(), Tag::Int(0)),
            ("replace_block_entities".into(), Tag::Int(1)),
        ]);
        crate::glue::items::set_custom(&mut stack, &[(OPTIONS_KEY, Some(Tag::Compound(kept)))]);
        assert_eq!(item_options(&stack), Options::saved(3, 0, 1));
    }

    #[test]
    fn flight_ticks_survive_extreme_clocks_and_saved_values() {
        assert_eq!(ticks_left(10, 4), 5);
        assert_eq!(ticks_left(4, 10), 0);
        assert_eq!(ticks_left(u64::MAX, 0), i32::MAX);
        assert_eq!(ticks_left(u64::MAX, u64::MAX), 0);
        assert_eq!(ticks_left(5, u64::MAX), 0);

        assert_eq!(lands_at(100, 7), 108);
        assert_eq!(lands_at(100, -3), 101);
        assert_eq!(lands_at(100, i32::MIN), 101);
        assert_eq!(lands_at(u64::MAX, i32::MAX), u64::MAX);
        assert_eq!(lands_at(u64::MAX - 1, 5), u64::MAX);
        assert_eq!(
            lands_at(0, i32::MAX),
            u64::from(i32::MAX.unsigned_abs()) + 1
        );
    }

    #[test]
    fn a_cannon_s_place_is_saved_and_read() {
        for stage in cn::Stage::ALL {
            let place = cn::Place {
                anchor: [1, -2, 3],
                current: [-4, 5, 6],
                stage,
                entity_index: -1,
                print: u64::MAX - 7,
                not_loaded: stage == cn::Stage::Blocks,
            };
            assert_eq!(place_of(Some(&place_tag(&place))), Some(place));
        }
        assert_eq!(place_of(None), None);
        assert_eq!(place_of(Some(&Tag::Int(1))), None);
    }

    #[test]
    fn world_closed_forgets_cannons_events_and_states() {
        let host = FakeHost::new();
        let state = crate::platform::LevelHost::block_state(&host, [0, 0, 0]).unwrap();
        assert_eq!(intern(state), 1);
        with(0, |d| {
            d.cannons
                .insert([0; 3], Cannon::new([0; 3], Options::default()));
        });
        EVENTS.with_borrow_mut(|e| e.push(Event::Wake(0, [0; 3], true)));
        assert!(present());

        Schematics.world_closed();

        assert!(!present());
        assert!(EVENTS.with_borrow(Vec::is_empty));
        assert_eq!(interned(1), None);
    }

    #[test]
    fn a_cannon_whose_block_went_in_its_own_tick_is_not_put_back() {
        use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::hardening_tests::a_cannon_whose_block_went_in_its_own_tick_is_not_put_back",
            || {
                const CANNON: &str = "create:schematicannon";
                let pos = [3, 64, 5];
                let (mut s, world) = TestServer::with_extra_states(&[], &[(CANNON, 0)], |_| {});
                crate::glue::world::with_test_world(world, || {
                    for (block, stays) in [(CANNON, true), (AIR, false)] {
                        s.place(pos, block);
                        load_cannon(pos, 1);
                        with(0, |d| d.wake(pos, 0));
                        level_tick(&mut s.level());
                        with(0, |d| {
                            assert_eq!(d.cannons.contains_key(&pos), stays, "{block}");
                            assert_eq!(d.sent.contains_key(&pos), stays, "{block}");
                            assert!(stays || !d.wake_of.contains_key(&pos));
                        });
                    }
                });
            },
        );
    }

    /// `/data remove` of what a cannon saves: `read` finds no settings, so it has a new one's.
    #[test]
    fn a_cannon_whose_data_was_taken_stands_as_a_new_one() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::hardening_tests::a_cannon_whose_data_was_taken_stands_as_a_new_one",
            || {
                const CANNON: &str = "create:schematicannon";
                let pos = [3, 64, 5];
                let (mut s, world) = TestServer::with_extra_states(&[], &[(CANNON, 0)], |_| {});
                crate::glue::world::with_test_world(world, || {
                    s.place(pos, CANNON);
                    fill_cannon(pos);
                    let none = Compound::new();
                    Schematics.load_entity(&mut s.level(), pos, Block::Schematicannon, &none);
                    with(0, |d| {
                        let c = &d.cannons[&pos];
                        let new = Cannon::new(pos, Options::default());
                        assert_eq!((c.state, c.fuel), (new.state, 0));
                        assert_eq!(c.options, new.options);
                        assert!(c.missing.is_none() && c.blocks_placed == 0);
                        // Create's `read` leaves these when the data has none.
                        assert!(c.flying.len() == 1 && c.place.is_some());
                    });
                });
            },
        );
    }

    /// An addon's edge point that is no point now isn't on the railway, and what a schematic saves
    /// and a client prints of it says which way its pick points all the same: along its track, or
    /// the way a structure turned it.
    #[test]
    fn an_addon_edge_point_that_is_off_is_saved_with_the_way_it_points() {
        use crate::api::trains::points::register_point;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use create_engine::track::TrackShape;
        use std::sync::OnceLock;
        const POINT: &str = "mymod:penalty_anchor";
        static KIND: OnceLock<crate::platform::BlockEntityTypeKey> = OnceLock::new();
        fn setup(r: &mut dyn crate::platform::Registrar) {
            r.block_key(POINT);
            let kind = r.block_entity_type(POINT).blocks(&[POINT]).build();
            let _ = KIND.set(kind);
            register_point(r, POINT, &kind, |_| None).unwrap();
        }
        isolated_assembly(
            "glue::schematics::hardening_tests::an_addon_edge_point_that_is_off_is_saved_with_the_way_it_points",
            || {
                let pos = [4, 64, 4];
                let (mut s, world) = TestServer::with_extra_states(&[], &[(POINT, 0)], setup);
                crate::glue::world::with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    super::super::world::with_world(|w| {
                        for x in 0..20 {
                            let at = create_engine::network::Place {
                                dim: 0,
                                pos: [x, 63, 6],
                            };
                            w.railway.set_track(at, TrackShape::Xo);
                        }
                    });
                    let list = |way: [f64; 3]| {
                        Tag::List(way.iter().map(|v| Tag::Double(v.to_bits())).collect())
                    };
                    let way_in = |data: Option<Tag>| {
                        let Some(Tag::List(way)) = data else {
                            return Vec::new();
                        };
                        let number = |v: &Tag| match v {
                            Tag::Double(v) => f64::from_bits(*v),
                            _ => f64::NAN,
                        };
                        way.iter().map(number).collect()
                    };
                    let up = [0.0, 1.0, 0.0];
                    // Along the track's axis whichever way it looks (`prevDirection`).
                    for (front, turned, way) in [
                        (0, None, [1.0, 0.0, 0.0]),
                        (1, None, [1.0, 0.0, 0.0]),
                        (1, Some(up), up),
                    ] {
                        let mut own = Compound::from([
                            ("TargetTrack".into(), Tag::IntArray(vec![1, -1, 2])),
                            ("TargetDirection".into(), Tag::Byte(front)),
                        ]);
                        if let Some(turned) = turned {
                            own.insert("RotatedAxis".into(), list(turned));
                        }
                        s.with_entity(pos, POINT, *KIND.get().unwrap(), own.clone());
                        let lv = s.level();
                        let sent = saved_data::addon_client_settings(&lv, pos, POINT, 1 << 16);
                        let sent = sent.unwrap();
                        let sent = sent.get(&"PrevAxis".into()).cloned();
                        assert_eq!(way_in(sent), way, "sent");
                        keep_railway(&lv, pos, &mut own);
                        let saved = own.get(&"PrevAxis".into()).cloned();
                        assert_eq!(way_in(saved), way, "saved");
                    }
                });
            },
        );
    }

    #[test]
    fn an_unloaded_column_forgets_what_its_cannons_were_last_given() {
        let (inside, outside) = ([3, 64, 5], [40, 64, 5]);
        with(0, |d| {
            for pos in [inside, outside] {
                d.cannons.insert(pos, Cannon::new(pos, Options::default()));
                d.wake(pos, 1);
                d.sent.insert(pos, (None, None, vec![1, 2], None));
            }
        });

        Schematics.chunk_unload(0, [0, 0]);

        with(0, |d| {
            assert!(!d.cannons.contains_key(&inside));
            assert!(!d.sent.contains_key(&inside));
            assert!(!d.wake_of.contains_key(&inside));
            assert!(d.cannons.contains_key(&outside));
            assert!(d.sent.contains_key(&outside));
        });
    }

    /// `placeSchematicBlock`: `warnOfMovement`, then `loadWithComponents`, whatever the file holds.
    #[test]
    fn a_printed_speed_controller_keeps_its_setting_and_no_kinetic_state() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::hardening_tests::a_printed_speed_controller_keeps_its_setting_and_no_kinetic_state",
            || {
                const CONTROLLER: &str = "create:rotation_speed_controller[axis=x]";
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[(CONTROLLER, 0)],
                    crate::glue::kinetics::register_kinetics,
                );
                let pos = [1, 64, 0];
                s.tag_block("create:safe_nbt", CONTROLLER);
                s.place(pos, CONTROLLER);
                s.set_entity_kind(pos, crate::glue::kinetics::kind().unwrap());
                s.entity_data.insert(pos, Compound::new());
                let state = s.state(CONTROLLER);
                let running = sch::Nbt::compound([
                    ("Speed", sch::Nbt::Float(64f32.to_bits())),
                    ("Source", sch::Nbt::IntArray(vec![0, 64, 0])),
                ]);
                let file = sch::Nbt::compound([
                    ("ScrollValue", sch::Nbt::Int(77)),
                    ("KineticState", sch::Nbt::compound([("0", running)])),
                    ("Theory", sch::Nbt::Float(64f32.to_bits())),
                ]);
                with_test_world(world, || {
                    merge_block_data(&mut s.level(), pos, state, &file);
                    crate::glue::entity_data::load(&mut s.level(), [0, 0], false);
                    let read = with_world(|w| (w.speed(0, pos), w.motor_setting(0, pos)));
                    assert_eq!(read, Some((Some(0.0), Some(77.0))));
                });
                let kept = Compound::from([
                    ("ScrollValue".into(), Tag::Int(77)),
                    (crate::glue::entity_data::MARKER.into(), Tag::Byte(1)),
                ]);
                assert_eq!(s.entity_data[&pos], kept);
            },
        );
    }

    /// A curve laid by hand, saved with its tracks and printed elsewhere, turned and mirrored,
    /// either end first: the first end's copy waits for the other end, whose own copy joins
    /// them (`validateConnections`); each end can be charged the curve's tracks. A file of the
    /// far end alone joins it to a plain track there (#1314).
    #[test]
    fn a_printed_curve_joins_its_tracks_turned_and_mirrored_either_end_first() {
        use crate::glue::trains::saved::{
            curves_of, curves_to_nbt, secondaries_of, secondary_to_nbt,
        };
        use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
        use create_engine::schematic::BlockInfo;
        use create_engine::track_curves::Saved;
        isolated_assembly(
            "glue::schematics::hardening_tests::a_printed_curve_joins_its_tracks_turned_and_mirrored_either_end_first",
            || {
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[],
                    crate::glue::kinetics::register_kinetics,
                );
                let up = [0.0, 1.0, 0.0];
                let laid = Saved {
                    from: [40, 64, 40],
                    to: [48, 64, 48],
                    starts: [[41.0, 64.0, 40.5], [48.5, 64.0, 48.0]],
                    axes: [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
                    normals: [up, up],
                    girder: false,
                    material: create_engine::track::STOCK_MATERIAL.to_owned(),
                };
                let track = |shape: &str| {
                    let props = [("shape", shape), ("turn", "true"), ("waterlogged", "false")];
                    let props = props.map(|(k, v)| (k.to_owned(), v.to_owned()));
                    PaletteState::new("create:track".into(), props.into()).unwrap()
                };
                let curve = body::to_engine(&curves_to_nbt(std::slice::from_ref(&laid)));
                let copy = body::to_engine(&Tag::List(vec![secondary_to_nbt(&laid)]));
                let copy = sch::Nbt::compound([("Connections", copy)]);
                let whole = Structure {
                    data_version: None,
                    size: [9, 1, 9],
                    palette: vec![track("xo"), track("zo")],
                    blocks: vec![
                        BlockInfo {
                            pos: [0, 0, 0],
                            state: 0,
                            nbt: Some(sch::Nbt::compound([("Connections", curve)])),
                        },
                        BlockInfo {
                            pos: [8, 0, 8],
                            state: 1,
                            nbt: None,
                        },
                    ],
                    entities: Vec::new(),
                };
                let anchor = [16, 64, 16];
                let cost = (laid.curve().segments as u32).div_ceil(2);
                // The curve held at its first end alone, as older versions saved it.
                let once = (whole.clone(), "once");
                let mut twice = (whole.clone(), "twice");
                twice.0.blocks[1].nbt = Some(copy);
                let mut alone = (twice.0.clone(), "the far end alone");
                alone.0.blocks.remove(0);
                // A file whose copy isn't the curve its first end draws, which is the one charged.
                let mut other = (twice.0.clone(), "another copy");
                let girder = Saved {
                    girder: true,
                    ..laid.clone()
                };
                let copy = body::to_engine(&Tag::List(vec![secondary_to_nbt(&girder)]));
                other.0.blocks[1].nbt = Some(sch::Nbt::compound([("Connections", copy)]));
                let files = [
                    (once, 0),
                    (twice.clone(), 0),
                    (twice, 1),
                    (alone, 1),
                    (other.clone(), 0),
                    (other, 1),
                ];
                with_test_world(world, || {
                    // A curve too long to lay is left out, drawn or held as a copy.
                    let state = s.state("create:track[shape=xo,turn=true,waterlogged=false]");
                    let mut long = laid.clone();
                    long.to[0] += 2000;
                    long.starts[1][0] += 2000.0;
                    // Two lines that meet nearby, but not once they lie on the grid.
                    let near = Saved {
                        from: [40, 64, 40],
                        to: [40, 64, 60],
                        starts: [[40.2499, 64.0, 40.5], [40.2501, 64.0, 60.5]],
                        axes: [[1.0, 0.0, 0.0], [1.0, 0.0, 1.1e-5]],
                        ..laid.clone()
                    };
                    assert!(near.can_be_laid());
                    let drawn = [laid.clone(), long.clone(), near];
                    let Tag::List(mut list) = curves_to_nbt(&drawn) else {
                        unreachable!()
                    };
                    list.push(secondary_to_nbt(&long.secondary()));
                    let list = body::to_engine(&Tag::List(list));
                    let mut data = sch::Nbt::compound([("Connections", list)]);
                    let still = (Mirror::None, Rotation::None);
                    let lv = s.level();
                    saved_data::adopt(
                        &lv,
                        Block::Track,
                        state,
                        laid.from,
                        still,
                        &mut data,
                        &Cell::new(0),
                    );
                    let kept = data.get("Connections").map(body::to_game);
                    assert_eq!(curves_of(kept.as_ref()), std::slice::from_ref(&laid));
                    assert!(secondaries_of(kept.as_ref()).is_empty());
                    for mirror in Mirror::ALL {
                        for rotation in Rotation::ALL {
                            for ((structure, file), first) in &files {
                                let first = *first;
                                let alone = structure.blocks.len() == 1;
                                let case =
                                    format!("{mirror:?} {rotation:?} {file}, end {first} first");
                                let rels =
                                    [[0; 3], sch::transform([8, 0, 8], mirror, rotation, [0; 3])];
                                let ends = rels.map(|r| saturating_add(anchor, r));
                                with_world(|w| w.dims[0] = Default::default());
                                crate::glue::entity_data::clear();
                                for pos in ends {
                                    s.place(pos, AIR);
                                    let column = [pos[0] >> 4, pos[2] >> 4];
                                    crate::glue::ensure_column_in(&mut s.level(), column);
                                }
                                // `entry`, but for the conduction this game can't tell.
                                let entries: Vec<Entry> = structure
                                    .palette
                                    .iter()
                                    .map(|p| {
                                        let (name, props) =
                                            p.transformed(mirror, rotation).into_parts();
                                        let props: Vec<_> =
                                            props.iter().map(|(k, v)| format!("{k}={v}")).collect();
                                        let state =
                                            s.state(&format!("{name}[{}]", props.join(",")));
                                        let lv = s.level();
                                        let requirement =
                                            Requirement::Items(vec![("create:track".into(), 1)]);
                                        Entry {
                                            state: intern(state),
                                            placed: intern(state),
                                            air: false,
                                            plain_air: false,
                                            conductor: false,
                                            requirement,
                                            ignore: false,
                                            defer: false,
                                            other: None,
                                            belt: None,
                                            safe_nbt: safe_nbt(&*lv.host, state),
                                            own_stack: own_stack(&*lv.host, state),
                                        }
                                    })
                                    .collect();
                                let lv = s.level();
                                let mut copy = structure.clone();
                                let printer = printer_of(
                                    &lv,
                                    &mut copy,
                                    &entries,
                                    anchor,
                                    (mirror, rotation),
                                    &CellData::new(),
                                );
                                // Either end lays the curve, whichever is shot last.
                                let paid = vec![("create:track".to_owned(), cost)];
                                for (i, rel) in rels.iter().enumerate() {
                                    let curves = printer.curves.get(rel);
                                    let costs = curves.into_iter().flatten().map(|c| &c.cost);
                                    let want = if alone && i == 0 { vec![] } else { vec![&paid] };
                                    assert_eq!(costs.collect::<Vec<_>>(), want, "{case}");
                                    assert_eq!(printer.required.get(rel), None, "{case}");
                                }
                                let far = &entries[printer.at(rels[1]).unwrap() as usize];
                                let far = printer.block_data(rels[1], far).unwrap().unpack();
                                let far = far.get("Connections").map(body::to_game);
                                let far = secondaries_of(far.as_ref());
                                assert_eq!(far.len(), 1, "{case}");
                                assert!(!far[0].girder, "{case}");
                                let joined = || {
                                    with_world(|w| {
                                        let c = &w.dims[0].track_curves;
                                        let drawn = c.drawn_from(ends[0]);
                                        (c.connected(ends[1], ends[0]), drawn.first().map(|c| c.to))
                                    })
                                    .unwrap()
                                };
                                if alone {
                                    let quarter = !matches!(
                                        rotation,
                                        Rotation::None | Rotation::Clockwise180
                                    );
                                    let shape = if quarter { "zo" } else { "xo" };
                                    s.place(
                                        ends[0],
                                        &format!(
                                            "create:track[shape={shape},turn=false,waterlogged=false]"
                                        ),
                                    );
                                    s.set_entity_kind(
                                        ends[0],
                                        crate::glue::kinetics::kind().unwrap(),
                                    );
                                }
                                // What the cannon asks the world of the curve at each of its ends.
                                let held = |s: &mut TestServer, want: bool| {
                                    let plain = [
                                        "create:track[shape=xo,turn=false,waterlogged=false]",
                                        "create:track[shape=zo,turn=false,waterlogged=false]",
                                        AIR,
                                    ]
                                    .map(|state| intern(s.state(state)));
                                    for c in printer.curves.values().flatten().map(|c| &c.curve) {
                                        let mut lv = s.level();
                                        let mut w = World {
                                            access: Access::Ordinary,
                                            lv: &mut lv,
                                            pos: [0; 3],
                                            found: None,
                                            stock: Stock::default(),
                                            turn: None,
                                            before: None,
                                            placed: Vec::new(),
                                        };
                                        assert_eq!(w.has_curve(c), want, "{case}");
                                        let mut higher = c.clone();
                                        higher.starts[1][1] += 1.0;
                                        assert!(!w.has_curve(&higher), "{case}");
                                        let along = |a: usize| c.axes[0][a] != 0.0;
                                        assert_eq!(w.takes_curve(plain[0], c.axes[0]), along(0));
                                        assert_eq!(w.takes_curve(plain[1], c.axes[0]), along(2));
                                        assert!(!w.takes_curve(plain[2], c.axes[0]), "{case}");
                                    }
                                };
                                if !alone {
                                    held(&mut s, false);
                                }
                                for (n, i) in [first, 1 - first].into_iter().enumerate() {
                                    if alone && i == 0 {
                                        continue;
                                    }
                                    let (rel, pos) = (rels[i], ends[i]);
                                    let e = &entries[printer.at(rel).unwrap() as usize];
                                    let state = interned(e.state).unwrap();
                                    let name = s.level().host.block_state_string(state).unwrap();
                                    let old = s.level().block(pos);
                                    s.place(pos, &name);
                                    let new = s.level().block(pos);
                                    crate::glue::block_changed(
                                        0,
                                        pos,
                                        old,
                                        new,
                                        crate::glue::server::update_all(),
                                    );
                                    s.set_entity_kind(pos, crate::glue::kinetics::kind().unwrap());
                                    s.entity_data.insert(pos, Compound::new());
                                    let data = printer.block_data(rel, e).unwrap().unpack();
                                    merge_block_data(&mut s.level(), pos, state, &data);
                                    crate::glue::entity_data::load(
                                        &mut s.level(),
                                        [pos[0] >> 4, pos[2] >> 4],
                                        false,
                                    );
                                    let want = if n == 0 && !alone {
                                        (false, None)
                                    } else {
                                        (true, Some(ends[1]))
                                    };
                                    assert_eq!(joined(), want, "{case}: {n} printed");
                                }
                                held(&mut s, true);
                                let lv = s.level();
                                let state = lv.block_state(ends[0]).unwrap();
                                let name = lv.host.block_state_string(state).unwrap();
                                assert!(name.contains("turn=true"), "{case}");
                                // Saved again, by the quill's client: each end has the curve.
                                let had =
                                    with_world(|w| w.dims[0].track_curves.drawn_from(ends[0]));
                                if alone {
                                    // This server's track lost its entity as it was turned.
                                    let kind = crate::glue::kinetics::kind().unwrap();
                                    s.set_entity_kind(ends[0], kind);
                                    s.entity_data.insert(ends[0], Compound::new());
                                }
                                let mut saved = |i: usize| {
                                    let column = [ends[i][0] >> 4, ends[i][2] >> 4];
                                    crate::glue::entity_data::save(&mut s.level(), column);
                                    let (lv, at) = (s.level(), ends[i]);
                                    let block = Block::Track;
                                    let limit = 1 << 20;
                                    let data = saved_data::client_settings(&lv, at, block, limit);
                                    data.unwrap().get(&"Connections".into()).cloned()
                                };
                                let near = saved(0);
                                assert_eq!(Some(curves_of(near.as_ref())), had, "{case}");
                                assert!(secondaries_of(near.as_ref()).is_empty(), "{case}");
                                let far = saved(1);
                                assert!(curves_of(far.as_ref()).is_empty(), "{case}");
                                let far = secondaries_of(far.as_ref()).into_iter();
                                let far: Vec<_> = far.map(Saved::secondary).collect();
                                assert_eq!(Some(far), had, "{case}");
                                // Its own data lists none that its other end draws.
                                let own = crate::glue::entity_data::read_keys(
                                    s.level().level,
                                    ends[1],
                                    Block::Track,
                                    &["Connections"],
                                    1 << 20,
                                );
                                let own = own.unwrap().get(&"Connections".into()).cloned();
                                assert!(secondaries_of(own.as_ref()).is_empty(), "{case}");
                            }
                        }
                    }
                });
            },
        );
    }

    const FUNNEL: &str =
        "create:brass_funnel[extracting=false,facing=north,powered=false,waterlogged=false]";
    const LINK: &str = "create:redstone_link[facing=up,powered=false,receiver=false]";
    const CANNON: &str = "create:schematicannon";
    const LEVER: &str = "create:analog_lever[face=floor,facing=north]";
    const REPEATER: &str =
        "create:pulse_repeater[facing=north,inverted=false,powered=false,powering=false]";
    const PLACARD: &str = "create:placard[face=wall,facing=north,powered=false]";
    const CLIPBOARD: &str = "create:clipboard[face=wall,facing=north,written=true]";
    const TANK: &str = "create:creative_fluid_tank[bottom=true,shape=window,top=true]";
    const BEARING: &str = crate::glue::trains::test_server::BEARING_UP;
    const CHASSIS: &str = crate::glue::trains::test_server::LINEAR_CHASSIS_X;

    const CHUTE: &str = "create:smart_chute[powered=false]";
    const DEPLOYER: &str = "create:deployer[axis_along_first=true,facing=north]";
    const SAW: &str = "create:mechanical_saw[axis_along_first=false,facing=up,flipped=false]";
    const BASIN: &str = "create:basin[facing=down]";
    const PIPE: &str = "create:smart_fluid_pipe[face=floor,facing=north,waterlogged=false]";
    const TUNNEL: &str = "create:brass_tunnel[axis=z,shape=straight]";
    const WATCHER: &str = "create:content_observer[facing=north,powered=false,target=wall]";
    const SWITCH: &str = "create:stockpile_switch[facing=north,level=0,target=wall]";
    const CONTROLS: &str =
        "create:contraption_controls[facing=north,open=false,virtual=false,waterlogged=false]";
    const HATCH: &str = "create:item_hatch[facing=north,open=false,waterlogged=false]";
    const CRATE: &str = "create:creative_crate";
    const RAIL: &str = "create:track_observer[powered=false,waterlogged=false]";
    const ROLLER: &str = crate::glue::trains::test_server::ROLLER;
    const GAUGE: &str =
        "create:factory_gauge[face=floor,facing=north,powered=false,waterlogged=false]";
    const FILTERED: [&str; 13] = [
        CHUTE, DEPLOYER, SAW, BASIN, PIPE, TUNNEL, WATCHER, SWITCH, CONTROLS, HATCH, CRATE, RAIL,
        FUNNEL,
    ];

    /// A Java file's fields of the block of `state`, its filter `filter`, as the port reads them.
    fn filtered(state: &str, filter: Tag, more: &[(&str, Tag)]) -> Compound {
        let mut fields = nbt(more);
        if state == TUNNEL {
            let side = |n| Tag::compound([("Side", Tag::Int(n)), ("Filter", filter.clone())]);
            let south = create_engine::kinetics::Dir::South.index();
            fields.insert("Filters".into(), Tag::List(vec![side(south)]));
        } else {
            fields.insert("Filter".into(), filter);
        }
        java(state, &fields)
    }

    fn written(data: &Compound) -> String {
        format!("{:?}", engine(data))
    }

    fn java(state: &str, fields: &Compound) -> Compound {
        let (name, _) = states::split(state);
        let block = Block::from_name(name.strip_prefix("create:").unwrap()).unwrap();
        let mut data = engine(fields);
        create_engine::schematic_java::adopt(block, &mut data);
        match body::to_game(&data) {
            Tag::Compound(data) => data,
            _ => unreachable!(),
        }
    }

    fn nbt(text: &[(&str, Tag)]) -> Compound {
        text.iter().map(|(k, v)| ((*k).into(), v.clone())).collect()
    }

    fn item(id: &str, count: i32) -> Tag {
        Tag::compound([("id", Tag::String(id.into())), ("count", Tag::Int(count))])
    }

    fn engine(data: &Compound) -> sch::Nbt {
        body::to_engine(&Tag::Compound(data.clone()))
    }

    /// Runs `run` with a print: what the block of a state saves once printed with a file's data.
    fn printing(test: &str, run: impl FnOnce(&mut dyn FnMut(&'static str, &Compound) -> Compound)) {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            &format!("glue::schematics::hardening_tests::{test}"),
            || {
                let placed = [LINK, LEVER, REPEATER, PLACARD, CLIPBOARD, TANK, GAUGE]
                    .into_iter()
                    .chain(FILTERED);
                let placed: Vec<_> = placed.map(|state| (state, 0)).collect();
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &placed,
                    crate::glue::kinetics::register_kinetics,
                );
                for state in [
                    FUNNEL,
                    LINK,
                    LEVER,
                    REPEATER,
                    PLACARD,
                    CLIPBOARD,
                    TANK,
                    BEARING,
                    CHASSIS,
                    "minecraft:stone",
                ] {
                    s.tag_block("create:safe_nbt", state);
                }
                let mut x = 0;
                with_test_world(world, || {
                    run(&mut |name, data| {
                        x += 1;
                        let pos = [x, 64, 0];
                        s.place(pos, name);
                        s.set_entity_kind(pos, crate::glue::kinetics::kind().unwrap());
                        s.entity_data.insert(pos, Compound::new());
                        let state = s.state(name);
                        let mut lv = s.level();
                        merge_block_data(&mut lv, pos, state, &engine(data));
                        let Some(block) = lv.create_block(pos) else {
                            return s.entity_data[&pos].clone();
                        };
                        let chunk = [x >> 4, 0];
                        crate::glue::entity_data::load(&mut lv, chunk, false);
                        let mut out = crate::glue::entity_data::Entities::new();
                        for system in crate::glue::SUBSYSTEMS {
                            system.save_entities(&lv, chunk, &mut out);
                        }
                        let saved = out.remove(&pos).unwrap_or_default();
                        let held = |data| saved_data::held(&*lv.host, block, data);
                        assert_eq!(held(&saved), held(data), "{name} holds what was charged");
                        saved
                    });
                });
            },
        );
    }

    #[test]
    fn printed_blocks_keep_their_settings() {
        printing("printed_blocks_keep_their_settings", |print| {
            let content = Tag::compound([("type", Tag::String("written".into()))]);
            let custom = Tag::compound([("create:clipboard_content", content)]);
            let mut clipboard = item("create:clipboard", 1);
            if let Tag::Compound(c) = &mut clipboard {
                let components = Tag::compound([("minecraft:custom_data", custom)]);
                c.insert("components".into(), components);
            }
            let water = Tag::compound([("FluidName", Tag::String("minecraft:water".into()))]);
            let cases: [(&str, &[(&str, Tag)]); 9] = [
                (
                    FUNNEL,
                    &[
                        ("Filter", item("minecraft:diamond", 1)),
                        ("FilterAmount", Tag::Int(16)),
                        ("UpTo", Tag::Byte(0)),
                        ("TransferCooldown", Tag::Int(5)),
                    ],
                ),
                (
                    LINK,
                    &[
                        ("FrequencyFirst", item("minecraft:diamond", 1)),
                        ("FrequencyLast", item("minecraft:coal", 1)),
                    ],
                ),
                (
                    LEVER,
                    &[("State", Tag::Int(7)), ("ChangeTimer", Tag::Int(9))],
                ),
                (
                    REPEATER,
                    &[("State", Tag::Int(3)), ("ScrollValue", Tag::Int(40))],
                ),
                (PLACARD, &[("PlacardItem", item("minecraft:diamond", 1))]),
                (CLIPBOARD, &[("ClipboardItem", clipboard)]),
                (TANK, &[("CreativeTank", water)]),
                (BEARING, &[("ScrollOption", Tag::Int(2))]),
                (CHASSIS, &[("ChassisRange", Tag::Int(11))]),
            ];
            for (state, fields) in cases {
                let owner = Tag::IntArray(vec![1, 2, 3, 4]);
                let mut data = nbt(fields);
                data.insert("Owner".into(), owner.clone());
                let saved = print(state, &data);
                for (key, value) in fields {
                    let mut kept = saved.get(&(*key).into()).cloned();
                    if let (TANK, Some(Tag::Compound(c))) = (state, &mut kept) {
                        c.retain(|k, _| *k == "FluidName".into());
                    }
                    assert_eq!(kept.as_ref(), Some(value), "{state} {key}");
                }
                assert_eq!(saved.get(&"Owner".into()), Some(&owner), "{state}");
            }
        });
    }

    /// Each filter kept under the port's key, a filter item charged for, and nothing else.
    #[test]
    fn every_filtered_block_prints_its_filter_and_is_charged_for_it() {
        printing(
            "every_filtered_block_prints_its_filter_and_is_charged_for_it",
            |print| {
                for state in FILTERED {
                    for id in ["minecraft:diamond", "create:filter"] {
                        let saved = print(state, &filtered(state, item(id, 1), &[]));
                        let text = written(&saved);
                        assert!(text.contains(id), "{state} {id}: {text}");
                    }
                    let none = filtered(state, Tag::Compound(Compound::new()), &[]);
                    let text = written(&print(state, &none));
                    assert!(!text.contains("minecraft:"), "{state}: {text}");
                }
                let settings = Tag::compound([("create:filter_items_blacklist", Tag::Byte(1))]);
                let deny = Tag::compound([
                    ("id", Tag::String("create:filter".into())),
                    ("count", Tag::Int(1)),
                    (
                        "components",
                        Tag::compound([("minecraft:custom_data", settings)]),
                    ),
                ]);
                let mode = [("ScrollValue", Tag::Int(2))];
                for state in [CONTROLS, ROLLER, RAIL] {
                    let saved = print(state, &filtered(state, deny.clone(), &mode));
                    assert_eq!(saved.get(&"Filter".into()), Some(&deny), "{state}");
                }
                let amount = [("FilterAmount", Tag::Int(7)), ("UpTo", Tag::Byte(0))];
                let saved = print(CHUTE, &filtered(CHUTE, item("minecraft:coal", 1), &amount));
                assert!(
                    amount
                        .iter()
                        .all(|(k, v)| saved.get(&(*k).into()) == Some(v))
                );
            },
        );
    }

    /// `writeSafe` writes no contents: a file that has them (Java's whole `write`, or the port's
    /// own data) prints none.
    #[test]
    fn a_filtered_block_prints_empty_with_its_settings() {
        printing("a_filtered_block_prints_empty_with_its_settings", |print| {
            let gem = || item("minecraft:emerald", 64);
            let list = || Tag::List(vec![gem()]);
            let tank = || {
                let fluid = [
                    ("FluidName", Tag::String("minecraft:lava".into())),
                    ("Amount", Tag::Int(1000)),
                ];
                Tag::List(vec![Tag::compound(fluid)])
            };
            let mut contents: Vec<(&str, Tag)> = vec![
                ("Inventory", Tag::compound([("Items", list())])),
                ("InputItems", Tag::compound([("Items", list())])),
                ("OutputItems", Tag::compound([("Items", list())])),
                ("Overflow", list()),
                ("HeldItem", gem()),
                ("StackToDistribute", gem()),
                ("Items", list()),
                ("ItemPosition", Tag::Float(1f32.to_bits())),
                ("Item", gem()),
                ("TurnOff", Tag::Int(9)),
                ("CurrentAmount", Tag::Int(9)),
                ("Powered", Tag::Byte(1)),
                ("Disabled", Tag::Byte(1)),
                (
                    "BasinTanks",
                    Tag::compound([("Input", tank()), ("Output", tank())]),
                ),
                (
                    "DeployerState",
                    Tag::compound([
                        ("Values", Tag::IntArray(vec![1, 500, 0, 64, 1, 1, 3])),
                        ("HeldItem", Tag::String("minecraft:emerald".into())),
                        ("Inventory", list()),
                    ]),
                ),
                (
                    "BrassTunnel",
                    Tag::compound([
                        ("SelectionMode", Tag::Int(4)),
                        ("Item", Tag::String("minecraft:emerald".into())),
                        ("Count", Tag::Int(64)),
                        ("DistributionProgress", Tag::Int(5)),
                    ]),
                ),
            ];
            contents.extend(crate::glue::SUBSYSTEMS.iter().flat_map(|s| {
                let keys = s.saved_keys(Block::MechanicalSaw).iter();
                keys.filter(|k| !["Filter", "FilterAmount", "UpTo", "Owner"].contains(k))
                    .map(|k| (*k, Tag::compound([("Items", list()), ("items", list())])))
            }));
            for state in FILTERED {
                let saved = print(
                    state,
                    &filtered(state, item("minecraft:coal", 1), &contents),
                );
                let text = written(&saved);
                assert!(text.contains("minecraft:coal"), "{state}: {text}");
                for none in ["emerald", "lava", "Overflow", "BasinTanks"] {
                    assert!(!text.contains(none), "{state} {none}: {text}");
                }
                for key in ["TurnOff", "CurrentAmount", "Powered", "Disabled"] {
                    let zero = match saved.get(&key.into()) {
                        None => true,
                        Some(Tag::Byte(v)) => *v == 0,
                        Some(Tag::Int(v)) => *v <= 0,
                        Some(_) => false,
                    };
                    assert!(zero, "{state} {key}: {text}");
                }
                let part = |outer: &str, key: &str| match saved.get(&outer.into()) {
                    Some(Tag::Compound(c)) => c.get(&key.into()).cloned(),
                    _ => None,
                };
                match state {
                    TUNNEL => {
                        assert_eq!(part("BrassTunnel", "SelectionMode"), Some(Tag::Int(4)))
                    }
                    DEPLOYER => assert_eq!(
                        part("DeployerState", "Values"),
                        Some(Tag::IntArray(vec![0, 0, 0, 0, 1, 0, 0]))
                    ),
                    _ => {}
                }
            }
            let switch = [
                ("OnAboveAmount", Tag::Float(96f32.to_bits())),
                ("OffBelowAmount", Tag::Float(32f32.to_bits())),
                ("Inverted", Tag::Byte(1)),
            ];
            let saved = print(SWITCH, &java(SWITCH, &nbt(&switch)));
            for (key, value) in [
                ("OnAboveAmount", Tag::Int(96)),
                ("OffBelowAmount", Tag::Int(32)),
                ("Inverted", Tag::Byte(1)),
            ] {
                assert_eq!(saved.get(&key.into()), Some(&value), "{key}");
            }
            let punch = nbt(&[("Mode", Tag::String("PUNCH".into()))]);
            let text = written(&print(DEPLOYER, &java(DEPLOYER, &punch)));
            assert!(text.contains("[0, 0, 0, 0, 1, 0, 0]"), "{text}");
        });
    }

    #[test]
    fn a_printed_gauge_keeps_its_panels_and_costs_a_gauge_for_each() {
        printing(
            "a_printed_gauge_keeps_its_panels_and_costs_a_gauge_for_each",
            |print| {
                let panel = |count| {
                    Tag::compound([
                        ("Filter", item("minecraft:coal", 1)),
                        ("FilterAmount", Tag::Int(count)),
                        ("UpTo", Tag::Byte(1)),
                        ("Freq", Tag::IntArray(vec![0, 0, 0, 5])),
                        ("RecipeAddress", Tag::String("home".into())),
                        ("RecipeOutput", Tag::Int(9)),
                        ("Craft", Tag::List(vec![item("minecraft:emerald", 64)])),
                        ("Promises", Tag::List(vec![item("minecraft:emerald", 64)])),
                    ])
                };
                let file = nbt(&[("top_left", panel(3)), ("bottom_right", panel(8))]);
                let data = java(GAUGE, &file);
                assert_eq!(saved_data::panels(&data), 2);
                assert_eq!(saved_data::panels(&Compound::new()), 0);
                // Two panels in one quarter are one, and paid for as one.
                let mut twice = data.clone();
                if let Some(Tag::List(l)) = twice.get_mut(&"GaugePanels".into()) {
                    l.extend(l.clone());
                }
                assert_eq!(saved_data::panels(&twice), 2);
                for data in [data, twice] {
                    let saved = print(GAUGE, &data);
                    let Some(Tag::List(panels)) = saved.get(&"GaugePanels".into()) else {
                        panic!("no panels: {saved:?}")
                    };
                    let read: Vec<_> = panels
                        .iter()
                        .map(|p| match p {
                            Tag::Compound(c) => (
                                c.get(&"Slot".into()).cloned(),
                                c.get(&"Settings".into()).cloned(),
                                c.get(&"Freq".into()).cloned(),
                                c.contains_key(&"Promises".into()),
                            ),
                            _ => unreachable!(),
                        })
                        .collect();
                    let one = |slot, count| {
                        (
                            Some(Tag::Byte(slot)),
                            Some(Tag::IntArray(vec![count, 1, 1, -1, 0, 0, 0, 0, 0])),
                            Some(Tag::IntArray(vec![0, 0, 0, 5])),
                            false,
                        )
                    };
                    assert_eq!(read, [one(0, 3), one(3, 8)]);
                    assert!(!written(&saved).contains("emerald"));
                }
            },
        );
    }

    #[test]
    fn another_mod_s_schematic_item_is_written_and_prints_its_copies() {
        use crate::api::schematics::{Repeat, register_schematic_item};
        use crate::glue::trains::test_server::{STONE, TestServer, isolated_assembly};
        const ITEM: &str = "mymod:plan";
        const EMPTY: &str = "mymod:empty_plan";
        const CANNON: &str = "create:schematicannon";
        const TABLE: &str = "create:schematic_table[facing=north]";
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        /// As many copies as the stack says, before it along x, with a free block between.
        fn repeat(_: &dyn Host, stack: &ItemStack) -> Repeat {
            ASKED.fetch_add(1, Ordering::Relaxed);
            let n = stack.get(&packages::body::CustomData).and_then(|d| {
                match d.get(&"Copies".into()) {
                    Some(Tag::Int(n)) => Some(u32::try_from(*n).unwrap()),
                    _ => None,
                }
            });
            Repeat::new([n.unwrap_or(0), 0, 0], [0; 3], [1, 0, 0])
        }

        isolated_assembly(
            "glue::schematics::hardening_tests::another_mod_s_schematic_item_is_written_and_prints_its_copies",
            || {
                register_schematic_item(ITEM, Some(EMPTY), repeat).unwrap();
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[(CANNON, 0), (TABLE, 0)],
                    &[ITEM, EMPTY, SCHEMATIC, EMPTY_SCHEMATIC],
                    |r| {
                        r.block_key(CANNON);
                        r.block_key("create:schematic_table");
                    },
                );
                let doubles =
                    |v: [f64; 3]| sch::Nbt::List(v.map(|d| sch::Nbt::Double(d.to_bits())).to_vec());
                let glue = sch::EntityInfo {
                    pos: [1.0, 0.0, 0.5],
                    block_pos: [1, 0, 0],
                    nbt: sch::Nbt::compound([
                        ("id", sch::Nbt::String(sch::SUPER_GLUE.into())),
                        ("From", doubles([-9.0; 3])),
                        ("To", doubles([9.0; 3])),
                    ]),
                };
                let written = Structure {
                    data_version: None,
                    size: [2, 1, 1],
                    palette: vec![palette_state(STONE)],
                    blocks: vec![sch::BlockInfo {
                        pos: [1, 0, 0],
                        state: 0,
                        nbt: None,
                    }],
                    entities: vec![glue],
                };
                let bytes = body::encode_structure(&written).unwrap();
                let file = body::Uploaded::new("Alex", "row.nbt").unwrap();
                body::store_upload(&s, file, sch::SchematicUpload::Table, &bytes).unwrap();
                let (table, cannon) = ([4, 64, 4], [8, 64, 8]);
                s.container(table, TABLE, 5);
                s.container(cannon, CANNON, CANNON_SLOTS);
                crate::glue::world::with_test_world(world, || {
                    // The table writes the mod's item for its blank, Create's for Create's.
                    for (put, made) in [
                        (EMPTY, Some(ITEM)),
                        (ITEM, Some(ITEM)),
                        (EMPTY_SCHEMATIC, Some(SCHEMATIC)),
                        (STONE, None),
                    ] {
                        let blank = packages::body::new_stack(&s, put, 1);
                        s.put_slot(table, 0, blank);
                        let lv = s.level();
                        let ready = upload::table_ready(&lv, table).is_ok();
                        let written = ready.then(|| upload::written_at(&lv, table));
                        assert_eq!(written.as_deref(), made, "{put}");
                    }
                    let mut stack = packages::body::new_stack(&s, ITEM, 1).unwrap();
                    let mut data = SchematicData::written("row.nbt", "Alex", [2, 1, 1]);
                    data.deployed = Some(true);
                    data.anchor = Some([10, 70, 10]);
                    data.rotation = Rotation::Clockwise90;
                    body::set_schematic_data(&mut stack, &data);
                    let with = |stack: &ItemStack, copies: i32| {
                        let mut stack = stack.clone();
                        packages::body::set_custom(&mut stack, "Copies", Some(Tag::Int(copies)));
                        stack
                    };

                    let printed = |s: &mut TestServer, stack: ItemStack| {
                        s.put_slot(cannon, 0, Some(stack));
                        let mut lv = s.level();
                        let mut w = World {
                            access: Access::Ordinary,
                            lv: &mut lv,
                            pos: cannon,
                            found: None,
                            stock: Stock::default(),
                            turn: None,
                            before: None,
                            placed: Vec::new(),
                        };
                        let Blueprint::Item(Some(data)) = w.blueprint() else {
                            panic!("the cannon takes the item");
                        };
                        let loaded = w.load(&data);
                        let p = &loaded.printer;
                        // A glue box over all of the file is cropped to each copy's own blocks.
                        let glued: Vec<_> = (loaded.entities.iter())
                            .filter_map(|(_, e)| e.glue())
                            .map(|g| (g.min[2], g.max[2]))
                            .collect();
                        let at: Vec<_> = p
                            .positions()
                            .map(|(rel, _)| checked_add(p.anchor, rel).unwrap())
                            .collect();
                        (at, glued, loaded.errored, w.emptied())
                    };
                    // Turned, the file's x is z: a block at 1, and copies three apart before it.
                    let (at, glued, errored, left) = printed(&mut s, with(&stack, 2));
                    assert_eq!(at, [[10, 70, 5], [10, 70, 8], [10, 70, 11]]);
                    assert_eq!(glued, [(4, 5), (7, 8), (10, 11)]);
                    assert_eq!((errored, left.as_str()), (None, EMPTY));
                    assert_eq!(ASKED.load(Ordering::Relaxed), 1, "asked once a load");
                    assert_eq!(printed(&mut s, stack.clone()).0, [[10, 70, 11]]);
                    // More than a file may hold: nothing is printed.
                    let (at, _, errored, _) = printed(&mut s, with(&stack, 1 << 17));
                    assert_eq!((at.len(), errored), (0, Some(Refused::TooMany)));
                    // Create's own takes no copies from anyone's data.
                    let mut own = packages::body::new_stack(&s, SCHEMATIC, 1).unwrap();
                    body::set_schematic_data(&mut own, &data);
                    packages::body::set_custom(&mut own, "Copies", Some(Tag::Int(2)));
                    let (at, _, errored, left) = printed(&mut s, own);
                    assert_eq!((at, errored), (vec![[10, 70, 11]], None));
                    assert_eq!(left, EMPTY_SCHEMATIC);
                    // One of a stack is printed: the others stay, and blanks join their own kind.
                    s.whole_transactions = true;
                    for (blanks, dropped) in [(0, 0), (5, 0), (64, 1)] {
                        s.put_slot(cannon, 0, packages::body::new_stack(&s, ITEM, 3));
                        s.put_slot(cannon, 1, packages::body::new_stack(&s, EMPTY, blanks));
                        let drops = s.dropped.len();
                        let mut lv = s.level();
                        let mut w = World {
                            access: Access::Ordinary,
                            lv: &mut lv,
                            pos: cannon,
                            found: None,
                            stock: Stock::default(),
                            turn: None,
                            before: None,
                            placed: Vec::new(),
                        };
                        w.finish_blueprint();
                        let held = [0, 1].map(|i| {
                            w.item(i)
                                .map(|s| (packages::body::item_id(&*w.lv.host, &s), s.count()))
                        });
                        let blank = Some((EMPTY.to_owned(), blanks + 1 - dropped));
                        assert_eq!(held, [Some((ITEM.to_owned(), 2)), blank]);
                        assert_eq!(s.dropped.len() - drops, dropped as usize);
                    }
                    // A file that is gone is expired, however it repeats.
                    let mut gone = with(&stack, 1 << 17);
                    data.file = Some("gone.nbt".into());
                    body::set_schematic_data(&mut gone, &data);
                    let (at, _, errored, _) = printed(&mut s, gone);
                    assert_eq!((at.len(), errored), (0, None));
                    // A callback that panicked says nothing: not one copy either.
                    let quiet = std::panic::take_hook();
                    std::panic::set_hook(Box::new(|_| {}));
                    for _ in 0..2 {
                        let (at, _, errored, _) = printed(&mut s, with(&stack, -1));
                        assert_eq!((at.len(), errored), (0, Some(Refused::NoAnswer)));
                    }
                    std::panic::set_hook(quiet);
                });
            },
        );
    }

    /// `FactoryPanelBehaviour.getRequiredItems`, as the printer charges it.
    #[test]
    fn a_cannon_is_charged_a_gauge_for_each_printed_panel() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::hardening_tests::a_cannon_is_charged_a_gauge_for_each_printed_panel",
            || {
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[(GAUGE, 0)],
                    crate::glue::kinetics::register_kinetics,
                );
                let panel = || Tag::compound([("Freq", Tag::IntArray(vec![0, 0, 0, 5]))]);
                let files = [
                    Some(nbt(&[("top_left", panel()), ("bottom_right", panel())])),
                    Some(nbt(&[("bottom_left", panel())])),
                    Some(Compound::new()),
                    None,
                ];
                let blocks = files.iter().enumerate().map(|(x, data)| sch::BlockInfo {
                    pos: [x as i32, 0, 0],
                    state: 0,
                    nbt: data.as_ref().map(engine),
                });
                let gauge = PaletteState::new("create:factory_gauge".into(), Default::default());
                let mut structure = Structure {
                    data_version: None,
                    size: [4, 1, 1],
                    palette: vec![gauge.unwrap()],
                    blocks: blocks.collect(),
                    entities: Vec::new(),
                };
                crate::glue::world::with_test_world(world, || {
                    let state = s.state(GAUGE);
                    let lv = s.level();
                    let gauges = |n| Requirement::Items(vec![("create:factory_gauge".into(), n)]);
                    let entries = [Entry {
                        state: intern(state),
                        placed: intern(state),
                        air: false,
                        plain_air: false,
                        conductor: false,
                        requirement: gauges(1),
                        ignore: false,
                        defer: false,
                        other: None,
                        belt: None,
                        safe_nbt: safe_nbt(&*lv.host, state),
                        own_stack: own_stack(&*lv.host, state),
                    }];
                    let turn = (Mirror::None, Rotation::None);
                    let printer = printer_of(
                        &lv,
                        &mut structure,
                        &entries,
                        [0, 64, 0],
                        turn,
                        &CellData::new(),
                    );
                    let cost = [0, 1, 2, 3].map(|x| printer.required.get(&[x, 0, 0]).cloned());
                    let none = || Some(Requirement::Empty);
                    assert_eq!(cost, [Some(gauges(2)), Some(gauges(1)), none(), none()]);
                });
            },
        );
    }

    /// `ItemRequirement.of`, read from the state a print places.
    #[test]
    fn a_print_costs_what_the_block_s_own_requirement_asks_for() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        const BELT_FUNNEL: &str =
            "create:brass_belt_funnel[facing=south,powered=false,shape=extended,waterlogged=false]";
        const ASSEMBLER: &str = "create:cart_assembler[backwards=false,powered=false,rail_shape=north_south,rail_type=controller_rail,waterlogged=false]";
        const SHAFT: &str = "create:andesite_encased_shaft[axis=x]";
        const LECTERN: &str = "create:lectern_controller[facing=north,has_book=true,powered=false]";
        const EMPTY: &str = "create:blaze_burner[blaze=none,facing=north]";
        const LIT: &str = "create:blaze_burner[blaze=kindled,facing=north]";
        const POWERED: &str = "create:powered_shaft[axis=x]";
        const SAIL: &str = "create:red_sail[facing=north]";
        isolated_assembly(
            "glue::schematics::hardening_tests::a_print_costs_what_the_block_s_own_requirement_asks_for",
            || {
                let states = [
                    BELT_FUNNEL,
                    ASSEMBLER,
                    SHAFT,
                    LECTERN,
                    EMPTY,
                    LIT,
                    POWERED,
                    SAIL,
                ];
                let (mut s, _world) = TestServer::with_extra_states(
                    &[],
                    &states.map(|state| (state, u16::from(state == LIT))),
                    crate::glue::kinetics::register_kinetics,
                );
                let burner = crate::platform::Identifier::parse("minecraft:coal").unwrap();
                let burner = crate::platform::prelude::ItemsHost::item_key(&s, &burner).unwrap();
                // The burner's own item, which this game has none for.
                s.block_items.push((s.state(LIT).block(), burner));
                s.block_items.push((s.state(SAIL).block(), burner));
                let cost = |state: &str| {
                    let name = states::split(state).0;
                    let need = Need::Item {
                        count: 1,
                        item: None,
                    };
                    requirement(&s, name, Some(s.state(state)), &need)
                };
                let items = |ids: &[&str]| {
                    Requirement::Items(ids.iter().map(|i| ((*i).to_owned(), 1)).collect())
                };
                assert_eq!(cost(BELT_FUNNEL), items(&["create:brass_funnel"]));
                assert_eq!(
                    cost(ASSEMBLER),
                    items(&["create:controller_rail", "create:cart_assembler"])
                );
                assert_eq!(cost(SHAFT), items(&["create:shaft"]));
                assert_eq!(
                    cost(LECTERN),
                    items(&["minecraft:lectern", "create:linked_controller"])
                );
                assert_eq!(cost(EMPTY), items(&["create:empty_blaze_burner"]));
                assert_eq!(cost(LIT), items(&["minecraft:coal"]));
                assert_eq!(cost(POWERED), Requirement::Invalid);
                // Its item is this port's own.
                assert_eq!(cost(SAIL), Requirement::Invalid);
            },
        );
    }

    #[test]
    fn the_cannon_sees_the_block_entities_of_create_s_own_blocks() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        const SHAFT: &str = "create:shaft[axis=z,waterlogged=false]";
        const TURNED: &str = "create:shaft[axis=x,waterlogged=false]";
        const CASING: &str = "create:andesite_casing";
        const TRACK: &str = "create:track[shape=xo,turn=false,waterlogged=false]";
        const CURVED: &str = "create:track[shape=xo,turn=true,waterlogged=false]";
        const ADDON: &str = "mymod:machine";
        const LAMP: &str = "create:rose_quartz_lamp[powered=false,powering=false,activated=false]";
        isolated_assembly(
            "glue::schematics::hardening_tests::the_cannon_sees_the_block_entities_of_create_s_own_blocks",
            || {
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[
                        (SHAFT, 0),
                        (TURNED, 1),
                        (CASING, 0),
                        (TRACK, 0),
                        (CURVED, 0),
                        (ADDON, 0),
                        (LAMP, 0),
                    ],
                    |r| {
                        r.block_key(ADDON);
                        r.block_key("create:track");
                    },
                );
                crate::glue::world::with_test_world(world, || {
                    let mut has = |state, entity: bool| {
                        let state = s.state(state);
                        s.blocks.insert([4, 64, 4], state);
                        if entity {
                            s.fake.level.block_entity([4, 64, 4]);
                        }
                        let mut lv = s.level();
                        let mut w = World {
                            access: Access::Ordinary,
                            lv: &mut lv,
                            pos: [0; 3],
                            found: None,
                            stock: Stock::default(),
                            turn: None,
                            before: None,
                            placed: Vec::new(),
                        };
                        w.spot([4, 64, 4]).has_block_entity
                    };
                    assert!(has(SHAFT, false) && has(CURVED, false));
                    assert!(!has(CASING, false) && !has(ADDON, false));
                    // #1428: another mod's block entity, which its state doesn't tell of.
                    assert!(has(ADDON, true));
                    // Create has none there, though the game keeps one here.
                    assert!(!has(LAMP, true) && !has(TRACK, true));
                    let [a, b, c] = [SHAFT, TURNED, CASING].map(|state| intern(s.state(state)));
                    let mut lv = s.level();
                    let mut w = World {
                        access: Access::Ordinary,
                        lv: &mut lv,
                        pos: [0; 3],
                        found: None,
                        stock: Stock::default(),
                        turn: None,
                        before: None,
                        placed: Vec::new(),
                    };
                    assert!(w.same_block(a, b) && !w.same_block(a, c));
                    // A saved schematic lists blocks with one last (`fillFromWorld`).
                    let (casing, shaft) = (s.state(CASING), s.state(SHAFT));
                    let (track, curved) = (s.state(TRACK), s.state(CURVED));
                    let lv = s.level();
                    let span = ([4, 64, 4], [7, 64, 4]);
                    let (saved, _) = export_blocks(
                        &*lv.host,
                        lv.level,
                        span,
                        &Limits::UPLOAD,
                        |_| false,
                        |_, _| {},
                        |add| {
                            add([4, 64, 4], shaft)?;
                            add([5, 64, 4], curved)?;
                            add([6, 64, 4], track)?;
                            add([7, 64, 4], casing)
                        },
                    )
                    .unwrap();
                    let at: Vec<_> = saved.blocks.iter().map(|b| b.pos[0]).collect();
                    assert_eq!(at, [2, 3, 0, 1]);
                });
            },
        );
    }

    /// `ItemRequirement.defaultOf` and `ClipboardBlock.getRequiredItems`: the same components,
    /// but for what a clipboard says.
    #[test]
    fn a_printed_banner_or_clipboard_costs_one_with_its_components() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        const STANDING: &str = "minecraft:white_banner[rotation=0]";
        const WALL: &str = "minecraft:white_wall_banner[facing=south]";
        const BOARD: &str =
            "create:clipboard[face=floor,facing=north,waterlogged=false,written=false]";
        isolated_assembly(
            "glue::schematics::hardening_tests::a_printed_banner_or_clipboard_costs_one_with_its_components",
            || {
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[(STANDING, 0), (WALL, 0), (BOARD, 0)],
                    &["minecraft:white_banner", "create:clipboard"],
                    |r| {
                        crate::glue::kinetics::register_kinetics(r);
                        for id in ["minecraft:white_banner", "minecraft:white_wall_banner"] {
                            r.block_key(id);
                        }
                    },
                );
                for tag in ["minecraft:banners", "create:safe_nbt"] {
                    s.tag_block(tag, "minecraft:white_banner");
                    s.tag_block(tag, "minecraft:white_wall_banner");
                }
                s.tag_block("create:safe_nbt", "create:clipboard");
                let string = |v: &str| Tag::String(v.into());
                let patterns = Tag::List(vec![Tag::compound([
                    ("color", string("black")),
                    ("pattern", string("minecraft:creeper")),
                ])]);
                let name = || ("minecraft:custom_name", string("Flag"));
                let written = |text: &str| {
                    let content = Tag::compound([("type", string(text))]);
                    let custom = Tag::compound([("create:clipboard_content", content)]);
                    ("minecraft:custom_data", custom)
                };
                let stack = |id: &str, components: Vec<(&'static str, Tag)>| {
                    let mut c = vec![("id", string(id)), ("count", Tag::Int(1))];
                    if !components.is_empty() {
                        c.push(("components", Tag::compound(components)));
                    }
                    Tag::compound(c)
                };
                let banner = |c| stack("minecraft:white_banner", c);
                let board = |c| stack("create:clipboard", c);
                let creeper = || ("minecraft:banner_patterns", patterns.clone());
                let flag = nbt(&[
                    ("patterns", patterns.clone()),
                    ("CustomName", string("Flag")),
                ]);
                let named = |name: &str| Some(nbt(&[("CustomName", string(name))]));
                let unknown = nbt(&[
                    ("components", Tag::compound([("made:up", Tag::Int(1))])),
                    ("patterns", patterns.clone()),
                ]);
                let empty = || Tag::Compound(Compound::default());
                let captain = nbt(&[
                    (
                        "components",
                        Tag::compound([("minecraft:hide_additional_tooltip", empty())]),
                    ),
                    ("patterns", patterns.clone()),
                ]);
                let hidden = |component: &str| {
                    let all = Tag::List(vec![string(component)]);
                    let display = Tag::compound([("hidden_components", all)]);
                    ("minecraft:tooltip_display", display)
                };
                let only = |t: Tag| Some(nbt(&[("ClipboardItem", t)]));
                let bare = nbt(&[("components", Tag::Compound(Compound::default()))]);
                let blocks = [
                    (0, None),
                    (0, Some(flag.clone())),
                    (1, Some(flag)),
                    (1, Some(bare)),
                    (2, None),
                    (2, only(board(vec![name(), written("written")]))),
                    (2, only(board(vec![written("written")]))),
                    (0, named("\"Old\"")),
                    (0, named("123")),
                    (1, Some(unknown)),
                    (0, Some(captain)),
                ];
                let mut structure = Structure {
                    data_version: Some(3955),
                    size: [11, 1, 1],
                    palette: [STANDING, WALL, BOARD]
                        .map(|state| {
                            let (name, props) = states::split(state);
                            let props = props.into_iter();
                            let props = props.map(|(k, v)| (k.to_owned(), v.to_owned()));
                            PaletteState::new(name.to_owned(), props.collect()).unwrap()
                        })
                        .to_vec(),
                    blocks: (0..)
                        .zip(blocks)
                        .map(|(x, (state, data))| create_engine::schematic::BlockInfo {
                            pos: [x, 0, 0],
                            state,
                            nbt: data.map(|d| body::to_engine(&Tag::Compound(d))),
                        })
                        .collect(),
                    entities: Vec::new(),
                };
                let costs = crate::glue::world::with_test_world(world, || {
                    let entries = [
                        (STANDING, "minecraft:white_banner"),
                        (WALL, "minecraft:white_banner"),
                        (BOARD, "create:clipboard"),
                    ]
                    .map(|(state, item)| {
                        let state = s.state(state);
                        Entry {
                            state: intern(state),
                            placed: intern(state),
                            air: false,
                            plain_air: false,
                            conductor: false,
                            requirement: Requirement::Items(vec![(item.into(), 1)]),
                            ignore: false,
                            defer: false,
                            other: None,
                            belt: None,
                            safe_nbt: safe_nbt(&s, state),
                            own_stack: own_stack(&s, state),
                        }
                    });
                    let lv = s.level();
                    let turn = (Mirror::None, Rotation::None);
                    let mut printer = printer_of(
                        &lv,
                        &mut structure,
                        &entries,
                        [0, 64, 0],
                        turn,
                        &CellData::new(),
                    );
                    assert!(printer.required.is_empty());
                    std::array::from_fn::<_, 11, _>(|x| {
                        let rel = [x as i32, 0, 0];
                        let entry = &entries[printer.at(rel).unwrap() as usize];
                        price(&*lv.host, &mut printer, rel, entry);
                        match printer.required.get(&rel) {
                            Some(Requirement::Stacks(held)) => held[0].clone(),
                            other => panic!("{x}: {other:?}"),
                        }
                    })
                });
                let chest = [
                    banner(vec![]),
                    banner(vec![creeper(), name()]),
                    banner(vec![creeper()]),
                    board(vec![]),
                    board(vec![name()]),
                    board(vec![name(), written("editing")]),
                    board(vec![written("editing")]),
                    banner(vec![("minecraft:custom_name", string("Old"))]),
                    banner(vec![("minecraft:custom_name", string("123"))]),
                    banner(vec![creeper(), hidden("minecraft:banner_patterns")]),
                    banner(vec![creeper(), hidden("minecraft:rarity")]),
                ];
                let pay = [
                    &[0][..],
                    &[1],
                    &[1],
                    &[0],
                    &[3, 6],
                    &[4, 5],
                    &[3, 6],
                    &[7],
                    &[8],
                    &[2],
                    &[2, 9],
                ];
                for (x, (cost, wanted)) in costs.iter().zip(pay).enumerate() {
                    let pays = saved_data::pays(&s, &cost.like);
                    let paying: Vec<usize> = chest
                        .iter()
                        .enumerate()
                        .filter(|(_, stack)| {
                            let Tag::Compound(stack) = stack else {
                                return false;
                            };
                            let stack = ItemStack::from_nbt(&s, stack).unwrap();
                            stack.item().name(&s) == cost.item && pays(&stack)
                        })
                        .map(|(i, _)| i)
                        .collect();
                    assert_eq!(paying, wanted, "{x}");
                    let back = missing_of(Some(&missing_tag(cost))).unwrap();
                    assert_eq!(missing_tag(&back), missing_tag(cost), "{x}");
                }
                let old = missing_of(Some(&string("create:shaft")));
                assert_eq!(old, Some(cn::Held::any("create:shaft", 1)));
                assert_eq!(missing_of(Some(&string(""))), None);
            },
        );
    }

    #[test]
    fn a_cannon_s_clients_are_told_of_each_missing_item_alone() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::hardening_tests::a_cannon_s_clients_are_told_of_each_missing_item_alone",
            || {
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[(CANNON, 0)],
                    crate::glue::kinetics::register_kinetics,
                );
                crate::glue::world::with_test_world(world, || {
                    let pos = [0, 64, 0];
                    s.place(pos, CANNON);
                    s.set_entity_kind(pos, crate::glue::kinetics::kind().unwrap());
                    s.entity_data.insert(pos, nbt(&[("kept", Tag::Int(1))]));
                    let name =
                        Tag::compound([("minecraft:custom_name", Tag::String("Old".into()))]);
                    let sword = Tag::compound([
                        ("id", Tag::String("minecraft:iron_sword".into())),
                        ("count", Tag::Int(1)),
                        ("components", name),
                    ]);
                    let shovel = Tag::compound([
                        ("id", Tag::String("minecraft:iron_shovel".into())),
                        ("count", Tag::Int(1)),
                    ]);
                    let mut c = Cannon::new(pos, Options::default());
                    (c.status, c.fuel) = (cn::Status::MissingBlock, 7);
                    for item in [sword, shovel] {
                        c.missing = missing_of(Some(&item));
                        send_shown(&mut s.level(), &c);
                        let data = &s.entity_data[&pos];
                        assert_eq!(data.get(&MISSING.into()), Some(&item));
                        assert_eq!(data.get(&"kept".into()), Some(&Tag::Int(1)));
                        let screen = Tag::IntArray(screens::cannon_data(&c));
                        assert_eq!(data.get(&SCREEN.into()), Some(&screen));
                        let told = crate::glue::told::update_tag(pos, data, [SCREEN].into_iter());
                        assert_eq!(told.unwrap().get(&SCREEN.into()), Some(&screen));
                    }
                    // What it has in the air, a shaft for a belt.
                    let state = s.state(CANNON);
                    let shot = |state, belt_to, land_at| cn::Flying {
                        target: [4, 64, 0],
                        state,
                        belt_to,
                        casings: Vec::new(),
                        stack: None,
                        data: None,
                        entity: None,
                        total: 10,
                        land_at,
                    };
                    c.flying = vec![
                        shot(intern(state), None, 31),
                        shot(intern(state), Some([6, 64, 0]), 41),
                    ];
                    assert_eq!(shots::last_fired(&c), Some(([4, 64, 0], 41)));
                    c.missing = None;
                    send_shown(&mut s.level(), &c);
                    let data = &s.entity_data[&pos];
                    let told =
                        crate::glue::told::update_tag(pos, data, [shots::FLIGHTS].into_iter());
                    let flight = |block: &str, lands| {
                        Tag::compound([
                            ("Way", Tag::IntArray(vec![4, 64, 0, 10])),
                            ("Lands", Tag::Long(lands)),
                            ("Block", Tag::String(block.into())),
                        ])
                    };
                    let own = s.level().host.block_state_string(state).unwrap();
                    let flights = Tag::List(vec![flight(&own, 31), flight("create:shaft", 41)]);
                    assert_eq!(told.unwrap().get(&shots::FLIGHTS.into()), Some(&flights));
                    let none = Some(&Tag::String("".into()));
                    assert_eq!(s.entity_data[&pos].get(&MISSING.into()), none);
                });
            },
        );
    }

    #[test]
    fn a_print_reads_only_so_many_stacks_of_java_s_filters() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        const HATCH: &str = "create:item_hatch[facing=north,open=false,waterlogged=false]";
        isolated_assembly(
            "glue::schematics::hardening_tests::a_print_reads_only_so_many_stacks_of_java_s_filters",
            || {
                let (mut s, world) = TestServer::with_create(&[(HATCH, 0)], &[]);
                crate::glue::world::with_test_world(world, || {
                    let state = s.state(HATCH);
                    let lv = s.level();
                    let deny = Tag::compound([("create:filter_items_blacklist", Tag::Byte(1))]);
                    let filter = Tag::compound([
                        ("id", Tag::String("create:filter".into())),
                        ("count", Tag::Int(1)),
                        ("components", deny),
                    ]);
                    let slot = Tag::compound([("slot", Tag::Int(0)), ("item", filter.clone())]);
                    let lists = Tag::compound([
                        ("create:filter_items", Tag::List(vec![slot])),
                        ("create:filter_items_blacklist", Tag::Byte(1)),
                    ]);
                    let listing = Tag::compound([
                        ("id", Tag::String("create:filter".into())),
                        ("count", Tag::Int(1)),
                        ("components", lists),
                    ]);
                    for (left, filter, reads) in [
                        (2, &listing, true),
                        (1, &listing, false),
                        (1, &filter, true),
                        (0, &filter, false),
                    ] {
                        let read = Cell::new(saved_data::MOST_READ - left);
                        let mut data = engine(&nbt(&[("Filter", filter.clone())]));
                        let still = (Mirror::None, Rotation::None);
                        let at = [0, 64, 0];
                        saved_data::adopt(
                            &lv,
                            Block::ItemHatch,
                            state,
                            at,
                            still,
                            &mut data,
                            &read,
                        );
                        let own = data.get("HatchFilter").and_then(|f| f.get("components"));
                        let custom = own.and_then(|c| c.get("minecraft:custom_data"));
                        assert_eq!(custom.is_some(), reads);
                        assert_eq!(read.get(), saved_data::MOST_READ);
                    }
                });
            },
        );
    }

    /// The open screen shows what is told of its cannon, and of no other.
    #[test]
    fn an_open_cannon_screen_shows_what_its_cannon_tells() {
        use crate::glue::interaction::TestClient;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::hardening_tests::an_open_cannon_screen_shows_what_its_cannon_tells",
            || {
                let (mut s, _) = TestServer::with_extra_states_and_items(
                    &[(CANNON, 0)],
                    &["minecraft:dirt", "minecraft:stone"],
                    crate::glue::kinetics::register_kinetics,
                );
                let pos = [0, 64, 0];
                let told = |n: i32, item: &str| {
                    let stack =
                        Tag::compound([("id", Tag::String(item.into())), ("count", Tag::Int(1))]);
                    nbt(&[(SCREEN, Tag::IntArray(vec![n])), (MISSING, stack)])
                };
                let kind = crate::glue::kinetics::kind().unwrap();
                s.with_entity(pos, CANNON, kind, told(1, "minecraft:stone"));
                s.join(1);
                let client = TestClient {
                    player: crate::glue::player_of(&s, 1).unwrap(),
                    server: s,
                    head: None,
                    main_hand: None,
                    target: None,
                };
                let shown = || {
                    let (data, missing) = cannon_shown(&client, Some(pos));
                    (data, missing.map(|m| m.item().name(&client)))
                };
                let of = |n, item: &str| (vec![n], Some(item.to_owned()));
                assert_eq!(shown(), of(1, "minecraft:stone"));
                cannon_told(&client, [1, 64, 0], &told(2, "minecraft:dirt"));
                assert_eq!(shown(), of(1, "minecraft:stone"), "another cannon's");
                cannon_told(&client, pos, &told(3, "minecraft:dirt"));
                assert_eq!(shown(), of(3, "minecraft:dirt"));
            },
        );
    }

    /// `SchematicPlacePacket.handle`: a banner of a file written by an older game is named as
    /// this one names it.
    #[test]
    fn a_creative_print_brings_an_old_banner_up_to_date() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        const BANNER: &str = "minecraft:white_banner[rotation=0]";
        isolated_assembly(
            "glue::schematics::hardening_tests::a_creative_print_brings_an_old_banner_up_to_date",
            || {
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[(BANNER, 0)],
                    &["minecraft:white_banner", SCHEMATIC],
                    |r| {
                        crate::glue::kinetics::register_kinetics(r);
                        r.block_key("minecraft:white_banner");
                    },
                );
                for tag in ["minecraft:banners", "create:safe_nbt"] {
                    s.tag_block(tag, "minecraft:white_banner");
                }
                let name = sch::Nbt::String("\"Old\"".into());
                let old = Structure {
                    data_version: Some(3955),
                    size: [1, 1, 1],
                    palette: vec![palette_state(BANNER)],
                    blocks: vec![sch::BlockInfo {
                        pos: [0; 3],
                        state: 0,
                        nbt: Some(sch::Nbt::compound([("CustomName", name)])),
                    }],
                    entities: Vec::new(),
                };
                let bytes = body::encode_structure(&old).unwrap();
                let file = body::Uploaded::new("Alex", "flag.nbt").unwrap();
                body::store_upload(&s, file, sch::SchematicUpload::Table, &bytes).unwrap();
                crate::glue::world::with_test_world(world, || {
                    let at = [10, 70, 10];
                    s.join(1);
                    s.set_game_mode(1, crate::platform::GameMode::Creative);
                    let player = crate::glue::player_of(&s, 1).unwrap();
                    let mut stack = packages::body::new_stack(&s, SCHEMATIC, 1).unwrap();
                    let mut data = SchematicData::written("flag.nbt", "Alex", [1; 3]);
                    (data.deployed, data.anchor) = (Some(true), Some(at));
                    body::set_schematic_data(&mut stack, &data);
                    player.set_inventory_slot(&mut s, 3, Some(stack)).unwrap();
                    s.keep_entities_of_same_block = true;
                    s.entity_block(BANNER, crate::glue::kinetics::kind().unwrap());
                    super::printed(&mut s, player, &[3]);
                    assert_eq!(s.blocks.get(&at), Some(&s.state(BANNER)));
                    let name = s.entity_data[&at].get(&"CustomName".into());
                    assert_eq!(name, Some(&Tag::String("Old".into())));
                });
            },
        );
    }

    /// `transform` of what each block's settings say of places and ways, however the print turns.
    #[test]
    fn printed_settings_turn_with_the_print() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        const ARM: &str = "create:mechanical_arm[ceiling=false,waterlogged=false]";
        const SHAFT: &str = "create:shaft[axis=y,waterlogged=false]";
        const DISPLAY: &str = "create:display_link[facing=up,powered=false]";
        const CONVEYOR: &str = "create:chain_conveyor[waterlogged=false]";
        const STATION: &str = "create:track_station[assembling=false,waterlogged=false]";
        isolated_assembly(
            "glue::schematics::hardening_tests::printed_settings_turn_with_the_print",
            || {
                let placed = [ARM, SHAFT, DISPLAY, CONVEYOR, STATION];
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &placed.map(|state| (state, 0)),
                    crate::glue::kinetics::register_kinetics,
                );
                crate::glue::world::with_test_world(world, || {
                    let ints = |v: &[i32]| Tag::IntArray(v.to_vec());
                    let text = |t: &str| Tag::String(t.into());
                    for mirror in Mirror::ALL {
                        for rotation in Rotation::ALL {
                            let by = Turn { mirror, rotation };
                            let mut adopted = |state: &'static str, fields: &[(&str, Tag)]| {
                                let block = Block::from_name(
                                    states::split(state).0.strip_prefix("create:").unwrap(),
                                );
                                let block = block.unwrap();
                                let mut data = engine(&nbt(fields));
                                let state = s.state(state);
                                let lv = s.level();
                                let turn = (mirror, rotation);
                                saved_data::adopt(
                                    &lv,
                                    block,
                                    state,
                                    [0, 64, 0],
                                    turn,
                                    &mut data,
                                    &Cell::new(0),
                                );
                                let Tag::Compound(data) = body::to_game(&data) else {
                                    unreachable!()
                                };
                                let held = saved_data::held(&*lv.host, block, &data);
                                let held: Vec<_> =
                                    held.into_iter().map(|h| (h.item, h.count)).collect();
                                let mut kept = data.clone();
                                saved_data::keep_printed(block, (false, false), &mut kept, |_| {
                                    true
                                });
                                let of = saved_data::printed_keys(block).iter();
                                for key in of.map(|k| (*k).into()) {
                                    assert_eq!(kept.get(&key), data.get(&key), "{block:?} {by:?}");
                                }
                                (kept, held)
                            };
                            let turned = |v: [i32; 3]| by.offset(v);
                            let point = Tag::compound([
                                ("Type", text("create:depot")),
                                ("Pos", ints(&[2, 0, 1])),
                                ("Mode", text("DEPOSIT")),
                            ]);
                            let points = [("InteractionPoints", Tag::List(vec![point]))];
                            let (arm, _) = adopted(ARM, &points);
                            let v = format!("{:?}", arm.get(&"ArmState".into()));
                            let [x, y, z] = turned([2, 0, 1]);
                            assert!(v.contains(&format!("{x}, {y}, {z}")), "{by:?}: {v}");
                            let aim = [("TargetOffset", ints(&[0, 3, -6]))];
                            let (link, _) = adopted(DISPLAY, &aim);
                            let Some(Tag::Compound(link)) = link.get(&"DisplayLink".into()) else {
                                panic!("{link:?}");
                            };
                            let want = ints(&turned([0, 3, -6]));
                            assert_eq!(link.get(&"TargetOffset".into()), Some(&want));
                            let far = [("TargetOffset", ints(&[0, 3, -600]))];
                            assert_eq!(adopted(DISPLAY, &far).0, Compound::new());
                            let chains = Tag::List(vec![ints(&[6, 1, -2])]);
                            let (conveyor, _) = adopted(CONVEYOR, &[("Connections", chains)]);
                            let want = Tag::List(vec![Tag::compound([(
                                "Connections",
                                ints(&turned([6, 1, -2])),
                            )])]);
                            assert_eq!(conveyor.get(&"ChainConveyor".into()), Some(&want));
                            let track = [
                                ("TargetTrack", ints(&[3, 0, -2])),
                                ("TargetDirection", Tag::Byte(1)),
                            ];
                            let (station, _) = adopted(STATION, &track);
                            let want = ints(&turned([3, 0, -2]));
                            assert_eq!(station.get(&"TargetTrack".into()), Some(&want));
                            let track = [("TargetTrack", ints(&[900, 0, -2]))];
                            assert_eq!(adopted(STATION, &track).0, Compound::new());
                            let props = Tag::compound([
                                ("facing", text("east")),
                                ("axis_along_first", text("true")),
                                ("type", text("shaft")),
                            ]);
                            let bracket = Tag::compound([
                                ("Name", text("create:wooden_bracket")),
                                ("Properties", props),
                            ]);
                            let (shaft, held) = adopted(SHAFT, &[("Bracket", bracket)]);
                            assert_eq!(held, [("create:wooden_bracket".to_owned(), 1)]);
                            let Some(Tag::Compound(b)) = shaft.get(&"BracketState".into()) else {
                                panic!("{shaft:?}");
                            };
                            let facing = by.dir(create_engine::kinetics::Dir::East).index();
                            assert_eq!(b.get(&"Facing".into()), Some(&Tag::Int(facing)));
                        }
                    }
                });
            },
        );
    }

    /// A turned tank keeps its windows on every block, whichever leads it then, and a cannon's
    /// conveyors come without the chains the creative print gives them.
    #[test]
    fn a_print_settles_its_tanks_and_a_cannon_leaves_chains_out() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        const TANK: &str = "create:fluid_tank[bottom=true,shape=plain,top=true]";
        const CONVEYOR: &str = "create:chain_conveyor[waterlogged=false]";
        isolated_assembly(
            "glue::schematics::hardening_tests::a_print_settles_its_tanks_and_a_cannon_leaves_chains_out",
            || {
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[(TANK, 0), (CONVEYOR, 0)],
                    crate::glue::kinetics::register_kinetics,
                );
                with_test_world(world, || {
                    let states = [TANK, CONVEYOR].map(|name| s.state(name));
                    let lv = s.level();
                    let entries = states.map(|state| {
                        addon_entry(&*lv.host, state, Requirement::Empty, false, None)
                    });
                    let ints = |v: &[i32]| Tag::IntArray(v.to_vec());
                    let corner = nbt(&[
                        ("Window", Tag::Byte(0)),
                        ("Size", Tag::Int(2)),
                        ("Height", Tag::Int(1)),
                    ]);
                    let part = nbt(&[("Controller", ints(&[0, 0, 0]))]);
                    let chain = nbt(&[("Connections", Tag::List(vec![ints(&[0, 0, 6])]))]);
                    let back = nbt(&[("Connections", Tag::List(vec![ints(&[0, 0, -6])]))]);
                    let block = |pos, state, data: &Compound| sch::BlockInfo {
                        state,
                        pos,
                        nbt: Some(engine(data)),
                    };
                    let blocks = vec![
                        block([0, 0, 0], 0, &corner),
                        block([1, 0, 0], 0, &part),
                        block([0, 0, 1], 0, &part),
                        block([1, 0, 1], 0, &part),
                        block([4, 0, 0], 1, &chain),
                        block([4, 0, 6], 1, &back),
                    ];
                    let mut structure = Structure {
                        size: [5, 1, 7],
                        palette: vec![palette_state(TANK), palette_state(CONVEYOR)],
                        blocks,
                        ..Structure::default()
                    };
                    let turn = (Mirror::None, Rotation::Clockwise90);
                    let cells = CellData::new();
                    let mut printer =
                        printer_of(&lv, &mut structure, &entries, [0, 64, 0], turn, &cells);
                    let data = |printer: &Printer| {
                        let mut all: Vec<_> = printer.data.iter().collect();
                        all.sort_by_key(|(pos, _)| **pos);
                        let read = |data: &Packed| format!("{:?}", body::to_game(&data.unpack()));
                        all.into_iter().map(|(_, d)| read(d)).collect::<Vec<_>>()
                    };
                    let printed = data(&printer);
                    let has = |list: &[String], text: &str| {
                        list.iter().filter(|d| d.contains(text)).count()
                    };
                    assert_eq!(printed.len(), 6);
                    assert_eq!(has(&printed, "Byte(0)"), 4, "{printed:?}");
                    assert_eq!(has(&printed, "IntArray([-6, 0, 0])"), 1, "{printed:?}");
                    assert_eq!(has(&printed, "IntArray([6, 0, 0])"), 1, "{printed:?}");
                    cut_chains(&mut printer, &entries);
                    let shot = data(&printer);
                    assert_eq!(has(&shot, "6, 0, 0])"), 0, "{shot:?}");
                    assert_eq!(has(&shot, "Byte(0)"), 4, "{shot:?}");
                });
            },
        );
    }

    /// `SmartBlockEntity.writeSafe` of another mod's block: its scroll value, as far as it goes,
    /// and nothing else the file says, unless it is tagged.
    #[test]
    fn an_addon_s_scroll_value_is_printed() {
        use crate::glue::interaction::addon_settings::{ScrollValueSpec, register_scroll_value};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        const PANEL: &str = "setprobe:panel";
        const OTHER: &str = "setprobe:other";
        isolated_assembly(
            "glue::schematics::hardening_tests::an_addon_s_scroll_value_is_printed",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(PANEL, 0), (OTHER, 0)], |r| {
                        crate::glue::kinetics::register_kinetics(r);
                        r.block_key(PANEL);
                        r.block_key(OTHER);
                        let kind = r.block_entity_type(PANEL).blocks(&[PANEL, OTHER]).build();
                        let spec = ScrollValueSpec::new("Panel", 0, 20, 4, 1);
                        register_scroll_value(r, PANEL, &kind, spec).unwrap();
                        let more = ScrollValueSpec::new("More", 0, 9, 4, 1).with_data_key("More");
                        register_scroll_value(r, PANEL, &kind, more).unwrap();
                    });
                // The test game names no other mod's.
                let kind = crate::glue::kinetics::kind().unwrap();
                with_test_world(world, || {
                    let mut print = |name: &str, value: Tag| {
                        let pos = [1, 64, 0];
                        s.with_entity(pos, name, kind, Compound::new());
                        let file = nbt(&[
                            ("ScrollValue", value),
                            ("Items", Tag::List(vec![item("minecraft:diamond", 64)])),
                        ]);
                        let state = s.state(name);
                        assert_eq!(safe_nbt(&*s.level().host, state), name == PANEL);
                        merge_block_data(&mut s.level(), pos, state, &engine(&file));
                        s.entity_data[&pos].clone()
                    };
                    let value = |v| nbt(&[("ScrollValue", Tag::Int(v))]);
                    assert_eq!(print(PANEL, Tag::Int(7)), value(7));
                    assert_eq!(print(PANEL, Tag::Int(700)), value(20));
                    let odd = Tag::List(vec![item("minecraft:diamond", 64)]);
                    assert_eq!(print(PANEL, odd), Compound::new());
                    assert_eq!(print(OTHER, Tag::Int(7)), Compound::new());
                    // Each of its settings, by its own range.
                    let pos = [1, 64, 0];
                    s.with_entity(pos, PANEL, kind, Compound::new());
                    let both = |more| {
                        nbt(&[
                            ("ScrollValue", Tag::Int(7)),
                            ("More", Tag::Int(more)),
                            ("Less", Tag::Int(1)),
                        ])
                    };
                    let state = s.state(PANEL);
                    merge_block_data(&mut s.level(), pos, state, &engine(&both(700)));
                    let mut kept = both(9);
                    kept.remove(&"Less".into());
                    assert_eq!(s.entity_data[&pos], kept);
                });
            },
        );
    }

    /// A kinetic part's figures go by the scroll value it was printed with (its block entity's
    /// `initialize` after `loadWithComponents`): never by its default first, which would break it
    /// beside a line running the other way.
    #[test]
    fn a_printed_part_turns_at_its_printed_setting() {
        use crate::api::kinetics::{Axis, KineticPart, engine_part, register_part};
        use crate::glue::interaction::addon_settings::{ScrollValueSpec, register_scroll_value};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        const MOTOR: &str = "setprobe:motor";
        fn spec() -> ScrollValueSpec {
            ScrollValueSpec::kinetic("Speed", -256, 256, 16)
        }
        isolated_assembly(
            "glue::schematics::hardening_tests::a_printed_part_turns_at_its_printed_setting",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(MOTOR, 0)], |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    r.block_key(MOTOR);
                    let kind = r.block_entity_type(MOTOR).blocks(&[MOTOR]).build();
                    register_part(r, MOTOR, &kind, |q| {
                        let speed = spec().value_in(q.data) as f32;
                        Some(KineticPart::shaft(Axis::X).generating(speed, 8.0))
                    })
                    .unwrap();
                    register_scroll_value(r, MOTOR, &kind, spec()).unwrap();
                });
                let kind = crate::glue::kinetics::kind().unwrap();
                with_test_world(world, || {
                    let pos = [1, 64, 0];
                    s.with_entity(pos, MOTOR, kind, Compound::new());
                    let state = s.state(MOTOR);
                    let speed = || {
                        crate::glue::world::with_world(|w| {
                            w.dims[0].kinetics.solve(&mut Vec::new());
                            w.dims[0].kinetics.speed(pos)
                        })
                        .flatten()
                    };
                    crate::glue::world::note_level(s.level().level, 0);
                    let line = KineticPart::shaft(Axis::X).generating(-16.0, 8.0);
                    crate::glue::world::with_world(|w| {
                        w.set_addon_part(0, [0, 64, 0], Some(engine_part(line)));
                    });
                    assert_eq!(speed(), None);
                    let file = nbt(&[("ScrollValue", Tag::Int(-64))]);
                    merge_block_data(&mut s.level(), pos, state, &engine(&file));
                    // The game tells of the block as it was placed, then of its block entity.
                    let printed = s.entity_data.insert(pos, Compound::new()).unwrap();
                    let empty = s.state("minecraft:air");
                    let view = s.level_view();
                    crate::glue::addon_parts::placed(&view, 0, pos, empty, state, place_flags());
                    s.entity_data.insert(pos, printed);
                    let lv = s.level();
                    let entity = lv.host.block_entity(lv.level, pos).unwrap();
                    crate::glue::addon_parts::entity_came(&mut *lv.host, entity);
                    assert_eq!(speed(), Some(-64.0));
                });
            },
        );
    }

    /// `FilteringBehaviour.isSafeNBT` and `getRequiredItems` on another mod's block: its filter slot
    /// is printed, for the filter item in it.
    #[test]
    fn an_addon_s_filter_is_printed_and_charged() {
        use crate::glue::interaction::addon_filters::{FilterSlotSpec, register_filter_slot};
        use crate::glue::interaction::addon_settings::ValueBoxPlacement;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        const HOPPER: &str = "mymod:hopper";
        isolated_assembly(
            "glue::schematics::hardening_tests::an_addon_s_filter_is_printed_and_charged",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(HOPPER, 0)], |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    r.block_key(HOPPER);
                    let kind = r.block_entity_type(HOPPER).blocks(&[HOPPER]).build();
                    let spec = FilterSlotSpec::new(ValueBoxPlacement::centred());
                    register_filter_slot(r, HOPPER, &kind, spec).unwrap();
                });
                let kind = crate::glue::kinetics::kind().unwrap();
                with_test_world(world, || {
                    let pos = [1, 64, 0];
                    s.with_entity(pos, HOPPER, kind, Compound::new());
                    let state = s.state(HOPPER);
                    assert!(safe_nbt(&*s.level().host, state));
                    for (id, count, charged) in
                        [("create:filter", 1, 1), ("minecraft:cobblestone", 5, 0)]
                    {
                        let slot = [
                            ("Filter", item(id, count)),
                            ("FilterAmount", Tag::Int(3)),
                            ("UpTo", Tag::Byte(0)),
                        ];
                        let mut file = nbt(&slot);
                        let stock = Tag::List(vec![item("minecraft:diamond", 64)]);
                        file.insert("Items".into(), stock);
                        merge_block_data(&mut s.level(), pos, state, &engine(&file));
                        assert_eq!(s.entity_data[&pos], nbt(&slot), "{id}");
                        let held = saved_data::addon_held(&*s.level().host, HOPPER, &file);
                        assert_eq!(held.len(), charged, "{id}");
                        assert!(held.iter().all(|h| h.item == id && h.count == 1));
                        s.entity_data.insert(pos, Compound::new());
                    }
                });
            },
        );
    }

    /// `SidedFilteringBehaviour.read` and `getRequiredItems`: a tunnel takes the filters of its
    /// open sides, and costs each of them.
    #[test]
    fn a_printed_tunnel_is_charged_for_each_open_side() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::hardening_tests::a_printed_tunnel_is_charged_for_each_open_side",
            || {
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[(TUNNEL, 0)],
                    crate::glue::kinetics::register_kinetics,
                );
                crate::glue::world::with_test_world(world, || {
                    use create_engine::kinetics::Dir;
                    let side = |d: Dir, id: &str| {
                        Tag::compound([("Side", Tag::Int(d.index())), ("Filter", item(id, 1))])
                    };
                    let state = s.state(TUNNEL);
                    let lv = s.level();
                    let turn = (Mirror::None, Rotation::None);
                    let held = |sides: Vec<Tag>| {
                        let mut data = engine(&nbt(&[("Filters", Tag::List(sides))]));
                        saved_data::adopt(
                            &lv,
                            Block::BrassTunnel,
                            state,
                            [0, 64, 0],
                            turn,
                            &mut data,
                            &Cell::new(0),
                        );
                        let Tag::Compound(data) = body::to_game(&data) else {
                            unreachable!()
                        };
                        let held = saved_data::held(&*lv.host, Block::BrassTunnel, &data);
                        let held = held.into_iter().map(|h| (h.item, h.count));
                        held.collect::<Vec<_>>()
                    };
                    let one = |id: &str, n| (id.to_owned(), n);
                    let (filter, package) = ("create:filter", "create:package_filter");
                    let both = vec![side(Dir::North, filter), side(Dir::South, filter)];
                    assert_eq!(held(both), [one(filter, 2)]);
                    let mixed = vec![side(Dir::North, filter), side(Dir::South, package)];
                    assert_eq!(held(mixed), [one(filter, 1), one(package, 1)]);
                    let shut = vec![side(Dir::East, filter), side(Dir::Up, filter)];
                    assert_eq!(held(shut), []);
                    let twice = vec![side(Dir::North, filter), side(Dir::North, package)];
                    assert_eq!(held(twice), [one(filter, 1)]);
                    let plain = vec![side(Dir::North, "minecraft:diamond")];
                    assert_eq!(held(plain), []);
                });
            },
        );
    }

    #[test]
    fn a_printed_copycat_keeps_its_material_and_another_mods_block_its_own_keys() {
        let field = |k: &str| (k.into(), Tag::Int(1));
        let keys = |tagged, block, file: &[&str]| {
            let mut data: Compound = file.iter().map(|k| field(k)).collect();
            saved_data::keep_printed(block, (tagged, tagged), &mut data, |_| true);
            let mut keys: Vec<_> = data.keys().map(|k| k.to_string_lossy()).collect();
            keys.sort();
            keys
        };
        let file = [
            "CopycatItem",
            "CopycatMaterial",
            "Bearing",
            "Speeds",
            "theirs",
        ];
        let kept = ["CopycatItem", "CopycatMaterial"];
        assert_eq!(keys(false, Block::CopycatPanel, &file), kept);
        assert_eq!(
            keys(true, Block::CopycatStep, &file),
            ["CopycatItem", "CopycatMaterial", "theirs"]
        );
    }

    /// What a ghost is told of a Java file's bracket and copycat, turned with the schematic.
    #[test]
    fn a_ghost_shows_the_bracket_and_material_its_file_has() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        const SHAFT: &str = "create:shaft[axis=y,waterlogged=false]";
        isolated_assembly(
            "glue::schematics::hardening_tests::a_ghost_shows_the_bracket_and_material_its_file_has",
            || {
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[(SHAFT, 0)],
                    crate::glue::kinetics::register_kinetics,
                );
                crate::glue::world::with_test_world(world, || {
                    let lv = s.level();
                    let host: &dyn Host = &*lv.host;
                    let mirrored = (Mirror::FrontBack, Rotation::None);
                    let own = sch::Nbt::compound([
                        ("Wooden", sch::Nbt::Byte(1)),
                        ("AlongFirst", sch::Nbt::Byte(1)),
                        ("Facing", sch::Nbt::Int(5)),
                        ("Kind", sch::Nbt::Int(2)),
                    ]);
                    let file = sch::Nbt::compound([("BracketState", own)]);
                    let told = saved_data::shown(host, lv.level, Block::Shaft, mirrored, file);
                    let bracket =
                        "create:wooden_bracket[axis_along_first=true,facing=west,type=shaft]";
                    let bracket = Tag::String(bracket.into());
                    assert_eq!(told.get(&"Bracket".into()), Some(&bracket));
                    let bare = sch::Nbt::compound([]);
                    let told =
                        saved_data::shown(host, lv.level, Block::CopycatStep, mirrored, bare);
                    assert_eq!(told.get(&"Material".into()), Some(&Tag::String("".into())));
                });
            },
        );
    }

    /// Another mod's block acting as one of Create's prints as Create's (`writeSafe`): what else
    /// its file holds, its own key or a stack, is not printed unless the mod tags it
    /// `create:safe_nbt`, which keeps its own keys too.
    #[test]
    fn a_printed_alias_keeps_its_own_keys_only_when_tagged() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        const PLAIN: &str = "mymod:plain_deployer[axis_along_first=true,facing=north]";
        const SAFE: &str = "mymod:safe_deployer[axis_along_first=true,facing=north]";
        isolated_assembly(
            "glue::schematics::hardening_tests::a_printed_alias_keeps_its_own_keys_only_when_tagged",
            || {
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[(DEPLOYER, 0), (PLAIN, 0), (SAFE, 0)],
                    |r| {
                        crate::glue::kinetics::register_kinetics(r);
                        for name in ["mymod:plain_deployer", "mymod:safe_deployer"] {
                            states::add_alias(r, name, Block::Deployer).unwrap();
                        }
                    },
                );
                s.tag_block("create:safe_nbt", SAFE);
                let mut file = filtered(DEPLOYER, item("minecraft:diamond", 1), &[]);
                let stack = item("minecraft:diamond_block", 64);
                file.insert("Items".into(), Tag::List(vec![stack]));
                file.insert("MyModCharge".into(), Tag::Int(7));
                with_test_world(world, || {
                    let mut print = |x: i32, name: &str| {
                        let pos = [x, 64, 0];
                        s.place(pos, name);
                        s.set_entity_kind(pos, crate::glue::kinetics::kind().unwrap());
                        s.entity_data.insert(pos, Compound::new());
                        let state = s.state(name);
                        merge_block_data(&mut s.level(), pos, state, &engine(&file));
                        let saved = s.entity_data[&pos].clone();
                        let mut keys: Vec<_> = saved.keys().map(|k| k.to_string_lossy()).collect();
                        keys.sort();
                        (saved, keys)
                    };
                    let (create, kept) = print(1, DEPLOYER);
                    assert!(create.contains_key(&"Filter".into()), "{create:?}");
                    let (plain, plain_keys) = print(2, PLAIN);
                    assert_eq!(plain_keys, kept, "untagged: {plain:?}");
                    assert_eq!(plain.get(&"Filter".into()), create.get(&"Filter".into()));
                    for key in ["Items", "MyModCharge"] {
                        assert!(!plain.contains_key(&key.into()), "untagged keeps {key}");
                    }
                    let (safe, _) = print(3, SAFE);
                    assert_eq!(safe.get(&"Filter".into()), create.get(&"Filter".into()));
                    assert_eq!(safe.get(&"MyModCharge".into()), Some(&Tag::Int(7)));
                });
            },
        );
    }

    /// What a block tagged `create:safe_nbt` prints is the port's own and counted: Java's keys
    /// beside it, which nothing was paid for, are not read again.
    #[test]
    fn a_tagged_block_s_java_keys_give_nothing() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        const SHAFT: &str = "create:shaft[axis=x,waterlogged=false]";
        const AT: [i32; 3] = [4, 64, 4];
        isolated_assembly(
            "glue::schematics::hardening_tests::a_tagged_block_s_java_keys_give_nothing",
            || {
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[(SHAFT, 0)],
                    crate::glue::kinetics::register_kinetics,
                );
                s.tag_block("create:safe_nbt", SHAFT);
                with_test_world(world, || {
                    let kind = crate::glue::kinetics::kind().unwrap();
                    s.with_entity(AT, SHAFT, kind, Compound::new());
                    let name = ("Name", Tag::String("create:wooden_bracket".into()));
                    let file = Compound::from([("Bracket".into(), Tag::compound([name]))]);
                    let state = s.state(SHAFT);
                    merge_block_data(&mut s.level(), AT, state, &engine(&file));
                    let saved = &s.entity_data[&AT];
                    let marker = crate::glue::entity_data::MARKER;
                    assert!(saved.contains_key(&marker.into()), "{saved:?}");
                });
            },
        );
    }

    /// `ScrollValueBehaviour.isSafeNBT`: a pump that turns by itself prints with its setting, kept
    /// to its range, and turns at it.
    #[test]
    fn a_printed_pump_that_turns_by_itself_keeps_its_setting() {
        use crate::glue::own_speed::tests::{PUMP, register, states};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::hardening_tests::a_printed_pump_that_turns_by_itself_keeps_its_setting",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &states(), register);
                with_test_world(world, || {
                    let level = s.level_as(0, "minecraft:overworld").level;
                    crate::glue::world::note_level(level, 0);
                    s.entity_block(PUMP, *crate::glue::own_speed::tests::KIND.get().unwrap());
                    let pos = [1, 64, 0];
                    crate::glue::deployer_clicks::place(&mut s, pos, PUMP);
                    // The test game names no other mod's.
                    s.set_entity_kind(pos, crate::glue::kinetics::kind().unwrap());
                    for (written, kept) in [(64, 64), (9999, 256)] {
                        let file = Compound::from([
                            ("ScrollValue".into(), Tag::Int(written)),
                            ("Energy".into(), Tag::Int(7)),
                            ("Limit".into(), Tag::Int(written)),
                        ]);
                        let state = s.state(PUMP);
                        merge_block_data(&mut s.level(), pos, state, &engine(&file));
                        let data = &s.entity_data[&pos];
                        assert_eq!(data.get(&"ScrollValue".into()), Some(&Tag::Int(kept)));
                        assert!(!data.contains_key(&"Energy".into()));
                        // Its second setting's, by its own range.
                        let limit = Tag::Int(written.min(100));
                        assert_eq!(data.get(&"Limit".into()), Some(&limit));
                        let speed = crate::glue::world::with_world(|w| {
                            w.tick(0, &mut Vec::new());
                            w.speed(0, pos)
                        });
                        assert_eq!(speed.flatten(), Some(kept as f32));
                    }
                });
            },
        );
    }

    /// Whether a string in `data`, however deep, is `text`.
    fn says(data: Compound, text: &str) -> bool {
        fn within(tag: &Tag, text: &str) -> bool {
            match tag {
                Tag::String(s) => s.to_string_lossy() == text,
                Tag::List(list) => list.iter().any(|t| within(t, text)),
                Tag::Compound(c) => c.values().any(|t| within(t, text)),
                _ => false,
            }
        }
        within(&Tag::Compound(data), text)
    }

    /// #1279: `BlockHelper.prepareBlockEntityData` keeps all of a tagged block's data. The tag is
    /// the only way in.
    #[test]
    fn a_data_pack_that_tags_creates_own_block_has_it_printed_whole() {
        let stack = || item("minecraft:diamond_block", 64);
        let file = || {
            Compound::from([
                ("Items".into(), Tag::List(vec![stack()])),
                ("DeployerState".into(), Tag::compound([("Held", stack())])),
                ("Theirs".into(), stack()),
                ("Speeds".into(), Tag::Int(1)),
                (
                    "Tanks".into(),
                    Tag::List(vec![Tag::compound([(
                        "FluidName",
                        Tag::String("no:such".into()),
                    )])]),
                ),
            ])
        };
        // Create tags these itself, and a pack changes nothing.
        let own = || {
            create_engine::Block::ALL
                .iter()
                .filter(|&&b| b.has_safe_nbt())
        };
        assert_eq!(own().count(), 25);
        for &block in own() {
            let mut data = file();
            saved_data::keep_printed(block, (true, false), &mut data, |_| true);
            assert!(!says(data, "minecraft:diamond_block"), "{block:?}");
        }
        for block in [Block::Deployer, Block::SmartFluidPipe, Block::FluidTank] {
            let print = |tagged| {
                let mut data = file();
                saved_data::keep_printed(block, (tagged, false), &mut data, |_| false);
                data
            };
            assert!(!says(print(false), "minecraft:diamond_block"), "{block:?}");
            let whole = print(true);
            for key in ["Items", "DeployerState", "Theirs"] {
                let key = key.into();
                assert_eq!(whole.get(&key), file().get(&key), "{block:?}");
            }
            assert!(!whole.contains_key(&"Speeds".into()));
            assert!(says(file(), "no:such") && !says(whole, "no:such"));
        }
    }

    /// #1279: a tank's contents stay in the print for one that is tagged; its windows are settled.
    #[test]
    fn only_a_tagged_tank_is_printed_with_its_fluid() {
        use create_engine::schematic::Nbt;
        let mut data = Nbt::compound([(
            "FluidTank",
            Nbt::compound([(
                "Contents",
                Nbt::compound([
                    ("FluidName", Nbt::String("minecraft:water".into())),
                    ("Amount", Nbt::Int(5000)),
                    ("Size", Nbt::Int(1)),
                    ("Height", Nbt::Int(1)),
                    ("Window", Nbt::Byte(1)),
                ]),
            )]),
        )]);
        saved_data::settle_groups(vec![([[0; 3]; 2], Block::FluidTank, &mut data)]);
        let Tag::Compound(data) = body::to_game(&data) else {
            unreachable!()
        };
        let print = |tagged| {
            let mut data = data.clone();
            saved_data::keep_printed(Block::FluidTank, (tagged, false), &mut data, |_| true);
            data
        };
        let window = Tag::compound([("Window", Tag::Byte(1))]);
        assert_eq!(print(false), Compound::from([("FluidTank".into(), window)]));
        let holds = |n| {
            let contents = Tag::compound([
                ("FluidName", Tag::String("minecraft:water".into())),
                ("Amount", Tag::Int(n)),
                ("Window", Tag::Byte(1)),
            ]);
            let tank = [("Window", Tag::Byte(1)), ("Contents", contents)];
            Compound::from([("FluidTank".into(), Tag::compound(tank))])
        };
        assert_eq!(print(true), holds(5000));
        // One that says it leads a tank of 3x3x32, or is part of one elsewhere, holds what one does.
        let mut over = holds(i32::MAX);
        if let Some(Tag::Compound(tank)) = over.get_mut(&"FluidTank".into()) {
            tank.insert("Controller".into(), Tag::IntArray(vec![1, 2, 3]));
            if let Some(Tag::Compound(contents)) = tank.get_mut(&"Contents".into()) {
                contents.insert("Size".into(), Tag::Int(3));
                contents.insert("Height".into(), Tag::Int(32));
            }
        }
        saved_data::keep_printed(Block::FluidTank, (true, false), &mut over, |_| true);
        assert_eq!(over, holds(8000));
    }

    /// A printed block shows the filter it printed with, as one set by hand does.
    #[test]
    fn a_printed_filter_is_shown() {
        use crate::glue::logistics::FILTER_SHOWN;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::hardening_tests::a_printed_filter_is_shown",
            || {
                let shown: Vec<_> = FILTERED.into_iter().chain([ROLLER]).collect();
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &shown.iter().map(|s| (*s, 0)).collect::<Vec<_>>(),
                    crate::glue::kinetics::register_kinetics,
                );
                s.tag_block("create:safe_nbt", FUNNEL);
                with_test_world(world, || {
                    // The pipe's and the hatch's reach their clients in a level's tick.
                    let shown = shown.into_iter().filter(|s| ![PIPE, HATCH].contains(s));
                    for (x, state) in (1..).zip(shown) {
                        let pos = [x, 64, 0];
                        s.place(pos, state);
                        s.set_entity_kind(pos, crate::glue::kinetics::kind().unwrap());
                        s.entity_data.insert(pos, Compound::new());
                        let mode = if state == ROLLER {
                            vec![("ScrollValue", Tag::Int(0))]
                        } else {
                            Vec::new()
                        };
                        let data = filtered(state, item("minecraft:diamond", 1), &mode);
                        let block_state = s.state(state);
                        let mut lv = s.level();
                        merge_block_data(&mut lv, pos, block_state, &engine(&data));
                        crate::glue::entity_data::load(&mut lv, [0, 0], false);
                        let gem = Tag::String("minecraft:diamond".into());
                        let data = &s.entity_data[&pos];
                        if state == TUNNEL {
                            let Some(Tag::List(sides)) = data.get(&"SideFilters".into()) else {
                                panic!("no side filters: {data:?}")
                            };
                            assert_eq!(sides.iter().filter(|t| **t == gem).count(), 1);
                        } else {
                            assert_eq!(data.get(&FILTER_SHOWN.into()), Some(&gem), "{state}");
                        }
                    }
                });
            },
        );
    }

    #[test]
    fn a_printed_block_without_creates_part_keeps_every_key() {
        printing(
            "a_printed_block_without_creates_part_keeps_every_key",
            |print| {
                let data = nbt(&[("Speeds", Tag::Int(1)), ("Over", Tag::Int(2))]);
                assert_eq!(print("minecraft:stone", &data), data);
            },
        );
    }

    #[test]
    fn a_printed_block_takes_nothing_else_from_its_file() {
        printing(
            "a_printed_block_takes_nothing_else_from_its_file",
            |print| {
                let entry = Tag::List(vec![Tag::compound([("running", Tag::Byte(1))])]);
                let mut hostile: Compound = crate::glue::SUBSYSTEMS
                    .iter()
                    .flat_map(|s| s.synced_keys())
                    .map(|k| ((*k).into(), Tag::Int(i32::MAX)))
                    .collect();
                for key in ["Bearing", "Piston", "Lift", "ElevatorContact", "Items"] {
                    hostile.insert(key.into(), entry.clone());
                }
                let bracket = Tag::compound([("Kind", Tag::Int(9))]);
                hostile.insert("BracketState".into(), bracket);
                hostile.insert("Transmit".into(), Tag::Int(15));
                hostile.insert("DepotState".into(), item("minecraft:diamond", 64));
                for k in ["State", "ChangeTimer", "ScrollValue", "ScrollOption"] {
                    hostile.insert(k.into(), Tag::Int(i32::MAX));
                }
                for k in ["ChassisRange", "FilterAmount", "TransferCooldown"] {
                    hostile.insert(k.into(), Tag::Int(i32::MIN));
                }
                let clipboard = item("minecraft:diamond", 64);
                hostile.insert("ClipboardItem".into(), clipboard);
                let tank = [("Size", Tag::Int(3)), ("Height", Tag::Int(32))];
                hostile.insert("CreativeTank".into(), Tag::compound(tank));
                for state in [
                    FUNNEL, LINK, LEVER, REPEATER, PLACARD, CLIPBOARD, TANK, BEARING, CHASSIS,
                ] {
                    let saved = print(state, &hostile);
                    let int = |k: &str| match saved.get(&k.into()) {
                        Some(Tag::Int(v)) => Some(*v),
                        _ => None,
                    };
                    for key in [
                        "Bearing",
                        "Piston",
                        "Lift",
                        "ElevatorContact",
                        "BracketState",
                        "DepotState",
                        "Items",
                    ] {
                        assert!(!saved.contains_key(&key.into()), "{state} {key}");
                    }
                    match state {
                        FUNNEL => {
                            assert!(int("FilterAmount").is_none_or(|n| (0..=255).contains(&n)));
                            assert!(int("TransferCooldown").is_none_or(|n| n >= 0));
                        }
                        LINK => assert_eq!(int("Transmit"), Some(0)),
                        LEVER => {
                            assert_eq!((int("State"), int("ChangeTimer")), (Some(15), Some(15)))
                        }
                        REPEATER => assert_eq!(int("ScrollValue"), Some(72_000)),
                        CLIPBOARD => assert_eq!(
                            saved.get(&"ClipboardItem".into()),
                            Some(&item("create:clipboard", 1))
                        ),
                        TANK => {
                            let Some(Tag::Compound(c)) = saved.get(&"CreativeTank".into()) else {
                                panic!("no tank")
                            };
                            let size = [c.get(&"Size".into()), c.get(&"Height".into())];
                            assert_eq!(size, [None; 2]);
                        }
                        BEARING => assert_eq!(int("ScrollOption"), Some(2)),
                        CHASSIS => assert_eq!(int("ChassisRange"), Some(1)),
                        _ => {}
                    }
                }
            },
        );
    }

    #[test]
    fn a_printed_clipboard_keeps_its_pages_and_no_copied_settings() {
        let clipboard = |content: &[(&str, Tag)]| {
            let content = Tag::compound(content.iter().cloned());
            let custom = Tag::compound([("create:clipboard_content", content)]);
            let components = Tag::compound([("minecraft:custom_data", custom)]);
            let mut stack = item("create:clipboard", 1);
            if let Tag::Compound(c) = &mut stack {
                c.insert("components".into(), components);
            }
            stack
        };
        let written = ("type", Tag::String("written".into()));
        let filter = Tag::compound([("Filter", item("create:filter", 1))]);
        let mut data = nbt(&[(
            "ClipboardItem",
            clipboard(&[written.clone(), ("copied_values", filter)]),
        )]);
        saved_data::keep_printed(Block::Clipboard, (true, false), &mut data, |_| true);
        assert_eq!(data, nbt(&[("ClipboardItem", clipboard(&[written]))]));
    }

    #[test]
    fn a_printed_block_holds_what_was_charged_whatever_its_item_is() {
        printing(
            "a_printed_block_holds_what_was_charged_whatever_its_item_is",
            |print| {
                for (state, key, id) in [
                    (PLACARD, "PlacardItem", "minecraft:diamond"),
                    (FUNNEL, "Filter", "create:filter"),
                ] {
                    let mut odd: Vec<Tag> = [i32::MIN, -1, 0, 1, 64, 99, 1000, i32::MAX]
                        .map(|n| item(id, n))
                        .into();
                    odd.extend([
                        item("minecraft:air", 1),
                        item("nobody:nothing", 1),
                        item("not an id", 1),
                        Tag::compound([("id", Tag::String(id.into()))]),
                        Tag::compound([("count", Tag::Int(1))]),
                        Tag::Compound(Compound::new()),
                        Tag::compound([
                            ("id", Tag::String(id.into())),
                            ("count", Tag::String("1".into())),
                        ]),
                        Tag::String(id.into()),
                        Tag::Int(1),
                        Tag::List(vec![item(id, 1)]),
                    ]);
                    for tag in odd {
                        print(state, &nbt(&[(key, tag)]));
                    }
                }
            },
        );
    }

    /// Files as Java Create saves them, honest and hostile: the print holds what was charged
    /// (`printing` compares the two), and only what Create's `read` takes.
    #[test]
    fn a_java_file_prints_its_settings_and_nothing_unpaid() {
        printing(
            "a_java_file_prints_its_settings_and_nothing_unpaid",
            |print| {
                let mut java = |block, state, fields: &[(&str, Tag)]| {
                    let mut data = engine(&nbt(fields));
                    create_engine::schematic_java::adopt(block, &mut data);
                    let Tag::Compound(data) = body::to_game(&data) else {
                        unreachable!()
                    };
                    print(state, &data)
                };
                let scroll = |v| ("ScrollValue", Tag::Int(v));
                for (v, range) in [(5, 5), (i32::MIN, 1), (i32::MAX, 16)] {
                    let saved = java(Block::LinearChassis, CHASSIS, &[scroll(v)]);
                    assert_eq!(saved.get(&"ChassisRange".into()), Some(&Tag::Int(range)));
                }
                let running = ("Running", Tag::Byte(1));
                let saved = java(Block::MechanicalBearing, BEARING, &[scroll(1), running]);
                assert_eq!(saved.get(&"ScrollOption".into()), Some(&Tag::Int(1)));
                assert!(!saved.contains_key(&"Running".into()));
                for n in [i32::MIN, 0, 1, 64, 1000] {
                    java(
                        Block::Placard,
                        PLACARD,
                        &[("Item", item("minecraft:diamond", n))],
                    );
                }
                let saved = java(
                    Block::Placard,
                    PLACARD,
                    &[("Item", item("minecraft:diamond", 1))],
                );
                assert_eq!(
                    saved.get(&"PlacardItem".into()),
                    Some(&item("minecraft:diamond", 1))
                );
                let fluid = Tag::compound([("id", Tag::String("minecraft:lava".into()))]);
                let content = Tag::compound([("Fluid", fluid)]);
                let size = ("Size", Tag::Int(i32::MAX));
                let saved = java(
                    Block::CreativeFluidTank,
                    TANK,
                    &[("TankContent", content), size],
                );
                let Some(Tag::Compound(tank)) = saved.get(&"CreativeTank".into()) else {
                    panic!("no tank")
                };
                assert_eq!(
                    tank.get(&"FluidName".into()),
                    Some(&Tag::String("minecraft:lava".into()))
                );
                assert!(!tank.contains_key(&"Size".into()));
            },
        );
    }

    /// `CopycatBlockEntity.read` drops a material its item doesn't give before the cannon asks
    /// what it costs, and `transform` turns the one it keeps.
    #[test]
    fn a_copycat_is_charged_for_and_turned_only_with_a_material_its_item_gives() {
        copycats(
            "a_copycat_is_charged_for_and_turned_only_with_a_material_its_item_gives",
            |s| {
                let state = s.state(PANEL);
                let lv = s.level();
                let held = |material: Tag, id: &str, turn| {
                    let mut stack = item(id, 1);
                    if let Tag::Compound(c) = &mut stack {
                        c.insert("components".into(), Tag::compound([("x", Tag::Int(1))]));
                    }
                    let mut data = engine(&nbt(&[("Item", stack), ("Material", material)]));
                    let block = Block::CopycatPanel;
                    saved_data::adopt(
                        &lv,
                        block,
                        state,
                        [0, 64, 0],
                        turn,
                        &mut data,
                        &Cell::new(0),
                    );
                    let Tag::Compound(c) = body::to_game(&data) else {
                        unreachable!()
                    };
                    let held = saved_data::held(&*lv.host, block, &c);
                    assert_eq!(!held.is_empty(), c.contains_key(&"CopycatMaterial".into()));
                    let text = data.get("CopycatMaterial").and_then(sch::Nbt::text);
                    (
                        held.into_iter().next().map(|h| h.item),
                        text.map(str::to_owned),
                    )
                };
                let java = |name: &str, axis: &str| {
                    let props = Tag::compound([("axis", Tag::String(axis.into()))]);
                    Tag::compound([("Name", Tag::String(name.into())), ("Properties", props)])
                };
                let portal = "minecraft:nether_portal";
                let still = (Mirror::None, Rotation::None);
                let quarter = (Mirror::None, Rotation::Clockwise90);
                let paid = |text: &str| (Some("minecraft:coal".to_owned()), Some(text.to_owned()));
                let [x, z] = ["x", "z"].map(|a| format!("{portal}[axis={a}]"));
                assert_eq!(held(java(portal, "x"), "minecraft:coal", still), paid(&x));
                assert_eq!(held(java(portal, "x"), "minecraft:coal", quarter), paid(&z));
                let text = Tag::String(x.as_str().into());
                assert_eq!(held(text, "minecraft:coal", quarter), paid(&z));
                for (material, id) in [
                    (java(portal, "x"), "minecraft:diamond"),
                    (java(portal, "x"), "nobody:nothing"),
                    (java("minecraft:stone", "x"), "minecraft:coal"),
                    (java("nobody:nothing", "x"), "minecraft:coal"),
                    (java("[[,=", "]"), "minecraft:coal"),
                    (Tag::String("[".into()), "minecraft:coal"),
                    (Tag::Int(1), "minecraft:coal"),
                ] {
                    assert_eq!(held(material, id, quarter), (None, None));
                }
            },
        );
    }

    /// `CopycatBlock.onRemove` runs as the block changes, before the new one reads its data.
    #[test]
    fn a_copycat_printed_over_the_other_kind_keeps_its_item_and_drops_the_old_one() {
        use crate::glue::copycat::Copycats;
        copycats(
            "a_copycat_printed_over_the_other_kind_keeps_its_item_and_drops_the_old_one",
            |s| {
                let pos = [0, 64, 0];
                let data = |count| {
                    let material = Tag::String("minecraft:nether_portal[axis=x]".into());
                    let item = item("minecraft:coal", count);
                    nbt(&[("CopycatItem", item), ("CopycatMaterial", material)])
                };
                let ids = [PANEL, STEP].map(|n| states::id(s.state(n)).unwrap());
                let flags = place_flags();
                s.place(pos, PANEL);
                Copycats.load_entity(&mut s.level(), pos, Block::CopycatPanel, &data(1));
                s.place(pos, STEP);
                Copycats.block_changed(0, pos, ids[0], ids[1], flags);
                Copycats.load_entity(&mut s.level(), pos, Block::CopycatStep, &data(2));
                Copycats.level_tick(&mut s.level());
                assert_eq!(s.dropped.iter().map(|d| d.1).collect::<Vec<_>>(), [1]);
                let mut out = crate::glue::entity_data::Entities::new();
                Copycats.save_entities(&s.level(), [0, 0], &mut out);
                assert_eq!(out.get(&pos), Some(&data(2)));
            },
        );
    }

    const PANEL: &str = "create:copycat_panel[facing=up,waterlogged=false]";
    const STEP: &str = "create:copycat_step[facing=south,half=bottom,waterlogged=false]";

    /// A level with both copycats, where coal gives the material `minecraft:nether_portal`.
    fn copycats(test: &str, run: impl FnOnce(&mut crate::glue::trains::test_server::TestServer)) {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            &format!("glue::schematics::hardening_tests::{test}"),
            || {
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[(PANEL, 0), (STEP, 0)],
                    crate::glue::kinetics::register_kinetics,
                );
                const PORTAL: &str = "minecraft:nether_portal[axis=x]";
                s.tag_block("create:copycat_allow", PORTAL);
                let coal = crate::platform::Identifier::parse("minecraft:coal").unwrap();
                let coal = crate::platform::prelude::ItemsHost::item_key(&s, &coal).unwrap();
                s.block_items.push((s.state(PORTAL).block(), coal));
                crate::glue::world::with_test_world(world, || run(&mut s));
            },
        );
    }

    #[test]
    fn what_a_printed_block_holds_is_charged() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::hardening_tests::what_a_printed_block_holds_is_charged",
            || {
                let (s, _world) =
                    TestServer::with_carts(&[], crate::glue::kinetics::register_kinetics);
                let named = |id: &str, custom: &[(&str, Tag)], name: Option<&str>| {
                    let mut components = Compound::new();
                    if !custom.is_empty() {
                        let custom = Tag::compound(custom.iter().cloned());
                        components.insert("minecraft:custom_data".into(), custom);
                    }
                    if let Some(name) = name {
                        components.insert("minecraft:custom_name".into(), Tag::String(name.into()));
                    }
                    let mut stack = item(id, 1);
                    if let Tag::Compound(c) = &mut stack
                        && !components.is_empty()
                    {
                        c.insert("components".into(), Tag::Compound(components));
                    }
                    stack
                };
                let stack = |t: &Tag| match t {
                    Tag::Compound(c) => ItemStack::from_nbt(&s, c).unwrap(),
                    _ => unreachable!(),
                };
                let held = |b, k, t: &Tag| {
                    let mut held = saved_data::held(&s, b, &nbt(&[(k, t.clone())]));
                    assert!(held.len() < 2);
                    held.pop()
                };
                let pays = |h: &cn::Held, t: &Tag| saved_data::pays(&s, &h.like)(&stack(t));

                let plain = named("minecraft:diamond", &[], None);
                let gem = named("minecraft:diamond", &[], Some("gem"));
                let h = held(Block::Placard, "PlacardItem", &gem).unwrap();
                assert_eq!((h.item.as_str(), h.count), ("minecraft:diamond", 1));
                assert!(pays(&h, &gem) && !pays(&h, &plain));
                let many = held(
                    Block::Placard,
                    "PlacardItem",
                    &item("minecraft:diamond", 64),
                );
                assert_eq!(many.unwrap().count, 64);

                let h = held(Block::CopycatPanel, "CopycatItem", &gem).unwrap();
                assert!(pays(&h, &plain));

                let set = [("create:filter_items_blacklist", Tag::Byte(1))];
                let filter = named("create:filter", &set, None);
                let h = held(Block::BrassFunnel, "Filter", &filter).unwrap();
                assert!(pays(&h, &named("create:filter", &[], None)));
                assert!(!pays(&h, &named("create:filter", &[], Some("mine"))));
                assert_eq!(held(Block::BrassFunnel, "Filter", &plain), None);
            },
        );
    }

    #[test]
    fn a_printed_entitys_stacks_are_charged_exactly() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::hardening_tests::a_printed_entitys_stacks_are_charged_exactly",
            || {
                let (s, _world) =
                    TestServer::with_carts(&[], crate::glue::kinetics::register_kinetics);
                let stack = |id: &str, count, components: &[(&str, Tag)]| {
                    let mut stack = item(id, count);
                    if let Tag::Compound(c) = &mut stack
                        && !components.is_empty()
                    {
                        let components = Tag::compound(components.iter().cloned());
                        c.insert("components".into(), components);
                    }
                    stack
                };
                let name = ("minecraft:custom_name", Tag::String("gem".into()));
                let damage = ("minecraft:damage", Tag::Int(3));
                let data = ("minecraft:custom_data", Tag::compound([("a", Tag::Int(1))]));
                let gem = stack("minecraft:diamond", 64, &[name.clone(), data]);
                let coal = stack("minecraft:coal", 1, std::slice::from_ref(&damage));
                let stand = nbt(&[
                    ("id", Tag::String("minecraft:armor_stand".into())),
                    (
                        "equipment",
                        Tag::compound([
                            ("mainhand", gem),
                            ("offhand", stack("made:up", 64, &[])),
                            ("head", coal.clone()),
                        ]),
                    ),
                ]);
                let mut stand = body::to_engine(&Tag::Compound(stand));
                let requirement =
                    cn::entity_requirement(&mut stand, |t| saved_data::read_stack(&s, t));
                let Requirement::Stacks(held) = requirement else {
                    panic!("not printed")
                };
                let [own, gem, worn] = held.as_slice() else {
                    panic!("{held:?}")
                };
                assert_eq!((own.count, &own.like), (1, &Like::Item));
                assert_eq!((gem.item.as_str(), gem.count), ("minecraft:diamond", 64));
                let pays = |h: &cn::Held, t: &Tag| {
                    let Tag::Compound(c) = t else { return false };
                    saved_data::pays(&s, &h.like)(&ItemStack::from_nbt(&s, c).unwrap())
                };
                assert!(pays(gem, &stack("minecraft:diamond", 1, &[name])));
                assert!(!pays(gem, &item("minecraft:diamond", 1)));
                assert!(pays(worn, &coal) && !pays(worn, &item("minecraft:coal", 1)));
                assert_eq!(stand.get("equipment").unwrap().get("offhand"), None);
            },
        );
    }

    #[test]
    fn stacks_pay_as_their_saved_components_match() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        fn saved(s: &TestServer, stack: &ItemStack, filter: bool) -> Compound {
            let Some(Tag::Compound(mut all)) =
                (stack.to_nbt(s).unwrap()).remove(&"components".into())
            else {
                return Compound::new();
            };
            let custom = "minecraft:custom_data".into();
            if filter && let Some(Tag::Compound(c)) = all.get_mut(&custom) {
                c.remove(&"create:filter_items_blacklist".into());
                if c.is_empty() {
                    all.remove(&custom);
                }
            }
            all
        }
        isolated_assembly(
            "glue::schematics::hardening_tests::stacks_pay_as_their_saved_components_match",
            || {
                let (s, _world) =
                    TestServer::with_carts(&[], crate::glue::kinetics::register_kinetics);
                let custom = |keys: &[&'static str]| {
                    let data = Tag::compound(keys.iter().map(|k| (*k, Tag::Byte(1))));
                    ("minecraft:custom_data", data)
                };
                let name = ("minecraft:custom_name", Tag::String("gem".into()));
                let damage = |n| ("minecraft:damage", Tag::Int(n));
                let set = "create:filter_items_blacklist";
                let stacks: Vec<ItemStack> = [
                    vec![],
                    vec![name.clone()],
                    vec![damage(0)],
                    vec![damage(3)],
                    vec![name.clone(), damage(3)],
                    vec![("!minecraft:damage", Tag::Compound(Compound::new()))],
                    vec![custom(&[])],
                    vec![custom(&["a"])],
                    vec![custom(&[set])],
                    vec![custom(&["a", set])],
                    vec![name, custom(&[set])],
                ]
                .into_iter()
                .map(|components| {
                    let Tag::Compound(mut c) = item("minecraft:coal", 1) else {
                        unreachable!()
                    };
                    c.insert("components".into(), Tag::compound(components));
                    ItemStack::from_nbt(&s, &c).unwrap()
                })
                .collect();
                for wanted in &stacks {
                    let nbt = Tag::Compound(wanted.to_nbt(&s).unwrap());
                    let nbt = || Packed::new(&body::to_engine(&nbt));
                    for (filter, like) in
                        [(false, Like::Exact(nbt())), (true, Like::Partial(nbt()))]
                    {
                        let pays = saved_data::pays(&s, &like);
                        for stack in &stacks {
                            let same = saved(&s, wanted, filter) == saved(&s, stack, filter);
                            assert_eq!(pays(stack), same, "{like:?} {stack:?}");
                        }
                    }
                }
            },
        );
    }

    use crate::platform::{Overanswered, TransactionContext, TransactionError};

    /// 64 coal, of which it gives `.0` in all, one at a time: a furnace's fuel and a mechanical
    /// crafter's items stay in.
    struct Coal(std::sync::atomic::AtomicU32, ItemResource);

    impl ResourceHandler<ItemResource> for Coal {
        fn size(&self, _: &mut dyn ServerHost) -> usize {
            1
        }
        fn resource(&self, _: &mut dyn ServerHost, _: usize) -> Option<ItemResource> {
            Some(self.1.clone())
        }
        fn amount(&self, _: &mut dyn ServerHost, _: usize) -> u32 {
            64
        }
        fn capacity(&self, _: &mut dyn ServerHost, _: usize, _: Option<&ItemResource>) -> u32 {
            64
        }
        fn insert_at(
            &self,
            _: &mut dyn ServerHost,
            _: &TransactionContext,
            _: usize,
            _: &ItemResource,
            _: u32,
        ) -> Result<u32, TransactionError<Overanswered>> {
            Ok(0)
        }
        fn extract_at(
            &self,
            _: &mut dyn ServerHost,
            _: &TransactionContext,
            _: usize,
            _: &ItemResource,
            amount: u32,
        ) -> Result<u32, TransactionError<Overanswered>> {
            use std::sync::atomic::Ordering::Relaxed;
            let n = amount.min(self.0.load(Relaxed)).min(1);
            self.0.fetch_sub(n, Relaxed);
            Ok(n)
        }
    }

    /// Slots of one item each that count how often they are read.
    struct Shelf(std::sync::Mutex<(Vec<Option<ItemResource>>, u32)>);

    impl ResourceHandler<ItemResource> for Shelf {
        fn size(&self, _: &mut dyn ServerHost) -> usize {
            self.0.lock().unwrap().0.len()
        }
        fn resource(&self, _: &mut dyn ServerHost, i: usize) -> Option<ItemResource> {
            let mut shelf = self.0.lock().unwrap();
            shelf.1 += 1;
            shelf.0[i].clone()
        }
        fn amount(&self, _: &mut dyn ServerHost, i: usize) -> u32 {
            self.0.lock().unwrap().0[i].is_some().into()
        }
        fn capacity(&self, _: &mut dyn ServerHost, _: usize, _: Option<&ItemResource>) -> u32 {
            64
        }
        fn insert_at(
            &self,
            _: &mut dyn ServerHost,
            _: &TransactionContext,
            _: usize,
            _: &ItemResource,
            _: u32,
        ) -> Result<u32, TransactionError<Overanswered>> {
            Ok(0)
        }
        /// Doesn't undo: only real takes are asked of it with something to give.
        fn extract_at(
            &self,
            _: &mut dyn ServerHost,
            _: &TransactionContext,
            i: usize,
            _: &ItemResource,
            _: u32,
        ) -> Result<u32, TransactionError<Overanswered>> {
            Ok(self.0.lock().unwrap().0[i].take().is_some().into())
        }
    }

    #[test]
    fn a_cannon_reads_whole_inventories_once_until_it_takes() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::hardening_tests::a_cannon_reads_whole_inventories_once_until_it_takes",
            || {
                let (mut s, _world) =
                    TestServer::with_carts(&[], crate::glue::kinetics::register_kinetics);
                let of = |id| ItemResource::of(&packages::body::new_stack(&s, id, 1).unwrap());
                let (coal, gem) = (of("minecraft:coal"), of("minecraft:diamond"));
                let mut slots = vec![Some(coal.clone()); 100];
                slots[7] = Some(gem.clone());
                slots[9] = Some(gem.clone());
                let invs = [Shelf(std::sync::Mutex::new((slots, 0)))];
                let reads = || std::mem::take(&mut invs[0].0.lock().unwrap().1);
                let host = s.level().host;
                let mut stock = Stock::default();
                let filter = packages::body::item_key(&*host, "create:filter").unwrap();
                for _ in 0..1000 {
                    assert_eq!(
                        stock.extract(host, (&invs, 0), filter, |_| true, 1, true),
                        0
                    );
                }
                assert_eq!(reads(), 100);
                let gem = gem.item();
                for (got, read) in [(1, 1), (1, 100 + 1), (0, 100)] {
                    assert_eq!(
                        stock.extract(host, (&invs, 0), gem, |_| true, 1, false),
                        got
                    );
                    assert_eq!(reads(), read);
                }
            },
        );
    }

    /// What the cannon paid from a chest and the block it set down in another column are one change,
    /// whatever a hopper or a player does to the chest: one on disk from before it pays as the world
    /// opens, from what was in it then.
    #[test]
    fn what_a_cannon_took_goes_from_the_chest_on_disk() {
        use crate::glue::kinetics::TYPE;
        use crate::glue::trains::test_server::{SLIME, TestServer, isolated_assembly};
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        const VAULT: &str = "create:item_vault[axis=x,large=false]";
        const CANNON: [i32; 3] = [4, 64, 14];
        const CHEST: [i32; 3] = [4, 64, 15];
        const FAR: [i32; 3] = [4, 64, 17];
        isolated_assembly(
            "glue::schematics::hardening_tests::what_a_cannon_took_goes_from_the_chest_on_disk",
            || {
                let (mut s, world) = TestServer::with_create(
                    &[("create:schematicannon", 0), (VAULT, 0)],
                    &["minecraft:diamond"],
                );
                crate::glue::world::with_test_world(world, || {
                    s.place(CANNON, "create:schematicannon");
                    s.barrel(CHEST, 9);
                    with(0, |d| {
                        d.cannons
                            .insert(CANNON, Cannon::new(CANNON, Options::default()))
                    });
                    let mut left = 9i32;
                    // Each time something else changed the chest since the last shot.
                    for other in [0, 5, -3] {
                        left += other;
                        let stack = s.stack("minecraft:diamond", left as u32);
                        let diamond = stack.item();
                        s.put_slot(CHEST, 0, Some(stack));
                        s.place(FAR, SLIME);
                        let mut lv = s.level();
                        let mut w = World {
                            access: Access::Ordinary,
                            lv: &mut lv,
                            pos: CANNON,
                            found: None,
                            stock: Stock::default(),
                            turn: None,
                            before: None,
                            placed: Vec::new(),
                        };
                        assert_eq!(w.extract(0, diamond, |_| true, 1, false), 1);
                        w.placed.push(FAR);
                        w.settle();
                        changes::publish_landed(&mut lv);
                        left -= 1;
                        assert_eq!(
                            s.barrel_slot(CHEST).map(ItemStack::count),
                            Some(left as u32)
                        );
                        let has = [CANNON, CHEST, FAR].map(|p| changes::has(0, p));
                        assert_eq!(has, [true, false, true], "{left} left");
                    }
                    // The game died with the chest on disk from before the first shot, or from when it
                    // held less than went out of it.
                    changes::reopened();
                    let taken = changes::taken_from(0, CHEST);
                    assert_eq!(taken.iter().map(|t| t.count).collect::<Vec<_>>(), [3]);
                    for (there, stays) in [(9, Some(6)), (2, None)] {
                        let stack = s.stack("minecraft:diamond", there);
                        s.put_slot(CHEST, 0, Some(stack));
                        collect(&mut s.level(), &taken);
                        assert_eq!(s.barrel_slot(CHEST).map(ItemStack::count), stays);
                    }
                    // A worn tool goes back only where one went.
                    let worn = Taken {
                        count: -1,
                        ..taken[0].clone()
                    };
                    for (one, stays) in [
                        (vec![worn.clone()], None),
                        (
                            vec![
                                Taken {
                                    count: 2,
                                    ..taken[0].clone()
                                },
                                worn,
                            ],
                            Some(3),
                        ),
                    ] {
                        let there = stays.map(|_| s.stack("minecraft:diamond", 4));
                        s.put_slot(CHEST, 0, there);
                        collect(&mut s.level(), &one);
                        assert_eq!(s.barrel_slot(CHEST).map(ItemStack::count), stays);
                    }
                    // It goes as the column is brought up to the change, as the game may unload it
                    // within the tick. A store a mod answers for that gives nothing yet pays at the
                    // end of the first tick it is there.
                    s.saves_apart = true;
                    let key = crate::glue::persist::column_key().unwrap();
                    let names = |s: &mut TestServer, chunk, name| {
                        let chunk = crate::platform::Holder::Chunk(chunk);
                        let data = Compound::from([("changed".into(), Tag::Long(name))]);
                        key.set(s, chunk, data).unwrap();
                    };
                    names(&mut s, [0, 1], 1 << 62);
                    let nine = s.stack("minecraft:diamond", 9);
                    let put_right = |s: &mut TestServer, there: Option<ItemStack>| {
                        names(s, [0, 0], 0);
                        s.put_slot(CHEST, 0, there);
                        crate::glue::contraptions::log::put_right(&mut s.level());
                        s.barrel_slot(CHEST).map(ItemStack::count)
                    };
                    assert_eq!(put_right(&mut s, Some(nine.clone())), Some(6));
                    assert_eq!(changes::owed(&s.level()), []);
                    changes::reopened();
                    assert_eq!(put_right(&mut s, None), None);
                    s.unloaded.insert([0, 0]);
                    assert_eq!(changes::owed(&s.level()), []);
                    s.unloaded.clear();
                    s.put_slot(CHEST, 0, Some(nine.clone()));
                    let owed = changes::owed(&s.level());
                    collect(&mut s.level(), &owed);
                    assert_eq!(s.barrel_slot(CHEST).map(ItemStack::count), Some(6));
                    assert_eq!(changes::owed(&s.level()), []);
                    s.container(CHEST, "minecraft:barrel", 1);
                    changes::reopened();
                    assert_eq!(put_right(&mut s, Some(nine)), Some(6));
                    assert_eq!(changes::owed(&s.level()), []);
                    // A vault before its first tick has no slots, only what it was saved with.
                    let saved = |s: &TestServer, slot: i8, count: u32| {
                        let mut c = s.stack("minecraft:diamond", count).to_nbt(s).unwrap();
                        c.insert("Slot".into(), Tag::Byte(slot));
                        Tag::Compound(c)
                    };
                    resolve_block_entity_types([TYPE], |_| Some(())).unwrap();
                    let kind = block_entity_type_key(TYPE).unwrap();
                    let at = [5, 64, 15];
                    let owed = Taken {
                        at,
                        ..taken[0].clone()
                    };
                    let items = vec![saved(&s, 0, 2), saved(&s, 4, 9)];
                    let data = Compound::from([("Items".into(), Tag::List(items))]);
                    s.with_entity(at, VAULT, kind, data);
                    let holds = |s: &TestServer| s.entity_data[&at].get(&"Items".into()).cloned();
                    collect(&mut s.level(), std::slice::from_ref(&owed));
                    assert_eq!(holds(&s), Some(Tag::List(vec![saved(&s, 4, 8)])));
                    let back = Taken {
                        count: -1,
                        ..owed.clone()
                    };
                    collect(&mut s.level(), &[owed, back]);
                    let left = vec![saved(&s, 4, 5), saved(&s, 0, 1)];
                    assert_eq!(holds(&s), Some(Tag::List(left)));
                });
            },
        );
    }

    #[test]
    fn a_cannon_counts_only_what_an_inventory_gives() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::hardening_tests::a_cannon_counts_only_what_an_inventory_gives",
            || {
                let (mut s, _world) =
                    TestServer::with_carts(&[], crate::glue::kinetics::register_kinetics);
                let Tag::Compound(coal) = item("minecraft:coal", 1) else {
                    unreachable!()
                };
                let coal = ItemStack::from_nbt(&s, &coal).unwrap();
                for (gives, asked) in [(0, 1), (3, 4), (4, 4)] {
                    for simulate in [true, false] {
                        let coal = Coal(gives.into(), ItemResource::of(&coal));
                        let item = coal.1.item();
                        let host = s.level().host;
                        let got = extract(host, &coal, 0..1, item, |_| true, asked, simulate);
                        assert_eq!(got, gives, "{asked} asked");
                    }
                }
            },
        );
    }

    /// `MaterialChecklist.entry`: a component named by the item's key, in the book and on the
    /// clipboard, which each client reads in its own language and hands back as it came.
    #[test]
    fn a_checklist_names_its_items_for_each_reader() {
        use super::super::display::clipboard;
        let (mut s, _) = crate::glue::trains::test_server::TestServer::with_extra_states_and_items(
            &[],
            &[
                "minecraft:redstone",
                "minecraft:written_book",
                "create:clipboard",
            ],
            |_| {},
        );
        s.keyed_names = true;
        let list = cn::Checklist {
            required: [("minecraft:redstone".to_owned(), 70)].into(),
            not_loaded: true,
            ..Default::default()
        };
        let clip = checklist_clipboard(&s, &list).unwrap();
        let came = clipboard::content(&clip);
        let (content, back) = clipboard::read_and_closed(&s, came.clone());
        let texts = |c: &create_engine::clipboard::Content| -> Vec<String> {
            c.pages.iter().flatten().map(|e| e.text.clone()).collect()
        };
        let entry = "\n x70 | 1\u{25A4} +6";
        assert_eq!(
            texts(&content),
            [
                NOT_LOADED.to_owned(),
                format!("item.minecraft.redstone{entry}")
            ]
        );
        let plain = create_engine::display::plain(&texts(&came)[1]);
        assert_eq!(plain, format!("Redstone{entry}"));
        assert_eq!(texts(&back.unwrap()), texts(&came));

        // Issue #1571: two that read the same here each go back as they came.
        let named = |fallback: &str| {
            create_engine::display::name("item.minecraft.redstone", fallback) + " x1"
        };
        let mut twins = came.clone();
        let entry = twins.pages[0][1].clone();
        let twin = |text| create_engine::clipboard::Entry {
            text,
            ..entry.clone()
        };
        twins.pages[0] = vec![twin(named("Redstone")), twin(named("Red Dust"))];
        let (content, back) = clipboard::read_and_closed(&s, twins.clone());
        assert_eq!(texts(&content), ["item.minecraft.redstone x1"; 2]);
        assert_eq!(texts(&back.unwrap()), texts(&twins));
        let book = checklist_entry(&s, "minecraft:redstone", 70, true);
        assert!(format!("{book:?}").contains(&format!(
            "{:?}",
            Tag::String("item.minecraft.redstone".into())
        )));
    }

    #[test]
    fn a_schematicannon_needs_railway_casings_for_a_bogey() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::hardening_tests::a_schematicannon_needs_railway_casings_for_a_bogey",
            || {
                let (s, _world) =
                    TestServer::with_carts(&[], crate::glue::kinetics::register_kinetics);
                let need = Need::Item {
                    count: 1,
                    item: None,
                };
                let casing = Requirement::Items(vec![("create:railway_casing".to_owned(), 1)]);
                for name in ["create:small_bogey", "create:large_bogey"] {
                    assert_eq!(requirement(&s, name, None, &need), casing, "{name}");
                }
            },
        );
    }

    /// A test's addon block entry: Create's own price for the palette state, as [`entry`] keeps.
    fn addon_entry(
        host: &dyn Host,
        state: BlockState,
        requirement: Requirement,
        ignore: bool,
        other: Option<[i32; 3]>,
    ) -> Entry {
        Entry {
            state: intern(state),
            placed: intern(state),
            air: false,
            plain_air: false,
            conductor: false,
            requirement,
            ignore,
            defer: false,
            other,
            belt: None,
            safe_nbt: safe_nbt(host, state),
            own_stack: own_stack(host, state),
        }
    }

    /// A file may leave out a belt's properties: its shape is the state's the game makes of it,
    /// so that neither a cannon nor a deployer prints it as a block.
    #[test]
    fn a_belt_a_file_names_alone_is_a_belt() {
        use crate::glue::trains::test_server::{BELT, TestServer};
        let (mut s, _) = TestServer::with_carts(&[], |_| {});
        let lv = s.level();
        let read = |text: &str| {
            entry(&lv, &palette_state(text), Rotation::None, Mirror::None)
                .belt
                .map(|b| (b.slope, b.part))
        };
        let whole = Some((cn::BeltSlope::Horizontal, cn::BeltPart::Start));
        assert_eq!(read(BELT), whole);
        assert_eq!(read("create:belt"), whole);
    }

    /// A test's palette state from its text.
    fn palette_state(text: &str) -> PaletteState {
        let (name, props) = states::split(text);
        let props = props.into_iter();
        let props = props.map(|(k, v)| (k.to_owned(), v.to_owned()));
        PaletteState::new(name.to_owned(), props.collect()).unwrap()
    }

    /// The registered block's own item in a test game.
    fn give_item(s: &mut crate::glue::trains::test_server::TestServer, state: &str, item: &str) {
        let id = crate::platform::Identifier::parse(item).unwrap();
        let key = crate::platform::prelude::ItemsHost::item_key(&*s, &id).unwrap();
        let block = s.state(state).block();
        s.block_items.push((block, key));
    }

    #[test]
    fn an_addon_s_answer_is_read_from_the_state_and_an_empty_one_costs_nothing() {
        use crate::api::schematics::{
            ItemRequirement, RequirementQuery, register_item_requirement,
        };
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::schematics::hardening_tests::an_addon_s_answer_is_read_from_the_state_and_an_empty_one_costs_nothing",
            || {
                fn lectern(q: &RequirementQuery<'_>) -> Option<ItemRequirement> {
                    assert!(q.data.is_none());
                    Some(match q.property("has_controller") {
                        Some("true") => ItemRequirement::Items(vec![
                            ("minecraft:lectern".into(), 1),
                            ("mymod:tweaked_controller".into(), 1),
                            ("mymod:ignored".into(), 0),
                            ("".into(), 4),
                        ]),
                        Some("free") => ItemRequirement::None,
                        _ => ItemRequirement::Invalid,
                    })
                }
                fn no_items(_: &RequirementQuery<'_>) -> Option<ItemRequirement> {
                    Some(ItemRequirement::Items(vec![
                        ("".into(), 3),
                        ("mymod:part".into(), 0),
                    ]))
                }
                fn empty_list(_: &RequirementQuery<'_>) -> Option<ItemRequirement> {
                    Some(ItemRequirement::Items(Vec::new()))
                }
                fn no_tool(_: &RequirementQuery<'_>) -> Option<ItemRequirement> {
                    Some(ItemRequirement::Damage(String::new()))
                }
                fn tool(_: &RequirementQuery<'_>) -> Option<ItemRequirement> {
                    Some(ItemRequirement::Damage("mymod:tool".into()))
                }

                const BLOCK: &str = "mymod:tweaked_lectern";
                const FULL: &str = "mymod:tweaked_lectern[has_controller=true]";
                const FREE: &str = "mymod:tweaked_lectern[has_controller=free]";
                const BAD: &str = "mymod:tweaked_lectern[has_controller=bad]";
                const OTHER: &str = "mymod:other";
                let (mut s, _world) = TestServer::with_extra_states_and_items(
                    &[(FULL, 0), (FREE, 1), (BAD, 2), (OTHER, 0)],
                    &[BLOCK],
                    |r| {
                        r.block_key(BLOCK);
                        r.block_key(OTHER);
                    },
                );
                give_item(&mut s, FULL, BLOCK);
                register_item_requirement(BLOCK, lectern).unwrap();
                let need = Need::Item {
                    count: 1,
                    item: None,
                };
                // The palette keeps Create's own price: the callback is asked per cell.
                assert_eq!(
                    requirement(&s, BLOCK, Some(s.state(FULL)), &need),
                    Requirement::Items(vec![(BLOCK.into(), 1)])
                );
                assert!(Asked::of(&s, s.state(OTHER)).is_none());
                let answer = |state: &str| Asked::of(&s, s.state(state)).unwrap().price(&s, None);
                assert_eq!(
                    answer(FULL),
                    Some(Requirement::Items(vec![
                        ("minecraft:lectern".into(), 1),
                        ("mymod:tweaked_controller".into(), 1),
                    ]))
                );
                assert_eq!(answer(FREE), Some(Requirement::Empty));
                assert_eq!(answer(BAD), Some(Requirement::Invalid));
                let answers: [(crate::api::schematics::ItemRequirementFn, Requirement); 4] = [
                    (no_items, Requirement::Empty),
                    (empty_list, Requirement::Empty),
                    (no_tool, Requirement::Empty),
                    (tool, Requirement::Damage("mymod:tool".into())),
                ];
                for (callback, cost) in answers {
                    register_item_requirement(BLOCK, callback).unwrap();
                    assert_eq!(answer(FULL), Some(cost));
                }
            },
        );
    }

    /// From a schematic file to each cell's price: the file keeps an addon's block's data for its
    /// callback, which is asked once a cell and never while the palette is resolved.
    #[test]
    fn a_schematic_file_s_data_prices_an_addon_s_block() {
        use crate::api::schematics::{
            ItemRequirement, RequirementQuery, register_item_requirement,
        };
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use std::sync::atomic::{AtomicUsize, Ordering};

        isolated_assembly(
            "glue::schematics::hardening_tests::a_schematic_file_s_data_prices_an_addon_s_block",
            || {
                static ASKED: AtomicUsize = AtomicUsize::new(0);
                fn tiered(q: &RequirementQuery<'_>) -> Option<ItemRequirement> {
                    ASKED.fetch_add(1, Ordering::Relaxed);
                    let Some(data) = q.data else {
                        return Some(ItemRequirement::Items(vec![("mymod:no_data".into(), 1)]));
                    };
                    match data.get(&"Tier".into()) {
                        Some(Tag::Int(tier)) if *tier > 0 => Some(ItemRequirement::Items(vec![(
                            format!("mymod:part_tier_{tier}"),
                            *tier as u32,
                        )])),
                        Some(_) => Some(ItemRequirement::Invalid),
                        None => None,
                    }
                }

                const BLOCK: &str = "mymod:tiered_block";
                let (mut s, world) =
                    TestServer::with_extra_states_and_items(&[(BLOCK, 0)], &[BLOCK], |r| {
                        r.block_key(BLOCK);
                    });
                give_item(&mut s, BLOCK, BLOCK);
                register_item_requirement(BLOCK, tiered).unwrap();
                let data = |tier: Option<i32>| {
                    let data = match tier {
                        Some(tier) => nbt(&[("Tier", Tag::Int(tier))]),
                        None => nbt(&[("Other", Tag::Int(1))]),
                    };
                    Some(engine(&data))
                };
                // Four kinds of cell, and more of them than a file may hold blocks with data that
                // is printed.
                const N: i32 = 6000;
                let written = Structure {
                    data_version: None,
                    size: [4, 1, N],
                    palette: vec![palette_state(BLOCK)],
                    blocks: (0..N)
                        .flat_map(|z| {
                            let kinds = [data(Some(3)), data(Some(0)), None, data(None)];
                            kinds
                                .into_iter()
                                .zip(0..)
                                .map(move |(nbt, x)| sch::BlockInfo {
                                    pos: [x, 0, z],
                                    state: 0,
                                    nbt,
                                })
                        })
                        .collect(),
                    entities: Vec::new(),
                };
                assert!(3 * N as usize > Limits::UPLOAD.with_data);
                let bytes = body::encode_structure(&written).unwrap();
                let mut cells = CellData::new();
                let mut structure = body::decode_structure_with(
                    "addon.nbt",
                    &bytes,
                    |p| keeps_data(&s, p),
                    priced_data(&mut cells, (Mirror::None, Rotation::None)),
                )
                .unwrap();
                assert!(structure.blocks.iter().all(|b| b.nbt.is_none()));
                assert_eq!(cells.len(), 3 * N as usize);
                crate::glue::world::with_test_world(world, || {
                    let lv = s.level();
                    let entries: Vec<Entry> = (structure.palette.iter())
                        .map(|p| entry(&lv, p, Rotation::None, Mirror::None))
                        .collect();
                    assert_eq!(
                        ASKED.load(Ordering::Relaxed),
                        0,
                        "not asked for the palette"
                    );
                    let own = Requirement::Items(vec![(BLOCK.into(), 1)]);
                    assert_eq!(entries[0].requirement, own);
                    assert!(!entries[0].own_stack && !entries[0].safe_nbt);
                    let turn = (Mirror::None, Rotation::None);
                    let printer =
                        printer_of(&lv, &mut structure, &entries, [0, 64, 0], turn, &cells);
                    let asked = ASKED.load(Ordering::Relaxed);
                    assert_eq!(asked, 4 * N as usize, "asked once a cell");
                    let cost =
                        [0, 1, 2, 3].map(|x| printer.requirement([x, 0, N - 1], &entries[0]));
                    // The items it named that there aren't, each logged once.
                    let named =
                        UNKNOWN.with_borrow(|seen| seen.iter().cloned().collect::<BTreeSet<_>>());
                    let named: Vec<_> = named
                        .iter()
                        .map(|(b, i)| (b.as_str(), i.as_str()))
                        .collect();
                    assert_eq!(
                        named,
                        [(BLOCK, "mymod:no_data"), (BLOCK, "mymod:part_tier_3")]
                    );
                    name_unknown_item(&*lv.host, BLOCK, BLOCK);
                    assert_eq!(UNKNOWN.with_borrow(HashSet::len), 2, "an item there is");
                    UNKNOWN.with_borrow_mut(HashSet::clear);
                    let long = format!("m:{}", "a".repeat(60_000));
                    name_unknown_item(&*lv.host, BLOCK, &long);
                    UNKNOWN.with_borrow(|seen| {
                        assert!(
                            seen.iter()
                                .all(|(_, id)| id.len() == 128 && long.starts_with(id))
                        );
                        assert_eq!(seen.len(), 1);
                    });
                    let tool = Requirement::Damage("mymod:tool".into());
                    assert_eq!(asked_items(&tool).collect::<Vec<_>>(), ["mymod:tool"]);
                    (0..999).for_each(|i| name_unknown_item(&*lv.host, BLOCK, &format!("m:{i}")));
                    assert_eq!(UNKNOWN.with_borrow(HashSet::len), 64);
                    assert_eq!(
                        cost,
                        [
                            &Requirement::Items(vec![("mymod:part_tier_3".into(), 3)]),
                            &Requirement::Invalid,
                            &Requirement::Items(vec![("mymod:no_data".into(), 1)]),
                            &own,
                        ]
                    );
                    // The data prices the block, but only `create:safe_nbt` prints it.
                    assert!(printer.block_data([0, 0, 0], &entries[0]).is_none());
                    // Each cell keeps its price when the schematic is mirrored and turned.
                    let turn = (Mirror::FrontBack, Rotation::Clockwise90);
                    let mut cells = CellData::new();
                    let mut structure = body::decode_structure_with(
                        "addon.nbt",
                        &bytes,
                        |p| keeps_data(&*lv.host, p),
                        priced_data(&mut cells, turn),
                    )
                    .unwrap();
                    let turned =
                        printer_of(&lv, &mut structure, &entries, [0, 64, 0], turn, &cells);
                    for z in [0, N - 1] {
                        let at = [0, 1, 2, 3].map(|x| [-z, 0, -x]);
                        assert_eq!(at.map(|rel| turned.requirement(rel, &entries[0])), cost);
                    }
                });
            },
        );
    }

    /// A callback that answers `None` leaves the cell to Create's own price: the block's own item,
    /// or a banner with its components.
    #[test]
    fn a_callback_that_answers_none_leaves_the_cell_to_create_s_price() {
        use crate::api::schematics::{
            ItemRequirement, RequirementQuery, register_item_requirement,
        };
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::schematics::hardening_tests::a_callback_that_answers_none_leaves_the_cell_to_create_s_price",
            || {
                fn diamonds_without_data(q: &RequirementQuery<'_>) -> Option<ItemRequirement> {
                    q.data
                        .is_none()
                        .then(|| ItemRequirement::Items(vec![("minecraft:diamond".into(), 5)]))
                }

                const PLAIN: &str = "mymod:plain";
                const FLAG: &str = "mymod:flag[rotation=0]";
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[(PLAIN, 0), (FLAG, 0)],
                    &[PLAIN, "mymod:flag"],
                    |r| {
                        r.block_key(PLAIN);
                        r.block_key("mymod:flag");
                    },
                );
                give_item(&mut s, PLAIN, PLAIN);
                give_item(&mut s, FLAG, "mymod:flag");
                for tag in ["minecraft:banners", "create:safe_nbt"] {
                    s.tag_block(tag, FLAG);
                }
                for block in [PLAIN, "mymod:flag"] {
                    register_item_requirement(block, diamonds_without_data).unwrap();
                }
                let named = nbt(&[("CustomName", Tag::String("Flag".into()))]);
                let note = nbt(&[("Note", Tag::Int(1))]);
                let mut structure = Structure {
                    data_version: Some(3955),
                    size: [4, 1, 1],
                    palette: vec![palette_state(PLAIN), palette_state(FLAG)],
                    blocks: [(0, Some(note)), (0, None), (1, Some(named)), (1, None)]
                        .into_iter()
                        .enumerate()
                        .map(|(x, (state, data))| sch::BlockInfo {
                            pos: [x as i32, 0, 0],
                            state,
                            nbt: data.as_ref().map(engine),
                        })
                        .collect(),
                    entities: Vec::new(),
                };
                crate::glue::world::with_test_world(world, || {
                    let entries = [(PLAIN, PLAIN), (FLAG, "mymod:flag")].map(|(state, item)| {
                        let own = Requirement::Items(vec![(item.into(), 1)]);
                        addon_entry(&s, s.state(state), own, false, None)
                    });
                    assert!(!entries[0].own_stack && entries[1].own_stack);
                    let lv = s.level();
                    let turn = (Mirror::None, Rotation::None);
                    let printer = printer_of(
                        &lv,
                        &mut structure,
                        &entries,
                        [0, 64, 0],
                        turn,
                        &CellData::new(),
                    );
                    let cost = |x: i32| {
                        let rel = [x, 0, 0];
                        printer.requirement(rel, &entries[printer.at(rel).unwrap() as usize])
                    };
                    let diamonds = Requirement::Items(vec![("minecraft:diamond".into(), 5)]);
                    assert_eq!(cost(0), &Requirement::Items(vec![(PLAIN.into(), 1)]));
                    assert_eq!(cost(1), &diamonds);
                    let Requirement::Stacks(held) = cost(2) else {
                        panic!("a banner's own stack: {:?}", cost(2));
                    };
                    assert_eq!(held[0].item, "mymod:flag");
                    let Tag::Compound(stack) = missing_tag(&held[0]) else {
                        panic!("{:?}", held[0]);
                    };
                    let components = match stack.get(&"components".into()) {
                        Some(Tag::Compound(c)) => c,
                        other => panic!("no components: {other:?}"),
                    };
                    assert!(components.get(&"minecraft:custom_name".into()).is_some());
                    assert_eq!(cost(3), &diamonds);
                    assert!(printer.ignored.values().all(|ignored| !ignored));
                });
            },
        );
    }

    /// As one that answers none: a cell whose callback panicked costs Create's own price, and so
    /// does every later cell of its block.
    #[test]
    fn a_panicking_callback_leaves_its_cells_to_create_s_price() {
        use crate::api::schematics::{ItemRequirement, register_item_requirement};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::schematics::hardening_tests::a_panicking_callback_leaves_its_cells_to_create_s_price",
            || {
                const BAD: &str = "mymod:bad";
                const GOOD: &str = "mymod:good";
                let (s, _) = TestServer::with_extra_states_and_items(
                    &[(BAD, 0), (GOOD, 0)],
                    &[BAD, GOOD],
                    |r| {
                        r.block_key(BAD);
                        r.block_key(GOOD);
                    },
                );
                register_item_requirement(BAD, |_| panic!("boom")).unwrap();
                register_item_requirement(GOOD, |_| Some(ItemRequirement::Items(Vec::new())))
                    .unwrap();
                let price = |state: &str| Asked::of(&s, s.state(state)).unwrap().price(&s, None);
                for _ in 0..2 {
                    assert_eq!(price(BAD), None);
                    assert!(price(GOOD).is_some());
                }
                assert!(Role::ItemRequirement.dropped(BAD));
            },
        );
    }

    /// A printed track whose curve belongs to another mod's material is charged that material's
    /// item for the curve, and the curve is printed: all copper, or copper at one end and Create's
    /// track at the other, plain, turned, mirrored and both, either end first (the addon block's
    /// data is kept as Create's track's, `prepare_block`, and its curves turned with it,
    /// `adopt`). An unknown curve material is paid in Create's track, as Create reads it as
    /// andesite, and keeps its id.
    #[test]
    fn a_printed_track_charges_its_curve_material_item() {
        use crate::api::trains::track::{Material, register_material};
        use crate::glue::trains::saved::curves_to_nbt;
        use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
        use crate::platform::{Hooks, ModEntry, Registrar, RegistrationContext};
        use create_engine::schematic::BlockInfo;
        use create_engine::track_curves::Saved;
        use std::sync::OnceLock;

        const COPPER: &str = "mymod:copper_track";
        const STOCK: &str = "create:track";
        static KIND: OnceLock<crate::platform::BlockEntityTypeKey> = OnceLock::new();
        struct Addon;
        #[crate::platform::__subscriptions]
        impl Hooks for Addon {
            fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
                r.block_key(COPPER);
                let kind = r
                    .block_entity_type("mymod:copper_track")
                    .blocks(&[COPPER])
                    .build();
                let _ = KIND.set(kind);
                // So the test game names the types, as the game does.
                crate::glue::trains::test_server::game_kinds(
                    r,
                    &["mymod:copper_track", crate::glue::kinetics::TYPE],
                );
                assert_eq!(
                    register_material(r, "mymod:copper", &kind, Material::new(COPPER, COPPER),),
                    Ok(())
                );
            }
        }
        fn states() -> &'static [(&'static str, u16)] {
            let mut out = Vec::new();
            let mut ordinal = 0u16;
            for shape in ["xo", "zo", "te", "tn", "ts", "tw"] {
                for turn in ["false", "true"] {
                    let name = format!("{COPPER}[shape={shape},turn={turn},waterlogged=false]");
                    out.push((Box::leak(name.into_boxed_str()) as &'static str, ordinal));
                    ordinal += 1;
                }
            }
            Box::leak(out.into_boxed_slice())
        }
        isolated_assembly(
            "glue::schematics::hardening_tests::a_printed_track_charges_its_curve_material_item",
            || {
                let extra = states();
                let (mut s, world) = TestServer::with_create_and_addon(
                    extra,
                    &[],
                    Some(ModEntry::new("mymod", Box::new(Addon))),
                );
                let block = s
                    .state(&format!("{COPPER}[shape=xo,turn=false,waterlogged=false]"))
                    .block();
                let item = s.stack(COPPER, 1).item();
                s.block_items.push((block, item));
                let copper_kind = *KIND.get().unwrap();
                let anchor = [16, 64, 16];
                with_test_world(world, || {
                    let active = crate::glue::trains::track_materials::check(&s);
                    assert_eq!(active, vec!["mymod:copper".to_owned()]);
                    let up = [0.0, 1.0, 0.0];
                    let laid = |material: &str| Saved {
                        from: [40, 64, 40],
                        to: [48, 64, 48],
                        starts: [[41.0, 64.0, 40.5], [48.5, 64.0, 48.0]],
                        axes: [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
                        normals: [up, up],
                        girder: false,
                        material: material.to_owned(),
                    };
                    let cost = (laid(STOCK).curve().segments as u32).div_ceil(2);
                    // Prints a curve of `material` between blocks `ends` (the first holding it),
                    // turned, printing end `first` first; checks it is charged `paid` and joins
                    // both ends with its material once both are printed.
                    let print = |s: &mut TestServer,
                                 ends_blocks: [&str; 2],
                                 material: &str,
                                 paid: (&str, u32),
                                 (mirror, rotation): (Mirror, Rotation),
                                 first: usize| {
                        let case = format!(
                            "{ends_blocks:?} {material} {mirror:?} {rotation:?} end {first} first"
                        );
                        let laid = laid(material);
                        let track = |block: &str, shape: &str| {
                            let props =
                                [("shape", shape), ("turn", "true"), ("waterlogged", "false")];
                            let props = props.map(|(k, v)| (k.to_owned(), v.to_owned()));
                            PaletteState::new(block.into(), props.into()).unwrap()
                        };
                        let curve = body::to_engine(&curves_to_nbt(std::slice::from_ref(&laid)));
                        let structure = Structure {
                            data_version: None,
                            size: [9, 1, 9],
                            palette: vec![track(ends_blocks[0], "xo"), track(ends_blocks[1], "zo")],
                            blocks: vec![
                                BlockInfo {
                                    pos: [0, 0, 0],
                                    state: 0,
                                    nbt: Some(sch::Nbt::compound([("Connections", curve)])),
                                },
                                BlockInfo {
                                    pos: [8, 0, 8],
                                    state: 1,
                                    nbt: None,
                                },
                            ],
                            entities: Vec::new(),
                        };
                        let rels = [[0; 3], sch::transform([8, 0, 8], mirror, rotation, [0; 3])];
                        let ends = rels.map(|r| saturating_add(anchor, r));
                        with_world(|w| w.dims[0] = Default::default());
                        for pos in ends {
                            s.place(pos, AIR);
                        }
                        let entries: Vec<Entry> = structure
                            .palette
                            .iter()
                            .map(|p| {
                                let (name, props) = p.transformed(mirror, rotation).into_parts();
                                let own = Requirement::Items(vec![(name.to_string(), 1)]);
                                let props: Vec<_> =
                                    props.iter().map(|(k, v)| format!("{k}={v}")).collect();
                                let state = s.state(&format!("{name}[{}]", props.join(",")));
                                let lv = s.level();
                                Entry {
                                    state: intern(state),
                                    placed: intern(state),
                                    air: false,
                                    plain_air: false,
                                    conductor: false,
                                    requirement: own,
                                    ignore: false,
                                    defer: false,
                                    other: None,
                                    belt: None,
                                    safe_nbt: safe_nbt(&*lv.host, state),
                                    own_stack: own_stack(&*lv.host, state),
                                }
                            })
                            .collect();
                        for e in &entries {
                            assert!(e.safe_nbt, "{case}");
                        }
                        let printer = {
                            let lv = s.level();
                            let mut copy = structure.clone();
                            printer_of(
                                &lv,
                                &mut copy,
                                &entries,
                                anchor,
                                (mirror, rotation),
                                &CellData::new(),
                            )
                        };
                        for rel in rels {
                            let costs = printer.curves[&rel].iter().map(|c| c.cost.clone());
                            let want = vec![(paid.0.to_owned(), paid.1)];
                            assert_eq!(costs.collect::<Vec<_>>(), [want], "{case}");
                        }
                        let joined = || {
                            with_world(|w| {
                                let c = &w.dims[0].track_curves;
                                let drawn = c.drawn_from(ends[0]);
                                let far = c.at.get(&ends[1]).and_then(|l| l.first());
                                (
                                    c.connected(ends[1], ends[0]),
                                    drawn.first().map(|c| (c.to, c.material.clone())),
                                    far.map(|c| c.material.clone()),
                                )
                            })
                            .unwrap()
                        };
                        for (n, i) in [first, 1 - first].into_iter().enumerate() {
                            let (rel, pos) = (rels[i], ends[i]);
                            let e = &entries[printer.at(rel).unwrap() as usize];
                            let state = interned(e.state).unwrap();
                            let name = s.level().host.block_state_string(state).unwrap();
                            let old = s.level().block(pos);
                            s.place(pos, &name);
                            let new = s.level().block(pos);
                            crate::glue::block_changed(
                                0,
                                pos,
                                old,
                                new,
                                crate::glue::server::update_all(),
                            );
                            let kind = if ends_blocks[i] == COPPER {
                                copper_kind
                            } else {
                                crate::glue::kinetics::kind().unwrap()
                            };
                            s.set_entity_kind(pos, kind);
                            s.entity_data.insert(pos, Compound::new());
                            let data = printer.block_data(rel, e).unwrap().unpack();
                            merge_block_data(&mut s.level(), pos, state, &data);
                            crate::glue::entity_data::load(
                                &mut s.level(),
                                [pos[0] >> 4, pos[2] >> 4],
                                false,
                            );
                            let want = if n == 0 {
                                (false, None, None)
                            } else {
                                (
                                    true,
                                    Some((ends[1], material.to_owned())),
                                    Some(material.to_owned()),
                                )
                            };
                            assert_eq!(joined(), want, "{case}: {n} printed");
                        }
                    };
                    let copper_cost = (COPPER, cost);
                    for mirror in Mirror::ALL {
                        for rotation in Rotation::ALL {
                            for first in [0, 1] {
                                let turn = (mirror, rotation);
                                // All copper: the copper end pays the curve's copper tracks.
                                let ends = [COPPER, COPPER];
                                print(&mut s, ends, "mymod:copper", copper_cost, turn, first);
                                // Copper and stock ends, a copper curve: the end holding it pays
                                // its own item for its own material, one copper for another's.
                                let ends = [COPPER, STOCK];
                                print(&mut s, ends, "mymod:copper", copper_cost, turn, first);
                                let paid = (COPPER, 1);
                                print(&mut s, [STOCK, COPPER], "mymod:copper", paid, turn, first);
                            }
                        }
                    }
                    // An unknown curve material pays in Create's track, as andesite, and the
                    // printed curve keeps its id.
                    let paid = (STOCK, 1);
                    let turn = (Mirror::FrontBack, Rotation::Clockwise90);
                    print(&mut s, [COPPER, COPPER], "mymod:missing", paid, turn, 0);
                    let paid = (STOCK, cost);
                    print(&mut s, [STOCK, COPPER], "mymod:missing", paid, turn, 1);
                });
            },
        );
    }

    /// `shouldIgnoreBlockState` asks each cell with its block entity: a door's upper half is
    /// left to the lower half only where its own price costs something.
    #[test]
    fn each_half_of_an_addon_s_door_is_ignored_as_its_own_price_decides() {
        use crate::api::schematics::{
            ItemRequirement, RequirementQuery, register_item_requirement,
        };
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::schematics::hardening_tests::each_half_of_an_addon_s_door_is_ignored_as_its_own_price_decides",
            || {
                fn iron() -> ItemRequirement {
                    ItemRequirement::Items(vec![("minecraft:iron_ingot".into(), 3)])
                }
                fn invalid_without_data(q: &RequirementQuery<'_>) -> Option<ItemRequirement> {
                    Some(match q.data {
                        Some(_) => iron(),
                        None => ItemRequirement::Invalid,
                    })
                }
                fn upper_free(q: &RequirementQuery<'_>) -> Option<ItemRequirement> {
                    Some(match q.property("half") {
                        Some("upper") => ItemRequirement::None,
                        _ => iron(),
                    })
                }
                fn create_s_own(_: &RequirementQuery<'_>) -> Option<ItemRequirement> {
                    None
                }

                type Callback = crate::api::schematics::ItemRequirementFn;
                const DOOR: &str = "mymod:door";
                const LOWER: &str = "mymod:door[half=lower]";
                const UPPER: &str = "mymod:door[half=upper]";
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[(LOWER, 0), (UPPER, 1)],
                    &[DOOR],
                    |r| {
                        r.block_key(DOOR);
                    },
                );
                give_item(&mut s, LOWER, DOOR);
                let iron = Requirement::Items(vec![("minecraft:iron_ingot".into(), 3)]);
                let own = Requirement::Items(vec![(DOOR.into(), 1)]);
                crate::glue::world::with_test_world(world, || {
                    // Each half priced: what it costs, and whether the cannon and the creative
                    // print leave it to the other half.
                    let print = |s: &mut TestServer, callback: Callback| {
                        register_item_requirement(DOOR, callback).unwrap();
                        let mut structure = Structure {
                            data_version: None,
                            size: [1, 2, 1],
                            palette: vec![palette_state(LOWER), palette_state(UPPER)],
                            blocks: (0..2)
                                .map(|y| sch::BlockInfo {
                                    pos: [0, y, 0],
                                    state: y as usize,
                                    nbt: Some(engine(&nbt(&[("Locked", Tag::Byte(0))]))),
                                })
                                .collect(),
                            entities: Vec::new(),
                        };
                        // Create's own price and `shouldIgnoreBlockState` for the palette.
                        let (lower, upper) = (s.state(LOWER), s.state(UPPER));
                        let entries = [
                            addon_entry(&*s, lower, own.clone(), false, Some([0, 1, 0])),
                            addon_entry(&*s, upper, own.clone(), true, None),
                        ];
                        let lv = s.level();
                        let turn = (Mirror::None, Rotation::None);
                        let printer = printer_of(
                            &lv,
                            &mut structure,
                            &entries,
                            [0, 64, 0],
                            turn,
                            &CellData::new(),
                        );
                        [0, 1].map(|y| {
                            let (rel, e) = ([0, y, 0], &entries[y as usize]);
                            (printer.requirement(rel, e).clone(), printer.ignores(rel, e))
                        })
                    };
                    // Only the lower half is paid for: 3 iron, not 6.
                    assert_eq!(
                        print(&mut s, invalid_without_data as Callback),
                        [(iron.clone(), false), (iron.clone(), true)]
                    );
                    // A free upper half is placed, as Create places it.
                    assert_eq!(
                        print(&mut s, upper_free as Callback),
                        [(iron.clone(), false), (Requirement::Empty, false)]
                    );
                    // Left to Create, the door's item, and the upper half goes with the lower.
                    assert_eq!(
                        print(&mut s, create_s_own as Callback),
                        [(own.clone(), false), (own.clone(), true)]
                    );
                });
            },
        );
    }
}
